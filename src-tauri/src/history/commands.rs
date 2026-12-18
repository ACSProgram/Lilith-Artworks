use tauri::State;

use crate::app::command_runtime::CommandError;
use crate::app::{command_runtime::OperationDomain, usecases, OperationCoordinator};

use super::{ArtworkHistory, RenameHistoryNodeRequest};

#[tauri::command]
pub(crate) async fn get_artwork_history(
    artwork_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<ArtworkHistory, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::History, move |context| {
            usecases::history::list(context, &artwork_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn get_history_node_format(
    artwork_id: String,
    history_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<Option<String>, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::History, move |context| {
            usecases::history::node_format(context, &artwork_id, &history_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn get_history_node_thumbnail(
    artwork_id: String,
    history_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<super::NodePreview, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::History, move |context| {
            usecases::history::thumbnail(context, &artwork_id, &history_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn refresh_history_node_thumbnail(
    artwork_id: String,
    history_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<Option<String>, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::History, move |context| {
            usecases::history::refresh_thumbnail(context, &artwork_id, &history_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn rename_history_node(
    request: RenameHistoryNodeRequest,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<ArtworkHistory, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::History, move |context| {
            usecases::history::rename_node(context, request)
        })
        .await
}
