#!/usr/bin/env node
// 文案表与通道守门（阶段一至阶段四规则）。
// 用法：
//   node tools/ci/check-i18n.mjs
//   node tools/ci/check-i18n.mjs --self-test
//   node tools/ci/check-i18n.mjs --migration-audit <base-ref>
//
// 规则随阶段启用：阶段一的 JSON 完整性、占位符一致、keys.rs 新鲜度、
// Rust 错误通道扫描，阶段二的进度回调/无头 marker/报告与持久化构造点扫描，
// 阶段三的前端 AST 中文扫描与前端 key 引用计数、搬运逐字审计与未使用 key 报表，
// 阶段四的中英一一对应（含复数族）与复数键命名。

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const localeDirectory = path.join(root, "locales");
const rustSourceDirectory = path.join(root, "src-tauri", "src");
const frontendSourceDirectory = path.join(root, "src");
const frontendMessagesFile = path.join(frontendSourceDirectory, "shared", "i18n", "messages.ts");
const rustLocaleModuleFile = path.join(rustSourceDirectory, "i18n", "mod.rs");

/**
 * 受支持语言的唯一清单：首位必须是源语言。新增语言时改这里，并同步
 * `src-tauri/src/i18n/mod.rs` 的 `Locale` 与前端 `UI_LOCALES`——三者不一致会在这里失败，
 * 而不是让新语言在 CI 里完全不被检查。
 */
const LANGUAGES = ["zh-CN", "en-US", "ja-JP"];
const SOURCE_LANGUAGE = LANGUAGES[0];
const TARGET_LANGUAGES = LANGUAGES.slice(1);
/** 只有这些语言写 `<key>_one` / `<key>_other`；其余语言只用基础 key。 */
const PLURAL_LANGUAGES = new Set(["en-US"]);

