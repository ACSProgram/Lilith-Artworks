//! 导入作品文件夹：空目录新建、已有作品库认领、旧版本目录拒绝。
//!
//! 入口是作品列表的右键菜单。选中的目录按内容分四种（空目录 / 作品目录 / 旧版本
//! 作品目录 / 其它），判定只看目录里的内容，不根据目录名猜。认领与就地新建都先取
//! 目标目录的作品根锁（另一个仓库可能同时操作同一目录），成功后才写根库；任何一步
//! 失败都不在目标目录里留下作品数据，也不写入半截根库记录。作品锁库是运行时文件，
//! 进入认领/新建阶段后可能留在目录里，不属于作品数据。

use std::{
    fs,
    path::{Path, PathBuf},
};

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};

use crate::error::{keys, AppError};
use crate::i18n::Locale;
use crate::{cleanup, platform::path::storage_root_key, projection, repository_lock, storage};

use super::super::model::LibraryTree;
use super::tree::{ensure_group_parent, list_tree, next_position};

/// 旧版本作品目录的载荷特征：没有 `artwork.sqlite3`，但有这些受管条目的残留。
const LEGACY_PAYLOAD_ENTRIES: [&str; 5] = ["snapshots", "deltas", "artifacts", "boards", "temp"];

/// 导入作品文件夹并返回新的作品树。`locale` 只影响就地新建时那条默认分支的标题语言：
/// 标题落库后就是用户数据，切换语言不回写、存量作品不迁移。
pub(crate) fn import_artwork_and_list_with_locale(
    root: &Path,
    parent_id: Option<&str>,
    directory: &Path,
    backup_quick_enabled: bool,
    locale: Locale,
) -> Result<LibraryTree, AppError> {
    import_artwork_with_locale(root, parent_id, directory, backup_quick_enabled, locale)?;
    list_tree(root)
}

/// 导入一个作品文件夹，返回新作品 ID。
pub(crate) fn import_artwork_with_locale(
    root: &Path,
    parent_id: Option<&str>,
    directory: &Path,
    backup_quick_enabled: bool,
    locale: Locale,
) -> Result<String, AppError> {
    if storage::repository_schema_version(root)? != storage::SPLIT_SCHEMA_VERSION {
        return Err(AppError::repository_invalid(
            keys::errors::library::repository::import::import_artwork::REPOSITORY_NOT_SPLIT_FORMAT,
        ));
    }
    let metadata = fs::metadata(directory).map_err(|error| {
        AppError::io(keys::errors::library::repository::external_admin::SCAN_CANDIDATE_DIRECTORIES)
            .with_param("error", error)
    })?;
    if !metadata.is_dir() {
        return Err(AppError::internal(
            keys::errors::library::repository::import::IMPORT_ARTWORK,
        ));
    }
    let directory = directory.canonicalize().map_err(|error| {
        AppError::io(keys::errors::library::repository::import::import_artwork::ACCESS_SELECTED_FOLDER_FAILED)
            .with_param("error", error)
    })?;
    let directory_value = crate::platform::path::display_path(&directory);
    storage::validate_storage_root_candidate(root, &directory_value, keys::common::label::IMPORT)?;
    ensure_not_repository(directory.as_path())?;

    let entries = read_entries(&directory)?;
    if entries
        .iter()
        .any(|name| name == storage::ARTWORK_DATABASE_NAME)
    {
        return claim_existing_artwork(root, parent_id, &directory, &directory_value);
    }
    if entries.is_empty() {
        return create_artwork_in_place(
            root,
            parent_id,
            &directory,
            &directory_value,
            backup_quick_enabled,
            locale,
        );
    }
    if looks_like_legacy_artwork(&entries) {
        return Err(AppError::internal(
            keys::errors::library::repository::import::import_artwork::FOLDER_FROM_OLDER_REPOSITORY,
        ));
    }
    Err(AppError::internal(
        keys::errors::library::repository::import::import_artwork::FOLDER_NEITHER_EMPTY_NOR_DATABASE,
    ))
}

/// 目录内容是整仓时拒绝：否则会把仓库当成一个作品导入。
fn ensure_not_repository(directory: &Path) -> Result<(), AppError> {
    if directory.join(storage::DATABASE_NAME).is_file() {
        return Err(AppError::internal(
            keys::errors::library::repository::import::ENSURE_NOT_REPOSITORY,
        ));
    }
    Ok(())
}

/// 目录里的条目名（已忽略系统文件与作品锁的运行时文件）。
///
/// 运行时文件也忽略：一次失败的导入会在目录里留下锁库，若把它算成内容，这个
/// 空文件夹就再也导不进来了。非 UTF-8 名字记成空字符串：调用方只关心「有哪些
/// 名字」，而空名字既不匹配作品库、也让目录算作非空——宁可拒绝，也不把作品写进
/// 一个“看起来空”的目录。
fn read_entries(directory: &Path) -> Result<Vec<String>, AppError> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| {
        AppError::io(keys::errors::library::repository::external_admin::SCAN_CANDIDATE_DIRECTORIES)
            .with_param("error", error)
    })? {
        let entry = entry.map_err(|error| {
            AppError::io(
                keys::errors::library::repository::external_admin::SCAN_CANDIDATE_DIRECTORIES,
            )
            .with_param("error", error)
        })?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            entries.push(String::new());
            continue;
        };
        if storage::is_ignored_system_file(name)
            || repository_lock::is_artwork_runtime_artifact(name)
        {
            continue;
        }
        entries.push(name.to_owned());
    }
    Ok(entries)
}

fn looks_like_legacy_artwork(entries: &[String]) -> bool {
    entries.iter().any(|name| {
        LEGACY_PAYLOAD_ENTRIES
            .iter()
            .any(|legacy| name.eq_ignore_ascii_case(legacy))
    })
}

fn artwork_title(directory: &Path) -> Result<String, AppError> {
    let name = directory
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| {
            AppError::internal(keys::errors::library::repository::import::ARTWORK_TITLE)
        })?;
    storage::validate_title(name, keys::common::label::ARTWORK_TITLE).map_err(|error| {
        AppError::internal(
            keys::errors::library::repository::import::artwork_title::FOLDER_NAME_INVALID_TITLE,
        )
        .with_text_param("error", error.text())
    })?;
    Ok(name.trim().to_owned())
}

