//! 设备自带 MCP：初始化、工具列表与调用、桌面端即时请求。

use super::*;

const NON_MCP_MQTT_MIN_HANDSHAKE_WAIT: Duration = Duration::from_millis(400);
const NON_MCP_MQTT_MAX_HANDSHAKE_WAIT: Duration = Duration::from_millis(1500);
const NON_MCP_MQTT_FLUSH_RESERVE: Duration = Duration::from_millis(350);

fn mqtt_non_mcp_fallback_at(sent: Instant, pending_ttl: Duration, deadline: Instant) -> Instant {
    let max_init_wait = sent + NON_MCP_MQTT_MAX_HANDSHAKE_WAIT.min(pending_ttl);
    let min_wait = (sent + NON_MCP_MQTT_MIN_HANDSHAKE_WAIT).min(max_init_wait);
    let late_grace = deadline
        .checked_sub(NON_MCP_MQTT_FLUSH_RESERVE)
        .unwrap_or(min_wait);
    late_grace.min(max_init_wait).max(min_wait).min(deadline)
}

struct ConfirmedCallMeta {
    snapshot_status: bool,
    is_ping: bool,
    content_sent: bool,
    delivery_on_ok: crate::DeviceDelivery,
    deferred_oled_card: Option<String>,
    on_ok_preview: Option<(String, Option<String>)>,
    guard: crate::ConfirmedWriteGuard,
    ack: oneshot::Sender<Result<crate::DeviceDelivery, String>>,
}

fn request_waits_for_tools_list(req: &crate::DeviceRequest) -> bool {
    matches!(
        req,
        crate::DeviceRequest::Confirmed { .. }
            | crate::DeviceRequest::CapturePhoto { .. }
            | crate::DeviceRequest::InstallAssets { .. }
            | crate::DeviceRequest::SetVolume(_)
            | crate::DeviceRequest::SetBrightness(_)
            | crate::DeviceRequest::SetTheme(_)
            | crate::DeviceRequest::SetTalkMode(_)
            | crate::DeviceRequest::PreviewScreen { .. }
    )
}

impl<'a> Session<'a> {
    async fn send_mcp(
        &mut self,
        socket: &mut crate::link::Link,
        payload: Value,
    ) -> Result<(), String> {
        let message = ServerMessage::Mcp {
            session_id: self.session_id.into(),
            payload,
        };
        if send_json(socket, &message).await {
            Ok(())
        } else {
            Err("发送失败".into())
        }
    }

    async fn send_mcp_guarded(
        &mut self,
        socket: &mut crate::link::Link,
        payload: Value,
        guard: Option<(crate::ConfirmedWriteGuard, bool)>,
    ) -> Result<bool, String> {
        let message = ServerMessage::Mcp {
            session_id: self.session_id.into(),
            payload,
        };
        send_json_guarded(socket, &message, guard).await
    }

    /// 对话模式（或桌面端开启 `eager_device_mcp` 的回声模式）会话开始时向声明了 MCP 的设备发 `initialize`；
    /// 纯协议回声模式仍按需在首次桌面端请求时握手。
    pub(super) async fn start_device_mcp(
        &mut self,
        socket: &mut crate::link::Link,
    ) -> Result<(), String> {
        if self.conversation.is_none() && !self.shared.config.eager_device_mcp {
            return Ok(());
        }
        self.send_mcp_initialize(socket).await
    }

    async fn send_mcp_initialize(&mut self, socket: &mut crate::link::Link) -> Result<(), String> {
        let Some(device) = self.device_mcp.as_mut() else {
            return Ok(());
        };
        if device.init_sent {
            return Ok(());
        }
        device.init_sent = true;
        // Only an already-authorized session gets the vision capability. It is sent even while no
        // vision model is configured, so picking one later works without a reconnect; until then
        // `/mcp/vision/explain` answers 403.
        // Host comes from the validated websocket Host header; port is the ACTUAL bound HTTP port.
        let vision_allowed = self.shared.config.vision.is_some()
            && self.permission.load(std::sync::atomic::Ordering::Acquire);
        let Some(device) = self.device_mcp.as_mut() else {
            return Ok(());
        };
        let capability = match (&self.vision_host, &self.vision_token) {
            (Some(host), Some(token)) if vision_allowed => {
                device.vision_url_sent = true;
                device.vision_token_issued_at = Some(Instant::now());
                json!({"vision":{"url":format!("http://{host}:{}/mcp/vision/explain",self.shared.http_port),"token":token}})
            }
            _ => json!({}),
        };
        let params = json!({
            "protocolVersion": "2024-11-05",
            "capabilities": capability,
            "clientInfo": {"name": "MOSS", "version": env!("CARGO_PKG_VERSION")},
        });
        device.first_init_sent_at.get_or_insert_with(Instant::now);
        let payload = device.request("initialize", params, McpPending::Initialize);
        self.send_mcp(socket, payload).await
    }

