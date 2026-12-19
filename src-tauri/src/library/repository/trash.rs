//! 作品树回收站：软删除、恢复、永久删除与清空。
//!
//! 永久删除一个 Artwork 时会同时改写 History 与 Authenticity 的表；所有表
//! 在同一个 SQLite 事务里提交，原子性由本模块的 `permanently_delete_trash_root`
//! 与 `permanent_deletion_rolls_back_when_a_cross_domain_delete_fails` 单测锁定。
//!
//! v7 之后删除分成两个动作：**移出库**只删根库记录，文件夹与作品库全部保留；**清理
//! 数据**才登记清理意图。库内作品的文件夹在仓库里，删元数据就该连目录一起删；外置
//! 作品的文件夹在用户的另一块盘上，默认只移出库，只有用户勾选（`clean_data`）才清理
//! 受管条目，且文件夹“空了才移除”。

use std::{collections::HashSet, path::Path};

use rusqlite::{params, OptionalExtension, Transaction};

use crate::error::{keys, AppError};
use crate::{
    cleanup,
    storage::{self, database_error, now_ms},
};

use super::super::model::{LibraryTrashEntry, LibraryTree};
use super::open;
use super::tree::{
    ensure_nodes_exist, list_tree, load_parent_map, normalize_siblings, sibling_ids,
    top_level_selection, update_sibling_positions, validate_node_ids,
};

pub(crate) fn trash_nodes(root: &Path, ids: &[String]) -> Result<LibraryTree, AppError> {
    let ids = validate_node_ids(ids)?;
    let mut connection = open(root)?;
    let transaction = connection.transaction().map_err(database_error)?;
    let parent_map = load_parent_map(&transaction, false)?;
    ensure_nodes_exist(&ids, &parent_map)?;
    let selected = top_level_selection(&ids, &parent_map)?;
    let now = now_ms()?;
    let affected_parents = selected
        .iter()
        .filter_map(|id| parent_map.get(id))
        .cloned()
        .collect::<HashSet<_>>();
    for id in &selected {
        transaction
            .execute(
                "WITH RECURSIVE subtree(id) AS (
                   SELECT id FROM library_nodes WHERE id = ?1 AND trashed_ms IS NULL
                   UNION ALL
                   SELECT child.id FROM library_nodes child
                   JOIN subtree ON child.parent_id = subtree.id
                   WHERE child.trashed_ms IS NULL
                 )
                 UPDATE library_nodes
                 SET trashed_ms = ?2,
                     trash_root_id = ?1,
                     restore_parent_id = CASE WHEN id = ?1 THEN parent_id ELSE NULL END,
                     restore_position = CASE WHEN id = ?1 THEN position ELSE NULL END,
                     parent_id = CASE WHEN id = ?1 THEN NULL ELSE parent_id END,
                     updated_ms = ?2
                 WHERE id IN (SELECT id FROM subtree)",
                params![id, now],
            )
            .map_err(database_error)?;
    }
    for parent_id in affected_parents {
        normalize_siblings(&transaction, parent_id.as_deref())?;
    }
    transaction.commit().map_err(database_error)?;
    list_tree(root)
}

pub(crate) fn list_trash(root: &Path) -> Result<Vec<LibraryTrashEntry>, AppError> {
    let connection = open(root)?;
    let mut statement = connection
        .prepare(
            "SELECT root.id, root.kind, root.title, root.trashed_ms,
                    (SELECT COUNT(*) - 1 FROM library_nodes member
                     WHERE member.trash_root_id = root.id),
                    (SELECT COUNT(*) FROM library_nodes member
                     WHERE member.trash_root_id = root.id AND member.kind = 'artwork'),
                    parent.title
             FROM library_nodes root
             LEFT JOIN library_nodes parent ON parent.id = root.restore_parent_id
             WHERE root.trashed_ms IS NOT NULL AND root.trash_root_id = root.id
             ORDER BY root.trashed_ms DESC, root.id",
        )
        .map_err(database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok(LibraryTrashEntry {
                id: row.get(0)?,
                kind: row.get(1)?,
                title: row.get(2)?,
                deleted_ms: row.get(3)?,
                descendant_count: row.get(4)?,
                artwork_count: row.get(5)?,
                original_parent_title: row.get(6)?,
            })
        })
        .map_err(database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(database_error)?;
    Ok(rows)
}