/// 空目录：直接在该目录新建作品库与首条分支，根库记 `storage_root`。
///
/// `locale` 决定首条分支的标题语言，与 `history::reset_artwork_history` 写出的那条同名
/// 分支取同一个 key；落库之后标题就是用户数据，不再随界面语言变化。
fn create_artwork_in_place(
    root: &Path,
    parent_id: Option<&str>,
    directory: &Path,
    directory_value: &str,
    backup_quick_enabled: bool,
    locale: Locale,
) -> Result<String, AppError> {
    // 导入也是“打开外置作品”：另一个仓库可能正在同一个目录里认领或新建，
    // 仓库 owner lock 覆盖不到别人的仓库，必须先按目标目录取作品根锁。
    // 作品库还没写出来，这里按文件夹取锁（`acquire_loose` 只允许导入新建与清理用）。
    let _artwork_lock =
        repository_lock::ArtworkLock::acquire_loose(directory, root, "library", "import:create")
            .map_err(|error| error.into_app_error())?;
    let artwork_id = storage::new_id();
    let branch_id = storage::new_id();
    let title = artwork_title(directory)?;
    let now = storage::now_ms()?;
    let database = directory.join(storage::ARTWORK_DATABASE_NAME);
    if database.exists() {
        return Err(AppError::internal(
            keys::errors::library::repository::import::CREATE_ARTWORK_IN_PLACE,
        ));
    }

    let created = (|| -> Result<(), AppError> {
        let connection = storage::create_database(&database)?;
        crate::library::schema::create_v7_artwork(&connection, &artwork_id)?;
        connection
            .execute(
                "INSERT INTO branches
                 (id, artwork_id, title, source_path, source_path_key, backup_quick_enabled,
                  created_ms, updated_ms)
                 VALUES (?1, ?2, ?3, '', '', ?4, ?5, ?5)",
                params![
                    branch_id,
                    artwork_id,
                    // 与 `history::default_branch_title` 同一条 key：就地新建的首条分支与重置
                    // 写出的分支同名，改文案必须同批改。
                    crate::i18n::catalog::text_of(
                        locale,
                        keys::common::label::DEFAULT_BRANCH_TITLE,
                    ),
                    i64::from(backup_quick_enabled),
                    now
                ],
            )
            .map_err(storage::database_error)?;
        Ok(())
    })();
    if let Err(error) = created {
        // 目录原本是空的：这里只清理本次写出的作品库文件。
        return Err(discard_half_built_database(error, &database));
    }

    let root_result = write_root_rows(
        root,
        parent_id,
        &artwork_id,
        &title,
        Some(directory_value),
        now,
    );
    if let Err(error) = root_result {
        // 根库拒绝（已有作品占用同一位置、位置互相嵌套等）原样保留错误码：只把
        // 「作品库清理结论」补进文案，不能把冲突降级成内部错误。
        return Err(discard_half_built_database(error, &database));
    }

    if let Err(error) = projection::rebuild_branch_index(root, &artwork_id) {
        // 投影滞后不影响导入成功：树仍可见，下一次打开或启动会收敛。
        log::warn!("导入作品 {artwork_id} 后投影重建失败，待重放：{error}");
    }
    // 作品库创建时写首条分支会留下一条待投影行；重建完投影后再把 outbox 排空，
    // 同时清掉根库脏标记。失败只记日志，标记保持脏，下次打开继续收敛。
    match storage::ArtworkHandle::new(root, &artwork_id) {
        Ok(handle) => projection::apply_after_write_history(&handle),
        Err(error) => log::warn!("导入作品 {artwork_id} 后无法解析句柄，保留脏标记：{error}"),
    }
    Ok(artwork_id)
}

/// 空目录新建中途失败：删掉本次写出的作品库，把删除结果并进返回错误。
///
/// 删不掉时不能在用户的文件夹里留下半建作品库、却只返回原始原因——下一次选中同一个
/// 文件夹会走认领分支而不是空目录新建，用户还看不到是谁留在那里。残留路径写进错误里，
/// 提示手动删除后重试。
fn discard_half_built_database(error: AppError, database: &Path) -> AppError {
    match storage::remove_database_files(database, keys::common::label::NEW_ARTWORK_DATABASE) {
        Ok(()) => error,
        Err(cleanup) => {
            log::warn!("{cleanup}");
            let detail = error.text().clone();
            let cleanup_detail = cleanup.text().clone();
            error
                .with_key(keys::errors::library::repository::import::DISCARD_HALF_BUILT_DATABASE)
                .with_text_param("error", &detail)
                .with_text_param("cleanup", &cleanup_detail)
        }
    }
}

