use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use crate::error::{keys, AppError};
use crate::i18n::UiKey;
use rusqlite::Connection;

/// 受管理文件的所有者类别。用于清理引用复查时标注「谁还在引用这条路径」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ManagedFileOwner {
    HistorySnapshot,
    HistoryNodeDelta,
    HistoryEdgeDelta,
    FinalArtifact,
    CertificationStored,
    CertificationOutput,
    PinBoardDds,
}

impl ManagedFileOwner {
    pub(crate) fn label(self) -> UiKey {
        match self {
            Self::HistorySnapshot => keys::common::label::HISTORY_SNAPSHOT,
            Self::HistoryNodeDelta => keys::common::label::HISTORY_NODE,
            Self::HistoryEdgeDelta => keys::common::label::HISTORY_EDGE,
            Self::FinalArtifact => keys::common::label::FINAL_ARTIFACT,
            Self::CertificationStored => keys::common::label::CERTIFICATION_COPY,
            Self::CertificationOutput => keys::common::label::CERTIFICATION_OUTPUT,
            Self::PinBoardDds => keys::common::label::PIN_BOARD_IMAGE,
        }
    }
}

/// 一条仍被数据库引用的受管理文件。
///
/// `path` 与数据库列完全一致：仓库内文件使用 `/` 分隔的相对路径，认证导出使用
/// 用户选择的绝对路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ManagedFile {
    pub(crate) path: String,
    pub(crate) owner: ManagedFileOwner,
}

/// 扫描时由领域提供的候选文件（绝对路径与报告原因）。
///
/// `logical_path` 由枚举层按作品根补上：作品可能外置，绝对路径不能反推出
/// `artworks/<id>/...` 的逻辑路径。库内作品与 v6 单库留空，调用方按仓库根反推。
#[derive(Debug, Clone)]
pub(crate) struct ScanCandidateFile {
    pub(crate) path: PathBuf,
    pub(crate) logical_path: Option<String>,
    pub(crate) reason: UiKey,
}

/// 列出 `directory` 的直属普通文件，把 `accept` 认可的文件记为扫描候选。
///
/// 目录不存在按空处理；非 UTF-8 文件名跳过；子目录不递归；`DirEntry::file_type`
/// 不跟随符号链接，指向文件的链接不会被当成普通文件。
pub(crate) fn collect_candidate_files(
    directory: &Path,
    reason: UiKey,
    accept: impl Fn(&str) -> bool,
    files: &mut Vec<ScanCandidateFile>,
) -> Result<(), AppError> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(
                AppError::io(keys::errors::contracts::reference::COLLECT_CANDIDATE_FILES)
                    .with_param("path", directory.display())
                    .with_param("error", error),
            )
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| {
            AppError::io(keys::errors::contracts::reference::collect_candidate_files::READ_FOLDER_ENTRY_FAILED)
                .with_param("error", error)
        })?;
        let is_file = entry
            .file_type()
            .map_err(|error| {
                AppError::io(keys::errors::contracts::reference::collect_candidate_files::READ_FOLDER_ENTRY_TYPE_FAILED)
                    .with_param("error", error)
            })?
            .is_file();
        if !is_file {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !accept(name) {
            continue;
        }
        files.push(ScanCandidateFile {
            path: entry.path(),
            logical_path: None,
            reason,
        });
    }
    Ok(())
}

/// 一条仍被记录指向、但当前存储模型已经不需要的受管理文件。
///
/// 与 [`ManagedFile`] 相反：它**不进**引用清单（因此可以被清理），扫描时用领域
/// 自己的话说明为什么多余，而不是笼统报成「未被引用」。典型例子是父节点已经持有
/// 检查点 snapshot 之后残留的子边反向增量——物化从父节点自己的 snapshot 起步，
/// 这条增量永远不会被读取，取消检查点时会按需重建。
#[derive(Debug, Clone)]
pub(crate) struct RedundantFile {
    pub(crate) path: String,
    pub(crate) reason: UiKey,
}

/// 一个领域对受管理文件清单与文件布局的公开视图。
///
/// `collect_targets` 用于 anti-join 与孤儿判定；`scan_candidates` 供未引用文件
/// 扫描复用领域自己的命名与目录布局。新增文件类别时以新方法扩展，不改动已有签名。
pub(crate) trait ReferenceInventory: Send + Sync {
    fn collect_targets(&self, connection: &Connection) -> Result<Vec<ManagedFile>, AppError>;

