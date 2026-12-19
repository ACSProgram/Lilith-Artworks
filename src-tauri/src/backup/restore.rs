use std::{
    collections::HashMap,
    fs::{self, File},
    path::{Path, PathBuf},
    time::Instant,
};

use tempfile::NamedTempFile;

use crate::error::{keys, AppError};
use crate::i18n::{UiKey, UiText};
use crate::{
    cancel::CancelToken,
    cleanup, history,
    platform::path::display_path,
    preview,
    storage::{self, ArtworkHandle},
};

use super::chunk_file::{ChunkFile, ChunkFileDelta, ChunkStore, ChunkTask, ChunkWriteOptions};

/// A materialization chain resolved into a chunk store.
///
/// Resolution never writes intermediate snapshots: each hop only appends the
/// delta payload to the store and rewrites the chunk layout, so the cost follows
/// the changed bytes of the chain instead of `chain length × file size`. Callers
/// destructure the chain, create a reader from the store, and every read path
/// verifies chunk digests and the whole-file digest.
struct ResolvedChain {
    layout: ChunkFile,
    store: ChunkStore<'static>,
    /// Chain nodes, including the starting snapshot. Chain resolution reports
    /// progress against this dimension; the export phase afterwards reports
    /// logical bytes instead, because that is what the caller can size a bar by.
    steps: u64,
}

pub(crate) fn restore(
    root: &Path,
    artwork_id: &str,
    history_id: &str,
    output_path: &str,
    cancel: &CancelToken,
    progress: impl Fn(UiKey, u64, u64),
) -> Result<String, AppError> {
    ensure_not_cancelled(cancel)?;
    let handle = ArtworkHandle::new(root, artwork_id)?;
    let started = Instant::now();
    let output = validate_output_path(root, output_path)?;
    let output_parent = output
        .parent()
        .ok_or_else(|| AppError::invalid_input(keys::errors::backup::restore::RESTORE))?;
    let ResolvedChain {
        layout,
        mut store,
        steps,
    } = resolve_chain(
        &handle,
        history_id,
        keys::progress::restore::CALCULATING_NODES,
        cancel,
        &progress,
    )?;
    // 分段耗时：链解析包含打开 snapshot、逐跳解压 delta 并重排块表，与后面的
    // 导出、同步分开记，才能看出恢复是卡在解压还是卡在写盘。
    let resolve_ms = started.elapsed().as_millis();
    let export_started = Instant::now();
    ensure_not_cancelled(cancel)?;
    let mut output_temp = NamedTempFile::new_in(output_parent).map_err(|error| {
        AppError::io(keys::errors::backup::restore::restore::CREATE_RESTORE_OUTPUT_FAILED)
            .with_param("error", error)
    })?;
    let logical_size = layout.logical_size();
    progress(keys::progress::restore::EXPORTING, 0, logical_size);
    {
        // 回调收到的是累计导出字节，可以直接作为进度条的 current。
        let export_progress =
            |processed| progress(keys::progress::restore::EXPORTING, processed, logical_size);
        let task = ChunkTask::new(cancel, Some(&export_progress));
        let mut reader = store.reader();
        layout
            .copy_original(&mut reader, output_temp.as_file_mut(), &task)
            .map_err(|error| {
                AppError::internal(
                    keys::errors::backup::restore::restore::EXPORT_RESTORED_FILE_FAILED,
                )
                .with_text_param("error", &error.text())
            })?;
    }
    let export_ms = export_started.elapsed().as_millis();
    let sync_started = Instant::now();
    output_temp.as_file().sync_all().map_err(|error| {
        AppError::internal(keys::errors::backup::restore::restore::FLUSH_RESTORED_FILE_FAILED)
            .with_param("error", error)
    })?;
    let sync_ms = sync_started.elapsed().as_millis();
    let output_bytes = output_temp
        .as_file()
        .metadata()
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    ensure_not_cancelled(cancel)?;
    let publish_started = Instant::now();
    output_temp.persist_noclobber(&output).map_err(|error| {
        AppError::internal(keys::errors::backup::restore::restore::PUBLISH_RESTORED_FILE_FAILED)
            .with_param("error", error.error)
    })?;
    let publish_ms = publish_started.elapsed().as_millis();
    log::info!(
        "restored history node: history_id={history_id}, chain_steps={steps}, output_bytes={output_bytes}, elapsed_ms={}, resolve_ms={resolve_ms}, export_ms={export_ms}, sync_ms={sync_ms}, publish_ms={publish_ms}, output={}",
        started.elapsed().as_millis(),
        display_path(&output)
    );
    progress(keys::progress::restore::EXPORT_COMPLETE, steps, steps);
    Ok(display_path(&output))
}

/// Rebuilds the reverse delta of a removable intermediate node.
///
/// The removed node sits between `parent` and `child`, so the replacement delta
/// has to reconstruct `parent` from `child`. Both endpoints are resolved through
/// their own chain, and the child only contributes its chunk index: the payload
/// bytes that end up in the new delta are copied straight out of the resolved
/// parent store, which reads the changed chunks instead of materializing either
/// side as a full snapshot.
pub(crate) fn compact_node(
    root: &Path,
    artwork_id: &str,
    history_id: &str,
    cancel: &CancelToken,
    options: ChunkWriteOptions,
    progress: impl Fn(UiKey, u64, u64),
) -> Result<(), AppError> {
    let handle = ArtworkHandle::new(root, artwork_id)?;
    let target = history::compaction_target(&handle, history_id)?;
    // 父节点是检查点时它的 snapshot 永久保留，改接后的子边增量不会被任何读取
    // 路径消费：只改接图，不写文件（与提交路径同一口径）。
    let parent_holds_checkpoint = history::checkpoint_snapshot_holder(&handle, &target.parent_id)?;
    let delta = if parent_holds_checkpoint {
        None
    } else {
        Some(write_reverse_delta(
            &handle,
            &target.child_id,
            &target.parent_id,
            keys::progress::restore::TRACING_RETAINED,
            keys::progress::restore::TRACING_COMPACTED,
            cancel,
            options,
            &progress,
        )?)
    };
    let (delta_relative, delta_size) = delta
        .as_ref()
        .map_or(("", 0_u64), |(relative, size)| (relative.as_str(), *size));
    progress(keys::progress::restore::REWIRING_CHAIN, 1, 1);
    let cleanup_ids = match history::apply_compaction(&handle, &target, delta_relative, delta_size)
    {
        Ok(ids) => ids,
        Err(error) => {
            if !delta_relative.is_empty() {
                if let Ok(path) = handle.resolve(delta_relative) {
                    let _ = fs::remove_file(path);
                }
            }
            return Err(error);
        }
    };
    log::info!(
        "compacted history node: removed={}, parent={}, child={}, new_delta_bytes={delta_size}, format={:?}, queued_cleanup={}",
        target.node_id,
        target.parent_id,
        target.child_id,
        options.format,
        cleanup_ids.len()
    );
    // 被移除节点与旧边占用的文件已在改接事务内入队，提交成功后单遍重放；
    // 失败只留队列可重试，不改变精简的成功语义。
    cleanup::replay(root, &cleanup_ids);
    Ok(())
}

