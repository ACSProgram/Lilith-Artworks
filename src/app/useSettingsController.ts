import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type Dispatch,
  type SetStateAction,
} from "react";
import { appApi } from "./api";
import {
  PIN_BOARD_ARRANGEMENT_GAP_RATIO,
  PIN_BOARD_FULLSCREEN_SHORTCUT,
  PIN_BOARD_LOCK_SHORTCUT,
} from "../modules/pin-board/PinBoardModule";
import {
  diagnosticsLog,
  isTauriRuntime,
  startDiagnostics,
  type DiagnosticsStatus,
} from "../shared/diagnostics";
import { errorMessage } from "../shared/errors";
import { applySettings, translateUiText, type MessageKey, useT } from "../shared/i18n/index";
import type { Notify } from "../shared/notice";
import type { PinBoardTextureCacheLevel } from "../modules/pin-board/types";
import type {
  AppSettings,
  RepositoryStatus,
  SettingsSnapshot,
} from "./types";

export type SettingsPage = "general" | "repository" | "space" | "external" | "backup" | "pin-board" | "debug";

export const SETTINGS_PAGES: Array<{ id: SettingsPage; label: MessageKey }> = [
  { id: "general", label: "settings.nav.general" },
  { id: "repository", label: "settings.nav.repository" },
  { id: "space", label: "settings.nav.space" },
  { id: "external", label: "settings.nav.external" },
  { id: "backup", label: "settings.nav.backup" },
  { id: "pin-board", label: "settings.nav.pin-board" },
  { id: "debug", label: "settings.nav.debug" },
];

const EMPTY_REPOSITORY_STATUS: RepositoryStatus = {
  configured: false,
  ready: false,
  rootPath: "",
  databasePath: "",
  error: null,
};

/**
 * 启动时的清理队列重放：best-effort 的维护动作，不决定「仓库能不能显示」。
 *
 * 重放本身是写命令（要取仓库写锁），自动备份刚启动时经常正好持锁；因此它作为
 * 独立异步步骤运行，失败只留一条诊断日志，等下一次启动或用户手动重试。
 */
async function replayCleanupQueue(): Promise<void> {
  try {
    // 先走只读命令：队列为空是启动时的常态，此时完全不必去抢写锁。
    const pending = await appApi.listPendingFileCleanup();
    if (pending.length === 0) return;
    const report = await appApi.retryFileCleanup([]);
    if (report.failures.length > 0) {
      diagnosticsLog(
        "info",
        `startup cleanup replay left ${report.failures.length} file(s) pending`,
      );
    }
  } catch (error) {
    diagnosticsLog("info", `startup cleanup replay skipped: ${errorMessage(error)}`);
  }
}

export interface SettingsController {
  snapshot: SettingsSnapshot | null;
  draft: AppSettings | null;
  setDraft: Dispatch<SetStateAction<AppSettings | null>>;
  repository: RepositoryStatus;
  refreshRepository: () => Promise<void>;
  repositoryLabel: string;
  settingsOpen: boolean;
  settingsPage: SettingsPage;
  setSettingsPage: (page: SettingsPage) => void;
  busy: boolean;
  /**
   * 首次设置加载失败。失败时不猜系统语言，按默认中文继续挂载界面，
   * 由既有提示与开始界面报告错误，而不是把窗口停在空白底色。
   */
  initialLoadFailed: boolean;
  diagnostics: DiagnosticsStatus | null;
  pinBoardSettings: {
    arrangementGapRatio: number;
    textureCacheLevel: PinBoardTextureCacheLevel;
    autosave: boolean;
    lockShortcut: string;
    fullscreenShortcut: string;
  };
  openSettings: () => void;
  closeSettings: () => void;
  save: () => Promise<void>;
  toggleDiagnostics: (enabled: boolean) => Promise<void>;
}

/**
 * 设置页与仓库状态的唯一前端控制器。设置保存仍由后端 `SettingsService` 做
 * revision/CAS；这里负责设置加载、仓库状态刷新与冲突后的重新加载。更换仓库
 * （含素材板结算、探测与显式升级）由开始界面负责。
 */
