import { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { appApi } from "./api";
import { errorMessage } from "../shared/errors";
import { useRequestEpoch } from "../shared/useRequestEpoch";
import type { ExternalArtworkStorage, RepositoryBackupReport } from "./types";
import type { SettingsController } from "./useSettingsController";
import type { Notify, SettingsOperation } from "./useSettingsOperationRunner";
import { t } from "../shared/i18n/index";

/**
 * 设置页展示的「最近一次整仓备份」：命令返回的报告加上完成时间。本次运行的结果与
 * 数据库里的历史记录共用这一形状，避免两处各写一份字面量类型。
 */
export type RepositoryBackupResult = { report: RepositoryBackupReport; completedAtMs: number };

export interface RepositoryBackupMaintenance {
  lastRepositoryBackup: RepositoryBackupResult | null;
  backupExternalArtworks: ExternalArtworkStorage[] | null;
  /** 扫描外置作品失败的原因；列表因此没加载时必须让用户看见并能重试。 */
  backupExternalError: string | null;
  backupExternalSelection: Set<string>;
  toggleBackupExternalArtwork: (artworkId: string, selected: boolean) => void;
  refreshBackupExternalArtworks: () => Promise<void>;
  backupRepository: () => Promise<void>;
}

/**
 * 备份页：创建整仓备份并展示最近一次结果（含上次运行持久化的记录）。
 *
 * 备份前先扫一遍外置作品，默认全选可达的；离线的行不可勾选（勾了也必然失败），
 * 未勾选的会以「未包含」写进备份清单，换机器恢复后可以批量重新定位。
 */
export function useRepositoryBackupMaintenance(
  settings: SettingsController,
  notify: Notify,
  runSettingsOperation: (operation: SettingsOperation, action: () => Promise<void>) => Promise<void>,
): RepositoryBackupMaintenance {
  const [lastRepositoryBackup, setLastRepositoryBackup] =
    useState<RepositoryBackupResult | null>(null);
  const [backupExternalArtworks, setBackupExternalArtworks] =
    useState<ExternalArtworkStorage[] | null>(null);
  const [backupExternalError, setBackupExternalError] = useState<string | null>(null);
  const [backupExternalSelection, setBackupExternalSelection] =
    useState<Set<string>>(new Set());

  useEffect(() => {
    setLastRepositoryBackup(null);
    setBackupExternalArtworks(null);
    setBackupExternalError(null);
    setBackupExternalSelection(new Set());
  }, [settings.repository.rootPath]);

  // 最近一次整仓备份跨重启保留，显示在「备份」页；读取与当前页签无关。
  // 读取失败时保持当前显示（首次打开即空态），不打扰用户。
  const loadLastRepositoryBackup = useCallback(async (): Promise<RepositoryBackupResult | null> => {
    try {
      const run = await appApi.getLastRepositoryBackupRun();
      if (!run) return null;
      return {
        report: {
          backupPath: run.backupPath,
          repositoryPath: run.repositoryPath,
          fileCount: run.fileCount,
          totalBytes: run.totalBytes,
          historyNodes: run.historyNodes,
          finalArtifacts: run.finalArtifacts,
          certificationRecords: run.certificationRecords,
          // 外置作品统计与暂存目录回收都是本次运行的事实，不写进数据库；历史记录按 0 显示。
          externalIncludedArtworks: 0,
          externalExcludedArtworks: 0,
          externalBytes: 0,
          reclaimedStagingDirectories: 0,
          failedStagingDirectories: 0,
        },
        completedAtMs: run.createdMs,
      };
    } catch {
      return null;
    }
  }, []);

  useEffect(() => {
    if (!settings.settingsOpen || !settings.repository.ready) {
      return undefined;
    }
    let disposed = false;
    void loadLastRepositoryBackup().then((loaded) => {
      if (disposed || !loaded) return;
      // 读取期间可能刚完成一次备份：只接受不比当前结果更旧的记录。
      setLastRepositoryBackup((current) => {
        if (current && current.completedAtMs >= loaded.completedAtMs) return current;
        return loaded;
      });
    });
    return () => {
      disposed = true;
    };
  }, [loadLastRepositoryBackup, settings.repository.ready, settings.settingsOpen, settings.repository.rootPath]);

  // 外置作品选择列表靠这次扫描：扫描失败时不能把列表悄悄藏起来，否则用户既看不到
  // 哪块盘的作品会被包含，也没有入口取消勾选，只能接受后端默认（全部可达）。
  const {
    begin: beginExternalScan,
    invalidate: invalidateExternalScans,
    isCurrent: isExternalScanCurrent,
  } = useRequestEpoch();
  const refreshBackupExternalArtworks = useCallback(async (): Promise<void> => {
    const request = beginExternalScan();
    try {
      const works = await appApi.scanExternalArtworkStorage();
      if (!isExternalScanCurrent(request)) return;
      setBackupExternalArtworks(works);
      // 能否包含由后端判定：不可用的行带原因，前端不再自己按可达性再算一遍。
      setBackupExternalSelection(
        new Set(works.filter((work) => work.unavailableReason === null).map((work) => work.artworkId)),
      );
      setBackupExternalError(null);
    } catch (error) {
      if (!isExternalScanCurrent(request)) return;
      // 保持“未加载”而不是空列表：创建备份按后端默认（全部可达）处理，
      // 不能把扫描失败误当成“用户取消了全部外置作品”。
      setBackupExternalArtworks(null);
      setBackupExternalError(errorMessage(error));
    }
  }, [beginExternalScan, isExternalScanCurrent]);

  // 备份选择列表只在备份页可见时扫一次：扫描只做目录统计，不打开作品库。
  useEffect(() => {
    // 换仓库时让在途扫描失效：旧仓库的列表不能写进新仓库的备份页。
    invalidateExternalScans();
    if (!settings.settingsOpen || settings.settingsPage !== "backup" || !settings.repository.ready) {
      return undefined;
    }
    void refreshBackupExternalArtworks();
    return undefined;
  }, [invalidateExternalScans, refreshBackupExternalArtworks, settings.repository.ready, settings.repository.rootPath, settings.settingsOpen, settings.settingsPage]);

  const toggleBackupExternalArtwork = useCallback((artworkId: string, selected: boolean) => {
    setBackupExternalSelection((current) => {
      const next = new Set(current);
      if (selected) next.add(artworkId);
      else next.delete(artworkId);
      return next;
    });
  }, []);

  const backupRepository = useCallback(async () => {
    const selected = await open({
      directory: true,
      multiple: false,
      title: t("app.startup.choose-backup-destination"),
    });
    if (typeof selected !== "string") return;
    const includedIds = backupExternalArtworks === null
      ? null
      : Array.from(backupExternalSelection);
    await runSettingsOperation("repository-backup", async () => {
      const report = await appApi.createRepositoryBackup(selected, includedIds);
      setLastRepositoryBackup({ report, completedAtMs: Date.now() });
      const reclaimed = report.reclaimedStagingDirectories > 0
        ? t("app.backup-maint.reclaimed", { count: report.reclaimedStagingDirectories })
        : "";
      const reclaimFailed = report.failedStagingDirectories > 0
        ? t("app.backup-maint.reclaim-failed", { count: report.failedStagingDirectories })
        : "";
      const external = report.externalIncludedArtworks > 0
        ? t("app.backup-maint.external-included", { count: report.externalIncludedArtworks })
        : "";
      const externalExcluded = report.externalExcludedArtworks > 0
        ? t("app.backup-maint.external-excluded", { count: report.externalExcludedArtworks })
        : "";
      notify(
        t("app.backup-maint.validated", { files: report.fileCount, nodes: report.historyNodes, details: external + reclaimed + reclaimFailed + externalExcluded, path: report.repositoryPath }),
        report.failedStagingDirectories > 0 ? "warning" : "success",
      );
    });
  // `backupExternalArtworks` 必须进依赖：扫描是异步完成的，回调若在扫描前创建，
  // 捕获的会是 `null`，用户取消勾选后仍会把“未加载”当成“全部可达”回传。
  }, [backupExternalArtworks, backupExternalSelection, notify, runSettingsOperation]);

  return {
    lastRepositoryBackup,
    backupExternalArtworks,
    backupExternalError,
    backupExternalSelection,
    toggleBackupExternalArtwork,
    refreshBackupExternalArtworks,
    backupRepository,
  };
}
