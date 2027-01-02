mod device;
mod emergency;
mod material;
mod system;
mod workflow;

use super::*;

#[derive(Debug, Default)]
pub(crate) struct RawUploadHeaders {
    pub(crate) content_type: Option<String>,
    pub(crate) filename: Option<String>,
}

#[derive(Default)]
pub(super) struct DispatchMeta<'a> {
    pub(super) short_job_watch: Option<&'a std::sync::Arc<ShortJobWatch>>,
    pub(super) bench_state: crate::process_trace::BenchHeaderState,
    pub(super) raw_upload_headers: Option<&'a RawUploadHeaders>,
}

fn parse_http_json_reply(raw: &[u8]) -> (u16, serde_json::Value) {
    let Some(separator) = raw.windows(4).position(|window| window == b"\r\n\r\n") else {
        return (500, failure("后端响应缺少头部分隔符", None));
    };
    let head = String::from_utf8_lossy(&raw[..separator]);
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(500);
    let body = serde_json::from_slice(&raw[separator + 4..]).unwrap_or_else(|_| {
        serde_json::json!({
            "success": status < 400,
            "result": String::from_utf8_lossy(&raw[separator + 4..]),
        })
    });
    (status, body)
}

impl ApiService {
    /// 进程内类型化 JSON 分发入口：绕过原始 HTTP/1.1 报文拼装与头解析，直接走鉴权后路由并携带显式 `CallerContext`。
    pub fn dispatch_json(
        &self,
        method: &str,
        path: &str,
        body: &serde_json::Value,
        caller: laser_contracts::CallerContext,
    ) -> (u16, serde_json::Value) {
        self.dispatch_json_with_watch(method, path, body, caller, None)
    }

    /// 进程内类型化 JSON 分发入口（可显式传入短作业开始回执，供语音按预览走边框立即获知开始状态）。
    pub fn dispatch_json_with_watch(
        &self,
        method: &str,
        path: &str,
        body: &serde_json::Value,
        caller: laser_contracts::CallerContext,
        short_job_watch: Option<&std::sync::Arc<ShortJobWatch>>,
    ) -> (u16, serde_json::Value) {
        let payload = if body.is_null() {
            Vec::new()
        } else {
            serde_json::to_vec(body).unwrap_or_default()
        };
        let raw = self.dispatch_authenticated(method, path, &payload, &caller, short_job_watch);
        parse_http_json_reply(&raw)
    }

