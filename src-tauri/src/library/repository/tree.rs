//! 作品树读取、搜索与树结构写事务。
//!
//! 这里维护父子关系与同级顺序；回收站状态列由 `trash` 写入，本模块的查询统一
//! 过滤 `trashed_ms IS NULL`。

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::error::{keys, AppError};
use crate::i18n::decode_stored;
use crate::storage::{
    artwork_root_present, database_error, new_id, normalize_source_path, now_ms, validate_title,
};

use super::super::model::{
    ArtworkAvailability, ArtworkLocation, ArtworkSummary, CreatedArtwork, LibraryNode,
    LibrarySearchResult, LibraryTree, MoveLibraryNodesRequest, PrimaryBranch,
};
use super::open;

const MAX_MOVE_NODES: usize = 512;
const MAX_SEARCH_CHARS: usize = 160;
const MAX_SEARCH_RESULTS: usize = 100;

pub(crate) fn list_tree(root: &Path) -> Result<LibraryTree, AppError> {
    if crate::storage::is_split_repository(root)? {
        return list_split_tree(root);
    }
    let connection = open(root)?;
    list_tree_with_connection(&connection)
}

pub(crate) fn search(root: &Path, query: &str) -> Result<Vec<LibrarySearchResult>, AppError> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    if query.chars().count() > MAX_SEARCH_CHARS {
        return Err(
            AppError::invalid_input(keys::errors::library::repository::tree::SEARCH)
                .with_param("MAX_SEARCH_CHARS", MAX_SEARCH_CHARS),
        );
    }
    let query_key = query.to_lowercase();
    let connection = open(root)?;
    let source_path_sql = if crate::storage::is_split_repository(root)? {
        "(SELECT source_path FROM branch_index
          WHERE artwork_id = n.id ORDER BY created_ms, branch_id LIMIT 1)"
    } else {
        "(SELECT source_path FROM branches
          WHERE artwork_id = n.id ORDER BY created_ms, id LIMIT 1)"
    };
    let mut statement = connection
        .prepare(&format!(
            "SELECT n.id, n.parent_id, n.kind, n.title, {source_path_sql}
             FROM library_nodes n
             WHERE {}
             ORDER BY n.parent_id, n.position, n.id",
            crate::projection::artwork_not_trashed("n")
        ))
        .map_err(database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .map_err(database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(database_error)?;

    let parents = rows
        .iter()
        .map(|(id, parent_id, _, _, _)| (id.clone(), parent_id.clone()))
        .collect::<HashMap<_, _>>();
    let titles = rows
        .iter()
        .map(|(id, _, _, title, _)| (id.clone(), title.clone()))
        .collect::<HashMap<_, _>>();
    let mut results = Vec::new();
    for (id, _, kind, title, source_path) in rows {
        let matches = title.to_lowercase().contains(&query_key)
            || source_path
                .as_deref()
                .is_some_and(|path| path.to_lowercase().contains(&query_key));
        if !matches {
            continue;
        }
        let ancestor_ids = ancestor_ids(&id, &parents)?;
        let mut breadcrumb_parts = ancestor_ids
            .iter()
            .filter_map(|ancestor| titles.get(ancestor).cloned())
            .collect::<Vec<_>>();
        breadcrumb_parts.push(title.clone());
        results.push(LibrarySearchResult {
            id,
            kind,
            title,
            breadcrumb: breadcrumb_parts.join(" / "),
            ancestor_ids,
            source_path,
        });
        if results.len() >= MAX_SEARCH_RESULTS {
            break;
        }
    }
    Ok(results)
}

pub(crate) fn create_group(
    root: &Path,
    parent_id: Option<&str>,
    title: &str,
) -> Result<LibraryTree, AppError> {
    create_group_id(root, parent_id, title)?;
    list_tree(root)
}

pub(crate) fn create_artwork(
    root: &Path,
    parent_id: Option<&str>,
    title: &str,
    branch_title: &str,
    source_path: &Path,
    backup_quick_enabled: bool,
) -> Result<CreatedArtwork, AppError> {
    validate_title(title, keys::common::label::ARTWORK_TITLE)?;
    validate_title(branch_title, keys::common::label::BRANCH_TITLE)?;
    // 允许不选择工作文件创建 Artwork（source_path 为空）：自动备份与主动提交
    // 对该分支不可用（调度查询会跳过空工作文件），但素材板等仓库功能不受影响。
    let (source_display, source_key) = if source_path.as_os_str().is_empty() {
        (String::new(), String::new())
    } else {
        normalize_source_path(root, source_path)?
    };
    if crate::storage::is_split_repository(root)? {
        return create_split_artwork(
            root,
            parent_id,
            title,
            branch_title,
            &source_display,
            &source_key,
            backup_quick_enabled,
        );
    }
    let mut connection = open(root)?;
    let transaction = connection.transaction().map_err(database_error)?;
    ensure_group_parent(&transaction, parent_id)?;
    let now = now_ms()?;
    let artwork_id = new_id();
    let branch_id = new_id();
    let position = next_position(&transaction, parent_id)?;
    transaction
        .execute(
            "INSERT INTO library_nodes
             (id, parent_id, kind, title, position, created_ms, updated_ms)
             VALUES (?1, ?2, 'artwork', ?3, ?4, ?5, ?5)",
            params![artwork_id, parent_id, title.trim(), position, now],
        )
        .map_err(database_error)?;
    transaction
        .execute(
            "INSERT INTO artworks (id, created_ms, updated_ms) VALUES (?1, ?2, ?2)",
            params![artwork_id, now],
        )
        .map_err(database_error)?;
    transaction
        .execute(
            "INSERT INTO branches
             (id, artwork_id, title, source_path, source_path_key, backup_quick_enabled,
              created_ms, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                branch_id,
                artwork_id,
                branch_title.trim(),
                source_display,
                source_key,
                i64::from(backup_quick_enabled),
                now
            ],
        )
        .map_err(database_error)?;
    transaction.commit().map_err(database_error)?;
    Ok(CreatedArtwork {
        artwork_id,
        branch_id,
    })
}

/// v7 新建作品：先建作品库与首条分支，再提交根库作品树事务；根库失败则删除刚建的
/// 作品库，避免留下没有目录行的孤立文件。
#[allow(clippy::too_many_arguments)]
fn create_split_artwork(
    root: &Path,
    parent_id: Option<&str>,
    title: &str,
    branch_title: &str,
    source_display: &str,
    source_key: &str,
    backup_quick_enabled: bool,
) -> Result<CreatedArtwork, AppError> {
    let now = now_ms()?;
    let artwork_id = new_id();
    let branch_id = new_id();
    let directory = crate::storage::artwork_directory(root, &artwork_id)?;
    fs::create_dir_all(&directory).map_err(|error| {
        AppError::io(keys::errors::library::repository::tree::CREATE_SPLIT_ARTWORK)
            .with_param("path", directory.display())
            .with_param("error", error)
    })?;
    let database = crate::storage::artwork_database_path(root, &artwork_id)?;

    let created = (|| -> Result<(), AppError> {
        let connection = crate::storage::create_database(&database)?;
        crate::library::schema::create_v7_artwork(&connection, &artwork_id)?;
        connection
            .execute(
                "INSERT INTO branches
                 (id, artwork_id, title, source_path, source_path_key, backup_quick_enabled,
                  created_ms, updated_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    branch_id,
                    artwork_id,
                    branch_title.trim(),
                    source_display,
                    source_key,
                    i64::from(backup_quick_enabled),
                    now
                ],
            )
            .map_err(database_error)?;
        Ok(())
    })();
    if let Err(error) = created {
        let _ = fs::remove_dir_all(&directory);
        return Err(error);
    }

    let root_result = (|| -> Result<(), AppError> {
        let mut connection = open(root)?;
        let transaction = connection.transaction().map_err(database_error)?;
        ensure_group_parent(&transaction, parent_id)?;
        let position = next_position(&transaction, parent_id)?;
        transaction
            .execute(
                "INSERT INTO library_nodes
                 (id, parent_id, kind, title, position, created_ms, updated_ms)
                 VALUES (?1, ?2, 'artwork', ?3, ?4, ?5, ?5)",
                params![artwork_id, parent_id, title.trim(), position, now],
            )
            .map_err(database_error)?;
        transaction
            .execute(
                "INSERT INTO artworks (id, created_ms, updated_ms) VALUES (?1, ?2, ?2)",
                params![artwork_id, now],
            )
            .map_err(database_error)?;
        // 新建作品一次性重建投影、不走 outbox 之后的 apply：在同一个根库事务里
        // 置脏，漏标会让该作品永久跳过重放。
        crate::projection::mark_dirty_in_transaction(&transaction, &artwork_id)?;
        transaction.commit().map_err(database_error)
    })();
    if let Err(error) = root_result {
        let _ = fs::remove_dir_all(&directory);
        return Err(error);
    }

    crate::storage::invalidate_artwork_roots(root);
    if let Err(error) = crate::projection::apply_artwork(root, &artwork_id) {
        // 投影滞后不影响新建成功：作品树仍可见，下一次打开或启动会收敛。
        log::warn!("新建作品 {artwork_id} 后投影应用失败，待重放：{error}");
    }
    Ok(CreatedArtwork {
        artwork_id,
        branch_id,
    })
}

pub(crate) fn create_artwork_and_list(
    root: &Path,
    parent_id: Option<&str>,
    title: &str,
    branch_title: &str,
    source_path: &Path,
    backup_quick_enabled: bool,
) -> Result<LibraryTree, AppError> {
    create_artwork(
        root,
        parent_id,
        title,
        branch_title,
        source_path,
        backup_quick_enabled,
    )?;
    list_tree(root)
}

pub(crate) fn rename_node(root: &Path, id: &str, title: &str) -> Result<LibraryTree, AppError> {
    validate_title(title, keys::common::label::TITLE)?;
    let connection = open(root)?;
    let changed = connection
        .execute(
            "UPDATE library_nodes SET title = ?2, updated_ms = ?3
             WHERE id = ?1 AND trashed_ms IS NULL",
            params![id, title.trim(), now_ms()?],
        )
        .map_err(database_error)?;
    if changed == 0 {
        return Err(AppError::not_found(
            keys::errors::library::repository::tree::RENAME_NODE,
        ));
    }
    list_tree(root)
}

pub(crate) fn move_nodes(
    root: &Path,
    request: MoveLibraryNodesRequest,
) -> Result<LibraryTree, AppError> {
    let ids = validate_node_ids(&request.ids)?;
    let mut connection = open(root)?;
    let transaction = connection.transaction().map_err(database_error)?;
    ensure_group_parent(&transaction, request.parent_id.as_deref())?;
    let parent_map = load_parent_map(&transaction, false)?;
    ensure_nodes_exist(&ids, &parent_map)?;
    let selected = top_level_selection(&ids, &parent_map)?;
    let selected_set = selected.iter().cloned().collect::<HashSet<_>>();

    if let Some(parent_id) = request.parent_id.as_deref() {
        for id in &selected {
            if id == parent_id || is_descendant(&parent_map, parent_id, id)? {
                return Err(AppError::internal(
                    keys::errors::library::repository::tree::MOVE_NODES,
                ));
            }
        }
    }

    let old_parents = selected
        .iter()
        .filter_map(|id| parent_map.get(id))
        .cloned()
        .collect::<HashSet<_>>();
    let mut destination = sibling_ids(&transaction, request.parent_id.as_deref())?
        .into_iter()
        .filter(|id| !selected_set.contains(id))
        .collect::<Vec<_>>();
    let index = usize::try_from(request.index)
        .unwrap_or(usize::MAX)
        .min(destination.len());
    destination.splice(index..index, selected.iter().cloned());
    let now = now_ms()?;
    for id in &selected {
        transaction
            .execute(
                "UPDATE library_nodes SET parent_id = ?2, updated_ms = ?3 WHERE id = ?1",
                params![id, request.parent_id, now],
            )
            .map_err(database_error)?;
    }
    update_sibling_positions(&transaction, &destination)?;
    for parent_id in old_parents {
        if parent_id != request.parent_id {
            normalize_siblings(&transaction, parent_id.as_deref())?;
        }
    }
    transaction.commit().map_err(database_error)?;
    list_tree(root)
}

/// 下一个同级位置：未进回收站的兄弟里的 `MAX(position) + 1`。
pub(super) fn next_position(
    transaction: &Transaction<'_>,
    parent_id: Option<&str>,
) -> Result<i64, AppError> {
    transaction
        .query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM library_nodes
             WHERE parent_id IS ?1 AND trashed_ms IS NULL",
            [parent_id],
            |row| row.get(0),
        )
        .map_err(database_error)
}

