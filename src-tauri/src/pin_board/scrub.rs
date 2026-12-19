//! 画板 DDS 的完整性扫描：记录 → 文件（缺失/损坏）与文件 → 记录（孤儿）。
//!
//! 只报告、不自动修复：缺失 DDS 的修复属历史迁移议题。扫描在仓库操作锁内运行
//! （调用方保证与调度器、前台长命令、画板写入互斥），因此不设宽限期；孤儿 DDS 的
//! 清理入口是 `cleanup::scan_unreferenced` 的报告 + 确认清理流程。

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use crate::error::{keys, AppError};
use crate::{pin_board::dds, storage};

use super::repository::{board_relative_path, is_dds_name, BOARD_DIRECTORY};

/// 画板 DDS 完整性扫描结果。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BoardDdsReport {
    /// 检查的位图条目（`pin_board_bitmaps`）记录数。文字条目没有实体文件，不计入。
    pub(crate) bitmaps: u64,
    /// 记录存在但 DDS 文件缺失。
    pub(crate) missing: u64,
    /// 文件存在但路径归属、DDS/BC7 头、尺寸、长度或 BC7 解码校验失败。
    pub(crate) corrupt: u64,
    /// 磁盘上存在但无 `pin_board_bitmaps` 记录的 DDS。
    pub(crate) orphans: u64,
}

enum DdsCheck {
    Ok,
    Missing,
    Corrupt,
}

/// 双向检查画板 DDS：逐条位图载荷校验其 DDS，再遍历画板目录统计无记录的孤儿
/// DDS。文字等无实体文件的条目跳过。只报告，不修改数据库或磁盘。
pub(crate) fn scrub_board_dds(
    root: &Path,
    cancelled: impl Fn() -> bool,
    progress: impl Fn(u64, u64),
) -> Result<BoardDdsReport, AppError> {
    let split = storage::is_split_repository(root)?;
    let mut records = Vec::new();
    let mut skipped_artworks = HashSet::new();
    let mut artwork_roots: HashMap<String, PathBuf> = HashMap::new();
    if split {
        // 拆库迁移失败的作品仍留在根库里，载荷也仍在盘上：`artwork_ids` 已把它们
        // 排除，这里必须显式登记为「跳过」，否则它们的画板 DDS 会被统计成孤儿。
        skipped_artworks.extend(crate::library::migration_failed_artwork_ids(root)?);
        for artwork_id in crate::library::artwork_ids(root)? {
            let handle = match storage::ArtworkHandle::new(root, &artwork_id) {
                Ok(handle) => handle,
                Err(error) => {
                    log::warn!("作品 {artwork_id} 的作品句柄不可用，跳过画板 DDS 校验：{error}");
                    skipped_artworks.insert(artwork_id);
                    continue;
                }
            };
            let connection = match handle.open_data() {
                Ok(connection) => connection,
                Err(error) => {
                    log::warn!("作品 {artwork_id} 的作品库不可用，跳过画板 DDS 校验：{error}");
                    skipped_artworks.insert(artwork_id);
                    continue;
                }
            };
            artwork_roots.insert(artwork_id.clone(), handle.root().to_path_buf());
            records.extend(load_board_records(&connection)?);
        }
    } else {
        records = load_board_records(&storage::open_repository(root)?)?;
    }
    let mut disk = Vec::new();
    collect_board_dds_files(root, &mut disk)?;

    let total = (records.len() + disk.len()) as u64;
    let mut report = BoardDdsReport::default();
    let mut checked = 0_u64;
    let mut referenced = HashSet::new();
    for (artwork_id, board_id, image_id, file_path, width, height) in &records {
        if cancelled() {
            return Err(AppError::cancelled(
                keys::errors::pin_board::scrub::SCRUB_BOARD_DDS,
            ));
        }
        report.bitmaps += 1;
        let relative = board_dds_relative_path(artwork_id, *board_id, *image_id);
        referenced.insert(relative.clone());
        let expected_name = format!("{image_id}.dds");
        let check = if file_path != &expected_name {
            DdsCheck::Corrupt
        } else {
            match (u32::try_from(*width), u32::try_from(*height)) {
                (Ok(width), Ok(height)) => {
                    match resolve_board_path(root, &artwork_roots, artwork_id, &relative) {
                        Ok(path) => check_dds_file(&path, width, height),
                        Err(_) => DdsCheck::Corrupt,
                    }
                }
                _ => DdsCheck::Corrupt,
            }
        };
        match check {
            DdsCheck::Ok => {}
            DdsCheck::Missing => report.missing += 1,
            DdsCheck::Corrupt => report.corrupt += 1,
        }
        checked += 1;
        progress(checked, total);
    }
    for relative in disk {
        if cancelled() {
            return Err(AppError::cancelled(
                keys::errors::pin_board::scrub::SCRUB_BOARD_DDS,
            ));
        }
        if storage::artwork_id_in_relative_path(&relative)
            .is_some_and(|owner| skipped_artworks.contains(owner))
        {
            checked += 1;
            progress(checked, total);
            continue;
        }
        if !referenced.contains(&relative) {
            report.orphans += 1;
        }
        checked += 1;
        progress(checked, total);
    }
    Ok(report)
}

