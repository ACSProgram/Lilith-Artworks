//! 外置作品管理：只读列表、重新定位与“转到库内”。
//!
//! 管理页是唯一逐个真开作品的入口：树与空间页只做 `stat`，这里要给出身份、
//! 版本与损坏原因，就必须打开作品库。列表不写作品数据，只沿用全局连接参数打开
//! 作品库读取元信息。
//!
//! 改 `storage_root` 的两条路径（重新定位、转到库内）都遵守 §15.6 的铁律：先处理
//! 该作品的待清理条目——能重放的先跑一遍，跑不了的丢弃并记日志；再改记录。转到
//! 库内是跨卷复制 + 校验 + 改记录 + 删源：源文件夹只清受管条目，用户文件不动。

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

use crate::{
    cleanup,
    platform::{
        file::available_bytes,
        path::{display_path, storage_root_key},
    },
    repository_lock, storage,
};

use super::import::{discard_stale_external_cleanup, ensure_distinct_location};

/// 一件外置作品在管理页上的状态。树里的可用性只分“就绪 / 离线 / 未迁移”，
/// 管理页会真的打开作品库，因此还能区分身份不符与库损坏。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ExternalArtworkState {
    Ready,
    Offline,
    /// 文件夹里的作品库属于另一个作品（典型是盘换了或文件夹被改名）。
    ForeignDatabase,
    /// 作品库读不出来或完整性检查失败。
    Corrupt,
    /// 没拿到结论（典型是另一个进程正占着作品库）。与“损坏”单列：没有结论时不说坏。
    Unavailable,
    /// 作品库版本与根库不一致（尚未升级或由更新版本创建）。
    VersionMismatch,
    /// 拆库升级失败留下的占位记录：作品库不存在，载荷仍算受管数据。
    NotMigrated,
}

/// 管理页的一行。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExternalArtworkDetail {
    pub(crate) artwork_id: String,
    pub(crate) title: String,
    pub(crate) storage_root: String,
    pub(crate) trashed: bool,
    pub(crate) state: ExternalArtworkState,
    /// 打不开时的具体原因；`Ready` 为空。
    pub(crate) detail: Option<String>,
    pub(crate) schema_version: Option<i64>,
    pub(crate) managed_bytes: Option<u64>,
    pub(crate) managed_files: Option<u64>,
    pub(crate) other_entries: Option<u64>,
}

/// 单件重新定位的结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelocatedArtwork {
    pub(crate) artwork_id: String,
    pub(crate) title: String,
    pub(crate) from: String,
    pub(crate) to: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelocationFailure {
    pub(crate) artwork_id: String,
    pub(crate) title: String,
    pub(crate) reason: String,
}

/// 新目录里「像作品、却读不出来」的文件夹：作品库打不开，或里面没有可识别的身份。
///
/// 它与 [`RelocationFailure`] 分开：那是「这件作品没配上文件夹」，这是「这个文件夹
/// 配不上任何作品」，两者对用户的下一步完全不同。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UnreadableCandidate {
    pub(crate) path: String,
    pub(crate) reason: String,
}

/// 批量重新定位的结果：配对上并改完的、离线但没配上的、以及新目录里多出来的作品库。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExternalRelocationReport {
    pub(crate) directory: String,
    pub(crate) candidate_count: u64,
    pub(crate) relocated: Vec<RelocatedArtwork>,
    pub(crate) failed: Vec<RelocationFailure>,
    /// 新目录里能打开、但没有对应到任何离线作品的作品文件夹。
    pub(crate) unmatched_candidates: Vec<String>,
    /// 新目录里有作品库、却打不开或没有身份的文件夹。跳过它们不能再是静默的：
    /// 用户否则只看到 `candidate_count` 变小，分不清「配不上」与「坏库」。
    pub(crate) unreadable_candidates: Vec<UnreadableCandidate>,
}

/// 转到库内的结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExternalMoveReport {
    pub(crate) artwork_id: String,
    pub(crate) title: String,
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) files: u64,
    pub(crate) bytes: u64,
    /// 源文件夹的受管条目清理是否仍留在队列里（用户文件不会被删）。
    pub(crate) cleanup_pending: bool,
    pub(crate) cleanup_error: Option<String>,
}

