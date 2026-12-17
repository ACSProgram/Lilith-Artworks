import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { dragSlideToEnd } from "../../shared/slideToConfirmTesting";
import { TrashDialog } from "./LibraryDialogs";
import type { LibraryTrashEntry, TrashExternalArtwork } from "./types";

const entry: LibraryTrashEntry = {
  id: "entry-1",
  kind: "artwork",
  title: "草图作品",
  deletedMs: 1_700_000_000_000,
  descendantCount: 0,
  artworkCount: 1,
  originalParentTitle: null,
};

const external: TrashExternalArtwork = {
  artworkId: "external-1",
  title: "外置作品",
  trashRootId: "entry-1",
  storageRoot: "E:\\Art\\外置作品",
  hasManagedData: true,
  managedBytes: 2_048,
  managedFiles: 3,
  otherEntries: 1,
};

const offline: TrashExternalArtwork = {
  ...external,
  artworkId: "external-2",
  title: "离线作品",
  storageRoot: "F:\\Art\\离线作品",
  hasManagedData: false,
  managedBytes: null,
  managedFiles: null,
  otherEntries: null,
};

function renderDialog(overrides: Partial<Parameters<typeof TrashDialog>[0]> = {}) {
  const callbacks = {
    onClose: vi.fn(),
    onRestore: vi.fn().mockResolvedValue(undefined),
    onDelete: vi.fn().mockResolvedValue(undefined),
    onEmpty: vi.fn().mockResolvedValue(undefined),
    onRetryCleanup: vi.fn().mockResolvedValue(undefined),
  };
  render(
    <TrashDialog
      entries={[entry]}
      externalArtworks={[]}
      busy={false}
      cleanupFailures={[]}
      {...callbacks}
      {...overrides}
    />,
  );
  return callbacks;
}

describe("TrashDialog", () => {
  afterEach(cleanup);

  it("requires the slider before emptying the trash when no external data is listed", () => {
    const { onEmpty } = renderDialog();

    fireEvent.click(screen.getByRole("button", { name: "清空回收站" }));

    expect(onEmpty).not.toHaveBeenCalled();
    expect(screen.getByRole("alertdialog")).toBeTruthy();
    expect(screen.getByRole("heading", { name: "清空回收站" })).toBeTruthy();

    const slider = screen.getByRole("slider", { name: "拖动到底清空回收站" });
    fireEvent.click(slider);
    expect(onEmpty).not.toHaveBeenCalled();
    dragSlideToEnd("拖动到底清空回收站");
    expect(onEmpty).toHaveBeenCalledTimes(1);
    expect(onEmpty).toHaveBeenCalledWith([]);
  });

  it("uses a second slide confirmation for cleanup after an external artwork is checked", () => {
    const { onEmpty } = renderDialog({ externalArtworks: [external] });

    fireEvent.click(screen.getByRole("button", { name: "清空回收站" }));
    const checkbox = screen.getByRole("checkbox", { name: /外置作品/ }) as HTMLInputElement;
    expect(checkbox.checked).toBe(false);

    fireEvent.click(checkbox);
    fireEvent.click(screen.getByRole("button", { name: "确认清空回收站" }));

    // 第二层是滑动确认：点不开，必须拖到底；文案要写清清理范围与用户文件不受影响。
    expect(
      screen.getByText(/清空回收站，并清理 1 个外置作品文件夹里的作品数据（约 2\.00 KiB）/),
    ).toBeTruthy();
    expect(screen.getByText(/你自己的文件不会被删除/)).toBeTruthy();
    const slider = screen.getByRole("slider", { name: "拖动到底确认清理 1 个作品" });
    fireEvent.click(slider);
    expect(onEmpty).not.toHaveBeenCalled();
    dragSlideToEnd("拖动到底确认清理 1 个作品");
    expect(onEmpty).toHaveBeenCalledWith([external.artworkId]);
  });

  it("requires the slide confirmation when external artworks are listed but none is checked", () => {
    const { onEmpty } = renderDialog({ externalArtworks: [external] });

    fireEvent.click(screen.getByRole("button", { name: "清空回收站" }));
    fireEvent.click(screen.getByRole("button", { name: "确认清空回收站" }));

    expect(onEmpty).not.toHaveBeenCalled();
    expect(screen.getByText(/会连同它在仓库里的全部数据一起删除/)).toBeTruthy();
    const slider = screen.getByRole("slider", { name: "拖动到底清空回收站" });
    fireEvent.click(slider);
    expect(onEmpty).not.toHaveBeenCalled();
    dragSlideToEnd("拖动到底清空回收站");
    expect(onEmpty).toHaveBeenCalledWith([]);
  });

  it("disables an offline external artwork in the cleanup checklist", () => {
    renderDialog({ externalArtworks: [offline] });

    fireEvent.click(screen.getByRole("button", { name: "清空回收站" }));

    const checkbox = screen.getByRole("checkbox", { name: /离线作品/ }) as HTMLInputElement;
    expect(checkbox.disabled).toBe(true);
    expect(screen.getByText("没有可清理的数据")).toBeTruthy();
  });

  it("requires the slide confirmation before permanently deleting one entry", () => {
    const { onDelete } = renderDialog();

    fireEvent.click(screen.getByTitle("永久删除"));

    expect(onDelete).not.toHaveBeenCalled();
    expect(
      screen.getByText(/会连同它在仓库里的全部数据一起删除/),
    ).toBeTruthy();
    expect(
      screen.getByText("删除后无法通过回收站或历史版本找回。"),
    ).toBeTruthy();

    const slider = screen.getByRole("slider", { name: "拖动到底永久删除" });
    fireEvent.click(slider);
    expect(onDelete).not.toHaveBeenCalled();
    dragSlideToEnd("拖动到底永久删除");

    expect(onDelete).toHaveBeenCalledWith(entry, []);
  });

  it("keeps the entry's own external artworks apart from other entries", () => {
    const otherEntry: LibraryTrashEntry = { ...entry, id: "entry-2", title: "另一个项目" };
    renderDialog({
      entries: [entry, otherEntry],
      externalArtworks: [external, { ...external, artworkId: "external-3", trashRootId: "entry-2", title: "别处作品" }],
    });

    const deleteButtons = screen.getAllByTitle("永久删除");
    fireEvent.click(deleteButtons[0]);

    expect(screen.getByRole("checkbox", { name: /外置作品/ })).toBeTruthy();
    expect(screen.queryByRole("checkbox", { name: /别处作品/ })).toBeNull();
  });

  it("does not open a confirmation while another operation is running", () => {
    const { onEmpty } = renderDialog({ busy: true });

    const button = screen.getByRole("button", { name: "清空回收站" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    fireEvent.click(button);

    expect(onEmpty).not.toHaveBeenCalled();
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });
});
