use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    path::{Path, PathBuf},
};

use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use serde::Serialize;

use crate::error::{keys, AppError};
use crate::i18n::{decode_stored, encode_stored, UiKey, UiText};
use crate::{
    cancel::CancelToken,
    contracts::{reference_inventories, ScanCandidateFile},
    platform::path::display_path,
    repository_lock, storage,
};

const REPOSITORY_FILE: &str = "repository_file";
const REPOSITORY_DIRECTORY: &str = "repository_directory";
const EXTERNAL_FILE: &str = "external_file";
/// 库外目录（外置作品整个作品目录的清理）。
///
/// 取值已在 v7 根队列的 CHECK 里预留：`repository_directory` 会被按仓库根解析到
/// 错误位置，`external_file` 又是「用户导出物」的语义，两者都表达不了库外目录。
/// 语义是「按受管范围清理这个作品目录，空则移除目录」——不是「删掉整个目录」。
/// 执行只删受管条目，作品根下用户自己的文件原样保留。它是库外取值，因此**不参与
/// 自动重放**，只有用户勾选后凭显式 id 才执行。
pub(crate) const EXTERNAL_DIRECTORY: &str = "external_directory";

/// 每批清理的条目数。256–1000 是计划允许的区间；512 在「每批一次事务」与
/// 「单个文件删除失败的可重试粒度」之间取中，也远低于 SQLite 的绑定参数上限
/// （anti-join 每批最多用 `CLEANUP_BATCH_SIZE` 个占位符）。
const CLEANUP_BATCH_SIZE: usize = 512;

// 测试专用的作品库打开计数：断言「标记集合之外的作品没有被打开」。线程局部而
// 不是全局，测试并行跑时互不干扰；只统计清理路径，不进生产二进制。
#[cfg(test)]
thread_local! {
    static CLEANUP_OPEN_PROBE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 记一次作品库打开。生产构建里是空函数，调用点不必各自写 `cfg`。
#[cfg(test)]
fn note_artwork_open() {
    CLEANUP_OPEN_PROBE.with(|opens| opens.set(opens.get() + 1));
}

#[cfg(not(test))]
fn note_artwork_open() {}

#[cfg(test)]
fn reset_cleanup_open_probe() {
    CLEANUP_OPEN_PROBE.with(|opens| opens.set(0));
}

#[cfg(test)]
fn cleanup_open_probe() -> usize {
    CLEANUP_OPEN_PROBE.with(std::cell::Cell::get)
}

/// 垃圾文件扫描的宽限期：修改时间晚于 `now - 30 分钟` 的文件视为可能仍属于
/// 进行中的提交、精简或检查点发布，扫描跳过它们。取值明显大于空闲链路校验的
/// 10 分钟延迟，给长操作留出余量。
pub(crate) const SCAN_GRACE_MS: i64 = 30 * 60 * 1000;

/// 仓库根 `temp/` 中认证预览缓存会话目录的命名前缀，由
/// `authenticity::rendition::preview_cache_directory` 写入。
const PREVIEW_SESSION_PREFIX: &str = "authenticity-preview-";
/// `tempfile::NamedTempFile` 的默认文件名前缀（与 `history::contracts` 的
/// 暂存文件命名口径一致）；仓库根 `temp/` 下的崩溃残留只认它。
const SCRATCH_FILE_PREFIX: &str = ".tmp";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CleanupFailure {
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) error: UiText,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CleanupReport {
    pub(crate) cleaned_count: usize,
    pub(crate) pending_count: usize,
    /// 本轮整块跳过、未检查其队列的作品数：作品文件夹锁不可用（另一个仓库正开着）
    /// 或作品库不可用（离线、损坏）。跳过发生在读队列之前，所以这里只说明“没检查
    /// 到”，不保证那些作品有东西要删；条目仍留在队列里，不是失败。单独计数是为了
    /// 让「全部重试」之后能说清跳过了几个作品，而不是只写日志。
    pub(crate) skipped_artworks: u64,
    pub(crate) failures: Vec<CleanupFailure>,
}

/// 一条垃圾文件扫描候选。扫描只报告、不删除；用户在设置页确认后经
/// `cleanup_unreferenced` 批量入队并单遍重放。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScanCandidate {
    /// 仓库相对路径（`/` 分隔），与 `pending_file_cleanup.path` 同一口径。
    pub(crate) path: String,
    pub(crate) byte_size: u64,
    pub(crate) reason: UiText,
}

/// 待清理队列中的一条条目，供设置页展示与重试。`last_attempt_ms` / `last_error`
/// 只在一次删除尝试失败后写入，因此尚未尝试过的条目两者为空。
///
/// `expected_sha256` 与 `artwork_title` 服务于外部文件条目的**逐条确认**：删除前
/// 用户需要看到完整路径、所属作品与期望摘要，才能判断这条记录是不是自己预期的
/// 那次清理。所属作品按导出路径回查认证记录，查不到时为空（例如发布在建记录之前
/// 就失败）。
///
/// `external_directory` 条目把同一列用作**作品身份摘要**（作品 ID 的 SHA-256），
/// 执行前重开目标作品库核对；它不是被删文件的摘要，界面也不展示。两种语义按
/// `path_kind` 分开，不要按「文件摘要」的含义改写或清理这一列。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingCleanupEntry {
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) path_kind: String,
    /// 入队原因（如 `history_branch_deletion`、`pin_board_finalize`）。
    pub(crate) reason: String,
    pub(crate) created_ms: i64,
    pub(crate) last_attempt_ms: Option<i64>,
    pub(crate) last_error: Option<UiText>,
    pub(crate) expected_sha256: Option<String>,
    pub(crate) artwork_title: Option<String>,
}

struct PendingCleanup {
    id: String,
    path_kind: String,
    path: String,
    expected_sha256: Option<String>,
}

pub(crate) fn enqueue_repository_file(
    transaction: &Transaction<'_>,
    path: &str,
    reason: &str,
) -> Result<String, AppError> {
    enqueue(transaction, REPOSITORY_FILE, path, None, reason)
}

pub(crate) fn enqueue_repository_file_with_hash(
    transaction: &Transaction<'_>,
    path: &str,
    expected_sha256: &str,
    reason: &str,
) -> Result<String, AppError> {
    storage::validate_sha256(expected_sha256)?;
    enqueue(
        transaction,
        REPOSITORY_FILE,
        path,
        Some(expected_sha256),
        reason,
    )
}

pub(crate) fn enqueue_repository_directory(
    transaction: &Transaction<'_>,
    path: &str,
    reason: &str,
) -> Result<String, AppError> {
    enqueue(transaction, REPOSITORY_DIRECTORY, path, None, reason)
}

/// 作品库队列的目录条目：只接受该作品受管目录下的路径。
///
/// 作品库队列里出现目录的唯一合法来源是画板目录（`artworks/<id>/boards/<board-id>`）。
/// 这个入口在登记时就核对路径属于这件作品、且首段是**受管目录**（不是
/// `artwork.sqlite3` 这类受管文件——执行端按目录删除，文件条目会永远失败留队）；
/// 挡住「把根库目录或别的作品写进作品队列」。执行端
/// [`remove_managed_artwork_directory`] 会再校验一次边界。库外取值
/// （`external_*`）不属于作品队列，仍走根队列的专用入口。
pub(crate) fn enqueue_artwork_directory(
    transaction: &Transaction<'_>,
    artwork_id: &str,
    path: &str,
    reason: &str,
) -> Result<String, AppError> {
    let prefix = format!("artworks/{artwork_id}/");
    let logical = path.trim();
    let rest = logical
        .strip_prefix(&prefix)
        .ok_or_else(|| AppError::invalid_input(keys::errors::cleanup::ENQUEUE_ARTWORK_DIRECTORY))?;
    let first = rest.split('/').next().unwrap_or_default();
    if !storage::is_managed_artwork_directory(first) {
        return Err(AppError::invalid_input(
            keys::errors::cleanup::enqueue_artwork_directory::CLEANUP_FOLDER_OUTSIDE_MANAGED,
        ));
    }
    enqueue(transaction, REPOSITORY_DIRECTORY, logical, None, reason)
}

pub(crate) fn enqueue_external_file(
    transaction: &Transaction<'_>,
    path: &str,
    expected_sha256: &str,
    reason: &str,
) -> Result<String, AppError> {
    storage::validate_sha256(expected_sha256)?;
    enqueue(
        transaction,
        EXTERNAL_FILE,
        path,
        Some(expected_sha256),
        reason,
    )
}

/// 登记一次「清理这个外置作品的受管数据」的授权。
///
/// 入参是作品根的绝对路径与该作品 ID。条目只表达意图，不代表整个目录会被删掉：
/// 执行时只删受管条目，目录本身按“空了才移除”处理。它属于库外取值，因此**不参与
/// 自动重放**，必须由用户勾选后凭显式 id 执行。
///
/// 作品 ID 折成身份摘要写进条目已有的 `expected_sha256`：同一个路径在另一个仓库里
/// 被认领成另一件作品后，陈旧条目不能凭路径就删掉那件作品的数据。执行端重开
/// `artwork.sqlite3` 重算摘要比对，不一致就拒绝。
pub(crate) fn enqueue_external_directory(
    transaction: &Transaction<'_>,
    path: &str,
    artwork_id: &str,
    reason: &str,
) -> Result<String, AppError> {
    let trimmed = path.trim();
    if !Path::new(trimmed).is_absolute() {
        return Err(AppError::invalid_input(
            keys::errors::cleanup::ENQUEUE_EXTERNAL_DIRECTORY,
        ));
    }
    let identity = external_directory_identity(artwork_id);
    enqueue(
        transaction,
        EXTERNAL_DIRECTORY,
        trimmed,
        Some(&identity),
        reason,
    )
}

/// `external_directory` 条目里的作品身份摘要：由作品 ID 折算，执行端用同一函数复核。
///
/// 摘要只在这里定义，入队与执行两侧不会因为口径不同而互相判成「另一件作品」。
fn external_directory_identity(artwork_id: &str) -> String {
    crate::digest::sha256_bytes(artwork_id.as_bytes())
}

/// 在事务内为一批「已释放引用的仓库文件」登记提交后删除意图。
///
/// 与直接 `enqueue_repository_file` 的差别是它先做引用复查：事务可见本事务尚未
/// 提交的写入，因此调用方可以在删除图记录之后、提交之前调用它，仍被其它节点或
/// 分支引用的路径会被跳过，只入队已经无引用的文件。返回已入队的 cleanup id，
/// 调用方在提交成功后执行 `replay`。
pub(crate) fn enqueue_released_repository_files(
    transaction: &Transaction<'_>,
    paths: &[String],
    reason: &str,
) -> Result<Vec<String>, AppError> {
    // 一次收集全部引用，再逐个路径判定：避免「每释放一个文件查五张表」。
    let referenced = reference_inventories()
        .collect_paths(transaction)
        .map_err(|error| {
            AppError::io(keys::errors::cleanup::ENQUEUE_RELEASED_REPOSITORY_FILES)
                .with_text_param("error", error.text())
        })?;
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for path in paths {
        let normalized = path.trim();
        // 空路径不是文件：检查点父节点名下的边以空路径登记（增量按需重建），
        // 删除或精简这类节点时不要把它当成待清理条目。
        if normalized.is_empty() {
            continue;
        }
        if !seen.insert(normalized) {
            continue;
        }
        if !referenced.contains_key(normalized) {
            ids.push(enqueue_repository_file(transaction, normalized, reason)?);
        }
    }
    Ok(ids)
}

fn enqueue(
    transaction: &Transaction<'_>,
    path_kind: &str,
    path: &str,
    expected_sha256: Option<&str>,
    reason: &str,
) -> Result<String, AppError> {
    if path.trim().is_empty() {
        return Err(AppError::invalid_input(keys::errors::cleanup::ENQUEUE));
    }
    let id = storage::new_id();
    transaction
        .execute(
            "INSERT INTO pending_file_cleanup
             (id, path_kind, path, expected_sha256, reason, created_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(path_kind, path) DO UPDATE SET
               expected_sha256 = COALESCE(excluded.expected_sha256, pending_file_cleanup.expected_sha256),
               reason = excluded.reason",
            params![
                id,
                path_kind,
                path.trim(),
                expected_sha256.map(str::to_ascii_uppercase),
                reason,
                storage::now_ms()?
            ],
        )
        .map_err(storage::database_error)?;
    transaction
        .query_row(
            "SELECT id FROM pending_file_cleanup WHERE path_kind = ?1 AND path = ?2",
            params![path_kind, path.trim()],
            |row| row.get(0),
        )
        .map_err(storage::database_error)
}

pub(crate) fn complete(
    transaction: &Transaction<'_>,
    cleanup_ids: &[String],
) -> Result<(), AppError> {
    for id in cleanup_ids {
        let deleted = transaction
            .execute("DELETE FROM pending_file_cleanup WHERE id = ?1", [id])
            .map_err(storage::database_error)?;
        if deleted != 1 {
            return Err(AppError::internal(keys::errors::cleanup::COMPLETE).with_param("id", id));
        }
    }
    Ok(())
}

/// 在根库完成一条清理登记（v7 的库外输出登记只在根队列）。用于跨库发布成功
/// 后移除库外清理意图：此时文件已是用户成品，不能再被队列删除。
pub(crate) fn complete_external(root: &Path, cleanup_id: &str) -> Result<(), AppError> {
    let mut connection = storage::open_repository(root)?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    complete(&transaction, &[cleanup_id.to_owned()])?;
    transaction.commit().map_err(storage::database_error)
}

pub(crate) fn discard(root: &Path, cleanup_ids: &[String]) -> Result<(), AppError> {
    if storage::is_split_repository(root)? {
        let requested = cleanup_ids.iter().cloned().collect::<HashSet<_>>();
        let mut removed = HashSet::new();
        let mut connection = storage::open_repository(root)?;
        let transaction = connection.transaction().map_err(storage::database_error)?;
        for id in &requested {
            let deleted = transaction
                .execute("DELETE FROM pending_file_cleanup WHERE id = ?1", [id])
                .map_err(storage::database_error)?;
            if deleted > 0 {
                removed.insert(id.clone());
            }
        }
        transaction.commit().map_err(storage::database_error)?;
        let (artwork_ids, _changed) = cleanup_visit_ids(&connection)?;
        for artwork_id in artwork_ids {
            let Ok(handle) = storage::ArtworkHandle::new(root, &artwork_id) else {
                continue;
            };
            let Ok(mut connection) = handle.open_data() else {
                continue;
            };
            let transaction = connection.transaction().map_err(storage::database_error)?;
            let remaining = requested
                .iter()
                .filter(|id| !removed.contains(*id))
                .cloned()
                .collect::<Vec<_>>();
            for id in remaining {
                let deleted = transaction
                    .execute("DELETE FROM pending_file_cleanup WHERE id = ?1", [&id])
                    .map_err(storage::database_error)?;
                if deleted > 0 {
                    removed.insert(id);
                }
            }
            transaction.commit().map_err(storage::database_error)?;
        }
        return Ok(());
    }
    let mut connection = storage::open_repository(root)?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    complete(&transaction, cleanup_ids)?;
    transaction.commit().map_err(storage::database_error)
}

/// 根库 `repository_meta` 里「作品清理队列可能有条目」的标记键，值是作品 ID 列表。
///
/// 作品队列在作品库里，根库没有「哪个作品还有待清理条目」的索引；这个标记只回答
/// 「可能有」，命中后仍要打开作品库读队列确认。缺这一行表示旧仓库或第一次写入之前：
/// 全部作品按「可能有」处理，排空一个移出一个。
///
/// 置脏发生在作品写事务**之前**（`projection::mark_dirty` 与画板、扫描入队各自调用
/// 本模块的 `mark_cleanup_dirty`）：漏标的后果是该作品的队列条目再没人执行，文件
/// 静默留在盘上；因此在会入队作品队列的写路径上，置脏失败即中止本次写。
///
/// 投影重放在清待投影标记的同一根库事务里按作品队列的实际状态复核这一行
/// （`set_cleanup_dirty_in_transaction`）：普通提交没有产生清理条目就当场移出，
/// 不会让每个写过一次的作品都在下一次清理时被多余地打开。
const CLEANUP_DIRTY_KEY: &str = "cleanup_dirty";

/// 读取标记；`None` 表示根库没有这一行（旧仓库），调用方按全部作品处理。
fn read_cleanup_dirty(connection: &Connection) -> Result<Option<Vec<String>>, AppError> {
    storage::read_repository_id_set(connection, CLEANUP_DIRTY_KEY)
}

fn write_cleanup_dirty(connection: &Connection, ids: &[String]) -> Result<(), AppError> {
    storage::write_repository_id_set(connection, CLEANUP_DIRTY_KEY, ids)
}

/// 读「本次要看哪些作品」的集合，并说明是否需要把它落成显式列表。
///
/// 缺行（旧仓库）按全部作品返回并置位 `changed`；已有行时修剪已删除作品。调用方
/// 决定是否写回——读命令（列表）与写路径都按「写回失败只记日志」处理，标记的
/// 退化路径就是「全部作品」。
fn cleanup_visit_ids(connection: &Connection) -> Result<(Vec<String>, bool), AppError> {
    let all = crate::library::artwork_ids_in(connection)?;
    let known = crate::library::known_artworks(&all);
    match read_cleanup_dirty(connection)? {
        Some(mut ids) => {
            let pruned = crate::library::prune_deleted(&mut ids, &known);
            Ok((ids, pruned))
        }
        None => Ok((all, true)),
    }
}

/// 写前置脏：在调用方已有的根库事务里把作品加进标记集合。
///
/// 投影置脏（`projection::mark_dirty_in_transaction`）与新建作品、导入、认领共用
/// 同一个根库事务，因此这里不另开事务。
pub(crate) fn mark_cleanup_dirty_in_transaction(
    transaction: &Transaction<'_>,
    artwork_id: &str,
) -> Result<(), AppError> {
    set_cleanup_dirty_in_transaction(transaction, artwork_id, true)
}

/// 按作品队列的实际状态修正标记：入队前置脏，投影重放时再按队列复核。
///
/// 投影重放在清投影标记的同一根库事务里调用它（`projection::clear_dirty`），
/// 所以「只做了普通提交、没有产生清理条目」的作品不会再长期留在集合里被反复
/// 开库确认；队列确实非空（含库外条目）的作品则保持标记。
pub(crate) fn set_cleanup_dirty_in_transaction(
    transaction: &Transaction<'_>,
    artwork_id: &str,
    dirty: bool,
) -> Result<(), AppError> {
    let (mut ids, materialized) = cleanup_visit_ids(transaction)?;
    let was_listed = ids.iter().any(|id| id == artwork_id);
    if dirty && !was_listed {
        ids.push(artwork_id.to_owned());
        ids.sort();
    } else if !dirty {
        ids.retain(|id| id != artwork_id);
    }
    // 只在集合真的变了才写：缺行时的显式化（`materialized`）也要落盘，否则每次
    // 读都是「全部作品」这一退化路径。
    if materialized || was_listed != dirty {
        write_cleanup_dirty(transaction, &ids)?;
    }
    Ok(())
}

/// 作品写事务之前置脏：根库小事务，失败即上抛、中止本次写。
///
/// 用于不走投影的写入路径（画板结算与删除、垃圾扫描确认）；v6 单库没有作品队列，
/// 直接跳过。
pub(crate) fn mark_cleanup_dirty(handle: &storage::ArtworkHandle) -> Result<(), AppError> {
    if !handle.is_split() {
        return Ok(());
    }
    let mut connection = storage::open_repository(handle.repository_root())?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage::database_error)?;
    mark_cleanup_dirty_in_transaction(&transaction, handle.artwork_id())?;
    transaction.commit().map_err(storage::database_error)
}

