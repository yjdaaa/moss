use super::*;

/// 作业结束回调：发送线程在写回终态前调用（状态 `completed` / `cancelled` / `failed`，以及 `send_result`）。
pub type JobTerminalHook = Box<dyn FnOnce(&str, &serde_json::Value) + Send + 'static>;

/// 传输工厂：默认按连接描述真实打开 TCP/串口；测试可注入 FakeGrbl。
pub type TransportFactory = std::sync::Arc<
    dyn Fn(&laser_device::ConnectionSpec) -> Result<Box<dyn laser_device::DeviceTransport>, String>
        + Send
        + Sync,
>;

/// 正在向设备下发的作业：注册表持有取消令牌、进度计数与传输句柄，供轮询/取消/急停使用。
pub struct ActiveJob {
    pub workflow_id: String,
    pub mode: &'static str,
    pub target: String,
    pub cancel: laser_device::CancellationToken,
    pub progress: std::sync::Arc<laser_device::JobProgress>,
    pub transport: std::sync::Arc<dyn laser_device::DeviceTransport>,
    pub started_at: std::time::Instant,
    /// 打开这次作业用的连接（走边框“继续”在严格模式下据此建审批目标，2026-11-18）；测试桩可为空
    pub spec: Option<laser_device::ConnectionSpec>,
}

/// 短作业（走边框）的开始回执（2026-11-18，技术书 r52）：内置语音在后台线程里发起走边框，
/// 等到“这一次”真正开始就先回话；等不及放弃后，同一次请求不得再让机器动。
/// 经 `ApiService::dispatch_json_with_watch` 显式传入，通过 `Condvar` 立即唤醒（不再依赖 `thread_local!` 或轮询睡眠）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ShortJobStart {
    #[default]
    Waiting,
    Started(String),
    Finished,
    Abandoned,
}

#[derive(Default)]
pub struct ShortJobWatch {
    state: std::sync::Mutex<ShortJobStart>,
    notify: std::sync::Condvar,
}

impl ShortJobWatch {
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self::default())
    }

    pub fn new_abandoned() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            state: std::sync::Mutex::new(ShortJobStart::Abandoned),
            notify: std::sync::Condvar::new(),
        })
    }

    pub fn state(&self) -> ShortJobStart {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(crate) fn lock_state(&self) -> std::sync::MutexGuard<'_, ShortJobStart> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn notify_all(&self) {
        self.notify.notify_all();
    }

    /// 后台调用提前结束（未进入开始阶段或已直接返回/panic）：仅当仍处于 Waiting 时标记为 Finished 并唤醒等待者。
    pub fn mark_finished(&self) {
        let mut guard = self.lock_state();
        if *guard == ShortJobStart::Waiting {
            *guard = ShortJobStart::Finished;
        }
        drop(guard);
        self.notify.notify_all();
    }

    /// 阻塞等待短作业开始或调用提前结束，直到截止时刻；超时仍未开始则原子置为 Abandoned，阻止后续起动。
    pub fn wait_until_settled(&self, deadline: std::time::Instant) -> ShortJobStart {
        let mut guard = self.lock_state();
        loop {
            if *guard != ShortJobStart::Waiting {
                return guard.clone();
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                *guard = ShortJobStart::Abandoned;
                self.notify.notify_all();
                return ShortJobStart::Abandoned;
            }
            let wait_for = deadline.saturating_duration_since(now);
            let (next_guard, _) = self
                .notify
                .wait_timeout(guard, wait_for)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard = next_guard;
        }
    }
}

thread_local! {
    // 按锁地址记录，避免同一线程持有另一个 ApiService 的作业表时误判。
    static HELD_JOB_REGISTRIES: std::cell::RefCell<Vec<*const ()>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub struct JobRegistry<T>(std::sync::Mutex<HashMap<String, std::sync::Arc<T>>>);

impl<T> Default for JobRegistry<T> {
    fn default() -> Self {
        Self(std::sync::Mutex::new(HashMap::new()))
    }
}

pub struct JobRegistryGuard<'a, T> {
    inner: std::sync::MutexGuard<'a, HashMap<String, std::sync::Arc<T>>>,
    registry: *const (),
}

impl<T> std::ops::Deref for JobRegistryGuard<'_, T> {
    type Target = HashMap<String, std::sync::Arc<T>>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<T> std::ops::DerefMut for JobRegistryGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl<T> Drop for JobRegistryGuard<'_, T> {
    fn drop(&mut self) {
        let _ = HELD_JOB_REGISTRIES.try_with(|held| {
            let mut held = held.borrow_mut();
            if let Some(index) = held.iter().position(|&registry| registry == self.registry) {
                held.swap_remove(index);
            }
        });
    }
}

