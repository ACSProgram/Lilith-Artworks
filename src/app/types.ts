import type { PinBoardTextureCacheLevel } from "../modules/pin-board/types";
import type { LocalePreference, UiLocale, UiText } from "../shared/i18n/index";
import type { ManagedUsageSummary } from "../shared/storageUsage";

export type Theme = "system" | "light" | "dark";
/** 界面语言偏好；与 `LocalePreference` 同形，`system` 的解析结果由后端下发。 */
export type Language = LocalePreference;
export type ContentDensity = "comfortable" | "compact";
export type BackupCheckMode = "quick" | "full";
/** 仓库级并发档位；只调资源用量，不改数据格式与校验口径。 */
export type ConcurrencyLevel = "low" | "medium" | "high";

export interface PinBoardSettings {
  textureCacheLevel: PinBoardTextureCacheLevel;
  arrangementGapRatio: number;
  autosave: boolean;
  saveOnExit: boolean;
  lockShortcut: string;
  fullscreenShortcut: string;
}

export interface WindowSettings {
  x: number | null;
  y: number | null;
  width: number;
  height: number;
  maximized: boolean;
}

export interface ContentSettings {
  density: ContentDensity;
}

export interface AppSettings {
  version: number;
  /** 设置文件自己的单调计数；保存时作为 CAS 的期望值。 */
  revision: number;
  repositoryPath: string;
  theme: Theme;
  /** 界面语言：`system` 时由后端结合系统语言解析成 `resolvedLocale`。 */
  language: Language;
  closeToTray: boolean;
  pauseAutomaticBackups: boolean;
  /** 空闲完整性检查；默认关闭，仅窗口隐藏或最小化时逐批运行。 */
  idleIntegrityCheckEnabled: boolean;
  /** 仓库级并发档位；与素材板纹理缓存等级是两个独立维度。 */
  concurrencyLevel: ConcurrencyLevel;
  automaticBackupCheckMode: BackupCheckMode;
  /** 新节点是否使用 ChunkFile v2；旧 v1 节点始终可读。 */
  chunkFileFormatV2: boolean;
  window: WindowSettings;
  content: ContentSettings;
  pinBoard: PinBoardSettings;
}

export interface SettingsSnapshot {
  settings: AppSettings;
  /** 后端解析后的实际界面语言；前端与托盘共用，前端不自行解析 `system`。 */
  resolvedLocale: UiLocale;
  settingsPath: string;
  logDirectory: string;
  warning: UiText | null;
  automaticBackupFileCount: number | null;
  /** 与空闲完整性检查同口径的待校验历史节点数。 */
  idleIntegrityPendingCount: number | null;
}

export interface RepositoryStatus {
  configured: boolean;
  ready: boolean;
  rootPath: string;
  databasePath: string;
  error: UiText | null;
}

/** 开始界面路由状态；与后端 `StartupStatus` 一一对应。 */
export type StartupStatus =
  | "noAddress"
  | "missing"
  | "notDirectory"
  | "emptyDirectory"
  | "nonRepositoryDirectory"
  | "unreadable"
  | "oldVersion"
  | "ready"
  | "tooNew"
  | "repositoryBusy"
  | "maintenanceBusy"
  | "maintenanceStale"
  | "pendingUpgrade";

export type UpgradePhase =
  | "building"
  | "awaitingDecision"
  | "readyToCommit"
  | "commitStarted"
  | "committed";

export type UpgradeAuthorization = "auto" | "user";

export type UpgradeStatus =
  | "status"
  | "committed"
  | "committedWithFailures"
  | "decisionRequired"
  | "rolledBack"
  | "nothingToRollBack"
  | "alreadyUpgraded";

export interface UpgradeFailure {
  artworkId: string;
  reason: string;
}

export interface PendingUpgrade {
  batchId: string;
  phase: UpgradePhase;
  sourceVersion: number;
  migrated: string[];
  failed: UpgradeFailure[];
  authorization: UpgradeAuthorization | null;
  stagingPath: string;
  committed: boolean;
}

export interface UpgradeReport {
  status: UpgradeStatus;
  batchId?: string | null;
  sourceVersion: number;
  targetVersion: number;
  migrated: string[];
  failed: UpgradeFailure[];
  authorization?: UpgradeAuthorization | null;
  oldRootKept: boolean;
  selfCheck?: UpgradeSelfCheck | null;
  pending?: PendingUpgrade | null;
  notes: UiText[];
}

