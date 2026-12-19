import { t } from "../../shared/i18n";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PinBoardSidebar, type PinBoardSidebarProps } from "./PinBoardSidebar";
import type { PinBoardSummary } from "./types";

const board: PinBoardSummary = {
  boardId: 1,
  artworkId: "artwork-1",
  artworkTitle: "Artwork",
  name: "Board",
  sortOrder: 0,
  deleted: false,
  deletedAt: null,
  itemCount: 0,
  createdMs: 0,
  updatedMs: 0,
};

function props(patch: Partial<PinBoardSidebarProps> = {}): PinBoardSidebarProps {
  return {
    active: true,
    boards: [],
    trash: [],
    selected: null,
    exporting: false,
    transferBusy: false,
    unavailable: false,
    onDismissCanvasMenu: vi.fn(),
    onCreate: vi.fn(),
    onSelect: vi.fn(),
    onMoveBoard: vi.fn(),
    onRename: vi.fn(),
    onTrash: vi.fn(),
    onRestore: vi.fn(),
    onPermanentDelete: vi.fn(),
    onEmptyTrash: vi.fn(),
    ...patch,
  };
}

describe("PinBoardSidebar", () => {
  afterEach(cleanup);

  it("disables the new-board entry and stops pointing at it while unavailable", () => {
    render(<PinBoardSidebar {...props({ unavailable: true })} />);

    expect((screen.getByRole("button", { name: t("common.label.board-create") }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText(t("pin-board.sidebar.unavailable"))).toBeTruthy();
  });

  it("keeps the new-board entry usable when the renderer is available", () => {
    render(<PinBoardSidebar {...props()} />);

    expect((screen.getByRole("button", { name: t("common.label.board-create") }) as HTMLButtonElement).disabled).toBe(false);
    expect(screen.getByText(t("pin-board.sidebar.empty"))).toBeTruthy();
  });

  it("keeps board rows clickable while a transfer is running", () => {
    // 传输期间仍可切换：结果按发起时的 boardId 判定归属，不靠禁用画板行来兜底。
    render(<PinBoardSidebar {...props({ boards: [board], selected: 1, transferBusy: true })} />);

    expect((screen.getByRole("button", { name: "Board" }) as HTMLButtonElement).disabled).toBe(false);
  });
});
