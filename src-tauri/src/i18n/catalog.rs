//! 内嵌文案表与渲染规则。
//!
//! 九个 JSON 文件按语言合并成一张表，首次访问时解析一次（`OnceLock`）。渲染规则与前端
//! 共用 `locales/render-vectors.json`：单层 `{name}` 替换、缺失参数保留占位、缺失 key
//! 按「当前语言 → 源语言（`Locale::SOURCE`）→ key」回退、复数变体只在
//! [`Locale::has_plural_variants`] 为真的语言里生效且按「`count` 为整数 `1` 取 `_one`，
//! 其余取 `_other`」判定；参数值是 `i18n:v1:` 编码的 `UiText` 时，先按当前语言渲染它再
//! 代入（用于嵌套的底层错误与文件角色标注，最多嵌套 [`MAX_NESTED_PARAM_DEPTH`] 层）。
//!
//! 新增语言只需要：`Locale` 加变体、[`table`] 加一张表、`locales/<tag>/` 建九个文件。
//! 查表与兜底逻辑本身与语言数量无关。

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use super::text::{decode_stored, UiText};
use super::{Locale, UiKey};

const ZH_FILES: [&str; 9] = [
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/zh-CN/common.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/zh-CN/app.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/zh-CN/settings.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/zh-CN/library.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/zh-CN/history.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/zh-CN/authenticity.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/zh-CN/pin-board.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/zh-CN/errors.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/zh-CN/progress.json"
    )),
];

const EN_FILES: [&str; 9] = [
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/en-US/common.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/en-US/app.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/en-US/settings.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/en-US/library.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/en-US/history.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/en-US/authenticity.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/en-US/pin-board.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/en-US/errors.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/en-US/progress.json"
    )),
];

const JA_FILES: [&str; 9] = [
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/ja-JP/common.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/ja-JP/app.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/ja-JP/settings.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/ja-JP/library.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/ja-JP/history.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/ja-JP/authenticity.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/ja-JP/pin-board.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/ja-JP/errors.json"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../locales/ja-JP/progress.json"
    )),
];

static ZH_TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
static EN_TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
static JA_TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();

fn parse_files(files: &[&str]) -> HashMap<String, String> {
    let mut table = HashMap::new();
    for file in files {
        let parsed: BTreeMap<String, String> =
            serde_json::from_str(file).expect("locales JSON 必须是一张扁平的 key → string 表");
        table.extend(parsed);
    }
    table
}

/// 每个语言一张表。这里是新增语言时必须补分支的地方之一（穷尽 `match`，漏了编译不过）。
fn table(locale: Locale) -> &'static HashMap<String, String> {
    match locale {
        Locale::ZhCn => ZH_TABLE.get_or_init(|| parse_files(&ZH_FILES)),
        Locale::EnUs => EN_TABLE.get_or_init(|| parse_files(&EN_FILES)),
        Locale::JaJp => JA_TABLE.get_or_init(|| parse_files(&JA_FILES)),
    }
}

/// 渲染一条消息所需的两张表：当前语言表与源语言兜底表，外加该语言是否有复数变体。
///
/// 生产路径由 [`catalog`] 从内嵌表构造；跨端向量测试自带两份表，走的仍是同一套
/// 查表函数，因此「两端规则一致」不需要维护第二条实现。
pub(crate) struct Catalog<'a> {
    current: &'a HashMap<String, String>,
    source: &'a HashMap<String, String>,
    plural: bool,
}

impl<'a> Catalog<'a> {
    fn for_locale(
        locale: Locale,
        current: &'a HashMap<String, String>,
        source: &'a HashMap<String, String>,
    ) -> Self {
        Self {
            current,
            source,
            plural: locale.has_plural_variants(),
        }
    }
}

/// 取某个语言的生产文案表视图（兜底表始终是源语言）。
fn catalog(locale: Locale) -> Catalog<'static> {
    Catalog::for_locale(locale, table(locale), table(Locale::SOURCE))
}

/// 按「当前语言 → 源语言」查表；复数变体只在 `plural` 的语言里生效。
fn lookup<'a>(
    catalog: &Catalog<'a>,
    key: &str,
    params: &BTreeMap<String, String>,
) -> Option<&'a String> {
    if catalog.plural {
        let one_key = format!("{key}_one");
        let other_key = format!("{key}_other");
        let has_variants =
            catalog.current.contains_key(&one_key) || catalog.current.contains_key(&other_key);
        if has_variants {
            let chosen = if params.get("count").map(String::as_str) == Some("1") {
                one_key
            } else {
                other_key
            };
            return catalog
                .current
                .get(&chosen)
                .or_else(|| catalog.source.get(key));
        }
    }
    catalog.current.get(key).or_else(|| catalog.source.get(key))
}

