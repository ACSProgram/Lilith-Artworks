import { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { appApi } from "./api";
import { formatBytes } from "../shared/format";
import { errorMessage } from "../shared/errors";
import { translateUiText, t } from "../shared/i18n/index";
import { useAsyncOperation } from "../shared/useAsyncOperation";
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
  const [externalArtworksError, setExternalArtworksError] = useState<string | null>(null);
  const [lastExternalRelocation, setLastExternalRelocation] =
    useState<ExternalRelocationReport | null>(null);
  const [lastExternalMove, setLastExternalMove] = useState<ExternalMoveReport | null>(null);
  // 在途读取计数由 `useAsyncOperation` 维护：作废的请求也会在自己的 finally 里
  // 收尾，只有最后一个结束才清忙碌态。
  const { busy: externalArtworksBusy, run: runExternalListRead } = useAsyncOperation();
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
    try {
      const works = await runExternalListRead(() => appApi.listExternalArtworks());
      if (!isExternalListReadCurrent(request)) return;
      setExternalArtworks(works);
      setExternalArtworksError(null);
    } catch (error) {
      if (!isExternalListReadCurrent(request)) return;
      setExternalArtworksError(errorMessage(error));
    }
  }, [beginExternalListRead, runExternalListRead, isExternalListReadCurrent, settings.repository.ready]);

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
      title: t("app.external-maint.choose-folder-title"),
    });
    if (typeof selected !== "string") return;
    await runSettingsOperation("external-relocate", async () => {
      const result = await appApi.relocateExternalArtwork(artworkId, selected);
      notify(t("app.external-maint.relocated", { title: result.title, to: result.to }), "success");
      await refreshExternalArtworks();
    });
  }, [notify, refreshExternalArtworks, runSettingsOperation]);

  const relocateExternalArtworksInDirectory = useCallback(async (originalDirectory?: string) => {
    const selected = await open({
      directory: true,
      multiple: false,
      title: originalDirectory
        ? t("app.external-maint.choose-relocation-title", { original: originalDirectory })
        : t("app.external-maint.choose-batch-folder-title"),
      defaultPath: originalDirectory,
    });
    if (typeof selected !== "string") return;
    await runSettingsOperation("external-relocate", async () => {
      const report = await appApi.relocateExternalArtworksInDirectory(selected);
      setLastExternalRelocation(report);
      const skipped: string[] = [];
      if (report.failed.length > 0) skipped.push(t("app.external-maint.failed-count", { count: report.failed.length }));
      if (report.unmatchedCandidates.length > 0) {
        skipped.push(t("app.external-maint.unmatched-count", { count: report.unmatchedCandidates.length }));
      }
      if (report.unreadableCandidates.length > 0) {
        skipped.push(t("app.external-maint.unreadable-count", { count: report.unreadableCandidates.length }));
      }
      notify(
        skipped.length > 0
          ? t("app.external-maint.relocated-summary", { count: report.relocated.length, skipped: skipped.join(t("app.external-maint.list-separator")) })
          : t("app.external-maint.relocated-only", { count: report.relocated.length }),
        skipped.length > 0 ? "warning" : "success",
      );
      await refreshExternalArtworks();
    });
  }, [notify, refreshExternalArtworks, runSettingsOperation]);

  const moveExternalArtworkToInternal = useCallback(async (artworkId: string) => {
    await runSettingsOperation("external-move-internal", async () => {
      const report = await appApi.moveExternalArtworkToInternal(artworkId);
      setLastExternalMove(report);
      const cleanup = report.cleanupError
        ? t("app.external-maint.cleanup-error", { reason: translateUiText(report.cleanupError) })
        : report.cleanupPending
          ? t("app.external-maint.cleanup-pending")
          : "";
      notify(
        t("app.external-maint.moved", { title: report.title, files: report.files, size: formatBytes(report.bytes), cleanup }),
        cleanup ? "warning" : "success",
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
