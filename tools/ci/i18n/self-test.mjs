import { fail, I18nCheckError, SOURCE_LANGUAGE, TARGET_LANGUAGES, PLURAL_LANGUAGES, loadTypescript } from "./shared.mjs";
import { findDuplicateKeys, validateCatalogTable, checkCatalog } from "./catalogs.mjs";
import { zhStyleIssues } from "./style.mjs";
import { scanRustChannel, scanRustStageTwo, maskRustLogMacros, stripRustTestItems, maskClassifierLiterals, extractRustLiterals } from "./rust-scan.mjs";
import { scanFrontendSource, collectFrontendKeyLiterals } from "./frontend-scan.mjs";
import { splitStaticSegments, multisetAdd, collectTableFragments, auditFragments, RUST_PLACEHOLDER } from "./audit.mjs";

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
      { entries: new Map([["errors.a.b", "Value {caller}"]]), errors: [] },
    );
  } catch {
    placeholderFailed = true;
  }
  if (!placeholderFailed) fail("self-test: 占位符不一致未被检出");
  if (findDuplicateKeys('{"a":1,"a":2}').length === 0) fail("self-test: 重复 key 未被检出");
  const msgKey = validateCatalogTable("zh-CN", "errors", '{"errors.a.msg-12":"编号 key"}').errors;
  if (!msgKey.some((line) => line.includes("自动编号"))) fail("self-test: msg-N 编号 key 未被检出");
  const positional = validateCatalogTable("zh-CN", "errors", '{"errors.a.b":"值 {value}"}').errors;
  if (!positional.some((line) => line.includes("位置化参数名"))) fail("self-test: 位置参数 {value} 未被检出");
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
  const labelParamBad = [
    'fn label_arg() {',
    '    let _ = AppError::internal(keys::errors::common::UNKNOWN).with_param("operation", "导入");',
    '    validate_storage_root_candidate(root, value, "重新定位");',
    '}',
  ].join("\n");
  if (scanRustStageTwo(labelParamBad, "bad.rs").length !== 2) {
    fail("self-test: label/operation 参数里的中文字面量未被检出");
  }
  const labelParamClean = [
    'fn label_arg() {',
    '    let _ = AppError::internal(keys::errors::common::UNKNOWN)',
    '        .with_text_param("operation", &UiText::keyed(keys::common::label::IMPORT));',
    '    validate_storage_root_candidate(root, value, keys::common::label::IMPORT);',
    '}',
  ].join("\n");
  if (scanRustStageTwo(labelParamClean, "ok.rs").length !== 0) {
    fail("self-test: 合规的 label/operation 参数被误报");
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
    const inlineLatinLogicalTsx = [
      'export function View({ count }: { count: number }) {',
      '  const cond = true;',
      '  return <div>{cond && "Download"}{cond || "Retry"}{`${count} files`}</div>;',
      '}',
      'const field = { "title": "Download" };',
    ].join("\n");
    if (scanFrontendSource(inlineLatinLogicalTsx, "src/demo.tsx", ts).length !== 4) {
      fail("self-test: 逻辑表达式、模板子节点与字符串属性名里的内联英文未被检出");
    }
    const inlineLatinLogicalCleanTsx = [
      'export function View({ cond }: { cond: boolean }) {',
      '  return <div>{cond && t("common.title")}{cond || t("common.other")}</div>;',
      '}',
      'const field = { "title": "common.title" };',
      'export function Kind({ kind }: { kind: string }) {',
      '  return <div>{kind === "group" ? t("library.overview.kind-group") : t("library.overview.kind-artwork")}</div>;',
      '}',
    ].join("\n");
    if (scanFrontendSource(inlineLatinLogicalCleanTsx, "src/demo.tsx", ts).length !== 0) {
      fail("self-test: 合规的逻辑表达式与字符串属性名被误报");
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
    collectFrontendKeyLiterals('const k = t("common.ok"); const m = { key: "common.ok" }; const x = "not a key";', "src/demo.ts", ts, keyCounts, new Set(["common.ok"]));
    if ((keyCounts.get("common.ok") ?? 0) !== 2 || keyCounts.size !== 1) {
      fail("self-test: 前端 key 引用计数不准确");
    }
  }
  console.log("check-i18n self-test 通过。");
}

export { selfTest };
