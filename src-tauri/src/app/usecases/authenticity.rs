use std::path::{Path, PathBuf};

use crate::error::{keys, AppError};
use crate::i18n::UiText;
use crate::{
    app::command_runtime::CommandContext,
    authenticity::{
        self, AuthenticityState, BranchPublication, CertificationRecordSummary, DecodeRequest,
        DecodeResult, EnterPublicationRequest, EstimateRequest, ExportCertificationRecordRequest,
        FileSizeEstimate, PreviewImage, PreviewTileRequest, PublicationPreview,
        PublicationPreviewRequest, PublishBranchRequest, PublishResult,
    },
    backup, cleanup,
    platform::path::display_path,
    storage,
};

pub(crate) fn publication(
    context: &CommandContext,
    state: &AuthenticityState,
    artwork_id: String,
    branch_id: String,
) -> Result<BranchPublication, AppError> {
    let models_ready = state.model_files_ready();
    let model_info = state.model_info();
    context.run_read("get_branch_publication", |session| {
        let handle = super::artwork_handle(session, &artwork_id)?;
        authenticity::get_publication(&handle, &branch_id, models_ready, model_info)
    })
}

pub(crate) fn search_records(
    context: &CommandContext,
    query: String,
) -> Result<Vec<CertificationRecordSummary>, AppError> {
    context.run_read("search_certification_records", |session| {
        authenticity::search_records(session.root(), &query)
    })
}

/// 重建根库认证索引：全仓前台长任务，持有跨作品屏障，可取消、有进度。
pub(crate) fn rebuild_certification_index(
    context: &CommandContext,
) -> Result<crate::projection::CertificationIndexRebuildReport, AppError> {
    context.run_foreground_task(
        None,
        None,
        crate::app::scheduling::TaskKind::IndexRebuild,
        |session| {
            crate::projection::rebuild_certification_index(
                session.root(),
                context.cancel(),
                |label, current, total| context.report_progress(label, current, total),
            )
        },
    )
}

/// 预览仓库外的图片：文件必须存在，且规范化后不得落在仓库内（仓库内的图只走成品
/// 与记录预览，避免预览绕过受管文件口径）。
pub(crate) fn preview_external_image(
    context: &CommandContext,
    path: String,
) -> Result<PreviewImage, AppError> {
    context.run_read("preview_authenticity_image", |session| {
        let source =
            external_image_path(session.root(), &path, keys::common::label::PREVIEW_IMAGE)?;
        authenticity::make_preview(source)
    })
}

pub(crate) fn preview_branch_artifact(
    context: &CommandContext,
    artwork_id: String,
    branch_id: String,
) -> Result<PreviewImage, AppError> {
    context.run_read("preview_branch_artifact", |session| {
        let handle = super::artwork_handle(session, &artwork_id)?;
        let source = authenticity::publication_target(&handle, branch_id.trim())?.artifact_path;
        authenticity::make_preview(PathBuf::from(source))
    })
}

pub(crate) fn preview_tile(
    context: &CommandContext,
    request: PreviewTileRequest,
) -> Result<PreviewImage, AppError> {
    context.run_read("preview_authenticity_tile", |session| {
        authenticity::preview_tile(session.root(), &request)
    })
}

pub(crate) fn preview_certification_record(
    context: &CommandContext,
    artwork_id: String,
    record_id: String,
) -> Result<PreviewImage, AppError> {
    context.run_read("preview_certification_record", |session| {
        let handle = super::artwork_handle(session, &artwork_id)?;
        let source = authenticity::record_source_path(&handle, record_id.trim())?;
        authenticity::make_preview(source)
    })
}

fn external_image_path(
    root: &Path,
    value: &str,
    label: impl Into<UiText>,
) -> Result<PathBuf, AppError> {
    let label = label.into();
    let path = PathBuf::from(value.trim());
    if !path.is_file() {
        return Err(AppError::invalid_input(
            keys::errors::app::usecases::authenticity::EXTERNAL_IMAGE_PATH_MISSING,
        )
        .with_text_param("label", &label));
    }
    let canonical = path.canonicalize().map_err(|error| {
        AppError::io(keys::errors::app::usecases::authenticity::CANONICALIZE)
            .with_text_param("label", &label)
            .with_param("error", error)
    })?;
    storage::ensure_outside_repository(root, &canonical, label)?;
    Ok(canonical)
}

