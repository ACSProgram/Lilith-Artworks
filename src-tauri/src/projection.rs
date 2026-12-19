//! 根库投影（`branch_index` / `certification_index`）的 outbox 应用与重放。
//!
//! 权威数据在作品库：作品库在自己的写事务里写入业务数据，同一事务里的触发器把
//! 待投影变更写进 `pending_projection`。本模块把待处理行按序号顺序幂等地应用
//! 到根库投影，成功后再从作品库删除这些行：
//!
//! - 根库应用失败（根库忙、进程崩溃、删除确认失败）不影响正确性：待处理行还在，
//!   下一次打开作品、启动全量重放或后台修复会重新执行；历史写入的重放失败还会把
//!   该作品的调度摘要标成「未知」，空闲校验因此不会按旧摘要跳过它；
//! - upsert 与 delete 都是幂等的，重复执行结果一致；
//! - 只复制跨作品热路径需要的字段，详情仍回作品库取。
//!
//! 历史写入后的重放（[`apply_after_write_history`]）顺带按作品库权威值回写根库的
//! 每作品调度摘要，历史删除后的重放顺带按队列复核清理标记，两者都与清脏标记共用同
//! 一次根库事务。因此本模块与 `history`、`cleanup` 互有调用：历史写入调这里重放，
//! 重放读它们的摘要口径与队列状态。新增依赖前先判断它是否属于这个闭环，不要把它变
//! 成模块间的自由引用。

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;

use crate::error::{keys, AppError};
use crate::i18n::UiKey;
use crate::{
    cancel::CancelToken,
    library::{known_artworks, prune_deleted},
    storage,
};

/// 一次应用的最大行数。由并发档位的 `TaskBudget::outbox_batch_rows` 设置；
/// 默认 200（中档）。
static PROJECTION_BATCH: AtomicUsize = AtomicUsize::new(200);

pub(crate) fn set_replay_batch(rows: usize) {
    PROJECTION_BATCH.store(rows.max(1), Ordering::Relaxed);
}

fn replay_batch() -> usize {
    PROJECTION_BATCH.load(Ordering::Relaxed)
}