/// Re-extract a node's derived preview from that node's stored content.
///
/// The current work file may have moved on, so the refresh path materializes the
/// requested node into the repository temp directory and lets `preview` read it.
/// Nothing is written back to the graph here; the caller persists the returned
/// payload and any extraction failure simply yields `None`.
pub(crate) fn extract_node_thumbnail(
    root: &Path,
    artwork_id: &str,
    history_id: &str,
    cancel: &CancelToken,
    progress: impl Fn(UiKey, u64, u64),
) -> Result<Option<preview::Thumbnail>, AppError> {
    ensure_not_cancelled(cancel)?;
    let handle = ArtworkHandle::new(root, artwork_id)?;
    let ResolvedChain {
        layout, mut store, ..
    } = resolve_chain(
        &handle,
        history_id,
        keys::progress::restore::CALCULATING_NODES,
        cancel,
        &progress,
    )?;
    ensure_not_cancelled(cancel)?;
    // Use the repository-level temp directory: a crash leaves only a `.tmp*`
    // scratch file, which the startup sweep removes once it is stale.
    let temp_directory = root.join("temp");
    fs::create_dir_all(&temp_directory).map_err(|error| {
        AppError::io(keys::errors::backup::restore::EXTRACT_NODE_THUMBNAIL)
            .with_param("error", error)
    })?;
    let mut materialized = NamedTempFile::new_in(&temp_directory).map_err(|error| {
        AppError::io(
            keys::errors::backup::restore::extract_node_thumbnail::CREATE_THUMBNAIL_TEMP_FAILED,
        )
        .with_param("error", error)
    })?;
    let logical_size = layout.logical_size();
    progress(keys::progress::restore::PREPARING_CONTENT, 0, logical_size);
    {
        let export_progress = |processed| {
            progress(
                keys::progress::restore::PREPARING_CONTENT,
                processed,
                logical_size,
            )
        };
        let task = ChunkTask::new(cancel, Some(&export_progress));
        let mut reader = store.reader();
        layout
            .copy_original(&mut reader, materialized.as_file_mut(), &task)
            .map_err(|error| {
                AppError::io(
                    keys::errors::backup::restore::extract_node_thumbnail::READ_NODE_CONTENT_FAILED,
                )
                .with_text_param("error", &error.text())
            })?;
    }
    materialized.as_file().sync_all().map_err(|error| {
        AppError::internal(
            keys::errors::backup::restore::extract_node_thumbnail::FLUSH_THUMBNAIL_TEMP_FAILED,
        )
        .with_param("error", error)
    })?;
    ensure_not_cancelled(cancel)?;
    progress(keys::progress::restore::EXTRACTING_THUMBNAIL, 0, 1);
    let thumbnail = preview::extract(materialized.path(), cancel);
    progress(keys::progress::restore::THUMBNAIL_EXTRACTED, 1, 1);
    Ok(thumbnail)
}

/// 从 `child_id` 的物化结果重建父节点 `parent_id` 的反向增量。
///
/// 写入 `deltas/<child>-to-<parent>.lbd` 并返回仓库内相对路径与字节数。调用方
/// 负责在随后的数据库事务失败时删除它；事务成功后它由子边引用。取消检查点用它
/// 把「只有 snapshot 的检查点」换回「只有反向增量的普通节点」。
pub(crate) fn build_reverse_delta(
    root: &Path,
    artwork_id: &str,
    child_id: &str,
    parent_id: &str,
    cancel: &CancelToken,
    options: ChunkWriteOptions,
    progress: impl Fn(UiKey, u64, u64),
) -> Result<(String, u64), AppError> {
    let handle = ArtworkHandle::new(root, artwork_id)?;
    write_reverse_delta(
        &handle,
        child_id,
        parent_id,
        keys::progress::restore::TRACING_PARENTS,
        keys::progress::restore::TRACING_CHILDREN,
        cancel,
        options,
        &progress,
    )
}

/// 重建反向增量的共用内核：两边都按各自的链物化，只有子节点贡献块索引，
/// 载荷字节直接从父节点的物化结果里读，不在磁盘上写任何中间 snapshot。
#[allow(clippy::too_many_arguments)] // 字段平铺传参即接口形态，拆结构体只是搬运。
fn write_reverse_delta(
    handle: &ArtworkHandle,
    child_id: &str,
    parent_id: &str,
    parent_label: UiKey,
    child_label: UiKey,
    cancel: &CancelToken,
    options: ChunkWriteOptions,
    progress: &impl Fn(UiKey, u64, u64),
) -> Result<(String, u64), AppError> {
    let ResolvedChain {
        layout: parent_layout,
        mut store,
        ..
    } = resolve_chain(handle, parent_id, parent_label, cancel, &progress)?;
    let child_layout = resolve_chain(handle, child_id, child_label, cancel, &progress)?.layout;
    ensure_not_cancelled(cancel)?;

    // 父节点的作品目录就是增量目录的归属：两边同属一条历史链，必然同作品。
    let artwork_directory = history::artwork_directory(handle);
    let delta_directory = artwork_directory.join("deltas");
    fs::create_dir_all(&delta_directory).map_err(|error| {
        AppError::io(keys::errors::backup::restore::WRITE_REVERSE_DELTA).with_param("error", error)
    })?;
    let delta_final = delta_directory.join(format!("{child_id}-to-{parent_id}.lbd"));
    let delta_relative = handle.logical_path(&delta_final)?;
    let mut delta_temp =
        NamedTempFile::new_in(artwork_directory.join("temp")).map_err(|error| {
            AppError::io(
                keys::errors::backup::restore::write_reverse_delta::CREATE_DELTA_TEMP_FAILED,
            )
            .with_param("error", error)
        })?;
    // 增量只写父版本相对子版本变化的块，用父文件大小做总量会让进度永远停在低位；
    // 因此总量取本次真正要复制的载荷字节，至少为 1 以免出现零分母。
    let delta_total = child_layout.delta_payload_bytes(&parent_layout).max(1);
    {
        let delta_progress = |processed| {
            progress(
                keys::progress::restore::REBUILDING_REVERSE_DELTA,
                processed,
                delta_total,
            )
        };
        let task = ChunkTask::new(cancel, Some(&delta_progress));
        let mut reader = store.reader();
        child_layout
            .create_reverse_delta(
                &parent_layout,
                &mut reader,
                delta_temp.as_file_mut(),
                options,
                &task,
            )
            .map_err(|error| {
                AppError::internal(keys::errors::backup::restore::write_reverse_delta::REBUILD_REVERSE_DELTA_FAILED)
                    .with_text_param("error", &error.text())
            })?;
    }
    delta_temp.as_file().sync_all().map_err(|error| {
        AppError::internal(keys::errors::backup::restore::write_reverse_delta::FLUSH_DELTA_FAILED)
            .with_param("error", error)
    })?;
    ensure_not_cancelled(cancel)?;
    let delta_size = delta_temp
        .as_file()
        .metadata()
        .map_err(|error| {
            AppError::io(keys::errors::backup::restore::write_reverse_delta::READ_DELTA_SIZE_FAILED)
                .with_param("error", error)
        })?
        .len();
    // 同名文件只可能是上一次中断的重建或待清理的遗留（边此刻没有指向它），
    // 图是唯一事实，先移除再发布。
    let _ = fs::remove_file(&delta_final);
    delta_temp
        .persist_noclobber(&delta_final)
        .map_err(|error| {
            AppError::internal(
                keys::errors::backup::restore::write_reverse_delta::PUBLISH_DELTA_FAILED,
            )
            .with_param("error", error.error)
        })?;
    Ok((delta_relative, delta_size))
}

