import { Fingerprint, LoaderCircle, ScanSearch, Search, ShieldCheck, X } from "lucide-react";
import { useState } from "react";
import type { DragEvent as ReactDragEvent } from "react";
import { fileName } from "../../shared/format";
import type { Notify } from "../../shared/notice";
import { useWriteGuard } from "../../shared/repositoryWriteState";
import type { CertificationRecordSummary } from "./types";
import { RecordList } from "./RecordList";
import { RegionEditor } from "./RegionEditor";
import { useIdentificationController } from "./useIdentificationController";
import { useT } from "../../shared/i18n/index";

interface IdentificationViewProps {
  onError: Notify;
  onNavigateRecord: (record: CertificationRecordSummary) => void;
}

export function IdentificationView({ onError, onNavigateRecord }: IdentificationViewProps) {
  const t = useT();
  const {
    path, preview, region, setRegion, result, query, setQuery, records, rebuilding,
    rebuildReport, busy, searching, choose, importDropped, decode, searchRecords,
    rebuildIndex, previewLoupe,
  } = useIdentificationController({ onError });
  const [dragActive, setDragActive] = useState(false);
  const writeGuard = useWriteGuard({ action: t("authenticity.identification.write-guard-action") });

  const onDragOver = (event: ReactDragEvent<HTMLElement>) => {
    if (!event.dataTransfer.types.includes("Files")) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = "copy";
    setDragActive(true);
  };
  const onDragLeave = (event: ReactDragEvent<HTMLElement>) => {
    if (event.currentTarget.contains(event.relatedTarget as Node | null)) return;
    setDragActive(false);
  };
  const onDrop = (event: ReactDragEvent<HTMLElement>) => {
    event.preventDefault();
    setDragActive(false);
    const file = Array.from(event.dataTransfer.files)
      .find((item) => /\.(png|jpe?g|webp|tiff?)$/i.test(item.name));
    if (!file) {
      onError(t("authenticity.identification.drop-unsupported"));
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      const value = typeof reader.result === "string" ? reader.result : "";
      const base64 = value.slice(value.indexOf(",") + 1);
      if (!base64) {
        onError(t("authenticity.identification.drop-unreadable"));
        return;
      }
      void importDropped(file.name, base64);
    };
    reader.onerror = () => onError(t("authenticity.identification.drop-unreadable"));
    reader.readAsDataURL(file);
  };

  return <div className="auth-workspace identify-workspace">
    <header className="auth-header"><div><span>{t("authenticity.identification.header-eyebrow")}</span><h1>{t("authenticity.identification.header-title")}</h1></div></header>
    <div className="identify-layout">
      <section
        className={`auth-preview-panel identify-preview${dragActive ? " drop-active" : ""}`}
        onDragOver={onDragOver}
        onDragLeave={onDragLeave}
        onDrop={onDrop}
      >
        {!preview ? <button className="image-empty" type="button" onClick={() => void choose()}><ScanSearch size={28} /><strong>{t("authenticity.identification.empty-title")}</strong><span>{t("authenticity.identification.empty-hint")}</span></button> : <>
          <header><div><strong>{fileName(path)}</strong><span>{preview.width} x {preview.height}</span></div><button className="text-button" type="button" onClick={() => void choose()}>{t("authenticity.identification.replace-image")}</button></header>
          <RegionEditor target="decode" preview={preview} regions={region ? [region] : []} maxRegions={1} onChange={(regions) => setRegion(regions[0] ?? null)} loupe={{ sourceKey: path, request: previewLoupe }} />
          <div className="decode-scope"><Fingerprint size={17} /><span>{region ? t("authenticity.identification.scope-region") : t("authenticity.identification.scope-full-image")}</span>{region && <button className="icon-button" type="button" title={t("authenticity.identification.clear-region-aria")} onClick={() => setRegion(null)}><X size={15} /></button>}</div>
          <button className="primary-button" type="button" disabled={busy} onClick={() => void decode()}>{busy ? <LoaderCircle className="spin" size={16} /> : <ScanSearch size={16} />}{t("authenticity.identification.start-decode")}</button>
        </>}
        {dragActive && <div className="image-drop-hint"><ScanSearch size={22} /><span>{t("authenticity.identification.drop-hint")}</span></div>}
      </section>
      <section className="decode-results">
        {!result ? <div className="decode-placeholder"><Fingerprint size={24} /><span>{t("authenticity.identification.result-placeholder")}</span></div> : <>
          <header className={`decode-status ${result.c2paPresent ? "detected" : "not-detected"}`}><ShieldCheck size={20} /><div><strong>{result.c2paPresent ? t("authenticity.identification.c2pa-read") : t("authenticity.identification.c2pa-not-found")}</strong><span>{result.c2paValidationState ?? t("authenticity.identification.no-validation-state")}</span></div></header>
          <div className="evidence-status-grid">
            <div className={result.c2paPresent ? "detected" : "not-detected"}><ShieldCheck size={14} /><span><strong>C2PA</strong><small>{result.c2paPresent ? t("authenticity.identification.detected") : t("authenticity.identification.not-detected")}</small></span></div>
            <div className={result.watermarkPresent ? "detected" : "not-detected"}><Fingerprint size={14} /><span><strong>TrustMark</strong><small>{result.watermarkPresent ? t("authenticity.identification.detected") : t("authenticity.identification.not-detected")}</small></span></div>
          </div>
          <dl><div><dt>{t("authenticity.identification.field-c2pa-record-id")}</dt><dd><code>{result.c2paRecordId ?? t("authenticity.identification.undeclared")}</code></dd></div><div><dt>C2PA TrustMark ID</dt><dd><code>{result.c2paWatermarkId ?? t("authenticity.identification.undeclared")}</code></dd></div><div><dt>{t("authenticity.identification.field-detected-trustmark-id")}</dt><dd><code>{result.watermarkId ?? t("authenticity.identification.unrecognized")}</code></dd></div><div><dt>{t("authenticity.identification.field-dual-channel")}</dt><dd>{result.identifiersMatch == null ? t("authenticity.identification.single-channel-only") : result.identifiersMatch ? t("authenticity.identification.ids-match") : t("authenticity.identification.ids-conflict")}</dd></div></dl>
          <dl className="claim-grid"><div><dt>{t("authenticity.identification.field-work")}</dt><dd>{result.title ?? t("authenticity.identification.undeclared")}</dd></div><div><dt>{t("authenticity.identification.field-creator")}</dt><dd>{result.creator ?? t("authenticity.identification.undeclared")}</dd></div><div><dt>{t("authenticity.identification.field-rights")}</dt><dd>{result.rightsStatement ?? t("authenticity.identification.undeclared")}</dd></div><div><dt>{t("authenticity.identification.field-authentication-content")}</dt><dd>{result.authenticationContent ?? t("authenticity.identification.undeclared")}</dd></div></dl>
          {result.c2paValidationStatus.length > 0 && <ul className="validation-list">{result.c2paValidationStatus.map((item) => <li key={`${item.code}-${item.explanation}`}><strong>{item.code}</strong><span>{item.code === "lilith.legacy_format" ? t("authenticity.identification.legacy-format-explanation") : item.explanation}</span></li>)}</ul>}
          {result.manifestJson && <details className="manifest-details" open><summary>{t("authenticity.identification.raw-c2pa-report")}</summary><pre>{result.manifestJson}</pre></details>}
          {result.matches.some((match) => !match.detailsAvailable) && <div className="auth-empty auth-empty-error" role="status">
            <span>{t("authenticity.identification.partial-unreadable-notice")}</span>
          </div>}
          <RecordList records={result.matches.map((match) => match.record)} evidence={Object.fromEntries(result.matches.map((match) => [match.record.id, match.evidenceSources]))} onNavigate={onNavigateRecord} compact />
        </>}
      </section>
      <section className="record-search">
        <header><Search size={17} /><div><strong>{t("authenticity.identification.global-records-title")}</strong><span>{t("authenticity.identification.search-hint")}</span></div><button className="text-button" type="button" disabled={rebuilding || writeGuard.disabled} title={writeGuard.title ?? t("authenticity.identification.rebuild-title")} onClick={() => void rebuildIndex()}>{rebuilding ? <LoaderCircle className="spin" size={14} /> : null}{t("authenticity.identification.rebuild-index")}</button></header>
        <div className="record-search-control"><input value={query} maxLength={160} onChange={(event) => setQuery(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter") void searchRecords(); }} /><button className="secondary-button" disabled={searching} onClick={() => void searchRecords()}>{searching ? <LoaderCircle className="spin" size={15} /> : <Search size={15} />}{t("authenticity.identification.search-button")}</button></div>
        {rebuildReport && <small className="record-search-note">{t("authenticity.identification.rebuild-summary", { indexed: rebuildReport.indexed, artworks: rebuildReport.totalArtworks })}{rebuildReport.skippedArtworks.length > 0 ? t("authenticity.identification.rebuild-skipped", { skipped: rebuildReport.skippedArtworks.length }) : ""}{t("authenticity.identification.rebuild-summary-end")}</small>}
        <RecordList records={records} onNavigate={onNavigateRecord} compact />
      </section>
    </div>
  </div>;
}
