use std::{
    cmp::Ordering as CmpOrdering,
    collections::{BinaryHeap, HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use serde::Serialize;
use tauri::AppHandle;

use crate::error::{keys, AppError};
use crate::i18n::{UiKey, UiText};
use crate::{
    app::{
        command_runtime::{OperationId, SharedEventSink},
        scheduling::{ConcurrencyLevel, TaskKind, TaskTier},
    },
    cancel::CancelToken,
};

use super::{BackupRuntimeStatus, BackupRuntimeTask};

/// 当前占用共享运行锁的任务类型。
///
/// 前端据此区分"用户触发的关键操作"与"后台低优先级任务"，取消路由也据此判断
/// 前台命令请求让位时能否取消当前任务。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum BackupTaskKind {
    /// 调度器发起的到期自动备份。
    AutomaticBackup,
    /// 调度器发起的空闲链路校验。
    IdleVerify,
    /// 用户触发的前台命令。
    UserOperation,
}

impl BackupTaskKind {
    /// 后台任务可以让位于前台命令；前台任务只能由用户主动取消。
    fn is_background(self) -> bool {
        matches!(self, Self::AutomaticBackup | Self::IdleVerify)
    }
}

#[derive(Clone, Default)]
pub(crate) struct BackupState {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Inner {
    /// 串行化全仓/跨作品写任务。作品级写者改走 `artwork_locks`，不同作品可并行。
    operation_lock: Mutex<()>,
    /// 作品级操作锁：同一作品串行，不同作品互不阻塞。
    artwork_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    runtime: Mutex<BackupRuntimeStatus>,
    /// 当前活跃的任务。每个任务拥有独立 OperationId 与取消令牌；
    /// `cancel_background` 只取消其中的后台任务，不会误伤前台操作。
    active_tasks: Mutex<Vec<ActiveTask>>,
    /// 已开始执行、可能还挂在长任务配额队列里的命令。长任务的配额等待发生在任务
    /// 登记之前，定向取消必须先落在这些 ID 上，登记时再兑现。
    operations: Mutex<OperationRegistry>,
    /// 有界长任务池：并发上限由并发档位决定，每个作品同一时刻最多一个活动长任务。
    long_pool: Mutex<LongPoolState>,
    long_wake: Condvar,
    /// 长任务并发上限；由 `set_concurrency_level` 更新。已运行的任务不被打断。
    long_limit: AtomicUsize,
    /// 当前并发档位的完整预算，供空闲校验与 outbox 重放读取。
    budget: Mutex<crate::app::scheduling::TaskBudget>,
    shutting_down: AtomicBool,
    /// 主窗口当前是否处于「隐藏或最小化」。由原生窗口事件在主线程更新，调度器
    /// 只读取该原子值——避免后台线程跨线程查询窗口状态，也避免退出时与窗口
    /// 事件循环互相等待。
    window_idle: AtomicBool,
    /// 手动提交优先：记录有待处理手动提交请求的分支 ID，调度器据此延后
    /// 这些分支的自动备份，避免自动任务抢在手动提交之前占据共享运行锁。
    manual_pending: Mutex<HashSet<String>>,
    /// 正在等待共享运行锁的前台长命令数量。调度器据此在候选选择与取得运行锁后
    /// 让位，避免后台任务在前台意图到达后仍抢先取锁。
    foreground_waiting: AtomicUsize,
    /// 主界面当前查看的作品 ID。前台作品的交互与长任务优先取长任务配额；
    /// 没有打开作品时为 `None`。
    foreground_artwork: Mutex<Option<String>>,
    /// 每条分支上一次成功检查的耗时。调度器据此把实际间隔放宽到
    /// `max(设置的间隔, 2 × 上次耗时)`，避免一次检查比间隔还长时连续满负荷。
    /// 只存在内存里：重启后第一轮按名义间隔跑。
    check_elapsed: Mutex<HashMap<String, Duration>>,
    /// 空闲校验按作品轮转的游标：上一批最后处理过的作品 ID。只存在内存里，
    /// 重启后从排序最靠前的作品开始，不影响正确性。
    idle_verify_cursor: Mutex<Option<String>>,
    /// 作品根不可达的分支及其进程内退避截止时刻。只影响候选排序，不写分支记录：
    /// 盘插回来后截止一到就按正常周期恢复；重启后清空（不可达是运行期事实）。
    unavailable_until: Mutex<HashMap<String, i64>>,
    scheduler_signal: Mutex<SchedulerSignal>,
    scheduler_wake: Condvar,
    scheduler_handle: Mutex<Option<JoinHandle<()>>>,
}

/// 作品级不可达退避在 `unavailable_until` 表里的键：与分支 ID 共享同一张表，
/// 用前缀区分，避免 UUID 撞键。
fn artwork_backoff_key(artwork_id: &str) -> String {
    format!("artwork:{artwork_id}")
}

/// 长任务池的一个等待者。`Ord` 反向实现：优先级高（数值小）者先出堆，同级按
/// 登记顺序先到先得。
#[derive(Debug, Clone, Copy)]
struct PoolWaiter {
    priority: u8,
    ticket: u64,
}

impl PartialEq for PoolWaiter {
    fn eq(&self, other: &Self) -> bool {
        self.priority == other.priority && self.ticket == other.ticket
    }
}

impl Eq for PoolWaiter {}

impl PartialOrd for PoolWaiter {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for PoolWaiter {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        other
            .priority
            .cmp(&self.priority)
            .then_with(|| other.ticket.cmp(&self.ticket))
    }
}

#[derive(Default)]
struct LongPoolState {
    active: usize,
    /// 正在持有配额的作品键；`__global__` 表示全仓长任务。
    active_scopes: HashSet<String>,
    waiters: BinaryHeap<PoolWaiter>,
    next_ticket: u64,
}

/// 已开始执行的命令与它们在任务登记之前收到的定向取消。
///
/// 长命令的锁序是「配额 → 作品/仓库锁 → 登记任务」，而按 ID 的取消只能翻已登记
/// 任务的令牌。队列里的取消请求先记在这里：配额等待读它（排队期间即可退出），
/// 任务登记时再落到该任务自己的令牌上，避免前后两个窗口都丢掉取消。
#[derive(Default)]
struct OperationRegistry {
    /// 已经开始、尚未结束的命令 ID。
    opening: HashSet<String>,
    /// 在任务登记之前到达的定向取消。
    pending_cancels: HashSet<String>,
}

/// 命令在场的 RAII 登记：命令开始即登记，离开作用域时撤销——正常结束、提前返回
/// 与 panic 都覆盖，不会把 ID 留在 `opening` 里。
///
/// 长命令可能先排在长任务配额队列里，这段等待期还没有任务可翻令牌，定向取消靠
/// 这条登记找到落点；未兑现的排队期取消随登记一起清掉，不留给可能复用的 ID。
pub(crate) struct OperationPresence {
    state: BackupState,
    operation_id: String,
}

impl Drop for OperationPresence {
    fn drop(&mut self) {
        if let Ok(mut operations) = self.state.inner.operations.lock() {
            operations.opening.remove(&self.operation_id);
            operations.pending_cancels.remove(&self.operation_id);
        }
    }
}

const GLOBAL_LONG_SCOPE: &str = "__global__";
/// 长任务排队上限。前台命令可以等几分钟，但不能无限挂起。
const LONG_TASK_WAIT: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
enum TaskScope {
    Global,
    Artwork(String),
}

impl TaskScope {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Artwork(_) => "artwork",
        }
    }

    fn artwork_id(&self) -> Option<&str> {
        match self {
            Self::Global => None,
            Self::Artwork(id) => Some(id),
        }
    }

    fn key(&self) -> String {
        match self {
            Self::Global => GLOBAL_LONG_SCOPE.to_owned(),
            Self::Artwork(id) => id.clone(),
        }
    }
}

struct ActiveTask {
    operation_id: String,
    kind: BackupTaskKind,
    task_kind: TaskKind,
    tier: TaskTier,
    scope: TaskScope,
    branch_id: Option<String>,
    cancel: CancelToken,
    started_ms: i64,
    operation: Option<String>,
    progress_label: Option<UiText>,
    progress_current: u64,
    progress_total: u64,
}

