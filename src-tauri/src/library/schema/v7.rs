//! v7 双库 schema：根库（目录、投影、队列）与作品库（历史、认证、素材板、outbox）。
//!
//! 批 1 把 v7 建表 SQL 一次定稿并登记表归属；批 3 的拆库迁移开始使用这里的建表
//! 函数。v7 DDL 随基础版本落地冻结，功能版本不新增表、不补列。
//!
//! 根库 `artworks.migration_failed_reason` 是拆库升级的失败标记：单个作品迁移失败时
//! 根库仍保留它的作品行，选中时据此说明「历史记录未迁移，图片与成品文件仍在」。
//!
//! 两套建表都从空白开始：迁移只做数据搬运，不复用旧版本的建表步骤，也不把旧单库
//! 指向 `artworks(id)` 的外键与触发器原样复制到作品库。作品库用 `artwork_meta`
//! 记录自己的作品身份，打开时由 `storage::ArtworkHandle` 校验。

// 批 1 只定稿、不接线：这些建表入口与归属清单要到批 3 的拆库迁移才进入产品路径。
#![allow(dead_code)]

use rusqlite::Connection;

use crate::error::{keys, AppError};
use crate::storage::validate_uuid;

pub(in crate::library) const V7_SCHEMA_VERSION: i64 = 7;

/// 表所在的数据库。`pending_file_cleanup` 在两库各有一份，因此归属按
/// 「数据库 + 表名」判定，不能只看表名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::library) enum DbKind {
    Root,
    Artwork,
}

/// 表所属领域。公共表（身份、队列、投影）只经共用函数访问，不由领域直接写 SQL。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::library) enum TableDomain {
    Library,
    History,
    Authenticity,
    PinBoard,
    Backup,
    Public,
}

/// 一条表归属登记。
#[derive(Debug, Clone, Copy)]
pub(in crate::library) struct TableOwnership {
    pub(in crate::library) name: &'static str,
    pub(in crate::library) db: DbKind,
    pub(in crate::library) domain: TableDomain,
}

/// v7 表归属清单。新增表必须在这里登记，并由 `schema/v7.rs` 的建表测试守护：
/// 建出来的表与清单必须逐项一致。
pub(in crate::library) const TABLE_OWNERSHIP: &[TableOwnership] = &[
    // 根库：作品树、跨作品投影、根队列与整仓备份结果。
    TableOwnership {
        name: "repository_meta",
        db: DbKind::Root,
        domain: TableDomain::Public,
    },
    TableOwnership {
        name: "library_nodes",
        db: DbKind::Root,
        domain: TableDomain::Library,
    },
    TableOwnership {
        name: "artworks",
        db: DbKind::Root,
        domain: TableDomain::Library,
    },
    TableOwnership {
        name: "branch_index",
        db: DbKind::Root,
        domain: TableDomain::Library,
    },
    TableOwnership {
        name: "certification_index",
        db: DbKind::Root,
        domain: TableDomain::Authenticity,
    },
    TableOwnership {
        name: "pending_file_cleanup",
        db: DbKind::Root,
        domain: TableDomain::Public,
    },
    TableOwnership {
        name: "repository_backup_runs",
        db: DbKind::Root,
        domain: TableDomain::Backup,
    },
    // 作品库：历史、认证、素材板与作品内队列/outbox。
    TableOwnership {
        name: "artwork_meta",
        db: DbKind::Artwork,
        domain: TableDomain::Public,
    },
    TableOwnership {
        name: "branches",
        db: DbKind::Artwork,
        domain: TableDomain::History,
    },
    TableOwnership {
        name: "history_nodes",
        db: DbKind::Artwork,
        domain: TableDomain::History,
    },
    TableOwnership {
        name: "history_edges",
        db: DbKind::Artwork,
        domain: TableDomain::History,
    },
    TableOwnership {
        name: "final_artifacts",
        db: DbKind::Artwork,
        domain: TableDomain::Authenticity,
    },
    TableOwnership {
        name: "certification_configs",
        db: DbKind::Artwork,
        domain: TableDomain::Authenticity,
    },
    TableOwnership {
        name: "certification_records",
        db: DbKind::Artwork,
        domain: TableDomain::Authenticity,
    },
    TableOwnership {
        name: "pin_boards",
        db: DbKind::Artwork,
        domain: TableDomain::PinBoard,
    },
    TableOwnership {
        name: "pin_board_items",
        db: DbKind::Artwork,
        domain: TableDomain::PinBoard,
    },
    TableOwnership {
        name: "pin_board_bitmaps",
        db: DbKind::Artwork,
        domain: TableDomain::PinBoard,
    },
    TableOwnership {
        name: "pin_board_texts",
        db: DbKind::Artwork,
        domain: TableDomain::PinBoard,
    },
    TableOwnership {
        name: "pin_board_strokes",
        db: DbKind::Artwork,
        domain: TableDomain::PinBoard,
    },
    TableOwnership {
        name: "pin_board_history",
        db: DbKind::Artwork,
        domain: TableDomain::PinBoard,
    },
    TableOwnership {
        name: "pending_file_cleanup",
        db: DbKind::Artwork,
        domain: TableDomain::Public,
    },
    TableOwnership {
        name: "pending_projection",
        db: DbKind::Artwork,
        domain: TableDomain::Public,
    },
];