pub(crate) fn ensure_checkpoint(
    root: &Path,
    artwork_id: &str,
    history_id: &str,
    cancel: &CancelToken,
    options: ChunkWriteOptions,
) -> Result<(), AppError> {
    ensure_checkpoint_with_progress(root, artwork_id, history_id, cancel, options, |_, _, _| {})
}

/// 链解析失败的归因。
///
/// `culprit` 是真正读不出来的那个节点。链上每一步的反向增量表示的都是**这一步要
/// 还原出来的节点**（它把子节点的内容还原成父节点的内容），所以某一步失败时坏掉
/// 的是目标节点的祖先，而不是发起解析的那个节点。这个区分是「无法检查」成立的
/// 前提：目标节点自己的文件可能完好，只是它依赖的链断了。
#[derive(Debug, Clone)]
struct ChainFailure {
    culprit: Option<String>,
    issue: history::NodeVerifyIssue,
    /// 跟在节点 id 后面的一句说明，例如「的备份文件（恢复链 delta）已丢失（…）」。
    detail: UiText,
}

impl ChainFailure {
    fn confirmed(node_id: &str, issue: history::NodeVerifyIssue, detail: UiText) -> Self {
        Self {
            culprit: Some(node_id.to_owned()),
            issue,
            detail,
        }
    }

    /// 链本身不成立（数据结构问题），归不到具体节点。
    fn unknown_text(detail: UiText) -> Self {
        Self {
            culprit: None,
            issue: history::NodeVerifyIssue::Damaged,
            detail,
        }
    }

    fn describe(&self) -> UiText {
        describe_failure(self.culprit.as_deref(), &self.detail)
    }
}

/// 把「哪个节点、坏在哪」拼成一条 keyed 文案；`culprit` 为空表示链本身不成立。
fn describe_failure(culprit: Option<&str>, detail: &UiText) -> UiText {
    match culprit {
        Some(id) => UiText::keyed(keys::errors::backup::restore::CHAIN_FAILURE_NODE)
            .with_param("id", id)
            .with_text_param("detail", detail),
        None => detail.clone(),
    }
}

/// 恢复、精简、检查点只关心「为什么读不出来」，因此直接当文案用。
impl From<ChainFailure> for AppError {
    fn from(failure: ChainFailure) -> Self {
        AppError::io(keys::errors::backup::restore::CHAIN_FAILURE)
            .with_text_param("detail", &failure.describe())
    }
}

impl From<ChainFailure> for String {
    fn from(failure: ChainFailure) -> String {
        failure.describe().to_string()
    }
}

/// 单节点校验失败：`culprit` 指向真正坏掉的节点，`detail` 是它可以对外的说明。
#[derive(Debug, Clone)]
pub(crate) struct VerifyFailure {
    culprit: Option<String>,
    issue: history::NodeVerifyIssue,
    detail: UiText,
}

impl From<ChainFailure> for VerifyFailure {
    fn from(failure: ChainFailure) -> Self {
        Self {
            culprit: failure.culprit,
            issue: failure.issue,
            detail: failure.detail,
        }
    }
}

impl VerifyFailure {
    /// 这次失败算在 `target` 自己头上，还是「被更深的节点挡住」。
    ///
    /// 链本身不成立（`culprit` 为空）时也算在目标头上：没有别的节点可以指认。
    pub(crate) fn blames(&self, target: &str) -> bool {
        match self.culprit.as_deref() {
            Some(id) => id == target,
            None => true,
        }
    }

    /// 写入 `target` 的 `verify_error`。三种情况分开写，读取侧靠前缀分类：
    ///
    /// - 目标自己坏了 → 直接说坏在哪；
    /// - 目标被更深的节点挡住 → 「无法检查」，并点名那个节点。这里只带「无法检查」
    ///   一个标记：被挡住的说明里已经写明原因，再补一个归类标记既重复又难读；
    /// - 链本身不成立 → 只能说这次检查没做成。
    pub(crate) fn message_for(&self, target: &str) -> UiText {
        let missing = matches!(self.issue, history::NodeVerifyIssue::Missing);
        match self.culprit.as_deref() {
            Some(id) if id == target => {
                let key = if missing {
                    keys::errors::history::verify::missing::CULPRIT
                } else {
                    keys::errors::history::verify::damaged::CULPRIT
                };
                UiText::keyed(key)
                    .with_param("id", id)
                    .with_text_param("detail", &self.detail)
            }
            Some(_) => UiText::keyed(keys::errors::history::verify::unverifiable::BLOCKED)
                .with_text_param(
                    "described",
                    &describe_failure(self.culprit.as_deref(), &self.detail),
                ),
            None => {
                let key = if missing {
                    keys::errors::history::verify::missing::UNKNOWN
                } else {
                    keys::errors::history::verify::damaged::UNKNOWN
                };
                UiText::keyed(key)
                    .with_param("target", target)
                    .with_text_param("detail", &self.detail)
            }
        }
    }
}

/// 物化单个历史节点并校验其完整性：沿链解析、与数据库摘要比对、逐块验哈希。
///
/// 这是空闲增量批次使用的单节点内核，只读、不写任何状态；调用方负责用
/// [`VerifyFailure::message_for`] 把结果写入节点级校验列。手动重查与全库扫描
/// 按链一次走完（见 [`walk_verification_inventory`]），只有没有可达 snapshot
/// 的孤立节点才退回这里。
pub(crate) fn verify_history_node(
    handle: &ArtworkHandle,
    history_id: &str,
    cancel: &CancelToken,
) -> Result<(), VerifyFailure> {
    ensure_not_cancelled(cancel).map_err(|error| ChainFailure::unknown_text(error.into_text()))?;
    // Resolving the chain already proves that every delta links to the
    // digest recorded in the database. Streaming the result into the sink
    // then verifies each chunk payload and the assembled file without
    // writing any temporary snapshot.
    let ResolvedChain {
        layout, mut store, ..
    } = resolve_chain(
        handle,
        history_id,
        keys::progress::verify::HISTORY,
        cancel,
        &|_, _, _| {},
    )?;
    ensure_not_cancelled(cancel).map_err(|error| ChainFailure::unknown_text(error.into_text()))?;
    let task = ChunkTask::cancel(cancel);
    let mut reader = store.reader();
    layout
        .copy_original(&mut reader, &mut std::io::sink(), &task)
        .map_err(|error| {
            ChainFailure::confirmed(
                history_id,
                history::NodeVerifyIssue::Damaged,
                UiText::keyed(keys::errors::backup::restore::CHAIN_BACKUP_READ_FAILED)
                    .with_text_param("error", &error.text()),
            )
        })?;
    Ok(())
}

/// 一次全库扫描内单个节点的结论。
#[derive(Debug, Clone)]
enum ScrubOutcome {
    Verified,
    /// 确认出问题：失败里带着真正坏掉的节点。
    Failed(VerifyFailure),
    /// 没有结论：文件未必坏，只是恢复链在更深的节点上断了。
    Blocked(VerifyFailure),
}

impl ScrubOutcome {
    fn settled(&self) -> bool {
        !matches!(self, Self::Blocked(_))
    }
}

