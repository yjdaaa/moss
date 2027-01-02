use super::*;
use std::sync::atomic::Ordering;

impl ApiService {
    /// 真实发送：打开连接 → 有界握手（$32=1 门禁）→ 后台 JobWorker 逐行下发并等待 ok。
    /// 连接或握手失败时同步返回 400，workflow 保持可再次发送。
    pub(crate) fn launch_send_job(
        &self,
        workflow_id: &str,
        gcode_path: std::path::PathBuf,
        expected_sha: &str,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)> {
        self.launch_send_job_for(
            laser_runtime::RecordKind::Workflow,
            workflow_id,
            gcode_path,
            expected_sha,
            object,
            ctx,
        )
    }

    /// 与 `launch_send_job` 相同的真实下发链路，但终态写回指定记录类型
    /// （workflow 或标定矩阵 calibration）。作业注册表按记录 id 键控，
    /// 同一设备同时只允许一个在途作业。
    pub(crate) fn launch_send_job_for(
        &self,
        kind: laser_runtime::RecordKind,
        workflow_id: &str,
        gcode_path: std::path::PathBuf,
        expected_sha: &str,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)> {
        if self.is_shutdown_requested() {
            return Err((
                503,
                failure(
                    "服务正在关闭，已拒绝新的加工发送请求",
                    Some(serde_json::json!({"error_code": "host_shutting_down"})),
                ),
            ));
        }
        let voice_permit = self.voice_permit(ctx)?;
        if let Some(rejected) = self.reject_disconnected_non_workbench(object, ctx) {
            return Err(rejected);
        }
        let mark_connected = self.is_manual_workbench_caller(ctx)
            || matches!(ctx, laser_contracts::CallerContext::Approval { .. });
        // 严格模式检查点（技术书 §6.2）：workflow confirm_send / send / resume、文字任务发送、
        // 标定矩阵发送都经过这里。内置语音须复核转发期间口头授权是否仍有效。
        if !self.strict_mode()
            && !matches!(
                ctx,
                laser_contracts::CallerContext::Approval { .. }
                    | laser_contracts::CallerContext::Voice { .. }
            )
        {
            return self.launch_send_job_unchecked(
                kind,
                workflow_id,
                gcode_path,
                expected_sha,
                object,
                None,
                voice_permit,
                mark_connected,
            );
        }
        let (approval_kind, label) = match kind {
            laser_runtime::RecordKind::Calibration => (
                laser_contracts::ApprovalKind::CalibrationSend,
                "发送标定矩阵",
            ),
            _ => (
                laser_contracts::ApprovalKind::WorkflowConfirmSend,
                "发送加工任务",
            ),
        };
        let facts = self.send_digest_facts(kind, expected_sha, workflow_id, object);
        let summary = send_approval_summary(label, workflow_id, &facts);
        let authority = match self.require_r3_authority(
            ctx,
            approval::R3Action {
                kind: approval_kind,
                target_record: workflow_id,
                facts,
                request: object,
                summary,
            },
        ) {
            Ok(authority) => authority,
            Err((status, body)) => {
                if status == 202
                    && let Some(lid) = object.get("_launch_id").and_then(|v| v.as_str())
                    && let Some(aid) = body.pointer("/result/approval_id").and_then(|v| v.as_str())
                {
                    self.mark_launch_waiting_approval(lid, aid)?;
                }
                return Err((status, body));
            }
        };
        let result = (|| match &authority {
            approval::R3Authority::Approval(record) => match record.connection.as_ref() {
                Some(connection) => {
                    let effective = approval::object_with_connection(object, connection);
                    // 先记“发送中”，写库失败时立即拒发，杜绝未落库盲发（#6）
                    let service = match self.approvals.clone() {
                        Some(s) => s,
                        None => {
                            return Err(approval::error_response(
                                &approval::ApprovalError::Unavailable("审批服务不可用".into()),
                            ));
                        }
                    };
                    if let Err(error) = service.mark_running(&record.approval_id, workflow_id) {
                        return Err(approval::error_response(&error));
                    }
                    let approval_id = record.approval_id.clone();
                    let hook: Option<JobTerminalHook> = Some(Box::new(
                        move |status: &str, send_result: &serde_json::Value| {
                            service.record_job_result(&approval_id, status, send_result);
                        },
                    )
                        as JobTerminalHook);
                    self.launch_send_job_unchecked(
                        kind,
                        workflow_id,
                        gcode_path,
                        expected_sha,
                        &effective,
                        hook,
                        voice_permit,
                        mark_connected,
                    )
                }
                None => Err(approval::error_response(&approval::ApprovalError::Mismatch)),
            },
            _ => self.launch_send_job_unchecked(
                kind,
                workflow_id,
                gcode_path,
                expected_sha,
                object,
                None,
                voice_permit,
                mark_connected,
            ),
        })();
        // 成功时的结果由发送线程在作业结束时写回；这里只记录没能启动的情况
        if result.is_err() {
            self.finish_r3_authority(&authority, &result, Some(workflow_id));
        }
        result
    }

