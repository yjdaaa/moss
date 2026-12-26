use super::*;

impl ApiService {
    pub fn serve(listener: TcpListener, service: std::sync::Arc<Self>) -> std::io::Result<()> {
        struct ConnPermit(std::sync::Arc<std::sync::atomic::AtomicUsize>);
        impl Drop for ConnPermit {
            fn drop(&mut self) {
                self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            }
        }
        struct ServeExitWake(
            std::sync::Arc<guardian::GuardianWake>,
            std::sync::Arc<guardian::GuardianWake>,
        );
        impl Drop for ServeExitWake {
            fn drop(&mut self) {
                self.0.notify();
                self.1.notify();
            }
        }
        Self::spawn_background_guardian(&service);
        let _exit_wake = ServeExitWake(
            service.guardian_wake.clone(),
            service.twin_event_wake.clone(),
        );
        let active_conns = service.active_http_conns.clone();
        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(s) => s,
                Err(_) => continue,
            };
            // 认证要等读完请求才能做，因此在接入时就按来源分配名额：回环（桌面界面 / Tauri 内嵌页）
            // 始终保有预留名额，局域网慢连接占满也不会让本机急停拿到 503（2026-11-05）。
            let Ok(peer) = stream.peer_addr() else {
                continue;
            };
            let loopback = peer.ip().is_loopback();
            if !try_admit_http_connection(&active_conns, loopback) {
                // 主 accept 循环只用极短写超时回 503，防止恶意零窗口客户端拖住后续回环急停建连
                let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(200)));
                let busy = http_json(503, failure("并发连接过多，请稍后重试", None));
                let _ = stream.write_all(&busy);
                let _ = stream.flush();
                continue;
            }
            let _ = stream.set_nodelay(true);
            let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(15)));
            let permit = ConnPermit(active_conns.clone());
            let service = service.clone();
            let _ = std::thread::Builder::new()
                .name("moss-http".into())
                .spawn(move || {
                    let mut permit = Some(permit);
                    let source = peer.ip().to_string();
                    let mut carry = HttpCarry::default();
                    let mut served = 0usize;
                    loop {
                        let idle_timeout = if served == 0 {
                            std::time::Duration::from_secs(10)
                        } else {
                            std::time::Duration::from_secs(5)
                        };
                        let Ok((request, received_at)) =
                            read_http_request_buffered(&mut stream, &mut carry, idle_timeout)
                        else {
                            break;
                        };
                        // 请求体可能传很久：以第一个字节到达为准，传输期间按的急停同样拦得住
                        let _request_scope = laser_contracts::request_scope::enter(received_at);
                        if request.is_empty() {
                            break;
                        }
                        served += 1;
                        if let Some(sse_outcome) =
                            service.try_prepare_sse_stream(&request, loopback)
                        {
                            match sse_outcome {
                                Ok(sse_plan) => {
                                    // 升级为独立 SSE 槽后立即归还 HTTP 并发槽，绝不挤占本机急停预留名额
                                    drop(permit.take());
                                    service.run_sse_stream(&mut stream, sse_plan);
                                }
                                Err(reject) => {
                                    let _ =
                                        write_http_response_vectored(&mut stream, &reject, false);
                                }
                            }
                            break;
                        }
                        if let Some(cam_outcome) =
                            service.try_prepare_camera_stream(&request, loopback)
                        {
                            match cam_outcome {
                                Ok(cam_plan) => {
                                    // 仅完成鉴权与非阻塞票据/名额登记，立即归还 HTTP 并发槽后再等待旧流退出与首帧，绝不挤占本机急停预留名额（B1）
                                    drop(permit.take());
                                    service.run_camera_stream(&mut stream, cam_plan);
                                }
                                Err(reject) => {
                                    let _ =
                                        write_http_response_vectored(&mut stream, &reject, false);
                                }
                            }
                            break;
                        }
                        if let Some(ai_outcome) =
                            service.try_prepare_slow_ai_request(&request, loopback)
                        {
                            match ai_outcome {
                                Ok(ai_plan) => {
                                    // 鉴权、慢许可抢占与取消句柄登记完成后，立即归还 HTTP 并发槽，绝不挤占本机急停预留名额（断言 A12）
                                    drop(permit.take());
                                    service.run_slow_ai_request(&mut stream, ai_plan);
                                }
                                Err(reject) => {
                                    let _ =
                                        write_http_response_vectored(&mut stream, &reject, false);
                                }
                            }
                            break;
                        }
                        let keep_alive = request_allows_keep_alive(&request, loopback, served);
                        let raw_response = missing_host_rejection(&request, loopback)
                            .map(RawHttpResponse::from_combined)
                            .unwrap_or_else(|| {
                                service.handle_http_wire(&request, loopback, &source, None)
                            });
                        let Ok(kept) =
                            write_http_response_vectored(&mut stream, &raw_response, keep_alive)
                        else {
                            break;
                        };
                        if !kept {
                            break;
                        }
                    }
                });
        }
        Ok(())
    }
}

/// HTTP 并发连接总上限。
pub(crate) const MAX_CONCURRENT_HTTP: usize = 64;
/// 只留给回环来源的名额：非回环连接最多占 `MAX_CONCURRENT_HTTP - LOOPBACK_RESERVED_HTTP` 个。
pub(crate) const LOOPBACK_RESERVED_HTTP: usize = 8;
/// 独立长连接 SSE 流上限（与 HTTP 连接槽隔离，永不阻塞本机急停）。
pub(crate) const MAX_SSE_STREAMS: usize = 8;
/// 为回环界面预留的 SSE 流名额：非回环来源最多占 `MAX_SSE_STREAMS - LOOPBACK_RESERVED_SSE` 条。
pub(crate) const LOOPBACK_RESERVED_SSE: usize = 4;

