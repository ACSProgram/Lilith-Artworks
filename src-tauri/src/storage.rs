use std::{
    collections::HashMap,
    fs::{self, File},
    path::{Component, Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use uuid::Uuid;

use crate::error::{keys, AppError};
use crate::i18n::{UiKey, UiText};
use crate::platform::path::{
    display_path, equivalence_key, path_namespace, source_path_key, storage_root_key, PathNamespace,
};

pub(crate) const DATABASE_NAME: &str = "lilith-artworks.sqlite3";
/// v7 起每个作品一个数据库，位于 `<作品根>/artwork.sqlite3`，
/// 与该作品的分块、成品、认证副本和画板 DDS 同目录。
pub(crate) const ARTWORK_DATABASE_NAME: &str = "artwork.sqlite3";
/// 每作品一库的仓库版本。v6 及更早是单库仓库，作品级数据仍留在根库。
///
/// 与 `library::schema::v7::V7_SCHEMA_VERSION` 必须相等；`v7.rs` 的测试断言两者一致，
/// 这里不反向导入 schema，避免存储层依赖领域建表模块。
pub(crate) const SPLIT_SCHEMA_VERSION: i64 = 7;

/// 作品根下的受管目录（唯一一处定义）。
///
/// 受管条目 = 作品库主文件 + 这些目录 + 作品库 sidecar。清理队列的目录条目只
/// 接受这里的目录：受管文件（`artwork.sqlite3` 与 sidecar）不能当成目录登记。
pub(crate) const ARTWORK_MANAGED_DIRECTORIES: [&str; 5] =
    ["snapshots", "deltas", "temp", "artifacts", "boards"];

/// 作品根下的受管条目：作品库主文件 + [`ARTWORK_MANAGED_DIRECTORIES`]。
///
/// 扫描、清理、空间统计与备份共读这份清单；作品根下其它一切不是作品数据，不读、
/// 不报、不删、不进备份。清单按「主文件 + 目录表」拼出来，不另抄一份：新增受管
/// 目录只改上面那一处。作品库的 sidecar 见 [`ARTWORK_DATABASE_SIDECARS`]。
pub(crate) fn managed_artwork_entries() -> impl Iterator<Item = &'static str> {
    std::iter::once(ARTWORK_DATABASE_NAME).chain(ARTWORK_MANAGED_DIRECTORIES)
}

/// 作品库主文件的 SQLite sidecar：与主文件同源，同进受管判定、占用统计、清理与
/// 备份跳过口径。
///
/// `-journal` 也在这里：WAL 模式正常关闭不留它，但强杀、断电或切换 journal mode
/// 之前崩溃会留下。它属于主文件的残留而不是“孤儿文件”——清理时随主文件一起删，
/// 否则删完受管条目目录仍判非空、条目却已出队，文件再没有清理动作。
pub(crate) const ARTWORK_DATABASE_SIDECARS: [&str; 3] = [
    "artwork.sqlite3-wal",
    "artwork.sqlite3-shm",
    "artwork.sqlite3-journal",
];

/// 判空与导入时忽略的系统文件。
///
/// 目录“有没有内容”与导出作品文件夹前的空目录判定共用这一份清单：资源管理器与
/// Finder 会自己写这些文件，把它们当成用户数据会让“空文件夹”永远判不空。
pub(crate) const IGNORED_SYSTEM_FILES: [&str; 3] = ["desktop.ini", "thumbs.db", ".ds_store"];

/// 名字是否属于作品根下的受管条目（含作品库 sidecar）。
pub(crate) fn is_managed_artwork_entry(name: &str) -> bool {
    name == ARTWORK_DATABASE_NAME
        || ARTWORK_MANAGED_DIRECTORIES.contains(&name)
        || ARTWORK_DATABASE_SIDECARS.contains(&name)
}

/// 名字是否是作品根下的受管目录，不含作品库主文件与 sidecar。
///
/// 目录型清理条目用它登记：受管文件走文件条目，执行端才能按文件删除。
pub(crate) fn is_managed_artwork_directory(name: &str) -> bool {
    ARTWORK_MANAGED_DIRECTORIES.contains(&name)
}

/// 名字是否是判空时忽略的系统文件（大小写不敏感）。
pub(crate) fn is_ignored_system_file(name: &str) -> bool {
    IGNORED_SYSTEM_FILES
        .iter()
        .any(|ignored| name.eq_ignore_ascii_case(ignored))
}

/// 作品根下受管条目的实际占用。
///
/// 只统计 §受管条目里的六项（含作品库 sidecar），不读取文件内容；作品根下的其它
/// 条目只计数、不算字节——它们不是作品数据，清理与备份都不碰。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ManagedUsage {
    pub(crate) bytes: u64,
    pub(crate) files: u64,
    /// 作品根下不属于受管条目的顶层条目数（不含系统文件）。
    pub(crate) other_entries: u64,
}

/// 统计一个作品根的受管占用；作品根不可读时返回 `None`。
///
/// 逐层遍历受管目录、跳过符号链接（含 junction），单个条目读不到只跳过不失败：这是给
/// 界面显示「这个作品占多少」用的，不该因为一个没有权限的子目录让整页报错。
pub(crate) fn managed_usage(artwork_root: &Path) -> Option<ManagedUsage> {
    let entries = fs::read_dir(artwork_root).ok()?;
    let mut usage = ManagedUsage::default();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            usage.other_entries = usage.other_entries.saturating_add(1);
            continue;
        };
        if is_ignored_system_file(name) {
            continue;
        }
        // 作品级锁库与侧车是本应用的运行时文件，不是用户内容：不计入“非作品
        // 条目”，也不进备份、不参与垃圾扫描。
        if crate::repository_lock::is_artwork_runtime_artifact(name) {
            continue;
        }
        if !is_managed_artwork_entry(name) {
            usage.other_entries = usage.other_entries.saturating_add(1);
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        // 指向别处的条目不属于这个作品：`symlink_metadata` 不跟随，junction 与符号
        // 链接一样在这里被跳过，目标目录里的文件不会算进“这个作品占多少”。
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            accumulate_managed_directory(&entry.path(), &mut usage);
        } else if metadata.is_file() {
            usage.files = usage.files.saturating_add(1);
            usage.bytes = usage.bytes.saturating_add(metadata.len());
        }
    }
    Some(usage)
}

fn accumulate_managed_directory(directory: &Path, usage: &mut ManagedUsage) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            accumulate_managed_directory(&entry.path(), usage);
        } else if metadata.is_file() {
            usage.files = usage.files.saturating_add(1);
            usage.bytes = usage.bytes.saturating_add(metadata.len());
        }
    }
}

/// 作品根下参与备份/搬迁的受管文件（绝对路径，已排序）。
///
/// 只走除 `temp/` 外的受管条目，`.tmp*`、预览文件、作品库 sidecar 一律跳过：
/// 这些是暂存或运行时产物，不属于要带走的作品数据。符号链接直接拒绝——复制与
/// 备份都不跟随链接，留着会让副本与源不一致（目标可能根本不在这个作品根里）。
///
/// junction 不需要单独判定：它是 name-surrogate 重解析点，Rust 的
/// `FileType::is_symlink()` 对它同样为真，`symlink_metadata` 也不跟随它。
pub(crate) fn managed_payload_files(artwork_root: &Path) -> Result<Vec<PathBuf>, AppError> {
    let database = artwork_root.join(ARTWORK_DATABASE_NAME);
    let metadata = fs::symlink_metadata(&database).map_err(|error| {
        AppError::io(keys::errors::storage::MANAGED_PAYLOAD_FILES).with_param("error", error)
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(AppError::internal(
            keys::errors::storage::managed_payload_files::DATABASE_NOT_A_FILE,
        )
        .with_param("path", display_path(&database)));
    }
    let mut files = Vec::new();
    // 只走目录型条目，跳过写入过程的暂存目录 `temp/`。
    for name in ARTWORK_MANAGED_DIRECTORIES {
        if name == "temp" {
            continue;
        }
        let path = artwork_root.join(name);
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            return Err(AppError::internal(
                keys::errors::storage::managed_payload_files::UNSUPPORTED_SYMBOLIC_LINK,
            )
            .with_param("path", display_path(&path)));
        }
        if metadata.is_dir() {
            collect_managed_files(&path, &mut files)?;
        }
    }
    files.push(database);
    files.sort();
    Ok(files)
}

fn collect_managed_files(directory: &Path, files: &mut Vec<PathBuf>) -> Result<(), AppError> {
    let mut entries = fs::read_dir(directory)
        .map_err(|error| {
            AppError::io(keys::errors::cleanup::COLLECT_SCAN_FILES).with_param("error", error)
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            AppError::io(keys::errors::cleanup::collect_scan_files::READ_ARTWORK_ENTRY_FAILED)
                .with_param("error", error)
        })?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            AppError::io(keys::errors::storage::COLLECT_MANAGED_FILES).with_param("error", error)
        })?;
        if metadata.file_type().is_symlink() {
            return Err(AppError::internal(
                keys::errors::storage::managed_payload_files::UNSUPPORTED_SYMBOLIC_LINK,
            )
            .with_param("path", display_path(&path)));
        }
        if metadata.is_dir() {
            let name = path.file_name().and_then(|name| name.to_str());
            if name == Some("temp") {
                continue;
            }
            collect_managed_files(&path, files)?;
        } else if metadata.is_file() {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if !name.starts_with(".tmp")
                && !name.starts_with("authenticity-preview-")
                && !is_database_sidecar_name(name)
            {
                files.push(path);
            }
        }
    }
    Ok(())
}

fn is_database_sidecar_name(name: &str) -> bool {
    ARTWORK_DATABASE_SIDECARS.contains(&name)
}

