import { FileImage, FolderInput, FolderPlus, GitBranch } from "lucide-react";
import type { ReactNode } from "react";
import type { LibraryNode } from "./types";
import { translateUiText, useT, T, useLocale, formatDateTime } from "../../shared/i18n/index";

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
  const locale = useLocale();
  const t = useT();
  return (
    <div className="node-overview">
      <header>
        <div className={`overview-icon ${node.kind}`}>
          {node.kind === "group" ? <FolderPlus aria-hidden="true" size={22} /> : <FileImage aria-hidden="true" size={22} />}
        </div>
        <div>
          <span>{node.kind === "group" ? t("library.overview.kind-group") : t("library.overview.kind-artwork")}</span>
          <h1>{node.title}</h1>
        </div>
      </header>
      {selectedCount > 1 ? (
        <div className="selection-summary"><strong>{selectedCount}</strong><span>{t("library.overview.selected-summary")}</span></div>
      ) : node.kind === "group" ? (
        <dl className="overview-facts">
          <div><dt>{t("library.overview.direct-children")}</dt><dd>{node.children.length}</dd></div>
          <div><dt>{t("library.overview.last-updated")}</dt><dd>{formatDateTime(node.updatedMs, locale)}</dd></div>
        </dl>
      ) : (
        <>
          <dl className="overview-facts">
            <div><dt>{t("library.overview.branch-count")}</dt><dd>{node.artwork?.branchCount ?? 0}</dd></div>
            <div><dt>{t("library.overview.primary-branch")}</dt><dd>{node.artwork?.primaryBranch?.title ?? t("library.overview.not-created")}</dd></div>
            <div><dt>{t("library.overview.location")}</dt><dd>{node.artwork?.location === "external" ? t("library.overview.location-external") : t("library.overview.location-internal")}</dd></div>
          </dl>
          {node.artwork?.location === "external" && (
            <section className="source-file-band">
              <FolderInput aria-hidden="true" size={18} />
              <div>
                <span>{t("library.overview.artwork-folder")}</span>
                <strong>{node.artwork.storageRoot ?? "-"}</strong>
              </div>
            </section>
          )}
          {node.artwork?.location === "external" && (
            <p className="editor-hint">
              {t("library.overview.managed-folder-hint")}</p>
          )}
          {node.artwork?.availability === "offline" && (
            <p className="migration-failed-notice">
              {t("library.overview.folder-offline-hint")}</p>
          )}
          <section className="source-file-band">
            <GitBranch aria-hidden="true" size={18} />
            <div><span>{t("library.overview.work-file")}</span><strong>{node.artwork?.primaryBranch?.sourcePath ?? "-"}</strong></div>
          </section>
          {node.artwork?.migrationFailedReason ? (
            <p className="migration-failed-notice"><T id="library.overview.migration-failed" params={{ reason: translateUiText(node.artwork.migrationFailedReason) }} /></p>
          ) : null}
        </>
      )}
    </div>
  );
}