struct SsePermit(std::sync::Arc<std::sync::atomic::AtomicUsize>);
impl Drop for SsePermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

struct SseStreamPlan {
    _permit: SsePermit,
    workflow_id: String,
    allowed_origin: Option<String>,
    include_details: bool,
}

enum SlowAiAction {
    DrawGenerate(crate::draw_ai_cloud::PreparedDrawAiGenerate),
    DrawEdit(crate::draw_ai_cloud::PreparedDrawAiEdit),
    DrawParseInstruction(crate::draw_ai_cloud::PreparedDrawAiParseInstruction),
    ProviderTest(crate::ai_providers::PreparedAiProvidersTest),
    ProviderModelsRefresh(crate::ai_providers::PreparedAiModelsRefresh),
    ModelCatalogSync(crate::ai_providers::PreparedModelCatalogSync),
    SlotTest(crate::ai_providers::PreparedSlotTest),
}

struct SlowAiPlan {
    action: SlowAiAction,
    route: String,
    begun_trace: Option<crate::process_trace::ApiTraceCall>,
    began: std::time::Instant,
    bench_source: Option<crate::process_trace::BenchTraceSource>,
    allowed_origin: Option<String>,
}

impl ApiService {
    /// 检测并鉴权流式 SSE 升级请求（`GET /v1/events?...&stream=1`）。
    /// 非流式请求返回 `None` 交由常规 HTTP 处理；鉴权/主机校验失败或超并发返回 `Some(Err(...))`。
    fn try_prepare_sse_stream(
        &self,
        request: &[u8],
        loopback: bool,
    ) -> Option<Result<SseStreamPlan, RawHttpResponse>> {
        let head = request_head(request);
        let first_line = head.lines().next()?;
        let mut parts = first_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("");
        if method != "GET" {
            return None;
        }
        let (route, query) = path.split_once('?')?;
        if route != "/v1/events" {
            return None;
        }
        let wants_stream = query_param(query, "stream")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        if !wants_stream {
            return None;
        }

        if let Some(reject) = missing_host_rejection(request, loopback) {
            return Some(Err(RawHttpResponse::from_combined(reject)));
        }
        let host = header_value(&head, "host");
        if loopback
            && host
                .as_deref()
                .is_some_and(|h| !is_allowed_loopback_host(h, &self.extra_allowed_origins))
        {
            return Some(Err(RawHttpResponse::from_combined(http_json(
                403,
                failure(
                    "请求的主机名不在允许范围内，请用 127.0.0.1 或 localhost 访问",
                    Some(serde_json::json!({"error_code": "host_not_allowed"})),
                ),
            ))));
        }
        // 显式携带非法 Origin 时立即 403 拒绝（阻断跨站 `no-cors` / EventSource 占槽 DoS）
        let allowed_origin = if let Some(origin) = header_value(&head, "origin") {
            if !is_allowed_origin(
                &origin,
                host.as_deref(),
                loopback,
                &self.extra_allowed_origins,
            ) {
                return Some(Err(RawHttpResponse::from_combined(http_json(
                    403,
                    failure(
                        "请求来源不在允许范围内",
                        Some(serde_json::json!({"error_code": "origin_not_allowed"})),
                    ),
                ))));
            }
            Some(origin)
        } else {
            None
        };
        let authorization = header_value(&head, "authorization")
            .and_then(|v| v.strip_prefix("Bearer ").map(str::to_owned));
        let mut pairing_id = None;
        if !loopback {
            if let Some(auth) = self.auth.as_ref()
                && let Some(token) = authorization.as_deref()
                && let Ok(id) = auth.authorize(token)
            {
                pairing_id = Some(id);
            } else {
                let msg = if self.auth.is_none() || authorization.is_none() {
                    "需要 Bearer 鉴权"
                } else {
                    "Bearer 鉴权失败"
                };
                let resp = RawHttpResponse::from_combined(http_json(401, failure(msg, None)));
                return Some(Err(match allowed_origin.as_deref() {
                    Some(origin) => resp.with_cors_headers(origin),
                    None => resp,
                }));
            }
        }
        let desktop = match self.check_desktop_session(&head, loopback) {
            Ok(v) => v,
            Err(resp) => {
                let raw = RawHttpResponse::from_combined(resp);
                return Some(Err(match allowed_origin.as_deref() {
                    Some(origin) => raw.with_cors_headers(origin),
                    None => raw,
                }));
            }
        };
        let ctx = if desktop {
            laser_contracts::CallerContext::Desktop
        } else {
            caller_context_for(None, loopback, pairing_id)
        };
        if !self.voice_caller_allowed(&ctx) {
            let raw = RawHttpResponse::from_combined(http_json(
                403,
                failure(
                    "语音设备授权已失效，请重新连接",
                    Some(serde_json::json!({"error_code": "voice_session_revoked"})),
                ),
            ));
            return Some(Err(match allowed_origin.as_deref() {
                Some(origin) => raw.with_cors_headers(origin),
                None => raw,
            }));
        }

        let sse_limit = if loopback {
            MAX_SSE_STREAMS
        } else {
            MAX_SSE_STREAMS.saturating_sub(LOOPBACK_RESERVED_SSE)
        };
        let admitted = self
            .active_sse_streams
            .try_update(
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
                |n| (n < sse_limit).then_some(n + 1),
            )
            .is_ok();
        if !admitted {
            let raw = RawHttpResponse::from_combined(http_json(
                503,
                failure("实时事件订阅连接过多，请稍后重试", None),
            ));
            return Some(Err(match allowed_origin.as_deref() {
                Some(origin) => raw.with_cors_headers(origin),
                None => raw,
            }));
        }

        let workflow_id = query_param(query, "workflow_id")
            .map(|v| v.trim().to_owned())
            .unwrap_or_default();
        let include_details = !matches!(
            ctx,
            laser_contracts::CallerContext::Lan { pairing_id } if pairing_id.is_empty()
        );
        Some(Ok(SseStreamPlan {
            _permit: SsePermit(self.active_sse_streams.clone()),
            workflow_id,
            allowed_origin,
            include_details,
        }))
    }