/// 根库建表 SQL：作品树与作品身份是权威，投影与队列是可重建的派生结构。
const ROOT_TABLES_SQL: &str = "
             CREATE TABLE repository_meta (
               key TEXT PRIMARY KEY,
               value TEXT NOT NULL
             );
             INSERT INTO repository_meta (key, value) VALUES
               ('format', 'lilith-artworks'),
               ('schema_version', '7');

             CREATE TABLE library_nodes (
               id TEXT PRIMARY KEY,
               parent_id TEXT REFERENCES library_nodes(id) ON DELETE CASCADE,
               kind TEXT NOT NULL CHECK (kind IN ('group', 'artwork')),
               title TEXT NOT NULL CHECK (length(title) BETWEEN 1 AND 160),
               position INTEGER NOT NULL CHECK (position >= 0),
               created_ms INTEGER NOT NULL,
               updated_ms INTEGER NOT NULL,
               trashed_ms INTEGER,
               trash_root_id TEXT,
               restore_parent_id TEXT,
               restore_position INTEGER
             );
             CREATE INDEX library_nodes_parent_position
               ON library_nodes(parent_id, position, id);
             CREATE INDEX library_nodes_trash
               ON library_nodes(trashed_ms, trash_root_id);

             -- storage_root：作品库与载荷的位置。NULL 表示库内（artworks/<id>/），
             -- 非空是该作品外部根的绝对路径。外置作品（导入、锁定、备份、清理、
             -- 重新定位与转到库内）都读这一列；v7 表结构随基础版本冻结，事后补列
             -- 只能等 v8 迁移，所以它在批 10–12 接线之前就已预留。
             CREATE TABLE artworks (
               id TEXT PRIMARY KEY REFERENCES library_nodes(id) ON DELETE CASCADE,
               description TEXT NOT NULL DEFAULT '',
               created_ms INTEGER NOT NULL,
               updated_ms INTEGER NOT NULL,
               migration_failed_reason TEXT,
               storage_root TEXT CHECK (storage_root IS NULL OR length(storage_root) > 0)
             );

             CREATE TABLE branch_index (
               branch_id TEXT PRIMARY KEY,
               artwork_id TEXT NOT NULL,
               title TEXT NOT NULL,
               source_path TEXT NOT NULL,
               source_path_key TEXT NOT NULL,
               created_ms INTEGER NOT NULL,
               backup_enabled INTEGER NOT NULL CHECK (backup_enabled IN (0, 1)),
               backup_interval_minutes INTEGER NOT NULL
                 CHECK (backup_interval_minutes BETWEEN 1 AND 10080),
               backup_retry_at_ms INTEGER,
               last_check_ms INTEGER,
               last_success_ms INTEGER,
               last_error TEXT,
               last_check_elapsed_ms INTEGER,
               consecutive_backup_failures INTEGER NOT NULL DEFAULT 0
                 CHECK (consecutive_backup_failures >= 0),
               backup_disable_notice_pending INTEGER NOT NULL DEFAULT 0
                 CHECK (backup_disable_notice_pending IN (0, 1)),
               backup_quick_enabled INTEGER NOT NULL DEFAULT 0
                 CHECK (backup_quick_enabled IN (0, 1)),
               quick_hit_count INTEGER NOT NULL DEFAULT 0 CHECK (quick_hit_count >= 0),
               last_source_size INTEGER,
               final_artifact_locked INTEGER NOT NULL DEFAULT 0
                 CHECK (final_artifact_locked IN (0, 1)),
               updated_ms INTEGER NOT NULL
             );
             CREATE INDEX branch_index_artwork ON branch_index(artwork_id);
             CREATE INDEX branch_index_due
               ON branch_index(backup_enabled, backup_retry_at_ms);

             CREATE TABLE certification_index (
               record_id TEXT PRIMARY KEY,
               artwork_id TEXT NOT NULL,
               branch_id TEXT NOT NULL,
               watermark_id TEXT,
               title TEXT NOT NULL,
               creator TEXT NOT NULL,
               output_path TEXT NOT NULL,
               output_bytes INTEGER NOT NULL CHECK (output_bytes >= 0),
               validation_state TEXT,
               created_ms INTEGER NOT NULL
             );
             CREATE INDEX certification_index_watermark
               ON certification_index(watermark_id, created_ms DESC);
             CREATE INDEX certification_index_artwork
               ON certification_index(artwork_id, created_ms DESC);
             CREATE INDEX certification_index_created
               ON certification_index(created_ms DESC, record_id);

             -- external_directory 为外置作品的作品根：作品库与载荷在仓库之外时，
             -- 按受管范围清理那个目录发生在库外，repository_directory 会被按仓库根
             -- 解析到错误位置。取值现在由 `cleanup` 执行：只删受管条目，目录空了
             -- 才移除，不是删除整个目录。v7 CHECK 冻结后补取值要重建表，所以它与
             -- storage_root 一样在本批接线之前就已预留。
             CREATE TABLE pending_file_cleanup (
               id TEXT PRIMARY KEY,
               path_kind TEXT NOT NULL CHECK (path_kind IN ('repository_file', 'repository_directory', 'external_file', 'external_directory')),
               path TEXT NOT NULL,
               expected_sha256 TEXT CHECK (expected_sha256 IS NULL OR length(expected_sha256) = 64),
               reason TEXT NOT NULL,
               created_ms INTEGER NOT NULL,
               last_attempt_ms INTEGER,
               last_error TEXT,
               UNIQUE (path_kind, path)
             );
             CREATE INDEX pending_file_cleanup_created
               ON pending_file_cleanup(created_ms, id);

             CREATE TABLE repository_backup_runs (
               id TEXT PRIMARY KEY,
               backup_path TEXT NOT NULL,
               repository_path TEXT NOT NULL,
               file_count INTEGER NOT NULL CHECK (file_count >= 0),
               total_bytes INTEGER NOT NULL CHECK (total_bytes >= 0),
               history_nodes INTEGER NOT NULL CHECK (history_nodes >= 0),
               final_artifacts INTEGER NOT NULL CHECK (final_artifacts >= 0),
               certification_records INTEGER NOT NULL CHECK (certification_records >= 0),
               created_ms INTEGER NOT NULL
             );
             CREATE INDEX repository_backup_runs_created
               ON repository_backup_runs(created_ms DESC, id);

             CREATE TRIGGER artwork_nodes_only
             BEFORE INSERT ON artworks
             WHEN (SELECT kind FROM library_nodes WHERE id = NEW.id) <> 'artwork'
             BEGIN
               SELECT RAISE(ABORT, 'artwork metadata requires an artwork node');
             END;

             CREATE TRIGGER groups_cannot_have_artwork_metadata
             BEFORE UPDATE OF kind ON library_nodes
             WHEN NEW.kind = 'group' AND EXISTS (SELECT 1 FROM artworks WHERE id = NEW.id)
             BEGIN
               SELECT RAISE(ABORT, 'artwork node kind cannot be changed');
             END;

             CREATE TRIGGER artwork_nodes_are_leaves_on_insert
             BEFORE INSERT ON library_nodes
             WHEN NEW.parent_id IS NOT NULL
               AND (SELECT kind FROM library_nodes WHERE id = NEW.parent_id) = 'artwork'
             BEGIN
               SELECT RAISE(ABORT, 'artwork nodes cannot contain children');
             END;

             CREATE TRIGGER artwork_nodes_are_leaves_on_move
             BEFORE UPDATE OF parent_id ON library_nodes
             WHEN NEW.parent_id IS NOT NULL
               AND (SELECT kind FROM library_nodes WHERE id = NEW.parent_id) = 'artwork'
             BEGIN
               SELECT RAISE(ABORT, 'artwork nodes cannot contain children');
             END;";

