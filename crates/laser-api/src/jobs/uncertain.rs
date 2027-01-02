use super::*;

/// 最后一个 Arc 会先把强引用数减到零，再执行析构。单看外层计数会在串口仍占用时重开。
pub(crate) struct TransportRef {
    pub(crate) link: std::sync::Weak<dyn laser_device::DeviceTransport>,
    serial: std::sync::Weak<()>,
}

impl TransportRef {
    pub(crate) fn capture(link: &std::sync::Arc<dyn laser_device::DeviceTransport>) -> Self {
        Self {
            link: std::sync::Arc::downgrade(link),
            serial: link.serial_lifetime(),
        }
    }

    fn released(&self) -> bool {
        self.link.strong_count() == 0 && self.serial.strong_count() == 0
    }
}

/// 已经断掉的设备句柄（写不出去，或写完发现对方已断开），只按句柄身份认：别人刚换上的新连接不算。
/// 急停重连时不再借用它们，串口要等它们真正放开才能重开。
#[derive(Default)]
pub(crate) struct DeadLinks(std::sync::Mutex<Vec<TransportRef>>);

impl DeadLinks {
    pub(crate) fn add(&self, link: TransportRef) {
        let mut links = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        links.retain(|old| !old.released());
        links.push(link);
    }

    pub(crate) fn contains(
        &self,
        link: &std::sync::Arc<dyn laser_device::DeviceTransport>,
    ) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .any(|dead| std::ptr::addr_eq(dead.link.as_ptr(), std::sync::Arc::as_ptr(link)))
    }

    /// 等它们被所有使用者放开（发送线程收尾、另一次急停还在等复位横幅），到点如实报失败。
    /// 每轮先调一次 `let_go`，放掉等待期间才冒出来的占用。
    pub(crate) fn wait_released(&self, target: &str, let_go: impl Fn()) -> Result<(), String> {
        let deadline = std::time::Instant::now() + laser_device::DEFAULT_TCP_CONNECT_TIMEOUT;
        loop {
            let_go();
            if self
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .all(TransportRef::released)
            {
                return Ok(());
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!(
                    "串口 {target} 的旧连接一直没放开，急停 0x18 未发出，请立刻按实体急停"
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

/// 已退出活动发送但尚未确认物理停稳的任务记录：允许为重连/探测先行释放底层串口句柄，
/// 同时持续保留 `job_id`、`target` 与 `spec`，直到新作业通过 Idle 预检启动或操作者显式确认停稳。
pub struct UncertainJob {
    pub(crate) generation: AlertGeneration,
    pub workflow_id: String,
    pub mode: &'static str,
    pub target: String,
    pub spec: Option<laser_device::ConnectionSpec>,
    pub cancel: laser_device::CancellationToken,
    pub transport: std::sync::Mutex<Option<std::sync::Arc<dyn laser_device::DeviceTransport>>>,
    /// 丢掉的断线句柄。
    pub(crate) discarded: DeadLinks,
    pub banner_wait_active: std::sync::atomic::AtomicBool,
    pub last_banner_outcome: std::sync::Mutex<Option<laser_device::PostResetBannerOutcome>>,
    pub uses_air_assist: bool,
    pub connection_lost: std::sync::atomic::AtomicBool,
    pub result_unknown: bool,
    pub fallback_estop_failed: bool,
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
            self.uncertain.discard_handle(&self.inner);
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
            self.uncertain.discard_handle(&self.inner);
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

    fn serial_lifetime(&self) -> std::sync::Weak<()> {
        self.inner.serial_lifetime()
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
        let connection_lost = job.progress.connection_lost.load(Ordering::Acquire);
        let discarded = DeadLinks::default();
        if connection_lost {
            discarded.add(TransportRef::capture(&job.transport));
        }
        std::sync::Arc::new(Self {
            generation: Default::default(),
            workflow_id: job.workflow_id.clone(),
            mode: job.mode,
            target: job.target.clone(),
            spec,
            cancel: job.cancel.clone(),
            // 已知断线的连接不留着，急停直接重连
            transport: std::sync::Mutex::new((!connection_lost).then(|| job.transport.clone())),
            discarded,
            banner_wait_active: std::sync::atomic::AtomicBool::new(false),
            last_banner_outcome: std::sync::Mutex::new(None),
            uses_air_assist: job.progress.uses_air_assist.load(Ordering::Acquire),
            connection_lost: std::sync::atomic::AtomicBool::new(connection_lost),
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
                        generation: Default::default(),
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

    /// 丢掉写不出去或对方已断开的句柄；期间别人换上的新句柄不动。
    pub(crate) fn discard_handle(&self, dead: &std::sync::Arc<dyn laser_device::DeviceTransport>) {
        let mut slot = self
            .transport
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot
            .as_ref()
            .is_some_and(|current| std::sync::Arc::ptr_eq(current, dead))
        {
            // 其他急停线程看到空槽之前，必须已经能等到这条旧连接释放。
            self.discarded.add(TransportRef::capture(dead));
            slot.take();
        }
    }

    pub(crate) fn current_handle(
        &self,
    ) -> Option<std::sync::Arc<dyn laser_device::DeviceTransport>> {
        self.transport
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(super) fn try_current_handle(
        &self,
    ) -> Option<std::sync::Arc<dyn laser_device::DeviceTransport>> {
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
    /// 本记录的句柄写不出去就丢掉，返回 `None` 由调用方重连。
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
            if send_emergency_stop_transport(transport.as_ref()).is_ok() {
                let hold = register_short_io_target_if_vacant(
                    short_io_targets,
                    &self.target,
                    transport.clone(),
                );
                return Some(Ok((transport, hold)));
            }
            self.discard_handle(&transport);
        }
        let in_flight = short_io_get(short_io_targets, &self.target)?;
        // 在途短连接也写不出去时同样交给重连
        if send_emergency_stop_transport(in_flight.transport.as_ref()).is_err() {
            self.discarded
                .add(TransportRef::capture(&in_flight.transport));
            return None;
        }
        *in_flight
            .estop_written_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(std::time::Instant::now());
        Some(Ok((in_flight.transport, None)))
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
        if matches!(spec, laser_device::ConnectionSpec::Serial { .. }) {
            self.discarded.wait_released(&self.target, || ())?;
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
        if outcome == laser_device::PostResetBannerOutcome::Eof {
            self.discard_handle(transport);
        }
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
        let write = || {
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
        };
        match write()? {
            // 写出去了但对方其实已断开：旧句柄已丢掉，重连再写一次，只重试这一次
            laser_device::PostResetBannerOutcome::Eof => write().map_err(|error: String| {
                format!("连接已被设备关闭，0x18 可能未送达，重连后也没能写出：{error}")
            }),
            outcome => Ok(outcome),
        }
    }
}

pub type UncertainJobs = std::sync::Arc<JobRegistry<UncertainJob>>;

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