pub(super) fn create_group_id(
    root: &Path,
    parent_id: Option<&str>,
    title: &str,
) -> Result<String, AppError> {
    validate_title(title, keys::common::label::GROUP_TITLE)?;
    let mut connection = open(root)?;
    let transaction = connection.transaction().map_err(database_error)?;
    ensure_group_parent(&transaction, parent_id)?;
    let id = new_id();
    let now = now_ms()?;
    let position = next_position(&transaction, parent_id)?;
    transaction
        .execute(
            "INSERT INTO library_nodes
             (id, parent_id, kind, title, position, created_ms, updated_ms)
             VALUES (?1, ?2, 'group', ?3, ?4, ?5, ?5)",
            params![id, parent_id, title.trim(), position, now],
        )
        .map_err(database_error)?;
    transaction.commit().map_err(database_error)?;
    Ok(id)
}

fn list_tree_with_connection(connection: &Connection) -> Result<LibraryTree, AppError> {
    let mut branch_statement = connection
        .prepare(
            "SELECT b.artwork_id, b.id, b.title, b.source_path,
                    (SELECT COUNT(*) FROM branches counted WHERE counted.artwork_id = b.artwork_id),
                    (SELECT COUNT(*) FROM branches notices WHERE notices.artwork_id = b.artwork_id
                       AND notices.backup_disable_notice_pending <> 0)
             FROM branches b
             WHERE b.id = (
               SELECT first.id FROM branches first
               WHERE first.artwork_id = b.artwork_id
               ORDER BY first.created_ms, first.id LIMIT 1
             )",
        )
        .map_err(database_error)?;
    let branch_rows = branch_statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                PrimaryBranch {
                    id: row.get(1)?,
                    title: row.get(2)?,
                    source_path: row.get(3)?,
                },
                row.get::<_, u64>(4)?,
                row.get::<_, u64>(5)?,
            ))
        })
        .map_err(database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(database_error)?;
    let branch_by_artwork = branch_rows
        .into_iter()
        .map(|(artwork_id, branch, count, notice_count)| {
            (artwork_id, (branch, count, notice_count))
        })
        .collect::<HashMap<_, _>>();

    let mut statement = connection
        .prepare(&format!(
            "SELECT n.id, n.parent_id, n.kind, n.title, n.position, n.updated_ms
             FROM library_nodes n
             WHERE {}
             ORDER BY n.parent_id, n.position, n.id",
            crate::projection::artwork_not_trashed("n")
        ))
        .map_err(database_error)?;
    let mut rows = statement
        .query_map([], |row| {
            Ok(LibraryNode {
                id: row.get(0)?,
                parent_id: row.get(1)?,
                kind: row.get(2)?,
                title: row.get(3)?,
                position: row.get(4)?,
                updated_ms: row.get(5)?,
                children: Vec::new(),
                artwork: None,
            })
        })
        .map_err(database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(database_error)?;

    let descriptions = connection
        .prepare("SELECT id, description FROM artworks")
        .map_err(database_error)?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(database_error)?
        .collect::<Result<HashMap<_, _>, _>>()
        .map_err(database_error)?;
    let mut group_count = 0;
    let mut artwork_count = 0;
    for node in &mut rows {
        if node.kind == "group" {
            group_count += 1;
        } else {
            artwork_count += 1;
            let primary = branch_by_artwork.get(&node.id);
            node.artwork = Some(ArtworkSummary {
                description: descriptions.get(&node.id).cloned().unwrap_or_default(),
                branch_count: primary.map_or(0, |(_, count, _)| *count),
                backup_disable_notice_count: primary.map_or(0, |(_, _, count)| *count),
                primary_branch: primary.map(|(branch, _, _)| branch.clone()),
                migration_failed_reason: None,
                // v6 单库没有 storage_root，作品数据都在仓库内。
                location: ArtworkLocation::Internal,
                storage_root: None,
                availability: ArtworkAvailability::Ready,
            });
        }
    }
    let nodes = build_tree(rows)?;
    Ok(LibraryTree {
        nodes,
        group_count,
        artwork_count,
    })
}

/// v7 作品树：只读根库，分支摘要来自 `branch_index`，不逐个打开作品库。
fn list_split_tree(root: &Path) -> Result<LibraryTree, AppError> {
    let connection = open(root)?;
    let mut branch_statement = connection
        .prepare(
            "SELECT artwork_id, branch_id, title, source_path, created_ms,
                    backup_disable_notice_pending
               FROM branch_index
              ORDER BY artwork_id, created_ms, branch_id",
        )
        .map_err(database_error)?;
    let branch_rows = branch_statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                PrimaryBranch {
                    id: row.get(1)?,
                    title: row.get(2)?,
                    source_path: row.get(3)?,
                },
                row.get::<_, i64>(4)?,
                row.get::<_, bool>(5)?,
            ))
        })
        .map_err(database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(database_error)?;
    let mut branch_by_artwork: HashMap<String, (PrimaryBranch, u64, u64)> = HashMap::new();
    for (artwork_id, branch, _created_ms, notice) in branch_rows {
        let entry = branch_by_artwork
            .entry(artwork_id)
            .or_insert_with(|| (branch.clone(), 0, 0));
        entry.1 += 1;
        entry.2 += u64::from(notice);
    }

    let mut statement = connection
        .prepare(&format!(
            "SELECT n.id, n.parent_id, n.kind, n.title, n.position, n.updated_ms
             FROM library_nodes n
             WHERE {}
             ORDER BY n.parent_id, n.position, n.id",
            crate::projection::artwork_not_trashed("n")
        ))
        .map_err(database_error)?;
    let mut rows = statement
        .query_map([], |row| {
            Ok(LibraryNode {
                id: row.get(0)?,
                parent_id: row.get(1)?,
                kind: row.get(2)?,
                title: row.get(3)?,
                position: row.get(4)?,
                updated_ms: row.get(5)?,
                children: Vec::new(),
                artwork: None,
            })
        })
        .map_err(database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(database_error)?;

    let descriptions = connection
        .prepare("SELECT id, description, migration_failed_reason, storage_root FROM artworks")
        .map_err(database_error)?
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ),
            ))
        })
        .map_err(database_error)?
        .collect::<Result<HashMap<_, _>, _>>()
        .map_err(database_error)?;
    let mut group_count = 0;
    let mut artwork_count = 0;
    for node in &mut rows {
        if node.kind == "group" {
            group_count += 1;
        } else {
            artwork_count += 1;
            let primary = branch_by_artwork.get(&node.id);
            let (description, migration_failed_reason, storage_root) =
                descriptions.get(&node.id).cloned().unwrap_or_default();
            let availability = if migration_failed_reason.is_some() {
                ArtworkAvailability::NotMigrated
            } else if artwork_root_present(root, &node.id) {
                ArtworkAvailability::Ready
            } else {
                ArtworkAvailability::Offline
            };
            node.artwork = Some(ArtworkSummary {
                description,
                branch_count: primary.map_or(0, |(_, count, _)| *count),
                backup_disable_notice_count: primary.map_or(0, |(_, _, count)| *count),
                primary_branch: primary.map(|(branch, _, _)| branch.clone()),
                location: if storage_root.is_some() {
                    ArtworkLocation::External
                } else {
                    ArtworkLocation::Internal
                },
                storage_root,
                migration_failed_reason: migration_failed_reason.as_deref().map(decode_stored),
                availability,
            });
        }
    }
    let nodes = build_tree(rows)?;
    Ok(LibraryTree {
        nodes,
        group_count,
        artwork_count,
    })
}