    pub(crate) fn route_http_wire(
        &self,
        request: &[u8],
        loopback: bool,
        source_ip: &str,
        ctx_override: Option<laser_contracts::CallerContext>,
    ) -> RawHttpResponse {
        let Some(separator) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            return RawHttpResponse::from_combined(http_json(400, failure("请求格式错误", None)));
        };
        let head = String::from_utf8_lossy(&request[..separator]);
        let mut lines = head.lines();
        let Some(request_line) = lines.next() else {
            return RawHttpResponse::from_combined(http_json(400, failure("请求格式错误", None)));
        };
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("/");
        let authorization = head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case("authorization")
                .then(|| value.trim().strip_prefix("Bearer ").map(str::to_string))
                .flatten()
        });
        let content_length = match parse_content_length(&head) {
            Ok(len) => len,
            Err(BodyFramingError::TransferEncodingUnsupported) => {
                return RawHttpResponse::from_combined(http_json(
                    501,
                    failure(
                        "不支持 Transfer-Encoding 分块传输，请使用 Content-Length",
                        Some(serde_json::json!({"error_code": "transfer_encoding_unsupported"})),
                    ),
                ));
            }
            Err(BodyFramingError::InvalidContentLength) => {
                return RawHttpResponse::from_combined(http_json(
                    400,
                    failure(
                        "Content-Length 请求头无效或存在冲突",
                        Some(serde_json::json!({"error_code": "invalid_content_length"})),
                    ),
                ));
            }
        };
        let body = &request[separator + 4..];
        if body.len() < content_length {
            return RawHttpResponse::from_combined(http_json(400, failure("请求体不完整", None)));
        }
        let route = path.split('?').next().unwrap_or(path);
        if method == "OPTIONS" {
            return RawHttpResponse::from_combined(http_options(None));
        }
        if method == "POST" && route == "/v1/auth/challenge" {
            if !loopback {
                return RawHttpResponse::from_combined(http_json(
                    403,
                    failure("仅允许本地回环客户端生成配对挑战码", None),
                ));
            }
            // 桌面壳启用会话后，只允许受信任的 MOSS 桌面端签发配对码，防止本机其他网页跨源窃取配对码。
            if self.desktop_session.get().is_some() {
                match self.check_desktop_session(&head, loopback) {
                    Ok(true) => {}
                    Ok(false) => {
                        return RawHttpResponse::from_combined(http_json(
                            403,
                            failure(
                                "仅允许 MOSS 桌面端生成配对挑战码",
                                Some(serde_json::json!({"error_code": "desktop_session_required"})),
                            ),
                        ));
                    }
                    Err(response) => return RawHttpResponse::from_combined(response),
                }
            }
            let Some(auth) = self.auth.as_ref() else {
                return RawHttpResponse::from_combined(http_json(
                    500,
                    failure("认证服务未配置", None),
                ));
            };
            return RawHttpResponse::from_combined(match auth.issue_code(unix_seconds()) {
                Ok(challenge) => http_json(
                    200,
                    success(serde_json::json!({
                        "pairing_code": challenge.code,
                        "expires_at": challenge.expires_at,
                        "valid_seconds": 300
                    })),
                ),
                Err(error) => http_json(500, failure(error, None)),
            });
        }
        if method == "POST" && route == "/v1/auth/pair" {
            let object = match parse_json_object(&body[..content_length], 64 * 1024) {
                Ok(value) => value,
                Err(error) => {
                    return RawHttpResponse::from_combined(http_json(400, failure(error, None)));
                }
            };
            let code = object
                .get("pairing_code")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let Some(auth) = self.auth.as_ref() else {
                return RawHttpResponse::from_combined(http_json(404, failure("未找到路径", None)));
            };
            return RawHttpResponse::from_combined(
                match auth.pair(source_ip, code, unix_seconds()) {
                    Ok((token, pairing_id)) => http_json(
                        200,
                        success(serde_json::json!({
                            "token": token, "pairing_id": pairing_id
                        })),
                    ),
                    Err(AuthError::Locked(seconds)) => http_json_with_headers(
                        429,
                        failure("配对请求过于频繁，请稍后重试", None),
                        &[("Retry-After", seconds.to_string())],
                    ),
                    Err(AuthError::Invalid) => http_json(400, failure("配对码无效或已过期", None)),
                    Err(AuthError::Internal) => http_json(500, failure("认证服务不可用", None)),
                    Err(AuthError::Unauthorized) => {
                        http_json(400, failure("配对码无效或已过期", None))
                    }
                },
            );
        }
        let public_route = (method == "GET"
            && (route == "/api/health"
                || route == "/v1/capabilities"
                || route == "/api/system/info"))
            || (method == "GET"
                && (route == "/"
                    || is_spa_route(route)
                    || route.starts_with("/assets/")
                    || route.starts_with("/vendor/")));
        let mut pairing_id = None;
        if !loopback {
            if let Some(auth) = self.auth.as_ref()
                && let Some(token) = authorization.as_deref()
                && let Ok(id) = auth.authorize(token)
            {
                pairing_id = Some(id);
            } else if !public_route {
                if self.auth.is_none() || authorization.is_none() {
                    return RawHttpResponse::from_combined(http_json(
                        401,
                        failure("需要 Bearer 鉴权", None),
                    ));
                }
                return RawHttpResponse::from_combined(http_json(
                    401,
                    failure("Bearer 鉴权失败", None),
                ));
            }
        }
        // 桌面会话头（技术书 §5.3）：只在回环连接上有效，值不对时 403，前端重新取会话后只重试一次
        let desktop = match self.check_desktop_session(&head, loopback) {
            Ok(desktop) => desktop,
            Err(response) => return RawHttpResponse::from_combined(response),
        };
        // LB4 / r140：解析测试脚本来源头 `X-Moss-Bench`（记录来源并只收紧运动/发送门禁，无效/重复头按 fail-closed 拦截，绝不授予权限）
        let bench_state = crate::process_trace::parse_bench_header(&head);
        // 调用方上下文只由入口构造（技术书 §6.4）：进程内调用方显式声明优先，其次桌面会话
        let ctx = if desktop && ctx_override.is_none() {
            laser_contracts::CallerContext::Desktop
        } else {
            caller_context_for(ctx_override, loopback, pairing_id)
        };
        let raw_upload_headers = if method == "POST" && route == "/api/upload/raw" {
            Some(RawUploadHeaders {
                content_type: header_value(&head, "content-type"),
                filename: header_value(&head, "x-upload-filename"),
            })
        } else {
            None
        };
        let _run_scope =
            (bench_state == crate::bench_run::DRYRUN).then(|| crate::bench_run::enter(&head));
        let response = self.dispatch_authenticated_with_meta_wire(
            method,
            path,
            &body[..content_length],
            &ctx,
            DispatchMeta {
                short_job_watch: None,
                bench_state,
                raw_upload_headers: raw_upload_headers.as_ref(),
            },
        );
        if _run_scope.is_some() && crate::bench_run::motion_checked() {
            let (status, data) = parse_http_json_reply(&response.head);
            if status != 200 || data["success"] != true {
                self.bench_runs.failed_response(&data);
            }
        }
        response
    }

    /// 已完成传输层鉴权与调用方识别后的统一路由分发（HTTP 与进程内调用共用同一门禁与状态机）。
    /// 完整过程记录打开时（n105，默认关），改动类请求在这里记一步：发起方、参数、结果与耗时。
    pub(crate) fn dispatch_authenticated(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
        short_job_watch: Option<&std::sync::Arc<ShortJobWatch>>,
    ) -> Vec<u8> {
        self.dispatch_authenticated_with_meta_wire(
            method,
            path,
            body,
            ctx,
            DispatchMeta {
                short_job_watch,
                bench_state: crate::process_trace::BenchHeaderState::Absent,
                raw_upload_headers: None,
            },
        )
        .into_bytes()
    }

    fn dispatch_authenticated_with_meta_wire(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
        meta: DispatchMeta<'_>,
    ) -> RawHttpResponse {
        // 先于一切等待登记收到时刻；HTTP 与语音入口已登记更早的时刻时沿用那个
        let _request_scope = laser_contracts::request_scope::enter(std::time::Instant::now());
        // 嵌套分发（如审批重放）沿用外层请求的 X-Moss-Bench 状态，避免重放时丢失收紧约束
        let effective_bench_state = match meta.bench_state {
            crate::process_trace::BenchHeaderState::Absent => {
                crate::process_trace::current_bench_state()
            }
            other => other,
        };
        let _bench_scope = crate::process_trace::enter_bench_state_scope(effective_bench_state);
        let route = path.split('?').next().unwrap_or(path);
        let began = std::time::Instant::now();
        if crate::process_trace::must_run_before_trace(route, body) {
            // 急停、取消这类动作先执行：执行前不读记录开关、不抢记录锁，处理完再补记开始与结束两步
            let received_at = laser_runtime::process_trace::now_timestamp();
            let response =
                self.dispatch_authenticated_inner_wire(method, path, body, ctx, &meta, None);
            let elapsed_ms = began.elapsed().as_millis() as u64;
            let begun = self.trace_api_begin(method, route, body, ctx, Some(received_at));
            self.trace_api_end_wire(begun, method, route, &response, elapsed_ms);
            return response;
        }
        // 开启过程记录时对大 JSON 入口只解析一次，同时供 trace_api_begin 与业务处理器复用
        let pre_parsed_limit = match (method, route) {
            ("POST", "/api/draw/preview" | "/api/upload") => Some(20 * 1024 * 1024),
            ("POST", "/api/draw/local-op") => Some(crate::draw_ai::LOCAL_OP_BODY_LIMIT),
            ("POST", "/api/draw/ai-edit") => Some(crate::draw_ai_cloud::EDIT_BODY_LIMIT),
            ("POST", "/api/workflow" | "/api/text-task/generate" | "/api/text-task/send") => {
                Some(64 * 1024)
            }
            ("POST", "/api/draw/ai-generate" | "/api/draw/ai-parse-instruction") => Some(64 * 1024),
            _ => None,
        };
        let pre_parsed: Option<Option<serde_json::Value>> = if let Some(limit) = pre_parsed_limit
            && !body.is_empty()
            && body.len() <= limit
            && self.is_process_trace_enabled()
        {
            Some(serde_json::from_slice::<serde_json::Value>(body).ok())
        } else {
            None
        };
        // 其余请求开始处理时先记一步，处理中触发的生成 / 加工步骤按真实先后排在它后面（n110）
        let received_at = laser_runtime::process_trace::now_timestamp();
        let mut begun = self.trace_api_begin_with_parsed(
            method,
            route,
            body,
            ctx,
            None,
            pre_parsed.as_ref().map(|opt| opt.as_ref()),
        );
        let response = self.dispatch_authenticated_inner_wire(
            method,
            path,
            body,
            ctx,
            &meta,
            pre_parsed.flatten(),
        );
        if begun.is_none() && route == "/api/settings" {
            // 这次调用本身打开了过程记录：开始时开关还关着，补记开始这一步并写明收到时刻
            begun = self.trace_api_begin(method, route, body, ctx, Some(received_at));
        }
        self.trace_api_end_wire(
            begun,
            method,
            route,
            &response,
            began.elapsed().as_millis() as u64,
        );
        response
    }

    fn dispatch_authenticated_inner_wire(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
        meta: &DispatchMeta<'_>,
        pre_parsed_body: Option<serde_json::Value>,
    ) -> RawHttpResponse {
        let route = path.split('?').next().unwrap_or(path);
        if !self.voice_caller_allowed(ctx) {
            return RawHttpResponse::from_combined(http_json(
                403,
                failure(
                    "语音设备授权已失效，请重新连接",
                    Some(serde_json::json!({"error_code":"voice_session_revoked"})),
                ),
            ));
        }
        // 手机 / 局域网连接（技术书 §9.8）：可以操作雕刻机，但材料、校准参数与系统设置只读，只能在电脑上修改
        if matches!(ctx, laser_contracts::CallerContext::Lan { .. })
            && is_reference_data_write(method, route, body)
        {
            return RawHttpResponse::from_combined(http_json(
                403,
                failure(
                    "手机 / 局域网连接为只读：材料、校准参数和系统设置请在电脑上修改",
                    Some(serde_json::json!({"error_code": "lan_read_only"})),
                ),
            ));
        }
        let bench_state = crate::process_trace::current_bench_state();
        if bench_state != crate::process_trace::BenchHeaderState::Absent
            && crate::access::is_bench_motion_or_send_request(
                method,
                route,
                body,
                pre_parsed_body.as_ref(),
            )
            && let Err(rejection) = self.check_bench_motion_allowed(bench_state)
        {
            return RawHttpResponse::from_combined(rejection.into_http_response());
        }
        if method == "POST"
            && let Some(action) = route.strip_prefix("/api/bench/run/")
        {
            return RawHttpResponse::from_combined(self.bench_run_route(action, ctx));
        }
        if route == "/v1/approvals" || route.starts_with("/v1/approvals/") {
            let query = path.split_once('?').map(|(_, query)| query).unwrap_or("");
            return RawHttpResponse::from_combined(
                self.handle_approval_route(method, route, query, body, ctx),
            );
        }
        if let Some(reply) = self.route_camera_control(method, path, route, body, ctx) {
            return RawHttpResponse::from_combined(reply);
        }
        if let Some(reply) = self.route_ai_providers(method, path, route, body, ctx) {
            return RawHttpResponse::from_combined(reply);
        }
        if let Some(reply) = self.route_system(method, path, route, body, ctx) {
            return RawHttpResponse::from_combined(reply);
        }
        if let Some(reply) = self.route_static_and_preview(method, path, route) {
            return reply;
        }
        if let Some(reply) = self.route_material(method, path, route, body, ctx) {
            return RawHttpResponse::from_combined(reply);
        }
        if let Some(reply) =
            self.route_workflow_and_draw(method, path, route, body, ctx, meta, pre_parsed_body)
        {
            return RawHttpResponse::from_combined(reply);
        }
        if let Some(reply) = self.route_device(method, route, body, ctx, meta.short_job_watch) {
            return RawHttpResponse::from_combined(reply);
        }
        let response = self.handle(method, route, body);
        RawHttpResponse::from_combined(http_json(response.status, response.body))
    }
}

