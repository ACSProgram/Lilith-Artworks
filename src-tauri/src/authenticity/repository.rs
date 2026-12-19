use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};

use crate::error::{keys, AppError};
use crate::{
    cleanup,
    storage::{self, ArtworkHandle},
};

use super::model::{
    BranchPublication, CertificationConfig, CertificationRecord, CertificationRecordSummary,
    NormalizedRegion,
};

/// 解码命中的候选记录：所属作品库可读时 `record` 是完整记录；不可读时只有
/// 根库投影字段，`details_available` 为假，由界面提示详情不可用。
pub(crate) struct LocatedRecord {
    pub(crate) record: CertificationRecord,
    pub(crate) details_available: bool,
}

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
) -> Result<BranchPublication, AppError> {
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
fn artwork_title(handle: &ArtworkHandle) -> Result<String, AppError> {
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
) -> Result<CertificationConfig, AppError> {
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
            config.additional_regions = serde_json::from_str(&json).map_err(|error| {
                AppError::invalid_input(keys::errors::authenticity::repository::LOAD_CONFIG)
                    .with_param("error", error)
            })?;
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
) -> Result<CertificationConfig, AppError> {
    let exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM branches WHERE id = ?1)",
            [branch_id],
            |row| row.get(0),
        )
        .map_err(storage::database_error)?;
    if !exists {
        return Err(AppError::not_found(
            keys::errors::authenticity::repository::DEFAULT_CONFIG,
        ));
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
) -> Result<CertificationRecord, AppError> {
    // 根库事实在事务外取：v6 单库时根库就是当前文件，写事务里再开读连接会撞 WAL 快照。
    let artwork_title = artwork_title(handle)?;
    crate::projection::mark_dirty(handle)?;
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
                    .map_err(|error| AppError::internal(keys::errors::authenticity::repository::INSERT_RECORD).with_param("error", error))?,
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
    .ok_or_else(|| {
        AppError::internal(keys::errors::authenticity::repository::insert_record::PUBLICATION_RECORD_READ_BACK_FAILED)
    })?;
    transaction.commit().map_err(storage::database_error)?;
    crate::projection::apply_after_write(handle);
    Ok(inserted)
}

fn save_config(
    transaction: &Transaction<'_>,
    config: &CertificationConfig,
    updated_ms: i64,
) -> Result<(), AppError> {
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
                serde_json::to_string(&config.additional_regions).map_err(|error| {
                    AppError::internal(keys::errors::authenticity::repository::INSERT_RECORD)
                        .with_param("error", error)
                })?,
                updated_ms,
            ],
        )
        .map_err(storage::database_error)?;
    Ok(())
}

/// 按标识符查候选记录（识别解码用）。
///
/// v7 先在根库 `certification_index` 命中记录 ID / 水印 ID，再回所属作品库取完整
/// 记录；投影未命中不自动全库扫描。作品库不可读时保留投影级信息并标记
/// `details_available = false`，不把索引字段当成完整记录。
pub(crate) fn records_by_identifier(
    root: &Path,
    identifier: &str,
) -> Result<Vec<LocatedRecord>, AppError> {
    if !storage::is_split_repository(root)? {
        return query_records(
            &storage::open_repository(root)?,
            "WHERE record.id = ?1 OR record.watermark_id = ?1 ORDER BY record.created_ms DESC",
            identifier,
        )
        .map(|records| {
            records
                .into_iter()
                .map(|record| LocatedRecord {
                    record,
                    details_available: true,
                })
                .collect()
        });
    }

    let connection = storage::open_repository(root)?;
    let rows = index_rows(
        &connection,
        "WHERE index_row.record_id = ?1 OR index_row.watermark_id = ?1
          ORDER BY index_row.created_ms DESC",
        identifier,
    )?;
    let mut located = Vec::with_capacity(rows.len());
    for row in rows {
        match load_full_record(root, &row.artwork_id, &row.record_id) {
            Ok(Some(record)) => located.push(LocatedRecord {
                record,
                details_available: true,
            }),
            Ok(None) => {
                log::warn!(
                    "认证投影指向不存在的记录 {}（作品 {}），保留投影级候选",
                    row.record_id,
                    row.artwork_id
                );
                located.push(LocatedRecord {
                    record: projection_record(&row),
                    details_available: false,
                });
            }
            Err(error) => {
                log::warn!(
                    "作品 {} 的作品库不可用，识别候选 {} 只剩投影级信息：{error}",
                    row.artwork_id,
                    row.record_id
                );
                located.push(LocatedRecord {
                    record: projection_record(&row),
                    details_available: false,
                });
            }
        }
    }
    Ok(located)
}