/// 已有作品库：校验身份与版本后认领，按作品库分支重建根库投影。
fn claim_existing_artwork(
    root: &Path,
    parent_id: Option<&str>,
    directory: &Path,
    directory_value: &str,
) -> Result<String, AppError> {
    // 认领会打开并 checkpoint 作品库，等于一次写：先取作品根锁，另一个仓库
    // 同时认领或写入同一目录时立即拒绝，而不是并发改同一个 artwork.sqlite3。
    let database = directory.join(storage::ARTWORK_DATABASE_NAME);
    // 与离线口径同一处判定：目录与作品库都要在，作品库还必须是普通文件。
    if storage::probe_artwork_root(directory).is_err() {
        return Err(AppError::internal(
            keys::errors::library::repository::import::CLAIM_EXISTING_ARTWORK,
        ));
    }
    let _artwork_lock =
        repository_lock::ArtworkLock::acquire(directory, root, "library", "import:claim")
            .map_err(|error| error.into_app_error())?;
    // 先记下 sidecar 是否原本存在，再打开作品库：SQLite 可能为读写打开新建它们。
    let session = ClaimSession::open(&database)?;
    let connection = session.connection();
    let artwork_id = read_artwork_identity(connection)?;
    storage::validate_uuid(
        &artwork_id,
        keys::common::label::ARTWORK_DATABASE_ARTWORK_ID,
    )?;
    let root_version = storage::repository_schema_version(root)?;
    // 身份刚从这里读出来，核对必然通过；真正要挡的是版本不一致。版本方向是仓库
    // 失效，不是输入问题：调用方据此给出 `repository_invalid`。
    storage::verify_artwork_database(connection, &artwork_id, Some(root_version)).map_err(
        |error| {
            error.retext(
                keys::errors::library::repository::import::VERIFY_ARTWORK_DATABASE_UNCHANGED,
                "error",
            )
        },
    )?;
    ensure_consistent_artwork(connection, &artwork_id)?;
    let title = artwork_title(directory)?;
    let now = storage::now_ms()?;

    // 收尾由 `ClaimSession` 在所有退出路径上执行：被拒绝的目录不能留下本次打开
    // 新建的 sidecar。
    write_claim_rows(
        root,
        parent_id,
        directory_value,
        &artwork_id,
        &title,
        now,
        connection,
    )?;
    drop(session);
    storage::invalidate_artwork_roots(root);
    // 认领只重建投影、不消费 outbox；把作品库里可能带过来的待投影行排空并清掉
    // 脏标记。失败只记日志，标记保持脏，下次打开继续收敛。
    match storage::ArtworkHandle::new(root, &artwork_id) {
        Ok(handle) => projection::apply_after_write_history(&handle),
        Err(error) => log::warn!("认领作品 {artwork_id} 后无法解析句柄，保留脏标记：{error}"),
    }
    Ok(artwork_id)
}

/// 认领成功时要写的根库记录，全部在同一个事务里。
fn write_claim_rows(
    root: &Path,
    parent_id: Option<&str>,
    directory_value: &str,
    artwork_id: &str,
    title: &str,
    now: i64,
    artwork_connection: &Connection,
) -> Result<(), AppError> {
    let mut root_connection = storage::open_repository(root)?;
    let transaction = root_connection
        .transaction()
        .map_err(storage::database_error)?;
    for (existing_id, existing_root) in load_existing_storage_roots(&transaction)? {
        if existing_id == artwork_id {
            return Err(AppError::conflict(
                keys::errors::library::repository::import::WRITE_CLAIM_ROWS,
            ));
        }
        if let Some(existing_root) = existing_root {
            ensure_distinct_location(artwork_id, directory_value, &existing_id, &existing_root)?;
        }
    }
    ensure_group_parent(&transaction, parent_id)?;
    let position = next_position(&transaction, parent_id)?;
    transaction
        .execute(
            "INSERT INTO library_nodes
             (id, parent_id, kind, title, position, created_ms, updated_ms)
             VALUES (?1, ?2, 'artwork', ?3, ?4, ?5, ?5)",
            params![artwork_id, parent_id, title, position, now],
        )
        .map_err(storage::database_error)?;
    transaction
        .execute(
            "INSERT INTO artworks (id, created_ms, updated_ms, storage_root)
             VALUES (?1, ?2, ?2, ?3)",
            params![artwork_id, now, directory_value],
        )
        .map_err(storage::database_error)?;
    // 认领的作品可能已带分支与认证记录：两份根库投影都要按作品库重建，
    // 否则认证搜索会一直漏掉它，直到用户手动重建索引。
    crate::projection::mark_dirty_in_transaction(&transaction, artwork_id)?;
    projection::write_branch_index(&transaction, artwork_connection, artwork_id)?;
    projection::write_certification_index(&transaction, artwork_connection, artwork_id)?;
    discard_stale_external_cleanup(&transaction, directory_value, "文件夹已重新导入")?;
    transaction.commit().map_err(storage::database_error)?;
    Ok(())
}

/// 作品库的 sidecar 路径，以及它们是否在本次认领前就已存在。
///
/// 清单直接取 [`storage::database_files`] 去掉主文件：`-journal` 也是 SQLite 可能
/// 新建的残留，认领被拒绝时同样不能留在用户的目录里。
fn claim_sidecars(database: &Path) -> Vec<(PathBuf, bool)> {
    storage::database_files(database)
        .into_iter()
        .skip(1)
        .map(|path| {
            let existed = path.exists();
            (path, existed)
        })
        .collect()
}

/// 认领期间的连接与 sidecar 快照，`Drop` 时统一收尾。
///
/// `open_for_claim` 在只读打开失败时会回退到读写打开，SQLite 可能为此新建 `-wal`、
/// `-shm` 或 `-journal`。身份、版本、一致性等校验都在打开之后，任何一处拒绝都不能把
/// 这些本次新建的文件留在用户的目录里；用 guard 而不是在每个返回点重复收尾，避免以后
/// 新增校验时又漏一条路径。
struct ClaimSession {
    connection: Option<Connection>,
    sidecars: Vec<(PathBuf, bool)>,
}

impl ClaimSession {
    fn open(database: &Path) -> Result<Self, AppError> {
        let sidecars = claim_sidecars(database);
        let connection = open_for_claim(database)?;
        Ok(Self {
            connection: Some(connection),
            sidecars,
        })
    }

    fn connection(&self) -> &Connection {
        self.connection
            .as_ref()
            .expect("认领会话在 Drop 之前一直持有连接")
    }
}

impl Drop for ClaimSession {
    fn drop(&mut self) {
        let Some(connection) = self.connection.take() else {
            return;
        };
        checkpoint_and_drop_for_claim(connection, &self.sidecars);
    }
}