pub(crate) fn restore_trash(root: &Path, id: &str) -> Result<LibraryTree, AppError> {
    let mut connection = open(root)?;
    let transaction = connection.transaction().map_err(database_error)?;
    let entry: Option<(Option<String>, Option<i64>)> = transaction
        .query_row(
            "SELECT restore_parent_id, restore_position FROM library_nodes
             WHERE id = ?1 AND trashed_ms IS NOT NULL AND trash_root_id = id",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(database_error)?;
    let (stored_parent, stored_position) = entry.ok_or_else(|| {
        AppError::not_found(keys::errors::library::repository::trash::RESTORE_TRASH)
    })?;
    let restore_parent = match stored_parent {
        Some(parent_id)
            if transaction
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM library_nodes
                     WHERE id = ?1 AND kind = 'group' AND trashed_ms IS NULL)",
                    [&parent_id],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(database_error)? =>
        {
            Some(parent_id)
        }
        _ => None,
    };
    let mut destination = sibling_ids(&transaction, restore_parent.as_deref())?;
    let index = stored_position
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(destination.len())
        .min(destination.len());
    destination.insert(index, id.to_owned());
    transaction
        .execute(
            "WITH RECURSIVE subtree(id) AS (
               SELECT id FROM library_nodes WHERE id = ?1 AND trash_root_id = ?1
               UNION ALL
               SELECT child.id FROM library_nodes child JOIN subtree ON child.parent_id = subtree.id
               WHERE child.trash_root_id = ?1
             )
             UPDATE library_nodes
             SET trashed_ms = NULL, trash_root_id = NULL,
                 restore_parent_id = NULL, restore_position = NULL,
                 updated_ms = ?3,
                 parent_id = CASE WHEN id = ?1 THEN ?2 ELSE parent_id END
             WHERE id IN (SELECT id FROM subtree)",
            params![id, restore_parent, now_ms()?],
        )
        .map_err(database_error)?;
    update_sibling_positions(&transaction, &destination)?;
    transaction.commit().map_err(database_error)?;
    list_tree(root)
}

pub(crate) fn permanently_delete_trash(
    root: &Path,
    ids: &[String],
    clean_data: &[String],
) -> Result<Vec<String>, AppError> {
    let ids = validate_node_ids(ids)?;
    let clean_data = clean_data
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    let split = crate::storage::is_split_repository(root)?;
    let mut connection = open(root)?;
    let transaction = connection.transaction().map_err(database_error)?;
    let mut cleanup_ids = Vec::new();
    for id in ids {
        cleanup_ids.extend(if split {
            permanently_delete_split_trash_root(&transaction, &id, &clean_data)?
        } else {
            permanently_delete_trash_root(&transaction, &id)?
        });
    }
    transaction.commit().map_err(database_error)?;
    // 删除目录行会级联删除 artworks：会话里缓存的 id → storage_root 必须一起失效，
    // 否则作品 temp 清扫与画板 scrub 会继续按旧位置访问已经移出库的作品。
    crate::storage::invalidate_artwork_roots(root);
    Ok(cleanup_ids)
}

pub(crate) fn empty_trash(root: &Path, clean_data: &[String]) -> Result<Vec<String>, AppError> {
    let clean_data = clean_data
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    let split = crate::storage::is_split_repository(root)?;
    let mut connection = open(root)?;
    let transaction = connection.transaction().map_err(database_error)?;
    let ids = {
        let mut statement = transaction
            .prepare(
                "SELECT id FROM library_nodes
                 WHERE trashed_ms IS NOT NULL AND trash_root_id = id",
            )
            .map_err(database_error)?;
        let rows = statement
            .query_map([], |row| row.get(0))
            .map_err(database_error)?
            .collect::<Result<Vec<String>, _>>()
            .map_err(database_error)?;
        rows
    };
    let mut cleanup_ids = Vec::new();
    for id in ids {
        cleanup_ids.extend(if split {
            permanently_delete_split_trash_root(&transaction, &id, &clean_data)?
        } else {
            permanently_delete_trash_root(&transaction, &id)?
        });
    }
    transaction.commit().map_err(database_error)?;
    crate::storage::invalidate_artwork_roots(root);
    Ok(cleanup_ids)
}

/// 校验回收站根并列出它包含的 Artwork。
///
/// 两个删除入口共用同一道校验：只有「已进回收站且自身就是回收站根」的节点才能被
/// 永久删除，子树里的作品按 `trash_root_id` 一次找齐。
fn trashed_root_artworks(transaction: &Transaction<'_>, id: &str) -> Result<Vec<String>, AppError> {
    let exists: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM library_nodes
             WHERE id = ?1 AND trashed_ms IS NOT NULL AND trash_root_id = id)",
            [id],
            |row| row.get(0),
        )
        .map_err(database_error)?;
    if !exists {
        return Err(AppError::not_found(
            keys::errors::library::repository::trash::TRASHED_ROOT_ARTWORKS,
        )
        .with_param("id", id));
    }
    let mut statement = transaction
        .prepare(
            "SELECT id FROM library_nodes
             WHERE trash_root_id = ?1 AND kind = 'artwork'",
        )
        .map_err(database_error)?;
    let rows = statement
        .query_map([id], |row| row.get::<_, String>(0))
        .map_err(database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(database_error)?;
    Ok(rows)
}

