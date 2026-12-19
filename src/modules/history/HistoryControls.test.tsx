import { t } from "../../shared/i18n";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { dragSlideToEnd } from "../../shared/slideToConfirmTesting";
import { BranchScheduleStatus, BranchSettings, ConfirmDialog } from "./HistoryControls";
import { formatClockTime } from "./historyModel";
import type { ArtworkBranch, HistoryNode } from "./types";

const dialog = vi.hoisted(() => ({ open: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => dialog);

const revealPathInFolder = vi.fn().mockResolvedValue(undefined);

const branch = (backupEnabled: boolean): ArtworkBranch => ({
  id: "branch-1",
  title: "Main",
  sourcePath: "C:\\work\\artwork.psd",
  headHistoryId: null,
  createdFromHistoryId: null,
  backupEnabled,
  backupIntervalMinutes: 10,
  backupQuickEnabled: false,
  lastCheckMs: null,
  lastSuccessMs: null,
  lastCheckElapsedMs: null,
  lastCheckMode: null,
  lastError: backupEnabled ? null : "persistent failure",
  consecutiveBackupFailures: backupEnabled ? 0 : 5,
  backupRetryAtMs: null,
  backupDisableNoticePending: !backupEnabled,
  finalArtifactLocked: false,
  publishedCount: 0,
  verifyError: null,
  verifyFailureCount: 0,
  verifyUnverifiableCount: 0,
  verifyIssue: null,
  verifiedMs: null,
});

const historyNode: HistoryNode = {
  id: "history-1",
  createdOnBranchId: "branch-1",
  parentId: "root",
  title: "Middle",
  note: "",
  commitKind: "manual",
  isCheckpoint: false,
  createdMs: 1,
  logicalSize: 1,
  chunkFileSize: 1,
  sha256: "b".repeat(64),
  chunkCount: 1,
  verifiedMs: null,
  verifyError: null,
  verifyIssue: null,
};

describe("ConfirmDialog views", () => {
  afterEach(cleanup);

  it("puts irreversible history deletions behind the slide control", () => {
    const onConfirm = vi.fn();
    render(<ConfirmDialog
      request={{ kind: "delete-branch", node: historyNode, branch: branch(true) }}
      busy={false}
      onClose={vi.fn()}
      onConfirm={onConfirm}
    />);

    expect(screen.getByRole("slider", { name: t("history.confirm.delete-branch-action") })).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("history.confirm.delete-branch-action") })).toBeNull();

    dragSlideToEnd(t("history.confirm.delete-branch-action"));
    expect(onConfirm).toHaveBeenCalledTimes(1);
  });

  it("puts the whole-artwork reset behind a click and then the slide control", () => {
    const onConfirm = vi.fn();
    const view = render(<ConfirmDialog
      request={{ kind: "reset-artwork", branchCount: 2, nodeCount: 7 }}
      busy={false}
      onClose={vi.fn()}
      onConfirm={onConfirm}
    />);

    // 第一道是普通确认：只说规模与后果，本身不执行删除。
    expect(screen.getByText(t("history.confirm.reset-artwork-subject", { branches: 2, nodes: 7 }))).toBeTruthy();
    expect(screen.queryByRole("slider")).toBeNull();
    expect(screen.getByRole("button", { name: t("history.confirm.continue") })).toBeTruthy();

    view.rerender(<ConfirmDialog
      request={{ kind: "reset-artwork-final", branchCount: 2, nodeCount: 7 }}
      busy={false}
      onClose={vi.fn()}
      onConfirm={onConfirm}
    />);

    // 第二道不给可点击的确认按钮：必须把滑块拖到底。
    expect(screen.getByText(t("history.confirm.reset-final-subject", { branches: 2, nodes: 7 }))).toBeTruthy();
    expect(screen.getByRole("slider", { name: t("history.confirm.reset-final-action") })).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("history.confirm.reset-final-action") })).toBeNull();

    dragSlideToEnd(t("history.confirm.reset-final-action"));
    expect(onConfirm).toHaveBeenCalledTimes(1);
  });

  it("keeps the compact selection on a click confirmation", () => {
    render(<ConfirmDialog
      request={{ kind: "compact", selectedCount: 2 }}
      busy={false}
      onClose={vi.fn()}
      onConfirm={vi.fn()}
    />);

    expect(screen.queryByRole("slider")).toBeNull();
    expect(screen.getByRole("button", { name: t("history.confirm.compact-action") })).toBeTruthy();
  });

  it("routes the running-state cancel to the operation instead of closing", () => {
    const onClose = vi.fn();
    const onCancelOperation = vi.fn();
    render(<ConfirmDialog
      request={{ kind: "compact", selectedCount: 2 }}
      busy
      onClose={onClose}
      onCancelOperation={onCancelOperation}
      onConfirm={vi.fn()}
    />);

    fireEvent.click(screen.getByRole("button", { name: t("common.action.cancel-operation") }));
    expect(onCancelOperation).toHaveBeenCalledTimes(1);
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe("BranchSettings", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
    vi.useRealTimers();
  });

  it("merges a server-side automatic disable into an unrelated user draft", async () => {
    vi.useFakeTimers();
    const onSave = vi.fn().mockResolvedValue(undefined);
    const view = render(<BranchSettings branch={branch(true)} disabled={false} saveLocked={false} onSave={onSave} />);

    fireEvent.change(screen.getByLabelText(t("history.branch-settings.name-aria-label")), { target: { value: "Draft title" } });
    view.rerender(<BranchSettings branch={branch(false)} disabled={false} saveLocked={false} onSave={onSave} />);

    expect((screen.getByLabelText(t("history.branch-settings.name-aria-label")) as HTMLInputElement).value).toBe("Draft title");
    expect((screen.getByRole("checkbox", { name: t("common.label.auto-backup-title") }) as HTMLInputElement).checked).toBe(false);

    await act(async () => {
      vi.advanceTimersByTime(650);
      await Promise.resolve();
    });
    expect(onSave).toHaveBeenCalledWith({
      branchId: "branch-1",
      title: "Draft title",
      expectedBackupEnabled: false,
      backupEnabled: false,
      backupIntervalMinutes: 10,
      backupQuickEnabled: false,
    });
  });

  it("saves the quick-check toggle and reveals the working file folder", async () => {
    vi.useFakeTimers();
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(<BranchSettings branch={branch(true)} disabled={false} saveLocked={false} onSave={onSave} onRevealPath={revealPathInFolder} />);

    fireEvent.click(screen.getByRole("checkbox", { name: t("history.branch-settings.quick-check") }));
    fireEvent.click(screen.getByTitle(t("history.branch-settings.reveal-folder")));

    await act(async () => {
      vi.advanceTimersByTime(650);
      await Promise.resolve();
    });
    expect(revealPathInFolder).toHaveBeenCalledWith("C:\\work\\artwork.psd");
    expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
      backupEnabled: true,
      backupQuickEnabled: true,
    }));
  });

  it("restores the persisted path when a path update fails", async () => {
    vi.useFakeTimers();
    const onSave = vi.fn().mockRejectedValue(new Error("invalid path"));
    dialog.open.mockResolvedValue("C:\\work\\replacement.psd");
    render(<BranchSettings branch={branch(true)} disabled={false} saveLocked={false} onSave={onSave} />);

    await act(async () => { fireEvent.click(screen.getByTitle(t("history.branch-settings.change-work-file"))); await Promise.resolve(); });
    await act(async () => {
      vi.advanceTimersByTime(650);
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
      sourcePath: "C:\\work\\replacement.psd",
    }));
    expect(screen.getByLabelText(t("history.branch-settings.work-file")).textContent)
      .toBe("C:\\work\\artwork.psd");
  });

  it("holds a branch draft until the write lock is released", async () => {
    vi.useFakeTimers();
    const onSave = vi.fn().mockResolvedValue(undefined);
    const settings = (saveLocked: boolean) => <BranchSettings
      branch={branch(true)}
      disabled={false}
      saveLocked={saveLocked}
      onSave={onSave}
    />;
    const view = render(settings(true));

    fireEvent.change(screen.getByLabelText(t("history.branch-settings.name-aria-label")), { target: { value: "Later" } });
    await act(async () => {
      vi.advanceTimersByTime(650);
      await Promise.resolve();
    });
    expect(onSave).not.toHaveBeenCalled();
    expect(screen.getByText(t("history.branch-settings.save-state.dirty"))).toBeTruthy();

    view.rerender(settings(false));
    await act(async () => {
      vi.advanceTimersByTime(650);
      await Promise.resolve();
    });
    expect(onSave).toHaveBeenCalledTimes(1);
    expect(onSave).toHaveBeenCalledWith(expect.objectContaining({ title: "Later" }));
  });

  it("keeps automatic backup greyed out and closed without a working file", async () => {
    vi.useFakeTimers();
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(<BranchSettings
      branch={{ ...branch(true), sourcePath: "" }}
      disabled={false}
      saveLocked={false}
      onSave={onSave}
    />);

    const toggle = screen.getByRole("checkbox", { name: t("common.label.auto-backup-title") }) as HTMLInputElement;
    expect(toggle.disabled).toBe(true);
    expect(toggle.checked).toBe(false);
    expect((screen.getByRole("checkbox", { name: t("history.branch-settings.quick-check") }) as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByRole("spinbutton") as HTMLInputElement).disabled).toBe(true);
    expect(screen.getByLabelText(t("history.branch-settings.work-file")).textContent).toBe(t("history.branch-settings.no-work-file"));
    expect(screen.getByRole("button", { name: t("history.branch-settings.choose-file") })).toBeTruthy();

    await act(async () => {
      vi.advanceTimersByTime(650);
      await Promise.resolve();
    });
    expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
      backupEnabled: false,
    }));
  });

  it("clears the persisted working file path and closes automatic backup", async () => {
    vi.useFakeTimers();
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(<BranchSettings branch={branch(true)} disabled={false} saveLocked={false} onSave={onSave} />);

    fireEvent.click(screen.getByTitle(t("history.branch-settings.clear-work-file")));
    expect(screen.getByLabelText(t("history.branch-settings.work-file")).textContent).toBe(t("history.branch-settings.no-work-file"));
    expect((screen.getByRole("checkbox", { name: t("common.label.auto-backup-title") }) as HTMLInputElement).checked).toBe(false);

    await act(async () => {
      vi.advanceTimersByTime(650);
      await Promise.resolve();
    });
    expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
      sourcePath: "",
      backupEnabled: false,
    }));
  });
});

