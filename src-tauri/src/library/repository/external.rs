//! 外置作品在回收站里的清理目标。
//!
//! 回收站的永久删除对库内与外置作品是两件事：库内作品的文件夹在仓库里，删掉元数据
//! 就该连目录一起删；外置作品的文件夹是用户的另一个盘上的目录，默认只“移出库”，
//! 只有用户逐项勾选才清理受管数据。本模块为确认框提供那份勾选列表。
//!
//! 列表只回答三件事：哪些外置作品在回收站里、文件夹在不在、受管数据占多少。判定
//! 与树加载同一口径（只 `stat`，不打开作品库），占用是受管目录的元数据之和。

use std::path::Path;

use serde::Serialize;

use crate::error::AppError;
use crate::storage;

/// 回收站里的一个外置作品。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrashExternalArtwork {
    pub(crate) artwork_id: String,
    pub(crate) title: String,
    /// 所属回收站根：界面上它决定这条在哪个条目的确认框里出现。
    pub(crate) trash_root_id: String,
    pub(crate) storage_root: String,
    /// 文件夹现在有本应用的受管数据可清理（不要求作品库还在）。没有受管数据的
    /// 行不可勾选——删也删不出东西，允许勾只会得到一次失败。
    pub(crate) has_managed_data: bool,
    /// 受管条目的字节与文件数；没有可清理的受管数据时为空。作品根下非受管条目只计数。
    pub(crate) managed_bytes: Option<u64>,
    pub(crate) managed_files: Option<u64>,
    pub(crate) other_entries: Option<u64>,
}

pub(crate) fn list_trash_external_artworks(
    root: &Path,
) -> Result<Vec<TrashExternalArtwork>, AppError> {
    let connection = storage::open_repository(root)?;
    let mut statement = connection
        .prepare(
            "SELECT n.id, n.title, n.trash_root_id, a.storage_root
               FROM library_nodes n
               JOIN artworks a ON a.id = n.id
              WHERE n.kind = 'artwork' AND n.trashed_ms IS NOT NULL
                AND a.storage_root IS NOT NULL
              ORDER BY n.trash_root_id, n.position, n.id",
        )
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    drop(statement);

    Ok(rows
        .into_iter()
        .map(|(artwork_id, title, trash_root_id, storage_root)| {
            // 目录读不到或已经没有受管条目时，这一行没有可清理的数据：不打开作品库、
            // 不创建任何文件，也不去猜原因。
            let usage = storage::managed_usage(Path::new(&storage_root));
            TrashExternalArtwork {
                title,
                trash_root_id: trash_root_id.unwrap_or_else(|| artwork_id.clone()),
                artwork_id,
                has_managed_data: usage.is_some(),
                storage_root,
                managed_bytes: usage.map(|usage| usage.bytes),
                managed_files: usage.map(|usage| usage.files),
                other_entries: usage.map(|usage| usage.other_entries),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::library::test_support::SplitFixture;
    use crate::platform::path::display_path;

    fn external_artwork(fixture: &SplitFixture, name: &str) -> (String, std::path::PathBuf) {
        let directory = fixture._directory.path().join(name);
        fs::create_dir_all(&directory).unwrap();
        crate::library::import_artwork_and_list(&fixture.root, None, &directory, false).unwrap();
        let artwork_id = storage::open_repository(&fixture.root)
            .unwrap()
            .query_row(
                "SELECT id FROM artworks WHERE storage_root = ?1",
                [display_path(&directory.canonicalize().unwrap())],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        (artwork_id, directory)
    }

    #[test]
    fn lists_only_trashed_external_artworks_with_managed_usage() {
        let fixture = SplitFixture::new();
        let (external_id, directory) = external_artwork(&fixture, "external artwork");
        let snapshots = directory.join("snapshots");
        fs::create_dir_all(&snapshots).unwrap();
        fs::write(snapshots.join("a.lbc"), b"payload").unwrap();
        // 作品根下的用户文件不是作品数据：只计数，不算进占用。
        fs::write(directory.join("notes.txt"), b"user").unwrap();
        fs::write(directory.join("Thumbs.db"), b"thumbs").unwrap();

        // 未进回收站时不出现在列表里：这是一份删除确认用的清单。
        assert!(list_trash_external_artworks(&fixture.root)
            .unwrap()
            .is_empty());

        crate::library::trash_nodes(&fixture.root, std::slice::from_ref(&external_id)).unwrap();
        let listed = list_trash_external_artworks(&fixture.root).unwrap();

        assert_eq!(listed.len(), 1, "{listed:?}");
        let entry = &listed[0];
        assert_eq!(entry.artwork_id, external_id);
        assert_eq!(entry.trash_root_id, external_id);
        assert!(entry.has_managed_data);
        assert_eq!(
            entry.storage_root,
            display_path(&directory.canonicalize().unwrap())
        );
        assert!(entry.managed_bytes.unwrap() >= 7, "{entry:?}");
        assert_eq!(entry.other_entries, Some(1));
        // 库内作品即使进了回收站也不在这份清单里：它的目录总随元数据一起删除。
        crate::library::trash_nodes(&fixture.root, std::slice::from_ref(&fixture.artwork_id))
            .unwrap();
        assert_eq!(
            list_trash_external_artworks(&fixture.root).unwrap().len(),
            1
        );
    }

    #[test]
    fn reports_an_offline_artwork_without_managed_usage() {
        let fixture = SplitFixture::new();
        let (external_id, directory) = external_artwork(&fixture, "moved artwork");
        crate::library::trash_nodes(&fixture.root, std::slice::from_ref(&external_id)).unwrap();
        // 文件夹被移走（盘未连接）：没有可清理的受管数据，勾选列表据此禁用这一行。
        fs::remove_dir_all(&directory).unwrap();

        let listed = list_trash_external_artworks(&fixture.root).unwrap();

        assert_eq!(listed.len(), 1);
        assert!(!listed[0].has_managed_data);
        assert_eq!(listed[0].managed_bytes, None);
        assert_eq!(listed[0].other_entries, None);
    }
}
