/**
 * 后端写入历史节点时的默认标题数据值，与 Rust `history::model` / `backup::worker` 的默认标题保持一致。
 * 只用于判断节点是否被人工改名，不是界面文案，不随界面语言变化。
 */
export const AUTOMATIC_TITLE = "自动备份";
export const MANUAL_TITLE = "主动提交";
