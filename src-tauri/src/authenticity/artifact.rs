//! 最终成品固化：把用户选择的成品复制进仓库、登记摘要，并在失败路径上回收孤儿文件。
//!
//! 这是领域逻辑：Tauri 适配器与无头入口经 use-case 调用它，不在适配器里复制文件
//! 或登记摘要。发布态的渲染与签名见 `publish`。

use std::{fs, path::Path};

use crate::error::{keys, AppError};
use crate::i18n::UiText;

use super::error::AuthenticityError;
use crate::{
    cleanup,
    storage::{self, ArtworkHandle},
};

use super::{
    file_ops::stage_copy_with_sha256,
    publication_repository::{self, NewFinalArtifact},
    rendition::image_media_type,
};

pub(crate) fn store_final_artifact(
    handle: &ArtworkHandle,
    branch_id: &str,
    history_id: &str,
    source_value: &str,
) -> Result<(), AppError> {
    let root = handle.repository_root();
    let source = Path::new(source_value.trim());
    if !source.is_file() {
        return Err(AppError::not_found(
            keys::errors::authenticity::artifact::STORE_FINAL_ARTIFACT,
        ));
    }
    let source = source.canonicalize().map_err(|error| {
        AppError::io(keys::errors::authenticity::artifact::store_final_artifact::ACCESS_FINAL_ARTIFACT_FAILED)
            .with_param("error", error)
    })?;
    storage::ensure_outside_repository(root, &source, keys::common::label::FINAL_ARTIFACT)?;
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let media_type = image_media_type(&extension).ok_or_else(|| {
        AppError::internal(
            keys::errors::authenticity::artifact::store_final_artifact::UNSUPPORTED_ARTIFACT_FORMAT,
        )
    })?;
    let artifact_id = storage::new_id();
    let (artwork_id, _) = publication_repository::branch_head(handle, branch_id)?;
    if artwork_id != handle.artwork_id() {
        return Err(AppError::internal(
            keys::errors::authenticity::artifact::store_final_artifact::BRANCH_NOT_IN_CURRENT_ARTWORK,
        ));
    }
    let artifact_directory = publication_repository::final_artifact_directory(handle, branch_id);
    fs::create_dir_all(&artifact_directory).map_err(|error| {
        AppError::io(keys::errors::authenticity::artifact::store_final_artifact::CREATE_ARTIFACT_FOLDER_FAILED)
            .with_param("error", error)
    })?;
    let final_path = artifact_directory.join(format!("{artifact_id}.{extension}"));
    let staged = stage_copy_with_sha256(&source, &artifact_directory).map_err(|error| {
        AppError::internal(
            keys::errors::authenticity::artifact::store_final_artifact::SAVE_FINAL_ARTIFACT_FAILED,
        )
        .with_param("error", error)
    })?;
    let source_sha256 = staged.sha256.clone();
    let byte_size = staged.bytes;
    let stored_path = handle.logical_path(&final_path)?;
    let created_ms = storage::now_ms()?;
    let cleanup_id = {
        // 这条登记是「发布失败就删掉暂存成品」的意图：先置清理脏标记，失败路径的
        // 重放才看得见这个作品，不会把暂存条目永久留在作品队列里。
        cleanup::mark_cleanup_dirty(handle)?;
        let mut connection = handle.open_data()?;
        let transaction = connection.transaction().map_err(storage::database_error)?;
        let id = cleanup::enqueue_repository_file_with_hash(
            &transaction,
            &stored_path,
            &source_sha256,
            "enter_branch_publication",
        )?;
        transaction.commit().map_err(storage::database_error)?;
        id
    };
    if let Err(error) = staged.persist_noclobber(&final_path) {
        let message = match cleanup::discard(root, std::slice::from_ref(&cleanup_id)) {
            Ok(()) => UiText::keyed(keys::errors::authenticity::artifact::PUBLISH_FAILED)
                .with_param("error", error),
            Err(cleanup_error) => {
                UiText::keyed(keys::errors::authenticity::artifact::PUBLISH_FAILED_WITH_CLEANUP)
                    .with_param("error", error)
                    .with_text_param("cleanupError", cleanup_error.text())
            }
        };
        return Err(AuthenticityError::Task(message).into());
    }
    let artifact = NewFinalArtifact {
        id: &artifact_id,
        branch_id,
        history_id,
        source_path: &stored_path,
        source_sha256: &source_sha256,
        media_type,
        byte_size,
        created_ms,
    };
    if let Err(error) =
        publication_repository::insert_final_artifact(handle, &artifact, &cleanup_id)
    {
        return Err(AuthenticityError::Task(recover_failed_artifact(
            root,
            &cleanup_id,
            error.into_text(),
        ))
        .into());
    }
    Ok(())
}

fn recover_failed_artifact(root: &Path, cleanup_id: &str, error: UiText) -> UiText {
    match cleanup::run(root, &[cleanup_id.to_owned()]) {
        Ok(report) if report.failures.is_empty() => error,
        Ok(report) => UiText::keyed(keys::errors::authenticity::artifact::CLEANUP_FAILURES)
            .with_text_param("error", &error)
            .with_param("count", report.failures.len()),
        Err(cleanup_error) => {
            UiText::keyed(keys::errors::authenticity::artifact::CLEANUP_TASK_FAILED)
                .with_text_param("error", &error)
                .with_text_param("cleanupError", cleanup_error.text())
        }
    }
}
