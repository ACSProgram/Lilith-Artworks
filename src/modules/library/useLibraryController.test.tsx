import { act, cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { resetRuntimeEventBridgeForTests } from "../../shared/useRuntimeSubscription";
import type { LibraryTrashEntry, TrashExternalArtwork } from "./types";

const libraryApi = vi.hoisted(() => ({
  listTree: vi.fn(),
  listTrash: vi.fn(),
  listTrashExternalArtworks: vi.fn(),
  emptyTrash: vi.fn(),
  search: vi.fn(),
}));

vi.mock("./api", () => ({ libraryApi }));

import { useLibraryController } from "./useLibraryController";

const EMPTY_TREE = { nodes: [], groupCount: 0, artworkCount: 0 };

const trashEntry = (id: string): LibraryTrashEntry => ({
  id,
  kind: "artwork",
  title: id,
  deletedMs: 1,
  descendantCount: 0,
  artworkCount: 0,
  originalParentTitle: null,
});

const externalArtwork = (artworkId: string): TrashExternalArtwork => ({
  artworkId,
  title: artworkId,
  trashRootId: "trash-1",
  storageRoot: `D:\\${artworkId}`,
  hasManagedData: true,
  managedBytes: 1,
  managedFiles: 1,
  otherEntries: null,
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((resolvePromise) => {
    resolve = resolvePromise;
  });
  return { promise, resolve };
}

let latest: ReturnType<typeof useLibraryController> | null = null;

/** 稳定引用：控制器把 `onError` 放进读取效应的依赖，内联箭头会让它每轮重跑。 */
const onError = () => undefined;
const onRetryFileCleanup = async () => ({
  cleanedCount: 0,
  pendingCount: 0,
  skippedArtworks: 0,
  failures: [],
});
const onAcknowledgeBackupDisableNotices = async () => undefined;

function Harness({ repositoryReady }: { repositoryReady: boolean }) {
  const controller = useLibraryController({
    repositoryReady,
    onError,
    onRetryFileCleanup,
    onAcknowledgeBackupDisableNotices,
  });
  latest = controller;
  return null;
}

const flush = async () => {
  for (let index = 0; index < 8; index += 1) await Promise.resolve();
};

describe("useLibraryController trash reads", () => {
  afterEach(() => {
    cleanup();
    resetRuntimeEventBridgeForTests();
    vi.clearAllMocks();
    latest = null;
  });

  it("drops a trash read that resolves after the repository was switched", async () => {
    libraryApi.listTree.mockResolvedValue(EMPTY_TREE);
    libraryApi.search.mockResolvedValue([]);
    const staleTrash = deferred<LibraryTrashEntry[]>();
    const staleExternal = deferred<TrashExternalArtwork[]>();
    libraryApi.listTrash.mockReturnValueOnce(staleTrash.promise);
    libraryApi.listTrashExternalArtworks.mockReturnValueOnce(staleExternal.promise);

    const view = render(<Harness repositoryReady />);
    await act(async () => {
      await flush();
    });

    let loading: Promise<void> = Promise.resolve();
    await act(async () => {
      loading = latest!.loadTrash();
      await Promise.resolve();
    });

    // 读取还没回来就换了仓库：旧仓库的回收站条目不能落进新仓库的状态。
    view.rerender(<Harness repositoryReady={false} />);
    await act(async () => {
      await flush();
    });
    view.rerender(<Harness repositoryReady />);
    await act(async () => {
      await flush();
    });

    await act(async () => {
      staleTrash.resolve([trashEntry("stale-1")]);
      staleExternal.resolve([externalArtwork("stale-artwork")]);
      await loading;
      await flush();
    });

    expect(latest!.trashEntries).toEqual([]);
    expect(latest!.trashExternalArtworks).toEqual([]);
  });

  it("keeps the newest trash read when two reads overlap in one repository", async () => {
    libraryApi.listTree.mockResolvedValue(EMPTY_TREE);
    libraryApi.search.mockResolvedValue([]);
    const slowTrash = deferred<LibraryTrashEntry[]>();
    const slowExternal = deferred<TrashExternalArtwork[]>();
    libraryApi.listTrash
      .mockReturnValueOnce(slowTrash.promise)
      .mockResolvedValueOnce([trashEntry("fresh-1")]);
    libraryApi.listTrashExternalArtworks
      .mockReturnValueOnce(slowExternal.promise)
      .mockResolvedValueOnce([externalArtwork("fresh-artwork")]);

    render(<Harness repositoryReady />);
    await act(async () => {
      await flush();
    });

    let first: Promise<void> = Promise.resolve();
    await act(async () => {
      first = latest!.loadTrash();
      await Promise.resolve();
    });
    await act(async () => {
      await latest!.loadTrash();
      await flush();
    });
    await act(async () => {
      slowTrash.resolve([trashEntry("stale-1")]);
      slowExternal.resolve([externalArtwork("stale-artwork")]);
      await first;
      await flush();
    });

    expect(latest!.trashEntries.map((entry) => entry.id)).toEqual(["fresh-1"]);
    expect(latest!.trashExternalArtworks.map((entry) => entry.artworkId)).toEqual(["fresh-artwork"]);
  });

  it("keeps an emptied trash empty when an earlier read resolves afterwards", async () => {
    libraryApi.listTree.mockResolvedValue(EMPTY_TREE);
    libraryApi.search.mockResolvedValue([]);
    libraryApi.emptyTrash.mockResolvedValue({
      cleanedCount: 1,
      pendingCount: 0,
      skippedArtworks: 0,
      failures: [],
    });
    const slowTrash = deferred<LibraryTrashEntry[]>();
    const slowExternal = deferred<TrashExternalArtwork[]>();
    libraryApi.listTrash.mockReturnValueOnce(slowTrash.promise);
    libraryApi.listTrashExternalArtworks.mockReturnValueOnce(slowExternal.promise);

    render(<Harness repositoryReady />);
    await act(async () => {
      await flush();
    });

    let loading: Promise<void> = Promise.resolve();
    await act(async () => {
      loading = latest!.loadTrash();
      await Promise.resolve();
    });
    // 读取还在路上就把回收站清空：清空是权威结果，早先那次读取不能把条目写回来。
    await act(async () => {
      await latest!.emptyTrash();
      await flush();
    });
    await act(async () => {
      slowTrash.resolve([trashEntry("gone-1")]);
      slowExternal.resolve([externalArtwork("gone-artwork")]);
      await loading;
      await flush();
    });

    expect(latest!.trashEntries).toEqual([]);
    expect(latest!.trashExternalArtworks).toEqual([]);
  });
});
