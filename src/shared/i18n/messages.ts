/**
 * 前端文案表：直接读取仓库 `locales/<locale>/*.json`（与 Rust 内嵌同一批文件），
 * 不引入新依赖。`SOURCE_LOCALE` 是源语言与最终兜底；每个目标语言表必须覆盖全部源语言
 * key（见 `LocaleMessages` 的 `satisfies` 约束）。
 *
 * 新增语言的入口就是 `UI_LOCALES` 与本文件的表集合：漏加 import 或漏加表都会在这里
 * 变成编译错误，而不是运行时悄悄回落中文。
 */
import app from "../../../locales/zh-CN/app.json";
import authenticity from "../../../locales/zh-CN/authenticity.json";
import common from "../../../locales/zh-CN/common.json";
import errors from "../../../locales/zh-CN/errors.json";
import history from "../../../locales/zh-CN/history.json";
import library from "../../../locales/zh-CN/library.json";
import pinBoard from "../../../locales/zh-CN/pin-board.json";
import progress from "../../../locales/zh-CN/progress.json";
import settings from "../../../locales/zh-CN/settings.json";
import enApp from "../../../locales/en-US/app.json";
import enAuthenticity from "../../../locales/en-US/authenticity.json";
import enCommon from "../../../locales/en-US/common.json";
import enErrors from "../../../locales/en-US/errors.json";
import enHistory from "../../../locales/en-US/history.json";
import enLibrary from "../../../locales/en-US/library.json";
import enPinBoard from "../../../locales/en-US/pin-board.json";
import enProgress from "../../../locales/en-US/progress.json";
import enSettings from "../../../locales/en-US/settings.json";
import jaApp from "../../../locales/ja-JP/app.json";
import jaAuthenticity from "../../../locales/ja-JP/authenticity.json";
import jaCommon from "../../../locales/ja-JP/common.json";
import jaErrors from "../../../locales/ja-JP/errors.json";
import jaHistory from "../../../locales/ja-JP/history.json";
import jaLibrary from "../../../locales/ja-JP/library.json";
import jaPinBoard from "../../../locales/ja-JP/pin-board.json";
import jaProgress from "../../../locales/ja-JP/progress.json";
import jaSettings from "../../../locales/ja-JP/settings.json";

/**
 * 全部受支持的语言标签，**源语言必须写在首位**；与 Rust `Locale::ALL` 一一对应，
 * 两侧一致性由 `tools/ci/check-i18n.mjs` 校验。新增语言：改这里、加 import、
 * 在 `messagesByLocale` 里登记，并在设置页的语言自称表补一条 key。
 */
export const UI_LOCALES = ["zh-CN", "en-US", "ja-JP"] as const;

export type UiLocale = (typeof UI_LOCALES)[number];

/** 源语言：文案表基准与最终兜底，与 Rust `Locale::SOURCE` 一致。 */
export const SOURCE_LOCALE: UiLocale = UI_LOCALES[0];

/**
 * 使用 `<key>_one` / `<key>_other` 复数变体的语言，与 Rust `Locale::has_plural_variants`
 * 和 `check-i18n.mjs` 的 `PLURAL_LANGUAGES` 三处对齐（守门会比对）：目前只有英文有
 * 单复数形态，中日韩都只写基础 key。
 */
export const PLURAL_LOCALES: readonly UiLocale[] = ["en-US"];

export const zhMessages = {
  ...common,
  ...app,
  ...settings,
  ...library,
  ...history,
  ...authenticity,
  ...pinBoard,
  ...errors,
  ...progress,
} as const;

export type MessageKey = keyof typeof zhMessages;

/** 查表用的宽松视图：渲染器与测试按字符串 key 取，复数变体也在其中。 */
export type MessageTable = Readonly<Record<string, string | undefined>>;

/** 复数变体只出现在启用复数的语言表（`<key>_one` / `<key>_other`），不进 `MessageKey`。 */
export type PluralVariantKey = `${MessageKey}_one` | `${MessageKey}_other`;
export type PluralMessageTable = Readonly<Partial<Record<PluralVariantKey, string>>>;

/**
 * 目标语言表的编译期契约：源语言每个 key 都必须有该语言的译文；复数变体单独建模，
 * 不混进基础 key。漏翻一条即编译报错。
 */
export type LocaleMessages = Readonly<Record<MessageKey, string>> & PluralMessageTable;

/** `satisfies` 在这里做完整性检查：漏翻一个源语言 key 会直接编译报错。 */
const enCatalog = {
  ...enCommon,
  ...enApp,
  ...enSettings,
  ...enLibrary,
  ...enHistory,
  ...enAuthenticity,
  ...enPinBoard,
  ...enErrors,
  ...enProgress,
} satisfies Record<MessageKey, string>;

export const enMessages: LocaleMessages = enCatalog;

const jaCatalog = {
  ...jaCommon,
  ...jaApp,
  ...jaSettings,
  ...jaLibrary,
  ...jaHistory,
  ...jaAuthenticity,
  ...jaPinBoard,
  ...jaErrors,
  ...jaProgress,
} satisfies Record<MessageKey, string>;

export const jaMessages: LocaleMessages = jaCatalog;

/**
 * 语言 → 文案表。`Record<UiLocale, …>` 要求每个声明的语言都有一张表：往 `UI_LOCALES`
 * 加语言而忘了建表，这里直接编译失败。
 */
export const messagesByLocale: Readonly<Record<UiLocale, MessageTable>> = {
  [SOURCE_LOCALE]: zhMessages,
  "en-US": enMessages,
  "ja-JP": jaMessages,
};

/**
 * 单层 `{name}` 替换；缺失参数保留占位，插入值不再二次扫描（与 Rust catalog 一致）。
 * `resolve` 可以把参数值换成另一段已渲染文本（嵌套文案，见 `renderMessage`）。
 */
export function interpolateMessage(
  template: string,
  params?: Record<string, string>,
  resolve?: (value: string) => string,
): string {
  if (!params || Object.keys(params).length === 0) return template;
  let output = "";
  let rest = template;
  for (;;) {
    const start = rest.indexOf("{");
    if (start === -1) break;
    output += rest.slice(0, start);
    const after = rest.slice(start + 1);
    const end = after.indexOf("}");
    if (end === -1) {
      output += rest.slice(start);
      return output;
    }
    const name = after.slice(0, end);
    if (Object.prototype.hasOwnProperty.call(params, name)) {
      const value = params[name];
      output += resolve ? resolve(value) : value;
    } else {
      output += `{${name}}`;
    }
    rest = after.slice(end + 1);
  }
  return output + rest;
}

const missingWarnings = new Set<string>();

/** 开发模式对缺失 key 只告警一次；生产构建不输出。 */
export function warnMissingMessage(key: string, locale: UiLocale): void {
  const marker = `${locale}:${key}`;
  if (missingWarnings.has(marker)) return;
  missingWarnings.add(marker);
  if (import.meta.env?.DEV) {
    console.warn(`[i18n] missing message key: ${key} (${locale})`);
  }
}

/** 仅供测试复位缺失告警去重集合。 */
export function resetMissingMessageWarningsForTests(): void {
  missingWarnings.clear();
}
