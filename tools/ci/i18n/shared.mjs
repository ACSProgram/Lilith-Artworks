// 文案表与通道守门共用常量：语言登记、目录、文案文件清单与扫描工具。
// 入口与用法见 tools/ci/check-i18n.mjs；各规则模块位于本目录：
//   catalogs.mjs      语言清单一致、文案表完整性、命名/占位符规则、未使用 key 报表
//   style.mjs         zh-CN 源语言风格规则
//   rust-scan.mjs     Rust 错误构造点、进度/报告通道与测试项剥离
//   frontend-scan.mjs 前端 AST 中文/内联英文扫描与 key 字面量引用计数
//   audit.mjs         搬运逐字审计（--migration-audit）
//   self-test.mjs     守门脚本自身的正反用例

import path from "node:path";
import fs from "node:fs";
import { fileURLToPath } from "node:url";

export const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
export const localeDirectory = path.join(root, "locales");
export const rustSourceDirectory = path.join(root, "src-tauri", "src");
export const frontendSourceDirectory = path.join(root, "src");
export const frontendMessagesFile = path.join(frontendSourceDirectory, "shared", "i18n", "messages.ts");
export const rustLocaleModuleFile = path.join(rustSourceDirectory, "i18n", "mod.rs");

/**
 * 受支持语言的唯一清单：首位必须是源语言。新增语言时改这里，并同步
 * `src-tauri/src/i18n/mod.rs` 的 `Locale` 与前端 `UI_LOCALES`——三者不一致会在这里失败，
 * 而不是让新语言在 CI 里完全不被检查。
 */
export const LANGUAGES = ["zh-CN", "en-US", "ja-JP"];
export const SOURCE_LANGUAGE = LANGUAGES[0];
export const TARGET_LANGUAGES = LANGUAGES.slice(1);
/** 只有这些语言写 `<key>_one` / `<key>_other`；其余语言只用基础 key。 */
export const PLURAL_LANGUAGES = new Set(["en-US"]);

export const catalogFiles = [
  "common",
  "app",
  "settings",
  "library",
  "history",
  "authenticity",
  "pin-board",
  "errors",
  "progress",
];

// 不设整文件豁免：测试文件与 #[cfg(test)] 项统一剔除，其余生产源码（包括无头入口）
// 一律按同一套错误通道规则扫描。开发者入口确需临时保留的旧文案仍应包装成 typed
// 错误，而不是整文件跳过扫描。

// 目前没有需要整文件或函数放宽的例外；保留机制供确需说明理由的个案使用。
export const RUST_FUNCTION_EXEMPTIONS = [];

// 前端生产源码里允许保留中文的少量文件级例外，只登记非界面文案并写明理由。
export const FRONTEND_FILE_EXEMPTIONS = new Map([
  ["src/shared/diagnostics.ts", "诊断日志正文与时间戳保持中文，不随界面语言展示"],
  ["src/app/repositoryTestSupport.ts", "旧版仓库测试夹具的英文样例标题，不进入应用界面"],
  ["src/modules/authenticity/testSupport.tsx", "识别页测试夹具的英文样例标题，不进入应用界面"],
  ["src/modules/pin-board/rendererGpu.ts", "WGSL 着色器源码字符串，中文仅出现在着色器注释中，不展示给用户"],
]);

export const RUST_STRING_CLASSIFIERS = /\.(?:contains|starts_with|ends_with|trim_start_matches)\s*\(\s*"[^"]*[\u4e00-\u9fff]/;
export const RUST_CHINESE_EQUALITY = /(?:==|!=)\s*"[^"\n]*[\u4e00-\u9fff]|"[^"\n]*[\u4e00-\u9fff][^"\n]*"\s*(?:==|!=)/;
export const RUST_LEGACY_IDENTIFIERS = /\b(?:classify_legacy|from_legacy)\b/;
export const CJK = /[\u3000-\u303f\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\uff00-\uffef]/;
export const RUST_PROGRESS_CALL =
  /\b(?:report_progress|report_runtime_progress|report_progress_untracked|emit_progress|progress)\s*\(/g;
export const RUST_STAGE_CALL = /\b(?:stage|auth_checkpoint|projection_checkpoint)\s*\(/g;
// 阶段二规则按完整源码（去掉行注释后）匹配：字段与相等判断允许跨行构造，不能只看单行。
export const RUST_STAGE_TWO_FIELDS =
  /\b(?:reason|detail|last_error|verify_error|cleanup_error|unavailable_reason|migration_failed_reason|progress_label|notes)\b\s*[:=][^;{}]*?"[^"\n]*[\u4e00-\u9fff]/g;
export const RUST_STAGE_TWO_SELF_CHECK = /\bself_check\b[^;{}]*?"(?:passed|failed:)/g;
export const RUST_STRING_PUSH = /\.push\s*\(\s*(?:format!\s*\(\s*)?"[^"\n]*[\u4e00-\u9fff]/g;
export const RUST_CHINESE_EQUALITY_GLOBAL = new RegExp(
  `${RUST_CHINESE_EQUALITY.source}`,
  "g",
);
export const CHINESE_STRING_LITERAL = new RegExp(`"[^"\\n]*${CJK.source}[^"\\n]*"`);

export class I18nCheckError extends Error {}

export function fail(message) {
  throw new I18nCheckError(message);
}

export function toPosix(value) {
  return value.split(path.sep).join("/");
}

export function isTestFile(relative) {
  return (
    /(^|\/)tests?\.rs$/.test(relative) ||
    /(^|\/)test_support\.rs$/.test(relative) ||
    /(^|\/)fixtures\.rs$/.test(relative) ||
    /\.(test|spec)\.(ts|tsx)$/.test(relative)
  );
}

export function listFiles(directory, extensionPattern) {
  const result = [];
  if (!fs.existsSync(directory)) return result;
  const walk = (current) => {
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      const full = path.join(current, entry.name);
      if (entry.isDirectory()) {
        walk(full);
      } else if (extensionPattern.test(entry.name)) {
        result.push(full);
      }
    }
  };
  walk(directory);
  return result.sort();
}

export function normalizeText(text) {
  return text.replace(/\s+/g, " ").trim();
}

export function hasCjk(text) {
  return CJK.test(text);
}
let cachedTypescript = undefined;
export async function loadTypescript() {
  if (cachedTypescript !== undefined) return cachedTypescript;
  try {
    const module = await import("typescript");
    cachedTypescript = module.default ?? module;
  } catch {
    cachedTypescript = null;
  }
  return cachedTypescript;
}


