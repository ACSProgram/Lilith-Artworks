import { useCallback } from "react";
import { appApi } from "./api";
import type { Notify, SettingsOperation } from "./useSettingsOperationRunner";
import { t } from "../shared/i18n/index";

export interface RepositoryIntegrityMaintenance {
  scrubRepository: () => Promise<void>;
}

/** 完整性页：仓库完整性扫描与画板 DDS 结果提示。 */
export function useRepositoryIntegrityMaintenance(
  notify: Notify,
  runSettingsOperation: (operation: SettingsOperation, action: () => Promise<void>) => Promise<void>,
): RepositoryIntegrityMaintenance {
  const scrubRepository = useCallback(() => runSettingsOperation(
    "repository-scrub",
    async () => {
      const report = await appApi.scrubRepositoryIntegrity();
      const pinBoardIssues =
        report.pinBoardMissingDds + report.pinBoardCorruptDds + report.pinBoardOrphanDds;
      notify(
        pinBoardIssues > 0
          ? t("app.integrity-maint.pin-board-issues", { missing: report.pinBoardMissingDds, corrupt: report.pinBoardCorruptDds, orphan: report.pinBoardOrphanDds, total: report.pinBoardBitmaps })
          : t("app.integrity-maint.passed", { nodes: report.historyNodes, finalArtifacts: report.finalArtifacts, certifications: report.certificationRecords, bitmaps: report.pinBoardBitmaps }),
        pinBoardIssues > 0 ? "warning" : "success",
      );
    },
  ), [notify, runSettingsOperation]);

  return { scrubRepository };
}
