//! 文件与卷能力：原子替换（带备份）与可用空间。
//!
//! 仓库升级的提交点只有「根库替换」一处，必须借用平台的原子替换语义；同时升级
//! 开始前要判断目标卷是否放得下新库、工作副本与旧根库备份。两者都是平台差异，
//! 业务代码只调用这里。

use crate::error::{keys, AppError};
use std::path::Path;

/// 用 `replacement` 原子替换 `target`，并把原来的 `target` 移到 `backup`。
///
/// 语义：
/// - 成功时 `target` 是 `replacement` 的内容，`replacement` 已不存在，`backup` 是
///   原来的 `target`；
/// - 失败时 `target` 保持原样（Windows 的 `ReplaceFileW` 保证这一点）；
/// - `target` 与 `replacement` 必须已存在，调用方负责先 checkpoint 并关闭数据库；
/// - 三个路径必须在同一个卷上；仓库升级的暂存目录位于仓库内，天然满足。
///
/// 非 Windows 平台没有等价的「替换并保留旧文件」系统调用：先重命名旧文件、再
/// 重命名新文件，第二步失败时把旧文件放回。这会有一段短暂窗口，因此非 Windows
/// 上不是严格原子；产品发布目标只有 Windows，文档按能力差异披露。
pub(crate) fn replace_file_with_backup(
    target: &Path,
    replacement: &Path,
    backup: &Path,
) -> Result<(), AppError> {
    #[cfg(target_os = "windows")]
    {
        replace_file_with_backup_windows(target, replacement, backup)
    }
    #[cfg(not(target_os = "windows"))]
    {
        replace_file_with_backup_fallback(target, replacement, backup)
    }
}

#[cfg(target_os = "windows")]
fn replace_file_with_backup_windows(
    target: &Path,
    replacement: &Path,
    backup: &Path,
) -> Result<(), AppError> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    // 上一次提交失败可能已经留下同名备份；它只是旧根库的副本，删掉后再替换。
    if let Err(error) = std::fs::remove_file(backup) {
        if error.kind() != std::io::ErrorKind::NotFound {
            return Err(
                AppError::internal(keys::errors::platform::file::WIDE).with_param("error", error)
            );
        }
    }

    let target = wide(target);
    let replacement = wide(replacement);
    let backup = wide(backup);
    // SAFETY: 三个宽字符串都以 NUL 结尾且在本调用期间保持存活；exclude / preserve
    // 参数按 API 约定传空。
    let succeeded = unsafe {
        ReplaceFileW(
            target.as_ptr(),
            replacement.as_ptr(),
            backup.as_ptr(),
            0,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if succeeded == 0 {
        return Err(AppError::internal(
            keys::errors::platform::file::wide::REPLACE_REPOSITORY_DATABASE_FAILED,
        )
        .with_param("error", std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn replace_file_with_backup_fallback(
    target: &Path,
    replacement: &Path,
    backup: &Path,
) -> Result<(), AppError> {
    if let Err(error) = std::fs::remove_file(backup) {
        if error.kind() != std::io::ErrorKind::NotFound {
            return Err(
                AppError::internal(keys::errors::platform::file::WIDE).with_param("error", error)
            );
        }
    }
    std::fs::rename(target, backup).map_err(|error| {
        AppError::internal(keys::errors::platform::file::REPLACE_FILE_WITH_BACKUP_FALLBACK)
            .with_param("error", error)
    })?;
    if let Err(error) = std::fs::rename(replacement, target) {
        // 尽量把旧文件放回原位；即使放回失败，错误里也要说清两个事实。
        let restore = std::fs::rename(backup, target);
        return Err(match restore {
            Ok(()) => AppError::internal(
                keys::errors::platform::file::wide::REPLACE_REPOSITORY_DATABASE_FAILED,
            )
            .with_param("error", error),
            Err(restore_error) => AppError::internal(
                keys::errors::platform::file::wide::REPLACE_REPOSITORY_DATABASE_RESTORE_FAILED,
            )
            .with_param("error", error)
            .with_param("path", backup.display())
            .with_param("restoreError", restore_error),
        });
    }
    Ok(())
}

/// 目标路径所在卷对当前用户可用的字节数；无能力平台返回 `None`。
///
/// 只用于升级前的磁盘预检。`None` 表示「无法判断」，调用方跳过强制检查并留下
/// 告警，而不是伪造一个数字。
#[cfg(target_os = "windows")]
pub(crate) fn available_bytes(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut available: u64 = 0;
    let mut total: u64 = 0;
    let mut total_free: u64 = 0;
    // SAFETY: 三个输出指针指向本栈帧内有效的 u64；目录路径以 NUL 结尾。
    let succeeded =
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut available, &mut total, &mut total_free) };
    (succeeded != 0).then_some(available)
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn available_bytes(_path: &Path) -> Option<u64> {
    None
}
