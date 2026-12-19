//! 升级暂存的目录布局、状态文件与启动清理。
//!
//! 暂存目录固定在 `<仓库>/.upgrade/<batch-id>/`：
//!
//! ```text
//! .upgrade/<uuid>/
//!   lilith-artworks.sqlite3   新根库（提交前不生效）
//!   artworks/<id>.sqlite3     新作品库（提交前不生效）
//!   working.sqlite3           v1–v5 在线备份工作副本（提交前可删）
//!   old-root.sqlite3          提交后的旧根库；自检通过、正常退出时删除
//!   state.json                阶段、源指纹、失败列表、提交授权、已移动作品库
//!   done.json                 提交完成标记；自检通过后与目录一起删除
//! ```
//!
//! **是否已激活只认新根库 `repository_meta.upgrade_batch_id`**；状态文件只记录
//! 进度、清理范围与提交授权，不单独授权一次可能已过期的提交。

use std::{
    fs,
    path::{Path, PathBuf},
};

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::error::{keys, AppError};
use crate::i18n::UiText;
use crate::storage;

use super::fingerprint::{DatabaseFingerprint, PayloadFingerprint};

pub(crate) const UPGRADE_DIR_NAME: &str = ".upgrade";
pub(crate) const STATE_FILE_NAME: &str = "state.json";
pub(crate) const DONE_FILE_NAME: &str = "done.json";
pub(crate) const OLD_ROOT_FILE_NAME: &str = "old-root.sqlite3";
pub(crate) const WORKING_COPY_FILE_NAME: &str = "working.sqlite3";

