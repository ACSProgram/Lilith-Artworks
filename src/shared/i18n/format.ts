import type { UiLocale } from "./messages";

const DEFAULT_DATE_OPTIONS: Intl.DateTimeFormatOptions = { dateStyle: "short" };
const DEFAULT_TIME_OPTIONS: Intl.DateTimeFormatOptions = { timeStyle: "medium" };
const DEFAULT_DATE_TIME_OPTIONS: Intl.DateTimeFormatOptions = {
  dateStyle: "short",
  timeStyle: "medium",
};

const dateTimeFormatters = new Map<string, Intl.DateTimeFormat>();
const numberFormatters = new Map<string, Intl.NumberFormat>();

function dateTimeFormatter(locale: UiLocale, options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const cacheKey = `${locale}:${JSON.stringify(options)}`;
  let formatter = dateTimeFormatters.get(cacheKey);
  if (!formatter) {
    formatter = new Intl.DateTimeFormat(locale, options);
    dateTimeFormatters.set(cacheKey, formatter);
  }
  return formatter;
}

function numberFormatter(locale: UiLocale, options?: Intl.NumberFormatOptions): Intl.NumberFormat {
  const cacheKey = `${locale}:${JSON.stringify(options ?? {})}`;
  let formatter = numberFormatters.get(cacheKey);
  if (!formatter) {
    formatter = new Intl.NumberFormat(locale, options);
    numberFormatters.set(cacheKey, formatter);
  }
  return formatter;
}

/** 界面日期时间格式化：取代依赖运行环境的 `toLocaleString()` 与写死的 `"zh-CN"`。 */
export function formatDateTime(
  ms: number,
  locale: UiLocale,
  options: Intl.DateTimeFormatOptions = DEFAULT_DATE_TIME_OPTIONS,
): string {
  return dateTimeFormatter(locale, options).format(ms);
}

export function formatDate(
  ms: number,
  locale: UiLocale,
  options: Intl.DateTimeFormatOptions = DEFAULT_DATE_OPTIONS,
): string {
  return dateTimeFormatter(locale, options).format(ms);
}

export function formatTime(
  ms: number,
  locale: UiLocale,
  options: Intl.DateTimeFormatOptions = DEFAULT_TIME_OPTIONS,
): string {
  return dateTimeFormatter(locale, options).format(ms);
}

export function formatNumber(
  value: number,
  locale: UiLocale,
  options?: Intl.NumberFormatOptions,
): string {
  return numberFormatter(locale, options).format(value);
}
