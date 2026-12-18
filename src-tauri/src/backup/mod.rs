pub(crate) mod chunk_file;
mod commands;
mod repository_backup;
// 无头入口（feature = "headless"）是这些领域函数的另一个适配器，与 Tauri 命令层
// 并列：它需要直接调用 restore/worker，因此这两个模块对 crate 可见。
pub(crate) mod restore;
mod runtime;
mod scheduler;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod worker;

use serde::{Deserialize, Serialize};

use crate::i18n::UiText;

pub(crate) use commands::*;
pub(crate) use repository_backup::{
    create_repository_backup, last_repository_backup_run, record_repository_backup_run,
    set_copy_buffer_size, RepositoryBackupOptions, RepositoryBackupReport, RepositoryBackupRun,
};
pub(crate) use restore::{
    ensure_checkpoint, extract_node_thumbnail, scrub_history, scrub_history_in_repository,
    verify_branch_history, verify_history_node,
};
pub(crate) use runtime::{BackupState, BackupTaskKind};

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackupRuntimeStatus {
    pub(crate) busy: bool,
    /// 兼容字段：第一条活动任务的分支。
    pub(crate) active_branch_id: Option<String>,
    /// 兼容字段：第一条活动任务的类型。
    pub(crate) task_kind: Option<BackupTaskKind>,
    pub(crate) operation: Option<String>,
    pub(crate) progress_label: Option<UiText>,
    pub(crate) progress_current: u64,
    pub(crate) progress_total: u64,
    pub(crate) automatic_scheduling: bool,
    pub(crate) completion_revision: u64,
    /// 活跃任务列表；并发调度的主要可观测面。
    pub(crate) tasks: Vec<BackupRuntimeTask>,
    /// 活跃长任务数量。
    pub(crate) active_count: usize,
    /// 正在等待长任务配额的队列长度。
    pub(crate) queue_length: usize,
}

/// 单条运行任务。`operationId` 用于定向取消。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackupRuntimeTask {
    pub(crate) operation_id: String,
    /// `artwork` 或 `global`。
    pub(crate) scope: String,
    pub(crate) artwork_id: Option<String>,
    /// 兼容字段：任务类型（自动备份 / 空闲校验 / 用户操作）。
    pub(crate) task_kind: BackupTaskKind,
    /// 任务种类（`restore`、`repositoryBackup` 等）。
    pub(crate) kind: String,
    /// 持有仓库级独占屏障的维护任务；普通全仓交互写不设置此标记。
    pub(crate) repository_maintenance: bool,
    pub(crate) tier: crate::app::scheduling::TaskTier,
    pub(crate) operation: Option<String>,
    pub(crate) progress_label: Option<UiText>,
    pub(crate) progress_current: u64,
    pub(crate) progress_total: u64,
    pub(crate) started_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackupCommitResult {
    pub(crate) created: bool,
    pub(crate) unchanged: bool,
    pub(crate) history_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackupNowRequest {
    pub(crate) artwork_id: String,
    pub(crate) branch_id: String,
    pub(crate) note: String,
}
