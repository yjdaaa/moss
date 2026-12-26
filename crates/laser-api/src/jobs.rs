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

impl ActiveJob {
    pub fn live_send_result(&self) -> serde_json::Value {
        use std::sync::atomic::Ordering;
        let mut val = serde_json::json!({
            "success": true,
            "running": true,
            "phase": if self.progress.awaiting_completion.load(Ordering::Acquire) { "awaiting_completion" } else { "streaming" },
            "mode": self.mode,
            "target": self.target,
            "lines_sent": self.progress.lines_sent.load(Ordering::Relaxed),
            "total_lines": self.progress.total_lines.load(Ordering::Relaxed),
            "elapsed_ms": self.started_at.elapsed().as_millis() as u64,
            "paused": self.progress.paused.load(Ordering::Acquire),
        });
        if let (Some(raw), Some(map)) = (self.progress.status_report(), val.as_object_mut()) {
            map.insert("last_status_report".into(), serde_json::json!(raw));
        }
        let start_from_line = self.progress.start_from_line.load(Ordering::Relaxed);
        if start_from_line > 0
            && let Some(map) = val.as_object_mut()
        {
            map.insert("start_from_line".into(), serde_json::json!(start_from_line));
            map.insert("resumed".into(), serde_json::json!(true));
        }
        if self.progress.uses_air_assist.load(Ordering::Acquire)
            && let Some(map) = val.as_object_mut()
        {
            map.insert("air_assist_used".into(), serde_json::json!(true));
        }
        val
    }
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

    fn snapshot_for_panic(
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
                    std::thread::sleep(remaining.min(std::time::Duration::from_millis(1)));
                }
            }
        }
    }
}

pub type ActiveJobs = std::sync::Arc<JobRegistry<ActiveJob>>;

#[derive(Debug, Clone)]
pub struct ManualAirOffAlert {
    pub job_id: String,
    pub target: String,
    pub hint: String,
    pub created_at: u64,
}

/// 跨后续走边框 / 非气泵任务保留的“请手动关闭气泵”提醒（按 `target` 键控，直到操作者显式确认清除）。
pub type ManualAirOffAlerts =
    std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, ManualAirOffAlert>>>;

pub(crate) const MANUAL_AIR_OFF_HINT: &str =
    "设备连接已断开或停机未确认，软件无法关闭气泵，请手动关闭气泵";

/// r96 修复 5：`send.rs` 终态结算与 `/api/jobs/stop-targets` 共用的手动关气泵统一判定——
/// 仅当首行刀路真正写出后（`uses_air_assist == true`）、未正常完成且发生断线 / `result_unknown` / 兜底急停失败时才提示。
pub(crate) fn needs_manual_air_off_warning(
    uses_air_assist: bool,
    completed: bool,
    connection_lost: bool,
    result_unknown: bool,
    fallback_estop_failed: bool,
) -> bool {
    uses_air_assist && !completed && (connection_lost || result_unknown || fallback_estop_failed)
}

/// 已退出活动发送但尚未确认物理停稳的任务记录：允许为重连/探测先行释放底层串口句柄，
/// 同时持续保留 `job_id`、`target` 与 `spec`，直到新作业通过 Idle 预检启动或操作者显式确认停稳。
pub struct UncertainJob {
    pub workflow_id: String,
    pub mode: &'static str,
    pub target: String,
    pub spec: Option<laser_device::ConnectionSpec>,
    pub cancel: laser_device::CancellationToken,
    pub transport: std::sync::Mutex<Option<std::sync::Arc<dyn laser_device::DeviceTransport>>>,
    pub banner_wait_active: std::sync::atomic::AtomicBool,
    pub last_banner_outcome: std::sync::Mutex<Option<laser_device::PostResetBannerOutcome>>,
    pub uses_air_assist: bool,
    pub connection_lost: std::sync::atomic::AtomicBool,
    pub result_unknown: bool,
    pub fallback_estop_failed: bool,
}

/// 立即发送急停 `0x18` 并锁存该传输通道的顺序写锁，阻止后续普通行写出并对任何竞态漏过的行紧跟补写一次 `0x18`。
pub(crate) fn send_emergency_stop_transport(
    transport: &dyn laser_device::DeviceTransport,
) -> Result<(), String> {
    transport.send_latched_emergency_stop()
}

/// 立即写出 `0x18`（优先走无锁裸句柄），随后在当前线程独占读取端的句柄上有界等待固件复位横幅并返回三态结果。
/// 严禁在另有活动工作线程或探测线程并发读取 `LineReader` 的共享句柄上调用。
pub(crate) fn send_emergency_stop_and_await_reset(
    transport: &dyn laser_device::DeviceTransport,
) -> Result<laser_device::PostResetBannerOutcome, String> {
    send_emergency_stop_transport(transport)?;
    Ok(laser_device::await_transport_post_reset_banner(
        transport,
        laser_device::POST_RESET_BANNER_WAIT_BUDGET,
    ))
}

/// 借用在途活动作业或 `short_io_targets` 探测句柄执行实时急停/软复位时的只写包装：
/// `EmergencyStop` 优先走无锁裸句柄并在存在短 I/O 戳记槽位时记录 `0x18` 写出时刻；
/// `is_shared_realtime_only` 返回 `true`，绝不与拥有方线程争抢 `LineReader` 锁或误报 `Eof`。
pub(crate) struct SharedRealtimeOnlyTransport {
    pub inner: std::sync::Arc<dyn laser_device::DeviceTransport>,
    pub estop_written_at: Option<std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>>,
}

impl SharedRealtimeOnlyTransport {
    pub(crate) fn new(inner: std::sync::Arc<dyn laser_device::DeviceTransport>) -> Self {
        Self {
            inner,
            estop_written_at: None,
        }
    }

    pub(crate) fn with_short_io_stamp(
        inner: std::sync::Arc<dyn laser_device::DeviceTransport>,
        estop_written_at: std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    ) -> Self {
        Self {
            inner,
            estop_written_at: Some(estop_written_at),
        }
    }
}

impl laser_device::DeviceTransport for SharedRealtimeOnlyTransport {
    fn write_line(&self, _line: &str) -> Result<(), String> {
        Err("共享在途实时句柄禁止下发顺序 G-code".into())
    }

    fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
        if command == laser_device::RealtimeCommand::EmergencyStop {
            return self.send_latched_emergency_stop();
        }
        self.inner.write_realtime(command)
    }

    fn send_latched_emergency_stop(&self) -> Result<(), String> {
        let res = send_emergency_stop_transport(self.inner.as_ref());
        if res.is_ok()
            && let Some(stamp) = &self.estop_written_at
        {
            *stamp
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(std::time::Instant::now());
        }
        res
    }

    fn read_line(&self) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
        self.inner.raw_abort_handle()
    }

    fn default_rx_buffer_size(&self) -> usize {
        self.inner.default_rx_buffer_size()
    }

    fn dry_run_policy(&self) -> Option<laser_device::DryRunPolicy> {
        self.inner.dry_run_policy()
    }

    fn is_dry_run_latched(&self) -> bool {
        self.inner.is_dry_run_latched()
    }

    fn is_shared_realtime_only(&self) -> bool {
        true
    }

    fn is_estop_latched(&self) -> bool {
        self.inner.is_estop_latched()
    }

    fn is_peer_closed(&self) -> bool {
        self.inner.is_peer_closed()
    }
}

/// 网络目标 `try_lock` 未拿到 `target_open_mutex` 时另开回退急停通道的包装：
/// 在回退通道写出 `0x18` 后立即重扫 `active_jobs`，对持锁方刚登记的活动连接同步置取消并补写 `0x18`。
pub(crate) struct FallbackEstopTransport {
    pub inner: std::sync::Arc<dyn laser_device::DeviceTransport>,
    pub active_jobs: ActiveJobs,
    pub launching_workflows: LaunchReservations,
    pub target: String,
}

impl laser_device::DeviceTransport for FallbackEstopTransport {
    fn write_line(&self, line: &str) -> Result<(), String> {
        self.inner.write_line(line)
    }

    fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
        if command == laser_device::RealtimeCommand::EmergencyStop {
            return self.send_latched_emergency_stop();
        }
        self.inner.write_realtime(command)
    }

    fn send_latched_emergency_stop(&self) -> Result<(), String> {
        let res = send_emergency_stop_transport(self.inner.as_ref());
        cancel_and_estop_active_for_target(
            &self.active_jobs,
            &self.launching_workflows,
            &self.target,
        );
        res
    }

    fn read_line(&self) -> Result<Option<String>, String> {
        self.inner.read_line()
    }

    fn read_line_timeout(&self, timeout: std::time::Duration) -> Result<Option<String>, String> {
        self.inner.read_line_timeout(timeout)
    }

    fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
        self.inner.raw_abort_handle()
    }

    fn default_rx_buffer_size(&self) -> usize {
        self.inner.default_rx_buffer_size()
    }

    fn dry_run_policy(&self) -> Option<laser_device::DryRunPolicy> {
        self.inner.dry_run_policy()
    }

    fn is_dry_run_latched(&self) -> bool {
        self.inner.is_dry_run_latched()
    }

    fn is_estop_latched(&self) -> bool {
        self.inner.is_estop_latched()
    }

    fn is_peer_closed(&self) -> bool {
        self.inner.is_peer_closed()
    }
}

pub(crate) struct UncertainBannerWaitGuard(std::sync::Arc<UncertainJob>);

impl Drop for UncertainBannerWaitGuard {
    fn drop(&mut self) {
        self.0
            .banner_wait_active
            .store(false, std::sync::atomic::Ordering::Release);
    }
}

/// 按目标地址在 `safe_action` 打开现有 `UncertainJob` 句柄做急停/软复位时的独占读取包装：
/// 持有 `UncertainBannerWaitGuard` 防并发抢读 `LineReader`，并在读取到 `Eof` 时同步写回 `connection_lost` 与手动关气泵提醒。
pub(crate) struct UncertainBannerTrackingTransport {
    pub inner: std::sync::Arc<dyn laser_device::DeviceTransport>,
    pub uncertain: std::sync::Arc<UncertainJob>,
    pub alerts: ManualAirOffAlerts,
    pub _wait_guard: UncertainBannerWaitGuard,
}

impl laser_device::DeviceTransport for UncertainBannerTrackingTransport {
    fn write_line(&self, line: &str) -> Result<(), String> {
        self.inner.write_line(line)
    }

    fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
        if command == laser_device::RealtimeCommand::EmergencyStop {
            return self.send_latched_emergency_stop();
        }
        self.inner.write_realtime(command)
    }

    fn send_latched_emergency_stop(&self) -> Result<(), String> {
        send_emergency_stop_transport(self.inner.as_ref())
    }

    fn read_line(&self) -> Result<Option<String>, String> {
        let res = self.inner.read_line();
        if matches!(res, Ok(None)) {
            self.uncertain.record_banner_outcome(
                laser_device::PostResetBannerOutcome::Eof,
                Some(&self.alerts),
            );
        }
        res
    }

    fn read_line_timeout(&self, timeout: std::time::Duration) -> Result<Option<String>, String> {
        let res = self.inner.read_line_timeout(timeout);
        if matches!(res, Ok(None)) {
            self.uncertain.record_banner_outcome(
                laser_device::PostResetBannerOutcome::Eof,
                Some(&self.alerts),
            );
        }
        res
    }

    fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
        self.inner.raw_abort_handle()
    }

    fn default_rx_buffer_size(&self) -> usize {
        self.inner.default_rx_buffer_size()
    }

    fn dry_run_policy(&self) -> Option<laser_device::DryRunPolicy> {
        self.inner.dry_run_policy()
    }

    fn is_dry_run_latched(&self) -> bool {
        self.inner.is_dry_run_latched()
    }

    fn is_estop_latched(&self) -> bool {
        self.inner.is_estop_latched()
    }

    fn is_peer_closed(&self) -> bool {
        self.inner.is_peer_closed()
    }
}

