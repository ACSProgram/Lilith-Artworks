//! 领域与用例层的 typed 错误。
//!
//! 跨模块公开函数统一返回 `Result<_, AppError>`。错误分类只由 [`ErrorCode`] 唯一决定
//! （线上字符串、[`ErrorKind`] 与是否可重试），用户文案由 [`UiText`] 指向 `locales/` 的
//! key。应用层的命令信封 [`crate::app::command_runtime::CommandError`] 在出口由
//! `From<AppError>` 生成。

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::i18n::{UiKey, UiText};

pub(crate) use crate::i18n::keys;

/// 错误分类的粗粒度类别，用于事件分组与日志。线上序列化名与旧 `CommandErrorKind` 相同。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ErrorKind {
    Cancelled,
    Busy,
    InvalidInput,
    NotFound,
    Conflict,
    Io,
    Unauthorized,
    Repository,
    Internal,
}

impl ErrorKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::Busy => "busy",
            Self::InvalidInput => "invalidInput",
            Self::NotFound => "notFound",
            Self::Conflict => "conflict",
            Self::Io => "io",
            Self::Unauthorized => "unauthorized",
            Self::Repository => "repository",
            Self::Internal => "internal",
        }
    }
}

/// 稳定的线上错误码。它是 `code → (kind, retryable, 线上字符串)` 的唯一映射：构造后
/// 不能单独覆盖其中任何一项，三者不会漂移。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ErrorCode {
    Cancelled,
    ShuttingDown,
    RepositoryBusy,
    SettingsConflict,
    OperationFailed,
    InvalidInput,
    ArtworkOffline,
    RepositoryNotConfigured,
    RepositoryInvalid,
    RepositoryNeedsUpgrade,
    #[cfg_attr(not(feature = "headless"), allow(dead_code))]
    // 无头升级命令随 `headless` 构建使用。
    UpgradeDecisionRequired,
    NotFound,
    Conflict,
    IoFailed,
    #[allow(dead_code)] // 线上错误码全集保留；当前没有产生点。
    Unauthorized,
}

impl ErrorCode {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 15] = [
        Self::Cancelled,
        Self::ShuttingDown,
        Self::RepositoryBusy,
        Self::SettingsConflict,
        Self::OperationFailed,
        Self::InvalidInput,
        Self::ArtworkOffline,
        Self::RepositoryNotConfigured,
        Self::RepositoryInvalid,
        Self::RepositoryNeedsUpgrade,
        Self::UpgradeDecisionRequired,
        Self::NotFound,
        Self::Conflict,
        Self::IoFailed,
        Self::Unauthorized,
    ];

    pub(crate) const fn wire(self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::ShuttingDown => "shutting_down",
            Self::RepositoryBusy => "repository_busy",
            Self::SettingsConflict => "settings_conflict",
            Self::OperationFailed => "operation_failed",
            Self::InvalidInput => "invalid_input",
            Self::ArtworkOffline => "artwork_offline",
            Self::RepositoryNotConfigured => "repository_not_configured",
            Self::RepositoryInvalid => "repository_invalid",
            Self::RepositoryNeedsUpgrade => "repository_needs_upgrade",
            Self::UpgradeDecisionRequired => "upgrade_decision_required",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::IoFailed => "io_failed",
            Self::Unauthorized => "unauthorized",
        }
    }

    pub(crate) const fn kind(self) -> ErrorKind {
        match self {
            Self::Cancelled | Self::ShuttingDown => ErrorKind::Cancelled,
            Self::RepositoryBusy => ErrorKind::Busy,
            Self::SettingsConflict
            | Self::RepositoryNeedsUpgrade
            | Self::UpgradeDecisionRequired
            | Self::Conflict => ErrorKind::Conflict,
            Self::OperationFailed => ErrorKind::Internal,
            Self::InvalidInput => ErrorKind::InvalidInput,
            Self::ArtworkOffline | Self::RepositoryNotConfigured | Self::NotFound => {
                ErrorKind::NotFound
            }
            Self::RepositoryInvalid => ErrorKind::Repository,
            Self::IoFailed => ErrorKind::Io,
            Self::Unauthorized => ErrorKind::Unauthorized,
        }
    }

    pub(crate) const fn retryable(self) -> bool {
        matches!(
            self,
            Self::RepositoryBusy | Self::SettingsConflict | Self::IoFailed
        )
    }
}

/// 领域与用例的 typed 错误：稳定分类 + 可本地化文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AppError {
    code: ErrorCode,
    text: UiText,
}

impl AppError {
    pub(crate) fn new(code: ErrorCode, key: UiKey) -> Self {
        Self {
            code,
            text: UiText::keyed(key),
        }
    }

    /// 直接用一段已构造好的结构化文本建立错误（用于保留上游已 keyed 的文本）。
    pub(crate) fn with_text(code: ErrorCode, text: UiText) -> Self {
        Self { code, text }
    }

