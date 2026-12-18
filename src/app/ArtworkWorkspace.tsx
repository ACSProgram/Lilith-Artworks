import { useCallback, useEffect, useState } from "react";
import { Fingerprint, GitCommitVertical, Images, ShieldCheck } from "lucide-react";
import { IdentificationView } from "../modules/authenticity/IdentificationView";
import { PublicationView } from "../modules/authenticity/PublicationView";
import type { CertificationRecordSummary } from "../modules/authenticity/types";
import { appApi } from "./api";
import { ErrorBoundary } from "./ErrorBoundary";
import { SectionErrorFallback } from "./ErrorFallback";
import { HistoryModule } from "../modules/history/HistoryModule";
import type { ArtworkBranch, ArtworkHistory } from "../modules/history/types";
import type { HistoryCache } from "../modules/history/historyCache";
import { useArtworkSummary } from "../modules/history/useArtworkSummary";
import { PinBoardModule } from "../modules/pin-board/PinBoardModule";
import type { PinBoardModuleSettings } from "../modules/pin-board/types";
import type { CleanupReport } from "../shared/fileCleanup";
import { useT } from "../shared/i18n/index";

type WorkspaceView = "history" | "publish" | "identify" | "pin-board";

interface ArtworkWorkspaceProps {
  artworkId: string;
  initialView?: WorkspaceView;
  initialBranchId?: string | null;
  initialRecordId?: string | null;
  navigationKey?: number;
  /** 素材板显示与缓存设置（来自应用设置）。 */
  pinBoardSettings: PinBoardModuleSettings;
  onError: (message: string | null) => void;
  onNavigateRecord: (record: CertificationRecordSummary) => void;
  onRetryFileCleanup: (ids: string[]) => Promise<CleanupReport>;
  historyCache: HistoryCache;
}

/**
 * 作品级状态带上 artworkId 标签，切换作品时在渲染期直接派生出初始值：
 * 不经过 useEffect 清空，就不会先用旧作品的标题/分支画一帧再闪成空。
 */
interface WorkspaceState {
  artworkId: string;
  view: WorkspaceView;
  title: string;
  branches: ArtworkBranch[];
  branchId: string | null;
  branchesArtworkId: string | null;
}

function makeWorkspaceState(
  artworkId: string,
  historyCache: HistoryCache,
  initialView: WorkspaceView,
  initialBranchId: string | null,
): WorkspaceState {
  const cached = historyCache.get(artworkId);
  const branch = cached?.branches.find((item) => item.id === initialBranchId)
    ?? cached?.branches[0];
  return {
    artworkId,
    view: initialView,
    title: cached?.artworkTitle ?? "",
    branches: cached?.branches ?? [],
    branchId: branch?.id ?? initialBranchId,
    branchesArtworkId: cached?.artworkId ?? null,
  };
}

