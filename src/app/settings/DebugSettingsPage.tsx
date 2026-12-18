import { Activity, Bug, FolderOpen } from "lucide-react";
import type { DiagnosticsStatus } from "../../shared/diagnostics";
import type { SettingsSnapshot } from "../types";
import type { OpenSettingsFolder } from "./shared";
import { useT } from "../../shared/i18n/index";

interface DebugSettingsPageProps {
  diagnostics: DiagnosticsStatus | null;
  snapshot: SettingsSnapshot | null;
  onToggleDiagnostics: (enabled: boolean) => Promise<void>;
  openFolder: OpenSettingsFolder;
}

export function DebugSettingsPage({
  diagnostics,
  snapshot,
  onToggleDiagnostics,
  openFolder,
}: DebugSettingsPageProps) {
  const t = useT();
  return <div className="settings-section">
    <div className="settings-section-title"><Bug aria-hidden="true" size={17} /><h3>{t("settings.debug.title")}</h3></div>
    <div className="settings-preference-list">
      <label className="settings-preference-row">
        <span className="settings-row-icon"><Activity aria-hidden="true" size={17} /></span>
        <span className="settings-row-copy">
          <strong>{t("settings.debug.detail-logs")}</strong>
          <small>
            {diagnostics?.enabled
              ? t("settings.debug.enabled-level", { level: String(diagnostics.level) })
              : t("settings.debug.disabled-note")}
          </small>
        </span>
        <input
          className="switch-input"
          type="checkbox"
          aria-label={t("settings.debug.detail-logs")}
          checked={diagnostics?.enabled ?? false}
          onChange={(event) => void onToggleDiagnostics(event.target.checked)}
        />
      </label>
      <div className="settings-preference-row">
        <span className="settings-row-icon"><FolderOpen aria-hidden="true" size={17} /></span>
        <span className="settings-row-copy"><strong>{t("settings.debug.log-folder")}</strong><small title={snapshot?.logDirectory}>{snapshot?.logDirectory ?? t("settings.debug.log-dir-not-ready")}</small></span>
        <button className="secondary-button" type="button" onClick={() => void openFolder("openLogDirectory")}><FolderOpen aria-hidden="true" size={15} />{t("settings.action.open")}</button>
      </div>
    </div>
  </div>;
}
