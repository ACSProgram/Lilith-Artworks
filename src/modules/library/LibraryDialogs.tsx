import { open } from "@tauri-apps/plugin-dialog";
import { FileImage, FolderPlus, LoaderCircle, RotateCcw, Trash2, X } from "lucide-react";
import { useRef, useState, type ReactNode } from "react";
import { ConfirmDialog } from "../../shared/ConfirmDialog";
import type { ConfirmView } from "../../shared/ConfirmDialog";
import type { CleanupFailure } from "../../shared/fileCleanup";
import { formatBytes } from "../../shared/format";
import type { LibraryNode, LibraryTrashEntry, TrashExternalArtwork } from "./types";
import { t, useT, useLocale, formatDateTime } from "../../shared/i18n/index";

export type EditorMode = "group" | "artwork" | "rename";

export interface EditorState {
  mode: EditorMode;
  parentId: string | null;
  node: LibraryNode | null;
}

interface EditorValues {
  title: string;
  branchTitle: string;
  sourcePath: string;
}

export function NodeEditor({ state, busy, onClose, onSubmit }: {
  state: EditorState;
  busy: boolean;
  onClose: () => void;
  onSubmit: (values: EditorValues) => Promise<void>;
}) {
  const t = useT();
  const [title, setTitle] = useState(state.node?.title ?? "");
  const [branchTitle, setBranchTitle] = useState(t("library.editor.default-branch"));
  const [sourcePath, setSourcePath] = useState("");
  const isArtwork = state.mode === "artwork";
  const heading = state.mode === "rename" ? t("common.action.rename") : isArtwork ? t("library.action.new-artwork") : t("library.action.new-group");

  const chooseSource = async () => {
    const selected = await open({ directory: false, multiple: false });
    if (typeof selected === "string") setSourcePath(selected);
  };

  const valid = title.trim() && (!isArtwork || branchTitle.trim());
  return (
    <div className="dialog-backdrop" role="presentation" onMouseDown={onClose}>
      <form
        className="node-editor"
        role="dialog"
        aria-modal="true"
        aria-labelledby="node-editor-title"
        onMouseDown={(event) => event.stopPropagation()}
        onSubmit={(event) => {
          event.preventDefault();
          if (valid && !busy) void onSubmit({ title, branchTitle, sourcePath });
        }}
      >
        <header>
          <h2 id="node-editor-title">{heading}</h2>
          <button className="icon-button" type="button" title={t("common.action.close")} onClick={onClose}><X aria-hidden="true" size={18} /></button>
        </header>
        <div className="editor-fields">
          <label><span>{t("library.editor.title-label")}</span><input autoFocus value={title} maxLength={160} onChange={(event) => setTitle(event.target.value)} /></label>
          {isArtwork && (
            <>
              <label><span>{t("library.editor.initial-branch-label")}</span><input value={branchTitle} maxLength={160} onChange={(event) => setBranchTitle(event.target.value)} /></label>
              <label>
                <span>{t("library.editor.work-file-label")}</span>
                <div className="path-control"><input value={sourcePath} onChange={(event) => setSourcePath(event.target.value)} placeholder={t("library.editor.choose-work-file-placeholder")} /><button className="secondary-button" type="button" onClick={chooseSource}>{t("common.action.browse")}</button></div>
              </label>
              {!sourcePath.trim() && <p className="editor-hint">{t("library.editor.no-work-file-hint")}</p>}
            </>
          )}
        </div>
        <footer>
          <button className="text-button" type="button" onClick={onClose}>{t("common.action.cancel")}</button>
          <button className="primary-button" type="submit" disabled={!valid || busy}>{busy && <LoaderCircle className="spin" aria-hidden="true" size={16} />}{state.mode === "rename" ? t("common.action.save") : t("common.action.create")}</button>
        </footer>
      </form>
    </div>
  );
}

