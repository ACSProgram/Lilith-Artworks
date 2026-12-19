//! 拆库迁移：把 v6 单库仓库拆成 v7 根库 + 每作品一个作品库。
//!
//! 输入是一份已到 v6 的源库（`source::prepare_v6_source` 负责把 v1–v5 变成工作副本），
//! 输出写到 `target` 暂存目录：
//!
//! ```text
//! <target>/lilith-artworks.sqlite3        v7 根库：目录、投影、根队列
//! <target>/artworks/<id>.sqlite3          每作品库：历史、认证、素材板、outbox
//! ```
//!
//! 只做数据搬运，不碰载荷、不替换根库、不写提交授权——暂存与提交属于升级执行器
//! （批 4）。单个作品失败时记录原因、删除半成品作品库并在根库作品行上留下
//! `migration_failed_reason`，继续处理其余作品；根库、投影或全局目录失败才终止整次
//! 迁移。
//!
//! 拷贝前对每个目标库临时关闭外键（`branches ↔ history_nodes` 互相引用，无法按单方向
//! 插入），拷贝后在事务内跑 `PRAGMA foreign_key_check`，与冻结迁移链同一口径。

#![allow(dead_code)] // 批 4 的升级执行器接线前，只有测试调用这些入口。

use std::{
    fs,
    path::{Path, PathBuf},
};

use rusqlite::{params, Connection, TransactionBehavior};

use crate::error::{keys, AppError};
use crate::i18n::{decode_stored, encode_stored, UiText};
use crate::storage;

use super::{
    create_v7_artwork, create_v7_root, repository_version, SCHEMA_VERSION, V7_SCHEMA_VERSION,
};

/// 单个作品迁移失败的原因。载荷仍在，根库目录保留作品行并记录这里的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ArtworkMigrationFailure {
    pub(crate) artwork_id: String,
    pub(crate) reason: UiText,
}

/// 一次拆库迁移的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SplitReport {
    /// 成功建出作品库的作品 ID。
    pub(crate) migrated: Vec<String>,
    /// 被跳过的作品与原因。
    pub(crate) failed: Vec<ArtworkMigrationFailure>,
}

/// 把 v6 源库拆到 `target` 暂存目录。
///
/// `source_database` 是已到 v6 的数据库文件路径；`target` 不存在时创建，存在时按暂存
/// 目录使用（同名残留文件会被覆盖）。根库构建、投影写入或目标目录失败会返回错误；
/// 单作品失败只进入 [`SplitReport::failed`]。
pub(crate) fn split_v6_repository(
    source_database: &Path,
    target: &Path,
) -> Result<SplitReport, AppError> {
    split_v6_repository_with_progress(source_database, target, |_, _, _| Ok(()))
}

/// 与 [`split_v6_repository`] 相同，并在每个作品开始搬运前调用 `before_artwork`。
///
/// 升级执行器用它报告进度并在作品边界检查取消；回调返回错误时整次迁移中止，
/// 已写出的暂存由调用方清理。索引从 0 开始，`total` 是源库作品总数。
pub(crate) fn split_v6_repository_with_progress(
    source_database: &Path,
    target: &Path,
    mut before_artwork: impl FnMut(usize, usize, &str) -> Result<(), AppError>,
) -> Result<SplitReport, AppError> {
    if !source_database.is_file() {
        return Err(AppError::not_found(
            keys::errors::library::schema::split::SPLIT_V6_REPOSITORY_WITH_PROGRESS,
        )
        .with_param(
            "value",
            crate::platform::path::display_path(source_database),
        ));
    }
    if storage::database_path(target) == source_database {
        return Err(AppError::internal(
            keys::errors::library::schema::split::split_v6_repository_with_progress::DESTINATION_EQUALS_SOURCE,
        ));
    }
    fs::create_dir_all(target.join("artworks")).map_err(|error| {
        AppError::io(keys::errors::library::schema::split::split_v6_repository_with_progress::CREATE_UPGRADE_COPY_FOLDER_FAILED)
            .with_param("error", error)
    })?;

    let mut root = open_target_root(target)?;
    attach_source(&root, source_database)?;
    let version = source_version(&root)?;
    if version != SCHEMA_VERSION {
        return Err(AppError::internal(
            keys::errors::library::schema::split::split_v6_repository_with_progress::SOURCE_VERSION_MISMATCH,
        )
        .with_param("SCHEMA_VERSION", SCHEMA_VERSION)
        .with_param("version", version));
    }
    copy_root_tables(&mut root)?;

    let artwork_ids = source_artwork_ids(&root)?;
    let total = artwork_ids.len();
    let mut report = SplitReport::default();
    for (index, artwork_id) in artwork_ids.into_iter().enumerate() {
        before_artwork(index, total, &artwork_id)?;
        match migrate_artwork(source_database, target, &artwork_id) {
            Ok(()) => {
                insert_projections(&mut root, &artwork_id)?;
                report.migrated.push(artwork_id);
            }
            Err(reason) => {
                let reason = reason.into_text();
                mark_artwork_failed(&root, &artwork_id, &reason)?;
                report
                    .failed
                    .push(ArtworkMigrationFailure { artwork_id, reason });
            }
        }
    }

    route_cleanup_queue(&mut root, target, &report)?;
    validate_root(&root, target, &report)?;
    Ok(report)
}

/// 校验 v7 根库本身：可打开、完整性与外键通过、版本是 v7。
///
/// 运行期打开仓库只用这一步；作品库按需在选中作品时打开并校验，单个作品库损坏
/// 不会让整个仓库不可用。首次打开后的自检仍用 [`validate_v7_repository`] 逐库检查。
pub(crate) fn validate_v7_root(root: &Path) -> Result<(), AppError> {
    let connection = storage::open_database(&storage::database_path(root))?;
    validate_database(&connection, keys::common::label::ROOT_DATABASE)?;
    if repository_version(&connection)? != V7_SCHEMA_VERSION {
        return Err(
            AppError::internal(keys::errors::library::schema::split::VALIDATE_V7_ROOT)
                .with_param("V7_SCHEMA_VERSION", V7_SCHEMA_VERSION),
        );
    }
    // 作品根的语义校验：绝对路径、不在仓库内、不是盘根、互不等价也不互相嵌套。
    // v7 冻结不加唯一索引，改坏的仓库由这里在打开时挡住。
    storage::validate_storage_roots(&connection, root)?;
    Ok(())
}