#[derive(Default)]
struct SchedulerSignal {
    stop: bool,
    generation: u64,
}

impl BackupState {
    pub(crate) fn set_automatic_scheduling(&self, enabled: bool) {
        if let Ok(mut runtime) = self.inner.runtime.lock() {
            runtime.automatic_scheduling = enabled;
        }
    }

    pub(crate) fn begin_manual_request(&self, branch_id: &str) {
        if let Ok(mut pending) = self.inner.manual_pending.lock() {
            pending.insert(branch_id.to_owned());
        }
    }

    pub(crate) fn end_manual_request(&self, branch_id: &str) {
        if let Ok(mut pending) = self.inner.manual_pending.lock() {
            pending.remove(branch_id);
        }
    }

    pub(crate) fn manual_pending(&self, branch_id: &str) -> bool {
        self.inner
            .manual_pending
            .lock()
            .map(|pending| pending.contains(branch_id))
            .unwrap_or(false)
    }

    /// 登记一条刚开始执行的命令。它让定向取消在任务登记之前也有落点：长命令可能
    /// 还在长任务配额队列里，此时 `operation_cancelled` 只能靠这里的记录作答。
    /// 返回的守卫在命令结束时撤销登记。
    pub(crate) fn begin_operation(&self, operation_id: &str) -> OperationPresence {
        if let Ok(mut operations) = self.inner.operations.lock() {
            operations.opening.insert(operation_id.to_owned());
        }
        OperationPresence {
            state: self.clone(),
            operation_id: operation_id.to_owned(),
        }
    }

    /// 空闲校验按作品轮转的游标：上一批最后处理过的作品。
    pub(crate) fn idle_verify_cursor(&self) -> Option<String> {
        self.inner
            .idle_verify_cursor
            .lock()
            .ok()
            .and_then(|cursor| cursor.clone())
    }

    pub(crate) fn set_idle_verify_cursor(&self, artwork_id: Option<&str>) {
        if let Ok(mut cursor) = self.inner.idle_verify_cursor.lock() {
            *cursor = artwork_id.map(str::to_owned);
        }
    }

    /// 是否存在任意分支待处理的手动提交。空闲校验据此整体让位：用户正在主动
    /// 提交时不与之争抢运行锁。
    pub(crate) fn any_manual_pending(&self) -> bool {
        self.inner
            .manual_pending
            .lock()
            .map(|pending| !pending.is_empty())
            .unwrap_or(false)
    }

    /// 登记一个正在等待共享运行锁的前台命令。
    ///
    /// 计数器由 `ForegroundWait::release` 在取得运行锁后递减，因此它只反映"仍在
    /// 排队"的前台命令，不包含已经取得锁正在执行的命令。调度器读它来决定让位。
    pub(crate) fn begin_foreground_wait(&self) -> ForegroundWait {
        self.inner.foreground_waiting.fetch_add(1, Ordering::SeqCst);
        ForegroundWait {
            state: self.clone(),
            active: true,
        }
    }

    pub(crate) fn foreground_waiting(&self) -> usize {
        self.inner.foreground_waiting.load(Ordering::SeqCst)
    }

    /// 更新主界面当前查看的作品。原子替换；切换作品时旧作品的后台任务继续运行，
    /// 只影响之后取配额时的优先级。
    pub(crate) fn set_foreground_artwork(&self, artwork_id: Option<String>) {
        if let Ok(mut current) = self.inner.foreground_artwork.lock() {
            *current = artwork_id;
        }
    }

    fn is_foreground_artwork(&self, artwork_id: Option<&str>) -> bool {
        let Some(artwork_id) = artwork_id else {
            return false;
        };
        self.inner
            .foreground_artwork
            .lock()
            .map(|current| current.as_deref() == Some(artwork_id))
            .unwrap_or(false)
    }

    /// 记录一次成功检查的耗时。失败、取消与让位不计入：失败走分支自己的
    /// 退避，让位与取消没有产生一次真正的检查。
    pub(crate) fn record_check_elapsed(&self, branch_id: &str, elapsed: Duration) {
        if let Ok(mut costs) = self.inner.check_elapsed.lock() {
            costs.insert(branch_id.to_owned(), elapsed);
        }
    }

    /// 把作品根不可达的分支推迟到 `until`：期间不参与到期选择，也不改它的周期与
    /// 失败状态；盘插回来后仍按原周期恢复。只作用于本进程，不写分支失败，也不
    /// 推进 `retry_at`。
    pub(crate) fn defer_unavailable_branch(&self, branch_id: &str, until: i64) {
        if let Ok(mut deferred) = self.inner.unavailable_until.lock() {
            deferred.insert(branch_id.to_owned(), until);
        }
    }

    /// 分支的进程内退避截止时刻。已过期的条目顺手清掉，避免长期插拔留下旧键。
    pub(crate) fn unavailable_until(&self, branch_id: &str, now: i64) -> Option<i64> {
        let mut deferred = self.inner.unavailable_until.lock().ok()?;
        match deferred.get(branch_id).copied() {
            Some(until) if until > now => Some(until),
            Some(_) => {
                deferred.remove(branch_id);
                None
            }
            None => None,
        }
    }

    /// 把作品根不可达的**作品**推迟到 `until`：空闲校验在窗口内不再为它开库。
    /// 按作品退避（键加前缀，与分支同级共用同一张进程内表），不与分支键冲突。
    pub(crate) fn defer_unavailable_artwork(&self, artwork_id: &str, until: i64) {
        if let Ok(mut deferred) = self.inner.unavailable_until.lock() {
            deferred.insert(artwork_backoff_key(artwork_id), until);
        }
    }

    /// 作品的进程内退避截止时刻。已过期的条目顺手清掉。
    pub(crate) fn unavailable_until_artwork(&self, artwork_id: &str, now: i64) -> Option<i64> {
        let mut deferred = self.inner.unavailable_until.lock().ok()?;
        let key = artwork_backoff_key(artwork_id);
        match deferred.get(&key).copied() {
            Some(until) if until > now => Some(until),
            Some(_) => {
                deferred.remove(&key);
                None
            }
            None => None,
        }
    }

    pub(crate) fn check_elapsed(&self, branch_id: &str) -> Option<Duration> {
        self.inner
            .check_elapsed
            .lock()
            .ok()
            .and_then(|costs| costs.get(branch_id).copied())
    }

    /// 低优先级后台任务（空闲校验）的让位判定：有前台命令在等锁或有待处理的
    /// 手动提交时，立即停止当前轮次且不写结果。
    pub(crate) fn should_yield_background(&self) -> bool {
        self.foreground_waiting() > 0 || self.any_manual_pending()
    }

    /// 应用是否已进入退出流程。供**还未登记任务**的等待者（写入闸门排队）判断
    /// 是否应当提前结束等待：此时没有属于自己的任务令牌可读。
    pub(crate) fn shutting_down(&self) -> bool {
        self.inner.shutting_down.load(Ordering::SeqCst)
    }

    /// 请求正在运行的后台任务让位；前台任务不受影响，仍只能由 `request_cancel`
    /// 取消。返回是否实际发出了取消请求。
    pub(crate) fn cancel_background(&self) -> Result<bool, AppError> {
        let active =
            self.inner.active_tasks.lock().map_err(|_| {
                AppError::internal(keys::errors::backup::runtime::CANCEL_BACKGROUND)
            })?;
        let mut cancelled = false;
        for task in active.iter().filter(|task| task.kind.is_background()) {
            task.cancel.cancel();
            cancelled = true;
        }
        Ok(cancelled)
    }

    /// 设置长任务并发档位。已运行的任务不被打断，只影响后续取配额。
    pub(crate) fn set_concurrency_level(&self, level: ConcurrencyLevel) {
        self.inner
            .long_limit
            .store(level.long_task_limit(), Ordering::SeqCst);
        if let Ok(mut budget) = self.inner.budget.lock() {
            *budget = level.budget();
        }
        self.inner.long_wake.notify_all();
    }

