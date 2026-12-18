import type { UiText } from "../../shared/i18n/uiText";
import type { ManagedUsageSummary } from "../../shared/storageUsage";

export type LibraryNodeKind = "group" | "artwork";

export interface PrimaryBranch {
  id: string;
  title: string;
  sourcePath: string;
}

export type ArtworkLocation = "internal" | "external";

/**
 * 树加载不打开作品库，只做存在性检查（作品根与作品库），因此这里只有三档；
 * 身份不符与库损坏在打开作品时判定，不在这份摘要里猜测。
 */
export type ArtworkAvailability = "ready" | "offline" | "notMigrated";

export interface ArtworkSummary {
  description: string;
  branchCount: number;
  backupDisableNoticeCount: number;
  primaryBranch: PrimaryBranch | null;
  migrationFailedReason: UiText | null;
  location: ArtworkLocation;
  storageRoot: string | null;
  availability: ArtworkAvailability;
}

export interface LibraryNode {
  id: string;
  parentId: string | null;
  kind: LibraryNodeKind;
  title: string;
  position: number;
  updatedMs: number;
  children: LibraryNode[];
  artwork: ArtworkSummary | null;
}

export interface LibraryTree {
  nodes: LibraryNode[];
  groupCount: number;
  artworkCount: number;
}

export interface LibrarySearchResult {
  id: string;
  kind: LibraryNodeKind;
  title: string;
  breadcrumb: string;
  ancestorIds: string[];
  sourcePath: string | null;
}

export interface LibraryTrashEntry {
  id: string;
  kind: LibraryNodeKind;
  title: string;
  deletedMs: number;
  descendantCount: number;
  artworkCount: number;
  originalParentTitle: string | null;
}

/**
 * 回收站里可勾选“清理数据”的外置作品。
 *
 * 库内作品的文件夹在仓库里，删元数据就一起删；外置作品的文件夹在用户的另一块盘
 * 上，默认只移出库。`hasManagedData` 为假时禁止勾选——没有可清理的受管数据，
 * 允许勾只会得到一次失败。
 */
export interface TrashExternalArtwork extends ManagedUsageSummary {
  artworkId: string;
  title: string;
  /** 所属回收站根：决定这条出现在哪个条目的确认框里。 */
  trashRootId: string;
  storageRoot: string;
  /** 文件夹现在有本应用的受管数据可清理（不要求作品库还在）。 */
  hasManagedData: boolean;
}

export interface CreateArtworkRequest {
  parentId: string | null;
  title: string;
  branchTitle: string;
  sourcePath: string;
}

export interface MoveLibraryNodesRequest {
  ids: string[];
  parentId: string | null;
  index: number;
}
