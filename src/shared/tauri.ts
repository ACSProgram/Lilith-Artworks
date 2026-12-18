import { invoke } from "@tauri-apps/api/core";

/** 后端结构化文本的线上形态：keyed 对象或旧持久值/旧文案字符串。 */
export type UiText = string | { key: string; params?: Record<string, string> };

/** 结构化命令错误的可选字段。命令出口统一返回 `CommandError` 后，前端把
 * `code` / `kind` / `retryable` / `operationId` / `text` 挂到 Error 上；
 * 旧字符串错误保持原样，避免用户文案多出 `Error:` 前缀。 */
export interface CommandErrorFields {
  code?: string;
  kind?: string;
  retryable?: boolean;
  operationId?: string;
  text?: UiText;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function isUiText(value: unknown): value is UiText {
  if (typeof value === "string") return true;
  if (!isRecord(value) || typeof value.key !== "string") return false;
  if (value.params === undefined) return true;
  return (
    isRecord(value.params) &&
    Object.values(value.params).every((entry) => typeof entry === "string")
  );
}

function normalizeCommandError(error: unknown): unknown {
  if (!isRecord(error) || typeof error.message !== "string") return error;
  const normalized = new Error(error.message) as Error & CommandErrorFields;
  if (typeof error.code === "string") normalized.code = error.code;
  if (typeof error.kind === "string") normalized.kind = error.kind;
  if (typeof error.retryable === "boolean") normalized.retryable = error.retryable;
  if (typeof error.operationId === "string") normalized.operationId = error.operationId;
  if (isUiText(error.text)) normalized.text = error.text;
  return normalized;
}

export function invokeCommand<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return invoke<T>(command, args).catch((error: unknown) => {
    throw normalizeCommandError(error);
  });
}

/**
 * 以原始字节作为请求体调用命令（Tauri v2 的 `InvokeBody::Raw`）。
 *
 * 大块二进制（素材板整画布导出的分块 RGBA）走这条路：JSON 序列化会把每个字节变成
 * 一个数字，几十 MB 的块光是编码就要几百 MB 内存。短参数（块的坐标与尺寸）走 header，
 * 值必须是 ASCII 短字符串。错误归一化与 `invokeCommand` 保持一致。
 */
export function invokeCommandWithBody<T>(
  command: string,
  body: Uint8Array | ArrayBuffer,
  headers: Record<string, string>,
): Promise<T> {
  return invoke<T>(command, body, { headers }).catch((error: unknown) => {
    throw normalizeCommandError(error);
  });
}
