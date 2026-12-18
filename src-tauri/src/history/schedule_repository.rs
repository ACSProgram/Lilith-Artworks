//! 调度器与分支状态：自动检查元数据、失败/跳过记录、通知与快速检查基线。
//!
//! 这里的写入都只影响分支状态行，不改历史图；调度候选查询与「已启用工作文件数」
//! 共用同一套启用条件。过期备份的图操作不在这里，走 `repository` / `backup`。

use std::{collections::HashSet, path::Path};

use rusqlite::{params, OptionalExtension};

use crate::error::{keys, AppError};
use crate::i18n::{decode_stored, encode_stored, UiText};
use crate::storage::{self, ArtworkHandle};

use super::{BackupDisableNoticeTarget, CheckMode, ScheduledBranch};

pub(crate) fn mark_unchanged(
    handle: &ArtworkHandle,
    branch_id: &str,
    checked_ms: i64,
) -> Result<(), AppError> {
    crate::projection::mark_dirty(handle)?;
    handle
        .open_data()?
        .execute(
            "UPDATE branches SET last_check_ms = ?2, last_success_ms = ?2, last_error = NULL,
                consecutive_backup_failures = 0, backup_retry_at_ms = NULL, updated_ms = ?2
             WHERE id = ?1",
            params![branch_id, checked_ms],
        )
        .map_err(storage::database_error)?;
    crate::projection::apply_after_write(handle);
    Ok(())
}

/// 记录一次成功自动检查的耗时与方式。只由调度器在成功路径调用；失败、取消与
/// 让位不写，避免把半途而废的检查当成代价依据。
pub(crate) fn record_check_result(
    handle: &ArtworkHandle,
    branch_id: &str,
    elapsed_ms: i64,
    mode: CheckMode,
) -> Result<(), AppError> {
    // 只有快速命中代表「这次又是靠指纹放过的」，计数递增；任何一次全量
    // （内容包括变化、快速检查退回全量或主动强制确认）都完整读过文件，
    // 盲区归零。
    let quick = i64::from(mode == CheckMode::Quick);
    crate::projection::mark_dirty(handle)?;
    handle
        .open_data()?
        .execute(
            "UPDATE branches SET
                last_check_elapsed_ms = ?2,
                last_check_mode = ?3,
                quick_hit_count = CASE WHEN ?4 <> 0 THEN quick_hit_count + 1 ELSE 0 END
             WHERE id = ?1",
            params![branch_id, elapsed_ms.max(0), mode.as_str(), quick],
        )
        .map_err(storage::database_error)?;
    crate::projection::apply_after_write(handle);
    Ok(())
}

/// 读取上次全量检查成功后记录的工作文件元数据。
/// `last_source_size` 为 NULL 表示还没有可信任的基线，快速检查必须退回全量。
pub(crate) fn load_source_metadata(
    handle: &ArtworkHandle,
    branch_id: &str,
) -> Result<Option<(i64, Option<i64>)>, AppError> {
    Ok(handle
        .open_data()?
        .query_row(
            "SELECT last_source_size, last_source_modified_ms FROM branches WHERE id = ?1",
            [branch_id],
            |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, Option<i64>>(1)?)),
        )
        .optional()
        .map_err(storage::database_error)?
        .and_then(|(size, modified)| size.map(|value| (value, modified))))
}

/// 全量检查确认内容与 head 一致后，记录工作文件的大小与修改时间作为快速检查的基线。
///
/// 调用方在此前已完整读过整份工作文件，因此同一条 UPDATE 把连续快速命中计数清零：
/// 下一次自动检查从零重新积累，不再为已经全量确认过的内容计费。
pub(crate) fn record_source_metadata(
    handle: &ArtworkHandle,
    branch_id: &str,
    length: u64,
    modified_ms: Option<i64>,
) -> Result<(), AppError> {
    crate::projection::mark_dirty(handle)?;
    handle
        .open_data()?
        .execute(
            "UPDATE branches SET last_source_size = ?2, last_source_modified_ms = ?3,
                quick_hit_count = 0
             WHERE id = ?1",
            params![
                branch_id,
                i64::try_from(length).map_err(|_| AppError::invalid_input(
                    keys::errors::history::schedule_repository::RECORD_SOURCE_METADATA
                ))?,
                modified_ms
            ],
        )
        .map_err(storage::database_error)?;
    crate::projection::apply_after_write(handle);
    Ok(())
}

