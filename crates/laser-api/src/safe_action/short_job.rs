use super::*;

impl ApiService {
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
