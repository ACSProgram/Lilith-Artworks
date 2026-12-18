import {
  AlertTriangle,
  FolderOpen,
  ImageDown,
  X,
} from "lucide-react";
import { useState, type ReactNode } from "react";
import {
  CANVAS_EXPORT_DEFAULT_MARGIN,
  CANVAS_EXPORT_MAX_MARGIN,
  CANVAS_EXPORT_MAX_SCALE,
  CANVAS_EXPORT_MIN_SCALE,
  clampCanvasExportMargin,
  type CanvasExportPlan,
} from "./exportPolicy";
import { pickPinBoardExportDirectory } from "./api";
import { useT } from "../../shared/i18n/index";

/**
 * 素材板本地对话框外壳：backdrop 点击与 Escape 关闭、统一的头部与页脚。
 *
 * 结构是 `modal-backdrop pin-board-dialog-backdrop` + `modal <className>` +
 * `pin-board-dialog-header/body` + `modal-footer`；样式在 `src/styles/pin-board.css`
 * 的「对话框」段，观感本身留给人工验收。
 */
function PinBoardDialog({
  className,
  titleId,
  icon,
  title,
  subtitle,
  onSubmit,
  onClose,
  children,
  footer,
}: {
  className: string;
  titleId: string;
  icon: ReactNode;
  title: string;
  subtitle: string;
  onSubmit: () => void;
  onClose: () => void;
  children: ReactNode;
  footer: ReactNode;
}) {
  const t = useT();
  return (
    <div
      className="modal-backdrop pin-board-dialog-backdrop"
      role="presentation"
      onPointerDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <form
        className={`modal ${className}`}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        onKeyDown={(event) => {
          if (event.key === "Escape") onClose();
        }}
        onSubmit={(event) => {
          event.preventDefault();
          onSubmit();
        }}
      >
        <header className="pin-board-dialog-header">
          <span className="pin-board-dialog-header-icon" aria-hidden="true">
            {icon}
          </span>
          <div className="pin-board-dialog-heading">
            <h2 id={titleId}>{title}</h2>
            <p>{subtitle}</p>
          </div>
          <button className="icon-button" type="button" onClick={onClose} title={t("pin-board.common.close")} aria-label={t("pin-board.common.close")}>
            <X size={17} />
          </button>
        </header>
        <div className="pin-board-dialog-body">{children}</div>
        <footer className="modal-footer">{footer}</footer>
      </form>
    </div>
  );
}

/** 倍率输入框的文本：最多四位小数并去掉尾随零（0.4400 → 0.44，2.0000 → 2）。 */
function formatScaleText(scale: number): string {
  return scale.toFixed(4).replace(/\.?0+$/, "");
}

/**
 * 整画布导出对话框。
 *
 * 三个数字互相咬合：**倍率**是唯一的事实来源，**输出宽度**是它的另一种写法，改哪
 * 一个都会把另一个算回来；**边距**只改变画布范围，因此宽度随之变化而倍率不动。
 * 默认倍率由 `autoScale` 给出（1x 与「塞进建议上限」取小），填过之后以填的为准——
 * 建议上限只提示，不再偷偷压倍率。
 *
 * 「输出尺寸」与实际写出的 PNG 共用渲染器的 `canvasExportPlan`，所以对话框说
 * 20000 宽，文件就是 20000 宽。
 */
