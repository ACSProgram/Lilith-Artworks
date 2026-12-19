use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::i18n::UiText;

pub(crate) use crate::error::ErrorKind as CommandErrorKind;

/// 命令边界（Tauri 返回值与无头 JSON 输出）的稳定错误信封。
///
/// 由 [`AppError`] 在出口一次性生成：`code`、`kind`、`retryable` 来自 [`ErrorCode`]，
/// `message` 固定是中文渲染（兼容旧前端与日志），`text` 是统一的结构化文本。
///
/// 载荷装箱：这个类型只出现在失败路径上，装箱后 `Result` 的成功侧只有两个字宽，
/// 不必让每个命令的返回值都拖着一份信封大小的空间。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct CommandError {
    inner: Box<CommandErrorEnvelope>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommandErrorEnvelope {
    pub(crate) code: String,
    pub(crate) kind: CommandErrorKind,
    pub(crate) message: String,
    pub(crate) retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) operation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) data: Option<serde_json::Value>,
    pub(crate) text: UiText,
}

impl std::ops::Deref for CommandError {
    type Target = CommandErrorEnvelope;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl std::ops::DerefMut for CommandError {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

/// 操作结束事件里的错误摘要：与 [`CommandError`] 同一来源的稳定结构与文本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommandErrorSummary {
    pub(crate) code: String,
    pub(crate) kind: CommandErrorKind,
    pub(crate) message: String,
    pub(crate) retryable: bool,
    pub(crate) text: UiText,
}

impl CommandError {
    #[cfg(test)]
    pub(crate) fn contains_key(&self, key: crate::i18n::UiKey) -> bool {
        self.inner.text.contains_key(key)
    }

    pub(crate) fn with_operation_id(mut self, operation_id: &str) -> Self {
        self.operation_id = Some(operation_id.to_owned());
        self
    }

    /// 附加结构化结果（升级「需要决策」等无头入口使用）；链式调用。
    #[cfg_attr(not(feature = "headless"), allow(dead_code))]
    pub(crate) fn with_data(mut self, data: serde_json::Value) -> Self {
        self.data = Some(data);
        self
    }
}

impl From<&AppError> for CommandErrorSummary {
    fn from(error: &AppError) -> Self {
        let code = error.code();
        Self {
            code: code.wire().to_owned(),
            kind: code.kind(),
            message: error.text().to_string(),
            retryable: code.retryable(),
            text: error.text().clone(),
        }
    }
}

impl From<AppError> for CommandError {
    fn from(error: AppError) -> Self {
        let code = error.code();
        let message = error.text().to_string();
        Self {
            inner: Box::new(CommandErrorEnvelope {
                code: code.wire().to_owned(),
                kind: code.kind(),
                message,
                retryable: code.retryable(),
                operation_id: None,
                data: None,
                text: error.into_text(),
            }),
        }
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for CommandError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{ErrorCode, ErrorKind};
    use crate::i18n::keys;

    #[test]
    fn from_app_error_keeps_code_kind_retryable_and_source_message() {
        let app_error =
            AppError::io(keys::errors::common::UNKNOWN).with_param("detail", "disk error");
        let error = CommandError::from(app_error);
        assert_eq!(error.code, "io_failed");
        assert_eq!(error.kind, CommandErrorKind::Io);
        assert!(error.retryable);
        assert_eq!(error.message, error.text.render(crate::i18n::Locale::ZhCn));
        assert!(!error.message.is_empty());
        assert!(error.text.is_keyed());
        assert_eq!(error.operation_id, None);
        assert_eq!(error.data, None);

        let json = serde_json::to_value(&error).unwrap();
        assert_eq!(json["code"], "io_failed");
        assert_eq!(json["kind"], "io");
        assert_eq!(json["retryable"], true);
        assert_eq!(json["message"], error.message);
        assert_eq!(json["text"]["key"], "errors.common.unknown");
        assert_eq!(json["text"]["params"]["detail"], "disk error");
        assert!(json.get("operationId").is_none());
        assert!(json.get("data").is_none());
    }

    #[test]
    fn application_specific_codes_keep_their_wire_classification() {
        let shutting_down =
            CommandError::from(AppError::shutting_down(keys::errors::common::SHUTTING_DOWN));
        assert_eq!(shutting_down.code, "shutting_down");
        assert_eq!(shutting_down.kind, CommandErrorKind::Cancelled);
        assert!(!shutting_down.retryable);
        assert_eq!(
            shutting_down.message,
            shutting_down.text.render(crate::i18n::Locale::ZhCn)
        );
        assert_eq!(
            shutting_down.text.key(),
            Some("errors.common.shutting-down")
        );

        let conflict = CommandError::from(AppError::settings_conflict(
            keys::errors::app::settings::service::SETTINGS_CONFLICT,
        ));
        assert_eq!(conflict.code, "settings_conflict");
        assert_eq!(conflict.kind, CommandErrorKind::Conflict);
        assert!(conflict.retryable);
        assert_eq!(
            conflict.message,
            conflict.text.render(crate::i18n::Locale::ZhCn)
        );
        assert_eq!(
            conflict.text.key(),
            Some("errors.app.settings.service.settings-conflict")
        );
    }

    #[test]
    fn summary_carries_the_same_structure_and_text() {
        let app_error =
            AppError::settings_conflict(keys::errors::app::settings::service::SETTINGS_CONFLICT);
        let summary = CommandErrorSummary::from(&app_error);
        let error = CommandError::from(app_error).with_operation_id("op-1");
        assert_eq!(summary.code, error.code);
        assert_eq!(summary.kind, error.kind);
        assert_eq!(summary.message, error.message);
        assert_eq!(summary.retryable, error.retryable);
        assert_eq!(summary.text, error.text);
        let json = serde_json::to_value(&summary).unwrap();
        assert_eq!(json["kind"], "conflict");
        assert_eq!(
            json["text"]["key"],
            "errors.app.settings.service.settings-conflict"
        );
    }

    #[test]
    fn deferred_errors_from_backup_keep_their_error_codes() {
        // 先确认各语义构造器与信封映射一致。
        let cases = [
            (
                AppError::cancelled(keys::errors::common::OPERATION_CANCELLED),
                "cancelled",
                ErrorKind::Cancelled,
            ),
            (
                AppError::busy(keys::errors::common::OPERATION_CANCELLED),
                "repository_busy",
                ErrorKind::Busy,
            ),
            (
                AppError::invalid_input(keys::errors::common::UNKNOWN),
                "invalid_input",
                ErrorKind::InvalidInput,
            ),
            (
                AppError::not_found(keys::errors::common::UNKNOWN),
                "not_found",
                ErrorKind::NotFound,
            ),
            (
                AppError::conflict(keys::errors::common::UNKNOWN),
                "conflict",
                ErrorKind::Conflict,
            ),
            (
                AppError::new(ErrorCode::Unauthorized, keys::errors::common::UNKNOWN),
                "unauthorized",
                ErrorKind::Unauthorized,
            ),
            (
                AppError::repository_invalid(keys::errors::common::UNKNOWN),
                "repository_invalid",
                ErrorKind::Repository,
            ),
            (
                AppError::internal(keys::errors::common::UNKNOWN),
                "operation_failed",
                ErrorKind::Internal,
            ),
        ];
        for (app_error, code, kind) in cases {
            let converted = CommandError::from(app_error);
            assert_eq!(converted.code, code);
            assert_eq!(converted.kind, kind);
        }
    }
}