    fn run_sse_stream(&self, stream: &mut std::net::TcpStream, plan: SseStreamPlan) {
        let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(5)));
        let mut head = String::from("HTTP/1.1 200 OK\r\n");
        if let Some(ref origin) = plan.allowed_origin {
            head.push_str(&format!(
                "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nAccess-Control-Allow-Methods: GET, POST, PUT, DELETE, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Authorization, Accept, X-Moss-Desktop-Session, X-Upload-Filename\r\n"
            ));
        }
        head.push_str(
            "Content-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache\r\nConnection: close\r\nX-Accel-Buffering: no\r\n\r\n",
        );
        if stream.write_all(head.as_bytes()).is_err() {
            return;
        }
        let (initial_payload, mut last_sig, mut is_active_job, is_terminal) =
            self.build_twin_sse_snapshot(&plan.workflow_id, plan.include_details);
        let ready_frame = format!("event: ready\ndata: {initial_payload}\n\n");
        if stream.write_all(ready_frame.as_bytes()).is_err() || stream.flush().is_err() {
            return;
        }
        if !plan.workflow_id.is_empty() && is_terminal {
            let done_frame = format!("event: done\ndata: {initial_payload}\n\n");
            let _ = stream.write_all(done_frame.as_bytes());
            let _ = stream.flush();
            return;
        }

        let mut last_write = std::time::Instant::now();
        let keepalive_interval = std::time::Duration::from_secs(15);
        let idle_peer_probe_interval = std::time::Duration::from_secs(1);
        while !self.is_shutdown_requested() {
            let seen_seq = self.twin_event_wake.current_seq();
            let wait_for = if is_active_job {
                std::time::Duration::from_millis(200)
            } else {
                idle_peer_probe_interval
            };
            self.twin_event_wake
                .wait_timeout_since(seen_seq, Some(wait_for));
            if self.is_shutdown_requested() || is_tcp_peer_closed(stream) {
                break;
            }
            let (payload, sig, active_now, terminal_now) =
                self.build_twin_sse_snapshot(&plan.workflow_id, plan.include_details);
            is_active_job = active_now;
            if sig != last_sig {
                last_sig = sig;
                let frame = format!("event: update\ndata: {payload}\n\n");
                if stream.write_all(frame.as_bytes()).is_err() || stream.flush().is_err() {
                    break;
                }
                last_write = std::time::Instant::now();
                if !plan.workflow_id.is_empty() && terminal_now {
                    let done_frame = format!("event: done\ndata: {payload}\n\n");
                    let _ = stream.write_all(done_frame.as_bytes());
                    let _ = stream.flush();
                    break;
                }
            } else if last_write.elapsed() >= keepalive_interval {
                if stream.write_all(b": keepalive\n\n").is_err() || stream.flush().is_err() {
                    break;
                }
                last_write = std::time::Instant::now();
            }
        }
    }

    /// 识别慢 AI 通道请求，在归还 HTTP `ConnPermit` 前完成 Host/Origin/Bearer/DesktopSession 鉴权、
    /// 字段校验、非阻塞慢许可抢占（`draw_ai_image=1` / `draw_ai_text=2` / `provider_admin_probe=2`）与取消句柄登记（断言 A12）。
    fn try_prepare_slow_ai_request(
        &self,
        request: &[u8],
        loopback: bool,
    ) -> Option<Result<SlowAiPlan, RawHttpResponse>> {
        let separator = request
            .windows(4)
            .position(|window| window == b"\r\n\r\n")?;
        let head = String::from_utf8_lossy(&request[..separator]);
        let first_line = head.lines().next()?;
        let mut parts = first_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("");
        if method != "POST" {
            return None;
        }
        let route = path.split('?').next().unwrap_or(path);
        let provider_refresh_id = route
            .strip_prefix("/api/ai/providers/")
            .and_then(|rest| rest.strip_suffix("/models/refresh"))
            .filter(|id| !id.is_empty() && !id.contains('/'));
        let slot_test = route
            .strip_prefix("/api/ai/slots/")
            .and_then(|rest| rest.strip_suffix("/test"))
            .filter(|slot| !slot.is_empty() && !slot.contains('/'));
        let is_slow_ai = matches!(
            route,
            "/api/draw/ai-generate"
                | "/api/draw/ai-edit"
                | "/api/draw/ai-parse-instruction"
                | "/api/ai/providers/test"
                | "/api/ai/providers/model-catalog/sync"
        ) || provider_refresh_id.is_some()
            || slot_test.is_some();
        if !is_slow_ai {
            return None;
        }

        if let Some(reject) = missing_host_rejection(request, loopback) {
            return Some(Err(RawHttpResponse::from_combined(reject)));
        }
        let host = header_value(&head, "host");
        if loopback
            && host
                .as_deref()
                .is_some_and(|h| !is_allowed_loopback_host(h, &self.extra_allowed_origins))
        {
            return Some(Err(RawHttpResponse::from_combined(http_json(
                403,
                failure(
                    "请求的主机名不在允许范围内，请用 127.0.0.1 或 localhost 访问",
                    Some(serde_json::json!({"error_code": "host_not_allowed"})),
                ),
            ))));
        }
        let allowed_origin = if let Some(origin) = header_value(&head, "origin") {
            if !is_allowed_origin(
                &origin,
                host.as_deref(),
                loopback,
                &self.extra_allowed_origins,
            ) {
                return Some(Err(RawHttpResponse::from_combined(http_json(
                    403,
                    failure(
                        "请求来源不在允许范围内",
                        Some(serde_json::json!({"error_code": "origin_not_allowed"})),
                    ),
                ))));
            }
            Some(origin)
        } else {
            None
        };
        let wrap_cors = |raw: Vec<u8>| {
            let resp = RawHttpResponse::from_combined(raw);
            match allowed_origin.as_deref() {
                Some(origin) => resp.with_cors_headers(origin),
                None => resp,
            }
        };

        let content_length = match parse_content_length(&head) {
            Ok(len) => len,
            Err(BodyFramingError::TransferEncodingUnsupported) => {
                return Some(Err(wrap_cors(http_json(
                    501,
                    failure(
                        "不支持 Transfer-Encoding 分块传输，请使用 Content-Length",
                        Some(serde_json::json!({"error_code": "transfer_encoding_unsupported"})),
                    ),
                ))));
            }
            Err(BodyFramingError::InvalidContentLength) => {
                return Some(Err(wrap_cors(http_json(
                    400,
                    failure(
                        "Content-Length 请求头无效或存在冲突",
                        Some(serde_json::json!({"error_code": "invalid_content_length"})),
                    ),
                ))));
            }
        };
        let body_full = &request[separator + 4..];
        if body_full.len() < content_length {
            return Some(Err(wrap_cors(http_json(
                400,
                failure("请求体不完整", None),
            ))));
        }
        let body = &body_full[..content_length];

        let authorization = header_value(&head, "authorization")
            .and_then(|v| v.strip_prefix("Bearer ").map(str::to_owned));
        let mut pairing_id = None;
        if !loopback {
            if let Some(auth) = self.auth.as_ref()
                && let Some(token) = authorization.as_deref()
                && let Ok(id) = auth.authorize(token)
            {
                pairing_id = Some(id);
            } else {
                let msg = if self.auth.is_none() || authorization.is_none() {
                    "需要 Bearer 鉴权"
                } else {
                    "Bearer 鉴权失败"
                };
                return Some(Err(wrap_cors(http_json(401, failure(msg, None)))));
            }
        }
        let desktop = match self.check_desktop_session(&head, loopback) {
            Ok(v) => v,
            Err(resp) => return Some(Err(wrap_cors(resp))),
        };
        let bench_source = header_value(&head, "x-moss-bench")
            .and_then(|value| crate::process_trace::BenchTraceSource::from_header(&value));
        let ctx = if desktop {
            laser_contracts::CallerContext::Desktop
        } else {
            caller_context_for(None, loopback, pairing_id)
        };
        if !self.voice_caller_allowed(&ctx) {
            return Some(Err(wrap_cors(http_json(
                403,
                failure(
                    "语音设备授权已失效，请重新连接",
                    Some(serde_json::json!({"error_code": "voice_session_revoked"})),
                ),
            ))));
        }
        if matches!(ctx, laser_contracts::CallerContext::Lan { .. })
            && is_reference_data_write(method, route, body)
        {
            return Some(Err(wrap_cors(http_json(
                403,
                failure(
                    "手机 / 局域网连接为只读：材料、校准参数和系统设置请在电脑上修改",
                    Some(serde_json::json!({"error_code": "lan_read_only"})),
                ),
            ))));
        }

        let _bench_scope = crate::process_trace::enter_bench_trace_scope(bench_source);
        let began = std::time::Instant::now();
        let begun_trace = self.trace_api_begin("POST", route, body, &ctx, None);

        let prepared: Result<SlowAiAction, Vec<u8>> = if let Some(pid) = provider_refresh_id {
            self.prepare_ai_provider_models_refresh(pid, body, &ctx)
                .map(SlowAiAction::ProviderModelsRefresh)
        } else if let Some(slot) = slot_test {
            self.prepare_ai_slot_test(slot, body, &ctx)
                .map(SlowAiAction::SlotTest)
        } else {
            match route {
                "/api/draw/ai-generate" => self
                    .prepare_draw_ai_generate(body, None, &ctx)
                    .map(SlowAiAction::DrawGenerate),
                "/api/draw/ai-edit" => self
                    .prepare_draw_ai_edit(body, None, &ctx)
                    .map(SlowAiAction::DrawEdit),
                "/api/draw/ai-parse-instruction" => self
                    .prepare_draw_ai_parse_instruction(body, None, &ctx)
                    .map(SlowAiAction::DrawParseInstruction),
                "/api/ai/providers/test" => self
                    .prepare_ai_providers_test(body, &ctx)
                    .map(SlowAiAction::ProviderTest),
                "/api/ai/providers/model-catalog/sync" => self
                    .prepare_ai_model_catalog_sync(body, &ctx)
                    .map(SlowAiAction::ModelCatalogSync),
                _ => return None,
            }
        };

        let action = match prepared {
            Ok(action) => action,
            Err(reject) => {
                let raw_reject = RawHttpResponse::from_combined(reject);
                self.trace_api_end_wire(
                    begun_trace,
                    "POST",
                    route,
                    &raw_reject,
                    began.elapsed().as_millis() as u64,
                );
                let final_resp = match allowed_origin.as_deref() {
                    Some(origin) => raw_reject.with_cors_headers(origin),
                    None => raw_reject,
                };
                return Some(Err(final_resp));
            }
        };

        Some(Ok(SlowAiPlan {
            action,
            route: route.to_owned(),
            begun_trace,
            began,
            bench_source,
            allowed_origin,
        }))
    }

    /// 在普通 HTTP `ConnPermit` 已归还后执行慢 AI 异步请求，并通过轻量级 TCP 对端探活线程实时感知客户端断连。
    fn run_slow_ai_request(&self, stream: &mut std::net::TcpStream, plan: SlowAiPlan) {
        let _bench_scope = crate::process_trace::enter_bench_trace_scope(plan.bench_source);
        let began = plan.began;
        let begun_trace = plan.begun_trace;

        let (disconnect_tx, disconnect_rx) = tokio::sync::watch::channel(false);
        let watcher_done =
            std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let watcher = stream.try_clone().ok().map(|peer_probe| {
            let done = std::sync::Arc::clone(&watcher_done);
            std::thread::Builder::new()
                .name("moss-ai-peer".into())
                .spawn(move || {
                    loop {
                        if is_tcp_peer_closed(&peer_probe) {
                            let _ = disconnect_tx.send(true);
                            break;
                        }
                        let guard = done.0.lock().unwrap_or_else(|e| e.into_inner());
                        if *guard {
                            break;
                        }
                        let (guard, _) = done
                            .1
                            .wait_timeout(guard, std::time::Duration::from_millis(40))
                            .unwrap_or_else(|e| e.into_inner());
                        if *guard {
                            break;
                        }
                    }
                })
        });

        let raw_bytes = match plan.action {
            SlowAiAction::DrawGenerate(prepared) => {
                self.execute_draw_ai_generate(prepared, Some(disconnect_rx))
            }
            SlowAiAction::DrawEdit(prepared) => {
                self.execute_draw_ai_edit(prepared, Some(disconnect_rx))
            }
            SlowAiAction::DrawParseInstruction(prepared) => {
                self.execute_draw_ai_parse_instruction(prepared, Some(disconnect_rx))
            }
            SlowAiAction::ProviderTest(prepared) => {
                self.execute_ai_providers_test(prepared, Some(disconnect_rx))
            }
            SlowAiAction::ProviderModelsRefresh(prepared) => {
                self.execute_ai_provider_models_refresh(prepared, Some(disconnect_rx))
            }
            SlowAiAction::ModelCatalogSync(prepared) => {
                self.execute_ai_model_catalog_sync(prepared, Some(disconnect_rx))
            }
            SlowAiAction::SlotTest(prepared) => {
                self.execute_ai_slot_test(prepared, Some(disconnect_rx))
            }
        };

        // 写出响应前先优雅停止并回收探活线程，彻底消除与 `set_nonblocking` 的并发竞态
        {
            let mut flag = watcher_done.0.lock().unwrap_or_else(|e| e.into_inner());
            *flag = true;
            watcher_done.1.notify_all();
        }
        if let Some(Ok(handle)) = watcher {
            let _ = handle.join();
        }
        let _ = stream.set_nonblocking(false);

        let raw_resp = RawHttpResponse::from_combined(raw_bytes);
        self.trace_api_end_wire(
            begun_trace,
            "POST",
            &plan.route,
            &raw_resp,
            began.elapsed().as_millis() as u64,
        );
        let final_resp = match plan.allowed_origin.as_deref() {
            Some(origin) => raw_resp.with_cors_headers(origin),
            None => raw_resp,
        };
        let _ = write_http_response_vectored(stream, &final_resp, false);
    }
}

