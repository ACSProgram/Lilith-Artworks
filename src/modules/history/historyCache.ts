import type { ArtworkHistory } from "./types";

/**
 * 作品切换期间的历史 DTO 缓存，纯前端派生数据。
 *
 * 应用在激活作品前先读取历史并放入缓存，读取期间保留当前工作区；目标历史页
 * 挂载时首帧即有真实数据，不经过占位页。后续读取仍会刷新为最新数据。缓存按
 * 仓库路径创建，不会跨仓库串数据；缓存 DTO 只是展示快照，不承担正确性职责。
 */
export interface HistoryCache {
  get(artworkId: string): ArtworkHistory | null;
  put(history: ArtworkHistory): void;
}

/**
 * 全量历史 DTO 会完整驻留节点与边，缓存只保留最近写入的若干作品，
 * 避免长期在多作品间来回切换时内存无上限增长。
 */
const MAX_ENTRIES = 16;

export function createHistoryCache(): HistoryCache {
  const entries = new Map<string, ArtworkHistory>();
  return {
    get: (artworkId) => entries.get(artworkId) ?? null,
    put: (history) => {
      // 先删后写让 Map 的插入序保持"最近写入在后"，超限时淘汰最旧的一条。
      entries.delete(history.artworkId);
      entries.set(history.artworkId, history);
      if (entries.size > MAX_ENTRIES) {
        const oldest = entries.keys().next().value;
        if (oldest !== undefined) entries.delete(oldest);
      }
    },
  };
}