export interface UpgradeSelfCheck {
  passed: boolean;
  error?: UiText | null;
}

export interface StartupMaintenanceInfo {
  pid: number;
  role: string;
  batchId: string;
  startedMs: number;
  expired: boolean;
}

export interface StartupState {
  status: StartupStatus;
  path: string;
  version?: number | null;
  targetVersion: number;
  error?: UiText | null;
  maintenance?: StartupMaintenanceInfo | null;
  upgrade?: UpgradeReport | null;
  oldRootKept: boolean;
}

export interface StartupSelfCheck {
  passed: boolean;
  error?: UiText | null;
  oldRootKept: boolean;
}

/** 仓库完整性检查与整仓备份报告共有的计数。 */
export interface RepositoryIntegrityCounts {
  historyNodes: number;
  finalArtifacts: number;
  certificationRecords: number;
}

export interface RepositoryScrubReport extends RepositoryIntegrityCounts {
  /** 检查的画板位图记录数；文字条目没有实体文件，不计入。 */
  pinBoardBitmaps: number;
  /** 记录存在但 DDS 缺失。 */
  pinBoardMissingDds: number;
  /** DDS 存在但校验失败（路径归属、头、尺寸、长度或解码）。 */
  pinBoardCorruptDds: number;
  /** 磁盘上存在但无记录的孤儿 DDS。 */
  pinBoardOrphanDds: number;
}

export interface RepositoryBackupReport extends RepositoryIntegrityCounts {
  backupPath: string;
  repositoryPath: string;
  fileCount: number;
  totalBytes: number;
  /** 本次包含的外置作品数。 */
  externalIncludedArtworks: number;
  /** 未包含的外置作品数（未勾选或离线不可达），备份清单里逐个指认。 */
  externalExcludedArtworks: number;
  /** 外置作品受管条目字节数，已计入 totalBytes。 */
  externalBytes: number;
  /** 本次备份启动前回收的残留灾备暂存目录数量。 */
  reclaimedStagingDirectories: number;
  /** 未能回收的残留暂存目录数量；不为零也不阻断本次备份。 */
  failedStagingDirectories: number;
}

/** 持久化的最近一次整仓备份结果；重启后由设置页读取。 */
export interface RepositoryBackupRun extends RepositoryIntegrityCounts {
  backupPath: string;
  repositoryPath: string;
  fileCount: number;
  totalBytes: number;
  createdMs: number;
}

export interface BackupDisableNoticeTarget {
  artworkId: string;
  branchId: string;
}

export type StorageCategoryKind =
  | "snapshot"
  | "delta"
  | "finalArtifact"
  | "certification"
  | "boardDds"
  | "other";

export interface StorageRatio {
  logicalBytes: number;
  storedBytes: number;
  ratio: number | null;
}

export interface StorageCategory {
  kind: StorageCategoryKind;
  bytes: number;
  fileCount: number;
}

export interface StorageCompression {
  snapshot: StorageRatio;
  delta: StorageRatio;
}

export interface StorageNode {
  id: string;
  title: string;
  createdMs: number;
  isCheckpoint: boolean;
  hasSnapshot: boolean;
  logicalSize: number;
  /** snapshot 行是快照文件大小；其余行是重建该节点需要读取的字节数。 */
  chunkFileSize: number;
  chunkCount: number;
  compressionRatio: number | null;
  snapshotPath: string | null;
  deltaPath: string | null;
}

export interface StorageArtifact {
  id: string;
  sourcePath: string;
  byteSize: number;
  createdMs: number;
}

export interface StorageCertification {
  id: string;
  title: string;
  outputPath: string;
  storedPath: string;
  outputBytes: number;
  createdMs: number;
}

export interface StorageBranch {
  branchId: string;
  title: string;
  snapshotBytes: number;
  deltaBytes: number;
  finalArtifactBytes: number;
  certificationBytes: number;
  recordedBytes: number;
  finalArtifact: StorageArtifact | null;
  certificationRecords: StorageCertification[];
  nodes: StorageNode[];
}

export interface StorageBoard {
  boardId: number;
  name: string;
  trashed: boolean;
  imageCount: number;
}