/// 生成管理页列表。逐个作品真开：身份、版本与损坏原因只有打开才知道。
pub(crate) fn list_external_artworks(root: &Path) -> Result<Vec<ExternalArtworkDetail>, String> {
    if !storage::is_split_repository(root)? {
        return Ok(Vec::new());
    }
    let connection = storage::open_repository(root)?;
    let mut statement = connection
        .prepare(
            "SELECT n.id, n.title, n.trashed_ms, a.storage_root, a.migration_failed_reason
               FROM library_nodes n
               JOIN artworks a ON a.id = n.id
              WHERE n.kind = 'artwork' AND a.storage_root IS NOT NULL
              ORDER BY n.trashed_ms IS NOT NULL, n.title, n.id",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    drop(statement);
    drop(connection);

    let mut details = Vec::with_capacity(rows.len());
    for (artwork_id, title, trashed_ms, storage_root, migration_failed_reason) in rows {
        let artwork_root = Path::new(&storage_root);
        // 作品根或作品库不在都算离线：只看到文件夹不能说明作品数据还在，
        // 备份与管理页不能被一个空壳目录骗成可达。
        let present = storage::artwork_root_has_database(artwork_root);
        let usage = present
            .then(|| storage::managed_usage(artwork_root))
            .flatten();
        let mut detail = ExternalArtworkDetail {
            artwork_id: artwork_id.clone(),
            title: title.clone(),
            storage_root: storage_root.clone(),
            trashed: trashed_ms.is_some(),
            state: ExternalArtworkState::Ready,
            detail: None,
            schema_version: None,
            managed_bytes: usage.map(|usage| usage.bytes),
            managed_files: usage.map(|usage| usage.files),
            other_entries: usage.map(|usage| usage.other_entries),
        };
        if let Some(reason) = migration_failed_reason {
            detail.state = ExternalArtworkState::NotMigrated;
            detail.detail = Some(reason);
            details.push(detail);
            continue;
        }
        if !present {
            detail.state = ExternalArtworkState::Offline;
            detail.detail = Some(if artwork_root.is_dir() {
                format!(
                    "作品库不在（缺少 {}），无法按这个文件夹打开作品",
                    storage::ARTWORK_DATABASE_NAME
                )
            } else {
                "作品文件夹不在（盘可能未连接），无法按这个路径打开作品".to_owned()
            });
            details.push(detail);
            continue;
        }
        match read_artwork_identity(root, &artwork_id) {
            Ok(version) => {
                detail.schema_version = Some(version);
            }
            Err(error) => {
                detail.state = classify_open_error(&error);
                detail.detail = Some(error);
            }
        }
        details.push(detail);
    }
    Ok(details)
}

/// 打开作品库读取身份与版本；调用方负责把失败映射成状态。
fn read_artwork_identity(root: &Path, artwork_id: &str) -> Result<i64, String> {
    let handle = storage::ArtworkHandle::new(root, artwork_id)?;
    let connection = handle.open()?;
    let version: i64 = connection
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM artwork_meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .map_err(storage::database_error)?;
    Ok(version)
}

/// 把打开失败的原始原因映射成状态。认不出的错误一律中性：另一个进程短暂占用
/// 作品库、文件被占用之类的临时原因会被报成“损坏”，用户会以为数据坏了。
/// **没有结论时不说坏**。
fn classify_open_error(error: &str) -> ExternalArtworkState {
    if error.contains("身份不匹配") || error.contains("缺少 artwork_meta 身份") {
        ExternalArtworkState::ForeignDatabase
    } else if error.contains("尚未升级") || error.contains("更新版本") {
        ExternalArtworkState::VersionMismatch
    } else if error.contains("integrity_check")
        || error.contains("校验失败")
        || error.contains("malformed")
        || error.contains("not a database")
    {
        ExternalArtworkState::Corrupt
    } else {
        ExternalArtworkState::Unavailable
    }
}

/// 单件重新定位：把一个外置作品指到用户选择的文件夹（在线作品也允许）。
pub(crate) fn relocate_external_artwork(
    root: &Path,
    artwork_id: &str,
    directory: &Path,
) -> Result<RelocatedArtwork, String> {
    let (title, old_root) = load_external_artwork(root, artwork_id)?;
    apply_relocation(root, artwork_id, &title, &old_root, directory)
}

/// 批量重新定位：扫描所选目录的**直接子目录**，按作品 ID 与离线作品配对。
///
/// 只扫一层、不递归：备份包里的 `external-artworks/<id>` 正好是这一层。配对只认
/// 作品库里的身份，不按文件夹名猜测；配不上的两边都回报，不移动也不删除任何文件。
pub(crate) fn relocate_external_artworks_by_directory(
    root: &Path,
    directory: &Path,
) -> Result<ExternalRelocationReport, String> {
    // 先规范、后校验：junction 或符号链接把目录指到仓库内部时，词法校验会放行，
    // 写进记录的却是仓库内的规范路径，下次开库被 validate_storage_roots 拒绝。
    let directory = canonical_candidate_directory(directory)?;
    validate_candidate_directory_root(root, &directory)?;
    let (candidates, unreadable_candidates) = scan_candidate_directories(Path::new(&directory))?;
    let expected_version = storage::repository_schema_version(root)?;
    let connection = storage::open_repository(root)?;
    let mut statement = connection
        .prepare(
            "SELECT n.id, n.title, a.storage_root
               FROM library_nodes n
               JOIN artworks a ON a.id = n.id
              WHERE n.kind = 'artwork' AND a.storage_root IS NOT NULL
                AND a.migration_failed_reason IS NULL
              ORDER BY n.title, n.id",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    drop(statement);
    drop(connection);

    let offline = rows
        .into_iter()
        .filter(|(_, _, storage_root)| !storage::artwork_root_has_database(Path::new(storage_root)))
        .collect::<Vec<_>>();
    let mut matched = Vec::new();
    let mut failed = Vec::new();
    for (artwork_id, title, storage_root) in &offline {
        let matching = candidates
            .iter()
            .filter(|candidate| &candidate.artwork_id == artwork_id)
            .collect::<Vec<_>>();
        match matching.as_slice() {
            [candidate] => matched.push((
                artwork_id.clone(),
                title.clone(),
                storage_root.clone(),
                *candidate,
            )),
            [] => failed.push(RelocationFailure {
                artwork_id: artwork_id.clone(),
                title: title.clone(),
                reason: "新目录里没有与作品 ID 匹配的作品文件夹".into(),
            }),
            _ => failed.push(RelocationFailure {
                artwork_id: artwork_id.clone(),
                title: title.clone(),
                reason: "新目录里有多个同 ID 的作品文件夹，无法判断该用哪一个".into(),
            }),
        }
    }
    let matched_ids = matched
        .iter()
        .map(|(artwork_id, _, _, _)| artwork_id.clone())
        .collect::<std::collections::HashSet<_>>();
    let unmatched_candidates = candidates
        .iter()
        .filter(|candidate| !matched_ids.contains(&candidate.artwork_id))
        .map(|candidate| display_path(&candidate.directory))
        .collect::<Vec<_>>();

    let mut relocated = Vec::new();
    for (artwork_id, title, from, candidate) in matched {
        if let Some(version) = candidate.version {
            if version != expected_version {
                failed.push(RelocationFailure {
                    artwork_id: artwork_id.clone(),
                    title: title.clone(),
                    reason: format!("作品库版本 v{version} 与当前仓库 v{expected_version} 不一致"),
                });
                continue;
            }
        }
        match apply_relocation(root, &artwork_id, &title, &from, &candidate.directory) {
            Ok(result) => relocated.push(result),
            Err(error) => failed.push(RelocationFailure {
                artwork_id,
                title,
                reason: error,
            }),
        }
    }

    Ok(ExternalRelocationReport {
        directory,
        candidate_count: candidates.len() as u64,
        relocated,
        failed,
        unmatched_candidates,
        unreadable_candidates,
    })
}

/// 转到库内：跨卷复制受管条目到 `artworks/<id>/`，校验后改记录并清理源文件夹的
/// 受管数据。用户文件与源文件夹本身只在“空了”才移除。
pub(crate) fn move_external_artwork_to_internal(
    root: &Path,
    artwork_id: &str,
    cancelled: impl Fn() -> bool,
) -> Result<ExternalMoveReport, storage::ClassifiedError> {
    let (title, old_root) = load_external_artwork(root, artwork_id)?;
    let old_path = PathBuf::from(&old_root);
    if !storage::artwork_root_has_database(&old_path) {
        return Err(if old_path.is_dir() {
            "作品文件夹里没有作品库（artwork.sqlite3），无法按这个位置转到库内；\
             请重新定位到正确的文件夹后再试"
                .into()
        } else {
            "作品文件夹当前不可达（盘可能未连接）；请连接或重新定位后再试".into()
        });
    }
    let _lock = repository_lock::ArtworkLock::acquire(
        &old_path,
        root,
        "external-admin",
        "move-to-internal",
    )
    .map_err(|error| error.user_message())?;
    // 动源文件之前先按作品库里的身份确认这个文件夹仍是这个作品：盘插错或文件夹被
    // 换掉时，同一个路径下可能是另一个作品的数据，先按待清理条目删源文件、清空
    // 队列就是替它执行删除，而源侧删除不可逆。校验在锁内做，与后续 checkpoint、
    // 复制用的是同一把锁，中间没有别的写者。
    // 打开作品库读取身份与版本会切 WAL，等于一次写操作，所以这一步也在锁内。
    {
        let handle = storage::ArtworkHandle::new(root, artwork_id)?;
        handle.open().map_err(|error| {
            // 保留打开失败的分类：作品库被短暂占用仍是可重试的 `repository_busy`，
            // 版本/身份不符属于仓库失效；不能因为这句话里有「必须」被当成输入错误。
            storage::ClassifiedError::new(
                error.class(),
                format!(
                    "转到库内前必须能按这个作品打开作品库：{}（未做任何改动）",
                    error.message()
                ),
            )
        })?;
    }

    // 1) 目标目录：库内位置必须为空；非空说明那里已有另一个作品的数据。
    //    先判定、不创建，确保这一步失败时不会留下任何痕迹。
    let target = root.join("artworks").join(artwork_id);
    if target.exists() {
        if !target.is_dir() {
            return Err("库内作品位置已被一个文件占用，无法转到库内".into());
        }
        if fs::read_dir(&target)
            .map_err(|error| format!("无法读取库内作品位置：{error}"))?
            .next()
            .is_some()
        {
            return Err("库内作品位置已有内容，无法覆盖；请先处理该目录".into());
        }
    }

    // 2) 删之前先按现有文件估一次空间（包含待清理条目，宁可偏保守）：空间不足
    //    不该等到删完才发现。
    let (_, estimated_bytes) = managed_payload_files_and_bytes(&old_path)?;
    let available = available_bytes(root);
    if let Some(available) = available {
        if available < estimated_bytes {
            return Err(format!(
                "作品仓库所在磁盘空间不足：需要 {estimated_bytes} 字节，可用 {available} 字节"
            )
            .into());
        }
    }

    // 3) 处理待清理条目：能重放的先删掉那些已登记的文件（一条都删不掉就中止，
    //    队列留着可重试）；全部删掉后才丢弃队列（队列会随 `storage_root` 改变而
    //    落到新位置，不能留着）。随后 checkpoint，保证复制到的作品库已包含这些删除。
    //
    //    这一步之后源作品库已经改过（文件删了、队列清了），所以后面任何失败都不
    //    能再说“未做任何改动”；失败文案统一用 `UNCHANGED_RECORD_NOTE`。
    replay_and_discard_pending(root, &old_path, artwork_id)?;
    checkpoint_artwork_database(&old_path, artwork_id)?;

    // 4) 删完再按真实清单复核一次空间，并只复制这份清单。
    let (files, bytes) = managed_payload_files_and_bytes(&old_path)?;
    if let Some(available) = available_bytes(root) {
        if available < bytes {
            return Err(format!(
                "作品仓库所在磁盘空间不足：需要 {bytes} 字节，可用 {available} 字节；\
                 {UNCHANGED_RECORD_NOTE}。"
            )
            .into());
        }
    }

    if !target.exists() {
        fs::create_dir(&target).map_err(|error| format!("无法创建库内作品目录：{error}"))?;
    }

    let result: Result<String, String> = (|| {
        // 3) 复制并逐文件校验。
        for source in &files {
            if cancelled() {
                return Err("转到库内已取消".to_owned());
            }
            let relative = source
                .strip_prefix(&old_path)
                .map_err(|_| "无法计算作品文件的相对路径".to_owned())?;
            let destination = target.join(relative);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| format!("无法创建作品子目录：{error}"))?;
            }
            copy_and_verify_file(source, &destination, &cancelled)?;
        }
        if cancelled() {
            return Err("转到库内已取消".to_owned());
        }
        verify_artwork_copy(root, &target, artwork_id)?;

        // 4) 改记录并登记源文件夹的受管数据清理（同一事务）。
        let old_root_value = display_path(&old_path);
        let mut connection = storage::open_repository(root)?;
        let transaction = connection.transaction().map_err(storage::database_error)?;
        let updated = transaction
            .execute(
                "UPDATE artworks SET storage_root = NULL, updated_ms = ?1 WHERE id = ?2",
                rusqlite::params![storage::now_ms()?, artwork_id],
            )
            .map_err(storage::database_error)?;
        if updated != 1 {
            return Err(format!("作品记录已不存在；{UNCHANGED_RECORD_NOTE}。"));
        }
        let cleanup_id = cleanup::enqueue_external_directory(
            &transaction,
            &old_root_value,
            artwork_id,
            "move_to_internal_cleanup",
        )?;
        transaction.commit().map_err(storage::database_error)?;
        storage::invalidate_artwork_roots(root);
        Ok(cleanup_id)
    })();

    let cleanup_id = match result {
        Ok(cleanup_id) => cleanup_id,
        Err(error) => {
            // 目标目录在复制前已确认为空（或由本次创建），失败时整体移除，
            // 不把半份作品留在库内。移除失败必须如实报出残留：下一次重试会被
            // 非空检查挡住，这时再说「已移除」就是把用户引向一个不存在的结论。
            return Err(format!(
                "{error}；{}，{UNCHANGED_RECORD_NOTE}。",
                remove_internal_target(&target)
            )
            .into());
        }
    };

    // 5) 删源：只清受管条目；失败留在队列，报告给界面。先释放作品锁，否则锁库
    // 文件仍被本进程占用，源文件夹删不空。
    //
    // 判据是这一轮清理**实际删掉了每一条受管条目**，不是「作品库还在不在」：作品库
    // 是清理流程最后删的条目，但它删掉并不等于全部删掉（排在它前面的受管目录可能
    // 失败）。按作品库存在与否结算是错的——作品库删了、某个 `snapshots/` 目录还在
    // 时会把队列条目结算掉，界面上报成功，残留文件就成了永远不会重试的孤儿。
    // 条目留在 `pending_file_cleanup` 就是「还有东西没删完」的唯一事实来源。
    drop(_lock);
    let mut cleanup_error = match cleanup::run(root, std::slice::from_ref(&cleanup_id)) {
        Ok(report) => report
            .failures
            .iter()
            .find(|failure| failure.id == cleanup_id)
            .map(|failure| failure.error.clone()),
        Err(error) => Some(error),
    };
    let cleanup_pending = cleanup_entry_pending(root, &cleanup_id);
    if cleanup_pending && cleanup_error.is_none() {
        // 条目还在队列却没有失败原因：本轮没真正执行到它（例如另一处并发改动了
        // 队列）。照样如实回报“仍在队列”，不结算、不假装成功。
        cleanup_error = Some("源文件夹的受管数据仍在清理队列，可稍后重试清理".to_owned());
    }
    Ok(ExternalMoveReport {
        artwork_id: artwork_id.to_owned(),
        title,
        from: old_root,
        to: display_path(&target),
        files: files.len() as u64,
        bytes,
        cleanup_pending,
        cleanup_error,
    })
}

