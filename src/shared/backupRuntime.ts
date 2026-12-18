/**
 * 共享运行状态 DTO：应用层（`app/api.ts`）与历史模块（`history/api.ts`）读取同一个
 * `get_backup_runtime_status`，因此定义放在这里而不是任一方的 `types.ts`。
 */
import type { UiText } from "./i18n/uiText";

/** 当前占用共享运行锁的任务类型；与后端 `BackupTaskKind` 的序列化值一致。 */
export type BackupTaskKind = "automaticBackup" | "idleVerify" | "userOperation";

/** 单条运行任务；`operationId` 用于定向取消。 */
export interface BackupRuntimeTask {
  operationId: string;
  scope: "artwork" | "global";
  artworkId: string | null;
  taskKind: BackupTaskKind;
  kind: string;
  /** 当前任务持有仓库级维护屏障。普通全仓交互写为 false。 */
  repositoryMaintenance: boolean;
  tier: "micro" | "interactive" | "long";
  operation: string | null;
  progressLabel: UiText | null;
  progressCurrent: number;
  progressTotal: number;
  startedMs: number;
}

export interface BackupRuntimeStatus {
  busy: boolean;
  activeBranchId: string | null;
  taskKind: BackupTaskKind | null;
  /**
   * 上报进度的运行域（后端 `OperationDomain` 的序列化值，如 `maintenance`、
   * `cleanup`），并行后台任务汇总时为 `background`；尚未上报进度时为 `null`。
   * 它不是命令名。
   */
  operation: string | null;
  progressLabel: UiText | null;
  progressCurrent: number;
  progressTotal: number;
  automaticScheduling: boolean;
  completionRevision: number;
  /** 活跃任务列表；并发调度的主要可观测面。 */
  tasks?: BackupRuntimeTask[];
  /** 活跃任务数量。 */
  activeCount?: number;
  /** 正在等待长任务配额的队列长度。 */
  queueLength?: number;
}