describe("BranchScheduleStatus", () => {
  afterEach(() => cleanup());

  it("keeps the status summary short and exposes the complete error for copying", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const failedBranch = {
      ...branch(true),
      lastError: "无法读取工作文件元数据：系统找不到指定的路径，且该错误需要完整保留用于诊断。",
      consecutiveBackupFailures: 2,
    };

    render(<BranchScheduleStatus branch={failedBranch} />);

    expect(screen.getByText(t("history.schedule.state.backup-failed-retrying"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("history.schedule.view-error-details") }));
    expect(screen.getByText(failedBranch.lastError)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("history.schedule.copy-error-details") }));

    await waitFor(() => expect(writeText).toHaveBeenCalledWith(failedBranch.lastError));
    expect(await screen.findByTitle(t("common.action.copied"))).toBeTruthy();
  });

  it("leaves the interval and the quick-check toggle out of the status line", () => {
    render(<BranchScheduleStatus branch={{ ...branch(true), backupQuickEnabled: true }} />);

    expect(screen.getByText(t("history.schedule.state.backup-ok"))).toBeTruthy();
    // 间隔与检查方式已经在上方控件里，状态行不再复述一遍。
    const status = screen.getByText(t("history.schedule.state.backup-ok")).closest(".branch-schedule");
    expect(status?.textContent).not.toContain(t("history.branch-settings.minutes-suffix"));
    expect(status?.textContent).not.toContain(t("history.branch-settings.quick-check"));
  });

  it("puts the check time and the check mode in one aligned column", () => {
    const lastSuccessMs = Date.now() - 60_000;
    render(<BranchScheduleStatus branch={{
      ...branch(true),
      lastSuccessMs,
      lastCheckMode: "quick",
      lastCheckElapsedMs: 12,
    }} />);

    // 时间与方式各占一行，标签带冒号、值成列对齐，不再是「最近成功 … · 上次自动检查：…」一句话。
    expect(document.querySelector(".branch-status-value")?.textContent)
      .toBe(formatClockTime(lastSuccessMs));
    expect(screen.getByText(t("history.schedule.check-mode-prefix", { mode: t("history.check-mode.quick-hit") }))).toBeTruthy();
    expect(screen.getByText("12 ms")).toBeTruthy();
    expect(screen.queryByText(t("history.schedule.last-success-title", { time: "" }), { exact: false })).toBeNull();
    expect(screen.queryByText(t("history.schedule.last-check-title", { checkRun: "" }), { exact: false })).toBeNull();
  });

  it("shows the chain verification time when no node failed", () => {
    render(<BranchScheduleStatus branch={{ ...branch(true), verifiedMs: Date.UTC(2026, 9, 19, 8, 0, 0) }} />);

    expect(screen.getByText(t("history.schedule.verify-ok"))).toBeTruthy();
  });

  it("describes unreadable nodes in plain words and re-queues them", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const onReverify = vi.fn();
    const verifyFailedBranch = {
      ...branch(true),
      verifyError: "历史节点 ab12 完整性校验失败：snapshot 摘要与历史数据库不匹配",
      verifyFailureCount: 2,
      verifyUnverifiableCount: 0,
      verifyIssue: "missing" as const,
      verifiedMs: null,
    };

    render(<BranchScheduleStatus branch={verifyFailedBranch} onReverify={onReverify} />);

    // 备份状态正常时仍独立显示节点问题，并且只说「有几个节点出了问题」。
    expect(screen.getByText(t("history.schedule.state.backup-ok"))).toBeTruthy();
    expect(screen.getByText(t("history.schedule.verify-failed-summary", { count: 2 }))).toBeTruthy();
    // 链上有文件丢失时整行转红，和节点卡片同一个意思。
    expect(screen.getByText(t("history.schedule.verify-failed-summary", { count: 2 })).closest(".branch-schedule")?.classList.contains("missing")).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: t("history.schedule.view-verify-issues") }));
    // 详情直接展开：默认折叠会让人以为「没有更多信息」。
    const details = screen.getByText(t("history.schedule.details-summary")).closest("details");
    expect(details?.hasAttribute("open")).toBe(true);
    expect(screen.getByText(verifyFailedBranch.verifyError)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("history.schedule.copy-verify-details") }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(verifyFailedBranch.verifyError));

    fireEvent.click(screen.getByRole("button", { name: t("history.schedule.reverify-button") }));
    expect(onReverify).toHaveBeenCalledWith("branch-1");
  });

  /// 「无法检查」是第三种结论：既不能说坏了，也不能像正常节点那样打勾。它要
  /// 用自己的计数、自己的灰色，而不是混进「丢失或损坏」那一条。
  it("separates nodes that could not be checked from confirmed damage", () => {
    const blockedBranch = {
      ...branch(true),
      verifyError: "无法检查：历史节点 ab12 的备份文件（恢复链 delta）已丢失",
      verifyFailureCount: 1,
      verifyUnverifiableCount: 2,
      verifyIssue: "missing" as const,
      verifiedMs: null,
    };

    render(<BranchScheduleStatus branch={blockedBranch} />);

    expect(screen.getByText(`${t("history.schedule.verify-failed-summary", { count: 1 })} · ${t("history.schedule.verify-unverifiable-summary", { count: 2 })}`)).toBeTruthy();
    // 有确认损坏时仍按最严重的一类上色，不会被灰色拉平。
    const row = screen.getByText(`${t("history.schedule.verify-failed-summary", { count: 1 })} · ${t("history.schedule.verify-unverifiable-summary", { count: 2 })}`).closest(".branch-schedule");
    expect(row?.classList.contains("missing")).toBe(true);
  });

  it("keeps a chain that only lacks conclusions in grey", () => {
    const unverifiableBranch = {
      ...branch(true),
      verifyError: "无法检查：历史节点 ab12 的备份文件（恢复链 delta）已丢失",
      verifyFailureCount: 0,
      verifyUnverifiableCount: 2,
      verifyIssue: "unverifiable" as const,
      verifiedMs: null,
    };

    render(<BranchScheduleStatus branch={unverifiableBranch} />);

    const row = screen.getByText(t("history.schedule.verify-unverifiable-summary", { count: 2 })).closest(".branch-schedule");
    expect(row?.classList.contains("unverifiable")).toBe(true);
  });
});
