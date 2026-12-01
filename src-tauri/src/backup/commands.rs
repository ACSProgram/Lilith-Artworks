use tauri::State;

use crate::app::{command_runtime::OperationDomain, usecases, OperationCoordinator};

use super::{BackupCommitResult, BackupNowRequest, BackupRuntimeStatus, BackupState};

#[tauri::command]
pub(crate) async fn run_branch_backup(
    request: BackupNowRequest,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<BackupCommitResult, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Backup, move |context| {
            usecases::backup::commit(
                context,
                &request.artwork_id,
                &request.branch_id,
                &request.note,
                "manual",
                true,
            )
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn restore_history_node(
    artwork_id: String,
    history_id: String,
    output_path: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<String, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Backup, move |context| {
            usecases::backup::restore(context, &artwork_id, &history_id, &output_path)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn compact_history_node(
    artwork_id: String,
    history_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<(), String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Backup, move |context| {
            usecases::backup::compact(context, &artwork_id, &history_id)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn delete_history_subtree(
    artwork_id: String,
    history_id: String,
    branch_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<String, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Backup, move |context| {
            usecases::backup::delete_subtree(context, &artwork_id, &history_id, &branch_id)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn set_history_checkpoint(
    artwork_id: String,
    history_id: String,
    enabled: bool,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<(), String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Backup, move |context| {
            usecases::backup::set_checkpoint(context, &artwork_id, &history_id, enabled)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn reverify_branch_history(
    artwork_id: String,
    branch_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<crate::history::ArtworkHistory, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Backup, move |context| {
            usecases::history::reverify_branch(context, &artwork_id, &branch_id)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn get_last_repository_backup_run(
    coordinator: State<'_, OperationCoordinator>,
) -> Result<Option<crate::backup::RepositoryBackupRun>, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Backup, |context| {
            usecases::backup::last_repository_backup(context)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) fn get_backup_runtime_status(
    state: State<'_, BackupState>,
) -> Result<BackupRuntimeStatus, String> {
    state.status()
}

#[tauri::command]
pub(crate) fn cancel_backup_operation(
    operation_id: Option<String>,
    state: State<'_, BackupState>,
) -> Result<bool, String> {
    state.request_cancel(operation_id.as_deref())
}

/// 主界面当前查看的作品：只影响之后取长任务配额时的优先级，不改任何数据。
#[tauri::command]
pub(crate) fn set_foreground_artwork(
    artwork_id: Option<String>,
    state: State<'_, BackupState>,
) -> Result<(), String> {
    state.set_foreground_artwork(artwork_id);
    Ok(())
}
