import { useEffect } from "react";
import { LoaderCircle, Settings, Trash2, X } from "lucide-react";
import { appApi } from "./api";
import { useAppRuntime } from "./appRuntimeContext";
import { useNotice } from "./noticeContext";
import { SETTINGS_PAGES } from "./useSettingsController";
import { errorMessage } from "../shared/errors";
import { ConfirmDialog } from "../shared/ConfirmDialog";
import type { AppSettings } from "./types";
import { BackupSettingsPage } from "./settings/BackupSettingsPage";
import { DebugSettingsPage } from "./settings/DebugSettingsPage";
import { ExternalArtworkSettingsPage } from "./settings/ExternalArtworkSettingsPage";
import { GeneralSettingsPage } from "./settings/GeneralSettingsPage";
import { PinBoardSettingsPage } from "./settings/PinBoardSettingsPage";
import { RepositorySettingsPage } from "./settings/RepositorySettingsPage";
import { SpaceSettingsPage } from "./settings/SpaceSettingsPage";
import { useT } from "../shared/i18n/index";

/** 设置弹窗外壳：导航、头部、底部操作区与跨页确认弹窗。各页只接收显式属性。 */
export function SettingsDialog({ onChangeRepository }: { onChangeRepository: () => void }) {
  const t = useT();
  const { settings, maintenance } = useAppRuntime();
  const { notify } = useNotice();
  const refreshStorageOverview = maintenance.refreshStorageOverview;

  // Hooks 必须在弹窗关闭的早退之前调用；空间页首次可见时读取一次 DB 口径。
  useEffect(() => {
    if (
      !settings.settingsOpen
      || settings.settingsPage !== "space"
      || !settings.repository.ready
    ) {
      return;
    }
    void refreshStorageOverview();
  }, [settings.repository.ready, settings.settingsOpen, settings.settingsPage, refreshStorageOverview]);

  if (!settings.settingsOpen || !settings.draft) return null;

  const {
    draft, snapshot, repository,
    settingsPage, setSettingsPage, busy, diagnostics,
  } = settings;
  const {
    settingsBusy,
    visibleSettingsRuntime,
    cancelPending,
    scanCandidates,
    scanConfirmOpen,
    setScanConfirmOpen,
    externalCleanupTarget,
    setExternalCleanupTarget,
  } = maintenance;

  const setPinBoardShortcut = (key: "lockShortcut" | "fullscreenShortcut", shortcut: string) => {
    settings.setDraft((current) => current
      ? { ...current, pinBoard: { ...current.pinBoard, [key]: shortcut } }
      : current);
  };

  const update = (patch: Partial<AppSettings>) => {
    settings.setDraft((current) => current ? { ...current, ...patch } : current);
  };

  const openFolder = async (
    command: "openSettingsDirectory" | "openLogDirectory" | "openLegalDirectory",
  ) => {
    try {
      await appApi[command]();
    } catch (error) {
      notify(errorMessage(error));
    }
  };

  return (
    <>
      <div className="dialog-backdrop" role="presentation" onMouseDown={() => settings.closeSettings()}>
        <section className="settings-dialog" role="dialog" aria-modal="true" aria-labelledby="settings-title" onMouseDown={(event) => event.stopPropagation()}>
          <header>
            <div className="settings-heading">
              <span className="settings-heading-icon"><Settings aria-hidden="true" size={18} /></span>
              <div>
                <h2 id="settings-title">{t("app.window.settings")}</h2>
                <small title={snapshot?.settingsPath}>{t("settings.dialog.subtitle")}</small>
              </div>
            </div>
            <button className="icon-button" type="button" title={t("settings.dialog.close")} onClick={() => settings.closeSettings()}><X aria-hidden="true" size={18} /></button>
          </header>

          <div className="settings-body">
            <nav className="settings-navigation" aria-label={t("settings.dialog.navigation-label")}>
              {SETTINGS_PAGES.map((page) => (
                <button
                  key={page.id}
                  type="button"
                  className={settingsPage === page.id ? "active" : ""}
                  onClick={() => setSettingsPage(page.id)}
                >
                  {t(page.label)}
                </button>
              ))}
            </nav>
            <div className="settings-content">
              {settingsPage === "general" && (
                <GeneralSettingsPage
                  draft={draft}
                  snapshot={snapshot}
                  update={update}
                  openFolder={openFolder}
                />
              )}

              {settingsPage === "repository" && (
                <RepositorySettingsPage
                  draft={draft}
                  repository={repository}
                  update={update}
                  settingsBusy={settingsBusy}
                  onChangeRepository={onChangeRepository}
                  scrubRepository={maintenance.scrubRepository}
                  cancelSettingsOperation={maintenance.cancelSettingsOperation}
                  visibleSettingsRuntime={visibleSettingsRuntime}
                  cancelPending={cancelPending}
                />
              )}

              {settingsPage === "space" && (
                <SpaceSettingsPage
                  repository={repository}
                  maintenance={maintenance}
                  settingsBusy={settingsBusy}
                  visibleSettingsRuntime={visibleSettingsRuntime}
                  cancelPending={cancelPending}
                />
              )}

              {settingsPage === "external" && (
                <ExternalArtworkSettingsPage
                  repository={repository}
                  maintenance={maintenance}
                  settingsBusy={settingsBusy}
                  cancelSettingsOperation={maintenance.cancelSettingsOperation}
                  visibleSettingsRuntime={visibleSettingsRuntime}
                  cancelPending={cancelPending}
                />
              )}

              {settingsPage === "backup" && (
                <BackupSettingsPage
                  draft={draft}
                  snapshot={snapshot}
                  repository={repository}
                  update={update}
                  settingsBusy={settingsBusy}
                  backupRepository={maintenance.backupRepository}
                  backupExternalArtworks={maintenance.backupExternalArtworks}
                  backupExternalError={maintenance.backupExternalError}
                  backupExternalSelection={maintenance.backupExternalSelection}
                  toggleBackupExternalArtwork={maintenance.toggleBackupExternalArtwork}
                  refreshBackupExternalArtworks={maintenance.refreshBackupExternalArtworks}
                  cancelSettingsOperation={maintenance.cancelSettingsOperation}
                  visibleSettingsRuntime={visibleSettingsRuntime}
                  cancelPending={cancelPending}
                  lastRepositoryBackup={maintenance.lastRepositoryBackup}
                />
              )}

              {settingsPage === "pin-board" && (
                <PinBoardSettingsPage
                  draft={draft}
                  update={update}
                  setPinBoardShortcut={setPinBoardShortcut}
                />
              )}

              {settingsPage === "debug" && (
                <DebugSettingsPage
                  diagnostics={diagnostics}
                  snapshot={snapshot}
                  onToggleDiagnostics={settings.toggleDiagnostics}
                  openFolder={openFolder}
                />
              )}
            </div>
          </div>

          <footer>
            <button className="secondary-button" type="button" onClick={() => settings.closeSettings()}>{t("common.action.cancel")}</button>
            <button className="primary-button" type="button" onClick={() => void settings.save()} disabled={settingsBusy}>
              {busy && <LoaderCircle className="spin" aria-hidden="true" size={16} />}
              {t("common.action.save")}
            </button>
          </footer>
        </section>
      </div>

      {scanConfirmOpen && scanCandidates && scanCandidates.length > 0 && (
        <ConfirmDialog
          view={{
            icon: <Trash2 size={20} />,
            eyebrow: t("settings.dialog.confirm.irreversible"),
            title: t("settings.dialog.scan.title"),
            subject: t("settings.dialog.scan.subject", { count: scanCandidates.length }),
            description: t("settings.dialog.scan.description"),
            detail: t("settings.dialog.scan.detail"),
            action: t("settings.dialog.scan.action", { count: scanCandidates.length }),
            danger: true,
          }}
          busy={maintenance.cleanupBusy}
          onCancel={() => setScanConfirmOpen(false)}
          onConfirm={() => void maintenance.purgeScanCandidates()}
        />
      )}

      {externalCleanupTarget && (
        <ConfirmDialog
          view={externalCleanupTarget.pathKind === "external_directory"
            ? {
              icon: <Trash2 size={20} />,
              eyebrow: t("settings.dialog.external.eyebrow"),
              title: t("settings.dialog.external.title"),
              subject: externalCleanupTarget.path,
              description: t("settings.dialog.external.description")
                + t("settings.dialog.external.detail-first"),
              detail: [
                // 作品行已随永久删除消失，标题查不到时用文件夹名标识这份数据。
                t("settings.dialog.external.work-title", { title: externalCleanupTarget.artworkTitle
                  ?? externalCleanupTarget.path.split(/[\\/]/).filter(Boolean).pop()
                  ?? t("settings.dialog.external.unknown-title") }),
                t("settings.dialog.external.detail-last"),
              ].join("\n"),
              action: t("settings.dialog.external.action"),
              danger: true,
              emphasis: true,
              slideToConfirm: true,
            }
            : {
              icon: <Trash2 size={20} />,
              eyebrow: t("settings.dialog.external-file.eyebrow"),
              title: t("settings.dialog.external-file.title"),
              subject: externalCleanupTarget.path,
              description: t("settings.dialog.external-file.description"),
              detail: [
                t("settings.dialog.external-file.work-title", { title: externalCleanupTarget.artworkTitle ?? t("settings.dialog.external.unknown-title") }),
                t("settings.dialog.external-file.expected-sha256", { hash: externalCleanupTarget.expectedSha256 ?? t("settings.dialog.external.unrecorded-sha256") }),
                t("settings.dialog.external-file.detail-last"),
              ].join("\n"),
              action: t("settings.dialog.external-file.action"),
              danger: true,
              emphasis: true,
              slideToConfirm: true,
            }}
          busy={maintenance.cleanupBusy}
          onCancel={() => setExternalCleanupTarget(null)}
          onConfirm={() => {
            const target = externalCleanupTarget;
            setExternalCleanupTarget(null);
            void maintenance.retryCleanup([target.id]);
          }}
        />
      )}
    </>
  );
}
