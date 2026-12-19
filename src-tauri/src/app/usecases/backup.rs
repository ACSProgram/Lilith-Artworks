use std::path::Path;

use crate::error::{keys, AppError};
use crate::{
    app::{
        command_runtime::CommandContext, contracts::RepositoryScrubProvider, scheduling::TaskKind,
    },
    authenticity, backup, cleanup,
    contracts::BackupVerificationMode,
    history, pin_board,
};

pub(crate) fn commit(
    context: &CommandContext,
    artwork_id: &str,
    branch_id: &str,
    note: &str,
    commit_kind: &str,
    manual_priority: bool,
) -> Result<backup::BackupCommitResult, AppError> {
    if manual_priority {
        // 手动提交优先：先登记待处理请求，让调度器延后该分支的自动备份；
        // 若同分支的后台任务正在运行，请求其让位，让手动提交先取得运行锁。
        context.backup_state().begin_manual_request(branch_id);
        if let Ok(status) = context.backup_state().status() {
            if status.active_branch_id.as_deref() == Some(branch_id) {
                let _ = context.backup_state().cancel_background();
            }
        }
    }
    log::info!(
        "manual backup started: branch_id={branch_id}, note_chars={}",
        note.chars().count()
    );
    let result = context.run_write_artwork(Some(branch_id), artwork_id, |session| {
        let result = backup::worker::run_backup_with_locale(
            session.root(),
            artwork_id,
            branch_id,
            note,
            commit_kind,
            context.cancel(),
            context.chunk_write_options(),
            // 提交时界面上是什么语言，空备注节点的默认标题就落什么语言。
            context.app_state().resolved_locale(),
        );
        // 成功路径的清零与工作文件基线都写在 `history::commit` 的同一事务里，
        // 这里不再补一次分支写入。失败不写分支状态：`last_error` 只描述自动
        // 备份，手动失败由前端在提交区内联提示。
        result.map_err(backup_error)
    });
    match &result {
        Ok(_) => log::info!("manual backup finished: branch_id={branch_id}"),
        Err(error) => log::warn!(
            "manual backup failed: branch_id={branch_id}, code={}, error={}",
            error.code().wire(),
            error.text()
        ),
    }
    if manual_priority {
        context.backup_state().end_manual_request(branch_id);
        context.backup_state().wake_scheduler();
    }
    result
}

fn backup_error(error: backup::worker::BackupRunError) -> AppError {
    match error {
        backup::worker::BackupRunError::Cancelled => {
            AppError::cancelled(keys::errors::app::usecases::backup::BACKUP_ERROR)
        }
        backup::worker::BackupRunError::Failed(error) => error,
    }
}

pub(crate) fn restore(
    context: &CommandContext,
    artwork_id: &str,
    history_id: &str,
    output_path: &str,
) -> Result<String, AppError> {
    // 协调器只记录 operation id 与领域；长任务需要这一行才能把日志关联回具体节点。
    log::info!(
        "history restore target: history_id={history_id}, operation_id={}",
        context.operation_id()
    );
    context.run_foreground_task(None, Some(artwork_id), TaskKind::Restore, |session| {
        backup::restore::restore(
            session.root(),
            artwork_id,
            history_id,
            output_path,
            context.cancel(),
            |label, current, total| context.report_progress(label, current, total),
        )
        .map_err(|error| {
            context.cancelled_or(
                keys::errors::app::usecases::backup::RESTORE_CANCELLED,
                error,
            )
        })
    })
}

pub(crate) fn compact(
    context: &CommandContext,
    artwork_id: &str,
    history_id: &str,
) -> Result<(), AppError> {
    log::info!(
        "history compact target: history_id={history_id}, operation_id={}",
        context.operation_id()
    );
    context.run_foreground_task(None, Some(artwork_id), TaskKind::Compact, |session| {
        backup::restore::compact_node(
            session.root(),
            artwork_id,
            history_id,
            context.cancel(),
            context.chunk_write_options(),
            |label, current, total| context.report_progress(label, current, total),
        )
    })
}

