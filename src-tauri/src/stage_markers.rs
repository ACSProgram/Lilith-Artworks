//! 无头入口交互检查点的稳定阶段 id。
//!
//! 这些 id 是压力测试协议的一部分，固定为 ASCII，不进文案表；展示文案调整不影响
//! 测试定位。产品代码里的检查点调用点与 `headless.rs` 共用同一组常量，避免字符串
//! 漂移。进度驱动的 `stage` 行不使用这里的常量，直接使用进度 `UiKey`。
//!
//! 只服务无头检查点的常量随 `headless` 特性一起编译：普通构建里没有调用点，
//! 留着只会被判成死代码。

/// 「事务已 BEGIN、INSERT 已写、尚未 COMMIT」的强杀/取消标记点。
#[cfg(feature = "headless")]
pub(crate) const STAGE_COMMIT_UNCOMMITTED: &str = "commit.uncommitted";
/// 认证发布：渲染前的取消检查点。
pub(crate) const STAGE_AUTH_RENDER: &str = "auth.render";
/// 认证发布：JPEG 编码前的取消检查点。
pub(crate) const STAGE_AUTH_ENCODE: &str = "auth.encode";
/// 认证发布：C2PA 签名前的取消检查点。
pub(crate) const STAGE_AUTH_SIGN: &str = "auth.sign";
/// 根库投影已写入、作品库待处理行尚未删除。
#[cfg(feature = "headless")]
pub(crate) const STAGE_PROJECTION_AFTER_APPLY: &str = "projection.after-apply";
/// 作品库待处理行已删除、根库脏标记尚未清除。
#[cfg(feature = "headless")]
pub(crate) const STAGE_PROJECTION_BEFORE_CLEAR: &str = "projection.before-clear";
