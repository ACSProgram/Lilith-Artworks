//! 设置的内存快照与唯一写入口。
//!
//! `SettingsService` 负责写锁、revision/CAS 与原子替换；设置文件的形状与合法性由
//! `model` 提供。它不处理仓库租约、窗口或命令。

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};

use crate::error::{keys, AppError};
use crate::i18n::{resolve_locale, Locale};
use crate::platform::locale::system_locale;

use super::model::{write_json_atomic, AppSettings};

/// 设置的唯一写入口。
///
/// 设置页保存走 [`Self::update`] 并携带期望 revision；托盘、窗口几何等应用内部
/// 写入也经同一入口，只是在当前快照上打补丁（无 CAS）。写入顺序固定为：取写锁 →
/// 复核 revision → 原子替换 JSON → 更新内存快照；任何一步失败都不会留下内存与
/// 文件不一致的状态。
///
/// 界面语言偏好与实际语言也在这里：偏好存设置文件，实际语言按「偏好 + 当前系统
/// 语言」在每次读取时解析，界面快照与托盘共读同一个结果，不各自查系统语言。
#[derive(Clone)]
pub(crate) struct SettingsService {
    inner: Arc<SettingsServiceInner>,
}

struct SettingsServiceInner {
    current: RwLock<AppSettings>,
    path: PathBuf,
    write: Mutex<()>,
}

impl SettingsService {
    pub(super) fn new(settings: AppSettings, path: PathBuf) -> Self {
        Self {
            inner: Arc::new(SettingsServiceInner {
                current: RwLock::new(settings),
                path,
                write: Mutex::new(()),
            }),
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.inner.path
    }

    /// 当前界面语言：每次读取都按「设置偏好 + 当前系统语言」重新解析，所以系统语言
    /// 改变后下一次读取（打开设置读取快照时同步刷新托盘、保存设置时刷新托盘、重启）就生效，
    /// 不必保存设置。
    pub(crate) fn resolved_locale(&self) -> Locale {
        let language = self
            .inner
            .current
            .read()
            .map(|settings| settings.language.clone())
            .unwrap_or_default();
        resolve_locale(&language, system_locale().as_deref())
    }

    pub(super) fn read(&self) -> Result<AppSettings, AppError> {
        self.inner
            .current
            .read()
            .map(|settings| settings.clone())
            .map_err(|_| AppError::internal(keys::errors::app::settings::service::READ))
    }

    pub(super) fn read_with<T>(
        &self,
        reader: impl FnOnce(&AppSettings) -> T,
    ) -> Result<T, AppError> {
        self.inner
            .current
            .read()
            .map(|settings| reader(&settings))
            .map_err(|_| AppError::internal(keys::errors::app::settings::service::READ))
    }

    pub(crate) fn update(
        &self,
        expected_revision: Option<u64>,
        patch: impl FnOnce(&mut AppSettings) -> Result<(), AppError>,
    ) -> Result<AppSettings, AppError> {
        let _writing = self
            .inner
            .write
            .lock()
            .map_err(|_| AppError::internal(keys::errors::app::settings::service::UPDATE))?;
        let current = self
            .inner
            .current
            .read()
            .map(|settings| settings.clone())
            .map_err(|_| AppError::internal(keys::errors::app::settings::service::READ))?;
        if expected_revision.is_some_and(|expected| expected != current.revision) {
            return Err(AppError::settings_conflict(
                keys::errors::app::settings::service::SETTINGS_CONFLICT,
            ));
        }
        let mut next = current.clone();
        patch(&mut next)?;
        next.revision = current.revision.saturating_add(1);
        write_json_atomic(&self.inner.path, &next)?;
        *self
            .inner
            .current
            .write()
            .map_err(|_| AppError::internal(keys::errors::app::settings::service::READ))? =
            next.clone();
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::Arc};

    use super::*;
    use crate::app::settings::model::load_settings;
    use crate::error::ErrorCode;

    #[test]
    fn settings_updates_use_revision_cas_and_bump_the_counter() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let initial = AppSettings::default();
        write_json_atomic(&path, &initial).unwrap();
        let service = SettingsService::new(initial, path.clone());

        let saved = service
            .update(Some(0), |settings| {
                settings.theme = "dark".into();
                Ok(())
            })
            .unwrap();
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.theme, "dark");

