import {
  AlertCircle, BadgeCheck, Eye, FileImage, FolderOpen, LoaderCircle, LockKeyhole,
  MoreVertical, MousePointer2, RotateCcw, Trash2, X,
} from "lucide-react";
import { ConfirmDialog } from "../../shared/ConfirmDialog";
import type { CleanupReport } from "../../shared/fileCleanup";
import type { Notify } from "../../shared/notice";
import { fileName, formatBytes } from "../../shared/format";
import type { AuthenticityBranch, CertificationRecordSummary } from "./types";
import { PublicationPreviewDialog } from "./PublicationPreviewDialog";
import { RecordList } from "./RecordList";
import { RecordView } from "./RecordView";
import { RegionEditor } from "./RegionEditor";
import { usePublicationController } from "./usePublicationController";
import { useWriteGuard } from "../../shared/repositoryWriteState";
import { useT } from "../../shared/i18n/index";

export interface PublicationViewProps {
  artworkId: string;
  artworkTitle: string;
  branches: AuthenticityBranch[];
  selectedBranchId: string | null;
  /** 应用层注入：分支列表正在加载（发布页此前会误报「尚无分支」）。 */
  branchesLoading?: boolean;
  /** 应用层注入：分支列表加载失败；与 `onRetryBranches` 一起提供内联重试。 */
  branchesError?: string | null;
  onRetryBranches?: () => void;
  selectedRecordId?: string | null;
  recordNavigationKey?: number;
  onSelectBranch: (branchId: string) => void;
  onError: Notify;
  onNavigateRecord: (record: CertificationRecordSummary) => void;
  onRetryFileCleanup: (ids: string[]) => Promise<CleanupReport>;
  onPublicationChanged?: () => Promise<void>;
}

interface BranchStateNoticeProps {
  loading: boolean;
  error: string | null;
  onRetry?: () => void;
}

/** 分支列表的三态提示：加载中、加载失败（可重试）与确实没有分支。 */
function BranchStateNotice({ loading, error, onRetry }: BranchStateNoticeProps) {
  const t = useT();
  if (loading) {
    return <div className="auth-empty"><LoaderCircle className="spin" size={18} />{t("authenticity.publication.loading-branches")}</div>;
  }
  if (error) {
    return <div className="auth-empty auth-empty-error" role="alert">
      <AlertCircle size={18} /><span>{error}</span>
      {onRetry && <button className="secondary-button" type="button" onClick={onRetry}><RotateCcw size={15} />{t("authenticity.publication.retry")}</button>}
    </div>;
  }
  return <div className="auth-empty">{t("authenticity.publication.no-branches")}</div>;
}

