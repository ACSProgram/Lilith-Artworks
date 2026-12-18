//! 升级故障注入点。
//!
//! 只服务于测试：发布构建里 [`hit`] 恒为 `Ok(())`，调用点都是一次立即返回，由编译器
//! 内联消除。注入点按名称匹配、只在当前线程生效，因此并行测试互不影响；同一轮升级里
//! 命中后调用方立即返回错误，不需要第二次命中。
//!
//! 这些点覆盖计划 §11.2 的中断矩阵。注入返回错误而不是 `panic`：执行器在每一步之前
//! 都已经把状态写进 `state.json`，返回错误与进程被强杀在磁盘上留下同一个中间态——
//! 差别只有维护租约会在展开时被释放，租约过期接管由 `repository_lock` 自己的测试覆盖。

#[cfg(test)]
use crate::error::keys;
use crate::error::AppError;
#[cfg(test)]
use std::cell::Cell;

/// 只读探测与指纹完成、进入磁盘预检之前。
pub(crate) const AFTER_PROBE: &str = "after-probe";
/// 磁盘预检通过、创建暂存目录之前。
pub(crate) const AFTER_DISK_CHECK: &str = "after-disk-check";
/// 拆库迁移逐作品回调中。
pub(crate) const DURING_SPLIT: &str = "during-split";
/// 拆库与其校验完成、状态文件写入之前。
pub(crate) const AFTER_SPLIT: &str = "after-split";
/// 作品库移动循环中：每移动并记录一个作品库后命中。
pub(crate) const DURING_MOVE: &str = "during-move";
/// 作品库全部就位、根库替换之前。
pub(crate) const BEFORE_REPLACE: &str = "before-replace";
/// 模拟 `ReplaceFileW` 失败：不执行替换，按提交失败处理。
pub(crate) const REPLACE_FAILS: &str = "replace-fails";
/// 根库已经替换成功、状态与完成标记尚未写入（强杀窗口）。
pub(crate) const AFTER_REPLACE: &str = "after-replace";
/// 自检中。
pub(crate) const SELF_CHECK: &str = "self-check";
/// 回退删除已移动作品库的中途。
pub(crate) const DURING_ROLLBACK: &str = "during-rollback";
/// 自检通过后清理暂存的中途。
pub(crate) const DURING_CLEANUP: &str = "during-cleanup";

#[cfg(test)]
thread_local! {
    static ARMED: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// 注入守卫：存活期间当前线程的 [`hit`] 在指定点失败，离开作用域（含 panic 展开）时清除。
#[cfg(test)]
pub(crate) struct Armed;

#[cfg(test)]
impl Drop for Armed {
    fn drop(&mut self) {
        ARMED.with(|armed| armed.set(None));
    }
}

/// 让当前线程在指定注入点失败。测试用返回值持有到用例结束。
#[cfg(test)]
pub(crate) fn arm(point: &'static str) -> Armed {
    ARMED.with(|armed| armed.set(Some(point)));
    Armed
}

/// 命中注入点时返回错误；否则继续执行。
pub(crate) fn hit(point: &'static str) -> Result<(), AppError> {
    #[cfg(test)]
    {
        if ARMED.with(|armed| armed.get()) == Some(point) {
            return Err(
                AppError::internal(keys::errors::library::upgrade::fault::HIT)
                    .with_param("point", point),
            );
        }
    }
    let _ = point;
    Ok(())
}
