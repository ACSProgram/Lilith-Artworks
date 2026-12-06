import { invokeCommand } from "../shared/tauri";
import type { BackupRuntimeStatus } from "../shared/backupRuntime";
import type { DiagnosticsStatus } from "../shared/diagnostics";
import type {
  CleanupReport,
  PendingCleanupEntry,
  UnreferencedScanCandidate,
} from "../shared/fileCleanup";
import type {
  AppSettings,
  BackupDisableNoticeTarget,
  RepositoryBackupReport,
  RepositoryBackupRun,
  RepositoryScrubReport,
  RepositoryStatus,
  ExternalArtworkStorage,
  ExternalArtworkDetail,
  ExternalRelocationReport,
  ExternalMoveReport,
  RelocatedArtwork,
  RepositoryStorageDiskScan,
  RepositoryStorageOverview,
  SettingsSnapshot,
  StartupSelfCheck,
  StartupState,
  UpgradeReport,
} from "./types";

export const appApi = {
  confirmShutdown: () => invokeCommand<void>("confirm_app_shutdown"),
  getSettings: () => invokeCommand<SettingsSnapshot>("get_app_settings"),
  saveSettings: (settings: AppSettings, allowCreate: boolean) =>
    invokeCommand<SettingsSnapshot>("save_app_settings", { settings, allowCreate }),
  getRepositoryStatus: () => invokeCommand<RepositoryStatus>("get_repository_status"),
  getStartupState: () => invokeCommand<StartupState>("get_startup_state"),
  probeStartupPath: (path: string) =>
    invokeCommand<StartupState>("probe_startup_path", { path }),
  createStartupRepository: (path: string) =>
    invokeCommand<StartupState>("create_startup_repository", { path }),
  adoptStartupRepository: (path: string) =>
    invokeCommand<StartupState>("adopt_startup_repository", { path }),
  runStartupUpgrade: (
    path: string,
    action: "build" | "rollback" | "continue",
    deleteOldVersion: boolean,
    takeOverExpiredLease: boolean,
  ) =>
    invokeCommand<UpgradeReport>("run_startup_upgrade", {
      path,
      action,
      deleteOldVersion,
      takeOverExpiredLease,
    }),
  runStartupSelfCheck: () =>
    invokeCommand<StartupSelfCheck>("run_startup_self_check"),
  clearStaleStartupMaintenance: (path: string) =>
    invokeCommand<StartupState>("clear_stale_startup_maintenance", { path }),
  createStartupBackup: (path: string, destinationParent: string) =>
    invokeCommand<RepositoryBackupReport>("create_startup_backup", {
      path,
      destinationParent,
    }),
  quitApplication: () => invokeCommand<void>("quit_application"),
  openLogDirectory: () => invokeCommand<void>("open_log_directory"),
  getDiagnosticsStatus: () => invokeCommand<DiagnosticsStatus>("get_diagnostics_status"),
  setDiagnosticsEnabled: (enabled: boolean) =>
    invokeCommand<DiagnosticsStatus>("set_diagnostics_enabled", { enabled }),
  openLegalDirectory: () => invokeCommand<void>("open_legal_directory"),
  openSettingsDirectory: () => invokeCommand<void>("open_settings_directory"),
  revealPathInFolder: (path: string) =>
    invokeCommand<void>("reveal_path_in_folder", { path }),
  listPendingFileCleanup: () =>
    invokeCommand<PendingCleanupEntry[]>("list_pending_file_cleanup"),
  retryFileCleanup: (ids: string[]) =>
    invokeCommand<CleanupReport>("retry_pending_file_cleanup", { ids }),
  scanRepositoryUnreferenced: () =>
    invokeCommand<UnreferencedScanCandidate[]>("scan_repository_unreferenced"),
  cleanupRepositoryUnreferenced: (paths: string[]) =>
    invokeCommand<CleanupReport>("cleanup_repository_unreferenced", { paths }),
  getRepositoryStorageOverview: (force = false) =>
    invokeCommand<RepositoryStorageOverview>("get_repository_storage_overview", {
      force,
    }),
  scanRepositoryStorageDisk: () =>
    invokeCommand<RepositoryStorageDiskScan>("scan_repository_storage_disk"),
  scanExternalArtworkStorage: () =>
    invokeCommand<ExternalArtworkStorage[]>("scan_external_artwork_storage"),
  acknowledgeBackupDisableNotices: (artworkIds: string[]) =>
    invokeCommand<void>("acknowledge_backup_disable_notices", { artworkIds }),
  getBackupDisableNoticeTarget: () =>
    invokeCommand<BackupDisableNoticeTarget | null>("get_backup_disable_notice_target"),
  scrubRepositoryIntegrity: () =>
    invokeCommand<RepositoryScrubReport>("scrub_repository_integrity"),
  createRepositoryBackup: (destinationParent: string, externalArtworkIds: string[] | null) =>
    invokeCommand<RepositoryBackupReport>("create_repository_backup", {
      destinationParent,
      externalArtworkIds,
    }),
  listExternalArtworks: () =>
    invokeCommand<ExternalArtworkDetail[]>("list_external_artworks"),
  relocateExternalArtwork: (artworkId: string, directory: string) =>
    invokeCommand<RelocatedArtwork>("relocate_external_artwork", { artworkId, directory }),
  relocateExternalArtworksInDirectory: (directory: string) =>
    invokeCommand<ExternalRelocationReport>("relocate_external_artworks_in_directory", { directory }),
  moveExternalArtworkToInternal: (artworkId: string) =>
    invokeCommand<ExternalMoveReport>("move_external_artwork_to_internal", { artworkId }),
  getLastRepositoryBackupRun: () =>
    invokeCommand<RepositoryBackupRun | null>("get_last_repository_backup_run"),
  getBackupRuntimeStatus: () =>
    invokeCommand<BackupRuntimeStatus>("get_backup_runtime_status"),
  cancelBackupOperation: (operationId?: string | null) =>
    invokeCommand<boolean>("cancel_backup_operation", { operationId: operationId ?? null }),
  setForegroundArtwork: (artworkId: string | null) =>
    invokeCommand<void>("set_foreground_artwork", { artworkId }),
};
