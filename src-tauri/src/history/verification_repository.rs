//! 节点级完整性校验状态：链元数据清单、结论写入与分支派生状态。
//!
//! 本模块只读写 SQLite 图元数据；链的物化、归因与载荷校验在 `backup::restore`。
//! 扫描通过批量写入器提交结论，单节点入口留给只写一个结果的调用方。

use std::{collections::HashMap, path::Path};

use rusqlite::params;

use crate::error::{keys, AppError};
use crate::i18n::{decode_stored, encode_stored, UiText};
use crate::storage::{self, ArtworkHandle};

use super::{
    classify_verify_issue, ArtworkScheduleSummary, NodeVerifyIssue, VerifyChainNode,
    VerifyNodeTarget,
};

/// 一个作品的全部节点的链元数据，之后沿链走完整个作品不再查库。
///
/// `delta_path` 取自节点的入边（`history_edges.child_history_id = id`），与
/// `materialization_chain` 的口径一致：它是「本节点的内容还原出父节点」的反向
/// 增量。空串按「没有增量」处理（检查点父节点名下的合法记账），兼容列只在没有
/// 边记录时兜底。
pub(crate) fn artwork_verification_inventory(
    handle: &ArtworkHandle,
) -> Result<Vec<VerifyChainNode>, AppError> {
    let connection = handle.open_data()?;
    collect_verify_nodes(
        &connection,
        "SELECT node.id, node.parent_id, node.sha256, node.snapshot_path,
                COALESCE(NULLIF(TRIM(edge.delta_path), ''), NULLIF(TRIM(node.delta_path), '')),
                node.created_ms
         FROM history_nodes node
         LEFT JOIN history_edges edge ON edge.child_history_id = node.id
         WHERE node.artwork_id = ?1
         ORDER BY node.created_ms, node.id",
        &[&handle.artwork_id()],
    )
}

/// 单条分支祖先链的节点元数据，字段口径与 [`verification_inventory`] 一致，
/// 只是范围收在该分支 head 到根节点之间。手动重查按这条链走，不读取其它分支。
pub(crate) fn branch_verification_inventory(
    handle: &ArtworkHandle,
    branch_id: &str,
) -> Result<Vec<VerifyChainNode>, AppError> {
    let connection = handle.open_data()?;
    collect_verify_nodes(
        &connection,
        "WITH RECURSIVE ancestors(id) AS (
             SELECT head_history_id FROM branches
             WHERE id = ?1 AND head_history_id IS NOT NULL
             UNION ALL
             SELECT node.parent_id
             FROM history_nodes node JOIN ancestors ON node.id = ancestors.id
             WHERE node.parent_id IS NOT NULL
         )
         SELECT node.id, node.parent_id, node.sha256, node.snapshot_path,
                COALESCE(NULLIF(TRIM(edge.delta_path), ''), NULLIF(TRIM(node.delta_path), '')),
                node.created_ms
         FROM history_nodes node
         JOIN ancestors ON ancestors.id = node.id
         LEFT JOIN history_edges edge ON edge.child_history_id = node.id
         ORDER BY node.created_ms, node.id",
        &[&branch_id],
    )
}

