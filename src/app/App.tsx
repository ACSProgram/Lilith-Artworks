import { useCallback, useEffect, useMemo, useState } from "react";
import { LoaderCircle } from "lucide-react";
import { StartupScreen } from "./startup/StartupScreen";
import { useStartupController } from "./startup/useStartupController";
import { LibraryModule } from "../modules/library/LibraryModule";
import { ArtworkWorkspace } from "./ArtworkWorkspace";
import { createHistoryCache } from "../modules/history/historyCache";
import { historyApi } from "../modules/history/api";
import { appApi } from "./api";
import { translateUiText, useT } from "../shared/i18n/index";
import { AppRuntimeProvider } from "./AppRuntimeProvider";
import { useAppRuntime } from "./appRuntimeContext";
import { ErrorBoundary } from "./ErrorBoundary";
import { AppFatalFallback, SectionErrorFallback } from "./ErrorFallback";
import { NoticeCenter } from "./NoticeCenter";
import { useNotice } from "./noticeContext";
import { SettingsDialog } from "./SettingsDialog";
import { WindowTitleBar } from "./WindowTitleBar";
import { RepositoryWriteBanner } from "./RepositoryWriteBanner";
import { preventWebViewFileDrop, preventWebViewReload } from "./webviewShortcuts";

/**
 * 应用入口只负责组合运行时与渲染工作区。设置、维护、进度、提示各自有独立
 * provider/controller，`App` 不再持有跨领域状态。
 *
 * 根错误边界包在**所有 provider 之外**：三个 context hook 都在 provider 缺失时 `throw`，
 * 边界若放在它们里面就兜不住。这里同时是「窗口永远可用」的最后一道保证——组件树整棵
 * 卸载后，兜底面自带的顶条仍能拖动与关闭这个无边框窗口。
 */
export function App() {
  return (
    <ErrorBoundary label="root" fallback={AppFatalFallback}>
      <NoticeCenter>
        <AppRuntimeProvider>
          <AppShell />
        </AppRuntimeProvider>
      </NoticeCenter>
    </ErrorBoundary>
  );
}

