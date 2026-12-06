use crate::{
    app::command_runtime::{CommandContext, CommandError},
    storage_overview,
};

/// 仓储空间的记录口径。`refresh` 为真时跳过进程内缓存重算（设置页「刷新」按钮），
/// 否则优先复用缓存。
pub(crate) fn overview(
    context: &CommandContext,
    refresh: bool,
) -> Result<storage_overview::RepositoryStorageOverview, CommandError> {
    context.run_read("get_repository_storage_overview", |session| {
        let result = if refresh {
            storage_overview::overview_uncached(session.root())
        } else {
            storage_overview::overview(session.root())
        };
        result.map_err(CommandError::from)
    })
}

pub(crate) fn scan_disk(
    context: &CommandContext,
) -> Result<storage_overview::RepositoryStorageDiskScan, CommandError> {
    context.run_foreground_read(None, |session| {
        context.report_progress("正在扫描仓库磁盘占用", 0, 0);
        storage_overview::scan_disk(
            session.root(),
            || context.is_cancelled(),
            |current, total| context.report_progress("正在扫描仓库磁盘占用", current, total),
        )
        .map_err(CommandError::from)
    })
}

/// 外置作品的按需占用：只遍历受管条目，不打开作品库，也不扫描离线盘。
pub(crate) fn scan_external_artworks(
    context: &CommandContext,
) -> Result<Vec<storage_overview::ExternalArtworkStorage>, CommandError> {
    context.run_foreground_read(None, |session| {
        storage_overview::scan_external_artworks(session.root()).map_err(CommandError::from)
    })
}
