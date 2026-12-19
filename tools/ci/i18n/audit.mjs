import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import {
  root, fail, isTestFile, listFiles, toPosix, hasCjk, normalizeText, loadTypescript,
  SOURCE_LANGUAGE, RUST_FUNCTION_EXEMPTIONS,
} from "./shared.mjs";
import {
  stripRustTestItems, maskRustFunction, maskRustLogMacros, extractRustLiterals,
  maskClassifierLiterals, maskRustErrorAttributes, prepareRustProduction,
} from "./rust-scan.mjs";
import { collectFrontendKeyLiterals } from "./frontend-scan.mjs";
import { loadCatalog, rustKeyAccessPath } from "./catalogs.mjs";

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
  const knownKeys = new Set(loadCatalog(SOURCE_LANGUAGE).entries.keys());
  const frontRoot = path.join(baseDirectory, "src");
  for (const full of listFiles(frontRoot, /\.(ts|tsx)$/)) {
    const relative = toPosix(path.relative(baseDirectory, full));
    if (/\.(test|spec)\.(ts|tsx)$/.test(relative)) continue;
    const source = fs.readFileSync(full, "utf8").replace(/\r\n/g, "\n");
    collectFrontendKeyLiterals(source, relative, ts, frontendKeyCounts, knownKeys);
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
export { runMigrationAudit, splitStaticSegments, collectTableFragments, auditFragments, multisetAdd };
export { extractRustLiterals, extractTypescriptFragments, RUST_PLACEHOLDER, TABLE_PLACEHOLDER };
