use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
};

use trustmark::{Trustmark, Variant, Version};

use super::error::{AuthenticityError, AuthenticityResult};
use crate::error::{keys, AppError};
use crate::i18n::{UiKey, UiText};

/// 随包 TrustMark Q/BCH_SUPER 模型的 SHA-256（大写十六进制），与
/// `src-tauri/resources/models/README.md` 记录的值一致。
///
/// 加载前比对：安装目录（或用户可写的任何落点）里的 `*_Q.onnx` 被替换后，不比对摘要
/// 就会静默加载被换掉的模型，直接削弱应用自身宣称的认证可信度。需要本地写权限，风险
/// 低，但这是一个便宜且明确的硬化点。**换模型时必须同步更新这两个常量与 README**，
/// 否则发布产物会拒绝加载自己的模型。
const ENCODER_Q_SHA256: &str = "19B3D1B25836130FFD78775A8F61539F993375D1823EF0E59BA5B8DFFB4F892D";
const DECODER_Q_SHA256: &str = "EE3268F057C9DABEF680E169302F5973D0589FEEA86189ED229A896CC3AA88DF";

/// 一次模型检查的结论：摘要用于展示，`error` 为 `Some` 时模型不可用。
///
/// 结果按 `AuthenticityState` 缓存：两个模型合计约 62 MB，每次读取发布状态都重新
/// 计算摘要没有意义。缓存也意味着运行期间替换模型文件不会在本次会话内被发现——
/// 那需要重启应用，这与引擎只初始化一次的语义一致。
struct ModelStatus {
    encoder_sha256: Option<String>,
    decoder_sha256: Option<String>,
    /// 不可用原因：保留 key，由渲染层按当前语言展开。
    error: Option<UiKey>,
}

#[derive(Clone)]
pub(crate) struct AuthenticityState {
    models_dir: PathBuf,
    engine: Arc<Mutex<Option<Trustmark>>>,
    // 全局单槽是有意设计：TrustMark 引擎与模型为全局单例。按作品并行需要拆分引擎互斥，收益有限。
    operation: Arc<Mutex<Option<ActiveOperation>>>,
    model_status: Arc<OnceLock<ModelStatus>>,
}

struct ActiveOperation {
    label: UiKey,
    cancelled: Arc<AtomicBool>,
}

pub(crate) struct AuthenticityOperation {
    operation: Arc<Mutex<Option<ActiveOperation>>>,
    cancelled: Arc<AtomicBool>,
}

impl AuthenticityState {
    pub(crate) fn new(models_dir: PathBuf) -> Self {
        Self {
            models_dir,
            engine: Arc::new(Mutex::new(None)),
            operation: Arc::new(Mutex::new(None)),
            model_status: Arc::new(OnceLock::new()),
        }
    }

    pub(crate) fn begin_operation(&self, label: UiKey) -> Result<AuthenticityOperation, AppError> {
        self.begin_operation_inner(label).map_err(AppError::from)
    }

