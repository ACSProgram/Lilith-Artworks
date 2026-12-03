import { useState } from "react";
import {
  AlertTriangle, FolderSearch, HardDrive, MapPin, MoveRight, RefreshCw, ShieldAlert,
} from "lucide-react";
import { ConfirmDialog } from "../../shared/ConfirmDialog";
import { formatBytes } from "../../shared/format";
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

const STATE_LABELS: Record<string, { label: string; tone: string }> = {
  ready: { label: "就绪", tone: "ok" },
  offline: { label: "离线", tone: "warn" },
  foreignDatabase: { label: "插错盘", tone: "danger" },
  corrupt: { label: "损坏", tone: "danger" },
  unavailable: { label: "无法检查", tone: "warn" },
  versionMismatch: { label: "版本不符", tone: "danger" },
  notMigrated: { label: "未迁移", tone: "warn" },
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
  const writeGuard = useWriteGuard({ action: "管理外置作品" });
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

  return <>
    <div className="settings-section">
      <div className="settings-section-title"><HardDrive aria-hidden="true" size={17} /><h3>外置作品</h3></div>
      <div className="settings-preference-list settings-repository-actions">
        <div className="settings-preference-row">
          <span className="settings-row-icon"><FolderSearch aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>批量重新定位</strong>
            <small>
              盘符变了或整盘换了位置时，选一个新位置（可以选备份包里的 external-artworks 文件夹，
              它会一次配对多个原位置的作品）；只按作品库里的身份配对，不按文件夹名猜。
              不会移动或删除任何文件。
            </small>
          </span>
          <button
            className="secondary-button"
            type="button"
            onClick={() => void relocateExternalArtworksInDirectory()}
            disabled={disabled}
            title={writeGuard.title}
          >
            <MapPin aria-hidden="true" size={15} />选择包含作品的目录
          </button>
        </div>
        <div className="settings-preference-row">
          <span className="settings-row-icon"><RefreshCw aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy">
            <strong>刷新列表</strong>
            <small>{externalArtworksBusy ? "正在逐个打开作品库…" : "列表会真开每个作品库，核对身份与版本"}</small>
          </span>
          <button
            className="secondary-button"
            type="button"
            onClick={() => void refreshExternalArtworks()}
            disabled={externalArtworksBusy || settingsBusy || !repository.ready}
          >
            <RefreshCw aria-hidden="true" size={15} />刷新
          </button>
        </div>
      </div>
    </div>

    {relocationGroups.length > 0 && (
      <div className="settings-section">
        <div className="settings-section-title"><MapPin aria-hidden="true" size={17} /><h3>按原位置分组</h3></div>
        <div className="settings-preference-list settings-repository-actions">
          {relocationGroups.map((group) => (
            <div className="settings-preference-row" key={group.directory}>
              <span className="settings-row-icon"><MapPin aria-hidden="true" size={17} /></span>
              <span className="settings-row-copy is-descriptive">
                <strong>{group.works.length} 个作品需要重新定位</strong>
                <small title={group.directory}>
                  原位置 {group.directory}；只改记录里的路径，不会移动或删除任何文件。
                </small>
              </span>
              <button
                className="secondary-button"
                type="button"
                onClick={() => void relocateExternalArtworksInDirectory(group.directory)}
                disabled={disabled}
                title={writeGuard.title}
              >
                选择新位置…
              </button>
            </div>
          ))}
        </div>
      </div>
    )}

    {externalArtworksError && (
      <div className="settings-section">
        <div className="settings-backup-result is-warning" role="alert">
          <strong><AlertTriangle aria-hidden="true" size={15} /> 无法读取外置作品</strong>
          <small>{externalArtworksError}</small>
        </div>
      </div>
    )}

    <div className="settings-section">
      <div className="settings-section-title"><HardDrive aria-hidden="true" size={17} /><h3>作品列表</h3></div>
      {externalArtworks == null || externalArtworks.length === 0 ? (
        <p className="settings-backup-empty">
          {externalArtworksBusy ? "正在读取…" : "当前仓库没有外置作品"}
        </p>
      ) : (
        <div className="settings-external-list">
          {externalArtworks.map((artwork) => {
            const state = STATE_LABELS[artwork.state] ?? STATE_LABELS.unavailable;
            return (
              <div key={artwork.artworkId} className="settings-external-row">
                <span className={`settings-external-state is-${state.tone}`}>{state.label}</span>
                <div className="settings-external-copy">
                  <strong>
                    {artwork.title}
                    {artwork.trashed && <small className="settings-external-tag">回收站</small>}
                  </strong>
                  <small title={artwork.storageRoot}>{artwork.storageRoot}</small>
                  <small>
                    {artwork.schemaVersion != null ? `作品库 v${artwork.schemaVersion} · ` : ""}
                    {artwork.state === "ready"
                      ? `${formatBytes(artwork.managedBytes ?? 0)} · ${artwork.managedFiles ?? 0} 个受管文件`
                      : artwork.detail ?? "作品库不可用"}
                    {artwork.otherEntries != null && artwork.otherEntries > 0
                      ? ` · 另有 ${artwork.otherEntries} 个非作品条目（不会被备份或转到库内）`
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
                    重新定位
                  </button>
                  <button
                    className="secondary-button"
                    type="button"
                    onClick={() => setMoveTarget({ artworkId: artwork.artworkId, title: artwork.title })}
                    disabled={disabled || artwork.state !== "ready"}
                    title={artwork.state === "ready" ? writeGuard.title : "作品库不可用时不能转到库内"}
                  >
                    <MoveRight aria-hidden="true" size={15} />转到库内
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}
      {lastExternalRelocation && (
        <div className="settings-backup-result" role="status">
          <strong>上次批量重新定位</strong>
          <small>
            {lastExternalRelocation.candidateCount} 个作品文件夹中配对成功{" "}
            {lastExternalRelocation.relocated.length} 个，已改到 {lastExternalRelocation.directory}
          </small>
          {lastExternalRelocation.failed.map((failure) => (
            <small key={failure.artworkId} className="is-danger-text">
              {failure.title}：{failure.reason}
            </small>
          ))}
          {lastExternalRelocation.unmatchedCandidates.map((path) => (
            <small key={path}>未匹配的文件夹：{path}</small>
          ))}
          {lastExternalRelocation.unreadableCandidates.map((candidate) => (
            <small key={candidate.path} className="is-danger-text">
              读不出来的文件夹：{candidate.path}（{candidate.reason}）
            </small>
          ))}
        </div>
      )}
      {lastExternalMove && (
        <div className="settings-backup-result" role="status">
          <strong>上次转到库内</strong>
          <small>{lastExternalMove.title} → {lastExternalMove.to}</small>
          <small>
            {lastExternalMove.files} 个文件 · {formatBytes(lastExternalMove.bytes)}
            {lastExternalMove.cleanupError
              ? ` · 源文件夹清理未完成：${lastExternalMove.cleanupError}`
              : lastExternalMove.cleanupPending
                ? " · 源文件夹清理仍在队列"
                : ""}
          </small>
        </div>
      )}
      <p className="settings-backup-empty">
        <ShieldAlert aria-hidden="true" size={14} /> 离线、插错盘或损坏的作品可以先重新定位；转到库内会复制并校验。
      </p>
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
          eyebrow: "跨卷复制",
          title: "把这个作品转到库内",
          subject: moveTarget.title,
          description: "将把作品的受管数据复制到作品仓库所在磁盘，校验通过后改记录。"
            + "源文件夹里只清理作品数据；其它文件不会被删除，文件夹只在空了时才移除。",
          detail: "需要作品仓库所在磁盘有足够空间；失败时作品记录不变。"
            + "源文件夹里已登记待清理的文件会在复制前先被清理。",
          action: "转到库内",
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
