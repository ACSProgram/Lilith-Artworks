use std::{
    fs::{self, File},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use uuid::Uuid;

use crate::platform::path::{
    display_path, equivalence_key, path_namespace, source_path_key, PathNamespace,
};

pub(crate) const DATABASE_NAME: &str = "lilith-artworks.sqlite3";
/// v7 起每个作品一个数据库，位于 `artworks/<artwork-id>/artwork.sqlite3`，
/// 与该作品的分块、成品、认证副本和画板 DDS 同目录。
pub(crate) const ARTWORK_DATABASE_NAME: &str = "artwork.sqlite3";
/// 每作品一库的仓库版本。v6 及更早是单库仓库，作品级数据仍留在根库。
///
/// 与 `library::schema::v7::V7_SCHEMA_VERSION` 必须相等；`v7.rs` 的测试断言两者一致，
/// 这里不反向导入 schema，避免存储层依赖领域建表模块。
pub(crate) const SPLIT_SCHEMA_VERSION: i64 = 7;

pub(crate) fn database_path(root: &Path) -> PathBuf {
    root.join(DATABASE_NAME)
}

pub(crate) fn artwork_directory(root: &Path, artwork_id: &str) -> PathBuf {
    root.join("artworks").join(artwork_id)
}

pub(crate) fn artwork_database_path(root: &Path, artwork_id: &str) -> PathBuf {
    artwork_directory(root, artwork_id).join(ARTWORK_DATABASE_NAME)
}

/// 仓库相对路径 `artworks/<id>/...` 中的作品 ID；`artworks/<id>` 本身也算该作品的
/// 目录。不是作品目录时返回 `None`，据此把清理队列、垃圾扫描与磁盘统计的条目归到
/// 所属作品。
pub(crate) fn artwork_id_in_relative_path(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("artworks/")?;
    let (artwork_id, _) = rest.split_once('/').unwrap_or((rest, ""));
    (!artwork_id.is_empty()).then_some(artwork_id)
}

/// 根库能被 SQLite 打开、但读不到 `repository_meta` 时的统一文案。
const MISSING_SCHEMA_MESSAGE: &str = "作品仓库数据库缺少 schema 元数据，可能已损坏；请从备份恢复";

/// 读取根库的 schema 版本，不迁移、不创建、不写内容。
///
/// 批 6 用它在运行期分流 v6 单库与 v7 每作品一库：只有版本号相同才走多库
/// 路径，不根据 `artwork.sqlite3` 是否存在来猜（升级残留也会出现同名文件）。
pub(crate) fn repository_schema_version(root: &Path) -> Result<i64, String> {
    let path = database_path(root);
    if !path.exists() {
        return Err("作品仓库数据库不存在，可能已被移动或删除；请从备份恢复".into());
    }
    if path
        .metadata()
        .map(|metadata| metadata.len() == 0)
        .unwrap_or(false)
    {
        return Err("作品仓库数据库为空，数据可能已损坏；请从备份恢复".into());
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
            rusqlite::Error::QueryReturnedNoRows => MISSING_SCHEMA_MESSAGE.into(),
            rusqlite::Error::SqliteFailure(_, Some(ref message))
                if message.contains("no such table: repository_meta") =>
            {
                MISSING_SCHEMA_MESSAGE.into()
            }
            other => database_error(other),
        })
}

/// 当前仓库是否已经拆成 v7 每作品一库。
pub(crate) fn is_split_repository(root: &Path) -> Result<bool, String> {
    Ok(repository_schema_version(root)? == SPLIT_SCHEMA_VERSION)
}

/// 数据库主文件与它的 SQLite sidecar（`-wal` / `-shm`）。
pub(crate) fn database_files(database: &Path) -> Vec<PathBuf> {
    let mut paths = vec![database.to_path_buf()];
    for suffix in ["-wal", "-shm"] {
        let mut value = database.as_os_str().to_os_string();
        value.push(suffix);
        paths.push(PathBuf::from(value));
    }
    paths
}

