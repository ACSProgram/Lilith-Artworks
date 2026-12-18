/**
 * 阵列排序编辑模式的纯排版计算。
 *
 * 进入编辑模式时的初始排版沿用 `pin_board::arrange` 的口径：统一高度取中位数、按画面
 * 位置取阅读序、按原选区形状估算目标行数、动态规划断行并逐行居中。进入之后用户拖动
 * 图片换位、拖出/拖入、拖动外框缩放或调整行数时，都在前端用这里的纯函数实时重排，
 * 不再为每一帧交互走一次 IPC。
 *
 * 编辑模式里每张图片统一缩放到同一个高度（`unifiedHeight`），各自的宽高比保持不变；
 * 排版只决定它们在阵列里的位置。整体缩放直接同比改变 `unifiedHeight` 与阵列中心，
 * 行数 `rowCount` 不变，因此换行结构在缩放时保持稳定。行数由滑条直接指定（1..=成员数），
 * 断行在固定行数下完成，实际行数始终等于所选行数。
 */

import type { Bounds, Point, Quad } from "./geometry";

const EPSILON = 1e-6;
/** 阅读序分带阈值：中心高度差不超过统一高度的这个比例，视为同一行。 */
const BAND_RATIO = 0.5;
/** 长宽比分位裁剪：两端各剔除 10%（至少各剔除一个），避免单张离群图决定整体形状。 */
const TRIM_RATIO = 0.1;
/**
 * 动态规划断行的规模上限。编辑模式里滑条与拖拽每帧都会重排，规模过大时退回贪心断行，
 * 避免 O(n²) 拖住交互；与 Rust `pin_board::arrange::MAX_DP_ITEMS` 保持同一个阈值，
 * 初始排版与后续重排因此得到与 Rust 口径一致的结果。
 */
const MAX_DP_ITEMS = 1200;

/** 参与排版的一张图片：显示宽高比（宽 ÷ 高）。 */
export interface ArrayMember {
  itemId: number;
  aspect: number;
}

/** 进入阵列排序编辑模式的单张图片输入：当前显示尺寸与世界坐标中心点。 */
export interface ArraySourceItem {
  itemId: number;
  width: number;
  height: number;
  centerX: number;
  centerY: number;
}

export interface ArrayLayoutItem {
  itemId: number;
  width: number;
  height: number;
  quad: Quad;
  center: Point;
  /** 所在行下标（从 0 开始，自上而下）。 */
  row: number;
}

export interface ArrayLayoutRow {
  itemIds: number[];
  width: number;
  top: number;
  bottom: number;
  centerY: number;
}

export interface ArrayLayout {
  items: ArrayLayoutItem[];
  rows: ArrayLayoutRow[];
  bounds: Bounds | null;
  /** 当前每行目标宽度（世界单位）。 */
  targetWidth: number;
  rowCount: number;
}

export interface ArrayLayoutOptions {
  /** 统一后的图片高度（世界单位）。 */
  unifiedHeight: number;
  /** 间距占统一高度的比例，`0` 表示紧贴。 */
  gapRatio: number;
  /** 目标行数：夹到 1..=成员数，实际排出的行数一定等于这个值。 */
  rowCount: number;
  /** 阵列整体外框中心（世界坐标）。 */
  center: Point;
}

export interface InitialArrayState {
  /** 阅读序下的条目 id。 */
  order: number[];
  aspects: Map<number, number>;
  unifiedHeight: number;
  center: Point;
  /** 初始行数，直接作为行数滑条的起点。 */
  rowCount: number;
  layout: ArrayLayout;
}

function isUsableSize(width: number, height: number): boolean {
  return Number.isFinite(width)
    && Number.isFinite(height)
    && width > EPSILON
    && height > EPSILON;
}

/** 裁剪两端各剔除多少个名次；少于 5 个样本不裁剪，裁剪量不超过一半。 */
function trimCount(length: number): number {
  if (length < 5) return 0;
  return Math.max(1, Math.min(Math.floor(length * TRIM_RATIO), Math.floor((length - 1) / 2)));
}