/// 分支状态写入的两种语义。
///
/// 两者都会写 `last_error`，但退避、连续失败计数与自动备份开关的后果不同：
/// 把「路径不参与无人值守」误当成一次失败会累计到自动关闭。手动提交失败不写
/// `last_error`（它只描述自动备份），因此没有对应变体；入口只有一个，语义由
/// 调用方显式选择。
pub(crate) enum BranchFailure<'a> {
    /// 自动备份失败：写错误、递增失败数、写重试时间，第 5 次连续失败时关闭。
    Automatic { error: &'a AppError, failed_ms: i64 },
    /// 工作文件位于网络位置或设备命名空间：写原因、清零失败与重试，不关闭自动备份。
    Ineligible { reason: &'a UiText },
}

/// 写入一次分支状态。只有 [`BranchFailure::Automatic`] 返回「本次是否关闭了自动备份」。
pub(crate) fn record_branch_failure(
    handle: &ArtworkHandle,
    branch_id: &str,
    failure: BranchFailure<'_>,
) -> Result<bool, AppError> {
    match failure {
        BranchFailure::Ineligible { reason } => {
            // 原因未变时不写库：调度器每轮都会调用，不能因此产生写入。先读一次再决定
            // 是否置脏，避免「没有待投影行」的轮次白写一次根库标记。
            let connection = handle.open_data()?;
            let current: Option<Option<String>> = connection
                .query_row(
                    "SELECT last_error FROM branches WHERE id = ?1",
                    [branch_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage::database_error)?;
            let stored = encode_stored(reason);
            let unchanged = match current {
                None => true,
                Some(Some(value)) => decode_stored(&value) == *reason,
                Some(None) => false,
            };
            if unchanged {
                return Ok(false);
            }
            crate::projection::mark_dirty(handle)?;
            connection
                .execute(
                    "UPDATE branches SET last_error = ?2, consecutive_backup_failures = 0,
                        backup_retry_at_ms = NULL
                     WHERE id = ?1 AND (last_error IS NULL OR last_error <> ?2)",
                    params![branch_id, stored],
                )
                .map_err(storage::database_error)?;
            crate::projection::apply_after_write(handle);
            Ok(false)
        }
        BranchFailure::Automatic { error, failed_ms } => {
            crate::projection::mark_dirty(handle)?;
            const MAX_CONSECUTIVE_FAILURES: u32 = 5;
            let mut connection = handle.open_data()?;
            let transaction = connection.transaction().map_err(storage::database_error)?;
            let (previous_failures, interval_minutes): (u32, u32) = transaction
                .query_row(
                    "SELECT consecutive_backup_failures, backup_interval_minutes
                     FROM branches WHERE id = ?1",
                    [branch_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(storage::database_error)?;
            let failures = previous_failures.saturating_add(1);
            let disabled = failures >= MAX_CONSECUTIVE_FAILURES;
            let retry_minutes = match failures {
                1 => 1,
                2 => interval_minutes.div_ceil(4),
                3 => interval_minutes.div_ceil(2),
                _ => interval_minutes,
            };
            let retry_at_ms = (!disabled)
                .then(|| failed_ms.saturating_add(i64::from(retry_minutes).saturating_mul(60_000)));
            let stored = encode_stored(error.text());
            transaction
                .execute(
                    "UPDATE branches
                     SET last_error = ?2, consecutive_backup_failures = ?3,
                         backup_retry_at_ms = ?4,
                         backup_enabled = CASE WHEN ?5 <> 0 THEN 0 ELSE backup_enabled END,
                         backup_disable_notice_pending = CASE WHEN ?5 <> 0 THEN 1 ELSE backup_disable_notice_pending END,
                         updated_ms = ?6
                     WHERE id = ?1",
                    params![
                        branch_id,
                        stored,
                        failures,
                        retry_at_ms,
                        i64::from(disabled),
                        failed_ms
                    ],
                )
                .map_err(storage::database_error)?;
            transaction.commit().map_err(storage::database_error)?;
            crate::projection::apply_after_write(handle);
            Ok(disabled)
        }
    }
}

pub(crate) fn acknowledge_backup_disable_notices(
    root: &Path,
    artwork_ids: &[String],
) -> Result<(), AppError> {
    if storage::is_split_repository(root)? {
        for artwork_id in artwork_ids {
            let handle = ArtworkHandle::new(root, artwork_id)?;
            crate::projection::mark_dirty(&handle)?;
            let connection = handle.open_data()?;
            connection
                .execute(
                    "UPDATE branches SET backup_disable_notice_pending = 0
                     WHERE backup_disable_notice_pending <> 0",
                    [],
                )
                .map_err(storage::database_error)?;
            crate::projection::apply_after_write(&handle);
        }
        return Ok(());
    }
    let mut connection = storage::open_repository(root)?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    for artwork_id in artwork_ids {
        transaction
            .execute(
                "UPDATE branches SET backup_disable_notice_pending = 0
             WHERE artwork_id = ?1 AND backup_disable_notice_pending <> 0",
                [artwork_id],
            )
            .map_err(storage::database_error)?;
    }
    transaction.commit().map_err(storage::database_error)?;
    Ok(())
}

pub(crate) fn next_backup_disable_notice_target(
    root: &Path,
) -> Result<Option<BackupDisableNoticeTarget>, AppError> {
    if storage::is_split_repository(root)? {
        return storage::open_repository(root)?
            .query_row(
                &format!(
                    "SELECT b.artwork_id, b.branch_id
                 FROM branch_index b
                 JOIN library_nodes n ON n.id = b.artwork_id
                 WHERE b.backup_disable_notice_pending <> 0 AND {}
                 ORDER BY b.updated_ms DESC, b.branch_id
                 LIMIT 1",
                    crate::projection::artwork_not_trashed("n")
                ),
                [],
                |row| {
                    Ok(BackupDisableNoticeTarget {
                        artwork_id: row.get(0)?,
                        branch_id: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(storage::database_error);
    }
    storage::open_repository(root)?
        .query_row(
            &format!(
                "SELECT b.artwork_id, b.id
             FROM branches b
             JOIN library_nodes n ON n.id = b.artwork_id
             WHERE b.backup_disable_notice_pending <> 0 AND {}
             ORDER BY b.updated_ms DESC, b.id
             LIMIT 1",
                crate::projection::artwork_not_trashed("n")
            ),
            [],
            |row| {
                Ok(BackupDisableNoticeTarget {
                    artwork_id: row.get(0)?,
                    branch_id: row.get(1)?,
                })
            },
        )
        .optional()
        .map_err(storage::database_error)
}

/// 调度候选的列清单与启用条件。全量列表、单分支复查与「已启用工作文件数」
/// 都从这里派生，避免三处 SQL 各自漂移。
const SCHEDULED_COLUMNS: &str = "b.id, b.source_path, b.last_check_ms, b.backup_interval_minutes,
        b.backup_quick_enabled, b.backup_retry_at_ms, b.artwork_id,
        b.last_check_elapsed_ms, b.quick_hit_count, b.last_source_size";
/// v6 单库的分支表；回收站判据与树、识别共读 [`crate::projection::artwork_not_trashed`]。
fn scheduled_scope() -> String {
    format!(
        "FROM branches b JOIN library_nodes n ON n.id = b.artwork_id
     WHERE b.backup_enabled <> 0 AND {}
       AND TRIM(b.source_path) <> ''
       AND NOT EXISTS(SELECT 1 FROM final_artifacts f WHERE f.branch_id = b.id)",
        crate::projection::artwork_not_trashed("n")
    )
}

/// v7 调度候选只读根库投影；`branch_index` 已包含调度需要的字段，不打开作品库。
const SPLIT_SCHEDULED_COLUMNS: &str = "b.branch_id, b.source_path, b.last_check_ms,
        b.backup_interval_minutes, b.backup_quick_enabled, b.backup_retry_at_ms,
        b.artwork_id, b.last_check_elapsed_ms, b.quick_hit_count, b.last_source_size";
fn split_scheduled_scope() -> String {
    format!(
        "FROM branch_index b
     JOIN library_nodes n ON n.id = b.artwork_id
     WHERE b.backup_enabled <> 0 AND {}
       AND TRIM(b.source_path) <> ''
       AND b.final_artifact_locked = 0",
        crate::projection::artwork_not_trashed("n")
    )
}

fn scheduled_sql(by_id: bool) -> String {
    let scope = scheduled_scope();
    if by_id {
        format!("SELECT {SCHEDULED_COLUMNS} {scope} AND b.id = ?1")
    } else {
        format!("SELECT {SCHEDULED_COLUMNS} {scope} ORDER BY b.id")
    }
}

fn split_scheduled_sql(by_id: bool) -> String {
    let scope = split_scheduled_scope();
    if by_id {
        format!("SELECT {SPLIT_SCHEDULED_COLUMNS} {scope} AND b.branch_id = ?1")
    } else {
        format!("SELECT {SPLIT_SCHEDULED_COLUMNS} {scope} ORDER BY b.branch_id")
    }
}

fn scheduled_branch(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledBranch> {
    Ok(ScheduledBranch {
        id: row.get(0)?,
        artwork_id: row.get(6)?,
        source_path: row.get(1)?,
        last_check_ms: row.get(2)?,
        last_check_elapsed_ms: row.get(7)?,
        quick_hit_count: row.get(8)?,
        last_source_size: row.get(9)?,
        interval_minutes: row.get(3)?,
        quick_enabled: row.get::<_, i64>(4)? != 0,
        retry_at_ms: row.get(5)?,
    })
}

pub(crate) fn list_scheduled(root: &Path) -> Result<Vec<ScheduledBranch>, AppError> {
    let split = storage::is_split_repository(root)?;
    let connection = storage::open_repository(root)?;
    let sql = if split {
        split_scheduled_sql(false)
    } else {
        scheduled_sql(false)
    };
    let mut statement = connection.prepare(&sql).map_err(storage::database_error)?;
    let branches = statement
        .query_map([], scheduled_branch)
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(branches)
}

pub(crate) fn load_scheduled(
    root: &Path,
    branch_id: &str,
) -> Result<Option<ScheduledBranch>, AppError> {
    let split = storage::is_split_repository(root)?;
    let sql = if split {
        split_scheduled_sql(true)
    } else {
        scheduled_sql(true)
    };
    storage::open_repository(root)?
        .query_row(&sql, [branch_id], scheduled_branch)
        .optional()
        .map_err(storage::database_error)
}

/// 最近一次**历史内容写入**的时间（最新历史节点的 `created_ms`）。
///
/// 空闲完整性检查用它实现「仓库静默」防抖；校验状态自身的写入不计入，否则每批
/// 校验都会把下一次自动检查再推后十分钟。快速检查推进的 `last_check_ms` /
/// `last_success_ms` 也不算——它们没有产生新节点，若计入，备份间隔小于 10 分钟的
/// 分支会让静默条件永不满足。精简、检查点与快照修复不改这个时间戳，但它们已在
/// 前台运行锁内完成，且不会与空闲批次并发。
pub(crate) fn latest_history_write_ms(root: &Path) -> Result<Option<i64>, AppError> {
    if storage::is_split_repository(root)? {
        // 从根库每作品摘要取全局最大：不再逐作品打开作品库。缺行的作品按「未知」
        // 忽略——它只影响静默防抖，不影响校验的正确性。
        let connection = storage::open_repository(root)?;
        let summaries = super::schedule_summary::load_all(&connection)?;
        return Ok(summaries
            .values()
            .filter_map(|summary| summary.history_write_ms)
            .max());
    }
    storage::open_repository(root)?
        .query_row("SELECT MAX(created_ms) FROM history_nodes", [], |row| {
            row.get(0)
        })
        .map_err(storage::database_error)
}

pub(crate) fn count_scheduled_files(root: &Path) -> Result<usize, AppError> {
    let split = storage::is_split_repository(root)?;
    let connection = storage::open_repository(root)?;
    let sql = if split {
        format!(
            "SELECT DISTINCT b.source_path_key, b.source_path {}",
            split_scheduled_scope()
        )
    } else {
        format!(
            "SELECT DISTINCT b.source_path_key, b.source_path {}",
            scheduled_scope()
        )
    };
    let mut statement = connection.prepare(&sql).map_err(storage::database_error)?;
    // 与调度器同一口径：网络位置与设备命名空间的工作文件不参与自动备份，因此
    // 不计入「已启用自动备份的工作文件数」。
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage::database_error)?;
    let mut keys = HashSet::new();
    for row in rows {
        let (key, path) = row.map_err(storage::database_error)?;
        if storage::unattended_source_path_rejection(&path).is_none() {
            keys.insert(key);
        }
    }
    Ok(keys.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{test_support::HistoryFixture, update_branch};

    #[test]
    fn scheduled_file_count_tracks_enabled_branches() {
        let fixture = HistoryFixture::new();
        assert_eq!(count_scheduled_files(&fixture.root).unwrap(), 1);

        update_branch(
            &fixture.handle(),
            &fixture.main_branch_id,
            "Main",
            true,
            false,
            10,
            false,
            None,
        )
        .unwrap();
        assert_eq!(count_scheduled_files(&fixture.root).unwrap(), 0);
    }

    #[test]
    fn automatic_backup_failures_follow_interval_and_eventually_disable() {
        let fixture = HistoryFixture::new();
        mark_unchanged(&fixture.handle(), &fixture.main_branch_id, 100).unwrap();
        update_branch(
            &fixture.handle(),
            &fixture.main_branch_id,
            "Main",
            true,
            true,
            120,
            false,
            None,
        )
        .unwrap();

        let expected_delays = [1_i64, 30, 60, 120];
        for (index, delay_minutes) in expected_delays.into_iter().enumerate() {
            let failed_ms = 1_000 + index as i64;
            let failure = AppError::internal(keys::errors::common::UNKNOWN);
            assert!(!record_branch_failure(
                &fixture.handle(),
                &fixture.main_branch_id,
                BranchFailure::Automatic {
                    error: &failure,
                    failed_ms,
                },
            )
            .unwrap());
            let retry_at: i64 = storage::open_repository(&fixture.root)
                .unwrap()
                .query_row(
                    "SELECT backup_retry_at_ms FROM branches WHERE id = ?1",
                    [&fixture.main_branch_id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(retry_at, failed_ms + delay_minutes * 60_000);
        }
        let failure = AppError::internal(keys::errors::common::UNKNOWN);
        assert!(record_branch_failure(
            &fixture.handle(),
            &fixture.main_branch_id,
            BranchFailure::Automatic {
                error: &failure,
                failed_ms: 2_000,
            },
        )
        .unwrap());

        let state: (Option<i64>, Option<i64>, Option<String>, u32, bool, bool) =
            storage::open_repository(&fixture.root)
                .unwrap()
                .query_row(
                    "SELECT last_check_ms, last_success_ms, last_error,
                        consecutive_backup_failures, backup_enabled,
                        backup_disable_notice_pending
                 FROM branches WHERE id = ?1",
                    [&fixture.main_branch_id],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                        ))
                    },
                )
                .unwrap();
        assert_eq!(state.0, Some(100));
        assert_eq!(state.1, Some(100));
        let expected_error = encode_stored(&UiText::keyed(keys::errors::common::UNKNOWN));
        assert_eq!(state.2.as_deref(), Some(expected_error.as_str()));
        assert_eq!(state.3, 5);
        assert!(!state.4);
        assert!(state.5);
        assert_eq!(
            next_backup_disable_notice_target(&fixture.root).unwrap(),
            Some(BackupDisableNoticeTarget {
                artwork_id: fixture.artwork_id.clone(),
                branch_id: fixture.main_branch_id.clone(),
            })
        );

        update_branch(
            &fixture.handle(),
            &fixture.main_branch_id,
            "Renamed while stale",
            true,
            true,
            60,
            false,
            None,
        )
        .unwrap();
        let stale_update: (String, bool, u32, bool) = storage::open_repository(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT title, backup_enabled, consecutive_backup_failures,
                        backup_disable_notice_pending
                 FROM branches WHERE id = ?1",
                [&fixture.main_branch_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(stale_update.0, "Renamed while stale");
        assert!(!stale_update.1);
        assert_eq!(stale_update.2, 5);
        assert!(stale_update.3);

        update_branch(
            &fixture.handle(),
            &fixture.main_branch_id,
            "Renamed while stale",
            false,
            true,
            60,
            false,
            None,
        )
        .unwrap();
        let reenabled: (bool, u32, bool) = storage::open_repository(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT backup_enabled, consecutive_backup_failures,
                        backup_disable_notice_pending
                 FROM branches WHERE id = ?1",
                [&fixture.main_branch_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert!(reenabled.0);
        assert_eq!(reenabled.1, 0);
        assert!(!reenabled.2);

        acknowledge_backup_disable_notices(
            &fixture.root,
            std::slice::from_ref(&fixture.artwork_id),
        )
        .unwrap();
        let pending: bool = storage::open_repository(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT backup_disable_notice_pending FROM branches WHERE id = ?1",
                [&fixture.main_branch_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!pending);
        assert_eq!(
            next_backup_disable_notice_target(&fixture.root).unwrap(),
            None
        );
    }

    #[test]
    fn split_scheduler_reads_candidates_from_the_root_projection() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let artwork = fixture.artwork_connection(&fixture.artwork_id);
        artwork
            .execute(
                "UPDATE branches SET source_path = 'C:/outside/main.psd',
                        source_path_key = 'c:/outside/main.psd', last_check_ms = 100
                 WHERE id = ?1",
                [&fixture.branch_id],
            )
            .unwrap();
        crate::projection::apply_artwork(&fixture.root, &fixture.artwork_id).unwrap();

        let scheduled = list_scheduled(&fixture.root).unwrap();
        assert_eq!(scheduled.len(), 1);
        assert_eq!(scheduled[0].id, fixture.branch_id);
        assert_eq!(scheduled[0].source_path, "C:/outside/main.psd");
        assert_eq!(count_scheduled_files(&fixture.root).unwrap(), 1);
        assert_eq!(
            load_scheduled(&fixture.root, &fixture.branch_id)
                .unwrap()
                .unwrap()
                .last_check_ms,
            Some(100)
        );

        // 进入发布状态后不再参与自动备份，投影字段随之更新。
        let history_id = storage::new_id();
        let artifact_id = storage::new_id();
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
        crate::projection::apply_artwork(&fixture.root, &fixture.artwork_id).unwrap();
        assert!(list_scheduled(&fixture.root).unwrap().is_empty());
        assert_eq!(count_scheduled_files(&fixture.root).unwrap(), 0);
    }

    #[test]
    fn split_latest_history_write_covers_every_artwork_database() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let second = fixture.add_artwork("Second", 1, false);
        let second_branch = fixture.insert_branch(&second, "Main");
        let insert_node = |artwork_id: &str, branch_id: &str, created_ms: i64| {
            let connection = storage::ArtworkHandle::new(&fixture.root, artwork_id)
                .unwrap()
                .open()
                .unwrap();
            connection
                .execute(
                    "INSERT INTO history_nodes
                       (id, artwork_id, created_on_branch_id, title, created_ms, logical_size,
                        chunk_file_size, sha256, chunk_count, snapshot_path)
                     VALUES (?1, ?2, ?3, 'Node', ?4, 10, 10, ?5, 1, 'artworks/snapshot.lbc')",
                    params![
                        storage::new_id(),
                        artwork_id,
                        branch_id,
                        created_ms,
                        "a".repeat(64)
                    ],
                )
                .unwrap();
        };
        insert_node(&fixture.artwork_id, &fixture.branch_id, 10);
        insert_node(&second, &second_branch, 42);
        // 摘要由历史写入回写；直接插入节点绕过提交，这里显式刷新再看全局最大值。
        for artwork_id in [&fixture.artwork_id, &second] {
            let handle = ArtworkHandle::new(&fixture.root, artwork_id).unwrap();
            crate::history::refresh_schedule_summary(&handle).unwrap();
        }

        assert_eq!(latest_history_write_ms(&fixture.root).unwrap(), Some(42));
    }
}