/// 全库扫描：把整个仓库的恢复链一次走完，逐个节点写入校验结论。
///
/// 与 [`verify_history_node`] 结果等价，但**按链走**而不是按节点走。一个节点的
/// 内容是由「更新的节点 + 一路反向增量」还原出来的，因此从每个持有 snapshot 的
/// 节点出发沿父链往上走一次，就覆盖了整条链；共享的前缀只解析一遍，多分支在共同
/// 祖先处也只走一次，不必让每个节点都从 snapshot 重新回溯。
///
/// 某一步失败时，坏掉的是这一步要还原的节点：只有它被标成丢失/损坏，它更早的祖先
/// 先记为「无法检查」。若某个祖先还能经另一条分支到达（例如分叉后的另一支），
/// 那条链会把它校验通过并覆盖掉「无法检查」——这正是多分支的价值。
///
/// 单个节点失败不会中止扫描，全部分块流式读取、不写临时快照；至少一个节点失败时
/// 汇总为错误返回。
pub(crate) fn scrub_history(
    root: &Path,
    cancel: &CancelToken,
    progress: impl FnMut(u64, u64),
) -> Result<u64, AppError> {
    scrub_history_scoped(root, false, cancel, progress)
}

/// 只校验仓库目录内的作品。整仓备份的副本校验用它：外置作品的作品库不在副本里，
/// 盘是否连接与副本完整性无关，不能因此让备份失败。
pub(crate) fn scrub_history_in_repository(
    root: &Path,
    cancel: &CancelToken,
    progress: impl FnMut(u64, u64),
) -> Result<u64, AppError> {
    scrub_history_scoped(root, true, cancel, progress)
}