/// 校验一个 v7 仓库：根库与全部作品库可打开、身份一致、完整性与外键通过。
///
/// 升级执行器首次打开新仓库后的自检（批 4）复用这里；`migration_failed_reason` 非空的
/// 作品没有作品库，跳过它们的库校验。逐库打开的同时按 `pending_projection` 与
/// `pending_file_cleanup` 的实际状态校准根库的两份作品标记（清理队列见
/// `cleanup::reconcile_cleanup_dirty_after_scan`）；外置作品不在本次扫描范围，
/// 保留原标记。
pub(crate) fn validate_v7_repository(root: &Path) -> Result<(), AppError> {
    let connection = storage::open_database(&storage::database_path(root))?;
    validate_database(&connection, keys::common::label::ROOT_DATABASE)?;
    if repository_version(&connection)? != V7_SCHEMA_VERSION {
        return Err(
            AppError::internal(keys::errors::library::schema::split::VALIDATE_V7_ROOT)
                .with_param("V7_SCHEMA_VERSION", V7_SCHEMA_VERSION),
        );
    }
    drop(connection);

    // 只校验仓库目录内的作品：外置作品的作品库在别的盘上，是否可用由那块盘决定。
    // 整仓备份的副本里也不含它们，不能因为盘没插就让「仓库损坏 / 备份失败」。
    let mut pending_marks = Vec::new();
    let mut cleanup_marks = Vec::new();
    for artwork_id in crate::library::repository_artwork_ids(root)? {
        let handle = storage::ArtworkHandle::new(root, &artwork_id)?;
        let artwork = handle.open().map_err(|error| {
            AppError::io(keys::errors::library::schema::split::VALIDATE_V7_REPOSITORY)
                .with_param("artworkId", &artwork_id)
                .with_text_param("error", error.text())
        })?;
        validate_database(
            &artwork,
            UiText::keyed(keys::common::label::ARTWORK_DATABASE)
                .with_param("artworkId", &artwork_id),
        )?;
        if artwork_version(&artwork)? != V7_SCHEMA_VERSION {
            return Err(AppError::internal(
                keys::errors::library::schema::split::validate_v7_repository::ARTWORK_DATABASE_VERSION_MISMATCH,
            )
            .with_param("artworkId", artwork_id)
            .with_param("V7_SCHEMA_VERSION", V7_SCHEMA_VERSION));
        }
        let pending: i64 = artwork
            .query_row("SELECT COUNT(*) FROM pending_projection", [], |row| {
                row.get(0)
            })
            .map_err(storage::database_error)?;
        pending_marks.push((artwork_id.clone(), pending > 0));
        let queued: i64 = artwork
            .query_row("SELECT COUNT(*) FROM pending_file_cleanup", [], |row| {
                row.get(0)
            })
            .map_err(storage::database_error)?;
        cleanup_marks.push((artwork_id, queued > 0));
    }
    // 这次全量扫描顺带校准根库的两份标记：正常打开不扫作品库，无法发现漏标；
    // 自检与恢复校验既然已经逐库打开，就按实际状态把标记改准，再交给重放收敛。
    crate::projection::reconcile_dirty_after_scan(root, &pending_marks)?;
    crate::cleanup::reconcile_cleanup_dirty_after_scan(root, &cleanup_marks)?;
    Ok(())
}

fn artwork_version(connection: &Connection) -> Result<i64, AppError> {
    connection
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM artwork_meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .map_err(storage::database_error)
}

fn open_target_root(target: &Path) -> Result<Connection, AppError> {
    let path = storage::database_path(target);
    storage::remove_database_files(&path, keys::common::label::UPGRADE_STAGING_FILE)?;
    let connection = storage::create_database(&path)?;
    create_v7_root(&connection)?;
    Ok(connection)
}

fn attach_source(root: &Connection, source_database: &Path) -> Result<(), AppError> {
    root.execute(
        "ATTACH DATABASE ?1 AS source_db",
        [crate::platform::path::display_path(source_database)],
    )
    .map_err(|error| {
        AppError::internal(keys::errors::library::schema::split::ATTACH_SOURCE)
            .with_param("error", error)
    })?;
    Ok(())
}

fn source_version(root: &Connection) -> Result<i64, AppError> {
    let format: Option<String> = root
        .query_row(
            "SELECT value FROM source_db.repository_meta WHERE key = 'format'",
            [],
            |row| row.get(0),
        )
        .ok();
    if format.as_deref() != Some(super::REPOSITORY_FORMAT) {
        return Err(AppError::repository_invalid(
            keys::errors::library::schema::split::SOURCE_VERSION,
        ));
    }
    root.query_row(
        "SELECT CAST(value AS INTEGER) FROM source_db.repository_meta
         WHERE key = 'schema_version'",
        [],
        |row| row.get(0),
    )
    .map_err(|error| {
        AppError::io(
            keys::errors::library::schema::split::source_version::READ_SOURCE_VERSION_FAILED,
        )
        .with_param("error", error)
    })
}

fn source_artwork_ids(root: &Connection) -> Result<Vec<String>, AppError> {
    let mut statement = root
        .prepare("SELECT id FROM source_db.artworks ORDER BY id")
        .map_err(storage::database_error)?;
    let ids = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(ids)
}

/// 复制根库权威数据：作品树、作品身份与整仓备份记录。
fn copy_root_tables(root: &mut Connection) -> Result<(), AppError> {
    root.execute_batch("PRAGMA foreign_keys = OFF;")
        .map_err(storage::database_error)?;
    let migration = (|| -> Result<(), AppError> {
        let transaction = root
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage::database_error)?;
        transaction
            .execute_batch(
                "INSERT INTO library_nodes
                   (id, parent_id, kind, title, position, created_ms, updated_ms,
                    trashed_ms, trash_root_id, restore_parent_id, restore_position)
                 SELECT id, parent_id, kind, title, position, created_ms, updated_ms,
                        trashed_ms, trash_root_id, restore_parent_id, restore_position
                   FROM source_db.library_nodes;

                 INSERT INTO artworks (id, description, created_ms, updated_ms)
                 SELECT id, description, created_ms, updated_ms FROM source_db.artworks;

                 INSERT INTO repository_backup_runs
                   (id, backup_path, repository_path, file_count, total_bytes,
                    history_nodes, final_artifacts, certification_records, created_ms)
                 SELECT id, backup_path, repository_path, file_count, total_bytes,
                        history_nodes, final_artifacts, certification_records, created_ms
                   FROM source_db.repository_backup_runs;",
            )
            .map_err(|error| {
                AppError::internal(keys::errors::library::schema::split::COPY_ROOT_TABLES)
                    .with_param("error", error)
            })?;
        {
            let mut foreign_keys = transaction
                .prepare("PRAGMA foreign_key_check")
                .map_err(storage::database_error)?;
            if foreign_keys.exists([]).map_err(storage::database_error)? {
                return Err(AppError::internal(
                    keys::errors::library::schema::split::copy_root_tables::RECORD_ASSOCIATION_CHECK_FAILED,
                ));
            }
        }
        transaction.commit().map_err(storage::database_error)
    })();
    let restored = root
        .execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(storage::database_error);
    migration.and(restored)
}

/// 为一个作品建目标库并搬运它的全部领域数据。
fn migrate_artwork(
    source_database: &Path,
    target: &Path,
    artwork_id: &str,
) -> Result<(), AppError> {
    // 身份不合法的作品在创建文件前就失败，避免留下空库。
    storage::validate_uuid(artwork_id, keys::common::label::ARTWORK_ID)?;
    let database = staging_artwork_database(target, artwork_id);
    storage::remove_database_files(&database, keys::common::label::UPGRADE_STAGING_FILE)?;
    let connection = storage::create_database(&database)?;
    create_v7_artwork(&connection, artwork_id)?;
    let result = copy_artwork_data(&connection, source_database, artwork_id)
        // 作品库触发器会在搬运过程中写 `pending_projection`；根库投影由
        // `insert_projections` 直接从源数据建立，这里清空 outbox，符合
        // 「新仓库的待投影表留空」的约定。后续业务写仍会正常入队。
        .and_then(|()| {
            connection
                .execute("DELETE FROM pending_projection", [])
                .map(|_| ())
                .map_err(storage::database_error)
        })
        .and_then(|()| validate_artwork_database(&connection, source_database, artwork_id));
    if result.is_err() {
        drop(connection);
        storage::remove_database_files(&database, keys::common::label::UPGRADE_STAGING_FILE)?;
    }
    result
}

