import { useCallback, useEffect, useMemo, useState } from "react";
import { appApi } from "./api";
import { errorMessage } from "../shared/errors";
import { formatBytes } from "../shared/format";
import { translateUiText } from "../shared/i18n/uiText";
import { useRequestEpoch } from "../shared/useRequestEpoch";
import { useRuntimeSubscription } from "../shared/useRuntimeSubscription";
import {
  isExternalCleanupEntry,
  type PendingCleanupEntry,
  type UnreferencedScanCandidate,
} from "../shared/fileCleanup";
import type {
  ExternalArtworkStorage,
  RepositoryStorageDiskScan,
  RepositoryStorageOverview,
} from "./types";
import type { SettingsController } from "./useSettingsController";
import type { Notify, SettingsOperation } from "./useSettingsOperationRunner";

export interface RepositorySpaceMaintenance {
  pendingCleanup: PendingCleanupEntry[];
  externalCleanupTarget: PendingCleanupEntry | null;
  setExternalCleanupTarget: (entry: PendingCleanupEntry | null) => void;
  scanCandidates: UnreferencedScanCandidate[] | null;
  setScanCandidates: (candidates: UnreferencedScanCandidate[] | null) => void;
  scanConfirmOpen: boolean;
  setScanConfirmOpen: (open: boolean) => void;
  cleanupBusy: boolean;
  repositoryCleanupCount: number;
  pendingCleanupSummary: string;
  storageOverview: RepositoryStorageOverview | null;
  storageDiskScan: RepositoryStorageDiskScan | null;
  /** 外置作品的按需占用；`null` 表示还没统计过。 */
  externalStorage: ExternalArtworkStorage[] | null;
  externalStorageBusy: boolean;
  storageOverviewBusy: boolean;
  storageOverviewError: string | null;
  refreshPendingCleanup: () => Promise<void>;
  retryCleanup: (ids: string[]) => Promise<void>;
  scanUnreferenced: () => Promise<void>;
  purgeScanCandidates: () => Promise<void>;
  refreshStorageOverview: (force?: boolean) => Promise<void>;
  scanStorageDisk: () => Promise<void>;
  scanExternalStorage: () => Promise<void>;
}

/**
 * 空间页：仓储记录口径、磁盘扫描、垃圾文件扫描与待清理队列。
 */
