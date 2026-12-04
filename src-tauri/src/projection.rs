//! 根库投影（`branch_index` / `certification_index`）的 outbox 应用与重放。
//!
//! 权威数据在作品库：作品库在自己的写事务里写入业务数据，同一事务里的触发器把
//! 待投影变更写进 `pending_projection`。本模块把待处理行按序号顺序幂等地应用
//! 到根库投影，成功后再从作品库删除这些行：
//!
//! - 根库应用失败（根库忙、进程崩溃、删除确认失败）不影响正确性：待处理行还在，
//!   下一次打开作品、启动全量重放或后台修复会重新执行；
//! - upsert 与 delete 都是幂等的，重复执行结果一致；
//! - 只复制跨作品热路径需要的字段，详情仍回作品库取。

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::{cancel::CancelToken, storage};

/// 一次应用的最大行数。由并发档位的 `TaskBudget::outbox_batch_rows` 设置；
/// 默认 200（中档）。
static PROJECTION_BATCH: AtomicUsize = AtomicUsize::new(200);

pub(crate) fn set_replay_batch(rows: usize) {
    PROJECTION_BATCH.store(rows.max(1), Ordering::Relaxed);
}

fn replay_batch() -> usize {
    PROJECTION_BATCH.load(Ordering::Relaxed)
}

const BRANCH_COLUMNS: &str = "branch_id, artwork_id, title, source_path, source_path_key,
    created_ms, backup_enabled, backup_interval_minutes, backup_retry_at_ms,
    last_check_ms, last_success_ms, last_error, last_check_elapsed_ms,
    consecutive_backup_failures, backup_disable_notice_pending, backup_quick_enabled,
    quick_hit_count, last_source_size, final_artifact_locked, updated_ms";

const CERTIFICATION_COLUMNS: &str = "record_id, artwork_id, branch_id, watermark_id,
    title, creator, output_path, output_bytes, validation_state, created_ms";

/// 读取投影时回填作品行的固定列：标题与「作品在回收站」标记。
///
/// 回收站状态只有根库的 `library_nodes` 有，投影表自己不带；树、调度、识别与
/// 清理回查都按同一别名 `node` 引用这两列，口径不再各写一遍。
pub(crate) const ARTWORK_NODE_TITLE: &str = "COALESCE(node.title, '')";
pub(crate) const ARTWORK_NODE_TRASHED: &str = "node.trashed_ms IS NOT NULL";

/// 读取投影时补作品行的 JOIN；`artwork_id_column` 是投影表里的作品 ID 列。
///
/// 别名固定为 `node`，与 [`ARTWORK_NODE_TITLE`] / [`ARTWORK_NODE_TRASHED`] 配套。
pub(crate) fn artwork_node_join(artwork_id_column: &str) -> String {
    format!("LEFT JOIN library_nodes node ON node.id = {artwork_id_column}")
}

/// 「作品行不在回收站」谓词；`alias` 是 `library_nodes` 在这条查询里的别名。
///
/// 调度候选、树读取与节点校验共读这一份判据：回收站里的作品不参与自动备份与校验。
pub(crate) fn artwork_not_trashed(alias: &str) -> String {
    format!("{alias}.trashed_ms IS NULL")
}

struct PendingProjection {
    seq: i64,
    change_kind: String,
    change_key: String,
    payload: String,
}

/// 应用一个作品的待投影变更，返回本次应用的行数。
///
/// 非 v7 仓库没有 outbox，直接返回 0；作品库缺失或损坏时返回错误，由调用方决定
/// 是否把它记为「该作品不可用」并继续其它作品。
pub(crate) fn apply_artwork(root: &Path, artwork_id: &str) -> Result<usize, String> {
    if !storage::is_split_repository(root)? {
        return Ok(0);
    }
    let handle = storage::ArtworkHandle::new(root, artwork_id)?;
    let mut artwork_connection = handle.open()?;
    // 根库连接在整轮重放里复用：一批一次事务已经保证了写入粒度，不必每批重开。
    let mut root_connection = storage::open_repository(root)?;
    let mut applied = 0;
    loop {
        let rows = load_batch(&artwork_connection)?;
        if rows.is_empty() {
            break;
        }
        apply_batch(&mut root_connection, &artwork_connection, &rows)?;
        delete_applied(&mut artwork_connection, &rows)?;
        applied += rows.len();
        if rows.len() < replay_batch() {
            break;
        }
    }
    Ok(applied)
}