/// 认领结束时的收尾：先把 WAL 合回主库，再删除本次新建的 sidecar。
///
/// `PRAGMA wal_checkpoint` 失败（例如另一进程占用）时不删除，避免丢掉已提交的
/// WAL 内容；下一次正常关闭 SQLite 会自行收敛。
fn checkpoint_and_drop_for_claim(connection: Connection, sidecars: &[(PathBuf, bool)]) {
    let checkpointed = connection
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            row.get::<_, i64>(0)
        })
        .map(|busy| busy == 0)
        .unwrap_or(false);
    drop(connection);
    if checkpointed {
        for (path, existed_before) in sidecars {
            if !existed_before {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// 认领时读取作品库：只读打开，不建表、不迁移。带 `-wal` 的新库允许回退到读写
/// 打开（SQLite 需要 `-shm`），但不会写入任何业务数据。
fn open_for_claim(database: &Path) -> Result<Connection, AppError> {
    match Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(connection) => Ok(connection),
        Err(_) => storage::open_database(database),
    }
}

fn read_artwork_identity(connection: &Connection) -> Result<String, AppError> {
    let format = read_meta(connection, "format")?;
    if format != crate::library::schema::REPOSITORY_FORMAT {
        return Err(AppError::repository_invalid(
            keys::errors::library::repository::import::READ_ARTWORK_IDENTITY,
        ));
    }
    read_meta(connection, "artwork_id")
}

fn read_meta(connection: &Connection, key: &str) -> Result<String, AppError> {
    connection
        .query_row(
            "SELECT value FROM artwork_meta WHERE key = ?1",
            [key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| {
            let message = error.to_string();
            if message.contains("no such table: artwork_meta") {
                AppError::repository_invalid(
                    keys::errors::library::repository::import::MISSING_ARTWORK_META,
                )
            } else {
                AppError::internal(
                    keys::errors::library::repository::import::READ_ARTWORK_IDENTITY_FAILED,
                )
                .with_param("error", error)
            }
        })?
        .ok_or_else(|| {
            AppError::internal(keys::errors::library::repository::import::READ_META)
                .with_param("key", key)
        })
}

/// 认领前的完整性门槛：分支必须都属于这个作品，外键必须成立。
fn ensure_consistent_artwork(connection: &Connection, artwork_id: &str) -> Result<(), AppError> {
    let foreign_branches: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM branches WHERE artwork_id <> ?1",
            [artwork_id],
            |row| row.get(0),
        )
        .map_err(storage::database_error)?;
    if foreign_branches > 0 {
        return Err(AppError::internal(
            keys::errors::library::repository::import::ENSURE_CONSISTENT_ARTWORK,
        ));
    }
    let mut statement = connection
        .prepare("PRAGMA foreign_key_check")
        .map_err(storage::database_error)?;
    if statement.exists([]).map_err(storage::database_error)? {
        return Err(AppError::internal(
            keys::errors::library::repository::import::ensure_consistent_artwork::RECORD_ASSOCIATION_VERIFY_FAILED,
        ));
    }
    Ok(())
}

fn load_existing_storage_roots(
    transaction: &rusqlite::Transaction<'_>,
) -> Result<Vec<(String, Option<String>)>, AppError> {
    let mut statement = transaction
        .prepare("SELECT id, storage_root FROM artworks ORDER BY id")
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(rows)
}

/// 新位置不得与已有外置作品等价，也不得互相嵌套。
pub(crate) fn ensure_distinct_location(
    artwork_id: &str,
    candidate: &str,
    existing_id: &str,
    existing: &str,
) -> Result<(), AppError> {
    let candidate_key = storage_root_key(candidate);
    let existing_key = storage_root_key(existing);
    if candidate_key == existing_key {
        return Err(AppError::conflict(
            keys::errors::library::repository::import::ENSURE_DISTINCT_LOCATION,
        )
        .with_param("existingId", existing_id));
    }
    let separator = std::path::MAIN_SEPARATOR;
    if candidate_key.starts_with(&format!("{existing_key}{separator}"))
        || existing_key.starts_with(&format!("{candidate_key}{separator}"))
    {
        return Err(AppError::conflict(
            keys::errors::library::repository::import::ensure_distinct_location::ARTWORK_LOCATIONS_NESTED,
        )
        .with_param("artworkId", artwork_id)
        .with_param("existingId", existing_id));
    }
    Ok(())
}

/// 认领或就地新建一个外置作品时，丢弃指向同一文件夹的“清理受管数据”条目。
///
/// 这条太容易踩：清理失败留下的 `external_directory` 条目还指着文件夹，用户随后把
/// 同一份数据重新导入，下一次「重试清理」就会删掉刚认领回来的作品库与历史载荷。
/// 与 §15.6 的铁律同一口径——改变 `storage_root` 之前先处理该作品的待清理条目；
/// 这里没有可重放的对象，直接丢弃并记日志。`reason` 只进日志，说明为什么会丢弃。
pub(crate) fn discard_stale_external_cleanup(
    transaction: &rusqlite::Transaction<'_>,
    storage_root: &str,
    reason: &str,
) -> Result<(), AppError> {
    let key = storage_root_key(storage_root);
    let mut statement = transaction
        .prepare("SELECT id, path FROM pending_file_cleanup WHERE path_kind = ?1")
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([cleanup::EXTERNAL_DIRECTORY], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<(String, String)>, _>>()
        .map_err(storage::database_error)?;
    drop(statement);
    for (id, path) in rows {
        if storage_root_key(&path) != key {
            continue;
        }
        transaction
            .execute("DELETE FROM pending_file_cleanup WHERE id = ?1", [&id])
            .map_err(storage::database_error)?;
        log::info!("{reason}，丢弃指向它的旧清理条目：{path}");
    }
    Ok(())
}

fn write_root_rows(
    root: &Path,
    parent_id: Option<&str>,
    artwork_id: &str,
    title: &str,
    storage_root: Option<&str>,
    now: i64,
) -> Result<(), AppError> {
    let mut connection = storage::open_repository(root)?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    // 空目录新建也要挡住与已有外置作品等价或嵌套的位置：这类仓库下次打开会被
    // `validate_storage_roots` 判为非法，不能让导入先写进去再打不开。
    if let Some(candidate) = storage_root {
        for (existing_id, existing_root) in load_existing_storage_roots(&transaction)? {
            if let Some(existing_root) = existing_root {
                ensure_distinct_location(artwork_id, candidate, &existing_id, &existing_root)?;
            }
        }
    }
    ensure_group_parent(&transaction, parent_id)?;
    let position = next_position(&transaction, parent_id)?;
    transaction
        .execute(
            "INSERT INTO library_nodes
             (id, parent_id, kind, title, position, created_ms, updated_ms)
             VALUES (?1, ?2, 'artwork', ?3, ?4, ?5, ?5)",
            params![artwork_id, parent_id, title, position, now],
        )
        .map_err(storage::database_error)?;
    transaction
        .execute(
            "INSERT INTO artworks (id, created_ms, updated_ms, storage_root)
             VALUES (?1, ?2, ?2, ?3)",
            params![artwork_id, now, storage_root],
        )
        .map_err(storage::database_error)?;
    // 新建/认领的作品不走 outbox 之后的 apply 路径，必须在同一个根库事务里置脏；
    // 漏标会让该作品永久跳过重放。
    crate::projection::mark_dirty_in_transaction(&transaction, artwork_id)?;
    if let Some(storage_root) = storage_root {
        discard_stale_external_cleanup(&transaction, storage_root, "文件夹已重新导入")?;
    }
    transaction.commit().map_err(storage::database_error)?;
    storage::invalidate_artwork_roots(root);
    Ok(())
}

/// 测试便捷入口：默认分支标题按源语言落库，等价于传 `Locale::SOURCE`。生产路径一律调用
/// `import_artwork_with_locale` / `import_artwork_and_list_with_locale` 显式给出界面语言。
#[cfg(test)]
pub(crate) fn import_artwork(
    root: &Path,
    parent_id: Option<&str>,
    directory: &Path,
    backup_quick_enabled: bool,
) -> Result<String, AppError> {
    import_artwork_with_locale(
        root,
        parent_id,
        directory,
        backup_quick_enabled,
        Locale::SOURCE,
    )
}

#[cfg(test)]
pub(crate) fn import_artwork_and_list(
    root: &Path,
    parent_id: Option<&str>,
    directory: &Path,
    backup_quick_enabled: bool,
) -> Result<LibraryTree, AppError> {
    import_artwork_and_list_with_locale(
        root,
        parent_id,
        directory,
        backup_quick_enabled,
        Locale::SOURCE,
    )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::app::command_runtime::{CommandError, CommandErrorKind};
    use crate::library::schema::create_v7_artwork;
    use crate::library::test_support::SplitFixture;
    use crate::storage::{self, ArtworkHandle};

    fn external_artwork_directory(root: &Path, name: &str) -> PathBuf {
        let directory = root.join("..").join(name);
        fs::create_dir_all(&directory).unwrap();
        let canonical = directory.canonicalize().unwrap();
        PathBuf::from(crate::platform::path::display_path(&canonical))
    }

    /// 在外部目录里建一个空白作品库与若干分支，模拟另一个仓库导出的作品。
    fn seed_external_artwork(directory: &Path, artwork_id: &str, branch_titles: &[&str]) {
        fs::create_dir_all(directory).unwrap();
        let connection =
            storage::create_database(&directory.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
        create_v7_artwork(&connection, artwork_id).unwrap();
        for (index, title) in branch_titles.iter().enumerate() {
            connection
                .execute(
                    "INSERT INTO branches
                     (id, artwork_id, title, source_path, source_path_key, created_ms, updated_ms)
                     VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?5)",
                    rusqlite::params![
                        format!("branch-{index}"),
                        artwork_id,
                        title,
                        format!("C:/outside/{artwork_id}-{index}.psd"),
                        index as i64
                    ],
                )
                .unwrap();
        }
    }

    fn artwork_count(root: &Path) -> i64 {
        storage::open_repository(root)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM artworks", [], |row| row.get(0))
            .unwrap()
    }

    /// 目录里属于作品数据的条目数：锁库与侧车是本应用的运行时文件，不算“动了文件夹”。
    fn content_entry_count(directory: &Path) -> usize {
        fs::read_dir(directory)
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_none_or(|name| !repository_lock::is_artwork_runtime_artifact(name))
            })
            .count()
    }

    fn node<'a>(tree: &'a LibraryTree, id: &'a str) -> &'a crate::library::model::LibraryNode {
        tree.nodes.iter().find(|node| node.id == id).unwrap()
    }

    #[test]
    fn imports_an_empty_folder_as_an_external_artwork() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "new artwork");

        let tree = import_artwork_and_list(&fixture.root, None, &directory, false).unwrap();

        assert_eq!(tree.artwork_count, 2);
        let imported = tree
            .nodes
            .iter()
            .find(|node| node.id != fixture.artwork_id)
            .unwrap();
        let summary = imported.artwork.as_ref().unwrap();
        assert_eq!(
            summary.location,
            crate::library::model::ArtworkLocation::External
        );
        assert_eq!(
            summary.availability,
            crate::library::model::ArtworkAvailability::Ready
        );
        assert_eq!(
            summary.storage_root.as_deref(),
            Some(crate::platform::path::display_path(&directory).as_str())
        );
        assert_eq!(summary.branch_count, 1);
        assert!(directory.join(storage::ARTWORK_DATABASE_NAME).is_file());
        ArtworkHandle::new(&fixture.root, &imported.id)
            .unwrap()
            .open()
            .expect("导入后作品库应能打开");

        // 根库以外置位置为准，不清空缓存也要能解析到同一个物理根。
        assert_eq!(
            storage::artwork_directory(&fixture.root, &imported.id).unwrap(),
            directory
        );
    }

    #[test]
    fn claims_an_existing_artwork_database_without_touching_the_folder() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "claimed artwork");
        let artwork_id = storage::new_id();
        seed_external_artwork(&directory, &artwork_id, &["Main", "Second"]);
        let before = content_entry_count(&directory);

        let tree = import_artwork_and_list(&fixture.root, None, &directory, false).unwrap();

        assert_eq!(tree.artwork_count, 2);
        assert_eq!(content_entry_count(&directory), before);
        let summary = node(&tree, &artwork_id).artwork.as_ref().unwrap();
        assert_eq!(summary.branch_count, 2);
        let indexed: i64 = storage::open_repository(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM branch_index WHERE artwork_id = ?1",
                [&artwork_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexed, 2);
        ArtworkHandle::new(&fixture.root, &artwork_id)
            .unwrap()
            .open()
            .unwrap();

        // 同一个作品库不能被认领两次。
        let error = import_artwork(&fixture.root, None, &directory, false).unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::import::WRITE_CLAIM_ROWS
            ),
            "{error}"
        );
        assert_eq!(artwork_count(&fixture.root), 2);
    }

    #[test]
    fn claiming_rebuilds_the_certification_projection() {
        const ZERO_SHA256: &str =
            "0000000000000000000000000000000000000000000000000000000000000000";
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "certified artwork");
        let artwork_id = storage::new_id();
        seed_external_artwork(&directory, &artwork_id, &["Main"]);
        storage::open_database(&directory.join(storage::ARTWORK_DATABASE_NAME))
            .unwrap()
            .execute_batch(&format!(
                "INSERT INTO history_nodes
                   (id, artwork_id, created_on_branch_id, title, created_ms, logical_size,
                    chunk_file_size, sha256, chunk_count, snapshot_path)
                 VALUES ('history', '{artwork_id}', 'branch-0', 'First', 1, 1, 1,
                         '{ZERO_SHA256}', 1, 'snapshots/history.chunk');
                 INSERT INTO final_artifacts
                   (id, branch_id, history_id, source_path, source_sha256, media_type,
                    byte_size, created_ms)
                 VALUES ('artifact', 'branch-0', 'history', 'artworks/final.jpg',
                         '{ZERO_SHA256}', 'image/jpeg', 1, 1);
                 INSERT INTO certification_records
                   (id, final_artifact_id, branch_id, history_id, trustmark_enabled,
                    output_path, stored_path, output_sha256, output_bytes, title, creator,
                    rights_statement, authentication_content, created_ms)
                 VALUES ('record-1', 'artifact', 'branch-0', 'history', 1, 'artworks/final.jpg',
                         'artifacts/record-1.jpg', '{ZERO_SHA256}', 1, 'Title', 'Creator',
                         'Rights', 'Content', 1);"
            ))
            .unwrap();

        import_artwork_and_list(&fixture.root, None, &directory, false).unwrap();

        let indexed: i64 = storage::open_repository(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM certification_index WHERE artwork_id = ?1",
                [&artwork_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexed, 1, "认领后认证搜索必须能找到这个作品的记录");
    }

    /// 半建作品库删不掉时不能只返回原始原因：文件夹里会留下作品库文件，下一次选中
    /// 同一文件夹会走认领分支而不是空目录新建，而失败文案让用户以为那里什么都没有。
    ///
    /// 用不共享删除的句柄占住作品库来构造「删不掉」，与杀软或索引器占用同属一条失败
    /// 路径；Unix 允许删除仍被打开的文件，造不出同样的失败。
    #[test]
    fn a_half_built_database_that_cannot_be_removed_is_reported() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "hard to clean");
        let database = directory.join(storage::ARTWORK_DATABASE_NAME);
        fs::write(&database, b"half built").unwrap();
        let Ok(_blocker) = crate::platform::test_support::open_blocking_deletion(&database) else {
            return;
        };

        let error = discard_half_built_database(
            AppError::internal(keys::errors::library::repository::import::NEW_ARTWORK_FAILED),
            &database,
        );

        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::import::NEW_ARTWORK_FAILED
            ),
            "{error}"
        );
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::import::DISCARD_HALF_BUILT_DATABASE
            ),
            "{error}"
        );
    }

    #[test]
    fn rejects_a_legacy_artwork_folder() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "legacy artwork");
        fs::create_dir_all(directory.join("snapshots")).unwrap();

        let error = import_artwork(&fixture.root, None, &directory, false).unwrap_err();

        assert!(error.contains_key(crate::i18n::keys::errors::library::repository::import::import_artwork::FOLDER_FROM_OLDER_REPOSITORY), "{error}");
        assert_eq!(artwork_count(&fixture.root), 1);
    }

    #[test]
    fn rejects_a_non_empty_folder_without_a_database_without_writing() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "notes");
        fs::write(directory.join("notes.txt"), b"user file").unwrap();

        let error = import_artwork(&fixture.root, None, &directory, false).unwrap_err();

        assert!(error.contains_key(crate::i18n::keys::errors::library::repository::import::import_artwork::FOLDER_NEITHER_EMPTY_NOR_DATABASE), "{error}");
        assert_eq!(artwork_count(&fixture.root), 1);
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
    }

    #[test]
    fn rejects_a_repository_folder() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "another repository");
        fs::write(directory.join(storage::DATABASE_NAME), b"").unwrap();

        let error = import_artwork(&fixture.root, None, &directory, false).unwrap_err();

        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::import::ENSURE_NOT_REPOSITORY
            ),
            "{error}"
        );
        assert_eq!(artwork_count(&fixture.root), 1);
    }

    #[test]
    fn rejects_a_corrupt_artwork_database_without_writing() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "corrupt artwork");
        let database = directory.join(storage::ARTWORK_DATABASE_NAME);
        let connection = storage::create_database(&database).unwrap();
        connection
            .execute("CREATE TABLE unrelated (value TEXT)", [])
            .unwrap();
        drop(connection);

        let error = import_artwork(&fixture.root, None, &directory, false).unwrap_err();

        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::import::MISSING_ARTWORK_META
            ),
            "{error}"
        );
        assert_eq!(artwork_count(&fixture.root), 1);
    }

    #[test]
    fn ignored_system_files_still_count_as_an_empty_folder() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "system files");
        fs::write(directory.join("desktop.ini"), b"[.ShellClassInfo]").unwrap();
        fs::write(directory.join("Thumbs.db"), b"thumbs").unwrap();

        let tree = import_artwork_and_list(&fixture.root, None, &directory, false).unwrap();

        assert_eq!(tree.artwork_count, 2);
        assert!(directory.join(storage::ARTWORK_DATABASE_NAME).is_file());
        assert!(directory.join("desktop.ini").is_file());
    }

    #[test]
    fn import_rejects_a_parent_that_is_an_artwork() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "child artwork");

        let error = import_artwork(&fixture.root, Some(&fixture.artwork_id), &directory, false)
            .unwrap_err();

        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::tree::ENSURE_GROUP_PARENT
            ),
            "{error}"
        );
        assert_eq!(artwork_count(&fixture.root), 1);
        assert!(!directory.join(storage::ARTWORK_DATABASE_NAME).exists());
    }

    #[test]
    fn rejects_an_empty_folder_nested_inside_another_external_artwork() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "outer artwork");
        import_artwork(&fixture.root, None, &directory, false).unwrap();

        // 外置作品根里的空子目录：写进去会让两个作品的位置互相嵌套，仓库下次
        // 打开会判非法，因此导入必须直接拒绝。
        let nested = directory.join("nested");
        fs::create_dir_all(&nested).unwrap();
        let error = import_artwork(&fixture.root, None, &nested, false).unwrap_err();

        assert!(error.contains_key(crate::i18n::keys::errors::library::repository::import::ensure_distinct_location::ARTWORK_LOCATIONS_NESTED), "{error}");
        assert_eq!(artwork_count(&fixture.root), 2);
        assert!(!nested.join(storage::ARTWORK_DATABASE_NAME).exists());
    }

    #[test]
    fn claims_are_rejected_when_the_artwork_belongs_to_another_artwork() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "foreign branches");
        let artwork_id = storage::new_id();
        seed_external_artwork(&directory, &artwork_id, &["Main"]);
        let connection = Connection::open(directory.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
        connection
            .execute(
                "UPDATE branches SET artwork_id = '00000000-0000-4000-8000-0000000000ff'",
                [],
            )
            .unwrap();
        drop(connection);

        let error = import_artwork(&fixture.root, None, &directory, false).unwrap_err();

        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::import::ENSURE_CONSISTENT_ARTWORK
            ),
            "{error}"
        );
        assert_eq!(artwork_count(&fixture.root), 1);
    }

    /// 计划 §15.9 点名的场景：另一个仓库正在同一个目录里导入（持有作品根锁）时，
    /// 本仓库必须立即拒绝，不能让两边并发写同一个作品库。
    #[test]
    fn import_is_rejected_while_another_repository_holds_the_artwork_lock() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "busy artwork");
        let competitor =
            Connection::open(directory.join(repository_lock::ARTWORK_LOCK_FILE_NAME)).unwrap();
        competitor.execute_batch("BEGIN IMMEDIATE;").unwrap();

        let error = import_artwork(&fixture.root, None, &directory, false).unwrap_err();

        assert!(
            error.contains_key(crate::i18n::keys::errors::repository_lock::ARTWORK_BUSY),
            "导入必须按作品根锁立即拒绝：{error}"
        );
        assert_eq!(artwork_count(&fixture.root), 1);
        assert!(!directory.join(storage::ARTWORK_DATABASE_NAME).exists());
        competitor.execute_batch("ROLLBACK;").unwrap();
    }

    /// 清理失败留下的条目会指向文件夹；重新导入同一份数据后必须丢弃它，否则下一次
    /// 「重试清理」会删掉刚认领回来的作品库与历史载荷。
    #[test]
    fn reimporting_a_folder_discards_a_stale_cleanup_entry() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "reclaimed artwork");
        seed_external_artwork(&directory, &storage::new_id(), &["Main"]);
        import_artwork(&fixture.root, None, &directory, false).unwrap();
        let artwork_id: String = storage::open_repository(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT id FROM artworks WHERE storage_root IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();

        crate::library::trash_nodes(&fixture.root, std::slice::from_ref(&artwork_id)).unwrap();
        let cleanup_ids = crate::library::permanently_delete_trash(
            &fixture.root,
            std::slice::from_ref(&artwork_id),
            std::slice::from_ref(&artwork_id),
        )
        .unwrap();
        assert_eq!(cleanup_ids.len(), 1);
        let pending = crate::cleanup::list_pending(&fixture.root).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].path_kind, cleanup::EXTERNAL_DIRECTORY);

        import_artwork(&fixture.root, None, &directory, false).unwrap();

        assert!(
            crate::cleanup::list_pending(&fixture.root)
                .unwrap()
                .is_empty(),
            "重新导入后不能留下指向同一文件夹的清理条目"
        );
        assert!(directory.join(storage::ARTWORK_DATABASE_NAME).is_file());
    }

    /// 同一个文件夹里带尾分隔符的记录也要能丢弃：等价路径只差一个 `\` 时，
    /// 漏掉的那条会在下一次「重试清理」删掉刚认领的作品数据。
    #[test]
    fn reimporting_discards_a_stale_cleanup_entry_with_a_trailing_separator() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "reclaimed artwork with slash");
        seed_external_artwork(&directory, &storage::new_id(), &["Main"]);
        import_artwork(&fixture.root, None, &directory, false).unwrap();
        let artwork_id: String = storage::open_repository(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT id FROM artworks WHERE storage_root IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        crate::library::trash_nodes(&fixture.root, std::slice::from_ref(&artwork_id)).unwrap();
        crate::library::permanently_delete_trash(
            &fixture.root,
            std::slice::from_ref(&artwork_id),
            std::slice::from_ref(&artwork_id),
        )
        .unwrap();
        {
            let connection = storage::open_repository(&fixture.root).unwrap();
            connection
                .execute(
                    "UPDATE pending_file_cleanup SET path = path || '\\'
                      WHERE path_kind = ?1",
                    [cleanup::EXTERNAL_DIRECTORY],
                )
                .unwrap();
        }

        import_artwork(&fixture.root, None, &directory, false).unwrap();

        assert!(
            crate::cleanup::list_pending(&fixture.root)
                .unwrap()
                .is_empty(),
            "带尾分隔符的旧清理条目也必须丢弃"
        );
    }

    /// 被拒绝的认领不能留下 `-wal` / `-shm`：只读打开失败会回退到读写打开，SQLite
    /// 为此新建的 sidecar 必须在失败退出时收掉（§15.3「失败零写入」）。
    #[test]
    fn a_rejected_claim_leaves_no_sqlite_sidecars() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "claimed twice");
        seed_external_artwork(&directory, &storage::new_id(), &["Main"]);
        import_artwork(&fixture.root, None, &directory, false).unwrap();

        let database = directory.join(storage::ARTWORK_DATABASE_NAME);
        // 同一个作品 ID 已在仓库里：认领会被拒绝，但这时作品库已经被打开过。
        let error = import_artwork(&fixture.root, None, &directory, false).unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::import::WRITE_CLAIM_ROWS
            ),
            "{error}"
        );
        assert!(
            !sidecar_path(&database, "-wal").exists(),
            "被拒绝的认领不能留下 -wal"
        );
        assert!(
            !sidecar_path(&database, "-shm").exists(),
            "被拒绝的认领不能留下 -shm"
        );
    }

    fn sidecar_path(database: &Path, suffix: &str) -> PathBuf {
        let mut value = database.as_os_str().to_os_string();
        value.push(suffix);
        PathBuf::from(value)
    }

    /// 认领的快照必须覆盖 `database_files()` 的全部 sidecar：漏掉 `-journal` 会让
    /// 一次被拒绝的认领在用户目录里留下数据库残留。
    #[test]
    fn claim_snapshot_covers_every_database_sidecar() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join(storage::ARTWORK_DATABASE_NAME);
        let sidecars = claim_sidecars(&database);

        assert_eq!(sidecars.len(), 3, "{sidecars:?}");
        for suffix in ["-wal", "-shm", "-journal"] {
            assert!(
                sidecars
                    .iter()
                    .any(|(path, _)| path == &sidecar_path(&database, suffix)),
                "缺少 {suffix}：{sidecars:?}"
            );
        }
    }

    /// 领域拒绝必须带结构化分类：命令层据此给出 `kind` / `code`，不再按中文措辞猜。
    fn assert_class(error: AppError, kind: CommandErrorKind, code: &str) {
        let message = error.to_string();
        let error = CommandError::from(error);
        assert_eq!(error.kind, kind, "{message}");
        assert_eq!(error.code, code, "{message}");
    }

    fn replace_database_identity(directory: &Path, artwork_id: &str) {
        let database = directory.join(storage::ARTWORK_DATABASE_NAME);
        fs::remove_file(&database).unwrap();
        for suffix in ["-wal", "-shm", "-journal"] {
            let _ = fs::remove_file(sidecar_path(&database, suffix));
        }
        seed_external_artwork(directory, artwork_id, &["Main"]);
    }

    /// 仓库格式与作品库版本不一致属于「仓库失效」：旧实现里 v6 仓库那句提示没有关键词，
    /// 版本低于根库的方向也落到内部错误，用户看到的是“操作失败”，不是可行动的方向。
    #[test]
    fn repository_format_and_version_rejections_are_repository_invalid() {
        let single_database = tempfile::tempdir().unwrap();
        let root = single_database.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let candidate = single_database.path().join("candidate");
        fs::create_dir_all(&candidate).unwrap();
        let error = import_artwork(&root, None, &candidate, false).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::library::repository::import::import_artwork::REPOSITORY_NOT_SPLIT_FORMAT),
            "v6 仓库必须先要求升级：{error}"
        );
        assert_class(error, CommandErrorKind::Repository, "repository_invalid");

        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "wrong format");
        let artwork_id = storage::new_id();
        seed_external_artwork(&directory, &artwork_id, &["Main"]);
        let connection =
            storage::open_database(&directory.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
        connection
            .execute(
                "UPDATE artwork_meta SET value = 'other-app' WHERE key = 'format'",
                [],
            )
            .unwrap();
        drop(connection);
        let error = import_artwork(&fixture.root, None, &directory, false).unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::import::READ_ARTWORK_IDENTITY
            ),
            "{error}"
        );
        assert_class(error, CommandErrorKind::Repository, "repository_invalid");

        for (version, needle) in [(6, "尚未升级"), (8, "更新版本")] {
            let fixture = SplitFixture::new();
            let directory = external_artwork_directory(&fixture.root, &format!("v{version}"));
            let artwork_id = storage::new_id();
            seed_external_artwork(&directory, &artwork_id, &["Main"]);
            let connection =
                storage::open_database(&directory.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
            connection
                .execute(
                    "UPDATE artwork_meta SET value = ?1 WHERE key = 'schema_version'",
                    [version.to_string()],
                )
                .unwrap();
            drop(connection);
            let error = import_artwork(&fixture.root, None, &directory, false).unwrap_err();
            assert!(error.to_string().contains(needle), "{error}");
            assert_class(error, CommandErrorKind::Repository, "repository_invalid");
        }
    }

    /// 同一个作品 ID、同一文件夹里已有的作品、互相嵌套的位置：都是记录冲突，
    /// 不是参数问题，也不需要用户重新选一遍文件夹。
    #[test]
    fn duplicate_identity_and_location_rejections_are_conflict() {
        let fixture = SplitFixture::new();
        let directory = external_artwork_directory(&fixture.root, "claimed twice");
        let artwork_id = storage::new_id();
        seed_external_artwork(&directory, &artwork_id, &["Main"]);
        import_artwork(&fixture.root, None, &directory, false).unwrap();

        let error = import_artwork(&fixture.root, None, &directory, false).unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::import::WRITE_CLAIM_ROWS
            ),
            "{error}"
        );
        assert_class(error, CommandErrorKind::Conflict, "conflict");

        // 文件夹仍登记在第一个作品名下，里面却换成了另一个作品的作品库。
        let intruder = storage::new_id();
        replace_database_identity(&directory, &intruder);
        let error = import_artwork(&fixture.root, None, &directory, false).unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::import::ENSURE_DISTINCT_LOCATION
            ),
            "{error}"
        );
        assert_class(error, CommandErrorKind::Conflict, "conflict");

        let outer = external_artwork_directory(&fixture.root, "nested outer");
        import_artwork(&fixture.root, None, &outer, false).unwrap();
        let nested = outer.join("nested");
        fs::create_dir_all(&nested).unwrap();
        let error = import_artwork(&fixture.root, None, &nested, false).unwrap_err();
        assert!(error.contains_key(crate::i18n::keys::errors::library::repository::import::ensure_distinct_location::ARTWORK_LOCATIONS_NESTED), "{error}");
        assert_class(error, CommandErrorKind::Conflict, "conflict");
    }
}
