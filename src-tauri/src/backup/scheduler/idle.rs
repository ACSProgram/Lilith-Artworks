//! 空闲完整性校验：窗口判定、时机门控、批次执行与让位条件。
//!
//! 调度主循环只负责选择第二优先级并处理批次结果；本模块不发送完成事件。
//!
//! 批次按**作品**推进：每批最多推进一档待查节点预算，但给每个作品单独取
//! 共享屏障、作品闸门与作品锁，因此一个作品正在被校验时，别的作品照常可写。
//! 作品之间按「最旧待查节点」轮转（`BackupState` 里记一个游标），一个作品不会
//! 长期占满批次；某个作品离线或正被本进程写入时跳过它，其余作品继续。

use std::{
    path::Path,
    time::{Duration, Instant},
};

use crate::error::{keys, AppError};
use crate::{
    app::{
        scheduling::{TaskBudget, TaskKind},
        AppState,
    },
    cancel::CancelToken,
    history, storage,
};

use super::super::{verify_history_node, BackupState, BackupTaskKind};
use super::policy::{select_due_branch, IDLE_VERIFY_SILENCE_MS, UNAVAILABLE_BACKOFF};
use super::{acquire_owner, OwnerAttempt};

/// 空闲窗口的进程内判定：主窗口从「可见且未最小化」转为「隐藏或最小化」时
/// 开启一个新窗口；每个窗口最多自动执行一批完整性检查。无持久化、无计时器。
#[derive(Default)]
pub(super) struct IdleWindowTracker {
    idle: bool,
    generation: u64,
    consumed: Option<u64>,
}

impl IdleWindowTracker {
    /// 返回当前窗口代次与该代次是否已经尝试过一批。
    pub(super) fn observe(&mut self, idle: bool) -> (u64, bool) {
        if idle && !self.idle {
            self.generation = self.generation.wrapping_add(1);
        }
        self.idle = idle;
        (
            self.generation,
            idle && self.consumed == Some(self.generation),
        )
    }

    pub(super) fn mark_batch_attempted(&mut self, generation: u64) {
        self.consumed = Some(generation);
    }
}

/// 空闲完整性检查的第二优先级选择结果。
#[derive(Default)]
pub(super) struct IdleVerifySelection {
    /// 仓库已静默满 `IDLE_VERIFY_SILENCE_MS`，可以立即跑一批。要校验哪些节点由
    /// `run_verify_batch` 在锁内按作品重新读取，锁外只判断「有没有」。
    pub(super) ready: bool,
    /// 仓库最接近静默满足的时刻；已就绪或 `blocked` 时为 `None`。
    pub(super) next_ready_at: Option<i64>,
    /// 第二优先级整体让位（暂停、窗口不空闲、窗口名额已用、前台等待或手动提交）。
    pub(super) blocked: bool,
}

/// 空闲完整性检查的时机门控输入。
#[derive(Clone, Copy)]
pub(super) struct IdleVerifyGate {
    pub(super) paused: bool,
    pub(super) window_idle: bool,
    pub(super) window_consumed: bool,
    pub(super) foreground_waiting: usize,
    pub(super) manual_pending: bool,
}

/// 第二优先级选择：窗口必须隐藏或最小化、本窗口尚未尝试过、仓库已静默至少
/// `IDLE_VERIFY_SILENCE_MS`，且没有暂停、前台等待或待处理手动提交。
pub(super) fn select_idle_verify(
    pending: bool,
    latest_write_ms: Option<i64>,
    now: i64,
    gate: IdleVerifyGate,
) -> IdleVerifySelection {
    if !pending {
        return IdleVerifySelection::default();
    }
    if gate.paused
        || !gate.window_idle
        || gate.window_consumed
        || gate.foreground_waiting > 0
        || gate.manual_pending
    {
        return IdleVerifySelection {
            ready: false,
            next_ready_at: None,
            blocked: true,
        };
    }
    let ready_at = latest_write_ms.map(|written| written.saturating_add(IDLE_VERIFY_SILENCE_MS));
    if let Some(ready_at) = ready_at.filter(|at| *at > now) {
        return IdleVerifySelection {
            ready: false,
            next_ready_at: Some(ready_at),
            blocked: false,
        };
    }
    IdleVerifySelection {
        ready: true,
        next_ready_at: None,
        blocked: false,
    }
}