/// 作品库提交后的立即重放入口。失败只记日志：待处理行仍在，下次打开、启动或
/// 后台重放会收敛；不要让投影滞后把已经成功的业务写入变成错误。
pub(crate) fn apply_after_write(handle: &storage::ArtworkHandle) {
    if let Err(error) = apply_artwork(handle.repository_root(), handle.artwork_id()) {
        log::warn!(
            "作品 {} 的投影重放失败，待下次打开或启动继续：{error}",
            handle.artwork_id()
        );
    }
}

/// 启动时对全部作品库重放待投影变更。
///
/// 单个作品失败只记日志并继续：投影滞后不会让仓库不可打开，下一次打开该作品或
/// 下一次启动会继续收敛。根库本身不可读时才返回错误。
#[allow(dead_code)] // 启动路由在批 4/5 接线；批 6 先提供重放入口与测试。
pub(crate) fn replay_all(root: &Path) -> Result<(), String> {
    if !storage::is_split_repository(root)? {
        return Ok(());
    }
    for artwork_id in crate::library::artwork_ids(root)? {
        if let Err(error) = apply_artwork(root, &artwork_id) {
            log::warn!("作品 {artwork_id} 的投影重放失败，待下次打开或启动继续：{error}");
        }
    }
    Ok(())
}

/// 手动重建根库认证索引的结果。单个作品库不可读时跳过并指名，不影响其它作品。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CertificationIndexRebuildReport {
    pub(crate) indexed: usize,
    pub(crate) total_artworks: usize,
    pub(crate) skipped_artworks: Vec<String>,
}

/// 扫描全部作品库重建根库 `certification_index`。
///
/// 调用方必须是持有跨作品屏障的前台长任务：重建先清空投影再逐作品回填，期间
/// 作品库不能有并发写入。单个作品库不可读时跳过并在结果里指名；该作品的记录
/// 会暂时从搜索中消失，等库可读后重放待处理行或再次重建即收敛。
pub(crate) fn rebuild_certification_index(
    root: &Path,
    cancel: &CancelToken,
    progress: impl Fn(&str, u64, u64),
) -> Result<CertificationIndexRebuildReport, String> {
    if !storage::is_split_repository(root)? {
        return Err("只有 v7 每作品一库的仓库支持重建认证索引".into());
    }
    let artwork_ids = crate::library::artwork_ids(root)?;
    let total = artwork_ids.len() as u64;
    let mut root_connection = storage::open_repository(root)?;
    root_connection
        .execute("DELETE FROM certification_index", [])
        .map_err(storage::database_error)?;
    let mut indexed = 0;
    let mut skipped_artworks = Vec::new();
    for (position, artwork_id) in artwork_ids.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err("重建认证索引已取消".into());
        }
        progress(
            &format!("正在重建作品 {artwork_id} 的认证索引"),
            position as u64,
            total,
        );
        match rebuild_artwork_index(&mut root_connection, root, artwork_id) {
            Ok(count) => indexed += count,
            Err(error) => {
                log::warn!("作品 {artwork_id} 的认证索引重建失败，已跳过：{error}");
                skipped_artworks.push(artwork_id.clone());
            }
        }
    }
    progress("认证索引重建完成", total, total);
    Ok(CertificationIndexRebuildReport {
        indexed,
        total_artworks: artwork_ids.len(),
        skipped_artworks,
    })
}

