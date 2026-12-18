//! 仓储空间只读概览。
//!
//! 本模块只回答问题「仓库里有什么、占了多少、压缩效果如何」：
//! - [`overview`] 从 SQLite 的既有大小列聚合数据库记录口径；
//! - [`scan_disk`] 遍历仓库目录，按同一批路径归属得到磁盘实际口径。
//!
//! 两套口径**不静默合并**：非 snapshot 节点的 `chunk_file_size` 是重建读取量，
//! 不进入存储总量；认证输出按 `output_bytes` 与路径去重后只算一次；磁盘扫描只
//! 统计仓库目录本身，认证外部首次导出路径不计入。DDS 分类只看条目是否存在实体
//! 文件（`file_path` 非空），位置按 `pin_board_bitmaps.file_path` 定位。

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Mutex,
    time::UNIX_EPOCH,
};

#[cfg(test)]
use std::cell::Cell;

use rusqlite::Connection;
use serde::Serialize;

use crate::error::AppError;
use crate::i18n::UiText;
use crate::storage;

mod disk;

pub(crate) use disk::scan_disk;

// 仅测试使用的查询计数：`overview_from_connection` 只允许固定条数的批量查询，
// 不允许按作品或节点逐条回查。生产构建里 `note_query` 是空函数，成本为零。
#[cfg(test)]
thread_local! {
    static QUERY_COUNT: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
fn note_query() {
    QUERY_COUNT.with(|count| count.set(count.get() + 1));
}

#[cfg(not(test))]
fn note_query() {}

#[cfg(test)]
fn reset_query_count() {
    QUERY_COUNT.with(|count| count.set(0));
}

#[cfg(test)]
fn query_count() -> usize {
    QUERY_COUNT.with(|count| count.get())
}

/// 一个文件的版本戳：大小与修改时间（纳秒）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    bytes: u64,
    modified_nanos: i128,
}

impl FileStamp {
    fn read(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        let modified = metadata.modified().ok()?;
        Some(Self {
            bytes: metadata.len(),
            modified_nanos: modified.duration_since(UNIX_EPOCH).ok()?.as_nanos() as i128,
        })
    }
}

/// 一个数据库文件的版本戳：主库与 `-wal` 各一枚。
///
/// 不用「脏代次」计数：写入口散在命令、领域仓储与画板等多个地方，漏接一个就会
/// 让页面长期显示旧数字。文件戳是唯一不需要维护的失效条件——任何一次提交都会
/// 先写 WAL、关闭时回写主库，至少改变其中一个文件的大小或修改时间。
#[derive(Debug, Clone, PartialEq, Eq)]
struct DatabaseStamp {
    main_path: PathBuf,
    wal_path: PathBuf,
    main: Option<FileStamp>,
    wal: Option<FileStamp>,
}

impl DatabaseStamp {
    fn capture(path: &Path) -> Self {
        let mut wal_path = path.as_os_str().to_os_string();
        wal_path.push("-wal");
        let wal_path = PathBuf::from(wal_path);
        Self {
            main: FileStamp::read(path),
            wal: FileStamp::read(&wal_path),
            main_path: path.to_path_buf(),
            wal_path,
        }
    }

    /// 两个文件都还是记下时的样子。文件消失（外置盘拔掉）同样算变化。
    fn unchanged(&self) -> bool {
        FileStamp::read(&self.main_path) == self.main && FileStamp::read(&self.wal_path) == self.wal
    }
}

/// 记录口径的进程内缓存。空间页是低频访问，按仓库根保留少量条目；切换仓库再
/// 回来时若文件戳未变，仍可直接复用。
struct OverviewCache {
    stamps: Vec<DatabaseStamp>,
    overview: RepositoryStorageOverview,
}

static OVERVIEW_CACHE: Mutex<Vec<(PathBuf, OverviewCache)>> = Mutex::new(Vec::new());

/// 缓存保留的仓库数。超过就整表清空：条目少、重建便宜，不必做淘汰策略。
const OVERVIEW_CACHE_LIMIT: usize = 8;

fn cached_overview(root: &Path) -> Option<RepositoryStorageOverview> {
    let cache = OVERVIEW_CACHE.lock().ok()?;
    let entry = cache
        .iter()
        .find(|(key, _)| key == root)
        .map(|(_, entry)| entry)?;
    if !entry.stamps.iter().all(DatabaseStamp::unchanged) {
        return None;
    }
    Some(entry.overview.clone())
}

/// 记下这次快照与**读取之前**采集的文件戳。
///
/// 戳必须在读取前采集：若建快照期间有写入落库，读到的可能是旧或新内容，但记下的
/// 戳仍是写入前的版本；下一次调用 stat 时自然对不上，宁可重算一次，也不把缺了新
/// 写入的快照当成最新缓存。
fn remember_overview(
    root: &Path,
    stamps: Vec<DatabaseStamp>,
    overview: &RepositoryStorageOverview,
) {
    let Ok(mut cache) = OVERVIEW_CACHE.lock() else {
        return;
    };
    let entry = OverviewCache {
        stamps,
        overview: overview.clone(),
    };
    if let Some(slot) = cache.iter_mut().find(|(key, _)| key == root) {
        slot.1 = entry;
        return;
    }
    if cache.len() >= OVERVIEW_CACHE_LIMIT {
        cache.clear();
    }
    cache.push((root.to_path_buf(), entry));
}

#[cfg(test)]
fn reset_overview_cache() {
    if let Ok(mut cache) = OVERVIEW_CACHE.lock() {
        cache.clear();
    }
}

