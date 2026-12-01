use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};

use crate::{
    cleanup,
    storage::{self, ArtworkHandle},
};

use super::model::{BranchPublication, CertificationConfig, CertificationRecord, NormalizedRegion};

pub(crate) struct NewCertificationRecord<'a> {
    pub(crate) id: &'a str,
    pub(crate) final_artifact_id: &'a str,
    pub(crate) branch_id: &'a str,
    pub(crate) history_id: &'a str,
    pub(crate) watermark_id: Option<&'a str>,
    pub(crate) output_path: &'a str,
    pub(crate) stored_path: &'a str,
    pub(crate) output_sha256: &'a str,
    pub(crate) output_bytes: u64,
    pub(crate) config: &'a CertificationConfig,
    pub(crate) c2pa_manifest_json: Option<&'a str>,
    pub(crate) validation_state: Option<&'a str>,
    pub(crate) created_ms: i64,
}

pub(crate) fn get_publication(
    handle: &ArtworkHandle,
    branch_id: &str,
    models_ready: bool,
    model_info: (String, Option<String>, Option<String>),
) -> Result<BranchPublication, String> {
    let connection = handle.open_data()?;
    let artwork_title = artwork_title(handle)?;
    let artifact = super::publication_repository::find_artifact(handle, branch_id)?;
    let config = load_config(&connection, branch_id, &artwork_title)?;
    let records = records_for_branch(&connection, &artwork_title, branch_id)?;
    Ok(BranchPublication {
        branch_id: branch_id.to_owned(),
        artifact,
        config,
        records,
        models_ready,
        model_variant: model_info.0,
        encoder_sha256: model_info.1,
        decoder_sha256: model_info.2,
    })
}

/// 作品标题是根库事实：v7 作品库里没有 `library_nodes`，认证表也不能 JOIN 它。
///
/// 作品已永久删除时记录也已级联，标题退化为空串只影响展示。
fn artwork_title(handle: &ArtworkHandle) -> Result<String, String> {
    Ok(
        crate::library::artwork_facts(handle.repository_root(), handle.artwork_id())?
            .map(|facts| facts.title)
            .unwrap_or_default(),
    )
}

fn load_config(
    connection: &Connection,
    branch_id: &str,
    artwork_title: &str,
) -> Result<CertificationConfig, String> {
    let stored = connection
        .query_row(
            "SELECT branch_id, title, creator, rights_statement, authentication_content,
                    trustmark_enabled, certificate_path, signing_algorithm,
                    timestamp_url, jpeg_quality, background_color, watermark_strength,
                    additional_regions_json, updated_ms
             FROM certification_configs WHERE branch_id = ?1",
            [branch_id],
            |row| {
                let regions_json: String = row.get(12)?;
                Ok((
                    CertificationConfig {
                        branch_id: row.get(0)?,
                        title: row.get(1)?,
                        creator: row.get(2)?,
                        rights_statement: row.get(3)?,
                        authentication_content: row.get(4)?,
                        trustmark_enabled: row.get::<_, i64>(5)? != 0,
                        certificate_path: row.get(6)?,
                        signing_algorithm: row.get(7)?,
                        timestamp_url: row.get(8)?,
                        jpeg_quality: row.get(9)?,
                        background_color: row.get(10)?,
                        watermark_strength: row.get(11)?,
                        additional_regions: Vec::new(),
                        updated_ms: row.get(13)?,
                    },
                    regions_json,
                ))
            },
        )
        .optional()
        .map_err(storage::database_error)?;
    match stored {
        Some((mut config, json)) => {
            config.additional_regions = serde_json::from_str(&json)
                .map_err(|error| format!("认证区域配置无效：{error}"))?;
            Ok(config)
        }
        None => default_config(connection, branch_id, artwork_title),
    }
}