/// 删除数据库主文件与 sidecar；不存在的文件视为已清理。
///
/// `label` 只进错误文案（升级工作副本 / 升级暂存文件），让失败时能看出是哪一步。
pub(crate) fn remove_database_files(database: &Path, label: &str) -> Result<(), String> {
    for path in database_files(database) {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("无法清理{label} {}：{error}", display_path(&path))),
        }
    }
    Ok(())
}

/// 打开仓库根库。根级仓储（作品树、根投影、根队列）只经这里取连接。
pub(crate) fn open_repository(root: &Path) -> Result<Connection, String> {
    open_database(&database_path(root))
}

/// 打开任意一个已存在的数据库文件并套用统一连接参数；不创建占位文件。
///
/// 由 [`open_repository`]、[`ArtworkHandle::open`] 与拆库升级路径（打开旧库、工作
/// 副本与暂存作品库）使用：领域模块不得自行拼作品库路径或直接 `Connection::open`。
pub(crate) fn open_database(database: &Path) -> Result<Connection, String> {
    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(database_error)?;
    configure(&connection)?;
    Ok(connection)
}

/// 显式创建一个新的数据库文件并套用统一连接参数。
///
/// 只用于新仓库初始化与拆库暂存的空白根库/作品库；普通命令一律经
/// [`open_repository`] 或 [`open_database`] 打开既有文件，不隐式创建。
pub(crate) fn create_database(database: &Path) -> Result<Connection, String> {
    let connection = Connection::open(database).map_err(database_error)?;
    configure(&connection)?;
    Ok(connection)
}

/// 作品库句柄：从「仓库根 + 作品 ID」解析出的作品级数据库入口。
///
/// 句柄负责库路径、统一连接参数与打开时校验 `artwork_meta`（作品 ID 与目录名
/// 一致）；作品级仓储不得自行拼路径。数据源在拆库迁移（批 3）后才切到作品库：
/// 在那之前作品级仓储经 [`ArtworkHandle::open_data`] 读写仍留在根库的数据。
pub(crate) struct ArtworkHandle {
    repository_root: PathBuf,
    artwork_id: String,
}

impl ArtworkHandle {
    pub(crate) fn new(root: &Path, artwork_id: &str) -> Result<Self, String> {
        validate_uuid(artwork_id, "作品 ID")?;
        Ok(Self {
            repository_root: root.to_path_buf(),
            artwork_id: artwork_id.to_owned(),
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
        }
    }

    pub(crate) fn repository_root(&self) -> &Path {
        &self.repository_root
    }

    pub(crate) fn database_path(&self) -> PathBuf {
        artwork_database_path(self.repository_root(), self.artwork_id())
    }

    /// 打开该作品当前的数据连接。
    ///
    /// v6 单库仓库的作品数据仍在根库；v7 拆库后由作品库承载。版本号是唯一判据：
    /// 升级残留或未提交的作品库不会让旧仓库误走多库路径。
    pub(crate) fn open_data(&self) -> Result<Connection, String> {
        if is_split_repository(&self.repository_root)? {
            self.open()
        } else {
            open_repository(&self.repository_root)
        }
    }

    /// 打开该作品库并校验 `artwork_meta`。身份不一致或缺少身份记录一律按损坏
    /// 处理，不猜测、不回落到「空作品」。
    pub(crate) fn open(&self) -> Result<Connection, String> {
        let connection = open_database(&self.database_path())?;
        verify_artwork_meta(&connection, &self.artwork_id)?;
        Ok(connection)
    }

    /// 在一次作品库事务里执行闭包：正常返回则提交，出错则回滚。
    #[allow(dead_code)] // 拆库后的跨领域编排入口；批 6 尚未有调用方。
    pub(crate) fn with_transaction<T>(
        &self,
        operation: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut connection = self.open()?;
        let transaction = connection.transaction().map_err(database_error)?;
        let value = operation(&transaction)?;
        transaction.commit().map_err(database_error)?;
        Ok(value)
    }
}

pub(crate) fn verify_artwork_meta(
    connection: &Connection,
    expected_artwork_id: &str,
) -> Result<(), String> {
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
        Some(id) => Err(format!(
            "作品数据库身份不匹配：目录登记为 {expected_artwork_id}，库内记录为 {id}"
        )),
        None => Err("作品数据库缺少 artwork_meta 身份记录".into()),
    }
}

