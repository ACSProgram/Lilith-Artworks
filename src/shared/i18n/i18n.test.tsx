import { act, render, renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import renderVectors from "../../../locales/render-vectors.json";
import {
  applySettings,
  interpolateMessage,
  renderMessage,
  resetI18nForTests,
  sameUiText,
  setPreference,
  T,
  translateUiText,
  useLocale,
  useT,
  formatDate,
  formatDateTime,
  formatNumber,
  formatTime,
  subscribeI18n,
  type MessageTable,
} from "../i18n";
import { errorMessage } from "../errors";
import { getLocale, getPreference } from "../i18n/store";
import { enMessages, zhMessages } from "../i18n/messages";

const vectorZh: MessageTable = renderVectors.locales["zh-CN"];
const vectorEn: MessageTable = renderVectors.locales["en-US"];

function renderVector(caseItem: (typeof renderVectors.cases)[number]): string {
  return renderMessage(
    vectorZh,
    vectorEn,
    caseItem.locale as "zh-CN" | "en-US",
    caseItem.key,
    caseItem.params as Record<string, string>,
  );
}

describe("frontend i18n runtime", () => {
  it("renders every shared render vector exactly like the Rust catalog", () => {
    for (const item of renderVectors.cases) {
      expect(renderVector(item), `${item.locale} ${item.key}`).toBe(item.expected);
    }
  });

  it("stringifies numeric params before interpolation", () => {
    expect(
      renderMessage(vectorZh, vectorEn, "en-US", "errors.vector.count", { count: 1 }),
    ).toBe("1 artwork");
    expect(
      renderMessage(vectorZh, vectorEn, "en-US", "errors.vector.count", { count: 4 }),
    ).toBe("4 artworks");
    expect(interpolateMessage("{count} 项", { count: "3" })).toBe("3 项");
    expect(interpolateMessage("你好，{name}", { name: "{other}" })).toBe("你好，{other}");
    expect(interpolateMessage("你好，{name}", {})).toBe("你好，{name}");
  });

  it("formats dates and times with locale-aware defaults", () => {
    const ms = new Date(2026, 11, 18, 18, 3, 7).getTime();
    const dateTime = formatDateTime(ms, "zh-CN");
    expect(dateTime).toContain("2026");
    expect(dateTime).toMatch(/18:03/);
    expect(formatDate(ms, "zh-CN")).toContain("2026");
    expect(formatDate(ms, "zh-CN")).not.toMatch(/18:03/);
    expect(formatTime(ms, "zh-CN")).toMatch(/18:03:07/);
    expect(formatNumber(1234567, "zh-CN")).toBe("1,234,567");
    expect(formatDateTime(ms, "zh-CN")).toBe(dateTime);
  });

  it("translates both catalogs and falls back to the key when the key is missing", () => {
    expect(renderMessage(zhMessages, enMessages, "zh-CN", "errors.common.unknown")).toBe(
      "发生了未知错误",
    );
    expect(renderMessage(zhMessages, enMessages, "en-US", "errors.common.unknown")).toBe(
      "An unknown error occurred",
    );
    expect(renderMessage(zhMessages, enMessages, "zh-CN", "missing.key")).toBe("missing.key");
  });

  it("translateUiText follows the current store locale and keeps legacy strings", () => {
    expect(translateUiText("旧文本")).toBe("旧文本");
    expect(translateUiText(null)).toBe("");
    expect(translateUiText(undefined)).toBe("");
    expect(
      translateUiText({
        key: "errors.cleanup.remove-managed-entry",
        params: { path: "x", error: "y" },
      }),
    ).toBe("无法删除 x：y");
    expect(translateUiText({ key: "progress.backup.copying-files" })).toBe("正在复制仓库文件");
    expect(translateUiText({ key: "missing.key" })).toBe("missing.key");
    expect(translateUiText({ key: "missing.key" }, "zh-CN", "兜底")).toBe("兜底");
    act(() => setPreference("en-US"));
    expect(translateUiText({ key: "progress.backup.copying-files" })).toBe(
      "Copying repository files",
    );
  });

  it("sameUiText compares keyed values by value regardless of param order", () => {
    expect(sameUiText(null, null)).toBe(true);
    expect(sameUiText(null, "旧文本")).toBe(false);
    expect(sameUiText("旧文本", "旧文本")).toBe(true);
    expect(
      sameUiText(
        { key: "k", params: { a: "1", b: "2" } },
        { key: "k", params: { b: "2", a: "1" } },
      ),
    ).toBe(true);
    expect(sameUiText({ key: "k" }, { key: "k", params: {} })).toBe(true);
    expect(sameUiText({ key: "k" }, { key: "k", params: { a: "1" } })).toBe(false);
    expect(sameUiText({ key: "k" }, "k")).toBe(false);
    expect(sameUiText({ key: "a" }, { key: "b" })).toBe(false);
  });
});

describe("i18n store", () => {
  it("starts on zh-CN and updates document lang when the preference changes", () => {
    resetI18nForTests();
    expect(getPreference()).toBe("system");
    expect(getLocale()).toBe("zh-CN");
    act(() => setPreference("en-US"));
    expect(getPreference()).toBe("en-US");
    expect(getLocale()).toBe("en-US");
    expect(document.documentElement.lang).toBe("en-US");
    act(() => setPreference("en-US"));
    let notified = 0;
    const unsubscribe = subscribeI18n(() => {
      notified += 1;
    });
    act(() => resetI18nForTests());
    unsubscribe();
    expect(notified).toBe(1);
    expect(getPreference()).toBe("system");
    expect(getLocale()).toBe("zh-CN");
    expect(document.documentElement.lang).toBe("zh-CN");
  });

  it("applySettings follows the Rust-resolved locale and normalizes unknown values", () => {
    resetI18nForTests();
    act(() => applySettings("system", "en-US"));
    expect(getPreference()).toBe("system");
    expect(getLocale()).toBe("en-US");
    expect(document.documentElement.lang).toBe("en-US");
    act(() => applySettings("zh-CN", "zh-CN"));
    expect(getPreference()).toBe("zh-CN");
    expect(getLocale()).toBe("zh-CN");
    act(() => applySettings("unsupported", "unsupported"));
    expect(getPreference()).toBe("system");
    expect(getLocale()).toBe("zh-CN");
  });

  it("useT and useLocale re-render when the locale changes", () => {
    const { result } = renderHook(() => ({ locale: useLocale(), t: useT() }));
    expect(result.current.locale).toBe("zh-CN");
    expect(result.current.t("errors.common.unknown")).toBe("发生了未知错误");
    act(() => setPreference("en-US"));
    expect(result.current.locale).toBe("en-US");
    const nextIdentity = result.current.t;
    act(() => setPreference("zh-CN"));
    expect(result.current.locale).toBe("zh-CN");
    expect(nextIdentity).not.toBe(result.current.t);
  });

  it("T renders params and embedded slots in one sentence", () => {
    const view = render(
      <T
        id="errors.cleanup.remove-managed-entry"
        params={{ path: "a/b.txt" }}
        slots={{ error: <strong>denied</strong> }}
      />,
    );
    expect(view.container.textContent).toBe("无法删除 a/b.txt：denied");
    expect(view.container.querySelector("strong")?.textContent).toBe("denied");
  });

  it("errorMessage prefers structured text, falls back to message and the catalog", () => {
    const structured = Object.assign(new Error("后端中文"), {
      text: { key: "errors.common.unknown" },
    });
    expect(errorMessage(structured)).toBe("发生了未知错误");
    expect(errorMessage(new Error("普通错误"))).toBe("普通错误");
    expect(errorMessage({ message: "对象消息" })).toBe("对象消息");
    expect(errorMessage(undefined)).toBe("发生了未知错误");
    expect(errorMessage({ text: { key: "progress.backup.preparing" } })).toBe("正在准备备份");
    const unknownStructured = Object.assign(new Error("命令中文兜底"), {
      text: { key: "missing.key" },
    });
    expect(errorMessage(unknownStructured)).toBe("命令中文兜底");
    expect(
      errorMessage({ message: "对象中文兜底", text: { key: "missing.key" } }),
    ).toBe("对象中文兜底");
  });
});