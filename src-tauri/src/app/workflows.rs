use std::path::Path;

use tauri::{State, WebviewWindow};
use tauri_plugin_fs::FsExt;

use crate::{
    app::{command_runtime::OperationDomain, usecases, OperationCoordinator},
    authenticity::{
        self, AuthenticityError, AuthenticityState, BranchPublication, EnterPublicationRequest,
        PublishBranchRequest, PublishResult,
    },
    backup, history, library,
};

#[tauri::command]
pub(crate) async fn scrub_repository_integrity(
    coordinator: State<'_, OperationCoordinator>,
) -> Result<usecases::backup::RepositoryScrubReport, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Maintenance, |context| {
            usecases::backup::scrub_repository(context)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn create_repository_backup(
    destination_parent: String,
    external_artwork_ids: Option<Vec<String>>,
    coordinator: State<'_, OperationCoordinator>,
    window: WebviewWindow,
) -> Result<backup::RepositoryBackupReport, String> {
    let destination_parent = Path::new(destination_parent.trim()).to_path_buf();
    authenticity::ensure_dialog_authorized(&window.fs_scope(), &destination_parent, "备份保存目录")
        .map_err(|error| error.to_string())?;
    let options = backup::RepositoryBackupOptions::with_external_artworks(external_artwork_ids);
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Maintenance, move |context| {
            usecases::backup::create_repository_backup(context, &destination_parent, &options)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn list_external_artworks(
    coordinator: State<'_, OperationCoordinator>,
) -> Result<Vec<library::ExternalArtworkDetail>, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Maintenance, |context| {
            usecases::external_artworks::list(context)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn relocate_external_artwork(
    artwork_id: String,
    directory: String,
    coordinator: State<'_, OperationCoordinator>,
    window: WebviewWindow,
) -> Result<library::RelocatedArtwork, String> {
    let directory = Path::new(directory.trim()).to_path_buf();
    authenticity::ensure_dialog_authorized(&window.fs_scope(), &directory, "作品文件夹")
        .map_err(|error| error.to_string())?;
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Maintenance, move |context| {
            usecases::external_artworks::relocate(context, &artwork_id, &directory)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn relocate_external_artworks_in_directory(
    directory: String,
    coordinator: State<'_, OperationCoordinator>,
    window: WebviewWindow,
) -> Result<library::ExternalRelocationReport, String> {
    let directory = Path::new(directory.trim()).to_path_buf();
    authenticity::ensure_dialog_authorized(&window.fs_scope(), &directory, "作品文件夹")
        .map_err(|error| error.to_string())?;
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Maintenance, move |context| {
            usecases::external_artworks::relocate_by_directory(context, &directory)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn move_external_artwork_to_internal(
    artwork_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<library::ExternalMoveReport, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Maintenance, move |context| {
            usecases::external_artworks::move_to_internal(context, &artwork_id)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn acknowledge_backup_disable_notices(
    artwork_ids: Vec<String>,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<(), String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::History, move |context| {
            usecases::backup::acknowledge_notices(context, &artwork_ids)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn get_backup_disable_notice_target(
    coordinator: State<'_, OperationCoordinator>,
) -> Result<Option<history::BackupDisableNoticeTarget>, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::History, |context| {
            usecases::backup::notice_target(context)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn create_library_artwork(
    request: library::CreateArtworkRequest,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<library::LibraryTree, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Library, move |context| {
            usecases::library::create_artwork(context, request)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn import_library_artwork(
    parent_id: Option<String>,
    directory: String,
    coordinator: State<'_, OperationCoordinator>,
    window: WebviewWindow,
) -> Result<library::LibraryTree, String> {
    let directory = Path::new(directory.trim()).to_path_buf();
    // 目录由用户在系统对话框中选择；再按 fs scope 确认一次，避免命令被直接调用时
    // 读取任意路径。
    authenticity::ensure_dialog_authorized(&window.fs_scope(), &directory, "导入的作品文件夹")
        .map_err(|error| error.to_string())?;
    let coordinator = coordinator.inner().clone();
    let directory = directory.to_string_lossy().into_owned();
    coordinator
        .spawn(OperationDomain::Library, move |context| {
            usecases::library::import_artwork(context, parent_id, directory)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn permanently_delete_library_trash(
    ids: Vec<String>,
    clean_data_artwork_ids: Option<Vec<String>>,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<crate::cleanup::CleanupReport, String> {
    let coordinator = coordinator.inner().clone();
    let clean_data_artwork_ids = clean_data_artwork_ids.unwrap_or_default();
    coordinator
        .spawn(OperationDomain::Library, move |context| {
            usecases::library::permanently_delete_trash(context, ids, clean_data_artwork_ids)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn empty_library_trash(
    clean_data_artwork_ids: Option<Vec<String>>,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<crate::cleanup::CleanupReport, String> {
    let coordinator = coordinator.inner().clone();
    let clean_data_artwork_ids = clean_data_artwork_ids.unwrap_or_default();
    coordinator
        .spawn(OperationDomain::Library, move |context| {
            usecases::library::empty_trash(context, clean_data_artwork_ids)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn list_library_trash_external_artworks(
    coordinator: State<'_, OperationCoordinator>,
) -> Result<Vec<library::TrashExternalArtwork>, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Library, |context| {
            usecases::library::list_trash_external_artworks(context)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn fork_artwork_branch(
    request: history::ForkBranchRequest,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<history::ArtworkHistory, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::History, move |context| {
            usecases::history::fork_branch(context, request)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn update_artwork_branch(
    request: history::UpdateBranchBackupRequest,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<history::ArtworkHistory, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::History, move |context| {
            usecases::history::update_branch(context, request)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn delete_artwork_branch(
    artwork_id: String,
    branch_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<history::ArtworkHistory, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::History, move |context| {
            usecases::history::delete_branch(context, &artwork_id, &branch_id)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn reset_artwork_history(
    artwork_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<history::ArtworkHistory, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::History, move |context| {
            usecases::history::reset_artwork_history(context, &artwork_id)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn enter_branch_publication(
    request: EnterPublicationRequest,
    coordinator: State<'_, OperationCoordinator>,
    authenticity_state: State<'_, AuthenticityState>,
    window: WebviewWindow,
) -> Result<BranchPublication, String> {
    authenticity::ensure_dialog_authorized(
        &window.fs_scope(),
        Path::new(request.artifact_path.trim()),
        "最终成品",
    )
    .map_err(|error| error.to_string())?;
    let coordinator = coordinator.inner().clone();
    let state = authenticity_state.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::enter_publication(context, &state, request)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn cancel_branch_publication(
    artwork_id: String,
    branch_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<crate::cleanup::CleanupReport, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::cancel_publication(context, &artwork_id, &branch_id)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn delete_certification_record(
    artwork_id: String,
    record_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<crate::cleanup::CleanupReport, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::delete_certification_record(context, &artwork_id, &record_id)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn publish_branch_artifact(
    request: PublishBranchRequest,
    coordinator: State<'_, OperationCoordinator>,
    authenticity_state: State<'_, AuthenticityState>,
    window: WebviewWindow,
) -> Result<PublishResult, AuthenticityError> {
    authenticity::ensure_dialog_authorized(
        &window.fs_scope(),
        Path::new(request.output_path.trim()),
        "发布输出路径",
    )?;
    authenticity::ensure_dialog_authorized(
        &window.fs_scope(),
        Path::new(request.config.certificate_path.trim()),
        "证书链",
    )?;
    let coordinator = coordinator.inner().clone();
    let state = authenticity_state.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::publish(context, &state, request)
        })
        .await
        .map_err(|error| AuthenticityError::Task(error.message))
}
