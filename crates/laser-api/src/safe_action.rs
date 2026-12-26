use super::*;

fn estop_pressed_result() -> laser_contracts::ToolCallResult {
    laser_contracts::ToolCallResult::with_detail(
        false,
        crate::jobs::ESTOP_PRESSED_MSG,
        crate::jobs::ESTOP_PRESSED_CODE,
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
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "语音设备授权已失效，请重新连接",
                "voice_session_revoked",
            );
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
        let has_host = args.host.as_deref().is_some_and(|s| !s.trim().is_empty());
        let has_port = args.port.as_deref().is_some_and(|s| !s.trim().is_empty());
        let mode_hint = args
            .connection_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let active_mode_field_present = match mode_hint.as_deref() {
            Some("network") => has_host,
            Some("serial") => has_port,
            _ => has_host || has_port,
        };
        let explicit_spec = if active_mode_field_present {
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
                        return laser_contracts::ToolCallResult::ok(format!(
                            "仅预览：{label}；未向设备发送"
                        ));
                    }
                    if alters_alarm {
                        crate::jobs::bump_target_estop_epoch(
                            &self.target_estop_epochs,
                            &job.target,
                        );
                        crate::jobs::cancel_launching_workflows_for_target(
                            &self.launching_workflows,
                            &job.target,
                        );
                        // 与 HTTP 取消同口径推进取消世代，阻止并发待启动续雕复用急停前快照
                        let _ = mark_job_cancelled_in_memory(
                            &self.active_jobs,
                            &self.launching_workflows,
                            &job.workflow_id,
                        );
                        job.cancel.cancel();
                        if let Err(error) = send_emergency_stop_transport(job.transport.as_ref()) {
                            return laser_contracts::ToolCallResult::err(format!(
                                "作业取消已请求，但急停 0x18 发送失败：{error}"
                            ));
                        }
                        return laser_contracts::ToolCallResult::ok(format!(
                            "{label} 已发送到任务的原设备通道（目标 {}），不代表实际停机，请确认硬件状态",
                            job.target
                        ));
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
                        return laser_contracts::ToolCallResult::ok(format!(
                            "仅预览：{label}；未向设备发送"
                        ));
                    }
                    job.cancel.cancel();
                    let banner_outcome = match job.write_emergency_stop(
                        &self.active_jobs,
                        &self.launching_workflows,
                        &self.target_estop_epochs,
                        &self.transport_factory,
                        &self.target_open_locks,
                        &self.short_io_targets,
                        Some(&self.manual_air_off_alerts),
                    ) {
                        Ok(outcome) => outcome,
                        Err(error) => {
                            return laser_contracts::ToolCallResult::err(format!(
                                "作业取消已请求，但急停 0x18 发送失败：{error}"
                            ));
                        }
                    };
                    let mut msg = format!(
                        "{label} 已发送到任务的原设备通道（目标 {}，此前任务结果未知），不代表实际停机，请确认硬件状态",
                        job.target
                    );
                    if banner_outcome == laser_device::PostResetBannerOutcome::Eof {
                        msg.push_str("；连接被设备关闭，0x18 可能未送达，请按实体急停");
                    }
                    return laser_contracts::ToolCallResult::with_detail(
                        true,
                        msg,
                        format!("post_reset_banner={}", banner_outcome.as_str()),
                    );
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

        let is_estop_action = laser_contracts::is_emergency_stop_action(action);
        if self.is_shutdown_requested() && !is_estop_action {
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
        let permit = if is_estop_action {
            None
        } else {
            match self.voice_permit(_ctx) {
                Ok(permit) => permit,
                Err(_) => {
                    return laser_contracts::ToolCallResult::err("语音设备授权已失效，请重新连接");
                }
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
        let manual_air_off_alerts_for_opener = self.manual_air_off_alerts.clone();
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
        let exclusive_bystander_session_slot: std::sync::Arc<
            std::sync::Mutex<
                Option<(
                    laser_device::ConnectionSpec,
                    std::sync::Arc<dyn laser_device::DeviceTransport>,
                )>,
            >,
        > = std::sync::Arc::new(std::sync::Mutex::new(None));
        let exclusive_bystander_for_opener = exclusive_bystander_session_slot.clone();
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
            move |spec: &laser_device::ConnectionSpec, timeout: std::time::Duration| {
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
                // 急停/软复位（alters_alarm）绝不阻塞等待 target_open_mutex（避免排在慢建连或横幅等待后面）：
                // 先推进每目标急停纪元并取消同目标在途启动预约，再无锁查询活动作业、在途短连接与待确认任务；
                // 拿不到打开锁时，网络目标另开回退通道并在写出 0x18 后重扫活动表，串口目标有界轮询在途句柄而不双开端口。
                if alters_alarm {
                    crate::jobs::bump_target_estop_epoch(&estop_epochs_for_opener, &target_desc);
                    crate::jobs::cancel_launching_workflows_for_target(
                        &launching_for_opener,
                        &target_desc,
                    );
                    let try_borrow_existing = |allow_idle_persistent: bool| -> Option<
                        Box<dyn laser_device::DeviceTransport>,
                    > {
                        let active_hit = active_for_opener
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .values()
                            .find(|j| {
                                laser_device::targets_match_canonical(&j.target, &target_desc)
                            })
                            .cloned();
                        if let Some(busy) = active_hit {
                            let _ = mark_job_cancelled_in_memory(
                                &active_for_opener,
                                &launching_for_opener,
                                &busy.workflow_id,
                            );
                            busy.cancel.cancel();
                            return Some(Box::new(crate::jobs::SharedRealtimeOnlyTransport::new(
                                busy.transport.clone(),
                            ))
                                as Box<dyn laser_device::DeviceTransport>);
                        }
                        let short_io_hit =
                            crate::jobs::short_io_get(&short_io_for_opener, &target_desc);
                        if let Some(entry) = short_io_hit {
                            if let Some(uncertain) = uncertain_for_opener
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .values()
                                .find(|j| {
                                    laser_device::targets_match_canonical(&j.target, &target_desc)
                                })
                                .cloned()
                            {
                                uncertain.cancel.cancel();
                            }
                            return Some(Box::new(
                                crate::jobs::SharedRealtimeOnlyTransport::with_short_io_stamp(
                                    entry.transport,
                                    entry.estop_written_at,
                                ),
                            )
                                as Box<dyn laser_device::DeviceTransport>);
                        }
                        let uncertain_hit = uncertain_for_opener
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .values()
                            .find(|j| {
                                laser_device::targets_match_canonical(&j.target, &target_desc)
                            })
                            .cloned();
                        if let Some(uncertain) = uncertain_hit {
                            uncertain.cancel.cancel();
                            if let Some(existing) = uncertain.current_handle() {
                                if let Some(wait_guard) = uncertain.try_claim_banner_wait() {
                                    if let Some(guard) =
                                        crate::jobs::register_short_io_target_if_vacant(
                                            &short_io_for_opener,
                                            &target_desc,
                                            existing.clone(),
                                        )
                                    {
                                        *short_io_guard_for_opener
                                            .lock()
                                            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                            Some(guard);
                                        return Some(Box::new(
                                            crate::jobs::UncertainBannerTrackingTransport {
                                                inner: existing,
                                                uncertain: uncertain.clone(),
                                                alerts: manual_air_off_alerts_for_opener.clone(),
                                                _wait_guard: wait_guard,
                                            },
                                        )
                                            as Box<dyn laser_device::DeviceTransport>);
                                    }
                                    drop(wait_guard);
                                }
                                return Some(
                                    Box::new(crate::jobs::SharedRealtimeOnlyTransport::new(
                                        existing,
                                    ))
                                        as Box<dyn laser_device::DeviceTransport>,
                                );
                            }
                        }
                        if allow_idle_persistent && !has_custom_factory {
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
                            if let Some(session) = taken {
                                // 从 `persistent_session` 独占取出的长连接句柄（仅在持有 `target_open_mutex` 时取出，
                                // 本机无任何并发建连、活动任务或顺序写线程）：
                                // 急停直接走底层实时裸通道写 `0x18` 并等待复位横幅，不永久锁存顺序写端，
                                // 使旁观 USB 串口按急停后仍能刷新实时状态并保留已打开串口（无需重新开关串口触发 DTR）。
                                struct ExclusivePersistentRealtimeTransport(
                                    std::sync::Arc<dyn laser_device::DeviceTransport>,
                                );
                                impl laser_device::DeviceTransport for ExclusivePersistentRealtimeTransport {
                                    fn write_line(&self, line: &str) -> Result<(), String> {
                                        self.0.write_line(line)
                                    }
                                    fn write_realtime(
                                        &self,
                                        command: laser_device::RealtimeCommand,
                                    ) -> Result<(), String> {
                                        self.0.write_realtime(command)
                                    }
                                    fn send_latched_emergency_stop(&self) -> Result<(), String> {
                                        self.0.write_realtime(
                                            laser_device::RealtimeCommand::EmergencyStop,
                                        )
                                    }
                                    fn read_line(&self) -> Result<Option<String>, String> {
                                        self.0.read_line()
                                    }
                                    fn read_line_timeout(
                                        &self,
                                        timeout: std::time::Duration,
                                    ) -> Result<Option<String>, String>
                                    {
                                        self.0.read_line_timeout(timeout)
                                    }
                                    fn raw_abort_handle(
                                        &self,
                                    ) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>>
                                    {
                                        self.0.raw_abort_handle()
                                    }
                                    fn default_rx_buffer_size(&self) -> usize {
                                        self.0.default_rx_buffer_size()
                                    }
                                    fn dry_run_policy(&self) -> Option<laser_device::DryRunPolicy> {
                                        self.0.dry_run_policy()
                                    }
                                    fn is_dry_run_latched(&self) -> bool {
                                        self.0.is_dry_run_latched()
                                    }
                                    fn is_shared_realtime_only(&self) -> bool {
                                        self.0.is_shared_realtime_only()
                                    }
                                    fn is_estop_latched(&self) -> bool {
                                        self.0.is_estop_latched()
                                    }
                                    fn is_peer_closed(&self) -> bool {
                                        self.0.is_peer_closed()
                                    }
                                }

                                let existing = session.raw_transport;
                                let guard = crate::jobs::register_short_io_target(
                                    &short_io_for_opener,
                                    &target_desc,
                                    existing.clone(),
                                );
                                *short_io_guard_for_opener
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(guard);
                                *exclusive_bystander_for_opener
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                    Some((spec.clone(), existing.clone()));
                                return Some(
                                    Box::new(ExclusivePersistentRealtimeTransport(existing))
                                        as Box<dyn laser_device::DeviceTransport>,
                                );
                            }
                        }
                        None
                    };

                    if let Some(borrowed) = try_borrow_existing(false) {
                        return Ok(borrowed);
                    }
                    let mut try_open_guard = match mutex.try_lock() {
                        Ok(guard) => Some(guard),
                        Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                            Some(poisoned.into_inner())
                        }
                        Err(std::sync::TryLockError::WouldBlock) => None,
                    };
                    if let Some(borrowed) = try_borrow_existing(try_open_guard.is_some()) {
                        return Ok(borrowed);
                    }
                    if try_open_guard.is_none()
                        && matches!(spec, laser_device::ConnectionSpec::Serial { .. })
                    {
                        let poll_budget = timeout
                            .min(laser_device::DEFAULT_TCP_CONNECT_TIMEOUT)
                            .max(std::time::Duration::from_millis(50));
                        let deadline = std::time::Instant::now() + poll_budget;
                        loop {
                            if let Some(borrowed) = try_borrow_existing(false) {
                                return Ok(borrowed);
                            }
                            match mutex.try_lock() {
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
                                    "等待串口 {target_desc} 在途建连释放或登记句柄超时，急停 0x18 未发出，请立刻按物理急停"
                                ));
                            }
                            std::thread::sleep(std::time::Duration::from_millis(5));
                        }
                        if let Some(borrowed) = try_borrow_existing(try_open_guard.is_some()) {
                            return Ok(borrowed);
                        }
                    }
                    let was_fallback = try_open_guard.is_none();
                    let opened: Box<dyn laser_device::DeviceTransport> = Box::new(
                        laser_device::DryRunTransport::wrap(
                            (factory)(spec)?,
                            dry_run_for_opener.clone(),
                        )
                        .with_block_handler(dry_run_block_handler.clone()),
                    );
                    if cancel_for_opener.is_cancelled() {
                        return Err("建连期间收到取消/急停，已拒绝继续操作".to_owned());
                    }
                    let transport_arc: std::sync::Arc<dyn laser_device::DeviceTransport> =
                        std::sync::Arc::from(opened);
                    if let Some(guard) = crate::jobs::register_short_io_target_if_vacant(
                        &short_io_for_opener,
                        &target_desc,
                        transport_arc.clone(),
                    ) {
                        *short_io_guard_for_opener
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(guard);
                    }
                    drop(try_open_guard);
                    if was_fallback {
                        return Ok(Box::new(crate::jobs::FallbackEstopTransport {
                            inner: transport_arc,
                            active_jobs: active_for_opener.clone(),
                            launching_workflows: launching_for_opener.clone(),
                            target: target_desc,
                        })
                            as Box<dyn laser_device::DeviceTransport>);
                    }
                    return Ok(Box::new(transport_arc) as Box<dyn laser_device::DeviceTransport>);
                }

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
            allow_recycle: !alters_alarm,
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
        if alters_alarm {
            let exclusive_taken = exclusive_bystander_session_slot
                .lock()
                .ok()
                .and_then(|mut g| g.take());
            if let Some((bystander_spec, bystander_raw)) = exclusive_taken {
                let target_key = crate::machine_profiles::connection_target_key(&bystander_spec);
                let saw_eof = result.detail.as_deref().is_some_and(|d| d.contains("=eof"));
                if result.success && channel_clean && !saw_eof && !bystander_raw.is_estop_latched()
                {
                    match laser_device::query_realtime_status_once(
                        bystander_raw.as_ref(),
                        std::time::Duration::from_millis(160),
                    ) {
                        laser_device::RealtimePollOutcome::Report(report)
                            if !bystander_raw.is_estop_latched() =>
                        {
                            self.update_live_machine_status(
                                &target_key,
                                bystander_spec.mode(),
                                report,
                                self.is_target_deferred_handshake(&target_key),
                            );
                            *recyclable_raw_slot
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                Some((bystander_spec, bystander_raw));
                            cleanup.allow_recycle = true;
                        }
                        laser_device::RealtimePollOutcome::Timeout
                            if !bystander_raw.is_estop_latched() =>
                        {
                            self.clear_live_machine_status_for_target(&target_key);
                            *recyclable_raw_slot
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                Some((bystander_spec, bystander_raw));
                            cleanup.allow_recycle = true;
                        }
                        _ => {
                            self.clear_live_machine_status_for_target(&target_key);
                        }
                    }
                } else {
                    self.clear_live_machine_status_for_target(&target_key);
                }
            } else if let Some(ref used_spec) = entry_resolved_spec {
                let target_key = crate::machine_profiles::connection_target_key(used_spec);
                self.clear_live_machine_status_for_target(&target_key);
            }
        } else if action == "status"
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

    /// 走边框途中的暂停 / 继续 / 停止（2026-11-18 用户决定，技术书 r52）。只作用于正在走的边框
    /// （活动作业 `framing-…`；不带 `job_id` 时取唯一的活动作业），正式加工不支持：
    /// - `pause`：进给保持 `!`，激光头原地停住（走边框本来就不出光），不需要确认；
    /// - `resume`：恢复 `~`，机器会再动，必须 `confirmed=true`（严格模式下路由层已按 R3 授权）；
    /// - `stop_framing`：取消这次走边框并立即进给保持，作业线程等停稳后再发 0x18（比直接急停不易丢步），
    ///   激光头停在半路、不回起点，与急停一样转为待确认停止。
    pub(crate) fn control_framing(
        &self,
        action: &str,
        args: &laser_contracts::LaserSafeActionArgs,
        job_id: Option<&str>,
        require_dry_run: bool,
    ) -> laser_contracts::ToolCallResult {
        use std::sync::atomic::Ordering;
        let confirmed = args.confirmed == Some(true);
        let job = {
            let Ok(jobs) = self.active_jobs.lock() else {
                return laser_contracts::ToolCallResult::err("无法读取设备任务，请使用实体急停");
            };
            match job_id {
                Some(id) => jobs.values().find(|job| job.workflow_id == id).cloned(),
                None if jobs.len() > 1 => {
                    return laser_contracts::ToolCallResult::err(
                        "存在多个设备任务，请指定 job_id；紧急情况请使用急停",
                    );
                }
                None => jobs.values().next().cloned(),
            }
        };
        let Some(job) = job else {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "现在没有正在走的边框",
                "no_active_framing",
            );
        };
        if !job.workflow_id.starts_with("framing-") {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "暂停、继续、停止走边框只用于走边框；正式加工要停下请用急停，或取消（记断点）",
                "framing_control_not_supported",
            );
        }
        // 显式连接目标（含审批保存的目标）必须就是这次走边框的设备，不能把 `~` 发给别的机器
        if let Some(target) = explicit_safe_action_target(args)
            && !laser_device::targets_match_canonical(&target, &job.target)
        {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "指定的设备不是正在走边框的那台，没有发送",
                "framing_target_mismatch",
            );
        }
        if action != "stop_framing" && job.progress.preflighting.load(Ordering::Acquire) {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "走边框正在预检，暂不能暂停或继续",
                "framing_not_started",
            );
        }
        // 已在停止收尾的走边框不能再暂停或继续（减速停稳期间写 `~` 会让电机重新加速）
        if job.cancel.is_cancelled() && action != "stop_framing" {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "走边框正在停止，不能再暂停或继续",
                "no_active_framing",
            );
        }
        if args.dry_run == Some(true) {
            return laser_contracts::ToolCallResult::ok(format!(
                "仅预览：{action}（{}）；未向设备发送",
                job.workflow_id
            ));
        }
        match action {
            "pause" => match job
                .transport
                .write_realtime(laser_device::RealtimeCommand::FeedHold)
            {
                Ok(()) => {
                    job.progress.paused.store(true, Ordering::Release);
                    laser_contracts::ToolCallResult::ok(
                        "走边框已暂停，激光头停在原地（不出光）。要继续先问用户“确认继续走边框吗”；不走了用 stop_framing",
                    )
                }
                Err(error) => laser_contracts::ToolCallResult::err(format!(
                    "暂停没有发出去：{error}；要停下请用急停"
                )),
            },
            "resume" => {
                if !confirmed {
                    return laser_contracts::ToolCallResult::with_detail(
                        false,
                        "继续走边框会让机器运动：先问用户“确认继续走边框吗”，同意后再带 confirmed=true",
                        "confirmation_required",
                    );
                }
                if self.estopped_since_request(&job.target) {
                    return estop_pressed_result();
                }
                let bench_state = crate::process_trace::current_bench_state();
                if let Err(rejection) = crate::access::verify_bench_transport_latched(
                    bench_state,
                    &self.bench_runs,
                    &job,
                    action,
                    true,
                ) {
                    return rejection.into_tool_result();
                }
                if (require_dry_run || self.is_dry_run_active()) && !framing_runs_dark(&job) {
                    return laser_contracts::ToolCallResult::with_detail(
                        false,
                        FRAMING_RESUME_NOT_DARK_MSG,
                        FRAMING_RESUME_NOT_DARK_CODE,
                    );
                }
                match job
                    .transport
                    .write_realtime(laser_device::RealtimeCommand::Resume)
                {
                    Ok(()) => {
                        job.progress.paused.store(false, Ordering::Release);
                        laser_contracts::ToolCallResult::ok("走边框继续，走完回到起点（不出光）")
                    }
                    Err(error) => {
                        laser_contracts::ToolCallResult::err(format!("继续没有发出去：{error}"))
                    }
                }
            }
            _ => {
                // 先取消再进给保持：作业线程据取消令牌收尾（等停稳后 0x18），`!` 让机器立即开始减速
                job.cancel.cancel();
                job.progress.paused.store(false, Ordering::Release);
                if let Err(error) = job
                    .transport
                    .write_realtime(laser_device::RealtimeCommand::FeedHold)
                {
                    return laser_contracts::ToolCallResult::err(format!(
                        "停止走边框的减速指令没发出去（{error}），请立即用急停或机器上的急停按钮"
                    ));
                }
                laser_contracts::ToolCallResult::ok(
                    "已停止走边框：激光头先减速停稳再复位，停在半路、不回起点。开始加工前请把激光头挪回起点，或重新走一遍边框",
                )
            }
        }
    }

    /// AI 在走边框途中对 workflow 调 cancel 时，应当停下的走边框作业（见 `/api/workflow` 路由）：
    /// 唯一的活动作业是还没在停止的走边框，且这份 workflow 存在、在等待发送、不在启动或发送中。
    pub(crate) fn framing_to_stop_for_cancel(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<String> {
        let requested = object
            .get("workflow_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty())?;
        let framing_id = {
            let jobs = self.active_jobs.lock().ok()?;
            if jobs.len() != 1 {
                return None;
            }
            let job = jobs.values().next()?;
            if !job.workflow_id.starts_with("framing-") || job.cancel.is_cancelled() {
                return None;
            }
            job.workflow_id.clone()
        };
        let launching = self
            .launching_workflows
            .lock()
            .map(|state| state.active.contains_key(requested))
            .unwrap_or(true);
        if launching {
            return None;
        }
        let stored = self
            .with_effective_store(|store| store.get(laser_runtime::RecordKind::Workflow, requested))
            .ok()
            .flatten()?;
        let status = stored
            .status
            .as_deref()
            .or_else(|| stored.payload.get("status").and_then(|v| v.as_str()));
        crate::workflow::workflow_send_blocked_reason(status)
            .is_none()
            .then_some(framing_id)
    }

    /// `/api/safe-action resume` 在授权之前的绑定：必须 `confirmed=true`；找到正在走（未在停止）的走边框作业，
    /// 把它的 `job_id` 写进请求；请求没带连接时补上这次作业的连接，严格模式审批目标因此就是那台设备。
    pub(crate) fn bind_framing_resume(
        &self,
        object: &mut serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), Vec<u8>> {
        let refuse = |message: &str, code: &str| {
            http_json(
                400,
                failure(message, Some(serde_json::json!({"error_code": code}))),
            )
        };
        if object.get("confirmed").and_then(|v| v.as_bool()) != Some(true) {
            return Err(refuse(
                "继续走边框会让机器运动：先问用户“确认继续走边框吗”，同意后再带 confirmed=true",
                "confirmation_required",
            ));
        }
        let requested = object
            .get("job_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        let job = {
            let Ok(jobs) = self.active_jobs.lock() else {
                return Err(refuse("无法读取设备任务", "no_active_framing"));
            };
            match requested.as_deref() {
                Some(id) => jobs.values().find(|job| job.workflow_id == id).cloned(),
                None if jobs.len() > 1 => {
                    return Err(refuse(
                        "存在多个设备任务，请指定 job_id",
                        "no_active_framing",
                    ));
                }
                None => jobs.values().next().cloned(),
            }
        };
        let Some(job) = job.filter(|job| {
            job.workflow_id.starts_with("framing-")
                && !job.cancel.is_cancelled()
                && !job
                    .progress
                    .preflighting
                    .load(std::sync::atomic::Ordering::Acquire)
        }) else {
            return Err(refuse("现在没有可以继续的走边框", "no_active_framing"));
        };
        // 注定不能继续的不建审批；执行处会再核对一次
        let require_dry_run = object.get("require_dry_run").and_then(|v| v.as_bool()) == Some(true);
        if (require_dry_run || self.is_dry_run_active()) && !framing_runs_dark(&job) {
            return Err(refuse(
                FRAMING_RESUME_NOT_DARK_MSG,
                FRAMING_RESUME_NOT_DARK_CODE,
            ));
        }
        object.insert("job_id".into(), serde_json::json!(job.workflow_id));
        let has_target = ["port", "serial_port", "network_host", "host"]
            .iter()
            .any(|key| {
                object
                    .get(*key)
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| !v.trim().is_empty())
            });
        if !has_target {
            match &job.spec {
                Some(laser_device::ConnectionSpec::Tcp { host, port }) => {
                    object.insert("connection_mode".into(), serde_json::json!("network"));
                    object.insert("network_host".into(), serde_json::json!(host));
                    object.insert("network_telnet_port".into(), serde_json::json!(port));
                }
                Some(laser_device::ConnectionSpec::Serial { port, baud_rate }) => {
                    object.insert("connection_mode".into(), serde_json::json!("serial"));
                    object.insert("port".into(), serde_json::json!(port));
                    object.insert("baudrate".into(), serde_json::json!(baud_rate));
                }
                None => {}
            }
        }
        Ok(())
    }

    /// 严格模式下 R3 倍率提高动作在创建审批前的绑定（2026-11-27，技术书 r73）：
    /// 必须命中正在运行的任务才创建审批，写入 `override_job_id` 与该任务的连接参数；
    /// 审批被桌面批准重放时，仍由 `handle_safe_action_with_override_job` 按执行当刻状态重新校验。
    pub(crate) fn bind_live_override_for_approval(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        object: &mut serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), Vec<u8>> {
        let refuse = |message: String, code: &str| {
            http_json(
                400,
                failure(message, Some(serde_json::json!({"error_code": code}))),
            )
        };
        let host_opt = args
            .host
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                object
                    .get("network_host")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            });
        let port_opt = args
            .port
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                object
                    .get("serial_port")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            });
        let telnet_port = args.telnet_port.or_else(|| {
            object
                .get("network_telnet_port")
                .and_then(|v| v.as_i64())
                .and_then(|n| i32::try_from(n).ok())
        });
        let baudrate = args.baudrate.or_else(|| {
            object
                .get("baud")
                .and_then(|v| v.as_i64())
                .and_then(|n| i32::try_from(n).ok())
        });
        let mode_hint = args
            .connection_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let active_mode_field_present = match mode_hint.as_deref() {
            Some("network") => host_opt.is_some(),
            Some("serial") => port_opt.is_some(),
            _ => host_opt.is_some() || port_opt.is_some(),
        };
        let explicit_spec = if active_mode_field_present {
            match laser_tools::resolve_connection_spec(
                port_opt,
                host_opt,
                baudrate,
                telnet_port,
                args.connection_mode.as_deref(),
            ) {
                Ok(spec) => Some(spec),
                Err(error) => return Err(refuse(error, "invalid_override_target")),
            }
        } else {
            None
        };
        let running_jobs: Vec<std::sync::Arc<ActiveJob>> = {
            let Ok(jobs) = self.active_jobs.lock() else {
                return Err(refuse(
                    "无法读取正在运行的设备任务，倍率未发送".to_owned(),
                    "no_active_job",
                ));
            };
            jobs.values()
                .filter(|j| !j.cancel.is_cancelled())
                .cloned()
                .collect()
        };
        if running_jobs.is_empty() {
            return Err(refuse(
                "当前没有正在运行的加工任务，倍率调节仅在加工运行中可用（未向设备发送）".to_owned(),
                "no_active_job",
            ));
        }
        let selected = if let Some(spec) = explicit_spec.as_ref() {
            let Some(job) = running_jobs
                .into_iter()
                .find(|j| spec.matches_target(&j.target))
            else {
                return Err(refuse(
                    format!(
                        "指定的设备（{}）没有正在运行的加工任务，倍率未发送，请检查目标设备",
                        spec.describe()
                    ),
                    "override_target_mismatch",
                ));
            };
            job
        } else if running_jobs.len() > 1 {
            return Err(refuse(
                "存在多个正在运行的设备任务，请指定要调节倍率的设备目标".to_owned(),
                "override_target_ambiguous",
            ));
        } else {
            running_jobs
                .into_iter()
                .next()
                .expect("non-empty running_jobs")
        };
        object.insert(
            "override_job_id".into(),
            serde_json::json!(selected.workflow_id),
        );
        let has_target = ["port", "serial_port", "network_host", "host"]
            .iter()
            .any(|key| {
                object
                    .get(*key)
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| !v.trim().is_empty())
            });
        if !has_target {
            match &selected.spec {
                Some(laser_device::ConnectionSpec::Tcp { host, port }) => {
                    object.insert("connection_mode".into(), serde_json::json!("network"));
                    object.insert("host".into(), serde_json::json!(host));
                    object.insert("telnet_port".into(), serde_json::json!(port));
                }
                Some(laser_device::ConnectionSpec::Serial { port, baud_rate }) => {
                    object.insert("connection_mode".into(), serde_json::json!("serial"));
                    object.insert("port".into(), serde_json::json!(port));
                    object.insert("baudrate".into(), serde_json::json!(baud_rate));
                }
                None => {}
            }
        }
        Ok(())
    }

    /// `/api/device/framing` 的完整处理（参数校验 → 严格模式授权 → 执行 → 诊断事件 → 结束授权），
    /// 工作台按钮与语音“按预览走边框”（`/api/workflow` action=frame）共用。
    pub(crate) fn framing_with_authority(
        &self,
        mut object: serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
        short_job_watch: Option<&std::sync::Arc<crate::jobs::ShortJobWatch>>,
    ) -> Vec<u8> {
        if self.is_shutdown_requested() {
            return http_json(
                503,
                failure(
                    "服务正在关闭，已拒绝走边框操作",
                    Some(serde_json::json!({"error_code":"host_shutting_down"})),
                ),
            );
        }
        // 先校验整数参数，审批摘要与实际下发使用同一份已校验的值（2026-11-05）。
        if let Err(error) = framing_feed_and_power(&object) {
            return framing_params_invalid(error);
        }
        // 橡皮筋轮廓同样先校验，非法时不创建审批（与 run_framing 用同一套默认范围）
        let number =
            |key: &str, default: f64| object.get(key).and_then(|v| v.as_f64()).unwrap_or(default);
        let bounds = (
            number("min_x", 0.0),
            number("min_y", 0.0),
            number("max_x", 100.0),
            number("max_y", 100.0),
        );
        if let Err(error) = crate::safe_action::framing_outline(&object, bounds) {
            return framing_params_invalid(error);
        }
        if let Some((status, body)) = self.reject_disconnected_non_workbench(&object, ctx) {
            return http_json(status, body);
        }
        // 严格模式检查点（技术书 §6.2）：走边框真实驱动机器
        let framing_facts = approval::framing_digest_facts(&object);
        let framing_summary = framing_approval_summary(&framing_facts);
        let framing_authority = match self.require_r3_authority(
            ctx,
            approval::R3Action {
                kind: laser_contracts::ApprovalKind::Framing,
                target_record: "framing",
                facts: framing_facts,
                request: &object,
                summary: framing_summary,
            },
        ) {
            Ok(authority) => authority,
            Err((status, body)) => return http_json(status, body),
        };
        if let approval::R3Authority::Approval(record) = &framing_authority {
            match record.connection.as_ref() {
                Some(connection) => object = approval::object_with_connection(&object, connection),
                None => {
                    let (status, body) =
                        approval::error_response(&approval::ApprovalError::Mismatch);
                    self.finish_r3_authority(
                        &framing_authority,
                        &Err((status, body.clone())),
                        None,
                    );
                    return http_json(status, body);
                }
            }
        }
        let response = self.run_framing(&object, ctx, short_job_watch);
        let outcome: Result<serde_json::Value, (u16, serde_json::Value)> =
            if response.starts_with(b"HTTP/1.1 200") {
                Ok(serde_json::Value::Null)
            } else {
                Err((400, failure("走边框未完成", None)))
            };
        if !response.starts_with(b"HTTP/1.1 200") {
            let body = http_response_json(&response);
            let message = body["result"].as_str().unwrap_or("走边框未完成").to_owned();
            self.emit_event(LaserEvent {
                level: LaserEventLevel::Error,
                text: format!("走边框没有完成：{message}"),
                hint: Some(
                    laser_failure_hint(&message)
                        .unwrap_or("到设备旁确认机器状态，排除原因后再走边框")
                        .to_owned(),
                ),
                detail: Some(body.to_string()),
            });
        }
        self.finish_r3_authority(&framing_authority, &outcome, None);
        response
    }

    /// 语音 / 小智按预览走边框（2026-11-18 用户决定，技术书 r51）：`/api/workflow` action=frame。
    /// 范围只取这份预览记录的 `artifacts.frame_mm`，与预览窗“先走边框”同一参照（以激光头当前位置为原点、
    /// 走完回到起点）；功率固定 0 只空走不出光、速度 2000 mm/min。请求里的坐标 / 轮廓 / 速度一概不用，
    /// 带了非 0 功率直接拒绝。先过与 confirm_send 相同的状态与刀路 SHA-256 门禁，保证走的就是之后要刻的那份；
    /// 必须 `confirmed=true`；严格模式审批、语音授权、设备占用与急停沿用 `/api/device/framing`。
    /// 走完不改 workflow 状态：挪好材料后可再走一次，或在用户确认开始后 confirm_send。
    pub(crate) fn workflow_frame(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
        short_job_watch: Option<&std::sync::Arc<crate::jobs::ShortJobWatch>>,
    ) -> Vec<u8> {
        let Some(workflow_id) = object
            .get("workflow_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
        else {
            return http_json(400, failure("workflow_id 不能为空", None));
        };
        if object.get("confirmed").and_then(|v| v.as_bool()) != Some(true) {
            return http_json(
                400,
                failure(
                    "走边框会让机器运动：先向用户说明并得到明确确认，再带 confirmed=true",
                    Some(serde_json::json!({"error_code": "confirmation_required"})),
                ),
            );
        }
        if object
            .get("power")
            .filter(|power| !power.is_null())
            .is_some_and(|power| power.as_f64() != Some(0.0))
        {
            return http_json(
                400,
                failure(
                    "按预览走边框只空走、不出光；需要弱光指示请在电脑工作台操作",
                    Some(serde_json::json!({"error_code": "framing_light_not_allowed"})),
                ),
            );
        }
        if let Err((status, body)) = self.ensure_gcode_materialized(&workflow_id) {
            return http_json(status, body);
        }
        let stored = match self.with_effective_store(|store| {
            store.get(laser_runtime::RecordKind::Workflow, &workflow_id)
        }) {
            Ok(Some(stored)) => stored,
            Ok(None) => {
                return http_json(
                    404,
                    failure(
                        "找不到这份预览，请先生成预览",
                        Some(serde_json::json!({"error_code": "workflow_not_found"})),
                    ),
                );
            }
            Err(_) => return http_json(500, failure("读取 workflow 失败", None)),
        };
        let status = stored
            .status
            .as_deref()
            .or_else(|| stored.payload.get("status").and_then(|v| v.as_str()));
        if let Some(reason) = crate::workflow::workflow_send_blocked_reason(status) {
            return http_json(
                400,
                failure(
                    reason,
                    Some(serde_json::json!({"error_code": "workflow_not_sendable"})),
                ),
            );
        }
        // 与 confirm_send / resume 相同的材料安全复核（PVC 等直接拒绝）
        if let Err(error) = crate::materials::validate_material_safety_in_payload(&stored.payload) {
            return http_json(
                400,
                failure(
                    error,
                    Some(serde_json::json!({"error_code": "material_safety_blocked"})),
                ),
            );
        }
        let gate = crate::workflow::build_send_preflight(&stored.payload, &self.send_gcode_roots())
            .and_then(|(preflight, _, _)| {
                laser_device::authorize_send(&preflight).map_err(|error| error.to_string())
            });
        if let Err(error) = gate {
            return http_json(
                400,
                failure(
                    format!("走边框安全门禁未通过: {error}"),
                    Some(serde_json::json!({"error_code": "send_gate_rejected"})),
                ),
            );
        }
        let frame = &stored.payload["artifacts"]["frame_mm"];
        let value = |key: &str| {
            frame
                .get(key)
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite())
        };
        let (Some(min_x), Some(max_x), Some(min_y), Some(max_y)) = (
            value("min_x"),
            value("max_x"),
            value("min_y"),
            value("max_y"),
        ) else {
            return http_json(
                400,
                failure(
                    "这份预览没有记录加工范围（例如导入的 G-code 起点由文件决定），不能按预览走边框",
                    Some(serde_json::json!({"error_code": "framing_not_available"})),
                ),
            );
        };
        if max_x <= min_x || max_y <= min_y {
            return http_json(
                400,
                failure(
                    "这份预览的加工范围为空，不能走边框",
                    Some(serde_json::json!({"error_code": "framing_not_available"})),
                ),
            );
        }
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        let (r_min_x, r_max_x, r_min_y, r_max_y) =
            (round(min_x), round(max_x), round(min_y), round(max_y));
        let mut framing = object.clone();
        for key in ["action", "workflow_id", "outline", "feed_rate", "power"] {
            framing.remove(key);
        }
        framing.insert("relative_to_head".into(), serde_json::Value::Bool(true));
        framing.insert("min_x".into(), serde_json::json!(r_min_x));
        framing.insert("max_x".into(), serde_json::json!(r_max_x));
        framing.insert("min_y".into(), serde_json::json!(r_min_y));
        framing.insert("max_y".into(), serde_json::json!(r_max_y));
        framing.insert("feed_rate".into(), serde_json::json!(2000));
        framing.insert("power".into(), serde_json::json!(0));
        // r78：沿用后端全局走边框形状设置；若选了 `hull` 且该预览冻结了有效外轮廓 `frame_hull_mm`，
        // 仅由服务端填入 `outline`（绝不信任调用方传入的 outline），并随 framing_digest_facts 进入审批摘要。
        // 双向扫描偏移（±2 mm 以内，半偏移 ≤1 mm）可让实际出光凸包略超出笔画外框 frame_mm，
        // 仅在冻结凸包落在 frame_mm 外扩 2.1 mm 以内时按凸包包络同步收齐 min_*/max_*，保证审批摘要与实际轮廓一致。
        let mut used_hull = false;
        if self.framing_shape() == crate::machine_profiles::FramingShape::Hull
            && let Some(hull) = stored
                .payload
                .get("artifacts")
                .and_then(|a| a.get("frame_hull_mm"))
                .filter(|v| v.is_array())
        {
            const HULL_SCAN_OFFSET_SLACK_MM: f64 = 2.1;
            let expanded_bounds = hull.as_array().and_then(|items| {
                let mut h_min_x = r_min_x;
                let mut h_max_x = r_max_x;
                let mut h_min_y = r_min_y;
                let mut h_max_y = r_max_y;
                for item in items {
                    let pair = item.as_array().filter(|p| p.len() == 2)?;
                    let (x, y) = (pair[0].as_f64()?, pair[1].as_f64()?);
                    if !x.is_finite()
                        || !y.is_finite()
                        || x < r_min_x - HULL_SCAN_OFFSET_SLACK_MM
                        || x > r_max_x + HULL_SCAN_OFFSET_SLACK_MM
                        || y < r_min_y - HULL_SCAN_OFFSET_SLACK_MM
                        || y > r_max_y + HULL_SCAN_OFFSET_SLACK_MM
                    {
                        return None;
                    }
                    h_min_x = h_min_x.min(round(x));
                    h_max_x = h_max_x.max(round(x));
                    h_min_y = h_min_y.min(round(y));
                    h_max_y = h_max_y.max(round(y));
                }
                Some((h_min_x, h_min_y, h_max_x, h_max_y))
            });
            if let Some((e_min_x, e_min_y, e_max_x, e_max_y)) = expanded_bounds {
                framing.insert("outline".into(), hull.clone());
                if framing_outline(&framing, (e_min_x, e_min_y, e_max_x, e_max_y))
                    .ok()
                    .flatten()
                    .is_some()
                {
                    framing.insert("min_x".into(), serde_json::json!(e_min_x));
                    framing.insert("max_x".into(), serde_json::json!(e_max_x));
                    framing.insert("min_y".into(), serde_json::json!(e_min_y));
                    framing.insert("max_y".into(), serde_json::json!(e_max_y));
                    used_hull = true;
                } else {
                    framing.remove("outline");
                }
            }
        }
        let response = self.framing_with_authority(framing, ctx, short_job_watch);
        if !response.starts_with(b"HTTP/1.1 200") {
            return response;
        }
        let mut body = http_response_json(&response);
        body["result"]["workflow_id"] = serde_json::Value::String(workflow_id);
        body["result"]["framing_shape"] =
            serde_json::Value::String(if used_hull { "hull" } else { "box" }.into());
        body["result"]["next_actions"] = serde_json::json!(["frame", "confirm_send", "cancel"]);
        body["result"]["hint"] = serde_json::Value::String(if used_hull {
            "边框已按图形外轮廓空走一圈（未出光），激光头已回到起点。请用户核对材料位置；挪好后可再走一次，用户明确说确认开始后再 confirm_send".into()
        } else {
            "边框已空走一圈（未出光），激光头已回到起点。请用户核对材料位置；挪好后可再走一次，用户明确说确认开始后再 confirm_send".into()
        });
        http_json(200, body)
    }

    /// 走边框：真实驱动机器沿外接矩形运动，按发送链路对待（2026-10-14）。
    /// 与完整发送相同的设备占用检查、握手与 Idle 预检；运行期间登记为活动作业（`framing-…`），
    /// 顶栏 / 页面急停与取消都能找到它。默认不出光（`power` 缺省 0），弱光指示需显式传 `power`。
    pub(crate) fn run_framing(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
        short_job_watch: Option<&std::sync::Arc<crate::jobs::ShortJobWatch>>,
    ) -> Vec<u8> {
        if object.get("air").and_then(|v| v.as_bool()) == Some(true)
            || object.get("air_assist").and_then(|v| v.as_bool()) == Some(true)
        {
            return http_json(
                400,
                failure(
                    "走边框严禁开启气泵",
                    Some(serde_json::json!({"error_code": "framing_air_forbidden"})),
                ),
            );
        }
        let permit = match self.voice_permit(ctx) {
            Ok(permit) => permit,
            Err((status, body)) => return http_json(status, body),
        };
        let min_x = object.get("min_x").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let min_y = object.get("min_y").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let max_x = object
            .get("max_x")
            .and_then(|v| v.as_f64())
            .unwrap_or(100.0);
        let max_y = object
            .get("max_y")
            .and_then(|v| v.as_f64())
            .unwrap_or(100.0);
        let (feed_rate, power) = match framing_feed_and_power(object) {
            Ok(values) => values,
            Err(error) => return framing_params_invalid(error),
        };

        // 2026-11-16 橡皮筋走边框（对齐 LightBurn）：带 `outline` 时沿多边形走，否则走外接矩形
        let outline = match framing_outline(object, (min_x, min_y, max_x, max_y)) {
            Ok(outline) => outline,
            Err(error) => return framing_params_invalid(error),
        };
        let generated = match &outline {
            Some(points) => {
                laser_core::gcode::generate_outline_framing_gcode(points, feed_rate, power)
            }
            None => laser_core::gcode::generate_framing_gcode(
                min_x, min_y, max_x, max_y, feed_rate, power,
            ),
        };
        let framing_gcode = match generated {
            Ok(g) => g,
            Err(e) => return http_json(400, failure(format!("生成走边框 G-code 失败: {e}"), None)),
        };
        // relative_to_head（2026-11-06，AI 预览窗“先走边框”）：以激光头当前位置为 (0,0)，范围取预览返回的
        // frame_mm（可为负），与即将开刻的任务同一参照；生成器结尾的 G0 X0 Y0 即回到起点
        let framing_gcode =
            if object.get("relative_to_head").and_then(|v| v.as_bool()) == Some(true) {
                format!("G21\nG92 X0 Y0 Z0\n{framing_gcode}")
            } else {
                framing_gcode
            };
        let lines: Vec<String> = match laser_device::prepare_gcode_lines(&framing_gcode) {
            Ok(p) => p.lines,
            Err(e) => return http_json(400, failure(format!("走边框 G-code 校验失败: {e}"), None)),
        };
        let job = ShortDeviceJob {
            label: "走边框",
            id_prefix: "framing-",
            failed_code: "framing_failed",
            cancelled_code: "framing_cancelled",
            travel_check: Some(&framing_gcode),
            zero_power: power == 0,
            send_elapsed: None,
        };
        let mark_connected = self.is_manual_workbench_caller(ctx)
            || matches!(ctx, laser_contracts::CallerContext::Approval { .. });
        let outcome = match self.run_short_device_job(
            object,
            permit,
            lines,
            &job,
            short_job_watch,
            mark_connected,
        ) {
            Ok(outcome) => outcome,
            Err(response) => return response,
        };
        let bounds =
            serde_json::json!({ "min_x": min_x, "min_y": min_y, "max_x": max_x, "max_y": max_y });
        let dry_run = outcome.dry_run;
        let effective_laser_on = !dry_run && power > 0;
        let mut body = serde_json::json!({
            "message": if dry_run && power > 0 {
                "走边框完成（空跑模式已拦截出光）"
            } else if dry_run {
                "走边框完成（空跑模式）"
            } else {
                "走边框完成"
            },
            "job_id": outcome.job_id,
            "laser_on": effective_laser_on,
            "bounds": bounds,
        });
        if dry_run {
            body["dry_run"] = serde_json::json!(true);
        }
        http_json(200, success(body))
    }

    /// 低功率点射（2026-11-16，对齐 LightBurn “Fire”）：没有红光指示的机器在两点对位时，
    /// 以极低功率原地打一个点看清激光头位置。只给工作台 / 画板界面的人手动用：
    /// 语音、小智 MCP、网关与审批重放一律 403；启用了桌面会话时不带会话的本机回环进程 403；
    /// 严格模式下只有桌面会话可用（点射不进审批队列）。
    /// 功率 S1..=10（0~1000 标尺，下发时按 `$30` 换算）、时长 10..=200 ms，越界拒绝不截断；
    /// 必须 `confirmed=true`。走与走边框相同的设备占用、握手、Idle 预检与活动作业登记（`pointer-…`），
    /// 关光行 `M5 S0` 与开光行一起进入控制器缓冲区；失败或取消时补发实时 0x18。
    pub(crate) fn run_pointer_fire(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        if object.get("air").and_then(|v| v.as_bool()) == Some(true)
            || object.get("air_assist").and_then(|v| v.as_bool()) == Some(true)
        {
            return http_json(
                400,
                failure(
                    "点射严禁开启气泵",
                    Some(serde_json::json!({"error_code": "framing_air_forbidden"})),
                ),
            );
        }
        if !matches!(
            ctx,
            laser_contracts::CallerContext::Desktop | laser_contracts::CallerContext::Loopback
        ) && !matches!(
            ctx,
            laser_contracts::CallerContext::Lan { pairing_id } if !pairing_id.is_empty()
        ) {
            return http_json(
                403,
                failure(
                    "点射只能在工作台或画板界面由人手动操作，语音与 AI 工具不能出光",
                    Some(serde_json::json!({"error_code": "pointer_fire_not_allowed"})),
                ),
            );
        }
        // 桌面版里工作台 / 画板总以桌面会话来访：不带会话的本机进程不能出光（与确认停机、设置一致）
        if self.desktop_session.get().is_some()
            && matches!(ctx, laser_contracts::CallerContext::Loopback)
        {
            return http_json(
                403,
                failure(
                    "点射只能在 MOSS 桌面端的工作台或画板里操作",
                    Some(serde_json::json!({"error_code": "desktop_session_required"})),
                ),
            );
        }
        let (power, duration_ms) = match pointer_fire_params(object) {
            Ok(values) => values,
            Err(error) => {
                return http_json(
                    400,
                    failure(
                        format!("点射参数无效：{error}"),
                        Some(serde_json::json!({"error_code": "pointer_fire_params_invalid"})),
                    ),
                );
            }
        };
        if object.get("confirmed").and_then(|v| v.as_bool()) != Some(true) {
            return http_json(
                400,
                failure(
                    "点射会出光，请先确认（confirmed=true）",
                    Some(serde_json::json!({"error_code": "confirmation_required"})),
                ),
            );
        }
        if let Err((status, body)) = self.require_desktop_when_strict(ctx, "pointer_fire") {
            return http_json(status, body);
        }
        let lines = pointer_fire_lines(power, duration_ms);
        let job = ShortDeviceJob {
            label: "点射",
            id_prefix: "pointer-",
            failed_code: "pointer_fire_failed",
            cancelled_code: "pointer_fire_cancelled",
            travel_check: None,
            zero_power: false,
            send_elapsed: None,
        };
        match self.run_short_device_job(
            object,
            None,
            lines,
            &job,
            None,
            self.is_manual_workbench_caller(ctx),
        ) {
            Ok(outcome) => {
                let dry_run = outcome.dry_run;
                let mut body = serde_json::json!({
                    "message": if dry_run {
                        "点射完成（空跑模式已拦截出光）"
                    } else {
                        "点射完成，激光已关闭"
                    },
                    "job_id": outcome.job_id,
                    "power": if dry_run { 0 } else { power },
                    "laser_on": !dry_run,
                    "duration_ms": duration_ms,
                });
                if dry_run {
                    body["dry_run"] = serde_json::json!(true);
                }
                http_json(200, success(body))
            }
            Err(response) => response,
        }
    }

    pub(crate) fn check_short_job_forbids_air_assist(
        lines: &[String],
        label: &str,
    ) -> Result<(), String> {
        let (uses_m7, uses_m8) = crate::send::gcode_air_commands(lines);
        if uses_m7 || uses_m8 {
            let cmd = match (uses_m7, uses_m8) {
                (true, true) => "M7/M8",
                (true, false) => "M7",
                _ => "M8",
            };
            return Err(format!("{label}严禁开启气泵（检测到 {cmd}），已拦截下发"));
        }
        Ok(())
    }

    /// 走边框与点射共用的短作业执行：同设备占用检查、打开传输、有界握手、Idle 预检、
    /// （可选）行程复核，登记为活动作业后流式发送；完成后解除占用，失败或取消时补发 0x18
    /// 并原子转为“待确认停止”。成功返回作业结果（含实际传输是否锁存空跑策略），失败返回完整 HTTP 响应。
    pub(crate) fn run_short_device_job(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
        permit: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
        lines: Vec<String>,
        job_spec: &ShortDeviceJob<'_>,
        short_job_watch: Option<&std::sync::Arc<crate::jobs::ShortJobWatch>>,
        mark_connected: bool,
    ) -> Result<ShortJobOutcome, Vec<u8>> {
        use std::sync::atomic::Ordering;
        let label = job_spec.label;
        let failed = |status: u16, message: String, code: &str| {
            Err(http_json(
                status,
                failure(message, Some(serde_json::json!({"error_code": code}))),
            ))
        };
        if let Err(msg) = Self::check_short_job_forbids_air_assist(&lines, label) {
            return failed(400, msg, "framing_air_forbidden");
        }
        if self.is_shutdown_requested() {
            return failed(
                503,
                "服务正在关闭，已拒绝建立新的设备任务".into(),
                "host_shutting_down",
            );
        }
        let bench_state = crate::process_trace::current_bench_state();
        if let Err(rejection) = self.check_bench_motion_allowed(bench_state) {
            return Err(rejection.into_http_response());
        }
        let require_dry_run = object.get("require_dry_run").and_then(|v| v.as_bool()) == Some(true);
        if require_dry_run && !self.is_dry_run_active() {
            return failed(
                400,
                crate::workflow::DRY_RUN_REQUIRED_BLOCKED_MSG.into(),
                crate::workflow::DRY_RUN_REQUIRED_BLOCKED_CODE,
            );
        }
        if self.is_dry_run_active()
            && let Err(hit) = laser_device::check_gcode_lines_for_dry_run(&lines)
        {
            return failed(400, hit.user_message(), hit.error_code());
        }
        let spec = match self.connection_spec_from_request(object) {
            Ok(s) => s,
            Err(e) => {
                return failed(
                    400,
                    format!("连接参数无效: {e}"),
                    "connection_params_invalid",
                );
            }
        };
        let target = spec.canonical_target_key();
        let estop_epoch = match crate::jobs::launch_estop_epoch(
            &self.target_estop_epochs,
            &target,
            laser_contracts::request_scope::received_at(),
        ) {
            Ok(epoch) => epoch,
            Err(estopped) => {
                let (status, body) = estopped.into_error();
                return Err(http_json(status, body));
            }
        };
        if let Ok(jobs) = self.active_jobs.lock()
            && let Some(job) = jobs
                .values()
                .find(|job| laser_device::targets_match_canonical(&job.target, &target))
        {
            return failed(
                409,
                format!(
                    "设备 {target} 正在执行 {}，请等待完成或先取消",
                    job.workflow_id
                ),
                "device_busy",
            );
        }
        let job_id = next_workflow_id().replacen("wf-", job_spec.id_prefix, 1);
        let cancel = laser_device::CancellationToken::default();
        let _launch_guard = match reserve_workflow_launch(
            &self.active_jobs,
            &self.launching_workflows,
            &job_id,
            None,
        ) {
            Ok(guard) => {
                if let Ok(mut state) = self.launching_workflows.lock() {
                    state.active.insert(job_id.clone(), cancel.clone());
                    state.active_targets.insert(job_id.clone(), target.clone());
                }
                guard
            }
            Err(_) => {
                return failed(409, format!("任务 {job_id} 正在启动中"), "device_busy");
            }
        };
        let progress = std::sync::Arc::new(laser_device::JobProgress::default());
        progress.total_lines.store(lines.len(), Ordering::Relaxed);
        progress.preflighting.store(true, Ordering::Relaxed);
        progress
            .zero_power
            .store(job_spec.zero_power, Ordering::Release);
        let (transport, recyclable_raw, job) = {
            let open_mutex = target_open_mutex(&self.target_open_locks, &target);
            let _open_guard = open_mutex
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if self.is_shutdown_requested() {
                return failed(
                    503,
                    "服务正在关闭，已拒绝建立新连接".into(),
                    "host_shutting_down",
                );
            }
            if cancel.is_cancelled()
                || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, &target)
                    != estop_epoch
            {
                cancel.cancel();
                return failed(
                    409,
                    format!("{label}在连接前已取消"),
                    job_spec.cancelled_code,
                );
            }
            {
                let jobs = self
                    .active_jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(busy) = jobs
                    .values()
                    .find(|j| laser_device::targets_match_canonical(&j.target, &target))
                {
                    return failed(
                        409,
                        format!(
                            "设备 {target} 正在执行 {}，请等待完成或先取消",
                            busy.workflow_id
                        ),
                        "device_busy",
                    );
                }
            }
            if let Err(rejection) = self.check_bench_target(&target) {
                return Err(rejection.into_http_response());
            }
            release_uncertain_target_handle(&self.uncertain_jobs, &target);
            if crate::jobs::short_io_contains(&self.short_io_targets, &target) {
                return failed(
                    409,
                    format!("设备 {target} 正在执行连接探测或状态查询，请稍后重试"),
                    "device_busy",
                );
            }
            let (transport, recyclable_raw): (
                std::sync::Arc<dyn laser_device::DeviceTransport>,
                Option<std::sync::Arc<dyn laser_device::DeviceTransport>>,
            ) = match self.open_or_checkout_device_transport(&spec) {
                Ok((t, raw)) => (std::sync::Arc::from(t), raw),
                Err(e) if self.is_shutdown_requested() => {
                    return failed(
                        503,
                        format!("服务正在关闭 ({target}): {e}"),
                        "host_shutting_down",
                    );
                }
                Err(e) => {
                    return failed(
                        400,
                        format!("设备连接失败 ({target}): {e}"),
                        "device_unreachable",
                    );
                }
            };
            let job = std::sync::Arc::new(ActiveJob {
                workflow_id: job_id.clone(),
                mode: spec.mode(),
                target: target.clone(),
                cancel: cancel.clone(),
                progress: progress.clone(),
                transport: transport.clone(),
                started_at: std::time::Instant::now(),
                spec: Some(spec.clone()),
            });
            {
                let mut jobs = self
                    .active_jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(busy) = jobs
                    .values()
                    .find(|j| laser_device::targets_match_canonical(&j.target, &target))
                {
                    return failed(
                        409,
                        format!(
                            "设备 {target} 正在执行 {}，请等待完成或先取消",
                            busy.workflow_id
                        ),
                        "device_busy",
                    );
                }
                if self.is_shutdown_requested() {
                    return failed(
                        503,
                        "服务正在关闭，已中止新任务预检".into(),
                        "host_shutting_down",
                    );
                }
                if let Err(rejection) = crate::access::verify_bench_transport_latched(
                    bench_state,
                    &self.bench_runs,
                    &job,
                    job_spec.id_prefix.trim_end_matches('-'),
                    false,
                ) {
                    return Err(rejection.into_http_response());
                }
                jobs.insert(job_id.clone(), job.clone());
            }
            (transport, recyclable_raw, job)
        };
        let is_dry_run = transport.dry_run_policy().is_some();
        if require_dry_run && !transport.is_dry_run_latched() {
            if let Ok(mut jobs) = self.active_jobs.lock() {
                jobs.remove(&job_id);
            }
            return failed(
                400,
                crate::workflow::DRY_RUN_REQUIRED_BLOCKED_MSG.into(),
                crate::workflow::DRY_RUN_REQUIRED_BLOCKED_CODE,
            );
        }
        struct ActivePreflightCleanup {
            active_jobs: ActiveJobs,
            uncertain_jobs: UncertainJobs,
            job: std::sync::Arc<ActiveJob>,
            spec: laser_device::ConnectionSpec,
            armed: bool,
        }
        impl Drop for ActivePreflightCleanup {
            fn drop(&mut self) {
                if !self.armed {
                    return;
                }
                if self.job.cancel.is_cancelled() {
                    if let Ok(laser_device::PostResetBannerOutcome::Eof) =
                        crate::jobs::send_emergency_stop_and_await_reset(
                            self.job.transport.as_ref(),
                        )
                    {
                        self.job
                            .progress
                            .connection_lost
                            .store(true, Ordering::Release);
                    }
                    let uncertain_entry =
                        UncertainJob::from_active(&self.job, Some(self.spec.clone()));
                    let mut jobs = self
                        .active_jobs
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let mut uncertain = self
                        .uncertain_jobs
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    jobs.remove(&self.job.workflow_id);
                    uncertain.retain(|_, old| {
                        !laser_device::targets_match_canonical(&old.target, &uncertain_entry.target)
                    });
                    uncertain.insert(self.job.workflow_id.clone(), uncertain_entry);
                } else {
                    let mut jobs = self
                        .active_jobs
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    jobs.remove(&self.job.workflow_id);
                }
            }
        }
        let mut preflight_cleanup = ActivePreflightCleanup {
            active_jobs: self.active_jobs.clone(),
            uncertain_jobs: self.uncertain_jobs.clone(),
            job: job.clone(),
            spec: spec.clone(),
            armed: true,
        };
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, &target)
                != estop_epoch
        {
            cancel.cancel();
            return failed(
                409,
                format!("{label}在预检前已取消，急停 0x18 已发送"),
                job_spec.cancelled_code,
            );
        }
        let mut device = laser_device::DeviceConnection::new(transport.clone());
        if let Err(e) = device
            .handshake_with_deadline_cancellable(std::time::Duration::from_secs(3), Some(&cancel))
        {
            if cancel.is_cancelled() {
                return failed(
                    409,
                    format!("{label}在握手期间已取消，急停 0x18 已发送: {e}"),
                    job_spec.cancelled_code,
                );
            }
            return failed(
                400,
                format!("设备握手失败 ({target}): {e}"),
                "device_not_ready",
            );
        }
        if let Err(e) = device.load_features(std::time::Duration::from_secs(3)) {
            if cancel.is_cancelled() {
                return failed(
                    409,
                    format!("{label}在读取配置期间已取消，急停 0x18 已发送: {e}"),
                    job_spec.cancelled_code,
                );
            }
            return failed(
                400,
                format!("设备 $CD 配置读取异常 ({target}): {e}"),
                "device_not_ready",
            );
        }
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, &target)
                != estop_epoch
        {
            cancel.cancel();
            return failed(
                409,
                format!("{label}在就绪检查前收到急停/取消，急停 0x18 已发送"),
                job_spec.cancelled_code,
            );
        }
        let device_scale = match device
            .verify_job_ready_adaptive_cancellable(std::time::Duration::from_secs(3), Some(&cancel))
        {
            Ok(scale) => scale,
            Err(e) => {
                if cancel.is_cancelled() {
                    return failed(
                        409,
                        format!("{label}在预检期间已取消，急停 0x18 已发送: {e}"),
                        job_spec.cancelled_code,
                    );
                }
                return failed(
                    400,
                    format!("{label}前检查未通过 ({target}): {e}"),
                    "device_preflight_failed",
                );
            }
        };
        if let Some(gcode) = job_spec.travel_check
            && let Err(error) = check_job_fits_machine(gcode, &device.travel_limits)
        {
            return failed(400, format!("{error}（{target}）"), "job_exceeds_travel");
        }
        match self.preflight_query_and_register_identity(&mut device, &spec, &cancel, estop_epoch) {
            crate::machine_registry::PreflightIdentityOutcome::Ok => {}
            crate::machine_registry::PreflightIdentityOutcome::Cancelled => {
                return failed(
                    409,
                    format!("{label}在读取机器身份期间已取消，急停 0x18 已发送"),
                    job_spec.cancelled_code,
                );
            }
            crate::machine_registry::PreflightIdentityOutcome::NotReady(msg) => {
                return failed(400, msg, "device_not_ready");
            }
        }
        if permit.as_ref().is_some_and(|p| !p.load(Ordering::Acquire)) {
            return failed(
                403,
                format!("预检期间设备授权已撤销，未开始{label}"),
                "voice_session_revoked",
            );
        }
        if self.is_shutdown_requested() {
            return failed(
                503,
                "服务正在关闭，已拒绝下发操作".into(),
                "host_shutting_down",
            );
        }
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, &target)
                != estop_epoch
        {
            cancel.cancel();
            return failed(
                409,
                format!("{label}在预检通过后取消，急停 0x18 已发送"),
                job_spec.cancelled_code,
            );
        }

        let cleared_uncertain = {
            let mut uncertain = self
                .uncertain_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut dropped = Vec::new();
            // 发起方放弃等待后禁止开走；预检已登记的作业在通过检查后才发布开始回执。
            let mut watch_state = short_job_watch.map(|watch| watch.lock_state());
            if watch_state
                .as_deref()
                .is_some_and(|state| *state == crate::jobs::ShortJobStart::Abandoned)
            {
                return failed(
                    409,
                    format!("语音那边已不再等待，未开始{label}"),
                    "short_job_abandoned",
                );
            }
            uncertain.retain(|_, old| {
                if laser_device::targets_match_canonical(&old.target, &target) {
                    dropped.push(old.clone());
                    false
                } else {
                    true
                }
            });
            progress.preflighting.store(false, Ordering::Release);
            if let Some(state) = watch_state.as_deref_mut() {
                *state = crate::jobs::ShortJobStart::Started(job_id.clone());
            }
            drop(watch_state);
            if let Some(watch) = short_job_watch {
                watch.notify_all();
            }
            dropped
        };
        preflight_cleanup.armed = false;
        drop(cleared_uncertain);
        // 预检已全部通过、开始运动之前写入连通态与记住的能力（与 send.rs 同一时机）：走边框可能持续数十秒，
        // 完结时再写会把期间用户在工作台切到的另一台机器覆盖掉；此刻已连着别的目标时不写
        if mark_connected {
            let our_key = crate::machine_profiles::connection_target_key(&spec);
            let other_target_connected = self.is_laser_connected()
                && self
                    .laser_connected_target
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .as_ref()
                    .is_some_and(|cur| cur.target_key != our_key);
            if !other_target_connected {
                let limits = crate::connection::machine_limits_to_json(&device.travel_limits);
                let air =
                    crate::connection::air_assist_capability_json(device.air_assist_capability());
                self.set_laser_connected_spec(&spec);
                self.remember_verified_connection_with_capabilities(
                    &spec,
                    limits.as_ref(),
                    Some(&air),
                );
            }
        }
        let (outcome, channel_clean) = {
            let mut worker =
                laser_device::JobWorker::with_progress(device, cancel.clone(), progress)
                    .with_scale_factor(device_scale / 1000.0);
            let started = std::time::Instant::now();
            let res = worker.send_lines(lines);
            if let Some(slot) = job_spec.send_elapsed {
                *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some(started.elapsed());
            }
            let clean = worker.device.is_channel_clean_for_reuse();
            (res, clean)
        };
        if bench_state == crate::bench_run::DRYRUN {
            self.bench_runs.finish(
                &job,
                if outcome.is_ok() && !cancel.is_cancelled() {
                    "completed"
                } else {
                    "failed"
                },
                true,
            );
        }
        match outcome {
            Ok(_) if !cancel.is_cancelled() => {
                if let Ok(mut jobs) = self.active_jobs.lock() {
                    jobs.remove(&job_id);
                }
                drop(job);
                drop(transport);
                if channel_clean && let Some(raw) = recyclable_raw {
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
                Ok(ShortJobOutcome {
                    job_id,
                    dry_run: is_dry_run,
                })
            }
            result => {
                // 取消或失败都不能证明机器已停：在同锁对内原子完成 active -> uncertain 交接；
                // 失败分支（即便同时置有 cancel）都必须保留真实错误并兜底补发 0x18，绝不能伪报安全停机。
                let fallback_res = if result.is_err() || !cancel.is_cancelled() {
                    let outcome =
                        crate::jobs::send_emergency_stop_and_await_reset(transport.as_ref());
                    if matches!(outcome, Ok(laser_device::PostResetBannerOutcome::Eof)) {
                        job.progress.connection_lost.store(true, Ordering::Release);
                    }
                    outcome.map(|_| ())
                } else {
                    Ok(())
                };
                let uncertain_entry = UncertainJob::from_active(&job, Some(spec));
                let replaced_uncertain = {
                    let mut jobs = self
                        .active_jobs
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let mut uncertain = self
                        .uncertain_jobs
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    jobs.remove(&job_id);
                    let mut old_entries = Vec::new();
                    uncertain.retain(|_, old| {
                        if laser_device::targets_match_canonical(
                            &old.target,
                            &uncertain_entry.target,
                        ) {
                            old_entries.push(old.clone());
                            false
                        } else {
                            true
                        }
                    });
                    uncertain.insert(job_id.clone(), uncertain_entry);
                    old_entries
                };
                drop(replaced_uncertain);
                drop(job);
                drop(transport);
                match result {
                    Err(e) => {
                        let fallback_note = match fallback_res {
                            Ok(()) => "已发送急停 0x18 兜底，请到设备旁确认".to_owned(),
                            Err(estop_err) => {
                                format!("且急停 0x18 兜底发送失败（{estop_err}），请立刻物理急停")
                            }
                        };
                        Err(http_json(
                            500,
                            failure(
                                format!("{label}执行失败（{fallback_note}）: {e}"),
                                Some(serde_json::json!({
                                    "error_code": job_spec.failed_code,
                                    "job_id": job_id,
                                    "cancelled": false,
                                })),
                            ),
                        ))
                    }
                    Ok(_) => Err(http_json(
                        409,
                        failure(
                            format!("{label}已取消，急停 0x18 已发送，请到设备旁确认机器已停"),
                            Some(
                                serde_json::json!({"error_code": job_spec.cancelled_code, "job_id": job_id}),
                            ),
                        ),
                    )),
                }
            }
        }
    }
}