/// 嵌套参数最多展开的层数：正常只用一层（包装句 → 底层错误），留几层余量防止
/// 数据里出现自引用时无限递归。
const MAX_NESTED_PARAM_DEPTH: usize = 3;

/// 单层 `{name}` 替换；缺失参数保留原占位，插入的值不再被二次扫描。
#[cfg(test)] // 生产路径只会用带 `resolve` 的版本。
fn interpolate(template: &str, params: &BTreeMap<String, String>) -> String {
    interpolate_with(template, params, |_| None)
}

/// 同 [`interpolate`]，但参数值可以先经 `resolve` 换成另一段文本（嵌套文案）。
fn interpolate_with(
    template: &str,
    params: &BTreeMap<String, String>,
    resolve: impl Fn(&str) -> Option<String>,
) -> String {
    if params.is_empty() {
        return template.to_owned();
    }
    let mut output = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        output.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                if let Some(value) = params.get(name) {
                    match resolve(value) {
                        Some(rendered) => output.push_str(&rendered),
                        None => output.push_str(value),
                    }
                } else {
                    output.push('{');
                    output.push_str(name);
                    output.push('}');
                }
                rest = &after[end + 1..];
            }
            None => {
                output.push_str(&rest[start..]);
                rest = "";
                break;
            }
        }
    }
    output.push_str(rest);
    output
}

fn render_in(
    catalog: &Catalog<'_>,
    key: &str,
    params: &BTreeMap<String, String>,
) -> Option<String> {
    render_in_depth(catalog, key, params, MAX_NESTED_PARAM_DEPTH)
}

fn render_in_depth(
    catalog: &Catalog<'_>,
    key: &str,
    params: &BTreeMap<String, String>,
    depth: usize,
) -> Option<String> {
    lookup(catalog, key, params).map(|template| {
        interpolate_with(template, params, |value| {
            resolve_nested_param(catalog, value, depth)
        })
    })
}

/// 参数值是 `i18n:v1:` 编码的 keyed 文本时，按同一套查表规则渲染它。
fn resolve_nested_param(catalog: &Catalog<'_>, value: &str, depth: usize) -> Option<String> {
    if depth == 0 {
        return None;
    }
    match decode_stored(value) {
        // 嵌套 key 在两张表里都不存在时展示 key 本身，与顶层 `text` 的兜底一致，
        // 不把 `i18n:v1:` 编码漏到界面上。
        UiText::Keyed { key, params } => {
            Some(render_in_depth(catalog, &key, &params, depth - 1).unwrap_or_else(|| key.clone()))
        }
        UiText::Legacy(_) => None,
    }
}

/// 按兜底链查表并渲染；任何一层都找不到返回 `None`。
pub(crate) fn render(
    locale: Locale,
    key: &str,
    params: &BTreeMap<String, String>,
) -> Option<String> {
    render_in(&catalog(locale), key, params)
}

/// 同 [`render`]，但最终兜底返回 key 本身（保证总有一段可展示文本）。
pub(crate) fn text(locale: Locale, key: &str, params: &BTreeMap<String, String>) -> String {
    render(locale, key, params).unwrap_or_else(|| key.to_owned())
}