fn collect_verify_nodes(
    connection: &rusqlite::Connection,
    sql: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<Vec<VerifyChainNode>, AppError> {
    let mut statement = connection.prepare(sql).map_err(storage::database_error)?;
    let nodes = statement
        .query_map(params, |row| {
            Ok(VerifyChainNode {
                id: row.get(0)?,
                parent_id: row.get(1)?,
                sha256: row.get(2)?,
                snapshot_path: row.get(3)?,
                delta_path: row.get(4)?,
                created_ms: row.get(5)?,
            })
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(nodes)
}

/// 派生待查集合：未进回收站的作品中，尚未校验且没有失败摘要的历史节点，最多
/// 返回 `limit` 条。
///
/// 按 `created_ms` 最旧优先——最久未读的节点正是 bit rot 风险最高的节点。失败
/// 节点（`verify_error` 非空）退出自动队列，直到被改写或用户手动重查。批次大小
/// 由调用方给进 SQL：待查集合在旧仓库上可能有上万条，没必要整份读进内存再截断。
pub(crate) fn list_pending_verify_nodes(
    root: &Path,
    limit: usize,
) -> Result<Vec<VerifyNodeTarget>, AppError> {
    if storage::is_split_repository(root)? {
        let batch = limit.min(i64::MAX as usize) as i64;
        let mut targets = Vec::new();
        // 与 v6 同口径：回收站里的作品不参与校验，避免为即将删除的节点读取整个链。
        for artwork_id in crate::library::active_artwork_ids(root)? {
            let handle = match ArtworkHandle::new(root, &artwork_id) {
                Ok(handle) => handle,
                Err(_) => continue,
            };
            let connection = match handle.open_data() {
                Ok(connection) => connection,
                Err(error) => {
                    log::warn!("作品 {artwork_id} 的作品库不可用，跳过待校验节点统计：{error}");
                    continue;
                }
            };
            let mut statement = connection
                .prepare(
                    "SELECT artwork_id, id, created_ms
                     FROM history_nodes
                     WHERE verified_ms IS NULL AND verify_error IS NULL
                     ORDER BY created_ms, id
                     LIMIT ?1",
                )
                .map_err(storage::database_error)?;
            let rows = statement
                .query_map([batch], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })
                .map_err(storage::database_error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(storage::database_error)?;
            targets.extend(
                rows.into_iter()
                    .map(|(artwork_id, history_id, created_ms)| {
                        (
                            created_ms,
                            VerifyNodeTarget {
                                artwork_id,
                                history_id,
                            },
                        )
                    }),
            );
        }
        targets.sort_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then_with(|| left.1.history_id.cmp(&right.1.history_id))
        });
        targets.truncate(limit);
        return Ok(targets.into_iter().map(|(_, target)| target).collect());
    }
    let connection = storage::open_repository(root)?;
    let mut statement = connection
        .prepare(&format!(
            "SELECT node.artwork_id, node.id
             FROM history_nodes node
             JOIN library_nodes artwork ON artwork.id = node.artwork_id
             WHERE {}
               AND node.verified_ms IS NULL
               AND node.verify_error IS NULL
             ORDER BY node.created_ms, node.id
             LIMIT ?1",
            crate::projection::artwork_not_trashed("artwork")
        ))
        .map_err(storage::database_error)?;
    let targets = statement
        .query_map([limit], |row| {
            Ok(VerifyNodeTarget {
                artwork_id: row.get(0)?,
                history_id: row.get(1)?,
            })
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(targets)
}

/// 读根库里全部作品的调度摘要；没有摘要行的作品不在返回值里，调用方按「未知」处理。
fn load_summaries(root: &Path) -> Result<HashMap<String, ArtworkScheduleSummary>, AppError> {
    let connection = storage::open_repository(root)?;
    super::schedule_summary::load_all(&connection)
}

/// 有待查节点的作品，按各自最旧待查节点的 `created_ms` 排序（同刻按作品 ID）。
///
/// 空闲校验按作品轮转：批次大小按作品分配，不必为了决定「这一批查谁」而把整仓
/// 的待查节点读进内存。离线或作品库不可用的作品不进入这个列表——它们本来就
/// 取不到结论写入口。
pub(crate) fn pending_verify_artworks(root: &Path) -> Result<Vec<String>, AppError> {
    if storage::is_split_repository(root)? {
        // 只读根库每作品摘要：不再逐作品打开作品库取 `MIN(created_ms)`。缺行与
        // 「未知」都没有可用的最旧时间，按 `None` 排在最前（`Option` 的序即
        // `None < Some`），等 `run_verify_batch` 开库确认后回写摘要；候选命中后
        // 仍由它打开作品库确认。
        let summaries = load_summaries(root)?;
        let mut works: Vec<(Option<i64>, String)> = Vec::new();
        for artwork_id in crate::library::active_artwork_ids(root)? {
            match summaries.get(&artwork_id) {
                // 确定没有待校验节点：不进候选。
                Some(summary) if !summary.unknown && summary.verify_pending_ms.is_none() => {}
                Some(summary) if !summary.unknown => {
                    works.push((summary.verify_pending_ms, artwork_id));
                }
                // 缺行与「未知」：可能含有从未回写或回写失败的候选。
                _ => works.push((None, artwork_id)),
            }
        }
        works.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        return Ok(works
            .into_iter()
            .map(|(_, artwork_id)| artwork_id)
            .collect());
    }
    let connection = storage::open_repository(root)?;
    let mut statement = connection
        .prepare(&format!(
            "SELECT node.artwork_id, MIN(node.created_ms) AS oldest
             FROM history_nodes node
             JOIN library_nodes artwork ON artwork.id = node.artwork_id
             WHERE {}
               AND node.verified_ms IS NULL
               AND node.verify_error IS NULL
             GROUP BY node.artwork_id
             ORDER BY oldest, node.artwork_id",
            crate::projection::artwork_not_trashed("artwork")
        ))
        .map_err(storage::database_error)?;
    let mut works = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    works.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.cmp(&right.0)));
    Ok(works
        .into_iter()
        .map(|(artwork_id, _)| artwork_id)
        .collect())
}

/// 「有没有作品还有待校验节点」的快速判定。
///
/// 只读根库每作品摘要，不打开作品库；缺行（旧仓库或摘要从未回写）与回写失败留下的
/// 「未知」都按「可能有候选」保守返回 `true`。它只用于调度器决定是否进入空闲校验，
/// 真正校验哪些作品仍由 [`pending_verify_artworks`] 与 `run_verify_batch` 打开作品库确认。
pub(crate) fn has_pending_verify_nodes(root: &Path) -> Result<bool, AppError> {
    if storage::is_split_repository(root)? {
        let summaries = load_summaries(root)?;
        for artwork_id in crate::library::active_artwork_ids(root)? {
            match summaries.get(&artwork_id) {
                // 只有「确定没有待校验」才跳过；缺行与回写失败留下的「未知」都按
                // 可能有候选放行。
                Some(summary) if !summary.unknown && summary.verify_pending_ms.is_none() => {
                    continue
                }
                _ => return Ok(true),
            }
        }
        return Ok(false);
    }
    Ok(!list_pending_verify_nodes(root, 1)?.is_empty())
}

/// 单个作品的待查节点（最旧优先，最多 `limit` 条），口径与
/// [`list_pending_verify_nodes`] 相同。
pub(crate) fn list_pending_verify_nodes_for_artwork(
    root: &Path,
    artwork_id: &str,
    limit: usize,
) -> Result<Vec<VerifyNodeTarget>, AppError> {
    let batch = limit.min(i64::MAX as usize) as i64;
    if storage::is_split_repository(root)? {
        let handle = ArtworkHandle::new(root, artwork_id)?;
        let connection = handle.open_data()?;
        let mut statement = connection
            .prepare(
                "SELECT artwork_id, id FROM history_nodes
                 WHERE verified_ms IS NULL AND verify_error IS NULL
                 ORDER BY created_ms, id
                 LIMIT ?1",
            )
            .map_err(storage::database_error)?;
        let targets = statement
            .query_map([batch], |row| {
                Ok(VerifyNodeTarget {
                    artwork_id: row.get(0)?,
                    history_id: row.get(1)?,
                })
            })
            .map_err(storage::database_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(storage::database_error)?;
        return Ok(targets);
    }
    let connection = storage::open_repository(root)?;
    let mut statement = connection
        .prepare(&format!(
            "SELECT node.artwork_id, node.id
             FROM history_nodes node
             JOIN library_nodes artwork ON artwork.id = node.artwork_id
             WHERE {}
               AND node.artwork_id = ?1
               AND node.verified_ms IS NULL
               AND node.verify_error IS NULL
             ORDER BY node.created_ms, node.id
             LIMIT ?2",
            crate::projection::artwork_not_trashed("artwork")
        ))
        .map_err(storage::database_error)?;
    let targets = statement
        .query_map(params![artwork_id, batch], |row| {
            Ok(VerifyNodeTarget {
                artwork_id: row.get(0)?,
                history_id: row.get(1)?,
            })
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(targets)
}

/// 与 [`list_pending_verify_nodes`] 同一口径的只读计数，供设置页展示。
pub(crate) fn count_pending_verify_nodes(root: &Path) -> Result<usize, AppError> {
    if storage::is_split_repository(root)? {
        let mut total = 0usize;
        for artwork_id in crate::library::active_artwork_ids(root)? {
            let handle = match ArtworkHandle::new(root, &artwork_id) {
                Ok(handle) => handle,
                Err(_) => continue,
            };
            let connection = match handle.open_data() {
                Ok(connection) => connection,
                Err(_) => continue,
            };
            let count: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM history_nodes
                     WHERE verified_ms IS NULL AND verify_error IS NULL",
                    [],
                    |row| row.get(0),
                )
                .map_err(storage::database_error)?;
            total = total.saturating_add(usize::try_from(count).unwrap_or(0));
        }
        return Ok(total);
    }
    storage::open_repository(root)?
        .query_row(
            &format!(
                "SELECT COUNT(*)
             FROM history_nodes node
             JOIN library_nodes artwork ON artwork.id = node.artwork_id
             WHERE {}
               AND node.verified_ms IS NULL
               AND node.verify_error IS NULL",
                crate::projection::artwork_not_trashed("artwork")
            ),
            [],
            |row| row.get(0),
        )
        .map_err(storage::database_error)
}

/// 清除整条分支链的失败摘要，使这些节点重新进入自动队列；已通过校验的状态保留。
pub(crate) fn clear_branch_verify_errors(
    handle: &ArtworkHandle,
    branch_id: &str,
) -> Result<(), AppError> {
    let connection = handle.open_data()?;
    let exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM branches WHERE id = ?1)",
            [branch_id],
            |row| row.get(0),
        )
        .map_err(storage::database_error)?;
    if !exists {
        return Err(AppError::not_found(
            keys::errors::authenticity::repository::DEFAULT_CONFIG,
        ));
    }
    connection
        .execute(
            "WITH RECURSIVE ancestors(id) AS (
               SELECT head_history_id FROM branches
               WHERE id = ?1 AND head_history_id IS NOT NULL
               UNION ALL
               SELECT node.parent_id
               FROM history_nodes node JOIN ancestors ON node.id = ancestors.id
               WHERE node.parent_id IS NOT NULL
             )
             UPDATE history_nodes SET verify_error = NULL
             WHERE id IN (SELECT id FROM ancestors)",
            [branch_id],
        )
        .map_err(storage::database_error)?;
    drop(connection);
    // 清除失败让这些节点重新进入待校验集合：立刻回写摘要，避免调度按旧摘要跳过。
    // 回写失败只记日志（摘要会尽力标成「未知」），节点状态已经清掉，不能把这条
    // 手动重查变成错误。
    if let Err(error) = super::schedule_summary::refresh_for_handle(handle) {
        log::warn!(
            "回写作品 {} 的校验摘要失败，候选按未知处理：{error}",
            handle.artwork_id()
        );
    }
    Ok(())
}