fn build_tree(rows: Vec<LibraryNode>) -> Result<Vec<LibraryNode>, AppError> {
    let known = rows
        .iter()
        .map(|node| node.id.as_str())
        .collect::<HashSet<_>>();
    for node in &rows {
        if let Some(parent_id) = node.parent_id.as_deref() {
            if !known.contains(parent_id) {
                return Err(AppError::not_found(
                    keys::errors::library::repository::tree::BUILD_TREE,
                )
                .with_param("nodeId", &node.id));
            }
        }
    }
    let mut children = HashMap::<Option<String>, Vec<LibraryNode>>::new();
    for node in rows {
        children
            .entry(node.parent_id.clone())
            .or_default()
            .push(node);
    }
    for siblings in children.values_mut() {
        siblings.sort_by(|left, right| {
            left.position
                .cmp(&right.position)
                .then_with(|| left.id.cmp(&right.id))
        });
    }
    fn attach(
        parent_id: Option<String>,
        children: &mut HashMap<Option<String>, Vec<LibraryNode>>,
        visiting: &mut HashSet<String>,
    ) -> Result<Vec<LibraryNode>, AppError> {
        let mut result = children.remove(&parent_id).unwrap_or_default();
        for node in &mut result {
            if !visiting.insert(node.id.clone()) {
                return Err(AppError::internal(
                    keys::errors::library::repository::tree::ATTACH,
                ));
            }
            node.children = attach(Some(node.id.clone()), children, visiting)?;
            visiting.remove(&node.id);
        }
        Ok(result)
    }
    let roots = attach(None, &mut children, &mut HashSet::new())?;
    if !children.is_empty() {
        return Err(AppError::internal(
            keys::errors::library::repository::tree::attach::TREE_CONTAINS_CYCLE,
        ));
    }
    Ok(roots)
}

