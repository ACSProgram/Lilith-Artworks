//! 跨进程仓库 owner lock。
//!
//! 单实例插件只覆盖 GUI 入口；无头命令、维护命令与 GUI 仍可能同时写同一个仓库。
//! 这里用仓库根目录下的专用 SQLite 数据库做**跨进程独占标记**：`BEGIN IMMEDIATE`
//! 的写锁由 SQLite 持有，进程退出或崩溃时由操作系统关闭句柄、锁自动释放。它不
//! 替代 SQLite 的 WAL + `busy_timeout`（那只保证数据库层不损坏），而是把业务层
//! 「不支持同仓库多进程写入」这条边界钉死。
//!
//! **存活判定**：锁本身是唯一的存活证明。取得 `BEGIN IMMEDIATE` 即说明旧 owner
//! 已退出或崩溃，其元数据一律视为 stale 并直接覆盖；绝不根据 PID 或心跳强行回收
//! ——Windows 的 PID 会被复用，且 SQLite 写锁无法被安全地外部打断。owner 元数据
//! （PID、启动时间、版本、角色、操作、心跳）写在同目录的 JSON 侧车文件里，只用于
//! 冲突提示与事后诊断。
//!
//! 覆盖范围：GUI、headless 与维护入口**每次写操作**在进入仓库锁序前 acquire，
//! 操作结束释放；只读命令不取锁。全库校验（`scrub`）只探测锁是否被占用，并在
//! 写者持锁时明确拒绝。
//!
//! **两层语义**：跨进程 owner lock 冲突仍然**立即拒绝、不排队**（「不支持同仓库
//! 多进程写入」是产品边界）；同一进程内的写者则在它之前的**进程内写入闸门**
//! （[`acquire_write_gate`]）里排队，按 Shutdown > Foreground > Interactive >
//! Background 的优先级串行，等待有上限且可取消。这样同进程的两条写路径不再互相
//! 冒充「另一个进程」。

use std::{
    cell::RefCell,
    cmp::Ordering as CmpOrdering,
    collections::{BinaryHeap, HashMap},
    fs,
    path::{Path, PathBuf},
    process,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Condvar, Mutex, MutexGuard, OnceLock,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::cancel::CancelToken;
use crate::error::ErrorCode;
use crate::error::{keys, AppError};

/// 专用锁数据库的仓库内相对名。点号开头，避免出现在用户可见的文件列表里。
pub(crate) const LOCK_FILE_NAME: &str = ".lilith-write-lock.sqlite3";
/// owner 元数据侧车文件。它不是锁；锁始终是上面的 SQLite 数据库。
pub(crate) const OWNER_FILE_NAME: &str = ".lilith-write-owner.json";
/// 心跳间隔。仅用于诊断元数据；锁的存活不依赖它。
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
/// 维护租约心跳间隔：升级执行器持有期间按这个频率刷新。
const MAINTENANCE_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
/// 单调时钟与名义心跳间隔的偏差超过这个倍数时记一条警告：进程被挂起或调度饥饿
/// 会让墙钟心跳的真实间隔远大于名义值，而这正是「租约看起来过期」的前兆。
const MAINTENANCE_HEARTBEAT_DELAY_FACTOR: u32 = 4;
/// 超过这个时长没有心跳即视为上一次升级已中断。
pub(crate) const MAINTENANCE_STALE_AFTER_MS: i64 = 30_000;
/// 进程内排队的最短轮询间隔：等待者每隔这么久复查一次取消位与截止时间，不必完全
/// 依赖通知时序，也让「持锁线程被挂起」时仍能在上限内退出。
const GATE_POLL_INTERVAL: Duration = Duration::from_millis(50);

static PROCESS_STARTED_MS: OnceLock<i64> = OnceLock::new();

#[cfg(test)]
thread_local! {
    /// 只在测试构建生效的墙钟偏移（毫秒），用来模拟系统时钟前跳或进程长时间挂起。
    /// 线程局部而不是全局静态：测试并行跑时不互相污染。
    static TEST_WALL_CLOCK_OFFSET_MS: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

fn now_ms() -> i64 {
    let wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    #[cfg(test)]
    let wall = wall.saturating_add(TEST_WALL_CLOCK_OFFSET_MS.with(std::cell::Cell::get));
    wall
}

/// 在进程启动的最早时机记录墙钟时间，供 owner 元数据使用。未调用时回退为首次
/// 取得锁的时间（单测与嵌入场景）。
pub(crate) fn record_process_start() {
    let _ = PROCESS_STARTED_MS.set(now_ms());
}

fn process_started_ms() -> i64 {
    *PROCESS_STARTED_MS.get_or_init(now_ms)
}

/// 当前或最近一次写操作的 owner 元数据。字段只用于诊断与冲突提示。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RepositoryOwner {
    pub(crate) pid: u32,
    pub(crate) process_started_ms: i64,
    pub(crate) app_version: String,
    pub(crate) role: String,
    pub(crate) operation: String,
    pub(crate) run_id: String,
    pub(crate) heartbeat_ms: i64,
    /// 本进程内有多个写者共享 owner lock 时为真。跨进程语义不变，仍只有一个
    /// 进程持有内核锁；该字段只用于诊断。
    #[serde(default)]
    pub(crate) shared: bool,
}

impl RepositoryOwner {
    fn describe(&self) -> String {
        format!(
            "pid={}, process_started_ms={}, version={}, role={}, operation={}, run_id={}, heartbeat_ms={}, shared={}",
            self.pid,
            self.process_started_ms,
            self.app_version,
            self.role,
            self.operation,
            self.run_id,
            self.heartbeat_ms,
            self.shared
        )
    }
}

/// 升级维护租约。写在 owner 锁库的 `maintenance` 表里，与「谁正在写」是两件事：
/// 它拒绝其它进程**打开**仓库，而不只是拒绝写。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MaintenanceRecord {
    pub(crate) pid: u32,
    pub(crate) role: String,
    /// 本次升级的批次标识；同时写进新根库 `repository_meta.upgrade_batch_id`。
    pub(crate) batch_id: String,
    pub(crate) started_ms: i64,
    pub(crate) heartbeat_ms: i64,
}

impl MaintenanceRecord {
    fn describe(&self) -> String {
        format!(
            "pid={}, role={}, batch_id={}, started_ms={}, heartbeat_ms={}",
            self.pid, self.role, self.batch_id, self.started_ms, self.heartbeat_ms
        )
    }
}

/// 当前维护租约状态。`expired` 表示记录还在，但心跳已超过有效期。
#[derive(Debug, Clone)]
pub(crate) struct MaintenanceStatus {
    pub(crate) record: MaintenanceRecord,
    pub(crate) expired: bool,
}

/// 作品根的跨进程锁数据库文件名。放在作品根顶层，等价于仓库根的 owner lock。
pub(crate) const ARTWORK_LOCK_FILE_NAME: &str = ".lilith-artwork-lock.sqlite3";
/// 作品锁的诊断侧车文件。它不是锁；锁始终是上面的 SQLite 数据库。
pub(crate) const ARTWORK_OWNER_FILE_NAME: &str = ".lilith-artwork-owner.json";

#[derive(Debug)]
pub(crate) enum OwnerLockError {
    /// 另一个进程正持锁；附带可读到的 owner 元数据（通常存在）。
    /// 元数据只用于测试断言与诊断，生产错误映射只需要稳定的用户文案。
    #[allow(dead_code)] // 生产代码只解构 `_`；owner 元数据由测试读取。
    Busy(Option<RepositoryOwner>),
    /// 另一个进程持有有效的升级维护租约。
    #[allow(dead_code)] // 记录只用于诊断与测试断言。
    MaintenanceBusy(MaintenanceRecord),
    /// 维护租约仍在，但心跳已过期；需要用户确认后才能接管。
    #[allow(dead_code)] // 记录只用于诊断与测试断言。
    MaintenanceStale(MaintenanceRecord),
    /// 本进程的另一个写者正持有写入闸门（`WaitPolicy::Try`）。
    InProcessBusy,
    /// 同一个外置作品已被另一个仓库打开（作品根锁冲突）。
    #[allow(dead_code)] // 元数据只用于诊断与测试断言；用户文案固定。
    ArtworkBusy(Option<ArtworkOwner>),
    /// 外置作品根当前不可达：不创建锁文件，直接按“离线”返回。
    #[allow(dead_code)] // 路径只用于诊断；用户文案固定。
    ArtworkOffline(String),
    /// 进程内排队到截止时刻仍未取得闸门。
    TimedOut,
    /// 排队期间取消令牌被置位。
    Cancelled,
    Io(AppError),
}

impl OwnerLockError {
    /// 锁层失败到领域 typed 错误：分类只由 ErrorCode 决定，文案取 keyed 表。
    pub(crate) fn into_app_error(self) -> AppError {
        match self {
            Self::Busy(_) => AppError::busy(keys::errors::repository_lock::BUSY),
            Self::MaintenanceBusy(_) => {
                AppError::busy(keys::errors::repository_lock::MAINTENANCE_BUSY)
            }
            Self::MaintenanceStale(_) => {
                AppError::busy(keys::errors::repository_lock::MAINTENANCE_STALE)
            }
            Self::ArtworkBusy(_) => AppError::busy(keys::errors::repository_lock::ARTWORK_BUSY),
            Self::ArtworkOffline(_) => AppError::new(
                ErrorCode::ArtworkOffline,
                keys::errors::repository_lock::ARTWORK_OFFLINE,
            ),
            Self::InProcessBusy | Self::TimedOut => {
                AppError::busy(keys::errors::repository_lock::WRITE_WAIT_TIMEOUT)
            }
            Self::Cancelled => AppError::cancelled(keys::errors::repository_lock::CANCELLED),
            Self::Io(error) => error,
        }
    }
}

/// 作品根探针失败到锁错误的映射：不可达才是离线，读不到如实报 `Io`。
///
/// 把 `PermissionDenied` 报成「盘未连接」会让用户去检查硬盘，而问题在文件夹的访问
/// 权限。命令层据此得到可重试的 `io_failed`，不会落到不可重试的 `artwork_offline`。
fn artwork_root_lock_error(artwork_root: &Path, error: std::io::Error) -> OwnerLockError {
    if crate::storage::artwork_root_unreachable(&error) {
        return OwnerLockError::ArtworkOffline(artwork_root.to_string_lossy().into_owned());
    }
    OwnerLockError::Io(
        AppError::io(keys::errors::repository_lock::IO_ACCESS_ARTWORK_FOLDER)
            .with_param("path", crate::platform::path::display_path(artwork_root))
            .with_param("error", error),
    )
}

/// 进程内写入优先级。声明顺序即优先级顺序（越小越紧急），闸门队列按它排序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum WritePriority {
    /// 退出结算：插队到最前，保证关窗时素材板不会因为自动备份而结算失败。
    Shutdown,
    /// 前台长命令：恢复、精简、检查点、整仓备份、发布、全库扫描、切换仓库。
    Foreground,
    /// 普通写命令、素材板写命令、清理队列重放。
    Interactive,
    /// 自动备份与空闲校验：只 try，永不排队。
    Background,
}

/// 进程内排队策略。
#[derive(Debug, Clone, Copy)]
pub(crate) enum WaitPolicy {
    /// 只尝试一次：拿不到立即返回 [`GateError::Busy`]，不登记等待者。
    Try,
    /// 排队到指定时刻；超时返回 [`GateError::TimedOut`]。
    Until(Instant),
}

/// 进程内写入闸门的失败分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateError {
    /// 闸门正被本进程的另一个写者持有（或已有等待者），`Try` 策略立即返回。
    Busy,
    /// 排队到截止时刻仍未取得闸门。
    TimedOut,
    /// 排队期间取消令牌被置位；等待者已出队，不会再被后续释放唤醒。
    Cancelled,
    /// 同线程重复获取。闸门刻意非重入：重入会等自己，必然死锁。
    Reentrant,
}

/// 排队中的写者。`Ord` 反向实现：`BinaryHeap::peek` 返回最紧急的一位
/// （优先级最高；同优先级按登记顺序先到先得）。
#[derive(Debug, Clone, Copy)]
struct Waiting {
    priority: WritePriority,
    ticket: u64,
}

impl PartialEq for Waiting {
    fn eq(&self, other: &Self) -> bool {
        self.priority == other.priority && self.ticket == other.ticket
    }
}

impl Eq for Waiting {}

impl PartialOrd for Waiting {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for Waiting {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        other
            .priority
            .cmp(&self.priority)
            .then_with(|| other.ticket.cmp(&self.ticket))
    }
}

