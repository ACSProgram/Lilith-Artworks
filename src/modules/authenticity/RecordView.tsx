import {
  ImageDown, LoaderCircle, LockKeyhole, MoreVertical, Trash2, X,
} from "lucide-react";
import { useState } from "react";
import { ConfirmDialog } from "../../shared/ConfirmDialog";
import { fileName, formatBytes } from "../../shared/format";
import { RegionEditor } from "./RegionEditor";
import type { CertificationRecord, PreviewImage } from "./types";
import { useT, useLocale, formatDateTime } from "../../shared/i18n/index";

interface RecordViewProps {
  record: CertificationRecord;
  preview: PreviewImage | null;
  exporting: boolean;
  deleting: boolean;
  onExport: (record: CertificationRecord) => Promise<void>;
  onDelete: (record: CertificationRecord) => Promise<void>;
  onClose: () => void;
}

export function RecordView({ record, preview, exporting, deleting, onExport, onDelete, onClose }: RecordViewProps) {
  const t = useT();
  const locale = useLocale();
  const [deleteConfirmOpen, setDeleteConfirmOpen] = useState(false);
  return <div className="auth-workspace record-view-mode">
    <header className="auth-header"><div><span>{t("authenticity.record-view.eyebrow")}</span><h1>{record.title}</h1></div><div className="record-view-actions"><button className="secondary-button" type="button" disabled={exporting} onClick={() => void onExport(record)}>{exporting ? <LoaderCircle className="spin" size={15} /> : <ImageDown size={15} />}{t("authenticity.record-view.export-again")}</button><button className="secondary-button" type="button" onClick={onClose}><X size={15} />{t("authenticity.record-view.exit")}</button><details className="auth-more-menu"><summary className="icon-button" title={t("authenticity.record-view.more-actions")}><MoreVertical size={17} /></summary><div><button className="danger" type="button" disabled={deleting} onClick={(event) => {
      (event.currentTarget.closest("details") as HTMLDetailsElement).open = false;
      setDeleteConfirmOpen(true);
    }}><Trash2 size={15} />{t("authenticity.record-view.delete-record-button")}</button></div></details></div></header>
    <div className="publish-layout record-review-layout">
      <section className="auth-preview-panel">
        <header><div><strong>{fileName(record.outputPath)}</strong><span>{preview ? `${preview.width} x ${preview.height} · ` : ""}{formatBytes(record.outputBytes)}</span></div><i><LockKeyhole size={14} />{t("authenticity.record-view.locked")}</i></header>
        {preview ? <RegionEditor target="publish" preview={preview} regions={record.additionalRegions} maxRegions={0} onChange={() => undefined} readOnly /> : <div className="record-preview-loading"><LoaderCircle className="spin" size={18} />{t("authenticity.record-view.loading-image")}</div>}
        <div className="artifact-proof"><span>{t("authenticity.record-view.publish-node")}</span><code>{record.historyId}</code><span>{t("authenticity.record-view.output-sha256")}</span><code>{record.outputSha256}</code></div>
      </section>
      <section className="publish-controls read-only-controls">
        <div className="auth-form-section"><header><strong>{t("authenticity.record-view.c2pa-section")}</strong><span>{t("authenticity.record-view.readonly-snapshot")}</span></header><ReadOnlyField label={t("authenticity.record-view.field-title")} value={record.title} /><ReadOnlyField label={t("authenticity.record-view.field-creator")} value={record.creator || t("authenticity.record-view.undeclared")} /><ReadOnlyField label={t("authenticity.record-view.field-rights")} value={record.rightsStatement || t("authenticity.record-view.undeclared")} multiline /><ReadOnlyField label={t("authenticity.record-view.field-authentication")} value={record.authenticationContent || t("authenticity.record-view.undeclared")} multiline /></div>
        <div className="auth-form-section"><header><strong>{t("authenticity.record-view.publish-info")}</strong><span>{formatDateTime(record.createdMs, locale)}</span></header><ReadOnlyField label={t("authenticity.record-view.field-artwork-branch")} value={`${record.artworkTitle} / ${record.branchTitle}`} /><ReadOnlyField label={t("authenticity.record-view.field-output-path")} value={record.outputPath} multiline /><ReadOnlyField label={t("authenticity.record-view.field-validation-state")} value={record.validationState || t("authenticity.record-view.unrecorded")} /><ReadOnlyField label={t("authenticity.record-view.field-manifest-label")} value={record.c2paManifestLabel || t("authenticity.record-view.unrecorded")} multiline /></div>
        <div className="auth-form-section trustmark-section"><header><strong>TrustMark</strong><span>{record.trustmarkEnabled ? t("authenticity.record-view.watermark-embedded") : t("authenticity.record-view.watermark-not-embedded")}</span></header><ReadOnlyField label="TrustMark ID" value={record.watermarkId || t("authenticity.record-view.no-watermark-id")} /><p>{record.additionalRegions.length > 0 ? t("authenticity.record-view.watermark-regions", { count: String(record.additionalRegions.length) }) : t("authenticity.record-view.no-declared-regions")}</p></div>
      </section>
      {record.c2paManifestJson && <section className="record-manifest"><details className="manifest-details" open><summary>{t("authenticity.record-view.c2pa-report")}</summary><pre>{record.c2paManifestJson}</pre></details></section>}
    </div>
    {deleteConfirmOpen && <ConfirmDialog
      view={{
        danger: true,
        emphasis: true,
        slideToConfirm: true,
        icon: <Trash2 size={20} />,
        eyebrow: t("authenticity.record-view.confirm.eyebrow"),
        title: t("authenticity.record-view.confirm.title"),
        subject: record.title,
        description: t("authenticity.record-view.confirm.description"),
        detail: t("authenticity.record-view.confirm.detail"),
        action: t("authenticity.record-view.confirm.action"),
      }}
      busy={deleting}
      onCancel={() => setDeleteConfirmOpen(false)}
      // 同「取消发布并删除本地数据」：短且不可中断，确认后立即关窗。
      onConfirm={() => { setDeleteConfirmOpen(false); void onDelete(record); }}
    />}
  </div>;
}

function ReadOnlyField({ label, value, multiline = false }: { label: string; value: string; multiline?: boolean }) {
  return <div className={`readonly-field${multiline ? " multiline" : ""}`}><span>{label}</span><strong>{value}</strong></div>;
}