#[cfg(test)]
thread_local! {
    /// 测试用：本线程的崩溃急停第一次撞上作业表被占用、准备重试时调用一次，让测试在这一刻放锁。
    pub(crate) static ON_PANIC_LOCK_BUSY: std::cell::Cell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::Cell::new(None) };
}

impl<T> JobRegistry<T> {
    pub fn lock(&self) -> std::sync::LockResult<JobRegistryGuard<'_, T>> {
        let track = |inner| {
            let registry = std::ptr::from_ref(self).cast();
            let _ = HELD_JOB_REGISTRIES.try_with(|held| held.borrow_mut().push(registry));
            JobRegistryGuard { inner, registry }
        };
        self.0
            .lock()
            .map(track)
            .map_err(|poisoned| std::sync::PoisonError::new(track(poisoned.into_inner())))
    }

    #[cfg(test)]
    pub(crate) fn is_poisoned(&self) -> bool {
        self.0.is_poisoned()
    }

    pub(super) fn snapshot_for_panic(
        &self,
        deadline: std::time::Instant,
    ) -> Result<Vec<std::sync::Arc<T>>, ()> {
        let registry = std::ptr::from_ref(self).cast();
        if HELD_JOB_REGISTRIES
            .try_with(|held| held.borrow().contains(&registry))
            .unwrap_or(false)
        {
            return Ok(Vec::new());
        }
        loop {
            match self.0.try_lock() {
                Ok(guard) => return Ok(guard.values().cloned().collect()),
                Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                    return Ok(poisoned.into_inner().values().cloned().collect());
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                    if remaining.is_zero() {
                        return Err(());
                    }
                    #[cfg(test)]
                    if let Some(hook) = ON_PANIC_LOCK_BUSY.take() {
                        hook();
                    }
                    std::thread::sleep(remaining.min(std::time::Duration::from_millis(1)));
                }
            }
        }
    }
}

pub type ActiveJobs = std::sync::Arc<JobRegistry<ActiveJob>>;

pub(crate) type TargetOpenLocks =
    std::sync::Arc<std::sync::Mutex<HashMap<String, std::sync::Arc<std::sync::Mutex<()>>>>>;
pub(crate) type TargetEstopEpochs = std::sync::Arc<std::sync::Mutex<EstopEpochTable>>;

#[derive(Clone, Copy, Default)]
struct EstopMark {
    count: u64,
    last_at: Option<std::time::Instant>,
}

impl EstopMark {
    fn bump(&mut self) {
        self.count += 1;
        self.last_at = Some(std::time::Instant::now());
    }
}

/// 每台设备被急停的次数与最近一次的时刻。没说明目标的急停（语音“停”、退出停机、界面不知道目标设备）
/// 单独记一份，对所有设备都算数：宁可多拦一次还没启动的请求，也不漏拦。
#[derive(Default)]
pub(crate) struct EstopEpochTable {
    targets: HashMap<String, EstopMark>,
    untargeted: EstopMark,
}

impl EstopEpochTable {
    pub(crate) fn count(&self, target: &str) -> u64 {
        self.mark(target).count
    }

    fn mark(&self, target: &str) -> EstopMark {
        let own = self
            .targets
            .get(&laser_device::canonicalize_target_key(target))
            .copied()
            .unwrap_or_default();
        EstopMark {
            count: own.count + self.untargeted.count,
            last_at: own.last_at.max(self.untargeted.last_at),
        }
    }
}

#[derive(Clone)]
pub(crate) struct ShortIoEntry {
    pub id: u64,
    pub transport: std::sync::Arc<dyn laser_device::DeviceTransport>,
    pub estop_written_at: std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    /// 只是局域网扫描时打开来问一句的：可能是别人的机器，不指明机器的急停不算它。
    pub scanning: bool,
}

/// 正在执行只读探测或非变更安全动作（status / 急停直写横幅保持）的独占句柄表。
/// 键为 `ConnectionSpec::describe()`，值含唯一代次、传输句柄与借用写出 `0x18` 的时间戳，防止并发双开串口/Telnet，
/// 同时允许实时急停复用在途句柄写 `0x18` 并在 `ShortIoGuard` 释放前补足最少保持窗口。
pub(crate) type ShortIoTargets = std::sync::Arc<std::sync::Mutex<HashMap<String, ShortIoEntry>>>;

static SHORT_IO_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(crate) struct ShortIoGuard {
    targets: ShortIoTargets,
    target: String,
    id: u64,
}