/// v7 永久删除：根库只删目录行与投影行，按作品所在位置决定文件侧的动作。
///
/// 作品库与作品内的清理队列不再由根库直接删除：库内作品的整个目录进根队列，外置
/// 作品默认原地保留（一次认领就能重新导入），只有用户在勾选列表里选了它才登记
/// “清理受管数据”。在清理执行前，作品库文件留在原位，但所有入口都以根库目录为准。
fn permanently_delete_split_trash_root(
    transaction: &Transaction<'_>,
    id: &str,
    clean_data: &HashSet<&str>,
) -> Result<Vec<String>, AppError> {
    let artwork_ids = trashed_root_artworks(transaction, id)?;
    let mut cleanup_ids = Vec::new();
    for artwork_id in &artwork_ids {
        cleanup_ids.extend(enqueue_artwork_cleanup(
            transaction,
            artwork_id,
            clean_data,
        )?);
        transaction
            .execute(
                "DELETE FROM branch_index WHERE artwork_id = ?1",
                [artwork_id],
            )
            .map_err(database_error)?;
        transaction
            .execute(
                "DELETE FROM certification_index WHERE artwork_id = ?1",
                [artwork_id],
            )
            .map_err(database_error)?;
    }
    // 根库目录行级联删除 artworks；作品文件侧的清理意图已经登记，不受级联影响。
    transaction
        .execute("DELETE FROM library_nodes WHERE id = ?1", [id])
        .map_err(database_error)?;
    Ok(cleanup_ids)
}