#[derive(Debug)]
pub(super) enum VerifyBatchError {
    ShuttingDown,
    /// 其它进程占用仓库：本进程没有可等的信号，只能短退避后重试。
    CrossProcessBusy(AppError),
    /// 长任务配额在排队期间被取消或超时：不是退出也不是仓库故障，本轮让位后重试。
    QuotaUnavailable,
    Infrastructure(AppError),
}

/// 本批累计的节点结论，跨作品共享。
#[derive(Default)]
struct BatchCounters {
    checked: u64,
    verified: u64,
    failed: u64,
    blocked: u64,
    /// 整批跳过（作品离线、本进程有同作品写者、作品库不可用）的作品数。
    skipped_artworks: u64,
}

/// 在空闲窗口内执行一批节点级完整性检查。
///
/// 每个作品单独取锁：共享屏障 + 作品闸门 + 跨进程 owner lock + 作品根锁，只在
/// 处理该作品期间持有，因此别的作品的写入不必等待这一批校验。`had_due_backup`
/// 表示本批是 aging 插队（有到期备份仍然放行），此时不再把「备份已到期」当作
/// 中途让位条件。
pub(super) fn run_verify_batch(
    app_state: &AppState,
    state: &BackupState,
    had_due_backup: bool,
) -> Result<(), VerifyBatchError> {
    let Some(prepare_root) = app_state
        .repository_path()
        .map_err(VerifyBatchError::Infrastructure)?
    else {
        return Ok(());
    };
    if !prepare_root.is_dir() {
        return Ok(());
    }
    let budget = state.budget();
    // 锁外先取有作品待查：按各自最旧待查节点排序，再按游标轮转起点。
    let artworks = app_state
        .with_repository_read(history::pending_verify_artworks)
        .map_err(VerifyBatchError::Infrastructure)?;
    let Some(rotation_start) = rotation_start(state, &artworks) else {
        return Ok(());
    };
    let started = Instant::now();
    let now = storage::now_ms().map_err(VerifyBatchError::Infrastructure)?;
    let unavailable_backoff_ms = UNAVAILABLE_BACKOFF.as_millis() as i64;
    let mut counters = BatchCounters::default();
    // 跨作品共用：根库静默与到期备份的复查按时间节流，不随节点数增长。
    let mut gate = GateProbe::new();
    for offset in 0..artworks.len() {
        let artwork_id = &artworks[(rotation_start + offset) % artworks.len()];
        if started.elapsed() >= budget.idle_verify_time_budget {
            log::debug!("idle integrity batch reached the time budget");
            break;
        }
        // 作品根在退避窗口内仍不可达：本轮不再为它开库，避免每轮重复撞击离线盘。
        if state.unavailable_until_artwork(artwork_id, now).is_some() {
            log::debug!("idle integrity check skipped artwork {artwork_id}: root in backoff");
            counters.skipped_artworks += 1;
            continue;
        }
        if !verify_batch_gate_open(
            &prepare_root,
            app_state,
            state,
            had_due_backup,
            None,
            &mut gate,
        )
        .map_err(VerifyBatchError::Infrastructure)?
        {
            log::debug!("idle integrity batch preempted before artwork {artwork_id}");
            break;
        }
        // 作品级锁：只挡同一作品的写者与同一作品根的另一个仓库，别的作品照常可写。
        let owner = match acquire_owner(app_state, "backup:idleVerify", Some(artwork_id)) {
            Ok(OwnerAttempt::Owned(owner)) => owner,
            // 本进程有同作品的写者：跳过这个作品，其余作品继续。
            Ok(OwnerAttempt::Skipped(_)) => {
                log::debug!("idle integrity check skipped artwork {artwork_id}: in-process writer");
                counters.skipped_artworks += 1;
                continue;
            }
            // 作品根不可达：记 5 分钟进程内退避后跳过，不写任何失败摘要。
            Ok(OwnerAttempt::Unavailable(_)) => {
                log::debug!(
                    "idle integrity check skipped artwork {artwork_id}: root is unavailable"
                );
                state.defer_unavailable_artwork(artwork_id, now + unavailable_backoff_ms);
                counters.skipped_artworks += 1;
                continue;
            }
            Err(error)
                if error
                    .text()
                    .has_key(crate::error::keys::errors::repository_lock::BUSY) =>
            {
                return Err(VerifyBatchError::CrossProcessBusy(error));
            }
            // 作品根被另一个仓库持有或作品本身不可读：跳过这个作品，不中止整批。
            Err(error) => {
                log::warn!("idle integrity check skipped artwork {artwork_id}: {error}");
                counters.skipped_artworks += 1;
                continue;
            }
        };
        let result = state.run_background_task_typed(
            None,
            Some(artwork_id),
            BackupTaskKind::IdleVerify,
            TaskKind::IdleVerify,
            |cancel| {
                app_state.with_artwork_repository_typed(artwork_id, |root| {
                    if root != prepare_root.as_path() {
                        // 准备期间仓库已被切换：本批不属于当前仓库，直接丢弃。
                        return Ok(());
                    }
                    verify_artwork(
                        root,
                        app_state,
                        state,
                        budget,
                        &cancel,
                        artwork_id,
                        had_due_backup,
                        started,
                        &mut gate,
                        &mut counters,
                    )
                })
            },
        );
        drop(owner);
        match result {
            Ok(()) => {
                state.set_idle_verify_cursor(Some(artwork_id.as_str()));
            }
            Err(error) if error.code() == crate::error::ErrorCode::ShuttingDown => {
                return Err(VerifyBatchError::ShuttingDown);
            }
            // 配额排队被取消或超时只说明这一批没排上，不能当成退出信号让调度线程结束。
            Err(error)
                if matches!(
                    error.text().key(),
                    Some(k) if k == crate::error::keys::errors::common::OPERATION_CANCELLED.as_str()
                        || k == crate::error::keys::errors::common::LONG_TASK_QUOTA_TIMEOUT.as_str()
                ) =>
            {
                return Err(VerifyBatchError::QuotaUnavailable);
            }
            Err(error)
                if matches!(
                    error.text().key(),
                    Some(k) if k == crate::error::keys::errors::backup::runtime::OPERATION_LOCK_POISONED.as_str()
                        || k == crate::error::keys::errors::backup::runtime::ARTWORK_OPERATION_LOCK_POISONED.as_str()
                ) =>
            {
                return Err(VerifyBatchError::Infrastructure(error));
            }
            Err(error) => {
                // 单个作品的结论写入失败：记日志后接着处理其它作品，不让一个坏作品
                // 卡住整仓的完整性检查。
                log::warn!("idle integrity check failed on artwork {artwork_id}: {error}");
                counters.skipped_artworks += 1;
            }
        }
        if counters.checked as usize >= budget.idle_verify_batch_nodes {
            log::debug!("idle integrity batch reached the node budget");
            break;
        }
    }
    log::info!(
        "idle integrity batch finished: checked={}, verified={}, failed={}, blocked={}, skipped_artworks={}, elapsed_ms={}",
        counters.checked,
        counters.verified,
        counters.failed,
        counters.blocked,
        counters.skipped_artworks,
        started.elapsed().as_millis()
    );
    Ok(())
}

