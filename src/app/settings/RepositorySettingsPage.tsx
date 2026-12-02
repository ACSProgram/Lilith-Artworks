import { FolderOpen, Gauge, Layers, ShieldCheck } from "lucide-react";
import { SettingsOperationProgress } from "../SettingsOperationProgress";
import type { BackupRuntimeStatus } from "../../shared/backupRuntime";
import type { AppSettings, RepositoryStatus } from "../types";
import type { SettingsUpdate } from "./shared";
import { useWriteGuard } from "../../shared/repositoryWriteState";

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
  const writeGuard = useWriteGuard({ action: "仓库扫描" });
  return <>
    <div className="settings-section">
      <div className="settings-section-title"><FolderOpen aria-hidden="true" size={17} /><h3>仓库与数据安全</h3></div>
      <div className="settings-path-field">
        <label htmlFor="repository-path">仓库位置</label>
        <div className="path-control">
          <input id="repository-path" aria-label="作品仓库路径" value={draft.repositoryPath} readOnly placeholder="尚未配置" />
          <button className="secondary-button" type="button" onClick={onChangeRepository}><FolderOpen aria-hidden="true" size={15} />更换仓库…</button>
        </div>
        <small className="settings-field-hint">新建仓库与旧版本升级都在开始界面完成，设置页只负责展示当前位置。</small>
      </div>
      <div className="settings-preference-list settings-repository-actions">
        <div className="settings-preference-row">
          <span className="settings-row-icon"><ShieldCheck aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy"><strong>仓库完整性</strong><small>检查历史链、受控文件摘要、画板 DDS 与 C2PA 声明</small></span>
          <button className="secondary-button" type="button" onClick={() => void scrubRepository()} disabled={settingsBusy || !repository.ready || writeGuard.disabled} title={writeGuard.title}>
            <ShieldCheck aria-hidden="true" size={15} />开始检查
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
      <div className="settings-section-title"><Gauge aria-hidden="true" size={17} /><h3>并发档位</h3></div>
      <div className="settings-preference-list">
        <div className="settings-preference-row">
          <span className="settings-row-icon"><Gauge aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>长任务并发</strong>
            <small>
              决定恢复、精简、整仓备份、全库扫描与发布签名这些仓库级长任务可同时推进的数量；
              低档最省内存，但长任务会串行排队。它与素材板的纹理缓存等级互不影响。
            </small>
          </span>
          <div className="segmented-control settings-level-control" role="radiogroup" aria-label="并发档位">
            {([
              { level: "low", label: "低", detail: "1 个" },
              { level: "medium", label: "中", detail: "2 个" },
              { level: "high", label: "高", detail: "4 个" },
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
      <div className="settings-section-title"><Layers aria-hidden="true" size={17} /><h3>存储格式</h3></div>
      <div className="settings-preference-list">
        <label className="settings-preference-row">
          <span className="settings-row-icon"><Layers aria-hidden="true" size={17} /></span>
          <span className="settings-row-copy is-descriptive">
            <strong>ChunkFile v2</strong>
            <small>新节点使用容器对齐分块与快照去重，旧 v1 节点仍可正常读取；关闭后只影响此后新写入的节点。</small>
          </span>
          <input
            className="switch-input"
            type="checkbox"
            aria-label="ChunkFile v2"
            checked={draft.chunkFileFormatV2}
            onChange={(event) => update({ chunkFileFormatV2: event.target.checked })}
          />
        </label>
      </div>
    </div>
  </>;
}
