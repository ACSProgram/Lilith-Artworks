/**
 * 素材板的传输类操作：导入（选择器 / 剪贴板 / 拖入）、导出图片、整画布导出、新建文字
 * 与笔迹落库队列的共同样板。
 *
 * busy 标记、进度状态、取消标记与「先保存再改」的 `replaceAfterImageMutation` 链都在
 * 这里收口，控制器只负责画板列表、选择与生命周期。渲染器、当前画板与状态设置器由
 * 调用方显式注入，不反向读取控制器的内部状态。
 */

import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from "react";
import { errorMessage } from "../../shared/errors";
import { translateUiText, t } from "../../shared/i18n/index";
import { useRuntimeSubscription } from "../../shared/useRuntimeSubscription";
import {
  pinBoardApi,
  pickPinBoardExportDirectory,
  pickPinBoardImagePaths,
} from "./api";
import type { CanvasExportPlan } from "./exportPolicy";
import { recordBoardRevision } from "./pendingSettle";
import {
  DEFAULT_PIN_BOARD_INTERACTION,
  type PinBoardRenderer,
  type PinBoardInteractionState,
} from "./renderer";
import { strokeToolId, type StrokeCommitRequest } from "./strokeDrawing";
import type { PinBoardNewTextRequest } from "./textEditing";
import type {
  PinBoardMutationResult,
  PinBoardTransferProgress,
} from "./types";

const IMAGE_PATH_PATTERN = /\.(?:png|jpe?g|webp|bmp|gif|tga|dds)$/i;

/**
 * 拖入导入走「原始字节解码」路径（`import_pin_board_clipboard_image`），只能接受
 * 可被内容嗅探识别的位图格式；DDS/TGA 需要文件路径，仍通过「导入图片」选择器处理。
 */
const DROP_IMAGE_PATTERN = /\.(?:png|jpe?g|webp|bmp|gif)$/i;

async function clipboardImageBytes(): Promise<number[] | null> {
  if (!navigator.clipboard?.read) return null;
  try {
    const items = await navigator.clipboard.read();
    for (const item of items) {
      const imageType = ["image/png", "image/jpeg", "image/webp", "image/bmp", "image/gif"]
        .find((type) => item.types.includes(type));
      if (!imageType) continue;
      const blob = await item.getType(imageType);
      return Array.from(new Uint8Array(await blob.arrayBuffer()));
    }
  } catch {
    // Clipboard access may be unavailable; import falls back to paths and the dialog.
  }
  return null;
}

export interface PinBoardTransfersOptions {
  active: boolean;
  artworkId: string;
  rendererRef: MutableRefObject<PinBoardRenderer | null>;
  selected: number | null;
  /** 排队中的笔迹提交按入队时的画板写，切走之后不再动旧画板。 */
  selectedBoardRef: MutableRefObject<number | null>;
  arrangementGapRatio: number;
  /** 整画布导出的建议上限（取素材板设置的纹理缓存等级）。 */
  canvasExportLimit: number;
  setStatus: (message: string | null) => void;
  setInteraction: Dispatch<SetStateAction<PinBoardInteractionState>>;
}

export interface PinBoardTransfers {
  transferProgress: PinBoardTransferProgress | null;
  /** 是否有传输在跑：画板排序之类的入口要据此让路。 */
  isTransferBusy: () => boolean;
  replaceAfterImageMutation: (
    targetBoardId: number,
    action: (renderer: PinBoardRenderer, revision: string) => Promise<PinBoardMutationResult>,
    success: (count: number) => string,
  ) => Promise<PinBoardMutationResult | null>;
  importImages: () => Promise<void>;
  importDroppedFiles: (files: FileList, clientX: number, clientY: number) => Promise<void>;
  /** 新建文字：成功返回 null，失败返回要显示在编辑框上的原因。 */
  createText: (request: PinBoardNewTextRequest) => Promise<string | null>;
  commitStroke: (request: StrokeCommitRequest) => void;
  exportImages: () => Promise<void>;
  cancelTransfer: () => void;
  exportCanvas: (request: {
    directory: string;
    fileName: string;
    scale: number;
    margin: number;
  }) => Promise<void>;
  canvasExportPlan: (scale: number, margin: number) => CanvasExportPlan | null;
  canvasExportAutoScale: (margin: number) => number;
}

