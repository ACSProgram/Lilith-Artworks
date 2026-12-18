/**
 * 后端写库时使用的机器生成节点标题：`note` 为空的提交按提交类型写入自动备份或主动提交的
 * 默认标题。Rust 侧 `backup::worker::machine_title` 取的是同一批 `common.label.*` key，
 * 这里按同一份文案表与同一份语言清单取值，不再抄一份中文常量。
 *
 * 这些值是**数据**而不是界面文案：语言在写入那一刻确定，落库之后视为用户数据，切换界面
 * 语言不回写、存量行不迁移（口径见 `docs/guides/i18n.md` 的「机器生成数据的语言」）。
 * 本文件只判断标题是否仍是机器默认值，不参与渲染。
 */
import { translate, UI_LOCALES, type MessageKey } from "../../shared/i18n/index";

/** 一条机器生成标题在每种受支持语言下的取值；新增语言时自动纳入，不需要改这里。 */
function titlesInEveryLocale(key: MessageKey): readonly string[] {
  return UI_LOCALES.map((locale) => translate(locale, key));
}

/** 提交时 `note` 为空写入的默认节点标题，按提交类型分组。 */
const MACHINE_NODE_TITLES: Record<"automatic" | "manual", readonly string[]> = {
  automatic: titlesInEveryLocale("common.label.auto-backup-title"),
  manual: titlesInEveryLocale("common.label.manual-commit-title"),
};

/** 标题是否仍是某个语言下的机器生成默认值，即没有被人工改过名。 */
export function isMachineNodeTitle(title: string, commitKind: "automatic" | "manual"): boolean {
  return MACHINE_NODE_TITLES[commitKind].includes(title);
}