fn scrub_history_scoped(
    root: &Path,
    repository_only: bool,
    cancel: &CancelToken,
    progress: impl FnMut(u64, u64),
) -> Result<u64, AppError> {
    // v7 按根库作品清单逐库扫描；v6 单库仍从历史表枚举作品。
    let artwork_ids = if storage::is_split_repository(root)? {
        if repository_only {
            crate::library::repository_artwork_ids(root)?
        } else {
            crate::library::artwork_ids(root)?
        }
    } else {
        let connection = storage::open_repository(root)?;
        let mut statement = connection
            .prepare("SELECT DISTINCT artwork_id FROM history_nodes ORDER BY artwork_id")
            .map_err(storage::database_error)?;
        let ids = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(storage::database_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(storage::database_error)?;
        ids
    };
    let mut progress = progress;
    let mut inventories = Vec::with_capacity(artwork_ids.len());
    let mut total = 0_u64;
    for artwork_id in artwork_ids {
        let handle = ArtworkHandle::new(root, &artwork_id)?;
        let inventory = history::artwork_verification_inventory(&handle)?;
        total = total.saturating_add(inventory.len() as u64);
        inventories.push((handle, inventory));
    }
    let mut base = 0_u64;
    let mut failures = 0_u64;
    let mut first_error: Option<UiText> = None;
    for (handle, inventory) in inventories {
        let mut writer = history::VerificationWriter::open(&handle)?;
        // 取消会让遍历提前返回：只按实际报过进度的节点数推进 base，
        // 避免下一部作品的数字跳到「其实没有校验过」的起点。
        let mut processed = 0_u64;
        let mut local_progress = |current, _| {
            processed = processed.max(current);
            progress(base + current, total);
        };
        walk_verification_inventory(
            &handle,
            inventory,
            cancel,
            &mut local_progress,
            |history_id, outcome| {
                record_scrub_outcome(
                    &mut writer,
                    history_id,
                    outcome,
                    &mut failures,
                    &mut first_error,
                )
            },
        )?;
        // 取消会让遍历提前返回，此时写入器随作用域丢弃，未提交批次被丢弃。
        writer.finish()?;
        // 本批进度回调到此为止：它不是 `Drop` 类型，显式 `drop` 会被 clippy 判成误用；
        // `let _ =` 明确放弃继续使用（借用在前一行结束后不再保留）。
        let _ = local_progress;
        base = base.saturating_add(processed);
    }

    match first_error {
        None => Ok(total),
        Some(error) if failures == 1 => Err(AppError::internal(
            keys::errors::backup::restore::VERIFY_NODE_FAILED,
        )
        .with_text_param("error", &error)),
        Some(error) => Err(
            AppError::internal(keys::errors::backup::restore::SCRUB_HISTORY_SCOPED)
                .with_text_param("error", &error)
                .with_param("count", failures - 1),
        ),
    }
}

/// 手动重查一条分支：与 [`scrub_history`] 共用按链遍历，只是范围收在分支祖先链内。
///
/// 分支内每个持有 snapshot 的节点（head、检查点、分支起点）都是独立起点，从它
/// 沿父链走到下一个 snapshot 或根节点；共享前缀只解析一次。结论写回节点级校验
/// 状态，失败归因与全库扫描一致。返回本次覆盖的节点数，供调用方收尾进度。
pub(crate) fn verify_branch_history(
    root: &Path,
    artwork_id: &str,
    branch_id: &str,
    cancel: &CancelToken,
    progress: impl FnMut(u64, u64),
) -> Result<u64, AppError> {
    let handle = ArtworkHandle::new(root, artwork_id)?;
    let inventory = history::branch_verification_inventory(&handle, branch_id)?;
    let total = inventory.len() as u64;
    let mut failed = 0_u64;
    let mut blocked = 0_u64;
    let mut writer = history::VerificationWriter::open(&handle)?;

    walk_verification_inventory(
        &handle,
        inventory,
        cancel,
        progress,
        |history_id, outcome| {
            let Some(message) = apply_outcome(&mut writer, history_id, outcome)? else {
                return Ok(());
            };
            match outcome {
                ScrubOutcome::Failed(_) => {
                    failed += 1;
                    log::warn!("branch reverify failed for history node {history_id}: {message}");
                }
                ScrubOutcome::Blocked(_) => {
                    blocked += 1;
                    log::warn!(
                        "branch reverify could not verify history node {history_id}: {message}"
                    );
                }
                ScrubOutcome::Verified => {}
            }
            Ok(())
        },
    )?;
    writer.finish()?;

    log::info!(
        "branch history reverified: branch_id={branch_id}, nodes={total}, failed={failed}, blocked={blocked}"
    );
    Ok(total)
}

/// 按链走完一份节点清单，把结论交给调用方写入。
///
/// 从每个持有 snapshot 的节点出发沿父链往上走一趟，走过的节点顺带拿到结论；
/// 新的起点先走，走到已有确定结论的节点、或自带 snapshot 的祖先就停。没有
/// 可达 snapshot 的孤立节点退回单节点内核，归因仍然准确。
fn walk_verification_inventory(
    handle: &ArtworkHandle,
    inventory: Vec<history::VerifyChainNode>,
    cancel: &CancelToken,
    mut progress: impl FnMut(u64, u64),
    mut record: impl FnMut(&str, &ScrubOutcome) -> Result<(), AppError>,
) -> Result<(), AppError> {
    let total = inventory.len() as u64;
    if total == 0 {
        return Ok(());
    }
    let nodes: HashMap<&str, &history::VerifyChainNode> = inventory
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let mut outcomes: HashMap<String, ScrubOutcome> = HashMap::with_capacity(inventory.len());

    // 新的起点先走：一条新链一次覆盖它的整条祖先链，老检查点随后只剩自己要走。
    let mut starts: Vec<&history::VerifyChainNode> = inventory
        .iter()
        .filter(|node| node.has_snapshot())
        .collect();
    starts.sort_by(|left, right| {
        right
            .created_ms
            .cmp(&left.created_ms)
            .then_with(|| right.id.cmp(&left.id))
    });

    for start in starts {
        ensure_not_cancelled(cancel)?;
        let walked = walk_chain(handle, start, &nodes, &outcomes, cancel)?;
        for (history_id, outcome) in walked {
            let known = outcomes.contains_key(&history_id);
            // 「无法检查」让位于任何已确认的结论：另一条分支可能已经把它验证通过。
            if known && !outcome.settled() {
                continue;
            }
            ensure_not_cancelled(cancel)?;
            record(&history_id, &outcome)?;
            outcomes.insert(history_id, outcome);
            // 进度按「已有确定结论的节点数」报：被更深的链推翻过一次的灰色节点不会
            // 让进度倒退，也不会把同一节点算两遍。
            progress(outcomes.len() as u64, total);
        }
    }

    // 剩下的节点没有任何可达的 snapshot（分支删除、精简残留之类的图异常）：退回
    // 单节点内核，至少让归因仍然准确。
    for node in &inventory {
        if outcomes.contains_key(&node.id) {
            continue;
        }
        ensure_not_cancelled(cancel)?;
        let outcome = match verify_history_node(handle, &node.id, cancel) {
            Ok(()) => ScrubOutcome::Verified,
            Err(failure) => ScrubOutcome::Failed(failure),
        };
        // 取消发生在单节点内核内部时，它表现为一次失败；这里不能把取消写成损坏。
        if cancel.is_cancelled() {
            return Err(AppError::cancelled(
                keys::errors::app::command_runtime::coordinator::EXCLUSIVE_RUN_ERROR,
            ));
        }
        record(&node.id, &outcome)?;
        outcomes.insert(node.id.clone(), outcome);
        progress(outcomes.len() as u64, total);
    }

    Ok(())
}

fn record_scrub_outcome(
    writer: &mut history::VerificationWriter,
    history_id: &str,
    outcome: &ScrubOutcome,
    failures: &mut u64,
    first_error: &mut Option<UiText>,
) -> Result<(), AppError> {
    let Some(message) = apply_outcome(writer, history_id, outcome)? else {
        return Ok(());
    };
    match outcome {
        ScrubOutcome::Failed(_) => {
            log::warn!("repository scrub failed for history node {history_id}: {message}");
            *failures += 1;
            first_error.get_or_insert_with(|| message.clone());
        }
        ScrubOutcome::Blocked(_) => {
            log::warn!("repository scrub could not verify history node {history_id}: {message}");
        }
        ScrubOutcome::Verified => {}
    }
    Ok(())
}

/// 写入一个节点的校验结论；确认有问题时返回可对外的文案，通过时返回 `None`。
fn apply_outcome(
    writer: &mut history::VerificationWriter,
    history_id: &str,
    outcome: &ScrubOutcome,
) -> Result<Option<UiText>, AppError> {
    match outcome {
        ScrubOutcome::Verified => {
            writer.record_verified(history_id, storage::now_ms()?)?;
            Ok(None)
        }
        ScrubOutcome::Failed(failure) | ScrubOutcome::Blocked(failure) => {
            let message = failure.message_for(history_id);
            writer.record_error(history_id, &message)?;
            Ok(Some(message))
        }
    }
}

/// 链上一步的产物：块表，加上「块表已经对上、但载荷读不出来」时的失败。
///
/// 载荷失败不阻止继续回溯：父节点未必引用那个坏块，只是这一步节点的内容确实
/// 读不回来。单目标解析不读载荷（导出阶段会逐块验哈希），全库校验才会填它。
struct ChainStep {
    layout: ChunkFile,
    payload: Option<ChainFailure>,
}

/// 从 `start` 的 snapshot 出发，沿父链一路还原并逐节点校验。
///
/// 返回本次走到的全部结论（起点在前）。走到已有确定结论的节点、或走到自带 snapshot
/// 的祖先就停下：后者有独立的物化起点，由它自己那趟遍历负责。
fn walk_chain(
    handle: &ArtworkHandle,
    start: &history::VerifyChainNode,
    nodes: &HashMap<&str, &history::VerifyChainNode>,
    settled: &HashMap<String, ScrubOutcome>,
    cancel: &CancelToken,
) -> Result<Vec<(String, ScrubOutcome)>, AppError> {
    let mut results = Vec::new();
    let mut store = ChunkStore::new();
    let temp_directory = handle.root().join("temp");
    // 灾备副本只复制文件、不带空目录；校验副本时 `temp` 可能尚不存在，而
    // delta 解压需要临时文件落在这里。
    fs::create_dir_all(&temp_directory).map_err(|error| {
        AppError::io(keys::errors::backup::restore::WALK_CHAIN).with_param("error", error)
    })?;
    let task = ChunkTask::cancel(cancel);
    let snapshot_relative = start.snapshot_path.as_deref().ok_or_else(|| {
        AppError::internal(
            keys::errors::backup::restore::walk_chain::VERIFICATION_START_SNAPSHOT_MISSING,
        )
        .with_param("historyId", &start.id)
    })?;
    let mut walked = match open_snapshot_step(
        handle,
        &start.id,
        &start.sha256,
        snapshot_relative,
        &mut store,
        Some(&task),
    ) {
        Ok(walked) => walked,
        Err(failure) => {
            let failure = VerifyFailure::from(failure);
            let blocked = blocked_ancestors(start, nodes, settled, &failure);
            results.push((start.id.clone(), ScrubOutcome::Failed(failure)));
            results.extend(blocked);
            return Ok(results);
        }
    };
    results.push((start.id.clone(), outcome_of(&walked)));
    let mut current = start;
    loop {
        ensure_not_cancelled(cancel)?;
        let Some(parent_id) = current.parent_id.as_deref() else {
            break;
        };
        if settled.get(parent_id).is_some_and(ScrubOutcome::settled) {
            break;
        }
        let Some(parent) = nodes.get(parent_id).copied() else {
            break;
        };
        // 祖先自己持有 snapshot 时，这条反向增量按设计不会被任何读取路径消费。
        if parent.has_snapshot() {
            break;
        }
        walked = match resolve_parent_step(
            handle,
            &parent.id,
            &parent.sha256,
            current.delta_path.as_deref(),
            walked.layout,
            &mut store,
            &temp_directory,
            &task,
            true,
        ) {
            Ok(walked) => walked,
            Err(failure) => {
                let failure = VerifyFailure::from(failure);
                let blocked = blocked_ancestors(parent, nodes, settled, &failure);
                results.push((parent.id.clone(), ScrubOutcome::Failed(failure)));
                results.extend(blocked);
                return Ok(results);
            }
        };
        results.push((parent.id.clone(), outcome_of(&walked)));
        current = parent;
    }
    Ok(results)
}

/// 本次还原出来的节点自身结论：载荷读不出来就是它自己坏了，与链无关。
fn outcome_of(walked: &ChainStep) -> ScrubOutcome {
    match &walked.payload {
        Some(failure) => ScrubOutcome::Failed((*failure).clone().into()),
        None => ScrubOutcome::Verified,
    }
}

/// 把 `from` 更早的祖先记为「无法检查」：恢复链已经在这里断了，再往上不可能
/// 还有路径。自带 snapshot 的祖先不算——它有独立的物化起点，会自己校验。
fn blocked_ancestors(
    from: &history::VerifyChainNode,
    nodes: &HashMap<&str, &history::VerifyChainNode>,
    settled: &HashMap<String, ScrubOutcome>,
    blocker: &VerifyFailure,
) -> Vec<(String, ScrubOutcome)> {
    let mut blocked = Vec::new();
    let mut cursor = from.parent_id.as_deref();
    while let Some(id) = cursor {
        if settled.get(id).is_some_and(ScrubOutcome::settled) {
            break;
        }
        let Some(node) = nodes.get(id).copied() else {
            break;
        };
        if node.has_snapshot() {
            break;
        }
        blocked.push((id.to_owned(), ScrubOutcome::Blocked(blocker.clone())));
        cursor = node.parent_id.as_deref();
    }
    blocked
}

/// 打开并校验一个节点自己持有的 snapshot，把它当作后续回溯的基础布局。
///
/// 块表与摘要决定「这份布局还能不能当基础用」：对不上就没有任何后续可走。载荷的
/// 哈希只有整份读完才知道，而它只影响这个节点本身——单块损坏不必阻止回溯到祖先，
/// 祖先可能根本不引用那个坏块。`with_payload` 为 `false` 时不做整份读取，留给
/// 导出阶段逐块验哈希（单目标解析走这条路）。
fn open_snapshot_step(
    handle: &ArtworkHandle,
    node_id: &str,
    sha256: &str,
    snapshot_relative: &str,
    store: &mut ChunkStore<'static>,
    task: Option<&ChunkTask<'_>>,
) -> Result<ChainStep, ChainFailure> {
    let path = handle
        .resolve(snapshot_relative)
        .map_err(|error| ChainFailure::unknown_text(error.into_text()))?;
    let file = open_chain_file(&path, node_id, keys::common::label::BACKUP_CHAIN_START)?;
    store.append_file(file).map_err(|error| {
        ChainFailure::confirmed(
            node_id,
            history::NodeVerifyIssue::Damaged,
            UiText::keyed(keys::errors::backup::restore::CHAIN_SNAPSHOT_UNREADABLE)
                .with_text_param("error", &error.text()),
        )
    })?;
    let layout = {
        let mut reader = store.reader();
        ChunkFile::open(&mut reader).map_err(|error| {
            ChainFailure::confirmed(
                node_id,
                history::NodeVerifyIssue::Damaged,
                UiText::keyed(keys::errors::backup::restore::CHAIN_SNAPSHOT_UNREADABLE)
                    .with_text_param("error", &error.text()),
            )
        })?
    };
    if !layout.file_digest().to_hex().eq_ignore_ascii_case(sha256) {
        return Err(ChainFailure::confirmed(
            node_id,
            history::NodeVerifyIssue::Damaged,
            UiText::keyed(keys::errors::backup::restore::CHAIN_SNAPSHOT_DIGEST_MISMATCH),
        ));
    }
    let payload = task.and_then(|task| {
        read_payload(store, &layout, task).err().map(|error| {
            ChainFailure::confirmed(
                node_id,
                history::NodeVerifyIssue::Damaged,
                UiText::keyed(keys::errors::backup::restore::CHAIN_BACKUP_READ_FAILED)
                    .with_text_param("error", &error.text()),
            )
        })
    });
    Ok(ChainStep { layout, payload })
}

/// 用子边反向增量还原出父节点的内容并校验整文件摘要。
///
/// 这条增量是「父节点的内容」的唯一表示，因此打开、解压、回溯与摘要比对任何一步
/// 失败，坏掉都是父节点，与子节点无关。`with_payload` 控制是否顺带读完全部载荷；
/// 全库校验需要它来发现单块损坏，单目标解析由导出阶段负责。
#[allow(clippy::too_many_arguments)] // 字段平铺传参即接口形态，拆结构体只是搬运。
fn resolve_parent_step(
    handle: &ArtworkHandle,
    parent_id: &str,
    parent_sha256: &str,
    delta_relative: Option<&str>,
    layout: ChunkFile,
    store: &mut ChunkStore<'static>,
    temp_directory: &Path,
    task: &ChunkTask<'_>,
    with_payload: bool,
) -> Result<ChainStep, ChainFailure> {
    let delta_relative = delta_relative
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| {
            ChainFailure::confirmed(
                parent_id,
                history::NodeVerifyIssue::Damaged,
                UiText::keyed(keys::errors::backup::restore::CHAIN_MISSING_REVERSE_DELTA),
            )
        })?;
    let path = handle
        .resolve(delta_relative)
        .map_err(|error| ChainFailure::unknown_text(error.into_text()))?;
    let mut delta_file =
        open_chain_file(&path, parent_id, keys::common::label::BACKUP_CHAIN_DELTA)?;
    let delta =
        ChunkFileDelta::open_in(&mut delta_file, temp_directory, task).map_err(|error| {
            ChainFailure::confirmed(
                parent_id,
                history::NodeVerifyIssue::Damaged,
                UiText::keyed(keys::errors::backup::restore::CHAIN_DELTA_UNREADABLE)
                    .with_text_param("error", &error.text()),
            )
        })?;
    let resolved = delta.resolve(&layout, store, task).map_err(|error| {
        ChainFailure::confirmed(
            parent_id,
            history::NodeVerifyIssue::Damaged,
            UiText::keyed(keys::errors::backup::restore::CHAIN_DELTA_APPLY_FAILED)
                .with_text_param("error", &error.text()),
        )
    })?;
    if !resolved
        .file_digest()
        .to_hex()
        .eq_ignore_ascii_case(parent_sha256)
    {
        return Err(ChainFailure::confirmed(
            parent_id,
            history::NodeVerifyIssue::Damaged,
            UiText::keyed(keys::errors::backup::restore::CHAIN_CONTENT_DIGEST_MISMATCH),
        ));
    }
    let payload = with_payload
        .then(|| {
            read_payload(store, &resolved, task).err().map(|error| {
                ChainFailure::confirmed(
                    parent_id,
                    history::NodeVerifyIssue::Damaged,
                    UiText::keyed(keys::errors::backup::restore::CHAIN_BACKUP_READ_FAILED)
                        .with_text_param("error", &error.text()),
                )
            })
        })
        .flatten();
    Ok(ChainStep {
        layout: resolved,
        payload,
    })
}