/// 本批的轮转起点：上一批处理过的作品之后的下一个，避免最旧节点长期固定在同一个
/// 作品上而让别的作品永远排不进批次。
fn rotation_start(state: &BackupState, artworks: &[String]) -> Option<usize> {
    if artworks.is_empty() {
        return None;
    }
    let last = state.idle_verify_cursor();
    Some(
        last.and_then(|last| artworks.iter().position(|id| *id == last))
            .map_or(0, |position| (position + 1) % artworks.len()),
    )
}

/// 校验一个作品的待查节点；调用方已持有该作品的锁。批次预算由调用方一次读定，
/// 中途改档位不影响本批。
#[allow(clippy::too_many_arguments)] // 字段平铺传参即接口形态，拆结构体只是搬运。
fn verify_artwork(
    root: &Path,
    app_state: &AppState,
    state: &BackupState,
    budget: TaskBudget,
    task_cancel: &CancelToken,
    artwork_id: &str,
    had_due_backup: bool,
    started: Instant,
    gate: &mut GateProbe,
    counters: &mut BatchCounters,
) -> Result<(), AppError> {
    let remaining = budget
        .idle_verify_batch_nodes
        .saturating_sub(counters.checked as usize);
    if remaining == 0 {
        return Ok(());
    }
    // 锁内读取该作品的待查集合：候选选择与取锁之间可能有提交或手动重查。
    let targets = history::list_pending_verify_nodes_for_artwork(root, artwork_id, remaining)?;
    if targets.is_empty() {
        // 候选来自根库摘要（可能来自从未回写摘要的作品）：确认确实没有待校验节点后
        // 回写「无待校验」，下一轮不再为它开库。失败只记日志，摘要按未知保守处理。
        if let Err(error) = history::refresh_schedule_summary_for_artwork(root, artwork_id) {
            log::warn!("回写作品 {artwork_id} 的调度摘要失败，保留旧值：{error}");
        }
        return Ok(());
    }
    let total = targets.len() as u64;
    state.report_progress_untracked("verify", keys::progress::verify::HISTORY_NODES, 0, total);
    let handle = storage::ArtworkHandle::new(root, artwork_id)?;
    let mut writer: Option<history::VerificationWriter> = None;
    let mut examined = 0_u64;
    for target in &targets {
        if !verify_batch_gate_open(
            root,
            app_state,
            state,
            had_due_backup,
            Some(task_cancel),
            gate,
        )? {
            log::debug!(
                "idle integrity batch preempted at node boundary: history_id={}",
                target.history_id
            );
            break;
        }
        if started.elapsed() >= budget.idle_verify_time_budget {
            log::debug!("idle integrity batch reached the time budget");
            break;
        }
        // 后台让位（前台到达）与任务自己的取消共同决定单个节点的取消。
        let cancel = CancelToken::with_layers(
            {
                let task_cancel = task_cancel.clone();
                let state = state.clone();
                move || task_cancel.observed() || state.should_yield_background()
            },
            {
                let task_cancel = task_cancel.clone();
                let state = state.clone();
                move || task_cancel.is_cancelled() || state.should_yield_background()
            },
        );
        match verify_history_node(&handle, &target.history_id, &cancel) {
            Ok(()) => {
                if cancel.is_cancelled() {
                    log::debug!(
                        "idle integrity batch preempted before recording: history_id={}",
                        target.history_id
                    );
                    break;
                }
                let verified_ms = storage::now_ms()?;
                writer_for(&mut writer, &handle)?
                    .record_verified(&target.history_id, verified_ms)?;
                counters.verified += 1;
            }
            Err(failure) => {
                if cancel.is_cancelled() {
                    log::debug!(
                        "idle integrity batch preempted during node: history_id={}",
                        target.history_id
                    );
                    break;
                }
                // 真正坏掉的可能是更深的节点：只有它算「校验失败」，被它挡住的
                // 那些节点写入「无法检查」，不再重复记成同一个故障。
                let message = failure.message_for(&target.history_id);
                writer_for(&mut writer, &handle)?.record_error(&target.history_id, &message)?;
                if failure.blames(&target.history_id) {
                    counters.failed += 1;
                    log::warn!(
                        "idle integrity check failed: artwork_id={}, history_id={}, error={message}",
                        target.artwork_id,
                        target.history_id
                    );
                } else {
                    counters.blocked += 1;
                    log::warn!(
                        "idle integrity check could not verify: artwork_id={}, history_id={}, reason={message}",
                        target.artwork_id,
                        target.history_id
                    );
                }
            }
        }
        examined += 1;
        counters.checked += 1;
        state.report_progress_untracked(
            "verify",
            keys::progress::verify::HISTORY_NODES,
            examined,
            total,
        );
    }
    // 正常结束与被前台抢占都提交已完成节点：本批最多一档预算，未走满批量阈值的
    // 部分由这里统一落库。
    if let Some(writer) = writer {
        writer.finish()?;
    }
    Ok(())
}

