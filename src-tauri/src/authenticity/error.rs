//! 认证模块的内部错误类型。
//!
//! [`AuthenticityError`] 只在本模块内流转；公开边界与命令边界一律转成 [`AppError`]。
//! 面向用户的提示文案全部是 [`UiText`]；io / 图片 / TrustMark / C2PA / JSON / 任务
//! 等内部变体的 `Display` 只保留英文技术前缀，供日志与 detail 参数使用。

use crate::error::{keys, AppError, ErrorCode};
use crate::i18n::UiText;

#[derive(Debug, thiserror::Error)]
pub(in crate::authenticity) enum AuthenticityError {
    #[error("{0}")]
    InvalidInput(UiText),
    #[error("file operation failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("image processing failed: {0}")]
    Image(#[from] image::ImageError),
    #[error("trustmark processing failed: {0}")]
    Trustmark(#[from] trustmark::Error),
    #[error("c2pa processing failed: {0}")]
    C2pa(#[from] ::c2pa::Error),
    #[error("serialization failed: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    App(AppError),
    #[error("{0}")]
    Cancelled(UiText),
    #[error("{0}")]
    Task(UiText),
    #[error("{0}")]
    Other(#[from] anyhow::Error),
}

pub(in crate::authenticity) type AuthenticityResult<T> = Result<T, AuthenticityError>;

impl AuthenticityError {
    /// 原样保留文案的领域错误（仓储提示、命令层已有的参数提示），归类为后台任务失败。
    pub(in crate::authenticity) fn message(text: impl Into<UiText>) -> Self {
        Self::Task(text.into())
    }

    /// 用户取消认证任务（显式构造点，映射为 `cancelled`）。
    pub(in crate::authenticity) fn cancelled() -> Self {
        Self::Cancelled(UiText::keyed(keys::errors::authenticity::CANCELLED))
    }

    /// 带有具体取消原因的取消错误（例如时间戳服务超时）。
    pub(in crate::authenticity) fn cancelled_with(text: UiText) -> Self {
        Self::Cancelled(text)
    }

    #[cfg(test)]
    pub(in crate::authenticity) fn contains_key(&self, key: crate::i18n::UiKey) -> bool {
        match self {
            Self::InvalidInput(text) | Self::Cancelled(text) | Self::Task(text) => {
                text.contains_key(key)
            }
            Self::App(error) => error.text().contains_key(key),
            _ => false,
        }
    }
}

impl From<AppError> for AuthenticityError {
    fn from(error: AppError) -> Self {
        Self::App(error)
    }
}

impl From<AuthenticityError> for AppError {
    fn from(error: AuthenticityError) -> Self {
        match error {
            AuthenticityError::InvalidInput(text) => {
                AppError::with_text(ErrorCode::InvalidInput, text)
            }
            AuthenticityError::App(error) => error,
            AuthenticityError::Cancelled(text) => AppError::with_text(ErrorCode::Cancelled, text),
            AuthenticityError::Task(text) => AppError::with_text(ErrorCode::OperationFailed, text),
            AuthenticityError::Io(source) => {
                AppError::io(keys::errors::authenticity::error::IO).with_param("detail", source)
            }
            AuthenticityError::Image(source) => {
                AppError::internal(keys::errors::authenticity::error::IMAGE)
                    .with_param("detail", source)
            }
            AuthenticityError::Trustmark(source) => {
                AppError::internal(keys::errors::authenticity::error::TRUSTMARK)
                    .with_param("detail", source)
            }
            AuthenticityError::C2pa(source) => {
                AppError::internal(keys::errors::authenticity::error::C2PA)
                    .with_param("detail", source)
            }
            AuthenticityError::Json(source) => {
                AppError::internal(keys::errors::authenticity::error::JSON)
                    .with_param("detail", source)
            }
            AuthenticityError::Other(source) => {
                AppError::internal(keys::errors::authenticity::error::OTHER)
                    .with_param("detail", source)
            }
        }
    }
}
