import { open } from "@tauri-apps/plugin-dialog";
import { FileImage, FolderPlus, LoaderCircle, RotateCcw, Trash2, X } from "lucide-react";
import { useRef, useState, type ReactNode } from "react";
import { ConfirmDialog } from "../../shared/ConfirmDialog";
import type { ConfirmView } from "../../shared/ConfirmDialog";
import type { CleanupFailure } from "../../shared/fileCleanup";
import { formatBytes } from "../../shared/format";
import type { LibraryNode, LibraryTrashEntry, TrashExternalArtwork } from "./types";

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
  const [title, setTitle] = useState(state.node?.title ?? "");
  const [branchTitle, setBranchTitle] = useState("主分支");
  const [sourcePath, setSourcePath] = useState("");
  const isArtwork = state.mode === "artwork";
  const heading = state.mode === "rename" ? "重命名" : isArtwork ? "新建 Artwork" : "新建分组";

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
          <button className="icon-button" type="button" title="关闭" onClick={onClose}><X aria-hidden="true" size={18} /></button>
        </header>
        <div className="editor-fields">
          <label><span>标题</span><input autoFocus value={title} maxLength={160} onChange={(event) => setTitle(event.target.value)} /></label>
          {isArtwork && (
            <>
              <label><span>初始分支标题</span><input value={branchTitle} maxLength={160} onChange={(event) => setBranchTitle(event.target.value)} /></label>
              <label>
                <span>工作文件（可选）</span>
                <div className="path-control"><input value={sourcePath} onChange={(event) => setSourcePath(event.target.value)} placeholder="选择现有作品文件" /><button className="secondary-button" type="button" onClick={chooseSource}>浏览</button></div>
              </label>
              {!sourcePath.trim() && <p className="editor-hint">未选择工作文件时，该分支的自动备份与主动提交不可用，但仍可使用素材板。</p>}
            </>
          )}
        </div>
        <footer>
          <button className="text-button" type="button" onClick={onClose}>取消</button>
          <button className="primary-button" type="submit" disabled={!valid || busy}>{busy && <LoaderCircle className="spin" aria-hidden="true" size={16} />}{state.mode === "rename" ? "保存" : "创建"}</button>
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
          <div><h2 id="trash-title">回收站</h2><small>{entries.length} 个项目</small></div>
          <button className="icon-button" type="button" title="关闭" onClick={onClose}><X aria-hidden="true" size={18} /></button>
        </header>
        <div className="trash-list">
          {!entries.length && <div className="trash-empty"><Trash2 aria-hidden="true" size={24} /><span>回收站为空</span></div>}
          {entries.map((entry) => (
            <article key={entry.id} className="trash-row">
              <div className="trash-kind">{entry.kind === "group" ? <FolderPlus aria-hidden="true" size={18} /> : <FileImage aria-hidden="true" size={18} />}</div>
              <div className="trash-copy">
                <strong>{entry.title}</strong>
                <span>{new Date(entry.deletedMs).toLocaleString()} · {entry.artworkCount} 个 Artwork{entry.originalParentTitle ? ` · 原位置：${entry.originalParentTitle}` : " · 原位置：根目录"}</span>
              </div>
              <button className="icon-button" type="button" title="恢复" disabled={busy} onClick={() => void onRestore(entry)}><RotateCcw aria-hidden="true" size={16} /></button>
              <button className="icon-button danger-icon" type="button" title="永久删除" disabled={busy} onClick={() => begin({ kind: "entry", entry })}><Trash2 aria-hidden="true" size={16} /></button>
            </article>
          ))}
        </div>
        {cleanupFailures.length > 0 && <div className="cleanup-failure-banner" role="status"><span><strong>{cleanupFailures.length} 个文件尚未清理</strong><small>{cleanupFailures[0].path}</small></span><button className="secondary-button" type="button" disabled={busy} onClick={() => void onRetryCleanup()}><RotateCcw aria-hidden="true" size={15} />重试清理</button></div>}
        <footer>
          <span>永久删除不会进入其他回收站；外置作品的文件夹默认保留。</span>
          <button className="danger-button" type="button" disabled={busy || !entries.length} onClick={() => begin({ kind: "empty" })}><Trash2 aria-hidden="true" size={16} />清空回收站</button>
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
  if (target.kind === "empty") return "回收站中的全部项目";
  return `“${target.entry.title}”及其中 ${target.entry.artworkCount} 个 Artwork`;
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
    eyebrow: "不可撤销",
    title: empty ? "清空回收站" : "永久删除",
    subject: subjectFor(target),
    description: artworks.length
      ? "库内作品会连同它在仓库里的全部数据一起删除；外置作品默认只从作品库移除，"
        + "文件夹和里面的文件原样保留，之后可以重新导入。"
      : "库内作品会连同它在仓库里的全部数据一起删除，无法恢复。",
    detail: artworks.length
      ? "勾选的作品会一并清理它文件夹里的作品数据（作品库、历史版本、成品、画板）。"
        + "其它文件不会被删除；文件夹变空时才会被移除。"
      : "删除后无法通过回收站或历史版本找回。",
    action: singleStep
      ? (empty ? "拖动到底清空回收站" : "拖动到底永久删除")
      : (empty ? "确认清空回收站" : "确认永久删除"),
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
    eyebrow: "不可撤销",
    title: empty ? "清空回收站" : "永久删除",
    subject: subjectFor(target),
    description: "库内作品会连同它在仓库里的全部数据一起删除，无法恢复。",
    detail: "删除后无法通过回收站或历史版本找回。",
    action: empty ? "拖动到底清空回收站" : "拖动到底永久删除",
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
    eyebrow: "不可撤销",
    title: target.kind === "empty" ? "清空并清理数据" : "永久删除并清理数据",
    subject: `${checkedCount} 个外置作品（作品数据约 ${size}）`,
    description: target.kind === "empty"
      ? `清空回收站，并清理 ${checkedCount} 个外置作品文件夹里的作品数据（约 ${size}）。`
      : `永久删除${subjectFor(target)}，并清理 ${checkedCount} 个外置作品文件夹里的作品数据（约 ${size}）。`,
    detail: "你自己的文件不会被删除；文件夹变空时才会被移除。没删掉的文件会留在待清理队列里，可以稍后重试。",
    action: `拖动到底确认清理 ${checkedCount} 个作品`,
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
      <p>外置作品（勾选后一并清理作品数据）</p>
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
            {artwork.hasManagedData ? formatBytes(artwork.managedBytes ?? 0) : "没有可清理的数据"}
          </span>
        </label>
      ))}
    </div>
  );
}