fn rebuild_artwork_index(
    root_connection: &mut Connection,
    root: &Path,
    artwork_id: &str,
) -> Result<usize, String> {
    let handle = storage::ArtworkHandle::new(root, artwork_id)?;
    let artwork_connection = handle.open()?;
    let mut statement = artwork_connection
        .prepare(
            "SELECT record.id, branch.artwork_id, record.branch_id, record.watermark_id,
                    record.title, record.creator, record.output_path, record.output_bytes,
                    record.validation_state, record.created_ms
               FROM certification_records record
               JOIN branches branch ON branch.id = record.branch_id",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, u64>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, i64>(9)?,
            ))
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    let transaction = root_connection
        .transaction()
        .map_err(storage::database_error)?;
    for (
        record_id,
        row_artwork_id,
        branch_id,
        watermark_id,
        title,
        creator,
        output_path,
        output_bytes,
        validation_state,
        created_ms,
    ) in &rows
    {
        transaction
            .execute(
                &format!(
                    "INSERT INTO certification_index ({CERTIFICATION_COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(record_id) DO UPDATE SET
                       artwork_id=excluded.artwork_id, branch_id=excluded.branch_id,
                       watermark_id=excluded.watermark_id, title=excluded.title,
                       creator=excluded.creator, output_path=excluded.output_path,
                       output_bytes=excluded.output_bytes,
                       validation_state=excluded.validation_state,
                       created_ms=excluded.created_ms"
                ),
                params![
                    record_id,
                    row_artwork_id,
                    branch_id,
                    watermark_id,
                    title,
                    creator,
                    output_path,
                    output_bytes,
                    validation_state,
                    created_ms,
                ],
            )
            .map_err(storage::database_error)?;
    }
    transaction.commit().map_err(storage::database_error)?;
    Ok(rows.len())
}

