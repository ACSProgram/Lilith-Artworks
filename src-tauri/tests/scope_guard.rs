//! 作用域守护：作品库路径只在 `storage.rs` 里拼。
//!
//! 作品库句柄（`ArtworkHandle`）是「作品级读写」的唯一入口：它校验作品 ID 是 UUID、
//! 按根库的 `storage_root` 解析物理根，并在打开时校验 `artwork_meta` 身份。任何模块
//! 绕过它、自己拼 `<作品根>/artwork.sqlite3`，都会同时绕开外置作品解析与身份校验，
//! 是拆库后最容易回流的一类退化。
//!
//! 本文件只读源码文本、不启动进程、不建临时目录，因此不受 `gate_guard` 的门控约束。

use std::{fs, path::PathBuf};

const MANIFEST: &str = env!("CARGO_MANIFEST_DIR");

/// 绕过句柄的写法：直接用文件名字面量或 `storage` 常量做 `join`。
const FORBIDDEN: [&str; 3] = [
    ".join(\"artwork.sqlite3\")",
    ".join(ARTWORK_DATABASE_NAME)",
    ".join(storage::ARTWORK_DATABASE_NAME)",
];

/// 已复核的例外：这些 `join` 的接收者都是**已解析的作品根**或复制/暂存布局，
/// 不是从仓库根拼出的路径，因此不能（也不需要）经过 `ArtworkHandle`。
///
/// 新增条目必须在注释里写清为什么这里拿不到、也不该拿作品库句柄。
const ALLOWED: [(&str, &str); 6] = [
    (
        "backup/repository_backup.rs",
        "外置作品根与备份副本的作品库：checkpoint、复制后校验、待投影读取，锁已由调用方持有。",
    ),
    (
        "cleanup.rs",
        "清理队列按已解析的作品根删除受管条目，作品库要留到最后删。",
    ),
    (
        "library/repository/external_admin.rs",
        "候选文件夹、复制目标与重新定位前后的作品根：这些目录还没被根库记录，无法建句柄。",
    ),
    (
        "library/repository/import.rs",
        "导入目标文件夹：认领前作品库不在根库里，先按文件夹路径校验再建记录。",
    ),
    (
        "library/schema/split.rs",
        "拆库夹具直接写暂存目录里的作品库文件，不经过运行时句柄。",
    ),
    (
        "library/upgrade/fingerprint.rs",
        "载荷指纹夹具要排除作品库文件本身，构造的是被扫描的目录。",
    ),
];

fn rust_sources(directory: &PathBuf, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("无法读取源码目录") {
        let entry = entry.expect("无法读取目录项");
        let path = entry.path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
}

fn violations(source: &str) -> Vec<&'static str> {
    FORBIDDEN
        .into_iter()
        .filter(|pattern| source.contains(pattern))
        .collect()
}

#[test]
fn artwork_database_paths_are_only_built_in_storage() {
    let mut sources = Vec::new();
    rust_sources(&PathBuf::from(MANIFEST).join("src"), &mut sources);
    assert!(
        !sources.is_empty(),
        "未找到任何 Rust 源码，守护测试自身可能失效"
    );

    let mut offenders = Vec::new();
    for path in sources {
        // `storage.rs` 是作品库路径的唯一所有者，常量定义与路径构造函数都在这里。
        if path.file_name().is_some_and(|name| name == "storage.rs") {
            continue;
        }
        // 名字就是测试代码的文件（`tests.rs` 与 `*_test_support.rs`）不参与生产扫描。
        if path.file_name().is_some_and(|name| {
            let name = name.to_string_lossy();
            name == "tests.rs" || name.starts_with("test_support")
        }) {
            continue;
        }
        let relative = path
            .strip_prefix(PathBuf::from(MANIFEST).join("src"))
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if ALLOWED.iter().any(|(suffix, _)| relative.ends_with(suffix)) {
            continue;
        }
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("无法读取 {}：{error}", path.display()));
        for pattern in violations(&source) {
            offenders.push(format!("{relative} 含 {pattern}"));
        }
    }

    assert!(
        offenders.is_empty(),
        "以下文件绕过 `ArtworkHandle` 直接拼作品库路径：{offenders:?}\n\
         请改用 `storage::ArtworkHandle::new(...)` 打开；确属复制/暂存或候选目录时，\
         在 `ALLOWED` 里登记并写清为什么拿不到句柄。"
    );
}

/// 反向自检：判定必须能抓到一份真实绕过写法，否则这个守护可能永远通过。
#[test]
fn the_scope_check_would_actually_catch_a_bypass() {
    let bypass = "let database = artwork_root.join(\"artwork.sqlite3\");";
    assert!(!violations(bypass).is_empty());
    let handle = "let handle = storage::ArtworkHandle::new(root, artwork_id)?;";
    assert!(violations(handle).is_empty());
}
