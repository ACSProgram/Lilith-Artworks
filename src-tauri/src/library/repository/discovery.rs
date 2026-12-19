//! 仓库发现、初始化与备用数据库迁移。
//!
//! 只负责确定「用哪个文件作为作品数据库」并把目录与 schema 带到可打开状态；
//! 作品树与回收站的事务在 `tree` / `trash` 中。

use std::{
    fs,
    path::{Path, PathBuf},
};

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::error::{keys, AppError};
use crate::{platform::path::display_path, storage};

use super::super::{schema, RepositoryPathState};

pub(crate) fn database_path(root: &Path) -> PathBuf {
    storage::database_path(root)
}

pub(crate) fn initialize(root: &Path) -> Result<(), AppError> {
    // 重新初始化/打开仓库时作品根缓存整体失效：同一路径可能被换成另一个仓库。
    storage::reset_artwork_root_cache();
    validate_repository_root(root)?;
    let existed = root.exists();
    if existed && !root.is_dir() {
        return Err(AppError::internal(
            keys::errors::app::settings::model::validate_settings::REPOSITORY_PATH_NOT_FOLDER,
        ));
    }
    if !existed {
        fs::create_dir_all(root).map_err(|error| {
            AppError::io(keys::errors::library::repository::discovery::INITIALIZE)
                .with_param("error", error)
        })?;
    }

    let database = locate_database(root)?;
    let create = !database.exists()
        || database
            .metadata()
            .map(|metadata| metadata.len() == 0)
            .unwrap_or(false);

    let mut connection = Connection::open(&database).map_err(|error| {
        AppError::io(
            keys::errors::library::repository::discovery::initialize::OPEN_ARTWORK_DATABASE_FAILED,
        )
        .with_param("path", display_path(&database))
        .with_param("error", error)
    })?;
    storage::configure(&connection)?;
    if create {
        schema::create(&connection)?;
        create_directories(root)?;
    } else {
        schema::migrate(&mut connection)?;
        schema::validate(&connection)?;
        schema::validate_repository_semantics(&connection, root)?;
        create_directories(root)?;
    }
    Ok(())
}

/// 新建仓库的当前格式：v7 每作品一库。
///
/// 与 [`initialize`] 的 v6 建库并存：`initialize` 仍供无头夹具与旧版本迁移使用，
/// 产品入口（开始界面的「新建仓库」）统一走这里，新仓库直接以 v7 落地，不经过
/// 迁移链。
pub(crate) fn initialize_v7(root: &Path) -> Result<(), AppError> {
    storage::reset_artwork_root_cache();
    validate_repository_root(root)?;
    if root.exists() && !root.is_dir() {
        return Err(AppError::internal(
            keys::errors::app::settings::model::validate_settings::REPOSITORY_PATH_NOT_FOLDER,
        ));
    }
    if !root.exists() {
        fs::create_dir_all(root).map_err(|error| {
            AppError::io(keys::errors::library::repository::discovery::INITIALIZE)
                .with_param("error", error)
        })?;
    }

    let database = database_path(root);
    if database
        .metadata()
        .map(|metadata| metadata.len() > 0)
        .unwrap_or(false)
    {
        return Err(AppError::internal(
            keys::errors::library::repository::discovery::INITIALIZE_V7,
        ));
    }
    for entry in fs::read_dir(root).map_err(|error| {
        AppError::io(keys::errors::library::repository::discovery::initialize_v7::READ_REPOSITORY_ENTRY_FAILED)
            .with_param("error", error)
    })? {
        let path = entry
            .map_err(|error| {
                AppError::io(keys::errors::library::repository::discovery::initialize_v7::READ_REPOSITORY_ENTRY_FAILED)
                    .with_param("error", error)
            })?
            .path();
        if !is_runtime_artifact(root, &path) {
            return Err(AppError::internal(
                keys::errors::library::repository::discovery::initialize_v7::FOLDER_NOT_EMPTY,
            ));
        }
    }

    let connection = storage::create_database(&database)?;
    schema::create_v7_root(&connection)?;
    drop(connection);
    create_directories(root)
}

