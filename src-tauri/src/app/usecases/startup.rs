//! 开始界面的业务入口：仓库探测、新建、采用、显式升级与自检。
//!
//! 这一层只做编排：探测走 `library::inspect_path` 与只读版本读取；升级复用
//! `library::upgrade` 的暂存/提交/回退；新建仓库走 v7 建库。它**不调用仓库就绪
//! 检查**——开始界面处理的正是「还不能按当前版本打开」的仓库，就绪检查会触发
//! 旧库迁移，破坏「确认前不写仓库」的约定。
//!
//! 所有写动作都经 `run_repository_switch`：先排空在途命令并取得仓库租约，再执行
//! 初始化或升级；升级自身的维护租约负责跨进程互斥。

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{keys, AppError};
use crate::i18n::UiText;
use crate::{
    app::{
        command_runtime::{CommandContext, RepositorySwitchMode},
        contracts::RepositoryScrubProvider,
        settings::AppState,
    },
    backup,
    contracts::BackupVerificationMode,
    library::{self, upgrade::TARGET_SCHEMA_VERSION, RepositoryPathState},
    platform::path::display_path,
    repository_lock, storage,
};

/// 开始界面的路由状态。与计划 §5.2 的状态表一一对应；具体界面文案由前端决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StartupStatus {
    /// 还没有配置仓库地址。
    NoAddress,
    /// 路径不存在。
    Missing,
    /// 路径存在但不是目录。
    NotDirectory,
    /// 空目录，可以新建仓库。
    EmptyDirectory,
    /// 非空且不是 Lilith Artworks 仓库。
    NonRepositoryDirectory,
    /// 读不出格式/版本（损坏或不可访问）。
    Unreadable,
    /// 版本 1–6：需要显式升级。
    OldVersion,
    /// 当前版本，可以直接进入主界面。
    Ready,
    /// 高于当前软件支持的版本。
    TooNew,
    /// 另一个进程正持有仓库写锁。
    RepositoryBusy,
    /// 另一个进程正在升级。
    MaintenanceBusy,
    /// 上次升级中断，维护租约已过期。
    MaintenanceStale,
    /// 上一次升级停在待决策或待提交状态。
    PendingUpgrade,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MaintenanceInfo {
    pub(crate) pid: u32,
    pub(crate) role: String,
    pub(crate) batch_id: String,
    pub(crate) started_ms: i64,
    pub(crate) expired: bool,
}

/// 一次只读探测的结果。`upgrade` 只在仓库可读时出现，携带暂存阶段与失败作品。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartupState {
    pub(crate) status: StartupStatus,
    pub(crate) path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<i64>,
    pub(crate) target_version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<UiText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) maintenance: Option<MaintenanceInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) upgrade: Option<library::upgrade::UpgradeReport>,
    /// 暂存里是否还留着旧根库；新版本首次打开自检通过、正常退出时删除。
    pub(crate) old_root_kept: bool,
}

impl StartupState {
    fn new(status: StartupStatus, path: String) -> Self {
        Self {
            status,
            path,
            version: None,
            target_version: TARGET_SCHEMA_VERSION,
            error: None,
            maintenance: None,
            upgrade: None,
            old_root_kept: false,
        }
    }

