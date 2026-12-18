import { LoaderCircle, X } from "lucide-react";
import type { BackupRuntimeStatus } from "../shared/backupRuntime";
import { formatProgressPercent } from "../shared/format";
import { translateUiText, useT } from "../shared/i18n/index";

export function SettingsOperationProgress({
  runtime,
  cancelPending,
  onCancel,
}: {
  runtime: BackupRuntimeStatus;
  cancelPending: boolean;
  onCancel: () => void;
}) {
  const t = useT();
  const hasTotal = runtime.progressTotal > 0;
  return (
    <div className="settings-operation-progress" role="status" aria-live="polite">
      <div>
        <LoaderCircle className="spin" aria-hidden="true" size={15} />
        <span>{translateUiText(runtime.progressLabel) || t("app.operation-progress.default-label")}</span>
        <strong>{hasTotal ? formatProgressPercent(runtime.progressCurrent, runtime.progressTotal) : t("app.operation-progress.preparing")}</strong>
      </div>
      <progress value={runtime.progressCurrent} max={Math.max(runtime.progressTotal, 1)} />
      <button
        className="icon-button"
        type="button"
        title={t("app.operation.cancel-aria")}
        aria-label={t("app.operation.cancel-aria")}
        disabled={cancelPending}
        onClick={onCancel}
      >
        {cancelPending ? <LoaderCircle className="spin" aria-hidden="true" size={15} /> : <X aria-hidden="true" size={15} />}
      </button>
    </div>
  );
}
