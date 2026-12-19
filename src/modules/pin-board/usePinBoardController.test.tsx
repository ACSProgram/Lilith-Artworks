import { t } from "../../shared/i18n";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { APP_EVENT_VERSION, type AppEvent } from "../../shared/appEvents";
import {
  dispatchRuntimeEvent,
  resetRuntimeEventBridgeForTests,
} from "../../shared/useRuntimeSubscription";
import type { PinBoardRenderer } from "./renderer";
import type { PinBoardSummary, PinBoardView } from "./types";

const api = vi.hoisted(() => ({
  listPinBoards: vi.fn(),
  listPinBoardTrash: vi.fn(),
  loadPinBoard: vi.fn(),
  createPinBoard: vi.fn(),
  trashPinBoard: vi.fn(),
  restorePinBoard: vi.fn(),
  importPinBoardImages: vi.fn(),
  pastePinBoardItems: vi.fn(),
  createPinBoardStroke: vi.fn(),
  readPinBoardClipboardPaths: vi.fn(),
}));

const lifecycle = vi.hoisted(() => ({
  registerPinBoardLifecycleParticipant: vi.fn(),
}));

const dialog = vi.hoisted(() => ({
  open: vi.fn(),
}));

vi.mock("./api", () => ({
  pinBoardApi: api,
  pickPinBoardImagePaths: vi.fn(async () => ["C:\\images\\a.png"]),
  pickPinBoardExportDirectory: vi.fn(),
}));
vi.mock("./lifecycle", () => lifecycle);
vi.mock("@tauri-apps/plugin-dialog", () => dialog);

import { pickPinBoardImagePaths } from "./api";
import {
  recordBoardRevision,
  resetPendingSettleForTests,
  resolveBoardRevision,
} from "./pendingSettle";
import { usePinBoardController } from "./usePinBoardController";

const settings = {
  arrangementGapRatio: 0.06,
  textureCacheLevel: "medium" as const,
  autosave: false,
  lockShortcut: "CommandOrControl+R",
  fullscreenShortcut: "F11",
};

const board: PinBoardSummary = {
  boardId: 1,
  artworkId: "artwork-1",
  artworkTitle: "Artwork",
  name: "Board",
  sortOrder: 0,
  deleted: false,
  deletedAt: null,
  itemCount: 0,
  createdMs: 0,
  updatedMs: 0,
};

const view: PinBoardView = {
  boardId: 1,
  name: "Board",
  items: [],
  missingTextures: 0,
  revision: "r1",
  nowStep: 0,
};