/// 一个作品的队列排空后把它移出标记；调用方已在处理该作品。
fn clear_cleanup_dirty(connection: &mut Connection, artwork_id: &str) -> Result<(), AppError> {
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage::database_error)?;
    set_cleanup_dirty_in_transaction(&transaction, artwork_id, false)?;
    transaction.commit().map_err(storage::database_error)
}

/// 全量扫描后的标记校准：按刚读到的作品队列状态修正**已扫过**的作品。
///
/// 正常打开不扫作品库，发现不了「标记干净但队列非空」的漏标；`verify`、升级自检与
/// 恢复校验本来就会逐库打开作品库，借这次扫描把标记改准。外置作品不在扫描范围，
/// 保留原标记；已删除作品的 ID 修剪掉。
pub(crate) fn reconcile_cleanup_dirty_after_scan(
    root: &Path,
    scanned: &[(String, bool)],
) -> Result<(), AppError> {
    if !storage::is_split_repository(root)? {
        return Ok(());
    }
    let mut connection = storage::open_repository(root)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage::database_error)?;
    let all = crate::library::artwork_ids_in(&transaction)?;
    let known = crate::library::known_artworks(&all);
    let mut ids = read_cleanup_dirty(&transaction)?.unwrap_or_else(|| all.clone());
    crate::library::prune_deleted(&mut ids, &known);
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
    write_cleanup_dirty(&transaction, &ids)?;
    transaction.commit().map_err(storage::database_error)
}

