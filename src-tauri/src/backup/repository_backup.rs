use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::error::{keys, AppError, ErrorCode};
use crate::i18n::{UiKey, UiText};
use crate::{
    cancel::CancelToken,
    contracts::{BackupVerificationMode, RepositoryIntegrityProvider},
    digest,
    platform::path::display_path,
    repository_lock, storage,
};

const BACKUP_FORMAT: &str = "lilith-artworks-repository-backup";
const BACKUP_FORMAT_VERSION: u32 = 3;
/// v2 清单没有外置作品记录，仍按 v2 口径复核（灾备副本不需要重新生成）。
const LEGACY_BACKUP_FORMAT_VERSION: u32 = 2;
const MANIFEST_NAME: &str = "manifest.json";
const REPOSITORY_DIRECTORY: &str = "repository";
/// 外置作品受管条目在备份包内的存放目录。
///
/// 放在 `repository/` 之外：恢复后副本的仓库目录不应带一个“位于仓库内”的外置
/// 作品根（`validate_storage_roots` 会拒绝）。换机器恢复后，用「重新定位」把外置
/// 作品批量指到 `<备份包>/external-artworks` 即可（该目录下每个作品一个子目录）。
const EXTERNAL_DIRECTORY: &str = "external-artworks";

/// 整仓备份的外置作品选择。
#[derive(Debug, Clone, Default)]
pub(crate) struct RepositoryBackupOptions {
    /// 用户勾选要一并备份的外置作品。`None` 表示“全部可达作品”（界面默认全选，
    /// 离线的行不可勾选）。
    pub(crate) external_artwork_ids: Option<Vec<String>>,
}

impl RepositoryBackupOptions {
    pub(crate) fn with_external_artworks(ids: Option<Vec<String>>) -> Self {
        Self {
            external_artwork_ids: ids,
        }
    }
}

fn scale_progress(current: u64, total: u64, start: u64, end: u64) -> u64 {
    if total == 0 {
        return start;
    }
    start + ((current.min(total) as u128 * (end - start) as u128) / total as u128) as u64
}
/// 复制缓冲由并发档位的 `TaskBudget::backup_copy_buffer` 设置；默认 256 KiB（中档）。
static COPY_BUFFER_SIZE: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(256 * 1024);

/// 更新复制缓冲。下限 64 KiB：档位预算都远高于它，这里只挡住手工传入的
/// 0 或极小值，避免退化成逐字节拷贝。
pub(crate) fn set_copy_buffer_size(bytes: usize) {
    COPY_BUFFER_SIZE.store(bytes.max(64 * 1024), std::sync::atomic::Ordering::Relaxed);
}

fn copy_buffer_size() -> usize {
    COPY_BUFFER_SIZE.load(std::sync::atomic::Ordering::Relaxed)
}
/// 未发布暂存目录的命名：`<STAGING_PREFIX><32 位十六进制 backup_id><STAGING_SUFFIX>`。
/// 前缀 + 后缀 + 定长十六进制 id 足够特异，顶层扫描的误删风险仅限于同名碰撞。
const STAGING_PREFIX: &str = ".lilith-artworks-";
const STAGING_SUFFIX: &str = ".tmp";
const STAGING_ID_HEX_LEN: usize = 32;
/// 暂存目录清扫的宽限期：修改时间晚于 `now - 30 分钟` 的暂存目录视为可能仍属于
/// 进行中的灾备复制（本进程或另一个进程），清扫跳过它们。取值与未引用文件扫描的
/// 宽限期一致。
const STAGING_GRACE_MS: i64 = 30 * 60 * 1000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RepositoryBackupReport {
    pub(crate) backup_path: String,
    pub(crate) repository_path: String,
    pub(crate) file_count: u64,
    pub(crate) total_bytes: u64,
    pub(crate) history_nodes: u64,
    pub(crate) final_artifacts: u64,
    pub(crate) certification_records: u64,
    /// 本备份包含的外置作品数。
    pub(crate) external_included_artworks: u64,
    /// 未包含的外置作品数（未勾选或离线不可达），清单里逐个指认。
    pub(crate) external_excluded_artworks: u64,
    /// 外置作品受管条目的字节数；已计入 `total_bytes`。
    pub(crate) external_bytes: u64,
    pub(crate) reclaimed_staging_directories: u64,
    pub(crate) failed_staging_directories: u64,
}

/// 持久化的整仓备份结果；备份页重启后只读取最新一行。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RepositoryBackupRun {
    pub(crate) backup_path: String,
    pub(crate) repository_path: String,
    pub(crate) file_count: u64,
    pub(crate) total_bytes: u64,
    pub(crate) history_nodes: u64,
    pub(crate) final_artifacts: u64,
    pub(crate) certification_records: u64,
    pub(crate) created_ms: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepositoryBackupManifest {
    format: String,
    format_version: u32,
    created_ms: i64,
    repository_directory: String,
    file_count: u64,
    total_bytes: u64,
    history_nodes: u64,
    final_artifacts: u64,
    certification_records: u64,
    /// v7 备份时仍有待投影变更的作品；恢复后启动重放会收敛，但清单要能看见。
    #[serde(default)]
    pending_projection_artworks: Vec<String>,
    /// v3：外置作品清单（包含与未包含的都列出，含“文件夹里另有几个非作品条目”）。
    #[serde(default)]
    external_artworks: Vec<ManifestExternalArtwork>,
    /// v3：未包含的外置作品数（未勾选或离线不可达）。
    #[serde(default)]
    excluded_external_artwork_count: u64,
    files: Vec<ManifestFile>,
}