/// 目录是否为空：忽略系统文件与作品级锁的运行时文件，除此之外任何条目（含空子目录）
/// 都算非空。
///
/// 删除顺序承诺的是“空了才删文件夹”：先把受管条目删干净，再用这条判定决定要不要
/// 移除目录本身。作品锁库只是本应用的运行时产物，留在已清理干净的作品根里不该让
/// 文件夹永远判不空；清理执行时会把它们一并删掉。非 UTF-8 名字按“有内容”处理，
/// 宁可保留目录。
pub(crate) fn directory_is_empty_ignoring_system_files(directory: &Path) -> Result<bool, AppError> {
    let entries = fs::read_dir(directory).map_err(|error| {
        AppError::io(keys::errors::storage::DIRECTORY_IS_EMPTY_IGNORING_SYSTEM_FILES)
            .with_param("path", display_path(directory))
            .with_param("error", error)
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            AppError::io(keys::errors::storage::directory_is_empty_ignoring_system_files::READ_FOLDER_CONTENTS_FAILED)
                .with_param("error", error)
        })?;
        let name = entry.file_name();
        match name.to_str() {
            Some(name)
                if is_ignored_system_file(name)
                    || crate::repository_lock::is_artwork_runtime_artifact(name) =>
            {
                continue;
            }
            _ => return Ok(false),
        }
    }
    Ok(true)
}

pub(crate) fn database_path(root: &Path) -> PathBuf {
    root.join(DATABASE_NAME)
}

/// 库内作品的固定位置：`<仓库>/artworks/<id>/`。
///
/// 只表达布局，不做 `storage_root` 解析；需要作品真实位置时用
/// [`artwork_directory`] 或 [`ArtworkHandle`]。
fn internal_artwork_directory(root: &Path, artwork_id: &str) -> PathBuf {
    root.join("artworks").join(artwork_id)
}

/// 作品根：库内是 `artworks/<id>/`，外置是根库 `artworks.storage_root` 记录的绝对路径。
///
/// 判据只有 `storage_root` 是否为 `NULL`，不根据目录是否存在去猜。
pub(crate) fn artwork_directory(root: &Path, artwork_id: &str) -> Result<PathBuf, AppError> {
    let storage_root = with_artwork_roots(root, |session| session.roots.get(artwork_id).cloned())?;
    Ok(match storage_root {
        Some(Some(storage_root)) => PathBuf::from(storage_root),
        // 作品不在根库里（v6 单库或调用方给了错误的 ID）：仍按库内布局拼路径，
        // 由后续打开/校验给出明确失败，不在这里把它变成“外置”。
        Some(None) | None => internal_artwork_directory(root, artwork_id),
    })
}

pub(crate) fn artwork_database_path(root: &Path, artwork_id: &str) -> Result<PathBuf, AppError> {
    Ok(artwork_directory(root, artwork_id)?.join(ARTWORK_DATABASE_NAME))
}

/// 全部作品的「ID + 物理根」，按作品 ID 排序。
///
/// 库内作品仍来自 `artworks/<id>/`；外置作品来自根库 `storage_root`。两种来源合并成
/// 一个列表，作品 `temp/` 清扫与垃圾扫描不再各自判断来源。v6 单库没有 `storage_root`，
/// 直接枚举 `artworks/` 下的目录，ID 取目录名。
pub(crate) fn artwork_root_entries(root: &Path) -> Result<Vec<(String, PathBuf)>, AppError> {
    let mut entries = with_artwork_roots(root, |session| {
        if session.schema_version == SPLIT_SCHEMA_VERSION {
            session
                .roots
                .iter()
                .map(|(artwork_id, storage_root)| {
                    let path = match storage_root {
                        Some(value) => PathBuf::from(value),
                        None => internal_artwork_directory(root, artwork_id),
                    };
                    (artwork_id.clone(), path)
                })
                .collect::<Vec<_>>()
        } else {
            internal_artwork_root_entries(root)
        }
    })?;
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(entries)
}

/// v6 单库：作品目录仍是 `artworks/<id>/`，没有 `storage_root` 可读。
fn internal_artwork_root_entries(root: &Path) -> Vec<(String, PathBuf)> {
    let artworks = root.join("artworks");
    let Ok(entries) = fs::read_dir(&artworks) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()
                .map(|name| (name.to_owned(), entry.path()))
        })
        .collect()
}

/// 仓库会话内的 `id → storage_root` 映射。
///
/// 每次解析都查根库会让开库与路径拼装多一次往返；这里按仓库缓存一份，写
/// `storage_root` 的动作负责失效（[`invalidate_artwork_roots`]），切换或重新打开
/// 仓库时整体失效（[`reset_artwork_root_cache`]）。缓存只保存位置，不保存可用性：
/// 盘插拔是外部事实，缓存里写“丢失”会立刻变成谎言。
struct ArtworkRootSession {
    repository: String,
    schema_version: i64,
    roots: HashMap<String, Option<String>>,
}

static ARTWORK_ROOTS: OnceLock<Mutex<Option<ArtworkRootSession>>> = OnceLock::new();

fn artwork_root_cache() -> &'static Mutex<Option<ArtworkRootSession>> {
    ARTWORK_ROOTS.get_or_init(|| Mutex::new(None))
}

fn lock_artwork_root_cache() -> std::sync::MutexGuard<'static, Option<ArtworkRootSession>> {
    artwork_root_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn load_artwork_root_session(
    root: &Path,
    repository: String,
) -> Result<ArtworkRootSession, AppError> {
    let connection = open_repository(root)?;
    let schema_version: i64 = connection
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM repository_meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .map_err(database_error)?;
    let mut roots = HashMap::new();
    if schema_version == SPLIT_SCHEMA_VERSION {
        let mut statement = connection
            .prepare("SELECT id, storage_root FROM artworks")
            .map_err(database_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .map_err(database_error)?;
        for row in rows {
            let (artwork_id, storage_root) = row.map_err(database_error)?;
            roots.insert(artwork_id, storage_root);
        }
    }
    Ok(ArtworkRootSession {
        repository,
        schema_version,
        roots,
    })
}

/// 在仓库会话缓存上执行一次只读查询；仓库不匹配时重新载入。
fn with_artwork_roots<T>(
    root: &Path,
    read: impl FnOnce(&ArtworkRootSession) -> T,
) -> Result<T, AppError> {
    let repository = equivalence_key(display_path(root).trim_end_matches(['\\', '/']));
    let mut cache = lock_artwork_root_cache();
    let needs_load = cache
        .as_ref()
        .is_none_or(|session| session.repository != repository);
    if needs_load {
        *cache = Some(load_artwork_root_session(root, repository)?);
    }
    Ok(read(cache.as_ref().expect("session was just loaded")))
}

/// 失效某个仓库的作品根缓存。写入或删除 `artworks.storage_root` 之后必须调用。
pub(crate) fn invalidate_artwork_roots(root: &Path) {
    let repository = equivalence_key(display_path(root).trim_end_matches(['\\', '/']));
    let mut cache = lock_artwork_root_cache();
    if cache
        .as_ref()
        .is_some_and(|session| session.repository == repository)
    {
        *cache = None;
    }
}

/// 整体失效：切换或重新打开仓库、升级提交后调用。
pub(crate) fn reset_artwork_root_cache() {
    *lock_artwork_root_cache() = None;
}

/// 把作品内的物理路径拼回逻辑路径 `artworks/<id>/...`。
///
/// 存进数据库的字符串与库内作品完全一致：换解析基准只影响读写时刻，数据零迁移。
pub(crate) fn logical_path_in_artwork(
    artwork_root: &Path,
    artwork_id: &str,
    physical: &Path,
) -> Result<String, AppError> {
    let relative = physical.strip_prefix(artwork_root).map_err(|_| {
        AppError::internal(keys::errors::storage::LOGICAL_PATH_IN_ARTWORK)
            .with_param("path", display_path(physical))
            .with_param("artworkId", artwork_id)
    })?;
    let relative = relative.to_string_lossy().replace('\\', "/");
    if relative.is_empty() {
        return Ok(format!("artworks/{artwork_id}"));
    }
    Ok(format!("artworks/{artwork_id}/{relative}"))
}

/// 把逻辑路径 `artworks/<id>/<rest>` 解析到物理作品根，并确认它确实属于该作品。
///
/// 纯字符串映射，不触碰文件。作品自己的分支工作文件是绝对路径、不经这里。
pub(crate) fn resolve_artwork_logical_path(
    artwork_root: &Path,
    artwork_id: &str,
    logical: &str,
) -> Result<PathBuf, AppError> {
    validate_repository_relative_path(logical)?;
    let prefix = format!("artworks/{artwork_id}");
    let rest = if logical == prefix {
        ""
    } else {
        logical.strip_prefix(&format!("{prefix}/")).ok_or_else(|| {
            AppError::internal(keys::errors::storage::RESOLVE_ARTWORK_LOGICAL_PATH)
                .with_param("logical", logical)
                .with_param("artworkId", artwork_id)
        })?
    };
    if rest.is_empty() {
        return Ok(artwork_root.to_path_buf());
    }
    Ok(artwork_root.join(rest))
}

/// 清理的边界：逻辑路径必须落在作品的受管条目之内，再映射到物理作品根。
///
/// 这条挡住“记录被改坏后按任意路径删除”。边界只画一次，边界内部不再按目录加
/// 例外——五个目录与作品库共用同一套受管判定。
pub(crate) fn resolve_managed_artwork_path(
    artwork_root: &Path,
    artwork_id: &str,
    logical: &str,
) -> Result<PathBuf, AppError> {
    let prefix = format!("artworks/{artwork_id}/");
    let rest = logical.strip_prefix(&prefix).ok_or_else(|| {
        AppError::invalid_input(keys::errors::storage::RESOLVE_MANAGED_ARTWORK_PATH)
    })?;
    let first = rest.split('/').next().unwrap_or_default();
    if !is_managed_artwork_entry(first) {
        return Err(AppError::invalid_input(
            keys::errors::storage::resolve_managed_artwork_path::CLEANUP_PATH_OUTSIDE_MANAGED,
        ));
    }
    let path = resolve_artwork_logical_path(artwork_root, artwork_id, logical)?;
    if let Ok(root) = artwork_root.canonicalize() {
        if let Ok(canonical) = path.canonicalize() {
            if canonical != root && !canonical.starts_with(&root) {
                return Err(AppError::internal(
                    keys::errors::storage::resolve_managed_artwork_path::CLEANUP_PATH_ESCAPES_ARTWORK,
                ));
            }
        }
    }
    Ok(path)
}

/// 作品根是否同时具备目录与作品库文件。只做 `stat`，不打开作品库。
///
/// 这是“离线”的统一判据：作品根或作品库不在都算不可达，不能被备份选中、
/// 也不该进批量重新定位的在线列表。需要把“不存在”与“读不到”分开的调用方（作品根
/// 锁）用 [`probe_artwork_root`]，不要在这里判断再猜原因。
pub(crate) fn artwork_root_has_database(artwork_root: &Path) -> bool {
    probe_artwork_root(artwork_root).is_ok()
}

/// 作品根可达性的三态探针：把「不存在」与「读不到」分开。
///
/// [`artwork_root_has_database`] 只回答布尔值，而 `Path::is_dir` / `Path::is_file`
/// 把所有 `io::Error`（含 `PermissionDenied`）折叠成 `false`——需要区分的地方因此
/// 只能把「没有访问权限」报成「离线」。`Ok(())` 表示目录与作品库都在；`Err` 里
/// [`artwork_root_unreachable`] 为真的才是离线，其余错误保留原始语义（权限问题由
/// 调用方按读取失败回报）。
pub(crate) fn probe_artwork_root(artwork_root: &Path) -> Result<(), std::io::Error> {
    probe_artwork_directory(artwork_root)?;
    let database = artwork_root.join(ARTWORK_DATABASE_NAME);
    // 跟随链接取属性：作品根或作品库本身是指到别处的链接时，原来的 `is_dir` /
    // `is_file` 也是跟随的，可达口径不能因为这次区分错误类别而收紧。
    let metadata = fs::metadata(&database)?;
    if !metadata.is_file() {
        return Err(probe_unreachable("artwork-database-not-regular-file"));
    }
    Ok(())
}

/// 只要求作品文件夹本身在（作品库尚未创建时的合法场景）。
pub(crate) fn probe_artwork_directory(artwork_root: &Path) -> Result<(), std::io::Error> {
    // 跟随链接：外置作品根经符号链接或 junction 指到别的目录是允许的。
    let metadata = fs::metadata(artwork_root)?;
    if !metadata.is_dir() {
        return Err(probe_unreachable("artwork-folder-not-directory"));
    }
    Ok(())
}

/// 探针错误是否表示「作品根不可达」（离线），而不是「读不到」。
pub(crate) fn artwork_root_unreachable(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
}

fn probe_unreachable(reason: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::NotFound, reason)
}

