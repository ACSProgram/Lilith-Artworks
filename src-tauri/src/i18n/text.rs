//! 跨边界结构化文本 [`UiText`] 与持久化编码。
//!
//! `UiText` 是 DTO 与错误通道里唯一的可本地化文本：新文案写 `{ key, params? }`，
//! 旧持久值或无法解析的旧数据是纯字符串（`Legacy`），原样展示。`Display` 固定按
//! `zh-CN` 渲染，供日志、无头输出与既有中文断言使用。

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::{catalog, Locale, UiKey};

/// 持久化文本的前缀：`i18n:v1:` + 紧凑 JSON（`{"key":"...","params":{...}}`）。
const STORED_PREFIX: &str = "i18n:v1:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum UiText {
    Keyed {
        key: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        params: BTreeMap<String, String>,
    },
    Legacy(String),
}

impl UiText {
    pub(crate) fn keyed(key: UiKey) -> Self {
        Self::Keyed {
            key: key.as_str().to_owned(),
            params: BTreeMap::new(),
        }
    }

    #[cfg(any(test, feature = "headless"))] // 测试构造旧持久值；无头入口转发旧版中文错误。
    pub(crate) fn legacy(raw: impl Into<String>) -> Self {
        Self::Legacy(raw.into())
    }

    #[cfg_attr(not(test), allow(dead_code))] // 目前仅测试断言使用。
    pub(crate) fn is_keyed(&self) -> bool {
        matches!(self, Self::Keyed { .. })
    }

    pub(crate) fn key(&self) -> Option<&str> {
        match self {
            Self::Keyed { key, .. } => Some(key),
            Self::Legacy(_) => None,
        }
    }

    pub(crate) fn has_key(&self, key: UiKey) -> bool {
        self.key() == Some(key.as_str())
    }

    pub(crate) fn params(&self) -> Option<&BTreeMap<String, String>> {
        match self {
            Self::Keyed { params, .. } => Some(params),
            Self::Legacy(_) => None,
        }
    }

    /// 给 keyed 文本追加一个参数（值一律字符串化）；`Legacy` 不变。
    pub(crate) fn with_param(mut self, name: &str, value: impl ToString) -> Self {
        if let Self::Keyed { params, .. } = &mut self {
            params.insert(name.to_owned(), value.to_string());
        }
        self
    }

    /// 追加一个「本身就是可本地化文本」的参数：值存成 `i18n:v1:` 编码，
    /// 渲染时按当前语言展开（见 [`catalog`] 的嵌套参数规则）。
    pub(crate) fn with_text_param(self, name: &str, value: &Self) -> Self {
        let encoded = encode_stored(value);
        self.with_param(name, encoded)
    }

    pub(crate) fn render(&self, locale: Locale) -> String {
        match self {
            Self::Keyed { key, params } => catalog::text(locale, key, params),
            Self::Legacy(raw) => raw.clone(),
        }
    }
}

impl fmt::Display for UiText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.render(Locale::ZhCn))
    }
}

impl From<String> for UiText {
    fn from(raw: String) -> Self {
        Self::Legacy(raw)
    }
}

impl From<UiKey> for UiText {
    fn from(key: UiKey) -> Self {
        Self::keyed(key)
    }
}

impl From<&str> for UiText {
    fn from(raw: &str) -> Self {
        Self::Legacy(raw.to_owned())
    }
}

#[derive(Serialize, Deserialize)]
struct StoredKeyed {
    key: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    params: BTreeMap<String, String>,
}

/// 把 `UiText` 编码成可持久化的字符串：keyed 值写 `i18n:v1:` + 紧凑 JSON（字段与参数
/// 顺序固定，同值同串）；`Legacy` 原样返回。
pub(crate) fn encode_stored(text: &UiText) -> String {
    match text {
        UiText::Keyed { key, params } => {
            let stored = StoredKeyed {
                key: key.clone(),
                params: params.clone(),
            };
            let json = serde_json::to_string(&stored).expect("stored text serializes");
            format!("{STORED_PREFIX}{json}")
        }
        UiText::Legacy(raw) => raw.clone(),
    }
}