/// 走边框 / 点射这类短作业的标签与错误码。
const FRAMING_RESUME_NOT_DARK_CODE: &str = "framing_resume_not_dark";
const FRAMING_RESUME_NOT_DARK_MSG: &str = "这次走边框开始时没开空跑，带光的指令已经在机器里，现在打开空跑也关不掉。请先停止走边框，再重新走一遍";

/// 正在走的边框能否证明全程不出光：启动时传输层已锁定空跑，或整段功率为 0。
/// 不能看 `dry_run_policy()`：它把“现在刚打开”也算进去，而 `~` 只是放行机器里已有的指令，不会再改写。
fn framing_runs_dark(job: &ActiveJob) -> bool {
    job.transport.is_dry_run_latched()
        || job
            .progress
            .zero_power
            .load(std::sync::atomic::Ordering::Acquire)
}

pub(crate) struct ShortDeviceJob<'a> {
    /// 出现在错误文案里的动作名
    pub label: &'a str,
    /// 活动作业编号前缀（`framing-` / `pointer-`），急停与停止目标列表据此显示
    pub id_prefix: &'a str,
    pub failed_code: &'a str,
    pub cancelled_code: &'a str,
    /// 需要按固件行程复核范围的 G-code（点射不运动，不复核）
    pub travel_check: Option<&'a str>,
    /// 整段功率为 0（空跑下能否继续走边框据此判断）
    pub zero_power: bool,
    /// 需要时记下逐行发送（不含握手与预检）用了多久：测通信速度（r108）用
    pub send_elapsed: Option<&'a std::sync::Mutex<Option<std::time::Duration>>>,
}

