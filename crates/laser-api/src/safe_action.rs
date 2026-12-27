use super::*;

mod approval_summary;
mod framing;
mod framing_control;
mod pointer_fire;
mod short_job;

pub(crate) use approval_summary::*;
pub(crate) use framing::*;
pub(crate) use short_job::*;

fn estop_pressed_result() -> laser_contracts::ToolCallResult {
    laser_contracts::ToolCallResult::with_detail(
        false,
        crate::jobs::ESTOP_PRESSED_MSG,
        crate::jobs::ESTOP_PRESSED_CODE,
    )
}

pub(crate) fn voice_revoked_result() -> laser_contracts::ToolCallResult {
    laser_contracts::ToolCallResult::with_detail(
        false,
        "语音设备授权已失效，请重新连接",
        "voice_session_revoked",
    )
}

impl ApiService {
    /// 当前请求收到之后，这台设备有没有被急停过。
    pub(crate) fn estopped_since_request(&self, target: &str) -> bool {
        crate::jobs::launch_estop_epoch(
            &self.target_estop_epochs,
            target,
            laser_contracts::request_scope::received_at(),
        )
        .is_err()
    }

    /// 记下这次急停针对哪台设备：显式目标与任务所在设备各记一次；两者都没有才算没说明目标，
    /// 作废所有设备还没启动的请求——只带任务编号的急停不得牵连另一台机器。
    fn record_estop(&self, explicit_target: Option<&str>, job_id: Option<&str>) {
        let job = job_id.and_then(|id| self.estop_job_device(id));
        for target in explicit_target
            .into_iter()
            .chain(job.iter().flatten().map(String::as_str))
        {
            crate::jobs::bump_target_estop_epoch(&self.target_estop_epochs, target);
        }
        if explicit_target.is_none() && job.is_none() {
            crate::jobs::bump_untargeted_estop_epoch(&self.target_estop_epochs);
        }
    }

    pub(crate) fn connected_spec(&self) -> Option<laser_device::ConnectionSpec> {
        self.connected_target_snapshot()
            .and_then(|state| state.spec)
    }

    /// 按编号找任务所在的设备；`Some(None)` 是启动中、还没绑定设备的任务，取消它的启动令牌即可。
    /// 任务只会按“启动预约 → 运行中 → 待确认停止”往后走，按这个顺序逐张表查不会漏；每张表只短暂持锁。
    fn estop_job_device(&self, id: &str) -> Option<Option<String>> {
        {
            let launching = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut matched_launching = false;
            for rec in launching.launches.values() {
                if rec.record_id.as_deref() == Some(id)
                    && matches!(
                        rec.phase,
                        crate::jobs::LaunchPhase::Materializing
                            | crate::jobs::LaunchPhase::Connecting
                    )
                {
                    rec.cancel.cancel();
                    matched_launching = true;
                }
            }
            if let Some(token) = launching.active.get(id) {
                token.cancel();
                return Some(launching.active_targets.get(id).cloned());
            }
            if matched_launching {
                return Some(None);
            }
        }
        let running = self
            .active_jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .find(|job| job.workflow_id == id)
            .map(|job| job.target.clone());
        running
            .or_else(|| {
                self.uncertain_jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .values()
                    .find(|job| job.workflow_id == id)
                    .map(|job| job.target.clone())
            })
            .map(Some)
    }

    /// 处理安全动作请求：优先复用当前正在运行的任务信道（边刻边调/急停），
    /// 避免正在雕刻时重新打开串口/网络引发的设备冲突。
    pub fn handle_safe_action(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        _ctx: &laser_contracts::CallerContext,
    ) -> laser_contracts::ToolCallResult {
        self.handle_safe_action_for(args, _ctx, None)
    }

    pub(crate) fn handle_safe_action_for(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        _ctx: &laser_contracts::CallerContext,
        job_id: Option<&str>,
    ) -> laser_contracts::ToolCallResult {
        self.handle_safe_action_with_override_job(args, _ctx, job_id, None, false)
    }