function AppShell() {
  const t = useT();
  const { settings } = useAppRuntime();
  const { notify } = useNotice();
  const {
    snapshot,
    repository,
    repositoryLabel,
    busy,
    openSettings,
    closeSettings,
    refreshRepository,
    pinBoardSettings,
  } = settings;
  const startup = useStartupController();
  const historyCache = useMemo(() => createHistoryCache(), [repository.rootPath]);
  const prepareArtworkHistory = useCallback(async (artworkId: string) => {
    if (historyCache.get(artworkId)) return;
    try {
      historyCache.put(await historyApi.get(artworkId));
    } catch {
      // 读取失败时仍进入作品页，由历史 controller 用标准错误路径重试或报告。
    }
  }, [historyCache]);
  const setForegroundArtwork = useCallback((artworkId: string | null) => {
    void appApi.setForegroundArtwork(artworkId).catch(() => undefined);
  }, []);

  // 开始界面确认仓库是当前版本后，才读取仓库状态并挂载主界面。启动时不能先
  // 调 getRepositoryStatus：它会对旧仓库触发迁移，破坏“确认前不写仓库”。
  //
  // 主界面还要等仓库状态跟上同一次探测：更换仓库时旧状态仍在，直接挂载会拿旧路径
  // 与旧选择去请求新仓库。`syncedRevision` 记录已刷新到哪一次探测。
  const [syncedRevision, setSyncedRevision] = useState(-1);
  useEffect(() => {
    if (!startup.ready) return;
    let active = true;
    void refreshRepository().finally(() => {
      if (active) setSyncedRevision(startup.repositoryRevision);
    });
    return () => {
      active = false;
    };
  }, [refreshRepository, startup.ready, startup.repositoryRevision]);
  const repositorySynced = syncedRevision === startup.repositoryRevision;

  // 主界面仍挂载时（例如从设置页切换仓库），开始界面的错误没有可渲染的卡片，
  // 交给统一提示通道。
  useEffect(() => {
    if (startup.error && startup.ready) notify(translateUiText(startup.error));
  }, [notify, startup.error, startup.ready]);

  const onChangeRepository = () => {
    closeSettings();
    void startup.chooseRepository();
  };

  // F5 / Ctrl+R 只会被取消默认行为，不吞掉事件；素材板“锁定画板”等模块快捷键
  // 仍能拿到同一组合键（默认 Ctrl+R），避免整页刷新丢失画布状态。
  useEffect(() => {
    window.addEventListener("keydown", preventWebViewReload, true);
    return () => window.removeEventListener("keydown", preventWebViewReload, true);
  }, []);

  // 拖入窗口的文件默认会让 WebView 导航到该文件；统一取消默认行为，识别页等
  // 模块仍可在自己的元素上处理拖放。
  useEffect(() => {
    window.addEventListener("dragover", preventWebViewFileDrop);
    window.addEventListener("drop", preventWebViewFileDrop);
    return () => {
      window.removeEventListener("dragover", preventWebViewFileDrop);
      window.removeEventListener("drop", preventWebViewFileDrop);
    };
  }, []);

  return (
    <main className="app-shell">
      <WindowTitleBar
        repositoryLabel={repositoryLabel}
        repositoryReady={startup.ready && repository.ready}
        settingsEnabled={startup.ready}
        startupMode={!startup.ready}
        onOpenSettings={openSettings}
        onError={notify}
      />
      <RepositoryWriteBanner />

      {busy && !snapshot ? (
        <section className="workspace full-workspace">
          <div className="loading-state"><LoaderCircle className="spin" aria-hidden="true" />{t("app.loading-settings")}</div>
        </section>
      ) : !startup.ready ? (
        <StartupScreen controller={startup} />
      ) : !repositorySynced || !repository.ready ? (
        <section className="workspace full-workspace">
          <div className="loading-state">
            {repository.error
              ? <>{t("app.repository.unavailable-prefix")}{translateUiText(repository.error)}<button className="text-button" type="button" onClick={() => void refreshRepository()}>{t("app.action.retry")}</button></>
              : <><LoaderCircle className="spin" aria-hidden="true" />{t("app.opening-repository")}</>}
          </div>
        </section>
      ) : (
        <LibraryModule
          key={repository.ready ? repository.rootPath : "repository-unavailable"}
          repositoryReady={repository.ready}
          onConfigure={openSettings}
          onError={notify}
          onRetryFileCleanup={appApi.retryFileCleanup}
          onAcknowledgeBackupDisableNotices={appApi.acknowledgeBackupDisableNotices}
          onOpenBackupDisableNotice={appApi.getBackupDisableNoticeTarget}
          onForegroundArtworkChange={setForegroundArtwork}
          onPrepareArtworkHistory={prepareArtworkHistory}
          historyCache={historyCache}
          renderArtworkWorkspace={(workspace) => (
            // 工作区边界：某个作品的界面崩掉时，作品库与标题栏仍然可用，用户可以
            // 直接选别的作品继续工作；切换作品后 resetKeys 变化会自动复挂。
            <ErrorBoundary
              label={`workspace:${workspace.artworkId}`}
              resetKeys={[workspace.artworkId, workspace.navigationKey]}
              fallback={(state) => <SectionErrorFallback title={t("app.workspace.render-error")} {...state} />}
            >
              <ArtworkWorkspace
                artworkId={workspace.artworkId}
                initialView={workspace.initialView}
                initialBranchId={workspace.initialBranchId}
                initialRecordId={workspace.initialRecordId}
                navigationKey={workspace.navigationKey}
                pinBoardSettings={pinBoardSettings}
                onError={notify}
                onRetryFileCleanup={appApi.retryFileCleanup}
                historyCache={historyCache}
                onNavigateRecord={(record) => workspace.onNavigateRecord({
                  artworkId: record.artworkId,
                  branchId: record.branchId,
                  recordId: record.id,
                })}
              />
            </ErrorBoundary>
          )}
        />
      )}

      <SettingsDialog onChangeRepository={onChangeRepository} />
    </main>
  );
}
