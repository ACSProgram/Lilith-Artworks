//! 升级前后的指纹：源根库与作品载荷。
//!
//! - **源根库指纹**用来发现「暂存完成后有人用旧版软件写过仓库」：主文件与 `-wal`
//!   的大小、修改时间必须与构建暂存时一致，否则暂存就是过期快照。
//! - **载荷指纹**只统计 `artworks/` 下的非数据库文件（排除 `*.sqlite3*`）：升级
//!   声明不改载荷，构建前记一次、提交前复检一次，不一致就中止提交。
//!
//! 两者都只读元数据，不读取文件内容、不复制载荷。

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use crate::error::{keys, AppError};
use serde::{Deserialize, Serialize};

/// 根库文件的指纹：主文件与 `-wal` 的存在性、大小与修改时间。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DatabaseFingerprint {
    pub(crate) database_bytes: u64,
    pub(crate) database_modified_ms: Option<i64>,
    pub(crate) wal_bytes: Option<u64>,
    pub(crate) wal_modified_ms: Option<i64>,
}

impl DatabaseFingerprint {
    /// 读取数据库主文件与 `-wal` 的元数据。主文件不存在时返回错误；`-wal` 不存在
    /// 是合法状态。`-shm` 不参与：它只是共享内存索引，读取会产生噪声。
    pub(crate) fn capture(database: &Path) -> Result<Self, AppError> {
        let metadata = fs::metadata(database).map_err(|error| {
            AppError::io(keys::errors::library::upgrade::fingerprint::CAPTURE)
                .with_param("error", error)
        })?;
        let wal = sidecar(database, "-wal");
        let (wal_bytes, wal_modified_ms) = match fs::metadata(&wal) {
            Ok(metadata) => (Some(metadata.len()), modified_ms(&metadata)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (None, None),
            Err(error) => return Err(AppError::io(
                keys::errors::library::upgrade::fingerprint::capture::READ_SIDECAR_METADATA_FAILED,
            )
            .with_param("error", error)),
        };
        Ok(Self {
            database_bytes: metadata.len(),
            database_modified_ms: modified_ms(&metadata),
            wal_bytes,
            wal_modified_ms,
        })
    }
}

/// 一个作品目录下的非数据库文件：数量、总字节与最新修改时间。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArtworkPayloadFingerprint {
    pub(crate) file_count: u64,
    pub(crate) total_bytes: u64,
    pub(crate) latest_modified_ms: Option<i64>,
}

/// 整个 `artworks/` 的载荷指纹，按作品 ID 分组；键为空字符串表示直接放在
/// `artworks/` 下、不属于任何作品目录的文件（正常仓库没有，但需要能发现）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct PayloadFingerprint {
    pub(crate) artworks: BTreeMap<String, ArtworkPayloadFingerprint>,
}

