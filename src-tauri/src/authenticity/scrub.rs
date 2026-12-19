use std::path::Path;

use crate::error::{keys, AppError};
use crate::storage;

use super::c2pa;

struct CertificationExpectation {
    id: String,
    stored_path: String,
    output_sha256: String,
    watermark_id: Option<String>,
    title: String,
    creator: String,
    rights_statement: String,
    authentication_content: String,
}

pub(crate) fn scrub_controlled_files(
    root: &Path,
    cancelled: impl Fn() -> bool,
    progress: impl FnMut(u64, u64),
) -> Result<(u64, u64), AppError> {
    scrub_controlled_files_scoped(root, false, cancelled, progress)
}

/// 只校验仓库目录内的作品。整仓备份的副本校验用它：外置作品的成品与认证副本不在
/// 副本里，盘是否连接与副本完整性无关。
pub(crate) fn scrub_controlled_files_in_repository(
    root: &Path,
    cancelled: impl Fn() -> bool,
    progress: impl FnMut(u64, u64),
) -> Result<(u64, u64), AppError> {
    scrub_controlled_files_scoped(root, true, cancelled, progress)
}

fn scrub_controlled_files_scoped(
    root: &Path,
    repository_only: bool,
    cancelled: impl Fn() -> bool,
    mut progress: impl FnMut(u64, u64),
) -> Result<(u64, u64), AppError> {
    // 发布文件校验失败必须 fail-closed，避免把无法校验的成品报告为完整。画板 DDS 与投影是可重建数据，允许跳过损坏作品，见 docs/modules/library.md。
    let (artifacts, records) = if storage::is_split_repository(root)? {
        let mut artifacts = Vec::new();
        let mut records = Vec::new();
        let artwork_ids = if repository_only {
            crate::library::repository_artwork_ids(root)?
        } else {
            crate::library::artwork_ids(root)?
        };
        for artwork_id in artwork_ids {
            let handle = storage::ArtworkHandle::new(root, &artwork_id)?;
            let connection = handle.open().map_err(|error| {
                AppError::internal(keys::errors::authenticity::scrub::SCRUB_CONTROLLED_FILES_SCOPED)
                    .with_param("artworkId", artwork_id)
                    .with_text_param("error", error.text())
            })?;
            let (mut artwork_artifacts, mut artwork_records) =
                load_controlled_expectations(&connection)?;
            // 逻辑路径在收集时映射到该作品的物理根：外置作品与库内作品走同一套路径，
            // 完整性检查不再假设载荷一定在仓库目录里。
            for (relative, sha256) in artwork_artifacts.drain(..) {
                artifacts.push((handle.resolve(&relative)?, sha256));
            }
            for record in artwork_records.drain(..) {
                let path = handle.resolve(&record.stored_path)?;
                records.push((record, path));
            }
        }
        (artifacts, records)
    } else {
        let connection = storage::open_repository(root)?;
        let (artifacts, records) = load_controlled_expectations(&connection)?;
        (
            artifacts
                .into_iter()
                .map(|(relative, sha256)| {
                    storage::resolve_path(root, &relative).map(|path| (path, sha256))
                })
                .collect::<Result<Vec<_>, _>>()?,
            records
                .into_iter()
                .map(|record| {
                    storage::resolve_path(root, &record.stored_path).map(|path| (record, path))
                })
                .collect::<Result<Vec<_>, _>>()?,
        )
    };

    let total = (artifacts.len() + records.len()) as u64;
    let mut checked = 0_u64;
    for (path, sha256) in &artifacts {
        ensure_not_cancelled(&cancelled)?;
        storage::verify_file_sha256(path, sha256, keys::common::label::REPOSITORY_FINAL_ARTIFACT)?;
        checked += 1;
        progress(checked, total);
    }
    for (record, path) in &records {
        ensure_not_cancelled(&cancelled)?;
        storage::verify_file_sha256(
            path,
            &record.output_sha256,
            keys::common::label::CERTIFICATION_REPOSITORY_COPY,
        )?;
        let manifest = c2pa::read_manifest(path).map_err(|error| {
            AppError::internal(keys::errors::authenticity::error::C2PA).with_param("detail", error)
        })?;
        // 仓库副本的 SHA-256 已在上面核对。旧格式清单无法再用新校验器验签，
        // 但「文件字节与登记一致 + 声明与数据库一致」仍然成立，因此不放行才是误报。
        let verified = manifest.validation_accepted || manifest.legacy_format();
        if !manifest.present || !verified {
            return Err(AppError::internal(
                keys::errors::authenticity::scrub::scrub_controlled_files_scoped::CERTIFICATION_MANIFEST_INTEGRITY_FAILED,
            )
            .with_param("recordId", &record.id));
        }
        let expected = c2pa::ClaimExpectation {
            record_id: &record.id,
            watermark_id: record.watermark_id.as_deref(),
            title: &record.title,
            creator: &record.creator,
            rights_statement: &record.rights_statement,
            authentication_content: &record.authentication_content,
        };
        if !c2pa::matches_expectation(&manifest, &expected) {
            return Err(AppError::conflict(
                keys::errors::authenticity::scrub::scrub_controlled_files_scoped::CERTIFICATION_CLAIM_MISMATCH,
            )
            .with_param("recordId", &record.id));
        }
        checked += 1;
        progress(checked, total);
    }
    Ok((artifacts.len() as u64, records.len() as u64))
}

/// 受控文件期望：`(source_path, source_sha256)` 与认证记录期望。
type ControlledExpectations = (Vec<(String, String)>, Vec<CertificationExpectation>);

