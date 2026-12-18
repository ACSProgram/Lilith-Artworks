import { LoaderCircle, X } from "lucide-react";
import { useEffect } from "react";
import { formatProgressPercent } from "../shared/format";
import { useRuntimeProgress } from "../shared/runtimeProgressContext";
import { useRepositoryWriteState } from "../shared/repositoryWriteState";
import { translateUiText } from "../shared/i18n/uiText";

export function RepositoryWriteBanner() {
  const { exclusiveTask } = useRepositoryWriteState();
  const { cancel, cancelPending, refresh } = useRuntimeProgress();
  useEffect(() => {
    let disposed = false;
    const poll = () => {
      if (!disposed) void refresh().catch(() => undefined);
    };
    poll();
    const timer = window.setInterval(poll, 3_000);
    return () => {
      disposed = true;
      window.clearInterval(timer);
    };
  }, [refresh]);
  if (!exclusiveTask) return null;

  const progress = exclusiveTask.progressTotal > 0
    ? formatProgressPercent(exclusiveTask.progressCurrent, exclusiveTask.progressTotal)
    : null;
  const label = translateUiText(exclusiveTask.progressLabel) || "仓库维护进行中";

  return (
    <aside className="repository-write-banner" role="status" aria-live="polite">
      <LoaderCircle className="spin" aria-hidden="true" size={16} />
      <span>{label}{progress === null ? " · 仓库级维护期间所有作品写入暂不可用" : ` · ${progress} · 仓库级维护期间所有作品写入暂不可用`}</span>
      <button
        className="icon-button"
        type="button"
        title="取消当前操作"
        aria-label="取消当前操作"
        disabled={cancelPending}
        onClick={() => void cancel(exclusiveTask.operationId)}
      >
        {cancelPending ? <LoaderCircle className="spin" size={15} /> : <X size={15} />}
      </button>
    </aside>
  );
}