    pub(crate) fn budget(&self) -> crate::app::scheduling::TaskBudget {
        self.inner
            .budget
            .lock()
            .map(|budget| *budget)
            .unwrap_or_default()
    }

    pub(crate) fn long_task_queue_length(&self) -> usize {
        self.inner
            .long_pool
            .lock()
            .map(|pool| pool.waiters.len())
            .unwrap_or(0)
    }

    /// 兼容既有测试与调度器：登记一个全仓任务（交互档）。
    #[allow(dead_code)] // 生产路径已通过 run_*_typed 登记；保留给测试与将来的直接登记。
    pub(crate) fn begin_task(
        &self,
        kind: BackupTaskKind,
        branch_id: Option<&str>,
    ) -> BackgroundTaskGuard {
        self.register_task(
            kind,
            TaskKind::Generic,
            TaskScope::Global,
            branch_id,
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)] // 任务身份、作用域与令牌按登记单元分组。
    fn register_task(
        &self,
        kind: BackupTaskKind,
        task_kind: TaskKind,
        scope: TaskScope,
        branch_id: Option<&str>,
        artwork_id: Option<&str>,
        operation_id: Option<&str>,
        task_cancel: Option<CancelToken>,
    ) -> BackgroundTaskGuard {
        let operation_id = operation_id
            .map(str::to_owned)
            .unwrap_or_else(|| OperationId::new().as_str().to_owned());
        // 后台任务（自动备份、空闲校验）登记自己的令牌：它们的取消只来自
        // `cancel_background` 与 `request_cancel(Some(id))`，不读全局「有没有任何
        // 任务被取消」，因此取消一个前台操作不会连带中止另一个作品的后台任务。
        let cancel = task_cancel.unwrap_or_else(CancelToken::standalone);
        // 排队期间收到的定向取消在这里兑现：登记与取消之间不再有丢窗口。
        let pending = self
            .inner
            .operations
            .lock()
            .map(|mut operations| operations.pending_cancels.remove(&operation_id))
            .unwrap_or(false);
        if pending {
            cancel.cancel();
        }
        if let Ok(mut active) = self.inner.active_tasks.lock() {
            active.push(ActiveTask {
                operation_id: operation_id.clone(),
                kind,
                task_kind,
                tier: task_kind.tier(),
                scope,
                branch_id: branch_id.map(str::to_owned),
                cancel: cancel.clone(),
                started_ms: crate::storage::now_ms().unwrap_or(0),
                operation: None,
                progress_label: None,
                progress_current: 0,
                progress_total: 0,
            });
            self.refresh_runtime_locked(&active);
        }
        log::debug!(
            "task started: operation_id={operation_id}, kind={kind:?}, task={}, artwork={}",
            task_kind.as_str(),
            artwork_id.unwrap_or("")
        );
        BackgroundTaskGuard {
            state: self.clone(),
            operation_id,
            #[cfg(test)]
            cancel,
            completed: false,
        }
    }

    fn finish_task(&self, operation_id: &str) {
        if let Ok(mut active) = self.inner.active_tasks.lock() {
            active.retain(|task| task.operation_id != operation_id);
            self.refresh_runtime_locked(&active);
        }
        log::debug!("task finished: operation_id={operation_id}");
    }

    /// 按当前活跃任务重建运行状态。
    ///
    /// 状态列表是并发调度的唯一可观测面：每条任务带作用域、作品、种类、进度与
    /// 开始时间；`busy` / `activeBranchId` / `taskKind` 等旧字段保留，取第一条
    /// 任务，避免已有前端一次性失效。
    fn refresh_runtime_locked(&self, active: &[ActiveTask]) {
        let queue_length = self.long_task_queue_length();
        let Ok(mut runtime) = self.inner.runtime.lock() else {
            return;
        };
        if active.is_empty() {
            let scheduling = runtime.automatic_scheduling;
            let completion_revision = runtime.completion_revision.wrapping_add(1);
            *runtime = BackupRuntimeStatus {
                automatic_scheduling: scheduling,
                completion_revision,
                queue_length,
                ..Default::default()
            };
            return;
        }
        let mut tasks = active
            .iter()
            .map(|task| BackupRuntimeTask {
                operation_id: task.operation_id.clone(),
                scope: task.scope.as_str().to_owned(),
                artwork_id: task.scope.artwork_id().map(str::to_owned),
                task_kind: task.kind,
                kind: task.task_kind.as_str().to_owned(),
                repository_maintenance: task.scope.as_str() == "global"
                    && task.task_kind.is_repository_maintenance(),
                tier: task.tier,
                operation: task.operation.clone(),
                progress_label: task.progress_label.clone(),
                progress_current: task.progress_current,
                progress_total: task.progress_total,
                started_ms: task.started_ms,
            })
            .collect::<Vec<_>>();
        tasks.sort_by_key(|task| task.started_ms);
        let first = active.first();
        runtime.busy = true;
        runtime.active_count = active.len();
        runtime.queue_length = queue_length;
        runtime.task_kind = first.map(|task| task.kind);
        runtime.active_branch_id = first.and_then(|task| task.branch_id.clone());
        runtime.operation = first
            .and_then(|task| task.operation.clone())
            .or_else(|| (active.len() > 1).then(|| "background".to_owned()));
        runtime.progress_label = first.and_then(|task| task.progress_label.clone());
        runtime.progress_current = first.map_or(0, |task| task.progress_current);
        runtime.progress_total = first.map_or(0, |task| task.progress_total);
        runtime.tasks = tasks;
    }

    /// 前台长命令入口：先登记等待并请求后台任务让位，再取长任务配额。
    ///
    /// 全仓作用域；作品级长任务用 [`Self::run_long_task_typed`]。
    #[cfg(test)]
    pub(crate) fn run_foreground<T>(
        &self,
        branch_id: Option<&str>,
        operation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        self.run_foreground_typed(branch_id, operation)
    }

    /// typed 版本的测试兼容入口：保留 `ExclusiveRunError` 而不是退化成字符串。
    /// 生产调用方都走带 operation id 的入口。
    #[cfg(test)]
    pub(crate) fn run_foreground_typed<T>(
        &self,
        branch_id: Option<&str>,
        operation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        self.run_foreground_typed_with_operation_id(None, branch_id, operation)
    }

    pub(crate) fn run_foreground_typed_with_operation_id<T>(
        &self,
        operation_id: Option<&str>,
        branch_id: Option<&str>,
        operation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let mut waiting = self.begin_foreground_wait();
        let _ = self.cancel_background();
        self.run_foreground_after_wait_with_operation_id(
            operation_id,
            branch_id,
            &mut waiting,
            operation,
        )
    }

    /// 调用方已经登记过前台等待（`begin_foreground_wait` + `cancel_background`）
    /// 时的入口。
    pub(crate) fn run_foreground_after_wait_with_operation_id<T>(
        &self,
        operation_id: Option<&str>,
        branch_id: Option<&str>,
        waiting: &mut ForegroundWait,
        operation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        self.run_task_typed(
            branch_id,
            None,
            BackupTaskKind::UserOperation,
            TaskKind::Generic,
            Some(waiting),
            None,
            operation_id,
            None,
            operation,
        )
    }

