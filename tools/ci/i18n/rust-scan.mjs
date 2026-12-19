import fs from "node:fs";
import path from "node:path";
import {
  RUST_STRING_CLASSIFIERS, RUST_LEGACY_IDENTIFIERS, RUST_PROGRESS_CALL, RUST_STAGE_CALL,
  RUST_STAGE_TWO_FIELDS, RUST_STAGE_TWO_SELF_CHECK, RUST_STRING_PUSH,
  RUST_CHINESE_EQUALITY_GLOBAL, CHINESE_STRING_LITERAL, CJK,
  RUST_FUNCTION_EXEMPTIONS, listFiles, toPosix, isTestFile, hasCjk, root,
} from "./shared.mjs";

// ---------------------------------------------------------------------------

function stripRustLineNoise(line) {
  // 仅用于数花括号：去掉行注释与字符串/字符字面量内容。
  return line
    .replace(/\/\/.*$/, "")
    .replace(/"(?:\\.|[^"\\])*"/g, '""')
    .replace(/'(?:\\.|[^'\\])'/g, "''");
}

// 扫描 Rust 源码里的字符串、字符与注释，返回其后第一个有效代码位置。
function skipRustLiteralOrComment(source, index) {
  const ch = source[index];
  if (ch === "/" && source[index + 1] === "/") {
    const newline = source.indexOf("\n", index);
    return newline === -1 ? source.length : newline + 1;
  }
  if (ch === "/" && source[index + 1] === "*") {
    let depth = 1;
    let cursor = index + 2;
    while (cursor < source.length && depth > 0) {
      if (source[cursor] === "/" && source[cursor + 1] === "*") {
        depth += 1;
        cursor += 2;
      } else if (source[cursor] === "*" && source[cursor + 1] === "/") {
        depth -= 1;
        cursor += 2;
      } else {
        cursor += 1;
      }
    }
    return cursor;
  }
  // 原始字符串：r"..."、r#"..."#、br#"..."#，按井号个数配对结束符。
  let rawStart = index;
  if (ch === "b" && source[index + 1] === "r") rawStart = index + 1;
  if (source[rawStart] === "r") {
    let hashes = 0;
    let cursor = rawStart + 1;
    while (source[cursor] === "#") {
      hashes += 1;
      cursor += 1;
    }
    if (source[cursor] === '"') {
      const closing = '"' + "#".repeat(hashes);
      const finish = source.indexOf(closing, cursor + 1);
      return finish === -1 ? source.length : finish + closing.length;
    }
  }
  if (ch === '"') {
    let cursor = index + 1;
    while (cursor < source.length) {
      if (source[cursor] === "\\") cursor += 2;
      else if (source[cursor] === '"') return cursor + 1;
      else cursor += 1;
    }
    return source.length;
  }
  return index;
}

// 剥离 `#[cfg(test)]` 标记的测试项：用括号配对找到整个项的结尾（函数/模块的平衡花括号，
// 或 `use`/`const` 的分号），而不是按行数或行尾花括号估计。被剥离的字符换成空白，
// 保留原有换行，行号不漂移。
function stripRustTestItems(source) {
  const markers = [...source.matchAll(/^[ \t]*#\[cfg\(test\)\]/gm)];
  if (!markers.length) return source;
  const chars = [...source];
  const blank = (from, to) => {
    for (let i = from; i < to; i += 1) if (chars[i] !== "\n" && chars[i] !== "\r") chars[i] = " ";
  };
  for (const marker of markers) {
    const start = marker.index;
    if (chars[start] === " ") continue;
    let cursor = start + marker[0].length;
    let depth = 0;
    let seenBrace = false;
    while (cursor < source.length) {
      const ch = source[cursor];
      if (ch === '"' || ch === "'" || (ch === "r" && /[r#"]/.test(source[cursor + 1] ?? ""))) {
        const next = skipRustLiteralOrComment(source, cursor);
        if (next > cursor) {
          cursor = next;
          continue;
        }
      }
      if (ch === "/" && (source[cursor + 1] === "/" || source[cursor + 1] === "*")) {
        cursor = skipRustLiteralOrComment(source, cursor);
        continue;
      }
      if (ch === "{") {
        seenBrace = true;
        depth += 1;
      } else if (ch === "}") {
        depth -= 1;
        if (seenBrace && depth === 0) {
          cursor += 1;
          break;
        }
      } else if (ch === ";" && !seenBrace && depth === 0) {
        cursor += 1;
        break;
      }
      cursor += 1;
    }
    blank(start, cursor);
  }
  return chars.join("");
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
  // label / operation 参数会嵌进三语模板：传中文字面量会让英日文界面夹带中文。
  for (const call of findCallArguments(source, /\.with_(?:text_)?param\s*\(/g)) {
    if (/^\s*"(?:label|operation)"\s*,/.test(call.args) && CHINESE_STRING_LITERAL.test(call.args)) {
      violations.push(`${relative}:${call.line}: label/operation 参数仍传中文字面量（应传 UiKey / keyed UiText）`);
    }
  }
  for (const call of findCallArguments(source, /\bvalidate_storage_root_candidate\s*\(/g)) {
    if (CHINESE_STRING_LITERAL.test(call.args)) {
      violations.push(`${relative}:${call.line}: 作品根校验的 operation 参数仍传中文字面量（应传 UiKey）`);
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
function maskRustErrorAttributes(source) {
  return source.replace(/^\s*#\[error\("[^"]*"\)\]\s*$/gm, "");
}

function maskClassifierLiterals(source) {
  return source.replace(
    /\.(?:contains|starts_with|ends_with|trim_start_matches)\s*\(\s*"(?:\\.|[^"\\])*"/g,
    (match) => match.replace(/"(?:\\.|[^"\\])*"/, '""'),
  );
}

export {
  stripRustLineNoise, stripRustTestItems, maskRustFunction, maskRustLogMacros,
  extractRustLiterals, prepareRustProduction,
  maskClassifierLiterals, maskRustErrorAttributes,
  scanRustStageTwo, scanRustChannel, scanRustRepository,
};


