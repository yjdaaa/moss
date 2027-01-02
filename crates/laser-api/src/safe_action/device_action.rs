use super::*;
use std::sync::{Arc, Mutex};

type ActionSlot<T> = Arc<Mutex<Option<T>>>;
type RawTransport = (
    laser_device::ConnectionSpec,
    Arc<dyn laser_device::DeviceTransport>,
);
type RegisteredJob = (Arc<ActiveJob>, laser_device::ConnectionSpec);

struct ActionIo {
    recyclable_raw_slot: ActionSlot<RawTransport>,
    registered_job: ActionSlot<RegisteredJob>,
    short_io_guard_slot: ActionSlot<ShortIoGuard>,
    mutating_epoch_slot: ActionSlot<(String, u64)>,
    require_bench_latched: bool,
    open_rejection: ActionSlot<laser_contracts::ToolCallResult>,
    opener: laser_tools::TransportOpener,
}

impl ApiService {
    pub(super) fn execute_device_action(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        ctx: &laser_contracts::CallerContext,
        job_id: Option<&str>,
        action: &str,
        require_dry_run: bool,
        is_mutating_sequential: bool,
        received_at: Option<std::time::Instant>,
        entry_resolved_spec: Option<laser_device::ConnectionSpec>,
        entry_target_epoch: Option<(String, u64)>,
    ) -> laser_contracts::ToolCallResult {
        let bench_state = crate::process_trace::current_bench_state();
        let permit = match self.voice_permit(ctx) {
            Ok(permit) => permit,
            Err(_) => {
                return laser_contracts::ToolCallResult::err("语音设备授权已失效，请重新连接");
            }
        };
        let cancel = laser_device::CancellationToken::default();
        let safe_job_id = job_id
            .map(str::to_owned)
            .unwrap_or_else(|| next_workflow_id().replacen("wf-", "safe-", 1));
        let _launch_guard = if is_mutating_sequential {
            match reserve_workflow_launch(
                &self.active_jobs,
                &self.launching_workflows,
                &safe_job_id,
                None,
            ) {
                Ok(mut guard) => {
                    if let Ok(mut state) = self.launching_workflows.lock() {
                        state.active.insert(safe_job_id.clone(), cancel.clone());
                        if let Some((ref entry_target, _)) = entry_target_epoch {
                            state
                                .active_targets
                                .insert(safe_job_id.clone(), entry_target.clone());
                        }
                    }
                    guard.reservations = self.launching_workflows.clone();
                    Some(guard)
                }
                Err(_) => {
                    return laser_contracts::ToolCallResult::err(
                        "相同任务编号正在执行安全动作，请勿重复提交",
                    );
                }
            }
        } else {
            None
        };

        // 按原声明顺序解构，退出时先清理任务，再释放 opener 和共享槽，最后释放启动预约。
        let ActionIo {
            recyclable_raw_slot,
            registered_job,
            short_io_guard_slot,
            mutating_epoch_slot,
            require_bench_latched,
            open_rejection,
            opener,
        } = self.prepare_action_io(
            &cancel,
            &safe_job_id,
            action,
            bench_state,
            require_dry_run,
            is_mutating_sequential,
            received_at,
            entry_target_epoch,
        );
        let dispatched = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut cleanup = SafeActionJobCleanup {
            active_jobs: self.active_jobs.clone(),
            uncertain_jobs: self.uncertain_jobs.clone(),
            registered: registered_job,
            short_io_guard: short_io_guard_slot,
            recyclable_raw: recyclable_raw_slot.clone(),
            persistent_session: self.persistent_session.clone(),
            laser_connected: self.laser_connected.clone(),
            laser_connected_target: self.laser_connected_target.clone(),
            shutdown_requested: self.shutdown_requested.clone(),
            short_io_targets: self.short_io_targets.clone(),
            target_open_locks: self.target_open_locks.clone(),
            guardian_wake: self.guardian_wake.clone(),
            allow_recycle: false,
            cancel: cancel.clone(),
            dispatched: dispatched.clone(),
            succeeded: false,
        };
        let mut channel = laser_tools::ActionChannelReport::default();
        let result = laser_tools::execute_laser_safe_action_observed(
            args,
            &opener,
            &|| {
                if let Some((ref tgt, snap)) = *mutating_epoch_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    && crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, tgt)
                        != snap
                {
                    cancel.cancel();
                }
                permit
                    .as_ref()
                    .is_none_or(|p| p.load(std::sync::atomic::Ordering::Acquire))
            },
            is_mutating_sequential.then_some(&cancel),
            is_mutating_sequential.then_some(dispatched.as_ref()),
            &mut channel,
        );
        if let Some(rejection) = open_rejection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            return rejection;
        }
        let result = if require_bench_latched && bench_state == crate::bench_run::DRYRUN {
            let registered = cleanup.registered.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((job, _)) = registered.as_ref() {
                self.bench_runs.finish_safe_action(
                    job,
                    action,
                    result,
                    dispatched.load(std::sync::atomic::Ordering::Acquire),
                )
            } else {
                result
            }
        } else {
            result
        };
        cleanup.succeeded = result.success;
        cleanup.allow_recycle = channel.clean;
        // 只处理已接管设备、还没写动作的失败。入口拒绝没有借走连接，不动缓存。
        if !result.success
            && !dispatched.load(std::sync::atomic::Ordering::Acquire)
            && let Some((_, spec)) = cleanup.registered.lock().ok().and_then(|slot| slot.clone())
        {
            let key = crate::machine_profiles::connection_target_key(&spec);
            if let Some(report) = channel.rejected_status
                && channel.clean
                && !cancel.is_cancelled()
                && self.is_target_currently_connected(&spec.canonical_target_key())
            {
                self.update_live_machine_status(
                    &key,
                    spec.mode(),
                    report,
                    self.is_target_deferred_handshake(&key),
                );
            } else if !channel.clean || cancel.is_cancelled() {
                self.clear_live_machine_status_for_target(&key);
            }
        }
        if action == "status"
            && result.success
            && let Some(ref raw_line) = result.detail
            && let Some(report) = laser_device::parse_status_report(raw_line)
        {
            let spec_opt = recyclable_raw_slot
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(|(s, _)| s.clone()))
                .or(entry_resolved_spec);
            if let Some(used_spec) = spec_opt {
                let target_key = crate::machine_profiles::connection_target_key(&used_spec);
                self.update_live_machine_status(
                    &target_key,
                    used_spec.mode(),
                    report,
                    self.is_target_deferred_handshake(&target_key),
                );
            }
        }
        result
    }

    fn prepare_action_io(
        &self,
        cancel: &laser_device::CancellationToken,
        safe_job_id: &str,
        action: &str,
        bench_state: crate::process_trace::BenchHeaderState,
        require_dry_run: bool,
        is_mutating_sequential: bool,
        received_at: Option<std::time::Instant>,
        entry_target_epoch: Option<(String, u64)>,
    ) -> ActionIo {
        let shutdown_flag = self.shutdown_requested.clone();
        let factory = self.transport_factory.clone();
        let has_custom_factory = self.has_custom_transport_factory;
        let persistent_for_opener = self.persistent_session.clone();
        let dry_run_for_opener = self.dry_run.clone();
        let dry_run_block_handler = self.make_dry_run_block_handler();
        let uncertain_for_opener = self.uncertain_jobs.clone();
        let open_locks_for_opener = self.target_open_locks.clone();
        let estop_epochs_for_opener = self.target_estop_epochs.clone();
        let active_for_opener = self.active_jobs.clone();
        let launching_for_opener = self.launching_workflows.clone();
        let short_io_for_opener = self.short_io_targets.clone();
        let cancel_for_opener = cancel.clone();
        let recyclable_raw_slot: ActionSlot<RawTransport> = Arc::new(Mutex::new(None));
        let recyclable_for_opener = recyclable_raw_slot.clone();
        let registered_job: ActionSlot<RegisteredJob> = Arc::new(Mutex::new(None));
        let registered_for_opener = registered_job.clone();
        let short_io_guard_slot: ActionSlot<ShortIoGuard> = Arc::new(Mutex::new(None));
        let short_io_guard_for_opener = short_io_guard_slot.clone();
        let mutating_epoch_slot: ActionSlot<(String, u64)> = Arc::new(Mutex::new(
            is_mutating_sequential
                .then(|| entry_target_epoch.clone())
                .flatten(),
        ));
        let mutating_epoch_for_opener = mutating_epoch_slot.clone();
        let entry_epoch_for_opener = entry_target_epoch;
        let job_id_for_opener = safe_job_id.to_owned();
        let require_bench_latched =
            is_mutating_sequential && crate::access::is_bench_gated_safe_action(action, false);
        // TransportOpener 只能返回字符串，另存结构化拒绝结果供路由与审批落账。
        let open_rejection = Arc::new(Mutex::new(None));
        let rejection_slot = open_rejection.clone();
        let reject = move |result: laser_contracts::ToolCallResult| {
            let message = result.result.clone();
            *rejection_slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(result);
            message
        };
        let runs = self.bench_runs.clone();
        let bench_action = action.to_owned();

        let opener: laser_tools::TransportOpener = std::sync::Arc::new(
            move |spec: &laser_device::ConnectionSpec, _timeout: std::time::Duration| {
                if is_mutating_sequential
                    && shutdown_flag.load(std::sync::atomic::Ordering::Acquire)
                {
                    return Err("服务正在关闭，已拒绝建立新的设备连接".to_owned());
                }
                if cancel_for_opener.is_cancelled() {
                    return Err("操作已取消，未打开设备连接".to_owned());
                }
                let target_desc = spec.canonical_target_key();
                let mutex = target_open_mutex(&open_locks_for_opener, &target_desc);
                let epoch_before = match entry_epoch_for_opener
                    .as_ref()
                    .filter(|(t, _)| laser_device::targets_match_canonical(t, &target_desc))
                {
                    Some((_, epoch)) => *epoch,
                    None => crate::jobs::launch_estop_epoch(
                        &estop_epochs_for_opener,
                        &target_desc,
                        received_at.filter(|_| is_mutating_sequential),
                    )
                    .map_err(|_| crate::jobs::ESTOP_PRESSED_MSG.to_owned())?,
                };
                if is_mutating_sequential {
                    crate::jobs::bind_launch_target(
                        &launching_for_opener,
                        &job_id_for_opener,
                        &target_desc,
                    );
                    *mutating_epoch_for_opener
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        Some((target_desc.clone(), epoch_before));
                }
                let open_guard = mutex
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if is_mutating_sequential
                    && (cancel_for_opener.is_cancelled()
                        || crate::jobs::current_target_estop_epoch(
                            &estop_epochs_for_opener,
                            &target_desc,
                        ) != epoch_before)
                {
                    cancel_for_opener.cancel();
                    return Err("建连前收到急停/取消，已拒绝打开设备连接".to_owned());
                }
                {
                    let jobs = active_for_opener
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if let Some(busy) = jobs
                        .values()
                        .find(|j| laser_device::targets_match_canonical(&j.target, &target_desc))
                    {
                        return Err(format!(
                            "设备 {target_desc} 正在执行 {}，禁止并发打开新通道",
                            busy.workflow_id
                        ));
                    }
                }
                if !is_mutating_sequential {
                    let uncertain_wf = uncertain_for_opener.lock().ok().and_then(|uncertain| {
                        uncertain
                            .values()
                            .find(|j| {
                                laser_device::targets_match_canonical(&j.target, &target_desc)
                            })
                            .map(|j| j.workflow_id.clone())
                    });
                    if let Some(wf_id) = uncertain_wf {
                        return Err(format!(
                            "设备 {target_desc} 存在待确认停止的任务 {wf_id}，请先核实硬件停机或按急停"
                        ));
                    }
                }
                if crate::jobs::short_io_contains(&short_io_for_opener, &target_desc) {
                    return Err(format!(
                        "设备 {target_desc} 正在执行连接探测或状态查询，禁止并发打开新通道"
                    ));
                }
                if require_bench_latched
                    && bench_state == crate::bench_run::DRYRUN
                    && let Err(rejection) = runs.check_target(&target_desc, &uncertain_for_opener)
                {
                    return Err(reject(rejection.into_tool_result()));
                }
                if is_mutating_sequential {
                    release_uncertain_target_handle(&uncertain_for_opener, &target_desc);
                }
                let (opened, maybe_recyclable): (
                    Box<dyn laser_device::DeviceTransport>,
                    Option<std::sync::Arc<dyn laser_device::DeviceTransport>>,
                ) = if !has_custom_factory {
                    let taken = {
                        let mut p_guard = persistent_for_opener
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if p_guard.as_ref().is_some_and(|cur| {
                            laser_device::targets_match_canonical(
                                &cur.canonical_target,
                                &target_desc,
                            )
                        }) {
                            p_guard.take()
                        } else {
                            None
                        }
                    };
                    let raw: std::sync::Arc<dyn laser_device::DeviceTransport> = match taken {
                        Some(session) => session.raw_transport,
                        None => std::sync::Arc::from((factory)(spec)?),
                    };
                    let wrapped = Box::new(
                        laser_device::DryRunTransport::wrap(
                            Box::new(raw.clone()) as Box<dyn laser_device::DeviceTransport>,
                            dry_run_for_opener.clone(),
                        )
                        .with_block_handler(dry_run_block_handler.clone())
                        .with_write_permit(runs.write_permit()),
                    );
                    (wrapped, Some(raw))
                } else {
                    (
                        Box::new(
                            laser_device::DryRunTransport::wrap(
                                (factory)(spec)?,
                                dry_run_for_opener.clone(),
                            )
                            .with_block_handler(dry_run_block_handler.clone())
                            .with_write_permit(runs.write_permit()),
                        ),
                        None,
                    )
                };
                let transport_arc: std::sync::Arc<dyn laser_device::DeviceTransport> =
                    std::sync::Arc::from(opened);
                // 建连期间空跑可能关闭或到期。未锁存时直接释放，不登记任务、不写握手。
                if require_dry_run && !transport_arc.is_dry_run_latched() {
                    return Err(reject(dry_run_required_result()));
                }
                if let Some(raw) = maybe_recyclable {
                    *recyclable_for_opener
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        Some((spec.clone(), raw));
                }
                if is_mutating_sequential {
                    let job = std::sync::Arc::new(ActiveJob {
                        workflow_id: job_id_for_opener.clone(),
                        mode: spec.mode(),
                        target: target_desc.clone(),
                        cancel: cancel_for_opener.clone(),
                        progress: std::sync::Arc::new(laser_device::JobProgress::default()),
                        transport: transport_arc.clone(),
                        started_at: std::time::Instant::now(),
                        spec: Some(spec.clone()),
                    });
                    {
                        let mut jobs = active_for_opener
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if let Some(busy) = jobs.values().find(|j| {
                            laser_device::targets_match_canonical(&j.target, &target_desc)
                        }) {
                            return Err(format!(
                                "设备 {target_desc} 正在执行 {}，禁止并发下发其他安全动作",
                                busy.workflow_id
                            ));
                        }
                        if shutdown_flag.load(std::sync::atomic::Ordering::Acquire) {
                            return Err("登记活动通道时服务进入关闭流程，已拒绝继续操作".to_owned());
                        }
                        if require_bench_latched
                            && let Err(rejection) = crate::access::verify_bench_transport_latched(
                                bench_state,
                                &runs,
                                &job,
                                &bench_action,
                                false,
                            )
                        {
                            return Err(reject(rejection.into_tool_result()));
                        }
                        jobs.insert(job_id_for_opener.clone(), job.clone());
                        *registered_for_opener
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                            Some((job, spec.clone()));
                    }
                    drop(open_guard);
                    if require_bench_latched
                        && bench_state == crate::bench_run::DRYRUN
                        && !crate::bench_run::machine_idle(transport_arc.as_ref())
                    {
                        return Err("空跑动作前未能确认机器空闲".to_owned());
                    }
                    if cancel_for_opener.is_cancelled()
                        || crate::jobs::current_target_estop_epoch(
                            &estop_epochs_for_opener,
                            &target_desc,
                        ) != epoch_before
                    {
                        cancel_for_opener.cancel();
                        let _ = crate::jobs::send_emergency_stop_and_await_reset(
                            transport_arc.as_ref(),
                        );
                        return Err(
                            "登记活动通道后检测到并发急停/取消，已发送急停 0x18 并中止动作"
                                .to_owned(),
                        );
                    }
                } else {
                    if cancel_for_opener.is_cancelled() {
                        return Err("建连期间收到取消/急停，已拒绝继续操作".to_owned());
                    }
                    let guard = register_short_io_target(
                        &short_io_for_opener,
                        &target_desc,
                        transport_arc.clone(),
                    );
                    *short_io_guard_for_opener
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(guard);
                    drop(open_guard);
                }
                Ok(Box::new(transport_arc) as Box<dyn laser_device::DeviceTransport>)
            },
        );
        ActionIo {
            recyclable_raw_slot,
            registered_job,
            short_io_guard_slot,
            mutating_epoch_slot,
            require_bench_latched,
            open_rejection,
            opener,
        }
    }
}

