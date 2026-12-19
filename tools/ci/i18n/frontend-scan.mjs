import fs from "node:fs";
import path from "node:path";
import {
  fail, toPosix, listFiles, normalizeText, hasCjk,
  FRONTEND_FILE_EXEMPTIONS, loadTypescript, root, SOURCE_LANGUAGE,
} from "./shared.mjs";
import { loadCatalog } from "./catalogs.mjs";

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

const INLINE_LATIN_FIELDS = new Set([
  "label", "title", "description", "message", "placeholder", "alt", "summary", "hint",
]);

function enclosingJsxExpressionValue(node, ts) {
  // 只认真正会渲染到 JSX 里的字面量：直挂表达式子节点、三元分支、逻辑表达式
  // （`&&` 右侧、`||` / `??` 两侧）或括号包裹的结果。比较条件里的字面量是逻辑值，
  // 不是界面文案。
  let current = node;
  let parent = node.parent;
  while (parent) {
    if (ts.isParenthesizedExpression(parent)) {
      current = parent;
      parent = parent.parent;
      continue;
    }
    if (ts.isConditionalExpression(parent)) {
      if (parent.condition === current) return null;
      current = parent;
      parent = parent.parent;
      continue;
    }
    if (ts.isBinaryExpression(parent)) {
      const operator = parent.operatorToken.kind;
      if (operator === ts.SyntaxKind.AmpersandAmpersandToken) {
        if (parent.right !== current) return null;
        current = parent;
        parent = parent.parent;
        continue;
      }
      if (operator === ts.SyntaxKind.BarBarToken || operator === ts.SyntaxKind.QuestionQuestionToken) {
        current = parent;
        parent = parent.parent;
        continue;
      }
      return null;
    }
    if (ts.isJsxExpression(parent)) return parent.expression === current ? parent : null;
    return null;
  }
  return null;
}

function isJsxExpressionChildLiteral(node, ts) {
  const jsxExpression = enclosingJsxExpressionValue(node, ts);
  const parent = jsxExpression?.parent;
  return Boolean(parent && (ts.isJsxElement(parent) || ts.isJsxFragment(parent)));
}

function isJsxAttributeExpressionValue(node, ts) {
  const jsxExpression = enclosingJsxExpressionValue(node, ts);
  const parent = jsxExpression?.parent;
  return Boolean(
    parent &&
      ts.isJsxAttribute(parent) &&
      INLINE_LATIN_ATTRIBUTES.has(parent.name.getText()),
  );
}

function renderedJsxLiteralKind(node, ts) {
  if (isJsxExpressionChildLiteral(node, ts)) return "JSX 表达式子节点";
  if (isJsxAttributeExpressionValue(node, ts)) return "JSX 属性表达式";
  return null;
}

function propertyNameText(name, ts) {
  if (ts.isIdentifier(name)) return name.text;
  if (ts.isStringLiteral(name) || ts.isNoSubstitutionTemplateLiteral(name)) return name.text;
  return null;
}

function isFlatKeyLiteral(text) {
  return /^[a-z][a-z0-9-]*(?:\.[a-z][a-z0-9-]*)+$/.test(text);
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
      const hasChineseQuasi = quasis.some((quasi) => hasCjk(quasi.text));
      if (hasChineseQuasi && !isFrontendDeveloperContext(node, ts)) {
        report(node, "模板字符串仍含硬编码中文");
      } else if (!hasChineseQuasi) {
        const rendered = renderedJsxLiteralKind(node, ts);
        const staticText = quasis.map((quasi) => quasi.text).join(" ");
        const latin = rendered ? inlineLatinIssue(staticText) : null;
        if (latin && !isInlineLatinExempt(relative, staticText)) {
          report(node, `${rendered}含未登记的英文单词，界面文案要走文案表（${latin.join(", ")}）`);
        }
      }
      for (const span of node.templateSpans) visit(span.expression);
      return;
    }
    if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
      if (hasCjk(node.text) && !isFrontendDeveloperContext(node, ts)) {
        report(node, "字符串字面量仍含硬编码中文");
      } else if (isJsxExpressionChildLiteral(node, ts) && !hasCjk(node.text) && !isFlatKeyLiteral(node.text)) {
        const latin = inlineLatinIssue(node.text);
        if (latin && !isInlineLatinExempt(relative, node.text)) {
          report(node, `JSX 表达式子节点含未登记的英文单词，界面文案要走文案表（${latin.join(", ")}）`);
        }
      } else if (isJsxAttributeExpressionValue(node, ts) && !hasCjk(node.text) && !isFlatKeyLiteral(node.text)) {
        const latin = inlineLatinIssue(node.text);
        if (latin && !isInlineLatinExempt(relative, node.text)) {
          report(node, `JSX 属性表达式含未登记的英文单词，界面文案要走文案表（${latin.join(", ")}）`);
        }
      }
      return;
    }
    if (ts.isPropertyAssignment(node)) {
      const name = propertyNameText(node.name, ts);
      if (name && INLINE_LATIN_FIELDS.has(name)) {
        const initializer = node.initializer;
        if ((ts.isStringLiteral(initializer) || ts.isNoSubstitutionTemplateLiteral(initializer)) && !isFlatKeyLiteral(initializer.text)) {
          const latin = inlineLatinIssue(initializer.text);
          if (latin && !isInlineLatinExempt(relative, initializer.text)) {
            report(node, `界面字段 ${name} 含未登记的英文单词，界面文案要走文案表（${latin.join(", ")}）`);
          }
        }
      }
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
      const literal = initializer && ts.isStringLiteral(initializer) ? initializer : null;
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
  const knownKeys = new Set(loadCatalog(SOURCE_LANGUAGE).entries.keys());
  for (const full of listFiles(sourceRoot, /\.(ts|tsx)$/)) {
    const relative = toPosix(path.relative(baseDirectory, full));
    if (isFrontendExcluded(relative)) continue;
    const source = fs.readFileSync(full, "utf8").replace(/\r\n/g, "\n");
    violations.push(...scanFrontendSource(source, relative, ts));
    collectFrontendKeyLiterals(source, relative, ts, keyCounts, knownKeys);
  }
  return { violations, keyCounts };
}

function collectFrontendKeyLiterals(source, relative, ts, counts, knownKeys = null) {
  if (!ts || isFrontendExcluded(relative)) return;
  const kind = relative.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
  const sourceFile = ts.createSourceFile(relative, source, ts.ScriptTarget.Latest, true, kind);
  const visit = (node) => {
    if (
      (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) &&
      isFlatKeyLiteral(node.text) &&
      (knownKeys ? knownKeys.has(node.text) : true)
    ) {
      counts.set(node.text, (counts.get(node.text) ?? 0) + 1);
    }
    ts.forEachChild(node, visit);
  };
  visit(sourceFile);
}
export {
  isFrontendExcluded, scanFrontendSource, scanFrontendRepository,
  collectFrontendKeyLiterals,
};

