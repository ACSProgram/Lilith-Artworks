/**
 * 作品根受管条目的占用统计，与后端 `ManagedUsage` 同形。
 *
 * 外置作品的按需统计、管理页状态与回收站「清理数据」列表都带这一组字段；
 * `null` 表示作品根读不到或不可用（没有可统计的数据），不是「0 字节」。
 */
export interface ManagedUsageSummary {
  managedBytes: number | null;
  managedFiles: number | null;
  /** 作品根下不属于受管条目的顶层条目数。 */
  otherEntries: number | null;
}
