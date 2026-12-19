//! 位图条目的文件出口：导出 PNG、剪贴板 PNG 与纹理读取。
//!
//! 三者都先经 `canonical_item_dds` 校验规范文件名与仓库边界；只有位图有条目文件，
//! 文字与笔迹在这里明确返回「没有 DDS / 没有位图」。

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use super::super::dds;
use super::paths::canonical_item_dds;
use super::view::open_board_context;
use super::ITEM_KIND_BITMAP;
use crate::error::{keys, AppError};
use crate::i18n::UiText;
use crate::storage;

/// 导出文件名：`<item-id>.png`，同目录已存在同名文件时追加 `-2`、`-3`…，绝不覆盖
/// 用户已有文件。
fn unique_export_path(directory: &Path, item_id: i64) -> PathBuf {
    let base = format!("{item_id}");
    let first = directory.join(format!("{base}.png"));
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|suffix| directory.join(format!("{base}-{suffix}.png")))
        .find(|path| !path.exists())
        .unwrap_or(first)
}

/// 把一张导出图写到目标目录：临时文件写入 → `sync_all` → 以不覆盖方式发布。
///
/// 写出的字节由调用方提供（位图解码后重编码），目录权限、命名冲突与崩溃残留的语义
/// 因此只有一处；整画布导出走 `canvas_export.rs` 的流式写盘，两者同一口径。
fn publish_export_png(
    directory: &Path,
    item_id: i64,
    label: impl Into<UiText>,
    write: impl FnOnce(&mut std::fs::File) -> Result<(), AppError>,
) -> Result<PathBuf, AppError> {
    let label = label.into();
    let target = unique_export_path(directory, item_id);
    let mut temporary = tempfile::NamedTempFile::new_in(directory).map_err(|error| {
        AppError::io(
            keys::errors::pin_board::canvas_export::prepare_export::CREATE_EXPORT_TEMP_FAILED,
        )
        .with_param("error", error)
    })?;
    write(temporary.as_file_mut())?;
    temporary.as_file().sync_all().map_err(|error| {
        AppError::internal(keys::errors::pin_board::repository::bitmap_io::PUBLISH_EXPORT_PNG)
            .with_text_param("label", &label)
            .with_param("error", error)
    })?;
    temporary.persist(&target).map_err(|error| {
        AppError::internal(
            keys::errors::pin_board::repository::bitmap_io::publish_export_png::SAVE_EXPORTED_FILE_FAILED,
        )
        .with_text_param("label", &label)
        .with_param("error", error.error)
    })?;
    Ok(target)
}