#[derive(Default)]
struct GateState {
    holding: bool,
    waiters: BinaryHeap<Waiting>,
    next_ticket: u64,
    /// 每次持有者释放时递增。后台等待者据此区分「等到了一次释放」与「被其它
    /// 唤醒但闸门仍被占用」。
    release_generation: u64,
    /// 正在 [`wait_for_write_gate_release`] 里挂起的线程数，仅用于测试确认等待
    /// 已经开始。
    release_waiters: usize,
}

struct Gate {
    state: Mutex<GateState>,
    wake: Condvar,
    /// 已从注册表移除：早先取到 `Arc` 的线程必须重新取闸门，避免同一仓库出现两把。
    retired: AtomicBool,
}

/// 单次获取的结论：抢到闸门，或发现闸门已被回收需要重试。
enum GateOutcome {
    Acquired,
    Retired,
}

impl Gate {
    fn lock_state(&self) -> MutexGuard<'_, GateState> {
        // 取锁期间发生 panic（例如非重入断言）不应让闸门永久不可用。
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn acquire(
        &self,
        priority: WritePriority,
        deadline: Option<Instant>,
        cancel: &CancelToken,
    ) -> Result<GateOutcome, GateError> {
        let mut state = self.lock_state();
        // 闸门可能已被回收：`gate_entry` 返回 `Arc` 之后、进入这里之前，持锁者可能
        // 已经把空闸门移出注册表。此时必须放弃这把闸门（改由调用方重新取），否则
        // `Try` 路径会抢到一把「僵尸闸门」，与随后新建的闸门同时被两个写者持有。
        // 复查与下面的置位同处一段持有闸门锁的临界区，因此与 `Drop` 的回收互斥。
        if self.retired.load(Ordering::SeqCst) {
            return Ok(GateOutcome::Retired);
        }
        // 不排队：`Try` 策略与后台优先级都只看当下是否可用，永不登记等待者。
        let Some(deadline) = deadline.filter(|_| priority != WritePriority::Background) else {
            if state.holding || !state.waiters.is_empty() {
                return Err(GateError::Busy);
            }
            state.holding = true;
            return Ok(GateOutcome::Acquired);
        };

        let ticket = state.next_ticket;
        state.next_ticket = state.next_ticket.wrapping_add(1);
        state.waiters.push(Waiting { priority, ticket });
        loop {
            if self.retired.load(Ordering::SeqCst) {
                state.waiters.retain(|waiter| waiter.ticket != ticket);
                drop(state);
                self.wake.notify_all();
                return Ok(GateOutcome::Retired);
            }
            // 只允许队首进入：队首由（优先级, 登记顺序）决定。
            if !state.holding
                && state
                    .waiters
                    .peek()
                    .is_some_and(|waiter| waiter.ticket == ticket)
            {
                state.waiters.retain(|waiter| waiter.ticket != ticket);
                state.holding = true;
                return Ok(GateOutcome::Acquired);
            }
            if cancel.is_cancelled() {
                state.waiters.retain(|waiter| waiter.ticket != ticket);
                drop(state);
                self.wake.notify_all();
                return Err(GateError::Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                state.waiters.retain(|waiter| waiter.ticket != ticket);
                drop(state);
                self.wake.notify_all();
                return Err(GateError::TimedOut);
            }
            let timeout = (deadline - now).min(GATE_POLL_INTERVAL);
            let (next, _) = self
                .wake
                .wait_timeout(state, timeout)
                .unwrap_or_else(|poison| poison.into_inner());
            state = next;
        }
    }
}

/// 跨作品屏障。普通作品操作取共享，跨作品操作取独占。
///
/// 与写入闸门是两层：屏障先于作品闸门获取（固定锁序），用来保证整仓备份、
/// 垃圾扫描、永久删除与全库扫描期间没有作品写插进来；作品之间的并行不受影响。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BarrierMode {
    Shared,
    Exclusive,
}

struct BarrierState {
    readers: usize,
    writer: bool,
    waiting_writers: usize,
}

struct Barrier {
    state: Mutex<BarrierState>,
    wake: Condvar,
}

static BARRIERS: OnceLock<Mutex<HashMap<PathBuf, Arc<Barrier>>>> = OnceLock::new();

fn barrier_registry() -> &'static Mutex<HashMap<PathBuf, Arc<Barrier>>> {
    BARRIERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn barrier_entry(root: &Path) -> (PathBuf, Arc<Barrier>) {
    let key = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut registry = barrier_registry()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if let Some(barrier) = registry.get(&key) {
        return (key, barrier.clone());
    }
    let barrier = Arc::new(Barrier {
        state: Mutex::new(BarrierState {
            readers: 0,
            writer: false,
            waiting_writers: 0,
        }),
        wake: Condvar::new(),
    });
    registry.insert(key.clone(), barrier.clone());
    (key, barrier)
}

/// 取得跨作品屏障。`Shared` 允许其它作品读/写，`Exclusive` 等待所有共享持有者
/// 退出。`Try` 策略在不可用时立即返回 [`GateError::Busy`]。
///
/// 独占请求在等待期间登记 `waiting_writers`，让新的共享请求排在后面，避免长任务
/// 被源源不断的作品写饿死；无论成功还是放弃，登记都会在这一函数内撤销。
pub(crate) fn acquire_barrier(
    root: &Path,
    mode: BarrierMode,
    wait: WaitPolicy,
    cancel: &CancelToken,
) -> Result<BarrierGuard, GateError> {
    let deadline = match wait {
        WaitPolicy::Try => None,
        WaitPolicy::Until(at) => Some(at),
    };
    let (key, barrier) = barrier_entry(root);
    let mut state = barrier
        .state
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let registering = matches!(mode, BarrierMode::Exclusive);
    if registering {
        state.waiting_writers += 1;
    }
    // 放弃等待：撤销独占登记后唤醒其它等待者（共享请求可能正被这个登记挡着）。
    let give_up = |state: &mut BarrierState, barrier: &Barrier, error: GateError| {
        if registering {
            state.waiting_writers -= 1;
        }
        barrier.wake.notify_all();
        error
    };
    loop {
        let available = match mode {
            BarrierMode::Shared => !state.writer && state.waiting_writers == 0,
            BarrierMode::Exclusive => !state.writer && state.readers == 0,
        };
        if available {
            match mode {
                BarrierMode::Shared => state.readers += 1,
                BarrierMode::Exclusive => state.writer = true,
            }
            if registering {
                state.waiting_writers -= 1;
            }
            drop(state);
            return Ok(BarrierGuard { key, mode, barrier });
        }
        let now = Instant::now();
        let error = match deadline {
            None => Some(GateError::Busy),
            Some(deadline) if now >= deadline => Some(GateError::TimedOut),
            Some(_) if cancel.is_cancelled() => Some(GateError::Cancelled),
            Some(_) => None,
        };
        if let Some(error) = error {
            let error = give_up(&mut state, &barrier, error);
            drop(state);
            return Err(error);
        }
        // `deadline` 必然存在：`Try` 已在上面直接返回 `Busy`。
        let remaining = deadline.map_or(GATE_POLL_INTERVAL, |deadline| {
            deadline.saturating_duration_since(now)
        });
        let (next, _) = barrier
            .wake
            .wait_timeout(state, remaining.min(GATE_POLL_INTERVAL))
            .unwrap_or_else(|poison| poison.into_inner());
        state = next;
    }
}

/// 屏障持有证明。`Drop` 释放并唤醒等待者。
#[must_use = "屏障必须持有到跨作品操作结束"]
pub(crate) struct BarrierGuard {
    key: PathBuf,
    mode: BarrierMode,
    barrier: Arc<Barrier>,
}

impl std::fmt::Debug for BarrierGuard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BarrierGuard")
            .field("root", &self.key)
            .field("mode", &self.mode)
            .finish()
    }
}

impl Drop for BarrierGuard {
    fn drop(&mut self) {
        {
            let mut state = self
                .barrier
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            match self.mode {
                BarrierMode::Shared => state.readers = state.readers.saturating_sub(1),
                BarrierMode::Exclusive => state.writer = false,
            }
        }
        self.barrier.wake.notify_all();
    }
}

thread_local! {
    /// 本线程已持有的闸门键，用于检测同线程重入（debug 构建直接断言失败）。
    static HELD_GATES: RefCell<Vec<GateKey>> = const { RefCell::new(Vec::new()) };
}

/// 进程内写入闸门的键：仓库根 + 可选作品 ID。`None` 表示全仓/跨作品作用域。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct GateKey {
    root: PathBuf,
    artwork_id: Option<String>,
}

fn is_reentrant(key: &GateKey) -> bool {
    HELD_GATES.with(|held| held.borrow().iter().any(|entry| entry == key))
}

fn mark_held(key: &GateKey) {
    HELD_GATES.with(|held| held.borrow_mut().push(key.clone()));
}

fn unmark_held(key: &GateKey) {
    HELD_GATES.with(|held| {
        let mut held = held.borrow_mut();
        if let Some(index) = held.iter().position(|entry| entry == key) {
            held.remove(index);
        }
    });
}

static GATES: OnceLock<Mutex<HashMap<GateKey, Arc<Gate>>>> = OnceLock::new();

/// 等待该仓库的进程内写入闸门被释放，最多等待 `timeout`。返回 `true` 表示
/// 观测到一次释放（或等待开始时闸门已经空闲），`false` 表示超时或被取消。
/// 超时只是防信号丢失，调用方仍应重新检查闸门。
#[cfg_attr(not(test), allow(dead_code))] // 生产路径使用 scoped 版本；兼容入口供测试与旧调用。
pub(crate) fn wait_for_write_gate_release(
    root: &Path,
    timeout: Duration,
    cancel: &CancelToken,
) -> bool {
    wait_for_write_gate_release_scoped(root, None, timeout, cancel)
}

/// 等待指定作品作用域的闸门释放；`None` 表示全仓闸门。
pub(crate) fn wait_for_write_gate_release_scoped(
    root: &Path,
    artwork_id: Option<&str>,
    timeout: Duration,
    cancel: &CancelToken,
) -> bool {
    let gate = {
        let registry = gate_registry()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        registry.get(&gate_key(root, artwork_id)).cloned()
    };
    // 闸门已经回收：没有本进程写者占用，按「已释放」处理。
    let Some(gate) = gate else {
        return true;
    };
    let deadline = Instant::now() + timeout;
    let mut state = gate.lock_state();
    let start = state.release_generation;
    if !state.holding {
        return true;
    }
    state.release_waiters += 1;
    let observed = loop {
        if !state.holding || state.release_generation != start {
            break true;
        }
        if cancel.is_cancelled() {
            break false;
        }
        let now = Instant::now();
        if now >= deadline {
            break false;
        }
        let (next, _) = gate
            .wake
            .wait_timeout(state, deadline - now)
            .unwrap_or_else(|poison| poison.into_inner());
        state = next;
    };
    state.release_waiters -= 1;
    observed
}

/// 只在测试里使用：确认某个线程已经真正进入等待，避免「通知早于等待」造成
/// 假阴性。
#[cfg(test)]
pub(crate) fn gate_release_waiter_count(root: &Path) -> usize {
    let gate = {
        let registry = gate_registry()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        registry.get(&gate_key(root, None)).cloned()
    };
    gate.map_or(0, |gate| gate.lock_state().release_waiters)
}

/// 唤醒所有等待闸门释放的后台任务。应用退出时调用，避免调度线程在兜底超时前
/// 无法被 join。
pub(crate) fn wake_write_gate_waiters() {
    let gates = {
        let registry = gate_registry()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        registry.values().cloned().collect::<Vec<_>>()
    };
    for gate in gates {
        gate.wake.notify_all();
    }
}

fn gate_registry() -> &'static Mutex<HashMap<GateKey, Arc<Gate>>> {
    GATES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 闸门键：`canonicalize` 让 `F:\repo`、`f:\REPO` 与短路径映射到同一把闸门；
/// 路径尚不存在时退回原路径（此时两侧的判定同样只是「目录不存在」，不进入闸门）。
fn gate_key(root: &Path, artwork_id: Option<&str>) -> GateKey {
    GateKey {
        root: root.canonicalize().unwrap_or_else(|_| root.to_path_buf()),
        artwork_id: artwork_id.map(str::to_owned),
    }
}