/// 作品根是否可判定为“作品库与载荷都在”。只做 `stat`，不打开作品库。
///
/// 树加载只允许这类存在性检查：作品上百时，逐个打开作品库会让 30 秒轮询变成
/// 持续磁盘活动。身份不符与库损坏属于“完整可用性”，在打开作品时判定。
pub(crate) fn artwork_root_present(root: &Path, artwork_id: &str) -> bool {
    match artwork_directory(root, artwork_id) {
        Ok(directory) => artwork_root_has_database(&directory),
        Err(_) => false,
    }
}

/// 根库里登记的一行外置作品：身份、标题、作品根与回收站/迁移失败标记。
///
/// 备份候选、空间占用统计与管理页列表读的是同一份行集。各自的过滤、排序与报告
/// 字段仍留在调用方，这里只提供共用查询，避免三处各写一条同形 SQL 后漂移。
pub(crate) struct ExternalArtworkRecord {
    pub(crate) artwork_id: String,
    pub(crate) title: String,
    pub(crate) storage_root: String,
    pub(crate) trashed: bool,
    pub(crate) migration_failed_reason: Option<String>,
}

/// 读取根库里全部外置作品行（含回收站），按标题与 ID 排序。
pub(crate) fn external_artwork_records(
    connection: &Connection,
) -> Result<Vec<ExternalArtworkRecord>, AppError> {
    let mut statement = connection
        .prepare(
            "SELECT n.id, n.title, a.storage_root, n.trashed_ms, a.migration_failed_reason
               FROM library_nodes n
               JOIN artworks a ON a.id = n.id
              WHERE n.kind = 'artwork' AND a.storage_root IS NOT NULL
              ORDER BY n.title, n.id",
        )
        .map_err(database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok(ExternalArtworkRecord {
                artwork_id: row.get(0)?,
                title: row.get(1)?,
                storage_root: row.get(2)?,
                trashed: row.get::<_, Option<i64>>(3)?.is_some(),
                migration_failed_reason: row.get(4)?,
            })
        })
        .map_err(database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(database_error)?;
    Ok(rows)
}

/// 外置作品根的运行期探针：不可用的原因与受管占用。
///
/// 不可用原因直接面向界面：文件夹不在、作品库不在与读不到分开说，用户才能分清
/// “盘没插”和“库丢了”。只有探针通过的根才统计占用，避免对不可达的盘做遍历。
pub(crate) struct ExternalArtworkProbe {
    pub(crate) unavailable_reason: Option<UiText>,
    pub(crate) usage: Option<ManagedUsage>,
}

pub(crate) fn probe_external_artwork_root(artwork_root: &Path) -> ExternalArtworkProbe {
    let unavailable_reason = match probe_artwork_root(artwork_root) {
        Ok(()) => None,
        Err(error) if artwork_root_unreachable(&error) => Some(if artwork_root.is_dir() {
            UiText::keyed(keys::errors::storage::probe_external_artwork_root::MISSING_DATABASE)
                .with_param("database", ARTWORK_DATABASE_NAME)
        } else {
            UiText::keyed(keys::errors::storage::probe_external_artwork_root::MISSING_FOLDER)
        }),
        Err(error) => Some(
            UiText::keyed(keys::errors::storage::probe_external_artwork_root::UNREADABLE)
                .with_param("error", error),
        ),
    };
    let usage = unavailable_reason
        .is_none()
        .then(|| managed_usage(artwork_root))
        .flatten();
    ExternalArtworkProbe {
        unavailable_reason,
        usage,
    }
}

/// 仓库相对路径 `artworks/<id>/...` 中的作品 ID；`artworks/<id>` 本身也算该作品的
/// 目录。不是作品目录时返回 `None`，据此把清理队列、垃圾扫描与磁盘统计的条目归到
/// 所属作品。
pub(crate) fn artwork_id_in_relative_path(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("artworks/")?;
    let (artwork_id, _) = rest.split_once('/').unwrap_or((rest, ""));
    (!artwork_id.is_empty()).then_some(artwork_id)
}

/// 读取根库的 schema 版本，不迁移、不创建、不写内容。
///
/// 批 6 用它在运行期分流 v6 单库与 v7 每作品一库：只有版本号相同才走多库
/// 路径，不根据 `artwork.sqlite3` 是否存在来猜（升级残留也会出现同名文件）。
pub(crate) fn repository_schema_version(root: &Path) -> Result<i64, AppError> {
    let path = database_path(root);
    if !path.exists() {
        return Err(AppError::not_found(
            keys::errors::storage::REPOSITORY_SCHEMA_VERSION,
        ));
    }
    if path
        .metadata()
        .map(|metadata| metadata.len() == 0)
        .unwrap_or(false)
    {
        return Err(AppError::internal(
            keys::errors::storage::repository_schema_version::REPOSITORY_DATABASE_EMPTY,
        ));
    }
    open_database(&path)?
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM repository_meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| match error {
            // 损坏的根库仍能被 SQLite 打开，但缺少 `repository_meta`。直接暴露
            // “no such table” 会让用户以为程序出错，这里明确指向仓库数据缺失并
            // 给出恢复动作；不重建空库，避免静默丢弃历史。
            rusqlite::Error::QueryReturnedNoRows => {
                AppError::internal(keys::errors::storage::MISSING_SCHEMA_MESSAGE)
            }
            rusqlite::Error::SqliteFailure(_, Some(ref message))
                if message.contains("no such table: repository_meta") =>
            {
                AppError::internal(keys::errors::storage::MISSING_SCHEMA_MESSAGE)
            }
            other => database_error(other),
        })
}

/// 当前仓库是否已经拆成 v7 每作品一库。
pub(crate) fn is_split_repository(root: &Path) -> Result<bool, AppError> {
    Ok(repository_schema_version(root)? == SPLIT_SCHEMA_VERSION)
}

/// 数据库主文件与它的 SQLite sidecar（`-wal` / `-shm` / `-journal`）。
///
/// 三者都是主文件的同一类残留：清理要一并删掉，占用统计与备份跳过口径也共读同
/// 一份名单（备份侧按后缀跳过，见 `repository_backup::is_database_sidecar`）。
pub(crate) fn database_files(database: &Path) -> Vec<PathBuf> {
    let mut paths = vec![database.to_path_buf()];
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut value = database.as_os_str().to_os_string();
        value.push(suffix);
        paths.push(PathBuf::from(value));
    }
    paths
}

/// 删除数据库主文件与 sidecar；不存在的文件视为已清理。
///
/// `label` 只进错误文案（升级工作副本 / 升级暂存文件），让失败时能看出是哪一步。
pub(crate) fn remove_database_files(
    database: &Path,
    label: impl Into<UiText>,
) -> Result<(), AppError> {
    let label = label.into();
    for path in database_files(database) {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(
                    AppError::internal(keys::errors::storage::REMOVE_DATABASE_FILES)
                        .with_text_param("label", &label)
                        .with_param("path", display_path(&path))
                        .with_param("error", error),
                )
            }
        }
    }
    Ok(())
}

/// 打开仓库根库。根级仓储（作品树、根投影、根队列）只经这里取连接。
pub(crate) fn open_repository(root: &Path) -> Result<Connection, AppError> {
    open_database(&database_path(root))
}

