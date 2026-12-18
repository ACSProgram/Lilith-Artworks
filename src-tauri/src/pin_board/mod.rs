//! 素材板（pin-board）领域模块：按 Artwork 的自由画布图片工作台。
//!
//! - 前端唯一入口为 `src/modules/pin-board/api.ts`，命令名与 DTO 以本模块为准；
//! - 持久化见 `repository/`（schema v6 多态条目表），笔迹几何契约见 `stroke.rs`，
//!   图像格式见 `dds.rs`，导入/粘贴落位见 `arrange.rs`（阅读序与中位数口径同时由前端
//!   `arrayEditing.ts` 镜像，供阵列排序编辑模式使用），
//!   规模上限与 DDS 引用清单见 `contracts.rs`；
//! - 普通浏览走共享读租约，保存/导入/粘贴/删除等变更走仓库 lease + 仓库操作锁
//!   （`OperationCoordinator::run_repository_write`），保持不取共享运行锁的既有语义。

pub(crate) mod arrange;
pub(crate) mod canvas_export;
pub(crate) mod contracts;
pub(crate) mod dds;
pub(crate) mod repository;
pub(crate) mod scrub;
mod stroke;
pub(crate) mod transfer;

pub(crate) use canvas_export::PinBoardCanvasExportState;
pub(crate) use contracts::PinBoardReferenceInventory;
pub(crate) use transfer::PinBoardTransferCancel;

use std::path::Path;

use serde::Serialize;
use tauri::{ipc::Response, State};
use tauri_plugin_fs::FsExt;

use crate::app::command_runtime::CommandError;
use crate::error::keys;
use crate::{
    app::{command_runtime::OperationDomain, usecases, OperationCoordinator},
    cleanup, path_scope,
    platform::clipboard,
};
use contracts::MAX_IMPORT_FILES;
use repository::{
    EditablePinBoardItem, PinBoardClipboardItem, PinBoardSummary, PinBoardView, SavePinBoardResult,
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PinBoardMutationResult {
    view: PinBoardView,
    item_ids: Vec<i64>,
}

#[tauri::command]
pub(crate) async fn list_pin_boards(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
) -> Result<Vec<PinBoardSummary>, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::list_boards(context, &artwork_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn list_pin_board_trash(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
) -> Result<Vec<PinBoardSummary>, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::list_trash(context, &artwork_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn create_pin_board(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    name: String,
) -> Result<Vec<PinBoardSummary>, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::create_board(context, &artwork_id, &name)
        })
        .await
}

#[tauri::command]
pub(crate) async fn rename_pin_board(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
    name: String,
) -> Result<PinBoardSummary, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::rename_board(context, &artwork_id, board_id, &name)
        })
        .await
}

#[tauri::command]
pub(crate) async fn trash_pin_board(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
) -> Result<(), CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::trash_board(context, &artwork_id, board_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn restore_pin_board(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
) -> Result<PinBoardSummary, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::restore_board(context, &artwork_id, board_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn reorder_pin_boards(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_ids: Vec<i64>,
) -> Result<Vec<PinBoardSummary>, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::reorder_boards(context, &artwork_id, &board_ids)
        })
        .await
}

#[tauri::command]
pub(crate) async fn delete_pin_board_permanently(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
) -> Result<cleanup::CleanupReport, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::delete_board_permanently(context, &artwork_id, board_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn empty_pin_board_trash(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
) -> Result<cleanup::CleanupReport, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::empty_trash(context, &artwork_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn load_pin_board(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
) -> Result<PinBoardView, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::load_board(context, &artwork_id, board_id)
        })
        .await
}

#[tauri::command]
pub(crate) async fn save_pin_board(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
    items: Vec<EditablePinBoardItem>,
    expected_revision: String,
) -> Result<SavePinBoardResult, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::save_board(
                context,
                &artwork_id,
                board_id,
                &items,
                &expected_revision,
            )
        })
        .await
}

#[tauri::command]
pub(crate) async fn finalize_pin_board(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
    expected_revision: String,
) -> Result<SavePinBoardResult, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::finalize_board(context, &artwork_id, board_id, &expected_revision)
        })
        .await
}

