import { RotateCcw, SearchCheck, Trash2 } from "lucide-react";
import { RepositoryStoragePanel } from "../RepositoryStoragePanel";
import type { BackupRuntimeStatus } from "../../shared/backupRuntime";
import type { RepositoryStatus } from "../types";
import type { RepositoryMaintenance } from "../useRepositoryMaintenance";
import { formatBytes } from "../../shared/format";
import { translateUiText } from "../../shared/i18n/uiText";
import {
  cleanupReasonLabel,
  isExternalCleanupEntry,
} from "../../shared/fileCleanup";
import { useWriteGuard } from "../../shared/repositoryWriteState";

interface SpaceSettingsPageProps {
  repository: RepositoryStatus;
  maintenance: RepositoryMaintenance;
  settingsBusy: boolean;
  visibleSettingsRuntime: BackupRuntimeStatus | null;
  cancelPending: boolean;
}

export function SpaceSettingsPage({
  repository,
  maintenance,
  settingsBusy,
  visibleSettingsRuntime,
  cancelPending,
}: SpaceSettingsPageProps) {
  const writeGuard = useWriteGuard({ action: "仓库维护" });
  const {
    pendingCleanup,
    pendingCleanupSummary,
    repositoryCleanupCount,
    setExternalCleanupTarget,
    scanCandidates,
    setScanCandidates,
    setScanConfirmOpen,
    storageOverview,
    storageDiskScan,
    externalStorage,
    externalStorageBusy,
    storageOverviewBusy,
    storageOverviewError,
    refreshStorageOverview,
    scanStorageDisk,
    scanExternalStorage,
    settingsOperation,
    cancelSettingsOperation,
  } = maintenance;

  return <>
    <RepositoryStoragePanel
      ready={repository.ready}
      overview={storageOverview}
      scan={storageDiskScan}
      externalStorage={externalStorage}
      externalScanning={externalStorageBusy}
      loading={storageOverviewBusy}
      error={storageOverviewError}
      scanning={settingsOperation === "storage-scan"}
      cancelPending={cancelPending}
      busy={settingsBusy}
      busyLabel={visibleSettingsRuntime?.progressLabel ?? null}
      runtime={visibleSettingsRuntime}
      onRefresh={() => void refreshStorageOverview(true)}
      onScan={() => void scanStorageDisk()}
      onCancelScan={() => void cancelSettingsOperation()}
      onScanExternal={() => void scanExternalStorage()}
    />

    <div className="settings-section">
      <div className="settings-section-title"><Trash2 aria-hidden="true" size={17} /><h3>文件清理</h3></div>
      <div className="settings-preference-list settings-repository-actions">
        <div className="settings-preference-row">
          <span className="settings-row-icon"><Trash2 aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>待清理队列</strong>
            <small>{pendingCleanupSummary}</small>
          </span>
          <button
            className="secondary-button"
            type="button"
            onClick={() => void maintenance.retryCleanup([])}
            disabled={settingsBusy || !repository.ready || repositoryCleanupCount === 0 || writeGuard.disabled}
            title="只重试仓库内的文件；仓库外的文件需逐条确认"
          >
            <RotateCcw aria-hidden="true" size={15} />全部重试
          </button>
        </div>
        <div className="settings-preference-row">
          <span className="settings-row-icon"><SearchCheck aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>垃圾文件扫描</strong>
            <small>扫描仓库里不再被引用的文件，只列出不删除，确认后才清理。</small>
          </span>
          <button
            className="secondary-button"
            type="button"
            onClick={() => void maintenance.scanUnreferenced()}
            disabled={settingsBusy || !repository.ready || writeGuard.disabled}
          >
            <SearchCheck aria-hidden="true" size={15} />开始扫描
          </button>
        </div>
      </div>

      {pendingCleanup.length > 0 && (
        <div className="cleanup-queue" role="list" aria-label="待清理文件队列">
          {pendingCleanup.map((entry) => {
            // 仓库外文件不参与自动重放：删除它等于删除仓库之外的任意
            // 路径，必须逐条确认，且确认前要看到完整路径、所属作品与
            // 期望摘要。
            const external = isExternalCleanupEntry(entry);
            // 库外目录条目走的是「清理这个作品文件夹里的数据」确认，不是单个文件：
            // 文案要说明只删应用数据，用户的其它文件与文件夹本身按“空了才移除”处理。
            const externalDirectory = entry.pathKind === "external_directory";
            return (
              <div className="cleanup-queue-row" role="listitem" key={entry.id}>
                <div className="cleanup-queue-copy">
                  <strong title={entry.path}>{entry.path}</strong>
                  <small>
                    {externalDirectory ? "外置作品数据 · " : external ? "仓库外文件 · " : ""}
                    {cleanupReasonLabel(entry.reason)}
                    {external && ` · 所属作品：${entry.artworkTitle ?? folderName(entry.path)}`}
                    {entry.lastError ? ` · 上次失败：${translateUiText(entry.lastError)}` : external ? "" : " · 等待清理"}
                    {entry.lastAttemptMs ? ` · ${new Date(entry.lastAttemptMs).toLocaleString()}` : ""}
                  </small>
                  {external && !externalDirectory && (
                    <small title={entry.expectedSha256 ?? undefined}>
                      期望 SHA-256：{entry.expectedSha256 ?? "未记录"}
                    </small>
                  )}
                </div>
                {external ? (
                  <button
                    className="danger-button"
                    type="button"
                    disabled={settingsBusy || writeGuard.disabled}
                    onClick={() => setExternalCleanupTarget(entry)}
                  >
                    <Trash2 aria-hidden="true" size={15} />
                    {externalDirectory ? "确认清理…" : "确认删除…"}
                  </button>
                ) : (
                  <button
                    className="secondary-button"
                    type="button"
                    disabled={settingsBusy || writeGuard.disabled}
                    onClick={() => void maintenance.retryCleanup([entry.id])}
                  >
                    <RotateCcw aria-hidden="true" size={15} />重试
                  </button>
                )}
              </div>
            );
          })}
        </div>
      )}

      {scanCandidates && (
        <div className="cleanup-scan-result" role="status">
          <header>
            <strong>{scanCandidates.length > 0 ? `发现 ${scanCandidates.length} 个可清理文件` : "没有发现可清理的文件"}</strong>
            <div>
              <button className="text-button" type="button" onClick={() => setScanCandidates(null)}>关闭</button>
              {scanCandidates.length > 0 && (
                <button className="danger-button" type="button" disabled={settingsBusy || writeGuard.disabled} onClick={() => setScanConfirmOpen(true)} title={writeGuard.title}>
                  <Trash2 aria-hidden="true" size={15} />清理这些文件
                </button>
              )}
            </div>
          </header>
          {scanCandidates.length > 0 && (
            <ul className="cleanup-candidate-list">
              {scanCandidates.map((candidate) => (
                <li key={candidate.path}>
                  <span title={candidate.path}>{candidate.path}</span>
                  <small>{translateUiText(candidate.reason)} · {formatBytes(candidate.byteSize)}</small>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  </>;
}

/** 作品行已随永久删除消失时，用文件夹名标识这个作品的数据。 */
function folderName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? "未知";
}
