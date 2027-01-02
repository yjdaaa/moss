use super::super::*;

/// 界面随急停带来的“启动时要自动连接的那台”。认不出来就当没带，绝不因此拒绝急停。
fn startup_candidate(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Option<StartupCandidate> {
    let candidate = object.get("startup_candidate")?.as_object()?;
    // 只报“打开了多久”，不比两端的时钟；没报就当很早打开的
    let opened_at = candidate
        .get("opened_ms_ago")
        .and_then(serde_json::Value::as_u64)
        .and_then(|ms| std::time::Instant::now().checked_sub(std::time::Duration::from_millis(ms)));
    let args: laser_contracts::LaserSafeActionArgs = {
        let mut candidate = candidate.clone();
        candidate.insert("action".into(), "emergency_stop".into());
        serde_json::from_value(serde_json::Value::Object(candidate)).ok()?
    };
    if !crate::estop::names_a_machine(&args) {
        return None;
    }
    let spec = laser_tools::resolve_connection_spec(
        args.port.as_deref(),
        args.host.as_deref(),
        args.baudrate,
        args.telnet_port,
        args.connection_mode.as_deref(),
    )
    .ok()?;
    Some(StartupCandidate { spec, opened_at })
}

impl ApiService {
    pub(super) fn route_device(
        &self,
        method: &str,
        route: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
        short_job_watch: Option<&std::sync::Arc<ShortJobWatch>>,
    ) -> Option<Vec<u8>> {
        if method != "POST" {
            return None;
        }
        match route {
            "/api/device/pointer-fire" => Some(self.handle_pointer_fire(body, ctx)),
            "/api/registration/read-position" | "/api/registration/preview" => {
                Some(self.handle_registration_route(route, body, ctx))
            }
            "/api/safe-action" => Some(self.handle_safe_action_route(body, ctx)),
            "/api/connection/check" => Some(self.handle_connection_check(body, ctx)),
            "/api/connection/disconnect" => Some(self.handle_connection_disconnect(body, ctx)),
            "/api/connection/presence" => Some(self.handle_connection_presence(body, ctx)),
            "/api/device/framing" => Some(self.handle_device_framing(body, ctx, short_job_watch)),
            "/api/device/link-check" => Some(self.handle_link_check(body, ctx)),
            _ => None,
        }
    }

    fn handle_link_check(&self, body: &[u8], ctx: &laser_contracts::CallerContext) -> Vec<u8> {
        if self.is_shutdown_requested() {
            return http_json(
                503,
                failure(
                    "服务正在关闭，已拒绝测通信速度",
                    Some(serde_json::json!({"error_code": "host_shutting_down"})),
                ),
            );
        }
        let mut object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        strip_identity_fields(&mut object);
        self.run_link_check(&object, ctx)
    }

    fn handle_pointer_fire(&self, body: &[u8], ctx: &laser_contracts::CallerContext) -> Vec<u8> {
        if self.is_shutdown_requested() {
            return http_json(
                503,
                failure(
                    "服务正在关闭，已拒绝点射操作",
                    Some(serde_json::json!({"error_code": "host_shutting_down"})),
                ),
            );
        }
        let mut object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        strip_identity_fields(&mut object);
        self.run_pointer_fire(&object, ctx)
    }

    fn handle_safe_action_route(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        let mut object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        strip_identity_fields(&mut object);
        if !matches!(ctx, laser_contracts::CallerContext::Approval { .. }) {
            object.remove("override_job_id");
        }
        let mut args: laser_contracts::LaserSafeActionArgs =
            match serde_json::from_value(serde_json::Value::Object(object.clone())) {
                Ok(a) => a,
                Err(e) => return http_json(400, failure(format!("参数解析失败: {e}"), None)),
            };
        if args.action.trim().eq_ignore_ascii_case("unlock")
            && object.contains_key("unlock_token")
            && args.unlock_token.is_none()
        {
            return http_json(400, failure("解除报警凭证不能为空", None));
        }
        if self.is_shutdown_requested()
            && !laser_contracts::is_safe_action_stop_or_halt(&args.action)
        {
            return http_json(
                503,
                failure(
                    "服务正在关闭，已拒绝新的设备安全动作",
                    Some(serde_json::json!({"error_code": "host_shutting_down"})),
                ),
            );
        }
        // 继续走边框（2026-11-18）：先确认、找到正在走的那次边框，再建审批或执行——
        // 没有边框在走、未确认都不建废审批；审批绑定这次作业的 job_id 与它的设备连接
        if args.action.trim().eq_ignore_ascii_case("resume")
            && !matches!(ctx, laser_contracts::CallerContext::Approval { .. })
        {
            if let Err(response) = self.bind_framing_resume(&mut object) {
                return response;
            }
            args = match serde_json::from_value(serde_json::Value::Object(object.clone())) {
                Ok(a) => a,
                Err(e) => return http_json(400, failure(format!("参数解析失败: {e}"), None)),
            };
        }
        // 严格模式下的 R3 倍率提高动作（2026-11-27，技术书 r73）：
        // 申请创建审批前先校验命中正在运行的任务并绑定原任务与连接，无运行中任务不建废审批；
        // 批准重放时仍由 handle_safe_action_with_override_job 按执行当刻状态重新校验。
        let action_lower = args.action.trim().to_ascii_lowercase();
        let is_override_action =
            laser_tools::realtime_action(&action_lower).is_some_and(|rt| !rt.alters_alarm_state);
        if is_override_action
            && laser_contracts::safe_action_requires_approval(&args.action)
            && self.strict_mode()
            && laser_contracts::ApprovalSource::from_caller(ctx).is_some()
        {
            if let Err(response) = self.bind_live_override_for_approval(&args, &mut object) {
                return response;
            }
            args = match serde_json::from_value(serde_json::Value::Object(object.clone())) {
                Ok(a) => a,
                Err(e) => return http_json(400, failure(format!("参数解析失败: {e}"), None)),
            };
        }
        // r99 ①：设备已断开时，非桌面手动调用方不得使用记住的连接发起需打开新连接的 R3 安全动作（也不生成废审批）
        if !laser_contracts::is_safe_action_stop_or_halt(&args.action)
            && !action_lower.eq("laser_off")
            && !action_lower.eq("resume")
            && !is_override_action
            && !action_lower.eq("status")
            && args.dry_run != Some(true)
            && self.should_block_disconnected_non_workbench(&object, ctx)
        {
            return http_json(
                409,
                serde_json::json!({
                    "success": false,
                    "result": crate::connection::DISCONNECTED_NON_WORKBENCH_MSG,
                    "detail": "laser_not_connected",
                }),
            );
        }
        // 严格模式检查点（技术书 §6.2）：只对 R3 动作；急停、软复位、关激光、降低倍率永不追加条件（A-27）
        let mut authority = approval::R3Authority::Unchecked;
        if laser_contracts::safe_action_requires_approval(&args.action) {
            let action = args.action.trim().to_owned();
            let facts = approval::safe_action_digest_facts(&object);
            let summary = safe_action_approval_summary(&action, &facts);
            authority = match self.require_r3_authority(
                ctx,
                approval::R3Action {
                    kind: laser_contracts::ApprovalKind::SafeAction,
                    target_record: &action,
                    facts,
                    request: &object,
                    summary,
                },
            ) {
                Ok(authority) => authority,
                Err((status, body)) => return http_json(status, body),
            };
            if let approval::R3Authority::Approval(record) = &authority {
                match record.connection.as_ref() {
                    Some(connection) => apply_connection_to_safe_action(&mut args, connection),
                    None => {
                        let (status, body) =
                            approval::error_response(&approval::ApprovalError::Mismatch);
                        self.finish_r3_authority(&authority, &Err((status, body.clone())), None);
                        return http_json(status, body);
                    }
                }
            }
        }
        let require_dry_run = object
            .get("require_dry_run")
            .and_then(serde_json::Value::as_bool)
            == Some(true);
        if require_dry_run
            && crate::safe_action::needs_dry_run_check(&action_lower)
            && !self.is_dry_run_active()
        {
            let err = (
                400,
                failure(
                    crate::workflow::DRY_RUN_REQUIRED_BLOCKED_MSG,
                    Some(serde_json::json!({
                        "error_code": crate::workflow::DRY_RUN_REQUIRED_BLOCKED_CODE
                    })),
                ),
            );
            self.finish_r3_authority(&authority, &Err(err.clone()), None);
            return http_json(err.0, err.1);
        }
        let job_id = object.get("job_id").and_then(serde_json::Value::as_str);
        let expected_override_job = matches!(ctx, laser_contracts::CallerContext::Approval { .. })
            .then(|| {
                object
                    .get("override_job_id")
                    .and_then(serde_json::Value::as_str)
            })
            .flatten();
        let action_name = args.action.trim().to_owned();
        let (res, machines) = if action_lower == "emergency_stop"
            && job_id.is_none()
            && !crate::estop::names_a_machine(&args)
        {
            let reply = self.stop_without_target(&args, ctx, startup_candidate(&object));
            (reply.result, Some(reply.machines))
        } else {
            let res = self.handle_safe_action_with_override_job(
                &args,
                ctx,
                job_id,
                expected_override_job,
                require_dry_run,
            );
            (res, None)
        };
        if action_name == "emergency_stop" {
            self.emit_event(if res.success {
                LaserEvent {
                    level: LaserEventLevel::Warn,
                    text: format!("已发出急停（0x18）：{}", res.result),
                    hint: Some("0x18 只是软件复位请求：到设备旁确认机器已停、激光已灭".to_owned()),
                    detail: None,
                }
            } else {
                LaserEvent {
                    level: LaserEventLevel::Error,
                    text: format!("急停没有发出：{}", res.result),
                    hint: Some("立刻按设备上的物理急停或断电".to_owned()),
                    detail: res.detail.clone(),
                }
            });
        } else if !res.success && action_name != "status" {
            self.emit_event(LaserEvent {
                level: LaserEventLevel::Warn,
                text: format!("设备操作 {action_name} 没有完成：{}", res.result),
                hint: laser_failure_hint(&res.result).map(str::to_owned),
                detail: res.detail.clone(),
            });
        }
        if !res.success
            && let Some(rejection) = res
                .detail
                .as_deref()
                .and_then(crate::access::BenchMotionRejection::from_code)
        {
            let (status, body) = rejection.into_http_error();
            self.finish_r3_authority(&authority, &Err((status, body.clone())), None);
            return http_json(status, body);
        }
        if !res.success && res.detail.as_deref() == Some("state_changed") {
            let body = failure(
                res.result,
                Some(serde_json::json!({"error_code":"state_changed"})),
            );
            self.finish_r3_authority(&authority, &Err((409, body.clone())), None);
            return http_json(409, body);
        }
        let outcome: Result<serde_json::Value, (u16, serde_json::Value)> = if res.success {
            Ok(serde_json::Value::Null)
        } else {
            let detail = res
                .detail
                .as_ref()
                .map(|code| serde_json::json!({ "error_code": code }));
            Err((400, failure(res.result.clone(), detail)))
        };
        self.finish_r3_authority(&authority, &outcome, None);
        // 锁存失败与入口拒绝共用 detail.error_code，其余动作保留原有字符串 detail。
        if res.detail.as_deref() == Some(crate::workflow::DRY_RUN_REQUIRED_BLOCKED_CODE)
            && let Err((status, body)) = outcome
        {
            return http_json(status, body);
        }
        let mut reply = serde_json::json!({
            "success": res.success,
            "result": res.result,
            "detail": res.detail,
        });
        if let Some(machines) = machines {
            reply["targets"] = machines
                .iter()
                .map(|machine| {
                    serde_json::json!({
                        "target": machine.target,
                        "sent": machine.sent,
                        "message": machine.message,
                    })
                })
                .collect();
        }
        http_json(if res.success { 200 } else { 400 }, reply)
    }

    fn handle_connection_check(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        let object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        let is_workbench = self.is_manual_workbench_caller(ctx);
        if self.should_block_disconnected_non_workbench(&object, ctx) {
            return http_json(
                200,
                success(serde_json::json!({
                    "connected": false,
                    "serial_connected": false,
                    "network_connected": false,
                    "selected_mode": serde_json::Value::Null,
                    "fallback_used": false,
                    "error_code": "laser_not_connected",
                    "summary": crate::connection::DISCONNECTED_NON_WORKBENCH_MSG,
                    "attempts": [],
                })),
            );
        }
        // 工作台显式切换连接目标发起探测时，先清掉旧目标的连通态，防止未连通新目标沿用旧标记
        if is_workbench && let Some(req_target) = self.explicit_target_key_for_request(&object) {
            self.clear_laser_connected_if_different_target(&req_target);
        }
        let retain_session = is_workbench && !self.has_custom_transport_factory;
        let (mut result, verdict) = self.probe_connections(&object, retain_session);
        let summary = result["summary"].as_str().unwrap_or("").to_owned();
        if result["connected"].as_bool() == Some(true) {
            // 握手成功但有配置提醒（off_on_alarm、verbose_errors、$10 等）时记为警告
            let warned = summary.contains("建议");
            self.emit_event(LaserEvent {
                level: if warned {
                    LaserEventLevel::Warn
                } else {
                    LaserEventLevel::Info
                },
                text: format!("握手探测成功：{summary}"),
                hint: warned.then(|| "按摘要里的建议改好控制器配置后重启控制器".to_owned()),
                detail: None,
            });
        } else {
            self.emit_event(LaserEvent {
                level: LaserEventLevel::Warn,
                text: format!("连接雕刻机失败：{summary}"),
                hint: Some(
                    laser_failure_hint(&summary)
                        .unwrap_or(
                            "确认雕刻机已开机，IP / 端口或串口与波特率填写正确后再点“握手探测”",
                        )
                        .to_owned(),
                ),
                detail: Some(result["attempts"].to_string()),
            });
        }
        // n73 / r66 / r79 / r81：工作台仅在明确连上 / 明确连不上时更新本进程激光连通态，
        // Active / Busy / Uncertain 保持原值（命中另一台目标时按切换清掉旧标记）；握手成功时记下连接与固件行程。
        if is_workbench {
            match verdict {
                crate::connection::ConnectionProbeVerdict::Connected {
                    spec,
                    deferred_handshake,
                    session,
                    identity,
                    short_io,
                } => {
                    self.set_laser_connected_spec_with_deferred(&spec, deferred_handshake);
                    self.park_probed_session(session, short_io);
                    self.notify_background_guardian();
                    if !deferred_handshake {
                        self.remember_verified_connection_with_capabilities(
                            &spec,
                            result.get("machine_limits"),
                            result.get("capabilities").and_then(|c| c.get("air_assist")),
                        );
                        if let Some(ref id) = identity
                            && let Some(reg) =
                                self.register_machine_on_handshake_detailed(&spec, id)
                            && let Some(map) = result.as_object_mut()
                        {
                            map.insert("machine".into(), reg.machine.to_json());
                            if reg.machine_swapped {
                                map.insert("machine_swapped".into(), serde_json::json!(true));
                                map.insert(
                                    "profile_cleared".into(),
                                    serde_json::json!(reg.profile_cleared),
                                );
                                map.insert("machine_profiles".into(), self.machine_profiles_json());
                                if let Some(notice) = reg.swap_notice() {
                                    self.emit_event(LaserEvent {
                                        level: LaserEventLevel::Warn,
                                        text: notice.clone(),
                                        hint: Some(
                                            "手填行程、加速度与扫描偏移已清零，请按新机器固件行程与实测重新校准"
                                                .to_owned(),
                                        ),
                                        detail: None,
                                    });
                                    map.insert(
                                        "machine_swap_notice".into(),
                                        serde_json::json!(notice),
                                    );
                                }
                            }
                        }
                    } else if let Some(machine) = self.machine_summary_for_target(&spec.describe())
                        && let Some(map) = result.as_object_mut()
                    {
                        map.insert("machine".into(), machine.to_json());
                    }
                }
                crate::connection::ConnectionProbeVerdict::Disconnected => {
                    self.set_laser_connected(false);
                }
                crate::connection::ConnectionProbeVerdict::Indeterminate { target_key } => {
                    if let Some(key) = target_key {
                        self.clear_laser_connected_if_different_target(&key);
                    }
                }
            }
        } else if let crate::connection::ConnectionProbeVerdict::Connected { spec, .. } = verdict
            && let Some(machine) = self.machine_summary_for_target(&spec.describe())
            && let Some(map) = result.as_object_mut()
        {
            map.insert("machine".into(), machine.to_json());
        }
        http_json(200, success(result))
    }

    fn handle_connection_disconnect(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        if !self.is_manual_workbench_caller(ctx) {
            return http_json(
                403,
                failure(
                    "仅允许在工作台手动断开设备连接",
                    Some(serde_json::json!({"error_code": "connection_control_not_allowed"})),
                ),
            );
        }
        if !body.iter().all(u8::is_ascii_whitespace)
            && let Err(error) = parse_json_object(body, 16 * 1024)
        {
            return http_json(400, failure(error, None));
        }
        let snapshot = self.connected_target_snapshot();
        let busy_workflow = match snapshot.as_ref().and_then(|s| s.spec.as_ref()) {
            Some(spec) => self.target_inflight_workflow(&spec.canonical_target_key()),
            None => self
                .active_jobs
                .lock()
                .ok()
                .and_then(|jobs| jobs.values().next().map(|j| j.workflow_id.clone()))
                .or_else(|| {
                    self.uncertain_jobs
                        .lock()
                        .ok()
                        .and_then(|jobs| jobs.values().next().map(|j| j.workflow_id.clone()))
                })
                .or_else(|| {
                    self.launching_workflows
                        .lock()
                        .ok()
                        .and_then(|state| state.active.keys().next().cloned())
                }),
        };
        if let Some(wf_id) = busy_workflow {
            return http_json(
                409,
                failure(
                    format!(
                        "设备存在进行中或待确认停止的任务 {wf_id}，请先等待完成或确认停机后再断开连接"
                    ),
                    Some(serde_json::json!({"error_code": "device_busy", "workflow_id": wf_id})),
                ),
            );
        }
        let prev_key = snapshot.map(|s| s.target_key);
        let was_connected = self.is_laser_connected();
        self.mark_user_disconnected(Some(std::time::Instant::now()));
        self.set_laser_connected(false);
        if was_connected {
            self.emit_event(LaserEvent {
                level: LaserEventLevel::Info,
                text: match prev_key.as_deref() {
                    Some(key) => format!("已断开激光雕刻机连接（{key}）"),
                    None => "已断开激光雕刻机连接".to_owned(),
                },
                hint: None,
                detail: None,
            });
        }
        http_json(
            200,
            success(serde_json::json!({
                "connected": false,
                "disconnected_target_key": prev_key,
            })),
        )
    }

    fn handle_connection_presence(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        if !self.is_manual_workbench_caller(ctx) {
            return http_json(
                403,
                failure(
                    "仅允许工作台查询设备在线状态",
                    Some(serde_json::json!({"error_code": "connection_control_not_allowed"})),
                ),
            );
        }
        if !body.iter().all(u8::is_ascii_whitespace)
            && let Err(error) = parse_json_object(body, 16 * 1024)
        {
            return http_json(400, failure(error, None));
        }
        http_json(200, success(self.check_connected_target_presence()))
    }

    fn handle_device_framing(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
        short_job_watch: Option<&std::sync::Arc<ShortJobWatch>>,
    ) -> Vec<u8> {
        if self.is_shutdown_requested() {
            return http_json(
                503,
                failure(
                    "服务正在关闭，已拒绝走边框操作",
                    Some(serde_json::json!({"error_code": "host_shutting_down"})),
                ),
            );
        }
        let mut object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        strip_identity_fields(&mut object);
        self.framing_with_authority(object, ctx, short_job_watch)
    }
}
