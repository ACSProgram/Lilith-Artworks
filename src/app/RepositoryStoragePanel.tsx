import { useEffect, useMemo, useState } from "react";
import {
  ChartPie,
  Database,
  HardDrive,
  LoaderCircle,
  RefreshCw,
  ScanLine,
} from "lucide-react";
import type { BackupRuntimeStatus } from "../shared/backupRuntime";
import { formatBytes } from "../shared/format";
import { translateUiText, type UiText, type MessageKey, useT, useLocale, formatDateTime } from "../shared/i18n/index";
import { SettingsOperationProgress } from "./SettingsOperationProgress";
import type {
  ExternalArtworkStorage,
  RepositoryStorageDiskScan,
  RepositoryStorageOverview,
  StorageCategoryKind,
} from "./types";

const CATEGORY_LABELS: Record<StorageCategoryKind, MessageKey> = {
  snapshot: "app.storage.category.snapshot",
  delta: "app.storage.category.delta",
  finalArtifact: "app.storage.category.final-artifact",
  certification: "app.storage.category.certification",
  boardDds: "app.storage.category.board-dds",
  other: "app.storage.category.other",
};

const CATEGORY_ORDER: StorageCategoryKind[] = [
  "snapshot",
  "delta",
  "finalArtifact",
  "certification",
  "boardDds",
  "other",
];

function percentOf(bytes: number, total: number): number {
  if (total <= 0) return 0;
  return Math.min(100, Math.max(0, (bytes / total) * 100));
}

function formatRatio(ratio: number | null): string {
  if (ratio == null) return "—";
  const digits = ratio >= 100 ? 0 : ratio >= 10 ? 1 : 2;
  return `${ratio.toFixed(digits)}×`;
}

interface RepositoryStoragePanelProps {
  ready: boolean;
  overview: RepositoryStorageOverview | null;
  scan: RepositoryStorageDiskScan | null;
  externalStorage: ExternalArtworkStorage[] | null;
  externalScanning: boolean;
  loading: boolean;
  error: string | null;
  scanning: boolean;
  cancelPending: boolean;
  busy: boolean;
  busyLabel: UiText | null;
  runtime: BackupRuntimeStatus | null;
  onRefresh: () => void;
  onScan: () => void;
  onCancelScan: () => void;
  onScanExternal: () => void;
}