/// 列出待清理队列（按入队顺序）。只读，不执行任何删除，也不写 `last_attempt_ms`
/// 或 `last_error`；设置页据此展示路径、原因与上次失败信息，再决定是否重试。
pub(crate) fn list_pending(root: &Path) -> Result<Vec<PendingCleanupEntry>, AppError> {
    if storage::is_split_repository(root)? {
        return list_pending_split(root);
    }
    let connection = storage::open_repository(root)?;
    let mut statement = connection
        .prepare(
            "SELECT p.id, p.path, p.path_kind, p.reason, p.created_ms, p.last_attempt_ms,
                    p.last_error, p.expected_sha256,
                    (SELECT n.title
                       FROM certification_records r
                       JOIN branches b ON b.id = r.branch_id
                       JOIN library_nodes n ON n.id = b.artwork_id
                      WHERE r.output_path = p.path
                      LIMIT 1)
             FROM pending_file_cleanup p ORDER BY p.created_ms, p.id",
        )
        .map_err(storage::database_error)?;
    let entries = statement
        .query_map([], |row| {
            Ok(PendingCleanupEntry {
                id: row.get(0)?,
                path: row.get(1)?,
                path_kind: row.get(2)?,
                reason: row.get(3)?,
                created_ms: row.get(4)?,
                last_attempt_ms: row.get(5)?,
                last_error: row
                    .get::<_, Option<String>>(6)?
                    .as_deref()
                    .map(decode_stored),
                expected_sha256: row.get(7)?,
                artwork_title: row.get(8)?,
            })
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(entries)
}

/// v7 待清理队列：根队列与各作品库队列聚合，作品内条目按作品标题标注。
fn list_pending_split(root: &Path) -> Result<Vec<PendingCleanupEntry>, AppError> {
    let connection = storage::open_repository(root)?;
    let mut entries = load_pending_scope(&connection)?;
    let titles = load_artwork_titles(&connection)?;
    // 根队列的外部文件条目按导出路径回查认证投影，补上所属作品标题。
    let mut statement = connection
        .prepare(&format!(
            "SELECT record.output_path, {}
               FROM certification_index record
               {}",
            crate::projection::ARTWORK_NODE_TITLE,
            crate::projection::artwork_node_join("record.artwork_id")
        ))
        .map_err(storage::database_error)?;
    let owners_by_output = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?
        .into_iter()
        // 作品行已随永久删除消失时标题是空串：与查不到等价，不能让界面把空标题
        // 当成已知的显示名。
        .filter(|(_, title)| !title.is_empty())
        .collect::<HashMap<_, _>>();
    // 作品行随永久删除一起消失，排队条目在列表时无法再回查作品标题；界面对
    // `external_directory` 条目改用文件夹名作显示名，不在这里做注定查不到的查询。
    for entry in &mut entries {
        entry.artwork_title = owners_by_output.get(&entry.path).cloned();
    }
    // 作品队列只在标记集合里的作品上打开；缺行（旧仓库）按全部作品。列表是只读
    // 命令（备份期间也能返回），因此**不**写回修剪结果：已删除作品的 ID 打开时
    // 自然失败跳过，标记的真实化留给下一次重放。
    let (artwork_ids, _changed) = cleanup_visit_ids(&connection)?;
    drop(statement);
    drop(connection);

    for artwork_id in artwork_ids {
        let handle = match storage::ArtworkHandle::new(root, &artwork_id) {
            Ok(handle) => handle,
            Err(_) => continue,
        };
        note_artwork_open();
        let connection = match handle.open_data() {
            Ok(connection) => connection,
            Err(error) => {
                log::warn!("作品 {artwork_id} 的作品库不可用，跳过其清理队列：{error}");
                continue;
            }
        };
        let mut artwork_entries = load_pending_scope(&connection)?;
        let title = titles.get(&artwork_id).cloned();
        for entry in &mut artwork_entries {
            entry.artwork_title = title.clone();
        }
        entries.extend(artwork_entries);
    }
    entries.sort_by(|left, right| {
        left.created_ms
            .cmp(&right.created_ms)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(entries)
}

fn load_pending_scope(connection: &Connection) -> Result<Vec<PendingCleanupEntry>, AppError> {
    let mut statement = connection
        .prepare(
            "SELECT id, path, path_kind, reason, created_ms, last_attempt_ms,
                    last_error, expected_sha256
               FROM pending_file_cleanup ORDER BY created_ms, id",
        )
        .map_err(storage::database_error)?;
    let entries = statement
        .query_map([], |row| {
            Ok(PendingCleanupEntry {
                id: row.get(0)?,
                path: row.get(1)?,
                path_kind: row.get(2)?,
                reason: row.get(3)?,
                created_ms: row.get(4)?,
                last_attempt_ms: row.get(5)?,
                last_error: row
                    .get::<_, Option<String>>(6)?
                    .as_deref()
                    .map(decode_stored),
                expected_sha256: row.get(7)?,
                // 所属作品由调用方按队列归属补上：根队列回查认证投影，作品队列
                // 直接用该作品的标题。
                artwork_title: None,
            })
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(entries)
}

fn load_artwork_titles(connection: &Connection) -> Result<HashMap<String, String>, AppError> {
    let mut statement = connection
        .prepare("SELECT id, title FROM library_nodes WHERE kind = 'artwork'")
        .map_err(storage::database_error)?;
    let titles = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(storage::database_error)?
        .collect::<Result<HashMap<_, _>, _>>()
        .map_err(storage::database_error)?;
    Ok(titles)
}

/// 执行待清理队列。
///
/// `requested_ids` 为空表示「重放仓库内条目」：仓库文件与仓库目录会被处理，
/// **外部文件与库外目录条目一律跳过**。这两类保存的是仓库之外的绝对路径，执行它
/// 等于一条任意路径删除；因此它们只在用户于设置页或回收站里显式确认后，以
/// **显式 id** 才会执行。启动时的自动重放与设置页的「全部重试」都走空 id 这条路
/// 径，所以被投毒的仓库无法借启动流程删除任意文件。
///
/// 引用复查使用连接内 `TEMP` 引用表与 anti-join：引用清单由领域 provider 提供，
/// 本模块不再认识画板路径布局；结果按 [`CLEANUP_BATCH_SIZE`] 分批提交，每批可取消
/// 且幂等。
pub(crate) fn run(root: &Path, requested_ids: &[String]) -> Result<CleanupReport, AppError> {
    run_internal(root, requested_ids, &CancelToken::standalone())
}

/// 与 [`run`] 相同，但允许在批量之间取消；已处理的批次仍会提交，剩余条目留在
/// 队列，下一次重放幂等继续。
pub(crate) fn run_cancellable(
    root: &Path,
    requested_ids: &[String],
    cancel: &CancelToken,
) -> Result<CleanupReport, AppError> {
    run_internal(root, requested_ids, cancel)
}

fn run_internal(
    root: &Path,
    requested_ids: &[String],
    cancel: &CancelToken,
) -> Result<CleanupReport, AppError> {
    if storage::is_split_repository(root)? {
        return run_split(root, requested_ids, cancel);
    }
    let requested = requested_ids.iter().cloned().collect::<HashSet<_>>();
    let explicit = !requested.is_empty();
    let mut connection = storage::open_repository(root)?;
    let entries = load_pending_entries(&connection, &requested, explicit)?;
    if entries.is_empty() {
        // 队列为空时不读取引用清单：启动时的自动重放与「全部重试」常常无事可做，
        // 整份清单在大型仓库上并不便宜。
        return Ok(CleanupReport {
            cleaned_count: 0,
            pending_count: pending_count_with_connection(&connection)?,
            skipped_artworks: 0,
            failures: Vec::new(),
        });
    }
    let mut cleaned_count = 0;
    let mut failures = Vec::new();
    let cancelled = run_scope(
        &mut connection,
        root,
        None,
        entries,
        cancel,
        false,
        &mut cleaned_count,
        &mut failures,
    )?;
    let pending_count = pending_count_with_connection(&connection)?;
    log::info!(
        "file cleanup finished: cleaned={cleaned_count}, failed={}, pending={pending_count}, cancelled={cancelled}",
        failures.len(),
    );
    if cancelled {
        // 已提交的批次不回滚：报告本次实际清理数量，剩余条目留给下一次重放。
        return Err(AppError::cancelled(keys::errors::cleanup::RUN_INTERNAL)
            .with_param("cleanedCount", cleaned_count)
            .with_param("pendingCount", pending_count));
    }
    Ok(CleanupReport {
        cleaned_count,
        pending_count,
        skipped_artworks: 0,
        failures,
    })
}

/// v7 清理：根队列与各作品库队列分别在自己的连接与事务里处理。
///
/// 根队列的作品目录条目是「永久删除作品」写下的授权删除，不再拿引用清单复查：
/// 作品库里的历史记录仍指向该目录，但那正是随目录一起消失的一方。作品内条目
/// 仍按该作品库的引用清单复查，不会误删仍被同作品节点引用的文件。
fn run_split(
    root: &Path,
    requested_ids: &[String],
    cancel: &CancelToken,
) -> Result<CleanupReport, AppError> {
    let requested = requested_ids.iter().cloned().collect::<HashSet<_>>();
    let explicit = !requested.is_empty();
    let mut cleaned_count = 0;
    let mut skipped_artworks = 0_u64;
    let mut failures = Vec::new();
    let mut cancelled = false;

    let mut root_connection = storage::open_repository(root)?;
    let root_entries = load_pending_entries(&root_connection, &requested, explicit)?;
    if !root_entries.is_empty() {
        // 根队列的目录条目：`repository_directory` 按仓库根删掉库内作品的整个目录，
        // `external_directory` 按绝对作品根只删受管条目。库内目录条目参与自动重放
        // （失败留队、下次启动重试），能走到这里通常带着显式 id；库外目录条目只在
        // 显式 id 下执行。
        cancelled = run_scope(
            &mut root_connection,
            root,
            None,
            root_entries,
            cancel,
            true,
            &mut cleaned_count,
            &mut failures,
        )?;
    }

    // 作品队列的定向开库：标记只回答「可能有条目」，缺行按全部作品。集合在开
    // 第一个作品库之前落回根库，排空一个移出一个；读/写失败都只记日志，退化
    // 路径仍是「按全部作品看一遍」。
    let (artwork_ids, changed) = cleanup_visit_ids(&root_connection)?;
    if changed {
        if let Err(error) = write_cleanup_dirty(&root_connection, &artwork_ids) {
            log::warn!("写入清理队列标记失败，本次仍按集合处理：{error}");
        }
    }

    if !cancelled {
        for artwork_id in artwork_ids {
            if cancel.is_cancelled() {
                cancelled = true;
                break;
            }
            let handle = match storage::ArtworkHandle::new(root, &artwork_id) {
                Ok(handle) => handle,
                Err(_) => continue,
            };
            // 外置作品的载荷在仓库之外：清理它的文件前先取作品根锁，避免另一
            // 个仓库正在打开同一作品时从这里删掉它的数据。锁随本轮作用域结束释放。
            let _artwork_lock = if handle.is_external() {
                match repository_lock::ArtworkLock::acquire(
                    handle.root(),
                    root,
                    "cleanup",
                    "cleanup:file",
                ) {
                    Ok(lock) => Some(lock),
                    Err(error) => {
                        log::warn!(
                            "作品 {artwork_id} 的作品文件夹锁不可用，跳过其清理队列：{}",
                            error.into_app_error()
                        );
                        skipped_artworks += 1;
                        continue;
                    }
                }
            } else {
                None
            };
            note_artwork_open();
            let mut connection = match handle.open_data() {
                Ok(connection) => connection,
                Err(error) => {
                    log::warn!("作品 {artwork_id} 的作品库不可用，跳过其清理队列：{error}");
                    skipped_artworks += 1;
                    continue;
                }
            };
            let entries = load_pending_entries(&connection, &requested, explicit)?;
            if entries.is_empty() {
                // 过滤后的列表为空不等于队列为空：显式重试可能只请求了别的作品
                // 的条目。只有该作品的完整队列确实为空才移出标记，否则这些条目
                // 会从列表与后续重放里消失。
                if pending_count_with_connection(&connection)? == 0 {
                    // 标记比实际宽（写过但没入队）：确认为空就把它移出集合。
                    if let Err(error) = clear_cleanup_dirty(&mut root_connection, &artwork_id) {
                        log::warn!("清掉作品 {artwork_id} 的清理队列标记失败：{error}");
                    }
                }
                continue;
            }
            cancelled = run_scope(
                &mut connection,
                root,
                Some(&artwork_id),
                entries,
                cancel,
                false,
                &mut cleaned_count,
                &mut failures,
            )?;
            if cancelled {
                break;
            }
            // 只有排空才移出：失败条目仍留在队列里，下一次重放还要打开这个作品。
            let remaining = pending_count_with_connection(&connection)?;
            if remaining == 0 {
                if let Err(error) = clear_cleanup_dirty(&mut root_connection, &artwork_id) {
                    log::warn!("清掉作品 {artwork_id} 的清理队列标记失败：{error}");
                }
            }
        }
    }

    let pending_count = pending_count_split(root, &root_connection)?;
    log::info!(
        "file cleanup finished (split repository): cleaned={cleaned_count}, failed={}, pending={pending_count}, skipped_artworks={skipped_artworks}, cancelled={cancelled}",
        failures.len(),
    );
    if cancelled {
        return Err(AppError::cancelled(keys::errors::cleanup::RUN_INTERNAL)
            .with_param("cleanedCount", cleaned_count)
            .with_param("pendingCount", pending_count));
    }
    Ok(CleanupReport {
        cleaned_count,
        pending_count,
        skipped_artworks,
        failures,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_scope(
    connection: &mut Connection,
    root: &Path,
    artwork_scope: Option<&str>,
    entries: Vec<PendingCleanup>,
    cancel: &CancelToken,
    skip_references: bool,
    cleaned_count: &mut usize,
    failures: &mut Vec<CleanupFailure>,
) -> Result<bool, AppError> {
    if !skip_references {
        populate_reference_table(connection)?;
    }
    let mut cancelled = false;
    for batch in entries.chunks(CLEANUP_BATCH_SIZE) {
        let exact_paths = batch
            .iter()
            .filter(|entry| entry.path_kind != REPOSITORY_DIRECTORY)
            .map(|entry| entry.path.trim())
            .collect::<Vec<_>>();
        let referenced = if skip_references {
            HashMap::new()
        } else {
            referenced_exact_batch(connection, &exact_paths)?
        };
        let mut outcomes = Vec::with_capacity(batch.len());
        for entry in batch {
            if cancel.is_cancelled() {
                cancelled = true;
                break;
            }
            let reference = if skip_references {
                None
            } else if entry.path_kind == REPOSITORY_DIRECTORY {
                referenced_directory(connection, &entry.path)?
            } else {
                referenced.get(entry.path.trim()).cloned()
            };
            let result = match reference {
                Some(owner) => Err(AppError::internal(keys::errors::cleanup::RUN_SCOPE)
                    .with_text_param("owner", &owner)),
                None => remove_entry(root, artwork_scope, entry),
            };
            outcomes.push((entry.id.clone(), entry.path.clone(), result));
        }
        commit_batch(connection, &outcomes, cleaned_count, failures)?;
        if cancelled {
            break;
        }
    }
    Ok(cancelled)
}

/// v7 队列总量：根队列 + 标记集合里各可用作品库的队列。
///
/// 标记只回答「可能有条目」：缺行时按全部作品，因此旧仓库的计数口径与过去一致；
/// 已收敛的仓库不为干净作品开库。作品库不可用时只跳过该作品，与列表口径一致。
fn pending_count_split(root: &Path, root_connection: &Connection) -> Result<usize, AppError> {
    let mut total = pending_count_with_connection(root_connection)?;
    let (artwork_ids, _changed) = cleanup_visit_ids(root_connection)?;
    for artwork_id in artwork_ids {
        let Ok(handle) = storage::ArtworkHandle::new(root, &artwork_id) else {
            continue;
        };
        note_artwork_open();
        let Ok(connection) = handle.open_data() else {
            continue;
        };
        total = total.saturating_add(pending_count_with_connection(&connection)?);
    }
    Ok(total)
}

fn load_pending_entries(
    connection: &Connection,
    requested: &HashSet<String>,
    explicit: bool,
) -> Result<Vec<PendingCleanup>, AppError> {
    let mut statement = connection
        .prepare(
            "SELECT id, path_kind, path, expected_sha256
             FROM pending_file_cleanup ORDER BY created_ms, id",
        )
        .map_err(storage::database_error)?;
    let entries = statement
        .query_map([], |row| {
            Ok(PendingCleanup {
                id: row.get(0)?,
                path_kind: row.get(1)?,
                path: row.get(2)?,
                expected_sha256: row.get(3)?,
            })
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(entries
        .into_iter()
        .filter(|entry| {
            if explicit {
                requested.contains(&entry.id)
            } else {
                // 白名单而非「非外部文件」：新增的库外取值默认不参与自动重放。
                matches!(
                    entry.path_kind.as_str(),
                    REPOSITORY_FILE | REPOSITORY_DIRECTORY
                )
            }
        })
        .collect())
}

/// 把领域 provider 提供的引用清单放进连接内临时表。表随连接结束消失，不产生
/// 持久 schema 变更；路径索引已由 v4 → v5 迁移建立。
fn populate_reference_table(connection: &mut Connection) -> Result<(), AppError> {
    let targets = reference_inventories()
        .collect_targets(connection)
        .map_err(|error| {
            AppError::io(keys::errors::cleanup::ENQUEUE_RELEASED_REPOSITORY_FILES)
                .with_text_param("error", error.text())
        })?;
    connection
        .execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS cleanup_references (
               path TEXT PRIMARY KEY,
               owner TEXT NOT NULL
             ) WITHOUT ROWID;
             DELETE FROM cleanup_references;",
        )
        .map_err(storage::database_error)?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    {
        let mut statement = transaction
            .prepare("INSERT OR IGNORE INTO cleanup_references (path, owner) VALUES (?1, ?2)")
            .map_err(storage::database_error)?;
        for target in targets {
            // 所有者标注以 `i18n:v1:` 编码入表：它最终作为 `{owner}` 参数出现在
            // 错误文案里，渲染时按当前界面语言展开。
            statement
                .execute(params![
                    target.path,
                    encode_stored(&UiText::keyed(target.owner.label()))
                ])
                .map_err(storage::database_error)?;
        }
    }
    transaction.commit().map_err(storage::database_error)
}

/// 一批文件路径的 anti-join：一次查询返回仍被引用的子集与所有者标注。
fn referenced_exact_batch(
    connection: &Connection,
    paths: &[&str],
) -> Result<HashMap<String, UiText>, AppError> {
    let mut unique = paths
        .iter()
        .map(|path| path.trim())
        .filter(|path| !path.is_empty())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    unique.sort_unstable();
    if unique.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = std::iter::repeat_n("?", unique.len())
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!("SELECT path, owner FROM cleanup_references WHERE path IN ({placeholders})");
    let mut statement = connection.prepare(&sql).map_err(storage::database_error)?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(unique.iter().copied()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                decode_stored(&row.get::<_, String>(1)?),
            ))
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(rows.into_iter().collect())
}

/// 目录条目的引用检查：任意受管理路径位于该目录下即视为仍被引用。
fn referenced_directory(connection: &Connection, path: &str) -> Result<Option<UiText>, AppError> {
    use rusqlite::OptionalExtension;
    let prefix = format!(
        "{}/%",
        escape_like(path.trim().trim_end_matches(['/', '\\']))
    );
    connection
        .query_row(
            "SELECT owner FROM cleanup_references WHERE path LIKE ?1 ESCAPE '\\' LIMIT 1",
            [prefix],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map(|owner| owner.map(|raw| decode_stored(&raw)))
        .map_err(storage::database_error)
}

fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn commit_batch(
    connection: &mut Connection,
    outcomes: &[(String, String, Result<(), AppError>)],
    cleaned_count: &mut usize,
    failures: &mut Vec<CleanupFailure>,
) -> Result<(), AppError> {
    if outcomes.is_empty() {
        return Ok(());
    }
    let transaction = connection.transaction().map_err(storage::database_error)?;
    let now = storage::now_ms()?;
    for (id, path, result) in outcomes {
        match result {
            Ok(()) => {
                transaction
                    .execute("DELETE FROM pending_file_cleanup WHERE id = ?1", [id])
                    .map_err(storage::database_error)?;
                *cleaned_count += 1;
            }
            Err(error) => {
                let stored = encode_stored(error.text());
                transaction
                    .execute(
                        "UPDATE pending_file_cleanup
                         SET last_attempt_ms = ?2, last_error = ?3 WHERE id = ?1",
                        params![id, now, &stored],
                    )
                    .map_err(storage::database_error)?;
                failures.push(CleanupFailure {
                    id: id.clone(),
                    path: path.clone(),
                    error: error.text().clone(),
                });
            }
        }
    }
    transaction.commit().map_err(storage::database_error)
}

/// 提交成功后重放清理队列（单遍）。
///
/// 与 `run` 的差别只在于失败处理：条目级删除失败与重放自身的数据库错误都只记
/// 日志，不改变调用方的成功/失败语义——条目仍留在 `pending_file_cleanup` 中，
/// 带 `last_error` 与 `last_attempt_ms`，等待下次重放或设置页手动重试。每次调用
/// 只做一遍尝试，不循环重试，因此不会阻塞前台命令的进度。
pub(crate) fn replay(root: &Path, cleanup_ids: &[String]) {
    if cleanup_ids.is_empty() {
        return;
    }
    match run(root, cleanup_ids) {
        Ok(report) => {
            for failure in &report.failures {
                log::warn!(
                    "待清理条目重放失败，已留在队列可重试：{}：{}",
                    failure.path,
                    failure.error
                );
            }
        }
        Err(error) => {
            log::warn!("清理重放失败，条目已留在待清理队列：{error}");
        }
    }
}

/// 一次临时目录清扫的结果：`reclaimed` 为成功回收的条目数，`failed` 为删除失败数。
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct TempSweepReport {
    pub(crate) reclaimed: u64,
    pub(crate) failed: u64,
}

/// 清扫仓库根 `temp/` 中超期的预览会话目录与暂存文件。
///
/// `temp/` 不进入任何引用清单，因此这里直接删除而不走 `pending_file_cleanup`：
/// 预览缓存丢失只让下一次预览重算一次；`.tmp*` 暂存文件是备份/恢复/检查点的
/// `NamedTempFile` 在进程被强杀或断电时的残留（正常路径由 `Drop` 删除）。只处理
/// 两类名字——`authenticity-preview-<UUID>` 会话目录与 `.tmp` 前缀的普通文件——
/// 手工放置的其它条目一律不动。修改时间晚于 `now - SCAN_GRACE_MS` 的条目视为
/// 可能仍属于进行中的预览或链解析（本进程或另一进程），跳过；
/// `active_preview_session` 是本进程当前的预览会话 id，其目录即使超期也保留，
/// 避免清掉正在使用的缓存。只碰 `temp/` 顶层、不递归匹配、不跟随符号链接；
/// 删除失败只计数并写日志，不改变调用方的打开流程；目录不可读时按空处理。
pub(crate) fn sweep_repository_temp(
    root: &Path,
    active_preview_session: Option<&str>,
) -> TempSweepReport {
    let now_ms = match storage::now_ms() {
        Ok(now_ms) => now_ms,
        Err(error) => {
            log::warn!("无法读取当前时间，跳过仓库临时目录清扫：{error}");
            return TempSweepReport::default();
        }
    };
    sweep_repository_temp_at(root, active_preview_session, now_ms)
}

fn sweep_repository_temp_at(
    root: &Path,
    active_preview_session: Option<&str>,
    now_ms: i64,
) -> TempSweepReport {
    let mut sweep = TempSweepReport::default();
    let cutoff_ms = now_ms.saturating_sub(SCAN_GRACE_MS);
    let temp_directory = root.join("temp");
    let entries = match fs::read_dir(&temp_directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return sweep,
        Err(error) => {
            log::warn!(
                "无法读取仓库临时目录 {}，跳过清扫：{error}",
                display_path(&temp_directory)
            );
            return sweep;
        }
    };
    let active_session_directory =
        active_preview_session.map(|session| format!("{PREVIEW_SESSION_PREFIX}{session}"));
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let path = entry.path();
        // `symlink_metadata` 不跟随符号链接：指向目录的链接按链接本身判定，
        // `is_dir` 为假，不会递归删除链接目标。
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_preview_session_name(name) {
            if !metadata.is_dir() || active_session_directory.as_deref() == Some(name) {
                continue;
            }
            let Some(modified_ms) = modified_ms(&metadata) else {
                continue;
            };
            if modified_ms >= cutoff_ms {
                continue;
            }
            record_removal(&mut sweep, fs::remove_dir_all(&path), &path);
        } else if is_scratch_file_name(name) {
            sweep_expired_scratch_file(&path, &metadata, cutoff_ms, &mut sweep);
        }
    }
    sweep
}

/// 清扫作品级 `artworks/*/temp/` 中超期的 `.tmp*` 暂存残留。
///
/// 备份、恢复与检查点在发布前把内容写成 `NamedTempFile`，正常路径由 `Drop`
/// 删除；进程被强杀或断电时它们会留在作品 `temp/` 里。这些路径从不进入引用
/// 清单，因此与仓库根 `temp/` 一样直接删除而不走 `pending_file_cleanup`。
/// 只处理作品 `temp/` 顶层的 `.tmp*` 普通文件：不递归、不跟随符号链接、不动
/// 目录和其它命名（`scan_unreferenced` 仍会报告它们，由用户确认清理）。
/// 修改时间晚于 `now - SCAN_GRACE_MS` 的条目视为可能仍属于进行中的操作
/// （本进程或另一进程）；删除失败只计数并写日志，不阻断仓库打开；缺失作品
/// 目录或 `temp/` 按空处理。
pub(crate) fn sweep_artwork_temp(root: &Path) -> TempSweepReport {
    let now_ms = match storage::now_ms() {
        Ok(now_ms) => now_ms,
        Err(error) => {
            log::warn!("无法读取当前时间，跳过作品临时目录清扫：{error}");
            return TempSweepReport::default();
        }
    };
    sweep_artwork_temp_at(root, now_ms)
}

fn sweep_artwork_temp_at(root: &Path, now_ms: i64) -> TempSweepReport {
    let mut sweep = TempSweepReport::default();
    let cutoff_ms = now_ms.saturating_sub(SCAN_GRACE_MS);
    let artworks = match storage::artwork_root_entries(root) {
        Ok(artworks) => artworks,
        Err(error) => {
            log::warn!("无法解析作品根，跳过作品临时目录清扫：{error}");
            return sweep;
        }
    };
    for (artwork_id, artwork_root) in artworks {
        // 离线作品（盘未连接）跳过本次清扫，不报失败。
        if !artwork_root.is_dir() {
            continue;
        }
        let temp_directory = artwork_root.join("temp");
        let children = match fs::read_dir(&temp_directory) {
            Ok(children) => children,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                log::warn!(
                    "无法读取作品 {artwork_id} 的临时目录 {}，跳过清扫：{error}",
                    display_path(&temp_directory)
                );
                continue;
            }
        };
        for child in children.flatten() {
            let file_name = child.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if !is_scratch_file_name(name) {
                continue;
            }
            let path = child.path();
            // `symlink_metadata` 不跟随符号链接：链接本身不是普通文件，保留。
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            sweep_expired_scratch_file(&path, &metadata, cutoff_ms, &mut sweep);
        }
    }
    sweep
}

/// 删除一个超期的暂存文件；宽限期内、目录或符号链接、删除失败都不算回收。
///
/// 仓库根 `temp/` 与作品 `temp/` 共用这一条：宽限期判定、只删普通文件与失败
/// 计数集中在这里，两处清扫不会各自漂移。
fn sweep_expired_scratch_file(
    path: &Path,
    metadata: &fs::Metadata,
    cutoff_ms: i64,
    sweep: &mut TempSweepReport,
) {
    if !metadata.is_file() {
        return;
    }
    let Some(modified_ms) = modified_ms(metadata) else {
        return;
    };
    if modified_ms >= cutoff_ms {
        return;
    }
    record_removal(sweep, fs::remove_file(path), path);
}

/// 记一次删除结果：成功计入回收数，失败只计数并写日志，不向调用方传播。
fn record_removal(sweep: &mut TempSweepReport, result: std::io::Result<()>, path: &Path) {
    match result {
        Ok(()) => sweep.reclaimed += 1,
        Err(error) => {
            sweep.failed += 1;
            log::warn!("无法回收临时目录中的残留 {}：{error}", display_path(path));
        }
    }
}

/// 预览会话目录命名：`authenticity-preview-<UUID v4>`；后缀不是合法 UUID 的
/// 目录视为手工放置的条目，不清理。
fn is_preview_session_name(name: &str) -> bool {
    name.strip_prefix(PREVIEW_SESSION_PREFIX)
        .is_some_and(|session| uuid::Uuid::parse_str(session).is_ok())
}

/// 暂存文件命名：`tempfile::NamedTempFile` 的默认前缀 `.tmp` 加非空后缀。
/// `history::contracts` 的 `is_scratch_name` 是同一规则的另一个实现（垃圾扫描
/// 的候选判定）；任一处调整规则时两处一起改。
fn is_scratch_file_name(name: &str) -> bool {
    name.strip_prefix(SCRATCH_FILE_PREFIX)
        .is_some_and(|suffix| !suffix.is_empty())
}

fn modified_ms(metadata: &fs::Metadata) -> Option<i64> {
    let modified = metadata.modified().ok()?;
    let elapsed = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(elapsed.as_millis()).ok()
}

/// 扫描 `artworks/*/` 下由各领域 provider 声明的受管理文件（历史 snapshot/delta、
/// 画板 DDS、成品与认证副本等），作为**垃圾文件扫描**的发现机制。候选有两类：
///
/// - 未被任何记录引用的崩溃孤儿、手工复制或历史迁移遗留；
/// - 仍被记录指向、但当前存储模型已经不需要的文件（如检查点已持有 snapshot 后
///   残留的反向增量），由各领域经 `redundant_targets` 报告。
///
/// 只报告、不删除；确认清理由 `cleanup_unreferenced` 完成。
///
/// 护栏：只考虑 provider 声明的目录与命名模式；只报告修改时间早于宽限期
/// （`SCAN_GRACE_MS`）的文件，避免与进行中的提交、精简、检查点发布或画板写入
/// 赛跑；引用判定一次读取完整引用清单，不再逐文件查表。调用方须在仓库操作
/// 锁内运行本函数（与调度器、前台长命令互斥），本函数自身不加锁。
pub(crate) fn scan_unreferenced(
    root: &Path,
    cancelled: impl Fn() -> bool,
    progress: impl Fn(u64, u64),
) -> Result<Vec<ScanCandidate>, AppError> {
    let split = storage::is_split_repository(root)?;
    let cutoff = storage::now_ms()?.saturating_sub(SCAN_GRACE_MS);
    let (referenced, redundant, mut files) = if split {
        collect_split_scan_inputs(root)?
    } else {
        let connection = storage::open_repository(root)?;
        let referenced = reference_inventories()
            .collect_paths(&connection)
            .map_err(|error| {
                AppError::io(keys::errors::cleanup::ENQUEUE_RELEASED_REPOSITORY_FILES)
                    .with_text_param("error", error.text())
            })?;
        // 已多余但仍留在数据库里的路径：扫描用领域给出的具体原因，而不是「未被引用」。
        let redundant = reference_inventories()
            .collect_redundant(&connection)
            .map_err(|error| {
                AppError::io(keys::errors::cleanup::SCAN_UNREFERENCED)
                    .with_text_param("error", error.text())
            })?;
        let mut files = Vec::new();
        collect_scan_files(root, &mut files)?;
        (referenced, redundant, files)
    };
    files.sort_by(|left, right| left.path.cmp(&right.path));

    let total = files.len() as u64;
    let mut candidates = Vec::new();
    for (index, file) in files.into_iter().enumerate() {
        if cancelled() {
            return Err(AppError::cancelled(
                keys::errors::cleanup::scan_unreferenced::FILE_SCAN_CANCELLED,
            ));
        }
        let metadata = match fs::metadata(&file.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                progress(index as u64 + 1, total);
                continue;
            }
            Err(error) => {
                return Err(AppError::io(
                    keys::errors::cleanup::scan_unreferenced::READ_SCAN_FILE_FAILED,
                )
                .with_param("error", error))
            }
        };
        let modified = metadata.modified().map_err(|error| {
            AppError::io(keys::errors::cleanup::scan_unreferenced::READ_FILE_MTIME_FAILED)
                .with_param("error", error)
        })?;
        if system_time_ms(modified)? > cutoff {
            progress(index as u64 + 1, total);
            continue;
        }
        let relative = match file.logical_path {
            Some(logical) => logical,
            None => storage::relative_path(root, &file.path)?,
        };
        if !referenced.contains_key(&relative) {
            candidates.push(ScanCandidate {
                path: relative.clone(),
                byte_size: metadata.len(),
                reason: redundant.get(&relative).map_or_else(
                    || UiText::keyed(file.reason),
                    |reason| UiText::keyed(*reason),
                ),
            });
        }
        progress(index as u64 + 1, total);
    }
    Ok(candidates)
}

/// 把用户确认的扫描候选批量入队并立即单遍重放删除。
///
/// 每条候选入队时登记当前 SHA-256 作为期望摘要（重放时内容已变即保留）；候选
/// 文件已不存在时跳过。幂等：重复调用不会重复删除，文件已被移除也不报错；重放
/// 前仍会复查引用，候选在确认前重新被引用时条目留队可重试。
#[cfg(test)]
pub(crate) fn cleanup_unreferenced(
    root: &Path,
    paths: &[String],
) -> Result<CleanupReport, AppError> {
    cleanup_unreferenced_cancellable(root, paths, &CancelToken::standalone())
}

pub(crate) fn cleanup_unreferenced_cancellable(
    root: &Path,
    paths: &[String],
    cancel: &CancelToken,
) -> Result<CleanupReport, AppError> {
    if storage::is_split_repository(root)? {
        return cleanup_unreferenced_split(root, paths, cancel);
    }
    let mut connection = storage::open_repository(root)?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    // 候选里可能包含「记录还在、但已经多余」的文件（检查点冗余增量、兼容列遗留）。
    // 先让领域清掉指向它们的记录，再入队删除：否则会留下指向已删文件的悬空引用，
    // 取消检查点时还会误判「增量仍然可用」。领域实现自带多余判定，仍在使用的
    // 引用不会被清除。
    reference_inventories()
        .forget_deleted(&transaction, paths)
        .map_err(|error| {
            AppError::internal(keys::errors::cleanup::CLEANUP_UNREFERENCED_CANCELLABLE)
                .with_text_param("error", error.text())
        })?;
    let mut cleanup_ids = Vec::new();
    for path in paths {
        let absolute = safe_repository_path(root, path)?;
        if !absolute.is_file() {
            continue;
        }
        let expected = sha256_file(&absolute)?;
        cleanup_ids.push(enqueue_repository_file_with_hash(
            &transaction,
            path,
            &expected,
            "unreferenced_scan",
        )?);
    }
    transaction.commit().map_err(storage::database_error)?;
    if cleanup_ids.is_empty() {
        return Ok(CleanupReport {
            cleaned_count: 0,
            pending_count: pending_count_with_connection(&connection)?,
            skipped_artworks: 0,
            failures: Vec::new(),
        });
    }
    drop(connection);
    run_cancellable(root, &cleanup_ids, cancel)
}

/// v7 垃圾扫描确认：候选按所属作品路由到作品库队列，根目录下的条目进根队列。
fn cleanup_unreferenced_split(
    root: &Path,
    paths: &[String],
    cancel: &CancelToken,
) -> Result<CleanupReport, AppError> {
    let mut root_paths = Vec::new();
    let mut artwork_paths: HashMap<String, Vec<String>> = HashMap::new();
    let known_artworks = crate::library::artwork_ids(root)?
        .into_iter()
        .collect::<HashSet<_>>();
    for path in paths {
        let absolute = resolve_cleanup_file(root, path)?;
        if !absolute.is_file() {
            continue;
        }
        match storage::artwork_id_in_relative_path(path) {
            Some(owner) if known_artworks.contains(owner) => {
                artwork_paths
                    .entry(owner.to_owned())
                    .or_default()
                    .push(path.clone());
            }
            _ => root_paths.push(path.clone()),
        }
    }

    let mut cleanup_ids = Vec::new();
    if !root_paths.is_empty() {
        let mut connection = storage::open_repository(root)?;
        let transaction = connection.transaction().map_err(storage::database_error)?;
        for path in &root_paths {
            let absolute = resolve_cleanup_file(root, path)?;
            let expected = sha256_file(&absolute)?;
            cleanup_ids.push(enqueue_repository_file_with_hash(
                &transaction,
                path,
                &expected,
                "unreferenced_scan",
            )?);
        }
        transaction.commit().map_err(storage::database_error)?;
    }
    for (artwork_id, paths) in artwork_paths {
        let handle = storage::ArtworkHandle::new(root, &artwork_id)?;
        // 这一批条目在同一调用里马上重放，但重放按标记集合定向开库：先把作品置脏，
        // 否则刚入队的条目会被跳过、永远留在作品队列里。
        mark_cleanup_dirty(&handle)?;
        let mut connection = handle.open_data()?;
        let transaction = connection.transaction().map_err(storage::database_error)?;
        reference_inventories()
            .forget_deleted(&transaction, &paths)
            .map_err(|error| {
                AppError::internal(keys::errors::cleanup::CLEANUP_UNREFERENCED_SPLIT)
                    .with_param("artworkId", artwork_id)
                    .with_text_param("error", error.text())
            })?;
        for path in &paths {
            let absolute = resolve_cleanup_file(root, path)?;
            let expected = sha256_file(&absolute)?;
            cleanup_ids.push(enqueue_repository_file_with_hash(
                &transaction,
                path,
                &expected,
                "unreferenced_scan",
            )?);
        }
        transaction.commit().map_err(storage::database_error)?;
    }
    if cleanup_ids.is_empty() {
        let connection = storage::open_repository(root)?;
        return Ok(CleanupReport {
            cleaned_count: 0,
            pending_count: pending_count_split(root, &connection)?,
            skipped_artworks: 0,
            failures: Vec::new(),
        });
    }
    run_cancellable(root, &cleanup_ids, cancel)
}

/// 收集扫描范围内的候选文件。每个 Artwork 的实际布局由领域 provider 自己解释，
/// 本模块只负责遍历作品目录与统一宽限期/引用判定。目录缺失（如新仓库尚无任何
/// 作品）按空处理。
fn collect_scan_files(root: &Path, files: &mut Vec<ScanCandidateFile>) -> Result<(), AppError> {
    let artworks = root.join("artworks");
    let entries = match fs::read_dir(&artworks) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(
                AppError::io(keys::errors::cleanup::COLLECT_SCAN_FILES).with_param("error", error)
            )
        }
    };
    let inventories = reference_inventories();
    for entry in entries {
        let entry = entry.map_err(|error| {
            AppError::io(keys::errors::cleanup::collect_scan_files::READ_ARTWORK_ENTRY_FAILED)
                .with_param("error", error)
        })?;
        let file_type = entry.file_type().map_err(|error| {
            AppError::io(keys::errors::cleanup::collect_scan_files::READ_ARTWORK_ENTRY_TYPE_FAILED)
                .with_param("error", error)
        })?;
        if !file_type.is_dir() {
            continue;
        }
        inventories.scan_candidates(&entry.path(), files)?;
    }
    Ok(())
}

/// v7 垃圾扫描输入：按作品逐个打开作品库收集引用清单，并只扫描该作品目录。
///
/// 这里**保留**逐作品开库：判断一个文件是否孤儿必须读它所在作品的引用清单，根库
/// 没有全量引用索引（维护那份索引属于「全量冗余摘要」，不在本计划范围）。每次
/// 打开只做一次引用与遗留清单读取，不再额外开队列连接。
///
/// 作品库不可用时整块跳过该作品，既不报告它的文件，也不让单个损坏作品把整次
/// 扫描变成错误。迁移失败的作品没有作品库，其目录连同载荷是受管数据，同样跳过。
/// 拆库扫描输入：引用清单、冗余清单与候选文件。
type SplitScanInputs = (
    HashMap<String, crate::contracts::ManagedFileOwner>,
    HashMap<String, UiKey>,
    Vec<ScanCandidateFile>,
);

fn collect_split_scan_inputs(root: &Path) -> Result<SplitScanInputs, AppError> {
    let mut referenced = HashMap::new();
    let mut redundant = HashMap::new();
    let mut files = Vec::new();
    let inventories = reference_inventories();
    let mut skipped = 0_usize;
    for artwork_id in crate::library::artwork_ids(root)? {
        let handle = match storage::ArtworkHandle::new(root, &artwork_id) {
            Ok(handle) => handle,
            Err(_) => continue,
        };
        let connection = match handle.open_data() {
            Ok(connection) => connection,
            Err(error) => {
                // 离线（盘未连接）与损坏都按“跳过”处理：一次扫描不该因为拔了一块盘
                // 整次失败，也不该把这些作品的文件报成孤儿。
                log::warn!("作品 {artwork_id} 的作品库不可用，跳过垃圾扫描：{error}");
                skipped += 1;
                continue;
            }
        };
        referenced.extend(inventories.collect_paths(&connection).map_err(|error| {
            AppError::io(keys::errors::cleanup::COLLECT_SPLIT_SCAN_INPUTS)
                .with_param("artworkId", &artwork_id)
                .with_text_param("error", error.text())
        })?);
        redundant.extend(
            inventories
                .collect_redundant(&connection)
                .map_err(|error| {
                    AppError::io(keys::errors::cleanup::collect_split_scan_inputs::READ_LEFTOVER_FILES_FAILED)
                        .with_param("artworkId", &artwork_id)
                        .with_text_param("error", error.text())
                })?,
        );
        // 候选统一报逻辑路径：引用反查、清理队列与界面都按逻辑路径工作，物理位置
        // 只在真正读写那一刻映射。库内作品得到的结果与过去逐字节一致。
        let start = files.len();
        inventories.scan_candidates(handle.root(), &mut files)?;
        for file in &mut files[start..] {
            file.logical_path = Some(
                storage::logical_path_in_artwork(handle.root(), &artwork_id, &file.path).map_err(
                    |error| {
                        AppError::internal(keys::errors::cleanup::collect_split_scan_inputs::PARSE_PENDING_SCAN_FILES_FAILED)
                            .with_param("artworkId", &artwork_id)
                            .with_text_param("error", error.text())
                    },
                )?,
            );
        }
    }
    if skipped > 0 {
        log::info!("垃圾扫描跳过了 {skipped} 个不可用的作品库，未报告它们的文件");
    }
    Ok((referenced, redundant, files))
}

fn system_time_ms(time: std::time::SystemTime) -> Result<i64, AppError> {
    let duration = time
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| {
            AppError::invalid_input(keys::errors::cleanup::SYSTEM_TIME_MS)
                .with_param("error", error)
        })?;
    i64::try_from(duration.as_millis()).map_err(|_| {
        AppError::invalid_input(keys::errors::cleanup::system_time_ms::FILE_MTIME_OUT_OF_RANGE)
    })
}

fn remove_entry(
    root: &Path,
    artwork_scope: Option<&str>,
    entry: &PendingCleanup,
) -> Result<(), AppError> {
    match entry.path_kind.as_str() {
        REPOSITORY_FILE => remove_repository_file(
            root,
            artwork_scope,
            &entry.path,
            entry.expected_sha256.as_deref(),
        ),
        REPOSITORY_DIRECTORY => match artwork_scope {
            // 作品队列里的目录条目只可能是画板目录（`boards/<board-id>`）：仍按
            // 该作品的物理根解析，并在删除前复核落点在该作品的受管条目之内，
            // 记录被改坏也删不到作品根之外。
            Some(artwork_id) => remove_managed_artwork_directory(root, artwork_id, &entry.path),
            None => remove_repository_directory(root, &entry.path),
        },
        EXTERNAL_FILE => remove_external_file(&entry.path, entry.expected_sha256.as_deref()),
        EXTERNAL_DIRECTORY => {
            remove_external_artwork_directory(root, &entry.path, entry.expected_sha256.as_deref())
        }
        _ => Err(AppError::invalid_input(keys::errors::cleanup::REMOVE_ENTRY)),
    }
}

fn remove_repository_file(
    root: &Path,
    artwork_scope: Option<&str>,
    relative: &str,
    expected_sha256: Option<&str>,
) -> Result<(), AppError> {
    let path = match artwork_scope {
        Some(artwork_id) => {
            let artwork_root = storage::artwork_directory(root, artwork_id)?;
            storage::resolve_managed_artwork_path(&artwork_root, artwork_id, relative)?
        }
        None => safe_repository_path(root, relative)?,
    };
    if path.exists() {
        if !path.is_file() {
            return Err(AppError::internal(
                keys::errors::cleanup::REMOVE_REPOSITORY_FILE,
            ));
        }
        if let Some(expected) = expected_sha256 {
            let actual = sha256_file(&path)?;
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(AppError::conflict(
                    keys::errors::cleanup::remove_repository_file::REPOSITORY_FILE_CHANGED,
                ));
            }
        }
    }
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(AppError::internal(
            keys::errors::cleanup::remove_repository_file::DELETE_REPOSITORY_FILE_FAILED,
        )
        .with_param("error", error)),
    }
}

fn remove_repository_directory(root: &Path, relative: &str) -> Result<(), AppError> {
    let path = safe_repository_path(root, relative)?;
    match fs::remove_dir_all(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(
            AppError::internal(keys::errors::cleanup::REMOVE_REPOSITORY_DIRECTORY)
                .with_param("error", error),
        ),
    }
}

/// 作品队列的目录条目：按该作品的物理根解析，落点必须在该作品的受管条目之内。
///
/// 画板目录是这条路径的唯一写入方（`boards/<board-id>`）；执行前重新校验受管边界，
/// 记录被改坏时也不会按任意路径删除。
fn remove_managed_artwork_directory(
    root: &Path,
    artwork_id: &str,
    relative: &str,
) -> Result<(), AppError> {
    let artwork_root = storage::artwork_directory(root, artwork_id)?;
    let path = storage::resolve_managed_artwork_path(&artwork_root, artwork_id, relative)?;
    match fs::remove_dir_all(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(AppError::internal(
            keys::errors::cleanup::REMOVE_MANAGED_ARTWORK_DIRECTORY,
        )
        .with_param("error", error)),
    }
}

fn safe_repository_path(root: &Path, relative: &str) -> Result<PathBuf, AppError> {
    if relative.trim().is_empty() || Path::new(relative).components().count() == 0 {
        return Err(AppError::invalid_input(
            keys::errors::cleanup::SAFE_REPOSITORY_PATH,
        ));
    }
    let path = storage::resolve_path(root, relative)?;
    if path.exists() {
        let repository = root.canonicalize().map_err(|error| {
            AppError::internal(
                keys::errors::cleanup::safe_repository_path::VERIFY_REPOSITORY_FOLDER_FAILED,
            )
            .with_param("error", error)
        })?;
        let canonical = path.canonicalize().map_err(|error| {
            AppError::internal(
                keys::errors::cleanup::safe_repository_path::VERIFY_CLEANUP_PATH_FAILED,
            )
            .with_param("error", error)
        })?;
        if canonical == repository || !canonical.starts_with(&repository) {
            return Err(AppError::internal(
                keys::errors::cleanup::safe_repository_path::CLEANUP_PATH_OUTSIDE_REPOSITORY,
            ));
        }
    }
    Ok(path)
}

/// 按逻辑路径解析待清理文件：作品内条目映射到该作品的物理根，其余仍按仓库根。
///
/// 作品可能外置，`artworks/<id>/...` 不能在仓库目录下直接拼；受管范围检查只在
/// 这里统一做一次，不按目录加例外。
fn resolve_cleanup_file(root: &Path, logical: &str) -> Result<PathBuf, AppError> {
    if let Some(artwork_id) = storage::artwork_id_in_relative_path(logical) {
        if let Ok(artwork_root) = storage::artwork_directory(root, artwork_id) {
            return storage::resolve_managed_artwork_path(&artwork_root, artwork_id, logical);
        }
    }
    safe_repository_path(root, logical)
}

/// 清理一个外置作品的受管数据（`external_directory` 条目的唯一执行入口）。
///
/// 只删 §受管条目（作品库含 sidecar，加五个受管目录）：用户放在同一个文件夹里的
/// 其它文件不读、不报、不删。删完之后目录若“空”（忽略系统文件）才移除目录本身，
/// 且用非递归删除——判定之后又冒出来的文件会让删除失败，目录与用户文件都保留。
/// 任何一条受管条目删不掉都返回错误，条目留在队列可重试。
///
/// 动文件之前先核对身份：条目登记的作品 ID 摘要与文件夹里 `artwork.sqlite3` 记录的
/// 身份必须一致。同一路径在另一个仓库里被认领成另一件外置作品时，陈旧条目的路径
/// 仍然对得上，但文件夹里已经是别人的作品库与载荷——这时拒绝，不删一个字节。核对
/// 在作品根锁内进行，认领与导入取同一把锁，因此不存在「核对通过、取锁之前」的窗口。
fn remove_external_artwork_directory(
    root: &Path,
    value: &str,
    expected_identity: Option<&str>,
) -> Result<(), AppError> {
    let directory = Path::new(value);
    if !directory.is_absolute() {
        return Err(AppError::invalid_input(
            keys::errors::cleanup::ENQUEUE_EXTERNAL_DIRECTORY,
        ));
    }
    if storage::is_inside_repository(root, value) {
        return Err(AppError::internal(
            keys::errors::cleanup::REMOVE_EXTERNAL_ARTWORK_DIRECTORY,
        ));
    }
    if !directory.exists() {
        // 读不到目录不等于“已经删干净”：盘可能没插，文件夹也可能被移走，权限变化
        // 同样让 `exists` 为假。按成功出队会丢掉删除意图——盘再挂回来时受管文件仍在，
        // 却再没有清理动作，界面上这一轮还显示删除成功。留队并写下原因，用户处理完
        // 之后仍能从队列里重试。
        return Err(AppError::internal(
            keys::errors::cleanup::remove_external_artwork_directory::EXTERNAL_ARTWORK_FOLDER_UNAVAILABLE,
        )
        .with_param("path", display_path(directory)));
    }
    if !directory.is_dir() {
        return Err(AppError::internal(
            keys::errors::cleanup::remove_external_artwork_directory::EXTERNAL_ARTWORK_FOLDER_NOT_DIRECTORY,
        ));
    }
    // 记录被改成指向另一个仓库时按“整目录清理”执行会连带删掉别人的作品。
    if directory.join(storage::DATABASE_NAME).is_file() {
        return Err(AppError::internal(
            keys::errors::cleanup::remove_external_artwork_directory::EXTERNAL_ARTWORK_FOLDER_IS_REPOSITORY,
        ));
    }
    // 动别人盘上的作品文件前先取作品根锁：另一个仓库正在打开同一作品时宁可
    // 留队，也不能从这里删掉它正读写的载荷。作品行可能已随永久删除消失，
    // 因此按条目里的绝对路径取锁，而不是经作品句柄；这条路径本身要清理的可能
    // 正是上一次只删掉了作品库的残留，所以只按文件夹取锁。
    let _lock = repository_lock::ArtworkLock::acquire_loose(
        directory,
        root,
        "cleanup",
        "cleanup:externalDirectory",
    )
    .map_err(|error| error.into_app_error())?;

    // 身份核对放在锁内：认领与导入同样取这把锁，核对之后再有人把路径换成另一件
    // 作品就必须等我们释放。锁外核对会给「核对通过、取锁之前」留一个窗口，那里
    // 换进来的新内容会被当成已授权的一方删掉。
    verify_external_artwork_identity(directory, expected_identity)?;

    let mut removed = 0_usize;
    let mut failures = Vec::new();
    // 先删受管目录，作品库留到后面单独处理。
    for name in storage::ARTWORK_MANAGED_DIRECTORIES {
        removed += remove_managed_entry(&directory.join(name), &mut failures);
    }
    // 作品库最后删，且只在其它受管条目全部删掉之后：中途失败留队时，下一次重试
    // 还要靠它认出这是哪个作品的数据（身份核对）。sidecar 先于主库，否则删掉主库
    // 却留下 sidecar 的失败会让条目再也核对不了身份。
    let database = directory.join(storage::ARTWORK_DATABASE_NAME);
    let mut database_files = storage::database_files(&database);
    let database_main = database_files.remove(0);
    if failures.is_empty() {
        for path in &database_files {
            removed += remove_managed_entry(path, &mut failures);
        }
    }
    if failures.is_empty() {
        removed += remove_managed_entry(&database_main, &mut failures);
    }
    if let Some(error) = failures.first() {
        return Err(AppError::internal(
            keys::errors::cleanup::remove_external_artwork_directory::EXTERNAL_ARTWORK_CLEANUP_FAILED,
        )
        .with_text_param("error", error)
        .with_param("removed", removed)
        .with_param("failed", failures.len()));
    }
    // 收尾要在释放作品锁之后：锁文件仍被本进程占用时删不掉，目录也就“不是空的”。
    drop(_lock);
    finalize_external_directory(root, directory)
}

/// 核对库外作品目录里作品库的身份与条目登记的身份摘要是否一致。
///
/// 目录里没有作品库时**留队**：没有身份就无法证明这些载荷属于入队那件作品，
/// 删掉可能替另一件作品执行了删除。旧条目（alpha.3 之前入队）没有登记摘要，
/// 没有可核对的对象，按原行为执行并记一条 warn——否则那些陈旧条目会永远删不掉。
fn verify_external_artwork_identity(
    directory: &Path,
    expected_identity: Option<&str>,
) -> Result<(), AppError> {
    let Some(expected) = expected_identity else {
        log::warn!(
            "待清理条目没有登记作品身份，按原行为清理：{}",
            display_path(directory)
        );
        return Ok(());
    };
    let database = directory.join(storage::ARTWORK_DATABASE_NAME);
    // 与离线判据同一处：目录与作品库都在才算可核对；作品库不是普通文件同样拒绝。
    if storage::probe_artwork_root(directory).is_err() {
        // 上一轮已经删掉作品库与其余受管条目、条目却因进程中断留在队列里时，
        // 这里没有任何可删的数据：放行让收尾按“空则移除”处理，不把空目录永远
        // 卡在队列里。还有任一受管条目在就不放行——那时删它就是替未知的作品执行删除。
        if !external_directory_has_managed_entries(directory) {
            return Ok(());
        }
        return Err(AppError::not_found(
            keys::errors::cleanup::VERIFY_EXTERNAL_ARTWORK_IDENTITY,
        ));
    }
    let identity = storage::read_artwork_identity(&database)?;
    let actual = external_directory_identity(&identity);
    if actual.eq_ignore_ascii_case(expected) {
        return Ok(());
    }
    Err(
        AppError::internal(keys::errors::cleanup::verify_external_artwork_identity::EXTERNAL_FOLDER_BELONGS_TO_OTHER_ARTWORK)
            .with_param("identity", identity),
    )
}

/// 目录里是否还有本应用受管的条目（六项加作品库 sidecar）。
///
/// 只用元数据判定，不打开任何文件：身份核对失败时用它区分「已清空、只剩用户文件」
/// 与「仍是某个作品的数据」。
fn external_directory_has_managed_entries(directory: &Path) -> bool {
    let has_managed_entry = storage::managed_artwork_entries()
        .any(|name| fs::symlink_metadata(directory.join(name)).is_ok());
    if has_managed_entry {
        return true;
    }
    storage::database_files(&directory.join(storage::ARTWORK_DATABASE_NAME))
        .iter()
        .any(|path| fs::symlink_metadata(path).is_ok())
}

/// 删除一条受管条目：目录递归删除、文件与链接只删链接本身。不存在的视为已清理。
fn remove_managed_entry(path: &Path, failures: &mut Vec<UiText>) -> usize {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return 0;
    };
    let result = if metadata.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    match result {
        Ok(()) => 1,
        Err(error) => {
            failures.push(
                UiText::keyed(keys::errors::cleanup::REMOVE_MANAGED_ENTRY)
                    .with_param("path", display_path(path))
                    .with_param("error", error),
            );
            0
        }
    }
}

/// 作品锁释放后的目录收尾：只删系统文件与作品锁的运行时文件，目录空才移除。
///
/// 锁仍被本进程持有时 `remove_dir` 必然失败，因此调用方要先释放作品锁再调用它。
/// 释放到收尾之间另一个仓库可能刚好接手这个作品根：这里零等待再取一次锁确认没有
/// 活着的持有者，取不到就保留目录——删掉新持有者的锁库会让两边同时写同一个作品库。
/// 这里按文件夹取锁：走到这一步时作品库已经删掉，正是“只按文件夹判定”的合法场景。
///
/// 已知窗口：确认锁（零等待取得后立即释放）到删运行时文件之间仍有极短空档，另一个
/// 进程可能刚好接手。此时它的锁库是被占用的文件，Windows 上删不掉，`remove_dir`
/// 随非空失败——目录保留、按“仍在被使用”返回，不会破掉互斥；不把删除失败当成
/// 清理失败，重试时再判一次。
pub(crate) fn finalize_external_directory(root: &Path, directory: &Path) -> Result<(), AppError> {
    // 目录已经不存在（例如另一个进程刚删掉它）：视作已收尾，不把“读不到
    // 文件夹”当成清理失败留在队列里。
    if !directory.exists() {
        return Ok(());
    }
    if !storage::directory_is_empty_ignoring_system_files(directory)? {
        return Ok(());
    }
    match repository_lock::ArtworkLock::acquire_loose(
        directory,
        root,
        "cleanup",
        "cleanup:finalize",
    ) {
        Ok(lock) => drop(lock),
        Err(repository_lock::OwnerLockError::ArtworkBusy(_)) => {
            log::info!(
                "作品文件夹仍在被另一个仓库使用，暂不移除：{}",
                display_path(directory)
            );
            return Ok(());
        }
        Err(repository_lock::OwnerLockError::ArtworkOffline(_)) => return Ok(()),
        Err(error) => return Err(error.into_app_error()),
    }
    remove_directory_if_empty(directory)
}

/// 受管条目删完之后的收尾：目录“空”（忽略系统文件）才移除目录本身。
///
/// 判空忽略的系统文件要先删掉，否则非递归删除必然失败；除此之外任何条目都让目录
/// 保留，不算清理失败——那正是用户自己的文件。
fn remove_directory_if_empty(directory: &Path) -> Result<(), AppError> {
    if !storage::directory_is_empty_ignoring_system_files(directory)? {
        return Ok(());
    }
    for name in storage::IGNORED_SYSTEM_FILES {
        let path = directory.join(name);
        if path.is_file() {
            let _ = fs::remove_file(&path);
        }
    }
    // 作品锁库与侧车是本应用的运行时文件：判空时已忽略，收尾时一并删掉，
    // 否则非递归删除必然失败。删不掉（另一个进程刚接手、文件被占用）说明目录
    // 现在不该删：保留目录并返回成功，下一次清理会重新判定，不报成清理失败。
    let mut runtime_files_left = false;
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name
                .to_str()
                .is_some_and(repository_lock::is_artwork_runtime_artifact)
                && fs::remove_file(entry.path()).is_err()
            {
                runtime_files_left = true;
            }
        }
    }
    if runtime_files_left {
        log::info!(
            "作品文件夹的运行时文件仍被占用，暂不移除：{}",
            display_path(directory)
        );
        return Ok(());
    }
    match fs::remove_dir(directory) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            // 判空与删除之间又出现了条目：保留目录，下一次清理会重新判定。
            if !storage::directory_is_empty_ignoring_system_files(directory).unwrap_or(false) {
                return Ok(());
            }
            Err(
                AppError::internal(keys::errors::cleanup::REMOVE_DIRECTORY_IF_EMPTY)
                    .with_param("path", display_path(directory))
                    .with_param("error", error),
            )
        }
    }
}