pub(crate) fn configure(connection: &Connection) -> Result<(), String> {
    connection
        .execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(database_error)?;
    Ok(())
}

pub(crate) fn now_ms() -> Result<i64, String> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("系统时间无效：{error}"))?;
    i64::try_from(duration.as_millis()).map_err(|_| "系统时间超出范围".into())
}

pub(crate) fn new_id() -> String {
    Uuid::new_v4().to_string()
}

pub(crate) fn database_error(error: rusqlite::Error) -> String {
    format!("作品数据库操作失败：{error}")
}

pub(crate) fn validate_title(value: &str, label: &str) -> Result<(), String> {
    let title = value.trim();
    if title.is_empty() {
        return Err(format!("{label}不能为空"));
    }
    if title.chars().count() > 160 {
        return Err(format!("{label}不能超过 160 个字符"));
    }
    Ok(())
}

pub(crate) fn validate_sha256(value: &str) -> Result<(), String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("SHA-256 必须是 64 位十六进制字符串".into());
    }
    Ok(())
}

pub(crate) fn validate_uuid(value: &str, label: &str) -> Result<(), String> {
    Uuid::parse_str(value)
        .map(|_| ())
        .map_err(|_| format!("{label}不是有效 UUID"))
}

pub(crate) fn validate_repository_relative_path(value: &str) -> Result<(), String> {
    let path = Path::new(value);
    if value.is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("仓库存储路径无效".into());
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
pub(crate) fn unattended_source_path_rejection(value: &str) -> Option<String> {
    match path_namespace(value) {
        PathNamespace::Local => None,
        PathNamespace::Network => Some("工作文件位于网络位置，已跳过自动备份".into()),
        PathNamespace::Device => Some("工作文件位于设备命名空间，已跳过自动备份".into()),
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
    label: &str,
) -> Result<(), String> {
    if value.trim().is_empty() {
        return Ok(());
    }
    if !Path::new(value).is_absolute() {
        return Err(format!("{label}必须是绝对路径"));
    }
    if path_namespace(value) == PathNamespace::Device {
        return Err(format!("{label}不能是设备命名空间路径"));
    }
    if is_inside_repository(root, value) {
        return Err(format!("{label}不能位于作品仓库内部"));
    }
    Ok(())
}

/// 词法判断 `value` 是否落在仓库目录内。不解析符号链接、不做 canonicalize：
/// 目标文件可能不存在，而读取侧校验必须在任何磁盘状态下都能给出结论。
fn is_inside_repository(root: &Path, value: &str) -> bool {
    let root = display_path(root);
    let root_key = equivalence_key(root.trim_end_matches(['\\', '/']));
    if root_key.is_empty() {
        return false;
    }
    let value_key = equivalence_key(value);
    value_key == root_key
        || value_key.starts_with(&format!("{root_key}{}", std::path::MAIN_SEPARATOR))
}

pub(crate) fn verify_file_sha256(
    path: &Path,
    expected_sha256: &str,
    label: &str,
) -> Result<(), String> {
    validate_sha256(expected_sha256)?;
    let mut file = File::open(path).map_err(|error| format!("无法读取{label}：{error}"))?;
    let actual = crate::digest::sha256_reader_without_cancel(&mut file)
        .map_err(|error| format!("无法校验{label}：{error}"))?;
    if actual.eq_ignore_ascii_case(expected_sha256) {
        Ok(())
    } else {
        Err(format!("{label}已损坏或被替换，SHA-256 与仓库记录不匹配"))
    }
}

pub(crate) fn normalize_source_path(
    root: &Path,
    source_path: &Path,
) -> Result<(String, String), String> {
    if !source_path.is_absolute() {
        return Err("分支工作文件必须使用绝对路径".into());
    }
    if !source_path.is_file() {
        return Err("分支工作文件不存在或不是普通文件".into());
    }
    let canonical = source_path
        .canonicalize()
        .map_err(|error| format!("无法访问分支工作文件：{error}"))?;
    let repository = root
        .canonicalize()
        .map_err(|error| format!("无法访问作品仓库：{error}"))?;
    if canonical.starts_with(&repository) {
        return Err("分支工作文件不能位于作品仓库内部".into());
    }
    let display = display_path(&canonical);
    let key = source_path_key(&display);
    Ok((display, key))
}

pub(crate) fn ensure_outside_repository(
    root: &Path,
    path: &Path,
    label: &str,
) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("{label}必须使用绝对路径"));
    }
    let repository = root
        .canonicalize()
        .map_err(|error| format!("无法访问作品仓库：{error}"))?;
    let existing = path
        .ancestors()
        .find(|candidate| candidate.exists())
        .ok_or_else(|| format!("无法解析{label}"))?;
    let canonical_existing = existing
        .canonicalize()
        .map_err(|error| format!("无法访问{label}：{error}"))?;
    let suffix = path
        .strip_prefix(existing)
        .map_err(|_| format!("无法解析{label}"))?;
    let resolved = canonical_existing.join(suffix);
    if resolved.starts_with(repository) {
        return Err(format!("{label}不能位于作品仓库内部"));
    }
    Ok(())
}

