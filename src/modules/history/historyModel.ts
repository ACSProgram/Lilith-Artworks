import type { ArtworkBranch, ArtworkHistory, CheckMode, HistoryNode, NodeVerifyIssue } from "./types";
import { isMachineNodeTitle } from "./historyDefaultTitles";
import { sameUiText, t } from "../../shared/i18n/index";

/** 历史页的两个视图。页面切换状态与预览 hook 共用同一个联合类型。 */
export type HistoryViewMode = "overview" | "branch";

/**
 * 节点卡片宽度的允许范围，单位像素。
 *
 * 总览的滑条用它限定可选值，`HistoryModule` 用它夹紧 `localStorage` 里读回的旧值；
 * 两处必须一致，否则滑条会显示一个存不进去的宽度。
 */
export const HISTORY_NODE_WIDTH_MIN = 220;
export const HISTORY_NODE_WIDTH_MAX = 420;

export interface HistoryTreeNode {
  node: HistoryNode;
  children: HistoryTreeNode[];
}

export function buildHistoryTree(nodes: HistoryNode[]): HistoryTreeNode[] {
  const byParent = new Map<string | null, HistoryNode[]>();
  for (const node of nodes) {
    byParent.set(node.parentId, [...(byParent.get(node.parentId) ?? []), node]);
  }
  const visit = (parentId: string | null): HistoryTreeNode[] =>
    (byParent.get(parentId) ?? [])
      .sort((left, right) => left.createdMs - right.createdMs)
      .map((node) => ({ node, children: visit(node.id) }));
  return visit(null);
}

export function buildBranchLine(nodes: HistoryNode[], headId: string | null): HistoryNode[] {
  const byId = new Map(nodes.map((node) => [node.id, node]));
  const result: HistoryNode[] = [];
  let cursor = headId;
  while (cursor) {
    const node = byId.get(cursor);
    if (!node) break;
    result.push(node);
    cursor = node.parentId;
  }
  return result.reverse();
}

export function branchesContainingNode(history: ArtworkHistory, nodeId: string): ArtworkBranch[] {
  const byId = new Map(history.nodes.map((node) => [node.id, node]));
  return history.branches.filter((branch) => {
    let cursor = branch.headHistoryId;
    while (cursor) {
      if (cursor === nodeId) return true;
      cursor = byId.get(cursor)?.parentId ?? null;
    }
    return false;
  });
}

/** 与 `backup::worker::run_backup` 的 `MAX_TITLE_CHARS` 保持一致。 */
const MAX_TITLE_CHARS = 160;

/**
 * 判断节点标题是否已被人工改名。
 *
 * 节点标题只有两个写入点：提交时按 `note`/`commitKind` 生成默认标题
 * （`backup::worker::run_backup_with_locale`），以及 `rename_history_node` 直接改写
 * `title`。把 `title` 与推导出的默认标题比对即可得出结论，不需要为此
 * 在 schema 或 DTO 里增加标记字段。
 *
 * 默认标题的语言在写入时确定：中文界面下建的自动备份叫「自动备份」，英文界面下叫
 * "Automatic backup"。因此这里比对的是三语默认值的集合，而不是单一中文常量；存量行
 * 读出什么就按什么判断，不做迁移也不做显示端改写。
 */
export function isRenamedNode(node: HistoryNode): boolean {
  const note = node.note.trim();
  if (note) return node.title !== Array.from(note).slice(0, MAX_TITLE_CHARS).join("");
  return !isMachineNodeTitle(node.title, node.commitKind === "automatic" ? "automatic" : "manual");
}

/**
 * 精简会永久移除节点。自动备份产生的节点只是后台记录，而主动提交的节点、
 * 以及已被人工改名的节点承载了明确的人工意图，删除前需要更强的二次确认。
 */
export function needsCompactSecondConfirm(node: HistoryNode): boolean {
  return node.commitKind !== "automatic" || isRenamedNode(node);
}

export function checkModeLabel(mode: CheckMode): string {
  switch (mode) {
    case "quick":
      return t("history.check-mode.quick-hit");
    case "fallback":
      return t("history.check-mode.fallback");
    case "full":
      return t("history.check-mode.full");
  }
}