/// 转到库内失败时的统一说明：作品记录没改，但源文件夹的待清理条目已经先处理过。
/// 早先这里写的是“未做任何改动”，而重放删除与清空队列都发生在复制之前，
/// 取消或复制失败时那句话是假的。
const UNCHANGED_RECORD_NOTE: &str = "作品记录未改动，源文件夹里已登记的待清理文件已在复制前处理";

/// 失败回滚：删掉本次写出的库内目标目录，返回可拼进错误文案的实情。
///
/// 正常情况目录是本次创建的、里面只有本次复制的半份作品；删除失败（文件被杀软或
/// 索引器占用、目录权限在建库后变化）时会留下这半份副本，而记录仍指向外部——用户
/// 重试会碰到「库内作品位置已有内容」。所以失败要把残留路径写进错误，不能固定说
/// 「库内目标目录已移除」。
fn remove_internal_target(target: &Path) -> String {
    match fs::remove_dir_all(target) {
        Ok(()) => "库内目标目录已移除".to_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // 复制前就失败（预检、重放）时目录还没创建：没有残留可报。
            "库内目标目录已移除".to_owned()
        }
        Err(error) => {
            log::warn!(
                "转到库内失败后未能移除库内目标目录 {}：{error}",
                display_path(target)
            );
            format!(
                "库内目标目录未能移除（残留 {}：{error}），请手动删除后重试",
                display_path(target)
            )
        }
    }
}

fn cleanup_entry_pending(root: &Path, cleanup_id: &str) -> bool {
    storage::open_repository(root)
        .ok()
        .and_then(|connection| {
            connection
                .query_row(
                    "SELECT COUNT(*) FROM pending_file_cleanup WHERE id = ?1",
                    [cleanup_id],
                    |row| row.get::<_, i64>(0),
                )
                .ok()
        })
        .is_some_and(|count| count > 0)
}