impl UncertainJob {
    pub fn from_active(
        job: &ActiveJob,
        spec: Option<laser_device::ConnectionSpec>,
    ) -> std::sync::Arc<Self> {
        Self::from_active_with_outcome(job, spec, false, false)
    }

    pub fn from_active_with_outcome(
        job: &ActiveJob,
        spec: Option<laser_device::ConnectionSpec>,
        result_unknown: bool,
        fallback_estop_failed: bool,
    ) -> std::sync::Arc<Self> {
        use std::sync::atomic::Ordering;
        std::sync::Arc::new(Self {
            workflow_id: job.workflow_id.clone(),
            mode: job.mode,
            target: job.target.clone(),
            spec,
            cancel: job.cancel.clone(),
            transport: std::sync::Mutex::new(Some(job.transport.clone())),
            banner_wait_active: std::sync::atomic::AtomicBool::new(false),
            last_banner_outcome: std::sync::Mutex::new(None),
            uses_air_assist: job.progress.uses_air_assist.load(Ordering::Acquire),
            connection_lost: std::sync::atomic::AtomicBool::new(
                job.progress.connection_lost.load(Ordering::Acquire),
            ),
            result_unknown,
            fallback_estop_failed,
        })
    }

    pub fn manual_air_off_required(&self) -> bool {
        needs_manual_air_off_warning(
            self.uses_air_assist,
            false,
            self.connection_lost
                .load(std::sync::atomic::Ordering::Acquire),
            self.result_unknown,
            self.fallback_estop_failed,
        )
    }

    pub(crate) fn record_banner_outcome(
        &self,
        outcome: laser_device::PostResetBannerOutcome,
        manual_air_off_alerts: Option<&ManualAirOffAlerts>,
    ) {
        *self
            .last_banner_outcome
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(outcome);
        if outcome == laser_device::PostResetBannerOutcome::Eof {
            self.connection_lost
                .store(true, std::sync::atomic::Ordering::Release);
            if self.manual_air_off_required()
                && let Some(alerts) = manual_air_off_alerts
            {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let mut guard = alerts
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.insert(
                    self.target.clone(),
                    ManualAirOffAlert {
                        job_id: self.workflow_id.clone(),
                        target: self.target.clone(),
                        hint: MANUAL_AIR_OFF_HINT.into(),
                        created_at: now,
                    },
                );
            }
        }
    }