/// 把布局的原始内容整份流式读出（不落盘），逐块验哈希并核对整文件摘要。
fn read_payload(
    store: &mut ChunkStore<'static>,
    layout: &ChunkFile,
    task: &ChunkTask<'_>,
) -> Result<(), super::chunk_file::ChunkFileError> {
    let mut reader = store.reader();
    layout.copy_original(&mut reader, &mut std::io::sink(), task)
}

pub(crate) fn ensure_checkpoint_with_progress(
    root: &Path,
    artwork_id: &str,
    history_id: &str,
    cancel: &CancelToken,
    options: ChunkWriteOptions,
    progress: impl Fn(UiKey, u64, u64),
) -> Result<(), AppError> {
    ensure_not_cancelled(cancel)?;
    let handle = ArtworkHandle::new(root, artwork_id)?;
    let target = history::load_node(&handle, history_id)?;
    if let Some(relative) = target.snapshot_path.as_deref() {
        let path = handle.resolve(relative)?;
        validate_snapshot(&path, &target, keys::common::label::CHECKPOINT, cancel)?;
        history::mark_checkpoint(&handle, history_id)?;
        progress(keys::progress::restore::CHECKPOINT_READY, 1, 1);
        return Ok(());
    }
    let ResolvedChain {
        layout, mut store, ..
    } = resolve_chain(
        &handle,
        history_id,
        keys::progress::restore::REBUILDING_CHECKPOINT,
        cancel,
        &progress,
    )?;
    history::ensure_directories(&handle)?;
    let artwork_directory = history::artwork_directory(&handle);
    let final_path = artwork_directory
        .join("snapshots")
        .join(format!("{}.lbc", target.id));
    let relative = handle.logical_path(&final_path)?;
    let mut checkpoint =
        NamedTempFile::new_in(artwork_directory.join("temp")).map_err(|error| {
            AppError::io(keys::errors::backup::restore::ENSURE_CHECKPOINT_WITH_PROGRESS)
                .with_param("error", error)
        })?;
    let logical_size = layout.logical_size();
    {
        // 回调收到的是累计写入字节，可以直接作为进度条的 current。
        let checkpoint_progress = |processed| {
            progress(
                keys::progress::restore::WRITING_CHECKPOINT,
                processed,
                logical_size,
            );
        };
        let task = ChunkTask::new(cancel, Some(&checkpoint_progress));
        let mut reader = store.reader();
        layout
            .write_snapshot(&mut reader, checkpoint.as_file_mut(), options, &task)
            .map_err(|error| {
                AppError::io(keys::errors::backup::restore::ensure_checkpoint_with_progress::WRITE_CHECKPOINT_FAILED)
                    .with_text_param("error", &error.text())
            })?;
    }
    checkpoint.as_file().sync_all().map_err(|error| {
        AppError::internal(
            keys::errors::backup::restore::ensure_checkpoint_with_progress::FLUSH_CHECKPOINT_FAILED,
        )
        .with_param("error", error)
    })?;
    let file_size = checkpoint
        .as_file()
        .metadata()
        .map_err(|error| {
            AppError::io(keys::errors::backup::restore::ensure_checkpoint_with_progress::READ_CHECKPOINT_SIZE_FAILED)
                .with_param("error", error)
        })?
        .len();
    ensure_not_cancelled(cancel)?;
    checkpoint.persist_noclobber(&final_path).map_err(|error| {
        AppError::internal(keys::errors::backup::restore::ensure_checkpoint_with_progress::PUBLISH_CHECKPOINT_FAILED)
            .with_param("error", error.error)
    })?;
    let cleanup_ids = match history::set_snapshot(&handle, history_id, &relative, file_size, true) {
        Ok(ids) => ids,
        Err(error) => {
            let _ = fs::remove_file(&final_path);
            return Err(error);
        }
    };
    // 建立检查点时该节点原本没有 snapshot，正常返回空；若登记替换了旧 snapshot
    // （非空）同样在提交成功后重放。
    cleanup::replay(root, &cleanup_ids);
    log::info!(
        "checkpoint published: history_id={history_id}, bytes={file_size}, format={:?}, path={relative}",
        options.format
    );
    progress(keys::progress::restore::CHECKPOINT_READY, 1, 1);
    Ok(())
}

