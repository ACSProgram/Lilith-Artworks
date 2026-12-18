import {
  ClipboardCopy,
  ClipboardPaste,
  Copy,
  Download,
  FlipHorizontal2,
  FlipVertical2,
  Fullscreen,
  ImageDown,
  Layers3,
  LayoutGrid,
  LocateFixed,
  Minimize2,
  Trash2,
  Type,
  Upload,
} from "lucide-react";
import { type MessageKey, useT } from "../../shared/i18n/index";
import { ContextMenu, type ContextMenuItem } from "../../shared/ui/ContextMenu";
import type { PinBoardContextMenuRequest, PinBoardRenderer } from "./renderer";

/** 图层菜单在选中含笔迹时的置灰说明：笔迹固定在标注层，原生端保存时也会强制写 3。 */
const STROKE_LAYER_LOCKED_TITLE: MessageKey = "pin-board.context.stroke-layer-locked";

export interface PinBoardContextMenuProps {
  request: PinBoardContextMenuRequest;
  renderer: PinBoardRenderer;
  fullscreen: boolean;
  canPaste: boolean;
  onCopy: () => void;
  onCopyClipboard: () => void;
  onPaste: () => void;
  onImport: () => void;
  onAddText: () => void;
  onExport: () => void;
  onExportCanvas: () => void;
  onDelete: () => void;
  onToggleFullscreen: () => void;
  onClose: () => void;
}

/** 画布右键菜单：条目操作、图层与空白处的画板级入口。 */
export function PinBoardContextMenu({
  request,
  renderer,
  fullscreen,
  canPaste,
  onCopy,
  onCopyClipboard,
  onPaste,
  onImport,
  onAddText,
  onExport,
  onExportCanvas,
  onDelete,
  onToggleFullscreen,
  onClose,
}: PinBoardContextMenuProps) {
  const t = useT();
  const items: ContextMenuItem[] = request.targetImage
    ? [
        ...(request.singleTextSelected
          ? [
            {
              key: "edit-text",
              label: t("pin-board.context.edit-text"),
              icon: <Type size={16} />,
              onClick: () => renderer.beginTextEdit(),
            },
            { key: "sep-edit-text", divider: true },
          ]
          : []),
        { key: "copy-board", label: t("pin-board.context.copy-board"), icon: <Copy size={16} />, onClick: onCopy },
        // 单条导出与系统剪贴板复制只认位图：选中文字或笔迹时两项一起置灰。
        { key: "copy-clipboard", label: t("pin-board.context.copy-image"), icon: <ClipboardCopy size={16} />, disabled: request.selectedCount !== 1 || request.exportableCount === 0, disabledTitle: t("pin-board.context.copy-image-disabled"), onClick: onCopyClipboard },
        { key: "export", label: t("pin-board.context.export-image"), icon: <Download size={16} />, disabled: request.exportableCount === 0, disabledTitle: t("pin-board.context.export-disabled"), onClick: onExport },
        { key: "sep-flip", divider: true },
        { key: "flip-h", label: t("pin-board.context.flip-h"), icon: <FlipHorizontal2 size={16} />, onClick: () => renderer.flipSelected(true) },
        { key: "flip-v", label: t("pin-board.context.flip-v"), icon: <FlipVertical2 size={16} />, onClick: () => renderer.flipSelected(false) },
        { key: "arrange", label: t("pin-board.context.arrange"), icon: <LayoutGrid size={16} />, disabled: !request.canEditSelection || request.arrangeableCount < 2, disabledTitle: t("pin-board.context.arrange-disabled"), onClick: () => renderer.enterArrangeEdit() },
        { key: "sep-layer", divider: true },
        { key: "layer-label", heading: true, label: t("pin-board.layers.layers"), icon: <Layers3 size={15} /> },
        { key: "layer-top", label: t("pin-board.layers.top"), icon: <span className="pin-board-layer-swatch top" />, disabled: request.selectionHasStroke, disabledTitle: t(STROKE_LAYER_LOCKED_TITLE), onClick: () => renderer.setSelectedLayer(2) },
        { key: "layer-middle", label: t("pin-board.layers.middle"), icon: <span className="pin-board-layer-swatch middle" />, disabled: request.selectionHasStroke, disabledTitle: t(STROKE_LAYER_LOCKED_TITLE), onClick: () => renderer.setSelectedLayer(1) },
        { key: "layer-bottom", label: t("pin-board.layers.bottom"), icon: <span className="pin-board-layer-swatch bottom" />, disabled: request.selectionHasStroke, disabledTitle: t(STROKE_LAYER_LOCKED_TITLE), onClick: () => renderer.setSelectedLayer(0) },
        { key: "sep-delete", divider: true },
        { key: "delete", label: t("pin-board.context.delete-image"), icon: <Trash2 size={16} />, danger: true, onClick: onDelete },
      ]
    : [
        { key: "paste", label: t("pin-board.context.paste"), icon: <ClipboardPaste size={16} />, disabled: !request.canEditBoard || !canPaste, onClick: onPaste },
        { key: "import", label: t("pin-board.context.import-image"), icon: <Upload size={16} />, disabled: !request.canEditBoard, onClick: onImport },
        { key: "text", label: t("pin-board.context.add-text"), icon: <Type size={16} />, disabled: !request.canEditBoard, onClick: onAddText },
        { key: "export-canvas", label: t("pin-board.context.export-canvas"), icon: <ImageDown size={16} />, disabled: !request.canEditBoard, disabledTitle: t("pin-board.context.locked-export"), onClick: onExportCanvas },
        { key: "sep-view", divider: true },
        { key: "reset-view", label: t("pin-board.context.reset-view"), icon: <LocateFixed size={16} />, onClick: () => renderer.resetViewport() },
        {
          key: "fullscreen",
          label: fullscreen ? t("pin-board.common.exit-fullscreen") : t("pin-board.common.enter-fullscreen"),
          icon: fullscreen ? <Minimize2 size={16} /> : <Fullscreen size={16} />,
          onClick: onToggleFullscreen,
        },
      ];

  return (
    <ContextMenu
      x={request.clientX}
      y={request.clientY}
      maxHeight={480}
      items={items}
      onClose={onClose}
    />
  );
}