fn remove_external_file(path: &str, expected_sha256: Option<&str>) -> Result<(), AppError> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(AppError::invalid_input(
            keys::errors::cleanup::REMOVE_EXTERNAL_FILE,
        ));
    }
    if !path.exists() {
        return Ok(());
    }
    if !path.is_file() {
        return Err(AppError::internal(
            keys::errors::cleanup::remove_external_file::EXTERNAL_CLEANUP_PATH_NOT_FILE,
        ));
    }
    let expected = expected_sha256.ok_or_else(|| {
        AppError::internal(
            keys::errors::cleanup::remove_external_file::EXTERNAL_CLEANUP_ENTRY_MISSING_SHA,
        )
    })?;
    let actual = sha256_file(path)?;
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(AppError::conflict(
            keys::errors::cleanup::remove_external_file::EXTERNAL_FILE_CHANGED,
        ));
    }
    fs::remove_file(path).map_err(|error| {
        AppError::internal(keys::errors::cleanup::remove_external_file::DELETE_EXTERNAL_FILE_FAILED)
            .with_param("error", error)
    })
}

fn sha256_file(path: &Path) -> Result<String, AppError> {
    let mut file = File::open(path).map_err(|error| {
        AppError::io(keys::errors::cleanup::SHA256_FILE).with_param("error", error)
    })?;
    crate::digest::sha256_reader_without_cancel(&mut file).map_err(|error| {
        AppError::io(keys::errors::cleanup::SHA256_FILE).with_param("error", error)
    })
}