export function ArtworkWorkspace({
  artworkId,
  initialView = "history",
  initialBranchId = null,
  initialRecordId = null,
  navigationKey = 0,
  pinBoardSettings,
  onError,
  onNavigateRecord,
  onRetryFileCleanup,
  historyCache,
}: ArtworkWorkspaceProps) {
  const t = useT();
  const [state, setState] = useState<WorkspaceState>(() => makeWorkspaceState(artworkId, historyCache, initialView, initialBranchId));
  // 在渲染期同步，React 会丢弃这次输出并立即用新状态重画：不会产生旧作品内容的中间帧。
  if (state.artworkId !== artworkId) setState(makeWorkspaceState(artworkId, historyCache, initialView, initialBranchId));
  const { view, title, branches, branchId, branchesArtworkId } = state;
  const [historyRefreshVersion, setHistoryRefreshVersion] = useState(0);

  const applyWorkspaceHistory = useCallback((history: ArtworkHistory) => {
    historyCache.put(history);
    setState((current) => {
      if (current.artworkId !== history.artworkId) return current;
      return {
        ...current,
        title: history.artworkTitle,
        branches: history.branches,
        branchesArtworkId: history.artworkId,
        branchId: current.branchId && history.branches.some((branch) => branch.id === current.branchId)
          ? current.branchId
          : history.branches[0]?.id ?? null,
      };
    });
  }, [historyCache]);

  const refreshAfterPublication = useCallback(async () => {
    setHistoryRefreshVersion((current) => current + 1);
  }, []);

  // 发布页与识别页不挂载历史页，分支数据没有历史页回调可依赖；当活动视图不是历史页
  // 且当前作品的分支尚未加载时，用摘要读取兜底。历史页为活动视图时由 HistoryModule
  // 负责，常规的历史页 → 发布页导航因此不会产生额外请求。
  const summaryEnabled = view !== "history" && branchesArtworkId !== artworkId;
  const summary = useArtworkSummary(artworkId, summaryEnabled, historyCache);
  const branchesLoading = summaryEnabled && summary.loading;
  const branchesError = summaryEnabled ? summary.error : null;

  useEffect(() => {
    if (summary.history) applyWorkspaceHistory(summary.history);
  }, [applyWorkspaceHistory, summary.history]);

  // 跳记录/换分支时重置视图与选中分支；导航键为 0 表示普通作品选择，沿用当前视图。
  useEffect(() => {
    if (!navigationKey) return;
    setState((current) => ({
      ...current,
      view: initialView,
      branchId: initialBranchId,
    }));
  }, [initialBranchId, initialView, navigationKey]);

  const setView = (next: WorkspaceView) => setState((current) => ({ ...current, view: next }));
  const setBranchId = (next: string | null) => setState((current) => ({ ...current, branchId: next }));

  return <div className="artwork-workspace">
    <nav className="artwork-tabs" aria-label={t("app.workspace.aria-label")}>
      <button className={view === "pin-board" ? "active" : ""} type="button" onClick={() => setView("pin-board")}><Images size={16} />{t("app.workspace.tab-pin-board")}</button>
      <button className={view === "history" ? "active" : ""} type="button" onClick={() => setView("history")}><GitCommitVertical size={16} />{t("app.workspace.tab-history")}</button>
      <button className={view === "publish" ? "active" : ""} type="button" onClick={() => setView("publish")}><ShieldCheck size={16} />{t("app.workspace.tab-publish")}</button>
      <button className={view === "identify" ? "active" : ""} type="button" onClick={() => setView("identify")}><Fingerprint size={16} />{t("app.workspace.tab-identify")}</button>
    </nav>
    <div className="artwork-view">
      {/* 三个标签页同一时刻只挂一个，共用一个边界：崩掉只影响当前页，切到别的标签页
          （resetKeys 含 view）即自动复挂，不必手动点重试。 */}
      <ErrorBoundary
        label={`artwork-view:${view}`}
        resetKeys={[artworkId, view]}
        fallback={(state) => <SectionErrorFallback title={t("app.workspace.section-render-error")} {...state} />}
      >
        {/* 切换作品时按 key={artworkId} 整块重置这三个标签页，与过去整棵工作区重挂载的行为一致；
            素材板窗格不带 key，跨作品保留渲染器与 GPU 设备（见文档 keep-alive 语义）。 */}
        {view === "history" && <div key={artworkId} className="workspace-view-pane"><HistoryModule artworkId={artworkId} selectedBranchId={branchId} refreshVersion={historyRefreshVersion} onSelectBranch={setBranchId} onHistoryChanged={applyWorkspaceHistory} onError={onError} onRevealPath={appApi.revealPathInFolder} historyCache={historyCache} /></div>}
        {view === "publish" && <div key={artworkId} className="workspace-view-pane"><PublicationView artworkId={artworkId} artworkTitle={title} branches={branches} selectedBranchId={branchId} branchesLoading={branchesLoading} branchesError={branchesError} onRetryBranches={summary.retry} selectedRecordId={initialRecordId} recordNavigationKey={navigationKey} onSelectBranch={setBranchId} onError={onError} onNavigateRecord={onNavigateRecord} onRetryFileCleanup={onRetryFileCleanup} onPublicationChanged={refreshAfterPublication} /></div>}
        {view === "identify" && <div key={artworkId} className="workspace-view-pane"><IdentificationView onError={onError} onNavigateRecord={onNavigateRecord} /></div>}
      </ErrorBoundary>
      {/* 素材板保持挂载：切换视图只暂停全局键盘交互与在途纹理任务，不释放 GPU 资源。
          与 Client 的 keep-alive 一致，非活跃时用 visibility 隐藏而不是 display:none，
          这样画布始终保有布局尺寸，渲染器初始化即可按最小包围框完成视图适配。 */}
      <div
        className={`workspace-view-pane pin-board-view-pane${view === "pin-board" ? " active" : ""}`}
        aria-hidden={view !== "pin-board"}
        inert={view !== "pin-board"}
      >
        {/* 素材板边界放在定位窗格**内部**：它是唯一跨视图常驻、持有 GPU 设备与编辑会话的
            模块，历史页崩掉不能顺手把它一起卸载；兜底也必须留在窗格内，否则它会落到
            `.artwork-view` 的常规流里，被占满高度的当前页顶出可视区。卸载时未保存改动
            交给后台结算队列，重试后按快照还原。 */}
        <ErrorBoundary
          label={`pin-board:${artworkId}`}
          resetKeys={[artworkId]}
          fallback={(state) => <SectionErrorFallback title={t("app.workspace.pin-board-render-error")} {...state} />}
        >
          <PinBoardModule
            artworkId={artworkId}
            active={view === "pin-board"}
            settings={pinBoardSettings}
          />
        </ErrorBoundary>
      </div>
    </div>
  </div>;
}