    fn scan_candidates(
        &self,
        _artwork_directory: &Path,
        _files: &mut Vec<ScanCandidateFile>,
    ) -> Result<(), AppError> {
        Ok(())
    }

    /// 领域内**已经多余**的受管理文件：记录还在，但当前存储模型不会再读它。
    ///
    /// 这些路径不得同时出现在 [`Self::collect_targets`] 里，否则清理前的引用复查
    /// 会把它们保留下来；扫描据此给出比「未被引用」更准确的原因。
    fn redundant_targets(&self, _connection: &Connection) -> Result<Vec<RedundantFile>, AppError> {
        Ok(Vec::new())
    }

    /// 即将删除的路径在领域记录里失去意义时，清掉指向它的那条记录。
    ///
    /// 实现必须自带「这条记录确实多余」的判定（例如父节点仍持有检查点 snapshot），
    /// **不得**仅因为调用方传入路径就清除一条仍在使用的引用：清理只负责删除文件，
    /// 记录是否还有读者由领域决定。默认实现不做任何事。
    fn forget_deleted(&self, _connection: &Connection, _paths: &[String]) -> Result<(), AppError> {
        Ok(())
    }
}

/// 应用层注册的实现列表。cleanup 只依赖这一层，不依赖任何具体领域。
pub(crate) struct ReferenceInventories {
    inventories: Vec<Box<dyn ReferenceInventory>>,
}

impl ReferenceInventories {
    pub(crate) fn new(inventories: Vec<Box<dyn ReferenceInventory>>) -> Self {
        Self { inventories }
    }

    /// 汇总全部引用目标，并按路径去重。同一路径被多个所有者引用时保留首次出现者。
    pub(crate) fn collect_targets(
        &self,
        connection: &Connection,
    ) -> Result<Vec<ManagedFile>, AppError> {
        let mut targets = HashMap::new();
        for inventory in &self.inventories {
            for target in inventory.collect_targets(connection)? {
                targets.entry(target.path.clone()).or_insert(target);
            }
        }
        Ok(targets.into_values().collect())
    }

    pub(crate) fn collect_paths(
        &self,
        connection: &Connection,
    ) -> Result<HashMap<String, ManagedFileOwner>, AppError> {
        Ok(self
            .collect_targets(connection)?
            .into_iter()
            .map(|target| (target.path, target.owner))
            .collect())
    }

    pub(crate) fn scan_candidates(
        &self,
        artwork_directory: &Path,
        files: &mut Vec<ScanCandidateFile>,
    ) -> Result<(), AppError> {
        for inventory in &self.inventories {
            inventory.scan_candidates(artwork_directory, files)?;
        }
        Ok(())
    }

    /// 汇总各领域的「仍被记录指向但已多余」路径，同一路径保留首次出现的原因。
    pub(crate) fn collect_redundant(
        &self,
        connection: &Connection,
    ) -> Result<HashMap<String, UiKey>, AppError> {
        let mut redundant = HashMap::new();
        for inventory in &self.inventories {
            for file in inventory.redundant_targets(connection)? {
                redundant.entry(file.path).or_insert(file.reason);
            }
        }
        Ok(redundant)
    }

    /// 通知各领域：这些路径即将被删除，指向它们的多余记录应当清掉。
    pub(crate) fn forget_deleted(
        &self,
        connection: &Connection,
        paths: &[String],
    ) -> Result<(), AppError> {
        for inventory in &self.inventories {
            inventory.forget_deleted(connection, paths)?;
        }
        Ok(())
    }
}

static INSTALLED: OnceLock<ReferenceInventories> = OnceLock::new();

/// 应用启动时注册默认实现。重复调用只保留第一次注册。
pub(crate) fn install_reference_inventories(inventories: ReferenceInventories) {
    let _ = INSTALLED.set(inventories);
}

/// 取当前进程的引用清单。
///
/// 生产路径由 `AppState` 在应用/无头运行时构造时注册；单元测试没有应用装配，
/// 因此测试构建允许惰性注册默认实现。
pub(crate) fn reference_inventories() -> &'static ReferenceInventories {
    #[cfg(test)]
    {
        INSTALLED.get_or_init(crate::app::contracts::default_reference_inventories)
    }
    #[cfg(not(test))]
    {
        INSTALLED
            .get()
            .expect("reference inventories must be installed before repository cleanup")
    }
}