/// 画板内粘贴：位图、文字与笔迹走同一条命令、一次事务，混合选择必须原子。
///
/// 取代旧的 `paste_pin_board_images`：两条粘贴路径迟早会在校验、落位与错误文案上
/// 分叉。落位按「整组保持相对位置」处理，因此不需要阵列间距参数。
#[tauri::command]
pub(crate) async fn paste_pin_board_items(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
    items: Vec<PinBoardClipboardItem>,
    center_x: f64,
    center_y: f64,
    expected_revision: String,
) -> Result<PinBoardMutationResult, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            let (view, item_ids) = usecases::pin_board::paste_items(
                context,
                &artwork_id,
                board_id,
                &items,
                center_x,
                center_y,
                &expected_revision,
            )?;
            Ok(PinBoardMutationResult { view, item_ids })
        })
        .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // 字段平铺传参即接口形态，拆结构体只是搬运。
pub(crate) async fn import_pin_board_images(
    coordinator: State<'_, OperationCoordinator>,
    cancel: State<'_, PinBoardTransferCancel>,
    window: tauri::WebviewWindow,
    artwork_id: String,
    board_id: i64,
    paths: Vec<String>,
    center_x: f64,
    center_y: f64,
    gap_ratio: f64,
    expected_revision: String,
) -> Result<PinBoardMutationResult, CommandError> {
    // 源图路径必须由文件选择器（或剪贴板读取命令）写入文件系统 scope；仓库边界校验
    // 在 `repository::import_images` 里对 GUI 与无头两个入口一起生效。
    for path in &paths {
        path_scope::ensure_authorized(
            &window.fs_scope(),
            Path::new(path),
            keys::common::label::IMPORT_IMAGE,
        )?;
    }
    let coordinator = coordinator.inner().clone();
    cancel.reset();
    let cancelled = cancel.flag();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            context.report_progress(keys::progress::pin_board::IMPORTING_IMAGES, 0, 0);
            let (view, item_ids) = usecases::pin_board::import_images(
                context,
                &artwork_id,
                board_id,
                &paths,
                center_x,
                center_y,
                gap_ratio,
                &expected_revision,
                |current, total| {
                    context.report_progress(
                        keys::progress::pin_board::IMPORTING_IMAGES,
                        current as u64,
                        total as u64,
                    )
                },
                || transfer::is_cancelled(&cancelled),
            )?;
            Ok(PinBoardMutationResult { view, item_ids })
        })
        .await
}

#[tauri::command]
pub(crate) async fn import_pin_board_clipboard_image(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
    bytes: Vec<u8>,
    center_x: f64,
    center_y: f64,
    expected_revision: String,
) -> Result<PinBoardMutationResult, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            context.report_progress(keys::progress::pin_board::PROCESSING_CLIPBOARD_IMAGE, 0, 3);
            let (view, item_ids) = usecases::pin_board::import_clipboard_image(
                context,
                &artwork_id,
                board_id,
                &bytes,
                center_x,
                center_y,
                &expected_revision,
            )?;
            context.report_progress(keys::progress::pin_board::SAVING_CLIPBOARD_IMAGE, 3, 3);
            Ok(PinBoardMutationResult { view, item_ids })
        })
        .await
}

/// 新增文字条目：文本、字体度量、颜色与样式由前端给出，Rust 只负责存储与位置。
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(crate) async fn create_pin_board_text(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
    text: String,
    font_size: f64,
    color: String,
    align: String,
    bold: bool,
    italic: bool,
    underline: bool,
    measured_width: f64,
    measured_height: f64,
    center_x: f64,
    center_y: f64,
    expected_revision: String,
) -> Result<PinBoardMutationResult, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            let (view, item_ids) = usecases::pin_board::create_text(
                context,
                &artwork_id,
                board_id,
                &text,
                font_size,
                &color,
                &align,
                repository::TextStyle {
                    bold,
                    italic,
                    underline,
                },
                measured_width,
                measured_height,
                center_x,
                center_y,
                &expected_revision,
            )?;
            Ok(PinBoardMutationResult { view, item_ids })
        })
        .await
}

/// 新增笔迹条目：几何 BLOB 由前端编码（布局见 `stroke.rs`），原生端只校验结构与
/// 包围盒。`geometry` 走普通参数（`Uint8Array` → JSON 数字数组），与
/// `import_pin_board_clipboard_image` 的字节参数同一条通道——单笔 4096 点约
/// 20 KB 原始数据、约 75 KB JSON，不值得为此另开一条原始载荷通道。
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(crate) async fn create_pin_board_stroke(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
    tool: u8,
    color: String,
    stroke_width: f64,
    width: f64,
    height: f64,
    geometry: Vec<u8>,
    center_x: f64,
    center_y: f64,
    expected_revision: String,
) -> Result<PinBoardMutationResult, CommandError> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            let (view, item_ids) = usecases::pin_board::create_stroke(
                context,
                &artwork_id,
                board_id,
                tool,
                &color,
                stroke_width,
                width,
                height,
                &geometry,
                center_x,
                center_y,
                &expected_revision,
            )?;
            Ok(PinBoardMutationResult { view, item_ids })
        })
        .await
}

