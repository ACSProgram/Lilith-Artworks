import { t } from "../../shared/i18n";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PinBoardTextEditor } from "./PinBoardTextEditor";
import type { PinBoardRenderer, PinBoardTextEditState } from "./renderer";
import { PIN_BOARD_TEXT_REGULAR_STYLE } from "./textLayout";
import type { PinBoardTextDraft } from "./textEditing";

/** jsdom 没有 canvas：度量只需要 `measureText`，给一块够用的替身。 */
const measureContext = {
  font: "",
  measureText: (line: string) => ({
    width: line.length * 10,
    actualBoundingBoxAscent: 8,
    actualBoundingBoxDescent: 2,
  }),
};

function editingState(draft: PinBoardTextDraft): PinBoardTextEditState {
  return {
    sessionId: 1,
    itemId: 7,
    isNew: false,
    draft,
    caret: null,
    scale: 1,
    centerX: 100,
    centerY: 100,
    angle: 0,
    pixelsPerWorldUnit: 1,
  };
}

function regularDraft(overrides: Partial<PinBoardTextDraft> = {}): PinBoardTextDraft {
  return {
    text: "ab",
    fontSize: 20,
    color: "#112233",
    align: "center",
    ...PIN_BOARD_TEXT_REGULAR_STYLE,
    ...overrides,
  };
}

function editorWith(draft: PinBoardTextDraft) {
  const renderer = {
    updateTextEditDraft: vi.fn(),
    commitTextEdit: vi.fn(() => null),
    cancelTextEdit: vi.fn(),
    resolveNewTextEdit: vi.fn(),
  };
  render(
    <PinBoardTextEditor
      editing={editingState(draft)}
      renderer={renderer as unknown as PinBoardRenderer}
      onCreateText={vi.fn(async () => null)}
    />,
  );
  return renderer;
}

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext")
    .mockReturnValue(measureContext as unknown as CanvasRenderingContext2D);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("pin-board text editor font bar", () => {
  it("toggles bold, italic and underline into the draft", () => {
    const renderer = editorWith(regularDraft());

    fireEvent.click(screen.getByLabelText(t("pin-board.text.bold")));
    expect(renderer.updateTextEditDraft).toHaveBeenLastCalledWith(
      expect.objectContaining({ bold: true, italic: false, underline: false }),
    );
    expect(screen.getByLabelText(t("pin-board.text.bold")).getAttribute("aria-pressed")).toBe("true");

    fireEvent.click(screen.getByLabelText(t("pin-board.text.underline")));
    expect(renderer.updateTextEditDraft).toHaveBeenLastCalledWith(
      expect.objectContaining({ bold: true, italic: false, underline: true }),
    );

    // 再点一次回到常规体：样式是开关，不是单向设置。
    fireEvent.click(screen.getByLabelText(t("pin-board.text.bold")));
    expect(renderer.updateTextEditDraft).toHaveBeenLastCalledWith(
      expect.objectContaining({ bold: false, italic: false, underline: true }),
    );
  });

  it("reflects the style on the edit box", () => {
    editorWith(regularDraft({ bold: true, italic: true, underline: true }));

    const input = screen.getByLabelText(t("pin-board.context.edit-text")) as HTMLTextAreaElement;
    expect(input.style.fontWeight).toBe("700");
    expect(input.style.fontStyle).toBe("italic");
    expect(input.style.textDecoration).toBe("underline");
    // 全局 `:root` 关掉了字体合成，编辑框必须自己打开，否则斜体/粗体在编辑时是直立的。
    expect(input.style.fontSynthesis).toBe("weight style");
    // 下划线线粗与栅格化共用同一个比例。
    expect(input.style.textDecorationThickness).toBe("0.06em");
  });

  it("keeps the edit box plain for regular text", () => {
    editorWith(regularDraft());

    const input = screen.getByLabelText(t("pin-board.context.edit-text")) as HTMLTextAreaElement;
    expect(input.style.fontWeight).toBe("400");
    expect(input.style.fontStyle).toBe("normal");
    expect(input.style.textDecoration).toBe("none");
  });
});