export function TrashDialog({ entries, externalArtworks, busy, cleanupFailures, onClose, onRestore, onDelete, onEmpty, onRetryCleanup }: {
  entries: LibraryTrashEntry[];
  externalArtworks: TrashExternalArtwork[];
  busy: boolean;
  cleanupFailures: CleanupFailure[];
  onClose: () => void;
  onRestore: (entry: LibraryTrashEntry) => Promise<void>;
  onDelete: (entry: LibraryTrashEntry, cleanDataArtworkIds: string[]) => Promise<void>;
  onEmpty: (cleanDataArtworkIds: string[]) => Promise<void>;
  onRetryCleanup: () => Promise<void>;
}) {
  const t = useT();
  const locale = useLocale();
  const [pending, setPending] = useState<TrashConfirmTarget | null>(null);
  const [cleanSelection, setCleanSelection] = useState<Set<string>>(new Set());
  const [slideReady, setSlideReady] = useState(false);
  // 确认后弹窗要等父组件的 busy 回传才会禁用按钮；这段时间里的第二次点击
  // 不能再提交一遍删除。
  const runningRef = useRef(false);

  const begin = (target: TrashConfirmTarget) => {
    runningRef.current = false;
    setPending(target);
    setCleanSelection(new Set());
    setSlideReady(false);
  };
  const cancel = () => {
    setPending(null);
    setSlideReady(false);
  };
  const toggleClean = (artworkId: string) => {
    setCleanSelection((current) => {
      const next = new Set(current);
      if (next.has(artworkId)) next.delete(artworkId);
      else next.add(artworkId);
      return next;
    });
  };
  const cleanIds = [...cleanSelection];

  const runPending = async () => {
    if (runningRef.current) return;
    runningRef.current = true;
    const target = pending;
    const ids = cleanIds;
    cancel();
    if (!target) return;
    if (target.kind === "empty") await onEmpty(ids);
    else await onDelete(target.entry, ids);
  };

  /**
   * 有勾选列表时第一层是点击确认：勾了任何一项进清理数据的滑动确认，没勾则进只删除
   * 条目的滑动确认；没有勾选列表时确认框本身就是滑动确认，拖到底直接执行。
   */
  const advance = () => {
    const target = pending;
    if (!target) return;
    if (externalArtworksFor(target, externalArtworks).length === 0) void runPending();
    else setSlideReady(true);
  };

  const checkedBytes = externalArtworks
    .filter((artwork) => cleanSelection.has(artwork.artworkId))
    .reduce((sum, artwork) => sum + (artwork.managedBytes ?? 0), 0);
  const confirmView = pending
    ? slideReady
      ? cleanSelection.size > 0
        ? trashCleanupConfirmView(pending, cleanSelection.size, checkedBytes)
        : trashSlideDeleteConfirmView(pending)
      : trashConfirmView(pending, externalArtworksFor(pending, externalArtworks), cleanSelection, toggleClean, busy)
    : null;
  return (<>
    <div className="dialog-backdrop" role="presentation" onMouseDown={onClose}>
      <section className="trash-dialog" role="dialog" aria-modal="true" aria-labelledby="trash-title" onMouseDown={(event) => event.stopPropagation()}>
        <header>
          <div><h2 id="trash-title">{t("library.trash.title")}</h2><small>{t("library.trash.item-count", { count: entries.length })}</small></div>
          <button className="icon-button" type="button" title={t("common.action.close")} onClick={onClose}><X aria-hidden="true" size={18} /></button>
        </header>
        <div className="trash-list">
          {!entries.length && <div className="trash-empty"><Trash2 aria-hidden="true" size={24} /><span>{t("library.trash.empty")}</span></div>}
          {entries.map((entry) => (
            <article key={entry.id} className="trash-row">
              <div className="trash-kind">{entry.kind === "group" ? <FolderPlus aria-hidden="true" size={18} /> : <FileImage aria-hidden="true" size={18} />}</div>
              <div className="trash-copy">
                <strong>{entry.title}</strong>
                <span>{formatDateTime(entry.deletedMs, locale)} · {t("library.trash.artwork-count", { count: entry.artworkCount })}{entry.originalParentTitle ? t("library.trash.original-location", { title: entry.originalParentTitle }) : t("library.trash.original-location-root")}</span>
              </div>
              <button className="icon-button" type="button" title={t("library.trash.restore")} disabled={busy} onClick={() => void onRestore(entry)}><RotateCcw aria-hidden="true" size={16} /></button>
              <button className="icon-button danger-icon" type="button" title={t("library.trash.permanent-delete")} disabled={busy} onClick={() => begin({ kind: "entry", entry })}><Trash2 aria-hidden="true" size={16} /></button>
            </article>
          ))}
        </div>
        {cleanupFailures.length > 0 && <div className="cleanup-failure-banner" role="status"><span><strong>{t("library.trash.cleanup-failures", { count: cleanupFailures.length })}</strong><small>{cleanupFailures[0].path}</small></span><button className="secondary-button" type="button" disabled={busy} onClick={() => void onRetryCleanup()}><RotateCcw aria-hidden="true" size={15} />{t("library.trash.retry-cleanup")}</button></div>}
        <footer>
          <span>{t("library.trash.footer-hint")}</span>
          <button className="danger-button" type="button" disabled={busy || !entries.length} onClick={() => begin({ kind: "empty" })}><Trash2 aria-hidden="true" size={16} />{t("library.trash.empty-button")}</button>
        </footer>
      </section>
    </div>
    {confirmView && (
      <ConfirmDialog view={confirmView} busy={busy} onCancel={cancel} onConfirm={() => void (slideReady ? runPending() : advance())} />
    )}
  </>);
}

type TrashConfirmTarget =
  | { kind: "empty" }
  | { kind: "entry"; entry: LibraryTrashEntry };