/// 读根库 `repository_meta` 里的一行「作品 ID 集合」：换行分隔，空行忽略。
///
/// 根库用它回答「哪些作品可能有要处理的东西」（待投影、待清理），值是可变的 ID
/// 列表。缺行返回 `None`，调用方按全部作品处理——旧仓库与首次写入之前都是这个
/// 状态，退化路径因此总是「多看几个作品」而不是「漏看」。
pub(crate) fn read_repository_id_set(
    connection: &Connection,
    key: &str,
) -> Result<Option<Vec<String>>, AppError> {
    let value: Option<String> = connection
        .query_row(
            "SELECT value FROM repository_meta WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()
        .map_err(database_error)?;
    Ok(value.map(|value| {
        value
            .lines()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect()
    }))
}

/// 写入一行「作品 ID 集合」（换行分隔、幂等 upsert）。
///
/// 调用方负责按 ID 排序后再交进来：集合要落成稳定值，否则同一批作品每次写入都产生
/// 不同的字符串，比较与 diff 都失去意义。
pub(crate) fn write_repository_id_set(
    connection: &Connection,
    key: &str,
    ids: &[String],
) -> Result<(), AppError> {
    connection
        .execute(
            "INSERT INTO repository_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            rusqlite::params![key, ids.join("\n")],
        )
        .map_err(database_error)?;
    Ok(())
}

/// 打开任意一个已存在的数据库文件并套用统一连接参数；不创建占位文件。
///
/// 由 [`open_repository`]、[`ArtworkHandle::open`] 与拆库升级路径（打开旧库、工作
/// 副本与暂存作品库）使用：领域模块不得自行拼作品库路径或直接 `Connection::open`。
pub(crate) fn open_database(database: &Path) -> Result<Connection, AppError> {
    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(database_error)?;
    configure(&connection)?;
    Ok(connection)
}

/// 显式创建一个新的数据库文件并套用统一连接参数。
///
/// 只用于新仓库初始化与拆库暂存的空白根库/作品库；普通命令一律经
/// [`open_repository`] 或 [`open_database`] 打开既有文件，不隐式创建。
pub(crate) fn create_database(database: &Path) -> Result<Connection, AppError> {
    let connection = Connection::open(database).map_err(database_error)?;
    configure(&connection)?;
    Ok(connection)
}

/// 作品库句柄：从「仓库根 + 作品 ID」解析出的作品级数据库与载荷入口。
///
/// 句柄负责作品根（库内或外置）、库路径、统一连接参数，并在打开时校验
/// `artwork_meta` 的作品身份与版本；作品级仓储不得自行拼路径。物理作品根在构造时
/// 由根库 `artworks.storage_root` 解析一次，句柄随后只做纯字符串映射。
pub(crate) struct ArtworkHandle {
    repository_root: PathBuf,
    artwork_id: String,
    /// 物理作品根：库内为 `artworks/<id>/`，外置为根库记录的绝对路径。
    root: PathBuf,
    /// 作品根是否来自 `storage_root`。位置是持久事实，可用性才是运行期派生的。
    external: bool,
    /// 根库的 schema 版本；v7 时用于作品库版本守卫，v6 单库时不做版本比对。
    expected_schema_version: Option<i64>,
    /// v6 单库的路径基准是仓库根（`artworks/...`），不是每个作品自己的根。
    legacy_paths: bool,
}

impl ArtworkHandle {
    pub(crate) fn new(root: &Path, artwork_id: &str) -> Result<Self, AppError> {
        validate_uuid(artwork_id, keys::common::label::ARTWORK_ID)?;
        let (schema_version, storage_root) = with_artwork_roots(root, |session| {
            (
                session.schema_version,
                session.roots.get(artwork_id).cloned().flatten(),
            )
        })?;
        let external = storage_root.is_some();
        let artwork_root = match storage_root {
            Some(value) => PathBuf::from(value),
            None => internal_artwork_directory(root, artwork_id),
        };
        Ok(Self {
            repository_root: root.to_path_buf(),
            artwork_id: artwork_id.to_owned(),
            root: artwork_root,
            external,
            expected_schema_version: (schema_version == SPLIT_SCHEMA_VERSION)
                .then_some(SPLIT_SCHEMA_VERSION),
            legacy_paths: schema_version != SPLIT_SCHEMA_VERSION,
        })
    }

    pub(crate) fn artwork_id(&self) -> &str {
        &self.artwork_id
    }

    /// 测试专用的免校验构造：夹具使用可读的作品 ID（如 `artwork`），不满足生产
    /// 仓库的 UUID 约定。产品路径一律使用 [`Self::new`]。
    #[cfg(test)]
    pub(crate) fn for_test(root: &Path, artwork_id: &str) -> Self {
        Self {
            repository_root: root.to_path_buf(),
            artwork_id: artwork_id.to_owned(),
            root: internal_artwork_directory(root, artwork_id),
            external: false,
            expected_schema_version: None,
            legacy_paths: true,
        }
    }

    /// 作品根是否来自根库 `artworks.storage_root`（外置作品）。
    pub(crate) fn is_external(&self) -> bool {
        self.external
    }

    /// 该句柄是否落在 v7 每作品一库（构造时读到的根库版本）。
    ///
    /// 只用于挑选作品库连接与投影分支；版本不符的仓库在真正打开作品库时仍由
    /// [`Self::open`] 的版本守卫拒绝。
    pub(crate) fn is_split(&self) -> bool {
        !self.legacy_paths
    }

    pub(crate) fn repository_root(&self) -> &Path {
        &self.repository_root
    }

    /// 物理作品根：读、写与清理都从这里出发。
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn database_path(&self) -> PathBuf {
        self.root.join(ARTWORK_DATABASE_NAME)
    }

    /// 逻辑路径 → 物理路径（`artworks/<id>/<rest>` → `<作品根>/<rest>`）。
    pub(crate) fn resolve(&self, logical: &str) -> Result<PathBuf, AppError> {
        if self.legacy_paths {
            return resolve_path(&self.repository_root, logical);
        }
        resolve_artwork_logical_path(&self.root, &self.artwork_id, logical)
    }

    /// 物理路径 → 逻辑路径，写库时使用，保证库内作品的结果与过去逐字节一致。
    pub(crate) fn logical_path(&self, physical: &Path) -> Result<String, AppError> {
        if self.legacy_paths {
            return relative_path(&self.repository_root, physical);
        }
        logical_path_in_artwork(&self.root, &self.artwork_id, physical)
    }

    /// 打开该作品当前的数据连接。
    ///
    /// v6 单库仓库的作品数据仍在根库；v7 拆库后由作品库承载。判据是构造句柄时
    /// 读到的根库版本（`legacy_paths`），不在这里再开一次根库：版本号是唯一判据——
    /// 升级残留或未提交的作品库不会让旧仓库误走多库路径。
    pub(crate) fn open_data(&self) -> Result<Connection, AppError> {
        if self.legacy_paths {
            open_repository(&self.repository_root)
        } else {
            self.open()
        }
    }

    /// 打开该作品库并校验 `artwork_meta` 的身份与版本。
    ///
    /// 身份不一致（同一个文件夹里是另一个作品）通常意味着盘或文件夹插错；版本不一致
    /// 意味着旧程序读新库或新程序读未升级的库。两者都不猜测、不回落到“空作品”。
    pub(crate) fn open(&self) -> Result<Connection, AppError> {
        open_artwork_database(
            &self.database_path(),
            &self.artwork_id,
            self.expected_schema_version,
        )
    }

    /// 在一次作品库事务里执行闭包：正常返回则提交，出错则回滚。
    #[allow(dead_code)] // 拆库后的跨领域编排入口；批 6 尚未有调用方。
    pub(crate) fn with_transaction<T>(
        &self,
        operation: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let mut connection = self.open()?;
        let transaction = connection.transaction().map_err(database_error)?;
        let value = operation(&transaction)?;
        transaction.commit().map_err(database_error)?;
        Ok(value)
    }
}

/// 核对一个作品库说的是哪个作品，只读身份、不改内容。
///
/// 用于在删改之前确认「这个作品根仍属于入队时那件作品」。连接以读写方式打开是
/// 为了满足 WAL 恢复（只读打开在 `-wal` 残留时会直接失败），但不切换
/// `journal_mode`：被核对的文件夹可能是另一件作品的根，核对本身不该改动它。
pub(crate) fn read_artwork_identity(database: &Path) -> Result<String, AppError> {
    if !database.is_file() {
        return Err(AppError::not_found(
            keys::errors::cleanup::VERIFY_EXTERNAL_ARTWORK_IDENTITY,
        ));
    }
    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(database_error)?;
    connection
        .execute_batch("PRAGMA busy_timeout = 5000;")
        .map_err(database_error)?;
    let identity: Option<String> = connection
        .query_row(
            "SELECT value FROM artwork_meta WHERE key = 'artwork_id'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(database_error)?;
    identity.ok_or_else(|| AppError::internal(keys::errors::storage::READ_ARTWORK_IDENTITY))
}

/// 例外侧访问作品库的唯一入口：打开数据库，再核对身份与可选版本。
///
/// 作品文件不在 `storage_root` 指向的位置、而是别人给的一份作品库副本时（备份校验、
/// 重新定位、升级暂存、导入认领）都从这里进入。新增一项开库校验只改
/// [`verify_artwork_database`]，不要求每个调用点各记一次。
pub(crate) fn open_artwork_database(
    database: &Path,
    expected_artwork_id: &str,
    expected_version: Option<i64>,
) -> Result<Connection, AppError> {
    let connection = open_database(database)?;
    verify_artwork_database(&connection, expected_artwork_id, expected_version)?;
    Ok(connection)
}

/// 已打开连接上的作品库核对：身份必须对得上，给了期望版本时再核对版本。
///
/// 先身份后版本：身份不符说明这个库根本属于别人的作品，版本再对也没有意义。
pub(crate) fn verify_artwork_database(
    connection: &Connection,
    expected_artwork_id: &str,
    expected_version: Option<i64>,
) -> Result<(), AppError> {
    verify_artwork_meta(connection, expected_artwork_id)?;
    if let Some(expected) = expected_version {
        verify_artwork_version(connection, expected)?;
    }
    Ok(())
}

/// 核对作品库身份：库内 `artwork_id` 必须等于调用方认定为该作品的那个 ID。
fn verify_artwork_meta(connection: &Connection, expected_artwork_id: &str) -> Result<(), AppError> {
    let identity: Option<String> = connection
        .query_row(
            "SELECT value FROM artwork_meta WHERE key = 'artwork_id'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(database_error)?;
    match identity {
        Some(id) if id == expected_artwork_id => Ok(()),
        // 同一个位置上登记的作品对不上：仍是记录冲突，保留既有分类与文案。
        Some(id) => Err(
            AppError::conflict(keys::errors::storage::VERIFY_ARTWORK_META)
                .with_param("expected", expected_artwork_id)
                .with_param("id", id),
        ),
        None => Err(AppError::internal(
            keys::errors::storage::VERIFY_ARTWORK_META_MISSING,
        )),
    }
}

/// 作品库版本守卫：作品库版本必须等于根库版本。
///
/// 高于根库说明它由更新版本创建，低于根库说明它尚未升级；两种情况下按旧列读取
/// 都会写坏数据，因此直接拒绝并给出可行动的方向。两个方向都属于仓库失效
/// （`repository_invalid`），不能落到默认的内部错误。
fn verify_artwork_version(connection: &Connection, expected: i64) -> Result<(), AppError> {
    let version: Option<i64> = connection
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM artwork_meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(database_error)?;
    let version = version.ok_or_else(|| {
        AppError::repository_invalid(keys::errors::storage::VERIFY_ARTWORK_VERSION_MISSING)
    })?;
    if version == expected {
        return Ok(());
    }
    if version > expected {
        Err(
            AppError::repository_invalid(keys::errors::storage::VERIFY_ARTWORK_VERSION_NEWER)
                .with_param("version", version)
                .with_param("expected", expected),
        )
    } else {
        Err(
            AppError::repository_invalid(keys::errors::storage::VERIFY_ARTWORK_VERSION_OLDER)
                .with_param("version", version)
                .with_param("expected", expected),
        )
    }
}

pub(crate) fn configure(connection: &Connection) -> Result<(), AppError> {
    connection
        .execute_batch(
            // `busy_timeout` 要在其它语句之前：切 `journal_mode` 需要取锁，另一个
            // 进程正持有作品库时，超时为零会让它立刻以 `database is locked` 失败，
            // 管理页随后把一次临时占用报成“损坏”。
            "PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;",
        )
        .map_err(database_error)?;
    Ok(())
}

pub(crate) fn now_ms() -> Result<i64, AppError> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| {
            AppError::invalid_input(keys::errors::storage::NOW_MS).with_param("error", error)
        })?;
    i64::try_from(duration.as_millis()).map_err(|_| {
        AppError::invalid_input(keys::errors::storage::now_ms::SYSTEM_TIME_OUT_OF_RANGE)
    })
}

pub(crate) fn new_id() -> String {
    Uuid::new_v4().to_string()
}

pub(crate) fn database_error(error: rusqlite::Error) -> AppError {
    database_error_with_key(error, keys::errors::storage::DATABASE_ERROR)
}

/// 数据库错误按分类映射：锁冲突是可重试的 `repository_busy`，其余保持内部错误。
/// `key` 决定用户文案模板，参数统一为 `{error}`。
pub(crate) fn database_error_with_key(error: rusqlite::Error, key: UiKey) -> AppError {
    let busy = matches!(
        &error,
        rusqlite::Error::SqliteFailure(inner, _)
            if matches!(
                inner.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    );
    if busy {
        AppError::busy(key).with_param("error", error)
    } else {
        AppError::internal(key).with_param("error", error)
    }
}

pub(crate) fn validate_title(value: &str, label: impl Into<UiText>) -> Result<(), AppError> {
    let title = value.trim();
    if title.is_empty() {
        return Err(
            AppError::invalid_input(keys::errors::storage::VALIDATE_TITLE)
                .with_text_param("label", &label.into()),
        );
    }
    if title.chars().count() > 160 {
        return Err(
            AppError::invalid_input(keys::errors::storage::validate_title::LABEL_TOO_LONG)
                .with_text_param("label", &label.into()),
        );
    }
    Ok(())
}

pub(crate) fn validate_sha256(value: &str) -> Result<(), AppError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(AppError::invalid_input(
            keys::errors::storage::VALIDATE_SHA256,
        ));
    }
    Ok(())
}

