//! GUI 与 headless 共享的业务入口。
//!
//! 每个函数只依赖 [`CommandContext`](crate::app::command_runtime::CommandContext)
//! 与领域公开服务，不接收 Tauri 的 `State` / `WebviewWindow`。适配器负责解析 DTO、
//! 检查文件选择器授权并把 `CommandError` 映射回既有错误形态。

pub(crate) mod authenticity;
pub(crate) mod backup;
pub(crate) mod cleanup;
pub(crate) mod external_artworks;
pub(crate) mod history;
pub(crate) mod library;
pub(crate) mod pin_board;
pub(crate) mod settings;
pub(crate) mod startup;
pub(crate) mod storage;

use crate::app::command_runtime::{CommandContext, CommandError, RepositorySession};

/// 从会话根目录与作品 ID 解析作品库句柄。
///
/// 作品级 use-case 一律先经这里取得句柄，再把句柄交给领域仓储；命令边界已经要求
/// 显式传入作品 ID，因此这里只做身份格式校验，不扫描作品目录去猜作品。
pub(crate) fn artwork_handle(
    session: &RepositorySession<'_>,
    artwork_id: &str,
) -> Result<crate::storage::ArtworkHandle, CommandError> {
    crate::storage::ArtworkHandle::new(session.root(), artwork_id).map_err(CommandError::from)
}

/// 作品级连接：经句柄打开该作品的数据连接。
///
/// 拆库前作品数据仍在根库，因此与 [`artwork_handle`] 指向同一文件；拆库后自然
/// 落到作品库，调用方不需要再改。
pub(crate) fn artwork_connection(
    session: &RepositorySession<'_>,
    artwork_id: &str,
) -> Result<rusqlite::Connection, CommandError> {
    artwork_handle(session, artwork_id)?
        .open_data()
        .map_err(CommandError::from)
}

/// 重放清理队列后广播待清理数量。Library、Pin-board 与 Cleanup 三个入口共用同一
/// 口径：计数失败只让事件缺少数量，不改变命令结果。
///
/// 这里写全 `crate::cleanup`：本模块内的 `cleanup` 指的是 use-case 子模块。
pub(crate) fn report_cleanup_queue(context: &CommandContext) {
    let pending = context
        .run_read("count_pending_cleanup", |session| {
            crate::cleanup::list_pending(session.root()).map_err(CommandError::from)
        })
        .map(|entries| entries.len() as u64)
        .ok();
    context.emit_cleanup_queue_changed(pending);
}
