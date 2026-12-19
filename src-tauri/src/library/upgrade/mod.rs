//! 仓库升级执行器：暂存构建、单点提交、回退与自检。
//!
//! 流程见计划 §5.3 / §5.4：在 `<仓库>/.upgrade/<uuid>/` 构建 v7 根库与作品库，
//! 构建期间旧根库与载荷保持可用；全部成功时自动提交，失败时停在待决策状态，
//! 由调用方显式选择回退或继续。提交点只有「根库带备份的原子替换」一处。
//!
//! 这一层只编排批 3 的探测、源库准备、拆库与校验，并补齐：
//! - 维护租约（拒绝其它进程在升级期间打开仓库）；
//! - 源根库指纹与作品载荷指纹（提交前复检）；
//! - 磁盘预检、提交授权、批次标识、`done.json`；
//! - 中断恢复与启动残留清理；
//! - 首次打开自检与根库投影重放。
//!
//! 开始界面（批 5）负责把这里的动作接到启动路由与用户决策上；headless 的
//! `upgrade-repository` 与 `run_startup_upgrade` 共用同一份执行器，差别只在
//! 进度与取消的来源。

mod fault;
mod fingerprint;
mod state;

#[cfg(test)]
mod tests;

use crate::error::{keys, AppError};
use crate::i18n::{decode_stored, UiKey, UiText};
use std::{fs, path::Path};

use serde::Serialize;

use crate::{
    cancel::CancelToken, platform::file as platform_file, repository_lock::MaintenanceLease,
    storage,
};

/// 暂存阶段。开始界面据此区分「构建中断」与「等待决策/待提交」。
pub(crate) use self::state::UpgradePhase;

use self::{
    fingerprint::{DatabaseFingerprint, PayloadFingerprint},
    state::{
        CommitAuthorization, DoneMarker, Staging, UpgradeFailure, UpgradeState,
        WORKING_COPY_FILE_NAME,
    },
};

use super::schema;

/// 升级目标版本（每作品一库）。
pub(crate) const TARGET_SCHEMA_VERSION: i64 = storage::SPLIT_SCHEMA_VERSION;
/// 旧版单库格式的版本号（v6）：这一版根库可以直接拆库，更旧的源库要先在工作
/// 副本上跑完冻结迁移链。升级目标见 [`TARGET_SCHEMA_VERSION`]。
const CURRENT_SOURCE_VERSION: i64 = schema::SCHEMA_VERSION;
/// 磁盘预检的固定余量。
const DISK_SPACE_MARGIN_BYTES: u64 = 64 * 1024 * 1024;

/// 调用方希望升级执行器做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpgradeAction {
    /// 只报告当前版本与暂存状态，不写任何东西。
    Status,
    /// 构建暂存；全部成功则提交，有失败则停在待决策状态。
    Build,
    /// 丢弃升级暂存，回到旧仓库。
    Rollback,
    /// 继续提交已有暂存（或本次构建）中的成功作品；失败作品只保留载荷。
    Continue,
}

impl UpgradeAction {
    pub(crate) fn parse(value: &str) -> Result<Self, AppError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "status" => Ok(Self::Status),
            "build" => Ok(Self::Build),
            "rollback" => Ok(Self::Rollback),
            "continue" => Ok(Self::Continue),
            other => Err(AppError::invalid_input(
                keys::errors::library::upgrade::r#mod::INVALID_ACTION,
            )
            .with_param("decision", format!("{other:?}"))),
        }
    }
}

/// 一次升级请求。`Continue` 必须同时给出 `delete_old_version`，对应计划里
/// 「继续并删除旧版」的危险确认。
#[derive(Debug, Clone)]
pub(crate) struct UpgradeRequest {
    pub(crate) action: UpgradeAction,
    pub(crate) delete_old_version: bool,
    /// 允许接管心跳过期的维护租约；需要调用方先取得用户确认。
    pub(crate) take_over_expired_lease: bool,
    /// 自检通过后立即删除暂存里的旧根库。默认保留，等首次打开正常退出时清理。
    pub(crate) cleanup_old_root: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum UpgradeStatus {
    /// 只读状态报告。
    Status,
    Committed,
    CommittedWithFailures,
    DecisionRequired,
    RolledBack,
    NothingToRollBack,
    AlreadyUpgraded,
}

/// 待决策/待恢复的暂存摘要，供开始界面与 headless 直接消费。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingUpgrade {
    pub(crate) batch_id: String,
    pub(crate) phase: UpgradePhase,
    pub(crate) source_version: i64,
    pub(crate) migrated: Vec<String>,
    pub(crate) failed: Vec<UpgradeFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) authorization: Option<CommitAuthorization>,
    pub(crate) staging_path: String,
    pub(crate) committed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpgradeSelfCheck {
    pub(crate) passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<UiText>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpgradeReport {
    pub(crate) status: UpgradeStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) batch_id: Option<String>,
    pub(crate) source_version: i64,
    pub(crate) target_version: i64,
    pub(crate) migrated: Vec<String>,
    pub(crate) failed: Vec<UpgradeFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) authorization: Option<CommitAuthorization>,
    /// 暂存里的 `old-root.sqlite3` 是否仍在（新版本首次打开自检通过、正常退出后删除）。
    pub(crate) old_root_kept: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) self_check: Option<UpgradeSelfCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pending: Option<PendingUpgrade>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) notes: Vec<UiText>,
}

