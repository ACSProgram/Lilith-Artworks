//! 认证领域的 Tauri 命令适配器。
//!
//! 这里只保留参数校验、文件选择器授权与错误转换；发布状态、记录搜索、各类预览以及
//! 发布、导出、估算的业务体都在 `app/usecases/authenticity.rs` 与领域模块中。跨领域
//! 命令（进入/取消发布、删除记录）在 `app/workflows.rs`。

use std::path::Path;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use tauri::State;
use tauri_plugin_fs::FsExt;

use crate::app::command_runtime::CommandError;
use crate::error::{keys, AppError};
use crate::{
    app::{command_runtime::OperationDomain, usecases, OperationCoordinator},
    platform::path::display_path,
};

use super::{
    model::{
        BranchPublication, CertificationRecordSummary, DecodeRequest, DecodeResult,
        EstimateRequest, ExportCertificationRecordRequest, FileSizeEstimate, PreviewImage,
        PreviewTileRequest, PreviewTileSource, PublicationPreview, PublicationPreviewRequest,
        StageImportRequest,
    },
    rendition,
    state::AuthenticityState,
};

#[tauri::command]
pub(crate) async fn get_branch_publication(
    artwork_id: String,
    branch_id: String,
    coordinator: State<'_, OperationCoordinator>,
    authenticity_state: State<'_, AuthenticityState>,
) -> Result<BranchPublication, CommandError> {
    let state = authenticity_state.inner().clone();
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::publication(context, &state, artwork_id, branch_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn decode_authenticity(
    request: DecodeRequest,
    coordinator: State<'_, OperationCoordinator>,
    authenticity_state: State<'_, AuthenticityState>,
    window: tauri::WebviewWindow,
) -> Result<DecodeResult, CommandError> {
    ensure_dialog_authorized(
        &window.fs_scope(),
        Path::new(request.input_path.trim()),
        keys::common::label::INPUT_IMAGE,
    )
    .map_err(CommandError::from)?;
    let state = authenticity_state.inner().clone();
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::decode(context, &state, request)
        })
        .await
}

#[tauri::command]
pub(crate) async fn search_certification_records(
    query: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<Vec<CertificationRecordSummary>, CommandError> {
    let query = query.trim().to_owned();
    if query.chars().count() > 160 {
        return Err(CommandError::from(AppError::invalid_input(
            keys::errors::authenticity::commands::SEARCH_CERTIFICATION_RECORDS,
        )));
    }
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::search_records(context, query)
        })
        .await
}

/// 手动重建根库认证索引：纯投影修复，不改作品库。长任务、可取消、有进度；
/// 单个作品库不可读时跳过并在结果中指名。
#[tauri::command]
pub(crate) async fn rebuild_certification_index(
    coordinator: State<'_, OperationCoordinator>,
) -> Result<crate::projection::CertificationIndexRebuildReport, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::rebuild_certification_index(context)
        })
        .await
}

#[tauri::command]
pub(crate) async fn preview_authenticity_image(
    path: String,
    coordinator: State<'_, OperationCoordinator>,
    window: tauri::WebviewWindow,
) -> Result<PreviewImage, CommandError> {
    ensure_dialog_authorized(
        &window.fs_scope(),
        Path::new(path.trim()),
        keys::common::label::PREVIEW_IMAGE,
    )
    .map_err(CommandError::from)?;
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::preview_external_image(context, path)
        })
        .await
}

/// 拖放导入的待识别图片：前端读取原始字节后由本命令落到进程临时目录并授权。
///
/// 桌面 WebView 在 Windows 上启用 HTML5 拖放后无法从 `File` 对象取得绝对路径，
/// 因此前端读取字节、这里落盘，再复用既有的外部图片预览与识别流程。落盘目录位于
/// 系统临时目录（仓库之外），路径立即加入文件系统 scope，使后续预览与识别仍走
/// 同一条「路径必须被显式授权」的检查，不新增可绕过的入口。
///
/// 目录的创建、退出删除与崩溃残留清扫见 `drop_stage`。
#[tauri::command]
pub(crate) async fn stage_authenticity_input(
    request: StageImportRequest,
    window: tauri::WebviewWindow,
) -> Result<String, CommandError> {
    const MAX_DROP_BYTES: usize = 256 * 1024 * 1024;
    let extension = Path::new(request.file_name.trim())
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !rendition::supports_image_extension(&extension) {
        return Err(CommandError::from(AppError::invalid_input(
            keys::errors::authenticity::commands::STAGE_AUTHENTICITY_INPUT,
        )));
    }
    let bytes = STANDARD
        .decode(request.data_base64.as_bytes())
        .map_err(|_| {
            CommandError::from(AppError::invalid_input(
                keys::errors::authenticity::commands::stage_authenticity_input::DROPPED_IMAGE_INVALID,
            ))
        })?;
    if bytes.is_empty() {
        return Err(CommandError::from(AppError::invalid_input(
            keys::errors::authenticity::commands::stage_authenticity_input::DROPPED_IMAGE_EMPTY,
        )));
    }
    if bytes.len() > MAX_DROP_BYTES {
        return Err(CommandError::from(AppError::invalid_input(
            keys::errors::authenticity::commands::stage_authenticity_input::DROPPED_IMAGE_TOO_LARGE,
        )));
    }
    let path = super::drop_stage::write_staged_image(&bytes, &extension).map_err(|error| {
        CommandError::from(
            AppError::io(keys::errors::authenticity::commands::stage_authenticity_input::DROPPED_IMAGE_READ_ACCESS_DENIED)
                .with_param("error", error),
        )
    })?;
    window.fs_scope().allow_file(&path).map_err(|error| {
        CommandError::from(
            AppError::internal(
                keys::errors::authenticity::commands::stage_authenticity_input::DROPPED_IMAGE_READ_ACCESS_DENIED,
            )
            .with_param("error", error),
        )
    })?;
    Ok(display_path(&path))
}

