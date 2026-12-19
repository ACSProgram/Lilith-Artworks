//! 自动备份调度主循环：候选选择、后台让位、执行与完成事件。
//!
//! 时间/阈值策略见 `policy`，空闲完整性检查见 `idle`；本文件只保留执行循环、
//! 自动备份错误分类、跨进程 owner 获取与后台完成事件。

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use tauri::{AppHandle, Manager};

use crate::error::{keys, AppError};
use crate::i18n::{Locale, UiText};
use crate::{
    app::{
        command_runtime::{
            AppEvent, AppEventKind, CommandErrorSummary, OperationDomain, OperationOutcome,
            SharedEventSink,
        },
        scheduling::TaskKind,
        AppState,
    },
    cancel::CancelToken,
    history::{self, CheckMode},
    platform::path::display_path,
    repository_lock::{
        self, acquire_barrier, BarrierGuard, BarrierMode, GateError, OwnerLockError,
        RepositoryOwnerLock, WaitPolicy, WritePriority,
    },
    storage,
};

use super::chunk_file::ChunkWriteOptions;

use super::{worker, BackupCommitResult, BackupState, BackupTaskKind};

mod idle;
mod policy;

use self::idle::{
    run_verify_batch, select_idle_verify, IdleVerifyGate, IdleVerifySelection, IdleWindowTracker,
    VerifyBatchError,
};
use self::policy::{
    audit_threshold, due_at_ms, select_due_branch, verify_precedes_backup, CANCEL_RETRY,
    ERROR_RETRY, FOREGROUND_YIELD_BACKOFF, IDLE_RECHECK, UNAVAILABLE_BACKOFF,
    USER_ACTIVITY_SILENCE_MS, WRITE_GATE_RELEASE_TIMEOUT,
};

pub(crate) fn run(state: BackupState, app: AppHandle, events: SharedEventSink) {
    let mut automatic_since_verify = 0_u32;
    let mut idle_window = IdleWindowTracker::default();
    loop {
        if !state.wait_scheduler(Duration::ZERO) {
            break;
        }
        let app_state = app.state::<AppState>().inner().clone();
        // 托盘取消勾选"自动备份"时同时暂停空闲完整性检查：用户意图是"别动仓库"。
        let paused = app.state::<AppState>().automatic_backups_paused();
        if paused {
            state.set_automatic_scheduling(false);
            if !state.wait_scheduler(IDLE_RECHECK) {
                break;
            }
            continue;
        }
        state.set_automatic_scheduling(true);
        // 前台等待与手动提交都高于所有后台任务：先让出，等前台结束后的唤醒信号。
        if state.foreground_waiting() > 0 || state.any_manual_pending() {
            if !state.wait_scheduler(FOREGROUND_YIELD_BACKOFF) {
                break;
            }
            continue;
        }
        let now = match storage::now_ms() {
            Ok(now) => now,
            Err(_) => {
                if !state.wait_scheduler(ERROR_RETRY) {
                    break;
                }
                continue;
            }
        };
        // 用户操作结束后先静默一段时间再开后台任务。用户操作**不**唤醒调度器
        // （素材板之类的频繁保存不该反复触发候选扫描），这里只按剩余静默期挂起，
        // 醒来后重新计算剩余时长；连续操作期间一轮一轮往后推，不会空转。
        if let Some(wait) = user_activity_wait(&app_state, now) {
            if !state.wait_scheduler(wait) {
                break;
            }
            continue;
        }
        let idle_integrity_enabled = app_state.idle_integrity_check_enabled();
        let window_idle = idle_integrity_enabled && state.window_idle();
        let (window_generation, window_consumed) = idle_window.observe(window_idle);
        // 候选筛选会顺带写「自动备份被跳过」的原因，因此同样按一次写操作取得
        // 跨进程 owner lock。
        let candidates_owner = match acquire_owner(&app_state, "backup:candidates", None) {
            Ok(OwnerAttempt::Owned(owner)) => owner,
            // 本进程有前台/交互写者：让位，不写分支失败、不推进退避。`Unavailable`
            // 只在传了作品 ID 时才会出现，这里按同样的让位处理。
            Ok(OwnerAttempt::Skipped(root) | OwnerAttempt::Unavailable(root)) => {
                log::debug!("scheduler yields the candidate scan to an in-process writer");
                if !wait_for_write_gate(&state, &root, None) {
                    break;
                }
                continue;
            }
            Err(error) => {
                log::warn!(
                    "automatic backup scheduler could not take the repository owner lock: {error}"
                );
                if !state.wait_scheduler(ERROR_RETRY) {
                    break;
                }
                continue;
            }
        };
        let branches = match app_state.with_repository_read(history::list_scheduled) {
            Ok(branches) => branches,
            Err(_) => {
                if !state.wait_scheduler(ERROR_RETRY) {
                    break;
                }
                continue;
            }
        };
        // 候选只读根库投影；网络位置/设备命名空间的跳过原因要写回作品库，
        // 因此每条分支按作品作用域单独写，避免与其它作品的交互写互相阻塞。
        for branch in &branches {
            let Some(reason) = storage::unattended_source_path_rejection(&branch.source_path)
            else {
                continue;
            };
            let result = app_state.with_artwork_repository_typed(&branch.artwork_id, |root| {
                let handle = storage::ArtworkHandle::new(root, &branch.artwork_id)?;
                history::record_branch_failure(
                    &handle,
                    &branch.id,
                    history::BranchFailure::Ineligible { reason: &reason },
                )
            });
            if let Err(error) = result {
                log::warn!(
                    "failed to record skipped automatic backup for branch {}: {error}",
                    branch.id
                );
            }
        }
        drop(candidates_owner);
        // 完成事件需要把分支映射回作品；候选已经带有 artwork_id，这里只留一份
        // 轻量映射，不额外查库。
        let branch_artworks = branches
            .iter()
            .map(|branch| (branch.id.clone(), branch.artwork_id.clone()))
            .collect::<HashMap<_, _>>();
        // deadline 优先：候选按 due_at、上次检查时间与分支 ID 排序；失败退避已
        // 写在分支自己的 retry_at 里，因此一个分支失败不会阻塞其它到期分支。
        let (due, next_due, due_count) = select_due_branch(branches, now, &state);
        let selection = if idle_integrity_enabled {
            // 锁外只判断「有没有待查节点」与仓库静默时长；具体校验哪些节点由
            // `run_verify_batch` 在锁内按作品重新读取。
            let candidates = app_state.with_repository_read(|root| {
                Ok((
                    history::has_pending_verify_nodes(root)?,
                    history::latest_history_write_ms(root)?,
                ))
            });
            match candidates {
                Ok((pending, latest_write_ms)) => select_idle_verify(
                    pending,
                    latest_write_ms,
                    now,
                    IdleVerifyGate {
                        paused,
                        window_idle,
                        window_consumed,
                        foreground_waiting: state.foreground_waiting(),
                        manual_pending: state.any_manual_pending(),
                    },
                ),
                Err(_) => {
                    if !state.wait_scheduler(ERROR_RETRY) {
                        break;
                    }
                    continue;
                }
            }
        } else {
            IdleVerifySelection::default()
        };
        let verify_ready = selection.ready;
        if verify_precedes_backup(due.is_some(), verify_ready, automatic_since_verify) {
            // 有到期备份却仍插队（aging）时，本批不再把「备份已到期」当作中途让位
            // 条件——否则 aging 永远走不完第一批；新到达的前台与手动提交仍然让位。
            let had_due_backup = due.is_some();
            let outcome = run_verify_batch(&app_state, &state, had_due_backup);
            // 一次尝试无论完成、失败还是被抢占，都消耗该空闲窗口的名额。
            idle_window.mark_batch_attempted(window_generation);
            match outcome {
                Ok(()) => {
                    automatic_since_verify = 0;
                    // 校验只改写节点/分支的校验状态，不改变历史图结构。
                    emit_background_completion(
                        &events,
                        &app_state,
                        &state,
                        None,
                        false,
                        OperationOutcome::Succeeded,
                        None,
                    );
                }
                Err(VerifyBatchError::ShuttingDown) => break,
                Err(VerifyBatchError::CrossProcessBusy(error)) => {
                    // 跨进程占用等不到本进程信号，直接短退避，不空转抢锁。
                    log::debug!("idle integrity check yielded to another process: {error}");
                    if !state.wait_scheduler(FOREGROUND_YIELD_BACKOFF) {
                        break;
                    }
                }
                Err(VerifyBatchError::QuotaUnavailable) => {
                    // 长任务配额被占用（前台让位或十倍等待超时）：短退避后重试。
                    log::debug!("idle integrity check could not take a long task permit");
                    if !state.wait_scheduler(CANCEL_RETRY) {
                        break;
                    }
                }
                Err(VerifyBatchError::Infrastructure(error)) => {
                    log::error!("idle integrity batch failed: {error}");
                    if !state.wait_scheduler(ERROR_RETRY) {
                        break;
                    }
                }
            }
            continue;
        }

        if let Some(branch_id) = due {
            let artwork_id = branch_artworks.get(&branch_id).cloned();
            let backup_owner = match acquire_owner(
                &app_state,
                "backup:automatic",
                artwork_id.as_deref(),
            ) {
                Ok(OwnerAttempt::Owned(owner)) => owner,
                // 本进程有前台/交互写者：本轮让位，不写失败也不推进退避。
                Ok(OwnerAttempt::Skipped(root)) => {
                    log::debug!("scheduler yields branch {branch_id} to an in-process writer");
                    if !wait_for_write_gate(&state, &root, artwork_id.as_deref()) {
                        break;
                    }
                    continue;
                }
                // 作品根不可达（外置盘没挂、库文件缺失、权限不足）：不写分支失败、
                // 不推进失败退避，等盘插回来按正常周期恢复。这里也不发完成事件——
                // 没有任何备份真正发生。
                //
                // 但也不能只是每轮重选它：它的 `due_at` 停在过去，会一直占住最早
                // 到期位置，其它到期分支永远拿不到机会。给一份带期限的进程内退避，
                // 让本轮重新选中别的到期分支；没有别的任务时按这个截止时刻等待。
                Ok(OwnerAttempt::Unavailable(_root)) => {
                    let until = now.saturating_add(
                        i64::try_from(UNAVAILABLE_BACKOFF.as_millis()).unwrap_or(i64::MAX),
                    );
                    state.defer_unavailable_branch(&branch_id, until);
                    log::debug!(
                        "automatic backup skipped branch {branch_id}: artwork root is unavailable"
                    );
                    continue;
                }
                Err(error) => {
                    log::warn!(
                        "automatic backup could not take the repository owner lock for branch {branch_id}: {error}"
                    );
                    if !state.wait_scheduler(ERROR_RETRY) {
                        break;
                    }
                    continue;
                }
            };
            let result = state.run_background_task_typed(
                Some(&branch_id),
                artwork_id.as_deref(),
                BackupTaskKind::AutomaticBackup,
                TaskKind::AutomaticBackup,
                |cancel| {
                    let _maintenance = artwork_id
                        .is_none()
                        .then(|| SchedulerMaintenanceEventGuard::new(&events, &app_state));
                    let run = |root: &Path| {
                        run_scheduled_backup(
                            root,
                            &state,
                            &branch_id,
                            due_count,
                            app_state.last_user_activity_ms(),
                            app_state.chunk_write_options(),
                            &cancel,
                            // 后台自动备份的默认标题跟随当前界面语言。
                            app_state.resolved_locale(),
                        )
                    };
                    match artwork_id.as_deref() {
                        Some(artwork_id) => app_state
                            .with_artwork_repository_typed(artwork_id, |root| {
                                run(root).map_err(AppError::from)
                            }),
                        None => app_state
                            .with_ready_repository(|root| run(root).map_err(AppError::from)),
                    }
                },
            );
            drop(backup_owner);
            match result {
                // aging 只统计真正完成的自动备份；让位、跳过与失败都不推进计数。
                Ok(backup) => {
                    automatic_since_verify = automatic_since_verify.saturating_add(1);
                    emit_background_completion(
                        &events,
                        &app_state,
                        &state,
                        artwork_id.as_deref(),
                        backup.created,
                        OperationOutcome::Succeeded,
                        None,
                    );
                }
                Err(error) if error.code() == crate::error::ErrorCode::ShuttingDown => {
                    break;
                }
                Err(error)
                    if matches!(
                        error.text().key(),
                        Some(k) if k == keys::errors::backup::scheduler::NOT_SCHEDULED.as_str()
                            || k == keys::errors::backup::scheduler::SKIPPED.as_str()
                            || k == keys::errors::backup::scheduler::DEFERRED.as_str()
                            || k == keys::errors::backup::scheduler::FOREGROUND_WAITING.as_str()
                            || k == keys::errors::backup::scheduler::USER_ACTIVE.as_str()
                    ) => {}
                Err(error)
                    if error
                        .text()
                        .has_key(keys::errors::backup::scheduler::CANCELLED)
                        || error
                            .text()
                            .has_key(keys::errors::common::OPERATION_CANCELLED)
                        || error
                            .text()
                            .has_key(keys::errors::common::LONG_TASK_QUOTA_TIMEOUT) =>
                {
                    if !state.wait_scheduler(CANCEL_RETRY) {
                        break;
                    }
                }
                // 单分支失败已经按该分支写入 retry_at；立即回到循环顶部处理其它
                // 到期分支，不把整支队列固定停 60 秒。
                Err(error)
                    if error
                        .text()
                        .has_key(keys::errors::backup::scheduler::AUTOMATIC_BACKUP_FAILED) =>
                {
                    log::error!("automatic backup failed for branch {branch_id}: {error}");
                    emit_background_completion(
                        &events,
                        &app_state,
                        &state,
                        artwork_id.as_deref(),
                        false,
                        OperationOutcome::Failed,
                        Some(CommandErrorSummary::from(&error)),
                    );
                }
                Err(error) => {
                    log::error!(
                        "automatic backup scheduler failed for branch {branch_id}: {error}"
                    );
                    if !state.wait_scheduler(ERROR_RETRY) {
                        break;
                    }
                }
            }
            continue;
        }

        let timeout = if selection.blocked {
            // 让位期间由唤醒信号驱动恢复（手动提交结束、窗口状态变化都会唤醒），
            // 不必空转抢锁。
            IDLE_RECHECK
        } else {
            next_due
                .into_iter()
                .chain(selection.next_ready_at)
                .min()
                .map(|at| Duration::from_millis(at.saturating_sub(now) as u64))
                .unwrap_or(IDLE_RECHECK)
                .min(IDLE_RECHECK)
        };
        if !state.wait_scheduler(timeout) {
            break;
        }
    }
}

