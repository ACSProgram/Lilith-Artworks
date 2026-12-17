import {
  ClipboardCopy,
  ClipboardPaste,
  Copy,
  Download,
  FlipHorizontal2,
  FlipVertical2,
  Fullscreen,
  ImageDown,
  LayoutGrid,
  LocateFixed,
  Lock,
  Minimize2,
  PanelLeftClose,
  PanelLeftOpen,
  PenTool,
  Redo2,
  Save,
  Type,
  Undo2,
  Unlock,
  Upload,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import type { PinBoardRenderer, PinBoardInteractionState } from "./renderer";
import { PIN_BOARD_DRAWBAR_SHORTCUT } from "./strokeDrawing";
import type { PinBoardModuleSettings, PinBoardView } from "./types";
import { useWriteGuard } from "../../shared/repositoryWriteState";

function actionTitle(action: string, shortcut: string): string {
  const hint = shortcut.replace("CommandOrControl", "Ctrl").replaceAll("+", " + ");
  return hint ? `${action} (${hint})` : action;
}

export interface PinBoardToolbarProps {
  artworkId: string;
  sidebar: boolean;
  title: string;
  view: PinBoardView | null;
  renderer: PinBoardRenderer | null;
  interaction: PinBoardInteractionState;
  clipboardCount: number;
  /** 导入/导出/整画布导出进行中：这些入口都要等传输结束。 */
  transferBusy: boolean;
  fullscreen: boolean;
  /** 标注工具条当前是否显示（与快捷键 T 共用一份状态）。 */
  drawbarVisible: boolean;
  settings: PinBoardModuleSettings;
  /** 执行一次画板操作并同步交互状态（与渲染器直接改状态的两步合成一步）。 */
  run: (action: () => void) => void;
  onToggleSidebar: () => void;
  onToggleDrawbar: () => void;
  onCopy: () => void;
  onCopyClipboard: () => void;
  onPaste: () => void;
  onImport: () => void;
  onAddText: () => void;
  onExport: () => void;
  onExportCanvas: () => void;
  onToggleLock: () => void;
  onToggleFullscreen: () => void;
  onSave: () => void;
}

/** 主工具栏：视图、变换、条目操作与画板级动作按动组分块。 */
export function PinBoardToolbar({
  artworkId,
  sidebar,
  title,
  view,
  renderer,
  interaction,
  clipboardCount,
  transferBusy,
  fullscreen,
  drawbarVisible,
  settings,
  run,
  onToggleSidebar,
  onToggleDrawbar,
  onCopy,
  onCopyClipboard,
  onPaste,
  onImport,
  onAddText,
  onExport,
  onExportCanvas,
  onToggleLock,
  onToggleFullscreen,
  onSave,
}: PinBoardToolbarProps) {
  const repositoryWriteGuard = useWriteGuard({ artworkId, action: "素材板操作" });
  const arranging = Boolean(interaction.arrangeEditing);
  /**
   * 编辑入口的统一禁用条件：锁定、整画布导出、导入写入、文字就地编辑与阵列排序编辑期间
   * 都不允许改动画板。导出渲染的是「点下那一刻的画面」，导入则正持着原生的写事务。
   */
  const editingBlocked = interaction.locked
    || interaction.exporting
    || interaction.transferLocked
    || Boolean(interaction.textEditing)
    || arranging
    || repositoryWriteGuard.disabled;
  /**
   * 保存按钮在文字编辑期间仍然可点：按下会先提交草稿（编辑框外部按下即提交），
   * 这次点击随后保存刚提交的内容。此时 `dirty` 还是提交前的值，因此不能只看它。
   */
  const canSave = (interaction.dirty || Boolean(interaction.textEditing)) && !arranging;
  return (
    <header className="pin-board-toolbar">
      <button
        className="icon-button"
        onClick={onToggleSidebar}
        title={sidebar ? "收起画板列表" : "展开画板列表"}
      >
        {sidebar ? <PanelLeftClose size={18} /> : <PanelLeftOpen size={18} />}
      </button>
      <div className="pin-board-title">
        <strong>{title}</strong>
        <span>
          {view
            ? `${renderer ? interaction.itemCount : view.items.filter((image) => !image.deleted).length} 个条目${view.missingTextures ? `，其中 ${view.missingTextures} 个位图缺失` : ""}`
            : "选择画板"}
        </span>
      </div>
      <div className="pin-board-actions" aria-label="画板工具">
        <button className="icon-button" disabled={!renderer || !interaction.canUndo || editingBlocked} onClick={() => run(() => renderer?.undo())} title="撤销" aria-label="撤销"><Undo2 size={17} /></button>
        <button className="icon-button" disabled={!renderer || !interaction.canRedo || editingBlocked} onClick={() => run(() => renderer?.redo())} title="恢复" aria-label="恢复"><Redo2 size={17} /></button>
        <span className="pin-board-divider" />
        <button className="icon-button" disabled={!renderer || interaction.exporting} onClick={() => run(() => renderer?.zoomOut())} title="缩小视图" aria-label="缩小视图"><ZoomOut size={17} /></button>
        <span className="pin-board-zoom">{interaction.zoomPercent}%</span>
        <button className="icon-button" disabled={!renderer || interaction.exporting} onClick={() => run(() => renderer?.zoomIn())} title="放大视图" aria-label="放大视图"><ZoomIn size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.exporting} onClick={() => run(() => renderer?.resetViewport())} title="重置视图" aria-label="重置视图"><LocateFixed size={17} /></button>
        <button
          className={`icon-button${drawbarVisible ? " active" : ""}`}
          disabled={!renderer || !view || interaction.exporting || arranging}
          onClick={onToggleDrawbar}
          title={actionTitle(
            drawbarVisible ? "隐藏标注工具条" : "显示标注工具条",
            PIN_BOARD_DRAWBAR_SHORTCUT,
          )}
          aria-label={drawbarVisible ? "隐藏标注工具条" : "显示标注工具条"}
          aria-pressed={drawbarVisible}
        ><PenTool size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.selectedCount === 0 || editingBlocked} onClick={() => run(() => renderer?.flipSelected(true))} title="水平翻转" aria-label="水平翻转"><FlipHorizontal2 size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.selectedCount === 0 || editingBlocked} onClick={() => run(() => renderer?.flipSelected(false))} title="垂直翻转" aria-label="垂直翻转"><FlipVertical2 size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.arrangeableCount < 2 || editingBlocked} onClick={() => run(() => renderer?.enterArrangeEdit())} title="阵列排序" aria-label="阵列排序"><LayoutGrid size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.selectedCount === 0 || editingBlocked} onClick={onCopy} title="复制画板条目" aria-label="复制画板条目"><Copy size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.selectedCount !== 1 || interaction.exportableCount === 0 || editingBlocked} onClick={onCopyClipboard} title="复制图片到剪贴板" aria-label="复制图片到剪贴板"><ClipboardCopy size={17} /></button>
        <button className="icon-button" disabled={!renderer || clipboardCount === 0 || editingBlocked} onClick={onPaste} title={repositoryWriteGuard.title ?? "粘贴画板条目"} aria-label="粘贴画板条目"><ClipboardPaste size={17} /></button>
        <button className="icon-button" disabled={!renderer || editingBlocked || transferBusy} onClick={onImport} title="导入图片" aria-label="导入图片"><Upload size={17} /></button>
        <button
          className={`icon-button${interaction.placingText ? " active" : ""}`}
          disabled={!renderer || (!interaction.placingText && (editingBlocked || transferBusy))}
          onClick={onAddText}
          title={interaction.placingText ? "取消添加文字（右键或 Esc）" : "添加文字"}
          aria-label={interaction.placingText ? "取消添加文字" : "添加文字"}
          aria-pressed={interaction.placingText}
        ><Type size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.exportableCount === 0 || editingBlocked || transferBusy} onClick={onExport} title="导出图片" aria-label="导出图片"><Download size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.itemCount === 0 || editingBlocked || transferBusy} onClick={onExportCanvas} title="导出画布 PNG" aria-label="导出画布 PNG"><ImageDown size={17} /></button>
        <button className={`icon-button${interaction.locked ? " active" : ""}`} disabled={!renderer || interaction.exporting || interaction.transferLocked || arranging} onClick={onToggleLock} title={actionTitle(interaction.locked ? "解锁画板" : "锁定画板", settings.lockShortcut)} aria-label={interaction.locked ? "解锁画板" : "锁定画板"}>{interaction.locked ? <Lock size={17} /> : <Unlock size={17} />}</button>
        <button className={`icon-button${fullscreen ? " active" : ""}`} disabled={!renderer} onClick={onToggleFullscreen} title={actionTitle(fullscreen ? "退出全屏" : "全屏显示", settings.fullscreenShortcut)} aria-label={fullscreen ? "退出全屏" : "全屏显示"}>{fullscreen ? <Minimize2 size={17} /> : <Fullscreen size={17} />}</button>
        <button className="icon-button" disabled={!renderer || !canSave || interaction.saving || repositoryWriteGuard.disabled} onClick={onSave} title={repositoryWriteGuard.title ?? "保存画板"} aria-label="保存画板"><Save size={17} /></button>
      </div>
    </header>
  );
}