export type StorageArtworkLocation = "internal" | "external";

export interface StorageArtwork {
  artworkId: string;
  title: string;
  groupPath: string[];
  trashed: boolean;
  /** 位置是持久事实；空间页按它把作品分到库内与外置两栏。 */
  location: StorageArtworkLocation;
  storageRoot: string | null;
  /** 外置作品的文件夹现在能不能读到；库内作品恒为真。 */
  reachable: boolean;
  snapshotBytes: number;
  deltaBytes: number;
  finalArtifactBytes: number;
  certificationBytes: number;
  recordedBytes: number;
  nodeCount: number;
  branchCount: number;
  branches: StorageBranch[];
  boards: StorageBoard[];
}

export interface StorageUnassigned {
  kind: StorageCategoryKind;
  bytes: number;
  count: number;
}

export interface RepositoryStorageOverview {
  calculatedAtMs: number;
  /** 库内作品的记录口径合计；库外单独一项，两栏各自自洽。 */
  internalRecordedBytes: number;
  externalRecordedBytes: number;
  categories: StorageCategory[];
  externalCategories: StorageCategory[];
  compression: StorageCompression;
  artworks: StorageArtwork[];
  unassigned: StorageUnassigned[];
  unavailableArtworks: string[];
}

export interface StorageOtherBreakdown {
  sqliteBytes: number;
  tempBytes: number;
  unrecognizedBytes: number;
  upgradeResidueBytes: number;
  sqliteFiles: number;
  tempFiles: number;
  unrecognizedFiles: number;
  upgradeResidueFiles: number;
}

export interface StorageArtworkDiskBytes {
  artworkId: string;
  bytes: number;
}

export interface StorageBoardDiskBytes {
  boardId: number;
  bytes: number;
}

export interface StorageMissingFile {
  kind: StorageCategoryKind;
  count: number;
}

export interface RepositoryStorageDiskScan {
  scannedAtMs: number;
  fileCount: number;
  totalBytes: number;
  categories: StorageCategory[];
  otherBreakdown: StorageOtherBreakdown;
  artworkBytes: StorageArtworkDiskBytes[];
  ddsByBoard: StorageBoardDiskBytes[];
  missingFiles: StorageMissingFile[];
  /** 外置作品不纳入磁盘口径：载荷不在仓库目录里。 */
  externalArtworks: string[];
  /** 作品库不可读而跳过的作品。 */
  unavailableArtworks: string[];
}

/** 外置作品的按需占用：只统计受管条目，离线作品只回报不可用的原因。 */
export interface ExternalArtworkStorage extends ManagedUsageSummary {
  artworkId: string;
  title: string;
  storageRoot: string;
  /** 不能纳入备份、也没有占用统计的原因；`null` 表示作品根与作品库都在。 */
  unavailableReason: UiText | null;
}

/** 外置作品管理页的状态。树里只分“就绪/离线”，管理页真开作品库后还能区分身份与损坏。 */
export type ExternalArtworkState =
  | "ready"
  | "offline"
  | "foreignDatabase"
  | "corrupt"
  /** 打不开但拿不到结论（例如另一个进程正占着作品库）；与“损坏”分开，没有结论时不说坏。 */
  | "unavailable"
  | "versionMismatch"
  | "notMigrated";

export interface ExternalArtworkDetail extends ManagedUsageSummary {
  artworkId: string;
  title: string;
  storageRoot: string;
  trashed: boolean;
  state: ExternalArtworkState;
  detail: UiText | null;
  schemaVersion: number | null;
}

export interface RelocatedArtwork {
  artworkId: string;
  title: string;
  from: string;
  to: string;
}

export interface RelocationFailure {
  artworkId: string;
  title: string;
  reason: string;
}

export interface UnreadableCandidate {
  path: string;
  reason: string;
}

export interface ExternalRelocationReport {
  directory: string;
  candidateCount: number;
  relocated: RelocatedArtwork[];
  failed: RelocationFailure[];
  unmatchedCandidates: string[];
  unreadableCandidates: UnreadableCandidate[];
}

export interface ExternalMoveReport {
  artworkId: string;
  title: string;
  from: string;
  to: string;
  files: number;
  bytes: number;
  cleanupPending: boolean;
  cleanupError: UiText | null;
}