/// 清单里的一件外置作品。
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestExternalArtwork {
    artwork_id: String,
    recorded_path: String,
    included: bool,
    reachable: bool,
    /// 受管条目字节数；未包含的作品记 0。
    bytes: u64,
    file_count: u64,
    /// 作品根下另有几个非作品条目，未包含进备份。
    other_entries: u64,
    /// 包含时：`external-artworks/<id>`（相对备份包），用于换机器后的批量重新定位。
    backup_directory: Option<String>,
    #[serde(default)]
    files: Vec<ManifestFile>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFile {
    path: String,
    bytes: u64,
    sha256: String,
    /// 首尾各 64 KiB 的抽样摘要；发布前 `Sample` 复核只重读这些字节。
    sample_sha256: String,
}

/// 复制阶段同时取得的文件摘要。manifest 直接复用，避免复制后又完整重读一遍。
#[derive(Debug, Clone)]
struct FileDigests {
    bytes: u64,
    sha256: String,
    sample_sha256: String,
}

impl FileDigests {
    /// 重新完整读取一个文件（只用于副本校验会改写的数据库主文件）。
    fn compute(path: &Path, cancel: &CancelToken) -> Result<Self, AppError> {
        let mut file = File::open(path).map_err(|error| {
            AppError::io(keys::errors::backup::repository_backup::COMPUTE)
                .with_param("error", error)
        })?;
        let mut accumulator = digest::SamplingDigest::new();
        let mut buffer = vec![0_u8; copy_buffer_size()];
        let mut bytes = 0_u64;
        loop {
            ensure_not_cancelled(cancel)?;
            let read = file.read(&mut buffer).map_err(|error| {
                AppError::internal(
                    keys::errors::backup::repository_backup::compute::VERIFY_BACKUP_FILE_FAILED,
                )
                .with_param("error", error)
            })?;
            if read == 0 {
                break;
            }
            accumulator.update(&buffer[..read]);
            bytes = bytes.saturating_add(read as u64);
        }
        let (sha256, sample_sha256) = accumulator.finish(bytes);
        Ok(FileDigests {
            bytes,
            sha256,
            sample_sha256,
        })
    }
}

struct StagingDirectory {
    path: PathBuf,
    published: bool,
}

impl StagingDirectory {
    fn cleanup(&mut self) -> Result<(), AppError> {
        match fs::remove_dir_all(&self.path) {
            Ok(()) => {
                self.published = true;
                Ok(())
            }
            Err(_) if !self.path.exists() => {
                self.published = true;
                Ok(())
            }
            Err(error) => Err(
                AppError::internal(keys::errors::backup::repository_backup::CLEANUP)
                    .with_param("error", error),
            ),
        }
    }
}

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// 一次暂存目录清扫的结果：`reclaimed` 为成功回收的目录数，`failed` 为删除失败数。
#[derive(Debug, Default, Clone, Copy)]
struct StagingSweep {
    reclaimed: u64,
    failed: u64,
}

/// 清扫灾备目标目录**顶层**残留的未发布暂存目录。
///
/// 只处理名字匹配 `<STAGING_PREFIX><32 位十六进制><STAGING_SUFFIX>`、确实是目录
/// （不跟随符号链接）、且修改时间早于 `now_ms - STAGING_GRACE_MS` 的项，逐个
/// `remove_dir_all`。宽限期避免删除正在进行（本进程或另一进程）的灾备暂存目录；
/// 只碰顶层、不递归匹配；删除失败只计数并写日志，绝不阻断本次备份。目标目录
/// 不可读时按空处理。
fn sweep_stale_staging_directories(destination_parent: &Path, now_ms: i64) -> StagingSweep {
    let mut sweep = StagingSweep::default();
    let cutoff_ms = now_ms.saturating_sub(STAGING_GRACE_MS);
    let entries = match fs::read_dir(destination_parent) {
        Ok(entries) => entries,
        Err(error) => {
            log::warn!(
                "无法读取备份目标目录 {}，跳过残留暂存目录清扫：{error}",
                display_path(destination_parent)
            );
            return sweep;
        }
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !is_staging_directory_name(name) {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.file_type().is_dir() {
            continue;
        }
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        let modified_ms = match modified.duration_since(UNIX_EPOCH) {
            Ok(elapsed) => i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX),
            Err(_) => continue,
        };
        if modified_ms >= cutoff_ms {
            continue;
        }
        match fs::remove_dir_all(&path) {
            Ok(()) => sweep.reclaimed += 1,
            Err(error) => {
                sweep.failed += 1;
                log::warn!(
                    "无法回收残留的备份暂存目录 {}：{error}",
                    display_path(&path)
                );
            }
        }
    }
    sweep
}

fn is_staging_directory_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(STAGING_PREFIX) else {
        return false;
    };
    let Some(id) = rest.strip_suffix(STAGING_SUFFIX) else {
        return false;
    };
    id.len() == STAGING_ID_HEX_LEN && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// 备份选择列表用的一件外置作品。
#[derive(Debug, Clone)]
struct ExternalWork {
    artwork_id: String,
    title: String,
    storage_root: String,
    /// 不能纳入备份的原因；`None` 表示作品根与作品库都在。
    unavailable_reason: Option<UiText>,
    usage: Option<storage::ManagedUsage>,
}

/// 解析备份选择：默认全部可用；勾选的必须全部可用，否则不开始。
fn resolve_external_selection(
    root: &Path,
    options: &RepositoryBackupOptions,
) -> Result<(Vec<ExternalWork>, Vec<ExternalWork>), AppError> {
    let works = load_external_works(root)?;
    let available = works
        .iter()
        .filter(|work| work.unavailable_reason.is_none())
        .count();
    let selected_ids = match &options.external_artwork_ids {
        None => works
            .iter()
            .filter(|work| work.unavailable_reason.is_none())
            .map(|work| work.artwork_id.clone())
            .collect::<Vec<_>>(),
        Some(ids) => ids.clone(),
    };
    let mut seen = HashSet::new();
    for id in &selected_ids {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(work) = works.iter().find(|work| &work.artwork_id == id) else {
            return Err(AppError::internal(
                keys::errors::backup::repository_backup::RESOLVE_EXTERNAL_SELECTION,
            )
            .with_param("id", id));
        };
        if let Some(reason) = work.unavailable_reason.as_ref() {
            return Err(AppError::internal(
                keys::errors::backup::repository_backup::resolve_external_selection::EXTERNAL_ARTWORK_UNAVAILABLE,
            )
            .with_param("artwork", &work.title)
            .with_text_param("reason", reason));
        }
    }
    let included = works
        .iter()
        .filter(|work| seen.contains(&work.artwork_id))
        .cloned()
        .collect::<Vec<_>>();
    let excluded = works
        .iter()
        .filter(|work| !seen.contains(&work.artwork_id))
        .cloned()
        .collect::<Vec<_>>();
    log::info!(
        "repository backup external selection: available={available}, included={}, excluded={}",
        included.len(),
        excluded.len()
    );
    Ok((included, excluded))
}

fn load_external_works(root: &Path) -> Result<Vec<ExternalWork>, AppError> {
    if !storage::is_split_repository(root)? {
        return Ok(Vec::new());
    }
    let connection = storage::open_repository(root)?;
    let records = storage::external_artwork_records(&connection)?;
    drop(connection);
    Ok(records
        .into_iter()
        .map(|record| {
            // 可用 = 作品根与作品库都在；只有文件夹不算——少了作品库，备份复制受管
            // 条目时会直接失败，不能让它默认被勾选。原因由探针给出，与空间页、管理页
            // 共用同一份口径。
            let probe = storage::probe_external_artwork_root(Path::new(&record.storage_root));
            ExternalWork {
                artwork_id: record.artwork_id,
                title: record.title,
                storage_root: record.storage_root,
                unavailable_reason: probe.unavailable_reason,
                usage: probe.usage,
            }
        })
        .collect())
}

pub(crate) fn create_repository_backup(
    root: &Path,
    destination_parent: &Path,
    cancel: &CancelToken,
    provider: &dyn RepositoryIntegrityProvider,
    verification: BackupVerificationMode,
    options: &RepositoryBackupOptions,
    progress: impl Fn(UiKey, u64, u64),
) -> Result<RepositoryBackupReport, AppError> {
    log::info!(
        "repository backup started: root={}, destination_parent={}",
        display_path(root),
        display_path(destination_parent)
    );
    validate_destination(root, destination_parent)?;
    let (included_external, excluded_external) = resolve_external_selection(root, options)?;
    let staging_sweep = match storage::now_ms() {
        Ok(now_ms) => sweep_stale_staging_directories(destination_parent, now_ms),
        Err(error) => {
            log::warn!("无法读取当前时间，跳过残留暂存目录清扫：{error}");
            StagingSweep::default()
        }
    };
    ensure_not_cancelled(cancel)?;
    progress(keys::progress::backup::FIXING_DATABASE_VIEW, 0, 1000);
    checkpoint_repository(root)?;

    progress(keys::progress::backup::SCANNING_FILES, 0, 1000);
    let source_files = collect_repository_files(root)?;
    let repository_bytes = total_file_bytes(&source_files, keys::common::label::REPOSITORY_FILE)?;
    // 外置作品的受管条目也计入复制进度，避免“仓库复制完成、外置还在拷”时进度条
    // 停在 350 不动。
    let external_sources = included_external
        .iter()
        .map(|work| {
            let artwork_root = Path::new(&work.storage_root);
            let files = collect_artwork_managed_files(artwork_root)?;
            let bytes = total_file_bytes(&files, keys::common::label::EXTERNAL_ARTWORK_FILES)?;
            Ok((work.clone(), files, bytes))
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    let external_bytes = external_sources
        .iter()
        .try_fold(0_u64, |total, (_, _, bytes)| {
            total.checked_add(*bytes).ok_or_else(|| {
                AppError::invalid_input(
                    keys::errors::backup::repository_backup::CREATE_REPOSITORY_BACKUP,
                )
            })
        })?;
    let source_bytes = repository_bytes
        .checked_add(external_bytes)
        .ok_or_else(|| {
            AppError::invalid_input(
                keys::errors::backup::repository_backup::create_repository_backup::BACKUP_TOTAL_SIZE_LIMIT_EXCEEDED,
            )
        })?;
    progress(keys::progress::backup::FILES_SCANNED, 0, 1000);

    let backup_id = uuid::Uuid::new_v4().simple().to_string();
    let created_ms = storage::now_ms()?;
    let staging_path =
        destination_parent.join(format!("{STAGING_PREFIX}{backup_id}{STAGING_SUFFIX}"));
    let final_path = destination_parent.join(format!(
        "Lilith-Artworks-backup-{created_ms}-{}",
        &backup_id[..8]
    ));
    if staging_path.exists() || final_path.exists() {
        return Err(AppError::conflict(
            keys::errors::backup::repository_backup::create_repository_backup::OUTPUT_FOLDER_EXISTS,
        ));
    }
    fs::create_dir(&staging_path).map_err(|error| {
        AppError::io(keys::errors::backup::repository_backup::create_repository_backup::CREATE_BACKUP_TEMP_FOLDER_FAILED)
            .with_param("error", error)
    })?;
    let mut staging = StagingDirectory {
        path: staging_path.clone(),
        published: false,
    };
    let mut preserve_staging = false;
    let result: Result<RepositoryBackupReport, AppError> = (|| {
        let repository_copy = staging_path.join(REPOSITORY_DIRECTORY);
        fs::create_dir(&repository_copy).map_err(|error| {
            AppError::io(keys::errors::backup::repository_backup::create_repository_backup::CREATE_BACKUP_REPOSITORY_FOLDER_FAILED)
                .with_param("error", error)
        })?;
        let external_copy_root = staging_path.join(EXTERNAL_DIRECTORY);
        if !included_external.is_empty() {
            fs::create_dir(&external_copy_root).map_err(|error| {
                AppError::io(
                    keys::errors::backup::repository_backup::create_repository_backup::CREATE_EXTERNAL_ARTWORK_FOLDER_FAILED,
                )
                .with_param("error", error)
            })?;
        }

        let mut copied_bytes = 0_u64;
        let mut copied_digests = HashMap::with_capacity(source_files.len());
        progress(keys::progress::backup::COPYING_FILES, 0, 1000);
        for source in &source_files {
            ensure_not_cancelled(cancel)?;
            let relative = source.strip_prefix(root).map_err(|_| {
                AppError::internal(
                    keys::errors::backup::repository_backup::create_repository_backup::REPOSITORY_FILE_RELATIVE_PATH_FAILED,
                )
            })?;
            let target = repository_copy.join(relative);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    AppError::io(
                        keys::errors::backup::repository_backup::create_repository_backup::CREATE_BACKUP_SUBFOLDER_FAILED,
                    )
                    .with_param("error", error)
                })?;
            }
            let digests = copy_file_stable(source, &target, cancel, |bytes| {
                copied_bytes = copied_bytes.saturating_add(bytes);
                let scaled = scale_progress(copied_bytes, source_bytes, 0, 350);
                progress(keys::progress::backup::COPYING_FILES, scaled, 1000);
            })?;
            copied_digests.insert(storage::relative_path(root, source)?, digests);
        }

        // 外置作品：先取作品根锁（另一个仓库同时打开时立即拒绝），再 checkpoint，
        // 然后只复制受管条目。用户放在同一文件夹里的其它文件不读、不复制。
        let mut external_entries =
            Vec::with_capacity(included_external.len() + excluded_external.len());
        let mut external_file_count = 0_u64;
        let mut external_copied_bytes = 0_u64;
        let mut external_actual_bytes = 0_u64;
        // 外置作品的待投影标记在锁内取：复制完就释放锁的话，另一个仓库可以同时
        // 写这个作品库，而锁外再打开一次还可能因对方占用让整次备份作废。
        let mut external_pending_projection = Vec::new();
        // 作品库版本以根库为准；备份换版本时不再硬编码 v7。
        let expected_artwork_version = storage::repository_schema_version(root)?;
        for (work, _scanned_files, _scanned_bytes) in &external_sources {
            ensure_not_cancelled(cancel)?;
            let artwork_root = Path::new(&work.storage_root);
            let _artwork_lock = repository_lock::ArtworkLock::acquire(
                artwork_root,
                root,
                "repository:backup",
                "backup:external",
            )
            .map_err(|error| {
                let lock_error = error.into_app_error();
                AppError::internal(
                    keys::errors::backup::repository_backup::create_repository_backup::EXTERNAL_ARTWORK_CANNOT_INCLUDE,
                )
                .with_param("artwork", &work.title)
                .with_text_param("reason", lock_error.text())
            })?;
            checkpoint_external_artwork(artwork_root, &work.artwork_id)?;
            // 扫描到取锁之间没有本仓库写者，但另一个仓库可能刚写过这个作品：
            // 取锁后按当下的受管条目重新列一遍，清单与字节都以这份为准。
            let files = collect_artwork_managed_files(artwork_root)?;
            let bytes = total_file_bytes(&files, keys::common::label::EXTERNAL_ARTWORK_FILES)?;
            external_actual_bytes = external_actual_bytes.checked_add(bytes).ok_or_else(|| {
                AppError::invalid_input(
                    keys::errors::backup::repository_backup::CREATE_REPOSITORY_BACKUP,
                )
            })?;
            let artwork_copy = external_copy_root.join(&work.artwork_id);
            fs::create_dir(&artwork_copy).map_err(|error| {
                AppError::io(
                    keys::errors::backup::repository_backup::create_repository_backup::CREATE_EXTERNAL_ARTWORK_FOLDER_FAILED,
                )
                .with_param("error", error)
            })?;
            let mut manifest_files = Vec::with_capacity(files.len());
            for source in &files {
                ensure_not_cancelled(cancel)?;
                let relative = source.strip_prefix(artwork_root).map_err(|_| {
                    AppError::internal(
                        keys::errors::backup::repository_backup::create_repository_backup::EXTERNAL_ARTWORK_RELATIVE_PATH_FAILED,
                    )
                    .with_param("artworkId", &work.artwork_id)
                })?;
                let target = artwork_copy.join(relative);
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|error| AppError::io(keys::errors::backup::repository_backup::create_repository_backup::CREATE_EXTERNAL_ARTWORK_SUBFOLDER_FAILED).with_param("error", error))?;
                }
                let digests = copy_file_stable(source, &target, cancel, |bytes| {
                    external_copied_bytes = external_copied_bytes.saturating_add(bytes);
                    let total_copied = copied_bytes.saturating_add(external_copied_bytes);
                    let scaled = scale_progress(total_copied, source_bytes, 0, 350);
                    progress(
                        keys::progress::backup::COPYING_EXTERNAL_ARTWORKS,
                        scaled,
                        1000,
                    );
                })?;
                let path = relative.to_string_lossy().replace('\\', "/");
                manifest_files.push(ManifestFile {
                    path,
                    bytes: digests.bytes,
                    sha256: digests.sha256,
                    sample_sha256: digests.sample_sha256,
                });
            }
            verify_external_artwork_copy(
                &artwork_copy,
                &work.artwork_id,
                expected_artwork_version,
            )?;
            if artwork_has_pending_projection(artwork_root, &work.artwork_id)? {
                external_pending_projection.push(work.artwork_id.clone());
            }
            external_file_count = external_file_count.saturating_add(manifest_files.len() as u64);
            external_entries.push(ManifestExternalArtwork {
                artwork_id: work.artwork_id.clone(),
                recorded_path: work.storage_root.clone(),
                included: true,
                reachable: true,
                bytes,
                file_count: manifest_files.len() as u64,
                other_entries: work.usage.map_or(0, |usage| usage.other_entries),
                backup_directory: Some(format!("{EXTERNAL_DIRECTORY}/{}", work.artwork_id)),
                files: manifest_files,
            });
        }
        for work in &excluded_external {
            external_entries.push(ManifestExternalArtwork {
                artwork_id: work.artwork_id.clone(),
                recorded_path: work.storage_root.clone(),
                included: false,
                reachable: work.unavailable_reason.is_none(),
                bytes: 0,
                file_count: 0,
                other_entries: work.usage.map_or(0, |usage| usage.other_entries),
                backup_directory: None,
                files: Vec::new(),
            });
        }
        drop(external_sources);

        ensure_not_cancelled(cancel)?;
        progress(keys::progress::verify::HISTORY_CHAIN, 350, 1000);
        let integrity =
            provider.verify_repository(&repository_copy, cancel, &mut |key, current, total| {
                let (start, end) = if key == keys::progress::verify::PUBLISHED_FILES {
                    (550, 650)
                } else {
                    (350, 550)
                };
                let scaled = scale_progress(current, total, start, end);
                progress(key, scaled, 1000);
            })?;
        checkpoint_repository(&repository_copy)?;
        remove_database_sidecars(&repository_copy)?;

        let copied_files = collect_repository_files(&repository_copy)?;
        let mut manifest_files = Vec::with_capacity(copied_files.len());
        let mut repository_copy_bytes = 0_u64;
        for (index, path) in copied_files.iter().enumerate() {
            ensure_not_cancelled(cancel)?;
            let current = index as u64;
            let total = copied_files.len() as u64;
            progress(
                keys::progress::backup::WRITING_MANIFEST,
                scale_progress(current, total, 650, 760),
                1000,
            );
            let relative = storage::relative_path(&repository_copy, path)?;
            let bytes = path
                .metadata()
                .map_err(|error| {
                    AppError::io(
                        keys::errors::backup::repository_backup::create_repository_backup::READ_BACKUP_FILE_SIZE_FAILED,
                    )
                    .with_param("error", error)
                })?
                .len();
            repository_copy_bytes = repository_copy_bytes.checked_add(bytes).ok_or_else(|| {
                AppError::invalid_input(
                    keys::errors::backup::repository_backup::create_repository_backup::BACKUP_FILE_SIZE_LIMIT_EXCEEDED,
                )
            })?;
            // 复制摘要可直接复用；只有副本校验与 checkpoint 会改写数据库主文件，
            // 对它重新取完整与抽样摘要。
            let digests = match copied_digests.get(&relative).filter(|digests| {
                digests.bytes == bytes && !is_database_main_file(Path::new(&relative))
            }) {
                Some(digests) => digests.clone(),
                None => FileDigests::compute(path, cancel)?,
            };
            manifest_files.push(ManifestFile {
                path: relative,
                bytes,
                sha256: digests.sha256,
                sample_sha256: digests.sample_sha256,
            });
        }
        progress(keys::progress::backup::VERIFYING_MANIFEST, 760, 1000);

        let total_files = manifest_files.len() as u64 + external_file_count;
        let total_bytes = repository_copy_bytes
            .checked_add(external_actual_bytes)
            .ok_or_else(|| {
                AppError::invalid_input(
                    keys::errors::backup::repository_backup::create_repository_backup::BACKUP_FILE_SIZE_LIMIT_EXCEEDED,
                )
            })?;
        let manifest = RepositoryBackupManifest {
            format: BACKUP_FORMAT.into(),
            format_version: BACKUP_FORMAT_VERSION,
            created_ms,
            repository_directory: REPOSITORY_DIRECTORY.into(),
            file_count: total_files,
            total_bytes,
            history_nodes: integrity.history_nodes,
            final_artifacts: integrity.final_artifacts,
            certification_records: integrity.certification_records,
            pending_projection_artworks: pending_projection_artworks(
                root,
                external_pending_projection,
            )?,
            external_artworks: external_entries,
            excluded_external_artwork_count: excluded_external.len() as u64,
            files: manifest_files,
        };
        write_manifest(&staging_path, &manifest)?;
        verify_backup_bundle(&staging_path, cancel, verification, |current, total| {
            progress(
                keys::progress::backup::REVERIFYING_BUNDLE,
                scale_progress(current, total, 760, 990),
                1000,
            );
        })?;
        ensure_not_cancelled(cancel)?;

        progress(keys::progress::backup::PUBLISHING, 990, 1000);
        if let Err(error) = publish_staging_directory(&staging_path, &final_path) {
            preserve_staging = true;
            return Err(error);
        }
        progress(keys::progress::backup::PUBLISHED, 1000, 1000);

        Ok(RepositoryBackupReport {
            backup_path: display_path(&final_path),
            repository_path: display_path(&final_path.join(REPOSITORY_DIRECTORY)),
            file_count: manifest.file_count,
            total_bytes: manifest.total_bytes,
            history_nodes: integrity.history_nodes,
            final_artifacts: integrity.final_artifacts,
            certification_records: integrity.certification_records,
            external_included_artworks: included_external.len() as u64,
            external_excluded_artworks: excluded_external.len() as u64,
            external_bytes: external_actual_bytes,
            reclaimed_staging_directories: staging_sweep.reclaimed,
            failed_staging_directories: staging_sweep.failed,
        })
    })();

    match result {
        Ok(report) => {
            staging.published = true;
            Ok(report)
        }
        Err(error) => {
            if preserve_staging {
                staging.published = true;
                return Err(AppError::internal(
                    keys::errors::backup::repository_backup::create_repository_backup::BACKUP_TEMPORARY_COPY_KEPT,
                )
                .with_text_param("error", error.text())
                .with_param("path", display_path(&staging_path)));
            }
            progress(keys::progress::backup::CLEANING_TEMP, 990, 1000);
            match staging.cleanup() {
                Ok(()) => {
                    progress(keys::progress::backup::TEMP_CLEANED, 1000, 1000);
                    Err(AppError::internal(
                        keys::errors::backup::repository_backup::create_repository_backup::TEMPORARY_BACKUP_CLEANED_UP,
                    )
                    .with_text_param("error", error.text()))
                }
                Err(cleanup_error) => Err(AppError::internal(
                    keys::errors::backup::repository_backup::CLEANUP_FAILED,
                )
                .with_text_param("error", error.text())
                .with_text_param("cleanup", cleanup_error.text())),
            }
        }
    }
}

