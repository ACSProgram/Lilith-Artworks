import { describe, expect, it } from "vitest";
import { getMessage, interpolateMessage } from "./messages";
import { sameUiText, translateUiText } from "./uiText";

describe("minimal frontend i18n", () => {
  it("renders zh-CN messages and falls back to key when missing", () => {
    expect(getMessage("errors.common.unknown")).toBe("发生了未知错误");
    expect(getMessage("errors.common.unknown", "en-US")).toBe("发生了未知错误");
    expect(getMessage("errors.missing.key")).toBe("errors.missing.key");
  });

  it("substitutes params once and keeps missing placeholders", () => {
    expect(interpolateMessage("你好，{name}", { name: "{other}" })).toBe("你好，{other}");
    expect(interpolateMessage("你好，{name}", {})).toBe("你好，{name}");
    expect(
      getMessage("errors.cleanup.remove-managed-entry", "zh-CN", {
        path: "a/b.txt",
        error: "denied",
      }),
    ).toBe("无法删除 a/b.txt：denied");
  });

  it("translateUiText keeps legacy strings and translates keyed objects", () => {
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
