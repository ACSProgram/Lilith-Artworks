import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useStartupController } from "./useStartupController";

const runtimeEvents = vi.hoisted(() => ({ listener: null as ((event: unknown) => void) | null }));
const repositoryKeys = vi.hoisted(() => ({ set: vi.fn() }));
const appApi = vi.hoisted(() => ({
  getStartupState: vi.fn(async () => ({
    status: "oldVersion",
    path: "C:\\repositories\\old",
    version: 6,
    targetVersion: 7,
    oldRootKept: false,
  })),
  runStartupUpgrade: vi.fn(() => new Promise(() => undefined)),
  cancelBackupOperation: vi.fn(async () => true),
  getBackupRuntimeStatus: vi.fn(async () => ({
    tasks: [] as Array<{ taskKind: string; scope: string; operationId: string; startedMs: number }>,
  })),
}));

vi.mock("../api", () => ({ appApi }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("../../shared/useRuntimeSubscription", () => ({
  useRuntimeSubscription: (listener: (event: unknown) => void) => {
    runtimeEvents.listener = listener;
  },
  setRuntimeEventRepositoryKey: repositoryKeys.set,
}));
vi.mock("../../modules/pin-board/lifecycle", () => ({
  preparePinBoardRuntimeChange: vi.fn(async () => undefined),
}));

describe("useStartupController upgrade cancellation", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    runtimeEvents.listener = null;
    appApi.getBackupRuntimeStatus.mockImplementation(async () => ({ tasks: [] }));
  });

  it("cancels the operation ID announced for the active upgrade", async () => {
    const { result } = renderHook(() => useStartupController());
    await waitFor(() => expect(result.current.startup?.status).toBe("oldVersion"));

    act(() => {
      void result.current.runUpgrade("build");
    });
    await waitFor(() => expect(result.current.phase).toBe("upgrading"));

    act(() => {
      runtimeEvents.listener?.({
        domain: "repository",
        type: "operationStarted",
        operationId: "upgrade-operation",
      });
    });
    await act(async () => result.current.cancelUpgrade());

    expect(appApi.cancelBackupOperation).toHaveBeenCalledWith("upgrade-operation");
  });

  it("moves the event bridge to the probed repository before an upgrade", async () => {
    const { result } = renderHook(() => useStartupController());
    await waitFor(() => expect(result.current.startup?.status).toBe("oldVersion"));
    // 主界面仍指向旧仓库时，候选仓库的升级进度事件必须能穿过 bridge 的仓库过滤。
    expect(repositoryKeys.set).toHaveBeenCalledWith("C:\\repositories\\old");
  });

  it("recovers the upgrade operation ID from the task list when the event is missed", async () => {
    appApi.getBackupRuntimeStatus.mockResolvedValueOnce({
      tasks: [{
        taskKind: "userOperation",
        scope: "global",
        operationId: "polled-operation",
        startedMs: Number.MAX_SAFE_INTEGER,
      }],
    });
    const { result } = renderHook(() => useStartupController());
    await waitFor(() => expect(result.current.startup?.status).toBe("oldVersion"));

    act(() => {
      void result.current.runUpgrade("build");
    });
    await waitFor(() => expect(result.current.phase).toBe("upgrading"));
    await waitFor(() => expect(appApi.getBackupRuntimeStatus).toHaveBeenCalled());
    await waitFor(async () => {
      await result.current.cancelUpgrade();
      expect(appApi.cancelBackupOperation).toHaveBeenCalledWith("polled-operation");
    });
  });

  it("ignores a global user operation that started before this upgrade", async () => {
    // 升级开始前就在跑的全局写（例如另一次设置保存）不能成为取消目标。
    appApi.getBackupRuntimeStatus.mockImplementation(async () => ({
      tasks: [{
        taskKind: "userOperation",
        scope: "global",
        operationId: "earlier-operation",
        startedMs: 0,
      }],
    }));
    const { result } = renderHook(() => useStartupController());
    await waitFor(() => expect(result.current.startup?.status).toBe("oldVersion"));

    act(() => {
      void result.current.runUpgrade("build");
    });
    await waitFor(() => expect(result.current.phase).toBe("upgrading"));
    await waitFor(() => expect(appApi.getBackupRuntimeStatus).toHaveBeenCalled());
    await act(async () => result.current.cancelUpgrade());

    expect(appApi.cancelBackupOperation).not.toHaveBeenCalled();
  });

  it("does not cancel anything before the upgrade operation is announced", async () => {
    const { result } = renderHook(() => useStartupController());
    await waitFor(() => expect(result.current.startup?.status).toBe("oldVersion"));

    act(() => {
      void result.current.runUpgrade("build");
    });
    await waitFor(() => expect(result.current.phase).toBe("upgrading"));
    await act(async () => result.current.cancelUpgrade());

    expect(appApi.cancelBackupOperation).not.toHaveBeenCalled();
  });
});