    pub(crate) fn cancelled(key: UiKey) -> Self {
        Self::new(ErrorCode::Cancelled, key)
    }

    pub(crate) fn shutting_down(key: UiKey) -> Self {
        Self::new(ErrorCode::ShuttingDown, key)
    }

    pub(crate) fn busy(key: UiKey) -> Self {
        Self::new(ErrorCode::RepositoryBusy, key)
    }

    pub(crate) fn settings_conflict(key: UiKey) -> Self {
        Self::new(ErrorCode::SettingsConflict, key)
    }

    pub(crate) fn invalid_input(key: UiKey) -> Self {
        Self::new(ErrorCode::InvalidInput, key)
    }

    pub(crate) fn not_found(key: UiKey) -> Self {
        Self::new(ErrorCode::NotFound, key)
    }

    pub(crate) fn conflict(key: UiKey) -> Self {
        Self::new(ErrorCode::Conflict, key)
    }

    pub(crate) fn io(key: UiKey) -> Self {
        Self::new(ErrorCode::IoFailed, key)
    }

    pub(crate) fn repository_invalid(key: UiKey) -> Self {
        Self::new(ErrorCode::RepositoryInvalid, key)
    }

    pub(crate) fn repository_not_configured(key: UiKey) -> Self {
        Self::new(ErrorCode::RepositoryNotConfigured, key)
    }

    pub(crate) fn repository_needs_upgrade(key: UiKey) -> Self {
        Self::new(ErrorCode::RepositoryNeedsUpgrade, key)
    }

    #[cfg_attr(not(feature = "headless"), allow(dead_code))]
    pub(crate) fn upgrade_decision_required(key: UiKey) -> Self {
        Self::new(ErrorCode::UpgradeDecisionRequired, key)
    }

    pub(crate) fn internal(key: UiKey) -> Self {
        Self::new(ErrorCode::OperationFailed, key)
    }

    /// 保留稳定错误码，把原文本塞进新模板的 `{<param>}` 参数里。
    pub(crate) fn retext(self, key: UiKey, param: &str) -> Self {
        // 以 keyed `UiText` 作嵌套参数而不是渲染后的字符串：中文显示不变，
        // 英文界面里的内层错误也能按当前语言展开。
        let detail = UiText::keyed(key).with_text_param(param, &self.text);
        Self {
            code: self.code,
            text: detail,
        }
    }

    /// 保留稳定错误码，只把文本换成另一条 keyed 文案（参数随后用 `with_param` 追加）。
    pub(crate) fn with_key(self, key: UiKey) -> Self {
        Self {
            code: self.code,
            text: UiText::keyed(key),
        }
    }

    pub(crate) fn with_param(mut self, name: &str, value: impl ToString) -> Self {
        self.text = self.text.with_param(name, value);
        self
    }

    /// 参数值是另一条 keyed 文案（例如嵌套的底层错误）：渲染时按当前语言展开。
    pub(crate) fn with_text_param(mut self, name: &str, value: &UiText) -> Self {
        self.text = self.text.with_text_param(name, value);
        self
    }

    pub(crate) fn code(&self) -> ErrorCode {
        self.code
    }

    pub(crate) fn kind(&self) -> ErrorKind {
        self.code.kind()
    }

    pub(crate) fn retryable(&self) -> bool {
        self.code.retryable()
    }

    #[cfg(test)]
    pub(crate) fn contains_key(&self, key: UiKey) -> bool {
        self.text.contains_key(key)
    }

    pub(crate) fn text(&self) -> &UiText {
        &self.text
    }

    pub(crate) fn into_text(self) -> UiText {
        self.text
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text.to_string())
    }
}

impl std::error::Error for AppError {}