const catalogFiles = [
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
const RUST_FUNCTION_EXEMPTIONS = [];

// 前端生产源码里允许保留中文的少量文件级例外，只登记非界面文案并写明理由。
const FRONTEND_FILE_EXEMPTIONS = new Map([
  ["src/shared/diagnostics.ts", "诊断日志正文与时间戳保持中文，不随界面语言展示"],
  ["src/modules/pin-board/rendererGpu.ts", "WGSL 着色器源码字符串，中文仅出现在着色器注释中，不展示给用户"],
]);

const RUST_STRING_CLASSIFIERS = /\.(?:contains|starts_with|ends_with|trim_start_matches)\s*\(\s*"[^"]*[\u4e00-\u9fff]/;
const RUST_CHINESE_EQUALITY = /(?:==|!=)\s*"[^"\n]*[\u4e00-\u9fff]|"[^"\n]*[\u4e00-\u9fff][^"\n]*"\s*(?:==|!=)/;
const RUST_LEGACY_IDENTIFIERS = /\b(?:classify_legacy|from_legacy)\b/;
const CJK = /[\u3000-\u303f\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\uff00-\uffef]/;
const RUST_PROGRESS_CALL =
  /\b(?:report_progress|report_runtime_progress|report_progress_untracked|emit_progress|progress)\s*\(/g;
const RUST_STAGE_CALL = /\b(?:stage|auth_checkpoint|projection_checkpoint)\s*\(/g;
// 阶段二规则按完整源码（去掉行注释后）匹配：字段与相等判断允许跨行构造，不能只看单行。
const RUST_STAGE_TWO_FIELDS =
  /\b(?:reason|detail|last_error|verify_error|cleanup_error|unavailable_reason|migration_failed_reason|progress_label|notes)\b\s*[:=][^;{}]*?"[^"\n]*[\u4e00-\u9fff]/g;
const RUST_STAGE_TWO_SELF_CHECK = /\bself_check\b[^;{}]*?"(?:passed|failed:)/g;
const RUST_STRING_PUSH = /\.push\s*\(\s*(?:format!\s*\(\s*)?"[^"\n]*[\u4e00-\u9fff]/g;
const RUST_CHINESE_EQUALITY_GLOBAL = new RegExp(
  `${RUST_CHINESE_EQUALITY.source}`,
  "g",
);
const CHINESE_STRING_LITERAL = new RegExp(`"[^"\\n]*${CJK.source}[^"\\n]*"`);

class I18nCheckError extends Error {}

function fail(message) {
  throw new I18nCheckError(message);
}

function toPosix(value) {
  return value.split(path.sep).join("/");
}

function isTestFile(relative) {
  return (
    /(^|\/)tests?\.rs$/.test(relative) ||
    /(^|\/)test_support\.rs$/.test(relative) ||
    /(^|\/)fixtures\.rs$/.test(relative) ||
    /\.(test|spec)\.(ts|tsx)$/.test(relative)
  );
}

function listFiles(directory, extensionPattern) {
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

function normalizeText(text) {
  return text.replace(/\s+/g, " ").trim();
}

function hasCjk(text) {
  return CJK.test(text);
}

// ---------------------------------------------------------------------------
// JSON 完整性
// ---------------------------------------------------------------------------

function findDuplicateKeys(rawText) {
  const duplicates = [];
  const seen = new Set();
  let index = 0;
  let depth = 0;
  const length = rawText.length;
  const skipWhitespace = () => {
    while (index < length && /\s/.test(rawText[index])) index += 1;
  };
  const readString = () => {
    const start = index;
    index += 1;
    while (index < length) {
      const char = rawText[index];
      if (char === "\\") {
        index += 2;
      } else if (char === '"') {
        index += 1;
        return JSON.parse(rawText.slice(start, index));
      } else {
        index += 1;
      }
    }
    fail("JSON 字符串未闭合");
  };
  while (index < length) {
    skipWhitespace();
    if (index >= length) break;
    const char = rawText[index];
    if (char === '"') {
      const token = readString();
      const saved = index;
      skipWhitespace();
      const isKey = depth === 1 && rawText[index] === ":";
      if (isKey) {
        if (seen.has(token)) duplicates.push(token);
        seen.add(token);
      }
      index = saved;
      continue;
    }
    if (char === "{") depth += 1;
    else if (char === "}") depth -= 1;
    index += 1;
  }
  return duplicates;
}

// 英文需要单复数区分时，在 en-US 用 `_one` / `_other` 变体表达；zh-CN 只写基础
// key。命名检查先剥掉这个后缀，再按普通 key 段校验。
const PLURAL_SUFFIX = /_(one|other)$/;

function keyFormatError(key, stem, language = null) {
  const segments = key.split(".");
  if (segments.length < 2) return `key 缺少点分路径：${key}`;
  if (segments[0] !== stem) return `key 顶层段 ${segments[0]} 与文件名 ${stem} 不一致：${key}`;
  const lastIndex = segments.length - 1;
  for (let index = 1; index < segments.length; index += 1) {
    let segment = segments[index];
    if (index === lastIndex && PLURAL_SUFFIX.test(segment)) {
      if (!PLURAL_LANGUAGES.has(language)) {
        return `复数变体只允许写在 ${[...PLURAL_LANGUAGES].join("/")}：${key}`;
      }
      segment = segment.replace(PLURAL_SUFFIX, "");
    }
    if (!/^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/.test(segment)) {
      return `key 段 ${segment} 不符合小写短横线命名：${key}`;
    }
  }
  return null;
}

function placeholdersOf(text) {
  const names = new Set();
  for (const match of text.matchAll(/\{([^{}]*)\}/g)) {
    const name = match[1];
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) {
      return { error: `占位符 {${name}} 不合法` };
    }
    names.add(name);
  }
  return { names };
}

function validateCatalogTable(language, stem, rawText) {
  const errors = [];
  const duplicates = findDuplicateKeys(rawText);
  for (const key of duplicates) errors.push(`${language}/${stem}.json: 重复 key ${key}`);
  let parsed;
  try {
    parsed = JSON.parse(rawText);
  } catch (error) {
    fail(`${language}/${stem}.json 不是合法 JSON：${error.message}`);
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    fail(`${language}/${stem}.json 顶层必须是对象`);
  }
  for (const [key, value] of Object.entries(parsed)) {
    const formatError = keyFormatError(key, stem, language);
    if (formatError) errors.push(`${language}/${stem}.json: ${formatError}`);
    if (typeof value !== "string") {
      errors.push(`${language}/${stem}.json: ${key} 的值必须是字符串`);
      continue;
    }
    if (!value.trim()) errors.push(`${language}/${stem}.json: ${key} 不允许空值`);
    const placeholders = placeholdersOf(value);
    if (placeholders.error) errors.push(`${language}/${stem}.json: ${key} ${placeholders.error}`);
  }
  return { entries: parsed, errors };
}

function loadCatalog(language) {
  const entries = new Map();
  const errors = [];
  for (const stem of catalogFiles) {
    const file = path.join(localeDirectory, language, `${stem}.json`);
    if (!fs.existsSync(file)) {
      errors.push(`缺少文案表 ${language}/${stem}.json`);
      continue;
    }
    const result = validateCatalogTable(language, stem, fs.readFileSync(file, "utf8"));
    errors.push(...result.errors);
    for (const [key, value] of Object.entries(result.entries)) {
      if (entries.has(key)) errors.push(`${language}: key 重复 ${key}`);
      entries.set(key, value);
    }
  }
  return { entries, errors };
}

function baseKeyOf(key) {
  return PLURAL_SUFFIX.test(key) ? key.replace(PLURAL_SUFFIX, "") : key;
}

/**
 * 单个目标语言与源语言的对齐检查：源语言每条 key 都要有该语言的译文（基础 key 或成对
 * 复数变体），目标语言不得多出源语言没有的 key，占位符集合必须一致。
 * 逐语言调用，与语言数量无关。`source` / `catalog` 均为 `loadCatalog` 的返回结构。
 */
function checkCatalog(language, source, catalog) {
  const errors = [...source.errors, ...catalog.errors];
  const sourceEntries = source.entries;
  const reportedPluralBases = new Set();
  for (const key of catalog.entries.keys()) {
    if (!PLURAL_SUFFIX.test(key)) continue;
    const baseKey = baseKeyOf(key);
    if (reportedPluralBases.has(baseKey)) continue;
    if (!catalog.entries.has(`${baseKey}_one`) || !catalog.entries.has(`${baseKey}_other`)) {
      reportedPluralBases.add(baseKey);
      errors.push(`${language} 复数变体必须成对出现：${baseKey} 需要同时提供 _one 与 _other`);
    }
  }
  const targetBases = new Set([...catalog.entries.keys()].map(baseKeyOf));
  const untranslated = [...sourceEntries.keys()].filter((key) => !targetBases.has(key));
  if (untranslated.length) {
    const shown = untranslated.slice(0, 10).join(", ");
    errors.push(
      `${language} 缺少译文（${untranslated.length} 条）：${shown}${untranslated.length > 10 ? " …" : ""}`,
    );
  }
  for (const [key, value] of catalog.entries) {
    const baseKey = baseKeyOf(key);
    if (!sourceEntries.has(key) && !sourceEntries.has(baseKey)) {
      errors.push(`${language} 的 key 在 ${SOURCE_LANGUAGE} 不存在：${key}`);
      continue;
    }
    const sourceValue = sourceEntries.get(key) ?? sourceEntries.get(baseKey);
    const targetPlaceholders = placeholdersOf(value);
    const sourcePlaceholders = placeholdersOf(sourceValue);
    if (targetPlaceholders.error || sourcePlaceholders.error) continue;
    const targetSet = [...targetPlaceholders.names].sort().join(",");
    const sourceSet = [...sourcePlaceholders.names].sort().join(",");
    if (targetSet !== sourceSet) {
      errors.push(`占位符不一致：${key} ${SOURCE_LANGUAGE}=[${sourceSet}] ${language}=[${targetSet}]`);
    }
  }
  if (errors.length) fail(errors.join("\n"));
}

/**
 * 源语言（zh-CN）风格守门：术语主表的改写表与保留清单的机器可读副本。
 * 唯一口径来源是 `docs/guides/i18n-zh.md` 第二节与第六节，改这里必须同步改那份文档。
 * 规则只做子串与整词判定，不做语义判断；确属正确写法的个案按 key 登记放行。
 */
const ZH_BANNED_TERMS = new Map([
  ["载荷", "内容 / 数据"],
  ["孤儿", "未被引用"],
  ["投影", "索引记录"],
  ["租约", "维护占用"],
  ["闸门", "仓库正在写入"],
  ["屏障", "仓库正在写入"],
  ["一致性视图", "备份读取点"],
  ["结算", "保存画板改动"],
  ["固化", "锁定保留"],
  ["受控文件", "应用管理的文件"],
  ["受管条目", "应用管理的条目"],
  ["受管数据", "应用管理的数据"],
  ["参数无效：", "去掉前缀，确需归类时用「填写有误：」"],
  ["请报告该缺陷", "请把这段说明反馈给开发者"],
  ["设备命名空间", "系统设备路径"],
  ["资源预算", "处理上限"],
  ["重入", "改写成一个具体后果"],
  ["改接", "接回"],
  ["回读", "读出来"],
  ["已经", "已"],
  ["还没", "尚未 / 未（界面用书面语域，不写口语的「还没」）"],
  ["这个", "该 / 此（指示代词用书面写法）"],
  ["那个", "该 / 所涉"],
  ["关掉", "关闭"],
  ["咱们", "删掉主语，或用「应用」"],
  ["我们", "删掉主语，界面不用第一人称"],
  ["转到库内", "移入仓库"],
  ["其它", "其他"],
  ["作品库", "作品数据库（「作品库」只留给侧栏面板名）"],
  ["还原", "恢复（窗口按钮 `app.window.maximize-or-restore` 例外）"],
]);

/** 需要带上下文判定的写法：正确说法包含它时不算命中。 */
const ZH_BANNED_PATTERNS = [
  [/(?<![仓品作])库内/, "仓库内"],
  [/(?<![仓品作])库外/, "仓库外"],
  // 语域：界面取书面中性，不写口语的语气词与第二人称。
  [/[吧呢哦嘛呀啦](?=[。！？、；：」』）)]|$)/, "句末语气词，删掉"],
  [/[你您]/, "删掉第二人称，改成名词主语或无主句"],
];

/** 中文界面里允许原样出现的拉丁词：格式名、标准名、磁盘实名、按键名与品牌名。 */
const ZH_ALLOWED_LATIN = new Set([
  "PNG", "JPEG", "JPG", "WebP", "TIFF", "BMP", "GIF", "DDS", "RGBA", "BC7", "BC7_UNORM", "DX10",
  "C2PA", "TrustMark", "PEM", "SHA", "SHA-256", "UUID", "ID", "URL", "IP", "USB",
  "RFC", "3161", "3D", "2D", "Lilith", "Artworks", "WebGPU", "GPU",
  "ES256", "ES384", "Ed25519", "PS256", "Main", "OK", "SelfCheck",
  "Ctrl", "Shift", "Alt", "Enter", "Esc", "Tab", "Delete", "Backspace", "Space", "F11",
  "artworks", "temp", "snapshots", "deltas", "artifacts", "boards", "external-artworks",
  "repository", "settings.json", "artwork.sqlite3", "v1", "v2", "v3", "v4", "v5", "v6", "v7",
  "KiB", "MiB", "GiB", "KB", "MB", "GB", "RRGGBB", "delete-old-version", "UNORM",
  // 版权行里的 SPDX 许可证标识与作者署名，属于标识符而不是可译文案。
  "ACSProgram", "GPL-3.0-only",
]);

/** 按 key 放行个案：右列的词在该条里是正确写法。 */
const ZH_STYLE_EXEMPTIONS = new Map([
  ["library.sidebar.title", ["作品库"]],
  ["library.trash.confirm.description-with-external-lead", ["作品库"]],
  ["app.window.maximize-or-restore", ["还原"]],
  // 命令行参数与它的取值是用户要照着敲的实名。
  ["errors.library.upgrade.mod.invalid-action", ["upgrade-decision", "status", "build", "rollback", "continue"]],
]);

/** 按 key 前缀整体放行：这些条目的取值本身就是拉丁实名。 */
const ZH_PREFIX_EXEMPTIONS = [
  // 语言自称按各自语言书写（`English`、`日本語`），不翻译。
  "settings.general.language-",
  // 快捷键录入框的默认值就是键帽上的字母。
  "settings.pin-board.manual.key.",
];

/** 标点硬规则：弯引号、半角括号、感叹号与问号、三个英文句点。 */
const ZH_PUNCT_RULES = [
  [/[“”]/, "弯引号", "改用「」"],
  [/[！!？?]/, "感叹号或问号", "改成陈述句"],
  [/[A-Za-z0-9一-龥]\(/, "半角括号", "改用全角（）"],
  [/\.\.\./, "三个英文句点", "改用「…」"],
];

function zhStyleIssues(key, value) {
  const exempt = ZH_STYLE_EXEMPTIONS.get(key) || [];
  const visible = value.replace(/\{[^{}]*\}/g, " ");
  const issues = [];
  for (const [term, hint] of ZH_BANNED_TERMS) {
    if (exempt.includes(term) || !visible.includes(term)) continue;
    issues.push(`${key}: 「${term}」→ ${hint}`);
  }
  for (const [pattern, hint] of ZH_BANNED_PATTERNS) {
    if (exempt.some((word) => pattern.source.includes(word))) continue;
    const hit = visible.match(pattern);
    if (!hit) continue;
    issues.push(`${key}: 「${hit[0]}」→ ${hint}`);
  }
  for (const [pattern, name, hint] of ZH_PUNCT_RULES) {
    if (pattern.test(value)) issues.push(`${key}: ${name} → ${hint}`);
  }
  for (const match of visible.matchAll(/[A-Za-z0-9][A-Za-z0-9._+-]*/g)) {
    const token = match[0];
    if (/^[\d.]+$/.test(token) || /^[vV]\d*$/.test(token)) continue;
    if (ZH_PREFIX_EXEMPTIONS.some((prefix) => key.startsWith(prefix))) break;
    if (exempt.includes(token)) continue;
    if (ZH_ALLOWED_LATIN.has(token) || ZH_ALLOWED_LATIN.has(token.toUpperCase())) continue;
    issues.push(`${key}: 未登记的拉丁词「${token}」→ 改写成中文，或登记进保留清单`);
  }
  return issues;
}

/** 源语言表的风格检查：命中即失败，建议写法直接打在报错里。 */
function checkSourceCopyStyle(source) {
  const issues = [];
  for (const [key, value] of source.entries) {
    if (typeof value !== "string") continue;
    issues.push(...zhStyleIssues(key, value));
  }
  if (issues.length) {
    fail(
      `zh-CN 界面文案不符合 docs/guides/i18n-zh.md（${issues.length} 处）：\n` +
        `${issues.slice(0, 40).map((line) => `- ${line}`).join("\n")}` +
        `${issues.length > 40 ? `\n- …另 ${issues.length - 40} 处` : ""}`,
    );
  }
}

/**
 * 语言清单三处一致性：`locales/` 下的目录、Rust `Locale::as_str` 分支、前端 `UI_LOCALES`
 * 必须给出同一组标签，且源语言在首位。漏掉任何一处都会让新语言在某一侧完全不被检查。
 */
function checkLanguageRegistry() {
  const errors = [];
  const directories = fs
    .readdirSync(localeDirectory, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .sort();
  const declared = [...LANGUAGES].sort();
  if (directories.join(",") !== declared.join(",")) {
    errors.push(
      `locales/ 目录与 LANGUAGES 清单不一致：目录 [${directories.join(", ")}] 清单 [${declared.join(", ")}]`,
    );
  }
  const rustTags = readLocaleTagsFrom(rustLocaleModuleFile, /Self::[A-Za-z]+\s*=>\s*"([a-z]{2,3}-[A-Za-z]{2,4})"/g);
  if (rustTags.join(",") !== LANGUAGES.join(",")) {
    errors.push(
      `Rust \`Locale::as_str\` 与 LANGUAGES 不一致：[${rustTags.join(", ")}] 应为 [${LANGUAGES.join(", ")}]`,
    );
  }
  const frontendTags = readLocaleTagsFrom(
    frontendMessagesFile,
    /export const UI_LOCALES = \[([^\]]*)\]/,
    /"([a-z]{2,3}-[A-Za-z]{2,4})"/g,
  );
  if (frontendTags.join(",") !== LANGUAGES.join(",")) {
    errors.push(
      `前端 \`UI_LOCALES\` 与 LANGUAGES 不一致：[${frontendTags.join(", ")}] 应为 [${LANGUAGES.join(", ")}]`,
    );
  }
  if (frontendTags.length && frontendTags[0] !== SOURCE_LANGUAGE) {
    errors.push(`前端 UI_LOCALES 首位必须是源语言 ${SOURCE_LANGUAGE}`);
  }
  if (rustTags.length && rustTags[0] !== SOURCE_LANGUAGE) {
    errors.push(`Rust Locale::ALL 首位必须是源语言 ${SOURCE_LANGUAGE}`);
  }
  for (const language of PLURAL_LANGUAGES) {
    if (!LANGUAGES.includes(language)) {
      errors.push(`PLURAL_LANGUAGES 含未登记的语言：${language}`);
    }
  }
  const frontendPlurals = readLocaleTagsFrom(
    frontendMessagesFile,
    /export const PLURAL_LOCALES: readonly UiLocale\[\] = \[([^\]]*)\]/,
    /"([a-z]{2,3}-[A-Za-z]{2,4})"/g,
  );
  if ([...PLURAL_LANGUAGES].sort().join(",") !== [...frontendPlurals].sort().join(",")) {
    errors.push(
      `前端 PLURAL_LOCALES 与守门脚本 PLURAL_LANGUAGES 不一致：[${frontendPlurals.join(", ")}] 应为 [${[...PLURAL_LANGUAGES].join(", ")}]`,
    );
  }
  // 跨端渲染向量必须覆盖每种语言，否则该语言的查表规则完全没有被测到。
  const vectorsPath = path.join(localeDirectory, "render-vectors.json");
  if (fs.existsSync(vectorsPath)) {
    const vectors = JSON.parse(fs.readFileSync(vectorsPath, "utf8"));
    const vectorTags = Object.keys(vectors.locales ?? {}).sort();
    const expected = [...LANGUAGES].sort();
    if (vectorTags.join(",") !== expected.join(",")) {
      errors.push(
        `render-vectors.json 的 locales 必须覆盖全部语言：[${vectorTags.join(", ")}] 应为 [${expected.join(", ")}]`,
      );
    }
    const vectorLocales = new Set((vectors.cases ?? []).map((item) => item.locale));
    for (const language of LANGUAGES) {
      if (!vectorLocales.has(language)) {
        errors.push(`render-vectors.json 没有 ${language} 的用例，该语言的渲染规则未被断言`);
      }
    }
  }
  // Rust 侧的复数判定也必须与登记表一致：`has_plural_variants` 里点名的变体要能对上
  // `as_str()` 的语言标签，且集合等于 PLURAL_LANGUAGES。
  const rustSource = fs.readFileSync(rustLocaleModuleFile, "utf8");
  const variantTags = new Map(
    [...rustSource.matchAll(/Self::([A-Za-z]+)\s*=>\s*"([a-z]{2,3}-[A-Za-z]{2,4})"/g)].map(
      ([, variant, tag]) => [variant, tag],
    ),
  );
  const rustPlural = rustSource.match(
    /fn has_plural_variants\(self\) -> bool \{\s*matches!\(\s*self,\s*([^)]*)\)/,
  );
  if (!rustPlural) {
    errors.push("无法在 Rust Locale 里定位 has_plural_variants 的判定");
  } else {
    const tags = [...rustPlural[1].matchAll(/Self::([A-Za-z]+)/g)]
      .map(([, variant]) => variantTags.get(variant))
      .filter(Boolean)
      .sort();
    if (tags.join(",") !== [...PLURAL_LANGUAGES].sort().join(",")) {
      errors.push(
        `Rust \`has_plural_variants\` 与 PLURAL_LANGUAGES 不一致：[${tags.join(", ")}] 应为 [${[...PLURAL_LANGUAGES].sort().join(", ")}]`,
      );
    }
  }
  if (errors.length) fail(errors.join("\n"));
}

function readLocaleTagsFrom(file, outerPattern, innerPattern) {
  if (!fs.existsSync(file)) fail(`语言清单校验缺少文件：${toPosix(path.relative(root, file))}`);
  const source = fs.readFileSync(file, "utf8");
  if (innerPattern) {
    const outer = source.match(outerPattern);
    if (!outer) fail(`无法在 ${toPosix(path.relative(root, file))} 里定位语言清单声明`);
    return [...outer[1].matchAll(innerPattern)].map((match) => match[1]);
  }
  return [...source.matchAll(new RegExp(outerPattern.source, "g"))].map((match) => match[1]);
}

// ---------------------------------------------------------------------------
// Rust 源码预处理与通道扫描
// ---------------------------------------------------------------------------

function stripRustLineNoise(line) {
  // 仅用于数花括号：去掉行注释与字符串/字符字面量内容。
  return line
    .replace(/\/\/.*$/, "")
    .replace(/"(?:\\.|[^"\\])*"/g, '""')
    .replace(/'(?:\\.|[^'\\])'/g, "''");
}