    /// 原有的真实下发链路（不含授权检查，只能经 [`Self::launch_send_job_for`] 调用）。
    #[allow(clippy::too_many_arguments)]
    fn launch_send_job_unchecked(
        &self,
        kind: laser_runtime::RecordKind,
        workflow_id: &str,
        gcode_path: std::path::PathBuf,
        expected_sha: &str,
        object: &serde_json::Map<String, serde_json::Value>,
        on_terminal: Option<JobTerminalHook>,
        voice_permit: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
        mark_connected: bool,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)> {
        let plan = self.validate_send_launch_plan(object)?;
        let estop_epoch = crate::jobs::launch_estop_epoch(
            &self.target_estop_epochs,
            &plan.target,
            laser_contracts::request_scope::received_at(),
        )
        .map_err(crate::jobs::EstoppedSinceRequest::into_error)?;
        let launch_id = object.get("_launch_id").and_then(|v| v.as_str());
        let (cancel, _owned_reservation) =
            self.reserve_send_launch(workflow_id, &plan.target, launch_id)?;
        self.check_reserved_send_launch(&plan, &cancel, voice_permit.as_deref())?;
        let require_dry_run_from_resume =
            object.get("_require_dry_run").and_then(|v| v.as_bool()) == Some(true);
        let require_dry_run_from_request =
            object.get("require_dry_run").and_then(|v| v.as_bool()) == Some(true);
        let require_dry_run = require_dry_run_from_resume || require_dry_run_from_request;
        let dry_run_blocked_err = || {
            if require_dry_run_from_resume {
                (
                    400,
                    failure(
                        crate::workflow::DRY_RUN_RESUME_BLOCKED_MSG,
                        Some(serde_json::json!({
                            "error_code": crate::workflow::DRY_RUN_RESUME_BLOCKED_CODE
                        })),
                    ),
                )
            } else {
                (
                    400,
                    failure(
                        crate::workflow::DRY_RUN_REQUIRED_BLOCKED_MSG,
                        Some(serde_json::json!({
                            "error_code": crate::workflow::DRY_RUN_REQUIRED_BLOCKED_CODE
                        })),
                    ),
                )
            }
        };
        if require_dry_run && !self.is_dry_run_active() {
            return Err(dry_run_blocked_err());
        }
        // 开连接前先做一轮 G-code 读取、SHA-256 校验与行准备，避免不合格/已篡改任务触发设备打开与解锁
        let initial_verified =
            read_and_verify_gcode(&gcode_path, expected_sha, plan.start_from_line)?;
        if self.is_dry_run_active() {
            check_dry_run_preflight_lines(&initial_verified.lines)?;
        }
        let (transport, recyclable_raw, progress, job, mut preflight_guard) = self
            .open_and_register_send_job(
                workflow_id,
                &plan,
                &initial_verified.lines,
                &cancel,
                estop_epoch,
            )?;
        // r112 / 2026-12-26 防 TOCTOU：空跑续雕及带 require_dry_run=true 的空跑开刻/试刻，
        // 必须在建连并锁存 DryRunTransport 后、发送任何第一行（含握手）之前再次确认传输层已锁存空跑策略，
        // 避免校验到建连间隙空跑过期/关闭导致真出光。
        if require_dry_run && !transport.is_dry_run_latched() {
            return Err(dry_run_blocked_err());
        }
        let mut device = laser_device::DeviceConnection::new(transport.clone());
        device.set_progress_sink(Some(progress.clone()));
        let preflight = Self::run_send_preflight(
            &mut device,
            &gcode_path,
            expected_sha,
            object,
            &plan,
            &cancel,
            &progress,
            &self.target_estop_epochs,
            estop_epoch,
        )?;
        self.verify_send_after_preflight(
            &mut device,
            &plan,
            object,
            &cancel,
            estop_epoch,
            voice_permit.as_deref(),
        )?;
        let dry_run_policy = device.transport.dry_run_policy();
        // SD 脱机文件与流式发送使用同一功率标尺与空跑策略：空跑时改写为 S0 + 限速；
        // 设备 $30 不是 1000 时上传按标尺换算后的已校验行，并以实际上传字节的 SHA-256 做固件侧哈希门禁。
        let (sd_upload_bytes, sd_upload_sha) = sd_offline_upload_payload(
            preflight.verified.bytes,
            &preflight.verified.sha256,
            &preflight.verified.lines,
            preflight.scale_factor,
            dry_run_policy,
        );
        let cleared_uncertain = self.clear_uncertain_for_launch(&plan.target, &cancel)?;
        let preflight_warnings = preflight.warnings;
        let total = preflight.verified.lines.len();
        let mut initial_result = serde_json::json!({
            "success": true,
            "running": true,
            "mode": plan.mode,
            "target": plan.target,
            "lines_sent": plan.start_from_line,
            "total_lines": total,
            "resumed": plan.start_from_line > 0,
            "elapsed_ms": 0,
        });
        if let Some(map) = initial_result.as_object_mut() {
            if dry_run_policy.is_some() {
                map.insert("dry_run".into(), serde_json::json!(true));
            }
            if plan.start_from_line > 0 {
                map.insert(
                    "start_from_line".into(),
                    serde_json::json!(plan.start_from_line),
                );
            }
            if !preflight_warnings.is_empty() {
                map.insert("warnings".into(), serde_json::json!(preflight_warnings));
            }
            if preflight.has_air_commands {
                map.insert("air_assist_used".into(), serde_json::json!(true));
            }
            if let Some(notice) = preflight.air_assist_notice.as_ref() {
                map.insert("air_assist_notice".into(), serde_json::json!(notice));
            }
        }
        // 先存好“开始刻”，再出光（r147 修订）：从写库到发送线程启动全程持记录转换锁；
        // 存不下就在这里返回，线程不启动，设备收不到任何刀路行。
        let transition = crate::workflow::record_transition_guard_for(workflow_id);
        let saved = self.save_sending_record(
            kind,
            workflow_id,
            launch_id,
            &plan,
            initial_result,
            expected_sha,
            &cancel,
        )?;
        // 同一记录新的发送已落盘，旧的还原请求即使没有编号也不得再生效。
        self.pending_restores
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(workflow_id);
        // 原子提交点：与并发 `void` 在启动互斥锁下严格排他，作废先到则还原记录并拒发。
        if let Some(lid) = launch_id
            && let Err(voided) = self.commit_launch_started(lid, workflow_id, &job)
        {
            self.restore_unlaunched_record(saved);
            return Err(voided);
        }
        preflight_guard.armed = false;
        drop(cleared_uncertain);
        drop(transport);
        // 工时自校准（r40）：预览时的原始估算，作业正常完成后与实际用时比较（只读持久化存储，不碰内存表）
        let raw_estimate = self
            .store
            .as_ref()
            .and_then(|store| store.get(kind, workflow_id).ok().flatten())
            .and_then(|record| crate::time_calibration::record_raw_estimate(&record.payload));
        for warning in &preflight_warnings {
            emit_laser_event(
                &self.event_sink,
                LaserEvent {
                    level: LaserEventLevel::Warn,
                    text: format!("加工风险提醒（{}）：{warning}", plan.target),
                    hint: None,
                    detail: None,
                },
            );
        }
        let worker_params = SendWorkerParams {
            run: preflight_guard.run.clone(),
            kind,
            workflow_id: workflow_id.to_owned(),
            launch_id: launch_id.map(str::to_owned),
            mode: plan.mode,
            target: plan.target.clone(),
            spec: plan.spec.clone(),
            is_offline_sd: plan.is_offline_sd,
            sd_http_port: plan.sd_http_port,
            sd_upload_bytes,
            sd_upload_sha,
            lines: preflight.verified.lines,
            scale_factor: preflight.scale_factor,
            start_from_line: plan.start_from_line,
            origin_mpos: preflight.origin_mpos,
            current_mpos: preflight.current_mpos,
            warnings: preflight_warnings.clone(),
            air_assist_notice: preflight.air_assist_notice.clone(),
            raw_estimate,
            runtime_path: self.runtime_path.clone(),
            object: object.clone(),
            cancel,
            progress,
            job,
            voice_permit,
            on_terminal,
            store: self.store.clone(),
            process_trace: self.process_trace().cloned(),
            trace_bench_source: crate::process_trace::current_bench_source(),
            bench_runs: self.bench_runs.clone(),
            trace_dry_run: dry_run_policy.is_some() || self.is_dry_run_active(),
            dry_run: dry_run_policy.is_some(),
            workflows: self.workflows.clone(),
            calibrations: self.calibrations.clone(),
            active_jobs: self.active_jobs.clone(),
            uncertain_jobs: self.uncertain_jobs.clone(),
            launching_workflows: self.launching_workflows.clone(),
            launch_cv: self.launch_cv.clone(),
            manual_air_off_alerts: self.manual_air_off_alerts.clone(),
            target_estop_epochs: self.target_estop_epochs.clone(),
            estop_epoch,
            shutdown_requested: self.shutdown_requested.clone(),
            event_sink: self.event_sink.clone(),
            recyclable_raw_transport: recyclable_raw,
            persistent_session: self.persistent_session.clone(),
            laser_connected: self.laser_connected.clone(),
            laser_connected_target: self.laser_connected_target.clone(),
            short_io_targets: self.short_io_targets.clone(),
            target_open_locks: self.target_open_locks.clone(),
            guardian_wake: self.guardian_wake.clone(),
            twin_event_wake: self.twin_event_wake.clone(),
        };
        let verified_limits_json = mark_connected
            .then(|| crate::connection::machine_limits_to_json(&device.travel_limits))
            .flatten();
        let verified_air_json = mark_connected
            .then(|| crate::connection::air_assist_capability_json(device.air_assist_capability()));
        // 握手与预检期间工作台可能已连上另一台机器：那时不覆盖它的连通态与记住的连接
        let other_target_connected = mark_connected && {
            let our_key = crate::machine_profiles::connection_target_key(&plan.spec);
            self.is_laser_connected()
                && self
                    .laser_connected_target
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .as_ref()
                    .is_some_and(|cur| cur.target_key != our_key)
        };
        if mark_connected && !other_target_connected {
            // 预检已完整通过，必须在启动后台发送线程前写入连通态与记住的能力：
            // 防止极快完结的 worker 在 `recycle_clean_raw_transport` 时读到旧的未连通/旧目标而丢弃持久句柄，
            // 也防止 worker 启动后立即失联却被父线程稍后反向覆写回已连接。
            self.set_laser_connected_spec(&plan.spec);
            self.remember_verified_connection_with_capabilities(
                &plan.spec,
                verified_limits_json.as_ref(),
                verified_air_json.as_ref(),
            );
        }
        let spawn_worker = || {
            #[cfg(test)]
            if self.fail_next_send_spawn.swap(false, Ordering::AcqRel) {
                return Err(std::io::Error::other("测试注入线程创建失败"));
            }
            std::thread::Builder::new()
                .name(format!("laser-send-{workflow_id}"))
                .spawn(move || run_send_worker(device, worker_params))
        };
        if let Err(e) = spawn_worker() {
            if preflight_guard.action_dispatched() {
                preflight_guard.keep_uncertain();
            } else {
                // 后续仍需同步还原 workflow，此时要归还独占串口。
                let run = preflight_guard.run.take();
                drop(preflight_guard);
                if let Ok(mut jobs) = self.active_jobs.lock() {
                    jobs.remove(workflow_id);
                }
                if let Some(run) = run {
                    run.complete();
                }
            }
            if let Some(lid) = launch_id {
                self.rollback_launch_spawn_failed(
                    lid,
                    workflow_id,
                    &format!("无法启动发送线程: {e}"),
                );
            }
            self.restore_unlaunched_record(saved);
            return Err((500, failure(format!("无法启动发送线程: {e}"), None)));
        }
        drop(transition);
        self.notify_twin_events();
        Ok(saved.payload)
    }