fn load_external_artwork(root: &Path, artwork_id: &str) -> Result<(String, String), String> {
    let connection = storage::open_repository(root)?;
    let row: Option<(String, Option<String>, Option<String>)> = connection
        .query_row(
            "SELECT n.title, a.storage_root, a.migration_failed_reason
               FROM library_nodes n
               JOIN artworks a ON a.id = n.id
              WHERE n.id = ?1 AND n.kind = 'artwork'",
            [artwork_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(storage::database_error)?;
    let (title, storage_root, failure) = row.ok_or("找不到这个作品；请刷新后重试")?;
    if failure.is_some() {
        return Err("该作品尚未完成拆库迁移，不能重新定位".into());
    }
    let storage_root = storage_root.ok_or("这个作品在库内，不需要重新定位")?;
    Ok((title, storage_root))
}

fn apply_relocation(
    root: &Path,
    artwork_id: &str,
    title: &str,
    old_root: &str,
    directory: &Path,
) -> Result<RelocatedArtwork, String> {
    // 先规范、后校验：与导入侧同序。junction 或符号链接把文件夹指到仓库内部时，
    // 校验看到的是仓库外路径，写进记录的却是仓库内路径，下次开库会拒绝。
    let candidate = canonical_candidate_directory(directory)?;
    validate_candidate_directory_root(root, &candidate)?;
    let candidate_path = Path::new(&candidate);
    let database = candidate_path.join(storage::ARTWORK_DATABASE_NAME);
    // 没有作品库的文件夹按“离线”处理：不取锁（取了会在用户选错的文件夹里留下
    // 锁库），先给出这一步的具体原因。
    if !database.is_file() {
        return Err("所选文件夹里没有作品库（artwork.sqlite3）".into());
    }
    // 先取作品锁，再打开候选作品库：打开会切 WAL，等于一次写操作，另一个
    // 仓库正持有这个作品时不能碰。
    let _lock =
        repository_lock::ArtworkLock::acquire(candidate_path, root, "external-admin", "relocate")
            .map_err(|error| error.user_message())?;
    let expected_version = storage::repository_schema_version(root)?;
    let connection = storage::open_database(&database)?;
    let candidate_artwork_id = read_candidate_artwork_id(&connection)?;
    if candidate_artwork_id != artwork_id {
        return Err(format!(
            "所选文件夹的作品 ID（{candidate_artwork_id}）与作品「{title}」不一致"
        ));
    }
    storage::verify_artwork_version(&connection, expected_version)?;
    drop(connection);

    // 指到同一个文件夹是空操作：锁已取，但不改记录、不动待清理队列，避免把
    // 仍应执行的删除意图丢掉。
    if storage_root_key(old_root) == storage_root_key(&candidate) {
        return Ok(RelocatedArtwork {
            artwork_id: artwork_id.to_owned(),
            title: title.to_owned(),
            from: old_root.to_owned(),
            to: candidate,
        });
    }

    ensure_not_used_by_other_work(root, artwork_id, &candidate)?;

    // 改记录前先处理待清理条目。旧位置还在就尝试重放；旧作品库不再是这个作品的
    // 打开目标，剩余条目随旧文件夹一起废弃。候选作品库自己的队列**保留**：队列
    // 存的是随作品根解析的逻辑路径，作品改登记到这个文件夹后仍指向同一批文件，
    // 丢弃反而会丢掉删除意图（典型是恢复备份后批量重新定位）。
    if Path::new(old_root).is_dir() {
        replay_pending_cleanup(root, Path::new(old_root), artwork_id);
    }

    let mut connection = storage::open_repository(root)?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    discard_stale_external_cleanup(&transaction, &candidate, "作品已定位到这个文件夹")?;
    // 旧位置指向的「清理受管数据」条目跑不了也不该留着：改到新位置后它仍按旧
    // 路径删除，旧目录以后若被重新导入，就会删掉新认领的作品数据。丢弃并记日志。
    discard_stale_external_cleanup(&transaction, old_root, "作品已改到新位置")?;
    let updated = transaction
        .execute(
            "UPDATE artworks SET storage_root = ?1, updated_ms = ?2 WHERE id = ?3",
            rusqlite::params![candidate, storage::now_ms()?, artwork_id],
        )
        .map_err(storage::database_error)?;
    if updated != 1 {
        // 重放删除发生在这之前，不能说“什么都没动”。
        return Err(format!("作品记录已不存在；{UNCHANGED_RECORD_NOTE}。"));
    }
    transaction.commit().map_err(storage::database_error)?;
    storage::invalidate_artwork_roots(root);
    Ok(RelocatedArtwork {
        artwork_id: artwork_id.to_owned(),
        title: title.to_owned(),
        from: old_root.to_owned(),
        to: candidate,
    })
}

fn ensure_not_used_by_other_work(
    root: &Path,
    artwork_id: &str,
    candidate: &str,
) -> Result<(), String> {
    let connection = storage::open_repository(root)?;
    let mut statement = connection
        .prepare(
            "SELECT id, storage_root FROM artworks
              WHERE storage_root IS NOT NULL AND id <> ?1",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([artwork_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    for (other_id, other_root) in rows {
        ensure_distinct_location(artwork_id, candidate, &other_id, &other_root)?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct CandidateArtwork {
    artwork_id: String,
    directory: PathBuf,
    version: Option<i64>,
}

/// 读取作品库里的 `artwork_meta.artwork_id`，用于配对；不校验期望值。
fn read_candidate_artwork_id(connection: &Connection) -> Result<String, String> {
    let identity: Option<String> = connection
        .query_row(
            "SELECT value FROM artwork_meta WHERE key = 'artwork_id'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage::database_error)?;
    identity.ok_or_else(|| "作品库缺少 artwork_meta 身份记录".to_owned())
}

/// 读不到版本时返回 `None`：扫描阶段只用于跳过明显不匹配的候选，真正的版本校验
/// 在取到作品根锁之后用 [`storage::verify_artwork_version`] 完成。
fn read_candidate_schema_version(connection: &Connection) -> Option<i64> {
    connection
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM artwork_meta WHERE key = 'schema_version'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .ok()
}

fn scan_candidate_directories(
    directory: &Path,
) -> Result<(Vec<CandidateArtwork>, Vec<UnreadableCandidate>), String> {
    let mut candidates = Vec::new();
    let mut unreadable = Vec::new();
    let entries = fs::read_dir(directory)
        .map_err(|error| format!("无法读取所选文件夹：{error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("无法读取所选文件夹项：{error}"))?;
    for entry in entries {
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("无法读取文件夹项属性：{error}"))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            continue;
        }
        let database = path.join(storage::ARTWORK_DATABASE_NAME);
        if !database.is_file() {
            continue;
        }
        // 每个候选只开一次连接：身份与版本都从这同一个连接里读。
        let connection = match storage::open_database(&database) {
            Ok(connection) => connection,
            Err(error) => {
                log::warn!(
                    "批量重新定位跳过无法打开的作品库：{}：{error}",
                    display_path(&database)
                );
                unreadable.push(UnreadableCandidate {
                    path: display_path(&path),
                    reason: error.to_string(),
                });
                continue;
            }
        };
        let artwork_id = match read_candidate_artwork_id(&connection) {
            Ok(artwork_id) => artwork_id,
            Err(error) => {
                log::warn!(
                    "批量重新定位跳过无法识别身份的作品库：{}：{error}",
                    display_path(&database)
                );
                unreadable.push(UnreadableCandidate {
                    path: display_path(&path),
                    reason: format!("作品库缺少可识别的身份：{error}"),
                });
                continue;
            }
        };
        let version = read_candidate_schema_version(&connection);
        candidates.push(CandidateArtwork {
            artwork_id,
            directory: path.clone(),
            version,
        });
    }
    Ok((candidates, unreadable))
}

/// 统计候选目录与显示路径时保持与导入侧同一套校验：绝对、非设备、非盘根、
/// 不在仓库目录内。调用方先把目录规范化，避免 junction 让校验与写入看到不同路径。
fn validate_candidate_directory_root(root: &Path, directory: &str) -> Result<(), String> {
    storage::validate_storage_root_candidate(root, directory, "重新定位")?;
    if !Path::new(directory).is_dir() {
        return Err("所选作品文件夹不存在或不是文件夹".into());
    }
    Ok(())
}

/// 把用户选择的目录解析成规范路径；不存在时给出与界面一致的原因。
fn canonical_candidate_directory(directory: &Path) -> Result<String, String> {
    if !directory.is_dir() {
        return Err("所选作品文件夹不存在或不是文件夹".into());
    }
    let canonical = directory
        .canonicalize()
        .map_err(|error| format!("无法解析作品文件夹路径：{error}"))?;
    Ok(display_path(&canonical))
}

fn checkpoint_artwork_database(artwork_root: &Path, artwork_id: &str) -> Result<(), String> {
    let connection = storage::open_database(&artwork_root.join(storage::ARTWORK_DATABASE_NAME))?;
    let (busy, _log, _checkpointed): (i64, i64, i64) = connection
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(storage::database_error)?;
    if busy != 0 {
        return Err(format!("作品 {artwork_id} 的作品库仍有活动连接，无法复制"));
    }
    Ok(())
}

fn copy_and_verify_file(
    source: &Path,
    destination: &Path,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let mut input = fs::File::open(source).map_err(|error| format!("无法读取作品文件：{error}"))?;
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|error| format!("无法创建目标文件：{error}"))?;
    let mut buffer = vec![0_u8; 256 * 1024];
    loop {
        if cancelled() {
            return Err("转到库内已取消".to_owned());
        }
        let read = input
            .read(&mut buffer)
            .map_err(|error| format!("无法读取作品文件：{error}"))?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buffer[..read])
            .map_err(|error| format!("复制作品文件失败：{error}"))?;
    }
    output
        .sync_all()
        .map_err(|error| format!("无法同步目标文件：{error}"))?;
    drop(output);
    let source_digest = digest_file(source, cancelled)?;
    let target_digest = digest_file(destination, cancelled)?;
    if source_digest != target_digest {
        return Err(format!(
            "复制后的文件校验失败：{}",
            display_path(destination)
        ));
    }
    Ok(())
}

fn digest_file(path: &Path, cancelled: &dyn Fn() -> bool) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|error| format!("无法读取文件：{error}"))?;
    let mut buffer = vec![0_u8; 256 * 1024];
    let mut digest = crate::digest::SamplingDigest::new();
    loop {
        if cancelled() {
            return Err("转到库内已取消".to_owned());
        }
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("无法读取文件：{error}"))?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    let size = file
        .metadata()
        .map_err(|error| format!("无法读取文件属性：{error}"))?
        .len();
    let (sha256, _sample) = digest.finish(size);
    Ok(sha256)
}

/// 受管载荷清单与总字节数。转到库内要用同一份清单做空间复核与复制，避免两次
/// 枚举之间出现差异时复制到清单外的东西。
fn managed_payload_files_and_bytes(artwork_root: &Path) -> Result<(Vec<PathBuf>, u64), String> {
    let files = storage::managed_payload_files(artwork_root)?;
    let bytes = files.iter().try_fold(0_u64, |total, path| {
        let size = path
            .metadata()
            .map_err(|error| format!("无法读取作品文件大小：{error}"))?
            .len();
        total
            .checked_add(size)
            .ok_or_else(|| "作品总大小超出支持范围".to_owned())
    })?;
    Ok((files, bytes))
}

fn verify_artwork_copy(root: &Path, artwork_root: &Path, artwork_id: &str) -> Result<(), String> {
    let database = artwork_root.join(storage::ARTWORK_DATABASE_NAME);
    let connection = storage::open_database(&database)
        .map_err(|error| format!("复制后的作品库无法打开：{error}"))?;
    let check: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|error| format!("复制后的作品库校验失败：{error}"))?;
    if check != "ok" {
        return Err(format!("复制后的作品库校验失败：{check}"));
    }
    storage::verify_artwork_meta(&connection, artwork_id)
        .map_err(|error| format!("复制后的作品库身份不符：{error}"))?;
    // 版本以根库为准，不硬编码 v7：换版本时这里不该先一步拒绝。
    storage::verify_artwork_version(&connection, storage::repository_schema_version(root)?)
        .map_err(|error| format!("复制后的作品库版本不符：{error}"))
}

