use crate::{
    app::command_runtime::{CommandContext, CommandError},
    cleanup,
    pin_board::repository::{
        self, EditablePinBoardItem, PinBoardClipboardItem, PinBoardSummary, PinBoardView,
        SavePinBoardResult, TextStyle,
    },
};

/// 画板 DDS 双向检查：无头 `scrub-board-dds` 与 GUI 仓库完整性扫描共用同一领域实现。
#[cfg(feature = "headless")]
pub(crate) fn scrub_board_dds(
    context: &CommandContext,
) -> Result<crate::pin_board::scrub::BoardDdsReport, CommandError> {
    context.run_foreground_read(None, |session| {
        crate::pin_board::scrub::scrub_board_dds(
            session.root(),
            || context.is_cancelled(),
            |current, total| context.report_progress("画板 DDS 完整性检查", current, total),
        )
        .map_err(CommandError::from)
    })
}

pub(crate) fn list_boards(
    context: &CommandContext,
    artwork_id: &str,
) -> Result<Vec<PinBoardSummary>, CommandError> {
    let label = format!("list_pin_boards artwork={artwork_id}");
    context.run_read(&label, |session| {
        let connection = super::artwork_connection(session, artwork_id)?;
        repository::list_boards(&connection, session.root(), artwork_id).map_err(CommandError::from)
    })
}

pub(crate) fn list_trash(
    context: &CommandContext,
    artwork_id: &str,
) -> Result<Vec<PinBoardSummary>, CommandError> {
    context.run_read("list_pin_board_trash", |session| {
        let connection = super::artwork_connection(session, artwork_id)?;
        repository::list_trash(&connection, session.root(), artwork_id).map_err(CommandError::from)
    })
}

pub(crate) fn create_board(
    context: &CommandContext,
    artwork_id: &str,
    name: &str,
) -> Result<Vec<PinBoardSummary>, CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        repository::create_board(&mut connection, session.root(), artwork_id, name)
            .map_err(CommandError::from)?;
        repository::list_boards(&connection, session.root(), artwork_id).map_err(CommandError::from)
    })
}

/// 无头入口需要新建画板的修订号与名称；与 GUI 共用同一领域创建流程。
#[cfg(feature = "headless")]
pub(crate) fn create_board_context(
    context: &CommandContext,
    artwork_id: &str,
    name: &str,
) -> Result<(PinBoardSummary, repository::BoardContext), CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        let summary = repository::create_board(&mut connection, session.root(), artwork_id, name)
            .map_err(CommandError::from)?;
        let board_id = summary.board_id;
        let board_context = repository::open_board_context(&connection, session.root(), board_id)
            .map_err(CommandError::from)?;
        Ok((summary, board_context))
    })
}

pub(crate) fn rename_board(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
    name: &str,
) -> Result<PinBoardSummary, CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        repository::rename_board(&mut connection, session.root(), board_id, name)
            .map_err(CommandError::from)
    })
}

pub(crate) fn trash_board(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
) -> Result<(), CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        repository::trash_board(&mut connection, session.root(), board_id)
            .map_err(CommandError::from)
    })
}

pub(crate) fn restore_board(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
) -> Result<PinBoardSummary, CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        repository::restore_board(&mut connection, session.root(), board_id)
            .map_err(CommandError::from)
    })
}

pub(crate) fn reorder_boards(
    context: &CommandContext,
    artwork_id: &str,
    board_ids: &[i64],
) -> Result<Vec<PinBoardSummary>, CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        repository::reorder_boards(&mut connection, session.root(), artwork_id, board_ids)
            .map_err(CommandError::from)
    })
}

pub(crate) fn delete_board_permanently(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
) -> Result<cleanup::CleanupReport, CommandError> {
    let report = context.run_repository_write_artwork(artwork_id, |session| {
        // 画板写入不走投影，清理队列又在作品库里：先置清理脏标记，否则下面入队的
        // 画板目录条目会被定向开库跳过。
        crate::cleanup::mark_cleanup_dirty(&super::artwork_handle(session, artwork_id)?)
            .map_err(CommandError::from)?;
        let mut connection = super::artwork_connection(session, artwork_id)?;
        let cleanup_ids = repository::delete_board_permanently(&mut connection, board_id)
            .map_err(CommandError::from)?;
        cleanup::run_cancellable(session.root(), &cleanup_ids, context.cancel())
            .map_err(CommandError::from)
    })?;
    super::report_cleanup_queue(context);
    Ok(report)
}