impl Drop for ShortIoGuard {
    fn drop(&mut self) {
        let cap_deadline = std::time::Instant::now() + laser_device::POST_RESET_BANNER_WAIT_BUDGET;
        loop {
            let now = std::time::Instant::now();
            let Some(cap_rem) = cap_deadline.checked_duration_since(now) else {
                break;
            };
            let hold_rem = {
                let map = self
                    .targets
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                map.get(&self.target)
                    .filter(|entry| entry.id == self.id)
                    .and_then(|entry| {
                        *entry
                            .estop_written_at
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                    })
                    .and_then(|written_at| {
                        laser_device::POST_RESET_MIN_HOLD.checked_sub(written_at.elapsed())
                    })
            };
            match hold_rem
                .map(|rem| rem.min(cap_rem))
                .filter(|d| !d.is_zero())
            {
                Some(wait) => std::thread::sleep(wait),
                None => break,
            }
        }
        let mut map = self
            .targets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if map
            .get(&self.target)
            .is_some_and(|entry| entry.id == self.id)
        {
            // 在锁内 drop 最后一个传输 Arc，确保底层串口/TCP fd 释放先于下一请求通过占位校验
            let removed = map.remove(&self.target);
            drop(removed);
        }
    }
}

pub(crate) fn short_io_contains(targets: &ShortIoTargets, target: &str) -> bool {
    let key = laser_device::canonicalize_target_key(target);
    targets
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains_key(&key)
}

pub(crate) fn short_io_get(targets: &ShortIoTargets, target: &str) -> Option<ShortIoEntry> {
    let key = laser_device::canonicalize_target_key(target);
    targets
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&key)
        .cloned()
}

pub(crate) fn register_short_io_target(
    targets: &ShortIoTargets,
    target: &str,
    transport: std::sync::Arc<dyn laser_device::DeviceTransport>,
) -> ShortIoGuard {
    insert_short_io(targets, target, transport, false)
}

/// 局域网扫描确认候选时的占位，见 [`ShortIoEntry::scanning`]。
pub(crate) fn register_scanned_target(
    targets: &ShortIoTargets,
    target: &str,
    transport: std::sync::Arc<dyn laser_device::DeviceTransport>,
) -> ShortIoGuard {
    insert_short_io(targets, target, transport, true)
}

fn insert_short_io(
    targets: &ShortIoTargets,
    target: &str,
    transport: std::sync::Arc<dyn laser_device::DeviceTransport>,
    scanning: bool,
) -> ShortIoGuard {
    let key = laser_device::canonicalize_target_key(target);
    let id = SHORT_IO_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    targets
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(
            key.clone(),
            ShortIoEntry {
                id,
                transport,
                estop_written_at: std::sync::Arc::new(std::sync::Mutex::new(None)),
                scanning,
            },
        );
    ShortIoGuard {
        targets: targets.clone(),
        target: key,
        id,
    }
}

pub(crate) fn register_short_io_target_if_vacant(
    targets: &ShortIoTargets,
    target: &str,
    transport: std::sync::Arc<dyn laser_device::DeviceTransport>,
) -> Option<ShortIoGuard> {
    let key = laser_device::canonicalize_target_key(target);
    let mut map = targets
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if map.contains_key(&key) {
        return None;
    }
    let id = SHORT_IO_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    map.insert(
        key.clone(),
        ShortIoEntry {
            id,
            transport,
            estop_written_at: std::sync::Arc::new(std::sync::Mutex::new(None)),
            scanning: false,
        },
    );
    Some(ShortIoGuard {
        targets: targets.clone(),
        target: key,
        id,
    })
}

pub(crate) fn lock_estop_epochs(
    epochs: &TargetEstopEpochs,
) -> std::sync::MutexGuard<'_, EstopEpochTable> {
    epochs
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn current_target_estop_epoch(epochs: &TargetEstopEpochs, target: &str) -> u64 {
    lock_estop_epochs(epochs).count(target)
}

pub(crate) fn bump_target_estop_epoch(epochs: &TargetEstopEpochs, target: &str) {
    lock_estop_epochs(epochs)
        .targets
        .entry(laser_device::canonicalize_target_key(target))
        .or_default()
        .bump();
}

/// 没有说明目标设备的急停：所有设备还没启动的请求都作废。
pub(crate) fn bump_untargeted_estop_epoch(epochs: &TargetEstopEpochs) {
    lock_estop_epochs(epochs).untargeted.bump();
}

/// 请求收到之后目标设备被急停过：等待期间按的急停不能被漏掉。
pub(crate) struct EstoppedSinceRequest;

pub(crate) const ESTOP_PRESSED_CODE: &str = "estop_pressed";
pub(crate) const ESTOP_PRESSED_MSG: &str = "已按急停，本次未发送，请重新确认";

impl EstoppedSinceRequest {
    pub(crate) fn into_error(self) -> (u16, serde_json::Value) {
        (
            409,
            failure(
                ESTOP_PRESSED_MSG,
                Some(serde_json::json!({"error_code": ESTOP_PRESSED_CODE})),
            ),
        )
    }
}