/// 非阻塞 1 字节 `peek` 探测对端是否已关闭连接（FIN / RST），及时释放空闲 SSE 名额；
/// 调用后无条件恢复阻塞模式，保证后续 `write_all` 仍遵守写超时。
pub(crate) fn is_tcp_peer_closed(stream: &std::net::TcpStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return false;
    }
    let mut byte = [0_u8; 1];
    let closed = match stream.peek(&mut byte) {
        Ok(0) => true,
        Ok(_) => false,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
            ) =>
        {
            false
        }
        Err(_) => true,
    };
    let _ = stream.set_nonblocking(false);
    closed
}

/// 接入一条 HTTP 连接并占用名额；名额不足返回 `false`（调用方回 503）。
/// 非回环来源只能用到 `MAX - RESERVED`，回环来源可用满 `MAX`，保证本机界面的急停等请求总有余量。
pub(crate) fn try_admit_http_connection(
    active: &std::sync::atomic::AtomicUsize,
    loopback: bool,
) -> bool {
    let limit = if loopback {
        MAX_CONCURRENT_HTTP
    } else {
        MAX_CONCURRENT_HTTP - LOOPBACK_RESERVED_HTTP
    };
    active
        .try_update(
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
            |n| (n < limit).then_some(n + 1),
        )
        .is_ok()
}