export function PublicationView({
  artworkId,
  artworkTitle,
  branches,
  selectedBranchId,
  branchesLoading = false,
  branchesError = null,
  onRetryBranches,
  selectedRecordId,
  recordNavigationKey,
  onSelectBranch,
  onError,
  onNavigateRecord,
  onRetryFileCleanup,
  onPublicationChanged,
}: PublicationViewProps) {
  const t = useT();
  const repositoryWriteGuard = useWriteGuard({ artworkId, action: t("authenticity.publication.write-guard-action") });
  const {
    publication, config, setConfig, preview, artifactPreviewBusy, artifactPreviewError,
    outputPreview, outputPreviewOpen, setOutputPreviewOpen, outputPreviewBusy,
    privateKey, setPrivateKey, publishing, cancelling, busy, result, publishMetrics, sizeEstimate,
    viewingRecord, setViewingRecord, viewingPreview, exporting,
    deleteConfirmOpen, setDeleteConfirmOpen, cleanupFailures, selectedBranch,
    enterPublication, retryArtifactPreview, chooseCertificate, generateOutputPreview,
    cancelAuthenticityOperation, publish, cancelPublication, retryCleanup,
    openRecord, exportRecord, deletingRecord, deleteRecord, previewLoupe, previewOutputTile,
  } = usePublicationController({
    artworkId,
    artworkTitle,
    branches,
    selectedBranchId,
    selectedRecordId,
    recordNavigationKey,
    onError,
    onNavigateRecord,
    onRetryFileCleanup,
    onPublicationChanged,
  });

  if (viewingRecord) {
    return <RecordView record={viewingRecord} preview={viewingPreview} exporting={exporting} deleting={deletingRecord} onExport={exportRecord} onDelete={deleteRecord} onClose={() => setViewingRecord(null)} />;
  }

  return <div className={`auth-workspace${cleanupFailures.length > 0 ? " has-cleanup-failure" : ""}`}>
    <header className="auth-header">
      <div><span>{t("authenticity.publication.header-title")}</span><h1>{artworkTitle}</h1></div>
      <div className="auth-header-actions">
        <select value={selectedBranchId ?? ""} disabled={busy || branchesLoading} onChange={(event) => onSelectBranch(event.target.value)}>
          {branches.map((branch) => <option key={branch.id} value={branch.id}>{branch.title}</option>)}
        </select>
        {publication?.artifact && <details className="auth-more-menu">
          <summary className="icon-button" title={t("authenticity.publication.more-actions")}><MoreVertical size={17} /></summary>
          <div><button className="danger" type="button" disabled={busy || repositoryWriteGuard.disabled} title={repositoryWriteGuard.title} onClick={(event) => {
            (event.currentTarget.closest("details") as HTMLDetailsElement).open = false;
            setDeleteConfirmOpen(true);
          }}><Trash2 size={15} />{t("authenticity.publication.cancel-publish-and-delete")}</button></div>
        </details>}
      </div>
    </header>
    {cleanupFailures.length > 0 && <div className="cleanup-failure-banner auth-cleanup-failure" role="status"><span><strong>{t("authenticity.publication.cleanup-failures", { count: cleanupFailures.length })}</strong><small>{cleanupFailures[0].path}</small></span><button className="secondary-button" type="button" disabled={busy} onClick={() => void retryCleanup()}><RotateCcw size={15} />{t("authenticity.publication.retry-cleanup")}</button></div>}
    {!selectedBranch ? <BranchStateNotice loading={branchesLoading} error={branchesError} onRetry={onRetryBranches} /> :
      !publication?.artifact ? <section className="publication-gate">
        <div className="gate-icon"><LockKeyhole size={24} /></div>
        <div><h2>{t("authenticity.publication.gate-title", { title: selectedBranch.title })}</h2><p>{t("authenticity.publication.gate-description")}</p></div>
        <button className="primary-button" type="button" disabled={busy || repositoryWriteGuard.disabled || !selectedBranch.headHistoryId} title={repositoryWriteGuard.title} onClick={() => void enterPublication()}>
          {busy ? <LoaderCircle className="spin" size={16} /> : <FileImage size={16} />}{t("authenticity.publication.choose-final-artwork")}
        </button>
        {!selectedBranch.headHistoryId && <small>{t("authenticity.publication.gate-requires-node")}</small>}
      </section> : config && preview ? <div className="publish-layout">
        <section className="auth-preview-panel">
          <header><div><strong>{fileName(publication.artifact.sourcePath)}</strong><span>{preview.width} x {preview.height} · {formatBytes(publication.artifact.byteSize)}</span></div><i><BadgeCheck size={14} />{t("authenticity.publication.node-locked")}</i></header>
          <RegionEditor
            target="publish"
            preview={preview}
            regions={config.additionalRegions}
            maxRegions={8}
            onChange={(regions) => setConfig({ ...config, additionalRegions: regions, trustmarkEnabled: regions.length > 0 })}
            loupe={{ sourceKey: publication.branchId, request: previewLoupe }}
          />
          <div className="artifact-proof"><span>{t("authenticity.publication.field-checkpoint")}</span><code>{publication.artifact.historyId}</code><span>{t("authenticity.publication.field-output-sha256")}</span><code>{publication.artifact.sourceSha256}</code></div>
        </section>
        <section className="publish-controls">
          <div className="auth-form-section">
            <header><strong>{t("authenticity.publication.c2pa-section-title")}</strong><span>{t("authenticity.publication.c2pa-forced-signature")}</span></header>
            <label>{t("authenticity.publication.field-title")}<input value={config.title} maxLength={160} onChange={(event) => setConfig({ ...config, title: event.target.value })} /></label>
            <label>{t("authenticity.publication.field-creator")}<input value={config.creator} maxLength={160} onChange={(event) => setConfig({ ...config, creator: event.target.value })} /></label>
            <label>{t("authenticity.publication.field-rights")}<textarea value={config.rightsStatement} rows={2} onChange={(event) => setConfig({ ...config, rightsStatement: event.target.value })} /></label>
            <label>{t("authenticity.publication.field-authentication")}<textarea value={config.authenticationContent} rows={3} onChange={(event) => setConfig({ ...config, authenticationContent: event.target.value })} /></label>
          </div>
          <div className="auth-form-section two-fields">
            <label>{t("authenticity.publication.field-signing-algorithm")}<select value={config.signingAlgorithm} onChange={(event) => setConfig({ ...config, signingAlgorithm: event.target.value })}><option value="es256">ES256</option><option value="es384">ES384</option><option value="ed25519">Ed25519</option></select></label>
            <label className="wide-field">{t("authenticity.publication.field-certificate-chain")}<div className="auth-path-control"><input readOnly value={config.certificatePath} placeholder={t("authenticity.publication.certificate-placeholder")} /><button className="icon-button" type="button" title={t("authenticity.publication.certificate-picker-title")} onClick={() => void chooseCertificate()}><FolderOpen size={16} /></button></div></label>
            <label className="wide-field">{t("authenticity.publication.field-private-key")}<input className="secret-field" type="password" value={privateKey} autoComplete="new-password" placeholder={t("authenticity.publication.private-key-placeholder")} onChange={(event) => setPrivateKey(event.target.value)} /></label>
            <label className="wide-field">{t("authenticity.publication.field-timestamp-url")}<input value={config.timestampUrl ?? ""} placeholder={t("authenticity.publication.timestamp-url-placeholder")} onChange={(event) => setConfig({ ...config, timestampUrl: event.target.value || null })} /></label>
          </div>
          <div className="auth-form-section output-settings">
            <header><strong>{t("authenticity.publication.output-section-title")}</strong><span>{t("authenticity.publication.output-fixed-format")}</span></header>
            <label className="range-field">{t("authenticity.publication.field-jpeg-quality")} <output>{config.jpegQuality}</output><input type="range" min={1} max={100} value={config.jpegQuality} onChange={(event) => setConfig({ ...config, jpegQuality: Number(event.target.value) })} /></label>
            <div className="size-preview"><span>{t("authenticity.publication.size-estimate-label")}</span><strong>{sizeEstimate == null ? t("authenticity.publication.calculating") : formatBytes(sizeEstimate)}</strong><small>{t("authenticity.publication.original-size", { size: formatBytes(preview.sourceBytes) })}</small></div>
            <label>{t("authenticity.publication.field-background-color")}<input type="color" value={config.backgroundColor} onChange={(event) => setConfig({ ...config, backgroundColor: event.target.value })} /></label>
          </div>
          <div className="auth-form-section trustmark-section">
            <header><strong>TrustMark {publication.modelVariant}</strong><label className="switch-field"><span className="switch-copy"><strong>{config.trustmarkEnabled ? t("authenticity.publication.trustmark-enabled") : t("authenticity.publication.trustmark-not-embedded")}</strong></span><input className="switch-input" type="checkbox" checked={config.trustmarkEnabled} disabled aria-label={t("authenticity.publication.trustmark-state-aria")} /></label></header>
            <div className="trustmark-region-hint"><MousePointer2 size={16} /><span><strong>{t("authenticity.publication.trustmark-drag-title")}</strong><small>{t("authenticity.publication.trustmark-drag-hint")}</small></span></div>
            {!publication.modelsReady && <p className="auth-warning">{t("authenticity.publication.trustmark-models-unavailable")}</p>}
            <details className="model-info"><summary>{t("authenticity.publication.model-info")}</summary><dl><div><dt>{t("authenticity.publication.model-variant")}</dt><dd>{publication.modelVariant}</dd></div><div><dt>{t("authenticity.publication.encoder-sha256")}</dt><dd><code>{publication.encoderSha256 ?? t("authenticity.publication.sha-unavailable")}</code></dd></div><div><dt>{t("authenticity.publication.decoder-sha256")}</dt><dd><code>{publication.decoderSha256 ?? t("authenticity.publication.sha-unavailable")}</code></dd></div></dl></details>
            {config.trustmarkEnabled && <>
              <label className="range-field">{t("authenticity.publication.field-trustmark-strength")} <output>{config.watermarkStrength.toFixed(2)}</output><input type="range" min={0.5} max={1.5} step={0.05} value={config.watermarkStrength} onChange={(event) => setConfig({ ...config, watermarkStrength: Number(event.target.value) })} />{config.watermarkStrength > 1 && <small className="auth-warning">{t("authenticity.publication.trustmark-strength-warning")}</small>}</label>
              <p>{t("authenticity.publication.trustmark-regions-note", { count: config.additionalRegions.length })}</p>
            </>}
          </div>
          {result && <div className="publish-success"><BadgeCheck size={18} /><div><strong>{t("authenticity.publication.publish-complete")}</strong><span>{result.outputPath}</span><code>{result.watermarkId}</code>{publishMetrics && <small>{publishMetrics.renditionCacheHit ? t("authenticity.publication.preview-cache-reused") : t("authenticity.publication.publish-render-encode", { render: publishMetrics.renderMs, encode: publishMetrics.encodeMs })} · {t("authenticity.publication.signing-duration", { ms: publishMetrics.signingMs })}</small>}{publishMetrics && publishMetrics.watermarkWarnings.length > 0 && <span className="publish-success-note"><AlertCircle size={13} aria-hidden="true" />{t("authenticity.publication.watermark-warning", { regions: publishMetrics.watermarkWarnings.map((warning) => t("authenticity.publication.warning-region", { index: warning.regionIndex + 1, width: warning.width, height: warning.height })).join(t("authenticity.list-separator")), edge: publishMetrics.watermarkWarnings[0].threshold })}</span>}</div></div>}
          {outputPreviewBusy ? <div className="output-preview-progress" role="status" aria-live="polite">
            <div><LoaderCircle className="spin" aria-hidden="true" size={18} /><span><strong>{cancelling ? t("authenticity.publication.cancelling-preview") : t("authenticity.publication.generating-preview")}</strong><small>{cancelling ? t("authenticity.publication.waiting-preview-cancel") : t("authenticity.publication.rendering-preview")}</small></span></div>
            <button className="secondary-button" type="button" disabled={cancelling} onClick={() => void cancelAuthenticityOperation()}><X aria-hidden="true" size={16} />{t("common.action.cancel")}</button>
          </div> : <button className="primary-button publish-command" type="button" disabled={busy || repositoryWriteGuard.disabled} title={repositoryWriteGuard.title} onClick={() => void generateOutputPreview()}><Eye aria-hidden="true" size={17} />{t("authenticity.publication.generate-preview")}</button>}
        </section>
        <RecordList records={publication.records} onNavigate={openRecord} selectedId={selectedRecordId} />
        {outputPreviewOpen && outputPreview && <PublicationPreviewDialog preview={outputPreview} busy={publishing} cancelling={cancelling} publishBlocked={repositoryWriteGuard.disabled} publishBlockedReason={repositoryWriteGuard.title} onRequestTile={previewOutputTile} onBack={() => setOutputPreviewOpen(false)} onCancel={() => void cancelAuthenticityOperation()} onPublish={() => void publish()} />}
      </div> : config && artifactPreviewError ? <>
        <section className="publication-gate">
          <div className="gate-icon"><FileImage size={24} /></div>
          <div><h2>{t("authenticity.publication.artifact-preview-unavailable-title")}</h2><p>{t("authenticity.publication.artifact-preview-unavailable-description")}</p></div>
          <button className="secondary-button" type="button" disabled={artifactPreviewBusy} onClick={() => void retryArtifactPreview()}>
            {artifactPreviewBusy ? <LoaderCircle className="spin" size={16} /> : <RotateCcw size={16} />}{t("authenticity.publication.retry-preview")}
          </button>
          <small>{artifactPreviewError}</small>
        </section>
        <RecordList records={publication.records} onNavigate={openRecord} selectedId={selectedRecordId} />
      </> : <div className="auth-empty"><LoaderCircle className="spin" size={18} />{publication?.artifact ? t("authenticity.publication.loading-artifact-preview") : t("authenticity.publication.loading-publication-state")}</div>}
    {selectedBranch && deleteConfirmOpen && <ConfirmDialog
      view={{
        danger: true,
        emphasis: true,
        slideToConfirm: true,
        icon: <Trash2 size={20} />,
        eyebrow: t("authenticity.publication.delete-confirm.eyebrow"),
        title: t("authenticity.publication.delete-confirm.title"),
        subject: selectedBranch.title,
        description: t("authenticity.publication.delete-confirm.description"),
        detail: t("authenticity.publication.delete-confirm.detail"),
        action: t("authenticity.publication.delete-confirm.action"),
      }}
      busy={busy}
      onCancel={() => setDeleteConfirmOpen(false)}
      // 解除发布与仓库内文件删除是一步到位的短操作，底层没有可中断点：确认后立即
      // 关窗，避免弹窗停在运行态给出一个点了不生效的取消入口。
      onConfirm={() => { setDeleteConfirmOpen(false); void cancelPublication(); }}
    />}
  </div>;
}