fn load_controlled_expectations(
    connection: &rusqlite::Connection,
) -> Result<ControlledExpectations, AppError> {
    let artifacts = {
        let mut statement = connection
            .prepare("SELECT source_path, source_sha256 FROM final_artifacts ORDER BY id")
            .map_err(storage::database_error)?;
        let values = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(storage::database_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(storage::database_error)?;
        values
    };
    let records = {
        let mut statement = connection
            .prepare(
                "SELECT id, stored_path, output_sha256, watermark_id, title, creator,
                        rights_statement, authentication_content
                 FROM certification_records ORDER BY id",
            )
            .map_err(storage::database_error)?;
        let values = statement
            .query_map([], |row| {
                Ok(CertificationExpectation {
                    id: row.get(0)?,
                    stored_path: row.get(1)?,
                    output_sha256: row.get(2)?,
                    watermark_id: row.get(3)?,
                    title: row.get(4)?,
                    creator: row.get(5)?,
                    rights_statement: row.get(6)?,
                    authentication_content: row.get(7)?,
                })
            })
            .map_err(storage::database_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(storage::database_error)?;
        values
    };
    Ok((artifacts, records))
}

fn ensure_not_cancelled(cancelled: &impl Fn() -> bool) -> Result<(), AppError> {
    if cancelled() {
        Err(AppError::cancelled(
            keys::errors::authenticity::scrub::ENSURE_NOT_CANCELLED,
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Write};

    use rusqlite::params;
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::authenticity::test_support::{
        fixture_directory, initialize_record_fixture, FIXTURE_RECORD_ID, FIXTURE_WATERMARK_ID,
    };

    #[test]
    fn controlled_file_scrub_detects_a_replaced_final_artifact() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let source = directory.path().join("source.psd");
        fs::File::create(&source)
            .unwrap()
            .write_all(b"source")
            .unwrap();
        crate::library::initialize(&root).unwrap();
        let artwork =
            crate::library::create_artwork(&root, None, "Artwork", "Main", &source, false).unwrap();
        let history_id = storage::new_id();
        let artifact_id = storage::new_id();
        let relative = format!("artworks/{}/artifacts/final.jpg", artwork.artwork_id);
        let path = storage::resolve_path(&root, &relative).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"original").unwrap();
        let sha256 = hex::encode_upper(Sha256::digest(b"original"));
        let connection = storage::open_repository(&root).unwrap();
        connection
            .execute(
                "INSERT INTO history_nodes
                 (id, artwork_id, created_on_branch_id, title, note, commit_kind,
                  is_checkpoint, created_ms, logical_size, chunk_file_size, sha256,
                  chunk_count, snapshot_path)
                 VALUES (?1, ?2, ?3, 'History', '', 'manual', 1, 0, 1, 1, ?4, 1,
                         'artworks/snapshot.lbc')",
                params![
                    history_id,
                    artwork.artwork_id,
                    artwork.branch_id,
                    "0".repeat(64)
                ],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE branches SET head_history_id = ?2 WHERE id = ?1",
                params![artwork.branch_id, history_id],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO final_artifacts
                 (id, branch_id, history_id, source_path, source_sha256,
                  media_type, byte_size, created_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'image/jpeg', 8, 0)",
                params![artifact_id, artwork.branch_id, history_id, relative, sha256],
            )
            .unwrap();
        drop(connection);

        assert_eq!(
            scrub_controlled_files(&root, || false, |_, _| {}).unwrap(),
            (1, 0)
        );
        fs::write(&path, b"replacement").unwrap();

        let error = scrub_controlled_files(&root, || false, |_, _| {}).unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::storage::verify_file_sha256::FILE_SHA256_MISMATCH
            ),
            "{error}"
        );
    }

    /// 旧格式清单无法验签，但仓库副本摘要与数据库一致、声明也一致时应通过扫描；
    /// 否则每个 0.90 记录都会在设置页被误报为损坏。
    #[test]
    fn legacy_manifests_pass_the_scrub_after_the_hash_and_claims_match() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let bytes = fs::read(fixture_directory().join("legacy-0.90-trustmark.jpg")).unwrap();
        let relative = "artworks/legacy-certifications/record.jpg";
        let stored = storage::resolve_path(&root, relative).unwrap();
        let sha = hex::encode_upper(Sha256::digest(&bytes));
        initialize_record_fixture(&root, relative, &sha);

        // 建库之后再落盘，避免初始化把已有文件误判为非空目录。
        fs::create_dir_all(stored.parent().unwrap()).unwrap();
        fs::write(&stored, &bytes).unwrap();

        // 最终成品也指向真实文件，避免扫描先停在成品阶段。
        let artifact = storage::resolve_path(&root, "artworks/final.jpg").unwrap();
        fs::create_dir_all(artifact.parent().unwrap()).unwrap();
        fs::write(&artifact, b"artifact").unwrap();
        let artifact_sha = hex::encode_upper(Sha256::digest(b"artifact"));
        let connection = storage::open_repository(&root).unwrap();
        connection
            .execute(
                "UPDATE final_artifacts SET source_sha256 = ?1, byte_size = 8",
                [artifact_sha],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE certification_records
                 SET id = ?1, watermark_id = ?2, trustmark_enabled = 1, title = ?3,
                     creator = ?4, rights_statement = ?5,
                     authentication_content = ?6, output_bytes = ?7
                 WHERE id = 'record'",
                params![
                    FIXTURE_RECORD_ID,
                    FIXTURE_WATERMARK_ID,
                    "Lilith C2PA fixture",
                    "Lilith Artworks tests",
                    "Regression fixture only",
                    "A tiny deterministic TrustMark/C2PA sample",
                    bytes.len() as i64,
                ],
            )
            .unwrap();
        drop(connection);

        assert_eq!(
            scrub_controlled_files(&root, || false, |_, _| {}).unwrap(),
            (1, 1)
        );
    }
}