const STATE_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum UpgradePhase {
    /// 正在构建暂存；中断后可直接清理。
    Building,
    /// 已构建完成，但有作品失败，等待用户选择回退或继续。
    AwaitingDecision,
    /// 已构建完成且获得提交授权（全部成功的自动授权，或用户选择继续）。
    ReadyToCommit,
    /// 已开始提交（可能已移动部分作品库）。
    CommitStarted,
    /// 根库已替换；等待首次打开自检。
    Committed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum CommitAuthorization {
    /// 全部作品成功，自动授权提交。
    Auto,
    /// 用户明确选择「继续并删除旧版」。
    User,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpgradeFailure {
    pub(crate) artwork_id: String,
    pub(crate) reason: UiText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpgradeState {
    pub(crate) state_version: u32,
    pub(crate) batch_id: String,
    pub(crate) phase: UpgradePhase,
    pub(crate) source_version: i64,
    pub(crate) source_root: DatabaseFingerprint,
    pub(crate) payload: PayloadFingerprint,
    pub(crate) migrated: Vec<String>,
    pub(crate) failed: Vec<UpgradeFailure>,
    #[serde(default)]
    pub(crate) authorization: Option<CommitAuthorization>,
    /// 已从暂存移动到 `artworks/<id>/artwork.sqlite3` 的作品。提交中断或回退时
    /// 只清理这些文件，避免误删不属于本次升级的内容。
    #[serde(default)]
    pub(crate) moved: Vec<String>,
    pub(crate) created_ms: i64,
    pub(crate) updated_ms: i64,
}

impl UpgradeState {
    pub(crate) fn new(
        batch_id: String,
        source_version: i64,
        source_root: DatabaseFingerprint,
        payload: PayloadFingerprint,
        now_ms: i64,
    ) -> Self {
        Self {
            state_version: STATE_FORMAT_VERSION,
            batch_id,
            phase: UpgradePhase::Building,
            source_version,
            source_root,
            payload,
            migrated: Vec::new(),
            failed: Vec::new(),
            authorization: None,
            moved: Vec::new(),
            created_ms: now_ms,
            updated_ms: now_ms,
        }
    }

    pub(crate) fn touch(&mut self, now_ms: i64) {
        self.updated_ms = now_ms;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoneMarker {
    pub(crate) batch_id: String,
    pub(crate) committed_ms: i64,
}

/// 一个暂存目录及其已读取的状态文件。
#[derive(Debug, Clone)]
pub(crate) struct Staging {
    pub(crate) directory: PathBuf,
    pub(crate) batch_id: String,
    pub(crate) state: Option<UpgradeState>,
    pub(crate) done: Option<DoneMarker>,
}

impl Staging {
    pub(crate) fn database_path(&self) -> PathBuf {
        storage::database_path(&self.directory)
    }

    pub(crate) fn artwork_database_path(&self, artwork_id: &str) -> PathBuf {
        self.directory
            .join("artworks")
            .join(format!("{artwork_id}.sqlite3"))
    }

    pub(crate) fn old_root_path(&self) -> PathBuf {
        self.directory.join(OLD_ROOT_FILE_NAME)
    }
}

pub(crate) fn upgrade_dir(root: &Path) -> PathBuf {
    root.join(UPGRADE_DIR_NAME)
}

pub(crate) fn staging_dir(root: &Path, batch_id: &str) -> PathBuf {
    upgrade_dir(root).join(batch_id)
}

pub(crate) fn create_staging(root: &Path, batch_id: &str) -> Result<PathBuf, AppError> {
    let directory = staging_dir(root, batch_id);
    fs::create_dir_all(directory.join("artworks")).map_err(|error| {
        AppError::io(keys::errors::library::schema::split::split_v6_repository_with_progress::CREATE_UPGRADE_COPY_FOLDER_FAILED)
            .with_param("error", error)
    })?;
    Ok(directory)
}

/// 读取唯一的升级暂存目录。没有暂存返回 `None`；出现多个目录时拒绝猜测。
pub(crate) fn find_staging(root: &Path) -> Result<Option<Staging>, AppError> {
    let directories = staging_directories(root)?;
    match directories.as_slice() {
        [] => Ok(None),
        [directory] => load_staging(directory),
        _ => Err(AppError::internal(
            keys::errors::library::upgrade::state::FIND_STAGING,
        )),
    }
}

pub(crate) fn staging_directories(root: &Path) -> Result<Vec<PathBuf>, AppError> {
    let directory = upgrade_dir(root);
    if !directory.is_dir() {
        return Ok(Vec::new());
    }
    let mut paths = Vec::new();
    let entries = fs::read_dir(&directory).map_err(|error| {
        AppError::io(keys::errors::library::upgrade::state::STAGING_DIRECTORIES)
            .with_param("error", error)
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            AppError::io(keys::errors::library::upgrade::state::staging_directories::READ_UPGRADE_COPY_FOLDER_FAILED)
                .with_param("error", error)
        })?;
        if entry
            .file_type()
            .map_err(|error| {
                AppError::io(keys::errors::library::upgrade::state::staging_directories::READ_UPGRADE_COPY_ENTRY_TYPE_FAILED)
                    .with_param("error", error)
            })?
            .is_dir()
        {
            paths.push(entry.path());
        }
    }
    paths.sort();
    Ok(paths)
}

fn load_staging(directory: &Path) -> Result<Option<Staging>, AppError> {
    let batch_id = directory
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if batch_id.is_empty() {
        return Ok(None);
    }
    let state = read_state(directory)?;
    let done = read_done(directory)?;
    Ok(Some(Staging {
        directory: directory.to_path_buf(),
        batch_id,
        state,
        done,
    }))
}

pub(crate) fn read_state(directory: &Path) -> Result<Option<UpgradeState>, AppError> {
    let path = directory.join(STATE_FILE_NAME);
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path).map_err(|error| {
        AppError::io(keys::errors::library::upgrade::state::READ_STATE)
            .with_param("path", path.display())
            .with_param("error", error)
    })?;
    serde_json::from_str(&text).map(Some).map_err(|error| {
        AppError::internal(
            keys::errors::library::upgrade::state::read_state::PARSE_UPGRADE_STATE_FILE_FAILED,
        )
        .with_param("path", path.display())
        .with_param("error", error)
    })
}

pub(crate) fn save_state(directory: &Path, state: &UpgradeState) -> Result<(), AppError> {
    write_json_atomic(&directory.join(STATE_FILE_NAME), state)
}

pub(crate) fn read_done(directory: &Path) -> Result<Option<DoneMarker>, AppError> {
    let path = directory.join(DONE_FILE_NAME);
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path).map_err(|error| {
        AppError::io(keys::errors::library::upgrade::state::READ_DONE)
            .with_param("path", path.display())
            .with_param("error", error)
    })?;
    serde_json::from_str(&text).map(Some).map_err(|error| {
        AppError::internal(keys::errors::library::upgrade::state::read_done::PARSE_UPGRADE_COMPLETION_MARKER_FAILED)
            .with_param("path", path.display())
            .with_param("error", error)
    })
}

pub(crate) fn save_done(directory: &Path, done: &DoneMarker) -> Result<(), AppError> {
    write_json_atomic(&directory.join(DONE_FILE_NAME), done)
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), AppError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        AppError::internal(keys::errors::library::upgrade::state::WRITE_JSON_ATOMIC)
            .with_param("error", error)
    })?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, bytes).map_err(|error| {
        AppError::io(keys::errors::library::upgrade::state::write_json_atomic::WRITE_UPGRADE_STATE_FILE_FAILED)
            .with_param("path", temporary.display())
            .with_param("error", error)
    })?;
    if let Err(error) = fs::remove_file(path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            return Err(AppError::internal(
                keys::errors::library::upgrade::state::write_json_atomic::REPLACE_UPGRADE_STATE_FILE_FAILED,
            )
            .with_param("path", path.display())
            .with_param("error", error));
        }
    }
    fs::rename(&temporary, path).map_err(|error| {
        AppError::internal(keys::errors::library::upgrade::state::write_json_atomic::SAVE_UPGRADE_STATE_FILE_FAILED)
            .with_param("path", path.display())
            .with_param("error", error)
    })
}