fn gate_entry(root: &Path, artwork_id: Option<&str>) -> (GateKey, Arc<Gate>) {
    let key = gate_key(root, artwork_id);
    let mut registry = gate_registry()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if let Some(gate) = registry.get(&key) {
        return (key, gate.clone());
    }
    let gate = Arc::new(Gate {
        state: Mutex::new(GateState::default()),
        wake: Condvar::new(),
        retired: AtomicBool::new(false),
    });
    registry.insert(key.clone(), gate.clone());
    (key, gate)
}

/// 取得全仓写入闸门。作品级写者应使用 [`acquire_write_gate_scoped`]。
#[cfg_attr(not(test), allow(dead_code))] // 生产路径使用 scoped 版本；兼容入口供测试与旧调用。
pub(crate) fn acquire_write_gate(
    root: &Path,
    priority: WritePriority,
    wait: WaitPolicy,
    cancel: &CancelToken,
) -> Result<WriteGateGuard, GateError> {
    acquire_write_gate_scoped(root, None, priority, wait, cancel)
}

/// 取得指定作用域的进程内写入闸门。返回的守卫在 `Drop` 时释放并唤醒下一个等待者。
///
/// 排队顺序：Shutdown > Foreground > Interactive；同优先级先到先得。
/// `Background` 与 [`WaitPolicy::Try`] 不排队，占用时立即返回 [`GateError::Busy`]。
pub(crate) fn acquire_write_gate_scoped(
    root: &Path,
    artwork_id: Option<&str>,
    priority: WritePriority,
    wait: WaitPolicy,
    cancel: &CancelToken,
) -> Result<WriteGateGuard, GateError> {
    let deadline = match wait {
        WaitPolicy::Try => None,
        WaitPolicy::Until(at) => Some(at),
    };
    loop {
        let (key, gate) = gate_entry(root, artwork_id);
        if is_reentrant(&key) {
            // 非重入是调用方缺陷：生产环境直接失败（不能等自己），debug 构建断言。
            log::error!(
                "[gate] re-entrant repository write gate acquisition on the same thread: path={}, artwork={}",
                key.root.display(),
                key.artwork_id.as_deref().unwrap_or("")
            );
            debug_assert!(false, "repository write gate is not re-entrant");
            return Err(GateError::Reentrant);
        }
        match gate.acquire(priority, deadline, cancel) {
            Ok(GateOutcome::Acquired) => {
                mark_held(&key);
                return Ok(WriteGateGuard { key, gate });
            }
            // 闸门已被回收（取到 `Arc` 之后才被回收，或等待期间被回收）：重新从
            // 注册表取新闸门。被回收的闸门已移出注册表，因此这里最多重试一次。
            Ok(GateOutcome::Retired) => continue,
            Err(error) => return Err(error),
        }
    }
}

/// 进程内写入闸门的持有证明。`Drop` 时释放并把等待者从空闸门里清理掉。
#[must_use = "持锁证明必须持有到写操作结束；立即丢弃等于没有互斥"]
pub(crate) struct WriteGateGuard {
    key: GateKey,
    gate: Arc<Gate>,
}

impl std::fmt::Debug for WriteGateGuard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WriteGateGuard")
            .field("root", &self.key.root)
            .field("artwork_id", &self.key.artwork_id)
            .finish()
    }
}

/// 当前登记在某仓库闸门上的等待者数量。只用于测试断言「等待者已出队」。
#[cfg(test)]
pub(crate) fn gate_waiter_count(root: &Path) -> usize {
    let key = gate_key(root, None);
    let registry = gate_registry()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    registry
        .get(&key)
        .map_or(0, |gate| gate.lock_state().waiters.len())
}

impl Drop for WriteGateGuard {
    fn drop(&mut self) {
        unmark_held(&self.key);
        {
            let mut state = self.gate.lock_state();
            state.holding = false;
            state.release_generation = state.release_generation.wrapping_add(1);
        }
        self.gate.wake.notify_all();
        // 空闲闸门从注册表移除：切仓库后不泄漏，内存也不会随仓库数增长。
        // 锁序固定为「注册表 → 闸门」，与获取路径一致。判定空闲、标记 retired 与
        // 移出注册表在同一段持有闸门锁的临界区里完成，与获取路径的「查 retired →
        // 置 holding」互斥，因此不会出现「一边回收、另一边却抢到已被移出的闸门」。
        let mut registry = gate_registry()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let state = self.gate.lock_state();
        if state.holding || !state.waiters.is_empty() {
            return;
        }
        if registry
            .get(&self.key)
            .is_some_and(|current| Arc::ptr_eq(current, &self.gate))
        {
            self.gate.retired.store(true, Ordering::SeqCst);
            registry.remove(&self.key);
        }
    }
}

/// 外置作品作品根的诊断元数据。字段与仓库 owner 侧车同一口径。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArtworkOwner {
    pub(crate) pid: u32,
    pub(crate) process_started_ms: i64,
    pub(crate) app_version: String,
    pub(crate) role: String,
    pub(crate) repository: String,
    pub(crate) operation: String,
    pub(crate) heartbeat_ms: i64,
}

struct ArtworkLockInner {
    connection: Mutex<Option<Connection>>,
    owner_path: PathBuf,
}

struct ArtworkLockEntry {
    inner: Arc<ArtworkLockInner>,
    users: usize,
}

static ARTWORK_LOCKS: OnceLock<Mutex<HashMap<(PathBuf, PathBuf), ArtworkLockEntry>>> =
    OnceLock::new();

fn artwork_registry() -> &'static Mutex<HashMap<(PathBuf, PathBuf), ArtworkLockEntry>> {
    ARTWORK_LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

impl Drop for ArtworkLockInner {
    fn drop(&mut self) {
        // 先移除元数据再释放锁：下一个持有者取得锁时不会误读本进程的残留。
        let _ = fs::remove_file(&self.owner_path);
        if let Some(connection) = self
            .connection
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
        {
            let _ = connection.execute_batch("ROLLBACK;");
        }
    }
}

/// 作品根的跨进程锁。同一个外置作品在两个仓库里同时打开时，第二个写者立即被拒。
///
/// 与仓库 owner lock 同一套存活判定：锁只在一次作品写操作期间持有，`BEGIN IMMEDIATE`
/// 就是唯一存活证明，进程退出即自动释放；sidecar 元数据只用于诊断。同一进程内按
/// 作品根引用计数共享，不同作品的写可以并行。
#[must_use = "持锁证明必须持有到写操作结束；立即丢弃等于没有互斥"]
pub(crate) struct ArtworkLock {
    key: (PathBuf, PathBuf),
    inner: Option<Arc<ArtworkLockInner>>,
}

impl ArtworkLock {
    /// 为作品作用域命令取锁：库内作品不取，外置作品按物理作品根取。
    pub(crate) fn for_artwork(
        repository_root: &Path,
        artwork_id: &str,
        role: &str,
        operation: &str,
    ) -> Result<Option<Self>, OwnerLockError> {
        let handle = crate::storage::ArtworkHandle::new(repository_root, artwork_id)
            .map_err(OwnerLockError::Io)?;
        if !handle.is_external() {
            return Ok(None);
        }
        Self::acquire(handle.root(), repository_root, role, operation).map(Some)
    }

    /// 取得外置作品作品根的锁。作品根或作品库不可达时不创建锁文件，直接返回离线错误。
    ///
    /// 判据与备份、空间页、管理页的“可达”同一处：文件夹在但 `artwork.sqlite3` 不在
    /// 也算离线。只看到文件夹不能说明数据还在——挂错盘时同一个路径下可能是另一个
    /// 文件夹，在那里写锁库等于把运行时文件放进别人的目录，也违反“离线不取锁”。
    /// 区分“不存在”与“读不到”：文件夹在读不到（权限）时按读取失败回报，不冒充离线。
    pub(crate) fn acquire(
        artwork_root: &Path,
        repository_root: &Path,
        role: &str,
        operation: &str,
    ) -> Result<Self, OwnerLockError> {
        crate::storage::probe_artwork_root(artwork_root)
            .map_err(|error| artwork_root_lock_error(artwork_root, error))?;
        Self::acquire_loose(artwork_root, repository_root, role, operation)
    }

    /// 作品库尚不存在时取锁，只要求文件夹在。
    ///
    /// 两个合法用途：导入到空文件夹新建作品（作品库由本次写入产生），以及清理一个
    /// 已删掉作品库、只剩残留受管条目的作品根。其余写路径一律用 [`Self::acquire`]，
    /// 否则“挂错盘”时会在别的文件夹里留下锁库。
    pub(crate) fn acquire_loose(
        artwork_root: &Path,
        repository_root: &Path,
        role: &str,
        operation: &str,
    ) -> Result<Self, OwnerLockError> {
        crate::storage::probe_artwork_directory(artwork_root)
            .map_err(|error| artwork_root_lock_error(artwork_root, error))?;
        let key = artwork_root
            .canonicalize()
            .unwrap_or_else(|_| artwork_root.to_path_buf());
        // 注册表按「作品根 + 仓库根」共享：同一仓库内的重复取锁复用同一把锁，
        // 不同仓库在同一进程里打开同一个外置作品时仍会走到 SQLite 争锁并被拒，
        // 不会被共享成一把。
        let repository = repository_root
            .canonicalize()
            .unwrap_or_else(|_| repository_root.to_path_buf());
        let registry_key = (key, repository);
        let mut registry = artwork_registry()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(entry) = registry.get_mut(&registry_key) {
            entry.users += 1;
            return Ok(Self {
                key: registry_key,
                inner: Some(entry.inner.clone()),
            });
        }

        let connection = open_artwork_lock_database(&registry_key.0)?;
        if let Err(error) = connection.execute_batch("BEGIN IMMEDIATE") {
            return Err(if is_sqlite_busy(&error) {
                let owner = read_artwork_owner(&registry_key.0);
                match &owner {
                    Some(owner) => log::warn!(
                        "[artwork-lock] busy: pid={}, repository={}, operation={}",
                        owner.pid,
                        owner.repository,
                        owner.operation
                    ),
                    None => log::warn!("[artwork-lock] busy: owner metadata unavailable"),
                }
                OwnerLockError::ArtworkBusy(owner)
            } else {
                OwnerLockError::Io(
                    AppError::io(keys::errors::repository_lock::IO_ARTWORK_LOCK)
                        .with_param("error", error),
                )
            });
        }
        let owner = ArtworkOwner {
            pid: process::id(),
            process_started_ms: process_started_ms(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            role: role.to_owned(),
            repository: repository_root.to_string_lossy().into_owned(),
            operation: operation.to_owned(),
            heartbeat_ms: now_ms(),
        };
        let owner_path = artwork_owner_path(&registry_key.0);
        if let Err(error) = write_artwork_owner_file(&owner_path, &owner) {
            let _ = connection.execute_batch("ROLLBACK;");
            return Err(OwnerLockError::Io(error));
        }
        let inner = Arc::new(ArtworkLockInner {
            connection: Mutex::new(Some(connection)),
            owner_path,
        });
        registry.insert(
            registry_key.clone(),
            ArtworkLockEntry {
                inner: inner.clone(),
                users: 1,
            },
        );
        Ok(Self {
            key: registry_key,
            inner: Some(inner),
        })
    }
}

impl std::fmt::Debug for ArtworkLock {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ArtworkLock")
            .field("root", &self.key.0)
            .field("repository", &self.key.1)
            .finish()
    }
}

impl Drop for ArtworkLock {
    fn drop(&mut self) {
        let Some(inner) = self.inner.take() else {
            return;
        };
        let mut registry = artwork_registry()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let is_last = match registry.get_mut(&self.key) {
            Some(entry) if entry.users > 1 => {
                entry.users -= 1;
                false
            }
            Some(_) => true,
            None => false,
        };
        if is_last {
            registry.remove(&self.key);
            // 最后一个句柄必须在注册表锁内完成 SQLite 锁释放：与仓库 owner lock 同一
            // 口径。反过来先放开注册表，同一进程的新获取会先看到“没人持有”，再去碰
            // 仍是 `BEGIN IMMEDIATE` 的旧连接，把一次同进程的正常交接误报成
            // `SQLITE_BUSY`（「另一个仓库在用」）。
            drop(inner);
            drop(registry);
        } else {
            drop(registry);
            drop(inner);
        }
    }
}

