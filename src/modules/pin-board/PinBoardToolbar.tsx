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
import { useT } from "../../shared/i18n/index";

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
  const t = useT();
  const repositoryWriteGuard = useWriteGuard({ artworkId, action: t("pin-board.action") });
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
        title={sidebar ? t("pin-board.toolbar.sidebar-hide") : t("pin-board.toolbar.sidebar-show")}
      >
        {sidebar ? <PanelLeftClose size={18} /> : <PanelLeftOpen size={18} />}
      </button>
      <div className="pin-board-title">
        <strong>{title}</strong>
        <span>
          {view
            ? t("pin-board.toolbar.item-count", { count: renderer ? interaction.itemCount : view.items.filter((image) => !image.deleted).length }) + (view.missingTextures ? t("pin-board.toolbar.missing-suffix", { count: view.missingTextures }) : "")
            : t("pin-board.toolbar.select-board")}
        </span>
      </div>
      <div className="pin-board-actions" aria-label={t("pin-board.toolbar.tools")}>
        <button className="icon-button" disabled={!renderer || !interaction.canUndo || editingBlocked} onClick={() => run(() => renderer?.undo())} title={t("pin-board.toolbar.undo")} aria-label={t("pin-board.toolbar.undo")}><Undo2 size={17} /></button>
        <button className="icon-button" disabled={!renderer || !interaction.canRedo || editingBlocked} onClick={() => run(() => renderer?.redo())} title={t("pin-board.toolbar.redo")} aria-label={t("pin-board.toolbar.redo")}><Redo2 size={17} /></button>
        <span className="pin-board-divider" />
        <button className="icon-button" disabled={!renderer || interaction.exporting} onClick={() => run(() => renderer?.zoomOut())} title={t("pin-board.toolbar.zoom-out")} aria-label={t("pin-board.toolbar.zoom-out")}><ZoomOut size={17} /></button>
        <span className="pin-board-zoom">{interaction.zoomPercent}%</span>
        <button className="icon-button" disabled={!renderer || interaction.exporting} onClick={() => run(() => renderer?.zoomIn())} title={t("pin-board.toolbar.zoom-in")} aria-label={t("pin-board.toolbar.zoom-in")}><ZoomIn size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.exporting} onClick={() => run(() => renderer?.resetViewport())} title={t("pin-board.context.reset-view")} aria-label={t("pin-board.context.reset-view")}><LocateFixed size={17} /></button>
        <button
          className={`icon-button${drawbarVisible ? " active" : ""}`}
          disabled={!renderer || !view || interaction.exporting || arranging}
          onClick={onToggleDrawbar}
          title={actionTitle(
            drawbarVisible ? t("pin-board.toolbar.hide-drawbar") : t("pin-board.toolbar.show-drawbar"),
            PIN_BOARD_DRAWBAR_SHORTCUT,
          )}
          aria-label={drawbarVisible ? t("pin-board.toolbar.hide-drawbar") : t("pin-board.toolbar.show-drawbar")}
          aria-pressed={drawbarVisible}
        ><PenTool size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.selectedCount === 0 || editingBlocked} onClick={() => run(() => renderer?.flipSelected(true))} title={t("pin-board.context.flip-h")} aria-label={t("pin-board.context.flip-h")}><FlipHorizontal2 size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.selectedCount === 0 || editingBlocked} onClick={() => run(() => renderer?.flipSelected(false))} title={t("pin-board.context.flip-v")} aria-label={t("pin-board.context.flip-v")}><FlipVertical2 size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.arrangeableCount < 2 || editingBlocked} onClick={() => run(() => renderer?.enterArrangeEdit())} title={t("pin-board.context.arrange")} aria-label={t("pin-board.context.arrange")}><LayoutGrid size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.selectedCount === 0 || editingBlocked} onClick={onCopy} title={t("pin-board.context.copy-board")} aria-label={t("pin-board.context.copy-board")}><Copy size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.selectedCount !== 1 || interaction.exportableCount === 0 || editingBlocked} onClick={onCopyClipboard} title={t("pin-board.context.copy-image")} aria-label={t("pin-board.context.copy-image")}><ClipboardCopy size={17} /></button>
        <button className="icon-button" disabled={!renderer || clipboardCount === 0 || editingBlocked} onClick={onPaste} title={repositoryWriteGuard.title ?? t("pin-board.context.paste")} aria-label={t("pin-board.context.paste")}><ClipboardPaste size={17} /></button>
        <button className="icon-button" disabled={!renderer || editingBlocked || transferBusy} onClick={onImport} title={t("pin-board.context.import-image")} aria-label={t("pin-board.context.import-image")}><Upload size={17} /></button>
        <button
          className={`icon-button${interaction.placingText ? " active" : ""}`}
          disabled={!renderer || (!interaction.placingText && (editingBlocked || transferBusy))}
          onClick={onAddText}
          title={interaction.placingText ? t("pin-board.toolbar.cancel-text-hint") : t("pin-board.context.add-text")}
          aria-label={interaction.placingText ? t("pin-board.toolbar.cancel-text") : t("pin-board.context.add-text")}
          aria-pressed={interaction.placingText}
        ><Type size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.exportableCount === 0 || editingBlocked || transferBusy} onClick={onExport} title={t("pin-board.context.export-image")} aria-label={t("pin-board.context.export-image")}><Download size={17} /></button>
        <button className="icon-button" disabled={!renderer || interaction.itemCount === 0 || editingBlocked || transferBusy} onClick={onExportCanvas} title={t("pin-board.toolbar.export-canvas")} aria-label={t("pin-board.toolbar.export-canvas")}><ImageDown size={17} /></button>
        <button className={`icon-button${interaction.locked ? " active" : ""}`} disabled={!renderer || interaction.exporting || interaction.transferLocked || arranging} onClick={onToggleLock} title={actionTitle(interaction.locked ? t("pin-board.toolbar.unlock") : t("pin-board.toolbar.lock"), settings.lockShortcut)} aria-label={interaction.locked ? t("pin-board.toolbar.unlock") : t("pin-board.toolbar.lock")}>{interaction.locked ? <Lock size={17} /> : <Unlock size={17} />}</button>
        <button className={`icon-button${fullscreen ? " active" : ""}`} disabled={!renderer} onClick={onToggleFullscreen} title={actionTitle(fullscreen ? t("pin-board.common.exit-fullscreen") : t("pin-board.common.enter-fullscreen"), settings.fullscreenShortcut)} aria-label={fullscreen ? t("pin-board.common.exit-fullscreen") : t("pin-board.common.enter-fullscreen")}>{fullscreen ? <Minimize2 size={17} /> : <Fullscreen size={17} />}</button>
        <button className="icon-button" disabled={!renderer || !canSave || interaction.saving || repositoryWriteGuard.disabled} onClick={onSave} title={repositoryWriteGuard.title ?? t("pin-board.toolbar.save")} aria-label={t("pin-board.toolbar.save")}><Save size={17} /></button>
      </div>
    </header>
  );
}
