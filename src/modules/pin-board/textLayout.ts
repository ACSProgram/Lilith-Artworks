import {
  PIN_BOARD_NATIVE_TEXTURE_LIMIT,
  PIN_BOARD_RGBA_PREVIEW_BUDGET_BYTES,
} from "./texturePolicy";
import type { PinBoardTextAlign, PinBoardTextItem, PinBoardTextStyle } from "./types";

/** 与 Rust `pin_board::repository::TEXT_FONT_FAMILY` 保持一致。 */
export const PIN_BOARD_TEXT_FONT_FAMILY =
  '"Microsoft YaHei UI", "Segoe UI", sans-serif';
export const PIN_BOARD_TEXT_LINE_HEIGHT_RATIO = 1.3;
export const PIN_BOARD_TEXT_MAX_DIMENSION = 8192;
/** 与 Rust `pin_board::repository::MAX_TEXT_CHARS` 保持一致。 */
export const PIN_BOARD_TEXT_MAX_CHARS = 5000;

/** 常规体：新建文字的默认样式，也是迁移前旧文字的取值。 */
export const PIN_BOARD_TEXT_REGULAR_STYLE: PinBoardTextStyle = {
  bold: false,
  italic: false,
  underline: false,
};

/** 下划线的粗细与位置：相对字号的固定比例，随字号一起缩放。 */
/** 下划线线粗与下沉量，按字号取比例；编辑框的 CSS 下划线也复用线粗比例。 */
export const PIN_BOARD_TEXT_UNDERLINE_THICKNESS_RATIO = 0.06;
const UNDERLINE_OFFSET_RATIO = 0.12;

export interface PinBoardTextMetrics {
  lines: string[];
  width: number;
  height: number;
  lineHeight: number;
}

export interface PinBoardTextRaster {
  width: number;
  height: number;
  rgba: Uint8ClampedArray;
}

/**
 * 样式对应的 canvas 字体串。
 *
 * 度量与栅格化必须用同一份字体串：粗体改变字宽，漏掉它会让四边形与实际墨迹
 * 对不上（文字被拉伸或留白）。斜体只改变字形倾斜，不改变前进宽度，但仍要一起给。
 */
export function pinBoardTextFont(style: PinBoardTextStyle, fontSize: number): string {
  const prefix = `${style.italic ? "italic " : ""}${style.bold ? "bold " : ""}`;
  return `${prefix}${fontSize}px ${PIN_BOARD_TEXT_FONT_FAMILY}`;
}

function textLines(text: string): string[] {
  return text.replace(/\r\n?/g, "\n").split("\n");
}

function createCanvas(
  width: number,
  height: number,
): { canvas: HTMLCanvasElement; context: CanvasRenderingContext2D } {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext("2d");
  if (!context) throw new Error("无法创建文字画布");
  return { canvas, context };
}

/** 度量只需 `measureText`：复用一块 1×1 画布，避免每次量字都新建 canvas。 */
let measureContext: CanvasRenderingContext2D | null = null;

function metricContext(): CanvasRenderingContext2D {
  measureContext ??= createCanvas(1, 1).context;
  return measureContext;
}

/** 屏幕显示与导出共用的字体度量：行宽取最长行，行高固定比例。 */
export function measurePinBoardText(
  text: string,
  fontSize: number,
  style: PinBoardTextStyle,
): PinBoardTextMetrics {
  const safeSize = Number.isFinite(fontSize) ? Math.max(1, fontSize) : 1;
  const lines = textLines(text);
  const lineHeight = Math.ceil(safeSize * PIN_BOARD_TEXT_LINE_HEIGHT_RATIO);
  const context = metricContext();
  context.font = pinBoardTextFont(style, safeSize);
  const width = Math.max(
    1,
    Math.ceil(Math.max(...lines.map((line) => context.measureText(line || " ").width))),
  );
  return {
    lines,
    width,
    height: Math.max(1, lineHeight * lines.length),
    lineHeight,
  };
}

function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value));
}

/**
 * 把文字块内的局部坐标换算成 `textarea` 的光标位置（UTF-16 偏移）。
 *
 * 进入就地编辑时用它把右键/第二次点击的位置落成插入点。行按 1.3 倍行盒取，
 * 列按当前对齐方式对到该行行首，再在逐字前缀宽度里找最近的位置；点击落在行外
 * 时收敛到最近的一行，不会把光标放到不存在的行。样式必须一起给：粗体字宽不同，
 * 用常规体量前缀会把光标落偏一个字。
 */