/// 判断作品根运行时文件（锁库、SQLite 侧车与 owner 元数据）。
///
/// 作品根在用户自己的文件夹里，只认精确文件名与 SQLite 的固定侧车后缀：
/// 用宽前缀会把用户建的 `.lilith-artwork-lock-notes` 也当成运行时文件，既不进
/// 「非作品条目」统计，又会在目录收尾时被删掉。
pub(crate) fn is_artwork_runtime_artifact(name: &str) -> bool {
    if name == ARTWORK_OWNER_FILE_NAME {
        return true;
    }
    const LOCK_SIDECARS: [&str; 4] = ["", "-wal", "-shm", "-journal"];
    LOCK_SIDECARS
        .iter()
        .any(|suffix| name.strip_prefix(ARTWORK_LOCK_FILE_NAME) == Some(*suffix))
}

fn artwork_owner_path(artwork_root: &Path) -> PathBuf {
    artwork_root.join(ARTWORK_OWNER_FILE_NAME)
}

fn read_artwork_owner(artwork_root: &Path) -> Option<ArtworkOwner> {
    let text = fs::read_to_string(artwork_owner_path(artwork_root)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_artwork_owner_file(path: &Path, owner: &ArtworkOwner) -> Result<(), AppError> {
    let bytes = serde_json::to_vec_pretty(owner).map_err(|error| {
        AppError::internal(keys::errors::repository_lock::WRITE_ARTWORK_OWNER_FILE)
            .with_param("error", error)
    })?;
    fs::write(path, bytes).map_err(|error| {
        AppError::io(keys::errors::repository_lock::write_artwork_owner_file::WRITE_ARTWORK_LOCK_METADATA_FAILED)
            .with_param("error", error)
    })
}

fn open_artwork_lock_database(artwork_root: &Path) -> Result<Connection, OwnerLockError> {
    let path = artwork_root.join(ARTWORK_LOCK_FILE_NAME);
    let connection = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )
    .map_err(|error| {
        OwnerLockError::Io(
            AppError::io(keys::errors::repository_lock::IO_OPEN_ARTWORK_LOCK)
                .with_param("error", error),
        )
    })?;
    connection.busy_timeout(Duration::ZERO).map_err(|error| {
        OwnerLockError::Io(
            AppError::io(keys::errors::repository_lock::IO_CONFIGURE_ARTWORK_LOCK)
                .with_param("error", error),
        )
    })?;
    Ok(connection)
}

fn is_sqlite_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

/// 持有期间独占仓库写入的 owner lock。
///
/// 同一进程内改为**引用计数共享**：第一个写者取得跨进程锁，后续同进程写者共享
/// 同一个 SQLite 锁；最后一个写者释放。这样不同作品的写可以在进程内并行，而
/// 另一个进程仍然立即被拒绝。每个句柄仍各自持有自己的进程内闸门（可按作品分）。
#[must_use = "持锁证明必须持有到写操作结束；立即丢弃等于没有互斥"]
pub(crate) struct RepositoryOwnerLock {
    key: PathBuf,
    inner: Option<Arc<OwnerLockInner>>,
    /// 进程内排队闸门。`acquire`（零等待、不排队）保持 `None`。
    /// `Drop` 里最后释放：先放 SQLite 锁，再放闸门。
    gate: Option<WriteGateGuard>,
    /// 作品作用域写命令额外持有的作品根跨进程锁；库内作品或全仓命令为 `None`。
    /// `Drop` 里最先释放：仓库锁释放后不能再留着它把下一位写者误判成冲突。
    artwork_lock: Option<ArtworkLock>,
}

struct OwnerLockInner {
    connection: Mutex<Option<Connection>>,
    owner_path: PathBuf,
    heartbeat_stop: Option<mpsc::Sender<()>>,
    heartbeat_thread: Option<thread::JoinHandle<()>>,
    record: Arc<Mutex<RepositoryOwner>>,
}

struct OwnerEntry {
    inner: Arc<OwnerLockInner>,
    users: usize,
}

static OWNER_LOCKS: OnceLock<Mutex<HashMap<PathBuf, OwnerEntry>>> = OnceLock::new();

fn owner_registry() -> &'static Mutex<HashMap<PathBuf, OwnerEntry>> {
    OWNER_LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

impl Drop for OwnerLockInner {
    fn drop(&mut self) {
        if let Some(stop) = self.heartbeat_stop.take() {
            let _ = stop.send(());
        }
        if let Some(handle) = self.heartbeat_thread.take() {
            let _ = handle.join();
        }
        // 先移除元数据再释放锁：下一个 owner 取得锁时不会误读本进程的残留。
        let _ = fs::remove_file(&self.owner_path);
        if let Some(connection) = self
            .connection
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
        {
            let _ = connection.execute_batch("ROLLBACK;");
        }
    }
}

impl OwnerLockInner {
    fn mark_shared(&self) {
        let next = match self.record.lock() {
            Ok(mut record) => {
                if record.shared {
                    return;
                }
                record.shared = true;
                record.operation = format!("{} (+shared)", record.operation);
                record.clone()
            }
            Err(_) => return,
        };
        if let Err(error) = write_owner_file(&self.owner_path, &next) {
            log::warn!("[owner] failed to refresh shared owner metadata: {error}");
        }
    }
}

impl RepositoryOwnerLock {
    /// 对一次仓库写操作取得独占锁。调用方必须保证 `root` 已存在。
    ///
    /// 零等待、不排队：`probe` 之外的调用方应优先用 [`Self::acquire_queued`]，
    /// 否则同进程的两条写路径会互相以 `repository_busy` 拒绝。headless 是单进程
    /// 单命令，仍然用它。
    #[cfg_attr(not(feature = "headless"), allow(dead_code))] // headless 与测试使用。
    pub(crate) fn acquire(
        root: &Path,
        role: &str,
        operation: &str,
    ) -> Result<Self, OwnerLockError> {
        Self::acquire_locked(root, role, operation, None)
    }

    /// 先在本进程的写入闸门里排队，再取跨进程 owner lock。`artwork_id` 为 `None`
    /// 时使用全仓闸门；作品级写者传入作品 ID，与同一作品串行、与其它作品并行。
    ///
    /// 跨进程语义不变：SQLite 侧仍是零等待的 `BEGIN IMMEDIATE`，另一个进程持锁时
    /// 立即返回 [`OwnerLockError::Busy`]（此时刚取得的闸门随之释放）。
    pub(crate) fn acquire_queued(
        root: &Path,
        role: &str,
        operation: &str,
        artwork_id: Option<&str>,
        priority: WritePriority,
        wait: WaitPolicy,
        cancel: &CancelToken,
    ) -> Result<Self, OwnerLockError> {
        if !root.is_dir() {
            return Err(OwnerLockError::Io(AppError::not_found(
                keys::errors::repository_lock::REPOSITORY_DIR_MISSING,
            )));
        }
        let gate = acquire_write_gate_scoped(root, artwork_id, priority, wait, cancel)
            .map_err(owner_lock_gate_error)?;
        Self::acquire_locked(root, role, operation, Some(gate))
    }

    fn acquire_locked(
        root: &Path,
        role: &str,
        operation: &str,
        gate: Option<WriteGateGuard>,
    ) -> Result<Self, OwnerLockError> {
        if !root.is_dir() {
            return Err(OwnerLockError::Io(AppError::not_found(
                keys::errors::repository_lock::REPOSITORY_DIR_MISSING,
            )));
        }
        // 维护租约在升级期间拒绝一切新写者；升级执行器自己不经过 owner lock。
        match maintenance_status(root).map_err(OwnerLockError::Io)? {
            Some(status) if !status.expired => {
                return Err(OwnerLockError::MaintenanceBusy(status.record));
            }
            Some(status) => return Err(OwnerLockError::MaintenanceStale(status.record)),
            None => {}
        }
        let key = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let mut registry = owner_registry()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(entry) = registry.get_mut(&key) {
            entry.users += 1;
            let inner = entry.inner.clone();
            drop(registry);
            inner.mark_shared();
            log::debug!(
                "[owner] shared by another in-process writer: operation={operation}, role={role}"
            );
            return Ok(Self {
                key,
                inner: Some(inner),
                gate,
                artwork_lock: None,
            });
        }

        let connection = open_lock_database(root).map_err(OwnerLockError::Io)?;
        match connection.execute_batch("BEGIN IMMEDIATE;") {
            Ok(()) => {}
            Err(rusqlite::Error::SqliteFailure(inner, _))
                if inner.code == rusqlite::ErrorCode::DatabaseBusy =>
            {
                let owner = read_owner(root);
                match &owner {
                    Some(owner) => log::warn!(
                        "[owner] repository write lock busy: {} same_process={}",
                        owner.describe(),
                        owner.pid == process::id()
                    ),
                    None => {
                        log::warn!("[owner] repository write lock busy: owner metadata unavailable")
                    }
                }
                // gate 随局部变量一起在这里释放：跨进程拒绝不占用进程内排队位。
                return Err(OwnerLockError::Busy(owner));
            }
            Err(error) => {
                return Err(OwnerLockError::Io(
                    AppError::io(keys::errors::repository_lock::IO_REPOSITORY_LOCK)
                        .with_param("error", error),
                ));
            }
        }

        // 取得内核锁即可证明旧 owner 已失效（含未清理的强杀残留）。直接覆盖其
        // 元数据并留下一条可检索的记录，不做 PID 判定。
        if let Some(stale) = read_owner(root) {
            log::warn!("[owner] replacing stale owner: {}", stale.describe());
        }
        let record = RepositoryOwner {
            pid: process::id(),
            process_started_ms: process_started_ms(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            role: role.to_owned(),
            operation: operation.to_owned(),
            run_id: crate::app::diagnostics::run_id().to_owned(),
            heartbeat_ms: now_ms(),
            shared: false,
        };
        let owner_path = root.join(OWNER_FILE_NAME);
        if let Err(error) = write_owner_file(&owner_path, &record) {
            // 元数据失败不影响锁本身；只留下告警。
            log::warn!("[owner] failed to write owner metadata: {error}");
        }
        log::debug!(
            "[owner] acquired: pid={}, role={}, operation={}",
            record.pid,
            record.role,
            record.operation
        );

        let record = Arc::new(Mutex::new(record));
        let (stop_tx, stop_rx) = mpsc::channel();
        let heartbeat_path = owner_path.clone();
        let heartbeat_record = record.clone();
        let heartbeat_thread = thread::spawn(move || loop {
            match stop_rx.recv_timeout(HEARTBEAT_INTERVAL) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let next = match heartbeat_record.lock() {
                        Ok(mut record) => {
                            record.heartbeat_ms = now_ms();
                            record.clone()
                        }
                        Err(_) => break,
                    };
                    if let Err(error) = write_owner_file(&heartbeat_path, &next) {
                        log::warn!("[owner] failed to refresh owner heartbeat: {error}");
                    }
                }
            }
        });

        let inner = Arc::new(OwnerLockInner {
            connection: Mutex::new(Some(connection)),
            owner_path,
            heartbeat_stop: Some(stop_tx),
            heartbeat_thread: Some(heartbeat_thread),
            record,
        });
        registry.insert(
            key.clone(),
            OwnerEntry {
                inner: inner.clone(),
                users: 1,
            },
        );
        drop(registry);
        Ok(Self {
            key,
            inner: Some(inner),
            gate,
            artwork_lock: None,
        })
    }
}

impl RepositoryOwnerLock {
    /// 把作品根跨进程锁挂到同一个守卫上：两者由同一守卫持有，释放时先作品锁、
    /// 后仓库锁，不在仓库锁已释放后还拿作品锁拒绝下一位写者。
    pub(crate) fn with_artwork_lock(mut self, artwork_lock: Option<ArtworkLock>) -> Self {
        self.artwork_lock = artwork_lock;
        self
    }
}

impl std::fmt::Debug for RepositoryOwnerLock {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RepositoryOwnerLock")
            .field("key", &self.key)
            .finish()
    }
}

impl Drop for RepositoryOwnerLock {
    fn drop(&mut self) {
        // 先放作品锁，再放仓库锁：本进程写入已结束，另一个仓库拿到自己的仓库锁
        // 后不应再被这里残留的作品锁误判为「正在被另一个仓库使用」。反过来先放
        // 仓库锁会留下这个窗口——同一仓库的下一位写者也可能短暂被作品锁拒绝。
        drop(self.artwork_lock.take());
        let inner = self.inner.take();
        let mut registry = owner_registry()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let is_last = registry.get_mut(&self.key).is_some_and(|entry| {
            entry.users = entry.users.saturating_sub(1);
            entry.users == 0
        });
        if is_last {
            registry.remove(&self.key);
            // 最后一个句柄必须在注册表锁内完成 SQLite 锁释放：否则同一进程的新写者
            // 可能在旧连接 ROLLBACK 之前抢到注册表并拿到一次「跨进程占用」。
            drop(inner);
            drop(registry);
        } else {
            drop(registry);
            drop(inner);
        }
        // 释放顺序：先放 SQLite 锁，再放进程内闸门。反过来会让下一个本进程写者
        // 先拿到闸门、再被自己进程的 SQLite 锁拒绝。
        drop(self.gate.take());
    }
}