/// 画板位图记录：`(artwork_id, board_id, item_id, file_path, width, height)`。
type BoardRecord = (String, i64, i64, String, i64, i64);

/// 一个作品库里的画板位图记录清单。
fn load_board_records(connection: &rusqlite::Connection) -> Result<Vec<BoardRecord>, AppError> {
    let mut statement = connection
        .prepare(
            "SELECT b.artwork_id, i.board_id, i.id, bm.file_path, bm.width, bm.height
               FROM pin_board_items i
               JOIN pin_board_bitmaps bm ON bm.item_id = i.id
               JOIN pin_boards b ON b.id = i.board_id
              ORDER BY b.artwork_id, i.board_id, i.id",
        )
        .map_err(storage::database_error)?;
    let records = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(records)
}

fn board_dds_relative_path(artwork_id: &str, board_id: i64, image_id: i64) -> String {
    format!(
        "{}/{image_id}.dds",
        board_relative_path(artwork_id, board_id)
    )
}

/// 校验单条记录的 DDS：路径归属（文件名须为 `<item-id>.dds`，由调用方先行判定）、
/// 文件存在、DDS/DX10/BC7 头、声明尺寸与记录一致、数据长度、BC7 解码。
fn check_dds_file(path: &Path, width: u32, height: u32) -> DdsCheck {
    if !path.is_file() {
        return if path.exists() {
            DdsCheck::Corrupt
        } else {
            DdsCheck::Missing
        };
    }
    let bytes = match dds::read_limited(
        path,
        dds::MAX_DDS_BYTES,
        keys::common::label::BOARD_DDS_IMAGE,
    ) {
        Ok(bytes) => bytes,
        Err(_) => return DdsCheck::Corrupt,
    };
    let dimensions = match dds::dds_dimensions(&bytes) {
        Ok(dimensions) => dimensions,
        Err(_) => return DdsCheck::Corrupt,
    };
    if dimensions != (width, height) {
        return DdsCheck::Corrupt;
    }
    if dds::validate_dds_payload(&bytes, width, height).is_err() {
        return DdsCheck::Corrupt;
    }
    if dds::validate_bc7_decodable(&bytes, width, height).is_err() {
        return DdsCheck::Corrupt;
    }
    DdsCheck::Ok
}

/// 解析一条画板记录的文件路径：库内作品按仓库根，外置作品按各自的作品根。
fn resolve_board_path(
    root: &Path,
    artwork_roots: &HashMap<String, PathBuf>,
    artwork_id: &str,
    relative: &str,
) -> Result<PathBuf, AppError> {
    match artwork_roots.get(artwork_id) {
        Some(artwork_root) => {
            storage::resolve_artwork_logical_path(artwork_root, artwork_id, relative)
        }
        None => storage::resolve_path(root, relative),
    }
}

/// 收集库内与库外全部作品画板 DDS 的逻辑路径（`/` 分隔）。目录缺失按空处理。
fn collect_board_dds_files(root: &Path, files: &mut Vec<String>) -> Result<(), AppError> {
    for (artwork_id, artwork_root) in storage::artwork_root_entries(root)? {
        let boards = artwork_root.join(BOARD_DIRECTORY);
        let board_entries = match fs::read_dir(&boards) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(
                    AppError::io(keys::errors::pin_board::contracts::SCAN_CANDIDATES)
                        .with_param("error", error),
                )
            }
        };
        for board in board_entries {
            let board = board.map_err(|error| {
                AppError::io(
                    keys::errors::pin_board::contracts::scan_candidates::READ_BOARD_ENTRY_FAILED,
                )
                .with_param("error", error)
            })?;
            if !board
                .file_type()
                .map_err(|error| {
                    AppError::io(keys::errors::pin_board::contracts::scan_candidates::READ_BOARD_ENTRY_TYPE_FAILED)
                        .with_param("error", error)
                })?
                .is_dir()
            {
                continue;
            }
            collect_dds_in_directory(&artwork_root, &artwork_id, &board.path(), files)?;
        }
    }
    Ok(())
}