fn replay_pending_cleanup(root: &Path, artwork_root: &Path, artwork_id: &str) {
    let Ok(ids) = pending_cleanup_ids(artwork_root) else {
        return;
    };
    if ids.is_empty() {
        return;
    }
    match cleanup::run(root, &ids) {
        Ok(report) => {
            if !report.failures.is_empty() {
                log::warn!(
                    "作品 {artwork_id} 的待清理条目有 {} 项未能重放，改位置前将丢弃",
                    report.failures.len()
                );
            }
        }
        Err(error) => log::warn!("作品 {artwork_id} 的待清理条目无法重放，改位置前将丢弃：{error}"),
    }
}

fn replay_and_discard_pending(
    root: &Path,
    artwork_root: &Path,
    artwork_id: &str,
) -> Result<(), String> {
    let ids = pending_cleanup_ids(artwork_root)?;
    if ids.is_empty() {
        return Ok(());
    }
    let report = cleanup::run(root, &ids).map_err(|error| {
        format!("无法在改位置前处理作品的待清理条目（条目仍在队列，可重试）：{error}")
    })?;
    if let Some(failure) = report.failures.first() {
        // 删不掉的条目还留在作品库队列里。此时丢弃会连删除意图一起丢掉，
        // 留下再也重试不了的孤儿文件，所以直接中止，让用户先处理占用。
        return Err(format!(
            "作品「{artwork_id}」有 {} 条待清理条目删不掉（{}：{}）；\
             已先删除 {} 条，其余仍在队列里，请关闭占用该文件夹的程序后重试",
            report.failures.len(),
            failure.path,
            failure.error,
            report.cleaned_count
        ));
    }
    discard_artwork_cleanup_queue(root, artwork_root, artwork_id)
}

/// 丢弃某作品库里的全部待清理条目。逻辑路径会随 `storage_root` 改变而改变，
/// 留在队列里会在新位置删错文件；丢弃是 §15.6 允许的兜底。
fn discard_artwork_cleanup_queue(
    root: &Path,
    artwork_root: &Path,
    artwork_id: &str,
) -> Result<(), String> {
    let database = artwork_root.join(storage::ARTWORK_DATABASE_NAME);
    let connection = storage::open_database(&database)?;
    storage::verify_artwork_meta(&connection, artwork_id)?;
    // 版本以根库为准，不硬编码 v7。
    storage::verify_artwork_version(&connection, storage::repository_schema_version(root)?)?;
    let removed = connection
        .execute("DELETE FROM pending_file_cleanup", [])
        .map_err(storage::database_error)?;
    if removed > 0 {
        log::info!("作品 {artwork_id} 改位置前丢弃了 {removed} 条待清理条目");
    }
    Ok(())
}