pub(crate) struct ShortJobOutcome {
    pub job_id: String,
    pub dry_run: bool,
}

/// 点射功率上限：S10，即 0~1000 标尺的 1%（下发时按设备 `$30` 等比换算）。
pub(crate) const POINTER_FIRE_MAX_POWER: i32 = 10;
/// 点射时长上限（毫秒）。
pub(crate) const POINTER_FIRE_MAX_DURATION_MS: i32 = 200;
const POINTER_FIRE_MIN_DURATION_MS: i32 = 10;
const POINTER_FIRE_DEFAULT_DURATION_MS: i32 = 100;

/// 读取点射的 `power`（缺省上限 S10）与 `duration_ms`（缺省 100）。必须是 JSON 整数，
/// `power` 1..=10、`duration_ms` 10..=200；越界、小数、字符串一律拒绝，不截断。
pub(crate) fn pointer_fire_params(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<(i32, i32), String> {
    let read = |key: &str, default: i32, min: i32, max: i32| {
        let Some(value) = object.get(key).filter(|value| !value.is_null()) else {
            return Ok(default);
        };
        value
            .as_i64()
            .and_then(|raw| i32::try_from(raw).ok())
            .filter(|parsed| (min..=max).contains(parsed))
            .ok_or_else(|| format!("{key} 必须是 {min}..={max} 的整数，收到 {value}"))
    };
    let power = read("power", POINTER_FIRE_MAX_POWER, 1, POINTER_FIRE_MAX_POWER)?;
    let duration_ms = read(
        "duration_ms",
        POINTER_FIRE_DEFAULT_DURATION_MS,
        POINTER_FIRE_MIN_DURATION_MS,
        POINTER_FIRE_MAX_DURATION_MS,
    )?;
    Ok((power, duration_ms))
}

/// 点射的 G-code：先确保关光；`G1 F100`（不带坐标，不运动）切到直线模态——GRBL / FluidNC 激光模式
/// （`$32=1`）只在 G1/G2/G3 模态下让激光输出，G0 模态下 M3 不出光；用 `M3` 恒定功率而不是 `M4`：
/// M4 动态功率按实际速度折算，原地不动时输出为 0，打不出点。`G4` 停留指定毫秒后 `M5 S0` 关光，
/// 最后 `G0` 把模态切回快速移动。这几行一共不到 50 字节，字符计数流控会在 `M3` 生效前把
/// 关光行一并写进控制器接收缓冲区。
pub(crate) fn pointer_fire_lines(power: i32, duration_ms: i32) -> Vec<String> {
    vec![
        "M5 S0".to_owned(),
        "G1 F100".to_owned(),
        format!("M3 S{power}"),
        format!("G4 P{:.3}", f64::from(duration_ms) / 1000.0),
        "M5 S0".to_owned(),
        "G0".to_owned(),
    ]
}

pub(crate) fn safe_action_approval_summary(
    action: &str,
    facts: &serde_json::Map<String, serde_json::Value>,
) -> String {
    let label = match action {
        "unlock" => "解锁 $X",
        "home" => "回原点 $H",
        "set_origin" => "设置工作原点",
        "absolute_move" => "移动到绝对坐标",
        "relative_move" => "相对移动",
        "resume" => "继续走边框",
        other if other.contains("plus") || other.contains('+') => "提高进给或功率倍率",
        _ => "设备动作",
    };
    let coords: Vec<String> = ["x", "y", "z", "feed_rate", "power"]
        .iter()
        .filter_map(|key| facts.get(*key).map(|value| format!("{key}={value}")))
        .collect();
    if coords.is_empty() {
        format!("安全动作：{label}（{action}）")
    } else {
        format!("安全动作：{label}（{action}）；{}", coords.join("，"))
    }
}

/// 走边框进给上限（mm/min）。只挡明显错误的数值；实际速度仍受固件 `$110/$111` 限制。
const FRAMING_MAX_FEED_RATE: i32 = 20_000;

/// 读取走边框的 `feed_rate`（缺省 2000）与 `power`（缺省 0，不出光）。
/// 必须是 JSON 整数且可无损转为 `i32`；`power` 在 G-code S 标尺 0..=1000（下发时再按设备 `$30` 换算），
/// `feed_rate` 在 1..=20000。不截断、不回绕，越界一律拒绝（2026-11-05）。
pub(crate) fn framing_feed_and_power(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<(i32, i32), String> {
    fn read_int(
        object: &serde_json::Map<String, serde_json::Value>,
        key: &str,
        default: i32,
        min: i32,
        max: i32,
    ) -> Result<i32, String> {
        let Some(value) = object.get(key).filter(|value| !value.is_null()) else {
            return Ok(default);
        };
        let parsed = value
            .as_i64()
            .and_then(|raw| i32::try_from(raw).ok())
            .filter(|parsed| (min..=max).contains(parsed));
        parsed.ok_or_else(|| format!("{key} 必须是 {min}..={max} 的整数，收到 {value}"))
    }
    let feed_rate = read_int(object, "feed_rate", 2000, 1, FRAMING_MAX_FEED_RATE)?;
    let power = read_int(object, "power", 0, 0, laser_core::safety::MAX_POWER)?;
    Ok((feed_rate, power))
}

/// 校验走边框多边形：3 ~ 256 个 `[x, y]` 有限数字，且都在给出的矩形范围内（容差 0.01 mm），
/// 这样审批摘要里的范围与实际运动一致。没带或为 null 时走矩形。
pub(crate) fn framing_outline(
    object: &serde_json::Map<String, serde_json::Value>,
    (min_x, min_y, max_x, max_y): (f64, f64, f64, f64),
) -> Result<Option<Vec<(f64, f64)>>, String> {
    let Some(value) = object.get("outline").filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let items = value.as_array().ok_or("outline 必须是 [[x, y], …] 数组")?;
    let max = laser_core::gcode::MAX_FRAMING_OUTLINE_POINTS;
    if items.len() < 3 || items.len() > max {
        return Err(format!("outline 须有 3 ~ {max} 个点"));
    }
    const TOLERANCE: f64 = 0.01;
    items
        .iter()
        .map(|item| {
            let pair = item.as_array().filter(|pair| pair.len() == 2);
            let point = pair.and_then(|pair| Some((pair[0].as_f64()?, pair[1].as_f64()?)));
            match point {
                Some((x, y))
                    if x.is_finite()
                        && y.is_finite()
                        && x >= min_x - TOLERANCE
                        && x <= max_x + TOLERANCE
                        && y >= min_y - TOLERANCE
                        && y <= max_y + TOLERANCE =>
                {
                    Ok((x, y))
                }
                Some(_) => Err("outline 的点超出了 min_x..max_x / min_y..max_y 范围".to_owned()),
                None => Err("outline 的每个点必须是 [x, y] 数字".to_owned()),
            }
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

pub(crate) fn framing_params_invalid(error: String) -> Vec<u8> {
    http_json(
        400,
        failure(
            format!("走边框参数无效：{error}"),
            Some(serde_json::json!({"error_code": "framing_params_invalid"})),
        ),
    )
}

pub(crate) fn framing_approval_summary(
    facts: &serde_json::Map<String, serde_json::Value>,
) -> String {
    let value = |key: &str, default: &str| {
        facts
            .get(key)
            .map(|v| v.to_string())
            .unwrap_or_else(|| default.to_owned())
    };
    let shape = facts
        .get("outline")
        .and_then(|v| v.as_array())
        .map_or("外接矩形".to_owned(), |points| {
            format!("沿图形外轮廓 {} 个点", points.len())
        });
    format!(
        "走边框（{shape}）：X {}..{}，Y {}..{} mm；速度 {}，功率 {}",
        value("min_x", "0"),
        value("max_x", "100"),
        value("min_y", "0"),
        value("max_y", "100"),
        value("feed_rate", "2000"),
        value("power", "0（不出光）"),
    )
}

/// 经审批执行安全动作时，用审批保存的连接参数覆盖请求中的连接字段。
/// 安全动作请求里显式给出的连接目标（与活动作业的 `target` 同一写法）；没给或解析不了为 `None`。
fn explicit_safe_action_target(args: &laser_contracts::LaserSafeActionArgs) -> Option<String> {
    let has_host = args.host.as_deref().is_some_and(|s| !s.trim().is_empty());
    let has_port = args.port.as_deref().is_some_and(|s| !s.trim().is_empty());
    if !has_host && !has_port {
        return None;
    }
    laser_tools::resolve_connection_spec(
        args.port.as_deref(),
        args.host.as_deref(),
        args.baudrate,
        args.telnet_port,
        args.connection_mode.as_deref(),
    )
    .ok()
    .map(|spec| spec.canonical_target_key())
}

pub(crate) fn apply_connection_to_safe_action(
    args: &mut laser_contracts::LaserSafeActionArgs,
    connection: &laser_contracts::ApprovalConnection,
) {
    args.connection_mode = Some(connection.mode().to_owned());
    match connection {
        laser_contracts::ApprovalConnection::Home { .. } => {
            args.host = None;
            args.port = None;
            args.telnet_port = None;
        }
        laser_contracts::ApprovalConnection::Agent { .. } => {
            args.host = None;
            args.port = None;
            args.telnet_port = None;
        }
        laser_contracts::ApprovalConnection::External { .. } => {
            args.host = None;
            args.port = None;
        }
        laser_contracts::ApprovalConnection::Network { host, port } => {
            args.host = Some(host.clone());
            args.telnet_port = Some(i32::from(*port));
            args.port = None;
        }
        laser_contracts::ApprovalConnection::Serial { port, baud_rate } => {
            args.port = Some(port.clone());
            args.baudrate = i32::try_from(*baud_rate).ok();
            args.host = None;
        }
    }
}