export function usePinBoardTransfers({
  active,
  artworkId,
  rendererRef,
  selected,
  selectedBoardRef,
  arrangementGapRatio,
  canvasExportLimit,
  setStatus,
  setInteraction,
}: PinBoardTransfersOptions): PinBoardTransfers {
  const [transferProgress, setTransferProgress] = useState<PinBoardTransferProgress | null>(null);
  const transferBusyRef = useRef(false);
  /**
   * 传输的取消标记：导入/导出图片由原生循环检查，整画布导出由渲染器逐块检查。
   * 一次只跑一个传输，因此一个布尔就够，每次传输开始时复位。
   */
  const transferCancelRef = useRef(false);
  /** 当前传输的 operation id：首个进度事件到达后锁定，其它操作的进度直接丢弃。 */
  const transferOperationId = useRef<string | null>(null);
  const previousArtworkId = useRef(artworkId);
  /** 笔迹创建的串行队列：两笔并发落库会撞上同一个 revision。 */
  const strokeQueueRef = useRef<Promise<void>>(Promise.resolve());

  /**
   * 离开工作区（切标签页、切作品）视为「用户离开该画板」：中止在途的传输，
   * 由渲染器在下一块之前停下并丢弃临时文件。
   */
  useEffect(() => {
    if (!active) transferCancelRef.current = true;
  }, [active]);

  useEffect(() => {
    if (previousArtworkId.current === artworkId) return;
    previousArtworkId.current = artworkId;
    transferCancelRef.current = true;
    setTransferProgress(null);
    void pinBoardApi.cancelPinBoardTransfer().catch(() => undefined);
  }, [artworkId]);

  // 导入/导出经 `CommandContext` 广播进度；只在本模块确实有传输时消费。
  // 首个进度事件锁定 operation id，避免并发/迟到的其它操作覆盖当前进度。
  useRuntimeSubscription((event) => {
    if (!transferBusyRef.current || event.domain !== "pinBoard") return;
    if (event.type !== "operationProgress") return;
    if (transferOperationId.current === null && event.operationId) {
      transferOperationId.current = event.operationId;
    }
    if (transferOperationId.current
      && event.operationId
      && event.operationId !== transferOperationId.current) {
      return;
    }
    setTransferProgress((current) => ({
      label: translateUiText(event.phaseText) || event.phase || t("pin-board.transfer.processing"),
      current: event.current ?? 0,
      total: event.total ?? 0,
      // 可取消性由发起方决定，原生进度事件只更新数字。
      cancellable: current?.cancellable ?? false,
    }));
  });

  const isTransferBusy = useCallback(() => transferBusyRef.current, []);

  /**
   * 「先保存再改」的写命令样板：保存未落地的改动，执行命令，再把结果接进渲染器。
   *
   * 结果是否仍然适用按内容基线判定，不用读取代次：代次回答的是「这是不是最新一次读」，
   * 切画板会让它失效，可命令其实已经成功落库。这里比对 boardId 与 revision——渲染器
   * 还停在同一块画板、基线也没被推进时才接结果；否则只把去向写进状态栏，不动当前画布
   * （`applyMutationResult` 是无去重的插入，重放会把条目加两遍）。
   *
   * 结果被跳过不等于写入没发生：命令成功后第一件事是推进 revision 账本，再决定要不要
   * 把结果贴回画布。漏记这一步的代价见下面的 `recordBoardRevision` 注释。
   *
   * 目标画板由调用方显式传入，不能从渲染器现取：命令写的是调用方发起时那块画板，而
   * 基线（boardId 与 revision）必须与它来自同一块。若读取剪贴板、选文件期间用户切了
   * 画板，现取就会拿新画板的 revision 去写旧画板，后端只会回「画板已被其他窗口修改」。
   *
   * 基线必须在**保存之后**取：原生保存每次都会推进 revision（`bump_revision`），
   * 渲染器的 `save()` 成功后也会把 `boardRevision` 更新成新值。先记再存的话，只要有
   * 任何未保存编辑，保存一成功基线就被自己作废，命令根本发不出去。
   *
   * 这里也不推进读取代次：代次是「只让最后一次读生效」的守卫，写命令借它会误伤——用户
   * 在命令发出前点了另一块画板，那次切换还在飞，代次一推进就被判成过期、静默丢弃。切换
   * 本身没有害处：它落地后 `currentBoardId` 变了，下面的比对会把结果留在原画板。
   */
  const replaceAfterImageMutation = useCallback(async (
    targetBoardId: number,
    action: (renderer: PinBoardRenderer, revision: string) => Promise<PinBoardMutationResult>,
    success: (count: number) => string,
  ): Promise<PinBoardMutationResult | null> => {
    const current = rendererRef.current;
    if (!current
      || current.userLocked
      || current.interactionState.textEditing) return null;
    // 命令发出前画板已经换了一块：目标与基线会分叉，直接不发。
    if (current.currentBoardId !== targetBoardId) {
      setStatus(t("pin-board.transfer.board-changed-skip"));
      return null;
    }
    // 粘贴/导入会改变画板内容：先退出文字放置模式，避免下一次点击意外落成新文字。
    current.cancelTextPlacement();
    if (!await current.save()) return null;
    // 保存期间切走了画板：命令已经无从下手，也不再碰画布。这里必须说话——静默返回
    // 会让用户以为操作生效了。
    if (current.currentBoardId !== targetBoardId) {
      setStatus(t("pin-board.transfer.board-changed-skip"));
      return null;
    }
    const revision = current.boardRevision;
    try {
      const result = await action(current, revision);
      // 命令已经落库，revision 账本必须无条件推进——无论结果还要不要贴回画布。账本是
      // 「该画板最新 revision」的唯一来源，装载时优先取它（`resolveBoardRevision`），
      // 而且 revision 是哈希、无法比较新旧，漏记一次就再也追不回来：下次打开这块画板
      // 会拿着旧 revision 去写，被判「画板已被其他窗口修改」，直到进程重启。
      recordBoardRevision(targetBoardId, result.view.revision);
      if (current.currentBoardId !== targetBoardId) {
        setStatus(t("pin-board.transfer.result-other-board", { message: String(success(result.itemIds.length)) }));
        return result;
      }
      // 命令期间基线又被推进：画板重新装载过，视图里已经含这次的结果，不能再插一遍。
      if (current.boardRevision !== revision) return result;
      current.applyMutationResult(result.view, result.itemIds);
      setInteraction(current.interactionState);
      setStatus(success(result.itemIds.length));
      return result;
    } catch (error) {
      // 失败与「用户此刻在看哪块画板」无关：命令真的没写进去，必须让人看见。
      setStatus(errorMessage(error));
      return null;
    }
  }, [rendererRef, setInteraction, setStatus]);

  const importImages = useCallback(async () => {
    const current = rendererRef.current;
    if (!current || current.userLocked || selected === null || transferBusyRef.current) return;
    transferBusyRef.current = true;
    transferOperationId.current = null;
    transferCancelRef.current = false;
    try {
      // 只读必须早于等待笔迹队列：等待期间画布若还能编辑，用户新画的一笔会排到队列
      // 尾巴之后——这次等待收不到它，它却会和导入的长写事务撞上同一个 revision。
      // 导入在原生侧是一次长写事务，期间画板只读，自动保存与切走时的快照因此都不会
      // 拿着导入前的 revision 去写。
      current.setTransferLocked(true);
      // 排队中的笔迹先落库：导入一旦开始，它们就只能撞 revision 冲突。只读已经打开，
      // 不会再有新笔迹排到它们后面。
      await strokeQueueRef.current;
      const bytes = await clipboardImageBytes();
      if (bytes) {
        setTransferProgress({ label: t("pin-board.transfer.processing-clipboard"), current: 0, total: 3 });
        await replaceAfterImageMutation(selected, (renderer, revision) => {
          const [centerX, centerY] = renderer.placementPoint;
          return pinBoardApi.importPinBoardClipboardImage(
            artworkId,
            selected,
            bytes,
            centerX,
            centerY,
            revision,
          );
        }, (count) => t("pin-board.transfer.clipboard-imported", { count: String(count) }));
        return;
      }

      // 路径来源只剩两条：剪贴板里的文件（由 `read_pin_board_clipboard_paths`
      // 读出并加入文件系统 scope）与文件选择器。粘贴纯文本路径不再导入——那种
      // 路径没有任何授权来源，Rust 层会以「未由文件选择器授权」拒绝。
      let paths: string[] = [];
      try {
        paths = (await pinBoardApi.readPinBoardClipboardPaths())
          .filter((path) => IMAGE_PATH_PATTERN.test(path));
      } catch {
        // Fall back to the file picker when the native clipboard is unavailable.
      }
      if (paths.length === 0) {
        paths = await pickPinBoardImagePaths();
        if (paths.length === 0) return;
      }
      transferCancelRef.current = false;
      setTransferProgress({
        label: t("pin-board.transfer.importing"),
        current: 0,
        total: paths.length,
        cancellable: true,
      });
      await replaceAfterImageMutation(selected, (renderer, revision) => {
        const [centerX, centerY] = renderer.placementPoint;
        return pinBoardApi.importPinBoardImages(
          artworkId,
          selected,
          paths,
          centerX,
          centerY,
          arrangementGapRatio,
          revision,
        );
      }, (count) => t("pin-board.transfer.imported-count", { count: String(count) }));
      // 取消时原生侧整笔回滚（不会留下半批条目），这里只把状态文案说清楚。
      if (transferCancelRef.current) setStatus(t("pin-board.transfer.import-cancelled"));
    } catch (error) {
      setStatus(errorMessage(error));
    } finally {
      current.setTransferLocked(false);
      setTransferProgress(null);
      transferBusyRef.current = false;
    }
  }, [arrangementGapRatio, artworkId, rendererRef, replaceAfterImageMutation, selected, setStatus]);

  const importDroppedFiles = useCallback(async (
    files: FileList,
    clientX: number,
    clientY: number,
  ) => {
    const current = rendererRef.current;
    if (!current || selected === null || transferBusyRef.current) return;
    if (current.userLocked || current.interactionState.exporting) {
      setStatus(t("pin-board.transfer.import-locked"));
      return;
    }
    // 拖入没有经过画布的按下，编辑会话不会自行提交；先提交再导入，与「点击外部
    // 提交后照常执行这次动作」保持一致。
    const textError = current.commitTextEdit();
    if (textError) {
      setStatus(textError);
      return;
    }
    const images = Array.from(files).filter((file) => DROP_IMAGE_PATTERN.test(file.name));
    if (images.length === 0) {
      setStatus(t("pin-board.transfer.drop-hint"));
      return;
    }
    transferBusyRef.current = true;
    transferOperationId.current = null;
    transferCancelRef.current = false;
    current.setPlacementFromClient(clientX, clientY);
    let [centerX, centerY] = current.placementPoint;
    try {
      // 逐张落库同样是一次次长写事务：整段导入期间画板保持只读，最后一张落地后恢复。
      // 只读早于等待笔迹队列，理由同 `importImages`。
      current.setTransferLocked(true);
      // 排队中的笔迹先落库：导入一旦开始，它们就只能撞 revision 冲突。
      await strokeQueueRef.current;
      let imported = 0;
      for (const file of images) {
        // 取消在条目边界生效：取消就是不再发起下一张（已落库的保留）。画板被切走时同样
        // 停下——下一张会拿着新画板的 revision 去写旧画板，只会撞 revision 冲突。
        if (transferCancelRef.current || current.currentBoardId !== selected) break;
        const bytes = Array.from(new Uint8Array(await file.arrayBuffer()));
        if (bytes.length === 0) continue;
        setTransferProgress({
          label: t("pin-board.transfer.importing"),
          current: imported,
          total: images.length,
          cancellable: true,
        });
        const result = await replaceAfterImageMutation(
          selected,
          (_renderer, revision) => pinBoardApi.importPinBoardClipboardImage(
            artworkId,
            selected,
            bytes,
            centerX,
            centerY,
            revision,
          ),
          (count) => t("pin-board.transfer.imported-count", { count: String(count) }),
        );
        if (!result) break;
        imported += result.itemIds.length;
        const placed = result.view.items.find((image) => result.itemIds.includes(image.itemId));
        if (placed) {
          // 逐张落位时按「图高的比例」递进，与阵列间距同一口径。
          const placedWidth = Math.hypot(
            placed.points[1][0] - placed.points[0][0],
            placed.points[1][1] - placed.points[0][1],
          );
          const placedHeight = Math.hypot(
            placed.points[0][0] - placed.points[3][0],
            placed.points[0][1] - placed.points[3][1],
          );
          centerX += placedWidth + placedHeight * arrangementGapRatio;
        }
      }
      if (transferCancelRef.current) setStatus(t("pin-board.transfer.import-cancelled-count", { count: String(imported) }));
      else if (imported > 0) {
        setStatus(current.currentBoardId === selected
          ? t("pin-board.transfer.imported-count", { count: String(imported) })
          : t("pin-board.transfer.imported-board-changed", { count: String(imported) }));
      }
    } catch (error) {
      setStatus(errorMessage(error));
    } finally {
      current.setTransferLocked(false);
      setTransferProgress(null);
      transferBusyRef.current = false;
    }
  }, [arrangementGapRatio, artworkId, rendererRef, replaceAfterImageMutation, selected, setStatus]);

  /**
   * 提交新建文字：先把未保存的改动落地，再用创建命令一次写库。
   *
   * 不复用 `replaceAfterImageMutation`：那条样板要求「没有编辑会话」，而新建文字本身
   * 就在编辑会话里；另外这里要把失败原因回传给编辑框，不能只写状态栏。创建命令是瞬时
   * 的，不显示传输进度条，失败时状态栏与编辑框同时给出原因。
   */
  const createText = useCallback(async (
    request: PinBoardNewTextRequest,
  ): Promise<string | null> => {
    const current = rendererRef.current;
    if (!current
      || current.userLocked
      || selected === null
      || transferBusyRef.current) return t("pin-board.text.create-unavailable");
    if (!current.interactionState.textEditing?.isNew) return t("pin-board.text.no-new-text");
    // 目标画板取渲染器此刻装载的那块：文字编辑会话属于它，`selected` 只是它的镜像。
    const boardId = current.currentBoardId;
    transferBusyRef.current = true;
    try {
      // 新文字不经过保存载荷：先落地未保存的改动，再由创建命令一次写库。
      if (!await current.save()) return t("pin-board.text.save-failed");
      // 保存期间切走了画板：目标与基线会分叉，命令不能发。
      if (current.currentBoardId !== boardId) return t("pin-board.text.board-changed-not-added");
      const result = await pinBoardApi.createPinBoardText(
        artworkId,
        boardId,
        request.text,
        request.fontSize,
        request.color,
        request.align,
        request.bold,
        request.italic,
        request.underline,
        request.measuredWidth,
        request.measuredHeight,
        request.centerX,
        request.centerY,
        current.boardRevision,
      );
      // 命令已经落库，只是用户在看别的画板：编辑会话随装载一起没了，不再动画布。
      // 但账本必须推进——否则切回这块画板时装载会取到旧 revision，之后每次保存都被判
      // 「画板已被其他窗口修改」。
      recordBoardRevision(boardId, result.view.revision);
      if (current.currentBoardId !== boardId) return t("pin-board.text.board-changed-added");
      current.applyMutationResult(result.view, result.itemIds);
      current.completeNewTextEdit();
      setInteraction(current.interactionState);
      return null;
    } catch (error) {
      const message = errorMessage(error);
      setStatus(t("pin-board.text.add-failed", { message: String(message) }));
      return message;
    } finally {
      transferBusyRef.current = false;
    }
  }, [artworkId, rendererRef, selected, setInteraction, setStatus]);

  /**
   * 提交一笔刚画完的笔迹。
   *
   * 与文字条目同一条写入链路，但不复用 `replaceAfterImageMutation`：它会在成功后
   * 写一条状态栏文案，而画板状态栏是 34px 的独立一行——每画一笔弹一次会让画布
   * 上下跳动。失败仍然走状态栏。
   *
   * 串行化是必需的：`create_pin_board_stroke` 带 revision 校验，两笔并发落库会
   * 拿着同一个 revision，后一笔被判成「画板已被其他窗口修改」。
   */
  const commitStroke = useCallback((request: StrokeCommitRequest) => {
    const boardId = selectedBoardRef.current;
    if (boardId === null) return;
    strokeQueueRef.current = strokeQueueRef.current.then(async () => {
      const current = rendererRef.current;
      if (!current
        || current.currentBoardId !== boardId
        || current.userLocked
        || current.interactionState.textEditing) {
        current?.clearPendingStrokePreview();
        return;
      }
      // 先落地未保存的变换：创建命令会推进 revision，若把内存里未写库的改动一起
      // 记成「已保存」，切换画板时它们就会被丢掉。
      if (!await current.save()) {
        current.clearPendingStrokePreview();
        return;
      }
      if (current.currentBoardId !== boardId) return;
      try {
        const result = await pinBoardApi.createPinBoardStroke(
          artworkId,
          boardId,
          strokeToolId(request.tool),
          request.color,
          request.strokeWidth,
          request.width,
          request.height,
          request.geometry,
          request.centerX,
          request.centerY,
          current.boardRevision,
        );
        // 同导入：笔迹已经落库，账本要推进，哪怕结果不贴回当前画布。
        recordBoardRevision(boardId, result.view.revision);
        if (current.currentBoardId !== boardId) return;
        current.applyMutationResult(result.view, result.itemIds);
        setInteraction(current.interactionState);
      } catch (error) {
        if (current.currentBoardId === boardId) {
          // 提交失败就把预览撤掉，别在画布上留一条不存在的笔迹。
          current.clearPendingStrokePreview();
          setStatus(errorMessage(error));
        }
      }
    }).catch((error) => setStatus(errorMessage(error)));
  }, [artworkId, rendererRef, selectedBoardRef, setInteraction, setStatus]);

  const exportImages = useCallback(async () => {
    const current = rendererRef.current;
    if (!current
      || current.userLocked
      || current.interactionState.textEditing
      || selected === null
      || transferBusyRef.current) return;
    // 只导出位图：文字与笔迹的单条导出已删除，统一由整画布导出覆盖。
    const itemIds = current.exportableImageIds();
    if (itemIds.length === 0) return;
    transferBusyRef.current = true;
    transferOperationId.current = null;
    try {
      const directory = await pickPinBoardExportDirectory();
      if (!directory || !await current.save()) return;
      transferCancelRef.current = false;
      setTransferProgress({
        label: t("pin-board.transfer.exporting-images"),
        current: 0,
        total: itemIds.length,
        cancellable: true,
      });
      const count = await pinBoardApi.exportPinBoardImages(
        artworkId,
        selected,
        itemIds,
        directory,
      );
      setStatus(t("pin-board.transfer.exported-items", { count: String(count) }));
    } catch (error) {
      setStatus(transferCancelRef.current ? t("pin-board.transfer.export-cancelled") : errorMessage(error));
    } finally {
      setTransferProgress(null);
      transferBusyRef.current = false;
    }
  }, [artworkId, rendererRef, selected, setStatus]);

  /**
   * 取消当前传输。
   *
   * 两条链路的取消方式不同：整画布导出由渲染器逐块检查标记（下一块之前停下并丢弃
   * 临时文件），导入/导出图片则由原生循环在条目边界检查；这里同时置位，多调一次
   * 原生取消是无害的（没有传输时它只留下一个会在下次开始时复位的标记）。
   */
  const cancelTransfer = useCallback(() => {
    transferCancelRef.current = true;
    void pinBoardApi.cancelPinBoardTransfer().catch(() => undefined);
  }, []);

  const canvasExportPlan = useCallback((scale: number, margin: number) => (
    rendererRef.current?.canvasExportPlan(scale, margin, canvasExportLimit) ?? null
  ), [canvasExportLimit, rendererRef]);

  const canvasExportAutoScale = useCallback((margin: number) => (
    rendererRef.current?.canvasExportAutoScale(margin, canvasExportLimit) ?? 1
  ), [canvasExportLimit, rendererRef]);

  /**
   * 整画布导出：可见内容离屏渲染成一块块 RGBA，由原生端流式拼成一张透明 PNG。
   *
   * 导出的是渲染器内存里的当前状态，**不落库**，因此整段流程不产生仓库写操作、
   * 也不取仓库写锁。期间渲染器置 `exporting`：画板锁定、指针与快捷键不响应。
   */
  const exportCanvas = useCallback(async (request: {
    directory: string;
    fileName: string;
    scale: number;
    margin: number;
  }) => {
    const current = rendererRef.current;
    if (!current
      || transferBusyRef.current
      || current.userLocked
      || current.interactionState.textEditing) return;
    const plan = current.canvasExportPlan(request.scale, request.margin, canvasExportLimit);
    if (!plan) {
      setStatus(t("pin-board.transfer.export-empty"));
      return;
    }
    // 文件名由对话框给出，原生端会清掉非法字符并在重名时追加序号。
    const fileName = request.fileName.trim();
    transferBusyRef.current = true;
    transferCancelRef.current = false;
    setTransferProgress({
      label: t("pin-board.transfer.exporting-canvas"),
      current: 0,
      total: plan.totalTiles,
      cancellable: true,
    });
    try {
      const path = await current.exportCanvas(plan, {
        directory: request.directory,
        fileName,
        onProgress: (sent, total) => setTransferProgress({
          label: t("pin-board.transfer.exporting-canvas"),
          current: sent,
          total,
          cancellable: true,
        }),
        isCancelled: () => transferCancelRef.current,
      });
      setStatus(t("pin-board.transfer.canvas-exported", { width: String(plan.width), height: String(plan.height), path: String(path) }));
    } catch (error) {
      setStatus(transferCancelRef.current ? t("pin-board.transfer.export-cancelled") : t("pin-board.transfer.export-failed", { reason: String(errorMessage(error)) }));
    } finally {
      setTransferProgress(null);
      transferBusyRef.current = false;
      transferCancelRef.current = false;
      setInteraction(rendererRef.current?.interactionState ?? DEFAULT_PIN_BOARD_INTERACTION);
    }
  }, [canvasExportLimit, rendererRef, setInteraction, setStatus]);

  return {
    transferProgress,
    isTransferBusy,
    replaceAfterImageMutation,
    importImages,
    importDroppedFiles,
    createText,
    commitStroke,
    exportImages,
    cancelTransfer,
    exportCanvas,
    canvasExportPlan,
    canvasExportAutoScale,
  };
}