    pub(crate) fn handle_safe_action_with_override_job(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        _ctx: &laser_contracts::CallerContext,
        job_id: Option<&str>,
        expected_override_job: Option<&str>,
        require_dry_run: bool,
    ) -> laser_contracts::ToolCallResult {
        if !self.voice_caller_allowed(_ctx) {
            return voice_revoked_result();
        }
        // 与 laser-tools 一致：动作名大小写不敏感，避免 "Emergency_Stop" 落空而不发 0x18（2026-11-05）。
        let action_owned = args.action.trim().to_ascii_lowercase();
        let action = action_owned.as_str();
        let bench_state = crate::process_trace::current_bench_state();
        if crate::access::is_bench_gated_safe_action(action, args.dry_run == Some(true))
            && let Err(rejection) = self.check_bench_motion_allowed(bench_state)
        {
            return rejection.into_tool_result();
        }
        if action == "emergency_stop" && job_id.is_none() && !crate::estop::names_a_machine(args) {
            return self.stop_without_target(args, _ctx, None).result;
        }
        if matches!(action, "pause" | "resume" | "stop_framing") {
            return self.control_framing(action, args, job_id, require_dry_run);
        }
        if job_id.is_some() && !matches!(action, "emergency_stop" | "soft_reset" | "status") {
            return laser_contracts::ToolCallResult::err(
                "job_id 只用于查询或停止任务，不能改变其他动作的目标",
            );
        }
        let realtime_cmd_info = laser_tools::realtime_action(action).map(|realtime| {
            (
                realtime.command,
                realtime.label,
                realtime.alters_alarm_state,
            )
        });

        let alters_alarm = realtime_cmd_info.is_some_and(|(_, _, alters)| alters);
        let is_override = realtime_cmd_info.is_some_and(|(_, _, alters)| !alters);
        let explicit_spec = if crate::estop::names_a_machine(args) {
            match laser_tools::resolve_connection_spec(
                args.port.as_deref(),
                args.host.as_deref(),
                args.baudrate,
                args.telnet_port,
                args.connection_mode.as_deref(),
            ) {
                Ok(spec) => Some(spec),
                Err(_) if job_id.is_some() => None,
                Err(error) => return laser_contracts::ToolCallResult::err(error),
            }
        } else {
            None
        };
        let explicit_target = explicit_spec
            .as_ref()
            .map(laser_device::ConnectionSpec::canonical_target_key);
        let entry_resolved_spec = explicit_spec.clone().or_else(|| {
            laser_tools::resolve_connection_spec(
                args.port.as_deref(),
                args.host.as_deref(),
                args.baudrate,
                args.telnet_port,
                args.connection_mode.as_deref(),
            )
            .ok()
        });
        // 实时字节命令（急停、软复位、倍率）与查询不占互斥任务位；分类只看 `laser_tools::realtime_action` 一张表
        let is_mutating_sequential =
            action != "status" && realtime_cmd_info.is_none() && args.dry_run != Some(true);
        // 急停先记账再写 0x18：后面目标对不上、写出失败提前返回时，还没启动的请求也必须作废
        if alters_alarm && args.dry_run != Some(true) {
            self.record_estop(explicit_target.as_deref(), job_id);
        }
        // 关激光只会让机器更安全，急停之后仍照常执行；其余会改变机器状态的动作核对请求收到之后有没有按过急停
        let received_at = if action == "laser_off" {
            None
        } else {
            laser_contracts::request_scope::received_at()
        };
        let entry_target_epoch = if is_mutating_sequential
            && let Some(spec) = entry_resolved_spec.as_ref()
        {
            let target = spec.canonical_target_key();
            match crate::jobs::launch_estop_epoch(&self.target_estop_epochs, &target, received_at) {
                Ok(epoch) => Some((target, epoch)),
                Err(_) => return estop_pressed_result(),
            }
        } else {
            None
        };
        enum StopTarget {
            Running(std::sync::Arc<ActiveJob>),
            Uncertain(std::sync::Arc<UncertainJob>),
        }
        let matched_target = {
            let jobs = if alters_alarm {
                self.active_jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
            } else {
                let Ok(jobs) = self.active_jobs.lock() else {
                    return laser_contracts::ToolCallResult::err(
                        "无法读取设备任务，请使用实体急停",
                    );
                };
                jobs
            };
            let uncertain = if alters_alarm {
                self.uncertain_jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
            } else {
                let Ok(uncertain) = self.uncertain_jobs.lock() else {
                    return laser_contracts::ToolCallResult::err(
                        "无法读取待确认停止的设备任务，请使用实体急停",
                    );
                };
                uncertain
            };
            if is_override {
                // 2026-11-27（技术书 r73）：倍率类实时动作只能命中正在运行的任务并走原任务通道，
                // 绝不新开连接向空闲控制器或另一台设备发倍率字节，避免发错目标或倍率残留到下一件。
                let running_jobs: Vec<std::sync::Arc<ActiveJob>> = jobs
                    .values()
                    .filter(|j| !j.cancel.is_cancelled())
                    .cloned()
                    .collect();
                if running_jobs.is_empty() {
                    return laser_contracts::ToolCallResult::with_detail(
                        false,
                        "当前没有正在运行的加工任务，倍率调节仅在加工运行中可用（未向设备发送）",
                        "no_active_job",
                    );
                }
                let selected = if let Some(spec) = explicit_spec.as_ref() {
                    let Some(job) = running_jobs
                        .into_iter()
                        .find(|j| spec.matches_target(&j.target))
                    else {
                        return laser_contracts::ToolCallResult::with_detail(
                            false,
                            format!(
                                "指定的设备（{}）没有正在运行的加工任务，倍率未发送，请检查目标设备",
                                spec.describe()
                            ),
                            "override_target_mismatch",
                        );
                    };
                    job
                } else if running_jobs.len() > 1 {
                    return laser_contracts::ToolCallResult::with_detail(
                        false,
                        "存在多个正在运行的设备任务，请指定要调节倍率的设备目标",
                        "override_target_ambiguous",
                    );
                } else {
                    running_jobs
                        .into_iter()
                        .next()
                        .expect("non-empty running_jobs")
                };
                if let Some(expected_id) = expected_override_job
                    && selected.workflow_id != expected_id
                {
                    return laser_contracts::ToolCallResult::with_detail(
                        false,
                        "原加工任务已结束，本次倍率审批不再作用于后续任务（未向设备发送）",
                        "override_job_ended",
                    );
                }
                Some(StopTarget::Running(selected))
            } else if let Some(id) = job_id {
                if let Some(job) = jobs.values().find(|j| j.workflow_id == id).cloned() {
                    if explicit_spec
                        .as_ref()
                        .is_some_and(|spec| !spec.matches_target(&job.target))
                    {
                        return laser_contracts::ToolCallResult::err(
                            "任务编号与指定设备不一致，停止未发送，请检查目标或使用实体急停",
                        );
                    }
                    Some(StopTarget::Running(job))
                } else if let Some(u) = uncertain.values().find(|j| j.workflow_id == id).cloned() {
                    if explicit_spec
                        .as_ref()
                        .is_some_and(|spec| !spec.matches_target(&u.target))
                    {
                        return laser_contracts::ToolCallResult::err(
                            "任务编号与指定设备不一致，停止未发送，请检查目标或使用实体急停",
                        );
                    }
                    Some(StopTarget::Uncertain(u))
                } else {
                    return laser_contracts::ToolCallResult::err(
                        "找不到此任务的设备连接；没有向其他设备发送停止，请使用实体急停",
                    );
                }
            } else if let Some(target) = explicit_target.as_ref() {
                if let Some(job) = jobs
                    .values()
                    .find(|j| laser_device::targets_match_canonical(&j.target, target))
                    .cloned()
                {
                    Some(StopTarget::Running(job))
                } else if alters_alarm {
                    uncertain
                        .values()
                        .find(|j| laser_device::targets_match_canonical(&j.target, target))
                        .cloned()
                        .map(StopTarget::Uncertain)
                } else {
                    None
                }
            } else if alters_alarm {
                let distinct_targets: std::collections::BTreeSet<String> = jobs
                    .values()
                    .map(|j| laser_device::canonicalize_target_key(&j.target))
                    .chain(
                        uncertain
                            .values()
                            .map(|u| laser_device::canonicalize_target_key(&u.target)),
                    )
                    .collect();
                if distinct_targets.len() > 1 {
                    return laser_contracts::ToolCallResult::err(
                        "存在多个设备任务，请指定停止目标；紧急情况请使用实体急停",
                    );
                }
                if let Some(job) = jobs.values().next().cloned() {
                    Some(StopTarget::Running(job))
                } else {
                    uncertain
                        .values()
                        .next()
                        .cloned()
                        .map(StopTarget::Uncertain)
                }
            } else if jobs.len() > 1 {
                return laser_contracts::ToolCallResult::err(
                    "存在多个设备任务，请指定停止目标；紧急情况请使用实体急停",
                );
            } else {
                jobs.values().next().cloned().map(StopTarget::Running)
            }
        };
        match matched_target {
            Some(StopTarget::Running(job)) => {
                if let Some((cmd, label, alters_alarm)) = realtime_cmd_info {
                    if args.dry_run == Some(true) {
                        return estop_preview_result(label);
                    }
                    if alters_alarm {
                        return self.estop_io().stop_running(job, label);
                    }
                    if laser_contracts::safe_action_requires_approval(action)
                        && self.estopped_since_request(&job.target)
                    {
                        return estop_pressed_result();
                    }
                    if let Err(rejection) = crate::access::verify_bench_transport_latched(
                        bench_state,
                        &self.bench_runs,
                        &job,
                        action,
                        true,
                    ) {
                        return rejection.into_tool_result();
                    }
                    match job.transport.write_realtime(cmd) {
                        Ok(()) => {
                            return laser_contracts::ToolCallResult::ok(format!(
                                "{label} 已实时发送到正在运行的加工任务（目标 {}），即时生效（不停机）",
                                job.target
                            ));
                        }
                        Err(e) => {
                            return laser_contracts::ToolCallResult::err(format!(
                                "{label} 发送失败（目标 {}）: {e}",
                                job.target
                            ));
                        }
                    }
                } else if action == "status" {
                    let _ = job
                        .transport
                        .write_realtime(laser_device::RealtimeCommand::StatusQuery);
                    let sent = job
                        .progress
                        .lines_sent
                        .load(std::sync::atomic::Ordering::Relaxed);
                    let total = job
                        .progress
                        .total_lines
                        .load(std::sync::atomic::Ordering::Relaxed);
                    return laser_contracts::ToolCallResult::with_detail(
                        true,
                        format!(
                            "设备正在加工中（目标 {}），已确认 {}/{} 行",
                            job.target, sent, total
                        ),
                        "active_job_streaming",
                    );
                } else {
                    return laser_contracts::ToolCallResult::err(format!(
                        "设备正在执行加工任务（目标 {}），禁止下发 {action} 等顺序指令（请先等待加工完成或执行急停）",
                        job.target
                    ));
                }
            }
            Some(StopTarget::Uncertain(job)) => {
                if let Some((_cmd, label, true)) = realtime_cmd_info {
                    if args.dry_run == Some(true) {
                        return estop_preview_result(label);
                    }
                    return self.estop_io().stop_uncertain(&job, label);
                } else if action == "status" {
                    return laser_contracts::ToolCallResult::with_detail(
                        false,
                        "任务执行结果和停机状态未知，请使用急停重试并到现场确认",
                        "job_result_unknown",
                    );
                } else {
                    return laser_contracts::ToolCallResult::err(format!(
                        "设备此前任务停机状态未确认（目标 {}），请先到现场确认或执行急停",
                        job.target
                    ));
                }
            }
            None => {
                if is_override {
                    return laser_contracts::ToolCallResult::with_detail(
                        false,
                        "当前没有正在运行的加工任务，倍率调节仅在加工运行中可用（未向设备发送）",
                        "no_active_job",
                    );
                }
            }
        }

        if alters_alarm {
            // 不带地址的软复位：没有正在刻的任务时发给现在连着的那台，都没有才由 laser-tools 退回 `.env` 默认设备
            let connected = if explicit_spec.is_none() && job_id.is_none() {
                self.connected_spec()
            } else {
                None
            };
            let mut args = args.clone();
            if let Some(spec) = connected.as_ref() {
                apply_spec_to_safe_action(&mut args, spec);
            }
            return self.estop_io().stop_address(
                &args,
                connected.or(entry_resolved_spec).as_ref(),
                &laser_device::CancellationToken::default(),
            );
        }
        if self.is_shutdown_requested() {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "服务正在关闭，已拒绝新的设备操作",
                "host_shutting_down",
            );
        }
        if !laser_contracts::is_safe_action_stop_or_halt(action)
            && !action.eq_ignore_ascii_case("laser_off")
            && args.dry_run != Some(true)
            && self.should_block_disconnected_safe_action(args, _ctx)
        {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                crate::connection::DISCONNECTED_NON_WORKBENCH_MSG,
                "laser_not_connected",
            );
        }
        let permit = match self.voice_permit(_ctx) {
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
        let recyclable_raw_slot: std::sync::Arc<
            std::sync::Mutex<
                Option<(
                    laser_device::ConnectionSpec,
                    std::sync::Arc<dyn laser_device::DeviceTransport>,
                )>,
            >,
        > = std::sync::Arc::new(std::sync::Mutex::new(None));
        let recyclable_for_opener = recyclable_raw_slot.clone();
        let registered_job: std::sync::Arc<
            std::sync::Mutex<Option<(std::sync::Arc<ActiveJob>, laser_device::ConnectionSpec)>>,
        > = std::sync::Arc::new(std::sync::Mutex::new(None));
        let registered_for_opener = registered_job.clone();
        let short_io_guard_slot: std::sync::Arc<std::sync::Mutex<Option<ShortIoGuard>>> =
            std::sync::Arc::new(std::sync::Mutex::new(None));
        let short_io_guard_for_opener = short_io_guard_slot.clone();
        let mutating_epoch_slot: std::sync::Arc<std::sync::Mutex<Option<(String, u64)>>> =
            std::sync::Arc::new(std::sync::Mutex::new(
                is_mutating_sequential
                    .then(|| entry_target_epoch.clone())
                    .flatten(),
            ));
        let mutating_epoch_for_opener = mutating_epoch_slot.clone();
        let entry_epoch_for_opener = entry_target_epoch;
        let job_id_for_opener = safe_job_id.clone();
        let require_bench_latched =
            is_mutating_sequential && crate::access::is_bench_gated_safe_action(action, false);
        let bench_rejected_slot: std::sync::Arc<
            std::sync::Mutex<Option<crate::access::BenchMotionRejection>>,
        > = std::sync::Arc::new(std::sync::Mutex::new(None));
        let bench_rejected_for_opener = bench_rejected_slot.clone();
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
                    *bench_rejected_for_opener
                        .lock()
                        .unwrap_or_else(|p| p.into_inner()) = Some(rejection);
                    return Err(rejection.message().to_owned());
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
                if let Some(raw) = maybe_recyclable {
                    *recyclable_for_opener
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        Some((spec.clone(), raw));
                }
                let transport_arc: std::sync::Arc<dyn laser_device::DeviceTransport> =
                    std::sync::Arc::from(opened);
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
                            *bench_rejected_for_opener
                                .lock()
                                .unwrap_or_else(|p| p.into_inner()) = Some(rejection);
                            return Err(rejection.message().to_owned());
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
        struct SafeActionJobCleanup {
            active_jobs: ActiveJobs,
            uncertain_jobs: UncertainJobs,
            registered: std::sync::Arc<
                std::sync::Mutex<Option<(std::sync::Arc<ActiveJob>, laser_device::ConnectionSpec)>>,
            >,
            short_io_guard: std::sync::Arc<std::sync::Mutex<Option<ShortIoGuard>>>,
            recyclable_raw: std::sync::Arc<
                std::sync::Mutex<
                    Option<(
                        laser_device::ConnectionSpec,
                        std::sync::Arc<dyn laser_device::DeviceTransport>,
                    )>,
                >,
            >,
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
                            !laser_device::targets_match_canonical(
                                &old.target,
                                &uncertain_entry.target,
                            )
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
                    && self.succeeded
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
            allow_recycle: true,
            cancel: cancel.clone(),
            dispatched: dispatched.clone(),
            succeeded: false,
        };
        // 动作成功后顺序信道是否干净：脏信道（如 `$$` 还欠终止 `ok`）的句柄不得归还长连接槽复用
        let channel_clean = std::sync::atomic::AtomicBool::new(false);
        let result = laser_tools::execute_laser_safe_action_reporting_channel(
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
            Some(&channel_clean),
        );
        if let Some(rejection) = bench_rejected_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            return rejection.into_tool_result();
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
        let channel_clean = channel_clean.load(std::sync::atomic::Ordering::Acquire);
        cleanup.succeeded = result.success;
        if !channel_clean {
            cleanup.allow_recycle = false;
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
}
