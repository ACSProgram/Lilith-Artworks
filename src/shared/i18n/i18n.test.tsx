import { act, render, renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import renderVectors from "../../../locales/render-vectors.json";
import {
  applySettings,
  interpolateMessage,
  messageCatalog,
  productionCatalog,
  renderMessage,
  resetI18nForTests,
  resetUnknownLocaleWarningsForTests,
  sameUiText,
  setPreference,
  SOURCE_LOCALE,
  T,
  translate,
  translateUiText,
  UI_LOCALES,
  useLocale,
  useT,
  formatDate,
  formatDateTime,
  formatNumber,
  formatTime,
  subscribeI18n,
  type MessageKey,
  type MessageTable,
  type UiLocale,
} from "../i18n";
import { errorMessage } from "../errors";
import { getLocale, getPreference } from "../i18n/store";

const vectorTables = renderVectors.locales as unknown as Record<string, MessageTable>;
const vectorSource: MessageTable = vectorTables[SOURCE_LOCALE];

function renderVector(caseItem: (typeof renderVectors.cases)[number]): string {
  const locale = caseItem.locale as UiLocale;
  if (!(UI_LOCALES as readonly string[]).includes(locale)) {
    throw new Error(`向量语言 ${locale} 不在 UI_LOCALES 内`);
  }
  const current = vectorTables[locale];
  if (!current) throw new Error(`render-vectors.json 缺少 ${locale} 表`);
  return renderMessage(
    messageCatalog(locale, current, vectorSource),
    caseItem.key,
    caseItem.params as Record<string, string>,
  );
}

describe("frontend i18n runtime", () => {
  it("declares one message table per supported locale, source first", () => {
    expect(UI_LOCALES[0]).toBe(SOURCE_LOCALE);
    expect(new Set(UI_LOCALES).size).toBe(UI_LOCALES.length);
    for (const locale of UI_LOCALES) {
      expect(Object.keys(productionCatalog(locale).current).length, locale).toBeGreaterThan(0);
      // 兜底表始终是源语言，且只有声明了复数的语言才允许走 `_one`/`_other`。
      expect(productionCatalog(locale).source).toBe(productionCatalog(SOURCE_LOCALE).current);
    }
  });

  it("renders every target locale with its own text instead of the source fallback", () => {
    // 静默回落守门：新增语言但表没落地时，这里先于界面发现「渲染结果仍是源语言」。
    const probes = [
      "errors.common.unknown",
      "app.tray.quit",
      "settings.general.language",
      "library.trash.title",
      "history.header.title",
      "common.action.confirm",
    ] as const;
    for (const locale of UI_LOCALES) {
      if (locale === SOURCE_LOCALE) continue;
      const catalog = productionCatalog(locale);
      for (const key of probes) {
        expect(catalog.current[key], `${locale} ${key}`).toBeTruthy();
        expect(
          renderMessage(catalog, key),
          `${locale} 的 ${key} 与源语言相同，疑似未翻译或回落`,
        ).not.toBe(renderMessage(productionCatalog(SOURCE_LOCALE), key));
      }
    }
  });

  it("renders every shared render vector exactly like the Rust catalog", () => {
    for (const item of renderVectors.cases) {
      expect(renderVector(item), `${item.locale} ${item.key}`).toBe(item.expected);
    }
  });

  it("stringifies numeric params before interpolation", () => {
    expect(
      renderMessage(
        messageCatalog("en-US", vectorTables["en-US"], vectorSource),
        "errors.vector.count",
        { count: 1 },
      ),
    ).toBe("1 artwork");
    expect(
      renderMessage(
        messageCatalog("en-US", vectorTables["en-US"], vectorSource),
        "errors.vector.count",
        { count: 4 },
      ),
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

  it("translates every catalog and keeps the key in the pure renderer when a key is missing", () => {
    expect(renderMessage(productionCatalog(SOURCE_LOCALE), "errors.common.unknown")).toBe(
      "发生了未知错误",
    );
    expect(renderMessage(productionCatalog("en-US"), "errors.common.unknown")).toBe(
      "An unknown error occurred",
    );
    expect(renderMessage(productionCatalog(SOURCE_LOCALE), "missing.key")).toBe("missing.key");
    expect(renderMessage(productionCatalog("en-US"), "missing.key")).toBe("missing.key");
  });

  it("falls back to the safe unknown placeholder from production entry points", () => {
    const missing = "missing.key" as MessageKey;
    expect(translate(SOURCE_LOCALE, missing)).toBe("发生了未知错误");
    expect(translate("en-US", missing)).toBe("An unknown error occurred");
    expect(translateUiText({ key: "missing.key" }, "en-US")).toBe("An unknown error occurred");
    expect(translateUiText({ key: "missing.key" }, "zh-CN", "兜底")).toBe("兜底");
    // 嵌套参数里的未知 key 仍按共享渲染向量的约定保留 key 本身。
    expect(translateUiText({
      key: "errors.authenticity.error.other",
      params: { detail: 'i18n:v1:{"key":"errors.missing.nested"}' },
    }, "en-US")).toBe("Background task failed: errors.missing.nested");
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
    expect(translateUiText({ key: "missing.key" })).toBe("发生了未知错误");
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
    resetUnknownLocaleWarningsForTests();
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    act(() => applySettings("system", "en-US"));
    expect(getPreference()).toBe("system");
    expect(getLocale()).toBe("en-US");
    expect(document.documentElement.lang).toBe("en-US");
    act(() => applySettings("zh-CN", "zh-CN"));
    expect(getPreference()).toBe("zh-CN");
    expect(getLocale()).toBe("zh-CN");
    // 未登记为界面语言的标签：回落源语言，但不能毫无信号——同一个标签只告警一次。
    // 探针标签刻意选葡语；真加这门语言时下面的断言会失败，提醒换标签而不是静默失效。
    const unrecorded = "pt-BR";
    expect((UI_LOCALES as readonly string[]).includes(unrecorded)).toBe(false);
    act(() => applySettings(unrecorded, unrecorded));
    expect(getPreference()).toBe("system");
    expect(getLocale()).toBe(SOURCE_LOCALE);
    act(() => applySettings(unrecorded, unrecorded));
    expect(warn).toHaveBeenCalledTimes(1);
    warn.mockRestore();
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