function trimmedBounds(sorted: readonly number[]): [number, number] {
  if (sorted.length === 0) return [0, 0];
  const trim = trimCount(sorted.length);
  return [sorted[trim], sorted[sorted.length - 1 - trim]];
}

function trimmedSpan(sorted: readonly number[]): number {
  const [low, high] = trimmedBounds(sorted);
  return Math.max(0, high - low);
}

function medianHeight(values: readonly number[]): number {
  const sorted = [...values].sort((left, right) => left - right);
  const middle = Math.floor(sorted.length / 2);
  if (sorted.length % 2 === 0) {
    return (sorted[middle - 1] + sorted[middle]) / 2;
  }
  return sorted[middle];
}

/**
 * 阅读序：先按 y 从大到小（画布 y 向上增长，y 大的在屏幕上方），再按 x 从小到大；
 * 中心高度差不超过 `band` 的相邻图片并成同一行，带内再按 x 排序。
 */
export function readingOrder(
  entries: readonly { itemId: number; centerX: number; centerY: number }[],
  band: number,
): number[] {
  const sorted = [...entries].sort((left, right) => (
    right.centerY - left.centerY || left.centerX - right.centerX
  ));
  const banded: { itemId: number; band: number; centerX: number }[] = [];
  let current = 0;
  let previousY: number | null = null;
  for (const entry of sorted) {
    if (previousY !== null && Math.abs(previousY - entry.centerY) > band) {
      current += 1;
    }
    previousY = entry.centerY;
    banded.push({ itemId: entry.itemId, band: current, centerX: entry.centerX });
  }
  banded.sort((left, right) => left.band - right.band || left.centerX - right.centerX);
  return banded.map((entry) => entry.itemId);
}

/** 按中心点估算整体长宽比；退化分布返回 1 / Infinity / 0，对应行数公式的极端情况。 */
function trimmedAspect(entries: readonly { centerX: number; centerY: number }[]): number {
  const xs = entries.map((entry) => entry.centerX).sort((left, right) => left - right);
  const ys = entries.map((entry) => entry.centerY).sort((left, right) => left - right);
  const spanX = trimmedSpan(xs);
  const spanY = trimmedSpan(ys);
  const hasX = spanX > EPSILON;
  const hasY = spanY > EPSILON;
  if (!hasX && !hasY) return 1;
  if (hasX && !hasY) return Number.POSITIVE_INFINITY;
  if (!hasX && hasY) return 0;
  return spanX / spanY;
}

/** 对齐基准：裁剪后的外框中心（正常分布下等于原选区外框中心）。 */
function trimmedCenter(entries: readonly { centerX: number; centerY: number }[]): Point {
  const xs = entries.map((entry) => entry.centerX).sort((left, right) => left - right);
  const ys = entries.map((entry) => entry.centerY).sort((left, right) => left - right);
  const [xLow, xHigh] = trimmedBounds(xs);
  const [yLow, yHigh] = trimmedBounds(ys);
  return [(xLow + xHigh) / 2, (yLow + yHigh) / 2];
}

/** 目标行数：`行数 ≈ sqrt(张数 / 长宽比)`，对极端形状自动落成一行或一列。 */
function targetRowCount(count: number, aspect: number): number {
  if (count <= 0) return 1;
  if (!Number.isFinite(aspect)) return 1;
  if (aspect <= EPSILON) return count;
  const rows = Math.round(Math.sqrt(count / aspect));
  if (!Number.isFinite(rows)) return 1;
  return Math.min(count, Math.max(1, rows));
}

/** 把行数夹到 1..=成员数 的整数；没有成员时返回 1。 */
export function clampRowCount(rowCount: number, memberCount: number): number {
  if (memberCount <= 0) return 1;
  const rounded = Number.isFinite(rowCount) ? Math.round(rowCount) : 1;
  return Math.min(memberCount, Math.max(1, rounded));
}

/**
 * 行数滑条的感知映射。
 *
 * 从 r 行到 r+1 行时，每行平均张数从 `N/r` 降到 `N/(r+1)`，相对变化约 `1/(r+1)`，
 * 这就是这一档排版「看起来变了多少」。滑条按这个权重把行程分给每一档行数：低行数的
 * 结构变化大、占大部分行程，高行数逐渐收紧；权重随成员数自动缩放，不需要固定分段点。
 * 累计行程位置为 `(H_r − 1) / (H_N − 1)`，其中 H 为调和数。
 */
