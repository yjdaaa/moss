use super::super::*;

impl ApiService {
    pub(crate) fn compute_pending_approval_sig<E>(
        is_desktop: bool,
        query: Option<Result<Vec<laser_contracts::ApprovalRecord>, E>>,
    ) -> Option<String> {
        if !is_desktop {
            return None;
        }
        match query {
            // 没有挂载审批服务时确定不存在待批准请求，返回空串让桌面端跳过空转轮询；
            // 有审批服务但查询失败时返回 None（JSON null），让前端保持每轮照常拉取而非静默停摆。
            None => Some(String::new()),
            Some(Ok(records)) => Some(
                records
                    .iter()
                    .map(|r| r.approval_id.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            Some(Err(_)) => None,
        }
    }

    pub(crate) fn compute_ai_preview_sig<E>(
        is_desktop: bool,
        query: Result<Vec<laser_runtime::StoredRecord>, E>,
    ) -> Option<String> {
        if !is_desktop {
            return None;
        }
        let records = query.ok()?;
        Some(
            records
                .iter()
                .filter_map(|rec| {
                    let origin = rec.payload.get("origin").and_then(|v| v.as_str())?;
                    if !matches!(origin, "voice" | "mcp_bridge" | "gateway") {
                        return None;
                    }
                    let status = rec
                        .status
                        .as_deref()
                        .or_else(|| rec.payload.get("status").and_then(|v| v.as_str()))
                        .unwrap_or("");
                    if !matches!(
                        status,
                        "preview_ready" | "preparing" | "running" | "sending"
                    ) {
                        return None;
                    }
                    Some(format!("{}:{status}", rec.id))
                })
                .collect::<Vec<_>>()
                .join(","),
        )
    }
    pub(super) fn route_system(
        &self,
        method: &str,
        path: &str,
        route: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Option<Vec<u8>> {
        match (method, route) {
            ("GET", "/api/system/lan-info") => Some(self.handle_system_lan_info(ctx)),
            ("POST", "/api/system/check-update") => {
                Some(self.handle_system_check_update(body, ctx))
            }
            ("GET", "/api/jobs/stop-targets") => Some(self.handle_jobs_stop_targets(ctx)),
            ("POST", "/api/jobs/acknowledge-stop") => {
                Some(self.handle_jobs_acknowledge_stop(body, ctx))
            }
            ("GET", "/api/system/info") => Some(self.handle_system_info(ctx)),
            ("GET", "/api/jev/status") => Some(self.handle_jev_status(ctx)),
            ("POST", "/api/jev/test") => Some(self.handle_jev_test(ctx)),
            ("POST", "/api/feedback" | "/api/jev/feedback" | "/api/feedback/accept")
            | ("GET", "/api/feedback/history") => {
                Some(self.handle_feedback_route(route, path, body, ctx.label()))
            }
            ("POST", "/api/settings") => Some(self.handle_settings_update(body, ctx)),
            ("POST", "/api/process-trace") => Some(self.handle_process_trace(body, ctx)),
            ("GET", "/v1/events") => Some(self.handle_events_sse(path)),
            ("GET", "/api/text-origin") => Some(http_json(200, success(self.text_origin_json()))),
            ("POST", "/api/text-origin") => Some(self.handle_set_text_origin(body)),
            ("GET", "/api/engrave-route") => {
                Some(http_json(200, success(self.engrave_route_json())))
            }
            ("POST", "/api/engrave-route") => Some(self.handle_set_engrave_route(body)),
            ("GET", "/api/time-calibration") => {
                Some(http_json(200, success(self.time_calibration_status())))
            }
            ("POST", "/api/time-calibration") => Some(self.handle_reset_time_calibration(body)),
            ("GET", "/api/device/link-check") => {
                Some(http_json(200, success(self.link_capacity_status())))
            }
            ("GET", "/api/machines") => Some(http_json(200, success(self.machines_status()))),
            ("POST", "/api/machines") => Some(self.handle_machines_update(body, ctx)),
            _ => None,
        }
    }

    /// 完整过程记录的状态与清空（n105 / r55）：只给桌面端，局域网与语音、接入点一律拒绝。
    fn handle_process_trace(&self, body: &[u8], ctx: &laser_contracts::CallerContext) -> Vec<u8> {
        if let Some(denied) = self.require_operator_settings_access(ctx) {
            return denied;
        }
        let object = match parse_json_object(body, 4 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        let Some(trace) = self.process_trace() else {
            return http_json(503, failure("没有运行目录，无法使用完整过程记录", None));
        };
        let trace = trace.scoped();
        match object.get("action").and_then(|v| v.as_str()) {
            Some("status") => {}
            Some("clear") => {
                if let Err(error) = trace.clear() {
                    return http_json(500, failure(format!("清空过程记录失败：{error}"), None));
                }
            }
            _ => return http_json(400, failure("action 只能是 status 或 clear", None)),
        }
        let usage = trace.usage();
        let directory = trace.directory_status();
        let disk = trace.disk_status();
        self.low_disk_cached
            .store(disk.low, std::sync::atomic::Ordering::Release);
        http_json(
            200,
            success(serde_json::json!({
                "enabled": trace.enabled(),
                "dir": directory.dir,
                "custom_dir": directory.custom_dir,
                "available": directory.available,
                "error": directory.error,
                "bytes": usage.bytes,
                "days": usage.days,
                // 0 表示永久保存（2026-12-04 起缺省永久，由语音中心“保留时长”统一设置）
                "retention_days": trace.retention_days(),
                "low_disk": disk.low,
                "free_bytes": disk.free_bytes,
            })),
        )
    }

    fn handle_system_lan_info(&self, ctx: &laser_contracts::CallerContext) -> Vec<u8> {
        // 只给电脑本机看：偏好设置“手机连接”分区显示本机局域网地址与端口
        if matches!(ctx, laser_contracts::CallerContext::Lan { .. }) {
            return http_json(403, failure("仅允许在电脑本机查看", None));
        }
        let saved_map = read_runtime_settings(self.runtime_path.as_deref());
        let saved = saved_map
            .get("lan_access")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        let static_pin_set = self
            .auth
            .as_ref()
            .map(|a| a.has_static_pin())
            .unwrap_or_else(|| {
                saved_map
                    .get("lan_static_pin_hash")
                    .and_then(|v| v.as_str())
                    .is_some()
            });
        let paired_devices_count = self
            .auth
            .as_ref()
            .map(|a| a.paired_count())
            .unwrap_or_default();
        let listening_all = matches!(self.settings.web_host.as_str(), "0.0.0.0" | "::" | "[::]");
        let port = self.get_actual_port();
        let addresses: Vec<String> = primary_lan_ipv4()
            .into_iter()
            .map(|ip| ip.to_string())
            .collect();
        http_json(
            200,
            success(serde_json::json!({
                "lan_access_saved": saved,
                "lan_access_active": listening_all,
                "web_host": self.settings.web_host,
                "port": port,
                "addresses": addresses,
                "restart_required": saved != listening_all,
                "static_pin_set": static_pin_set,
                "paired_devices_count": paired_devices_count,
            })),
        )
    }

    fn handle_system_check_update(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        if matches!(ctx, laser_contracts::CallerContext::Lan { .. }) {
            return http_json(403, failure("仅允许在电脑本机检查更新", None));
        }
        if let Some(denied) = self.require_operator_settings_access(ctx) {
            return denied;
        }
        let object = if !body.is_empty() {
            match parse_json_object(body, 16 * 1024) {
                Ok(value) => value,
                Err(error) => return http_json(400, failure(error, None)),
            }
        } else {
            serde_json::Map::new()
        };
        let saved_map = read_runtime_settings(self.runtime_path.as_deref());
        let include_prerelease = object
            .get("include_prerelease")
            .and_then(|v| v.as_bool())
            .or_else(|| saved_map.get("check_prerelease").and_then(|v| v.as_bool()))
            .unwrap_or(false);
        match check_github_release_update(
            current_moss_version(),
            include_prerelease,
            DEFAULT_GITHUB_RELEASES_API,
        ) {
            Ok(report) => http_json(200, success(report)),
            Err(error) => http_json(502, failure(error, None)),
        }
    }

    fn can_acknowledge_stop(&self, ctx: &laser_contracts::CallerContext) -> bool {
        !matches!(
            ctx,
            laser_contracts::CallerContext::Voice { .. }
                | laser_contracts::CallerContext::McpBridge
                | laser_contracts::CallerContext::Approval { .. }
                | laser_contracts::CallerContext::Gateway { .. }
        ) && !matches!(
            ctx,
            laser_contracts::CallerContext::Lan { pairing_id } if pairing_id.is_empty()
        ) && !(self.desktop_session.get().is_some()
            && matches!(ctx, laser_contracts::CallerContext::Loopback))
    }

    fn handle_jobs_stop_targets(&self, ctx: &laser_contracts::CallerContext) -> Vec<u8> {
        // 顶栏急停不依赖 React 页面的生命周期，从后端读取精确任务和原连接目标。
        let Ok(running) = self.active_jobs.lock() else {
            return http_json(500, failure("设备任务表不可用", None));
        };
        let Ok(uncertain) = self.uncertain_jobs.lock() else {
            return http_json(500, failure("待确认停止任务表不可用", None));
        };
        let Ok(air_alerts) = self.manual_air_off_alerts.lock() else {
            return http_json(500, failure("手动关气泵提醒表不可用", None));
        };
        let mut targets = std::collections::BTreeMap::<String, serde_json::Value>::new();
        for (id, job) in uncertain.iter() {
            let mut entry =
                serde_json::json!({"job_id": id, "target": job.target, "state": "unknown"});
            if let Some(map) = entry.as_object_mut() {
                if job.uses_air_assist {
                    map.insert("air_assist_used".into(), serde_json::json!(true));
                }
                if job.manual_air_off_required() {
                    map.insert(
                        "air_assist_manual_off_required".into(),
                        serde_json::json!(true),
                    );
                    map.insert(
                        "manual_air_off_hint".into(),
                        serde_json::json!(crate::jobs::MANUAL_AIR_OFF_HINT),
                    );
                }
            }
            targets.insert(id.clone(), entry);
        }
        let manual_air_off_alerts: Vec<serde_json::Value> = air_alerts
            .values()
            .map(|alert| {
                serde_json::json!({
                    "job_id": alert.job_id,
                    "target": alert.target,
                    "manual_air_off_hint": alert.hint,
                    "created_at": alert.created_at,
                })
            })
            .collect();
        drop(air_alerts);
        for (id, job) in running.iter() {
            // 进度浮层（2026-11-02）：顶栏急停只用 job_id / state，这里额外带上只读进度字段
            // （workflow_id、phase、lines_sent、total_lines、elapsed_ms、mode），供全局浮层显示；
            // 只读查询，不改变门禁、不触发任何设备写入。
            let mut live = job.live_send_result();
            if let Some(map) = live.as_object_mut() {
                map.insert("job_id".into(), serde_json::json!(id));
                map.insert("workflow_id".into(), serde_json::json!(job.workflow_id));
                map.insert("state".into(), serde_json::json!("running"));
            }
            targets.insert(id.clone(), live);
        }
        http_json(
            200,
            success(serde_json::json!({
                "jobs": targets.into_values().collect::<Vec<_>>(),
                "air_assist_manual_off_required": !manual_air_off_alerts.is_empty(),
                "manual_air_off_alerts": manual_air_off_alerts,
                "can_acknowledge_stop": self.can_acknowledge_stop(ctx),
            })),
        )
    }

    fn handle_jobs_acknowledge_stop(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        if !self.can_acknowledge_stop(ctx) {
            return http_json(
                403,
                failure(
                    "必须在界面由操作者现场核实后确认停机",
                    Some(serde_json::json!({ "error_code": "operator_confirmation_required" })),
                ),
            );
        }
        let object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        let job_id = object
            .get("job_id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let confirmed = parse_bool(object.get("confirmed"), false);
        let (Some(id), true) = (job_id, confirmed) else {
            return http_json(
                400,
                failure(
                    "请同时提供非空 job_id 与 confirmed=true 确认已现场核实停机",
                    None,
                ),
            );
        };
        let dropped_job = {
            let Ok(mut uncertain) = self.uncertain_jobs.lock() else {
                return http_json(500, failure("待确认停止任务表不可用", None));
            };
            uncertain.remove(id)
        };
        let air_off_acknowledged = {
            let Ok(mut air_alerts) = self.manual_air_off_alerts.lock() else {
                return http_json(500, failure("手动关气泵提醒表不可用", None));
            };
            let before = air_alerts.len();
            air_alerts.retain(|target, alert| {
                alert.job_id != id
                    && !dropped_job.as_ref().is_some_and(|job| {
                        laser_device::targets_match_canonical(&job.target, target)
                    })
            });
            air_alerts.len() != before
        };
        let removed = dropped_job.is_some();
        drop(dropped_job);
        http_json(
            200,
            success(serde_json::json!({
                "acknowledged": removed || air_off_acknowledged,
                "air_off_acknowledged": air_off_acknowledged,
            })),
        )
    }

    fn handle_system_info(&self, ctx: &laser_contracts::CallerContext) -> Vec<u8> {
        let actual = self.get_actual_port();
        let saved_settings = self.read_runtime_settings_cached();
        let preferred_from_file = saved_settings
            .get("web_port")
            .and_then(|p| p.as_u64())
            .map(|p| p as u16);
        let preferred = preferred_from_file.unwrap_or(self.settings.web_port);
        // 2026-11-07 用户决定：启动自动检查更新默认开启，其他用户安装后打开即自动检查并可在软件内更新；
        // 用户在偏好设置中取消勾选后写入 settings.json 的 auto_check_update=false。
        let auto_check_update = saved_settings
            .get("auto_check_update")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let check_prerelease = saved_settings
            .get("check_prerelease")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        // n105 / r55：完整过程记录；2026-12-04（n213）起未设置时默认开启，显式 false 才关闭。
        // 优先读 ProcessTrace 当前生效开关（settings.json 损坏时沿用上次值或安全关闭），无实例时按相同严格规则回退；
        // 目录与占用只经 /api/process-trace（仅桌面）给出
        let process_trace_enabled = match self.process_trace() {
            Some(trace) => trace.enabled(),
            None => self.runtime_path.as_deref().is_some_and(|dir| {
                laser_runtime::process_trace::read_settings_or_safe_default(dir).0
            }),
        };

        let mcp_endpoint = configured_mcp_endpoint(&saved_settings);
        let telemetry = self.mcp_telemetry.snapshot();
        let include_mcp_details = !matches!(
            ctx,
            laser_contracts::CallerContext::Lan { pairing_id } if pairing_id.is_empty()
        );
        // 严格模式下接入点不列出永不开放的 R4 工具（与 laser_mcp::tools_list_for 一致）
        // 用户关闭的工具同样不列出（NV8）
        let tools_count = laser_tools::ToolCatalog::from_environment()
            .specs()
            .iter()
            .filter(|spec| !(self.strict_mode() && laser_contracts::tool_never_exposed(spec.name)))
            .filter(|spec| !self.tool_disabled(spec.name))
            .count();
        let dry_run = self.dry_run_snapshot();
        // 未鉴权局域网访问不暴露含串口号 / 控制器 IP 的机器档案键
        let machine_profiles = if include_mcp_details {
            self.machine_profiles_json()
        } else {
            serde_json::json!({ "targets": {} })
        };
        let verified_target_key = if include_mcp_details {
            self.verified_connection_target_key()
        } else {
            None
        };
        let verified_capabilities = if include_mcp_details {
            self.verified_connection_capabilities_json()
        } else {
            None
        };
        if include_mcp_details
            && self.is_laser_connected()
            && let Some(state) = self.connected_target_snapshot()
            && let Some(spec) = state.spec.as_ref()
            && self.target_inflight_connection_lost(&spec.canonical_target_key())
        {
            let _ = self.record_laser_connection_lost(
                &state.target_key,
                "任务运行或停机确认期间设备连接已中断".to_owned(),
            );
        }
        let laser_connected = if include_mcp_details {
            self.is_laser_connected()
        } else {
            false
        };
        let laser_connected_target_key = if include_mcp_details {
            self.laser_connected_target_key()
        } else {
            None
        };
        let last_disconnect = if include_mcp_details && !laser_connected {
            self.last_laser_disconnect()
        } else {
            None
        };
        let laser_live_status = self.current_laser_live_status_json(!include_mcp_details);
        let active_job_count = if include_mcp_details {
            let running_len = self.active_jobs.lock().map(|g| g.len()).unwrap_or(0);
            let uncertain_len = self.uncertain_jobs.lock().map(|g| g.len()).unwrap_or(0);
            Some(running_len + uncertain_len)
        } else {
            None
        };
        let is_desktop = matches!(ctx, laser_contracts::CallerContext::Desktop);
        let process_trace_low_disk = if is_desktop {
            self.is_process_trace_low_disk()
        } else {
            None
        };
        let pending_approval_sig = Self::compute_pending_approval_sig(
            is_desktop,
            self.approvals.as_ref().map(|svc| {
                svc.list_active_readonly(Some(laser_contracts::ApprovalStatus::Pending), 50)
            }),
        );
        let ai_preview_sig = self.with_effective_store(|store| {
            Self::compute_ai_preview_sig(
                is_desktop,
                store.list_recent(laser_runtime::RecordKind::Workflow, 15),
            )
        });
        let material_write_generation = if include_mcp_details {
            Some(materials::combined_material_write_generation())
        } else {
            None
        };
        http_json(
            200,
            success(serde_json::json!({
                "version": current_moss_version(),
                "auto_check_update": auto_check_update,
                "check_prerelease": check_prerelease,
                "process_trace_enabled": process_trace_enabled,
                "process_trace_low_disk": process_trace_low_disk,
                "laser_dry_run_enabled": dry_run.enabled,
                "dry_run_max_feed_mm_min": dry_run.max_feed_mm_min,
                "laser_dry_run_effective_max_feed_mm_min": dry_run.effective_max_feed_mm_min,
                "laser_dry_run_remaining_seconds": dry_run.remaining_seconds,
                "laser_dry_run_expires_at": dry_run.expires_at,
                "laser_dry_run_ttl_seconds": laser_device::DRY_RUN_TTL_SECS,
                "machine_profiles": machine_profiles,
                "laser_framing_shape": self.framing_shape().as_str(),
                "laser_engrave_route": self.engrave_route().as_str(),
                "laser_text_origin": self.text_origin().as_str(),
                "verified_connection_target_key": verified_target_key,
                "verified_connection_capabilities": verified_capabilities,
                "laser_connected": laser_connected,
                "laser_connected_target_key": laser_connected_target_key,
                "laser_live_status": laser_live_status,
                "laser_disconnect_target_key": last_disconnect.as_ref().map(|d| d.target_key.as_str()),
                "laser_disconnect_reason": last_disconnect.as_ref().map(|d| d.summary.as_str()),
                "laser_disconnect_at_ms": last_disconnect.as_ref().map(|d| d.at_ms),
                "active_job_count": active_job_count,
                "pending_approval_sig": pending_approval_sig,
                "ai_preview_sig": ai_preview_sig,
                "material_write_generation": material_write_generation,
                "actual_port": actual,
                "preferred_port": preferred,
                "is_fallback": actual != preferred,
                "web_host": self.settings.web_host,
                "can_edit_operator_settings": self.require_operator_settings_access(ctx).is_none(),
                "can_write_reference_data": !matches!(ctx, laser_contracts::CallerContext::Lan { .. }),
                "can_acknowledge_stop": self.can_acknowledge_stop(ctx),
                "mcp": mcp_status_json(mcp_endpoint.as_deref(), &telemetry, tools_count, include_mcp_details),
                // 链路模式来自 settings.json 的 voice.mode（语音中心写入）；设备会话数由桌面端内置语音服务
                // 上报，官方链路或未知时为 null（技术书 §9.4.5）
                "voice": voice_status_json(&saved_settings, self.voice_telemetry.as_ref())
            })),
        )
    }

    pub(crate) fn read_runtime_settings_strict(
        &self,
    ) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        let Some(root) = self.runtime_path.as_deref() else {
            return Ok(serde_json::Map::new());
        };
        let path = laser_runtime::settings_store::settings_path(root);
        laser_runtime::settings_store::read_checked(&path)
    }

    fn resolve_jev_feedback(
        &self,
        settings: &serde_json::Map<String, serde_json::Value>,
        db: Option<&laser_runtime::RuntimeDb>,
        forbid_self_ports: &[u16],
    ) -> Result<laser_runtime::jev_feedback::JevFeedbackConfig, String> {
        laser_runtime::jev_feedback::resolve_jev_feedback_config_in_runtime_dir_with_ports(
            settings,
            db,
            self.runtime_path.as_deref(),
            forbid_self_ports,
        )
        .map_err(|error| format!("{error:?}"))
    }

    fn handle_jev_status(&self, ctx: &laser_contracts::CallerContext) -> Vec<u8> {
        let settings = match self.read_runtime_settings_strict() {
            Ok(map) => map,
            Err(error) => return http_json(500, failure(error, None)),
        };
        let forbid_ports = self.self_forbid_loopback_ports();
        let resolved = match self.runtime_db.as_ref() {
            Some(db) => match db
                .lock()
                .map_err(|_| "运行时数据库锁失败".to_owned())
                .and_then(|db| self.resolve_jev_feedback(&settings, Some(&db), &forbid_ports))
            {
                Ok(value) => value,
                Err(error) => return http_json(500, failure(error, None)),
            },
            None => match self.resolve_jev_feedback(&settings, None, &forbid_ports) {
                Ok(value) => value,
                Err(error) => return http_json(500, failure(error, None)),
            },
        };
        let (key_target, _) = match feedback::jev_key_write_target(&settings) {
            Ok(pair) => pair,
            Err(error) => return http_json(500, failure(format!("{error:?}"), None)),
        };
        let show_masked = self.require_operator_settings_access(ctx).is_none()
            && resolved.key_owner != laser_runtime::jev_feedback::JevKeyOwner::Registry;
        http_json(
            200,
            success(serde_json::json!({
                "enabled": resolved.enabled,
                "endpoint": resolved.endpoint,
                "model": resolved.model,
                "provider": resolved.provider,
                "source": resolved.source.as_str(),
                "key_owner": resolved.key_owner.as_str(),
                "key_target": key_target.as_str(),
                "configured": resolved.configured,
                "masked_key": if show_masked {
                    resolved.api_key().map(mask_secret).unwrap_or_default()
                } else {
                    String::new()
                },
                "reason": resolved.unavailable_message(),
            })),
        )
    }

    fn handle_jev_test(&self, ctx: &laser_contracts::CallerContext) -> Vec<u8> {
        if let Some(denied) = self.require_operator_settings_access(ctx) {
            return denied;
        }
        let Some(db) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let settings = match self.read_runtime_settings_strict() {
            Ok(map) => map,
            Err(error) => return http_json(500, failure(error, None)),
        };
        let forbid_ports = self.self_forbid_loopback_ports();
        let resolved = match db
            .lock()
            .map_err(|_| "运行时数据库锁失败".to_owned())
            .and_then(|db| self.resolve_jev_feedback(&settings, Some(&db), &forbid_ports))
        {
            Ok(value) => value,
            Err(error) => return http_json(500, failure(error, None)),
        };
        let test_state = serde_json::json!({
            "feedback_text": "效果正常，无需调整"
        });
        let outcome = if resolved.is_local() {
            if !resolved.configured {
                return http_json(
                    404,
                    failure(
                        resolved
                            .unavailable_message()
                            .unwrap_or("本地 Jev 模型尚未下载"),
                        None,
                    ),
                );
            }
            let local_key = if resolved.source
                == laser_runtime::jev_feedback::JevFeedbackSource::RegistryLocalGateway
            {
                resolved.api_key().unwrap_or("")
            } else {
                "moss-local-laya"
            };
            feedback::call_jev_with_model(
                &resolved.endpoint,
                local_key,
                &resolved.upstream_model,
                &test_state,
            )
        } else {
            let Some(api_key) = resolved.api_key() else {
                let message = match resolved.unavailable_reason {
                    Some(
                        laser_runtime::jev_feedback::JevFeedbackUnavailableReason::CustomRelayUnsupported,
                    ) => "加工反馈只支持官方 TypeSafe / OpenRouter / 本地 Jev，请先保存官方 API Key",
                    _ => resolved
                        .unavailable_message()
                        .unwrap_or("请先保存 Jev API Key"),
                };
                return http_json(404, failure(message, None));
            };
            #[cfg(test)]
            let endpoint = self
                .jev_endpoint_override
                .as_deref()
                .filter(|_| {
                    !matches!(
                        resolved.source,
                        laser_runtime::jev_feedback::JevFeedbackSource::RegistryOpenRouter
                            | laser_runtime::jev_feedback::JevFeedbackSource::RegistryTypeSafe
                    )
                })
                .unwrap_or(resolved.endpoint.as_str());
            #[cfg(not(test))]
            let endpoint = resolved.endpoint.as_str();
            feedback::call_jev_with_model(endpoint, api_key, &resolved.upstream_model, &test_state)
        };
        match outcome {
            Ok(_) => http_json(
                200,
                success(serde_json::json!({
                    "message": if resolved.is_local() { "本地 Jev 连接正常" } else { "Jev 连接正常" },
                    "model": resolved.model,
                    "source": resolved.source.as_str(),
                })),
            ),
            Err(error) => http_json(502, failure(format!("Jev 连接失败: {error}"), None)),
        }
    }

    fn handle_settings_update(&self, body: &[u8], ctx: &laser_contracts::CallerContext) -> Vec<u8> {
        if let Some(denied) = self.require_operator_settings_access(ctx) {
            return denied;
        }
        let object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        if object.contains_key("process_trace_dir") {
            return http_json(
                400,
                failure("过程记录保存位置只能通过桌面文件夹选择框修改", None),
            );
        }
        if let Some(endpoint) = object.get("jev_endpoint")
            && !endpoint
                .as_str()
                .is_some_and(|s| s.trim().is_empty() || s.trim() == DEFAULT_JEV_ENDPOINT)
        {
            return http_json(
                400,
                failure("Jev 仅支持固定 OpenRouter Decisions 地址", None),
            );
        }
        if object.get("jev_enabled").is_some_and(|v| !v.is_boolean())
            || object.get("jev_api_key").is_some_and(|v| !v.is_string())
        {
            return http_json(
                400,
                failure("jev_enabled 必须是布尔值，jev_api_key 必须是字符串", None),
            );
        }
        let mcp_endpoint = match object.get("mcp_endpoint") {
            None => None,
            Some(serde_json::Value::String(value)) if value.trim().is_empty() => Some(None),
            Some(serde_json::Value::String(value)) => {
                let Some(normalized) = normalize_mcp_endpoint(value) else {
                    return http_json(
                        400,
                        failure(
                            "小智 MCP 端点必须是 ws:// 或 wss:// 地址，且不能包含模板占位符",
                            None,
                        ),
                    );
                };
                Some(Some(normalized))
            }
            Some(_) => return http_json(400, failure("mcp_endpoint 必须是字符串", None)),
        };
        // 先校验全部字段，再一次写入 settings.json；写不进去就报错，不能显示“已保存”
        let mut file_changes: Vec<(&str, Option<serde_json::Value>)> = Vec::new();
        if let Some(port) = object.get("web_port").and_then(|v| v.as_u64()) {
            if !(1024..=65535).contains(&port) {
                return http_json(400, failure("端口号必须在 1024 ~ 65535 之间", None));
            }
            file_changes.push(("web_port", Some(serde_json::json!(port))));
        }
        if let Some(enabled) = object.get("jev_enabled").and_then(|value| value.as_bool()) {
            file_changes.push(("jev_enabled", Some(serde_json::json!(enabled))));
        }
        if let Some(value) = object.get("lan_access") {
            let Some(enabled) = value.as_bool() else {
                return http_json(400, failure("lan_access 必须是布尔值", None));
            };
            file_changes.push(("lan_access", Some(serde_json::json!(enabled))));
        }
        if let Some(value) = object.get("auto_check_update") {
            let Some(enabled) = value.as_bool() else {
                return http_json(400, failure("auto_check_update 必须是布尔值", None));
            };
            file_changes.push(("auto_check_update", Some(serde_json::json!(enabled))));
        }
        if let Some(value) = object.get("check_prerelease") {
            let Some(enabled) = value.as_bool() else {
                return http_json(400, failure("check_prerelease 必须是布尔值", None));
            };
            file_changes.push(("check_prerelease", Some(serde_json::json!(enabled))));
        }
        let process_trace_changed = object.contains_key(laser_runtime::process_trace::SETTING_KEY);
        if let Some(value) = object.get(laser_runtime::process_trace::SETTING_KEY) {
            let Some(enabled) = value.as_bool() else {
                return http_json(400, failure("process_trace_enabled 必须是布尔值", None));
            };
            file_changes.push((
                laser_runtime::process_trace::SETTING_KEY,
                Some(serde_json::json!(enabled)),
            ));
        }
        // LB2：空跑模式开关与限速上限仅允许桌面操作者修改；带 X-Moss-Bench 头的测试脚本一律禁止开关。
        let touches_dry_run = object.contains_key("laser_dry_run_enabled")
            || object.contains_key("dry_run_max_feed_mm_min");
        if touches_dry_run && crate::process_trace::current_bench_source().is_some() {
            return http_json(
                403,
                failure(
                    "测试脚本不能开启、关闭或修改空跑模式，请在 MOSS 桌面端操作",
                    Some(serde_json::json!({"error_code": "bench_cannot_toggle_dry_run"})),
                ),
            );
        }
        let dry_run_enabled_update = match object.get("laser_dry_run_enabled") {
            None => None,
            Some(v) => match v.as_bool() {
                Some(enabled) => Some(enabled),
                None => return http_json(400, failure("laser_dry_run_enabled 必须是布尔值", None)),
            },
        };
        let dry_run_max_feed_update = match object.get("dry_run_max_feed_mm_min") {
            None => None,
            Some(v) => {
                let Some(raw) = v.as_u64().and_then(|n| u32::try_from(n).ok()) else {
                    return http_json(
                        400,
                        failure("dry_run_max_feed_mm_min 必须是 300 ~ 5000 之间的整数", None),
                    );
                };
                match laser_device::validate_dry_run_max_feed(raw) {
                    Ok(valid) => {
                        file_changes
                            .push(("dry_run_max_feed_mm_min", Some(serde_json::json!(valid))));
                        Some(valid)
                    }
                    Err(error) => return http_json(400, failure(error, None)),
                }
            }
        };
        // r79 / r81：仅拦截“从关到开”且未连接激光机；空跑已在生效时允许调整限速而不被 409 拦下
        if dry_run_enabled_update == Some(true)
            && !self.is_dry_run_active()
            && !self.is_laser_connected()
        {
            return http_json(
                409,
                failure(
                    "请先连接激光雕刻机后再开启空跑模式",
                    Some(serde_json::json!({"error_code": "laser_not_connected"})),
                ),
            );
        }
        let mut lan_static_pin_update: Option<Option<String>> = None;
        if let Some(pin_val) = object.get("lan_static_pin") {
            let Some(pin_str) = pin_val.as_str() else {
                return http_json(400, failure("lan_static_pin 必须是字符串", None));
            };
            let trimmed = pin_str.trim();
            if !trimmed.is_empty()
                && (trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_digit()))
            {
                return http_json(400, failure("自定义配对码必须是 6 位数字", None));
            }
            if self.auth.is_some() {
                lan_static_pin_update = Some((!trimmed.is_empty()).then(|| trimmed.to_owned()));
            } else {
                let hash = (!trimmed.is_empty())
                    .then(|| serde_json::Value::String(crate::sha256_hex(trimmed.as_bytes())));
                file_changes.push(("lan_static_pin_hash", hash));
            }
        }
        let lan_revoke_paired = object
            .get("lan_revoke_paired")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if lan_revoke_paired && self.auth.is_none() {
            file_changes.push(("lan_paired_tokens", None));
        }
        if let Some(endpoint) = object.get("jev_endpoint") {
            let Some(endpoint) = endpoint.as_str() else {
                return http_json(400, failure("jev_endpoint 必须是字符串", None));
            };
            let endpoint = endpoint.trim();
            if !endpoint.is_empty() && endpoint != DEFAULT_JEV_ENDPOINT {
                return http_json(
                    400,
                    failure("Jev 仅支持固定 OpenRouter Decisions 地址", None),
                );
            }
            file_changes.push((
                "jev_endpoint",
                (!endpoint.is_empty()).then(|| serde_json::json!(endpoint)),
            ));
        }
        let jev_api_key_update: Option<String> = match object.get("jev_api_key") {
            None => None,
            Some(api_key) => {
                let Some(api_key) = api_key.as_str() else {
                    return http_json(400, failure("jev_api_key 必须是字符串", None));
                };
                let trimmed = api_key.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    if self.runtime_db.is_none() {
                        return http_json(
                            503,
                            failure("运行时数据库未启用，无法保存 Jev API Key", None),
                        );
                    }
                    Some(trimmed.to_owned())
                }
            }
        };
        let jev_delete_api_key = object
            .get("jev_delete_api_key")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        let requested_jev_key_target: Option<&str> = match object.get("jev_api_key_target") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(raw)) => match raw.trim() {
                "typesafe" => Some("typesafe"),
                "openrouter" => Some("openrouter"),
                _ => {
                    return http_json(
                        400,
                        failure(
                            "jev_api_key_target 只能是 \"typesafe\" 或 \"openrouter\"",
                            None,
                        ),
                    );
                }
            },
            Some(_) => {
                return http_json(
                    400,
                    failure(
                        "jev_api_key_target 必须是字符串（\"typesafe\" 或 \"openrouter\"）",
                        None,
                    ),
                );
            }
        };
        if let Some(expected_target) = requested_jev_key_target
            && (jev_api_key_update.is_some() || jev_delete_api_key)
        {
            let pre_settings = match self.read_runtime_settings_strict() {
                Ok(s) => s,
                Err(error) => return http_json(500, failure(error, None)),
            };
            let (actual_target, _) = match feedback::jev_key_write_target(&pre_settings) {
                Ok(pair) => pair,
                Err(error) => return http_json(500, failure(format!("{error:?}"), None)),
            };
            if actual_target.as_str() != expected_target {
                return http_json(
                    409,
                    failure(
                        "密钥目标已变化，请刷新后再保存或删除",
                        Some(serde_json::json!({
                            "error_code": "jev_key_target_changed",
                            "key_target": actual_target.as_str(),
                        })),
                    ),
                );
            }
        }
        let has_mcp_setting = mcp_endpoint.is_some();
        if let Some(endpoint) = mcp_endpoint {
            file_changes.push(("mcp_endpoint", endpoint.map(serde_json::Value::String)));
        }
        // r78：机器档案（手填行程 / 手填运动参数 / 扫描偏移）与全局走边框形状校验（先算新态，写盘成功再更新内存）
        let mut next_profiles: Option<crate::machine_profiles::MachineProfileStore> = None;
        if let Some(migrate_val) = object.get("machine_profiles_migrate") {
            let Some(migrate_obj) = migrate_val.as_object() else {
                return http_json(400, failure("machine_profiles_migrate 必须是对象", None));
            };
            let mut draft = self
                .machine_profiles
                .read()
                .map(|g| g.clone())
                .unwrap_or_default();
            match draft.merge_migration(migrate_obj) {
                Ok(true) => next_profiles = Some(draft),
                Ok(false) => {}
                Err(error) => return http_json(400, failure(error, None)),
            }
        }
        if let Some(patch_val) = object.get("machine_profile_patch") {
            let Some(patch_obj) = patch_val.as_object() else {
                return http_json(400, failure("machine_profile_patch 必须是对象", None));
            };
            let mut draft = next_profiles.take().unwrap_or_else(|| {
                self.machine_profiles
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_default()
            });
            if let Err(error) = draft.apply_patch(patch_obj) {
                return http_json(400, failure(error, None));
            }
            next_profiles = Some(draft);
        }
        if let Some(ref updated_profiles) = next_profiles {
            file_changes.push((
                crate::machine_profiles::MACHINE_PROFILES_KEY,
                Some(updated_profiles.to_storage_json()),
            ));
        }
        let mut next_framing_shape: Option<crate::machine_profiles::FramingShape> = None;
        if let Some(migrate_shape) = object.get("laser_framing_shape_migrate") {
            let Some(raw) = migrate_shape.as_str() else {
                return http_json(
                    400,
                    failure("laser_framing_shape_migrate 必须是字符串", None),
                );
            };
            match crate::machine_profiles::FramingShape::parse(raw) {
                Ok(shape) => {
                    if !self.framing_shape_configured() {
                        next_framing_shape = Some(shape);
                    }
                }
                Err(error) => return http_json(400, failure(error, None)),
            }
        }
        if let Some(shape_val) = object.get("laser_framing_shape") {
            let Some(raw) = shape_val.as_str() else {
                return http_json(400, failure("laser_framing_shape 必须是字符串", None));
            };
            match crate::machine_profiles::FramingShape::parse(raw) {
                Ok(shape) => next_framing_shape = Some(shape),
                Err(error) => return http_json(400, failure(error, None)),
            }
        }
        if let Some(shape) = next_framing_shape {
            file_changes.push((
                crate::machine_profiles::FRAMING_SHAPE_KEY,
                Some(serde_json::Value::String(shape.as_str().into())),
            ));
        }
        // r81：全部校验通过后再应用空跑状态（带回滚点），若空跑状态更新失败则尚未写盘、零部分落盘；
        // 若后续写盘或持久化失败，立即回滚空跑状态且不提交内存档案/走边框形状。
        let dry_run_savepoint = self.dry_run.save_point();
        // r81：关闭空跑始终放行——即使本次请求的其他字段失败，也不把已关闭的空跑回滚成开启
        let rollback_dry_run = |point: &laser_device::DryRunSavePoint| {
            if dry_run_enabled_update != Some(false) {
                self.dry_run.restore(point.clone());
            }
        };
        let dry_run_result = match (dry_run_enabled_update, dry_run_max_feed_update) {
            (Some(true), feed) => self.dry_run.enable(feed).map(|_| ()),
            (Some(false), feed) => {
                self.dry_run.disable();
                match feed {
                    Some(f) => self.dry_run.set_max_feed(f).map(|_| ()),
                    None => Ok(()),
                }
            }
            (None, Some(feed)) => self.dry_run.set_max_feed(feed).map(|_| ()),
            (None, None) => Ok(()),
        };
        if let Err(error) = dry_run_result {
            rollback_dry_run(&dry_run_savepoint);
            return http_json(400, failure(error, None));
        }
        if let (Some(auth), Some(pin_opt)) = (self.auth.as_ref(), lan_static_pin_update.as_ref())
            && let Err(err) = auth.set_static_pin(pin_opt.as_deref())
        {
            rollback_dry_run(&dry_run_savepoint);
            return http_json(500, failure(err, None));
        }
        if lan_revoke_paired && let Some(auth) = self.auth.as_ref() {
            if let Err(err) = auth.revoke_all_tokens() {
                rollback_dry_run(&dry_run_savepoint);
                return http_json(500, failure(err, None));
            }
            // 已配对令牌撤销后立即切断正在旁观局域网摄像头的手机流（桌面端本地观看不受影响）
            self.camera_mjpeg.kick_lan_viewers();
        }
        // 纯内存测试实例无 runtime_path 时，允许机器档案与走边框形状更新内存状态；其他落盘设置沿用原错处理
        let only_profile_or_framing = !file_changes.is_empty()
            && file_changes.iter().all(|(k, _)| {
                *k == crate::machine_profiles::MACHINE_PROFILES_KEY
                    || *k == crate::machine_profiles::FRAMING_SHAPE_KEY
            });
        if !file_changes.is_empty() && !(self.runtime_path.is_none() && only_profile_or_framing) {
            let written = update_runtime_settings(self.runtime_path.as_deref(), |current| {
                for (key, value) in file_changes {
                    match value {
                        Some(value) => current.insert(key.to_owned(), value),
                        None => current.remove(key),
                    };
                }
            });
            if let Err(error) = written {
                rollback_dry_run(&dry_run_savepoint);
                return http_json(
                    500,
                    failure(
                        format!("设置没有保存：{error}"),
                        Some(serde_json::json!({"error_code": "settings_write_failed"})),
                    ),
                );
            }
            if process_trace_changed && let Some(trace) = self.process_trace() {
                trace.invalidate();
            }
            self.invalidate_runtime_settings_cache();
        }
        if let Some(api_key) = jev_api_key_update
            && let Some(db) = self.runtime_db.as_ref()
        {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_secs_f64())
                .unwrap_or(0.0);
            let current_settings = match self.read_runtime_settings_strict() {
                Ok(s) => s,
                Err(error) => {
                    rollback_dry_run(&dry_run_savepoint);
                    return http_json(500, failure(error, None));
                }
            };
            let (write_target, jev_profiles) =
                match feedback::jev_key_write_target(&current_settings) {
                    Ok(pair) => pair,
                    Err(error) => {
                        rollback_dry_run(&dry_run_savepoint);
                        return http_json(500, failure(format!("{error:?}"), None));
                    }
                };
            if let Some(expected_target) = requested_jev_key_target
                && write_target.as_str() != expected_target
            {
                rollback_dry_run(&dry_run_savepoint);
                return http_json(
                    409,
                    failure(
                        "密钥目标已变化，请刷新后再保存或删除",
                        Some(serde_json::json!({
                            "error_code": "jev_key_target_changed",
                            "key_target": write_target.as_str(),
                        })),
                    ),
                );
            }
            if let Err(error) = db
                .lock()
                .map_err(|_| "运行时数据库锁失败".to_owned())
                .and_then(|db| {
                    let old_key = db
                        .get_secret(JEV_API_KEY_SECRET)
                        .map_err(|error| format!("{error:?}"))?
                        .filter(|v| !v.trim().is_empty());
                    let mut changes = Vec::new();
                    match &write_target {
                        feedback::JevKeyWriteTarget::TypeSafe(pid) => {
                            // TypeSafe 密钥只存 voice.jev.profile.<id>，绝不写入 OpenRouter 专属的 jev_api_key
                            changes.push((format!("voice.jev.profile.{pid}"), Some(api_key)));
                        }
                        feedback::JevKeyWriteTarget::OpenRouter(active_or_id) => {
                            // 单一不变量：jev_api_key 永远只属于 OpenRouter
                            changes.push((JEV_API_KEY_SECRET.to_owned(), Some(api_key.clone())));
                            if jev_profiles.is_empty() {
                                let default_prof_key = "voice.jev.profile.default".to_owned();
                                if db
                                    .get_secret(&default_prof_key)
                                    .map_err(|error| format!("{error:?}"))?
                                    .is_some()
                                {
                                    changes.push((default_prof_key, Some(api_key.clone())));
                                }
                            } else {
                                let target_or = match active_or_id {
                                    Some(id) => Some(id.clone()),
                                    None => {
                                        let mut matched = None;
                                        if let Some(ref prev) = old_key {
                                            for prof in &jev_profiles {
                                                if feedback::is_openrouter_https_url(&prof.url)
                                                    && db
                                                        .get_secret(&format!(
                                                            "voice.jev.profile.{}",
                                                            prof.id
                                                        ))
                                                        .map_err(|error| format!("{error:?}"))?
                                                        .as_deref()
                                                        == Some(prev.as_str())
                                                {
                                                    matched = Some(prof.id.clone());
                                                    break;
                                                }
                                            }
                                        }
                                        matched.or_else(|| {
                                            jev_profiles
                                                .iter()
                                                .find(|p| feedback::is_openrouter_https_url(&p.url))
                                                .map(|p| p.id.clone())
                                        })
                                    }
                                };
                                if let Some(pid) = target_or {
                                    changes
                                        .push((format!("voice.jev.profile.{pid}"), Some(api_key)));
                                }
                            }
                        }
                    }
                    db.apply_secret_changes(&changes, now)
                        .map(|_| ())
                        .map_err(|error| format!("{error:?}"))
                })
            {
                rollback_dry_run(&dry_run_savepoint);
                return http_json(500, failure(error, None));
            }
        }
        if jev_delete_api_key && let Some(db) = self.runtime_db.as_ref() {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_secs_f64())
                .unwrap_or(0.0);
            let current_settings = match self.read_runtime_settings_strict() {
                Ok(s) => s,
                Err(error) => {
                    rollback_dry_run(&dry_run_savepoint);
                    return http_json(500, failure(error, None));
                }
            };
            let (write_target, jev_profiles) =
                match feedback::jev_key_write_target(&current_settings) {
                    Ok(pair) => pair,
                    Err(error) => {
                        rollback_dry_run(&dry_run_savepoint);
                        return http_json(500, failure(format!("{error:?}"), None));
                    }
                };
            if let Some(expected_target) = requested_jev_key_target
                && write_target.as_str() != expected_target
            {
                rollback_dry_run(&dry_run_savepoint);
                return http_json(
                    409,
                    failure(
                        "密钥目标已变化，请刷新后再保存或删除",
                        Some(serde_json::json!({
                            "error_code": "jev_key_target_changed",
                            "key_target": write_target.as_str(),
                        })),
                    ),
                );
            }
            let forbid_ports = self.self_forbid_loopback_ports();
            if let Err(error) = db
                .lock()
                .map_err(|_| "运行时数据库锁失败".to_owned())
                .and_then(|db| {
                    let old_key = db
                        .get_secret(JEV_API_KEY_SECRET)
                        .map_err(|error| format!("{error:?}"))?
                        .filter(|v| !v.trim().is_empty());
                    let mut changes = Vec::new();
                    match &write_target {
                        feedback::JevKeyWriteTarget::TypeSafe(pid) => {
                            // 仅删当前 TypeSafe 条目密钥，绝不动 OpenRouter 专属的 jev_api_key 与其他条目
                            changes.push((format!("voice.jev.profile.{pid}"), None));
                        }
                        feedback::JevKeyWriteTarget::OpenRouter(active_or_id) => {
                            if let Ok(resolved) = self.resolve_jev_feedback(
                                &current_settings,
                                Some(&db),
                                &forbid_ports,
                            ) && matches!(
                                resolved.source,
                                laser_runtime::jev_feedback::JevFeedbackSource::OpenRouterActive
                                    | laser_runtime::jev_feedback::JevFeedbackSource::OpenRouterSavedFallback
                            ) && resolved.key_owner
                                == laser_runtime::jev_feedback::JevKeyOwner::VoiceProfile
                                && let Some(secret_name) = resolved.key_secret_name()
                                && secret_name != JEV_API_KEY_SECRET
                            {
                                changes.push((secret_name.to_owned(), None));
                            }
                            changes.push((JEV_API_KEY_SECRET.to_owned(), None));
                            if jev_profiles.is_empty() {
                                changes.push(("voice.jev.profile.default".to_owned(), None));
                            } else if let Some(pid) = active_or_id {
                                changes.push((format!("voice.jev.profile.{pid}"), None));
                            } else {
                                let mut matched_any = false;
                                if let Some(ref prev) = old_key {
                                    for prof in &jev_profiles {
                                        if feedback::is_openrouter_https_url(&prof.url)
                                            && db
                                                .get_secret(&format!(
                                                    "voice.jev.profile.{}",
                                                    prof.id
                                                ))
                                                .map_err(|error| format!("{error:?}"))?
                                                .as_deref()
                                                == Some(prev.as_str())
                                        {
                                            changes.push((
                                                format!("voice.jev.profile.{}", prof.id),
                                                None,
                                            ));
                                            matched_any = true;
                                        }
                                    }
                                }
                                if !matched_any
                                    && let Some(first_or) = jev_profiles
                                        .iter()
                                        .find(|p| feedback::is_openrouter_https_url(&p.url))
                                {
                                    changes
                                        .push((format!("voice.jev.profile.{}", first_or.id), None));
                                }
                            }
                        }
                    }
                    db.apply_secret_changes(&changes, now)
                        .map(|_| ())
                        .map_err(|error| format!("{error:?}"))
                })
            {
                rollback_dry_run(&dry_run_savepoint);
                return http_json(500, failure(error, None));
            }
        }
        if let Some(updated_profiles) = next_profiles
            && let Ok(mut slot) = self.machine_profiles.write()
        {
            *slot = updated_profiles;
        }
        if let Some(shape) = next_framing_shape
            && let Ok(mut slot) = self.framing_shape.write()
        {
            *slot = Some(shape);
        }
        if dry_run_enabled_update.is_some() || dry_run_max_feed_update.is_some() {
            self.notify_background_guardian();
        }
        let dry_run = self.dry_run_snapshot();
        http_json(
            200,
            success(serde_json::json!({
                "message": if has_mcp_setting {
                    "设置已保存，小智 MCP 端点将在下次启动时生效"
                } else {
                    "设置已保存，将在下次启动时生效"
                },
                "laser_dry_run_enabled": dry_run.enabled,
                "dry_run_max_feed_mm_min": dry_run.max_feed_mm_min,
                "laser_dry_run_effective_max_feed_mm_min": dry_run.effective_max_feed_mm_min,
                "laser_dry_run_remaining_seconds": dry_run.remaining_seconds,
                "laser_dry_run_expires_at": dry_run.expires_at,
                "machine_profiles": self.machine_profiles_json(),
                "laser_framing_shape": self.framing_shape().as_str(),
            })),
        )
    }

    pub(crate) fn build_twin_sse_snapshot(
        &self,
        workflow_id: &str,
        include_details: bool,
    ) -> (serde_json::Value, String, bool, bool) {
        let live_status = self.current_laser_live_status_json(!include_details);
        let live_updated = live_status
            .get("updated_at_ms")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        if workflow_id.is_empty() {
            let sig = format!(
                "connected:{live_updated}:{}",
                live_status
                    .get("raw")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
            );
            let payload = serde_json::json!({
                "workflow_id": "",
                "status": "connected",
                "live_status": live_status,
            });
            return (payload, sig, false, false);
        }
        let active_job = self
            .active_jobs
            .lock()
            .ok()
            .and_then(|jobs| jobs.get(workflow_id).cloned());
        if let Some(job) = active_job {
            let sr = job.live_send_result();
            let lines_sent = sr.get("lines_sent").and_then(|v| v.as_u64()).unwrap_or(0);
            let phase = sr.get("phase").and_then(|v| v.as_str()).unwrap_or("");
            let paused = sr.get("paused").and_then(|v| v.as_bool()).unwrap_or(false);
            let raw_report = sr
                .get("last_status_report")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let sig = format!("sending:{lines_sent}:{phase}:{paused}:{raw_report}:{live_updated}");
            let payload = serde_json::json!({
                "workflow_id": workflow_id,
                "status": "sending",
                "send_result": sr,
                "live_status": live_status,
            });
            return (payload, sig, true, false);
        }
        let record = self.load_record_payload(laser_runtime::RecordKind::Workflow, workflow_id);
        let status = record
            .as_ref()
            .and_then(|r| r.get("status"))
            .and_then(|v| v.as_str())
            .unwrap_or("connected")
            .to_owned();
        let mut send_result = record
            .as_ref()
            .and_then(|r| r.get("send_result"))
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        crate::workflow::apply_dry_run_resume_visibility_to_send_result(
            &mut send_result,
            self.is_dry_run_active(),
        );
        let is_terminal = matches!(status.as_str(), "completed" | "cancelled" | "failed");
        let lines_done = send_result
            .get("lines_completed")
            .or_else(|| send_result.get("lines_sent"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let sig = format!("{status}:{lines_done}:{live_updated}");
        let payload = serde_json::json!({
            "workflow_id": workflow_id,
            "status": status,
            "send_result": send_result,
            "live_status": live_status,
        });
        (payload, sig, false, is_terminal)
    }

    fn handle_events_sse(&self, path: &str) -> Vec<u8> {
        let workflow_id = path
            .split_once('?')
            .and_then(|(_, query)| query_param(query, "workflow_id"))
            .unwrap_or_default();
        let status = self
            .store
            .as_ref()
            .and_then(|store| {
                store
                    .get(laser_runtime::RecordKind::Workflow, &workflow_id)
                    .ok()
                    .flatten()
            })
            .and_then(|record| {
                record.status.or_else(|| {
                    record
                        .payload
                        .get("status")
                        .and_then(|value| value.as_str())
                        .map(str::to_owned)
                })
            })
            .unwrap_or_else(|| "connected".to_owned());
        http_sse(format!(
            "event: ready\ndata: {}\n\n",
            serde_json::json!({"workflow_id": workflow_id, "status": status})
        ))
    }

    fn handle_set_text_origin(&self, body: &[u8]) -> Vec<u8> {
        let object = match parse_json_object(body, 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        let origin = match object.get("origin").and_then(|v| v.as_str()) {
            Some(value) if !value.trim().is_empty() => {
                laser_core::engine::TextOrigin::parse(Some(value))
            }
            _ => Err("origin 只能是 center / lower_left".to_owned()),
        };
        let origin = match origin {
            Ok(origin) => origin,
            Err(error) => return http_json(400, failure(error, None)),
        };
        match self.set_text_origin(origin) {
            Ok(()) => http_json(200, success(self.text_origin_json())),
            Err(error) => http_json(500, failure(format!("保存对刀起点失败：{error}"), None)),
        }
    }

    fn handle_set_engrave_route(&self, body: &[u8]) -> Vec<u8> {
        let object = match parse_json_object(body, 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        let route = match object
            .get("route")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "route 只能是 vector / image".to_owned())
            .and_then(crate::engrave_route::EngraveRoute::parse)
        {
            Ok(route) => route,
            Err(error) => return http_json(400, failure(error, None)),
        };
        match self.set_engrave_route(route) {
            Ok(()) => http_json(200, success(self.engrave_route_json())),
            Err(error) => http_json(500, failure(format!("保存雕刻路线失败：{error}"), None)),
        }
    }

    fn handle_reset_time_calibration(&self, body: &[u8]) -> Vec<u8> {
        let object = match parse_json_object(body, 4 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        if object.get("action").and_then(|v| v.as_str()) != Some("reset") {
            return http_json(400, failure("action 只能是 reset", None));
        }
        let target = object
            .get("target")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty());
        match self.reset_time_calibration(target) {
            Ok(()) => http_json(200, success(self.time_calibration_status())),
            Err(error) => http_json(500, failure(format!("清除工时校准失败：{error}"), None)),
        }
    }

    fn handle_machines_update(&self, body: &[u8], ctx: &laser_contracts::CallerContext) -> Vec<u8> {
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
                    "修改机器名册只能在 MOSS 工作台操作",
                    Some(serde_json::json!({"error_code": "machine_update_not_allowed"})),
                ),
            );
        }
        if self.desktop_session.get().is_some()
            && matches!(ctx, laser_contracts::CallerContext::Loopback)
        {
            return http_json(
                403,
                failure(
                    "修改机器名册只能在 MOSS 桌面端操作",
                    Some(serde_json::json!({"error_code": "desktop_session_required"})),
                ),
            );
        }
        let mut object = match parse_json_object(body, 16 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        strip_identity_fields(&mut object);
        match object.get("action").and_then(|v| v.as_str()) {
            Some("set_laser_class") => self.handle_machines_set_laser_class(&object),
            Some("set_material_params") => self.handle_machines_set_material_params(&object),
            Some("clear_material_params") => self.handle_machines_clear_material_params(&object),
            _ => http_json(
                400,
                failure(
                    "action 只能是 set_laser_class、set_material_params 或 clear_material_params",
                    None,
                ),
            ),
        }
    }

    fn handle_machines_set_laser_class(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> Vec<u8> {
        let Some(target) = object
            .get("target")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return http_json(400, failure("target 不能为空", None));
        };
        let Some(laser_class) = object
            .get("laser_class")
            .and_then(|v| v.as_str())
            .and_then(laser_core::test_card::LaserClass::parse)
        else {
            return http_json(
                400,
                failure(
                    "laser_class 只能是 diode_low、diode_high 或 co2",
                    Some(serde_json::json!({"error_code": "invalid_laser_class"})),
                ),
            );
        };
        match self.set_machine_laser_class(target, laser_class) {
            Ok(result) => http_json(200, success(result)),
            Err(crate::machine_registry::SetLaserClassError::NotRegistered) => http_json(
                404,
                failure(
                    "未找到已登记的机器，请先连接一次雕刻机",
                    Some(serde_json::json!({"error_code": "machine_not_registered"})),
                ),
            ),
            Err(crate::machine_registry::SetLaserClassError::Storage(error)) => {
                http_json(500, failure(format!("保存激光器类型失败：{error}"), None))
            }
        }
    }

    fn handle_machines_set_material_params(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> Vec<u8> {
        use crate::machine_registry::{
            MachineLibrarySync, MachineMaterialEntry, MachineMaterialError, MachineMaterialMode,
            SetMachineMaterialInput, normalize_thickness_key_for_machine, parse_strict_f64,
            parse_strict_i32,
        };
        let Some(target) = object
            .get("target")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return http_json(400, failure("target 不能为空", None));
        };
        let Some(material) = object
            .get("material")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return http_json(400, failure("material 不能为空", None));
        };
        let Some(mode) = object
            .get("mode")
            .and_then(|v| v.as_str())
            .and_then(MachineMaterialMode::parse)
        else {
            return http_json(
                400,
                failure(
                    "mode 只能是 raster、outline、cut 或 photo",
                    Some(serde_json::json!({"error_code": "invalid_material_mode"})),
                ),
            );
        };
        let surface = crate::materials::is_surface_request(object);
        let thickness_key =
            match normalize_thickness_key_for_machine(object.get("thickness_mm"), surface, mode) {
                Ok(key) => key,
                Err(error) => return http_json(400, failure(error, None)),
            };
        let Some(params_obj) = object.get("params").and_then(|v| v.as_object()) else {
            return http_json(400, failure("params 必须是对象", None));
        };
        if let Some(unknown) = params_obj.keys().find(|k| {
            !matches!(
                k.as_str(),
                "laser_max_power" | "feed_rate" | "passes" | "line_interval_mm" | "midtone_gamma"
            )
        }) {
            return http_json(400, failure(format!("params 不支持字段 {unknown}"), None));
        }
        let req_i32 = |key: &str| -> Result<i32, String> {
            let value = params_obj
                .get(key)
                .filter(|v| !v.is_null())
                .ok_or_else(|| format!("params.{key} 不能为空"))?;
            parse_strict_i32(value).map_err(|e| format!("params.{key} {e}"))
        };
        let laser_max_power = match req_i32("laser_max_power") {
            Ok(v) => v,
            Err(error) => return http_json(400, failure(error, None)),
        };
        let feed_rate = match req_i32("feed_rate") {
            Ok(v) => v,
            Err(error) => return http_json(400, failure(error, None)),
        };
        let passes = match req_i32("passes") {
            Ok(v) => v,
            Err(error) => return http_json(400, failure(error, None)),
        };
        let line_interval_mm = match params_obj.get("line_interval_mm") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => match parse_strict_f64(v) {
                Ok(n) => Some(n),
                Err(e) => {
                    return http_json(400, failure(format!("params.line_interval_mm {e}"), None));
                }
            },
        };
        let midtone_gamma = match params_obj.get("midtone_gamma") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => match parse_strict_f64(v) {
                Ok(n) => Some(n),
                Err(e) => {
                    return http_json(400, failure(format!("params.midtone_gamma {e}"), None));
                }
            },
        };
        let source = match object.get("source") {
            None | Some(serde_json::Value::Null) => "manual".to_owned(),
            Some(serde_json::Value::String(s)) => {
                let norm = s.trim().to_ascii_lowercase();
                if matches!(norm.as_str(), "test_card" | "select_cell" | "manual") {
                    norm
                } else {
                    return http_json(
                        400,
                        failure(
                            "source 只能是 test_card、select_cell 或 manual",
                            Some(serde_json::json!({"error_code": "invalid_material_source"})),
                        ),
                    );
                }
            }
            Some(_) => {
                return http_json(
                    400,
                    failure(
                        "source 只能是 test_card、select_cell 或 manual",
                        Some(serde_json::json!({"error_code": "invalid_material_source"})),
                    ),
                );
            }
        };
        let calibration_id = match object.get("calibration_id") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => {
                let trimmed = s.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            }
            Some(_) => return http_json(400, failure("calibration_id 必须是字符串", None)),
        };
        let also_update_library = match object.get("also_update_library") {
            None | Some(serde_json::Value::Null) => false,
            Some(serde_json::Value::Bool(flag)) => *flag,
            Some(_) => return http_json(400, failure("also_update_library 必须是布尔值", None)),
        };
        let entry = MachineMaterialEntry {
            laser_max_power,
            feed_rate,
            passes,
            line_interval_mm,
            midtone_gamma,
            source: source.clone(),
            calibration_id,
            updated_at: 0,
        };
        let library_sync = also_update_library.then_some(MachineLibrarySync {
            source: &source,
            notes: None,
            title: None,
        });
        match self.set_machine_material_params(SetMachineMaterialInput {
            target,
            material,
            thickness_key: &thickness_key,
            mode,
            entry,
            library_sync,
        }) {
            Ok(outcome) => {
                let mut res = serde_json::json!({
                    "machine": {
                        "id": outcome.summary.id,
                        "display_name": outcome.summary.display_name,
                        "kind": outcome.summary.kind,
                        "materials": outcome.machine_materials,
                    },
                    "key": outcome.key,
                    "entry": outcome.entry.to_json(),
                    "library_updated": outcome.updated_library.is_some(),
                    "machines": outcome.machines,
                });
                if let Some(lib) = outcome.updated_library
                    && let Some(map) = res.as_object_mut()
                {
                    map.insert("materials".into(), serde_json::json!(lib));
                }
                http_json(200, success(res))
            }
            Err(MachineMaterialError::Invalid { message, code }) => http_json(
                400,
                failure(message, code.map(|c| serde_json::json!({"error_code": c}))),
            ),
            Err(MachineMaterialError::NotRegistered) => http_json(
                404,
                failure(
                    "未找到已登记的机器，请先连接一次雕刻机",
                    Some(serde_json::json!({"error_code": "machine_not_registered"})),
                ),
            ),
            Err(MachineMaterialError::Storage(error)) => {
                http_json(500, failure(format!("保存机器材料参数失败：{error}"), None))
            }
        }
    }

    fn handle_machines_clear_material_params(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> Vec<u8> {
        use crate::machine_registry::{
            MachineMaterialError, MachineMaterialMode, normalize_thickness_key_for_machine,
        };
        let Some(target) = object
            .get("target")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return http_json(400, failure("target 不能为空", None));
        };
        let Some(material) = object
            .get("material")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return http_json(400, failure("material 不能为空", None));
        };
        let Some(mode) = object
            .get("mode")
            .and_then(|v| v.as_str())
            .and_then(MachineMaterialMode::parse)
        else {
            return http_json(
                400,
                failure(
                    "mode 只能是 raster、outline、cut 或 photo",
                    Some(serde_json::json!({"error_code": "invalid_material_mode"})),
                ),
            );
        };
        let surface = crate::materials::is_surface_request(object);
        let thickness_key =
            match normalize_thickness_key_for_machine(object.get("thickness_mm"), surface, mode) {
                Ok(key) => key,
                Err(error) => return http_json(400, failure(error, None)),
            };
        match self.clear_machine_material_params(target, material, &thickness_key, mode) {
            Ok(result) => http_json(200, success(result)),
            Err(MachineMaterialError::Invalid { message, code }) => http_json(
                400,
                failure(message, code.map(|c| serde_json::json!({"error_code": c}))),
            ),
            Err(MachineMaterialError::NotRegistered) => http_json(
                404,
                failure(
                    "未找到已登记的机器，请先连接一次雕刻机",
                    Some(serde_json::json!({"error_code": "machine_not_registered"})),
                ),
            ),
            Err(MachineMaterialError::Storage(error)) => {
                http_json(500, failure(format!("清除机器材料参数失败：{error}"), None))
            }
        }
    }
}