fn ancestor_ids(
    id: &str,
    parents: &HashMap<String, Option<String>>,
) -> Result<Vec<String>, AppError> {
    let mut ancestors = Vec::new();
    let mut cursor = parents.get(id).cloned().flatten();
    let mut visited = HashSet::new();
    while let Some(parent_id) = cursor {
        if !visited.insert(parent_id.clone()) {
            return Err(AppError::internal(
                keys::errors::library::repository::tree::ATTACH,
            ));
        }
        ancestors.push(parent_id.clone());
        cursor = parents.get(&parent_id).cloned().flatten();
    }
    ancestors.reverse();
    Ok(ancestors)
}

pub(super) fn validate_node_ids(ids: &[String]) -> Result<Vec<String>, AppError> {
    if ids.is_empty() {
        return Err(AppError::internal(
            keys::errors::library::repository::tree::VALIDATE_NODE_IDS,
        ));
    }
    if ids.len() > MAX_MOVE_NODES {
        return Err(AppError::internal(
            keys::errors::library::repository::tree::validate_node_ids::TOO_MANY_MOVE_NODES,
        )
        .with_param("MAX_MOVE_NODES", MAX_MOVE_NODES));
    }
    let mut seen = HashSet::new();
    let normalized = ids
        .iter()
        .map(|id| id.trim())
        .filter(|id| !id.is_empty())
        .filter(|id| seen.insert((*id).to_owned()))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if normalized.is_empty() {
        return Err(AppError::invalid_input(
            keys::errors::library::repository::tree::validate_node_ids::NODE_ID_EMPTY,
        ));
    }
    Ok(normalized)
}

