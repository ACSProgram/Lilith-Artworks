//! 测试专用的平台探针：给业务模块的单元测试提供「造出平台专属场景」的最小手段。
//!
//! 只在测试目标里编译（`#[cfg(test)]` 门控），产品代码不使用它。放在 `platform/`
//! 内是因为它必然要写 `cfg(unix)` / `cfg(windows)`，而平台分支的唯一入口就是这里
//! （`docs/guides/platform.md` 规则 1）。
//!
//! 造不出场景的平台返回 `ErrorKind::Unsupported`，由调用方跳过对应用例——与
//! 「能力缺失必须显式」的口径一致；不用静默假成功代替，也不让业务文件里长出
//! 平台分支。

use std::{fs::File, io, path::Path};

fn unsupported(feature: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("{feature} is unavailable on this platform"),
    )
}

/// 造一个指向文件 `target` 的符号链接 `link`。
///
/// Windows 创建符号链接需要开发者模式或管理员权限，普通测试进程拿不到，因此该
/// 平台显式返回 `Unsupported`。
pub(crate) fn symlink_to_file(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(not(unix))]
    {
        let _ = (target, link);
        Err(unsupported("file symlinks"))
    }
}

/// 以独占共享模式打开 `path`，让同一路径上的删除以共享冲突失败。
///
/// Unix 允许删除仍被打开的文件，造不出同样的失败，因此显式返回 `Unsupported`。
pub(crate) fn open_blocking_deletion(path: &Path) -> io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;

        // FILE_SHARE_NONE：不共享读、写、删除，删除该路径必然失败。
        const FILE_SHARE_NONE: u32 = 0;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_NONE)
            .open(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(unsupported("exclusive open"))
    }
}

/// 造一个指向目录 `target` 的 junction（`mklink /J`）。
///
/// junction 不要求管理员权限（区别于符号链接），但只有 Windows 有；其它平台显式
/// 返回 `Unsupported`，调用方跳过对应用例。
pub(crate) fn junction_to_directory(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        // `mklink` 是 cmd 的内建命令，只能经 `cmd /C` 调用。路径自己加引号，
        // 避免带空格的临时目录被拆成多个参数。
        let mut command = std::process::Command::new("cmd");
        command.arg("/C").raw_arg(format!(
            "mklink /J \"{}\" \"{}\"",
            link.display(),
            target.display()
        ));
        let output = command.output()?;
        if output.status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "mklink /J 失败：{}",
                command_failure_text(&output)
            )))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (target, link);
        Err(unsupported("directory junctions"))
    }
}

/// 拒绝当前进程访问 `directory` 的 ACL 守卫；`Drop` 时撤销这条 deny ACE。
///
/// 用来造“文件夹在、但读不到”的场景：列目录会以 `PermissionDenied` 失败。ACL 只有
/// Windows 有，其它平台显式返回 `Unsupported`。deny 落在当前账户 SID 上——受限令牌
/// 里没有 `Everyone`；守卫始终撤销，临时目录不会因为权限被拒而删不掉。注意受限令牌
/// （沙箱、AppContainer）下 Windows 仍允许“读属性”，`symlink_metadata` 未必失败，
/// 调用方要自己判断场景是否成立。
#[allow(dead_code)] // 非 Windows 上不会构造，字段只在 Windows 目标里存在。
pub(crate) struct DirectoryAclGuard {
    #[cfg(windows)]
    directory: std::path::PathBuf,
}

impl Drop for DirectoryAclGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            let principal = current_account_principal();
            let _ = run_icacls(&self.directory, &["/remove:d", &principal]);
        }
    }
}

#[cfg(windows)]
fn run_icacls(directory: &Path, args: &[&str]) -> io::Result<()> {
    let output = std::process::Command::new("icacls")
        .arg(directory)
        .args(args)
        .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "icacls {args:?} 失败：{}",
            command_failure_text(&output)
        )))
    }
}

/// 子进程失败时的可读原因：`icacls` 与 `mklink` 把诊断写在 stderr，stdout 常为空。
#[cfg(windows)]
fn command_failure_text(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    if !stderr.is_empty() {
        return stderr.to_owned();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stdout = stdout.trim();
    if stdout.is_empty() {
        return format!("退出码 {:?}", output.status.code());
    }
    stdout.to_owned()
}

#[cfg(windows)]
fn current_account_principal() -> String {
    match (
        std::env::var("USERDOMAIN").ok(),
        std::env::var("USERNAME").ok(),
    ) {
        (Some(domain), Some(user)) if !domain.is_empty() => format!("{domain}\\{user}"),
        (_, Some(user)) => user,
        // 两个变量都读不到时退回 `Everyone`：受限令牌下这条 deny 对我们无效，
        // 调用方会按“场景造不出来”跳过用例，不会伪造通过。
        _ => "*S-1-1-0".to_owned(),
    }
}

#[cfg(windows)]
pub(crate) fn deny_directory_traversal(directory: &Path) -> io::Result<DirectoryAclGuard> {
    // `RX` = 读 + 遍历：被这条 deny ACE 挡住时，列出目录会以 `PermissionDenied` 失败。
    // deny 必须落在当前账户 SID 上：沙箱 / AppContainer 令牌里没有 `Everyone`，按
    // Everyone 拒绝对我们自己无效。
    let deny = format!("{}:(RX)", current_account_principal());
    run_icacls(directory, &["/deny", &deny])?;
    Ok(DirectoryAclGuard {
        directory: directory.to_path_buf(),
    })
}

#[cfg(not(windows))]
pub(crate) fn deny_directory_traversal(directory: &Path) -> io::Result<DirectoryAclGuard> {
    let _ = directory;
    Err(unsupported("ACL deny"))
}