fn staging_artwork_database(target: &Path, artwork_id: &str) -> PathBuf {
    target
        .join("artworks")
        .join(format!("{artwork_id}.sqlite3"))
}

fn copy_artwork_data(
    connection: &Connection,
    source_database: &Path,
    artwork_id: &str,
) -> Result<(), AppError> {
    attach_artwork_source(connection, source_database)?;
    let migration = (|| -> Result<(), AppError> {
        connection
            .execute_batch("PRAGMA foreign_keys = OFF;")
            .map_err(storage::database_error)?;
        let transaction = connection
            .unchecked_transaction()
            .map_err(storage::database_error)?;
        for statement in ARTWORK_COPY_STATEMENTS {
            transaction
                .execute(statement, [artwork_id])
                .map_err(|error| {
                    AppError::internal(keys::errors::library::schema::split::COPY_ARTWORK_DATA)
                        .with_param("artworkId", artwork_id)
                        .with_param("error", error)
                })?;
        }
        transaction.commit().map_err(storage::database_error)
    })();
    let restored = connection
        .execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(storage::database_error);
    let detached = connection
        .execute_batch("DETACH DATABASE source_db;")
        .map_err(storage::database_error);
    migration.and(restored).and(detached)
}

fn attach_artwork_source(connection: &Connection, source_database: &Path) -> Result<(), AppError> {
    connection
        .execute(
            "ATTACH DATABASE ?1 AS source_db",
            [crate::platform::path::display_path(source_database)],
        )
        .map_err(|error| {
            AppError::internal(keys::errors::library::schema::split::ATTACH_SOURCE)
                .with_param("error", error)
        })?;
    Ok(())
}

/// 校验单个作品库：完整性、外键、身份与逐表行数。
fn validate_artwork_database(
    connection: &Connection,
    source_database: &Path,
    artwork_id: &str,
) -> Result<(), AppError> {
    validate_database(
        connection,
        UiText::keyed(keys::common::label::ARTWORK_DATABASE).with_param("artworkId", artwork_id),
    )?;
    // 目标版本由建库语句固定，这里只核对身份；版本在根库与作品库的迁移结果里
    // 各自读回比对。
    storage::verify_artwork_database(connection, artwork_id, None)?;

    attach_artwork_source(connection, source_database)?;
    let counts = (|| -> Result<(), AppError> {
        for (source_sql, target_table) in ARTWORK_COUNT_CHECKS {
            let source: i64 = connection
                .query_row(source_sql, [artwork_id], |row| row.get(0))
                .map_err(storage::database_error)?;
            let target: i64 = connection
                .query_row(&format!("SELECT COUNT(*) FROM {target_table}"), [], |row| {
                    row.get(0)
                })
                .map_err(storage::database_error)?;
            if source != target {
                return Err(AppError::internal(
                    keys::errors::library::schema::split::VALIDATE_ARTWORK_DATABASE,
                )
                .with_param("artworkId", artwork_id)
                .with_param("targetTable", target_table)
                .with_param("source", source)
                .with_param("target", target));
            }
        }
        Ok(())
    })();
    let detached = connection
        .execute_batch("DETACH DATABASE source_db;")
        .map_err(storage::database_error);
    counts.and(detached)
}

fn insert_projections(root: &mut Connection, artwork_id: &str) -> Result<(), AppError> {
    let transaction = root
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage::database_error)?;
    transaction
        .execute(
            "INSERT INTO branch_index
               (branch_id, artwork_id, title, source_path, source_path_key, created_ms,
                backup_enabled, backup_interval_minutes, backup_retry_at_ms, last_check_ms,
                last_success_ms, last_error, last_check_elapsed_ms,
                consecutive_backup_failures, backup_disable_notice_pending,
                backup_quick_enabled, quick_hit_count, last_source_size,
                final_artifact_locked, updated_ms)
             SELECT branch.id, branch.artwork_id, branch.title, branch.source_path,
                    branch.source_path_key, branch.created_ms, branch.backup_enabled,
                    branch.backup_interval_minutes, branch.backup_retry_at_ms,
                    branch.last_check_ms, branch.last_success_ms, branch.last_error,
                    branch.last_check_elapsed_ms, branch.consecutive_backup_failures,
                    branch.backup_disable_notice_pending, branch.backup_quick_enabled,
                    branch.quick_hit_count, branch.last_source_size,
                    EXISTS(SELECT 1 FROM source_db.final_artifacts artifact
                            WHERE artifact.branch_id = branch.id),
                    branch.updated_ms
               FROM source_db.branches branch WHERE branch.artwork_id = ?1",
            [artwork_id],
        )
        .map_err(|error| {
            AppError::internal(keys::errors::library::schema::split::INSERT_PROJECTIONS)
                .with_param("artworkId", artwork_id)
                .with_param("error", error)
        })?;
    transaction
        .execute(
            "INSERT INTO certification_index
               (record_id, artwork_id, branch_id, watermark_id, title, creator,
                output_path, output_bytes, validation_state, created_ms)
             SELECT record.id, branch.artwork_id, record.branch_id, record.watermark_id,
                    record.title, record.creator, record.output_path, record.output_bytes,
                    record.validation_state, record.created_ms
               FROM source_db.certification_records record
               JOIN source_db.branches branch ON branch.id = record.branch_id
              WHERE branch.artwork_id = ?1",
            [artwork_id],
        )
        .map_err(|error| {
            AppError::internal(keys::errors::library::schema::split::insert_projections::CREATE_CERTIFICATION_INDEX_FAILED)
                .with_param("artworkId", artwork_id)
                .with_param("error", error)
        })?;
    transaction.commit().map_err(storage::database_error)
}

fn mark_artwork_failed(
    root: &Connection,
    artwork_id: &str,
    reason: &UiText,
) -> Result<(), AppError> {
    let stored = encode_stored(reason);
    root.execute(
        "UPDATE artworks SET migration_failed_reason = ?2 WHERE id = ?1",
        params![artwork_id, stored],
    )
    .map_err(|error| {
        AppError::internal(keys::errors::library::schema::split::MARK_ARTWORK_FAILED)
            .with_param("artworkId", artwork_id)
            .with_param("error", error)
    })?;
    Ok(())
}