export function RepositoryStoragePanel({
  ready,
  overview,
  scan,
  externalStorage,
  externalScanning,
  loading,
  error,
  scanning,
  cancelPending,
  busy,
  busyLabel,
  runtime,
  onRefresh,
  onScan,
  onCancelScan,
  onScanExternal,
}: RepositoryStoragePanelProps) {
  const t = useT();
  const [mode, setMode] = useState<"recorded" | "disk">("recorded");
  const locale = useLocale();
  const scannedAt = scan?.scannedAtMs;

  useEffect(() => {
    if (scannedAt) setMode("disk");
  }, [scannedAt]);

  const effectiveMode = mode === "disk" && scan ? "disk" : "recorded";
  // 两栏各自自洽：记录口径的合计与分类只算库内，库外单独一栏，不做静默合并。
  const total = effectiveMode === "disk" && scan
    ? scan.totalBytes
    : overview?.internalRecordedBytes ?? 0;
  const categories = (effectiveMode === "disk" && scan
    ? scan.categories
    : overview?.categories ?? [])
    .slice()
    .sort((left, right) => CATEGORY_ORDER.indexOf(left.kind) - CATEGORY_ORDER.indexOf(right.kind));
  const diskByArtwork = useMemo(
    () => new Map((scan?.artworkBytes ?? []).map((entry) => [entry.artworkId, entry.bytes])),
    [scan],
  );
  const ddsByBoard = useMemo(
    () => new Map((scan?.ddsByBoard ?? []).map((entry) => [entry.boardId, entry.bytes])),
    [scan],
  );
  const internalArtworks = useMemo(
    () => (overview?.artworks ?? []).filter((artwork) => artwork.location !== "external"),
    [overview],
  );
  /** 作品在当前口径下的字节数：磁盘口径取扫描结果，记录口径取数据库聚合。 */
  const artworkBytesById = useMemo(() => {
    if (effectiveMode === "disk") return diskByArtwork;
    return new Map(
      internalArtworks.map((artwork) => [artwork.artworkId, artwork.recordedBytes]),
    );
  }, [diskByArtwork, effectiveMode, internalArtworks]);
  const sortedArtworks = useMemo(
    () => [...internalArtworks].sort(
      (left, right) => (artworkBytesById.get(right.artworkId) ?? 0)
        - (artworkBytesById.get(left.artworkId) ?? 0),
    ),
    [artworkBytesById, internalArtworks],
  );
  const unassignedRecordedBytes = overview?.unassigned.reduce(
    (sum, entry) => sum + entry.bytes,
    0,
  ) ?? 0;
  const unassignedDiskBytes = scan
    ? Math.max(
      0,
      scan.totalBytes - scan.artworkBytes.reduce((sum, entry) => sum + entry.bytes, 0),
    )
    : 0;
  const unassignedBytes = effectiveMode === "disk" ? unassignedDiskBytes : unassignedRecordedBytes;
  /** 外置作品：记录口径按作品库聚合，磁盘口径不遍历它们的盘。 */
  const externalArtworks = useMemo(
    () => [...(overview?.artworks ?? [])]
      .filter((artwork) => artwork.location === "external")
      .sort((left, right) => right.recordedBytes - left.recordedBytes),
    [overview],
  );
  // 库外合计由后端与分类一起算好，避免前端再加一遍时与分类对不上。
  const externalRecordedBytes = overview?.externalRecordedBytes ?? 0;
  const externalCategories = (overview?.externalCategories ?? [])
    .slice()
    .sort((left, right) => CATEGORY_ORDER.indexOf(left.kind) - CATEGORY_ORDER.indexOf(right.kind))
    .filter((category) => category.bytes > 0);
  const externalUsageById = useMemo(
    () => new Map((externalStorage ?? []).map((entry) => [entry.artworkId, entry])),
    [externalStorage],
  );
  const externalDiskBytes = (externalStorage ?? [])
    .reduce((sum, entry) => sum + (entry.managedBytes ?? 0), 0);
  const externalOfflineCount = externalArtworks.filter((artwork) => !artwork.reachable).length;

  if (!ready) {
    return (
      <div className="storage-empty" role="status">
        <HardDrive aria-hidden="true" size={20} />
        <strong>{t("app.repository.unavailable")}</strong>
        <small>{t("app.storage.empty-description")}</small>
      </div>
    );
  }

  if (!overview && loading) {
    return (
      <div className="storage-empty" role="status">
        <LoaderCircle className="spin" aria-hidden="true" size={20} />
        <strong>{t("app.storage.loading")}</strong>
      </div>
    );
  }

  if (!overview && error) {
    return (
      <div className="storage-empty is-error" role="alert">
        <strong>{t("app.storage.read-error")}</strong>
        <small>{error}</small>
        <button className="secondary-button" type="button" onClick={onRefresh}>{t("app.action.retry")}</button>
      </div>
    );
  }

  return (
    <div className="storage-overview">
      <div className="storage-toolbar">
        <div className="storage-toolbar-copy">
          <strong>{t("app.storage.title")}</strong>
          <small>{t("app.storage.subtitle")}</small>
          {busy && (
            <small className="storage-busy-note" role="status">
              {t("app.storage.current-task", { label: translateUiText(busyLabel) || t("app.storage.busy-fallback") })}
            </small>
          )}
        </div>
        <div className="storage-toolbar-actions">
          <button
            className="secondary-button"
            type="button"
            onClick={onRefresh}
            disabled={busy || loading || scanning}
            title={busy ? t("app.storage.long-task-running") : undefined}
          >
            {loading ? <LoaderCircle className="spin" aria-hidden="true" size={15} /> : <RefreshCw aria-hidden="true" size={15} />}
            {t("app.storage.refresh")}
          </button>
          <button
            className="secondary-button"
            type="button"
            onClick={onScan}
            disabled={busy || scanning || loading}
            title={busy ? t("app.storage.long-task-running") : undefined}
          >
            {scanning ? <LoaderCircle className="spin" aria-hidden="true" size={15} /> : <ScanLine aria-hidden="true" size={15} />}
            {scan ? t("app.storage.rescan-disk") : t("app.storage.scan-disk")}
          </button>
        </div>
      </div>

      {scanning && runtime && (
        <SettingsOperationProgress
          runtime={runtime}
          cancelPending={cancelPending}
          onCancel={onCancelScan}
        />
      )}

      {scan && (
        <small className="storage-scan-note">
          {t("app.storage.scan-note", { time: formatDateTime(scan.scannedAtMs, locale), count: scan.fileCount })}
        </small>
      )}

      {error && overview && (
        <p className="storage-warning storage-refresh-warning">
          {t("app.storage.refresh-failed-prefix")}{error}
        </p>
      )}

      <div className="segmented-control storage-mode-control" role="radiogroup" aria-label={t("app.storage.mode-aria")}>
        <button
          type="button"
          role="radio"
          aria-checked={effectiveMode === "recorded"}
          className={effectiveMode === "recorded" ? "active" : ""}
          onClick={() => setMode("recorded")}
        >
          {t("app.storage.mode-recorded")}</button>
        <button
          type="button"
          role="radio"
          aria-checked={effectiveMode === "disk"}
          className={effectiveMode === "disk" ? "active" : ""}
          disabled={!scan}
          onClick={() => setMode("disk")}
        >
          {t("app.storage.mode-disk")}</button>
      </div>

      <div className="storage-total-grid">
        <div>
          <small>{t("app.storage.internal-recorded")}</small>
          <strong>{formatBytes(overview?.internalRecordedBytes ?? 0)}</strong>
          <span>{t("app.storage.internal-recorded-hint")}</span>
        </div>
        <div>
          <small>{t("app.storage.mode-disk")}</small>
          <strong>{scan ? formatBytes(scan.totalBytes) : t("app.storage.not-scanned")}</strong>
          <span>{t("app.storage.disk-not-scanned-hint")}</span>
        </div>
        <div>
          <small>{t("app.storage.snapshot-compression-ratio")}</small>
          <strong>{formatRatio(overview?.compression.snapshot.ratio ?? null)}</strong>
          <span>{t("app.storage.snapshot-compression-hint")}</span>
        </div>
        <div>
          <small>{t("app.storage.delta-restore-ratio")}</small>
          <strong>{formatRatio(overview?.compression.delta.ratio ?? null)}</strong>
          <span>{t("app.storage.delta-restore-hint")}</span>
        </div>
      </div>

      {overview && overview.unavailableArtworks.length > 0 && (
        <p className="storage-warning">
          {t("app.storage.unavailable-artworks-warning", { count: overview.unavailableArtworks.length })}
        </p>
      )}

      <div className="settings-section storage-section">
        <div className="settings-section-title"><ChartPie aria-hidden="true" size={17} /><h3>{t("app.storage.category-share")}</h3></div>
        {total === 0 ? (
          <p className="storage-muted">{t("app.storage.no-data")}</p>
        ) : (
          <div className="storage-category-list">
            {categories.map((category) => {
              const percent = percentOf(category.bytes, total);
              return (
                <div className="storage-category-row" key={category.kind}>
                  <div className="storage-category-copy">
                    <strong>{t(CATEGORY_LABELS[category.kind])}</strong>
                    <small>{t("app.storage.category-files", { count: category.fileCount })}</small>
                  </div>
                  <span>{formatBytes(category.bytes)} · {percent.toFixed(1)}%</span>
                  <div className="storage-category-bar" aria-hidden="true">
                    <span style={{ width: `${percent}%` }} />
                  </div>
                </div>
              );
            })}
          </div>
        )}
        {effectiveMode === "disk" && scan && (
          <div className="storage-other-breakdown">
            <span>{t("app.storage.breakdown-sqlite", { size: formatBytes(scan.otherBreakdown.sqliteBytes) })}</span>
            <span>{t("app.storage.breakdown-temp", { size: formatBytes(scan.otherBreakdown.tempBytes) })}</span>
            <span>{t("app.storage.breakdown-unrecognized", { size: formatBytes(scan.otherBreakdown.unrecognizedBytes) })}</span>
            <span>{t("app.storage.breakdown-upgrade-residue", { size: formatBytes(scan.otherBreakdown.upgradeResidueBytes) })}</span>
          </div>
        )}
        {scan && scan.missingFiles.length > 0 && (
          <p className="storage-warning">
            {t("app.storage.missing-files-prefix")}
            {scan.missingFiles
              .map((entry) => t("app.storage.missing-file-item", { category: t(CATEGORY_LABELS[entry.kind]), count: entry.count }))
              .join(t("app.storage.list-separator"))}
          </p>
        )}
        {scan && (scan.externalArtworks.length > 0 || scan.unavailableArtworks.length > 0) && (
          <p className="storage-muted">
            {scan.externalArtworks.length > 0
              ? t("app.storage.scan-external-note", { count: scan.externalArtworks.length })
              : ""}
            {scan.unavailableArtworks.length > 0
              ? `${scan.externalArtworks.length > 0 ? " " : ""}${t("app.storage.scan-unavailable-note", { count: scan.unavailableArtworks.length })}`
              : ""}
          </p>
        )}
      </div>

      <div className="settings-section storage-section">
        <div className="settings-section-title"><Database aria-hidden="true" size={17} /><h3>{t("app.storage.artwork-share")}</h3></div>
        {sortedArtworks.length === 0 && unassignedBytes === 0 ? (
          <p className="storage-muted">{t("app.storage.no-artwork-data")}</p>
        ) : (
          <div className="storage-artwork-list">
            {sortedArtworks.map((artwork) => {
              const bytes = artworkBytesById.get(artwork.artworkId) ?? 0;
              return (
                <details className="storage-artwork" key={artwork.artworkId}>
                  <summary>
                    <div className="storage-artwork-copy">
                      <strong>{artwork.title}{artwork.trashed ? t("app.storage.trashed-suffix") : ""}</strong>
                      <small>
                        {artwork.groupPath.length > 0 ? artwork.groupPath.join(" / ") : t("app.storage.root-group")}
                        {t("app.storage.artwork-branch-count", { count: artwork.branchCount })}{t("app.storage.artwork-node-count", { count: artwork.nodeCount })}
                      </small>
                    </div>
                    <div className="storage-artwork-size">
                      <strong>{formatBytes(bytes)}</strong>
                      <small>{percentOf(bytes, total).toFixed(1)}%</small>
                    </div>
                  </summary>
                  <div className="storage-artwork-body">
                    {artwork.branches.map((branch) => (
                      <details className="storage-branch" key={branch.branchId}>
                        <summary>
                          <span>{branch.title}</span>
                          <small>{effectiveMode === "disk" ? t("app.storage.recorded-prefix") : ""}{formatBytes(branch.recordedBytes)}</small>
                        </summary>
                        <div className="storage-branch-body">
                          <p className="storage-branch-summary">
                            {t("app.storage.branch-summary", { snapshot: formatBytes(branch.snapshotBytes), delta: formatBytes(branch.deltaBytes), finalArtifact: formatBytes(branch.finalArtifactBytes), certification: formatBytes(branch.certificationBytes) })}
                          </p>
                          {branch.finalArtifact && (
                            <div className="storage-record-row">
                              <span>{t("app.storage.category.final-artifact")}</span>
                              <small title={branch.finalArtifact.sourcePath}>{branch.finalArtifact.sourcePath}</small>
                              <strong>{formatBytes(branch.finalArtifact.byteSize)}</strong>
                            </div>
                          )}
                          {branch.certificationRecords.map((record) => (
                            <div className="storage-record-row" key={record.id}>
                              <span>{record.title || t("app.storage.certification-record-fallback")}</span>
                              <small title={record.outputPath}>{record.outputPath}</small>
                              <strong>{formatBytes(record.outputBytes)}</strong>
                            </div>
                          ))}
                          {branch.nodes.map((node) => (
                            <div className="storage-node-row" key={node.id}>
                              <div className="storage-node-copy">
                                <strong>{node.title}</strong>
                                <small>
                                  {formatDateTime(node.createdMs, locale)} ·
                                  {node.isCheckpoint ? t("app.storage.node-kind-checkpoint") : t("app.storage.node-kind-normal")} ·
                                  {node.hasSnapshot ? t("app.storage.node-kind-snapshot") : t("app.storage.node-kind-delta")}
                                </small>
                              </div>
                              <div className="storage-node-size">
                                <span>{t("app.storage.logical-size", { size: formatBytes(node.logicalSize) })}</span>
                                <span>{node.hasSnapshot ? t("app.storage.storage-kind-snapshot") : t("app.storage.storage-kind-rebuild")} {formatBytes(node.chunkFileSize)}</span>
                                <span>{t("app.storage.chunk-count", { count: node.chunkCount })}</span>
                                <span>{formatRatio(node.compressionRatio)}</span>
                              </div>
                            </div>
                          ))}
                        </div>
                      </details>
                    ))}
                    {artwork.boards.length > 0 && (
                      <div className="storage-board-list">
                        {artwork.boards.map((board) => {
                          const ddsBytes = ddsByBoard.get(board.boardId);
                          return (
                            <div className="storage-board-row" key={board.boardId}>
                              <span>{board.name}{board.trashed ? t("app.storage.trashed-suffix") : ""}</span>
                              <small>
                                {t("app.storage.board-image-count", { count: board.imageCount })}
                                {ddsBytes != null ? ` · ${formatBytes(ddsBytes)}` : t("app.storage.disk-not-scanned-suffix")}
                              </small>
                            </div>
                          );
                        })}
                      </div>
                    )}
                  </div>
                </details>
              );
            })}
            {unassignedBytes > 0 && (
              <div className="storage-artwork is-unassigned">
                <div className="storage-artwork-copy">
                  <strong>{t("app.storage.unassigned")}</strong>
                  <small>
                    {effectiveMode === "disk"
                      ? t("app.storage.unassigned-disk-hint")
                      : overview?.unassigned.map((entry) => t(CATEGORY_LABELS[entry.kind])).join(t("app.storage.list-separator"))}
                  </small>
                </div>
                <div className="storage-artwork-size">
                  <strong>{formatBytes(unassignedBytes)}</strong>
                  <small>{percentOf(unassignedBytes, total).toFixed(1)}%</small>
                </div>
              </div>
            )}
          </div>
        )}
      </div>

      <div className="settings-section storage-section">
        <div className="settings-section-title"><HardDrive aria-hidden="true" size={17} /><h3>{t("app.storage.external-section")}</h3></div>
        {externalArtworks.length === 0 ? (
          <p className="storage-muted">{t("app.storage.external-empty")}</p>
        ) : (
          <>
            <div className="storage-external-summary">
              <span>{t("app.storage.external-summary", { count: externalArtworks.length, size: formatBytes(externalRecordedBytes) })}</span>
              <span>
                {externalOfflineCount > 0
                  ? t("app.storage.external-reachable-summary", { reachable: externalArtworks.length - externalOfflineCount, offline: externalOfflineCount })
                  : t("app.storage.external-all-reachable")}
              </span>
              <button
                className="secondary-button"
                type="button"
                onClick={onScanExternal}
                disabled={busy || externalScanning}
                title={t("app.storage.external-scan-hint")}
              >
                {externalScanning
                  ? <LoaderCircle className="spin" aria-hidden="true" size={15} />
                  : <ScanLine aria-hidden="true" size={15} />}
                {externalStorage ? t("app.storage.external-rescan") : t("app.storage.external-scan")}
              </button>
            </div>
            <p className="storage-muted">
              {t("app.storage.external-hint")}</p>
            {externalCategories.length > 0 && (
              <div className="storage-other-breakdown">
                {externalCategories.map((category) => (
                  <span key={category.kind}>
                    {t(CATEGORY_LABELS[category.kind])}{t("app.storage.colon")}{formatBytes(category.bytes)}
                  </span>
                ))}
              </div>
            )}
            <div className="storage-artwork-list">
              {externalArtworks.map((artwork) => {
                const usage = externalUsageById.get(artwork.artworkId);
                return (
                  <div className="storage-external-row" key={artwork.artworkId}>
                    <div className="storage-artwork-copy">
                      <strong>{artwork.title}{artwork.trashed ? t("app.storage.trashed-suffix") : ""}</strong>
                      <small title={artwork.storageRoot ?? undefined}>{artwork.storageRoot}</small>
                    </div>
                    <div className="storage-external-facts">
                      <span>{artwork.reachable ? t("app.storage.reachable") : t("app.storage.unreachable")}</span>
                      <span>{t("app.storage.recorded-size", { size: formatBytes(artwork.recordedBytes) })}</span>
                      {usage && (
                        <span>
                          {usage.unavailableReason === null
                            ? t("app.storage.work-data", { size: formatBytes(usage.managedBytes ?? 0) })
                            : translateUiText(usage.unavailableReason)}
                          {usage.unavailableReason === null && (usage.otherEntries ?? 0) > 0
                            ? t("app.storage.other-entries", { count: usage.otherEntries ?? 0 })
                            : ""}
                        </span>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
            {externalStorage && (
              <p className="storage-muted">
                {t("app.storage.external-total", { size: formatBytes(externalDiskBytes) })}
              </p>
            )}
          </>
        )}
      </div>
    </div>
  );
}