/// 作品库建表 SQL：历史、认证、素材板是权威；`pending_projection` 是待投影 outbox。
/// 原先指向根库 `artworks(id)` 的外键与素材板触发器已删除，身份改由 `artwork_meta`
/// 校验；发布 → 历史的外键仍在同一作品库内。
const ARTWORK_TABLES_SQL: &str = "
             CREATE TABLE artwork_meta (
               key TEXT PRIMARY KEY,
               value TEXT NOT NULL
             );
             INSERT INTO artwork_meta (key, value) VALUES
               ('format', 'lilith-artworks'),
               ('schema_version', '7');

             CREATE TABLE branches (
               id TEXT PRIMARY KEY,
               artwork_id TEXT NOT NULL,
               title TEXT NOT NULL CHECK (length(title) BETWEEN 1 AND 160),
               source_path TEXT NOT NULL,
               source_path_key TEXT NOT NULL,
               head_history_id TEXT REFERENCES history_nodes(id) ON DELETE SET NULL,
               created_from_history_id TEXT REFERENCES history_nodes(id) ON DELETE SET NULL,
               backup_enabled INTEGER NOT NULL DEFAULT 1 CHECK (backup_enabled IN (0, 1)),
               backup_interval_minutes INTEGER NOT NULL DEFAULT 5 CHECK (backup_interval_minutes BETWEEN 1 AND 10080),
               last_check_ms INTEGER,
               last_success_ms INTEGER,
               last_error TEXT,
               consecutive_backup_failures INTEGER NOT NULL DEFAULT 0 CHECK (consecutive_backup_failures >= 0),
               backup_retry_at_ms INTEGER,
               backup_disable_notice_pending INTEGER NOT NULL DEFAULT 0 CHECK (backup_disable_notice_pending IN (0, 1)),
               backup_quick_enabled INTEGER NOT NULL DEFAULT 0 CHECK (backup_quick_enabled IN (0, 1)),
               last_source_size INTEGER,
               last_source_modified_ms INTEGER,
               last_check_elapsed_ms INTEGER,
               last_check_mode TEXT CHECK (last_check_mode IN ('quick', 'full', 'fallback')),
               quick_hit_count INTEGER NOT NULL DEFAULT 0 CHECK (quick_hit_count >= 0),
               created_ms INTEGER NOT NULL,
               updated_ms INTEGER NOT NULL,
               UNIQUE (artwork_id, source_path_key)
             );
             CREATE INDEX branches_artwork_created ON branches(artwork_id, created_ms, id);

             CREATE TABLE history_nodes (
               id TEXT PRIMARY KEY,
               artwork_id TEXT NOT NULL,
               created_on_branch_id TEXT NOT NULL REFERENCES branches(id) ON DELETE RESTRICT,
               parent_id TEXT REFERENCES history_nodes(id) ON DELETE CASCADE,
               title TEXT NOT NULL CHECK (length(title) BETWEEN 1 AND 160),
               note TEXT NOT NULL DEFAULT '' CHECK (length(note) <= 500),
               commit_kind TEXT NOT NULL DEFAULT 'manual' CHECK (commit_kind IN ('manual', 'automatic')),
               is_checkpoint INTEGER NOT NULL DEFAULT 0 CHECK (is_checkpoint IN (0, 1)),
               created_ms INTEGER NOT NULL,
               logical_size INTEGER NOT NULL CHECK (logical_size >= 0),
               chunk_file_size INTEGER NOT NULL CHECK (chunk_file_size >= 0),
               sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
               chunk_count INTEGER NOT NULL CHECK (chunk_count >= 0),
               snapshot_path TEXT,
               delta_path TEXT,
               thumbnail BLOB,
               thumbnail_version INTEGER,
               verified_ms INTEGER,
               verify_error TEXT,
               CHECK (snapshot_path IS NOT NULL OR delta_path IS NOT NULL)
             );
             CREATE INDEX history_nodes_parent ON history_nodes(parent_id, created_ms, id);
             CREATE INDEX history_nodes_artwork_created ON history_nodes(artwork_id, created_ms, id);

             CREATE TABLE history_edges (
               child_history_id TEXT PRIMARY KEY REFERENCES history_nodes(id) ON DELETE CASCADE,
               parent_history_id TEXT NOT NULL REFERENCES history_nodes(id) ON DELETE CASCADE,
               delta_path TEXT NOT NULL,
               delta_size INTEGER NOT NULL CHECK (delta_size >= 0)
             );
             CREATE INDEX history_edges_parent ON history_edges(parent_history_id, child_history_id);

             CREATE TABLE final_artifacts (
               id TEXT PRIMARY KEY,
               branch_id TEXT NOT NULL UNIQUE REFERENCES branches(id) ON DELETE CASCADE,
               history_id TEXT NOT NULL REFERENCES history_nodes(id) ON DELETE RESTRICT,
               source_path TEXT NOT NULL,
               source_sha256 TEXT NOT NULL CHECK (length(source_sha256) = 64),
               media_type TEXT NOT NULL,
               byte_size INTEGER NOT NULL CHECK (byte_size >= 0),
               created_ms INTEGER NOT NULL
             );

             CREATE TABLE certification_configs (
               branch_id TEXT PRIMARY KEY REFERENCES branches(id) ON DELETE CASCADE,
               title TEXT NOT NULL DEFAULT '',
               creator TEXT NOT NULL DEFAULT '',
               rights_statement TEXT NOT NULL DEFAULT '',
               authentication_content TEXT NOT NULL DEFAULT '',
               trustmark_enabled INTEGER NOT NULL DEFAULT 1 CHECK (trustmark_enabled IN (0, 1)),
               certificate_path TEXT NOT NULL DEFAULT '',
               signing_algorithm TEXT NOT NULL DEFAULT 'es256',
               timestamp_url TEXT,
               jpeg_quality INTEGER NOT NULL DEFAULT 92 CHECK (jpeg_quality BETWEEN 1 AND 100),
               background_color TEXT NOT NULL DEFAULT '#FFFFFF',
               watermark_strength REAL NOT NULL DEFAULT 1.0,
               additional_regions_json TEXT NOT NULL DEFAULT '[]',
               updated_ms INTEGER NOT NULL
             );

             CREATE TABLE certification_records (
               id TEXT PRIMARY KEY,
               final_artifact_id TEXT NOT NULL REFERENCES final_artifacts(id) ON DELETE CASCADE,
               branch_id TEXT NOT NULL REFERENCES branches(id) ON DELETE CASCADE,
               history_id TEXT NOT NULL REFERENCES history_nodes(id) ON DELETE RESTRICT,
               watermark_id TEXT CHECK (watermark_id IS NULL OR length(watermark_id) = 40),
               trustmark_enabled INTEGER NOT NULL CHECK (trustmark_enabled IN (0, 1)),
               output_path TEXT NOT NULL,
               stored_path TEXT NOT NULL,
               output_sha256 TEXT NOT NULL CHECK (length(output_sha256) = 64),
               output_bytes INTEGER NOT NULL CHECK (output_bytes >= 0),
               title TEXT NOT NULL,
               creator TEXT NOT NULL,
               rights_statement TEXT NOT NULL,
               authentication_content TEXT NOT NULL,
               regions_json TEXT NOT NULL DEFAULT '[]',
               c2pa_manifest_label TEXT,
               c2pa_manifest_json TEXT,
               validation_state TEXT,
               created_ms INTEGER NOT NULL
             );
             CREATE INDEX certification_records_watermark
               ON certification_records(watermark_id, created_ms DESC);
             CREATE INDEX certification_records_branch
               ON certification_records(branch_id, created_ms DESC);

             CREATE TABLE pin_boards (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               artwork_id TEXT NOT NULL,
               name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 120),
               sort_order INTEGER NOT NULL CHECK (sort_order >= 0),
               now_step INTEGER NOT NULL DEFAULT 0 CHECK (now_step >= 0),
               max_step INTEGER NOT NULL DEFAULT 0 CHECK (max_step >= 0),
               revision TEXT NOT NULL CHECK (length(revision) = 64),
               deleted_at INTEGER,
               created_ms INTEGER NOT NULL,
               updated_ms INTEGER NOT NULL
             );
             CREATE INDEX pin_boards_artwork
               ON pin_boards(artwork_id, deleted_at, sort_order, id);
             CREATE INDEX pin_boards_trash ON pin_boards(deleted_at, id);

             CREATE TABLE pin_board_items (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               board_id INTEGER NOT NULL REFERENCES pin_boards(id) ON DELETE CASCADE,
               kind INTEGER NOT NULL CHECK (kind IN (0, 1, 2)),
               created_ms INTEGER NOT NULL
             );
             CREATE INDEX pin_board_items_board ON pin_board_items(board_id, id);

             CREATE TABLE pin_board_bitmaps (
               item_id INTEGER PRIMARY KEY REFERENCES pin_board_items(id) ON DELETE CASCADE,
               file_path TEXT NOT NULL,
               width INTEGER NOT NULL CHECK (width > 0),
               height INTEGER NOT NULL CHECK (height > 0)
             );

             CREATE TABLE pin_board_texts (
               item_id INTEGER PRIMARY KEY REFERENCES pin_board_items(id) ON DELETE CASCADE,
               text TEXT NOT NULL CHECK (length(text) BETWEEN 1 AND 5000),
               font_family TEXT NOT NULL CHECK (length(font_family) BETWEEN 1 AND 200),
               font_size REAL NOT NULL CHECK (font_size > 0 AND font_size <= 1000),
               color TEXT NOT NULL CHECK (length(color) = 7),
               align TEXT NOT NULL CHECK (align IN ('left', 'center', 'right')),
               bold INTEGER NOT NULL DEFAULT 0 CHECK (bold IN (0, 1)),
               italic INTEGER NOT NULL DEFAULT 0 CHECK (italic IN (0, 1)),
               underline INTEGER NOT NULL DEFAULT 0 CHECK (underline IN (0, 1)),
               measured_width REAL NOT NULL CHECK (measured_width > 0),
               measured_height REAL NOT NULL CHECK (measured_height > 0)
             );

             CREATE TABLE pin_board_strokes (
               item_id INTEGER PRIMARY KEY REFERENCES pin_board_items(id) ON DELETE CASCADE,
               tool INTEGER NOT NULL CHECK (tool BETWEEN 0 AND 4),
               color TEXT NOT NULL CHECK (length(color) = 7),
               stroke_width REAL NOT NULL CHECK (stroke_width > 0 AND stroke_width <= 1000),
               width REAL NOT NULL CHECK (width > 0),
               height REAL NOT NULL CHECK (height > 0),
               geometry BLOB NOT NULL CHECK (length(geometry) BETWEEN 8 AND 20488)
             );

             CREATE TABLE pin_board_history (
               board_id INTEGER NOT NULL REFERENCES pin_boards(id) ON DELETE CASCADE,
               item_id INTEGER NOT NULL REFERENCES pin_board_items(id) ON DELETE CASCADE,
               step INTEGER NOT NULL CHECK (step >= 0),
               deleted INTEGER NOT NULL CHECK (deleted IN (0, 1)),
               layer INTEGER NOT NULL CHECK (layer BETWEEN 0 AND 3),
               sort_order INTEGER NOT NULL CHECK (sort_order >= 0),
               transform_json TEXT NOT NULL,
               PRIMARY KEY (board_id, item_id, step)
             );

             CREATE TABLE pending_file_cleanup (
               id TEXT PRIMARY KEY,
               path_kind TEXT NOT NULL CHECK (path_kind IN ('repository_file', 'repository_directory')),
               path TEXT NOT NULL,
               expected_sha256 TEXT CHECK (expected_sha256 IS NULL OR length(expected_sha256) = 64),
               reason TEXT NOT NULL,
               created_ms INTEGER NOT NULL,
               last_attempt_ms INTEGER,
               last_error TEXT,
               UNIQUE (path_kind, path)
             );
             CREATE INDEX pending_file_cleanup_created
               ON pending_file_cleanup(created_ms, id);

             CREATE TABLE pending_projection (
               seq INTEGER PRIMARY KEY,
               artwork_id TEXT NOT NULL,
               change_kind TEXT NOT NULL CHECK (change_kind IN ('branch', 'certification')),
               change_key TEXT NOT NULL,
               payload TEXT NOT NULL,
               created_ms INTEGER NOT NULL
             );
             CREATE INDEX pending_projection_artwork
               ON pending_projection(artwork_id, seq);

             -- 投影 outbox 由作品库触发器写入：写业务数据的事务同时也是写待投影行的事务，
             -- 不存在「业务成功但没记待投影」。同一键只保留最新一条，重放按序号顺序执行，
             -- 应用层用幂等 upsert / delete 收敛根库投影。
             CREATE TRIGGER branches_projection_insert
             AFTER INSERT ON branches
             BEGIN
               DELETE FROM pending_projection
                WHERE change_kind = 'branch' AND change_key = NEW.id;
               INSERT INTO pending_projection
                 (artwork_id, change_kind, change_key, payload, created_ms)
               VALUES (NEW.artwork_id, 'branch', NEW.id, 'upsert',
                       CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER));
             END;

             CREATE TRIGGER branches_projection_update
             AFTER UPDATE ON branches
             BEGIN
               DELETE FROM pending_projection
                WHERE change_kind = 'branch' AND change_key = NEW.id;
               INSERT INTO pending_projection
                 (artwork_id, change_kind, change_key, payload, created_ms)
               VALUES (NEW.artwork_id, 'branch', NEW.id, 'upsert',
                       CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER));
             END;

             CREATE TRIGGER branches_projection_delete
             AFTER DELETE ON branches
             BEGIN
               DELETE FROM pending_projection
                WHERE change_kind = 'branch' AND change_key = OLD.id;
               INSERT INTO pending_projection
                 (artwork_id, change_kind, change_key, payload, created_ms)
               VALUES (OLD.artwork_id, 'branch', OLD.id, 'delete',
                       CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER));
             END;

             CREATE TRIGGER final_artifacts_projection_insert
             AFTER INSERT ON final_artifacts
             BEGIN
               DELETE FROM pending_projection
                WHERE change_kind = 'branch' AND change_key = NEW.branch_id;
               INSERT INTO pending_projection
                 (artwork_id, change_kind, change_key, payload, created_ms)
               SELECT artwork_id, 'branch', NEW.branch_id, 'upsert',
                      CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)
                 FROM branches WHERE id = NEW.branch_id;
             END;

             CREATE TRIGGER final_artifacts_projection_delete
             AFTER DELETE ON final_artifacts
             BEGIN
               DELETE FROM pending_projection
                WHERE change_kind = 'branch' AND change_key = OLD.branch_id;
               INSERT INTO pending_projection
                 (artwork_id, change_kind, change_key, payload, created_ms)
               SELECT artwork_id, 'branch', OLD.branch_id, 'upsert',
                      CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)
                 FROM branches WHERE id = OLD.branch_id;
             END;

             CREATE TRIGGER certification_projection_insert
             AFTER INSERT ON certification_records
             BEGIN
               DELETE FROM pending_projection
                WHERE change_kind = 'certification' AND change_key = NEW.id;
               INSERT INTO pending_projection
                 (artwork_id, change_kind, change_key, payload, created_ms)
               SELECT artwork_id, 'certification', NEW.id, 'upsert',
                      CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)
                 FROM branches WHERE id = NEW.branch_id;
             END;

             CREATE TRIGGER certification_projection_update
             AFTER UPDATE ON certification_records
             BEGIN
               DELETE FROM pending_projection
                WHERE change_kind = 'certification' AND change_key = NEW.id;
               INSERT INTO pending_projection
                 (artwork_id, change_kind, change_key, payload, created_ms)
               SELECT artwork_id, 'certification', NEW.id, 'upsert',
                      CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)
                 FROM branches WHERE id = NEW.branch_id;
             END;

             CREATE TRIGGER certification_projection_delete
             AFTER DELETE ON certification_records
             BEGIN
               DELETE FROM pending_projection
                WHERE change_kind = 'certification' AND change_key = OLD.id;
               INSERT INTO pending_projection
                 (artwork_id, change_kind, change_key, payload, created_ms)
               SELECT artwork_id, 'certification', OLD.id, 'delete',
                      CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)
                 FROM branches WHERE id = OLD.branch_id;
             END;

             CREATE INDEX history_nodes_snapshot_path
               ON history_nodes(snapshot_path) WHERE snapshot_path IS NOT NULL;
             CREATE INDEX history_nodes_delta_path
               ON history_nodes(delta_path) WHERE delta_path IS NOT NULL;
             CREATE INDEX certification_records_stored_path
               ON certification_records(stored_path);
             CREATE INDEX certification_records_output_path
               ON certification_records(output_path);

             CREATE TRIGGER branch_head_matches_artwork
             BEFORE INSERT ON branches
             WHEN NEW.head_history_id IS NOT NULL AND NOT EXISTS (
               SELECT 1 FROM history_nodes
               WHERE id = NEW.head_history_id AND artwork_id = NEW.artwork_id
             )
             BEGIN
               SELECT RAISE(ABORT, 'branch head belongs to another artwork');
             END;

             CREATE TRIGGER branch_head_update_matches_artwork
             BEFORE UPDATE OF head_history_id ON branches
             WHEN NEW.head_history_id IS NOT NULL AND NOT EXISTS (
               SELECT 1 FROM history_nodes
               WHERE id = NEW.head_history_id AND artwork_id = NEW.artwork_id
             )
             BEGIN
               SELECT RAISE(ABORT, 'branch head belongs to another artwork');
             END;

             CREATE TRIGGER fork_origin_matches_artwork
             BEFORE INSERT ON branches
             WHEN NEW.created_from_history_id IS NOT NULL AND NOT EXISTS (
               SELECT 1 FROM history_nodes
               WHERE id = NEW.created_from_history_id AND artwork_id = NEW.artwork_id
             )
             BEGIN
               SELECT RAISE(ABORT, 'fork origin belongs to another artwork');
             END;

             CREATE TRIGGER fork_origin_update_matches_artwork
             BEFORE UPDATE OF created_from_history_id ON branches
             WHEN NEW.created_from_history_id IS NOT NULL AND NOT EXISTS (
               SELECT 1 FROM history_nodes
               WHERE id = NEW.created_from_history_id AND artwork_id = NEW.artwork_id
             )
             BEGIN
               SELECT RAISE(ABORT, 'fork origin belongs to another artwork');
             END;";