function stripRustTestItems(source) {
  const lines = source.split(/\r?\n/);
  const output = [];
  let skipping = false;
  let started = false;
  let depth = 0;
  let pending = false;
  for (const line of lines) {
    if (!skipping && !pending && /^\s*#\[cfg\(test\)\]/.test(line)) {
      pending = true;
      output.push("");
      continue;
    }
    if (pending || skipping) {
      const clean = stripRustLineNoise(line);
      for (const char of clean) {
        if (char === "{") {
          if (!started) {
            started = true;
            depth = 0;
          }
          depth += 1;
        } else if (char === "}") {
          depth -= 1;
        }
      }
      if (pending && !started && /;\s*$/.test(clean)) {
        pending = false;
        started = false;
      } else if (started && depth <= 0) {
        pending = false;
        skipping = false;
        started = false;
      } else {
        skipping = true;
      }
      output.push("");
      continue;
    }
    output.push(line);
  }
  return output.join("\n");
}

function maskRustFunction(source, functionName) {
  const lines = source.split("\n");
  const startIndex = lines.findIndex((line) => new RegExp(`\\bfn\\s+${functionName}\\s*\\(`).test(line));
  if (startIndex === -1) return source;
  let depth = 0;
  let started = false;
  for (let index = startIndex; index < lines.length; index += 1) {
    const clean = stripRustLineNoise(lines[index]);
    for (const char of clean) {
      if (char === "{") {
        started = true;
        depth += 1;
      } else if (char === "}") {
        depth -= 1;
      }
    }
    lines[index] = "";
    if (started && depth <= 0) break;
  }
  return lines.join("\n");
}

