import { t } from "../shared/i18n";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { dragSlideToEnd } from "../shared/slideToConfirmTesting";
import type { RepositoryScrubReport } from "./types";
import {
  deferred, settings, startupReady, storageDiskScanFixture, storageOverviewFixture, tree,
} from "./repositoryTestSupport";

const appApi = vi.hoisted(() => ({
  getSettings: vi.fn(),
  saveSettings: vi.fn(),
  getRepositoryStatus: vi.fn(),
  getStartupState: vi.fn(),
  listPendingFileCleanup: vi.fn(),
  retryFileCleanup: vi.fn(),
  scanRepositoryUnreferenced: vi.fn(),
  cleanupRepositoryUnreferenced: vi.fn(),
  acknowledgeBackupDisableNotices: vi.fn(),
  getBackupDisableNoticeTarget: vi.fn(),
  scrubRepositoryIntegrity: vi.fn(),
  createRepositoryBackup: vi.fn(),
  getLastRepositoryBackupRun: vi.fn(async () => null),
  getBackupRuntimeStatus: vi.fn(),
  cancelBackupOperation: vi.fn(),
  setForegroundArtwork: vi.fn(async () => undefined),
  getRepositoryStorageOverview: vi.fn(),
  scanRepositoryStorageDisk: vi.fn(),
  scanExternalArtworkStorage: vi.fn(),
  openSettingsDirectory: vi.fn(),
  openLogDirectory: vi.fn(),
  openLegalDirectory: vi.fn(),
}));

const libraryApi = vi.hoisted(() => ({
  listTree: vi.fn(),
  search: vi.fn(),
  createGroup: vi.fn(),
  createArtwork: vi.fn(),
  renameNode: vi.fn(),
  trashNodes: vi.fn(),
  listTrash: vi.fn(),
  restoreTrash: vi.fn(),
  permanentlyDeleteTrash: vi.fn(),
  emptyTrash: vi.fn(),
  moveNodes: vi.fn(),
}));

const pinBoardLifecycle = vi.hoisted(() => ({
  preparePinBoardRuntimeChange: vi.fn(),
}));

vi.mock("./api", () => ({ appApi }));
vi.mock("../modules/library/api", () => ({ libraryApi }));
vi.mock("../modules/pin-board/lifecycle", () => pinBoardLifecycle);
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("./WindowTitleBar", () => ({
  WindowTitleBar: ({ onOpenSettings }: { onOpenSettings: () => void }) => (
    <button type="button" onClick={onOpenSettings}>open-settings</button>
  ),
}));
vi.mock("../modules/history/HistoryModule", () => ({
  HistoryModule: () => null,
}));
vi.mock("../modules/authenticity/PublicationView", () => ({
  PublicationView: () => null,
}));
vi.mock("../modules/authenticity/IdentificationView", () => ({
  IdentificationView: () => null,
}));

import { App } from "./App";