/// 仓储空间的分类口径。序列化为 camelCase，与前端 `StorageCategoryKind` 一一对应；
/// 变体顺序同时决定分类列表与「缺失文件」列表的稳定排序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StorageKind {
    Snapshot,
    Delta,
    FinalArtifact,
    Certification,
    BoardDds,
    Other,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageRatio {
    pub(crate) logical_bytes: u64,
    pub(crate) stored_bytes: u64,
    /// 逻辑大小 / 存储大小；没有存储字节时为 `None`。
    pub(crate) ratio: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageCategory {
    pub(crate) kind: StorageKind,
    pub(crate) bytes: u64,
    pub(crate) file_count: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageCompression {
    pub(crate) snapshot: StorageRatio,
    pub(crate) delta: StorageRatio,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageNode {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) created_ms: i64,
    pub(crate) is_checkpoint: bool,
    pub(crate) has_snapshot: bool,
    pub(crate) logical_size: u64,
    /// snapshot 行是快照文件大小；其余行是重建该节点需要读取的字节数。
    pub(crate) chunk_file_size: u64,
    pub(crate) chunk_count: u64,
    pub(crate) compression_ratio: Option<f64>,
    pub(crate) snapshot_path: Option<String>,
    pub(crate) delta_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageArtifact {
    pub(crate) id: String,
    pub(crate) source_path: String,
    pub(crate) byte_size: u64,
    pub(crate) created_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageCertification {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) output_path: String,
    pub(crate) stored_path: String,
    pub(crate) output_bytes: u64,
    pub(crate) created_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageBranch {
    pub(crate) branch_id: String,
    pub(crate) title: String,
    pub(crate) snapshot_bytes: u64,
    pub(crate) delta_bytes: u64,
    pub(crate) final_artifact_bytes: u64,
    pub(crate) certification_bytes: u64,
    pub(crate) recorded_bytes: u64,
    pub(crate) final_artifact: Option<StorageArtifact>,
    pub(crate) certification_records: Vec<StorageCertification>,
    pub(crate) nodes: Vec<StorageNode>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageBoard {
    pub(crate) board_id: i64,
    pub(crate) name: String,
    pub(crate) trashed: bool,
    pub(crate) image_count: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageArtwork {
    pub(crate) artwork_id: String,
    pub(crate) title: String,
    pub(crate) group_path: Vec<String>,
    pub(crate) trashed: bool,
    /// 位置是持久事实：库内作品在仓库目录里，外置作品在另一块盘上。空间页按它分栏。
    pub(crate) location: ArtworkLocation,
    /// 外置作品的根路径；库内作品为 `None`。
    pub(crate) storage_root: Option<String>,
    /// 外置作品的文件夹现在能不能读到。库内作品恒为真（不可用时另行列入
    /// `unavailable_artworks`）。磁盘口径不遍历外置作品，可达性代替它。
    pub(crate) reachable: bool,
    pub(crate) snapshot_bytes: u64,
    pub(crate) delta_bytes: u64,
    pub(crate) final_artifact_bytes: u64,
    pub(crate) certification_bytes: u64,
    pub(crate) recorded_bytes: u64,
    pub(crate) node_count: u64,
    pub(crate) branch_count: u64,
    pub(crate) branches: Vec<StorageBranch>,
    pub(crate) boards: Vec<StorageBoard>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ArtworkLocation {
    Internal,
    External,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageUnassigned {
    pub(crate) kind: StorageKind,
    pub(crate) bytes: u64,
    pub(crate) count: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RepositoryStorageOverview {
    pub(crate) calculated_at_ms: i64,
    /// 库内作品的记录口径合计。库外作品的记录在 `external_recorded_bytes`，
    /// 两栏各自合计与分类自洽，页面不把两者加在一起显示。
    pub(crate) internal_recorded_bytes: u64,
    pub(crate) external_recorded_bytes: u64,
    pub(crate) categories: Vec<StorageCategory>,
    pub(crate) external_categories: Vec<StorageCategory>,
    pub(crate) compression: StorageCompression,
    pub(crate) artworks: Vec<StorageArtwork>,
    pub(crate) unassigned: Vec<StorageUnassigned>,
    /// v7 拆库后，作品库不可用而无法统计的作品 ID。单个作品库损坏不拖垮整页。
    pub(crate) unavailable_artworks: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageOtherBreakdown {
    pub(crate) sqlite_bytes: u64,
    pub(crate) temp_bytes: u64,
    pub(crate) unrecognized_bytes: u64,
    /// `.upgrade/` 下的升级暂存与自检窗口残留；单独列出，不混进用户文件。
    pub(crate) upgrade_residue_bytes: u64,
    pub(crate) sqlite_files: u64,
    pub(crate) temp_files: u64,
    pub(crate) unrecognized_files: u64,
    pub(crate) upgrade_residue_files: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageArtworkDiskBytes {
    pub(crate) artwork_id: String,
    pub(crate) bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageBoardDiskBytes {
    pub(crate) board_id: i64,
    pub(crate) bytes: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageMissingFile {
    pub(crate) kind: StorageKind,
    pub(crate) count: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RepositoryStorageDiskScan {
    pub(crate) scanned_at_ms: i64,
    pub(crate) file_count: u64,
    pub(crate) total_bytes: u64,
    pub(crate) categories: Vec<StorageCategory>,
    pub(crate) other_breakdown: StorageOtherBreakdown,
    pub(crate) artwork_bytes: Vec<StorageArtworkDiskBytes>,
    pub(crate) dds_by_board: Vec<StorageBoardDiskBytes>,
    pub(crate) missing_files: Vec<StorageMissingFile>,
    /// 外置作品不纳入磁盘口径：它们的载荷不在仓库目录里，逐盘遍历等于一次全盘
    /// 体检。真实占用用 [`scan_external_artworks`] 按需统计。
    pub(crate) external_artworks: Vec<String>,
    /// 作品库不可读而跳过的作品：既不算进合计，也不算成缺失文件。
    pub(crate) unavailable_artworks: Vec<String>,
}

/// 外置作品的按需占用：受管条目的实际字节与文件数，加上“另有几个非作品条目”。
///
/// 只在用户点「统计外置作品占用」时计算，只统计当前连着的盘；离线作品只回报
/// 不可用的原因，不报错误。备份页的候选也读同一份结果：能否被包含由后端判定，
/// 前端只展示原因，不再自己按 `reachable` 猜一遍。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExternalArtworkStorage {
    pub(crate) artwork_id: String,
    pub(crate) title: String,
    pub(crate) storage_root: String,
    /// 不能纳入备份、也没有占用统计的原因；`None` 表示作品根与作品库都在。
    pub(crate) unavailable_reason: Option<UiText>,
    pub(crate) managed_bytes: Option<u64>,
    pub(crate) managed_files: Option<u64>,
    pub(crate) other_entries: Option<u64>,
}

/// 仓储空间的记录口径，优先读进程内缓存。
///
/// 缓存只在 v7 拆库上生效：单库口径本来只开一个库，缓存省不下什么。命中条件是
/// 根库与本次打开过的全部作品库（含各自 `-wal`）的文件戳都没变，任何一次写入都会
/// 改变其中至少一个文件；命中时只 `stat` 这些文件，不开库。
pub(crate) fn overview(root: &Path) -> Result<RepositoryStorageOverview, AppError> {
    // 先查缓存：命中时只 `stat` 文件，连根库都不打开。缓存条目只会由 v7 分支写入。
    if let Some(overview) = cached_overview(root) {
        return Ok(overview);
    }
    if !storage::is_split_repository(root)? {
        let connection = storage::open_repository(root)?;
        return overview_from_connection(&connection);
    }
    let (overview, stamps) = overview_split(root)?;
    remember_overview(root, stamps, &overview);
    Ok(overview)
}

/// 跳过缓存重算的记录口径，供设置页「刷新」按钮使用。
pub(crate) fn overview_uncached(root: &Path) -> Result<RepositoryStorageOverview, AppError> {
    if !storage::is_split_repository(root)? {
        let connection = storage::open_repository(root)?;
        return overview_from_connection(&connection);
    }
    let (overview, stamps) = overview_split(root)?;
    remember_overview(root, stamps, &overview);
    Ok(overview)
}

struct LibraryNode {
    parent_id: Option<String>,
    kind: String,
    title: String,
    trashed: bool,
}

struct BranchInfo {
    id: String,
    artwork_id: String,
    title: String,
}

struct HistoryInfo {
    id: String,
    artwork_id: String,
    branch_id: String,
    title: String,
    is_checkpoint: bool,
    created_ms: i64,
    logical_size: u64,
    chunk_file_size: u64,
    chunk_count: u64,
    snapshot_path: Option<String>,
    delta_path: Option<String>,
}

struct EdgeInfo {
    child_history_id: String,
    parent_history_id: String,
    delta_size: u64,
}

struct ArtifactInfo {
    id: String,
    branch_id: String,
    source_path: String,
    byte_size: u64,
    created_ms: i64,
}

struct CertificationInfo {
    id: String,
    branch_id: String,
    output_path: String,
    stored_path: String,
    output_bytes: u64,
    created_ms: i64,
    title: String,
}

struct BoardInfo {
    id: i64,
    artwork_id: String,
    name: String,
    trashed: bool,
}

struct BoardImageInfo {
    board_id: i64,
    file_path: String,
}

#[derive(Default)]
struct BranchAgg {
    branch_id: String,
    title: String,
    snapshot_bytes: u64,
    delta_bytes: u64,
    final_artifact_bytes: u64,
    certification_bytes: u64,
    nodes: Vec<StorageNode>,
    final_artifact: Option<StorageArtifact>,
    certification_records: Vec<StorageCertification>,
}

struct ArtworkAgg {
    artwork_id: String,
    title: String,
    group_path: Vec<String>,
    trashed: bool,
    location: ArtworkLocation,
    storage_root: Option<String>,
    snapshot_bytes: u64,
    delta_bytes: u64,
    final_artifact_bytes: u64,
    certification_bytes: u64,
    node_count: u64,
    branches: HashMap<String, BranchAgg>,
    boards: Vec<StorageBoard>,
}

/// 数据库记录口径的聚合入口：固定八条批量查询读完全部输入，再在内存里按
/// 作品 / 分支 / 节点组装，不按行回查数据库。
fn overview_from_connection(
    connection: &Connection,
) -> Result<RepositoryStorageOverview, AppError> {
    overview_from_inputs(load_inputs(connection)?)
}

#[derive(Default)]
struct OverviewInputs {
    library_nodes: HashMap<String, LibraryNode>,
    /// 作品的持久位置：`None` 表示库内。v6 单库没有这一列，整份为空。
    artwork_roots: HashMap<String, Option<String>>,
    branches: Vec<BranchInfo>,
    history_nodes: Vec<HistoryInfo>,
    edges: Vec<EdgeInfo>,
    artifacts: Vec<ArtifactInfo>,
    certifications: Vec<CertificationInfo>,
    boards: Vec<BoardInfo>,
    board_images: Vec<BoardImageInfo>,
}

fn load_inputs(connection: &Connection) -> Result<OverviewInputs, AppError> {
    Ok(OverviewInputs {
        library_nodes: load_library_nodes(connection)?,
        branches: load_branches(connection)?,
        history_nodes: load_history_nodes(connection)?,
        edges: load_edges(connection)?,
        artifacts: load_artifacts(connection)?,
        certifications: load_certifications(connection)?,
        boards: load_boards(connection)?,
        board_images: load_board_images(connection)?,
        ..OverviewInputs::default()
    })
}

/// 作品库没有作品树：只读取该库自有的历史、认证与素材板数据。
fn load_artwork_inputs(connection: &Connection) -> Result<OverviewInputs, AppError> {
    Ok(OverviewInputs {
        library_nodes: HashMap::new(),
        branches: load_branches(connection)?,
        history_nodes: load_history_nodes(connection)?,
        edges: load_edges(connection)?,
        artifacts: load_artifacts(connection)?,
        certifications: load_certifications(connection)?,
        boards: load_boards(connection)?,
        board_images: load_board_images(connection)?,
        ..OverviewInputs::default()
    })
}

/// v7 记录口径：作品树、位置与分组来自根库，领域数据逐作品从作品库读取并在内存合并。
/// 单个作品库损坏只跳过该作品，列入 `unavailable_artworks`，不让整页失败。
///
/// 同时返回读取前采集的数据库版本戳，供进程内缓存做失效判断——缓存命中时只
/// `stat` 这些文件，不再开库。戳先于读取采集，读取期间发生的写入会让戳对不上，
/// 下一次宁可重算也不把缺了新写入的快照当成最新。
fn overview_split(
    root: &Path,
) -> Result<(RepositoryStorageOverview, Vec<DatabaseStamp>), AppError> {
    let root_database = storage::database_path(root);
    let mut stamps = vec![DatabaseStamp::capture(&root_database)];
    let root_connection = storage::open_repository(root)?;
    let mut inputs = OverviewInputs {
        library_nodes: load_library_nodes(&root_connection)?,
        artwork_roots: load_artwork_roots(&root_connection)?,
        ..OverviewInputs::default()
    };
    let artwork_ids = crate::library::artwork_ids_in(&root_connection)?;
    drop(root_connection);
    let mut unavailable_artworks = Vec::new();
    for artwork_id in artwork_ids {
        let handle = match storage::ArtworkHandle::new(root, &artwork_id) {
            Ok(handle) => handle,
            Err(error) => {
                // 身份记录坏了同样算这件作品不可用：静默跳过会让它在记录口径里
                // 照常显示、在磁盘口径里却消失，两个页签的数字就再也对不上。
                log::warn!("作品 {artwork_id} 的作品句柄不可用，跳过空间统计：{error}");
                unavailable_artworks.push(artwork_id);
                continue;
            }
        };
        // 读取前先记戳：库打不开也算（外置盘重新插上时文件出现，缓存自然失效）。
        stamps.push(DatabaseStamp::capture(&handle.database_path()));
        let connection = match handle.open_data() {
            Ok(connection) => connection,
            Err(error) => {
                log::warn!("作品 {artwork_id} 的作品库不可用，跳过空间统计：{error}");
                unavailable_artworks.push(artwork_id);
                continue;
            }
        };
        let artwork_inputs = match load_artwork_inputs(&connection) {
            Ok(inputs) => inputs,
            Err(error) => {
                log::warn!("作品 {artwork_id} 的空间统计读取失败，已跳过：{error}");
                unavailable_artworks.push(artwork_id);
                continue;
            }
        };
        inputs.branches.extend(artwork_inputs.branches);
        inputs.history_nodes.extend(artwork_inputs.history_nodes);
        inputs.edges.extend(artwork_inputs.edges);
        inputs.artifacts.extend(artwork_inputs.artifacts);
        inputs.certifications.extend(artwork_inputs.certifications);
        inputs.boards.extend(artwork_inputs.boards);
        inputs.board_images.extend(artwork_inputs.board_images);
    }
    let mut overview = overview_from_inputs(inputs)?;
    overview.unavailable_artworks = unavailable_artworks;
    // 外置作品的可达性是运行期事实：只对它们做一次 stat，库内作品的位置由仓库目录
    // 决定，不需要额外探测。
    for artwork in &mut overview.artworks {
        if artwork.location == ArtworkLocation::External {
            artwork.reachable = storage::artwork_root_present(root, &artwork.artwork_id);
        }
    }
    Ok((overview, stamps))
}

fn load_artwork_roots(
    connection: &Connection,
) -> Result<HashMap<String, Option<String>>, AppError> {
    note_query();
    let mut statement = connection
        .prepare("SELECT id, storage_root FROM artworks")
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(storage::database_error)?;
    rows.collect::<Result<HashMap<_, _>, _>>()
        .map_err(storage::database_error)
}

/// 外置作品的按需占用统计。逐作品遍历受管条目，跳过不可达的盘。
pub(crate) fn scan_external_artworks(root: &Path) -> Result<Vec<ExternalArtworkStorage>, AppError> {
    if !storage::is_split_repository(root)? {
        return Ok(Vec::new());
    }
    let connection = storage::open_repository(root)?;
    let records = storage::external_artwork_records(&connection)?;
    drop(connection);

    Ok(records
        .into_iter()
        .map(|record| {
            // 与树、备份、管理页共用同一探针：作品根与作品库都在才算可用。
            let probe = storage::probe_external_artwork_root(Path::new(&record.storage_root));
            ExternalArtworkStorage {
                artwork_id: record.artwork_id,
                title: record.title,
                storage_root: record.storage_root,
                unavailable_reason: probe.unavailable_reason,
                managed_bytes: probe.usage.map(|usage| usage.bytes),
                managed_files: probe.usage.map(|usage| usage.files),
                other_entries: probe.usage.map(|usage| usage.other_entries),
            }
        })
        .collect())
}

fn overview_from_inputs(inputs: OverviewInputs) -> Result<RepositoryStorageOverview, AppError> {
    let OverviewInputs {
        library_nodes,
        artwork_roots,
        branches,
        history_nodes,
        edges,
        artifacts,
        certifications,
        boards,
        board_images,
    } = inputs;

    // 归属骨架：library_nodes 提供作品与分组路径，branches 提供作品下的分支。
    let mut artworks: HashMap<String, ArtworkAgg> = HashMap::new();
    for (id, node) in &library_nodes {
        if node.kind == "artwork" {
            let storage_root = artwork_roots.get(id).cloned().flatten();
            artworks.insert(
                id.clone(),
                ArtworkAgg {
                    artwork_id: id.clone(),
                    title: node.title.clone(),
                    group_path: group_path(id, &library_nodes),
                    trashed: node.trashed,
                    location: if storage_root.is_some() {
                        ArtworkLocation::External
                    } else {
                        ArtworkLocation::Internal
                    },
                    storage_root,
                    snapshot_bytes: 0,
                    delta_bytes: 0,
                    final_artifact_bytes: 0,
                    certification_bytes: 0,
                    node_count: 0,
                    branches: HashMap::new(),
                    boards: Vec::new(),
                },
            );
        }
    }
    for branch in &branches {
        if let Some(artwork) = artworks.get_mut(&branch.artwork_id) {
            artwork.branches.insert(
                branch.id.clone(),
                BranchAgg {
                    branch_id: branch.id.clone(),
                    title: branch.title.clone(),
                    ..BranchAgg::default()
                },
            );
        }
    }

    let mut history_by_id: HashMap<&str, &HistoryInfo> = HashMap::new();
    for node in &history_nodes {
        history_by_id.insert(node.id.as_str(), node);
    }
    let branch_artwork = branches
        .iter()
        .map(|branch| (branch.id.as_str(), branch.artwork_id.as_str()))
        .collect::<HashMap<_, _>>();

    // 历史节点与边：只有持有 snapshot 的节点贡献存储字节，非 snapshot 节点的
    // `chunk_file_size` 是重建读取量，只作为明细展示。
    let mut snapshot_logical_bytes = 0_u64;
    let mut snapshot_stored_bytes = 0_u64;
    let mut snapshot_count = 0_u64;
    let mut delta_logical_bytes = 0_u64;
    let mut delta_stored_bytes = 0_u64;
    let mut delta_count = 0_u64;
    // 库外作品的分类累计：从总量里扣出来即库内合计，两栏因此各自自洽。
    let mut external_snapshot_bytes = 0_u64;
    let mut external_snapshot_count = 0_u64;
    let mut external_delta_bytes = 0_u64;
    let mut external_delta_count = 0_u64;
    let mut unassigned: HashMap<StorageKind, (u64, u64)> = HashMap::new();

    for node in &history_nodes {
        let has_snapshot = node.snapshot_path.is_some();
        if has_snapshot {
            snapshot_logical_bytes = snapshot_logical_bytes.saturating_add(node.logical_size);
            snapshot_stored_bytes = snapshot_stored_bytes.saturating_add(node.chunk_file_size);
            snapshot_count = snapshot_count.saturating_add(1);
        }
        let Some(artwork) = artworks.get_mut(&node.artwork_id) else {
            if has_snapshot {
                add_unassigned(&mut unassigned, StorageKind::Snapshot, node.chunk_file_size);
            }
            continue;
        };
        artwork.node_count = artwork.node_count.saturating_add(1);
        if has_snapshot {
            artwork.snapshot_bytes = artwork.snapshot_bytes.saturating_add(node.chunk_file_size);
            if artwork.location == ArtworkLocation::External {
                external_snapshot_bytes =
                    external_snapshot_bytes.saturating_add(node.chunk_file_size);
                external_snapshot_count = external_snapshot_count.saturating_add(1);
            }
        }
        let Some(branch) = artwork.branches.get_mut(&node.branch_id) else {
            continue;
        };
        if has_snapshot {
            branch.snapshot_bytes = branch.snapshot_bytes.saturating_add(node.chunk_file_size);
        }
        branch.nodes.push(StorageNode {
            id: node.id.clone(),
            title: node.title.clone(),
            created_ms: node.created_ms,
            is_checkpoint: node.is_checkpoint,
            has_snapshot,
            logical_size: node.logical_size,
            chunk_file_size: node.chunk_file_size,
            chunk_count: node.chunk_count,
            compression_ratio: ratio(node.logical_size, node.chunk_file_size),
            snapshot_path: node.snapshot_path.clone(),
            delta_path: node.delta_path.clone(),
        });
    }

    for edge in &edges {
        delta_stored_bytes = delta_stored_bytes.saturating_add(edge.delta_size);
        delta_count = delta_count.saturating_add(1);
        let Some(child) = history_by_id.get(edge.child_history_id.as_str()) else {
            add_unassigned(&mut unassigned, StorageKind::Delta, edge.delta_size);
            continue;
        };
        if let Some(parent) = history_by_id.get(edge.parent_history_id.as_str()) {
            delta_logical_bytes = delta_logical_bytes.saturating_add(parent.logical_size);
        }
        let Some(artwork) = artworks.get_mut(&child.artwork_id) else {
            add_unassigned(&mut unassigned, StorageKind::Delta, edge.delta_size);
            continue;
        };
        artwork.delta_bytes = artwork.delta_bytes.saturating_add(edge.delta_size);
        if artwork.location == ArtworkLocation::External {
            external_delta_bytes = external_delta_bytes.saturating_add(edge.delta_size);
            external_delta_count = external_delta_count.saturating_add(1);
        }
        if let Some(branch) = artwork.branches.get_mut(&child.branch_id) {
            branch.delta_bytes = branch.delta_bytes.saturating_add(edge.delta_size);
        }
    }

    // 成品与认证记录：先按规范化路径去重（同一输出可能有多条记录），再按分支归属。
    let mut final_artifact_bytes = 0_u64;
    let mut final_artifact_count = 0_u64;
    let mut external_final_artifact_bytes = 0_u64;
    let mut external_final_artifact_count = 0_u64;
    let mut seen_artifact_paths = HashSet::new();
    for artifact in &artifacts {
        if !seen_artifact_paths.insert(normalize_path_key(&artifact.source_path)) {
            continue;
        }
        final_artifact_bytes = final_artifact_bytes.saturating_add(artifact.byte_size);
        final_artifact_count = final_artifact_count.saturating_add(1);
        // 记录挂在分支上；分支或所属作品缺失时只能进「未归属」，不能凭记录猜归属。
        let Some(artwork) = branch_artwork
            .get(artifact.branch_id.as_str())
            .and_then(|artwork_id| artworks.get_mut(*artwork_id))
        else {
            add_unassigned(
                &mut unassigned,
                StorageKind::FinalArtifact,
                artifact.byte_size,
            );
            continue;
        };
        artwork.final_artifact_bytes = artwork
            .final_artifact_bytes
            .saturating_add(artifact.byte_size);
        if artwork.location == ArtworkLocation::External {
            external_final_artifact_bytes =
                external_final_artifact_bytes.saturating_add(artifact.byte_size);
            external_final_artifact_count = external_final_artifact_count.saturating_add(1);
        }
        let Some(branch) = artwork.branches.get_mut(&artifact.branch_id) else {
            continue;
        };
        branch.final_artifact_bytes = branch
            .final_artifact_bytes
            .saturating_add(artifact.byte_size);
        branch.final_artifact = Some(StorageArtifact {
            id: artifact.id.clone(),
            source_path: artifact.source_path.clone(),
            byte_size: artifact.byte_size,
            created_ms: artifact.created_ms,
        });
    }

    let mut certification_bytes = 0_u64;
    let mut certification_count = 0_u64;
    let mut external_certification_bytes = 0_u64;
    let mut external_certification_count = 0_u64;
    let mut seen_output_paths = HashSet::new();
    for record in &certifications {
        if !seen_output_paths.insert(normalize_path_key(&record.output_path)) {
            continue;
        }
        certification_bytes = certification_bytes.saturating_add(record.output_bytes);
        certification_count = certification_count.saturating_add(1);
        let Some(artwork) = branch_artwork
            .get(record.branch_id.as_str())
            .and_then(|artwork_id| artworks.get_mut(*artwork_id))
        else {
            add_unassigned(
                &mut unassigned,
                StorageKind::Certification,
                record.output_bytes,
            );
            continue;
        };
        artwork.certification_bytes = artwork
            .certification_bytes
            .saturating_add(record.output_bytes);
        if artwork.location == ArtworkLocation::External {
            external_certification_bytes =
                external_certification_bytes.saturating_add(record.output_bytes);
            external_certification_count = external_certification_count.saturating_add(1);
        }
        let Some(branch) = artwork.branches.get_mut(&record.branch_id) else {
            continue;
        };
        branch.certification_bytes = branch
            .certification_bytes
            .saturating_add(record.output_bytes);
        branch.certification_records.push(StorageCertification {
            id: record.id.clone(),
            title: record.title.clone(),
            output_path: record.output_path.clone(),
            stored_path: record.stored_path.clone(),
            output_bytes: record.output_bytes,
            created_ms: record.created_ms,
        });
    }

    // 画板：图片数只看有实体文件的条目，与磁盘 DDS 分类同一口径。
    let mut board_images_by_board: HashMap<i64, u64> = HashMap::new();
    for image in &board_images {
        if !image.file_path.trim().is_empty() {
            *board_images_by_board.entry(image.board_id).or_default() += 1;
        }
    }
    for board in &boards {
        if let Some(artwork) = artworks.get_mut(&board.artwork_id) {
            artwork.boards.push(StorageBoard {
                board_id: board.id,
                name: board.name.clone(),
                trashed: board.trashed,
                image_count: *board_images_by_board.get(&board.id).unwrap_or(&0),
            });
        }
    }

    // 输出排序：字节降序，同值按名称与 id 兜底，保证同一仓库两次读取顺序一致。
    let mut artwork_values = Vec::with_capacity(artworks.len());
    for mut artwork in artworks.into_values() {
        artwork.branches.values_mut().for_each(|branch| {
            branch.nodes.sort_by(|left, right| {
                right
                    .created_ms
                    .cmp(&left.created_ms)
                    .then_with(|| left.id.cmp(&right.id))
            })
        });
        let mut branches = artwork
            .branches
            .into_values()
            .map(|branch| StorageBranch {
                branch_id: branch.branch_id,
                title: branch.title,
                snapshot_bytes: branch.snapshot_bytes,
                delta_bytes: branch.delta_bytes,
                final_artifact_bytes: branch.final_artifact_bytes,
                certification_bytes: branch.certification_bytes,
                recorded_bytes: recorded_total([
                    branch.snapshot_bytes,
                    branch.delta_bytes,
                    branch.final_artifact_bytes,
                    branch.certification_bytes,
                ]),
                final_artifact: branch.final_artifact,
                certification_records: branch.certification_records,
                nodes: branch.nodes,
            })
            .collect::<Vec<_>>();
        branches.sort_by(|left, right| {
            right
                .recorded_bytes
                .cmp(&left.recorded_bytes)
                .then_with(|| left.title.cmp(&right.title))
                .then_with(|| left.branch_id.cmp(&right.branch_id))
        });
        artwork.boards.sort_by(|left, right| {
            left.trashed
                .cmp(&right.trashed)
                .then(left.board_id.cmp(&right.board_id))
        });
        let recorded_bytes = recorded_total([
            artwork.snapshot_bytes,
            artwork.delta_bytes,
            artwork.final_artifact_bytes,
            artwork.certification_bytes,
        ]);
        artwork_values.push(StorageArtwork {
            artwork_id: artwork.artwork_id,
            title: artwork.title,
            group_path: artwork.group_path,
            trashed: artwork.trashed,
            location: artwork.location,
            storage_root: artwork.storage_root,
            // 库内作品的位置由仓库目录决定；外置作品的可达性在 split 聚合后补 stat。
            reachable: true,
            snapshot_bytes: artwork.snapshot_bytes,
            delta_bytes: artwork.delta_bytes,
            final_artifact_bytes: artwork.final_artifact_bytes,
            certification_bytes: artwork.certification_bytes,
            recorded_bytes,
            node_count: artwork.node_count,
            branch_count: branches.len() as u64,
            branches,
            boards: artwork.boards,
        });
    }
    artwork_values.sort_by(|left, right| {
        right
            .recorded_bytes
            .cmp(&left.recorded_bytes)
            .then_with(|| left.title.cmp(&right.title))
            .then_with(|| left.artwork_id.cmp(&right.artwork_id))
    });

    // 两栏各自自洽：库外累计是从总量里扣出来的，因此两类合计与作品明细相加一致。
    let external_categories = vec![
        StorageCategory {
            kind: StorageKind::Snapshot,
            bytes: external_snapshot_bytes,
            file_count: external_snapshot_count,
        },
        StorageCategory {
            kind: StorageKind::Delta,
            bytes: external_delta_bytes,
            file_count: external_delta_count,
        },
        StorageCategory {
            kind: StorageKind::FinalArtifact,
            bytes: external_final_artifact_bytes,
            file_count: external_final_artifact_count,
        },
        StorageCategory {
            kind: StorageKind::Certification,
            bytes: external_certification_bytes,
            file_count: external_certification_count,
        },
    ];
    let categories = vec![
        StorageCategory {
            kind: StorageKind::Snapshot,
            bytes: snapshot_stored_bytes.saturating_sub(external_snapshot_bytes),
            file_count: snapshot_count.saturating_sub(external_snapshot_count),
        },
        StorageCategory {
            kind: StorageKind::Delta,
            bytes: delta_stored_bytes.saturating_sub(external_delta_bytes),
            file_count: delta_count.saturating_sub(external_delta_count),
        },
        StorageCategory {
            kind: StorageKind::FinalArtifact,
            bytes: final_artifact_bytes.saturating_sub(external_final_artifact_bytes),
            file_count: final_artifact_count.saturating_sub(external_final_artifact_count),
        },
        StorageCategory {
            kind: StorageKind::Certification,
            bytes: certification_bytes.saturating_sub(external_certification_bytes),
            file_count: certification_count.saturating_sub(external_certification_count),
        },
    ];
    let sum_categories = |entries: &[StorageCategory]| {
        entries
            .iter()
            .fold(0_u64, |sum, category| sum.saturating_add(category.bytes))
    };
    let internal_recorded_bytes = sum_categories(&categories);
    let external_recorded_bytes = sum_categories(&external_categories);

    let mut unassigned = unassigned
        .into_iter()
        .map(|(kind, (bytes, count))| StorageUnassigned { kind, bytes, count })
        .collect::<Vec<_>>();
    unassigned.sort_by_key(|entry| entry.kind);

    Ok(RepositoryStorageOverview {
        calculated_at_ms: storage::now_ms()?,
        internal_recorded_bytes,
        external_recorded_bytes,
        categories,
        external_categories,
        compression: StorageCompression {
            snapshot: StorageRatio {
                logical_bytes: snapshot_logical_bytes,
                stored_bytes: snapshot_stored_bytes,
                ratio: ratio(snapshot_logical_bytes, snapshot_stored_bytes),
            },
            delta: StorageRatio {
                logical_bytes: delta_logical_bytes,
                stored_bytes: delta_stored_bytes,
                ratio: ratio(delta_logical_bytes, delta_stored_bytes),
            },
        },
        artworks: artwork_values,
        unassigned,
        unavailable_artworks: Vec::new(),
    })
}

fn load_library_nodes(connection: &Connection) -> Result<HashMap<String, LibraryNode>, AppError> {
    note_query();
    let mut statement = connection
        .prepare(
            "SELECT id, parent_id, kind, title, trashed_ms
               FROM library_nodes",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                LibraryNode {
                    parent_id: row.get(1)?,
                    kind: row.get(2)?,
                    title: row.get(3)?,
                    trashed: row.get::<_, Option<i64>>(4)?.is_some(),
                },
            ))
        })
        .map_err(storage::database_error)?;
    let mut nodes = HashMap::new();
    for row in rows {
        let (id, node) = row.map_err(storage::database_error)?;
        nodes.insert(id, node);
    }
    Ok(nodes)
}

fn load_branches(connection: &Connection) -> Result<Vec<BranchInfo>, AppError> {
    note_query();
    let mut statement = connection
        .prepare("SELECT id, artwork_id, title FROM branches")
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok(BranchInfo {
                id: row.get(0)?,
                artwork_id: row.get(1)?,
                title: row.get(2)?,
            })
        })
        .map_err(storage::database_error)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)
}

fn load_history_nodes(connection: &Connection) -> Result<Vec<HistoryInfo>, AppError> {
    note_query();
    // 只回显节点当前的存储表示：节点持有 snapshot 时兼容列 `delta_path` 只是遗留
    // 记账，按空处理；其余情况把空字符串归一为 NULL，与 `node_storage_path` 口径一致。
    let mut statement = connection
        .prepare(
            "SELECT id, artwork_id, created_on_branch_id, title,
                    is_checkpoint, created_ms, logical_size, chunk_file_size,
                    chunk_count, snapshot_path,
                    CASE WHEN snapshot_path IS NOT NULL THEN NULL
                         ELSE NULLIF(TRIM(delta_path), '') END
               FROM history_nodes",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok(HistoryInfo {
                id: row.get(0)?,
                artwork_id: row.get(1)?,
                branch_id: row.get(2)?,
                title: row.get(3)?,
                is_checkpoint: row.get::<_, i64>(4)? != 0,
                created_ms: row.get(5)?,
                logical_size: positive(row.get::<_, i64>(6)?),
                chunk_file_size: positive(row.get::<_, i64>(7)?),
                chunk_count: positive(row.get::<_, i64>(8)?),
                snapshot_path: row.get(9)?,
                delta_path: row.get(10)?,
            })
        })
        .map_err(storage::database_error)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)
}

fn load_edges(connection: &Connection) -> Result<Vec<EdgeInfo>, AppError> {
    note_query();
    let mut statement = connection
        .prepare(
            "SELECT child_history_id, parent_history_id, delta_size
               FROM history_edges",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok(EdgeInfo {
                child_history_id: row.get(0)?,
                parent_history_id: row.get(1)?,
                delta_size: positive(row.get::<_, i64>(2)?),
            })
        })
        .map_err(storage::database_error)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)
}