pub(crate) fn empty_trash(
    context: &CommandContext,
    artwork_id: &str,
) -> Result<cleanup::CleanupReport, CommandError> {
    let report = context.run_repository_write_artwork(artwork_id, |session| {
        // 同 `delete_board_permanently`：清理队列在作品库里，写前先置标记。
        crate::cleanup::mark_cleanup_dirty(&super::artwork_handle(session, artwork_id)?)
            .map_err(CommandError::from)?;
        let mut connection = super::artwork_connection(session, artwork_id)?;
        let cleanup_ids =
            repository::empty_trash(&mut connection, artwork_id).map_err(CommandError::from)?;
        cleanup::run_cancellable(session.root(), &cleanup_ids, context.cancel())
            .map_err(CommandError::from)
    })?;
    super::report_cleanup_queue(context);
    Ok(report)
}

pub(crate) fn load_board(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
) -> Result<PinBoardView, CommandError> {
    let label = format!("load_pin_board board={board_id}");
    context.run_read(&label, |session| {
        let connection = super::artwork_connection(session, artwork_id)?;
        repository::load_view(&connection, session.root(), board_id).map_err(CommandError::from)
    })
}

pub(crate) fn save_board(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
    items: &[EditablePinBoardItem],
    expected_revision: &str,
) -> Result<SavePinBoardResult, CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        repository::save_board(
            &mut connection,
            session.root(),
            board_id,
            items,
            expected_revision,
        )
        .map_err(CommandError::from)
    })
}

pub(crate) fn finalize_board(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
    expected_revision: &str,
) -> Result<SavePinBoardResult, CommandError> {
    // 全局屏障用于退出与切仓库收口，是有意设计。结算发生在关窗与切仓库时：用 Shutdown 优先级插队到写入闸门最前，并把等待
    // 上限压到 10 秒（原生端 15 秒兜底强退，留 5 秒余量），避免一次自动备份就让
    // 画板结算失败。
    context.run_repository_write_shutdown(|session| {
        // 结算会把被删除图层的 DDS 入队作品清理队列：写前置脏，随后的重放才看得见。
        crate::cleanup::mark_cleanup_dirty(&super::artwork_handle(session, artwork_id)?)
            .map_err(CommandError::from)?;
        let mut connection = super::artwork_connection(session, artwork_id)?;
        let (result, cleanup_ids) = repository::finalize_board(
            &mut connection,
            session.root(),
            board_id,
            expected_revision,
        )
        .map_err(CommandError::from)?;
        // 结算提交成功后单遍重放；失败只留队列可重试，不阻断结算结果。
        cleanup::replay(session.root(), &cleanup_ids);
        Ok(result)
    })
}

pub(crate) fn paste_items(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
    items: &[PinBoardClipboardItem],
    center_x: f64,
    center_y: f64,
    expected_revision: &str,
) -> Result<(PinBoardView, Vec<i64>), CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        repository::paste_items(
            &mut connection,
            session.root(),
            board_id,
            items,
            center_x,
            center_y,
            expected_revision,
        )
        .map_err(CommandError::from)
    })
}

pub(crate) fn import_images(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
    paths: &[String],
    center_x: f64,
    center_y: f64,
    gap_ratio: f64,
    expected_revision: &str,
    on_progress: impl FnMut(usize, usize),
    should_cancel: impl Fn() -> bool,
) -> Result<(PinBoardView, Vec<i64>), CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        repository::import_images(
            &mut connection,
            session.root(),
            board_id,
            paths,
            center_x,
            center_y,
            gap_ratio,
            expected_revision,
            on_progress,
            should_cancel,
        )
        .map_err(CommandError::from)
    })
}

