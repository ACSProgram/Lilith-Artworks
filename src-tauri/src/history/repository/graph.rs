//! 历史图结构：节点读取、提交、物化链、检查点与精简。
//!
//! 所有写操作在这里的 SQLite 事务内完成，并把已无引用的 snapshot/delta 入队
//! `pending_file_cleanup` 交给调用方在提交成功后重放；本模块不读取 ChunkFile。

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::{keys, AppError};
use crate::{
    cleanup,
    storage::{self, ArtworkHandle},
};

use super::super::verification_repository::clear_artwork_verification;
use super::storage::{refresh_storage_metadata, STORAGE_METADATA_SET};
use crate::history::{CompactionTarget, HistoryCommit, HistoryRecord};

pub(crate) fn load_node(
    handle: &ArtworkHandle,
    history_id: &str,
) -> Result<HistoryRecord, AppError> {
    let connection = handle.open_data()?;
    load_node_from(&connection, history_id)
}

/// 节点当前存储文件的仓库内相对路径；只读图元数据，不打开文件。
///
/// 口径与 `chunk_file_size` 一致：节点持有 snapshot 时取快照，否则取重建该节点
/// 所读的子边增量（多个子节点时取最小的一条），最后回退兼容列 `delta_path`。
pub(crate) fn node_storage_path(
    handle: &ArtworkHandle,
    history_id: &str,
) -> Result<Option<String>, AppError> {
    Ok(handle
        .open_data()?
        .query_row(
            "SELECT COALESCE(
                        NULLIF(TRIM(node.snapshot_path), ''),
                        (SELECT NULLIF(TRIM(edge.delta_path), '')
                           FROM history_edges edge
                           JOIN history_nodes child ON child.id = edge.child_history_id
                          WHERE child.parent_id = node.id
                          ORDER BY edge.delta_size, edge.child_history_id
                          LIMIT 1),
                        NULLIF(TRIM(node.delta_path), '')
                    )
               FROM history_nodes node
              WHERE node.id = ?1",
            [history_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(storage::database_error)?
        .flatten())
}

/// 节点所属分支的当前工作文件路径；分支未设置工作文件时返回 `None`。
///
/// 历史节点自身只保存 ChunkFile 容器，读不出原始格式，因此「格式是否支持缩略图」
/// 按这条路径的扩展名判断（见 `preview::supports_preview`）。分支事后改指到另一种
/// 格式的文件时，老节点会跟着按新扩展名回答。
pub(crate) fn node_source_path(
    handle: &ArtworkHandle,
    history_id: &str,
) -> Result<Option<String>, AppError> {
    Ok(handle
        .open_data()?
        .query_row(
            "SELECT NULLIF(TRIM(branch.source_path), '')
               FROM history_nodes node
               JOIN branches branch ON branch.id = node.created_on_branch_id
              WHERE node.id = ?1",
            [history_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(storage::database_error)?
        .flatten())
}

/// 节点是否以检查点 snapshot 作为**永久表示**。
///
/// 检查点的 snapshot 只有显式取消才会释放，因此子边的反向增量不会被任何读取
/// 路径消费（物化从这份 snapshot 起步），提交与精简都不必写它；取消检查点时再
/// 按需重建。分支 head 的 snapshot 会在下一次提交时释放，不属于这一类——那时
/// 子边增量就是节点的唯一表示，必须照常写入。
pub(crate) fn checkpoint_snapshot_holder(
    handle: &ArtworkHandle,
    history_id: &str,
) -> Result<bool, AppError> {
    checkpoint_snapshot_holder_in(&handle.open_data()?, history_id)
}

/// 同一判定的事务内版本：提交在事务里读它，与登记空边在同一可见性下。
fn checkpoint_snapshot_holder_in(
    connection: &Connection,
    history_id: &str,
) -> Result<bool, AppError> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM history_nodes
                            WHERE id = ?1 AND is_checkpoint = 1 AND snapshot_path IS NOT NULL)",
            [history_id],
            |row| row.get(0),
        )
        .map_err(storage::database_error)
}

/// 读取单个历史节点。
///
/// `delta_path` 为 `None` 表示该节点没有可用的反向增量：检查点父节点名下的边
/// 只登记空路径（它永远不会被读取，取消检查点时才重建），根节点则可能完全没有边。
fn load_node_from(connection: &Connection, history_id: &str) -> Result<HistoryRecord, AppError> {
    connection
        .query_row(
            "SELECT node.id, node.artwork_id, node.parent_id, node.sha256, node.snapshot_path,
                    NULLIF(TRIM(COALESCE(edge.delta_path, node.delta_path)), '')
             FROM history_nodes node
             LEFT JOIN history_edges edge ON edge.child_history_id = node.id
             WHERE node.id = ?1",
            [history_id],
            |row| {
                Ok(HistoryRecord {
                    id: row.get(0)?,
                    artwork_id: row.get(1)?,
                    parent_id: row.get(2)?,
                    sha256: row.get(3)?,
                    snapshot_path: row.get(4)?,
                    delta_path: row.get(5)?,
                })
            },
        )
        .optional()
        .map_err(storage::database_error)?
        .ok_or_else(|| {
            AppError::not_found(
                keys::errors::history::deletion_repository::DELETE_SUBTREE_PRECHECKED,
            )
        })
}

