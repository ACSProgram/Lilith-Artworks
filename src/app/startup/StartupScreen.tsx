import { useState, type ReactNode } from "react";
import {
  AlertTriangle,
  Archive,
  FolderOpen,
  HardDriveDownload,
  LoaderCircle,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Undo2,
  X,
} from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { ConfirmDialog } from "../../shared/ConfirmDialog";
import { t, translateUiText, useT } from "../../shared/i18n/index";
import { formatProgressPercent } from "../../shared/format";
import { appApi } from "../api";
import type { UpgradeFailure, UpgradeReport } from "../types";
import type { StartupController } from "./useStartupController";

/** 提交路径的进度阶段 key，与 `library::upgrade::commit` 一一对应；进入后不再提供取消。 */
const COMMIT_PROGRESS_KEYS: ReadonlySet<string> = new Set([
  "progress.upgrade.verifying-source",
  "progress.upgrade.verifying-payloads",
  "progress.upgrade.preparing-commit",
  "progress.upgrade.moving-databases",
  "progress.upgrade.replacing-root",
  "progress.upgrade.self-check",
]);

/**
 * 开始界面：主窗口内的启动路由，不另做窗口外壳（计划决策 14）。
 *
 * 它承担首次配置、仓库选择、版本探测、升级确认、进度、失败决策与自检报告；
 * 主界面组件不在这一层挂载。“退出/不升级”经 `quit_application` 真正结束进程，
 * 不会被“关闭窗口即隐藏到托盘”的常规行为截走。
 */
export function StartupScreen({ controller }: { controller: StartupController }) {
  const t = useT();
  const { phase, startup, selfCheck, progress, error } = controller;
  const [confirm, setConfirm] = useState<"rollback" | "continue" | null>(null);
  const status = startup?.status ?? "noAddress";

  const runBackup = async () => {
    const target = await open({
      directory: true,
      multiple: false,
      title: t("app.startup.choose-backup-destination"),
    });
    if (typeof target === "string") {
      await controller.backupRepository(target);
    }
  };

  // 提交路径没有取消检查点：进入核对/提交阶段后不再提供取消。按稳定阶段 key 判断，
  // 不比较当前语言渲染出的文案。
  const committing = progress?.stageKey != null && COMMIT_PROGRESS_KEYS.has(progress.stageKey);

  return (
    <section className="startup-view">
      <article className="startup-card" aria-live="polite">
        <header className="startup-heading">
          <span className="startup-emblem"><Archive aria-hidden="true" size={22} /></span>
          <div>
            <AnimatedBrand />
            <p className="startup-subtitle">{headingFor(status, phase)}</p>
          </div>
          {startup?.path && (
            <span className="startup-path" title={startup.path}>{startup.path}</span>
          )}
        </header>

        {error && (
          <div className="startup-banner error" role="alert">
            <AlertTriangle aria-hidden="true" size={16} />
            <span>{error}</span>
          </div>
        )}

        <div className="startup-body">
          {(phase === "loading" || phase === "checking") && (
            <div className="startup-loading">
              <LoaderCircle className="spin" aria-hidden="true" size={20} />
              <span>{phase === "checking" ? t("app.startup.verifying-upgraded") : t("app.startup.reading-state")}</span>
            </div>
          )}

          {(phase === "upgrading" || phase === "backingUp") && (
            <div className="startup-progress">
              <strong>{progress?.label ?? (phase === "backingUp" ? t("app.startup.backing-up") : t("app.startup.upgrading"))}</strong>
              <ProgressBar current={progress?.current ?? 0} total={progress?.total ?? 0} />
              <small>{progress ? formatProgressPercent(progress.current, progress.total) : t("app.startup.preparing")}</small>
            </div>
          )}

          {phase !== "loading" && phase !== "checking" && phase !== "upgrading" && phase !== "backingUp" && (
            <Body controller={controller} onContinue={() => setConfirm("continue")} onRollback={() => setConfirm("rollback")} />
          )}
        </div>

        <footer className="startup-actions">
          <Actions
            controller={controller}
            committing={committing}
            onBackup={() => void runBackup()}
          />
        </footer>

        {selfCheck && !selfCheck.passed && (
          <div className="startup-banner warning" role="alert">
            <ShieldCheck aria-hidden="true" size={16} />
            <span>{t("app.startup.selfcheck-failed-prefix")}{translateUiText(selfCheck.error) || t("app.startup.unknown-error")}{t("app.startup.selfcheck-failed-suffix")}</span>
          </div>
        )}

        {controller.backupReport && (
          <div className="startup-note">
            {t("app.startup.backup-done", { files: controller.backupReport.fileCount, path: controller.backupReport.backupPath })}
          </div>
        )}
      </article>

      {confirm === "rollback" && (
        <ConfirmDialog
          view={{
            icon: <Undo2 size={20} />,
            eyebrow: t("app.startup.rollback-confirm.eyebrow"),
            title: t("app.startup.rollback-confirm.title"),
            subject: t("app.startup.rollback-confirm.subject"),
            description: t("app.startup.rollback-confirm.description"),
            detail: t("app.startup.rollback-confirm.detail"),
            action: t("app.startup.rollback"),
            danger: true,
          }}
          busy={false}
          onCancel={() => setConfirm(null)}
          onConfirm={() => {
            setConfirm(null);
            void controller.runUpgrade("rollback");
          }}
        />
      )}

      {confirm === "continue" && startup?.upgrade && (
        <ConfirmDialog
          view={{
            icon: <AlertTriangle size={20} />,
            eyebrow: t("app.startup.continue-confirm.eyebrow"),
            title: t("app.startup.continue-confirm.action"),
            subject: t("app.startup.continue-confirm.subject", { count: startup.upgrade.failed.length }),
            description: t("app.startup.continue-confirm.description"),
            detail: [
              ...startup.upgrade.failed.slice(0, 12).map((failure) =>
                t("app.startup.failure-entry", { title: failure.artworkId, reason: translateUiText(failure.reason) })),
              startup.upgrade.failed.length > 12 ? t("app.startup.more-failed", { count: startup.upgrade.failed.length - 12 }) : "",
              t("app.startup.continue-confirm.detail-recovery"),
              t("app.startup.continue-confirm.detail-old-root"),
            ].filter(Boolean).join("\n"),
            action: t("app.startup.continue-confirm.action"),
            danger: true,
            emphasis: true,
            slideToConfirm: true,
          }}
          busy={false}
          onCancel={() => setConfirm(null)}
          onConfirm={() => {
            setConfirm(null);
            void controller.runUpgrade("continue", { deleteOldVersion: true });
          }}
        />
      )}
    </section>
  );
}

