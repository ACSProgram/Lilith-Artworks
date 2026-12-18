import { IDLE_BACKUP_RUNTIME, useOptionalRuntimeProgress } from "./runtimeProgressContext";
import { t, translateUiText, useT } from "./i18n/index";

export function useRepositoryWriteState() {
  const t = useT();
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
    ? t("common.write-guard.repository-blocked", {
      label: translateUiText(exclusiveTask.progressLabel) || t("common.write-guard.repository-maintenance"),
    })
    : null;

  return { runtime, tasks, exclusiveTask, canWrite, blockedReason };
}

export function useWriteGuard({ artworkId, action }: { artworkId?: string | null; action: string }) {
  const t = useT();
  const { canWrite, blockedReason, tasks } = useRepositoryWriteState();
  const blocked = !canWrite(artworkId);
  const scopedTask = tasks.find((task) => task.scope === "artwork" && task.artworkId === artworkId);
  const reason = blockedReason ?? (scopedTask
    ? t("common.write-guard.artwork-busy")
    : null);
  return {
    disabled: blocked,
    title: blocked ? reason ?? t("common.write-guard.action-unavailable", { action }) : undefined,
  };
}
