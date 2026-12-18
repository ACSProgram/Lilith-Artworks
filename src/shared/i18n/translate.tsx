import { Fragment, useCallback, type ReactNode } from "react";
import {
  enMessages,
  interpolateMessage,
  warnMissingMessage,
  zhMessages,
  type MessageKey,
  type MessageTable,
  type UiLocale,
} from "./messages";
import { getLocale, useLocale } from "./store";

/** 参数值一律字符串化；数字参数可直接传入，渲染前统一转成字符串。 */
export type TranslateParams = Record<string, string | number>;

function stringifyParams(params?: TranslateParams): Record<string, string> | undefined {
  if (!params) return undefined;
  const result: Record<string, string> = {};
  for (const [name, value] of Object.entries(params)) result[name] = String(value);
  return result;
}

/** 按兜底链选择模板：当前语言 → zh-CN；复数只在 en-US 且存在 `_one`/`_other` 时按 count 选择。 */
export function lookupTemplate(
  zhTable: MessageTable,
  enTable: MessageTable,
  locale: UiLocale,
  key: string,
  params?: Record<string, string>,
): string | undefined {
  if (locale === "en-US") {
    const one = enTable[`${key}_one`];
    const other = enTable[`${key}_other`];
    if (one !== undefined || other !== undefined) {
      const chosen = params?.count === "1" ? one : other;
      if (chosen !== undefined) return chosen;
      return zhTable[key];
    }
    const translated = enTable[key];
    if (translated !== undefined) return translated;
  }
  return zhTable[key];
}

/** 嵌套参数最多展开的层数，与 Rust `catalog::MAX_NESTED_PARAM_DEPTH` 一致。 */
const MAX_NESTED_PARAM_DEPTH = 3;
const STORED_PREFIX = "i18n:v1:";

/** 参数值是否是 `i18n:v1:` 编码的后端文本；坏 JSON 一律当作普通文本。 */
function decodeStoredParam(
  value: string,
): { key: string; params?: Record<string, string> } | undefined {
  if (!value.startsWith(STORED_PREFIX)) return undefined;
  try {
    const parsed = JSON.parse(value.slice(STORED_PREFIX.length)) as {
      key?: unknown;
      params?: unknown;
    };
    if (typeof parsed.key !== "string" || parsed.key.length === 0) return undefined;
    const params =
      parsed.params && typeof parsed.params === "object"
        ? (parsed.params as Record<string, string>)
        : undefined;
    return { key: parsed.key, params };
  } catch {
    return undefined;
  }
}

/**
 * 纯渲染函数：用给定表按语言渲染一条消息；任何一层都找不到时返回 key 本身。
 * 与 Rust `i18n::catalog::render` 共用 `locales/render-vectors.json` 测试向量。
 */
export function renderMessage(
  zhTable: MessageTable,
  enTable: MessageTable,
  locale: UiLocale,
  key: string,
  params?: TranslateParams,
): string {
  return renderMessageDepth(zhTable, enTable, locale, key, params, MAX_NESTED_PARAM_DEPTH);
}

function renderMessageDepth(
  zhTable: MessageTable,
  enTable: MessageTable,
  locale: UiLocale,
  key: string,
  params: TranslateParams | undefined,
  depth: number,
): string {
  const stringParams = stringifyParams(params);
  const template = lookupTemplate(zhTable, enTable, locale, key, stringParams);
  if (template === undefined) {
    warnMissingMessage(key, locale);
    return key;
  }
  return interpolateMessage(template, stringParams, (value) => {
    if (depth === 0) return value;
    const nested = decodeStoredParam(value);
    if (!nested) return value;
    return renderMessageDepth(zhTable, enTable, locale, nested.key, nested.params, depth - 1);
  });
}

/** 按当前生产文案表渲染一条消息。 */
export function translate(
  locale: UiLocale,
  key: MessageKey,
  params?: TranslateParams,
): string {
  return renderMessage(zhMessages, enMessages, locale, key, params);
}

/**
 * 组件内使用的翻译函数：随 locale 变化换身份，可直接放进 `useMemo` 依赖。
 * 组件通过它订阅语言变化并重渲染。
 */
export function useT(): (key: MessageKey, params?: TranslateParams) => string {
  const locale = useLocale();
  return useCallback(
    (key: MessageKey, params?: TranslateParams) => translate(locale, key, params),
    [locale],
  );
}

/** 事件处理器、模块级常量映射与 controller 使用的当前语言翻译（读取 store 快照）。 */
export function t(key: MessageKey, params?: TranslateParams): string {
  return translate(getLocale(), key, params);
}

/**
 * 带嵌入节点或参数的整句：`{slot}` 由 `slots` 填充，`{name}` 由 `params` 填充，
 * 缺失的占位原样保留。模板查表规则与 `translate` 一致。
 */
export function T({
  id,
  params,
  slots,
}: {
  id: MessageKey;
  params?: TranslateParams;
  slots?: Record<string, ReactNode>;
}): ReactNode {
  const locale = useLocale();
  const stringParams = stringifyParams(params);
  const template = lookupTemplate(zhMessages, enMessages, locale, id, stringParams);
  if (template === undefined) {
    warnMissingMessage(id, locale);
    return id;
  }
  if (!slots || Object.keys(slots).length === 0) {
    return renderMessageDepth(
      zhMessages,
      enMessages,
      locale,
      id,
      params,
      MAX_NESTED_PARAM_DEPTH,
    );
  }
  const nodes: ReactNode[] = [];
  const resolveParam = (value: string) => {
    const nested = decodeStoredParam(value);
    if (!nested) return value;
    return renderMessageDepth(
      zhMessages,
      enMessages,
      locale,
      nested.key,
      nested.params,
      MAX_NESTED_PARAM_DEPTH - 1,
    );
  };
  let rest = template;
  let index = 0;
  for (;;) {
    const start = rest.indexOf("{");
    if (start === -1) break;
    const after = rest.slice(start + 1);
    const end = after.indexOf("}");
    if (end === -1) break;
    const name = after.slice(0, end);
    if (start > 0) nodes.push(rest.slice(0, start));
    if (Object.prototype.hasOwnProperty.call(slots, name)) {
      nodes.push(<Fragment key={`slot-${index}`}>{slots[name]}</Fragment>);
    } else if (stringParams && Object.prototype.hasOwnProperty.call(stringParams, name)) {
      nodes.push(resolveParam(stringParams[name]));
    } else {
      nodes.push(`{${name}}`);
    }
    index += 1;
    rest = after.slice(end + 1);
  }
  if (rest) nodes.push(rest);
  return <>{nodes}</>;
}