/// 清理队列按归属分流：`external_file` 与无法归属的条目留根库，作品目录下的条目进
/// 对应作品库。迁移失败的作品没有作品库，它的条目同样留在根库。
fn route_cleanup_queue(
    root: &mut Connection,
    target: &Path,
    report: &SplitReport,
) -> Result<(), AppError> {
    let migrated: std::collections::HashSet<&str> =
        report.migrated.iter().map(String::as_str).collect();
    let mut statement = root
        .prepare(
            "SELECT id, path_kind, path, expected_sha256, reason, created_ms,
                    last_attempt_ms, last_error
               FROM source_db.pending_file_cleanup
              ORDER BY created_ms, id",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok(CleanupRow {
                id: row.get(0)?,
                path_kind: row.get(1)?,
                path: row.get(2)?,
                expected_sha256: row.get(3)?,
                reason: row.get(4)?,
                created_ms: row.get(5)?,
                last_attempt_ms: row.get(6)?,
                last_error: row.get(7)?,
            })
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    drop(statement);

    let mut root_rows = Vec::new();
    let mut artwork_rows: std::collections::HashMap<String, Vec<CleanupRow>> =
        std::collections::HashMap::new();
    for row in rows {
        // 库外条目固定留根库；其余按 `artworks/<id>/...` 归到已迁移的作品，归不上的
        // （例如根目录文件或非仓库相对路径）也留根库。
        let owner = if row.path_kind == "external_file" {
            None
        } else {
            storage::artwork_id_in_relative_path(&row.path).filter(|owner| migrated.contains(owner))
        };
        match owner {
            Some(owner) => artwork_rows.entry(owner.to_owned()).or_default().push(row),
            None => root_rows.push(row),
        }
    }

    let transaction = root
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage::database_error)?;
    for row in &root_rows {
        insert_cleanup_row(&transaction, row, keys::common::label::ROOT_CLEANUP_QUEUE)?;
    }
    transaction.commit().map_err(storage::database_error)?;

    for (artwork_id, rows) in artwork_rows {
        let database = staging_artwork_database(target, &artwork_id);
        let connection = storage::open_database(&database)?;
        let transaction = connection
            .unchecked_transaction()
            .map_err(storage::database_error)?;
        let label = UiText::keyed(keys::common::label::ARTWORK_CLEANUP_QUEUE)
            .with_param("artworkId", &artwork_id);
        for row in rows {
            insert_cleanup_row(&transaction, &row, label.clone())?;
        }
        transaction.commit().map_err(storage::database_error)?;
    }
    Ok(())
}

fn insert_cleanup_row(
    transaction: &rusqlite::Transaction<'_>,
    row: &CleanupRow,
    label: impl Into<UiText>,
) -> Result<(), AppError> {
    let label = label.into();
    transaction
        .execute(
            "INSERT INTO pending_file_cleanup
               (id, path_kind, path, expected_sha256, reason, created_ms,
                last_attempt_ms, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                row.id,
                row.path_kind,
                row.path,
                row.expected_sha256,
                row.reason,
                row.created_ms,
                row.last_attempt_ms,
                row.last_error
            ],
        )
        .map_err(|error| {
            AppError::io(keys::errors::library::schema::split::INSERT_CLEANUP_ROW)
                .with_text_param("label", &label)
                .with_param("error", error)
        })?;
    Ok(())
}

struct CleanupRow {
    id: String,
    path_kind: String,
    path: String,
    expected_sha256: Option<String>,
    reason: String,
    created_ms: i64,
    last_attempt_ms: Option<i64>,
    last_error: Option<String>,
}

