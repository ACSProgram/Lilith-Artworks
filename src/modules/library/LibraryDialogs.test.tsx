import { t } from "../../shared/i18n";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { dragSlideToEnd } from "../../shared/slideToConfirmTesting";
import { TrashDialog } from "./LibraryDialogs";
import type { LibraryTrashEntry, TrashExternalArtwork } from "./types";

const entry: LibraryTrashEntry = {
  id: "entry-1",
  kind: "artwork",
  title: "Sketch piece",
  deletedMs: 1_700_000_000_000,
  descendantCount: 0,
  artworkCount: 1,
  originalParentTitle: null,
};

const external: TrashExternalArtwork = {
  artworkId: "external-1",
  title: "External piece",
  trashRootId: "entry-1",
  storageRoot: "E:\\Art\\External",
  hasManagedData: true,
  managedBytes: 2_048,
  managedFiles: 3,
  otherEntries: 1,
};

const offline: TrashExternalArtwork = {
  ...external,
  artworkId: "external-2",
  title: "Offline piece",
  storageRoot: "F:\\Art\\Offline",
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

    fireEvent.click(screen.getByRole("button", { name: t("library.trash.confirm.empty-title") }));

    expect(onEmpty).not.toHaveBeenCalled();
    expect(screen.getByRole("alertdialog")).toBeTruthy();
    expect(screen.getByRole("heading", { name: t("library.trash.confirm.empty-title") })).toBeTruthy();

    const slider = screen.getByRole("slider", { name: t("library.trash.confirm.slide-empty") });
    fireEvent.click(slider);
    expect(onEmpty).not.toHaveBeenCalled();
    dragSlideToEnd(t("library.trash.confirm.slide-empty"));
    expect(onEmpty).toHaveBeenCalledTimes(1);
    expect(onEmpty).toHaveBeenCalledWith([]);
  });

  it("uses a second slide confirmation for cleanup after an external artwork is checked", () => {
    const { onEmpty } = renderDialog({ externalArtworks: [external] });

    fireEvent.click(screen.getByRole("button", { name: t("library.trash.confirm.empty-title") }));
    const checkbox = screen.getByRole("checkbox", { name: /External piece/ }) as HTMLInputElement;
    expect(checkbox.checked).toBe(false);

    fireEvent.click(checkbox);
    fireEvent.click(screen.getByRole("button", { name: t("library.trash.confirm.action-empty") }));

    // 第二层是滑动确认：点不开，必须拖到底；文案要写清清理范围与用户文件不受影响。
    expect(
      screen.getByText(t("library.trash.cleanup-description-empty", { checkedCount: 1, size: "2.00 KiB" })),
    ).toBeTruthy();
    expect(screen.getByText(t("library.trash.confirm.detail-cleanup"), { exact: false })).toBeTruthy();
    const slider = screen.getByRole("slider", { name: t("library.trash.cleanup-slide-action", { checkedCount: 1 }) });
    fireEvent.click(slider);
    expect(onEmpty).not.toHaveBeenCalled();
    dragSlideToEnd(t("library.trash.cleanup-slide-action", { checkedCount: 1 }));
    expect(onEmpty).toHaveBeenCalledWith([external.artworkId]);
  });

  it("requires the slide confirmation when external artworks are listed but none is checked", () => {
    const { onEmpty } = renderDialog({ externalArtworks: [external] });

    fireEvent.click(screen.getByRole("button", { name: t("library.trash.confirm.empty-title") }));
    fireEvent.click(screen.getByRole("button", { name: t("library.trash.confirm.action-empty") }));

    expect(onEmpty).not.toHaveBeenCalled();
    expect(screen.getByText(t("library.trash.confirm.description-in-repo-only"))).toBeTruthy();
    const slider = screen.getByRole("slider", { name: t("library.trash.confirm.slide-empty") });
    fireEvent.click(slider);
    expect(onEmpty).not.toHaveBeenCalled();
    dragSlideToEnd(t("library.trash.confirm.slide-empty"));
    expect(onEmpty).toHaveBeenCalledWith([]);
  });

  it("disables an offline external artwork in the cleanup checklist", () => {
    renderDialog({ externalArtworks: [offline] });

    fireEvent.click(screen.getByRole("button", { name: t("library.trash.confirm.empty-title") }));

    const checkbox = screen.getByRole("checkbox", { name: /Offline piece/ }) as HTMLInputElement;
    expect(checkbox.disabled).toBe(true);
    expect(screen.getByText(t("library.trash.no-cleanable-data"))).toBeTruthy();
  });

  it("requires the slide confirmation before permanently deleting one entry", () => {
    const { onDelete } = renderDialog();

    fireEvent.click(screen.getByTitle(t("library.trash.permanent-delete")));

    expect(onDelete).not.toHaveBeenCalled();
    expect(
      screen.getByText(t("library.trash.confirm.description-in-repo-only")),
    ).toBeTruthy();
    expect(
      screen.getByText(t("library.trash.confirm.detail-in-repo-only")),
    ).toBeTruthy();

    const slider = screen.getByRole("slider", { name: t("history.confirm.delete-nodes-action") });
    fireEvent.click(slider);
    expect(onDelete).not.toHaveBeenCalled();
    dragSlideToEnd(t("history.confirm.delete-nodes-action"));

    expect(onDelete).toHaveBeenCalledWith(entry, []);
  });

  it("keeps the entry's own external artworks apart from other entries", () => {
    const otherEntry: LibraryTrashEntry = { ...entry, id: "entry-2", title: "Other project" };
    renderDialog({
      entries: [entry, otherEntry],
      externalArtworks: [external, { ...external, artworkId: "external-3", trashRootId: "entry-2", title: "Other piece" }],
    });

    const deleteButtons = screen.getAllByTitle(t("library.trash.permanent-delete"));
    fireEvent.click(deleteButtons[0]);

    expect(screen.getByRole("checkbox", { name: /External piece/ })).toBeTruthy();
    expect(screen.queryByRole("checkbox", { name: /Other piece/ })).toBeNull();
  });

  it("does not open a confirmation while another operation is running", () => {
    const { onEmpty } = renderDialog({ busy: true });

    const button = screen.getByRole("button", { name: t("library.trash.confirm.empty-title") }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    fireEvent.click(button);

    expect(onEmpty).not.toHaveBeenCalled();
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });
});