/** 品牌名的逐字入场：字符拆成 span，读屏仍通过 aria-label 读出完整文本。 */
const BRAND_TEXT = "Lilith Artworks";

function AnimatedBrand() {
  return (
    <h1 className="startup-brand" aria-label={BRAND_TEXT}>
      {[...BRAND_TEXT].map((character, index) => (
        <span
          key={index}
          className="startup-brand-character"
          style={{ animationDelay: `${index * 45}ms` }}
          aria-hidden="true"
        >
          {character === " " ? "\u00A0" : character}
        </span>
      ))}
    </h1>
  );
}

function headingFor(status: string, phase: string): string {
  if (phase === "upgrading") return t("app.startup.heading.upgrading-repository");
  if (phase === "checking") return t("app.startup.heading.verifying-result");
  switch (status) {
    case "missing":
    case "emptyDirectory":
      return t("app.startup.heading.new-repository");
    case "oldVersion":
      return t("app.startup.heading.upgrade-required");
    case "pendingUpgrade":
      return t("app.startup.heading.upgrade-pending");
    case "ready":
      return t("app.startup.heading.repository-ready");
    case "tooNew":
      return t("app.startup.heading.repository-too-new");
    case "repositoryBusy":
      return t("app.startup.heading.repository-busy");
    case "maintenanceBusy":
    case "maintenanceStale":
      return t("app.startup.heading.repository-upgrading");
    case "notDirectory":
      return t("app.startup.heading.path-not-directory");
    case "nonRepositoryDirectory":
      return t("app.startup.heading.not-a-repository");
    case "unreadable":
      return t("app.startup.heading.unreadable-repository");
    case "noAddress":
      return t("app.startup.heading.choose-repository");
    default:
      return t("app.startup.heading.choose-repository");
  }
}

function ProgressBar({ current, total }: { current: number; total: number }) {
  const ratio = total > 0 ? Math.min(1, Math.max(0, current / total)) : 0;
  return (
    <div className="startup-progress-bar" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(ratio * 100)}>
      <span style={{ width: `${ratio * 100}%` }} />
    </div>
  );
}