/// 读取整板笔迹几何（二进制，布局见 `stroke::encode_batch`）：`u32 条目数` +
/// 每条目 `(u32 itemId, u8 tool, u32 color, f32 strokeWidth, f32 width, f32 height,
/// u32 geometryLen, bytes)`。前端一次解析成 `Map<itemId, StrokeGeometry>`，零 JSON。
#[tauri::command]
pub(crate) async fn read_pin_board_strokes(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
) -> Result<Response, CommandError> {
    let coordinator = coordinator.inner().clone();
    let bytes = coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::read_strokes(context, &artwork_id, board_id)
        })
        .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
pub(crate) async fn export_pin_board_images(
    coordinator: State<'_, OperationCoordinator>,
    cancel: State<'_, PinBoardTransferCancel>,
    window: tauri::WebviewWindow,
    artwork_id: String,
    board_id: i64,
    item_ids: Vec<i64>,
    output_directory: String,
) -> Result<usize, CommandError> {
    path_scope::ensure_authorized(
        &window.fs_scope(),
        Path::new(output_directory.trim()),
        keys::common::label::EXPORT_DIRECTORY,
    )?;
    let coordinator = coordinator.inner().clone();
    cancel.reset();
    let cancelled = cancel.flag();
    coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::export_images(
                context,
                &artwork_id,
                board_id,
                &item_ids,
                &output_directory,
                |current, total| {
                    context.report_progress(
                        keys::progress::pin_board::EXPORTING_IMAGES,
                        current as u64,
                        total as u64,
                    )
                },
                || transfer::is_cancelled(&cancelled),
            )
        })
        .await
}

/// 取消正在进行的图片传输（导入/导出图片）。
///
/// 整画布导出不经过这里：那条例程由前端逐块推进，取消标记在渲染器里。多调一次没有
/// 副作用——没有传输时只留下一个会在下一次传输开始时复位的标记。
#[tauri::command]
pub(crate) async fn cancel_pin_board_transfer(
    cancel: State<'_, PinBoardTransferCancel>,
) -> Result<(), CommandError> {
    cancel.request();
    Ok(())
}

#[tauri::command]
pub(crate) async fn read_pin_board_image_png(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
    item_id: i64,
) -> Result<Response, CommandError> {
    let coordinator = coordinator.inner().clone();
    let bytes = coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::read_image_png(context, &artwork_id, board_id, item_id)
        })
        .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
pub(crate) async fn read_pin_board_texture(
    coordinator: State<'_, OperationCoordinator>,
    artwork_id: String,
    board_id: i64,
    item_id: i64,
    max_dimension: u32,
) -> Result<Response, CommandError> {
    let cache_level = coordinator
        .inner()
        .app_state()
        .pin_board_texture_cache_level();
    let coordinator = coordinator.inner().clone();
    let bytes = coordinator
        .spawn(OperationDomain::PinBoard, move |context| {
            usecases::pin_board::read_texture(
                context,
                &artwork_id,
                board_id,
                item_id,
                max_dimension,
                &cache_level,
            )
        })
        .await?;
    Ok(Response::new(bytes))
}

/// 读取剪贴板里的文件路径（Windows `CF_HDROP`）。
///
/// 这是「复制文件后在素材板里粘贴」的入口：路径由本命令自己从系统剪贴板读出，不是
/// 渲染进程传进来的值，因此可以在这里把它们加入文件系统 scope——随后
/// `import_pin_board_images` 仍走同一条「路径必须已被授权」的检查，既不破坏粘贴
/// 流程，也不新增一条绕过授权的通道。只授权确实存在的文件。
#[tauri::command]
pub(crate) fn read_pin_board_clipboard_paths(
    window: tauri::WebviewWindow,
) -> Result<Vec<String>, CommandError> {
    // 平台剪贴板读取返回全部文件路径；「最多导入多少个」是素材板的业务上限，
    // 在这里按 `MAX_IMPORT_FILES` 截断（与迁移前在读取侧截断的结果一致）。
    let mut paths = clipboard::file_paths()?;
    if paths.len() > MAX_IMPORT_FILES {
        paths.truncate(MAX_IMPORT_FILES);
    }
    for path in &paths {
        let file = Path::new(path);
        if file.is_file() {
            path_scope::authorize_path(&window, file)?;
        }
    }
    Ok(paths)
}
