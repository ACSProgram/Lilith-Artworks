import {
  Activity, Clock3, DatabaseBackup, SearchCheck, ShieldCheck,
} from "lucide-react";
import { SettingsOperationProgress } from "../SettingsOperationProgress";
import type { BackupRuntimeStatus } from "../../shared/backupRuntime";
import { formatBytes } from "../../shared/format";
import { translateUiText, useT, useLocale, formatDateTime } from "../../shared/i18n/index";
import type {
  AppSettings,
  ExternalArtworkStorage,
  RepositoryStatus,
  SettingsSnapshot,
} from "../types";
import type { RepositoryBackupResult } from "../useRepositoryMaintenance";
import type { SettingsUpdate } from "./shared";
import { useWriteGuard } from "../../shared/repositoryWriteState";

interface BackupSettingsPageProps {
  draft: AppSettings;
  snapshot: SettingsSnapshot | null;
  repository: RepositoryStatus;
  update: SettingsUpdate;
  settingsBusy: boolean;
  backupRepository: () => Promise<void>;
  backupExternalArtworks: ExternalArtworkStorage[] | null;
  backupExternalError: string | null;
  backupExternalSelection: Set<string>;
  toggleBackupExternalArtwork: (artworkId: string, selected: boolean) => void;
  refreshBackupExternalArtworks: () => Promise<void>;
  cancelSettingsOperation: () => Promise<void>;
  visibleSettingsRuntime: BackupRuntimeStatus | null;
  cancelPending: boolean;
  lastRepositoryBackup: RepositoryBackupResult | null;
}