        let conflict = service
            .update(Some(0), |settings| {
                settings.theme = "light".into();
                Ok(())
            })
            .unwrap_err();
        assert_eq!(conflict.code(), ErrorCode::SettingsConflict);
        assert!(conflict.retryable());

        // 冲突不得覆盖文件或内存中的较新设置。
        let (loaded, warning) = load_settings(&path);
        assert!(warning.is_none());
        assert_eq!(loaded.theme, "dark");
        assert_eq!(loaded.revision, 1);
        assert_eq!(service.read().unwrap().theme, "dark");
    }

    #[test]
    fn concurrent_settings_saves_allow_exactly_one_cas_winner() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let initial = AppSettings::default();
        write_json_atomic(&path, &initial).unwrap();
        let service = Arc::new(SettingsService::new(initial, path.clone()));
        let barrier = Arc::new(std::sync::Barrier::new(2));

        let handles = (0..2)
            .map(|index| {
                let service = service.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    service
                        .update(Some(0), |settings| {
                            settings.theme = if index == 0 { "dark" } else { "light" }.into();
                            Ok(())
                        })
                        .map(|_| index)
                })
            })
            .collect::<Vec<_>>();
        let results = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>();

        let winners = results.iter().filter(|result| result.is_ok()).count();
        assert_eq!(winners, 1, "同一 revision 只能有一个写入者成功");
        let conflict = results
            .iter()
            .find_map(|result| result.as_ref().err())
            .expect("另一个写入者必须得到冲突");
        assert_eq!(conflict.code(), ErrorCode::SettingsConflict);

        let (loaded, warning) = load_settings(&path);
        assert!(warning.is_none());
        assert_eq!(loaded.revision, 1);
    }

    #[test]
    fn internal_patches_preserve_concurrent_fields_and_bump_revision() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let initial = AppSettings {
            theme: "dark".into(),
            ..AppSettings::default()
        };
        write_json_atomic(&path, &initial).unwrap();
        let service = SettingsService::new(initial, path.clone());

        // 托盘写入不携带期望 revision：直接在当前快照上打补丁，保留设置页已选的
        // 其他字段。
        let paused = service
            .update(None, |settings| {
                settings.pause_automatic_backups = true;
                Ok(())
            })
            .unwrap();
        assert!(paused.pause_automatic_backups);
        assert_eq!(paused.theme, "dark");
        assert_eq!(paused.revision, 1);

        // 基于旧 revision 的设置页保存必须得到冲突，而不是静默覆盖托盘改动。
        let conflict = service
            .update(Some(0), |settings| {
                settings.theme = "light".into();
                Ok(())
            })
            .unwrap_err();
        assert_eq!(conflict.code(), ErrorCode::SettingsConflict);
    }

    #[test]
    fn language_preference_updates_the_resolved_locale_with_the_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let initial = AppSettings {
            language: "zh-CN".into(),
            ..AppSettings::default()
        };
        write_json_atomic(&path, &initial).unwrap();
        let service = SettingsService::new(initial, path);

        assert_eq!(service.resolved_locale(), Locale::ZhCn);
        service
            .update(None, |settings| {
                settings.language = "en-US".into();
                Ok(())
            })
            .unwrap();
        assert_eq!(service.resolved_locale(), Locale::EnUs);
        // 失败写入不改变已解析的语言。
        let error = service
            .update(None, |settings| {
                settings.language = "zh-CN".into();
                Err(AppError::invalid_input(
                    keys::errors::app::settings::service::INVALID_THEME,
                ))
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidInput);
        assert_eq!(service.resolved_locale(), Locale::EnUs);
    }

    #[test]
    fn a_failed_settings_patch_leaves_memory_and_file_untouched() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let initial = AppSettings::default();
        write_json_atomic(&path, &initial).unwrap();
        let before = fs::read(&path).unwrap();
        let service = SettingsService::new(initial, path.clone());

        let error = service
            .update(Some(0), |_| {
                Err(AppError::invalid_input(
                    keys::errors::app::settings::service::INVALID_THEME,
                ))
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidInput);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(service.read().unwrap().revision, 0);
    }
}
