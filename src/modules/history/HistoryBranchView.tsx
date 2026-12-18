import type { ReactNode } from "react";
import { formatBytes } from "../../shared/format";
import { verifyIssueLabel, verifyIssueNotice } from "./historyModel";
import { InspectorPreview } from "./NodePreview";
import type { NodeFormatState, NodeThumbnailState } from "./useNodePreview";
import type { ArtworkBranch, ArtworkHistory, HistoryNode } from "./types";
import { translateUiText, useT, useLocale, formatDateTime } from "../../shared/i18n/index";

interface HistoryBranchViewProps {
  history: ArtworkHistory;
  selectedBranch: ArtworkBranch | null;
  branchLine: HistoryNode[];
  renderNode: (node: HistoryNode) => ReactNode;
}

/** 当前分支视图：按祖先链逐张列出节点卡片。卡片由页面提供，与总览共用选中逻辑。 */
export function HistoryBranchView({
  history,
  selectedBranch,
  branchLine,
  renderNode,
}: HistoryBranchViewProps) {
  const t = useT();
  return <section className="history-graph branch-list">
    <header>
      <div className="history-graph-title">
        <strong>{selectedBranch?.title}</strong>
        <span>{t("history.graph.node-count", { count: history.nodes.length })}{t("history.graph.branch-count", { count: history.branches.length })}</span>
      </div>
    </header>
    <div className="branch-line">{branchLine.map(renderNode)}</div>
  </section>;
}

interface HistoryInspectorProps {
  selectedNode: HistoryNode | null;
  nodeFormat: NodeFormatState | null;
  nodeThumbnail: NodeThumbnailState | null;
  disabled: boolean;
  onRefreshThumbnail: (node: HistoryNode) => void;
}

/** 节点信息栏：总览与当前分支视图共用，显示格式版本、存储统计、校验状态与缩略图。 */
export function HistoryInspector({
  selectedNode,
  nodeFormat,
  nodeThumbnail,
  disabled,
  onRefreshThumbnail,
}: HistoryInspectorProps) {
  const locale = useLocale();
  const t = useT();
  return <aside className="history-inspector">
    <header>{t("history.inspector.title")}</header>
    {selectedNode ? <>
      <InspectorPreview
        title={selectedNode.title}
        preview={nodeThumbnail?.nodeId === selectedNode.id ? nodeThumbnail.value : null}
        refreshing={nodeThumbnail?.nodeId === selectedNode.id && nodeThumbnail.loading}
        disabled={disabled}
        onRefresh={() => onRefreshThumbnail(selectedNode)}
      />
      <dl>
        <div><dt>{t("history.inspector.name")}</dt><dd>{selectedNode.title}</dd></div>
        {selectedNode.note && <div><dt>{t("history.inspector.note")}</dt><dd>{selectedNode.note}</dd></div>}
        <div><dt>{t("history.inspector.commit-kind")}</dt><dd>{selectedNode.commitKind === "automatic" ? t("history.commit-kind.automatic") : t("history.commit-kind.manual")}</dd></div>
        <div>
          <dt>{t("history.inspector.format-version")}</dt>
          <dd>
            {nodeFormat?.nodeId === selectedNode.id && !nodeFormat.loading
              ? nodeFormat.value
                ? <span className="history-format-tag">{t("history.inspector.chunk-file-format", { version: nodeFormat.value })}</span>
                : <span className="history-format-muted">{t("history.inspector.unknown")}</span>
              : <span className="history-format-muted">{t("history.inspector.loading")}</span>}
          </dd>
        </div>
        <div><dt>{t("history.inspector.original-file")}</dt><dd>{formatBytes(selectedNode.logicalSize)}</dd></div>
        <div><dt>{t("history.inspector.current-storage")}</dt><dd>{formatBytes(selectedNode.chunkFileSize)}</dd></div>
        <div><dt>{t("history.inspector.chunks")}</dt><dd>{selectedNode.chunkCount}</dd></div>
        <div className="history-verify-row">
          <dt>{t("history.inspector.file-status")}</dt>
          <dd>
            {selectedNode.verifyIssue
              ? <span className={`history-verify-state ${selectedNode.verifyIssue}`}>{verifyIssueLabel(selectedNode.verifyIssue)}</span>
              : selectedNode.verifiedMs != null
                ? <span className="history-verify-state ok">{t("history.inspector.status-ok")}</span>
                : <span className="history-format-muted">{t("history.inspector.status-unchecked")}</span>}
            {selectedNode.verifiedMs != null && !selectedNode.verifyIssue && <small className="history-verify-time">{formatDateTime(selectedNode.verifiedMs, locale)}</small>}
          </dd>
          {selectedNode.verifyIssue && <dd className="history-verify-note">{verifyIssueNotice(selectedNode.verifyIssue)}</dd>}
          {selectedNode.verifyError && <dd className="history-verify-detail">{translateUiText(selectedNode.verifyError)}</dd>}
        </div>
        <div><dt>SHA-256</dt><dd><code>{selectedNode.sha256}</code></dd></div>
      </dl>
    </> : <p>{t("history.inspector.empty-hint")}</p>}
  </aside>;
}