/// 整仓备份成功后落一行结果；写失败不应改变已经成功的备份结果。
pub(crate) fn record_repository_backup_run(
    root: &Path,
    report: &RepositoryBackupReport,
) -> Result<(), AppError> {
    let connection = storage::open_repository(root)?;
    let created_ms = storage::now_ms()?;
    connection
        .execute(
            "INSERT INTO repository_backup_runs
               (id, backup_path, repository_path, file_count, total_bytes,
                history_nodes, final_artifacts, certification_records, created_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                storage::new_id(),
                report.backup_path,
                report.repository_path,
                i64::try_from(report.file_count).map_err(|_| AppError::invalid_input(keys::errors::backup::repository_backup::RECORD_REPOSITORY_BACKUP_RUN))?,
                i64::try_from(report.total_bytes).map_err(|_| AppError::invalid_input(keys::errors::backup::repository_backup::record_repository_backup_run::BACKUP_TOTAL_BYTES_LIMIT_EXCEEDED))?,
                i64::try_from(report.history_nodes).map_err(|_| AppError::invalid_input(keys::errors::backup::repository_backup::record_repository_backup_run::HISTORY_NODE_LIMIT_EXCEEDED))?,
                i64::try_from(report.final_artifacts).map_err(|_| AppError::invalid_input(keys::errors::backup::repository_backup::record_repository_backup_run::FINAL_ARTIFACT_LIMIT_EXCEEDED))?,
                i64::try_from(report.certification_records).map_err(|_| AppError::invalid_input(keys::errors::backup::repository_backup::record_repository_backup_run::CERTIFICATION_RECORD_LIMIT_EXCEEDED))?,
                created_ms,
            ],
        )
        .map_err(storage::database_error)?;
    Ok(())
}

pub(crate) fn last_repository_backup_run(
    root: &Path,
) -> Result<Option<RepositoryBackupRun>, AppError> {
    let connection = storage::open_repository(root)?;
    connection
        .query_row(
            "SELECT backup_path, repository_path, file_count, total_bytes,
                    history_nodes, final_artifacts, certification_records, created_ms
               FROM repository_backup_runs
              ORDER BY created_ms DESC, id DESC
              LIMIT 1",
            [],
            |row| {
                Ok(RepositoryBackupRun {
                    backup_path: row.get(0)?,
                    repository_path: row.get(1)?,
                    file_count: row.get::<_, i64>(2)? as u64,
                    total_bytes: row.get::<_, i64>(3)? as u64,
                    history_nodes: row.get::<_, i64>(4)? as u64,
                    final_artifacts: row.get::<_, i64>(5)? as u64,
                    certification_records: row.get::<_, i64>(6)? as u64,
                    created_ms: row.get(7)?,
                })
            },
        )
        .optional()
        .map_err(storage::database_error)
}

fn validate_destination(root: &Path, destination_parent: &Path) -> Result<(), AppError> {
    if !destination_parent.is_absolute() {
        return Err(AppError::invalid_input(
            keys::errors::backup::repository_backup::VALIDATE_DESTINATION,
        ));
    }
    if !destination_parent.is_dir() {
        return Err(AppError::not_found(
            keys::errors::backup::repository_backup::validate_destination::BACKUP_DESTINATION_INVALID,
        ));
    }
    storage::ensure_outside_repository(
        root,
        destination_parent,
        keys::common::label::BACKUP_DIRECTORY,
    )
}

fn checkpoint_repository(root: &Path) -> Result<(), AppError> {
    checkpoint_database(&storage::database_path(root))?;
    if storage::is_split_repository(root)? {
        // 只处理仓库目录内的作品库：外置作品的作品库在用户的盘上，由勾选后的外置
        // 流程在自己的作品根锁内逐个 checkpoint（对副本调用时更会写到源库）。
        for artwork_id in crate::library::repository_artwork_ids(root)? {
            checkpoint_database(&storage::artwork_database_path(root, &artwork_id)?).map_err(
                |error| {
                    AppError::internal(
                        keys::errors::backup::repository_backup::CHECKPOINT_REPOSITORY,
                    )
                    .with_param("artworkId", artwork_id)
                    .with_text_param("error", error.text())
                },
            )?;
        }
    }
    Ok(())
}

fn checkpoint_database(database: &Path) -> Result<(), AppError> {
    let connection = storage::open_database(database)?;
    let (busy, _log_frames, _checkpointed_frames): (i64, i64, i64) = connection
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(storage::database_error)?;
    if busy != 0 {
        return Err(AppError::internal(
            keys::errors::backup::repository_backup::CHECKPOINT_DATABASE,
        ));
    }
    Ok(())
}

/// checkpoint 一个外置作品的作品库；调用方必须已持有该作品根锁。
fn checkpoint_external_artwork(artwork_root: &Path, artwork_id: &str) -> Result<(), AppError> {
    checkpoint_database(&artwork_root.join(storage::ARTWORK_DATABASE_NAME)).map_err(|error| {
        AppError::internal(keys::errors::backup::repository_backup::CHECKPOINT_REPOSITORY)
            .with_param("artworkId", artwork_id)
            .with_text_param("error", error.text())
    })
}

