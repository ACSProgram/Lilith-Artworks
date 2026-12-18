//! 内嵌文案表与渲染规则。
//!
//! 九个 JSON 文件按语言合并成一张表，首次访问时解析一次（`OnceLock`）。渲染规则与前端
//! 共用 `locales/render-vectors.json`：单层 `{name}` 替换、缺失参数保留占位、缺失 key
//! 按「当前语言 → `zh-CN` → key」回退、复数只在英文且 `count` 为整数 `1` 时取 `_one`，
//! 其余取 `_other`；参数值是 `i18n:v1:` 编码的 `UiText` 时，先按当前语言渲染它再代入
//! （用于嵌套的底层错误与文件角色标注，最多嵌套 [`MAX_NESTED_PARAM_DEPTH`] 层）。

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use super::text::{decode_stored, UiText};
use super::Locale;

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

static ZH_TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
static EN_TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();

fn parse_files(files: &[&str]) -> HashMap<String, String> {
    let mut table = HashMap::new();
    for file in files {
        let parsed: BTreeMap<String, String> =
            serde_json::from_str(file).expect("locales JSON 必须是一张扁平的 key → string 表");
        table.extend(parsed);
    }
    table
}

fn table(locale: Locale) -> &'static HashMap<String, String> {
    match locale {
        Locale::ZhCn => ZH_TABLE.get_or_init(|| parse_files(&ZH_FILES)),
        Locale::EnUs => EN_TABLE.get_or_init(|| parse_files(&EN_FILES)),
    }
}

fn lookup<'a>(
    locale: Locale,
    key: &str,
    params: &BTreeMap<String, String>,
    zh: &'a HashMap<String, String>,
    en: &'a HashMap<String, String>,
) -> Option<&'a String> {
    if locale == Locale::EnUs {
        let one_key = format!("{key}_one");
        let other_key = format!("{key}_other");
        let has_variants = en.contains_key(&one_key) || en.contains_key(&other_key);
        if has_variants {
            let chosen = if params.get("count").map(String::as_str) == Some("1") {
                one_key
            } else {
                other_key
            };
            if let Some(value) = en.get(&chosen) {
                return Some(value);
            }
            return zh.get(key);
        }
        if let Some(value) = en.get(key) {
            return Some(value);
        }
    }
    zh.get(key)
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
    zh: &HashMap<String, String>,
    en: &HashMap<String, String>,
    locale: Locale,
    key: &str,
    params: &BTreeMap<String, String>,
) -> Option<String> {
    render_in_depth(zh, en, locale, key, params, MAX_NESTED_PARAM_DEPTH)
}

fn render_in_depth(
    zh: &HashMap<String, String>,
    en: &HashMap<String, String>,
    locale: Locale,
    key: &str,
    params: &BTreeMap<String, String>,
    depth: usize,
) -> Option<String> {
    lookup(locale, key, params, zh, en).map(|template| {
        interpolate_with(template, params, |value| {
            resolve_nested_param(zh, en, locale, value, depth)
        })
    })
}

/// 参数值是 `i18n:v1:` 编码的 keyed 文本时，按同一套查表规则渲染它。
fn resolve_nested_param(
    zh: &HashMap<String, String>,
    en: &HashMap<String, String>,
    locale: Locale,
    value: &str,
    depth: usize,
) -> Option<String> {
    if depth == 0 {
        return None;
    }
    match decode_stored(value) {
        // 嵌套 key 在两张表里都不存在时展示 key 本身，与顶层 `text` 的兜底一致，
        // 不把 `i18n:v1:` 编码漏到界面上。
        UiText::Keyed { key, params } => Some(
            render_in_depth(zh, en, locale, &key, &params, depth - 1)
                .unwrap_or_else(|| key.clone()),
        ),
        UiText::Legacy(_) => None,
    }
}

/// 按兜底链查表并渲染；任何一层都找不到返回 `None`。
pub(crate) fn render(
    locale: Locale,
    key: &str,
    params: &BTreeMap<String, String>,
) -> Option<String> {
    render_in(
        table(Locale::ZhCn),
        table(Locale::EnUs),
        locale,
        key,
        params,
    )
}

/// 同 [`render`]，但最终兜底返回 key 本身（保证总有一段可展示文本）。
pub(crate) fn text(locale: Locale, key: &str, params: &BTreeMap<String, String>) -> String {
    render(locale, key, params).unwrap_or_else(|| key.to_owned())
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

    /// 与前端单测断言同一批向量：英文表与复数变体在阶段四前允许缺项，因此向量自带
    /// 两张测试表，查表规则与生产路径共用 [`render_in`]。
    #[test]
    fn renders_the_shared_vectors() {
        let vectors = vectors();
        let zh: HashMap<String, String> = vectors
            .locales
            .get("zh-CN")
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .collect();
        let en: HashMap<String, String> = vectors
            .locales
            .get("en-US")
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .collect();
        for case in &vectors.cases {
            let locale = match case.locale.as_str() {
                "zh-CN" => Locale::ZhCn,
                "en-US" => Locale::EnUs,
                other => panic!("未知语言 {other}"),
            };
            let rendered = render_in(&zh, &en, locale, &case.key, &case.params)
                .unwrap_or_else(|| case.key.clone());
            assert_eq!(
                rendered, case.expected,
                "vector locale={} key={} params={:?}",
                case.locale, case.key, case.params
            );
        }
    }

    #[test]
    fn text_falls_back_to_the_key_itself() {
        assert_eq!(
            text(Locale::ZhCn, "errors.missing.key", &BTreeMap::new()),
            "errors.missing.key"
        );
        assert_eq!(
            text(Locale::EnUs, "errors.missing.key", &BTreeMap::new()),
            "errors.missing.key"
        );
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