export function pinBoardTextCaretIndex(
  text: string,
  fontSize: number,
  align: PinBoardTextAlign,
  blockWidth: number,
  localX: number,
  localY: number,
  style: PinBoardTextStyle,
): number {
  const metrics = measurePinBoardText(text, fontSize, style);
  const lineIndex = Math.min(
    metrics.lines.length - 1,
    Math.max(0, Math.floor(localY / Math.max(metrics.lineHeight, 1))),
  );
  const line = metrics.lines[lineIndex];
  const context = metricContext();
  context.font = pinBoardTextFont(style, Math.max(1, fontSize));
  const lineWidth = context.measureText(line).width;
  const lineStart = align === "left"
    ? 0
    : align === "right"
      ? blockWidth - lineWidth
      : (blockWidth - lineWidth) / 2;
  const target = clamp01((localX - lineStart) / Math.max(lineWidth, 1)) * lineWidth;
  let offset = 0;
  for (let index = 0; index < lineIndex; index += 1) offset += metrics.lines[index].length + 1;
  let prefix = "";
  let position = 0;
  let best = 0;
  let bestDistance = Math.abs(target);
  for (const character of Array.from(line)) {
    prefix += character;
    position += character.length;
    const distance = Math.abs(target - context.measureText(prefix).width);
    if (distance < bestDistance) {
      bestDistance = distance;
      best = position;
    }
  }
  return offset + best;
}

function budgetedTextDimension(item: PinBoardTextItem): number {
  const long = Math.max(item.width, item.height);
  const short = Math.min(item.width, item.height);
  const ratio = short > 0 ? short / long : 1;
  const approximate = Math.floor(
    Math.sqrt(PIN_BOARD_RGBA_PREVIEW_BUDGET_BYTES / (4 * Math.max(ratio, 1e-6))),
  );
  let dimension = Math.max(1, Math.min(PIN_BOARD_TEXT_MAX_DIMENSION, approximate));
  // 与渲染器读取 RGBA 负载时的上限对齐：取整后的面积也不得超过预算。
  while (
    dimension > 1
    && textTextureRgbaBytes(item, dimension) > PIN_BOARD_RGBA_PREVIEW_BUDGET_BYTES
  ) {
    dimension -= 1;
  }
  return dimension;
}

/** 请求长边决定纹理清晰度；与位图不同，文字可以超过逻辑像素尺寸。 */
export function requestedTextTextureDimension(
  item: PinBoardTextItem,
  displayDimension: number,
  deviceLimit: number,
): number {
  const finiteDeviceLimit = Number.isFinite(deviceLimit)
    ? Math.max(1, Math.floor(deviceLimit))
    : PIN_BOARD_NATIVE_TEXTURE_LIMIT;
  const cap = Math.min(
    PIN_BOARD_NATIVE_TEXTURE_LIMIT,
    finiteDeviceLimit,
    budgetedTextDimension(item),
  );
  const desired = Math.max(256, displayDimension * 1.25);
  return Math.max(1, Math.round(Math.min(cap, desired)));
}

/** 按请求长边缩放后的实际纹理尺寸。 */
export function textTextureDimensions(
  item: PinBoardTextItem,
  maxDimension: number,
): [number, number] {
  const long = Math.max(item.width, item.height);
  const scale = maxDimension / Math.max(long, 1);
  return [
    Math.max(1, Math.min(maxDimension, Math.round(item.width * scale))),
    Math.max(1, Math.min(maxDimension, Math.round(item.height * scale))),
  ];
}

export function textTextureRgbaBytes(
  item: PinBoardTextItem,
  maxDimension: number,
): number {
  const [width, height] = textTextureDimensions(item, maxDimension);
  return width * height * 4;
}

export function textTextureResidentBytes(
  item: PinBoardTextItem,
  maxDimension: number,
): number {
  const [width, height] = textTextureDimensions(item, maxDimension);
  const bytesPerRow = Math.ceil((width * 4) / 256) * 256;
  return bytesPerRow * height;
}

interface DrawnText {
  canvas: HTMLCanvasElement;
  context: CanvasRenderingContext2D;
  width: number;
  height: number;
}

interface TextInk {
  ascent: number;
  descent: number;
}

/**
 * 取整个文本块的真实字形墨迹上下界。
 *
 * `measureText` 的宽度是行宽，`actualBoundingBoxAscent/Descent` 才是字形实际
 * 画到的范围；用后者定位基线，文字块才能在行盒里真正居中，也不会因为字形
 * 略高于 em 方框而被纹理顶边裁掉。
 */
function measureTextInk(
  context: CanvasRenderingContext2D,
  lines: string[],
  fontSize: number,
): TextInk {
  let ascent = 0;
  let descent = 0;
  for (const line of lines) {
    if (!line) continue;
    const measured = context.measureText(line);
    const lineAscent = measured.actualBoundingBoxAscent;
    const lineDescent = measured.actualBoundingBoxDescent;
    if (Number.isFinite(lineAscent)) ascent = Math.max(ascent, lineAscent);
    if (Number.isFinite(lineDescent)) descent = Math.max(descent, lineDescent);
  }
  // 仅空白行或旧环境缺少墨迹度量时退回经验值，保证基线仍然可用。
  if (!(ascent > 0)) return { ascent: fontSize * 0.8, descent: fontSize * 0.2 };
  return { ascent, descent: Number.isFinite(descent) && descent > 0 ? descent : 0 };
}