describe("App space page", () => {
  afterEach(cleanup);

  beforeEach(() => {
    localStorage.clear();
    vi.clearAllMocks();
    pinBoardLifecycle.preparePinBoardRuntimeChange.mockResolvedValue(undefined);
    appApi.listPendingFileCleanup.mockResolvedValue([]);
    appApi.retryFileCleanup.mockResolvedValue({ failures: [] });
    appApi.acknowledgeBackupDisableNotices.mockResolvedValue(undefined);
    appApi.getBackupDisableNoticeTarget.mockResolvedValue(null);
    appApi.getBackupRuntimeStatus.mockResolvedValue({
      busy: false,
      activeBranchId: null,
      taskKind: null,
      operation: null,
      progressLabel: null,
      progressCurrent: 0,
      progressTotal: 0,
      automaticScheduling: true,
      completionRevision: 0,
    });
    appApi.cancelBackupOperation.mockResolvedValue(true);
    appApi.getRepositoryStorageOverview.mockResolvedValue(storageOverviewFixture());
    appApi.scanRepositoryStorageDisk.mockResolvedValue(storageDiskScanFixture());
  });

  function readyRepository() {
    const repositoryPath = "C:\\repositories\\A";
    appApi.getSettings.mockResolvedValue(settings(repositoryPath));
    appApi.getStartupState.mockResolvedValue(startupReady(repositoryPath));
    appApi.getRepositoryStatus.mockResolvedValue({
      configured: true,
      ready: true,
      rootPath: repositoryPath,
      databasePath: `${repositoryPath}\\lilith-artworks.sqlite3`,
      error: null,
    });
    libraryApi.listTree.mockResolvedValue(tree("Repository artwork", "C:\\work\\A.psd"));
  }

  async function openSpacePage() {
    render(<App />);
    await screen.findByRole("treeitem", { name: /Repository artwork/ });
    fireEvent.click(screen.getByRole("button", { name: "open-settings" }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.nav.space") }));
  }

  it("shows the storage overview and scans disk usage on demand", async () => {
    readyRepository();
    await openSpacePage();

    expect(await screen.findByRole("radio", { name: t("app.storage.mode-recorded") })).toBeTruthy();
    await waitFor(() => expect(appApi.getRepositoryStorageOverview).toHaveBeenCalled());
    expect(screen.getAllByText("2.00 KiB").length).toBeGreaterThan(0);
    expect(screen.getAllByText("4.00×").length).toBeGreaterThan(0);
    expect(screen.getAllByText("8.00×").length).toBeGreaterThan(0);
    expect(screen.getAllByText("Repository artwork").length).toBeGreaterThan(0);
    expect(screen.getByText(/Sketches/)).toBeTruthy();
    expect(appApi.scanRepositoryStorageDisk).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: t("app.storage.scan-disk") }));
    await waitFor(() => expect(appApi.scanRepositoryStorageDisk).toHaveBeenCalledOnce());

    const diskMode = await screen.findByRole("radio", { name: t("app.storage.mode-disk") });
    await waitFor(() => expect(diskMode.getAttribute("aria-checked")).toBe("true"));
    expect(await screen.findByText(t("app.storage.category.board-dds"))).toBeTruthy();
    expect(await screen.findByText(t("app.storage.breakdown-sqlite", { size: "1.00 KiB" }))).toBeTruthy();
    expect(screen.getAllByText("2.50 KiB").length).toBeGreaterThan(0);
  });

  it("lists external artworks apart from the repository disk scope and scans their usage on demand", async () => {
    readyRepository();
    const overview = storageOverviewFixture();
    const internal = overview.artworks[0];
    const external = {
      ...internal,
      artworkId: "external-artwork",
      title: "External artwork",
      groupPath: [],
      location: "external" as const,
      storageRoot: "E:\\Art\\External",
      reachable: false,
      recordedBytes: 1024,
    };
    appApi.getRepositoryStorageOverview.mockResolvedValue({
      ...overview,
      artworks: [internal, external],
      // 两栏各自自洽：库内合计不变，库外单独一项。
      externalRecordedBytes: external.recordedBytes,
      externalCategories: [{ kind: "snapshot", bytes: 1024, fileCount: 1 }],
    });
    appApi.scanExternalArtworkStorage.mockResolvedValue([
      {
        artworkId: "external-artwork",
        title: "External artwork",
        storageRoot: "E:\\Art\\External",
        unavailableReason: null,
        managedBytes: 4096,
        managedFiles: 2,
        otherEntries: 1,
      },
    ]);

    await openSpacePage();

    expect(await screen.findByText(t("app.storage.external-section"))).toBeTruthy();
    expect(await screen.findByText("E:\\Art\\External")).toBeTruthy();
    expect(screen.getByText(t("app.storage.external-summary", { count: 1, size: "1.00 KiB" }))).toBeTruthy();
    // 库外一栏的分类与合计来自同一份后端聚合。
    expect(screen.getByText(`${t("app.storage.category.snapshot")}${t("app.storage.colon")}1.00 KiB`)).toBeTruthy();
    // 外置作品只在库外一栏出现，不重复进库内明细；库内合计也不含它。
    expect(screen.getAllByText(/External artwork/)).toHaveLength(1);
    expect(screen.getByText(t("app.storage.internal-recorded"))).toBeTruthy();
    expect(screen.getByText(t("app.storage.unreachable"))).toBeTruthy();
    expect(appApi.scanExternalArtworkStorage).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: t("app.storage.external-scan") }));

    await waitFor(() => expect(appApi.scanExternalArtworkStorage).toHaveBeenCalledOnce());
    expect(await screen.findByText(`${t("app.storage.work-data", { size: "4.00 KiB" })}${t("app.storage.other-entries", { count: 1 })}`)).toBeTruthy();
  });

  it("disables the disk scan and names the running task while another long task runs", async () => {
    readyRepository();
    const scrub = deferred<RepositoryScrubReport>();
    appApi.scrubRepositoryIntegrity.mockReturnValue(scrub.promise);

    render(<App />);
    await screen.findByRole("treeitem", { name: /Repository artwork/ });
    fireEvent.click(screen.getByRole("button", { name: "open-settings" }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.nav.repository") }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.repository.start-check") }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.nav.space") }));

    const scanButton = await screen.findByRole("button", { name: t("app.storage.scan-disk") });
    await waitFor(() => expect((scanButton as HTMLButtonElement).disabled).toBe(true));
    expect(screen.getByText(t("app.storage.current-task", { label: "" }), { exact: false })).toBeTruthy();

    await act(async () => {
      scrub.resolve({
        historyNodes: 3,
        finalArtifacts: 1,
        certificationRecords: 2,
        pinBoardBitmaps: 5,
        pinBoardMissingDds: 0,
        pinBoardCorruptDds: 0,
        pinBoardOrphanDds: 0,
      });
    });
    await waitFor(() => expect((scanButton as HTMLButtonElement).disabled).toBe(false));
  });

  it("lists the pending cleanup queue and retries a single entry", async () => {
    readyRepository();
    // 调用顺序：启动重放（队列为空，不发写命令）→ 维护面板首次列出 → 重试后刷新。
    appApi.listPendingFileCleanup
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([{
        id: "cleanup-1",
        path: "artworks/artwork-1/snapshots/orphan.lbc",
        pathKind: "repository_file",
        reason: "history_commit_release",
        createdMs: 1,
        lastAttemptMs: 1_700_000_000_000,
        lastError: "history node still referenced",
      }])
      .mockResolvedValue([]);
    appApi.retryFileCleanup.mockResolvedValue({ cleanedCount: 1, pendingCount: 0, skippedArtworks: 0, failures: [] });

    await openSpacePage();

    expect(await screen.findByText("artworks/artwork-1/snapshots/orphan.lbc")).toBeTruthy();
    expect(screen.getByText(t("common.cleanup.reason.history-commit-release"), { exact: false, selector: "small" })).toBeTruthy();
    expect(screen.getByText(t("settings.space.queue-last-failure", { reason: "history node still referenced" }), { exact: false, selector: "small" })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: t("app.action.retry") }));
    await waitFor(() => expect(appApi.retryFileCleanup).toHaveBeenCalledWith(["cleanup-1"]));
    await waitFor(() => expect(screen.queryByText("artworks/artwork-1/snapshots/orphan.lbc")).toBeNull());
    expect(await screen.findByText(t("app.space-maint.cleanup-done", { cleaned: 1, skipped: "" }))).toBeTruthy();
  });

  it("says how many artworks the retry skipped instead of staying silent", async () => {
    readyRepository();
    appApi.listPendingFileCleanup
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([{
        id: "cleanup-2",
        path: "artworks/artwork-1/snapshots/orphan.lbc",
        pathKind: "repository_file",
        reason: "history_commit_release",
        createdMs: 1,
      }])
      .mockResolvedValue([]);
    appApi.retryFileCleanup.mockResolvedValue({
      cleanedCount: 1,
      pendingCount: 0,
      skippedArtworks: 2,
      failures: [],
    });

    await openSpacePage();
    await screen.findByText("artworks/artwork-1/snapshots/orphan.lbc");
    fireEvent.click(screen.getByRole("button", { name: t("app.action.retry") }));

    expect(await screen.findByText(t("app.space-maint.skipped-artworks", { count: 2 }), { exact: false })).toBeTruthy();
  });


  it("does not run the startup cleanup replay when the queue is empty", async () => {
    readyRepository();
    appApi.listPendingFileCleanup.mockResolvedValue([]);

    render(<App />);
    await screen.findByRole("treeitem", { name: /Repository artwork/ });
    await waitFor(() => expect(appApi.listPendingFileCleanup).toHaveBeenCalled());

    // 队列为空是启动常态：不该为了重放去抢写锁（那正是启动被 busy 拦住的来源）。
    expect(appApi.retryFileCleanup).not.toHaveBeenCalled();
  });

  it("keeps the repository usable when the startup cleanup replay is refused", async () => {
    readyRepository();
    appApi.listPendingFileCleanup.mockResolvedValue([{
      id: "cleanup-1",
      path: "artworks/artwork-1/snapshots/orphan.lbc",
      pathKind: "repository_file",
      reason: "history_commit_release",
      createdMs: 1,
      lastAttemptMs: 1_700_000_000_000,
      lastError: null,
    }]);
    // 自动备份正持锁：重放被拒，但界面必须已经完全可用。
    appApi.retryFileCleanup.mockRejectedValue(
      Object.assign(new Error("repository busy"), { code: "repository_busy" }),
    );

    render(<App />);

    await screen.findByRole("treeitem", { name: /Repository artwork/ });
    await waitFor(() => expect(appApi.retryFileCleanup).toHaveBeenCalledWith([]));
    // busy 只留在诊断日志里：不弹提示，也不把仓库停在不可用状态。
    expect(screen.queryByText(/repository busy/)).toBeNull();
    expect(screen.queryByText(t("app.repository.unavailable"), { exact: false })).toBeNull();
  });

  it("requires an explicit confirmation before deleting an external file", async () => {
    readyRepository();
    const externalPath = "D:\\exports\\signed.jpg";
    appApi.listPendingFileCleanup.mockResolvedValue([{
      id: "cleanup-external",
      path: externalPath,
      pathKind: "external_file",
      reason: "publish_certification",
      createdMs: 1,
      lastAttemptMs: null,
      lastError: null,
      expectedSha256: "A".repeat(64),
      artworkTitle: "Repository artwork",
    }]);
    appApi.retryFileCleanup.mockResolvedValue({ cleanedCount: 1, pendingCount: 0, skippedArtworks: 0, failures: [] });

    await openSpacePage();

    // 仓库外条目展示完整路径、所属作品与期望摘要，且不提供「全部重试」入口。
    expect(await screen.findByText(externalPath)).toBeTruthy();
    expect(screen.getByText(t("settings.space.queue-work", { title: "Repository artwork" }), { exact: false, selector: "small" })).toBeTruthy();
    expect(screen.getByText(`${t("settings.space.queue-expected-sha256")}${"A".repeat(64)}`)).toBeTruthy();
    const retryAll = screen.getByRole("button", { name: t("settings.space.retry-all") }) as HTMLButtonElement;
    expect(retryAll.disabled).toBe(true);

    // 点击按钮只打开确认弹窗，不执行删除；必须滑动确认才会真正入队执行。
    fireEvent.click(screen.getByRole("button", { name: t("settings.space.confirm-delete") }));
    const confirm = await screen.findByRole("alertdialog");
    expect(confirm.textContent).toContain(externalPath);
    expect(confirm.textContent).toContain(t("settings.dialog.external-file.work-title", { title: "Repository artwork" }));
    expect(appApi.retryFileCleanup).not.toHaveBeenCalledWith(["cleanup-external"]);

    dragSlideToEnd(t("settings.dialog.external-file.action"));
    await waitFor(() => expect(appApi.retryFileCleanup).toHaveBeenCalledWith(["cleanup-external"]));
  });

  it("scans junk files and cleans the confirmed candidates", async () => {
    readyRepository();
    appApi.scanRepositoryUnreferenced.mockResolvedValue([
      { path: "artworks/artwork-1/snapshots/orphan.lbc", byteSize: 2048, reason: "snapshot unreferenced" },
      { path: "artworks/artwork-1/deltas/a-to-b.lbd", byteSize: 1024, reason: "redundant delta" },
    ]);
    appApi.cleanupRepositoryUnreferenced.mockResolvedValue({ cleanedCount: 2, pendingCount: 0, skippedArtworks: 0, failures: [] });

    await openSpacePage();
    fireEvent.click(await screen.findByRole("button", { name: t("settings.space.start-scan") }));

    expect(await screen.findByText(t("settings.space.scan-found", { count: 2 }))).toBeTruthy();
    expect(screen.getByText("artworks/artwork-1/snapshots/orphan.lbc")).toBeTruthy();
    expect(screen.getByText("snapshot unreferenced · 2.00 KiB")).toBeTruthy();
    expect(screen.getByText("redundant delta · 1.00 KiB")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: t("settings.space.cleanup-selected") }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.dialog.scan.action", { count: 2 }) }));

    await waitFor(() => expect(appApi.cleanupRepositoryUnreferenced).toHaveBeenCalledWith([
      "artworks/artwork-1/snapshots/orphan.lbc",
      "artworks/artwork-1/deltas/a-to-b.lbd",
    ]));
    expect(await screen.findByText(t("app.space-maint.purge-done", { cleaned: 2 }))).toBeTruthy();
  });
});