/// 不带参数的 [`text`]：机器生成标题这类「一条 key 就是一个完整值」的场景，
/// 调用点不必构造空参数表。
pub(crate) fn text_of(locale: Locale, key: UiKey) -> String {
    text(locale, key.as_str(), &BTreeMap::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    struct VectorCase {
        locale: String,
        key: String,
        #[serde(default)]
        params: BTreeMap<String, String>,
        expected: String,
    }

    #[derive(Debug, Deserialize)]
    struct RenderVectors {
        locales: BTreeMap<String, BTreeMap<String, String>>,
        cases: Vec<VectorCase>,
    }

    fn vectors() -> RenderVectors {
        serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../locales/render-vectors.json"
        )))
        .expect("render-vectors.json 格式")
    }

    /// 与前端单测断言同一批向量：向量自带各语言的测试表，查表规则与生产路径共用
    /// [`render_in`]。表集合与用例语言都按 `render-vectors.json` 的 `locales` 取，
    /// 新增语言时不需要改这里。
    #[test]
    fn renders_the_shared_vectors() {
        let vectors = vectors();
        let tables: BTreeMap<String, HashMap<String, String>> = vectors
            .locales
            .iter()
            .map(|(tag, entries)| {
                (
                    tag.clone(),
                    entries
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                )
            })
            .collect();
        let source_tag = Locale::SOURCE.as_str();
        let source = tables
            .get(source_tag)
            .unwrap_or_else(|| panic!("render-vectors.json 缺少源语言表 {source_tag}"));
        assert!(
            tables.contains_key(Locale::UNKNOWN_SYSTEM_FALLBACK.as_str()),
            "render-vectors.json 应包含兜底语言的表"
        );
        for case in &vectors.cases {
            let locale = Locale::ALL
                .into_iter()
                .find(|item| item.as_str() == case.locale)
                .unwrap_or_else(|| panic!("向量语言 {} 不在 Locale::ALL 内", case.locale));
            let current = tables
                .get(locale.as_str())
                .unwrap_or_else(|| panic!("render-vectors.json 缺少 {} 表", locale.as_str()));
            let rendered = render_in(
                &Catalog::for_locale(locale, current, source),
                &case.key,
                &case.params,
            )
            .unwrap_or_else(|| case.key.clone());
            assert_eq!(
                rendered, case.expected,
                "vector locale={} key={} params={:?}",
                case.locale, case.key, case.params
            );
        }
    }

    /// 静默回落守门：目标语言必须真的渲染出自己的文字。
    ///
    /// 漏建 `locales/<tag>/`、`table()` 少一条分支、或表是空的，界面都会**安静地**退回
    /// 源语言文案而没有任何报错——这里用几条跨模块探针 key 把这种漂移变成失败断言。
    #[test]
    fn every_target_locale_renders_its_own_text() {
        const PROBES: [&str; 6] = [
            "errors.common.unknown",
            "app.tray.quit",
            "settings.general.language",
            "library.trash.title",
            "history.header.title",
            "common.action.confirm",
        ];
        for locale in Locale::ALL {
            if locale == Locale::SOURCE {
                continue;
            }
            let target = table(locale);
            assert!(
                !target.is_empty(),
                "{} 的文案表是空的，界面会整体回落源语言",
                locale.as_str()
            );
            for key in PROBES {
                let source_text = table(Locale::SOURCE)
                    .get(key)
                    .unwrap_or_else(|| panic!("源语言缺少探针 key：{key}"));
                assert!(
                    target.contains_key(key),
                    "{} 缺少探针 key：{key}",
                    locale.as_str()
                );
                let rendered = text(locale, key, &BTreeMap::new());
                assert_ne!(
                    rendered,
                    *source_text,
                    "{} 的 {key} 渲染结果与源语言相同，疑似未翻译或回落",
                    locale.as_str()
                );
            }
        }
    }

    #[test]
    fn text_falls_back_to_the_key_itself() {
        for locale in Locale::ALL {
            assert_eq!(
                text(locale, "errors.missing.key", &BTreeMap::new()),
                "errors.missing.key"
            );
        }
    }

    #[test]
    fn interpolation_keeps_missing_placeholders_and_is_single_layer() {
        let mut params = BTreeMap::new();
        params.insert("name".to_owned(), "{other}".to_owned());
        assert_eq!(
            interpolate("{name} 与 {missing}", &params),
            "{other} 与 {missing}"
        );
        assert_eq!(interpolate("没有占位", &params), "没有占位");
        assert_eq!(interpolate("未闭合 {name", &params), "未闭合 {name");
    }

    #[test]
    fn both_catalogs_embed_the_shared_errors_table() {
        let rendered = text(Locale::ZhCn, "errors.common.unknown", &BTreeMap::new());
        assert_eq!(rendered, "发生了未知错误");
        // 阶段四英文表落地后，英文查同一 key 得到英文译文，不再回落中文。
        assert_eq!(
            text(Locale::EnUs, "errors.common.unknown", &BTreeMap::new()),
            "An unknown error occurred"
        );
    }

    #[test]
    fn english_plural_variants_follow_the_count_param() {
        let mut one = BTreeMap::new();
        one.insert("count".to_owned(), "1".to_owned());
        let mut other = BTreeMap::new();
        other.insert("count".to_owned(), "2".to_owned());
        let one_text = text(
            Locale::EnUs,
            "errors.headless.upgrade-repository.decision-required",
            &one,
        );
        let other_text = text(
            Locale::EnUs,
            "errors.headless.upgrade-repository.decision-required",
            &other,
        );
        assert_ne!(one_text, other_text);
        assert!(one_text.contains('1'));
        assert!(other_text.contains('2'));
    }
}