/// 在暂存区或新仓库里建出 v7 根库结构。
pub(in crate::library) fn create_root(connection: &Connection) -> Result<(), AppError> {
    connection
        .execute_batch(&format!("BEGIN IMMEDIATE; {ROOT_TABLES_SQL} COMMIT;"))
        .map_err(|error| {
            AppError::io(keys::errors::library::schema::v7::CREATE_ROOT).with_param("error", error)
        })
}

/// 建出一个空白 v7 作品库并写入 `artwork_meta` 身份。
///
/// 身份值与建表脚本同属一个批量事务；值已按 UUID 校验，不可能带引号，因此直接拼进脚本，
/// 不必为一条 INSERT 拆出事务边界。
pub(in crate::library) fn create_artwork(
    connection: &Connection,
    artwork_id: &str,
) -> Result<(), AppError> {
    validate_uuid(artwork_id, keys::common::label::ARTWORK_ID)?;
    connection
        .execute_batch(&format!(
            "BEGIN IMMEDIATE;
             {ARTWORK_TABLES_SQL}
             INSERT INTO artwork_meta (key, value) VALUES ('artwork_id', '{artwork_id}');
             COMMIT;"
        ))
        .map_err(|error| {
            AppError::io(keys::errors::library::schema::v7::CREATE_ARTWORK)
                .with_param("error", error)
        })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use rusqlite::Connection;

    use super::*;

    const ARTWORK_ID: &str = "6f1c1e2a-5b6d-4c3e-9a10-2f7d8e4b0c11";

    fn table_names(connection: &Connection) -> BTreeSet<String> {
        let mut statement = connection
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap();
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|row| row.unwrap())
            .collect()
    }

    fn declared_tables(db: DbKind) -> BTreeSet<String> {
        TABLE_OWNERSHIP
            .iter()
            .filter(|entry| entry.db == db)
            .map(|entry| entry.name.to_owned())
            .collect()
    }

    fn columns(connection: &Connection, table: &str) -> BTreeSet<String> {
        let mut statement = connection
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        statement
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(|row| row.unwrap())
            .collect()
    }

    #[test]
    fn root_database_tables_match_the_ownership_manifest() {
        let connection = Connection::open_in_memory().unwrap();
        create_root(&connection).unwrap();
        assert_eq!(table_names(&connection), declared_tables(DbKind::Root));
    }

    #[test]
    fn artwork_database_tables_match_the_ownership_manifest() {
        let connection = Connection::open_in_memory().unwrap();
        create_artwork(&connection, ARTWORK_ID).unwrap();
        assert_eq!(table_names(&connection), declared_tables(DbKind::Artwork));
    }

    #[test]
    fn root_artworks_carry_a_migration_failure_marker() {
        let connection = Connection::open_in_memory().unwrap();
        create_root(&connection).unwrap();
        assert!(columns(&connection, "artworks").contains("migration_failed_reason"));
    }

    /// 外置作品在批 10–12 接线，但列必须在 v7 就位：v7 DDL 随首个 v7 版本冻结，
    /// 事后补列只能走 v8 迁移。
    #[test]
    fn root_artworks_reserve_the_external_storage_root() {
        let connection = Connection::open_in_memory().unwrap();
        create_root(&connection).unwrap();
        assert!(columns(&connection, "artworks").contains("storage_root"));
        connection
            .execute(
                "INSERT INTO library_nodes (id, parent_id, kind, title, position, created_ms, updated_ms)
                 VALUES ('n1', NULL, 'artwork', 'A', 0, 0, 0)",
                [],
            )
            .unwrap();
        // 空串不是合法位置：库内统一用 NULL 表示。
        let inserted = connection.execute(
            "INSERT INTO artworks (id, created_ms, updated_ms, storage_root)
             VALUES ('n1', 0, 0, '')",
            [],
        );
        assert!(inserted.is_err());
    }

    /// 库外目录的删除只能由根队列表达：`repository_directory` 会被按仓库根解析，
    /// `external_file` 又是「用户导出物」的语义。取值必须在 v7 就放开，否则外置作品
    /// 落地时要重建表；作品库队列继续拒绝一切库外取值。
    #[test]
    fn pending_cleanup_reserves_the_external_directory_kind() {
        let root = Connection::open_in_memory().unwrap();
        create_root(&root).unwrap();
        let inserted = root.execute(
            "INSERT INTO pending_file_cleanup (id, path_kind, path, reason, created_ms)
             VALUES ('c1', 'external_directory', 'E:/external/artwork', 'permanent_artwork_deletion', 0)",
            [],
        );
        assert!(inserted.is_ok());

        let artwork = Connection::open_in_memory().unwrap();
        create_artwork(&artwork, ARTWORK_ID).unwrap();
        for kind in ["external_file", "external_directory"] {
            let rejected = artwork.execute(
                "INSERT INTO pending_file_cleanup (id, path_kind, path, reason, created_ms)
                 VALUES (?1, ?2, 'E:/external/artwork', 'test', 0)",
                rusqlite::params![kind, kind],
            );
            assert!(rejected.is_err(), "作品库队列不接受 {kind}");
        }
    }

    /// v6 的每一列在 v7 都要有归属。
    ///
    /// 拆库会按显式列清单搬运数据，漏掉一列就是静默丢字段；这个测试把「有没有归属」
    /// 变成结构断言，不依赖某条迁移用例恰好覆盖到那一列。表改名（`pin_board_images`
    /// → `pin_board_bitmaps`）在 v6 侧就已经完成，因此这里按同名表比对。
    #[test]
    fn v7_carries_every_v6_column() {
        let v6 = Connection::open_in_memory().unwrap();
        super::super::create(&v6).unwrap();
        let v7_root = Connection::open_in_memory().unwrap();
        create_root(&v7_root).unwrap();
        let v7_artwork = Connection::open_in_memory().unwrap();
        create_artwork(&v7_artwork, ARTWORK_ID).unwrap();
        let artwork_tables = table_names(&v7_artwork);
        let root_tables = table_names(&v7_root);

        let mut missing = Vec::new();
        for table in table_names(&v6) {
            let v6_columns = columns(&v6, &table);
            let target = if artwork_tables.contains(&table) {
                (&v7_artwork, "artwork")
            } else if root_tables.contains(&table) {
                (&v7_root, "root")
            } else {
                missing.push(format!("缺少表 {table}（v6 列：{v6_columns:?}）"));
                continue;
            };
            let absent = v6_columns
                .difference(&columns(target.0, &table))
                .cloned()
                .collect::<Vec<_>>();
            if !absent.is_empty() {
                missing.push(format!("{table} [{}] 缺少列 {absent:?}", target.1));
            }
        }
        assert!(missing.is_empty(), "{missing:#?}");
    }

    #[test]
    fn artwork_database_records_identity_and_version() {
        let connection = Connection::open_in_memory().unwrap();
        create_artwork(&connection, ARTWORK_ID).unwrap();
        let stored_id: String = connection
            .query_row(
                "SELECT value FROM artwork_meta WHERE key = 'artwork_id'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored_id, ARTWORK_ID);
        let stored_version: i64 = connection
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM artwork_meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored_version, V7_SCHEMA_VERSION);
    }

    /// 运行期靠 `storage::SPLIT_SCHEMA_VERSION` 决定是否走多库路径。它不导入 schema
    /// （避免存储层依赖领域建表模块），因此这里断言两者相等。
    #[test]
    fn runtime_split_version_matches_the_ddl() {
        assert_eq!(crate::storage::SPLIT_SCHEMA_VERSION, V7_SCHEMA_VERSION);
    }

    #[test]
    fn artwork_text_table_carries_the_style_columns() {
        let connection = Connection::open_in_memory().unwrap();
        create_artwork(&connection, ARTWORK_ID).unwrap();
        let mut statement = connection
            .prepare("PRAGMA table_info(pin_board_texts)")
            .unwrap();
        let columns: BTreeSet<String> = statement
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        for column in ["bold", "italic", "underline"] {
            assert!(columns.contains(column), "缺少文字样式列 {column}");
        }
    }

    #[test]
    fn artwork_creation_rejects_invalid_artwork_id() {
        let connection = Connection::open_in_memory().unwrap();
        assert!(create_artwork(&connection, "not-a-uuid").is_err());
    }

    #[test]
    fn ownership_manifest_has_no_duplicate_database_table_pairs() {
        let mut seen = std::collections::HashSet::new();
        for entry in TABLE_OWNERSHIP {
            assert!(
                seen.insert((entry.db, entry.name)),
                "表归属重复登记：{:?} {}",
                entry.db,
                entry.name
            );
        }
    }
}