export function useSettingsController(notify: Notify): SettingsController {
  const [snapshot, setSnapshot] = useState<SettingsSnapshot | null>(null);
  const [draft, setDraft] = useState<AppSettings | null>(null);
  const [repository, setRepository] = useState<RepositoryStatus>(EMPTY_REPOSITORY_STATUS);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsPage, setSettingsPage] = useState<SettingsPage>("general");
  const [busy, setBusy] = useState(true);
  const [initialLoadFailed, setInitialLoadFailed] = useState(false);
  const [diagnostics, setDiagnostics] = useState<DiagnosticsStatus | null>(null);
  const tr = useT();

  const load = useCallback(async () => {
    setBusy(true);
    try {
      const nextSnapshot = await appApi.getSettings();
      // 语言先应用再写快照：同一同步批次内完成，子组件不会先用旧语言渲染一帧。
      applySettings(nextSnapshot.settings.language, nextSnapshot.resolvedLocale);
      setSnapshot(nextSnapshot);
      setDraft(nextSnapshot.settings);
      if (nextSnapshot.warning) notify(translateUiText(nextSnapshot.warning), "warning");
      else notify(null);
    } catch (error) {
      setInitialLoadFailed(true);
      notify(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }, [notify]);

  /**
   * 开始界面确认仓库已就绪后才读取仓库状态。
   *
   * 启动时不能先调用 `getRepositoryStatus`：它会走按当前版本打开仓库的路径，对
   * 旧仓库触发迁移，破坏「升级确认前不写仓库」。因此这里与 `load` 分开，由
   * `AppShell` 在 `startup.ready` 之后调用。
   */
  const refreshRepository = useCallback(async () => {
    try {
      const nextRepository = await appApi.getRepositoryStatus();
      setRepository(nextRepository);
      if (nextRepository.ready) {
        notify(null);
        void replayCleanupQueue();
      } else if (nextRepository.error) {
        notify(translateUiText(nextRepository.error));
      }
    } catch (error) {
      notify(errorMessage(error));
    }
  }, [notify]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    if (!isTauriRuntime()) return undefined;
    let disposed = false;
    let dispose: (() => void) | null = null;
    void appApi.getDiagnosticsStatus()
      .then((status) => {
        if (!disposed) setDiagnostics(status);
      })
      .catch(() => undefined);
    void startDiagnostics().then((off) => {
      if (disposed) off();
      else dispose = off;
    });
    return () => {
      disposed = true;
      dispose?.();
    };
  }, []);

  const repositoryLabel = useMemo(() => {
    if (repository.ready) return tr("app.repository.ready");
    if (repository.configured) return tr("app.repository.unavailable");
    return tr("app.repository.not-configured");
  }, [repository, tr]);

  const pinBoardSettings = useMemo(() => ({
    arrangementGapRatio: snapshot?.settings.pinBoard?.arrangementGapRatio ?? PIN_BOARD_ARRANGEMENT_GAP_RATIO,
    textureCacheLevel: snapshot?.settings.pinBoard?.textureCacheLevel ?? "medium",
    autosave: snapshot?.settings.pinBoard?.autosave ?? false,
    lockShortcut: snapshot?.settings.pinBoard?.lockShortcut ?? PIN_BOARD_LOCK_SHORTCUT,
    fullscreenShortcut: snapshot?.settings.pinBoard?.fullscreenShortcut ?? PIN_BOARD_FULLSCREEN_SHORTCUT,
  }), [snapshot]);

  const openSettings = useCallback(() => {
    setSettingsOpen(true);
    void appApi.getSettings().then((next) => {
      applySettings(next.settings.language, next.resolvedLocale);
      setSnapshot(next);
      setDraft(next.settings);
    }).catch((error) => notify(errorMessage(error)));
  }, [notify]);

  const closeSettings = useCallback(() => {
    setSettingsOpen(false);
  }, []);

  const save = useCallback(async () => {
    if (!draft) return;
    setBusy(true);
    notify(null);
    try {
      // 仓库位置不再由设置页修改；保存只提交其它偏好。更换仓库走开始界面，
      // 由它负责素材板结算、探测与显式升级。
      const next = await appApi.saveSettings(draft, false);
      applySettings(next.settings.language, next.resolvedLocale);
      setSnapshot(next);
      setDraft(next.settings);
      setSettingsOpen(false);
    } catch (error) {
      notify(errorMessage(error));
      if ((error as { code?: string }).code === "settings_conflict") {
        // 冲突时只能以磁盘上的新快照为准；重载后弹窗保持打开，由用户重新确认。
        // 保留未保存编辑会掩盖托盘/窗口写入，因此这里明确丢弃草稿。
        try {
          const [nextSnapshot, nextRepository] = await Promise.all([
            appApi.getSettings(),
            appApi.getRepositoryStatus(),
          ]);
          applySettings(nextSnapshot.settings.language, nextSnapshot.resolvedLocale);
          setSnapshot(nextSnapshot);
          setDraft(nextSnapshot.settings);
          setRepository(nextRepository);
        } catch {
          // 原冲突已经提示；重载失败不覆盖它。
        }
      }
    } finally {
      setBusy(false);
    }
  }, [draft, notify]);

  const toggleDiagnostics = useCallback(async (enabled: boolean) => {
    try {
      setDiagnostics(await appApi.setDiagnosticsEnabled(enabled));
    } catch (error) {
      notify(errorMessage(error));
    }
  }, [notify]);

  return {
    snapshot,
    draft,
    setDraft,
    repository,
    refreshRepository,
    repositoryLabel,
    settingsOpen,
    settingsPage,
    setSettingsPage,
    busy,
    initialLoadFailed,
    diagnostics,
    pinBoardSettings,
    openSettings,
    closeSettings,
    save,
    toggleDiagnostics,
  };
}
