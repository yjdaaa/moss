use super::*;

mod approval_summary;
mod device_action;
mod framing;
mod framing_control;
mod pointer_fire;
mod short_job;
mod short_preflight;

pub(crate) use approval_summary::*;
pub(crate) use framing::*;
pub(crate) use short_job::*;

/// 路由和执行层都传入已规范化的动作名。查询和关光也必须在空跑关闭时可用。
pub(crate) fn needs_dry_run_check(action: &str) -> bool {
    !laser_contracts::is_safe_action_stop_or_halt(action)
        && !matches!(action, "status" | "laser_off")
}

fn dry_run_required_result() -> laser_contracts::ToolCallResult {
    laser_contracts::ToolCallResult::with_detail(
        false,
        crate::workflow::DRY_RUN_REQUIRED_BLOCKED_MSG,
        crate::workflow::DRY_RUN_REQUIRED_BLOCKED_CODE,
    )
}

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

    /// 记下这次急停针对哪台设备。指明了机器就只记那一台；没指明就记这个编号涉及的每一台。
    /// 一台都没找到才作废所有设备还没启动的请求。
    fn record_estop(&self, explicit_target: Option<&str>, job_id: Option<&str>) {
        let mut keys = Vec::new();
        if let Some(target) = explicit_target {
            keys.push(laser_device::canonicalize_target_key(target));
        }
        let mut matched = false;
        if let Some(id) = job_id {
            let (targets, hit) = self.estop_job_targets(id, explicit_target);
            matched = hit;
            for target in targets {
                let key = laser_device::canonicalize_target_key(&target);
                if !keys.iter().any(|existing| existing == &key) {
                    keys.push(key);
                }
            }
        }
        for key in &keys {
            crate::jobs::bump_target_estop_epoch(&self.target_estop_epochs, key);
        }
        if explicit_target.is_none() && keys.is_empty() && !matched {
            crate::jobs::bump_untargeted_estop_epoch(&self.target_estop_epochs);
        }
    }

    pub(crate) fn connected_spec(&self) -> Option<laser_device::ConnectionSpec> {
        self.connected_target_snapshot()
            .and_then(|state| state.spec)
    }

    /// 按编号找这个任务涉及的机器，并取消还在启动的那一侧。
    /// 指明了机器就只动那一台；没指明就动全部。还没绑定设备的启动，只有没指明机器时才取消。
    fn estop_job_targets(&self, id: &str, explicit: Option<&str>) -> (Vec<String>, bool) {
        let hits = |target: Option<&str>| match explicit {
            Some(want) => target.is_some_and(|t| laser_device::targets_match_canonical(t, want)),
            None => true,
        };
        let mut targets = Vec::new();
        let mut matched = false;
        {
            let launching = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for rec in launching.launches.values() {
                if rec.record_id.as_deref() != Some(id)
                    || !matches!(
                        rec.phase,
                        crate::jobs::LaunchPhase::Materializing
                            | crate::jobs::LaunchPhase::Connecting
                    )
                {
                    continue;
                }
                let bound = rec.target.as_deref().filter(|t| !t.trim().is_empty());
                let cancel = match explicit {
                    Some(_) => hits(bound),
                    None => true,
                };
                if cancel {
                    rec.cancel.cancel();
                    matched = true;
                    if let Some(target) = bound {
                        targets.push(target.to_owned());
                    }
                }
            }
            if let Some(token) = launching.active.get(id) {
                let bound = launching
                    .active_targets
                    .get(id)
                    .filter(|t| !t.trim().is_empty());
                let cancel = match explicit {
                    Some(_) => hits(bound.map(String::as_str)),
                    None => true,
                };
                if cancel {
                    token.cancel();
                    matched = true;
                    if let Some(target) = bound {
                        targets.push(target.clone());
                    }
                }
            }
        }
        let running = self
            .active_jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for job in running.values().filter(|job| job.workflow_id == id) {
            if hits(Some(&job.target)) {
                matched = true;
                targets.push(job.target.clone());
            }
        }
        drop(running);
        let pending = self
            .uncertain_jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for job in pending.values().filter(|job| job.workflow_id == id) {
            if hits(Some(&job.target)) {
                matched = true;
                targets.push(job.target.clone());
            }
        }
        (targets, matched)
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
        let require_dry_run = require_dry_run && needs_dry_run_check(action);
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
        if action == "unlock"
            && let Some(token) = &args.unlock_token
            && !entry_target_epoch.as_ref().is_some_and(|(target, epoch)| {
                explicit_target.is_some()
                    && self.is_target_currently_connected(target)
                    && self.unlock_token(target, *epoch) == *token
            })
        {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "状态刚变了，请重新核对",
                "state_changed",
            );
        }
        if action == "emergency_stop"
            && explicit_spec.is_none()
            && let Some(id) = job_id
            && let Some(result) = self.stop_duplicate_job(id, args)
        {
            return result;
        }
        let matched_target = match self.select_action_target(
            alters_alarm,
            is_override,
            explicit_spec.as_ref(),
            explicit_target.as_deref(),
            job_id,
            expected_override_job,
        ) {
            Ok(target) => target,
            Err(result) => return result,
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
                    // 中途打开空跑不会改变原任务已经下发的功率与进给。
                    if require_dry_run && !job.transport.is_dry_run_latched() {
                        return dry_run_required_result();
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
        self.execute_device_action(
            args,
            _ctx,
            job_id,
            action,
            require_dry_run,
            is_mutating_sequential,
            received_at,
            entry_resolved_spec,
            entry_target_epoch,
        )
    }

    fn select_action_target(
        &self,
        alters_alarm: bool,
        is_override: bool,
        explicit_spec: Option<&laser_device::ConnectionSpec>,
        explicit_target: Option<&str>,
        job_id: Option<&str>,
        expected_override_job: Option<&str>,
    ) -> Result<Option<StopTarget>, laser_contracts::ToolCallResult> {
        let matched_target = {
            let jobs = if alters_alarm {
                self.active_jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
            } else {
                let Ok(jobs) = self.active_jobs.lock() else {
                    return Err(laser_contracts::ToolCallResult::err(
                        "无法读取设备任务，请使用实体急停",
                    ));
                };
                jobs
            };
            let uncertain = if alters_alarm {
                self.uncertain_jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
            } else {
                let Ok(uncertain) = self.uncertain_jobs.lock() else {
                    return Err(laser_contracts::ToolCallResult::err(
                        "无法读取待确认停止的设备任务，请使用实体急停",
                    ));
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
                    return Err(laser_contracts::ToolCallResult::with_detail(
                        false,
                        "当前没有正在运行的加工任务，倍率调节仅在加工运行中可用（未向设备发送）",
                        "no_active_job",
                    ));
                }
                let selected = if let Some(spec) = explicit_spec {
                    let Some(job) = running_jobs
                        .into_iter()
                        .find(|j| spec.matches_target(&j.target))
                    else {
                        return Err(laser_contracts::ToolCallResult::with_detail(
                            false,
                            format!(
                                "指定的设备（{}）没有正在运行的加工任务，倍率未发送，请检查目标设备",
                                spec.describe()
                            ),
                            "override_target_mismatch",
                        ));
                    };
                    job
                } else if running_jobs.len() > 1 {
                    return Err(laser_contracts::ToolCallResult::with_detail(
                        false,
                        "存在多个正在运行的设备任务，请指定要调节倍率的设备目标",
                        "override_target_ambiguous",
                    ));
                } else {
                    running_jobs
                        .into_iter()
                        .next()
                        .expect("non-empty running_jobs")
                };
                if let Some(expected_id) = expected_override_job
                    && selected.workflow_id != expected_id
                {
                    return Err(laser_contracts::ToolCallResult::with_detail(
                        false,
                        "原加工任务已结束，本次倍率审批不再作用于后续任务（未向设备发送）",
                        "override_job_ended",
                    ));
                }
                Some(StopTarget::Running(selected))
            } else if let Some(id) = job_id {
                let matches = |wf: &str, target: &str| {
                    wf == id && explicit_spec.is_none_or(|s| s.matches_target(target))
                };
                let active: Vec<_> = jobs
                    .values()
                    .filter(|j| matches(&j.workflow_id, &j.target))
                    .cloned()
                    .collect();
                let pending: Vec<_> = uncertain
                    .values()
                    .filter(|j| matches(&j.workflow_id, &j.target))
                    .cloned()
                    .collect();
                let mut machines = std::collections::BTreeSet::new();
                for job in active
                    .iter()
                    .map(|j| j.target.as_str())
                    .chain(pending.iter().map(|j| j.target.as_str()))
                {
                    machines.insert(laser_device::canonicalize_target_key(job));
                }
                if explicit_spec.is_none() && machines.len() > 1 {
                    return Err(laser_contracts::ToolCallResult::err(
                        "同一任务涉及多台设备，请指定机器或使用全局急停",
                    ));
                }
                if let Some(job) = active.into_iter().next() {
                    Some(StopTarget::Running(job))
                } else if let Some(job) = pending.into_iter().max_by_key(|job| {
                    let live = job
                        .transport
                        .lock()
                        .map(|slot| slot.is_some())
                        .unwrap_or(false);
                    (live, job.spec.is_some())
                }) {
                    Some(StopTarget::Uncertain(job))
                } else {
                    if jobs.values().any(|j| j.workflow_id == id)
                        || uncertain.values().any(|j| j.workflow_id == id)
                    {
                        return Err(laser_contracts::ToolCallResult::err(
                            "任务编号与指定设备不一致，停止未发送，请检查目标或使用实体急停",
                        ));
                    }
                    return Err(laser_contracts::ToolCallResult::err(
                        "找不到此任务的设备连接；没有向其他设备发送停止，请使用实体急停",
                    ));
                }
            } else if let Some(target) = explicit_target {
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
                    return Err(laser_contracts::ToolCallResult::err(
                        "存在多个设备任务，请指定停止目标；紧急情况请使用实体急停",
                    ));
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
                return Err(laser_contracts::ToolCallResult::err(
                    "存在多个设备任务，请指定停止目标；紧急情况请使用实体急停",
                ));
            } else {
                jobs.values().next().cloned().map(StopTarget::Running)
            }
        };
        Ok(matched_target)
    }
}

enum StopTarget {
    Running(std::sync::Arc<ActiveJob>),
    Uncertain(std::sync::Arc<UncertainJob>),
}