/// 真实 TCP 入口上的回环请求必须带 `Host`：否则 `is_allowed_loopback_host` 的防 DNS 重绑定检查无从执行。
/// 进程内调用（`handle_http` / `handle_http_with_ctx`）不经过这里。
pub(crate) fn missing_host_rejection(request: &[u8], loopback: bool) -> Option<Vec<u8>> {
    if !loopback || header_value(&request_head(request), "host").is_some() {
        return None;
    }
    Some(http_json(
        403,
        failure(
            "请求缺少 Host 头，请用 127.0.0.1 或 localhost 访问",
            Some(serde_json::json!({"error_code": "host_not_allowed"})),
        ),
    ))
}

#[cfg(test)]
pub(crate) fn read_http_request(stream: &mut std::net::TcpStream) -> std::io::Result<Vec<u8>> {
    let mut carry = HttpCarry::default();
    read_http_request_buffered(stream, &mut carry, std::time::Duration::from_secs(10))
        .map(|(request, _)| request)
}

const HTTP_KEEP_ALIVE_MAX_REQUESTS: usize = 64;

fn request_allows_keep_alive(request: &[u8], loopback: bool, served_count: usize) -> bool {
    if !loopback || served_count >= HTTP_KEEP_ALIVE_MAX_REQUESTS {
        return false;
    }
    let head = request_head(request);
    let Some(first_line) = head.lines().next() else {
        return false;
    };
    if !first_line.contains("HTTP/1.1") {
        return false;
    }
    if parse_content_length(&head).is_err() {
        return false;
    }
    if let Some(conn) = header_value(&head, "connection")
        && conn
            .split(',')
            .any(|token| token.trim().eq_ignore_ascii_case("close"))
    {
        return false;
    }
    true
}