/// 升级维护租约的持有证明。`Drop` 时停止心跳并清除记录；进程崩溃时记录留下，
/// 由心跳过期判定为中断。
#[must_use = "维护租约必须持有到升级提交或回退结束；立即丢弃等于没有互斥"]
pub(crate) struct MaintenanceLease {
    root: PathBuf,
    batch_id: String,
    heartbeat_stop: Option<mpsc::Sender<()>>,
    heartbeat_thread: Option<thread::JoinHandle<()>>,
    signal: Arc<MaintenanceSignal>,
}

/// 维护租约在本进程内的存活信号，由心跳线程与 `checkpoint` 读写。
///
/// 租约的**存活判定**始终在锁库里（其它进程只能看到墙钟心跳）；这里的信号只回答
/// 「我还是不是那个持约人」：心跳刷新发现记录已不属于本批次，就置位，升级执行器
/// 在下一个破坏性步骤检查点立刻停手——即使墙钟前跳让别人误判过期并接管，也不会
/// 变成两个进程同时改写仓库。
#[derive(Debug, Default)]
struct MaintenanceSignal {
    taken_over: AtomicBool,
}

impl MaintenanceLease {
    /// 取得升级维护租约。
    ///
    /// - 已有有效租约：`MaintenanceBusy`；
    /// - 已有租约但心跳过期：只有 `take_over_expired` 为真时才覆盖，否则
    ///   `MaintenanceStale`，要求调用方先取得用户确认；
    /// - 同时有写者持有 owner lock：按 `Busy` 返回，升级不能与写操作并发。
    pub(crate) fn acquire(
        root: &Path,
        role: &str,
        batch_id: &str,
        take_over_expired: bool,
    ) -> Result<Self, OwnerLockError> {
        if !root.is_dir() {
            return Err(OwnerLockError::Io(AppError::not_found(
                keys::errors::repository_lock::REPOSITORY_DIR_MISSING,
            )));
        }
        let connection = open_lock_database(root).map_err(OwnerLockError::Io)?;
        match connection.execute_batch("BEGIN IMMEDIATE;") {
            Ok(()) => {}
            Err(rusqlite::Error::SqliteFailure(inner, _))
                if inner.code == rusqlite::ErrorCode::DatabaseBusy =>
            {
                let owner = read_owner(root);
                if let Some(owner) = &owner {
                    log::warn!(
                        "[maintenance] repository write lock busy while acquiring maintenance lease: {}",
                        owner.describe()
                    );
                }
                return Err(OwnerLockError::Busy(owner));
            }
            Err(error) => {
                return Err(OwnerLockError::Io(
                    AppError::io(keys::errors::repository_lock::IO_MAINTENANCE_LEASE)
                        .with_param("error", error),
                ));
            }
        }

        let existing = read_maintenance_connection(&connection).map_err(OwnerLockError::Io)?;
        let now = now_ms();
        if let Some(record) = existing {
            let expired = now.saturating_sub(record.heartbeat_ms) > MAINTENANCE_STALE_AFTER_MS;
            if !expired {
                let _ = connection.execute_batch("ROLLBACK;");
                return Err(OwnerLockError::MaintenanceBusy(record));
            }
            if !take_over_expired {
                let _ = connection.execute_batch("ROLLBACK;");
                return Err(OwnerLockError::MaintenanceStale(record));
            }
            log::warn!(
                "[maintenance] taking over an expired maintenance lease: {}",
                record.describe()
            );
        }

        let record = MaintenanceRecord {
            pid: process::id(),
            role: role.to_owned(),
            batch_id: batch_id.to_owned(),
            started_ms: now,
            heartbeat_ms: now,
        };
        let written = (|| -> Result<(), AppError> {
            connection
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS maintenance (
                       id INTEGER PRIMARY KEY CHECK (id = 1),
                       pid INTEGER NOT NULL,
                       role TEXT NOT NULL,
                       batch_id TEXT NOT NULL,
                       started_ms INTEGER NOT NULL,
                       heartbeat_ms INTEGER NOT NULL
                     );",
                )
                .map_err(|error| {
                    AppError::io(keys::errors::repository_lock::ACQUIRE).with_param("error", error)
                })?;
            connection
                .execute(
                    "INSERT INTO maintenance (id, pid, role, batch_id, started_ms, heartbeat_ms)
                     VALUES (1, ?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(id) DO UPDATE SET
                       pid = excluded.pid,
                       role = excluded.role,
                       batch_id = excluded.batch_id,
                       started_ms = excluded.started_ms,
                       heartbeat_ms = excluded.heartbeat_ms",
                    rusqlite::params![
                        record.pid,
                        record.role,
                        record.batch_id,
                        record.started_ms,
                        record.heartbeat_ms
                    ],
                )
                .map_err(|error| {
                    AppError::io(
                        keys::errors::repository_lock::acquire::WRITE_MAINTENANCE_OCCUPANCY_FAILED,
                    )
                    .with_param("error", error)
                })?;
            connection.execute_batch("COMMIT;").map_err(|error| {
                AppError::internal(
                    keys::errors::repository_lock::acquire::SAVE_MAINTENANCE_OCCUPANCY_FAILED,
                )
                .with_param("error", error)
            })
        })();
        drop(connection);
        if let Err(error) = written {
            return Err(OwnerLockError::Io(error));
        }
        log::info!(
            "[maintenance] acquired: pid={}, role={}, batch_id={}",
            record.pid,
            record.role,
            record.batch_id
        );

        let heartbeat_root = root.to_path_buf();
        let heartbeat_batch = batch_id.to_owned();
        let signal = Arc::new(MaintenanceSignal {
            taken_over: AtomicBool::new(false),
        });
        let heartbeat_signal = signal.clone();
        let (stop_tx, stop_rx) = mpsc::channel();
        let heartbeat_thread = thread::spawn(move || {
            // 间隔用单调时钟量：墙钟前跳或系统休眠不会让「真实经过了多久」失真。
            let mut last_tick = Instant::now();
            loop {
                match stop_rx.recv_timeout(MAINTENANCE_HEARTBEAT_INTERVAL) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let elapsed = last_tick.elapsed();
                        last_tick = Instant::now();
                        if elapsed
                            > MAINTENANCE_HEARTBEAT_INTERVAL
                                .saturating_mul(MAINTENANCE_HEARTBEAT_DELAY_FACTOR)
                        {
                            log::warn!(
                                "[maintenance] heartbeat tick delayed by {elapsed:?} (process suspended or starved); another process may judge the lease stale"
                            );
                        }
                        if !refresh_lease(&heartbeat_root, &heartbeat_batch, &heartbeat_signal) {
                            // 记录已不属于本批次：别人接管了这次升级，停止刷新并
                            // 让 `checkpoint` 把执行器拦在下一个破坏性步骤之前。
                            break;
                        }
                    }
                }
            }
        });

        Ok(Self {
            root: root.to_path_buf(),
            batch_id: batch_id.to_owned(),
            heartbeat_stop: Some(stop_tx),
            heartbeat_thread: Some(heartbeat_thread),
            signal,
        })
    }

    /// 破坏性步骤前的检查点：确认本次升级仍然持有维护租约。
    ///
    /// 只有两种情况会让它失败：心跳线程已经发现记录不属于本批次（别的进程接管，
    /// 或用户清掉了过期租约），以及此刻直接读到记录被替换或消失。心跳过期本身
    /// **不**是失败条件——记录仍写着本批次，就说明还没有人接管，本进程可以继续。
    pub(crate) fn checkpoint(&self) -> Result<(), AppError> {
        if self.taken_over() {
            return Err(AppError::internal(
                keys::errors::repository_lock::MAINTENANCE_TAKEN_OVER,
            ));
        }
        match read_maintenance(&self.root)? {
            Some(record) if record.batch_id == self.batch_id => Ok(()),
            Some(record) => {
                self.signal.taken_over.store(true, Ordering::SeqCst);
                log::warn!(
                    "[maintenance] lease was replaced while holding it: ours={}, current={}",
                    self.batch_id,
                    record.batch_id
                );
                Err(AppError::internal(
                    keys::errors::repository_lock::MAINTENANCE_TAKEN_OVER,
                ))
            }
            None => {
                self.signal.taken_over.store(true, Ordering::SeqCst);
                log::warn!(
                    "[maintenance] lease record disappeared while holding it: batch_id={}",
                    self.batch_id
                );
                Err(AppError::internal(
                    keys::errors::repository_lock::MAINTENANCE_TAKEN_OVER,
                ))
            }
        }
    }

    /// 心跳线程是否已经判定租约被接管。只读内存标志，不碰锁库。
    pub(crate) fn taken_over(&self) -> bool {
        self.signal.taken_over.load(Ordering::SeqCst)
    }
}

impl std::fmt::Debug for MaintenanceLease {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MaintenanceLease")
            .field("root", &self.root)
            .field("batch_id", &self.batch_id)
            .finish()
    }
}

impl Drop for MaintenanceLease {
    fn drop(&mut self) {
        if let Some(stop) = self.heartbeat_stop.take() {
            let _ = stop.send(());
        }
        if let Some(handle) = self.heartbeat_thread.take() {
            let _ = handle.join();
        }
        if let Err(error) = clear_maintenance(&self.root, &self.batch_id) {
            log::warn!("[maintenance] failed to clear lease: {error}");
        }
    }
}

/// 刷新一次维护租约心跳。返回 `false` 表示记录已不属于本批次（被接管或被清除），
/// 之后的刷新与破坏性步骤都必须停止。
///
/// 刷新用 `batch_id` 做条件更新：SQLite 的单条 `UPDATE` 是原子的，因此「记录还在
/// 属于我」与「心跳时间被写进记录」不会分开成立。
fn refresh_lease(root: &Path, batch_id: &str, signal: &MaintenanceSignal) -> bool {
    let refreshed_at = now_ms();
    let outcome = (|| -> Result<bool, AppError> {
        let connection = open_lock_database(root)?;
        let updated = connection
            .execute(
                "UPDATE maintenance SET heartbeat_ms = ?1 WHERE id = 1 AND batch_id = ?2",
                rusqlite::params![refreshed_at, batch_id],
            )
            .map_err(|error| {
                AppError::internal(keys::errors::repository_lock::REFRESH_LEASE)
                    .with_param("error", error)
            })?;
        Ok(updated > 0)
    })();
    match outcome {
        Ok(true) => true,
        Ok(false) => {
            signal.taken_over.store(true, Ordering::SeqCst);
            match read_maintenance(root).ok().flatten() {
                Some(record) => log::warn!(
                    "[maintenance] our lease was taken over: ours={}, current={}",
                    batch_id,
                    record.describe()
                ),
                None => {
                    log::warn!("[maintenance] our lease record disappeared: batch_id={batch_id}")
                }
            }
            false
        }
        Err(error) => {
            // 写不进锁库（文件被占用、磁盘故障）只是这一拍心跳失败；租约仍可能
            // 属于本进程，不能据此中止升级，继续下一拍。
            log::warn!("[maintenance] failed to refresh heartbeat: {error}");
            true
        }
    }
}

fn clear_maintenance(root: &Path, batch_id: &str) -> Result<(), AppError> {
    let path = root.join(LOCK_FILE_NAME);
    if !path.is_file() {
        return Ok(());
    }
    let connection = open_lock_database(root)?;
    connection
        .execute(
            "DELETE FROM maintenance WHERE id = 1 AND batch_id = ?1",
            [batch_id],
        )
        .map_err(|error| {
            AppError::internal(keys::errors::repository_lock::CLEAR_MAINTENANCE)
                .with_param("error", error)
        })?;
    Ok(())
}

/// 读取当前维护租约；锁库或表尚不存在时返回 `None`。
pub(crate) fn maintenance_status(root: &Path) -> Result<Option<MaintenanceStatus>, AppError> {
    let Some(record) = read_maintenance(root)? else {
        return Ok(None);
    };
    let expired = now_ms().saturating_sub(record.heartbeat_ms) > MAINTENANCE_STALE_AFTER_MS;
    Ok(Some(MaintenanceStatus { record, expired }))
}