function rowStepWeight(rows: number): number {
  return 1 / (rows + 1);
}

/** 滑条位置 0–1 → 整数行数（1..=成员数）；按最近的一档行数吸附。 */
export function rowCountForSliderPosition(position: number, memberCount: number): number {
  const count = Math.max(1, Math.floor(memberCount));
  if (count <= 1) return 1;
  const clamped = Number.isFinite(position) ? Math.min(1, Math.max(0, position)) : 0;
  if (clamped <= 0) return 1;
  if (clamped >= 1) return count;
  let total = 0;
  for (let rows = 1; rows < count; rows += 1) total += rowStepWeight(rows);
  if (!(total > 0)) return 1;
  const target = clamped * total;
  let cumulative = 0;
  for (let rows = 1; rows < count; rows += 1) {
    const next = cumulative + rowStepWeight(rows);
    if (target < (cumulative + next) / 2) return rows;
    cumulative = next;
  }
  return count;
}

/** 整数行数 → 滑条位置 0–1（滑条滑块停在对应档位的行程位置）。 */
export function sliderPositionForRowCount(rowCount: number, memberCount: number): number {
  const count = Math.max(1, Math.floor(memberCount));
  if (count <= 1) return 0;
  const rows = clampRowCount(rowCount, count);
  if (rows <= 1) return 0;
  if (rows >= count) return 1;
  let cumulative = 0;
  for (let step = 1; step < rows; step += 1) cumulative += rowStepWeight(step);
  let total = cumulative;
  for (let step = rows; step < count; step += 1) total += rowStepWeight(step);
  return total > 0 ? cumulative / total : 0;
}

/** 目标行宽：总宽度加上 `张数 − 行数` 个行内间距后平摊到各行，行间不留多余尾随间距。 */
function targetRowWidth(widths: readonly number[], gap: number, rowCount: number): number {
  if (widths.length === 0) return 0;
  const total = widths.reduce((sum, width) => sum + width, 0)
    + Math.max(0, widths.length - rowCount) * gap;
  return total / Math.max(1, rowCount);
}

function rowWidthOf(widths: readonly number[], gap: number, start: number, end: number): number {
  if (end <= start) return 0;
  let width = 0;
  for (let index = start; index < end; index += 1) width += widths[index];
  return width + (end - start - 1) * gap;
}

/** 贪心断行（固定行数）：逐行尽量塞到目标行宽，同时给剩余行留够条目。 */
function greedyRowRanges(
  widths: readonly number[],
  gap: number,
  target: number,
  rowCount: number,
): [number, number][] {
  const ranges: [number, number][] = [];
  let start = 0;
  for (let row = 0; row < rowCount; row += 1) {
    if (row === rowCount - 1) {
      ranges.push([start, widths.length]);
      break;
    }
    const maxEnd = widths.length - (rowCount - row - 1);
    let end = start + 1;
    let width = widths[start];
    while (end < maxEnd && width + gap + widths[end] <= target) {
      width += gap + widths[end];
      end += 1;
    }
    ranges.push([start, end]);
    start = end;
  }
  return ranges;
}

/**
 * 固定行数断行：把 widths 切成正好 `rowCount` 段连续非空的行，最小化
 * `Σ(行宽 − 目标行宽)²`。代价矩阵满足 Monge 性质，用分治优化逐层求最小值。
 */