    pub fn release_handle(&self) -> Option<std::sync::Arc<dyn laser_device::DeviceTransport>> {
        self.transport
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    pub(crate) fn current_handle(
        &self,
    ) -> Option<std::sync::Arc<dyn laser_device::DeviceTransport>> {
        self.transport
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn try_current_handle(&self) -> Option<std::sync::Arc<dyn laser_device::DeviceTransport>> {
        match self.transport.try_lock() {
            Ok(guard) => guard.clone(),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner().clone(),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    pub(crate) fn try_claim_banner_wait(
        self: &std::sync::Arc<Self>,
    ) -> Option<UncertainBannerWaitGuard> {
        use std::sync::atomic::Ordering;
        self.banner_wait_active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| UncertainBannerWaitGuard(self.clone()))
    }

    /// 仅当同目标已有活动句柄、本记录现成打开句柄或 `short_io_targets` 在途句柄时立即写出 `0x18`，不触发建连。
    pub(crate) fn write_estop_if_handle_ready(
        &self,
        active_jobs: &ActiveJobs,
        launching_workflows: &LaunchReservations,
        short_io_targets: &ShortIoTargets,
    ) -> Option<
        Result<
            (
                std::sync::Arc<dyn laser_device::DeviceTransport>,
                Option<ShortIoGuard>,
            ),
            String,
        >,
    > {
        let active_hit = active_jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .find(|j| laser_device::targets_match_canonical(&j.target, &self.target))
            .cloned();
        if let Some(busy) = active_hit {
            let _ =
                mark_job_cancelled_in_memory(active_jobs, launching_workflows, &busy.workflow_id);
            busy.cancel.cancel();
            return Some(
                send_emergency_stop_transport(busy.transport.as_ref())
                    .map(|()| (busy.transport.clone(), None)),
            );
        }
        if let Some(transport) = self.current_handle() {
            let res = send_emergency_stop_transport(transport.as_ref()).map(|()| {
                let hold = register_short_io_target_if_vacant(
                    short_io_targets,
                    &self.target,
                    transport.clone(),
                );
                (transport, hold)
            });
            return Some(res);
        }
        let in_flight = short_io_get(short_io_targets, &self.target)?;
        Some(
            send_emergency_stop_transport(in_flight.transport.as_ref()).map(|()| {
                *in_flight
                    .estop_written_at
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some(std::time::Instant::now());
                (in_flight.transport, None)
            }),
        )
    }

    /// 第一阶段：推进该目标急停纪元并取消在途启动预约，立即向现有句柄（或网络回退连接 / 串口有界轮询句柄）写出 `0x18`，
    /// 并登记 `ShortIoGuard` 释放屏障（不持有 `target_open_mutex` 等待横幅）。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_and_write_estop(
        &self,
        active_jobs: &ActiveJobs,
        launching_workflows: &LaunchReservations,
        estop_epochs: &TargetEstopEpochs,
        factory: &TransportFactory,
        open_locks: &TargetOpenLocks,
        short_io_targets: &ShortIoTargets,
        missing_spec_msg: &'static str,
    ) -> Result<
        (
            std::sync::Arc<dyn laser_device::DeviceTransport>,
            Option<ShortIoGuard>,
        ),
        String,
    > {
        bump_target_estop_epoch(estop_epochs, &self.target);
        cancel_launching_workflows_for_target(launching_workflows, &self.target);
        if let Some(ready) =
            self.write_estop_if_handle_ready(active_jobs, launching_workflows, short_io_targets)
        {
            return ready;
        }
        let Some(spec) = self.spec.clone() else {
            return Err(missing_spec_msg.into());
        };
        let open_mutex = target_open_mutex(open_locks, &self.target);
        let mut try_open_guard = match open_mutex.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        };
        if let Some(ready) =
            self.write_estop_if_handle_ready(active_jobs, launching_workflows, short_io_targets)
        {
            return ready;
        }
        if try_open_guard.is_none() && matches!(spec, laser_device::ConnectionSpec::Serial { .. }) {
            // 串口独占：绝不并发打开第二个串口，有界轮询持锁方登记的活动/短 I/O 句柄或等待建连锁释放。
            let deadline = std::time::Instant::now() + laser_device::DEFAULT_TCP_CONNECT_TIMEOUT;
            loop {
                if let Some(ready) = self.write_estop_if_handle_ready(
                    active_jobs,
                    launching_workflows,
                    short_io_targets,
                ) {
                    return ready;
                }
                match open_mutex.try_lock() {
                    Ok(guard) => {
                        try_open_guard = Some(guard);
                        break;
                    }
                    Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                        try_open_guard = Some(poisoned.into_inner());
                        break;
                    }
                    Err(std::sync::TryLockError::WouldBlock) => {}
                }
                if std::time::Instant::now() >= deadline {
                    return Err(format!(
                        "等待串口 {} 在途建连释放或登记句柄超时，急停 0x18 未发出，请立刻按物理急停",
                        self.target
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            if let Some(ready) =
                self.write_estop_if_handle_ready(active_jobs, launching_workflows, short_io_targets)
            {
                return ready;
            }
        }
        let was_fallback = try_open_guard.is_none();
        let reopened: std::sync::Arc<dyn laser_device::DeviceTransport> =
            std::sync::Arc::from((factory)(&spec)?);
        send_emergency_stop_transport(reopened.as_ref())?;
        if was_fallback {
            cancel_and_estop_active_for_target(active_jobs, launching_workflows, &self.target);
        }
        {
            let mut slot = self
                .transport
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !was_fallback || slot.is_none() {
                *slot = Some(reopened.clone());
            }
        }
        let hold =
            register_short_io_target_if_vacant(short_io_targets, &self.target, reopened.clone());
        drop(try_open_guard);
        Ok((reopened, hold))
    }

    /// 第二阶段：仅当本线程同时持有 `ShortIoGuard` 释放屏障与 `banner_wait_active` 独占读取权时有界等待复位横幅；
    /// 若另一线程已在读取同一 `LineReader`，立即返回 `Shared` 不阻塞、绝不并发抢读或并发改写底层读超时。
    pub(crate) fn await_reset_after_estop(
        self: &std::sync::Arc<Self>,
        transport: &std::sync::Arc<dyn laser_device::DeviceTransport>,
        hold_guard: Option<ShortIoGuard>,
        manual_air_off_alerts: Option<&ManualAirOffAlerts>,
    ) -> laser_device::PostResetBannerOutcome {
        let Some(hold_guard) = hold_guard else {
            return laser_device::PostResetBannerOutcome::Shared;
        };
        let Some(wait_guard) = self.try_claim_banner_wait() else {
            drop(hold_guard);
            return laser_device::PostResetBannerOutcome::Shared;
        };
        let outcome = laser_device::await_transport_post_reset_banner(
            transport.as_ref(),
            laser_device::POST_RESET_BANNER_WAIT_BUDGET,
        );
        self.record_banner_outcome(outcome, manual_air_off_alerts);
        drop(wait_guard);
        drop(hold_guard);
        outcome
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_emergency_stop(
        self: &std::sync::Arc<Self>,
        active_jobs: &ActiveJobs,
        launching_workflows: &LaunchReservations,
        estop_epochs: &TargetEstopEpochs,
        factory: &TransportFactory,
        open_locks: &TargetOpenLocks,
        short_io_targets: &ShortIoTargets,
        manual_air_off_alerts: Option<&ManualAirOffAlerts>,
    ) -> Result<laser_device::PostResetBannerOutcome, String> {
        let (transport, hold_guard) = self.prepare_and_write_estop(
            active_jobs,
            launching_workflows,
            estop_epochs,
            factory,
            open_locks,
            short_io_targets,
            "原设备句柄已释放且无重连参数，请使用实体急停",
        )?;
        Ok(self.await_reset_after_estop(&transport, hold_guard, manual_air_off_alerts))
    }
}

pub type UncertainJobs = std::sync::Arc<JobRegistry<UncertainJob>>;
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
    let key = laser_device::canonicalize_target_key(target);
    let id = SHORT_IO_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut map = targets
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.insert(
        key.clone(),
        ShortIoEntry {
            id,
            transport,
            estop_written_at: std::sync::Arc::new(std::sync::Mutex::new(None)),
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
        },
    );
    Some(ShortIoGuard {
        targets: targets.clone(),
        target: key,
        id,
    })
}

/// 退出流程向正在流式运行的活动连接写出 `0x18` 后保持句柄存活的有界停顿（不抢读共享 `LineReader`）：
/// 覆盖 3 个 FluidNC 50 ms 实时轮询周期，避免接收缓冲有未读状态报文时立即关 socket 触发 TCP `RST` 导致固件丢弃未读 `0x18`。
pub(crate) const EXIT_ACTIVE_ESTOPS_SETTLE_BUDGET: std::time::Duration =
    std::time::Duration::from_millis(150);

pub(crate) const LAUNCH_ID_PREFIX: &str = "lnch-";
pub(crate) const LAUNCH_MAX_RECORDS: usize = 512;
pub(crate) const LAUNCH_VOID_TTL: std::time::Duration = std::time::Duration::from_secs(15 * 60);
pub(crate) const LAUNCH_TERMINAL_TTL: std::time::Duration = std::time::Duration::from_secs(15 * 60);
pub(crate) const LAUNCH_MAX_AGE_MS: u64 = 5 * 60 * 1000;
pub(crate) const LAUNCH_MAX_FUTURE_SKEW_MS: u64 = 5 * 60 * 1000;
pub(crate) const LAUNCH_VOID_CONNECTING_WAIT: std::time::Duration =
    std::time::Duration::from_millis(3500);

pub(crate) const LAUNCH_VOIDED_CODE: &str = "launch_voided";
pub(crate) const LAUNCH_VOIDED_MSG: &str = "该启动请求已作废，未向设备发送";
pub(crate) const LAUNCH_INDETERMINATE_CODE: &str = "launch_indeterminate";
pub(crate) const LAUNCH_INDETERMINATE_MSG: &str =
    "无法确认这次有没有开始过，请先到机器旁看看，再决定要不要重刻";
const LAUNCH_RECORD_IDS_CAP: usize = 16;

/// 将本次启动编号写入 `send_result`（不改表结构）；若此前已有不同的启动编号（如接着刻），
/// 一并保留在 `send_result.launch_ids` 中，确保任一历史启动编号都不会被误判为未启动。
pub(crate) fn stamp_launch_id_into_send_result(
    send_result: &mut serde_json::Value,
    launch_id: &str,
) {
    let lid = launch_id.trim();
    if lid.is_empty() {
        return;
    }
    let Some(map) = send_result.as_object_mut() else {
        return;
    };
    let prev_id = map
        .get("launch_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let mut history: Vec<String> = map
        .get("launch_ids")
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if let Some(prev) = prev_id.as_deref()
        && prev != lid
        && !history.iter().any(|s| s == prev)
    {
        history.push(prev.to_owned());
    }
    if !history.is_empty() && !history.iter().any(|s| s == lid) {
        history.push(lid.to_owned());
    }
    if history.len() > LAUNCH_RECORD_IDS_CAP {
        let drop_n = history.len() - LAUNCH_RECORD_IDS_CAP;
        history.drain(0..drop_n);
    }
    map.insert(
        "launch_id".into(),
        serde_json::Value::String(lid.to_owned()),
    );
    if !history.is_empty() {
        map.insert("launch_ids".into(), serde_json::json!(history));
    }
}

pub(crate) fn stamp_launch_id_into_payload(payload: &mut serde_json::Value, launch_id: &str) {
    let lid = launch_id.trim();
    if lid.is_empty() {
        return;
    }
    let Some(map) = payload.as_object_mut() else {
        return;
    };
    if !map
        .get("send_result")
        .is_some_and(serde_json::Value::is_object)
    {
        map.insert("send_result".into(), serde_json::json!({}));
    }
    if let Some(sr) = map.get_mut("send_result") {
        stamp_launch_id_into_send_result(sr, lid);
    }
}

/// 写回新的 `send_result` 时保留原记录里的启动编号历史（含当前与接着刻前序编号）。
pub(crate) fn carry_launch_ids_into_send_result(
    existing_send_result: Option<&serde_json::Value>,
    next_send_result: &mut serde_json::Value,
) {
    let Some(existing) = existing_send_result.and_then(serde_json::Value::as_object) else {
        return;
    };
    let Some(next_map) = next_send_result.as_object_mut() else {
        return;
    };
    let mut prior: Vec<String> = existing
        .get("launch_ids")
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if let Some(prev) = existing
        .get("launch_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !prior.iter().any(|s| s == prev)
    {
        prior.push(prev.to_owned());
    }
    if prior.is_empty() {
        return;
    }
    let next_lid = next_map
        .get("launch_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    match next_lid {
        Some(lid) => {
            if prior.iter().any(|s| s != &lid) {
                if !prior.iter().any(|s| s == &lid) {
                    prior.push(lid);
                }
                if prior.len() > LAUNCH_RECORD_IDS_CAP {
                    let drop_n = prior.len() - LAUNCH_RECORD_IDS_CAP;
                    prior.drain(0..drop_n);
                }
                next_map.insert("launch_ids".into(), serde_json::json!(prior));
            }
        }
        None => {
            if let Some(last) = prior.last().cloned() {
                next_map.insert("launch_id".into(), serde_json::Value::String(last));
            }
            if prior.len() > 1 {
                if prior.len() > LAUNCH_RECORD_IDS_CAP {
                    let drop_n = prior.len() - LAUNCH_RECORD_IDS_CAP;
                    prior.drain(0..drop_n);
                }
                next_map.insert("launch_ids".into(), serde_json::json!(prior));
            }
        }
    }
}

pub(crate) fn record_matches_launch_id(payload: &serde_json::Value, launch_id: &str) -> bool {
    let lid = launch_id.trim();
    if lid.is_empty() {
        return false;
    }
    if payload
        .pointer("/send_result/launch_id")
        .and_then(serde_json::Value::as_str)
        == Some(lid)
    {
        return true;
    }
    payload
        .pointer("/send_result/launch_ids")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(lid)))
}

fn indeterminate_launch_json(
    launch_id: &str,
    record_id: Option<&str>,
    target: Option<String>,
    send_result: Option<serde_json::Value>,
) -> serde_json::Value {
    serde_json::json!({
        "launch_id": launch_id,
        "state": "indeterminate",
        "voided": false,
        "record_id": record_id,
        "approval_id": serde_json::Value::Null,
        "target": target,
        "error": LAUNCH_INDETERMINATE_MSG,
        "error_code": LAUNCH_INDETERMINATE_CODE,
        "terminal_status": serde_json::Value::Null,
        "send_result": send_result,
    })
}

pub(crate) fn launch_voided_error() -> (u16, serde_json::Value) {
    (
        409,
        failure(
            LAUNCH_VOIDED_MSG,
            Some(serde_json::json!({"error_code": LAUNCH_VOIDED_CODE})),
        ),
    )
}

/// 解析并校验启动编号：`lnch-<unix_ms>-<nonce>`。
/// - `<unix_ms>`：客户端生成启动编号时的 Unix 毫秒时间戳（10~16 位无符号整数），用于作废记录因数量或时长上限淘汰后仍能阻断旧请求；
/// - `<nonce>`：8~64 位 ASCII 字母/数字/`-`/`_` 随机串。
pub(crate) fn parse_launch_id(raw: &str) -> Result<u64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 96 {
        return Err("launch_id 长度无效（须为 1~96 字符）".into());
    }
    let Some(rest) = trimmed.strip_prefix(LAUNCH_ID_PREFIX) else {
        return Err("launch_id 格式无效（须为 lnch-<时间戳ms>-<随机串>）".into());
    };
    let Some((ts_str, nonce)) = rest.split_once('-') else {
        return Err("launch_id 格式无效（缺少时间戳与随机串分隔符）".into());
    };
    if !(10..=16).contains(&ts_str.len()) || !ts_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err("launch_id 时间戳无效".into());
    }
    let ts_ms = ts_str
        .parse::<u64>()
        .map_err(|_| "launch_id 时间戳溢出".to_owned())?;
    if ts_ms == 0 {
        return Err("launch_id 时间戳不能为 0".into());
    }
    if !(8..=64).contains(&nonce.len())
        || !nonce
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("launch_id 随机串无效（须为 8~64 位字母、数字、- 或 _）".into());
    }
    Ok(ts_ms)
}

/// 从请求体中提取可选的 `launch_id`：未传或为 `null`/空串返回 `Ok(None)`（旧调用行为不变），
/// 传了但格式不合法时返回 400 `invalid_launch_id`。
pub(crate) fn extract_optional_launch_id(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<String>, (u16, serde_json::Value)> {
    match object.get("launch_id") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            parse_launch_id(trimmed).map_err(|msg| {
                (
                    400,
                    failure(
                        msg,
                        Some(serde_json::json!({"error_code": "invalid_launch_id"})),
                    ),
                )
            })?;
            Ok(Some(trimmed.to_owned()))
        }
        Some(_) => Err((
            400,
            failure(
                "launch_id 必须是字符串",
                Some(serde_json::json!({"error_code": "invalid_launch_id"})),
            ),
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaunchPhase {
    Materializing,
    WaitingApproval,
    Connecting,
    Started,
    Rejected,
    Voided,
    Finished,
}

impl LaunchPhase {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Materializing => "materializing",
            Self::WaitingApproval => "waiting_approval",
            Self::Connecting => "connecting",
            Self::Started => "started",
            Self::Rejected => "rejected",
            Self::Voided => "voided",
            Self::Finished => "finished",
        }
    }
}

#[derive(Clone)]
pub(crate) struct LaunchRecord {
    pub(crate) launch_id: String,
    pub(crate) client_ts_ms: u64,
    pub(crate) record_id: Option<String>,
    pub(crate) phase: LaunchPhase,
    pub(crate) approval_id: Option<String>,
    pub(crate) target: Option<String>,
    pub(crate) cancel: laser_device::CancellationToken,
    pub(crate) void_requested: bool,
    pub(crate) error: Option<String>,
    pub(crate) error_code: Option<String>,
    pub(crate) terminal_status: Option<String>,
    pub(crate) terminal_send_result: Option<serde_json::Value>,
    pub(crate) updated_at: std::time::Instant,
    pub(crate) voided_at: Option<std::time::Instant>,
}

impl LaunchRecord {
    fn to_json(&self, live_send_result: Option<serde_json::Value>) -> serde_json::Value {
        let voided = matches!(self.phase, LaunchPhase::Voided | LaunchPhase::Rejected);
        let send_result = live_send_result.or_else(|| self.terminal_send_result.clone());
        serde_json::json!({
            "launch_id": self.launch_id,
            "state": self.phase.as_str(),
            "voided": voided,
            "record_id": self.record_id,
            "approval_id": self.approval_id,
            "target": self.target,
            "error": self.error,
            "error_code": self.error_code,
            "terminal_status": self.terminal_status,
            "send_result": send_result,
        })
    }
}

pub(crate) struct LaunchReservationState {
    pub(crate) active: HashMap<String, laser_device::CancellationToken>,
    pub(crate) active_targets: HashMap<String, String>,
    cancel_epochs: HashMap<String, u64>,
    /// 与启动预约同锁维护的启动编号表（r142）：复用同一取消令牌，消除平行状态机。
    pub(crate) launches: HashMap<String, LaunchRecord>,
    pub(crate) approval_to_launch: HashMap<String, String>,
    pub(crate) active_launch_by_record: HashMap<String, String>,
    /// 被淘汰作废记录的最晚作废单调时刻：收到时刻不晚于此线的请求一律拒发。
    pub(crate) evicted_void_received_cutoff: Option<std::time::Instant>,
    /// 因数量上限被提前淘汰的作废记录中最大的编号时间戳：编号时间不晚于此线的请求一律拒发。
    pub(crate) evicted_void_client_ts_floor: Option<u64>,
    /// 本次服务启动时的 Unix 毫秒时间戳：早于本次启动且记录里对不上的启动编号一律返回 `indeterminate`。
    pub(crate) service_started_at_ms: u64,
    max_launch_records: usize,
    launch_void_ttl: std::time::Duration,
    launch_terminal_ttl: std::time::Duration,
    launch_max_age_ms: u64,
    launch_max_future_skew_ms: u64,
}

impl Default for LaunchReservationState {
    fn default() -> Self {
        Self {
            active: HashMap::new(),
            active_targets: HashMap::new(),
            cancel_epochs: HashMap::new(),
            launches: HashMap::new(),
            approval_to_launch: HashMap::new(),
            active_launch_by_record: HashMap::new(),
            evicted_void_received_cutoff: None,
            evicted_void_client_ts_floor: None,
            service_started_at_ms: unix_millis(),
            max_launch_records: LAUNCH_MAX_RECORDS,
            launch_void_ttl: LAUNCH_VOID_TTL,
            launch_terminal_ttl: LAUNCH_TERMINAL_TTL,
            launch_max_age_ms: LAUNCH_MAX_AGE_MS,
            launch_max_future_skew_ms: LAUNCH_MAX_FUTURE_SKEW_MS,
        }
    }
}

impl LaunchReservationState {
    /// 按时长与数量上限清理已终结记录（绝不淘汰进行中的记录）：
    /// - 时长淘汰：`Voided` 满 `launch_void_ttl`（默认 15 分钟 > `launch_max_age_ms` 5 分钟 + 最大正向时钟偏移 5 分钟）后移除，
    ///   同时推进 `evicted_void_received_cutoff`，确保淘汰前已收到的请求与晚到的旧时间戳编号都无法启动；
    /// - 数量淘汰：先淘汰最老的 `Rejected`/`Finished`，仍超上限时按最小 `client_ts_ms` 淘汰 `Voided`
    ///   并同步推进 `evicted_void_client_ts_floor` 与 `evicted_void_received_cutoff`，被淘汰的旧作废编号永不可复活。
    pub(crate) fn prune_launches(&mut self, now: std::time::Instant) {
        let mut expired_ids = Vec::new();
        for (id, rec) in &self.launches {
            match rec.phase {
                LaunchPhase::Voided => {
                    let base = rec.voided_at.unwrap_or(rec.updated_at);
                    if now.saturating_duration_since(base) >= self.launch_void_ttl {
                        expired_ids.push(id.clone());
                    }
                }
                LaunchPhase::Rejected | LaunchPhase::Finished
                    if now.saturating_duration_since(rec.updated_at)
                        >= self.launch_terminal_ttl =>
                {
                    expired_ids.push(id.clone());
                }
                _ => {}
            }
        }
        for id in expired_ids {
            if let Some(removed) = self.launches.remove(&id)
                && removed.phase == LaunchPhase::Voided
            {
                let cut = removed.voided_at.unwrap_or(removed.updated_at);
                self.evicted_void_received_cutoff = Some(
                    self.evicted_void_received_cutoff
                        .map_or(cut, |prev| prev.max(cut)),
                );
            }
        }

        if self.launches.len() > self.max_launch_records {
            let excess = self.launches.len() - self.max_launch_records;
            let mut non_void_terminal: Vec<(std::time::Instant, String)> = self
                .launches
                .iter()
                .filter(|(_, rec)| {
                    matches!(rec.phase, LaunchPhase::Rejected | LaunchPhase::Finished)
                })
                .map(|(id, rec)| (rec.updated_at, id.clone()))
                .collect();
            non_void_terminal.sort_by_key(|(ts, _)| *ts);
            let mut removed_count = 0usize;
            for (_, id) in non_void_terminal.into_iter().take(excess) {
                self.launches.remove(&id);
                removed_count += 1;
            }
            if removed_count < excess {
                let remaining = excess - removed_count;
                let mut voided_entries: Vec<(u64, std::time::Instant, String)> = self
                    .launches
                    .iter()
                    .filter(|(_, rec)| rec.phase == LaunchPhase::Voided)
                    .map(|(id, rec)| {
                        (
                            rec.client_ts_ms,
                            rec.voided_at.unwrap_or(rec.updated_at),
                            id.clone(),
                        )
                    })
                    .collect();
                voided_entries.sort_by_key(|(client_ts, voided_at, _)| (*client_ts, *voided_at));
                for (client_ts, voided_at, id) in voided_entries.into_iter().take(remaining) {
                    self.launches.remove(&id);
                    self.evicted_void_received_cutoff = Some(
                        self.evicted_void_received_cutoff
                            .map_or(voided_at, |prev| prev.max(voided_at)),
                    );
                    self.evicted_void_client_ts_floor = Some(
                        self.evicted_void_client_ts_floor
                            .map_or(client_ts, |prev| prev.max(client_ts)),
                    );
                }
            }
        }

        self.approval_to_launch
            .retain(|_, lid| self.launches.contains_key(lid));
        self.active_launch_by_record.retain(|_, lid| {
            self.launches
                .get(lid)
                .is_some_and(|rec| rec.phase == LaunchPhase::Started)
        });
    }
}

pub(crate) type LaunchReservations = std::sync::Arc<std::sync::Mutex<LaunchReservationState>>;

pub(crate) enum ReserveLaunchError {
    Busy,
    Cancelled,
    Voided,
}

pub(crate) struct LaunchReservationGuard {
    pub(crate) reservations: LaunchReservations,
    pub(crate) workflow_id: String,
}

impl Drop for LaunchReservationGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.reservations.lock() {
            state.active.remove(&self.workflow_id);
            state.active_targets.remove(&self.workflow_id);
        }
    }
}

