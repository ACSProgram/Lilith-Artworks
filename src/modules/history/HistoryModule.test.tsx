import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { resetI18nForTests, setPreference, SOURCE_LOCALE, t, UI_LOCALES } from "../../shared/i18n";
import { messagesByLocale } from "../../shared/i18n/messages";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { dragSlideToEnd } from "../../shared/slideToConfirmTesting";
import { HistoryModule } from "./HistoryModule";
import type { BackupRuntimeStatus } from "../../shared/backupRuntime";
import type { ArtworkBranch, ArtworkHistory, HistoryNode } from "./types";

const controller = vi.hoisted(() => ({ useHistoryController: vi.fn() }));
vi.mock("./useHistoryController", () => controller);
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(), save: vi.fn() }));

const idleRuntime: BackupRuntimeStatus = {
  busy: false,
  activeBranchId: null,
  taskKind: null,
  operation: null,
  progressLabel: null,
  progressCurrent: 0,
  progressTotal: 0,
  automaticScheduling: false,
  completionRevision: 0,
};

function node(id: string, title: string, parentId: string | null, branchId: string, createdMs: number): HistoryNode {
  return {
    id,
    createdOnBranchId: branchId,
    parentId,
    title,
    note: "",
    commitKind: "manual",
    isCheckpoint: false,
    createdMs,
    logicalSize: 100,
    chunkFileSize: 50,
    sha256: "a".repeat(64),
    chunkCount: 1,
    verifiedMs: null,
    verifyError: null,
    verifyIssue: null,
  };
}

const branches: ArtworkBranch[] = [
  {
    id: "main",
    title: "Main",
    sourcePath: "C:\\work\\main.psd",
    headHistoryId: "main-head",
    createdFromHistoryId: null,
    backupEnabled: true,
    backupIntervalMinutes: 10,
    backupQuickEnabled: false,
    lastCheckMs: null,
    lastSuccessMs: null,
    lastCheckElapsedMs: null,
    lastCheckMode: null,
    lastError: null,
    consecutiveBackupFailures: 0,
    backupRetryAtMs: null,
    backupDisableNoticePending: false,
    finalArtifactLocked: false,
    publishedCount: 0,
    verifyError: null,
    verifyFailureCount: 0,
    verifyUnverifiableCount: 0,
    verifyIssue: null,
    verifiedMs: null,
  },
  {
    id: "other",
    title: "Other",
    sourcePath: "C:\\work\\other.psd",
    headHistoryId: "other-head",
    createdFromHistoryId: "root",
    backupEnabled: true,
    backupIntervalMinutes: 10,
    backupQuickEnabled: false,
    lastCheckMs: null,
    lastSuccessMs: null,
    lastCheckElapsedMs: null,
    lastCheckMode: null,
    lastError: null,
    consecutiveBackupFailures: 0,
    backupRetryAtMs: null,
    backupDisableNoticePending: false,
    finalArtifactLocked: false,
    publishedCount: 0,
    verifyError: null,
    verifyFailureCount: 0,
    verifyUnverifiableCount: 0,
    verifyIssue: null,
    verifiedMs: null,
  },
];

const history: ArtworkHistory = {
  artworkId: "artwork-1",
  artworkTitle: "Artwork",
  branches,
  nodes: [
    node("root", "Root", null, "main", 1),
    node("middle", "Middle", "root", "main", 2),
    node("main-head", "Main head", "middle", "main", 3),
    node("other-head", "Other head", "root", "other", 4),
  ],
};

/** 与默认标题一致、未改名的自动备份节点：精简时属于可安全删除的那一类。 */
const automaticHistory: ArtworkHistory = {
  ...history,
  nodes: [
    node("root", "Root", null, "main", 1),
    { ...node("auto", "自动备份", "root", "main", 2), commitKind: "automatic" },
    node("main-head", "Main head", "auto", "main", 3),
    node("other-head", "Other head", "root", "other", 4),
  ],
};