#[cfg(test)]
mod dispatch_json_tests {
    use super::*;

    #[test]
    fn dispatch_json_handles_typed_requests_and_enforces_caller_guards() {
        let service = ApiService::new(
            laser_runtime::LaserSettings {
                default_connection_mode: "network".into(),
                engraving_mode: "raster".into(),
                web_host: "127.0.0.1".into(),
                web_port: 8766,
                material_params_file: None,
            },
            laser_contracts::builtin_material_library(),
        );
        let (status, info) = service.dispatch_json(
            "GET",
            "/api/system/info",
            &serde_json::Value::Null,
            laser_contracts::CallerContext::Loopback,
        );
        assert_eq!(status, 200);
        assert_eq!(info["success"], true);
        assert!(info["result"]["version"].as_str().is_some());

        let (lan_status, lan_body) = service.dispatch_json(
            "GET",
            "/api/system/lan-info",
            &serde_json::Value::Null,
            laser_contracts::CallerContext::Lan {
                pairing_id: "pair-1".to_owned(),
            },
        );
        assert_eq!(lan_status, 403);
        assert_eq!(lan_body["success"], false);
    }

    #[test]
    fn injected_telemetry_is_isolated_from_process_globals() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"voice":{"mode":"builtin"}}"#,
        )
        .expect("write settings");
        let mcp = std::sync::Arc::new(laser_contracts::McpTelemetry::new());
        mcp.record_client_info("isolated-client", "9.9.9");
        let voice = std::sync::Arc::new(laser_contracts::VoiceTelemetry::new());
        voice.set_device_sessions(Some(7));
        voice.set_pulse(Some("speaking"), 88);

        let service = ApiService::new(
            laser_runtime::LaserSettings {
                default_connection_mode: "network".into(),
                engraving_mode: "raster".into(),
                web_host: "127.0.0.1".into(),
                web_port: 8766,
                material_params_file: None,
            },
            laser_contracts::builtin_material_library(),
        )
        .with_runtime_path(dir.path().to_path_buf())
        .with_mcp_telemetry(mcp)
        .with_voice_telemetry(voice);

        let (status, info) = service.dispatch_json(
            "GET",
            "/api/system/info",
            &serde_json::Value::Null,
            laser_contracts::CallerContext::Loopback,
        );
        assert_eq!(status, 200);
        assert_eq!(
            info["result"]["mcp"]["client_info"],
            "isolated-client v9.9.9"
        );
        assert_eq!(info["result"]["voice"]["device_sessions"], 7);
        assert_eq!(info["result"]["voice"]["phase"], "speaking");
        assert_eq!(info["result"]["voice"]["level"], 88);
        assert_ne!(
            laser_contracts::global_mcp_telemetry()
                .snapshot()
                .client_name,
            "isolated-client"
        );
    }
}
