import { useCallback, useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { appApi } from "./api";
import { formatBytes } from "../shared/format";
import { errorMessage } from "../shared/errors";
import { useRequestEpoch } from "../shared/useRequestEpoch";
import type { ExternalArtworkDetail, ExternalMoveReport, ExternalRelocationReport } from "./types";
import type { SettingsController } from "./useSettingsController";
import type { Notify, SettingsOperation } from "./useSettingsOperationRunner";

export interface ExternalArtworksMaintenance {
  externalArtworks: ExternalArtworkDetail[] | null;
  externalArtworksBusy: boolean;
  externalArtworksError: string | null;
  lastExternalRelocation: ExternalRelocationReport | null;
  lastExternalMove: ExternalMoveReport | null;
  refreshExternalArtworks: () => Promise<void>;
  relocateExternalArtwork: (artworkId: string) => Promise<void>;
  relocateExternalArtworksInDirectory: (originalDirectory?: string) => Promise<void>;
  moveExternalArtworkToInternal: (artworkId: string) => Promise<void>;
}

/**
 * 外置作品管理页的状态与动作。
 *
 * 列表逐个真开作品库，因此只在「外置作品」页可见时刷新；重新定位与转到库内都走
 * 设置页的长任务闸门（全仓写），完成后重新读列表，避免界面停留在旧状态。
 */
export function useExternalArtworksMaintenance(
  settings: SettingsController,
  notify: Notify,
  runSettingsOperation: (operation: SettingsOperation, action: () => Promise<void>) => Promise<void>,
): ExternalArtworksMaintenance {
  const [externalArtworks, setExternalArtworks] = useState<ExternalArtworkDetail[] | null>(null);
  const [externalArtworksBusy, setExternalArtworksBusy] = useState(false);
  const [externalArtworksError, setExternalArtworksError] = useState<string | null>(null);
  const [lastExternalRelocation, setLastExternalRelocation] =
    useState<ExternalRelocationReport | null>(null);
  const [lastExternalMove, setLastExternalMove] = useState<ExternalMoveReport | null>(null);
  // 在途读取计数：作废的请求也要在自己结束时收尾，只有最后一个结束才清忙碌态。
  const activeReads = useRef(0);
  const {
    begin: beginExternalListRead,
    invalidate: invalidateExternalListReads,
    isCurrent: isExternalListReadCurrent,
  } = useRequestEpoch();

  const refreshExternalArtworks = useCallback(async () => {
    if (!settings.repository.ready) {
      setExternalArtworks(null);
      return;
    }
    // 列表会逐个打开作品库，读得慢；离开页面或换仓库后旧响应不能写回 state。
    const request = beginExternalListRead();
    activeReads.current += 1;
    setExternalArtworksBusy(true);
    try {
      const works = await appApi.listExternalArtworks();
      if (!isExternalListReadCurrent(request)) return;
      setExternalArtworks(works);
      setExternalArtworksError(null);
    } catch (error) {
      if (!isExternalListReadCurrent(request)) return;
      setExternalArtworksError(errorMessage(error));
    } finally {
      // 作废的请求不再写列表，但仍要收尾自己的忙碌态：作废后如果新读取没有接手
      // （例如换仓库后新仓库还没就绪），没人会替它清掉，“刷新”就卡在忙碌态。
      activeReads.current -= 1;
      if (activeReads.current <= 0) {
        activeReads.current = 0;
        setExternalArtworksBusy(false);
      }
    }
  }, [beginExternalListRead, isExternalListReadCurrent, settings.repository.ready]);

  useEffect(() => {
    // 换仓库或离开页面时让在途读取失效：切页后在途响应不能把旧列表写回来。
    invalidateExternalListReads();
    setExternalArtworks(null);
    // 错误也属于旧仓库：留着会把上一个仓库的失败原因挂到新仓库页面上。
    setExternalArtworksError(null);
    setLastExternalRelocation(null);
    setLastExternalMove(null);
    if (
      settings.settingsOpen
      && settings.settingsPage === "external"
      && settings.repository.ready
    ) {
      void refreshExternalArtworks();
    }
  }, [invalidateExternalListReads, refreshExternalArtworks, settings.repository.rootPath, settings.settingsOpen, settings.settingsPage, settings.repository.ready]);

  const relocateExternalArtwork = useCallback(async (artworkId: string) => {
    const selected = await open({
      directory: true,
      multiple: false,
      title: "选择这个作品所在的文件夹",
    });
    if (typeof selected !== "string") return;
    await runSettingsOperation("external-relocate", async () => {
      const result = await appApi.relocateExternalArtwork(artworkId, selected);
      notify(`「${result.title}」已重新定位到 ${result.to}`);
      await refreshExternalArtworks();
    });
  }, [notify, refreshExternalArtworks, runSettingsOperation]);

  const relocateExternalArtworksInDirectory = useCallback(async (originalDirectory?: string) => {
    const selected = await open({
      directory: true,
      multiple: false,
      title: originalDirectory
        ? `选择这些作品的新位置（原位置 ${originalDirectory}）`
        : "选择包含外置作品的文件夹（例如备份包里的 external-artworks）",
      defaultPath: originalDirectory,
    });
    if (typeof selected !== "string") return;
    await runSettingsOperation("external-relocate", async () => {
      const report = await appApi.relocateExternalArtworksInDirectory(selected);
      setLastExternalRelocation(report);
      const skipped: string[] = [];
      if (report.failed.length > 0) skipped.push(`${report.failed.length} 个没配上`);
      if (report.unmatchedCandidates.length > 0) {
        skipped.push(`${report.unmatchedCandidates.length} 个文件夹未匹配`);
      }
      if (report.unreadableCandidates.length > 0) {
        skipped.push(`${report.unreadableCandidates.length} 个文件夹读不出来`);
      }
      notify(
        skipped.length > 0
          ? `已重新定位 ${report.relocated.length} 个作品；${skipped.join("，")}`
          : `已重新定位 ${report.relocated.length} 个作品`,
      );
      await refreshExternalArtworks();
    });
  }, [notify, refreshExternalArtworks, runSettingsOperation]);

  const moveExternalArtworkToInternal = useCallback(async (artworkId: string) => {
    await runSettingsOperation("external-move-internal", async () => {
      const report = await appApi.moveExternalArtworkToInternal(artworkId);
      setLastExternalMove(report);
      const cleanup = report.cleanupError
        ? `；源文件夹的受管数据未能全部清理：${report.cleanupError}`
        : report.cleanupPending
          ? "；源文件夹的受管数据仍在待清理队列"
          : "";
      notify(
        `「${report.title}」已转到库内：${report.files} 个文件、${formatBytes(report.bytes)}${cleanup}`,
      );
      await refreshExternalArtworks();
    });
  }, [notify, refreshExternalArtworks, runSettingsOperation]);

  return {
    externalArtworks,
    externalArtworksBusy,
    externalArtworksError,
    lastExternalRelocation,
    lastExternalMove,
    refreshExternalArtworks,
    relocateExternalArtwork,
    relocateExternalArtworksInDirectory,
    moveExternalArtworkToInternal,
  };
}