/// 清除心跳已过期的维护租约。有效租约不会被清除；调用方必须先取得用户确认。
///
/// 用于「上次升级被强杀、根库已经是 v7」的场景：此时升级执行器没有可重建的
/// 集合，只能由开始界面显式清除中断标记后继续打开仓库。
pub(crate) fn clear_expired_maintenance(root: &Path) -> Result<(), AppError> {
    let Some(status) = maintenance_status(root)? else {
        return Ok(());
    };
    if !status.expired {
        return Err(AppError::busy(
            keys::errors::repository_lock::MAINTENANCE_BUSY,
        ));
    }
    let connection = open_lock_database(root)?;
    connection
        .execute("DELETE FROM maintenance WHERE id = 1", [])
        .map_err(|error| {
            AppError::internal(keys::errors::repository_lock::CLEAR_EXPIRED_MAINTENANCE)
                .with_param("error", error)
        })?;
    log::warn!(
        "[maintenance] cleared expired lease: {}",
        status.record.describe()
    );
    Ok(())
}

/// 打开仓库前的维护租约检查：升级期间或上次升级中断时拒绝。
pub(crate) fn ensure_no_maintenance(root: &Path) -> Result<(), AppError> {
    match maintenance_status(root)? {
        None => Ok(()),
        Some(status) if status.expired => {
            log::warn!(
                "[maintenance] refusing repository open: {}",
                status.record.describe()
            );
            Err(AppError::busy(
                keys::errors::repository_lock::MAINTENANCE_STALE,
            ))
        }
        Some(status) => {
            log::warn!(
                "[maintenance] refusing repository open while upgrading: {}",
                status.record.describe()
            );
            Err(AppError::busy(
                keys::errors::repository_lock::MAINTENANCE_BUSY,
            ))
        }
    }
}

fn read_maintenance(root: &Path) -> Result<Option<MaintenanceRecord>, AppError> {
    let path = root.join(LOCK_FILE_NAME);
    if !path.is_file() {
        return Ok(None);
    }
    let connection =
        Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|error| {
            AppError::io(keys::errors::repository_lock::READ_MAINTENANCE).with_param("error", error)
        })?;
    connection
        .busy_timeout(Duration::from_millis(1_000))
        .map_err(|error| {
            AppError::internal(
                keys::errors::repository_lock::read_maintenance::CONFIGURE_READ_MAINTENANCE_FAILED,
            )
            .with_param("error", error)
        })?;
    read_maintenance_connection(&connection)
}

fn read_maintenance_connection(
    connection: &Connection,
) -> Result<Option<MaintenanceRecord>, AppError> {
    let has_table: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master
                            WHERE type = 'table' AND name = 'maintenance')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| {
            AppError::internal(keys::errors::repository_lock::READ_MAINTENANCE_CONNECTION)
                .with_param("error", error)
        })?;
    if !has_table {
        return Ok(None);
    }
    connection
        .query_row(
            "SELECT pid, role, batch_id, started_ms, heartbeat_ms
               FROM maintenance WHERE id = 1",
            [],
            |row| {
                Ok(MaintenanceRecord {
                    pid: row.get(0)?,
                    role: row.get(1)?,
                    batch_id: row.get(2)?,
                    started_ms: row.get(3)?,
                    heartbeat_ms: row.get(4)?,
                })
            },
        )
        .optional()
        .map_err(|error| {
            AppError::io(keys::errors::repository_lock::READ_MAINTENANCE).with_param("error", error)
        })
}

fn owner_lock_gate_error(error: GateError) -> OwnerLockError {
    match error {
        GateError::Busy => OwnerLockError::InProcessBusy,
        GateError::TimedOut => OwnerLockError::TimedOut,
        GateError::Cancelled => OwnerLockError::Cancelled,
        GateError::Reentrant => OwnerLockError::Io(AppError::internal(
            keys::errors::repository_lock::IO_REENTRANT_GATE,
        )),
    }
}

/// 零等待取 owner lock：只尝试一次，绝不排队。
///
/// 后台任务与交互写的首轮尝试共用这条策略；`InProcessBusy` / `Busy` 如何映射
/// （后台让位、交互写转排队）由调用方决定。`Try` 不等待，因此取消来源不影响结果。
pub(crate) fn try_acquire(
    root: &Path,
    role: &str,
    operation: &str,
    artwork_id: Option<&str>,
    priority: WritePriority,
) -> Result<RepositoryOwnerLock, OwnerLockError> {
    RepositoryOwnerLock::acquire_queued(
        root,
        role,
        operation,
        artwork_id,
        priority,
        WaitPolicy::Try,
        &CancelToken::standalone(),
    )
}

/// 探测写锁是否被占用：`BEGIN IMMEDIATE` 成功即说明此刻没有写者，随后立即回滚，
/// 不把只读命令变成写者之间的互斥来源。
pub(crate) fn probe(root: &Path) -> Result<(), AppError> {
    if !root.is_dir() {
        return Ok(());
    }
    let path = root.join(LOCK_FILE_NAME);
    // 哨兵库还不存在，说明没有任何进程用过写锁。
    if !path.is_file() {
        return Ok(());
    }
    let connection = open_lock_database(root)?;
    match connection.execute_batch("BEGIN IMMEDIATE;") {
        Ok(()) => connection.execute_batch("ROLLBACK;").map_err(|error| {
            AppError::internal(keys::errors::repository_lock::PROBE).with_param("error", error)
        }),
        Err(rusqlite::Error::SqliteFailure(inner, _))
            if inner.code == rusqlite::ErrorCode::DatabaseBusy =>
        {
            if let Some(owner) = read_owner(root) {
                log::warn!(
                    "[owner] content read refused while a writer holds the lock: {}",
                    owner.describe()
                );
            }
            Err(AppError::busy(
                keys::errors::repository_lock::CONTENT_READ_BUSY,
            ))
        }
        Err(other) => Err(AppError::internal(
            keys::errors::repository_lock::probe::CHECK_REPOSITORY_WRITE_LOCK_FAILED,
        )
        .with_param("error", other)),
    }
}

/// 仓库根目录下的锁库、锁日志与 owner 元数据属于进程级运行时文件，不进入灾备
/// 副本，也不参与未引用文件判定。
pub(crate) fn is_runtime_artifact(relative: &Path) -> bool {
    relative
        .parent()
        .is_some_and(|parent| parent.as_os_str().is_empty())
        && relative.file_name().is_some_and(|name| {
            let name = name.to_string_lossy();
            name == OWNER_FILE_NAME || name.starts_with(".lilith-write-lock")
        })
}

fn owner_path(root: &Path) -> PathBuf {
    root.join(OWNER_FILE_NAME)
}

fn read_owner(root: &Path) -> Option<RepositoryOwner> {
    let path = owner_path(root);
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_owner_file(path: &Path, owner: &RepositoryOwner) -> Result<(), AppError> {
    // 直接覆盖写入而不是临时文件重命名：心跳发生在仓库写操作期间，临时文件会
    // 出现在根目录并被灾备扫描看到。元数据仅是诊断信息，读到半截时可安全忽略。
    let bytes = serde_json::to_vec_pretty(owner).map_err(|error| {
        AppError::internal(keys::errors::repository_lock::WRITE_OWNER_FILE)
            .with_param("error", error)
    })?;
    fs::write(path, bytes).map_err(|error| {
        AppError::io(
            keys::errors::repository_lock::write_owner_file::WRITE_REPOSITORY_LOCK_METADATA_FAILED,
        )
        .with_param("error", error)
    })
}

/// 打开哨兵锁数据库并配置为零等待：这里要的是「立刻判定是否被占用」，而不是排队。
/// 真实写入仍由主库自己的 `busy_timeout` 承担。
fn open_lock_database(root: &Path) -> Result<Connection, AppError> {
    let path = root.join(LOCK_FILE_NAME);
    let connection = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )
    .map_err(|error| {
        AppError::io(keys::errors::repository_lock::OPEN_LOCK_DATABASE).with_param("error", error)
    })?;
    connection.busy_timeout(Duration::ZERO).map_err(|error| {
        AppError::internal(
            keys::errors::repository_lock::open_lock_database::CONFIGURE_REPOSITORY_LOCK_FAILED,
        )
        .with_param("error", error)
    })?;
    Ok(connection)
}

#[cfg(test)]
mod tests {
    use std::{
        sync::mpsc::{self, Receiver, Sender},
        time::Instant,
    };

    use super::*;

    /// 测试用的排队上限：足够覆盖正常路径，又能让「等不到」的用例快速失败。
    const TEST_WAIT: Duration = Duration::from_secs(5);

    /// 轮询直到条件成立（等待者登记是另一线程的行为，无法从外部确认时刻）。
    fn wait_until(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + TEST_WAIT;
        while !condition() {
            assert!(Instant::now() < deadline, "条件在超时前未成立");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// 在一个线程里排队取闸门，抢到后报告标签并等释放信号。
    fn spawn_gate_waiter(
        root: &Path,
        priority: WritePriority,
        label: &'static str,
        entered: Sender<&'static str>,
        release: Receiver<()>,
    ) -> thread::JoinHandle<()> {
        let root = root.to_path_buf();
        thread::spawn(move || {
            let guard = acquire_write_gate(
                &root,
                priority,
                WaitPolicy::Until(Instant::now() + TEST_WAIT),
                &CancelToken::standalone(),
            )
            .expect("排队应在上限内取得闸门");
            entered.send(label).unwrap();
            let _ = release.recv_timeout(TEST_WAIT);
            drop(guard);
        })
    }

    #[test]
    fn a_second_writer_shares_the_owner_lock_within_the_process() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();

        let first = RepositoryOwnerLock::acquire(root, "gui", "library:write").unwrap();
        let second = RepositoryOwnerLock::acquire(root, "gui", "pinBoard:save").unwrap();
        let owner = read_owner(root).expect("共享后侧车元数据应仍可读");
        assert_eq!(owner.operation, "library:write (+shared)");
        assert!(owner.shared);
        assert_eq!(owner.app_version, env!("CARGO_PKG_VERSION"));

        // 第一个句柄释放后锁仍由第二个持有，owner 文件不能被提前删除。
        drop(first);
        assert!(owner_path(root).exists());
        assert!(owner_registry()
            .lock()
            .unwrap()
            .contains_key(&gate_key(root, None).root));
        drop(second);
        assert!(!owner_path(root).exists());
        assert!(!owner_registry()
            .lock()
            .unwrap()
            .contains_key(&gate_key(root, None).root));

        let _ =
            RepositoryOwnerLock::acquire(root, "headless", "commit").expect("释放后应能重新取得锁");
    }

    #[test]
    fn queued_waiters_enter_in_registration_order() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let cancel = CancelToken::standalone();
        let holder =
            acquire_write_gate(root, WritePriority::Interactive, WaitPolicy::Try, &cancel).unwrap();

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_first_tx, release_first_rx) = mpsc::channel();
        let (release_second_tx, release_second_rx) = mpsc::channel();
        let first = spawn_gate_waiter(
            root,
            WritePriority::Interactive,
            "first",
            entered_tx.clone(),
            release_first_rx,
        );
        wait_until(|| gate_waiter_count(root) == 1);
        let second = spawn_gate_waiter(
            root,
            WritePriority::Interactive,
            "second",
            entered_tx,
            release_second_rx,
        );
        wait_until(|| gate_waiter_count(root) == 2);

        drop(holder);
        assert_eq!(
            entered_rx.recv_timeout(TEST_WAIT).unwrap(),
            "first",
            "同优先级必须按登记顺序进入"
        );
        assert!(
            entered_rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "第二个等待者不得在第一个释放前进入"
        );