function fakeRenderer(options: { dirty?: boolean } = {}): PinBoardRenderer {
  // 画板身份与 revision 账本：写命令的结果按这两个值判定归属。
  const state = { boardId: 1, revision: "r1", dirty: options.dirty ?? false };
  return {
    get currentBoardId() { return state.boardId; },
    get boardRevision() { return state.revision; },
    get userLocked() { return false; },
    interactionState: {
      itemCount: 0,
      selectedCount: 0,
      arrangeableCount: 0,
      exportableCount: 0,
      canUndo: false,
      canRedo: false,
      get dirty() { return state.dirty; },
      saving: false,
      locked: false,
      transferLocked: false,
      zoomPercent: 100,
      tool: "select",
    },
    // 原生保存每次都在事务末尾 `bump_revision`，渲染器随后把新值写回 `boardRevision`。
    // 替身必须照做：否则「保存之后再取基线」这条链路在测试里根本不存在。
    save: vi.fn(async () => {
      if (state.dirty) {
        state.dirty = false;
        state.revision = `r${Number(state.revision.slice(1)) + 1}`;
      }
      return true;
    }),
    copySelection: vi.fn(() => [{ kind: "bitmap", sourceBoardId: 1, sourceItemId: 1 }]),
    clearPendingStrokePreview: vi.fn(),
    setTransferLocked: vi.fn(),
    loadBoard: vi.fn((next: PinBoardView) => {
      state.boardId = next.boardId;
      // 与 `activateBoard` 一致：装载时账本优先，再把取到的值写回账本。替身若直接
      // 采信查询结果，账本漏记就永远测不出来。
      state.revision = resolveBoardRevision(next.boardId, next.revision);
      recordBoardRevision(next.boardId, state.revision);
    }),
    placementPoint: [0, 0] as [number, number],
    applyMutationResult: vi.fn(),
    setActive: vi.fn(),
    setArrangementGapRatio: vi.fn(),
    setAutosaveEnabled: vi.fn(),
    setTextureCacheBudgets: vi.fn(),
    setTool: vi.fn(),
    finishActiveInteraction: vi.fn(),
    cancelTextPlacement: vi.fn(),
    finalize: vi.fn(async () => true),
  } as unknown as PinBoardRenderer;
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

beforeEach(() => {
  // revision 账本是模块级状态，用例之间必须清空，否则上一例记下的值会压过这一例。
  resetPendingSettleForTests();
  api.listPinBoards.mockResolvedValue([board]);
  api.listPinBoardTrash.mockResolvedValue([]);
  api.loadPinBoard.mockResolvedValue(view);
  api.readPinBoardClipboardPaths.mockResolvedValue([]);
  lifecycle.registerPinBoardLifecycleParticipant.mockReturnValue(vi.fn());
});

afterEach(() => {
  cleanup();
  resetRuntimeEventBridgeForTests();
  vi.clearAllMocks();
});

describe("usePinBoardController", () => {
  it("loads boards and registers the renderer lifecycle participant", async () => {
    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));

    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    expect(result.current.selected).toBe(1);

    const renderer = fakeRenderer();
    const unregister = vi.fn();
    lifecycle.registerPinBoardLifecycleParticipant.mockReturnValue(unregister);

    act(() => result.current.setRenderer(renderer));
    expect(lifecycle.registerPinBoardLifecycleParticipant).toHaveBeenCalledWith(renderer);

    act(() => result.current.setRenderer(null));
    expect(unregister).toHaveBeenCalledTimes(1);
  });

  it("refuses to create a board while the renderer is unavailable", async () => {
    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: true,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));

    await act(async () => { await result.current.createBoard("New board"); });
    expect(api.createPinBoard).not.toHaveBeenCalled();
  });

  it("applies operation progress events to the current transfer", async () => {
    const renderer = fakeRenderer();
    const imported = deferred<{ view: PinBoardView; itemIds: number[] }>();
    api.importPinBoardImages.mockReturnValue(imported.promise);

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));

    let pending!: Promise<void>;
    act(() => {
      pending = result.current.importImages();
    });
    await waitFor(() => expect(api.importPinBoardImages).toHaveBeenCalled());

    act(() => {
      dispatchRuntimeEvent({
        version: APP_EVENT_VERSION,
        type: "operationProgress",
        domain: "pinBoard",
        operationId: "operation-1",
        phase: "正在导入图片",
        current: 1,
        total: 2,
        cancellable: true,
        completionRevision: 0,
        timestampMs: 1,
      } as AppEvent);
    });
    expect(result.current.transferProgress).toEqual({
      label: "正在导入图片",
      current: 1,
      total: 2,
      // 可取消性由发起方决定（这里是一次路径导入），原生进度事件只更新数字。
      cancellable: true,
    });

    await act(async () => {
      imported.resolve({ view, itemIds: [10] });
      await pending;
    });
    expect(result.current.transferProgress).toBeNull();
    expect(result.current.status).toBe(t("pin-board.transfer.imported-count", { count: 1 }));
  });

  it("issues the import with the revision its own save produced", async () => {
    // 有未保存编辑时，导入前的那次保存会把 revision 从 r1 推到 r2。命令必须带 r2：
    // 若拿保存前的 r1 当基线，保存一成功基线就被自己作废，命令根本不发出也没有提示。
    const renderer = fakeRenderer({ dirty: true });
    const imported = deferred<{ view: PinBoardView; itemIds: number[] }>();
    api.importPinBoardImages.mockReturnValue(imported.promise);

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));

    let pending!: Promise<void>;
    act(() => {
      pending = result.current.importImages();
    });
    await waitFor(() => expect(api.importPinBoardImages).toHaveBeenCalledWith(
      "artwork-1",
      1,
      ["C:\\images\\a.png"],
      0,
      0,
      0.06,
      "r2",
    ));

    await act(async () => {
      imported.resolve({ view, itemIds: [10] });
      await pending;
    });
    expect(renderer.applyMutationResult).toHaveBeenCalledWith(view, [10]);
    expect(result.current.status).toBe(t("pin-board.transfer.imported-count", { count: 1 }));
  });

  it("refuses the import when the board changed before the command", async () => {
    // 选文件期间切了画板：命令目标还是发起时那块，基线却已经换成新画板，发出去只会
    // 被判「画板已被其他窗口修改」。宁可不发，也不能拿 B 的 revision 去写 A。
    const renderer = fakeRenderer();
    const picked = deferred<string[]>();
    vi.mocked(pickPinBoardImagePaths).mockReturnValueOnce(picked.promise);
    const secondBoard = { ...board, boardId: 2, name: "Second board", sortOrder: 1 };

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));

    let pending!: Promise<void>;
    act(() => {
      pending = result.current.importImages();
    });
    await waitFor(() => expect(pickPinBoardImagePaths).toHaveBeenCalled());

    api.loadPinBoard.mockResolvedValue({ ...view, boardId: 2, revision: "r2" });
    await act(async () => {
      await result.current.selectBoard(secondBoard);
    });
    expect(result.current.selected).toBe(2);

    await act(async () => {
      picked.resolve(["C:\\images\\a.png"]);
      await pending;
    });
    expect(api.importPinBoardImages).not.toHaveBeenCalled();
    expect(result.current.status).toBe(t("pin-board.transfer.board-changed-skip"));
  });

  it("refuses a paste while an import is writing", async () => {
    const renderer = fakeRenderer();
    const imported = deferred<{ view: PinBoardView; itemIds: number[] }>();
    api.importPinBoardImages.mockReturnValue(imported.promise);

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));
    act(() => result.current.copyImages());

    let pending!: Promise<void>;
    act(() => {
      pending = result.current.importImages();
    });
    await waitFor(() => expect(api.importPinBoardImages).toHaveBeenCalled());

    // Ctrl+V 走 pasteItems，不经过工具栏的禁用条件：导入期间必须在这里挡住。
    // 用 async act 把排队中的微任务跑完，否则断言会赶在写命令之前执行。
    await act(async () => {
      result.current.pasteItems();
    });
    expect(api.pastePinBoardItems).not.toHaveBeenCalled();
    expect(result.current.status).toBe(t("pin-board.status.paste-busy"));

    await act(async () => {
      imported.resolve({ view, itemIds: [10] });
      await pending;
    });
  });

  it("holds the board read-only while a paste is writing", async () => {
    const renderer = fakeRenderer();
    const pasted = deferred<{ view: PinBoardView; itemIds: number[] }>();
    api.pastePinBoardItems.mockReturnValue(pasted.promise);

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));
    act(() => result.current.copyImages());

    act(() => {
      result.current.pasteItems();
    });
    await waitFor(() => expect(api.pastePinBoardItems).toHaveBeenCalled());
    // 粘贴在原生侧同样推进 revision：命令飞行期间画板不接受编辑或进入阵列排序。
    expect(renderer.setTransferLocked).toHaveBeenCalledWith(true);
    expect(renderer.setTransferLocked).not.toHaveBeenCalledWith(false);

    await act(async () => {
      pasted.resolve({ view, itemIds: [10] });
    });
    await waitFor(() => expect(renderer.setTransferLocked).toHaveBeenLastCalledWith(false));
    expect(renderer.applyMutationResult).toHaveBeenCalledWith(view, [10]);
    expect(result.current.status).toBe(t("pin-board.status.pasted-items", { count: 1 }));
  });

  it("lets a queued stroke land before the import starts writing", async () => {
    // 笔迹提交在导入开始时可能还在飞。导入的长写事务一旦先发出去，这笔笔迹就只能撞
    // revision 冲突，所以导入必须等队列清空再开始。
    const renderer = fakeRenderer();
    const strokeCreate = deferred<{ view: PinBoardView; itemIds: number[] }>();
    api.createPinBoardStroke.mockReturnValue(strokeCreate.promise);
    api.importPinBoardImages.mockImplementation(async () => ({ view, itemIds: [10] }));

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));

    act(() => {
      result.current.commitStroke({
        tool: "pen",
        color: "#000000",
        strokeWidth: 8,
        width: 100,
        height: 100,
        geometry: new Uint8Array([1, 2, 3]),
        centerX: 50,
        centerY: 50,
      });
    });

    let pending!: Promise<void>;
    act(() => {
      pending = result.current.importImages();
    });
    await act(async () => {
      await Promise.resolve();
    });
    expect(api.importPinBoardImages).not.toHaveBeenCalled();
    // 只读必须在等待笔迹队列之前就生效：等待期间画布若还能编辑，用户新画的一笔会排到
    // 队列尾巴之后，导入开始时它仍在飞，就会和长写事务撞同一个 revision。
    expect(renderer.setTransferLocked).toHaveBeenCalledWith(true);

    await act(async () => {
      strokeCreate.resolve({ view, itemIds: [20] });
      await pending;
    });
    expect(api.importPinBoardImages).toHaveBeenCalled();
  });

  it("advances the ledger for a stroke that lands on another board", async () => {
    // 笔迹与导入同一条约定：命令落库就必须记账本，哪怕结果不贴回当前画布。
    const renderer = fakeRenderer();
    const strokeCreate = deferred<{ view: PinBoardView; itemIds: number[] }>();
    api.createPinBoardStroke.mockReturnValue(strokeCreate.promise);
    const secondBoard = { ...board, boardId: 2, name: "Second board", sortOrder: 1 };

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));
    act(() => renderer.loadBoard(view, null));
    expect(resolveBoardRevision(1, "missing")).toBe("r1");

    act(() => {
      result.current.commitStroke({
        tool: "pen",
        color: "#000000",
        strokeWidth: 8,
        width: 100,
        height: 100,
        geometry: new Uint8Array([1, 2, 3]),
        centerX: 50,
        centerY: 50,
      });
    });
    await act(async () => {
      await Promise.resolve();
    });
    expect(api.createPinBoardStroke).toHaveBeenCalled();

    api.loadPinBoard.mockResolvedValue({ ...view, boardId: 2, revision: "r2" });
    await act(async () => {
      await result.current.selectBoard(secondBoard);
    });

    await act(async () => {
      strokeCreate.resolve({ view: { ...view, revision: "r3" }, itemIds: [20] });
      await Promise.resolve();
    });
    expect(renderer.applyMutationResult).not.toHaveBeenCalled();
    expect(resolveBoardRevision(1, "missing")).toBe("r3");
  });

  it("keeps an in-flight import result on the board that started it", async () => {
    const renderer = fakeRenderer();
    const imported = deferred<{ view: PinBoardView; itemIds: number[] }>();
    api.importPinBoardImages.mockReturnValue(imported.promise);
    const secondBoard = { ...board, boardId: 2, name: "Second board", sortOrder: 1 };

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));

    let pending!: Promise<void>;
    act(() => {
      pending = result.current.importImages();
    });
    await waitFor(() => expect(api.importPinBoardImages).toHaveBeenCalled());

    // 导入期间允许切画板：结果按发起时的 boardId 判定归属，不靠禁止切换来兜底。
    api.loadPinBoard.mockResolvedValue({ ...view, boardId: 2, revision: "r2" });
    await act(async () => {
      await result.current.selectBoard(secondBoard);
    });
    expect(result.current.selected).toBe(2);

    await act(async () => {
      imported.resolve({ view, itemIds: [10] });
      await pending;
    });
    // 画布已经在另一块画板上：不把结果贴过去，只说明它落在哪。
    expect(renderer.applyMutationResult).not.toHaveBeenCalled();
    expect(result.current.status).toBe(t("pin-board.transfer.result-other-board", {
      message: t("pin-board.transfer.imported-count", { count: 1 }),
    }));
  });

  it("advances the revision ledger when an import lands on another board", async () => {
    // 结果不贴回画布，不等于写入没发生。账本是「该画板最新 revision」的唯一来源，
    // 装载时优先取它（`resolveBoardRevision`）；漏记一次，切回这块画板后每次保存都会
    // 带着旧 revision 被判「画板已被其他窗口修改」，直到进程重启。
    const renderer = fakeRenderer();
    const imported = deferred<{ view: PinBoardView; itemIds: number[] }>();
    api.importPinBoardImages.mockReturnValue(imported.promise);
    const secondBoard = { ...board, boardId: 2, name: "Second board", sortOrder: 1 };

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));
    // 真实路径里这块画板装载过：账本记下 r1，它同时是导入的基线。
    act(() => renderer.loadBoard(view, null));
    expect(resolveBoardRevision(1, "missing")).toBe("r1");

    let pending!: Promise<void>;
    act(() => {
      pending = result.current.importImages();
    });
    await waitFor(() => expect(api.importPinBoardImages).toHaveBeenCalledWith(
      "artwork-1",
      1,
      ["C:\\images\\a.png"],
      0,
      0,
      0.06,
      "r1",
    ));

    api.loadPinBoard.mockResolvedValue({ ...view, boardId: 2, revision: "r2" });
    await act(async () => {
      await result.current.selectBoard(secondBoard);
    });

    // 命令在原生侧把这块画板推到了 r3，但用户此刻在看另一块。
    await act(async () => {
      imported.resolve({ view: { ...view, revision: "r3" }, itemIds: [10] });
      await pending;
    });
    expect(renderer.applyMutationResult).not.toHaveBeenCalled();
    expect(resolveBoardRevision(1, "missing")).toBe("r3");

    // 切回去：装载按账本取值（`activateBoard` 的规则），之后保存用的就是这个 revision。
    api.loadPinBoard.mockResolvedValue({ ...view, boardId: 1, revision: "r3" });
    await act(async () => {
      await result.current.selectBoard(board);
    });
    expect(renderer.boardRevision).toBe("r3");
  });

  it("drops a stale ledger entry when the recycle bin changes the revision", async () => {
    // 移入回收站与恢复都会换 revision，但命令不把新值交回前端。账本留着旧值就会在
    // 恢复后继续压过查询结果，让这块画板的保存永远被判「画板已被其他窗口修改」。
    const secondBoard = { ...board, boardId: 2, name: "Second board", sortOrder: 1 };
    const renderer = fakeRenderer();

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));

    recordBoardRevision(1, "r1");
    // 回收站里的画板不再出现在活动列表，切到剩下那块。
    api.listPinBoards.mockResolvedValue([secondBoard]);
    api.loadPinBoard.mockResolvedValue({ ...view, boardId: 2, revision: "r2" });
    await act(async () => {
      await result.current.trashBoard(board);
    });
    expect(resolveBoardRevision(1, "missing")).toBe("missing");

    recordBoardRevision(1, "r9");
    await act(async () => {
      await result.current.restoreBoard(1);
    });
    expect(resolveBoardRevision(1, "missing")).toBe("missing");
  });

  it("holds the board read-only while an import is writing", async () => {
    const renderer = fakeRenderer();
    const imported = deferred<{ view: PinBoardView; itemIds: number[] }>();
    api.importPinBoardImages.mockReturnValue(imported.promise);

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));

    let pending!: Promise<void>;
    act(() => {
      pending = result.current.importImages();
    });
    await waitFor(() => expect(api.importPinBoardImages).toHaveBeenCalled());
    // 导入命令在原生侧持着写事务：期间画板只读，自动保存与切走时的快照都不会带着
    // 导入前的 revision 去写。
    expect(renderer.setTransferLocked).toHaveBeenLastCalledWith(true);

    await act(async () => {
      imported.resolve({ view, itemIds: [10] });
      await pending;
    });
    expect(renderer.setTransferLocked).toHaveBeenLastCalledWith(false);
  });

  it("completes a board switch that was already loading when the import started", async () => {
    // 反方向时序：用户先点了另一块画板，装载还在飞，导入才开始。导入若推进读取代次，
    // 这次切换就会被判成过期、静默丢弃——用户点了没反应，画板也不会换。
    const renderer = fakeRenderer();
    const switching = deferred<PinBoardView>();
    api.importPinBoardImages.mockResolvedValue({ view, itemIds: [10] });
    const secondBoard = { ...board, boardId: 2, name: "Second board", sortOrder: 1 };

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));

    api.loadPinBoard.mockReturnValueOnce(switching.promise);
    let switchingDone!: Promise<void>;
    act(() => {
      switchingDone = result.current.selectBoard(secondBoard);
    });

    await act(async () => {
      await result.current.importImages();
    });

    await act(async () => {
      switching.resolve({ ...view, boardId: 2, revision: "r2" });
      await switchingDone;
    });
    expect(result.current.selected).toBe(2);
    expect(result.current.view?.boardId).toBe(2);
  });

  it("does not replay a result into a board that was reloaded meanwhile", async () => {
    const renderer = fakeRenderer();
    const imported = deferred<{ view: PinBoardView; itemIds: number[] }>();
    api.importPinBoardImages.mockReturnValue(imported.promise);
    const secondBoard = { ...board, boardId: 2, name: "Second board", sortOrder: 1 };

    const { result } = renderHook(() => usePinBoardController({
      artworkId: "artwork-1",
      active: true,
      settings,
      unavailable: false,
    }));
    await waitFor(() => expect(result.current.view?.boardId).toBe(1));
    act(() => result.current.setRenderer(renderer));

    let pending!: Promise<void>;
    act(() => {
      pending = result.current.importImages();
    });
    await waitFor(() => expect(api.importPinBoardImages).toHaveBeenCalled());

    // 切走再切回：boardId 又对上了，但重新装载的视图已经含导入结果、revision 也已推进，
    // 再应用一次就会把条目插两遍。
    api.loadPinBoard.mockResolvedValue({ ...view, boardId: 2, revision: "r2" });
    await act(async () => {
      await result.current.selectBoard(secondBoard);
    });
    api.loadPinBoard.mockResolvedValue({ ...view, boardId: 1, revision: "r2" });
    await act(async () => {
      await result.current.selectBoard(board);
    });
    expect(result.current.selected).toBe(1);

    await act(async () => {
      imported.resolve({ view, itemIds: [10] });
      await pending;
    });
    expect(renderer.applyMutationResult).not.toHaveBeenCalled();
  });
});