pub(crate) fn remove_staging(directory: &Path) -> Result<(), AppError> {
    match fs::remove_dir_all(directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(
                AppError::internal(keys::errors::library::upgrade::state::REMOVE_STAGING)
                    .with_param("path", directory.display())
                    .with_param("error", error),
            )
        }
    }
    // 删掉最后一个暂存后，空的 `.upgrade/` 也没有保留价值；只在这个固定父目录上
    // 尝试，且只在它确实为空时成功。
    if let Some(parent) = directory.parent() {
        if parent.file_name().and_then(|name| name.to_str()) == Some(UPGRADE_DIR_NAME) {
            let _ = fs::remove_dir(parent);
        }
    }
    Ok(())
}

/// 启动时清理「不可能还有用」的暂存：没有状态文件、没有完成标记，或停在构建阶段。
///
/// 等待决策、等待提交与已提交的暂存必须保留：前者需要用户选择，后者是旧根库的
/// 保留窗口。返回删除的目录数；失败只返回错误，由调用方记录日志。
pub(crate) fn cleanup_stale_residue(root: &Path) -> Result<usize, AppError> {
    let mut removed = 0;
    for directory in staging_directories(root)? {
        let state = match read_state(&directory) {
            Ok(state) => state,
            Err(error) => {
                log::warn!("保留无法解析的升级暂存 {}：{error}", directory.display());
                continue;
            }
        };
        let done = read_done(&directory).unwrap_or(None);
        let removable = done.is_none()
            && match &state {
                None => true,
                Some(state) => state.phase == UpgradePhase::Building,
            };
        if removable {
            match remove_staging(&directory) {
                Ok(()) => removed += 1,
                Err(error) => log::warn!("{error}"),
            }
        }
    }
    Ok(removed)
}

