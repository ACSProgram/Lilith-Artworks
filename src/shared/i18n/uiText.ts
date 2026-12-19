import { lookupTemplate, productionCatalog, renderMessage } from "./translate";
import { getLocale } from "./store";
import { warnMissingMessage, type UiLocale } from "./messages";

/** 后端结构化文本的线上形态：keyed 对象或旧持久值/旧文案字符串。 */
export type UiText = string | { key: string; params?: Record<string, string> };

export function isKeyedUiText(
  text: UiText | null | undefined,
): text is { key: string; params?: Record<string, string> } {
  return typeof text === "object" && text !== null && typeof text.key === "string";
}

/**
 * 渲染后端 `UiText`：字符串（旧持久值/旧文案）原样返回，keyed 对象按当前界面语言查表渲染；
 * 当前语言缺失时按源语言兜底，两张表都没有时回退 `fallback`，未提供则回落安全占位
 * `errors.common.unknown`，不把内部 key 路径显示给用户。查表走与 `translate` 相同的
 * `lookupTemplate`，复数变体与单数/复数选择不会另成一套规则。
 */
export function translateUiText(
  text: UiText | null | undefined,
  locale: UiLocale = getLocale(),
  fallback?: string,
): string {
  if (text == null) return "";
  if (typeof text === "string") return text;
  const catalog = productionCatalog(locale);
  if (lookupTemplate(catalog, text.key, text.params) === undefined) {
    warnMissingMessage(text.key, locale);
    return fallback ?? renderMessage(catalog, "errors.common.unknown");
  }
  return renderMessage(catalog, text.key, text.params);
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
