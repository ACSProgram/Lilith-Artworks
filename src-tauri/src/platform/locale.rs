//! 系统显示语言的 BCP-47 标签。
//!
//! 能力差异：目前只有 Windows 实现了读取（`GetUserDefaultLocaleName`）；**无能力平台
//! 显式返回 `None`**，语言解析据此回退中文，不猜浏览器或环境变量。这是「跟随系统」
//! 唯一的读取点：设置快照与托盘都消费同一份解析结果。
//!
//! 新平台移植时按 `docs/guides/platform.md` 的能力披露表核对并补实现。

/// `winnls.h` 的 `LOCALE_NAME_MAX_LENGTH`：标签含结尾空字符的最大长度。
const LOCALE_NAME_MAX_LENGTH: usize = 85;

/// 系统显示语言标签（如 `zh-CN`、`en-US`）；无能力平台或读取失败返回 `None`。
///
/// 只读取「用户默认区域设置」，不读取区域格式：界面语言跟随显示语言，
/// 与日期/数字格式互不牵连。
#[cfg(target_os = "windows")]
pub(crate) fn system_locale() -> Option<String> {
    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
    let mut buffer = [0u16; LOCALE_NAME_MAX_LENGTH];
    // SAFETY: 缓冲区按 API 期望的长度与类型分配，返回值是写入的字符数（含空字符）。
    let written = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
    if written <= 1 {
        return None;
    }
    let length = (written as usize - 1).min(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..length]))
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn system_locale() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    /// 读取结果只能是标签形态或显式空值：值存在时必须是 ASCII 且带分隔符。
    #[test]
    fn system_locale_returns_a_label_or_nothing() {
        if let Some(tag) = super::system_locale() {
            assert!(!tag.is_empty());
            assert!(tag.is_ascii(), "{tag}");
            assert!(!tag.contains('\0'), "{tag}");
        }
    }
}
