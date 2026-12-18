import {
  AlertTriangle, Check, CircleDot, Download, GitBranch, GitFork, LoaderCircle,
  ListCollapse, MoreVertical, Pencil, Play, RotateCcw, Trash2, X,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent } from "react";
import type { BackupRuntimeStatus } from "../../shared/backupRuntime";
import type { Notify } from "../../shared/notice";
import { formatBytes, formatProgressPercent } from "../../shared/format";
import { translateUiText, useT, useLocale, formatDateTime } from "../../shared/i18n/index";
import { ContextMenu } from "../../shared/ui/ContextMenu";
import type { ContextMenuItem } from "../../shared/ui/ContextMenu";
import {
  BranchScheduleStatus, BranchSettings, chooseRestoreOutput, ConfirmDialog, EditNodeDialog, ForkDialog,
} from "./HistoryControls";
import type { ConfirmRequest, RevealPathAction } from "./HistoryControls";
import { HistoryBranchView, HistoryInspector } from "./HistoryBranchView";
import { HistoryOverview } from "./HistoryOverview";
import {
  branchesContainingNode, buildBranchLine, canCompact, HISTORY_NODE_WIDTH_MAX,
  HISTORY_NODE_WIDTH_MIN, isForcedCheckpoint, isRenamedNode, needsCompactSecondConfirm,
  suggestedRestorePath, verifyIssueLabel, verifyIssueNotice,
  type HistoryViewMode,
} from "./historyModel";
import type { HistoryCache } from "./historyCache";
import { HoverPreview } from "./NodePreview";
import type { ArtworkBranch, ArtworkHistory, HistoryNode } from "./types";
import { useCompactSelection } from "./useCompactSelection";
import { useHistoryController } from "./useHistoryController";
import { useNodePreview } from "./useNodePreview";
import { useWriteGuard } from "../../shared/repositoryWriteState";

interface HistoryModuleProps {
  artworkId: string;
  selectedBranchId: string | null;
  refreshVersion?: number;
  onSelectBranch: (branchId: string) => void;
  onHistoryChanged: (history: ArtworkHistory) => void;
  onError: Notify;
  /** 应用层注入的目录 reveal；不注入时分支设置不显示该入口。 */
  onRevealPath?: RevealPathAction;
  /** 作品切换缓存；应用激活作品前已写入，正常路径首帧即有数据。 */
  historyCache?: HistoryCache;
}

const MINDMAP_NODE_WIDTH_KEY = "lilith-artworks.history-node-min-width-v1";

function loadMindmapNodeWidth(): number {
  const stored = Number(window.localStorage.getItem(MINDMAP_NODE_WIDTH_KEY));
  return Number.isFinite(stored)
    ? Math.min(HISTORY_NODE_WIDTH_MAX, Math.max(HISTORY_NODE_WIDTH_MIN, stored))
    : 280;
}