fn item_kind_and_file(
    connection: &Connection,
    board_id: i64,
    item_id: i64,
) -> Result<(i64, Option<String>), AppError> {
    connection
        .query_row(
            "SELECT i.kind, b.file_path
               FROM pin_board_items i
               LEFT JOIN pin_board_bitmaps b ON b.item_id = i.id
              WHERE i.id = ?1 AND i.board_id = ?2",
            params![item_id, board_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(storage::database_error)?
        .ok_or_else(|| {
            AppError::not_found(keys::errors::pin_board::repository::bitmap_io::ITEM_KIND_AND_FILE)
                .with_param("itemId", item_id)
        })
}

/// 导出选中位图为 PNG 到外部目录，返回成功数量。只接受位图：文字与笔迹没有单条
/// 导出入口（它们的呈现由整画布导出覆盖），传入非位图 id 会被拒绝。
pub(crate) fn export_images(
    connection: &Connection,
    root: &Path,
    board_id: i64,
    item_ids: &[i64],
    output_directory: &str,
    mut on_progress: impl FnMut(usize, usize),
    should_cancel: impl Fn() -> bool,
) -> Result<usize, AppError> {
    if item_ids.is_empty() {
        return Err(AppError::internal(
            keys::errors::pin_board::repository::bitmap_io::EXPORT_IMAGES,
        ));
    }
    let directory = PathBuf::from(output_directory);
    if !directory.is_dir() {
        return Err(AppError::invalid_input(
            keys::errors::pin_board::canvas_export::prepare_export::EXPORT_LOCATION_NOT_FOLDER,
        ));
    }
    // 与导入同一道仓库边界校验：导出不得写进仓库目录（那会让画板 DDS 与用户导出
    // 文件混在同一棵树上，也会绕过受控路径规则）。授权属于命令层的文件系统 scope。
    storage::ensure_outside_repository(root, &directory, keys::common::label::EXPORT_DIRECTORY)?;
    let context = open_board_context(connection, root, board_id)?;
    let total = item_ids.len();
    on_progress(0, total);
    let mut exported = 0usize;
    for (index, item_id) in item_ids.iter().enumerate() {
        // 取消在条目边界生效：已经写出的 PNG 都是完整文件，保留即可（用户拿到的是一
        // 部分导出），错误文案交给前端改写成「已取消导出」。
        if should_cancel() {
            return Err(AppError::cancelled(
                keys::errors::pin_board::transfer::CANCELLED,
            ));
        }
        let (kind, file_path) = item_kind_and_file(connection, board_id, *item_id)?;
        if kind != ITEM_KIND_BITMAP {
            on_progress(index + 1, total);
            continue;
        }
        let Some(file_path) = file_path else {
            on_progress(index + 1, total);
            continue;
        };
        // 记录被改坏、文件缺失都只跳过这一条：导出是逐条的，不该被一条坏记录打断。
        let canonical = canonical_item_dds(
            &context.artwork_root,
            &context.directory,
            *item_id,
            &file_path,
            keys::common::label::DDS_IMAGE,
        );
        let source = match canonical {
            Ok(path) if path.is_file() => path,
            _ => {
                on_progress(index + 1, total);
                continue;
            }
        };
        let bytes = dds::read_limited(&source, dds::MAX_DDS_BYTES, keys::common::label::DDS_IMAGE)?;
        let (width, height) = dds::dds_dimensions(&bytes)?;
        if (width as u64) * (height as u64) > dds::MAX_IMAGE_PIXELS {
            return Err(AppError::internal(
                keys::errors::pin_board::repository::bitmap_io::export_images::IMAGE_PIXEL_LIMIT_EXCEEDED,
            )
            .with_param("itemId", item_id));
        }
        let dds_file =
            image_dds::ddsfile::Dds::read(std::io::Cursor::new(&bytes)).map_err(|error| {
                AppError::io(keys::errors::pin_board::repository::bitmap_io::export_images::READ_IMAGE_FAILED)
                    .with_param("itemId", item_id)
                    .with_param("error", error)
            })?;
        let rgba = image_dds::image_from_dds(&dds_file, 0).map_err(|error| {
            AppError::internal(
                keys::errors::pin_board::repository::bitmap_io::export_images::DECODE_IMAGE_FAILED,
            )
            .with_param("itemId", item_id)
            .with_param("error", error)
        })?;
        publish_export_png(&directory, *item_id, keys::common::label::IMAGE, |file| {
            image::DynamicImage::ImageRgba8(rgba)
                .write_to(file, image::ImageFormat::Png)
                .map_err(|error| {
                    AppError::internal(
                        keys::errors::pin_board::repository::bitmap_io::export_images::WRITE_IMAGE_FAILED,
                    )
                    .with_param("itemId", item_id)
                    .with_param("error", error)
                })
        })?;
        exported += 1;
        on_progress(index + 1, total);
    }
    Ok(exported)
}

/// 读取图片 PNG（复制到系统剪贴板用）。
pub(crate) fn read_image_png(
    connection: &Connection,
    root: &Path,
    board_id: i64,
    item_id: i64,
) -> Result<Vec<u8>, AppError> {
    let context = open_board_context(connection, root, board_id)?;
    let (kind, file_path) = item_kind_and_file(connection, board_id, item_id)?;
    if kind != ITEM_KIND_BITMAP {
        return Err(AppError::internal(
            keys::errors::pin_board::repository::bitmap_io::READ_IMAGE_PNG,
        ));
    }
    let file_path = file_path.ok_or_else(|| {
        AppError::internal(keys::errors::pin_board::repository::bitmap_io::read_image_png::IMAGE_ITEM_MISSING_FILE_RECORD)
    })?;
    let source = canonical_item_dds(
        &context.artwork_root,
        &context.directory,
        item_id,
        &file_path,
        keys::common::label::DDS_IMAGE,
    )?;
    let bytes = dds::read_limited(&source, dds::MAX_DDS_BYTES, keys::common::label::DDS_IMAGE)?;
    let (width, height) = dds::dds_dimensions(&bytes)?;
    if (width as u64) * (height as u64) > dds::MAX_IMAGE_PIXELS {
        return Err(AppError::internal(
            keys::errors::pin_board::repository::bitmap_io::read_image_png::IMAGE_PIXEL_COUNT_EXCEEDS_CLIPBOARD_LIMIT,
        ));
    }
    let dds_file =
        image_dds::ddsfile::Dds::read(std::io::Cursor::new(&bytes)).map_err(|error| {
            AppError::io(
                keys::errors::pin_board::repository::bitmap_io::read_image_png::READ_DDS_FAILED,
            )
            .with_param("error", error)
        })?;
    let rgba = image_dds::image_from_dds(&dds_file, 0).map_err(|error| {
        AppError::internal(
            keys::errors::pin_board::repository::bitmap_io::read_image_png::DECODE_DDS_FAILED,
        )
        .with_param("error", error)
    })?;
    let mut output = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut output, image::ImageFormat::Png)
        .map_err(|error| {
            AppError::internal(
                keys::errors::pin_board::repository::bitmap_io::read_image_png::ENCODE_CLIPBOARD_PNG_FAILED,
            )
            .with_param("error", error)
        })?;
    Ok(output.into_inner())
}

/// 读取纹理负载：超过请求长边的 DDS 在原生端解码为 RGBA 预览，
/// 同尺寸重复请求命中 LRU 结果缓存。
pub(crate) fn read_texture(
    connection: &Connection,
    root: &Path,
    artwork_id: &str,
    board_id: i64,
    item_id: i64,
    max_dimension: u32,
    cache_budget_bytes: u64,
) -> Result<Vec<u8>, AppError> {
    let context = open_board_context(connection, root, board_id)?;
    let (kind, file_path) = item_kind_and_file(connection, board_id, item_id)?;
    if kind != ITEM_KIND_BITMAP {
        return Err(AppError::internal(
            keys::errors::pin_board::repository::bitmap_io::READ_TEXTURE,
        ));
    }
    let file_path = file_path.ok_or_else(|| {
        AppError::internal(keys::errors::pin_board::repository::bitmap_io::read_image_png::IMAGE_ITEM_MISSING_FILE_RECORD)
    })?;
    let canonical = canonical_item_dds(
        &context.artwork_root,
        &context.directory,
        item_id,
        &file_path,
        keys::common::label::DDS_IMAGE,
    )?;
    let max_dimension = max_dimension.clamp(dds::MIN_TEXTURE_DIMENSION, dds::MAX_TEXTURE_DIMENSION);
    let key = dds::TextureCacheKey::new(root, artwork_id, board_id, item_id, max_dimension);
    if let Some(cached) = dds::texture_cache_get(&key) {
        return Ok(cached);
    }
    let bytes = dds::read_limited(
        &canonical,
        dds::MAX_DDS_BYTES,
        keys::common::label::DDS_IMAGE,
    )?;
    let (width, height) = dds::dds_dimensions(&bytes)?;
    dds::validate_dds_payload(&bytes, width, height)?;
    let payload = if width > max_dimension || height > max_dimension {
        dds::downscale_bc7(&bytes, width, height, max_dimension)?
    } else {
        let end = dds::dds_payload_end(width, height)?;
        bytes[..end].to_vec()
    };
    dds::texture_cache_store(key, payload.clone(), cache_budget_bytes);
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    use crate::pin_board::repository::boards::create_board;
    use crate::pin_board::repository::fixtures::{
        board_revision, create_test_artwork, test_repository, SplitRepository,
    };
    use crate::platform::path::display_path;

    #[test]
    fn cancelling_an_export_stops_before_the_first_item() {
        let (directory, connection) = test_repository();
        let root = directory.path().join("repository");
        let artwork_id = create_test_artwork(&connection);
        let mut connection = connection;
        let board = create_board(&mut connection, &root, &artwork_id, "板").unwrap();
        let output = directory.path().join("out");
        fs::create_dir(&output).unwrap();

        let error = export_images(
            &connection,
            &root,
            board.board_id,
            &[1],
            &display_path(&output),
            |_, _| {},
            || true,
        )
        .unwrap_err();
        assert_eq!(error.code(), crate::error::ErrorCode::Cancelled);
        assert!(
            fs::read_dir(&output).unwrap().next().is_none(),
            "取消的导出不得写出任何文件"
        );
    }

    #[test]
    fn texture_cache_isolated_between_artworks_with_matching_item_ids() {
        let repository = SplitRepository::new("纹理缓存隔离");
        let second_artwork = crate::library::create_artwork(
            &repository.root,
            None,
            "第二个作品",
            "主分支",
            Path::new(""),
            false,
        )
        .unwrap()
        .artwork_id;
        let first_artwork = repository.artwork_id.clone();
        let mut first_connection = repository.connection();
        let mut second_connection = storage::ArtworkHandle::new(&repository.root, &second_artwork)
            .unwrap()
            .open()
            .unwrap();
        let first_board = create_board(
            &mut first_connection,
            &repository.root,
            &first_artwork,
            "同编号画板",
        )
        .unwrap();
        let second_board = create_board(
            &mut second_connection,
            &repository.root,
            &second_artwork,
            "同编号画板",
        )
        .unwrap();
        assert_eq!(first_board.board_id, second_board.board_id);
        let first_revision = board_revision(&first_connection, first_board.board_id);
        let second_revision = board_revision(&second_connection, second_board.board_id);

        let mut red = image::RgbaImage::new(4, 4);
        for pixel in red.pixels_mut() {
            *pixel = image::Rgba([255, 0, 0, 255]);
        }
        let mut blue = image::RgbaImage::new(4, 4);
        for pixel in blue.pixels_mut() {
            *pixel = image::Rgba([0, 0, 255, 255]);
        }
        let png_bytes = |image: image::RgbaImage| {
            let mut output = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(image)
                .write_to(&mut output, image::ImageFormat::Png)
                .unwrap();
            output.into_inner()
        };
        let (_, first_item_ids) = super::super::create::import_clipboard_image(
            &mut first_connection,
            &repository.root,
            first_board.board_id,
            &png_bytes(red),
            0.0,
            0.0,
            &first_revision,
        )
        .unwrap();
        let (_, second_item_ids) = super::super::create::import_clipboard_image(
            &mut second_connection,
            &repository.root,
            second_board.board_id,
            &png_bytes(blue),
            0.0,
            0.0,
            &second_revision,
        )
        .unwrap();
        assert_eq!(first_item_ids, second_item_ids);

        let first_texture = read_texture(
            &first_connection,
            &repository.root,
            &first_artwork,
            first_board.board_id,
            first_item_ids[0],
            256,
            1024,
        )
        .unwrap();
        let second_texture = read_texture(
            &second_connection,
            &repository.root,
            &second_artwork,
            second_board.board_id,
            second_item_ids[0],
            256,
            1024,
        )
        .unwrap();
        assert_ne!(first_texture, second_texture);
    }
}