struct SchedulerMaintenanceEventGuard<'a> {
    events: &'a SharedEventSink,
    repository_key: Option<String>,
}

impl<'a> SchedulerMaintenanceEventGuard<'a> {
    fn new(events: &'a SharedEventSink, app_state: &AppState) -> Self {
        let repository_key = repository_event_key(app_state);
        emit_repository_maintenance(events, repository_key.clone(), true);
        Self {
            events,
            repository_key,
        }
    }
}

impl Drop for SchedulerMaintenanceEventGuard<'_> {
    fn drop(&mut self) {
        emit_repository_maintenance(self.events, self.repository_key.clone(), false);
    }
}

/// 维护事件与完成事件共用同一份仓库 key，事件桥才能按当前仓库过滤；全局事件
/// 不带 key 会被主界面的事件桥丢弃。
fn repository_event_key(app_state: &AppState) -> Option<String> {
    app_state
        .repository_path()
        .ok()
        .flatten()
        .map(|path| display_path(&path))
}

fn emit_repository_maintenance(
    events: &SharedEventSink,
    repository_key: Option<String>,
    active: bool,
) {
    events.emit(&AppEvent::new(
        AppEventKind::RepositoryMaintenanceChanged { active },
        repository_key,
        None,
        Some(OperationDomain::Maintenance),
        active,
        0,
    ));
}

#[derive(Debug)]
enum AutomaticBackupError {
    NotScheduled,
    /// 分支工作文件位于网络位置或设备命名空间，本轮自动备份跳过且不计入失败。
    Skipped,
    /// 分支有待处理的手动提交，本轮自动备份主动让位，不计入失败。
    Deferred,
    /// 有前台命令在等待共享运行锁，本轮自动备份主动让位，不计入失败。
    ForegroundWaiting,
    /// 用户长操作刚结束，静默窗口未满；本轮让位，不计入失败。
    UserActive,
    Cancelled,
    Failed {
        error: AppError,
        disabled: bool,
    },
    Infrastructure(AppError),
}

impl From<AppError> for AutomaticBackupError {
    fn from(error: AppError) -> Self {
        Self::Infrastructure(error)
    }
}

impl From<AutomaticBackupError> for AppError {
    fn from(error: AutomaticBackupError) -> Self {
        match error {
            AutomaticBackupError::NotScheduled => {
                AppError::cancelled(keys::errors::backup::scheduler::NOT_SCHEDULED)
            }
            AutomaticBackupError::Skipped => {
                AppError::cancelled(keys::errors::backup::scheduler::SKIPPED)
            }
            AutomaticBackupError::Deferred => {
                AppError::cancelled(keys::errors::backup::scheduler::DEFERRED)
            }
            AutomaticBackupError::ForegroundWaiting => {
                AppError::cancelled(keys::errors::backup::scheduler::FOREGROUND_WAITING)
            }
            AutomaticBackupError::UserActive => {
                AppError::cancelled(keys::errors::backup::scheduler::USER_ACTIVE)
            }
            AutomaticBackupError::Cancelled => {
                AppError::cancelled(keys::errors::backup::scheduler::CANCELLED)
            }
            AutomaticBackupError::Failed { error, disabled } => {
                if disabled {
                    log::error!("automatic backup disabled after repeated failures: {error}");
                }
                AppError::with_text(
                    crate::error::ErrorCode::OperationFailed,
                    UiText::keyed(keys::errors::backup::scheduler::AUTOMATIC_BACKUP_FAILED)
                        .with_text_param("error", error.text()),
                )
            }
            AutomaticBackupError::Infrastructure(error) => error,
        }
    }
}

impl std::fmt::Display for AutomaticBackupError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let key = match self {
            Self::NotScheduled => Some(keys::errors::backup::scheduler::NOT_SCHEDULED),
            Self::Skipped => Some(keys::errors::backup::scheduler::SKIPPED),
            Self::Deferred => Some(keys::errors::backup::scheduler::DEFERRED),
            Self::ForegroundWaiting => Some(keys::errors::backup::scheduler::FOREGROUND_WAITING),
            Self::UserActive => Some(keys::errors::backup::scheduler::USER_ACTIVE),
            Self::Cancelled => Some(keys::errors::backup::scheduler::CANCELLED),
            Self::Failed { error, .. } | Self::Infrastructure(error) => {
                return error.fmt(formatter);
            }
        };
        formatter.write_str(&UiText::keyed(key.unwrap()).to_string())
    }
}

fn run_scheduled_backup(
    root: &Path,
    state: &BackupState,
    branch_id: &str,
    due_branches: usize,
    last_user_activity_ms: Option<i64>,
    options: ChunkWriteOptions,
    task_cancel: &CancelToken,
    locale: Locale,
) -> Result<BackupCommitResult, AutomaticBackupError> {
    let now = storage::now_ms()?;
    let branch =
        history::load_scheduled(root, branch_id)?.ok_or(AutomaticBackupError::NotScheduled)?;
    let handle = storage::ArtworkHandle::new(root, &branch.artwork_id)?;
    // 无人值守流程的路径资格复查：候选筛选之后、取得运行锁之前分支工作文件可能被
    // 改成网络位置（或仓库由他人构造）。这里再判一次，命中就跳过且不计入失败——
    // 自动备份不应当因为一条路径资格判定而被关闭。
    if let Some(reason) = storage::unattended_source_path_rejection(&branch.source_path) {
        history::record_branch_failure(
            &handle,
            branch_id,
            history::BranchFailure::Ineligible { reason: &reason },
        )?;
        return Err(AutomaticBackupError::Skipped);
    }
    if due_at_ms(&branch, now, state) > now {
        return Err(AutomaticBackupError::NotScheduled);
    }
    // 取锁之后复查用户静默：候选选择与加锁之间用户可能刚完成一次操作。
    // 让位不计入失败，也不推进检查时间。
    if last_user_activity_ms.is_some_and(|last| now.saturating_sub(last) < USER_ACTIVITY_SILENCE_MS)
    {
        return Err(AutomaticBackupError::UserActive);
    }
    // 取得运行锁后再次确认没有待处理的手动提交，防止手动请求在
    // 候选选择与加锁之间到达时仍被自动任务抢先。
    if state.manual_pending(branch_id) {
        return Err(AutomaticBackupError::Deferred);
    }
    // 取得运行锁后复查前台等待登记：有前台命令在等锁时立即让位，既不复核
    // 资格也不占用仓库锁，保证前台命令尽快拿到运行锁。
    if state.foreground_waiting() > 0 {
        return Err(AutomaticBackupError::ForegroundWaiting);
    }
    // 快速检查：分支开启快速检查时，先只比较大小与修改时间；完全一致视为内容
    // 未变化，任何不一致都退回下方全量检查和备份流程。连续命中达到按当前
    // 负载算出的阈值时跳过指纹，主动做一次全量内容确认，收窄整秒盲区。
    // 全局设置只在分支创建时提供初始值，不参与这里的判定。
    let checked_started = Instant::now();
    let mut check_mode = CheckMode::Full;
    let force_audit = if branch.quick_enabled {
        let threshold = audit_threshold(&branch, due_branches, state);
        // 阈值是两次全量确认之间最多允许的检查次数：本次命中后就会达到
        // 阈值时，本次直接做全量，不再放过指纹。
        let force = branch.quick_hit_count.saturating_add(1) >= threshold;
        if force {
            log::info!(
                "backup forced-audit: branch_id={branch_id}, quick_hits={}, threshold={threshold}, due_branches={due_branches}",
                branch.quick_hit_count
            );
        }
        force
    } else {
        false
    };
    if branch.quick_enabled && !force_audit {
        let outcome =
            worker::quick_check_outcome(root, &branch.artwork_id, branch_id).map_err(|error| {
                AutomaticBackupError::Failed {
                    error,
                    disabled: false,
                }
            })?;
        if outcome == worker::QuickCheckOutcome::Unchanged {
            let checked_ms = storage::now_ms()?;
            history::mark_unchanged(&handle, branch_id, checked_ms)?;
            record_check_result(&handle, state, branch_id, checked_started, CheckMode::Quick);
            log::info!("backup quick-unchanged: branch_id={branch_id}");
            return Ok(BackupCommitResult {
                created: false,
                unchanged: true,
                history_id: None,
            });
        }
        check_mode = CheckMode::Fallback;
    }
    // 自动备份只观察自己的任务令牌：前台命令到达时由 `cancel_background` 翻它，
    // 任务自己的 `request_cancel` 也直接落在它上面；不再读「全仓是否有任务被取消」
    // （那会把另一个作品的取消当成自己的）。
    match worker::run_backup_with_locale(
        root,
        &branch.artwork_id,
        branch_id,
        "",
        "automatic",
        task_cancel,
        options,
        locale,
    ) {
        Ok(result) => {
            record_check_result(&handle, state, branch_id, checked_started, check_mode);
            Ok(result)
        }
        Err(worker::BackupRunError::Cancelled) => Err(AutomaticBackupError::Cancelled),
        Err(worker::BackupRunError::Failed(error)) => {
            let failed_ms = storage::now_ms()?;
            let disabled = history::record_branch_failure(
                &handle,
                branch_id,
                history::BranchFailure::Automatic {
                    error: &error,
                    failed_ms,
                },
            )?;
            if disabled {
                log::error!(
                    "automatic backup disabled after repeated failures for branch {branch_id}: {error}"
                );
            }
            Err(AutomaticBackupError::Failed { error, disabled })
        }
    }
}