pub(crate) fn validate_uuid(value: &str, label: impl Into<UiText>) -> Result<(), AppError> {
    Uuid::parse_str(value).map(|_| ()).map_err(|_| {
        AppError::internal(keys::errors::storage::VALIDATE_UUID)
            .with_text_param("label", &label.into())
    })
}

pub(crate) fn validate_repository_relative_path(value: &str) -> Result<(), AppError> {
    let path = Path::new(value);
    if value.is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(AppError::invalid_input(
            keys::errors::storage::VALIDATE_REPOSITORY_RELATIVE_PATH,
        ));
    }
    Ok(())
}

// 路径命名空间分类（`PathNamespace` / `path_namespace`）与设备命名空间拒绝
// （`ensure_not_device_path`）已集中到 `crate::platform::path`；本模块保留按
// 业务语义组合它们的仓库侧规则。

/// 无人值守流程（自动备份）可以安全使用的分支工作文件路径。
///
/// 自动备份与快速检查会对该路径直接取元数据、打开并整份复制，用户不在场也无法
/// 取消；网络位置会在这一步静默向远端主机发起认证，设备命名空间则是另一类对象。
/// 返回 `Some(原因)` 表示该分支不参与自动备份：跳过它，并把原因写进分支记录，
/// 与「未选择工作文件的分支不参与自动备份」沿用同一条口径。
pub(crate) fn unattended_source_path_rejection(value: &str) -> Option<UiText> {
    match path_namespace(value) {
        PathNamespace::Local => None,
        PathNamespace::Network => Some(UiText::keyed(
            keys::errors::storage::unattended_source_path_rejection::NETWORK,
        )),
        PathNamespace::Device => Some(UiText::keyed(
            keys::errors::storage::unattended_source_path_rejection::DEVICE,
        )),
    }
}

/// 分支工作文件路径的**读取侧**结构校验。
///
/// 该字段按设计保存仓库之外的绝对路径，因此不能复用
/// [`validate_repository_relative_path`]，而在打开别人的仓库时又必须挡住手工写入
/// 的路径。这里只判三件事：绝对路径、没有设备命名空间、不在仓库目录内部。
/// **不检查文件是否存在**——工作文件会被移动或删除，而打开仓库必须仍然成功；
/// 网络位置也放行（NAS 是合法用法），是否参与无人值守流程由
/// [`unattended_source_path_rejection`] 在使用处判断。空字符串表示该分支尚未
/// 选择工作文件，属于合法状态。
pub(crate) fn validate_branch_source_path(
    root: &Path,
    value: &str,
    label: impl Into<UiText>,
) -> Result<(), AppError> {
    let label = label.into();
    if value.trim().is_empty() {
        return Ok(());
    }
    if !Path::new(value).is_absolute() {
        return Err(
            AppError::invalid_input(keys::errors::storage::VALIDATE_BRANCH_SOURCE_PATH)
                .with_text_param("label", &label),
        );
    }
    if path_namespace(value) == PathNamespace::Device {
        return Err(
            AppError::internal(keys::errors::platform::path::ENSURE_NOT_DEVICE_PATH)
                .with_text_param("label", &label),
        );
    }
    if is_inside_repository(root, value) {
        return Err(AppError::internal(
            keys::errors::storage::validate_branch_source_path::PATH_INSIDE_REPOSITORY,
        )
        .with_text_param("label", &label));
    }
    Ok(())
}

/// 词法判断 `value` 是否落在仓库目录内。不解析符号链接、不做 canonicalize：
/// 目标文件可能不存在，而读取侧校验必须在任何磁盘状态下都能给出结论。
///
/// 库外路径的清理与导入都用它挡住“把仓库自己当成作品目录”的错误记录。开库校验要按
/// 真实位置判定，走 [`resolved_storage_root_key`] 再比。
pub(crate) fn is_inside_repository(root: &Path, value: &str) -> bool {
    let root_key = storage_root_key(&display_path(root));
    key_is_within(&root_key, &equivalence_key(value))
}

/// 位置 key 是否等于或在 `ancestor_key` 之内（按路径分隔符判边界，避免 `a/bc`
/// 被算进 `a/b`）。
fn key_is_within(ancestor_key: &str, key: &str) -> bool {
    !ancestor_key.is_empty()
        && (key == ancestor_key
            || key.starts_with(&format!("{ancestor_key}{}", std::path::MAIN_SEPARATOR)))
}

/// 作品根位置 key：能解析出真实位置时先归一，再按 [`storage_root_key`] 比较。
///
/// 词法 key 与真实位置会分家：一个指向仓库内部的 junction（或符号链接）在字符串上
/// 看着在库外，实际写进去的却是库内作品根；短名（`PROGRA~1`）与长名的写法也是同一
/// 个位置。校验必须按真实位置比较。路径尚未存在（盘未连接、文件夹还没创建）时，
/// 把**已存在的祖先**规范化再拼回缺的那几段——短名与大小写仍能对上；连祖先都不可
/// 解析时才退回纯词法 key，开库不能因为盘不在就失败。
pub(crate) fn resolved_storage_root_key(path: &Path) -> String {
    match canonicalize_existing_ancestor(path) {
        Some(canonical) => storage_root_key(&display_path(&canonical)),
        None => storage_root_key(&display_path(path)),
    }
}

fn canonicalize_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let existing = path.ancestors().find(|candidate| candidate.exists())?;
    let canonical = existing.canonicalize().ok()?;
    let tail = path.strip_prefix(existing).ok()?;
    Some(canonical.join(tail))
}