impl UpgradeReport {
    fn new(status: UpgradeStatus) -> Self {
        Self {
            status,
            batch_id: None,
            source_version: 0,
            target_version: TARGET_SCHEMA_VERSION,
            migrated: Vec::new(),
            failed: Vec::new(),
            authorization: None,
            old_root_kept: false,
            self_check: None,
            pending: None,
            notes: Vec::new(),
        }
    }
}

/// 执行一次升级动作。`progress` 只接收阶段名与累计进度，不参与调度。
pub(crate) fn run(
    root: &Path,
    request: &UpgradeRequest,
    progress: &dyn Fn(UiKey, u64, u64),
    cancel: &CancelToken,
) -> Result<UpgradeReport, AppError> {
    if !root.is_dir() {
        return Err(AppError::internal(
            keys::errors::library::upgrade::r#mod::ROOT_MISSING,
        ));
    }
    let version = storage::repository_schema_version(root)?;
    if version > TARGET_SCHEMA_VERSION {
        return Err(AppError::repository_invalid(
            keys::errors::library::upgrade::r#mod::NEWER_SCHEMA,
        )
        .with_param("version", version));
    }

    match request.action {
        UpgradeAction::Status => return status_report(root, version),
        UpgradeAction::Rollback => {
            if version == TARGET_SCHEMA_VERSION {
                return Err(AppError::conflict(
                    keys::errors::library::upgrade::r#mod::ALREADY_COMMITTED_NO_ROLLBACK,
                ));
            }
            return rollback(root, request);
        }
        UpgradeAction::Build | UpgradeAction::Continue => {}
    }

    if request.action == UpgradeAction::Continue && !request.delete_old_version {
        return Err(AppError::invalid_input(
            keys::errors::library::upgrade::r#mod::CONTINUE_NEEDS_DELETE_OLD,
        ));
    }
    if version == TARGET_SCHEMA_VERSION {
        return already_upgraded(root, request, progress);
    }

    let existing = state::find_staging(root)?;
    let batch_id = existing
        .as_ref()
        .map(|staging| staging.batch_id.clone())
        .unwrap_or_else(storage::new_id);
    let lease =
        MaintenanceLease::acquire(root, "upgrade", &batch_id, request.take_over_expired_lease)
            .map_err(|error| error.into_app_error())?;

    // 进入租约后再清理构建阶段的中断残留，避免与另一个执行器竞争。
    state::cleanup_stale_residue(root)?;
    let existing = state::find_staging(root)?;

    let probe = schema::probe(root)?;
    let source_version = probe.version;
    let source_database = storage::database_path(root);
    let source_root = DatabaseFingerprint::capture(&source_database)?;
    let payload = PayloadFingerprint::capture(root)?;
    fault::hit(fault::AFTER_PROBE)?;

    if let Some(staging) = existing {
        if staging.done.is_some() {
            return Err(AppError::internal(
                keys::errors::library::upgrade::r#mod::DONE_MARKER_ROOT_OLD,
            ));
        }
        let mut current = staging.state.clone().ok_or(AppError::internal(
            keys::errors::library::upgrade::r#mod::STAGING_MISSING_STATE,
        ))?;
        if current.source_root != source_root {
            log::warn!(
                "{}",
                UiText::keyed(keys::errors::library::upgrade::r#mod::STAGING_EXPIRED)
                    .with_param("batch", &staging.batch_id)
            );
            // 提交已开始时暂存里记着已移进 `artworks/` 的作品库：丢弃暂存前先清掉它们，
            // 否则重建后的提交会撞上残留的作品库，而线索随暂存一起消失。
            discard_staging(root, &staging, &current, &lease)?;
        } else {
            match current.phase {
                UpgradePhase::Building => {
                    discard_staging(root, &staging, &current, &lease)?;
                }
                UpgradePhase::AwaitingDecision => {
                    if request.action == UpgradeAction::Build {
                        return Ok(report_from_state(
                            UpgradeStatus::DecisionRequired,
                            &staging,
                            &current,
                        ));
                    }
                    current.authorization = Some(CommitAuthorization::User);
                    current.phase = UpgradePhase::ReadyToCommit;
                    current.touch(storage::now_ms()?);
                    state::save_state(&staging.directory, &current)?;
                    return commit(root, staging, current, request, progress, &lease);
                }
                UpgradePhase::ReadyToCommit => {
                    if request.action == UpgradeAction::Continue {
                        current.authorization = Some(CommitAuthorization::User);
                        current.phase = UpgradePhase::ReadyToCommit;
                        current.touch(storage::now_ms()?);
                        state::save_state(&staging.directory, &current)?;
                    }
                    if current.authorization.is_none() {
                        return Err(AppError::conflict(
                            keys::errors::library::upgrade::r#mod::STAGING_NO_AUTH,
                        ));
                    }
                    return commit(root, staging, current, request, progress, &lease);
                }
                UpgradePhase::CommitStarted | UpgradePhase::Committed => {
                    if current.authorization.is_some() {
                        return commit(root, staging, current, request, progress, &lease);
                    }
                    rollback_staging(root, &staging, Some(&current), &lease)?;
                    let mut report = UpgradeReport::new(UpgradeStatus::RolledBack);
                    report.batch_id = Some(staging.batch_id.clone());
                    report.source_version = current.source_version;
                    report.migrated = current.migrated.clone();
                    report.failed = current.failed.clone();
                    report.notes.push(UiText::keyed(
                        keys::errors::library::upgrade::r#mod::PREVIOUS_COMMIT_UNAUTHORIZED,
                    ));
                    return Ok(report);
                }
            }
        }
    }

    // 全新构建。
    ensure_disk_space(root, source_version, &source_root)?;
    fault::hit(fault::AFTER_DISK_CHECK)?;
    let directory = state::create_staging(root, &batch_id)?;
    let now = storage::now_ms()?;
    let mut current =
        UpgradeState::new(batch_id.clone(), source_version, source_root, payload, now);
    state::save_state(&directory, &current)?;

    progress(
        keys::progress::upgrade::SPLITTING_ARTWORKS,
        0,
        probe.artwork_ids.len() as u64,
    );
    ensure_not_cancelled(cancel)?;
    let split = build_staging(
        root,
        &directory,
        &batch_id,
        source_version,
        probe.artwork_ids.len(),
        progress,
        cancel,
    )?;
    fault::hit(fault::AFTER_SPLIT)?;
    progress(
        keys::progress::upgrade::SPLITTING_ARTWORKS,
        probe.artwork_ids.len() as u64,
        probe.artwork_ids.len() as u64,
    );

    current.migrated = split.migrated.clone();
    current.failed = split
        .failed
        .iter()
        .map(|failure| UpgradeFailure {
            artwork_id: failure.artwork_id.clone(),
            reason: failure.reason.clone(),
        })
        .collect();
    current.touch(storage::now_ms()?);
    if current.failed.is_empty() {
        current.authorization = Some(CommitAuthorization::Auto);
        current.phase = UpgradePhase::ReadyToCommit;
    } else {
        current.phase = UpgradePhase::AwaitingDecision;
    }
    state::save_state(&directory, &current)?;

    let staging = Staging {
        directory,
        batch_id,
        state: Some(current.clone()),
        done: None,
    };
    if !current.failed.is_empty() {
        match request.action {
            UpgradeAction::Build => {
                return Ok(report_from_state(
                    UpgradeStatus::DecisionRequired,
                    &staging,
                    &current,
                ));
            }
            UpgradeAction::Continue => {
                current.authorization = Some(CommitAuthorization::User);
                current.phase = UpgradePhase::ReadyToCommit;
                current.touch(storage::now_ms()?);
                state::save_state(&staging.directory, &current)?;
                return commit(root, staging, current, request, progress, &lease);
            }
            _ => unreachable!(),
        }
    }
    commit(root, staging, current, request, progress, &lease)
}

/// 只读探测入口：报告当前版本、暂存阶段与需要决策的失败作品，不写任何东西。
///
/// 开始界面用它区分「旧版本可直接升级」与「上次升级停在待决策/待提交」。
pub(crate) fn status(root: &Path) -> Result<UpgradeReport, AppError> {
    let version = storage::repository_schema_version(root)?;
    if version > TARGET_SCHEMA_VERSION {
        return Err(AppError::repository_invalid(
            keys::errors::library::upgrade::r#mod::NEWER_SCHEMA,
        )
        .with_param("version", version));
    }
    status_report(root, version)
}

/// 只读状态：当前版本、暂存阶段与需要决策的失败作品。
fn status_report(root: &Path, version: i64) -> Result<UpgradeReport, AppError> {
    let staging = state::find_staging(root)?;
    let mut report = UpgradeReport::new(UpgradeStatus::Status);
    report.target_version = TARGET_SCHEMA_VERSION;
    if version == TARGET_SCHEMA_VERSION {
        report.batch_id = state::read_root_batch_id(root)?;
        report.old_root_kept = staging
            .as_ref()
            .is_some_and(|staging| staging.old_root_path().is_file());
    }
    if let Some(staging) = staging {
        report.old_root_kept = staging.old_root_path().is_file();
        if let Some(current) = &staging.state {
            report.source_version = current.source_version;
            report.migrated = current.migrated.clone();
            report.failed = current.failed.clone();
            report.authorization = current.authorization;
            report.pending = Some(PendingUpgrade {
                batch_id: current.batch_id.clone(),
                phase: current.phase,
                source_version: current.source_version,
                migrated: current.migrated.clone(),
                failed: current.failed.clone(),
                authorization: current.authorization,
                staging_path: crate::platform::path::display_path(&staging.directory),
                committed: staging.done.is_some(),
            });
        } else if let Some(done) = &staging.done {
            report.batch_id = Some(done.batch_id.clone());
            report.pending = Some(PendingUpgrade {
                batch_id: staging.batch_id.clone(),
                phase: UpgradePhase::Committed,
                source_version: 0,
                migrated: Vec::new(),
                failed: Vec::new(),
                authorization: None,
                staging_path: crate::platform::path::display_path(&staging.directory),
                committed: true,
            });
        } else {
            report.notes.push(UiText::keyed(
                keys::errors::library::upgrade::r#mod::ORPHAN_STAGING_NOTE,
            ));
        }
    }
    if version == TARGET_SCHEMA_VERSION {
        if report.source_version == 0 {
            report.source_version = TARGET_SCHEMA_VERSION;
        }
        if report.failed.is_empty() {
            report.failed = failed_artworks_in_root(root)?;
        }
    }
    Ok(report)
}

fn failed_artworks_in_root(root: &Path) -> Result<Vec<UpgradeFailure>, AppError> {
    let connection = storage::open_repository(root)?;
    let mut statement = connection
        .prepare(
            "SELECT id, migration_failed_reason FROM artworks
              WHERE migration_failed_reason IS NOT NULL
              ORDER BY id",
        )
        .map_err(storage::database_error)?;
    let failures = statement
        .query_map([], |row| {
            let raw: String = row.get(1)?;
            Ok(UpgradeFailure {
                artwork_id: row.get(0)?,
                reason: decode_stored(&raw),
            })
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(failures)
}

fn already_upgraded(
    root: &Path,
    request: &UpgradeRequest,
    progress: &dyn Fn(UiKey, u64, u64),
) -> Result<UpgradeReport, AppError> {
    let active = state::read_root_batch_id(root)?;
    let mut staging = state::find_staging(root)?;
    // 根库已经替换、但进程在写 done.json 之前中断：以根库批次标识为准补写标记。
    // `Committed` 也必须算——状态写成 `Committed` 后 `save_done` 失败只记 warn，
    // 漏掉这一档会让暂存（连同旧根库备份）永远等不到正常退出的清理。阶段在这里只
    // 用来确认提交确实发生过：根库批次标识与暂存一致时，两档都意味着根库已替换。
    if let (Some(staging), Some(current)) = (staging.as_mut(), active.as_ref()) {
        if staging.done.is_none()
            && current == &staging.batch_id
            && staging.state.as_ref().is_some_and(|state| {
                matches!(
                    state.phase,
                    UpgradePhase::CommitStarted | UpgradePhase::Committed
                )
            })
        {
            let done = DoneMarker {
                batch_id: staging.batch_id.clone(),
                committed_ms: storage::now_ms()?,
            };
            if let Err(error) = state::save_done(&staging.directory, &done) {
                log::warn!("补写升级完成标记失败：{error}");
            } else {
                staging.done = Some(done);
            }
        }
    }

    let mut report = UpgradeReport::new(UpgradeStatus::AlreadyUpgraded);
    report.batch_id = active;
    report.source_version = TARGET_SCHEMA_VERSION;
    report.old_root_kept = staging
        .as_ref()
        .is_some_and(|staging| staging.old_root_path().is_file());
    if let Some(current) = staging.as_ref().and_then(|staging| staging.state.as_ref()) {
        report.migrated = current.migrated.clone();
        report.failed = current.failed.clone();
        report.authorization = current.authorization;
    }
    if report.failed.is_empty() {
        report.failed = failed_artworks_in_root(root)?;
    }
    if matches!(
        request.action,
        UpgradeAction::Build | UpgradeAction::Continue
    ) {
        progress(keys::progress::upgrade::SELF_CHECK, 0, 1);
        match self_check(root) {
            Ok(()) => {
                progress(keys::progress::upgrade::SELF_CHECK, 1, 1);
                report.self_check = Some(UpgradeSelfCheck {
                    passed: true,
                    error: None,
                });
                if request.cleanup_old_root {
                    match state::cleanup_committed(root) {
                        Ok(removed) if removed > 0 => report.old_root_kept = false,
                        Ok(_) => {}
                        Err(error) => report.notes.push(
                            UiText::keyed(
                                keys::errors::library::upgrade::r#mod::CLEANUP_BACKUP_FAILED,
                            )
                            .with_text_param("error", error.text()),
                        ),
                    }
                }
            }
            Err(error) => {
                log::warn!("新仓库自检失败：{error}");
                report.self_check = Some(UpgradeSelfCheck {
                    passed: false,
                    error: Some(error.into_text()),
                });
            }
        }
    }
    Ok(report)
}

fn rollback(root: &Path, request: &UpgradeRequest) -> Result<UpgradeReport, AppError> {
    let Some(staging) = state::find_staging(root)? else {
        return Ok(UpgradeReport::new(UpgradeStatus::NothingToRollBack));
    };
    let batch_id = staging.batch_id.clone();
    let lease =
        MaintenanceLease::acquire(root, "upgrade", &batch_id, request.take_over_expired_lease)
            .map_err(|error| error.into_app_error())?;
    let Some(staging) = state::find_staging(root)? else {
        return Ok(UpgradeReport::new(UpgradeStatus::NothingToRollBack));
    };
    let current = staging.state.clone();
    rollback_staging(root, &staging, current.as_ref(), &lease)?;
    let mut report = UpgradeReport::new(UpgradeStatus::RolledBack);
    report.batch_id = Some(batch_id);
    if let Some(current) = current {
        report.source_version = current.source_version;
        report.migrated = current.migrated;
        report.failed = current.failed;
    }
    Ok(report)
}

/// 回退：删除已移动但未启用的作品库与整个暂存目录；旧根库与载荷不动。
fn rollback_staging(
    root: &Path,
    staging: &Staging,
    current: Option<&UpgradeState>,
    lease: &MaintenanceLease,
) -> Result<(), AppError> {
    // 删除已移动的作品库同样是破坏性步骤：租约被别人接管时必须先停手。
    lease.checkpoint()?;
    if let Some(current) = current {
        for artwork_id in moved_artwork_candidates(current) {
            remove_moved_artwork_database(root, artwork_id)?;
            fault::hit(fault::DURING_ROLLBACK)?;
        }
    }
    state::remove_staging(&staging.directory)
}

/// 已移进 `artworks/` 的作品库的清理范围。
///
/// 提交已经开始时以「已迁移作品」为准：重命名与状态写入之间有一个很短的中断窗口，
/// 这时目标文件已存在但还没记进 `moved`。未开始提交时只清理明确记录过的文件，避免
/// 碰到不属于本次升级的内容。
fn moved_artwork_candidates(current: &UpgradeState) -> &[String] {
    if matches!(
        current.phase,
        UpgradePhase::CommitStarted | UpgradePhase::Committed
    ) {
        &current.migrated
    } else {
        &current.moved
    }
}

/// 丢弃一个不再可信的暂存：先清已移进 `artworks/` 的作品库，再删暂存目录。
///
/// 顺序是关键：`moved` 只记在暂存里，暂存一删就再没有线索，之后 `rollback` 也会
/// 因为没有暂存返回 `NothingToRollBack`，那些库会永远留在旧仓库的 `artworks/<id>/`
/// 下。删除失败不阻止丢弃（暂存已经不可信），但残留必须写进调用方的错误里，不能让
/// 失败文案继续说「旧仓库未变」而把文件留在那里。
///
/// 删已移动的作品库同样是破坏性步骤：租约已被别人接管时先停手，把暂存留给新持约人
/// 处理，不出现两个执行器同时清同一批文件。
fn discard_staging(
    root: &Path,
    staging: &Staging,
    current: &UpgradeState,
    lease: &MaintenanceLease,
) -> Result<(), AppError> {
    lease.checkpoint()?;
    let mut problems = Vec::new();
    for artwork_id in moved_artwork_candidates(current) {
        if let Err(error) = remove_moved_artwork_database(root, artwork_id) {
            log::warn!("丢弃升级暂存时无法清理作品 {artwork_id} 的作品库：{error}");
            problems.push(
                UiText::keyed(keys::errors::library::upgrade::r#mod::DISCARD_PARTIAL)
                    .with_param("artworkId", artwork_id)
                    .with_param("error", error)
                    .to_string(),
            );
        }
    }
    if let Err(error) = state::remove_staging(&staging.directory) {
        problems.push(error.to_string());
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(
            AppError::internal(keys::errors::library::upgrade::r#mod::DISCARD_RESIDUE)
                .with_param("problems", problems.join("\n")),
        )
    }
}

fn remove_moved_artwork_database(root: &Path, artwork_id: &str) -> Result<(), AppError> {
    let path = storage::artwork_database_path(root, artwork_id)?;
    if !path.is_file() {
        return Ok(());
    }
    // 只删除身份能对上的作品库：旧仓库本不该有 `artwork.sqlite3`，但宁可多确认一次。
    // 这里刻意不核对版本：版本正是升级要改的东西，留在这里的残留可能还是迁移前的形状，
    // 而身份对得上就足以说明它是这件作品的数据。
    storage::open_artwork_database(&path, artwork_id, None)?;
    storage::remove_database_files(
        &path,
        keys::common::label::UPGRADE_LEFTOVER_ARTWORK_DATABASE,
    )
}

fn report_from_state(
    status: UpgradeStatus,
    staging: &Staging,
    current: &UpgradeState,
) -> UpgradeReport {
    let mut report = UpgradeReport::new(status);
    report.batch_id = Some(current.batch_id.clone());
    report.source_version = current.source_version;
    report.migrated = current.migrated.clone();
    report.failed = current.failed.clone();
    report.authorization = current.authorization;
    report.old_root_kept = staging.old_root_path().is_file();
    report.pending = Some(PendingUpgrade {
        batch_id: current.batch_id.clone(),
        phase: current.phase,
        source_version: current.source_version,
        migrated: current.migrated.clone(),
        failed: current.failed.clone(),
        authorization: current.authorization,
        staging_path: crate::platform::path::display_path(&staging.directory),
        committed: staging.done.is_some(),
    });
    report
}

fn build_staging(
    root: &Path,
    directory: &Path,
    batch_id: &str,
    source_version: i64,
    total: usize,
    progress: &dyn Fn(UiKey, u64, u64),
    cancel: &CancelToken,
) -> Result<schema::SplitReport, AppError> {
    let source_database = storage::database_path(root);
    let working_copy = directory.join(WORKING_COPY_FILE_NAME);
    let v6_source = if source_version == CURRENT_SOURCE_VERSION {
        source_database
    } else {
        let connection = schema::prepare_v6_source(&source_database, &working_copy)?;
        drop(connection);
        working_copy.clone()
    };
    let total_progress = u64::try_from(total).unwrap_or(u64::MAX);
    let split = schema::split_v6_repository_with_progress(
        &v6_source,
        directory,
        |processed, count, artwork_id| {
            ensure_not_cancelled(cancel)?;
            fault::hit(fault::DURING_SPLIT)?;
            let current = u64::try_from(processed + 1).unwrap_or(u64::MAX);
            let total = u64::try_from(count).unwrap_or(u64::MAX);
            progress(keys::progress::upgrade::SPLITTING_ARTWORKS, current, total);
            log::debug!("升级拆库：作品 {artwork_id}（{current}/{total}）");
            Ok(())
        },
    )?;
    progress(
        keys::progress::upgrade::SPLITTING_ARTWORKS,
        total_progress,
        total_progress,
    );

    let connection = storage::open_database(&storage::database_path(directory))?;
    connection
        .execute(
            "INSERT INTO repository_meta (key, value)
             VALUES ('upgrade_batch_id', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [batch_id],
        )
        .map_err(storage::database_error)?;
    drop(connection);
    checkpoint_database(&storage::database_path(directory))?;
    if source_version != CURRENT_SOURCE_VERSION {
        storage::remove_database_files(&working_copy, keys::common::label::UPGRADE_WORKING_COPY)?;
    }
    Ok(split)
}

fn commit(
    root: &Path,
    staging: Staging,
    mut current: UpgradeState,
    request: &UpgradeRequest,
    progress: &dyn Fn(UiKey, u64, u64),
    lease: &MaintenanceLease,
) -> Result<UpgradeReport, AppError> {
    if current.authorization.is_none() {
        return Err(AppError::conflict(
            keys::errors::library::upgrade::r#mod::STAGING_NO_AUTH,
        ));
    }

    progress(keys::progress::upgrade::VERIFYING_SOURCE, 0, 1);
    let source_root = DatabaseFingerprint::capture(&storage::database_path(root))?;
    if source_root != current.source_root {
        let residue = discard_staging(root, &staging, &current, lease)
            .err()
            .map(|error| format!("\n{error}"))
            .unwrap_or_default();
        return Err(
            AppError::conflict(keys::errors::library::upgrade::r#mod::SOURCE_MODIFIED)
                .with_param("residue", residue),
        );
    }
    progress(keys::progress::upgrade::VERIFYING_SOURCE, 1, 1);

    progress(keys::progress::upgrade::VERIFYING_PAYLOADS, 0, 1);
    let payload = PayloadFingerprint::capture(root)?;
    let changed = current.payload.changed_artworks(&payload);
    if !changed.is_empty() {
        let residue = discard_staging(root, &staging, &current, lease)
            .err()
            .map(|error| format!("\n{error}"))
            .unwrap_or_default();
        return Err(
            AppError::conflict(keys::errors::library::upgrade::r#mod::PAYLOAD_CHANGED)
                .with_param("changed", changed.join(", "))
                .with_param("residue", residue),
        );
    }
    progress(keys::progress::upgrade::VERIFYING_PAYLOADS, 1, 1);

    // 提交开始后不再接受取消：要么完成替换，要么停在可清理的半成品。
    progress(keys::progress::upgrade::PREPARING_COMMIT, 0, 1);
    checkpoint_database(&storage::database_path(root))?;
    checkpoint_database(&staging.database_path())?;
    for artwork_id in &current.migrated {
        let database = staging.artwork_database_path(artwork_id);
        if database.is_file() {
            checkpoint_database(&database)?;
        }
    }

    current.phase = UpgradePhase::CommitStarted;
    current.touch(storage::now_ms()?);
    state::save_state(&staging.directory, &current)?;

    progress(
        keys::progress::upgrade::MOVING_DATABASES,
        0,
        current.migrated.len() as u64,
    );
    for (index, artwork_id) in current.migrated.clone().into_iter().enumerate() {
        // 每一步移动前确认租约仍属于本次升级：墙钟前跳让别人误判过期并接管时，
        // 这里会立刻停手，不会出现两个执行器同时改写仓库。
        lease.checkpoint()?;
        let recorded = current.moved.iter().any(|moved| moved == &artwork_id);
        let destination = storage::artwork_database_path(root, &artwork_id)?;
        // 已记录但目标文件不在（例如被外部删除）时重新移动；已记录且文件在则跳过。
        if !recorded || !destination.is_file() {
            move_artwork_database(root, &staging, &artwork_id)?;
        }
        if !recorded {
            current.moved.push(artwork_id);
            current.touch(storage::now_ms()?);
            state::save_state(&staging.directory, &current)?;
            fault::hit(fault::DURING_MOVE)?;
        }
        progress(
            keys::progress::upgrade::MOVING_DATABASES,
            u64::try_from(index + 1).unwrap_or(u64::MAX),
            current.migrated.len() as u64,
        );
    }

    // 唯一提交点：先移作品库、后换根库。反过来会出现「新根库 + 缺作品库」。
    progress(keys::progress::upgrade::REPLACING_ROOT, 0, 1);
    // 换根库是最后一道不可逆门槛：租约已不属于本次升级时绝不替换。
    lease.checkpoint()?;
    fault::hit(fault::BEFORE_REPLACE)?;
    let target = storage::database_path(root);
    let replacement = staging.database_path();
    let backup = staging.old_root_path();
    let replaced = if let Err(error) = fault::hit(fault::REPLACE_FAILS) {
        Err(error)
    } else {
        platform_file::replace_file_with_backup(&target, &replacement, &backup)
    };
    if let Err(error) = replaced {
        return Err(
            AppError::io(keys::errors::library::upgrade::r#mod::REPLACE_ROOT_FAILED)
                .with_param("error", error),
        );
    }
    // 根库已换成 v7：清掉按仓库缓存的版本与作品根，后续句柄才能走每作品一库路径。
    storage::reset_artwork_root_cache();
    progress(keys::progress::upgrade::REPLACING_ROOT, 1, 1);
    fault::hit(fault::AFTER_REPLACE)?;

    current.phase = UpgradePhase::Committed;
    current.touch(storage::now_ms()?);
    if let Err(error) = state::save_state(&staging.directory, &current) {
        log::warn!("升级完成后写状态文件失败：{error}");
    }
    let done = DoneMarker {
        batch_id: current.batch_id.clone(),
        committed_ms: storage::now_ms()?,
    };
    if let Err(error) = state::save_done(&staging.directory, &done) {
        log::warn!("升级完成后写完成标记失败：{error}");
    }

    progress(keys::progress::upgrade::SELF_CHECK, 0, 1);
    let self_check = match self_check(root) {
        Ok(()) => {
            progress(keys::progress::upgrade::SELF_CHECK, 1, 1);
            UpgradeSelfCheck {
                passed: true,
                error: None,
            }
        }
        Err(error) => {
            log::warn!("升级提交后自检失败：{error}");
            UpgradeSelfCheck {
                passed: false,
                error: Some(error.into_text()),
            }
        }
    };
    let mut old_root_kept = backup.is_file();
    if self_check.passed && request.cleanup_old_root {
        match fault::hit(fault::DURING_CLEANUP) {
            Err(error) => log::warn!("自检通过后清理旧根库失败：{error}"),
            Ok(()) => match state::remove_staging(&staging.directory) {
                Ok(()) => old_root_kept = false,
                Err(error) => log::warn!("自检通过后清理旧根库失败：{error}"),
            },
        }
    }

    let status = if current.failed.is_empty() {
        UpgradeStatus::Committed
    } else {
        UpgradeStatus::CommittedWithFailures
    };
    let mut report = UpgradeReport::new(status);
    report.batch_id = Some(current.batch_id);
    report.source_version = current.source_version;
    report.migrated = current.migrated;
    report.failed = current.failed;
    report.authorization = current.authorization;
    report.old_root_kept = old_root_kept;
    report.self_check = Some(self_check);
    Ok(report)
}

fn move_artwork_database(root: &Path, staging: &Staging, artwork_id: &str) -> Result<(), AppError> {
    let source = staging.artwork_database_path(artwork_id);
    if !source.is_file() {
        return Err(AppError::internal(
            keys::errors::library::upgrade::r#mod::STAGING_MISSING_ARTWORK_DB,
        )
        .with_param("artworkId", artwork_id));
    }
    let directory = storage::artwork_directory(root, artwork_id)?;
    fs::create_dir_all(&directory).map_err(|error| {
        AppError::io(keys::errors::library::upgrade::r#mod::CREATE_ARTWORK_DIR_FAILED)
            .with_param("artworkId", artwork_id)
            .with_param("error", error)
    })?;
    let destination = storage::artwork_database_path(root, artwork_id)?;
    if destination.exists() {
        // 上次提交已经移动过（状态文件可能来不及记录，或记录后被中断）。核对身份即可，
        // 版本由提交后的自检负责。
        storage::open_artwork_database(&destination, artwork_id, None)?;
        return Ok(());
    }
    fs::rename(&source, &destination).map_err(|error| {
        AppError::io(keys::errors::library::upgrade::r#mod::MOVE_ARTWORK_DB_FAILED)
            .with_param("artworkId", artwork_id)
            .with_param("error", error)
    })
}

fn ensure_disk_space(
    root: &Path,
    source_version: i64,
    source_root: &DatabaseFingerprint,
) -> Result<(), AppError> {
    let Some(available) = platform_file::available_bytes(root) else {
        log::warn!("无法读取目标卷可用空间，跳过升级磁盘预检");
        return Ok(());
    };
    let source_bytes = source_root
        .database_bytes
        .saturating_add(source_root.wal_bytes.unwrap_or(0));
    let working_copy = if source_version < CURRENT_SOURCE_VERSION {
        source_bytes
    } else {
        0
    };
    // 新根库与各作品库合计不会明显超过源库大小；按两倍估算留出索引与页开销。
    let new_databases = source_bytes.saturating_mul(2);
    let required = working_copy
        .saturating_add(new_databases)
        .saturating_add(source_bytes)
        .saturating_add(DISK_SPACE_MARGIN_BYTES);
    if available < required {
        return Err(
            AppError::io(keys::errors::library::upgrade::r#mod::DISK_SPACE_INSUFFICIENT)
                .with_param("required", required / (1024 * 1024))
                .with_param("available", available / (1024 * 1024)),
        );
    }
    Ok(())
}

fn ensure_not_cancelled(cancel: &CancelToken) -> Result<(), AppError> {
    if cancel.is_cancelled() {
        Err(AppError::cancelled(
            keys::errors::library::upgrade::r#mod::CANCELLED,
        ))
    } else {
        Ok(())
    }
}

fn checkpoint_database(database: &Path) -> Result<(), AppError> {
    let connection = storage::open_database(database)?;
    let (busy, _log, _checkpointed): (i64, i64, i64) = connection
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(storage::database_error)?;
    drop(connection);
    if busy != 0 {
        return Err(
            AppError::io(keys::errors::library::upgrade::r#mod::WAL_CHECKPOINT_BUSY)
                .with_param("database", crate::platform::path::display_path(database)),
        );
    }
    remove_sidecars(database);
    Ok(())
}

fn remove_sidecars(database: &Path) {
    // 主文件是数据库本身；清单与 `database_files` 同一来源，含 `-journal`。
    for path in storage::database_files(database).into_iter().skip(1) {
        let _ = fs::remove_file(path);
    }
}

/// 新版本首次打开后的自检：根库与全部作品库可打开、完整性与外键通过、作品树可列出，
/// 随后对根库投影做一次全量重放。
///
/// 投影重放失败只记日志：待投影行仍在，下一次打开或后台修复会继续收敛；自检的通过
/// 判据是数据可读，不是投影瞬时最新。
pub(crate) fn self_check(root: &Path) -> Result<(), AppError> {
    fault::hit(fault::SELF_CHECK)?;
    if storage::repository_schema_version(root)? != TARGET_SCHEMA_VERSION {
        return Err(AppError::internal(
            keys::errors::library::upgrade::r#mod::SELF_CHECK_NOT_V7,
        ));
    }
    super::validate_v7_repository(root)?;
    super::list_tree(root)?;
    if let Err(error) = crate::projection::replay_all(root) {
        log::warn!("启动投影重放失败，待下次打开或后台修复继续：{error}");
    }
    Ok(())
}

/// 启动清理入口：删除没有状态文件、没有完成标记或停在构建阶段的暂存。
pub(crate) fn cleanup_stale_residue(root: &Path) -> Result<usize, AppError> {
    state::cleanup_stale_residue(root)
}

/// 自检通过、正常退出时调用：删除与当前根库批次标识一致的完成暂存。
pub(crate) fn cleanup_committed(root: &Path) -> Result<usize, AppError> {
    state::cleanup_committed(root)
}