/// 发一条后台任务完成事件。`structure_changed` 让前端区分「历史图结构变了」
/// 与「只改了状态行」：后者不必重建 mindmap，也不必作废缩略图缓存。
///
/// `completion_revision` 在任务结束之后读取，正常就是本次任务推进出的值。若期间
/// 恰好还有别的任务完成，事件会带上更新的 revision，前端因为找不到中间 revision
/// 的事件而退回完整刷新——不会误判成「只改了状态行」。
fn emit_background_completion(
    events: &SharedEventSink,
    app_state: &AppState,
    state: &BackupState,
    artwork_id: Option<&str>,
    structure_changed: bool,
    outcome: OperationOutcome,
    error: Option<CommandErrorSummary>,
) {
    let repository_key = repository_event_key(app_state);
    let revision = state
        .status()
        .map(|status| status.completion_revision)
        .unwrap_or(0);
    let mut event = AppEvent::new(
        AppEventKind::OperationFinished {
            outcome,
            error,
            artwork_id: artwork_id.map(str::to_owned),
            structure_changed: Some(structure_changed),
        },
        repository_key,
        None,
        Some(OperationDomain::Backup),
        false,
        revision,
    );
    event.phase = Some("backgroundComplete".to_owned());
    events.emit(&event);
}

/// 用户长操作是否仍在冷却期；返回还需要等待的时长。
fn user_activity_wait(app_state: &AppState, now: i64) -> Option<Duration> {
    let last = app_state.last_user_activity_ms()?;
    let ready_at = last.saturating_add(USER_ACTIVITY_SILENCE_MS);
    (ready_at > now).then(|| Duration::from_millis(u64::try_from(ready_at - now).unwrap_or(0)))
}

/// 挂起等待进程内写门释放，返回 `false` 表示应用正在退出。超时后照常返回，
/// 由调用方重新检查闸门。
fn wait_for_write_gate(state: &BackupState, root: &Path, artwork_id: Option<&str>) -> bool {
    let cancel = CancelToken::with_source({
        let state = state.clone();
        move || state.shutting_down()
    });
    repository_lock::wait_for_write_gate_release_scoped(
        root,
        artwork_id,
        WRITE_GATE_RELEASE_TIMEOUT,
        &cancel,
    );
    state.wait_scheduler(Duration::ZERO)
}

/// 记录本次成功检查的耗时与方式：内存值供当前进程立即使用，库值供重启后继续
/// 代价感知，并供分支状态行显示。写库失败只记日志——检查本身已经成功，不应因为
/// 一条调度提示把分支推进失败退避。
fn record_check_result(
    handle: &storage::ArtworkHandle,
    state: &BackupState,
    branch_id: &str,
    started: Instant,
    mode: CheckMode,
) {
    let elapsed = started.elapsed();
    state.record_check_elapsed(branch_id, elapsed);
    let elapsed_ms = i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX);
    if let Err(error) = history::record_check_result(handle, branch_id, elapsed_ms, mode) {
        log::warn!("failed to record check metadata for branch {branch_id}: {error}");
    }
}

/// 调度器一次取锁的结果。
///
/// `Skipped` 表示**本进程**已有前台/交互写者占住闸门，或跨作品屏障正被相反的作用域
/// 占用：后台任务永不排队，本轮直接让位，既不算失败也不推进分支退避。真实跨进程
/// 冲突仍走 `Err`。
///
/// `Unavailable` 表示这个作品的根目录或作品库现在不可达（外置盘没挂、权限不足、
/// 库文件缺失）。它不是这条分支的失败：本轮跳过、不写分支退避，等下一个周期再试，
/// 盘插回来就按正常周期恢复。
enum OwnerAttempt {
    Owned(OwnerGuard),
    /// 本进程有前台/交互写者占位，或屏障不可用。携带仓库根目录，供等待写门释放使用。
    Skipped(PathBuf),
    /// 作品根不可达。携带仓库根目录，仅用于日志与测试断言。
    Unavailable(PathBuf),
}

/// 调度器持有的写入门票，按固定锁序保存三层。
///
/// 两个字段都只为 `Drop` 而存在（释放顺序即字段声明顺序：owner lock 内含进程内
/// 闸门先还、跨作品屏障最后还，保证屏障覆盖整个写入过程）。作品级后台任务取屏障
/// 共享，跨作品任务取独占；这与命令层一致，因此调度器任务不会被整仓备份/全库
/// 扫描插进来，反之亦然。
struct OwnerGuard {
    _owner: Option<Box<RepositoryOwnerLock>>,
    _barrier: Option<BarrierGuard>,
}

