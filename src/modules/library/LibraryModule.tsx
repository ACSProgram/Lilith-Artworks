import {
  FileImage,
  FolderInput,
  FolderPlus,
  LoaderCircle,
  ChevronsUp,
  Pencil,
  Plus,
  Search,
  Settings,
  TriangleAlert,
  Trash2,
  X,
} from "lucide-react";
import {
  Fragment,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
} from "react";
import { open } from "@tauri-apps/plugin-dialog";
import type { CleanupReport } from "../../shared/fileCleanup";
import type { Notify } from "../../shared/notice";
import { ConfirmDialog } from "../../shared/ConfirmDialog";
import type { ConfirmView } from "../../shared/ConfirmDialog";
import { ContextMenu } from "../../shared/ui/ContextMenu";
import type { ContextMenuItem } from "../../shared/ui/ContextMenu";
import { flattenTree, selectionForClick, visibleTree } from "./tree";
import { NodeEditor, TrashDialog } from "./LibraryDialogs";
import type { EditorState } from "./LibraryDialogs";
import { LibraryTreeView } from "./LibraryTreeView";
import { NodeOverview, WorkspaceEmpty } from "./LibraryViews";
import type { LibraryNode, LibrarySearchResult, MoveLibraryNodesRequest } from "./types";
import { useLibraryController } from "./useLibraryController";
import { useWriteGuard } from "../../shared/repositoryWriteState";
import type { HistoryCache } from "../history/historyCache";

interface LibraryModuleProps {
  repositoryReady: boolean;
  onConfigure: () => void;
  onError: Notify;
  onRetryFileCleanup: (ids: string[]) => Promise<CleanupReport>;
  onAcknowledgeBackupDisableNotices: (artworkIds: string[]) => Promise<void>;
  onOpenBackupDisableNotice: () => Promise<BackupDisableNoticeTarget | null>;
  /** 上报主界面当前查看的作品，供调度器做前台优先；没有选中作品时为 null。 */
  onForegroundArtworkChange?: (artworkId: string | null) => void;
  /** 历史页首次挂载前预读数据，避免提交加载占位帧。 */
  onPrepareArtworkHistory: (artworkId: string) => Promise<void>;
  historyCache: HistoryCache;
  renderArtworkWorkspace: (props: LibraryArtworkWorkspaceProps) => ReactNode;
}

export interface BackupDisableNoticeTarget {
  artworkId: string;
  branchId: string;
}

export interface ArtworkTraceTarget {
  artworkId: string;
  branchId: string;
  recordId: string;
}

export interface LibraryArtworkWorkspaceProps {
  artworkId: string;
  initialView: "history" | "publish";
  initialBranchId: string | null;
  initialRecordId: string | null;
  navigationKey: number;
  onNavigateRecord: (target: ArtworkTraceTarget) => void;
  historyCache: HistoryCache;
}

interface LibraryWorkspaceTarget {
  artworkId: string;
  branchId: string;
  recordId: string | null;
  initialView: "history" | "publish";
  navigationKey: number;
}

interface ContextState {
  node: LibraryNode | null;
  x: number;
  y: number;
}

interface MenuPosition {
  x: number;
  y: number;
}

interface PendingConfirm extends ConfirmView {
  run: () => Promise<void>;
}

