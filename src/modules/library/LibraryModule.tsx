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
import { useT } from "../../shared/i18n/index";
import { errorMessage } from "../../shared/errors";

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
  const t = useT();
  const repositoryWriteGuard = useWriteGuard({ action: t("library.action.write-tree") });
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
    const selected = await open({ directory: true, multiple: false, title: t("library.action.import-artwork-folder") });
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
    const label = ids.length === 1 ? `“${node.title}”` : t("library.confirm.selected-nodes", { count: String(ids.length) });
    setContext(null);
    setPendingConfirm({
      icon: <Trash2 size={20} />,
      eyebrow: t("library.confirm.trash.eyebrow"),
      title: t("library.action.move-to-trash"),
      subject: label,
      description: t("library.confirm.trash.description"),
      detail: t("library.confirm.trash.detail"),
      action: t("library.action.move-to-trash"),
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
        onError(t("library.notice.backup-disable-notice-cleared"), "success");
        return;
      }
      navigateToArtwork({
        ...target,
        recordId: null,
        initialView: "history",
      }, t("library.notice.backup-notice-artwork-missing"));
    } catch (error) {
      onError(errorMessage(error));
    }
  };

  const contextItems = (state: ContextState): ContextMenuItem[] => {
    const node = state.node;
    const items: ContextMenuItem[] = [];
    if (!node || node.kind === "group") {
      items.push(
        {
          key: "new-group",
          label: t("library.action.new-group"),
          icon: <FolderPlus aria-hidden="true" size={16} />,
          onClick: () => setEditor({ mode: "group", parentId: creationParent(node), node: null }),
        },
        {
          key: "new-artwork",
          label: t("library.action.new-artwork"),
          icon: <FileImage aria-hidden="true" size={16} />,
          onClick: () => setEditor({ mode: "artwork", parentId: creationParent(node), node: null }),
        },
        {
          key: "import-artwork",
          label: t("library.action.import-artwork-folder-menu"),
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
          label: t("common.action.rename"),
          icon: <Pencil aria-hidden="true" size={16} />,
          onClick: () => setEditor({ mode: "rename", parentId: node.parentId, node }),
        },
        {
          key: "trash",
          label: selectedIds.size > 1 ? t("library.action.move-to-trash-count", { count: selectedIds.size }) : t("library.action.move-to-trash"),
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
            <span>{t("library.sidebar.title")}</span>
            <small>{tree.artworkCount}</small>
          </div>
          <div className="sidebar-actions">
            <div className="menu-anchor">
              <button
                className="icon-button"
                type="button"
                title={t("library.action.new-menu")}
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
                  ariaLabel={t("library.action.new-menu")}
                  items={[
                    {
                      key: "group",
                      label: t("library.action.new-group"),
                      icon: <FolderPlus aria-hidden="true" size={16} />,
                      onClick: () => setEditor({
                        mode: "group",
                        parentId: creationParent(activeNode),
                        node: null,
                      }),
                    },
                    {
                      key: "artwork",
                      label: t("library.action.new-artwork"),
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
            <button className="icon-button" type="button" title={t("library.sidebar.collapse-all")} disabled={!repositoryReady} onClick={() => setExpandedIds(new Set())}>
              <ChevronsUp aria-hidden="true" size={18} />
            </button>
          </div>
        </div>

        <div className="search-area">
          <label className="search-box">
            {searching ? <LoaderCircle className="spin" aria-hidden="true" size={16} /> : <Search aria-hidden="true" size={16} />}
            <input
              type="search"
              placeholder={t("library.search.placeholder")}
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              disabled={!repositoryReady}
            />
            {query && (
              <button type="button" title={t("library.search.clear")} onClick={() => setQuery("")}>
                <X aria-hidden="true" size={14} />
              </button>
            )}
          </label>
          {query.trim() && (
            <div className="search-results">
              {!searching && searchResults.length === 0 && <div>{t("library.search.no-results")}</div>}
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
          <span><strong>{t("library.alert.backup-disabled-count", { count: backupNoticeCount })}</strong><small>{t("library.alert.backup-disabled-hint")}</small></span>
          <div className="backup-disable-alert-actions">
            <button type="button" disabled={operationBusy} onClick={() => void openBackupDisableNotice()}>{t("library.alert.open-branch-settings")}</button>
            <button type="button" disabled={operationBusy} onClick={() => void acknowledgeBackupDisableNotices(backupNoticeArtworkIds)}>{t("common.action.got-it")}</button>
          </div>
        </div>}

        <div className="tree-scroll">
          {loading ? (
            <div className="tree-loading"><LoaderCircle className="spin" aria-hidden="true" size={16} />{t("library.tree.loading")}</div>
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
          <span>{t("library.footer.counts", { groups: tree.groupCount, artworks: tree.artworkCount })}</span>
          {selectedIds.size > 1 && <strong>{t("library.footer.selected-count", { count: selectedIds.size })}</strong>}
          <button type="button" title={trashEntries.length ? `${t("library.trash.title")} · ${t("library.trash.item-count", { count: trashEntries.length })}` : t("library.trash.title")} aria-label={trashEntries.length ? `${t("library.trash.open-aria-label")}${t("library.trash.item-count-comma", { count: trashEntries.length })}` : t("library.trash.open-aria-label")} disabled={!repositoryReady || operationBusy} onClick={() => void openTrash()}>
            <Trash2 aria-hidden="true" size={16} />
          </button>
        </footer>
      </aside>

      <section className="workspace">
        {!repositoryReady ? (
          <WorkspaceEmpty
            icon={<Settings aria-hidden="true" size={28} />}
            title={t("library.empty.configure-title")}
            description={t("library.empty.configure-description")}
            action={<button className="primary-button" type="button" onClick={onConfigure}><Settings aria-hidden="true" size={18} />{t("library.empty.configure-action")}</button>}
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
              }, t("library.notice.matching-record-artwork-missing"));
            },
          })
        ) : activeNode ? (
          <NodeOverview node={activeNode} selectedCount={selectedIds.size} />
        ) : (
          <WorkspaceEmpty
            icon={<FileImage aria-hidden="true" size={28} />}
            title={tree.artworkCount ? t("library.empty.select-artwork-title") : t("library.empty.create-first-title")}
            description={tree.artworkCount ? t("library.empty.select-artwork-description") : t("library.empty.create-first-description")}
            action={!tree.artworkCount ? <button className="primary-button" type="button" onClick={() => setEditor({ mode: "artwork", parentId: null, node: null })}><Plus aria-hidden="true" size={18} />{t("library.action.new-artwork")}</button> : undefined}
          />
        )}
        {operationBusy && <div className="operation-indicator"><LoaderCircle className="spin" aria-hidden="true" size={16} />{t("library.tree.updating")}</div>}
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