/// 为一个即将移出库的作品登记文件侧的动作，返回清理条目标识。
///
/// - 库内作品：整个 `artworks/<id>` 目录进根队列（`repository_directory`）。
/// - 外置作品未勾选：什么都不登记，文件夹与作品库原样保留，以后可原样重新导入。
/// - 外置作品已勾选：登记 `external_directory`，执行时只删受管条目、空则移除目录。
fn enqueue_artwork_cleanup(
    transaction: &Transaction<'_>,
    artwork_id: &str,
    clean_data: &HashSet<&str>,
) -> Result<Vec<String>, AppError> {
    let row: Option<(String, Option<String>)> = transaction
        .query_row(
            "SELECT n.title, a.storage_root
               FROM artworks a
               JOIN library_nodes n ON n.id = a.id
              WHERE a.id = ?1",
            [artwork_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(database_error)?;
    // 作品行缺失时按库内处理：库内目录总是随元数据一起删，这里只是登记动作。
    let (title, storage_root) = row.unwrap_or_else(|| (artwork_id.to_owned(), None));
    match storage_root {
        Some(storage_root) => {
            if !clean_data.contains(artwork_id) {
                return Ok(Vec::new());
            }
            // 与勾选列表同一口径（`list_trash_external_artworks` 的 `has_managed_data`）：
            // 只读受管条目，不打开作品库。前端把没有受管数据的行禁用了，但后端不能原样
            // 采信——直接调命令把离线作品塞进勾选集合时，先删元数据、再让文件侧失败，
            // 界面会报“删除成功”而数据仍在另一块盘上。拒绝发生在任何副作用之前。
            if storage::managed_usage(Path::new(&storage_root)).is_none() {
                return Err(AppError::internal(
                    keys::errors::library::repository::trash::ENQUEUE_ARTWORK_CLEANUP,
                )
                .with_param("title", title));
            }
            Ok(vec![cleanup::enqueue_external_directory(
                transaction,
                &storage_root,
                artwork_id,
                "permanent_artwork_cleanup",
            )?])
        }
        None => Ok(vec![cleanup::enqueue_repository_directory(
            transaction,
            &format!("artworks/{artwork_id}"),
            "permanent_artwork_deletion",
        )?]),
    }
}

/// 永久删除一个回收站根及其元数据。
///
/// 跨领域表的顺序固定在同一个事务内：先登记 Artwork 目录清理，再清空分支对
/// 历史节点的引用（`history_nodes.created_on_branch_id` 是 `ON DELETE RESTRICT`），
/// 随后删除 `final_artifacts`（级联认证记录）与 `history_nodes`（级联边），最后
/// 删除 `library_nodes` 根。任一步失败都整体回滚，不留下半个作品。
fn permanently_delete_trash_root(
    transaction: &Transaction<'_>,
    id: &str,
) -> Result<Vec<String>, AppError> {
    let artwork_ids = trashed_root_artworks(transaction, id)?;
    let mut cleanup_ids = Vec::new();
    for artwork_id in artwork_ids {
        cleanup_ids.push(cleanup::enqueue_repository_directory(
            transaction,
            &format!("artworks/{artwork_id}"),
            "permanent_artwork_deletion",
        )?);
    }
    transaction
        .execute(
            "UPDATE branches SET head_history_id = NULL, created_from_history_id = NULL
             WHERE artwork_id IN (
               SELECT id FROM library_nodes WHERE trash_root_id = ?1 AND kind = 'artwork'
             )",
            [id],
        )
        .map_err(database_error)?;
    transaction
        .execute(
            "DELETE FROM final_artifacts WHERE branch_id IN (
               SELECT b.id FROM branches b
               JOIN library_nodes n ON n.id = b.artwork_id
               WHERE n.trash_root_id = ?1 AND n.kind = 'artwork'
             )",
            [id],
        )
        .map_err(database_error)?;
    transaction
        .execute(
            "DELETE FROM history_nodes WHERE artwork_id IN (
               SELECT id FROM library_nodes WHERE trash_root_id = ?1 AND kind = 'artwork'
             )",
            [id],
        )
        .map_err(database_error)?;
    transaction
        .execute("DELETE FROM library_nodes WHERE id = ?1", [id])
        .map_err(database_error)?;
    Ok(cleanup_ids)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::tree::create_group_id;
    use super::super::{open, test_support::Fixture};
    use super::*;
    use crate::library::test_support::SplitFixture;
    use crate::platform::path::display_path;

    #[test]
    fn trash_parent_and_child_is_idempotent_and_normalizes_root() {
        let fixture = Fixture::new();
        let parent = create_group_id(&fixture.root, None, "Parent").unwrap();
        let child = create_group_id(&fixture.root, Some(&parent), "Child").unwrap();
        trash_nodes(&fixture.root, &[parent.clone(), child]).unwrap();
        let trash = list_trash(&fixture.root).unwrap();
        assert_eq!(trash.len(), 1);
        assert_eq!(trash[0].id, parent);
        assert_eq!(trash[0].descendant_count, 1);
        let connection = open(&fixture.root).unwrap();
        let positions = connection
            .prepare(
                "SELECT position FROM library_nodes
                 WHERE parent_id IS NULL AND trashed_ms IS NULL ORDER BY position",
            )
            .unwrap()
            .query_map([], |row| row.get::<_, i64>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(positions, (0..positions.len() as i64).collect::<Vec<_>>());
    }

    #[test]
    fn restores_trashed_subtree_to_original_parent() {
        let fixture = Fixture::new();
        let parent = create_group_id(&fixture.root, None, "Parent").unwrap();
        let child = create_group_id(&fixture.root, Some(&parent), "Child").unwrap();
        trash_nodes(&fixture.root, std::slice::from_ref(&child)).unwrap();
        assert_eq!(list_trash(&fixture.root).unwrap().len(), 1);
        let restored = restore_trash(&fixture.root, &child).unwrap();
        let parent_node = restored
            .nodes
            .iter()
            .find(|node| node.id == parent)
            .unwrap();
        assert_eq!(parent_node.children[0].id, child);
        assert!(list_trash(&fixture.root).unwrap().is_empty());
    }

    #[test]
    fn permanently_deletes_only_from_trash() {
        let fixture = Fixture::new();
        let group = create_group_id(&fixture.root, None, "Discard").unwrap();
        let error =
            permanently_delete_trash(&fixture.root, std::slice::from_ref(&group), &[]).unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::trash::TRASHED_ROOT_ARTWORKS
            ),
            "{error}"
        );
        trash_nodes(&fixture.root, std::slice::from_ref(&group)).unwrap();
        permanently_delete_trash(&fixture.root, std::slice::from_ref(&group), &[]).unwrap();
        assert!(list_trash(&fixture.root).unwrap().is_empty());
        let exists: bool = open(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM library_nodes WHERE id = ?1)",
                [&group],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!exists);
    }

    #[test]
    fn permanently_deleted_artwork_removes_its_repository_directory() {
        let fixture = Fixture::new();
        let artwork_directory = fixture
            .root
            .join("artworks")
            .join(&fixture.artwork.artwork_id);
        fs::create_dir_all(&artwork_directory).unwrap();
        fs::write(artwork_directory.join("snapshot.bin"), b"snapshot").unwrap();
        trash_nodes(
            &fixture.root,
            std::slice::from_ref(&fixture.artwork.artwork_id),
        )
        .unwrap();

        let cleanup_ids = permanently_delete_trash(
            &fixture.root,
            std::slice::from_ref(&fixture.artwork.artwork_id),
            &[],
        )
        .unwrap();
        assert!(artwork_directory.is_dir());
        let report = crate::cleanup::run(&fixture.root, &cleanup_ids).unwrap();

        assert!(report.failures.is_empty());
        assert!(!artwork_directory.exists());
    }

    #[test]
    fn permanently_deletes_published_artwork_without_foreign_key_failure() {
        let fixture = Fixture::new();
        let external_output = fixture.root.parent().unwrap().join("published-output.jpg");
        fs::write(&external_output, b"published output").unwrap();
        let connection = open(&fixture.root).unwrap();
        connection
            .execute(
                "INSERT INTO history_nodes
                 (id, artwork_id, created_on_branch_id, parent_id, title, note, commit_kind,
                  is_checkpoint, created_ms, logical_size, chunk_file_size, sha256, chunk_count,
                  snapshot_path, delta_path)
                 VALUES ('published-history', ?1, ?2, NULL, 'Published', '', 'manual',
                         1, 1, 1, 1, ?3, 1, 'snapshots/published.lbc', NULL)",
                params![
                    fixture.artwork.artwork_id,
                    fixture.artwork.branch_id,
                    "A".repeat(64)
                ],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE branches SET head_history_id = 'published-history' WHERE id = ?1",
                [&fixture.artwork.branch_id],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO final_artifacts
                 (id, branch_id, history_id, source_path, source_sha256, media_type,
                  byte_size, created_ms)
                 VALUES ('published-artifact', ?1, 'published-history',
                         'artworks/published.png', ?2, 'image/png', 1, 1)",
                params![fixture.artwork.branch_id, "B".repeat(64)],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO certification_records
                 (id, final_artifact_id, branch_id, history_id, watermark_id,
                  trustmark_enabled, output_path, stored_path, output_sha256,
                  output_bytes, title, creator, rights_statement,
                  authentication_content, regions_json, created_ms)
                 VALUES ('published-record', 'published-artifact', ?1,
                         'published-history', NULL, 0, ?2,
                         'artworks/published-record.jpg', ?3, 16,
                         'Title', '', '', '', '[]', 1)",
                params![
                    fixture.artwork.branch_id,
                    display_path(&external_output),
                    "C".repeat(64)
                ],
            )
            .unwrap();
        drop(connection);
        trash_nodes(
            &fixture.root,
            std::slice::from_ref(&fixture.artwork.artwork_id),
        )
        .unwrap();

        let cleanup_ids = permanently_delete_trash(
            &fixture.root,
            std::slice::from_ref(&fixture.artwork.artwork_id),
            &[],
        )
        .unwrap();
        let report = crate::cleanup::run(&fixture.root, &cleanup_ids).unwrap();

        let connection = open(&fixture.root).unwrap();
        let remaining: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM library_nodes WHERE id = ?1",
                [&fixture.artwork.artwork_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
        assert!(report.failures.is_empty());
        assert!(external_output.is_file());
        let external_cleanup_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM pending_file_cleanup WHERE path_kind = 'external_file'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(external_cleanup_count, 0);
    }

    /// 永久删除同时改写 `library_nodes`、`branches`、`final_artifacts`、
    /// `certification_records`、`history_nodes` 与 `pending_file_cleanup`；
    /// 后续语句失败时整笔事务必须回滚，不能留下已清空的分支引用或已入队的目录。
    #[test]
    fn permanent_deletion_rolls_back_when_a_cross_domain_delete_fails() {
        let fixture = Fixture::new();
        let artwork_directory = format!("artworks/{}", fixture.artwork.artwork_id);
        let connection = open(&fixture.root).unwrap();
        connection
            .execute(
                "INSERT INTO history_nodes
                 (id, artwork_id, created_on_branch_id, parent_id, title, note, commit_kind,
                  is_checkpoint, created_ms, logical_size, chunk_file_size, sha256, chunk_count,
                  snapshot_path, delta_path)
                 VALUES ('rollback-history', ?1, ?2, NULL, 'Rollback', '', 'manual',
                         1, 1, 1, 1, ?3, 1, ?4, NULL)",
                params![
                    fixture.artwork.artwork_id,
                    fixture.artwork.branch_id,
                    "A".repeat(64),
                    format!("{artwork_directory}/snapshots/rollback.lbc")
                ],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE branches SET head_history_id = 'rollback-history' WHERE id = ?1",
                [&fixture.artwork.branch_id],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO final_artifacts
                 (id, branch_id, history_id, source_path, source_sha256, media_type,
                  byte_size, created_ms)
                 VALUES ('rollback-artifact', ?1, 'rollback-history',
                         'artworks/rollback.png', ?2, 'image/png', 1, 1)",
                params![fixture.artwork.branch_id, "B".repeat(64)],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO certification_records
                 (id, final_artifact_id, branch_id, history_id, watermark_id,
                  trustmark_enabled, output_path, stored_path, output_sha256,
                  output_bytes, title, creator, rights_statement,
                  authentication_content, regions_json, created_ms)
                 VALUES ('rollback-certification', 'rollback-artifact', ?1,
                         'rollback-history', NULL, 0, ?2,
                         'artworks/rollback-record.jpg', ?3, 16,
                         'Title', '', '', '', '[]', 1)",
                params![
                    fixture.artwork.branch_id,
                    display_path(&fixture.root.parent().unwrap().join("rollback.jpg")),
                    "C".repeat(64)
                ],
            )
            .unwrap();
        connection
            .execute_batch(
                "CREATE TRIGGER fail_final_artifact_delete
                 BEFORE DELETE ON final_artifacts
                 BEGIN SELECT RAISE(ABORT, 'injected cross-domain failure'); END;",
            )
            .unwrap();
        drop(connection);
        trash_nodes(
            &fixture.root,
            std::slice::from_ref(&fixture.artwork.artwork_id),
        )
        .unwrap();

        let error = permanently_delete_trash(
            &fixture.root,
            std::slice::from_ref(&fixture.artwork.artwork_id),
            &[],
        )
        .unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::storage::DATABASE_ERROR),
            "{error}"
        );

        let connection = open(&fixture.root).unwrap();
        let remains: (bool, Option<String>) = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM library_nodes
                               WHERE id = ?1 AND trashed_ms IS NOT NULL),
                        (SELECT head_history_id FROM branches WHERE id = ?2)",
                params![fixture.artwork.artwork_id, fixture.artwork.branch_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(remains.0, "失败的永久删除必须保留回收站项目");
        assert_eq!(remains.1.as_deref(), Some("rollback-history"));
        for table in ["final_artifacts", "certification_records"] {
            let count: i64 = connection
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 1, "{table}");
        }
        let queued: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM pending_file_cleanup WHERE path = ?1",
                [&artwork_directory],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(queued, 0, "回滚必须同时撤销清理入队");
    }

    #[test]
    fn split_permanent_deletion_removes_the_tree_rows_and_queues_the_directory() {
        let fixture = crate::library::test_support::SplitFixture::new();
        crate::projection::apply_artwork(&fixture.root, &fixture.artwork_id).unwrap();
        let directory =
            crate::storage::artwork_directory(&fixture.root, &fixture.artwork_id).unwrap();
        assert!(directory.is_dir());

        trash_nodes(&fixture.root, std::slice::from_ref(&fixture.artwork_id)).unwrap();
        let cleanup_ids = permanently_delete_trash(
            &fixture.root,
            std::slice::from_ref(&fixture.artwork_id),
            &[],
        )
        .unwrap();

        let root = fixture.root_connection();
        let remaining: i64 = root
            .query_row(
                "SELECT COUNT(*) FROM library_nodes WHERE id = ?1",
                [&fixture.artwork_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
        let indexed: i64 = root
            .query_row("SELECT COUNT(*) FROM branch_index", [], |row| row.get(0))
            .unwrap();
        assert_eq!(indexed, 0);
        let queued: i64 = root
            .query_row(
                "SELECT COUNT(*) FROM pending_file_cleanup
                 WHERE path_kind = 'repository_directory'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(queued, 1);
        drop(root);

        let report = crate::cleanup::run(&fixture.root, &cleanup_ids).unwrap();
        assert!(report.failures.is_empty());
        assert!(!directory.exists());
    }

    /// 外置作品到达回收站后的默认动作是「移出库」：根库行与投影消失，文件夹、
    /// 作品库与历史载荷原样保留，重新导入就是一次认领。
    #[test]
    fn external_artwork_deletion_only_removes_the_library_rows_by_default() {
        let fixture = SplitFixture::new();
        let (artwork_id, directory) = external_artwork(&fixture, "kept artwork");
        let second_branch = fixture.insert_branch(&artwork_id, "Second");
        let snapshots = directory.join("snapshots");
        fs::create_dir_all(&snapshots).unwrap();
        let snapshot = snapshots.join("kept.lbc");
        fs::write(&snapshot, b"payload").unwrap();
        crate::projection::apply_artwork(&fixture.root, &artwork_id).unwrap();

        trash_nodes(&fixture.root, std::slice::from_ref(&artwork_id)).unwrap();
        let cleanup_ids =
            permanently_delete_trash(&fixture.root, std::slice::from_ref(&artwork_id), &[])
                .unwrap();

        assert!(
            cleanup_ids.is_empty(),
            "未勾选清理数据时不应登记任何文件侧动作"
        );
        let root = fixture.root_connection();
        let remaining: i64 = root
            .query_row(
                "SELECT COUNT(*) FROM library_nodes WHERE id = ?1",
                [&artwork_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
        let indexed: i64 = root
            .query_row(
                "SELECT COUNT(*) FROM branch_index WHERE artwork_id = ?1",
                [&artwork_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexed, 0);
        let queued: i64 = root
            .query_row("SELECT COUNT(*) FROM pending_file_cleanup", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(queued, 0);
        drop(root);

        // 文件夹与作品库完好：重新导入拿回同一个作品 ID、同两条分支与投影。
        assert!(snapshot.is_file());
        assert!(directory
            .join(crate::storage::ARTWORK_DATABASE_NAME)
            .is_file());
        let tree = crate::library::import_artwork_and_list(&fixture.root, None, &directory, false)
            .unwrap();
        let imported = tree
            .nodes
            .iter()
            .find(|node| node.id == artwork_id)
            .expect("重新导入应拿回同一个作品 ID");
        assert_eq!(imported.artwork.as_ref().unwrap().branch_count, 2);
        let indexed: i64 = fixture
            .root_connection()
            .query_row(
                "SELECT COUNT(*) FROM branch_index WHERE artwork_id = ?1",
                [&artwork_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexed, 2);
        assert!(
            crate::storage::ArtworkHandle::new(&fixture.root, &artwork_id)
                .unwrap()
                .open()
                .is_ok()
        );
        assert!(!second_branch.is_empty());
    }

    /// 勾选清理数据：只删受管条目，用户放在同一个文件夹里的文件原样保留，目录保留。
    /// 库外条目不会被自动重放，必须先以显式 id 执行。
    #[test]
    fn external_artwork_cleanup_removes_only_managed_entries() {
        let fixture = SplitFixture::new();
        let (artwork_id, directory) = external_artwork(&fixture, "cleaned artwork");
        let snapshots = directory.join("snapshots");
        fs::create_dir_all(&snapshots).unwrap();
        fs::write(snapshots.join("a.lbc"), b"payload").unwrap();
        let user_file = directory.join("notes.txt");
        fs::write(&user_file, b"user file").unwrap();

        trash_nodes(&fixture.root, std::slice::from_ref(&artwork_id)).unwrap();
        let cleanup_ids = permanently_delete_trash(
            &fixture.root,
            std::slice::from_ref(&artwork_id),
            std::slice::from_ref(&artwork_id),
        )
        .unwrap();
        assert_eq!(cleanup_ids.len(), 1);

        // 空 id 是启动与「全部重试」的路径：库外条目必须留在队列里等确认。
        let automatic = crate::cleanup::run(&fixture.root, &[]).unwrap();
        assert_eq!(automatic.cleaned_count, 0);
        assert_eq!(automatic.pending_count, 1);
        assert!(user_file.is_file());

        let report = crate::cleanup::run(&fixture.root, &cleanup_ids).unwrap();
        assert!(report.failures.is_empty(), "{report:?}");
        assert!(!snapshots.exists());
        assert!(!directory
            .join(crate::storage::ARTWORK_DATABASE_NAME)
            .exists());
        assert!(user_file.is_file(), "受管范围之外的用户文件不能被删");
        assert!(directory.is_dir(), "还有用户文件时目录必须保留");
    }

    /// 受管条目删完、只剩系统文件时目录被移除；判空只忽略系统文件。
    #[test]
    fn external_artwork_cleanup_removes_the_folder_once_only_system_files_remain() {
        let fixture = SplitFixture::new();
        let (artwork_id, directory) = external_artwork(&fixture, "empty artwork");
        fs::write(directory.join("desktop.ini"), b"[.ShellClassInfo]").unwrap();

        trash_nodes(&fixture.root, std::slice::from_ref(&artwork_id)).unwrap();
        let cleanup_ids = permanently_delete_trash(
            &fixture.root,
            std::slice::from_ref(&artwork_id),
            std::slice::from_ref(&artwork_id),
        )
        .unwrap();
        let report = crate::cleanup::run(&fixture.root, &cleanup_ids).unwrap();

        assert!(report.failures.is_empty(), "{report:?}");
        assert!(!directory.exists());
    }

    /// 清空回收站只清理被勾选的外置作品；未勾选的作品文件夹与作品库完整保留。
    #[test]
    fn empty_trash_only_cleans_the_checked_external_artworks() {
        let fixture = SplitFixture::new();
        let (checked, checked_directory) = external_artwork(&fixture, "checked artwork");
        let (kept, kept_directory) = external_artwork(&fixture, "kept artwork");
        for directory in [&checked_directory, &kept_directory] {
            fs::create_dir_all(directory.join("snapshots")).unwrap();
            fs::write(directory.join("snapshots").join("a.lbc"), b"payload").unwrap();
        }
        trash_nodes(&fixture.root, &[checked.clone(), kept.clone()]).unwrap();

        let cleanup_ids = empty_trash(&fixture.root, std::slice::from_ref(&checked)).unwrap();
        let report = crate::cleanup::run(&fixture.root, &cleanup_ids).unwrap();

        assert!(report.failures.is_empty(), "{report:?}");
        assert!(!checked_directory.exists());
        assert!(kept_directory.is_dir());
        assert!(kept_directory
            .join(crate::storage::ARTWORK_DATABASE_NAME)
            .is_file());
        let remaining: i64 = fixture
            .root_connection()
            .query_row("SELECT COUNT(*) FROM artworks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining, 1, "只有 fixture 自带的库内作品还在");
    }

    /// 离线作品不能靠后端直连勾选「清理数据」：勾选列表把离线行禁用了，但后端不能
    /// 原样采信。入队前按同一口径复核可达，拒绝发生在任何副作用之前——元数据仍在
    /// 回收站里，清理队列里也没有留下一条删不掉的条目。
    #[test]
    fn an_offline_artwork_is_refused_for_clean_data() {
        let fixture = SplitFixture::new();
        let (artwork_id, directory) = external_artwork(&fixture, "unplugged artwork");
        fs::create_dir_all(directory.join("snapshots")).unwrap();
        fs::write(directory.join("snapshots").join("a.lbc"), b"payload").unwrap();
        trash_nodes(&fixture.root, std::slice::from_ref(&artwork_id)).unwrap();
        // 盘没插：整个作品根读不到。
        fs::remove_dir_all(&directory).unwrap();

        let error = permanently_delete_trash(
            &fixture.root,
            std::slice::from_ref(&artwork_id),
            std::slice::from_ref(&artwork_id),
        )
        .unwrap_err();

        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::trash::ENQUEUE_ARTWORK_CLEANUP
            ),
            "{error}"
        );
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::repository::trash::ENQUEUE_ARTWORK_CLEANUP
            ),
            "{error}"
        );
        let still_trashed: bool = fixture
            .root_connection()
            .query_row(
                "SELECT trashed_ms IS NOT NULL FROM library_nodes WHERE id = ?1",
                [&artwork_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(still_trashed, "被拒绝的清理不能先删掉回收站行");
        assert!(crate::cleanup::list_pending(&fixture.root)
            .unwrap()
            .is_empty());
    }

    /// 入队时可达、执行前拔盘：条目必须留队并写下原因，盘挂回来后还能从队列里重试。
    /// 按成功出队会丢掉删除意图，界面上这一轮还显示删除成功。
    #[test]
    fn an_external_cleanup_entry_survives_an_unplugged_disk() {
        let fixture = SplitFixture::new();
        let (artwork_id, directory) = external_artwork(&fixture, "unplugged later");
        fs::create_dir_all(directory.join("snapshots")).unwrap();
        fs::write(directory.join("snapshots").join("a.lbc"), b"payload").unwrap();
        trash_nodes(&fixture.root, std::slice::from_ref(&artwork_id)).unwrap();
        let cleanup_ids = permanently_delete_trash(
            &fixture.root,
            std::slice::from_ref(&artwork_id),
            std::slice::from_ref(&artwork_id),
        )
        .unwrap();
        assert_eq!(cleanup_ids.len(), 1);

        let unplugged = fixture._directory.path().join("unplugged-snapshot");
        fs::rename(&directory, &unplugged).unwrap();
        let failed = crate::cleanup::run(&fixture.root, &cleanup_ids).unwrap();
        assert_eq!(failed.failures.len(), 1, "{failed:?}");
        assert!(
            failed.failures[0].error.contains_key(crate::i18n::keys::errors::cleanup::remove_external_artwork_directory::EXTERNAL_ARTWORK_FOLDER_UNAVAILABLE),
            "{failed:?}"
        );
        let pending = crate::cleanup::list_pending(&fixture.root).unwrap();
        assert_eq!(pending.len(), 1, "不可达不能按成功出队");
        assert!(pending[0]
            .last_error
            .as_ref()
            .is_some_and(|error| error.contains_key(crate::i18n::keys::errors::cleanup::remove_external_artwork_directory::EXTERNAL_ARTWORK_FOLDER_UNAVAILABLE)));

        fs::rename(&unplugged, &directory).unwrap();
        let retried = crate::cleanup::run(&fixture.root, &cleanup_ids).unwrap();
        assert!(retried.failures.is_empty(), "{retried:?}");
        assert!(crate::cleanup::list_pending(&fixture.root)
            .unwrap()
            .is_empty());
        assert!(!directory
            .join(crate::storage::ARTWORK_DATABASE_NAME)
            .exists());
    }

    fn external_artwork(
        fixture: &crate::library::test_support::SplitFixture,
        name: &str,
    ) -> (String, std::path::PathBuf) {
        let directory = fixture._directory.path().join(name);
        fs::create_dir_all(&directory).unwrap();
        crate::library::import_artwork_and_list(&fixture.root, None, &directory, false).unwrap();
        let artwork_id = fixture
            .root_connection()
            .query_row(
                "SELECT id FROM artworks WHERE storage_root = ?1",
                [display_path(&directory.canonicalize().unwrap())],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        (artwork_id, directory)
    }
}
