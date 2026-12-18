/**
 * 文字就地编辑的纯换算：有效字号、屏幕几何、草稿校验与文字签名。
 *
 * 这里不碰渲染器、React 或 Tauri；渲染器负责会话与模型，`PinBoardTextEditor`
 * 只负责把这里算出的屏幕框画出来。
 */

import { imageSize, quadCenter, worldToScreen, type Point, type Quad, type Viewport } from "./geometry";
import {
  PIN_BOARD_TEXT_MAX_CHARS,
  PIN_BOARD_TEXT_MAX_DIMENSION,
  measurePinBoardText,
  pinBoardTextCaretIndex,
} from "./textLayout";
import type { PinBoardTextAlign, PinBoardTextItem, PinBoardTextStyle } from "./types";
import { t } from "../../shared/i18n/index";

/** 字体栏的有效字号输入范围（CSS 像素无关：显示值与数据库字号 × 条目缩放同单位）。 */
export const PIN_BOARD_TEXT_EDIT_MIN_FONT_SIZE = 12;
export const PIN_BOARD_TEXT_EDIT_MAX_FONT_SIZE = 240;
/** 与 Rust 文字载荷校验一致：数据库字号不得超过该值。 */
export const PIN_BOARD_TEXT_MAX_DATABASE_FONT_SIZE = 1000;

export interface PinBoardTextDraft extends PinBoardTextStyle {
  text: string;
  /** 数据库里的世界单位字号；有效字号 = fontSize × 条目缩放。 */
  fontSize: number;
  color: string;
  align: PinBoardTextAlign;
}

export interface PinBoardTextScale {
  /** 四边形宽 ÷ 文字测量宽。 */
  x: number;
  /** 四边形高 ÷ 文字测量高。四角缩放与工具栏缩放都是等比的，通常等于 `x`。 */
  y: number;
}

export interface PinBoardTextEditGeometry {
  /** 编辑框中心（CSS 像素，相对画布左上角）。 */
  centerX: number;
  centerY: number;
  /** 屏幕旋转角（CSS 的 y 轴向下，顺时针为正）。 */
  angle: number;
  /** CSS 像素 / 世界单位。 */
  pixelsPerWorldUnit: number;
}

/** 新建文字提交给 `create_pin_board_text` 的载荷。 */
export interface PinBoardNewTextRequest extends PinBoardTextStyle {
  text: string;
  fontSize: number;
  color: string;
  align: PinBoardTextAlign;
  measuredWidth: number;
  measuredHeight: number;
  centerX: number;
  centerY: number;
}

export type PinBoardNewTextResult =
  | { ok: true; request: PinBoardNewTextRequest }
  | { ok: false; error: string };

export interface PinBoardTextScreenMetrics {
  screenFontSize: number;
  width: number;
  height: number;
}

export type PinBoardTextDraftResult =
  | {
    ok: true;
    width: number;
    height: number;
    fontSize: number;
    color: string;
    align: PinBoardTextAlign;
    bold: boolean;
    italic: boolean;
    underline: boolean;
    points: Quad;
  }
  | { ok: false; error: string };

export function pinBoardTextScale(
  item: Pick<PinBoardTextItem, "points" | "width" | "height">,
): PinBoardTextScale {
  const [width, height] = imageSize(item);
  return {
    x: width / Math.max(item.width, 1e-9),
    y: height / Math.max(item.height, 1e-9),
  };
}

/** 字体栏显示的用户可见字号，单位是世界单位。 */
export function effectivePinBoardFontSize(fontSize: number, scale: number): number {
  return fontSize * scale;
}

/** 用户修改有效字号后反算数据库字号：条目缩放保持不变。 */
export function databaseFontSizeFor(effective: number, scale: number): number {
  return effective / Math.max(scale, 1e-9);
}

/**
 * 文字签名：保存 payload 的取舍口径。
 *
 * 颜色统一小写，因为取色器输出小写、仓库返回大写；两处必须视为同一个值，
 * 否则每次保存都会误判成“文字变了”。三个样式位一起参与签名：只把字改成粗体
 * 也算一次文字变化，必须写回仓库。
 */
