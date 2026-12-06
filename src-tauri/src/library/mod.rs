mod model;
mod repository;
mod schema;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod upgrade;

use tauri::State;

#[cfg(feature = "headless")]
pub(crate) use model::CreatedArtwork;
/// 无头 `list-tree` 子命令需要递归遍历节点统计总数；产品命令与单元测试都不经这里引用，
/// 因此只在无头构建下再导出，否则 `cargo test` 会报未使用导入。
#[cfg(feature = "headless")]
pub(crate) use model::LibraryNode;
pub(crate) use model::{
    CreateArtworkRequest, LibrarySearchResult, LibraryTrashEntry, LibraryTree,
    MoveLibraryNodesRequest, RepositoryPathState, RepositoryStatus,
};
/// 不带列表返回的创建入口：无头入口与 GUI use-case 共用同一实现。
#[cfg(any(test, feature = "headless"))]
pub(crate) use repository::create_artwork;
/// GUI 与 headless 共享的 use-case 入口。命令适配器只保留 Tauri 类型与错误映射。
pub(crate) use repository::{
    check_existing, create_artwork_and_list, create_group, database_path, empty_trash,
    import_artwork_and_list, initialize, initialize_v7, inspect_path, list_external_artworks,
    list_trash, list_trash_external_artworks, list_tree, move_external_artwork_to_internal,
    move_nodes, open_existing, permanently_delete_trash, relocate_external_artwork,
    relocate_external_artworks_by_directory, rename_node, restore_trash, search, trash_nodes,
    ExternalArtworkDetail, ExternalMoveReport, ExternalRelocationReport, RelocatedArtwork,
    TrashExternalArtwork,
};
#[cfg(test)]
pub(crate) use schema::take_integrity_check_count;
pub(crate) use schema::validate_v7_repository;

/// 旧版单库格式的版本号（v6），供无头入口的预检判断「仓库是否旧于当前版本」。
///
/// 更旧的仓库必须显式升级，不再静默迁移；v7 由运行期按 v7 打开。升级目标见
/// `storage::SPLIT_SCHEMA_VERSION`。
#[cfg_attr(not(feature = "headless"), allow(dead_code))] // 只有无头预检与测试调用。
pub(crate) fn current_schema_version() -> i64 {
    schema::SCHEMA_VERSION
}

/// v7 根库中可用的作品 ID（排除迁移失败的作品）。
///
/// 跨作品流程用它枚举作品，不根据目录里是否存在 `artwork.sqlite3` 猜测：升级残留
/// 也可能留下同名文件。回收站里的作品仍要参与清理、备份与空间统计，因此这里包含
/// 它们；只处理作品树中作品的流程（调度、节点校验）用 [`active_artwork_ids`]。
pub(crate) fn artwork_ids(root: &std::path::Path) -> Result<Vec<String>, String> {
    query_artwork_ids(root, false, false)
}

/// 仓库目录内的作品 ID：排除 `storage_root` 指向仓库外的外置作品。
///
/// 整仓备份只复制仓库目录，副本校验也必须按同一范围枚举：外置作品的作品库不在
/// 副本里，可用性由那块盘决定，不能作为「备份失败」或「仓库损坏」的理由。
pub(crate) fn repository_artwork_ids(root: &std::path::Path) -> Result<Vec<String>, String> {
    query_artwork_ids(root, false, true)
}

/// 仍在作品树中的作品 ID：回收站里的作品不参与自动备份调度与节点校验。
pub(crate) fn active_artwork_ids(root: &std::path::Path) -> Result<Vec<String>, String> {
    query_artwork_ids(root, true, false)
}