export function useRepositorySpaceMaintenance(
  settings: SettingsController,
  notify: Notify,
  runSettingsOperation: (operation: SettingsOperation, action: () => Promise<void>) => Promise<void>,
): RepositorySpaceMaintenance {
  const [pendingCleanup, setPendingCleanup] = useState<PendingCleanupEntry[]>([]);
  const [externalCleanupTarget, setExternalCleanupTarget] = useState<PendingCleanupEntry | null>(null);
  const [scanCandidates, setScanCandidates] = useState<UnreferencedScanCandidate[] | null>(null);
  const [scanConfirmOpen, setScanConfirmOpen] = useState(false);
  const [cleanupBusy, setCleanupBusy] = useState(false);
  const [storageOverview, setStorageOverview] = useState<RepositoryStorageOverview | null>(null);
  const [storageDiskScan, setStorageDiskScan] = useState<RepositoryStorageDiskScan | null>(null);
  const [externalStorage, setExternalStorage] = useState<ExternalArtworkStorage[] | null>(null);
  const [externalStorageBusy, setExternalStorageBusy] = useState(false);
  const [storageOverviewBusy, setStorageOverviewBusy] = useState(false);
  const [storageOverviewError, setStorageOverviewError] = useState<string | null>(null);
  const {
    begin: beginStorageRead,
    invalidate: invalidateStorageReads,
    isCurrent: isStorageReadCurrent,
  } = useRequestEpoch();
  // 外置占用是独立的一次按需统计，用自己的代次：否则它会作废同时在途的
  // 概览刷新，让概览的忙碌态永远等不到收尾。
  const {
    begin: beginExternalRead,
    invalidate: invalidateExternalReads,
    isCurrent: isExternalReadCurrent,
  } = useRequestEpoch();

  // 仓库更换后旧仓库的聚合值与磁盘扫描都不再成立；在途读取一并作废，
  // 避免旧仓库的结果在新仓库就绪后回填。等待新仓库 ready 再读取。
  useEffect(() => {
    invalidateStorageReads();
    invalidateExternalReads();
    setStorageOverview(null);
    setStorageDiskScan(null);
    setExternalStorage(null);
    setExternalStorageBusy(false);
    setStorageOverviewBusy(false);
    setStorageOverviewError(null);
  }, [invalidateExternalReads, invalidateStorageReads, settings.repository.rootPath]);

  // 打开设置或切到空间页时读取一次待清理队列；只读，失败时保持上一次结果。
  useEffect(() => {
    if (!settings.settingsOpen || settings.settingsPage !== "space" || !settings.repository.ready) {
      return undefined;
    }
    let disposed = false;
    void appApi.listPendingFileCleanup()
      .then((entries) => {
        if (!disposed) setPendingCleanup(entries);
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
    };
  }, [settings.repository.ready, settings.settingsOpen, settings.settingsPage]);

  const refreshPendingCleanup = useCallback(async () => {
    if (!settings.repository.ready) {
      setPendingCleanup([]);
      return;
    }
    try {
      setPendingCleanup(await appApi.listPendingFileCleanup());
    } catch {
      // 队列读取失败保持上一次结果；重试/清理的结果已由命令返回值给出。
    }
  }, [settings.repository.ready]);

  // 提交、删除、结算与清理命令会广播队列变化；设置页打开时据此即时刷新，
  // 不依赖操作结束后的手动调用。
  useRuntimeSubscription((event) => {
    if (event.type === "cleanupQueueChanged") void refreshPendingCleanup();
  }, { enabled: settings.settingsOpen && settings.repository.ready });

  // 记录口径带进程内缓存：打开页面与切换页签不强制重算，「刷新」按钮传 true。
  const refreshStorageOverview = useCallback(async (force = false) => {
    if (!settings.repository.ready) {
      setStorageOverview(null);
      setStorageOverviewError(null);
      return;
    }
    const epoch = beginStorageRead();
    setStorageOverviewBusy(true);
    try {
      const overview = await appApi.getRepositoryStorageOverview(force);
      if (!isStorageReadCurrent(epoch)) return;
      setStorageOverview(overview);
      setStorageOverviewError(null);
    } catch (error) {
      if (!isStorageReadCurrent(epoch)) return;
      setStorageOverviewError(errorMessage(error));
    } finally {
      // 只有仍属当前代次的读取才能收掉忙碌态：作废后的收尾交给新读取或仓库切换。
      if (isStorageReadCurrent(epoch)) setStorageOverviewBusy(false);
    }
  }, [beginStorageRead, isStorageReadCurrent, settings.repository.ready]);

  const scanStorageDisk = useCallback(() => runSettingsOperation(
    "storage-scan",
    async () => {
      const scan = await appApi.scanRepositoryStorageDisk();
      setStorageDiskScan(scan);
      await refreshStorageOverview();
      notify(`磁盘占用扫描完成：${scan.fileCount} 个文件，共 ${formatBytes(scan.totalBytes)}。`, "success");
    },
  ), [notify, refreshStorageOverview, runSettingsOperation]);

  /**
   * 外置作品的真实占用：只遍历受管条目，离线作品只回报不可用的原因。逐盘遍历代价高，
   * 因此不做成磁盘扫描的一部分，只在用户点按钮时按需执行。
   */
  const scanExternalStorage = useCallback(() => runSettingsOperation(
    "external-storage-scan",
    async () => {
      const epoch = beginExternalRead();
      setExternalStorageBusy(true);
      try {
        const usage = await appApi.scanExternalArtworkStorage();
        // 切换仓库后旧仓库的统计结果不再成立：作废的代次直接丢弃。
        if (!isExternalReadCurrent(epoch)) return;
        setExternalStorage(usage);
        const available = usage.filter((entry) => entry.unavailableReason === null);
        const bytes = available.reduce((sum, entry) => sum + (entry.managedBytes ?? 0), 0);
        const unavailable = usage.length - available.length;
        notify(
          usage.length === 0
            ? "没有外置作品需要统计。"
            : `外置作品占用：${available.length} 个可用，共 ${formatBytes(bytes)}；`
              + `${unavailable} 个当前不可用。`,
          usage.length === 0 ? "info" : unavailable > 0 ? "warning" : "success",
        );
      } finally {
        if (isExternalReadCurrent(epoch)) setExternalStorageBusy(false);
      }
    },
  ), [beginExternalRead, isExternalReadCurrent, notify, runSettingsOperation]);

  const retryCleanup = useCallback(async (ids: string[]) => {
    setCleanupBusy(true);
    try {
      // 清理命令不是后端登记的长任务，因此只接统一闸门：忙态、互斥提示与错误
      // 文案都由 runner 给，调度与取消仍按命令自己的语义走。
      await runSettingsOperation("repository-cleanup", async () => {
        const report = await appApi.retryFileCleanup(ids);
        await refreshPendingCleanup();
        // 被跳过的作品（文件夹被占用 / 作品库不可用）既不是失败也不是已清理，
        // 单列出来，否则用户只看到“仍有 N 个文件待清理”却不知道是哪些没被处理。
        // 措辞只说“暂时无法访问”：跳过发生在读队列之前，无法断言这些作品
        // 到底有没有待清理的文件。
        const skipped = report.skippedArtworks > 0
          ? `，另有 ${report.skippedArtworks} 个作品暂时无法访问，本次没有处理`
          : "";
        if (report.failures.length > 0) {
          notify(`已清理 ${report.cleanedCount} 个文件，仍有 ${report.failures.length} 个文件无法删除：${translateUiText(report.failures[0].error)}${skipped}`, "warning");
        } else if (report.cleanedCount > 0) {
          notify(`已清理 ${report.cleanedCount} 个待清理文件${skipped}。`, report.skippedArtworks > 0 ? "warning" : "success");
        } else if (report.skippedArtworks > 0) {
          notify(`这次没有清理到文件${skipped}。`, "warning");
        } else {
          notify("没有待清理的文件。", "info");
        }
      });
    } finally {
      setCleanupBusy(false);
    }
  }, [notify, refreshPendingCleanup, runSettingsOperation]);

  const scanUnreferenced = useCallback(() => runSettingsOperation(
    "unreferenced-scan",
    async () => {
      setScanCandidates(null);
      const candidates = await appApi.scanRepositoryUnreferenced();
      setScanCandidates(candidates);
      notify(
        candidates.length > 0
          ? `垃圾文件扫描完成：发现 ${candidates.length} 个可清理文件，请确认后清理。`
          : "垃圾文件扫描完成：没有发现可清理的文件。",
        "success",
      );
    },
  ), [notify, runSettingsOperation]);

  const purgeScanCandidates = useCallback(async () => {
    if (!scanCandidates || scanCandidates.length === 0) return;
    const paths = scanCandidates.map((candidate) => candidate.path);
    setScanConfirmOpen(false);
    setCleanupBusy(true);
    try {
      await runSettingsOperation("unreferenced-cleanup", async () => {
        const report = await appApi.cleanupRepositoryUnreferenced(paths);
        setScanCandidates(null);
        await refreshPendingCleanup();
        if (report.failures.length > 0) {
          notify(`已清理 ${report.cleanedCount} 个文件，${report.failures.length} 个文件未能删除，已加入待清理队列可重试。`, "warning");
        } else {
          notify(`已清理 ${report.cleanedCount} 个垃圾文件。`, "success");
        }
      });
    } finally {
      setCleanupBusy(false);
    }
  }, [notify, refreshPendingCleanup, runSettingsOperation, scanCandidates]);

  /** 仓库内条目由启动重放与「全部重试」处理；外部条目只走逐条确认。 */
  const repositoryCleanupCount = pendingCleanup
    .filter((entry) => !isExternalCleanupEntry(entry)).length;
  const pendingCleanupSummary = useMemo(() => {
    if (!settings.repository.ready) return "仓库不可用";
    if (pendingCleanup.length === 0) return "没有待清理的文件";
    const failed = pendingCleanup.filter((entry) => entry.lastError).length;
    const external = pendingCleanup.length - repositoryCleanupCount;
    const externalNote = external > 0
      ? `，另有 ${external} 项在仓库之外，需逐条确认后清理`
      : "";
    return `共 ${pendingCleanup.length} 项待清理${
      failed > 0 ? `，其中 ${failed} 项上次删除失败` : ""
    }${externalNote}`;
  }, [pendingCleanup, repositoryCleanupCount, settings.repository.ready]);

  return {
    pendingCleanup,
    externalCleanupTarget,
    setExternalCleanupTarget,
    scanCandidates,
    setScanCandidates,
    scanConfirmOpen,
    setScanConfirmOpen,
    cleanupBusy,
    repositoryCleanupCount,
    pendingCleanupSummary,
    storageOverview,
    storageDiskScan,
    externalStorage,
    externalStorageBusy,
    storageOverviewBusy,
    storageOverviewError,
    refreshPendingCleanup,
    retryCleanup,
    scanUnreferenced,
    purgeScanCandidates,
    refreshStorageOverview,
    scanStorageDisk,
    scanExternalStorage,
  };
}
