import { useSyncExternalStore } from "react";
import type { UiLocale } from "./messages";

/**
 * 界面语言偏好。`system` 的解析结果是 Rust 下发的 `resolvedLocale`，
 * 前端不读取 `navigator.language`，也不自行解析 `system`。
 */
export type LocalePreference = "system" | "zh-CN" | "en-US";

export interface I18nSnapshot {
  preference: LocalePreference;
  locale: UiLocale;
}

const INITIAL_STATE: I18nSnapshot = { preference: "system", locale: "zh-CN" };

let state: I18nSnapshot = INITIAL_STATE;
const listeners = new Set<() => void>();

function applyDocumentLocale(locale: UiLocale): void {
  if (typeof document !== "undefined" && document.documentElement) {
    document.documentElement.lang = locale;
  }
}

function normalizePreference(language: string): LocalePreference {
  return language === "zh-CN" || language === "en-US" ? language : "system";
}

function normalizeLocale(locale: string): UiLocale {
  return locale === "en-US" ? "en-US" : "zh-CN";
}

function setState(next: I18nSnapshot): void {
  if (next.preference === state.preference && next.locale === state.locale) return;
  state = next;
  applyDocumentLocale(state.locale);
  for (const listener of [...listeners]) listener();
}

/** 设置快照到达时同步：`language` 是保存的偏好，`resolvedLocale` 是 Rust 唯一的解析结果。 */
export function applySettings(language: string, resolvedLocale: string): void {
  setState({
    preference: normalizePreference(language),
    locale: normalizeLocale(resolvedLocale),
  });
}

/** 测试与需要固定语言的场景直接固定界面语言；不接受 `system`。 */
export function setPreference(preference: "zh-CN" | "en-US"): void {
  setState({ preference, locale: preference });
}

export function getLocale(): UiLocale {
  return state.locale;
}

export function getPreference(): LocalePreference {
  return state.preference;
}

/** `useSyncExternalStore` 要求快照引用稳定：引用不变时返回同一对象。 */
export function getI18nSnapshot(): I18nSnapshot {
  return state;
}

export function subscribeI18n(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useLocale(): UiLocale {
  return useSyncExternalStore(subscribeI18n, getLocale, getLocale);
}

/** 测试复位：回到启动初始状态（偏好 system、语言 zh-CN），与其它语言变更一样通知订阅者。 */
export function resetI18nForTests(): void {
  setState(INITIAL_STATE);
}