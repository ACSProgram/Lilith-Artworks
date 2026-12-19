//! 界面文案的最小运行时：语言枚举、`UiKey`/`UiText`、内嵌文案表与 key 索引。
//!
//! 文案的唯一来源是仓库根 `locales/<locale>/*.json`；Rust 用 `catalog` 的
//! `locale_files!` 宏嵌入同一批 JSON，按语言渲染 `UiText`。本模块不依赖应用层与命令执行底座。

pub(crate) mod catalog;
#[rustfmt::skip]
pub(crate) mod keys;
pub(crate) mod text;

pub(crate) use text::{decode_stored, encode_stored, UiText};

/// 目前支持的语言。`ZhCn` 是源语言（文案表的基准）与最终兜底。
///
/// 新增语言需要同步本枚举、[`Locale::ALL`]、[`Locale::ALL_TAGS`]、[`PLURAL_LOCALES`]、
/// [`catalog::table`] 与 `locales/<tag>/` 九文件目录，以及前端、脚本与向量的登记；
/// 完整清单见 `docs/guides/i18n.md` 的「加一门语言」。其余代码一律通过 [`Locale::ALL`]
/// 与本模块的辅助函数取语言，不再出现写死的语言字面量。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Locale {
    ZhCn,
    EnUs,
    JaJp,
}

impl Locale {
    /// 全部受支持的语言，**源语言必须在首位**：设置校验、语言下拉与守门测试都按它遍历。
    /// 新增语言在这里加一条，并同步 `messages.ts` 的 `UI_LOCALES`、`check-i18n.mjs` 的
    /// `LANGUAGES`、`locales/<tag>/` 与 `locales/render-vectors.json`（守门比对这几处）。
    pub(crate) const ALL: [Locale; 3] = [Self::ZhCn, Self::EnUs, Self::JaJp];

