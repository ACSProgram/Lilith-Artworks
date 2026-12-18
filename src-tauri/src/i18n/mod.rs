//! 界面文案的最小运行时：语言枚举、`UiKey`/`UiText`、内嵌文案表与 key 索引。
//!
//! 文案的唯一来源是仓库根 `locales/<locale>/*.json`；Rust 用 `include_str!` 嵌入同一批
//! JSON，按语言渲染 `UiText`。本模块不依赖应用层与命令执行底座。

pub(crate) mod catalog;
#[rustfmt::skip]
pub(crate) mod keys;
pub(crate) mod text;

pub(crate) use text::{decode_stored, encode_stored, UiText};

/// 目前支持的语言。`ZhCn` 是源语言与最终兜底。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Locale {
    ZhCn,
    EnUs,
}

impl Locale {
    #[cfg_attr(not(test), allow(dead_code))] // 阶段三/四接入语言解析与托盘文案后使用。
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }
}

/// 把设置里的语言偏好解析成实际语言。
///
/// `"zh-CN"` / `"en-US"` 显式值优先；`"system"` 时看 `system_tag`：忽略大小写以 `"zh"`
/// 开头取 `ZhCn`，其它显式标签取 `EnUs`，没有标签（非 Windows 或读取失败）回退
/// `ZhCn`。未知偏好按 `"system"` 处理。这是「跟随系统」唯一的解析点。
#[cfg_attr(not(test), allow(dead_code))] // 阶段三/四由设置快照构造调用。
pub(crate) fn resolve_locale(preference: &str, system_tag: Option<&str>) -> Locale {
    match preference {
        "zh-CN" => Locale::ZhCn,
        "en-US" => Locale::EnUs,
        _ => match system_tag {
            Some(tag) if !tag.is_empty() && !tag.to_ascii_lowercase().starts_with("zh") => {
                Locale::EnUs
            }
            _ => Locale::ZhCn,
        },
    }
}

/// 文案表里的稳定 key。只能来自 [`keys`] 的生成常量或 `UiKey::new` 的静态字符串。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct UiKey(&'static str);

impl UiKey {
    pub(crate) const fn new(id: &'static str) -> Self {
        Self(id)
    }

    pub(crate) const fn as_str(self) -> &'static str {
        self.0
    }
}

impl std::fmt::Display for UiKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_locale_prefers_explicit_values() {
        assert_eq!(resolve_locale("zh-CN", Some("en-US")), Locale::ZhCn);
        assert_eq!(resolve_locale("en-US", Some("zh-CN")), Locale::EnUs);
    }

    #[test]
    fn resolve_locale_follows_the_system_tag_for_system() {
        assert_eq!(resolve_locale("system", Some("zh-CN")), Locale::ZhCn);
        assert_eq!(resolve_locale("system", Some("ZH-TW")), Locale::ZhCn);
        assert_eq!(resolve_locale("system", Some("zh")), Locale::ZhCn);
        assert_eq!(resolve_locale("system", Some("en-US")), Locale::EnUs);
        assert_eq!(resolve_locale("system", Some("ja-JP")), Locale::EnUs);
        assert_eq!(resolve_locale("system", Some("")), Locale::ZhCn);
    }

    #[test]
    fn resolve_locale_falls_back_to_chinese_without_system_tag() {
        assert_eq!(resolve_locale("system", None), Locale::ZhCn);
    }

    #[test]
    fn locale_reports_bcp47_tags() {
        assert_eq!(Locale::ZhCn.as_str(), "zh-CN");
        assert_eq!(Locale::EnUs.as_str(), "en-US");
    }
}