/// 识别页的记录搜索：只查根库 `certification_index`，回填作品标题与分支标题，
/// 上限 100 条。完整记录（C2PA manifest、区域、认证副本路径）命中后再取。
pub(crate) fn search_records(
    root: &Path,
    query: &str,
) -> Result<Vec<CertificationRecordSummary>, AppError> {
    let pattern = format!("%{}%", query.trim());
    if !storage::is_split_repository(root)? {
        let connection = storage::open_repository(root)?;
        let records = query_records(
            &connection,
            "WHERE record.id LIKE ?1 OR record.watermark_id LIKE ?1 OR record.title LIKE ?1
               OR record.creator LIKE ?1 OR record.output_path LIKE ?1
             ORDER BY record.created_ms DESC LIMIT 100",
            &pattern,
        )?;
        let trashed = trashed_artwork_ids(&connection)?;
        return Ok(records
            .iter()
            .map(|record| summary_from_record(record, trashed.contains(&record.artwork_id)))
            .collect());
    }

    let connection = storage::open_repository(root)?;
    let rows = index_rows(
        &connection,
        "WHERE index_row.record_id LIKE ?1 OR index_row.watermark_id LIKE ?1
            OR index_row.title LIKE ?1 OR index_row.creator LIKE ?1
            OR index_row.output_path LIKE ?1
          ORDER BY index_row.created_ms DESC LIMIT 100",
        &pattern,
    )?;
    Ok(rows.iter().map(summary_from_index).collect())
}

/// v6 单库的搜索结果只有 `certification_records`，回收站状态另外从
/// `library_nodes` 取：拆库后这段查询不在作品库里，不能与记录查询合并。
fn trashed_artwork_ids(connection: &Connection) -> Result<HashSet<String>, AppError> {
    let mut statement = connection
        .prepare("SELECT id FROM library_nodes WHERE kind = 'artwork' AND trashed_ms IS NOT NULL")
        .map_err(storage::database_error)?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(storage::database_error)?
        .collect::<Result<HashSet<_>, _>>()
        .map_err(storage::database_error)?;
    Ok(rows)
}

#[derive(Debug)]
struct IndexRow {
    record_id: String,
    artwork_id: String,
    branch_id: String,
    watermark_id: Option<String>,
    title: String,
    creator: String,
    output_path: String,
    output_bytes: u64,
    validation_state: Option<String>,
    created_ms: i64,
    artwork_title: String,
    branch_title: String,
    artwork_trashed: bool,
}