/// Resolves the reverse delta chain of `history_id` into a chunk store.
///
/// 失败时带回真正坏掉的节点：链上每一步的反向增量都是「这一步要还原出来的节点」
/// 的唯一表示，因此哪一步失败，坏的正是那一步的父节点。
fn resolve_chain(
    handle: &ArtworkHandle,
    history_id: &str,
    step_label: UiKey,
    cancel: &CancelToken,
    progress: &impl Fn(UiKey, u64, u64),
) -> Result<ResolvedChain, ChainFailure> {
    ensure_not_cancelled(cancel).map_err(|error| ChainFailure::unknown_text(error.into_text()))?;
    let chain = history::materialization_chain(handle, history_id)
        .map_err(|error| ChainFailure::unknown_text(error.into_text()))?;
    let root = handle.repository_root();
    let first = chain.first().ok_or_else(|| {
        ChainFailure::unknown_text(UiText::keyed(keys::errors::backup::restore::CHAIN_EMPTY))
    })?;
    let snapshot_relative = first.snapshot_path.as_deref().ok_or_else(|| {
        ChainFailure::confirmed(
            &first.id,
            history::NodeVerifyIssue::Damaged,
            UiText::keyed(keys::errors::backup::restore::CHAIN_MISSING_SNAPSHOT_RECORD),
        )
    })?;
    let mut store = ChunkStore::new();
    let mut step = open_snapshot_step(
        handle,
        &first.id,
        &first.sha256,
        snapshot_relative,
        &mut store,
        None,
    )?;

    let total = chain.len() as u64;
    let temp_directory = root.join("temp");
    let task = ChunkTask::cancel(cancel);
    let mut steps = 1_u64;
    for (index, node) in chain.iter().take(chain.len().saturating_sub(1)).enumerate() {
        ensure_not_cancelled(cancel)
            .map_err(|error| ChainFailure::unknown_text(error.into_text()))?;
        // 这一步要还原出来的节点：这条反向增量就是它的唯一表示。
        let expected = &chain[index + 1];
        step = resolve_parent_step(
            handle,
            &expected.id,
            &expected.sha256,
            node.delta_path.as_deref(),
            step.layout,
            &mut store,
            &temp_directory,
            &task,
            false,
        )?;
        steps += 1;
        progress(step_label, index as u64 + 1, total);
    }
    let layout = step.layout;
    Ok(ResolvedChain {
        layout,
        store,
        steps,
    })
}

/// 校验单个 snapshot 文件与其历史记录一致：先比对 ChunkFile 的文件摘要与数据库
/// 记录的 `sha256`，再把全部分块流式读出以验证载荷。
///
/// 只有「检查点已持有 snapshot」这条快路径用它；节点级校验内核是
/// [`verify_history_node`]，它走完整的惰性解析路径，能覆盖 snapshot 之后的 delta。
fn validate_snapshot(
    path: &Path,
    record: &history::HistoryRecord,
    label: impl Into<UiText>,
    cancel: &CancelToken,
) -> Result<(), AppError> {
    let label = label.into();
    let mut file = File::open(path).map_err(|error| {
        AppError::io(keys::errors::backup::restore::VALIDATE_SNAPSHOT)
            .with_text_param("label", &label)
            .with_param("error", error)
    })?;
    let snapshot = ChunkFile::open(&mut file).map_err(|error| {
        AppError::io(keys::errors::backup::restore::validate_snapshot::READ_SNAPSHOT_FAILED)
            .with_text_param("label", &label)
            .with_text_param("error", &error.text())
    })?;
    if !snapshot
        .file_digest()
        .to_hex()
        .eq_ignore_ascii_case(&record.sha256)
    {
        return Err(AppError::conflict(
            keys::errors::backup::restore::validate_snapshot::SNAPSHOT_DIGEST_MISMATCH,
        )
        .with_text_param("label", &label));
    }
    let task = ChunkTask::cancel(cancel);
    snapshot
        .copy_original(&mut file, &mut std::io::sink(), &task)
        .map_err(|error| {
            AppError::internal(
                keys::errors::backup::restore::validate_snapshot::SNAPSHOT_INTEGRITY_CHECK_FAILED,
            )
            .with_text_param("label", &label)
            .with_text_param("error", &error.text())
        })
}

