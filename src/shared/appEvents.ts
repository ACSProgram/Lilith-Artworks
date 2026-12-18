/**
 * `AppEvent` 契约（v1 在 0.3 阶段 1 冻结）。
 *
 * 信封字段与语义冻结：后续只能追加可选字段，新事件类型以独立版本号引入。
 * 仓库维护屏障生命周期事件使用 v2。
 * 前端由 `useRuntimeSubscription.ts` 的单一 bridge 消费这一个通道；
 * 命令响应仍负责最终状态。
 */
import type { UiText } from "./tauri";

export const APP_EVENT_VERSION = 1;
export const REPOSITORY_MAINTENANCE_EVENT_VERSION = 2;
export const APP_EVENT_NAME = "app_event";

export type OperationOutcome = "succeeded" | "cancelled" | "failed";

export interface CommandErrorSummary {
  code: string;
  kind: string;
  message: string;
  retryable: boolean;
  text?: UiText;
}

interface AppEventBase {
  version: number;
  repositoryKey?: string;
  operationId?: string;
  domain?: string;
  phase?: string;
  /** 结构化阶段文案；旧消费者继续读 `phase`，新展示优先用它。 */
  phaseText?: UiText;
  current?: number;
  total?: number;
  cancellable: boolean;
  completionRevision: number;
  timestampMs: number;
}

export type AppEvent =
  | (AppEventBase & { type: "operationStarted" })
  | (AppEventBase & { type: "operationProgress" })
  | (AppEventBase & {
      version: typeof REPOSITORY_MAINTENANCE_EVENT_VERSION;
      type: "repositoryMaintenanceChanged";
      active: boolean;
    })
  | (AppEventBase & {
      type: "operationFinished";
      outcome: OperationOutcome;
      error?: CommandErrorSummary;
      /** 后台任务完成时所属的作品；命令事件不带。 */
      artworkId?: string;
      /** 后台任务是否改变了历史图结构；命令事件不带，按未知处理。 */
      structureChanged?: boolean;
    })
  | (AppEventBase & { type: "repositoryChanged" })
  | (AppEventBase & { type: "cleanupQueueChanged"; pendingCount?: number });