function Body({
  controller,
  onContinue,
  onRollback,
}: {
  controller: StartupController;
  onContinue: () => void;
  onRollback: () => void;
}) {
  const t = useT();
  const startup = controller.startup;
  const status = startup?.status ?? "noAddress";
  const report = startup?.upgrade;

  switch (status) {
    case "noAddress":
      // 品牌与图标已在卡片头部（AnimatedBrand）出现，这里只写引导文案，避免重复。
      return <p className="startup-copy">{t("app.startup.no-address-description")}</p>;
    case "missing":
    case "emptyDirectory":
      return <Paragraph icon={<FolderOpen size={18} />} title={status === "missing" ? t("app.startup.directory-missing") : t("app.startup.empty-folder")}>
        {t("app.startup.new-repository-description")}</Paragraph>;
    case "notDirectory":
      return <Paragraph icon={<AlertTriangle size={18} />} title={t("app.startup.heading.path-not-directory")}>
        {t("app.startup.path-not-directory-description")}</Paragraph>;
    case "nonRepositoryDirectory":
      return <Paragraph icon={<AlertTriangle size={18} />} title={t("app.startup.heading.not-a-repository")}>
        {t("app.startup.non-repository-description")}</Paragraph>;
    case "unreadable":
      return <Paragraph icon={<AlertTriangle size={18} />} title={t("app.startup.heading.unreadable-repository")}>
        {translateUiText(startup?.error) || t("app.startup.unreadable-description")}
      </Paragraph>;
    case "tooNew":
      return <Paragraph icon={<AlertTriangle size={18} />} title={t("app.startup.too-new-title")}>
        {t("app.startup.too-new-description")}</Paragraph>;
    case "repositoryBusy":
      return <Paragraph icon={<LoaderCircle size={18} />} title={t("app.startup.repository-busy-title")}>
        {translateUiText(startup?.error) || t("app.startup.repository-busy-description")}
      </Paragraph>;
    case "maintenanceBusy":
      return <Paragraph icon={<LoaderCircle size={18} />} title={t("app.startup.maintenance-busy-title")}>
        {t("app.startup.maintenance-busy-description")}
        {startup?.maintenance && t("app.startup.maintenance-process", { pid: startup.maintenance.pid, role: startup.maintenance.role })}
      </Paragraph>;
    case "maintenanceStale":
      return <Paragraph icon={<AlertTriangle size={18} />} title={t("app.startup.maintenance-stale-title")}>
        {t("app.startup.maintenance-stale-description")}</Paragraph>;
    case "oldVersion":
      return <Paragraph icon={<HardDriveDownload size={18} />} title={t("app.startup.old-version-title", { version: startup?.version ?? "?", targetVersion: startup?.targetVersion ?? 7 })}>
        {t("app.startup.old-version-description")}</Paragraph>;
    case "pendingUpgrade": {
      const pending = report?.pending;
      const failures = report?.failed ?? pending?.failed ?? [];
      if (pending?.phase === "awaitingDecision" || report?.status === "decisionRequired") {
        return <DecisionBody report={report} failures={failures} onContinue={onContinue} onRollback={onRollback} />;
      }
      return <Paragraph icon={<RefreshCw size={18} />} title={t("app.startup.pending-upgrade-title")}>
        {t("app.startup.pending-phase", { phase: pending?.phase === "commitStarted" ? t("app.startup.pending-commit") : t("app.startup.pending-before-commit") })}
      </Paragraph>;
    }
    case "ready":
      if (controller.selfCheck && !controller.selfCheck.passed) {
        return <Paragraph icon={<AlertTriangle size={18} />} title={t("app.startup.selfcheck-failed-title")}>
          {translateUiText(controller.selfCheck.error) || t("app.startup.unknown-error")}{t("app.startup.selfcheck-retry-hint")}
        </Paragraph>;
      }
      return <div className="startup-loading"><LoaderCircle className="spin" size={20} /><span>{t("app.startup.entering-main")}</span></div>;
    default:
      return null;
  }
}

function DecisionBody({
  report,
  failures,
  onContinue,
  onRollback,
}: {
  report: UpgradeReport | null | undefined;
  failures: UpgradeFailure[];
  onContinue: () => void;
  onRollback: () => void;
}) {
  const t = useT();
  return <div className="startup-decision">
    <div className="startup-banner warning">
      <AlertTriangle size={16} />
      <span>{t("app.startup.decision-summary", { failed: failures.length, migrated: report?.migrated.length ?? 0 })}</span>
    </div>
    <ul className="startup-failure-list">
      {failures.slice(0, 20).map((failure) => (
        <li key={failure.artworkId}>
          <strong>{failure.artworkId}</strong>
          <small>{translateUiText(failure.reason)}</small>
        </li>
      ))}
      {failures.length > 20 && <li><small>{t("app.startup.more-failed", { count: failures.length - 20 })}</small></li>}
    </ul>
    <p className="startup-copy">
      {t("app.startup.decision-description")}</p>
    <div className="startup-decision-actions">
      <button className="secondary-button" type="button" onClick={onRollback}><Undo2 size={15} />{t("app.startup.rollback")}</button>
      <button className="danger-button solid" type="button" onClick={onContinue}><AlertTriangle size={15} />{t("app.startup.continue-confirm.action")}</button>
    </div>
  </div>;
}

function Paragraph({ icon, title, children }: { icon: ReactNode; title: string; children: ReactNode }) {
  return <div className="startup-paragraph">
    <span className="startup-paragraph-icon">{icon}</span>
    <div><h2>{title}</h2><p>{children}</p></div>
  </div>;
}

