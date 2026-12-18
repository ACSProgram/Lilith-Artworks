import { afterEach, beforeEach } from "vitest";
import { resetI18nForTests, resetMissingMessageWarningsForTests, setPreference } from "./shared/i18n";

// 测试默认固定中文界面；需要英文的用例自行调用 setPreference("en-US")。
beforeEach(() => {
  resetI18nForTests();
  resetMissingMessageWarningsForTests();
  setPreference("zh-CN");
});

afterEach(() => {
  resetI18nForTests();
});