    fn check_reserved_send_launch(
        &self,
        plan: &SendLaunchPlan,
        cancel: &laser_device::CancellationToken,
        voice_permit: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(), (u16, serde_json::Value)> {
        if self.is_shutdown_requested() {
            return Err((
                503,
                failure(
                    "服务正在关闭，已拒绝建立新的发送任务",
                    Some(serde_json::json!({"error_code": "host_shutting_down"})),
                ),
            ));
        }
        if voice_permit.is_some_and(|permit| !permit.load(Ordering::Acquire)) {
            return Err((
                403,
                failure(
                    "语音设备授权已撤销，未开始加工",
                    Some(serde_json::json!({"error_code":"voice_session_revoked"})),
                ),
            ));
        }
        if cancel.is_cancelled() {
            return Err((
                409,
                failure(
                    "任务已在启动前取消，未开始发送",
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            ));
        }
        if plan.start_from_line > 0 && plan.is_offline_sd {
            return Err((
                400,
                failure(
                    "SD 脱机作业由控制器整文件执行，不支持按行断点续雕，请重新发起确认发送",
                    Some(serde_json::json!({"error_code": "workflow_not_resumable"})),
                ),
            ));
        }
        let bench_state = crate::process_trace::current_bench_state();
        self.check_bench_motion_allowed(bench_state)
            .map_err(crate::access::BenchMotionRejection::into_http_error)?;
        Ok(())
    }

    fn verify_send_after_preflight(
        &self,
        device: &mut SharedDeviceConnection,
        plan: &SendLaunchPlan,
        object: &serde_json::Map<String, serde_json::Value>,
        cancel: &laser_device::CancellationToken,
        estop_epoch: u64,
        voice_permit: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(), (u16, serde_json::Value)> {
        match self.preflight_query_and_register_identity(device, &plan.spec, cancel, estop_epoch) {
            crate::machine_registry::PreflightIdentityOutcome::Ok => {
                // 读完身份后名册已反映这台真实机器（含同址换机），按实际目标再核对一次预览绑定的机器
                if let Some(binding) = object.get(crate::materials::PREVIEW_MACHINE_BINDING_KEY) {
                    let bound = serde_json::json!({ "artifacts": { "machine_binding": binding } });
                    self.verify_preview_machine_binding(&bound, &plan.spec)?;
                }
            }
            crate::machine_registry::PreflightIdentityOutcome::Cancelled => {
                return Err((
                    409,
                    failure(
                        "预检读取机器身份期间收到急停/取消，未启动发送线程",
                        Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                    ),
                ));
            }
            crate::machine_registry::PreflightIdentityOutcome::NotReady(msg) => {
                return Err((
                    400,
                    failure(
                        msg,
                        Some(serde_json::json!({"error_code": "device_not_ready"})),
                    ),
                ));
            }
        }
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, &plan.target)
                != estop_epoch
        {
            cancel.cancel();
            return Err((
                409,
                failure(
                    "预检完成前收到急停/取消，未启动发送线程",
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            ));
        }
        if voice_permit.is_some_and(|permit| !permit.load(Ordering::Acquire)) {
            return Err((
                403,
                failure(
                    "预检期间设备授权已撤销，未开始加工",
                    Some(serde_json::json!({"error_code":"voice_session_revoked"})),
                ),
            ));
        }
        if self.is_shutdown_requested() {
            return Err((
                503,
                failure(
                    "服务正在关闭，已终止启动",
                    Some(serde_json::json!({"error_code": "host_shutting_down"})),
                ),
            ));
        }
        Ok(())
    }
}