pub(crate) fn pending_count_with_connection(
    connection: &rusqlite::Connection,
) -> Result<usize, AppError> {
    let count = connection
        .query_row("SELECT COUNT(*) FROM pending_file_cleanup", [], |row| {
            row.get::<_, i64>(0)
        })
        .map_err(storage::database_error)?;
    usize::try_from(count)
        .map_err(|_| AppError::invalid_input(keys::errors::cleanup::PENDING_COUNT_WITH_CONNECTION))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试直接往作品队列入队时补上写前置脏——生产路径由各写入口负责，这里
    /// 只模拟同一件事：定向开库只认标记集合。
    fn mark_for_test(root: &Path, artwork_id: &str) {
        mark_cleanup_dirty(&storage::ArtworkHandle::new(root, artwork_id).unwrap()).unwrap();
    }

    fn enqueue_external(root: &Path, path: &Path, expected_sha256: &str) -> String {
        let mut connection = storage::open_repository(root).unwrap();
        let transaction = connection.transaction().unwrap();
        let id = enqueue_external_file(&transaction, &display_path(path), expected_sha256, "test")
            .unwrap();
        transaction.commit().unwrap();
        id
    }

    #[test]
    fn external_cleanup_requires_the_expected_hash_and_can_retry() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let output = directory.path().join("output.jpg");
        crate::library::initialize(&root).unwrap();
        fs::write(&output, b"original").unwrap();
        let expected = sha256_file(&output).unwrap();
        let id = enqueue_external(&root, &output, &expected);
        fs::write(&output, b"changed").unwrap();

        let failed = run(&root, std::slice::from_ref(&id)).unwrap();
        assert_eq!(failed.failures.len(), 1);
        assert!(output.is_file());
        assert_eq!(failed.pending_count, 1);

        fs::write(&output, b"original").unwrap();
        let retried = run(&root, &[id]).unwrap();
        assert!(retried.failures.is_empty());
        assert!(!output.exists());
        assert_eq!(retried.pending_count, 0);
    }

    #[test]
    fn automatic_replay_never_touches_external_entries() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let output = directory.path().join("output.jpg");
        let stored = root.join("artworks").join("artifact.jpg");
        crate::library::initialize(&root).unwrap();
        fs::create_dir_all(stored.parent().unwrap()).unwrap();
        fs::write(&output, b"original").unwrap();
        fs::write(&stored, b"original").unwrap();
        let external_id = enqueue_external(&root, &output, &sha256_file(&output).unwrap());
        let mut connection = storage::open_repository(&root).unwrap();
        let transaction = connection.transaction().unwrap();
        let repository_id =
            enqueue_repository_file(&transaction, "artworks/artifact.jpg", "test").unwrap();
        transaction.commit().unwrap();
        drop(connection);

        // 空 id 是「重放仓库内条目」：应用启动与设置页「全部重试」都走这条路，
        // 外部条目必须原样留在队列里，只能凭显式 id 删除。
        let report = run(&root, &[]).unwrap();

        assert_eq!(report.cleaned_count, 1);
        assert!(report.failures.is_empty());
        assert!(!stored.exists());
        assert!(output.is_file());
        assert_eq!(report.pending_count, 1);
        let remaining = list_pending(&root).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, external_id);
        assert_ne!(remaining[0].id, repository_id);
        assert_eq!(remaining[0].path_kind, EXTERNAL_FILE);
        assert!(remaining[0].expected_sha256.is_some());

        // 显式 id 才是外部条目的执行入口（用户逐条确认后）。
        let explicit = run(&root, std::slice::from_ref(&external_id)).unwrap();
        assert_eq!(explicit.cleaned_count, 1);
        assert!(!output.exists());
        assert_eq!(explicit.pending_count, 0);
    }

    #[test]
    fn repository_cleanup_rejects_parent_traversal() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let outside = directory.path().join("outside");
        crate::library::initialize(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let mut connection = storage::open_repository(&root).unwrap();
        let transaction = connection.transaction().unwrap();
        let id = enqueue_repository_directory(&transaction, "../outside", "test").unwrap();
        transaction.commit().unwrap();

        let report = run(&root, &[id]).unwrap();

        assert_eq!(report.failures.len(), 1);
        assert!(outside.is_dir());
    }

    #[test]
    fn repository_cleanup_checks_expected_hash_and_can_retry() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let stored = root.join("artworks").join("artifact.jpg");
        crate::library::initialize(&root).unwrap();
        fs::create_dir_all(stored.parent().unwrap()).unwrap();
        fs::write(&stored, b"original").unwrap();
        let expected = sha256_file(&stored).unwrap();
        let mut connection = storage::open_repository(&root).unwrap();
        let transaction = connection.transaction().unwrap();
        let id = enqueue_repository_file_with_hash(
            &transaction,
            "artworks/artifact.jpg",
            &expected,
            "test",
        )
        .unwrap();
        transaction.commit().unwrap();
        fs::write(&stored, b"changed").unwrap();

        let failed = run(&root, std::slice::from_ref(&id)).unwrap();
        assert_eq!(failed.failures.len(), 1);
        assert!(stored.is_file());

        fs::write(&stored, b"original").unwrap();
        let retried = run(&root, &[id]).unwrap();
        assert!(retried.failures.is_empty());
        assert!(!stored.exists());
    }

    #[test]
    fn cleanup_keeps_a_file_that_is_referenced_by_database_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let stored = root.join("artworks").join("artifact.jpg");
        crate::library::initialize(&root).unwrap();
        fs::create_dir_all(stored.parent().unwrap()).unwrap();
        fs::write(&stored, b"artifact").unwrap();
        let expected = sha256_file(&stored).unwrap();
        let mut connection = storage::open_repository(&root).unwrap();
        let transaction = connection.transaction().unwrap();
        let id = enqueue_repository_file_with_hash(
            &transaction,
            "artworks/artifact.jpg",
            &expected,
            "test",
        )
        .unwrap();
        transaction.commit().unwrap();
        connection
            .execute_batch("PRAGMA foreign_keys = OFF;
                INSERT INTO final_artifacts
                  (id, branch_id, history_id, source_path, source_sha256, media_type, byte_size, created_ms)
                VALUES ('artifact', 'branch', 'history', 'artworks/artifact.jpg',
                        '0000000000000000000000000000000000000000000000000000000000000000',
                        'image/jpeg', 8, 0);")
            .unwrap();

        let report = run(&root, std::slice::from_ref(&id)).unwrap();
        assert_eq!(report.failures.len(), 1);
        assert!(stored.is_file());
        assert_eq!(report.pending_count, 1);
    }

    #[test]
    fn list_pending_reports_queue_state_and_last_failure() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let stored = root.join("artworks").join("kept.bin");
        crate::library::initialize(&root).unwrap();
        fs::create_dir_all(stored.parent().unwrap()).unwrap();
        fs::write(&stored, b"kept").unwrap();
        let expected = sha256_file(&stored).unwrap();
        let (kept_id, removed_id) = {
            let mut connection = storage::open_repository(&root).unwrap();
            let transaction = connection.transaction().unwrap();
            let kept = enqueue_repository_file_with_hash(
                &transaction,
                "artworks/kept.bin",
                &expected,
                "history_commit_release",
            )
            .unwrap();
            let removed =
                enqueue_repository_file(&transaction, "artworks/gone.bin", "pin_board_finalize")
                    .unwrap();
            transaction.commit().unwrap();
            (kept, removed)
        };
        insert_history_node(&root, "artworks/kept.bin");

        // 一条仍被引用（重放失败并记录 last_error），一条已不存在（重放成功删除）。
        let report = run(&root, &[]).unwrap();
        assert_eq!(report.cleaned_count, 1);
        assert_eq!(report.failures.len(), 1);

        let pending = list_pending(&root).unwrap();
        assert_eq!(pending.len(), 1);
        let entry = &pending[0];
        assert_eq!(entry.id, kept_id);
        assert_ne!(entry.id, removed_id);
        assert_eq!(entry.path, "artworks/kept.bin");
        assert_eq!(entry.path_kind, REPOSITORY_FILE);
        assert_eq!(entry.reason, "history_commit_release");
        assert!(entry.created_ms > 0);
        assert!(entry.last_attempt_ms.is_some());
        assert!(entry
            .last_error
            .as_ref()
            .unwrap()
            .contains_key(crate::i18n::keys::errors::cleanup::RUN_SCOPE));
    }

    #[test]
    fn committed_cleanup_intent_recovers_after_restart_before_deletion() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let stored = root.join("artworks").join("orphan.bin");
        crate::library::initialize(&root).unwrap();
        fs::create_dir_all(stored.parent().unwrap()).unwrap();
        fs::write(&stored, b"orphan").unwrap();
        let expected = sha256_file(&stored).unwrap();
        let id = {
            let mut connection = storage::open_repository(&root).unwrap();
            let transaction = connection.transaction().unwrap();
            let id = enqueue_repository_file_with_hash(
                &transaction,
                "artworks/orphan.bin",
                &expected,
                "crash-window-before-delete",
            )
            .unwrap();
            transaction.commit().unwrap();
            id
        };

        let report = run(&root, &[]).unwrap();

        assert_eq!(report.cleaned_count, 1);
        assert_eq!(report.pending_count, 0);
        assert!(!stored.exists());
        assert!(!id.is_empty());
    }

    #[test]
    fn cleanup_replay_is_idempotent_after_deletion_before_intent_removal() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let stored = root.join("artworks").join("already-removed.bin");
        crate::library::initialize(&root).unwrap();
        fs::create_dir_all(stored.parent().unwrap()).unwrap();
        fs::write(&stored, b"orphan").unwrap();
        let expected = sha256_file(&stored).unwrap();
        let id = {
            let mut connection = storage::open_repository(&root).unwrap();
            let transaction = connection.transaction().unwrap();
            let id = enqueue_repository_file_with_hash(
                &transaction,
                "artworks/already-removed.bin",
                &expected,
                "crash-window-after-delete",
            )
            .unwrap();
            transaction.commit().unwrap();
            id
        };
        fs::remove_file(&stored).unwrap();

        let report = run(&root, &[id]).unwrap();

        assert_eq!(report.cleaned_count, 1);
        assert_eq!(report.pending_count, 0);
        assert!(report.failures.is_empty());
    }

    fn pending_count(root: &Path) -> i64 {
        storage::open_repository(root)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM pending_file_cleanup", [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn insert_history_node(root: &Path, snapshot_path: &str) {
        storage::open_repository(root)
            .unwrap()
            .execute_batch(&format!(
                "PRAGMA foreign_keys = OFF;
                 INSERT INTO history_nodes
                   (id, artwork_id, created_on_branch_id, parent_id, title, note, commit_kind,
                    created_ms, logical_size, chunk_file_size, sha256, chunk_count, snapshot_path)
                 VALUES ('node', 'artwork', 'branch', NULL, 'node', '', 'manual', 0, 1, 1,
                         '0000000000000000000000000000000000000000000000000000000000000000', 1,
                         '{snapshot_path}');"
            ))
            .unwrap();
    }

    #[test]
    fn released_repository_files_skip_still_referenced_paths() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let artworks = root.join("artworks");
        fs::create_dir_all(&artworks).unwrap();
        fs::write(artworks.join("kept.lbc"), b"kept").unwrap();
        fs::write(artworks.join("released.lbc"), b"released").unwrap();
        insert_history_node(&root, "artworks/kept.lbc");

        let ids = {
            let mut connection = storage::open_repository(&root).unwrap();
            let transaction = connection.transaction().unwrap();
            let ids = enqueue_released_repository_files(
                &transaction,
                &[
                    "artworks/kept.lbc".to_owned(),
                    "artworks/released.lbc".to_owned(),
                ],
                "test",
            )
            .unwrap();
            transaction.commit().unwrap();
            ids
        };

        // 仍被历史节点引用的路径不入队，只有已无引用的文件进入队列。
        assert_eq!(ids.len(), 1);
        let report = run(&root, &ids).unwrap();
        assert!(report.failures.is_empty());
        assert!(artworks.join("kept.lbc").is_file());
        assert!(!artworks.join("released.lbc").exists());
    }

    #[test]
    fn released_file_stays_queued_while_referenced_and_can_retry() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let stored = root.join("artworks").join("released.lbc");
        fs::create_dir_all(stored.parent().unwrap()).unwrap();
        fs::write(&stored, b"released").unwrap();
        let ids = {
            let mut connection = storage::open_repository(&root).unwrap();
            let transaction = connection.transaction().unwrap();
            let ids = enqueue_released_repository_files(
                &transaction,
                &["artworks/released.lbc".to_owned()],
                "test",
            )
            .unwrap();
            transaction.commit().unwrap();
            ids
        };
        assert_eq!(ids.len(), 1);
        insert_history_node(&root, "artworks/released.lbc");

        // 重放被引用检查拒绝：条目留在队列可重试，文件保留。
        replay(&root, &ids);
        assert_eq!(pending_count(&root), 1);
        assert!(stored.is_file());

        // 引用消失后同一批 id 再次重放即删除并清空队列。
        storage::open_repository(&root)
            .unwrap()
            .execute("DELETE FROM history_nodes WHERE id = 'node'", [])
            .unwrap();
        replay(&root, &ids);
        assert_eq!(pending_count(&root), 0);
        assert!(!stored.exists());
    }

    /// 把文件的修改时间回拨 1 小时，使其越过扫描宽限期。
    fn age_file(path: &Path) {
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3_600);
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    /// 目录无法用 `OpenOptions` 打开改时间，单测用 `filetime` 拨回宽限期之前。
    fn age_directory(path: &Path) {
        let old = filetime::FileTime::from_system_time(
            std::time::SystemTime::now() - std::time::Duration::from_secs(3_600),
        );
        filetime::set_file_mtime(path, old).unwrap();
    }

    fn new_artwork_directory(root: &Path) -> PathBuf {
        root.join("artworks").join(storage::new_id())
    }

    #[test]
    fn scan_reports_unreferenced_history_files_and_keeps_referenced_ones() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let artwork = new_artwork_directory(&root);
        let snapshots = artwork.join("snapshots");
        let deltas = artwork.join("deltas");
        fs::create_dir_all(&snapshots).unwrap();
        fs::create_dir_all(&deltas).unwrap();

        let orphan_snapshot = snapshots.join(format!("{}.lbc", storage::new_id()));
        let orphan_delta = deltas.join(format!(
            "{}-to-{}.lbd",
            storage::new_id(),
            storage::new_id()
        ));
        let referenced = snapshots.join(format!("{}.lbc", storage::new_id()));
        let unmatched = snapshots.join("notes.txt");
        for path in [&orphan_snapshot, &orphan_delta, &referenced, &unmatched] {
            fs::write(path, b"payload").unwrap();
            age_file(path);
        }
        insert_history_node(&root, &storage::relative_path(&root, &referenced).unwrap());

        let candidates = scan_unreferenced(&root, || false, |_, _| {}).unwrap();
        let paths = candidates
            .iter()
            .map(|candidate| candidate.path.clone())
            .collect::<Vec<_>>();

        // 只报告孤儿 snapshot 与孤儿 delta：被引用的保留、命名不匹配的不报告。
        assert_eq!(candidates.len(), 2);
        assert!(paths.contains(&storage::relative_path(&root, &orphan_snapshot).unwrap()));
        assert!(paths.contains(&storage::relative_path(&root, &orphan_delta).unwrap()));
        assert!(!paths.contains(&storage::relative_path(&root, &referenced).unwrap()));
        assert!(!paths.iter().any(|path| path.ends_with("notes.txt")));
    }

    #[test]
    fn scan_skips_files_within_the_grace_period() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let snapshots = new_artwork_directory(&root).join("snapshots");
        fs::create_dir_all(&snapshots).unwrap();
        // 刚写入的文件修改时间落在宽限期内，可能仍属于进行中的提交/精简。
        let fresh = snapshots.join(format!("{}.lbc", storage::new_id()));
        fs::write(&fresh, b"fresh").unwrap();

        assert!(scan_unreferenced(&root, || false, |_, _| {})
            .unwrap()
            .is_empty());
    }

    /// 备份/恢复崩溃后留在作品 `temp/` 的 `.tmp*` 残骸没有任何引用，必须由扫描
    /// 报告出来，否则用户既看不到也收不回来。
    #[test]
    fn scan_reports_crash_residue_in_the_artwork_temp_directory() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let temp = new_artwork_directory(&root).join("temp");
        fs::create_dir_all(&temp).unwrap();
        let residue = temp.join(".tmpd0BGy8");
        fs::write(&residue, b"scratch").unwrap();
        age_file(&residue);

        let candidates = scan_unreferenced(&root, || false, |_, _| {}).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(
            candidates[0].path,
            storage::relative_path(&root, &residue).unwrap()
        );
        assert_eq!(
            candidates[0].reason,
            UiText::keyed(keys::errors::cleanup::candidates::INTERRUPTED_TEMP_FILE)
        );
        assert_eq!(candidates[0].byte_size, 7);
    }

    /// 仓库 `temp/` 清扫只回收超期的预览会话目录与 `.tmp*` 暂存文件：当前会话、
    /// 宽限期内、命名不符与手工放置的条目一律保留。
    #[test]
    fn sweep_removes_expired_temp_entries_and_keeps_active_or_foreign_ones() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let temp = root.join("temp");
        fs::create_dir_all(&temp).unwrap();

        let active_session = storage::new_id();
        let expired_session = temp.join(format!("authenticity-preview-{}", storage::new_id()));
        let active_directory = temp.join(format!("authenticity-preview-{active_session}"));
        let fresh_session = temp.join(format!("authenticity-preview-{}", storage::new_id()));
        let foreign_directory = temp.join("authenticity-preview-not-a-uuid");
        for path in [
            &expired_session,
            &active_directory,
            &fresh_session,
            &foreign_directory,
        ] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("token.jpg"), b"jpeg").unwrap();
        }
        age_directory(&expired_session);
        age_directory(&active_directory);
        age_directory(&foreign_directory);

        let expired_scratch = temp.join(".tmpd0BGy8");
        let fresh_scratch = temp.join(".tmpAbC123");
        let unrelated = temp.join("notes.txt");
        for path in [&expired_scratch, &fresh_scratch, &unrelated] {
            fs::write(path, b"scratch").unwrap();
        }
        age_file(&expired_scratch);
        age_file(&unrelated);

        let sweep =
            sweep_repository_temp_at(&root, Some(&active_session), storage::now_ms().unwrap());
        assert_eq!(sweep.reclaimed, 2);
        assert_eq!(sweep.failed, 0);
        assert!(!expired_session.exists());
        assert!(!expired_scratch.exists());
        // 当前会话、宽限期内、命名不符与手工放置的条目全部保留。
        assert!(active_directory.exists());
        assert!(fresh_session.exists());
        assert!(foreign_directory.exists());
        assert!(fresh_scratch.exists());
        assert!(unrelated.exists());

        // 没有 temp 目录时按空处理，不报错。
        let other_root = directory.path().join("other");
        let empty = sweep_repository_temp_at(&other_root, None, storage::now_ms().unwrap());
        assert_eq!(empty.reclaimed, 0);
        assert_eq!(empty.failed, 0);
    }

    /// 作品级 `temp/` 清扫只回收多个作品目录中宽限期外的 `.tmp*` 普通文件：
    /// 宽限期内、其它命名、同名目录与符号链接一律保留；缺失 `temp/` 按空处理。
    #[test]
    fn sweep_artwork_temp_removes_expired_scratch_files_across_artworks() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let first_artwork = new_artwork_directory(&root);
        let second_artwork = new_artwork_directory(&root);
        let untouched_artwork = new_artwork_directory(&root);
        let first_temp = first_artwork.join("temp");
        let second_temp = second_artwork.join("temp");
        fs::create_dir_all(&first_temp).unwrap();
        fs::create_dir_all(&second_temp).unwrap();
        // 作品目录存在但没有 `temp/`：按空处理，不报错。
        fs::create_dir_all(&untouched_artwork).unwrap();

        let expired = first_temp.join(".tmpd0BGy8");
        let fresh = first_temp.join(".tmpAbC123");
        let unrelated = first_temp.join("notes.txt");
        let scratch_directory = first_temp.join(".tmpdirectory");
        let expired_second = second_temp.join(".tmp42");
        for path in [&expired, &fresh, &unrelated, &expired_second] {
            fs::write(path, b"scratch").unwrap();
        }
        fs::create_dir_all(&scratch_directory).unwrap();
        age_file(&expired);
        age_file(&unrelated);
        age_file(&expired_second);

        // 指向目录外文件的符号链接名字符合 `.tmp*`，但不是普通文件，必须保留。
        // 造不出文件符号链接的平台（Windows 需开发者模式或管理员权限）跳过这半条用例。
        let symlink_target = directory.path().join("target.bin");
        let symlink_path = first_temp.join(".tmplink");
        fs::write(&symlink_target, b"target").unwrap();
        let symlink =
            crate::platform::test_support::symlink_to_file(&symlink_target, &symlink_path)
                .ok()
                .map(|()| symlink_path);

        let sweep = sweep_artwork_temp_at(&root, storage::now_ms().unwrap());
        assert_eq!(sweep.reclaimed, 2);
        assert_eq!(sweep.failed, 0);
        assert!(!expired.exists());
        assert!(!expired_second.exists());
        assert!(fresh.exists());
        assert!(unrelated.exists());
        assert!(scratch_directory.is_dir());
        // 链接本身（造得出来的平台）与目录外的目标文件都要原样保留。
        if let Some(link) = &symlink {
            assert!(fs::symlink_metadata(link).unwrap().is_symlink());
        }
        assert!(symlink_target.exists());

        // 缺失作品目录同样按空处理。
        let missing_root = directory.path().join("missing");
        let empty = sweep_artwork_temp_at(&missing_root, storage::now_ms().unwrap());
        assert_eq!(empty.reclaimed, 0);
        assert_eq!(empty.failed, 0);
    }

    /// 删除失败只计数并写日志，不阻断调用方。Windows 上用独占共享模式打开
    /// 文件，让 `remove_file` 以共享冲突失败；造不出该失败的平台跳过。
    #[test]
    fn sweep_artwork_temp_counts_deletion_failures() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let temp = new_artwork_directory(&root).join("temp");
        fs::create_dir_all(&temp).unwrap();
        let residue = temp.join(".tmpLocked");
        fs::write(&residue, b"scratch").unwrap();
        age_file(&residue);
        let handle = match crate::platform::test_support::open_blocking_deletion(&residue) {
            Ok(handle) => handle,
            Err(error) if error.kind() == std::io::ErrorKind::Unsupported => return,
            Err(error) => panic!("独占打开 {} 失败：{error}", residue.display()),
        };

        let sweep = sweep_artwork_temp_at(&root, storage::now_ms().unwrap());

        assert_eq!(sweep.reclaimed, 0);
        assert_eq!(sweep.failed, 1);
        assert!(residue.exists());
        drop(handle);
    }

    #[test]
    fn confirmed_cleanup_removes_candidates_idempotently() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let snapshots = new_artwork_directory(&root).join("snapshots");
        fs::create_dir_all(&snapshots).unwrap();
        let orphan = snapshots.join(format!("{}.lbc", storage::new_id()));
        fs::write(&orphan, b"orphan").unwrap();
        age_file(&orphan);

        let candidates = scan_unreferenced(&root, || false, |_, _| {}).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].byte_size, 6);
        let paths = candidates
            .iter()
            .map(|candidate| candidate.path.clone())
            .collect::<Vec<_>>();

        let report = cleanup_unreferenced(&root, &paths).unwrap();
        assert!(report.failures.is_empty());
        assert_eq!(report.cleaned_count, 1);
        assert_eq!(report.pending_count, 0);
        assert!(!orphan.exists());

        // 幂等：再次确认清理不报错、不再删除、队列仍为空。
        let second = cleanup_unreferenced(&root, &paths).unwrap();
        assert!(second.failures.is_empty());
        assert_eq!(second.cleaned_count, 0);
        assert_eq!(second.pending_count, 0);

        // 再次扫描不再有候选。
        assert!(scan_unreferenced(&root, || false, |_, _| {})
            .unwrap()
            .is_empty());
    }

    /// 造一条画板位图条目（`pin_board_items` + `pin_board_bitmaps`），供画板
    /// DDS 引用检查使用。
    fn insert_pin_board_image(root: &Path, artwork_id: &str, board_id: i64, item_id: i64) {
        storage::open_repository(root)
            .unwrap()
            .execute_batch(&format!(
                "PRAGMA foreign_keys = OFF;
                 INSERT INTO pin_boards
                   (id, artwork_id, name, sort_order, now_step, max_step, revision,
                    created_ms, updated_ms)
                 VALUES ({board_id}, '{artwork_id}', 'board', 0, 0, 0, '{}', 0, 0);
                 INSERT INTO pin_board_items (id, board_id, kind, created_ms)
                 VALUES ({item_id}, {board_id}, 0, 0);
                 INSERT INTO pin_board_bitmaps (item_id, file_path, width, height)
                 VALUES ({item_id}, '{item_id}.dds', 4, 4);",
                "0".repeat(64)
            ))
            .unwrap();
    }

    #[test]
    fn scan_reports_orphan_board_dds_and_keeps_referenced_ones() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let artwork_id = storage::new_id();
        let board_id = 7_i64;
        let board = root
            .join("artworks")
            .join(&artwork_id)
            .join("boards")
            .join(board_id.to_string());
        fs::create_dir_all(&board).unwrap();

        let referenced = board.join("3.dds");
        let orphan = board.join("9.dds");
        for path in [&referenced, &orphan] {
            fs::write(path, b"payload").unwrap();
            age_file(path);
        }
        insert_pin_board_image(&root, &artwork_id, board_id, 3);

        let candidates = scan_unreferenced(&root, || false, |_, _| {}).unwrap();
        let paths = candidates
            .iter()
            .map(|candidate| candidate.path.clone())
            .collect::<Vec<_>>();

        // 只有无记录的 DDS 被报告；仍被 pin_board_bitmaps 引用的保留。
        assert_eq!(candidates.len(), 1);
        assert!(paths.contains(&storage::relative_path(&root, &orphan).unwrap()));
        assert!(!paths.contains(&storage::relative_path(&root, &referenced).unwrap()));

        // 确认清理删除孤儿、保留被引用文件。
        let report = cleanup_unreferenced(&root, &paths).unwrap();
        assert!(report.failures.is_empty());
        assert_eq!(report.cleaned_count, 1);
        assert!(!orphan.exists());
        assert!(referenced.is_file());
    }

    /// 造一个能过 `verify`（`library::open_existing` 会逐个校验 UUID、外键与仓库
    /// 相对路径）的已发布分支：作品、分支、历史节点、成品记录都有真实 id。
    /// 返回 `(成品目录, 被引用成品的仓库相对路径)`。
    fn seed_published_artifact(root: &Path) -> (PathBuf, String) {
        crate::library::initialize(root).unwrap();
        let created =
            crate::library::create_artwork(root, None, "Artwork", "Main", Path::new(""), false)
                .unwrap();
        let history_id = storage::new_id();
        let artifact_id = storage::new_id();
        let zeros = "0".repeat(64);
        let artifact_directory = root
            .join("artworks")
            .join(&created.artwork_id)
            .join("artifacts")
            .join(&created.branch_id);
        fs::create_dir_all(&artifact_directory).unwrap();
        let referenced = artifact_directory.join("final.png");
        fs::write(&referenced, b"final").unwrap();
        let referenced_relative = storage::relative_path(root, &referenced).unwrap();
        storage::open_repository(root)
            .unwrap()
            .execute_batch(&format!(
                "INSERT INTO history_nodes
                   (id, artwork_id, created_on_branch_id, parent_id, title, note, commit_kind,
                    is_checkpoint, created_ms, logical_size, chunk_file_size, sha256, chunk_count,
                    snapshot_path)
                 VALUES ('{history_id}', '{artwork}', '{branch}', NULL, 'node', '', 'manual',
                         1, 0, 1, 1, '{zeros}', 1,
                         'artworks/{artwork}/snapshots/{history_id}.lbc');
                 INSERT INTO final_artifacts
                   (id, branch_id, history_id, source_path, source_sha256, media_type,
                    byte_size, created_ms)
                 VALUES ('{artifact_id}', '{branch}', '{history_id}', '{referenced_relative}',
                         '{zeros}', 'image/png', 5, 0);
                 UPDATE branches SET head_history_id = '{history_id}' WHERE id = '{branch}';",
                artwork = created.artwork_id,
                branch = created.branch_id,
            ))
            .unwrap();
        (artifact_directory, referenced_relative)
    }

    /// 取消发布时因内容被替换而留在仓库里的成品副本与认证副本必须能被垃圾扫描发现：
    /// 它们的记录已被删除，只剩文件占着磁盘，没有别的入口能清理。
    #[test]
    fn scan_reports_retained_artifact_and_certification_copies() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let (artifact_directory, referenced_relative) = seed_published_artifact(&root);
        let referenced = storage::resolve_path(&root, &referenced_relative).unwrap();
        let certifications = artifact_directory.join("certifications");
        fs::create_dir_all(&certifications).unwrap();
        let retained_artifact = artifact_directory.join("replaced.png");
        let retained_certification = certifications.join("record.jpg");
        let still_writing = artifact_directory.join("publishing.png");
        for path in [&retained_artifact, &retained_certification, &still_writing] {
            fs::write(path, b"payload").unwrap();
        }
        age_file(&retained_artifact);
        age_file(&retained_certification);

        let candidates = scan_unreferenced(&root, || false, |_, _| {}).unwrap();
        let mut reported = candidates
            .iter()
            .map(|candidate| (candidate.path.clone(), candidate.reason.clone()))
            .collect::<Vec<_>>();
        reported.sort_by_key(|(path, reason)| (path.clone(), reason.to_string()));
        // 只有不被记录引用的副本进候选；宽限期内的副本可能仍在写入，不报告。
        assert_eq!(
            reported,
            vec![
                (
                    storage::relative_path(&root, &retained_certification).unwrap(),
                    UiText::keyed(
                        keys::errors::cleanup::candidates::CERTIFICATION_COPY_UNREFERENCED
                    ),
                ),
                (
                    storage::relative_path(&root, &retained_artifact).unwrap(),
                    UiText::keyed(keys::errors::cleanup::candidates::FINAL_ARTIFACT_UNREFERENCED),
                ),
            ]
        );
        assert!(!reported
            .iter()
            .any(|(path, _)| path == &storage::relative_path(&root, &still_writing).unwrap()));

        let paths = candidates
            .iter()
            .map(|candidate| candidate.path.clone())
            .collect::<Vec<_>>();
        let report = cleanup_unreferenced(&root, &paths).unwrap();
        assert!(report.failures.is_empty());
        assert_eq!(report.cleaned_count, 2);
        assert_eq!(report.pending_count, 0);
        assert!(!retained_artifact.exists());
        assert!(!retained_certification.exists());
        // 被引用的成品与仍在写入的副本都保留，清理后仓库仍通过完整性校验。
        assert!(referenced.is_file());
        assert!(still_writing.is_file());
        crate::library::open_existing(&root).unwrap();
    }

    fn enqueue_missing_files(root: &Path, count: usize) {
        let mut connection = storage::open_repository(root).unwrap();
        let transaction = connection.transaction().unwrap();
        for index in 0..count {
            enqueue_repository_file(
                &transaction,
                &format!("artworks/missing-{index}.lbc"),
                "test",
            )
            .unwrap();
        }
        transaction.commit().unwrap();
    }

    #[test]
    fn cleanup_processes_large_queues_in_batches() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        enqueue_missing_files(&root, 1100);

        let report = run(&root, &[]).unwrap();

        assert_eq!(report.cleaned_count, 1100);
        assert_eq!(report.pending_count, 0);
        assert!(report.failures.is_empty());
    }

    #[test]
    fn cancelled_cleanup_commits_processed_batches_and_keeps_the_rest() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        enqueue_missing_files(&root, 1100);
        let checks = Arc::new(AtomicUsize::new(0));
        let cancel = CancelToken::with_source({
            let checks = checks.clone();
            move || checks.fetch_add(1, Ordering::SeqCst) >= 600
        });

        let error = run_cancellable(&root, &[], &cancel).unwrap_err();

        assert!(
            error.contains_key(crate::i18n::keys::errors::cleanup::RUN_INTERNAL),
            "{error}"
        );
        // 第一批 512 条与第二批已处理的 88 条提交，其余留在队列可幂等重试。
        assert_eq!(list_pending(&root).unwrap().len(), 500);
    }

    #[test]
    fn cleanup_keeps_a_directory_with_a_referenced_file() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let shared = root.join("artworks").join("shared");
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("snapshot.lbc"), b"payload").unwrap();
        insert_history_node(&root, "artworks/shared/snapshot.lbc");
        let id = {
            let mut connection = storage::open_repository(&root).unwrap();
            let transaction = connection.transaction().unwrap();
            let id = enqueue_repository_directory(&transaction, "artworks/shared", "test").unwrap();
            transaction.commit().unwrap();
            id
        };

        let report = run(&root, &[id]).unwrap();

        assert_eq!(report.failures.len(), 1);
        assert!(
            report.failures[0]
                .error
                .contains_key(crate::i18n::keys::errors::cleanup::RUN_SCOPE),
            "{report:?}"
        );
        assert!(shared.is_dir());
        assert_eq!(report.pending_count, 1);
    }

    #[test]
    fn explicit_external_cleanup_keeps_a_path_referenced_by_a_certification_record() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let output = directory.path().join("output.jpg");
        crate::library::initialize(&root).unwrap();
        fs::write(&output, b"original").unwrap();
        let expected = sha256_file(&output).unwrap();
        let id = enqueue_external(&root, &output, &expected);
        {
            let connection = storage::open_repository(&root).unwrap();
            connection
                .execute_batch("PRAGMA foreign_keys = OFF;")
                .unwrap();
            connection
                .execute(
                    "INSERT INTO certification_records
                       (id, final_artifact_id, branch_id, history_id, watermark_id,
                        trustmark_enabled, output_path, stored_path, output_sha256,
                        output_bytes, title, creator, rights_statement,
                        authentication_content, regions_json, created_ms)
                     VALUES ('record', 'artifact', 'branch', 'history', NULL, 0, ?1,
                             'artworks/stored.jpg', ?2, 8, 't', 'c', 'r', 'a', '[]', 0)",
                    params![display_path(&output), expected],
                )
                .unwrap();
        }

        let report = run(&root, &[id]).unwrap();

        assert_eq!(report.failures.len(), 1);
        assert!(
            report.failures[0]
                .error
                .contains_key(crate::i18n::keys::errors::cleanup::RUN_SCOPE),
            "{report:?}"
        );
        assert!(output.is_file());
        assert_eq!(report.pending_count, 1);
    }

    /// 检查点父节点名下的边以空路径登记；删除或精简这类节点时，空路径不能变成
    /// 一条「待清理路径为空」的错误。
    #[test]
    fn released_files_skip_empty_paths() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();
        let mut connection = storage::open_repository(&root).unwrap();
        let transaction = connection.transaction().unwrap();
        let ids =
            enqueue_released_repository_files(&transaction, &[String::new(), "   ".into()], "test")
                .unwrap();
        transaction.commit().unwrap();
        assert!(ids.is_empty());
    }

    const SCAN_ROOT_ID: &str = "11111111-1111-4111-8111-111111111111";
    const SCAN_CHILD_ID: &str = "22222222-2222-4222-8222-222222222222";

    /// 造一条两节点的历史：根节点的 snapshot 是否永久保留由 `checkpoint` 决定，
    /// 子节点始终带一条边增量——模拟检查点建立之前就写好增量的旧仓库。
    fn history_scan_repository(checkpoint: bool) -> (tempfile::TempDir, PathBuf, String, String) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let source = directory.path().join("artwork.psd");
        fs::write(&source, b"artwork").unwrap();
        crate::library::initialize(&root).unwrap();
        let artwork =
            crate::library::create_artwork(&root, None, "Artwork", "Main", &source, false).unwrap();
        let handle = crate::storage::ArtworkHandle::new(&root, &artwork.artwork_id).unwrap();
        let artwork_directory = root.join("artworks").join(&artwork.artwork_id);
        fs::create_dir_all(artwork_directory.join("snapshots")).unwrap();
        fs::create_dir_all(artwork_directory.join("deltas")).unwrap();

        let base = format!("artworks/{}", artwork.artwork_id);
        let root_snapshot = format!("{base}/snapshots/{SCAN_ROOT_ID}.lbc");
        let child_snapshot = format!("{base}/snapshots/{SCAN_CHILD_ID}.lbc");
        let delta = format!("{base}/deltas/{SCAN_CHILD_ID}-to-{SCAN_ROOT_ID}.lbd");
        for relative in [&root_snapshot, &child_snapshot, &delta] {
            fs::write(root.join(relative), b"payload").unwrap();
        }
        let commit_node = |id: &str, parent: Option<&str>, snapshot: &str, delta: Option<&str>| {
            crate::history::commit(
                &handle,
                crate::history::HistoryCommit {
                    id,
                    branch_id: &artwork.branch_id,
                    parent_id: parent,
                    title: id,
                    note: "",
                    commit_kind: "manual",
                    created_ms: 1,
                    logical_size: 7,
                    chunk_file_size: 7,
                    sha256: &format!("{:064X}", 1),
                    chunk_count: 1,
                    snapshot_path: snapshot,
                    delta_path: delta,
                    delta_size: delta.map(|_| 7),
                    source_baseline: None,
                    thumbnail: None,
                    thumbnail_version: None,
                },
            )
            .unwrap()
        };
        commit_node(SCAN_ROOT_ID, None, &root_snapshot, None);
        if checkpoint {
            crate::history::mark_checkpoint(&handle, SCAN_ROOT_ID).unwrap();
        }
        let cleanup_ids = commit_node(
            SCAN_CHILD_ID,
            Some(SCAN_ROOT_ID),
            &child_snapshot,
            Some(&delta),
        );
        replay(&root, &cleanup_ids);

        // 扫描有 30 分钟宽限期：把文件时间回拨到宽限期之外。
        let two_hours_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        for relative in [&root_snapshot, &child_snapshot, &delta] {
            let path = root.join(relative);
            if path.is_file() {
                fs::File::options()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_modified(two_hours_ago)
                    .unwrap();
            }
        }
        (directory, root, delta, artwork.artwork_id)
    }

    /// 检查点已持有 snapshot 时，子边增量没有任何读取路径，垃圾扫描必须报出来；
    /// 父节点没有 snapshot 时同一份增量仍是唯一表示，扫描不得报告。
    #[test]
    fn scan_reports_a_checkpoint_delta_and_keeps_a_live_one() {
        let (_live_directory, live_root, live_delta, _live_artwork_id) =
            history_scan_repository(false);
        let live = scan_unreferenced(&live_root, || false, |_, _| {}).unwrap();
        assert!(live.is_empty(), "仍在使用的增量不应被报告：{live:?}");
        assert!(live_root.join(&live_delta).is_file());

        let (_directory, root, delta, artwork_id) = history_scan_repository(true);
        let candidates = scan_unreferenced(&root, || false, |_, _| {}).unwrap();
        assert_eq!(candidates.len(), 1, "{candidates:?}");
        assert_eq!(candidates[0].path, delta);
        assert_eq!(
            candidates[0].reason,
            UiText::keyed(keys::errors::cleanup::redundant::CHECKPOINT_SNAPSHOT_EDGE_DELTA)
        );

        // 确认清理：文件删除的同时边上的记录必须清空，否则会留下指向已删文件的
        // 悬空引用，取消检查点时会误判「增量仍然可用」。
        let report = cleanup_unreferenced(&root, std::slice::from_ref(&delta)).unwrap();
        assert_eq!(report.cleaned_count, 1, "{report:?}");
        assert!(!root.join(&delta).exists());
        let edge: (String, i64) = storage::open_repository(&root)
            .unwrap()
            .query_row(
                "SELECT delta_path, delta_size FROM history_edges WHERE child_history_id = ?1",
                [SCAN_CHILD_ID],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(edge, (String::new(), 0));
        let plan = crate::history::plan_checkpoint_release(
            &crate::storage::ArtworkHandle::new(&root, &artwork_id).unwrap(),
            SCAN_ROOT_ID,
        )
        .unwrap()
        .expect("仍是检查点");
        assert!(plan.existing_delta.is_none(), "清理后必须按需重建增量");
    }

    #[test]
    fn split_queues_are_aggregated_with_artwork_titles() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let mut connection = fixture.artwork_connection(&fixture.artwork_id);
        let transaction = connection.transaction().unwrap();
        enqueue_repository_file(
            &transaction,
            &format!("artworks/{}/snapshots/orphan.lbc", fixture.artwork_id),
            "history_branch_deletion",
        )
        .unwrap();
        transaction.commit().unwrap();
        mark_for_test(&fixture.root, &fixture.artwork_id);

        let entries = list_pending(&fixture.root).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].artwork_title.as_deref(), Some("Artwork"));
    }

    #[test]
    fn split_artwork_queue_entries_are_deleted_from_the_artwork_database() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let relative = format!("artworks/{}/snapshots/orphan.lbc", fixture.artwork_id);
        let path = storage::resolve_path(&fixture.root, &relative).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"orphan").unwrap();

        let mut connection = fixture.artwork_connection(&fixture.artwork_id);
        let transaction = connection.transaction().unwrap();
        let id =
            enqueue_repository_file(&transaction, &relative, "history_branch_deletion").unwrap();
        transaction.commit().unwrap();
        mark_for_test(&fixture.root, &fixture.artwork_id);

        let report = run(&fixture.root, &[id]).unwrap();
        assert_eq!(report.cleaned_count, 1);
        assert!(!path.exists());
        let remaining: i64 = fixture
            .artwork_connection(&fixture.artwork_id)
            .query_row("SELECT COUNT(*) FROM pending_file_cleanup", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(remaining, 0);
    }

    /// 作品队列的目录条目是画板目录：执行端要按作品根删掉整个目录，而不是像
    /// 以前那样一律判成无效、把条目永久留在队列里。
    #[test]
    fn split_artwork_directory_entries_remove_the_board_directory() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let relative = format!("artworks/{}/boards/7", fixture.artwork_id);
        let path = storage::resolve_path(&fixture.root, &relative).unwrap();
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("1.dds"), b"dds").unwrap();

        let mut connection = fixture.artwork_connection(&fixture.artwork_id);
        let transaction = connection.transaction().unwrap();
        let id = enqueue_artwork_directory(
            &transaction,
            &fixture.artwork_id,
            &relative,
            "pin_board_permanent_deletion",
        )
        .unwrap();
        transaction.commit().unwrap();
        mark_for_test(&fixture.root, &fixture.artwork_id);

        let report = run(&fixture.root, &[id]).unwrap();

        assert!(report.failures.is_empty(), "{report:?}");
        assert_eq!(report.cleaned_count, 1);
        assert!(!path.exists(), "画板目录必须整块删掉");
        let remaining: i64 = fixture
            .artwork_connection(&fixture.artwork_id)
            .query_row("SELECT COUNT(*) FROM pending_file_cleanup", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(remaining, 0);
    }

    /// 本批的判据：仓库收敛后（标记已物化、队列为空），重放、列表与计数都不再
    /// 打开任何作品库。第一次重放会按旧仓库口径看一遍全部作品并把标记落成显式
    /// 列表，那次之后才是 0。
    #[test]
    fn split_converged_repository_opens_no_artwork_databases() {
        let fixture = crate::library::test_support::SplitFixture::new();
        // 第一次：标记缺行，按全部作品看一遍，顺带物化空集合。
        run(&fixture.root, &[]).unwrap();
        assert!(
            read_cleanup_dirty(&storage::open_repository(&fixture.root).unwrap())
                .unwrap()
                .is_some(),
            "第一次重放后标记必须落成显式列表"
        );

        reset_cleanup_open_probe();
        let report = run(&fixture.root, &[]).unwrap();
        assert_eq!(report.cleaned_count, 0);
        assert_eq!(cleanup_open_probe(), 0, "空队列不能打开作品库");

        reset_cleanup_open_probe();
        assert!(list_pending(&fixture.root).unwrap().is_empty());
        assert_eq!(cleanup_open_probe(), 0, "空队列列表不能打开作品库");

        reset_cleanup_open_probe();
        let root_connection = storage::open_repository(&fixture.root).unwrap();
        let count = pending_count_split(&fixture.root, &root_connection).unwrap();
        assert_eq!(count, 0);
        assert_eq!(cleanup_open_probe(), 0, "空队列计数不能打开作品库");
    }

    /// 标记集合外的作品一律不打开：入队作品排空后自己从集合里退出，下一次重放
    /// 不再碰它。
    #[test]
    fn split_replay_opens_only_marked_artworks_and_clears_after_drain() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let relative = format!("artworks/{}/snapshots/orphan.lbc", fixture.artwork_id);
        let path = storage::resolve_path(&fixture.root, &relative).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"orphan").unwrap();
        let mut connection = fixture.artwork_connection(&fixture.artwork_id);
        let transaction = connection.transaction().unwrap();
        let id =
            enqueue_repository_file(&transaction, &relative, "history_branch_deletion").unwrap();
        transaction.commit().unwrap();
        drop(connection);
        mark_for_test(&fixture.root, &fixture.artwork_id);

        reset_cleanup_open_probe();
        let report = run(&fixture.root, &[id]).unwrap();
        assert_eq!(report.cleaned_count, 1, "{report:?}");
        assert_eq!(cleanup_open_probe(), 1, "只该打开被标记的作品");
        assert!(
            read_cleanup_dirty(&storage::open_repository(&fixture.root).unwrap())
                .unwrap()
                .unwrap_or_default()
                .is_empty(),
            "排空后作品必须退出标记集合"
        );

        reset_cleanup_open_probe();
        run(&fixture.root, &[]).unwrap();
        assert_eq!(cleanup_open_probe(), 0);
    }

    /// 显式重试只处理请求的 id：同一轮打开的作品若队列还有别的条目，不能因为
    /// 过滤后的列表为空就把它移出标记，否则那些条目会从列表与后续重放里消失。
    #[test]
    fn split_explicit_retry_keeps_artworks_with_remaining_entries_marked() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let second = fixture.add_artwork("Second", 1, false);
        let first_id = {
            let mut connection = fixture.artwork_connection(&fixture.artwork_id);
            let transaction = connection.transaction().unwrap();
            let id = enqueue_repository_file(
                &transaction,
                &format!("artworks/{}/snapshots/one.lbc", fixture.artwork_id),
                "history_branch_deletion",
            )
            .unwrap();
            transaction.commit().unwrap();
            id
        };
        let second_id = {
            let mut connection = fixture.artwork_connection(&second);
            let transaction = connection.transaction().unwrap();
            let id = enqueue_repository_file(
                &transaction,
                &format!("artworks/{second}/snapshots/two.lbc"),
                "history_branch_deletion",
            )
            .unwrap();
            transaction.commit().unwrap();
            id
        };
        mark_for_test(&fixture.root, &fixture.artwork_id);
        mark_for_test(&fixture.root, &second);

        let report = run(&fixture.root, std::slice::from_ref(&first_id)).unwrap();
        assert_eq!(report.cleaned_count, 1, "{report:?}");

        let ids = read_cleanup_dirty(&storage::open_repository(&fixture.root).unwrap())
            .unwrap()
            .unwrap_or_default();
        assert!(
            ids.contains(&second),
            "第二个作品队列仍有条目，不能被移出标记：{ids:?}"
        );
        let pending = list_pending(&fixture.root).unwrap();
        assert!(
            pending.iter().any(|entry| entry.id == second_id),
            "未被重试的条目必须仍出现在列表里：{pending:?}"
        );
        assert_eq!(report.pending_count, 1);
    }

    /// 漏标的修复路径：全量扫描按作品队列的实际状态同时补上与清掉标记。
    #[test]
    fn split_scan_reconciles_the_cleanup_marker() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let relative = format!("artworks/{}/snapshots/orphan.lbc", fixture.artwork_id);
        let path = storage::resolve_path(&fixture.root, &relative).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"orphan").unwrap();
        let id = {
            let mut connection = fixture.artwork_connection(&fixture.artwork_id);
            let transaction = connection.transaction().unwrap();
            let id = enqueue_repository_file(&transaction, &relative, "history_branch_deletion")
                .unwrap();
            transaction.commit().unwrap();
            id
        };
        // 模拟漏标：入队了但标记集合是空的。
        let root_connection = storage::open_repository(&fixture.root).unwrap();
        write_cleanup_dirty(&root_connection, &[]).unwrap();
        drop(root_connection);

        reconcile_cleanup_dirty_after_scan(&fixture.root, &[(fixture.artwork_id.clone(), true)])
            .unwrap();
        let ids = read_cleanup_dirty(&storage::open_repository(&fixture.root).unwrap())
            .unwrap()
            .unwrap_or_default();
        assert_eq!(ids, vec![fixture.artwork_id.clone()], "漏标必须被补上");

        let report = run(&fixture.root, &[id]).unwrap();
        assert_eq!(report.cleaned_count, 1, "{report:?}");
        assert!(!path.exists());
    }

    ///
    /// 受管文件（`artwork.sqlite3` 及其 sidecar）在受管条目清单里，但执行端按
    /// `remove_dir_all` 删除：登记成目录条目只会永久失败留队，所以入队时就要拒绝。
    #[test]
    fn artwork_directory_enqueue_rejects_paths_outside_the_managed_scope() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let mut connection = fixture.artwork_connection(&fixture.artwork_id);
        let transaction = connection.transaction().unwrap();
        for path in [
            format!("artworks/{}", fixture.artwork_id),
            format!("artworks/{}/notes", fixture.artwork_id),
            "artworks/other/boards/7".to_owned(),
            "temp".to_owned(),
            format!("artworks/{}/artwork.sqlite3", fixture.artwork_id),
            format!("artworks/{}/artwork.sqlite3-wal", fixture.artwork_id),
        ] {
            let error = enqueue_artwork_directory(&transaction, &fixture.artwork_id, &path, "test")
                .unwrap_err();
            assert!(
                error.contains_key(crate::i18n::keys::errors::cleanup::ENQUEUE_ARTWORK_DIRECTORY)
                    || error.contains_key(
                        crate::i18n::keys::errors::cleanup::enqueue_artwork_directory::CLEANUP_FOLDER_OUTSIDE_MANAGED
                    ),
                "{path}: {error}"
            );
        }
        transaction.rollback().unwrap();
    }

    /// 记录被改坏后留下的越界目录条目在执行时仍要拒绝，并保留条目可重试。
    #[test]
    fn artwork_directory_entry_outside_the_managed_scope_is_refused_at_execution() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let relative = format!("artworks/{}/notes", fixture.artwork_id);
        let path = storage::resolve_path(&fixture.root, &relative).unwrap();
        std::fs::create_dir_all(&path).unwrap();
        fixture
            .artwork_connection(&fixture.artwork_id)
            .execute(
                "INSERT INTO pending_file_cleanup (id, path_kind, path, reason, created_ms)
                 VALUES ('outside', 'repository_directory', ?1, 'test', 0)",
                [&relative],
            )
            .unwrap();
        mark_for_test(&fixture.root, &fixture.artwork_id);

        let report = run(&fixture.root, &["outside".to_owned()]).unwrap();

        assert_eq!(report.failures.len(), 1, "{report:?}");
        assert!(
            report.failures[0].error.contains_key(crate::i18n::keys::errors::storage::resolve_managed_artwork_path::CLEANUP_PATH_OUTSIDE_MANAGED),
            "{report:?}"
        );
        assert!(path.is_dir(), "越界目录不能被删除");
        assert_eq!(list_pending(&fixture.root).unwrap().len(), 1);
    }

    /// `external_directory` 是库外授权：自动重放必须跳过它，只有显式 id 才执行，
    /// 执行时只删受管条目、目录空了才移除。
    #[test]
    fn external_directory_entries_are_never_replayed_automatically() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let directory = fixture._directory.path().join("external artwork");
        std::fs::create_dir_all(directory.join("snapshots")).unwrap();
        std::fs::write(directory.join("snapshots").join("a.lbc"), b"payload").unwrap();
        std::fs::write(directory.join("notes.txt"), b"user file").unwrap();
        let id = "external-directory";
        fixture
            .root_connection()
            .execute(
                "INSERT INTO pending_file_cleanup (id, path_kind, path, reason, created_ms)
                 VALUES (?1, 'external_directory', ?2, 'test', 0)",
                rusqlite::params![id, display_path(&directory)],
            )
            .unwrap();

        let report = run(&fixture.root, &[]).unwrap();
        assert!(report.failures.is_empty(), "{report:?}");
        assert_eq!(report.pending_count, 1);
        assert_eq!(list_pending(&fixture.root).unwrap().len(), 1);
        assert!(
            directory.join("snapshots").is_dir(),
            "自动重放不能碰库外目录"
        );

        let report = run(&fixture.root, &[id.to_owned()]).unwrap();
        assert!(report.failures.is_empty(), "{report:?}");
        assert_eq!(report.pending_count, 0);
        assert!(directory.join("notes.txt").is_file());
        assert!(!directory.join("snapshots").exists());
        assert!(directory.is_dir(), "还有用户文件时目录必须保留");
    }

    /// 库外目录条目指向一个仓库时拒绝：否则一次误登记就会删掉别人的整个仓库。
    #[test]
    fn external_directory_refuses_a_path_that_is_a_repository() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let repository = fixture._directory.path().join("another repository");
        std::fs::create_dir_all(&repository).unwrap();
        std::fs::write(repository.join(storage::DATABASE_NAME), b"").unwrap();
        let id = "external-directory-repository";
        fixture
            .root_connection()
            .execute(
                "INSERT INTO pending_file_cleanup (id, path_kind, path, reason, created_ms)
                 VALUES (?1, 'external_directory', ?2, 'test', 0)",
                rusqlite::params![id, display_path(&repository)],
            )
            .unwrap();

        let report = run(&fixture.root, &[id.to_owned()]).unwrap();

        assert_eq!(report.failures.len(), 1, "{report:?}");
        assert!(
            report.failures[0].error.contains_key(crate::i18n::keys::errors::cleanup::remove_external_artwork_directory::EXTERNAL_ARTWORK_FOLDER_IS_REPOSITORY),
            "{report:?}"
        );
        assert!(repository.join(storage::DATABASE_NAME).is_file());
    }

    /// 条目登记的身份与文件夹里作品库的身份一致时才删除：这是「转到库内」留下的
    /// 源文件夹的正常路径，删干净后条目出队、目录随之移除。
    #[test]
    fn external_directory_deletes_when_the_recorded_identity_matches() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let external = fixture._directory.path().join("moved piece");
        std::fs::create_dir_all(external.join("snapshots")).unwrap();
        std::fs::write(external.join("snapshots").join("a.lbc"), b"payload").unwrap();
        std::fs::copy(
            storage::artwork_database_path(&fixture.root, &fixture.artwork_id).unwrap(),
            external.join(storage::ARTWORK_DATABASE_NAME),
        )
        .unwrap();
        let id = {
            let mut connection = storage::open_repository(&fixture.root).unwrap();
            let transaction = connection.transaction().unwrap();
            let id = enqueue_external_directory(
                &transaction,
                &display_path(&external),
                &fixture.artwork_id,
                "test",
            )
            .unwrap();
            transaction.commit().unwrap();
            id
        };
        let recorded: Option<String> = fixture
            .root_connection()
            .query_row(
                "SELECT expected_sha256 FROM pending_file_cleanup WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            recorded.as_deref(),
            Some(external_directory_identity(&fixture.artwork_id).as_str()),
            "入队时必须登记作品身份摘要"
        );

        let report = run(&fixture.root, &[id]).unwrap();

        assert!(report.failures.is_empty(), "{report:?}");
        assert_eq!(report.pending_count, 0);
        assert!(!external.exists(), "受管条目删完后空目录要移除");
    }

    /// 强杀或断电留下的 `-journal` 属于受管残留：清理必须把它一起删掉，否则目录
    /// 判为非空、条目却已出队，文件成了没有重试入口的孤儿。
    #[test]
    fn external_directory_removes_a_leftover_rollback_journal() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let external = fixture._directory.path().join("crash residue");
        std::fs::create_dir_all(external.join("snapshots")).unwrap();
        std::fs::write(external.join("snapshots").join("a.lbc"), b"payload").unwrap();
        std::fs::copy(
            storage::artwork_database_path(&fixture.root, &fixture.artwork_id).unwrap(),
            external.join(storage::ARTWORK_DATABASE_NAME),
        )
        .unwrap();
        let journal = external.join("artwork.sqlite3-journal");
        std::fs::write(&journal, b"rollback journal residue").unwrap();
        let id = {
            let mut connection = storage::open_repository(&fixture.root).unwrap();
            let transaction = connection.transaction().unwrap();
            let id = enqueue_external_directory(
                &transaction,
                &display_path(&external),
                &fixture.artwork_id,
                "test",
            )
            .unwrap();
            transaction.commit().unwrap();
            id
        };

        let report = run(&fixture.root, &[id]).unwrap();

        assert!(report.failures.is_empty(), "{report:?}");
        assert_eq!(report.pending_count, 0);
        assert!(!journal.exists(), "`-journal` 必须随作品库一起删除");
        assert!(!external.exists(), "受管条目删完后空目录要移除");
    }

    /// 同一路径在另一个仓库里被认领成另一件作品后，陈旧条目只按路径对得上：
    /// 必须拒绝，一个字节都不删，条目留队。
    #[test]
    fn external_directory_refuses_a_path_held_by_another_artwork() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let external = fixture._directory.path().join("reused path");
        std::fs::create_dir_all(external.join("snapshots")).unwrap();
        std::fs::write(external.join("snapshots").join("a.lbc"), b"payload").unwrap();
        std::fs::copy(
            storage::artwork_database_path(&fixture.root, &fixture.artwork_id).unwrap(),
            external.join(storage::ARTWORK_DATABASE_NAME),
        )
        .unwrap();
        // 条目登记的是另一件作品（模拟路径被另一件作品接管后留下的旧授权）。
        let other_artwork_id = storage::new_id();
        let id = {
            let mut connection = storage::open_repository(&fixture.root).unwrap();
            let transaction = connection.transaction().unwrap();
            let id = enqueue_external_directory(
                &transaction,
                &display_path(&external),
                &other_artwork_id,
                "test",
            )
            .unwrap();
            transaction.commit().unwrap();
            id
        };

        let report = run(&fixture.root, std::slice::from_ref(&id)).unwrap();

        assert_eq!(report.failures.len(), 1, "{report:?}");
        assert!(
            report.failures[0].error.contains_key(crate::i18n::keys::errors::cleanup::verify_external_artwork_identity::EXTERNAL_FOLDER_BELONGS_TO_OTHER_ARTWORK),
            "{report:?}"
        );
        assert!(external.join("snapshots").join("a.lbc").is_file());
        assert!(external.join(storage::ARTWORK_DATABASE_NAME).is_file());
        assert_eq!(report.pending_count, 1, "拒绝后条目必须留队");
        assert_eq!(list_pending(&fixture.root).unwrap()[0].id, id);
    }

    /// 作品库不见了或读不出来时无法核对身份：留队并写明原因，受管条目原样保留。
    /// 旧条目（没有登记摘要）没有可核对的对象，按原行为清理。
    #[test]
    fn external_directory_stays_queued_when_the_artwork_database_is_unreadable() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let directory = fixture._directory.path().join("no database");
        std::fs::create_dir_all(directory.join("snapshots")).unwrap();
        let payload = directory.join("snapshots").join("a.lbc");
        std::fs::write(&payload, b"payload").unwrap();

        let missing = {
            let mut connection = storage::open_repository(&fixture.root).unwrap();
            let transaction = connection.transaction().unwrap();
            let id = enqueue_external_directory(
                &transaction,
                &display_path(&directory),
                &fixture.artwork_id,
                "test",
            )
            .unwrap();
            transaction.commit().unwrap();
            id
        };
        let report = run(&fixture.root, std::slice::from_ref(&missing)).unwrap();
        assert_eq!(report.failures.len(), 1, "{report:?}");
        assert!(
            report.failures[0]
                .error
                .contains_key(crate::i18n::keys::errors::cleanup::VERIFY_EXTERNAL_ARTWORK_IDENTITY),
            "{report:?}"
        );
        assert!(payload.is_file());
        assert_eq!(report.pending_count, 1);

        // 换成一份不是数据库的字节：同样核对不了，同样留队。
        std::fs::write(
            directory.join(storage::ARTWORK_DATABASE_NAME),
            b"not a database",
        )
        .unwrap();
        let report = run(&fixture.root, std::slice::from_ref(&missing)).unwrap();
        assert_eq!(report.failures.len(), 1, "{report:?}");
        assert!(payload.is_file());
        assert_eq!(report.pending_count, 1);
    }

    /// 上一轮把受管条目删干净却因中断把条目留在队列里：目录里只剩用户文件时不再
    /// 卡在身份核对上，条目按收尾出队、文件夹与用户文件都保留。
    #[test]
    fn external_directory_dequeues_a_folder_without_managed_entries() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let directory = fixture._directory.path().join("cleaned leftover");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("notes.txt"), b"user file").unwrap();
        let id = {
            let mut connection = storage::open_repository(&fixture.root).unwrap();
            let transaction = connection.transaction().unwrap();
            let id = enqueue_external_directory(
                &transaction,
                &display_path(&directory),
                &fixture.artwork_id,
                "test",
            )
            .unwrap();
            transaction.commit().unwrap();
            id
        };

        let report = run(&fixture.root, &[id]).unwrap();

        assert!(report.failures.is_empty(), "{report:?}");
        assert_eq!(report.pending_count, 0);
        assert!(directory.join("notes.txt").is_file());
        assert!(directory.is_dir(), "只剩用户文件时目录必须保留");
    }

    /// 外置作品的队列取不到作品根锁时整块跳过，但必须计数回报：用户点「全部重试」
    /// 后只看到“仍有 N 条待清理”却不知道是哪个作品没被处理，等于静默跳过。
    #[test]
    fn artwork_queues_skipped_while_locked_are_counted() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let external = fixture._directory.path().join("usb").join("Piece");
        std::fs::create_dir_all(&external).unwrap();
        std::fs::copy(
            storage::artwork_database_path(&fixture.root, &fixture.artwork_id).unwrap(),
            external.join(storage::ARTWORK_DATABASE_NAME),
        )
        .unwrap();
        fixture
            .root_connection()
            .execute(
                "UPDATE artworks SET storage_root = ?1 WHERE id = ?2",
                rusqlite::params![display_path(&external), fixture.artwork_id],
            )
            .unwrap();
        std::fs::remove_dir_all(fixture.root.join("artworks").join(&fixture.artwork_id)).unwrap();
        storage::invalidate_artwork_roots(&fixture.root);
        {
            let mut connection =
                storage::open_database(&external.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
            let transaction = connection.transaction().unwrap();
            enqueue_repository_file(
                &transaction,
                &format!("artworks/{}/snapshots/orphan.lbc", fixture.artwork_id),
                "test",
            )
            .unwrap();
            transaction.commit().unwrap();
        }
        mark_for_test(&fixture.root, &fixture.artwork_id);
        let competitor =
            rusqlite::Connection::open(external.join(repository_lock::ARTWORK_LOCK_FILE_NAME))
                .unwrap();
        competitor.execute_batch("BEGIN IMMEDIATE;").unwrap();

        let report = run(&fixture.root, &[]).unwrap();

        assert_eq!(report.skipped_artworks, 1, "{report:?}");
        assert!(report.failures.is_empty(), "{report:?}");
        assert_eq!(report.cleaned_count, 0);
        assert_eq!(report.pending_count, 1);
        competitor.execute_batch("ROLLBACK;").unwrap();
    }

    /// 另一个仓库正占着作品根时，`external_directory` 必须按失败留队、一个字节都
    /// 不删；解锁后再跑一次才真正清理。锁不是“尽力而为”：没有锁就没有删除资格。
    #[test]
    fn external_directory_stays_queued_while_another_repository_holds_the_lock() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let external = fixture._directory.path().join("busy artwork");
        std::fs::create_dir_all(external.join("snapshots")).unwrap();
        let payload = external.join("snapshots").join("orphan.lbc");
        std::fs::write(&payload, b"orphan").unwrap();
        let id = "external-directory-busy";
        fixture
            .root_connection()
            .execute(
                "INSERT INTO pending_file_cleanup (id, path_kind, path, reason, created_ms)
                 VALUES (?1, 'external_directory', ?2, 'test', 0)",
                rusqlite::params![id, display_path(&external)],
            )
            .unwrap();
        let competitor =
            rusqlite::Connection::open(external.join(repository_lock::ARTWORK_LOCK_FILE_NAME))
                .unwrap();
        competitor.execute_batch("BEGIN IMMEDIATE;").unwrap();

        let report = run(&fixture.root, &[id.to_owned()]).unwrap();

        assert_eq!(report.failures.len(), 1, "{report:?}");
        assert!(
            report.failures[0]
                .error
                .contains_key(crate::i18n::keys::errors::repository_lock::ARTWORK_BUSY),
            "{report:?}"
        );
        assert!(payload.is_file());
        let remaining: i64 = fixture
            .root_connection()
            .query_row(
                "SELECT COUNT(*) FROM pending_file_cleanup WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 1);
        competitor.execute_batch("ROLLBACK;").unwrap();
    }

    #[test]
    fn split_scan_and_cleanup_use_the_owning_artwork_references() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let snapshots = crate::storage::artwork_directory(&fixture.root, &fixture.artwork_id)
            .unwrap()
            .join("snapshots");
        std::fs::create_dir_all(&snapshots).unwrap();
        let referenced = snapshots.join(format!("{}.lbc", storage::new_id()));
        let orphan = snapshots.join(format!("{}.lbc", storage::new_id()));
        std::fs::write(&referenced, b"referenced").unwrap();
        std::fs::write(&orphan, b"orphan").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 60);
        filetime::set_file_mtime(&referenced, filetime::FileTime::from_system_time(old)).unwrap();
        filetime::set_file_mtime(&orphan, filetime::FileTime::from_system_time(old)).unwrap();

        let artwork = fixture.artwork_connection(&fixture.artwork_id);
        artwork
            .execute(
                "INSERT INTO history_nodes
                   (id, artwork_id, created_on_branch_id, title, created_ms, logical_size,
                    chunk_file_size, sha256, chunk_count, snapshot_path)
                 VALUES (?1, ?2, ?3, 'Node', 1, 10, 10, ?4, 1, ?5)",
                rusqlite::params![
                    storage::new_id(),
                    fixture.artwork_id,
                    fixture.branch_id,
                    "a".repeat(64),
                    storage::relative_path(&fixture.root, &referenced).unwrap()
                ],
            )
            .unwrap();
        drop(artwork);

        let candidates = scan_unreferenced(&fixture.root, || false, |_, _| {}).unwrap();
        assert_eq!(candidates.len(), 1, "{candidates:?}");
        assert_eq!(
            candidates[0].path,
            storage::relative_path(&fixture.root, &orphan).unwrap()
        );

        let report = cleanup_unreferenced(&fixture.root, &[candidates[0].path.clone()]).unwrap();
        assert!(report.failures.is_empty());
        assert!(!orphan.exists());
        assert!(referenced.exists(), "仍被历史节点引用的快照不能被清理");
    }

    fn age_tree_file(path: &Path) {
        let old = filetime::FileTime::from_system_time(
            std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 60 * 60),
        );
        filetime::set_file_mtime(path, old).unwrap();
    }

    /// 外置作品的清理条目按物理作品根解析，且只允许落在受管条目内。
    #[test]
    fn external_artwork_cleanup_uses_the_physical_root_and_managed_scope() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let external = fixture._directory.path().join("external artwork");
        std::fs::create_dir_all(&external).unwrap();
        crate::library::import_artwork_and_list(&fixture.root, None, &external, false).unwrap();
        let external_id = crate::storage::open_repository(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT id FROM artworks WHERE storage_root IS NOT NULL",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        let handle = storage::ArtworkHandle::new(&fixture.root, &external_id).unwrap();
        assert_eq!(
            handle.root(),
            PathBuf::from(display_path(&external.canonicalize().unwrap()))
        );

        std::fs::create_dir_all(external.join("snapshots")).unwrap();
        let orphan = external.join("snapshots").join("orphan.lbc");
        std::fs::write(&orphan, b"orphan").unwrap();
        let logical = format!("artworks/{external_id}/snapshots/orphan.lbc");
        let sha = sha256_file(&orphan).unwrap();
        {
            let mut connection = handle.open_data().unwrap();
            let transaction = connection.transaction().unwrap();
            enqueue_repository_file_with_hash(&transaction, &logical, &sha, "test").unwrap();
            transaction.commit().unwrap();
        }
        mark_for_test(&fixture.root, &external_id);

        let report = run(&fixture.root, &[]).unwrap();
        assert_eq!(report.cleaned_count, 1, "{report:?}");
        assert!(report.failures.is_empty(), "{report:?}");
        assert!(!orphan.exists());

        // 受管条目之外的文件即使被写进队列也不会被删除。
        let user_file = external.join("notes.txt");
        std::fs::write(&user_file, b"user").unwrap();
        let outside = format!("artworks/{external_id}/notes.txt");
        let sha = sha256_file(&user_file).unwrap();
        {
            let mut connection = handle.open_data().unwrap();
            let transaction = connection.transaction().unwrap();
            enqueue_repository_file_with_hash(&transaction, &outside, &sha, "test").unwrap();
            transaction.commit().unwrap();
        }
        mark_for_test(&fixture.root, &external_id);
        let report = run(&fixture.root, &[]).unwrap();
        assert_eq!(report.failures.len(), 1, "{report:?}");
        assert!(
            report.failures[0]
                .error
                .contains_key(crate::i18n::keys::errors::storage::resolve_managed_artwork_path::CLEANUP_PATH_OUTSIDE_MANAGED),
            "{report:?}"
        );
        assert!(user_file.is_file());
    }

    /// 外置作品的垃圾扫描报逻辑路径，扫描候选与确认清理都能落到物理位置。
    #[test]
    fn external_artwork_scan_reports_logical_paths() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let external = fixture._directory.path().join("scanned artwork");
        std::fs::create_dir_all(&external).unwrap();
        crate::library::import_artwork_and_list(&fixture.root, None, &external, false).unwrap();
        let external_id = crate::storage::open_repository(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT id FROM artworks WHERE storage_root IS NOT NULL",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap();

        let artwork_root = storage::artwork_directory(&fixture.root, &external_id).unwrap();
        std::fs::create_dir_all(artwork_root.join("snapshots")).unwrap();
        let orphan = artwork_root
            .join("snapshots")
            .join(format!("{}.lbc", storage::new_id()));
        std::fs::write(&orphan, b"orphan").unwrap();
        age_tree_file(&orphan);
        let logical =
            storage::logical_path_in_artwork(&artwork_root, &external_id, &orphan).unwrap();

        let candidates = scan_unreferenced(&fixture.root, || false, |_, _| {}).unwrap();
        assert!(
            candidates.iter().any(|candidate| candidate.path == logical),
            "{candidates:?}"
        );

        let report = cleanup_unreferenced(&fixture.root, &[logical]).unwrap();
        assert_eq!(report.cleaned_count, 1, "{report:?}");
        assert!(!orphan.exists());
    }

    /// 作品 temp 清扫按作品根枚举，外置作品与库内作品同样处理；离线作品跳过。
    #[test]
    fn external_artwork_temp_sweep_uses_the_physical_root() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let external = fixture._directory.path().join("temp artwork");
        std::fs::create_dir_all(&external).unwrap();
        crate::library::import_artwork_and_list(&fixture.root, None, &external, false).unwrap();

        let temp = external.join("temp");
        std::fs::create_dir_all(&temp).unwrap();
        let stale = temp.join(".tmpstale");
        let fresh = temp.join(".tmpfresh");
        std::fs::write(&stale, b"stale").unwrap();
        std::fs::write(&fresh, b"fresh").unwrap();
        age_tree_file(&stale);

        let sweep = sweep_artwork_temp_at(&fixture.root, storage::now_ms().unwrap());
        assert_eq!(sweep.reclaimed, 1, "{sweep:?}");
        assert!(!stale.exists());
        assert!(fresh.exists());

        // 盘未连接时作品根不存在：跳过而不报失败。
        let external_id = crate::storage::open_repository(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT id FROM artworks WHERE storage_root IS NOT NULL",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        let missing = fixture._directory.path().join("missing artwork");
        crate::storage::invalidate_artwork_roots(&fixture.root);
        storage::open_repository(&fixture.root)
            .unwrap()
            .execute(
                "UPDATE artworks SET storage_root = ?1 WHERE id = ?2",
                [crate::platform::path::display_path(&missing), external_id],
            )
            .unwrap();
        crate::storage::invalidate_artwork_roots(&fixture.root);
        let sweep = sweep_artwork_temp_at(&fixture.root, storage::now_ms().unwrap());
        assert_eq!(sweep.reclaimed, 0, "{sweep:?}");
        assert_eq!(sweep.failed, 0, "{sweep:?}");
    }
}