pub(crate) fn bind_launch_target(
    reservations: &LaunchReservations,
    workflow_id: &str,
    target: &str,
) {
    let key = laser_device::canonicalize_target_key(target);
    if let Ok(mut state) = reservations.lock()
        && state.active.contains_key(workflow_id)
    {
        state.active_targets.insert(workflow_id.to_owned(), key);
    }
}

pub(crate) fn cancel_launching_workflows_for_target(
    reservations: &LaunchReservations,
    target: &str,
) {
    let key = laser_device::canonicalize_target_key(target);
    let mut state = reservations
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let matching_ids: Vec<String> = state
        .active_targets
        .iter()
        .filter(|(_, tgt)| laser_device::targets_match_canonical(tgt, &key))
        .map(|(wf_id, _)| wf_id.clone())
        .collect();
    for wf_id in matching_ids {
        let next = state
            .cancel_epochs
            .get(&wf_id)
            .copied()
            .unwrap_or(0)
            .wrapping_add(1);
        state.cancel_epochs.insert(wf_id.clone(), next);
        if let Some(token) = state.active.get(&wf_id) {
            token.cancel();
        }
    }
}

fn lock_estop_epochs(epochs: &TargetEstopEpochs) -> std::sync::MutexGuard<'_, EstopEpochTable> {
    epochs
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn current_target_estop_epoch(epochs: &TargetEstopEpochs, target: &str) -> u64 {
    lock_estop_epochs(epochs).mark(target).count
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

pub(crate) fn cancel_and_estop_active_for_target(
    active_jobs: &ActiveJobs,
    launching_workflows: &LaunchReservations,
    target: &str,
) {
    let hits: Vec<std::sync::Arc<ActiveJob>> = active_jobs
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .values()
        .filter(|j| laser_device::targets_match_canonical(&j.target, target))
        .cloned()
        .collect();
    for busy in hits {
        let _ = mark_job_cancelled_in_memory(active_jobs, launching_workflows, &busy.workflow_id);
        busy.cancel.cancel();
        let _ = send_emergency_stop_transport(busy.transport.as_ref());
    }
}

pub(crate) fn current_cancel_epoch(reservations: &LaunchReservations, workflow_id: &str) -> u64 {
    reservations
        .lock()
        .ok()
        .and_then(|s| s.cancel_epochs.get(workflow_id).copied())
        .unwrap_or(0)
}

pub(crate) fn reserve_workflow_launch(
    jobs: &ActiveJobs,
    reservations: &LaunchReservations,
    workflow_id: &str,
    expected_cancel_epoch: Option<u64>,
) -> Result<LaunchReservationGuard, ReserveLaunchError> {
    reserve_workflow_launch_with_launch_id(
        jobs,
        reservations,
        workflow_id,
        expected_cancel_epoch,
        None,
    )
}

pub(crate) fn reserve_workflow_launch_with_launch_id(
    jobs: &ActiveJobs,
    reservations: &LaunchReservations,
    workflow_id: &str,
    expected_cancel_epoch: Option<u64>,
    launch_id: Option<&str>,
) -> Result<LaunchReservationGuard, ReserveLaunchError> {
    let jobs_guard = jobs.lock().map_err(|_| ReserveLaunchError::Busy)?;
    if jobs_guard.contains_key(workflow_id) {
        return Err(ReserveLaunchError::Busy);
    }
    let mut state = reservations.lock().map_err(|_| ReserveLaunchError::Busy)?;
    let token = if let Some(lid) = launch_id {
        if let Some(rec) = state.launches.get(lid) {
            if rec.phase == LaunchPhase::Voided || rec.void_requested || rec.cancel.is_cancelled() {
                return Err(ReserveLaunchError::Voided);
            }
            rec.cancel.clone()
        } else {
            laser_device::CancellationToken::default()
        }
    } else {
        laser_device::CancellationToken::default()
    };
    if let Some(expected) = expected_cancel_epoch {
        let actual = state.cancel_epochs.get(workflow_id).copied().unwrap_or(0);
        if actual != expected {
            return Err(ReserveLaunchError::Cancelled);
        }
    }
    if state.active.contains_key(workflow_id) {
        return Err(ReserveLaunchError::Busy);
    }
    state.active.insert(workflow_id.to_owned(), token);
    drop(state);
    drop(jobs_guard);
    Ok(LaunchReservationGuard {
        reservations: reservations.clone(),
        workflow_id: workflow_id.to_owned(),
    })
}

/// 发出带 `launch_id` 的请求入口 RAII 守卫：在任一失败/早退路径自动把仍处于 `Materializing`/`Connecting`
/// 的启动登记收口为 `Voided`（若期间收到作废）或 `Rejected` 并唤醒等待中的 `void` 调用方。
pub(crate) struct LaunchRequestGuard {
    reservations: LaunchReservations,
    launch_cv: std::sync::Arc<std::sync::Condvar>,
    launch_id: String,
    cancel: laser_device::CancellationToken,
    armed: bool,
}

impl LaunchRequestGuard {
    pub(crate) fn launch_id(&self) -> &str {
        &self.launch_id
    }

    pub(crate) fn cancel_token(&self) -> &laser_device::CancellationToken {
        &self.cancel
    }

    pub(crate) fn transition_to_connecting(&self) -> Result<(), (u16, serde_json::Value)> {
        let mut state = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(rec) = state.launches.get_mut(&self.launch_id) else {
            return Err(launch_voided_error());
        };
        if rec.phase == LaunchPhase::Voided || rec.void_requested || rec.cancel.is_cancelled() {
            rec.phase = LaunchPhase::Voided;
            let now = std::time::Instant::now();
            rec.voided_at.get_or_insert(now);
            rec.updated_at = now;
            self.launch_cv.notify_all();
            return Err(launch_voided_error());
        }
        if rec.phase == LaunchPhase::Materializing {
            rec.phase = LaunchPhase::Connecting;
            rec.updated_at = std::time::Instant::now();
            self.launch_cv.notify_all();
        }
        Ok(())
    }

    fn settle_error(&mut self, error: String, error_code: Option<String>) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let mut state = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(rec) = state.launches.get_mut(&self.launch_id)
            && matches!(
                rec.phase,
                LaunchPhase::Materializing | LaunchPhase::Connecting
            )
        {
            let now = std::time::Instant::now();
            if rec.void_requested || rec.phase == LaunchPhase::Voided {
                rec.phase = LaunchPhase::Voided;
                rec.voided_at.get_or_insert(now);
                rec.error = Some(LAUNCH_VOIDED_MSG.into());
                rec.error_code = Some(LAUNCH_VOIDED_CODE.into());
            } else {
                rec.phase = LaunchPhase::Rejected;
                rec.error = Some(error);
                rec.error_code = error_code;
            }
            rec.updated_at = now;
            self.launch_cv.notify_all();
        }
    }

    pub(crate) fn finish_from_http_response(&mut self, response: &[u8]) {
        if !self.armed {
            return;
        }
        let Some(sep) = response.windows(4).position(|w| w == b"\r\n\r\n") else {
            self.settle_error("后端响应异常".into(), None);
            return;
        };
        let head = String::from_utf8_lossy(&response[..sep]);
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(500);
        if status < 400 {
            self.armed = false;
            return;
        }
        let body: serde_json::Value =
            serde_json::from_slice(&response[sep + 4..]).unwrap_or_default();
        let error = body
            .get("result")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("启动请求被拒绝")
            .to_owned();
        let error_code = body
            .pointer("/detail/error_code")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        self.settle_error(error, error_code);
    }

    pub(crate) fn finish_from_result(
        &mut self,
        result: &Result<serde_json::Value, (u16, serde_json::Value)>,
    ) {
        if !self.armed {
            return;
        }
        match result {
            Ok(_) => {
                self.armed = false;
            }
            Err((status, body)) => {
                if *status == 202 {
                    self.armed = false;
                    return;
                }
                let error = body
                    .get("result")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("启动请求被拒绝")
                    .to_owned();
                let error_code = body
                    .pointer("/detail/error_code")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                self.settle_error(error, error_code);
            }
        }
    }
}