function optimalRowRanges(
  widths: readonly number[],
  gap: number,
  target: number,
  rowCount: number,
): [number, number][] {
  const count = widths.length;
  const prefix = new Array<number>(count + 1).fill(0);
  for (let index = 0; index < count; index += 1) {
    prefix[index + 1] = prefix[index] + widths[index] + gap;
  }
  const rowCost = (start: number, end: number) => {
    const width = prefix[end] - prefix[start] - gap;
    return (width - target) ** 2;
  };
  const cuts: number[][] = [];
  let previous = new Array<number>(count + 1).fill(Number.POSITIVE_INFINITY);
  previous[0] = 0;
  for (let rows = 1; rows <= rowCount; rows += 1) {
    const current = new Array<number>(count + 1).fill(Number.POSITIVE_INFINITY);
    const cut = new Array<number>(count + 1).fill(-1);
    const solve = (left: number, right: number, optLeft: number, optRight: number) => {
      if (left > right) return;
      const middle = (left + right) >> 1;
      const firstStart = Math.max(rows - 1, optLeft);
      const lastStart = Math.min(middle - 1, optRight);
      let best = Number.POSITIVE_INFINITY;
      let bestStart = firstStart;
      for (let start = firstStart; start <= lastStart; start += 1) {
        const cost = previous[start] + rowCost(start, middle);
        // 代价相同时让更大的起点胜出：把靠前的行排满、让最后一行短一点。
        if (cost <= best) {
          best = cost;
          bestStart = start;
        }
      }
      current[middle] = best;
      cut[middle] = bestStart;
      solve(left, middle - 1, optLeft, bestStart);
      solve(middle + 1, right, bestStart, optRight);
    };
    solve(rows, count - (rowCount - rows), rows - 1, count - rowCount + rows - 1);
    cuts.push(cut);
    previous = current;
  }
  const ranges: [number, number][] = [];
  let end = count;
  for (let rows = rowCount; rows >= 1; rows -= 1) {
    const start = cuts[rows - 1][end];
    ranges.push([start, end]);
    end = start;
  }
  ranges.reverse();
  return ranges;
}

/** 按固定行数断行：小规模走精确动态规划，超过阈值退回贪心。 */
function rowRangesForCount(
  widths: readonly number[],
  gap: number,
  target: number,
  rowCount: number,
): [number, number][] {
  if (widths.length === 0) return [];
  if (rowCount <= 1) return [[0, widths.length]];
  if (rowCount >= widths.length) return widths.map((_, index) => [index, index + 1]);
  if (widths.length > MAX_DP_ITEMS) return greedyRowRanges(widths, gap, target, rowCount);
  return optimalRowRanges(widths, gap, target, rowCount);
}

function emptyLayout(): ArrayLayout {
  return { items: [], rows: [], bounds: null, targetWidth: 0, rowCount: 0 };
}

/**
 * 按给定顺序、统一高度、间距与目标行宽把成员排成阵列，整体居中在 `options.center`。
 * 所有图片等高，行内从左到右，逐行居中；每个成员的四角点按左上 → 右上 → 右下 → 左下给出。
 */
export function layoutArray(
  members: readonly ArrayMember[],
  options: ArrayLayoutOptions,
): ArrayLayout {
  const usable = members.filter((member) => (
    Number.isFinite(member.aspect) && member.aspect > EPSILON
  ));
  if (usable.length === 0) return emptyLayout();
  const height = options.unifiedHeight;
  if (!Number.isFinite(height) || height <= EPSILON) return emptyLayout();
  const gapRatio = Number.isFinite(options.gapRatio) ? Math.max(0, options.gapRatio) : 0;
  const gap = gapRatio * height;
  const widths = usable.map((member) => member.aspect * height);
  const rowCount = clampRowCount(options.rowCount, usable.length);
  const targetWidth = targetRowWidth(widths, gap, rowCount);
  const ranges = rowRangesForCount(widths, gap, targetWidth, rowCount);
  const rowWidths = ranges.map(([start, end]) => rowWidthOf(widths, gap, start, end));
  const blockWidth = rowWidths.reduce((max, width) => Math.max(max, width), 0);
  const blockHeight = ranges.length * height + Math.max(0, ranges.length - 1) * gap;
  const [centerX, centerY] = options.center;

  const items: ArrayLayoutItem[] = [];
  const rows: ArrayLayoutRow[] = [];
  let top = centerY + blockHeight / 2;
  ranges.forEach(([start, end], rowIndex) => {
    const rowWidth = rowWidths[rowIndex];
    let x = centerX - rowWidth / 2;
    const rowTop = top;
    const itemIds: number[] = [];
    for (let index = start; index < end; index += 1) {
      const member = usable[index];
      const width = widths[index];
      const left = x;
      const bottom = rowTop - height;
      items.push({
        itemId: member.itemId,
        width,
        height,
        quad: [
          [left, rowTop],
          [left + width, rowTop],
          [left + width, bottom],
          [left, bottom],
        ],
        center: [left + width / 2, rowTop - height / 2],
        row: rowIndex,
      });
      itemIds.push(member.itemId);
      x += width + gap;
    }
    rows.push({
      itemIds,
      width: rowWidth,
      top: rowTop,
      bottom: rowTop - height,
      centerY: rowTop - height / 2,
    });
    top -= height + gap;
  });

  return {
    items,
    rows,
    bounds: {
      minX: centerX - blockWidth / 2,
      maxX: centerX + blockWidth / 2,
      minY: centerY - blockHeight / 2,
      maxY: centerY + blockHeight / 2,
    },
    targetWidth,
    rowCount: ranges.length,
  };
}