// 测试专用的作品库打开计数。
//
// 线程局部而不是全局：测试并行跑，全局计数会互相干扰。只统计进入重放的作品，
// 用来断言「干净作品没有被打开」。
#[cfg(test)]
thread_local! {
    static ARTWORK_OPEN_PROBE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn reset_artwork_open_probe() {
    ARTWORK_OPEN_PROBE.with(|opens| opens.set(0));
}

#[cfg(test)]
fn artwork_open_probe() -> usize {
    ARTWORK_OPEN_PROBE.with(std::cell::Cell::get)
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

/// 根库 `repository_meta` 里「待投影作品」标记的键，值是脏作品 ID 列表。
///
/// 一行一个 ID，按 ID 排序。缺这一行表示旧仓库或第一次写入之前：全部作品按脏处理，
/// 重放一次后收敛成显式集合。标记只回答「可能有待投影行」，命中后仍要开作品库读
/// outbox 确认——标记与 outbox 不一致时以 outbox 为准。
const DIRTY_KEY: &str = "projection_dirty";

/// 连接打开的根库是否是 v7 每作品一库。
fn split_repository(connection: &Connection) -> Result<bool, AppError> {
    let version: i64 = connection
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM repository_meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .map_err(storage::database_error)?;
    Ok(version == storage::SPLIT_SCHEMA_VERSION)
}

/// 读取脏集合；`None` 表示根库没有这一行（旧仓库），调用方按全部作品处理。
fn read_dirty_ids(connection: &Connection) -> Result<Option<Vec<String>>, AppError> {
    storage::read_repository_id_set(connection, DIRTY_KEY)
}

fn write_dirty_ids(connection: &Connection, ids: &[String]) -> Result<(), AppError> {
    storage::write_repository_id_set(connection, DIRTY_KEY, ids)
}

/// 读脏集合，并说明是否需要把它落成显式集合。
///
/// 缺行（旧仓库或第一次写入之前）时按全部作品返回并置位，调用方负责把这份显式
/// 集合写回；已有行时原样返回，由调用方决定是否改写。
fn dirty_set(connection: &Connection) -> Result<(Vec<String>, bool), AppError> {
    match read_dirty_ids(connection)? {
        Some(ids) => Ok((ids, false)),
        None => Ok((crate::library::artwork_ids_in(connection)?, true)),
    }
}

/// 在调用方已有的根库事务里把作品加入脏集合。
///
/// 新建作品、导入空目录与认领都在根库事务里顺带置脏，不另开事务；置脏失败会随
/// 整个事务回滚，不会留下「作品已写入但标记没落」的半完成状态。同一事务里也登记
/// 清理队列标记：认领的作品库可能带着它的队列条目，一次性重建投影后还要让清理
/// 重放看得见它。
pub(crate) fn mark_dirty_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
    artwork_id: &str,
) -> Result<(), AppError> {
    let (mut ids, materialized) = dirty_set(transaction)?;
    let inserted = !ids.iter().any(|id| id == artwork_id);
    if inserted {
        ids.push(artwork_id.to_owned());
        ids.sort();
    }
    if materialized || inserted {
        write_dirty_ids(transaction, &ids)?;
    }
    crate::cleanup::mark_cleanup_dirty_in_transaction(transaction, artwork_id)?;
    Ok(())
}

/// 作品写事务之前置脏：根库小事务，写失败即上抛、中止本次作品写入。
///
/// 写前标记封住「作品事务已提交、投影还没应用或进程中止」的窗口：标记先落，重放
/// 就不会漏掉这个作品。同一事务顺带登记清理队列标记：投影写路径同时可能把文件
/// 入队作品清理队列（分支删除、精简、取消发布等）。应用成功后的 [`clear_dirty`]
/// 会按队列实际状态复核这一行，所以没有产生清理条目的普通提交不会长期留在集合里。
/// v6 单库没有 outbox，直接跳过。
pub(crate) fn mark_dirty(handle: &storage::ArtworkHandle) -> Result<(), AppError> {
    if !handle.is_split() {
        return Ok(());
    }
    let mut connection = storage::open_repository(handle.repository_root())?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage::database_error)?;
    mark_dirty_in_transaction(&transaction, handle.artwork_id())?;
    transaction.commit().map_err(storage::database_error)
}

/// 投影应用成功后清掉本作品的标记；缺行时按「全部作品」落成显式集合。
///
/// `summary` 非空时在同一根库事务里顺带回写该作品的调度摘要，避免历史写入后多一次
/// 根库事务；`cleanup_pending` 是该作品队列的实际状态，同一事务里顺带把清理标记
/// 收窄到真正有队列条目的作品，普通提交不会长期留在清理集合里被反复开库确认。
fn clear_dirty(
    connection: &mut Connection,
    artwork_id: &str,
    summary: Option<&crate::history::ArtworkScheduleSummary>,
    cleanup_pending: bool,
) -> Result<(), AppError> {
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage::database_error)?;
    let (mut ids, materialized) = dirty_set(&transaction)?;
    let length = ids.len();
    ids.retain(|id| id != artwork_id);
    if materialized || ids.len() != length {
        write_dirty_ids(&transaction, &ids)?;
    }
    if let Some(summary) = summary {
        crate::history::store_schedule_summary(&transaction, artwork_id, summary)?;
    }
    crate::cleanup::set_cleanup_dirty_in_transaction(&transaction, artwork_id, cleanup_pending)?;
    transaction.commit().map_err(storage::database_error)
}