pub(crate) fn delete_subtree(
    context: &CommandContext,
    artwork_id: &str,
    history_id: &str,
    branch_id: &str,
) -> Result<String, AppError> {
    log::info!(
        "history subtree delete target: history_id={history_id}, branch_id={branch_id}, operation_id={}",
        context.operation_id()
    );
    context.run_foreground_task(None, Some(artwork_id), TaskKind::Compact, |session| {
        let handle = super::artwork_handle(session, artwork_id)?;
        let root = session.root();
        let target = history::load_node(&handle, history_id)?;
        // 预检必须在固化父节点检查点之前完成：被拒绝的删除请求不应留下检查点。
        let preflight = history::preflight_subtree_deletion(&handle, history_id, branch_id)?;
        if let Some(parent_id) = target.parent_id.as_deref() {
            context.report_progress(keys::progress::backup::FREEZE_RETAINED, 0, 1);
            backup::restore::ensure_checkpoint_with_progress(
                session.root(),
                artwork_id,
                parent_id,
                context.cancel(),
                context.chunk_write_options(),
                |label, current, total| context.report_progress(label, current, total),
            )
            .map_err(|error| {
                context.cancelled_or(keys::errors::app::usecases::backup::DELETE_CANCELLED, error)
            })?;
            context.report_progress(keys::progress::backup::DELETE_NODES, 1, 1);
        }
        let deletion =
            history::delete_subtree_prechecked(&handle, history_id, branch_id, &preflight)?;
        // 已无引用的历史文件已在删除事务内入队，提交成功后单遍重放；
        // 失败只留队列可重试，不改变删除节点的成功语义。
        cleanup::replay(root, &deletion.cleanup_ids);
        Ok(deletion.artwork_id)
    })
}

pub(crate) fn set_checkpoint(
    context: &CommandContext,
    artwork_id: &str,
    history_id: &str,
    enabled: bool,
) -> Result<(), AppError> {
    log::info!(
        "history checkpoint target: history_id={history_id}, enabled={enabled}, operation_id={}",
        context.operation_id()
    );
    context.run_foreground_task(None, Some(artwork_id), TaskKind::Checkpoint, |session| {
        let handle = super::artwork_handle(session, artwork_id)?;
        let root = session.root();
        if enabled {
            return backup::restore::ensure_checkpoint_with_progress(
                session.root(),
                artwork_id,
                history_id,
                context.cancel(),
                context.chunk_write_options(),
                |label, current, total| context.report_progress(label, current, total),
            )
            .map_err(|error| {
                context.cancelled_or(
                    keys::errors::app::usecases::backup::CHECKPOINT_CREATE_CANCELLED,
                    error,
                )
            });
        }
        // 取消检查点：提交路径不再为检查点父节点写反向增量，所以这里先在事务外
        // 按需重建（子边已持有增量的旧仓库直接沿用），再在一个事务里换掉 snapshot。
        let Some(plan) = history::plan_checkpoint_release(&handle, history_id)? else {
            return Ok(());
        };
        let mut rebuilt: Option<(String, u64)> = None;
        if plan.existing_delta.is_none() {
            context.report_progress(keys::progress::backup::REBUILD_CHECKPOINT_DELTA, 0, 0);
            rebuilt = Some(
                backup::restore::build_reverse_delta(
                    session.root(),
                    artwork_id,
                    &plan.child_id,
                    history_id,
                    context.cancel(),
                    context.chunk_write_options(),
                    |label, current, total| context.report_progress(label, current, total),
                )
                .map_err(|error| {
                    context.cancelled_or(
                        keys::errors::app::usecases::backup::CHECKPOINT_CANCELLED,
                        error,
                    )
                })?,
            );
        }
        // 取消检查点释放的 snapshot 已在事务内入队，提交成功后单遍重放。
        let result = history::unmark_checkpoint(
            &handle,
            history_id,
            rebuilt
                .as_ref()
                .map(|(relative, size)| (relative.as_str(), *size)),
        );
        match result {
            Ok(Some(cleanup_ids)) => {
                context.report_progress(keys::progress::backup::RELEASE_CHECKPOINT, 0, 1);
                cleanup::replay(root, &cleanup_ids);
                context.report_progress(keys::progress::backup::CHECKPOINT_CANCELLED, 1, 1);
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(error) => {
                // 事务没有成功，刚写出的增量没有任何记录指向它。
                if let Some((relative, _)) = rebuilt {
                    if let Ok(path) = handle.resolve(&relative) {
                        let _ = std::fs::remove_file(path);
                    }
                }
                Err(error)
            }
        }
    })
}

/// 仓库完整性扫描的报告。GUI 与无头入口共用的口径由 use-case 定义，命令适配器只
/// 序列化返回。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RepositoryScrubReport {
    pub(crate) history_nodes: u64,
    pub(crate) final_artifacts: u64,
    pub(crate) certification_records: u64,
    /// 检查的画板位图记录数；文字条目没有实体文件，不计入。
    pub(crate) pin_board_bitmaps: u64,
    /// 记录存在但 DDS 缺失。
    pub(crate) pin_board_missing_dds: u64,
    /// DDS 存在但校验失败（路径归属、头、尺寸、长度或解码）。
    pub(crate) pin_board_corrupt_dds: u64,
    /// 磁盘上存在但无记录的孤儿 DDS。
    pub(crate) pin_board_orphan_dds: u64,
}

