import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { appApi } from "../api";
import type {
  RepositoryBackupReport,
  StartupSelfCheck,
  StartupState,
  UpgradeReport,
} from "../types";
import { errorMessage } from "../../shared/errors";
import { isKeyedUiText, translateUiText, t, type UiText } from "../../shared/i18n/index";
import { setRuntimeEventRepositoryKey, useRuntimeSubscription } from "../../shared/useRuntimeSubscription";
import { preparePinBoardRuntimeChange } from "../../modules/pin-board/lifecycle";

export type StartupPhase = "loading" | "state" | "upgrading" | "backingUp" | "checking" | "ready";

export interface StartupProgress {
  label: string;
  /** 文案来自文案表时的稳定阶段 key（`UiText.key` 或本地静态 key）；旧事件阶段没有稳定 key。 */
  stageKey: string | null;
  current: number;
  total: number;
}

/** 进度文案的稳定 key：只认结构化 `UiText`，旧字符串阶段与兜底阶段返回 `null`。 */
function stageKeyOf(text: UiText | null | undefined): string | null {
  return isKeyedUiText(text) ? text.key : null;
}

export interface StartupController {
  phase: StartupPhase;
  startup: StartupState | null;
  selfCheck: StartupSelfCheck | null;
  progress: StartupProgress | null;
  error: string | null;
  backupReport: RepositoryBackupReport | null;
  backupBusy: boolean;
  backupCanCancel: boolean;
  ready: boolean;
  /** 探测到「可以进入主界面」的新仓库时递增，供 AppShell 重新读取仓库状态。 */
  repositoryRevision: number;
  hasPendingDecision: boolean;
  chooseRepository: () => Promise<void>;
  retryProbe: () => Promise<void>;
  createRepository: () => Promise<void>;
  runUpgrade: (
    action: "build" | "continue" | "rollback",
    options?: { deleteOldVersion?: boolean; takeOverExpiredLease?: boolean },
  ) => Promise<void>;
  cancelUpgrade: () => Promise<void>;
  runSelfCheck: () => Promise<void>;
  clearStaleMaintenance: () => Promise<void>;
  backupRepository: (destinationParent: string) => Promise<void>;
  cancelBackup: () => Promise<void>;
  quit: () => Promise<void>;
}

/**
 * 开始界面的状态机与升级动作编排。
 *
 * 它不依赖主界面的设置与运行状态 Provider：探测与升级命令自带仓库路径，进度只
 * 消费 `app_event` 的 `repository` 域事件。主界面就绪后再由 AppShell 刷新设置里的
 * 仓库状态。
 */
