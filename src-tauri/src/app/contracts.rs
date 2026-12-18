use std::path::Path;

use crate::error::{keys, AppError};
use crate::i18n::UiKey;
use crate::{
    authenticity, backup,
    cancel::CancelToken,
    contracts::{BackupIntegrityReport, ReferenceInventories, RepositoryIntegrityProvider},
    history, library, pin_board,
};

/// 生产装配：把三个领域的引用清单注册到中立契约层。
pub(crate) fn default_reference_inventories() -> ReferenceInventories {
    ReferenceInventories::new(vec![
        Box::new(history::HistoryReferenceInventory),
        Box::new(authenticity::ArtifactReferenceInventory),
        Box::new(pin_board::PinBoardReferenceInventory),
    ])
}

pub(crate) fn install_default_reference_inventories() {
    crate::contracts::install_reference_inventories(default_reference_inventories());
}

/// 灾备副本的完整性校验实现：打开副本（迁移 + 完整性 + 语义）、校验历史链，
/// 再校验最终成品、认证副本与 C2PA 声明。它属于应用层编排，灾备核心只消费结果。
pub(crate) struct RepositoryScrubProvider;

impl RepositoryIntegrityProvider for RepositoryScrubProvider {
    fn verify_repository(
        &self,
        root: &Path,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(UiKey, u64, u64),
    ) -> Result<BackupIntegrityReport, AppError> {
        if crate::storage::is_split_repository(root)? {
            crate::library::validate_v7_repository(root)?;
        } else {
            library::open_existing(root)?;
        }
        // 只校验副本里实际存在的作品：外置作品的数据不在副本中，盘是否连接
        // 不能让整次备份失败（清单层面的“未包含”由批 12 的 v3 清单承担）。
        let history_nodes = backup::scrub_history_in_repository(root, cancel, |current, total| {
            progress(keys::progress::verify::HISTORY_CHAIN, current, total)
        })?;
        let (final_artifacts, certification_records) =
            authenticity::scrub_controlled_files_in_repository(
                root,
                || cancel.is_cancelled(),
                |current, total| progress(keys::progress::verify::PUBLISHED_FILES, current, total),
            )?;
        Ok(BackupIntegrityReport {
            history_nodes,
            final_artifacts,
            certification_records,
        })
    }
}
