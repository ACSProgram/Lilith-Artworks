//! 拆库升级的源库准备：把 v1–v5 旧库变成一份可读的 v6 工作副本。
//!
//! 计划 §4.7 / §5.3 步骤 6：v1–v5 先用 SQLite 在线备份 API 生成工作副本，再在副本上
//! 跑冻结的 `v1 → v6` 迁移链；**不复制主文件绕过 WAL**——已提交但未 checkpoint 的
//! 数据只在 `-wal` 里，直接复制主文件会读到旧状态。v6 直接只读使用原根库，不生成副本。
//!
//! 迁移只发生在工作副本上；原根库与它的 WAL 状态都不动，回退只需要保留旧根库。

use std::{fs, path::Path};

use rusqlite::Connection;

use crate::error::{keys, AppError};
use crate::storage;

use super::{migrate, newer_version_error, repository_version, SCHEMA_VERSION};

/// 准备一个 v6 源库连接，供拆库迁移读取。
///
/// - 版本等于当前 `SCHEMA_VERSION`（v6）：直接打开并返回原根库连接。
/// - 版本低于 v6：在 `working_copy` 生成在线备份副本，并对副本跑冻结迁移链到 v6。
/// - 版本高于 v6：拒绝，不静默降级。
///
/// 返回的连接可读但不代表「可安全写回」：调用方只应从中读取数据。
pub(crate) fn prepare_v6_source(
    source_database: &Path,
    working_copy: &Path,
) -> Result<Connection, AppError> {
    let source = storage::open_database(source_database)?;
    let version = repository_version(&source)?;
    if version > SCHEMA_VERSION {
        return Err(newer_version_error(version));
    }
    if version == SCHEMA_VERSION {
        return Ok(source);
    }
    if version < 1 {
        return Err(
            AppError::repository_invalid(keys::errors::library::schema::migrate::MIGRATE)
                .with_param("version", version),
        );
    }

    if let Some(parent) = working_copy.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            AppError::io(keys::errors::library::schema::source::PREPARE_V6_SOURCE)
                .with_param("error", error)
        })?;
    }
    storage::remove_database_files(working_copy, keys::common::label::UPGRADE_WORKING_COPY)?;
    source
        .backup(rusqlite::MAIN_DB, working_copy, None)
        .map_err(|error| {
            AppError::internal(keys::errors::library::schema::source::prepare_v6_source::CREATE_UPGRADE_COPY_FAILED)
                .with_param("error", error)
        })?;
    drop(source);

    let mut copy = storage::open_database(working_copy)?;
    migrate(&mut copy)?;
    let migrated = repository_version(&copy)?;
    if migrated != SCHEMA_VERSION {
        return Err(AppError::internal(
            keys::errors::library::schema::source::prepare_v6_source::UPGRADE_COPY_INCOMPLETE,
        )
        .with_param("migrated", migrated)
        .with_param("SCHEMA_VERSION", SCHEMA_VERSION));
    }
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rusqlite::params;

    use super::*;

    fn initialize_v6(root: &Path) -> String {
        crate::library::initialize(root).unwrap();
        let artwork_id = storage::new_id();
        let now = storage::now_ms().unwrap();
        let connection = storage::open_repository(root).unwrap();
        connection
            .execute(
                "INSERT INTO library_nodes (id, kind, title, position, created_ms, updated_ms)
                 VALUES (?1, 'artwork', 'Source Artwork', 0, ?2, ?2)",
                params![artwork_id, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO artworks (id, created_ms, updated_ms) VALUES (?1, ?2, ?2)",
                params![artwork_id, now],
            )
            .unwrap();
        artwork_id
    }

    fn version_of(connection: &Connection) -> i64 {
        connection
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM repository_meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn a_v6_source_is_used_directly_without_a_working_copy() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let artwork_id = initialize_v6(&root);
        let working_copy = directory.path().join("working.sqlite3");

        let connection = prepare_v6_source(&storage::database_path(&root), &working_copy).unwrap();
        assert_eq!(version_of(&connection), 6);
        assert!(!working_copy.exists());

        let stored: String = connection
            .query_row("SELECT id FROM artworks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(stored, artwork_id);
    }

    #[test]
    fn an_older_source_is_backed_up_and_migrated_on_the_copy() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        initialize_v6(&root);
        // 把根库降到 v1，源库本身保持 v1。
        {
            let connection = storage::open_repository(&root).unwrap();
            super::super::migrate::migration_tests::downgrade_to_v1(&connection);
        }
        let working_copy = directory.path().join("staging").join("working.sqlite3");

        let copy = prepare_v6_source(&storage::database_path(&root), &working_copy).unwrap();
        assert_eq!(version_of(&copy), 6);
        assert!(working_copy.is_file());

        // 原库仍是 v1：迁移只发生在工作副本上。
        let source = storage::open_repository(&root).unwrap();
        assert_eq!(version_of(&source), 1);
    }

    /// v1–v5 的工作副本必须包含 WAL 里已提交但未 checkpoint 的行。
    #[test]
    fn working_copy_includes_committed_wal_frames() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        initialize_v6(&root);
        {
            let connection = storage::open_repository(&root).unwrap();
            super::super::migrate::migration_tests::downgrade_to_v5(&connection);
        }
        let wal_group_id = storage::new_id();
        let now = storage::now_ms().unwrap();
        let writer = storage::open_repository(&root).unwrap();
        writer
            .execute_batch("PRAGMA wal_autocheckpoint = 0;")
            .unwrap();
        writer
            .execute(
                "INSERT INTO library_nodes (id, kind, title, position, created_ms, updated_ms)
                 VALUES (?1, 'group', 'WAL only', 0, ?2, ?2)",
                params![wal_group_id, now],
            )
            .unwrap();
        let wal = {
            let mut value = storage::database_path(&root).as_os_str().to_os_string();
            value.push("-wal");
            PathBuf::from(value)
        };
        assert!(wal.is_file(), "WAL 夹具必须先留下未合并的 -wal");

        let working_copy = directory.path().join("staging").join("working.sqlite3");
        let copy = prepare_v6_source(&storage::database_path(&root), &working_copy).unwrap();
        assert_eq!(version_of(&copy), 6);
        let recovered: i64 = copy
            .query_row(
                "SELECT COUNT(*) FROM library_nodes WHERE id = ?1",
                [&wal_group_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(recovered, 1, "工作副本必须包含 WAL 中已提交的行");

        // 原库仍是 v5，迁移只发生在工作副本上。
        let source = storage::open_repository(&root).unwrap();
        assert_eq!(version_of(&source), 5);
    }
}