export function PinBoardExportDialog({
  limit,
  boardName,
  planFor,
  autoScale,
  onStart,
  onClose,
}: {
  limit: number;
  boardName: string;
  planFor: (scale: number, margin: number) => CanvasExportPlan | null;
  autoScale: (margin: number) => number;
  onStart: (request: {
    directory: string;
    fileName: string;
    scale: number;
    margin: number;
  }) => void;
  onClose: () => void;
}) {
  const t = useT();
  const [directory, setDirectory] = useState<string | null>(null);
  const [fileName, setFileName] = useState(boardName);
  const [margin, setMargin] = useState(CANVAS_EXPORT_DEFAULT_MARGIN);
  const [marginText, setMarginText] = useState(String(CANVAS_EXPORT_DEFAULT_MARGIN));
  const [scale, setScale] = useState(() => autoScale(CANVAS_EXPORT_DEFAULT_MARGIN));
  const [scaleText, setScaleText] = useState(() => formatScaleText(scale));
  const plan = planFor(scale, margin);
  const [widthText, setWidthText] = useState(() => (plan ? String(plan.width) : ""));
  const [picking, setPicking] = useState(false);
  /** 含边距的内容宽度（世界单位）：宽度与倍率互换时用得到。 */
  const paddedWidth = plan ? plan.bounds.maxX - plan.bounds.minX : 0;
  const ready = directory !== null && plan !== null && fileName.trim() !== "";

  const chooseDirectory = async () => {
    if (picking) return;
    setPicking(true);
    try {
      const picked = await pickPinBoardExportDirectory();
      if (picked) setDirectory(picked);
    } catch {
      // 选择器不可用时保持原状，用户可以重试。
    } finally {
      setPicking(false);
    }
  };

  /** 把倍率写进两个输入框：宽度按同一份计划回算，不会出现「说的和算的不一致」。 */
  const applyScale = (next: number) => {
    setScale(next);
    setScaleText(formatScaleText(next));
    const nextPlan = planFor(next, margin);
    if (nextPlan) setWidthText(String(nextPlan.width));
  };

  const inputScale = (raw: string) => {
    setScaleText(raw);
    const parsed = Number(raw);
    if (raw.trim() === "" || !Number.isFinite(parsed) || parsed <= 0) return;
    const next = Math.min(CANVAS_EXPORT_MAX_SCALE, Math.max(CANVAS_EXPORT_MIN_SCALE, parsed));
    setScale(next);
    const nextPlan = planFor(next, margin);
    if (nextPlan) setWidthText(String(nextPlan.width));
    // 只在上限夹过时改写输入框，避免打字过程中光标被挪走。
    if (next !== parsed) setScaleText(formatScaleText(next));
  };

  /**
   * 失焦时把倍率对齐到**实际生效**的值：撞上硬上限（边长或总像素）时计划里的倍率会被
   * 收敛，输入框要跟着显示收敛后的数字。打字过程中不回写，否则「99」在敲下「9」时就被
   * 改写成收敛值，后面的字符再也输不进去。
   */
  const commitScale = () => {
    const nextPlan = planFor(scale, margin);
    applyScale(nextPlan ? nextPlan.scale : scale);
  };

  /**
   * 宽度输入只是倍率的另一种写法：换算出的倍率同样落在 0.01–8 之间，否则很小的
   * 宽度会让倍率显示出「0」这种既不可读也不合法的值（失焦时按实际计划回写宽度）。
   */
  const inputWidth = (raw: string) => {
    setWidthText(raw);
    const parsed = Number(raw);
    if (raw.trim() === "" || !Number.isFinite(parsed) || parsed < 1 || paddedWidth <= 0) return;
    const next = Math.min(
      CANVAS_EXPORT_MAX_SCALE,
      Math.max(CANVAS_EXPORT_MIN_SCALE, parsed / paddedWidth),
    );
    setScale(next);
    setScaleText(formatScaleText(next));
  };

  /** 边距只改画布范围：倍率不动，输出宽度按同一倍率重算。 */
  const applyMargin = (next: number) => {
    setMargin(next);
    const nextPlan = planFor(scale, next);
    if (nextPlan) setWidthText(String(nextPlan.width));
  };

  const inputMargin = (raw: string) => {
    setMarginText(raw);
    const parsed = Number(raw);
    if (raw.trim() === "" || !Number.isFinite(parsed)) return;
    if (parsed < 0 || parsed > CANVAS_EXPORT_MAX_MARGIN) return;
    applyMargin(Math.round(parsed));
  };

  const commitMargin = (raw: string) => {
    const parsed = Number(raw);
    const next = raw.trim() !== "" && Number.isFinite(parsed)
      ? clampCanvasExportMargin(parsed)
      : margin;
    setMarginText(String(next));
    applyMargin(next);
  };

  return (
    <PinBoardDialog
      className="pin-board-export-dialog"
      titleId="pin-board-export-title"
      icon={<ImageDown size={18} />}
      title={t("pin-board.dialogs.export-canvas")}
      subtitle={t("pin-board.dialogs.export-canvas-subtitle")}
      onSubmit={() => {
        if (!ready || !directory) return;
        onStart({
          directory,
          fileName: fileName.trim(),
          scale,
          margin,
        });
      }}
      onClose={onClose}
      footer={(
        <>
          <button className="secondary-button" type="button" onClick={onClose}>{t("pin-board.common.cancel")}</button>
          <button className="primary-button" type="submit" disabled={!ready}>
            {plan?.overLimit ? t("pin-board.dialogs.export-anyway") : t("pin-board.dialogs.start-export")}
          </button>
        </>
      )}
    >
      <div className="pin-board-dialog-field">
        <span className="pin-board-dialog-label"><span>{t("pin-board.dialogs.export-location")}</span></span>
        <div className="pin-board-export-path">
          <span title={directory ?? undefined}>
            {directory ?? t("pin-board.dialogs.no-folder")}
          </span>
          <button type="button" className="secondary-button" disabled={picking} onClick={() => void chooseDirectory()}>
            <FolderOpen size={14} aria-hidden="true" />
            {t("pin-board.dialogs.choose")}
          </button>
        </div>
      </div>
      <div className="pin-board-dialog-field">
        <span className="pin-board-dialog-label"><span>{t("pin-board.dialogs.file-name")}</span></span>
        <div className="pin-board-export-input">
          <input
            type="text"
            value={fileName}
            maxLength={80}
            spellCheck={false}
            aria-label={t("pin-board.dialogs.export-file-name")}
            onChange={(event) => setFileName(event.target.value)}
          />
          <span className="pin-board-export-suffix">.png</span>
        </div>
      </div>
      <div className="pin-board-export-grid">
        <div className="pin-board-dialog-field">
          <span className="pin-board-dialog-label"><span>{t("pin-board.dialogs.scale")}</span></span>
          <div className="pin-board-export-input">
            <input
              type="number"
              min={CANVAS_EXPORT_MIN_SCALE}
              max={CANVAS_EXPORT_MAX_SCALE}
              step={0.01}
              value={scaleText}
              aria-label={t("pin-board.dialogs.export-scale")}
              onChange={(event) => inputScale(event.target.value)}
              onBlur={commitScale}
            />
            <span className="pin-board-export-suffix">×</span>
          </div>
        </div>
        <div className="pin-board-dialog-field">
          <span className="pin-board-dialog-label"><span>{t("pin-board.dialogs.width-px")}</span></span>
          <div className="pin-board-export-input">
            <input
              type="number"
              min={1}
              step={1}
              value={widthText}
              aria-label={t("pin-board.dialogs.export-width")}
              disabled={!plan}
              onChange={(event) => inputWidth(event.target.value)}
              onBlur={() => {
                if (plan) setWidthText(String(plan.width));
              }}
            />
          </div>
        </div>
        <div className="pin-board-dialog-field">
          <span className="pin-board-dialog-label"><span>{t("pin-board.dialogs.margin-px")}</span></span>
          <div className="pin-board-export-input">
            <input
              type="number"
              min={0}
              max={CANVAS_EXPORT_MAX_MARGIN}
              step={1}
              value={marginText}
              aria-label={t("pin-board.dialogs.export-margin")}
              onChange={(event) => inputMargin(event.target.value)}
              onBlur={(event) => commitMargin(event.target.value)}
            />
          </div>
        </div>
      </div>
      <div className="pin-board-export-summary" aria-live="polite">
        {plan ? (
          <div>
            <span>{t("pin-board.dialogs.output-size")}</span>
            <strong>{plan.width} × {plan.height} {t("pin-board.units.pixel")}</strong>
          </div>
        ) : (
          <p className="pin-board-export-empty">{t("pin-board.dialogs.empty")}</p>
        )}
      </div>
      {plan?.overLimit && (
        <div className="pin-board-export-warning" role="alert">
          <AlertTriangle size={15} aria-hidden="true" />
          <span>{t("pin-board.dialogs.over-limit", { limit })}</span>
        </div>
      )}
      <p className="pin-board-export-hint">
        {t("pin-board.dialogs.suffix-hint")}</p>
    </PinBoardDialog>
  );
}