export function formatCheckElapsed(elapsedMs: number): string {
  const clamped = Math.max(0, elapsedMs);
  if (clamped < 1_000) return `${Math.round(clamped)} ms`;
  const tenths = Math.round(clamped / 100);
  // 按一位小数的显示值判断是否满一分钟，避免 59.96 秒显示成「60.0 秒」。
  if (tenths < 600) return t("history.check-elapsed.seconds", { seconds: String((tenths / 10).toFixed(1)) });
  const totalSeconds = Math.round(clamped / 1_000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return seconds ? t("history.check-elapsed.minutes-seconds", { minutes: String(minutes), seconds: String(seconds) }) : t("history.check-elapsed.minutes", { minutes: String(minutes) });
}

/**
 * 分支状态行里的「上次检查怎么跑、花了多久」。只有调度器成功完成过一次检查时才
 * 有值；手动提交不写检查方式与耗时，因此不会把人工操作说成自动检查。
 */
export function describeCheckRun(branch: ArtworkBranch): string | null {
  if (!branch.lastCheckMode) return null;
  const label = checkModeLabel(branch.lastCheckMode);
  return branch.lastCheckElapsedMs == null
    ? label
    : `${label} ${formatCheckElapsed(branch.lastCheckElapsedMs)}`;
}

/**
 * 状态行里的时间只到分钟：当天省掉日期，跨天才补月日，避免整串重复。
 * 完整时间交给提示气泡，行内不再排一遍日期。
 */
export function formatClockTime(ms: number, now = Date.now()): string {
  const date = new Date(ms);
  const current = new Date(now);
  const clock = `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
  const sameDay = date.getFullYear() === current.getFullYear()
    && date.getMonth() === current.getMonth()
    && date.getDate() === current.getDate();
  if (sameDay) return clock;
  const monthDay = `${date.getMonth() + 1}/${date.getDate()}`;
  return date.getFullYear() === current.getFullYear() ? `${monthDay} ${clock}` : `${date.getFullYear()}/${monthDay} ${clock}`;
}

export function canCompact(node: HistoryNode, history: ArtworkHistory): boolean {
  const children = history.nodes.filter((item) => item.parentId === node.id);
  return Boolean(
    node.parentId
      && children.length === 1
      && !node.isCheckpoint
      && !history.branches.some((branch) =>
        branch.headHistoryId === node.id || branch.createdFromHistoryId === node.id),
  );
}

export function isForcedCheckpoint(node: HistoryNode, history: ArtworkHistory): boolean {
  return history.nodes.filter((item) => item.parentId === node.id).length > 1
    || history.branches.some((branch) =>
      branch.headHistoryId === node.id || branch.createdFromHistoryId === node.id);
}

export function suggestedRestorePath(node: HistoryNode, branch: ArtworkBranch | null): string {
  const source = branch?.sourcePath ?? "";
  const match = source.match(/^(.*[\\/])?([^\\/]*)$/);
  const filename = match?.[2] || node.title;
  const extension = filename.match(/\.[^.]+$/)?.[0] ?? "";
  const stem = extension ? filename.slice(0, -extension.length) : filename;
  return `${match?.[1] ?? ""}${stem}_restored${extension}`;
}

/**
 * 后台检查只改节点的校验状态，不改历史图结构。把新状态并回现有节点，且在没有
 * 变化时原样返回旧数组：上游据此保留 `nodes` 引用，mindmap 不重建、缩略图缓存
 * 也不作废。结构变化另有整图读取的路径，不走这里。
 */
export function mergeNodeVerifyStates(
  current: HistoryNode[],
  next: HistoryNode[],
): HistoryNode[] {
  if (current.length !== next.length) return next;
  const previous = new Map(current.map((node) => [node.id, node]));
  let changed = false;
  const merged = next.map((node) => {
    const before = previous.get(node.id);
    if (!before) {
      changed = true;
      return node;
    }
    if (before.verifiedMs === node.verifiedMs
      && sameUiText(before.verifyError, node.verifyError)
      && before.verifyIssue === node.verifyIssue) {
      return before;
    }
    changed = true;
    return node;
  });
  return changed ? merged : current;
}

/**
 * 校验状态的标签用词。卡片、时间轴、节点信息栏与分支详情共用一套，避免同一个
 * 状态在不同地方有两种说法。
 */
export function verifyIssueLabel(issue: NodeVerifyIssue): string {
  switch (issue) {
    case "missing": return t("history.verify.issue.missing");
    case "damaged": return t("history.verify.issue.damaged");
    case "unverifiable": return t("history.verify.issue.unverifiable");
  }
}

/**
 * 悬停与详情里的一句话说明。两个字段都只说后果，不用「校验」「摘要」这类术语。
 *
 * 「无法检查」的原因是**后续版本**的文件坏了：一个节点是由更新版本的快照一路
 * 回溯还原出来的，往回走的路断了就无从判断，而不是这个节点自己一定有问题。
 */
export function verifyIssueNotice(issue: NodeVerifyIssue): string {
  switch (issue) {
    case "missing": return t("history.verify.notice.missing");
    case "damaged": return t("history.verify.notice.damaged");
    case "unverifiable": return t("history.verify.notice.unverifiable");
  }
}