function controllerReturn(overrides: Record<string, unknown> = {}) {
  return {
    history,
    loading: false,
    busy: false,
    runtime: idleRuntime,
    visibleRuntime: idleRuntime,
    commitError: null,
    clearCommitError: vi.fn(),
    saveBranch: vi.fn().mockResolvedValue(undefined),
    commitBranch: vi.fn(),
    restoreNode: vi.fn(),
    compactNodes: vi.fn(),
    deleteBranch: vi.fn(),
    resetArtworkHistory: vi.fn(),
    reverifyBranch: vi.fn(),
    deleteSubtree: vi.fn(),
    setCheckpoint: vi.fn(),
    forkBranch: vi.fn(),
    renameNode: vi.fn(),
    readNodeFormat: vi.fn().mockResolvedValue("v2"),
    readNodeThumbnail: vi.fn().mockResolvedValue({ dataUrl: null, supported: true }),
    refreshNodeThumbnail: vi.fn().mockResolvedValue(null),
    cancelOperation: vi.fn(),
    ...overrides,
  };
}

describe("HistoryModule overview interactions", () => {
  beforeEach(() => {
    controller.useHistoryController.mockReturnValue(controllerReturn());
  });

  afterEach(() => cleanup());

  it("enters compact mode without leaving the overview", () => {
    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    fireEvent.click(screen.getByRole("button", { name: t("history.compact.start") }));
    expect(screen.getByText(t("history.compact.title", { title: "Main" }))).toBeTruthy();
    expect(screen.getByRole("button", { name: t("history.view.overview") }).classList.contains("active")).toBe(true);

    fireEvent.click(screen.getByText("Middle").closest("button")!);
    expect(screen.getByText(t("history.compact.selected-count", { count: 1 }))).toBeTruthy();
  });

  it("selects a uniquely containing branch on double click without changing views", () => {
    const onSelectBranch = vi.fn();
    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={onSelectBranch}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    fireEvent.doubleClick(screen.getByText("Other head").closest("button")!);
    expect(onSelectBranch).toHaveBeenCalledWith("other");
    expect(screen.getByRole("button", { name: t("history.view.overview") }).classList.contains("active")).toBe(true);
  });

  it("requires a second confirmation before removing manual or renamed nodes", async () => {
    const compactNodes = vi.fn().mockResolvedValue(true);
    controller.useHistoryController.mockReturnValue(controllerReturn({ compactNodes }));

    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    fireEvent.click(screen.getByRole("button", { name: t("history.compact.start") }));
    fireEvent.click(screen.getByText("Middle").closest("button")!);
    fireEvent.click(screen.getByRole("button", { name: t("history.compact.delete-nodes") }));

    expect(screen.getByRole("heading", { name: t("history.compact.delete-nodes") })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("history.confirm.compact-action") }));

    expect(screen.getByRole("heading", { name: t("history.confirm.compact-warning-title") })).toBeTruthy();
    expect(screen.getByText(t("history.confirm.compact-warning-subject", {
        count: 1,
        parts: [
          t("history.confirm.important-manual", { count: 1 }),
          t("history.confirm.important-renamed", { count: 1 }),
        ].join(t("history.common.list-separator")),
      }))).toBeTruthy();
    expect(compactNodes).not.toHaveBeenCalled();

    // 第二次确认只提供滑动控件，点不开：必须在轨迹上拖到底才会执行。
    fireEvent.click(screen.getByRole("slider", { name: t("history.confirm.compact-warning-action") }));
    expect(compactNodes).not.toHaveBeenCalled();

    dragSlideToEnd(t("history.confirm.compact-warning-action"));
    await waitFor(() => expect(compactNodes).toHaveBeenCalledTimes(1));
  });

  it("deletes plain automatic backups after a single confirmation", async () => {
    const compactNodes = vi.fn().mockResolvedValue(true);
    controller.useHistoryController.mockReturnValue(controllerReturn({
      compactNodes,
      history: automaticHistory,
    }));

    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    fireEvent.click(screen.getByRole("button", { name: t("history.compact.start") }));
    // 「自动备份」同时出现在分支设置的分组标题上，这里只取历史节点卡片。
    const autoCard = screen.getAllByText(t("common.label.auto-backup-title"))
      .find((element) => element.closest(".history-node-card"));
    fireEvent.click(autoCard!.closest("button")!);
    fireEvent.click(screen.getByRole("button", { name: t("history.compact.delete-nodes") }));
    fireEvent.click(screen.getByRole("button", { name: t("history.confirm.compact-action") }));

    await waitFor(() => expect(compactNodes).toHaveBeenCalledTimes(1));
    // 全部是未改名的自动备份节点：不再出现第二次确认的滑动控件。
    expect(screen.queryByRole("slider", { name: t("history.confirm.compact-warning-action") })).toBeNull();
  });

  it("drops nodes that no longer exist from the compact selection", () => {
    const historyModule = () => <HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />;
    controller.useHistoryController.mockReturnValue(controllerReturn());

    const view = render(historyModule());
    fireEvent.click(screen.getByRole("button", { name: t("history.compact.start") }));
    fireEvent.click(screen.getByText("Middle").closest("button")!);
    expect(screen.getByText(t("history.compact.selected-count", { count: 1 }))).toBeTruthy();

    // 精简中途被取消后该节点已经不在树里：计数不能继续把它算在内。
    controller.useHistoryController.mockReturnValue(controllerReturn({
      history: { ...history, nodes: history.nodes.filter((item) => item.id !== "middle") },
    }));
    view.rerender(historyModule());

    expect(screen.getByText(t("history.compact.selected-count", { count: 0 }))).toBeTruthy();
  });

  it("resets the whole artwork only after the menu, a click and the slide", async () => {
    const resetArtworkHistory = vi.fn().mockResolvedValue(true);
    controller.useHistoryController.mockReturnValue(controllerReturn({ resetArtworkHistory }));

    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    fireEvent.click(screen.getByTitle(t("history.more.aria-label")));
    fireEvent.click(screen.getByRole("button", { name: t("history.action.reset-artwork") }));

    // 破坏性入口先收在二级菜单里；弹窗第一道只是普通确认，点「继续」也不会执行。
    expect(screen.getByRole("heading", { name: t("history.action.reset-artwork") })).toBeTruthy();
    expect(screen.queryByRole("slider", { name: t("history.confirm.reset-final-action") })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: t("history.confirm.continue") }));
    expect(resetArtworkHistory).not.toHaveBeenCalled();

    // 第二道必须把滑块拖到底。
    expect(screen.getByText(t("history.confirm.reset-final-subject", { branches: 2, nodes: 4 }))).toBeTruthy();
    dragSlideToEnd(t("history.confirm.reset-final-action"));
    await waitFor(() => expect(resetArtworkHistory).toHaveBeenCalledTimes(1));
  });

  it("runs the confirmation dialog's cancel against the operation while it is busy", async () => {
    const cancelOperation = vi.fn();
    // 精简挂起不返回：弹窗停在运行态，正是用户会去点取消的那一刻。
    const compactNodes = vi.fn(() => new Promise<boolean>(() => {}));
    const historyModule = () => <HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />;
    controller.useHistoryController.mockReturnValue(controllerReturn({
      compactNodes,
      cancelOperation,
      history: automaticHistory,
    }));

    const view = render(historyModule());
    fireEvent.click(screen.getByRole("button", { name: t("history.compact.start") }));
    const autoCard = screen.getAllByText(t("common.label.auto-backup-title"))
      .find((element) => element.closest(".history-node-card"));
    fireEvent.click(autoCard!.closest("button")!);
    fireEvent.click(screen.getByRole("button", { name: t("history.compact.delete-nodes") }));
    fireEvent.click(screen.getByRole("button", { name: t("history.confirm.compact-action") }));
    await waitFor(() => expect(compactNodes).toHaveBeenCalledTimes(1));

    // 操作已在运行：弹窗只剩「取消操作」这一个出口，而且它必须作用在操作上。
    controller.useHistoryController.mockReturnValue(controllerReturn({
      compactNodes,
      cancelOperation,
      history: automaticHistory,
      busy: true,
    }));
    view.rerender(historyModule());

    expect(screen.queryByRole("button", { name: t("common.action.cancel") })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: t("common.action.cancel-operation") }));
    expect(cancelOperation).toHaveBeenCalledTimes(1);
  });

  it("puts the operation progress on its own row under the title", () => {
    const running: BackupRuntimeStatus = {
      ...idleRuntime,
      busy: true,
      taskKind: "userOperation",
      progressLabel: "正在检查历史文件",
      progressCurrent: 1,
      progressTotal: 2,
    };
    controller.useHistoryController.mockReturnValue(controllerReturn({
      runtime: running,
      visibleRuntime: running,
    }));

    const { container } = render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    const progress = container.querySelector(".operation-progress");
    expect(progress).toBeTruthy();
    expect(progress!.parentElement?.classList.contains("history-header")).toBe(true);
    expect(progress!.closest(".history-header-actions")).toBeNull();
    expect(screen.getByRole("heading", { name: "Artwork" })).toBeTruthy();
  });

  it("keeps drafts editable while a background task holds the write lock", () => {
    const background: BackupRuntimeStatus = { ...idleRuntime, busy: true, taskKind: "automaticBackup" };
    controller.useHistoryController.mockReturnValue(controllerReturn({
      runtime: background,
      visibleRuntime: background,
    }));

    const historyModule = () => <HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />;
    const view = render(historyModule());

    const branchName = screen.getByLabelText(t("history.branch-settings.name-aria-label")) as HTMLInputElement;
    const commitNote = document.querySelector<HTMLInputElement>("#commit-note")!;
    expect(branchName.disabled).toBe(false);
    expect(commitNote.disabled).toBe(false);
    expect((screen.getByRole("button", { name: t("app.startup.pending-commit") }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: t("history.compact.start") }) as HTMLButtonElement).disabled).toBe(true);

    const ownOperation: BackupRuntimeStatus = { ...idleRuntime, busy: true, taskKind: "userOperation" };
    controller.useHistoryController.mockReturnValue(controllerReturn({
      runtime: ownOperation,
      visibleRuntime: ownOperation,
    }));
    view.rerender(historyModule());

    expect((screen.getByLabelText(t("history.branch-settings.name-aria-label")) as HTMLInputElement).disabled).toBe(true);
    expect(document.querySelector<HTMLInputElement>("#commit-note")!.disabled).toBe(true);
  });

  it("keeps the compact delete locked while a background task runs", () => {
    const historyModule = () => <HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />;
    controller.useHistoryController.mockReturnValue(controllerReturn({ history: automaticHistory }));

    const view = render(historyModule());
    fireEvent.click(screen.getByRole("button", { name: t("history.compact.start") }));
    const autoCard = screen.getAllByText(t("common.label.auto-backup-title"))
      .find((element) => element.closest(".history-node-card"));
    fireEvent.click(autoCard!.closest("button")!);
    expect((screen.getByRole("button", { name: t("history.compact.delete-nodes") }) as HTMLButtonElement).disabled).toBe(false);

    const background: BackupRuntimeStatus = { ...idleRuntime, busy: true, taskKind: "automaticBackup" };
    controller.useHistoryController.mockReturnValue(controllerReturn({
      history: automaticHistory,
      runtime: background,
      visibleRuntime: background,
    }));
    view.rerender(historyModule());

    expect((screen.getByRole("button", { name: t("history.compact.delete-nodes") }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("re-queues a failed chain verification from the branch status row", () => {
    const reverifyBranch = vi.fn();
    const failedBranch = {
      ...branches[0],
      verifyError: "历史节点 ab12 完整性校验失败：snapshot 摘要与历史数据库不匹配",
      verifyFailureCount: 1,
      verifyUnverifiableCount: 0,
      verifiedMs: null,
    };
    controller.useHistoryController.mockReturnValue(controllerReturn({
      reverifyBranch,
      history: { ...history, branches: [failedBranch, branches[1]] },
    }));

    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    expect(screen.getByText(t("history.schedule.verify-failed-summary", { count: 1 }))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("history.schedule.view-verify-issues") }));
    fireEvent.click(screen.getByRole("button", { name: t("history.schedule.reverify-button") }));
    expect(reverifyBranch).toHaveBeenCalledWith("main");
  });
});

describe("HistoryModule node inspector", () => {
  beforeEach(() => {
    controller.useHistoryController.mockReturnValue(controllerReturn());
  });

  afterEach(() => cleanup());

  it("shows the selected node's ChunkFile format in branch view", async () => {
    const readNodeFormat = vi.fn().mockResolvedValue("v2");
    controller.useHistoryController.mockReturnValue(controllerReturn({ readNodeFormat }));

    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    fireEvent.click(screen.getByRole("button", { name: t("history.branch-settings.current-branch") }));
    fireEvent.click(screen.getByRole("button", { name: /Main head/ }));

    expect(await screen.findByText(t("settings.repository.storage-format-v2"))).toBeTruthy();
    expect(readNodeFormat).toHaveBeenCalledWith("main-head");
  });

  it("tints unreadable nodes and explains what happened in the inspector", () => {
    const broken: ArtworkHistory = {
      ...history,
      nodes: history.nodes.map((node) => node.id === "main-head"
        ? {
          ...node,
          verifyIssue: "missing" as const,
          verifyError: "verify error: missing snapshot",
        }
        : node),
    };
    controller.useHistoryController.mockReturnValue(controllerReturn({ history: broken }));

    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    // 概览卡片整块染色，并在标签区直接说「文件丢失」，不再出现校验术语。
    const card = screen.getByRole("button", { name: /Main head/ });
    expect(card.classList.contains("verify-missing")).toBe(true);
    expect(within(card).getByText(t("history.verify.issue.missing"))).toBeTruthy();
    expect(card.getAttribute("title")).toContain(t("history.verify.notice.missing"));
    expect(screen.getByRole("button", { name: /Middle/ }).classList.contains("verify-missing")).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: t("history.branch-settings.current-branch") }));
    fireEvent.click(screen.getByRole("button", { name: /Main head/ }));

    // 节点信息栏给出同一结论，并把技术原文留在下面一行。
    expect(screen.getAllByText(t("history.verify.issue.missing")).length).toBeGreaterThan(1);
    expect(screen.getByText(/verify error: missing snapshot/)).toBeTruthy();
  });

  /// 被更深的坏节点挡住时既不能判坏也不能判好：灰底、虚线、「无法检查」，
  /// 并且说明里点明问题出在后续版本，而不是该版本自己。
  it("marks a node that could not be checked as unknown instead of broken", () => {
    const blocked: ArtworkHistory = {
      ...history,
      nodes: history.nodes.map((node) => node.id === "middle"
        ? {
          ...node,
          verifyIssue: "unverifiable" as const,
          verifyError: "verify error: delta missing",
        }
        : node),
    };
    controller.useHistoryController.mockReturnValue(controllerReturn({ history: blocked }));

    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    const card = screen.getByRole("button", { name: /Middle/ });
    expect(card.classList.contains("verify-unverifiable")).toBe(true);
    expect(card.classList.contains("verify-missing")).toBe(false);
    expect(within(card).getByText(t("history.verify.issue.unverifiable"))).toBeTruthy();
    expect(card.getAttribute("title")).toContain(t("history.verify.notice.unverifiable"));

    fireEvent.click(screen.getByRole("button", { name: t("history.branch-settings.current-branch") }));
    // 切换视图会重建卡片，必须重新取一次。
    fireEvent.click(screen.getByRole("button", { name: /Middle/ }));

    // 信息栏与卡片同一套说法，并保留可以复制的原文。
    expect(document.querySelector(".history-verify-state.unverifiable")?.textContent).toBe(t("history.verify.issue.unverifiable"));
    expect(screen.getByText(t("history.verify.notice.unverifiable"))).toBeTruthy();
    expect(screen.getByText(/verify error: delta missing/)).toBeTruthy();
  });

  it("shows the selected node's stored thumbnail in branch view", async () => {
    const readNodeThumbnail = vi.fn().mockResolvedValue({ dataUrl: "data:image/webp;base64,cHJldmlldw==", supported: true });
    controller.useHistoryController.mockReturnValue(controllerReturn({ readNodeThumbnail }));

    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    fireEvent.click(screen.getByRole("button", { name: t("history.branch-settings.current-branch") }));
    fireEvent.click(screen.getByRole("button", { name: /Main head/ }));

    const image = await screen.findByRole("img", { name: t("history.preview.thumbnail-alt", { title: "Main head" }) });
    expect(image.getAttribute("src")).toBe("data:image/webp;base64,cHJldmlldw==");
    expect(screen.getByRole("button", { name: t("history.preview.refresh") })).toBeTruthy();
    expect(readNodeThumbnail).toHaveBeenCalledWith("main-head");
  });

  it("shows a placeholder when the selected node has no thumbnail", async () => {
    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    fireEvent.click(screen.getByRole("button", { name: t("history.branch-settings.current-branch") }));
    fireEvent.click(screen.getByRole("button", { name: /Main head/ }));

    expect(await screen.findByText(t("history.preview.unavailable"))).toBeTruthy();
  });

  it("re-extracts a missing thumbnail from the refresh button", async () => {
    const refreshNodeThumbnail = vi.fn().mockResolvedValue("data:image/webp;base64,cmVmcmVzaA==");
    controller.useHistoryController.mockReturnValue(controllerReturn({ refreshNodeThumbnail }));

    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    fireEvent.click(screen.getByRole("button", { name: t("history.branch-settings.current-branch") }));
    fireEvent.click(screen.getByRole("button", { name: /Main head/ }));

    fireEvent.click(await screen.findByRole("button", { name: t("history.preview.refresh") }));

    const image = await screen.findByRole("img", { name: t("history.preview.thumbnail-alt", { title: "Main head" }) });
    expect(image.getAttribute("src")).toBe("data:image/webp;base64,cmVmcmVzaA==");
    expect(refreshNodeThumbnail).toHaveBeenCalledWith("main-head");
  });

  it("keeps the new preview when a refresh lands after the selection moved on", async () => {
    let finishRefresh: ((value: string | null) => void) | undefined;
    const refreshNodeThumbnail = vi.fn().mockImplementation(() => new Promise<string | null>((resolve) => {
      finishRefresh = resolve;
    }));
    const readNodeThumbnail = vi.fn().mockImplementation((id: string) => Promise.resolve(
      id === "middle"
        ? { dataUrl: "data:image/webp;base64,bWlkZGxl", supported: true }
        : { dataUrl: null, supported: true },
    ));
    controller.useHistoryController.mockReturnValue(controllerReturn({ readNodeThumbnail, refreshNodeThumbnail }));

    render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    fireEvent.click(screen.getByRole("button", { name: t("history.branch-settings.current-branch") }));
    fireEvent.click(screen.getByRole("button", { name: /Middle/ }));
    const middleImage = await screen.findByRole("img", { name: t("history.preview.thumbnail-alt", { title: "Middle" }) });
    expect(middleImage.getAttribute("src")).toBe("data:image/webp;base64,bWlkZGxl");

    fireEvent.click(screen.getByRole("button", { name: t("history.preview.refresh") }));
    fireEvent.click(screen.getByRole("button", { name: /Main head/ }));
    await screen.findByText(t("history.preview.unavailable"));

    await act(async () => { finishRefresh?.("data:image/webp;base64,c3RhbGU="); });

    // The stale refresh belongs to "Middle"; the inspector must stay on the
    // node the user actually selected instead of showing its loading fallback.
    expect(screen.queryByText(t("history.preview.loading"))).toBeNull();
    expect(screen.queryByRole("img", { name: t("history.preview.thumbnail-alt", { title: "Middle" }) })).toBeNull();
    expect(screen.getByText(t("history.preview.unavailable"))).toBeTruthy();
  });

  it("hides the preview block entirely when the format has no extractor", async () => {
    const readNodeThumbnail = vi.fn().mockResolvedValue({ dataUrl: null, supported: false });
    controller.useHistoryController.mockReturnValue(controllerReturn({ readNodeThumbnail }));

    const { container } = render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    fireEvent.click(screen.getByRole("button", { name: t("history.branch-settings.current-branch") }));
    fireEvent.click(screen.getByRole("button", { name: /Main head/ }));

    await waitFor(() => expect(readNodeThumbnail).toHaveBeenCalledWith("main-head"));
    await act(async () => {});

    expect(container.querySelector(".history-preview")).toBeNull();
    expect(screen.queryByText(t("history.preview.unavailable"))).toBeNull();
  });
});