fn query_artwork_ids(
    root: &std::path::Path,
    active_only: bool,
    repository_only: bool,
) -> Result<Vec<String>, String> {
    // v6 单库没有 `storage_root` / `migration_failed_reason` 两列；只有 v7 才按它们过滤。
    let split = crate::storage::is_split_repository(root)?;
    let storage_root = if split { "a.storage_root" } else { "NULL" };
    let migration = if split {
        "a.migration_failed_reason IS NULL"
    } else {
        "1 = 1"
    };
    let filter = if active_only {
        format!("{migration} AND n.trashed_ms IS NULL")
    } else {
        migration.to_owned()
    };
    let sql = format!(
        "SELECT a.id, {storage_root} FROM artworks a JOIN library_nodes n ON n.id = a.id
         WHERE {filter}
         ORDER BY a.id"
    );
    let connection = crate::storage::open_repository(root)?;
    let mut statement = connection
        .prepare(&sql)
        .map_err(crate::storage::database_error)?;
    let ids = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(crate::storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(crate::storage::database_error)?;
    Ok(ids
        .into_iter()
        .filter(|(_, storage_root)| !repository_only || storage_root.is_none())
        .map(|(id, _)| id)
        .collect())
}

/// 与 [`artwork_ids`] 同一范围的连接版：在调用方已有的根库连接或事务上枚举。
///
/// 投影标记、清理标记这类根库聚合要在已有事务里各枚举一次，为此再开一条根库连接会
/// 拿到另一个快照（重放时甚至会与自己的写事务互等），所以留出这个连接版入口，两处
/// 共用一份枚举口径。`artworks.id` 外键指向 `library_nodes` 并在删除时级联，两个表
/// 不会出现孤儿行，因此不必 JOIN 回去。
pub(crate) fn artwork_ids_in(connection: &rusqlite::Connection) -> Result<Vec<String>, String> {
    let mut statement = connection
        .prepare("SELECT id FROM artworks WHERE migration_failed_reason IS NULL ORDER BY id")
        .map_err(crate::storage::database_error)?;
    let ids = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(crate::storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(crate::storage::database_error)?;
    Ok(ids)
}

/// 把作品 ID 列表转成成员集合，供修剪与逐条比对复用。
pub(crate) fn known_artworks(all: &[String]) -> std::collections::HashSet<&str> {
    all.iter().map(String::as_str).collect()
}

/// 修剪指向已不存在作品的 ID，返回集合是否有改动。
pub(crate) fn prune_deleted(
    ids: &mut Vec<String>,
    known: &std::collections::HashSet<&str>,
) -> bool {
    let before = ids.len();
    ids.retain(|id| known.contains(id.as_str()));
    ids.len() != before
}

/// v7 根库里拆库迁移失败的作品 ID（`migration_failed_reason` 非空）。
///
/// 它们的载荷仍留在原位置、作品库不可用：扫描类流程要把这些作品当作「不可读作品」
/// 跳过，而不是把仍在盘上的文件当成孤儿。v6 单库没有这一列，返回空列表。
pub(crate) fn migration_failed_artwork_ids(root: &std::path::Path) -> Result<Vec<String>, String> {
    if !crate::storage::is_split_repository(root)? {
        return Ok(Vec::new());
    }
    let connection = crate::storage::open_repository(root)?;
    let mut statement = connection
        .prepare("SELECT id FROM artworks WHERE migration_failed_reason IS NOT NULL ORDER BY id")
        .map_err(crate::storage::database_error)?;
    let ids = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(crate::storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(crate::storage::database_error)?;
    Ok(ids)
}

/// 作品在根库中的展示事实：标题与是否在回收站。
///
/// v7 起作品级连接指向 `artworks/<id>/artwork.sqlite3`，其中没有 `artworks` /
/// `library_nodes`；作品标题与回收站状态只能从根库读。v6 单库时根库即作品库，
/// 读法相同，因此不按版本分支。作品不在 `artworks`（或节点不是作品）时返回 `None`。
pub(crate) struct ArtworkFacts {
    pub(crate) title: String,
    pub(crate) trashed: bool,
}

pub(crate) fn artwork_facts(
    root: &std::path::Path,
    artwork_id: &str,
) -> Result<Option<ArtworkFacts>, String> {
    use rusqlite::OptionalExtension;
    crate::storage::open_repository(root)?
        .query_row(
            "SELECT n.title, n.trashed_ms FROM artworks a
             JOIN library_nodes n ON n.id = a.id
             WHERE a.id = ?1 AND n.kind = 'artwork'",
            [artwork_id],
            |row| {
                let trashed_ms: Option<i64> = row.get(1)?;
                Ok(ArtworkFacts {
                    title: row.get(0)?,
                    trashed: trashed_ms.is_some(),
                })
            },
        )
        .optional()
        .map_err(crate::storage::database_error)
}

/// 把作品的「最后更新」时间推到根库。
///
/// 作品树排序与「最近更新」用 `artworks.updated_ms` / `library_nodes.updated_ms`，
/// 两列属于根库；v7 作品库里没有这两张表，作品库事务里写不了，所以跨库调用方单独调用。
/// 它自己是一笔独立事务：调用方要在作品库写事务之前调用并传播错误，写失败时整次业务
/// 都还没开始，不会留下「业务已写、时间没动」的半完成状态。
pub(crate) fn touch_artwork_updated_ms(
    root: &std::path::Path,
    artwork_id: &str,
    updated_ms: i64,
) -> Result<(), String> {
    let mut connection = crate::storage::open_repository(root)?;
    let transaction = connection
        .transaction()
        .map_err(crate::storage::database_error)?;
    transaction
        .execute(
            "UPDATE artworks SET updated_ms = ?2 WHERE id = ?1",
            rusqlite::params![artwork_id, updated_ms],
        )
        .map_err(crate::storage::database_error)?;
    transaction
        .execute(
            "UPDATE library_nodes SET updated_ms = ?2 WHERE id = ?1",
            rusqlite::params![artwork_id, updated_ms],
        )
        .map_err(crate::storage::database_error)?;
    transaction.commit().map_err(crate::storage::database_error)
}

use crate::{app::command_runtime::OperationDomain, app::usecases, app::OperationCoordinator};

#[tauri::command]
pub(crate) async fn get_repository_status(
    coordinator: State<'_, OperationCoordinator>,
) -> Result<RepositoryStatus, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Repository, |context| {
            usecases::library::repository_status(context)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn list_library_tree(
    coordinator: State<'_, OperationCoordinator>,
) -> Result<LibraryTree, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Library, |context| {
            usecases::library::list_tree(context)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn search_library(
    coordinator: State<'_, OperationCoordinator>,
    query: String,
) -> Result<Vec<LibrarySearchResult>, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Library, move |context| {
            usecases::library::search(context, query)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn create_library_group(
    coordinator: State<'_, OperationCoordinator>,
    parent_id: Option<String>,
    title: String,
) -> Result<LibraryTree, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Library, move |context| {
            usecases::library::create_group(context, parent_id, title)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn rename_library_node(
    coordinator: State<'_, OperationCoordinator>,
    id: String,
    title: String,
) -> Result<LibraryTree, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Library, move |context| {
            usecases::library::rename_node(context, id, title)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn trash_library_nodes(
    coordinator: State<'_, OperationCoordinator>,
    ids: Vec<String>,
) -> Result<LibraryTree, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Library, move |context| {
            usecases::library::trash_nodes(context, ids)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn list_library_trash(
    coordinator: State<'_, OperationCoordinator>,
) -> Result<Vec<LibraryTrashEntry>, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Library, |context| {
            usecases::library::list_trash(context)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn restore_library_trash(
    coordinator: State<'_, OperationCoordinator>,
    id: String,
) -> Result<LibraryTree, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Library, move |context| {
            usecases::library::restore_trash(context, id)
        })
        .await
        .map_err(String::from)
}

#[tauri::command]
pub(crate) async fn move_library_nodes(
    coordinator: State<'_, OperationCoordinator>,
    request: MoveLibraryNodesRequest,
) -> Result<LibraryTree, String> {
    let coordinator = coordinator.inner().clone();
    coordinator
        .spawn(OperationDomain::Library, move |context| {
            usecases::library::move_nodes(context, request)
        })
        .await
        .map_err(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// v6 单库没有 `storage_root` / `migration_failed_reason` 两列。这两个过滤条件
    /// 只属于 v7：旧库上照抄它们会让作品列表与备份范围查询直接报 `no such column`，
    /// 整个仓库打不开。
    #[test]
    fn legacy_single_database_artwork_queries_do_not_reference_v7_columns() {
        const ARTWORK_ID: &str = "legacy-artwork";
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        initialize(&root).unwrap();
        let now = crate::storage::now_ms().unwrap();
        {
            let connection = crate::storage::open_repository(&root).unwrap();
            connection
                .execute(
                    "INSERT INTO library_nodes
                       (id, parent_id, kind, title, position, created_ms, updated_ms)
                     VALUES (?1, NULL, 'artwork', 'Legacy', 0, ?2, ?2)",
                    rusqlite::params![ARTWORK_ID, now],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO artworks (id, description, created_ms, updated_ms)
                     VALUES (?1, '', ?2, ?2)",
                    rusqlite::params![ARTWORK_ID, now],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO branches
                       (id, artwork_id, title, source_path, source_path_key, created_ms, updated_ms)
                     VALUES ('legacy-branch', ?1, 'Main', 'C:/outside/main.psd',
                             'c:/outside/main.psd', ?2, ?2)",
                    rusqlite::params![ARTWORK_ID, now],
                )
                .unwrap();
        }

        assert_eq!(artwork_ids(&root).unwrap(), vec![ARTWORK_ID]);
        assert_eq!(active_artwork_ids(&root).unwrap(), vec![ARTWORK_ID]);
        assert_eq!(repository_artwork_ids(&root).unwrap(), vec![ARTWORK_ID]);
        assert!(
            migration_failed_artwork_ids(&root).unwrap().is_empty(),
            "v6 没有迁移失败标记，不能把整批作品都当失败"
        );
    }
}