fn pending_cleanup_ids(artwork_root: &Path) -> Result<Vec<String>, String> {
    let connection = storage::open_database(&artwork_root.join(storage::ARTWORK_DATABASE_NAME))?;
    let mut statement = connection
        .prepare("SELECT id FROM pending_file_cleanup ORDER BY created_ms, id")
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, fs};

    use super::*;
    use crate::app::command_runtime::{CommandError, CommandErrorKind};
    use crate::library::test_support::SplitFixture;

    /// 打开作品库失败时保留原始分类：临时占用可重试，版本不符是仓库失效；
    /// 不能被「转到库内前必须……」里的「必须」判成输入错误。
    fn assert_move_error_class(
        error: storage::ClassifiedError,
        kind: CommandErrorKind,
        code: &str,
    ) {
        let message = error.message().to_owned();
        let error = CommandError::from(error);
        assert_eq!(error.kind, kind, "{message}");
        assert_eq!(error.code, code, "{message}");
    }

    fn import_external(root: &Path, directory: &Path) -> String {
        let title = directory
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap();
        let tree = crate::library::import_artwork_and_list(root, None, directory, false).unwrap();
        tree.nodes
            .iter()
            .find(|node| node.kind == "artwork" && node.title == title)
            .map(|node| node.id.clone())
            .expect("导入后应有作品")
    }

    fn stored_root(root: &Path, artwork_id: &str) -> Option<String> {
        storage::open_repository(root)
            .unwrap()
            .query_row(
                "SELECT storage_root FROM artworks WHERE id = ?1",
                [artwork_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn batch_relocation_pairs_by_identity_and_rewrites_storage_root() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("old disk").join("Piece");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);

        let new_parent = fixture._directory.path().join("new disk");
        fs::create_dir_all(&new_parent).unwrap();
        fs::rename(&external, new_parent.join("Piece")).unwrap();

        let report = relocate_external_artworks_by_directory(&fixture.root, &new_parent).unwrap();
        assert_eq!(report.relocated.len(), 1);
        assert!(report.failed.is_empty());
        assert!(report.unmatched_candidates.is_empty());
        let new_root = new_parent.join("Piece");
        assert_eq!(
            stored_root(&fixture.root, &artwork_id).as_deref(),
            Some(display_path(&new_root.canonicalize().unwrap()).as_str())
        );
        // 改完即可正常打开作品库。
        let handle = storage::ArtworkHandle::new(&fixture.root, &artwork_id).unwrap();
        assert!(handle.is_external());
        handle.open().unwrap();
    }

    #[test]
    fn batch_relocation_reports_offline_artworks_without_matching_folder() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("gone disk").join("Piece");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);
        fs::remove_dir_all(external.parent().unwrap()).unwrap();

        let empty_parent = fixture._directory.path().join("empty");
        fs::create_dir_all(&empty_parent).unwrap();
        let report = relocate_external_artworks_by_directory(&fixture.root, &empty_parent).unwrap();
        assert_eq!(report.candidate_count, 0);
        assert_eq!(report.relocated.len(), 0);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].artwork_id, artwork_id);
    }

    /// 改 `storage_root` 之前要处理该作品的待清理条目：旧位置指向的
    /// `external_directory` 已经无法按新位置解释，必须丢弃并记日志。留着它，用户
    /// 以后把旧目录重新导入一次，「重试清理」就会删掉新认领的作品数据。
    #[test]
    fn relocation_discards_a_cleanup_entry_pointing_at_the_old_root() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("old disk").join("Piece");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);
        let old_root = display_path(&external.canonicalize().unwrap());
        {
            let mut connection = storage::open_repository(&fixture.root).unwrap();
            let transaction = connection.transaction().unwrap();
            cleanup::enqueue_external_directory(&transaction, &old_root, &artwork_id, "test:stale")
                .unwrap();
            transaction.commit().unwrap();
        }

        let new_parent = fixture._directory.path().join("new disk");
        fs::create_dir_all(&new_parent).unwrap();
        fs::rename(&external, new_parent.join("Piece")).unwrap();
        relocate_external_artworks_by_directory(&fixture.root, &new_parent).unwrap();

        let connection = storage::open_repository(&fixture.root).unwrap();
        let remaining: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM pending_file_cleanup WHERE path_kind = ?1",
                [cleanup::EXTERNAL_DIRECTORY],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0, "改位置后旧目录的清理条目必须丢弃");
    }

    #[test]
    fn relocation_refuses_a_folder_belonging_to_another_artwork() {
        let fixture = SplitFixture::new();
        let first = fixture._directory.path().join("first disk").join("First");
        let second = fixture._directory.path().join("second disk").join("Second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let first_id = import_external(&fixture.root, &first);
        import_external(&fixture.root, &second);

        let error = relocate_external_artwork(&fixture.root, &first_id, &second).unwrap_err();
        assert!(error.contains("不一致"), "必须按作品库身份配对：{error}");
    }

    #[test]
    fn move_to_internal_copies_payload_and_cleans_only_managed_data() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("usb").join("Piece");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);
        fs::create_dir_all(external.join("snapshots")).unwrap();
        fs::write(external.join("snapshots/node.lbc"), b"payload").unwrap();
        fs::write(external.join("notes.txt"), b"user notes").unwrap();

        let report =
            move_external_artwork_to_internal(&fixture.root, &artwork_id, || false).unwrap();
        assert_eq!(report.artwork_id, artwork_id);
        assert!(!report.cleanup_pending, "源文件夹的受管条目应立即清理");
        assert_eq!(stored_root(&fixture.root, &artwork_id), None);

        let target = storage::artwork_directory(&fixture.root, &artwork_id).unwrap();
        assert!(target.join(storage::ARTWORK_DATABASE_NAME).is_file());
        assert!(target.join("snapshots/node.lbc").is_file());
        assert!(!target.join("notes.txt").exists(), "用户文件不进库内");

        // 源文件夹只清受管条目：用户文件留下，作品库与快照已删除。
        assert!(external.join("notes.txt").is_file());
        assert!(!external.join(storage::ARTWORK_DATABASE_NAME).exists());
        assert!(!external.join("snapshots/node.lbc").exists());

        let handle = storage::ArtworkHandle::new(&fixture.root, &artwork_id).unwrap();
        assert!(!handle.is_external());
        handle.open().unwrap();
    }

    #[test]
    fn move_to_internal_removes_a_source_folder_with_only_managed_data() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("usb").join("Clean");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);

        let report =
            move_external_artwork_to_internal(&fixture.root, &artwork_id, || false).unwrap();
        assert!(!report.cleanup_pending, "只剩受管数据时应一次清空");
        assert!(
            !external.exists(),
            "受管数据清完后，源文件夹（包括作品锁）应被移除"
        );
    }

    #[test]
    fn move_to_internal_cancels_without_changing_the_record() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("usb").join("Cancel");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);
        let before = stored_root(&fixture.root, &artwork_id);

        let error = move_external_artwork_to_internal(&fixture.root, &artwork_id, || true)
            .expect_err("取消后不应继续改记录");
        assert!(error.contains("已取消"));
        // 重放删除发生在复制之前：取消时不能再说“未做任何改动”。
        assert!(!error.contains("未做任何改动"), "{error}");
        assert!(error.contains("作品记录未改动"), "{error}");
        assert_eq!(stored_root(&fixture.root, &artwork_id), before);
        assert!(external.join(storage::ARTWORK_DATABASE_NAME).is_file());
        assert!(!fixture.root.join("artworks").join(&artwork_id).exists());
    }

    /// 待清理条目删不掉时必须在复制前中止：丢弃队列会连删除意图一起丢掉，
    /// 留下再也重试不了的孤儿文件。
    #[test]
    fn move_to_internal_aborts_when_a_cleanup_entry_cannot_be_deleted() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("usb").join("Stuck");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);
        {
            let connection =
                storage::open_database(&external.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
            // 作品库队列不允许目录条目：这是一条永远删不掉的条目，用来验证中止路径。
            connection
                .execute(
                    "INSERT INTO pending_file_cleanup (id, path_kind, path, reason, created_ms)
                     VALUES (?1, 'repository_directory', ?2, 'test', 0)",
                    rusqlite::params![storage::new_id(), format!("artworks/{artwork_id}")],
                )
                .unwrap();
        }
        let before = stored_root(&fixture.root, &artwork_id);

        let error = move_external_artwork_to_internal(&fixture.root, &artwork_id, || false)
            .expect_err("删不掉的条目应中止操作");
        assert!(error.contains("删不掉"), "{error}");
        assert_eq!(stored_root(&fixture.root, &artwork_id), before);
        assert!(
            !fixture.root.join("artworks").join(&artwork_id).exists(),
            "中止时不能留下库内目标目录"
        );
        let connection =
            storage::open_database(&external.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
        let remaining: i64 = connection
            .query_row("SELECT COUNT(*) FROM pending_file_cleanup", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(remaining, 1, "删不掉的条目必须留在队列里可重试");
    }

    /// 盘插错时同一个路径下可能是另一个作品的数据：必须在动源文件之前按作品库身份
    /// 拒绝。否则会按“这个作品”的名义重放并丢弃那个作品的清理队列，再 checkpoint
    /// 它的作品库——源侧这些改动不可逆，而随后才在校验副本身份时失败。
    #[test]
    fn move_to_internal_refuses_a_folder_belonging_to_another_artwork() {
        let fixture = SplitFixture::new();
        let first = fixture._directory.path().join("first disk").join("First");
        let second = fixture._directory.path().join("second disk").join("Second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let first_id = import_external(&fixture.root, &first);
        let second_id = import_external(&fixture.root, &second);

        // second 有一个待清理条目，指向它自己文件夹里的文件。
        fs::create_dir_all(second.join("snapshots")).unwrap();
        let second_orphan = second.join("snapshots/orphan.lbc");
        fs::write(&second_orphan, b"orphan").unwrap();
        {
            let mut connection =
                storage::open_database(&second.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
            let transaction = connection.transaction().unwrap();
            cleanup::enqueue_repository_file(
                &transaction,
                &format!("artworks/{second_id}/snapshots/orphan.lbc"),
                "test:orphan",
            )
            .unwrap();
            transaction.commit().unwrap();
        }
        // 换盘后 first 的位置上是 second 的作品库。
        fs::copy(
            second.join(storage::ARTWORK_DATABASE_NAME),
            first.join(storage::ARTWORK_DATABASE_NAME),
        )
        .unwrap();
        let before = stored_root(&fixture.root, &first_id);

        let error = move_external_artwork_to_internal(&fixture.root, &first_id, || false)
            .expect_err("文件夹里是另一个作品的数据时不允许动源文件");
        assert!(error.contains("身份不匹配"), "{error}");
        assert!(error.contains("未做任何改动"), "{error}");
        assert_eq!(stored_root(&fixture.root, &first_id), before);
        assert!(!fixture.root.join("artworks").join(&first_id).exists());
        assert!(
            second_orphan.is_file(),
            "拒绝时不能替另一个作品执行它的待清理条目"
        );
        let remaining: i64 = storage::open_database(&second.join(storage::ARTWORK_DATABASE_NAME))
            .unwrap()
            .query_row("SELECT COUNT(*) FROM pending_file_cleanup", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(remaining, 1, "拒绝时不能清空另一个作品的清理队列");
    }

    /// 回滚删不掉目标目录时不能再说「库内目标目录已移除」：残留会挡住下一次重试
    /// （`artworks/<id>/` 非空），用户按原话去查会找不到任何东西。
    #[test]
    fn move_to_internal_reports_a_target_it_could_not_remove() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("usb").join("Blocked");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);
        // Unix 允许删除仍被打开的文件，造不出同样的失败。
        let probe = fixture._directory.path().join("blocking-probe");
        fs::write(&probe, b"probe").unwrap();
        let Ok(_probe_handle) = crate::platform::test_support::open_blocking_deletion(&probe)
        else {
            return;
        };

        let target = fixture.root.join("artworks").join(&artwork_id);
        let blocker = RefCell::new(None);
        let error = move_external_artwork_to_internal(&fixture.root, &artwork_id, || {
            if blocker.borrow().is_none() {
                // 目标目录在复制开始前已经创建：放一个占住的文件，回滚必然删不掉它。
                let stuck = target.join("blocked-by-another-process.tmp");
                fs::write(&stuck, b"busy").unwrap();
                *blocker.borrow_mut() =
                    crate::platform::test_support::open_blocking_deletion(&stuck).ok();
            }
            true
        })
        .expect_err("取消后不应继续改记录");

        assert!(error.contains("已取消"), "{error}");
        assert!(error.contains("库内目标目录未能移除"), "{error}");
        assert!(error.contains("残留"), "{error}");
        assert!(
            !error.contains("库内目标目录已移除"),
            "删不掉时不能再说已移除：{error}"
        );
        assert!(error.contains("作品记录未改动"), "{error}");
        assert!(target.is_dir(), "删不掉的目录必须如实留在库内");
        drop(blocker);
    }

    /// 受管条目部分删不掉时不能报成功：作品库是最后删的条目，它删掉不等于全部删掉。
    /// 这时结算队列会丢掉删除意图，留下的文件再也不会被重试。
    #[test]
    fn move_to_internal_keeps_the_queue_when_part_of_the_cleanup_fails() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("usb").join("Partial");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);
        // `temp/` 不进复制清单，但属于受管条目：只让它删不掉，就能造出“作品库已删、
        // 别的受管目录没删掉”的部分失败。
        fs::create_dir_all(external.join("temp")).unwrap();
        let stuck = external.join("temp/scratch.bin");
        fs::write(&stuck, b"scratch").unwrap();
        let handle = match crate::platform::test_support::open_blocking_deletion(&stuck) {
            Ok(handle) => handle,
            // Unix 允许删除仍被打开的文件，造不出同样的失败。
            Err(_) => return,
        };

        let report =
            move_external_artwork_to_internal(&fixture.root, &artwork_id, || false).unwrap();
        assert!(report.cleanup_pending, "部分失败必须报“仍在队列”");
        let error = report.cleanup_error.expect("部分失败必须带上原因");
        assert!(error.contains("无法删除"), "{error}");
        assert_eq!(
            stored_root(&fixture.root, &artwork_id),
            None,
            "记录已改到库内"
        );
        assert!(stuck.is_file(), "删不掉的受管文件仍在源文件夹");

        // 队列条目留着才能重试；此时它是外部条目，只能凭显式 id 执行。
        let pending = cleanup::list_pending(&fixture.root).unwrap();
        let entry = pending
            .iter()
            .find(|entry| entry.path_kind == cleanup::EXTERNAL_DIRECTORY)
            .expect("部分失败时清理条目必须留在队列里");
        assert!(
            entry
                .last_error
                .as_deref()
                .is_some_and(|error| error.contains("无法删除")),
            "{:?}",
            entry.last_error
        );

        drop(handle);
        let retried = cleanup::run(&fixture.root, std::slice::from_ref(&entry.id)).unwrap();
        assert!(retried.failures.is_empty());
        assert!(!external.exists(), "重试后源文件夹应被清空并移除");
    }

    #[test]
    fn management_list_opens_each_work_and_classifies_offline_entries() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("usb").join("Piece");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);
        let details = list_external_artworks(&fixture.root).unwrap();
        let entry = details
            .iter()
            .find(|entry| entry.artwork_id == artwork_id)
            .expect("外置作品应出现在管理列表里");
        assert_eq!(entry.state, ExternalArtworkState::Ready);
        assert!(entry.trashed == false);
        assert!(entry.managed_bytes.is_some());

        fs::remove_dir_all(external.parent().unwrap()).unwrap();
        let details = list_external_artworks(&fixture.root).unwrap();
        let entry = details
            .iter()
            .find(|entry| entry.artwork_id == artwork_id)
            .unwrap();
        assert_eq!(entry.state, ExternalArtworkState::Offline);
        assert!(entry.managed_bytes.is_none());
    }

    #[test]
    fn management_list_reports_a_folder_without_database_as_offline() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("usb").join("Piece");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);
        fs::remove_file(external.join(storage::ARTWORK_DATABASE_NAME)).unwrap();

        let details = list_external_artworks(&fixture.root).unwrap();
        let entry = details
            .iter()
            .find(|entry| entry.artwork_id == artwork_id)
            .expect("外置作品应出现在管理列表里");
        assert_eq!(entry.state, ExternalArtworkState::Offline);
        assert!(
            entry
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("作品库不在")),
            "离线原因要指向作品库而不是泛泛的损坏：{:?}",
            entry.detail
        );
        assert!(entry.managed_bytes.is_none());
    }

    /// 打不开但拿不到结论（例如作品库被另一个进程占用）不能报成“损坏”：
    /// 用户看到红色“损坏”会以为数据坏了，实际只是暂时读不到。
    #[test]
    fn unknown_open_errors_are_not_classified_as_corrupt() {
        assert_eq!(
            classify_open_error("作品数据库操作失败：database is locked"),
            ExternalArtworkState::Unavailable
        );
        assert_eq!(
            classify_open_error("作品数据库操作失败：unable to open database file"),
            ExternalArtworkState::Unavailable
        );
        assert_eq!(
            classify_open_error("作品数据库操作失败：database disk image is malformed"),
            ExternalArtworkState::Corrupt
        );
        assert_eq!(
            classify_open_error("作品数据库操作失败：file is not a database"),
            ExternalArtworkState::Corrupt
        );
    }

    /// “文件夹还在、作品库没了”也要能被批量重新定位修好：离线判定是作品根与
    /// 作品库都在，不是只看目录。
    #[test]
    fn batch_relocation_repairs_a_working_folder_without_database() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("old disk").join("Piece");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);

        // 旧位置只剩下文件夹；新位置放一份能打开的作品库（模拟换盘或备份恢复）。
        let new_parent = fixture._directory.path().join("new disk");
        let new_root = new_parent.join("Piece");
        fs::create_dir_all(&new_root).unwrap();
        fs::copy(
            external.join(storage::ARTWORK_DATABASE_NAME),
            new_root.join(storage::ARTWORK_DATABASE_NAME),
        )
        .unwrap();
        fs::remove_file(external.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
        assert!(external.is_dir(), "旧文件夹仍在，只是作品库不在");

        let report = relocate_external_artworks_by_directory(&fixture.root, &new_parent).unwrap();
        assert_eq!(report.relocated.len(), 1, "{:?}", report.failed);
        assert_eq!(
            stored_root(&fixture.root, &artwork_id).as_deref(),
            Some(display_path(&new_root.canonicalize().unwrap()).as_str())
        );
    }

    /// 候选作品库自己的待清理条目要留下：队列里的逻辑路径随作品根解析，改登记
    /// 到这个文件夹后仍指向同一批文件，丢弃会丢掉删除意图。
    #[test]
    fn relocation_keeps_the_candidate_cleanup_queue() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("old disk").join("Piece");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);

        let new_parent = fixture._directory.path().join("new disk");
        let new_root = new_parent.join("Piece");
        fs::create_dir_all(&new_parent).unwrap();
        fs::rename(&external, &new_root).unwrap();
        {
            let connection =
                storage::open_database(&new_root.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
            connection
                .execute(
                    "INSERT INTO pending_file_cleanup (id, path_kind, path, reason, created_ms)
                     VALUES (?1, 'repository_file', ?2, 'test', 0)",
                    rusqlite::params![
                        storage::new_id(),
                        format!("artworks/{artwork_id}/snapshots/orphan.lbc")
                    ],
                )
                .unwrap();
        }

        relocate_external_artworks_by_directory(&fixture.root, &new_parent).unwrap();

        let connection =
            storage::open_database(&new_root.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
        let remaining: i64 = connection
            .query_row("SELECT COUNT(*) FROM pending_file_cleanup", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(remaining, 1, "候选作品库的待清理条目不能被丢弃");
    }

    /// 批量重新定位不能静默跳过读不出来的候选：坏库与无身份库要单独列出来，
    /// 与「配不上」和「无关目录」区分开，否则用户只看到 `candidate_count` 变小。
    #[test]
    fn batch_relocation_reports_unreadable_candidates() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("offline disk").join("Piece");
        fs::create_dir_all(&external).unwrap();
        import_external(&fixture.root, &external);
        fs::remove_dir_all(&external).unwrap();

        let parent = fixture._directory.path().join("backup");
        fs::create_dir_all(&parent).unwrap();
        let corrupt = parent.join("corrupt");
        fs::create_dir_all(&corrupt).unwrap();
        fs::write(
            corrupt.join(storage::ARTWORK_DATABASE_NAME),
            b"not a database",
        )
        .unwrap();
        let anonymous = parent.join("anonymous");
        fs::create_dir_all(&anonymous).unwrap();
        {
            let connection =
                storage::create_database(&anonymous.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
            connection
                .execute("CREATE TABLE unrelated (value TEXT)", [])
                .unwrap();
        }
        // 没有作品库的普通目录不是候选，也不该被误报成「坏库」。
        let unrelated = parent.join("notes");
        fs::create_dir_all(&unrelated).unwrap();
        fs::write(unrelated.join("notes.txt"), b"notes").unwrap();

        let report = relocate_external_artworks_by_directory(&fixture.root, &parent).unwrap();

        assert_eq!(report.candidate_count, 0);
        assert_eq!(
            report.failed.len(),
            1,
            "离线作品仍要按「没配上」单列：{:?}",
            report.failed
        );
        assert_eq!(report.unreadable_candidates.len(), 2);
        let corrupt_entry = report
            .unreadable_candidates
            .iter()
            .find(|candidate| candidate.path.ends_with("corrupt"))
            .expect("坏库要出现在读不出来的候选里");
        assert!(
            corrupt_entry.reason.contains("not a database"),
            "{:?}",
            report.unreadable_candidates
        );
        let anonymous_entry = report
            .unreadable_candidates
            .iter()
            .find(|candidate| candidate.path.ends_with("anonymous"))
            .expect("无身份库要出现在读不出来的候选里");
        assert!(
            anonymous_entry.reason.contains("缺少可识别的身份"),
            "{:?}",
            report.unreadable_candidates
        );
        assert!(
            report
                .unmatched_candidates
                .iter()
                .all(|path| !path.contains("notes")),
            "没有作品库的目录不是候选：{:?}",
            report.unmatched_candidates
        );
    }

    /// 源作品库由更新版本创建：打开失败是仓库失效，文案里的「必须」不该把它
    /// 判成用户输入问题。
    #[test]
    fn move_to_internal_reports_an_older_database_as_repository_invalid() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("usb").join("Older");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);
        {
            let connection =
                storage::open_database(&external.join(storage::ARTWORK_DATABASE_NAME)).unwrap();
            connection
                .execute(
                    "UPDATE artwork_meta SET value = '6' WHERE key = 'schema_version'",
                    [],
                )
                .unwrap();
        }

        let error = move_external_artwork_to_internal(&fixture.root, &artwork_id, || false)
            .expect_err("版本不符必须中止在动源文件之前");
        assert!(error.contains("必须能按这个作品打开作品库"), "{error}");
        assert!(error.contains("尚未升级"), "{error}");
        assert_move_error_class(error, CommandErrorKind::Repository, "repository_invalid");
        assert!(external.join(storage::ARTWORK_DATABASE_NAME).is_file());
    }

    /// 另一个进程正持有源作品库时，这是一次可重试的占用，不是「操作失败」。
    /// `repository_busy` 让管理页与重试策略知道等一会儿再来，而不是把作品判成损坏。
    ///
    /// 走的是真实打开路径，因此会等满 `busy_timeout`（5 秒）才失败；这是断言
    /// 「占用被识别为可重试」的代价，不用桩替换。
    #[test]
    fn move_to_internal_reports_a_locked_database_as_busy() {
        let fixture = SplitFixture::new();
        let external = fixture._directory.path().join("usb").join("Locked");
        fs::create_dir_all(&external).unwrap();
        let artwork_id = import_external(&fixture.root, &external);
        let database = external.join(storage::ARTWORK_DATABASE_NAME);
        let holder = Connection::open(&database).unwrap();
        holder
            .execute_batch("PRAGMA journal_mode = DELETE; BEGIN EXCLUSIVE;")
            .unwrap();

        let error = move_external_artwork_to_internal(&fixture.root, &artwork_id, || false)
            .expect_err("作品库被独占时必须中止");
        holder.execute_batch("ROLLBACK;").unwrap();
        assert!(
            error.contains("database is locked"),
            "必须是数据库占用造成的失败：{error}"
        );
        assert_move_error_class(error, CommandErrorKind::Busy, "repository_busy");
    }
}