impl Drop for LaunchRequestGuard {
    fn drop(&mut self) {
        if self.armed {
            self.settle_error("启动请求未完成".into(), None);
        }
    }
}

/// 桌面批准执行关联启动编号时的守卫：与并发 `void` 在同一互斥锁下严格互斥。
pub(crate) struct ApprovalLaunchGuard {
    reservations: LaunchReservations,
    launch_cv: std::sync::Arc<std::sync::Condvar>,
    launch_id: String,
    approval_id: String,
    armed: bool,
}

impl ApprovalLaunchGuard {
    pub(crate) fn launch_id(&self) -> &str {
        &self.launch_id
    }

    /// 批准前的校验失败（急停、空跑变化、摘要不符，审批仍保持 pending）：
    /// 若期间没有作废则退回 `WaitingApproval`；若期间已收到作废请求则立即转 `Voided` 并返回待拒绝的 `approval_id`。
    pub(crate) fn revert_to_pending_if_not_voided(&mut self) -> Option<String> {
        if !self.armed {
            return None;
        }
        self.armed = false;
        let mut state = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut reject_approval = None;
        if let Some(rec) = state.launches.get_mut(&self.launch_id)
            && rec.phase == LaunchPhase::Connecting
        {
            let now = std::time::Instant::now();
            if rec.void_requested {
                rec.phase = LaunchPhase::Voided;
                rec.voided_at.get_or_insert(now);
                rec.error = Some(LAUNCH_VOIDED_MSG.into());
                rec.error_code = Some(LAUNCH_VOIDED_CODE.into());
                reject_approval = Some(self.approval_id.clone());
            } else {
                rec.phase = LaunchPhase::WaitingApproval;
            }
            rec.updated_at = now;
            self.launch_cv.notify_all();
        }
        reject_approval
    }

    pub(crate) fn finish_after_execute(&mut self, status: u16, body: &serde_json::Value) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let mut state = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(rec) = state.launches.get_mut(&self.launch_id)
            && rec.phase == LaunchPhase::Connecting
        {
            let now = std::time::Instant::now();
            if rec.void_requested {
                rec.phase = LaunchPhase::Voided;
                rec.voided_at.get_or_insert(now);
                rec.error = Some(LAUNCH_VOIDED_MSG.into());
                rec.error_code = Some(LAUNCH_VOIDED_CODE.into());
            } else if status >= 400
                || body.get("success").and_then(serde_json::Value::as_bool) != Some(true)
            {
                rec.phase = LaunchPhase::Rejected;
                rec.error = Some(
                    body.get("result")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("审批执行失败")
                        .to_owned(),
                );
                rec.error_code = body
                    .pointer("/detail/error_code")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
            }
            rec.updated_at = now;
            self.launch_cv.notify_all();
        }
    }
}

impl Drop for ApprovalLaunchGuard {
    fn drop(&mut self) {
        if self.armed {
            self.finish_after_execute(500, &serde_json::Value::Null);
        }
    }
}