/// 根库最终校验：完整性、版本、投影行数与清理队列总量。
fn validate_root(root: &Connection, target: &Path, report: &SplitReport) -> Result<(), AppError> {
    validate_database(root, keys::common::label::SPLIT_ROOT_DATABASE)?;
    if root
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM repository_meta WHERE key = 'schema_version'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map_err(storage::database_error)?
        != V7_SCHEMA_VERSION
    {
        return Err(AppError::internal(
            keys::errors::library::schema::split::VALIDATE_ROOT,
        ));
    }
    let expected_branches: i64 = report.migrated.iter().try_fold(0i64, |total, id| {
        let count = root
            .query_row(
                "SELECT COUNT(*) FROM source_db.branches WHERE artwork_id = ?1",
                [id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(storage::database_error)?;
        Ok::<i64, AppError>(total + count)
    })?;
    let branch_index: i64 = root
        .query_row("SELECT COUNT(*) FROM branch_index", [], |row| {
            row.get::<_, i64>(0)
        })
        .map_err(storage::database_error)?;
    if branch_index != expected_branches {
        return Err(AppError::internal(
            keys::errors::library::schema::split::validate_root::BRANCH_INDEX_COUNT_MISMATCH,
        )
        .with_param("expectedBranches", expected_branches)
        .with_param("branchIndex", branch_index));
    }
    let expected_certifications: i64 = report.migrated.iter().try_fold(0i64, |total, id| {
        let count = root
            .query_row(
                "SELECT COUNT(*) FROM source_db.certification_records record
                 JOIN source_db.branches branch ON branch.id = record.branch_id
                 WHERE branch.artwork_id = ?1",
                [id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(storage::database_error)?;
        Ok::<i64, AppError>(total + count)
    })?;
    let certification_index: i64 = root
        .query_row("SELECT COUNT(*) FROM certification_index", [], |row| {
            row.get::<_, i64>(0)
        })
        .map_err(storage::database_error)?;
    if certification_index != expected_certifications {
        return Err(AppError::internal(
            keys::errors::library::schema::split::validate_root::CERTIFICATION_INDEX_COUNT_MISMATCH,
        )
        .with_param("expectedCertifications", expected_certifications)
        .with_param("certificationIndex", certification_index));
    }

    // 清理队列分流后总量必须守恒，且外部文件条目始终留在根库。
    let source_cleanup: i64 = root
        .query_row(
            "SELECT COUNT(*) FROM source_db.pending_file_cleanup",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map_err(storage::database_error)?;
    let source_external: i64 = root
        .query_row(
            "SELECT COUNT(*) FROM source_db.pending_file_cleanup
             WHERE path_kind = 'external_file'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map_err(storage::database_error)?;
    let mut target_cleanup: i64 = root
        .query_row("SELECT COUNT(*) FROM pending_file_cleanup", [], |row| {
            row.get::<_, i64>(0)
        })
        .map_err(storage::database_error)?;
    let root_external: i64 = root
        .query_row(
            "SELECT COUNT(*) FROM pending_file_cleanup WHERE path_kind = 'external_file'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map_err(storage::database_error)?;
    for artwork_id in &report.migrated {
        let database = staging_artwork_database(target, artwork_id);
        let artwork = storage::open_database(&database)?;
        target_cleanup += artwork
            .query_row("SELECT COUNT(*) FROM pending_file_cleanup", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(storage::database_error)?;
    }
    if target_cleanup != source_cleanup {
        return Err(AppError::internal(
            keys::errors::library::schema::split::validate_root::PENDING_CLEANUP_COUNT_MISMATCH,
        )
        .with_param("sourceCleanup", source_cleanup)
        .with_param("targetCleanup", target_cleanup));
    }
    if root_external != source_external {
        return Err(AppError::internal(
            keys::errors::library::schema::split::validate_root::EXTERNAL_CLEANUP_COUNT_MISMATCH,
        )
        .with_param("sourceExternal", source_external)
        .with_param("rootExternal", root_external));
    }

    for failure in &report.failed {
        let marker: Option<String> = root
            .query_row(
                "SELECT migration_failed_reason FROM artworks WHERE id = ?1",
                [&failure.artwork_id],
                |row| row.get(0),
            )
            .map_err(storage::database_error)?;
        if marker.as_deref().map(decode_stored).as_ref() != Some(&failure.reason) {
            return Err(AppError::internal(
                keys::errors::library::schema::split::validate_root::MIGRATION_FAILURE_MARKER_MISSING,
            )
            .with_param("artworkId", &failure.artwork_id));
        }
    }
    Ok(())
}

fn validate_database(connection: &Connection, label: impl Into<UiText>) -> Result<(), AppError> {
    let label = label.into();
    let integrity: String = connection
        .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))
        .map_err(|error| {
            AppError::internal(keys::errors::library::schema::split::VALIDATE_DATABASE)
                .with_text_param("label", &label)
                .with_param("error", error)
        })?;
    if integrity != "ok" {
        return Err(AppError::internal(
            keys::errors::library::schema::split::validate_database::DATABASE_INTEGRITY_CHECK_FAILED,
        )
        .with_text_param("label", &label)
        .with_param("integrity", integrity));
    }
    let mut foreign_keys = connection
        .prepare("PRAGMA foreign_key_check")
        .map_err(storage::database_error)?;
    if foreign_keys.exists([]).map_err(storage::database_error)? {
        return Err(AppError::internal(
            keys::errors::library::schema::split::validate_database::RECORD_ASSOCIATION_CHECK_FAILED,
        )
        .with_text_param("label", &label));
    }
    Ok(())
}

/// 单个作品库的逐表拷贝语句。全部以 `?1` 接收作品 ID，只搬运归属该作品的行。
///
/// `history_nodes` 必须先于 `branches`：作品库的 `branch_head_matches_artwork` 等
/// 触发器在插入分支时检查 head / 分叉起点是否属于同一作品，触发器不受
/// `PRAGMA foreign_keys = OFF` 影响，节点还没到位就会误判为「属于另一个作品」。
const ARTWORK_COPY_STATEMENTS: &[&str] = &[
    "INSERT INTO history_nodes
       (id, artwork_id, created_on_branch_id, parent_id, title, note, commit_kind,
        is_checkpoint, created_ms, logical_size, chunk_file_size, sha256, chunk_count,
        snapshot_path, delta_path, thumbnail, thumbnail_version, verified_ms, verify_error)
     SELECT id, artwork_id, created_on_branch_id, parent_id, title, note, commit_kind,
            is_checkpoint, created_ms, logical_size, chunk_file_size, sha256, chunk_count,
            snapshot_path, delta_path, thumbnail, thumbnail_version, verified_ms, verify_error
       FROM source_db.history_nodes WHERE artwork_id = ?1",
    "INSERT INTO branches
       (id, artwork_id, title, source_path, source_path_key, head_history_id,
        created_from_history_id, backup_enabled, backup_interval_minutes, last_check_ms,
        last_success_ms, last_error, consecutive_backup_failures, backup_retry_at_ms,
        backup_disable_notice_pending, backup_quick_enabled, last_source_size,
        last_source_modified_ms, last_check_elapsed_ms, last_check_mode, quick_hit_count,
        created_ms, updated_ms)
     SELECT id, artwork_id, title, source_path, source_path_key, head_history_id,
            created_from_history_id, backup_enabled, backup_interval_minutes, last_check_ms,
            last_success_ms, last_error, consecutive_backup_failures, backup_retry_at_ms,
            backup_disable_notice_pending, backup_quick_enabled, last_source_size,
            last_source_modified_ms, last_check_elapsed_ms, last_check_mode, quick_hit_count,
            created_ms, updated_ms
       FROM source_db.branches WHERE artwork_id = ?1",
    "INSERT INTO history_edges (child_history_id, parent_history_id, delta_path, delta_size)
     SELECT edge.child_history_id, edge.parent_history_id, edge.delta_path, edge.delta_size
       FROM source_db.history_edges edge
      WHERE edge.child_history_id IN (
              SELECT id FROM source_db.history_nodes WHERE artwork_id = ?1)",
    "INSERT INTO final_artifacts
       (id, branch_id, history_id, source_path, source_sha256, media_type, byte_size, created_ms)
     SELECT id, branch_id, history_id, source_path, source_sha256, media_type, byte_size, created_ms
       FROM source_db.final_artifacts
      WHERE branch_id IN (SELECT id FROM source_db.branches WHERE artwork_id = ?1)",
    "INSERT INTO certification_configs
       (branch_id, title, creator, rights_statement, authentication_content,
        trustmark_enabled, certificate_path, signing_algorithm, timestamp_url, jpeg_quality,
        background_color, watermark_strength, additional_regions_json, updated_ms)
     SELECT branch_id, title, creator, rights_statement, authentication_content,
            trustmark_enabled, certificate_path, signing_algorithm, timestamp_url, jpeg_quality,
            background_color, watermark_strength, additional_regions_json, updated_ms
       FROM source_db.certification_configs
      WHERE branch_id IN (SELECT id FROM source_db.branches WHERE artwork_id = ?1)",
    "INSERT INTO certification_records
       (id, final_artifact_id, branch_id, history_id, watermark_id, trustmark_enabled,
        output_path, stored_path, output_sha256, output_bytes, title, creator,
        rights_statement, authentication_content, regions_json, c2pa_manifest_label,
        c2pa_manifest_json, validation_state, created_ms)
     SELECT id, final_artifact_id, branch_id, history_id, watermark_id, trustmark_enabled,
            output_path, stored_path, output_sha256, output_bytes, title, creator,
            rights_statement, authentication_content, regions_json, c2pa_manifest_label,
            c2pa_manifest_json, validation_state, created_ms
       FROM source_db.certification_records
      WHERE branch_id IN (SELECT id FROM source_db.branches WHERE artwork_id = ?1)",
    "INSERT INTO pin_boards
       (id, artwork_id, name, sort_order, now_step, max_step, revision, deleted_at,
        created_ms, updated_ms)
     SELECT id, artwork_id, name, sort_order, now_step, max_step, revision, deleted_at,
            created_ms, updated_ms
       FROM source_db.pin_boards WHERE artwork_id = ?1",
    "INSERT INTO pin_board_items (id, board_id, kind, created_ms)
     SELECT id, board_id, kind, created_ms
       FROM source_db.pin_board_items
      WHERE board_id IN (SELECT id FROM source_db.pin_boards WHERE artwork_id = ?1)",
    "INSERT INTO pin_board_bitmaps (item_id, file_path, width, height)
     SELECT bitmap.item_id, bitmap.file_path, bitmap.width, bitmap.height
       FROM source_db.pin_board_bitmaps bitmap
      WHERE bitmap.item_id IN (
              SELECT item.id FROM source_db.pin_board_items item
               WHERE item.board_id IN (
                       SELECT id FROM source_db.pin_boards WHERE artwork_id = ?1))",
    "INSERT INTO pin_board_texts
       (item_id, text, font_family, font_size, color, align, measured_width, measured_height)
     SELECT text.item_id, text.text, text.font_family, text.font_size, text.color,
            text.align, text.measured_width, text.measured_height
       FROM source_db.pin_board_texts text
      WHERE text.item_id IN (
              SELECT item.id FROM source_db.pin_board_items item
               WHERE item.board_id IN (
                       SELECT id FROM source_db.pin_boards WHERE artwork_id = ?1))",
    "INSERT INTO pin_board_strokes
       (item_id, tool, color, stroke_width, width, height, geometry)
     SELECT stroke.item_id, stroke.tool, stroke.color, stroke.stroke_width, stroke.width,
            stroke.height, stroke.geometry
       FROM source_db.pin_board_strokes stroke
      WHERE stroke.item_id IN (
              SELECT item.id FROM source_db.pin_board_items item
               WHERE item.board_id IN (
                       SELECT id FROM source_db.pin_boards WHERE artwork_id = ?1))",
    "INSERT INTO pin_board_history
       (board_id, item_id, step, deleted, layer, sort_order, transform_json)
     SELECT board_id, item_id, step, deleted, layer, sort_order, transform_json
       FROM source_db.pin_board_history
      WHERE board_id IN (SELECT id FROM source_db.pin_boards WHERE artwork_id = ?1)",
];

/// 与 [`ARTWORK_COPY_STATEMENTS`] 一一对应的行数校验。
const ARTWORK_COUNT_CHECKS: &[(&str, &str)] = &[
    (
        "SELECT COUNT(*) FROM source_db.branches WHERE artwork_id = ?1",
        "branches",
    ),
    (
        "SELECT COUNT(*) FROM source_db.history_nodes WHERE artwork_id = ?1",
        "history_nodes",
    ),
    (
        "SELECT COUNT(*) FROM source_db.history_edges edge
          WHERE edge.child_history_id IN (
                  SELECT id FROM source_db.history_nodes WHERE artwork_id = ?1)",
        "history_edges",
    ),
    (
        "SELECT COUNT(*) FROM source_db.final_artifacts
          WHERE branch_id IN (SELECT id FROM source_db.branches WHERE artwork_id = ?1)",
        "final_artifacts",
    ),
    (
        "SELECT COUNT(*) FROM source_db.certification_configs
          WHERE branch_id IN (SELECT id FROM source_db.branches WHERE artwork_id = ?1)",
        "certification_configs",
    ),
    (
        "SELECT COUNT(*) FROM source_db.certification_records
          WHERE branch_id IN (SELECT id FROM source_db.branches WHERE artwork_id = ?1)",
        "certification_records",
    ),
    (
        "SELECT COUNT(*) FROM source_db.pin_boards WHERE artwork_id = ?1",
        "pin_boards",
    ),
    (
        "SELECT COUNT(*) FROM source_db.pin_board_items
          WHERE board_id IN (SELECT id FROM source_db.pin_boards WHERE artwork_id = ?1)",
        "pin_board_items",
    ),
    (
        "SELECT COUNT(*) FROM source_db.pin_board_bitmaps
          WHERE item_id IN (
                  SELECT item.id FROM source_db.pin_board_items item
                   WHERE item.board_id IN (
                           SELECT id FROM source_db.pin_boards WHERE artwork_id = ?1))",
        "pin_board_bitmaps",
    ),
    (
        "SELECT COUNT(*) FROM source_db.pin_board_texts
          WHERE item_id IN (
                  SELECT item.id FROM source_db.pin_board_items item
                   WHERE item.board_id IN (
                           SELECT id FROM source_db.pin_boards WHERE artwork_id = ?1))",
        "pin_board_texts",
    ),
    (
        "SELECT COUNT(*) FROM source_db.pin_board_strokes
          WHERE item_id IN (
                  SELECT item.id FROM source_db.pin_board_items item
                   WHERE item.board_id IN (
                           SELECT id FROM source_db.pin_boards WHERE artwork_id = ?1))",
        "pin_board_strokes",
    ),
    (
        "SELECT COUNT(*) FROM source_db.pin_board_history
          WHERE board_id IN (SELECT id FROM source_db.pin_boards WHERE artwork_id = ?1)",
        "pin_board_history",
    ),
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;

    use rusqlite::params;

    use super::*;
    use crate::library::schema::migrate::migration_tests::downgrade_to_version;

    struct Seeded {
        directory: tempfile::TempDir,
        root: std::path::PathBuf,
        artwork_a: String,
        branch_a: String,
        head_node: String,
        empty_artwork: String,
        trashed_artwork: String,
        invalid_artwork: String,
        now: i64,
    }

    fn insert_artwork_node(
        connection: &Connection,
        id: &str,
        title: &str,
        position: i64,
        now: i64,
        trashed: bool,
    ) {
        connection
            .execute(
                "INSERT INTO library_nodes
                   (id, parent_id, kind, title, position, created_ms, updated_ms,
                    trashed_ms, trash_root_id)
                 VALUES (?1, NULL, 'artwork', ?2, ?3, ?4, ?4, ?5, ?6)",
                params![
                    id,
                    title,
                    position,
                    now,
                    if trashed { Some(now) } else { None },
                    if trashed { Some(id) } else { None }
                ],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO artworks (id, created_ms, updated_ms) VALUES (?1, ?2, ?2)",
                params![id, now],
            )
            .unwrap();
    }

    fn seed(version: i64, with_boards: bool) -> Seeded {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let artwork_a = storage::new_id();
        let branch_a = storage::new_id();
        let root_node = storage::new_id();
        let head_node = storage::new_id();
        let empty_artwork = storage::new_id();
        let trashed_artwork = storage::new_id();
        let invalid_artwork = "not-a-uuid".to_owned();
        let artifact_id = storage::new_id();
        let record_id = storage::new_id();
        let now = storage::now_ms().unwrap();
        let digest = "a".repeat(64);

        let connection = storage::open_repository(&root).unwrap();
        insert_artwork_node(&connection, &artwork_a, "Artwork A", 0, now, false);
        insert_artwork_node(&connection, &empty_artwork, "Empty Artwork", 1, now, false);
        insert_artwork_node(
            &connection,
            &trashed_artwork,
            "Trashed Artwork",
            2,
            now,
            true,
        );
        insert_artwork_node(
            &connection,
            &invalid_artwork,
            "Broken Artwork",
            3,
            now,
            false,
        );

        connection
            .execute(
                "INSERT INTO branches
                   (id, artwork_id, title, source_path, source_path_key, created_ms, updated_ms)
                 VALUES (?1, ?2, 'Main', 'C:/outside/a.psd', 'c:/outside/a.psd', ?3, ?3)",
                params![branch_a, artwork_a, now],
            )
            .unwrap();
        for (id, parent) in [(&root_node, None), (&head_node, Some(&root_node))] {
            connection
                .execute(
                    "INSERT INTO history_nodes
                       (id, artwork_id, created_on_branch_id, parent_id, title, created_ms,
                        logical_size, chunk_file_size, sha256, chunk_count, snapshot_path)
                     VALUES (?1, ?2, ?3, ?4, 'Node', ?5, 10, 20, ?6, 1, ?7)",
                    params![
                        id,
                        artwork_a,
                        branch_a,
                        parent,
                        now,
                        digest,
                        format!("artworks/{artwork_a}/snapshots/{id}.lbc")
                    ],
                )
                .unwrap();
        }
        connection
            .execute(
                "UPDATE branches SET head_history_id = ?1 WHERE id = ?2",
                params![head_node, branch_a],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO history_edges
                   (child_history_id, parent_history_id, delta_path, delta_size)
                 VALUES (?1, ?2, ?3, 10)",
                params![
                    head_node,
                    root_node,
                    format!("artworks/{artwork_a}/deltas/{head_node}-to-{root_node}.lbd")
                ],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO final_artifacts
                   (id, branch_id, history_id, source_path, source_sha256, media_type,
                    byte_size, created_ms)
                 VALUES (?1, ?2, ?3, 'C:/exports/a.png', ?4, 'image/png', 10, ?5)",
                params![artifact_id, branch_a, head_node, digest, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO certification_configs (branch_id, updated_ms) VALUES (?1, ?2)",
                params![branch_a, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO certification_records
                   (id, final_artifact_id, branch_id, history_id, trustmark_enabled,
                    output_path, stored_path, output_sha256, output_bytes, title, creator,
                    rights_statement, authentication_content, created_ms)
                 VALUES (?1, ?2, ?3, ?4, 0, 'C:/exports/a-signed.jpg',
                    ?5, ?6, 10, 'Record', 'Creator', '', '', ?7)",
                params![
                    record_id,
                    artifact_id,
                    branch_a,
                    head_node,
                    format!("artworks/{artwork_a}/artifacts/{branch_a}/{record_id}.jpg"),
                    digest,
                    now
                ],
            )
            .unwrap();
        for (path_kind, path, reason) in [
            (
                "external_file",
                "C:/exports/old.jpg".to_owned(),
                "publish_failed",
            ),
            (
                "repository_file",
                format!("artworks/{artwork_a}/snapshots/orphan.lbc"),
                "history_branch_deletion",
            ),
            ("repository_file", "temp/scratch.bin".to_owned(), "scratch"),
        ] {
            connection
                .execute(
                    "INSERT INTO pending_file_cleanup
                       (id, path_kind, path, reason, created_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![storage::new_id(), path_kind, path, reason, now],
                )
                .unwrap();
        }
        if with_boards {
            connection
                .execute(
                    "INSERT INTO pin_boards
                       (id, artwork_id, name, sort_order, now_step, max_step, revision,
                        created_ms, updated_ms)
                     VALUES (1, ?1, 'Board', 0, 1, 1, ?2, ?3, ?3)",
                    params![artwork_a, "0".repeat(64), now],
                )
                .unwrap();
            let transform = r#"{"points":[[0.0,0.0],[1.0,0.0],[1.0,1.0],[0.0,1.0]],"uv":[[0.0,0.0],[1.0,0.0],[1.0,1.0],[0.0,1.0]]}"#;
            for (item_id, kind) in [(11, 0), (12, 1), (13, 2)] {
                connection
                    .execute(
                        "INSERT INTO pin_board_items (id, board_id, kind, created_ms)
                         VALUES (?1, 1, ?2, ?3)",
                        params![item_id, kind, now],
                    )
                    .unwrap();
            }
            connection
                .execute(
                    "INSERT INTO pin_board_bitmaps (item_id, file_path, width, height)
                     VALUES (11, ?1, 8, 8)",
                    [format!("artworks/{artwork_a}/boards/1/11.dds")],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO pin_board_texts
                       (item_id, text, font_family, font_size, color, align,
                        measured_width, measured_height)
                     VALUES (12, '旧文字', 'sans-serif', 20.0, '#112233', 'left', 60.0, 30.0)",
                    [],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO pin_board_strokes
                       (item_id, tool, color, stroke_width, width, height, geometry)
                     VALUES (13, 0, '#000000', 1.0, 10.0, 10.0, ?1)",
                    [vec![7u8; 16]],
                )
                .unwrap();
            for (item_id, step, layer) in [(11, 0, 1), (12, 0, 0), (13, 0, 3)] {
                connection
                    .execute(
                        "INSERT INTO pin_board_history
                           (board_id, item_id, step, deleted, layer, sort_order, transform_json)
                         VALUES (1, ?1, ?2, 0, ?3, 0, ?4)",
                        params![item_id, step, layer, transform],
                    )
                    .unwrap();
            }
        }
        drop(connection);

        if version < 6 {
            let connection = storage::open_repository(&root).unwrap();
            downgrade_to_version(&connection, version);
        }

        Seeded {
            directory,
            root,
            artwork_a,
            branch_a,
            head_node,
            empty_artwork,
            trashed_artwork,
            invalid_artwork,
            now,
        }
    }

    fn open_target(target: &std::path::Path) -> Connection {
        storage::open_database(&storage::database_path(target)).unwrap()
    }

    fn staging_artwork(target: &std::path::Path, artwork_id: &str) -> Connection {
        storage::open_database(&staging_artwork_database(target, artwork_id)).unwrap()
    }

    fn query_i64(connection: &Connection, sql: &str) -> i64 {
        connection.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn migrated_set(report: &SplitReport) -> BTreeSet<String> {
        report.migrated.iter().cloned().collect()
    }

    #[test]
    fn migrates_every_supported_source_version() {
        for version in 1..=6 {
            let seeded = seed(version, false);
            let work = seeded.directory.path().join("working.sqlite3");
            let prepared = crate::library::schema::source::prepare_v6_source(
                &storage::database_path(&seeded.root),
                &work,
            )
            .unwrap();
            let v6_path = if version == 6 {
                storage::database_path(&seeded.root)
            } else {
                work.clone()
            };
            drop(prepared);

            let target = seeded.directory.path().join(format!("target-{version}"));
            let report = split_v6_repository(&v6_path, &target).unwrap();

            assert_eq!(
                migrated_set(&report),
                [
                    seeded.artwork_a.clone(),
                    seeded.empty_artwork.clone(),
                    seeded.trashed_artwork.clone()
                ]
                .into_iter()
                .collect::<BTreeSet<_>>(),
                "v{version} 的成功作品集合"
            );
            assert_eq!(report.failed.len(), 1, "v{version} 的失败作品数");
            assert_eq!(report.failed[0].artwork_id, seeded.invalid_artwork);

            let root = open_target(&target);
            assert_eq!(
                root.query_row(
                    "SELECT CAST(value AS INTEGER) FROM repository_meta
                     WHERE key = 'schema_version'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
                V7_SCHEMA_VERSION
            );
            assert_eq!(query_i64(&root, "SELECT COUNT(*) FROM artworks"), 4);
            assert_eq!(query_i64(&root, "SELECT COUNT(*) FROM library_nodes"), 4);
            assert_eq!(query_i64(&root, "SELECT COUNT(*) FROM branch_index"), 1);
            assert_eq!(
                query_i64(&root, "SELECT COUNT(*) FROM certification_index"),
                1
            );
            let failed_reason: Option<String> = root
                .query_row(
                    "SELECT migration_failed_reason FROM artworks WHERE id = ?1",
                    [&seeded.invalid_artwork],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(failed_reason.is_some(), "v{version} 的失败作品必须有标记");
            let trashed: Option<i64> = root
                .query_row(
                    "SELECT trashed_ms FROM library_nodes WHERE id = ?1",
                    [&seeded.trashed_artwork],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(trashed, Some(seeded.now), "v{version} 的回收站状态");
            // 清理队列：external 与 temp 留根库，作品目录条目进作品库。
            assert_eq!(
                query_i64(&root, "SELECT COUNT(*) FROM pending_file_cleanup"),
                2
            );

            let artwork = staging_artwork(&target, &seeded.artwork_a);
            assert_eq!(query_i64(&artwork, "SELECT COUNT(*) FROM branches"), 1);
            assert_eq!(query_i64(&artwork, "SELECT COUNT(*) FROM history_nodes"), 2);
            assert_eq!(query_i64(&artwork, "SELECT COUNT(*) FROM history_edges"), 1);
            assert_eq!(
                query_i64(&artwork, "SELECT COUNT(*) FROM final_artifacts"),
                1
            );
            assert_eq!(
                query_i64(&artwork, "SELECT COUNT(*) FROM certification_records"),
                1
            );
            assert_eq!(
                query_i64(&artwork, "SELECT COUNT(*) FROM pending_file_cleanup"),
                1
            );
            assert_eq!(
                artwork
                    .query_row(
                        "SELECT value FROM artwork_meta WHERE key = 'artwork_id'",
                        [],
                        |row| row.get::<_, String>(0)
                    )
                    .unwrap(),
                seeded.artwork_a
            );
            assert_eq!(
                query_i64(&artwork, "SELECT COUNT(*) FROM pending_projection"),
                0,
                "拆库后的待投影表必须留空，根投影由源数据直接建立"
            );

            let empty = staging_artwork(&target, &seeded.empty_artwork);
            assert_eq!(query_i64(&empty, "SELECT COUNT(*) FROM branches"), 0);
            let trashed_db = staging_artwork(&target, &seeded.trashed_artwork);
            assert_eq!(query_i64(&trashed_db, "SELECT COUNT(*) FROM branches"), 0);
            assert!(
                !staging_artwork_database(&target, &seeded.invalid_artwork).exists(),
                "v{version} 的失败作品不应生成作品库"
            );
        }
    }

    #[test]
    fn copies_pin_board_items_strokes_and_keeps_text_style_defaults() {
        let seeded = seed(6, true);
        let target = seeded.directory.path().join("target");
        split_v6_repository(&storage::database_path(&seeded.root), &target).unwrap();

        let artwork = staging_artwork(&target, &seeded.artwork_a);
        assert_eq!(query_i64(&artwork, "SELECT COUNT(*) FROM pin_boards"), 1);
        assert_eq!(
            query_i64(&artwork, "SELECT COUNT(*) FROM pin_board_items"),
            3
        );
        assert_eq!(
            query_i64(&artwork, "SELECT COUNT(*) FROM pin_board_bitmaps"),
            1
        );
        assert_eq!(
            query_i64(&artwork, "SELECT COUNT(*) FROM pin_board_texts"),
            1
        );
        assert_eq!(
            query_i64(&artwork, "SELECT COUNT(*) FROM pin_board_strokes"),
            1
        );
        assert_eq!(
            query_i64(&artwork, "SELECT COUNT(*) FROM pin_board_history"),
            3
        );

        let styles: (i64, i64, i64, String) = artwork
            .query_row(
                "SELECT bold, italic, underline, text FROM pin_board_texts WHERE item_id = 12",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(styles, (0, 0, 0, "旧文字".to_owned()));

        let geometry: Vec<u8> = artwork
            .query_row(
                "SELECT geometry FROM pin_board_strokes WHERE item_id = 13",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(geometry, vec![7u8; 16]);
    }

    #[test]
    fn builds_the_certification_projection_from_source_records() {
        let seeded = seed(6, false);
        let target = seeded.directory.path().join("target");
        split_v6_repository(&storage::database_path(&seeded.root), &target).unwrap();

        let root = open_target(&target);
        let (artwork_id, title, creator, output_path, output_bytes): (
            String,
            String,
            String,
            String,
            i64,
        ) = root
            .query_row(
                "SELECT artwork_id, title, creator, output_path, output_bytes
                   FROM certification_index",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(artwork_id, seeded.artwork_a);
        assert_eq!(title, "Record");
        assert_eq!(creator, "Creator");
        assert_eq!(output_path, "C:/exports/a-signed.jpg");
        assert_eq!(output_bytes, 10);

        let branch_id: String = root
            .query_row("SELECT branch_id FROM branch_index", [], |row| row.get(0))
            .unwrap();
        assert_eq!(branch_id, seeded.branch_a);
    }

    #[test]
    fn rejects_a_source_that_is_not_at_v6() {
        let seeded = seed(5, false);
        let target = seeded.directory.path().join("target");
        let error =
            split_v6_repository(&storage::database_path(&seeded.root), &target).unwrap_err();
        assert!(error.contains_key(keys::errors::library::schema::split::split_v6_repository_with_progress::SOURCE_VERSION_MISMATCH), "{error}");
    }

    #[test]
    fn a_broken_root_copy_aborts_the_whole_split() {
        let seeded = seed(6, false);
        {
            let connection = storage::open_repository(&seeded.root).unwrap();
            connection
                .execute_batch("PRAGMA foreign_keys = OFF;")
                .unwrap();
            connection
                .execute(
                    "INSERT INTO artworks (id, created_ms, updated_ms) VALUES (?1, 0, 0)",
                    [storage::new_id()],
                )
                .unwrap();
        }
        let target = seeded.directory.path().join("target");
        let error =
            split_v6_repository(&storage::database_path(&seeded.root), &target).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::library::schema::split::copy_root_tables::RECORD_ASSOCIATION_CHECK_FAILED),
            "{error}"
        );
    }

    fn promote_to_final_layout(target: &std::path::Path) {
        let artworks = target.join("artworks");
        for entry in fs::read_dir(&artworks).unwrap() {
            let path = entry.unwrap().path();
            if !path.is_file()
                || path.extension().and_then(|value| value.to_str()) != Some("sqlite3")
            {
                continue;
            }
            let artwork_id = path.file_stem().unwrap().to_str().unwrap().to_owned();
            let directory = artworks.join(&artwork_id);
            fs::create_dir_all(&directory).unwrap();
            fs::rename(&path, directory.join(crate::storage::ARTWORK_DATABASE_NAME)).unwrap();
        }
    }

    #[test]
    fn validates_the_promoted_v7_repository() {
        let seeded = seed(6, true);
        let target = seeded.directory.path().join("target");
        split_v6_repository(&storage::database_path(&seeded.root), &target).unwrap();
        promote_to_final_layout(&target);
        validate_v7_repository(&target).unwrap();
    }

    #[test]
    fn validation_reports_a_corrupted_artwork_database() {
        let seeded = seed(6, false);
        let target = seeded.directory.path().join("target");
        split_v6_repository(&storage::database_path(&seeded.root), &target).unwrap();
        promote_to_final_layout(&target);
        let artwork_database = target
            .join("artworks")
            .join(&seeded.artwork_a)
            .join("artwork.sqlite3");
        fs::write(&artwork_database, b"not a database").unwrap();
        let error = validate_v7_repository(&target).unwrap_err();
        assert!(!error.to_string().is_empty());
    }
}