/// 每次批量提交的节点数。全库扫描上千节点时，逐条新建连接与隐式事务会把成本
/// 压在连接与提交上；按批提交只保留一个连接。
const VERIFICATION_BATCH_SIZE: usize = 128;

struct PendingVerification {
    history_id: String,
    verified_ms: Option<i64>,
    verify_error: Option<String>,
}

/// 节点级校验状态的批量写入器。
///
/// 记录先累积，每 [`VERIFICATION_BATCH_SIZE`] 条或调用 [`Self::finish`] 时在一个
/// 事务里提交。扫描被取消时写入器随作用域丢弃，未提交的一批不会落库；已经提交的
/// 批次保留，与「已处理的批次仍然写入」的既有口径一致。
pub(crate) struct VerificationWriter {
    connection: rusqlite::Connection,
    pending: Vec<PendingVerification>,
    /// v7 作品库（拆库）才记目标：校验结论改变待校验集合，收尾时回写根库摘要。
    summary_target: Option<(std::path::PathBuf, String)>,
}

impl VerificationWriter {
    pub(crate) fn open(handle: &ArtworkHandle) -> Result<Self, AppError> {
        let summary_target = handle.is_split().then(|| {
            (
                handle.repository_root().to_path_buf(),
                handle.artwork_id().to_owned(),
            )
        });
        Ok(Self {
            connection: handle.open_data()?,
            pending: Vec::with_capacity(VERIFICATION_BATCH_SIZE),
            summary_target,
        })
    }

