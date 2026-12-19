import { fail } from "./shared.mjs";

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
  ["库内", /(?<![仓品作])库内/, "仓库内"],
  ["库外", /(?<![仓品作])库外/, "仓库外"],
  // 语域：界面取书面中性，不写口语的语气词与第二人称。
  ["句末语气词", /[吧呢哦嘛呀啦](?=[。！？、；：」』）)]|$)/, "句末语气词，删掉"],
  ["第二人称", /[你您]/, "删掉第二人称，改成名词主语或无主句"],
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
  // 技术诊断里的格式术语、模型文件名与命令行选项取值（原样展示，不译）。
  "CBOR", "encoder_Q.onnx", "decoder_Q.onnx", "magic", "u32", "u64",
  "CSFC", "Exta", "Foot", "tile",
  "snapshot", "delta", "DATA", "COPY", "min", "avg", "max",
  "workspace", "chunk-format", "true", "false", "x", "y", "w", "h",
  "upgrade-repository", "move-node", "ids", "index", "trash-node",
  "import-board-images", "paths", "spec", "board", "geometry", "geometry-hex",
]);

/** 按 key 放行个案：右列的词在该条里是正确写法。 */
const ZH_STYLE_EXEMPTIONS = new Map([
  ["library.sidebar.title", ["作品库"]],
  ["library.trash.confirm.description-with-external-lead", ["作品库"]],
  ["app.window.maximize-or-restore", ["还原"]],
  // 命令行参数与它的取值是用户要照着敲的实名。
  ["errors.library.upgrade.mod.invalid-action", ["upgrade-decision", "status", "build", "rollback", "continue"]],
]);

/** 按 key 整体放行：整条文案是命令行用法说明，选项与子命令实名原样保留。 */
const ZH_KEY_EXEMPTIONS = new Set(["errors.headless.usage"]);

/** 按 key 放行的句式规则：用语域名登记，不依赖正则源码文本。 */
const ZH_PATTERN_EXEMPTIONS = new Map([["app.window.maximize-or-restore", ["库内"]]]);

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
  if (ZH_KEY_EXEMPTIONS.has(key)) return [];
  const exempt = ZH_STYLE_EXEMPTIONS.get(key) || [];
  const visible = value.replace(/\{[^{}]*\}/g, " ");
  const issues = [];
  for (const [term, hint] of ZH_BANNED_TERMS) {
    if (exempt.includes(term) || !visible.includes(term)) continue;
    issues.push(`${key}: 「${term}」→ ${hint}`);
  }
  const patternExempt = ZH_PATTERN_EXEMPTIONS.get(key) || [];
  for (const [name, pattern, hint] of ZH_BANNED_PATTERNS) {
    if (patternExempt.includes(name)) continue;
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

export { zhStyleIssues, checkSourceCopyStyle, ZH_STYLE_EXEMPTIONS };
