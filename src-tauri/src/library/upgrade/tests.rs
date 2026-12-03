use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use rusqlite::{params, Connection};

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
        artworks.push(artwork_id);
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

    let payload = storage::artwork_directory(&root, &artworks[0])
        .unwrap()
        .join("snapshots")
        .read_dir()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    Fixture {
        directory,
        root,
        artworks,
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

fn run_action(root: &Path, action: UpgradeAction) -> Result<UpgradeReport, String> {
    run(
        root,
        &request(action),
        &|_, _, _| {},
        &CancelToken::standalone(),
    )
}

fn run_request(root: &Path, request: UpgradeRequest) -> Result<UpgradeReport, String> {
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

#[test]
fn upgrades_every_supported_source_version() {
    for version in 1..=6 {
        let fixture = seed(version, 1, false);
        let report = run_action(&fixture.root, UpgradeAction::Build).unwrap();
        assert_eq!(report.status, UpgradeStatus::Committed, "v{version}");
        assert_eq!(report.self_check.as_deref(), Some("passed"));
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
        assert_eq!(
            artwork
                .query_row("SELECT COUNT(*) FROM branches", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );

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
    assert!(error.contains("delete-old-version"), "{error}");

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
    assert!(error.contains("载荷发生变化"), "{error}");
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

#[test]
fn cancelling_during_the_build_leaves_residue_for_startup_cleanup() {
    let fixture = seed(6, 2, false);
    let cancel = CancelToken::standalone();
    let seen = AtomicU64::new(0);
    let result = run(
        &fixture.root,
        &request(UpgradeAction::Build),
        &|label, current, _total| {
            if label == "拆分作品数据" && current > 0 {
                seen.fetch_add(1, Ordering::SeqCst);
                if seen.load(Ordering::SeqCst) == 1 {
                    cancel.cancel();
                }
            }
        },
        &cancel,
    );
    assert!(result.unwrap_err().contains("已取消"));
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
    assert!(error.contains("升级"), "{error}");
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

/// 提交前旧仓库必须完全可用：版本未变、载荷字节未变、根库可读、没有暂存残留。
fn assert_old_repository_is_intact(fixture: &Fixture) {
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    assert_eq!(fs::read(&fixture.payload).unwrap(), b"payload-0");
    let connection = fixture.root_connection();
    let artworks: i64 = connection
        .query_row("SELECT COUNT(*) FROM artworks", [], |row| row.get(0))
        .unwrap();
    assert!(artworks >= 1);
}

#[test]
fn a_fault_after_probe_leaves_no_residue() {
    let fixture = seed(6, 1, false);
    {
        let _armed = fault::arm(fault::AFTER_PROBE);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(error.contains("注入"), "{error}");
    }
    assert_old_repository_is_intact(&fixture);
}

#[test]
fn a_fault_after_the_disk_check_leaves_no_residue() {
    let fixture = seed(6, 1, false);
    {
        let _armed = fault::arm(fault::AFTER_DISK_CHECK);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(error.contains("注入"), "{error}");
    }
    assert_old_repository_is_intact(&fixture);
}

#[test]
fn a_fault_during_the_split_is_cleaned_up_on_the_next_start() {
    let fixture = seed(6, 1, false);
    {
        let _armed = fault::arm(fault::DURING_SPLIT);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(error.contains("注入"), "{error}");
    }
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    assert_eq!(fs::read(&fixture.payload).unwrap(), b"payload-0");
    let staging = fixture.staging();
    assert_eq!(staging.state.unwrap().phase, UpgradePhase::Building);
    assert_eq!(cleanup_stale_residue(&fixture.root).unwrap(), 1);
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
    let _ = fixture.root_connection();
}

#[test]
fn a_fault_after_the_split_discards_the_built_staging() {
    let fixture = seed(6, 2, false);
    {
        let _armed = fault::arm(fault::AFTER_SPLIT);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(error.contains("注入"), "{error}");
    }
    assert_eq!(
        version_of(&storage::database_path(&fixture.root)),
        CURRENT_SOURCE_VERSION
    );
    assert_eq!(fs::read(&fixture.payload).unwrap(), b"payload-0");
    let staging = fixture.staging();
    assert!(staging.database_path().is_file());
    assert_eq!(staging.state.unwrap().phase, UpgradePhase::Building);
    assert_eq!(cleanup_stale_residue(&fixture.root).unwrap(), 1);
    assert!(state::find_staging(&fixture.root).unwrap().is_none());
}

#[test]
fn an_interrupted_artwork_move_can_be_rolled_back() {
    let fixture = seed(6, 2, false);
    {
        let _armed = fault::arm(fault::DURING_MOVE);
        let error = run_action(&fixture.root, UpgradeAction::Build).unwrap_err();
        assert!(error.contains("注入"), "{error}");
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
    assert_eq!(report.self_check.as_deref(), Some("passed"));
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
        assert!(error.contains("注入"), "{error}");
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
        assert!(error.contains("替换根库失败"), "{error}");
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
        assert!(error.contains("注入"), "{error}");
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
    assert_eq!(report.self_check.as_deref(), Some("passed"));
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

    assert!(error.contains("载荷发生变化"), "{error}");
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
        report
            .self_check
            .as_deref()
            .unwrap_or_default()
            .starts_with("failed:"),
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
        assert!(error.contains("注入"), "{error}");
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
    }
}

#[test]
fn upgraded_history_nodes_restore_to_the_committed_bytes() {
    let fixture = seed_real_v6();
    let report = run_action(&fixture.root, UpgradeAction::Build).unwrap();
    assert_eq!(report.status, UpgradeStatus::Committed);
    assert_eq!(report.self_check.as_deref(), Some("passed"));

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

    // 搬运后的作品库保留同一份元数据：sha256、逻辑大小与块数都不能漂移。
    let handle = storage::ArtworkHandle::new(&fixture.root, &fixture.artwork_id).unwrap();
    let connection = handle.open().unwrap();
    let (sha256, logical_size): (String, i64) = connection
        .query_row(
            "SELECT sha256, logical_size FROM history_nodes WHERE id = ?1",
            [&fixture.node_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(logical_size as usize, fixture.content.len());
    assert_eq!(sha256.len(), 64);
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
    assert!(error.contains(broken.as_str()), "{error}");

    // 另一个作品库仍然完好：单库损坏不应让整个仓库不可读。
    let healthy = storage::ArtworkHandle::new(&fixture.root, &fixture.artworks[0])
        .unwrap()
        .open()
        .unwrap();
    let _: i64 = healthy
        .query_row("SELECT COUNT(*) FROM branches", [], |row| row.get(0))
        .unwrap();
}