function Actions({
  controller,
  committing,
  onBackup,
}: {
  controller: StartupController;
  committing: boolean;
  onBackup: () => void;
}) {
  const t = useT();
  const { phase, startup, selfCheck } = controller;
  const status = startup?.status ?? "noAddress";

  if (phase === "loading" || phase === "checking") return null;

  if (phase === "backingUp") {
    return <button className="secondary-button" type="button" disabled={!controller.backupCanCancel} onClick={() => void controller.cancelBackup()}>
      <X size={15} />{t("app.startup.cancel-backup")}
    </button>;
  }

  if (phase === "upgrading") {
    return committing
      ? null
      : <button className="secondary-button" type="button" onClick={() => void controller.cancelUpgrade()}>
        <X size={15} />{t("app.startup.cancel-upgrade")}
      </button>;
  }

  const quit = <button className="text-button" type="button" onClick={() => void controller.quit()}>{t("app.startup.quit")}</button>;

  switch (status) {
    case "noAddress":
      return <>{quit}<button className="primary-button" type="button" onClick={() => void controller.chooseRepository()}><FolderOpen size={16} />{t("app.startup.choose-repository-folder-button")}</button></>;
    case "missing":
    case "emptyDirectory":
      return <>
        {quit}
        <button className="secondary-button" type="button" onClick={() => void controller.chooseRepository()}><FolderOpen size={15} />{t("app.startup.change-location")}</button>
        <button className="primary-button" type="button" onClick={() => void controller.createRepository()}><Sparkles size={16} />{t("app.startup.create-repository")}</button>
      </>;
    case "oldVersion":
      return <>
        <button className="text-button" type="button" onClick={() => void controller.quit()}>{t("app.startup.quit-without-upgrade")}</button>
        <button className="secondary-button" type="button" onClick={() => void controller.chooseRepository()}><FolderOpen size={15} />{t("app.startup.change-location")}</button>
        <button className="secondary-button" type="button" onClick={onBackup} disabled={controller.backupBusy}>
          {controller.backupBusy ? <LoaderCircle className="spin" size={15} /> : <Archive size={15} />}{t("app.startup.backup-all")}
        </button>
        <button className="primary-button" type="button" onClick={() => void controller.runUpgrade("build")}><HardDriveDownload size={16} />{t("app.startup.upgrade-button")}</button>
      </>;
    case "pendingUpgrade":
      if (controller.hasPendingDecision) {
        return quit;
      }
      return <>
        {quit}
        <button className="secondary-button" type="button" onClick={() => void controller.runUpgrade("rollback")}><Undo2 size={15} />{t("app.startup.rollback")}</button>
        <button className="primary-button" type="button" onClick={() => void controller.runUpgrade("build")}><RefreshCw size={16} />{t("app.startup.resume-upgrade")}</button>
      </>;
    case "repositoryBusy":
    case "maintenanceBusy":
      return <>{quit}<button className="secondary-button" type="button" onClick={() => void controller.retryProbe()}><RefreshCw size={15} />{t("app.startup.retry-probe")}</button></>;

    case "maintenanceStale": {
      const alreadyCurrent = startup?.version === startup?.targetVersion;
      return <>
        {quit}
        <button className="secondary-button" type="button" onClick={() => void controller.clearStaleMaintenance()}><X size={15} />{t("app.startup.clear-maintenance-marker")}</button>
        {!alreadyCurrent && (
          <button className="primary-button" type="button" onClick={() => void controller.runUpgrade("build", { takeOverExpiredLease: true })}><HardDriveDownload size={16} />{t("app.startup.take-over-and-upgrade")}</button>
        )}
      </>;
    }
    case "unreadable":
    case "notDirectory":
    case "nonRepositoryDirectory":
    case "tooNew":
      return <>
        {quit}
        <button className="secondary-button" type="button" onClick={() => void controller.retryProbe()}><RefreshCw size={15} />{t("app.startup.retry-probe")}</button>
        <button className="primary-button" type="button" onClick={() => void controller.chooseRepository()}><FolderOpen size={16} />{t("app.startup.change-repository")}</button>
      </>;
    case "ready":
      if (selfCheck && !selfCheck.passed) {
        return <>
          <button className="text-button" type="button" onClick={() => void controller.quit()}>{t("app.startup.quit")}</button>
          <button className="secondary-button" type="button" onClick={() => void appApi.openLogDirectory()}><ShieldCheck size={15} />{t("app.startup.view-diagnostics")}</button>
          <button className="primary-button" type="button" onClick={() => void controller.runSelfCheck()}><RefreshCw size={16} />{t("app.startup.retry-selfcheck")}</button>
        </>;
      }
      return null;
    default:
      return quit;
  }
}
