import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { APP_EVENT_VERSION, type AppEvent } from "../../shared/appEvents";
import {
  dispatchRuntimeEvent,
  resetRuntimeEventBridgeForTests,
} from "../../shared/useRuntimeSubscription";
import type { BackupRuntimeStatus } from "../../shared/backupRuntime";
import type { ArtworkBranch, ArtworkHistory, HistoryNode } from "./types";

const historyApi = vi.hoisted(() => ({
  get: vi.fn(),
  runtime: vi.fn(),
  compact: vi.fn(),
  cancel: vi.fn(),
  commit: vi.fn(),
}));

vi.mock("./api", () => ({ historyApi }));

import { t } from "../../shared/i18n";
import { useHistoryController } from "./useHistoryController";

const history: ArtworkHistory = {
  artworkId: "artwork-1",
  artworkTitle: "Artwork",
  branches: [],
  nodes: [],
};

const runtime = (completionRevision: number): BackupRuntimeStatus => ({
  busy: false,
  activeBranchId: null,
  taskKind: null,
  operation: null,
  progressLabel: null,
  progressCurrent: 0,
  progressTotal: 0,
  automaticScheduling: true,
  completionRevision,
});

/** 运行状态快照里已经出现本作品的精简任务。 */
const compactingRuntime = (): BackupRuntimeStatus => ({
  ...runtime(0),
  busy: true,
  taskKind: "userOperation",
  operation: "history",
  progressLabel: "Compacting history",
  progressCurrent: 1,
  progressTotal: 3,
  tasks: [{
    operationId: "compact-1",
    scope: "artwork",
    artworkId: "artwork-1",
    taskKind: "userOperation",
    kind: "history",
    repositoryMaintenance: false,
    tier: "interactive",
    operation: "history",
    progressLabel: "Compacting history",
    progressCurrent: 1,
    progressTotal: 3,
    startedMs: 0,
  }],
});

const node = (id: string): HistoryNode => ({
  id,
  createdOnBranchId: "branch-1",
  parentId: null,
  title: id,
  note: "",
  commitKind: "automatic",
  isCheckpoint: false,
  createdMs: 1,
  logicalSize: 1,
  chunkFileSize: 1,
  sha256: "a".repeat(64),
  chunkCount: 1,
  verifiedMs: null,
  verifyError: null,
  verifyIssue: null,
});

const branch = (lastSuccessMs: number): ArtworkBranch => ({
  id: "branch-1",
  title: "Main",
  sourcePath: "C:\\work\\artwork.psd",
  headHistoryId: "n1",
  createdFromHistoryId: null,
  backupEnabled: true,
  backupIntervalMinutes: 30,
  backupQuickEnabled: true,
  lastCheckMs: lastSuccessMs,
  lastSuccessMs,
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
});

const historyAt = (lastSuccessMs: number, withSecondNode = false): ArtworkHistory => ({
  artworkId: "artwork-1",
  artworkTitle: "Artwork",
  branches: [branch(lastSuccessMs)],
  nodes: withSecondNode ? [node("n1"), node("n2")] : [node("n1")],
});

const flush = async () => {
  for (let index = 0; index < 8; index += 1) await Promise.resolve();
};

const onError = vi.fn();
const onHistoryChanged = vi.fn();
let latest: ReturnType<typeof useHistoryController> | null = null;

