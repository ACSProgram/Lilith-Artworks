import fs from "node:fs";
import path from "node:path";
import {
  LANGUAGES, SOURCE_LANGUAGE, TARGET_LANGUAGES, PLURAL_LANGUAGES, fail,
  toPosix, isTestFile, listFiles, localeDirectory, frontendMessagesFile,
  rustLocaleModuleFile, catalogFiles, root,
} from "./shared.mjs";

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
    if (/^msg-\d+$/.test(segment)) {
      return `key 段 ${segment} 禁止自动编号，改用语义化名称：${key}`;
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
    if (/^(?:value|value\d+|other)$/.test(name)) {
      return { error: `占位符 {${name}} 是位置化参数名，改用有语义的名称` };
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
export {
  findDuplicateKeys, keyFormatError, placeholdersOf, validateCatalogTable, loadCatalog,
  baseKeyOf, checkCatalog, checkLanguageRegistry, rustKeyAccessPath, reportUnusedKeys,
};