impl From<AppError> for UiText {
    fn from(error: AppError) -> Self {
        error.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_and_text_params_render_in_the_active_locale() {
        // 文件角色标注（key 参数）与嵌套错误（文本参数）在英文界面都必须展开成英文。
        let labeled = AppError::internal(keys::errors::storage::VALIDATE_TITLE)
            .with_text_param("label", &UiText::keyed(keys::common::label::TITLE));
        let english = labeled.text().render(crate::i18n::Locale::EnUs);
        assert!(english.contains("title"), "{english}");
        assert!(
            !english
                .chars()
                .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
            "{english}"
        );

        let nested = AppError::io(keys::errors::backup::restore::CHAIN_FAILURE)
            .with_text_param("detail", &UiText::keyed(keys::errors::common::UNKNOWN));
        assert_eq!(
            nested.text().render(crate::i18n::Locale::EnUs),
            "An unknown error occurred"
        );
    }

    #[test]
    fn retext_keeps_the_nested_error_localizable() {
        let wrapped = AppError::internal(keys::errors::common::UNKNOWN).retext(
            keys::errors::library::repository::import::DISCARD_HALF_BUILT_DATABASE,
            "error",
        );
        let english = wrapped.text().render(crate::i18n::Locale::EnUs);
        assert!(english.contains("An unknown error occurred"), "{english}");
    }

    #[test]
    fn every_error_code_maps_to_a_unique_wire_string_kind_and_retry_flag() {
        let mut wires = std::collections::HashSet::new();
        for code in ErrorCode::ALL {
            assert!(
                wires.insert(code.wire()),
                "wire 字符串重复：{}",
                code.wire()
            );
            let mapped = ErrorCode::ALL
                .iter()
                .find(|candidate| candidate.wire() == code.wire())
                .copied();
            assert_eq!(mapped, Some(code));
            // 可重试只属于忙、冲突与 IO 类错误。
            if code.retryable() {
                assert!(matches!(
                    code.kind(),
                    ErrorKind::Busy | ErrorKind::Conflict | ErrorKind::Io
                ));
            }
        }
        assert_eq!(wires.len(), ErrorCode::ALL.len());
    }

    #[test]
    fn documented_codes_keep_their_public_classification() {
        let cases = [
            (
                ErrorCode::Cancelled,
                "cancelled",
                ErrorKind::Cancelled,
                false,
            ),
            (
                ErrorCode::ShuttingDown,
                "shutting_down",
                ErrorKind::Cancelled,
                false,
            ),
            (
                ErrorCode::RepositoryBusy,
                "repository_busy",
                ErrorKind::Busy,
                true,
            ),
            (
                ErrorCode::SettingsConflict,
                "settings_conflict",
                ErrorKind::Conflict,
                true,
            ),
            (
                ErrorCode::OperationFailed,
                "operation_failed",
                ErrorKind::Internal,
                false,
            ),
            (
                ErrorCode::InvalidInput,
                "invalid_input",
                ErrorKind::InvalidInput,
                false,
            ),
            (
                ErrorCode::ArtworkOffline,
                "artwork_offline",
                ErrorKind::NotFound,
                false,
            ),
            (
                ErrorCode::RepositoryNotConfigured,
                "repository_not_configured",
                ErrorKind::NotFound,
                false,
            ),
            (
                ErrorCode::RepositoryInvalid,
                "repository_invalid",
                ErrorKind::Repository,
                false,
            ),
            (
                ErrorCode::RepositoryNeedsUpgrade,
                "repository_needs_upgrade",
                ErrorKind::Conflict,
                false,
            ),
            (
                ErrorCode::UpgradeDecisionRequired,
                "upgrade_decision_required",
                ErrorKind::Conflict,
                false,
            ),
            (ErrorCode::NotFound, "not_found", ErrorKind::NotFound, false),
            (ErrorCode::Conflict, "conflict", ErrorKind::Conflict, false),
            (ErrorCode::IoFailed, "io_failed", ErrorKind::Io, true),
            (
                ErrorCode::Unauthorized,
                "unauthorized",
                ErrorKind::Unauthorized,
                false,
            ),
        ];
        for (code, wire, kind, retryable) in cases {
            assert_eq!(code.wire(), wire);
            assert_eq!(code.kind(), kind, "{wire}");
            assert_eq!(code.retryable(), retryable, "{wire}");
        }
    }

    #[test]
    fn constructors_pick_the_matching_code_and_render_source_language_text() {
        let error = AppError::io(keys::errors::common::UNKNOWN).with_param("detail", "disk error");
        assert_eq!(error.code(), ErrorCode::IoFailed);
        assert_eq!(error.kind(), ErrorKind::Io);
        assert!(error.retryable());
        assert_eq!(
            error.to_string(),
            error.text().render(crate::i18n::Locale::ZhCn)
        );
        assert!(!error.to_string().is_empty());
        assert_eq!(error.text().key(), Some("errors.common.unknown"));
        assert_eq!(
            error
                .text()
                .params()
                .and_then(|params| params.get("detail"))
                .map(String::as_str),
            Some("disk error")
        );

        let conflict = AppError::conflict(keys::errors::common::UNKNOWN);
        assert_eq!(conflict.code(), ErrorCode::Conflict);
        assert!(!conflict.retryable());

        let offline = AppError::new(ErrorCode::ArtworkOffline, keys::errors::common::UNKNOWN);
        assert_eq!(offline.code(), ErrorCode::ArtworkOffline);
        assert_eq!(offline.kind(), ErrorKind::NotFound);
        assert!(!offline.retryable());
    }

    #[test]
    fn with_params_stringifies_values() {
        let error = AppError::invalid_input(keys::errors::common::UNKNOWN)
            .with_param("count", 3)
            .with_param("label", "Title");
        let params = error.text().params().expect("keyed params");
        assert_eq!(params.get("count").map(String::as_str), Some("3"));
        assert_eq!(params.get("label").map(String::as_str), Some("Title"));
    }
}