/// 打开历史链上的受控文件，并把它归到「用这份文件还原谁」名下。
///
/// 归类只判断 `ErrorKind::NotFound`，不解析系统错误文本：读取侧（
/// `history::classify_verify_failure`）因此不必认识 Windows 的本地化文案。其余
/// 打不开的原因（权限、占用、路径无效）都留在「损坏」一类，因为文件还在。
fn open_chain_file(
    path: &Path,
    culprit_id: &str,
    label: impl Into<UiText>,
) -> Result<File, ChainFailure> {
    let label = label.into();
    match File::open(path) {
        Ok(file) => Ok(file),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(ChainFailure::confirmed(
            culprit_id,
            history::NodeVerifyIssue::Missing,
            UiText::keyed(keys::errors::backup::restore::CHAIN_FILE_MISSING)
                .with_text_param("label", &label)
                .with_param("error", error),
        )),
        Err(error) => Err(ChainFailure::confirmed(
            culprit_id,
            history::NodeVerifyIssue::Damaged,
            UiText::keyed(keys::errors::backup::restore::CHAIN_FILE_UNREADABLE)
                .with_text_param("label", &label)
                .with_param("error", error),
        )),
    }
}

fn ensure_not_cancelled(cancel: &CancelToken) -> Result<(), AppError> {
    if cancel.is_cancelled() {
        // 恢复、精简、检查点与删除子树共用这条检查，因此文案保持中性：
        // 写成「恢复操作」会在精简或检查点取消时误报。
        Err(AppError::cancelled(
            keys::errors::app::command_runtime::coordinator::EXCLUSIVE_RUN_ERROR,
        ))
    } else {
        Ok(())
    }
}

fn validate_output_path(root: &Path, value: &str) -> Result<PathBuf, AppError> {
    let path = PathBuf::from(value.trim());
    if !path.is_absolute() {
        return Err(AppError::invalid_input(
            keys::errors::backup::restore::VALIDATE_OUTPUT_PATH,
        ));
    }
    if path.exists() {
        return Err(AppError::internal(
            keys::errors::backup::restore::validate_output_path::RESTORE_OUTPUT_EXISTS,
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| AppError::invalid_input(keys::errors::backup::restore::RESTORE))?;
    if !parent.is_dir() {
        return Err(AppError::not_found(
            keys::errors::backup::restore::validate_output_path::RESTORE_OUTPUT_FOLDER_MISSING,
        ));
    }
    if parent
        .canonicalize()
        .map_err(|error| {
            AppError::io(
                keys::errors::backup::restore::validate_output_path::ACCESS_RESTORE_FOLDER_FAILED,
            )
            .with_param("error", error)
        })?
        .starts_with(root.canonicalize().map_err(|error| {
            AppError::io(
                keys::errors::backup::restore::validate_output_path::ACCESS_REPOSITORY_FAILED,
            )
            .with_param("error", error)
        })?)
    {
        return Err(AppError::internal(
            keys::errors::backup::restore::validate_output_path::RESTORE_INSIDE_REPOSITORY,
        ));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::Cursor,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
    };

    use super::*;
    use crate::{
        backup::chunk_file::{ChunkWriteOptions, ChunkingConfig},
        library,
    };

    /// 生成一个合法 snapshot 文件的内容与它记录在数据库里的 `sha256`。
    fn snapshot_bytes(bytes: &[u8]) -> (Vec<u8>, String) {
        let mut output = Cursor::new(Vec::new());
        let task = ChunkTask::untracked();
        let chunk_file = ChunkFile::create(
            &mut Cursor::new(bytes),
            &mut output,
            ChunkingConfig::default(),
            ChunkWriteOptions::V1,
            &task,
        )
        .unwrap();
        (output.into_inner(), chunk_file.file_digest().to_hex())
    }

    fn record(sha256: String) -> history::HistoryRecord {
        history::HistoryRecord {
            id: "node".into(),
            artwork_id: "artwork".into(),
            parent_id: None,
            sha256,
            snapshot_path: None,
            delta_path: None,
        }
    }

    #[test]
    fn validate_snapshot_accepts_a_matching_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("node.lbc");
        let (bytes, digest) = snapshot_bytes(&[b'A'; 64 * 1024]);
        fs::write(&path, bytes).unwrap();

        validate_snapshot(&path, &record(digest), "检查点", &CancelToken::standalone()).unwrap();
    }

    #[test]
    fn validate_snapshot_rejects_a_mismatched_digest() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("node.lbc");
        let (bytes, _) = snapshot_bytes(&[b'B'; 64 * 1024]);
        fs::write(&path, bytes).unwrap();

        let error = validate_snapshot(
            &path,
            &record("0".repeat(64)),
            "检查点",
            &CancelToken::standalone(),
        )
        .unwrap_err();
        assert!(error.contains_key(crate::i18n::keys::errors::backup::restore::validate_snapshot::SNAPSHOT_DIGEST_MISMATCH), "{error}");
    }

    #[test]
    fn validate_snapshot_rejects_a_replaced_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("node.lbc");
        let (bytes, digest) = snapshot_bytes(&[b'C'; 64 * 1024]);
        fs::write(&path, bytes).unwrap();
        fs::write(&path, b"replacement").unwrap();

        let error = validate_snapshot(&path, &record(digest), "检查点", &CancelToken::standalone())
            .unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::backup::restore::validate_snapshot::READ_SNAPSHOT_FAILED
            ),
            "{error}"
        );
    }

    /// 导出管道在取消后不得发布半成品：输出路径要么完整存在，要么完全不存在。
    ///
    /// 取消由导出进度回调触发，覆盖的是「已经写出一部分临时文件」的那一刻；
    /// 这里断言调用方拿到取消错误，且最终路径没有被创建。
    #[test]
    fn cancelled_export_does_not_publish_the_output() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let source = directory.path().join("artwork.bin");
        let bytes: Vec<u8> = (0..5 * 1024 * 1024).map(|index| index as u8).collect();
        fs::write(&source, &bytes).unwrap();
        library::initialize(&root).unwrap();
        let artwork =
            library::create_artwork(&root, None, "Artwork", "Main", &source, false).unwrap();
        let commit = super::super::worker::run_backup(
            &root,
            &artwork.artwork_id,
            &artwork.branch_id,
            "First",
            "manual",
            &CancelToken::standalone(),
            ChunkWriteOptions::V1,
        )
        .unwrap();

        let cancelled = Arc::new(AtomicBool::new(false));
        let token = CancelToken::with_source({
            let cancelled = cancelled.clone();
            move || cancelled.load(Ordering::SeqCst)
        });
        let output = directory.path().join("restored.bin");
        let error = super::restore(
            &root,
            &artwork.artwork_id,
            commit.history_id.as_deref().unwrap(),
            output.to_str().unwrap(),
            &token,
            |_, processed, _| {
                if processed > 0 {
                    cancelled.store(true, Ordering::SeqCst);
                }
            },
        )
        .unwrap_err();

        assert!(
            error.contains_key(
                crate::i18n::keys::errors::backup::restore::restore::EXPORT_RESTORED_FILE_FAILED
            ),
            "{error}"
        );
        assert!(!output.exists(), "取消的恢复不得留下发布文件");
    }
}