    pub(crate) fn record_verified(
        &mut self,
        history_id: &str,
        verified_ms: i64,
    ) -> Result<(), AppError> {
        self.push(PendingVerification {
            history_id: history_id.to_owned(),
            verified_ms: Some(verified_ms),
            verify_error: None,
        })
    }

    pub(crate) fn record_error(
        &mut self,
        history_id: &str,
        error: &UiText,
    ) -> Result<(), AppError> {
        self.push(PendingVerification {
            history_id: history_id.to_owned(),
            verified_ms: None,
            verify_error: Some(encode_stored(error)),
        })
    }

    fn push(&mut self, entry: PendingVerification) -> Result<(), AppError> {
        self.pending.push(entry);
        if self.pending.len() >= VERIFICATION_BATCH_SIZE {
            self.commit_pending()?;
        }
        Ok(())
    }

    fn commit_pending(&mut self) -> Result<(), AppError> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let transaction = self
            .connection
            .transaction()
            .map_err(storage::database_error)?;
        for entry in &self.pending {
            let changed = transaction
                .execute(
                    "UPDATE history_nodes SET verified_ms = ?2, verify_error = ?3 WHERE id = ?1",
                    params![&entry.history_id, entry.verified_ms, entry.verify_error],
                )
                .map_err(storage::database_error)?;
            if changed == 0 {
                return Err(AppError::not_found(
                    keys::errors::history::verification_repository::COMMIT_PENDING,
                )
                .with_param("historyId", &entry.history_id));
            }
        }
        transaction.commit().map_err(storage::database_error)?;
        self.pending.clear();
        Ok(())
    }

    /// 提交最后一批。取消路径不会调用它，因此未完成批次不会落库。
    pub(crate) fn finish(mut self) -> Result<(), AppError> {
        self.commit_pending()?;
        // 校验结论改变待校验集合：按作品库权威值回写根库摘要。失败只记日志——
        // 重算或回写失败都会尽力标成「未知」，读侧按可能有候选处理，下一次历史
        // 写入会把它改准。
        let Some((root, artwork_id)) = self.summary_target.take() else {
            return Ok(());
        };
        let summary = super::schedule_summary::compute(&self.connection);
        // 先释放作品库连接再开根库，避免持有两个库连接时与投影重放交叉。
        drop(self.connection);
        let root_connection = crate::storage::open_repository(&root);
        let result = match (&summary, &root_connection) {
            (Ok(summary), Ok(connection)) => {
                super::schedule_summary::store_or_mark_unknown(connection, &artwork_id, summary)
            }
            // 重算失败同样不能让旧值继续生效：直接标成「未知」。
            (Err(error), Ok(connection)) => {
                super::schedule_summary::mark_unknown_logged(connection, &artwork_id);
                Err(error.clone())
            }
            (_, Err(error)) => Err(AppError::internal(
                keys::errors::history::verification_repository::FINISH,
            )
            .with_text_param("error", error.text())),
        };
        if let Err(error) = result {
            log::warn!("回写作品 {artwork_id} 的校验摘要失败，下一次重算会改准：{error}");
        }
        Ok(())
    }
}

