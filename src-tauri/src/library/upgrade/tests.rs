use std::{
    collections::{hash_map::DefaultHasher, BTreeMap},
    fs,
    hash::{Hash, Hasher},
    io::Cursor,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use rusqlite::{params, types::ValueRef, Connection};

use super::*;
use crate::{
    backup::chunk_file::{ChunkFile, ChunkTask, ChunkWriteOptions, ChunkingConfig},
    cancel::CancelToken,
};

struct Fixture {
    /// 只为持有临时目录生命周期，测试不直接读取。
    #[allow(dead_code)]
    directory: tempfile::TempDir,
    root: PathBuf,
    artworks: Vec<String>,
    /// 与 `artworks` 一一对应的分支 ID；逐表比对要用它取源库的行数。
    branches: Vec<String>,
    failed_artwork: Option<String>,
    payload: PathBuf,
}

impl Fixture {
    fn root_connection(&self) -> Connection {
        storage::open_repository(&self.root).unwrap()
    }

    fn artwork_connection(&self, artwork_id: &str) -> Connection {
        storage::ArtworkHandle::new(&self.root, artwork_id)
            .unwrap()
            .open()
            .unwrap()
    }

    fn staging(&self) -> state::Staging {
        state::find_staging(&self.root)
            .unwrap()
            .expect("暂存应存在")
    }
}

/// 冻结的旧布局：来自 `tests/fixtures/upgrade/v<n>.sql`，不再由当前 v6 结构逐级降级
/// 生成。只有明确重新导出时才会变化（见 `regenerate_frozen_migration_fixtures`）。
fn frozen_schema(version: i64) -> &'static str {
    match version {
        1 => include_str!("../../../tests/fixtures/upgrade/v1.sql"),
        2 => include_str!("../../../tests/fixtures/upgrade/v2.sql"),
        3 => include_str!("../../../tests/fixtures/upgrade/v3.sql"),
        4 => include_str!("../../../tests/fixtures/upgrade/v4.sql"),
        5 => include_str!("../../../tests/fixtures/upgrade/v5.sql"),
        6 => include_str!("../../../tests/fixtures/upgrade/v6.sql"),
        other => panic!("没有冻结的迁移夹具：v{other}"),
    }
}

/// 按冻结的旧布局建一个可直接打开的仓库：数据库只有结构与 `repository_meta`，
/// 作品行与载荷由调用方写入。
fn create_frozen_repository(root: &Path, version: i64) {
    fs::create_dir_all(root.join("artworks")).unwrap();
    fs::create_dir_all(root.join("temp")).unwrap();
    let connection = storage::create_database(&storage::database_path(root)).unwrap();
    connection.execute_batch(frozen_schema(version)).unwrap();
}

fn seed(version: i64, artwork_count: usize, with_failure: bool) -> Fixture {
    build(version, artwork_count, with_failure, true)
}

/// 一张表的行数与内容摘要。中断前后逐表比对用：只比行数会漏掉「删一行、加一行」，
/// 摘要让同数量下的改写也能被发现。
type TableSnapshot = (i64, u64);

fn has_table(connection: &Connection, table: &str) -> bool {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |row| row.get::<_, i64>(0),
        )
        .map(|value| value != 0)
        .unwrap_or(false)
}

