#!/usr/bin/env node
// 文案表与通道守门入口：规则拆在 tools/ci/i18n/ 下的 catalogs / style / rust-scan /
// frontend-scan / audit / self-test 模块，本文件只保留命令入口与退出码。
import { spawnSync } from "node:child_process";
import path from "node:path";
import process from "node:process";
import { I18nCheckError, fail, root, SOURCE_LANGUAGE, TARGET_LANGUAGES } from "./i18n/shared.mjs";
import { checkLanguageRegistry, loadCatalog, checkCatalog, reportUnusedKeys } from "./i18n/catalogs.mjs";
import { checkSourceCopyStyle } from "./i18n/style.mjs";
import { scanRustRepository } from "./i18n/rust-scan.mjs";
import { scanFrontendRepository } from "./i18n/frontend-scan.mjs";
import { runMigrationAudit } from "./i18n/audit.mjs";
import { selfTest } from "./i18n/self-test.mjs";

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
