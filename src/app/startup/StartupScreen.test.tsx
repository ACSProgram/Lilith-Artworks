import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { dragSlideToEnd } from "../../shared/slideToConfirmTesting";
import type { StartupState, UpgradeReport } from "../types";
import { StartupScreen } from "./StartupScreen";
import type { StartupController } from "./useStartupController";

function controller(overrides: Partial<StartupController> = {}): StartupController {
  return {
    phase: "state",
    startup: { status: "noAddress", path: "", targetVersion: 7, oldRootKept: false },
    selfCheck: null,
    progress: null,
    error: null,
    backupReport: null,
    backupBusy: false,
    backupCanCancel: false,
    ready: false,
    repositoryRevision: 0,
    hasPendingDecision: false,
    chooseRepository: vi.fn(async () => undefined),
    retryProbe: vi.fn(async () => undefined),
    createRepository: vi.fn(async () => undefined),
    runUpgrade: vi.fn(async () => undefined),
    cancelUpgrade: vi.fn(async () => undefined),
    runSelfCheck: vi.fn(async () => undefined),
    clearStaleMaintenance: vi.fn(async () => undefined),
    backupRepository: vi.fn(async () => undefined),
    cancelBackup: vi.fn(async () => undefined),
    quit: vi.fn(async () => undefined),
    ...overrides,
  };
}

const oldRepository = (version: number): StartupState => ({
  status: "oldVersion",
  path: "C:\\repositories\\old",
  version,
  targetVersion: 7,
  oldRootKept: false,
});

const decisionReport = (): UpgradeReport => ({
  status: "status",
  sourceVersion: 6,
  targetVersion: 7,
  migrated: ["artwork-a", "artwork-b"],
  failed: [{ artworkId: "artwork-c", reason: "作品库校验失败" }],
  oldRootKept: false,
  pending: {
    batchId: "batch-1",
    phase: "awaitingDecision",
    sourceVersion: 6,
    migrated: ["artwork-a", "artwork-b"],
    failed: [{ artworkId: "artwork-c", reason: "作品库校验失败" }],
    authorization: null,
    stagingPath: "C:\\repositories\\old\\.upgrade\\batch-1",
    committed: false,
  },
  notes: [],
});

describe("StartupScreen", () => {
  afterEach(cleanup);

  it("offers the folder picker when no repository is configured", () => {
    const state = controller();
    render(<StartupScreen controller={state} />);
    fireEvent.click(screen.getByRole("button", { name: "选择仓库文件夹" }));
    expect(state.chooseRepository).toHaveBeenCalledOnce();
  });

  it("shows only backup cancellation while a startup backup is running", () => {
    const state = controller({ phase: "backingUp", startup: oldRepository(6), backupBusy: true, backupCanCancel: true });
    render(<StartupScreen controller={state} />);
    expect(screen.getByRole("button", { name: "取消备份" }).hasAttribute("disabled")).toBe(false);
    expect(screen.queryByRole("button", { name: "升级" })).toBeNull();
    expect(screen.queryByRole("button", { name: "更换位置" })).toBeNull();
    expect(screen.queryByRole("button", { name: "不升级并退出" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "取消备份" }));
    expect(state.cancelBackup).toHaveBeenCalledOnce();
  });

  it("keeps backup cancellation disabled until the operation id is known", () => {
    const state = controller({ phase: "backingUp", startup: oldRepository(6), backupBusy: true });
    render(<StartupScreen controller={state} />);
    const cancel = screen.getByRole("button", { name: "取消备份" }) as HTMLButtonElement;
    expect(cancel.disabled).toBe(true);
    fireEvent.click(cancel);
    expect(state.cancelBackup).not.toHaveBeenCalled();
  });

  it("explains an old repository and starts the explicit upgrade", () => {
    const state = controller({ startup: oldRepository(6) });
    render(<StartupScreen controller={state} />);
    expect(screen.getByText(/schema v6 → v7/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "升级" }));
    expect(state.runUpgrade).toHaveBeenCalledWith("build");
  });

  it("lists failed artworks and requires the slide confirm to continue", async () => {
    const report = decisionReport();
    const state = controller({
      startup: {
        status: "pendingUpgrade",
        path: "C:\\repositories\\old",
        version: 6,
        targetVersion: 7,
        oldRootKept: false,
        upgrade: report,
      },
      hasPendingDecision: true,
    });
    render(<StartupScreen controller={state} />);
    expect(screen.getByText("artwork-c")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "继续并删除旧版" }));

    expect(await screen.findByRole("alertdialog")).toBeTruthy();
    dragSlideToEnd("继续并删除旧版");
    await waitFor(() => expect(state.runUpgrade).toHaveBeenCalledWith(
      "continue",
      { deleteOldVersion: true },
    ));
  });

  it("asks the user to clear an expired maintenance lease", () => {
    const state = controller({
      startup: {
        status: "maintenanceStale",
        path: "C:\\repositories\\old",
        version: 7,
        targetVersion: 7,
        oldRootKept: false,
        maintenance: {
          pid: 42,
          role: "upgrade",
          batchId: "batch-1",
          startedMs: 1,
          expired: true,
        },
      },
    });
    render(<StartupScreen controller={state} />);
    expect(screen.getByText("上次升级被中断")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "清除升级标记" }));
    expect(state.clearStaleMaintenance).toHaveBeenCalledOnce();
  });

  it("reports a failed self-check without deleting the old root", () => {
    const state = controller({
      startup: {
        status: "ready",
        path: "C:\\repositories\\old",
        version: 7,
        targetVersion: 7,
        oldRootKept: true,
      },
      selfCheck: { passed: false, error: "根库完整性检查失败", oldRootKept: true },
    });
    render(<StartupScreen controller={state} />);
    expect(screen.getByText("升级后自检未通过")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重试自检" }));
    expect(state.runSelfCheck).toHaveBeenCalledOnce();
  });

  it("names the two rejected-path states instead of falling back to the picker title", () => {
    for (const [status, title] of [
      ["notDirectory", "所选路径不是文件夹"],
      ["nonRepositoryDirectory", "这不是 Lilith Artworks 仓库"],
    ] as const) {
      const state = controller({
        startup: { status, path: "C:\\repositories\\other", targetVersion: 7, oldRootKept: false },
      });
      render(<StartupScreen controller={state} />);
      expect(screen.getAllByText(title).length).toBeGreaterThan(0);
      expect(screen.queryByText("选择作品仓库")).toBeNull();
      cleanup();
    }
  });
});
