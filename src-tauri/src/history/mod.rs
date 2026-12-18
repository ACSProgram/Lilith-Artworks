mod commands;
mod contracts;
mod deletion_repository;
mod model;
mod repository;
mod schedule_repository;
mod schedule_summary;
mod verification_repository;

#[cfg(test)]
pub(crate) mod test_support;

pub(crate) use commands::*;
pub(crate) use contracts::HistoryReferenceInventory;
pub(crate) use deletion_repository::{
    delete_branch, delete_subtree_prechecked, preflight_subtree_deletion, reset_artwork_history,
};
#[cfg(test)]
pub(crate) use model::VERIFY_UNVERIFIABLE_MARKER;
pub(crate) use model::{
    classify_verify_issue, ArtworkBranch, ArtworkHistory, BackupDisableNoticeTarget,
    BranchDeletion, BranchRecord, CheckMode, CompactionTarget, ForkBranchRequest, HistoryCommit,
    HistoryDeletion, HistoryNode, HistoryRecord, NodePreview, NodeVerifyIssue,
    RenameHistoryNodeRequest, ScheduledBranch, SourceBaseline, UpdateBranchBackupRequest,
    VerifyChainNode, VerifyNodeTarget,
};
pub(crate) use repository::{
    apply_compaction, artwork_directory, checkpoint_snapshot_holder, commit, compaction_target,
    create_branch, ensure_directories, list, load_branch, load_node, load_thumbnail,
    mark_checkpoint, materialization_chain, node_source_path, node_storage_path,
    plan_checkpoint_release, rename_node, set_snapshot, store_thumbnail, unmark_checkpoint,
    update_branch,
};
pub(crate) use schedule_repository::{
    acknowledge_backup_disable_notices, count_scheduled_files, latest_history_write_ms,
    list_scheduled, load_scheduled, load_source_metadata, mark_unchanged,
    next_backup_disable_notice_target, record_branch_failure, record_check_result,
    record_source_metadata, BranchFailure,
};
pub(crate) use schedule_summary::{
    compute as compute_schedule_summary,
    mark_unknown_logged as mark_schedule_summary_unknown_logged,
    refresh_for_artwork as refresh_schedule_summary_for_artwork,
    refresh_for_handle as refresh_schedule_summary, store as store_schedule_summary,
    ArtworkScheduleSummary,
};
#[allow(unused_imports)] // list_pending_verify_nodes 只由测试通过 history:: 使用。
pub(crate) use verification_repository::{
    artwork_verification_inventory, branch_verification_inventory, clear_branch_verify_errors,
    count_pending_verify_nodes, has_pending_verify_nodes, list_pending_verify_nodes,
    list_pending_verify_nodes_for_artwork, pending_verify_artworks, VerificationWriter,
};
// 单节点校验写入只由测试直接使用；生产路径走 `VerificationWriter`。
#[cfg(test)]
pub(crate) use verification_repository::{mark_node_verified, mark_node_verify_error};