/// 打开该作品的结论写入器：一个作品一批只开一次连接，失败结论与成功结论共用。
fn writer_for<'a>(
    writer: &'a mut Option<history::VerificationWriter>,
    handle: &storage::ArtworkHandle,
) -> Result<&'a mut history::VerificationWriter, AppError> {
    if writer.is_none() {
        *writer = Some(history::VerificationWriter::open(handle)?);
    }
    writer
        .as_mut()
        .ok_or_else(|| AppError::internal(keys::errors::backup::scheduler::idle::WRITER_FOR))
}

/// 一批内两次根库检查（仓库静默与到期自动备份）的最小间隔。
///
/// 这两项每次都要打开根库并读全部摘要 / 全部调度候选；空闲校验每批最多 4 / 8 / 16
/// 个节点，逐节点复查仍会把同一批的根库打开次数翻倍，而且多数节点处理远不到一秒。
/// 一秒一次足以在批次进行中及时让位，又不会把打开次数绑到节点数上。
const GATE_DB_RECHECK: Duration = Duration::from_secs(1);

/// 跨作品、跨节点共用的门控探测结果；`Instant` 只比较单调时钟，不受系统时间跳变影响。
struct GateProbe {
    checked_at: Option<Instant>,
    history_quiet: bool,
    backup_due: bool,
}