    /// 设备发来的 MCP 消息：只处理对我们请求的响应，设备主动发来的请求与通知忽略。
    pub(super) async fn on_device_mcp(
        &mut self,
        socket: &mut crate::link::Link,
        payload: Value,
    ) -> Result<(), String> {
        let Some(device) = self.device_mcp.as_mut() else {
            return Ok(());
        };
        let Some(id) = payload.get("id").and_then(Value::as_u64) else {
            return Ok(());
        };
        if payload.get("method").is_some() {
            return Ok(());
        }
        match device.pending.remove(&id).map(|(_, pending)| pending) {
            Some(McpPending::Initialize) => {
                device.initialized = true;
                let need_tools_list = (self.conversation.is_some()
                    || self.shared.config.eager_device_mcp
                    || device.deferred_requests.iter().any(|req| {
                        matches!(req, crate::DeviceRequest::SyncTools)
                            || request_waits_for_tools_list(req)
                    }))
                    && device.pages == 0;
                let list = need_tools_list.then(|| {
                    device.request(
                        "tools/list",
                        json!({"withUserTools": true}),
                        McpPending::ToolsList,
                    )
                });
                let deferred = if device.tools_list_in_flight() {
                    // `tools/list` 仍在途：将确认控制与偏好/能力路由请求留在 `deferred_requests`，
                    // 等 `McpPending::ToolsList` 完成工具表加载与历史偏好重放后再派发；只读 `RefreshInfo`/`SyncTools` 即刻放行。
                    let all = std::mem::take(&mut device.deferred_requests);
                    let (keep, ready_now): (Vec<_>, Vec<_>) =
                        all.into_iter().partition(request_waits_for_tools_list);
                    device.deferred_requests = keep;
                    ready_now
                } else {
                    std::mem::take(&mut device.deferred_requests)
                };
                self.send_mcp(
                    socket,
                    json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                )
                .await?;
                if let Some(list) = list {
                    self.send_mcp(socket, list).await?;
                }
                for req in deferred {
                    self.dispatch_any_device_request(socket, req).await?;
                }
                Ok(())
            }
            Some(McpPending::ToolsList) => {
                if let Some(tools) = payload.pointer("/result/tools").and_then(Value::as_array) {
                    device.tools.extend(tools.iter().cloned());
                }
                let cursor = payload
                    .pointer("/result/nextCursor")
                    .and_then(Value::as_str)
                    .filter(|cursor| !cursor.is_empty());
                match cursor {
                    Some(cursor) if device.pages < MAX_TOOL_PAGES => {
                        let next = device.request(
                            "tools/list",
                            json!({"cursor": cursor, "withUserTools": true}),
                            McpPending::ToolsList,
                        );
                        self.send_mcp(socket, next).await
                    }
                    _ => {
                        device.ready = true;
                        let all_names = device.all_tool_names();
                        let count = device.model_tools().len();
                        self.shared
                            .state
                            .set_device_tools(self.session_id, all_names);
                        self.event(format!("设备提供 {count} 个自带工具"));
                        if self
                            .device_mcp
                            .as_ref()
                            .is_some_and(|d| d.has_tool("self.screen.get_info"))
                            && let Some(dev) = self.device_mcp.as_mut()
                        {
                            let req = dev.request(
                                "tools/call",
                                json!({ "name": "self.screen.get_info", "arguments": {} }),
                                McpPending::ScreenInfo,
                            );
                            self.send_mcp(socket, req).await?;
                        }
                        let prefs_registry = self.shared.registry.clone();
                        let prefs_device = self.device_id.to_owned();
                        let prefs = tokio::task::spawn_blocking(move || {
                            prefs_registry.device_hardware_prefs(&prefs_device)
                        })
                        .await
                        .ok()
                        .flatten();
                        if let Some(prefs) = prefs {
                            self.screen.screen_pack = prefs
                                .screen_pack
                                .as_deref()
                                .is_some_and(crate::screen_pack::marker_supports_scenes);
                            self.shared
                                .state
                                .set_screen_pack(self.session_id, self.screen.screen_pack);
                            let mut replayed = false;
                            if let Some(v) = prefs.volume
                                && self
                                    .device_mcp
                                    .as_ref()
                                    .is_some_and(|d| d.has_tool("self.audio_speaker.set_volume"))
                            {
                                self.send_quiet_device_call(
                                    socket,
                                    "self.audio_speaker.set_volume",
                                    json!({"volume": v.min(100)}),
                                )
                                .await?;
                                replayed = true;
                            }
                            if let Some(b) = prefs.brightness {
                                if self
                                    .device_mcp
                                    .as_ref()
                                    .is_some_and(|d| d.has_tool("self.screen.set_brightness"))
                                {
                                    self.send_quiet_device_call(
                                        socket,
                                        "self.screen.set_brightness",
                                        json!({"brightness": b.min(100)}),
                                    )
                                    .await?;
                                    replayed = true;
                                } else if self
                                    .device_mcp
                                    .as_ref()
                                    .is_some_and(|d| d.has_tool("self.disp.setbacklight"))
                                {
                                    let level = ((b.min(100) as u16) * 255) / 100;
                                    self.send_quiet_device_call(
                                        socket,
                                        "self.disp.setbacklight",
                                        json!({"level": level}),
                                    )
                                    .await?;
                                    replayed = true;
                                }
                            }
                            if let Some(th) = prefs.theme
                                && self
                                    .device_mcp
                                    .as_ref()
                                    .is_some_and(|d| d.has_tool("self.screen.set_theme"))
                            {
                                self.send_quiet_device_call(
                                    socket,
                                    "self.screen.set_theme",
                                    json!({"theme": th}),
                                )
                                .await?;
                                replayed = true;
                            }
                            if let Some(mode) = prefs.talk_mode
                                && self
                                    .device_mcp
                                    .as_ref()
                                    .is_some_and(|d| d.has_tool("self.set_press_to_talk"))
                            {
                                self.send_quiet_device_call(
                                    socket,
                                    "self.set_press_to_talk",
                                    json!({"mode": mode}),
                                )
                                .await?;
                                replayed = true;
                            }
                            if replayed {
                                self.dispatch_device_request(
                                    socket,
                                    crate::DeviceRequest::RefreshInfo,
                                )
                                .await?;
                            }
                        }
                        let ready_deferred = self
                            .device_mcp
                            .as_mut()
                            .map(|d| std::mem::take(&mut d.deferred_requests))
                            .unwrap_or_default();
                        for req in ready_deferred {
                            self.dispatch_any_device_request(socket, req).await?;
                        }
                        Ok(())
                    }
                }
            }
            Some(McpPending::Call {
                reply,
                camera_dispatched_at,
                simulated_camera,
            }) => {
                let camera = simulated_camera.and_then(|waiting| waiting.upgrade());
                let mut text = device_call_result_text(&payload, camera.as_deref());
                if let Some(dispatched_at) = camera_dispatched_at {
                    let is_err = payload.get("error").is_some()
                        || payload
                            .pointer("/result/isError")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                    if is_err && !text.contains("Failed to capture photo") {
                        if let Some(fail) = self.shared.vision_failures.take(
                            self.device_id,
                            dispatched_at,
                            std::time::Instant::now(),
                        ) {
                            text = fail.to_llm_message().to_owned();
                        }
                    } else if !is_err {
                        self.shared.vision_failures.clear(self.device_id);
                    }
                }
                let _ = reply.send(text);
                Ok(())
            }
            Some(McpPending::Snapshot(kind)) if kind == crate::SNAPSHOT_INFO => {
                // n161：`self.get_system_info` 回的是开机 OTA 上报的同一份 JSON（含开机以来最低剩余内存
                // `minimum_free_heap_size`）；只认完整的 JSON 对象，报错或残缺时保留原快照。
                // 无 token 免重启宽限会话下改写 `SNAPSHOT_INFO_LIVE`，只更新 info_json、不改 info_at，
                // 避免在线刷新设备信息把 n133 免重启宽限期提前关掉。
                if let Some(text) = system_info_json(&payload) {
                    let snapshot_kind = if self.vision_token.is_none() {
                        crate::SNAPSHOT_INFO_LIVE
                    } else {
                        kind
                    };
                    self.shared
                        .schedule_device_snapshot(self.device_id, snapshot_kind, text);
                }
                Ok(())
            }
            Some(McpPending::Snapshot(kind)) => {
                let text = device_result_text(&payload);
                self.shared
                    .schedule_device_snapshot(self.device_id, kind, text);
                Ok(())
            }
            Some(McpPending::Quiet(tool)) => {
                if payload.get("error").is_some()
                    || payload
                        .pointer("/result/isError")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                {
                    let msg = device_result_text(&payload);
                    self.event(
                        EventRecord::warn(
                            DiagCategory::Device,
                            format!("桌面端请求 {tool} 未成功：设备回复了错误"),
                        )
                        .hint("设备固件可能不支持这个操作，或设备正忙：稍后再试，必要时升级固件")
                        .detail(&msg),
                    );
                }
                Ok(())
            }
            Some(McpPending::Ping) => Ok(()),
            Some(McpPending::Control {
                tool,
                is_ping,
                content_sent,
                guard,
                delivery_on_ok,
                deferred_oled_card,
                on_ok_preview,
                snapshot_status,
                ack,
                ..
            }) => {
                if ack.is_closed() {
                    let _ = guard.state.cancel_and_was_dispatched();
                    return Ok(());
                }
                if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                    let sent = content_sent && guard.state.cancel_and_was_dispatched();
                    self.pending_close_acks.push((sent, ack));
                    return Err("设备授权已撤销".into());
                }
                if is_ping {
                    return self
                        .complete_deferred_oled_or_ack(
                            socket,
                            deferred_oled_card,
                            delivery_on_ok,
                            &guard,
                            ack,
                        )
                        .await;
                }
                let is_error = payload.get("error").is_some()
                    || payload
                        .pointer("/result/isError")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                if is_error {
                    let msg = device_result_text(&payload);
                    self.event(
                        EventRecord::warn(
                            DiagCategory::Device,
                            format!("桌面端请求 {tool} 未成功：设备回复了错误"),
                        )
                        .hint("设备固件可能不支持这个操作，或设备正忙：稍后再试，必要时升级固件")
                        .detail(&msg),
                    );
                    let _ = ack.send(Err(format!("设备返回错误：{msg}")));
                    Ok(())
                } else {
                    if snapshot_status {
                        let text = device_result_text(&payload);
                        self.shared.schedule_device_snapshot(
                            self.device_id,
                            crate::SNAPSHOT_STATUS,
                            text,
                        );
                    }
                    if let Some((hold_url, busy_card)) = on_ok_preview
                        && guard.can_write_now()
                    {
                        let now = Instant::now();
                        let subtitle = busy_card
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|card| format!("[预览] {card}"));
                        self.screen.set_preview_hold(Some(PreviewHold {
                            url: hold_url,
                            subtitle,
                            until: now + self.shared.config.preview_hold_duration,
                            next_refresh: now + self.shared.config.preview_hold_interval,
                            paused_by_speech: false,
                            stash_epoch: 0,
                        }));
                        if let Some(card) = busy_card {
                            if self.busy() {
                                self.screen.pending_oled_preview = Some(card);
                            } else {
                                match self
                                    .send_stt_guarded(
                                        socket,
                                        format!("[预览] {card}"),
                                        &guard,
                                        true,
                                    )
                                    .await
                                {
                                    Ok(true) => {}
                                    Ok(false) => {
                                        if !self
                                            .permission
                                            .load(std::sync::atomic::Ordering::Acquire)
                                        {
                                            self.pending_close_acks.push((true, ack));
                                            return Err("设备授权已撤销".into());
                                        }
                                    }
                                    Err(err) => {
                                        self.pending_close_acks.push((true, ack));
                                        return Err(err);
                                    }
                                }
                            }
                        }
                    }
                    self.complete_deferred_oled_or_ack(
                        socket,
                        deferred_oled_card,
                        delivery_on_ok,
                        &guard,
                        ack,
                    )
                    .await
                }
            }
            Some(McpPending::Reboot {
                guard,
                ack,
                deadline,
            }) => {
                if ack.is_closed() {
                    let _ = guard.state.cancel_and_was_dispatched();
                    return Ok(());
                }
                if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                    let _ = guard.state.cancel_and_was_dispatched();
                    self.pending_close_acks.push((false, ack));
                    return Err("设备授权已撤销".into());
                }
                if !guard.can_write_now() || Instant::now() >= deadline {
                    let _ = guard.state.cancel_and_was_dispatched();
                    let _ = ack.send(Err(format!(
                        "设备 {} 控制等待超时，重启请求未下发（当前会话尚未断开）",
                        self.device_id
                    )));
                    return Ok(());
                }
                let Some(device) = self.device_mcp.as_mut() else {
                    let _ = ack.send(Err(
                        "该设备未启用设备端 MCP，不支持从电脑控制（请求未下发）".into(),
                    ));
                    return Ok(());
                };
                let reboot_payload = device.request_untracked(
                    "tools/call",
                    json!({ "name": "self.reboot", "arguments": {} }),
                );
                self.event("桌面端请求：self.reboot");
                let sent = match self
                    .send_mcp_guarded(socket, reboot_payload, Some((guard.clone(), true)))
                    .await
                {
                    Ok(sent) => sent,
                    Err(err) => {
                        let was_sent = guard.state.cancel_and_was_dispatched();
                        self.pending_close_acks.push((was_sent, ack));
                        return Err(err);
                    }
                };
                if !sent {
                    if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                        let was_sent = guard.state.cancel_and_was_dispatched();
                        self.pending_close_acks.push((was_sent, ack));
                        return Err("设备授权已撤销".into());
                    }
                    let _ = ack.send(Err(format!(
                        "设备 {} 控制等待超时，重启请求未下发（当前会话尚未断开）",
                        self.device_id
                    )));
                    return Ok(());
                }
                let now = Instant::now();
                self.probe_sent_at = Some(now);
                self.probe_deadline = Some(now + self.shared.config.device_control_timeout);
                if self.mqtt {
                    let Some(rx) = socket.enqueue_mqtt_flush() else {
                        let was_sent = guard.state.cancel_and_was_dispatched();
                        self.pending_close_acks.push((was_sent, ack));
                        return Err("发送失败".into());
                    };
                    self.pending_mqtt_flush.push(PendingMqttFlush {
                        rx,
                        content_sent: true,
                        guard,
                        delivery: crate::DeviceDelivery::Confirmed,
                        deferred_oled_card: None,
                        ack,
                        deadline,
                    });
                    return Ok(());
                }
                let _ = ack.send(Ok(crate::DeviceDelivery::Confirmed));
                Ok(())
            }
            Some(McpPending::ScreenInfo) => {
                let text = device_result_text(&payload);
                if let Ok(info) = serde_json::from_str::<Value>(&text) {
                    let mono = info.get("monochrome").and_then(Value::as_bool);
                    let width = info
                        .get("width")
                        .and_then(Value::as_u64)
                        .and_then(|v| u32::try_from(v).ok())
                        .filter(|v| (64..=1024).contains(v));
                    let height = info
                        .get("height")
                        .and_then(Value::as_u64)
                        .and_then(|v| u32::try_from(v).ok())
                        .filter(|v| (32..=1024).contains(v));
                    if let Some(dev) = self.device_mcp.as_mut() {
                        if mono.is_some() {
                            dev.screen_monochrome = mono;
                        }
                        if let (Some(w), Some(h)) = (width, height) {
                            dev.screen_size = Some((w, h));
                        }
                    }
                    self.shared
                        .state
                        .set_screen_info(self.session_id, mono, width, height);
                }
                Ok(())
            }
            Some(McpPending::CameraCapture { ticket }) => {
                let is_rpc_error = payload.get("error").is_some();
                let is_tool_error = payload
                    .pointer("/result/isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let text = device_result_text(&payload);
                let json_fail_message = if !is_rpc_error && !is_tool_error {
                    serde_json::from_str::<Value>(&text)
                        .ok()
                        .filter(|v| v.get("success").and_then(Value::as_bool) == Some(false))
                        .map(|v| {
                            v.get("message")
                                .or_else(|| v.pointer("/error/message"))
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .unwrap_or_else(|| text.clone())
                        })
                } else {
                    None
                };
                if is_rpc_error || is_tool_error || json_fail_message.is_some() {
                    let detail = json_fail_message.unwrap_or(text);
                    let human = if detail.contains("Failed to connect to explain URL") {
                        format!(
                            "设备无法连接电脑视觉接口（{detail}），请检查电脑防火墙是否放行端口 {}",
                            self.shared.http_port
                        )
                    } else if detail.contains("Failed to capture photo") {
                        CAPTURE_FAILED_HINT.into()
                    } else {
                        detail
                    };
                    self.shared.camera_preview.record_error(
                        self.device_id,
                        Some(&ticket),
                        human.clone(),
                    );
                    self.event(EventRecord::warn(
                        DiagCategory::Device,
                        format!("摄像头抓拍未成功：{human}"),
                    ));
                    // n161：失败后顺带读一次设备的最低剩余内存，设备信息里能看到是不是内存见底
                    return self.request_system_info(socket).await;
                }
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// 2026-11-02：记录设备实际使用的拾音模式（每次开始拾音写一次，条数有界）。
    /// 这是判断设备端 AEC 是否开启的行为证据：固件的 `GetDefaultListeningMode()` 在 AEC
    /// 开启时返回 `realtime`、关闭时返回 `auto`，所以 `mode` 比固件自称可靠。
    /// 只记录、不做任何门禁。
    pub(super) fn record_listen_mode(&mut self, manual: bool, realtime: bool) {
        let mode = if realtime {
            "realtime"
        } else if manual {
            "manual"
        } else {
            "auto"
        };
        let snapshot = json!({ "mode": mode }).to_string();
        self.shared
            .schedule_device_snapshot(self.device_id, crate::SNAPSHOT_LISTEN, snapshot);
    }

    /// 清理已被调用方放弃或被底层 `writer_task` 因超时/取消/撤权而拦截未写出的确认请求；
    /// 若因授权已撤销而拦截，推入 `pending_close_acks` 并返回 `true` 通知会话层立即退出下线。
    pub(super) fn drain_skipped_unsent_confirmed(&mut self) -> bool {
        let dev_id = self.device_id;
        let permitted = self.permission.load(std::sync::atomic::Ordering::Acquire);
        let mut revoked_hit = false;
        if let Some(dev) = self.device_mcp.as_mut() {
            dev.drop_cancelled_deferred();
            let drop_ids: Vec<u64> = dev
                .pending
                .iter()
                .filter_map(|(id, (_, pending))| match pending {
                    McpPending::Control { guard, ack, .. }
                    | McpPending::Reboot { guard, ack, .. } => {
                        let unsent_skipped = !guard.was_dispatched()
                            && guard
                                .skipped_unsent
                                .load(std::sync::atomic::Ordering::Acquire);
                        let closed_unsent = ack.is_closed() && !guard.was_dispatched();
                        (unsent_skipped || closed_unsent).then_some(*id)
                    }
                    _ => None,
                })
                .collect();
            for id in drop_ids {
                if let Some((_, pending)) = dev.pending.remove(&id) {
                    match pending {
                        McpPending::Control { guard, ack, .. } => {
                            let _ = guard.state.cancel_and_was_dispatched();
                            if !ack.is_closed() {
                                if !permitted {
                                    self.pending_close_acks.push((false, ack));
                                    revoked_hit = true;
                                } else {
                                    let _ = ack.send(Err(format!(
                                        "设备 {dev_id} 控制等待超时，请求未下发（当前会话尚未断开）"
                                    )));
                                }
                            }
                        }
                        McpPending::Reboot { guard, ack, .. } => {
                            let _ = guard.state.cancel_and_was_dispatched();
                            if !ack.is_closed() {
                                if !permitted {
                                    self.pending_close_acks.push((false, ack));
                                    revoked_hit = true;
                                } else {
                                    let _ = ack.send(Err(format!(
                                        "设备 {dev_id} 控制等待超时，重启请求未下发（当前会话尚未断开）"
                                    )));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        let mut kept_ws = Vec::with_capacity(self.pending_ws_ack.len());
        for item in self.pending_ws_ack.drain(..) {
            if item.ack.is_closed() {
                let _ = item.guard.state.cancel_and_was_dispatched();
            } else {
                kept_ws.push(item);
            }
        }
        self.pending_ws_ack = kept_ws;

        let mut kept_mqtt = Vec::with_capacity(self.pending_mqtt_flush.len());
        for item in self.pending_mqtt_flush.drain(..) {
            if item.ack.is_closed() {
                let _ = item.guard.state.cancel_and_was_dispatched();
            } else if !item.guard.was_dispatched()
                && item
                    .guard
                    .skipped_unsent
                    .load(std::sync::atomic::Ordering::Acquire)
            {
                let _ = item.guard.state.cancel_and_was_dispatched();
                if !permitted {
                    self.pending_close_acks.push((false, item.ack));
                    revoked_hit = true;
                } else {
                    let _ = item.ack.send(Err(format!(
                        "设备 {dev_id} 控制等待超时，请求未下发（当前会话尚未断开）"
                    )));
                }
            } else {
                kept_mqtt.push(item);
            }
        }
        self.pending_mqtt_flush = kept_mqtt;
        revoked_hit
    }

    /// 清理超过 `pending_ttl` 仍未应答的设备端 MCP 请求。
    /// `Initialize` / `ToolsList` 超时只重置在途状态并释放滞留抓拍请求，不把 `device_tools_ready` 标为完成，
    /// 以便后续 `SyncTools` 重试而不会把暂时无响应误报为“固件不支持”。
    /// 若超时时有需要设备端 MCP 的桌面端 `Confirmed` 控制请求正在等握手，返回 `true` 通知会话层立即按设备无响应断开（先关会话再释放 `ack`）。
    pub(super) fn prune_stalled_device_mcp(&mut self) -> bool {
        let is_mqtt = self.mqtt;
        let stalled_deferred = if let Some(device) = self.device_mcp.as_mut()
            && device.prune_pending(Instant::now())
        {
            device.drop_cancelled_deferred();
            let unconfirmed_mqtt = device.mcp_support_unconfirmed(is_mqtt);
            if device.deferred_requests.iter().any(|r| match r {
                crate::DeviceRequest::Confirmed { inner, .. } => {
                    !unconfirmed_mqtt
                        || !matches!(
                            **inner,
                            crate::DeviceRequest::PreviewScreen { .. }
                                | crate::DeviceRequest::ShowScene { .. }
                        )
                }
                _ => false,
            }) {
                return true;
            }
            let all = std::mem::take(&mut device.deferred_requests);
            let (keep_previews, evicted): (Vec<_>, Vec<_>) = all.into_iter().partition(|r| {
                unconfirmed_mqtt
                    && matches!(
                        r,
                        crate::DeviceRequest::Confirmed { inner, .. }
                            if matches!(
                                **inner,
                                crate::DeviceRequest::PreviewScreen { .. }
                                    | crate::DeviceRequest::ShowScene { .. }
                            )
                    )
            });
            device.deferred_requests = keep_previews;
            Some(evicted)
        } else {
            None
        };
        if let Some(deferred) = stalled_deferred {
            for req in deferred {
                if let crate::DeviceRequest::CapturePhoto { ticket } = req {
                    self.shared.camera_preview.record_error(
                        self.device_id,
                        Some(&ticket),
                        "设备端 MCP 握手或工具列表同步超时，请稍后再试".into(),
                    );
                }
            }
        }
        false
    }

    async fn send_preview_card_guarded(
        &mut self,
        socket: &mut crate::link::Link,
        card: String,
        guard: &crate::ConfirmedWriteGuard,
    ) -> Result<bool, String> {
        self.screen.set_preview_hold(None);
        if matches!(self.phase, Phase::Listening(_)) {
            self.event("向小智 OLED 屏幕静默刷新雕刻预览参数字幕");
            self.send_stt_guarded(socket, format!("[预览] {card}"), guard, true)
                .await
        } else {
            self.event("向小智 OLED 屏幕推送雕刻预览文字卡");
            let alert = ServerMessage::Alert {
                status: "雕刻预览".into(),
                message: card,
                emotion: "cool".into(),
            };
            send_json_guarded(socket, &alert, Some((guard.clone(), true))).await
        }
    }

    pub(super) async fn complete_deferred_oled_or_ack(
        &mut self,
        socket: &mut crate::link::Link,
        deferred_oled_card: Option<String>,
        fallback_delivery: crate::DeviceDelivery,
        guard: &crate::ConfirmedWriteGuard,
        ack: oneshot::Sender<Result<crate::DeviceDelivery, String>>,
    ) -> Result<(), String> {
        if ack.is_closed() {
            let _ = guard.state.cancel_and_was_dispatched();
            return Ok(());
        }
        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
            let was_sent = guard.state.cancel_and_was_dispatched();
            self.pending_close_acks.push((was_sent, ack));
            return Err("设备授权已撤销".into());
        }
        let Some(card) = deferred_oled_card else {
            let _ = ack.send(Ok(fallback_delivery));
            return Ok(());
        };
        if self.busy() {
            if !guard.try_begin_write(false) {
                if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                    self.pending_close_acks.push((false, ack));
                    return Err("设备授权已撤销".into());
                }
                let _ = ack.send(Err(format!(
                    "设备 {} 控制等待超时，请求未下发（当前会话尚未断开）",
                    self.device_id
                )));
                return Ok(());
            }
            if ack.send(Ok(crate::DeviceDelivery::Queued)).is_ok() {
                self.screen.set_preview_hold(None);
                self.screen.pending_oled_preview = Some(card);
                self.event("已暂存小智 OLED 雕刻预览文字卡（本轮语音播完后自动上屏）");
            }
            return Ok(());
        }
        // 确认在途期间本轮语音已播完回到空闲/聆听态：不再写入无人消费的暂存槽，经门禁当场补发文字卡，
        // 并对补发出的这一帧重新走对端 Pong / MCP 探活 / MQTT flush 确认（此前的探活回包仅确认了补发前的连接）
        let sent = match self.send_preview_card_guarded(socket, card, guard).await {
            Ok(sent) => sent,
            Err(err) => {
                let was_sent = guard.state.cancel_and_was_dispatched();
                self.pending_close_acks.push((was_sent, ack));
                return Err(err);
            }
        };
        if !sent {
            let was_sent = guard.state.cancel_and_was_dispatched();
            if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                self.pending_close_acks.push((was_sent, ack));
                return Err("设备授权已撤销".into());
            }
            let _ = ack.send(Err(format!(
                "设备 {} 控制等待超时，请求未下发（当前会话尚未断开）",
                self.device_id
            )));
            return Ok(());
        }
        self.confirm_non_mcp_delivery(
            socket,
            "preview_screen",
            true,
            crate::DeviceDelivery::Sent,
            None,
            guard.clone(),
            ack,
        )
        .await
    }

    pub(super) fn next_non_mcp_preview_fallback_wake(&self) -> Option<Instant> {
        let dev = self
            .device_mcp
            .as_ref()
            .filter(|d| d.mcp_support_unconfirmed(self.mqtt))?;
        let sent = dev.first_init_sent_at()?;
        let pending_ttl = dev.pending_ttl;
        dev.deferred_requests
            .iter()
            .filter_map(|req| match req {
                crate::DeviceRequest::Confirmed {
                    inner,
                    deadline,
                    ack,
                    ..
                } if !ack.is_closed()
                    && matches!(
                        **inner,
                        crate::DeviceRequest::PreviewScreen { .. }
                            | crate::DeviceRequest::ShowScene { .. }
                    ) =>
                {
                    Some(mqtt_non_mcp_fallback_at(sent, pending_ttl, *deadline))
                }
                _ => None,
            })
            .min()
    }

    pub(super) async fn flush_non_mcp_deferred_previews_if_due(
        &mut self,
        socket: &mut crate::link::Link,
        now: Instant,
    ) -> Result<(), String> {
        let is_mqtt = self.mqtt;
        let ready = if let Some(dev) = self
            .device_mcp
            .as_mut()
            .filter(|d| d.mcp_support_unconfirmed(is_mqtt))
            && let Some(sent) = dev.first_init_sent_at()
        {
            let pending_ttl = dev.pending_ttl;
            let all = std::mem::take(&mut dev.deferred_requests);
            let (previews, keep): (Vec<_>, Vec<_>) = all.into_iter().partition(|req| {
                matches!(
                    req,
                    crate::DeviceRequest::Confirmed { inner, deadline, ack, .. }
                        if !ack.is_closed()
                            && now < *deadline
                            && now >= mqtt_non_mcp_fallback_at(sent, pending_ttl, *deadline)
                            && matches!(
                                **inner,
                                crate::DeviceRequest::PreviewScreen { .. }
                                    | crate::DeviceRequest::ShowScene { .. }
                            )
                )
            });
            dev.deferred_requests = keep;
            previews
        } else {
            Vec::new()
        };
        for req in ready {
            self.dispatch_any_device_request(socket, req).await?;
        }
        Ok(())
    }

    pub(super) fn fail_pending_confirmed_on_close(
        &mut self,
        requests_rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::DeviceRequest>,
        reason: &str,
    ) {
        let revoked = reason == "设备授权已撤销";
        let dev_id = self.device_id;
        let send_unsent = |ack: oneshot::Sender<Result<crate::DeviceDelivery, String>>| {
            if ack.is_closed() {
                return;
            }
            if revoked {
                let _ = ack.send(Err("设备授权已撤销，请求未下发".into()));
            } else {
                let _ = ack.send(Err(format!(
                    "设备 {dev_id} 无响应或已断开（{reason}），请求未下发，已标记离线"
                )));
            }
        };
        let send_unknown = |ack: oneshot::Sender<Result<crate::DeviceDelivery, String>>| {
            if ack.is_closed() {
                return;
            }
            if revoked {
                let _ = ack.send(Err("设备授权已撤销，指令已发出但执行结果未知".into()));
            } else {
                let _ = ack.send(Err(format!(
                    "设备 {dev_id} 无响应或已断开（{reason}），指令已发出但执行结果未知，已标记离线"
                )));
            }
        };
        while let Ok(req) = requests_rx.try_recv() {
            if let crate::DeviceRequest::Confirmed { state, ack, .. } = req {
                if state.cancel_and_was_dispatched() {
                    send_unknown(ack);
                } else {
                    send_unsent(ack);
                }
            }
        }
        for (sent, ack) in self.pending_close_acks.drain(..) {
            if sent {
                send_unknown(ack);
            } else {
                send_unsent(ack);
            }
        }
        if let Some(mut dev) = self.device_mcp.take() {
            for req in dev.deferred_requests.drain(..) {
                if let crate::DeviceRequest::Confirmed { state, ack, .. } = req {
                    if state.cancel_and_was_dispatched() {
                        send_unknown(ack);
                    } else {
                        send_unsent(ack);
                    }
                }
            }
            for (_, (_, pending)) in dev.pending.drain() {
                match pending {
                    McpPending::Reboot { guard, ack, .. } => {
                        if guard.state.cancel_and_was_dispatched() {
                            send_unknown(ack);
                        } else {
                            send_unsent(ack);
                        }
                    }
                    McpPending::Control {
                        content_sent,
                        guard,
                        ack,
                        ..
                    } => {
                        if content_sent && guard.state.cancel_and_was_dispatched() {
                            send_unknown(ack);
                        } else {
                            let _ = guard.state.cancel_and_was_dispatched();
                            send_unsent(ack);
                        }
                    }
                    _ => {}
                }
            }
        }
        for item in self.pending_ws_ack.drain(..) {
            if item.content_sent && item.guard.state.cancel_and_was_dispatched() {
                send_unknown(item.ack);
            } else {
                let _ = item.guard.state.cancel_and_was_dispatched();
                send_unsent(item.ack);
            }
        }
        for item in self.pending_mqtt_flush.drain(..) {
            if item.content_sent && item.guard.state.cancel_and_was_dispatched() {
                send_unknown(item.ack);
            } else {
                let _ = item.guard.state.cancel_and_was_dispatched();
                send_unsent(item.ack);
            }
        }
    }

    /// 桌面端请求（2026-11-02）：刷新设备信息 / 重启设备。设备自带 MCP 未就绪时只记事件。
    pub(super) async fn on_device_request(
        &mut self,
        socket: &mut crate::link::Link,
        request: crate::DeviceRequest,
    ) -> Result<(), String> {
        if self.prune_stalled_device_mcp() {
            return Err("设备无响应（可能已断电或断开 Wi-Fi）".into());
        }
        if let crate::DeviceRequest::InjectText {
            text,
            simulated,
            auth,
            reply,
        } = request
        {
            return self
                .handle_inject_text(socket, text, simulated, auth, reply)
                .await;
        }
        if let crate::DeviceRequest::InjectAudio {
            pcm,
            sample_rate,
            frame_ms,
            lead_silence_ms,
            tail_silence_ms,
            auth,
            reply,
        } = request
        {
            return self
                .handle_inject_audio(
                    pcm,
                    sample_rate,
                    frame_ms,
                    lead_silence_ms,
                    tail_silence_ms,
                    auth,
                    reply,
                )
                .await;
        }
        if let crate::DeviceRequest::Confirmed {
            inner,
            deadline,
            state,
            ack,
        } = request
        {
            if ack.is_closed() || state.is_cancelled() {
                let _ = state.cancel_and_was_dispatched();
                return Ok(());
            }
            if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                let _ = state.cancel_and_was_dispatched();
                self.pending_close_acks.push((false, ack));
                return Err("设备授权已撤销".into());
            }
            let now = Instant::now();
            if now >= deadline {
                let _ = state.cancel_and_was_dispatched();
                let _ = ack.send(Err(format!(
                    "设备 {} 控制等待超时，请求未下发（当前会话尚未断开）",
                    self.device_id
                )));
                return Ok(());
            }
            let is_mqtt = self.mqtt;
            let non_mcp_preview_ready = matches!(
                *inner,
                crate::DeviceRequest::PreviewScreen { .. } | crate::DeviceRequest::ShowScene { .. }
            ) && (self.device_mcp.is_none()
                || self.device_mcp.as_ref().is_some_and(|d| {
                    d.mcp_support_unconfirmed(is_mqtt)
                        && d.first_init_sent_at().is_some_and(|sent| {
                            now >= mqtt_non_mcp_fallback_at(sent, d.pending_ttl, deadline)
                        })
                }));
            if non_mcp_preview_ready {
                return self
                    .dispatch_confirmed_device_request(socket, *inner, deadline, state, ack)
                    .await;
            }
            let (should_send_init, tools_list_payload) = match self.device_mcp.as_mut() {
                Some(device) if !device.ready => {
                    device.drop_cancelled_deferred();
                    if device.deferred_requests.len() < 16 {
                        device
                            .deferred_requests
                            .push(crate::DeviceRequest::Confirmed {
                                inner,
                                deadline,
                                state,
                                ack,
                            });
                    } else {
                        let _ = state.cancel_and_was_dispatched();
                        let _ =
                            ack.send(Err("设备待处理请求过多，请稍后再试（请求未下发）".into()));
                    }
                    let init = !device.init_sent;
                    let list = (!init && device.initialized && !device.tools_list_in_flight())
                        .then(|| {
                            device.pages = 0;
                            device.tools.clear();
                            device.request(
                                "tools/list",
                                json!({"withUserTools": true}),
                                McpPending::ToolsList,
                            )
                        });
                    (init, list)
                }
                Some(_) => {
                    return self
                        .dispatch_confirmed_device_request(socket, *inner, deadline, state, ack)
                        .await;
                }
                None => {
                    let _ = ack.send(Err(
                        "该设备未启用设备端 MCP，不支持从电脑控制（请求未下发）".into(),
                    ));
                    return Ok(());
                }
            };
            if should_send_init {
                return self.send_mcp_initialize(socket).await;
            }
            if let Some(list) = tools_list_payload {
                return self.send_mcp(socket, list).await;
            }
            return Ok(());
        }
        if let crate::DeviceRequest::ShowScene { scene, style } = request {
            return self.show_scene_request(socket, scene, style).await;
        }
        if let crate::DeviceRequest::TimerReminder { id, speech } = request {
            enqueue_bounded_notice(
                &mut self.pending_timers,
                PendingTimer {
                    id,
                    speech,
                    attempts: 0,
                    retry_after: None,
                },
                |a, b| a.id == b.id,
            );
            return Ok(());
        }
        if matches!(request, crate::DeviceRequest::PreviewScreen { .. })
            && self.device_mcp.is_none()
        {
            return self.dispatch_device_request(socket, request).await;
        }
        let (should_send_init, tools_list_payload) = match self.device_mcp.as_mut() {
            Some(device)
                if !device.initialized
                    || (!device.ready && request_waits_for_tools_list(&request)) =>
            {
                if matches!(request, crate::DeviceRequest::SyncTools)
                    && device
                        .deferred_requests
                        .iter()
                        .any(|r| matches!(r, crate::DeviceRequest::SyncTools))
                {
                    // 已有排队中的 SyncTools，保持幂等不挤占延迟队列
                } else if device.deferred_requests.len() < 16 {
                    device.deferred_requests.push(request);
                } else if let crate::DeviceRequest::CapturePhoto { ticket } = request {
                    self.shared.camera_preview.record_error(
                        self.device_id,
                        Some(&ticket),
                        "设备待处理请求过多，请稍后再试".into(),
                    );
                }
                let init = !device.init_sent;
                let list =
                    (!init && device.initialized && !device.tools_list_in_flight()).then(|| {
                        device.pages = 0;
                        device.tools.clear();
                        device.request(
                            "tools/list",
                            json!({"withUserTools": true}),
                            McpPending::ToolsList,
                        )
                    });
                (init, list)
            }
            Some(_) => {
                return self.dispatch_device_request(socket, request).await;
            }
            None => {
                if let crate::DeviceRequest::CapturePhoto { ticket } = request {
                    self.shared.camera_preview.record_error(
                        self.device_id,
                        Some(&ticket),
                        "该设备未启用设备端 MCP，不支持摄像头抓拍".into(),
                    );
                }
                self.event(
                    EventRecord::warn(
                        DiagCategory::Device,
                        "设备没有提供自带 MCP，桌面端请求已忽略",
                    )
                    .hint("这台设备的固件不支持从电脑控制：升级到支持设备端 MCP 的小智固件"),
                );
                return Ok(());
            }
        };
        if should_send_init {
            return self.send_mcp_initialize(socket).await;
        }
        if let Some(list) = tools_list_payload {
            return self.send_mcp(socket, list).await;
        }
        Ok(())
    }

    /// n161：设备支持 user-only 的 `self.get_system_info` 时请求一次，回包写成设备信息快照（含最低剩余内存）。
    async fn request_system_info(&mut self, socket: &mut crate::link::Link) -> Result<(), String> {
        self.request_system_info_guarded(socket, None).await
    }

    async fn request_system_info_guarded(
        &mut self,
        socket: &mut crate::link::Link,
        guard: Option<&crate::ConfirmedWriteGuard>,
    ) -> Result<(), String> {
        if guard.is_some_and(|g| !g.can_write_now()) {
            return Ok(());
        }
        let Some(device) = self
            .device_mcp
            .as_mut()
            .filter(|d| d.has_tool("self.get_system_info"))
        else {
            return Ok(());
        };
        let (id, now, payload) = device.prepare_request(
            "tools/call",
            json!({ "name": "self.get_system_info", "arguments": {} }),
        );
        let sent = self
            .send_mcp_guarded(socket, payload, guard.map(|g| (g.clone(), false)))
            .await?;
        if sent && let Some(dev) = self.device_mcp.as_mut() {
            dev.commit_pending(id, now, McpPending::Snapshot(crate::SNAPSHOT_INFO));
        }
        Ok(())
    }

    pub(super) async fn send_liveness_probe(
        &mut self,
        socket: &mut crate::link::Link,
    ) -> Result<(), String> {
        let sent_at = Instant::now();
        if !self.mqtt {
            socket
                .send(Message::Ping(Vec::new().into()))
                .await
                .map_err(|_| "发送失败".to_owned())?;
        } else if let Some(device) = self.device_mcp.as_mut() {
            let payload = if device.initialized && device.has_tool("self.get_device_status") {
                device.request(
                    "tools/call",
                    json!({ "name": "self.get_device_status", "arguments": {} }),
                    McpPending::Ping,
                )
            } else {
                device.request("ping", json!({}), McpPending::Ping)
            };
            self.send_mcp(socket, payload).await?;
        } else {
            return Ok(());
        }
        self.probe_sent_at = Some(sent_at);
        self.probe_deadline = Some(sent_at + self.shared.config.liveness_probe_timeout);
        Ok(())
    }

    async fn send_confirmed_device_call(
        &mut self,
        socket: &mut crate::link::Link,
        tool: &'static str,
        arguments: Value,
        meta: ConfirmedCallMeta,
    ) -> Result<bool, String> {
        let Some(device) = self.device_mcp.as_mut() else {
            let _ = meta.guard.state.cancel_and_was_dispatched();
            let _ = meta.ack.send(Err(
                "该设备未启用设备端 MCP，不支持从电脑控制（请求未下发）".into(),
            ));
            return Ok(false);
        };
        let (id, now, payload) = if meta.is_ping {
            if device.has_tool("self.get_device_status") {
                device.prepare_request(
                    "tools/call",
                    json!({ "name": "self.get_device_status", "arguments": {} }),
                )
            } else {
                device.prepare_request("ping", json!({}))
            }
        } else {
            device.prepare_request(
                "tools/call",
                json!({ "name": tool, "arguments": arguments }),
            )
        };
        let guard_for_send = Some((meta.guard.clone(), meta.content_sent && !meta.is_ping));
        let sent = match self.send_mcp_guarded(socket, payload, guard_for_send).await {
            Ok(sent) => sent,
            Err(err) => {
                let already_sent =
                    meta.content_sent && meta.guard.state.cancel_and_was_dispatched();
                self.pending_close_acks.push((already_sent, meta.ack));
                return Err(err);
            }
        };
        if !sent {
            let already_sent = meta.content_sent && meta.guard.state.cancel_and_was_dispatched();
            if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                self.pending_close_acks.push((already_sent, meta.ack));
                return Err("设备授权已撤销".into());
            }
            if already_sent {
                if !meta.ack.is_closed() {
                    self.pending_close_acks.push((true, meta.ack));
                    return Err("设备无响应（可能已断电或断开 Wi-Fi）".into());
                }
                return Ok(false);
            }
            let _ = meta.ack.send(Err(format!(
                "设备 {} 控制等待超时，请求未下发（当前会话尚未断开）",
                self.device_id
            )));
            return Ok(false);
        }
        let deadline = meta.guard.deadline;
        if let Some(device) = self.device_mcp.as_mut() {
            device.commit_pending(
                id,
                now,
                McpPending::Control {
                    tool,
                    is_ping: meta.is_ping,
                    content_sent: meta.content_sent,
                    guard: meta.guard,
                    delivery_on_ok: meta.delivery_on_ok,
                    deferred_oled_card: meta.deferred_oled_card,
                    on_ok_preview: meta.on_ok_preview,
                    snapshot_status: meta.snapshot_status && !meta.is_ping,
                    ack: meta.ack,
                    deadline,
                },
            );
        }
        Ok(true)
    }

    async fn confirm_non_mcp_delivery(
        &mut self,
        socket: &mut crate::link::Link,
        label: &'static str,
        content_sent: bool,
        delivery: crate::DeviceDelivery,
        deferred_oled_card: Option<String>,
        guard: crate::ConfirmedWriteGuard,
        ack: oneshot::Sender<Result<crate::DeviceDelivery, String>>,
    ) -> Result<(), String> {
        if self.device_mcp.as_ref().is_some_and(|d| d.initialized) {
            let _ = self
                .send_confirmed_device_call(
                    socket,
                    label,
                    json!({}),
                    ConfirmedCallMeta {
                        snapshot_status: false,
                        is_ping: true,
                        content_sent,
                        delivery_on_ok: delivery,
                        deferred_oled_card,
                        on_ok_preview: None,
                        guard,
                        ack,
                    },
                )
                .await?;
            return Ok(());
        }
        let deadline = guard.deadline;
        if !self.mqtt {
            if !guard.can_write_now() {
                let already_sent = content_sent && guard.state.cancel_and_was_dispatched();
                if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                    self.pending_close_acks.push((already_sent, ack));
                    return Err("设备授权已撤销".into());
                }
                if already_sent {
                    if !ack.is_closed() {
                        self.pending_close_acks.push((true, ack));
                        return Err("设备无响应（可能已断电或断开 Wi-Fi）".into());
                    }
                    return Ok(());
                }
                let _ = ack.send(Err(format!(
                    "设备 {} 控制等待超时，请求未下发（当前会话尚未断开）",
                    self.device_id
                )));
                return Ok(());
            }
            self.ws_ping_seq = self.ws_ping_seq.wrapping_add(1);
            let nonce = self.ws_ping_seq;
            if !matches!(
                tokio::time::timeout_at(
                    deadline,
                    socket.send(Message::Ping(nonce.to_be_bytes().to_vec().into())),
                )
                .await,
                Ok(Ok(()))
            ) {
                let sent = content_sent && guard.state.cancel_and_was_dispatched();
                self.pending_close_acks.push((sent, ack));
                return Err("发送失败".into());
            }
            self.pending_ws_ack.push(PendingWsAck {
                nonce,
                content_sent,
                guard,
                delivery,
                deferred_oled_card,
                ack,
                deadline,
            });
            return Ok(());
        }
        let Some(rx) = socket.enqueue_mqtt_flush() else {
            let sent = content_sent && guard.state.cancel_and_was_dispatched();
            self.pending_close_acks.push((sent, ack));
            return Err("发送失败".into());
        };
        self.pending_mqtt_flush.push(PendingMqttFlush {
            rx,
            content_sent,
            guard,
            delivery,
            deferred_oled_card,
            ack,
            deadline,
        });
        Ok(())
    }

    async fn request_status_snapshot(
        &mut self,
        socket: &mut crate::link::Link,
        guard: &crate::ConfirmedWriteGuard,
    ) -> Result<(), String> {
        if !guard.can_write_now() {
            return Ok(());
        }
        let Some(device) = self.device_mcp.as_mut() else {
            return Ok(());
        };
        let (id, now, refresh) = device.prepare_request(
            "tools/call",
            json!({ "name": "self.get_device_status", "arguments": {} }),
        );
        let sent = self
            .send_mcp_guarded(socket, refresh, Some((guard.clone(), false)))
            .await?;
        if sent && let Some(dev) = self.device_mcp.as_mut() {
            dev.commit_pending(id, now, McpPending::Snapshot(crate::SNAPSHOT_STATUS));
        }
        Ok(())
    }

    async fn dispatch_confirmed_device_request(
        &mut self,
        socket: &mut crate::link::Link,
        inner: crate::DeviceRequest,
        deadline: Instant,
        state: Arc<crate::ConfirmedWriteState>,
        ack: oneshot::Sender<Result<crate::DeviceDelivery, String>>,
    ) -> Result<(), String> {
        if ack.is_closed() || state.is_cancelled() {
            let _ = state.cancel_and_was_dispatched();
            return Ok(());
        }
        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
            let _ = state.cancel_and_was_dispatched();
            self.pending_close_acks.push((false, ack));
            return Err("设备授权已撤销".into());
        }
        if Instant::now() >= deadline {
            let _ = state.cancel_and_was_dispatched();
            let _ = ack.send(Err(format!(
                "设备 {} 控制等待超时，请求未下发（当前会话尚未断开）",
                self.device_id
            )));
            return Ok(());
        }
        let guard = crate::ConfirmedWriteGuard {
            deadline,
            state,
            permission: self.permission.clone(),
            skipped_unsent: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        match inner {
            crate::DeviceRequest::RefreshInfo => {
                self.event("桌面端请求：self.get_device_status");
                if self
                    .send_confirmed_device_call(
                        socket,
                        "self.get_device_status",
                        json!({}),
                        ConfirmedCallMeta {
                            snapshot_status: true,
                            is_ping: false,
                            content_sent: true,
                            delivery_on_ok: crate::DeviceDelivery::Confirmed,
                            deferred_oled_card: None,
                            on_ok_preview: None,
                            guard: guard.clone(),
                            ack,
                        },
                    )
                    .await?
                {
                    self.request_system_info_guarded(socket, Some(&guard))
                        .await?;
                }
                Ok(())
            }
            crate::DeviceRequest::Reboot => {
                let Some(device) = self.device_mcp.as_mut() else {
                    let _ = guard.state.cancel_and_was_dispatched();
                    let _ = ack.send(Err(
                        "该设备未启用设备端 MCP，不支持从电脑控制（请求未下发）".into(),
                    ));
                    return Ok(());
                };
                // `self.reboot` 执行时固件直接复位不回包：先发一次零副作用探测确认设备当前确实通电在线，
                // 收到回包后再在 `on_device_mcp` 中经 `guard` 复核未超时/未取消/授权有效并下发 `self.reboot`。
                let (id, now, payload) = if device.has_tool("self.get_device_status") {
                    device.prepare_request(
                        "tools/call",
                        json!({ "name": "self.get_device_status", "arguments": {} }),
                    )
                } else {
                    device.prepare_request("ping", json!({}))
                };
                let sent = match self
                    .send_mcp_guarded(socket, payload, Some((guard.clone(), false)))
                    .await
                {
                    Ok(sent) => sent,
                    Err(err) => {
                        let _ = guard.state.cancel_and_was_dispatched();
                        self.pending_close_acks.push((false, ack));
                        return Err(err);
                    }
                };
                if !sent {
                    let _ = guard.state.cancel_and_was_dispatched();
                    if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                        self.pending_close_acks.push((false, ack));
                        return Err("设备授权已撤销".into());
                    }
                    let _ = ack.send(Err(format!(
                        "设备 {} 控制等待超时，重启请求未下发（当前会话尚未断开）",
                        self.device_id
                    )));
                    return Ok(());
                }
                if let Some(device) = self.device_mcp.as_mut() {
                    device.commit_pending(
                        id,
                        now,
                        McpPending::Reboot {
                            guard,
                            ack,
                            deadline,
                        },
                    );
                }
                Ok(())
            }
            crate::DeviceRequest::SetVolume(volume) => {
                let v = volume.min(100);
                self.event(format!("桌面端调节设备音量：{v}%"));
                if self
                    .send_confirmed_device_call(
                        socket,
                        "self.audio_speaker.set_volume",
                        json!({ "volume": v }),
                        ConfirmedCallMeta {
                            snapshot_status: false,
                            is_ping: false,
                            content_sent: true,
                            delivery_on_ok: crate::DeviceDelivery::Confirmed,
                            deferred_oled_card: None,
                            on_ok_preview: None,
                            guard: guard.clone(),
                            ack,
                        },
                    )
                    .await?
                {
                    self.request_status_snapshot(socket, &guard).await?;
                }
                Ok(())
            }
            crate::DeviceRequest::SetBrightness(brightness) => {
                let b = brightness.min(100);
                self.event(format!("桌面端调节屏幕亮度：{b}%"));
                let use_amoled = self.device_mcp.as_ref().is_some_and(|d| {
                    !d.has_tool("self.screen.set_brightness")
                        && d.has_tool("self.disp.setbacklight")
                });
                let sent = if use_amoled {
                    let level = ((b as u16) * 255) / 100;
                    self.send_confirmed_device_call(
                        socket,
                        "self.disp.setbacklight",
                        json!({ "level": level }),
                        ConfirmedCallMeta {
                            snapshot_status: false,
                            is_ping: false,
                            content_sent: true,
                            delivery_on_ok: crate::DeviceDelivery::Confirmed,
                            deferred_oled_card: None,
                            on_ok_preview: None,
                            guard: guard.clone(),
                            ack,
                        },
                    )
                    .await?
                } else {
                    self.send_confirmed_device_call(
                        socket,
                        "self.screen.set_brightness",
                        json!({ "brightness": b }),
                        ConfirmedCallMeta {
                            snapshot_status: false,
                            is_ping: false,
                            content_sent: true,
                            delivery_on_ok: crate::DeviceDelivery::Confirmed,
                            deferred_oled_card: None,
                            on_ok_preview: None,
                            guard: guard.clone(),
                            ack,
                        },
                    )
                    .await?
                };
                if sent {
                    self.request_status_snapshot(socket, &guard).await?;
                }
                Ok(())
            }
            crate::DeviceRequest::SetTheme(theme) => {
                self.event(format!("桌面端切换屏幕主题：{theme}"));
                if self
                    .send_confirmed_device_call(
                        socket,
                        "self.screen.set_theme",
                        json!({ "theme": theme }),
                        ConfirmedCallMeta {
                            snapshot_status: false,
                            is_ping: false,
                            content_sent: true,
                            delivery_on_ok: crate::DeviceDelivery::Confirmed,
                            deferred_oled_card: None,
                            on_ok_preview: None,
                            guard: guard.clone(),
                            ack,
                        },
                    )
                    .await?
                {
                    self.request_status_snapshot(socket, &guard).await?;
                }
                Ok(())
            }
            crate::DeviceRequest::SetTalkMode(mode) => {
                self.event(format!("桌面端切换按键对话模式：{mode}"));
                let sent = self
                    .send_confirmed_device_call(
                        socket,
                        "self.set_press_to_talk",
                        json!({ "mode": mode }),
                        ConfirmedCallMeta {
                            snapshot_status: false,
                            is_ping: false,
                            content_sent: true,
                            delivery_on_ok: crate::DeviceDelivery::Confirmed,
                            deferred_oled_card: None,
                            on_ok_preview: None,
                            guard: guard.clone(),
                            ack,
                        },
                    )
                    .await?;
                if sent
                    && self
                        .device_mcp
                        .as_ref()
                        .is_some_and(|d| d.has_tool("self.get_device_status"))
                {
                    self.request_status_snapshot(socket, &guard).await?;
                }
                Ok(())
            }
            crate::DeviceRequest::ShowScene { scene, style } => {
                if !self.pack_active() {
                    let _ = guard.state.cancel_and_was_dispatched();
                    let _ = ack.send(Err(
                        "该设备尚未启用全屏画风包，无法直接切换全屏场景（请求未下发）".into(),
                    ));
                    return Ok(());
                }
                let name = crate::screen_pack::emotion_name(style, scene);
                let message = ServerMessage::Llm {
                    session_id: self.session_id.into(),
                    text: name.clone(),
                    emotion: name.clone(),
                };
                let sent =
                    match send_json_guarded(socket, &message, Some((guard.clone(), true))).await {
                        Ok(sent) => sent,
                        Err(err) => {
                            let was_sent = guard.state.cancel_and_was_dispatched();
                            self.pending_close_acks.push((was_sent, ack));
                            return Err(err);
                        }
                    };
                if !sent {
                    let was_sent = guard.state.cancel_and_was_dispatched();
                    if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                        self.pending_close_acks.push((was_sent, ack));
                        return Err("设备授权已撤销".into());
                    }
                    let _ = ack.send(Err(format!(
                        "设备 {} 控制等待超时，请求未下发（当前会话尚未断开）",
                        self.device_id
                    )));
                    return Ok(());
                }
                self.screen.last_screen_emotion = Some(name);
                self.event(format!("小智全屏试看：{}", scene.label_zh()));
                // `ServerMessage::Llm` 切换画风不经设备端 MCP，固件无画面业务回执：统一返回 `Sent`
                self.confirm_non_mcp_delivery(
                    socket,
                    "show_scene",
                    true,
                    crate::DeviceDelivery::Sent,
                    None,
                    guard,
                    ack,
                )
                .await
            }
            crate::DeviceRequest::PreviewScreen { token, summary } => {
                let clean_card: String = summary
                    .replace(['\r', '\n'], " ")
                    .trim()
                    .chars()
                    .take(96)
                    .collect();
                let can_color_image = token.is_some()
                    && self.device_mcp.as_ref().is_some_and(|d| {
                        d.has_tool("self.screen.preview_image") && d.screen_monochrome != Some(true)
                    });
                if let (true, Some(tok)) = (can_color_image, token) {
                    let host = self.preview_http_host();
                    let url = format!(
                        "http://{host}:{}/mcp/preview/{tok}.png",
                        self.shared.http_port
                    );
                    self.event("向小智彩屏推送激光预览缩略图");
                    let card_on_ok = (!clean_card.is_empty()).then_some(clean_card);
                    let _ = self
                        .send_confirmed_device_call(
                            socket,
                            "self.screen.preview_image",
                            json!({ "url": url.clone() }),
                            ConfirmedCallMeta {
                                snapshot_status: false,
                                is_ping: false,
                                content_sent: true,
                                delivery_on_ok: crate::DeviceDelivery::Confirmed,
                                deferred_oled_card: None,
                                on_ok_preview: Some((url, card_on_ok)),
                                guard,
                                ack,
                            },
                        )
                        .await?;
                    return Ok(());
                }
                let card = if clean_card.is_empty() {
                    "激光雕刻预览已就绪".to_owned()
                } else {
                    clean_card
                };
                if self.busy() {
                    self.confirm_non_mcp_delivery(
                        socket,
                        "preview_screen",
                        false,
                        crate::DeviceDelivery::Queued,
                        Some(card),
                        guard,
                        ack,
                    )
                    .await
                } else {
                    let sent = match self.send_preview_card_guarded(socket, card, &guard).await {
                        Ok(sent) => sent,
                        Err(err) => {
                            let was_sent = guard.state.cancel_and_was_dispatched();
                            self.pending_close_acks.push((was_sent, ack));
                            return Err(err);
                        }
                    };
                    if !sent {
                        let was_sent = guard.state.cancel_and_was_dispatched();
                        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                            self.pending_close_acks.push((was_sent, ack));
                            return Err("设备授权已撤销".into());
                        }
                        let _ = ack.send(Err(format!(
                            "设备 {} 控制等待超时，请求未下发（当前会话尚未断开）",
                            self.device_id
                        )));
                        return Ok(());
                    }
                    // 非 `preview_image` 的屏幕文字卡（Alert / Stt）固件无业务回执：统一返回 `Sent`
                    self.confirm_non_mcp_delivery(
                        socket,
                        "preview_screen",
                        true,
                        crate::DeviceDelivery::Sent,
                        None,
                        guard,
                        ack,
                    )
                    .await
                }
            }
            other => {
                if !guard.try_begin_write(true) {
                    if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                        self.pending_close_acks.push((false, ack));
                        return Err("设备授权已撤销".into());
                    }
                    let _ = ack.send(Err(format!(
                        "设备 {} 控制等待超时，请求未下发（当前会话尚未断开）",
                        self.device_id
                    )));
                    return Ok(());
                }
                if let Err(err) = self.dispatch_device_request(socket, other).await {
                    let was_sent = guard.state.cancel_and_was_dispatched();
                    self.pending_close_acks.push((was_sent && !self.mqtt, ack));
                    return Err(err);
                }
                let _ = ack.send(Ok(crate::DeviceDelivery::Sent));
                Ok(())
            }
        }
    }

    pub(super) async fn send_quiet_device_call(
        &mut self,
        socket: &mut crate::link::Link,
        tool: &'static str,
        arguments: Value,
    ) -> Result<(), String> {
        let Some(device) = self.device_mcp.as_mut() else {
            return Ok(());
        };
        let payload = device.request(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
            McpPending::Quiet(tool),
        );
        self.send_mcp(socket, payload).await
    }

    /// n70 语音中心“推到小智试看”：已刷全屏画风包的设备直接切到该场景（按指定画风）。
    async fn show_scene_request(
        &mut self,
        socket: &mut crate::link::Link,
        scene: crate::BotPose,
        style: crate::ScreenCardStyle,
    ) -> Result<(), String> {
        if !self.pack_active() {
            return Ok(());
        }
        let name = crate::screen_pack::emotion_name(style, scene);
        let message = ServerMessage::Llm {
            session_id: self.session_id.into(),
            text: name.clone(),
            emotion: name.clone(),
        };
        if !send_json(socket, &message).await {
            return Err("发送失败".into());
        }
        self.screen.last_screen_emotion = Some(name);
        self.event(format!("小智全屏试看：{}", scene.label_zh()));
        Ok(())
    }

    /// VA1 真小智文字直通注入：在设备空闲（或静音聆听无人说话）时立即下发 `stt` 字幕并进入完整对话链路，
    /// 绝不打断正在进行的对话、拾音或音乐播放。
    async fn handle_inject_text(
        &mut self,
        socket: &mut crate::link::Link,
        text: String,
        simulated: bool,
        auth: Option<crate::debug_api::DebugAuthGrant>,
        reply: tokio::sync::oneshot::Sender<Result<crate::InjectTurnAck, crate::InjectTurnError>>,
    ) -> Result<(), String> {
        if let Some(grant) = auth
            && let Err(gate_err) = self.shared.debug_gate.verify_grant(grant)
        {
            let _ = reply.send(Err(Self::inject_error_from_gate(gate_err)));
            return Ok(());
        }
        let trimmed = text.trim();
        if trimmed.is_empty()
            || trimmed.chars().count() > 500
            || trimmed.chars().any(char::is_control)
        {
            let _ = reply.send(Err(crate::InjectTurnError::invalid(
                "注入文字须为 1~500 字且不含控制字符",
            )));
            return Ok(());
        }
        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
            let _ = reply.send(Err(crate::InjectTurnError::forbidden(
                "设备授权已撤销，无法注入文字",
            )));
            return Ok(());
        }
        if self.conversation.is_none() {
            let _ = reply.send(Err(crate::InjectTurnError::conflict(
                "echo_mode",
                "内置语音当前处于回声模式（未配置识别/大模型/合成），无法执行对话注入",
            )));
            return Ok(());
        }
        if self.busy()
            || self.actively_speaking_user()
            || self.digital_feed.is_some()
            || self.next_turn_is_digital
            || self.pending_digital_ack.is_some()
            || self.music.as_ref().is_some_and(|m| m.active())
        {
            let _ = reply.send(Err(crate::InjectTurnError::busy(self.phase.label())));
            return Ok(());
        }
        // 设备处于自动拾音静默等待时，清空空缓冲再进入思考，避免旧静音缓冲随后误判
        self.listen.hold_check = None;
        self.pending_listen_stop = false;
        if let Some(worker) = self.vad_worker.as_mut() {
            worker.reset();
        }
        self.last_activity = Instant::now();
        let injected = trimmed.to_owned();
        // 常连模式待机未唤醒时未建立 UDP 音频通道：音频帧会被丢弃且固件未同步本轮 session_id，
        // 若仍下发 stt/tts/goodbye 会把待机设备硬推进“聆听中”且无法靠 goodbye 退回待命。
        let device_silent = self.mqtt && !socket.audio_open();
        if !device_silent && !self.send_stt(socket, injected.clone()).await {
            let _ = reply.send(Err(crate::InjectTurnError::offline(
                "向设备下发 stt 字幕失败，会话可能已断开",
            )));
            return Err("发送失败".into());
        }
        if let Some(grant) = auth
            && let Err(gate_err) = self.shared.debug_gate.verify_grant(grant)
        {
            let _ = reply.send(Err(Self::inject_error_from_gate(gate_err)));
            return Ok(());
        }
        self.event(format!(
            "文字直通注入{}{}：{} 字",
            if simulated { "（模拟）" } else { "" },
            if device_silent {
                "（设备常连待机未开音频通道，仅服务端验证，不下发设备播报）"
            } else {
                ""
            },
            injected.chars().count()
        ));
        self.next_turn_debug_auth = auth;
        self.start_turn(
            TurnInput::Text {
                text: injected,
                simulated,
                device_silent,
            },
            TurnKind::Answer,
        );
        let ack = crate::InjectTurnAck {
            turn_id: format!("{}:{}", self.session_id, self.turn_number),
            device_id: self.device_id.into(),
            session_id: self.session_id.into(),
            turn: self.turn_number,
            simulated,
        };
        let _ = reply.send(Ok(ack));
        Ok(())
    }

    /// VC2 测试时间窗内的服务端数字音频对照注入：按设备上行帧节奏送入真实 VAD/ASR/对话链路，跳过麦克风。
    #[allow(clippy::too_many_arguments)]
    async fn handle_inject_audio(
        &mut self,
        pcm: Vec<i16>,
        sample_rate: u32,
        frame_ms: u32,
        lead_silence_ms: u32,
        tail_silence_ms: u32,
        auth: Option<crate::debug_api::DebugAuthGrant>,
        reply: oneshot::Sender<Result<crate::InjectTurnAck, crate::InjectTurnError>>,
    ) -> Result<(), String> {
        if let Some(grant) = auth
            && let Err(gate_err) = self.shared.debug_gate.verify_grant(grant)
        {
            let _ = reply.send(Err(Self::inject_error_from_gate(gate_err)));
            return Ok(());
        }
        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
            let _ = reply.send(Err(crate::InjectTurnError::forbidden(
                "设备授权已撤销，无法注入数字音频",
            )));
            return Ok(());
        }
        if !self
            .shared
            .is_bench_window_active_for_session(self.device_id, self.session_id)
        {
            let _ = reply.send(Err(crate::InjectTurnError {
                code: "bench_window_required".into(),
                http_status: 403,
                message: "数字音频注入仅允许在已打开的测试时间窗内使用".into(),
            }));
            return Ok(());
        }
        if self.conversation.is_none() {
            let _ = reply.send(Err(crate::InjectTurnError::conflict(
                "echo_mode",
                "内置语音当前处于回声模式，无法执行数字音频对照注入",
            )));
            return Ok(());
        }
        if self.busy()
            || self.actively_speaking_user()
            || self.digital_feed.is_some()
            || self.next_turn_is_digital
            || self.pending_digital_ack.is_some()
            || self.music.as_ref().is_some_and(|m| m.active())
        {
            let _ = reply.send(Err(crate::InjectTurnError::busy(self.phase.label())));
            return Ok(());
        }
        let body_pcm = if sample_rate == self.uplink_rate {
            pcm
        } else {
            let mut resampler = Resampler::new(sample_rate, self.uplink_rate);
            resampler.process(&pcm)
        };
        if body_pcm.is_empty() {
            let _ = reply.send(Err(crate::InjectTurnError::invalid("数字音频不能为空")));
            return Ok(());
        }
        let lead_samples = self.uplink_rate as usize * (lead_silence_ms as usize) / 1000;
        let tail_samples = self.uplink_rate as usize * (tail_silence_ms as usize) / 1000;
        let mut full_pcm = Vec::with_capacity(lead_samples + body_pcm.len() + tail_samples);
        full_pcm.resize(lead_samples, 0i16);
        full_pcm.extend_from_slice(&body_pcm);
        full_pcm.resize(full_pcm.len() + tail_samples, 0i16);

        let frame_samples = (self.uplink_rate as usize * (frame_ms as usize) / 1000).max(1);
        let duration_secs = body_pcm.len() as f64 / f64::from(self.uplink_rate.max(1));
        self.start_listening(false);
        self.last_activity = Instant::now();
        self.next_turn_is_digital = true;
        self.next_turn_debug_auth = auth;
        self.pending_digital_ack = Some(reply);
        self.digital_feed = Some(DigitalAudioFeed {
            pcm: full_pcm,
            offset: 0,
            frame_samples,
            frame_duration: Duration::from_millis(u64::from(frame_ms)),
            next_at: Instant::now(),
            auth,
        });
        self.event(format!(
            "测试时间窗数字音频对照注入：约 {duration_secs:.1} 秒（{} Hz，每帧 {frame_ms} ms）",
            self.uplink_rate
        ));
        Ok(())
    }

    pub(super) async fn tick_digital_feed(
        &mut self,
        socket: &mut crate::link::Link,
    ) -> Result<(), String> {
        let feed_auth = self
            .digital_feed
            .as_ref()
            .and_then(|f| f.auth)
            .or(self.next_turn_debug_auth);
        if let Some(grant) = feed_auth
            && let Err(gate_err) = self.shared.debug_gate.verify_grant(grant)
        {
            self.cancel_digital_feed_with_error(Self::inject_error_from_gate(gate_err));
            return Ok(());
        }
        if !self
            .shared
            .is_bench_window_active_for_session(self.device_id, self.session_id)
        {
            self.cancel_digital_feed("测试时间窗已关闭，数字音频注入中止");
            return Ok(());
        }
        if !matches!(self.phase, Phase::Listening(_)) {
            self.cancel_digital_feed("数字音频注入期间聆听状态已中断");
            return Ok(());
        }
        let (chunk, finished) = {
            let Some(feed) = self.digital_feed.as_mut() else {
                return Ok(());
            };
            let end = (feed.offset + feed.frame_samples).min(feed.pcm.len());
            let chunk = feed.pcm[feed.offset..end].to_vec();
            feed.offset = end;
            feed.next_at = Instant::now() + feed.frame_duration;
            (chunk, feed.offset >= feed.pcm.len())
        };
        if finished {
            self.digital_feed = None;
        }
        if !chunk.is_empty() {
            self.record_uplink_level(crate::audio::pcm_rms_level(&chunk));
            if !self.listen.listen_manual
                && let Some(worker) = self.vad_worker.as_mut()
            {
                worker.submit(chunk, false)?;
                if finished {
                    self.pending_listen_stop = true;
                }
                return Ok(());
            }
            if let Some((utterance, end)) = self.hear(&chunk, None) {
                self.next_turn_is_digital = true;
                return self.finish_or_hold_utterance(socket, utterance, end).await;
            }
        }
        if finished && matches!(self.phase, Phase::Listening(_)) {
            self.next_turn_is_digital = true;
            self.finish_listen_stop(socket).await?;
        }
        Ok(())
    }

    pub(super) async fn dispatch_any_device_request(
        &mut self,
        socket: &mut crate::link::Link,
        request: crate::DeviceRequest,
    ) -> Result<(), String> {
        match request {
            crate::DeviceRequest::Confirmed {
                inner,
                deadline,
                state,
                ack,
            } => {
                self.dispatch_confirmed_device_request(socket, *inner, deadline, state, ack)
                    .await
            }
            other => self.dispatch_device_request(socket, other).await,
        }
    }

    async fn dispatch_device_request(
        &mut self,
        socket: &mut crate::link::Link,
        request: crate::DeviceRequest,
    ) -> Result<(), String> {
        match request {
            crate::DeviceRequest::Confirmed { ack, .. } => {
                let _ = ack.send(Err("不允许嵌套确认请求".into()));
                Ok(())
            }
            crate::DeviceRequest::InjectText {
                text,
                simulated,
                auth,
                reply,
            } => {
                return self
                    .handle_inject_text(socket, text, simulated, auth, reply)
                    .await;
            }
            crate::DeviceRequest::StandbyNotify {
                token,
                speech,
                duration_ms,
                alert,
            } => {
                self.deliver_standby_notify(socket, token, speech, duration_ms, alert)
                    .await
            }
            crate::DeviceRequest::StandbyAlert { alert, reason } => {
                self.deliver_standby_alert(socket, alert, reason).await
            }
            crate::DeviceRequest::TimerReminder { id, speech } => {
                enqueue_bounded_notice(
                    &mut self.pending_timers,
                    PendingTimer {
                        id,
                        speech,
                        attempts: 0,
                        retry_after: None,
                    },
                    |a, b| a.id == b.id,
                );
                Ok(())
            }
            crate::DeviceRequest::InjectAudio {
                pcm,
                sample_rate,
                frame_ms,
                lead_silence_ms,
                tail_silence_ms,
                auth,
                reply,
            } => {
                return self
                    .handle_inject_audio(
                        pcm,
                        sample_rate,
                        frame_ms,
                        lead_silence_ms,
                        tail_silence_ms,
                        auth,
                        reply,
                    )
                    .await;
            }
            crate::DeviceRequest::SyncTools => {
                let Some(device) = self.device_mcp.as_mut() else {
                    return Ok(());
                };
                if !device.ready && device.pages == 0 {
                    let list = device.request(
                        "tools/list",
                        json!({"withUserTools": true}),
                        McpPending::ToolsList,
                    );
                    return self.send_mcp(socket, list).await;
                }
                Ok(())
            }
            crate::DeviceRequest::ShowScene { scene, style } => {
                return self.show_scene_request(socket, scene, style).await;
            }
            crate::DeviceRequest::RefreshInfo => {
                let Some(device) = self.device_mcp.as_mut() else {
                    return Ok(());
                };
                let payload = device.request(
                    "tools/call",
                    json!({ "name": "self.get_device_status", "arguments": {} }),
                    McpPending::Snapshot(crate::SNAPSHOT_STATUS),
                );
                self.event("桌面端请求：self.get_device_status");
                self.send_mcp(socket, payload).await?;
                self.request_system_info(socket).await
            }
            crate::DeviceRequest::Reboot => {
                let Some(device) = self.device_mcp.as_mut() else {
                    return Ok(());
                };
                // 重启不会回响应：设备随后断开，等它重新连接上报新的 OTA；不登记等待，免得留在 pending
                let payload = device.request_untracked(
                    "tools/call",
                    json!({ "name": "self.reboot", "arguments": {} }),
                );
                self.event("桌面端请求：self.reboot");
                self.send_mcp(socket, payload).await
            }
            crate::DeviceRequest::InstallAssets { token } => {
                if !self
                    .device_mcp
                    .as_ref()
                    .is_some_and(|d| d.has_tool("self.assets.set_download_url"))
                {
                    self.event(
                        EventRecord::warn(DiagCategory::Firmware, "设备固件不支持网络更新资源包（没有 self.assets.set_download_url），唤醒词未推送")
                            .hint("需要小智固件 2.0.2 以上、v2 分区表"),
                    );
                    return Ok(());
                }
                let host = self.preview_http_host();
                let url = format!(
                    "http://{host}:{}/xiaozhi/assets/{token}.bin",
                    self.shared.http_port
                );
                self.event("桌面端推送唤醒词资源包：设备将重启并自行下载写入");
                // 固件把两次调用按顺序排进主循环：先记下下载地址，再在 1 秒后重启。
                self.send_quiet_device_call(
                    socket,
                    "self.assets.set_download_url",
                    json!({ "url": url }),
                )
                .await?;
                let Some(device) = self.device_mcp.as_mut() else {
                    return Ok(());
                };
                let payload = device.request_untracked(
                    "tools/call",
                    json!({ "name": "self.reboot", "arguments": {} }),
                );
                self.send_mcp(socket, payload).await
            }
            crate::DeviceRequest::CapturePhoto { ticket } => {
                if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                    self.shared.camera_preview.clear_device(self.device_id);
                    return Err("设备授权已撤销".into());
                }
                if self.device_mcp.as_ref().is_some_and(|d| !d.ready) {
                    let mut list_req = None;
                    if let Some(dev) = self.device_mcp.as_mut() {
                        if dev.pages == 0 {
                            list_req = Some(dev.request(
                                "tools/list",
                                json!({"withUserTools": true}),
                                McpPending::ToolsList,
                            ));
                        }
                        if dev.deferred_requests.len() < 16 {
                            dev.deferred_requests
                                .push(crate::DeviceRequest::CapturePhoto { ticket });
                        } else {
                            self.shared.camera_preview.record_error(
                                self.device_id,
                                Some(&ticket),
                                "设备工具清单同步繁忙，请稍后再试".into(),
                            );
                        }
                    }
                    if let Some(list) = list_req {
                        self.send_mcp(socket, list).await?;
                    }
                    return Ok(());
                }
                if self
                    .device_mcp
                    .as_ref()
                    .is_some_and(|d| d.ready && !d.has_tool("self.camera.take_photo"))
                {
                    self.shared.camera_preview.record_error(
                        self.device_id,
                        Some(&ticket),
                        "该小智固件未上报摄像头工具（self.camera.take_photo）".into(),
                    );
                    return Ok(());
                }
                if self.client_id.trim().is_empty() {
                    self.shared.camera_preview.record_error(
                        self.device_id,
                        Some(&ticket),
                        "设备连接未携带 Client-Id，无法建立摄像头画面上传凭证".into(),
                    );
                    return Ok(());
                }
                self.last_activity = Instant::now();
                let need_vision_init = self.device_mcp.as_ref().is_some_and(|d| {
                    !d.vision_url_sent
                        || d.vision_token_issued_at
                            .is_none_or(|at| at.elapsed() > Duration::from_secs(3600))
                });
                if need_vision_init {
                    let host = self.preview_http_host();
                    let token =
                        self.shared
                            .signer
                            .issue(self.client_id, self.device_id, crate::unix_now());
                    let params = json!({
                        "protocolVersion": "2024-11-05",
                        "capabilities": {
                            "vision": {
                                "url": format!("http://{host}:{}/mcp/vision/explain", self.shared.http_port),
                                "token": token,
                            }
                        },
                        "clientInfo": {"name": "MOSS", "version": env!("CARGO_PKG_VERSION")},
                    });
                    if let Some(dev) = self.device_mcp.as_mut() {
                        let init_payload = dev.request(
                            "initialize",
                            params,
                            McpPending::Quiet("initialize_vision"),
                        );
                        dev.vision_url_sent = true;
                        dev.vision_token_issued_at = Some(Instant::now());
                        if let Err(err) = self.send_mcp(socket, init_payload).await {
                            self.shared.camera_preview.record_error(
                                self.device_id,
                                Some(&ticket),
                                format!("发送摄像头能力握手失败：{err}"),
                            );
                            return Err(err);
                        }
                    }
                }
                let Some(device) = self.device_mcp.as_mut() else {
                    self.shared.camera_preview.record_error(
                        self.device_id,
                        Some(&ticket),
                        "该设备未启用设备端 MCP，不支持摄像头抓拍".into(),
                    );
                    return Ok(());
                };
                let question = format!("{}{ticket}", crate::vision::CAMERA_PREVIEW_PREFIX);
                let payload = device.request(
                    "tools/call",
                    json!({
                        "name": "self.camera.take_photo",
                        "arguments": { "question": question },
                    }),
                    McpPending::CameraCapture {
                        ticket: ticket.clone(),
                    },
                );
                if let Err(err) = self.send_mcp(socket, payload).await {
                    self.shared.camera_preview.record_error(
                        self.device_id,
                        Some(&ticket),
                        format!("发送摄像头抓拍指令失败：{err}"),
                    );
                    return Err(err);
                }
                Ok(())
            }
            crate::DeviceRequest::SetVolume(volume) => {
                let v = volume.min(100);
                self.event(format!("桌面端调节设备音量：{v}%"));
                self.send_quiet_device_call(
                    socket,
                    "self.audio_speaker.set_volume",
                    json!({ "volume": v }),
                )
                .await?;
                let Some(device) = self.device_mcp.as_mut() else {
                    return Ok(());
                };
                let refresh = device.request(
                    "tools/call",
                    json!({ "name": "self.get_device_status", "arguments": {} }),
                    McpPending::Snapshot(crate::SNAPSHOT_STATUS),
                );
                self.send_mcp(socket, refresh).await
            }
            crate::DeviceRequest::SetBrightness(brightness) => {
                let b = brightness.min(100);
                self.event(format!("桌面端调节屏幕亮度：{b}%"));
                let use_amoled = self.device_mcp.as_ref().is_some_and(|d| {
                    !d.has_tool("self.screen.set_brightness")
                        && d.has_tool("self.disp.setbacklight")
                });
                if use_amoled {
                    let level = ((b as u16) * 255) / 100;
                    self.send_quiet_device_call(
                        socket,
                        "self.disp.setbacklight",
                        json!({ "level": level }),
                    )
                    .await?;
                } else {
                    self.send_quiet_device_call(
                        socket,
                        "self.screen.set_brightness",
                        json!({ "brightness": b }),
                    )
                    .await?;
                }
                let Some(device) = self.device_mcp.as_mut() else {
                    return Ok(());
                };
                let refresh = device.request(
                    "tools/call",
                    json!({ "name": "self.get_device_status", "arguments": {} }),
                    McpPending::Snapshot(crate::SNAPSHOT_STATUS),
                );
                self.send_mcp(socket, refresh).await
            }
            crate::DeviceRequest::SetTheme(theme) => {
                self.event(format!("桌面端切换屏幕主题：{theme}"));
                self.send_quiet_device_call(
                    socket,
                    "self.screen.set_theme",
                    json!({ "theme": theme }),
                )
                .await?;
                let Some(device) = self.device_mcp.as_mut() else {
                    return Ok(());
                };
                let refresh = device.request(
                    "tools/call",
                    json!({ "name": "self.get_device_status", "arguments": {} }),
                    McpPending::Snapshot(crate::SNAPSHOT_STATUS),
                );
                self.send_mcp(socket, refresh).await
            }
            crate::DeviceRequest::SetTalkMode(mode) => {
                self.event(format!("桌面端切换按键对话模式：{mode}"));
                self.send_quiet_device_call(
                    socket,
                    "self.set_press_to_talk",
                    json!({ "mode": mode }),
                )
                .await?;
                let Some(device) = self.device_mcp.as_mut() else {
                    return Ok(());
                };
                if device.has_tool("self.get_device_status") {
                    let refresh = device.request(
                        "tools/call",
                        json!({ "name": "self.get_device_status", "arguments": {} }),
                        McpPending::Snapshot(crate::SNAPSHOT_STATUS),
                    );
                    self.send_mcp(socket, refresh).await?;
                }
                Ok(())
            }
            crate::DeviceRequest::PreviewScreen { token, summary } => {
                let clean_card: String = summary
                    .replace(['\r', '\n'], " ")
                    .trim()
                    .chars()
                    .take(96)
                    .collect();
                let can_color_image = token.is_some()
                    && self.device_mcp.as_ref().is_some_and(|d| {
                        d.has_tool("self.screen.preview_image") && d.screen_monochrome != Some(true)
                    });
                if let (true, Some(tok)) = (can_color_image, token) {
                    let host = self.preview_http_host();
                    let url = format!(
                        "http://{host}:{}/mcp/preview/{tok}.png",
                        self.shared.http_port
                    );
                    let now = Instant::now();
                    let subtitle = (!clean_card.is_empty()).then(|| format!("[预览] {clean_card}"));
                    self.screen.set_preview_hold(Some(PreviewHold {
                        url: url.clone(),
                        subtitle,
                        until: now + self.shared.config.preview_hold_duration,
                        next_refresh: now + self.shared.config.preview_hold_interval,
                        paused_by_speech: false,
                        stash_epoch: 0,
                    }));
                    self.event("向小智彩屏推送激光预览缩略图");
                    self.send_quiet_device_call(
                        socket,
                        "self.screen.preview_image",
                        json!({ "url": url }),
                    )
                    .await?;
                    if !clean_card.is_empty() {
                        if self.busy() {
                            self.screen.pending_oled_preview = Some(clean_card);
                        } else if !self.send_stt(socket, format!("[预览] {clean_card}")).await {
                            return Err("发送失败".into());
                        }
                    }
                    return Ok(());
                }
                self.screen.set_preview_hold(None);
                // 普通单色 OLED（`monochrome: true`）或未启用彩屏图片工具的官方固件：自动降级为滚动文字预览卡
                let card = if clean_card.is_empty() {
                    "激光雕刻预览已就绪".to_owned()
                } else {
                    clean_card
                };
                if self.busy() {
                    self.screen.pending_oled_preview = Some(card);
                    self.event("已暂存小智 OLED 雕刻预览文字卡（本轮语音播完后自动上屏）");
                    Ok(())
                } else if matches!(self.phase, Phase::Listening(_)) {
                    self.event("向小智 OLED 屏幕静默刷新雕刻预览参数字幕");
                    if self.send_stt(socket, format!("[预览] {card}")).await {
                        Ok(())
                    } else {
                        Err("发送失败".into())
                    }
                } else {
                    self.event("向小智 OLED 屏幕推送雕刻预览文字卡");
                    let alert = ServerMessage::Alert {
                        status: "雕刻预览".into(),
                        message: card,
                        emotion: "cool".into(),
                    };
                    if send_json(socket, &alert).await {
                        Ok(())
                    } else {
                        Err("发送失败".into())
                    }
                }
            }
        }
    }

    /// 把对话任务的设备工具调用转发给设备。
    pub(super) async fn forward_device_call(
        &mut self,
        socket: &mut crate::link::Link,
        call: Option<DeviceCall>,
    ) -> Result<(), String> {
        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
            self.last_verified_person = None;
            return Err("设备授权已撤销".into());
        }
        let (Some(mut call), Some(device)) = (call, self.device_mcp.as_mut()) else {
            return Ok(());
        };
        let camera_dispatched_at =
            (call.name == "self.camera.take_photo").then(std::time::Instant::now);
        if camera_dispatched_at.is_some() {
            if let Some(waiting) = &call.simulated_camera {
                if call.reply.is_closed() {
                    return Ok(());
                }
                let Some(turn) = self.turn.as_ref() else {
                    return Ok(());
                };
                let gate = &self.shared.debug_gate;
                let grant = crate::debug_api::DebugAuthGrant {
                    generation: turn
                        .debug_auth_generation
                        .unwrap_or_else(|| gate.snapshot().generation),
                };
                let Some(allowance) =
                    self.shared
                        .config
                        .simulated_camera_allowance
                        .as_ref()
                        .filter(|_| {
                            device.ready
                                && device.vision_url_sent
                                && device.has_tool(&call.name)
                                && gate.verify_grant(grant).is_ok()
                        })
                else {
                    let _ = call
                        .reply
                        .send(crate::sim_guard::SIMULATED_CAMERA_DENIED_REASON.into());
                    return Ok(());
                };
                let Some(tagged) = self.shared.simulated_camera_explain_tickets.issue(
                    self.device_id,
                    self.session_id,
                    turn.turn_number,
                    grant,
                    waiting.clone(),
                    allowance,
                ) else {
                    let _ = call
                        .reply
                        .send(crate::sim_guard::SIMULATED_CAMERA_DENIED_REASON.into());
                    return Ok(());
                };
                if gate.verify_grant(grant).is_err() || call.reply.is_closed() {
                    return Ok(());
                }
                call.arguments["question"] = Value::String(tagged);
            } else if let Some(question) = call.arguments.get("question").and_then(Value::as_str)
                && crate::vision::camera_question_needs_escape(question)
            {
                call.arguments["question"] = Value::String(format!("\\{question}"));
            }
            self.shared.vision_failures.clear(self.device_id);
        }
        let params = json!({"name": call.name, "arguments": call.arguments});
        let payload = device.request(
            "tools/call",
            params,
            McpPending::Call {
                reply: call.reply,
                camera_dispatched_at,
                simulated_camera: call.simulated_camera,
            },
        );
        self.send_mcp(socket, payload).await
    }
}