/// 记录一个节点的校验通过；`verify_error` 同时清空。只由测试直接调用，生产路径
/// 走 [`VerificationWriter`]。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn mark_node_verified(
    handle: &ArtworkHandle,
    history_id: &str,
    verified_ms: i64,
) -> Result<(), AppError> {
    record_node_verification(handle, history_id, Some(verified_ms), None)
}

/// 记录一个节点的校验失败；失败节点退出自动队列，直到被改写或手动重查。只由测试
/// 直接调用，生产路径走 [`VerificationWriter`]。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn mark_node_verify_error(
    handle: &ArtworkHandle,
    history_id: &str,
    error: &UiText,
) -> Result<(), AppError> {
    record_node_verification(handle, history_id, None, Some(error))
}

/// 写入节点级校验状态。调用方都在共享运行锁内，节点不可能在校验与写回之间消失，
/// 因此 0 行受影响只可能是 id 不属于本仓库，按错误处理而不是静默忽略。
#[cfg_attr(not(test), allow(dead_code))]
fn record_node_verification(
    handle: &ArtworkHandle,
    history_id: &str,
    verified_ms: Option<i64>,
    error: Option<&UiText>,
) -> Result<(), AppError> {
    let stored = error.map(encode_stored);
    let changed = handle
        .open_data()?
        .execute(
            "UPDATE history_nodes SET verified_ms = ?2, verify_error = ?3 WHERE id = ?1",
            params![history_id, verified_ms, stored],
        )
        .map_err(storage::database_error)?;
    if changed == 0 {
        return Err(AppError::not_found(
            keys::errors::history::repository::storage::STORE_THUMBNAIL,
        )
        .with_param("historyId", history_id));
    }
    Ok(())
}

pub(crate) struct NodeVerificationState {
    parent_id: Option<String>,
    verify_error: Option<UiText>,
    verified_ms: Option<i64>,
}