/// 打开 v7 仓库时校验作品根的语义（纯代码，不改表）。
///
/// 不加唯一索引：v7 DDL 已冻结，加索引也是 schema 变更；导入与“转库内”都在全仓
/// 写闸门内串行，应用层查重足够，手工改坏的仓库由这里挡住。
pub(crate) fn validate_storage_roots(connection: &Connection, root: &Path) -> Result<(), AppError> {
    let mut statement = connection
        .prepare(
            "SELECT id, storage_root, migration_failed_reason FROM artworks
             WHERE storage_root IS NOT NULL OR migration_failed_reason IS NOT NULL
             ORDER BY id",
        )
        .map_err(database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(database_error)?;
    drop(statement);

    let root_key = resolved_storage_root_key(root);
    let mut seen: Vec<(String, String)> = Vec::new();
    for (artwork_id, storage_root, migration_failed_reason) in rows {
        let Some(value) = storage_root else {
            continue;
        };
        if migration_failed_reason.is_some() {
            return Err(
                AppError::internal(keys::errors::storage::VALIDATE_STORAGE_ROOTS)
                    .with_param("artworkId", artwork_id),
            );
        }
        let path = Path::new(&value);
        if !path.is_absolute() {
            return Err(AppError::invalid_input(
                keys::errors::storage::validate_storage_roots::EXTERNAL_PATH_NOT_ABSOLUTE,
            )
            .with_param("artworkId", artwork_id));
        }
        if path_namespace(&value) == PathNamespace::Device {
            return Err(AppError::internal(
                keys::errors::storage::validate_storage_roots::EXTERNAL_PATH_SYSTEM_DEVICE,
            )
            .with_param("artworkId", artwork_id));
        }
        if path.parent().is_none() || path.file_name().is_none() {
            return Err(AppError::internal(
                keys::errors::storage::validate_storage_roots::EXTERNAL_PATH_DISK_ROOT,
            )
            .with_param("artworkId", artwork_id));
        }
        // 路径存在时按真实位置判定：junction 或符号链接可以指向仓库内部，词法前缀
        // 却看不出这一点，写进记录后再打开就变成了“库内作品挂在库外”。
        let key = resolved_storage_root_key(path);
        if key_is_within(&root_key, &key) {
            return Err(AppError::internal(
                keys::errors::storage::validate_storage_roots::EXTERNAL_PATH_INSIDE_REPOSITORY,
            )
            .with_param("artworkId", artwork_id));
        }
        for (other_id, other_key) in &seen {
            if *other_key == key {
                return Err(AppError::internal(
                    keys::errors::storage::validate_storage_roots::EXTERNAL_LOCATIONS_DUPLICATE,
                )
                .with_param("artworkId", artwork_id)
                .with_param("otherId", other_id));
            }
            if key_is_within(other_key, &key) || key_is_within(&key, other_key) {
                return Err(AppError::internal(
                    keys::errors::storage::validate_storage_roots::EXTERNAL_LOCATIONS_NESTED,
                )
                .with_param("artworkId", artwork_id)
                .with_param("otherId", other_id));
            }
        }
        seen.push((artwork_id, key));
    }
    Ok(())
}

/// 导入时对一个候选作品根的校验。
///
/// 比打开仓库时的校验更严：网络位置在导入侧直接拒绝（同一卷的原子替换与文件锁
/// 语义在共享目录上不成立），打开既有仓库时仍放行，以免仓库被整体搬到 NAS 后打不开。
pub(crate) fn validate_storage_root_candidate(
    root: &Path,
    value: &str,
    operation: UiKey,
) -> Result<(), AppError> {
    let path = Path::new(value);
    if !path.is_absolute() {
        return Err(AppError::invalid_input(
            keys::errors::storage::VALIDATE_STORAGE_ROOT_CANDIDATE,
        ));
    }
    match path_namespace(value) {
        PathNamespace::Local => {}
        PathNamespace::Network => return Err(AppError::internal(
            keys::errors::storage::validate_storage_root_candidate::NETWORK_LOCATION_UNSUPPORTED,
        )
        .with_text_param("operation", &UiText::keyed(operation))),
        PathNamespace::Device => {
            return Err(AppError::internal(
                keys::errors::storage::validate_storage_root_candidate::SYSTEM_DEVICE_PATH,
            ))
        }
    }
    if path.parent().is_none() || path.file_name().is_none() {
        return Err(AppError::internal(
            keys::errors::storage::validate_storage_root_candidate::DISK_ROOT_NOT_ALLOWED,
        ));
    }
    if is_inside_repository(root, value) {
        return Err(AppError::internal(
            keys::errors::storage::validate_storage_root_candidate::ARTWORK_FOLDER_INSIDE_REPOSITORY,
        ));
    }
    Ok(())
}

pub(crate) fn verify_file_sha256(
    path: &Path,
    expected_sha256: &str,
    label: impl Into<UiText>,
) -> Result<(), AppError> {
    let label = label.into();
    validate_sha256(expected_sha256)?;
    let mut file = File::open(path).map_err(|error| {
        AppError::io(keys::errors::storage::VERIFY_FILE_SHA256)
            .with_text_param("label", &label)
            .with_param("error", error)
    })?;
    let actual = crate::digest::sha256_reader_without_cancel(&mut file).map_err(|error| {
        AppError::internal(keys::errors::storage::verify_file_sha256::VERIFY_FILE_FAILED)
            .with_text_param("label", &label)
            .with_param("error", error)
    })?;
    if actual.eq_ignore_ascii_case(expected_sha256) {
        Ok(())
    } else {
        Err(
            AppError::conflict(keys::errors::storage::verify_file_sha256::FILE_SHA256_MISMATCH)
                .with_text_param("label", &label),
        )
    }
}

pub(crate) fn normalize_source_path(
    root: &Path,
    source_path: &Path,
) -> Result<(String, String), AppError> {
    if !source_path.is_absolute() {
        return Err(AppError::invalid_input(
            keys::errors::storage::NORMALIZE_SOURCE_PATH,
        ));
    }
    if !source_path.is_file() {
        return Err(AppError::not_found(
            keys::errors::storage::normalize_source_path::BRANCH_WORK_FILE_MISSING,
        ));
    }
    let canonical = source_path.canonicalize().map_err(|error| {
        AppError::io(keys::errors::storage::normalize_source_path::ACCESS_BRANCH_WORK_FILE_FAILED)
            .with_param("error", error)
    })?;
    let repository = root.canonicalize().map_err(|error| {
        AppError::io(keys::errors::backup::restore::validate_output_path::ACCESS_REPOSITORY_FAILED)
            .with_param("error", error)
    })?;
    if canonical.starts_with(&repository) {
        return Err(AppError::internal(
            keys::errors::storage::normalize_source_path::BRANCH_WORK_FILE_INSIDE_REPOSITORY,
        ));
    }
    let display = display_path(&canonical);
    let key = source_path_key(&display);
    Ok((display, key))
}

pub(crate) fn ensure_outside_repository(
    root: &Path,
    path: &Path,
    label: impl Into<UiText>,
) -> Result<(), AppError> {
    let label = label.into();
    if !path.is_absolute() {
        return Err(
            AppError::invalid_input(keys::errors::storage::ENSURE_OUTSIDE_REPOSITORY)
                .with_text_param("label", &label),
        );
    }
    let repository = root.canonicalize().map_err(|error| {
        AppError::io(keys::errors::backup::restore::validate_output_path::ACCESS_REPOSITORY_FAILED)
            .with_param("error", error)
    })?;
    let existing = path
        .ancestors()
        .find(|candidate| candidate.exists())
        .ok_or_else(|| {
            AppError::internal(
                keys::errors::storage::ensure_outside_repository::RESOLVE_PATH_FAILED,
            )
            .with_text_param("label", &label)
        })?;
    let canonical_existing = existing.canonicalize().map_err(|error| {
        AppError::io(
            keys::errors::pin_board::repository::paths::canonical_item_dds::ACCESS_PATH_FAILED,
        )
        .with_text_param("label", &label)
        .with_param("error", error)
    })?;
    let suffix = path.strip_prefix(existing).map_err(|_| {
        AppError::internal(keys::errors::storage::ensure_outside_repository::RESOLVE_PATH_FAILED)
            .with_text_param("label", &label)
    })?;
    let resolved = canonical_existing.join(suffix);
    if resolved.starts_with(repository) {
        return Err(AppError::internal(
            keys::errors::storage::validate_branch_source_path::PATH_INSIDE_REPOSITORY,
        )
        .with_text_param("label", &label));
    }
    Ok(())
}

pub(crate) fn relative_path(root: &Path, path: &Path) -> Result<String, AppError> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| AppError::internal(keys::errors::storage::RELATIVE_PATH))?;
    Ok(relative.to_string_lossy().replace('\\', "/"))
}