export function useStartupController(): StartupController {
  const [phase, setPhase] = useState<StartupPhase>("loading");
  const [startup, setStartup] = useState<StartupState | null>(null);
  const [selfCheck, setSelfCheck] = useState<StartupSelfCheck | null>(null);
  const [progress, setProgress] = useState<StartupProgress | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [backupReport, setBackupReport] = useState<RepositoryBackupReport | null>(null);
  const [backupBusy, setBackupBusy] = useState(false);
  const [backupOperationId, setBackupOperationId] = useState<string | null>(null);
  const [repositoryRevision, setRepositoryRevision] = useState(0);
  const mounted = useRef(true);
  /** 本次升级命令发出的时刻；任务列表兜底只认这之后启动的全仓任务。 */
  const upgradeStartedAt = useRef(0);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const applyState = useCallback((next: StartupState) => {
    // 事件桥按「当前仓库」过滤。主界面就绪后再选旧仓库升级时，设置里的仓库仍是
    // 上一个仓库，候选仓库的 repository 域进度事件会被全部丢掉；开始界面的每次
    // 探测都以候选路径为准，主界面接管后再由设置重新设置。
    setRuntimeEventRepositoryKey(next.path);
    setStartup(next);
    setSelfCheck(null);
    setError(null);
    setProgress(null);
    setRepositoryRevision((revision) => revision + 1);
    // 旧根库仍在时先跑一次自检；自检通过才进入 ready。
    setPhase(next.status === "ready" && !next.oldRootKept ? "ready" : "state");
  }, []);

  const refresh = useCallback(async () => {
    try {
      const next = await appApi.getStartupState();
      if (!mounted.current) return;
      applyState(next);
    } catch (cause) {
      if (!mounted.current) return;
      setPhase("state");
      setError(errorMessage(cause));
    }
  }, [applyState]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // 升级进度来自统一事件通道；开始界面不轮询主界面的运行状态 Provider。
  useRuntimeSubscription((event) => {
    if (phase === "backingUp" && event.domain === "maintenance") {
      if (event.type === "operationStarted" && event.operationId) {
        setBackupOperationId(event.operationId);
      }
      if (event.type === "operationProgress") {
        setProgress({
          label: translateUiText(event.phaseText) || event.phase || t("app.startup.backing-up"),
          stageKey: stageKeyOf(event.phaseText),
          current: event.current ?? 0,
          total: event.total ?? 0,
        });
      }
      if (event.type === "operationFinished") setProgress(null);
    }
    if (event.domain !== "repository") return;
    if (phase === "upgrading" && event.type === "operationStarted" && event.operationId) {
      setBackupOperationId(event.operationId);
    }
    if (event.type === "operationProgress") {
      setProgress({
        label: translateUiText(event.phaseText) || event.phase || t("app.startup.upgrading"),
        stageKey: stageKeyOf(event.phaseText),
        current: event.current ?? 0,
        total: event.total ?? 0,
      });
    } else if (event.type === "operationFinished") {
      setProgress(null);
    }
  }, { enabled: phase === "upgrading" || phase === "backingUp" });

  useEffect(() => {
    if (phase !== "backingUp") return undefined;
    let disposed = false;
    const poll = async () => {
      try {
        const runtime = await appApi.getBackupRuntimeStatus();
        const task = runtime.tasks?.find((item) => item.kind === "repositoryBackup" && item.repositoryMaintenance);
        if (!disposed && task) {
          setBackupOperationId((current) => current ?? task.operationId);
          setProgress({
            label: translateUiText(task.progressLabel) || t("app.startup.preparing-backup"),
            stageKey: stageKeyOf(task.progressLabel),
            current: task.progressCurrent,
            total: task.progressTotal,
          });
        }
      } catch { /* Operation result remains authoritative. */ }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 500);
    return () => { disposed = true; window.clearInterval(timer); };
  }, [phase]);

  // 升级没有独立的运行任务种类：`operationStarted` 事件是 operationId 的主要来源，
  // 任务列表只是兜底，避免单一事件丢失时取消按钮静默无效。兜底只取本次升级开始
  // 之后启动的全仓 `userOperation` 任务，别的全局写不会被当成取消目标。
  useEffect(() => {
    if (phase !== "upgrading") return undefined;
    let disposed = false;
    const poll = async () => {
      try {
        const runtime = await appApi.getBackupRuntimeStatus();
        const startedAt = upgradeStartedAt.current;
        const task = runtime.tasks?.find(
          (item) => item.taskKind === "userOperation"
            && item.scope === "global"
            && item.operationId
            && item.startedMs >= startedAt,
        );
        if (!disposed && task) {
          setBackupOperationId((current) => current ?? task.operationId);
        }
      } catch { /* Operation result remains authoritative. */ }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 500);
    return () => { disposed = true; window.clearInterval(timer); };
  }, [phase]);

  const chooseRepository = useCallback(async () => {
    const selected = await open({ directory: true, multiple: false, title: t("app.startup.choose-repository-folder") });
    if (typeof selected !== "string") return;
    // 主界面仍挂载时，先结算素材板再卸载工作区；结算失败即中止切换，保持旧仓库。
    if (phase === "ready") {
      try {
        await preparePinBoardRuntimeChange();
      } catch (cause) {
        setError(errorMessage(cause));
        return;
      }
    }
    setPhase("loading");
    try {
      const probed = await appApi.probeStartupPath(selected);
      // 当前版本的仓库是直接打开：选择它本身就是要用它，因此立即把路径写入设置。
      // 旧版本与空目录停在开始界面，等用户确认升级或新建后才写仓库与设置。
      const next = probed.status === "ready"
        ? await appApi.adoptStartupRepository(selected)
        : probed;
      if (!mounted.current) return;
      applyState(next);
    } catch (cause) {
      if (!mounted.current) return;
      setPhase(phase === "ready" ? "ready" : "state");
      setError(errorMessage(cause));
    }
  }, [applyState, phase]);

  const retryProbe = useCallback(async () => {
    setPhase("loading");
    await refresh();
  }, [refresh]);

  const createRepository = useCallback(async () => {
    const path = startup?.path ?? "";
    if (!path) return;
    setPhase("loading");
    setError(null);
    try {
      const next = await appApi.createStartupRepository(path);
      if (!mounted.current) return;
      applyState(next);
    } catch (cause) {
      if (!mounted.current) return;
      setPhase("state");
      setError(errorMessage(cause));
    }
  }, [applyState, startup?.path]);

  const handleUpgradeReport = useCallback((report: UpgradeReport) => {
    setProgress(null);
    if (report.status === "decisionRequired") {
      setStartup((current) => current ? { ...current, status: "pendingUpgrade", upgrade: report } : current);
      setPhase("state");
      return;
    }
    if (report.status === "committed" || report.status === "committedWithFailures") {
      setSelfCheck(null);
      setPhase("checking");
      void appApi.runStartupSelfCheck().then((result) => {
        if (!mounted.current) return;
        setSelfCheck(result);
        setStartup((current) => current ? { ...current, status: "ready", oldRootKept: result.oldRootKept } : current);
        setPhase("ready");
      }).catch((cause) => {
        if (!mounted.current) return;
        setSelfCheck({ passed: false, error: errorMessage(cause), oldRootKept: report.oldRootKept });
        setPhase("state");
      });
      return;
    }
    void refresh();
  }, [refresh]);

  const runUpgrade = useCallback(async (
    action: "build" | "continue" | "rollback",
    options?: { deleteOldVersion?: boolean; takeOverExpiredLease?: boolean },
  ) => {
    const path = startup?.path ?? "";
    if (!path) return;
    upgradeStartedAt.current = Date.now();
    setPhase("upgrading");
    setBackupOperationId(null);
    setError(null);
    setBackupReport(null);
    setProgress({ label: t("app.startup.preparing-upgrade"), stageKey: "app.startup.preparing-upgrade", current: 0, total: 0 });
    try {
      const report = await appApi.runStartupUpgrade(
        path,
        action,
        options?.deleteOldVersion ?? false,
        options?.takeOverExpiredLease ?? false,
      );
      if (!mounted.current) return;
      handleUpgradeReport(report);
    } catch (cause) {
      if (!mounted.current) return;
      setProgress(null);
      setPhase("state");
      setError(errorMessage(cause));
    }
  }, [handleUpgradeReport, startup?.path]);

  // 提交阶段开始后执行器不再检查取消，界面也不再显示这个按钮。取消目标以
  // `operationStarted` 事件为主，任务列表兜底为辅（见上方 `upgrading` 阶段的
  // 轮询）；两者都没有时按钮不做任何事，不去猜一个 id。
  const cancelUpgrade = useCallback(async () => {
    if (!backupOperationId) return;
    try {
      await appApi.cancelBackupOperation(backupOperationId);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  }, [backupOperationId]);

  const runSelfCheck = useCallback(async () => {
    setPhase("checking");
    setError(null);
    try {
      const result = await appApi.runStartupSelfCheck();
      if (!mounted.current) return;
      setSelfCheck(result);
      setStartup((current) => current ? { ...current, status: "ready", oldRootKept: result.oldRootKept } : current);
      setPhase(result.passed ? "ready" : "state");
    } catch (cause) {
      if (!mounted.current) return;
      setSelfCheck({ passed: false, error: errorMessage(cause), oldRootKept: startup?.oldRootKept ?? false });
      setPhase("state");
    }
  }, [startup?.oldRootKept]);

  const clearStaleMaintenance = useCallback(async () => {
    const path = startup?.path ?? "";
    if (!path) return;
    setPhase("loading");
    setError(null);
    try {
      const next = await appApi.clearStaleStartupMaintenance(path);
      if (!mounted.current) return;
      applyState(next);
    } catch (cause) {
      if (!mounted.current) return;
      setPhase("state");
      setError(errorMessage(cause));
    }
  }, [applyState, startup?.path]);

  const backupRepository = useCallback(async (destinationParent: string) => {
    const path = startup?.path ?? "";
    if (!path) return;
    setPhase("backingUp");
    setBackupOperationId(null);
    setBackupBusy(true);
    setProgress({ label: t("app.startup.preparing-backup"), stageKey: "app.startup.preparing-backup", current: 0, total: 0 });
    setBackupReport(null);
    setError(null);
    try {
      const report = await appApi.createStartupBackup(path, destinationParent);
      if (mounted.current) setBackupReport(report);
    } catch (cause) {
      if (mounted.current) setError(errorMessage(cause));
    } finally {
      if (mounted.current) {
        setBackupBusy(false);
        setBackupOperationId(null);
        setProgress(null);
        setPhase("state");
      }
    }
  }, [startup?.path]);

  const cancelBackup = useCallback(async () => {
    if (!backupOperationId) return;
    try {
      await appApi.cancelBackupOperation(backupOperationId);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  }, [backupOperationId]);

  const quit = useCallback(async () => {
    try {
      await appApi.quitApplication();
    } catch (cause) {
      setError(errorMessage(cause));
    }
  }, []);

  // 首次打开升级后的仓库时，`oldRootKept` 表示旧根库仍在；自检通过后才允许进入。
  useEffect(() => {
    if (
      phase === "state"
      && startup?.status === "ready"
      && startup.oldRootKept
      && selfCheck === null
    ) {
      void runSelfCheck();
    }
  }, [phase, runSelfCheck, selfCheck, startup?.oldRootKept, startup?.status]);

  const hasPendingDecision = useMemo(() => {
    const report = startup?.upgrade;
    return startup?.status === "pendingUpgrade"
      && (report?.pending?.phase === "awaitingDecision"
        || report?.status === "decisionRequired");
  }, [startup?.status, startup?.upgrade]);

  const ready = phase === "ready"
    && startup?.status === "ready"
    && (selfCheck === null || selfCheck.passed);

  return {
    phase,
    startup,
    selfCheck,
    progress,
    error,
    backupReport,
    backupBusy,
    backupCanCancel: backupBusy && backupOperationId !== null,
    ready,
    repositoryRevision,
    hasPendingDecision,
    chooseRepository,
    retryProbe,
    createRepository,
    runUpgrade,
    cancelUpgrade,
    runSelfCheck,
    clearStaleMaintenance,
    backupRepository,
    cancelBackup,
    quit,
  };
}