/// 调度器每次真正写仓库前取得与命令层相同的跨作品屏障与跨进程 owner lock。
/// 未配置仓库或目录尚未建立时返回空守卫，让候选查询自己给出规范错误。
///
/// 后台优先级 + `Try` 策略：屏障或闸门被本进程占用时立即 [`OwnerAttempt::Skipped`]；
/// 另一个进程持锁时仍原样返回 [`repository_lock::BUSY_MESSAGE`]。
fn acquire_owner(
    app_state: &AppState,
    operation: &str,
    artwork_id: Option<&str>,
) -> Result<OwnerAttempt, AppError> {
    let empty = || {
        OwnerAttempt::Owned(OwnerGuard {
            _owner: None,
            _barrier: None,
        })
    };
    let Some(root) = app_state.repository_path()? else {
        return Ok(empty());
    };
    if !root.is_dir() {
        return Ok(empty());
    }
    // 顺序固定：屏障 → 闸门 → owner lock。反过来会与命令层形成锁序反转。
    let mode = if artwork_id.is_some() {
        BarrierMode::Shared
    } else {
        BarrierMode::Exclusive
    };
    let barrier = match acquire_barrier(&root, mode, WaitPolicy::Try, &CancelToken::standalone()) {
        Ok(barrier) => barrier,
        // `Try` 不会超时也不会被取消；剩下的两类失败都按「本轮让位」处理。
        Err(GateError::Busy | GateError::TimedOut | GateError::Cancelled) => {
            return Ok(OwnerAttempt::Skipped(root));
        }
        Err(GateError::Reentrant) => {
            return Err(AppError::internal(
                keys::errors::backup::scheduler::ACQUIRE_OWNER,
            ));
        }
    };
    match repository_lock::try_acquire(
        &root,
        app_state.process_role(),
        operation,
        artwork_id,
        WritePriority::Background,
    ) {
        Ok(lock) => {
            let artwork_lock = match artwork_id {
                Some(artwork_id) => match repository_lock::ArtworkLock::for_artwork(
                    &root,
                    artwork_id,
                    app_state.process_role(),
                    operation,
                ) {
                    Ok(lock) => lock,
                    // 作品根不可达：这一轮不动它。owner lock 随局部变量释放，
                    // 不写分支失败，也不把盘没挂当成「自动备份失败」。
                    Err(OwnerLockError::ArtworkOffline(_)) => {
                        return Ok(OwnerAttempt::Unavailable(root));
                    }
                    // 同一个作品根被另一个仓库持有：这是需要用户知道的冲突，照旧上抛。
                    Err(error) => return Err(error.into_app_error()),
                },
                None => None,
            };
            Ok(OwnerAttempt::Owned(OwnerGuard {
                _owner: Some(Box::new(lock.with_artwork_lock(artwork_lock))),
                _barrier: Some(barrier),
            }))
        }
        Err(OwnerLockError::InProcessBusy) => Ok(OwnerAttempt::Skipped(root)),
        Err(OwnerLockError::Busy(_)) => Err(AppError::busy(keys::errors::repository_lock::BUSY)),
        Err(OwnerLockError::ArtworkBusy(_)) => {
            Err(AppError::busy(keys::errors::repository_lock::ARTWORK_BUSY))
        }
        Err(OwnerLockError::ArtworkOffline(_)) => Ok(OwnerAttempt::Unavailable(root)),
        Err(error) => Err(error.into_app_error()),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Write, path::Path};

    use super::idle::*;
    use super::policy::*;
    use super::*;
    use crate::history::ScheduledBranch;
    use crate::{
        app::settings::AppSettings,
        repository_lock::{acquire_write_gate, WaitPolicy, WritePriority},
    };

    /// 测试入口：不关心任务令牌的单次自动备份，默认标题按源语言落库。
    fn run_scheduled_backup(
        root: &Path,
        state: &BackupState,
        branch_id: &str,
        due_branches: usize,
        last_user_activity_ms: Option<i64>,
        options: ChunkWriteOptions,
    ) -> Result<BackupCommitResult, AutomaticBackupError> {
        super::run_scheduled_backup(
            root,
            state,
            branch_id,
            due_branches,
            last_user_activity_ms,
            options,
            &CancelToken::standalone(),
            Locale::SOURCE,
        )
    }

    /// 构造一个指向 fixture 仓库的 AppState，供调度器取锁用例使用。
    fn app_state_for(root: &Path, directory: &Path) -> AppState {
        let mut settings = AppSettings::default();
        settings.repository_path = root.to_string_lossy().into_owned();
        AppState::new(
            settings,
            directory.join("settings.json"),
            directory.join("logs"),
            None,
        )
    }

    fn check_metadata(root: &Path, branch_id: &str) -> (Option<String>, Option<i64>) {
        crate::storage::open_repository(root)
            .unwrap()
            .query_row(
                "SELECT last_check_mode, last_check_elapsed_ms FROM branches WHERE id = ?1",
                [branch_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    fn make_due(root: &Path, branch_id: &str) {
        crate::storage::open_repository(root)
            .unwrap()
            .execute(
                "UPDATE branches SET last_check_ms = 1, backup_retry_at_ms = NULL WHERE id = ?1",
                [branch_id],
            )
            .unwrap();
    }

    fn quick_hits(root: &Path, branch_id: &str) -> u32 {
        history::load_scheduled(root, branch_id)
            .unwrap()
            .unwrap()
            .quick_hit_count
    }

    fn handle(root: &Path, artwork_id: &str) -> crate::storage::ArtworkHandle {
        crate::storage::ArtworkHandle::for_test(root, artwork_id)
    }

    fn set_quick_hits(root: &Path, branch_id: &str, hits: u32) {
        crate::storage::open_repository(root)
            .unwrap()
            .execute(
                "UPDATE branches SET quick_hit_count = ?2 WHERE id = ?1",
                rusqlite::params![branch_id, hits],
            )
            .unwrap();
    }

    fn fixture() -> (
        tempfile::TempDir,
        std::path::PathBuf,
        std::path::PathBuf,
        String,
        String,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let source = directory.path().join("artwork.bin");
        fs::File::create(&source)
            .unwrap()
            .write_all(b"scheduled content")
            .unwrap();
        crate::library::initialize(&root).unwrap();
        let artwork =
            crate::library::create_artwork(&root, None, "Artwork", "Main", &source, true).unwrap();
        (
            directory,
            root,
            source,
            artwork.artwork_id,
            artwork.branch_id,
        )
    }

    #[test]
    fn quick_check_marks_unchanged_without_creating_a_node() {
        let (_directory, root, _source, artwork_id, branch_id) = fixture();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        make_due(&root, &branch_id);

        let result = run_scheduled_backup(
            &root,
            &BackupState::default(),
            &branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        )
        .unwrap();

        assert!(!result.created);
        assert!(result.unchanged);
        assert_eq!(
            history::list(&handle(&root, &artwork_id))
                .unwrap()
                .nodes
                .len(),
            1
        );
        let last_check: i64 = crate::storage::open_repository(&root)
            .unwrap()
            .query_row(
                "SELECT last_check_ms FROM branches WHERE id = ?1",
                [&branch_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(last_check > 1);
        let (mode, elapsed) = check_metadata(&root, &branch_id);
        assert_eq!(mode.as_deref(), Some("quick"));
        assert!(elapsed.is_some_and(|value| value >= 0));
        let branch = history::list(&handle(&root, &artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert_eq!(branch.last_check_mode, Some(CheckMode::Quick));
        assert_eq!(branch.last_check_elapsed_ms, elapsed);
        assert_eq!(quick_hits(&root, &branch_id), 1);
    }

    #[test]
    fn quick_hits_accumulate_and_a_full_check_clears_them() {
        let (_directory, root, source, artwork_id, branch_id) = fixture();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();

        make_due(&root, &branch_id);
        run_scheduled_backup(
            &root,
            &BackupState::default(),
            &branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        )
        .unwrap();
        assert_eq!(quick_hits(&root, &branch_id), 1);

        make_due(&root, &branch_id);
        run_scheduled_backup(
            &root,
            &BackupState::default(),
            &branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        )
        .unwrap();
        assert_eq!(quick_hits(&root, &branch_id), 2);

        // 同尺寸但内容不同：指纹不一致退回全量，计数清零。
        fs::write(&source, b"scheduled CONTENT").unwrap();
        make_due(&root, &branch_id);
        run_scheduled_backup(
            &root,
            &BackupState::default(),
            &branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        )
        .unwrap();
        assert_eq!(quick_hits(&root, &branch_id), 0);
    }

    #[test]
    fn reaching_the_audit_threshold_skips_the_quick_check() {
        let (_directory, root, _source, artwork_id, branch_id) = fixture();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        // 空闲小仓库的阈值是 8：已有 7 次命中时，第 8 次检查直接做全量。
        set_quick_hits(&root, &branch_id, 7);
        make_due(&root, &branch_id);

        let result = run_scheduled_backup(
            &root,
            &BackupState::default(),
            &branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        )
        .unwrap();

        // 内容没变，所以不产生节点；但这次走的是全量确认，计数归零。
        assert!(!result.created);
        assert!(result.unchanged);
        assert_eq!(
            history::list(&handle(&root, &artwork_id))
                .unwrap()
                .nodes
                .len(),
            1
        );
        assert_eq!(check_metadata(&root, &branch_id).0.as_deref(), Some("full"));
        assert_eq!(quick_hits(&root, &branch_id), 0);
    }

    #[test]
    fn one_below_the_audit_threshold_still_uses_the_quick_check() {
        let (_directory, root, _source, artwork_id, branch_id) = fixture();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        set_quick_hits(&root, &branch_id, 6);
        make_due(&root, &branch_id);

        let result = run_scheduled_backup(
            &root,
            &BackupState::default(),
            &branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        )
        .unwrap();

        assert!(result.unchanged);
        assert_eq!(
            check_metadata(&root, &branch_id).0.as_deref(),
            Some("quick")
        );
        assert_eq!(quick_hits(&root, &branch_id), 7);
    }

    #[test]
    fn audit_threshold_scales_with_queue_and_source_size() {
        let state = BackupState::default();
        let mut branch = scheduled_branch("audit", Some(0), None);
        branch.quick_enabled = true;
        branch.last_source_size = Some(100 * 1024 * 1024);

        assert_eq!(audit_threshold(&branch, 0, &state), 8);
        assert_eq!(audit_threshold(&branch, 7, &state), 8);
        assert_eq!(audit_threshold(&branch, 8, &state), 16);
        assert_eq!(audit_threshold(&branch, 16, &state), 24);

        // 2 GiB 进入最大尺寸档：目标值 8 × 队列档 × 4。
        branch.last_source_size = Some(2 * 1024 * 1024 * 1024);
        assert_eq!(audit_threshold(&branch, 40, &state), 8 * 4 * 4);
        // 200 条到期时目标值是 8 × 6 × 4 = 192，被 60 分钟间隔的七天上限
        // （168 次）截断。
        assert_eq!(audit_threshold(&branch, 200, &state), 168);
    }

    #[test]
    fn audit_threshold_allows_fewer_than_eight_hits_for_long_intervals() {
        let state = BackupState::default();
        let mut branch = scheduled_branch("audit", Some(0), None);
        branch.quick_enabled = true;
        branch.last_source_size = Some(2 * 1024 * 1024 * 1024);

        // 每日检查：七天上限只允许 7 次，低于基准 8。
        branch.interval_minutes = 24 * 60;
        assert_eq!(audit_threshold(&branch, 0, &state), 7);

        // 每周检查：每轮都必须完整确认。
        branch.interval_minutes = 7 * 24 * 60;
        assert_eq!(audit_threshold(&branch, 0, &state), 1);
    }

    #[test]
    fn full_read_baseline_clears_quick_hit_count() {
        let (_directory, root, _source, artwork_id, branch_id) = fixture();
        set_quick_hits(&root, &branch_id, 5);
        history::record_source_metadata(
            &handle(&root, &artwork_id),
            &branch_id,
            96 * 1024,
            Some(7),
        )
        .unwrap();
        assert_eq!(quick_hits(&root, &branch_id), 0);
    }

    #[test]
    fn audit_factors_use_doubling_steps() {
        assert_eq!(audit_queue_factor(0), 1);
        assert_eq!(audit_queue_factor(7), 1);
        assert_eq!(audit_queue_factor(8), 2);
        assert_eq!(audit_queue_factor(15), 2);
        assert_eq!(audit_queue_factor(16), 3);
        assert_eq!(audit_queue_factor(512), 8);

        let base = AUDIT_SIZE_BASE_BYTES;
        assert_eq!(audit_size_factor(None), 1);
        assert_eq!(audit_size_factor(Some(base)), 1);
        assert_eq!(audit_size_factor(Some(base + 1)), 2);
        assert_eq!(audit_size_factor(Some(base * 2)), 2);
        assert_eq!(audit_size_factor(Some(base * 2 + 1)), 3);
        assert_eq!(audit_size_factor(Some(base * 4)), 3);
        assert_eq!(audit_size_factor(Some(base * 4 + 1)), 4);
        assert_eq!(audit_size_factor(Some(base * 32)), 4);
    }

    #[test]
    fn manual_commit_leaves_the_automatic_check_metadata_alone() {
        let (_directory, root, source, artwork_id, branch_id) = fixture();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        make_due(&root, &branch_id);
        run_scheduled_backup(
            &root,
            &BackupState::default(),
            &branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        )
        .unwrap();
        let recorded = check_metadata(&root, &branch_id);
        assert_eq!(recorded.0.as_deref(), Some("quick"));

        // 手动提交只推进 last_check_ms / last_success_ms，不改写自动检查的两列。
        fs::write(&source, b"manually changed content").unwrap();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "Manual",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        assert_eq!(check_metadata(&root, &branch_id), recorded);
    }

    #[test]
    fn quick_check_falls_back_to_full_backup_when_metadata_changes() {
        let (_directory, root, source, artwork_id, branch_id) = fixture();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        make_due(&root, &branch_id);
        fs::write(&source, b"changed content").unwrap();

        let result = run_scheduled_backup(
            &root,
            &BackupState::default(),
            &branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        )
        .unwrap();

        assert!(result.created);
        assert_eq!(
            history::list(&handle(&root, &artwork_id))
                .unwrap()
                .nodes
                .len(),
            2
        );
        let (mode, elapsed) = check_metadata(&root, &branch_id);
        assert_eq!(mode.as_deref(), Some("fallback"));
        assert!(elapsed.is_some());
    }

    #[test]
    fn branch_quick_flag_uses_the_quick_path() {
        let (_directory, root, _source, artwork_id, branch_id) = fixture();
        let first_id = worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap()
        .history_id
        .unwrap();
        history::update_branch(
            &handle(&root, &artwork_id),
            &branch_id,
            "Main",
            true,
            true,
            10,
            true,
            None,
        )
        .unwrap();
        // 破坏 head snapshot：提交路径不再读回旧快照复检，快速路径更不会打开它；
        // 这里只确认快速路径给出「内容未变化」且不改写节点。
        let original_relative = history::load_node(&handle(&root, &artwork_id), &first_id)
            .unwrap()
            .snapshot_path
            .unwrap();
        let original_path = crate::storage::resolve_path(&root, &original_relative).unwrap();
        let mut damaged = fs::read(&original_path).unwrap();
        *damaged.last_mut().unwrap() ^= 0xff;
        fs::write(&original_path, damaged).unwrap();
        make_due(&root, &branch_id);

        let result = run_scheduled_backup(
            &root,
            &BackupState::default(),
            &branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        )
        .unwrap();

        assert!(!result.created);
        assert!(result.unchanged);
        assert_eq!(
            history::load_node(&handle(&root, &artwork_id), &first_id)
                .unwrap()
                .snapshot_path,
            Some(original_relative)
        );
    }

    #[test]
    fn quick_disabled_branch_runs_the_full_check() {
        let (_directory, root, source, artwork_id, branch_id) = fixture();
        let bytes: Vec<u8> = (0..256 * 1024).map(|index| (index % 251) as u8).collect();
        fs::write(&source, &bytes).unwrap();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        history::update_branch(
            &handle(&root, &artwork_id),
            &branch_id,
            "Main",
            true,
            true,
            10,
            true,
            None,
        )
        .unwrap();

        // 改动落在首尾各 64 KiB 的采样之外，并把 mtime 拨回原值：快速检查会把它
        // 误判为未变化（已记录的盲区），关闭快速检查后的全量路径则必须读到它。
        let modified = fs::metadata(&source).unwrap().modified().unwrap();
        let mut changed = bytes;
        let middle = changed.len() / 2;
        changed[middle] ^= 0xff;
        fs::write(&source, &changed).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .unwrap()
            .set_modified(modified)
            .unwrap();

        make_due(&root, &branch_id);
        let quick = run_scheduled_backup(
            &root,
            &BackupState::default(),
            &branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        )
        .unwrap();
        assert!(!quick.created);
        assert!(quick.unchanged);

        history::update_branch(
            &handle(&root, &artwork_id),
            &branch_id,
            "Main",
            true,
            true,
            10,
            false,
            None,
        )
        .unwrap();
        make_due(&root, &branch_id);
        let full = run_scheduled_backup(
            &root,
            &BackupState::default(),
            &branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        )
        .unwrap();

        assert!(full.created, "关闭快速检查后必须走全量并发现改动");
        assert_eq!(
            history::list(&handle(&root, &artwork_id))
                .unwrap()
                .nodes
                .len(),
            2
        );
        let (mode, elapsed) = check_metadata(&root, &branch_id);
        assert_eq!(mode.as_deref(), Some("full"));
        assert!(elapsed.is_some());
    }

    #[test]
    fn scheduled_backup_yields_to_a_waiting_foreground_command() {
        let (_directory, root, _source, artwork_id, branch_id) = fixture();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        make_due(&root, &branch_id);
        let state = BackupState::default();
        // 模拟一个已登记、仍在等待运行锁的前台命令：后台任务取得运行锁后必须让位，
        // 且不计入失败、不推进检查时间。
        let waiting = state.begin_foreground_wait();

        let yielded =
            run_scheduled_backup(&root, &state, &branch_id, 1, None, ChunkWriteOptions::V1);

        assert!(
            matches!(yielded, Err(AutomaticBackupError::ForegroundWaiting)),
            "{yielded:?}"
        );
        drop(waiting);
        assert_eq!(state.foreground_waiting(), 0);
        let branch = history::list(&handle(&root, &artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert_eq!(branch.consecutive_backup_failures, 0);
        assert!(branch.last_error.is_none());

        let result =
            run_scheduled_backup(&root, &state, &branch_id, 1, None, ChunkWriteOptions::V1)
                .unwrap();
        assert!(result.unchanged);
    }

    #[test]
    fn scheduled_backup_defers_to_a_pending_manual_request() {
        let (_directory, root, _source, artwork_id, branch_id) = fixture();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        make_due(&root, &branch_id);
        let state = BackupState::default();
        state.begin_manual_request(&branch_id);

        let deferred =
            run_scheduled_backup(&root, &state, &branch_id, 1, None, ChunkWriteOptions::V1);

        assert!(matches!(deferred, Err(AutomaticBackupError::Deferred)));
        state.end_manual_request(&branch_id);
        let result =
            run_scheduled_backup(&root, &state, &branch_id, 1, None, ChunkWriteOptions::V1)
                .unwrap();
        assert!(result.unchanged);
    }

    #[test]
    fn execution_recheck_skips_a_branch_disabled_after_selection() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let source = directory.path().join("artwork.bin");
        fs::File::create(&source)
            .unwrap()
            .write_all(b"scheduled content")
            .unwrap();
        crate::library::initialize(&root).unwrap();
        let artwork =
            crate::library::create_artwork(&root, None, "Artwork", "Main", &source, true).unwrap();
        assert!(history::load_scheduled(&root, &artwork.branch_id)
            .unwrap()
            .is_some());

        history::update_branch(
            &handle(&root, &artwork.artwork_id),
            &artwork.branch_id,
            "Main",
            true,
            false,
            10,
            false,
            None,
        )
        .unwrap();
        let result = run_scheduled_backup(
            &root,
            &BackupState::default(),
            &artwork.branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        );

        assert!(matches!(result, Err(AutomaticBackupError::NotScheduled)));
        let branch = history::list(&handle(&root, &artwork.artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert_eq!(branch.consecutive_backup_failures, 0);
        assert!(branch.last_error.is_none());
    }

    #[test]
    fn due_time_widens_the_interval_to_twice_the_last_check() {
        let state = BackupState::default();
        let branch = scheduled_branch("slow", Some(1_000_000), None);
        let nominal = 1_000_000 + 60 * 60 * 1_000 + jitter_ms("slow");
        assert_eq!(due_at_ms(&branch, 0, &state), nominal);

        // 上次检查耗时 2 小时：实际间隔放宽到 4 小时，用户设置的 60 分钟不变。
        state.record_check_elapsed("slow", Duration::from_secs(2 * 60 * 60));
        let widened = due_at_ms(&branch, 0, &state);
        assert_eq!(widened, 1_000_000 + 4 * 60 * 60 * 1_000 + jitter_ms("slow"));
        assert!(widened > nominal);
    }

    #[test]
    fn due_time_uses_the_persisted_elapsed_after_restart() {
        let state = BackupState::default();
        let mut branch = scheduled_branch("slow", Some(1_000_000), None);
        branch.last_check_elapsed_ms = Some(2 * 60 * 60 * 1_000);

        // 进程刚刚重启、内存里还没有记录时，库里的耗时继续把间隔放宽到 4 小时。
        assert_eq!(
            due_at_ms(&branch, 0, &state),
            1_000_000 + 4 * 60 * 60 * 1_000 + jitter_ms("slow")
        );

        // 本进程的新测量优先于库里的旧值。
        state.record_check_elapsed("slow", Duration::from_secs(60));
        assert_eq!(
            due_at_ms(&branch, 0, &state),
            1_000_000 + 60 * 60 * 1_000 + jitter_ms("slow")
        );
    }

    #[test]
    fn user_activity_wait_covers_the_silence_window() {
        let (directory, root, _source, _artwork_id, _branch_id) = fixture();
        let app_state = app_state_for(&root, directory.path());
        assert_eq!(user_activity_wait(&app_state, 1_000), None);

        app_state.note_user_activity();
        let now = storage::now_ms().unwrap();
        let wait = user_activity_wait(&app_state, now).expect("刚写过应仍在冷却期");
        assert!(wait <= Duration::from_millis(USER_ACTIVITY_SILENCE_MS as u64));
        assert_eq!(
            user_activity_wait(&app_state, now + USER_ACTIVITY_SILENCE_MS),
            None
        );
    }

    #[test]
    fn scheduled_backup_defers_while_the_user_just_wrote() {
        let (_directory, root, _source, artwork_id, branch_id) = fixture();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        make_due(&root, &branch_id);
        let state = BackupState::default();
        let now = storage::now_ms().unwrap();

        let deferred = run_scheduled_backup(
            &root,
            &state,
            &branch_id,
            1,
            Some(now),
            ChunkWriteOptions::V1,
        );
        assert!(matches!(deferred, Err(AutomaticBackupError::UserActive)));

        // 让位不算失败，也不推进检查时间。
        let branch = history::list(&handle(&root, &artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert_eq!(branch.consecutive_backup_failures, 0);
        assert!(branch.last_error.is_none());
        let last_check: i64 = crate::storage::open_repository(&root)
            .unwrap()
            .query_row(
                "SELECT last_check_ms FROM branches WHERE id = ?1",
                [&branch_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(last_check, 1);

        // 静默满 10 秒后正常检查，并记下本次耗时供调度器放宽间隔。
        let result = run_scheduled_backup(
            &root,
            &state,
            &branch_id,
            1,
            Some(now - USER_ACTIVITY_SILENCE_MS),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        assert!(result.unchanged);
        assert!(state.check_elapsed(&branch_id).is_some());
    }

    #[derive(Default)]
    struct RecordingSink {
        events: std::sync::Mutex<Vec<AppEvent>>,
    }

    impl crate::app::command_runtime::EventSink for RecordingSink {
        fn emit(&self, event: &AppEvent) {
            self.events.lock().unwrap().push(event.clone());
        }
    }

    #[test]
    fn scheduler_maintenance_guard_emits_active_and_inactive_events() {
        let (directory, root, _, _, _) = fixture();
        let app_state = app_state_for(&root, directory.path());
        let sink = std::sync::Arc::new(RecordingSink::default());
        let events: SharedEventSink = sink.clone();

        {
            let _maintenance = SchedulerMaintenanceEventGuard::new(&events, &app_state);
            let recorded = sink.events.lock().unwrap();
            assert!(matches!(
                recorded.as_slice(),
                [AppEvent {
                    kind: AppEventKind::RepositoryMaintenanceChanged { active: true },
                    ..
                }]
            ));
            assert_eq!(
                recorded[0].repository_key.as_deref(),
                Some(display_path(&root).as_str())
            );
        }

        let recorded = sink.events.lock().unwrap();
        assert!(matches!(
            recorded.as_slice(),
            [
                AppEvent {
                    kind: AppEventKind::RepositoryMaintenanceChanged { active: true },
                    ..
                },
                AppEvent {
                    kind: AppEventKind::RepositoryMaintenanceChanged { active: false },
                    ..
                }
            ]
        ));
        assert_eq!(
            recorded[1].repository_key.as_deref(),
            Some(display_path(&root).as_str())
        );
    }

    #[test]
    fn background_completion_event_carries_artwork_and_structure_flag() {
        let (directory, root, _source, artwork_id, _branch_id) = fixture();
        let app_state = app_state_for(&root, directory.path());
        let state = BackupState::default();
        state
            .run_exclusive(
                None,
                BackupTaskKind::UserOperation,
                || Ok::<_, AppError>(()),
            )
            .unwrap();
        let sink = std::sync::Arc::new(RecordingSink::default());
        let events: SharedEventSink = sink.clone();

        emit_background_completion(
            &events,
            &app_state,
            &state,
            Some(&artwork_id),
            true,
            OperationOutcome::Succeeded,
            None,
        );

        let events = sink.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.domain, Some(OperationDomain::Backup));
        assert_eq!(event.completion_revision, 1);
        assert_eq!(
            event.repository_key.as_deref(),
            Some(display_path(&root).as_str())
        );
        match &event.kind {
            AppEventKind::OperationFinished {
                outcome: OperationOutcome::Succeeded,
                artwork_id: Some(id),
                structure_changed: Some(true),
                ..
            } => assert_eq!(id, &artwork_id),
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn due_time_uses_retry_deadline_without_interval_jitter() {
        let branch = ScheduledBranch {
            id: "branch".into(),
            artwork_id: "artwork".into(),
            source_path: r"C:\work\artwork.bin".into(),
            last_check_ms: Some(10),
            last_check_elapsed_ms: None,
            quick_hit_count: 0,
            last_source_size: None,
            interval_minutes: 120,
            quick_enabled: false,
            retry_at_ms: Some(42),
        };
        assert_eq!(due_at_ms(&branch, 1_000, &BackupState::default()), 42);
    }

    #[test]
    fn scheduled_backup_skips_a_network_work_file_without_counting_a_failure() {
        let (_directory, root, _source, artwork_id, branch_id) = fixture();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        make_due(&root, &branch_id);
        // 手工把工作文件改成 UNC 路径（等价于「打开他人构造的仓库」）。
        crate::storage::open_repository(&root)
            .unwrap()
            .execute(
                "UPDATE branches SET source_path = ?2, source_path_key = ?2 WHERE id = ?1",
                rusqlite::params![&branch_id, r"\\nas\share\artwork.bin"],
            )
            .unwrap();

        let result = run_scheduled_backup(
            &root,
            &BackupState::default(),
            &branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        );

        assert!(
            matches!(result, Err(AutomaticBackupError::Skipped)),
            "{result:?}"
        );
        let branch = history::list(&handle(&root, &artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert!(branch
            .last_error
            .as_ref()
            .is_some_and(|error| error.contains_key(
                crate::i18n::keys::errors::storage::unattended_source_path_rejection::NETWORK
            )));
        assert_eq!(branch.consecutive_backup_failures, 0);
        assert!(branch.backup_enabled);
    }

    #[test]
    fn execution_recheck_skips_a_branch_that_entered_publication() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let source = directory.path().join("artwork.bin");
        let artifact = directory.path().join("final.png");
        fs::write(&source, b"scheduled content").unwrap();
        fs::write(&artifact, b"final content").unwrap();
        crate::library::initialize(&root).unwrap();
        let artwork =
            crate::library::create_artwork(&root, None, "Artwork", "Main", &source, true).unwrap();
        let history_id = worker::run_backup(
            &root,
            &artwork.artwork_id,
            &artwork.branch_id,
            "Initial",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap()
        .history_id
        .unwrap();
        crate::authenticity::store_final_artifact(
            &handle(&root, &artwork.artwork_id),
            &artwork.branch_id,
            &history_id,
            artifact.to_str().unwrap(),
        )
        .unwrap();

        let result = run_scheduled_backup(
            &root,
            &BackupState::default(),
            &artwork.branch_id,
            1,
            None,
            ChunkWriteOptions::V1,
        );

        assert!(matches!(result, Err(AutomaticBackupError::NotScheduled)));
        let branch = history::list(&handle(&root, &artwork.artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert_eq!(branch.consecutive_backup_failures, 0);
        assert!(branch.last_error.is_none());
    }

    #[test]
    fn cancelled_scheduled_backup_does_not_count_as_a_failure() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let source = directory.path().join("artwork.bin");
        fs::write(&source, b"scheduled content").unwrap();
        crate::library::initialize(&root).unwrap();
        let artwork =
            crate::library::create_artwork(&root, None, "Artwork", "Main", &source, true).unwrap();
        let state = BackupState::default();
        let operation_state = state.clone();

        // 取消走后台让位通道（`cancel_background`：前台命令到达时调度器做的事），
        // 而不是全仓取消：自动备份只观察自己的任务令牌。
        let result = state.run_background_task_typed(
            Some(&artwork.branch_id),
            Some(&artwork.artwork_id),
            BackupTaskKind::AutomaticBackup,
            TaskKind::AutomaticBackup,
            |cancel| {
                assert!(operation_state.cancel_background().unwrap());
                super::run_scheduled_backup(
                    &root,
                    &operation_state,
                    &artwork.branch_id,
                    1,
                    None,
                    ChunkWriteOptions::V1,
                    &cancel,
                    Locale::SOURCE,
                )
                .map_err(AppError::from)
            },
        );

        assert!(matches!(
            result,
            Err(error) if error.code() == crate::error::ErrorCode::Cancelled
        ));
        let branch = history::list(&handle(&root, &artwork.artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert_eq!(branch.consecutive_backup_failures, 0);
        assert!(branch.last_error.is_none());
        assert!(branch.backup_enabled);
    }

    fn open_idle_gate() -> IdleVerifyGate {
        IdleVerifyGate {
            paused: false,
            window_idle: true,
            window_consumed: false,
            foreground_waiting: 0,
            manual_pending: false,
        }
    }

    /// 待查节点数。断言用它而不是 `list_pending_verify_nodes(..).len()`：后者带批次
    /// 上限，只用于「按最旧优先取一批」的场景。
    fn pending_verify_count(root: &Path) -> usize {
        history::count_pending_verify_nodes(root).unwrap()
    }

    #[test]
    fn idle_verify_selection_waits_for_repository_silence() {
        let now = 1_000_000;
        let selection = select_idle_verify(true, Some(now - 1_000), now, open_idle_gate());
        assert!(!selection.ready);
        assert_eq!(
            selection.next_ready_at,
            Some(now - 1_000 + IDLE_VERIFY_SILENCE_MS)
        );

        let selection = select_idle_verify(
            true,
            Some(now - IDLE_VERIFY_SILENCE_MS - 1),
            now,
            open_idle_gate(),
        );
        assert!(selection.ready);
        assert!(selection.next_ready_at.is_none());
    }

    #[test]
    fn idle_verify_selection_requires_an_unused_idle_window() {
        let now = 1_000_000;
        // 窗口可见、未最小化。
        let visible = select_idle_verify(
            true,
            None,
            now,
            IdleVerifyGate {
                window_idle: false,
                ..open_idle_gate()
            },
        );
        assert!(visible.blocked);
        assert!(!visible.ready);
        // 本窗口已经用掉一批。
        let consumed = select_idle_verify(
            true,
            None,
            now,
            IdleVerifyGate {
                window_consumed: true,
                ..open_idle_gate()
            },
        );
        assert!(consumed.blocked);
        // 自动备份处于暂停状态。
        let paused = select_idle_verify(
            true,
            None,
            now,
            IdleVerifyGate {
                paused: true,
                ..open_idle_gate()
            },
        );
        assert!(paused.blocked);
        // 有前台命令在等待。
        let foreground = select_idle_verify(
            true,
            None,
            now,
            IdleVerifyGate {
                foreground_waiting: 1,
                ..open_idle_gate()
            },
        );
        assert!(foreground.blocked);
        // 存在待处理的手动提交。
        let manual = select_idle_verify(
            true,
            None,
            now,
            IdleVerifyGate {
                manual_pending: true,
                ..open_idle_gate()
            },
        );
        assert!(manual.blocked);
    }

    #[test]
    fn idle_verify_selection_ignores_an_empty_queue() {
        let selection = select_idle_verify(false, None, 1_000, open_idle_gate());
        assert!(!selection.ready);
        assert!(selection.next_ready_at.is_none());
        assert!(!selection.blocked);
    }

    /// 队列顺序由 SQL 决定：最久未读（`created_ms` 最小）的节点先校验。
    #[test]
    fn pending_verify_nodes_are_listed_oldest_first() {
        let (_directory, root, source, artwork_id, branch_id) = fixture();
        let first_id = commit_node(&root, &artwork_id, &branch_id, "First");
        fs::write(&source, b"changed content").unwrap();
        let second_id = commit_node(&root, &artwork_id, &branch_id, "Second");

        let pending = history::list_pending_verify_nodes(&root, IDLE_VERIFY_BATCH_NODES).unwrap();
        assert_eq!(
            pending
                .iter()
                .map(|target| target.history_id.as_str())
                .collect::<Vec<_>>(),
            [first_id.as_str(), second_id.as_str()]
        );
    }

    #[test]
    fn verification_runs_before_backups_after_four_automatic_runs() {
        // 没有到期备份时，校验始终优先。
        assert!(verify_precedes_backup(false, true, 0));
        // 有到期备份时，连续 3 次自动备份后仍让备份先走。
        assert!(!verify_precedes_backup(true, true, 0));
        assert!(!verify_precedes_backup(
            true,
            true,
            IDLE_VERIFY_AGING_RUNS - 1
        ));
        // 第 4 次自动备份后插队一次校验，避免校验饥饿。
        assert!(verify_precedes_backup(true, true, IDLE_VERIFY_AGING_RUNS));
        // 没有可校验候选时 aging 不占用备份轮次。
        assert!(!verify_precedes_backup(true, false, IDLE_VERIFY_AGING_RUNS));
    }

    fn scheduled_branch(
        id: &str,
        last_check_ms: Option<i64>,
        retry_at_ms: Option<i64>,
    ) -> ScheduledBranch {
        ScheduledBranch {
            id: id.into(),
            artwork_id: format!("artwork-{id}"),
            source_path: r"C:\work\artwork.bin".into(),
            last_check_ms,
            last_check_elapsed_ms: None,
            quick_hit_count: 0,
            last_source_size: None,
            interval_minutes: 60,
            quick_enabled: false,
            retry_at_ms,
        }
    }

    #[test]
    fn due_selection_orders_by_deadline_and_reports_the_next_one() {
        let now = 10_000_000;
        let state = BackupState::default();
        // last_check + 60min + jitter 都远大于 now：用 retry_at 直接给定截止时间，
        // 验证堆按最早到期出队，并平局时按上次检查时间与分支 ID 稳定排序。
        let branches = vec![
            scheduled_branch("later", Some(1), Some(now + 5_000)),
            scheduled_branch("first", Some(1), Some(now - 100)),
            scheduled_branch("tie-a", Some(2), Some(now + 1_000)),
            scheduled_branch("tie-b", Some(1), Some(now + 1_000)),
        ];

        let (due, next_due, due_count) = select_due_branch(branches, now, &state);
        assert_eq!(due.as_deref(), Some("first"));
        assert_eq!(next_due, Some(now - 100));
        assert_eq!(due_count, 1);

        // 下一次调用时已取出的分支不再出现；tie-b 的上次检查更早，先于 tie-a。
        let branches = vec![
            scheduled_branch("tie-a", Some(2), Some(now + 1_000)),
            scheduled_branch("tie-b", Some(1), Some(now + 1_000)),
        ];
        let (due, next_due, due_count) = select_due_branch(branches, now + 1_000, &state);
        assert_eq!(due.as_deref(), Some("tie-b"));
        assert_eq!(next_due, Some(now + 1_000));
        assert_eq!(due_count, 2);
    }

    #[test]
    fn a_failed_branch_backoff_does_not_block_another_due_branch() {
        let now = 10_000_000;
        let state = BackupState::default();
        // failed 分支的 retry_at 在未来（失败退避），不应参与本轮选择；
        // 另一个到期分支仍能被选中，下一次截止仍是 failed 的退避时间。
        let branches = vec![
            scheduled_branch("failed", Some(1), Some(now + 30_000)),
            scheduled_branch("healthy", Some(1), Some(now - 1)),
        ];
        let (due, next_due, due_count) = select_due_branch(branches, now, &state);
        assert_eq!(due.as_deref(), Some("healthy"));
        assert_eq!(next_due, Some(now - 1));
        assert_eq!(due_count, 1);

        let branches = vec![scheduled_branch("failed", Some(1), Some(now + 30_000))];
        let (due, next_due, due_count) = select_due_branch(branches, now, &state);
        assert!(due.is_none());
        assert_eq!(next_due, Some(now + 30_000));
        assert_eq!(due_count, 0);
    }

    #[test]
    fn an_unavailable_branch_backoff_lets_another_due_branch_run() {
        use super::policy::UNAVAILABLE_BACKOFF;

        let now = 10_000_000;
        let state = BackupState::default();
        // offline 分支的 due_at 停在过去（盘拔出后既不写失败也不推进退避）：
        // 没有进程内退避时它每轮都被选中，healthy 永远轮不到。
        state.defer_unavailable_branch(
            "offline",
            now + i64::try_from(UNAVAILABLE_BACKOFF.as_millis()).unwrap(),
        );
        let branches = vec![
            scheduled_branch("offline", Some(1), Some(now - 10_000)),
            scheduled_branch("healthy", Some(1), Some(now - 1)),
        ];
        let (due, next_due, due_count) = select_due_branch(branches, now, &state);
        assert_eq!(due.as_deref(), Some("healthy"));
        assert_eq!(next_due, Some(now - 1));
        assert_eq!(due_count, 1);

        // 只剩离线分支时等待点落在退避截止：不空转，也不把它当成到期任务。
        let branches = vec![scheduled_branch("offline", Some(1), Some(now - 10_000))];
        let (due, next_due, due_count) = select_due_branch(branches, now, &state);
        assert!(due.is_none());
        assert_eq!(next_due, Some(now + UNAVAILABLE_BACKOFF.as_millis() as i64));
        assert_eq!(due_count, 0);

        // 退避到期后重新成为候选：盘插回来就按正常周期恢复。
        let branches = vec![scheduled_branch("offline", Some(1), Some(now - 10_000))];
        let (due, _, due_count) = select_due_branch(
            branches,
            now + UNAVAILABLE_BACKOFF.as_millis() as i64,
            &state,
        );
        assert_eq!(due.as_deref(), Some("offline"));
        assert_eq!(due_count, 1);
    }

    #[test]
    fn a_manual_pending_branch_is_left_to_the_manual_request() {
        let now = 10_000_000;
        let state = BackupState::default();
        state.begin_manual_request("manual");
        let branches = vec![
            scheduled_branch("manual", Some(1), Some(now - 1)),
            scheduled_branch("automatic", Some(1), Some(now + 1_000)),
        ];

        let (due, next_due, due_count) = select_due_branch(branches, now, &state);
        state.end_manual_request("manual");
        assert!(due.is_none());
        assert_eq!(next_due, Some(now + 1_000));
        assert_eq!(due_count, 0);
    }

    #[test]
    fn background_tasks_keep_independent_cancel_tokens() {
        let state = BackupState::default();
        let first = state.begin_task(BackupTaskKind::IdleVerify, Some("a"));
        let second = state.begin_task(BackupTaskKind::IdleVerify, Some("b"));

        first.cancel_token().cancel();
        assert!(first.cancel_token().is_cancelled());
        assert!(!second.cancel_token().is_cancelled());
        assert!(state.cancelled());

        // 完成一个任务不会影响另一个任务的令牌与整体取消状态。
        first.complete();
        assert!(!state.cancelled());
        assert!(!second.cancel_token().is_cancelled());
        second.complete();
        assert!(!state.cancelled());
    }

    #[test]
    fn a_branch_without_head_is_not_queued_for_verification() {
        let (_directory, root, _source, _artwork_id, _branch_id) = fixture();
        // 已建分支但尚未提交：没有任何历史节点，派生队列必须为空。
        assert_eq!(pending_verify_count(&root), 0);
    }

    fn app_state_for_idle_verify(root: &Path, directory: &Path) -> AppState {
        let mut settings = AppSettings::default();
        settings.repository_path = root.to_string_lossy().into_owned();
        settings.idle_integrity_check_enabled = true;
        AppState::new(
            settings,
            directory.join("settings.json"),
            directory.join("logs"),
            None,
        )
    }

    fn commit_node(root: &Path, artwork_id: &str, branch_id: &str, title: &str) -> String {
        worker::run_backup(
            root,
            artwork_id,
            branch_id,
            title,
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap()
        .history_id
        .unwrap()
    }

    /// 把历史写入时间推到 20 分钟前：满足「仓库静默 10 分钟」，同时把分支间隔
    /// 放宽到 60 分钟，避免静默本身让自动备份变成到期。
    fn make_repository_silent(root: &Path) {
        let old = crate::storage::now_ms().unwrap() - 20 * 60 * 1000;
        let connection = crate::storage::open_repository(root).unwrap();
        connection
            .execute("UPDATE history_nodes SET created_ms = ?1", [old])
            .unwrap();
        connection
            .execute(
                "UPDATE branches SET last_check_ms = ?1, last_success_ms = ?1,
                    backup_interval_minutes = 60",
                [old],
            )
            .unwrap();
    }

    fn run_idle_batch(
        root: &Path,
        directory: &Path,
        state: &BackupState,
        had_due_backup: bool,
    ) -> Result<(), VerifyBatchError> {
        let app_state = app_state_for_idle_verify(root, directory);
        run_verify_batch(&app_state, state, had_due_backup)
    }

    #[test]
    fn idle_batch_marks_healthy_nodes_verified() {
        let (directory, root, source, artwork_id, branch_id) = fixture();
        commit_node(&root, &artwork_id, &branch_id, "First");
        fs::write(&source, b"changed content").unwrap();
        commit_node(&root, &artwork_id, &branch_id, "Second");
        make_repository_silent(&root);
        assert_eq!(pending_verify_count(&root), 2);
        assert_eq!(history::count_pending_verify_nodes(&root).unwrap(), 2);

        let state = BackupState::default();
        state.set_window_idle(true);
        run_idle_batch(&root, directory.path(), &state, false).unwrap();

        assert_eq!(pending_verify_count(&root), 0);
        assert_eq!(history::count_pending_verify_nodes(&root).unwrap(), 0);
        let branch = history::list(&handle(&root, &artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert!(branch.verify_error.is_none());
        assert!(branch.verified_ms.is_some());
    }

    #[test]
    fn idle_batch_records_a_failure_on_the_offending_node_and_keeps_going() {
        let (directory, root, source, artwork_id, branch_id) = fixture();
        let first_id = commit_node(&root, &artwork_id, &branch_id, "First");
        fs::write(&source, b"changed content").unwrap();
        let second_id = commit_node(&root, &artwork_id, &branch_id, "Second");
        // 破坏 head snapshot：两个节点都沿这条快照物化，都会失败。
        let record = history::load_node(&handle(&root, &artwork_id), &second_id).unwrap();
        let path = storage::resolve_path(&root, record.snapshot_path.as_deref().unwrap()).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 0xff;
        fs::write(&path, bytes).unwrap();
        make_repository_silent(&root);

        let state = BackupState::default();
        state.set_window_idle(true);
        run_idle_batch(&root, directory.path(), &state, false).unwrap();

        // 失败不阻断批次，也不自动重试：两个节点都退出派生队列并各自记录错误。
        assert_eq!(pending_verify_count(&root), 0);
        let connection = crate::storage::open_repository(&root).unwrap();
        let mut statement = connection
            .prepare("SELECT id, verify_error FROM history_nodes ORDER BY created_ms")
            .unwrap();
        let errors = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(errors.len(), 2);
        // 只有 head 的新快照块损坏；父节点通过 delta 重建时不会读到这个坏块，
        // 因此它仍通过校验——失败恰好定位到携带损坏内容的节点。
        let error_for = |id: &str| {
            errors
                .iter()
                .find(|(node_id, _)| node_id == id)
                .and_then(|(_, error)| error.as_deref())
        };
        assert!(error_for(&first_id).is_none());
        assert!(error_for(&second_id).is_some_and(|error| error.contains(&second_id)));
        let branch = history::list(&handle(&root, &artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert!(branch.verify_error.is_some());
        assert!(branch.verified_ms.is_none());
    }

    #[test]
    fn idle_batch_yields_without_writing_while_foreground_work_waits() {
        let (directory, root, _source, artwork_id, branch_id) = fixture();
        commit_node(&root, &artwork_id, &branch_id, "First");
        make_repository_silent(&root);
        let state = BackupState::default();
        state.set_window_idle(true);

        let waiting = state.begin_foreground_wait();
        run_idle_batch(&root, directory.path(), &state, false).unwrap();
        drop(waiting);

        assert_eq!(pending_verify_count(&root), 1);
        let branch = history::list(&handle(&root, &artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert!(branch.verified_ms.is_none());
    }

    #[test]
    fn idle_batch_requires_an_enabled_setting_and_an_idle_window() {
        let (directory, root, source, artwork_id, branch_id) = fixture();
        commit_node(&root, &artwork_id, &branch_id, "First");
        fs::write(&source, b"changed content").unwrap();
        commit_node(&root, &artwork_id, &branch_id, "Second");
        make_repository_silent(&root);
        let state = BackupState::default();

        // 窗口可见（默认）时绝不自动运行。
        state.set_window_idle(false);
        run_idle_batch(&root, directory.path(), &state, false).unwrap();
        assert_eq!(pending_verify_count(&root), 2);

        // 窗口空闲但设置关闭时同样不运行。
        let app_state = app_state_for(&root, directory.path());
        state.set_window_idle(true);
        run_verify_batch(&app_state, &state, false).unwrap();
        assert_eq!(pending_verify_count(&root), 2);
    }

    #[test]
    fn idle_batch_defers_to_a_due_automatic_backup_unless_aging_allows_it() {
        let (directory, root, _source, artwork_id, branch_id) = fixture();
        commit_node(&root, &artwork_id, &branch_id, "First");
        make_repository_silent(&root);
        make_due(&root, &branch_id);
        let state = BackupState::default();
        state.set_window_idle(true);

        run_idle_batch(&root, directory.path(), &state, false).unwrap();
        assert_eq!(pending_verify_count(&root), 1);

        // aging 插队：即使有到期备份也允许跑完一批。
        run_idle_batch(&root, directory.path(), &state, true).unwrap();
        assert_eq!(pending_verify_count(&root), 0);
    }

    #[test]
    fn branch_status_derives_failure_and_oldest_verification_from_the_chain() {
        let (_directory, root, source, artwork_id, branch_id) = fixture();
        let first_id = commit_node(&root, &artwork_id, &branch_id, "First");
        fs::write(&source, b"changed content").unwrap();
        let second_id = commit_node(&root, &artwork_id, &branch_id, "Second");

        history::mark_node_verified(&handle(&root, &artwork_id), &first_id, 1_000).unwrap();
        history::mark_node_verified(&handle(&root, &artwork_id), &second_id, 2_000).unwrap();
        let branch = history::list(&handle(&root, &artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert_eq!(branch.verified_ms, Some(1_000));
        assert!(branch.verify_error.is_none());

        // 链上任一节点失败 = 分支失败；失败节点同时失去 verified_ms。
        history::mark_node_verify_error(
            &handle(&root, &artwork_id),
            &first_id,
            &UiText::legacy("损坏"),
        )
        .unwrap();
        let branch = history::list(&handle(&root, &artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert_eq!(branch.verify_error.as_ref(), Some(&UiText::legacy("损坏")));
        assert!(branch.verified_ms.is_none());
    }

    #[test]
    fn chain_rewrites_requeue_every_node_of_the_artwork() {
        let (directory, root, _source, artwork_id, branch_id) = fixture();
        let first_id = commit_node(&root, &artwork_id, &branch_id, "First");
        make_repository_silent(&root);
        let state = BackupState::default();
        state.set_window_idle(true);
        run_idle_batch(&root, directory.path(), &state, false).unwrap();
        assert_eq!(pending_verify_count(&root), 0);

        // 建立检查点会改写链的物化语义，按作品粗粒度清空校验状态。
        history::mark_checkpoint(&handle(&root, &artwork_id), &first_id).unwrap();
        assert_eq!(pending_verify_count(&root), 1);
    }

    #[test]
    fn repository_scrub_refreshes_every_node_status() {
        let (_directory, root, source, artwork_id, branch_id) = fixture();
        commit_node(&root, &artwork_id, &branch_id, "First");
        fs::write(&source, b"changed content").unwrap();
        commit_node(&root, &artwork_id, &branch_id, "Second");
        assert_eq!(pending_verify_count(&root), 2);

        let scanned =
            crate::backup::scrub_history(&root, &CancelToken::standalone(), |_, _| {}).unwrap();
        assert_eq!(scanned, 2);
        assert_eq!(pending_verify_count(&root), 0);
        let branch = history::list(&handle(&root, &artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert!(branch.verified_ms.is_some());
        assert!(branch.verify_error.is_none());
    }

    #[test]
    fn repository_scrub_continues_after_a_corrupt_node() {
        let (_directory, root, source, artwork_id, branch_id) = fixture();
        let first_id = commit_node(&root, &artwork_id, &branch_id, "First");
        fs::write(&source, b"changed content").unwrap();
        let second_id = commit_node(&root, &artwork_id, &branch_id, "Second");
        let record = history::load_node(&handle(&root, &artwork_id), &second_id).unwrap();
        let path = storage::resolve_path(&root, record.snapshot_path.as_deref().unwrap()).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 0xff;
        fs::write(&path, bytes).unwrap();

        let error =
            crate::backup::scrub_history(&root, &CancelToken::standalone(), |_, _| {}).unwrap_err();
        assert!(error.to_string().contains(&second_id), "{error}");

        // 失败节点之后仍会继续扫描，并重写每个节点的状态。
        assert_eq!(pending_verify_count(&root), 0);
        assert!(history::load_node(&handle(&root, &artwork_id), &first_id).is_ok());
        let errors = crate::storage::open_repository(&root)
            .unwrap()
            .prepare("SELECT id, verify_error, verified_ms FROM history_nodes")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let first = errors.iter().find(|(id, _, _)| id == &first_id).unwrap();
        let second = errors.iter().find(|(id, _, _)| id == &second_id).unwrap();
        assert!(first.1.is_none() && first.2.is_some());
        assert!(second.1.is_some() && second.2.is_none());
    }

    /// 校验失败的两类必须能分开：文件被删掉算「丢失」，内容被改动算「损坏」。
    /// 归类是节点级 DTO 的派生字段，前端只按它上色。
    #[test]
    fn repository_scrub_separates_missing_files_from_damaged_content() {
        let (_directory, root, source, artwork_id, branch_id) = fixture();
        let missing_id = commit_node(&root, &artwork_id, &branch_id, "First");
        fs::write(&source, b"changed content").unwrap();
        let damaged_id = commit_node(&root, &artwork_id, &branch_id, "Second");
        fs::write(&source, b"third content").unwrap();
        let head_id = commit_node(&root, &artwork_id, &branch_id, "Third");

        // 中间节点改为检查点后持有自己的 snapshot：删掉这份文件，就是「文件不在了」。
        crate::backup::ensure_checkpoint(
            &root,
            &artwork_id,
            &damaged_id,
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        let record = history::load_node(&handle(&root, &artwork_id), &damaged_id).unwrap();
        let snapshot =
            storage::resolve_path(&root, record.snapshot_path.as_deref().unwrap()).unwrap();
        fs::remove_file(&snapshot).unwrap();

        // head 的 snapshot 被改坏：内容级校验能读出来但摘要对不上。
        let head = history::load_node(&handle(&root, &artwork_id), &head_id).unwrap();
        let head_snapshot =
            storage::resolve_path(&root, head.snapshot_path.as_deref().unwrap()).unwrap();
        let mut bytes = fs::read(&head_snapshot).unwrap();
        *bytes.last_mut().unwrap() ^= 0xff;
        fs::write(&head_snapshot, bytes).unwrap();

        crate::backup::scrub_history(&root, &CancelToken::standalone(), |_, _| {}).unwrap_err();

        let listing = history::list(&handle(&root, &artwork_id)).unwrap();
        let node = |id: &str| {
            listing
                .nodes
                .iter()
                .find(|node| node.id == id)
                .expect("节点应当仍在列表里")
        };
        assert_eq!(
            node(&damaged_id).verify_issue,
            Some(history::NodeVerifyIssue::Missing)
        );
        assert_eq!(
            node(&head_id).verify_issue,
            Some(history::NodeVerifyIssue::Damaged)
        );
        // 第一个节点自己的文件未必坏：它的物化起点是上一步的检查点，而那份 snapshot
        // 已经不在了，谁也无法下结论——不能说它坏了，也不能说它好。
        assert_eq!(
            node(&missing_id).verify_issue,
            Some(history::NodeVerifyIssue::Unverifiable)
        );
        assert!(node(&missing_id).verify_error.is_some());
        assert!(node(&missing_id).verified_ms.is_none());
        // 被挡住的文案必须点名挡住它的节点，用户才知道先修哪个。
        let blocked = node(&missing_id).verify_error.as_ref().unwrap().to_string();
        assert!(
            blocked.starts_with(history::VERIFY_UNVERIFIABLE_MARKER),
            "{blocked}"
        );
        assert!(blocked.contains(&damaged_id), "{blocked}");

        // 分支状态行按最严重的一类呈现：「无法检查」单独计数，不混进「无法读取」。
        let branch = listing.branches.first().unwrap();
        assert_eq!(branch.verify_issue, Some(history::NodeVerifyIssue::Missing));
        assert_eq!(branch.verify_failure_count, 2);
        assert_eq!(branch.verify_unverifiable_count, 1);
        assert!(branch.verify_error.is_some());
    }

    /// 一条分支坏掉不该牵连另一条：只有真的读不回来的那个节点被标成丢失，
    /// 它更早的祖先里没有旁路的那个才「无法检查」，其余节点照常确认完好。
    #[test]
    fn repository_scrub_keeps_the_other_branch_healthy_when_one_breaks() {
        let (directory, root, source, artwork_id, branch_id) = fixture();
        let first_id = commit_node(&root, &artwork_id, &branch_id, "A");
        fs::write(&source, b"B content").unwrap();
        let second_id = commit_node(&root, &artwork_id, &branch_id, "B");
        fs::write(&source, b"C content").unwrap();
        let third_id = commit_node(&root, &artwork_id, &branch_id, "C");
        fs::write(&source, b"D content").unwrap();
        let head_id = commit_node(&root, &artwork_id, &branch_id, "D");

        // 从 B 分叉出 A-B-E-F，两条分支共同持有 A、B。分叉先把 B 立为检查点
        // （与 `fork_branch` 用例同一条路径），B 因此有自己的物化起点。
        crate::backup::ensure_checkpoint(
            &root,
            &artwork_id,
            &second_id,
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        let fork_source = directory.path().join("fork.bin");
        fs::write(&fork_source, b"E content").unwrap();
        let fork_branch = history::create_branch(
            &handle(&root, &artwork_id),
            &second_id,
            "Fork",
            &fork_source,
            true,
        )
        .unwrap();
        let fork_first_id = commit_node(&root, &artwork_id, &fork_branch, "E");
        fs::write(&fork_source, b"F content").unwrap();
        let fork_head_id = commit_node(&root, &artwork_id, &fork_branch, "F");

        // 只删掉 D 自己的 snapshot：A、B、C 的文件都还在。
        let record = history::load_node(&handle(&root, &artwork_id), &head_id).unwrap();
        let snapshot =
            storage::resolve_path(&root, record.snapshot_path.as_deref().unwrap()).unwrap();
        fs::remove_file(&snapshot).unwrap();

        crate::backup::scrub_history(&root, &CancelToken::standalone(), |_, _| {}).unwrap_err();

        let listing = history::list(&handle(&root, &artwork_id)).unwrap();
        let issue = |id: &str| {
            listing
                .nodes
                .iter()
                .find(|node| node.id == id)
                .and_then(|node| node.verify_issue)
        };
        assert_eq!(issue(&head_id), Some(history::NodeVerifyIssue::Missing));
        // C 只能从 D 还原，D 的 snapshot 没了就没有第二条路。
        assert_eq!(
            issue(&third_id),
            Some(history::NodeVerifyIssue::Unverifiable)
        );
        // A、B 经 E 那一侧仍可还原，因此确认完好，而不是跟着 D 一起被判死。
        for id in [&first_id, &second_id, &fork_first_id, &fork_head_id] {
            assert_eq!(issue(id), None);
        }
        let verified = |id: &str| {
            listing
                .nodes
                .iter()
                .find(|node| node.id == id)
                .and_then(|node| node.verified_ms)
                .is_some()
        };
        assert!(verified(&first_id) && verified(&second_id));
        assert!(verified(&fork_first_id) && verified(&fork_head_id));

        let branch = |id: &str| listing.branches.iter().find(|item| item.id == id).unwrap();
        let broken = branch(&branch_id);
        assert_eq!(broken.verify_issue, Some(history::NodeVerifyIssue::Missing));
        assert_eq!(broken.verify_failure_count, 1);
        assert_eq!(broken.verify_unverifiable_count, 1);
        let fork = branch(&fork_branch);
        assert!(fork.verify_error.is_none());
        assert!(fork.verified_ms.is_some());
    }

    #[test]
    fn manual_reverify_helpers_cover_the_whole_branch_chain() {
        let (_directory, root, source, artwork_id, branch_id) = fixture();
        let first_id = commit_node(&root, &artwork_id, &branch_id, "First");
        fs::write(&source, b"changed content").unwrap();
        let second_id = commit_node(&root, &artwork_id, &branch_id, "Second");

        assert_eq!(
            history::branch_verification_inventory(&handle(&root, &artwork_id), &branch_id)
                .unwrap()
                .into_iter()
                .map(|node| node.id)
                .collect::<Vec<_>>(),
            [first_id.clone(), second_id.clone()]
        );

        history::mark_node_verify_error(
            &handle(&root, &artwork_id),
            &first_id,
            &UiText::legacy("旧错误"),
        )
        .unwrap();
        history::mark_node_verify_error(
            &handle(&root, &artwork_id),
            &second_id,
            &UiText::legacy("旧错误"),
        )
        .unwrap();
        assert_eq!(pending_verify_count(&root), 0);

        history::clear_branch_verify_errors(&handle(&root, &artwork_id), &branch_id).unwrap();
        assert_eq!(pending_verify_count(&root), 2);
    }

    #[test]
    fn snapshot_creation_requeues_every_node_of_the_artwork() {
        let (directory, root, source, artwork_id, branch_id) = fixture();
        let first_id = commit_node(&root, &artwork_id, &branch_id, "First");
        fs::write(&source, b"changed content").unwrap();
        commit_node(&root, &artwork_id, &branch_id, "Second");
        make_repository_silent(&root);
        let state = BackupState::default();
        state.set_window_idle(true);
        run_idle_batch(&root, directory.path(), &state, false).unwrap();
        assert_eq!(pending_verify_count(&root), 0);

        crate::backup::ensure_checkpoint(
            &root,
            &artwork_id,
            &first_id,
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        assert_eq!(pending_verify_count(&root), 2);
    }

    #[test]
    fn idle_window_tracker_allows_one_batch_per_idle_period() {
        let mut tracker = IdleWindowTracker::default();
        assert_eq!(tracker.observe(false), (0, false));
        let (generation, consumed) = tracker.observe(true);
        assert!(!consumed);
        tracker.mark_batch_attempted(generation);
        assert_eq!(tracker.observe(true), (generation, true));

        // 窗口重新可见再隐藏才开启新窗口。
        assert_eq!(tracker.observe(false), (generation, false));
        let (next_generation, consumed) = tracker.observe(true);
        assert_ne!(next_generation, generation);
        assert!(!consumed);
    }

    /// 后台任务不排队：本进程的写者持有写入闸门时，本轮取锁必须得到 `Skipped`
    /// （让位退避），而不是一次「跨进程占用」失败，分支记录也不得被写坏。
    #[test]
    fn the_scheduler_skips_the_round_while_an_in_process_writer_holds_the_gate() {
        let (directory, root, _source, artwork_id, _branch_id) = fixture();
        let app_state = app_state_for(&root, directory.path());

        // 本进程的前台/交互写者占住闸门（不取跨进程锁，模拟正写到一半）。
        // 持锁必须在另一个线程：闸门刻意不可重入，同线程再取会被断言拦下。
        let (acquired_tx, acquired_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder_root = root.clone();
        let holder = std::thread::spawn(move || {
            let guard = acquire_write_gate(
                &holder_root,
                WritePriority::Interactive,
                WaitPolicy::Try,
                &CancelToken::standalone(),
            )
            .unwrap();
            acquired_tx.send(()).unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
            drop(guard);
        });
        acquired_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("持有闸门的线程未启动");

        assert!(
            matches!(
                acquire_owner(&app_state, "backup:automatic", None),
                Ok(OwnerAttempt::Skipped(_))
            ),
            "进程内写者占位时后台必须跳过，而不是等锁或报错"
        );

        // 跳过不等于失败：分支记录保持干净，退避也不推进。
        let branch = history::list(&handle(&root, &artwork_id))
            .unwrap()
            .branches
            .remove(0);
        assert_eq!(branch.consecutive_backup_failures, 0);
        assert!(branch.last_error.is_none());

        release_tx.send(()).unwrap();
        holder.join().unwrap();
        // 闸门空闲后后台重新可以取锁。
        match acquire_owner(&app_state, "backup:automatic", None) {
            Ok(OwnerAttempt::Owned(_)) => {}
            other => panic!(
                "闸门空闲后后台应能取锁（is_owned={}）",
                matches!(other, Ok(OwnerAttempt::Owned(_)))
            ),
        }
    }

    /// 空闲校验按作品取共享屏障：它在一个作品上运行时，另一个作品的写者不必等
    /// 这一批校验结束（旧的全仓独占屏障会让对方一直排到批次跑完）。
    #[test]
    fn an_idle_verify_on_one_artwork_does_not_block_another_artworks_writer() {
        let (directory, root, source, artwork_a, _branch_a) = fixture();
        let artwork_b =
            crate::library::create_artwork(&root, None, "Another artwork", "Main", &source, true)
                .unwrap();
        let app_state = app_state_for_idle_verify(&root, directory.path());

        // 对应「批次正在作品 A 上跑」：作品级 owner lock + 共享屏障都由这一份守卫持有。
        let verify_guard = match acquire_owner(&app_state, "backup:idleVerify", Some(&artwork_a)) {
            Ok(OwnerAttempt::Owned(owner)) => owner,
            other => panic!(
                "校验开始前应能取到作品 A 的锁（is_owned={}）",
                matches!(other, Ok(OwnerAttempt::Owned(_)))
            ),
        };
        match acquire_owner(&app_state, "pinBoard:save", Some(&artwork_b.artwork_id)) {
            Ok(OwnerAttempt::Owned(owner)) => drop(owner),
            other => panic!(
                "作品 B 的写不得等待作品 A 的空闲校验（is_owned={}）",
                matches!(other, Ok(OwnerAttempt::Owned(_)))
            ),
        }
        drop(verify_guard);
    }

    /// 外置作品离线（盘没挂、作品库不在）时调度器本轮跳过：归为 `Unavailable`，
    /// 不取锁、不开库，因此也不会写任何分支失败退避。
    #[test]
    fn an_offline_artwork_is_skipped_without_recording_a_failure() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize_v7(&root).unwrap();
        let artwork = crate::library::create_artwork(
            &root,
            None,
            "External artwork",
            "Main",
            Path::new(""),
            false,
        )
        .unwrap();
        // 作品根指向一个还没有作品库的目录：外置盘未挂载的典型形状。
        let unmounted = directory.path().join("unmounted-artwork");
        fs::create_dir_all(&unmounted).unwrap();
        crate::storage::open_repository(&root)
            .unwrap()
            .execute(
                "UPDATE artworks SET storage_root = ?1 WHERE id = ?2",
                rusqlite::params![unmounted.to_string_lossy().into_owned(), artwork.artwork_id],
            )
            .unwrap();
        crate::storage::invalidate_artwork_roots(&root);

        let app_state = app_state_for(&root, directory.path());
        match acquire_owner(&app_state, "backup:automatic", Some(&artwork.artwork_id)) {
            Ok(OwnerAttempt::Unavailable(reported)) => assert_eq!(reported, root),
            other => panic!(
                "离线作品必须归为 Unavailable（is_owned={}, is_skipped={}）",
                matches!(other, Ok(OwnerAttempt::Owned(_))),
                matches!(other, Ok(OwnerAttempt::Skipped(_)))
            ),
        }
        // 离线不取锁、不开库：作品根目录里不得留下运行时文件或分支库。
        assert_eq!(
            fs::read_dir(&unmounted).unwrap().count(),
            0,
            "离线作品根不得被写入任何文件"
        );
    }

    /// v7 作品根离线时，空闲校验命中该作品后登记 5 分钟作品级退避，退避窗口内
    /// 不再为它开库（作品根目录保持空）。
    #[test]
    fn idle_verify_backs_off_an_unavailable_artwork_for_five_minutes() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let source = directory.path().join("artwork.bin");
        fs::write(&source, b"backup content").unwrap();
        crate::library::initialize_v7(&root).unwrap();
        let artwork =
            crate::library::create_artwork(&root, None, "Artwork", "Main", &source, true).unwrap();
        // 造一个有待校验节点、且仓库已静默的作品，使其进入摘要候选。
        worker::run_backup(
            &root,
            &artwork.artwork_id,
            &artwork.branch_id,
            "Initial",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        let old = crate::storage::now_ms().unwrap() - 20 * 60 * 1000;
        {
            let handle = crate::storage::ArtworkHandle::new(&root, &artwork.artwork_id).unwrap();
            let connection = handle.open_data().unwrap();
            connection
                .execute("UPDATE history_nodes SET created_ms = ?1", [old])
                .unwrap();
            drop(connection);
            crate::history::refresh_schedule_summary(&handle).unwrap();
        }
        assert_eq!(
            crate::history::pending_verify_artworks(&root).unwrap(),
            vec![artwork.artwork_id.clone()],
            "回写摘要后该作品应成为候选"
        );

        // 作品根指向一个没有作品库的空目录：外置盘未挂载的典型形状。
        let unmounted = directory.path().join("unmounted-artwork");
        fs::create_dir_all(&unmounted).unwrap();
        crate::storage::open_repository(&root)
            .unwrap()
            .execute(
                "UPDATE artworks SET storage_root = ?1 WHERE id = ?2",
                rusqlite::params![unmounted.to_string_lossy().into_owned(), artwork.artwork_id],
            )
            .unwrap();
        crate::storage::invalidate_artwork_roots(&root);

        let app_state = app_state_for_idle_verify(&root, directory.path());
        let state = BackupState::default();
        state.set_window_idle(true);
        // had_due_backup=true 只跳过「有到期自动备份」这一条门控，静默门控仍然生效。
        run_verify_batch(&app_state, &state, true).unwrap();

        let now = crate::storage::now_ms().unwrap();
        let until = state.unavailable_until_artwork(&artwork.artwork_id, now);
        assert!(until.is_some(), "命中离线作品后应登记作品级退避");
        assert_eq!(
            fs::read_dir(&unmounted).unwrap().count(),
            0,
            "退避窗口内不得为离线作品根开库"
        );

        // 窗口内再跑一批仍跳过：不重复撞击离线盘，退避截止不刷新。
        run_verify_batch(&app_state, &state, true).unwrap();
        let now = crate::storage::now_ms().unwrap();
        assert_eq!(
            state.unavailable_until_artwork(&artwork.artwork_id, now),
            until,
            "退避窗口内应继续跳过该作品"
        );
        assert_eq!(fs::read_dir(&unmounted).unwrap().count(), 0);
    }
}