/// 校验复制进备份包的外置作品库：完整性与身份都要对得上，版本以根库为准。
fn verify_external_artwork_copy(
    artwork_copy: &Path,
    artwork_id: &str,
    expected_version: i64,
) -> Result<(), AppError> {
    let database = artwork_copy.join(storage::ARTWORK_DATABASE_NAME);
    let connection = storage::open_database(&database).map_err(|error| {
        AppError::io(keys::errors::backup::repository_backup::VERIFY_EXTERNAL_ARTWORK_COPY)
            .with_param("artworkId", artwork_id)
            .with_text_param("error", error.text())
    })?;
    let check: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|error| {
            AppError::internal(
                keys::errors::backup::repository_backup::verify_external_artwork_copy::BACKUP_ARTWORK_DATABASE_VERIFY_FAILED,
            )
            .with_param("artworkId", artwork_id)
            .with_param("error", error)
        })?;
    if check != "ok" {
        return Err(AppError::internal(
            keys::errors::backup::repository_backup::verify_external_artwork_copy::BACKUP_ARTWORK_DATABASE_CHECK_FAILED,
        )
        .with_param("artworkId", artwork_id)
        .with_param("check", check));
    }
    storage::verify_artwork_database(&connection, artwork_id, Some(expected_version)).map_err(
        |error| {
            let key = if error.code() == ErrorCode::Conflict {
                keys::errors::backup::repository_backup::VERIFY_EXTERNAL_ARTWORK_COPY_IDENTITY
            } else if error.code() == ErrorCode::RepositoryInvalid {
                keys::errors::backup::repository_backup::VERIFY_EXTERNAL_ARTWORK_COPY_VERSION
            } else {
                keys::errors::backup::repository_backup::VERIFY_EXTERNAL_ARTWORK_COPY_UNVERIFIABLE
            };
            let detail = error.text().clone();
            error
                .with_key(key)
                .with_param("artworkId", artwork_id)
                .with_text_param("error", &detail)
        },
    )
}

fn total_file_bytes(files: &[PathBuf], label: impl Into<UiText>) -> Result<u64, AppError> {
    let label = label.into();
    files.iter().try_fold(0_u64, |total, path| {
        let bytes = path
            .metadata()
            .map_err(|error| {
                AppError::io(keys::errors::backup::repository_backup::TOTAL_FILE_BYTES)
                    .with_text_param("label", &label)
                    .with_param("error", error)
            })?
            .len();
        total.checked_add(bytes).ok_or_else(|| {
            AppError::invalid_input(
                keys::errors::backup::repository_backup::total_file_bytes::TOTAL_FILE_SIZE_LIMIT_EXCEEDED,
            )
            .with_text_param("label", &label)
        })
    })
}

/// 外置作品参与备份的文件：除 `temp/` 外的受管条目。`temp/` 是写入过程中的暂存
/// 目录，不需要带走；`.tmp*` 与预览文件一并跳过。
fn collect_artwork_managed_files(artwork_root: &Path) -> Result<Vec<PathBuf>, AppError> {
    storage::managed_payload_files(artwork_root)
}

/// 作品库是否仍有待投影变更；调用方必须持有该作品根锁。
///
/// 只在复制阶段（锁内）调用。锁释放后再打开外置作品库，既失去互斥，又可能因
/// 另一个仓库占用而让已经复制完的整次备份作废。
fn artwork_has_pending_projection(artwork_root: &Path, artwork_id: &str) -> Result<bool, AppError> {
    let database = artwork_root.join(storage::ARTWORK_DATABASE_NAME);
    let connection = storage::open_database(&database).map_err(|error| {
        AppError::io(keys::errors::backup::repository_backup::ARTWORK_HAS_PENDING_PROJECTION)
            .with_param("artworkId", artwork_id)
            .with_text_param("error", error.text())
    })?;
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM pending_projection", [], |row| {
            row.get(0)
        })
        .map_err(storage::database_error)?;
    Ok(count > 0)
}

/// v7 备份清单里标出仍有待投影变更的作品；恢复后启动重放会收敛。
///
/// 先读根库「待投影」标记：集合为空（常态）时不再逐作品开库统计，与作品数脱钩；
/// 集合非空时只打开这些作品确认 outbox，仍以外置作品的复制阶段结果为准——
/// 外置作品已在各自的作品根锁内统计，`pending` 里带着它们。
///
/// 标记只回答「可能有」，漏标会让某个作品在清单里缺失待投影标注（信息性字段，
/// 恢复后重放照样收敛）；标记缺行时按全部作品处理，旧仓库口径与过去一致。
fn pending_projection_artworks(
    root: &Path,
    mut pending: Vec<String>,
) -> Result<Vec<String>, AppError> {
    if !storage::is_split_repository(root)? {
        return Ok(Vec::new());
    }
    for artwork_id in crate::projection::pending_projection_artwork_ids(root)? {
        let handle = storage::ArtworkHandle::new(root, &artwork_id)?;
        // 外置作品的作品库在别的盘上，是否可用由那块盘决定；未包含的外置作品
        // （离线或未勾选）不打开作品库，否则「盘没插」会变成备份失败。
        if handle.is_external() {
            continue;
        }
        let connection = handle.open().map_err(|error| {
            AppError::internal(keys::errors::backup::repository_backup::PENDING_PROJECTION_ARTWORKS)
                .with_param("artworkId", &artwork_id)
                .with_text_param("error", error.text())
        })?;
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM pending_projection", [], |row| {
                row.get(0)
            })
            .map_err(storage::database_error)?;
        if count > 0 {
            pending.push(artwork_id.clone());
        }
    }
    Ok(pending)
}

fn collect_repository_files(root: &Path) -> Result<Vec<PathBuf>, AppError> {
    let mut files = Vec::new();
    collect_files(root, root, &mut files)?;
    files.sort();
    Ok(files)
}

fn publish_staging_directory(staging: &Path, final_path: &Path) -> Result<(), AppError> {
    publish_staging_directory_with(
        staging,
        final_path,
        std::time::Duration::from_millis(250),
        |source, destination| fs::rename(source, destination),
    )
}

fn publish_staging_directory_with(
    staging: &Path,
    final_path: &Path,
    retry_delay: std::time::Duration,
    mut rename: impl FnMut(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), AppError> {
    const MAX_ATTEMPTS: u8 = 5;
    for attempt in 1..=MAX_ATTEMPTS {
        match rename(staging, final_path) {
            Ok(()) => return Ok(()),
            Err(error) => {
                log::warn!(
                    "repository backup publish failed: staging={}, final={}, attempt={}, error={}",
                    display_path(staging),
                    display_path(final_path),
                    attempt,
                    error
                );
                let retryable = error.kind() == std::io::ErrorKind::PermissionDenied
                    || matches!(error.raw_os_error(), Some(5 | 32));
                if !retryable || attempt == MAX_ATTEMPTS {
                    return Err(AppError::internal(
                        keys::errors::backup::repository_backup::PUBLISH_STAGING_DIRECTORY_WITH,
                    )
                    .with_param("staging", display_path(staging))
                    .with_param("final", display_path(final_path))
                    .with_param("error", error));
                }
                std::thread::sleep(retry_delay);
            }
        }
    }
    unreachable!("publish attempts always return or succeed")
}

fn collect_files(root: &Path, directory: &Path, files: &mut Vec<PathBuf>) -> Result<(), AppError> {
    let mut entries = fs::read_dir(directory)
        .map_err(|error| {
            AppError::io(keys::errors::backup::repository_backup::COLLECT_FILES)
                .with_param("error", error)
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            AppError::io(
                keys::errors::backup::repository_backup::collect_files::READ_FOLDER_ENTRY_FAILED,
            )
            .with_param("error", error)
        })?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            AppError::io(keys::errors::backup::repository_backup::collect_files::READ_FOLDER_ENTRY_ATTRIBUTES_FAILED)
                .with_param("error", error)
        })?;
        // 符号链接（含 junction：`symlink_metadata` 对它同样报 `is_symlink`）都不
        // 跟随：备份要么复制“本来就在仓库里的字节”，要么明确失败，不能把目标目录
        // 的内容收进备份包。
        if metadata.file_type().is_symlink() {
            return Err(AppError::internal(
                keys::errors::backup::repository_backup::collect_files::UNSUPPORTED_SYMBOLIC_LINK,
            )
            .with_param("path", display_path(&path)));
        }
        if metadata.is_dir() {
            let directory_name = path.file_name().and_then(|name| name.to_str());
            let relative = path.strip_prefix(root).unwrap_or(&path);
            if (directory_name == Some(".upgrade") && path.parent() == Some(root))
                || relative
                    .components()
                    .any(|component| component.as_os_str() == "temp")
            {
                // 升级暂存与自检窗口不是仓库数据：备份不携带它，避免把旧根库或
                // 未提交的作品库复制进灾备副本。
                continue;
            }
            collect_files(root, &path, files)?;
        } else if metadata.is_file() {
            let relative = path.strip_prefix(root).map_err(|_| {
                AppError::internal(
                    keys::errors::backup::repository_backup::collect_files::RELATIVE_PATH_FAILED,
                )
            })?;
            // 锁库、锁日志与 owner 元数据是进程级运行时文件，不属于仓库数据；
            // 灾备副本不应携带它们（心跳也会让副本在复制期间不稳定）。
            let file_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            if !is_database_sidecar(relative)
                && !repository_lock::is_runtime_artifact(relative)
                && !file_name.starts_with(".tmp")
                && !file_name.starts_with("authenticity-preview-")
            {
                files.push(path);
            }
        } else {
            return Err(AppError::internal(
                keys::errors::backup::repository_backup::collect_files::UNSUPPORTED_FILE_TYPE,
            )
            .with_param("path", display_path(&path)));
        }
    }
    Ok(())
}

fn is_database_sidecar(relative: &Path) -> bool {
    relative.file_name().is_some_and(|name| {
        let value = name.to_string_lossy();
        value.ends_with(".sqlite3-wal")
            || value.ends_with(".sqlite3-shm")
            || value.ends_with(".sqlite3-journal")
    })
}

/// 白名单兜底：副本里出现清单之外的条目就报错。
///
/// 复制只按白名单写文件，多出来的目录或文件说明复制写错了位置。这一遍独立于清单
/// 本身，清单自己写错时也能被它挡住。
fn collect_artwork_copy_strays(copy_root: &Path) -> Result<Vec<PathBuf>, AppError> {
    let mut strays = Vec::new();
    collect_artwork_copy_stray_entries(copy_root, copy_root, &mut strays)?;
    Ok(strays)
}

fn collect_artwork_copy_stray_entries(
    copy_root: &Path,
    directory: &Path,
    strays: &mut Vec<PathBuf>,
) -> Result<(), AppError> {
    let entries = fs::read_dir(directory)
        .map_err(|error| {
            AppError::io(
                keys::errors::backup::repository_backup::COLLECT_ARTWORK_COPY_STRAY_ENTRIES,
            )
            .with_param("error", error)
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            AppError::io(
                keys::errors::backup::repository_backup::collect_artwork_copy_stray_entries::READ_EXTERNAL_COPY_ENTRY_FAILED,
            )
            .with_param("error", error)
        })?;
    for entry in entries {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            strays.push(path);
            continue;
        };
        // 副本里不该有符号链接（含 junction）或其它非普通条目：它们逃过受管清单，
        // 恢复时会被当成作品数据之外的意外输入。
        if !is_allowed_artwork_copy_entry(copy_root, &path)
            || metadata.is_symlink()
            || !(metadata.is_dir() || metadata.is_file())
        {
            strays.push(path);
            continue;
        }
        if metadata.is_dir() {
            collect_artwork_copy_stray_entries(copy_root, &path, strays)?;
        }
    }
    Ok(())
}

/// 副本里的一条路径是否落在受管白名单内（目录与文件同口径）。
fn is_allowed_artwork_copy_entry(copy_root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(copy_root) else {
        return false;
    };
    // 旧副本可能还留着数据库 sidecar：它不是作品数据，但也不该判成“写错目录”。
    if is_database_sidecar(relative) {
        return true;
    }
    let mut components = relative.components();
    let Some(first) = components.next() else {
        return false;
    };
    let first = first.as_os_str().to_string_lossy();
    if !storage::is_managed_artwork_entry(&first) {
        return false;
    }
    // 作品库主文件只能落在副本根；其余受管条目是目录，允许任意深度。
    if first == storage::ARTWORK_DATABASE_NAME {
        return components.next().is_none();
    }
    true
}