    /// [`Self::ALL`] 对应的 BCP-47 标签清单，测试与 [`Self::ALL`] 对拍，防止加变体
    /// 却漏加进 `ALL`（枚举里有、设置里选不到）。
    #[cfg(test)]
    pub(crate) const ALL_TAGS: [&'static str; 3] = ["zh-CN", "en-US", "ja-JP"];

    /// 源语言：文案表的基准，也是任何语言都查不到时的兜底。
    pub(crate) const SOURCE: Locale = Locale::ZhCn;

    /// 系统标签不在 [`Locale::ALL`] 之内时采用的语言。英文覆盖面最广，
    /// 因此未登记的系统语言跟随英文，而不是回落源语言。
    pub(crate) const UNKNOWN_SYSTEM_FALLBACK: Locale = Locale::EnUs;

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
            Self::JaJp => "ja-JP",
        }
    }

    /// BCP-47 主语言子标签（`zh-CN` → `zh`），用于匹配系统语言标签。
    pub(crate) const fn subtag(self) -> &'static str {
        match self {
            Self::ZhCn => "zh",
            Self::EnUs => "en",
            Self::JaJp => "ja",
        }
    }

    /// 该语言是否使用 `<key>_one` / `<key>_other` 复数变体。登记表是 [`PLURAL_LOCALES`]；
    /// 新增语言时这里与 `check-i18n.mjs` 的 `PLURAL_LANGUAGES`、`messages.ts` 的
    /// `PLURAL_LOCALES` 一起改，守门会比对三处。
    pub(crate) const fn has_plural_variants(self) -> bool {
        matches!(self, Self::EnUs)
    }

    /// 设置里除各语言之外还允许的取值：跟随系统。
    pub(crate) const SYSTEM_PREFERENCE: &'static str = "system";

    /// 判断设置里的语言取值是否受支持（`system` 或 [`Locale::ALL`] 里的标签）。
    /// 设置加载修复与保存校验共用这一处判定。
    pub(crate) fn is_supported_preference(value: &str) -> bool {
        value == Self::SYSTEM_PREFERENCE || Self::ALL.iter().any(|locale| locale.as_str() == value)
    }

    /// 按 BCP-47 主语言子标签匹配系统语言标签（忽略大小写，`zh-Hans-CN`/`zh_TW` 均可）；
    /// 没有对应语言返回 `None`。
    pub(crate) fn from_system_tag(tag: &str) -> Option<Locale> {
        let primary = tag
            .split(['-', '_'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if primary.is_empty() {
            return None;
        }
        Self::ALL
            .into_iter()
            .find(|locale| locale.subtag() == primary)
    }
}

/// 启用复数变体的语言登记表，与 [`Locale::has_plural_variants`] 对拍。
#[cfg(test)]
pub(crate) const PLURAL_LOCALES: &[Locale] = &[Locale::EnUs];

/// 把设置里的语言偏好解析成实际语言。
///
/// [`Locale::ALL`] 里的显式标签优先；`"system"`（或无法识别的偏好）时看 `system_tag`：
/// 主语言子标签命中某个受支持语言就用它，命中不到跟随
/// [`Locale::UNKNOWN_SYSTEM_FALLBACK`]，没有标签（非 Windows 或读取失败）回退源语言。
/// 这是「跟随系统」唯一的解析点。
pub(crate) fn resolve_locale(preference: &str, system_tag: Option<&str>) -> Locale {
    if let Some(explicit) = Locale::ALL
        .into_iter()
        .find(|locale| locale.as_str() == preference)
    {
        return explicit;
    }
    match system_tag {
        Some(tag) if !tag.is_empty() => {
            Locale::from_system_tag(tag).unwrap_or(Locale::UNKNOWN_SYSTEM_FALLBACK)
        }
        _ => Locale::SOURCE,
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
    fn resolve_locale_maps_every_supported_tag_back_to_itself() {
        // 数据驱动：新增语言时不用改这里的断言。
        for locale in Locale::ALL {
            assert_eq!(resolve_locale(locale.as_str(), None), locale);
            assert_eq!(resolve_locale("system", Some(locale.as_str())), locale);
        }
    }

    #[test]
    fn resolve_locale_follows_the_system_tag_for_system() {
        assert_eq!(resolve_locale("system", Some("zh-CN")), Locale::ZhCn);
        assert_eq!(resolve_locale("system", Some("ZH-TW")), Locale::ZhCn);
        assert_eq!(resolve_locale("system", Some("zh")), Locale::ZhCn);
        assert_eq!(resolve_locale("system", Some("zh-Hans-CN")), Locale::ZhCn);
        assert_eq!(resolve_locale("system", Some("zh_TW")), Locale::ZhCn);
        assert_eq!(resolve_locale("system", Some("en-US")), Locale::EnUs);
        assert_eq!(resolve_locale("system", Some("en")), Locale::EnUs);
    }

    /// 一定没被登记成界面语言的标签，用来走「未收录」分支。真要加这几门语言时，
    /// 下面的守卫断言会直接指出该换探针标签，而不是让测试静默失去意义。
    const UNRECORDED_TAGS: [&str; 3] = ["pt-BR", "th-TH", "vi-VN"];

    fn assert_unrecorded(tag: &str) {
        let primary = tag.split(['-', '_']).next().unwrap_or_default();
        assert!(
            Locale::ALL.iter().all(|locale| locale.subtag() != primary),
            "{tag} 的主语言子标签已被登记为界面语言，请改用其它未收录标签"
        );
    }

    #[test]
    fn resolve_locale_uses_the_english_fallback_for_unrecorded_languages() {
        for tag in UNRECORDED_TAGS {
            assert_unrecorded(tag);
            assert_eq!(
                resolve_locale("system", Some(tag)),
                Locale::UNKNOWN_SYSTEM_FALLBACK,
                "{tag}"
            );
        }
    }

    #[test]
    fn resolve_locale_falls_back_to_the_source_language_without_system_tag() {
        assert_eq!(resolve_locale("system", None), Locale::SOURCE);
        assert_eq!(resolve_locale("system", Some("")), Locale::SOURCE);
        // 未知偏好按 `system` 处理。
        let unknown = UNRECORDED_TAGS[0];
        assert_eq!(resolve_locale(unknown, None), Locale::SOURCE);
        assert_eq!(resolve_locale(unknown, Some("en-US")), Locale::EnUs);
    }

    #[test]
    fn locale_reports_bcp47_tags() {
        assert_eq!(Locale::ZhCn.as_str(), "zh-CN");
        assert_eq!(Locale::EnUs.as_str(), "en-US");
        assert_eq!(Locale::JaJp.as_str(), "ja-JP");
        assert_eq!(Locale::JaJp.subtag(), "ja");
        assert_eq!(Locale::from_system_tag("ja-JP"), Some(Locale::JaJp));
    }

    #[test]
    fn locale_list_is_source_first_with_unique_tags_and_subtags() {
        assert_eq!(Locale::ALL[0], Locale::SOURCE);
        assert_eq!(
            Locale::ALL.map(|locale| locale.as_str()),
            Locale::ALL_TAGS,
            "Locale::ALL 必须覆盖 as_str 能列出的全部标签且顺序一致"
        );
        let mut tags = Locale::ALL.map(|locale| locale.as_str()).to_vec();
        tags.sort();
        assert_eq!(tags.len(), Locale::ALL.len());
        tags.dedup();
        assert_eq!(tags.len(), Locale::ALL.len());
        for locale in Locale::ALL {
            assert!(!locale.subtag().is_empty());
            assert_eq!(Locale::from_system_tag(locale.as_str()), Some(locale));
            // 复数变体登记表与 `has_plural_variants` 必须一致。
            assert_eq!(
                locale.has_plural_variants(),
                PLURAL_LOCALES.contains(&locale)
            );
        }
    }

    #[test]
    fn preferences_cover_system_plus_every_locale_tag() {
        assert!(Locale::is_supported_preference(Locale::SYSTEM_PREFERENCE));
        for locale in Locale::ALL {
            assert!(Locale::is_supported_preference(locale.as_str()));
        }
        assert!(!Locale::is_supported_preference(UNRECORDED_TAGS[0]));
        assert!(!Locale::is_supported_preference(""));
        assert!(!Locale::is_supported_preference("ZH-CN"));
    }
}
