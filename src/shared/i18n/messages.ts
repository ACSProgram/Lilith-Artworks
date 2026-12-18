/**
 * 前端最小文案表：直接读取仓库 `locales/zh-CN/*.json`（与 Rust 内嵌同一批文件），
 * 不引入新依赖。阶段三再补完整语言运行时与英文表。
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

export type UiLocale = "zh-CN" | "en-US";

const zhMessages: Record<string, string> = {
  ...common,
  ...app,
  ...settings,
  ...library,
  ...history,
  ...authenticity,
  ...pinBoard,
  ...errors,
  ...progress,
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

/**
 * 按语言查表并渲染；当前只有 zh-CN 表，缺失 key 回退为 key 本身。
 * 复数规则与 Rust 一致：仅 en-US 且存在 `_one`/`_other` 变体时，按 count === "1" 选择。
 */
export function getMessage(
  key: string,
  locale: UiLocale = "zh-CN",
  params?: Record<string, string>,
): string {
  let template: string | undefined;
  if (locale === "en-US") {
    const one = zhMessages[`${key}_one`];
    const other = zhMessages[`${key}_other`];
    if (one !== undefined || other !== undefined) {
      template = (params?.count === "1" ? one : other) ?? zhMessages[key];
    }
  }
  template ??= zhMessages[key] ?? key;
  return interpolateMessage(template, params);
}
