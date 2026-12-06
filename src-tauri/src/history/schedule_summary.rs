//! 根库 `repository_meta` 里的每作品调度摘要：最近历史写入时间与最旧待校验时间。
//!
//! 后台调度与空闲校验原本要逐个打开作品库才能回答「仓库最近一次历史写入是什么时候」
//! 与「有没有作品还有待校验节点」。这两项摘要与业务权威数据（历史节点、校验状态）
//! 都只存在于作品库，这里把它们按作品各存一行到根库 `repository_meta`，让枚举阶段
//! 只读根库就能判断候选，命中后再按原流程打开对应作品库确认。
//!
//! 摘要只回答「可能有候选」：缺行时按「未知」处理，读侧一律按可能有候选保守放行，
//! 绝不会因为标记写失败或旧仓库没有这一行而漏掉校验或漏掉静默判定。摘要由历史写入
//! （提交、删除、精简、重置、导入、认领）与校验完成时回写，写失败只记日志、不阻塞
//! 业务写入——重算失败时尽力把该行标成独立的「未知」值，读侧同样按可能有候选处理，
//! 不会把旧值「无待校验」误当成确定结论；下一次写入或重放会把它改准。

use std::{collections::HashMap, path::Path};

use rusqlite::{params, Connection};

use crate::storage::{self, ArtworkHandle};

/// 摘要行键前缀；完整键是 `schedule_summary:<artwork_id>`。
const SUMMARY_PREFIX: &str = "schedule_summary:";

/// 一个作品的调度摘要。两项都可为空：作品还没有任何历史节点，或没有待校验节点。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ArtworkScheduleSummary {
    /// 最新历史节点的 `created_ms`；没有节点时为空。
    pub(crate) history_write_ms: Option<i64>,
    /// 最旧待校验节点（`verified_ms IS NULL AND verify_error IS NULL`）的 `created_ms`；
    /// 没有待校验节点时为空。
    pub(crate) verify_pending_ms: Option<i64>,
    /// 摘要回写失败、来不及按作品库重算：不知道有没有待校验节点。读侧按「可能有候选」
    /// 保守处理；下一次历史写入或校验回写会把它改成确定值。
    pub(crate) unknown: bool,
}

/// 摘要行被标记为「未知」时的值；与两行数字格式互斥。
const UNKNOWN_VALUE: &str = "unknown";

fn summary_key(artwork_id: &str) -> String {
    format!("{SUMMARY_PREFIX}{artwork_id}")
}

