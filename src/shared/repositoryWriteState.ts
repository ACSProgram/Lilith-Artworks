import { IDLE_BACKUP_RUNTIME, useOptionalRuntimeProgress } from "./runtimeProgressContext";
import { translateUiText } from "./i18n/uiText";

export function useRepositoryWriteState() {
  const runtime = useOptionalRuntimeProgress()?.runtime ?? IDLE_BACKUP_RUNTIME;
  const tasks = runtime.tasks ?? [];
  // 仓库级维护屏障只由全仓任务持有；作品作用域任务即使带了标记也只影响它自己，
  // 不能据此禁用全局写入。
  const exclusiveTask = tasks.find(
    (task) => task.scope === "global" && task.repositoryMaintenance,
  );

  const canWrite = (artworkId?: string | null) => {
    if (exclusiveTask) return false;
    return !tasks.some((task) => task.scope === "artwork" && task.artworkId === artworkId);
  };

  const blockedReason = exclusiveTask
    ? `${translateUiText(exclusiveTask.progressLabel) || "仓库维护"}，仓库级维护期间所有作品写入暂不可用`
    : null;

  return { runtime, tasks, exclusiveTask, canWrite, blockedReason };
}

export function useWriteGuard({ artworkId, action }: { artworkId?: string | null; action: string }) {
  const { canWrite, blockedReason, tasks } = useRepositoryWriteState();
  const blocked = !canWrite(artworkId);
  const scopedTask = tasks.find((task) => task.scope === "artwork" && task.artworkId === artworkId);
  const reason = blockedReason ?? (scopedTask
    ? "该作品正在执行维护任务，稍后可继续"
    : null);
  return {
    disabled: blocked,
    title: blocked ? reason ?? `${action}暂不可用` : undefined,
  };
}