export function pinBoardTextSignature(
  item: Pick<
    PinBoardTextItem,
    "text" | "fontSize" | "color" | "align" | "width" | "height"
  > & PinBoardTextStyle,
): string {
  return JSON.stringify([
    item.text,
    item.fontSize,
    item.color.toLowerCase(),
    item.align,
    item.bold,
    item.italic,
    item.underline,
    item.width,
    item.height,
  ]);
}

export function textDraftFromItem(item: PinBoardTextItem): PinBoardTextDraft {
  return {
    text: item.text,
    fontSize: item.fontSize,
    color: item.color.toLowerCase(),
    align: item.align,
    bold: item.bold,
    italic: item.italic,
    underline: item.underline,
  };
}

/** 草稿里的样式位收敛成布尔：只有 `true` 算开启，其余一律视为关闭。 */
function textStyleOf(source: PinBoardTextStyle): PinBoardTextStyle {
  return {
    bold: source.bold === true,
    italic: source.italic === true,
    underline: source.underline === true,
  };
}

/**
 * 围绕原中心、沿原旋转方向重建文字四边形。
 *
 * 世界坐标 y 轴向上，角点顺序与 `PinBoardItem.points` 一致：
 * 左上 → 右上 → 右下 → 左下。
 */
export function buildTextQuad(center: Point, angle: number, width: number, height: number): Quad {
  const cosine = Math.cos(angle);
  const sine = Math.sin(angle);
  const corner = (x: number, y: number): Point => [
    center[0] + x * cosine - y * sine,
    center[1] + x * sine + y * cosine,
  ];
  return [
    corner(-width / 2, height / 2),
    corner(width / 2, height / 2),
    corner(width / 2, -height / 2),
    corner(-width / 2, -height / 2),
  ];
}

/** 编辑框的屏幕中心、旋转角与比例；缩放/平移/窗口变化后重新计算。 */
export function pinBoardTextEditGeometry(
  item: Pick<PinBoardTextItem, "points">,
  rect: Pick<DOMRect, "width" | "height">,
  viewport: Viewport,
): PinBoardTextEditGeometry {
  const center = quadCenter(item.points);
  const [centerX, centerY] = worldToScreen(center, rect, viewport);
  const [leftTopX, leftTopY] = worldToScreen(item.points[0], rect, viewport);
  const [rightTopX, rightTopY] = worldToScreen(item.points[1], rect, viewport);
  return {
    centerX,
    centerY,
    angle: Math.atan2(rightTopY - leftTopY, rightTopX - leftTopX),
    pixelsPerWorldUnit: rect.height / Math.max(viewport.height, 1e-9),
  };
}

/** 编辑框的屏幕字号与宽高：随内容增长，始终以四边形中心为锚点。 */
export function pinBoardTextScreenMetrics(
  draft: Pick<PinBoardTextDraft, "text" | "fontSize"> & PinBoardTextStyle,
  scale: number,
  pixelsPerWorldUnit: number,
): PinBoardTextScreenMetrics {
  const screenFontSize = Math.max(1, draft.fontSize * scale * pixelsPerWorldUnit);
  const metrics = measurePinBoardText(draft.text, screenFontSize, draft);
  return {
    screenFontSize,
    width: Math.max(metrics.width, 2),
    height: Math.max(metrics.height, 2),
  };
}

/** 与 Rust 一致的字符口径：按 Unicode 码点计数，不按 UTF-16 单元。 */
export function pinBoardTextCharCount(text: string): number {
  return [...text].length;
}

/**
 * 校验并解算一次文字草稿：返回新的测量宽高、归一化颜色与重建后的四边形。
 *
 * 空内容由调用方按取消处理；这里仍拒绝，避免绕过入口写入空文字。
 */