fn encode_opt(value: Option<i64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn encode(summary: &ArtworkScheduleSummary) -> String {
    if summary.unknown {
        return UNKNOWN_VALUE.to_owned();
    }
    format!(
        "{}\n{}",
        encode_opt(summary.history_write_ms),
        encode_opt(summary.verify_pending_ms)
    )
}

fn decode(value: &str) -> ArtworkScheduleSummary {
    if value.trim() == UNKNOWN_VALUE {
        return ArtworkScheduleSummary {
            unknown: true,
            ..ArtworkScheduleSummary::default()
        };
    }
    let mut lines = value.split('\n');
    let history_write_ms = lines.next().and_then(|line| line.trim().parse().ok());
    let verify_pending_ms = lines.next().and_then(|line| line.trim().parse().ok());
    ArtworkScheduleSummary {
        history_write_ms,
        verify_pending_ms,
        unknown: false,
    }
}

/// 从一个作品库连接推导摘要：最新历史写入时间与最旧待校验时间。
///
/// 只在作品库（v7 每作品一库）上调用；v6 单库把所有作品的历史混在一张表里，不走摘要。
pub(crate) fn compute(connection: &Connection) -> Result<ArtworkScheduleSummary, String> {
    let history_write_ms: Option<i64> = connection
        .query_row("SELECT MAX(created_ms) FROM history_nodes", [], |row| {
            row.get(0)
        })
        .map_err(storage::database_error)?;
    let verify_pending_ms: Option<i64> = connection
        .query_row(
            "SELECT MIN(created_ms) FROM history_nodes
             WHERE verified_ms IS NULL AND verify_error IS NULL",
            [],
            |row| row.get(0),
        )
        .map_err(storage::database_error)?;
    Ok(ArtworkScheduleSummary {
        history_write_ms,
        verify_pending_ms,
        unknown: false,
    })
}

/// 在根库连接上写入（幂等 upsert）一个作品的摘要。
///
/// 也能直接传调用方的事务（`&Transaction` 解引用到连接）：投影重放在清脏标记的
/// 同一事务里回写摘要，不额外开一次提交。
pub(crate) fn store(
    connection: &Connection,
    artwork_id: &str,
    summary: &ArtworkScheduleSummary,
) -> Result<(), String> {
    connection
        .execute(
            "INSERT INTO repository_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![summary_key(artwork_id), encode(summary)],
        )
        .map_err(storage::database_error)?;
    Ok(())
}

/// 把摘要标成「未知」：读侧按可能有候选处理，直到下一次重算。
pub(crate) fn store_unknown(connection: &Connection, artwork_id: &str) -> Result<(), String> {
    connection
        .execute(
            "INSERT INTO repository_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![summary_key(artwork_id), UNKNOWN_VALUE],
        )
        .map_err(storage::database_error)?;
    Ok(())
}

/// 读出根库里全部作品的摘要。键不带前缀或值损坏的条目忽略，交给读侧按「未知」处理。
pub(crate) fn load_all(
    connection: &Connection,
) -> Result<HashMap<String, ArtworkScheduleSummary>, String> {
    let mut statement = connection
        // 前缀里没有通配符：用 GLOB 让 `_` 保持字面值，避免 LIKE 的单字符通配多扫。
        .prepare("SELECT key, value FROM repository_meta WHERE key GLOB 'schedule_summary:*'")
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    let mut summaries = HashMap::with_capacity(rows.len());
    for (key, value) in rows {
        if let Some(artwork_id) = key.strip_prefix(SUMMARY_PREFIX) {
            if !artwork_id.is_empty() {
                summaries.insert(artwork_id.to_owned(), decode(&value));
            }
        }
    }
    Ok(summaries)
}

/// 重算并回写一个作品的摘要：先开作品库取权威值，关闭后再开根库写入。
///
/// 重算失败时尽力把摘要标成「未知」，读侧因此按可能有候选处理；标记本身也失败时
/// 只能保留旧值，调用方照常只记日志、不阻塞业务写入。
pub(crate) fn refresh_for_handle(handle: &ArtworkHandle) -> Result<(), String> {
    if !handle.is_split() {
        return Ok(());
    }
    let computed = (|| {
        let connection = handle.open_data()?;
        compute(&connection)
    })();
    match computed {
        Ok(summary) => {
            let root = storage::open_repository(handle.repository_root())?;
            store(&root, handle.artwork_id(), &summary)
        }
        Err(error) => {
            if let Err(mark_error) = mark_unknown(handle) {
                log::warn!(
                    "作品 {} 的调度摘要重算失败且无法标记未知，保留旧值：{mark_error}",
                    handle.artwork_id()
                );
            }
            Err(error)
        }
    }
}

/// 把作品的摘要标成「未知」：根库小事务，失败只返回错误由调用方记日志。
pub(crate) fn mark_unknown(handle: &ArtworkHandle) -> Result<(), String> {
    if !handle.is_split() {
        return Ok(());
    }
    let root = storage::open_repository(handle.repository_root())?;
    store_unknown(&root, handle.artwork_id())
}

/// 按「仓库根 + 作品 ID」重算摘要，供只拿到 ID 的调用方（空闲校验的空批次）使用。
pub(crate) fn refresh_for_artwork(root: &Path, artwork_id: &str) -> Result<(), String> {
    let handle = ArtworkHandle::new(root, artwork_id)?;
    refresh_for_handle(&handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_populated_summaries_round_trip() {
        assert_eq!(
            decode(&encode(&ArtworkScheduleSummary::default())),
            ArtworkScheduleSummary::default()
        );
        let summary = ArtworkScheduleSummary {
            history_write_ms: Some(42),
            verify_pending_ms: Some(7),
            unknown: false,
        };
        assert_eq!(decode(&encode(&summary)), summary);
        // 只有历史写入、没有待校验节点：第二行留空，不能被解析成 0。
        let summary = ArtworkScheduleSummary {
            history_write_ms: Some(42),
            verify_pending_ms: None,
            unknown: false,
        };
        assert_eq!(decode(&encode(&summary)), summary);
        // 「未知」是独立值：不能被解析成「确定没有待校验」。
        let unknown = ArtworkScheduleSummary {
            unknown: true,
            ..ArtworkScheduleSummary::default()
        };
        assert_eq!(decode(&encode(&unknown)), unknown);
    }
}