/// Returns the chain from the nearest descendant snapshot down to `history_id`
/// (the snapshot itself when the target holds one). A single recursive CTE
/// resolves the snapshot pick and the parent walk, so deep chains no longer
/// issue one SQL query per node.
pub(crate) fn materialization_chain(
    handle: &ArtworkHandle,
    history_id: &str,
) -> Result<Vec<HistoryRecord>, AppError> {
    let connection = handle.open_data()?;
    let target = load_node_from(&connection, history_id)?;
    if target.snapshot_path.is_some() {
        return Ok(vec![target]);
    }
    let mut statement = connection
        .prepare(
            "WITH RECURSIVE
             descendants(id, depth) AS (
               SELECT id, 0 FROM history_nodes WHERE id = ?1
               UNION ALL
               SELECT child.id, descendants.depth + 1
               FROM history_nodes child JOIN descendants ON child.parent_id = descendants.id
             ),
             snapshot_pick(id) AS (
               SELECT descendants.id FROM descendants
               JOIN history_nodes node ON node.id = descendants.id
               WHERE node.snapshot_path IS NOT NULL
               ORDER BY descendants.depth, node.created_ms, node.id LIMIT 1
             ),
             chain(id, artwork_id, parent_id, sha256, snapshot_path, delta_path, depth) AS (
               SELECT node.id, node.artwork_id, node.parent_id, node.sha256,
                      node.snapshot_path, COALESCE(edge.delta_path, node.delta_path), 0
               FROM history_nodes node
               LEFT JOIN history_edges edge ON edge.child_history_id = node.id
               JOIN snapshot_pick ON snapshot_pick.id = node.id
               UNION ALL
               SELECT parent.id, parent.artwork_id, parent.parent_id, parent.sha256,
                      parent.snapshot_path,
                      COALESCE(edge.delta_path, parent.delta_path), chain.depth + 1
               FROM history_nodes parent
               LEFT JOIN history_edges edge ON edge.child_history_id = parent.id
               JOIN chain ON parent.id = chain.parent_id
               WHERE chain.id != ?1
             )
             SELECT id, artwork_id, parent_id, sha256, snapshot_path, delta_path
             FROM chain ORDER BY depth",
        )
        .map_err(storage::database_error)?;
    let chain = statement
        .query_map([history_id], |row| {
            Ok(HistoryRecord {
                id: row.get(0)?,
                artwork_id: row.get(1)?,
                parent_id: row.get(2)?,
                sha256: row.get(3)?,
                snapshot_path: row.get(4)?,
                delta_path: row.get(5)?,
            })
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    if chain.is_empty() {
        return Err(AppError::internal(
            keys::errors::history::repository::graph::MATERIALIZATION_CHAIN,
        ));
    }
    if chain.last().is_none_or(|node| node.id != history_id) {
        return Err(AppError::internal(
            keys::errors::history::repository::graph::materialization_chain::SNAPSHOT_DESCENDANT_NOT_ON_CHAIN,
        ));
    }
    Ok(chain)
}

/// 提交新历史节点并切换分支 head。
///
/// 同一事务还会清零连续快速命中计数，并在调用方给出 `source_baseline` 时写入工作
/// 文件大小与快速检查指纹；三者落在同一分支行，提交后只做一轮投影重放。
///
/// 提交成功后会释放父节点的 snapshot（父节点不再是 head 或检查点、且没有其它
/// 分支引用时）。该文件不再在提交后由调用方直接删除，而是在同一事务内入队
/// `pending_file_cleanup`（引用复查见 `cleanup::enqueue_released_repository_files`），
/// 由调用方在提交成功后重放；返回已入队的 cleanup id。
pub(crate) fn commit(
    handle: &ArtworkHandle,
    commit: HistoryCommit<'_>,
) -> Result<Vec<String>, AppError> {
    storage::validate_title(commit.title, keys::common::label::HISTORY_NODE_TITLE)?;
    if commit.note.chars().count() > 500 {
        return Err(AppError::invalid_input(
            keys::errors::history::repository::graph::COMMIT,
        ));
    }
    if !matches!(commit.commit_kind, "manual" | "automatic") {
        return Err(AppError::invalid_input(
            keys::errors::history::repository::graph::commit::COMMIT_TYPE_INVALID,
        ));
    }
    storage::validate_sha256(commit.sha256)?;
    // 写前置脏：标记先落根库，作品事务提交后投影重放失败或进程中断也不会漏掉。
    crate::projection::mark_dirty(handle)?;
    let mut connection = handle.open_data()?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    let branch: Option<(String, Option<String>)> = transaction
        .query_row(
            "SELECT artwork_id, head_history_id FROM branches WHERE id = ?1",
            [commit.branch_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(storage::database_error)?;
    let (artwork_id, current_head) = branch.ok_or_else(|| {
        AppError::not_found(keys::errors::authenticity::repository::DEFAULT_CONFIG)
    })?;
    if current_head.as_deref() != commit.parent_id {
        return Err(AppError::cancelled(
            keys::errors::history::repository::graph::commit::BRANCH_HEAD_CHANGED,
        ));
    }
    let locked: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM final_artifacts WHERE branch_id = ?1)",
            [commit.branch_id],
            |row| row.get(0),
        )
        .map_err(storage::database_error)?;
    if locked {
        return Err(AppError::internal(
            keys::errors::history::repository::graph::commit::BRANCH_HAS_FINAL_ARTIFACT,
        ));
    }
    transaction
        .execute(
            "INSERT INTO history_nodes
         (id, artwork_id, created_on_branch_id, parent_id, title, note, commit_kind, created_ms,
          logical_size, chunk_file_size, sha256, chunk_count, snapshot_path, delta_path,
          thumbnail, thumbnail_version)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                commit.id,
                artwork_id,
                commit.branch_id,
                commit.parent_id,
                commit.title.trim(),
                commit.note.trim(),
                commit.commit_kind,
                commit.created_ms,
                i64::try_from(commit.logical_size).map_err(|_| AppError::invalid_input(
                    keys::errors::history::repository::graph::commit::ORIGINAL_FILE_SIZE_OUT_OF_RANGE
                ))?,
                i64::try_from(commit.chunk_file_size).map_err(|_| AppError::invalid_input(
                    keys::errors::history::repository::graph::commit::STORAGE_BLOCK_FILE_SIZE_OUT_OF_RANGE
                ))?,
                commit.sha256.to_ascii_uppercase(),
                i64::try_from(commit.chunk_count).map_err(|_| AppError::invalid_input(
                    keys::errors::history::repository::graph::commit::STORAGE_BLOCK_COUNT_OUT_OF_RANGE
                ))?,
                commit.snapshot_path,
                Option::<String>::None,
                commit.thumbnail,
                commit.thumbnail_version
            ],
        )
        .map_err(storage::database_error)?;
    if let Some(parent_id) = commit.parent_id {
        // 检查点父节点以 snapshot 作永久表示，子边增量不会被读取；此时登记一条
        // 空边，保持「每个非根节点都有边记录」的图不变式，取消检查点时再填回
        // 真实路径。其余情况下缺少增量就意味着父节点失去唯一表示，必须拒绝。
        let parent_holds_checkpoint = checkpoint_snapshot_holder_in(&transaction, parent_id)?;
        match (commit.delta_path, commit.delta_size) {
            (Some(delta_path), Some(delta_size)) => {
                transaction.execute(
                    "INSERT INTO history_edges (child_history_id, parent_history_id, delta_path, delta_size)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![commit.id, parent_id, delta_path, i64::try_from(delta_size).map_err(|_| AppError::invalid_input(keys::errors::history::repository::graph::commit::DELTA_FILE_SIZE_OUT_OF_RANGE))?]
                ).map_err(storage::database_error)?;
            }
            (None, None) if parent_holds_checkpoint => {
                transaction
                    .execute(
                        "INSERT INTO history_edges (child_history_id, parent_history_id, delta_path, delta_size)
                         VALUES (?1, ?2, '', 0)",
                        params![commit.id, parent_id],
                    )
                    .map_err(storage::database_error)?;
            }
            _ => {
                return Err(AppError::internal(
                    keys::errors::history::repository::graph::commit::NON_ROOT_NODE_MISSING_REVERSE_DELTA,
                ))
            }
        }
    }
    // 分支状态、工作文件基线与快速命中计数都写在同一事务里：它们落在同一行，
    // 触发器只会排一条待投影行，提交后的一轮重放即可全部落地。给出基线时按调用方
    // 读到的值覆盖两列，读不到指纹就写 NULL，让快速检查自然退回全量；没给基线时
    // 两列保持原值。
    let (baseline_size, baseline_fingerprint) = match commit.source_baseline {
        Some(baseline) => (
            Some(i64::try_from(baseline.size).map_err(|_| {
                AppError::invalid_input(
                    keys::errors::history::repository::graph::commit::WORK_FILE_SIZE_OUT_OF_RANGE,
                )
            })?),
            baseline.fingerprint,
        ),
        None => (None, None),
    };
    let write_baseline = i64::from(commit.source_baseline.is_some());
    transaction
        .execute(
            "UPDATE branches SET head_history_id = ?2, last_check_ms = ?3, last_success_ms = ?3,
                last_error = NULL, consecutive_backup_failures = 0, backup_retry_at_ms = NULL,
                updated_ms = ?3, quick_hit_count = 0,
                last_source_size = CASE WHEN ?6 <> 0 THEN ?4 ELSE last_source_size END,
                last_source_modified_ms = CASE WHEN ?6 <> 0 THEN ?5 ELSE last_source_modified_ms END
             WHERE id = ?1",
            params![
                commit.branch_id,
                commit.id,
                commit.created_ms,
                baseline_size,
                baseline_fingerprint,
                write_baseline
            ],
        )
        .map_err(storage::database_error)?;
    let mut cleanup_ids = Vec::new();
    if let Some(parent_id) = commit.parent_id {
        let retained: bool = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM branches WHERE head_history_id = ?1)
                        OR EXISTS(SELECT 1 FROM history_nodes WHERE id = ?1 AND is_checkpoint <> 0)",
                [parent_id],
                |row| row.get(0),
            )
            .map_err(storage::database_error)?;
        if !retained {
            let old_snapshot: Option<String> = transaction
                .query_row(
                    "SELECT snapshot_path FROM history_nodes WHERE id = ?1",
                    [parent_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage::database_error)?
                .flatten();
            // The reverse delta of the just-inserted child edge already exists
            // in the transaction, so the storage metadata can be recomputed in
            // the same statement that releases the snapshot. SQLite evaluates
            // CHECK constraints per statement, and the table requires
            // `snapshot_path IS NOT NULL OR delta_path IS NOT NULL`, so the
            // two columns must never be cleared separately.
            transaction
                .execute(
                    &format!(
                        "UPDATE history_nodes SET
                           snapshot_path = NULL,
                           {STORAGE_METADATA_SET}
                         WHERE id = ?1"
                    ),
                    [parent_id],
                )
                .map_err(storage::database_error)?;
            if let Some(relative) = old_snapshot {
                cleanup_ids = cleanup::enqueue_released_repository_files(
                    &transaction,
                    &[relative],
                    "history_commit_release",
                )?;
            }
        }
    }
    // 无头测试的强杀标记点：事务已 BEGIN、INSERT 已写、尚未 COMMIT。仅存在于
    // headless 构建（发布产物中不存在），GUI 与领域逻辑逐位不变；无头入口没有开
    // 闸门时是空操作。取消时直接返回错误，事务随 `Transaction` 析构被整体丢弃。
    #[cfg(feature = "headless")]
    if crate::headless::commit_marker() {
        return Err(AppError::cancelled(
            keys::errors::history::repository::graph::commit::COMMIT_CANCELLED,
        ));
    }
    transaction.commit().map_err(storage::database_error)?;
    crate::projection::apply_after_write_history(handle);
    Ok(cleanup_ids)
}