function Harness() {
  const controller = useHistoryController({
    artworkId: "artwork-1",
    refreshVersion: 0,
    onHistoryChanged,
    onError,
  });
  latest = controller;
  return <span>{controller.history?.artworkTitle ?? "loading"}</span>;
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

async function readyController(status: BackupRuntimeStatus = runtime(0)) {
  historyApi.get.mockResolvedValue(history);
  historyApi.runtime.mockResolvedValue(status);
  render(<Harness />);
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
  return latest as ReturnType<typeof useHistoryController>;
}

describe("useHistoryController runtime polling", () => {
  afterEach(() => {
    cleanup();
    resetRuntimeEventBridgeForTests();
    vi.useRealTimers();
    vi.clearAllMocks();
    latest = null;
  });

  it("reloads immediately when a history operation finishes", async () => {
    vi.useFakeTimers();
    let currentRuntime = runtime(0);
    historyApi.get.mockResolvedValue(history);
    historyApi.runtime.mockImplementation(async () => currentRuntime);

    render(<Harness />);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(historyApi.get).toHaveBeenCalledTimes(1);

    currentRuntime = runtime(1);
    await act(async () => {
      dispatchRuntimeEvent({
        version: APP_EVENT_VERSION,
        type: "operationFinished",
        outcome: "succeeded",
        domain: "history",
        cancellable: true,
        completionRevision: 1,
        timestampMs: 1,
      } as AppEvent);
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(historyApi.get).toHaveBeenCalledTimes(2);
  });

  it("reloads after a short operation that was never observed busy", async () => {
    vi.useFakeTimers();
    let currentRuntime = runtime(0);
    historyApi.get.mockResolvedValue(history);
    historyApi.runtime.mockImplementation(async () => currentRuntime);

    render(<Harness />);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByText("Artwork")).toBeTruthy();
    expect(historyApi.get).toHaveBeenCalledTimes(1);

    currentRuntime = runtime(1);
    await act(async () => {
      vi.advanceTimersByTime(3_000);
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(historyApi.get).toHaveBeenCalledTimes(2);
  });
});

describe("useHistoryController background completion refresh", () => {
  afterEach(() => {
    cleanup();
    resetRuntimeEventBridgeForTests();
    vi.useRealTimers();
    vi.clearAllMocks();
    latest = null;
  });

  async function setup() {
    vi.useFakeTimers();
    let currentRuntime = runtime(0);
    let currentHistory = historyAt(1);
    historyApi.get.mockImplementation(async () => currentHistory);
    historyApi.runtime.mockImplementation(async () => currentRuntime);
    render(<Harness />);
    await act(async () => {
      await flush();
    });
    return {
      publishRuntime: (value: BackupRuntimeStatus) => { currentRuntime = value; },
      publishHistory: (value: ArtworkHistory) => { currentHistory = value; },
    };
  }

  it("merges only branches for a non-structural completion", async () => {
    const state = await setup();
    const nodesBefore = latest!.history!.nodes;

    state.publishRuntime(runtime(1));
    state.publishHistory(historyAt(2));
    await act(async () => {
      dispatchRuntimeEvent({
        version: APP_EVENT_VERSION,
        type: "operationFinished",
        outcome: "succeeded",
        domain: "backup",
        artworkId: "artwork-1",
        structureChanged: false,
        cancellable: false,
        completionRevision: 1,
        timestampMs: 10,
      } as AppEvent);
      await flush();
    });

    expect(historyApi.get).toHaveBeenCalledTimes(2);
    expect(latest!.history!.branches[0].lastSuccessMs).toBe(2);
    // 节点数组保持同一引用：mindmap 不重建，缩略图缓存也不作废。
    expect(latest!.history!.nodes).toBe(nodesBefore);
  });

  it("reloads the whole history when the completion created a node", async () => {
    const state = await setup();
    const nodesBefore = latest!.history!.nodes;

    state.publishRuntime(runtime(1));
    state.publishHistory(historyAt(2, true));
    await act(async () => {
      dispatchRuntimeEvent({
        version: APP_EVENT_VERSION,
        type: "operationFinished",
        outcome: "succeeded",
        domain: "backup",
        artworkId: "artwork-1",
        structureChanged: true,
        cancellable: false,
        completionRevision: 1,
        timestampMs: 10,
      } as AppEvent);
      await flush();
    });

    expect(historyApi.get).toHaveBeenCalledTimes(2);
    expect(latest!.history!.nodes).not.toBe(nodesBefore);
    expect(latest!.history!.nodes).toHaveLength(2);
  });

  it("ignores a non-structural completion belonging to another artwork", async () => {
    const state = await setup();

    state.publishRuntime(runtime(1));
    state.publishHistory(historyAt(2));
    await act(async () => {
      dispatchRuntimeEvent({
        version: APP_EVENT_VERSION,
        type: "operationFinished",
        outcome: "succeeded",
        domain: "backup",
        artworkId: "artwork-2",
        structureChanged: false,
        cancellable: false,
        completionRevision: 1,
        timestampMs: 10,
      } as AppEvent);
      await flush();
    });

    expect(historyApi.get).toHaveBeenCalledTimes(1);
  });
});

describe("useHistoryController commit errors", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
    latest = null;
  });

  it("keeps a manual commit failure inline and clears it after success", async () => {
    const controller = await readyController();
    historyApi.commit.mockRejectedValueOnce(new Error("disk full"));

    let failed: unknown;
    await act(async () => {
      failed = await controller.commitBranch("branch-1", "note");
    });

    expect(failed).toBeNull();
    expect(latest!.commitError).toBe("disk full");
    // 手动失败只属于提交区，不进入全局错误提示。
    expect(onError).not.toHaveBeenCalledWith("disk full");

    historyApi.commit.mockResolvedValueOnce({ created: true, unchanged: false, historyId: "n1" });
    await act(async () => {
      await latest!.commitBranch("branch-1", "note");
    });

    expect(latest!.commitError).toBeNull();
  });

  it("clears the inline error on request", async () => {
    const controller = await readyController();
    historyApi.commit.mockRejectedValueOnce(new Error("write failed"));
    await act(async () => {
      await controller.commitBranch("branch-1", "note");
    });
    expect(latest!.commitError).toBe("write failed");

    await act(async () => latest!.clearCommitError());

    expect(latest!.commitError).toBeNull();
  });
});

describe("useHistoryController compact cancellation", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
    latest = null;
  });

  it("stops the batch when the cancel request could not reach the running node", async () => {
    const running = deferred<void>();
    const controller = await readyController(compactingRuntime());
    historyApi.compact.mockImplementationOnce(() => running.promise);
    // 原生侧此刻判定为空闲（取消落在两条命令之间的空档）：命令不会以取消错误退出，
    // 只有批级标志能拦住后面的节点。
    historyApi.cancel.mockResolvedValue(false);

    let batch!: Promise<boolean>;
    await act(async () => {
      batch = controller.compactNodes([node("n1"), node("n2"), node("n3")]);
    });
    await act(async () => {
      await controller.cancelOperation();
    });
    await act(async () => {
      running.resolve();
      await batch;
    });

    expect(historyApi.cancel).toHaveBeenCalledWith("compact-1");
    expect(historyApi.compact).toHaveBeenCalledTimes(1);
    expect(await batch).toBe(false);
    expect(onError).toHaveBeenCalledWith(t("history.compact.cancelled-remaining", { count: "2" }));
  });

  it("reports the remaining count when the running node exits with the cancel error", async () => {
    const running = deferred<void>();
    const controller = await readyController(compactingRuntime());
    historyApi.compact.mockImplementationOnce(() => running.promise);
    historyApi.cancel.mockResolvedValue(true);

    let batch!: Promise<boolean>;
    await act(async () => {
      batch = controller.compactNodes([node("n1"), node("n2"), node("n3")]);
    });
    await act(async () => {
      await controller.cancelOperation();
    });
    // 取消落在节点命令的检查点上：命令自己以「操作已取消」退出，被取消的节点没有
    // 被删除，因此从它算起三个节点都还在。
    await act(async () => {
      running.reject(new Error("cancelled fixture"));
      await batch;
    });

    expect(historyApi.compact).toHaveBeenCalledTimes(1);
    expect(await batch).toBe(false);
    expect(onError).not.toHaveBeenCalledWith("cancelled fixture");
    expect(onError).toHaveBeenCalledWith(t("history.compact.cancelled-remaining", { count: "3" }));
  });

  it("reports a cancel request that arrived after the operation finished", async () => {
    const running = deferred<void>();
    const controller = await readyController(compactingRuntime());
    historyApi.compact.mockImplementationOnce(() => running.promise);
    historyApi.cancel.mockResolvedValue(true);

    let batch!: Promise<boolean>;
    await act(async () => {
      batch = controller.compactNodes([node("n1")]);
    });
    await act(async () => {
      await controller.cancelOperation();
    });
    await act(async () => {
      running.resolve();
      await batch;
    });

    expect(await batch).toBe(true);
    expect(onError).toHaveBeenCalledWith(t("history.notice.cancel-too-late"), "warning");
  });

  it("does not cancel every task when the snapshot has no task for this artwork", async () => {
    // 本地占位认为已忙，但运行状态快照尚未轮询到本作品任务：此时没有可定向取消的
    // 目标，`null` 在后端等于「取消全部」，不能发出去误伤别的作品。
    const running = deferred<void>();
    const controller = await readyController();
    historyApi.compact.mockImplementationOnce(() => running.promise);

    let batch!: Promise<boolean>;
    await act(async () => {
      batch = controller.compactNodes([node("n1")]);
    });
    // 本地占位已把本页标成忙，但快照里没有本作品的任务，没有可定向取消的 ID。
    expect(latest!.visibleRuntime.busy).toBe(true);
    await act(async () => {
      await controller.cancelOperation();
    });
    await act(async () => {
      running.reject(new Error("cancelled fixture"));
      await batch;
    });

    expect(historyApi.cancel).not.toHaveBeenCalled();
    expect(await batch).toBe(false);
    expect(onError).toHaveBeenCalledWith(t("history.compact.cancelled-remaining", { count: "1" }));
  });
});