function maskRustLogMacros(source) {
  const chars = source.split("");
  const pattern = /\blog::(?:trace|debug|info|warn|error)!\s*\(/g;
  let match;
  while ((match = pattern.exec(source)) !== null) {
    const open = source.indexOf("(", match.index);
    let depth = 0;
    let index = open;
    let inString = false;
    let inRaw = false;
    while (index < source.length) {
      const char = source[index];
      if (inString) {
        if (char === "\\") index += 2;
        else {
          if (char === '"') inString = false;
          index += 1;
        }
        continue;
      }
      if (char === '"') {
        inString = true;
        index += 1;
        continue;
      }
      if (char === "(") depth += 1;
      else if (char === ")") {
        depth -= 1;
        if (depth === 0) {
          index += 1;
          break;
        }
      }
      index += 1;
    }
    for (let cursor = match.index; cursor < Math.min(index, chars.length); cursor += 1) {
      if (chars[cursor] !== "\n") chars[cursor] = " ";
    }
    pattern.lastIndex = index;
  }
  return chars.join("");
}

function decodeRustString(raw) {
  return raw
    .replace(/\\\r?\n[ \t]*/g, "")
    .replace(/\\(u\{[0-9a-fA-F]+\}|x[0-9a-fA-F]{2}|.)/g, (_, escape) => {
    if (escape.startsWith("u{")) return String.fromCodePoint(parseInt(escape.slice(2, -1), 16));
    if (escape.startsWith("x")) return String.fromCharCode(parseInt(escape.slice(1), 16));
    if (escape === "n") return "\n";
    if (escape === "r") return "\r";
    if (escape === "t") return "\t";
    if (escape === "\\") return "\\";
    if (escape === '"') return '"';
    if (escape === "'") return "'";
    if (escape === "\n") return "";
    return escape;
  });
}

/** 提取 Rust 生产源码里的字符串字面量（带行号）；跳过注释、测试与日志宏。 */
function extractRustLiterals(source) {
  const literals = [];
  let line = 1;
  let index = 0;
  const length = source.length;
  const advance = (count = 1) => {
    for (let step = 0; step < count; step += 1) {
      if (source[index] === "\n") line += 1;
      index += 1;
    }
  };
  while (index < length) {
    const char = source[index];
    if (char === "/" && source[index + 1] === "/") {
      while (index < length && source[index] !== "\n") advance();
      continue;
    }
    if (char === "/" && source[index + 1] === "*") {
      advance(2);
      let depth = 1;
      while (index < length && depth > 0) {
        if (source[index] === "/" && source[index + 1] === "*") {
          depth += 1;
          advance(2);
        } else if (source[index] === "*" && source[index + 1] === "/") {
          depth -= 1;
          advance(2);
        } else advance();
      }
      continue;
    }
    if (char === "r" && (source[index + 1] === "#" || source[index + 1] === '"')) {
      let cursor = index + 1;
      let hashes = 0;
      while (source[cursor] === "#") {
        hashes += 1;
        cursor += 1;
      }
      if (source[cursor] === '"') {
        const startLine = line;
        advance(cursor - index + 1);
        const contentStart = index;
        const closing = `"${"#".repeat(hashes)}`;
        const end = source.indexOf(closing, index);
        if (end === -1) break;
        const raw = source.slice(contentStart, end);
        advance(end - index + closing.length);
        if (hasCjk(raw)) {
          literals.push({ content: raw, line: startLine, start: contentStart, end });
        }
        continue;
      }
    }
    if (char === '"') {
      const startLine = line;
      advance();
      const start = index;
      while (index < length) {
        if (source[index] === "\\") advance(2);
        else if (source[index] === '"') break;
        else advance();
      }
      const raw = source.slice(start, index);
      advance();
      const content = decodeRustString(raw);
      if (hasCjk(content)) literals.push({ content, line: startLine, start, end: start + raw.length });
      continue;
    }
    if (char === "'" && source[index + 1] !== undefined) {
      if (source[index + 1] === "\\") {
        let cursor = index + 2;
        while (cursor < length && source[cursor] !== "'" && source[cursor] !== "\n") cursor += 1;
        if (source[cursor] === "'") {
          advance(cursor - index + 1);
          continue;
        }
      } else if (source[index + 2] === "'") {
        advance(3);
        continue;
      }
    }
    advance();
  }
  return literals;
}

function prepareRustProduction(rootDir, relative) {
  const full = path.join(rootDir, relative);
  let source = fs.readFileSync(full, "utf8").replace(/\r\n/g, "\n");
  source = stripRustTestItems(source);
  source = maskRustLogMacros(source);
  return source;
}

function findStringResultTypes(source) {
  const hits = [];
  const lines = source.split("\n");
  const lineStarts = [];
  let total = 0;
  for (const lineText of lines) {
    lineStarts.push(total);
    total += lineText.length + 1;
  }
  const lineOf = (offset) => {
    let low = 0;
    let high = lineStarts.length - 1;
    while (low < high) {
      const mid = (low + high + 1) >> 1;
      if (lineStarts[mid] <= offset) low = mid;
      else high = mid - 1;
    }
    return low + 1;
  };
  const pattern = /Result\s*</g;
  let match;
  while ((match = pattern.exec(source)) !== null) {
    let index = match.index + match[0].length;
    let depth = 1;
    const start = index;
    let lastTopLevelComma = -1;
    while (index < source.length && depth > 0) {
      const char = source[index];
      if (char === '"') {
        index += 1;
        while (index < source.length) {
          if (source[index] === "\\") index += 2;
          else if (source[index] === '"') {
            index += 1;
            break;
          } else index += 1;
        }
        continue;
      }
      if (char === "<") depth += 1;
      else if (char === ">") {
        if (source[index - 1] !== "-") depth -= 1;
      } else if (char === "," && depth === 1) {
        lastTopLevelComma = index;
      } else if (char === ";" && depth === 1) {
        break;
      }
      index += 1;
    }
    if (depth !== 0 || lastTopLevelComma === -1) continue;
    const errorType = source
      .slice(lastTopLevelComma + 1, index - 1)
      .replace(/\s+/g, "")
      .trim();
    if (errorType === "String") {
      hits.push({
        line: lineOf(match.index),
        text: source.slice(start, index).split("\n")[0].slice(0, 120),
      });
    }
  }
  return hits;
}

function findCallArguments(source, pattern) {
  const results = [];
  pattern.lastIndex = 0;
  let match;
  while ((match = pattern.exec(source)) !== null) {
    const prefix = source.slice(Math.max(0, match.index - 32), match.index);
    if (/\bfn\s+$/.test(prefix)) continue;
    const open = match.index + match[0].length - 1;
    let index = open;
    let depth = 0;
    let closing = source.length;
    while (index < source.length) {
      const char = source[index];
      if (char === "/" && source[index + 1] === "/") {
        while (index < source.length && source[index] !== "\n") index += 1;
        continue;
      }
      if (char === '"') {
        index += 1;
        while (index < source.length) {
          if (source[index] === "\\") index += 2;
          else if (source[index] === '"') {
            index += 1;
            break;
          } else index += 1;
        }
        continue;
      }
      if (char === "(") depth += 1;
      else if (char === ")") {
        depth -= 1;
        if (depth === 0) {
          closing = index;
          break;
        }
      }
      index += 1;
    }
    const line = source.slice(0, match.index).split("\n").length;
    results.push({ line, args: source.slice(open + 1, closing) });
  }
  return results;
}

function scanRustStageTwo(source, relative) {
  const violations = [];
  for (const call of findCallArguments(source, RUST_PROGRESS_CALL)) {
    if (/format!\s*\(/.test(call.args) || CHINESE_STRING_LITERAL.test(call.args)) {
      violations.push(
        `${relative}:${call.line}: 进度回调仍携带文案字符串或 format!（应传 UiKey 常量）`,
      );
    }
  }
  for (const call of findCallArguments(source, RUST_STAGE_CALL)) {
    if (CHINESE_STRING_LITERAL.test(call.args)) {
      violations.push(`${relative}:${call.line}: 无头阶段标记仍含中文（应传稳定 ASCII id）`);
    }
  }
  const lines = source.split("\n");
  const code = source.replace(/\/\/[^\n]*/g, "");
  const reportMatches = (pattern, message) => {
    pattern.lastIndex = 0;
    let hit;
    while ((hit = pattern.exec(code)) !== null) {
      const line = code.slice(0, hit.index).split("\n").length;
      violations.push(`${relative}:${line}: ${message( lines[line - 1]?.trim() ?? "" )}`);
    }
  };
  reportMatches(
    RUST_CHINESE_EQUALITY_GLOBAL,
    (snippet) => `仍用中文字面量做相等判断（${snippet}）`,
  );
  reportMatches(RUST_STAGE_TWO_SELF_CHECK, (snippet) => `自检结果仍按字符串判定（${snippet}）`);
  reportMatches(RUST_STAGE_TWO_FIELDS, (snippet) => `报告/持久化构造点仍含中文字面量（${snippet}）`);
  reportMatches(RUST_STRING_PUSH, (snippet) => `列表汇总构造点仍含中文字面量（${snippet}）`);
  return violations;
}

function scanRustChannel(source, relative) {
  const violations = [];
  for (const hit of findStringResultTypes(source)) {
    violations.push(`${relative}:${hit.line}: 错误通道仍返回 String（${hit.text.trim()}）`);
  }
  const lines = source.split("\n");
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    const noComment = line.replace(/\/\/.*$/, "");
    if (RUST_STRING_CLASSIFIERS.test(noComment)) {
      violations.push(`${relative}:${index + 1}: 仍靠中文子串分类（${line.trim()}）`);
    }
    if (RUST_LEGACY_IDENTIFIERS.test(noComment)) {
      violations.push(`${relative}:${index + 1}: 仍使用旧错误分类函数（${line.trim()}）`);
    }
  }
  // 只在构造器实参内部找中文字面量，避免把后续链式 .with_param 或相邻代码算进来。
  const constructorPattern = /(?:AppError|AuthenticityError|CommandError)::[A-Za-z_]\w*\s*\(/g;
  const chineseStringLiteral = new RegExp(`"[^"\\n]*${CJK.source}[^"\\n]*"`);
  let constructorMatch;
  while ((constructorMatch = constructorPattern.exec(source)) !== null) {
    const open = constructorMatch.index + constructorMatch[0].length - 1;
    let depth = 0;
    let index = open;
    let closing = source.length;
    while (index < source.length) {
      const char = source[index];
      if (char === '"') {
        index += 1;
        while (index < source.length) {
          if (source[index] === "\\") index += 2;
          else if (source[index] === '"') {
            index += 1;
            break;
          } else index += 1;
        }
        continue;
      }
      if (char === "(") depth += 1;
      else if (char === ")") {
        depth -= 1;
        if (depth === 0) {
          closing = index;
          break;
        }
      }
      index += 1;
    }
    const args = source.slice(open + 1, closing);
    if (chineseStringLiteral.test(args)) {
      const line = source.slice(0, constructorMatch.index).split("\n").length;
      violations.push(
        `${relative}:${line}: 错误构造点仍含中文字面量（${constructorMatch[0]}…）`,
      );
    }
  }
  const legacyPattern = new RegExp(`UiText::legacy\\s*\\(\\s*"[^"\\n]*${CJK.source}[^"\\n]*"`, "g");
  let legacyMatch;
  while ((legacyMatch = legacyPattern.exec(source)) !== null) {
    const line = source.slice(0, legacyMatch.index).split("\n").length;
    violations.push(`${relative}:${line}: 错误构造点仍含中文字面量（${legacyMatch[0].slice(0, 80)}）`);
  }
  return violations;
}

function scanRustRepository(baseDirectory = root) {
  const sourceRoot = path.join(baseDirectory, "src-tauri", "src");
  const violations = [];
  const files = listFiles(sourceRoot, /\.rs$/);
  for (const full of files) {
    const relative = toPosix(path.relative(sourceRoot, full));
    if (isTestFile(relative)) continue;
    let source = fs.readFileSync(full, "utf8").replace(/\r\n/g, "\n");
    source = stripRustTestItems(source);
    source = maskRustLogMacros(source);
    for (const exemption of RUST_FUNCTION_EXEMPTIONS) {
      if (exemption.file === relative) {
        source = maskRustFunction(source, exemption.function);
      }
    }
    violations.push(...scanRustChannel(source, relative));
    violations.push(...scanRustStageTwo(source, relative));
  }
  return violations;
}

// ---------------------------------------------------------------------------
// 前端 AST 中文扫描（阶段三）
// ---------------------------------------------------------------------------

function isFrontendExcluded(relative) {
  return /\.(test|spec)\.(ts|tsx)$/.test(relative) || relative === "src/testSetup.ts";
}

function isFrontendDeveloperContext(node, ts) {
  let current = node.parent;
  while (current) {
    if (ts.isThrowStatement(current)) return true;
    if (ts.isCallExpression(current)) {
      const expression = current.expression;
      if (ts.isIdentifier(expression) && ["console", "diagnosticsLog"].includes(expression.text)) {
        return true;
      }
      if (ts.isPropertyAccessExpression(expression) && ts.isIdentifier(expression.expression)
        && expression.expression.text === "console") {
        return true;
      }
    }
    if (ts.isFunctionLike(current) || ts.isSourceFile(current)) return false;
    current = current.parent;
  }
  return false;
}

// 组件内联英文字面量守门：JSX 文本节点与 `aria-label` / `title` / `placeholder` / `alt`
// 里出现的英文词，必须在下面的不译清单里，否则视为「文案没进表」——这类字符串渲染时不走
// 文案表，切语言也不会变，是界面漏翻译的源头。放行只走两条路：加进不译清单（格式名、
// 品牌、算法名、单位等确实不译的词），或在按文件登记的例外里写明理由。
// 口径见 `docs/guides/i18n-zh.md` 第一节与第七节。
const INLINE_LATIN_ATTRIBUTES = new Set(["aria-label", "title", "placeholder", "alt"]);
const INLINE_LATIN_TOKEN = /[A-Za-z][A-Za-z0-9'’-]*/g;
// 不译清单：图片与压缩包格式、标准与算法名、品牌与应用名、单位、许可证标识。
const INLINE_LATIN_ALLOW = new Set(
  `PNG JPEG JPG GIF WEBP TIFF TIF PSD PSB DDS EXR BMP HEIC AVIF SVG PDF C2PA TrustMark SQLite
   ID UUID SHA SHA-256 MD5 UTF-8 RGB RGBA sRGB ARGB GPU CPU RAM API URL URI JSON TOML YAML HTML
   CSS JS TS TSX WASM WebGL Direct3D OpenGL Vulkan Metal
   ES256 ES384 ES512 Ed25519 Ed448 GPL MIT Apache BSD
   Lilith Artworks ACSProgram iOS Android macOS Windows Linux x64 ARM ARM64
   v1 v2 v3 v7 MiB KiB GiB TiB GB MB KB BPM DPI HDR HDMI USB Wi-Fi Beta Alpha Pro Max Mini`
    .split(/\s+/)
    .filter(Boolean),
);
// 按「文件 + 原文」登记的例外，必须写明为什么不进文案表。只允许法律文本通道这类**翻译即
// 错误**的原文：版权行与 SPDX 许可标识按原样呈现才是合规做法（口径见
// `docs/guides/i18n-zh.md` 第一节）。整文件放行一律不接受。
const INLINE_LATIN_EXEMPTIONS = new Map([
  [
    "src/app/settings/GeneralSettingsPage.tsx",
    [
      {
        text: "Copyright 2026 ACSProgram · GPL-3.0-only",
        reason: "法律署名通道：版权行与 SPDX 许可标识不翻译、不进文案表",
      },
    ],
  ],
]);

function isInlineLatinExempt(relative, text) {
  const entries = INLINE_LATIN_EXEMPTIONS.get(relative);
  if (!entries) return false;
  const normalized = normalizeText(text);
  return entries.some((entry) => normalizeText(entry.text) === normalized);
}

function inlineLatinIssue(text) {
  if (hasCjk(text)) return null;
  const tokens = text.match(INLINE_LATIN_TOKEN);
  if (!tokens) return null;
  const unknown = tokens.filter(
    (token) => !INLINE_LATIN_ALLOW.has(token) && !INLINE_LATIN_ALLOW.has(token.toUpperCase()),
  );
  if (!unknown.length) return null;
  // 单字母与两字母缩写（ID、v2 之类已在清单里）不算文案；出现一个三字母以上的英文单词，
  // 或两个以上未知缩写，就认为这是没进表的界面文字。
  return unknown.some((token) => token.length >= 3) || unknown.length >= 2 ? unknown : null;
}

function scanFrontendSource(source, relative, ts) {
  if (!ts || isFrontendExcluded(relative) || FRONTEND_FILE_EXEMPTIONS.has(relative)) return [];
  const kind = relative.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
  const sourceFile = ts.createSourceFile(relative, source, ts.ScriptTarget.Latest, true, kind);
  const violations = [];
  const report = (node, message) => {
    const { line } = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile));
    const snippet = normalizeText(node.getText(sourceFile)).slice(0, 80);
    violations.push(`${relative}:${line + 1}: ${message}（${snippet}）`);
  };
  const visit = (node) => {
    if (ts.isTemplateExpression(node)) {
      const quasis = [node.head, ...node.templateSpans.map((span) => span.literal)];
      if (quasis.some((quasi) => hasCjk(quasi.text)) && !isFrontendDeveloperContext(node, ts)) {
        report(node, "模板字符串仍含硬编码中文");
      }
      for (const span of node.templateSpans) visit(span.expression);
      return;
    }
    if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
      if (hasCjk(node.text) && !isFrontendDeveloperContext(node, ts)) {
        report(node, "字符串字面量仍含硬编码中文");
      }
      return;
    }
    if (ts.isJsxText(node)) {
      if (hasCjk(node.text) && !isFrontendDeveloperContext(node, ts)) {
        report(node, "JSX 文本仍含硬编码中文");
      }
      const latin = inlineLatinIssue(node.text);
      if (latin && !isInlineLatinExempt(relative, node.text)) {
        report(node, `JSX 文本含未登记的英文单词，界面文案要走文案表（${latin.join(", ")}）`);
      }
    }
    if (ts.isJsxAttribute(node) && INLINE_LATIN_ATTRIBUTES.has(node.name.getText(sourceFile))) {
      const initializer = node.initializer;
      const literal = initializer
        ? ts.isStringLiteral(initializer)
          ? initializer
          : ts.isJsxExpression(initializer) && initializer.expression && ts.isStringLiteral(initializer.expression)
            ? initializer.expression
            : null
        : null;
      if (literal) {
        const latin = inlineLatinIssue(literal.text);
        if (latin && !isInlineLatinExempt(relative, literal.text)) {
          report(node, `${node.name.getText(sourceFile)} 含未登记的英文单词，界面文案要走文案表（${latin.join(", ")}）`);
        }
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(sourceFile);
  return violations;
}

async function scanFrontendRepository(baseDirectory = root) {
  const ts = await loadTypescript();
  if (!ts) fail("前端 AST 中文扫描需要 typescript 编译器 API，但当前环境无法加载 typescript");
  const sourceRoot = path.join(baseDirectory, "src");
  const violations = [];
  const keyCounts = new Map();
  for (const full of listFiles(sourceRoot, /\.(ts|tsx)$/)) {
    const relative = toPosix(path.relative(baseDirectory, full));
    if (isFrontendExcluded(relative)) continue;
    const source = fs.readFileSync(full, "utf8").replace(/\r\n/g, "\n");
    violations.push(...scanFrontendSource(source, relative, ts));
    collectFrontendKeyLiterals(source, relative, ts, keyCounts);
  }
  return { violations, keyCounts };
}

function collectFrontendKeyLiterals(source, relative, ts, counts) {
  if (!ts || isFrontendExcluded(relative)) return;
  const kind = relative.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
  const sourceFile = ts.createSourceFile(relative, source, ts.ScriptTarget.Latest, true, kind);
  const visit = (node) => {
    if ((ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node))
      && /^[a-z][a-z0-9-]*(?:\.[a-z][a-z0-9-]*)+$/.test(node.text)) {
      counts.set(node.text, (counts.get(node.text) ?? 0) + 1);
    }
    ts.forEachChild(node, visit);
  };
  visit(sourceFile);
}

// ---------------------------------------------------------------------------
// 搬运逐字审计
// ---------------------------------------------------------------------------

function splitStaticSegments(text, placeholderPattern) {
  const segments = [];
  let current = "";
  let index = 0;
  const flush = () => {
    const normalized = normalizeText(current);
    if (normalized) segments.push(normalized);
    current = "";
  };
  while (index < text.length) {
    if (text[index] === "{" && text[index + 1] === "{") {
      current += "{";
      index += 2;
      continue;
    }
    if (text[index] === "}" && text[index + 1] === "}") {
      current += "}";
      index += 2;
      continue;
    }
    if (text[index] === "{") {
      const match = placeholderPattern.exec(text.slice(index));
      if (match && match.index === 0) {
        flush();
        index += match[0].length;
        placeholderPattern.lastIndex = 0;
        continue;
      }
    }
    current += text[index];
    index += 1;
  }
  flush();
  return segments;
}

const TABLE_PLACEHOLDER = /\{[A-Za-z_][A-Za-z0-9_]*\}/y;
const RUST_PLACEHOLDER = /\{[^{}\n]*\}/y;

function multisetAdd(map, key, origin) {
  const entry = map.get(key);
  if (entry) entry.count += 1;
  else map.set(key, { count: 1, origins: [origin] });
  if (entry && entry.origins.length < 3) entry.origins.push(origin);
}

let cachedTypescript = undefined;
async function loadTypescript() {
  if (cachedTypescript !== undefined) return cachedTypescript;
  try {
    const module = await import("typescript");
    cachedTypescript = module.default ?? module;
  } catch {
    cachedTypescript = null;
  }
  return cachedTypescript;
}

function maskRustCallArguments(source, functionNames) {
  const names = functionNames.join("|");
  const pattern = new RegExp(`\\b(?:${names})\\s*\\(`, "g");
  const chars = source.split("");
  let match;
  while ((match = pattern.exec(source)) !== null) {
    const open = match.index + match[0].length - 1;
    let index = open;
    let depth = 0;
    let closing = -1;
    while (index < source.length) {
      const char = source[index];
      if (char === '"') {
        index += 1;
        while (index < source.length) {
          if (source[index] === "\\") index += 2;
          else if (source[index] === '"') {
            index += 1;
            break;
          } else index += 1;
        }
        continue;
      }
      if (char === "(") depth += 1;
      else if (char === ")") {
        depth -= 1;
        if (depth === 0) {
          closing = index;
          break;
        }
      }
      index += 1;
    }
    if (closing === -1) break;
    for (let cursor = open + 1; cursor < closing; cursor += 1) {
      if (chars[cursor] !== "\n") chars[cursor] = " ";
    }
    pattern.lastIndex = closing + 1;
  }
  return chars.join("");
}

// 无头 marker 的阶段名是测试协议，不是界面文案；搬表时从旧源码片段里剔除，改由
// headless.rs 的固定 ASCII 阶段 id 维护。
const MIGRATION_AUDIT_PROTOCOL_CALLS = ["auth_checkpoint", "projection_checkpoint"];
const MIGRATION_AUDIT_PROTOCOL_FUNCTIONS = ["commit_marker"];
// 进度通道改 UiKey 后不再携带动态参数；这一条旧进度标签有意收敛为不带作品 ID 的
// 固定文案（计划明确「动态阶段名改独立 key、不带作品 ID」），不参与逐字片段比对。
const MIGRATION_AUDIT_DYNAMIC_PROGRESS_LABELS = new Set([
  "正在重建作品 {artwork_id} 的认证索引",
]);

function extractTypescriptFragments(source, fileName, ts) {
  const fragments = [];
  if (ts) {
    const kind = fileName.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
    const sourceFile = ts.createSourceFile(fileName, source, ts.ScriptTarget.Latest, true, kind);
    const pushText = (text, node) => {
      if (!hasCjk(text)) return;
      const { line } = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile));
      fragments.push({ content: text, line: line + 1 });
    };
    const visit = (node) => {
      if (
        ts.isCallExpression(node) &&
        ts.isPropertyAccessExpression(node.expression) &&
        ["includes", "startsWith", "endsWith"].includes(node.expression.name.text)
      ) {
        // 分类启发式（例如旧版 includes("仓库正在写入")）不是用户界面文案。
        visit(node.expression.expression);
        return;
      }
      if (
        ts.isStringLiteral(node) ||
        ts.isNoSubstitutionTemplateLiteral(node) ||
        ts.isTemplateHead(node) ||
        ts.isTemplateMiddle(node) ||
        ts.isTemplateTail(node) ||
        ts.isJsxText(node)
      ) {
        pushText(node.text, node);
      }
      if (
        ts.isCallExpression(node) &&
        ts.isPropertyAccessExpression(node.expression) &&
        ts.isIdentifier(node.expression.expression) &&
        ["console", "diagnosticsLog"].includes(node.expression.expression.text)
      ) {
        return;
      }
      ts.forEachChild(node, visit);
    };
    visit(sourceFile);
    return fragments;
  }
  // 无 typescript 时退化为正则提取（自测与极端环境用）。
  const regex = /"((?:\\.|[^"\\])*)"|`([^`]*)`/g;
  const lines = source.split(/\r?\n/);
  lines.forEach((line, index) => {
    let match;
    while ((match = regex.exec(line)) !== null) {
      const content = (match[1] ?? match[2] ?? "").replace(/\\n/g, "\n").replace(/\\"/g, '"');
      if (hasCjk(content)) fragments.push({ content, line: index + 1 });
    }
  });
  return fragments;
}