pub(crate) fn open_existing(root: &Path) -> Result<(), AppError> {
    storage::reset_artwork_root_cache();
    validate_existing_root(root)?;
    let database = locate_database(root)?;
    require_database_file(&database)?;

    // GUI 启动路由已确认 v7。这里只验证根库，以便单作品库损坏不拖垮整仓；headless 仍允许旧版迁移。
    // 投影重放失败只记日志，待处理行仍在，下次打开或后台修复会继续收敛。
    if storage::is_split_repository(root)? {
        schema::validate_v7_root(root)?;
        create_directories(root)?;
        if let Err(error) = crate::projection::replay_all(root) {
            log::warn!("启动投影重放失败，待下次打开或后台修复继续：{error}");
        }
        return Ok(());
    }

    let mut connection = storage::open_repository(root)?;
    schema::migrate(&mut connection)?;
    schema::validate(&connection)?;
    schema::validate_repository_semantics(&connection, root)?;
    create_directories(root)
}

pub(crate) fn check_existing(root: &Path) -> Result<(), AppError> {
    validate_existing_root(root)?;
    let database = database_path(root);
    require_database_file(&database)?;
    let connection = storage::open_repository(root)?;
    // v7 的完整校验已在首次打开时做过；轻量检查只确认根库格式与版本仍是当前值。
    if storage::repository_schema_version(root)? == storage::SPLIT_SCHEMA_VERSION {
        return Ok(());
    }
    schema::validate_current(&connection)
}

/// 保存新仓库路径前的只读探测：不创建目录，不改名备用库，也不触碰 schema。
pub(crate) fn inspect_path(root: &Path) -> Result<RepositoryPathState, AppError> {
    validate_repository_root(root)?;
    let metadata = match fs::metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RepositoryPathState::Missing);
        }
        Err(error) => {
            return Err(
                AppError::io(keys::errors::library::repository::discovery::INSPECT_PATH)
                    .with_param("error", error),
            )
        }
    };
    if !metadata.is_dir() {
        return Ok(RepositoryPathState::NotDirectory);
    }
    if has_repository_database(root)? {
        return Ok(RepositoryPathState::Repository);
    }
    for entry in fs::read_dir(root).map_err(|error| {
        AppError::io(keys::errors::library::repository::discovery::initialize_v7::READ_REPOSITORY_ENTRY_FAILED)
            .with_param("error", error)
    })? {
        let path = entry
            .map_err(|error| {
                AppError::io(keys::errors::library::repository::discovery::initialize_v7::READ_REPOSITORY_ENTRY_FAILED)
                    .with_param("error", error)
            })?
            .path();
        if !is_runtime_artifact(root, &path) {
            return Ok(RepositoryPathState::NonRepositoryDirectory);
        }
    }
    Ok(RepositoryPathState::EmptyDirectory)
}

