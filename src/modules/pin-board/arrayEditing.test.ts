import { describe, expect, it } from "vitest";
import {
  initialArrayState,
  insertionIndexAtPoint,
  layoutArray,
  targetWidthToWidthRatio,
  widthRatioToTargetWidth,
  type ArrayMember,
} from "./arrayEditing";

function member(itemId: number, aspect: number): ArrayMember {
  return { itemId, aspect };
}

describe("pin-board array editing layout", () => {
  it("keeps every image at the unified height and scales widths by aspect", () => {
    const layout = layoutArray(
      [member(1, 2), member(2, 1), member(3, 0.5)],
      { unifiedHeight: 100, gapRatio: 0.1, widthRatio: 0, center: [0, 0] },
    );
    for (const item of layout.items) {
      expect(item.height).toBe(100);
      expect(item.quad[0][1] - item.quad[3][1]).toBeCloseTo(100);
    }
    expect(layout.items[0].width).toBeCloseTo(200);
    expect(layout.items[1].width).toBeCloseTo(100);
    expect(layout.items[2].width).toBeCloseTo(50);
  });

  it("spreads every image into a single row at full width and narrows as the slider decreases", () => {
    const members = [member(1, 1), member(2, 1), member(3, 1), member(4, 1)];
    const wide = layoutArray(members, {
      unifiedHeight: 100,
      gapRatio: 0.1,
      widthRatio: 1,
      center: [0, 0],
    });
    expect(wide.rowCount).toBe(1);
    expect(wide.rows[0].itemIds).toEqual([1, 2, 3, 4]);

    const middle = layoutArray(members, {
      unifiedHeight: 100,
      gapRatio: 0.1,
      widthRatio: 0.45,
      center: [0, 0],
    });
    expect(middle.rowCount).toBe(2);

    const narrow = layoutArray(members, {
      unifiedHeight: 100,
      gapRatio: 0.1,
      widthRatio: 0,
      center: [0, 0],
    });
    expect(narrow.rowCount).toBe(4);
    expect(narrow.rows.map((row) => row.itemIds)).toEqual([[1], [2], [3], [4]]);
  });

  it("centres rows horizontally and the whole block on the given centre", () => {
    const layout = layoutArray(
      [member(1, 2), member(2, 1), member(3, 1)],
      { unifiedHeight: 100, gapRatio: 0, widthRatio: 0.6, center: [1000, 500] },
    );
    const bounds = layout.bounds!;
    expect((bounds.minX + bounds.maxX) / 2).toBeCloseTo(1000);
    expect((bounds.minY + bounds.maxY) / 2).toBeCloseTo(500);
    // 每行的左右留白对称：行中心都等于整体中心 x。
    for (const row of layout.rows) {
      const rowItems = layout.items.filter((item) => item.row === layout.rows.indexOf(row));
      const left = Math.min(...rowItems.map((item) => item.quad[0][0]));
      const right = Math.max(...rowItems.map((item) => item.quad[1][0]));
      expect((left + right) / 2).toBeCloseTo(1000);
    }
  });

  it("derives the initial state with median height, reading order and a matching width slider", () => {
    const state = initialArrayState([
      { itemId: 1, width: 100, height: 50, centerX: 300, centerY: 0 },
      { itemId: 2, width: 100, height: 100, centerX: 0, centerY: 0 },
      { itemId: 3, width: 100, height: 100, centerX: 150, centerY: 0 },
    ], 0.06)!;
    expect(state.unifiedHeight).toBe(100);
    expect(state.order).toEqual([2, 3, 1]);
    expect(state.layout.rowCount).toBe(1);
    // 缩放后统一高度：宽高比保留，宽度随统一高度换算。
    const byId = new Map(state.layout.items.map((item) => [item.itemId, item]));
    expect(byId.get(2)!.width).toBeCloseTo(100);
    expect(byId.get(1)!.width).toBeCloseTo(200);
    // 反推的滑块位置能让同一批成员重排出同一行数。
    const repeated = layoutArray(
      state.order.map((itemId) => ({ itemId, aspect: state.aspects.get(itemId)! })),
      {
        unifiedHeight: state.unifiedHeight,
        gapRatio: 0.06,
        widthRatio: state.widthRatio,
        center: state.center,
      },
    );
    expect(repeated.rowCount).toBe(state.layout.rowCount);
  });

  it("reads positions in reading order with rows top to bottom and left to right", () => {
    const state = initialArrayState([
      { itemId: 1, width: 100, height: 100, centerX: 300, centerY: -150 },
      { itemId: 2, width: 100, height: 100, centerX: 0, centerY: 0 },
      { itemId: 3, width: 100, height: 100, centerX: 300, centerY: 0 },
      { itemId: 4, width: 100, height: 100, centerX: 0, centerY: -150 },
    ], 0.06)!;
    expect(state.order).toEqual([2, 3, 4, 1]);
  });

  it("maps the slider to target width and back without drifting", () => {
    const widths = [100, 100, 100, 100];
    const target = widthRatioToTargetWidth(widths, 10, 0.4);
    expect(targetWidthToWidthRatio(widths, 10, target)).toBeCloseTo(0.4);
  });

  it("resolves an insertion index from the nearest row and the horizontal position", () => {
    const layout = layoutArray(
      [member(1, 1), member(2, 1), member(3, 1), member(4, 1)],
      { unifiedHeight: 100, gapRatio: 0.1, widthRatio: 0.45, center: [0, 0] },
    );
    // 两行，每行两张：行 1 在上（y 高），行 2 在下。
    expect(layout.rowCount).toBe(2);
    const topRow = layout.rows[0];
    const bottomRow = layout.rows[1];
    const firstTop = layout.items.find((item) => item.itemId === topRow.itemIds[0])!;
    const secondTop = layout.items.find((item) => item.itemId === topRow.itemIds[1])!;
    // 落在第一行左侧之前 → 下标 0；落在第一行两张之间 → 下标 1；落在第二行右侧 → 下标 4。
    expect(insertionIndexAtPoint(layout, [firstTop.center[0] - 60, firstTop.center[1]])).toBe(0);
    expect(insertionIndexAtPoint(layout, [
      (firstTop.center[0] + secondTop.center[0]) / 2,
      firstTop.center[1],
    ])).toBe(1);
    const lastBottom = layout.items.find((item) => item.itemId === bottomRow.itemIds[bottomRow.itemIds.length - 1])!;
    expect(insertionIndexAtPoint(layout, [lastBottom.center[0] + 80, lastBottom.center[1]])).toBe(4);
  });

  it("computes the initial target width with n - rows gaps like the native layout", () => {
    // 四张正方形排成 2×2：目标行数 2，行内间距只有 `4 - 2 = 2` 个。
    // 总宽 = 4×100 + 2×10 = 420，目标行宽 = 210（不是按 4-1 个间距算出的 215）。
    const state = initialArrayState([
      { itemId: 1, width: 100, height: 100, centerX: 0, centerY: 0 },
      { itemId: 2, width: 100, height: 100, centerX: 100, centerY: 0 },
      { itemId: 3, width: 100, height: 100, centerX: 0, centerY: 100 },
      { itemId: 4, width: 100, height: 100, centerX: 100, centerY: 100 },
    ], 0.1)!;
    expect(state.layout.rowCount).toBe(2);
    const widths = [100, 100, 100, 100];
    expect(widthRatioToTargetWidth(widths, 10, state.widthRatio)).toBeCloseTo(210);
  });
});
