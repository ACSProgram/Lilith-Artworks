import { getMessage, type UiLocale } from "./messages";

/** 后端结构化文本的线上形态：keyed 对象或旧持久值/旧文案字符串。 */
export type UiText = string | { key: string; params?: Record<string, string> };

export function isKeyedUiText(
  text: UiText | null | undefined,
): text is { key: string; params?: Record<string, string> } {
  return typeof text === "object" && text !== null && typeof text.key === "string";
}

/**
 * 渲染后端 `UiText`：字符串（旧持久值/旧文案）原样返回，keyed 对象查表渲染，
 * 缺失 key 回退为 key 本身。阶段二固定 zh-CN，阶段三接入当前语言。
 */
export function translateUiText(
  text: UiText | null | undefined,
  locale: UiLocale = "zh-CN",
): string {
  if (text == null) return "";
  if (typeof text === "string") return text;
  return getMessage(text.key, locale, text.params);
}

/** 按值比较两份 `UiText`；参数顺序不影响结果，缺失 `params` 与空对象等价。 */
export function sameUiText(
  a: UiText | null | undefined,
  b: UiText | null | undefined,
): boolean {
  if (a === b) return true;
  if (a == null || b == null) return false;
  if (typeof a === "string" || typeof b === "string") return false;
  if (a.key !== b.key) return false;
  const aParams = a.params ?? {};
  const bParams = b.params ?? {};
  const aKeys = Object.keys(aParams);
  if (aKeys.length !== Object.keys(bParams).length) return false;
  return aKeys.every((key) => bParams[key] === aParams[key]);
}