fn load_artifacts(connection: &Connection) -> Result<Vec<ArtifactInfo>, AppError> {
    note_query();
    let mut statement = connection
        .prepare(
            "SELECT id, branch_id, source_path, byte_size, created_ms
               FROM final_artifacts
              ORDER BY created_ms, id",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok(ArtifactInfo {
                id: row.get(0)?,
                branch_id: row.get(1)?,
                source_path: row.get(2)?,
                byte_size: positive(row.get::<_, i64>(3)?),
                created_ms: row.get(4)?,
            })
        })
        .map_err(storage::database_error)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)
}

fn load_certifications(connection: &Connection) -> Result<Vec<CertificationInfo>, AppError> {
    note_query();
    let mut statement = connection
        .prepare(
            "SELECT id, branch_id, output_path, stored_path, output_bytes,
                    created_ms, title
               FROM certification_records
              ORDER BY created_ms, id",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok(CertificationInfo {
                id: row.get(0)?,
                branch_id: row.get(1)?,
                output_path: row.get(2)?,
                stored_path: row.get(3)?,
                output_bytes: positive(row.get::<_, i64>(4)?),
                created_ms: row.get(5)?,
                title: row.get(6)?,
            })
        })
        .map_err(storage::database_error)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)
}

fn load_boards(connection: &Connection) -> Result<Vec<BoardInfo>, AppError> {
    note_query();
    let mut statement = connection
        .prepare("SELECT id, artwork_id, name, deleted_at FROM pin_boards")
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok(BoardInfo {
                id: row.get(0)?,
                artwork_id: row.get(1)?,
                name: row.get(2)?,
                trashed: row.get::<_, Option<i64>>(3)?.is_some(),
            })
        })
        .map_err(storage::database_error)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)
}