pub(crate) fn resolve_path(root: &Path, relative: &str) -> Result<PathBuf, AppError> {
    validate_repository_relative_path(relative)?;
    Ok(root.join(relative))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_missing_database_does_not_create_placeholder() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        std::fs::create_dir(&root).unwrap();
        let database = database_path(&root);

        assert!(open_repository(&root).is_err());
        assert!(!database.exists());
    }

    const TEST_ARTWORK_ID: &str = "6f1c1e2a-5b6d-4c3e-9a10-2f7d8e4b0c11";

    /// 最小 v7 根库：只建作品根解析需要读的两张表。
    fn create_split_root(root: &Path, artwork_id: Option<&str>) {
        std::fs::create_dir_all(root).unwrap();
        let connection = Connection::open(database_path(root)).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE repository_meta (
                   key TEXT PRIMARY KEY,
                   value TEXT NOT NULL
                 );
                 INSERT INTO repository_meta (key, value) VALUES ('schema_version', '7');
                 CREATE TABLE artworks (
                   id TEXT PRIMARY KEY,
                   storage_root TEXT
                 );",
            )
            .unwrap();
        if let Some(artwork_id) = artwork_id {
            connection
                .execute(
                    "INSERT INTO artworks (id, storage_root) VALUES (?1, NULL)",
                    [artwork_id],
                )
                .unwrap();
        }
    }

    /// 作品级入口一律经句柄：缺少作品 ID 或 ID 不是 UUID 时在最早一层拒绝，
    /// 不会退化成「扫描全部作品库」或按错误目录拼路径。
    #[test]
    fn artwork_handles_reject_missing_or_malformed_ids() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        create_split_root(&root, Some(TEST_ARTWORK_ID));

        for id in ["", "  ", "not-a-uuid", "artwork-1"] {
            let error = ArtworkHandle::new(&root, id)
                .err()
                .unwrap_or_else(|| panic!("ID {id:?} 应被拒绝"));
            assert!(
                error.contains_key(crate::i18n::keys::errors::storage::VALIDATE_UUID),
                "ID {id:?} 应被拒绝：{error}"
            );
        }
        assert!(ArtworkHandle::new(&root, TEST_ARTWORK_ID).is_ok());
    }

    fn create_artwork_database(root: &Path, directory_id: &str, meta_artwork_id: &str) {
        let path = artwork_database_path(root, directory_id).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(&format!(
                "CREATE TABLE artwork_meta (
                   key TEXT PRIMARY KEY,
                   value TEXT NOT NULL
                 );
                 INSERT INTO artwork_meta (key, value) VALUES
                   ('format', 'lilith-artworks'),
                   ('schema_version', '7'),
                   ('artwork_id', '{meta_artwork_id}');"
            ))
            .unwrap();
    }

    #[test]
    fn artwork_handle_resolves_the_per_artwork_database() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        create_split_root(&root, Some(TEST_ARTWORK_ID));
        create_artwork_database(&root, TEST_ARTWORK_ID, TEST_ARTWORK_ID);

        let handle = ArtworkHandle::new(&root, TEST_ARTWORK_ID).unwrap();
        assert_eq!(
            handle.database_path(),
            root.join("artworks")
                .join(TEST_ARTWORK_ID)
                .join(ARTWORK_DATABASE_NAME)
        );
        handle.open().expect("作品库身份一致时应能打开");
    }

    #[test]
    fn artwork_handle_rejects_mismatched_or_invalid_identity() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        // 目录名与库内身份不一致：按损坏处理，不猜测。
        let mismatched = "0b0b0b0b-1111-4222-8333-444444444444";
        create_split_root(&root, Some(mismatched));
        create_artwork_database(&root, mismatched, TEST_ARTWORK_ID);
        let handle = ArtworkHandle::new(&root, mismatched).unwrap();
        let error = handle.open().unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::storage::VERIFY_ARTWORK_META),
            "{error}"
        );

        // 非 UUID 的作品 ID 在构造句柄时就被拒绝。
        assert!(ArtworkHandle::new(&root, "not-a-uuid").is_err());
    }

    #[test]
    fn artwork_handle_requires_existing_database() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        create_split_root(&root, None);

        let handle = ArtworkHandle::new(&root, TEST_ARTWORK_ID).unwrap();
        assert!(handle.open().is_err());
        assert!(!handle.database_path().exists());
    }

    #[test]
    fn artwork_handle_transaction_commits_and_rolls_back() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        create_split_root(&root, Some(TEST_ARTWORK_ID));
        create_artwork_database(&root, TEST_ARTWORK_ID, TEST_ARTWORK_ID);
        let handle = ArtworkHandle::new(&root, TEST_ARTWORK_ID).unwrap();

        handle
            .with_transaction(|transaction| {
                transaction
                    .execute("CREATE TABLE probe (value TEXT NOT NULL)", [])
                    .map_err(crate::storage::database_error)?;
                Ok(())
            })
            .unwrap();

        let failed = handle.with_transaction(|transaction| {
            transaction
                .execute("INSERT INTO probe (value) VALUES ('discarded')", [])
                .map_err(crate::storage::database_error)?;
            Err::<(), AppError>(AppError::internal(keys::errors::common::UNKNOWN))
        });
        assert!(failed.is_err());

        let rows: i64 = handle
            .open()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM probe", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }

    #[test]
    fn rejects_nonexistent_output_below_repository() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        std::fs::create_dir(&root).unwrap();

        let output = root.join("exports").join("signed.jpg");
        let error = ensure_outside_repository(&root, &output, "发布输出路径").unwrap_err();

        assert!(
            error.contains_key(crate::i18n::keys::errors::storage::validate_branch_source_path::PATH_INSIDE_REPOSITORY),
            "{error}"
        );
    }

    #[test]
    fn allows_nonexistent_output_beside_repository() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        std::fs::create_dir(&root).unwrap();

        let output = directory.path().join("exports").join("signed.jpg");

        ensure_outside_repository(&root, &output, "发布输出路径").unwrap();
    }

    #[test]
    fn detects_replaced_controlled_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("controlled.bin");
        std::fs::write(&path, b"replacement").unwrap();

        let error = verify_file_sha256(&path, &"A".repeat(64), "受控文件").unwrap_err();

        assert!(
            error.contains_key(
                crate::i18n::keys::errors::storage::verify_file_sha256::FILE_SHA256_MISMATCH
            ),
            "{error}"
        );
    }

    #[test]
    fn rejects_parent_repository_path_components() {
        assert!(validate_repository_relative_path("../outside.bin").is_err());
        assert!(validate_repository_relative_path("artworks/inside.bin").is_ok());
    }

    #[test]
    fn unattended_paths_skip_network_and_device_namespaces() {
        assert!(unattended_source_path_rejection(r"C:\work\artwork.psd").is_none());
        let network = unattended_source_path_rejection(r"\\nas\share\artwork.psd").unwrap();
        assert!(
            network.contains_key(
                crate::i18n::keys::errors::storage::unattended_source_path_rejection::NETWORK
            ),
            "{network}"
        );
        let device = unattended_source_path_rejection(r"\\.\PhysicalDrive0").unwrap();
        assert!(
            device.contains_key(
                crate::i18n::keys::errors::storage::unattended_source_path_rejection::DEVICE
            ),
            "{device}"
        );
    }

    #[test]
    fn branch_source_path_structure_rejects_devices_and_repository_paths() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        std::fs::create_dir(&root).unwrap();

        // 空路径表示尚未选择工作文件，是合法状态。
        validate_branch_source_path(&root, "", "分支工作文件").unwrap();
        let outside = directory.path().join("artwork.psd");
        validate_branch_source_path(&root, &display_path(&outside), "分支工作文件").unwrap();
        // 网络位置放行：打开仓库不因 NAS 拒绝，是否参与自动备份由使用处决定。
        validate_branch_source_path(&root, r"\\nas\share\artwork.psd", "分支工作文件").unwrap();
        // 文件不存在也必须通过——工作文件可被移动或删除。
        assert!(!outside.exists());

        let relative =
            validate_branch_source_path(&root, "artwork.psd", "分支工作文件").unwrap_err();
        assert!(
            relative.contains_key(crate::i18n::keys::errors::storage::VALIDATE_BRANCH_SOURCE_PATH),
            "{relative}"
        );
        let device =
            validate_branch_source_path(&root, r"\\.\PhysicalDrive0", "分支工作文件").unwrap_err();
        assert!(
            device.contains_key(crate::i18n::keys::errors::platform::path::ENSURE_NOT_DEVICE_PATH),
            "{device}"
        );
        let inside = root.join("artworks").join("artwork.psd");
        let inside_error =
            validate_branch_source_path(&root, &display_path(&inside), "分支工作文件").unwrap_err();
        assert!(
            inside_error.contains_key(crate::i18n::keys::errors::storage::validate_branch_source_path::PATH_INSIDE_REPOSITORY),
            "{inside_error}"
        );
    }

    /// 最小的 v7 根库：建 `repository_meta` / `artworks`，供作品根解析使用。
    fn split_root_with_artworks(root: &Path, roots: &[(&str, Option<&str>)]) {
        std::fs::create_dir_all(root).unwrap();
        let connection = Connection::open(database_path(root)).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE repository_meta (
                   key TEXT PRIMARY KEY,
                   value TEXT NOT NULL
                 );
                 INSERT INTO repository_meta (key, value) VALUES ('schema_version', '7');
                 CREATE TABLE artworks (
                   id TEXT PRIMARY KEY,
                   storage_root TEXT,
                   migration_failed_reason TEXT
                 );",
            )
            .unwrap();
        for (artwork_id, storage_root) in roots {
            connection
                .execute(
                    "INSERT INTO artworks (id, storage_root) VALUES (?1, ?2)",
                    rusqlite::params![artwork_id, storage_root],
                )
                .unwrap();
        }
    }

    #[test]
    fn resolves_external_artwork_root_and_round_trips_logical_paths() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let external = directory.path().join("external artwork");
        std::fs::create_dir_all(&external).unwrap();
        let external_value = display_path(&external);
        split_root_with_artworks(&root, &[(TEST_ARTWORK_ID, Some(&external_value))]);
        reset_artwork_root_cache();

        let handle = ArtworkHandle::new(&root, TEST_ARTWORK_ID).unwrap();
        assert_eq!(handle.root(), external.as_path());
        assert_eq!(handle.database_path(), external.join(ARTWORK_DATABASE_NAME));
        let logical = format!("artworks/{TEST_ARTWORK_ID}/snapshots/a.lbc");
        let physical = handle.resolve(&logical).unwrap();
        assert_eq!(physical, external.join("snapshots").join("a.lbc"));
        // 写回时拼成同样的逻辑路径：库内与外置两种位置存进数据库的字符串一致。
        assert_eq!(handle.logical_path(&physical).unwrap(), logical);
        // 不是该作品的逻辑路径必须拒绝，避免把别的作品的文件写到自己的根下。
        assert!(handle.resolve("artworks/other/snapshots/a.lbc").is_err());
    }

    #[test]
    fn managed_cleanup_paths_stay_inside_the_managed_entries() {
        let directory = tempfile::tempdir().unwrap();
        let artwork_root = directory.path().join("artwork");
        std::fs::create_dir_all(artwork_root.join("snapshots")).unwrap();

        let allowed = resolve_managed_artwork_path(
            &artwork_root,
            TEST_ARTWORK_ID,
            &format!("artworks/{TEST_ARTWORK_ID}/snapshots/a.lbc"),
        )
        .unwrap();
        assert_eq!(allowed, artwork_root.join("snapshots").join("a.lbc"));
        assert!(resolve_managed_artwork_path(
            &artwork_root,
            TEST_ARTWORK_ID,
            &format!("artworks/{TEST_ARTWORK_ID}/{ARTWORK_DATABASE_NAME}"),
        )
        .is_ok());

        // 受管条目之外的一律拒绝：用户的参考图、工作文件不是作品数据。
        let outside = resolve_managed_artwork_path(
            &artwork_root,
            TEST_ARTWORK_ID,
            &format!("artworks/{TEST_ARTWORK_ID}/notes/user.psd"),
        )
        .unwrap_err();
        assert!(outside.contains_key(crate::i18n::keys::errors::storage::resolve_managed_artwork_path::CLEANUP_PATH_OUTSIDE_MANAGED), "{outside}");
        assert!(resolve_managed_artwork_path(
            &artwork_root,
            TEST_ARTWORK_ID,
            &format!("artworks/{TEST_ARTWORK_ID}"),
        )
        .is_err());
        assert!(resolve_managed_artwork_path(
            &artwork_root,
            TEST_ARTWORK_ID,
            "artworks/other/snapshots/a.lbc",
        )
        .is_err());
    }

    #[test]
    fn artwork_version_guard_rejects_mismatched_databases() {
        for (version, expected) in [(8, "更新版本"), (6, "尚未升级")] {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("repository");
            split_root_with_artworks(&root, &[(TEST_ARTWORK_ID, None)]);
            let database = artwork_database_path(&root, TEST_ARTWORK_ID).unwrap();
            std::fs::create_dir_all(database.parent().unwrap()).unwrap();
            let connection = Connection::open(&database).unwrap();
            connection
                .execute_batch(&format!(
                    "CREATE TABLE artwork_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                     INSERT INTO artwork_meta (key, value) VALUES
                       ('format', 'lilith-artworks'),
                       ('artwork_id', '{TEST_ARTWORK_ID}'),
                       ('schema_version', '{version}');"
                ))
                .unwrap();
            drop(connection);
            reset_artwork_root_cache();

            let error = ArtworkHandle::new(&root, TEST_ARTWORK_ID)
                .unwrap()
                .open()
                .unwrap_err();
            assert!(error.to_string().contains(expected), "v{version}: {error}");
        }
    }

    #[test]
    fn storage_root_semantics_reject_collisions_nesting_and_failed_marks() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let first = display_path(&directory.path().join("first"));
        let nested = display_path(&directory.path().join("first").join("nested"));
        split_root_with_artworks(
            &root,
            &[(TEST_ARTWORK_ID, Some(&first)), ("other-id", Some(&nested))],
        );
        let connection = Connection::open(database_path(&root)).unwrap();
        let nested_error = validate_storage_roots(&connection, &root).unwrap_err();
        assert!(nested_error.contains_key(crate::i18n::keys::errors::storage::validate_storage_roots::EXTERNAL_LOCATIONS_NESTED), "{nested_error}");
        connection
            .execute(
                "UPDATE artworks SET storage_root = ?1 WHERE id = 'other-id'",
                [&first],
            )
            .unwrap();
        let collision = validate_storage_roots(&connection, &root).unwrap_err();
        assert!(
            collision.contains_key(crate::i18n::keys::errors::storage::validate_storage_roots::EXTERNAL_LOCATIONS_DUPLICATE),
            "{collision}"
        );
        connection
            .execute(
                "UPDATE artworks SET storage_root = NULL, migration_failed_reason = 'failed'
                 WHERE id = 'other-id'",
                [],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE artworks SET storage_root = ?1 WHERE id = ?2",
                rusqlite::params![
                    display_path(&root.join("artworks").join(TEST_ARTWORK_ID)),
                    TEST_ARTWORK_ID
                ],
            )
            .unwrap();
        let inside = validate_storage_roots(&connection, &root).unwrap_err();
        assert!(inside.contains_key(crate::i18n::keys::errors::storage::validate_storage_roots::EXTERNAL_PATH_INSIDE_REPOSITORY), "{inside}");
    }

    /// junction 与符号链接同口径：`symlink_metadata` 不跟随它，`is_symlink()` 对它
    /// 同样为真（name-surrogate 重解析点），所以占用统计会跳过它、载荷收集会拒绝它。
    /// 这条用例把口径钉住——改成跟随的 `is_dir()` / `metadata()` 会立刻红。
    /// 没有 junction 能力的平台跳过并注明。
    #[test]
    fn managed_usage_and_payload_collection_do_not_follow_directory_junctions() {
        let directory = tempfile::tempdir().unwrap();
        let artwork_root = directory.path().join("artwork root");
        std::fs::create_dir_all(artwork_root.join("snapshots")).unwrap();
        std::fs::write(artwork_root.join(ARTWORK_DATABASE_NAME), b"database").unwrap();
        // 作品根之外的目录：junction 指到这里，里面的字节不属于这个作品。
        let outside = directory.path().join("outside payload");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("a.lbc"), vec![0_u8; 8192]).unwrap();
        let junction = artwork_root.join("snapshots").join("linked");
        if let Err(error) =
            crate::platform::test_support::junction_to_directory(&outside, &junction)
        {
            assert_eq!(error.kind(), std::io::ErrorKind::Unsupported, "{error}");
            return; // 该平台没有 junction：跳过用例，不伪造通过。
        }

        let usage = managed_usage(&artwork_root).expect("作品根可读");
        assert_eq!(
            usage.bytes,
            b"database".len() as u64,
            "junction 目标里的字节不能计入作品占用"
        );
        assert_eq!(usage.files, 1);
        assert_eq!(usage.other_entries, 0);

        // 运行时的作品根通常来自 `canonicalize`（Windows 上带 `\\?\` 前缀）：
        // 同一个判定在规范化路径上必须照样生效。
        let canonical = artwork_root.canonicalize().unwrap();
        let usage = managed_usage(&canonical).expect("规范化作品根可读");
        assert_eq!(usage.bytes, b"database".len() as u64);
        assert_eq!(usage.files, 1);

        let error = managed_payload_files(&artwork_root).unwrap_err();
        assert!(error.contains_key(crate::i18n::keys::errors::storage::managed_payload_files::UNSUPPORTED_SYMBOLIC_LINK), "{error}");
        assert!(
            error.to_string().contains(&display_path(&junction)),
            "拒绝时必须点名是哪个条目：{error}"
        );
    }

    /// `storage_root` 词法上看着在库外、经 junction 实际指向库内时必须拒绝：
    /// 应用自己写入前会 canonicalize，这条挡住的是手工改坏或导入后才出现的 junction。
    #[test]
    fn storage_root_validation_resolves_junctions_before_comparing() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let inner = root.join("artworks").join(TEST_ARTWORK_ID);
        std::fs::create_dir_all(&inner).unwrap();
        let link = directory.path().join("library link");
        if let Err(error) = crate::platform::test_support::junction_to_directory(&inner, &link) {
            assert_eq!(error.kind(), std::io::ErrorKind::Unsupported, "{error}");
            return;
        }
        split_root_with_artworks(&root, &[(TEST_ARTWORK_ID, Some(&display_path(&link)))]);
        let connection = Connection::open(database_path(&root)).unwrap();

        let error = validate_storage_roots(&connection, &root).unwrap_err();
        assert!(error.contains_key(crate::i18n::keys::errors::storage::validate_storage_roots::EXTERNAL_PATH_INSIDE_REPOSITORY), "{error}");
    }

    /// 作品库 sidecar 的名单必须包含 `-journal`：强杀或断电会留下它，清理按
    /// [`database_files`] 删除，占用统计按 [`is_managed_artwork_entry`] 识别。
    #[test]
    fn database_sidecars_include_the_rollback_journal() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join(ARTWORK_DATABASE_NAME);
        let files = database_files(&database);
        let expected: Vec<PathBuf> = ["", "-wal", "-shm", "-journal"]
            .iter()
            .map(|suffix| {
                let mut value = database.as_os_str().to_os_string();
                value.push(suffix);
                PathBuf::from(value)
            })
            .collect();
        assert_eq!(files, expected);
        for name in ARTWORK_DATABASE_SIDECARS {
            assert!(is_managed_artwork_entry(name), "{name} 必须是受管条目");
        }
    }

    /// 探针把「不存在」与「读不到」分开：前者是离线，后者不是。
    #[test]
    fn probe_artwork_root_distinguishes_missing_from_unreadable() {
        let directory = tempfile::tempdir().unwrap();
        let artwork = directory.path().join("piece");
        let missing = probe_artwork_root(&artwork).unwrap_err();
        assert!(artwork_root_unreachable(&missing), "{missing}");

        std::fs::create_dir(&artwork).unwrap();
        let without_database = probe_artwork_root(&artwork).unwrap_err();
        assert!(
            artwork_root_unreachable(&without_database),
            "文件夹在、作品库不在仍是离线：{without_database}"
        );
        assert!(
            probe_artwork_directory(&artwork).is_ok(),
            "只要求文件夹在的入口必须放行"
        );

        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(!artwork_root_unreachable(&denied), "读不到不能按离线处理");
    }

    #[test]
    fn split_artwork_paths_match_the_internal_layout_for_repository_artworks() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        split_root_with_artworks(&root, &[(TEST_ARTWORK_ID, None)]);
        reset_artwork_root_cache();

        let handle = ArtworkHandle::new(&root, TEST_ARTWORK_ID).unwrap();
        assert_eq!(handle.root(), root.join("artworks").join(TEST_ARTWORK_ID));
        let logical = format!("artworks/{TEST_ARTWORK_ID}/deltas/a.lbd");
        assert_eq!(
            handle
                .logical_path(&handle.resolve(&logical).unwrap())
                .unwrap(),
            logical
        );
    }

    #[test]
    fn legacy_single_database_paths_still_use_the_repository_root() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        std::fs::create_dir_all(root.join("artworks")).unwrap();
        // v6 单库：逻辑路径直接是 `artworks/...`，没有作品 ID 前缀。
        let handle = ArtworkHandle::for_test(&root, "artwork");
        let physical = handle.resolve("artworks/snapshot.chunk").unwrap();
        assert_eq!(physical, root.join("artworks").join("snapshot.chunk"));
        assert_eq!(
            handle.logical_path(&physical).unwrap(),
            "artworks/snapshot.chunk"
        );
    }
}