/// 使用 `write_vectored` 将多段只读切片零拷贝写出，完整处理部分写与 `EINTR`。
pub(crate) fn write_all_vectored<W: std::io::Write>(
    writer: &mut W,
    chunks: &[&[u8]],
) -> std::io::Result<()> {
    let mut idx = 0usize;
    let mut offset = 0usize;
    while idx < chunks.len() {
        while idx < chunks.len() && offset >= chunks[idx].len() {
            idx += 1;
            offset = 0;
        }
        if idx >= chunks.len() {
            break;
        }
        let mut slices = [std::io::IoSlice::new(&[]); 4];
        let mut count = 0usize;
        for (i, chunk) in chunks.iter().enumerate().skip(idx) {
            let slice = if i == idx { &chunk[offset..] } else { *chunk };
            if slice.is_empty() {
                continue;
            }
            if count == slices.len() {
                break;
            }
            slices[count] = std::io::IoSlice::new(slice);
            count += 1;
        }
        if count == 0 {
            break;
        }
        match writer.write_vectored(&slices[..count]) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "write_vectored 返回 0 字节",
                ));
            }
            Ok(mut written) => {
                while written > 0 && idx < chunks.len() {
                    let avail = chunks[idx].len().saturating_sub(offset);
                    if written < avail {
                        offset += written;
                        written = 0;
                    } else {
                        written -= avail;
                        idx += 1;
                        offset = 0;
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// 零拷贝向量写出 HTTP 响应头与体，避免为改写 `Connection: keep-alive` 或拼接数十 MB 刀路响应体而整包拷贝。
pub(crate) fn write_http_response_vectored<W: std::io::Write>(
    writer: &mut W,
    response: &RawHttpResponse,
    want_keep_alive: bool,
) -> std::io::Result<bool> {
    let head = response.head.as_slice();
    let body = response.body.as_slice();
    if want_keep_alive && let Some(head_end) = head.windows(4).position(|w| w == b"\r\n\r\n") {
        let needle = b"\r\nConnection: close\r\n";
        if let Some(pos) = head[..head_end + 2]
            .windows(needle.len())
            .position(|w| w == needle)
        {
            let replacement = b"\r\nConnection: keep-alive\r\nKeep-Alive: timeout=5, max=64\r\n";
            write_all_vectored(
                writer,
                &[&head[..pos], replacement, &head[pos + needle.len()..], body],
            )?;
            writer.flush()?;
            return Ok(true);
        }
    }
    write_all_vectored(writer, &[head, body])?;
    writer.flush()?;
    Ok(false)
}

/// 同一条长连接上已经读进来、还没处理的数据，以及它到达的时刻。
#[derive(Default)]
pub(crate) struct HttpCarry {
    bytes: Vec<u8>,
    arrived: Option<std::time::Instant>,
}

/// 读一个完整请求，连同它第一个字节到达的时刻。
pub(crate) fn read_http_request_buffered(
    stream: &mut std::net::TcpStream,
    carry: &mut HttpCarry,
    idle_timeout: std::time::Duration,
) -> std::io::Result<(Vec<u8>, std::time::Instant)> {
    const PER_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
    const TOTAL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);
    const MAX_HEADER_SIZE: usize = 64 * 1024;
    const MAX_BODY_SIZE: usize = 20 * 1024 * 1024;
    // 鉴权尚未完成且 body 未到达前限制单次预留上限，防恶意 Content-Length 放大内存或 OOM abort
    const MAX_INITIAL_RESERVE: usize = 256 * 1024;

    let buffer = &mut carry.bytes;
    let mut started: Option<std::time::Instant> =
        (!buffer.is_empty()).then(std::time::Instant::now);
    // 上一次读进来就带着的数据，按它当时到达的时刻算；`started` 只管读取限时
    let mut received_at = carry.arrived.take();
    let mut last_read_at = received_at;
    let mut chunk = [0u8; 65536];
    let mut content_length: Option<Result<usize, BodyFramingError>> = None;
    let mut header_end: Option<usize> = None;

    loop {
        if header_end.is_none() {
            if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                if pos + 4 > MAX_HEADER_SIZE {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "HTTP 请求头超出 64KB 限制",
                    ));
                }
                header_end = Some(pos + 4);
                let head = String::from_utf8_lossy(&buffer[..pos]);
                content_length = Some(parse_content_length(&head));
                if let Some(Ok(len)) = content_length
                    && len <= MAX_BODY_SIZE
                {
                    let needed = pos + 4 + len;
                    let prealloc = needed.saturating_sub(buffer.len()).min(MAX_INITIAL_RESERVE);
                    if buffer.try_reserve(prealloc).is_err() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::OutOfMemory,
                            "HTTP 请求体内存预留失败",
                        ));
                    }
                }
            } else if buffer.len() > MAX_HEADER_SIZE {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "HTTP 请求头超出 64KB 限制",
                ));
            }
        }

        if let Some(end) = header_end {
            let body_len = match content_length {
                Some(Ok(len)) => len,
                Some(Err(_)) => {
                    // 头已完整但 framing 非法/不支持：交给 route_http 返回 400/501 并由连接循环断开
                    let request = buffer[..end].to_vec();
                    buffer.clear();
                    return Ok((request, received_at.unwrap_or_else(std::time::Instant::now)));
                }
                None => 0,
            };
            if body_len > MAX_BODY_SIZE {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "HTTP 请求体超出 20MB 限制",
                ));
            }
            let needed = end + body_len;
            if buffer.len() >= needed {
                let rest = buffer.split_off(needed);
                // 读到够一个请求就停，所以多出来的都是最后一次读进来的
                carry.arrived = last_read_at.filter(|_| !rest.is_empty());
                let request = std::mem::replace(buffer, rest);
                return Ok((request, received_at.unwrap_or_else(std::time::Instant::now)));
            }
        }

        let timeout = if let Some(t0) = started {
            let elapsed = t0.elapsed();
            if elapsed >= TOTAL_DEADLINE {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "HTTP 请求读取总耗时超出 30 秒限制",
                ));
            }
            TOTAL_DEADLINE
                .saturating_sub(elapsed)
                .min(PER_READ_TIMEOUT)
                .max(std::time::Duration::from_millis(1))
        } else {
            idle_timeout.max(std::time::Duration::from_millis(1))
        };

        let _ = stream.set_read_timeout(Some(timeout));
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            let drained = std::mem::take(buffer);
            return Ok((drained, received_at.unwrap_or_else(std::time::Instant::now)));
        }
        let now = std::time::Instant::now();
        last_read_at = Some(now);
        started.get_or_insert(now);
        received_at.get_or_insert(now);
        buffer.extend_from_slice(&chunk[..n]);
    }
}

