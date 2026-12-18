import { Archive, Settings } from "lucide-react";
import { WindowControls } from "./WindowControls";
import { useT } from "../shared/i18n/index";

interface WindowTitleBarProps {
  repositoryLabel: string;
  repositoryReady: boolean;
  /** 开始界面不挂载设置弹窗，因此隐藏入口。 */
  settingsEnabled?: boolean;
  /**
   * 启动阶段顶栏只保留窗口按钮：品牌、当前状态与路径都由启动页卡片自己承担，
   * 避免同一屏出现两套图标/标题，也不显示对启动流程没有意义的仓库状态点。
   */
  startupMode?: boolean;
  onOpenSettings: () => void;
  onError: (message: string) => void;
}

export function WindowTitleBar({
  repositoryLabel,
  repositoryReady,
  settingsEnabled = true,
  startupMode = false,
  onOpenSettings,
  onError,
}: WindowTitleBarProps) {
  const t = useT();
  return <header className={`topbar${startupMode ? " topbar-startup" : ""}`} data-tauri-drag-region>
    {!startupMode && (
      <>
        <div className="brand-block" data-tauri-drag-region>
          <Archive aria-hidden="true" size={20} />
          <strong data-tauri-drag-region>Lilith Artworks</strong>
        </div>
        <div className={`repository-state ${repositoryReady ? "ready" : ""}`} data-tauri-drag-region>
          <i className="repository-indicator" aria-hidden="true" />
          <span data-tauri-drag-region>{repositoryLabel}</span>
        </div>
      </>
    )}
    <div className="topbar-actions">
      {settingsEnabled && !startupMode && (
        <button className="icon-button settings-button" type="button" title={t("app.window.settings")} onClick={onOpenSettings}>
          <Settings aria-hidden="true" size={18} />
        </button>
      )}
      <WindowControls onError={onError} />
    </div>
  </header>;
}