pub(crate) fn rename_node(
    handle: &ArtworkHandle,
    history_id: &str,
    title: &str,
) -> Result<(), AppError> {
    storage::validate_title(title, keys::common::label::HISTORY_NODE_TITLE)?;
    if title.chars().count() > 500 {
        return Err(AppError::invalid_input(
            keys::errors::history::repository::graph::RENAME_NODE,
        ));
    }
    let changed = handle
        .open_data()?
        .execute(
            "UPDATE history_nodes SET title = ?2 WHERE id = ?1",
            params![history_id, title.trim()],
        )
        .map_err(storage::database_error)?;
    if changed == 0 {
        Err(AppError::not_found(
            keys::errors::history::deletion_repository::DELETE_SUBTREE_PRECHECKED,
        ))
    } else {
        Ok(())
    }
}

pub(crate) fn mark_checkpoint(handle: &ArtworkHandle, history_id: &str) -> Result<(), AppError> {
    crate::projection::mark_dirty(handle)?;
    let mut connection = handle.open_data()?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    let artwork_id: Option<String> = transaction
        .query_row(
            "SELECT artwork_id FROM history_nodes WHERE id = ?1",
            [history_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage::database_error)?;
    let Some(artwork_id) = artwork_id else {
        return Err(AppError::not_found(
            keys::errors::history::deletion_repository::DELETE_SUBTREE_PRECHECKED,
        ));
    };
    transaction
        .execute(
            "UPDATE history_nodes SET is_checkpoint = 1 WHERE id = ?1",
            [history_id],
        )
        .map_err(storage::database_error)?;
    // 检查点改变链的物化与释放语义，与下面两个入口一样按作品粗粒度失效。
    clear_artwork_verification(&transaction, &artwork_id)?;
    transaction.commit().map_err(storage::database_error)?;
    crate::projection::apply_after_write_history(handle);
    Ok(())
}

/// 取消检查点前需要的信息：唯一子节点与子边反向增量的现状。
pub(crate) struct CheckpointReleasePlan {
    pub(crate) child_id: String,
    /// 子边已有的反向增量（仓库内相对路径、字节数）；为空表示必须现场重建。
    pub(crate) existing_delta: Option<(String, u64)>,
}

/// 只读：判断一个检查点能否取消，以及取消前是否必须重建反向增量。
///
/// 返回 `Ok(None)` 表示该节点本就不是检查点（无操作）。不能取消的情况与
/// [`unmark_checkpoint`] 完全一致：分支 head、分支起点与分叉点必须保留检查点，
/// 该检查点是恢复祖先历史所需的唯一 snapshot 时也不能取消。
pub(crate) fn plan_checkpoint_release(
    handle: &ArtworkHandle,
    history_id: &str,
) -> Result<Option<CheckpointReleasePlan>, AppError> {
    let connection = handle.open_data()?;
    ensure_checkpoint_releasable(&connection, history_id)?;
    let marked: Option<bool> = connection
        .query_row(
            "SELECT is_checkpoint FROM history_nodes WHERE id = ?1",
            [history_id],
            |row| Ok(row.get::<_, i64>(0)? != 0),
        )
        .optional()
        .map_err(storage::database_error)?;
    if !marked.ok_or_else(|| {
        AppError::not_found(keys::errors::history::deletion_repository::DELETE_SUBTREE_PRECHECKED)
    })? {
        return Ok(None);
    }
    let child: Option<(String, String, i64)> = connection
        .query_row(
            "SELECT child.id, edge.delta_path, edge.delta_size
             FROM history_nodes child
             JOIN history_edges edge ON edge.child_history_id = child.id
             WHERE child.parent_id = ?1",
            [history_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(storage::database_error)?;
    let Some((child_id, delta_path, delta_size)) = child else {
        return Err(AppError::not_found(
            keys::errors::history::repository::graph::PLAN_CHECKPOINT_RELEASE,
        ));
    };
    // 记录里的路径可能已经被垃圾扫描删掉（那时边上的路径还没有清空），以磁盘为准：
    // 文件不在就按「需要重建」处理。
    let delta_path = delta_path.trim().to_owned();
    let present = !delta_path.is_empty()
        && handle
            .resolve(&delta_path)
            .map(|path| path.is_file())
            .unwrap_or(false);
    Ok(Some(CheckpointReleasePlan {
        child_id,
        existing_delta: present
            .then(|| (delta_path, u64::try_from(delta_size).unwrap_or_default())),
    }))
}

/// 检查点能否取消的共用判定：被分支或分叉钉住的检查点必须保留，且取消后仍然
/// 要有可用的后代 snapshot，否则这个节点从此无法物化。
fn ensure_checkpoint_releasable(connection: &Connection, history_id: &str) -> Result<(), AppError> {
    let forced: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM branches WHERE head_history_id = ?1 OR created_from_history_id = ?1)
                OR (SELECT COUNT(*) FROM history_nodes WHERE parent_id = ?1) > 1",
            [history_id],
            |row| row.get(0),
        )
        .map_err(storage::database_error)?;
    if forced {
        return Err(AppError::invalid_input(
            keys::errors::history::repository::graph::ENSURE_CHECKPOINT_RELEASABLE,
        ));
    }
    let alternative: bool = connection
        .query_row(
            "WITH RECURSIVE descendants(id) AS (
               SELECT id FROM history_nodes WHERE parent_id = ?1
               UNION ALL SELECT child.id FROM history_nodes child JOIN descendants ON child.parent_id = descendants.id
             ) SELECT EXISTS(SELECT 1 FROM history_nodes WHERE id IN (SELECT id FROM descendants) AND snapshot_path IS NOT NULL)",
            [history_id],
            |row| row.get(0),
        )
        .map_err(storage::database_error)?;
    if !alternative {
        return Err(AppError::internal(
            keys::errors::history::repository::graph::ensure_checkpoint_releasable::CHECKPOINT_ONLY_ANCESTOR_SNAPSHOT,
        ));
    }
    Ok(())
}

