use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use rusqlite::{params, Connection};

use super::*;
use crate::{cancel::CancelToken, library::schema::downgrade_to_version};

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

fn seed(version: i64, artwork_count: usize, with_failure: bool) -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("repository");
    crate::library::initialize(&root).unwrap();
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

    if version != CURRENT_SOURCE_VERSION {
        let connection = storage::open_repository(&root).unwrap();
        downgrade_to_version(&connection, version);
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
    rollback_staging(&fixture.root, &staging, Some(&current)).unwrap();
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
