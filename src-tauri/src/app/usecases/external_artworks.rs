//! 外置作品管理的应用层入口。命令适配器只做参数解析与对话框授权。

use std::path::Path;

use crate::error::{keys, AppError};
use crate::{
    app::{command_runtime::CommandContext, scheduling::TaskKind},
    library::{
        self, ExternalArtworkDetail, ExternalMoveReport, ExternalRelocationReport, RelocatedArtwork,
    },
};

pub(crate) fn list(context: &CommandContext) -> Result<Vec<ExternalArtworkDetail>, AppError> {
    context.run_read("list_external_artworks", |session| {
        library::list_external_artworks(session.root())
    })
}

pub(crate) fn relocate(
    context: &CommandContext,
    artwork_id: &str,
    directory: &Path,
) -> Result<RelocatedArtwork, AppError> {
    // 目标作品可能离线，作品级锁会在离线时直接拒绝；这类操作取全仓写闸门，
    // 真正的互斥由新作品根的作品锁保证。
    context.run_write(|session| {
        library::relocate_external_artwork(session.root(), artwork_id, directory)
    })
}

pub(crate) fn relocate_by_directory(
    context: &CommandContext,
    directory: &Path,
) -> Result<ExternalRelocationReport, AppError> {
    context.run_write(|session| {
        library::relocate_external_artworks_by_directory(session.root(), directory)
    })
}

pub(crate) fn move_to_internal(
    context: &CommandContext,
    artwork_id: &str,
) -> Result<ExternalMoveReport, AppError> {
    // 作品作用域留空：作品根锁由 usecase 内部显式持有，并在删源前释放，
    // 否则仍在持有的锁库会让源文件夹永远判不空。
    context.run_foreground_task(None, None, TaskKind::Generic, |session| {
        context.report_progress(keys::progress::external_artworks::COPYING_FILES, 0, 1000);
        let report =
            library::move_external_artwork_to_internal(session.root(), artwork_id, || {
                context.is_cancelled()
            })?;
        context.report_progress(
            keys::progress::external_artworks::MOVED_TO_LIBRARY,
            1000,
            1000,
        );
        Ok(report)
    })
}
