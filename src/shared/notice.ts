/** 统一提示通道的语义色调；省略时按错误提示处理。 */
export type NoticeTone = "info" | "success" | "warning" | "error";

/** 应用级提示回调；传 `null` 关闭当前提示。 */
export type Notify = (message: string | null, tone?: NoticeTone) => void;
