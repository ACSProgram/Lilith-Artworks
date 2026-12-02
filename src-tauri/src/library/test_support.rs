//! 批 6 跨作品多库测试夹具。
//!
//! 只供 `#[cfg(test)]` 使用：直接建一个 v7 根库与若干作品库，不经过 v6 迁移链。
//! 需要验证拆库迁移本身时仍使用 `schema::split` 的夹具。

use std::{fs, path::PathBuf};

use rusqlite::{params, Connection};

use crate::storage;

use super::schema::{create_v7_artwork, create_v7_root};

pub(crate) struct SplitFixture {
    pub(crate) _directory: tempfile::TempDir,
    pub(crate) root: PathBuf,
    pub(crate) artwork_id: String,
    pub(crate) branch_id: String,
}

impl SplitFixture {
    pub(crate) fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        fs::create_dir_all(root.join("artworks")).unwrap();
        let connection = storage::create_database(&storage::database_path(&root)).unwrap();
        create_v7_root(&connection).unwrap();
        drop(connection);

        let artwork_id = add_artwork(&root, "Artwork", 0, false);
        let branch_id = insert_branch(&root, &artwork_id, "Main");
        let fixture = Self {
            _directory: directory,
            root,
            artwork_id,
            branch_id,
        };
        fixture
    }

    pub(crate) fn root_connection(&self) -> Connection {
        storage::open_repository(&self.root).unwrap()
    }

    pub(crate) fn artwork_connection(&self, artwork_id: &str) -> Connection {
        storage::ArtworkHandle::new(&self.root, artwork_id)
            .unwrap()
            .open()
            .unwrap()
    }

    pub(crate) fn add_artwork(&self, title: &str, position: i64, trashed: bool) -> String {
        add_artwork(&self.root, title, position, trashed)
    }

    pub(crate) fn insert_branch(&self, artwork_id: &str, title: &str) -> String {
        insert_branch(&self.root, artwork_id, title)
    }
}

/// 在 v7 根库登记一个作品并建出空白作品库，返回作品 ID。
pub(crate) fn add_artwork(
    root: &std::path::Path,
    title: &str,
    position: i64,
    trashed: bool,
) -> String {
    let artwork_id = storage::new_id();
    let now = storage::now_ms().unwrap();
    let connection = storage::open_repository(root).unwrap();
    connection
        .execute(
            "INSERT INTO library_nodes
               (id, parent_id, kind, title, position, created_ms, updated_ms,
                trashed_ms, trash_root_id)
             VALUES (?1, NULL, 'artwork', ?2, ?3, ?4, ?4, ?5, ?6)",
            params![
                artwork_id,
                title,
                position,
                now,
                if trashed { Some(now) } else { None },
                if trashed {
                    Some(artwork_id.as_str())
                } else {
                    None
                }
            ],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO artworks (id, created_ms, updated_ms) VALUES (?1, ?2, ?2)",
            params![artwork_id, now],
        )
        .unwrap();
    drop(connection);

    let directory = storage::artwork_directory(root, &artwork_id).unwrap();
    fs::create_dir_all(&directory).unwrap();
    let connection =
        storage::create_database(&storage::artwork_database_path(root, &artwork_id).unwrap())
            .unwrap();
    create_v7_artwork(&connection, &artwork_id).unwrap();
    artwork_id
}

/// 在作品库插入一条分支，返回分支 ID。
pub(crate) fn insert_branch(root: &std::path::Path, artwork_id: &str, title: &str) -> String {
    let branch_id = storage::new_id();
    let now = storage::now_ms().unwrap();
    // 工作文件路径必须逐分支唯一（`UNIQUE (artwork_id, source_path_key)`），但夹具
    // 不需要真实文件：用分支 ID 拼一个仓库外路径即可。
    let source_path = format!("C:/outside/{branch_id}.psd");
    let source_path_key = source_path.to_ascii_lowercase();
    let connection = storage::ArtworkHandle::new(root, artwork_id)
        .unwrap()
        .open()
        .unwrap();
    connection
        .execute(
            "INSERT INTO branches
               (id, artwork_id, title, source_path, source_path_key, created_ms, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![
                branch_id,
                artwork_id,
                title,
                source_path,
                source_path_key,
                now
            ],
        )
        .unwrap();
    branch_id
}
