use super::*;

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

    fn serial_lifetime(&self) -> std::sync::Weak<()> {
        self.inner.serial_lifetime()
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

    fn serial_lifetime(&self) -> std::sync::Weak<()> {
        self.inner.serial_lifetime()
    }

    fn is_peer_closed(&self) -> bool {
        self.inner.is_peer_closed()
    }
}

/// 退出流程向正在流式运行的活动连接写出 `0x18` 后保持句柄存活的有界停顿（不抢读共享 `LineReader`）：
/// 覆盖 3 个 FluidNC 50 ms 实时轮询周期，避免接收缓冲有未读状态报文时立即关 socket 触发 TCP `RST` 导致固件丢弃未读 `0x18`。
pub(crate) const EXIT_ACTIVE_ESTOPS_SETTLE_BUDGET: std::time::Duration =
    std::time::Duration::from_millis(150);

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

impl ApiService {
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
                uncertain_guard
                    .values()
                    .filter(|j| j.run.as_ref().and_then(|r| r.recovered_at()).is_none())
                    .cloned()
                    .collect::<Vec<_>>(),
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