pub(crate) fn scrub_repository(
    context: &CommandContext,
) -> Result<RepositoryScrubReport, AppError> {
    // 扫描现在顺带刷新节点级校验状态，因此按前台写命令取得跨进程 owner lock：
    // 只读命令不得变成写者的原则不再适用于这个入口。
    context.run_foreground_task(None, None, TaskKind::RepositoryScan, |session| {
        let root = session.root();
        context.report_progress(keys::progress::backup::CHECK_HISTORY_FILES, 0, 0);
        let history_nodes = backup::scrub_history(root, context.cancel(), |current, total| {
            context.report_progress(keys::progress::backup::CHECK_HISTORY_FILES, current, total)
        })?;
        context.report_progress(keys::progress::backup::CHECK_PUBLICATION_FILES, 0, 0);
        let controlled = authenticity::scrub_controlled_files(
            root,
            || context.is_cancelled(),
            |current, total| {
                context.report_progress(
                    keys::progress::backup::CHECK_PUBLICATION_FILES,
                    current,
                    total,
                )
            },
        )?;
        context.report_progress(keys::progress::backup::CHECK_PIN_BOARD_IMAGES, 0, 0);
        let board_dds = pin_board::scrub::scrub_board_dds(
            root,
            || context.is_cancelled(),
            |current, total| {
                context.report_progress(
                    keys::progress::backup::CHECK_PIN_BOARD_IMAGES,
                    current,
                    total,
                )
            },
        )?;
        Ok(RepositoryScrubReport {
            history_nodes,
            final_artifacts: controlled.0,
            certification_records: controlled.1,
            pin_board_bitmaps: board_dds.bitmaps,
            pin_board_missing_dds: board_dds.missing,
            pin_board_corrupt_dds: board_dds.corrupt,
            pin_board_orphan_dds: board_dds.orphans,
        })
    })
}