export function HistoryModule({
  artworkId, selectedBranchId, refreshVersion = 0, onSelectBranch, onHistoryChanged,
  onError, onRevealPath, historyCache,
}: HistoryModuleProps) {
  const t = useT();
  const {
    history, loading, busy, runtime, visibleRuntime, backgroundTasks = [], commitError, clearCommitError,
    saveBranch, commitBranch,
    restoreNode, compactNodes, deleteBranch, resetArtworkHistory, reverifyBranch, deleteSubtree,
    setCheckpoint, forkBranch, renameNode, readNodeFormat, readNodeThumbnail,
    refreshNodeThumbnail, cancelOperation,
  } = useHistoryController({ artworkId, refreshVersion, onHistoryChanged, onError, cache: historyCache });
  const locale = useLocale();
  const [selectedNodeId, setSelectedNodeId] = useState<string | null>(null);
  const [commitNote, setCommitNote] = useState("");
  const [commitFeedback, setCommitFeedback] = useState<string | null>(null);
  const [view, setView] = useState<HistoryViewMode>("overview");
  const [forkOpen, setForkOpen] = useState(false);
  const [editOpen, setEditOpen] = useState(false);
  const [actionNode, setActionNode] = useState<HistoryNode | null>(null);
  const [context, setContext] = useState<{ x: number; y: number } | null>(null);
  const [confirmRequest, setConfirmRequest] = useState<ConfirmRequest | null>(null);
  const [mindmapMode, setMindmapMode] = useState<"compact" | "timeline">("compact");
  const [mindmapNodeWidth, setMindmapNodeWidth] = useState(loadMindmapNodeWidth);
  const nodeElements = useRef(new Map<string, HTMLButtonElement>());

  // 写操作要和后台任务共用运行锁，因此沿用 runtime.busy；草稿输入只在本页自己的
  // 或另一个前台用户操作进行时锁住，后台自动备份与空闲校验期间可以继续编辑，
  // 写回等锁释放后再发生。
  const repositoryWriteGuard = useWriteGuard({ artworkId, action: t("history.write-guard-action") });
  const writeLocked = busy || runtime.busy || repositoryWriteGuard.disabled;
  const draftLocked = busy || (runtime.busy && runtime.taskKind === "userOperation");

  const selectedBranch = history?.branches.find((branch) => branch.id === selectedBranchId) ?? null;
  const selectedNode = history?.nodes.find((node) => node.id === selectedNodeId) ?? null;
  const branchLine = useMemo(() => selectedBranch && history
    ? buildBranchLine(history.nodes, selectedBranch.headHistoryId) : [], [history, selectedBranch]);
  const branchNodeIds = useMemo(() => new Set(branchLine.map((node) => node.id)), [branchLine]);
  const {
    compactMode,
    compactSelection,
    beginCompactMode,
    exitCompactMode,
    toggleCompactNode,
    orderedCompactSelection,
  } = useCompactSelection(history, branchLine);
  const {
    nodeFormat,
    nodeThumbnail,
    hover,
    hoverRefreshingNodeId,
    handleNodeEnter,
    handleNodeMove,
    scheduleHoverClose,
    cancelHoverClose,
    closeHover,
    refreshThumbnail,
  } = useNodePreview({
    artworkId,
    view,
    history,
    selectedNode,
    readNodeFormat,
    readNodeThumbnail,
    refreshNodeThumbnail,
  });
  const hoverNode = hover ? history?.nodes.find((node) => node.id === hover.nodeId) ?? null : null;

  useEffect(() => {
    setSelectedNodeId(null);
    setCommitNote("");
    setCommitFeedback(null);
    setView("overview");
    setForkOpen(false);
    setEditOpen(false);
    setActionNode(null);
    setContext(null);
    setConfirmRequest(null);
    exitCompactMode();
  }, [artworkId, exitCompactMode]);

  useEffect(() => {
    setCommitFeedback(null);
    // 提交失败属于发起它的那个分支：切换分支后不再保留。
    clearCommitError();
  }, [clearCommitError, selectedBranchId]);

  useEffect(() => {
    setSelectedNodeId((current) => current && history?.nodes.some((node) => node.id === current)
      ? current : null);
  }, [history]);

  useEffect(() => {
    window.localStorage.setItem(MINDMAP_NODE_WIDTH_KEY, String(mindmapNodeWidth));
  }, [mindmapNodeWidth]);

  useEffect(() => {
    if (!history || (selectedBranchId && history.branches.some((branch) => branch.id === selectedBranchId))) return;
    const fallback = history.branches[0]?.id;
    if (fallback) onSelectBranch(fallback);
  }, [history, onSelectBranch, selectedBranchId]);

  const commit = async () => {
    if (!selectedBranch) return;
    setCommitFeedback(null);
    const result = await commitBranch(selectedBranch.id, commitNote.trim());
    if (!result) return;
    setCommitNote("");
    if (result.historyId) setSelectedNodeId(result.historyId);
    setCommitFeedback(result.created
      ? t("history.commit.created")
      : t("history.commit.already-latest"));
  };

  const beginRestore = async (node: HistoryNode) => {
    const branch = history?.branches.find((item) => item.id === node.createdOnBranchId) ?? selectedBranch;
    const outputPath = await chooseRestoreOutput(suggestedRestorePath(node, branch));
    if (!outputPath) return;
    await restoreNode(node.id, outputPath);
  };

  const openContext = (event: MouseEvent, node: HistoryNode) => {
    event.preventDefault();
    event.stopPropagation();
    closeHover();
    setSelectedNodeId(node.id);
    setActionNode(node);
    setContext({ x: event.clientX, y: event.clientY });
  };

  const enterBranch = (branch: ArtworkBranch) => {
    onSelectBranch(branch.id);
    setView("branch");
    exitCompactMode();
    setContext(null);
  };

  const startCompactMode = () => {
    beginCompactMode();
    setSelectedNodeId(null);
  };

  const runCompact = async (ordered: HistoryNode[]) => {
    if (await compactNodes(ordered)) {
      exitCompactMode();
    }
  };

  const executeConfirmed = async () => {
    const request = confirmRequest;
    if (!request || !history) return;
    if (request.kind === "compact") {
      const ordered = orderedCompactSelection();
      // 主动提交或已被人工改名的节点承载明确意图，删除前再插一道更强的确认。
      const important = ordered.filter(needsCompactSecondConfirm);
      if (important.length > 0) {
        setConfirmRequest({
          kind: "compact-warning",
          selectedCount: ordered.length,
          manualCount: important.filter((node) => node.commitKind !== "automatic").length,
          renamedCount: important.filter(isRenamedNode).length,
        });
        return;
      }
      await runCompact(ordered);
    } else if (request.kind === "compact-warning") {
      await runCompact(orderedCompactSelection());
    } else if (request.kind === "delete-branch") {
      await deleteBranch(request.branch.id);
    } else if (request.kind === "reset-artwork") {
      // 第一道只做普通确认；真正执行前再进那道滑动确认，与「删除节点」的两道确认一致。
      setConfirmRequest({
        kind: "reset-artwork-final",
        branchCount: request.branchCount,
        nodeCount: request.nodeCount,
      });
      return;
    } else if (request.kind === "reset-artwork-final") {
      if (await resetArtworkHistory()) {
        // 旧节点已经不存在：清掉选中态与精简选择，避免界面继续指向已删的行。
        setSelectedNodeId(null);
        exitCompactMode();
      }
    } else if (request.kind === "delete-nodes") {
      await deleteSubtree(request.node.id, request.branch.id);
    } else {
      await setCheckpoint(request.node.id, request.enable);
    }
    setConfirmRequest(null);
    setActionNode(null);
    setContext(null);
  };

  // 正常路径下应用已在激活作品前读取历史并写入缓存，首帧即有数据；
  // 这里只兜底预读失败等异常路径。缓存命中时静默刷新，不整页替换。
  if (loading || !history) {
    return <div className="history-loading"><LoaderCircle className="spin" size={18} />{t("history.loading")}</div>;
  }

  const jumpToNode = (nodeId: string) => {
    setSelectedNodeId(nodeId);
    const element = nodeElements.current.get(nodeId);
    if (!element) return;
    element.scrollIntoView({ behavior: "smooth", block: "center", inline: "center" });
    element.focus({ preventScroll: true });
  };

  const nodeCard = (node: HistoryNode) => {
    const heads = history.branches.filter((branch) => branch.headHistoryId === node.id);
    const publishedCount = history.branches.filter((branch) => branch.headHistoryId === node.id).reduce((sum, branch) => sum + branch.publishedCount, 0);
    const forks = history.branches.filter((branch) =>
      branch.createdFromHistoryId === node.id && branch.headHistoryId !== node.id);
    const selectable = compactMode && branchNodeIds.has(node.id) && canCompact(node, history);
    const selectedForCompact = compactSelection.has(node.id);
    const selected = selectedNodeId === node.id;
    const onSelectedBranch = Boolean(selectedBranch && branchNodeIds.has(node.id));
    // 问题只讲后果：文件不在了、读不出来了，或者被后续版本挡住而没有结论。
    // 归类由后端给出，这里不再解析错误文本，也不用「校验失败」这类术语。
    const verifyNotice = node.verifyIssue ? verifyIssueNotice(node.verifyIssue) : null;
    return <button
      key={node.id}
      ref={(element) => {
        if (element) nodeElements.current.set(node.id, element);
        else nodeElements.current.delete(node.id);
      }}
      className={`history-node-card${selected ? " selected" : ""}${onSelectedBranch ? " on-selected-branch" : ""}${selectable ? " compactable" : ""}${selectedForCompact ? " compact-selected" : ""}${node.verifyIssue ? ` verify-${node.verifyIssue}` : ""}`}
      type="button"
      title={verifyNotice ?? undefined}
      aria-pressed={selected}
      onClick={() => {
        if (compactMode) {
          if (!selectable) return;
          toggleCompactNode(node.id);
        } else {
          setSelectedNodeId(node.id);
        }
      }}
      onDoubleClick={() => {
        if (compactMode || view !== "overview") return;
        const containingBranches = branchesContainingNode(history, node.id);
        if (containingBranches.length === 1) {
          onSelectBranch(containingBranches[0].id);
          setSelectedNodeId(node.id);
          setContext(null);
        }
      }}
      onContextMenu={(event) => openContext(event, node)}
      onMouseEnter={(event) => handleNodeEnter(event, node)}
      onMouseMove={(event) => handleNodeMove(event, node)}
      onMouseLeave={scheduleHoverClose}
    >
      <CircleDot size={16} />
      <span className="history-node-copy">
        <strong>{node.title}</strong>
        {node.note && node.note !== node.title && <small>{node.note}</small>}
        <small>{formatDateTime(node.createdMs, locale)} · {formatBytes(node.logicalSize)} · {t("history.node.chunk-size", { size: formatBytes(node.chunkFileSize) })}</small>
        <code>{node.sha256}</code>
      </span>
      <span className="history-labels">
        {node.verifyIssue && <i className={`verify-issue-label ${node.verifyIssue}`}>{verifyIssueLabel(node.verifyIssue)}</i>}
        {heads.map((branch) => <i className={branch.id === selectedBranchId ? "current-branch-label" : undefined} key={branch.id}>{t("history.node.branch-head", { title: branch.title })}</i>)}
        {forks.map((branch) => <i className="fork-label" key={branch.id}>{t("history.node.fork-origin", { title: branch.title })}</i>)}
        {node.isCheckpoint && <i>{t("history.node.checkpoint")}</i>}
        {publishedCount > 0 && <i className="published-label">{t("history.node.published-count", { count: publishedCount })}</i>}
        {selectedForCompact && <i className="selected-label">{t("history.node.pending-compact")}</i>}
      </span>
    </button>;
  };

  const contextItems = (node: HistoryNode): ContextMenuItem[] => {
    const items: ContextMenuItem[] = [];
    const containing = branchesContainingNode(history, node.id);
    const unique = containing.length === 1 ? containing[0] : null;
    const children = history.branches.filter((branch) => branch.createdFromHistoryId === node.id);
    if (unique) {
      items.push({
        key: "enter-branch",
        label: t("history.action.enter-branch", { title: String(unique.title) }),
        icon: <GitBranch size={15} />,
        onClick: () => enterBranch(unique),
      });
    }
    for (const branch of children) {
      items.push({
        key: `delete-branch-${branch.id}`,
        label: t("history.action.delete-branch", { title: String(branch.title) }),
        icon: <Trash2 size={15} />,
        danger: true,
        onClick: () => setConfirmRequest({ kind: "delete-branch", node, branch }),
      });
    }
    if (unique || children.length > 0) items.push({ key: "separator-branch", divider: true });
    items.push(
      {
        key: "edit-name",
        label: t("history.action.edit-node-name"),
        icon: <Pencil size={15} />,
        onClick: () => setEditOpen(true),
      },
      {
        key: "fork",
        label: t("history.action.fork-from-node"),
        icon: <GitFork size={15} />,
        onClick: () => setForkOpen(true),
      },
      {
        key: "restore",
        label: t("history.action.restore-to-file"),
        icon: <Download size={15} />,
        onClick: () => void beginRestore(node),
      },
    );
    items.push(node.isCheckpoint && isForcedCheckpoint(node, history)
      ? {
        key: "checkpoint",
        label: t("history.action.force-checkpoint"),
        icon: <CircleDot size={15} />,
        disabled: true,
        disabledTitle: t("history.action.force-checkpoint-disabled"),
      }
      : {
        key: "checkpoint",
        label: node.isCheckpoint ? t("history.action.unset-checkpoint") : t("history.action.set-checkpoint"),
        icon: <CircleDot size={15} />,
        onClick: () => setConfirmRequest({ kind: "checkpoint", node, enable: !node.isCheckpoint }),
      });
    if (view === "branch" && selectedBranch && branchNodeIds.has(node.id)) {
      items.push(
        { key: "separator-nodes", divider: true },
        {
          key: "delete-nodes",
          label: t("history.action.delete-subtree"),
          icon: <Trash2 size={15} />,
          danger: true,
          onClick: () => {
            const descendants = branchLine.slice(branchLine.findIndex((entry) => entry.id === node.id));
            setConfirmRequest({
              kind: "delete-nodes",
              node,
              branch: selectedBranch,
              descendantCount: descendants.length,
            });
          },
        },
      );
    }
    return items;
  };
  // 没有历史、也没有第二个分支或工作文件时不给入口：重置只会重建一条空分支。
  const canResetArtwork = history.nodes.length > 0
    || history.branches.length > 1
    || history.branches.some((branch) => branch.sourcePath.trim());

  return <div className={`history-workspace${compactMode ? " compacting" : ""}`}>
    <header className="history-header">
      <div className="history-title"><span>{t("history.header.title")}</span><h1>{history.artworkTitle}</h1></div>
      <div className="history-header-actions">
        <div className="segmented-control" aria-label={t("history.view.aria-label")}>
          <button className={view === "overview" ? "active" : ""} onClick={() => { setView("overview"); exitCompactMode(); }}>{t("history.view.overview")}</button>
          <button className={view === "branch" ? "active" : ""} onClick={() => setView("branch")}>{t("history.view.branch")}</button>
        </div>
        <select value={selectedBranchId ?? ""} onChange={(event) => {
          onSelectBranch(event.target.value);
          exitCompactMode();
          if (view === "branch") setSelectedNodeId(null);
        }}>
          {history.branches.map((branch) => <option key={branch.id} value={branch.id}>{branch.title}</option>)}
        </select>
        {canResetArtwork && <details className="history-more-menu">
          <summary className="icon-button" title={t("history.more.aria-label")}><MoreVertical size={17} /></summary>
          <div><button className="danger" type="button" disabled={writeLocked} onClick={(event) => {
            (event.currentTarget.closest("details") as HTMLDetailsElement).open = false;
            setConfirmRequest({
              kind: "reset-artwork",
              branchCount: history.branches.length,
              nodeCount: history.nodes.length,
            });
          }}><RotateCcw size={15} />{t("history.action.reset-artwork")}</button></div>
        </details>}
      </div>
      {visibleRuntime.busy && <OperationProgress runtime={visibleRuntime} onCancel={cancelOperation} />}
      {backgroundTasks.length > 0 && <details className="background-task-summary">
        <summary>{t("history.background.task-count", { count: backgroundTasks.length })}</summary>
        <ul>{backgroundTasks.map((task) => <li key={task.operationId}>
          <span>{translateUiText(task.progressLabel) || t("history.progress.working")}</span>
          <small>{task.artworkId ? t("history.background.artwork-item", { artworkId: String(task.artworkId) }) : t("history.background.cross-artwork")}</small>
        </li>)}</ul>
      </details>}
    </header>

    {selectedBranch && <section className="branch-band">
      <BranchSettings branch={selectedBranch} disabled={draftLocked} saveLocked={writeLocked} onSave={saveBranch} onRevealPath={onRevealPath} />
      <div className="branch-status-actions">
        <BranchScheduleStatus branch={selectedBranch} onReverify={reverifyBranch} />
        {view === "branch" && selectedBranch.createdFromHistoryId && <button className="danger-button" type="button" disabled={writeLocked} onClick={() => {
          const origin = history.nodes.find((node) => node.id === selectedBranch.createdFromHistoryId);
          if (origin) setConfirmRequest({ kind: "delete-branch", node: origin, branch: selectedBranch });
        }}><Trash2 size={15} />{t("history.action.delete-branch-button")}</button>}
      </div>
    </section>}

    <section className="history-toolbar">
      <div className="commit-block">
        <label htmlFor="commit-note">{t("history.commit.label")}</label>
        <div className="commit-control">
          <input id="commit-note" value={commitNote} maxLength={500} placeholder={t("history.commit.note-placeholder")} disabled={!selectedBranch || !selectedBranch.sourcePath || selectedBranch.finalArtifactLocked || draftLocked} onChange={(event) => setCommitNote(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter") void commit(); }} />
          <button className="primary-button" type="button" disabled={!selectedBranch || !selectedBranch.sourcePath || selectedBranch.finalArtifactLocked || writeLocked} onClick={() => void commit()}>{visibleRuntime.busy && visibleRuntime.activeBranchId === selectedBranch?.id ? <LoaderCircle className="spin" size={16} /> : <Play size={16} />}{t("history.commit.submit-button")}</button>
        </div>
        {selectedBranch && !selectedBranch.sourcePath && <span className="commit-feedback muted" role="status">{t("history.commit.no-source-path-hint")}</span>}
        {commitFeedback && <span className="commit-feedback" role="status"><Check size={13} />{commitFeedback}</span>}
        {commitError && <span className="commit-feedback error" role="alert"><AlertTriangle size={13} />{commitError}</span>}
      </div>
      {!compactMode && <button className="secondary-button" type="button" disabled={writeLocked || !selectedBranch || !branchLine.some((node) => canCompact(node, history))} onClick={startCompactMode}><ListCollapse aria-hidden="true" size={16} />{t("history.compact.start")}</button>}
    </section>

    {compactMode && <div className="compact-mode-bar">
      <ListCollapse aria-hidden="true" size={16} /><div><strong>{t("history.compact.title", { title: selectedBranch?.title ?? "" })}</strong><span>{t("history.compact.hint")}</span></div>
      <strong className="compact-count">{t("history.compact.selected-count", { count: compactSelection.size })}</strong>
      <button className="danger-button" type="button" disabled={!compactSelection.size || writeLocked} onClick={() => {
        setConfirmRequest({ kind: "compact", selectedCount: compactSelection.size });
      }}><Trash2 size={15} />{t("history.compact.delete-nodes")}</button>
      <button className="text-button" type="button" onClick={exitCompactMode}>{t("history.compact.exit")}</button>
    </div>}

    <div className={`history-main${view === "overview" && mindmapMode === "timeline" ? " with-timeline" : ""}`}>
      {view === "overview"
        ? <HistoryOverview
          history={history}
          selectedNodeId={selectedNodeId}
          mindmapMode={mindmapMode}
          onMindmapModeChange={setMindmapMode}
          mindmapNodeWidth={mindmapNodeWidth}
          onMindmapNodeWidthChange={setMindmapNodeWidth}
          renderNode={nodeCard}
          onJump={jumpToNode}
        />
        : <HistoryBranchView
          history={history}
          selectedBranch={selectedBranch}
          branchLine={branchLine}
          renderNode={nodeCard}
        />}
      <HistoryInspector
        selectedNode={selectedNode}
        nodeFormat={nodeFormat}
        nodeThumbnail={nodeThumbnail}
        disabled={writeLocked}
        onRefreshThumbnail={refreshThumbnail}
      />
    </div>

    {hoverNode && hover && (hover.value.dataUrl || hover.value.supported) && <HoverPreview
      anchor={hover.anchor}
      title={hoverNode.title}
      preview={hover.value}
      refreshing={hoverRefreshingNodeId === hover.nodeId}
      disabled={writeLocked}
      onRefresh={() => refreshThumbnail(hoverNode)}
      onEnter={cancelHoverClose}
      onLeave={scheduleHoverClose}
    />}

    {context && actionNode && !compactMode && <ContextMenu
      x={context.x}
      y={context.y}
      className="history-context"
      items={contextItems(actionNode)}
      onClose={() => setContext(null)}
    />}

    {forkOpen && actionNode && <ForkDialog node={actionNode} busy={busy} onClose={() => setForkOpen(false)} onSubmit={async (title, sourcePath) => {
      if (await forkBranch({ artworkId, fromHistoryId: actionNode.id, title, sourcePath })) setForkOpen(false);
    }} />}
    {editOpen && actionNode && <EditNodeDialog initialValue={actionNode.title} busy={busy} onClose={() => setEditOpen(false)} onSubmit={async (title) => {
      if (await renameNode({ historyId: actionNode.id, title })) setEditOpen(false);
    }} />}
    {confirmRequest && <ConfirmDialog
      request={confirmRequest}
      busy={writeLocked}
      // 只有本弹窗自己的操作真的在跑时才提供「取消操作」：runtime.busy 也可能来自
      // 后台自动备份或空闲校验，那不是这个操作。
      onCancelOperation={busy ? () => void cancelOperation() : undefined}
      onClose={() => setConfirmRequest(null)}
      onConfirm={() => void executeConfirmed()}
    />}
  </div>;
}

function OperationProgress({ runtime, onCancel }: { runtime: BackupRuntimeStatus; onCancel: () => void }) {
  const t = useT();
  const hasTotal = runtime.progressTotal > 0;
  return <div className="operation-progress" role="status">
    <div className="operation-progress-copy"><LoaderCircle className="spin" size={15} /><span>{translateUiText(runtime.progressLabel) || t("history.progress.working")}</span><strong>{hasTotal ? formatProgressPercent(runtime.progressCurrent, runtime.progressTotal) : t("history.progress.preparing")}</strong></div>
    <progress value={runtime.progressCurrent} max={Math.max(runtime.progressTotal, 1)} />
    <button className="icon-button" type="button" title={t("history.progress.cancel-aria-label")} onClick={onCancel}><X size={15} /></button>
  </div>;
}
