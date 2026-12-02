import { getCurrentWindow } from "@tauri-apps/api/window";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { invokeCommand, invokeCommandWithBody } from "../../shared/tauri";
import type { PinBoardStrokeTool } from "./strokeGeometry";
import type { CanvasExportTile } from "./exportPolicy";
import type {
  PinBoardArrangeItem,
  PinBoardArrangeResult,
  PinBoardClipboardItem,
  PinBoardEditableItem,
  PinBoardMutationResult,
  PinBoardSummary,
  PinBoardTextAlign,
  PinBoardView,
  SavePinBoardResult,
} from "./types";

/**
 * 进度不再走 `Channel`：导入/导出与其它长命令一样经 `CommandContext`
 * 广播 `operationProgress`，由统一订阅 bridge 分发。`Channel` 只保留给
 * 未来确实需要传输大块载荷的通道。
 */
export const pinBoardApi = {
  listPinBoards: (artworkId: string) =>
    invokeCommand<PinBoardSummary[]>("list_pin_boards", { artworkId }),
  listPinBoardTrash: (artworkId: string) =>
    invokeCommand<PinBoardSummary[]>("list_pin_board_trash", { artworkId }),
  createPinBoard: (artworkId: string, name: string) =>
    invokeCommand<PinBoardSummary[]>("create_pin_board", { artworkId, name }),
  reorderPinBoards: (artworkId: string, boardIds: number[]) =>
    invokeCommand<PinBoardSummary[]>("reorder_pin_boards", { artworkId, boardIds }),
  renamePinBoard: (artworkId: string, boardId: number, name: string) =>
    invokeCommand<PinBoardSummary>("rename_pin_board", { artworkId, boardId, name }),
  trashPinBoard: (artworkId: string, boardId: number) =>
    invokeCommand<void>("trash_pin_board", { artworkId, boardId }),
  restorePinBoard: (artworkId: string, boardId: number) =>
    invokeCommand<PinBoardSummary>("restore_pin_board", { artworkId, boardId }),
  deletePinBoardPermanently: (artworkId: string, boardId: number) =>
    invokeCommand<{ cleanedCount: number; pendingCount: number }>(
      "delete_pin_board_permanently",
      { artworkId, boardId },
    ),
  emptyPinBoardTrash: (artworkId: string) =>
    invokeCommand<{ cleanedCount: number; pendingCount: number }>("empty_pin_board_trash", {
      artworkId,
    }),
  loadPinBoard: (artworkId: string, boardId: number) =>
    invokeCommand<PinBoardView>("load_pin_board", { artworkId, boardId }),
  savePinBoard: (
    artworkId: string,
    boardId: number,
    items: PinBoardEditableItem[],
    expectedRevision: string,
  ) => invokeCommand<SavePinBoardResult>("save_pin_board", {
    artworkId, boardId, items, expectedRevision,
  }),
  finalizePinBoard: (artworkId: string, boardId: number, expectedRevision: string) =>
    invokeCommand<SavePinBoardResult>("finalize_pin_board", {
      artworkId, boardId, expectedRevision,
    }),
  /**
   * 画板内粘贴：位图、文字与笔迹共一条命令、一次事务、一次 revision 推进。
   * 落位按「整组保持相对位置」处理，因此不需要阵列间距参数。
   */
  pastePinBoardItems: (
    artworkId: string,
    boardId: number,
    items: PinBoardClipboardItem[],
    centerX: number,
    centerY: number,
    expectedRevision: string,
  ) => invokeCommand<PinBoardMutationResult>("paste_pin_board_items", {
    artworkId, boardId, items, centerX, centerY, expectedRevision,
  }),
  importPinBoardImages: (
    artworkId: string,
    boardId: number,
    paths: string[],
    centerX: number,
    centerY: number,
    gapRatio: number,
    expectedRevision: string,
  ) => invokeCommand<PinBoardMutationResult>("import_pin_board_images", {
    artworkId, boardId, paths, centerX, centerY, gapRatio, expectedRevision,
  }),
  importPinBoardClipboardImage: (
    artworkId: string,
    boardId: number,
    bytes: number[],
    centerX: number,
    centerY: number,
    expectedRevision: string,
  ) => invokeCommand<PinBoardMutationResult>("import_pin_board_clipboard_image", {
    artworkId, boardId, bytes, centerX, centerY, expectedRevision,
  }),
  createPinBoardText: (
    artworkId: string,
    boardId: number,
    text: string,
    fontSize: number,
    color: string,
    align: PinBoardTextAlign,
    bold: boolean,
    italic: boolean,
    underline: boolean,
    measuredWidth: number,
    measuredHeight: number,
    centerX: number,
    centerY: number,
    expectedRevision: string,
  ) => invokeCommand<PinBoardMutationResult>("create_pin_board_text", {
    artworkId,
    boardId,
    text,
    fontSize,
    color,
    align,
    bold,
    italic,
    underline,
    measuredWidth,
    measuredHeight,
    centerX,
    centerY,
    expectedRevision,
  }),
  /**
   * 新增笔迹条目。`geometry` 是 `strokeGeometry.ts` 编码的 BLOB：`Uint8Array` 会被
   * IPC 序列化成数字数组（与剪贴板图片的 `bytes` 同一条通道），不必手工 `Array.from`。
   * 图层由原生端强制写成标注层，这里不传。
   */
  createPinBoardStroke: (
    artworkId: string,
    boardId: number,
    tool: PinBoardStrokeTool,
    color: string,
    strokeWidth: number,
    width: number,
    height: number,
    geometry: Uint8Array | number[],
    centerX: number,
    centerY: number,
    expectedRevision: string,
  ) => invokeCommand<PinBoardMutationResult>("create_pin_board_stroke", {
    artworkId,
    boardId,
    tool,
    color,
    strokeWidth,
    width,
    height,
    geometry,
    centerX,
    centerY,
    expectedRevision,
  }),
  /** 整板笔迹几何的二进制载荷，由 `parseStrokeBatch` 一次解析。 */
  readPinBoardStrokes: (artworkId: string, boardId: number) =>
    invokeCommand<Uint8Array>("read_pin_board_strokes", { artworkId, boardId }),
  exportPinBoardImages: (
    artworkId: string,
    boardId: number,
    itemIds: number[],
    outputDirectory: string,
  ) => invokeCommand<number>("export_pin_board_images", {
    artworkId, boardId, itemIds, outputDirectory,
  }),
  readPinBoardClipboardPaths: () => invokeCommand<string[]>("read_pin_board_clipboard_paths"),
  /**
   * 计算阵列排序后的位置。纯计算命令，不写数据库：结果由调用方交给
   * `commitMutation`，撤销栈与脏标记因此与其它几何操作一致。
   */
  arrangePinBoardImages: (items: PinBoardArrangeItem[], gapRatio: number) =>
    invokeCommand<PinBoardArrangeResult[]>("arrange_pin_board_images", { items, gapRatio }),
  readPinBoardImagePng: (artworkId: string, boardId: number, itemId: number) =>
    invokeCommand<Uint8Array>("read_pin_board_image_png", { artworkId, boardId, itemId }),
  readPinBoardTexture: (
    artworkId: string,
    boardId: number,
    itemId: number,
    maxDimension: number,
  ) => invokeCommand<Uint8Array>("read_pin_board_texture", {
    artworkId, boardId, itemId, maxDimension,
  }),
  /**
   * 整画布导出的四个命令共用一个单并发会话：`begin` 建临时文件与 PNG 头，`write` 逐块
   * 送原始 RGBA（坐标走 header），`finish` 写 IEND 并原子改名，`cancel` 丢弃会话。
   * 整段流程不写仓库，也不取仓库写租约。
   */
  beginPinBoardCanvasExport: (
    outputDirectory: string,
    fileName: string,
    width: number,
    height: number,
  ) => invokeCommand<void>("begin_pin_board_canvas_export", {
    outputDirectory, fileName, width, height,
  }),
  writePinBoardCanvasExportTile: (tile: CanvasExportTile, rgba: Uint8Array) =>
    invokeCommandWithBody<void>("write_pin_board_canvas_export_tile", rgba, {
      x: String(tile.x),
      y: String(tile.y),
      width: String(tile.width),
      height: String(tile.height),
    }),
  finishPinBoardCanvasExport: () =>
    invokeCommand<string>("finish_pin_board_canvas_export"),
  cancelPinBoardCanvasExport: () =>
    invokeCommand<void>("cancel_pin_board_canvas_export"),
  /**
   * 原生侧图片传输（导入/导出图片）的取消信号：原生循环在每条目边界检查，
   * 导入还会整笔回滚。整画布导出不用它（那条链路由渲染器逐块推进、自己检查取消）。
   */
  cancelPinBoardTransfer: () =>
    invokeCommand<void>("cancel_pin_board_transfer"),
};

/** 文件对话框与窗口状态属于模块的 Tauri 访问边界，组件通过 api.ts 间接调用。 */
export async function pickPinBoardImagePaths(): Promise<string[]> {
  const picked = await openDialog({
    multiple: true,
    directory: false,
    filters: [{ name: "图片", extensions: ["png", "jpg", "jpeg", "webp", "bmp", "gif", "tga", "dds"] }],
  });
  return picked === null ? [] : Array.isArray(picked) ? picked : [picked];
}

export async function pickPinBoardExportDirectory(): Promise<string | null> {
  const picked = await openDialog({ directory: true, multiple: false });
  return typeof picked === "string" ? picked : null;
}

export async function setPinBoardWindowFullscreen(enabled: boolean): Promise<void> {
  await getCurrentWindow().setFullscreen(enabled);
}

/** 原生窗口全屏状态属于窗口本身，页面重新加载后需要重新对齐。 */
export async function getPinBoardWindowFullscreen(): Promise<boolean> {
  return await getCurrentWindow().isFullscreen();
}