/// 无头 `scrub` 的既有口径：历史链 + 认证受控文件，不包含画板 DDS
/// （GUI 的仓库完整性扫描另行包含第三节）。
#[cfg(feature = "headless")]
pub(crate) fn scrub_history_and_controlled(
    context: &CommandContext,
) -> Result<(u64, u64, u64), AppError> {
    // 与 GUI 扫描相同：历史节点状态会被刷新，因此按写命令执行。
    context.run_foreground_task(None, None, TaskKind::RepositoryScan, |session| {
        let root = session.root();
        let nodes = backup::scrub_history(root, context.cancel(), |current, total| {
            context.report_progress(keys::progress::backup::FULL_SCAN, current, total)
        })?;
        let (final_artifacts, certification_records) = authenticity::scrub_controlled_files(
            root,
            || context.is_cancelled(),
            |current, total| {
                context.report_progress(
                    keys::progress::backup::CHECK_CERTIFICATION_FILES,
                    current,
                    total,
                )
            },
        )?;
        Ok((nodes, final_artifacts, certification_records))
    })
}

pub(crate) fn create_repository_backup(
    context: &CommandContext,
    destination_parent: &Path,
    options: &backup::RepositoryBackupOptions,
) -> Result<backup::RepositoryBackupReport, AppError> {
    context.run_foreground_task(None, None, TaskKind::RepositoryBackup, |session| {
        context.report_progress(keys::progress::backup::PREPARING, 0, 1000);
        let report = backup::create_repository_backup(
            session.root(),
            destination_parent,
            context.cancel(),
            &RepositoryScrubProvider,
            BackupVerificationMode::Sample,
            options,
            |label, current, total| context.report_progress(label, current, total),
        )?;
        // 结果记录失败不改变已经成功的备份；前端仍可用本次返回值展示。
        if let Err(error) = backup::record_repository_backup_run(session.root(), &report) {
            log::warn!("repository backup result could not be recorded: {error}");
        }
        Ok(report)
    })
}

pub(crate) fn last_repository_backup(
    context: &CommandContext,
) -> Result<Option<backup::RepositoryBackupRun>, AppError> {
    context.run_read("get_last_repository_backup_run", |session| {
        backup::last_repository_backup_run(session.root())
    })
}

pub(crate) fn acknowledge_notices(
    context: &CommandContext,
    artwork_ids: &[String],
) -> Result<(), AppError> {
    context.run_write(|session| {
        history::acknowledge_backup_disable_notices(session.root(), artwork_ids)
    })
}

pub(crate) fn notice_target(
    context: &CommandContext,
) -> Result<Option<history::BackupDisableNoticeTarget>, AppError> {
    context.run_read("get_backup_disable_notice_target", |session| {
        history::next_backup_disable_notice_target(session.root())
    })
}

#[cfg(feature = "headless")]
pub(crate) fn list_scheduled(
    context: &CommandContext,
) -> Result<Vec<history::ScheduledBranch>, AppError> {
    context.run_read("scheduler-scan", |session| {
        history::list_scheduled(session.root())
    })
}
#[cfg(test)]
mod tests {
    //! 手动提交与快速命中计数的契约：成功提交（无论是否产生新节点）都完整读过
    //! 工作文件，连续快速命中计数必须归零；失败与取消没有完整读，计数必须原样
    //! 保留——否则一次失败的提交会白白推迟下一次全量内容确认。
    //!
    //! 清零不再由应用层补写：产生新节点时由 `history::commit` 的事务直接清零，
    //! 内容未变化时由 `history::record_source_metadata` 在与基线同一条 UPDATE 里
    //! 清零。这里补的是**应用层入口**：走 `usecases::backup::commit` 的完整锁序与
    //! 错误处理路径。

    use super::*;
    use crate::app::command_runtime::{
        CommandErrorKind, NoopEventSink, OperationCoordinator, OperationDomain,
    };
    use crate::backup::chunk_file::ChunkWriteOptions;
    use crate::backup::worker;
    use crate::backup::BackupState;
    use crate::cancel::CancelToken;
    use crate::storage;
    use std::{fs, io::Write, path::Path, sync::Arc};