pub(crate) fn import_clipboard_image(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
    bytes: &[u8],
    center_x: f64,
    center_y: f64,
    expected_revision: &str,
) -> Result<(PinBoardView, Vec<i64>), CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        repository::import_clipboard_image(
            &mut connection,
            session.root(),
            board_id,
            bytes,
            center_x,
            center_y,
            expected_revision,
        )
        .map_err(CommandError::from)
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn create_text(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
    text: &str,
    font_size: f64,
    color: &str,
    align: &str,
    style: TextStyle,
    measured_width: f64,
    measured_height: f64,
    center_x: f64,
    center_y: f64,
    expected_revision: &str,
) -> Result<(PinBoardView, Vec<i64>), CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        repository::create_text(
            &mut connection,
            session.root(),
            board_id,
            text,
            font_size,
            color,
            align,
            style,
            measured_width,
            measured_height,
            center_x,
            center_y,
            expected_revision,
        )
        .map_err(CommandError::from)
    })
}

/// 新增笔迹条目。与文字同一条仓库写链路：进写闸门、由领域层校验几何后落库。
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_stroke(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
    tool: u8,
    color: &str,
    stroke_width: f64,
    width: f64,
    height: f64,
    geometry: &[u8],
    center_x: f64,
    center_y: f64,
    expected_revision: &str,
) -> Result<(PinBoardView, Vec<i64>), CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        repository::create_stroke(
            &mut connection,
            session.root(),
            board_id,
            tool,
            color,
            stroke_width,
            width,
            height,
            geometry,
            center_x,
            center_y,
            expected_revision,
        )
        .map_err(CommandError::from)
    })
}

/// 批量新增笔迹：一次事务写完、末尾只读一次视图。GUI 只走单笔的 `create_stroke`，
/// 这条路径给压力测试量「真实写入成本」用，校验与落库逻辑与单笔完全相同。
/// 只有无头入口调用它，因此随 `headless` feature 门控（发布产物里不存在）。
#[cfg(feature = "headless")]
pub(crate) fn create_strokes(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
    strokes: &[repository::StrokeInsert<'_>],
    expected_revision: &str,
) -> Result<(PinBoardView, Vec<i64>), CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let mut connection = super::artwork_connection(session, artwork_id)?;
        repository::create_strokes(
            &mut connection,
            session.root(),
            board_id,
            strokes,
            expected_revision,
        )
        .map_err(CommandError::from)
    })
}

/// 读取整板笔迹几何的二进制载荷；布局见 `pin_board::stroke::encode_batch`。
pub(crate) fn read_strokes(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
) -> Result<Vec<u8>, CommandError> {
    let label = format!("read_pin_board_strokes board={board_id}");
    context.run_read(&label, |session| {
        let connection = super::artwork_connection(session, artwork_id)?;
        repository::read_strokes(&connection, session.root(), board_id).map_err(CommandError::from)
    })
}

pub(crate) fn export_images(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
    item_ids: &[i64],
    output_directory: &str,
    on_progress: impl FnMut(usize, usize),
    should_cancel: impl Fn() -> bool,
) -> Result<usize, CommandError> {
    context.run_repository_write_artwork(artwork_id, |session| {
        let connection = super::artwork_connection(session, artwork_id)?;
        repository::export_images(
            &connection,
            session.root(),
            board_id,
            item_ids,
            output_directory,
            on_progress,
            should_cancel,
        )
        .map_err(CommandError::from)
    })
}

pub(crate) fn read_image_png(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
    item_id: i64,
) -> Result<Vec<u8>, CommandError> {
    let label = format!("read_pin_board_image_png board={board_id} item={item_id}");
    context.run_read(&label, |session| {
        let connection = super::artwork_connection(session, artwork_id)?;
        repository::read_image_png(&connection, session.root(), board_id, item_id)
            .map_err(CommandError::from)
    })
}

pub(crate) fn read_texture(
    context: &CommandContext,
    artwork_id: &str,
    board_id: i64,
    item_id: i64,
    max_dimension: u32,
    cache_level: &str,
) -> Result<Vec<u8>, CommandError> {
    let label =
        format!("read_pin_board_texture board={board_id} item={item_id} dim={max_dimension}");
    context.run_read(&label, |session| {
        let connection = super::artwork_connection(session, artwork_id)?;
        repository::read_texture(
            &connection,
            session.root(),
            artwork_id,
            board_id,
            item_id,
            max_dimension,
            crate::pin_board::dds::texture_cache_budget_bytes(cache_level),
        )
        .map_err(CommandError::from)
    })
}