    fn begin_operation_inner(&self, label: UiKey) -> AuthenticityResult<AuthenticityOperation> {
        let mut active = self.operation.lock().map_err(|_| {
            AuthenticityError::Task(UiText::keyed(
                keys::errors::authenticity::state::BEGIN_OPERATION,
            ))
        })?;
        if let Some(operation) = active.as_ref() {
            return Err(AuthenticityError::Task(
                UiText::keyed(
                    keys::errors::authenticity::state::begin_operation::OPERATION_IN_PROGRESS,
                )
                .with_text_param("operation", &UiText::keyed(operation.label)),
            ));
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        *active = Some(ActiveOperation {
            label,
            cancelled: cancelled.clone(),
        });
        Ok(AuthenticityOperation {
            operation: self.operation.clone(),
            cancelled,
        })
    }

    pub(crate) fn request_cancel(&self) -> Result<bool, AppError> {
        let active = self
            .operation
            .lock()
            .map_err(|_| AppError::internal(keys::errors::authenticity::state::BEGIN_OPERATION))?;
        let Some(operation) = active.as_ref() else {
            return Ok(false);
        };
        operation.cancelled.store(true, Ordering::SeqCst);
        Ok(true)
    }

    /// 模型是否可用：两个文件都存在**且**摘要与随包记录一致。
    ///
    /// 只判存在会让 UI 显示「就绪」，而真正加载时才失败；这里与
    /// [`Self::with_engine`] 共用同一次检查的结论。
    pub(crate) fn model_files_ready(&self) -> bool {
        self.model_status().error.is_none()
    }

    pub(in crate::authenticity) fn with_engine<T>(
        &self,
        operation: impl FnOnce(&Trustmark) -> AuthenticityResult<T>,
    ) -> AuthenticityResult<T> {
        if let Some(key) = self.model_status().error {
            // 文案按当前界面语言渲染；错误归类为后台任务失败（OperationFailed），
            // 但保留模型状态这条可直接行动的结论。
            return Err(AuthenticityError::Task(UiText::keyed(key)));
        }
        let mut guard = self.engine.lock().map_err(|_| {
            AuthenticityError::Task(UiText::keyed(
                keys::errors::authenticity::state::WITH_ENGINE,
            ))
        })?;
        if guard.is_none() {
            *guard = Some(Trustmark::new(
                &self.models_dir,
                Variant::Q,
                Version::BchSuper,
            )?);
        }
        operation(guard.as_ref().expect("TrustMark engine initialized"))
    }

    pub(crate) fn model_info(&self) -> (String, Option<String>, Option<String>) {
        let status = self.model_status();
        (
            super::trustmark::MODEL_VARIANT.to_owned(),
            status.encoder_sha256.clone(),
            status.decoder_sha256.clone(),
        )
    }

    fn model_status(&self) -> &ModelStatus {
        self.model_status
            .get_or_init(|| inspect_models(&self.models_dir))
    }
}

impl AuthenticityOperation {
    pub(crate) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub(crate) fn cancellation_flag(&self) -> Arc<AtomicBool> {
        self.cancelled.clone()
    }
}

impl Drop for AuthenticityOperation {
    fn drop(&mut self) {
        if let Ok(mut active) = self.operation.lock() {
            if active
                .as_ref()
                .is_some_and(|operation| Arc::ptr_eq(&operation.cancelled, &self.cancelled))
            {
                *active = None;
            }
        }
    }
}

fn inspect_models(models_dir: &Path) -> ModelStatus {
    let encoder_sha256 = file_sha256(&models_dir.join("encoder_Q.onnx"));
    let decoder_sha256 = file_sha256(&models_dir.join("decoder_Q.onnx"));
    let error = match (encoder_sha256.as_deref(), decoder_sha256.as_deref()) {
        (None, _) => Some(keys::errors::authenticity::state::ENCODER_MODEL_MISSING),
        (_, None) => Some(keys::errors::authenticity::state::DECODER_MODEL_MISSING),
        (Some(encoder), Some(decoder)) => {
            if !encoder.eq_ignore_ascii_case(ENCODER_Q_SHA256) {
                Some(keys::errors::authenticity::state::ENCODER_MODEL_DIGEST_MISMATCH)
            } else if !decoder.eq_ignore_ascii_case(DECODER_Q_SHA256) {
                Some(keys::errors::authenticity::state::DECODER_MODEL_DIGEST_MISMATCH)
            } else {
                None
            }
        }
    };
    ModelStatus {
        encoder_sha256,
        decoder_sha256,
        error,
    }
}

fn file_sha256(path: &std::path::Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    crate::digest::sha256_reader_without_cancel(file).ok()
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use crate::error::keys;

    use super::{inspect_models, AuthenticityState, DECODER_Q_SHA256, ENCODER_Q_SHA256};

    #[test]
    fn operation_cancellation_is_scoped_to_the_active_guard() {
        let state = AuthenticityState::new(std::path::PathBuf::new());
        let operation = state
            .begin_operation(keys::common::label::QUALITY_PREVIEW)
            .unwrap();
        assert!(!operation.cancelled());
        assert!(state.request_cancel().unwrap());
        assert!(operation.cancelled());
        assert!(state
            .begin_operation(keys::common::label::SIGN_PUBLISH)
            .is_err());

        drop(operation);
        assert!(!state.request_cancel().unwrap());
        let next = state
            .begin_operation(keys::common::label::SIGN_PUBLISH)
            .unwrap();
        assert!(!next.cancelled());
    }

    #[test]
    fn missing_models_are_not_ready_and_refuse_to_load() {
        let directory = tempfile::tempdir().unwrap();
        let state = AuthenticityState::new(directory.path().to_path_buf());

        assert!(!state.model_files_ready());
        let error = state.with_engine(|_| Ok(())).unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::authenticity::state::ENCODER_MODEL_MISSING
            ),
            "{error}"
        );
    }

    #[test]
    fn replaced_models_are_refused_before_loading() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("encoder_Q.onnx"), b"replacement").unwrap();
        fs::write(directory.path().join("decoder_Q.onnx"), b"replacement").unwrap();
        let state = AuthenticityState::new(directory.path().to_path_buf());

        // 文件存在但摘要不匹配：就绪状态与加载都必须拒绝，并说明是哪个模型。
        assert!(!state.model_files_ready());
        let error = state.with_engine(|_| Ok(())).unwrap_err();
        assert!(
            error.contains_key(
                crate::i18n::keys::errors::authenticity::state::ENCODER_MODEL_DIGEST_MISMATCH
            ),
            "{error}"
        );
        let (_, encoder, decoder) = state.model_info();
        assert!(encoder.is_some());
        assert!(decoder.is_some());
    }

    /// 固化的摘要必须与随仓库分发的模型一致：换模型时忘了更新常量，会在提交前
    /// 而不是发布后暴露。模型未随仓库分发时直接跳过。
    #[test]
    fn pinned_digests_match_the_shipped_models() {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("models");
        if !directory.join("encoder_Q.onnx").is_file() {
            return;
        }

        let status = inspect_models(&directory);

        assert!(status.error.is_none(), "{:?}", status.error);
        assert_eq!(status.encoder_sha256.as_deref(), Some(ENCODER_Q_SHA256));
        assert_eq!(status.decoder_sha256.as_deref(), Some(DECODER_Q_SHA256));
    }
}