describe("HistoryModule node hover preview", () => {
  beforeEach(() => {
    controller.useHistoryController.mockReturnValue(controllerReturn());
  });

  afterEach(() => cleanup());

  const renderModule = () => render(<HistoryModule
    artworkId="artwork-1"
    selectedBranchId="main"
    onSelectBranch={vi.fn()}
    onHistoryChanged={vi.fn()}
    onError={vi.fn()}
  />);

  it("previews a node on hover and re-extracts a missing preview", async () => {
    const readNodeThumbnail = vi.fn().mockResolvedValue({ dataUrl: null, supported: true });
    const refreshNodeThumbnail = vi.fn().mockResolvedValue("data:image/webp;base64,aG92ZXI=");
    controller.useHistoryController.mockReturnValue(controllerReturn({ readNodeThumbnail, refreshNodeThumbnail }));

    const { container } = renderModule();
    fireEvent.mouseEnter(screen.getByText("Middle").closest("button")!);

    const popover = await waitFor(() => {
      const element = container.querySelector<HTMLElement>(".history-hover-preview");
      expect(element).toBeTruthy();
      return element!;
    });
    expect(readNodeThumbnail).toHaveBeenCalledWith("middle");
    expect(popover.textContent).toContain(t("history.preview.unavailable"));

    fireEvent.click(within(popover).getByRole("button", { name: t("history.preview.refresh") }));

    await waitFor(() => expect(popover.querySelector("img")?.getAttribute("src"))
      .toBe("data:image/webp;base64,aG92ZXI="));
    expect(refreshNodeThumbnail).toHaveBeenCalledWith("middle");
  });

  it("leaves hover unchanged when the format has no extractor", async () => {
    const readNodeThumbnail = vi.fn().mockResolvedValue({ dataUrl: null, supported: false });
    controller.useHistoryController.mockReturnValue(controllerReturn({ readNodeThumbnail }));

    const { container } = renderModule();
    fireEvent.mouseEnter(screen.getByText("Middle").closest("button")!);

    await waitFor(() => expect(readNodeThumbnail).toHaveBeenCalledWith("middle"));
    await act(async () => {});

    expect(container.querySelector(".history-hover-preview")).toBeNull();
  });

  // 当前分支视图的「节点信息」栏本来就会显示选中节点的缩略图，浮层不再重复一遍。
  it("does not preview on hover in the branch view", async () => {
    const readNodeThumbnail = vi.fn().mockResolvedValue({ dataUrl: "data:image/webp;base64,bWlkZGxl", supported: true });
    controller.useHistoryController.mockReturnValue(controllerReturn({ readNodeThumbnail }));

    const { container } = renderModule();
    fireEvent.click(screen.getByRole("button", { name: t("history.branch-settings.current-branch") }));
    fireEvent.mouseEnter(screen.getByRole("button", { name: /Middle/ }));
    await act(async () => {});

    expect(container.querySelector(".history-hover-preview")).toBeNull();
    expect(readNodeThumbnail).not.toHaveBeenCalled();
  });
});

