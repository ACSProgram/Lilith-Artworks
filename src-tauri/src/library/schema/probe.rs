//! 仓库只读探测通道。
//!
//! 升级与开始界面在取得任何写锁、进入暂存区之前，先用这里确定「源版本与作品清单」。
//! 探测按计划决策 10 使用普通只读方式（不带 `immutable=1`）：允许 SQLite 生出
//! `-wal` / `-shm` 或做一次恢复整理，但**不执行迁移、不写结构、不改内容**。
//! 判据是仓库内容不变，而不是文件字节不变；用 `immutable=1` 可能无视 WAL 里的最新
//! 写入，从而按错的版本号排升级计划。

#![allow(dead_code)] // 批 4 的升级执行器接线前，只有测试调用探测入口。

use std::path::Path;

use rusqlite::OptionalExtension;

use crate::error::{keys, AppError};
use crate::storage;

use super::{repository_version, REPOSITORY_FORMAT};

/// 一次只读探测的结果：源仓库版本与作品 ID 清单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepositoryProbe {
    /// 根库 `repository_meta.schema_version`。
    pub(crate) version: i64,
    /// 根库 `artworks` 表中的作品 ID，按 ID 排序。
    pub(crate) artwork_ids: Vec<String>,
}

/// 只读探测仓库：识别格式、读取版本并列出作品，不做任何迁移。
///
/// 以 `READ_WRITE` 且不带 `CREATE` 打开：缺少数据库时直接失败，不生成占位文件；
/// 允许 SQLite 读取 WAL 中已提交但未 checkpoint 的内容，并在需要时做恢复整理。
pub(crate) fn probe(root: &Path) -> Result<RepositoryProbe, AppError> {
    let database = storage::database_path(root);
    if !database.is_file() {
        return Err(AppError::internal(
            keys::errors::library::repository::discovery::REQUIRE_DATABASE_FILE,
        )
        .with_param("path", crate::platform::path::display_path(&database)));
    }
    let connection = storage::open_database(&database)?;

    let format: Option<String> = connection
        .query_row(
            "SELECT value FROM repository_meta WHERE key = 'format'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage::database_error)?;
    if format.as_deref() != Some(REPOSITORY_FORMAT) {
        return Err(AppError::repository_invalid(
            keys::errors::library::schema::repository_version::NOT_A_REPOSITORY_DATABASE,
        ));
    }

    let version = repository_version(&connection)?;
    let mut statement = connection
        .prepare("SELECT id FROM artworks ORDER BY id")
        .map_err(storage::database_error)?;
    let artwork_ids = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(RepositoryProbe {
        version,
        artwork_ids,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn initialize_with_artwork(root: &Path) -> String {
        crate::library::initialize(root).unwrap();
        let artwork_id = storage::new_id();
        let now = storage::now_ms().unwrap();
        let connection = storage::open_repository(root).unwrap();
        connection
            .execute(
                "INSERT INTO library_nodes (id, kind, title, position, created_ms, updated_ms)
                 VALUES (?1, 'artwork', 'Probe Artwork', 0, ?2, ?2)",
                rusqlite::params![artwork_id, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO artworks (id, created_ms, updated_ms) VALUES (?1, ?2, ?2)",
                rusqlite::params![artwork_id, now],
            )
            .unwrap();
        artwork_id
    }

    #[test]
    fn probes_version_and_artwork_list_without_migrating() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let artwork_id = initialize_with_artwork(&root);

        let probe = probe(&root).unwrap();
        assert_eq!(probe.version, 6);
        assert_eq!(probe.artwork_ids, vec![artwork_id]);

        // 探测不迁移：版本仍是 v6。
        let connection = storage::open_repository(&root).unwrap();
        let version: i64 = connection
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM repository_meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, 6);
    }

    #[test]
    fn probe_requires_an_existing_repository_database() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        fs::create_dir(&root).unwrap();
        let error = probe(&root).unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::discovery::REQUIRE_DATABASE_FILE
            ),
            "{error}"
        );
        assert!(!storage::database_path(&root).exists());

        fs::write(storage::database_path(&root), b"not a database").unwrap();
        let error = probe(&root).unwrap_err();
        assert!(!error.to_string().is_empty());
    }
}
