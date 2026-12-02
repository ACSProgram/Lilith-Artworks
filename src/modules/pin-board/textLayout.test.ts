import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  PIN_BOARD_TEXT_FONT_FAMILY,
  PIN_BOARD_TEXT_REGULAR_STYLE,
  measurePinBoardText,
  pinBoardTextCaretIndex,
  rasterizePinBoardText,
  requestedTextTextureDimension,
  textRgbaPayload,
  textTextureDimensions,
} from "./textLayout";
import type { PinBoardTextItem } from "./types";

const fillText = vi.fn();
const fillRect = vi.fn();
const context = {
  font: "",
  fillStyle: "",
  textBaseline: "",
  textAlign: "",
  measureText: (line: string) => ({
    width: line.length * 10,
    actualBoundingBoxAscent: 8,
    actualBoundingBoxDescent: 2,
  }),
  clearRect: vi.fn(),
  fillText,
  fillRect,
  getImageData: (_x: number, _y: number, width: number, height: number) => ({
    data: new Uint8ClampedArray(width * height * 4),
  }),
};

function textItem(overrides: Partial<PinBoardTextItem> = {}): PinBoardTextItem {
  return {
    kind: "text",
    boardId: 1,
    itemId: 7,
    width: 100,
    height: 50,
    order: 0,
    layer: 1,
    deleted: false,
    points: [[0, 0], [100, 0], [100, 50], [0, 50]],
    uv: [[0, 0], [1, 0], [1, 1], [0, 1]],
    available: true,
    text: "ab\nc",
    fontFamily: '"Microsoft YaHei UI", "Segoe UI", sans-serif',
    fontSize: 20,
    color: "#112233",
    align: "center",
    ...PIN_BOARD_TEXT_REGULAR_STYLE,
    ...overrides,
  };
}

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext")
    .mockReturnValue(context as unknown as CanvasRenderingContext2D);
  fillText.mockClear();
  fillRect.mockClear();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("pin-board text layout", () => {
  it("measures the longest line and keeps a fixed line height", () => {
    expect(measurePinBoardText("ab\nc", 20, PIN_BOARD_TEXT_REGULAR_STYLE)).toEqual({
      lines: ["ab", "c"],
      width: 20,
      height: 52,
      lineHeight: 26,
    });
  });

  it("puts the style into the measuring font", () => {
    measurePinBoardText("ab", 20, { bold: true, italic: true, underline: false });
    expect(context.font).toBe(`italic bold 20px ${PIN_BOARD_TEXT_FONT_FAMILY}`);
    measurePinBoardText("ab", 20, PIN_BOARD_TEXT_REGULAR_STYLE);
    expect(context.font).toBe(`20px ${PIN_BOARD_TEXT_FONT_FAMILY}`);
  });

  describe("caret position from a point", () => {
    const regular = PIN_BOARD_TEXT_REGULAR_STYLE;
    // measureText 桩把每个字符量成 10 宽，行高 = ceil(fontSize × 1.3)。
    it("picks the nearest character boundary on the clicked line", () => {
      expect(pinBoardTextCaretIndex("abc", 10, "left", 30, 21, 0, regular)).toBe(2);
      expect(pinBoardTextCaretIndex("abc", 10, "left", 30, 0, 0, regular)).toBe(0);
      expect(pinBoardTextCaretIndex("abc", 10, "left", 30, 30, 0, regular)).toBe(3);
    });

    it("adds the offset of preceding lines", () => {
      // 第二行从第 3 个 UTF-16 单元开始（"ab\n"）。
      expect(pinBoardTextCaretIndex("ab\ncd", 10, "left", 20, 0, 20, regular)).toBe(3);
    });

    it("clamps a point outside the block to the nearest line", () => {
      expect(pinBoardTextCaretIndex("ab\ncd", 10, "left", 20, 0, 500, regular)).toBe(3);
      expect(pinBoardTextCaretIndex("ab\ncd", 10, "left", 20, 0, -50, regular)).toBe(0);
    });

    it("applies the alignment offset before matching prefixes", () => {
      // 居中时 "c" 这一行（宽 10）从 5 开始：点 6 应落在行首。
      expect(pinBoardTextCaretIndex("ab\nc", 10, "center", 20, 6, 20, regular)).toBe(3);
    });
  });

  it("scales raster dimensions by the requested long edge", () => {
    const item = textItem();
    expect(textTextureDimensions(item, 500)).toEqual([500, 250]);
    expect(requestedTextTextureDimension(item, 1000, 8192)).toBe(1250);
  });

  it("emits the shared RGBA header and draws each line", () => {
    const item = textItem();
    const payload = textRgbaPayload(item, 200);
    expect(String.fromCharCode(...payload.subarray(0, 4))).toBe("RGBA");
    const view = new DataView(payload.buffer);
    expect(view.getUint32(4, true)).toBe(200);
    expect(view.getUint32(8, true)).toBe(100);
    expect(payload.byteLength).toBe(12 + 200 * 100 * 4);
    expect(fillText).toHaveBeenCalledTimes(2);
    expect(fillText.mock.calls[0][0]).toBe("ab");
    expect(fillText.mock.calls[1][0]).toBe("c");
  });

  it("rasters to the requested long edge", () => {
    const raster = rasterizePinBoardText(textItem(), 400);
    expect([raster.width, raster.height]).toEqual([400, 200]);
    expect(raster.rgba.byteLength).toBe(400 * 200 * 4);
  });

  it("centers each line's ink inside its line box", () => {
    // 宽 200、高 100 的纹理对 "ab / c"：字号 20 放大到 1.923 倍，
    // 行高 26 → 50 px；墨迹高 10 px，上下各留 20 px，基线再上移墨迹上界 8 px。
    rasterizePinBoardText(textItem(), 200);
    expect(context.textBaseline).toBe("alphabetic");
    expect(fillText.mock.calls.map((call) => call[2])).toEqual([28, 78]);
  });

  it("rasterizes with the style's font", () => {
    rasterizePinBoardText(textItem({ bold: true, italic: true }), 200);
    expect(context.font.startsWith("italic bold ")).toBe(true);
    expect(context.font.endsWith(`px ${PIN_BOARD_TEXT_FONT_FAMILY}`)).toBe(true);
  });

  it("draws an underline per line at the aligned line width", () => {
    rasterizePinBoardText(textItem({ underline: true }), 200);
    // 与上一条用例同一份缩放：字号 38.46、行高 50、基线 28 / 78；
    // 线粗 round(38.46 × 0.06) = 2，下沉 round(38.46 × 0.12) = 5。
    // 居中：行宽 20 从 90 起，行宽 10 从 95 起。
    expect(fillRect.mock.calls).toEqual([
      [90, 33, 20, 2],
      [95, 83, 10, 2],
    ]);
  });

  it("lifts the last underline to the texture edge instead of clipping it", () => {
    // 极端字形：墨迹 52/2 高于 50 的行盒（触发等比缩小），最后一行基线正好压在
    // 纹理底边。下划线必须上提到贴边位置；若外层把结果拉回基线，整条会落到纹理
    // 之外被裁掉。
    const original = context.measureText;
    context.measureText = (line: string) => ({
      width: line.length * 10,
      actualBoundingBoxAscent: 52,
      actualBoundingBoxDescent: 2,
    });
    try {
      rasterizePinBoardText(textItem({ underline: true }), 200);
    } finally {
      context.measureText = original;
    }
    const [, y, , thickness] = fillRect.mock.calls[1];
    expect(thickness).toBe(2);
    expect(y).toBe(98);
    expect(y + thickness).toBe(100);
  });

  it("skips the underline for empty lines", () => {
    rasterizePinBoardText(textItem({ text: "ab\n\nc", underline: true }), 200);
    expect(fillRect).toHaveBeenCalledTimes(2);
  });
});