/// 标准文件名或任意备用文件名下是否已有一个可识别的作品数据库。只读打开，
/// 不执行 WAL 合并与改名——那些属于真正的打开流程。
fn has_repository_database(root: &Path) -> Result<bool, AppError> {
    let preferred = database_path(root);
    if preferred.is_file() && is_repository_database(&preferred) {
        return Ok(true);
    }
    for entry in fs::read_dir(root).map_err(|error| {
        AppError::io(keys::errors::library::repository::discovery::initialize_v7::READ_REPOSITORY_ENTRY_FAILED)
            .with_param("error", error)
    })? {
        let path = entry
            .map_err(|error| {
                AppError::io(keys::errors::library::repository::discovery::initialize_v7::READ_REPOSITORY_ENTRY_FAILED)
                    .with_param("error", error)
            })?
            .path();
        if path == preferred || is_runtime_artifact(root, &path) {
            continue;
        }
        if path.extension().and_then(|value| value.to_str()) == Some("sqlite3")
            && is_repository_database(&path)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_repository_database(path: &Path) -> bool {
    let Ok(connection) = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return false;
    };
    let format = connection
        .query_row(
            "SELECT value FROM repository_meta WHERE key = 'format'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional();
    matches!(format, Ok(Some(format)) if format == schema::REPOSITORY_FORMAT)
}

fn validate_existing_root(root: &Path) -> Result<(), AppError> {
    validate_repository_root(root)?;
    if !root.exists() {
        return Err(AppError::not_found(
            keys::errors::library::repository::discovery::VALIDATE_EXISTING_ROOT,
        ));
    }
    if !root.is_dir() {
        return Err(AppError::internal(
            keys::errors::app::settings::model::validate_settings::REPOSITORY_PATH_NOT_FOLDER,
        ));
    }
    Ok(())
}

fn require_database_file(database: &Path) -> Result<(), AppError> {
    if !database.exists()
        || database
            .metadata()
            .map(|metadata| metadata.len() == 0)
            .unwrap_or(true)
    {
        return Err(AppError::internal(
            keys::errors::library::repository::discovery::REQUIRE_DATABASE_FILE,
        )
        .with_param("path", display_path(database)));
    }
    Ok(())
}

fn locate_database(root: &Path) -> Result<PathBuf, AppError> {
    let preferred = database_path(root);
    if preferred.exists()
        && preferred
            .metadata()
            .map(|metadata| metadata.len() > 0)
            .unwrap_or(false)
    {
        return Ok(preferred);
    }

    let mut candidates = Vec::new();
    for entry in fs::read_dir(root).map_err(|error| {
        AppError::io(keys::errors::library::repository::discovery::LOCATE_DATABASE)
            .with_param("error", error)
    })? {
        let path = entry
            .map_err(|error| {
                AppError::io(keys::errors::library::repository::discovery::initialize_v7::READ_REPOSITORY_ENTRY_FAILED)
                    .with_param("error", error)
            })?
            .path();
        // 跨进程 owner lock 的锁库也是 `.sqlite3`，但它不是作品数据库；初始化时
        // 它已经存在，不能参与备用数据库发现。
        if is_runtime_artifact(root, &path) {
            continue;
        }
        if path.extension().and_then(|value| value.to_str()) == Some("sqlite3") {
            candidates.push(path);
        }
    }

    for candidate in candidates {
        if candidate == preferred {
            continue;
        }
        let matches_repository = {
            let connection =
                match Connection::open_with_flags(&candidate, OpenFlags::SQLITE_OPEN_READ_WRITE) {
                    Ok(connection) => connection,
                    Err(_) => continue,
                };
            let format = connection
                .query_row(
                    "SELECT value FROM repository_meta WHERE key = 'format'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .optional();
            let matches = format.ok().flatten().as_deref() == Some(schema::REPOSITORY_FORMAT);
            if matches {
                let busy: i64 = connection
                    .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
                    .map_err(|error| {
                        AppError::internal(
                            keys::errors::library::repository::discovery::locate_database::MERGE_SIDECAR_FILES_FAILED,
                        )
                        .with_param("path", display_path(&candidate))
                        .with_param("error", error)
                    })?;
                if busy != 0 {
                    return Err(AppError::internal(
                        keys::errors::library::repository::discovery::locate_database::FALLBACK_DATABASE_IN_USE,
                    )
                    .with_param("path", display_path(&candidate)));
                }
            }
            matches
        };
        if matches_repository {
            remove_sqlite_sidecars(&candidate)?;
            if preferred.exists()
                && preferred
                    .metadata()
                    .map(|metadata| metadata.len() == 0)
                    .unwrap_or(false)
            {
                fs::remove_file(&preferred).map_err(|error| {
                    AppError::internal(
                        keys::errors::library::repository::discovery::locate_database::REMOVE_EMPTY_DATABASE_PLACEHOLDER_FAILED,
                    )
                    .with_param("error", error)
                })?;
                remove_sqlite_sidecars(&preferred)?;
            }
            fs::rename(&candidate, &preferred).map_err(|error| {
                AppError::internal(
                    keys::errors::library::repository::discovery::locate_database::MIGRATE_DISCOVERED_DATABASE_FAILED,
                )
                .with_param("path", display_path(&candidate))
                .with_param("error", error)
            })?;
            return Ok(preferred);
        }
    }

    if preferred.exists() {
        Ok(preferred)
    } else {
        let mut has_repository_content = false;
        for entry in fs::read_dir(root).map_err(|error| {
            AppError::io(keys::errors::library::repository::discovery::LOCATE_DATABASE)
                .with_param("error", error)
        })? {
            let entry = entry.map_err(|error| {
                AppError::io(keys::errors::library::repository::discovery::LOCATE_DATABASE)
                    .with_param("error", error)
            })?;
            if !is_runtime_artifact(root, &entry.path()) {
                has_repository_content = true;
                break;
            }
        }
        if has_repository_content {
            Err(AppError::internal(
                keys::errors::library::repository::discovery::locate_database::FOLDER_NO_READABLE_DATABASE,
            ))
        } else {
            Ok(preferred)
        }
    }
}

/// 仓库根目录下的锁库、锁日志与 owner 元数据是进程级运行时文件，不参与
/// 「是否为作品数据库 / 目录是否非空」的判定。
fn is_runtime_artifact(root: &Path, path: &Path) -> bool {
    let relative = path.strip_prefix(root).unwrap_or(path);
    crate::repository_lock::is_runtime_artifact(relative)
}

fn remove_sqlite_sidecars(database: &Path) -> Result<(), AppError> {
    // 主文件是数据库本身；清单与 `database_files` 同一来源，含 `-journal`。
    for sidecar in storage::database_files(database).into_iter().skip(1) {
        match fs::remove_file(&sidecar) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(AppError::internal(
                    keys::errors::library::repository::discovery::REMOVE_SQLITE_SIDECARS,
                )
                .with_param("path", display_path(&sidecar))
                .with_param("error", error))
            }
        }
    }
    Ok(())
}

#[cfg(test)]
fn sqlite_sidecar_path(database: &Path, suffix: &str) -> PathBuf {
    let mut value = database.as_os_str().to_os_string();
    value.push(suffix);
    PathBuf::from(value)
}

fn validate_repository_root(root: &Path) -> Result<(), AppError> {
    if !root.is_absolute() {
        return Err(AppError::invalid_input(
            keys::errors::app::settings::model::validate_settings::REPOSITORY_PATH_NOT_ABSOLUTE,
        ));
    }
    if root.parent().is_none() || root.file_name().is_none() {
        return Err(AppError::internal(
            keys::errors::app::settings::model::validate_settings::REPOSITORY_PATH_DISK_ROOT,
        ));
    }
    Ok(())
}

fn create_directories(root: &Path) -> Result<(), AppError> {
    for relative in ["artworks", "temp"] {
        fs::create_dir_all(root.join(relative)).map_err(|error| {
            AppError::io(keys::errors::library::repository::discovery::CREATE_DIRECTORIES)
                .with_param("relative", relative)
                .with_param("error", error)
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{open, test_support::Fixture};
    use super::*;
    use rusqlite::params;

    #[test]
    fn opening_empty_configured_repository_does_not_reinitialize_it() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        fs::create_dir(&root).unwrap();
        let database = database_path(&root);

        let error = open_existing(&root).unwrap_err();

        assert!(error.contains_key(
            crate::i18n::keys::errors::library::repository::discovery::REQUIRE_DATABASE_FILE
        ));
        assert!(!database.exists());
    }

    #[test]
    fn opening_repository_rejects_invalid_ids_and_traversal_paths() {
        let fixture = Fixture::new();
        let connection = open(&fixture.root).unwrap();
        connection
            .execute(
                "INSERT INTO pending_file_cleanup
                 (id, path_kind, path, reason, created_ms)
                 VALUES ('not-a-uuid', 'repository_file', 'artworks/file.bin', 'test', 0)",
                [],
            )
            .unwrap();
        drop(connection);

        let id_error = open_existing(&fixture.root).unwrap_err();
        assert!(
            id_error.contains_key(crate::i18n::keys::errors::storage::VALIDATE_UUID),
            "{id_error}"
        );

        let connection = open(&fixture.root).unwrap();
        connection
            .execute(
                "UPDATE pending_file_cleanup SET id = ?1, path = '../outside.bin'",
                [storage::new_id()],
            )
            .unwrap();
        drop(connection);

        let path_error = open_existing(&fixture.root).unwrap_err();
        assert!(
            path_error.contains_key(crate::i18n::keys::errors::library::schema::validate::validate_repository_semantics::INVALID_VALUE),
            "{path_error}"
        );
    }

    /// 检查点父节点名下的边按设计登记空路径（`delta_path = ''`），表示该边没有
    /// 反向增量可读。空串不是路径，打开仓库时不能被当成非法相对路径拒绝。
    #[test]
    fn opening_repository_accepts_a_blank_edge_delta_path() {
        let fixture = Fixture::new();
        let connection = open(&fixture.root).unwrap();
        let root_id = storage::new_id();
        let head_id = storage::new_id();
        let digest = "A".repeat(64);
        let artwork_directory = format!("artworks/{}", fixture.artwork.artwork_id);
        let nodes = [
            (
                root_id.clone(),
                None,
                format!("{artwork_directory}/snapshots/{root_id}.lbc"),
            ),
            (
                head_id.clone(),
                Some(root_id.clone()),
                format!("{artwork_directory}/snapshots/{head_id}.lbc"),
            ),
        ];
        for (id, parent_id, snapshot_path) in &nodes {
            connection
                .execute(
                    "INSERT INTO history_nodes
                     (id, artwork_id, created_on_branch_id, parent_id, title, note, commit_kind,
                      is_checkpoint, created_ms, logical_size, chunk_file_size, sha256, chunk_count,
                      snapshot_path, delta_path)
                     VALUES (?1, ?2, ?3, ?4, '节点', '', 'manual', 1, 0, 10, 20, ?5, 1, ?6, NULL)",
                    params![
                        id,
                        fixture.artwork.artwork_id,
                        fixture.artwork.branch_id,
                        parent_id,
                        digest,
                        snapshot_path
                    ],
                )
                .unwrap();
        }
        connection
            .execute(
                "INSERT INTO history_edges (child_history_id, parent_history_id, delta_path, delta_size)
                 VALUES (?1, ?2, '', 0)",
                params![head_id, root_id],
            )
            .unwrap();
        drop(connection);

        open_existing(&fixture.root).unwrap();

        // 跳过空串不等于放过越界路径：边上的真实非法路径仍要被拒绝。
        let connection = open(&fixture.root).unwrap();
        connection
            .execute(
                "UPDATE history_edges SET delta_path = '../outside.lbd' WHERE child_history_id = ?1",
                params![head_id],
            )
            .unwrap();
        drop(connection);

        let error = open_existing(&fixture.root).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::library::schema::validate::validate_repository_semantics::INVALID_VALUE),
            "{error}"
        );
    }

    #[test]
    fn opening_repository_rejects_a_crafted_branch_source_path() {
        let fixture = Fixture::new();
        let connection = open(&fixture.root).unwrap();
        // 设备命名空间：读取侧必须拒绝，「打开他人构造的仓库」不能换来一条对设备
        // 对象的路径。
        connection
            .execute(
                "UPDATE branches SET source_path = ?1, source_path_key = ?1",
                [r"\\.\PhysicalDrive0"],
            )
            .unwrap();
        drop(connection);
        let device_error = open_existing(&fixture.root).unwrap_err();
        assert!(
            device_error
                .contains_key(crate::i18n::keys::errors::platform::path::ENSURE_NOT_DEVICE_PATH),
            "{device_error}"
        );

        // 仓库内部路径同样拒绝；网络位置（NAS）放行，打开不因网络路径失败。
        let inside = fixture.root.join("artworks").join("artwork.bin");
        let connection = open(&fixture.root).unwrap();
        connection
            .execute(
                "UPDATE branches SET source_path = ?1, source_path_key = ?1",
                [display_path(&inside)],
            )
            .unwrap();
        drop(connection);
        let inside_error = open_existing(&fixture.root).unwrap_err();
        assert!(
            inside_error.contains_key(crate::i18n::keys::errors::storage::validate_branch_source_path::PATH_INSIDE_REPOSITORY),
            "{inside_error}"
        );

        let connection = open(&fixture.root).unwrap();
        connection
            .execute(
                "UPDATE branches SET source_path = ?1, source_path_key = ?1",
                [r"\\nas\share\artwork.bin"],
            )
            .unwrap();
        drop(connection);
        open_existing(&fixture.root).unwrap();
    }

    #[test]
    fn inspects_repository_path_states_without_creating_anything() {
        let directory = tempfile::tempdir().unwrap();

        let missing = directory.path().join("missing");
        assert_eq!(
            inspect_path(&missing).unwrap(),
            RepositoryPathState::Missing
        );
        assert!(!missing.exists());

        let file = directory.path().join("file.txt");
        fs::write(&file, b"not a directory").unwrap();
        assert_eq!(
            inspect_path(&file).unwrap(),
            RepositoryPathState::NotDirectory
        );

        let empty = directory.path().join("empty");
        fs::create_dir(&empty).unwrap();
        assert_eq!(
            inspect_path(&empty).unwrap(),
            RepositoryPathState::EmptyDirectory
        );
        assert!(!database_path(&empty).exists());

        let occupied = directory.path().join("occupied");
        fs::create_dir(&occupied).unwrap();
        fs::write(occupied.join("notes.txt"), b"not a repository").unwrap();
        assert_eq!(
            inspect_path(&occupied).unwrap(),
            RepositoryPathState::NonRepositoryDirectory
        );

        let repository = directory.path().join("repository");
        initialize(&repository).unwrap();
        assert_eq!(
            inspect_path(&repository).unwrap(),
            RepositoryPathState::Repository
        );
    }

    #[test]
    fn inspection_recognizes_a_migratable_alternate_database_name() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        initialize(&root).unwrap();
        fs::rename(database_path(&root), root.join("legacy.sqlite3")).unwrap();

        assert_eq!(
            inspect_path(&root).unwrap(),
            RepositoryPathState::Repository
        );
        // 探测本身不做改名。
        assert!(!database_path(&root).exists());
        assert!(root.join("legacy.sqlite3").is_file());
    }

    #[test]
    fn inspection_ignores_runtime_lock_artifacts_when_checking_emptiness() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        fs::create_dir(&root).unwrap();
        let guard =
            crate::repository_lock::RepositoryOwnerLock::acquire(&root, "gui", "settings:inspect")
                .unwrap();

        assert_eq!(
            inspect_path(&root).unwrap(),
            RepositoryPathState::EmptyDirectory
        );
        drop(guard);
    }

    #[test]
    fn discovers_and_renames_alternate_repository_database() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        initialize(&root).unwrap();
        let preferred = database_path(&root);
        let alternate = root.join("legacy.sqlite3");
        fs::rename(&preferred, &alternate).unwrap();

        open_existing(&root).unwrap();

        assert!(preferred.is_file());
        assert!(!alternate.exists());
    }

    #[test]
    fn alternate_repository_migration_checkpoints_committed_wal() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        initialize(&root).unwrap();
        let preferred = database_path(&root);
        let alternate = root.join("legacy.sqlite3");
        let preferred_wal = sqlite_sidecar_path(&preferred, "-wal");
        let alternate_wal = sqlite_sidecar_path(&alternate, "-wal");
        let group_id = storage::new_id();

        let connection = storage::open_repository(&root).unwrap();
        connection
            .execute_batch("PRAGMA wal_autocheckpoint = 0;")
            .unwrap();
        connection
            .execute(
                "INSERT INTO library_nodes
                   (id, parent_id, kind, title, position, created_ms, updated_ms)
                 VALUES (?1, NULL, 'group', 'Recovered from WAL', 0, 1, 1)",
                [&group_id],
            )
            .unwrap();
        assert!(preferred_wal.is_file());
        fs::copy(&preferred, &alternate).unwrap();
        fs::copy(&preferred_wal, &alternate_wal).unwrap();
        drop(connection);
        remove_sqlite_sidecars(&preferred).unwrap();
        fs::remove_file(&preferred).unwrap();

        open_existing(&root).unwrap();

        let recovered: i64 = storage::open_repository(&root)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM library_nodes WHERE id = ?1",
                [&group_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(recovered, 1);
        assert!(!alternate_wal.exists());
    }

    #[test]
    fn owner_lock_runtime_artifacts_do_not_block_initialization() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        fs::create_dir(&root).unwrap();
        // 首次配置仓库时，owner lock 先于 initialize 创建锁库与 owner 元数据。
        let guard =
            crate::repository_lock::RepositoryOwnerLock::acquire(&root, "gui", "settings:switch")
                .unwrap();
        initialize(&root).expect("运行时锁文件不应让新仓库被判为不可初始化");
        assert!(database_path(&root).is_file());
        drop(guard);
    }

    #[test]
    fn initializes_current_schema() {
        let fixture = Fixture::new();
        let connection = open(&fixture.root).unwrap();
        let version: i64 = connection
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM repository_meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let cleanup_table: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type = 'table' AND name = 'pending_file_cleanup')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let branch_columns: Vec<String> = {
            let mut statement = connection.prepare("PRAGMA table_info(branches)").unwrap();
            statement
                .query_map([], |row| row.get(1))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let defaults: (i64, i64, i64) = connection
            .query_row(
                "SELECT consecutive_backup_failures, backup_retry_at_ms IS NULL,
                        backup_disable_notice_pending
                 FROM branches WHERE id = ?1",
                [&fixture.artwork.branch_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(version, crate::library::schema::SCHEMA_VERSION);
        assert!(cleanup_table);
        for column in [
            "consecutive_backup_failures",
            "backup_retry_at_ms",
            "backup_disable_notice_pending",
            "backup_quick_enabled",
            "last_source_size",
            "last_source_modified_ms",
        ] {
            assert!(branch_columns.iter().any(|item| item == column), "{column}");
        }
        for column in ["verified_history_id", "verified_ms", "verify_error"] {
            assert!(
                !branch_columns.iter().any(|item| item == column),
                "{column}"
            );
        }
        let node_columns: Vec<String> = {
            let mut statement = connection
                .prepare("PRAGMA table_info(history_nodes)")
                .unwrap();
            statement
                .query_map([], |row| row.get(1))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        for column in [
            "thumbnail",
            "thumbnail_version",
            "verified_ms",
            "verify_error",
        ] {
            assert!(node_columns.iter().any(|item| item == column), "{column}");
        }
        assert_eq!(defaults, (0, 1, 0));
        open_existing(&fixture.root).unwrap();
    }
}
