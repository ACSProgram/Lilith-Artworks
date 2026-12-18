import { BadgeCheck } from "lucide-react";
import { formatBytes } from "../../shared/format";
import type { CertificationRecordSummary } from "./types";
import { useT, T, useLocale, formatDateTime } from "../../shared/i18n/index";

interface RecordListProps<T extends CertificationRecordSummary> {
  records: T[];
  onNavigate: (record: T) => void;
  /** 紧凑列表用于识别结果与记录搜索，不显示列表标题。 */
  compact?: boolean;
  selectedId?: string | null;
  /** 识别结果里该记录的候选证据来源；发布页的记录列表不传。 */
  evidence?: Record<string, string[]>;
}

export function RecordList<T extends CertificationRecordSummary>({ records, onNavigate, compact = false, selectedId = null, evidence = {} }: RecordListProps<T>) {
  const locale = useLocale();
  const t = useT();
  return <section className={`record-list${compact ? " compact" : ""}`}>
    {!compact && <header><strong>{t("authenticity.record-list.title")}</strong><span>{t("authenticity.record-list.count", { count: records.length })}</span></header>}
    {records.length === 0 ? <div className="records-empty">{t("authenticity.record-list.empty")}</div> : records.map((record) => <button type="button" data-record-id={record.id} className={`record-row${selectedId === record.id ? " selected" : ""}`} key={record.id} onClick={() => onNavigate(record)}>
      <BadgeCheck size={16} />
      <span><strong>{record.title}</strong><small>{record.creator || t("authenticity.record-list.creator-undeclared")} · {record.artworkTitle}{record.artworkTrashed && <em className="record-trashed">{t("authenticity.record-list.artwork-trashed")}</em>} / {record.branchTitle} · {formatDateTime(record.createdMs, locale)}</small><small>{record.outputPath} · {formatBytes(record.outputBytes)}</small>{evidence[record.id] && <small>{t("authenticity.record-list.evidence-prefix")}{evidence[record.id].map((source) => source === "c2pa" ? "C2PA" : "TrustMark").join(" + ")}</small>}<code>{record.watermarkId ?? t("authenticity.record-list.no-trustmark")}</code></span>
      <i>{record.trustmarkEnabled ? "C2PA + TrustMark" : "C2PA"}</i>
    </button>)}
  </section>;
}