/// 取消一个普通检查点，释放其 snapshot 并切回唯一子节点的反向增量。
///
/// `rebuilt_delta` 是调用方在事务外现场重建的增量（仓库内相对路径与字节数）。
/// 提交路径不再为检查点父节点写增量，所以取消时子边通常是空的，必须由
/// `backup::restore::build_reverse_delta` 重新算出一条再进事务；子边已经持有
/// 增量（旧仓库）时传 `None`，直接沿用。
///
/// 返回 `Ok(None)` 表示该节点本就不是检查点（无操作）；返回 `Ok(Some(ids))`
/// 表示已释放，被释放的 snapshot 在同一事务内入队 `pending_file_cleanup`
/// （原因 `history_checkpoint_release`），由调用方在提交成功后重放。
pub(crate) fn unmark_checkpoint(
    handle: &ArtworkHandle,
    history_id: &str,
    rebuilt_delta: Option<(&str, u64)>,
) -> Result<Option<Vec<String>>, AppError> {
    crate::projection::mark_dirty(handle)?;
    let mut connection = handle.open_data()?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    ensure_checkpoint_releasable(&transaction, history_id)?;
    let value: Option<(bool, Option<String>, String)> = transaction
        .query_row(
            "SELECT node.is_checkpoint, node.snapshot_path, node.artwork_id
             FROM history_nodes node WHERE node.id = ?1",
            [history_id],
            |row| Ok((row.get::<_, i64>(0)? != 0, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(storage::database_error)?;
    let (marked, snapshot_path, artwork_id) = value.ok_or_else(|| {
        AppError::not_found(keys::errors::history::deletion_repository::DELETE_SUBTREE_PRECHECKED)
    })?;
    if !marked {
        return Ok(None);
    }
    let child: Option<(String, String)> = transaction
        .query_row(
            "SELECT child.id, edge.delta_path
             FROM history_nodes child
             JOIN history_edges edge ON edge.child_history_id = child.id
             WHERE child.parent_id = ?1",
            [history_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(storage::database_error)?;
    let Some((child_id, edge_delta_path)) = child else {
        return Err(AppError::not_found(
            keys::errors::history::repository::graph::PLAN_CHECKPOINT_RELEASE,
        ));
    };
    let mut cleanup_ids = Vec::new();
    match rebuilt_delta {
        Some((relative, size)) => {
            transaction
                .execute(
                    "UPDATE history_edges SET delta_path = ?2, delta_size = ?3
                     WHERE child_history_id = ?1",
                    params![
                        child_id,
                        relative,
                        i64::try_from(size).map_err(|_| AppError::invalid_input(
                            keys::errors::history::repository::graph::UNMARK_CHECKPOINT
                        ))?
                    ],
                )
                .map_err(storage::database_error)?;
            // 旧路径不再被这条边引用：磁盘上若还留着另一个名字的旧增量，交给清理
            // 账本。同名路径必须排除——重建就落在同一个文件名上，入队会在提交后把
            // 刚写出的增量删掉；路径为空或文件已不存在时也不会入队。
            let previous = edge_delta_path.trim();
            if !previous.is_empty() && previous != relative {
                cleanup_ids.extend(cleanup::enqueue_released_repository_files(
                    &transaction,
                    std::slice::from_ref(&edge_delta_path),
                    "history_checkpoint_delta_replaced",
                )?);
            }
        }
        None if edge_delta_path.trim().is_empty() => {
            return Err(AppError::not_found(
                keys::errors::history::repository::graph::PLAN_CHECKPOINT_RELEASE,
            ));
        }
        None => {}
    }
    transaction
        .execute(
            &format!(
                "UPDATE history_nodes SET
                   is_checkpoint = 0,
                   snapshot_path = NULL,
                   {STORAGE_METADATA_SET}
                 WHERE id = ?1"
            ),
            [history_id],
        )
        .map_err(storage::database_error)?;
    // The released snapshot is replaced by the child edge reverse delta, which
    // the statements above already recorded on this node.
    let stored: Option<String> = transaction
        .query_row(
            "SELECT delta_path FROM history_nodes WHERE id = ?1",
            [history_id],
            |row| row.get(0),
        )
        .map_err(storage::database_error)?;
    if stored.is_none() {
        return Err(AppError::internal(
            keys::errors::history::repository::graph::unmark_checkpoint::REGISTER_DELTA_STORAGE_FAILED,
        ));
    }
    if let Some(relative) = snapshot_path {
        cleanup_ids.extend(cleanup::enqueue_released_repository_files(
            &transaction,
            &[relative],
            "history_checkpoint_release",
        )?);
    }
    // 取消检查点把 snapshot 换回反向增量，按作品粗粒度失效校验状态。
    clear_artwork_verification(&transaction, &artwork_id)?;
    transaction.commit().map_err(storage::database_error)?;
    crate::projection::apply_after_write_history(handle);
    Ok(Some(cleanup_ids))
}

pub(crate) fn compaction_target(
    handle: &ArtworkHandle,
    history_id: &str,
) -> Result<CompactionTarget, AppError> {
    let connection = handle.open_data()?;
    let row: Option<(String, Option<String>, String, bool, i64)> = connection
        .query_row(
            "SELECT node.artwork_id, node.parent_id, child.id, node.is_checkpoint,
                    (SELECT COUNT(*) FROM history_nodes child_count WHERE child_count.parent_id = node.id)
             FROM history_nodes node
             JOIN history_nodes child ON child.parent_id = node.id
             WHERE node.id = ?1
             AND NOT EXISTS (SELECT 1 FROM history_nodes sibling WHERE sibling.parent_id = node.id AND sibling.id <> child.id)
             AND NOT EXISTS (SELECT 1 FROM branches WHERE head_history_id = node.id OR created_from_history_id = node.id)
             AND NOT EXISTS (SELECT 1 FROM final_artifacts WHERE history_id = node.id)",
            [history_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get::<_, i64>(3)? != 0,
                    row.get(4)?,
                ))
            },
        )
        .optional()
        .map_err(storage::database_error)?;
    let (artwork_id, parent_id, child_id, checkpoint, count) = row.ok_or_else(|| {
        AppError::internal(keys::errors::history::repository::graph::COMPACTION_TARGET)
    })?;
    if parent_id.is_none() || checkpoint || count != 1 {
        return Err(AppError::internal(
            keys::errors::history::repository::graph::compaction_target::NOT_A_COMPACTABLE_NODE,
        ));
    }
    Ok(CompactionTarget {
        artwork_id,
        node_id: history_id.into(),
        parent_id: parent_id.unwrap(),
        child_id,
    })
}

/// 改接精简后的历史链：把 `target` 的父节点直接连到 `target` 的子节点，删除被
/// 移除的节点与旧边，并登记新的反向 delta。
///
/// 被移除节点与旧边占用的仓库文件不再由调用方在提交后直接删除：在同一事务内
/// 完成引用复查后入队 `pending_file_cleanup`（原因 `history_compaction`），由调用方
/// 在提交成功后重放；返回已入队的 cleanup id。新 delta 已被本事务的边引用，
/// 因此不会被入队。
pub(crate) fn apply_compaction(
    handle: &ArtworkHandle,
    target: &CompactionTarget,
    delta_path: &str,
    delta_size: u64,
) -> Result<Vec<String>, AppError> {
    crate::projection::mark_dirty(handle)?;
    let mut connection = handle.open_data()?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    let valid: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM history_nodes WHERE id = ?1 AND parent_id = ?2)
         AND EXISTS(SELECT 1 FROM history_nodes WHERE id = ?3 AND parent_id = ?1)",
            params![target.node_id, target.parent_id, target.child_id],
            |row| row.get(0),
        )
        .map_err(storage::database_error)?;
    if !valid {
        return Err(AppError::internal(
            keys::errors::history::repository::graph::APPLY_COMPACTION,
        ));
    }
    let mut paths = Vec::new();
    let mut statement = transaction
        .prepare(
            "SELECT snapshot_path FROM history_nodes WHERE id = ?1
         UNION ALL SELECT delta_path FROM history_edges WHERE child_history_id = ?1
         UNION ALL SELECT delta_path FROM history_nodes WHERE id = ?1 AND delta_path IS NOT NULL
         UNION ALL SELECT delta_path FROM history_edges WHERE child_history_id = ?2",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map(params![target.node_id, target.child_id], |row| {
            row.get::<_, Option<String>>(0)
        })
        .map_err(storage::database_error)?;
    for row in rows {
        if let Some(path) = row.map_err(storage::database_error)? {
            paths.push(path);
        }
    }
    drop(statement);
    transaction
        .execute(
            "UPDATE history_nodes SET parent_id = ?2 WHERE id = ?1",
            params![target.child_id, target.parent_id],
        )
        .map_err(storage::database_error)?;
    transaction
        .execute(
            "DELETE FROM history_edges WHERE child_history_id = ?1",
            [&target.child_id],
        )
        .map_err(storage::database_error)?;
    transaction.execute(
        "INSERT INTO history_edges (child_history_id, parent_history_id, delta_path, delta_size) VALUES (?1, ?2, ?3, ?4)",
        params![target.child_id, target.parent_id, delta_path, i64::try_from(delta_size).map_err(|_| AppError::invalid_input(keys::errors::history::repository::graph::apply_compaction::COMPACTION_DELTA_SIZE_OUT_OF_RANGE))?]
    ).map_err(storage::database_error)?;
    transaction
        .execute("DELETE FROM history_nodes WHERE id = ?1", [&target.node_id])
        .map_err(storage::database_error)?;
    // The new reverse delta reconstructs the removed node's parent from its
    // child, so the parent now owns the refreshed storage metadata. The child is
    // refreshed as well because earlier builds wrote the delta size onto it.
    refresh_storage_metadata(&transaction, &target.parent_id)?;
    refresh_storage_metadata(&transaction, &target.child_id)?;
    let cleanup_ids =
        cleanup::enqueue_released_repository_files(&transaction, &paths, "history_compaction")?;
    // 改接后子节点及其后续节点都通过新的反向 delta 物化，按作品粗粒度失效。
    clear_artwork_verification(&transaction, &target.artwork_id)?;
    transaction.commit().map_err(storage::database_error)?;
    crate::projection::apply_after_write_history(handle);
    Ok(cleanup_ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::test_support::{queued_paths, HistoryFixture};
    use crate::history::SourceBaseline;

    #[test]
    fn node_source_path_follows_the_branch_work_file() {
        let fixture = HistoryFixture::new();
        fixture.commit_node(&fixture.main_branch_id, "node", None, 1);

        let path = node_source_path(&fixture.handle(), "node")
            .unwrap()
            .unwrap();
        assert!(path.ends_with("main.psd"), "{path}");
        // 未知节点没有工作文件可回查，调用方据此按「不支持预览」处理。
        assert!(node_source_path(&fixture.handle(), "missing")
            .unwrap()
            .is_none());
    }

    #[test]
    fn only_a_checkpoint_parent_may_commit_without_a_reverse_delta() {
        let fixture = HistoryFixture::new();
        fixture.commit_node(&fixture.main_branch_id, "root", None, 1);
        mark_checkpoint(&fixture.handle(), "root").unwrap();

        commit(
            &fixture.handle(),
            HistoryCommit {
                id: "child-a",
                branch_id: &fixture.main_branch_id,
                parent_id: Some("root"),
                title: "child-a",
                note: "",
                commit_kind: "manual",
                created_ms: 2,
                logical_size: 1,
                chunk_file_size: 1,
                sha256: &format!("{:064X}", 2),
                chunk_count: 1,
                snapshot_path: "artworks/child-a.snapshot",
                delta_path: None,
                delta_size: None,
                source_baseline: None,
                thumbnail: None,
                thumbnail_version: None,
            },
        )
        .unwrap();
        let edge: (String, i64) = storage::open_repository(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT delta_path, delta_size FROM history_edges WHERE child_history_id = 'child-a'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(edge, (String::new(), 0), "检查点父节点的边应留空");
        assert!(checkpoint_snapshot_holder(&fixture.handle(), "root").unwrap());

        let rejected = commit(
            &fixture.handle(),
            HistoryCommit {
                id: "child-b",
                branch_id: &fixture.main_branch_id,
                parent_id: Some("child-a"),
                title: "child-b",
                note: "",
                commit_kind: "manual",
                created_ms: 3,
                logical_size: 1,
                chunk_file_size: 1,
                sha256: &format!("{:064X}", 3),
                chunk_count: 1,
                snapshot_path: "artworks/child-b.snapshot",
                delta_path: None,
                delta_size: None,
                source_baseline: None,
                thumbnail: None,
                thumbnail_version: None,
            },
        )
        .unwrap_err();
        assert!(rejected.contains_key(keys::errors::history::repository::graph::commit::NON_ROOT_NODE_MISSING_REVERSE_DELTA), "{rejected}");
    }

    /// 提交事务只在调用方给出基线时覆盖工作文件两列：没给就保持原值，给出但读不到
    /// 指纹时写 NULL，让快速检查自然退回全量。
    #[test]
    fn commit_writes_the_source_baseline_only_when_given() {
        let fixture = HistoryFixture::new();
        let handle = fixture.handle();
        handle
            .open_data()
            .unwrap()
            .execute(
                "UPDATE branches SET last_source_size = 11, last_source_modified_ms = 22
                 WHERE id = ?1",
                [&fixture.main_branch_id],
            )
            .unwrap();

        // 夹具默认不带基线：两列必须原样保留。
        fixture.commit_node(&fixture.main_branch_id, "root", None, 1);
        assert_eq!(
            stored_baseline(&handle, &fixture.main_branch_id),
            (Some(11), Some(22))
        );

        // 带基线但读不到指纹：大小被覆盖，指纹清空。
        commit(
            &handle,
            HistoryCommit {
                id: "child",
                branch_id: &fixture.main_branch_id,
                parent_id: Some("root"),
                title: "child",
                note: "",
                commit_kind: "manual",
                created_ms: 2,
                logical_size: 1,
                chunk_file_size: 1,
                sha256: &format!("{:064X}", 2),
                chunk_count: 1,
                snapshot_path: "artworks/child.snapshot",
                delta_path: Some("artworks/child-to-root.delta"),
                delta_size: Some(1),
                source_baseline: Some(SourceBaseline {
                    size: 96,
                    fingerprint: None,
                }),
                thumbnail: None,
                thumbnail_version: None,
            },
        )
        .unwrap();
        assert_eq!(
            stored_baseline(&handle, &fixture.main_branch_id),
            (Some(96), None)
        );

        // 指纹可读时两列一起覆盖。
        commit(
            &handle,
            HistoryCommit {
                id: "grandchild",
                branch_id: &fixture.main_branch_id,
                parent_id: Some("child"),
                title: "grandchild",
                note: "",
                commit_kind: "manual",
                created_ms: 3,
                logical_size: 1,
                chunk_file_size: 1,
                sha256: &format!("{:064X}", 3),
                chunk_count: 1,
                snapshot_path: "artworks/grandchild.snapshot",
                delta_path: Some("artworks/grandchild-to-child.delta"),
                delta_size: Some(1),
                source_baseline: Some(SourceBaseline {
                    size: 128,
                    fingerprint: Some(7),
                }),
                thumbnail: None,
                thumbnail_version: None,
            },
        )
        .unwrap();
        assert_eq!(
            stored_baseline(&handle, &fixture.main_branch_id),
            (Some(128), Some(7))
        );
    }

    fn stored_baseline(handle: &ArtworkHandle, branch_id: &str) -> (Option<i64>, Option<i64>) {
        handle
            .open_data()
            .unwrap()
            .query_row(
                "SELECT last_source_size, last_source_modified_ms FROM branches WHERE id = ?1",
                [branch_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    #[test]
    fn compaction_atomically_rewires_child_and_edge() {
        let fixture = HistoryFixture::new();
        fixture.commit_node(&fixture.main_branch_id, "root", None, 1);
        fixture.commit_node(&fixture.main_branch_id, "middle", Some("root"), 2);
        fixture.commit_node(&fixture.main_branch_id, "child", Some("middle"), 3);
        let target = compaction_target(&fixture.handle(), "middle").unwrap();

        let cleanup_ids = apply_compaction(
            &fixture.handle(),
            &target,
            "artworks/child-to-root.delta",
            9,
        )
        .unwrap();

        let connection = storage::open_repository(&fixture.root).unwrap();
        let child: (Option<String>, Option<String>, i64) = connection
            .query_row(
                "SELECT parent_id, delta_path, chunk_file_size FROM history_nodes WHERE id = 'child'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        let parent: (String, i64) = connection
            .query_row(
                "SELECT delta_path, chunk_file_size FROM history_nodes WHERE id = 'root'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let edge: (String, String, i64) = connection
            .query_row(
                "SELECT parent_history_id, delta_path, delta_size
                 FROM history_edges WHERE child_history_id = 'child'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        let middle_exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM history_nodes WHERE id = 'middle')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(child.0.as_deref(), Some("root"));
        // The child owns a snapshot, so compaction must not replace its storage
        // metadata with the new reverse delta that reconstructs its parent.
        assert_eq!(child.1, None);
        assert_eq!(child.2, 1);
        // The removed node's parent is reconstructed from the new delta.
        assert_eq!(parent, ("artworks/child-to-root.delta".into(), 9));
        assert_eq!(
            edge,
            ("root".into(), "artworks/child-to-root.delta".into(), 9)
        );
        assert!(!middle_exists);
        // 被移除节点与旧边占用的文件在事务内入队，等待调用方提交后重放；
        // 新 delta 已被本事务的边引用，因此不入队。
        assert!(!cleanup_ids.is_empty());
        let queued = queued_paths(&fixture.root);
        assert!(queued
            .iter()
            .any(|path| path == "artworks/middle-to-root.delta"));
        assert!(queued
            .iter()
            .any(|path| path == "artworks/child-to-middle.delta"));
        assert!(queued.iter().any(|path| path == "artworks/middle.snapshot"));
        assert!(!queued
            .iter()
            .any(|path| path == "artworks/child-to-root.delta"));
    }

    #[test]
    fn compaction_refreshes_storage_metadata_without_snapshots() {
        let fixture = HistoryFixture::new();
        fixture.commit_node(&fixture.main_branch_id, "root", None, 1);
        fixture.commit_node(&fixture.main_branch_id, "middle", Some("root"), 2);
        fixture.commit_node(&fixture.main_branch_id, "child", Some("middle"), 3);
        // Compact the older pair first so both the parent and the child lose
        // their snapshots, which is the state that previously kept stale sizes.
        let inner = compaction_target(&fixture.handle(), "middle").unwrap();
        apply_compaction(&fixture.handle(), &inner, "artworks/child-to-root.delta", 9).unwrap();
        fixture.commit_node(&fixture.main_branch_id, "head", Some("child"), 4);
        let target = compaction_target(&fixture.handle(), "child").unwrap();

        apply_compaction(
            &fixture.handle(),
            &target,
            "artworks/head-to-root.delta",
            21,
        )
        .unwrap();

        let connection = storage::open_repository(&fixture.root).unwrap();
        let rows = {
            let mut statement = connection
                .prepare("SELECT id, delta_path, chunk_file_size FROM history_nodes ORDER BY id")
                .unwrap();
            statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };

        assert_eq!(
            rows,
            vec![
                // The head still owns a snapshot, so it keeps its size and the
                // snapshot-less legacy delta path stays empty.
                ("head".into(), None, 1),
                (
                    "root".into(),
                    Some("artworks/head-to-root.delta".into()),
                    21
                ),
            ]
        );
    }
}
