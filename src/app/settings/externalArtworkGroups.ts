import type { ExternalArtworkDetail } from "../types";

/** 作品根所在父目录；盘根下的作品归到盘根（`D:\`）。 */
export function parentDirectory(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  const index = Math.max(trimmed.lastIndexOf("\\"), trimmed.lastIndexOf("/"));
  if (index < 0) return trimmed;
  if (index === 2 && trimmed[1] === ":") return trimmed.slice(0, 3);
  return trimmed.slice(0, index);
}

export interface RelocationGroup {
  directory: string;
  works: ExternalArtworkDetail[];
}

/**
 * 按原位置分组：换盘后同一块盘上的作品通常一起离线，逐个选文件夹等于让这个功能
 * 没人用。只把状态为 `offline` 的作品归组——批量入口在后端只配对「作品库不在」
 * 的作品；插错盘、损坏、无法检查、版本不符与未迁移的作品即使列进分组，选完目录
 * 也不会被重定位，用户会以为点了没反应（它们仍可用单件「重新定位」兜底）。
 */
export function groupRelocationTargets(works: ExternalArtworkDetail[]): RelocationGroup[] {
  const groups = new Map<string, ExternalArtworkDetail[]>();
  for (const work of works) {
    if (work.state !== "offline") continue;
    const directory = parentDirectory(work.storageRoot);
    const bucket = groups.get(directory);
    if (bucket) bucket.push(work);
    else groups.set(directory, [work]);
  }
  return [...groups.entries()]
    .map(([directory, items]) => ({ directory, works: items }))
    .sort((left, right) =>
      right.works.length - left.works.length || left.directory.localeCompare(right.directory));
}