/// 解码持久化文本：没有前缀或 JSON 损坏一律回落 `Legacy(raw)`，绝不丢原文。
pub(crate) fn decode_stored(raw: &str) -> UiText {
    let Some(rest) = raw.strip_prefix(STORED_PREFIX) else {
        return UiText::Legacy(raw.to_owned());
    };
    match serde_json::from_str::<StoredKeyed>(rest) {
        Ok(stored) if !stored.key.is_empty() => UiText::Keyed {
            key: stored.key,
            params: stored.params,
        },
        _ => UiText::Legacy(raw.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::keys;

    #[test]
    fn keyed_text_serializes_as_tagged_object_and_legacy_as_plain_string() {
        let keyed = UiText::keyed(keys::errors::common::UNKNOWN);
        assert_eq!(
            serde_json::to_string(&keyed).unwrap(),
            r#"{"key":"errors.common.unknown"}"#
        );
        let with_param = UiText::keyed(keys::errors::common::UNKNOWN).with_param("detail", 42);
        assert_eq!(
            serde_json::to_string(&with_param).unwrap(),
            r#"{"key":"errors.common.unknown","params":{"detail":"42"}}"#
        );
        let legacy = UiText::legacy("旧文案");
        assert_eq!(serde_json::to_string(&legacy).unwrap(), r#""旧文案""#);
        let decoded: UiText = serde_json::from_str(r#""旧文案""#).unwrap();
        assert_eq!(decoded, legacy);
        let decoded_keyed: UiText =
            serde_json::from_str(r#"{"key":"errors.common.unknown","params":{"a":"b"}}"#).unwrap();
        assert_eq!(
            decoded_keyed,
            UiText::keyed(keys::errors::common::UNKNOWN).with_param("a", "b")
        );
    }

    #[test]
    fn keyed_text_renders_in_both_locales() {
        let text = UiText::keyed(keys::errors::common::UNKNOWN);
        assert_eq!(text.render(Locale::ZhCn), "发生了未知错误");
        assert_eq!(text.render(Locale::EnUs), "An unknown error occurred");
        // Display 与旧行为一致：固定按中文表渲染。
        assert_eq!(text.to_string(), "发生了未知错误");
        assert!(text.is_keyed());
        assert_eq!(text.key(), Some("errors.common.unknown"));
        assert!(text.has_key(keys::errors::common::UNKNOWN));
    }

    #[test]
    fn legacy_text_renders_verbatim() {
        let legacy = UiText::legacy("旧数据详情");
        assert_eq!(legacy.render(Locale::EnUs), "旧数据详情");
        assert_eq!(legacy.to_string(), "旧数据详情");
        assert!(!legacy.is_keyed());
        assert_eq!(legacy.key(), None);
        assert_eq!(legacy.clone().with_param("x", "y"), legacy);
    }

    #[test]
    fn stored_text_round_trips_and_degrades_to_legacy() {
        let keyed = UiText::keyed(keys::errors::common::UNKNOWN)
            .with_param("detail", "磁盘错误")
            .with_param("count", 1);
        let encoded = encode_stored(&keyed);
        assert!(encoded.starts_with("i18n:v1:"));
        assert_eq!(
            encoded,
            r#"i18n:v1:{"key":"errors.common.unknown","params":{"count":"1","detail":"磁盘错误"}}"#
        );
        assert_eq!(decode_stored(&encoded), keyed);
        // 同值同串，与插入顺序无关。
        let reordered = UiText::keyed(keys::errors::common::UNKNOWN)
            .with_param("count", 1)
            .with_param("detail", "磁盘错误");
        assert_eq!(encode_stored(&reordered), encoded);

        assert_eq!(
            decode_stored("旧版明文"),
            UiText::Legacy("旧版明文".to_owned())
        );
        assert_eq!(
            decode_stored("i18n:v1:{broken"),
            UiText::Legacy("i18n:v1:{broken".to_owned())
        );
        assert_eq!(
            decode_stored(r#"i18n:v1:{"key":""}"#),
            UiText::Legacy(r#"i18n:v1:{"key":""}"#.to_owned())
        );
        assert_eq!(
            encode_stored(&UiText::Legacy("保持原样".to_owned())),
            "保持原样"
        );
    }
}