impl ApiService {
    pub fn handle_http(&self, request: &[u8]) -> Vec<u8> {
        self.handle_http_from(request, true, "127.0.0.1", None)
    }

    /// 进程内调用方显式声明身份（技术书 §6.4 规则 2）：`InProcessBackend` 传 `McpBridge`，
    /// 网关分发传 `Gateway`。按本机回环处理鉴权，但上下文用调用方给的值，不借用 `Loopback`。
    pub fn handle_http_with_ctx(
        &self,
        request: &[u8],
        ctx: laser_contracts::CallerContext,
    ) -> Vec<u8> {
        self.handle_http_from(request, true, "127.0.0.1", Some(ctx))
    }

    /// HTTP 入口：先做 Host 校验与浏览器来源校验（技术书 §6.5 / D11），再进入路由。
    ///
    /// - 回环连接的 `Host` 必须是 IP 字面量、`localhost` 或 `MOSS_ALLOWED_ORIGINS` 中的主机名，
    ///   否则 403 `host_not_allowed`（防 DNS 重绑定：攻击者域名解析到 127.0.0.1 时 `Host` 仍是其域名）；
    /// - 不带 `Origin` 的请求（插件、MCP 桥接、curl、局域网配对客户端、进程内调用）行为不变，响应不带 CORS 头；
    /// - 带 `Origin` 且允许：正常路由，响应回显该来源并加 `Vary: Origin`；
    /// - 带 `Origin` 且不允许：`GET`/`HEAD` 正常路由但不带任何 CORS 头（跨站页面读不到响应），
    ///   其他方法（含 `OPTIONS` 预检与 `text/plain` 简单请求）一律 403 `origin_not_allowed`，不进入路由。
    pub(crate) fn handle_http_from(
        &self,
        request: &[u8],
        loopback: bool,
        source_ip: &str,
        ctx_override: Option<laser_contracts::CallerContext>,
    ) -> Vec<u8> {
        self.handle_http_wire(request, loopback, source_ip, ctx_override)
            .into_bytes()
    }