/// 启动运动或出光前取急停计数，供后续每一步复核；请求收到之后已按过急停时直接拒绝。
/// 收到时刻由请求入口在任何等待之前登记（`laser_contracts::request_scope`），所以不要求入口就知道目标设备。
pub(crate) fn launch_estop_epoch(
    epochs: &TargetEstopEpochs,
    target: &str,
    received_at: Option<std::time::Instant>,
) -> Result<u64, EstoppedSinceRequest> {
    let mark = lock_estop_epochs(epochs).mark(target);
    match (mark.last_at, received_at) {
        (Some(estopped), Some(received)) if estopped >= received => Err(EstoppedSinceRequest),
        _ => Ok(mark.count),
    }
}

pub(crate) fn target_open_mutex(
    locks: &TargetOpenLocks,
    target: &str,
) -> std::sync::Arc<std::sync::Mutex<()>> {
    let key = laser_device::canonicalize_target_key(target);
    let mut map = locks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.entry(key)
        .or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(())))
        .clone()
}

pub(crate) fn default_transport_factory() -> TransportFactory {
    std::sync::Arc::new(|spec: &laser_device::ConnectionSpec| {
        laser_device::open_transport(spec, std::time::Duration::from_secs(3))
    })
}

impl ApiService {
    /// 已登记的走边框作业编号（`framing-…`），含仍在握手或预检的急停目标。
    pub fn active_framing_job_ids(&self) -> Vec<String> {
        self.active_jobs
            .lock()
            .map(|jobs| {
                jobs.values()
                    .filter(|job| job.workflow_id.starts_with("framing-"))
                    .map(|job| job.workflow_id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn active_job_count(&self) -> usize {
        self.active_jobs.lock().map(|jobs| jobs.len()).unwrap_or(0)
    }

    /// 是否有设备作业在进行：正在下发、正在启动或停机后待操作者确认的任务都算（锁中毒时按“忙”处理）。
    /// 应用内更新（2026-11-07）据此拒绝在加工途中重启 MOSS。
    pub fn device_work_in_progress(&self) -> bool {
        let busy = |held: Option<bool>| held.unwrap_or(true);
        busy(self.active_jobs.lock().ok().map(|jobs| !jobs.is_empty()))
            || busy(self.uncertain_jobs.lock().ok().map(|jobs| !jobs.is_empty()))
            || busy(
                self.launching_workflows
                    .lock()
                    .ok()
                    .map(|state| !state.active.is_empty()),
            )
    }
}

/// 仅在内存中推进取消世代并置位取消令牌（零硬件/磁盘 I/O，可安全在 `record_transition_guard` 内执行）。
pub(crate) fn mark_job_cancelled_in_memory(
    jobs: &ActiveJobs,
    reservations: &LaunchReservations,
    workflow_id: &str,
) -> (bool, Option<std::sync::Arc<ActiveJob>>) {
    let job = match jobs.lock() {
        Ok(guard) => guard.get(workflow_id).cloned(),
        Err(_) => None,
    };
    let mut signalled = false;
    if let Ok(mut state) = reservations.lock() {
        let next = state
            .cancel_epochs
            .get(workflow_id)
            .copied()
            .unwrap_or(0)
            .wrapping_add(1);
        state.cancel_epochs.insert(workflow_id.to_owned(), next);
        if let Some(token) = state.active.get(workflow_id) {
            token.cancel();
            signalled = true;
        }
    }
    if let Some(ref job) = job {
        job.cancel.cancel();
        signalled = true;
    }
    (signalled, job)
}

pub(crate) fn flush_cancel_feed_hold(job: Option<std::sync::Arc<ActiveJob>>) {
    if let Some(job) = job {
        let _ = job
            .transport
            .write_realtime(laser_device::RealtimeCommand::FeedHold);
    }
}

#[cfg(test)]
mod short_job_watch_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn short_job_watch_wakes_immediately_on_started() {
        let watch = ShortJobWatch::new();
        let bg = watch.clone();
        let started_at = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            {
                let mut state = bg.lock_state();
                *state = ShortJobStart::Started("framing-1".to_owned());
            }
            bg.notify_all();
        });
        let settled = watch.wait_until_settled(Instant::now() + Duration::from_secs(2));
        assert!(matches!(settled, ShortJobStart::Started(ref id) if id == "framing-1"));
        assert!(started_at.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn short_job_watch_wakes_on_mark_finished() {
        let watch = ShortJobWatch::new();
        let bg = watch.clone();
        let started_at = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            bg.mark_finished();
        });
        let settled = watch.wait_until_settled(Instant::now() + Duration::from_secs(2));
        assert!(matches!(settled, ShortJobStart::Finished));
        assert!(started_at.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn short_job_watch_abandons_on_timeout() {
        let watch = ShortJobWatch::new();
        let settled = watch.wait_until_settled(Instant::now() + Duration::from_millis(30));
        assert!(matches!(settled, ShortJobStart::Abandoned));
        assert!(matches!(watch.state(), ShortJobStart::Abandoned));
    }
}
