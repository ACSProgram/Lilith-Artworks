import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useStartupController } from "./useStartupController";

const runtimeEvents = vi.hoisted(() => ({ listener: null as ((event: unknown) => void) | null }));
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
  getBackupRuntimeStatus: vi.fn(async () => ({ tasks: [] })),
}));

vi.mock("../api", () => ({ appApi }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("../../shared/useRuntimeSubscription", () => ({
  useRuntimeSubscription: (listener: (event: unknown) => void) => {
    runtimeEvents.listener = listener;
  },
}));
vi.mock("../../modules/pin-board/lifecycle", () => ({
  preparePinBoardRuntimeChange: vi.fn(async () => undefined),
}));

describe("useStartupController upgrade cancellation", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    runtimeEvents.listener = null;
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