export function BackupSettingsPage({
  draft,
  snapshot,
  repository,
  update,
  settingsBusy,
  backupRepository,
  backupExternalArtworks,
  backupExternalError,
  backupExternalSelection,
  toggleBackupExternalArtwork,
  refreshBackupExternalArtworks,
  cancelSettingsOperation,
  visibleSettingsRuntime,
  cancelPending,
  lastRepositoryBackup,
}: BackupSettingsPageProps) {
  const t = useT();
  const locale = useLocale();
  const writeGuard = useWriteGuard({ action: t("settings.backup.title") });
  return <>
    <div className="settings-section">
      <div className="settings-section-title"><Clock3 aria-hidden="true" size={17} /><h3>{t("settings.backup.automatic")}</h3></div>
      <div className="settings-preference-list">
        <label className="settings-preference-row">
          <span className="settings-row-icon"><Clock3 aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy"><strong>{t("settings.backup.schedule-title")}</strong><small>{snapshot?.automaticBackupFileCount == null ? t("app.repository.unavailable") : t("settings.backup.schedule-summary", { count: snapshot.automaticBackupFileCount, status: draft.pauseAutomaticBackups ? t("settings.backup.paused") : t("settings.backup.running") })}</small></span>
          <input className="switch-input" type="checkbox" checked={!draft.pauseAutomaticBackups} onChange={(event) => update({ pauseAutomaticBackups: !event.target.checked })} />
        </label>
        <div className="settings-preference-row">
          <span className="settings-row-icon"><SearchCheck aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy"><strong>{t("settings.backup.check-mode")}</strong><small>{draft.automaticBackupCheckMode === "quick" ? t("settings.backup.check-mode-quick-description") : t("settings.backup.check-mode-full-description")}</small></span>
          <select
            aria-label={t("settings.backup.check-mode-aria")}
            value={draft.automaticBackupCheckMode}
            onChange={(event) => update({ automaticBackupCheckMode: event.target.value as AppSettings["automaticBackupCheckMode"] })}
          >
            <option value="quick">{t("settings.backup.check-mode-quick")}</option>
            <option value="full">{t("settings.backup.check-mode-full")}</option>
          </select>
        </div>
      </div>
    </div>

    <div className="settings-section">
      <div className="settings-section-title"><ShieldCheck aria-hidden="true" size={17} /><h3>{t("settings.backup.idle-integrity-title")}</h3></div>
      <div className="settings-preference-list">
        <label className="settings-preference-row">
          <span className="settings-row-icon"><ShieldCheck aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy">
            <strong>{t("settings.backup.idle-integrity-toggle")}</strong>
            <small>{draft.idleIntegrityCheckEnabled ? t("settings.backup.idle-enabled") : t("settings.backup.idle-disabled")}
              {" · "}
              {snapshot?.idleIntegrityPendingCount == null
                ? t("app.repository.unavailable")
                : t("settings.backup.idle-pending", { count: String(snapshot.idleIntegrityPendingCount) })}
              {draft.idleIntegrityCheckEnabled && t("settings.backup.idle-only-when-hidden")}
            </small>
          </span>
          <input
            className="switch-input"
            type="checkbox"
            checked={draft.idleIntegrityCheckEnabled}
            onChange={(event) => update({ idleIntegrityCheckEnabled: event.target.checked })}
          />
        </label>
        <div className="settings-preference-row">
          <span className="settings-row-icon"><Activity aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>{t("settings.backup.run-mode")}</strong>
            <small>
              {t("settings.backup.idle-description")}</small>
          </span>
        </div>
      </div>
    </div>

    <div className="settings-section">
      <div className="settings-section-title"><DatabaseBackup aria-hidden="true" size={17} /><h3>{t("settings.backup.title")}</h3></div>
      <div className="settings-preference-list settings-repository-actions">
        <div className="settings-preference-row">
          <span className="settings-row-icon"><DatabaseBackup aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>{t("settings.backup.create")}</strong>
            <small>{t("settings.backup.create-description")}</small>
          </span>
          <button className="secondary-button" type="button" onClick={() => void backupRepository()} disabled={settingsBusy || !repository.ready || writeGuard.disabled} title={writeGuard.title}>
            <DatabaseBackup aria-hidden="true" size={15} />{t("settings.backup.create")}
          </button>
        </div>
      </div>

      {backupExternalError && (
        <div className="settings-backup-result is-warning" role="alert">
          <strong>{t("settings.backup.external-list-error")}</strong>
          <small>
            {backupExternalError}
            {" "}{t("settings.backup.external-error-hint")}
          </small>
          <small>
            <button
              className="secondary-button"
              type="button"
              onClick={() => void refreshBackupExternalArtworks()}
              disabled={settingsBusy}
            >
              {t("settings.backup.retry-external-list")}</button>
          </small>
        </div>
      )}

      {backupExternalArtworks != null && backupExternalArtworks.length > 0 && (
        <div className="settings-backup-external">
          <div className="settings-backup-external-head">
            <strong>{t("settings.backup.included-external-title")}</strong>
            <small>{t("settings.backup.included-external-hint")}</small>
          </div>
          <ul>
            {backupExternalArtworks.map((artwork) => {
              const unavailable = artwork.unavailableReason !== null;
              return (
                <li key={artwork.artworkId} className={unavailable ? "is-offline" : ""}>
                  <label>
                    <input
                      type="checkbox"
                      checked={!unavailable && backupExternalSelection.has(artwork.artworkId)}
                      disabled={unavailable || settingsBusy}
                      onChange={(event) => toggleBackupExternalArtwork(artwork.artworkId, event.target.checked)}
                    />
                    <span className="settings-external-copy">
                      <strong>
                        {artwork.title}
                        {unavailable && <small className="settings-external-state is-danger">{t("settings.backup.unavailable")}</small>}
                      </strong>
                      <small title={artwork.storageRoot}>{artwork.storageRoot}</small>
                    </span>
                    <small className={`settings-backup-external-size${unavailable ? " is-reason" : ""}`}>
                      {unavailable ? translateUiText(artwork.unavailableReason) : formatBytes(artwork.managedBytes ?? 0)}
                    </small>
                  </label>
                </li>
              );
            })}
          </ul>
        </div>
      )}
      {lastRepositoryBackup ? (
        <div className="settings-backup-result" role="status">
          <strong>{t("settings.backup.last-result")}</strong>
          <small>
            {formatDateTime(lastRepositoryBackup.completedAtMs, locale)} ·
            {" "}{t("settings.backup.result-files", { count: lastRepositoryBackup.report.fileCount })}
            {" "}{formatBytes(lastRepositoryBackup.report.totalBytes)}
          </small>
          <small>
            {t("settings.backup.result-counts", { historyNodes: lastRepositoryBackup.report.historyNodes, finalArtifacts: lastRepositoryBackup.report.finalArtifacts, certifications: lastRepositoryBackup.report.certificationRecords })}
          </small>
          <small title={lastRepositoryBackup.report.repositoryPath}>
            {t("settings.backup.result-repository", { path: lastRepositoryBackup.report.repositoryPath })}
          </small>
          {(lastRepositoryBackup.report.externalIncludedArtworks > 0
            || lastRepositoryBackup.report.externalExcludedArtworks > 0) && (
            <small>
              {t("settings.backup.result-external", { count: lastRepositoryBackup.report.externalIncludedArtworks, size: formatBytes(lastRepositoryBackup.report.externalBytes) })}
              {lastRepositoryBackup.report.externalExcludedArtworks > 0
                ? t("settings.backup.result-external-excluded", { count: String(lastRepositoryBackup.report.externalExcludedArtworks) })
                : ""}
            </small>
          )}
        </div>
      ) : (
        <p className="settings-backup-empty">
          {t("settings.backup.empty")}</p>
      )}
      {visibleSettingsRuntime && (
        <SettingsOperationProgress
          runtime={visibleSettingsRuntime}
          cancelPending={cancelPending}
          onCancel={() => void cancelSettingsOperation()}
        />
      )}
    </div>
  </>;
}