    /// 作品级长任务（恢复、精简、检查点、发布签名等）。`artwork_id` 为 `None`
    /// 时按全仓/跨作品长任务处理。`wait_cancel` 让排队中的长任务也能被用户取消。
    ///
    /// 生产调用方都带 operation id（[`Self::run_long_task_typed_with_operation_id`]）；
    /// 这个入口留给测试与不需要 ID 的调用。
    #[allow(dead_code)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_long_task_typed<T>(
        &self,
        branch_id: Option<&str>,
        artwork_id: Option<&str>,
        kind: BackupTaskKind,
        task_kind: TaskKind,
        waiting: Option<&mut ForegroundWait>,
        wait_cancel: Option<&CancelToken>,
        operation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        self.run_long_task_typed_with_operation_id(
            None,
            branch_id,
            artwork_id,
            kind,
            task_kind,
            waiting,
            wait_cancel,
            None,
            operation,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_long_task_typed_with_operation_id<T>(
        &self,
        operation_id: Option<&str>,
        branch_id: Option<&str>,
        artwork_id: Option<&str>,
        kind: BackupTaskKind,
        task_kind: TaskKind,
        waiting: Option<&mut ForegroundWait>,
        wait_cancel: Option<&CancelToken>,
        task_cancel: Option<CancelToken>,
        operation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        self.run_task_typed(
            branch_id,
            artwork_id,
            kind,
            task_kind,
            waiting,
            wait_cancel,
            operation_id,
            task_cancel,
            operation,
        )
    }

    /// 后台任务入口（自动备份、空闲校验）：登记时使用调用方自己的令牌，闭包也拿到
    /// 同一个令牌。后台任务因此只观察「自己是否被要求让位」，不读全仓的取消状态。
    pub(crate) fn run_background_task_typed<T>(
        &self,
        branch_id: Option<&str>,
        artwork_id: Option<&str>,
        kind: BackupTaskKind,
        task_kind: TaskKind,
        operation: impl FnOnce(CancelToken) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let cancel = CancelToken::standalone();
        let observed = cancel.clone();
        self.run_task_typed(
            branch_id,
            artwork_id,
            kind,
            task_kind,
            None,
            None,
            None,
            Some(cancel),
            move || operation(observed),
        )
    }

    #[cfg(test)]
    pub(crate) fn run_exclusive<T>(
        &self,
        branch_id: Option<&str>,
        kind: BackupTaskKind,
        operation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        self.run_exclusive_typed(branch_id, kind, operation)
    }

    /// typed 版本的测试兼容入口；生产调用方都走带 operation id 的入口。
    #[cfg(test)]
    pub(crate) fn run_exclusive_typed<T>(
        &self,
        branch_id: Option<&str>,
        kind: BackupTaskKind,
        operation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        self.run_exclusive_typed_with_operation_id(None, branch_id, kind, operation)
    }

    pub(crate) fn run_exclusive_typed_with_operation_id<T>(
        &self,
        operation_id: Option<&str>,
        branch_id: Option<&str>,
        kind: BackupTaskKind,
        operation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        self.run_task_typed(
            branch_id,
            None,
            kind,
            TaskKind::Generic,
            None,
            None,
            operation_id,
            None,
            operation,
        )
    }

    /// 作品级交互写：同一作品串行，不同作品并行；不占长任务配额。
    pub(crate) fn run_interactive_typed<T>(
        &self,
        operation_id: Option<&str>,
        branch_id: Option<&str>,
        artwork_id: Option<&str>,
        kind: BackupTaskKind,
        task_kind: TaskKind,
        operation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        self.run_task_typed(
            branch_id,
            artwork_id,
            kind,
            task_kind,
            None,
            None,
            operation_id,
            None,
            operation,
        )
    }

    #[allow(clippy::too_many_arguments)] // 参数已按作用域、种类、取消与闭包分组。
    fn run_task_typed<T>(
        &self,
        branch_id: Option<&str>,
        artwork_id: Option<&str>,
        kind: BackupTaskKind,
        task_kind: TaskKind,
        foreground_wait: Option<&mut ForegroundWait>,
        wait_cancel: Option<&CancelToken>,
        operation_id: Option<&str>,
        task_cancel: Option<CancelToken>,
        operation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        if self.inner.shutting_down.load(Ordering::SeqCst) {
            return Err(AppError::shutting_down(keys::errors::common::SHUTTING_DOWN));
        }
        let scope = artwork_id
            .map(|id| TaskScope::Artwork(id.to_owned()))
            .unwrap_or(TaskScope::Global);
        // 长任务先取有界池配额；交互任务不占配额。排队期间同时观察应用退出与
        // 调用方自己的取消令牌。
        let _permit = if task_kind.tier() == TaskTier::Long {
            let wait_source = {
                let state = self.clone();
                let external = wait_cancel.cloned();
                move || {
                    state.shutting_down()
                        || external.as_ref().is_some_and(|token| token.is_cancelled())
                }
            };
            // 后台长任务（自动备份、空闲校验）按后台优先级排队；用户触发的长任务
            // 一律优先，前台作品的自动备份/校验也算前台意图。
            let background_kind = matches!(
                kind,
                BackupTaskKind::AutomaticBackup | BackupTaskKind::IdleVerify
            );
            let foreground = !background_kind || self.is_foreground_artwork(artwork_id);
            Some(
                self.acquire_long_permit(
                    &scope,
                    foreground,
                    &CancelToken::with_source(wait_source),
                )
                .map_err(|error| match error {
                    LongWaitError::ShuttingDown => {
                        AppError::shutting_down(keys::errors::common::SHUTTING_DOWN)
                    }
                    LongWaitError::Cancelled => {
                        AppError::cancelled(keys::errors::common::OPERATION_CANCELLED)
                    }
                    LongWaitError::TimedOut => {
                        AppError::busy(keys::errors::common::LONG_TASK_QUOTA_TIMEOUT)
                    }
                })?,
            )
        } else {
            None
        };

        let artwork_lock = match artwork_id {
            Some(id) => {
                let mut locks = self.inner.artwork_locks.lock().map_err(|_| {
                    AppError::internal(
                        keys::errors::backup::runtime::ARTWORK_OPERATION_LOCK_POISONED,
                    )
                })?;
                Some(
                    locks
                        .entry(id.to_owned())
                        .or_insert_with(|| Arc::new(Mutex::new(())))
                        .clone(),
                )
            }
            None => None,
        };
        let _artwork_guard = match &artwork_lock {
            Some(lock) => Some(lock.lock().map_err(|_| {
                AppError::internal(keys::errors::backup::runtime::ARTWORK_OPERATION_LOCK_POISONED)
            })?),
            None => None,
        };
        let _global_guard = if artwork_id.is_none() {
            Some(self.inner.operation_lock.lock().map_err(|_| {
                AppError::internal(keys::errors::backup::runtime::OPERATION_LOCK_POISONED)
            })?)
        } else {
            None
        };
        if self.inner.shutting_down.load(Ordering::SeqCst) {
            return Err(AppError::shutting_down(keys::errors::common::SHUTTING_DOWN));
        }
        // 已经取得运行锁，前台命令不再属于"等待中"，让调度器恢复正常调度。
        if let Some(waiting) = foreground_wait {
            waiting.release();
        }
        let task = self.register_task(
            kind,
            task_kind,
            scope,
            branch_id,
            artwork_id,
            operation_id,
            task_cancel,
        );
        let result = operation();
        task.complete();
        result
    }

    fn acquire_long_permit(
        &self,
        scope: &TaskScope,
        foreground: bool,
        cancel: &CancelToken,
    ) -> Result<LongTaskPermit, LongWaitError> {
        let scope_key = scope.key();
        let priority = if foreground { 0 } else { 1 };
        let mut pool = self
            .inner
            .long_pool
            .lock()
            .map_err(|_| LongWaitError::ShuttingDown)?;
        let ticket = pool.next_ticket;
        pool.next_ticket = pool.next_ticket.wrapping_add(1);
        pool.waiters.push(PoolWaiter { priority, ticket });
        let deadline = Instant::now() + LONG_TASK_WAIT;
        loop {
            if self.shutting_down() {
                remove_waiter(&mut pool.waiters, ticket);
                self.inner.long_wake.notify_all();
                return Err(LongWaitError::ShuttingDown);
            }
            let limit = self.inner.long_limit.load(Ordering::SeqCst).max(1);
            // 中/高档给前台/交互式长任务至少保留一个配额：后台长任务不能占满
            // 全部配额。低档只有一个配额，前台靠让位或排队取得，不单独预留。
            let admission_limit = if priority > 0 && limit > 1 {
                limit - 1
            } else {
                limit
            };
            let is_head = pool
                .waiters
                .peek()
                .is_some_and(|waiter| waiter.ticket == ticket);
            if is_head && pool.active < admission_limit && !pool.active_scopes.contains(&scope_key)
            {
                let _ = pool.waiters.pop();
                pool.active += 1;
                pool.active_scopes.insert(scope_key.clone());
                return Ok(LongTaskPermit {
                    state: self.clone(),
                    scope_key,
                });
            }
            // 只有真正需要排队时才把「调用方已取消」当作退出条件：已经开始前的
            // 取消仍交给业务闭包，由它给出与命令语义一致的取消文案。
            if cancel.is_cancelled() {
                remove_waiter(&mut pool.waiters, ticket);
                self.inner.long_wake.notify_all();
                return Err(LongWaitError::Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                remove_waiter(&mut pool.waiters, ticket);
                self.inner.long_wake.notify_all();
                return Err(LongWaitError::TimedOut);
            }
            let (next, _) = self
                .inner
                .long_wake
                .wait_timeout(pool, Duration::from_millis(100))
                .unwrap_or_else(|poison| poison.into_inner());
            pool = next;
        }
    }

    pub(crate) fn status(&self) -> Result<BackupRuntimeStatus, AppError> {
        self.inner
            .runtime
            .lock()
            .map(|value| value.clone())
            .map_err(|_| AppError::internal(keys::errors::backup::runtime::CANCEL_BACKGROUND))
    }

    /// 更新指定任务的进度；状态列表与旧的单槽字段同步刷新。
    pub(crate) fn report_progress(
        &self,
        operation_id: &str,
        operation: &str,
        key: UiKey,
        current: u64,
        total: u64,
    ) {
        if let Ok(mut active) = self.inner.active_tasks.lock() {
            for task in active
                .iter_mut()
                .filter(|task| task.operation_id == operation_id)
            {
                task.operation = Some(operation.into());
                task.progress_label = Some(UiText::keyed(key));
                task.progress_current = current.min(total);
                task.progress_total = total;
            }
            self.refresh_runtime_locked(&active);
        }
    }

    /// 调度器内部任务没有暴露 operation id：更新第一条活动任务（后台同一时刻
    /// 只有一个调度任务）。
    pub(crate) fn report_progress_untracked(
        &self,
        operation: &str,
        key: UiKey,
        current: u64,
        total: u64,
    ) {
        if let Ok(mut active) = self.inner.active_tasks.lock() {
            if let Some(task) = active.first_mut() {
                task.operation = Some(operation.into());
                task.progress_label = Some(UiText::keyed(key));
                task.progress_current = current.min(total);
                task.progress_total = total;
            }
            self.refresh_runtime_locked(&active);
        }
    }

    /// 定向取消：`Some(id)` 只取消该任务；`None` 取消全部（仅退出流程使用）。
    ///
    /// `Some(id)` 覆盖两个窗口：任务已登记则直接翻它的令牌；命令还挂在长任务配额
    /// 队列里（尚未登记）则先记下这次取消，配额等待与登记时各兑现一次。两个窗口
    /// 都不认识这个 ID 时返回 `false`（命令已经结束或 ID 不认识）。
    pub(crate) fn request_cancel(&self, operation_id: Option<&str>) -> Result<bool, AppError> {
        let cancelled_active = self.cancel_active_tasks(operation_id)?;
        let Some(id) = operation_id else {
            return Ok(cancelled_active);
        };
        if cancelled_active {
            return Ok(true);
        }
        {
            let mut operations = self.inner.operations.lock().map_err(|_| {
                AppError::internal(keys::errors::backup::runtime::CANCEL_BACKGROUND)
            })?;
            if !operations.opening.contains(id) {
                return Ok(false);
            }
            operations.pending_cancels.insert(id.to_owned());
        }
        // 任务登记可能恰好落在上面两次检查之间：再翻一次已登记任务的令牌。命中
        // 说明取消已经落到任务上，把待兑现记录收掉；没命中则由登记路径兑现。
        if self.cancel_active_tasks(Some(id))? {
            if let Ok(mut operations) = self.inner.operations.lock() {
                operations.pending_cancels.remove(id);
            }
        }
        Ok(true)
    }

    /// 翻掉匹配的已登记任务的令牌，返回是否命中。`None` 表示全部。
    fn cancel_active_tasks(&self, operation_id: Option<&str>) -> Result<bool, AppError> {
        let active =
            self.inner.active_tasks.lock().map_err(|_| {
                AppError::internal(keys::errors::backup::runtime::CANCEL_BACKGROUND)
            })?;
        let mut cancelled = false;
        for task in active.iter() {
            if operation_id.is_none_or(|id| task.operation_id == id) {
                task.cancel.cancel();
                cancelled = true;
            }
        }
        Ok(cancelled)
    }

    /// 全仓「是否有任务被取消」。只在测试里用：生产路径一律观察任务自己的令牌
    /// （后台任务用 [`Self::run_background_task_typed`]，前台命令用
    /// `operation_cancelled`），读这个值会把别的命令的取消当成自己的。
    #[cfg(test)]
    pub(crate) fn cancelled(&self) -> bool {
        self.inner
            .active_tasks
            .lock()
            .map(|active| active.iter().any(|task| task.cancel.is_cancelled()))
            .unwrap_or(false)
    }

    /// 某条命令是否已被要求取消。任务登记之前也能作答：排队期间收到的定向取消
    /// 记在 `pending_cancels` 里，长任务的配额等待读的就是这里。
    pub(crate) fn operation_cancelled(&self, operation_id: &str) -> bool {
        let active_cancelled = self
            .inner
            .active_tasks
            .lock()
            .map(|active| {
                active
                    .iter()
                    .any(|task| task.operation_id == operation_id && task.cancel.is_cancelled())
            })
            .unwrap_or(false);
        if active_cancelled {
            return true;
        }
        self.inner
            .operations
            .lock()
            .map(|operations| operations.pending_cancels.contains(operation_id))
            .unwrap_or(false)
    }

    /// 主窗口是否处于隐藏或最小化。仅在窗口事件与显示入口由主线程写入；返回状态
    /// 是否发生变化，供调用方只在真正切换时唤醒调度器。
    pub(crate) fn set_window_idle(&self, idle: bool) -> bool {
        self.inner.window_idle.swap(idle, Ordering::SeqCst) != idle
    }

    pub(crate) fn window_idle(&self) -> bool {
        self.inner.window_idle.load(Ordering::SeqCst)
    }

    pub(crate) fn start_scheduler(
        &self,
        app: AppHandle,
        events: SharedEventSink,
    ) -> Result<(), AppError> {
        let mut handle = self
            .inner
            .scheduler_handle
            .lock()
            .map_err(|_| AppError::internal(keys::errors::backup::runtime::START_SCHEDULER))?;
        if handle.is_some() {
            return Ok(());
        }
        self.inner.shutting_down.store(false, Ordering::SeqCst);
        if let Ok(mut signal) = self.inner.scheduler_signal.lock() {
            signal.stop = false;
            signal.generation = signal.generation.wrapping_add(1);
        }
        self.set_automatic_scheduling(true);
        let state = self.clone();
        *handle = Some(std::thread::spawn(move || {
            super::scheduler::run(state, app, events)
        }));
        Ok(())
    }

    pub(crate) fn wake_scheduler(&self) {
        if let Ok(mut signal) = self.inner.scheduler_signal.lock() {
            signal.generation = signal.generation.wrapping_add(1);
            self.inner.scheduler_wake.notify_all();
        }
    }

    pub(crate) fn wait_scheduler(&self, timeout: Duration) -> bool {
        let Ok(signal) = self.inner.scheduler_signal.lock() else {
            return false;
        };
        if signal.stop {
            return false;
        }
        let generation = signal.generation;
        self.inner
            .scheduler_wake
            .wait_timeout_while(signal, timeout, |value| {
                !value.stop && value.generation == generation
            })
            .map(|(value, _)| !value.stop)
            .unwrap_or(false)
    }

    pub(crate) fn shutdown(&self) {
        self.inner.shutting_down.store(true, Ordering::SeqCst);
        if let Ok(active) = self.inner.active_tasks.lock() {
            for task in active.iter() {
                task.cancel.cancel();
            }
        }
        if let Ok(mut signal) = self.inner.scheduler_signal.lock() {
            signal.stop = true;
            signal.generation = signal.generation.wrapping_add(1);
            self.inner.scheduler_wake.notify_all();
        }
        // 长任务排队者也要被唤醒：它们按退出标志自行结束等待。
        self.inner.long_wake.notify_all();
        // 调度器可能正挂在「等进程内写门释放」上，一并唤醒以便及时 join。
        crate::repository_lock::wake_write_gate_waiters();
        let Some(handle) = self
            .inner
            .scheduler_handle
            .lock()
            .ok()
            .and_then(|mut value| value.take())
        else {
            return self.wait_for_active_tasks();
        };
        let _ = handle.join();
        self.wait_for_active_tasks();
    }

    /// 退出结算：作品级长任务不再持有全局操作锁，因此要等待活动任务自行结束。
    /// 原生端有 15 秒兜底强退，这里最多等 10 秒；超时后仍继续释放锁，避免把
    /// 关窗拖过兜底。
    fn wait_for_active_tasks(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let empty = self
                .inner
                .active_tasks
                .lock()
                .map(|active| active.is_empty())
                .unwrap_or(true);
            if empty || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _operation_guard = self.inner.operation_lock.lock().ok();
        if let Ok(mut active) = self.inner.active_tasks.lock() {
            active.clear();
        }
        if let Ok(mut runtime) = self.inner.runtime.lock() {
            *runtime = BackupRuntimeStatus::default();
        }
    }
}

/// 长任务配额等待的失败分类；在 `run_task_typed` 里映射到
/// [`ExclusiveRunError`]。
enum LongWaitError {
    ShuttingDown,
    Cancelled,
    TimedOut,
}

fn remove_waiter(waiters: &mut BinaryHeap<PoolWaiter>, ticket: u64) {
    let kept = waiters
        .drain()
        .filter(|waiter| waiter.ticket != ticket)
        .collect::<Vec<_>>();
    waiters.extend(kept);
}

/// 一个已取得的长任务配额。`Drop` 归还配额并唤醒等待者。
struct LongTaskPermit {
    state: BackupState,
    scope_key: String,
}

impl Drop for LongTaskPermit {
    fn drop(&mut self) {
        if let Ok(mut pool) = self.state.inner.long_pool.lock() {
            pool.active = pool.active.saturating_sub(1);
            pool.active_scopes.remove(&self.scope_key);
        }
        self.state.inner.long_wake.notify_all();
    }
}

/// 前台等待登记的生命周期守卫。
///
/// 前台命令在尝试取得共享运行锁之前创建它，并在取得锁后释放；`Drop` 保证取消、
/// 失败、退出和提前返回等所有路径都会把计数归零。
pub(crate) struct ForegroundWait {
    state: BackupState,
    active: bool,
}

impl ForegroundWait {
    fn release(&mut self) {
        if self.active {
            self.active = false;
            self.state
                .inner
                .foreground_waiting
                .fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Drop for ForegroundWait {
    fn drop(&mut self) {
        self.release();
    }
}

/// 一个已登记的任务守卫：`Drop` 把任务从活跃集合移除并更新运行状态。
///
/// 任务由 `run_exclusive_typed_inner` 登记；单元测试也直接持有守卫模拟并发任务。
/// 取消令牌只供测试读取，生产代码通过 [`BackupState::cancelled`] 观察整体状态。
pub(crate) struct BackgroundTaskGuard {
    state: BackupState,
    operation_id: String,
    #[cfg(test)]
    cancel: CancelToken,
    completed: bool,
}

impl BackgroundTaskGuard {
    #[cfg(test)]
    pub(crate) fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }

    pub(crate) fn complete(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        if self.completed {
            return;
        }
        self.completed = true;
        self.state.finish_task(&self.operation_id);
    }
}

impl Drop for BackgroundTaskGuard {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Arc,
        },
        thread,
        time::{Duration, Instant},
    };

    use super::*;

    #[test]
    fn foreground_artwork_only_matches_the_current_artwork() {
        let state = BackupState::default();
        state.set_foreground_artwork(Some("a".into()));
        assert!(state.is_foreground_artwork(Some("a")));
        assert!(!state.is_foreground_artwork(Some("b")));
        assert!(!state.is_foreground_artwork(None));

        state.set_foreground_artwork(None);
        assert!(!state.is_foreground_artwork(Some("a")));
    }

    #[test]
    fn completion_revision_advances_for_short_operations() {
        let state = BackupState::default();
        assert_eq!(state.status().unwrap().completion_revision, 0);

        state
            .run_exclusive(
                None,
                BackupTaskKind::UserOperation,
                || Ok::<_, AppError>(()),
            )
            .unwrap();
        let first = state.status().unwrap();
        assert!(!first.busy);
        assert_eq!(first.completion_revision, 1);

        state
            .run_exclusive(None, BackupTaskKind::UserOperation, || {
                Err::<(), _>(AppError::internal(keys::errors::common::UNKNOWN))
            })
            .unwrap_err();
        assert_eq!(state.status().unwrap().completion_revision, 2);
    }

    #[test]
    fn repository_maintenance_status_excludes_ordinary_global_writes() {
        let state = BackupState::default();
        let ordinary = state.register_task(
            BackupTaskKind::UserOperation,
            TaskKind::Generic,
            TaskScope::Global,
            None,
            None,
            None,
            None,
        );
        let ordinary_status = state.status().unwrap();
        assert_eq!(ordinary_status.tasks.len(), 1);
        assert!(!ordinary_status.tasks[0].repository_maintenance);
        ordinary.complete();

        for task_kind in [
            TaskKind::IndexRebuild,
            TaskKind::IdleVerify,
            TaskKind::AutomaticBackup,
        ] {
            let task = state.register_task(
                BackupTaskKind::UserOperation,
                task_kind,
                TaskScope::Global,
                None,
                None,
                None,
                None,
            );
            assert!(state.status().unwrap().tasks[0].repository_maintenance);
            task.complete();
        }

        state
            .run_long_task_typed_with_operation_id(
                Some("command-operation"),
                None,
                None,
                BackupTaskKind::UserOperation,
                TaskKind::RepositoryBackup,
                None,
                None,
                None,
                || {
                    let task = state.status().unwrap().tasks.remove(0);
                    assert_eq!(task.operation_id, "command-operation");
                    assert!(task.repository_maintenance);
                    Ok::<_, AppError>(())
                },
            )
            .unwrap();
    }

    #[test]
    fn operation_cancellation_is_scoped_to_its_task() {
        let state = BackupState::default();
        let first = state.register_task(
            BackupTaskKind::UserOperation,
            TaskKind::Generic,
            TaskScope::Artwork("a".to_owned()),
            None,
            Some("a"),
            Some("operation-a"),
            None,
        );
        let second = state.register_task(
            BackupTaskKind::UserOperation,
            TaskKind::Generic,
            TaskScope::Artwork("b".to_owned()),
            None,
            Some("b"),
            Some("operation-b"),
            None,
        );
        let first_token =
            crate::cancel::CancelToken::for_backup(state.clone(), "operation-a".to_owned());
        let second_token =
            crate::cancel::CancelToken::for_backup(state.clone(), "operation-b".to_owned());

        assert!(state.request_cancel(Some("operation-a")).unwrap());
        assert!(first_token.observed());
        assert!(!second_token.observed());
        first.complete();
        second.complete();
    }

    #[test]
    fn foreground_task_keeps_the_callers_operation_id_for_cancellation() {
        let state = BackupState::default();
        let running = state.clone();
        let (started_tx, started_rx) = mpsc::channel();
        let (cancelled_tx, cancelled_rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            running.run_foreground_typed_with_operation_id(
                Some("storage-scan-operation"),
                None,
                || {
                    let token = crate::cancel::CancelToken::for_backup(
                        running.clone(),
                        "storage-scan-operation".to_owned(),
                    );
                    started_tx.send(()).unwrap();
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while !token.observed() && Instant::now() < deadline {
                        thread::yield_now();
                    }
                    cancelled_tx.send(token.observed()).unwrap();
                    Ok::<_, AppError>(())
                },
            )
        });

        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let task = state.status().unwrap().tasks.remove(0);
        assert_eq!(task.operation_id, "storage-scan-operation");
        assert!(state
            .request_cancel(Some("storage-scan-operation"))
            .unwrap());
        assert!(cancelled_rx.recv_timeout(Duration::from_secs(2)).unwrap());
        handle.join().unwrap().unwrap();
    }

    /// 在指定任务类型下运行一段操作，期间用 `cancel_background` 请求让位，返回
    /// `(是否发出取消请求, 运行中的任务是否观察到取消标志)`。
    fn probe_background_cancel(kind: BackupTaskKind) -> (bool, bool) {
        let state = BackupState::default();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (observed_tx, observed_rx) = mpsc::channel();
        let running = state.clone();
        let handle = thread::spawn(move || {
            running.run_exclusive(None, kind, || {
                started_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                observed_tx.send(running.cancelled()).unwrap();
                Ok::<_, AppError>(())
            })
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(state.status().unwrap().task_kind, Some(kind));

        let signalled = state.cancel_background().unwrap();
        release_tx.send(()).unwrap();
        handle.join().unwrap().unwrap();
        (
            signalled,
            observed_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        )
    }

    #[test]
    fn cancel_background_signals_only_background_tasks() {
        // 用户操作不被后台让位请求误取消。
        assert_eq!(
            probe_background_cancel(BackupTaskKind::UserOperation),
            (false, false)
        );
        assert_eq!(
            probe_background_cancel(BackupTaskKind::AutomaticBackup),
            (true, true)
        );
        assert_eq!(
            probe_background_cancel(BackupTaskKind::IdleVerify),
            (true, true)
        );
    }

    #[test]
    fn cancel_background_is_a_noop_while_idle() {
        let state = BackupState::default();
        assert!(!state.cancel_background().unwrap());
        assert!(!state.cancelled());
    }

    #[test]
    fn request_cancel_still_stops_a_user_operation() {
        let state = BackupState::default();
        let (started_tx, started_rx) = mpsc::channel();
        let (observed_tx, observed_rx) = mpsc::channel();
        let running = state.clone();
        let handle = thread::spawn(move || {
            running.run_exclusive(None, BackupTaskKind::UserOperation, || {
                started_tx.send(()).unwrap();
                let deadline = Instant::now() + Duration::from_secs(2);
                while !running.cancelled() && Instant::now() < deadline {
                    thread::yield_now();
                }
                observed_tx.send(running.cancelled()).unwrap();
                Ok::<_, AppError>(())
            })
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(state.request_cancel(None).unwrap());
        assert!(
            observed_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            "用户主动取消必须对前台任务生效"
        );
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn foreground_wait_registers_and_releases_around_the_lock() {
        let state = BackupState::default();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let holder = state.clone();
        let holding = thread::spawn(move || {
            holder.run_exclusive(None, BackupTaskKind::AutomaticBackup, || {
                started_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                Ok::<_, AppError>(())
            })
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        let waiter = state.clone();
        let waiting = thread::spawn(move || {
            let mut observed = None;
            waiter
                .run_foreground(None, || {
                    observed = Some(waiter.foreground_waiting());
                    Ok::<_, AppError>(())
                })
                .unwrap();
            observed
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        while state.foreground_waiting() == 0 && Instant::now() < deadline {
            thread::yield_now();
        }
        assert_eq!(state.foreground_waiting(), 1, "等锁期间必须计入前台等待");

        release_tx.send(()).unwrap();
        let observed_inside_lock = waiting.join().unwrap();
        holding.join().unwrap().unwrap();
        assert_eq!(state.foreground_waiting(), 0);
        assert_eq!(observed_inside_lock, Some(0), "取得运行锁后不再算作等待");
    }

    #[test]
    fn foreground_wait_is_released_on_failure_and_shutdown() {
        let state = BackupState::default();
        assert!(state
            .run_foreground(None, || Err::<(), _>(AppError::internal(
                keys::errors::common::UNKNOWN
            )))
            .is_err());
        assert_eq!(state.foreground_waiting(), 0);

        state.shutdown();
        assert!(state
            .run_foreground(None, || Ok::<_, AppError>(()))
            .is_err());
        assert_eq!(state.foreground_waiting(), 0);
    }

    #[test]
    fn shutdown_waits_for_active_operation_and_rejects_queued_work() {
        let state = BackupState::default();
        let active_state = state.clone();
        let (active_started_tx, active_started_rx) = mpsc::channel();
        let (cancel_seen_tx, cancel_seen_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let active = thread::spawn(move || {
            active_state.run_exclusive(None, BackupTaskKind::AutomaticBackup, || {
                active_started_tx.send(()).unwrap();
                while !active_state.cancelled() {
                    thread::yield_now();
                }
                cancel_seen_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                Err::<(), _>(AppError::cancelled(
                    keys::errors::common::OPERATION_CANCELLED,
                ))
            })
        });
        active_started_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap();

        let queued_executed = Arc::new(AtomicBool::new(false));
        let queued_flag = queued_executed.clone();
        let queued_state = state.clone();
        let queued = thread::spawn(move || {
            queued_state.run_exclusive(None, BackupTaskKind::AutomaticBackup, || {
                queued_flag.store(true, Ordering::SeqCst);
                Ok(())
            })
        });

        let shutdown_state = state.clone();
        let (shutdown_done_tx, shutdown_done_rx) = mpsc::channel();
        let shutdown = thread::spawn(move || {
            shutdown_state.shutdown();
            shutdown_done_tx.send(()).unwrap();
        });
        cancel_seen_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let returned_before_cleanup = shutdown_done_rx
            .recv_timeout(Duration::from_millis(50))
            .is_ok();

        release_tx.send(()).unwrap();
        if !returned_before_cleanup {
            shutdown_done_rx
                .recv_timeout(Duration::from_secs(2))
                .unwrap();
        }
        active.join().unwrap().unwrap_err();
        let queued_result = queued.join().unwrap();
        shutdown.join().unwrap();

        assert!(!returned_before_cleanup);
        assert!(queued_result.is_err());
        assert!(!queued_executed.load(Ordering::SeqCst));
    }

    #[test]
    fn long_tasks_parallelize_across_artworks_but_serialize_within_one() {
        let state = BackupState::default();
        state.set_concurrency_level(ConcurrencyLevel::High);

        let (release_a_tx, release_a_rx) = mpsc::channel();
        let (a_entered_tx, a_entered_rx) = mpsc::channel();
        let a_state = state.clone();
        let a = thread::spawn(move || {
            a_state
                .run_long_task_typed(
                    None,
                    Some("artwork-a"),
                    BackupTaskKind::UserOperation,
                    TaskKind::Restore,
                    None,
                    None,
                    || {
                        a_entered_tx.send(()).unwrap();
                        release_a_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                        Ok::<_, AppError>(())
                    },
                )
                .unwrap();
        });
        a_entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("长任务 A 未进入");

        // 不同作品：高档次可并行。
        let (entered_tx, entered_rx) = mpsc::channel();
        let b_state = state.clone();
        let b_entered = entered_tx.clone();
        let different_artwork = thread::spawn(move || {
            b_state
                .run_long_task_typed(
                    None,
                    Some("artwork-b"),
                    BackupTaskKind::UserOperation,
                    TaskKind::Restore,
                    None,
                    None,
                    || {
                        b_entered.send(()).unwrap();
                        Ok::<_, AppError>(())
                    },
                )
                .unwrap();
        });
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("不同作品的长任务应在高档次并行进入");

        // 同一作品：即使高档次也必须串行。
        let same_state = state.clone();
        let same_entered = entered_tx.clone();
        let same_artwork = thread::spawn(move || {
            same_state
                .run_long_task_typed(
                    None,
                    Some("artwork-a"),
                    BackupTaskKind::UserOperation,
                    TaskKind::Restore,
                    None,
                    None,
                    || {
                        same_entered.send(()).unwrap();
                        Ok::<_, AppError>(())
                    },
                )
                .unwrap();
        });
        assert!(
            entered_rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "同一作品的第二个长任务必须等待"
        );

        release_a_tx.send(()).unwrap();
        a.join().unwrap();
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("作品 A 释放后同作品长任务应继续");
        different_artwork.join().unwrap();
        same_artwork.join().unwrap();
    }

    #[test]
    fn the_low_concurrency_level_serializes_long_tasks_across_artworks() {
        let state = BackupState::default();
        state.set_concurrency_level(ConcurrencyLevel::Low);

        let (release_tx, release_rx) = mpsc::channel();
        let (entered_tx, entered_rx) = mpsc::channel();
        let first_state = state.clone();
        let first = thread::spawn(move || {
            first_state
                .run_long_task_typed(
                    None,
                    Some("artwork-a"),
                    BackupTaskKind::UserOperation,
                    TaskKind::Restore,
                    None,
                    None,
                    || {
                        entered_tx.send(()).unwrap();
                        release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                        Ok::<_, AppError>(())
                    },
                )
                .unwrap();
        });
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        let (second_entered_tx, second_entered_rx) = mpsc::channel();
        let second_state = state.clone();
        let second = thread::spawn(move || {
            second_state
                .run_long_task_typed(
                    None,
                    Some("artwork-b"),
                    BackupTaskKind::UserOperation,
                    TaskKind::Restore,
                    None,
                    None,
                    || {
                        second_entered_tx.send(()).unwrap();
                        Ok::<_, AppError>(())
                    },
                )
                .unwrap();
        });
        assert!(
            second_entered_rx
                .recv_timeout(Duration::from_millis(200))
                .is_err(),
            "低档位只有一个长任务配额"
        );
        assert_eq!(state.long_task_queue_length(), 1);

        release_tx.send(()).unwrap();
        first.join().unwrap();
        second_entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("配额释放后第二个长任务应进入");
        second.join().unwrap();
    }

    #[test]
    fn the_runtime_status_lists_tasks_and_targeted_cancel_only_hits_one() {
        let state = BackupState::default();
        let first = state.begin_task(BackupTaskKind::UserOperation, Some("branch-a"));
        let second = state.begin_task(BackupTaskKind::IdleVerify, Some("branch-b"));

        let status = state.status().unwrap();
        assert_eq!(status.tasks.len(), 2);
        assert_eq!(status.active_count, 2);
        assert!(status.busy);
        let second_id = status
            .tasks
            .iter()
            .find(|task| task.task_kind == BackupTaskKind::IdleVerify)
            .expect("任务列表应包含空闲校验")
            .operation_id
            .clone();

        assert!(state.request_cancel(Some(&second_id)).unwrap());
        assert!(second.cancel_token().is_cancelled());
        assert!(!first.cancel_token().is_cancelled());
        // 不存在的 id 不会误伤任何任务。
        assert!(!state.request_cancel(Some("missing")).unwrap());

        first.complete();
        second.complete();
        let idle = state.status().unwrap();
        assert!(idle.tasks.is_empty());
        assert!(!idle.busy);
    }

    /// 取消一个前台操作不得连带中止另一个作品的后台任务：后台任务只观察自己的
    /// 令牌，不读全仓「有没有任务被取消」。
    #[test]
    fn a_cancelled_foreground_operation_does_not_cancel_a_background_task() {
        let state = BackupState::default();
        let (foreground_started_tx, foreground_started_rx) = mpsc::channel();
        let (background_started_tx, background_started_rx) = mpsc::channel();
        let (background_cancelled_tx, background_cancelled_rx) = mpsc::channel();

        let foreground_state = state.clone();
        let foreground = thread::spawn(move || {
            foreground_state.run_foreground_typed_with_operation_id(
                Some("foreground-operation"),
                None,
                || {
                    let token = crate::cancel::CancelToken::for_backup(
                        foreground_state.clone(),
                        "foreground-operation".to_owned(),
                    );
                    foreground_started_tx.send(()).unwrap();
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while !token.observed() && Instant::now() < deadline {
                        thread::yield_now();
                    }
                    Ok::<_, AppError>(())
                },
            )
        });

        foreground_started_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        // 前台命令取得运行锁时会请求后台任务让位（`cancel_background`）。后台线程必须
        // 在这之后才登记：抢先登记会让那次让位落到它身上，用例就分不清「取消前台」与
        // 「前台进站时的让位请求」，并行跑满负载时偶发失败。
        let background_state = state.clone();
        let background_observer = background_state.clone();
        let background = thread::spawn(move || {
            background_state
                .run_background_task_typed(
                    Some("branch-a"),
                    Some("artwork-a"),
                    BackupTaskKind::AutomaticBackup,
                    TaskKind::Generic,
                    |cancel| {
                        background_started_tx.send(()).unwrap();
                        // 等前台那条命令确实被取消，再读自己的令牌。
                        let deadline = Instant::now() + Duration::from_secs(2);
                        while !background_observer.operation_cancelled("foreground-operation")
                            && Instant::now() < deadline
                        {
                            thread::yield_now();
                        }
                        background_cancelled_tx.send(cancel.is_cancelled()).unwrap();
                        Ok::<_, AppError>(())
                    },
                )
                .unwrap();
        });

        background_started_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        assert!(state.request_cancel(Some("foreground-operation")).unwrap());

        assert!(
            !background_cancelled_rx
                .recv_timeout(Duration::from_secs(2))
                .unwrap(),
            "取消前台任务不得把另一个作品的后台任务判成取消"
        );
        foreground.join().unwrap().unwrap();
        background.join().unwrap();
    }

    /// 长任务还挂在配额队列里就收到定向取消：取消在配额放行前生效，不再等到
    /// 取得配额才登记。
    #[test]
    fn a_queued_long_task_observes_its_targeted_cancel_before_the_permit_frees() {
        let state = BackupState::default();
        state.set_concurrency_level(ConcurrencyLevel::Low);
        let (release_tx, release_rx) = mpsc::channel();
        let (holder_started_tx, holder_started_rx) = mpsc::channel();

        let holder_state = state.clone();
        let holder = thread::spawn(move || {
            holder_state
                .run_long_task_typed_with_operation_id(
                    Some("holder-operation"),
                    None,
                    Some("artwork-a"),
                    BackupTaskKind::UserOperation,
                    TaskKind::Restore,
                    None,
                    None,
                    None,
                    || {
                        holder_started_tx.send(()).unwrap();
                        release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                        Ok::<_, AppError>(())
                    },
                )
                .unwrap();
        });
        holder_started_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap();

        // 命令开始就算「在场」：排队期的定向取消靠这条登记找到落点。
        let presence = state.begin_operation("queued-operation");
        let queued_state = state.clone();
        let queued = thread::spawn(move || {
            let token = crate::cancel::CancelToken::for_backup(
                queued_state.clone(),
                "queued-operation".to_owned(),
            );
            queued_state.run_long_task_typed_with_operation_id(
                Some("queued-operation"),
                None,
                Some("artwork-b"),
                BackupTaskKind::UserOperation,
                TaskKind::Restore,
                None,
                Some(&token),
                None,
                || Ok::<_, AppError>(()),
            )
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        while state.long_task_queue_length() == 0 && Instant::now() < deadline {
            thread::yield_now();
        }
        assert_eq!(
            state.long_task_queue_length(),
            1,
            "第二个长任务应当已在排队"
        );

        assert!(
            state.request_cancel(Some("queued-operation")).unwrap(),
            "排队中的命令 ID 必须认得，否则取消请求会被丢掉"
        );
        let queued_result = queued.join().unwrap();
        assert!(
            matches!(
                &queued_result,
                Err(error) if error.code() == crate::error::ErrorCode::Cancelled
            ),
            "排队期的定向取消必须在配额放行前生效，实际：{queued_result:?}"
        );
        assert_eq!(
            state.long_task_queue_length(),
            0,
            "被取消的排队项必须从队列里移除"
        );

        release_tx.send(()).unwrap();
        holder.join().unwrap();
        drop(presence);
        assert!(!state.operation_cancelled("queued-operation"));
    }
}