/// 首次进入发布页时的默认配置：只把作品标题填进去。
fn default_config(
    connection: &Connection,
    branch_id: &str,
    artwork_title: &str,
) -> Result<CertificationConfig, String> {
    let exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM branches WHERE id = ?1)",
            [branch_id],
            |row| row.get(0),
        )
        .map_err(storage::database_error)?;
    if !exists {
        return Err("找不到分支".into());
    }
    let title = artwork_title.to_owned();
    Ok(CertificationConfig {
        branch_id: branch_id.to_owned(),
        title,
        creator: String::new(),
        rights_statement: String::new(),
        authentication_content: String::new(),
        trustmark_enabled: true,
        certificate_path: String::new(),
        signing_algorithm: "es256".into(),
        timestamp_url: None,
        jpeg_quality: 92,
        background_color: "#FFFFFF".into(),
        watermark_strength: 0.95,
        additional_regions: Vec::new(),
        updated_ms: 0,
    })
}

pub(crate) fn insert_record(
    handle: &ArtworkHandle,
    record: &NewCertificationRecord<'_>,
    cleanup_ids: &[String],
) -> Result<CertificationRecord, String> {
    // 根库事实在事务外取：v6 单库时根库就是当前文件，写事务里再开读连接会撞 WAL 快照。
    let artwork_title = artwork_title(handle)?;
    let mut connection = handle.open_data()?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    save_config(&transaction, record.config, record.created_ms)?;
    transaction
        .execute(
            "INSERT INTO certification_records
             (id, final_artifact_id, branch_id, history_id, watermark_id,
              trustmark_enabled, output_path, stored_path, output_sha256, output_bytes,
              title, creator, rights_statement, authentication_content, regions_json,
              c2pa_manifest_label, c2pa_manifest_json, validation_state, created_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            params![
                record.id,
                record.final_artifact_id,
                record.branch_id,
                record.history_id,
                record.watermark_id,
                record.config.trustmark_enabled,
                record.output_path,
                record.stored_path,
                record.output_sha256,
                record.output_bytes,
                record.config.title.trim(),
                record.config.creator.trim(),
                record.config.rights_statement.trim(),
                record.config.authentication_content.trim(),
                serde_json::to_string(&record.config.additional_regions)
                    .map_err(|error| format!("无法保存水印区域：{error}"))?,
                super::c2pa::ASSERTION_LABEL,
                record.c2pa_manifest_json,
                record.validation_state,
                record.created_ms,
            ],
        )
        .map_err(storage::database_error)?;
    cleanup::complete(&transaction, cleanup_ids)?;
    let inserted = query_artwork_records(
        &transaction,
        &artwork_title,
        "WHERE record.id = ?1 ORDER BY record.created_ms DESC",
        record.id,
    )?
    .into_iter()
    .next()
    .ok_or_else(|| "发布记录写入后无法回读".to_owned())?;
    transaction.commit().map_err(storage::database_error)?;
    crate::projection::apply_after_write(handle);
    Ok(inserted)
}

fn save_config(
    transaction: &Transaction<'_>,
    config: &CertificationConfig,
    updated_ms: i64,
) -> Result<(), String> {
    transaction
        .execute(
            "INSERT INTO certification_configs
             (branch_id, title, creator, rights_statement, authentication_content,
              trustmark_enabled, certificate_path, signing_algorithm,
              timestamp_url, jpeg_quality, background_color, watermark_strength,
              additional_regions_json, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(branch_id) DO UPDATE SET
               title=excluded.title, creator=excluded.creator,
               rights_statement=excluded.rights_statement,
               authentication_content=excluded.authentication_content,
               trustmark_enabled=excluded.trustmark_enabled,
               certificate_path=excluded.certificate_path,
               signing_algorithm=excluded.signing_algorithm,
               timestamp_url=excluded.timestamp_url, jpeg_quality=excluded.jpeg_quality,
               background_color=excluded.background_color,
               watermark_strength=excluded.watermark_strength,
               additional_regions_json=excluded.additional_regions_json,
               updated_ms=excluded.updated_ms",
            params![
                config.branch_id,
                config.title.trim(),
                config.creator.trim(),
                config.rights_statement.trim(),
                config.authentication_content.trim(),
                config.trustmark_enabled,
                config.certificate_path.trim(),
                config.signing_algorithm.trim(),
                config
                    .timestamp_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty()),
                config.jpeg_quality,
                config.background_color,
                config.watermark_strength,
                serde_json::to_string(&config.additional_regions)
                    .map_err(|error| format!("无法保存水印区域：{error}"))?,
                updated_ms,
            ],
        )
        .map_err(storage::database_error)?;
    Ok(())
}

pub(crate) fn records_by_identifier(
    root: &Path,
    identifier: &str,
) -> Result<Vec<CertificationRecord>, String> {
    query_records(
        &storage::open_repository(root)?,
        "WHERE record.id = ?1 OR record.watermark_id = ?1 ORDER BY record.created_ms DESC",
        identifier,
    )
}

pub(crate) fn search_records(root: &Path, query: &str) -> Result<Vec<CertificationRecord>, String> {
    let pattern = format!("%{}%", query.trim());
    query_records(
        &storage::open_repository(root)?,
        "WHERE record.id LIKE ?1 OR record.watermark_id LIKE ?1 OR record.title LIKE ?1
           OR record.creator LIKE ?1 OR record.output_path LIKE ?1
         ORDER BY record.created_ms DESC LIMIT 100",
        &pattern,
    )
}

pub(crate) fn certification_storage_path(
    handle: &ArtworkHandle,
    branch_id: &str,
    record_id: &str,
) -> Result<PathBuf, String> {
    let artwork_id: String = handle
        .open_data()?
        .query_row(
            "SELECT artwork_id FROM branches WHERE id = ?1",
            [branch_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage::database_error)?
        .ok_or("找不到发布记录所属分支")?;
    Ok(super::publication_repository::certification_copy_path(
        handle.repository_root(),
        &artwork_id,
        branch_id,
        record_id,
    ))
}

pub(crate) fn record_source_path(
    handle: &ArtworkHandle,
    record_id: &str,
) -> Result<PathBuf, String> {
    let stored: Option<(String, String)> = handle
        .open_data()?
        .query_row(
            "SELECT stored_path, output_sha256 FROM certification_records WHERE id = ?1",
            [record_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(storage::database_error)?;
    let (stored_path, output_sha256) = stored.ok_or("找不到发布记录")?;
    let path = storage::resolve_path(handle.repository_root(), &stored_path)?;
    storage::verify_file_sha256(&path, &output_sha256, "认证仓库副本")?;
    Ok(path)
}

pub(crate) fn record_branch(handle: &ArtworkHandle, record_id: &str) -> Result<String, String> {
    handle
        .open_data()?
        .query_row(
            "SELECT branch_id FROM certification_records WHERE id = ?1",
            [record_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage::database_error)?
        .ok_or_else(|| "找不到发布记录".to_owned())
}

/// 删除单条发布记录：事务内为仓库内认证 JPG 副本登记带哈希的清理意图，
/// 再删除记录行；提交后由调用方执行清理，失败项留在队列中可重试。
pub(crate) fn remove_record(
    handle: &ArtworkHandle,
    record_id: &str,
) -> Result<Vec<String>, String> {
    let mut connection = handle.open_data()?;
    let transaction = connection.transaction().map_err(storage::database_error)?;
    let stored: Option<(String, String)> = transaction
        .query_row(
            "SELECT stored_path, output_sha256 FROM certification_records WHERE id = ?1",
            [record_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(storage::database_error)?;
    let (stored_path, output_sha256) = stored.ok_or("找不到发布记录")?;
    let cleanup_id = cleanup::enqueue_repository_file_with_hash(
        &transaction,
        &stored_path,
        &output_sha256,
        "delete_certification_record",
    )?;
    let deleted = transaction
        .execute(
            "DELETE FROM certification_records WHERE id = ?1",
            [record_id],
        )
        .map_err(storage::database_error)?;
    if deleted != 1 {
        return Err("找不到发布记录".into());
    }
    transaction.commit().map_err(storage::database_error)?;
    crate::projection::apply_after_write(handle);
    Ok(vec![cleanup_id])
}

fn records_for_branch(
    connection: &Connection,
    artwork_title: &str,
    branch_id: &str,
) -> Result<Vec<CertificationRecord>, String> {
    query_artwork_records(
        connection,
        artwork_title,
        "WHERE record.branch_id = ?1 ORDER BY record.created_ms DESC",
        branch_id,
    )
}

/// 作品库内的记录查询：作品标题由调用方从根库取好再传入。
///
/// v7 起认证记录在 `artworks/<id>/artwork.sqlite3`，那里没有 `library_nodes`，
/// 不能在作品库连接上 JOIN 根表。
fn query_artwork_records(
    connection: &Connection,
    artwork_title: &str,
    clause: &str,
    value: &str,
) -> Result<Vec<CertificationRecord>, String> {
    let sql = format!(
        "SELECT record.id, b.artwork_id, ?2, record.branch_id, b.title,
                record.history_id, record.watermark_id,
                record.trustmark_enabled, record.output_path,
                record.output_sha256, record.output_bytes, record.title, record.creator, record.rights_statement,
                record.authentication_content, record.regions_json,
                record.c2pa_manifest_label, record.c2pa_manifest_json,
                record.validation_state, record.created_ms
         FROM certification_records record
         JOIN branches b ON b.id = record.branch_id
         {clause}"
    );
    let mut statement = connection.prepare(&sql).map_err(storage::database_error)?;
    let records = statement
        .query_map(params![value, artwork_title], certification_record_from_row)
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(records)
}

/// 根库单库口径的记录查询：只用于 v6 仓库上的识别搜索与解码（见计划批 8）。
fn query_records(
    connection: &Connection,
    clause: &str,
    value: &str,
) -> Result<Vec<CertificationRecord>, String> {
    let sql = format!(
        "SELECT record.id, b.artwork_id, artwork.title, record.branch_id, b.title,
                record.history_id, record.watermark_id,
                record.trustmark_enabled, record.output_path,
                record.output_sha256, record.output_bytes, record.title, record.creator, record.rights_statement,
                record.authentication_content, record.regions_json,
                record.c2pa_manifest_label, record.c2pa_manifest_json,
                record.validation_state, record.created_ms
         FROM certification_records record
         JOIN branches b ON b.id = record.branch_id
         JOIN library_nodes artwork ON artwork.id = b.artwork_id
         {clause}"
    );
    let mut statement = connection.prepare(&sql).map_err(storage::database_error)?;
    let records = statement
        .query_map([value], certification_record_from_row)
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(records)
}

fn certification_record_from_row(row: &Row<'_>) -> rusqlite::Result<CertificationRecord> {
    let regions_json: String = row.get(15)?;
    let additional_regions: Vec<NormalizedRegion> =
        serde_json::from_str(&regions_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                regions_json.len(),
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?;
    Ok(CertificationRecord {
        id: row.get(0)?,
        artwork_id: row.get(1)?,
        artwork_title: row.get(2)?,
        branch_id: row.get(3)?,
        branch_title: row.get(4)?,
        history_id: row.get(5)?,
        watermark_id: row.get(6)?,
        trustmark_enabled: row.get::<_, i64>(7)? != 0,
        output_path: row.get(8)?,
        output_sha256: row.get(9)?,
        output_bytes: row.get(10)?,
        title: row.get(11)?,
        creator: row.get(12)?,
        rights_statement: row.get(13)?,
        authentication_content: row.get(14)?,
        additional_regions,
        c2pa_manifest_label: row.get(16)?,
        c2pa_manifest_json: row.get(17)?,
        validation_state: row.get(18)?,
        created_ms: row.get(19)?,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use sha2::Digest;

    use super::*;
    use crate::authenticity::test_support::{
        initialize_record_fixture, initialize_split_publication,
    };

    #[test]
    fn invalid_regions_json_is_not_silently_replaced() {
        let connection = Connection::open_in_memory().unwrap();
        let error = connection
            .query_row(
                "SELECT 'record', 'artwork', 'Artwork', 'branch', 'Branch',
                        'history', NULL, 0, 'C:/output.jpg', 'hash', 1,
                        'Title', 'Creator', '', '', '{', NULL, NULL, NULL, 0",
                [],
                certification_record_from_row,
            )
            .unwrap_err();

        assert!(
            matches!(error, rusqlite::Error::FromSqlConversionFailure(..)),
            "{error}"
        );
    }

    #[test]
    fn record_source_rejects_a_replaced_repository_copy() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let stored_path = "artworks/certified.jpg";
        let expected = hex::encode_upper(sha2::Sha256::digest(b"original"));
        initialize_record_fixture(&root, stored_path, &expected);
        let absolute = storage::resolve_path(&root, stored_path).unwrap();
        fs::create_dir_all(absolute.parent().unwrap()).unwrap();
        fs::write(&absolute, b"replacement").unwrap();
        let handle = storage::ArtworkHandle::for_test(&root, "artwork");

        let error = record_source_path(&handle, "record").unwrap_err();

        assert!(error.contains("已损坏或被替换"), "{error}");
    }

    #[test]
    fn remove_record_deletes_row_and_enqueues_hashed_cleanup() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let stored_path = "artworks/certified.jpg";
        let expected = hex::encode_upper(sha2::Sha256::digest(b"original"));
        initialize_record_fixture(&root, stored_path, &expected);
        let absolute = storage::resolve_path(&root, stored_path).unwrap();
        fs::create_dir_all(absolute.parent().unwrap()).unwrap();
        fs::write(&absolute, b"original").unwrap();
        let handle = storage::ArtworkHandle::for_test(&root, "artwork");

        assert_eq!(record_branch(&handle, "record").unwrap(), "branch");
        assert_eq!(
            record_branch(&handle, "missing").unwrap_err(),
            "找不到发布记录"
        );

        let cleanup_ids = remove_record(&handle, "record").unwrap();
        assert_eq!(cleanup_ids.len(), 1);

        // 提交后记录行已删除，带哈希的清理意图仍留在队列中等待执行。
        let connection = storage::open_repository(&root).unwrap();
        let remaining: i64 = connection
            .query_row(
                "SELECT (SELECT COUNT(*) FROM certification_records)
                      + (SELECT COUNT(*) FROM pending_file_cleanup)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 1);
        assert!(remove_record(&handle, "record").is_err());
        assert!(absolute.exists());

        // 执行清理：副本哈希匹配，文件与队列项一并移除。
        let report = cleanup::run(&root, &cleanup_ids).unwrap();
        assert!(report.failures.is_empty());
        assert!(!absolute.exists());
        let pending: i64 = storage::open_repository(&root)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM pending_file_cleanup", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(pending, 0);
    }

    /// 首次进入发布页的默认配置要填作品标题；标题在根库，v7 作品库里没有
    /// `library_nodes`，不能在作品库连接上 JOIN。
    #[test]
    fn default_config_uses_root_artwork_title_on_split_repository() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let publication = initialize_split_publication(&root, "拆库作品");
        let handle = ArtworkHandle::new(&root, &publication.artwork_id).unwrap();

        let loaded = get_publication(
            &handle,
            &publication.branch_id,
            false,
            (String::new(), None, None),
        )
        .unwrap();

        assert_eq!(loaded.config.title, "拆库作品");
        assert_eq!(loaded.config.branch_id, publication.branch_id);
        assert_eq!(loaded.config.signing_algorithm, "es256");
    }
}
