import { open, save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle, Ban, Check, ChevronDown, CircleHelp, Copy, Eraser, FileOutput, FilePenLine,
  FolderOpen, GitBranch, GitFork, LoaderCircle, RotateCcw, Timer, Trash2, X,
} from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import type { ReactNode } from "react";
import { ConfirmDialog as SharedConfirmDialog } from "../../shared/ConfirmDialog";
import type { ConfirmView } from "../../shared/ConfirmDialog";
import { PromptDialog } from "../../shared/ui/PromptDialog";
import { checkModeLabel, describeCheckRun, formatCheckElapsed, formatClockTime } from "./historyModel";
import { t, translateUiText, useT, useLocale, formatDateTime } from "../../shared/i18n/index";
import { useBranchSettingsDraft } from "./useBranchSettingsDraft";
import type { BranchSettingsSaveState } from "./useBranchSettingsDraft";
import type { ArtworkBranch, HistoryNode, UpdateBranchBackupRequest } from "./types";

export function BranchScheduleStatus({
  branch,
  onReverify,
}: {
  branch: ArtworkBranch;
  onReverify?: (branchId: string) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  const [verifyCopyState, setVerifyCopyState] = useState<"idle" | "copied" | "failed">("idle");
  const lastErrorText = translateUiText(branch.lastError);
  const verifyErrorText = translateUiText(branch.verifyError);

  useEffect(() => setCopyState("idle"), [branch.id, lastErrorText]);
  useEffect(() => setVerifyCopyState("idle"), [branch.id, verifyErrorText]);

  const copyText = async (value: string | null, setState: (state: "copied" | "failed") => void) => {
    if (!value) return;
    try {
      await navigator.clipboard.writeText(value);
      setState("copied");
    } catch {
      setState("failed");
    }
  };

  // 状态块排成「时间 / 状态」两列：左列是上次检查时间与检查方式（值与冒号对齐），
  // 右列两行状态并列。间隔与两个开关已经在上方控件里，这里不再复述。
  const checkRun = describeCheckRun(branch);
  const successTime = branch.lastSuccessMs == null ? null : formatClockTime(branch.lastSuccessMs);
  const successTitle = branch.lastSuccessMs == null
    ? undefined
    : t("history.schedule.last-success-title", { time: String(formatDateTime(branch.lastSuccessMs, locale)) });
  const checkTitle = checkRun == null ? undefined : t("history.schedule.last-check-title", { checkRun: String(checkRun) });

  const backupRow: { icon: ReactNode; label: string; error: boolean } =
    branch.finalArtifactLocked
      ? { icon: <Ban aria-hidden="true" size={16} />, label: t("history.schedule.final-artifact-locked", { count: String(branch.publishedCount) }), error: false }
      : branch.lastError && !branch.backupEnabled
        ? { icon: <AlertTriangle aria-hidden="true" size={16} />, label: t("history.schedule.backup-disabled-with-failures", { count: String(branch.consecutiveBackupFailures) }), error: true }
        : branch.lastError
          ? { icon: <AlertTriangle aria-hidden="true" size={16} />, label: t("history.schedule.state.backup-failed-retrying"), error: true }
          : branch.backupEnabled
            ? { icon: <Check aria-hidden="true" size={16} />, label: t("history.schedule.state.backup-ok"), error: false }
            : { icon: null, label: t("history.schedule.state.backup-disabled"), error: false };

  // 左列只放「什么时候」和「上一次怎么查的」：失败或关闭时时间要说明是哪次成功，
  // 否则单看一个时刻会被误读成刚刚。
  const successFailed = Boolean(branch.lastError) || !branch.backupEnabled;
  const successDetail = successTime
    ?? (branch.backupEnabled && !branch.lastError && !branch.finalArtifactLocked ? t("history.schedule.no-success-yet") : "");
  const checkDetail = branch.backupEnabled && !branch.finalArtifactLocked && branch.lastCheckMode
    ? {
      label: t("history.schedule.check-mode-prefix", { mode: String(checkModeLabel(branch.lastCheckMode)) }),
      value: branch.lastCheckElapsedMs == null
        ? "—"
        : formatCheckElapsed(branch.lastCheckElapsedMs),
    }
    : null;

  // 两类问题分开数：确认坏掉的和没有结论的不能混成一句，否则用户会以为都坏了。
  const verifySummary = [
    branch.verifyFailureCount > 0
      ? t("history.schedule.verify-failed-summary", { count: String(branch.verifyFailureCount) })
      : null,
    branch.verifyUnverifiableCount > 0
      ? t("history.schedule.verify-unverifiable-summary", { count: String(branch.verifyUnverifiableCount) })
      : null,
  ].filter(Boolean).join(" · ");

  return <div className="branch-status">
    <div className="branch-status-details">
      {successDetail && <div className="branch-status-detail" title={successTitle}>
        <span className="branch-status-label">{successFailed ? t("history.schedule.last-success-label") : t("history.schedule.last-check-label")}</span>
        <span className="branch-status-value">{successDetail}</span>
      </div>}
      {checkDetail && <div className="branch-status-detail" title={checkTitle}>
        <span className="branch-status-label">{checkDetail.label}</span>
        <span className="branch-status-value">{checkDetail.value}</span>
      </div>}
    </div>
    <div className="branch-status-states">
      <div className={`branch-schedule${backupRow.error ? " error" : ""}`}>
        {backupRow.icon}
        <span className="branch-schedule-summary">{backupRow.label}</span>
        {branch.lastError && <details className="branch-error-details">
          <summary className="icon-button" role="button" aria-label={t("history.schedule.view-error-details")} title={t("history.schedule.view-error-details")}>
            <ChevronDown aria-hidden="true" size={14} />
          </summary>
          <div className="branch-error-popover">
            <header>
              <strong>{t("history.schedule.error-details-title")}</strong>
              <button
                className="icon-button"
                type="button"
                aria-label={t("history.schedule.copy-error-details")}
                title={copyState === "copied" ? t("common.action.copied") : copyState === "failed" ? t("history.schedule.copy-failed") : t("history.schedule.copy-full-error")}
                onClick={() => void copyText(lastErrorText, setCopyState)}
              >
                {copyState === "copied" ? <Check aria-hidden="true" size={14} /> : <Copy aria-hidden="true" size={14} />}
              </button>
            </header>
            <pre>{lastErrorText}</pre>
            {copyState === "failed" && <small role="status">{t("history.schedule.copy-failed-hint")}</small>}
          </div>
        </details>}
      </div>
      {!branch.verifyError && branch.verifiedMs != null && <div
        className="branch-schedule verify-ok"
        title={t("history.schedule.last-verified-title", { time: String(formatDateTime(branch.verifiedMs, locale)) })}
      >
        <Check aria-hidden="true" size={16} />
        <span className="branch-schedule-summary">{t("history.schedule.verify-ok")}</span>
      </div>}
      {branch.verifyError && <div className={`branch-schedule verify-error ${branch.verifyIssue ?? "damaged"}`}>
        {branch.verifyIssue === "unverifiable"
          ? <CircleHelp aria-hidden="true" size={16} />
          : <AlertTriangle aria-hidden="true" size={16} />}
        <span className="branch-schedule-summary">{verifySummary}</span>
        <details className="branch-error-details">
          <summary className="icon-button" role="button" aria-label={t("history.schedule.view-verify-issues")} title={t("history.schedule.view-verify-issues")}>
            <ChevronDown aria-hidden="true" size={14} />
          </summary>
          <div className="branch-error-popover">
            <header>
              <strong>{t("history.schedule.verify-issues-title")}</strong>
              <button
                className="icon-button"
                type="button"
                aria-label={t("history.schedule.copy-verify-details")}
                title={verifyCopyState === "copied" ? t("common.action.copied") : verifyCopyState === "failed" ? t("history.schedule.copy-verify-failed") : t("history.schedule.copy-details")}
                onClick={() => void copyText(verifyErrorText, setVerifyCopyState)}
              >
                {verifyCopyState === "copied" ? <Check aria-hidden="true" size={14} /> : <Copy aria-hidden="true" size={14} />}
              </button>
            </header>
            <details className="branch-verify-details" open>
              <summary>{t("history.schedule.details-summary")}</summary>
              <pre>{verifyErrorText}</pre>
            </details>
            {verifyCopyState === "failed" && <small role="status">{t("history.schedule.copy-failed-hint")}</small>}
            <div className="branch-verify-actions">
              <small>{t("history.schedule.reverify-hint")}</small>
              {onReverify && <button
                className="secondary-button"
                type="button"
                onClick={() => void onReverify(branch.id)}
              >{t("history.schedule.reverify-button")}</button>}
            </div>
          </div>
        </details>
      </div>}
    </div>
  </div>;
}

/**
 * 「在文件管理器中显示」动作。由应用层注入（`appApi.revealPathInFolder`），历史模块
 * 不导入 `app/api`；未注入时分支设置不渲染该入口。
 */
export type RevealPathAction = (path: string) => void | Promise<void>;

export function BranchSettings({
  branch,
  disabled,
  saveLocked,
  onSave,
  onRevealPath,
}: {
  branch: ArtworkBranch;
  /** 只锁草稿输入：本页自己的操作进行时为真。 */
  disabled: boolean;
  /** 锁写回：后台任务占用运行锁时为真，草稿保留并显示「未保存」。 */
  saveLocked: boolean;
  onSave: (request: Omit<UpdateBranchBackupRequest, "artworkId">) => Promise<void>;
  onRevealPath?: RevealPathAction;
}) {
  const t = useT();
  const {
    title,
    setTitle,
    setEnabled,
    backupInterval,
    setBackupInterval,
    quick,
    setQuick,
    sourcePath,
    setSourcePath,
    hasSource,
    effectiveEnabled,
    saveState,
  } = useBranchSettingsDraft(branch, disabled, saveLocked, onSave);

  const pathActionsDisabled = disabled || branch.finalArtifactLocked;
  const chooseSource = async () => {
    const value = await open({ directory: false, multiple: false, title: t("history.branch-settings.choose-work-file-title") });
    if (typeof value === "string") setSourcePath(value);
  };
  const revealSource = async () => {
    if (!onRevealPath) return;
    try {
      await onRevealPath(sourcePath);
    } catch {
      // 失败时静默：文件可能刚被移动，下一次保存路径时会重新校验。
    }
  };

  return <div className="branch-settings">
    <div className="branch-primary">
      <GitBranch aria-hidden="true" size={18} />
      <div className="branch-summary">
        <div className="branch-title-row">
          <label className="branch-title-field">
            <span>{t("history.branch-settings.current-branch")}</span>
            <input
              aria-label={t("history.branch-settings.name-aria-label")}
              value={title}
              maxLength={160}
              disabled={disabled}
              onChange={(event) => setTitle(event.target.value)}
            />
          </label>
          <SaveIndicator state={saveState} />
        </div>
        <div className="branch-source-file">
          <span>{t("history.branch-settings.work-file")}</span>
          {hasSource
            ? <strong aria-label={t("history.branch-settings.work-file")} title={sourcePath}>{sourcePath}</strong>
            : <em aria-label={t("history.branch-settings.work-file")}>{t("history.branch-settings.no-work-file")}</em>}
          <div className="branch-source-actions">
            {hasSource
              ? <>
                {onRevealPath && <button className="icon-button" type="button" title={t("history.branch-settings.reveal-folder")} disabled={pathActionsDisabled} onClick={() => void revealSource()}><FolderOpen aria-hidden="true" size={15} /></button>}
                <button className="icon-button" type="button" title={t("history.branch-settings.change-work-file")} disabled={pathActionsDisabled} onClick={() => void chooseSource()}><FilePenLine aria-hidden="true" size={15} /></button>
                <button className="icon-button" type="button" title={t("history.branch-settings.clear-work-file")} disabled={pathActionsDisabled} onClick={() => setSourcePath("")}><Eraser aria-hidden="true" size={15} /></button>
              </>
              : <button className="primary-button branch-source-pick" type="button" title={t("history.branch-settings.choose-work-file")} disabled={pathActionsDisabled} onClick={() => void chooseSource()}><FilePenLine aria-hidden="true" size={15} />{t("history.branch-settings.choose-file")}</button>}
          </div>
        </div>
      </div>
    </div>
    <div className="branch-backup-controls">
      <Timer aria-hidden="true" size={18} />
      <div className="backup-toggles">
        <div className="backup-toggle-row">
          <label className="backup-toggle">
            <span>{t("history.branch-settings.auto-backup")}</span>
            <input
              aria-label={t("history.branch-settings.auto-backup")}
              className="switch-input"
              type="checkbox"
              checked={effectiveEnabled}
              disabled={disabled || branch.finalArtifactLocked || !hasSource}
              onChange={(event) => setEnabled(event.target.checked)}
            />
          </label>
          <label className="backup-interval">
            <span>{t("history.branch-settings.every-prefix")}</span>
            <input
              aria-label={t("history.branch-settings.interval-aria")}
              type="number"
              min={1}
              max={10_080}
              value={backupInterval}
              disabled={disabled || !effectiveEnabled || branch.finalArtifactLocked}
              onChange={(event) => setBackupInterval(Number(event.target.value))}
            />
            <span>{t("history.branch-settings.minutes-suffix")}</span>
          </label>
        </div>
        <div className="backup-toggle-row">
          <label className="backup-toggle">
            <span>{t("history.branch-settings.quick-check")}</span>
            <input
              aria-label={t("history.branch-settings.quick-check")}
              className="switch-input"
              type="checkbox"
              checked={quick}
              disabled={disabled || !effectiveEnabled || branch.finalArtifactLocked}
              onChange={(event) => setQuick(event.target.checked)}
            />
          </label>
          <span className="backup-toggle-hint">
            {!effectiveEnabled ? t("history.branch-settings.quick-hint-follow-backup") : quick ? t("history.branch-settings.quick-hint-skip-unchanged") : t("history.branch-settings.quick-hint-full-verify")}
          </span>
        </div>
      </div>
    </div>
  </div>;
}

function SaveIndicator({ state }: { state: BranchSettingsSaveState }) {
  const t = useT();
  return <span className={`save-state ${state}`} role="status">
    {state === "saving" && <LoaderCircle className="spin" size={13} />}
    {state === "saved" && <Check size={13} />}
    {state === "error" && <AlertTriangle size={13} />}
    {state === "saving" ? t("history.branch-settings.save-state.saving") : state === "dirty" ? t("history.branch-settings.save-state.dirty") : state === "error" ? t("history.branch-settings.save-state.error") : t("history.branch-settings.save-state.saved")}
  </span>;
}

export function ForkDialog({
  node,
  busy,
  onClose,
  onSubmit,
}: {
  node: HistoryNode;
  busy: boolean;
  onClose: () => void;
  onSubmit: (title: string, sourcePath: string) => Promise<void>;
}) {
  const t = useT();
  const [title, setTitle] = useState(t("history.fork.default-title", { title: String(node.title) }));
  const [sourcePath, setSourcePath] = useState("");
  const choose = async () => {
    const value = await open({ directory: false, multiple: false, title: t("history.branch-settings.choose-work-file-title") });
    if (typeof value === "string") setSourcePath(value);
  };
  return <div className="dialog-backdrop" onMouseDown={onClose}>
    <form className="node-editor" role="dialog" aria-modal="true" onMouseDown={(event) => event.stopPropagation()} onSubmit={(event) => {
      event.preventDefault();
      if (title.trim() && sourcePath && !busy) void onSubmit(title.trim(), sourcePath);
    }}>
      <header><div><small>{t("history.fork.eyebrow")}</small><h2>{t("history.fork.title", { title: node.title })}</h2></div><button className="icon-button" type="button" title={t("common.action.close")} onClick={onClose}><X size={18} /></button></header>
      <div className="editor-fields">
        <label><span>{t("history.fork.branch-name-label")}</span><input autoFocus maxLength={160} value={title} onChange={(event) => setTitle(event.target.value)} /></label>
        <label><span>{t("history.branch-settings.work-file")}</span><div className="path-control"><input value={sourcePath} readOnly /><button className="secondary-button" type="button" onClick={() => void choose()}>{t("common.action.browse")}</button></div></label>
      </div>
      <footer><button className="text-button" type="button" onClick={onClose}>{t("common.action.cancel")}</button><button className="primary-button" type="submit" disabled={!title.trim() || !sourcePath || busy}><GitFork size={16} />{t("history.fork.create-button")}</button></footer>
    </form>
  </div>;
}

export function EditNodeDialog({
  initialValue,
  busy,
  onClose,
  onSubmit,
}: {
  initialValue: string;
  busy: boolean;
  onClose: () => void;
  onSubmit: (value: string) => Promise<void>;
}) {
  const t = useT();
  return <PromptDialog
    title={t("history.action.edit-node-name")}
    eyebrow={t("history.edit-dialog.eyebrow")}
    label={t("history.branch-settings.name-aria-label")}
    initialValue={initialValue}
    confirmLabel={t("common.action.save")}
    busy={busy}
    onCancel={onClose}
    onConfirm={(value) => void onSubmit(value)}
  />;
}

export type ConfirmRequest =
  | { kind: "delete-nodes"; node: HistoryNode; branch: ArtworkBranch; descendantCount: number }
  | { kind: "delete-branch"; node: HistoryNode; branch: ArtworkBranch }
  | { kind: "reset-artwork"; branchCount: number; nodeCount: number }
  | { kind: "reset-artwork-final"; branchCount: number; nodeCount: number }
  | { kind: "compact"; selectedCount: number }
  | {
    kind: "compact-warning";
    selectedCount: number;
    manualCount: number;
    renamedCount: number;
  }
  | { kind: "checkpoint"; node: HistoryNode; enable: boolean };

export function ConfirmDialog({
  request,
  busy,
  onClose,
  onCancelOperation,
  onConfirm,
}: {
  request: ConfirmRequest;
  busy: boolean;
  onClose: () => void;
  /** 运行期间的取消操作入口；缺省表示当前操作不可中断（见共享控件的 busy 契约）。 */
  onCancelOperation?: () => void;
  onConfirm: () => void;
}) {
  const locale = useLocale();
  const view = useMemo(() => confirmCopy(request), [request, locale]);
  return <SharedConfirmDialog
    view={view}
    busy={busy}
    onCancelOperation={onCancelOperation}
    onCancel={onClose}
    onConfirm={onConfirm}
  />;
}

function confirmCopy(request: ConfirmRequest): ConfirmView {
  if (request.kind === "delete-branch") return {
    danger: true,
    emphasis: true,
    slideToConfirm: true,
    icon: <Trash2 size={20} />,
    eyebrow: t("history.confirm.eyebrow-irreversible"),
    title: t("history.confirm.delete-branch-title"),
    subject: request.branch.title,
    description: t("history.confirm.delete-branch-description"),
    detail: t("history.confirm.delete-branch-detail"),
    action: t("history.confirm.delete-branch-action"),
  };
  if (request.kind === "reset-artwork") return {
    danger: true,
    icon: <RotateCcw size={20} />,
    eyebrow: t("history.confirm.eyebrow-irreversible"),
    title: t("history.confirm.reset-artwork-title"),
    subject: t("history.confirm.reset-artwork-subject", { branches: String(request.branchCount), nodes: String(request.nodeCount) }),
    description: t("history.confirm.reset-artwork-description"),
    detail: t("history.confirm.reset-artwork-detail"),
    action: t("history.confirm.continue"),
  };
  if (request.kind === "reset-artwork-final") return {
    danger: true,
    emphasis: true,
    slideToConfirm: true,
    icon: <AlertTriangle size={20} />,
    eyebrow: t("history.confirm.eyebrow-second-check"),
    title: t("history.confirm.reset-final-title"),
    subject: t("history.confirm.reset-final-subject", { branches: String(request.branchCount), nodes: String(request.nodeCount) }),
    description: t("history.confirm.reset-final-description"),
    detail: t("history.confirm.reset-final-detail"),
    action: t("history.confirm.reset-final-action"),
  };
  if (request.kind === "delete-nodes") return {
    danger: true,
    emphasis: true,
    slideToConfirm: true,
    icon: <Trash2 size={20} />,
    eyebrow: t("history.confirm.eyebrow-irreversible"),
    title: t("history.confirm.delete-nodes-title"),
    subject: request.node.title,
    description: t("history.confirm.delete-nodes-description", { branch: String(request.branch.title), count: String(request.descendantCount) }),
    detail: t("history.confirm.delete-nodes-detail"),
    action: t("history.confirm.delete-nodes-action"),
  };
  if (request.kind === "compact") return {
    danger: true,
    icon: <Trash2 size={20} />,
    eyebrow: t("history.confirm.eyebrow-irreversible"),
    title: t("history.confirm.compact-title"),
    subject: t("history.confirm.compact-subject", { count: String(request.selectedCount) }),
    description: t("history.confirm.compact-description"),
    detail: t("history.confirm.compact-detail"),
    action: t("history.confirm.compact-action"),
  };
  if (request.kind === "compact-warning") {
    const parts = [
      request.manualCount > 0 ? t("history.confirm.important-manual", { count: String(request.manualCount) }) : "",
      request.renamedCount > 0 ? t("history.confirm.important-renamed", { count: String(request.renamedCount) }) : "",
    ].filter(Boolean);
    return {
      danger: true,
      emphasis: true,
      slideToConfirm: true,
      icon: <AlertTriangle size={20} />,
      eyebrow: t("history.confirm.eyebrow-second-check"),
      title: t("history.confirm.compact-warning-title"),
      subject: t("history.confirm.compact-warning-subject", { count: String(request.selectedCount), parts: String(parts.join(t("history.common.list-separator"))) }),
      description: t("history.confirm.compact-warning-description"),
      detail: t("history.confirm.compact-warning-detail"),
      action: t("history.confirm.compact-warning-action"),
    };
  }
  return {
    danger: false,
    icon: <FileOutput size={20} />,
    eyebrow: request.enable ? t("history.confirm.checkpoint-enable-eyebrow") : t("history.confirm.checkpoint-disable-eyebrow"),
    title: request.enable ? t("history.confirm.checkpoint-enable-title") : t("history.confirm.checkpoint-disable-title"),
    subject: request.node.title,
    description: request.enable
      ? t("history.confirm.checkpoint-enable-description")
      : t("history.confirm.checkpoint-disable-description"),
    detail: request.enable ? t("history.confirm.checkpoint-enable-detail") : t("history.confirm.checkpoint-disable-detail"),
    action: request.enable ? t("history.confirm.checkpoint-enable-action") : t("history.confirm.checkpoint-disable-action"),
  };
}

export async function chooseRestoreOutput(defaultPath: string): Promise<string | null> {
  const selected = await saveDialog({ title: t("history.restore-dialog-title"), defaultPath });
  return typeof selected === "string" ? selected : null;
}