    /// 仓库 + 分支 + 仓库外的工作文件。与 `backup::scheduler` 的测试夹具同构。
    fn fixture() -> (
        tempfile::TempDir,
        std::path::PathBuf,
        std::path::PathBuf,
        String,
        String,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let source = directory.path().join("artwork.bin");
        fs::File::create(&source)
            .unwrap()
            .write_all(b"content v1")
            .unwrap();
        crate::library::initialize(&root).unwrap();
        let artwork =
            crate::library::create_artwork(&root, None, "Artwork", "Main", &source, true).unwrap();
        (
            directory,
            root,
            source,
            artwork.artwork_id,
            artwork.branch_id,
        )
    }

    /// 指向给定仓库的协调器。`repository_path` 必须与仓库一致：
    /// `execute` 用它推导 `repository_key` 并取跨进程锁。
    fn coordinator_for(root: &Path, directory: &Path, name: &str) -> OperationCoordinator {
        let mut settings = crate::app::settings::AppSettings::default();
        settings.repository_path = root.to_string_lossy().into_owned();
        let state = crate::app::AppState::new(
            settings,
            directory.join(format!("{name}.json")),
            directory.join(format!("{name}-logs")),
            None,
        );
        OperationCoordinator::new(state, BackupState::default(), Arc::new(NoopEventSink))
    }

    fn set_quick_hits(root: &Path, branch_id: &str, hits: u32) {
        crate::storage::open_repository(root)
            .unwrap()
            .execute(
                "UPDATE branches SET quick_hit_count = ?2 WHERE id = ?1",
                rusqlite::params![branch_id, hits],
            )
            .unwrap();
    }

    fn quick_hits(root: &Path, branch_id: &str) -> u32 {
        history::load_scheduled(root, branch_id)
            .unwrap()
            .unwrap()
            .quick_hit_count
    }

