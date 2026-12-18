import { useState } from "react";
import {
  AlertTriangle, FolderSearch, HardDrive, LoaderCircle, MapPin, MoveRight, RefreshCw,
} from "lucide-react";
import { ConfirmDialog } from "../../shared/ConfirmDialog";
import { formatBytes } from "../../shared/format";
import { translateUiText, type MessageKey, useT } from "../../shared/i18n/index";
import { useWriteGuard } from "../../shared/repositoryWriteState";
import { SettingsOperationProgress } from "../SettingsOperationProgress";
import type { RepositoryMaintenance } from "../useRepositoryMaintenance";
import type { RepositoryStatus } from "../types";
import { groupRelocationTargets } from "./externalArtworkGroups";

interface ExternalArtworkSettingsPageProps {
  repository: RepositoryStatus;
  maintenance: RepositoryMaintenance;
  settingsBusy: boolean;
  cancelSettingsOperation: () => Promise<void>;
  visibleSettingsRuntime: import("../../shared/backupRuntime").BackupRuntimeStatus | null;
  cancelPending: boolean;
}

const STATE_LABELS: Record<string, { label: MessageKey; tone: string }> = {
  ready: { label: "settings.external.state.ready", tone: "ok" },
  offline: { label: "settings.external.state.offline", tone: "warn" },
  foreignDatabase: { label: "settings.external.state.foreign-database", tone: "danger" },
  corrupt: { label: "settings.external.state.corrupt", tone: "danger" },
  unavailable: { label: "settings.external.state.unavailable", tone: "warn" },
  versionMismatch: { label: "settings.external.state.version-mismatch", tone: "danger" },
  notMigrated: { label: "settings.external.state.not-migrated", tone: "warn" },
};