/// 全量校验后的脏集合校准：按刚读到的 outbox 状态修正**已扫过**的作品。
///
/// 正常打开不扫作品库，无法发现「标记干净但 outbox 非空」的漏标；`verify`、升级自检与
/// 恢复校验本来就会逐库打开仓库内作品，借这次扫描把标记改准。外置作品不在扫描范围，
/// 保留原标记；已删除作品的 ID 修剪掉。
pub(crate) fn reconcile_dirty_after_scan(
    root: &Path,
    scanned: &[(String, bool)],
) -> Result<(), AppError> {
    let mut connection = storage::open_repository(root)?;
    if !split_repository(&connection)? {
        return Ok(());
    }
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage::database_error)?;
    let all = crate::library::artwork_ids_in(&transaction)?;
    let known = known_artworks(&all);
    let mut ids = read_dirty_ids(&transaction)?.unwrap_or_else(|| all.clone());
    prune_deleted(&mut ids, &known);
    for (artwork_id, pending) in scanned {
        if !known.contains(artwork_id.as_str()) {
            continue;
        }
        let listed = ids.iter().any(|id| id == artwork_id);
        match (pending, listed) {
            (true, false) => ids.push(artwork_id.clone()),
            (false, true) => ids.retain(|id| id != artwork_id),
            _ => {}
        }
    }
    ids.sort();
    write_dirty_ids(&transaction, &ids)?;
    transaction.commit().map_err(storage::database_error)
}