fn load_batch(connection: &Connection) -> Result<Vec<PendingProjection>, String> {
    let mut statement = connection
        .prepare(
            "SELECT seq, change_kind, change_key, payload
               FROM pending_projection
              ORDER BY seq
              LIMIT ?1",
        )
        .map_err(storage::database_error)?;
    let batch = i64::try_from(replay_batch()).unwrap_or(i64::MAX);
    let rows = statement
        .query_map([batch], |row| {
            Ok(PendingProjection {
                seq: row.get(0)?,
                change_kind: row.get(1)?,
                change_key: row.get(2)?,
                payload: row.get(3)?,
            })
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(rows)
}

fn apply_batch(
    root: &mut Connection,
    artwork_connection: &Connection,
    rows: &[PendingProjection],
) -> Result<(), String> {
    let transaction = root.transaction().map_err(storage::database_error)?;
    for row in rows {
        match row.change_kind.as_str() {
            "branch" => apply_branch(&transaction, artwork_connection, row)?,
            "certification" => apply_certification(&transaction, artwork_connection, row)?,
            other => return Err(format!("未知的待投影变更类型：{other}")),
        }
    }
    transaction.commit().map_err(storage::database_error)
}

fn apply_branch(
    root: &rusqlite::Transaction<'_>,
    artwork: &Connection,
    row: &PendingProjection,
) -> Result<(), String> {
    if row.payload == "delete" {
        root.execute(
            "DELETE FROM branch_index WHERE branch_id = ?1",
            [&row.change_key],
        )
        .map_err(storage::database_error)?;
        // 分支删除会级联删除认证记录；记录侧的删除 outbox 可能因父行已消失而
        // 无法生成，因此在这里一并清掉该分支的认证投影。
        root.execute(
            "DELETE FROM certification_index WHERE branch_id = ?1",
            [&row.change_key],
        )
        .map_err(storage::database_error)?;
        return Ok(());
    }
    let branch = load_branch(artwork, &row.change_key)?;
    match branch {
        Some(branch) => upsert_branch_index(root, &branch)?,
        None => {
            root.execute(
                "DELETE FROM branch_index WHERE branch_id = ?1",
                [&row.change_key],
            )
            .map_err(storage::database_error)?;
            root.execute(
                "DELETE FROM certification_index WHERE branch_id = ?1",
                [&row.change_key],
            )
            .map_err(storage::database_error)?;
        }
    }
    Ok(())
}

/// 把一个分支写入根库投影（幂等 upsert）。outbox 重放与导入时的整份重建共用这条 SQL。
fn upsert_branch_index(
    root: &rusqlite::Transaction<'_>,
    branch: &BranchProjection,
) -> Result<(), String> {
    root.execute(
        &format!(
            "INSERT INTO branch_index ({BRANCH_COLUMNS})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                     ?15, ?16, ?17, ?18, ?19, ?20)
             ON CONFLICT(branch_id) DO UPDATE SET
               artwork_id=excluded.artwork_id, title=excluded.title,
               source_path=excluded.source_path,
               source_path_key=excluded.source_path_key,
               created_ms=excluded.created_ms,
               backup_enabled=excluded.backup_enabled,
               backup_interval_minutes=excluded.backup_interval_minutes,
               backup_retry_at_ms=excluded.backup_retry_at_ms,
               last_check_ms=excluded.last_check_ms,
               last_success_ms=excluded.last_success_ms,
               last_error=excluded.last_error,
               last_check_elapsed_ms=excluded.last_check_elapsed_ms,
               consecutive_backup_failures=excluded.consecutive_backup_failures,
               backup_disable_notice_pending=excluded.backup_disable_notice_pending,
               backup_quick_enabled=excluded.backup_quick_enabled,
               quick_hit_count=excluded.quick_hit_count,
               last_source_size=excluded.last_source_size,
               final_artifact_locked=excluded.final_artifact_locked,
               updated_ms=excluded.updated_ms"
        ),
        params![
            branch.branch_id,
            branch.artwork_id,
            branch.title,
            branch.source_path,
            branch.source_path_key,
            branch.created_ms,
            branch.backup_enabled,
            branch.backup_interval_minutes,
            branch.backup_retry_at_ms,
            branch.last_check_ms,
            branch.last_success_ms,
            branch.last_error,
            branch.last_check_elapsed_ms,
            branch.consecutive_backup_failures,
            branch.backup_disable_notice_pending,
            branch.backup_quick_enabled,
            branch.quick_hit_count,
            branch.last_source_size,
            branch.final_artifact_locked,
            branch.updated_ms,
        ],
    )
    .map_err(storage::database_error)?;
    Ok(())
}

/// 按作品库现有分支重建该作品在根库的 `branch_index`。
///
/// 认领一个已有作品库时使用：作品库可能来自另一个仓库，`pending_projection` 里
/// 没有本仓库能消费的历史，投影只能从分支权威数据整份重建。整份删除与逐条 upsert
/// 在同一个根库事务里完成。
pub(crate) fn rebuild_branch_index(root: &Path, artwork_id: &str) -> Result<usize, String> {
    if !storage::is_split_repository(root)? {
        return Ok(0);
    }
    let handle = storage::ArtworkHandle::new(root, artwork_id)?;
    let artwork_connection = handle.open()?;
    let mut root_connection = storage::open_repository(root)?;
    let transaction = root_connection
        .transaction()
        .map_err(storage::database_error)?;
    let written = write_branch_index(&transaction, &artwork_connection, artwork_id)?;
    transaction.commit().map_err(storage::database_error)?;
    Ok(written)
}

/// 在调用方给定的根库事务里整份重建一个作品的分支投影。
///
/// 认领作品库时与根库的作品行写入共用同一个事务：任何一步失败都不会留下「作品已
/// 入库但树里看不到分支」的半完成状态。
pub(crate) fn write_branch_index(
    root_transaction: &rusqlite::Transaction<'_>,
    artwork_connection: &Connection,
    artwork_id: &str,
) -> Result<usize, String> {
    let branch_ids = {
        let mut statement = artwork_connection
            .prepare("SELECT id FROM branches WHERE artwork_id = ?1 ORDER BY created_ms, id")
            .map_err(storage::database_error)?;
        let rows = statement
            .query_map([artwork_id], |row| row.get::<_, String>(0))
            .map_err(storage::database_error)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(storage::database_error)?
    };
    root_transaction
        .execute(
            "DELETE FROM branch_index WHERE artwork_id = ?1",
            [artwork_id],
        )
        .map_err(storage::database_error)?;
    let mut written = 0;
    for branch_id in &branch_ids {
        if let Some(branch) = load_branch(artwork_connection, branch_id)? {
            upsert_branch_index(root_transaction, &branch)?;
            written += 1;
        }
    }
    Ok(written)
}

/// 按作品库里的认证记录重建该作品的根库 `certification_index`（导入认领时使用）。
///
/// 与 [`write_branch_index`] 同事务执行：认领失败时两份投影一起回滚，不会出现
/// “分支可见、认证搜不到”的半截状态。
pub(crate) fn write_certification_index(
    root_transaction: &rusqlite::Transaction<'_>,
    artwork_connection: &Connection,
    artwork_id: &str,
) -> Result<usize, String> {
    let record_ids = {
        let mut statement = artwork_connection
            .prepare(
                "SELECT record.id FROM certification_records record
                   JOIN branches branch ON branch.id = record.branch_id
                  WHERE branch.artwork_id = ?1
                  ORDER BY record.created_ms, record.id",
            )
            .map_err(storage::database_error)?;
        let rows = statement
            .query_map([artwork_id], |row| row.get::<_, String>(0))
            .map_err(storage::database_error)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(storage::database_error)?
    };
    root_transaction
        .execute(
            "DELETE FROM certification_index WHERE artwork_id = ?1",
            [artwork_id],
        )
        .map_err(storage::database_error)?;
    let mut written = 0;
    for record_id in &record_ids {
        if let Some(record) = load_certification(artwork_connection, record_id)? {
            upsert_certification_index(root_transaction, &record)?;
            written += 1;
        }
    }
    Ok(written)
}

fn apply_certification(
    root: &rusqlite::Transaction<'_>,
    artwork: &Connection,
    row: &PendingProjection,
) -> Result<(), String> {
    if row.payload == "delete" {
        root.execute(
            "DELETE FROM certification_index WHERE record_id = ?1",
            [&row.change_key],
        )
        .map_err(storage::database_error)?;
        return Ok(());
    }
    let record = load_certification(artwork, &row.change_key)?;
    match record {
        Some(record) => upsert_certification_index(root, &record)?,
        None => {
            root.execute(
                "DELETE FROM certification_index WHERE record_id = ?1",
                [&row.change_key],
            )
            .map_err(storage::database_error)?;
        }
    }
    Ok(())
}

/// 写入一条认证投影（幂等 upsert）。outbox 重放与导入时的整份重建共用这条 SQL。
fn upsert_certification_index(
    root: &rusqlite::Transaction<'_>,
    record: &CertificationProjection,
) -> Result<(), String> {
    root.execute(
        &format!(
            "INSERT INTO certification_index ({CERTIFICATION_COLUMNS})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(record_id) DO UPDATE SET
               artwork_id=excluded.artwork_id, branch_id=excluded.branch_id,
               watermark_id=excluded.watermark_id, title=excluded.title,
               creator=excluded.creator, output_path=excluded.output_path,
               output_bytes=excluded.output_bytes,
               validation_state=excluded.validation_state,
               created_ms=excluded.created_ms"
        ),
        params![
            record.record_id,
            record.artwork_id,
            record.branch_id,
            record.watermark_id,
            record.title,
            record.creator,
            record.output_path,
            record.output_bytes,
            record.validation_state,
            record.created_ms,
        ],
    )
    .map(|_| ())
    .map_err(storage::database_error)
}

fn delete_applied(connection: &mut Connection, rows: &[PendingProjection]) -> Result<(), String> {
    let transaction = connection.transaction().map_err(storage::database_error)?;
    for row in rows {
        transaction
            .execute("DELETE FROM pending_projection WHERE seq = ?1", [row.seq])
            .map_err(storage::database_error)?;
    }
    transaction.commit().map_err(storage::database_error)
}

struct BranchProjection {
    branch_id: String,
    artwork_id: String,
    title: String,
    source_path: String,
    source_path_key: String,
    created_ms: i64,
    backup_enabled: i64,
    backup_interval_minutes: i64,
    backup_retry_at_ms: Option<i64>,
    last_check_ms: Option<i64>,
    last_success_ms: Option<i64>,
    last_error: Option<String>,
    last_check_elapsed_ms: Option<i64>,
    consecutive_backup_failures: i64,
    backup_disable_notice_pending: i64,
    backup_quick_enabled: i64,
    quick_hit_count: i64,
    last_source_size: Option<i64>,
    final_artifact_locked: i64,
    updated_ms: i64,
}

fn load_branch(
    connection: &Connection,
    branch_id: &str,
) -> Result<Option<BranchProjection>, String> {
    connection
        .query_row(
            "SELECT id, artwork_id, title, source_path, source_path_key, created_ms,
                    backup_enabled, backup_interval_minutes, backup_retry_at_ms,
                    last_check_ms, last_success_ms, last_error, last_check_elapsed_ms,
                    consecutive_backup_failures, backup_disable_notice_pending,
                    backup_quick_enabled, quick_hit_count, last_source_size,
                    EXISTS(SELECT 1 FROM final_artifacts f WHERE f.branch_id = branches.id),
                    updated_ms
               FROM branches WHERE id = ?1",
            [branch_id],
            |row| {
                Ok(BranchProjection {
                    branch_id: row.get(0)?,
                    artwork_id: row.get(1)?,
                    title: row.get(2)?,
                    source_path: row.get(3)?,
                    source_path_key: row.get(4)?,
                    created_ms: row.get(5)?,
                    backup_enabled: row.get(6)?,
                    backup_interval_minutes: row.get(7)?,
                    backup_retry_at_ms: row.get(8)?,
                    last_check_ms: row.get(9)?,
                    last_success_ms: row.get(10)?,
                    last_error: row.get(11)?,
                    last_check_elapsed_ms: row.get(12)?,
                    consecutive_backup_failures: row.get(13)?,
                    backup_disable_notice_pending: row.get(14)?,
                    backup_quick_enabled: row.get(15)?,
                    quick_hit_count: row.get(16)?,
                    last_source_size: row.get(17)?,
                    final_artifact_locked: row.get(18)?,
                    updated_ms: row.get(19)?,
                })
            },
        )
        .optional()
        .map_err(storage::database_error)
}

struct CertificationProjection {
    record_id: String,
    artwork_id: String,
    branch_id: String,
    watermark_id: Option<String>,
    title: String,
    creator: String,
    output_path: String,
    output_bytes: i64,
    validation_state: Option<String>,
    created_ms: i64,
}

fn load_certification(
    connection: &Connection,
    record_id: &str,
) -> Result<Option<CertificationProjection>, String> {
    connection
        .query_row(
            "SELECT record.id, branch.artwork_id, record.branch_id, record.watermark_id,
                    record.title, record.creator, record.output_path, record.output_bytes,
                    record.validation_state, record.created_ms
               FROM certification_records record
               JOIN branches branch ON branch.id = record.branch_id
              WHERE record.id = ?1",
            [record_id],
            |row| {
                Ok(CertificationProjection {
                    record_id: row.get(0)?,
                    artwork_id: row.get(1)?,
                    branch_id: row.get(2)?,
                    watermark_id: row.get(3)?,
                    title: row.get(4)?,
                    creator: row.get(5)?,
                    output_path: row.get(6)?,
                    output_bytes: row.get(7)?,
                    validation_state: row.get(8)?,
                    created_ms: row.get(9)?,
                })
            },
        )
        .optional()
        .map_err(storage::database_error)
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;
    use crate::library::test_support::SplitFixture;

    fn pending_count(connection: &Connection) -> i64 {
        connection
            .query_row("SELECT COUNT(*) FROM pending_projection", [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    #[test]
    fn branch_writes_are_queued_and_applied_to_the_root_projection() {
        let fixture = SplitFixture::new();
        let artwork = fixture.artwork_connection(&fixture.artwork_id);
        assert_eq!(pending_count(&artwork), 1, "插入分支必须同事务写入 outbox");

        assert_eq!(
            apply_artwork(&fixture.root, &fixture.artwork_id).unwrap(),
            1
        );
        assert_eq!(pending_count(&artwork), 0);
        let root = fixture.root_connection();
        let indexed: (String, String, Option<i64>) = root
            .query_row(
                "SELECT artwork_id, title, final_artifact_locked
                   FROM branch_index WHERE branch_id = ?1",
                [&fixture.branch_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            indexed,
            (fixture.artwork_id.clone(), "Main".to_owned(), Some(0))
        );
    }

    #[test]
    fn branch_updates_and_deletes_converge() {
        let fixture = SplitFixture::new();
        apply_artwork(&fixture.root, &fixture.artwork_id).unwrap();

        let artwork = fixture.artwork_connection(&fixture.artwork_id);
        artwork
            .execute(
                "UPDATE branches SET title = 'Renamed', backup_disable_notice_pending = 1
                 WHERE id = ?1",
                [&fixture.branch_id],
            )
            .unwrap();
        apply_artwork(&fixture.root, &fixture.artwork_id).unwrap();
        let root = fixture.root_connection();
        let indexed: (String, Option<i64>) = root
            .query_row(
                "SELECT title, backup_disable_notice_pending
                   FROM branch_index WHERE branch_id = ?1",
                [&fixture.branch_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(indexed, ("Renamed".to_owned(), Some(1)));

        artwork
            .execute("DELETE FROM branches WHERE id = ?1", [&fixture.branch_id])
            .unwrap();
        apply_artwork(&fixture.root, &fixture.artwork_id).unwrap();
        let remaining: i64 = root
            .query_row(
                "SELECT COUNT(*) FROM branch_index WHERE branch_id = ?1",
                [&fixture.branch_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
    }

    #[test]
    fn certification_records_and_deletes_converge() {
        let fixture = SplitFixture::new();
        let artwork = fixture.artwork_connection(&fixture.artwork_id);
        let history_id = storage::new_id();
        let artifact_id = storage::new_id();
        let record_id = storage::new_id();
        let digest = "a".repeat(64);
        artwork
            .execute(
                "INSERT INTO history_nodes
                   (id, artwork_id, created_on_branch_id, title, created_ms, logical_size,
                    chunk_file_size, sha256, chunk_count, snapshot_path)
                 VALUES (?1, ?2, ?3, 'Node', 1, 10, 10, ?4, 1, 'artworks/snapshot.lbc')",
                params![history_id, fixture.artwork_id, fixture.branch_id, digest],
            )
            .unwrap();
        artwork
            .execute(
                "INSERT INTO final_artifacts
                   (id, branch_id, history_id, source_path, source_sha256, media_type,
                    byte_size, created_ms)
                 VALUES (?1, ?2, ?3, 'artworks/final.png', ?4, 'image/png', 10, 1)",
                params![artifact_id, fixture.branch_id, history_id, digest],
            )
            .unwrap();
        artwork
            .execute(
                "INSERT INTO certification_records
                   (id, final_artifact_id, branch_id, history_id, trustmark_enabled,
                    output_path, stored_path, output_sha256, output_bytes, title, creator,
                    rights_statement, authentication_content, created_ms)
                 VALUES (?1, ?2, ?3, ?4, 0, 'C:/exports/out.jpg', 'artworks/copy.jpg',
                         ?5, 10, 'Record', 'Creator', '', '', 1)",
                params![
                    record_id,
                    artifact_id,
                    fixture.branch_id,
                    history_id,
                    digest
                ],
            )
            .unwrap();

        apply_artwork(&fixture.root, &fixture.artwork_id).unwrap();
        let root = fixture.root_connection();
        let indexed: (String, String) = root
            .query_row(
                "SELECT artwork_id, title FROM certification_index WHERE record_id = ?1",
                [&record_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(indexed, (fixture.artwork_id.clone(), "Record".to_owned()));

        artwork
            .execute(
                "DELETE FROM certification_records WHERE id = ?1",
                [&record_id],
            )
            .unwrap();
        apply_artwork(&fixture.root, &fixture.artwork_id).unwrap();
        let remaining: i64 = root
            .query_row(
                "SELECT COUNT(*) FROM certification_index WHERE record_id = ?1",
                [&record_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
    }

    #[test]
    fn manual_rebuild_repopulates_certification_index_from_artwork_databases() {
        let fixture = SplitFixture::new();
        let artwork = fixture.artwork_connection(&fixture.artwork_id);
        let history_id = storage::new_id();
        let artifact_id = storage::new_id();
        let record_id = storage::new_id();
        let digest = "b".repeat(64);
        artwork
            .execute(
                "INSERT INTO history_nodes
                   (id, artwork_id, created_on_branch_id, title, created_ms, logical_size,
                    chunk_file_size, sha256, chunk_count, snapshot_path)
                 VALUES (?1, ?2, ?3, 'Node', 1, 10, 10, ?4, 1, 'artworks/snapshot.lbc')",
                params![history_id, fixture.artwork_id, fixture.branch_id, digest],
            )
            .unwrap();
        artwork
            .execute(
                "INSERT INTO final_artifacts
                   (id, branch_id, history_id, source_path, source_sha256, media_type,
                    byte_size, created_ms)
                 VALUES (?1, ?2, ?3, 'artworks/final.png', ?4, 'image/png', 10, 1)",
                params![artifact_id, fixture.branch_id, history_id, digest],
            )
            .unwrap();
        artwork
            .execute(
                "INSERT INTO certification_records
                   (id, final_artifact_id, branch_id, history_id, trustmark_enabled,
                    output_path, stored_path, output_sha256, output_bytes, title, creator,
                    rights_statement, authentication_content, created_ms)
                 VALUES (?1, ?2, ?3, ?4, 0, 'C:/exports/out.jpg', 'artworks/copy.jpg',
                         ?5, 10, 'Rebuilt', 'Creator', '', '', 1)",
                params![
                    record_id,
                    artifact_id,
                    fixture.branch_id,
                    history_id,
                    digest
                ],
            )
            .unwrap();

        let report = rebuild_certification_index(
            &fixture.root,
            &crate::cancel::CancelToken::standalone(),
            |_, _, _| {},
        )
        .unwrap();

        assert_eq!(report.indexed, 1);
        assert!(report.skipped_artworks.is_empty());
        let root = fixture.root_connection();
        let indexed: (String, String) = root
            .query_row(
                "SELECT artwork_id, title FROM certification_index WHERE record_id = ?1",
                [&record_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(indexed, (fixture.artwork_id.clone(), "Rebuilt".to_owned()));
    }

    #[test]
    fn applying_twice_is_idempotent() {
        let fixture = SplitFixture::new();
        assert_eq!(
            apply_artwork(&fixture.root, &fixture.artwork_id).unwrap(),
            1
        );
        assert_eq!(
            apply_artwork(&fixture.root, &fixture.artwork_id).unwrap(),
            0
        );
        replay_all(&fixture.root).unwrap();
        let root = fixture.root_connection();
        let rows: i64 = root
            .query_row("SELECT COUNT(*) FROM branch_index", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn replay_all_covers_every_artwork() {
        let fixture = SplitFixture::new();
        let second = fixture.add_artwork("Second", 1, false);
        fixture.insert_branch(&second, "Main");
        replay_all(&fixture.root).unwrap();
        let root = fixture.root_connection();
        let rows: i64 = root
            .query_row("SELECT COUNT(*) FROM branch_index", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 2);
    }
}