    pub(crate) fn handle_http_wire(
        &self,
        request: &[u8],
        loopback: bool,
        source_ip: &str,
        ctx_override: Option<laser_contracts::CallerContext>,
    ) -> RawHttpResponse {
        let head = request_head(request);
        let method = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().next())
            .unwrap_or("")
            .to_owned();
        let host = header_value(&head, "host");
        if loopback
            && host
                .as_deref()
                .is_some_and(|host| !is_allowed_loopback_host(host, &self.extra_allowed_origins))
        {
            return RawHttpResponse::from_combined(http_json(
                403,
                failure(
                    "请求的主机名不在允许范围内，请用 127.0.0.1 或 localhost 访问",
                    Some(serde_json::json!({"error_code": "host_not_allowed"})),
                ),
            ));
        }
        let Some(origin) = header_value(&head, "origin") else {
            return self.route_http_wire(request, loopback, source_ip, ctx_override.clone());
        };
        if !is_allowed_origin(
            &origin,
            host.as_deref(),
            loopback,
            &self.extra_allowed_origins,
        ) {
            if method == "GET" || method == "HEAD" {
                return self.route_http_wire(request, loopback, source_ip, ctx_override.clone());
            }
            return RawHttpResponse::from_combined(http_json(
                403,
                failure(
                    "请求来源不在允许范围内",
                    Some(serde_json::json!({"error_code": "origin_not_allowed"})),
                ),
            ));
        }
        if method == "OPTIONS" {
            return RawHttpResponse::from_combined(http_options(Some(&origin)));
        }
        self.route_http_wire(request, loopback, source_ip, ctx_override.clone())
            .with_cors_headers(&origin)
    }

    pub fn handle(&self, method: &str, path: &str, body: &[u8]) -> ApiResponse {
        let response = match (method, path) {
            ("GET", "/api/health") => (200, success(serde_json::json!({"status": "ok"}))),
            ("GET", "/v1/capabilities") => (
                200,
                success(serde_json::json!({
                    "http": true,
                    "serial": true,
                    "network": true,
                    "shell": false,
                    "tray": cfg!(any(target_os = "windows", target_os = "macos", target_os = "linux")),
                    "command_execution": std::env::var("MOSS_ENABLE_DEVELOPER_COMMANDS")
                        .ok()
                        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
                })),
            ),
            ("POST", "/api/ui/discover-controllers") => {
                // 2026-11-09：mDNS 与本网段 23 端口只是候选，逐台发只读的 `?` 与 `$I`，按 GRBL / FluidNC
                // 回应的才算找到（不再把广播 _http 的打印机、路由器当成雕刻机）。
                // 用 POST：跨站页面无法用不带 Origin 的 GET（如 <img>）反复触发局域网扫描
                (200, success(self.discover_verified_controllers()))
            }
            ("GET", "/api/ui/serial-ports") => {
                let ports = (self.serial_port_lister)();
                let default_port = ports.first().cloned().unwrap_or_default();
                (
                    200,
                    success(serde_json::json!({
                        "ports": ports,
                        "default_port": default_port,
                        "baudrate": 115200
                    })),
                )
            }
            ("GET", "/api/ui/runtime-config") => (
                200,
                success(serde_json::json!({
                    "connection": {
                        "default_mode": self.settings.default_connection_mode,
                        "preferred_modes": [self.settings.default_connection_mode, if self.settings.default_connection_mode == "network" {"serial"} else {"network"}],
                        "serial": {"default_port": "", "baudrate": 115200},
                        "network": {
                            "default_host": "",
                            "transport": "telnet",
                            "http_port": 80,
                            "telnet_port": 23,
                            "timeout": 5.0
                        }
                    },
                    "upload": {"gcode_suffixes": [".gcode", ".nc"]}
                })),
            ),
            ("GET", "/api/ui/material-options") => match self.effective_material_library() {
                Ok(library) => {
                    let materials = library
                        .materials
                        .iter()
                        .map(|(name, entry)| {
                            let mut thicknesses = entry
                                .thicknesses
                                .keys()
                                .filter_map(|value| value.parse::<f64>().ok())
                                .collect::<Vec<_>>();
                            thicknesses.sort_by(f64::total_cmp);
                            // 表面通用条目不分厚度：不进厚度列表，只在存在时标记 surface=true
                            // （雕刻推荐会自动回退到它；没有时不输出该字段，旧契约不变）
                            let mut item =
                                serde_json::json!({"name": name, "thicknesses": thicknesses});
                            if entry
                                .thicknesses
                                .contains_key(laser_contracts::SURFACE_THICKNESS_KEY)
                            {
                                item["surface"] = serde_json::Value::Bool(true);
                            }
                            item
                        })
                        .collect::<Vec<_>>();
                    (200, success(serde_json::json!({"materials": materials})))
                }
                Err(error) => (
                    500,
                    failure(
                        "读取材料库失败",
                        Some(serde_json::json!({ "error": error })),
                    ),
                ),
            },
            ("GET", "/api/material-lab/export") => match self.effective_material_library() {
                Ok(library) => (
                    200,
                    success(serde_json::json!({
                        "params_file": self.settings.material_params_file.as_deref().unwrap_or(""),
                        "library": material_library_export_value(&library),
                    })),
                ),
                Err(error) => (
                    500,
                    failure(
                        "读取材料库失败",
                        Some(serde_json::json!({ "error": error })),
                    ),
                ),
            },
            ("GET" | "POST", "/api/material-lab/recent") => {
                match self.find_recent_material_workflow() {
                    Some(recent) => (200, success(recent)),
                    None => (
                        400,
                        failure("最近的激光 workflow 中没有可保存的完整材料参数", None),
                    ),
                }
            }
            ("GET", "/v1/material-lab/bootstrap") => {
                let source_path = self
                    .settings
                    .material_params_file
                    .as_deref()
                    .and_then(|value| std::path::Path::new(value).file_name())
                    .and_then(|value| value.to_str())
                    .unwrap_or("");
                match self.effective_material_library() {
                    Ok(materials) => (
                        200,
                        success(serde_json::json!({
                            "version": 1,
                            "materials": materials.as_ref(),
                            "error": serde_json::Value::Null,
                            "prototype": false,
                            "defaults": {"network_host": "", "network_telnet_port": 23},
                            "source_path": source_path,
                            "backup_path": ""
                        })),
                    ),
                    Err(error) => (
                        500,
                        failure(
                            "读取材料库失败",
                            Some(serde_json::json!({ "error": error })),
                        ),
                    ),
                }
            }
            ("POST", _) => match parse_json_object(body, 64 * 1024) {
                Ok(_) => (404, failure("未找到路径", None)),
                Err(error) => (400, failure(error, None)),
            },
            _ => (404, failure("未找到路径", None)),
        };
        ApiResponse {
            status: response.0,
            headers: vec![
                ("Cache-Control", "no-store".into()),
                ("Content-Type", "application/json; charset=utf-8".into()),
            ],
            body: response.1,
        }
    }
}
