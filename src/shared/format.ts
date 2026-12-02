/** 取路径的最后一段用于界面标题；同时接受 Windows 与 POSIX 分隔符。 */
export function fileName(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

/**
 * 把归一化进度格式化为一位小数百分比，供备份、升级等运行进度统一显示。
 * 无有效总量时按 0% 处理，调用方自行决定是否显示「准备中」。
 */
export function formatProgressPercent(current: number, total: number): string {
  if (!Number.isFinite(current) || !Number.isFinite(total) || total <= 0) return "0.0%";
  const ratio = Math.min(1, Math.max(0, current / total));
  return `${(ratio * 100).toFixed(1)}%`;
}

export function formatBytes(value: number): string {
  if (!Number.isFinite(value) || value < 0) return "-";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let size = value;
  let unit = 0;
  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024;
    unit += 1;
  }
  const digits = unit === 0 || size >= 100 ? 0 : size >= 10 ? 1 : 2;
  return `${size.toFixed(digits)} ${units[unit]}`;
}
