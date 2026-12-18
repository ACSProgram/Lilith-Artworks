import { describe, expect, it } from "vitest";
import {
  clampRowCount,
  initialArrayState,
  insertionIndexAtPoint,
  layoutArray,
  rowCountForSliderPosition,
  sliderPositionForRowCount,
  type ArrayMember,
} from "./arrayEditing";

function member(itemId: number, aspect: number): ArrayMember {
  return { itemId, aspect };
}

describe("pin-board array editing layout", () => {
  it("keeps every image at the unified height and scales widths by aspect", () => {
    const layout = layoutArray(
      [member(1, 2), member(2, 1), member(3, 0.5)],
      { unifiedHeight: 100, gapRatio: 0.1, rowCount: 1, center: [0, 0] },
    );
    for (const item of layout.items) {
      expect(item.height).toBe(100);
      expect(item.quad[0][1] - item.quad[3][1]).toBeCloseTo(100);
    }
    expect(layout.items[0].width).toBeCloseTo(200);
    expect(layout.items[1].width).toBeCloseTo(100);
    expect(layout.items[2].width).toBeCloseTo(50);
  });

  it("lays out exactly the requested row count at every step", () => {
    const members = [1, 2, 3, 4, 5].map((id) => member(id, 1));
    for (let rows = 1; rows <= members.length; rows += 1) {
      const layout = layoutArray(members, {
        unifiedHeight: 100,
        gapRatio: 0.1,
        rowCount: rows,
        center: [0, 0],
      });
      expect(layout.rowCount).toBe(rows);
      expect(layout.rows).toHaveLength(rows);
      expect(layout.rows.flatMap((row) => row.itemIds)).toEqual([1, 2, 3, 4, 5]);
    }
    const single = layoutArray(members, {
      unifiedHeight: 100,
      gapRatio: 0.1,
      rowCount: 1,
      center: [0, 0],
    });
    expect(single.rows[0].itemIds).toEqual([1, 2, 3, 4, 5]);
    const column = layoutArray(members, {
      unifiedHeight: 100,
      gapRatio: 0.1,
      rowCount: 5,
      center: [0, 0],
    });
    expect(column.rows.map((row) => row.itemIds)).toEqual([[1], [2], [3], [4], [5]]);
  });

  it("keeps the requested row count even when one image is far wider than the rest", () => {
    // 按宽度断行时，单张超宽图会把「两行」的解让位给「一行」；固定行数断行必须守住所选行数。
    const layout = layoutArray(
      [member(1, 10), member(2, 0.01), member(3, 0.01), member(4, 0.01)],
      { unifiedHeight: 100, gapRatio: 0, rowCount: 2, center: [0, 0] },
    );
    expect(layout.rowCount).toBe(2);
    expect(layout.rows.flatMap((row) => row.itemIds)).toEqual([1, 2, 3, 4]);
  });

  it("clamps the row count to 1..=member count", () => {
    expect(clampRowCount(0, 4)).toBe(1);
    expect(clampRowCount(-3, 4)).toBe(1);
    expect(clampRowCount(9, 4)).toBe(4);
    expect(clampRowCount(2.6, 4)).toBe(3);
    expect(clampRowCount(Number.NaN, 4)).toBe(1);
    expect(clampRowCount(3, 0)).toBe(1);
  });

  it("allocates slider travel by how much each extra row changes the layout", () => {
    // 4 张图：1→2 行的相对变化最大，占的行程也最多；每一步的行程依次递减。
    const positions = [1, 2, 3, 4].map((rows) => sliderPositionForRowCount(rows, 4));
    expect(positions[0]).toBe(0);
    expect(positions[3]).toBe(1);
    expect(positions[1]).toBeCloseTo(6 / 13);
    const steps = [
      positions[1] - positions[0],
      positions[2] - positions[1],
      positions[3] - positions[2],
    ];
    expect(steps[0]).toBeGreaterThan(steps[1]);
    expect(steps[1]).toBeGreaterThan(steps[2]);

    // 100 张图：1–20 行占大部分行程，20–100 行压缩在剩余行程里。
    expect(sliderPositionForRowCount(20, 100)).toBeGreaterThan(0.55);
    expect(sliderPositionForRowCount(20, 100)).toBeLessThan(0.75);
    expect(sliderPositionForRowCount(100, 100)).toBe(1);

    // 每个整数行数都可达，位置与行数往返一致。
    for (const count of [4, 16, 100]) {
      for (let rows = 1; rows <= count; rows += 1) {
        const position = sliderPositionForRowCount(rows, count);
        expect(rowCountForSliderPosition(position, count)).toBe(rows);
      }
    }
    expect(rowCountForSliderPosition(0, 100)).toBe(1);
    expect(rowCountForSliderPosition(1, 100)).toBe(100);
    expect(rowCountForSliderPosition(Number.NaN, 100)).toBe(1);
    expect(rowCountForSliderPosition(0.5, 1)).toBe(1);
    expect(sliderPositionForRowCount(5, 0)).toBe(0);
  });

  it("centres rows horizontally and the whole block on the given centre", () => {
    const layout = layoutArray(
      [member(1, 2), member(2, 1), member(3, 1)],
      { unifiedHeight: 100, gapRatio: 0, rowCount: 2, center: [1000, 500] },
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

  it("derives the initial state with median height, reading order and a matching row slider", () => {
    const state = initialArrayState([
      { itemId: 1, width: 100, height: 50, centerX: 300, centerY: 0 },
      { itemId: 2, width: 100, height: 100, centerX: 0, centerY: 0 },
      { itemId: 3, width: 100, height: 100, centerX: 150, centerY: 0 },
    ], 0.06)!;
    expect(state.unifiedHeight).toBe(100);
    expect(state.order).toEqual([2, 3, 1]);
    expect(state.layout.rowCount).toBe(1);
    expect(state.rowCount).toBe(state.layout.rowCount);
    // 缩放后统一高度：宽高比保留，宽度随统一高度换算。
    const byId = new Map(state.layout.items.map((item) => [item.itemId, item]));
    expect(byId.get(2)!.width).toBeCloseTo(100);
    expect(byId.get(1)!.width).toBeCloseTo(200);
    // 以初始行数重排同一批成员，得到同一行数。
    const repeated = layoutArray(
      state.order.map((itemId) => ({ itemId, aspect: state.aspects.get(itemId)! })),
      {
        unifiedHeight: state.unifiedHeight,
        gapRatio: 0.06,
        rowCount: state.rowCount,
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

  it("resolves an insertion index from the nearest row and the horizontal position", () => {
    const layout = layoutArray(
      [member(1, 1), member(2, 1), member(3, 1), member(4, 1)],
      { unifiedHeight: 100, gapRatio: 0.1, rowCount: 2, center: [0, 0] },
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
    expect(state.layout.targetWidth).toBeCloseTo(210);
  });
});