struct SafeActionJobCleanup {
    active_jobs: ActiveJobs,
    uncertain_jobs: UncertainJobs,
    registered: ActionSlot<RegisteredJob>,
    short_io_guard: ActionSlot<ShortIoGuard>,
    recyclable_raw: ActionSlot<RawTransport>,
    persistent_session: crate::service::PersistentSessionSlot,
    laser_connected: std::sync::Arc<std::sync::atomic::AtomicBool>,
    laser_connected_target:
        std::sync::Arc<std::sync::RwLock<Option<crate::service::ConnectedTargetState>>>,
    shutdown_requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    short_io_targets: ShortIoTargets,
    target_open_locks: TargetOpenLocks,
    guardian_wake: std::sync::Arc<crate::guardian::GuardianWake>,
    allow_recycle: bool,
    cancel: laser_device::CancellationToken,
    dispatched: std::sync::Arc<std::sync::atomic::AtomicBool>,
    succeeded: bool,
}
impl Drop for SafeActionJobCleanup {
    fn drop(&mut self) {
        let _ = self
            .short_io_guard
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let recyclable = self
            .recyclable_raw
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some((job, spec)) = self
            .registered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            if !self.succeeded
                && (self.cancel.is_cancelled()
                    || self.dispatched.load(std::sync::atomic::Ordering::Acquire))
            {
                // 底层连接先于任务句柄放开：急停等任务句柄放开后就会重开串口
                drop(recyclable);
                let uncertain_entry = UncertainJob::from_active(&job, Some(spec));
                let mut jobs = self
                    .active_jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let mut uncertain = self
                    .uncertain_jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                jobs.remove(&job.workflow_id);
                uncertain.retain(|_, old| {
                    !laser_device::targets_match_canonical(&old.target, &uncertain_entry.target)
                });
                uncertain.insert(job.workflow_id.clone(), uncertain_entry);
                return;
            }
            let mut jobs = self
                .active_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            jobs.remove(&job.workflow_id);
            drop(jobs);
            drop(job);
        }
        if self.allow_recycle
            && (self.succeeded || !self.dispatched.load(std::sync::atomic::Ordering::Acquire))
            && !self.cancel.is_cancelled()
            && let Some((spec, raw)) = recyclable
        {
            crate::service::recycle_clean_raw_transport(
                &self.persistent_session,
                &self.laser_connected,
                &self.laser_connected_target,
                &self.shutdown_requested,
                &self.active_jobs,
                &self.uncertain_jobs,
                &self.short_io_targets,
                &self.target_open_locks,
                &self.guardian_wake,
                &spec,
                raw,
            );
        }
    }
}