/** 当前确认框里可勾选的外置作品：整次清空看全部，单个条目只看它自己包含的。 */
function externalArtworksFor(
  target: TrashConfirmTarget,
  artworks: TrashExternalArtwork[],
): TrashExternalArtwork[] {
  if (target.kind === "empty") return artworks;
  return artworks.filter((artwork) => artwork.trashRootId === target.entry.id);
}

function subjectFor(target: TrashConfirmTarget): string {
  if (target.kind === "empty") return t("library.trash.subject-all");
  return t("library.trash.subject-entry", { title: String(target.entry.title), count: String(target.entry.artworkCount) });
}

function trashConfirmView(
  target: TrashConfirmTarget,
  artworks: TrashExternalArtwork[],
  selection: Set<string>,
  onToggle: (artworkId: string) => void,
  busy: boolean,
): ConfirmView {
  const singleStep = artworks.length === 0;
  const empty = target.kind === "empty";
  return {
    icon: <Trash2 size={20} />,
    eyebrow: t("library.trash.confirm.eyebrow"),
    title: empty ? t("library.trash.confirm.empty-title") : t("library.trash.permanent-delete"),
    subject: subjectFor(target),
    description: artworks.length
      ? t("library.trash.confirm.description-with-external-lead")
        + t("library.trash.confirm.description-with-external-tail")
      : t("library.trash.confirm.description-in-repo-only"),
    detail: artworks.length
      ? t("library.trash.confirm.detail-with-external-lead")
        + t("library.trash.confirm.detail-with-external-tail")
      : t("library.trash.confirm.detail-in-repo-only"),
    action: singleStep
      ? (empty ? t("library.trash.confirm.slide-empty") : t("library.trash.confirm.slide-delete"))
      : (empty ? t("library.trash.confirm.action-empty") : t("library.trash.confirm.action-delete")),
    danger: true,
    emphasis: true,
    slideToConfirm: singleStep,
    content: artifactsChecklist(artworks, selection, onToggle, busy),
  };
}

function trashSlideDeleteConfirmView(target: TrashConfirmTarget): ConfirmView {
  const empty = target.kind === "empty";
  return {
    icon: <Trash2 size={20} />,
    eyebrow: t("library.trash.confirm.eyebrow"),
    title: empty ? t("library.trash.confirm.empty-title") : t("library.trash.permanent-delete"),
    subject: subjectFor(target),
    description: t("library.trash.confirm.description-in-repo-only"),
    detail: t("library.trash.confirm.detail-in-repo-only"),
    action: empty ? t("library.trash.confirm.slide-empty") : t("library.trash.confirm.slide-delete"),
    danger: true,
    emphasis: true,
    slideToConfirm: true,
  };
}

function trashCleanupConfirmView(
  target: TrashConfirmTarget,
  checkedCount: number,
  checkedBytes: number,
): ConfirmView {
  const size = formatBytes(checkedBytes);
  return {
    icon: <Trash2 size={20} />,
    eyebrow: t("library.trash.confirm.eyebrow"),
    title: target.kind === "empty" ? t("library.trash.confirm.action-empty-cleanup") : t("library.trash.confirm.action-delete-cleanup"),
    subject: t("library.trash.cleanup-subject", { checkedCount: String(checkedCount), size: String(size) }),
    description: target.kind === "empty"
      ? t("library.trash.cleanup-description-empty", { checkedCount: String(checkedCount), size: String(size) })
      : t("library.trash.cleanup-description-entry", { subject: String(subjectFor(target)), checkedCount: String(checkedCount), size: String(size) }),
    detail: t("library.trash.confirm.detail-cleanup"),
    action: t("library.trash.cleanup-slide-action", { checkedCount: String(checkedCount) }),
    danger: true,
    emphasis: true,
    slideToConfirm: true,
  };
}

function artifactsChecklist(
  artworks: TrashExternalArtwork[],
  selection: Set<string>,
  onToggle: (artworkId: string) => void,
  busy: boolean,
): ReactNode {
  if (artworks.length === 0) return null;
  return (
    <div className="trash-cleanup-list">
      <p>{t("library.trash.cleanup-checklist-title")}</p>
      {artworks.map((artwork) => (
        <label
          key={artwork.artworkId}
          className={`trash-cleanup-row${artwork.hasManagedData ? "" : " is-offline"}`}
        >
          <input
            type="checkbox"
            checked={selection.has(artwork.artworkId)}
            disabled={busy || !artwork.hasManagedData}
            onChange={() => onToggle(artwork.artworkId)}
          />
          <span className="trash-cleanup-copy">
            <strong>{artwork.title}</strong>
            <small title={artwork.storageRoot}>{artwork.storageRoot}</small>
          </span>
          <span className="trash-cleanup-size">
            {artwork.hasManagedData ? formatBytes(artwork.managedBytes ?? 0) : t("library.trash.no-cleanable-data")}
          </span>
        </label>
      ))}
    </div>
  );
}