fn collect_dds_in_directory(
    artwork_root: &Path,
    artwork_id: &str,
    directory: &Path,
    files: &mut Vec<String>,
) -> Result<(), AppError> {
    let entries = fs::read_dir(directory).map_err(|error| {
        AppError::io(keys::errors::pin_board::scrub::COLLECT_DDS_IN_DIRECTORY)
            .with_param("path", directory.display())
            .with_param("error", error)
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            AppError::io(keys::errors::pin_board::scrub::collect_dds_in_directory::READ_BOARD_IMAGE_FOLDER_FAILED)
                .with_param("error", error)
        })?;
        if !entry
            .file_type()
            .map_err(|error| {
                AppError::io(keys::errors::pin_board::scrub::collect_dds_in_directory::READ_BOARD_IMAGE_ENTRY_TYPE_FAILED)
                    .with_param("error", error)
            })?
            .is_file()
        {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if is_dds_name(name) {
            files.push(storage::logical_path_in_artwork(
                artwork_root,
                artwork_id,
                &entry.path(),
            )?);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use rusqlite::params;

    use super::*;

    fn test_repository() -> (tempfile::TempDir, String, i64) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        fs::create_dir(&root).unwrap();
        crate::library::initialize(&root).unwrap();
        let artwork_id = storage::new_id();
        let now = storage::now_ms().unwrap();
        let connection = storage::open_repository(&root).unwrap();
        connection
            .execute(
                "INSERT INTO library_nodes (id, kind, title, position, created_ms, updated_ms)
                 VALUES (?1, 'artwork', '测试作品', 0, ?2, ?2)",
                params![artwork_id, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO artworks (id, created_ms, updated_ms) VALUES (?1, ?2, ?2)",
                params![artwork_id, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO pin_boards
                   (id, artwork_id, name, sort_order, now_step, max_step, revision,
                    created_ms, updated_ms)
                 VALUES (1, ?1, '画板', 0, 0, 0, ?2, ?3, ?3)",
                params![artwork_id, "0".repeat(64), now],
            )
            .unwrap();
        (directory, artwork_id, 1)
    }

    fn insert_image(root: &Path, board_id: i64, item_id: i64, width: u32, height: u32) {
        storage::open_repository(root)
            .unwrap()
            .execute_batch(&format!(
                "INSERT INTO pin_board_items (id, board_id, kind, created_ms)
                   VALUES ({item_id}, {board_id}, 0, 0);
                 INSERT INTO pin_board_bitmaps (item_id, file_path, width, height)
                   VALUES ({item_id}, '{item_id}.dds', {width}, {height});"
            ))
            .unwrap();
    }

    fn board_directory(root: &Path, artwork_id: &str, board_id: i64) -> std::path::PathBuf {
        root.join("artworks")
            .join(artwork_id)
            .join(BOARD_DIRECTORY)
            .join(board_id.to_string())
    }

    /// 生成一份合法 BC7 DDS（`width`×`height`，4 的倍数）。
    fn valid_dds(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([10, 20, 30, 255]));
        dds::encode_bc7_dds(&image).unwrap()
    }

    #[test]
    fn reports_missing_corrupt_and_orphan_dds() {
        let (directory, artwork_id, board_id) = test_repository();
        let root = directory.path().join("repository");
        let board = board_directory(&root, &artwork_id, board_id);
        fs::create_dir_all(&board).unwrap();

        // 缺失：记录存在但没有文件。
        insert_image(&root, board_id, 1, 8, 8);
        // 损坏：文件存在但头部尺寸与记录不符。
        insert_image(&root, board_id, 2, 8, 8);
        fs::write(board.join("2.dds"), valid_dds(4, 4)).unwrap();
        // 正常：文件与记录一致。
        insert_image(&root, board_id, 3, 8, 8);
        fs::write(board.join("3.dds"), valid_dds(8, 8)).unwrap();
        // 孤儿：磁盘上有 DDS 但没有对应记录。
        fs::write(board.join("9.dds"), valid_dds(4, 4)).unwrap();

        let report = scrub_board_dds(&root, || false, |_, _| {}).unwrap();

        assert_eq!(
            report,
            BoardDdsReport {
                bitmaps: 3,
                missing: 1,
                corrupt: 1,
                orphans: 1,
            }
        );
    }

    #[test]
    fn accepts_a_fully_consistent_board() {
        let (directory, artwork_id, board_id) = test_repository();
        let root = directory.path().join("repository");
        let board = board_directory(&root, &artwork_id, board_id);
        fs::create_dir_all(&board).unwrap();
        insert_image(&root, board_id, 1, 8, 8);
        fs::write(board.join("1.dds"), valid_dds(8, 8)).unwrap();

        assert_eq!(
            scrub_board_dds(&root, || false, |_, _| {}).unwrap(),
            BoardDdsReport {
                bitmaps: 1,
                ..BoardDdsReport::default()
            }
        );
    }

    #[test]
    fn treats_a_mismatched_file_path_as_corrupt() {
        let (directory, artwork_id, board_id) = test_repository();
        let root = directory.path().join("repository");
        let board = board_directory(&root, &artwork_id, board_id);
        fs::create_dir_all(&board).unwrap();
        insert_image(&root, board_id, 1, 8, 8);
        storage::open_repository(&root)
            .unwrap()
            .execute(
                "UPDATE pin_board_bitmaps SET file_path = 'elsewhere.dds' WHERE item_id = 1",
                [],
            )
            .unwrap();
        fs::write(board.join("1.dds"), valid_dds(8, 8)).unwrap();

        let report = scrub_board_dds(&root, || false, |_, _| {}).unwrap();

        assert_eq!(report.corrupt, 1);
        assert_eq!(report.missing, 0);
        assert_eq!(report.orphans, 0);
    }

    /// 拆库迁移失败的作品：作品库不可读、载荷仍在盘上。它的画板 DDS 不是孤儿——
    /// 把它们报成孤儿会引导用户去删除一件只是需要重新升级的作品的数据。
    #[test]
    fn skips_the_dds_of_an_artwork_whose_split_migration_failed() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let failed = fixture.add_artwork("Failed", 1, false);
        fixture
            .root_connection()
            .execute(
                "UPDATE artworks SET migration_failed_reason = 'split failed' WHERE id = ?1",
                [&failed],
            )
            .unwrap();
        let board = fixture
            .root
            .join("artworks")
            .join(&failed)
            .join(BOARD_DIRECTORY)
            .join("1");
        fs::create_dir_all(&board).unwrap();
        fs::write(board.join("9.dds"), valid_dds(4, 4)).unwrap();

        let report = scrub_board_dds(&fixture.root, || false, |_, _| {}).unwrap();

        assert_eq!(
            report,
            BoardDdsReport::default(),
            "迁移失败作品的 DDS 既不算记录，也不能算孤儿"
        );
    }

    /// 身份记录坏了（不是合法 UUID）的作品同样要按「跳过」处理：句柄建不出来时
    /// 静默丢弃会让它的 DDS 变成孤儿报告。
    #[test]
    fn skips_the_dds_of_an_artwork_with_an_unreadable_identity() {
        const BROKEN_ID: &str = "broken-artwork";
        let fixture = crate::library::test_support::SplitFixture::new();
        let now = storage::now_ms().unwrap();
        {
            let connection = fixture.root_connection();
            connection
                .execute(
                    "INSERT INTO library_nodes
                       (id, parent_id, kind, title, position, created_ms, updated_ms)
                     VALUES (?1, NULL, 'artwork', 'Broken', 1, ?2, ?2)",
                    params![BROKEN_ID, now],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO artworks (id, created_ms, updated_ms) VALUES (?1, ?2, ?2)",
                    params![BROKEN_ID, now],
                )
                .unwrap();
        }
        let board = fixture
            .root
            .join("artworks")
            .join(BROKEN_ID)
            .join(BOARD_DIRECTORY)
            .join("1");
        fs::create_dir_all(&board).unwrap();
        fs::write(board.join("9.dds"), valid_dds(4, 4)).unwrap();

        let report = scrub_board_dds(&fixture.root, || false, |_, _| {}).unwrap();

        assert_eq!(report.orphans, 0);
    }
}