export function resolvePinBoardTextDraft(
  draft: PinBoardTextDraft,
  scale: PinBoardTextScale,
  center: Point,
  angle: number,
): PinBoardTextDraftResult {
  if (draft.text.trim().length === 0) {
    return { ok: false, error: t("pin-board.text.empty") };
  }
  if (pinBoardTextCharCount(draft.text) > PIN_BOARD_TEXT_MAX_CHARS) {
    return { ok: false, error: t("pin-board.text.too-long", { max: String(PIN_BOARD_TEXT_MAX_CHARS) }) };
  }
  if (!Number.isFinite(draft.fontSize)
    || draft.fontSize <= 0
    || draft.fontSize > PIN_BOARD_TEXT_MAX_DATABASE_FONT_SIZE) {
    return { ok: false, error: t("pin-board.text.font-size-invalid") };
  }
  const color = draft.color.toLowerCase();
  if (!/^#[0-9a-f]{6}$/.test(color)) {
    return { ok: false, error: t("pin-board.text.color-invalid") };
  }
  if (!matchesAlign(draft.align)) {
    return { ok: false, error: t("pin-board.text.align-invalid") };
  }
  const style = textStyleOf(draft);
  const metrics = measurePinBoardText(draft.text, draft.fontSize, style);
  if (metrics.width > PIN_BOARD_TEXT_MAX_DIMENSION
    || metrics.height > PIN_BOARD_TEXT_MAX_DIMENSION) {
    return { ok: false, error: t("pin-board.text.too-large") };
  }
  return {
    ok: true,
    width: metrics.width,
    height: metrics.height,
    fontSize: draft.fontSize,
    color,
    align: draft.align,
    ...style,
    points: buildTextQuad(center, angle, metrics.width * scale.x, metrics.height * scale.y),
  };
}

function matchesAlign(align: string): align is PinBoardTextAlign {
  return align === "left" || align === "center" || align === "right";
}

/**
 * 校验新建文字的草稿并解出创建载荷。
 *
 * 新条目的条目缩放为 1：测量宽高就是四边形宽高，字号就是有效字号。角度固定 0，
 * 提交后由创建命令按中心点落成水平四边形。
 */
export function resolveNewPinBoardTextDraft(
  draft: PinBoardTextDraft,
  center: Point,
): PinBoardNewTextResult {
  const resolved = resolvePinBoardTextDraft(draft, { x: 1, y: 1 }, center, 0);
  if (!resolved.ok) return resolved;
  return {
    ok: true,
    request: {
      text: draft.text,
      fontSize: resolved.fontSize,
      color: resolved.color,
      align: resolved.align,
      bold: resolved.bold,
      italic: resolved.italic,
      underline: resolved.underline,
      measuredWidth: resolved.width,
      measuredHeight: resolved.height,
      centerX: center[0],
      centerY: center[1],
    },
  };
}

/**
 * 把世界坐标落成文字条目里的光标位置。
 *
 * 四角构成仿射映射（平移 + 旋转 + 缩放 + 镜像），反解出局部坐标后交给
 * `pinBoardTextCaretIndex`。四边形退化时返回 null，调用方退回文本末尾。
 */
export function pinBoardTextCaretIndexAtPoint(
  item: Pick<
    PinBoardTextItem,
    "text" | "fontSize" | "align" | "width" | "height" | "points"
  > & PinBoardTextStyle,
  point: Point,
): number | null {
  const [origin, right, , bottom] = item.points;
  const edgeX: Point = [right[0] - origin[0], right[1] - origin[1]];
  const edgeY: Point = [bottom[0] - origin[0], bottom[1] - origin[1]];
  const determinant = edgeX[0] * edgeY[1] - edgeX[1] * edgeY[0];
  if (Math.abs(determinant) < 1e-9) return null;
  const deltaX = point[0] - origin[0];
  const deltaY = point[1] - origin[1];
  const alongX = (deltaX * edgeY[1] - deltaY * edgeY[0]) / determinant;
  const alongY = (edgeX[0] * deltaY - edgeX[1] * deltaX) / determinant;
  return pinBoardTextCaretIndex(
    item.text,
    item.fontSize,
    item.align,
    item.width,
    Math.min(1, Math.max(0, alongX)) * item.width,
    Math.min(1, Math.max(0, alongY)) * item.height,
    item,
  );
}

/** 世界四边形第一条边（左上 → 右上）的世界旋转角。 */
export function textQuadAngle(quad: Quad): number {
  return Math.atan2(quad[1][1] - quad[0][1], quad[1][0] - quad[0][0]);
}