fn load_board_images(connection: &Connection) -> Result<Vec<BoardImageInfo>, AppError> {
    note_query();
    let mut statement = connection
        .prepare(
            "SELECT i.board_id, b.file_path
               FROM pin_board_items i
               JOIN pin_board_bitmaps b ON b.item_id = i.id
              WHERE TRIM(b.file_path) <> ''",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok(BoardImageInfo {
                board_id: row.get(0)?,
                file_path: row.get(1)?,
            })
        })
        .map_err(storage::database_error)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)
}

fn group_path(node_id: &str, nodes: &HashMap<String, LibraryNode>) -> Vec<String> {
    let mut titles = Vec::new();
    let mut seen = HashSet::new();
    let mut current = nodes.get(node_id).and_then(|node| node.parent_id.clone());
    while let Some(id) = current {
        if !seen.insert(id.clone()) {
            break;
        }
        let Some(node) = nodes.get(&id) else {
            break;
        };
        titles.push(node.title.clone());
        current = node.parent_id.clone();
    }
    titles.reverse();
    titles
}

/// 四类记录字节之和。仓储规模下不会溢出，仍用 saturating 让异常数据退化成
/// 饱和值而不是 panic。
fn recorded_total(parts: [u64; 4]) -> u64 {
    parts.into_iter().fold(0_u64, u64::saturating_add)
}

fn positive(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn ratio(logical: u64, stored: u64) -> Option<f64> {
    (stored > 0).then(|| logical as f64 / stored as f64)
}

pub(super) fn normalize_path_key(path: &str) -> String {
    path.trim().replace('\\', "/").to_ascii_lowercase()
}

fn add_unassigned(
    unassigned: &mut HashMap<StorageKind, (u64, u64)>,
    kind: StorageKind,
    bytes: u64,
) {
    let entry = unassigned.entry(kind).or_default();
    entry.0 = entry.0.saturating_add(bytes);
    entry.1 = entry.1.saturating_add(1);
}

#[cfg(test)]
mod tests;
