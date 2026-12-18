import { LoaderCircle, X } from "lucide-react";
import { useEffect } from "react";
import { formatProgressPercent } from "../shared/format";
import { useRuntimeProgress } from "../shared/runtimeProgressContext";
import { useRepositoryWriteState } from "../shared/repositoryWriteState";
import { translateUiText, useT } from "../shared/i18n/index";

export function RepositoryWriteBanner() {
  const t = useT();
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
  const label = translateUiText(exclusiveTask.progressLabel) || t("app.write-banner.default-title");

  return (
    <aside className="repository-write-banner" role="status" aria-live="polite">
      <LoaderCircle className="spin" aria-hidden="true" size={16} />
      <span>{label}{progress === null ? t("app.write-banner.unavailable-suffix") : t("app.write-banner.unavailable-suffix-progress", { progress: String(progress) })}</span>
      <button
        className="icon-button"
        type="button"
        title={t("app.operation.cancel-aria")}
        aria-label={t("app.operation.cancel-aria")}
        disabled={cancelPending}
        onClick={() => void cancel(exclusiveTask.operationId)}
      >
        {cancelPending ? <LoaderCircle className="spin" size={15} /> : <X size={15} />}
      </button>
    </aside>
  );
}
