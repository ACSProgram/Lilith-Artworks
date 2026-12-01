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

pub(crate) use commands::*;
pub(crate) use repository_backup::{
    create_repository_backup, last_repository_backup_run, record_repository_backup_run,
    RepositoryBackupReport, RepositoryBackupRun,
};
pub(crate) use restore::{
    ensure_checkpoint, extract_node_thumbnail, scrub_history, verify_branch_history,
    verify_history_node,
};
pub(crate) use runtime::{BackupState, BackupTaskKind, ExclusiveRunError};

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackupRuntimeStatus {
    pub(crate) busy: bool,
    pub(crate) active_branch_id: Option<String>,
    pub(crate) task_kind: Option<BackupTaskKind>,
    pub(crate) operation: Option<String>,
    pub(crate) progress_label: Option<String>,
    pub(crate) progress_current: u64,
    pub(crate) progress_total: u64,
    pub(crate) automatic_scheduling: bool,
    pub(crate) completion_revision: u64,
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
