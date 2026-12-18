import { getLocale, translate, translateUiText, type UiText } from "./i18n/index";

/**
 * 把未知错误转成当前界面语言的展示文本：命令错误优先翻译结构化 `text`，
 * 没有时回退后端中文 `message`；最终兜底走文案表的 `errors.common.unknown`。
 */
export function errorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) {
    const text = (error as Error & { text?: UiText }).text;
    if (text != null) {
      const rendered = translateUiText(text, getLocale(), error.message);
      if (rendered) return rendered;
    }
    return error.message;
  }
  if (error && typeof error === "object") {
    const candidate = error as { message?: unknown; error?: unknown; reason?: unknown; text?: UiText };
    const fallback = [candidate.message, candidate.error, candidate.reason]
      .find((value) => typeof value === "string" && value.trim()) as string | undefined;
    if (candidate.text != null) {
      const rendered = translateUiText(candidate.text, getLocale(), fallback);
      if (rendered) return rendered;
    }
    if (fallback !== undefined) return fallback;
  }
  return translate(getLocale(), "errors.common.unknown");
}
