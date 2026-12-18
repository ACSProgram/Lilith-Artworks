import { afterEach, beforeEach } from "vitest";
import {
  resetI18nForTests,
  resetMissingMessageWarningsForTests,
  setPreference,
  SOURCE_LOCALE,
} from "./shared/i18n";

// 测试默认固定源语言界面；需要其它语言的用例自行调用 setPreference(<locale>)。
beforeEach(() => {
  resetI18nForTests();
  resetMissingMessageWarningsForTests();
  setPreference(SOURCE_LOCALE);
});

afterEach(() => {
  resetI18nForTests();
});