import { t } from "../shared/i18n";
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { open } from "@tauri-apps/plugin-dialog";
import type { ExternalArtworkDetail, ExternalRelocationReport } from "./types";
import type { SettingsController } from "./useSettingsController";
import { useExternalArtworksMaintenance } from "./useExternalArtworksMaintenance";

const appApi = vi.hoisted(() => ({
  listExternalArtworks: vi.fn(),
  relocateExternalArtwork: vi.fn(),
  relocateExternalArtworksInDirectory: vi.fn(),
  moveExternalArtworkToInternal: vi.fn(),
}));

vi.mock("./api", () => ({ appApi }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

function controller(page: "external" | "space"): SettingsController {
  return {
    settingsOpen: true,
    settingsPage: page,
    repository: { ready: true, rootPath: "C:\\repository" },
    busy: false,
  } as unknown as SettingsController;
}

function detail(artworkId: string): ExternalArtworkDetail {
  return {
    artworkId,
    title: "Piece",
    storageRoot: `D:\\art\\${artworkId}`,
    trashed: false,
    state: "ready",
    detail: null,
    schemaVersion: 7,
    managedBytes: 1024,
    managedFiles: 2,
    otherEntries: 0,
  };
}

function mount(page: "external" | "space" = "external") {
  const notify = vi.fn();
  const runSettingsOperation = vi.fn(
    async (_operation: string, action: () => Promise<void>) => {
      await action();
    },
  );
  const hook = renderHook(
    ({ current }: { current: "external" | "space" }) =>
      useExternalArtworksMaintenance(controller(current), notify, runSettingsOperation),
    { initialProps: { current: page } },
  );
  return { ...hook, notify, runSettingsOperation };
}

describe("useExternalArtworksMaintenance request lifetime", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  afterEach(() => cleanup());

  it("does not write back a list response that arrives after leaving the page", async () => {
    let settle!: (value: ExternalArtworkDetail[]) => void;
    appApi.listExternalArtworks.mockReturnValueOnce(
      new Promise<ExternalArtworkDetail[]>((resolve) => {
        settle = resolve;
      }),
    );
    const { result, rerender } = mount("external");
    await act(async () => {
      await Promise.resolve();
    });
    expect(appApi.listExternalArtworks).toHaveBeenCalledTimes(1);

    // 切到空间页：真实加载很慢的作品列表还在路上。
    rerender({ current: "space" });
    await act(async () => {
      settle([detail("stale")]);
      await Promise.resolve();
    });

    expect(result.current.externalArtworks).toBeNull();
    expect(result.current.externalArtworksError).toBeNull();
  });

  it("keeps the newest list when an older refresh finishes last", async () => {
    let settleFirst!: (value: ExternalArtworkDetail[]) => void;
    appApi.listExternalArtworks
      .mockReturnValueOnce(
        new Promise<ExternalArtworkDetail[]>((resolve) => {
          settleFirst = resolve;
        }),
      )
      .mockResolvedValueOnce([detail("newest")]);
    const { result } = mount("external");
    await act(async () => {
      await Promise.resolve();
    });

    await act(async () => {
      await result.current.refreshExternalArtworks();
    });
    expect(result.current.externalArtworks?.map((item) => item.artworkId)).toEqual(["newest"]);

    // 旧请求晚到：不能把已刷新的列表覆盖回去。
    await act(async () => {
      settleFirst([detail("stale")]);
      await Promise.resolve();
    });
    expect(result.current.externalArtworks?.map((item) => item.artworkId)).toEqual(["newest"]);
  });

  it("reports a failed list read and clears the busy flag", async () => {
    appApi.listExternalArtworks.mockRejectedValueOnce(new Error("artwork folders are offline"));
    const { result } = mount("external");
    await act(async () => {
      await Promise.resolve();
    });

    expect(result.current.externalArtworksError).toContain("artwork folders are offline");
    expect(result.current.externalArtworksBusy).toBe(false);
  });
});

describe("useExternalArtworksMaintenance relocation actions", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    appApi.listExternalArtworks.mockResolvedValue([detail("piece")]);
  });

  afterEach(() => cleanup());

  it("passes the chosen directory for the group to the batch command", async () => {
    vi.mocked(open).mockResolvedValue("E:\\Art");
    const report: ExternalRelocationReport = {
      directory: "E:\\Art",
      candidateCount: 2,
      relocated: [{ artworkId: "piece", title: "Piece", from: "D:\\Art\\Piece", to: "E:\\Art\\Piece" }],
      failed: [{ artworkId: "other", title: "Other", reason: "no matching artwork folder in the new directory" }],
      unmatchedCandidates: [],
      unreadableCandidates: [{ path: "E:\\Art\\broken", reason: "artwork database: file is not a database" }],
    };
    appApi.relocateExternalArtworksInDirectory.mockResolvedValue(report);
    const { result, notify } = mount("external");
    await act(async () => {
      await Promise.resolve();
    });

    await act(async () => {
      await result.current.relocateExternalArtworksInDirectory("D:\\Art");
    });

    expect(open).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: "D:\\Art" }));
    expect(appApi.relocateExternalArtworksInDirectory).toHaveBeenCalledWith("E:\\Art");
    expect(result.current.lastExternalRelocation).toEqual(report);
    // 坏库与「未能匹配新位置」分开计数：只报一个总数会让用户分不清是文件夹配错还是库坏了。
    expect(notify.mock.calls[0][0]).toContain(t("app.external-maint.failed-count", { count: 1 }));
    expect(notify.mock.calls[0][0]).toContain(t("app.external-maint.unreadable-count", { count: 1 }));
  });

  it("relocates a single artwork with the folder the user picked", async () => {
    vi.mocked(open).mockResolvedValue("E:\\Art\\Piece");
    appApi.relocateExternalArtwork.mockResolvedValue({
      artworkId: "piece",
      title: "Piece",
      from: "D:\\Art\\Piece",
      to: "E:\\Art\\Piece",
    });
    const { result, notify } = mount("external");
    await act(async () => {
      await Promise.resolve();
    });

    await act(async () => {
      await result.current.relocateExternalArtwork("piece");
    });

    expect(appApi.relocateExternalArtwork).toHaveBeenCalledWith("piece", "E:\\Art\\Piece");
    expect(notify.mock.calls[0][0]).toContain("E:\\Art\\Piece");
  });

  it("does nothing when the folder dialog is cancelled", async () => {
    vi.mocked(open).mockResolvedValue(null);
    const { result } = mount("external");
    await act(async () => {
      await Promise.resolve();
    });

    await act(async () => {
      await result.current.relocateExternalArtwork("piece");
      await result.current.relocateExternalArtworksInDirectory("D:\\Art");
    });

    expect(appApi.relocateExternalArtwork).not.toHaveBeenCalled();
    expect(appApi.relocateExternalArtworksInDirectory).not.toHaveBeenCalled();
  });
});
