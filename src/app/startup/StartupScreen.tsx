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
import { translateUiText } from "../../shared/i18n/uiText";
import { formatProgressPercent } from "../../shared/format";
import { appApi } from "../api";
import type { UpgradeFailure, UpgradeReport } from "../types";
import type { StartupController } from "./useStartupController";

/**
 * 开始界面：主窗口内的启动路由，不另做窗口外壳（计划决策 14）。
 *
 * 它承担首次配置、仓库选择、版本探测、升级确认、进度、失败决策与自检报告；
 * 主界面组件不在这一层挂载。“退出/不升级”经 `quit_application` 真正结束进程，
 * 不会被“关闭窗口即隐藏到托盘”的常规行为截走。
 */
export function StartupScreen({ controller }: { controller: StartupController }) {
  const { phase, startup, selfCheck, progress, error } = controller;
  const [confirm, setConfirm] = useState<"rollback" | "continue" | null>(null);
  const status = startup?.status ?? "noAddress";

  const runBackup = async () => {
    const target = await open({
      directory: true,
      multiple: false,
      title: "选择备份保存位置",
    });
    if (typeof target === "string") {
      await controller.backupRepository(target);
    }
  };

  // 提交路径没有取消检查点：进入核对/提交阶段后不再提供取消。标签与
  // `library::upgrade::commit` 里的进度阶段一一对应。
  const committing = progress?.label
    ? ["核对源仓库", "核对作品载荷", "准备提交", "移动作品库", "替换根库", "自检"]
      .includes(progress.label)
    : false;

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
              <span>{phase === "checking" ? "正在校验升级后的仓库" : "正在读取仓库状态"}</span>
            </div>
          )}

          {(phase === "upgrading" || phase === "backingUp") && (
            <div className="startup-progress">
              <strong>{progress?.label ?? (phase === "backingUp" ? "正在备份仓库" : "正在升级")}</strong>
              <ProgressBar current={progress?.current ?? 0} total={progress?.total ?? 0} />
              <small>{progress ? formatProgressPercent(progress.current, progress.total) : "准备中"}</small>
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
            <span>升级后自检未通过：{translateUiText(selfCheck.error) || "未知错误"}。旧根库仍保留在升级暂存目录。</span>
          </div>
        )}

        {controller.backupReport && (
          <div className="startup-note">
            备份已完成：{controller.backupReport.fileCount} 个文件，保存到 {controller.backupReport.backupPath}
          </div>
        )}
      </article>

      {confirm === "rollback" && (
        <ConfirmDialog
          view={{
            icon: <Undo2 size={20} />,
            eyebrow: "升级暂存",
            title: "回退升级",
            subject: "丢弃这次构建的新数据库",
            description: "旧仓库不会被修改；已移动的暂存作品库会被清理。",
            detail: "回退后可以重新探测并再次升级。",
            action: "回退",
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
            eyebrow: "最高风险 · 不可撤销",
            title: "继续并删除旧版",
            subject: `${startup.upgrade.failed.length} 个作品的历史记录不会迁移`,
            description: "成功作品会进入新版本；失败作品只保留图片与成品文件，原来的分支、历史与发布记录在新仓库里不再存在。",
            detail: [
              ...startup.upgrade.failed.slice(0, 12).map((failure) =>
                `${failure.artworkId}：${translateUiText(failure.reason)}`),
              startup.upgrade.failed.length > 12 ? `另有 ${startup.upgrade.failed.length - 12} 个作品` : "",
              "唯一的恢复方式是在旧根库仍保留的窗口内，用旧版软件打开它与该作品的载荷。",
              "提交后新版本对其它作品的写入不会出现在旧根库里。",
            ].filter(Boolean).join("\n"),
            action: "继续并删除旧版",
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
  if (phase === "upgrading") return "正在升级仓库";
  if (phase === "checking") return "正在校验升级结果";
  switch (status) {
    case "missing":
    case "emptyDirectory":
      return "新建作品仓库";
    case "oldVersion":
      return "仓库需要升级";
    case "pendingUpgrade":
      return "上次升级等待处理";
    case "ready":
      return "仓库已就绪";
    case "tooNew":
      return "仓库版本过新";
    case "repositoryBusy":
      return "仓库正被占用";
    case "maintenanceBusy":
    case "maintenanceStale":
      return "仓库正在升级";
    case "notDirectory":
      return "所选路径不是文件夹";
    case "nonRepositoryDirectory":
      return "这不是 Lilith Artworks 仓库";
    case "unreadable":
      return "无法读取仓库";
    case "noAddress":
      return "选择作品仓库";
    default:
      return "选择作品仓库";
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
  const startup = controller.startup;
  const status = startup?.status ?? "noAddress";
  const report = startup?.upgrade;

  switch (status) {
    case "noAddress":
      // 品牌与图标已在卡片头部（AnimatedBrand）出现，这里只写引导文案，避免重复。
      return <p className="startup-copy">选择一个文件夹保存作品树、分支历史、素材板与认证记录。已有的旧版本仓库会先显示升级说明。</p>;
    case "missing":
    case "emptyDirectory":
      return <Paragraph icon={<FolderOpen size={18} />} title={status === "missing" ? "目录尚不存在" : "空文件夹"}>
        确认后会在这个位置新建一个 v7 仓库（每作品一个数据库）。只创建数据库与 artworks、temp 目录。
      </Paragraph>;
    case "notDirectory":
      return <Paragraph icon={<AlertTriangle size={18} />} title="所选路径不是文件夹">
        请选择一个文件夹，或换一个位置。
      </Paragraph>;
    case "nonRepositoryDirectory":
      return <Paragraph icon={<AlertTriangle size={18} />} title="这不是 Lilith Artworks 仓库">
        所选文件夹非空，且没有可读取的作品数据库。为避免把作品写进无关目录，这里不会就地新建。
      </Paragraph>;
    case "unreadable":
      return <Paragraph icon={<AlertTriangle size={18} />} title="无法读取仓库">
        {translateUiText(startup?.error) || "数据库损坏、缺少文件或被其它程序占用。"}
      </Paragraph>;
    case "tooNew":
      return <Paragraph icon={<AlertTriangle size={18} />} title="仓库由更新版本创建">
        当前软件无法打开这个仓库；请升级 Lilith Artworks 后再试，或换一个仓库。
      </Paragraph>;
    case "repositoryBusy":
      return <Paragraph icon={<LoaderCircle size={18} />} title="另一个程序正在写入这个仓库">
        {translateUiText(startup?.error) || "请关闭另一个 Lilith Artworks 进程或等待它完成当前操作后重新探测。"}
      </Paragraph>;
    case "maintenanceBusy":
      return <Paragraph icon={<LoaderCircle size={18} />} title="另一个程序正在升级这个仓库">
        请等待那次升级结束后重新探测。升级期间不要用旧版软件提交或修改仓库。
        {startup?.maintenance && `（进程 ${startup.maintenance.pid}，${startup.maintenance.role}）`}
      </Paragraph>;
    case "maintenanceStale":
      return <Paragraph icon={<AlertTriangle size={18} />} title="上次升级被中断">
        维护租约已过期。确认没有其它程序在升级后，可以清除它并继续；若上次升级已完成，清除后即可打开仓库。
      </Paragraph>;
    case "oldVersion":
      return <Paragraph icon={<HardDriveDownload size={18} />} title={`schema v${startup?.version ?? "?"} → v${startup?.targetVersion ?? 7}`}>
        升级会在暂存区构建新数据库，提交前旧仓库始终可用。成功后旧版软件不能再打开这个仓库；旧根库会保留到首次打开自检通过。
      </Paragraph>;
    case "pendingUpgrade": {
      const pending = report?.pending;
      const failures = report?.failed ?? pending?.failed ?? [];
      if (pending?.phase === "awaitingDecision" || report?.status === "decisionRequired") {
        return <DecisionBody report={report} failures={failures} onContinue={onContinue} onRollback={onRollback} />;
      }
      return <Paragraph icon={<RefreshCw size={18} />} title="可以继续上次的升级">
        上次停在{pending?.phase === "commitStarted" ? "提交" : "提交前"}阶段。继续会用同一份暂存完成提交；回退则丢弃暂存。
      </Paragraph>;
    }
    case "ready":
      if (controller.selfCheck && !controller.selfCheck.passed) {
        return <Paragraph icon={<AlertTriangle size={18} />} title="升级后自检未通过">
          {translateUiText(controller.selfCheck.error) || "未知错误"}。旧根库仍在，可以重试自检或查看诊断日志后退出。
        </Paragraph>;
      }
      return <div className="startup-loading"><LoaderCircle className="spin" size={20} /><span>正在进入主界面</span></div>;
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
  return <div className="startup-decision">
    <div className="startup-banner warning">
      <AlertTriangle size={16} />
      <span>{failures.length} 个作品未能迁移；另有 {report?.migrated.length ?? 0} 个作品已成功构建。</span>
    </div>
    <ul className="startup-failure-list">
      {failures.slice(0, 20).map((failure) => (
        <li key={failure.artworkId}>
          <strong>{failure.artworkId}</strong>
          <small>{translateUiText(failure.reason)}</small>
        </li>
      ))}
      {failures.length > 20 && <li><small>另有 {failures.length - 20} 个作品</small></li>}
    </ul>
    <p className="startup-copy">
      回退会保留旧仓库；继续会提交带失败标记的新版本，失败作品只留下载荷（图片与成品仍在），
      原来的历史与发布记录不再存在。
    </p>
    <div className="startup-decision-actions">
      <button className="secondary-button" type="button" onClick={onRollback}><Undo2 size={15} />回退</button>
      <button className="danger-button solid" type="button" onClick={onContinue}><AlertTriangle size={15} />继续并删除旧版</button>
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
  const { phase, startup, selfCheck } = controller;
  const status = startup?.status ?? "noAddress";

  if (phase === "loading" || phase === "checking") return null;

  if (phase === "backingUp") {
    return <button className="secondary-button" type="button" disabled={!controller.backupCanCancel} onClick={() => void controller.cancelBackup()}>
      <X size={15} />取消备份
    </button>;
  }

  if (phase === "upgrading") {
    return committing
      ? null
      : <button className="secondary-button" type="button" onClick={() => void controller.cancelUpgrade()}>
        <X size={15} />取消升级
      </button>;
  }

  const quit = <button className="text-button" type="button" onClick={() => void controller.quit()}>退出</button>;

  switch (status) {
    case "noAddress":
      return <>{quit}<button className="primary-button" type="button" onClick={() => void controller.chooseRepository()}><FolderOpen size={16} />选择仓库文件夹</button></>;
    case "missing":
    case "emptyDirectory":
      return <>
        {quit}
        <button className="secondary-button" type="button" onClick={() => void controller.chooseRepository()}><FolderOpen size={15} />更换位置</button>
        <button className="primary-button" type="button" onClick={() => void controller.createRepository()}><Sparkles size={16} />新建仓库</button>
      </>;
    case "oldVersion":
      return <>
        <button className="text-button" type="button" onClick={() => void controller.quit()}>不升级并退出</button>
        <button className="secondary-button" type="button" onClick={() => void controller.chooseRepository()}><FolderOpen size={15} />更换位置</button>
        <button className="secondary-button" type="button" onClick={onBackup} disabled={controller.backupBusy}>
          {controller.backupBusy ? <LoaderCircle className="spin" size={15} /> : <Archive size={15} />}备份整仓
        </button>
        <button className="primary-button" type="button" onClick={() => void controller.runUpgrade("build")}><HardDriveDownload size={16} />升级</button>
      </>;
    case "pendingUpgrade":
      if (controller.hasPendingDecision) {
        return quit;
      }
      return <>
        {quit}
        <button className="secondary-button" type="button" onClick={() => void controller.runUpgrade("rollback")}><Undo2 size={15} />回退</button>
        <button className="primary-button" type="button" onClick={() => void controller.runUpgrade("build")}><RefreshCw size={16} />继续升级</button>
      </>;
    case "repositoryBusy":
    case "maintenanceBusy":
      return <>{quit}<button className="secondary-button" type="button" onClick={() => void controller.retryProbe()}><RefreshCw size={15} />重新探测</button></>;

    case "maintenanceStale": {
      const alreadyCurrent = startup?.version === startup?.targetVersion;
      return <>
        {quit}
        <button className="secondary-button" type="button" onClick={() => void controller.clearStaleMaintenance()}><X size={15} />清除升级标记</button>
        {!alreadyCurrent && (
          <button className="primary-button" type="button" onClick={() => void controller.runUpgrade("build", { takeOverExpiredLease: true })}><HardDriveDownload size={16} />接管并升级</button>
        )}
      </>;
    }
    case "unreadable":
    case "notDirectory":
    case "nonRepositoryDirectory":
    case "tooNew":
      return <>
        {quit}
        <button className="secondary-button" type="button" onClick={() => void controller.retryProbe()}><RefreshCw size={15} />重新探测</button>
        <button className="primary-button" type="button" onClick={() => void controller.chooseRepository()}><FolderOpen size={16} />更换仓库</button>
      </>;
    case "ready":
      if (selfCheck && !selfCheck.passed) {
        return <>
          <button className="text-button" type="button" onClick={() => void controller.quit()}>退出</button>
          <button className="secondary-button" type="button" onClick={() => void appApi.openLogDirectory()}><ShieldCheck size={15} />查看诊断</button>
          <button className="primary-button" type="button" onClick={() => void controller.runSelfCheck()}><RefreshCw size={16} />重试自检</button>
        </>;
      }
      return null;
    default:
      return quit;
  }
}