#[tauri::command]
pub(crate) async fn preview_branch_artifact(
    artwork_id: String,
    branch_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<PreviewImage, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::preview_branch_artifact(context, artwork_id, branch_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn preview_branch_artifact_output(
    request: PublicationPreviewRequest,
    coordinator: State<'_, OperationCoordinator>,
    authenticity_state: State<'_, AuthenticityState>,
    window: tauri::WebviewWindow,
) -> Result<PublicationPreview, CommandError> {
    ensure_dialog_authorized(
        &window.fs_scope(),
        Path::new(request.config.certificate_path.trim()),
        keys::common::label::CERTIFICATE_CHAIN,
    )
    .map_err(CommandError::from)?;
    let state = authenticity_state.inner().clone();
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::preview_output(context, &state, request)
        })
        .await
}

#[tauri::command]
pub(crate) fn cancel_authenticity_operation(
    authenticity_state: State<'_, AuthenticityState>,
) -> Result<bool, CommandError> {
    authenticity_state
        .request_cancel()
        .map_err(CommandError::from)
}

/// 高清局部：从缓存的无签名 JPEG、分支最终成品或已授权的外部图片裁剪一块源分辨率
/// 区域，供预览与框选放大镜叠加显示。
///
/// 压缩源的令牌即缓存文件名，因此先做严格格式校验；原始源按分支解析受控成品路径；
/// 外部源与 `decode_authenticity` 使用同一条 `ensure_dialog_authorized` 授权检查，
/// 再由 `preview::tile` 做仓库边界与矩形范围校验。解码复用统一资源预算。
///
/// 命令走仓库共享读租约，不参与认证活动任务锁；前端在发布/签名进行中不发起新的
/// 局部图请求，并保留已加载的局部图。
#[tauri::command]
pub(crate) async fn preview_authenticity_tile(
    request: PreviewTileRequest,
    coordinator: State<'_, OperationCoordinator>,
    window: tauri::WebviewWindow,
) -> Result<PreviewImage, CommandError> {
    if request.source == PreviewTileSource::External {
        let path = request
            .path
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                CommandError::from(AppError::invalid_input(
                    keys::errors::authenticity::commands::PREVIEW_AUTHENTICITY_TILE,
                ))
            })?;
        ensure_dialog_authorized(
            &window.fs_scope(),
            Path::new(path),
            keys::common::label::INPUT_IMAGE,
        )
        .map_err(CommandError::from)?;
    }
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::preview_tile(context, request)
        })
        .await
}

#[tauri::command]
pub(crate) async fn preview_certification_record(
    artwork_id: String,
    record_id: String,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<PreviewImage, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::preview_certification_record(context, artwork_id, record_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn export_certification_record(
    request: ExportCertificationRecordRequest,
    coordinator: State<'_, OperationCoordinator>,
    window: tauri::WebviewWindow,
) -> Result<(), CommandError> {
    ensure_dialog_authorized(
        &window.fs_scope(),
        Path::new(request.output_path.trim()),
        keys::common::label::REEXPORT_PATH,
    )
    .map_err(CommandError::from)?;
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::export_record(context, request)
        })
        .await
}

#[tauri::command]
pub(crate) async fn estimate_authenticity_output_size(
    request: EstimateRequest,
    coordinator: State<'_, OperationCoordinator>,
) -> Result<FileSizeEstimate, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Authenticity, move |context| {
            usecases::authenticity::estimate_output(context, request)
        })
        .await
}

/// 路径授权来源。
///
/// GUI 侧的实现是 Tauri 的 filesystem scope（`window.fs_scope()`）——它由原生文件
/// 选择器写入，承载「该路径必须被用户显式选择过」这条语义；无头侧的实现是一个只
/// 允许 `--workspace` 之下路径的显式作用域（见 `src/headless.rs`）。
///
/// 实现在 `crate::path_scope`（素材板共用同一条检查），这里只按认证模块的错误类型
/// 转写结果。
pub(crate) use crate::path_scope::PathAuthorization;

pub(crate) fn ensure_dialog_authorized(
    scope: &impl PathAuthorization,
    path: &Path,
    label: impl Into<crate::i18n::UiText>,
) -> Result<(), AppError> {
    crate::path_scope::ensure_authorized(scope, path, label)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// 显式授权的作用域替身：只有被列出的路径才算已授权，用于验证外部源局部
    /// 与 `decode_authenticity` 共用同一条路径检查。
    struct StubScope(Vec<PathBuf>);

    impl PathAuthorization for StubScope {
        fn is_path_authorized(&self, path: &Path) -> bool {
            self.0.iter().any(|allowed| allowed == path)
        }
    }

    #[test]
    fn external_tile_source_requires_an_authorized_path() {
        let authorized = PathBuf::from("C:/authorized/staged.png");
        let scope = StubScope(vec![authorized.clone()]);

        assert!(ensure_dialog_authorized(&scope, &authorized, "待识别图片").is_ok());
        assert!(ensure_dialog_authorized(
            &scope,
            Path::new("C:/elsewhere/secret.png"),
            "待识别图片",
        )
        .is_err());
        // 空路径始终拒绝，不存在「未选择即放行」的分支。
        assert!(ensure_dialog_authorized(&scope, Path::new(""), "待识别图片").is_err());
    }
}
