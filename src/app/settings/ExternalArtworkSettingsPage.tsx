import { useState } from "react";
import {
  AlertTriangle, FolderSearch, HardDrive, LoaderCircle, MapPin, MoveRight, RefreshCw,
} from "lucide-react";
import { ConfirmDialog } from "../../shared/ConfirmDialog";
import { formatBytes } from "../../shared/format";
import { translateUiText } from "../../shared/i18n/uiText";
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
  const attentionCount = (externalArtworks ?? []).filter((artwork) => artwork.state !== "ready").length;

  return <>
    <div className="settings-section">
      <div className="settings-section-title"><HardDrive aria-hidden="true" size={17} /><h3>外置作品</h3></div>
      <p className="settings-external-intro">
        作品文件夹存放在仓库之外时在这里管理。盘符变化或整块盘换了位置，可以批量重新定位；
        也可以把作品复制进仓库。重新定位只更新记录，不会移动或删除文件。
      </p>

      {relocationGroups.length > 0 && (
        <div className="settings-external-groups">
          {relocationGroups.map((group) => (
            <div className="settings-external-group" key={group.directory}>
              <span className="settings-external-group-copy">
                <strong><MapPin aria-hidden="true" size={14} />{group.works.length} 个作品找不到原位置</strong>
                <small title={group.directory}>原位置：{group.directory}</small>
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
      )}

      {externalArtworksError && (
        <div className="settings-backup-result is-warning" role="alert">
          <strong><AlertTriangle aria-hidden="true" size={15} /> 无法读取外置作品</strong>
          <small>{externalArtworksError}</small>
        </div>
      )}

      <div className="settings-external-list">
        <div className="settings-external-head">
          <span className="settings-external-summary">
            {externalArtworks == null
              ? (externalArtworksBusy ? "正在读取…" : "尚未读取")
              : `共 ${externalArtworks.length} 个作品${attentionCount > 0 ? ` · ${attentionCount} 个需要处理` : ""}`}
          </span>
          <div className="settings-external-head-actions">
            <button
              className="secondary-button"
              type="button"
              onClick={() => void relocateExternalArtworksInDirectory()}
              disabled={disabled}
              title="选择作品所在的新目录，一次找回多个作品；也可以选备份包里的 external-artworks 文件夹"
            >
              <FolderSearch aria-hidden="true" size={15} />批量重新定位…
            </button>
            <button
              className="secondary-button"
              type="button"
              onClick={() => void refreshExternalArtworks()}
              disabled={externalArtworksBusy || settingsBusy || !repository.ready}
              title="重新核对每个作品的状态和版本"
            >
              {externalArtworksBusy
                ? <LoaderCircle className="spin" aria-hidden="true" size={15} />
                : <RefreshCw aria-hidden="true" size={15} />}刷新
            </button>
          </div>
        </div>
        {externalArtworks != null && externalArtworks.length === 0 && (
          <p className="settings-external-empty">当前仓库没有外置作品。</p>
        )}
        {externalArtworks?.map((artwork) => {
          const state = STATE_LABELS[artwork.state] ?? STATE_LABELS.unavailable;
          return (
            <div key={artwork.artworkId} className="settings-external-row">
              <span className={`settings-external-state is-${state.tone}`}>{state.label}</span>
              <div className="settings-external-copy">
                <strong>
                  {artwork.title}
                  {artwork.trashed && <small className="settings-external-tag">回收站</small>}
                </strong>
                <small className="settings-external-path" title={artwork.storageRoot}>{artwork.storageRoot}</small>
                <small>
                  {artwork.schemaVersion != null ? `作品库 v${artwork.schemaVersion} · ` : ""}
                  {artwork.state === "ready"
                    ? `${formatBytes(artwork.managedBytes ?? 0)} · ${artwork.managedFiles ?? 0} 个作品文件`
                    : translateUiText(artwork.detail) || "作品库不可用"}
                  {artwork.otherEntries != null && artwork.otherEntries > 0
                    ? ` · 另有 ${artwork.otherEntries} 个其它文件，不参与备份与转到库内`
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
                  转到库内
                </button>
              </div>
            </div>
          );
        })}
      </div>

      {lastExternalRelocation && (
        <div className="settings-backup-result" role="status">
          <strong>上次批量重新定位</strong>
          <small>
            在 {lastExternalRelocation.candidateCount} 个文件夹中匹配到{" "}
            {lastExternalRelocation.relocated.length} 个作品，已更新到 {lastExternalRelocation.directory}
          </small>
          {lastExternalRelocation.failed.map((failure) => (
            <small key={failure.artworkId} className="is-danger-text">
              {failure.title}：{translateUiText(failure.reason)}
            </small>
          ))}
          {lastExternalRelocation.unmatchedCandidates.map((path) => (
            <small key={path}>未匹配的文件夹：{path}</small>
          ))}
          {lastExternalRelocation.unreadableCandidates.map((candidate) => (
            <small key={candidate.path} className="is-danger-text">
              无法读取的文件夹：{candidate.path}（{translateUiText(candidate.reason)}）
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
              ? ` · 源文件夹清理未完成：${translateUiText(lastExternalMove.cleanupError)}`
              : lastExternalMove.cleanupPending
                ? " · 源文件夹剩余数据待清理"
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
          eyebrow: "跨卷复制",
          title: "把这个作品转到库内",
          subject: moveTarget.title,
          description: "会把作品的全部数据复制到仓库所在的磁盘，校验通过后再更新记录。"
            + "源文件夹里只清理作品自己的数据，其它文件不会动；文件夹变空时才会移除。",
          detail: "仓库所在磁盘需要有足够空间；失败时作品记录不变。"
            + "源文件夹里已登记待清理的文件会先清理掉。",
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
