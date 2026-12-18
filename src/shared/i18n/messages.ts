/**
 * 前端文案表：直接读取仓库 `locales/{zh-CN,en-US}/*.json`（与 Rust 内嵌同一批文件），
 * 不引入新依赖。`zh-CN` 是源语言与最终兜底；`en-US` 在阶段三仍允许缺项。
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

export type UiLocale = "zh-CN" | "en-US";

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

/** 查表用的宽松视图：英文表允许缺项，复数变体 key 也不在 `MessageKey` 联合里。 */
export type MessageTable = Readonly<Record<string, string | undefined>>;

/** 阶段三英文表允许缺项；阶段四写齐后再收紧为 `Record<MessageKey, string>`。 */
export const enMessages: Readonly<Partial<Record<MessageKey, string>>> = {
  ...enCommon,
  ...enApp,
  ...enSettings,
  ...enLibrary,
  ...enHistory,
  ...enAuthenticity,
  ...enPinBoard,
  ...enErrors,
  ...enProgress,
};

/** 单层 `{name}` 替换；缺失参数保留占位，插入值不再二次扫描（与 Rust catalog 一致）。 */
export function interpolateMessage(
  template: string,
  params?: Record<string, string>,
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
      output += params[name];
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