pub(super) fn load_parent_map(
    transaction: &Transaction<'_>,
    include_trashed: bool,
) -> Result<HashMap<String, Option<String>>, AppError> {
    let sql = if include_trashed {
        "SELECT id, parent_id FROM library_nodes"
    } else {
        "SELECT id, parent_id FROM library_nodes WHERE trashed_ms IS NULL"
    };
    let mut statement = transaction.prepare(sql).map_err(database_error)?;
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(database_error)?;
    rows.collect::<Result<HashMap<_, _>, _>>()
        .map_err(database_error)
}

pub(super) fn ensure_nodes_exist(
    ids: &[String],
    parents: &HashMap<String, Option<String>>,
) -> Result<(), AppError> {
    if let Some(id) = ids.iter().find(|id| !parents.contains_key(*id)) {
        return Err(AppError::not_found(
            keys::errors::library::repository::tree::ENSURE_NODES_EXIST,
        )
        .with_param("id", id));
    }
    Ok(())
}

pub(super) fn top_level_selection(
    ids: &[String],
    parents: &HashMap<String, Option<String>>,
) -> Result<Vec<String>, AppError> {
    let selected = ids.iter().cloned().collect::<HashSet<_>>();
    let mut result = Vec::new();
    for id in ids {
        let ancestors = ancestor_ids(id, parents)?;
        if ancestors
            .iter()
            .all(|ancestor| !selected.contains(ancestor))
        {
            result.push(id.clone());
        }
    }
    Ok(result)
}