impl PayloadFingerprint {
    pub(crate) fn capture(root: &Path) -> Result<Self, AppError> {
        let directory = root.join("artworks");
        if !directory.is_dir() {
            return Ok(Self::default());
        }
        let mut artworks = BTreeMap::new();
        let entries = fs::read_dir(&directory).map_err(|error| {
            AppError::io(keys::errors::library::upgrade::fingerprint::capture::READ_ARTWORK_FOLDER_MANIFEST_FAILED)
                .with_param("error", error)
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                AppError::io(keys::errors::cleanup::collect_scan_files::READ_ARTWORK_ENTRY_FAILED)
                    .with_param("error", error)
            })?;
            let file_type = entry.file_type().map_err(|error| {
                AppError::io(
                    keys::errors::cleanup::collect_scan_files::READ_ARTWORK_ENTRY_TYPE_FAILED,
                )
                .with_param("error", error)
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if file_type.is_dir() {
                let mut fingerprint = ArtworkPayloadFingerprint::default();
                scan_payload_directory(&entry.path(), &mut fingerprint)?;
                artworks.insert(name, fingerprint);
            } else if file_type.is_file() && !is_database_file(&name) {
                add_file(
                    entry.metadata().map_err(|error| {
                        AppError::io(keys::errors::library::upgrade::fingerprint::capture::READ_ARTWORK_ENTRY_METADATA_FAILED)
                            .with_param("error", error)
                    })?,
                    artworks.entry(String::new()).or_default(),
                );
            }
        }
        Ok(Self { artworks })
    }

    /// 与另一份指纹比较，返回发生变化的作品 ID（新增、减少或元数据不一致）。
    pub(crate) fn changed_artworks(&self, other: &Self) -> Vec<String> {
        let mut changed = Vec::new();
        for (artwork_id, fingerprint) in &self.artworks {
            match other.artworks.get(artwork_id) {
                Some(current) if current == fingerprint => {}
                _ => changed.push(artwork_id.clone()),
            }
        }
        for artwork_id in other.artworks.keys() {
            if !self.artworks.contains_key(artwork_id) {
                changed.push(artwork_id.clone());
            }
        }
        changed.sort();
        changed.dedup();
        changed
    }
}

fn scan_payload_directory(
    directory: &Path,
    fingerprint: &mut ArtworkPayloadFingerprint,
) -> Result<(), AppError> {
    let entries = fs::read_dir(directory).map_err(|error| {
        AppError::io(keys::errors::library::upgrade::fingerprint::SCAN_PAYLOAD_DIRECTORY)
            .with_param("error", error)
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            AppError::io(keys::errors::library::upgrade::fingerprint::scan_payload_directory::READ_ARTWORK_DATA_ENTRY_FAILED)
                .with_param("error", error)
        })?;
        let file_type = entry.file_type().map_err(|error| {
            AppError::io(keys::errors::library::upgrade::fingerprint::scan_payload_directory::READ_ARTWORK_DATA_ENTRY_TYPE_FAILED)
                .with_param("error", error)
        })?;
        if file_type.is_dir() {
            scan_payload_directory(&entry.path(), fingerprint)?;
        } else if file_type.is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_database_file(&name) {
                add_file(
                    entry
                        .metadata()
                        .map_err(|error| AppError::io(keys::errors::library::upgrade::fingerprint::scan_payload_directory::READ_ARTWORK_DATA_METADATA_FAILED).with_param("error", error))?,
                    fingerprint,
                );
            }
        }
    }
    Ok(())
}

fn add_file(metadata: fs::Metadata, fingerprint: &mut ArtworkPayloadFingerprint) {
    fingerprint.file_count = fingerprint.file_count.saturating_add(1);
    fingerprint.total_bytes = fingerprint.total_bytes.saturating_add(metadata.len());
    if let Some(modified) = modified_ms(&metadata) {
        fingerprint.latest_modified_ms = Some(
            fingerprint
                .latest_modified_ms
                .map_or(modified, |current| current.max(modified)),
        );
    }
}

fn is_database_file(name: &str) -> bool {
    name.to_ascii_lowercase().contains(".sqlite3")
}

fn sidecar(database: &Path, suffix: &str) -> PathBuf {
    let mut value = database.as_os_str().to_os_string();
    value.push(suffix);
    PathBuf::from(value)
}

fn modified_ms(metadata: &fs::Metadata) -> Option<i64> {
    let modified = metadata.modified().ok()?;
    let elapsed = modified.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(elapsed.as_millis()).ok()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn payload_fingerprint_tracks_non_database_files_per_artwork() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let artwork = root.join("artworks").join("a1");
        fs::create_dir_all(artwork.join("snapshots")).unwrap();
        fs::write(artwork.join("snapshots").join("one.lbc"), b"abc").unwrap();
        fs::write(artwork.join("artwork.sqlite3"), b"db").unwrap();
        fs::write(artwork.join("artwork.sqlite3-wal"), b"db").unwrap();

        let fingerprint = PayloadFingerprint::capture(root).unwrap();
        let entry = fingerprint.artworks.get("a1").unwrap();
        assert_eq!(entry.file_count, 1);
        assert_eq!(entry.total_bytes, 3);

        let mut changed = fingerprint.clone();
        changed.artworks.get_mut("a1").unwrap().total_bytes = 4;
        assert_eq!(fingerprint.changed_artworks(&changed), vec!["a1"]);
    }

    #[test]
    fn database_fingerprint_includes_the_wal_but_not_the_shm() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("lilith-artworks.sqlite3");
        fs::write(&database, b"main").unwrap();
        fs::write(sidecar(&database, "-wal"), b"wal").unwrap();
        fs::write(sidecar(&database, "-shm"), b"shm").unwrap();

        let fingerprint = DatabaseFingerprint::capture(&database).unwrap();
        assert_eq!(fingerprint.database_bytes, 4);
        assert_eq!(fingerprint.wal_bytes, Some(3));
        assert!(fingerprint.database_modified_ms.is_some());
        assert!(fingerprint.wal_modified_ms.is_some());
    }
}