pub(crate) fn enter_publication(
    context: &CommandContext,
    state: &AuthenticityState,
    request: EnterPublicationRequest,
) -> Result<BranchPublication, AppError> {
    let models_ready = state.model_files_ready();
    let model_info = state.model_info();
    context.run_foreground_task(
        Some(&request.branch_id),
        Some(&request.artwork_id),
        crate::app::scheduling::TaskKind::PublicationSign,
        |session| {
            let handle = super::artwork_handle(session, &request.artwork_id)?;
            let (_, history_id) = authenticity::branch_head(&handle, &request.branch_id)?;
            context.report_progress(
                keys::progress::authenticity::FREEZE_PUBLICATION_CHECKPOINT,
                0,
                2,
            );
            backup::ensure_checkpoint(
                session.root(),
                &request.artwork_id,
                &history_id,
                context.cancel(),
                context.chunk_write_options(),
            )
            .map_err(|error| {
                context.cancelled_or(
                    keys::errors::app::usecases::authenticity::ENTER_PUBLICATION_CANCELLED,
                    error,
                )
            })?;
            context.report_progress(keys::progress::authenticity::SAVE_FINAL_ARTIFACT, 1, 2);
            authenticity::store_final_artifact(
                &handle,
                &request.branch_id,
                &history_id,
                &request.artifact_path,
            )?;
            context.report_progress(keys::progress::authenticity::BRANCH_PUBLISHED, 2, 2);
            authenticity::get_publication(&handle, &request.branch_id, models_ready, model_info)
        },
    )
}

pub(crate) fn publish(
    context: &CommandContext,
    state: &AuthenticityState,
    request: PublishBranchRequest,
) -> Result<PublishResult, AppError> {
    let operation = state.begin_operation(keys::common::label::CERTIFICATION_SIGN_PUBLISH)?;
    let branch_id = request.branch_id.clone();
    let artwork_id = request.artwork_id.clone();
    context.run_foreground_task(
        Some(&branch_id),
        Some(&artwork_id),
        crate::app::scheduling::TaskKind::PublicationSign,
        |session| {
            let handle = super::artwork_handle(session, &request.artwork_id)?;
            authenticity::publish(&handle, state, &operation, request)
        },
    )
}

/// 发布质量预览：认证活动任务的启动与 `publish` 对齐，命令层只做授权与调度。
pub(crate) fn preview_output(
    context: &CommandContext,
    state: &AuthenticityState,
    request: PublicationPreviewRequest,
) -> Result<PublicationPreview, AppError> {
    // 命令层会把这里的错误再包成 `Task`；先去掉领域错误自带的「后台任务失败」前缀，
    // 保持前端看到的文案与改造前一致。
    let operation = state.begin_operation(keys::common::label::PUBLISH_QUALITY_PREVIEW)?;
    context.run_read("preview_branch_artifact_output", |session| {
        authenticity::preview_publication(session.root(), state, &operation, request)
    })
}

pub(crate) fn export_record(
    context: &CommandContext,
    request: ExportCertificationRecordRequest,
) -> Result<(), AppError> {
    context.run_read("export_certification_record", |session| {
        let handle = super::artwork_handle(session, &request.artwork_id)?;
        let source = authenticity::record_source_path(&handle, request.record_id.trim())?;
        authenticity::export_record(session.root(), &source, &request.output_path)
    })
}

pub(crate) fn estimate_output(
    context: &CommandContext,
    request: EstimateRequest,
) -> Result<FileSizeEstimate, AppError> {
    context.run_read("estimate_authenticity_output_size", |session| {
        authenticity::estimate_output_size(session.root(), &request)
    })
}

pub(crate) fn cancel_publication(
    context: &CommandContext,
    artwork_id: &str,
    branch_id: &str,
) -> Result<cleanup::CleanupReport, AppError> {
    context.run_write_artwork(Some(branch_id), artwork_id, |session| {
        let handle = super::artwork_handle(session, artwork_id)?;
        let removed = authenticity::remove_artifact(&handle, branch_id)?;
        for relative in &removed.retained_paths {
            log::warn!(
                "[cleanup] retained {}：内容已变化或文件不存在",
                display_path(&session.root().join(relative))
            );
        }
        cleanup::run_cancellable(session.root(), &removed.cleanup_ids, context.cancel())
    })
}

pub(crate) fn delete_certification_record(
    context: &CommandContext,
    artwork_id: &str,
    record_id: &str,
) -> Result<cleanup::CleanupReport, AppError> {
    let record_id = record_id.trim().to_owned();
    // 先读取记录所属分支用于运行锁作用域；真正的删除在独占锁内进行。
    let branch_id = context.run_read("delete_certification_record", |session| {
        let handle = super::artwork_handle(session, artwork_id)?;
        authenticity::record_branch(&handle, &record_id)
    })?;
    context.run_write_artwork(Some(&branch_id), artwork_id, |session| {
        let handle = super::artwork_handle(session, artwork_id)?;
        let cleanup_ids = authenticity::remove_record(&handle, &record_id)?;
        cleanup::run_cancellable(session.root(), &cleanup_ids, context.cancel())
    })
}

pub(crate) fn decode(
    context: &CommandContext,
    state: &AuthenticityState,
    request: DecodeRequest,
) -> Result<DecodeResult, AppError> {
    context.run_read("decode_authenticity", |session| {
        authenticity::decode(session.root(), state, request)
    })
}