function collectSourceFragments({ rustFragments, tsFragments }) {
  const result = new Map();
  for (const item of rustFragments) {
    for (const segment of splitStaticSegments(item.content, RUST_PLACEHOLDER)) {
      multisetAdd(result, segment, `${item.file}:${item.line}`);
    }
  }
  for (const item of tsFragments) {
    for (const segment of splitStaticSegments(item.content, TABLE_PLACEHOLDER)) {
      multisetAdd(result, segment, `${item.file}:${item.line}`);
    }
  }
  return result;
}

function maskRustErrorAttributes(source) {
  // thiserror 的 #[error("…{0}")] 是类型级包装前缀（例如「参数无效：」），不是调用点文案；
  // 旧前缀是否保留由新文案值与现有测试断言共同保证。
  return source.replace(/^\s*#\[error\("[^"]*"\)\]\s*$/gm, "");
}

function maskClassifierLiterals(source) {
  return source.replace(
    /\.(?:contains|starts_with|ends_with|trim_start_matches)\s*\(\s*"(?:\\.|[^"\\])*"/g,
    (match) => match.replace(/"(?:\\.|[^"\\])*"/, '""'),
  );
}

function extractCurrentSourceFragments(baseDirectory, ts) {
  const rustFragments = [];
  const rustRoot = path.join(baseDirectory, "src-tauri", "src");
  const preparedSources = [];
  for (const full of listFiles(rustRoot, /\.rs$/)) {
    const relative = toPosix(path.relative(baseDirectory, full));
    if (isTestFile(relative.replace(/^src-tauri\/src\//, ""))) continue;
    let source = prepareRustProduction(baseDirectory, relative);
    for (const exemption of RUST_FUNCTION_EXEMPTIONS) {
      if (`src-tauri/src/${exemption.file}` === relative) {
        source = maskRustFunction(source, exemption.function);
      }
    }
    preparedSources.push(source);
    for (const literal of extractRustLiterals(source)) {
      rustFragments.push({ ...literal, file: relative });
    }
  }
  const tsFragments = [];
  const frontendKeyCounts = new Map();
  const frontRoot = path.join(baseDirectory, "src");
  for (const full of listFiles(frontRoot, /\.(ts|tsx)$/)) {
    const relative = toPosix(path.relative(baseDirectory, full));
    if (/\.(test|spec)\.(ts|tsx)$/.test(relative)) continue;
    const source = fs.readFileSync(full, "utf8").replace(/\r\n/g, "\n");
    collectFrontendKeyLiterals(source, relative, ts, frontendKeyCounts);
    for (const literal of extractTypescriptFragments(source, relative, ts)) {
      tsFragments.push({ ...literal, file: relative });
    }
  }
  const combinedRust = preparedSources.join("\n");
  const pathPattern = /keys::[A-Za-z0-9_:#]+/g;
  const pathCounts = new Map();
  let match;
  while ((match = pathPattern.exec(combinedRust)) !== null) {
    pathCounts.set(match[0], (pathCounts.get(match[0]) ?? 0) + 1);
  }
  countSingleKeyHelperCalls(pathCounts, combinedRust);
  // 这里只需要引用计数，键集合由调用方传入的文案表决定。
  return {
    fragments: collectSourceFragments({ rustFragments, tsFragments }),
    pathCounts,
    frontendKeyCounts,
  };
}

// 小助手（例如 AuthenticityError::cancelled()）内部只引用一条 key，调用点拆散后
// 直接按 key 路径统计会少算；把这种单 key 函数的调用次数补进对应 key 的可用次数。
function countSingleKeyHelperCalls(pathCounts, source) {
  const fnPattern = /\bfn\s+([A-Za-z_]\w*)\s*(?:<[^>{}]*>)?\s*\(/g;
  const seen = new Set();
  let match;
  while ((match = fnPattern.exec(source)) !== null) {
    const name = match[1];
    if (seen.has(name)) continue;
    let cursor = match.index + match[0].length;
    // 找到函数体起始花括号；声明（; 结束）跳过。
    let parenDepth = 1;
    let bodyStart = -1;
    while (cursor < source.length) {
      const char = source[cursor];
      if (char === '"') {
        cursor += 1;
        while (cursor < source.length) {
          if (source[cursor] === "\\") cursor += 2;
          else if (source[cursor] === '"') {
            cursor += 1;
            break;
          } else cursor += 1;
        }
        continue;
      }
      if (char === "(") parenDepth += 1;
      else if (char === ")") parenDepth -= 1;
      else if (char === "{" && parenDepth <= 0) {
        bodyStart = cursor;
        break;
      } else if (char === ";" && parenDepth <= 0) {
        break;
      }
      cursor += 1;
    }
    if (bodyStart === -1) continue;
    let depth = 0;
    let started = false;
    let bodyEnd = source.length;
    cursor = bodyStart;
    while (cursor < source.length) {
      const char = source[cursor];
      if (char === "/" && source[cursor + 1] === "/") {
        while (cursor < source.length && source[cursor] !== "\n") cursor += 1;
        continue;
      }
      if (char === "/" && source[cursor + 1] === "*") {
        cursor += 2;
        while (cursor < source.length && !(source[cursor] === "*" && source[cursor + 1] === "/")) {
          cursor += 1;
        }
        cursor += 2;
        continue;
      }
      if (char === '"') {
        cursor += 1;
        while (cursor < source.length) {
          if (source[cursor] === "\\") cursor += 2;
          else if (source[cursor] === '"') {
            cursor += 1;
            break;
          } else cursor += 1;
        }
        continue;
      }
      if (char === "{") {
        started = true;
        depth += 1;
      } else if (char === "}") {
        depth -= 1;
        if (started && depth === 0) {
          bodyEnd = cursor + 1;
          break;
        }
      }
      cursor += 1;
    }
    const body = source.slice(bodyStart, bodyEnd);
    const paths = new Set([...body.matchAll(/keys::[A-Za-z0-9_:#]+/g)].map((item) => item[0]));
    if (paths.size !== 1) continue;
    const [path] = [...paths];
    const calls = (source.match(new RegExp(`::${name}\\s*\\(`, "g")) ?? []).length;
    if (calls <= 0) continue;
    seen.add(name);
    pathCounts.set(path, Math.max(pathCounts.get(path) ?? 0, calls));
  }
}

function collectKeyReferenceCounts(pathCounts, zhEntries, frontendKeyCounts = null) {
  const counts = new Map();
  for (const key of zhEntries.keys()) {
    const path = rustKeyAccessPath(key);
    counts.set(key, (pathCounts.get(path) ?? 0) + (frontendKeyCounts?.get(key) ?? 0));
  }
  return counts;
}

function collectTableFragments(zhEntries, referenceCounts = null) {
  const result = new Map();
  for (const [key, value] of zhEntries) {
    const occurrences = referenceCounts ? referenceCounts.get(key) ?? 0 : 1;
    if (occurrences <= 0) continue;
    for (const segment of splitStaticSegments(value, TABLE_PLACEHOLDER)) {
      for (let count = 0; count < occurrences; count += 1) {
        multisetAdd(result, segment, key);
      }
    }
  }
  return result;
}

function compareOldFragments(oldFragments, availableFragments) {
  const remaining = new Map();
  for (const [key, entry] of availableFragments) {
    remaining.set(key, entry.count);
  }
  const missing = [];
  for (const [segment, entry] of oldFragments) {
    const available = remaining.get(segment) ?? 0;
    const consumed = Math.min(available, entry.count);
    remaining.set(segment, available - consumed);
    if (consumed < entry.count) {
      missing.push({ segment, origins: entry.origins, missing: entry.count - consumed });
    }
  }
  return missing;
}

function findInvalidInputLiteralRanges(source) {
  const ranges = [];
  const regex = /AuthenticityError::InvalidInput\s*\(/g;
  let match;
  while ((match = regex.exec(source)) !== null) {
    const start = match.index + match[0].length;
    let index = start;
    let depth = 1;
    while (index < source.length && depth > 0) {
      const char = source[index];
      if (char === '"') {
        index += 1;
        while (index < source.length) {
          if (source[index] === "\\") index += 2;
          else if (source[index] === '"') {
            index += 1;
            break;
          } else index += 1;
        }
        continue;
      }
      if (char === "(") depth += 1;
      else if (char === ")") depth -= 1;
      index += 1;
    }
    ranges.push({ start, end: index - 1 });
  }
  return ranges;
}

function auditFragments({ oldFragments, currentFragments, tableFragments }) {
  const combined = new Map();
  for (const source of [currentFragments, tableFragments]) {
    for (const [segment, entry] of source) {
      const existing = combined.get(segment);
      if (existing) existing.count += entry.count;
      else combined.set(segment, { count: entry.count, origins: [...entry.origins] });
    }
  }
  return compareOldFragments(oldFragments, combined);
}

function git(args, options = {}) {
  const result = spawnSync("git", args, {
    cwd: root,
    encoding: options.encoding ?? "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (result.status !== 0) {
    fail(`git ${args.join(" ")} 失败：${(result.stderr || "").toString().trim()}`);
  }
  return result.stdout;
}

function fileExistsAtRef(ref, relative) {
  const result = spawnSync("git", ["cat-file", "-e", `${ref}:${relative}`], {
    cwd: root,
    encoding: "utf8",
  });
  return result.status === 0;
}

async function runMigrationAudit(baseRef, baseDirectory = root) {
  const ts = await loadTypescript();
  const changed = git(["diff", "--name-only", baseRef, "--", "src", "src-tauri/src"])
    .split(/\r?\n/)
    .map((line) => line.trim().replaceAll("\\", "/"))
    .filter((line) => /\.(rs|ts|tsx)$/.test(line));
  const oldFragments = new Map();
  for (const relative of changed) {
    if (isTestFile(relative)) continue;
    if (!fileExistsAtRef(baseRef, relative)) continue;
    if (relative.endsWith(".rs")) {
      const oldSource = git(["show", `${baseRef}:${relative}`])
        .replace(/\r\n/g, "\n");
      let prepared = stripRustTestItems(oldSource);
      prepared = maskRustLogMacros(prepared);
      prepared = maskRustFunction(prepared, "classify_legacy");
      prepared = maskRustCallArguments(prepared, MIGRATION_AUDIT_PROTOCOL_CALLS);
      for (const functionName of MIGRATION_AUDIT_PROTOCOL_FUNCTIONS) {
        prepared = maskRustFunction(prepared, functionName);
      }
      prepared = maskClassifierLiterals(prepared);
      prepared = maskRustErrorAttributes(prepared);
      const invalidInputRanges = findInvalidInputLiteralRanges(prepared);
      for (const literal of extractRustLiterals(prepared)) {
        if (MIGRATION_AUDIT_DYNAMIC_PROGRESS_LABELS.has(literal.content)) continue;
        const inInvalidInput = invalidInputRanges.some(
          (range) => literal.start >= range.start && literal.end <= range.end,
        );
        // 旧 AuthenticityError::InvalidInput 的 Display 统一带「参数无效：」前缀，
        // 新文案表把前缀并入每条最终文案，因此旧片段也按最终显示文本比对。
        const content = inInvalidInput ? `参数无效：${literal.content}` : literal.content;
        for (const segment of splitStaticSegments(content, RUST_PLACEHOLDER)) {
          multisetAdd(oldFragments, segment, `${relative}:${literal.line}`);
        }
      }
    } else {
      const oldSource = git(["show", `${baseRef}:${relative}`]).replace(/\r\n/g, "\n");
      for (const literal of extractTypescriptFragments(oldSource, relative, ts)) {
        for (const segment of splitStaticSegments(literal.content, TABLE_PLACEHOLDER)) {
          multisetAdd(oldFragments, segment, `${relative}:${literal.line}`);
        }
      }
    }
  }
  const { fragments: currentFragments, pathCounts, frontendKeyCounts } = extractCurrentSourceFragments(baseDirectory, ts);
  const zh = loadCatalog(SOURCE_LANGUAGE);
  if (zh.errors.length) fail(zh.errors.join("\n"));
  const referenceCounts = collectKeyReferenceCounts(pathCounts, zh.entries, frontendKeyCounts);
  const tableFragments = collectTableFragments(zh.entries, referenceCounts);
  const missing = auditFragments({ oldFragments, currentFragments, tableFragments });
  if (missing.length) {
    const details = missing
      .slice(0, 50)
      .map(
        (item) =>
          `- 缺少 zh 文案片段「${item.segment}」（${item.origins.join(", ")}，缺 ${item.missing} 处）`,
      );
    fail(`搬运逐字审计失败：\n${details.join("\n")}`);
  }
  return `migration audit passed: 旧源码 ${oldFragments.size} 个中文片段均已保留在当前源码或 zh-CN 文案表中。`;
}

// ---------------------------------------------------------------------------
// 未使用 key 报表（告警）
// ---------------------------------------------------------------------------

function rustKeyAccessPath(key) {
  const segments = key.split(".");
  const last = segments[segments.length - 1];
  const modules = segments
    .slice(0, -1)
    .map((segment) => {
      const ident = segment.replace(/-/g, "_");
      return /^(?:as|async|await|break|const|continue|crate|dyn|else|enum|extern|false|fn|for|if|impl|in|let|loop|match|mod|move|mut|pub|ref|return|self|Self|static|struct|super|trait|true|type|unsafe|use|where|while|abstract|become|box|do|final|macro|override|priv|typeof|unsized|virtual|yield|try|gen)$/.test(
        ident,
      )
        ? `r#${ident}`
        : ident;
    });
  const constIdent = last.replace(/-/g, "_").toUpperCase();
  return `keys::${modules.join("::")}::${constIdent}`;
}

function reportUnusedKeys(zhEntries, frontendKeys = new Set(), baseDirectory = root) {
  const sourceRoot = path.join(baseDirectory, "src-tauri", "src");
  const files = listFiles(sourceRoot, /\.rs$/).filter((full) => {
    const relative = toPosix(path.relative(sourceRoot, full));
    return !isTestFile(relative) && relative !== "i18n/keys.rs";
  });
  const combined = files.map((full) => fs.readFileSync(full, "utf8")).join("\n");
  const unused = [];
  for (const key of zhEntries.keys()) {
    if (combined.includes(rustKeyAccessPath(key))) continue;
    if (frontendKeys.has(key)) continue;
    unused.push(key);
  }
  return unused;
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

async function runChecks() {
  checkLanguageRegistry();
  const source = loadCatalog(SOURCE_LANGUAGE);
  if (source.errors.length) fail(source.errors.join("\n"));
  checkSourceCopyStyle(source);
  const counts = [[SOURCE_LANGUAGE, source.entries.size]];
  for (const language of TARGET_LANGUAGES) {
    const catalog = loadCatalog(language);
    checkCatalog(language, source, catalog);
    counts.push([language, catalog.entries.size]);
  }

  const keysCheck = spawnSync(process.execPath, [path.join(root, "tools", "ci", "gen-i18n-keys.mjs"), "--check"], {
    cwd: root,
    encoding: "utf8",
  });
  if (keysCheck.status !== 0) {
    fail((keysCheck.stderr || keysCheck.stdout || "gen-i18n-keys --check 失败").trim());
  }

  const violations = scanRustRepository();
  if (violations.length) {
    fail(`Rust 错误通道扫描失败：\n${violations.map((line) => `- ${line}`).join("\n")}`);
  }

  const { violations: frontendViolations, keyCounts: frontendKeyCounts } = await scanFrontendRepository();
  if (frontendViolations.length) {
    fail(`前端中文文案扫描失败：\n${frontendViolations.map((line) => `- ${line}`).join("\n")}`);
  }

  const unused = reportUnusedKeys(source.entries, new Set(frontendKeyCounts.keys()));
  const summary = counts.map(([language, count]) => `${language} ${count} 个 key`).join("，");
  console.log(`i18n 检查通过：${summary}。`);
  if (unused.length) {
    console.warn(`未使用 key 告警（${unused.length} 个）：${unused.slice(0, 20).join(", ")}${unused.length > 20 ? " …" : ""}`);
  }
}

async function selfTest() {
  // JSON 完整性样本
  const duplicate = findDuplicateKeys('{"errors.a.b":"x","errors.a.b":"y"}');
  if (duplicate.length !== 1) fail("self-test: 重复 key 未被检出");
  const valid = validateCatalogTable("zh-CN", "errors", '{"errors.a.b":"发生了{detail}"}');
  if (valid.errors.length) fail(`self-test: 合法文案表被拒绝：${valid.errors.join("; ")}`);
  const badKey = validateCatalogTable("zh-CN", "errors", '{"app.a.b":"文字"}');
  if (!badKey.errors.length) fail("self-test: 顶层段错误的 key 未被检出");
  const empty = validateCatalogTable("zh-CN", "errors", '{"errors.a.b":"  "}');
  if (!empty.errors.length) fail("self-test: 空值未被检出");
  let placeholderFailed = false;
  try {
    checkCatalog(
      "en-US",
      { entries: new Map([["errors.a.b", "值 {detail}"]]), errors: [] },
      { entries: new Map([["errors.a.b", "Value {other}"]]), errors: [] },
    );
  } catch {
    placeholderFailed = true;
  }
  if (!placeholderFailed) fail("self-test: 占位符不一致未被检出");
  let unpairedPluralFailed = false;
  try {
    checkCatalog(
      "en-US",
      { entries: new Map([["errors.a.count", "{count} 个"]]), errors: [] },
      { entries: new Map([["errors.a.count_one", "{count} item"]]), errors: [] },
    );
  } catch (error) {
    unpairedPluralFailed = error instanceof I18nCheckError && error.message.includes("复数变体");
  }
  if (!unpairedPluralFailed) fail("self-test: 未成对的复数变体未被检出");
  checkCatalog(
    "en-US",
    { entries: new Map([["errors.a.count", "{count} 个"]]), errors: [] },
    {
      entries: new Map([
        ["errors.a.count_one", "{count} item"],
        ["errors.a.count_other", "{count} items"],
      ]),
      errors: [],
    },
  );
  let untranslatedFailed = false;
  try {
    checkCatalog(
      "en-US",
      { entries: new Map([["errors.a.b", "值"], ["errors.c.d", "另一个值"]]), errors: [] },
      { entries: new Map([["errors.a.b", "Value"]]), errors: [] },
    );
  } catch (error) {
    untranslatedFailed = error instanceof I18nCheckError && error.message.includes("缺少译文");
  }
  if (!untranslatedFailed) fail("self-test: 目标语言缺少译文未被检出");
  const zhPlural = validateCatalogTable(SOURCE_LANGUAGE, "errors", '{"errors.a.count_one":"一条"}');
  if (!zhPlural.errors.some((line) => line.includes("复数变体只允许写在"))) {
    fail("self-test: 源语言里的复数变体未被检出");
  }
  const enPluralShape = validateCatalogTable("en-US", "errors", '{"errors.a.count_one":"{count} item"}');
  if (enPluralShape.errors.length) {
    fail(`self-test: 合法的 en-US 复数变体被拒绝：${enPluralShape.errors.join("; ")}`);
  }
  // 未登记为复数语言的目标语言写复数变体时同样要被拒。探针语言从登记表里取，
  // 这样以后再加一门非复数语言（或给某门语言开启复数）时不必回来改这里。
  const nonPluralProbe = TARGET_LANGUAGES.find((language) => !PLURAL_LANGUAGES.has(language));
  if (!nonPluralProbe) {
    fail("self-test: 需要一个未登记为复数语言的目标语言做探针");
  } else {
    const probe = validateCatalogTable(
      nonPluralProbe,
      "errors",
      JSON.stringify({ "errors.a.count_one": "1" }),
    );
    if (!probe.errors.some((line) => line.includes("复数变体只允许写在"))) {
      fail(`self-test: 非复数语言（${nonPluralProbe}）的复数变体未被检出`);
    }
  }

  // 源语言风格守门样本：该拦的要拦，容易误报的写法不能拦。
  const styleHits = [
    ["errors.a.b", "缺少载荷", "载荷"],
    ["errors.a.b", "检测到孤儿文件", "孤儿"],
    ["errors.a.b", "参数无效：名称不能为空", "参数无效："],
    ["settings.a.b", "已转到库内", "转到库内"],
    ["settings.a.b", "打开“设置”", "弯引号"],
    ["errors.a.b", "无法还原到上一版本", "还原"],
    ["errors.a.b", "请先检查这个文件夹", "这个"],
    ["errors.a.b", "该作品还没完成升级", "还没"],
    ["errors.a.b", "稍后会自动重试吧", "语气词"],
    ["errors.a.b", "你可以重新选择", "第二人称"],
    ["errors.a.b", "无法读取 chunk 文件", "chunk"],
  ];
  for (const [key, value, expect] of styleHits) {
    if (!zhStyleIssues(key, value).some((line) => line.includes(expect))) {
      fail(`self-test: 源语言风格规则未检出「${expect}」`);
    }
  }
  const styleClean = [
    ["errors.a.b", "仅支持 PNG、JPEG 原图，尺寸至少 96×96 像素"],
    ["library.sidebar.title", "作品库"],
    ["app.window.maximize-or-restore", "最大化或还原"],
    ["settings.a.b", "仓库内已有同名文件夹"],
    ["settings.a.b", "该作品的数据库不可用，请先检查此路径"],
    ["settings.a.b", "尚未配置仓库，暂无备份记录，该当重试"],
    ["app.storage.branch-summary", "快照 {snapshot} · 增量 {delta} · 成品 {finalArtifact} · 认证 {certification}"],
    ["settings.general.language-en-us", "English"],
    ["settings.pin-board.manual.key.a", "A"],
    ["errors.library.upgrade.mod.invalid-action", "--upgrade-decision 只接受 status/build/rollback/continue，收到 {other}"],
    ["history.a.b", "停止编辑约 1.5 秒后自动保存（{count} 个）"],
  ];
  for (const [key, value] of styleClean) {
    const issues = zhStyleIssues(key, value);
    if (issues.length) fail(`self-test: 合规的中文文案被拒绝：${key} → ${issues.join("; ")}`);
  }

  // Rust 通道扫描样本
  const cleanSource = [
    'fn demo() -> Result<(), AppError> {',
    '    log::warn!("日志中文允许保留");',
    '    Err(AppError::internal(keys::errors::common::UNKNOWN))',
    '}',
  ].join("\n");
  if (scanRustChannel(maskRustLogMacros(cleanSource), "demo.rs").length !== 0) {
    fail("self-test: 合法 Rust 样本被误报");
  }
  const badSource = [
    'fn bad() -> Result<(), String> { Ok(()) }',
    'fn classify() { if text.contains("中文") {} }',
    'fn legacy() { classify_legacy(); from_legacy(); }',
    'fn err() { let _ = AppError::invalid_input("中文字面量"); }',
    'fn progress_text() { progress("正在复制", 1, 2); }',
    'fn progress_format() { progress(&format!("正在复制 {}", 1), 1, 2); }',
    'fn marker() { interlock.stage("事务已写入"); }',
    'fn state() { if self_check == Some("passed") {} }',
    'fn notes() { report.notes.push(format!("中文说明")); }',
    'fn equal() { if label == "中文" {} }',
    'fn multiline_progress() {',
    '    progress(',
    '        &format!("跨行进度 {}", 1),',
    '        1,',
    '        2,',
    '    );',
    '}',
    'fn multiline_equal() {',
    '    if label ==',
    '        "中文" {}',
    '}',
    'fn multiline_reason() {',
    '    let failure = Failure {',
    '        reason: UiText::legacy(',
    '            "中文兜底",',
    '        ),',
    '    };',
    '}',
    'fn multiline_notes() {',
    '    report.notes.push(',
    '        format!("跨行说明"),',
    '    );',
    '}',
  ].join("\n");
  const stageTwoViolations = scanRustStageTwo(maskRustLogMacros(badSource), "bad.rs");
  if (stageTwoViolations.length < 9) {
    fail("self-test: 阶段二违规样本未全部检出");
  }
  if (scanRustChannel(badSource, "bad.rs").length < 4) {
    fail("self-test: Rust 违规样本未全部检出");
  }
  const withTest = ['#[cfg(test)]', 'mod tests {', '    fn t() { assert!("中文".contains("中")); }', '}'].join("\n");
  if (scanRustChannel(maskRustLogMacros(stripRustTestItems(withTest)), "with_test.rs").length !== 0) {
    fail("self-test: 测试项未被豁免");
  }

  // 搬运审计样本
  const oldSource = 'fn f() { format!("无法读取 {}：{}", path, error) }';
  // 清理旧源码里的分类启发式（contains 等）不属于用户文案。
  const oldPrepared = maskClassifierLiterals(stripRustTestItems(oldSource));
  const oldFragments = new Map();
  for (const literal of extractRustLiterals(oldPrepared)) {
    for (const segment of splitStaticSegments(literal.content, RUST_PLACEHOLDER)) {
      multisetAdd(oldFragments, segment, "old.rs:1");
    }
  }
  const table = new Map([["errors.test.read", "无法读取 {path}：{error}"]]);
  const tableFragments = collectTableFragments(table);
  const emptyCurrent = new Map();
  if (auditFragments({ oldFragments, currentFragments: emptyCurrent, tableFragments }).length !== 0) {
    fail("self-test: 合法搬运样例审计失败");
  }
  const mutated = collectTableFragments(new Map([["errors.test.read", "无法读取 {path}。{error}"]]));
  if (auditFragments({ oldFragments, currentFragments: emptyCurrent, tableFragments: mutated }).length === 0) {
    fail("self-test: 改字后的 zh 文案未被审计检出");
  }

  // 前端 AST 中文扫描样本
  const ts = await loadTypescript();
  if (ts) {
    const cleanTsx = [
      'import { t } from "./i18n";',
      '// 注释中文允许',
      'const label = t("common.ok");',
      'console.log("控制台日志中文允许");',
      'function fail() { throw new Error("开发者错误中文允许"); }',
      'export function View() { return <div title={label}>{t("common.title")}</div>; }',
    ].join("\n");
    if (scanFrontendSource(cleanTsx, "src/demo.tsx", ts).length !== 0) {
      fail("self-test: 合法前端样本被误报");
    }
    const badTsx = [
      'export function View() { return <div title="中文属性">中文文本</div>; }',
      'const message = "中文字符串";',
      'const template = `中文模板 ${message}`;',
    ].join("\n");
    if (scanFrontendSource(badTsx, "src/bad.tsx", ts).length < 4) {
      fail("self-test: 前端硬编码中文样本未全部检出");
    }
    if (scanFrontendSource(badTsx, "src/bad.test.tsx", ts).length !== 0) {
      fail("self-test: 前端测试文件未被豁免");
    }
    if (scanFrontendSource('const x = "中文";', "src/shared/diagnostics.ts", ts).length !== 0) {
      fail("self-test: 前端登记例外文件未被豁免");
    }
    if (scanFrontendSource('diagnosticsLog("info", "诊断日志正文允许");', "src/demo.ts", ts).length !== 0) {
      fail("self-test: 诊断日志调用被误报");
    }
    if (scanFrontendSource('log("未登记的日志函数不豁免");', "src/demo.ts", ts).length !== 1) {
      fail("self-test: 未豁免的普通调用中文未被检出");
    }
    // 内联英文字面量：没走文案表的界面文字要拦住，不译清单里的词与插值不能误报。
    const inlineLatinTsx = [
      'export function View() {',
      '  return <div title="Chunk size">Checkpoint <span>HEAD</span></div>;',
      '}',
    ].join("\n");
    if (scanFrontendSource(inlineLatinTsx, "src/demo.tsx", ts).length !== 3) {
      fail("self-test: 组件内联英文字面量样本未全部检出");
    }
    const inlineLatinCleanTsx = [
      'export function View() {',
      '  return <div title={label}>C2PA {t("common.title")} · TrustMark ID · ES256 · v2</div>;',
      '}',
    ].join("\n");
    if (scanFrontendSource(inlineLatinCleanTsx, "src/demo.tsx", ts).length !== 0) {
      fail("self-test: 不译清单与插值被误报为内联英文");
    }
    // 登记例外只放行那一行原文：同文件里的其它英文仍要拦住，法律文本也不会被顺带放过。
    const exemptFile = "src/app/settings/GeneralSettingsPage.tsx";
    const exemptTsx = [
      'export function View() {',
      '  return <div><small>Copyright 2026 ACSProgram · GPL-3.0-only</small><span>Version notes</span></div>;',
      '}',
    ].join("\n");
    if (scanFrontendSource(exemptTsx, exemptFile, ts).length !== 1) {
      fail("self-test: 内联英文例外登记放行范围不对");
    }
    if (scanFrontendSource(exemptTsx, "src/app/settings/OtherPage.tsx", ts).length !== 2) {
      fail("self-test: 内联英文例外被跨文件复用");
    }
    const keyCounts = new Map();
    collectFrontendKeyLiterals('const k = t("common.ok"); const m = { key: "common.ok" }; const x = "not a key";', "src/demo.ts", ts, keyCounts);
    if ((keyCounts.get("common.ok") ?? 0) !== 2 || keyCounts.size !== 1) {
      fail("self-test: 前端 key 引用计数不准确");
    }
  }
  console.log("check-i18n self-test 通过。");
}

async function main() {
  const args = process.argv.slice(2);
  if (args.includes("--self-test")) {
    await selfTest();
    return;
  }
  const auditIndex = args.indexOf("--migration-audit");
  if (auditIndex !== -1) {
    const baseRef = args[auditIndex + 1];
    if (!baseRef) fail("--migration-audit 需要提供 base-ref");
    console.log(await runMigrationAudit(baseRef));
    return;
  }
  await runChecks();
}

main().catch((error) => {
  if (error instanceof I18nCheckError) {
    console.error(error.message);
  } else {
    console.error(error.stack || error);
  }
  process.exit(1);
});