export function LibraryModule({ repositoryReady, onConfigure, onError, onRetryFileCleanup, onAcknowledgeBackupDisableNotices, onOpenBackupDisableNotice, onForegroundArtworkChange, onPrepareArtworkHistory, historyCache, renderArtworkWorkspace }: LibraryModuleProps) {
  const repositoryWriteGuard = useWriteGuard({ action: "作品树写入" });
  const controller = useLibraryController({ repositoryReady, onError, onRetryFileCleanup, onAcknowledgeBackupDisableNotices });
  const {
    tree, loading, operationBusy: libraryOperationBusy, expandedIds, setExpandedIds, selectedIds, setSelectedIds,
    anchorId, setAnchorId, activeId, setActiveId, query, setQuery, searchResults,
    setSearchResults, searching, trashEntries, trashExternalArtworks, cleanupFailures, retryCleanup, loadTrash,
    createGroup, createArtwork, importArtwork, renameNode, trashNodes, moveNodes, restoreTrash,
    permanentlyDeleteTrash, emptyTrash, acknowledgeBackupDisableNotices,
  } = controller;
  const operationBusy = libraryOperationBusy || repositoryWriteGuard.disabled;
  const [newMenu, setNewMenu] = useState<MenuPosition | null>(null);
  const [context, setContext] = useState<ContextState | null>(null);
  const [editor, setEditor] = useState<EditorState | null>(null);
  const [trashOpen, setTrashOpen] = useState(false);
  const [workspaceTarget, setWorkspaceTarget] = useState<LibraryWorkspaceTarget | null>(null);
  const [pendingConfirm, setPendingConfirm] = useState<PendingConfirm | null>(null);
  const selectionEpoch = useRef(0);

  const allNodes = useMemo(() => flattenTree(tree.nodes), [tree.nodes]);

  const activateNode = async (nodeId: string) => {
    const epoch = ++selectionEpoch.current;
    if (nodeById.get(nodeId)?.kind === "artwork") {
      await onPrepareArtworkHistory(nodeId);
    }
    if (selectionEpoch.current === epoch) setActiveId(nodeId);
  };

  const nodeById = useMemo(
    () => new Map(allNodes.map((node) => [node.id, node])),
    [allNodes],
  );
  const visibleIds = useMemo(
    () => visibleTree(tree.nodes, expandedIds).map(({ node }) => node.id),
    [expandedIds, tree.nodes],
  );
  const activeNode = activeId ? nodeById.get(activeId) ?? null : null;
  const foregroundArtworkId = activeNode?.kind === "artwork" ? activeNode.id : null;

  // 前台作品只影响之后取长任务配额时的优先级，不改变任何数据。卸载时清空，
  // 避免关闭主界面后仍把旧作品当成前台。
  useEffect(() => {
    onForegroundArtworkChange?.(foregroundArtworkId);
  }, [foregroundArtworkId, onForegroundArtworkChange]);
  useEffect(() => () => {
    onForegroundArtworkChange?.(null);
  }, [onForegroundArtworkChange]);
  const backupNoticeArtworkIds = useMemo(() => allNodes
    .filter((node) => (node.artwork?.backupDisableNoticeCount ?? 0) > 0)
    .map((node) => node.id), [allNodes]);
  const backupNoticeCount = useMemo(() => allNodes.reduce(
    (count, node) => count + (node.artwork?.backupDisableNoticeCount ?? 0), 0,
  ), [allNodes]);

  const creationParent = (node: LibraryNode | null): string | null => {
    if (!node) return null;
    return node.kind === "group" ? node.id : node.parentId;
  };

  const selectedForNode = (node: LibraryNode): string[] =>
    selectedIds.has(node.id) ? [...selectedIds] : [node.id];

  const openContext = (node: LibraryNode | null, event: ReactMouseEvent) => {
    event.preventDefault();
    event.stopPropagation();
    if (node && !selectedIds.has(node.id)) {
      setSelectedIds(new Set([node.id]));
      setAnchorId(node.id);
      void activateNode(node.id);
    }
    setNewMenu(null);
    setContext({
      node,
      x: event.clientX,
      y: event.clientY,
    });
  };

  const chooseImportFolder = async (parentId: string | null) => {
    setContext(null);
    setNewMenu(null);
    const selected = await open({ directory: true, multiple: false, title: "导入作品文件夹" });
    if (typeof selected !== "string") return;
    try {
      await importArtwork(parentId, selected);
      if (parentId) setExpandedIds((current) => new Set([...current, parentId]));
    } catch {
      // 错误已由 runMutation 接到统一提示通道。
    }
  };

  const beginTrashMove = (node: LibraryNode) => {
    const ids = selectedForNode(node);
    const label = ids.length === 1 ? `“${node.title}”` : `选中的 ${ids.length} 个节点`;
    setContext(null);
    setPendingConfirm({
      icon: <Trash2 size={20} />,
      eyebrow: "可恢复",
      title: "移到回收站",
      subject: label,
      description: "项目连同其中的内容会一起进入回收站，可以恢复到原位置。",
      detail: "在永久删除之前，相关的历史数据都会保留。",
      action: "移到回收站",
      run: async () => {
        await trashNodes(ids);
        setSelectedIds(new Set());
        setActiveId(null);
      },
    });
  };

  const openTrash = async () => {
    try {
      await loadTrash();
      setTrashOpen(true);
    } catch { /* Error is surfaced by the controller. */ }
  };

  const selectSearchResult = (result: LibrarySearchResult) => {
    setExpandedIds((current) => new Set([...current, ...result.ancestorIds]));
    setSelectedIds(new Set([result.id]));
    setAnchorId(result.id);
    void activateNode(result.id);
    setWorkspaceTarget(null);
    setQuery("");
    setSearchResults([]);
  };

  const navigateToArtwork = async (
    target: Omit<LibraryWorkspaceTarget, "navigationKey">,
    missingMessage: string,
  ) => {
    const node = nodeById.get(target.artworkId);
    if (!node) {
      onError(missingMessage);
      return;
    }
    const epoch = ++selectionEpoch.current;
    setExpandedIds((current) => {
      const ancestors: string[] = [];
      let parentId = node.parentId;
      while (parentId) {
        ancestors.push(parentId);
        parentId = nodeById.get(parentId)?.parentId ?? null;
      }
      return new Set([...current, ...ancestors]);
    });
    setSelectedIds(new Set([target.artworkId]));
    setAnchorId(target.artworkId);
    await onPrepareArtworkHistory(target.artworkId);
    // 与 activateNode 相同的代次保护：预读期间用户点了别的节点，本次导航作废。
    if (selectionEpoch.current !== epoch) return;
    setActiveId(target.artworkId);
    setWorkspaceTarget((current) => ({
      ...target,
      navigationKey: (current?.navigationKey ?? 0) + 1,
    }));
  };

  const openBackupDisableNotice = async () => {
    try {
      const target = await onOpenBackupDisableNotice();
      if (!target) {
        onError("待处理的自动备份关闭通知已经清除。", "success");
        return;
      }
      navigateToArtwork({
        ...target,
        recordId: null,
        initialView: "history",
      }, "自动备份通知所属 Artwork 当前不在作品树中。");
    } catch (error) {
      onError(error instanceof Error ? error.message : String(error));
    }
  };

  const contextItems = (state: ContextState): ContextMenuItem[] => {
    const node = state.node;
    const items: ContextMenuItem[] = [];
    if (!node || node.kind === "group") {
      items.push(
        {
          key: "new-group",
          label: "新建分组",
          icon: <FolderPlus aria-hidden="true" size={16} />,
          onClick: () => setEditor({ mode: "group", parentId: creationParent(node), node: null }),
        },
        {
          key: "new-artwork",
          label: "新建 Artwork",
          icon: <FileImage aria-hidden="true" size={16} />,
          onClick: () => setEditor({ mode: "artwork", parentId: creationParent(node), node: null }),
        },
        {
          key: "import-artwork",
          label: "导入作品文件夹…",
          icon: <FolderInput aria-hidden="true" size={16} />,
          onClick: () => void chooseImportFolder(creationParent(node)),
        },
      );
    }
    if (node) {
      items.push(
        { key: "separator", divider: true },
        {
          key: "rename",
          label: "重命名",
          icon: <Pencil aria-hidden="true" size={16} />,
          onClick: () => setEditor({ mode: "rename", parentId: node.parentId, node }),
        },
        {
          key: "trash",
          label: `移到回收站${selectedIds.size > 1 ? ` ${selectedIds.size} 项` : ""}`,
          icon: <Trash2 aria-hidden="true" size={16} />,
          danger: true,
          onClick: () => beginTrashMove(node),
        },
      );
    }
    return items;
  };

  return (
    <Fragment>
      <aside className="library-sidebar">
        <div className="sidebar-heading">
          <div>
            <span>作品库</span>
            <small>{tree.artworkCount}</small>
          </div>
          <div className="sidebar-actions">
            <div className="menu-anchor">
              <button
                className="icon-button"
                type="button"
                title="新建"
                disabled={!repositoryReady || operationBusy}
                onPointerDown={(event) => event.stopPropagation()}
                onClick={(event) => {
                  const bounds = event.currentTarget.getBoundingClientRect();
                  setNewMenu((current) => current ? null : {
                    x: bounds.left,
                    y: bounds.bottom + 4,
                  });
                }}
              >
                <Plus aria-hidden="true" size={18} />
              </button>
              {newMenu && (
                <ContextMenu
                  x={newMenu.x}
                  y={newMenu.y}
                  ariaLabel="新建"
                  items={[
                    {
                      key: "group",
                      label: "新建分组",
                      icon: <FolderPlus aria-hidden="true" size={16} />,
                      onClick: () => setEditor({
                        mode: "group",
                        parentId: creationParent(activeNode),
                        node: null,
                      }),
                    },
                    {
                      key: "artwork",
                      label: "新建 Artwork",
                      icon: <FileImage aria-hidden="true" size={16} />,
                      onClick: () => setEditor({
                        mode: "artwork",
                        parentId: creationParent(activeNode),
                        node: null,
                      }),
                    },
                  ]}
                  onClose={() => setNewMenu(null)}
                />
              )}
            </div>
            <button className="icon-button" type="button" title="折叠所有分组" disabled={!repositoryReady} onClick={() => setExpandedIds(new Set())}>
              <ChevronsUp aria-hidden="true" size={18} />
            </button>
          </div>
        </div>

        <div className="search-area">
          <label className="search-box">
            {searching ? <LoaderCircle className="spin" aria-hidden="true" size={16} /> : <Search aria-hidden="true" size={16} />}
            <input
              type="search"
              placeholder="搜索标题或工作文件"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              disabled={!repositoryReady}
            />
            {query && (
              <button type="button" title="清除搜索" onClick={() => setQuery("")}>
                <X aria-hidden="true" size={14} />
              </button>
            )}
          </label>
          {query.trim() && (
            <div className="search-results">
              {!searching && searchResults.length === 0 && <div>没有匹配项</div>}
              {searchResults.map((result) => (
                <button key={result.id} type="button" onClick={() => selectSearchResult(result)}>
                  {result.kind === "group" ? <FolderPlus aria-hidden="true" size={16} /> : <FileImage aria-hidden="true" size={16} />}
                  <span>
                    <strong>{result.title}</strong>
                    <small>{result.breadcrumb}</small>
                  </span>
                </button>
              ))}
            </div>
          )}
        </div>

        {backupNoticeCount > 0 && <div className="backup-disable-alert" role="alert">
          <TriangleAlert aria-hidden="true" size={16} />
          <span><strong>{backupNoticeCount} 个分支的自动备份已关闭</strong><small>连续 5 次读取或备份失败，请检查工作文件路径后手动重新启用。</small></span>
          <div className="backup-disable-alert-actions">
            <button type="button" disabled={operationBusy} onClick={() => void openBackupDisableNotice()}>查看分支设置</button>
            <button type="button" disabled={operationBusy} onClick={() => void acknowledgeBackupDisableNotices(backupNoticeArtworkIds)}>知道了</button>
          </div>
        </div>}

        <div className="tree-scroll">
          {loading ? (
            <div className="tree-loading"><LoaderCircle className="spin" aria-hidden="true" size={16} />读取作品树</div>
          ) : (
            <LibraryTreeView
              nodes={tree.nodes}
              selectedIds={selectedIds}
              disabled={!repositoryReady || operationBusy}
              isExpanded={(id) => expandedIds.has(id)}
              onToggleExpanded={(id) => setExpandedIds((current) => {
                const next = new Set(current);
                if (next.has(id)) next.delete(id);
                else next.add(id);
                return next;
              })}
              onSelect={(node, event) => {
                const next = selectionForClick(
                  visibleIds,
                  selectedIds,
                  anchorId,
                  node.id,
                  event.shiftKey,
                  event.ctrlKey || event.metaKey,
                );
                setSelectedIds(next.ids);
                setAnchorId(next.anchorId);
                void activateNode(node.id);
                setWorkspaceTarget(null);
              }}
              onMove={(request: MoveLibraryNodesRequest) => {
                void moveNodes(request).catch(() => undefined);
              }}
              onContextMenu={openContext}
            />
          )}
        </div>

        <footer className="sidebar-footer">
          <span>{tree.groupCount} 个分组 · {tree.artworkCount} 个作品</span>
          {selectedIds.size > 1 && <strong>已选择 {selectedIds.size} 项</strong>}
          <button type="button" title={`回收站${trashEntries.length ? ` · ${trashEntries.length} 个项目` : ""}`} aria-label={`打开回收站${trashEntries.length ? `，${trashEntries.length} 个项目` : ""}`} disabled={!repositoryReady || operationBusy} onClick={() => void openTrash()}>
            <Trash2 aria-hidden="true" size={16} />
          </button>
        </footer>
      </aside>

      <section className="workspace">
        {!repositoryReady ? (
          <WorkspaceEmpty
            icon={<Settings aria-hidden="true" size={28} />}
            title="配置作品仓库"
            description="选择一个空目录保存作品树、分支历史与认证记录。"
            action={<button className="primary-button" type="button" onClick={onConfigure}><Settings aria-hidden="true" size={18} />设置仓库</button>}
          />
        ) : activeNode?.kind === "artwork" && selectedIds.size === 1 ? (
          renderArtworkWorkspace({
            artworkId: activeNode.id,
            initialView: workspaceTarget?.artworkId === activeNode.id ? workspaceTarget.initialView : "history",
            initialBranchId: workspaceTarget?.artworkId === activeNode.id ? workspaceTarget.branchId : null,
            initialRecordId: workspaceTarget?.artworkId === activeNode.id ? workspaceTarget.recordId : null,
            navigationKey: workspaceTarget?.artworkId === activeNode.id ? workspaceTarget.navigationKey : 0,
            historyCache,
            onNavigateRecord: (target) => {
              navigateToArtwork({
                ...target,
                initialView: "publish",
              }, "匹配记录所属 Artwork 当前不在作品树中。");
            },
          })
        ) : activeNode ? (
          <NodeOverview node={activeNode} selectedCount={selectedIds.size} />
        ) : (
          <WorkspaceEmpty
            icon={<FileImage aria-hidden="true" size={28} />}
            title={tree.artworkCount ? "选择一个 Artwork" : "创建第一个 Artwork"}
            description={tree.artworkCount ? "从左侧作品树中选择项目。" : "Artwork 是作品树的叶节点，并从一个独立工作文件开始。"}
            action={!tree.artworkCount ? <button className="primary-button" type="button" onClick={() => setEditor({ mode: "artwork", parentId: null, node: null })}><Plus aria-hidden="true" size={18} />新建 Artwork</button> : undefined}
          />
        )}
        {operationBusy && <div className="operation-indicator"><LoaderCircle className="spin" aria-hidden="true" size={16} />正在更新作品树</div>}
      </section>

      {context && (
        <ContextMenu
          x={context.x}
          y={context.y}
          items={contextItems(context)}
          onClose={() => setContext(null)}
        />
      )}

      {editor && (
        <NodeEditor
          state={editor}
          busy={operationBusy}
          onClose={() => setEditor(null)}
          onSubmit={async (values) => {
            try {
              if (editor.mode === "group") {
                await createGroup(editor.parentId, values.title);
              } else if (editor.mode === "artwork") {
                await createArtwork({
                  parentId: editor.parentId,
                  title: values.title,
                  branchTitle: values.branchTitle,
                  sourcePath: values.sourcePath,
                });
              } else if (editor.node) {
                await renameNode(editor.node!.id, values.title);
              }
              setEditor(null);
              if (editor.parentId) setExpandedIds((current) => new Set([...current, editor.parentId!]));
            } catch {
              // Error is already surfaced by runMutation.
            }
          }}
        />
      )}

      {trashOpen && (
        <TrashDialog
          entries={trashEntries}
          externalArtworks={trashExternalArtworks}
          busy={operationBusy}
          cleanupFailures={cleanupFailures}
          onClose={() => setTrashOpen(false)}
          onRestore={async (entry) => {
            await restoreTrash(entry.id);
            setExpandedIds((current) => new Set(current));
          }}
          onDelete={async (entry, cleanDataArtworkIds) => {
            await permanentlyDeleteTrash([entry.id], cleanDataArtworkIds);
          }}
          onEmpty={async (cleanDataArtworkIds) => {
            if (!trashEntries.length) return;
            await emptyTrash(cleanDataArtworkIds);
          }}
          onRetryCleanup={retryCleanup}
        />
      )}

      {pendingConfirm && (
        <ConfirmDialog
          view={pendingConfirm}
          busy={operationBusy}
          onCancel={() => setPendingConfirm(null)}
          onConfirm={() => {
            const pending = pendingConfirm;
            setPendingConfirm(null);
            void pending.run().catch(() => undefined);
          }}
        />
      )}
    </Fragment>
  );
}