pub(crate) fn node_verification_states(
    connection: &rusqlite::Connection,
    artwork_id: &str,
) -> Result<HashMap<String, NodeVerificationState>, AppError> {
    let mut statement = connection
        .prepare(
            "SELECT id, parent_id, verify_error, verified_ms
             FROM history_nodes WHERE artwork_id = ?1",
        )
        .map_err(storage::database_error)?;
    let states = statement
        .query_map([artwork_id], |row| {
            let raw: Option<String> = row.get(2)?;
            Ok((
                row.get::<_, String>(0)?,
                NodeVerificationState {
                    parent_id: row.get(1)?,
                    verify_error: raw.as_deref().map(decode_stored),
                    verified_ms: row.get(3)?,
                },
            ))
        })
        .map_err(storage::database_error)?
        .collect::<Result<HashMap<_, _>, _>>()
        .map_err(storage::database_error)?;
    Ok(states)
}

/// 从 head 沿父链派生的分支校验状态。
pub(crate) struct BranchVerification {
    /// 链上第一个「有问题」节点的文案；全部正常时为空。
    pub(crate) error: Option<UiText>,
    /// 链上确认出问题的节点数（丢失/损坏）。摘要只说「无法读取」，计数让界面能说清
    /// 「有几个」。
    pub(crate) failure_count: u32,
    /// 链上「无法检查」的节点数。它们自己的文件未必坏，只是链被更深的坏节点挡住。
    pub(crate) unverifiable_count: u32,
    /// 链上节点里最严重的一类，供界面统一配色。
    pub(crate) issue: Option<NodeVerifyIssue>,
    /// 链上全部节点都通过校验时取最旧的通过时间。
    pub(crate) verified_ms: Option<i64>,
}

/// 从 head 沿父链派生分支的第三态：任一节点 `verify_error` 非空即有问题；否则
/// 全部节点都有 `verified_ms` 时取最旧的通过时间，任一节点未验证则为 NULL。
pub(crate) fn derive_branch_verification(
    head_history_id: Option<&str>,
    nodes: &HashMap<String, NodeVerificationState>,
) -> BranchVerification {
    let Some(mut current) = head_history_id else {
        return BranchVerification {
            error: None,
            failure_count: 0,
            unverifiable_count: 0,
            issue: None,
            verified_ms: None,
        };
    };
    let mut error = None;
    let mut blocked_error = None;
    let mut failure_count = 0_u32;
    let mut unverifiable_count = 0_u32;
    let mut issue: Option<NodeVerifyIssue> = None;
    let mut oldest_verified: Option<i64> = None;
    let mut all_verified = true;
    let mut seen = false;
    while let Some(state) = nodes.get(current) {
        seen = true;
        if let Some(message) = state.verify_error.as_ref() {
            let classified = classify_verify_issue(message);
            // 「无法检查」不是这个节点自己的问题，单独计数：把它算进「无法读取」
            // 会让用户以为坏了 N 个，而实际上可能有 N-1 个只是被别人挡住。
            if classified == NodeVerifyIssue::Unverifiable {
                unverifiable_count += 1;
                blocked_error.get_or_insert_with(|| message.clone());
            } else {
                failure_count += 1;
                error.get_or_insert_with(|| message.clone());
            }
            issue = Some(classified.worst(issue));
        }
        if let Some(verified_ms) = state.verified_ms {
            oldest_verified = Some(match oldest_verified {
                Some(oldest) => oldest.min(verified_ms),
                None => verified_ms,
            });
        } else {
            all_verified = false;
        }
        match state.parent_id.as_deref() {
            Some(parent_id) => current = parent_id,
            None => break,
        }
    }
    let verified_ms = if seen && all_verified {
        oldest_verified
    } else {
        None
    };
    BranchVerification {
        // 优先给出「确认有问题」的那条：被挡住的文案引用的正是它的原因，用户据此
        // 知道先修哪个节点；只有全链都无法检查时才退回到被挡住的文案。
        error: error.or(blocked_error),
        failure_count,
        unverifiable_count,
        issue,
        verified_ms,
    }
}