fn is_descendant(
    parents: &HashMap<String, Option<String>>,
    candidate: &str,
    ancestor: &str,
) -> Result<bool, AppError> {
    Ok(ancestor_ids(candidate, parents)?
        .iter()
        .any(|id| id == ancestor))
}

pub(super) fn sibling_ids(
    transaction: &Transaction<'_>,
    parent_id: Option<&str>,
) -> Result<Vec<String>, AppError> {
    let mut statement = transaction
        .prepare(
            "SELECT id FROM library_nodes
             WHERE parent_id IS ?1 AND trashed_ms IS NULL ORDER BY position, id",
        )
        .map_err(database_error)?;
    let rows = statement
        .query_map([parent_id], |row| row.get(0))
        .map_err(database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(database_error)?;
    Ok(rows)
}

pub(super) fn update_sibling_positions(
    transaction: &Transaction<'_>,
    siblings: &[String],
) -> Result<(), AppError> {
    for (position, id) in siblings.iter().enumerate() {
        transaction
            .execute(
                "UPDATE library_nodes SET position = ?2 WHERE id = ?1",
                params![
                    id,
                    i64::try_from(position).map_err(|_| AppError::invalid_input(
                        keys::errors::library::repository::tree::UPDATE_SIBLING_POSITIONS
                    ))?
                ],
            )
            .map_err(database_error)?;
    }
    Ok(())
}

pub(super) fn normalize_siblings(
    transaction: &Transaction<'_>,
    parent_id: Option<&str>,
) -> Result<(), AppError> {
    let siblings = sibling_ids(transaction, parent_id)?;
    update_sibling_positions(transaction, &siblings)
}

pub(super) fn ensure_group_parent(
    transaction: &Transaction<'_>,
    parent_id: Option<&str>,
) -> Result<(), AppError> {
    let Some(parent_id) = parent_id else {
        return Ok(());
    };
    let kind: Option<String> = transaction
        .query_row(
            "SELECT kind FROM library_nodes WHERE id = ?1 AND trashed_ms IS NULL",
            [parent_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(database_error)?;
    match kind.as_deref() {
        Some("group") => Ok(()),
        Some("artwork") => Err(AppError::internal(
            keys::errors::library::repository::tree::ENSURE_GROUP_PARENT,
        )),
        _ => Err(AppError::not_found(
            keys::errors::library::repository::tree::ensure_group_parent::PARENT_GROUP_MISSING,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{open, test_support::Fixture};
    use super::*;

    #[test]
    fn creates_artwork_with_root_branch() {
        let fixture = Fixture::new();
        let connection = open(&fixture.root).unwrap();
        let row: (String, String, Option<String>) = connection
            .query_row(
                "SELECT artwork_id, title, head_history_id FROM branches WHERE id = ?1",
                [&fixture.artwork.branch_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row.0, fixture.artwork.artwork_id);
        assert_eq!(row.1, "Main");
        assert!(row.2.is_none());
    }

    #[test]
    fn artwork_nodes_reject_children() {
        let fixture = Fixture::new();
        let error = create_group_id(&fixture.root, Some(&fixture.artwork.artwork_id), "Invalid")
            .unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::tree::ENSURE_GROUP_PARENT
            ),
            "{error}"
        );
    }

    #[test]
    fn tree_search_includes_breadcrumb_and_source_path() {
        let fixture = Fixture::new();
        let results = search(&fixture.root, "first.psd").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, fixture.artwork.artwork_id);
        assert_eq!(results[0].breadcrumb, "Series / Portrait");
        assert_eq!(
            results[0].source_path.as_deref(),
            Some(
                crate::platform::path::display_path(&fixture.first_source.canonicalize().unwrap())
                    .as_str()
            )
        );
        assert_eq!(results[0].ancestor_ids.len(), 1);
    }

    #[test]
    fn moves_multiple_nodes_and_persists_order() {
        let fixture = Fixture::new();
        let alpha = create_group_id(&fixture.root, None, "Alpha").unwrap();
        let beta = create_group_id(&fixture.root, None, "Beta").unwrap();
        let destination = create_group_id(&fixture.root, None, "Destination").unwrap();
        move_nodes(
            &fixture.root,
            MoveLibraryNodesRequest {
                ids: vec![beta.clone(), alpha.clone()],
                parent_id: Some(destination.clone()),
                index: 0,
            },
        )
        .unwrap();

        let tree = list_tree(&fixture.root).unwrap();
        let destination_node = tree
            .nodes
            .iter()
            .find(|node| node.id == destination)
            .unwrap();
        let child_ids = destination_node
            .children
            .iter()
            .map(|node| node.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(child_ids, vec![beta.as_str(), alpha.as_str()]);
    }

    #[test]
    fn moving_parent_and_child_only_moves_parent() {
        let fixture = Fixture::new();
        let parent = create_group_id(&fixture.root, None, "Parent").unwrap();
        let child = create_group_id(&fixture.root, Some(&parent), "Child").unwrap();
        let destination = create_group_id(&fixture.root, None, "Destination").unwrap();
        move_nodes(
            &fixture.root,
            MoveLibraryNodesRequest {
                ids: vec![parent.clone(), child.clone()],
                parent_id: Some(destination.clone()),
                index: 0,
            },
        )
        .unwrap();
        let tree = list_tree(&fixture.root).unwrap();
        let destination_node = tree
            .nodes
            .iter()
            .find(|node| node.id == destination)
            .unwrap();
        assert_eq!(destination_node.children.len(), 1);
        assert_eq!(destination_node.children[0].id, parent);
        assert_eq!(destination_node.children[0].children[0].id, child);
    }

    #[test]
    fn rejects_move_into_descendant() {
        let fixture = Fixture::new();
        let parent = create_group_id(&fixture.root, None, "Parent").unwrap();
        let child = create_group_id(&fixture.root, Some(&parent), "Child").unwrap();
        let error = move_nodes(
            &fixture.root,
            MoveLibraryNodesRequest {
                ids: vec![parent],
                parent_id: Some(child),
                index: 0,
            },
        )
        .unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::library::repository::tree::MOVE_NODES),
            "{error}"
        );
    }

    #[test]
    fn creates_artwork_without_a_source_file() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();

        let created = create_artwork(&root, None, "Artwork", "Main", Path::new(""), false).unwrap();
        let branch = crate::history::list(
            &crate::storage::ArtworkHandle::new(&root, &created.artwork_id).unwrap(),
        )
        .unwrap()
        .branches
        .remove(0);
        assert_eq!(branch.source_path, "");

        // 空工作文件分支不进入自动备份调度，且同一仓库可创建多个无源 Artwork。
        let scheduled = crate::history::list_scheduled(&root).unwrap();
        assert!(scheduled
            .iter()
            .all(|branch| branch.id != created.branch_id));
        create_artwork(&root, None, "Second", "Main", Path::new(""), false).unwrap();
    }

    #[test]
    fn create_artwork_still_requires_an_existing_source_file_when_given() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        crate::library::initialize(&root).unwrap();

        let error = create_artwork(
            &root,
            None,
            "Artwork",
            "Main",
            Path::new("missing.psd"),
            false,
        )
        .unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::storage::NORMALIZE_SOURCE_PATH),
            "{error}"
        );
    }

    #[test]
    fn split_tree_reads_branch_summaries_from_the_root_projection() {
        let fixture = crate::library::test_support::SplitFixture::new();
        crate::projection::apply_artwork(&fixture.root, &fixture.artwork_id).unwrap();
        let second = fixture.insert_branch(&fixture.artwork_id, "Second");
        // 确保主分支仍是先创建的那条：同一毫秒内的创建时间不足以排序。
        fixture
            .artwork_connection(&fixture.artwork_id)
            .execute(
                "UPDATE branches SET created_ms = created_ms + 1000 WHERE id = ?1",
                [&second],
            )
            .unwrap();

        let tree = list_tree(&fixture.root).unwrap();
        let node = tree
            .nodes
            .iter()
            .find(|node| node.id == fixture.artwork_id)
            .unwrap();
        let summary = node.artwork.as_ref().unwrap();
        assert_eq!(summary.primary_branch.as_ref().unwrap().title, "Main");
        assert_eq!(
            summary.branch_count, 1,
            "第二条分支尚未重放，投影允许短暂过期"
        );
        assert!(summary.migration_failed_reason.is_none());

        crate::projection::apply_artwork(&fixture.root, &fixture.artwork_id).unwrap();
        let tree = list_tree(&fixture.root).unwrap();
        let node = tree
            .nodes
            .iter()
            .find(|node| node.id == fixture.artwork_id)
            .unwrap();
        assert_eq!(node.artwork.as_ref().unwrap().branch_count, 2);
    }

    #[test]
    fn split_search_uses_the_branch_projection() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let artwork = fixture.artwork_connection(&fixture.artwork_id);
        artwork
            .execute(
                "UPDATE branches SET source_path = 'C:/outside/main.psd',
                        source_path_key = 'c:/outside/main.psd' WHERE id = ?1",
                [&fixture.branch_id],
            )
            .unwrap();
        crate::projection::apply_artwork(&fixture.root, &fixture.artwork_id).unwrap();

        let results = search(&fixture.root, "main.psd").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, fixture.artwork_id);
        assert_eq!(
            results[0].source_path.as_deref(),
            Some("C:/outside/main.psd")
        );
    }

    #[test]
    fn split_create_artwork_writes_the_artwork_database_before_the_tree_row() {
        let fixture = crate::library::test_support::SplitFixture::new();
        let source = fixture._directory.path().join("source.psd");
        std::fs::write(&source, b"source").unwrap();

        let created = create_artwork(&fixture.root, None, "New", "Main", &source, false).unwrap();
        let database =
            crate::storage::artwork_database_path(&fixture.root, &created.artwork_id).unwrap();
        assert!(database.is_file());
        let root = fixture.root_connection();
        let node: i64 = root
            .query_row(
                "SELECT COUNT(*) FROM library_nodes WHERE id = ?1",
                [&created.artwork_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(node, 1);
        let branch = fixture
            .artwork_connection(&created.artwork_id)
            .query_row(
                "SELECT COUNT(*) FROM branches WHERE id = ?1",
                [&created.branch_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(branch, 1);
        let indexed: i64 = root
            .query_row(
                "SELECT COUNT(*) FROM branch_index WHERE branch_id = ?1",
                [&created.branch_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexed, 1);
    }
}
