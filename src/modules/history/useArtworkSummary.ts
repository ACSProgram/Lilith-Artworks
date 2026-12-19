import { useCallback, useEffect, useState } from "react";
import { useRequestEpoch } from "../../shared/useRequestEpoch";
import { historyApi } from "./api";
import type { HistoryCache } from "./historyCache";
import type { ArtworkHistory } from "./types";

import { errorMessage } from "../../shared/errors";

function message(error: unknown): string {
  return errorMessage(error);
}

export interface ArtworkSummaryState {
  history: ArtworkHistory | null;
  loading: boolean;
  error: string | null;
  retry: () => void;
}

/**
 * 工作区摘要：只读取作品标题与分支列表。
 *
 * 发布页与识别页此前只能依赖历史页回调填充分支数据，因此「直接进入发布页」的跳转
 * 会在分支被填充前误判为「此 Artwork 尚无分支」。这里提供一条不依赖历史页挂载的
 * 兜底读取路径：`useHistoryController` 只在历史页挂载时存在，因此这里单独读一次
 * `historyApi.get`；两条路径都只经 `api.ts`，命令入口仍只有一处。
 *
 * `enabled` 为 false 时立即释放当前作品的数据且不发请求，供历史页自己负责的路径
 * 跳过重复读取。请求带代次，作品变化后旧响应不会回填。
 */
export function useArtworkSummary(
  artworkId: string,
  enabled: boolean,
  cache?: HistoryCache,
): ArtworkSummaryState {
  const [history, setHistory] = useState<ArtworkHistory | null>(() => cache?.get(artworkId) ?? null);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const { begin, invalidate, isCurrent } = useRequestEpoch();

  useEffect(() => {
    if (!enabled) {
      invalidate();
      setHistory(null);
      setError(null);
      return;
    }
    const requestId = begin();
    setError(null);
    historyApi.get(artworkId)
      .then((next) => {
        if (!isCurrent(requestId) || next.artworkId !== artworkId) return;
        cache?.put(next);
        setHistory(next);
      })
      .catch((failure) => {
        if (!isCurrent(requestId)) return;
        setError(message(failure));
      });
    return invalidate;
  }, [artworkId, begin, cache, enabled, invalidate, isCurrent, revision]);

  const retry = useCallback(() => setRevision((current) => current + 1), []);

  // 加载态完全派生，且同时看 state 与缓存：ArtworkWorkspace 复用实例时 artworkId
  // 变化不会重跑 useState 初始化，state 里可能还是上一个作品的数据；此时用缓存
  // 填住首帧，切到新作品不会先闪一次空分支列表。
  const cached = cache?.get(artworkId) ?? null;
  const currentHistory = history?.artworkId === artworkId ? history : cached;
  return {
    history: currentHistory,
    loading: enabled && !currentHistory && !error,
    error: currentHistory ? null : error,
    retry,
  };
}