/// 根库或任一作品库的主文件。它们在复制后被 checkpoint 与副文件清理改写过，
/// 清单摘要不能复用复制时的结果。
fn is_database_main_file(relative: &Path) -> bool {
    relative.file_name().is_some_and(|name| {
        let value = name.to_string_lossy();
        value == storage::DATABASE_NAME || value == storage::ARTWORK_DATABASE_NAME
    })
}

fn copy_file_stable(
    source: &Path,
    target: &Path,
    cancel: &CancelToken,
    mut on_progress: impl FnMut(u64),
) -> Result<FileDigests, AppError> {
    let before = source.metadata().map_err(|error| {
        AppError::io(keys::errors::backup::repository_backup::COPY_FILE_STABLE)
            .with_param("error", error)
    })?;
    let mut input = File::open(source).map_err(|error| {
        AppError::io(
            keys::errors::backup::repository_backup::copy_file_stable::READ_REPOSITORY_FILE_FAILED,
        )
        .with_param("error", error)
    })?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|error| {
            AppError::io(keys::errors::backup::repository_backup::copy_file_stable::CREATE_BACKUP_FILE_FAILED)
                .with_param("error", error)
        })?;
    let mut buffer = vec![0_u8; copy_buffer_size()];
    let mut digests = digest::SamplingDigest::new();
    let mut copied = 0_u64;
    loop {
        ensure_not_cancelled(cancel)?;
        let read = input.read(&mut buffer).map_err(|error| {
            AppError::io(keys::errors::backup::repository_backup::copy_file_stable::READ_REPOSITORY_FILE_FAILED)
                .with_param("error", error)
        })?;
        if read == 0 {
            break;
        }
        output.write_all(&buffer[..read]).map_err(|error| {
            AppError::io(
                keys::errors::backup::repository_backup::copy_file_stable::WRITE_BACKUP_FILE_FAILED,
            )
            .with_param("error", error)
        })?;
        digests.update(&buffer[..read]);
        copied = copied.saturating_add(read as u64);
        on_progress(read as u64);
    }
    output.sync_all().map_err(|error| {
        AppError::internal(
            keys::errors::backup::repository_backup::copy_file_stable::FLUSH_BACKUP_FILE_FAILED,
        )
        .with_param("error", error)
    })?;
    let after = source.metadata().map_err(|error| {
        AppError::internal(keys::errors::backup::repository_backup::copy_file_stable::RECHECK_REPOSITORY_FILE_ATTRIBUTES_FAILED)
            .with_param("error", error)
    })?;
    if before.len() != copied
        || before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
    {
        return Err(AppError::cancelled(
            keys::errors::backup::repository_backup::copy_file_stable::REPOSITORY_FILE_CHANGED_DURING_BACKUP,
        ));
    }
    let (sha256, sample_sha256) = digests.finish(copied);
    Ok(FileDigests {
        bytes: copied,
        sha256,
        sample_sha256,
    })
}

fn remove_database_sidecars(root: &Path) -> Result<(), AppError> {
    let mut databases = vec![storage::database_path(root)];
    if storage::is_split_repository(root)? {
        // 副本里只有仓库目录内的作品库；按外置作品的绝对路径清理会删到用户的源库。
        for artwork_id in crate::library::repository_artwork_ids(root)? {
            databases.push(storage::artwork_database_path(root, &artwork_id)?);
        }
    }
    for database in databases {
        // 主文件是数据库本身，这里只清 sidecar；清单与 `database_files` 同一来源，
        // 新增后缀不会漏掉。
        for path in storage::database_files(&database).into_iter().skip(1) {
            if path.exists() {
                fs::remove_file(&path).map_err(|error| {
                    AppError::internal(
                        keys::errors::backup::repository_backup::REMOVE_DATABASE_SIDECARS,
                    )
                    .with_param("error", error)
                })?;
            }
        }
    }
    Ok(())
}

fn sha256_file(path: &Path, cancel: &CancelToken) -> Result<String, AppError> {
    let mut file = File::open(path).map_err(|error| {
        AppError::io(keys::errors::backup::repository_backup::COMPUTE).with_param("error", error)
    })?;
    digest::sha256_reader(&mut file, || cancel.is_cancelled()).map_err(|error| match error {
        digest::DigestError::Io(error) => AppError::internal(
            keys::errors::backup::repository_backup::compute::VERIFY_BACKUP_FILE_FAILED,
        )
        .with_param("error", error),
        digest::DigestError::Cancelled => {
            AppError::cancelled(keys::errors::common::OPERATION_CANCELLED)
        }
    })
}

/// 只重读首尾各 64 KiB 的抽样摘要，口径与复制阶段的 [`digest::SamplingDigest`] 一致。
fn sample_sha256_file(path: &Path, cancel: &CancelToken) -> Result<String, AppError> {
    ensure_not_cancelled(cancel)?;
    let bytes = path
        .metadata()
        .map_err(|error| {
            AppError::io(keys::errors::backup::repository_backup::SAMPLE_SHA256_FILE)
                .with_param("error", error)
        })?
        .len();
    let mut file = File::open(path).map_err(|error| {
        AppError::io(keys::errors::backup::repository_backup::COMPUTE).with_param("error", error)
    })?;
    let (head, tail) = digest::read_sample(&mut file, bytes).map_err(|error| {
        AppError::internal(
            keys::errors::backup::repository_backup::compute::VERIFY_BACKUP_FILE_FAILED,
        )
        .with_param("error", error)
    })?;
    ensure_not_cancelled(cancel)?;
    Ok(digest::sample_sha256(&head, &tail))
}

fn write_manifest(bundle: &Path, manifest: &RepositoryBackupManifest) -> Result<(), AppError> {
    let bytes = serde_json::to_vec_pretty(manifest).map_err(|error| {
        AppError::internal(keys::errors::backup::repository_backup::WRITE_MANIFEST)
            .with_param("error", error)
    })?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(bundle.join(MANIFEST_NAME))
        .map_err(|error| {
            AppError::io(
                keys::errors::backup::repository_backup::write_manifest::CREATE_MANIFEST_FAILED,
            )
            .with_param("error", error)
        })?;
    file.write_all(&bytes).map_err(|error| {
        AppError::io(keys::errors::backup::repository_backup::write_manifest::WRITE_MANIFEST_FAILED)
            .with_param("error", error)
    })?;
    file.sync_all().map_err(|error| {
        AppError::internal(
            keys::errors::backup::repository_backup::write_manifest::FLUSH_MANIFEST_FAILED,
        )
        .with_param("error", error)
    })
}

fn verify_backup_bundle(
    bundle: &Path,
    cancel: &CancelToken,
    mode: BackupVerificationMode,
    mut progress: impl FnMut(u64, u64),
) -> Result<(), AppError> {
    let manifest: RepositoryBackupManifest =
        serde_json::from_slice(&fs::read(bundle.join(MANIFEST_NAME)).map_err(|error| {
            AppError::io(keys::errors::backup::repository_backup::VERIFY_BACKUP_BUNDLE)
                .with_param("error", error)
        })?)
        .map_err(|error| {
            AppError::internal(keys::errors::backup::repository_backup::verify_backup_bundle::PARSE_BACKUP_MANIFEST_FAILED)
                .with_param("error", error)
        })?;
    if manifest.format != BACKUP_FORMAT
        || !matches!(
            manifest.format_version,
            LEGACY_BACKUP_FORMAT_VERSION | BACKUP_FORMAT_VERSION
        )
        || manifest.repository_directory != REPOSITORY_DIRECTORY
    {
        return Err(AppError::internal(
            keys::errors::backup::repository_backup::verify_backup_bundle::UNSUPPORTED_MANIFEST_FORMAT,
        ));
    }
    let repository = bundle.join(REPOSITORY_DIRECTORY);
    let actual_files = collect_repository_files(&repository)?;
    let actual_paths = actual_files
        .iter()
        .map(|path| storage::relative_path(&repository, path))
        .collect::<Result<HashSet<_>, _>>()?;
    let expected_paths = manifest
        .files
        .iter()
        .map(|file| file.path.clone())
        .collect::<HashSet<_>>();
    if actual_paths != expected_paths {
        return Err(AppError::conflict(
            keys::errors::backup::repository_backup::verify_backup_bundle::BACKUP_FILE_SET_MISMATCH,
        ));
    }
    let mut total_bytes = 0_u64;
    let mut total_files = manifest.files.len() as u64;
    if manifest.format_version >= BACKUP_FORMAT_VERSION {
        total_files = total_files.saturating_add(
            manifest
                .external_artworks
                .iter()
                .filter(|entry| entry.included)
                .map(|entry| entry.file_count)
                .sum::<u64>(),
        );
        let excluded = manifest
            .external_artworks
            .iter()
            .filter(|entry| !entry.included)
            .count() as u64;
        if excluded != manifest.excluded_external_artwork_count {
            return Err(AppError::internal(
                keys::errors::backup::repository_backup::verify_backup_bundle::EXTERNAL_ARTWORK_COUNT_MISMATCH,
            ));
        }
    } else if !manifest.external_artworks.is_empty() {
        return Err(AppError::internal(
            keys::errors::backup::repository_backup::verify_backup_bundle::UNSUPPORTED_MANIFEST_FORMAT,
        ));
    }
    // 清单记的总文件数必须与逐文件统计一致：只判“不小于”会让被篡改或损坏的
    // 偏大计数通过校验，界面随后显示错误的文件数。
    if manifest.file_count != total_files {
        return Err(AppError::internal(
            keys::errors::backup::repository_backup::verify_backup_bundle::FILE_COUNT_MISMATCH,
        ));
    }
    progress(0, total_files);
    for (index, entry) in manifest.files.iter().enumerate() {
        ensure_not_cancelled(cancel)?;
        let path = storage::resolve_path(&repository, &entry.path)?;
        let bytes = path
            .metadata()
            .map_err(|error| {
                AppError::io(keys::errors::backup::repository_backup::SAMPLE_SHA256_FILE)
                    .with_param("error", error)
            })?
            .len();
        let digest_matches = match mode {
            BackupVerificationMode::Sample => {
                sample_sha256_file(&path, cancel)?.eq_ignore_ascii_case(&entry.sample_sha256)
            }
            BackupVerificationMode::Full => {
                sha256_file(&path, cancel)?.eq_ignore_ascii_case(&entry.sha256)
            }
        };
        if bytes != entry.bytes || !digest_matches {
            return Err(AppError::internal(
                keys::errors::backup::repository_backup::verify_backup_bundle::BACKUP_FILE_VERIFICATION_FAILED,
            )
            .with_param("path", &entry.path));
        }
        total_bytes = total_bytes.checked_add(bytes).ok_or_else(|| {
            AppError::invalid_input(
                keys::errors::backup::repository_backup::create_repository_backup::BACKUP_FILE_SIZE_LIMIT_EXCEEDED,
            )
        })?;
        progress(index as u64 + 1, total_files);
    }

    // 外置作品副本：文件集合、字节数与摘要逐项复核；未包含的作品不在包里，
    // 只核对清单记下的数量，不让“盘没插”把整次备份判失败。
    let mut verified = manifest.files.len() as u64;
    // 版本以备份里根库的版本为准，不硬编码 v7。
    let expected_artwork_version = storage::repository_schema_version(&repository)?;
    for external in &manifest.external_artworks {
        ensure_not_cancelled(cancel)?;
        if !external.included {
            if external.backup_directory.is_some() || !external.files.is_empty() {
                return Err(AppError::internal(
                    keys::errors::backup::repository_backup::verify_backup_bundle::EXTERNAL_ARTWORK_RECORDS_INCONSISTENT,
                ));
            }
            continue;
        }
        let Some(directory) = external.backup_directory.as_deref() else {
            return Err(AppError::internal(
                keys::errors::backup::repository_backup::verify_backup_bundle::EXTERNAL_ARTWORK_FOLDER_RECORD_MISSING,
            )
            .with_param("artworkId", &external.artwork_id));
        };
        let artwork_copy = storage::resolve_path(bundle, directory)?;
        if !artwork_copy.is_dir() {
            return Err(AppError::internal(
                keys::errors::backup::repository_backup::verify_backup_bundle::EXTERNAL_ARTWORK_COPY_MISSING,
            )
            .with_param("artworkId", &external.artwork_id));
        }
        // 作品根走自己的受管白名单（与复制阶段同一份），不套仓库目录那套全量遍历；
        // 清单之外的条目由下面的白名单兜底单独复核。
        let actual_files = storage::managed_payload_files(&artwork_copy)?;
        let actual_paths = actual_files
            .iter()
            .map(|path| {
                storage::relative_path(&artwork_copy, path).map(|path| path.replace('\\', "/"))
            })
            .collect::<Result<HashSet<_>, _>>()?;
        let expected_paths = external
            .files
            .iter()
            .map(|file| file.path.clone())
            .collect::<HashSet<_>>();
        if actual_paths != expected_paths || external.file_count != external.files.len() as u64 {
            return Err(AppError::conflict(
                keys::errors::backup::repository_backup::verify_backup_bundle::EXTERNAL_ARTWORK_FILE_SET_MISMATCH,
            )
            .with_param("artworkId", &external.artwork_id));
        }
        if let Some(stray) = collect_artwork_copy_strays(&artwork_copy)?.first() {
            return Err(AppError::internal(
                keys::errors::backup::repository_backup::verify_backup_bundle::EXTERNAL_ARTWORK_UNEXPECTED_ENTRIES,
            )
            .with_param("artworkId", &external.artwork_id)
            .with_param("path", display_path(stray)));
        }
        verify_external_artwork_copy(
            &artwork_copy,
            &external.artwork_id,
            expected_artwork_version,
        )?;
        for entry in &external.files {
            ensure_not_cancelled(cancel)?;
            let path = storage::resolve_path(&artwork_copy, &entry.path)?;
            let bytes = path
                .metadata()
                .map_err(|error| {
                    AppError::io(keys::errors::backup::repository_backup::SAMPLE_SHA256_FILE)
                        .with_param("error", error)
                })?
                .len();
            let digest_matches = match mode {
                BackupVerificationMode::Sample => {
                    sample_sha256_file(&path, cancel)?.eq_ignore_ascii_case(&entry.sample_sha256)
                }
                BackupVerificationMode::Full => {
                    sha256_file(&path, cancel)?.eq_ignore_ascii_case(&entry.sha256)
                }
            };
            if bytes != entry.bytes || !digest_matches {
                return Err(AppError::internal(
                    keys::errors::backup::repository_backup::verify_backup_bundle::EXTERNAL_ARTWORK_VERIFICATION_FAILED,
                )
                .with_param("artworkId", &external.artwork_id)
                .with_param("path", &entry.path));
            }
            total_bytes = total_bytes.checked_add(bytes).ok_or_else(|| {
                AppError::invalid_input(
                    keys::errors::backup::repository_backup::create_repository_backup::BACKUP_FILE_SIZE_LIMIT_EXCEEDED,
                )
            })?;
            verified = verified.saturating_add(1);
            progress(verified, total_files);
        }
    }
    if verified != total_files || total_bytes != manifest.total_bytes {
        return Err(AppError::conflict(
            keys::errors::backup::repository_backup::verify_backup_bundle::TOTAL_BACKUP_SIZE_MISMATCH,
        ));
    }
    Ok(())
}

