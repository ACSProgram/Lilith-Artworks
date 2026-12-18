import { FolderOpen, Gauge, Layers, ShieldCheck } from "lucide-react";
import { SettingsOperationProgress } from "../SettingsOperationProgress";
import type { BackupRuntimeStatus } from "../../shared/backupRuntime";
import type { AppSettings, RepositoryStatus } from "../types";
import type { SettingsUpdate } from "./shared";
import { useWriteGuard } from "../../shared/repositoryWriteState";
import { useT } from "../../shared/i18n/index";

interface RepositorySettingsPageProps {
  draft: AppSettings;
  repository: RepositoryStatus;
  update: SettingsUpdate;
  settingsBusy: boolean;
  onChangeRepository: () => void;
  scrubRepository: () => Promise<void>;
  cancelSettingsOperation: () => Promise<void>;
  visibleSettingsRuntime: BackupRuntimeStatus | null;
  cancelPending: boolean;
}

export function RepositorySettingsPage({
  draft,
  repository,
  update,
  settingsBusy,
  onChangeRepository,
  scrubRepository,
  cancelSettingsOperation,
  visibleSettingsRuntime,
  cancelPending,
}: RepositorySettingsPageProps) {
  const t = useT();
  const writeGuard = useWriteGuard({ action: t("settings.repository.scrub-action") });
  return <>
    <div className="settings-section">
      <div className="settings-section-title"><FolderOpen aria-hidden="true" size={17} /><h3>{t("settings.repository.title")}</h3></div>
      <div className="settings-path-field">
        <label htmlFor="repository-path">{t("settings.repository.location-label")}</label>
        <div className="path-control">
          <input id="repository-path" aria-label={t("settings.repository.location-aria")} value={draft.repositoryPath} readOnly placeholder={t("settings.repository.not-configured")} />
          <button className="secondary-button" type="button" onClick={onChangeRepository}><FolderOpen aria-hidden="true" size={15} />{t("settings.repository.change-repository")}</button>
        </div>
        <small className="settings-field-hint">{t("settings.repository.location-hint")}</small>
      </div>
      <div className="settings-preference-list settings-repository-actions">
        <div className="settings-preference-row">
          <span className="settings-row-icon"><ShieldCheck aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy"><strong>{t("settings.repository.integrity-title")}</strong><small>{t("settings.repository.integrity-hint")}</small></span>
          <button className="secondary-button" type="button" onClick={() => void scrubRepository()} disabled={settingsBusy || !repository.ready || writeGuard.disabled} title={writeGuard.title}>
            <ShieldCheck aria-hidden="true" size={15} />{t("settings.repository.start-check")}
          </button>
        </div>
      </div>
      {visibleSettingsRuntime && (
        <SettingsOperationProgress
          runtime={visibleSettingsRuntime}
          cancelPending={cancelPending}
          onCancel={() => void cancelSettingsOperation()}
        />
      )}
    </div>

    <div className="settings-section">
      <div className="settings-section-title"><Gauge aria-hidden="true" size={17} /><h3>{t("settings.repository.concurrency-level")}</h3></div>
      <div className="settings-preference-list">
        <div className="settings-preference-row">
          <span className="settings-row-icon"><Gauge aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>{t("settings.repository.long-task-concurrency")}</strong>
            <small>
              {t("settings.repository.concurrency-description")}</small>
          </span>
          <div className="segmented-control settings-level-control" role="radiogroup" aria-label={t("settings.repository.concurrency-level")}>
            {([
              { level: "low", label: t("settings.repository.level-low"), detail: t("settings.repository.level-low-detail") },
              { level: "medium", label: t("settings.repository.level-medium"), detail: t("settings.repository.level-medium-detail") },
              { level: "high", label: t("settings.repository.level-high"), detail: t("settings.repository.level-high-detail") },
            ] as const).map(({ level, label, detail }) => (
              <button
                key={level}
                type="button"
                role="radio"
                aria-checked={draft.concurrencyLevel === level}
                className={draft.concurrencyLevel === level ? "active" : ""}
                onClick={() => update({ concurrencyLevel: level })}
              >
                <strong>{label}</strong>
                <small>{detail}</small>
              </button>
            ))}
          </div>
        </div>
      </div>
    </div>

    <div className="settings-section">
      <div className="settings-section-title"><Layers aria-hidden="true" size={17} /><h3>{t("settings.repository.storage-format")}</h3></div>
      <div className="settings-preference-list">
        <label className="settings-preference-row">
          <span className="settings-row-icon"><Layers aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>{t("settings.repository.storage-format-v2")}</strong>
            <small>{t("settings.repository.storage-format-description")}</small>
          </span>
          <input
            className="switch-input"
            type="checkbox"
            aria-label={t("settings.repository.storage-format-v2")}
            checked={draft.chunkFileFormatV2}
            onChange={(event) => update({ chunkFileFormatV2: event.target.checked })}
          />
        </label>
      </div>
    </div>
  </>;
}
