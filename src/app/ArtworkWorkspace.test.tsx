import { t } from "../shared/i18n";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ArtworkWorkspace } from "./ArtworkWorkspace";
import { createHistoryCache } from "../modules/history/historyCache";
import type { HistoryCache } from "../modules/history/historyCache";

const historyApi = vi.hoisted(() => ({ get: vi.fn() }));
const captured = vi.hoisted(() => ({ latest: null as unknown }));

vi.mock("../modules/history/HistoryModule", () => ({
  HistoryModule: () => <div data-testid="history-module" />,
}));

vi.mock("../modules/history/api", () => ({ historyApi }));

vi.mock("../modules/authenticity/PublicationView", () => ({
  PublicationView: (props: unknown) => {
    captured.latest = props;
    return <div data-testid="publish-module" />;
  },
}));

vi.mock("../modules/authenticity/IdentificationView", () => ({
  IdentificationView: () => <div data-testid="identify-module" />,
}));

const pinBoardSettings = {
  arrangementGapRatio: 0.06,
  textureCacheLevel: "medium" as const,
  autosave: false,
  lockShortcut: "CommandOrControl+R",
  fullscreenShortcut: "F11",
};
let historyCache: HistoryCache;

const history = {
  artworkId: "artwork-1",
  artworkTitle: "Artwork",
  branches: [{ id: "branch-2", title: "Second", headHistoryId: "head-2" }],
  nodes: [],
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

function renderWorkspace(props: Partial<Parameters<typeof ArtworkWorkspace>[0]> = {}) {
  return render(<ArtworkWorkspace
    artworkId="artwork-1"
    pinBoardSettings={pinBoardSettings}
    onError={vi.fn()}
    onNavigateRecord={vi.fn()}
    onRetryFileCleanup={vi.fn().mockResolvedValue({ removed: 0, failures: [] })}
    historyCache={historyCache}
    {...props}
  />);
}

describe("ArtworkWorkspace", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    historyCache = createHistoryCache();
    historyApi.get.mockResolvedValue(history);
  });

  afterEach(() => cleanup());

  it("mounts only the active workspace view", () => {
    const view = renderWorkspace();
    const { unmount } = view;

    expect(screen.getByTestId("history-module")).toBeTruthy();
    expect(screen.queryByTestId("publish-module")).toBeNull();
    expect(screen.queryByTestId("identify-module")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: t("app.workspace.tab-publish") }));
    expect(screen.queryByTestId("history-module")).toBeNull();
    expect(screen.getByTestId("publish-module")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: t("app.workspace.tab-identify") }));
    expect(screen.queryByTestId("publish-module")).toBeNull();
    expect(screen.getByTestId("identify-module")).toBeTruthy();
    unmount();
  });

  it("lists the pin-board tab before the history tab", () => {
    const view = renderWorkspace();

    const tabs = view.getByRole("navigation", { name: t("app.workspace.aria-label") });
    const labels = Array.from(tabs.querySelectorAll("button")).map((button) => button.textContent);
    expect(labels.indexOf(t("app.workspace.tab-pin-board"))).toBeLessThan(labels.indexOf(t("app.workspace.tab-history")));
  });

  it("leaves the branch data to the history view while it is active", () => {
    renderWorkspace();

    // 历史页自带 controller，常规导航不产生额外的摘要请求。
    expect(historyApi.get).not.toHaveBeenCalled();
  });

  it("loads the workspace summary when mounted directly on the publish view", async () => {
    renderWorkspace({ initialView: "publish", initialBranchId: "branch-2" });

    await waitFor(() => expect((captured.latest as { branches: unknown[] }).branches).toHaveLength(1));
    const props = captured.latest as {
      branches: Array<{ id: string }>;
      selectedBranchId: string | null;
      branchesLoading: boolean;
      branchesError: string | null;
      artworkTitle: string;
    };
    // 跳转携带的 branchId 必须在摘要加载完成后被保留。
    expect(props.selectedBranchId).toBe("branch-2");
    expect(props.branchesLoading).toBe(false);
    expect(props.branchesError).toBeNull();
    expect(props.artworkTitle).toBe("Artwork");
    expect(historyApi.get).toHaveBeenCalledWith("artwork-1");
  });

  it("exposes the branch loading state before the summary resolves", async () => {
    const pending = deferred<typeof history>();
    historyApi.get.mockReturnValue(pending.promise);
    renderWorkspace({ initialView: "publish", initialBranchId: "branch-2" });

    const loadingProps = captured.latest as { branchesLoading: boolean; branches: unknown[] };
    expect(loadingProps.branchesLoading).toBe(true);
    expect(loadingProps.branches).toEqual([]);

    await act(async () => { pending.resolve(history); });
    await waitFor(() => expect((captured.latest as { branchesLoading: boolean }).branchesLoading).toBe(false));
  });

  it("keeps the cached branch data on the first frame when switching artworks", async () => {
    const view = renderWorkspace({ initialView: "publish", initialBranchId: "branch-2" });
    await waitFor(() => expect((captured.latest as { branches: unknown[] }).branches).toHaveLength(1));

    // 切到别的作品后立刻切回来；缓存命中时首帧就带上上一次的标题与分支，而不是空列表。
    view.rerender(<ArtworkWorkspace
      artworkId="artwork-2"
      initialView="publish"
      pinBoardSettings={pinBoardSettings}
      historyCache={historyCache}
      onError={vi.fn()}
      onNavigateRecord={vi.fn()}
      onRetryFileCleanup={vi.fn().mockResolvedValue({ removed: 0, failures: [] })}
    />);
    // artwork-2 没有缓存，首帧为空属正常。
    await waitFor(() => expect((captured.latest as { branches: unknown[] }).branches).toHaveLength(0));

    view.rerender(<ArtworkWorkspace
      artworkId="artwork-1"
      initialView="publish"
      pinBoardSettings={pinBoardSettings}
      historyCache={historyCache}
      onError={vi.fn()}
      onNavigateRecord={vi.fn()}
      onRetryFileCleanup={vi.fn().mockResolvedValue({ removed: 0, failures: [] })}
    />);
    const firstFrame = captured.latest as { branches: unknown[]; branchesLoading: boolean; artworkTitle: string };
    expect(firstFrame.branches).toHaveLength(1);
    expect(firstFrame.branchesLoading).toBe(false);
    expect(firstFrame.artworkTitle).toBe("Artwork");
  });

  it("reports the summary failure so the publish view can retry", async () => {
    historyApi.get.mockRejectedValue(new Error("history load failed"));
    const view = renderWorkspace({ initialView: "publish" });

    await waitFor(() => expect((captured.latest as { branchesError: string | null }).branchesError).toBe("history load failed"));
    historyApi.get.mockResolvedValue(history);
    fireEvent.click(view.getByRole("button", { name: t("app.workspace.tab-history") }));
    fireEvent.click(view.getByRole("button", { name: t("app.workspace.tab-publish") }));

    await waitFor(() => expect((captured.latest as { branches: unknown[] }).branches).toHaveLength(1));
  });
});