fn ensure_not_cancelled(cancel: &CancelToken) -> Result<(), AppError> {
    if cancel.is_cancelled() {
        Err(AppError::cancelled(
            keys::errors::app::usecases::backup::BACKUP_ERROR,
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::Write,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use crate::{
        app::contracts::RepositoryScrubProvider, backup::restore, backup::worker::run_backup,
        history, library,
    };

    #[test]
    fn repository_backup_inventory_excludes_temp_and_transient_files() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("artworks/a/temp")).unwrap();
        fs::create_dir_all(temp.path().join("temp")).unwrap();
        fs::write(temp.path().join("artworks/a/temp/work.clip"), b"temp").unwrap();
        fs::write(temp.path().join("temp/staging"), b"temp").unwrap();
        fs::write(temp.path().join("artworks/a/.tmp-publish"), b"temp").unwrap();
        fs::write(
            temp.path().join("artworks/a/authenticity-preview-a.jpg"),
            b"temp",
        )
        .unwrap();
        fs::write(temp.path().join("artworks/a/artwork.db"), b"kept").unwrap();

        let files = collect_repository_files(temp.path()).unwrap();
        let relative = files
            .iter()
            .map(|path| path.strip_prefix(temp.path()).unwrap().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(relative, [PathBuf::from("artworks/a/artwork.db")]);
    }

    /// 备份侧按后缀跳过 sidecar，与 `storage` 的受管名单是两份实现：加新后缀时两处都要改，
    /// 这条把漂移变成红灯。
    #[test]
    fn backup_sidecar_suffixes_cover_the_managed_artwork_list() {
        for name in crate::storage::ARTWORK_DATABASE_SIDECARS {
            assert!(
                is_database_sidecar(Path::new(name)),
                "{name} 必须被备份跳过"
            );
        }
    }

    /// 仓库里的 junction 与符号链接同口径拒绝：备份要么复制仓库自己的字节，要么
    /// 明确失败，不能把库外目录的内容收进备份包。没有 junction 能力的平台跳过。
    #[test]
    fn repository_backup_inventory_rejects_directory_junctions() {
        let temp = tempfile::tempdir().unwrap();
        let outside = temp.path().join("outside payload");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("payload.bin"), b"outside").unwrap();
        let junction = temp.path().join("linked");
        if let Err(error) =
            crate::platform::test_support::junction_to_directory(&outside, &junction)
        {
            assert_eq!(error.kind(), std::io::ErrorKind::Unsupported, "{error}");
            return;
        }

        let error = collect_repository_files(temp.path()).unwrap_err();

        assert!(error.contains_key(crate::i18n::keys::errors::backup::repository_backup::collect_files::UNSUPPORTED_SYMBOLIC_LINK), "{error}");
        assert!(
            error.to_string().contains("linked"),
            "拒绝时必须点名是哪个条目：{error}"
        );
    }

    #[test]
    fn backup_phase_progress_is_scaled_and_bounded() {
        assert_eq!(scale_progress(5, 10, 400, 900), 650);
        assert_eq!(scale_progress(12, 10, 900, 990), 990);
        assert_eq!(scale_progress(1, 0, 400, 900), 400);
    }

    #[test]
    fn backup_publish_retries_transient_permission_errors() {
        let temp = tempfile::tempdir().unwrap();
        let staging = temp.path().join("staging");
        let final_path = temp.path().join("published");
        fs::create_dir(&staging).unwrap();
        let mut attempts = 0;
        publish_staging_directory_with(
            &staging,
            &final_path,
            std::time::Duration::ZERO,
            |source, destination| {
                attempts += 1;
                if attempts < 3 {
                    Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
                } else {
                    fs::rename(source, destination)
                }
            },
        )
        .unwrap();
        assert_eq!(attempts, 3);
        assert!(final_path.is_dir());
        assert!(!staging.exists());
    }

    #[test]
    fn exhausted_publish_retries_leave_staging_in_place() {
        let temp = tempfile::tempdir().unwrap();
        let staging = temp.path().join("staging");
        let final_path = temp.path().join("published");
        fs::create_dir(&staging).unwrap();
        let mut attempts = 0;
        let error = publish_staging_directory_with(
            &staging,
            &final_path,
            std::time::Duration::ZERO,
            |_, _| {
                attempts += 1;
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            },
        )
        .unwrap_err();
        assert_eq!(attempts, 5);
        assert!(staging.is_dir());
        assert!(error.contains_key(
            crate::i18n::keys::errors::backup::repository_backup::PUBLISH_STAGING_DIRECTORY_WITH
        ));
    }

    use super::*;

    fn backup_to(
        root: &Path,
        destination: &Path,
        cancel: &CancelToken,
    ) -> Result<RepositoryBackupReport, AppError> {
        create_repository_backup(
            root,
            destination,
            cancel,
            &RepositoryScrubProvider,
            BackupVerificationMode::Sample,
            &RepositoryBackupOptions::default(),
            |_, _, _| {},
        )
    }

    /// 外置作品的盘不在时，整仓备份仍然要能完成：备份只包含仓库目录，副本校验
    /// 也只校验副本里存在的作品，不能把“盘没插”当成备份失败。
    #[test]
    fn backup_skips_an_artwork_whose_external_disk_is_offline() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let offline_root = fixture
            ._directory
            .path()
            .join("offline-disk")
            .join("artwork");
        fixture
            .root_connection()
            .execute(
                "UPDATE artworks SET storage_root = ?1 WHERE id = ?2",
                rusqlite::params![
                    crate::platform::path::display_path(&offline_root),
                    fixture.artwork_id
                ],
            )
            .unwrap();
        // 库内目录不存在：作品库确实只在（未连接的）外置盘上。
        fs::remove_dir_all(fixture.root.join("artworks").join(&fixture.artwork_id)).unwrap();
        crate::storage::invalidate_artwork_roots(&fixture.root);

        let destination = fixture._directory.path().join("backups");
        fs::create_dir(&destination).unwrap();
        let report = backup_to(&fixture.root, &destination, &CancelToken::standalone()).unwrap();
        assert!(report.file_count > 0);
        assert_eq!(report.external_included_artworks, 0);
        assert_eq!(report.external_excluded_artworks, 1);
        assert!(!offline_root.exists(), "备份不应创建外置作品目录");
        let manifest = read_manifest(Path::new(&report.backup_path));
        assert_eq!(manifest.format_version, BACKUP_FORMAT_VERSION);
        let entry = manifest
            .external_artworks
            .iter()
            .find(|entry| entry.artwork_id == fixture.artwork_id)
            .expect("离线作品必须出现在清单里");
        assert!(!entry.included);
        assert!(!entry.reachable);
        assert!(entry.backup_directory.is_none());
    }

    /// 勾选但离线的作品必须拒绝开始，而不是把它悄悄从备份里去掉：用户勾了“要带上
    /// 这块盘”，备份却少了一个作品，清单再指认也晚了一步。
    #[test]
    fn backup_refuses_a_selected_external_artwork_that_is_offline() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let external = fixture._directory.path().join("unplugged").join("Piece");
        fs::create_dir_all(&external).unwrap();
        let tree = library::import_artwork_and_list(&fixture.root, None, &external, false).unwrap();
        let artwork_id = tree
            .nodes
            .iter()
            .find(|node| node.kind == "artwork" && node.title == "Piece")
            .map(|node| node.id.clone())
            .expect("导入后应能在作品树里找到作品");
        fs::remove_dir_all(external.parent().unwrap()).unwrap();

        let options = RepositoryBackupOptions::with_external_artworks(Some(vec![artwork_id]));
        let error = resolve_external_selection(&fixture.root, &options).unwrap_err();
        // 不可用的原因要落到具体那一档，用户才知道该插盘还是该重新定位。
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::storage::probe_external_artwork_root::MISSING_FOLDER
            ),
            "{error}"
        );
        assert!(
            error.contains_key(crate::i18n::keys::errors::backup::repository_backup::resolve_external_selection::EXTERNAL_ARTWORK_UNAVAILABLE),
            "要给出可行动的选择：{error}"
        );
    }

    /// “文件夹还在、作品库没了”同样不可达：不能被默认勾选，否则复制受管条目
    /// 时会因为缺少作品库让整次备份失败。
    #[test]
    fn backup_excludes_an_external_artwork_without_database() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let external = fixture._directory.path().join("disk").join("Piece");
        fs::create_dir_all(&external).unwrap();
        let tree = library::import_artwork_and_list(&fixture.root, None, &external, false).unwrap();
        let artwork_id = tree
            .nodes
            .iter()
            .find(|node| node.kind == "artwork" && node.title == "Piece")
            .map(|node| node.id.clone())
            .expect("导入后应能在作品树里找到作品");
        fs::remove_file(external.join(crate::storage::ARTWORK_DATABASE_NAME)).unwrap();
        assert!(external.is_dir(), "文件夹仍在，只是作品库不在");

        let destination = fixture._directory.path().join("backups");
        fs::create_dir(&destination).unwrap();
        let report = backup_to(&fixture.root, &destination, &CancelToken::standalone()).unwrap();
        assert_eq!(report.external_included_artworks, 0);
        assert_eq!(report.external_excluded_artworks, 1);

        let manifest = read_manifest(Path::new(&report.backup_path));
        let entry = manifest
            .external_artworks
            .iter()
            .find(|entry| entry.artwork_id == artwork_id)
            .expect("不可达的外置作品必须出现在清单里");
        assert!(!entry.included);
        assert!(!entry.reachable);
        assert!(entry.backup_directory.is_none());
    }

    /// 勾选的在线外置作品进备份的 `external-artworks/<id>`：只复制受管条目，
    /// 用户放在同一文件夹里的其它文件不复制，但数量要记进清单。
    #[test]
    fn backup_copies_selected_external_managed_entries_and_records_them() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let external = fixture._directory.path().join("external").join("External");
        fs::create_dir_all(&external).unwrap();
        let tree = library::import_artwork_and_list(&fixture.root, None, &external, false).unwrap();
        let artwork_id = tree
            .nodes
            .iter()
            .find(|node| node.kind == "artwork" && node.title == "External")
            .map(|node| node.id.clone())
            .expect("导入后应能在作品树里找到作品");
        fs::create_dir_all(external.join("snapshots")).unwrap();
        fs::write(external.join("snapshots/node.lbc"), b"payload").unwrap();
        fs::write(external.join("notes.txt"), b"user notes").unwrap();

        let destination = fixture._directory.path().join("backups");
        fs::create_dir(&destination).unwrap();
        let report = backup_to(&fixture.root, &destination, &CancelToken::standalone()).unwrap();
        assert_eq!(report.external_included_artworks, 1);
        assert_eq!(report.external_excluded_artworks, 0);
        assert!(report.external_bytes >= 7, "外置作品库与快照都应计入字节数");

        let manifest = read_manifest(Path::new(&report.backup_path));
        assert_eq!(manifest.format_version, BACKUP_FORMAT_VERSION);
        let entry = manifest
            .external_artworks
            .iter()
            .find(|entry| entry.artwork_id == artwork_id)
            .expect("包含的外置作品必须在清单里");
        assert!(entry.included && entry.reachable);
        assert_eq!(entry.other_entries, 1, "notes.txt 记为未包含的非作品条目");
        assert!(
            entry.files.iter().all(|file| file.path != "notes.txt"),
            "用户文件不能进备份"
        );
        assert_eq!(entry.file_count, entry.files.len() as u64);

        let bundle_external =
            Path::new(&report.backup_path).join(entry.backup_directory.clone().unwrap());
        assert!(bundle_external.join("snapshots/node.lbc").is_file());
        assert!(
            !bundle_external.join("notes.txt").exists(),
            "备份只复制受管条目"
        );
        verify_backup_bundle(
            Path::new(&report.backup_path),
            &CancelToken::standalone(),
            BackupVerificationMode::Full,
            |_, _| {},
        )
        .unwrap();
    }

    /// 副本里出现受管白名单之外的条目要报出来：复制按清单写，多出来的只能是
    /// 写错了位置，恢复时会被当成来源不明的数据。
    #[test]
    fn verification_rejects_a_stray_entry_in_an_external_copy() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let external = fixture._directory.path().join("external").join("External");
        fs::create_dir_all(&external).unwrap();
        let tree = library::import_artwork_and_list(&fixture.root, None, &external, false).unwrap();
        let artwork_id = tree
            .nodes
            .iter()
            .find(|node| node.kind == "artwork" && node.title == "External")
            .map(|node| node.id.clone())
            .expect("导入后应能在作品树里找到作品");

        let destination = fixture._directory.path().join("backups");
        fs::create_dir(&destination).unwrap();
        let report = backup_to(&fixture.root, &destination, &CancelToken::standalone()).unwrap();

        let stray = Path::new(&report.backup_path)
            .join(EXTERNAL_DIRECTORY)
            .join(&artwork_id)
            .join("notes.txt");
        fs::write(&stray, b"stray").unwrap();

        let error = verify_backup_bundle(
            Path::new(&report.backup_path),
            &CancelToken::standalone(),
            BackupVerificationMode::Full,
            |_, _| {},
        )
        .unwrap_err();
        assert!(error.contains_key(crate::i18n::keys::errors::backup::repository_backup::verify_backup_bundle::EXTERNAL_ARTWORK_UNEXPECTED_ENTRIES), "{error}");
    }

    fn read_manifest(bundle: &Path) -> RepositoryBackupManifest {
        let text = fs::read_to_string(bundle.join(MANIFEST_NAME)).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn backup_copy_reopens_and_scrubs_after_source_is_removed() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let destination = directory.path().join("backups");
        let source = directory.path().join("artwork.bin");
        fs::create_dir(&destination).unwrap();
        File::create(&source)
            .unwrap()
            .write_all(&vec![b'A'; 96 * 1024])
            .unwrap();
        library::initialize(&root).unwrap();
        let artwork =
            library::create_artwork(&root, None, "Artwork", "Main", &source, false).unwrap();
        run_backup(
            &root,
            &artwork.artwork_id,
            &artwork.branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            crate::backup::chunk_file::ChunkWriteOptions::V1,
        )
        .unwrap();
        fs::write(&source, vec![b'B'; 96 * 1024]).unwrap();
        run_backup(
            &root,
            &artwork.artwork_id,
            &artwork.branch_id,
            "Second",
            "manual",
            &CancelToken::standalone(),
            crate::backup::chunk_file::ChunkWriteOptions::V1,
        )
        .unwrap();

        let report = backup_to(&root, &destination, &CancelToken::standalone()).unwrap();
        let restored = PathBuf::from(&report.repository_path);
        assert_eq!(report.history_nodes, 2);
        assert!(report.file_count >= 3);
        verify_backup_bundle(
            Path::new(&report.backup_path),
            &CancelToken::standalone(),
            BackupVerificationMode::Full,
            |_, _| {},
        )
        .unwrap();

        fs::remove_dir_all(&root).unwrap();
        library::open_existing(&restored).unwrap();
        assert_eq!(
            restore::scrub_history(&restored, &CancelToken::standalone(), |_, _| {}).unwrap(),
            2
        );
        assert_eq!(
            history::list(&crate::storage::ArtworkHandle::for_test(
                &restored,
                &artwork.artwork_id,
            ))
            .unwrap()
            .nodes
            .len(),
            2
        );
    }

    #[test]
    fn v6_backup_scrubs_each_artwork_once_and_reports_monotonic_progress() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let destination = directory.path().join("backups");
        fs::create_dir(&destination).unwrap();
        library::initialize(&root).unwrap();

        for name in ["First", "Second"] {
            let source = directory.path().join(format!("{name}.bin"));
            File::create(&source)
                .unwrap()
                .write_all(&vec![name.as_bytes()[0]; 96 * 1024])
                .unwrap();
            let artwork =
                library::create_artwork(&root, None, name, "Main", &source, false).unwrap();
            run_backup(
                &root,
                &artwork.artwork_id,
                &artwork.branch_id,
                "Initial",
                "manual",
                &CancelToken::standalone(),
                crate::backup::chunk_file::ChunkWriteOptions::V1,
            )
            .unwrap();
        }

        let progress = std::sync::Mutex::new(Vec::new());
        let report = create_repository_backup(
            &root,
            &destination,
            &CancelToken::standalone(),
            &RepositoryScrubProvider,
            BackupVerificationMode::Sample,
            &RepositoryBackupOptions::default(),
            |key, current, total| progress.lock().unwrap().push((key, current, total)),
        )
        .unwrap();

        assert_eq!(report.history_nodes, 2);
        let progress = progress.lock().unwrap();
        assert!(progress.iter().all(|(_, _, total)| *total == 1000));
        assert!(progress.windows(2).all(|pair| pair[0].1 <= pair[1].1));
        assert!(progress
            .iter()
            .any(|(key, _, _)| *key == keys::progress::verify::HISTORY_CHAIN));
        assert!(progress
            .iter()
            .any(|(key, _, _)| *key == keys::progress::backup::WRITING_MANIFEST));
        assert_eq!(progress.last().map(|(_, current, _)| *current), Some(1000));
    }

    #[test]
    fn destination_inside_repository_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        library::initialize(&root).unwrap();
        let destination = root.join("backups");
        fs::create_dir(&destination).unwrap();

        let error = backup_to(&root, &destination, &CancelToken::standalone()).unwrap_err();

        assert!(
            error.contains_key(crate::i18n::keys::errors::storage::validate_branch_source_path::PATH_INSIDE_REPOSITORY),
            "{error}"
        );
    }

    #[test]
    fn runtime_lock_artifacts_are_not_copied_into_the_backup() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let destination = directory.path().join("backups");
        library::initialize(&root).unwrap();
        fs::create_dir(&destination).unwrap();
        fs::write(root.join(repository_lock::LOCK_FILE_NAME), b"lock").unwrap();
        fs::write(
            root.join(format!("{}-journal", repository_lock::LOCK_FILE_NAME)),
            b"journal",
        )
        .unwrap();
        fs::write(root.join(repository_lock::OWNER_FILE_NAME), b"owner").unwrap();

        let report = backup_to(&root, &destination, &CancelToken::standalone()).unwrap();
        let restored = PathBuf::from(&report.repository_path);
        assert!(!restored.join(repository_lock::LOCK_FILE_NAME).exists());
        assert!(!restored
            .join(format!("{}-journal", repository_lock::LOCK_FILE_NAME))
            .exists());
        assert!(!restored.join(repository_lock::OWNER_FILE_NAME).exists());
        verify_backup_bundle(
            Path::new(&report.backup_path),
            &CancelToken::standalone(),
            BackupVerificationMode::Sample,
            |_, _| {},
        )
        .unwrap();
    }

    #[test]
    fn cancellation_removes_the_staging_directory() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let destination = directory.path().join("backups");
        library::initialize(&root).unwrap();
        fs::create_dir(&destination).unwrap();

        let cancellation_checks = std::sync::Arc::new(AtomicUsize::new(0));
        let cancel = CancelToken::with_source({
            let cancellation_checks = cancellation_checks.clone();
            move || cancellation_checks.fetch_add(1, Ordering::SeqCst) >= 2
        });
        let error = backup_to(&root, &destination, &cancel).unwrap_err();

        assert!(error.contains_key(crate::i18n::keys::errors::backup::repository_backup::create_repository_backup::TEMPORARY_BACKUP_CLEANED_UP), "{error}");
        assert!(
            error
                .to_string()
                .contains(&UiText::keyed(keys::progress::backup::TEMP_CLEANED).to_string()),
            "{error}"
        );
        assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
    }

    #[test]
    fn manifest_verification_detects_a_replaced_backup_file() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let destination = directory.path().join("backups");
        library::initialize(&root).unwrap();
        fs::create_dir(&destination).unwrap();
        let report = backup_to(&root, &destination, &CancelToken::standalone()).unwrap();
        let bundle = PathBuf::from(report.backup_path);

        fs::write(
            bundle
                .join(REPOSITORY_DIRECTORY)
                .join(storage::DATABASE_NAME),
            b"replaced database",
        )
        .unwrap();
        let error = verify_backup_bundle(
            &bundle,
            &CancelToken::standalone(),
            BackupVerificationMode::Full,
            |_, _| {},
        )
        .unwrap_err();

        assert!(error.contains_key(crate::i18n::keys::errors::backup::repository_backup::verify_backup_bundle::BACKUP_FILE_VERIFICATION_FAILED), "{error}");
    }

    /// 清单记的文件总数是界面显示的值；只判“不小于”会让偏大的损坏或被篡改计数
    /// 通过复核。这里把总数改大 1，复核必须失败。
    #[test]
    fn manifest_verification_rejects_an_inflated_file_count() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let destination = directory.path().join("backups");
        library::initialize(&root).unwrap();
        fs::create_dir(&destination).unwrap();
        let report = backup_to(&root, &destination, &CancelToken::standalone()).unwrap();
        let bundle = PathBuf::from(report.backup_path);

        let manifest_path = bundle.join(MANIFEST_NAME);
        let mut manifest: RepositoryBackupManifest =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        manifest.file_count += 1;
        fs::write(
            &manifest_path,
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let error = verify_backup_bundle(
            &bundle,
            &CancelToken::standalone(),
            BackupVerificationMode::Full,
            |_, _| {},
        )
        .unwrap_err();

        assert!(error.contains_key(crate::i18n::keys::errors::backup::repository_backup::verify_backup_bundle::FILE_COUNT_MISMATCH), "{error}");
    }

    fn staging_directory(parent: &Path) -> PathBuf {
        parent.join(format!(
            "{STAGING_PREFIX}{}{STAGING_SUFFIX}",
            uuid::Uuid::new_v4().simple()
        ))
    }

    #[test]
    fn stale_staging_directories_are_reclaimed() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("backups");
        fs::create_dir(&destination).unwrap();
        let stale = staging_directory(&destination);
        fs::create_dir(&stale).unwrap();
        fs::write(stale.join("payload.bin"), b"leftover").unwrap();
        // 命名不匹配的目录、以及名字像暂存目录的普通文件，都不在清扫范围内。
        let unrelated = destination.join("Lilith-Artworks-backup-1-abcdef12");
        fs::create_dir(&unrelated).unwrap();
        let impostor = destination.join(format!(
            "{STAGING_PREFIX}{}{STAGING_SUFFIX}",
            "f".repeat(STAGING_ID_HEX_LEN)
        ));
        fs::write(&impostor, b"not a directory").unwrap();

        // 把「当前时间」推到宽限期之后，使刚创建的暂存目录被判定为过期残留。
        let now_ms = storage::now_ms().unwrap();
        let sweep =
            sweep_stale_staging_directories(&destination, now_ms + STAGING_GRACE_MS + 60_000);

        assert_eq!(sweep.reclaimed, 1);
        assert_eq!(sweep.failed, 0);
        assert!(!stale.exists(), "过期残留暂存目录必须被回收");
        assert!(unrelated.exists(), "命名不匹配的目录不能被删除");
        assert!(impostor.exists(), "同名文件不能被删除");
    }

    #[test]
    fn recent_staging_directories_survive_the_grace_period() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("backups");
        fs::create_dir(&destination).unwrap();
        let recent = staging_directory(&destination);
        fs::create_dir(&recent).unwrap();

        let sweep = sweep_stale_staging_directories(&destination, storage::now_ms().unwrap());

        assert_eq!(sweep.reclaimed, 0);
        assert_eq!(sweep.failed, 0);
        assert!(recent.exists(), "宽限期内的暂存目录必须保留");
    }

    #[test]
    fn backup_publishes_and_keeps_a_recent_staging_directory() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let destination = directory.path().join("backups");
        library::initialize(&root).unwrap();
        fs::create_dir(&destination).unwrap();
        // 模拟另一次仍在进行的灾备：宽限期内的暂存目录不能被本次备份清扫掉。
        let recent = staging_directory(&destination);
        fs::create_dir(&recent).unwrap();

        let report = backup_to(&root, &destination, &CancelToken::standalone()).unwrap();

        assert_eq!(report.reclaimed_staging_directories, 0);
        assert_eq!(report.failed_staging_directories, 0);
        assert!(recent.exists(), "本次备份不得删除宽限期内的暂存目录");
        let bundle = PathBuf::from(&report.backup_path);
        assert!(bundle.is_dir(), "本次备份必须正常发布");
        verify_backup_bundle(
            &bundle,
            &CancelToken::standalone(),
            BackupVerificationMode::Sample,
            |_, _| {},
        )
        .unwrap();
    }

    #[test]
    fn sample_verification_skips_middle_bytes_but_full_verification_catches_them() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let destination = directory.path().join("backups");
        let source = directory.path().join("artwork.bin");
        fs::create_dir(&destination).unwrap();
        // 伪随机内容避免快照被压缩到小于两个采样宽度。
        let payload = (0..512 * 1024)
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        fs::write(&source, &payload).unwrap();
        library::initialize(&root).unwrap();
        let artwork =
            library::create_artwork(&root, None, "Artwork", "Main", &source, false).unwrap();
        run_backup(
            &root,
            &artwork.artwork_id,
            &artwork.branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            crate::backup::chunk_file::ChunkWriteOptions::V1,
        )
        .unwrap();

        let report = backup_to(&root, &destination, &CancelToken::standalone()).unwrap();
        let bundle = PathBuf::from(&report.backup_path);
        let manifest: RepositoryBackupManifest =
            serde_json::from_slice(&fs::read(bundle.join(MANIFEST_NAME)).unwrap()).unwrap();
        assert_eq!(manifest.format_version, BACKUP_FORMAT_VERSION);
        assert!(manifest
            .files
            .iter()
            .all(|file| file.sample_sha256.len() == 64));
        let entry = manifest
            .files
            .iter()
            .find(|file| {
                file.bytes > digest::SAMPLE_BYTES * 2 && file.path != storage::DATABASE_NAME
            })
            .expect("快照文件应大于两个采样宽度");
        let path = storage::resolve_path(&bundle.join(REPOSITORY_DIRECTORY), &entry.path).unwrap();

        // 只改中段字节：抽样复核（首尾 64 KiB）不会发现，全量复核必须发现。
        let mut bytes = fs::read(&path).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xff;
        fs::write(&path, &bytes).unwrap();
        verify_backup_bundle(
            &bundle,
            &CancelToken::standalone(),
            BackupVerificationMode::Sample,
            |_, _| {},
        )
        .unwrap();
        let error = verify_backup_bundle(
            &bundle,
            &CancelToken::standalone(),
            BackupVerificationMode::Full,
            |_, _| {},
        )
        .unwrap_err();
        assert!(error.contains_key(crate::i18n::keys::errors::backup::repository_backup::verify_backup_bundle::BACKUP_FILE_VERIFICATION_FAILED), "{error}");

        // 改首字节：抽样复核必须发现。
        bytes[0] ^= 0xff;
        fs::write(&path, &bytes).unwrap();
        let error = verify_backup_bundle(
            &bundle,
            &CancelToken::standalone(),
            BackupVerificationMode::Sample,
            |_, _| {},
        )
        .unwrap_err();
        assert!(error.contains_key(crate::i18n::keys::errors::backup::repository_backup::verify_backup_bundle::BACKUP_FILE_VERIFICATION_FAILED), "{error}");
    }

    struct MockIntegrityProvider;

    impl RepositoryIntegrityProvider for MockIntegrityProvider {
        fn verify_repository(
            &self,
            _root: &Path,
            _cancel: &CancelToken,
            progress: &mut dyn FnMut(UiKey, u64, u64),
        ) -> Result<crate::contracts::BackupIntegrityReport, AppError> {
            progress(keys::progress::backup::PREPARING, 1, 1);
            Ok(crate::contracts::BackupIntegrityReport {
                history_nodes: 7,
                final_artifacts: 3,
                certification_records: 5,
            })
        }
    }

    #[test]
    fn integrity_counts_come_from_the_injected_provider() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let destination = directory.path().join("backups");
        library::initialize(&root).unwrap();
        fs::create_dir(&destination).unwrap();

        let report = create_repository_backup(
            &root,
            &destination,
            &CancelToken::standalone(),
            &MockIntegrityProvider,
            BackupVerificationMode::Sample,
            &RepositoryBackupOptions::default(),
            |_, _, _| {},
        )
        .unwrap();

        assert_eq!(report.history_nodes, 7);
        assert_eq!(report.final_artifacts, 3);
        assert_eq!(report.certification_records, 5);
    }

    #[test]
    fn records_and_reads_the_latest_repository_backup_run() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        library::initialize(&root).unwrap();

        assert!(last_repository_backup_run(&root).unwrap().is_none());

        let report = |name: &str, file_count: u64| RepositoryBackupReport {
            backup_path: format!("{name}/backup"),
            repository_path: format!("{name}/backup/repository"),
            file_count,
            total_bytes: file_count * 10,
            history_nodes: 3,
            final_artifacts: 2,
            certification_records: 1,
            external_included_artworks: 0,
            external_excluded_artworks: 0,
            external_bytes: 0,
            reclaimed_staging_directories: 0,
            failed_staging_directories: 0,
        };
        record_repository_backup_run(&root, &report("first", 4)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        record_repository_backup_run(&root, &report("second", 9)).unwrap();

        let latest = last_repository_backup_run(&root).unwrap().unwrap();
        assert_eq!(latest.backup_path, "second/backup");
        assert_eq!(latest.repository_path, "second/backup/repository");
        assert_eq!(latest.file_count, 9);
        assert_eq!(latest.total_bytes, 90);
        assert_eq!(latest.history_nodes, 3);
        assert_eq!(latest.final_artifacts, 2);
        assert_eq!(latest.certification_records, 1);
        assert!(latest.created_ms > 0);
    }

    #[test]
    fn split_repository_backup_copies_every_database_and_excludes_upgrade_residue() {
        let directory = tempfile::tempdir().unwrap();
        let fixture = crate::library::test_support::SplitFixture::new();
        fs::create_dir_all(fixture.root.join(".upgrade").join("batch")).unwrap();
        fs::write(
            fixture
                .root
                .join(".upgrade")
                .join("batch")
                .join("old-root.sqlite3"),
            b"old root",
        )
        .unwrap();

        let destination = directory.path().join("backups");
        fs::create_dir(&destination).unwrap();
        let report = backup_to(&fixture.root, &destination, &CancelToken::standalone()).unwrap();
        let restored = PathBuf::from(&report.repository_path);

        assert!(restored.join(storage::DATABASE_NAME).is_file());
        assert!(restored
            .join("artworks")
            .join(&fixture.artwork_id)
            .join(storage::ARTWORK_DATABASE_NAME)
            .is_file());
        assert!(
            !restored.join(".upgrade").exists(),
            "升级暂存不得进入灾备副本"
        );
        verify_backup_bundle(
            Path::new(&report.backup_path),
            &CancelToken::standalone(),
            BackupVerificationMode::Sample,
            |_, _| {},
        )
        .unwrap();
        crate::library::validate_v7_repository(&restored).unwrap();
    }
}
