import { Fragment, useCallback, type ReactNode } from "react";
import {
  interpolateMessage,
  messagesByLocale,
  SOURCE_LOCALE,
  PLURAL_LOCALES,
  warnMissingMessage,
  type MessageKey,
  type MessageTable,
  type UiLocale,
} from "./messages";
import { getLocale, useLocale } from "./store";

/** 参数值一律字符串化；数字参数可直接传入，渲染前统一转成字符串。 */
export type TranslateParams = Record<string, string | number>;

/** 生产入口在两张表里都查不到 key 时的安全占位，与 Rust `catalog::text` 一致。 */
const UNKNOWN_MESSAGE_KEY: MessageKey = "errors.common.unknown";

/**
 * 渲染一条消息所需的两张表：当前语言表与源语言兜底表。与 Rust `catalog::Catalog` 同形，
 * 复数判定同样只由 `plural` 一处决定。
 */
export interface MessageCatalog {
  readonly locale: UiLocale;
  readonly current: MessageTable;
  readonly source: MessageTable;
  readonly plural: boolean;
}

/**
 * 唯一的复数判定入口：某语言是否用 `<key>_one` / `<key>_other`。测试向量构造表时也必须
 * 经过这里，避免复数规则在测试里各写一份。
 */
export function messageCatalog(
  locale: UiLocale,
  current: MessageTable,
  source: MessageTable = messagesByLocale[SOURCE_LOCALE],
): MessageCatalog {
  return { locale, current, source, plural: PLURAL_LOCALES.includes(locale) };
}

/** 生产文案表下的目录视图。 */
export function productionCatalog(locale: UiLocale): MessageCatalog {
  return messageCatalog(locale, messagesByLocale[locale], messagesByLocale[SOURCE_LOCALE]);
}

function stringifyParams(params?: TranslateParams): Record<string, string> | undefined {
  if (!params) return undefined;
  const result: Record<string, string> = {};
  for (const [name, value] of Object.entries(params)) result[name] = String(value);
  return result;
}

/** 按兜底链选择模板：当前语言 → 源语言；复数只在 `catalog.plural` 且存在变体时按 count 选择。 */
export function lookupTemplate(
  catalog: MessageCatalog,
  key: string,
  params?: Record<string, string>,
): string | undefined {
  if (catalog.plural) {
    const one = catalog.current[`${key}_one`];
    const other = catalog.current[`${key}_other`];
    if (one !== undefined || other !== undefined) {
      const chosen = params?.count === "1" ? one : other;
      return chosen ?? catalog.source[key];
    }
  }
  return catalog.current[key] ?? catalog.source[key];
}

/** 嵌套参数最多展开的层数，与 Rust `catalog::MAX_NESTED_PARAM_DEPTH` 一致。 */
const MAX_NESTED_PARAM_DEPTH = 3;
const STORED_PREFIX = "i18n:v1:";

/**
 * 普通参数值以 `i18n:v1:` 开头（或前置若干反斜杠后以它开头）时，编码端会补一个反斜杠；
 * 这里剥掉一个反斜杠还原字面值，与 Rust `i18n::text::unescape_param` 一致。
 */
function unescapeStoredParam(value: string): string | undefined {
  if (!value.startsWith("\\")) return undefined;
  let leading = 0;
  while (value[leading] === "\\") leading += 1;
  return value.slice(leading).startsWith(STORED_PREFIX) ? value.slice(1) : undefined;
}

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
 * 纯渲染函数：用给定目录按语言渲染一条消息；任何一层都找不到时返回 key 本身
 * （向量测试与嵌套参数按这个约定断言）。生产入口 `translate` / `T` / `translateUiText`
 * 在顶层缺 key 时改回落 `errors.common.unknown`，不把内部 key 路径显示给用户。
 * 与 Rust `i18n::catalog::render` 共用 `locales/render-vectors.json` 测试向量。
 */
export function renderMessage(
  catalog: MessageCatalog,
  key: string,
  params?: TranslateParams,
): string {
  return renderMessageDepth(catalog, key, params, MAX_NESTED_PARAM_DEPTH);
}

function renderMessageDepth(
  catalog: MessageCatalog,
  key: string,
  params: TranslateParams | undefined,
  depth: number,
): string {
  const stringParams = stringifyParams(params);
  const template = lookupTemplate(catalog, key, stringParams);
  if (template === undefined) {
    warnMissingMessage(key, catalog.locale);
    return key;
  }
  return interpolateMessage(template, stringParams, (value) => {
    if (depth === 0) return value;
    const literal = unescapeStoredParam(value);
    if (literal !== undefined) return literal;
    const nested = decodeStoredParam(value);
    if (!nested) return value;
    return renderMessageDepth(catalog, nested.key, nested.params, depth - 1);
  });
}

/** 按当前生产文案表渲染一条消息；顶层缺 key 时回落安全占位文案。 */
export function translate(
  locale: UiLocale,
  key: MessageKey,
  params?: TranslateParams,
): string {
  const catalog = productionCatalog(locale);
  if (lookupTemplate(catalog, key, stringifyParams(params)) === undefined) {
    warnMissingMessage(key, locale);
    return renderMessage(catalog, UNKNOWN_MESSAGE_KEY);
  }
  return renderMessage(catalog, key, params);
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
  const catalog = productionCatalog(locale);
  const stringParams = stringifyParams(params);
  const template = lookupTemplate(catalog, id, stringParams);
  if (template === undefined) {
    warnMissingMessage(id, locale);
    return renderMessage(catalog, UNKNOWN_MESSAGE_KEY);
  }
  if (!slots || Object.keys(slots).length === 0) {
    return renderMessageDepth(catalog, id, params, MAX_NESTED_PARAM_DEPTH);
  }
  const nodes: ReactNode[] = [];
  const resolveParam = (value: string) => {
    const literal = unescapeStoredParam(value);
    if (literal !== undefined) return literal;
    const nested = decodeStoredParam(value);
    if (!nested) return value;
    return renderMessageDepth(catalog, nested.key, nested.params, MAX_NESTED_PARAM_DEPTH - 1);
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