    pub(crate) fn no_address() -> Self {
        Self::new(StartupStatus::NoAddress, String::new())
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartupSelfCheck {
    pub(crate) passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<UiText>,
    pub(crate) old_root_kept: bool,
}

/// 读取设置里的仓库地址并只读探测。没有地址时返回 `NoAddress`。
pub(crate) fn state(context: &CommandContext) -> Result<StartupState, AppError> {
    let path = context.app_state().repository_path()?;
    Ok(match path {
        // 设置里的仓库就是本进程正在用的仓库：后台写可能正持 owner lock，
        // 不能把它误报成「另一个实例」。
        Some(root) => probe_with_owner_check(&root, false),
        None => StartupState::no_address(),
    })
}

/// 只读探测任意一个候选目录；不写目录、不迁移、不改设置。
///
/// 探测允许 SQLite 生长 `-wal` / `-shm` 或做一次恢复整理（决策 10），但仓库内容
/// 不变。`same_as_process_repository` 为真时跳过跨进程写锁探测：候选目录就是本
/// 进程正在使用的仓库，后台写可能正持 owner lock，不能把它误报成「另一个程序」。
pub(crate) fn probe_path(root: &Path, same_as_process_repository: bool) -> StartupState {
    probe_with_owner_check(root, !same_as_process_repository)
}

fn probe_with_owner_check(root: &Path, check_owner_lock: bool) -> StartupState {
    let mut state = StartupState::new(StartupStatus::Unreadable, display_path(root));

    let inspection = match library::inspect_path(root) {
        Ok(value) => value,
        Err(error) => {
            state.error = Some(error.into_text());
            return state;
        }
    };
    match inspection {
        RepositoryPathState::Missing => {
            state.status = StartupStatus::Missing;
            return state;
        }
        RepositoryPathState::NotDirectory => {
            state.status = StartupStatus::NotDirectory;
            return state;
        }
        RepositoryPathState::EmptyDirectory => {
            state.status = StartupStatus::EmptyDirectory;
            return state;
        }
        RepositoryPathState::NonRepositoryDirectory => {
            state.status = StartupStatus::NonRepositoryDirectory;
            return state;
        }
        RepositoryPathState::Repository => {}
    }

    if let Ok(Some(maintenance)) = repository_lock::maintenance_status(root) {
        // 版本读取可能失败（升级中的库正被写），但能读到时要让界面区分「已升级但
        // 残留租约」与「仍在旧版本」。
        state.version = storage::repository_schema_version(root).ok();
        state.maintenance = Some(MaintenanceInfo {
            pid: maintenance.record.pid,
            role: maintenance.record.role.clone(),
            batch_id: maintenance.record.batch_id.clone(),
            started_ms: maintenance.record.started_ms,
            expired: maintenance.expired,
        });
        state.status = if maintenance.expired {
            StartupStatus::MaintenanceStale
        } else {
            StartupStatus::MaintenanceBusy
        };
        return state;
    }

    // 没有维护租约时再看跨进程写锁：另一个进程正在写仓库时，探测不应假装仓库
    // 空闲。`probe` 只做一次短 `BEGIN IMMEDIATE` 并立即回滚，不改变内容。
    if check_owner_lock {
        if let Err(error) = repository_lock::probe(root) {
            state.status = StartupStatus::RepositoryBusy;
            state.error = Some(error.into_text());
            return state;
        }
    }

    let version = match storage::repository_schema_version(root) {
        Ok(version) => version,
        Err(error) => {
            state.error = Some(error.into_text());
            return state;
        }
    };
    state.version = Some(version);
    if let Ok(report) = library::upgrade::status(root) {
        state.old_root_kept = report.old_root_kept;
        state.upgrade = Some(report);
    }

    if version > TARGET_SCHEMA_VERSION {
        state.status = StartupStatus::TooNew;
    } else if version == TARGET_SCHEMA_VERSION {
        state.status = StartupStatus::Ready;
    } else {
        let pending = state.upgrade.as_ref().is_some_and(|report| {
            report.pending.as_ref().is_some_and(|pending| {
                !pending.committed
                    && !matches!(pending.phase, library::upgrade::UpgradePhase::Building)
            })
        });
        state.status = if pending {
            StartupStatus::PendingUpgrade
        } else {
            StartupStatus::OldVersion
        };
    }
    state
}

/// 在空目录（或不存在的目录）里新建 v7 仓库，并把路径写入设置。
pub(crate) fn create_repository(
    context: &CommandContext,
    path: &str,
) -> Result<StartupState, AppError> {
    let root = candidate_path(path)?;
    // owner lock 的锁库要落在目标目录里；目录不存在时先建出来，再由
    // `initialize_v7` 拒绝非空目录并建立 v7 结构。
    std::fs::create_dir_all(&root).map_err(|error| {
        AppError::io(keys::errors::app::usecases::settings::save::CREATE_REPOSITORY_FOLDER_FAILED)
            .with_param("error", error)
    })?;
    context.run_repository_switch(
        RepositorySwitchMode::LiveRepository,
        Some(&root),
        true,
        || {
            library::initialize_v7(&root)?;
            persist_repository_path(context.app_state(), &root, true)?;
            Ok(())
        },
    )?;
    Ok(probe_with_owner_check(&root, false))
}

/// 采用一个当前版本的仓库：校验 v7 后写入设置。旧版本必须走升级。
pub(crate) fn adopt_repository(
    context: &CommandContext,
    path: &str,
) -> Result<StartupState, AppError> {
    let root = candidate_path(path)?;
    context.run_repository_switch(
        RepositorySwitchMode::LiveRepository,
        Some(&root),
        true,
        || {
            let version = storage::repository_schema_version(&root)?;
            if version < TARGET_SCHEMA_VERSION {
                return Err(AppError::repository_needs_upgrade(
                    keys::errors::app::usecases::startup::REPOSITORY_NEEDS_UPGRADE,
                )
                .with_param("version", version)
                .with_param("target", TARGET_SCHEMA_VERSION));
            }
            if version > TARGET_SCHEMA_VERSION {
                return Err(AppError::repository_invalid(
                    keys::errors::app::usecases::startup::ADOPT_REPOSITORY,
                )
                .with_param("version", version));
            }
            library::open_existing(&root)?;
            persist_repository_path(context.app_state(), &root, true)?;
            Ok(())
        },
    )?;
    Ok(probe_with_owner_check(&root, false))
}

/// 在候选仓库上执行一次显式升级动作。
pub(crate) fn run_upgrade(
    context: &CommandContext,
    path: &str,
    action: library::upgrade::UpgradeAction,
    delete_old_version: bool,
    take_over_expired_lease: bool,
) -> Result<library::upgrade::UpgradeReport, AppError> {
    let root = candidate_path(path)?;
    if !root.is_dir() {
        return Err(AppError::not_found(
            keys::errors::app::usecases::startup::RUN_UPGRADE,
        ));
    }
    let request = library::upgrade::UpgradeRequest {
        action,
        delete_old_version,
        take_over_expired_lease,
        // 旧根库保留到新版本首次打开自检通过后的正常退出；开始界面自己负责清理。
        cleanup_old_root: false,
    };
    // 用户已经确认升级：先把候选仓库地址写进设置，让应用重启后仍能回到同一个
    // 暂存与失败汇总。这一步只写设置文件，不写候选仓库。
    if matches!(
        action,
        library::upgrade::UpgradeAction::Build | library::upgrade::UpgradeAction::Continue
    ) {
        persist_repository_path(context.app_state(), &root, false)?;
    }
    let report = context.run_repository_switch(
        RepositorySwitchMode::MaintenanceAllowed,
        None,
        true,
        || {
            library::upgrade::run(
                &root,
                &request,
                &|label, current, total| context.report_progress(label, current, total),
                context.cancel(),
            )
        },
    )?;
    Ok(report)
}

/// 首次打开升级后的仓库时运行自检；通过后由正常退出清理旧根库。
pub(crate) fn self_check(context: &CommandContext) -> Result<StartupSelfCheck, AppError> {
    let root = context.app_state().repository_path()?.ok_or_else(|| {
        AppError::repository_not_configured(
            keys::errors::app::settings::state::READY_REPOSITORY_PATH,
        )
    })?;
    let old_root_kept = library::upgrade::status(&root)
        .map(|report| report.old_root_kept)
        .unwrap_or(false);
    let result =
        context.run_repository_switch(RepositorySwitchMode::MaintenanceAllowed, None, true, || {
            library::upgrade::self_check(&root)
        });
    let report = match result {
        Ok(()) => {
            context.app_state().mark_startup_self_check_passed();
            StartupSelfCheck {
                passed: true,
                error: None,
                old_root_kept,
            }
        }
        Err(error) => StartupSelfCheck {
            passed: false,
            error: Some(error.into_text()),
            old_root_kept,
        },
    };
    Ok(report)
}

/// 清除心跳过期的维护租约（上次升级被强杀）。有效租约不会被清除。
pub(crate) fn clear_stale_maintenance(
    context: &CommandContext,
    path: &str,
) -> Result<StartupState, AppError> {
    let root = candidate_path(path)?;
    context.run_repository_switch(RepositorySwitchMode::MaintenanceAllowed, None, true, || {
        repository_lock::clear_expired_maintenance(&root)
    })?;
    Ok(probe_with_owner_check(&root, false))
}

/// 升级页的整仓备份入口：在旧仓库仍是 v6/旧版本时也能运行，不经过就绪检查。
pub(crate) fn backup_repository(
    context: &CommandContext,
    path: &str,
    destination_parent: &Path,
) -> Result<backup::RepositoryBackupReport, AppError> {
    let root = candidate_path(path)?;
    if !root.is_dir() {
        return Err(AppError::not_found(
            keys::errors::app::usecases::startup::RUN_UPGRADE,
        ));
    }
    context.run_foreground_task_on(
        &root,
        crate::app::scheduling::TaskKind::RepositoryBackup,
        |_session| {
            context.report_progress(keys::progress::backup::PREPARING, 0, 1000);
            let report = backup::create_repository_backup(
                &root,
                destination_parent,
                context.cancel(),
                &RepositoryScrubProvider,
                BackupVerificationMode::Sample,
                &backup::RepositoryBackupOptions::default(),
                |label, current, total| context.report_progress(label, current, total),
            )?;
            if let Err(error) = backup::record_repository_backup_run(&root, &report) {
                log::warn!("仓库升级前的备份结果未能写入记录：{error}");
            }
            Ok(report)
        },
    )
}

/// 解析并校验候选路径：必须是绝对路径，且不是磁盘/文件系统根目录。
fn candidate_path(raw: &str) -> Result<PathBuf, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input(
            keys::errors::app::usecases::startup::CANDIDATE_PATH,
        ));
    }
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return Err(AppError::invalid_input(
            keys::errors::app::settings::model::validate_settings::REPOSITORY_PATH_NOT_ABSOLUTE,
        ));
    }
    if path.parent().is_none() || path.file_name().is_none() {
        return Err(AppError::invalid_input(
            keys::errors::app::settings::model::validate_settings::REPOSITORY_PATH_DISK_ROOT,
        ));
    }
    Ok(path.to_path_buf())
}

