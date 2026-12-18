import { useCallback, useEffect, useState } from "react";
import { IDLE_BACKUP_RUNTIME, useRuntimeProgress } from "../shared/runtimeProgressContext";
import type { BackupRuntimeStatus, BackupRuntimeTask } from "../shared/backupRuntime";
import { errorMessage } from "../shared/errors";
import { type MessageKey, useT } from "../shared/i18n/index";
import type { Notify } from "../shared/notice";

export type SettingsOperation =
  | "repository-scrub"
  | "repository-backup"
  | "repository-cleanup"
  | "unreferenced-scan"
  | "unreferenced-cleanup"
  | "storage-scan"
  | "external-storage-scan"
  | "external-relocate"
  | "external-move-internal";

export type { Notify };

/**
 * 设置页长任务在后端上报的运行域。
 *
 * 运行状态的 `operation` 是 `OperationDomain` 的序列化值而不是命令名：完整性扫描、
 * 整仓备份与磁盘扫描都属 `maintenance`，垃圾文件扫描属 `cleanup`。据此只认设置页
 * 自己的任务，发布（`authenticity`）、素材板（`pinBoard`）等前台任务与后台调度
 * 任务（`taskKind` 不是 `userOperation`、`operation` 为 `background`）都不会把
 * 进度串到这个弹窗。
 */
const SETTINGS_OPERATION_DOMAINS = new Set(["maintenance", "cleanup"]);

/** 设置页长任务互斥提示：各入口共用同一份文案，避免各写一遍。 */
const SETTINGS_BUSY_MESSAGE_KEY = "settings.operation.busy-message" as const;

/**
 * 首帧占位文案：后端还没上报进度时，先说明这一步在做什么。
 *
 * 用一张全表而不是嵌套三元：新增一个入口时漏写文案会在编译期报错，也不会再往
 * 已有的链里塞一层。
 */
const SETTINGS_OPERATION_LABELS: Record<SettingsOperation, MessageKey> = {
  "repository-scrub": "settings.operation.prepare-scrub",
  "repository-backup": "settings.operation.prepare-backup",
  "repository-cleanup": "settings.operation.prepare-cleanup",
  "unreferenced-scan": "settings.operation.prepare-unreferenced-scan",
  "unreferenced-cleanup": "settings.operation.cleanup-unreferenced",
  "storage-scan": "settings.operation.prepare-storage-scan",
  "external-storage-scan": "settings.operation.prepare-external-storage-scan",
  "external-relocate": "settings.operation.prepare-external-relocate",
  "external-move-internal": "settings.operation.prepare-external-move-internal",
};

/**
 * 运行状态里属于设置页的任务。
 *
 * 并发调度后同一时刻可能有多个任务，设置页只看自己这一个：`operation` 落在
 * 维护/清理域、且由用户操作触发（`taskKind === "userOperation"`），因此作品的
 * 后台自动备份、素材板保存或识别发布都不会把进度或取消动作带到这里。
 */
function findSettingsTask(runtime: BackupRuntimeStatus): BackupRuntimeTask | undefined {
  return runtime.tasks?.find((task) =>
    task.operation !== null
    && task.taskKind === "userOperation"
    && SETTINGS_OPERATION_DOMAINS.has(task.operation));
}

/**
 * 设置页长任务共用的前置流程：读取运行状态 → busy 拒绝 → 占位 → 清提示 →
 * 执行 → 统一收尾。空间/备份/外置作品几个域 hook 共用这一个闸门。
 */
export function useSettingsOperationRunner(settingsOpen: boolean, notify: Notify) {
  const {
    runtime,
    cancelPending,
    refresh: refreshRuntime,
    setPolling,
    cancel,
  } = useRuntimeProgress();
  const tr = useT();
  const [settingsOperation, setSettingsOperation] = useState<SettingsOperation | null>(null);

  useEffect(() => {
    const active = settingsOpen || settingsOperation !== null;
    setPolling(active);
    return () => setPolling(false);
  }, [setPolling, settingsOpen, settingsOperation]);

  // 操作刚启动时立即读一次运行状态：事件会让进度随后持续到达，但首帧
  // 不能等 3 秒兜底轮询。
  useEffect(() => {
    if (settingsOperation !== null) void refreshRuntime().catch(() => undefined);
  }, [refreshRuntime, settingsOperation]);

  const runSettingsOperation = useCallback(async (
    operation: SettingsOperation,
    action: () => Promise<void>,
  ): Promise<void> => {
    let current: BackupRuntimeStatus;
    try {
      current = await refreshRuntime();
    } catch (error) {
      notify(errorMessage(error));
      return;
    }
    if (current.busy) {
      // 并发调度后只认同作用域冲突：设置页的任务都是全仓作用域，作品级任务
      // 不应把这里的入口全部禁掉。
      const globalConflict = current.tasks?.length
        ? current.tasks.some((task) => task.scope === "global" && task.taskKind === "userOperation")
        : current.busy;
      if (globalConflict) {
        notify(tr(SETTINGS_BUSY_MESSAGE_KEY), "warning");
        return;
      }
    }
    setSettingsOperation(operation);
    notify(null);
    try {
      await action();
    } catch (error) {
      notify(errorMessage(error));
    } finally {
      setSettingsOperation(null);
    }
  }, [notify, refreshRuntime, tr]);

  const cancelSettingsOperation = useCallback(async () => {
    try {
      const requested = await cancel(findSettingsTask(runtime)?.operationId ?? null);
      if (!requested) notify(tr("settings.operation.not-cancellable"), "warning");
    } catch (error) {
      notify(errorMessage(error));
    }
  }, [cancel, notify, runtime, tr]);

  // 任务列表为空（旧后端）时才回落到单槽字段判定。
  const settingsTask = findSettingsTask(runtime);
  const runtimeMatchesSettings = runtime.busy
    && runtime.taskKind === "userOperation"
    && runtime.operation !== null
    && SETTINGS_OPERATION_DOMAINS.has(runtime.operation);
  const visibleSettingsRuntime = settingsTask
    ? {
      ...runtime,
      busy: true,
      taskKind: settingsTask.taskKind,
      operation: settingsTask.operation,
      progressLabel: settingsTask.progressLabel,
      progressCurrent: settingsTask.progressCurrent,
      progressTotal: settingsTask.progressTotal,
    }
    : runtimeMatchesSettings
      ? runtime
      : settingsOperation
        ? {
          ...IDLE_BACKUP_RUNTIME,
          busy: true,
          operation: settingsOperation,
          progressLabel: tr(SETTINGS_OPERATION_LABELS[settingsOperation]),
        }
        : null;

  return {
    runtime,
    cancelPending,
    settingsOperation,
    visibleSettingsRuntime,
    runSettingsOperation,
    cancelSettingsOperation,
  };
}