/**
 * 进入编辑模式时的初始排版：统一高度取中位数、阅读序、按原选区形状估算行数并断行。
 *
 * 返回的 `rowCount` 直接作为行数滑条的起点；之后滑条与重排都从这一状态出发。
 * 全部尺寸非法时返回 null。
 */
export function initialArrayState(
  items: readonly ArraySourceItem[],
  gapRatio: number,
): InitialArrayState | null {
  const usable = items.filter((item) => isUsableSize(item.width, item.height));
  if (usable.length === 0) return null;
  const unifiedHeight = medianHeight(usable.map((item) => item.height));
  if (!Number.isFinite(unifiedHeight) || unifiedHeight <= EPSILON) return null;
  const aspects = new Map<number, number>();
  for (const item of usable) aspects.set(item.itemId, item.width / item.height);
  const order = readingOrder(usable, unifiedHeight * BAND_RATIO);
  const ratioGap = Number.isFinite(gapRatio) ? Math.max(0, gapRatio) : 0;
  const rows = targetRowCount(usable.length, trimmedAspect(usable));
  const center = trimmedCenter(usable);
  const members = order.map((itemId) => ({ itemId, aspect: aspects.get(itemId) ?? 1 }));
  const layout = layoutArray(members, {
    unifiedHeight,
    gapRatio: ratioGap,
    rowCount: rows,
    center,
  });
  return { order, aspects, unifiedHeight, center, rowCount: rows, layout };
}

/**
 * 拖拽时把指针位置换算成插入下标（返回 0..成员数）。
 *
 * 按最近的行的中心高度决定落在哪一行，再按行内条目中心 x 判断左右；行与行在阅读序里
 * 首尾相接，因此落在两行之间时不会出现歧义下标。
 */
export function insertionIndexAtPoint(layout: ArrayLayout, point: Point): number {
  if (layout.rows.length === 0) return 0;
  const memberById = new Map(layout.items.map((item) => [item.itemId, item]));
  let bestRow = 0;
  let bestDistance = Number.POSITIVE_INFINITY;
  for (let index = 0; index < layout.rows.length; index += 1) {
    const distance = Math.abs(point[1] - layout.rows[index].centerY);
    if (distance < bestDistance) {
      bestDistance = distance;
      bestRow = index;
    }
  }
  let insertIndex = 0;
  for (let index = 0; index < bestRow; index += 1) {
    insertIndex += layout.rows[index].itemIds.length;
  }
  const row = layout.rows[bestRow];
  for (const itemId of row.itemIds) {
    const item = memberById.get(itemId);
    if (item && item.center[0] < point[0]) insertIndex += 1;
  }
  return insertIndex;
}

/** 把轴对齐包围盒转成四角点（左上 → 右上 → 右下 → 左下），供阵列外框与缩放锚点使用。 */
export function rectQuadFromBounds(bounds: Bounds): Quad {
  return [
    [bounds.minX, bounds.maxY],
    [bounds.maxX, bounds.maxY],
    [bounds.maxX, bounds.minY],
    [bounds.minX, bounds.minY],
  ];
}