/// 自检通过后删除已完成提交的暂存（旧根库 + 完成标记）。只删除 batch id 与根库
/// `upgrade_batch_id` 一致的目录；其它暂存需要人工判断。
pub(crate) fn cleanup_committed(root: &Path) -> Result<usize, AppError> {
    if storage::repository_schema_version(root)? != storage::SPLIT_SCHEMA_VERSION {
        return Ok(0);
    }
    let active = read_root_batch_id(root)?;
    let Some(active) = active else {
        return Ok(0);
    };
    let mut removed = 0;
    for directory in staging_directories(root)? {
        let done = read_done(&directory).unwrap_or(None);
        let batch_id = directory
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if done.is_some() && batch_id == active {
            if let Err(error) = super::fault::hit(super::fault::DURING_CLEANUP) {
                log::warn!("{error}");
                continue;
            }
            match remove_staging(&directory) {
                Ok(()) => removed += 1,
                Err(error) => log::warn!("{error}"),
            }
        }
    }
    Ok(removed)
}

pub(crate) fn read_root_batch_id(root: &Path) -> Result<Option<String>, AppError> {
    let connection = storage::open_repository(root)?;
    connection
        .query_row(
            "SELECT value FROM repository_meta WHERE key = 'upgrade_batch_id'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(storage::database_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_state(batch_id: &str, phase: UpgradePhase) -> UpgradeState {
        let mut state = UpgradeState::new(
            batch_id.to_owned(),
            6,
            DatabaseFingerprint::default(),
            PayloadFingerprint::default(),
            1,
        );
        state.phase = phase;
        state
    }

    #[test]
    fn legacy_string_failure_reason_deserializes_as_legacy_text() {
        let mut state = minimal_state("legacy", UpgradePhase::AwaitingDecision);
        state.failed.push(UpgradeFailure {
            artwork_id: "art-1".into(),
            reason: UiText::keyed(keys::errors::common::UNKNOWN),
        });
        // 新格式以 keyed 对象往返。
        let round_trip: UpgradeState =
            serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(round_trip.failed, state.failed);
        assert!(round_trip.failed[0].reason.is_keyed());
        // 旧 state.json 的明文 reason 仍可读成 Legacy。
        let mut legacy = serde_json::to_value(&state).unwrap();
        legacy["failed"] = serde_json::json!([
            { "artworkId": "art-1", "reason": "旧格式失败原因" }
        ]);
        let decoded: UpgradeState = serde_json::from_value(legacy).unwrap();
        assert_eq!(decoded.failed.len(), 1);
        assert_eq!(decoded.failed[0].reason, UiText::legacy("旧格式失败原因"));
    }

    #[test]
    fn stale_residue_is_removed_but_pending_and_committed_are_kept() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let empty = staging_dir(root, "empty");
        fs::create_dir_all(&empty).unwrap();
        let building = staging_dir(root, "building");
        fs::create_dir_all(&building).unwrap();
        save_state(
            &building,
            &minimal_state("building", UpgradePhase::Building),
        )
        .unwrap();
        let pending = staging_dir(root, "pending");
        fs::create_dir_all(&pending).unwrap();
        save_state(
            &pending,
            &minimal_state("pending", UpgradePhase::AwaitingDecision),
        )
        .unwrap();
        let committed = staging_dir(root, "committed");
        fs::create_dir_all(&committed).unwrap();
        save_state(
            &committed,
            &minimal_state("committed", UpgradePhase::Committed),
        )
        .unwrap();
        save_done(
            &committed,
            &DoneMarker {
                batch_id: "committed".into(),
                committed_ms: 1,
            },
        )
        .unwrap();

        assert_eq!(cleanup_stale_residue(root).unwrap(), 2);
        assert!(!empty.exists());
        assert!(!building.exists());
        assert!(pending.exists());
        assert!(committed.exists());
    }
}