/** 外置作品管理页：只读列表 + 单个/批量重新定位 + 转到库内。 */
export function ExternalArtworkSettingsPage({
  repository,
  maintenance,
  settingsBusy,
  cancelSettingsOperation,
  visibleSettingsRuntime,
  cancelPending,
}: ExternalArtworkSettingsPageProps) {
  const t = useT();
  const writeGuard = useWriteGuard({ action: t("settings.external.write-guard-action") });
  const [moveTarget, setMoveTarget] = useState<{ artworkId: string; title: string } | null>(null);
  const {
    externalArtworks,
    externalArtworksBusy,
    externalArtworksError,
    lastExternalRelocation,
    lastExternalMove,
    refreshExternalArtworks,
    relocateExternalArtwork,
    relocateExternalArtworksInDirectory,
    moveExternalArtworkToInternal,
  } = maintenance;
  const disabled = settingsBusy || !repository.ready || writeGuard.disabled;
  const relocationGroups = groupRelocationTargets(externalArtworks ?? []);
  const attentionCount = (externalArtworks ?? []).filter((artwork) => artwork.state !== "ready").length;

  return <>
    <div className="settings-section">
      <div className="settings-section-title"><HardDrive aria-hidden="true" size={17} /><h3>{t("settings.external.title")}</h3></div>
      <p className="settings-external-intro">
        {t("settings.external.intro")}</p>

      {relocationGroups.length > 0 && (
        <div className="settings-external-groups">
          {relocationGroups.map((group) => (
            <div className="settings-external-group" key={group.directory}>
              <span className="settings-external-group-copy">
                <strong><MapPin aria-hidden="true" size={14} />{t("settings.external.works-not-found", { count: group.works.length })}</strong>
                <small title={group.directory}>{t("settings.external.original-location", { directory: group.directory })}</small>
              </span>
              <button
                className="secondary-button"
                type="button"
                onClick={() => void relocateExternalArtworksInDirectory(group.directory)}
                disabled={disabled}
                title={writeGuard.title}
              >
                {t("settings.external.choose-new-location")}</button>
            </div>
          ))}
        </div>
      )}

      {externalArtworksError && (
        <div className="settings-backup-result is-warning" role="alert">
          <strong><AlertTriangle aria-hidden="true" size={15} /> {t("settings.external.read-error")}</strong>
          <small>{externalArtworksError}</small>
        </div>
      )}

      <div className="settings-external-list">
        <div className="settings-external-head">
          <span className="settings-external-summary">
            {externalArtworks == null
              ? (externalArtworksBusy ? t("settings.external.loading") : t("settings.external.not-loaded"))
              : t("settings.external.summary-total", { count: externalArtworks.length }) + (attentionCount > 0 ? t("settings.external.summary-attention", { count: attentionCount }) : "")}
          </span>
          <div className="settings-external-head-actions">
            <button
              className="secondary-button"
              type="button"
              onClick={() => void relocateExternalArtworksInDirectory()}
              disabled={disabled}
              title={t("settings.external.relocate-batch-hint")}
            >
              <FolderSearch aria-hidden="true" size={15} />{t("settings.external.relocate-batch")}
            </button>
            <button
              className="secondary-button"
              type="button"
              onClick={() => void refreshExternalArtworks()}
              disabled={externalArtworksBusy || settingsBusy || !repository.ready}
              title={t("settings.external.refresh-hint")}
            >
              {externalArtworksBusy
                ? <LoaderCircle className="spin" aria-hidden="true" size={15} />
                : <RefreshCw aria-hidden="true" size={15} />}{t("settings.external.refresh")}
            </button>
          </div>
        </div>
        {externalArtworks != null && externalArtworks.length === 0 && (
          <p className="settings-external-empty">{t("settings.external.empty")}</p>
        )}
        {externalArtworks?.map((artwork) => {
          const state = STATE_LABELS[artwork.state] ?? STATE_LABELS.unavailable;
          return (
            <div key={artwork.artworkId} className="settings-external-row">
              <span className={`settings-external-state is-${state.tone}`}>{t(state.label)}</span>
              <div className="settings-external-copy">
                <strong>
                  {artwork.title}
                  {artwork.trashed && <small className="settings-external-tag">{t("settings.external.trashed-tag")}</small>}
                </strong>
                <small className="settings-external-path" title={artwork.storageRoot}>{artwork.storageRoot}</small>
                <small>
                  {artwork.schemaVersion != null ? t("settings.external.schema-version", { version: artwork.schemaVersion }) : ""}
                  {artwork.state === "ready"
                    ? t("settings.external.ready-summary", { size: formatBytes(artwork.managedBytes ?? 0), files: artwork.managedFiles ?? 0 })
                    : translateUiText(artwork.detail) || t("settings.external.storage-unavailable")}
                  {artwork.otherEntries != null && artwork.otherEntries > 0
                    ? t("settings.external.other-entries", { count: artwork.otherEntries })
                    : ""}
                </small>
              </div>
              <div className="settings-external-actions">
                <button
                  className="secondary-button"
                  type="button"
                  onClick={() => void relocateExternalArtwork(artwork.artworkId)}
                  disabled={disabled}
                  title={writeGuard.title}
                >
                  {t("settings.external.relocate")}</button>
                <button
                  className="secondary-button"
                  type="button"
                  onClick={() => setMoveTarget({ artworkId: artwork.artworkId, title: artwork.title })}
                  disabled={disabled || artwork.state !== "ready"}
                  title={artwork.state === "ready" ? writeGuard.title : t("settings.external.move-internal-disabled")}
                >
                  {t("settings.external.move-internal")}</button>
              </div>
            </div>
          );
        })}
      </div>

      {lastExternalRelocation && (
        <div className="settings-backup-result" role="status">
          <strong>{t("settings.external.last-relocation")}</strong>
          <small>
            {t("settings.external.relocation-summary", { folders: lastExternalRelocation.candidateCount, located: lastExternalRelocation.relocated.length, directory: lastExternalRelocation.directory })}
          </small>
          {lastExternalRelocation.failed.map((failure) => (
            <small key={failure.artworkId} className="is-danger-text">
              {t("settings.external.failure-entry", { title: failure.title, reason: translateUiText(failure.reason) })}
            </small>
          ))}
          {lastExternalRelocation.unmatchedCandidates.map((path) => (
            <small key={path}>{t("settings.external.unmatched-folder", { path })}</small>
          ))}
          {lastExternalRelocation.unreadableCandidates.map((candidate) => (
            <small key={candidate.path} className="is-danger-text">
              {t("settings.external.unreadable-folder", { path: candidate.path, reason: translateUiText(candidate.reason) })}
            </small>
          ))}
        </div>
      )}
      {lastExternalMove && (
        <div className="settings-backup-result" role="status">
          <strong>{t("settings.external.last-move")}</strong>
          <small>{lastExternalMove.title} → {lastExternalMove.to}</small>
          <small>
            {t("settings.external.move-files", { count: lastExternalMove.files, size: formatBytes(lastExternalMove.bytes) })}
            {lastExternalMove.cleanupError
              ? t("settings.external.move-cleanup-failed", { reason: translateUiText(lastExternalMove.cleanupError) })
              : lastExternalMove.cleanupPending
                ? t("settings.external.move-cleanup-pending")
                : ""}
          </small>
        </div>
      )}
      {visibleSettingsRuntime && (
        <SettingsOperationProgress
          runtime={visibleSettingsRuntime}
          cancelPending={cancelPending}
          onCancel={() => void cancelSettingsOperation()}
        />
      )}
    </div>

    {moveTarget && (
      <ConfirmDialog
        view={{
          icon: <MoveRight size={20} />,
          eyebrow: t("settings.external.move-confirm.eyebrow"),
          title: t("settings.external.move-confirm.title"),
          subject: moveTarget.title,
          description: t("settings.external.move-confirm.description-first")
            + t("settings.external.move-confirm.description-second"),
          detail: t("settings.external.move-confirm.detail-first")
            + t("settings.external.move-confirm.detail-second"),
          action: t("settings.external.move-internal"),
          danger: false,
        }}
        busy={settingsBusy}
        onCancel={() => setMoveTarget(null)}
        onConfirm={() => {
          const target = moveTarget;
          // 底层复制可取消，但确认框不提供「取消操作」入口：按共享控件的契约，
          // 不可中断的操作确认后立即关窗，失败由设置页的错误提示承担。
          setMoveTarget(null);
          void moveExternalArtworkToInternal(target.artworkId);
        }}
      />
    )}
  </>;
}