impl GateProbe {
    fn new() -> Self {
        Self {
            checked_at: None,
            history_quiet: true,
            backup_due: false,
        }
    }
}

/// 批次开始与每个节点边界共用的门控复查：设置仍开启、窗口仍空闲、没有前台
/// 等待/手动提交/任务取消，仓库仍静默；非 aging 批次还要确认没有到期自动备份。
///
/// 后两项读根库，按 `GATE_DB_RECHECK` 节流；便宜的条件仍逐次复查。
fn verify_batch_gate_open(
    root: &Path,
    app_state: &AppState,
    state: &BackupState,
    had_due_backup: bool,
    task_cancel: Option<&CancelToken>,
    probe: &mut GateProbe,
) -> Result<bool, AppError> {
    if !app_state.idle_integrity_check_enabled()
        || !state.window_idle()
        || state.should_yield_background()
        || task_cancel.is_some_and(|cancel| cancel.is_cancelled())
    {
        return Ok(false);
    }
    let recheck = probe
        .checked_at
        .is_none_or(|checked_at| checked_at.elapsed() >= GATE_DB_RECHECK);
    if recheck {
        let now = storage::now_ms()?;
        probe.history_quiet = match history::latest_history_write_ms(root)? {
            Some(latest) => latest.saturating_add(IDLE_VERIFY_SILENCE_MS) <= now,
            None => true,
        };
        probe.backup_due = !had_due_backup && automatic_backup_due(root, state, now)?;
        probe.checked_at = Some(Instant::now());
    }
    Ok(probe.history_quiet && !probe.backup_due)
}

fn automatic_backup_due(root: &Path, state: &BackupState, now: i64) -> Result<bool, AppError> {
    let branches = history::list_scheduled(root)?;
    Ok(select_due_branch(branches, now, state).0.is_some())
}
