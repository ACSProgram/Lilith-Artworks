import { FileImage, FolderInput, FolderPlus, GitBranch } from "lucide-react";
import type { ReactNode } from "react";
import type { LibraryNode } from "./types";
import { translateUiText } from "../../shared/i18n/uiText";

export function WorkspaceEmpty({ icon, title, description, action }: {
  icon: ReactNode;
  title: string;
  description: string;
  action?: ReactNode;
}) {
  return (
    <div className="empty-workspace">
      <div className="empty-icon">{icon}</div>
      <h1>{title}</h1>
      <p>{description}</p>
      {action}
    </div>
  );
}

export function NodeOverview({ node, selectedCount }: { node: LibraryNode; selectedCount: number }) {
  return (
    <div className="node-overview">
      <header>
        <div className={`overview-icon ${node.kind}`}>
          {node.kind === "group" ? <FolderPlus aria-hidden="true" size={22} /> : <FileImage aria-hidden="true" size={22} />}
        </div>
        <div>
          <span>{node.kind === "group" ? "分组" : "Artwork"}</span>
          <h1>{node.title}</h1>
        </div>
      </header>
      {selectedCount > 1 ? (
        <div className="selection-summary"><strong>{selectedCount}</strong><span>个节点已选择，可一起拖动或移到回收站。</span></div>
      ) : node.kind === "group" ? (
        <dl className="overview-facts">
          <div><dt>直接子节点</dt><dd>{node.children.length}</dd></div>
          <div><dt>最后更新</dt><dd>{new Date(node.updatedMs).toLocaleString()}</dd></div>
        </dl>
      ) : (
        <>
          <dl className="overview-facts">
            <div><dt>分支数量</dt><dd>{node.artwork?.branchCount ?? 0}</dd></div>
            <div><dt>主分支</dt><dd>{node.artwork?.primaryBranch?.title ?? "未创建"}</dd></div>
            <div><dt>位置</dt><dd>{node.artwork?.location === "external" ? "外置" : "库内"}</dd></div>
          </dl>
          {node.artwork?.location === "external" && (
            <section className="source-file-band">
              <FolderInput aria-hidden="true" size={18} />
              <div>
                <span>作品文件夹</span>
                <strong>{node.artwork.storageRoot ?? "-"}</strong>
              </div>
            </section>
          )}
          {node.artwork?.location === "external" && (
            <p className="editor-hint">
              作品文件夹内的作品库、snapshots、deltas、temp、artifacts 与 boards 由应用管理，请不要放入其它文件。
            </p>
          )}
          {node.artwork?.availability === "offline" && (
            <p className="migration-failed-notice">
              作品文件夹当前不可用（可能盘未连接或已移动）；作品数据仍在原位，重新连接后再打开。
            </p>
          )}
          <section className="source-file-band">
            <GitBranch aria-hidden="true" size={18} />
            <div><span>工作文件</span><strong>{node.artwork?.primaryBranch?.sourcePath ?? "-"}</strong></div>
          </section>
          {node.artwork?.migrationFailedReason ? (
            <p className="migration-failed-notice">
              历史记录未迁移，图片与成品文件仍在：{translateUiText(node.artwork.migrationFailedReason)}
            </p>
          ) : null}
        </>
      )}
    </div>
  );
}