/// n161：固件拍照时要临时申请整帧编码与预览缓冲，申请不到也报 `Failed to capture photo`；
/// 自定义唤醒词（MultiNet）比“你好小智”多占约 2.5 MB 内存，是带摄像头小智拍不了照最常见的原因。
const CAPTURE_FAILED_HINT: &str = "设备没拍成照片（Failed to capture photo）。最常见是设备内存不够：装了自定义唤醒词的，到「语音中心 → 设备 → 唤醒词」点「恢复“你好小智”」后再拍；不是这个原因再检查摄像头排线和供电";

/// 设备信息快照最长保留的字节数（`self.get_system_info` 含分区表，比交给模型的结果长）。
const SYSTEM_INFO_MAX_BYTES: usize = 16 * 1024;

/// 取 `self.get_system_info` 回包里的 JSON 对象原文；报错、不是对象或不像系统信息时返回 `None`。
fn system_info_json(payload: &Value) -> Option<String> {
    if payload.get("error").is_some()
        || payload
            .pointer("/result/isError")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
        return None;
    }
    let text = payload
        .pointer("/result/content")?
        .as_array()?
        .iter()
        .find_map(|item| item.get("text").and_then(Value::as_str))?;
    if text.len() > SYSTEM_INFO_MAX_BYTES {
        return None;
    }
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    (object.contains_key("minimum_free_heap_size") || object.contains_key("chip_model_name"))
        .then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::system_info_json;

    /// n161：只把完整的系统信息 JSON 写成设备信息快照，报错、残缺或无关内容不覆盖原快照。
    #[test]
    fn system_info_snapshot_accepts_only_complete_system_info_json() {
        let ok = serde_json::json!({"result": {"content": [{"type": "text", "text": r#"{"minimum_free_heap_size":"1024"}"#}]}});
        assert_eq!(
            system_info_json(&ok).as_deref(),
            Some(r#"{"minimum_free_heap_size":"1024"}"#)
        );
        let tool_error = serde_json::json!({"result": {"isError": true, "content": [{"type": "text", "text": r#"{"chip_model_name":"x"}"#}]}});
        assert_eq!(system_info_json(&tool_error), None);
        let rpc_error = serde_json::json!({"error": {"code": -32601, "message": "no"}});
        assert_eq!(system_info_json(&rpc_error), None);
        let truncated = serde_json::json!({"result": {"content": [{"type": "text", "text": r#"{"chip_model_name":"es"#}]}});
        assert_eq!(system_info_json(&truncated), None);
        let unrelated = serde_json::json!({"result": {"content": [{"type": "text", "text": r#"{"volume":50}"#}]}});
        assert_eq!(system_info_json(&unrelated), None);
    }
}
