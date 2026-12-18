import { t, type MessageKey, type UiText } from "./i18n/index";

export interface CleanupFailure {
  id: string;
  path: string;
  error: UiText;
}

export interface CleanupReport {
  cleanedCount: number;
  pendingCount: number;
  /** 整块跳过队列的作品数（作品文件夹被另一个仓库占用、作品库离线或损坏）；这些条目仍留在队列，不是失败。 */
  skippedArtworks: number;
  failures: CleanupFailure[];
}

/** 待清理队列中的一条条目；与后端 `cleanup::PendingCleanupEntry` 对齐。 */
export interface PendingCleanupEntry {
  id: string;
  path: string;
  pathKind: string;
  reason: string;
  createdMs: number;
  /** 上次删除尝试时间；尚未尝试过时为空。 */
  lastAttemptMs: number | null;
  /** 上次删除失败原因；尚未尝试或上次成功时为空。 */
  lastError: UiText | null;
  /** 入队时记录的期望 SHA-256；外部文件条目必填，删除前据此比对内容。 */
  expectedSha256: string | null;
  /** 外部文件条目所属作品标题；按导出路径回查不到记录时为空。 */
  artworkTitle: string | null;
}

/**
 * 库外条目（`external_file`，以及为外置作品预留的 `external_directory`）保存仓库
 * 之外的绝对路径，删除它等于一条任意路径删除，因此**不参与自动重放**：应用启动与
 * 「全部重试」都只处理仓库内条目，库外条目必须在设置页逐条确认后凭显式 id 执行。
 * 预留取值也算库外：以后开始写入这类条目时，默认就落在「要逐条确认」这一侧。
 */
export function isExternalCleanupEntry(entry: PendingCleanupEntry): boolean {
  return entry.pathKind === "external_file" || entry.pathKind === "external_directory";
}

/** 垃圾文件扫描候选；与后端 `cleanup::ScanCandidate` 对齐，只报告不删除。 */
export interface UnreferencedScanCandidate {
  path: string;
  byteSize: number;
  reason: UiText;
}

/**
 * 入队原因的展示文案。后端原因字符串是稳定的内部标识，这里只做展示层映射；
 * 未登记的原因直接回退为原字符串，避免新增入队点时静默丢失信息。
 */
const CLEANUP_REASON_LABELS: Record<string, MessageKey> = {
  pin_board_finalize: "common.cleanup.reason.pin-board-finalize",
  pin_board_permanent_deletion: "common.cleanup.reason.pin-board-permanent-deletion",
  pin_board_trash_emptied: "common.cleanup.reason.pin-board-trash-emptied",
  history_branch_deletion: "common.cleanup.reason.history-branch-deletion",
  history_subtree_deletion: "common.cleanup.reason.history-subtree-deletion",
  history_checkpoint_release: "common.cleanup.reason.history-checkpoint-release",
  history_checkpoint_delta_replaced: "common.cleanup.reason.history-checkpoint-delta-replaced",
  history_commit_release: "common.cleanup.reason.history-commit-release",
  history_snapshot_replaced: "common.cleanup.reason.history-snapshot-replaced",
  history_compaction: "common.cleanup.reason.history-compaction",
  permanent_artwork_deletion: "common.cleanup.reason.permanent-artwork-deletion",
  permanent_artwork_cleanup: "common.cleanup.reason.permanent-artwork-cleanup",
  cancel_branch_publication: "common.cleanup.reason.cancel-branch-publication",
  publish_certification: "common.cleanup.reason.publish-certification",
  unreferenced_scan: "common.cleanup.reason.unreferenced-scan",
};

export function cleanupReasonLabel(reason: string): string {
  const key = CLEANUP_REASON_LABELS[reason];
  return key ? t(key) : reason;
}