pub(crate) fn relative_path(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "存储文件不在作品仓库内")?;
    Ok(relative.to_string_lossy().replace('\\', "/"))
}

pub(crate) fn resolve_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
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

    fn create_artwork_database(root: &Path, directory_id: &str, meta_artwork_id: &str) {
        let path = artwork_database_path(root, directory_id);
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
        std::fs::create_dir(&root).unwrap();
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
        std::fs::create_dir(&root).unwrap();
        // 目录名与库内身份不一致：按损坏处理，不猜测。
        let mismatched = "0b0b0b0b-1111-4222-8333-444444444444";
        create_artwork_database(&root, mismatched, TEST_ARTWORK_ID);
        let handle = ArtworkHandle::new(&root, mismatched).unwrap();
        let error = handle.open().unwrap_err();
        assert!(error.contains("身份不匹配"), "{error}");

        // 非 UUID 的作品 ID 在构造句柄时就被拒绝。
        assert!(ArtworkHandle::new(&root, "not-a-uuid").is_err());
    }

    #[test]
    fn artwork_handle_requires_existing_database() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        std::fs::create_dir(&root).unwrap();

        let handle = ArtworkHandle::new(&root, TEST_ARTWORK_ID).unwrap();
        assert!(handle.open().is_err());
        assert!(!handle.database_path().exists());
    }

    #[test]
    fn artwork_handle_transaction_commits_and_rolls_back() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        std::fs::create_dir(&root).unwrap();
        create_artwork_database(&root, TEST_ARTWORK_ID, TEST_ARTWORK_ID);
        let handle = ArtworkHandle::new(&root, TEST_ARTWORK_ID).unwrap();

        handle
            .with_transaction(|transaction| {
                transaction
                    .execute("CREATE TABLE probe (value TEXT NOT NULL)", [])
                    .map_err(|error| error.to_string())?;
                Ok(())
            })
            .unwrap();

        let failed = handle.with_transaction(|transaction| {
            transaction
                .execute("INSERT INTO probe (value) VALUES ('discarded')", [])
                .map_err(|error| error.to_string())?;
            Err::<(), String>("rollback".into())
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

        assert!(error.contains("不能位于作品仓库内部"), "{error}");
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

        assert!(error.contains("已损坏或被替换"), "{error}");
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
        assert!(network.contains("网络位置"), "{network}");
        let device = unattended_source_path_rejection(r"\\.\PhysicalDrive0").unwrap();
        assert!(device.contains("设备命名空间"), "{device}");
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
        assert!(relative.contains("绝对路径"), "{relative}");
        let device =
            validate_branch_source_path(&root, r"\\.\PhysicalDrive0", "分支工作文件").unwrap_err();
        assert!(device.contains("设备命名空间"), "{device}");
        let inside = root.join("artworks").join("artwork.psd");
        let inside_error =
            validate_branch_source_path(&root, &display_path(&inside), "分支工作文件").unwrap_err();
        assert!(inside_error.contains("作品仓库内部"), "{inside_error}");
    }
}