/** 按请求长边把文字画到离屏 canvas；显示纹理这一条路径的绘制逻辑。 */
function drawPinBoardText(item: PinBoardTextItem, maxDimension: number): DrawnText {
  const metrics = measurePinBoardText(item.text, item.fontSize, item);
  const [width, height] = textTextureDimensions(item, maxDimension);
  const scale = Math.min(width / metrics.width, height / metrics.height);
  const { canvas, context } = createCanvas(width, height);
  context.clearRect(0, 0, width, height);
  let fontSize = item.fontSize * scale;
  context.font = pinBoardTextFont(item, fontSize);
  context.fillStyle = item.color;
  context.textAlign = item.align;
  context.textBaseline = "alphabetic";
  const x = item.align === "left" ? 0 : item.align === "right" ? width : width / 2;
  const lineHeight = metrics.lineHeight * scale;
  let ink = measureTextInk(context, metrics.lines, fontSize);
  // 极端字形（组合符号、表情等）可能高于行盒；等比缩小绘制字号，避免上下裁切。
  if (ink.ascent + ink.descent > lineHeight) {
    fontSize *= lineHeight / (ink.ascent + ink.descent);
    context.font = pinBoardTextFont(item, fontSize);
    ink = measureTextInk(context, metrics.lines, fontSize);
  }
  // 旧实现用 textBaseline = "top"，1.3 倍行高的余量全留在下方，文字因此偏上且
  // 顶部越出纹理。这里把墨迹块在每行行盒里垂直居中，再按墨迹上界定位基线。
  const inkOffset = (lineHeight - ink.ascent - ink.descent) / 2;
  metrics.lines.forEach((line, index) => {
    const baseline = index * lineHeight + inkOffset + ink.ascent;
    context.fillText(line, x, baseline);
    if (item.underline && line.length > 0) {
      drawUnderline(context, line, item.align, width, height, baseline, fontSize);
    }
  });
  return { canvas, context, width, height };
}

/**
 * 每行在基线下方画一条与文字等宽的横线。
 *
 * 只覆盖这一行自己的宽度（不是整个块宽）：多行文字各自下划线，短行不会拉出一条
 * 通到右边的长线。起点按对齐方式对齐到该行的字形范围，与 `fillText` 的锚点同源。
 * 极端字形（墨迹几乎撑满行盒）时线会落到纹理底边外，此时上提到贴边位置——
 * 宁可贴边也不让最后一行没有下划线。
 */
function drawUnderline(
  context: CanvasRenderingContext2D,
  line: string,
  align: PinBoardTextItem["align"],
  blockWidth: number,
  blockHeight: number,
  baseline: number,
  fontSize: number,
): void {
  const lineWidth = context.measureText(line).width;
  if (!(lineWidth > 0)) return;
  const startX = align === "left" ? 0 : align === "right" ? blockWidth - lineWidth : (blockWidth - lineWidth) / 2;
  const thickness = Math.max(1, Math.round(fontSize * PIN_BOARD_TEXT_UNDERLINE_THICKNESS_RATIO));
  const offset = Math.max(1, Math.round(fontSize * UNDERLINE_OFFSET_RATIO));
  const y = Math.max(0, Math.min(baseline + offset, blockHeight - thickness));
  context.fillRect(startX, y, lineWidth, thickness);
}

export function rasterizePinBoardText(
  item: PinBoardTextItem,
  maxDimension: number,
): PinBoardTextRaster {
  const { context, width, height } = drawPinBoardText(item, maxDimension);
  return {
    width,
    height,
    rgba: context.getImageData(0, 0, width, height).data,
  };
}

/**
 * 与 Rust 纹理读取一致的 RGBA 负载：`"RGBA"` + 小端宽高 + 像素。
 * 渲染器复用既有 `isRgbaPayload` 分支上传。
 */
export function textRgbaPayload(
  item: PinBoardTextItem,
  maxDimension: number,
): Uint8Array {
  const { width, height, rgba } = rasterizePinBoardText(item, maxDimension);
  const payload = new Uint8Array(12 + rgba.byteLength);
  payload[0] = 0x52;
  payload[1] = 0x47;
  payload[2] = 0x42;
  payload[3] = 0x41;
  const view = new DataView(payload.buffer);
  view.setUint32(4, width, true);
  view.setUint32(8, height, true);
  payload.set(rgba, 12);
  return payload;
}