/// 按作品粗粒度失效校验状态：链文件被改写后，这些节点必须重新物化校验。
pub(crate) fn clear_artwork_verification(
    transaction: &rusqlite::Transaction<'_>,
    artwork_id: &str,
) -> Result<(), AppError> {
    transaction
        .execute(
            "UPDATE history_nodes SET verified_ms = NULL, verify_error = NULL
             WHERE artwork_id = ?1",
            [artwork_id],
        )
        .map_err(storage::database_error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::test_support::HistoryFixture;

    /// 批量写入只在达到阈值或 `finish` 时落库；未提交的记录随写入器丢弃。
    #[test]
    fn verification_writer_commits_in_batches_and_discards_the_rest() {
        let fixture = HistoryFixture::new();
        fixture.commit_node(&fixture.main_branch_id, "root", None, 1);

        let mut writer = VerificationWriter::open(&fixture.handle()).unwrap();
        writer.record_verified("root", 123).unwrap();
        assert_eq!(
            verification_state(&fixture.root),
            (None, None),
            "未 finish 的记录不得落库"
        );
        writer.finish().unwrap();
        assert_eq!(verification_state(&fixture.root), (Some(123), None));

        // 第 128 条触发一次提交；之后累积的一条在丢弃写入器时被放弃。
        let mut writer = VerificationWriter::open(&fixture.handle()).unwrap();
        for _ in 0..VERIFICATION_BATCH_SIZE {
            writer.record_verified("root", 456).unwrap();
        }
        assert_eq!(
            verification_state(&fixture.root),
            (Some(456), None),
            "达到批量阈值时必须提交"
        );
        writer
            .record_error("root", &UiText::legacy("未提交的失败"))
            .unwrap();
        drop(writer);
        assert_eq!(
            verification_state(&fixture.root),
            (Some(456), None),
            "取消路径丢弃未提交批次"
        );
    }

    fn verification_state(root: &Path) -> (Option<i64>, Option<String>) {
        storage::open_repository(root)
            .unwrap()
            .query_row(
                "SELECT verified_ms, verify_error FROM history_nodes WHERE id = 'root'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    /// v7 候选与存在性判定只读根库摘要：缺行按「有候选」放行，回写「无待校验」后
    /// 不再产生候选，且整个过程不依赖打开作品库判断「有没有」。
    #[test]
    fn pending_verify_candidates_and_existence_come_from_root_summaries() {
        use crate::library::test_support::SplitFixture;
        let fixture = SplitFixture::new();
        let insert_node = |created_ms: i64, verified_ms: Option<i64>| {
            fixture
                .artwork_connection(&fixture.artwork_id)
                .execute(
                    "INSERT INTO history_nodes
                       (id, artwork_id, created_on_branch_id, title, created_ms, logical_size,
                        chunk_file_size, sha256, chunk_count, snapshot_path, verified_ms)
                     VALUES (?1, ?2, ?3, 'Node', ?4, 10, 10, ?5, 1, 'artworks/snapshot.lbc', ?6)",
                    rusqlite::params![
                        storage::new_id(),
                        fixture.artwork_id,
                        fixture.branch_id,
                        created_ms,
                        "a".repeat(64),
                        verified_ms
                    ],
                )
                .unwrap();
        };
        insert_node(5, None);

        // 摘要缺行：按「未知 → 可能有候选」保守放行。
        assert!(has_pending_verify_nodes(&fixture.root).unwrap());
        assert_eq!(
            pending_verify_artworks(&fixture.root).unwrap(),
            vec![fixture.artwork_id.clone()]
        );

        // 回写摘要后仍按最旧待校验时间作为候选。
        let handle = storage::ArtworkHandle::new(&fixture.root, &fixture.artwork_id).unwrap();
        crate::history::refresh_schedule_summary(&handle).unwrap();
        assert_eq!(
            pending_verify_artworks(&fixture.root).unwrap(),
            vec![fixture.artwork_id.clone()]
        );

        // 节点标记已校验并回写：待校验集合清空，存在性判定为否。
        fixture
            .artwork_connection(&fixture.artwork_id)
            .execute(
                "UPDATE history_nodes SET verified_ms = 9 WHERE created_ms = 5",
                [],
            )
            .unwrap();
        crate::history::refresh_schedule_summary(&handle).unwrap();
        assert!(pending_verify_artworks(&fixture.root).unwrap().is_empty());
        assert!(!has_pending_verify_nodes(&fixture.root).unwrap());

        // 回写失败留下的「未知」不能被当成「确定没有」：仍按有候选处理。
        super::super::schedule_summary::store_unknown(
            &fixture.root_connection(),
            &fixture.artwork_id,
        )
        .unwrap();
        assert!(has_pending_verify_nodes(&fixture.root).unwrap());
        assert_eq!(
            pending_verify_artworks(&fixture.root).unwrap(),
            vec![fixture.artwork_id.clone()]
        );
    }
}