/// 从根库读「可能有待投影变更」的作品 ID，供跨作品聚合按需开库。
///
/// 缺行或读失败按全部作品处理（只用于快速判定，命中后仍要开库确认）；集合里指向
/// 已删除作品的 ID 在返回值里剔除但**不回写**——调用方可能在备份的只读阶段，不能
/// 在这个时点改根库。
pub(crate) fn pending_projection_artwork_ids(root: &Path) -> Result<Vec<String>, AppError> {
    let connection = storage::open_repository(root)?;
    if !split_repository(&connection)? {
        return Ok(Vec::new());
    }
    let all = crate::library::artwork_ids_in(&connection)?;
    let mut ids = match read_dirty_ids(&connection) {
        Ok(Some(ids)) => ids,
        Ok(None) => return Ok(all),
        Err(error) => {
            log::warn!("读取待投影标记失败，按全部作品处理：{error}");
            return Ok(all);
        }
    };
    let _ = prune_deleted(&mut ids, &known_artworks(&all));
    Ok(ids)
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
pub(crate) fn apply_artwork(root: &Path, artwork_id: &str) -> Result<usize, AppError> {
    let mut root_connection = storage::open_repository(root)?;
    if !split_repository(&root_connection)? {
        return Ok(0);
    }
    apply_split_artwork(&mut root_connection, root, artwork_id, true)
}

/// 在调用方给出的根库连接上应用一个作品；根库连接在整轮重放里复用。
///
/// 待处理行按批次应用，全部应用成功后在同一根库连接上清掉该作品的脏标记；任何
/// 一步失败都保持标记，下一次重放按幂等 upsert 继续收敛。`refresh_summary` 为真时
/// 顺带按作品库权威值重算调度摘要（历史内容变化后的写入路径用），否则只清脏标记。
fn apply_split_artwork(
    root_connection: &mut Connection,
    root: &Path,
    artwork_id: &str,
    refresh_summary: bool,
) -> Result<usize, AppError> {
    #[cfg(test)]
    ARTWORK_OPEN_PROBE.with(|opens| opens.set(opens.get() + 1));
    let handle = storage::ArtworkHandle::new(root, artwork_id)?;
    let mut artwork_connection = handle.open()?;
    let mut applied = 0;
    loop {
        let rows = load_batch(&artwork_connection)?;
        if rows.is_empty() {
            break;
        }
        apply_batch(root_connection, &artwork_connection, &rows)?;
        // 无头测试的强杀标记点：根库投影已提交、作品库待处理行尚未删除。仅存在于
        // headless 构建，且只有测试显式打开 `--projection-checkpoints` 时才发 marker；
        // 强杀或取消后待处理行与脏标记都还在，下一次重放按幂等 upsert 重新应用同一批行。
        #[cfg(feature = "headless")]
        if crate::headless::projection_checkpoint(
            crate::stage_markers::STAGE_PROJECTION_AFTER_APPLY,
        ) {
            return Err(AppError::cancelled(
                keys::errors::projection::APPLY_SPLIT_ARTWORK,
            ));
        }
        delete_applied(&mut artwork_connection, &rows)?;
        applied += rows.len();
        if rows.len() < replay_batch() {
            break;
        }
    }
    let summary = if refresh_summary {
        Some(crate::history::compute_schedule_summary(
            &artwork_connection,
        )?)
    } else {
        None
    };
    // 清理标记按队列实际状态复核：写前置脏保住了崩溃窗口，这里让收敛后的普通
    // 提交不必长期留在集合里（每次清理都白开一次库）。
    let cleanup_pending = crate::cleanup::pending_count_with_connection(&artwork_connection)? != 0;
    // 强杀标记点：待处理行已删、脏标记未清。重开后重放会打开作品库确认队列为空，
    // 然后清掉标记，不会重复应用；取消时同样保持脏，下一次打开继续收敛。
    #[cfg(feature = "headless")]
    if crate::headless::projection_checkpoint(crate::stage_markers::STAGE_PROJECTION_BEFORE_CLEAR) {
        return Err(AppError::cancelled(
            keys::errors::projection::APPLY_SPLIT_ARTWORK,
        ));
    }
    clear_dirty(
        root_connection,
        artwork_id,
        summary.as_ref(),
        cleanup_pending,
    )?;
    Ok(applied)
}

/// 作品库提交后的立即重放入口。失败只记日志：待处理行仍在、标记也保持脏，下次
/// 打开、启动或后台重放会收敛；不要让投影滞后把已经成功的业务写入变成错误。
pub(crate) fn apply_after_write(handle: &storage::ArtworkHandle) {
    apply_after_write_impl(handle, false);
}

/// 历史内容变化后的立即重放入口：除投影外顺带回写调度摘要（最近写入 / 待校验）。
pub(crate) fn apply_after_write_history(handle: &storage::ArtworkHandle) {
    apply_after_write_impl(handle, true);
}

fn apply_after_write_impl(handle: &storage::ArtworkHandle, refresh_summary: bool) {
    if !handle.is_split() {
        return;
    }
    let root = handle.repository_root();
    let mut root_connection = match storage::open_repository(root) {
        Ok(connection) => connection,
        Err(error) => {
            log::warn!(
                "作品 {} 的投影重放失败，待下次打开或启动继续：{error}",
                handle.artwork_id()
            );
            return;
        }
    };
    if let Err(error) = apply_split_artwork(
        &mut root_connection,
        root,
        handle.artwork_id(),
        refresh_summary,
    ) {
        log::warn!(
            "作品 {} 的投影重放失败，待下次打开或启动继续：{error}",
            handle.artwork_id()
        );
        // 历史写入的重放失败时摘要也来不及重算：旧的「确定没有待校验」会让空闲校验
        // 跳过这个作品。尽力标成「未知」，读侧按可能有候选保守处理；标不进去只记
        // 日志——根库此时仍可能繁忙，不能反过来让已经提交的业务写入失败。
        if refresh_summary {
            crate::history::mark_schedule_summary_unknown_logged(
                &root_connection,
                handle.artwork_id(),
            );
        }
    }
}

/// 启动时重放「可能有待投影变更」的作品，干净作品不再打开作品库。
///
/// 脏集合从根库读：有标记行就只处理集合里的作品；缺行（旧仓库）或读失败时按全部
/// 作品处理，并把集合落回根库，成功应用的作品逐个移出。单个作品失败只记日志并
/// 保留它的标记，下一次打开或启动继续收敛；根库本身不可读时才返回错误。
pub(crate) fn replay_all(root: &Path) -> Result<(), AppError> {
    let mut root_connection = storage::open_repository(root)?;
    if !split_repository(&root_connection)? {
        return Ok(());
    }
    let all = crate::library::artwork_ids_in(&root_connection)?;
    // 缺行（旧仓库）与读失败都按全部作品重放，并把集合落成显式列表。
    let (mut ids, materialized) = match dirty_set(&root_connection) {
        Ok(set) => set,
        Err(error) => {
            log::warn!("读取待投影标记失败，按全部作品重放：{error}");
            (all.clone(), true)
        }
    };
    let pruned = prune_deleted(&mut ids, &known_artworks(&all));
    if materialized || pruned {
        if let Err(error) = write_dirty_ids(&root_connection, &ids) {
            log::warn!("写入待投影标记失败，本次仍按集合重放：{error}");
        }
    }
    for artwork_id in &ids {
        if let Err(error) = apply_split_artwork(&mut root_connection, root, artwork_id, true) {
            log::warn!("作品 {artwork_id} 的投影重放失败，待下次打开或启动继续：{error}");
            crate::history::mark_schedule_summary_unknown_logged(&root_connection, artwork_id);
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
    progress: impl Fn(UiKey, u64, u64),
) -> Result<CertificationIndexRebuildReport, AppError> {
    if !storage::is_split_repository(root)? {
        return Err(AppError::internal(
            keys::errors::projection::REBUILD_CERTIFICATION_INDEX,
        ));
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
            return Err(AppError::cancelled(
                keys::errors::projection::rebuild_certification_index::REBUILD_CERTIFICATION_INDEX_CANCELLED,
            ));
        }
        progress(
            keys::progress::projection::REBUILDING_CERTIFICATION_INDEX,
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
    progress(
        keys::progress::projection::CERTIFICATION_INDEX_REBUILT,
        total,
        total,
    );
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
) -> Result<usize, AppError> {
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

fn load_batch(connection: &Connection) -> Result<Vec<PendingProjection>, AppError> {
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
) -> Result<(), AppError> {
    let transaction = root.transaction().map_err(storage::database_error)?;
    for row in rows {
        match row.change_kind.as_str() {
            "branch" => apply_branch(&transaction, artwork_connection, row)?,
            "certification" => apply_certification(&transaction, artwork_connection, row)?,
            other => {
                return Err(AppError::internal(keys::errors::projection::APPLY_BATCH)
                    .with_param("changeType", other))
            }
        }
    }
    transaction.commit().map_err(storage::database_error)
}

fn apply_branch(
    root: &rusqlite::Transaction<'_>,
    artwork: &Connection,
    row: &PendingProjection,
) -> Result<(), AppError> {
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
) -> Result<(), AppError> {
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
pub(crate) fn rebuild_branch_index(root: &Path, artwork_id: &str) -> Result<usize, AppError> {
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
) -> Result<usize, AppError> {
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
) -> Result<usize, AppError> {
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
) -> Result<(), AppError> {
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
) -> Result<(), AppError> {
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

fn delete_applied(connection: &mut Connection, rows: &[PendingProjection]) -> Result<(), AppError> {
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
) -> Result<Option<BranchProjection>, AppError> {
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
) -> Result<Option<CertificationProjection>, AppError> {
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
    fn commit_drains_every_pending_change_in_one_replay() {
        use crate::history::{HistoryCommit, SourceBaseline};

        let fixture = SplitFixture::new();
        let artwork = fixture.artwork_connection(&fixture.artwork_id);
        // 预置一个非零的快速命中计数：清零落在提交事务里，随同一条待投影行应用。
        artwork
            .execute(
                "UPDATE branches SET quick_hit_count = 4 WHERE id = ?1",
                [&fixture.branch_id],
            )
            .unwrap();
        let handle = storage::ArtworkHandle::new(&fixture.root, &fixture.artwork_id).unwrap();
        let digest = "c".repeat(64);
        crate::history::commit(
            &handle,
            HistoryCommit {
                id: "00000000-0000-4000-8000-000000000001",
                branch_id: &fixture.branch_id,
                parent_id: None,
                title: "First",
                note: "",
                commit_kind: "manual",
                created_ms: 1,
                logical_size: 7,
                chunk_file_size: 7,
                sha256: &digest,
                chunk_count: 1,
                snapshot_path: "artworks/first.lbc",
                delta_path: None,
                delta_size: None,
                source_baseline: Some(SourceBaseline {
                    size: 7,
                    fingerprint: Some(9),
                }),
                thumbnail: None,
                thumbnail_version: None,
            },
        )
        .unwrap();

        // 提交事务自己重放了一次：作品库 outbox 已空，根库同时拿到分支状态、
        // 工作文件基线与清零后的计数。
        assert_eq!(pending_count(&artwork), 0);
        let root = fixture.root_connection();
        let indexed: (Option<i64>, i64) = root
            .query_row(
                "SELECT last_source_size, quick_hit_count FROM branch_index WHERE branch_id = ?1",
                [&fixture.branch_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(indexed, (Some(7), 0));
        // 提交前置脏、应用成功后清标记：重放一轮后仓库回到干净状态。
        assert_eq!(dirty_ids(&fixture.root), Some(Vec::new()));
        // 再重放一次没有可应用的行：证明提交那一轮已经把全部待处理行应用完。
        assert_eq!(
            apply_artwork(&fixture.root, &fixture.artwork_id).unwrap(),
            0
        );
        assert_eq!(dirty_ids(&fixture.root), Some(Vec::new()));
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

    fn dirty_ids(root: &Path) -> Option<Vec<String>> {
        read_dirty_ids(&storage::open_repository(root).unwrap()).unwrap()
    }

    fn branch_index_count(root: &Path) -> i64 {
        storage::open_repository(root)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM branch_index", [], |row| row.get(0))
            .unwrap()
    }

    /// 强杀窗口「根库已应用、待处理行尚未删除」：重放会把同一批行再应用一次，
    /// 幂等 upsert 不产生重复行，随后删行、清标记，仓库收敛。
    #[test]
    fn crash_after_projection_applied_replays_the_same_rows_idempotently() {
        let fixture = SplitFixture::new();
        let handle = storage::ArtworkHandle::new(&fixture.root, &fixture.artwork_id).unwrap();
        mark_dirty(&handle).unwrap();
        let mut root = fixture.root_connection();
        let artwork = fixture.artwork_connection(&fixture.artwork_id);
        let rows = load_batch(&artwork).unwrap();
        assert_eq!(rows.len(), 1);
        // 半应用：根库已写入投影，作品库待处理行与脏标记都还在（模拟「应用后、
        // 删除前」强杀）。
        apply_batch(&mut root, &artwork, &rows).unwrap();
        drop(root);
        assert_eq!(pending_count(&artwork), 1);
        assert_eq!(
            dirty_ids(&fixture.root),
            Some(vec![fixture.artwork_id.clone()])
        );
        assert_eq!(branch_index_count(&fixture.root), 1);

        replay_all(&fixture.root).unwrap();
        assert_eq!(pending_count(&artwork), 0, "重放应删掉已应用的待处理行");
        assert_eq!(dirty_ids(&fixture.root), Some(Vec::new()));
        assert_eq!(
            branch_index_count(&fixture.root),
            1,
            "重复应用不得产生第二行"
        );
    }

    /// 强杀窗口「待处理行已删除、脏标记未清除」：重放只打开作品库确认队列为空，
    /// 不重复应用任何行，然后清掉标记。
    #[test]
    fn crash_before_clearing_the_marker_reapplies_nothing() {
        let fixture = SplitFixture::new();
        let handle = storage::ArtworkHandle::new(&fixture.root, &fixture.artwork_id).unwrap();
        mark_dirty(&handle).unwrap();
        let mut root = fixture.root_connection();
        let mut artwork = fixture.artwork_connection(&fixture.artwork_id);
        let rows = load_batch(&artwork).unwrap();
        apply_batch(&mut root, &artwork, &rows).unwrap();
        delete_applied(&mut artwork, &rows).unwrap();
        drop(root);
        assert_eq!(pending_count(&artwork), 0);
        assert_eq!(
            dirty_ids(&fixture.root),
            Some(vec![fixture.artwork_id.clone()])
        );

        assert_eq!(
            apply_artwork(&fixture.root, &fixture.artwork_id).unwrap(),
            0,
            "待处理行已空，不应再应用任何行"
        );
        assert_eq!(dirty_ids(&fixture.root), Some(Vec::new()));
        assert_eq!(branch_index_count(&fixture.root), 1);
    }

    /// 漏标（标记干净、outbox 非空）在普通打开时不会自愈：启动重放不打开作品库，
    /// 得靠全量校验把标记校准回来，随后重放才收敛。
    #[test]
    fn pending_outbox_with_clean_marker_is_repaired_only_by_full_scan() {
        let fixture = SplitFixture::new();
        write_dirty_ids(&fixture.root_connection(), &[]).unwrap();
        let artwork = fixture.artwork_connection(&fixture.artwork_id);
        assert_eq!(pending_count(&artwork), 1);

        reset_artwork_open_probe();
        replay_all(&fixture.root).unwrap();
        assert_eq!(artwork_open_probe(), 0, "普通打开不扫作品库");
        assert_eq!(pending_count(&artwork), 1, "漏标的待处理行仍在");
        assert_eq!(branch_index_count(&fixture.root), 0, "根库投影不会凭空补齐");

        reconcile_dirty_after_scan(&fixture.root, &[(fixture.artwork_id.clone(), true)]).unwrap();
        replay_all(&fixture.root).unwrap();
        assert_eq!(pending_count(&artwork), 0);
        assert_eq!(branch_index_count(&fixture.root), 1);
        assert_eq!(dirty_ids(&fixture.root), Some(Vec::new()));
    }

    /// 干净作品不进重放：启动不再为没有待投影行的作品逐个开库。
    #[test]
    fn replay_all_only_opens_dirty_artworks() {
        let fixture = SplitFixture::new();
        let second = fixture.add_artwork("Second", 1, false);
        fixture.insert_branch(&second, "Main");
        apply_artwork(&fixture.root, &fixture.artwork_id).unwrap();
        apply_artwork(&fixture.root, &second).unwrap();
        assert_eq!(dirty_ids(&fixture.root), Some(Vec::new()));

        reset_artwork_open_probe();
        replay_all(&fixture.root).unwrap();
        assert_eq!(artwork_open_probe(), 0, "干净作品不应被打开");
    }

    /// 标记脏、outbox 已空：重放打开作品确认没有待处理行，然后清掉标记，仓库收敛。
    #[test]
    fn dirty_marker_with_empty_outbox_self_heals() {
        let clean = SplitFixture::new();
        apply_artwork(&clean.root, &clean.artwork_id).unwrap();
        write_dirty_ids(
            &clean.root_connection(),
            std::slice::from_ref(&clean.artwork_id),
        )
        .unwrap();
        reset_artwork_open_probe();
        replay_all(&clean.root).unwrap();
        assert_eq!(artwork_open_probe(), 1);
        assert_eq!(dirty_ids(&clean.root), Some(Vec::new()));
    }

    fn cleanup_dirty_ids(root: &Path) -> Vec<String> {
        storage::open_repository(root)
            .unwrap()
            .query_row(
                "SELECT value FROM repository_meta WHERE key = 'cleanup_dirty'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .unwrap()
            .map(|value| {
                value
                    .lines()
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 普通写（没有产生清理条目）不应让作品长期留在清理标记里：投影应用时按队列
    /// 实际状态复核，空队列立即移出；队列有条目则保持。
    #[test]
    fn apply_after_write_recalibrates_the_cleanup_marker() {
        let fixture = SplitFixture::new();
        let handle = storage::ArtworkHandle::new(&fixture.root, &fixture.artwork_id).unwrap();
        mark_dirty(&handle).unwrap();
        assert!(
            cleanup_dirty_ids(&fixture.root).contains(&fixture.artwork_id),
            "写前置脏必须登记清理标记"
        );

        apply_after_write(&handle);
        assert!(
            !cleanup_dirty_ids(&fixture.root).contains(&fixture.artwork_id),
            "队列为空时应用投影应把标记收窄掉"
        );

        {
            let mut connection = handle.open_data().unwrap();
            let transaction = connection.transaction().unwrap();
            crate::cleanup::enqueue_repository_file(
                &transaction,
                &format!("artworks/{}/snapshots/queued.lbc", fixture.artwork_id),
                "test",
            )
            .unwrap();
            transaction.commit().unwrap();
        }
        mark_dirty(&handle).unwrap();
        apply_after_write(&handle);
        assert!(
            cleanup_dirty_ids(&fixture.root).contains(&fixture.artwork_id),
            "队列有条目时标记必须保留"
        );
    }

    /// 旧仓库没有标记行：全部作品按脏处理；第一次写前置脏会把集合落成显式列表。
    #[test]
    fn mark_dirty_materializes_old_repository() {
        let fixture = SplitFixture::new();
        let second = fixture.add_artwork("Second", 1, false);
        fixture.insert_branch(&second, "Main");
        assert_eq!(dirty_ids(&fixture.root), None);

        let handle = storage::ArtworkHandle::new(&fixture.root, &fixture.artwork_id).unwrap();
        mark_dirty(&handle).unwrap();

        let mut expected = vec![fixture.artwork_id.clone(), second];
        expected.sort();
        assert_eq!(dirty_ids(&fixture.root), Some(expected));
    }

    /// 应用失败时标记保持脏，下一次重放继续尝试。
    #[test]
    fn failed_apply_keeps_artwork_dirty() {
        let fixture = SplitFixture::new();
        let handle = storage::ArtworkHandle::new(&fixture.root, &fixture.artwork_id).unwrap();
        mark_dirty(&handle).unwrap();
        let mut database = fixture.root.join("artworks").join(&fixture.artwork_id);
        database.push(storage::ARTWORK_DATABASE_NAME);
        std::fs::rename(&database, database.with_extension("missing")).unwrap();

        assert!(apply_artwork(&fixture.root, &fixture.artwork_id).is_err());
        assert_eq!(
            dirty_ids(&fixture.root),
            Some(vec![fixture.artwork_id.clone()])
        );
    }

    /// 全量扫描后的校准能把漏标记的作品补回集合，也能把已排空的作品移出。
    #[test]
    fn full_scan_reconcile_repairs_the_marker_both_ways() {
        let fixture = SplitFixture::new();
        // 标记干净但 outbox 非空：全量扫描按实际状态补回脏集合，随后重放应用。
        write_dirty_ids(&fixture.root_connection(), &[]).unwrap();
        reconcile_dirty_after_scan(&fixture.root, &[(fixture.artwork_id.clone(), true)]).unwrap();
        assert_eq!(
            dirty_ids(&fixture.root),
            Some(vec![fixture.artwork_id.clone()])
        );
        reset_artwork_open_probe();
        replay_all(&fixture.root).unwrap();
        assert_eq!(artwork_open_probe(), 1);
        assert_eq!(
            pending_count(&fixture.artwork_connection(&fixture.artwork_id)),
            0
        );
        assert_eq!(dirty_ids(&fixture.root), Some(Vec::new()));

        // 标记脏但 outbox 已空：全量扫描把该作品移出集合，不必再开库。
        write_dirty_ids(
            &fixture.root_connection(),
            std::slice::from_ref(&fixture.artwork_id),
        )
        .unwrap();
        reconcile_dirty_after_scan(&fixture.root, &[(fixture.artwork_id.clone(), false)]).unwrap();
        assert_eq!(dirty_ids(&fixture.root), Some(Vec::new()));
        reset_artwork_open_probe();
        replay_all(&fixture.root).unwrap();
        assert_eq!(artwork_open_probe(), 0);
    }
}