/// 根库投影查询，join 作品树与分支投影取展示标题与回收站状态。
fn index_rows(
    connection: &Connection,
    clause: &str,
    value: &str,
) -> Result<Vec<IndexRow>, AppError> {
    let sql = format!(
        "SELECT index_row.record_id, index_row.artwork_id, index_row.branch_id,
                index_row.watermark_id, index_row.title, index_row.creator,
                index_row.output_path, index_row.output_bytes,
                index_row.validation_state, index_row.created_ms,
                {}, COALESCE(branch.title, ''),
                {}
           FROM certification_index index_row
           {}
           LEFT JOIN branch_index branch ON branch.branch_id = index_row.branch_id
           {clause}",
        crate::projection::ARTWORK_NODE_TITLE,
        crate::projection::ARTWORK_NODE_TRASHED,
        crate::projection::artwork_node_join("index_row.artwork_id"),
    );
    let mut statement = connection.prepare(&sql).map_err(storage::database_error)?;
    // 先收进局部变量：`query_map` 的迭代器借用 `statement`，直接在尾部返回会让它
    // 与语句的析构顺序冲突。
    let rows = statement
        .query_map([value], |row| {
            Ok(IndexRow {
                record_id: row.get(0)?,
                artwork_id: row.get(1)?,
                branch_id: row.get(2)?,
                watermark_id: row.get(3)?,
                title: row.get(4)?,
                creator: row.get(5)?,
                output_path: row.get(6)?,
                output_bytes: row.get(7)?,
                validation_state: row.get(8)?,
                created_ms: row.get(9)?,
                artwork_title: row.get(10)?,
                branch_title: row.get(11)?,
                artwork_trashed: row.get(12)?,
            })
        })
        .map_err(storage::database_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage::database_error);
    rows
}

fn load_full_record(
    root: &Path,
    artwork_id: &str,
    record_id: &str,
) -> Result<Option<CertificationRecord>, AppError> {
    let handle = ArtworkHandle::new(root, artwork_id)?;
    let connection = handle.open()?;
    let artwork_title = artwork_title(&handle)?;
    Ok(query_artwork_records(
        &connection,
        &artwork_title,
        "WHERE record.id = ?1 ORDER BY record.created_ms DESC",
        record_id,
    )?
    .into_iter()
    .next())
}

fn projection_record(row: &IndexRow) -> CertificationRecord {
    CertificationRecord {
        id: row.record_id.clone(),
        artwork_id: row.artwork_id.clone(),
        artwork_title: row.artwork_title.clone(),
        branch_id: row.branch_id.clone(),
        branch_title: row.branch_title.clone(),
        history_id: String::new(),
        watermark_id: row.watermark_id.clone(),
        trustmark_enabled: row.watermark_id.is_some(),
        output_path: row.output_path.clone(),
        output_sha256: String::new(),
        output_bytes: row.output_bytes,
        title: row.title.clone(),
        creator: row.creator.clone(),
        rights_statement: String::new(),
        authentication_content: String::new(),
        additional_regions: Vec::new(),
        c2pa_manifest_label: None,
        c2pa_manifest_json: None,
        validation_state: row.validation_state.clone(),
        created_ms: row.created_ms,
    }
}

fn summary_from_index(row: &IndexRow) -> CertificationRecordSummary {
    CertificationRecordSummary {
        id: row.record_id.clone(),
        artwork_id: row.artwork_id.clone(),
        artwork_title: row.artwork_title.clone(),
        artwork_trashed: row.artwork_trashed,
        branch_id: row.branch_id.clone(),
        branch_title: row.branch_title.clone(),
        watermark_id: row.watermark_id.clone(),
        trustmark_enabled: row.watermark_id.is_some(),
        output_path: row.output_path.clone(),
        output_bytes: row.output_bytes,
        title: row.title.clone(),
        creator: row.creator.clone(),
        created_ms: row.created_ms,
    }
}

fn summary_from_record(
    record: &CertificationRecord,
    artwork_trashed: bool,
) -> CertificationRecordSummary {
    CertificationRecordSummary {
        id: record.id.clone(),
        artwork_id: record.artwork_id.clone(),
        artwork_title: record.artwork_title.clone(),
        artwork_trashed,
        branch_id: record.branch_id.clone(),
        branch_title: record.branch_title.clone(),
        watermark_id: record.watermark_id.clone(),
        trustmark_enabled: record.trustmark_enabled,
        output_path: record.output_path.clone(),
        output_bytes: record.output_bytes,
        title: record.title.clone(),
        creator: record.creator.clone(),
        created_ms: record.created_ms,
    }
}

