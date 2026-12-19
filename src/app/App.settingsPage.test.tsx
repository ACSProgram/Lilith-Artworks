import { t } from "../shared/i18n";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import packageInfo from "../../package.json";
import { deferred, settings, startupReady, tree } from "./repositoryTestSupport";

const appApi = vi.hoisted(() => ({
  getSettings: vi.fn(),
  saveSettings: vi.fn(),
  getRepositoryStatus: vi.fn(),
  getStartupState: vi.fn(),
  probeStartupPath: vi.fn(),
  createStartupRepository: vi.fn(),
  adoptStartupRepository: vi.fn(),
  quitApplication: vi.fn(),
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

const historyApi = vi.hoisted(() => ({ get: vi.fn() }));

vi.mock("./api", () => ({ appApi }));
vi.mock("../modules/library/api", () => ({ libraryApi }));
vi.mock("../modules/history/api", () => ({ historyApi }));
vi.mock("../modules/pin-board/lifecycle", () => pinBoardLifecycle);
const dialog = vi.hoisted(() => ({ open: vi.fn() }));

vi.mock("@tauri-apps/plugin-dialog", () => dialog);
vi.mock("./WindowTitleBar", () => ({
  WindowTitleBar: ({ onOpenSettings }: { onOpenSettings: () => void }) => (
    <button type="button" onClick={onOpenSettings}>open-settings</button>
  ),
}));
vi.mock("../modules/history/HistoryModule", () => ({
  HistoryModule: ({ selectedBranchId, onSelectBranch }: {
    selectedBranchId: string | null;
    onSelectBranch: (branchId: string) => void;
  }) => (
    <div>
      <span data-testid="selected-branch">{selectedBranchId ?? "none"}</span>
      <button type="button" onClick={() => onSelectBranch("shared-branch-id")}>select-shared-branch</button>
    </div>
  ),
}));
vi.mock("../modules/authenticity/PublicationView", () => ({
  PublicationView: () => null,
}));
vi.mock("../modules/authenticity/IdentificationView", () => ({
  IdentificationView: () => null,
}));

import { App } from "./App";

describe("App settings and repository page", () => {
  afterEach(cleanup);

  beforeEach(() => {
    localStorage.clear();
    vi.clearAllMocks();
    historyApi.get.mockImplementation(async (artworkId: string) => ({
      artworkId, artworkTitle: "Repository artwork", branches: [], nodes: [],
    }));
    pinBoardLifecycle.preparePinBoardRuntimeChange.mockResolvedValue(undefined);
    appApi.getStartupState.mockResolvedValue(startupReady("C:\\repositories\\A"));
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
  });

  it("isolates a cloned repository selected from the start screen", async () => {
    const repositoryA = "C:\\repositories\\A";
    const repositoryB = "C:\\repositories\\B-clone";
    const oldSearch = deferred<Array<{
      id: string;
      kind: "artwork";
      title: string;
      breadcrumb: string;
      ancestorIds: string[];
      sourcePath: string;
    }>>();
    let activeRepository: "A" | "B" = "A";

    appApi.getSettings.mockResolvedValue(settings(repositoryA));
    appApi.getStartupState.mockResolvedValue(startupReady(repositoryA));
    appApi.getRepositoryStatus.mockImplementation(async () => ({
      configured: true,
      ready: true,
      rootPath: activeRepository === "A" ? repositoryA : repositoryB,
      databasePath: `${activeRepository === "A" ? repositoryA : repositoryB}\\lilith-artworks.sqlite3`,
      error: null,
    }));
    dialog.open.mockResolvedValue(repositoryB);
    appApi.probeStartupPath.mockResolvedValue(startupReady(repositoryB));
    appApi.adoptStartupRepository.mockImplementation(async () => {
      activeRepository = "B";
      return startupReady(repositoryB);
    });
    libraryApi.listTree.mockImplementation(async () => activeRepository === "A"
      ? tree("Repository A artwork", "C:\\work\\A.psd")
      : tree("Repository B artwork", "C:\\work\\B.psd"));
    libraryApi.search.mockReturnValue(oldSearch.promise);

    render(<App />);

    const artworkA = await screen.findByRole("treeitem", { name: /Repository A artwork/ });
    fireEvent.click(artworkA);
    // 激活要先等历史预读完成，工作区在数据就绪后才挂载。
    fireEvent.click(await screen.findByRole("button", { name: "select-shared-branch" }));
    expect(screen.getByTestId("selected-branch").textContent).toBe("shared-branch-id");

    fireEvent.change(screen.getByPlaceholderText(t("library.search.placeholder")), {
      target: { value: "only-in-a" },
    });
    await waitFor(() => expect(libraryApi.search).toHaveBeenCalledWith("only-in-a"));

    fireEvent.click(screen.getByRole("button", { name: "open-settings" }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.nav.repository") }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.repository.change-repository") }));

    await waitFor(() => expect(appApi.adoptStartupRepository).toHaveBeenCalledWith(repositoryB));

    const artworkB = await screen.findByRole("treeitem", { name: /Repository B artwork/ });
    expect(screen.queryByText("Repository A artwork")).toBeNull();
    expect(screen.queryByTestId("selected-branch")).toBeNull();

    oldSearch.resolve([{
      id: "shared-artwork-id",
      kind: "artwork",
      title: "Stale repository A result",
      breadcrumb: "Repository A",
      ancestorIds: [],
      sourcePath: "C:\\work\\A.psd",
    }]);
    await Promise.resolve();
    expect(screen.queryByText("Stale repository A result")).toBeNull();

    fireEvent.click(artworkB);
    const selectedBranch = await screen.findByTestId("selected-branch");
    expect(selectedBranch.textContent).toBe("none");
    expect((screen.getByPlaceholderText(t("library.search.placeholder")) as HTMLInputElement).value).toBe("");
  });

  it("shows the repository scrub report including pin-board DDS counts", async () => {
    const repositoryPath = "C:\\repositories\\A";
    appApi.getSettings.mockResolvedValue(settings(repositoryPath));
    appApi.getRepositoryStatus.mockResolvedValue({
      configured: true,
      ready: true,
      rootPath: repositoryPath,
      databasePath: `${repositoryPath}\\lilith-artworks.sqlite3`,
      error: null,
    });
    appApi.scrubRepositoryIntegrity.mockResolvedValue({
      historyNodes: 3,
      finalArtifacts: 1,
      certificationRecords: 2,
      pinBoardBitmaps: 5,
      pinBoardMissingDds: 0,
      pinBoardCorruptDds: 0,
      pinBoardOrphanDds: 0,
    });
    libraryApi.listTree.mockResolvedValue(tree("Repository artwork", "C:\\work\\A.psd"));

    render(<App />);
    await screen.findByRole("treeitem", { name: /Repository artwork/ });
    fireEvent.click(screen.getByRole("button", { name: "open-settings" }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.nav.repository") }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.repository.start-check") }));

    expect(
      await screen.findByText(
        t("app.integrity-maint.passed", { nodes: 3, finalArtifacts: 1, certifications: 2, bitmaps: 5 }),
      ),
    ).toBeTruthy();
  });

  it("warns when the repository scrub reports pin-board DDS problems", async () => {
    const repositoryPath = "C:\\repositories\\A";
    appApi.getSettings.mockResolvedValue(settings(repositoryPath));
    appApi.getRepositoryStatus.mockResolvedValue({
      configured: true,
      ready: true,
      rootPath: repositoryPath,
      databasePath: `${repositoryPath}\\lilith-artworks.sqlite3`,
      error: null,
    });
    appApi.scrubRepositoryIntegrity.mockResolvedValue({
      historyNodes: 3,
      finalArtifacts: 1,
      certificationRecords: 2,
      pinBoardBitmaps: 5,
      pinBoardMissingDds: 1,
      pinBoardCorruptDds: 0,
      pinBoardOrphanDds: 2,
    });
    libraryApi.listTree.mockResolvedValue(tree("Repository artwork", "C:\\work\\A.psd"));

    render(<App />);
    await screen.findByRole("treeitem", { name: /Repository artwork/ });
    fireEvent.click(screen.getByRole("button", { name: "open-settings" }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.nav.repository") }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.repository.start-check") }));

    expect(
      await screen.findByText(
        t("app.integrity-maint.pin-board-issues", { missing: 1, corrupt: 0, orphan: 2, total: 5 }),
      ),
    ).toBeTruthy();
  });

  it("shows release identity and opens the bundled legal directory", async () => {
    const repositoryPath = "C:\\repositories\\A";
    appApi.getSettings.mockResolvedValue(settings(repositoryPath));
    appApi.getRepositoryStatus.mockResolvedValue({
      configured: true,
      ready: true,
      rootPath: repositoryPath,
      databasePath: `${repositoryPath}\\lilith-artworks.sqlite3`,
      error: null,
    });
    appApi.openLegalDirectory.mockResolvedValue(undefined);
    libraryApi.listTree.mockResolvedValue(tree("Repository artwork", "C:\\work\\A.psd"));

    render(<App />);
    await screen.findByRole("treeitem", { name: /Repository artwork/ });
    fireEvent.click(screen.getByRole("button", { name: "open-settings" }));

    expect(await screen.findByText(`Lilith Artworks ${packageInfo.version}`)).toBeTruthy();
    expect(screen.getByText(/Copyright 2026 ACSProgram/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("settings.general.view-license") }));
    await waitFor(() => expect(appApi.openLegalDirectory).toHaveBeenCalledOnce());
  });

  it("opens the affected branch without acknowledging its backup notice", async () => {
    const repositoryPath = "C:\\repositories\\A";
    appApi.getSettings.mockResolvedValue(settings(repositoryPath));
    appApi.getRepositoryStatus.mockResolvedValue({
      configured: true,
      ready: true,
      rootPath: repositoryPath,
      databasePath: `${repositoryPath}\\lilith-artworks.sqlite3`,
      error: null,
    });
    appApi.getBackupDisableNoticeTarget.mockResolvedValue({
      artworkId: "shared-artwork-id",
      branchId: "failed-branch-id",
    });
    libraryApi.listTree.mockResolvedValue(tree(
      "Repository artwork",
      "C:\\work\\A.psd",
      1,
    ));

    render(<App />);
    await screen.findByText(t("library.alert.backup-disabled-count", { count: 1 }));
    fireEvent.click(screen.getByRole("button", { name: t("library.alert.open-branch-settings") }));

    await waitFor(() => {
      expect(appApi.getBackupDisableNoticeTarget).toHaveBeenCalledOnce();
      expect(screen.getByTestId("selected-branch").textContent).toBe("failed-branch-id");
    });
    expect(appApi.acknowledgeBackupDisableNotices).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: t("common.action.got-it") }));
    await waitFor(() => expect(appApi.acknowledgeBackupDisableNotices)
      .toHaveBeenCalledWith(["shared-artwork-id"]));
  });

  it("settles the open pin board before switching repository from settings", async () => {
    const repositoryA = "C:\\repositories\\A";
    const repositoryB = "C:\\repositories\\B";
    const settle = deferred<void>();
    pinBoardLifecycle.preparePinBoardRuntimeChange.mockReturnValue(settle.promise);
    appApi.getSettings.mockResolvedValue(settings(repositoryA));
    appApi.getStartupState.mockResolvedValue(startupReady(repositoryA));
    appApi.getRepositoryStatus.mockResolvedValue({
      configured: true,
      ready: true,
      rootPath: repositoryA,
      databasePath: `${repositoryA}\\lilith-artworks.sqlite3`,
      error: null,
    });
    dialog.open.mockResolvedValue(repositoryB);
    appApi.probeStartupPath.mockResolvedValue(startupReady(repositoryB));
    appApi.adoptStartupRepository.mockResolvedValue(startupReady(repositoryB));
    libraryApi.listTree.mockResolvedValue(tree("Repository A artwork", "C:\\work\\A.psd"));

    render(<App />);
    await screen.findByRole("treeitem", { name: /Repository A artwork/ });
    fireEvent.click(screen.getByRole("button", { name: "open-settings" }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.nav.repository") }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.repository.change-repository") }));

    await waitFor(() => expect(pinBoardLifecycle.preparePinBoardRuntimeChange).toHaveBeenCalledOnce());
    // 素材板结算完成之前不得释放旧仓库。
    expect(appApi.adoptStartupRepository).not.toHaveBeenCalled();

    await act(async () => {
      settle.resolve();
      await settle.promise;
    });
    await waitFor(() => expect(appApi.adoptStartupRepository).toHaveBeenCalledWith(repositoryB));
  });

  it("creates a new repository from the start screen after the user confirms", async () => {
    const repositoryB = "C:\\repositories\\missing";
    appApi.getSettings.mockResolvedValue(settings(""));
    appApi.getStartupState.mockResolvedValue({
      status: "noAddress",
      path: "",
      targetVersion: 7,
      oldRootKept: false,
    });
    dialog.open.mockResolvedValue(repositoryB);
    appApi.probeStartupPath.mockResolvedValue({
      status: "missing",
      path: repositoryB,
      targetVersion: 7,
      oldRootKept: false,
    });
    appApi.createStartupRepository.mockResolvedValue(startupReady(repositoryB));
    appApi.getRepositoryStatus.mockResolvedValue({
      configured: true,
      ready: true,
      rootPath: repositoryB,
      databasePath: `${repositoryB}\\lilith-artworks.sqlite3`,
      error: null,
    });
    libraryApi.listTree.mockResolvedValue(tree("Repository B artwork", "C:\\work\\B.psd"));

    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: t("app.startup.choose-repository-folder-button") }));
    expect(await screen.findByRole("button", { name: t("app.startup.create-repository") })).toBeTruthy();
    expect(appApi.createStartupRepository).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: t("app.startup.create-repository") }));
    await waitFor(() => expect(appApi.createStartupRepository).toHaveBeenCalledWith(repositoryB));
    await screen.findByRole("treeitem", { name: /Repository B artwork/ });
  });

  it("warns about a non-repository folder without writing anything", async () => {
    const occupied = "C:\\repositories\\occupied";
    appApi.getSettings.mockResolvedValue(settings(""));
    appApi.getStartupState.mockResolvedValue({
      status: "noAddress",
      path: "",
      targetVersion: 7,
      oldRootKept: false,
    });
    dialog.open.mockResolvedValue(occupied);
    appApi.probeStartupPath.mockResolvedValue({
      status: "nonRepositoryDirectory",
      path: occupied,
      targetVersion: 7,
      oldRootKept: false,
    });

    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: t("app.startup.choose-repository-folder-button") }));
    expect((await screen.findAllByText(t("app.startup.heading.not-a-repository"))).length).toBeGreaterThan(0);
    expect(appApi.createStartupRepository).not.toHaveBeenCalled();
    expect(appApi.adoptStartupRepository).not.toHaveBeenCalled();
  });

  it("keeps the settings dialog open and reloads after a revision conflict", async () => {
    const repositoryPath = "C:\\repositories\\A";
    appApi.getSettings.mockResolvedValue(settings(repositoryPath));
    appApi.getRepositoryStatus.mockResolvedValue({
      configured: true,
      ready: true,
      rootPath: repositoryPath,
      databasePath: `${repositoryPath}\\lilith-artworks.sqlite3`,
      error: null,
    });
    appApi.saveSettings.mockRejectedValue(Object.assign(
      new Error("设置已被其他入口修改，请重新加载后再保存"),
      { code: "settings_conflict" },
    ));
    libraryApi.listTree.mockResolvedValue(tree("Repository artwork", "C:\\work\\A.psd"));

    render(<App />);
    await screen.findByRole("treeitem", { name: /Repository artwork/ });
    fireEvent.click(screen.getByRole("button", { name: "open-settings" }));
    fireEvent.click(await screen.findByRole("button", { name: t("common.action.save") }));

    expect(await screen.findByText(t("errors.app.settings.service.settings-conflict"))).toBeTruthy();
    // 冲突后重新读取设置与仓库状态，弹窗保持打开让用户确认后再保存。
    await waitFor(() => expect(appApi.getSettings.mock.calls.length).toBeGreaterThanOrEqual(3));
    expect(screen.getByRole("dialog", { name: t("common.label.settings") })).toBeTruthy();
  });

  it("blocks the repository switch when the pin board cannot be settled", async () => {
    const repositoryA = "C:\\repositories\\A";
    const repositoryB = "C:\\repositories\\B";
    pinBoardLifecycle.preparePinBoardRuntimeChange.mockRejectedValue(
      new Error("pin board settle failed"),
    );
    appApi.getSettings.mockResolvedValue(settings(repositoryA));
    appApi.getStartupState.mockResolvedValue(startupReady(repositoryA));
    appApi.getRepositoryStatus.mockResolvedValue({
      configured: true,
      ready: true,
      rootPath: repositoryA,
      databasePath: `${repositoryA}\\lilith-artworks.sqlite3`,
      error: null,
    });
    dialog.open.mockResolvedValue(repositoryB);
    libraryApi.listTree.mockResolvedValue(tree("Repository A artwork", "C:\\work\\A.psd"));

    render(<App />);
    await screen.findByRole("treeitem", { name: /Repository A artwork/ });
    fireEvent.click(screen.getByRole("button", { name: "open-settings" }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.nav.repository") }));
    fireEvent.click(await screen.findByRole("button", { name: t("settings.repository.change-repository") }));

    expect(await screen.findByText("pin board settle failed")).toBeTruthy();
    expect(appApi.probeStartupPath).not.toHaveBeenCalled();
    expect(appApi.adoptStartupRepository).not.toHaveBeenCalled();
    // 切换被中止，旧仓库工作区保持可用。
    expect(screen.getByRole("treeitem", { name: /Repository A artwork/ })).toBeTruthy();
  });
});
