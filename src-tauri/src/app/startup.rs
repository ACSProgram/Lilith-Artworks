//! 开始界面命令适配器。
//!
//! 只做参数解析、文件选择器授权与 `CommandError` → 字符串的映射；业务入口在
//! `usecases::startup`。开始界面处理的是「还不能按当前版本打开」的仓库，因此这里
//! 的命令不经过仓库就绪检查。
//!
//! 退出命令刻意不复用窗口关闭流程：开始界面的「退出/不升级」必须真正结束进程，
//! 不能被「关闭窗口即隐藏到托盘」的常规行为截走（计划决策 14）。

use std::path::Path;

use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_fs::FsExt;

use crate::{
    app::{command_runtime::OperationDomain, usecases, OperationCoordinator},
    authenticity,
    library::upgrade::UpgradeAction,
};

use super::usecases::startup::{StartupSelfCheck, StartupState};

#[tauri::command]
pub(crate) async fn get_startup_state(
    coordinator: State<'_, OperationCoordinator>,
) -> Result<StartupState, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Repository, |context| {
            usecases::startup::state(context)
        })
        .await
        .map_err(String::from)
}

/// 只读探测候选目录；不写设置、不写仓库。
#[tauri::command]
pub(crate) fn probe_startup_path(
    path: String,
    state: State<'_, crate::app::AppState>,
) -> Result<StartupState, String> {
    let root = Path::new(path.trim());
    // 候选目录可能正是本进程当前使用的仓库（用户在设置页重新选中它）：此时后台写
    // 可能正持 owner lock，不能把本进程误报成「另一个程序」。
    let same_as_process_repository = state
        .repository_path()
        .map_err(|error| error.to_string())?
        .as_deref()
        == Some(root);
    Ok(usecases::startup::probe_path(
        root,
        same_as_process_repository,
    ))
}

#[tauri::command]
pub(crate) async fn create_startup_repository(
    path: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<StartupState, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Repository, move |context| {
            usecases::startup::create_repository(context, &path)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn adopt_startup_repository(
    path: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<StartupState, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Repository, move |context| {
            usecases::startup::adopt_repository(context, &path)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn run_startup_upgrade(
    path: String,
    action: String,
    delete_old_version: bool,
    take_over_expired_lease: bool,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<crate::library::upgrade::UpgradeReport, String> {
    let action = UpgradeAction::parse(&action).map_err(|error| error.to_string())?;
    let coordinator = coordinator.inner().clone();
    // 事件信封按候选仓库盖章，不读设置：主界面里换到旧版本仓库、首启直接选旧仓库
    // 时设置里仍是旧地址（或为空），前端按候选路径过滤就会丢掉整段进度与
    // `operationId`。候选路径与 `StartupState.path` 是同一个字符串。
    let repository = Path::new(path.trim()).to_path_buf();
    coordinator
        .spawn_for_repository(OperationDomain::Repository, &repository, move |context| {
            usecases::startup::run_upgrade(
                context,
                &path,
                action,
                delete_old_version,
                take_over_expired_lease,
            )
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn run_startup_self_check(
    coordinator: State<'_, OperationCoordinator>,
) -> Result<StartupSelfCheck, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Repository, |context| {
            usecases::startup::self_check(context)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn clear_stale_startup_maintenance(
    path: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<StartupState, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Repository, move |context| {
            usecases::startup::clear_stale_maintenance(context, &path)
        })
        .await
        .map_err(String::from)
}

/// 升级页的整仓备份入口。目标目录来自文件对话框，因此沿用与设置页备份相同的
/// 授权检查。
#[tauri::command]
pub(crate) async fn create_startup_backup(
    path: String,
    destination_parent: String,
    coordinator: State<'_, OperationCoordinator>,
    window: WebviewWindow,
) -> Result<crate::backup::RepositoryBackupReport, String> {
    let destination_parent = Path::new(destination_parent.trim()).to_path_buf();
    authenticity::ensure_dialog_authorized(&window.fs_scope(), &destination_parent, "备份保存目录")
        .map_err(|error| error.to_string())?;
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Maintenance, move |context| {
            usecases::startup::backup_repository(context, &path, &destination_parent)
        })
        .await
        .map_err(String::from)
}

/// 立即结束进程。开始界面的「退出/不升级」使用它，而不是窗口关闭（那只会隐藏到
/// 托盘）。
#[tauri::command]
pub(crate) fn quit_application(app: AppHandle) -> Result<(), String> {
    if let Err(error) = crate::app::capture_window_settings(&app) {
        log::error!("failed to persist window settings before quit: {error}");
    }
    let state = app.state::<crate::app::AppState>();
    state.request_exit();
    app.exit(0);
    Ok(())
}