describe("HistoryModule commit feedback", () => {
  beforeEach(() => {
    controller.useHistoryController.mockReturnValue(controllerReturn());
  });

  afterEach(() => cleanup());

  it("shows a manual commit failure in the commit block instead of the global error", () => {
    const clearCommitError = vi.fn();
    const onError = vi.fn();
    controller.useHistoryController.mockReturnValue(controllerReturn({
      commitError: "disk full",
      clearCommitError,
    }));

    const { container } = render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={onError}
    />);

    const error = container.querySelector(".commit-block .commit-feedback.error");
    expect(error?.textContent).toContain("disk full");
    expect(onError).not.toHaveBeenCalled();
    // 分支状态只描述自动备份：手动失败不得写成「备份失败，会按策略重试」。
    expect(screen.queryByText(t("history.schedule.state.backup-failed-retrying"))).toBeNull();
  });

  it("clears the commit failure when the branch changes", () => {
    const clearCommitError = vi.fn();
    controller.useHistoryController.mockReturnValue(controllerReturn({ clearCommitError }));

    const module = (branchId: string) => <HistoryModule
      artworkId="artwork-1"
      selectedBranchId={branchId}
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />;
    const view = render(module("main"));
    clearCommitError.mockClear();

    view.rerender(module("other"));

    expect(clearCommitError).toHaveBeenCalled();
  });
});

describe("HistoryModule locale smoke", () => {
  beforeEach(() => {
    controller.useHistoryController.mockReturnValue(controllerReturn());
  });
  afterEach(() => {
    cleanup();
    resetI18nForTests();
  });

  const TARGET_LOCALES = UI_LOCALES.filter((locale) => locale !== SOURCE_LOCALE);

  it.each(TARGET_LOCALES)("renders the history page in %s with translated copy", (locale) => {
    resetI18nForTests();
    act(() => setPreference(locale));
    const table = messagesByLocale[locale];
    const { container } = render(<HistoryModule
      artworkId="artwork-1"
      selectedBranchId="main"
      onSelectBranch={vi.fn()}
      onHistoryChanged={vi.fn()}
      onError={vi.fn()}
    />);

    const text = container.textContent ?? "";
    expect(text).toContain(table["history.header.title"]);
    expect(text).toContain(table["history.view.overview"]);
    expect(text).toContain(table["history.view.branch"]);
    const source = messagesByLocale["zh-CN"]["history.header.title"];
    if (source !== table["history.header.title"]) {
      expect(text).not.toContain(source);
    }
  });
});
