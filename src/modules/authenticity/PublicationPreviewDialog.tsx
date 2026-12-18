import {
  Image as ImageIcon, ImageDown, LoaderCircle, Maximize2, X, ZoomIn, ZoomOut,
} from "lucide-react";
import { formatBytes } from "../../shared/format";
import type {
  OutputPreviewTileSource, PreviewImage, PublicationPreview,
} from "./types";
import { tileOverlayStyle, type TileRequest } from "./previewTile";
import { usePreviewTiles } from "./usePreviewTiles";
import { usePreviewViewport } from "./usePreviewViewport";
import { useT } from "../../shared/i18n/index";

interface PublicationPreviewDialogProps {
  preview: PublicationPreview;
  busy: boolean;
  cancelling: boolean;
  publishBlocked?: boolean;
  publishBlockedReason?: string;
  onRequestTile: (source: OutputPreviewTileSource, request: TileRequest) => Promise<PreviewImage>;
  onBack: () => void;
  onCancel: () => void;
  onPublish: () => void;
}

export function PublicationPreviewDialog({ preview, busy, cancelling, publishBlocked = false, publishBlockedReason, onRequestTile, onBack, onCancel, onPublish }: PublicationPreviewDialogProps) {
  const t = useT();
  const view = usePreviewViewport(preview);
  const { tile, desiredTileKey } = usePreviewTiles({
    preview,
    image: view.image,
    tileSource: view.tileSource,
    displayWidth: view.displayWidth,
    displayHeight: view.displayHeight,
    viewport: view.viewport,
    busy,
    onRequestTile,
  });
  const image = view.image;
  return <div className="dialog-backdrop publication-preview-backdrop" onMouseDown={() => { if (!busy) onBack(); }}>
    <section className="publication-preview-dialog" role="dialog" aria-modal="true" aria-labelledby="publication-preview-title" onMouseDown={(event) => event.stopPropagation()}>
      <header>
        <div><small>{t("authenticity.preview.eyebrow")}</small><h2 id="publication-preview-title">{t("authenticity.preview.export-title")}</h2><span>{preview.sourceWidth} x {preview.sourceHeight} · {formatBytes(preview.outputBytes)} · {preview.cacheHit ? t("authenticity.preview.cache-hit") : t("authenticity.preview.render-encode", { render: String(preview.renderMs), encode: String(preview.encodeMs) })}</span></div>
        <div className="preview-zoom-controls">
          <button className="icon-button" type="button" title={t("authenticity.preview.zoom-out")} onClick={view.zoomOut}><ZoomOut size={16} /></button>
          <button className="zoom-value" type="button" title={t("authenticity.preview.actual-size")} onClick={view.zoomToActualSize}>{Math.round(view.effectiveZoom * 100)}%</button>
          <button className="icon-button" type="button" title={t("authenticity.preview.zoom-in")} onClick={view.zoomIn}><ZoomIn size={16} /></button>
          <button className="icon-button" type="button" title={t("authenticity.preview.fit-window")} onClick={view.resetZoom}><Maximize2 size={16} /></button>
          <button className={`icon-button${view.showOriginal ? " active" : ""}`} type="button" title={view.showOriginal ? t("authenticity.preview.show-compressed") : t("authenticity.preview.show-original")} disabled={view.imageSwitching} onClick={() => void view.toggleOriginal()}><ImageIcon size={16} /></button>
          <button className="icon-button" type="button" title={t("authenticity.preview.close")} disabled={busy} onClick={onBack}><X size={17} /></button>
        </div>
      </header>
      <div className="publication-preview-stage">
        <div
          ref={view.canvasRef}
          className="publication-preview-canvas"
          onScroll={view.syncViewport}
          {...view.canvasPointerHandlers}
          onDragStart={(event) => event.preventDefault()}
        >
          <div
            className="publication-preview-content"
            style={{ width: `${view.displayWidth}px`, height: `${view.displayHeight}px` }}
          >
            <div
              className="publication-preview-image"
              style={{ width: `${view.displayWidth}px`, height: `${view.displayHeight}px` }}
            >
              <img ref={view.imageRef} src={image.dataUrl} alt={view.showOriginal ? t("authenticity.preview.original-alt") : t("authenticity.preview.export-title")} draggable={false} onLoad={view.syncViewport} style={{ width: `${view.displayWidth}px`, height: `${view.displayHeight}px` }} />
              {tile && tile.key === desiredTileKey && <img
                className="publication-preview-tile"
                src={tile.image.dataUrl}
                alt=""
                draggable={false}
                style={tileOverlayStyle(tile.request, preview.sourceWidth, preview.sourceHeight)}
              />}
            </div>
          </div>
        </div>
        {view.navigable && view.navigationRect && <div
          className="publication-preview-navigator"
          title={t("authenticity.preview.navigator-title")}
          style={{ aspectRatio: `${image.width} / ${image.height}` }}
          {...view.navigatorPointerHandlers}
        >
          <img src={image.dataUrl} alt="" draggable={false} />
          <span style={{ left: `${view.navigationRect.left}%`, top: `${view.navigationRect.top}%`, width: `${view.navigationRect.width}%`, height: `${view.navigationRect.height}%` }} />
        </div>}
      </div>
      <footer><span>{busy ? (cancelling ? t("authenticity.preview.cancel-safe-status") : t("authenticity.preview.publishing-status")) : view.showOriginal ? t("authenticity.preview.original-hint") : t("authenticity.preview.thumbnail-hint")}</span><div><button className="secondary-button" type="button" disabled={busy} onClick={onBack}>{t("authenticity.preview.back")}</button><button className={busy ? "secondary-button" : "primary-button"} type="button" disabled={cancelling || (!busy && publishBlocked)} title={!busy && publishBlocked ? publishBlockedReason : undefined} onClick={busy ? onCancel : onPublish}>{busy ? (cancelling ? <LoaderCircle className="spin" size={16} /> : <X size={16} />) : <ImageDown size={16} />}{busy ? (cancelling ? t("authenticity.preview.cancelling") : t("authenticity.preview.cancel-signing")) : t("authenticity.preview.sign-and-publish")}</button></div></footer>
    </section>
  </div>;
}
