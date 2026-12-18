import { useMemo } from "react";
import type { CSSProperties, ReactNode } from "react";
import { HistoryTimeline, Mindmap } from "./HistoryGraph";
import {
  buildHistoryTree, HISTORY_NODE_WIDTH_MAX, HISTORY_NODE_WIDTH_MIN,
} from "./historyModel";
import type { ArtworkHistory, HistoryNode } from "./types";
import { useT } from "../../shared/i18n/index";

interface HistoryOverviewProps {
  history: ArtworkHistory;
  selectedNodeId: string | null;
  mindmapMode: "compact" | "timeline";
  onMindmapModeChange: (mode: "compact" | "timeline") => void;
  mindmapNodeWidth: number;
  onMindmapNodeWidthChange: (width: number) => void;
  renderNode: (node: HistoryNode) => ReactNode;
  onJump: (nodeId: string) => void;
}

/** 历史总览：时间轴、mindmap 控件与节点卡片。卡片本身由页面提供，以共用选择与上下文菜单。 */
export function HistoryOverview({
  history,
  selectedNodeId,
  mindmapMode,
  onMindmapModeChange,
  mindmapNodeWidth,
  onMindmapNodeWidthChange,
  renderNode,
  onJump,
}: HistoryOverviewProps) {
  const t = useT();
  const roots = useMemo(() => buildHistoryTree(history.nodes), [history.nodes]);

  return <>
    {mindmapMode === "timeline" && (
      <HistoryTimeline
        branches={history.branches}
        nodes={history.nodes}
        selectedNodeId={selectedNodeId}
        onJump={onJump}
      />
    )}
    <section
      className="history-graph mindmap"
      style={{ "--mindmap-node-width": `${mindmapNodeWidth}px` } as CSSProperties}
    >
      <header>
        <div className="history-graph-title">
          <strong>{t("history.overview.title")}</strong>
          <span>{t("history.graph.node-count", { count: history.nodes.length })}{t("history.graph.branch-count", { count: history.branches.length })}</span>
        </div>
        <div className="mindmap-controls">
          <label title={t("history.overview.node-width-hint")}>
            <span>{t("history.overview.node-width")}</span>
            <input
              type="range"
              min={HISTORY_NODE_WIDTH_MIN}
              max={HISTORY_NODE_WIDTH_MAX}
              step={10}
              value={mindmapNodeWidth}
              onChange={(event) => onMindmapNodeWidthChange(Number(event.target.value))}
            />
            <output>{mindmapNodeWidth}px</output>
          </label>
          <div className="segmented-control" aria-label={t("history.overview.layout-aria-label")}>
            <button
              className={mindmapMode === "compact" ? "active" : ""}
              type="button"
              onClick={() => onMindmapModeChange("compact")}
            >
              {t("history.overview.mode-compact")}</button>
            <button
              className={mindmapMode === "timeline" ? "active" : ""}
              type="button"
              onClick={() => onMindmapModeChange("timeline")}
            >
              {t("history.overview.mode-timeline")}</button>
          </div>
        </div>
      </header>
      {!history.nodes.length && <div className="history-empty">{t("history.overview.empty-hint")}</div>}
      <Mindmap
        branches={roots}
        renderNode={renderNode}
        mode={mindmapMode}
        branchesByNode={history.branches}
      />
    </section>
  </>;
}