/// 把仓库地址写入设置，并按需要更新/清除就绪缓存。
fn persist_repository_path(state: &AppState, root: &Path, validated: bool) -> Result<(), AppError> {
    let value = root.to_string_lossy().into_owned();
    state.settings().update(None, |settings| {
        settings.repository_path = value;
        Ok(())
    })?;
    state.set_validated_repository(validated.then(|| root.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::{
        app::{
            command_runtime::{NoopEventSink, OperationDomain},
            settings::AppSettings,
            AppState, OperationCoordinator,
        },
        backup::BackupState,
    };

    use super::*;

    fn coordinator(settings: AppSettings) -> OperationCoordinator {
        let state = AppState::new(
            settings,
            std::env::temp_dir().join("lilith-startup-settings.json"),
            std::env::temp_dir().join("lilith-startup-logs"),
            None,
        );
        OperationCoordinator::new(state, BackupState::default(), Arc::new(NoopEventSink))
    }

    #[test]
    fn probing_reports_the_startup_states_without_writing() {
        let directory = tempfile::tempdir().unwrap();

        let no_address = coordinator(AppSettings::default());
        assert_eq!(
            no_address
                .execute(OperationDomain::Repository, state)
                .unwrap()
                .status,
            StartupStatus::NoAddress
        );

        let missing = directory.path().join("missing");
        assert_eq!(probe_path(&missing, false).status, StartupStatus::Missing);
        assert!(!missing.exists());

        let empty = directory.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        assert_eq!(
            probe_path(&empty, false).status,
            StartupStatus::EmptyDirectory
        );

        let occupied = directory.path().join("occupied");
        std::fs::create_dir(&occupied).unwrap();
        std::fs::write(occupied.join("notes.txt"), b"x").unwrap();
        assert_eq!(
            probe_path(&occupied, false).status,
            StartupStatus::NonRepositoryDirectory
        );

        let old = directory.path().join("old");
        library::initialize(&old).unwrap();
        let old_state = probe_path(&old, false);
        assert_eq!(old_state.status, StartupStatus::OldVersion);
        assert_eq!(old_state.version, Some(6));
    }

    #[test]
    fn creating_a_repository_writes_v7_and_persists_the_path() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let coordinator = coordinator(AppSettings::default());

        let created = coordinator
            .execute(OperationDomain::Repository, |context| {
                create_repository(context, &root.to_string_lossy())
            })
            .unwrap();
        assert_eq!(created.status, StartupStatus::Ready);
        assert_eq!(created.version, Some(TARGET_SCHEMA_VERSION));
        assert!(storage::database_path(&root).is_file());
        assert_eq!(
            crate::storage::repository_schema_version(&root).unwrap(),
            TARGET_SCHEMA_VERSION
        );
    }

    #[test]
    fn upgrading_a_v6_repository_commits_v7_and_persists_the_path() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        library::initialize(&root).unwrap();
        let coordinator = coordinator(AppSettings::default());

        let report = coordinator
            .execute(OperationDomain::Repository, |context| {
                run_upgrade(
                    context,
                    &root.to_string_lossy(),
                    library::upgrade::UpgradeAction::Build,
                    false,
                    false,
                )
            })
            .unwrap();
        assert_eq!(report.status, library::upgrade::UpgradeStatus::Committed);
        assert_eq!(
            storage::repository_schema_version(&root).unwrap(),
            TARGET_SCHEMA_VERSION
        );
        // 提交后开始界面把路径写进设置，随后才能由主界面按 v7 打开。
        let state = coordinator.app_state();
        assert_eq!(
            state.repository_path().unwrap().as_deref(),
            Some(root.as_path())
        );
        assert_eq!(probe_path(&root, false).status, StartupStatus::Ready);
    }

    #[test]
    fn adopting_an_old_repository_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("old");
        library::initialize(&root).unwrap();
        let coordinator = coordinator(AppSettings::default());

        let error = coordinator
            .execute(OperationDomain::Repository, |context| {
                adopt_repository(context, &root.to_string_lossy())
            })
            .unwrap_err();
        assert_eq!(error.code, "repository_needs_upgrade");
    }
}
