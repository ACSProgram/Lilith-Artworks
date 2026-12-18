import {
  Activity, Clock3, DatabaseBackup, SearchCheck, ShieldCheck,
} from "lucide-react";
import { SettingsOperationProgress } from "../SettingsOperationProgress";
import type { BackupRuntimeStatus } from "../../shared/backupRuntime";
import { formatBytes } from "../../shared/format";
import { translateUiText } from "../../shared/i18n/uiText";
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
  const writeGuard = useWriteGuard({ action: "整仓备份" });
  return <>
    <div className="settings-section">
      <div className="settings-section-title"><Clock3 aria-hidden="true" size={17} /><h3>自动备份</h3></div>
      <div className="settings-preference-list">
        <label className="settings-preference-row">
          <span className="settings-row-icon"><Clock3 aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy"><strong>自动备份调度</strong><small>{snapshot?.automaticBackupFileCount == null ? "仓库不可用" : `${snapshot.automaticBackupFileCount} 个工作文件已启用 · ${draft.pauseAutomaticBackups ? "已暂停" : "正在运行"}`}</small></span>
          <input className="switch-input" type="checkbox" checked={!draft.pauseAutomaticBackups} onChange={(event) => update({ pauseAutomaticBackups: !event.target.checked })} />
        </label>
        <div className="settings-preference-row">
          <span className="settings-row-icon"><SearchCheck aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy"><strong>默认检查方式</strong><small>{draft.automaticBackupCheckMode === "quick" ? "快速：先轻量比对，有变化再完整校验" : "全量：每次完整校验内容"}</small></span>
          <select
            aria-label="自动备份默认检查方式"
            value={draft.automaticBackupCheckMode}
            onChange={(event) => update({ automaticBackupCheckMode: event.target.value as AppSettings["automaticBackupCheckMode"] })}
          >
            <option value="quick">快速检查（推荐）</option>
            <option value="full">全量校验</option>
          </select>
        </div>
      </div>
    </div>

    <div className="settings-section">
      <div className="settings-section-title"><ShieldCheck aria-hidden="true" size={17} /><h3>完整性检查</h3></div>
      <div className="settings-preference-list">
        <label className="settings-preference-row">
          <span className="settings-row-icon"><ShieldCheck aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy">
            <strong>空闲完整性检查</strong>
            <small>{draft.idleIntegrityCheckEnabled ? "已开启" : "已关闭"}
              {" · "}
              {snapshot?.idleIntegrityPendingCount == null
                ? "仓库不可用"
                : `${snapshot.idleIntegrityPendingCount} 个历史节点待校验`}
              {draft.idleIntegrityCheckEnabled && " · 仅在主窗口隐藏或最小化时运行"}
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
            <strong>运行方式</strong>
            <small>
              应用空闲时自动检查历史版本，发现问题的版本会标在历史页对应节点上。
              暂停自动备份时这项检查一并暂停，手动发起的检查不受影响。
            </small>
          </span>
        </div>
      </div>
    </div>

    <div className="settings-section">
      <div className="settings-section-title"><DatabaseBackup aria-hidden="true" size={17} /><h3>整仓备份</h3></div>
      <div className="settings-preference-list settings-repository-actions">
        <div className="settings-preference-row">
          <span className="settings-row-icon"><DatabaseBackup aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>创建备份</strong>
            <small>把数据库和全部仓库文件复制到新位置并校验副本。恢复时选择副本里的 repository 文件夹；外置作品按下方勾选一并备份，恢复后可在“外置作品”页批量重新定位。</small>
          </span>
          <button className="secondary-button" type="button" onClick={() => void backupRepository()} disabled={settingsBusy || !repository.ready || writeGuard.disabled} title={writeGuard.title}>
            <DatabaseBackup aria-hidden="true" size={15} />创建备份
          </button>
        </div>
      </div>

      {backupExternalError && (
        <div className="settings-backup-result is-warning" role="alert">
          <strong>无法读取外置作品列表</strong>
          <small>
            {backupExternalError}
            {" "}本次备份会包含所有可用的外置作品；如需排除某些作品，请先重试读取。
          </small>
          <small>
            <button
              className="secondary-button"
              type="button"
              onClick={() => void refreshBackupExternalArtworks()}
              disabled={settingsBusy}
            >
              重试读取
            </button>
          </small>
        </div>
      )}

      {backupExternalArtworks != null && backupExternalArtworks.length > 0 && (
        <div className="settings-backup-external">
          <div className="settings-backup-external-head">
            <strong>包含的外置作品</strong>
            <small>默认全部包含；不可用的作品无法勾选。</small>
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
                        {unavailable && <small className="settings-external-state is-danger">不可用</small>}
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
          <strong>最近一次结果</strong>
          <small>
            {new Date(lastRepositoryBackup.completedAtMs).toLocaleString()} ·
            {" "}{lastRepositoryBackup.report.fileCount} 个文件 ·
            {" "}{formatBytes(lastRepositoryBackup.report.totalBytes)}
          </small>
          <small>
            历史节点 {lastRepositoryBackup.report.historyNodes} ·
            成品 {lastRepositoryBackup.report.finalArtifacts} ·
            认证记录 {lastRepositoryBackup.report.certificationRecords}
          </small>
          <small title={lastRepositoryBackup.report.repositoryPath}>
            恢复副本：{lastRepositoryBackup.report.repositoryPath}
          </small>
          {(lastRepositoryBackup.report.externalIncludedArtworks > 0
            || lastRepositoryBackup.report.externalExcludedArtworks > 0) && (
            <small>
              外置作品 {lastRepositoryBackup.report.externalIncludedArtworks} 个包含 ·
              {" "}{formatBytes(lastRepositoryBackup.report.externalBytes)}
              {lastRepositoryBackup.report.externalExcludedArtworks > 0
                ? ` · 未包含 ${lastRepositoryBackup.report.externalExcludedArtworks} 个`
                : ""}
            </small>
          )}
        </div>
      ) : (
        <p className="settings-backup-empty">
          还没有备份记录
        </p>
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