fn table_names(connection: &Connection) -> Vec<String> {
    let mut statement = connection
        .prepare(
            "SELECT name FROM sqlite_master
              WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
              ORDER BY name",
        )
        .unwrap();
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

/// 扫描整张表并按值算摘要；`NULL`、整数、实数、文本与二进制各带一个类型前缀，
/// 避免不同列型拼出同一串字节。
fn table_snapshot(connection: &Connection, table: &str) -> TableSnapshot {
    let mut statement = connection
        .prepare(&format!("SELECT * FROM \"{table}\""))
        .unwrap();
    let column_count = statement.column_count();
    let mut rows = statement.query([]).unwrap();
    let mut hasher = DefaultHasher::new();
    let mut rows_seen = 0i64;
    while let Some(row) = rows.next().unwrap() {
        for index in 0..column_count {
            match row.get_ref(index).unwrap() {
                ValueRef::Null => 0u8.hash(&mut hasher),
                ValueRef::Integer(value) => {
                    1u8.hash(&mut hasher);
                    value.hash(&mut hasher);
                }
                ValueRef::Real(value) => {
                    2u8.hash(&mut hasher);
                    value.to_bits().hash(&mut hasher);
                }
                ValueRef::Text(bytes) => {
                    3u8.hash(&mut hasher);
                    bytes.hash(&mut hasher);
                }
                ValueRef::Blob(bytes) => {
                    4u8.hash(&mut hasher);
                    bytes.hash(&mut hasher);
                }
            }
        }
        rows_seen += 1;
    }
    (rows_seen, hasher.finish())
}

fn snapshot_database(connection: &Connection) -> BTreeMap<String, TableSnapshot> {
    table_names(connection)
        .into_iter()
        .map(|table| {
            let snapshot = table_snapshot(connection, &table);
            (table, snapshot)
        })
        .collect()
}

fn repository_snapshot(root: &Path) -> BTreeMap<String, TableSnapshot> {
    snapshot_database(&storage::open_repository(root).unwrap())
}

/// 在旧仓库里补上「除作品树与历史之外」的领域行：成品、认证、素材板、历史边、
/// 清理队列与整仓备份记录。拆库迁移逐表都有非零行，漏搬一张表就不再是 0 对 0。
///
/// 冻结夹具各版本的表形状不同：`pin_boards*` 只在 v5 起是当前形状（v2–v4 是旧的
/// `pin_board_images`），`repository_backup_runs` 只在 v5/v6 存在，因此按表存在与否
/// 分别种入；不存在的表留空，比对侧同样跳过。
fn seed_artwork_domain(
    connection: &Connection,
    root: &Path,
    artwork_id: &str,
    branch_id: &str,
    head_id: &str,
    now: i64,
    digest: &str,
) {
    // 历史边：补一个父节点并把现有 head 挂上去，边表才有真实的一行。
    let parent_id = storage::new_id();
    let parent_path = format!("artworks/{artwork_id}/snapshots/{parent_id}.lbc");
    connection
        .execute(
            "INSERT INTO history_nodes
               (id, artwork_id, created_on_branch_id, title, created_ms, logical_size,
                chunk_file_size, sha256, chunk_count, snapshot_path)
             VALUES (?1, ?2, ?3, 'Parent', ?4, 10, 20, ?5, 1, ?6)",
            params![parent_id, artwork_id, branch_id, now, digest, parent_path],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE history_nodes SET parent_id = ?1 WHERE id = ?2",
            params![parent_id, head_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO history_edges (child_history_id, parent_history_id, delta_path, delta_size)
             VALUES (?1, ?2, ?3, 2048)",
            params![
                head_id,
                parent_id,
                format!("artworks/{artwork_id}/deltas/{head_id}.lbd")
            ],
        )
        .unwrap();
    let parent_file = root.join(&parent_path);
    fs::create_dir_all(parent_file.parent().unwrap()).unwrap();
    fs::write(&parent_file, b"payload-parent").unwrap();

    if has_table(connection, "final_artifacts") {
        let artifact_id = storage::new_id();
        connection
            .execute(
                "INSERT INTO final_artifacts
                   (id, branch_id, history_id, source_path, source_sha256, media_type,
                    byte_size, created_ms)
                 VALUES (?1, ?2, ?3, 'C:/exports/final.png', ?4, 'image/png', 4096, ?5)",
                params![artifact_id, branch_id, head_id, digest, now],
            )
            .unwrap();
        if has_table(connection, "certification_configs") {
            connection
                .execute(
                    "INSERT INTO certification_configs (branch_id, title, creator, updated_ms)
                     VALUES (?1, 'Config', 'Creator', ?2)",
                    params![branch_id, now],
                )
                .unwrap();
        }
        if has_table(connection, "certification_records") {
            let record_id = storage::new_id();
            connection
                .execute(
                    "INSERT INTO certification_records
                       (id, final_artifact_id, branch_id, history_id, trustmark_enabled,
                        output_path, stored_path, output_sha256, output_bytes, title, creator,
                        rights_statement, authentication_content, created_ms)
                     VALUES (?1, ?2, ?3, ?4, 0, 'C:/exports/final-signed.jpg', ?5, ?6, 4096,
                             'Record', 'Creator', '', '', ?7)",
                    params![
                        record_id,
                        artifact_id,
                        branch_id,
                        head_id,
                        format!("artworks/{artwork_id}/artifacts/{branch_id}/{record_id}.jpg"),
                        digest,
                        now
                    ],
                )
                .unwrap();
        }
    }

    if has_table(connection, "pin_board_items") {
        connection
            .execute(
                "INSERT INTO pin_boards
                   (id, artwork_id, name, sort_order, now_step, max_step, revision,
                    created_ms, updated_ms)
                 VALUES (1, ?1, 'Board', 0, 1, 1, ?2, ?3, ?3)",
                params![artwork_id, "0".repeat(64), now],
            )
            .unwrap();
        for (item_id, kind) in [(11, 0), (12, 1)] {
            connection
                .execute(
                    "INSERT INTO pin_board_items (id, board_id, kind, created_ms)
                     VALUES (?1, 1, ?2, ?3)",
                    params![item_id, kind, now],
                )
                .unwrap();
        }
        if has_table(connection, "pin_board_bitmaps") {
            connection
                .execute(
                    "INSERT INTO pin_board_bitmaps (item_id, file_path, width, height)
                     VALUES (11, ?1, 8, 8)",
                    [format!("artworks/{artwork_id}/boards/1/11.dds")],
                )
                .unwrap();
        }
        if has_table(connection, "pin_board_texts") {
            connection
                .execute(
                    "INSERT INTO pin_board_texts
                       (item_id, text, font_family, font_size, color, align,
                        measured_width, measured_height)
                     VALUES (12, '旧文字', 'sans-serif', 20.0, '#112233', 'left', 60.0, 30.0)",
                    [],
                )
                .unwrap();
        }
        if has_table(connection, "pin_board_strokes") {
            connection
                .execute(
                    "INSERT INTO pin_board_items (id, board_id, kind, created_ms)
                     VALUES (13, 1, 2, ?1)",
                    [now],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO pin_board_strokes
                       (item_id, tool, color, stroke_width, width, height, geometry)
                     VALUES (13, 0, '#000000', 1.0, 10.0, 10.0, ?1)",
                    [vec![7u8; 16]],
                )
                .unwrap();
        }
        let transform = r#"{"points":[[0.0,0.0],[1.0,0.0],[1.0,1.0],[0.0,1.0]],"uv":[[0.0,0.0],[1.0,0.0],[1.0,1.0],[0.0,1.0]]}"#;
        for (item_id, layer) in [(11, 1), (12, 0)] {
            connection
                .execute(
                    "INSERT INTO pin_board_history
                       (board_id, item_id, step, deleted, layer, sort_order, transform_json)
                     VALUES (1, ?1, 0, 0, ?2, 0, ?3)",
                    params![item_id, layer, transform],
                )
                .unwrap();
        }
    }

    if has_table(connection, "pending_file_cleanup") {
        for (path_kind, path, reason) in [
            (
                "external_file",
                "C:/exports/old.jpg".to_owned(),
                "publish_failed",
            ),
            (
                "repository_file",
                format!("artworks/{artwork_id}/snapshots/ghost.lbc"),
                "history_branch_deletion",
            ),
            ("repository_file", "temp/scratch.bin".to_owned(), "scratch"),
        ] {
            connection
                .execute(
                    "INSERT INTO pending_file_cleanup
                       (id, path_kind, path, reason, created_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![storage::new_id(), path_kind, path, reason, now],
                )
                .unwrap();
        }
    }

    if has_table(connection, "repository_backup_runs") {
        connection
            .execute(
                "INSERT INTO repository_backup_runs
                   (id, backup_path, repository_path, file_count, total_bytes,
                    history_nodes, final_artifacts, certification_records, created_ms)
                 VALUES (?1, 'D:/backups/2026-12-03', 'C:/library', 12, 4096, 2, 1, 1, ?2)",
                params![storage::new_id(), now],
            )
            .unwrap();
    }
}

/// `frozen = false` 只用重新导出夹具：按当前 `downgrade_to_version` 现场生成旧布局。
fn build(version: i64, artwork_count: usize, with_failure: bool, frozen: bool) -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("repository");
    if frozen {
        create_frozen_repository(&root, version);
    } else {
        crate::library::initialize(&root).unwrap();
    }
    let now = storage::now_ms().unwrap();
    let digest = "a".repeat(64);
    let connection = storage::open_repository(&root).unwrap();

    let mut artworks = Vec::new();
    let mut branches = Vec::new();
    let mut heads = Vec::new();
    for index in 0..artwork_count {
        let artwork_id = storage::new_id();
        let branch_id = storage::new_id();
        let history_id = storage::new_id();
        connection
            .execute(
                "INSERT INTO library_nodes (id, kind, title, position, created_ms, updated_ms)
                 VALUES (?1, 'artwork', ?2, ?3, ?4, ?4)",
                params![artwork_id, format!("Artwork {index}"), index as i64, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO artworks (id, created_ms, updated_ms) VALUES (?1, ?2, ?2)",
                params![artwork_id, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO branches
                   (id, artwork_id, title, source_path, source_path_key, created_ms, updated_ms)
                 VALUES (?1, ?2, 'Main', ?3, ?4, ?5, ?5)",
                params![
                    branch_id,
                    artwork_id,
                    format!("C:/outside/{branch_id}.psd"),
                    format!("c:/outside/{branch_id}.psd"),
                    now
                ],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO history_nodes
                   (id, artwork_id, created_on_branch_id, title, created_ms, logical_size,
                    chunk_file_size, sha256, chunk_count, snapshot_path)
                 VALUES (?1, ?2, ?3, 'Node', ?4, 10, 20, ?5, 1, ?6)",
                params![
                    history_id,
                    artwork_id,
                    branch_id,
                    now,
                    digest,
                    format!("artworks/{artwork_id}/snapshots/{history_id}.lbc")
                ],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE branches SET head_history_id = ?1 WHERE id = ?2",
                params![history_id, branch_id],
            )
            .unwrap();
        let payload = storage::artwork_directory(&root, &artwork_id)
            .unwrap()
            .join("snapshots")
            .join(format!("{history_id}.lbc"));
        fs::create_dir_all(payload.parent().unwrap()).unwrap();
        fs::write(&payload, format!("payload-{index}")).unwrap();
        if index == 0 {
            seed_artwork_domain(
                &connection,
                &root,
                &artwork_id,
                &branch_id,
                &history_id,
                now,
                &digest,
            );
        }
        artworks.push(artwork_id);
        branches.push(branch_id);
        heads.push(history_id);
    }

    let failed_artwork = if with_failure {
        let invalid = "not-a-uuid".to_owned();
        connection
            .execute(
                "INSERT INTO library_nodes (id, kind, title, position, created_ms, updated_ms)
                 VALUES (?1, 'artwork', 'Broken', ?2, ?3, ?3)",
                params![invalid, artwork_count as i64, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO artworks (id, created_ms, updated_ms) VALUES (?1, ?2, ?2)",
                params![invalid, now],
            )
            .unwrap();
        Some(invalid)
    } else {
        None
    };
    drop(connection);

    if !frozen && version != CURRENT_SOURCE_VERSION {
        let connection = storage::open_repository(&root).unwrap();
        crate::library::schema::downgrade_to_version(&connection, version);
    }

    // 载荷只认第一件作品的 head 快照：种子里另有父节点的快照文件，按目录列举取
    // 「第一个」会随机落到两者之一。
    let payload = storage::artwork_directory(&root, &artworks[0])
        .unwrap()
        .join("snapshots")
        .join(format!("{}.lbc", heads[0]));
    Fixture {
        directory,
        root,
        artworks,
        branches,
        failed_artwork,
        payload,
    }
}

fn request(action: UpgradeAction) -> UpgradeRequest {
    UpgradeRequest {
        action,
        delete_old_version: false,
        take_over_expired_lease: false,
        cleanup_old_root: false,
    }
}

fn run_action(root: &Path, action: UpgradeAction) -> Result<UpgradeReport, AppError> {
    run(
        root,
        &request(action),
        &|_, _, _| {},
        &CancelToken::standalone(),
    )
}

fn run_request(root: &Path, request: UpgradeRequest) -> Result<UpgradeReport, AppError> {
    run(root, &request, &|_, _, _| {}, &CancelToken::standalone())
}

fn version_of(database: &Path) -> i64 {
    storage::open_database(database)
        .unwrap()
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM repository_meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

/// 源库里归在这件作品下的各表行数。旧版本没有的表直接跳过——比对侧同样不要求它。
///
/// 这些语句覆盖拆库迁移的全部搬运目标：作品树、历史与边、成品、认证、素材板、
/// 清理队列。`pending_file_cleanup` 只算会进作品库的那部分（`artworks/<id>/...`）。
const ARTWORK_SOURCE_COUNTS: &[(&str, &str)] = &[
    (
        "branches",
        "SELECT COUNT(*) FROM branches WHERE artwork_id = ?1",
    ),
    (
        "history_nodes",
        "SELECT COUNT(*) FROM history_nodes WHERE artwork_id = ?1",
    ),
    (
        "history_edges",
        "SELECT COUNT(*) FROM history_edges
          WHERE child_history_id IN (
                  SELECT id FROM history_nodes WHERE artwork_id = ?1)",
    ),
    (
        "final_artifacts",
        "SELECT COUNT(*) FROM final_artifacts
          WHERE branch_id IN (SELECT id FROM branches WHERE artwork_id = ?1)",
    ),
    (
        "certification_configs",
        "SELECT COUNT(*) FROM certification_configs
          WHERE branch_id IN (SELECT id FROM branches WHERE artwork_id = ?1)",
    ),
    (
        "certification_records",
        "SELECT COUNT(*) FROM certification_records
          WHERE branch_id IN (SELECT id FROM branches WHERE artwork_id = ?1)",
    ),
    (
        "pin_boards",
        "SELECT COUNT(*) FROM pin_boards WHERE artwork_id = ?1",
    ),
    (
        "pin_board_items",
        "SELECT COUNT(*) FROM pin_board_items
          WHERE board_id IN (SELECT id FROM pin_boards WHERE artwork_id = ?1)",
    ),
    (
        "pin_board_bitmaps",
        "SELECT COUNT(*) FROM pin_board_bitmaps
          WHERE item_id IN (
                  SELECT id FROM pin_board_items
                   WHERE board_id IN (SELECT id FROM pin_boards WHERE artwork_id = ?1))",
    ),
    (
        "pin_board_texts",
        "SELECT COUNT(*) FROM pin_board_texts
          WHERE item_id IN (
                  SELECT id FROM pin_board_items
                   WHERE board_id IN (SELECT id FROM pin_boards WHERE artwork_id = ?1))",
    ),
    (
        "pin_board_strokes",
        "SELECT COUNT(*) FROM pin_board_strokes
          WHERE item_id IN (
                  SELECT id FROM pin_board_items
                   WHERE board_id IN (SELECT id FROM pin_boards WHERE artwork_id = ?1))",
    ),
    (
        "pin_board_history",
        "SELECT COUNT(*) FROM pin_board_history
          WHERE board_id IN (SELECT id FROM pin_boards WHERE artwork_id = ?1)",
    ),
    (
        "pending_file_cleanup",
        "SELECT COUNT(*) FROM pending_file_cleanup
          WHERE path_kind <> 'external_file'
            AND path LIKE ('artworks/' || ?1 || '/%')",
    ),
];

fn source_artwork_counts(connection: &Connection, artwork_id: &str) -> Vec<(&'static str, i64)> {
    ARTWORK_SOURCE_COUNTS
        .iter()
        .filter(|(table, _)| has_table(connection, table))
        .map(|(table, sql)| {
            let count: i64 = connection
                .query_row(sql, [artwork_id], |row| row.get(0))
                .unwrap();
            (*table, count)
        })
        .collect()
}

fn query_count(connection: &Connection, table: &str) -> i64 {
    connection
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn upgrades_every_supported_source_version() {
    for version in 1..=6 {
        let fixture = seed(version, 1, false);
        let source = fixture.root_connection();
        // 升级前先量一遍源库：行数逐表记下，领域表是否真的种上也要先确认。
        let source_snapshot = snapshot_database(&source);
        let source_counts = source_artwork_counts(&source, &fixture.artworks[0]);
        let seeded_boards = has_table(&source, "pin_board_items");
        let seeded_backup_runs = has_table(&source, "repository_backup_runs");
        drop(source);

        let report = run_action(&fixture.root, UpgradeAction::Build).unwrap();
        assert_eq!(report.status, UpgradeStatus::Committed, "v{version}");
        assert!(report.self_check.as_ref().unwrap().passed);
        assert_eq!(
            storage::repository_schema_version(&fixture.root).unwrap(),
            TARGET_SCHEMA_VERSION,
            "v{version}"
        );
        let root = fixture.root_connection();
        let batch: String = root
            .query_row(
                "SELECT value FROM repository_meta WHERE key = 'upgrade_batch_id'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(Some(batch), report.batch_id);
        assert!(
            storage::artwork_database_path(&fixture.root, &fixture.artworks[0])
                .unwrap()
                .is_file()
        );
        let artwork = fixture.artwork_connection(&fixture.artworks[0]);

        // 根库逐表行数与源库一致：作品树、作品身份与整仓备份记录都真的搬过去了。
        assert_eq!(
            query_count(&root, "library_nodes"),
            source_snapshot["library_nodes"].0,
            "v{version} 的 library_nodes 行数"
        );
        assert_eq!(
            query_count(&root, "artworks"),
            source_snapshot["artworks"].0,
            "v{version} 的 artworks 行数"
        );
        if seeded_backup_runs {
            assert_eq!(
                query_count(&root, "repository_backup_runs"),
                source_snapshot["repository_backup_runs"].0,
                "v{version} 的 repository_backup_runs 行数"
            );
            let (backup_path, total_bytes): (String, i64) = root
                .query_row(
                    "SELECT backup_path, total_bytes FROM repository_backup_runs",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(backup_path, "D:/backups/2026-12-03", "v{version}");
            assert_eq!(total_bytes, 4096, "v{version}");
        }

        // 分支投影按源数据建立，并且成品锁定来自源库的 `final_artifacts`。
        let projected_branch: i64 = root
            .query_row(
                "SELECT COUNT(*) FROM branch_index WHERE branch_id = ?1",
                [&fixture.branches[0]],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(projected_branch, 1, "v{version} 的分支投影");
        let locked: i64 = root
            .query_row(
                "SELECT final_artifact_locked FROM branch_index WHERE branch_id = ?1",
                [&fixture.branches[0]],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(locked, 1, "v{version} 的成品锁定必须来自源库的成品行");

        // 作品库逐表行数与源库一致。这几张表在任何版本都必须有种子行，否则比对
        // 退化成 0 对 0，漏搬一张表同样「通过」。
        for (table, expected) in &source_counts {
            assert_eq!(
                query_count(&artwork, table),
                *expected,
                "v{version} 的 {table} 行数必须与源库一致"
            );
        }
        for table in [
            "history_edges",
            "final_artifacts",
            "certification_configs",
            "certification_records",
            "pending_file_cleanup",
        ] {
            let expected = source_counts
                .iter()
                .find(|(name, _)| *name == table)
                .map(|(_, count)| *count)
                .unwrap_or_default();
            assert!(expected > 0, "v{version} 的 {table} 必须有种子行");
        }

        // 关键字段等值：摘要、路径与标题都按种子值比对，不看长度、不看是否存在。
        let (artifact_path, artifact_sha): (String, String) = artwork
            .query_row(
                "SELECT source_path, source_sha256 FROM final_artifacts",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(artifact_path, "C:/exports/final.png", "v{version}");
        assert_eq!(artifact_sha, "a".repeat(64), "v{version}");
        let (title, creator, output_sha): (String, String, String) = artwork
            .query_row(
                "SELECT title, creator, output_sha256 FROM certification_records",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(title, "Record", "v{version}");
        assert_eq!(creator, "Creator", "v{version}");
        assert_eq!(output_sha, "a".repeat(64), "v{version}");

        if seeded_boards {
            let board_name: String = artwork
                .query_row("SELECT name FROM pin_boards", [], |row| row.get(0))
                .unwrap();
            assert_eq!(board_name, "Board", "v{version}");
            let bitmap_path: String = artwork
                .query_row("SELECT file_path FROM pin_board_bitmaps", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(
                bitmap_path,
                format!("artworks/{}/boards/1/11.dds", fixture.artworks[0]),
                "v{version}"
            );
            let text: String = artwork
                .query_row("SELECT text FROM pin_board_texts", [], |row| row.get(0))
                .unwrap();
            assert_eq!(text, "旧文字", "v{version}");
        }

        // 清理队列按归属分流后总量守恒，库外条目始终留在根库。
        let artwork_cleanup = query_count(&artwork, "pending_file_cleanup");
        let root_cleanup = query_count(&root, "pending_file_cleanup");
        assert_eq!(
            artwork_cleanup + root_cleanup,
            source_snapshot["pending_file_cleanup"].0,
            "v{version} 的清理队列总量"
        );
        assert_eq!(artwork_cleanup, 1, "v{version} 的作品目录条目进作品库");
        let external_path: String = root
            .query_row(
                "SELECT path FROM pending_file_cleanup WHERE path_kind = 'external_file'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(external_path, "C:/exports/old.jpg", "v{version}");

        let staging = fixture.staging();
        assert_eq!(
            staging.state.as_ref().unwrap().phase,
            UpgradePhase::Committed
        );
        assert!(staging.done.is_some());
        assert!(staging.old_root_path().is_file());
        assert_eq!(version_of(&staging.old_root_path()), version);
        assert!(report.old_root_kept);
        assert_eq!(fs::read(&fixture.payload).unwrap(), b"payload-0");
    }
}

#[test]
fn a_failed_artwork_waits_for_a_decision() {
    let fixture = seed(6, 1, true);
    let report = run_action(&fixture.root, UpgradeAction::Build).unwrap();
    assert_eq!(report.status, UpgradeStatus::DecisionRequired);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    let failed = fixture.failed_artwork.as_deref().unwrap();
    let staging = fixture.staging();
    assert!(!staging.artwork_database_path(failed).exists());
    assert!(staging
        .artwork_database_path(&fixture.artworks[0])
        .is_file());
    assert_eq!(
        staging.state.as_ref().unwrap().phase,
        UpgradePhase::AwaitingDecision
    );
    assert!(!staging.old_root_path().exists());
    assert!(fixture.payload.is_file());
}

#[test]
fn rollback_keeps_the_old_repository_and_payload() {
    let fixture = seed(6, 1, true);
    run_action(&fixture.root, UpgradeAction::Build).unwrap();
    let report = run_action(&fixture.root, UpgradeAction::Rollback).unwrap();
    assert_eq!(report.status, UpgradeStatus::RolledBack);
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    assert_eq!(fs::read(&fixture.payload).unwrap(), b"payload-0");
}

#[test]
fn continue_requires_the_explicit_delete_switch_and_marks_the_failure() {
    let fixture = seed(6, 1, true);
    run_action(&fixture.root, UpgradeAction::Build).unwrap();

    let error = run_action(&fixture.root, UpgradeAction::Continue).unwrap_err();
    assert!(error.to_string().contains("delete-old-version"), "{error}");

    let mut request = request(UpgradeAction::Continue);
    request.delete_old_version = true;
    let report = run_request(&fixture.root, request).unwrap();
    assert_eq!(report.status, UpgradeStatus::CommittedWithFailures);
    assert_eq!(
        storage::repository_schema_version(&fixture.root).unwrap(),
        TARGET_SCHEMA_VERSION
    );
    let failed = fixture.failed_artwork.as_deref().unwrap();
    let marker: Option<String> = fixture
        .root_connection()
        .query_row(
            "SELECT migration_failed_reason FROM artworks WHERE id = ?1",
            [failed],
            |row| row.get(0),
        )
        .unwrap();
    assert!(marker.is_some());
    assert!(!storage::artwork_database_path(&fixture.root, failed)
        .unwrap()
        .exists());
    // 失败作品的载荷仍在；旧根库仍在自检窗口内。
    assert!(fixture.payload.is_file());
    assert!(fixture.staging().old_root_path().is_file());
}

#[test]
fn a_payload_change_after_the_build_aborts_the_commit() {
    let fixture = seed(6, 1, true);
    run_action(&fixture.root, UpgradeAction::Build).unwrap();
    fs::write(&fixture.payload, b"changed after build").unwrap();

    let mut request = request(UpgradeAction::Continue);
    request.delete_old_version = true;
    let error = run_request(&fixture.root, request).unwrap_err();
    assert!(
        error.contains_key(crate::i18n::keys::errors::library::upgrade::r#mod::PAYLOAD_CHANGED),
        "{error}"
    );
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    assert_eq!(fs::read(&fixture.payload).unwrap(), b"changed after build");
}

#[test]
fn rollback_removes_a_moved_artwork_database_even_without_a_moved_record() {
    let fixture = seed(6, 1, false);
    let directory = state::create_staging(&fixture.root, "interrupted-batch").unwrap();
    let mut current = UpgradeState::new(
        "interrupted-batch".into(),
        CURRENT_SOURCE_VERSION,
        DatabaseFingerprint::capture(&storage::database_path(&fixture.root)).unwrap(),
        PayloadFingerprint::capture(&fixture.root).unwrap(),
        1,
    );
    current.phase = UpgradePhase::CommitStarted;
    current.migrated = vec![fixture.artworks[0].clone()];
    state::save_state(&directory, &current).unwrap();

    // 模拟「作品库已移动、状态还来不及记录」的中断窗口。
    let destination = storage::artwork_database_path(&fixture.root, &fixture.artworks[0]).unwrap();
    fs::create_dir_all(destination.parent().unwrap()).unwrap();
    let connection = storage::create_database(&destination).unwrap();
    crate::library::schema::create_v7_artwork(&connection, &fixture.artworks[0]).unwrap();
    drop(connection);

    let staging = state::find_staging(&fixture.root).unwrap().unwrap();
    let lease = MaintenanceLease::acquire(&fixture.root, "upgrade", "test-batch", false).unwrap();
    rollback_staging(&fixture.root, &staging, Some(&current), &lease).unwrap();
    assert!(!destination.exists());
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
}

#[test]
fn a_source_change_after_the_build_discards_the_staging_and_rebuilds() {
    let fixture = seed(6, 1, true);
    let first = run_action(&fixture.root, UpgradeAction::Build).unwrap();
    let first_updated = fixture.staging().state.unwrap().updated_ms;
    fixture
        .root_connection()
        .execute(
            "UPDATE library_nodes SET title = 'Renamed' WHERE id = ?1",
            [&fixture.artworks[0]],
        )
        .unwrap();
    let second = run_action(&fixture.root, UpgradeAction::Build).unwrap();
    assert_eq!(first.status, UpgradeStatus::DecisionRequired);
    assert_eq!(second.status, UpgradeStatus::DecisionRequired);
    assert!(fixture.staging().state.unwrap().updated_ms >= first_updated);
    let current = fixture.staging().state.unwrap();
    assert_eq!(
        current.source_root,
        DatabaseFingerprint::capture(&storage::database_path(&fixture.root)).unwrap()
    );
}

#[test]
fn status_reports_pending_work_without_writing() {
    let fixture = seed(6, 1, true);
    run_action(&fixture.root, UpgradeAction::Build).unwrap();
    let report = run_action(&fixture.root, UpgradeAction::Status).unwrap();
    assert_eq!(report.status, UpgradeStatus::Status);
    let pending = report.pending.unwrap();
    assert_eq!(pending.phase, UpgradePhase::AwaitingDecision);
    assert_eq!(pending.failed.len(), 1);
    assert!(!pending.committed);
}

#[test]
fn self_check_and_cleanup_remove_the_old_root_after_a_successful_upgrade() {
    let fixture = seed(6, 1, false);
    run_action(&fixture.root, UpgradeAction::Build).unwrap();
    self_check(&fixture.root).unwrap();
    assert!(state::find_staging(&fixture.root).unwrap().is_some());
    assert_eq!(cleanup_committed(&fixture.root).unwrap(), 1);
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
}

#[test]
fn cleanup_old_root_can_run_inside_the_upgrade_when_requested() {
    let fixture = seed(6, 1, false);
    let mut request = request(UpgradeAction::Build);
    request.cleanup_old_root = true;
    let report = run_request(&fixture.root, request).unwrap();
    assert_eq!(report.status, UpgradeStatus::Committed);
    assert!(!report.old_root_kept);
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
}

/// `cleanup_committed` 内部的「清理中」注入点：提交路径上的那一处已由
/// `an_interrupted_cleanup_is_retried_after_self_check` 覆盖，这里直接调清理入口，
/// 确认失败时暂存（含旧根库）原样保留，下一次调用仍能删掉。
#[test]
fn an_interrupted_cleanup_of_a_committed_staging_keeps_the_old_root() {
    let fixture = seed(6, 1, false);
    run_action(&fixture.root, UpgradeAction::Build).unwrap();
    {
        let _armed = fault::arm(fault::DURING_CLEANUP);
        assert_eq!(cleanup_committed(&fixture.root).unwrap(), 0);
    }
    let staging = fixture.staging();
    assert!(staging.old_root_path().is_file(), "旧根库必须留着");
    assert!(staging.done.is_some());

    assert_eq!(cleanup_committed(&fixture.root).unwrap(), 1);
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
}

/// 真实损坏的作品库让自检失败时，`cleanup_old_root` 也不能删掉旧根库。
/// 这条不经过注入桩：走的是「已升级」分支里自检返回错误的真实路径。
#[test]
fn a_really_corrupt_artwork_database_keeps_the_old_root_instead_of_cleanup() {
    let fixture = seed(6, 2, false);
    run_action(&fixture.root, UpgradeAction::Build).unwrap();
    let broken = storage::artwork_database_path(&fixture.root, &fixture.artworks[1]).unwrap();
    fs::write(&broken, b"not a database").unwrap();

    let mut with_cleanup = request(UpgradeAction::Build);
    with_cleanup.cleanup_old_root = true;
    let report = run_request(&fixture.root, with_cleanup).unwrap();

    assert_eq!(report.status, UpgradeStatus::AlreadyUpgraded);
    let self_check = report.self_check.as_ref().unwrap();
    assert!(!self_check.passed);
    let self_check = self_check.error.as_ref().unwrap().to_string();
    assert!(
        self_check.contains(fixture.artworks[1].as_str()),
        "自检报错要指名损坏的作品：{self_check}"
    );
    assert!(report.old_root_kept, "自检失败不得删掉旧根库");
    assert!(fixture.staging().old_root_path().is_file());
}

#[test]
fn cancelling_during_the_build_leaves_residue_for_startup_cleanup() {
    let fixture = seed(6, 2, false);
    let cancel = CancelToken::standalone();
    let seen = AtomicU64::new(0);
    let result = run(
        &fixture.root,
        &request(UpgradeAction::Build),
        &|key, current, _total| {
            if key == keys::progress::upgrade::SPLITTING_ARTWORKS && current > 0 {
                seen.fetch_add(1, Ordering::SeqCst);
                if seen.load(Ordering::SeqCst) == 1 {
                    cancel.cancel();
                }
            }
        },
        &cancel,
    );
    assert!(result
        .unwrap_err()
        .contains_key(crate::i18n::keys::errors::library::upgrade::r#mod::CANCELLED));
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    let staging = fixture.staging();
    assert_eq!(staging.state.unwrap().phase, UpgradePhase::Building);
    assert_eq!(cleanup_stale_residue(&fixture.root).unwrap(), 1);
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
}

#[test]
fn a_maintenance_lease_blocks_a_second_upgrade_until_released() {
    let fixture = seed(6, 1, false);
    let lease =
        crate::repository_lock::MaintenanceLease::acquire(&fixture.root, "test", "batch", false)
            .unwrap();
    let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
    assert!(
        error.contains_key(crate::i18n::keys::errors::repository_lock::MAINTENANCE_BUSY),
        "{error}"
    );
    drop(lease);
    let report = run_action(&fixture.root, UpgradeAction::Build).unwrap();
    assert_eq!(report.status, UpgradeStatus::Committed);
}

#[test]
fn the_old_root_backup_is_a_readable_copy_of_the_source_repository() {
    let fixture = seed(6, 1, false);
    let title_before: String = fixture
        .root_connection()
        .query_row(
            "SELECT title FROM library_nodes WHERE id = ?1",
            [&fixture.artworks[0]],
            |row| row.get(0),
        )
        .unwrap();
    run_action(&fixture.root, UpgradeAction::Build).unwrap();
    let staging = fixture.staging();
    let backup = storage::open_database(&staging.old_root_path()).unwrap();
    let title_after: String = backup
        .query_row(
            "SELECT title FROM library_nodes WHERE id = ?1",
            [&fixture.artworks[0]],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(title_before, title_after);
    assert_eq!(version_of(&staging.old_root_path()), CURRENT_SOURCE_VERSION);
}

/// 提交前旧仓库必须完全可用：版本未变、载荷字节未变、没有暂存残留，并且根库每一张表
/// 的行数与内容摘要都与中断前一致。只断言「能打开、作品行 ≥1」在固定一件作品的种子上
/// 近乎恒真，误写或误删一行也照样通过。
fn assert_old_repository_is_intact(fixture: &Fixture, before: &BTreeMap<String, TableSnapshot>) {
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    assert_eq!(fs::read(&fixture.payload).unwrap(), b"payload-0");
    let after = repository_snapshot(&fixture.root);
    assert_eq!(
        after.len(),
        before.len(),
        "旧仓库的表集合发生了变化：{:?} → {:?}",
        before.keys().collect::<Vec<_>>(),
        after.keys().collect::<Vec<_>>()
    );
    for (table, snapshot) in before {
        assert_eq!(
            after.get(table),
            Some(snapshot),
            "旧仓库的 {table} 在中断后发生了变化（行数, 摘要）"
        );
    }
}

#[test]
fn a_fault_after_probe_leaves_no_residue() {
    let fixture = seed(6, 1, false);
    let before = repository_snapshot(&fixture.root);
    {
        let _armed = fault::arm(fault::AFTER_PROBE);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::library::upgrade::fault::HIT),
            "{error}"
        );
    }
    assert_old_repository_is_intact(&fixture, &before);
}

#[test]
fn a_fault_after_the_disk_check_leaves_no_residue() {
    let fixture = seed(6, 1, false);
    let before = repository_snapshot(&fixture.root);
    {
        let _armed = fault::arm(fault::AFTER_DISK_CHECK);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::library::upgrade::fault::HIT),
            "{error}"
        );
    }
    assert_old_repository_is_intact(&fixture, &before);
}

#[test]
fn a_fault_during_the_split_is_cleaned_up_on_the_next_start() {
    let fixture = seed(6, 1, false);
    let before = repository_snapshot(&fixture.root);
    {
        let _armed = fault::arm(fault::DURING_SPLIT);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::library::upgrade::fault::HIT),
            "{error}"
        );
    }
    let staging = fixture.staging();
    assert_eq!(staging.state.unwrap().phase, UpgradePhase::Building);
    assert_eq!(cleanup_stale_residue(&fixture.root).unwrap(), 1);
    assert_old_repository_is_intact(&fixture, &before);
}

#[test]
fn a_fault_after_the_split_discards_the_built_staging() {
    let fixture = seed(6, 2, false);
    let before = repository_snapshot(&fixture.root);
    {
        let _armed = fault::arm(fault::AFTER_SPLIT);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::library::upgrade::fault::HIT),
            "{error}"
        );
    }
    let staging = fixture.staging();
    assert!(staging.database_path().is_file());
    assert_eq!(staging.state.unwrap().phase, UpgradePhase::Building);
    assert_eq!(cleanup_stale_residue(&fixture.root).unwrap(), 1);
    assert_old_repository_is_intact(&fixture, &before);
}

#[test]
fn an_interrupted_artwork_move_can_be_rolled_back() {
    let fixture = seed(6, 2, false);
    {
        let _armed = fault::arm(fault::DURING_MOVE);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::library::upgrade::fault::HIT),
            "{error}"
        );
    }
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    assert_eq!(fs::read(&fixture.payload).unwrap(), b"payload-0");

    let staging = fixture.staging();
    let current = staging.state.as_ref().unwrap();
    assert_eq!(current.phase, UpgradePhase::CommitStarted);
    assert_eq!(current.moved.len(), 1);
    // 作品按 ID 排序移动，第一个被移动的不一定是 `artworks[0]`。
    let moved_id = current.moved[0].clone();
    let pending_id = fixture
        .artworks
        .iter()
        .find(|id| **id != moved_id)
        .expect("应有一件作品尚未移动")
        .clone();
    let moved = storage::artwork_database_path(&fixture.root, &moved_id).unwrap();
    let pending = storage::artwork_database_path(&fixture.root, &pending_id).unwrap();
    assert!(moved.is_file());
    assert!(!pending.exists());

    let report = run_action(&fixture.root, UpgradeAction::Rollback).unwrap();
    assert_eq!(report.status, UpgradeStatus::RolledBack);
    assert!(!moved.exists());
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    assert_eq!(fs::read(&fixture.payload).unwrap(), b"payload-0");
}

#[test]
fn an_interrupted_artwork_move_resumes_the_commit_on_the_next_run() {
    let fixture = seed(6, 2, false);
    {
        let _armed = fault::arm(fault::DURING_MOVE);
        run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
    }
    let report = run_action(&fixture.root, UpgradeAction::Build).unwrap();
    assert_eq!(report.status, UpgradeStatus::Committed);
    assert!(report.self_check.as_ref().unwrap().passed);
    for artwork_id in &fixture.artworks {
        assert!(storage::artwork_database_path(&fixture.root, artwork_id)
            .unwrap()
            .is_file());
    }
    assert_eq!(
        crate::library::list_tree(&fixture.root)
            .unwrap()
            .artwork_count,
        2
    );
}

#[test]
fn a_fault_before_the_root_replacement_resumes_the_commit() {
    let fixture = seed(6, 2, false);
    {
        let _armed = fault::arm(fault::BEFORE_REPLACE);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::library::upgrade::fault::HIT),
            "{error}"
        );
    }
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    assert!(!fixture.staging().old_root_path().exists());
    for artwork_id in &fixture.artworks {
        assert!(storage::artwork_database_path(&fixture.root, artwork_id)
            .unwrap()
            .is_file());
    }
    let report = run_action(&fixture.root, UpgradeAction::Build).unwrap();
    assert_eq!(report.status, UpgradeStatus::Committed);
}

#[test]
fn a_failed_root_replacement_keeps_the_old_root_and_retries() {
    let fixture = seed(6, 2, false);
    {
        let _armed = fault::arm(fault::REPLACE_FAILS);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::library::upgrade::r#mod::REPLACE_ROOT_FAILED
            ),
            "{error}"
        );
    }
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    assert_eq!(fs::read(&fixture.payload).unwrap(), b"payload-0");
    let staging = fixture.staging();
    assert_eq!(
        staging.state.as_ref().unwrap().phase,
        UpgradePhase::CommitStarted
    );
    assert_eq!(staging.state.as_ref().unwrap().moved.len(), 2);
    assert!(!staging.old_root_path().exists());

    let report = run_action(&fixture.root, UpgradeAction::Build).unwrap();
    assert_eq!(report.status, UpgradeStatus::Committed);
    assert_eq!(
        storage::repository_schema_version(&fixture.root).unwrap(),
        TARGET_SCHEMA_VERSION
    );
}

#[test]
fn a_hard_stop_after_the_root_replacement_is_recovered_on_the_next_start() {
    let fixture = seed(6, 2, false);
    {
        let _armed = fault::arm(fault::AFTER_REPLACE);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::library::upgrade::fault::HIT),
            "{error}"
        );
    }
    // 根库已经是新版本，但状态与完成标记都还没写：下次启动要以
    // `upgrade_batch_id` 判定「已激活」并补写完成标记，而不是重放提交。
    assert_eq!(
        storage::repository_schema_version(&fixture.root).unwrap(),
        TARGET_SCHEMA_VERSION
    );
    let staging = fixture.staging();
    assert_eq!(
        staging.state.as_ref().unwrap().phase,
        UpgradePhase::CommitStarted
    );
    assert!(staging.done.is_none());
    assert!(staging.old_root_path().is_file());

    let report = run_action(&fixture.root, UpgradeAction::Build).unwrap();
    assert_eq!(report.status, UpgradeStatus::AlreadyUpgraded);
    assert!(report.self_check.as_ref().unwrap().passed);
    assert!(fixture.staging().done.is_some());
    assert_eq!(cleanup_committed(&fixture.root).unwrap(), 1);
}

/// 状态已写成 `Committed`、`done.json` 落盘前中断（`save_done` 失败只记 warn）：
/// 标记缺失也必须在下次打开时补写，否则暂存连同旧根库备份永远等不到正常退出的清理。
#[test]
fn a_missing_done_marker_after_a_committed_state_is_backfilled() {
    let fixture = seed(6, 1, false);
    run_action(&fixture.root, UpgradeAction::Build).unwrap();
    let done_path = fixture.staging().directory.join(state::DONE_FILE_NAME);
    assert!(done_path.is_file());
    // 与「根库已替换、状态已写 `Committed`、完成标记没写进去」的现场等价。
    fs::remove_file(&done_path).unwrap();

    let report = run_action(&fixture.root, UpgradeAction::Build).unwrap();

    assert_eq!(report.status, UpgradeStatus::AlreadyUpgraded);
    assert!(fixture.staging().done.is_some(), "缺失的完成标记必须补写");
    assert_eq!(cleanup_committed(&fixture.root).unwrap(), 1);
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
}

/// 提交前复检失败会丢弃暂存，此前已移进 `artworks/` 的作品库必须一起清掉：
/// `moved` 只记在暂存里，暂存删掉之后 `rollback` 只会返回 `NothingToRollBack`，
/// 那些库就再没有自动收敛路径。
#[test]
fn a_discarded_staging_cleans_the_artwork_databases_it_moved() {
    let fixture = seed(6, 1, false);
    let directory = state::create_staging(&fixture.root, "discarded-batch").unwrap();
    let mut current = UpgradeState::new(
        "discarded-batch".into(),
        CURRENT_SOURCE_VERSION,
        DatabaseFingerprint::capture(&storage::database_path(&fixture.root)).unwrap(),
        PayloadFingerprint::capture(&fixture.root).unwrap(),
        1,
    );
    current.phase = UpgradePhase::CommitStarted;
    current.authorization = Some(CommitAuthorization::User);
    current.migrated = vec![fixture.artworks[0].clone()];
    current.moved = vec![fixture.artworks[0].clone()];
    state::save_state(&directory, &current).unwrap();

    // 预置「作品库已移入、状态已记录」的现场。
    let destination = storage::artwork_database_path(&fixture.root, &fixture.artworks[0]).unwrap();
    fs::create_dir_all(destination.parent().unwrap()).unwrap();
    let connection = storage::create_database(&destination).unwrap();
    crate::library::schema::create_v7_artwork(&connection, &fixture.artworks[0]).unwrap();
    drop(connection);

    // 载荷在构建后被改动：复检失败，暂存作废。
    fs::write(&fixture.payload, b"changed after build").unwrap();

    let mut request = request(UpgradeAction::Continue);
    request.delete_old_version = true;
    let error = run_request(&fixture.root, request).unwrap_err();

    assert!(
        error.contains_key(crate::i18n::keys::errors::library::upgrade::r#mod::PAYLOAD_CHANGED),
        "{error}"
    );
    assert!(
        !destination.exists(),
        "丢弃暂存必须连已移动的作品库一起清理"
    );
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION,
        "旧仓库未变"
    );
    assert_eq!(fs::read(&fixture.payload).unwrap(), b"changed after build");
}

#[test]
fn a_failed_self_check_keeps_the_old_root_for_the_next_attempt() {
    let fixture = seed(6, 1, false);
    let mut request = request(UpgradeAction::Build);
    request.cleanup_old_root = true;
    let report = {
        let _armed = fault::arm(fault::SELF_CHECK);
        run_request(&fixture.root, request.clone()).unwrap()
    };
    assert_eq!(report.status, UpgradeStatus::Committed);
    assert!(
        !report
            .self_check
            .as_ref()
            .is_some_and(|self_check| self_check.passed),
        "{:?}",
        report.self_check
    );
    assert!(report.old_root_kept);
    assert!(state::find_staging(&fixture.root).unwrap().is_some());

    // 故障撤销后，下一次正常退出仍能删掉旧根库。
    assert_eq!(cleanup_committed(&fixture.root).unwrap(), 1);
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
}

#[test]
fn an_interrupted_rollback_leaves_a_retryable_staging() {
    let fixture = seed(6, 2, false);
    {
        let _armed = fault::arm(fault::DURING_MOVE);
        run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
    }
    {
        let _armed = fault::arm(fault::DURING_ROLLBACK);
        let error = run_action(&fixture.root, UpgradeAction::Rollback).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::library::upgrade::fault::HIT),
            "{error}"
        );
    }
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    assert!(state::find_staging(&fixture.root).unwrap().is_some());
    // 中断可能已经删掉一部分作品库；可重试点只由暂存目录仍在判定。

    let report = run_action(&fixture.root, UpgradeAction::Rollback).unwrap();
    assert_eq!(report.status, UpgradeStatus::RolledBack);
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
    assert_eq!(fs::read(&fixture.payload).unwrap(), b"payload-0");
}

#[test]
fn an_interrupted_cleanup_is_retried_after_self_check() {
    let fixture = seed(6, 1, false);
    let mut request = request(UpgradeAction::Build);
    request.cleanup_old_root = true;
    let report = {
        let _armed = fault::arm(fault::DURING_CLEANUP);
        run_request(&fixture.root, request.clone()).unwrap()
    };
    assert_eq!(report.status, UpgradeStatus::Committed);
    assert!(report.old_root_kept);
    assert!(state::find_staging(&fixture.root).unwrap().is_some());

    assert_eq!(cleanup_committed(&fixture.root).unwrap(), 1);
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
}

/// 重新导出冻结的迁移夹具（`tests/fixtures/upgrade/v1..v6.sql`）。
///
/// 默认 `#[ignore]`：只有明确要更新夹具时才运行
/// `cargo test --lib regenerate_frozen_migration_fixtures -- --ignored`，
/// 导出后必须人工审阅 diff 再提交。日常测试只读这些文件，不再从当前代码的
/// `downgrade_to_version` 现场生成旧布局——否则升级链会跟着当前结构一起漂移。
#[test]
#[ignore]
fn regenerate_frozen_migration_fixtures() {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("upgrade");
    fs::create_dir_all(&directory).unwrap();
    for version in 1..=6 {
        let fixture = build(version, 1, false, false);
        let connection = fixture.root_connection();
        let mut statement = connection
            .prepare(
                "SELECT sql FROM sqlite_master
                  WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%'
                  ORDER BY rowid",
            )
            .unwrap();
        let statements: Vec<String> = statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let mut text = String::from(
            "-- 冻结的旧布局夹具：只由 regenerate_frozen_migration_fixtures 生成，\
             日常测试只读。\nPRAGMA foreign_keys = OFF;\n",
        );
        for sql in statements {
            text.push_str(&sql);
            text.push_str(";\n");
        }
        text.push_str(&format!(
            "INSERT INTO repository_meta (key, value) VALUES ('format', 'lilith-artworks');\n\
             INSERT INTO repository_meta (key, value) VALUES ('schema_version', '{version}');\n"
        ));
        fs::write(directory.join(format!("v{version}.sql")), text).unwrap();
    }
}

struct RealFixture {
    /// 只为持有临时目录生命周期，测试通过它取恢复输出的父目录。
    directory: tempfile::TempDir,
    root: PathBuf,
    artwork_id: String,
    branch_id: String,
    node_id: String,
    content: Vec<u8>,
    /// 写库时算出的容器摘要、块数与容器大小：恢复后要与种子值等值比对，
    /// 而不是只看「摘要长度是 64」。
    sha256: String,
    chunk_count: i64,
    chunk_file_size: i64,
}

fn seed_real_v6() -> RealFixture {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("repository");
    crate::library::initialize(&root).unwrap();
    let now = storage::now_ms().unwrap();
    let artwork_id = storage::new_id();
    let branch_id = storage::new_id();
    let node_id = storage::new_id();
    let connection = storage::open_repository(&root).unwrap();
    connection
        .execute(
            "INSERT INTO library_nodes (id, kind, title, position, created_ms, updated_ms)
             VALUES (?1, 'artwork', 'Real', 0, ?2, ?2)",
            params![artwork_id, now],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO artworks (id, created_ms, updated_ms) VALUES (?1, ?2, ?2)",
            params![artwork_id, now],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO branches
               (id, artwork_id, title, source_path, source_path_key, created_ms, updated_ms)
             VALUES (?1, ?2, 'Main', ?3, ?4, ?5, ?5)",
            params![
                branch_id,
                artwork_id,
                format!("C:/outside/{branch_id}.psd"),
                format!("c:/outside/{branch_id}.psd"),
                now
            ],
        )
        .unwrap();

    let content: Vec<u8> = (0..262_144u32)
        .map(|index| ((index * 31 + 7) % 251) as u8)
        .collect();
    let snapshot_path = format!("artworks/{artwork_id}/snapshots/{node_id}.lbc");
    let absolute = root.join(&snapshot_path);
    fs::create_dir_all(absolute.parent().unwrap()).unwrap();
    let mut snapshot = fs::File::create(&absolute).unwrap();
    let mut source = Cursor::new(content.clone());
    let chunk_file = ChunkFile::create(
        &mut source,
        &mut snapshot,
        ChunkingConfig::default(),
        ChunkWriteOptions::V1,
        &ChunkTask::untracked(),
    )
    .unwrap();
    let sha256 = chunk_file.file_digest().to_hex();
    let chunk_count = chunk_file.chunk_count() as i64;
    let logical_size = chunk_file.logical_size() as i64;
    drop(chunk_file);
    drop(snapshot);
    let chunk_file_size = fs::metadata(&absolute).unwrap().len() as i64;
    connection
        .execute(
            "INSERT INTO history_nodes
               (id, artwork_id, created_on_branch_id, title, created_ms, logical_size,
                chunk_file_size, sha256, chunk_count, snapshot_path)
             VALUES (?1, ?2, ?3, 'Node', ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                node_id,
                artwork_id,
                branch_id,
                now,
                logical_size,
                chunk_file_size,
                sha256,
                chunk_count,
                snapshot_path
            ],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE branches SET head_history_id = ?1 WHERE id = ?2",
            params![node_id, branch_id],
        )
        .unwrap();
    drop(connection);

    RealFixture {
        directory,
        root,
        artwork_id,
        branch_id,
        node_id,
        content,
        sha256,
        chunk_count,
        chunk_file_size,
    }
}

#[test]
fn upgraded_history_nodes_restore_to_the_committed_bytes() {
    let fixture = seed_real_v6();
    let report = run_action(&fixture.root, UpgradeAction::Build).unwrap();
    assert_eq!(report.status, UpgradeStatus::Committed);
    assert!(report.self_check.as_ref().unwrap().passed);
    // 逐节点恢复：容器与元数据经过拆库搬运后，恢复出的字节必须与提交时一致。
    let output = fixture.directory.path().join("restored.bin");
    let output = crate::platform::path::display_path(&output);
    crate::backup::restore::restore(
        &fixture.root,
        &fixture.artwork_id,
        &fixture.node_id,
        &output,
        &CancelToken::standalone(),
        |_, _, _| {},
    )
    .unwrap();
    assert_eq!(fs::read(&output).unwrap(), fixture.content);

    // 搬运后的作品库保留同一份元数据：摘要、逻辑大小、块数与容器大小都要与种子
    // 等值。只断言「摘要是 64 位十六进制」在可读库上近乎恒真，改错摘要或换成一串
    // 合法十六进制仍会通过。
    let handle = storage::ArtworkHandle::new(&fixture.root, &fixture.artwork_id).unwrap();
    let connection = handle.open().unwrap();
    let (sha256, logical_size, chunk_count, chunk_file_size): (String, i64, i64, i64) = connection
        .query_row(
            "SELECT sha256, logical_size, chunk_count, chunk_file_size
               FROM history_nodes WHERE id = ?1",
            [&fixture.node_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(sha256, fixture.sha256, "摘要必须等于种子值");
    assert_eq!(logical_size as usize, fixture.content.len());
    assert_eq!(chunk_count, fixture.chunk_count, "块数不能漂移");
    assert_eq!(chunk_file_size, fixture.chunk_file_size, "容器大小不能漂移");
    let branch_head: String = connection
        .query_row(
            "SELECT head_history_id FROM branches WHERE id = ?1",
            [&fixture.branch_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(branch_head, fixture.node_id);
}

#[test]
fn a_corrupt_artwork_database_fails_the_self_check_with_its_id() {
    let fixture = seed(6, 2, false);
    run_action(&fixture.root, UpgradeAction::Build).unwrap();
    let broken = &fixture.artworks[1];
    let database = storage::artwork_database_path(&fixture.root, broken).unwrap();
    fs::write(&database, b"not a database").unwrap();

    let error = self_check(&fixture.root).unwrap_err();
    assert!(error.to_string().contains(broken.as_str()), "{error}");

    // 另一个作品库仍然完好：单库损坏不应让整个仓库不可读。
    let healthy = storage::ArtworkHandle::new(&fixture.root, &fixture.artworks[0])
        .unwrap()
        .open()
        .unwrap();
    let _: i64 = healthy
        .query_row("SELECT COUNT(*) FROM branches", [], |row| row.get(0))
        .unwrap();
}