        release_first_tx.send(()).unwrap();
        assert_eq!(entered_rx.recv_timeout(TEST_WAIT).unwrap(), "second");
        release_second_tx.send(()).unwrap();
        first.join().unwrap();
        second.join().unwrap();
        assert_eq!(gate_waiter_count(root), 0);
    }

    #[test]
    fn a_more_urgent_waiter_overtakes_the_queue() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let cancel = CancelToken::standalone();
        let holder =
            acquire_write_gate(root, WritePriority::Interactive, WaitPolicy::Try, &cancel).unwrap();

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_interactive_tx, release_interactive_rx) = mpsc::channel();
        let (release_foreground_tx, release_foreground_rx) = mpsc::channel();
        let interactive = spawn_gate_waiter(
            root,
            WritePriority::Interactive,
            "interactive",
            entered_tx.clone(),
            release_interactive_rx,
        );
        wait_until(|| gate_waiter_count(root) == 1);
        let foreground = spawn_gate_waiter(
            root,
            WritePriority::Foreground,
            "foreground",
            entered_tx,
            release_foreground_rx,
        );
        wait_until(|| gate_waiter_count(root) == 2);

        drop(holder);
        assert_eq!(
            entered_rx.recv_timeout(TEST_WAIT).unwrap(),
            "foreground",
            "后到但更紧急的写者必须插队"
        );
        release_foreground_tx.send(()).unwrap();
        assert_eq!(entered_rx.recv_timeout(TEST_WAIT).unwrap(), "interactive");
        release_interactive_tx.send(()).unwrap();
        foreground.join().unwrap();
        interactive.join().unwrap();
    }

    #[test]
    fn waiting_past_the_deadline_times_out_and_leaves_the_queue() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let holder = acquire_write_gate(
            root,
            WritePriority::Interactive,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .unwrap();

        // 等待者在另一个线程：同线程重入会被非重入断言直接拦下（见对应用例）。
        let waiter_root = root.to_path_buf();
        let (error, elapsed) = thread::spawn(move || {
            let started = Instant::now();
            let error = acquire_write_gate(
                &waiter_root,
                WritePriority::Interactive,
                WaitPolicy::Until(Instant::now() + Duration::from_millis(50)),
                &CancelToken::standalone(),
            )
            .unwrap_err();
            (error, started.elapsed())
        })
        .join()
        .unwrap();

        assert_eq!(error, GateError::TimedOut);
        assert!(elapsed < TEST_WAIT, "超时必须按截止时刻返回");
        assert_eq!(gate_waiter_count(root), 0, "超时的等待者必须出队");
        assert!(!owner_path(root).exists(), "超时方不得写入 owner 元数据");

        drop(holder);
        let _ = acquire_write_gate(
            root,
            WritePriority::Interactive,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .expect("释放后闸门必须可用");
    }

    #[test]
    fn a_cancelled_waiter_leaves_the_queue_without_a_ghost_wakeup() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let holder = acquire_write_gate(
            root,
            WritePriority::Interactive,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .unwrap();

        let cancel = CancelToken::standalone();
        let waiter_cancel = cancel.clone();
        let waiter_root = root.to_path_buf();
        let waiter = thread::spawn(move || {
            acquire_write_gate(
                &waiter_root,
                WritePriority::Interactive,
                WaitPolicy::Until(Instant::now() + TEST_WAIT),
                &waiter_cancel,
            )
        });
        wait_until(|| gate_waiter_count(root) == 1);
        cancel.cancel();

        assert_eq!(waiter.join().unwrap().unwrap_err(), GateError::Cancelled);
        assert_eq!(gate_waiter_count(root), 0, "取消的等待者必须出队");
        drop(holder);

        // 后续写者不会被「幽灵唤醒」抢走或误判占用。
        let next = acquire_write_gate(
            root,
            WritePriority::Interactive,
            WaitPolicy::Until(Instant::now() + TEST_WAIT),
            &CancelToken::standalone(),
        )
        .expect("释放后闸门必须可用");
        drop(next);
    }

    #[test]
    fn the_barrier_allows_shared_holders_and_excludes_exclusive_ones() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let shared = acquire_barrier(
            root,
            BarrierMode::Shared,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .unwrap();
        let second_shared = acquire_barrier(
            root,
            BarrierMode::Shared,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .unwrap();
        // 有共享持有者时独占立即失败，不排队。
        assert_eq!(
            acquire_barrier(
                root,
                BarrierMode::Exclusive,
                WaitPolicy::Try,
                &CancelToken::standalone(),
            )
            .unwrap_err(),
            GateError::Busy
        );

        drop(shared);
        drop(second_shared);
        let exclusive = acquire_barrier(
            root,
            BarrierMode::Exclusive,
            WaitPolicy::Until(Instant::now() + TEST_WAIT),
            &CancelToken::standalone(),
        )
        .unwrap();
        // 独占期间新的共享请求失败；独占释放后恢复。
        assert_eq!(
            acquire_barrier(
                root,
                BarrierMode::Shared,
                WaitPolicy::Try,
                &CancelToken::standalone(),
            )
            .unwrap_err(),
            GateError::Busy
        );
        drop(exclusive);
        let _ = acquire_barrier(
            root,
            BarrierMode::Shared,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .expect("独占释放后共享屏障必须可用");
    }

    #[test]
    fn a_cross_process_writer_still_refuses_immediately() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        // 直接用一个独立的 SQLite 连接持有 `BEGIN IMMEDIATE`，模拟另一个进程的写者。
        // 同进程的多个 `RepositoryOwnerLock` 现在按引用计数共享，不再互相拒绝。
        let writer = open_lock_database(root).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let owner = RepositoryOwner {
            pid: 999_999,
            process_started_ms: 1,
            app_version: "0.0.0-other".into(),
            role: "headless".into(),
            operation: "compact".into(),
            run_id: "other".into(),
            heartbeat_ms: 1,
            shared: false,
        };
        write_owner_file(&owner_path(root), &owner).unwrap();

        let started = Instant::now();
        let error = RepositoryOwnerLock::acquire_queued(
            root,
            "gui",
            "library:write",
            None,
            WritePriority::Interactive,
            WaitPolicy::Until(Instant::now() + Duration::from_secs(2)),
            &CancelToken::standalone(),
        )
        .unwrap_err();

        match error {
            OwnerLockError::Busy(owner) => {
                assert_eq!(owner.expect("侧车元数据应可读").operation, "compact")
            }
            other => panic!("跨进程占用必须立即拒绝：{other:?}"),
        }
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "跨进程冲突不得排队等待"
        );
        // 跨进程拒绝必须把刚取得的闸门还回去，否则本进程会被自己的失败卡住。
        assert_eq!(gate_waiter_count(root), 0);

        let _ = writer.execute_batch("ROLLBACK;");
        drop(writer);
        let _ = acquire_write_gate(
            root,
            WritePriority::Interactive,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .expect("跨进程拒绝后闸门必须已经释放");
    }

    #[test]
    fn dropping_a_queued_lock_releases_the_gate_and_the_owner_file() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let lock = RepositoryOwnerLock::acquire_queued(
            root,
            "gui",
            "pinBoard:finalize",
            None,
            WritePriority::Shutdown,
            WaitPolicy::Until(Instant::now() + TEST_WAIT),
            &CancelToken::standalone(),
        )
        .unwrap();
        assert!(owner_path(root).exists());

        drop(lock);
        assert!(!owner_path(root).exists());
        let _ = acquire_write_gate(
            root,
            WritePriority::Interactive,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .expect("锁对象销毁后闸门必须可用");
    }

    #[cfg(windows)]
    #[test]
    fn gates_are_keyed_by_the_canonical_path() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let holder = acquire_write_gate(
            root,
            WritePriority::Interactive,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .unwrap();

        // 大小写变体必须映射到同一把闸门，否则同一仓库会出现两把互不相认的闸门。
        // 从另一个线程尝试，避免踩到同线程的非重入断言。
        let variant = PathBuf::from(root.to_string_lossy().to_uppercase());
        let probe = variant.clone();
        let error = thread::spawn(move || {
            acquire_write_gate(
                &probe,
                WritePriority::Interactive,
                WaitPolicy::Try,
                &CancelToken::standalone(),
            )
            .unwrap_err()
        })
        .join()
        .unwrap();
        assert_eq!(error, GateError::Busy);

        drop(holder);
        let _ = acquire_write_gate(
            &variant,
            WritePriority::Interactive,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .expect("释放后变体路径同样可用");
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "not re-entrant")]
    fn the_gate_is_not_reentrant() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let _first = acquire_write_gate(
            root,
            WritePriority::Interactive,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .unwrap();
        // 同线程再取一次会等自己：debug 构建必须断言失败，而不是死锁。
        let _second = acquire_write_gate(
            root,
            WritePriority::Interactive,
            WaitPolicy::Until(Instant::now() + TEST_WAIT),
            &CancelToken::standalone(),
        )
        .unwrap();
    }

    #[test]
    fn stale_owner_metadata_is_overwritten_once_the_kernel_lock_is_free() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let stale = RepositoryOwner {
            pid: 999_999,
            process_started_ms: 1,
            app_version: "0.0.0-stale".into(),
            role: "headless".into(),
            operation: "crashed-commit".into(),
            run_id: "stale".into(),
            heartbeat_ms: 1,
            shared: false,
        };
        write_owner_file(&owner_path(root), &stale).unwrap();

        // 锁未被占用：stale 只表示上一次进程崩溃后残留的元数据，取得锁即覆盖。
        let guard = RepositoryOwnerLock::acquire(root, "gui", "settings:switch").unwrap();
        let current = read_owner(root).expect("取得锁后应写入新的 owner 元数据");
        assert_eq!(current.role, "gui");
        assert_eq!(current.operation, "settings:switch");
        assert_ne!(current.pid, stale.pid);

        drop(guard);
        assert!(!owner_path(root).exists());
    }

    #[test]
    fn content_read_probe_is_refused_while_a_writer_holds_the_lock() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        assert!(probe(root).is_ok());

        let writer = RepositoryOwnerLock::acquire(root, "headless", "compact").unwrap();
        let error = probe(root).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::repository_lock::CONTENT_READ_BUSY),
            "{error}"
        );

        drop(writer);
        assert!(probe(root).is_ok());
    }

    #[test]
    fn waiting_for_a_gate_release_is_woken_by_the_release() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let holder = acquire_write_gate(
            root,
            WritePriority::Interactive,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .unwrap();

        let waiter_root = root.to_path_buf();
        let waiter = thread::spawn(move || {
            wait_for_write_gate_release(&waiter_root, TEST_WAIT, &CancelToken::standalone())
        });
        wait_until(|| gate_release_waiter_count(root) == 1);

        let started = Instant::now();
        drop(holder);
        assert!(waiter.join().unwrap(), "释放闸门必须唤醒等待者");
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn waiting_for_a_gate_release_times_out_without_a_release() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let holder = acquire_write_gate(
            root,
            WritePriority::Interactive,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .unwrap();

        let started = Instant::now();
        assert!(!wait_for_write_gate_release(
            root,
            Duration::from_millis(30),
            &CancelToken::standalone(),
        ));
        assert!(started.elapsed() >= Duration::from_millis(25));
        drop(holder);
    }

    #[test]
    fn waiting_for_a_gate_release_stops_when_the_app_shuts_down() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let holder = acquire_write_gate(
            root,
            WritePriority::Interactive,
            WaitPolicy::Try,
            &CancelToken::standalone(),
        )
        .unwrap();
        let cancel = CancelToken::standalone();
        let waiter_cancel = cancel.clone();
        let waiter_root = root.to_path_buf();
        let waiter = thread::spawn(move || {
            wait_for_write_gate_release(&waiter_root, TEST_WAIT, &waiter_cancel)
        });
        wait_until(|| gate_release_waiter_count(root) == 1);

        cancel.cancel();
        wake_write_gate_waiters();
        assert!(!waiter.join().unwrap(), "退出流程不得被 5 秒兜底拖住");
        drop(holder);
    }

    fn write_stale_maintenance(root: &Path, batch_id: &str) {
        let connection = open_lock_database(root).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS maintenance (
                   id INTEGER PRIMARY KEY CHECK (id = 1),
                   pid INTEGER NOT NULL,
                   role TEXT NOT NULL,
                   batch_id TEXT NOT NULL,
                   started_ms INTEGER NOT NULL,
                   heartbeat_ms INTEGER NOT NULL
                 );",
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO maintenance (id, pid, role, batch_id, started_ms, heartbeat_ms)
                 VALUES (1, 1, 'upgrade', ?1, 0, 0)
                 ON CONFLICT(id) DO UPDATE SET batch_id = excluded.batch_id,
                   started_ms = 0, heartbeat_ms = 0",
                [batch_id],
            )
            .unwrap();
    }

    #[test]
    fn a_maintenance_lease_blocks_opens_and_owner_locks_until_dropped() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();

        let lease = MaintenanceLease::acquire(root, "upgrade", "batch-1", false).unwrap();
        let error = RepositoryOwnerLock::acquire(root, "gui", "write").unwrap_err();
        assert!(matches!(error, OwnerLockError::MaintenanceBusy(_)));
        let second = MaintenanceLease::acquire(root, "upgrade", "batch-2", false).unwrap_err();
        assert!(matches!(second, OwnerLockError::MaintenanceBusy(_)));
        let open = ensure_no_maintenance(root).unwrap_err();
        assert!(
            open.contains_key(crate::i18n::keys::errors::repository_lock::MAINTENANCE_BUSY),
            "{open}"
        );

        drop(lease);
        ensure_no_maintenance(root).unwrap();
        let _ = RepositoryOwnerLock::acquire(root, "gui", "write").expect("租约释放后应可写");
    }

    #[test]
    fn an_expired_maintenance_lease_requires_an_explicit_takeover() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        write_stale_maintenance(root, "crashed-batch");

        let error = ensure_no_maintenance(root).unwrap_err();
        assert!(
            error.contains_key(crate::i18n::keys::errors::repository_lock::MAINTENANCE_STALE),
            "{error}"
        );
        let error = MaintenanceLease::acquire(root, "upgrade", "new-batch", false).unwrap_err();
        assert!(matches!(error, OwnerLockError::MaintenanceStale(_)));

        let lease = MaintenanceLease::acquire(root, "upgrade", "new-batch", true).unwrap();
        let active = maintenance_status(root)
            .unwrap()
            .expect("接管后应留下新租约");
        assert_eq!(active.record.batch_id, "new-batch");
        assert!(!active.expired);
        assert!(ensure_no_maintenance(root).is_err());
        drop(lease);
        assert!(maintenance_status(root).unwrap().is_none());
    }

    /// 墙钟前跳让另一个进程把心跳判成过期并接管：原持约人必须在下一个检查点
    /// 立刻退出，不能继续移动作品库或替换根库。
    #[test]
    fn a_lease_taken_over_after_a_wall_clock_jump_stops_the_holder_at_the_next_checkpoint() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let lease = MaintenanceLease::acquire(root, "upgrade", "mine", false).unwrap();
        lease.checkpoint().expect("刚取得的租约必须通过检查点");

        // 时钟前跳 40 秒（超过 30 秒过期阈值）：别的进程看到的是一份过期租约。
        TEST_WALL_CLOCK_OFFSET_MS.with(|offset| offset.set(40_000));
        let intruder = MaintenanceLease::acquire(root, "upgrade", "other", true).unwrap();
        assert_eq!(
            maintenance_status(root).unwrap().unwrap().record.batch_id,
            "other"
        );

        let error = lease.checkpoint().expect_err("租约被接管后不得继续");
        assert_eq!(
            error.to_string(),
            crate::i18n::UiText::keyed(keys::errors::repository_lock::MAINTENANCE_TAKEN_OVER)
                .to_string()
        );
        assert!(lease.taken_over(), "检查点必须把信号置位，后续步骤一律停手");

        drop(intruder);
        drop(lease);
        TEST_WALL_CLOCK_OFFSET_MS.with(|offset| offset.set(0));
        assert!(maintenance_status(root).unwrap().is_none());
    }

    /// 心跳刷新用 `batch_id` 做条件更新：记录被换掉时刷新失败并置位被接管。
    #[test]
    fn a_heartbeat_refresh_detects_that_another_batch_took_the_lease() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let lease = MaintenanceLease::acquire(root, "upgrade", "mine", false).unwrap();

        write_stale_maintenance(root, "other");
        assert!(
            !refresh_lease(root, "mine", &lease.signal),
            "记录不再属于本批次时刷新必须失败"
        );
        assert!(lease.taken_over());
        assert_eq!(
            lease
                .checkpoint()
                .expect_err("刷新失败后检查点必须拒绝继续")
                .to_string(),
            crate::i18n::UiText::keyed(keys::errors::repository_lock::MAINTENANCE_TAKEN_OVER)
                .to_string()
        );
    }

    #[test]
    fn runtime_artifacts_are_kept_out_of_repository_content() {
        assert!(is_runtime_artifact(Path::new(LOCK_FILE_NAME)));
        assert!(is_runtime_artifact(Path::new(&format!(
            "{LOCK_FILE_NAME}-journal"
        ))));
        assert!(is_runtime_artifact(Path::new(OWNER_FILE_NAME)));
        assert!(!is_runtime_artifact(Path::new("lilith-artworks.sqlite3")));
        assert!(!is_runtime_artifact(Path::new(
            "artworks/artwork-1/.lilith-write-owner.json"
        )));
        assert!(is_artwork_runtime_artifact(ARTWORK_LOCK_FILE_NAME));
        assert!(is_artwork_runtime_artifact(&format!(
            "{ARTWORK_LOCK_FILE_NAME}-wal"
        )));
        assert!(is_artwork_runtime_artifact(ARTWORK_OWNER_FILE_NAME));
        assert!(!is_artwork_runtime_artifact("artwork.sqlite3"));
        // 作品根是用户的文件夹：只看前缀会把用户自己的同名文件当成运行时产物。
        assert!(!is_artwork_runtime_artifact(
            ".lilith-artwork-lock-notes.txt"
        ));
        assert!(!is_artwork_runtime_artifact(
            ".lilith-artwork-owner.json.bak"
        ));
    }

    #[test]
    fn artwork_lock_rejects_a_second_writer_and_is_released_on_drop() {
        let directory = tempfile::tempdir().unwrap();
        let repository = directory.path().join("repository");
        let artwork = directory.path().join("external artwork");
        fs::create_dir_all(&repository).unwrap();
        fs::create_dir_all(&artwork).unwrap();
        fs::write(artwork.join(crate::storage::ARTWORK_DATABASE_NAME), b"").unwrap();

        // 另一个“进程”直接持有作品根锁数据库的写事务。
        let competitor = Connection::open(artwork.join(ARTWORK_LOCK_FILE_NAME)).unwrap();
        competitor.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let error = ArtworkLock::acquire(&artwork, &repository, "test", "write")
            .expect_err("第二个写者必须被拒绝");
        assert!(matches!(error, OwnerLockError::ArtworkBusy(_)));
        let mapped = error.into_app_error();
        assert_eq!(
            mapped.text().key(),
            Some(keys::errors::repository_lock::ARTWORK_BUSY.as_str())
        );
        competitor.execute_batch("ROLLBACK;").unwrap();
        drop(competitor);

        let lock = ArtworkLock::acquire(&artwork, &repository, "test", "write").unwrap();
        assert!(artwork.join(ARTWORK_OWNER_FILE_NAME).is_file());
        // 同进程同一作品根共享锁：第二个句柄不会自锁。
        let shared = ArtworkLock::acquire(&artwork, &repository, "test", "write").unwrap();
        drop(shared);
        assert!(artwork.join(ARTWORK_OWNER_FILE_NAME).is_file());
        drop(lock);
        assert!(!artwork.join(ARTWORK_OWNER_FILE_NAME).exists());

        // 锁已释放，新的写者可以取得。
        let after = ArtworkLock::acquire(&artwork, &repository, "test", "write").unwrap();
        drop(after);
    }

    #[test]
    fn artwork_lock_reports_offline_without_creating_files() {
        let directory = tempfile::tempdir().unwrap();
        let repository = directory.path().join("repository");
        let artwork = directory.path().join("missing disk");
        fs::create_dir_all(&repository).unwrap();
        let error = ArtworkLock::acquire(&artwork, &repository, "test", "write")
            .expect_err("不可达的作品根必须返回离线");
        assert!(matches!(error, OwnerLockError::ArtworkOffline(_)));
        let mapped = error.into_app_error();
        assert_eq!(
            mapped.text().key(),
            Some(keys::errors::repository_lock::ARTWORK_OFFLINE.as_str())
        );
        assert!(!artwork.exists(), "离线时不应创建作品文件夹或锁文件");
    }

    /// 文件夹在、作品库不在也算离线：不能在挂错盘的路径里留下锁库。
    #[test]
    fn artwork_lock_treats_a_folder_without_database_as_offline() {
        let directory = tempfile::tempdir().unwrap();
        let repository = directory.path().join("repository");
        let artwork = directory.path().join("wrong disk");
        fs::create_dir_all(&repository).unwrap();
        fs::create_dir_all(&artwork).unwrap();
        let error = ArtworkLock::acquire(&artwork, &repository, "test", "write")
            .expect_err("作品库不在时必须按离线返回，不取锁");
        assert!(matches!(error, OwnerLockError::ArtworkOffline(_)));
        assert!(
            !artwork.join(ARTWORK_LOCK_FILE_NAME).exists(),
            "离线不能创建锁库"
        );
        assert!(!artwork.join(ARTWORK_OWNER_FILE_NAME).exists());
    }

    /// 读不到（权限）不是不可达：映射成 `Io`，命令层给出可重试的 `io_failed`，不能
    /// 落到不可重试的 `artwork_offline`（那会让用户去检查硬盘而不是权限）。
    #[test]
    fn artwork_lock_maps_unreadable_root_to_io() {
        use crate::app::command_runtime::{CommandError, CommandErrorKind};

        let directory = tempfile::tempdir().unwrap();
        let artwork = directory.path().join("restricted artwork");
        fs::create_dir(&artwork).unwrap();

        let error = artwork_root_lock_error(
            &artwork,
            std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        );

        assert!(matches!(error, OwnerLockError::Io(_)), "{error:?}");
        let mapped = CommandError::from(error.into_app_error());
        assert_eq!(mapped.kind, CommandErrorKind::Io);
        assert_ne!(mapped.code, "artwork_offline");
    }

    /// 真实 ACL 场景：拒绝遍历的文件夹让探查本身以 `PermissionDenied` 失败时，取锁
    /// 必须报 `Io` 而不是离线。
    ///
    /// 受限令牌（沙箱、AppContainer）下 Windows 对“读属性”不检查 DACL，探查不会
    /// 失败；这时跳过这个用例——映射本身由 `artwork_lock_maps_unreadable_root_to_io`
    /// 钉住，不靠伪造的场景凑数。
    #[test]
    fn artwork_lock_reports_permission_denied_as_io_not_offline() {
        use crate::app::command_runtime::{CommandError, CommandErrorKind};

        let directory = tempfile::tempdir().unwrap();
        let repository = directory.path().join("repository");
        let artwork = directory.path().join("restricted artwork");
        fs::create_dir_all(&repository).unwrap();
        fs::create_dir_all(&artwork).unwrap();
        fs::write(artwork.join(crate::storage::ARTWORK_DATABASE_NAME), b"").unwrap();
        let guard = match crate::platform::test_support::deny_directory_traversal(&artwork) {
            Ok(guard) => guard,
            Err(error) if error.kind() == std::io::ErrorKind::Unsupported => return,
            Err(error) => panic!("无法造出拒绝遍历的目录：{error}"),
        };
        if crate::storage::probe_artwork_root(&artwork).is_ok() {
            // 当前进程令牌下 ACL 不影响读属性：跳过真实权限场景。
            drop(guard);
            return;
        }

        let error = ArtworkLock::acquire(&artwork, &repository, "test", "write")
            .expect_err("读不到的作品根不能取锁");
        assert!(matches!(error, OwnerLockError::Io(_)), "{error:?}");
        let mapped = CommandError::from(error.into_app_error());
        assert_eq!(mapped.kind, CommandErrorKind::Io);
        assert_ne!(mapped.code, "artwork_offline");
        drop(guard);
        // 权限恢复后同一路径可以正常取锁：证明失败来自权限，而不是数据缺失。
        let lock = ArtworkLock::acquire(&artwork, &repository, "test", "write")
            .expect("权限恢复后应能取锁");
        drop(lock);
    }

    #[test]
    fn artwork_lock_is_not_shared_between_repositories() {
        let directory = tempfile::tempdir().unwrap();
        let first_repository = directory.path().join("repository-a");
        let second_repository = directory.path().join("repository-b");
        let artwork = directory.path().join("external artwork");
        fs::create_dir_all(&first_repository).unwrap();
        fs::create_dir_all(&second_repository).unwrap();
        fs::create_dir_all(&artwork).unwrap();
        fs::write(artwork.join(crate::storage::ARTWORK_DATABASE_NAME), b"").unwrap();

        let lock = ArtworkLock::acquire(&artwork, &first_repository, "test", "write").unwrap();
        // 同一个进程里另一个仓库打开同一个作品也必须被拒：注册表不能把两把
        // 本该互斥的锁合并成一把。
        let error = ArtworkLock::acquire(&artwork, &second_repository, "test", "write")
            .expect_err("另一个仓库必须争锁失败");
        assert!(matches!(error, OwnerLockError::ArtworkBusy(_)));
        drop(lock);
    }
}
