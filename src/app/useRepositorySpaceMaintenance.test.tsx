import { act, cleanup, renderHook } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IDLE_BACKUP_RUNTIME, RuntimeProgressContext } from "../shared/runtimeProgressContext";
import type { SettingsController } from "./useSettingsController";
import { t } from "../shared/i18n";
import { useRepositorySpaceMaintenance } from "./useRepositorySpaceMaintenance";
import { useSettingsOperationRunner } from "./useSettingsOperationRunner";

const appApi = vi.hoisted(() => ({
  listPendingFileCleanup: vi.fn(async () => []),
  retryFileCleanup: vi.fn(),
  cleanupRepositoryUnreferenced: vi.fn(),
}));

vi.mock("./api", () => ({ appApi }));

function settingsController(): SettingsController {
  return {
    settingsOpen: true,
    settingsPage: "space",
    repository: { ready: true, rootPath: "C:\\repository" },
    busy: false,
  } as unknown as SettingsController;
}

/** 挂上真实的设置页闸门：两个清理命令是否经它、忙碌与错误如何收尾都在这里断言。 */
function harness(refresh: () => Promise<typeof IDLE_BACKUP_RUNTIME>) {
  const notify = vi.fn();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <RuntimeProgressContext.Provider
      value={{
        runtime: IDLE_BACKUP_RUNTIME,
        cancelPending: false,
        refresh,
        setPolling: vi.fn(),
        cancel: vi.fn(async () => true),
      }}
    >
      {children}
    </RuntimeProgressContext.Provider>
  );
  const { result } = renderHook(
    () => {
      const runner = useSettingsOperationRunner(true, notify);
      const space = useRepositorySpaceMaintenance(
        settingsController(),
        notify,
        runner.runSettingsOperation,
      );
      return { runner, space };
    },
    { wrapper },
  );
  return { result, notify };
}

describe("useRepositorySpaceMaintenance cleanup commands", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    appApi.listPendingFileCleanup.mockResolvedValue([]);
  });

  afterEach(() => cleanup());

  it("refuses to retry while another settings operation is running", async () => {
    const { result, notify } = harness(async () => ({ ...IDLE_BACKUP_RUNTIME, busy: true }));

    await act(async () => {
      await result.current.space.retryCleanup(["cleanup-1"]);
    });

    expect(appApi.retryFileCleanup).not.toHaveBeenCalled();
    expect(notify).toHaveBeenCalledTimes(1);
    expect(notify).toHaveBeenCalledWith(
      t("settings.operation.busy-message"),
      "warning",
    );
    expect(result.current.runner.settingsOperation).toBeNull();
    expect(result.current.space.cleanupBusy).toBe(false);
  });

  it("reports a failed retry through the shared error path and clears busy", async () => {
    appApi.retryFileCleanup.mockRejectedValueOnce(new Error("repository busy"));
    const { result, notify } = harness(async () => IDLE_BACKUP_RUNTIME);

    await act(async () => {
      await result.current.space.retryCleanup(["cleanup-1"]);
    });

    expect(appApi.retryFileCleanup).toHaveBeenCalledWith(["cleanup-1"]);
    expect(notify).toHaveBeenLastCalledWith("repository busy");
    expect(result.current.runner.settingsOperation).toBeNull();
    expect(result.current.space.cleanupBusy).toBe(false);
  });

  it("routes a failed junk cleanup through the same gate and error path", async () => {
    appApi.cleanupRepositoryUnreferenced.mockRejectedValueOnce(new Error("cleanup failed"));
    const { result, notify } = harness(async () => IDLE_BACKUP_RUNTIME);
    act(() => {
      result.current.space.setScanCandidates([
        { path: "artworks/artwork-1/snapshots/orphan.lbc", byteSize: 1, reason: "unreferenced" },
      ]);
    });

    await act(async () => {
      await result.current.space.purgeScanCandidates();
    });

    expect(appApi.cleanupRepositoryUnreferenced).toHaveBeenCalledWith([
      "artworks/artwork-1/snapshots/orphan.lbc",
    ]);
    expect(notify).toHaveBeenLastCalledWith("cleanup failed");
    expect(result.current.runner.settingsOperation).toBeNull();
    expect(result.current.space.cleanupBusy).toBe(false);
  });
});