pub(crate) fn finish_launch_for_record(
    reservations: &LaunchReservations,
    launch_cv: &std::sync::Condvar,
    record_id: &str,
    terminal_status: &str,
    send_result: &serde_json::Value,
) {
    let mut state = reservations
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(launch_id) = state.active_launch_by_record.remove(record_id) else {
        return;
    };
    if let Some(rec) = state.launches.get_mut(&launch_id) {
        rec.phase = LaunchPhase::Finished;
        rec.terminal_status = Some(terminal_status.to_owned());
        rec.terminal_send_result = Some(send_result.clone());
        rec.updated_at = std::time::Instant::now();
        launch_cv.notify_all();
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
    #[cfg(test)]
    pub(crate) fn set_launch_limits_for_test(
        &self,
        max_records: usize,
        void_ttl: std::time::Duration,
        max_age_ms: u64,
        max_future_skew_ms: u64,
    ) {
        let mut state = self
            .launching_workflows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.max_launch_records = max_records.max(1);
        state.launch_void_ttl = void_ttl;
        state.launch_terminal_ttl = void_ttl;
        state.launch_max_age_ms = max_age_ms;
        state.launch_max_future_skew_ms = max_future_skew_ms;
    }

    #[cfg(test)]
    pub(crate) fn set_service_started_at_ms_for_test(&self, ts_ms: u64) {
        let mut state = self
            .launching_workflows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.service_started_at_ms = ts_ms;
    }

    /// 收到带 `launch_id` 的启动请求时立即登记（先于落盘等待、审批与建连）。
    /// 若该编号已作废、已结算、收到时刻早于已淘汰作废、时间戳落在容量淘汰水位之下或已过期，直接拒绝。
    pub(crate) fn begin_launch(
        &self,
        raw_launch_id: &str,
        record_id: Option<String>,
        initial_phase: LaunchPhase,
    ) -> Result<LaunchRequestGuard, (u16, serde_json::Value)> {
        let launch_id = raw_launch_id.trim().to_owned();
        let client_ts_ms = parse_launch_id(&launch_id).map_err(|msg| {
            (
                400,
                failure(
                    msg,
                    Some(serde_json::json!({"error_code": "invalid_launch_id"})),
                ),
            )
        })?;
        let now_instant = std::time::Instant::now();
        let now_ms = unix_millis();
        let received_at = laser_contracts::request_scope::received_at();

        let mut state = self
            .launching_workflows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.prune_launches(now_instant);

        if let Some(existing) = state.launches.get(&launch_id) {
            return Err(match existing.phase {
                LaunchPhase::Voided => launch_voided_error(),
                LaunchPhase::Materializing
                | LaunchPhase::WaitingApproval
                | LaunchPhase::Connecting
                | LaunchPhase::Started => (
                    409,
                    failure(
                        "同一启动编号正在处理中，禁止重复启动",
                        Some(serde_json::json!({"error_code": "launch_in_progress"})),
                    ),
                ),
                LaunchPhase::Rejected | LaunchPhase::Finished => (
                    409,
                    failure(
                        "该启动编号已结束，请重新确认发起新请求",
                        Some(serde_json::json!({"error_code": "launch_already_settled"})),
                    ),
                ),
            });
        }

        if let (Some(cutoff), Some(recv)) = (state.evicted_void_received_cutoff, received_at)
            && recv <= cutoff
        {
            return Err(launch_voided_error());
        }
        if let Some(floor) = state.evicted_void_client_ts_floor
            && client_ts_ms <= floor
        {
            return Err(launch_voided_error());
        }
        if now_ms.saturating_sub(client_ts_ms) > state.launch_max_age_ms
            || client_ts_ms > now_ms.saturating_add(state.launch_max_future_skew_ms)
        {
            return Err((
                409,
                failure(
                    "启动编号已过期或时间无效，未向设备发送，请重新确认",
                    Some(serde_json::json!({"error_code": "launch_expired"})),
                ),
            ));
        }

        let cancel = laser_device::CancellationToken::default();
        state.launches.insert(
            launch_id.clone(),
            LaunchRecord {
                launch_id: launch_id.clone(),
                client_ts_ms,
                record_id,
                phase: initial_phase,
                approval_id: None,
                target: None,
                cancel: cancel.clone(),
                void_requested: false,
                error: None,
                error_code: None,
                terminal_status: None,
                terminal_send_result: None,
                updated_at: now_instant,
                voided_at: None,
            },
        );
        state.prune_launches(now_instant);
        drop(state);
        Ok(LaunchRequestGuard {
            reservations: self.launching_workflows.clone(),
            launch_cv: self.launch_cv.clone(),
            launch_id,
            cancel,
            armed: true,
        })
    }

    /// 严格模式创建审批后，把启动编号绑定到该审批；若期间已被并发作废则立即拒绝审批并返回 `launch_voided`。
    pub(crate) fn mark_launch_waiting_approval(
        &self,
        launch_id: &str,
        approval_id: &str,
    ) -> Result<(), (u16, serde_json::Value)> {
        let mut voided = false;
        {
            let mut state = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(rec) = state.launches.get_mut(launch_id) {
                let now = std::time::Instant::now();
                if rec.phase == LaunchPhase::Voided
                    || rec.void_requested
                    || rec.cancel.is_cancelled()
                {
                    rec.phase = LaunchPhase::Voided;
                    rec.voided_at.get_or_insert(now);
                    rec.updated_at = now;
                    voided = true;
                } else {
                    rec.phase = LaunchPhase::WaitingApproval;
                    rec.approval_id = Some(approval_id.to_owned());
                    rec.updated_at = now;
                    state
                        .approval_to_launch
                        .insert(approval_id.to_owned(), launch_id.to_owned());
                }
                self.launch_cv.notify_all();
            }
        }
        if voided {
            if let Some(service) = self.approvals.as_deref() {
                let _ = service.reject(approval_id, Some("发起方已作废本次启动请求"));
            }
            return Err(launch_voided_error());
        }
        Ok(())
    }

    /// 桌面端点击批准前，在启动互斥锁下原子检查关联的 `launch_id`：
    /// - 已作废：拒绝批准（409 `launch_voided`）；
    /// - 已在 `Connecting`/`Materializing`（另一路批准正在执行）：直接返回 409 `launch_in_progress`，绝不并发放行；
    /// - 已 `Started`/`Finished`：直接返回 409 `approval_consumed`；
    /// - 仍在 `WaitingApproval`：原子切到 `Connecting` 并返回守卫，阻止并发 `void` 与并发双批准。
    pub(crate) fn begin_approval_launch(
        &self,
        approval_id: &str,
    ) -> Result<Option<ApprovalLaunchGuard>, (u16, serde_json::Value)> {
        let mut state = self
            .launching_workflows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(launch_id) = state.approval_to_launch.get(approval_id).cloned() else {
            return Ok(None);
        };
        let Some(rec) = state.launches.get_mut(&launch_id) else {
            return Ok(None);
        };
        if rec.phase == LaunchPhase::Voided || rec.void_requested || rec.cancel.is_cancelled() {
            return Err(launch_voided_error());
        }
        match rec.phase {
            LaunchPhase::WaitingApproval => {
                rec.phase = LaunchPhase::Connecting;
                rec.updated_at = std::time::Instant::now();
                self.launch_cv.notify_all();
                Ok(Some(ApprovalLaunchGuard {
                    reservations: self.launching_workflows.clone(),
                    launch_cv: self.launch_cv.clone(),
                    launch_id,
                    approval_id: approval_id.to_owned(),
                    armed: true,
                }))
            }
            LaunchPhase::Connecting | LaunchPhase::Materializing => Err((
                409,
                failure(
                    "该审批正在批准执行中，请勿重复操作",
                    Some(serde_json::json!({"error_code": "launch_in_progress"})),
                ),
            )),
            LaunchPhase::Started | LaunchPhase::Finished => Err((
                409,
                failure(
                    "该审批已执行，请勿重复批准",
                    Some(serde_json::json!({"error_code": "approval_consumed"})),
                ),
            )),
            LaunchPhase::Voided => Err(launch_voided_error()),
            LaunchPhase::Rejected => Ok(None),
        }
    }

    /// 桌面端拒绝审批时同步更新关联的启动编号为 `Rejected`。
    pub(crate) fn mark_launch_rejected_by_approval(
        &self,
        approval_id: &str,
        error_code: &str,
        error: &str,
    ) {
        let mut state = self
            .launching_workflows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(launch_id) = state.approval_to_launch.get(approval_id).cloned() else {
            return;
        };
        if let Some(rec) = state.launches.get_mut(&launch_id)
            && rec.phase == LaunchPhase::WaitingApproval
        {
            rec.phase = LaunchPhase::Rejected;
            rec.error_code = Some(error_code.to_owned());
            rec.error = Some(error.to_owned());
            rec.updated_at = std::time::Instant::now();
            self.launch_cv.notify_all();
        }
    }

    /// 原子提交点（紧邻 `run_send_worker` 启动之前）：
    /// 若期间收到作废或取消，立即标 `Voided` 并拒发（0 行 G-code 写出）；否则原子落定为 `Started`，
    /// 并同步将 `launch_id` 持久化写入该任务记录的 `send_result`（不改表结构），避免 15 分钟淘汰或重启后误报未启动。
    pub(crate) fn commit_launch_started(
        &self,
        launch_id: &str,
        kind: laser_runtime::RecordKind,
        record_id: &str,
        target: &str,
    ) -> Result<(), (u16, serde_json::Value)> {
        {
            let mut state = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(rec) = state.launches.get_mut(launch_id) {
                let now = std::time::Instant::now();
                if rec.phase == LaunchPhase::Voided
                    || rec.void_requested
                    || rec.cancel.is_cancelled()
                {
                    rec.phase = LaunchPhase::Voided;
                    rec.voided_at.get_or_insert(now);
                    rec.error = Some(LAUNCH_VOIDED_MSG.into());
                    rec.error_code = Some(LAUNCH_VOIDED_CODE.into());
                    rec.updated_at = now;
                    self.launch_cv.notify_all();
                    return Err(launch_voided_error());
                }
                rec.phase = LaunchPhase::Started;
                rec.record_id = Some(record_id.to_owned());
                rec.target = Some(target.to_owned());
                rec.updated_at = now;
                state
                    .active_launch_by_record
                    .insert(record_id.to_owned(), launch_id.to_owned());
                self.launch_cv.notify_all();
            }
        }
        let _transition = crate::workflow::record_transition_guard_for(record_id);
        self.with_effective_store(|store| {
            if let Ok(Some(mut stored)) = store.get(kind, record_id) {
                stamp_launch_id_into_payload(&mut stored.payload, launch_id);
                if let Err(err) = store.put(&stored) {
                    laser_runtime::app_log::warn(
                        "laser-api",
                        format!("任务 {record_id} 启动编号 {launch_id} 持久写入失败: {err:?}"),
                    );
                }
            }
        });
        Ok(())
    }

    pub(crate) fn rollback_launch_spawn_failed(&self, launch_id: &str, record_id: &str, err: &str) {
        let mut state = self
            .launching_workflows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state
            .active_launch_by_record
            .get(record_id)
            .is_some_and(|id| id == launch_id)
        {
            state.active_launch_by_record.remove(record_id);
        }
        if let Some(rec) = state.launches.get_mut(launch_id) {
            rec.phase = LaunchPhase::Rejected;
            rec.error = Some(err.to_owned());
            rec.updated_at = std::time::Instant::now();
            self.launch_cv.notify_all();
        }
    }

    fn enrich_launch_snapshot(&self, mut snap: LaunchRecord) -> serde_json::Value {
        if snap.phase == LaunchPhase::WaitingApproval
            && let (Some(aid), Some(service)) =
                (snap.approval_id.as_deref(), self.approvals.as_deref())
            && let Ok(apr) = service.get(aid)
        {
            let settled_error = match apr.status {
                laser_contracts::ApprovalStatus::Expired => {
                    Some(("approval_expired", "授权已过期，请重新发起"))
                }
                laser_contracts::ApprovalStatus::Rejected => {
                    Some(("approval_rejected", "该请求已被拒绝"))
                }
                laser_contracts::ApprovalStatus::Failed => {
                    Some(("approval_consumed", "该审批执行失败，未完成加工"))
                }
                _ => None,
            };
            if let Some((code, msg)) = settled_error {
                let mut state = self
                    .launching_workflows
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(rec) = state.launches.get_mut(&snap.launch_id)
                    && rec.phase == LaunchPhase::WaitingApproval
                {
                    rec.phase = LaunchPhase::Rejected;
                    rec.error_code = Some(code.to_owned());
                    rec.error = Some(msg.to_owned());
                    rec.updated_at = std::time::Instant::now();
                    snap = rec.clone();
                }
            }
        }
        let live_send_result = if snap.phase == LaunchPhase::Started
            && let Some(ref record_id) = snap.record_id
        {
            self.active_jobs
                .lock()
                .ok()
                .and_then(|jobs| jobs.get(record_id).map(|job| job.live_send_result()))
        } else {
            None
        };
        snap.to_json(live_send_result)
    }

    /// 内存登记已淘汰或服务重启后，按持久化任务记录（workflow / calibration）核对启动编号：
    /// 若记录中的 `send_result.launch_id`（或 `launch_ids`）就是该编号，则如实返回 `started` 或 `finished` 及终态，绝不登记作废。
    fn launch_view_from_record(
        &self,
        launch_id: &str,
        record_id: &str,
    ) -> Option<serde_json::Value> {
        let rid = record_id.trim();
        if rid.is_empty() {
            return None;
        }
        let stored = self.with_effective_store(|store| {
            [
                laser_runtime::RecordKind::Workflow,
                laser_runtime::RecordKind::Calibration,
            ]
            .into_iter()
            .find_map(|kind| store.get(kind, rid).ok().flatten())
        })?;
        if !record_matches_launch_id(&stored.payload, launch_id) {
            return None;
        }
        let latest_matches = stored
            .payload
            .pointer("/send_result/launch_id")
            .and_then(serde_json::Value::as_str)
            == Some(launch_id);
        let active_job = self
            .active_jobs
            .lock()
            .ok()
            .and_then(|jobs| jobs.get(rid).cloned());
        if let Some(job) = active_job {
            if latest_matches {
                let mut live = job.live_send_result();
                carry_launch_ids_into_send_result(stored.payload.get("send_result"), &mut live);
                return Some(serde_json::json!({
                    "launch_id": launch_id,
                    "state": "started",
                    "voided": false,
                    "record_id": rid,
                    "approval_id": serde_json::Value::Null,
                    "target": job.target,
                    "error": serde_json::Value::Null,
                    "error_code": serde_json::Value::Null,
                    "terminal_status": serde_json::Value::Null,
                    "send_result": live,
                }));
            }
            // 同记录已被后续接着刻启动：前序 launch_id 早已以 cancelled 结束，绝不报未启动
            let mut sr = stored.payload.get("send_result").cloned();
            if let Some(ref mut v) = sr {
                crate::workflow::apply_dry_run_resume_visibility_to_send_result(
                    v,
                    self.is_dry_run_active(),
                );
            }
            return Some(serde_json::json!({
                "launch_id": launch_id,
                "state": "finished",
                "voided": false,
                "record_id": rid,
                "approval_id": serde_json::Value::Null,
                "target": job.target,
                "error": serde_json::Value::Null,
                "error_code": serde_json::Value::Null,
                "terminal_status": "cancelled",
                "send_result": sr,
            }));
        }

        let status = stored
            .status
            .as_deref()
            .or_else(|| {
                stored
                    .payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
            })
            .unwrap_or("");
        let mut sr = stored.payload.get("send_result").cloned();
        if let Some(ref mut v) = sr {
            crate::workflow::apply_dry_run_resume_visibility_to_send_result(
                v,
                self.is_dry_run_active(),
            );
        }
        let target = sr
            .as_ref()
            .and_then(|v| v.get("target"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let error = sr
            .as_ref()
            .and_then(|v| v.get("error"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        if matches!(status, "completed" | "failed" | "cancelled") {
            return Some(serde_json::json!({
                "launch_id": launch_id,
                "state": "finished",
                "voided": false,
                "record_id": rid,
                "approval_id": serde_json::Value::Null,
                "target": target,
                "error": error,
                "error_code": serde_json::Value::Null,
                "terminal_status": status,
                "send_result": sr,
            }));
        }
        Some(indeterminate_launch_json(launch_id, Some(rid), target, sr))
    }

    /// 查询指定 `launch_id` 的真实阶段：
    /// 1. 内存登记存在 → 如实返回；
    /// 2. 内存已淘汰或重启 → 若传入 `record_id` 且任务记录的 `send_result.launch_id` 匹配，如实返回 `started`/`finished`；
    /// 3. 仍对不上 → 编号早于本次服务启动或超过有效期（5 分钟）返回 `indeterminate`（绝不说未启动）；
    ///    仅有效期内、晚于本次启动且确实没见过的返回 `unknown`。
    pub(crate) fn launch_status_json(
        &self,
        raw_launch_id: &str,
        record_id: Option<&str>,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)> {
        let launch_id = raw_launch_id.trim();
        let client_ts_ms = parse_launch_id(launch_id).map_err(|msg| {
            (
                400,
                failure(
                    msg,
                    Some(serde_json::json!({"error_code": "invalid_launch_id"})),
                ),
            )
        })?;
        let normalized_record_id = record_id.map(str::trim).filter(|s| !s.is_empty());
        let (snap, service_started_at_ms, launch_max_age_ms) = {
            let mut state = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.prune_launches(std::time::Instant::now());
            (
                state.launches.get(launch_id).cloned(),
                state.service_started_at_ms,
                state.launch_max_age_ms,
            )
        };
        if let Some(rec) = snap {
            return Ok(self.enrich_launch_snapshot(rec));
        }
        if let Some(rid) = normalized_record_id
            && let Some(view) = self.launch_view_from_record(launch_id, rid)
        {
            return Ok(view);
        }
        let now_ms = unix_millis();
        if client_ts_ms < service_started_at_ms
            || now_ms.saturating_sub(client_ts_ms) > launch_max_age_ms
        {
            return Ok(indeterminate_launch_json(
                launch_id,
                normalized_record_id,
                None,
                None,
            ));
        }
        Ok(serde_json::json!({
            "launch_id": launch_id,
            "state": "unknown",
            "voided": false,
            "record_id": serde_json::Value::Null,
            "approval_id": serde_json::Value::Null,
            "target": serde_json::Value::Null,
            "error": serde_json::Value::Null,
            "error_code": serde_json::Value::Null,
            "terminal_status": serde_json::Value::Null,
            "send_result": serde_json::Value::Null,
        }))
    }

    /// 原子作废启动编号：
    /// - 内存已存在：按当前阶段原子处理（等落盘/等审批取消作废、建连中有界等待、已启动/已结束如实返回）；
    /// - 内存不存在：先核对持久化任务记录（若带 `record_id` 且匹配，如实返回 `started`/`finished`，绝不登记作废）；
    /// - 记录也对不上：若编号早于本次服务启动或超过有效期（5 分钟），返回 `indeterminate` 且不登记作废；
    /// - 仅在有效期内、晚于本次服务启动、确实没见过时，才登记作废并返回 `voided`。
    pub(crate) fn void_launch(
        &self,
        raw_launch_id: &str,
        record_id: Option<&str>,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)> {
        let launch_id = raw_launch_id.trim().to_owned();
        let client_ts_ms = parse_launch_id(&launch_id).map_err(|msg| {
            (
                400,
                failure(
                    msg,
                    Some(serde_json::json!({"error_code": "invalid_launch_id"})),
                ),
            )
        })?;
        let normalized_record_id = record_id.map(str::trim).filter(|s| !s.is_empty());
        let now_ms = unix_millis();

        // 快速预检：校验超前时钟，并检查内存是否已有记录；若没有则释放锁后先核对持久化任务记录。
        let exists_in_memory = {
            let mut state = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if client_ts_ms > now_ms.saturating_add(state.launch_max_future_skew_ms) {
                return Err((
                    400,
                    failure(
                        "launch_id 时间戳超前过多，拒绝登记作废",
                        Some(serde_json::json!({"error_code": "invalid_launch_id"})),
                    ),
                ));
            }
            state.prune_launches(std::time::Instant::now());
            state.launches.contains_key(&launch_id)
        };
        if !exists_in_memory
            && let Some(rid) = normalized_record_id
            && let Some(view) = self.launch_view_from_record(&launch_id, rid)
        {
            return Ok(view);
        }

        let mut approval_to_reject: Option<String> = None;
        let snap = {
            let mut state = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let now = std::time::Instant::now();
            state.prune_launches(now);

            let phase_opt = state.launches.get(&launch_id).map(|rec| rec.phase);
            match phase_opt {
                None => {
                    let check_now_ms = unix_millis();
                    if client_ts_ms < state.service_started_at_ms
                        || check_now_ms.saturating_sub(client_ts_ms) > state.launch_max_age_ms
                    {
                        return Ok(indeterminate_launch_json(
                            &launch_id,
                            normalized_record_id,
                            None,
                            None,
                        ));
                    }
                    let rec = LaunchRecord {
                        launch_id: launch_id.clone(),
                        client_ts_ms,
                        record_id: normalized_record_id.map(str::to_owned),
                        phase: LaunchPhase::Voided,
                        approval_id: None,
                        target: None,
                        cancel: laser_device::CancellationToken::default(),
                        void_requested: true,
                        error: Some(LAUNCH_VOIDED_MSG.into()),
                        error_code: Some(LAUNCH_VOIDED_CODE.into()),
                        terminal_status: None,
                        terminal_send_result: None,
                        updated_at: now,
                        voided_at: Some(now),
                    };
                    rec.cancel.cancel();
                    state.launches.insert(launch_id.clone(), rec.clone());
                    state.prune_launches(now);
                    rec
                }
                Some(
                    LaunchPhase::Voided
                    | LaunchPhase::Rejected
                    | LaunchPhase::Started
                    | LaunchPhase::Finished,
                ) => state.launches.get(&launch_id).expect("checked").clone(),
                Some(LaunchPhase::Materializing) => {
                    let rec = state.launches.get_mut(&launch_id).expect("checked");
                    rec.phase = LaunchPhase::Voided;
                    rec.void_requested = true;
                    rec.voided_at = Some(now);
                    rec.updated_at = now;
                    rec.error = Some(LAUNCH_VOIDED_MSG.into());
                    rec.error_code = Some(LAUNCH_VOIDED_CODE.into());
                    rec.cancel.cancel();
                    let cloned = rec.clone();
                    self.launch_cv.notify_all();
                    cloned
                }
                Some(LaunchPhase::WaitingApproval) => {
                    let rec = state.launches.get_mut(&launch_id).expect("checked");
                    approval_to_reject = rec.approval_id.clone();
                    rec.phase = LaunchPhase::Voided;
                    rec.void_requested = true;
                    rec.voided_at = Some(now);
                    rec.updated_at = now;
                    rec.error = Some(LAUNCH_VOIDED_MSG.into());
                    rec.error_code = Some(LAUNCH_VOIDED_CODE.into());
                    rec.cancel.cancel();
                    let cloned = rec.clone();
                    self.launch_cv.notify_all();
                    cloned
                }
                Some(LaunchPhase::Connecting) => {
                    let record_id_opt = {
                        let rec = state.launches.get_mut(&launch_id).expect("checked");
                        rec.void_requested = true;
                        rec.cancel.cancel();
                        rec.record_id.clone()
                    };
                    if let Some(ref wf_id) = record_id_opt {
                        let next = state
                            .cancel_epochs
                            .get(wf_id)
                            .copied()
                            .unwrap_or(0)
                            .wrapping_add(1);
                        state.cancel_epochs.insert(wf_id.clone(), next);
                        if let Some(tok) = state.active.get(wf_id) {
                            tok.cancel();
                        }
                    }
                    let deadline = std::time::Instant::now() + LAUNCH_VOID_CONNECTING_WAIT;
                    loop {
                        let still_connecting = state
                            .launches
                            .get(&launch_id)
                            .is_some_and(|rec| rec.phase == LaunchPhase::Connecting);
                        if !still_connecting {
                            break;
                        }
                        let rem = deadline.saturating_duration_since(std::time::Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        let (next_guard, _) = self
                            .launch_cv
                            .wait_timeout(state, rem)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state = next_guard;
                    }
                    state.launches.get(&launch_id).cloned().unwrap_or_else(|| {
                        let now2 = std::time::Instant::now();
                        LaunchRecord {
                            launch_id: launch_id.clone(),
                            client_ts_ms,
                            record_id: normalized_record_id.map(str::to_owned),
                            phase: LaunchPhase::Voided,
                            approval_id: None,
                            target: None,
                            cancel: laser_device::CancellationToken::default(),
                            void_requested: true,
                            error: Some(LAUNCH_VOIDED_MSG.into()),
                            error_code: Some(LAUNCH_VOIDED_CODE.into()),
                            terminal_status: None,
                            terminal_send_result: None,
                            updated_at: now2,
                            voided_at: Some(now2),
                        }
                    })
                }
            }
        };

        if let (Some(aid), Some(service)) = (approval_to_reject, self.approvals.as_deref()) {
            let _ = service.reject(&aid, Some("发起方已作废本次启动请求"));
        }
        Ok(self.enrich_launch_snapshot(snap))
    }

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

    /// 退出/崩溃兜底：对所有活动作业置取消并优先通过裸句柄直接写 0x18（锁中毒时恢复读取，绝不因锁中毒跳过急停）。
    /// 空闲旁观长连接（无本机活动或待确认任务）直接关闭释放，不向另一台电脑正在雕刻的控制器误发 0x18。
    pub fn abort_all_active_jobs(&self) -> Result<(), String> {
        self.clear_persistent_session_and_live_status();
        let (jobs, uncertain) = {
            let jobs_guard = self
                .active_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let uncertain_guard = self
                .uncertain_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut launching = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let active_ids: Vec<String> = launching.active.keys().cloned().collect();
            for workflow_id in active_ids {
                let next = launching
                    .cancel_epochs
                    .get(&workflow_id)
                    .copied()
                    .unwrap_or(0)
                    .wrapping_add(1);
                launching.cancel_epochs.insert(workflow_id, next);
            }
            for token in launching.active.values() {
                token.cancel();
            }
            for rec in launching.launches.values() {
                if matches!(
                    rec.phase,
                    LaunchPhase::Materializing | LaunchPhase::Connecting
                ) {
                    rec.cancel.cancel();
                }
            }
            bump_untargeted_estop_epoch(&self.target_estop_epochs);
            (
                jobs_guard.values().cloned().collect::<Vec<_>>(),
                uncertain_guard.values().cloned().collect::<Vec<_>>(),
            )
        };
        // 两轮停机：
        // 第一轮先向全部活动句柄与全部待确认句柄（必要时重开）立即写完 0x18，杜绝第 2 台及之后机器排在横幅等待后面；
        // 第二轮再并行等待独占待确认句柄的复位横幅，并为运行中的连接做有界静默保持（不读共享 LineReader），防关 socket 触发 TCP RST 丢弃 0x18。
        let mut first_error = None;
        let mut active_estopped_count = 0usize;
        for job in &jobs {
            job.cancel.cancel();
            match send_emergency_stop_transport(job.transport.as_ref()) {
                Ok(()) => active_estopped_count += 1,
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        let mut pending_banner_waits = Vec::with_capacity(uncertain.len());
        let mut needs_reconnect = Vec::new();
        for job in uncertain {
            job.cancel.cancel();
            match job.write_estop_if_handle_ready(
                &self.active_jobs,
                &self.launching_workflows,
                &self.short_io_targets,
            ) {
                Some(Ok((transport, hold_guard))) => {
                    pending_banner_waits.push((job, transport, hold_guard));
                }
                Some(Err(e)) => {
                    first_error.get_or_insert(e);
                }
                None => {
                    needs_reconnect.push(job);
                }
            }
        }
        const EXIT_MISSING_SPEC_MSG: &str =
            "原设备句柄已释放且无重连参数，无法向未知状态设备发送退出急停";
        if needs_reconnect.len() == 1 {
            let job = needs_reconnect.pop().expect("len == 1");
            match job.prepare_and_write_estop(
                &self.active_jobs,
                &self.launching_workflows,
                &self.target_estop_epochs,
                &self.transport_factory,
                &self.target_open_locks,
                &self.short_io_targets,
                EXIT_MISSING_SPEC_MSG,
            ) {
                Ok((transport, hold_guard)) => {
                    pending_banner_waits.push((job, transport, hold_guard));
                }
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        } else if needs_reconnect.len() > 1 {
            // 并行重连已释放句柄的待确认机器并立即发 0x18，避免排在前面的离线设备连接超时拖延后续在线机器。
            let results: std::sync::Mutex<
                Vec<(
                    std::sync::Arc<UncertainJob>,
                    Result<
                        (
                            std::sync::Arc<dyn laser_device::DeviceTransport>,
                            Option<ShortIoGuard>,
                        ),
                        String,
                    >,
                )>,
            > = std::sync::Mutex::new(Vec::with_capacity(needs_reconnect.len()));
            std::thread::scope(|scope| {
                for job in needs_reconnect {
                    let res_ref = &results;
                    let active_jobs = &self.active_jobs;
                    let launching = &self.launching_workflows;
                    let estop_epochs = &self.target_estop_epochs;
                    let factory = &self.transport_factory;
                    let open_locks = &self.target_open_locks;
                    let short_io = &self.short_io_targets;
                    scope.spawn(move || {
                        let outcome = job.prepare_and_write_estop(
                            active_jobs,
                            launching,
                            estop_epochs,
                            factory,
                            open_locks,
                            short_io,
                            EXIT_MISSING_SPEC_MSG,
                        );
                        res_ref
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .push((job, outcome));
                    });
                }
            });
            for (job, outcome) in results
                .into_inner()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
            {
                match outcome {
                    Ok((transport, hold_guard)) => {
                        pending_banner_waits.push((job, transport, hold_guard));
                    }
                    Err(e) => {
                        first_error.get_or_insert(e);
                    }
                }
            }
        }
        let after_writes = std::time::Instant::now();
        if pending_banner_waits.len() == 1 {
            let (job, transport, hold_guard) = pending_banner_waits.pop().expect("len == 1");
            job.await_reset_after_estop(&transport, hold_guard, Some(&self.manual_air_off_alerts));
        } else if pending_banner_waits.len() > 1 {
            let alerts = &self.manual_air_off_alerts;
            std::thread::scope(|scope| {
                for (job, transport, hold_guard) in pending_banner_waits {
                    scope.spawn(move || {
                        job.await_reset_after_estop(&transport, hold_guard, Some(alerts));
                    });
                }
            });
        }
        if active_estopped_count > 0
            && let Some(rem) = EXIT_ACTIVE_ESTOPS_SETTLE_BUDGET.checked_sub(after_writes.elapsed())
            && !rem.is_zero()
        {
            std::thread::sleep(rem);
        }
        drop(jobs);
        self.notify_background_guardian();
        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Panic Hook 专用急停：跳过本线程持有的作业表，其他线程持锁时最多等待约 50 毫秒。
    /// 锁中毒时恢复读取，只走无锁裸句柄写 0x18，不在崩溃现场阻塞重连。
    pub fn abort_all_active_jobs_nonblocking(&self) -> Result<(), String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(50);
        match self.launching_workflows.try_lock() {
            Ok(launching) => {
                for token in launching.active.values() {
                    token.cancel();
                }
            }
            Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                for token in poisoned.into_inner().active.values() {
                    token.cancel();
                }
            }
            Err(std::sync::TryLockError::WouldBlock) => {}
        }
        // 先按活动表、待确认表的顺序取快照，避免裸句柄写入拖延另一张表的读取。
        let jobs = self.active_jobs.snapshot_for_panic(deadline);
        let uncertain = self.uncertain_jobs.snapshot_for_panic(deadline);
        let active_timed_out = jobs.is_err();
        let uncertain_timed_out = uncertain.is_err();
        let mut first_error = None;
        for job in jobs.unwrap_or_default() {
            job.cancel.cancel();
            // Panic 现场绝不回退阻塞的 write_realtime，只走非阻塞裸句柄
            if let Some(raw) = job.transport.raw_abort_handle()
                && let Err(e) = raw()
            {
                first_error.get_or_insert(e);
            }
        }
        for job in uncertain.unwrap_or_default() {
            job.cancel.cancel();
            if let Some(transport) = job.try_current_handle()
                && let Some(raw) = transport.raw_abort_handle()
                && let Err(e) = raw()
            {
                first_error.get_or_insert(e);
            }
        }
        let timed_out = match (active_timed_out, uncertain_timed_out) {
            (true, true) => Some("活动作业表和待确认停止作业表"),
            (true, false) => Some("活动作业表"),
            (false, true) => Some("待确认停止作业表"),
            (false, false) => None,
        };
        if let Some(registries) = timed_out {
            use std::io::Write as _;
            let error = format!("崩溃急停读取{registries}超时，无法向表中作业发送急停");
            // 先尝试所有可读作业。崩溃钩子里写日志失败时也要返回原始错误。
            let _ = writeln!(std::io::stderr(), "{error}");
            return Err(error);
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

pub(crate) fn release_uncertain_target_handle(uncertain_jobs: &UncertainJobs, target: &str) {
    let handles: Vec<std::sync::Arc<dyn laser_device::DeviceTransport>> =
        match uncertain_jobs.lock() {
            Ok(uncertain) => uncertain
                .values()
                .filter(|old| laser_device::targets_match_canonical(&old.target, target))
                .filter_map(|old| old.release_handle())
                .collect(),
            Err(_) => Vec::new(),
        };
    drop(handles);
}

/// 将秒数整理为适合语音播报的中文时长（r77）。
pub(crate) fn format_duration_zh(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "未知".into();
    }
    if seconds < 1.0 {
        return "不到 1 秒".into();
    }
    let total = seconds.round() as u64;
    if total < 60 {
        format!("约 {total} 秒")
    } else if total < 3600 {
        let mins = total / 60;
        let secs = total % 60;
        if secs == 0 {
            format!("约 {mins} 分钟")
        } else {
            format!("约 {mins} 分 {secs} 秒")
        }
    } else {
        let hours = total / 3600;
        let mins = (total % 3600) / 60;
        if mins == 0 {
            format!("约 {hours} 小时")
        } else {
            format!("约 {hours} 小时 {mins} 分钟")
        }
    }
}

/// 从记录提取已校准的预计总时长（秒）：workflow 在 `artifacts.time_estimate`，标定记录在顶层 `time_estimate`。
pub(crate) fn record_estimated_seconds(payload: &serde_json::Value) -> Option<f64> {
    [
        &payload["artifacts"]["time_estimate"],
        &payload["time_estimate"],
    ]
    .into_iter()
    .find_map(|est| {
        est.get("estimated_seconds")
            .and_then(serde_json::Value::as_f64)
    })
    .filter(|v| v.is_finite() && *v > 0.0)
}

/// 基于已校准预计总时长与实时发送进度计算预计剩余秒数（r77 / r81）；信息不足时返回 `None`（由调用方标为“未知”，不编造）。
/// 断点续刻时 `total_lines` 为整份文件总行数、`lines_sent` 从 `start_from_line` 起步：
/// - `streaming` 按整份累计进度 `lines_sent / total_lines` 估算；
/// - `awaiting_completion`（`elapsed_ms` 仅计本轮续刻耗时）按本轮续刻占比 `1 - start_from_line / total_lines` 折算预计时长再减 `elapsed_secs`。
pub(crate) fn compute_remaining_seconds(
    estimated_total_secs: Option<f64>,
    send_result: &serde_json::Value,
) -> Option<f64> {
    let estimated_total = estimated_total_secs.filter(|v| v.is_finite() && *v > 0.0)?;
    let phase = send_result
        .get("phase")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let elapsed_secs = send_result
        .get("elapsed_ms")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0) as f64
        / 1000.0;
    let total_lines = send_result
        .get("total_lines")
        .and_then(serde_json::Value::as_u64)
        .filter(|&n| n > 0);
    let start_from_line = send_result
        .get("start_from_line")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let run_estimated_total = match total_lines {
        Some(total) if start_from_line > 0 => {
            let skipped = (start_from_line.min(total) as f64 / total as f64).clamp(0.0, 1.0);
            estimated_total * (1.0 - skipped)
        }
        _ => estimated_total,
    };
    if phase == "awaiting_completion" {
        let remaining = (run_estimated_total - elapsed_secs).max(0.0);
        return Some((remaining * 10.0).round() / 10.0);
    }
    let mode = send_result
        .get("mode")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if mode == "sd_offline" {
        let sd_pct = send_result
            .get("last_status_report")
            .and_then(serde_json::Value::as_str)
            .and_then(laser_device::parse_status_report)
            .and_then(|report| match report.sd {
                Some(laser_device::SdProgress::Running { percent, .. }) if percent.is_finite() => {
                    Some(percent.clamp(0.0, 100.0))
                }
                _ => None,
            })?;
        let remaining = estimated_total * (1.0 - sd_pct / 100.0);
        return Some((remaining.max(0.0) * 10.0).round() / 10.0);
    }
    let total_lines = total_lines?;
    let lines_sent = send_result
        .get("lines_sent")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0)
        .max(start_from_line)
        .min(total_lines);
    let remaining = if lines_sent == 0 {
        (run_estimated_total - elapsed_secs).max(0.0)
    } else {
        let progress = (lines_sent as f64 / total_lines as f64).clamp(0.0, 1.0);
        estimated_total * (1.0 - progress)
    };
    Some((remaining.max(0.0) * 10.0).round() / 10.0)
}

/// 为处于 `sending` 的任务补充 `remaining_seconds`、`remaining_text` 与 `progress_percent`。
pub(crate) fn enrich_progress_timing(payload: &mut serde_json::Value) {
    if payload.get("status").and_then(serde_json::Value::as_str) != Some("sending") {
        return;
    }
    let estimated_total = record_estimated_seconds(payload);
    let Some(send_result) = payload.get("send_result") else {
        return;
    };
    let phase = send_result
        .get("phase")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let remaining = compute_remaining_seconds(estimated_total, send_result);
    let remaining_text = match remaining {
        Some(secs) if phase == "awaiting_completion" && secs < 1.0 => {
            "即将完成（等待设备收尾）".to_owned()
        }
        Some(secs) if phase == "awaiting_completion" => {
            format!("{}（等待设备收尾）", format_duration_zh(secs))
        }
        Some(secs) => format_duration_zh(secs),
        None => "未知".to_owned(),
    };
    let progress_percent = {
        let total = send_result
            .get("total_lines")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        if total > 0 {
            let sent = send_result
                .get("lines_sent")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
                .min(total);
            Some(((sent as f64 / total as f64) * 1000.0).round() / 10.0)
        } else {
            send_result
                .get("last_status_report")
                .and_then(serde_json::Value::as_str)
                .and_then(laser_device::parse_status_report)
                .and_then(|r| match r.sd {
                    Some(laser_device::SdProgress::Running { percent, .. })
                        if percent.is_finite() =>
                    {
                        Some((percent.clamp(0.0, 100.0) * 10.0).round() / 10.0)
                    }
                    _ => None,
                })
        }
    };
    if let Some(sr_map) = payload
        .get_mut("send_result")
        .and_then(serde_json::Value::as_object_mut)
    {
        sr_map.insert(
            "estimated_total_seconds".into(),
            estimated_total.map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
        );
        sr_map.insert(
            "remaining_seconds".into(),
            remaining.map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
        );
        sr_map.insert(
            "remaining_text".into(),
            serde_json::Value::String(remaining_text.clone()),
        );
        if let Some(pct) = progress_percent {
            sr_map.insert("progress_percent".into(), serde_json::json!(pct));
        }
    }
    if let Some(map) = payload.as_object_mut() {
        map.insert(
            "remaining_seconds".into(),
            remaining.map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
        );
        map.insert(
            "remaining_text".into(),
            serde_json::Value::String(remaining_text),
        );
    }
}

pub(crate) fn overlay_live_progress(
    payload: &mut serde_json::Value,
    jobs: &ActiveJobs,
    workflow_id: &str,
) {
    if let Ok(jobs) = jobs.lock()
        && let Some(job) = jobs.get(workflow_id)
        && let Some(map) = payload.as_object_mut()
    {
        let prev_send_result = map.get("send_result").cloned();
        let prev_warnings = prev_send_result
            .as_ref()
            .and_then(|sr| sr.get("warnings"))
            .and_then(serde_json::Value::as_array)
            .filter(|arr| !arr.is_empty())
            .cloned();
        let mut live = job.live_send_result();
        if let (Some(warnings), Some(live_map)) = (prev_warnings, live.as_object_mut()) {
            live_map.insert("warnings".into(), serde_json::Value::Array(warnings));
        }
        carry_launch_ids_into_send_result(prev_send_result.as_ref(), &mut live);
        map.insert("send_result".into(), live);
        map.insert("status".into(), serde_json::Value::String("sending".into()));
    }
    enrich_progress_timing(payload);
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
