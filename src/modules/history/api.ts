import type { BackupRuntimeStatus } from "../../shared/backupRuntime";
import { invokeCommand } from "../../shared/tauri";
import type {
  ArtworkHistory,
  BackupCommitResult,
  ForkBranchRequest,
  NodePreview,
  UpdateBranchBackupRequest,
  RenameHistoryNodeRequest,
} from "./types";

export const historyApi = {
  get: (artworkId: string) =>
    invokeCommand<ArtworkHistory>("get_artwork_history", { artworkId }),
  nodeFormat: (artworkId: string, historyId: string) =>
    invokeCommand<string | null>("get_history_node_format", { artworkId, historyId }),
  nodeThumbnail: (artworkId: string, historyId: string) =>
    invokeCommand<NodePreview>("get_history_node_thumbnail", { artworkId, historyId }),
  refreshNodeThumbnail: (artworkId: string, historyId: string) =>
    invokeCommand<string | null>("refresh_history_node_thumbnail", { artworkId, historyId }),
  fork: (request: ForkBranchRequest) =>
    invokeCommand<ArtworkHistory>("fork_artwork_branch", { request }),
  updateBranch: (request: UpdateBranchBackupRequest) =>
    invokeCommand<ArtworkHistory>("update_artwork_branch", { request }),
  renameNode: (request: RenameHistoryNodeRequest) =>
    invokeCommand<ArtworkHistory>("rename_history_node", { request }),
  commit: (artworkId: string, branchId: string, note: string) =>
    invokeCommand<BackupCommitResult>("run_branch_backup", {
      request: { artworkId, branchId, note },
    }),
  restore: (artworkId: string, historyId: string, outputPath: string) =>
    invokeCommand<string>("restore_history_node", { artworkId, historyId, outputPath }),
  compact: (artworkId: string, historyId: string) =>
    invokeCommand<void>("compact_history_node", { artworkId, historyId }),
  deleteSubtree: (artworkId: string, historyId: string, branchId: string) =>
    invokeCommand<string>("delete_history_subtree", { artworkId, historyId, branchId }),
  checkpoint: (artworkId: string, historyId: string, enabled: boolean) =>
    invokeCommand<void>("set_history_checkpoint", { artworkId, historyId, enabled }),
  reverifyBranch: (artworkId: string, branchId: string) =>
    invokeCommand<ArtworkHistory>("reverify_branch_history", { artworkId, branchId }),
  deleteBranch: (artworkId: string, branchId: string) =>
    invokeCommand<ArtworkHistory>("delete_artwork_branch", { artworkId, branchId }),
  resetArtworkHistory: (artworkId: string) =>
    invokeCommand<ArtworkHistory>("reset_artwork_history", { artworkId }),
  runtime: () => invokeCommand<BackupRuntimeStatus>("get_backup_runtime_status"),
  /** 只接受定向取消；`null` 在后端表示取消全部，仅退出流程使用。 */
  cancel: (operationId: string) =>
    invokeCommand<boolean>("cancel_backup_operation", { operationId }),
};