pub(crate) fn certification_storage_path(
    handle: &ArtworkHandle,
    branch_id: &str,
    record_id: &str,
) -> Result<PathBuf, AppError> {
    let artwork_id: String = handle
        .open_data()?
        .query_row(
            "SELECT artwork_id FROM branches WHERE id = ?1",
            [branch_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage::database_error)?
        .ok_or_else(|| {
            AppError::not_found(keys::errors::authenticity::repository::CERTIFICATION_STORAGE_PATH)
        })?;
    if artwork_id != handle.artwork_id() {
        return Err(AppError::not_found(
            keys::errors::authenticity::repository::CERTIFICATION_STORAGE_PATH,
        ));
    }
    Ok(super::publication_repository::certification_copy_path(
        handle, branch_id, record_id,
    ))
}

pub(crate) fn record_source_path(
    handle: &ArtworkHandle,
    record_id: &str,
) -> Result<PathBuf, AppError> {
    let stored: Option<(String, String)> = handle
        .open_data()?
        .query_row(
            "SELECT stored_path, output_sha256 FROM certification_records WHERE id = ?1",
            [record_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(storage::database_error)?;
    let (stored_path, output_sha256) = stored.ok_or_else(|| {
        AppError::not_found(keys::errors::authenticity::repository::RECORD_SOURCE_PATH)
    })?;
    let path = handle.resolve(&stored_path)?;
    storage::verify_file_sha256(
        &path,
        &output_sha256,
        keys::common::label::CERTIFICATION_REPOSITORY_COPY,
    )?;
    Ok(path)
}

pub(crate) fn record_branch(handle: &ArtworkHandle, record_id: &str) -> Result<String, AppError> {
    handle
        .open_data()?
        .query_row(
            "SELECT branch_id FROM certification_records WHERE id = ?1",
            [record_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage::database_error)?
        .ok_or_else(|| {
            AppError::not_found(keys::errors::authenticity::repository::RECORD_SOURCE_PATH)
        })
}

/// 删除单条发布记录：事务内为仓库内认证 JPG 副本登记带哈希的清理意图，
/// 再删除记录行；提交后由调用方执行清理，失败项留在队列中可重试。
pub(crate) fn remove_record(
    handle: &ArtworkHandle,
    record_id: &str,
) -> Result<Vec<String>, AppError> {
    crate::projection::mark_dirty(handle)?;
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
    let (stored_path, output_sha256) = stored.ok_or_else(|| {
        AppError::not_found(keys::errors::authenticity::repository::RECORD_SOURCE_PATH)
    })?;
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
        return Err(AppError::not_found(
            keys::errors::authenticity::repository::RECORD_SOURCE_PATH,
        ));
    }
    transaction.commit().map_err(storage::database_error)?;
    crate::projection::apply_after_write(handle);
    Ok(vec![cleanup_id])
}

fn records_for_branch(
    connection: &Connection,
    artwork_title: &str,
    branch_id: &str,
) -> Result<Vec<CertificationRecord>, AppError> {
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
) -> Result<Vec<CertificationRecord>, AppError> {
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
) -> Result<Vec<CertificationRecord>, AppError> {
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

        assert!(
            error.contains_key(
                crate::i18n::keys::errors::storage::verify_file_sha256::FILE_SHA256_MISMATCH
            ),
            "{error}"
        );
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
        assert!(record_branch(&handle, "missing")
            .unwrap_err()
            .contains_key(keys::errors::authenticity::repository::RECORD_SOURCE_PATH));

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

    fn insert_split_record(
        root: &Path,
        publication: &crate::authenticity::test_support::SplitPublication,
    ) {
        let watermark_id = "B".repeat(40);
        let connection = ArtworkHandle::new(root, &publication.artwork_id)
            .unwrap()
            .open()
            .unwrap();
        connection
            .execute(
                "INSERT INTO certification_records
                   (id, final_artifact_id, branch_id, history_id, watermark_id,
                    trustmark_enabled, output_path, stored_path, output_sha256,
                    output_bytes, title, creator, rights_statement,
                    authentication_content, regions_json, created_ms)
                 VALUES ('record', 'artifact', ?1, 'history', ?2, 1,
                         'C:/published/split.jpg', 'artworks/final.jpg', ?3,
                         8, 'Split Title', 'Creator', '', '', '[]', 5)",
                rusqlite::params![publication.branch_id, watermark_id, "A".repeat(64)],
            )
            .unwrap();
        storage::open_repository(root)
            .unwrap()
            .execute(
                "INSERT INTO certification_index
                   (record_id, artwork_id, branch_id, watermark_id, title, creator,
                    output_path, output_bytes, validation_state, created_ms)
                 VALUES ('record', ?1, ?2, ?3, 'Split Title', 'Creator',
                         'C:/published/split.jpg', 8, NULL, 5)",
                rusqlite::params![publication.artwork_id, publication.branch_id, watermark_id],
            )
            .unwrap();
    }

    #[test]
    fn split_search_marks_artworks_in_the_trash() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let publication = initialize_split_publication(&root, "拆库作品");
        insert_split_record(&root, &publication);
        storage::open_repository(&root)
            .unwrap()
            .execute(
                "UPDATE library_nodes SET trashed_ms = 5 WHERE id = ?1",
                [&publication.artwork_id],
            )
            .unwrap();

        let records = search_records(&root, "Split").unwrap();

        assert_eq!(records.len(), 1);
        assert!(
            records[0].artwork_trashed,
            "回收站作品仍要可搜，结果必须带标记"
        );
    }

    #[test]
    fn single_database_search_marks_artworks_in_the_trash() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        initialize_record_fixture(&root, "artworks/certified.jpg", &"A".repeat(64));

        let records = search_records(&root, "Title").unwrap();
        assert_eq!(records.len(), 1);
        assert!(!records[0].artwork_trashed, "未进回收站时不能标记");

        storage::open_repository(&root)
            .unwrap()
            .execute(
                "UPDATE library_nodes SET trashed_ms = 5 WHERE id = ?1",
                [crate::authenticity::test_support::FIXTURE_ARTWORK_ID],
            )
            .unwrap();

        let records = search_records(&root, "Title").unwrap();
        assert_eq!(records.len(), 1);
        assert!(records[0].artwork_trashed);
    }

    #[test]
    fn split_search_reads_projection_and_root_titles() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let publication = initialize_split_publication(&root, "拆库作品");
        insert_split_record(&root, &publication);

        let records = search_records(&root, "Split").unwrap();

        assert_eq!(records.len(), 1);
        assert_eq!(records[0].artwork_title, "拆库作品");
        assert_eq!(records[0].branch_title, "Main");
        assert!(records[0].trustmark_enabled);
    }

    #[test]
    fn split_identifier_degrades_when_artwork_database_is_unreadable() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let publication = initialize_split_publication(&root, "拆库作品");
        insert_split_record(&root, &publication);
        let database = ArtworkHandle::new(&root, &publication.artwork_id)
            .unwrap()
            .database_path();
        for path in storage::database_files(&database) {
            let _ = fs::remove_file(path);
        }

        let located = records_by_identifier(&root, &"B".repeat(40)).unwrap();

        assert_eq!(located.len(), 1);
        assert!(!located[0].details_available);
        assert_eq!(located[0].record.title, "Split Title");
        assert!(located[0].record.output_sha256.is_empty());
        assert_eq!(search_records(&root, "Split").unwrap().len(), 1);
    }

    #[test]
    fn split_identifier_read_does_not_wait_for_a_root_write_transaction() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repository");
        let publication = initialize_split_publication(&root, "拆库作品");
        insert_split_record(&root, &publication);
        let mut connection = storage::open_repository(&root).unwrap();
        let transaction = connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        let started = std::time::Instant::now();

        let located = records_by_identifier(&root, &"B".repeat(40)).unwrap();

        assert_eq!(located.len(), 1);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        transaction.rollback().unwrap();
    }
}