    fn branch_last_error(root: &Path, branch_id: &str) -> Option<String> {
        crate::storage::open_repository(root)
            .unwrap()
            .query_row(
                "SELECT last_error FROM branches WHERE id = ?1",
                [branch_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn manual_commit_resets_quick_hit_count_on_success() {
        let (directory, root, source, artwork_id, branch_id) = fixture();
        let coordinator = coordinator_for(&root, directory.path(), "success");
        // 先建立 head；这次提交同样应把计数归零（初始就是 0，主要是确认路径可用）。
        let first = coordinator
            .execute(OperationDomain::Backup, |context| {
                commit(context, &artwork_id, &branch_id, "first", "manual", true)
            })
            .unwrap();
        assert!(first.created);

        set_quick_hits(&root, &branch_id, 6);
        // 内容变化 → 新节点：完整读过工作文件，计数归零。
        fs::File::create(&source)
            .unwrap()
            .write_all(b"content v2")
            .unwrap();
        let second = coordinator
            .execute(OperationDomain::Backup, |context| {
                commit(context, &artwork_id, &branch_id, "second", "manual", true)
            })
            .unwrap();
        assert!(second.created);
        assert_eq!(
            quick_hits(&root, &branch_id),
            0,
            "成功的手动提交必须清零连续快速命中计数"
        );

        // 内容不变（head 比对提前返回）也算完整读过：计数同样归零。
        set_quick_hits(&root, &branch_id, 3);
        let third = coordinator
            .execute(OperationDomain::Backup, |context| {
                commit(
                    context,
                    &artwork_id,
                    &branch_id,
                    "unchanged",
                    "manual",
                    true,
                )
            })
            .unwrap();
        assert!(third.unchanged);
        assert_eq!(quick_hits(&root, &branch_id), 0);
    }

    #[test]
    fn manual_commit_keeps_quick_hit_count_on_failure() {
        let (directory, root, source, artwork_id, branch_id) = fixture();
        let coordinator = coordinator_for(&root, directory.path(), "failure");
        coordinator
            .execute(OperationDomain::Backup, |context| {
                commit(context, &artwork_id, &branch_id, "first", "manual", true)
            })
            .unwrap();
        set_quick_hits(&root, &branch_id, 6);

        // 工作文件消失 → 提交失败：没有完整读，计数必须原样保留。
        fs::remove_file(&source).unwrap();
        let result = coordinator.execute(OperationDomain::Backup, |context| {
            commit(
                context,
                &artwork_id,
                &branch_id,
                "missing source",
                "manual",
                true,
            )
        });
        assert!(result.is_err(), "源文件缺失时提交必须失败");
        assert_eq!(
            quick_hits(&root, &branch_id),
            6,
            "失败的提交不得清零连续快速命中计数"
        );
        assert_eq!(
            branch_last_error(&root, &branch_id),
            None,
            "手动提交失败只在前端提示，不得写成分支的自动备份失败"
        );
    }

    #[test]
    fn manual_commit_keeps_quick_hit_count_on_cancellation() {
        let (directory, root, _source, artwork_id, branch_id) = fixture();
        let coordinator = coordinator_for(&root, directory.path(), "cancelled");
        coordinator
            .execute(OperationDomain::Backup, |context| {
                commit(context, &artwork_id, &branch_id, "first", "manual", true)
            })
            .unwrap();
        set_quick_hits(&root, &branch_id, 6);

        let token = CancelToken::standalone();
        token.cancel();
        let result = coordinator.execute_with(OperationDomain::Backup, token, |context| {
            commit(
                context,
                &artwork_id,
                &branch_id,
                "cancelled",
                "manual",
                true,
            )
        });
        let error = result.expect_err("已取消的提交必须失败");
        assert_eq!(error.kind, CommandErrorKind::Cancelled);
        assert_eq!(
            quick_hits(&root, &branch_id),
            6,
            "被取消的提交不得清零连续快速命中计数"
        );
    }

    /// 造一个「可取消的检查点」：首节点设为检查点，再来一次提交让 head 持有
    /// 快照，检查点子边因此没有反向增量，取消时必然走重建路径。
    fn checkpoint_awaiting_release(
        root: &Path,
        artwork_id: &str,
        source: &Path,
        branch_id: &str,
    ) -> String {
        let first = worker::run_backup(
            root,
            artwork_id,
            branch_id,
            "first",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        let checkpoint_id = first.history_id.unwrap();
        backup::restore::ensure_checkpoint(
            root,
            artwork_id,
            &checkpoint_id,
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        fs::File::create(source)
            .unwrap()
            .write_all(b"content v2")
            .unwrap();
        worker::run_backup(
            root,
            artwork_id,
            branch_id,
            "second",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        checkpoint_id
    }

    /// 用户在重建检查点增量时取消：错误必须是中性的取消文案，不能把取消说成
    /// 「备份文件无法读取」。节点仍保持检查点状态，没有写出半成品增量。
    #[test]
    fn cancelled_checkpoint_release_reports_a_cancelled_operation() {
        let (directory, root, source, artwork_id, branch_id) = fixture();
        let coordinator = coordinator_for(&root, directory.path(), "checkpoint-cancel");
        let checkpoint_id = checkpoint_awaiting_release(&root, &artwork_id, &source, &branch_id);

        let token = CancelToken::standalone();
        token.cancel();
        let result = coordinator.execute_with(OperationDomain::Backup, token, |context| {
            set_checkpoint(context, &artwork_id, &checkpoint_id, false)
        });
        let error = result.expect_err("已取消的检查点释放必须失败");
        assert_eq!(error.kind, CommandErrorKind::Cancelled);
        assert_eq!(error.code, "cancelled");
        assert!(
            error.contains_key(keys::errors::app::usecases::backup::CHECKPOINT_CANCELLED),
            "{error:?}"
        );
        assert!(
            !error.contains_key(keys::errors::backup::restore::CHAIN_SNAPSHOT_UNREADABLE),
            "{error:?}"
        );
        assert!(
            history::load_node(
                &storage::ArtworkHandle::for_test(&root, &artwork_id),
                &checkpoint_id
            )
            .unwrap()
            .snapshot_path
            .is_some(),
            "取消的检查点释放不得改动节点记录"
        );
    }

    /// 真正的链损坏仍原样上报为读失败：只有取消才换成中性文案。
    #[test]
    fn damaged_checkpoint_snapshot_still_reports_a_read_failure() {
        let (directory, root, source, artwork_id, branch_id) = fixture();
        let coordinator = coordinator_for(&root, directory.path(), "checkpoint-damaged");
        let checkpoint_id = checkpoint_awaiting_release(&root, &artwork_id, &source, &branch_id);
        let snapshot = history::load_node(
            &storage::ArtworkHandle::for_test(&root, &artwork_id),
            &checkpoint_id,
        )
        .unwrap()
        .snapshot_path
        .expect("检查点应持有 snapshot");
        let snapshot_path = storage::resolve_path(&root, &snapshot).unwrap();
        fs::write(&snapshot_path, b"").unwrap();

        let result = coordinator.execute(OperationDomain::Backup, |context| {
            set_checkpoint(context, &artwork_id, &checkpoint_id, false)
        });
        let error = result.expect_err("快照损坏时不能释放检查点");
        assert_eq!(error.kind, CommandErrorKind::Io, "{error:?}");
        assert!(
            error.contains_key(keys::errors::backup::restore::CHAIN_FAILURE),
            "{error:?}"
        );
        assert!(
            error.contains_key(keys::errors::backup::restore::CHAIN_SNAPSHOT_UNREADABLE),
            "{error:?}"
        );
        assert!(
            !error.contains_key(keys::errors::app::usecases::backup::CHECKPOINT_CANCELLED),
            "{error:?}"
        );
    }

    /// 用户在恢复过程中取消：错误必须是中性的取消文案，不能把取消说成读失败，
    /// 也不能留下半成品输出。
    #[test]
    fn cancelled_restore_reports_a_cancelled_operation() {
        let (directory, root, _source, artwork_id, branch_id) = fixture();
        let coordinator = coordinator_for(&root, directory.path(), "restore-cancel");
        let history_id = worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "first",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap()
        .history_id
        .unwrap();
        let output = directory.path().join("restored.bin");
        let output = output.to_string_lossy().into_owned();

        let token = CancelToken::standalone();
        token.cancel();
        let result = coordinator.execute_with(OperationDomain::Backup, token, |context| {
            restore(context, &artwork_id, &history_id, &output)
        });
        let error = result.expect_err("已取消的恢复必须失败");
        assert_eq!(error.kind, CommandErrorKind::Cancelled);
        assert_eq!(error.code, "cancelled");
        assert!(
            error.contains_key(keys::errors::app::usecases::backup::RESTORE_CANCELLED),
            "{error:?}"
        );
        assert!(!Path::new(&output).exists(), "取消的恢复不得留下输出文件");
    }

    /// 清零已经落在 `history::commit` 的提交事务里，因此不论从应用入口还是直接调用
    /// `worker::run_backup`，只要产生了新节点就完整读过工作文件、计数归零；调度器
    /// 自己的全量确认另有清零点（`backup::scheduler` 走 `record_check_result`）。
    #[test]
    fn worker_run_backup_clears_quick_hit_count_in_commit() {
        let (_directory, root, source, artwork_id, branch_id) = fixture();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "first",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();
        set_quick_hits(&root, &branch_id, 6);

        fs::File::create(&source)
            .unwrap()
            .write_all(b"content v2")
            .unwrap();
        worker::run_backup(
            &root,
            &artwork_id,
            &branch_id,
            "second",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();

        assert_eq!(
            quick_hits(&root, &branch_id),
            0,
            "提交事务必须清零连续快速命中计数"
        );
    }
}
