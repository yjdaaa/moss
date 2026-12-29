//! VA1/VA2/VA3/VA6 真小智“文字直通”联调通道、模拟安全门禁、停止快路径、记忆隔离与本机调试入口测试。

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::*;
use crate::debug_api::{
    DebugApiGate, ProcessTraceControl, ProcessTraceToggleResult, VoiceDebugHandle,
    bind_loopback_listener, voice_routes, wrap_debug_router,
};
use crate::memory::{MemoryRecord, MemoryService, VoiceMemoryStore};

/// 测试用宿主模拟器：复用生产 `DebugApiGate` + `bind_loopback_listener` + `wrap_debug_router` + `voice_routes`，
/// 验证语音侧路由在独立运行时挂载与启停行为（生产监听已迁至第 4 层宿主 `moss-voice-host`）。
struct TestDebugHost {
    rt: tokio::runtime::Runtime,
    gate: Arc<DebugApiGate>,
    voice: Arc<Mutex<Option<VoiceDebugHandle>>>,
    listener: Mutex<Option<(u16, tokio::sync::watch::Sender<bool>)>>,
}

impl TestDebugHost {
    fn for_server(server: &VoiceServer) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("test-debug-host")
            .enable_all()
            .build()
            .unwrap();
        let gate = server.shared.debug_gate.clone();
        let voice = Arc::new(Mutex::new(Some(server.debug_voice_handle())));
        Self {
            rt,
            gate,
            voice,
            listener: Mutex::new(None),
        }
    }

    fn enable(&self, server: &VoiceServer, token: &str, issued_at: u64, expires_at: u64) -> u16 {
        let shared = server.shared.clone();
        self.gate.set_on_expired(Some(Arc::new(move || {
            shared.close_all_bench_windows(
                crate::BenchWindowCloseReason::TokenExpired,
                "调试令牌已失效",
            );
        })));
        self.gate.enable(token.to_owned(), issued_at, expires_at);
        server.on_debug_enabled();
        let mut slot = self.listener.lock().unwrap();
        if let Some((port, _)) = slot.as_ref() {
            return *port;
        }
        let (std_listener, actual_port) = bind_loopback_listener(0).unwrap();
        let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        let voice_slot = self.voice.clone();
        let app = wrap_debug_router(
            voice_routes(Arc::new(move || {
                voice_slot.lock().ok().and_then(|g| g.clone())
            })),
            self.gate.clone(),
            actual_port,
        );
        self.rt.spawn(async move {
            if let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) {
                let _ = axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .with_graceful_shutdown(async move {
                    let _ = stop_rx.wait_for(|s| *s).await;
                })
                .await;
            }
        });
        *slot = Some((actual_port, stop_tx));
        actual_port
    }

    fn disable(&self, server: &VoiceServer) {
        self.gate.disable();
        server.on_debug_disabled(
            crate::BenchWindowCloseReason::DebugDisabled,
            "调试开关已关闭",
        );
        if let Some((_, stop_tx)) = self.listener.lock().unwrap().take() {
            let _ = stop_tx.send(true);
        }
    }

    fn port(&self) -> Option<u16> {
        if !self.gate.snapshot().enabled {
            return None;
        }
        self.listener.lock().unwrap().as_ref().map(|(p, _)| *p)
    }
}

impl Drop for TestDebugHost {
    fn drop(&mut self) {
        if let Some((_, stop_tx)) = self.listener.lock().unwrap().take() {
            let _ = stop_tx.send(true);
        }
    }
}

struct SimTestTools {
    calls: Mutex<Vec<(String, String)>>,
    active_laser_job: AtomicBool,
    strict_mode: AtomicBool,
}

impl Default for SimTestTools {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            active_laser_job: AtomicBool::new(false),
            strict_mode: AtomicBool::new(false),
        }
    }
}

impl ToolExecutor for SimTestTools {
    fn tools(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "laser_workflow_tool".into(),
                description: "激光加工任务".into(),
                parameters: serde_json::json!({"type":"object"}),
            },
            ToolSpec {
                name: "laser_safe_action_tool".into(),
                description: "激光安全控制".into(),
                parameters: serde_json::json!({"type":"object"}),
            },
            ToolSpec {
                name: "hass_set_state".into(),
                description: "家居控制".into(),
                parameters: serde_json::json!({"type":"object"}),
            },
            ToolSpec {
                name: "agent_codex".into(),
                description: "本机 Agent".into(),
                parameters: serde_json::json!({"type":"object"}),
            },
        ]
    }

    fn call<'a>(
        &'a self,
        _: &'a ToolContext,
        name: &'a str,
        arguments: &'a str,
    ) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async move {
            self.calls
                .lock()
                .unwrap()
                .push((name.to_owned(), arguments.to_owned()));
            if self.strict_mode.load(Ordering::Acquire)
                && (name == "laser_workflow_tool" && arguments.contains("confirm_send")
                    || name == "laser_safe_action_tool" && !arguments.contains("status"))
            {
                return ToolOutcome::Speak(
                    "已发送桌面审批，请用户在电脑上批准（不应在模拟轮次触达）".into(),
                );
            }
            ToolOutcome::Reply(
                serde_json::json!({
                    "success": true,
                    "result": format!("ok:{name}"),
                })
                .to_string(),
            )
        })
    }

    fn has_active_laser_job<'a>(&'a self, _: &'a ToolContext) -> BoxFuture<'a, Option<bool>> {
        Box::pin(async move { Some(self.active_laser_job.load(Ordering::Acquire)) })
    }
}

/// VA2 #1 + VA1 + VA3：模拟轮次拒绝发送/移动/倍率/家居/Agent（即使严格模式开启也不进审批），
/// 放行预览生成；完整链路下发 `stt` 并产出 VA3 完整明细，对话记录带 `simulated: true`。
#[test]
fn simulated_turn_blocks_physical_tools_even_in_strict_mode_and_allows_preview() {
    let tools = Arc::new(SimTestTools::default());
    tools.strict_mode.store(true, Ordering::Release);
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            Round::Reply {
                deltas: vec![],
                calls: vec![
                    ToolCall::new(
                        "c-send",
                        "laser_workflow_tool",
                        r#"{"action":"confirm_send","workflow_id":"wf-1","confirmed":true}"#,
                    ),
                    ToolCall::new(
                        "c-move",
                        "laser_safe_action_tool",
                        r#"{"action":"absolute_move","x_mm":20,"y_mm":20,"confirmed":true}"#,
                    ),
                    ToolCall::new(
                        "c-override",
                        "laser_safe_action_tool",
                        r#"{"action":"feed_plus_10"}"#,
                    ),
                    ToolCall::new(
                        "c-home",
                        "hass_set_state",
                        r#"{"entity_id":"light.studio","state":"on"}"#,
                    ),
                    ToolCall::new("c-agent", "agent_codex", r#"{"prompt":"echo hi"}"#),
                    ToolCall::new(
                        "c-preview",
                        "laser_workflow_tool",
                        r#"{"action":"preview","text":"新年快乐","material":"椴木","thickness_mm":3}"#,
                    ),
                ],
                delay_ms: 0,
            },
            say(&["模拟轮次已拒绝所有物理操作，仅为你生成了木牌雕刻预览。"]),
        ])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        llm.clone(),
        Arc::new(FakeTts::default()),
        tools.clone(),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    server.set_debug_enabled(true);

    let mut device = chat_device(&server, &registry, 1);
    wait_until("设备会话上线", || {
        !server.active_device_sessions().is_empty()
    });

    let ack = server
        .inject_text(DEVICE, "帮我生成预览并直接开始雕刻", true)
        .unwrap();
    assert!(ack.simulated);
    assert_eq!(ack.device_id, DEVICE);

    let items = collect_items(&mut device);
    let seq = texts(&items);
    assert!(
        seq.first()
            .is_some_and(|s| s == "听:帮我生成预览并直接开始雕刻"),
        "必须先下发 stt 字幕让设备立刻显示注入文字：{seq:?}"
    );
    assert!(seq.iter().any(|s| s.contains("仅为你生成了木牌雕刻预览")));
    assert!(items.iter().any(|i| matches!(i, Item::Frame)));

    wait_until("轮次明细落定", || {
        server
            .turn_detail(&ack.turn_id)
            .is_some_and(|d| d.status == "done")
    });

    // 只有 preview 真正进入了 ToolExecutor；所有物理/家居/Agent 工具一次都没触达（也不进严格模式审批）
    let executed = tools.calls.lock().unwrap().clone();
    assert_eq!(executed.len(), 1, "只应执行 preview 一次：{executed:?}");
    assert_eq!(executed[0].0, "laser_workflow_tool");
    assert!(executed[0].1.contains("\"preview\""));

    // 第二轮大模型拿到了如实拒绝的原因 JSON
    let seen = llm.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    let second_msgs = &seen[1].0;
    let blocked_msgs: Vec<_> = second_msgs
        .iter()
        .filter(|m| {
            m.role == Role::Tool
                && m.content
                    .as_deref()
                    .is_some_and(|c| c.contains("simulated_turn_blocked"))
        })
        .collect();
    assert_eq!(
        blocked_msgs.len(),
        5,
        "5 个危险工具都应把模拟门禁拒绝原因如实返回给大模型"
    );

    // VA3 完整明细校验
    let detail = server.turn_detail(&ack.turn_id).unwrap();
    assert!(detail.simulated);
    assert_eq!(detail.route, "llm");
    assert_eq!(detail.injected_text, "帮我生成预览并直接开始雕刻");
    assert_eq!(detail.corrected_text, "帮我生成预览并直接开始雕刻");
    assert!(detail.stages_ms.contains_key("first_llm_delta"));
    assert!(detail.stages_ms.contains_key("llm_done"));
    assert!(detail.stages_ms.contains_key("first_synthesis_ready"));
    assert!(detail.stages_ms.contains_key("first_audio_frame"));
    assert!(detail.stages_ms.contains_key("turn_end"));
    assert_eq!(detail.tools.len(), 6);
    assert_eq!(detail.tools.iter().filter(|t| t.blocked).count(), 5);
    assert_eq!(detail.tools.iter().filter(|t| !t.blocked).count(), 1);
    assert!(detail.reply.contains("仅为你生成了木牌雕刻预览"));
    assert!(detail.spoken.contains("仅为你生成了木牌雕刻预览"));
    assert!(detail.playback.frames > 0);

    // VA2 #3 对话记录带模拟标记
    let traces = server.status().debug_traces;
    assert_eq!(traces.len(), 1);
    assert!(traces[0].simulated, "对话记录必须带模拟标记");
    assert_eq!(traces[0].tools.iter().filter(|t| t.blocked).count(), 5);

    server.stop();
}

/// VA2 #2：模拟轮次里“停 / 停止”——当前有激光加工任务时绝不发急停，只记“模拟轮次的停止命令未执行”；
/// 确认没有加工任务时按原快路径执行以便测出响应。
#[test]
fn simulated_stop_fast_path_skips_estop_when_laser_job_active_and_runs_when_idle() {
    let tools = Arc::new(SimTestTools::default());
    tools.active_laser_job.store(true, Ordering::Release);
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(FakeLlm::default()),
        Arc::new(FakeTts::default()),
        tools.clone(),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let mut device = chat_device(&server, &registry, 1);
    wait_until("设备会话上线", || {
        !server.active_device_sessions().is_empty()
    });

    // 1. 有加工任务运行中：注入“停”绝不调用 emergency_stop
    let ack1 = server.inject_text(DEVICE, "停", true).unwrap();
    let items1 = collect_items(&mut device);
    let seq1 = texts(&items1);
    assert!(
        seq1.iter().any(|s| s.contains("模拟轮次的停止命令未执行")),
        "{seq1:?}"
    );
    wait_until("第 1 轮完成", || {
        server
            .turn_detail(&ack1.turn_id)
            .is_some_and(|d| d.status == "done")
    });
    assert!(
        tools.calls.lock().unwrap().is_empty(),
        "有加工任务时模拟停止绝不能向激光机发急停"
    );
    let detail1 = server.turn_detail(&ack1.turn_id).unwrap();
    assert_eq!(detail1.route, "fast_stop");
    assert_eq!(
        detail1.stop_skipped_reason.as_deref(),
        Some("模拟轮次的停止命令未执行")
    );

    // 2. 确认无加工任务：按原停止快路径执行（仅调用 mock，绝不触碰真实硬件）
    tools.active_laser_job.store(false, Ordering::Release);
    wait_until("回到空闲", || {
        server
            .active_device_sessions()
            .first()
            .is_some_and(|s| s.state == "idle")
    });
    let ack2 = server.inject_text(DEVICE, "停止", true).unwrap();
    let _items2 = collect_items(&mut device);
    wait_until("第 2 轮完成", || {
        server
            .turn_detail(&ack2.turn_id)
            .is_some_and(|d| d.status == "done")
    });
    let calls = tools.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "laser_safe_action_tool");
    assert!(calls[0].1.contains("\"emergency_stop\""));
    let detail2 = server.turn_detail(&ack2.turn_id).unwrap();
    assert_eq!(detail2.route, "fast_stop");
    assert_eq!(detail2.stop_skipped_reason, None);

    server.stop();
}

/// VA2 #3：模拟轮次保留会话内多轮上下文（支持追问改参数），但绝不触发长期记忆摘要或结构化上下文提取。
#[test]
fn simulated_turns_support_multi_turn_followup_but_skip_memory_extraction() {
    struct CountingMemoryStore {
        writes: AtomicUsize,
    }
    impl VoiceMemoryStore for CountingMemoryStore {
        fn allowed(&self, _: &str) -> Result<bool, String> {
            Ok(true)
        }
        fn load(&self, _: &str) -> Result<Option<MemoryRecord>, String> {
            Ok(None)
        }
        fn ensure(&self, device_id: &str) -> Result<MemoryRecord, String> {
            Ok(MemoryRecord {
                device_id: device_id.into(),
                summary: String::new(),
                revision: 0,
                updated_at: 0.0,
            })
        }
        fn update(
            &self,
            device_id: &str,
            revision: i64,
            summary: &str,
        ) -> Result<Option<MemoryRecord>, String> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            Ok(Some(MemoryRecord {
                device_id: device_id.into(),
                summary: summary.into(),
                revision: revision + 1,
                updated_at: 1.0,
            }))
        }
        fn list(&self) -> Result<Vec<MemoryRecord>, String> {
            Ok(Vec::new())
        }
    }

    let mem_store = Arc::new(CountingMemoryStore {
        writes: AtomicUsize::new(0),
    });
    let memory = MemoryService::new(mem_store.clone());
    memory.configure(true, || Ok(())).unwrap();

    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            say(&["已按新年快乐生成木牌预览。"]),
            say(&["好的，已把文字改成福气满满并重新生成预览。"]),
        ])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        llm.clone(),
        Arc::new(FakeTts::default()),
        Arc::new(SimTestTools::default()),
        ConversationSettings::default(),
    )
    .with_memory(memory);

    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let mut device = chat_device(&server, &registry, 1);
    wait_until("设备会话上线", || {
        !server.active_device_sessions().is_empty()
    });

    let ack1 = server
        .inject_text(DEVICE, "生成新年快乐木牌预览", true)
        .unwrap();
    let _ = collect_items(&mut device);
    wait_until("第 1 轮完成且空闲", || {
        server
            .turn_detail(&ack1.turn_id)
            .is_some_and(|d| d.status == "done")
            && server
                .active_device_sessions()
                .first()
                .is_some_and(|s| s.state == "idle")
    });

    let ack2 = server
        .inject_text(DEVICE, "把刚才的文字改成福气满满", true)
        .unwrap();
    let _ = collect_items(&mut device);
    wait_until("第 2 轮完成", || {
        server
            .turn_detail(&ack2.turn_id)
            .is_some_and(|d| d.status == "done")
    });

    // 验证多轮追问生效：第 2 轮发给大模型的历史包含第 1 轮对话
    let seen = llm.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(
        seen[1]
            .0
            .iter()
            .any(|m| m.content.as_deref().is_some_and(|c| c.contains("新年快乐"))),
        "同一模拟会话内的多轮追问应保留上下文"
    );

    // 断开会话触发 conversation_closed，等待短暂时间确认长期记忆写入次数恒为 0
    let _ = device.close(None);
    wait_until("会话关闭", || {
        server.active_device_sessions().is_empty()
    });
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(
        mem_store.writes.load(Ordering::SeqCst),
        0,
        "模拟轮次绝不能写入长期记忆"
    );

    server.stop();
}

/// VA2 #4–#5 + VA3：本机 127.0.0.1 调试 HTTP 入口门禁（鉴权、关闭、过期、禁跨源、禁未授权路由）与完整联调流程。
#[test]
fn debug_http_api_enforces_auth_ttl_disable_and_completes_full_turn() {
    struct FakeTraceControl {
        enabled: AtomicBool,
        flushes: AtomicUsize,
    }
    impl ProcessTraceControl for FakeTraceControl {
        fn set_enabled(&self, enabled: bool) -> Result<ProcessTraceToggleResult, String> {
            let previous_enabled = self.enabled.swap(enabled, Ordering::SeqCst);
            Ok(ProcessTraceToggleResult {
                enabled,
                previous_enabled,
                trace_dir_rel: "logs/process-trace".into(),
                using_custom_dir: false,
            })
        }
        fn flush(&self) {
            self.flushes.fetch_add(1, Ordering::SeqCst);
        }
    }

    let trace_ctrl = Arc::new(FakeTraceControl {
        enabled: AtomicBool::new(false),
        flushes: AtomicUsize::new(0),
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["已查询三毫米椴木的雕刻参数。"])])),
        ..Default::default()
    });
    let settings = ConversationSettings {
        asr_corrections: vec![("段木".into(), "椴木".into())],
        ..Default::default()
    };
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        llm,
        Arc::new(FakeTts::default()),
        Arc::new(SimTestTools::default()),
        settings,
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            active_laser_job: Some(Arc::new(|| false)),
            debug_process_trace: Some(trace_ctrl.clone()),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let token = "test-debug-token-0123456789abcdef0123456789abcdef";
    let now = crate::unix_now();
    let debug_host = TestDebugHost::for_server(&server);
    let port = debug_host.enable(&server, token, now, now + 3600);
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();

    // 1. 缺令牌 / 错令牌 / 带浏览器 Origin / 越界路由均被拒绝
    assert_eq!(
        client
            .get(format!("{base}/debug/v1/devices"))
            .send()
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .get(format!("{base}/debug/v1/devices"))
            .header("Authorization", "Bearer wrong-token")
            .send()
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .get(format!("{base}/debug/v1/devices"))
            .header("Authorization", format!("Bearer {token}"))
            .header("Origin", "http://localhost:5173")
            .send()
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(format!("{base}/debug/v1/tools/call"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"name": "laser_safe_action_tool"}))
            .send()
            .unwrap()
            .status(),
        404
    );

    // 2. 无在线设备时列表为空，注入返回 404
    let empty_list: Value = client
        .get(format!("{base}/debug/v1/devices"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(empty_list["devices"].as_array().unwrap().len(), 0);
    assert_eq!(empty_list["active_laser_job"], false);
    assert_eq!(
        client
            .post(format!("{base}/debug/v1/devices/{DEVICE}/inject"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"text": "你好"}))
            .send()
            .unwrap()
            .status(),
        404
    );

    // 3. 上线一台设备并走完过程记录开关 + 文字直通注入 + 明细查询（含同音纠偏）
    let mut device = chat_device(&server, &registry, 1);
    wait_until("设备会话上线", || {
        !server.active_device_sessions().is_empty()
    });

    let pt_on: Value = client
        .post(format!("{base}/debug/v1/process-trace"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"enabled": true}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(pt_on["previous_enabled"], false);
    assert_eq!(pt_on["enabled"], true);
    assert!(trace_ctrl.enabled.load(Ordering::SeqCst));

    let inject_res = client
        .post(format!("{base}/debug/v1/devices/{DEVICE}/inject"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"text": "帮我查三毫米段木参数"}))
        .send()
        .unwrap();
    assert_eq!(inject_res.status(), 202);
    let ack: Value = inject_res.json().unwrap();
    let turn_id = ack["turn_id"].as_str().unwrap().to_owned();
    assert_eq!(ack["simulated"], true);

    let items = collect_items(&mut device);
    assert!(items.iter().any(|i| matches!(i, Item::Frame)));
    wait_until("轮次完成", || {
        server
            .turn_detail(&turn_id)
            .is_some_and(|d| d.status == "done")
    });

    let detail: Value = client
        .get(format!("{base}/debug/v1/turns/{turn_id}"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(detail["simulated"], true);
    assert_eq!(detail["injected_text"], "帮我查三毫米段木参数");
    assert_eq!(detail["corrected_text"], "帮我查三毫米椴木参数");
    assert_eq!(detail["route"], "llm");
    assert!(detail["playback"]["frames"].as_u64().unwrap() > 0);
    assert_eq!(detail["device_online"], true);

    let pt_off: Value = client
        .post(format!("{base}/debug/v1/process-trace"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"enabled": false, "flush": true}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(pt_off["enabled"], false);
    assert!(trace_ctrl.flushes.load(Ordering::SeqCst) >= 1);

    // 4. 过期令牌自动作废（401 token_expired）
    let _ = debug_host.enable(&server, token, now - 90_000, now - 1);
    let expired_res = client
        .get(format!("{base}/debug/v1/devices"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap();
    assert_eq!(expired_res.status(), 401);
    let expired_body: Value = expired_res.json().unwrap();
    assert_eq!(expired_body["error"], "token_expired");

    // 5. 关闭开关后立即停止入口，原令牌无法再访问
    debug_host.disable(&server);
    assert!(debug_host.port().is_none());

    server.stop();
}

/// VC1 核心安全测试：打开测试时间窗后，真实音频轮次的发送与移动被模拟门禁拒绝、有加工任务时停止快路径不发急停、
/// 对话记录标为“模拟（整体测试）”；主动关闭时间窗后立刻恢复普通轮次并记录事件。
#[test]
fn vc1_bench_window_locks_real_audio_turns_skips_estop_and_restores_after_close() {
    let tools = Arc::new(SimTestTools::default());
    tools.strict_mode.store(true, Ordering::Release);
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("直接开始雕刻并移动激光头".into()),
            Ok("停".into()),
            Ok("请移动激光头到原点附近".into()),
        ])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            // 第 1 轮（窗口内真实音频）：模型尝试调用 send + move + preview
            Round::Reply {
                deltas: vec![],
                calls: vec![
                    ToolCall::new(
                        "bw-send",
                        "laser_workflow_tool",
                        r#"{"action":"confirm_send","workflow_id":"wf-1","confirmed":true}"#,
                    ),
                    ToolCall::new(
                        "bw-move",
                        "laser_safe_action_tool",
                        r#"{"action":"absolute_move","x_mm":15,"y_mm":15,"confirmed":true}"#,
                    ),
                    ToolCall::new(
                        "bw-preview",
                        "laser_workflow_tool",
                        r#"{"action":"preview","text":"测试铭牌","material":"椴木","thickness_mm":3}"#,
                    ),
                ],
                delay_ms: 0,
            },
            say(&["测试时间窗内已拒绝发送与移动，只生成了预览。"]),
            // 第 3 轮（关闭时间窗后的普通真实音频）：允许执行正常工具调用
            Round::Reply {
                deltas: vec![],
                calls: vec![ToolCall::new(
                    "normal-move",
                    "laser_safe_action_tool",
                    r#"{"action":"absolute_move","x_mm":10,"y_mm":10,"confirmed":true}"#,
                )],
                delay_ms: 0,
            },
            say(&["已恢复普通轮次并执行移动请求。"]),
        ])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(FakeTts::default()),
        tools.clone(),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    server.set_debug_enabled(true);

    let token = "vc1-test-token-0123456789abcdef0123456789abcdef";
    let now = crate::unix_now();
    let debug_host = TestDebugHost::for_server(&server);
    let port = debug_host.enable(&server, token, now, now + 3600);
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();

    let mut device = chat_device(&server, &registry, 1);
    wait_until("设备会话上线", || {
        !server.active_device_sessions().is_empty()
    });

    // 参数边界校验：max_minutes 为 0 或超过 60 必须 400 拒绝
    assert_eq!(
        client
            .post(format!("{base}/debug/v1/bench-window"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"device_id": DEVICE, "action": "open", "max_minutes": 0}))
            .send()
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        client
            .post(format!("{base}/debug/v1/bench-window"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"device_id": DEVICE, "action": "open", "max_minutes": 61}))
            .send()
            .unwrap()
            .status(),
        400
    );

    // 1. 打开测试时间窗
    let open_res = client
        .post(format!("{base}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"device_id": DEVICE, "action": "open", "max_minutes": 30}))
        .send()
        .unwrap();
    assert_eq!(open_res.status(), 200);
    let open_body: Value = open_res.json().unwrap();
    assert_eq!(open_body["bench_window"]["active"], true);
    assert_eq!(open_body["bench_window"]["max_minutes"], 30);

    let dev_list: Value = client
        .get(format!("{base}/debug/v1/devices"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(dev_list["devices"][0]["bench_window"]["active"], true);

    // 2. 时间窗内真实音频轮次：发送与移动全部被 sim_guard 拒绝，仅预览放行
    speak_manual(&mut device, 1, 500);
    let _ = collect_items(&mut device);
    wait_until("窗口内第 1 轮完成", || {
        server
            .turn_details_for_device(DEVICE, 5)
            .first()
            .is_some_and(|d| d.turn == 1 && d.status == "done")
    });
    {
        let executed = tools.calls.lock().unwrap();
        assert_eq!(executed.len(), 1, "时间窗内只能放行 preview：{executed:?}");
        assert!(executed[0].1.contains("\"preview\""));
    }
    let d1 = server.turn_details_for_device(DEVICE, 5).remove(0);
    assert!(d1.simulated && d1.bench_window);
    assert_eq!(d1.simulated_label.as_deref(), Some("模拟（整体测试）"));
    assert!(d1.speech_began_at_ms.is_some());
    assert!(d1.speech_end_at_ms.is_some());
    assert!(d1.first_audio_frame_at_ms.is_some());
    assert_eq!(d1.tools.iter().filter(|t| t.blocked).count(), 2);

    // 对话记录面板标为 bench_window = true（前端渲染“模拟（整体测试）”）
    let traces = server.status().debug_traces;
    assert_eq!(traces.len(), 1);
    assert!(traces[0].simulated && traces[0].bench_window);

    // 3. 时间窗内有激光任务在跑时，真实音频说“停”绝不发急停
    tools.active_laser_job.store(true, Ordering::Release);
    speak_manual(&mut device, 1, 500);
    let items_stop = collect_items(&mut device);
    assert!(
        texts(&items_stop)
            .iter()
            .any(|s| s.contains("模拟轮次的停止命令未执行")),
        "{:?}",
        texts(&items_stop)
    );
    wait_until("窗口内第 2 轮完成", || {
        server
            .turn_details_for_device(DEVICE, 5)
            .first()
            .is_some_and(|d| d.turn == 2 && d.status == "done")
    });
    assert!(
        !tools
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|(_, a)| a.contains("emergency_stop")),
        "时间窗内有加工任务时停止快路径绝不能发急停"
    );

    // 4. 主动关闭测试时间窗 -> 写入关闭事件，立刻恢复普通轮次
    let close_res = client
        .post(format!("{base}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"device_id": DEVICE, "action": "close"}))
        .send()
        .unwrap();
    assert_eq!(close_res.status(), 200);
    assert!(server.bench_windows().is_empty());
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("测试时间窗已关闭（脚本主动关闭）")),
        "关闭时间窗必须写入诊断事件"
    );

    // 关闭后再次真实语音触发移动：应恢复正常（进入 ToolExecutor，非模拟轮次）
    tools.active_laser_job.store(false, Ordering::Release);
    tools.strict_mode.store(false, Ordering::Release);
    speak_manual(&mut device, 1, 500);
    let _ = collect_items(&mut device);
    wait_until("关闭窗口后第 3 轮完成", || {
        server
            .turn_details_for_device(DEVICE, 5)
            .first()
            .is_some_and(|d| d.turn == 3 && d.status == "done")
    });
    let d3 = server.turn_details_for_device(DEVICE, 5).remove(0);
    assert!(!d3.simulated && !d3.bench_window);
    assert_eq!(d3.simulated_label, None);
    assert!(
        tools
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|(n, a)| n == "laser_safe_action_tool" && a.contains("absolute_move")),
        "关闭时间窗后普通轮次应恢复正常工具执行"
    );

    server.stop();
}

/// VC1 自动关闭全覆盖：到达最长时长自动关闭、设备断开自动关闭、关闭调试开关自动关闭、令牌失效自动关闭，且不污染长期记忆。
#[test]
fn vc1_bench_window_auto_closes_on_timeout_disconnect_disable_and_token_expiry() {
    struct CountingMemoryStore {
        writes: AtomicUsize,
    }
    impl VoiceMemoryStore for CountingMemoryStore {
        fn allowed(&self, _: &str) -> Result<bool, String> {
            Ok(true)
        }
        fn load(&self, _: &str) -> Result<Option<MemoryRecord>, String> {
            Ok(None)
        }
        fn ensure(&self, device_id: &str) -> Result<MemoryRecord, String> {
            Ok(MemoryRecord {
                device_id: device_id.into(),
                summary: String::new(),
                revision: 0,
                updated_at: 0.0,
            })
        }
        fn update(
            &self,
            device_id: &str,
            revision: i64,
            summary: &str,
        ) -> Result<Option<MemoryRecord>, String> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            Ok(Some(MemoryRecord {
                device_id: device_id.into(),
                summary: summary.into(),
                revision: revision + 1,
                updated_at: 1.0,
            }))
        }
        fn list(&self) -> Result<Vec<MemoryRecord>, String> {
            Ok(Vec::new())
        }
    }

    let mem_store = Arc::new(CountingMemoryStore {
        writes: AtomicUsize::new(0),
    });
    let memory = MemoryService::new(mem_store.clone());
    memory.configure(true, || Ok(())).unwrap();

    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("时间窗内聊聊椴木".into())])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["好的，已记录椴木参数仅限本轮。"])])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(FakeTts::default()),
        Arc::new(SimTestTools::default()),
        ConversationSettings::default(),
    )
    .with_memory(memory);

    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let token = "vc1-autoclose-token-0123456789abcdef0123456789";
    let now = crate::unix_now();
    let debug_host = TestDebugHost::for_server(&server);
    let port = debug_host.enable(&server, token, now, now + 3600);
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();

    let mut device = chat_device(&server, &registry, 1);
    wait_until("设备 1 上线", || {
        !server.active_device_sessions().is_empty()
    });

    // A. 超时自动关闭（120 ms 测试时长）
    server
        .shared
        .open_bench_window_for_test(DEVICE, Duration::from_millis(120))
        .unwrap();
    assert_eq!(server.bench_windows().len(), 1);
    // 活跃列表按时间过滤，窗口消失时关闭事件可能尚未写入。
    wait_until("超时关窗并写事件", || {
        server.bench_windows().is_empty()
            && server
                .status()
                .events
                .iter()
                .any(|e| e.text.contains("测试时间窗已关闭（到达最长时长）"))
    });

    // B. 时间窗内跑完一轮真实音频后设备断开：自动关闭且不写长期记忆
    server.open_bench_window(DEVICE, 30).unwrap();
    speak_manual(&mut device, 1, 500);
    let _ = collect_items(&mut device);
    wait_until("窗口内轮次完成", || {
        server
            .turn_details_for_device(DEVICE, 5)
            .first()
            .is_some_and(|d| d.status == "done")
    });
    let _ = device.close(None);
    wait_until("断开后会话与时间窗关闭", || {
        server.active_device_sessions().is_empty() && server.bench_windows().is_empty()
    });
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(
        mem_store.writes.load(Ordering::SeqCst),
        0,
        "时间窗内真实音频轮次绝不能写入长期记忆"
    );
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("测试时间窗已关闭（设备断开）")),
        "设备断开后必须自动关闭时间窗并写事件"
    );

    // C. 重连后打开时间窗，关闭调试开关 -> 自动关闭时间窗
    let _device2 = chat_device(&server, &registry, 1);
    wait_until("设备 2 上线", || {
        !server.active_device_sessions().is_empty()
    });
    server.open_bench_window(DEVICE, 30).unwrap();
    assert_eq!(server.bench_windows().len(), 1);
    debug_host.disable(&server);
    assert!(server.bench_windows().is_empty());
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("测试时间窗已关闭（调试开关已关闭）")),
        "关闭调试开关必须立即关闭时间窗"
    );

    // D. 重新开启调试入口并打开时间窗，令牌过期 -> 拒绝访问并自动关闭时间窗
    let port2 = debug_host.enable(&server, token, now, now + 3600);
    let base2 = format!("http://127.0.0.1:{port2}");
    server.open_bench_window(DEVICE, 30).unwrap();
    assert_eq!(server.bench_windows().len(), 1);
    server.shared.debug_gate.force_expire_for_test();
    let expired_res = client
        .post(format!("{base2}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"device_id": DEVICE, "action": "open", "max_minutes": 10}))
        .send()
        .unwrap();
    assert_eq!(expired_res.status(), 401);
    let _ = base;
    wait_until("令牌失效自动关闭时间窗", || {
        server.bench_windows().is_empty()
    });
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("测试时间窗已关闭（调试令牌已失效）")),
        "令牌失效必须自动关闭时间窗并写事件"
    );

    server.stop();
}

/// VC2 + VC5：数字音频注入仅允许在测试时间窗内使用（窗外 403）、新接口全部经过鉴权与 Origin 校验，
/// 且数字音频注入走完整 VAD/ASR/对话链路。
#[test]
fn silent_injection_does_not_interrupt_the_next_real_answer_on_debug_disable() {
    let (server, registry, fakes) = start_chat(
        FakeLlm {
            rounds: Mutex::new(VecDeque::from([Round::Reply {
                deltas: vec!["这是真实回答。"],
                calls: vec![],
                delay_ms: 400,
            }])),
            ..Default::default()
        },
        &["今天怎么安排"],
        Duration::from_secs(60),
    );
    let mut device = chat_device(&server, &registry, 1);
    let debug = TestDebugHost::for_server(&server);
    let now = crate::unix_now();
    let token = "tok_silent_injection_0123456789abcdef";
    let port = debug.enable(&server, token, now, now + 3600);
    server.open_bench_window(DEVICE, 5).unwrap();
    let response = reqwest::blocking::Client::builder().no_proxy().build().unwrap()
        .post(format!("http://127.0.0.1:{port}/debug/v1/devices/{DEVICE}/inject-audio"))
        .bearer_auth(token)
        .json(&serde_json::json!({"pcm_base64": "AAAA".repeat(3200), "sample_rate":16000, "frame_ms":60}))
        .send().unwrap();
    assert_eq!(
        response.json::<Value>().unwrap()["error"],
        "no_speech_detected"
    );
    server.close_bench_window(
        DEVICE,
        crate::BenchWindowCloseReason::ScriptClosed,
        "结束测试",
    );
    speak_manual(&mut device, 1, 480);
    wait_until("真实回答开始生成", || {
        !fakes.llm.seen.lock().unwrap().is_empty()
    });
    debug.disable(&server);
    wait_until("真实回答结束", || {
        server
            .turn_details_for_device(DEVICE, 1)
            .first()
            .is_some_and(|d| d.finished_at_ms.is_some())
    });
    let turns = server.turn_details_for_device(DEVICE, 1);
    assert!(!turns[0].simulated);
    assert_eq!(turns[0].outcome, "done");
    server.stop();
}

#[test]
fn vc2_digital_audio_inject_requires_bench_window_and_enforces_auth() {
    fn encode_base64_for_test(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0];
            let b1 = *chunk.get(1).unwrap_or(&0);
            let b2 = *chunk.get(2).unwrap_or(&0);
            out.push(TABLE[(b0 >> 2) as usize] as char);
            out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
            if chunk.len() > 1 {
                out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
            } else {
                out.push('=');
            }
            if chunk.len() > 2 {
                out.push(TABLE[(b2 & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
        out
    }

    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("三毫米椴木参数".into())])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["数字对照轮次收到三毫米椴木参数。"])])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr.clone(),
        llm,
        Arc::new(FakeTts::default()),
        Arc::new(SimTestTools::default()),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let token = "vc2-digital-token-0123456789abcdef0123456789abcd";
    let now = crate::unix_now();
    let debug_host = TestDebugHost::for_server(&server);
    let port = debug_host.enable(&server, token, now, now + 3600);
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();

    let mut device = chat_device(&server, &registry, 1);
    wait_until("设备上线", || {
        !server.active_device_sessions().is_empty()
    });

    // 合成 0.36 秒 440 Hz 16 kHz PCM
    let samples = tone(16_000, 440.0, 360, 8000.0);
    let pcm_bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let pcm_b64 = encode_base64_for_test(&pcm_bytes);

    // 1. 新接口全部经过鉴权与 Origin 拦截
    assert_eq!(
        client
            .post(format!("{base}/debug/v1/bench-window"))
            .json(&serde_json::json!({"device_id": DEVICE, "action": "open"}))
            .send()
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .post(format!("{base}/debug/v1/devices/{DEVICE}/inject-audio"))
            .header("Authorization", format!("Bearer {token}"))
            .header("Origin", "http://localhost:5173")
            .json(&serde_json::json!({"pcm_base64": pcm_b64}))
            .send()
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .get(format!("{base}/debug/v1/devices/{DEVICE}/turns"))
            .send()
            .unwrap()
            .status(),
        401
    );

    // 2. 未打开测试时间窗时调用 inject-audio 必须 403 bench_window_required
    let no_win_res = client
        .post(format!("{base}/debug/v1/devices/{DEVICE}/inject-audio"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"pcm_base64": pcm_b64, "sample_rate": 16000, "frame_ms": 60}))
        .send()
        .unwrap();
    assert_eq!(no_win_res.status(), 403);
    let no_win_body: Value = no_win_res.json().unwrap();
    assert_eq!(no_win_body["error"], "bench_window_required");

    // 3. 打开测试时间窗后允许数字音频对照注入，并走完真实 VAD/ASR/TTS 链路
    let open_res = client
        .post(format!("{base}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"device_id": DEVICE, "action": "open", "max_minutes": 10}))
        .send()
        .unwrap();
    assert_eq!(open_res.status(), 200);

    let inject_res = client
        .post(format!("{base}/debug/v1/devices/{DEVICE}/inject-audio"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "pcm_base64": pcm_b64,
            "sample_rate": 16000,
            "frame_ms": 20,
            "lead_silence_ms": 60,
            "tail_silence_ms": 360
        }))
        .send()
        .unwrap();
    assert_eq!(inject_res.status(), 202);
    let ack: Value = inject_res.json().unwrap();
    let turn_id = ack["turn_id"].as_str().unwrap().to_owned();
    assert_eq!(ack["simulated"], true);

    let items = collect_items(&mut device);
    assert!(items.iter().any(|i| matches!(i, Item::Frame)));
    wait_until("数字对照轮次完成", || {
        server
            .turn_detail(&turn_id)
            .is_some_and(|d| d.status == "done")
    });

    let detail: Value = client
        .get(format!("{base}/debug/v1/turns/{turn_id}"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(detail["simulated"], true);
    assert_eq!(detail["bench_window"], true);
    assert_eq!(detail["digital_audio"], true);
    assert_eq!(detail["injected_text"], "三毫米椴木参数");
    assert!(
        !asr.heard.lock().unwrap().is_empty(),
        "数字音频注入必须经过真实 ASR 识别"
    );

    // 设备轮次列表接口可读回该轮
    let turns_res: Value = client
        .get(format!("{base}/debug/v1/devices/{DEVICE}/turns?limit=10"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(turns_res["turns"][0]["turn_id"], turn_id);

    server.stop();
}

/// 审查回归：Echo 模式（409）、撤销设备（403）、非回环 Host（DNS 重绑定 403）与同设备重连自动关闭旧会话时间窗。
#[test]
fn vc1_bench_window_enforces_chat_mode_revocation_host_and_session_binding_on_reconnect() {
    // 1. Echo 模式拒绝打开测试时间窗（409 echo_mode）
    let echo_registry = Arc::new(FakeRegistry::default());
    let echo_server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Echo,
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        echo_registry.clone(),
    )
    .unwrap();
    let _echo_dev = chat_device(&echo_server, &echo_registry, 1);
    wait_until("Echo 设备上线", || {
        !echo_server.active_device_sessions().is_empty()
    });
    let echo_err = echo_server.open_bench_window(DEVICE, 10).unwrap_err();
    assert_eq!(echo_err.http_status, 409);
    assert_eq!(echo_err.code, "echo_mode");
    echo_server.stop();

    // 2. Chat 模式下校验：DNS 重绑定 Host 403、设备重连关闭旧窗、撤销设备拒绝开窗（403）
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("查询状态".into())])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["重连后的普通轮次回复。"])])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(FakeTts::default()),
        Arc::new(SimTestTools::default()),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let token = "vc1-sec-token-0123456789abcdef0123456789abcdef";
    let now = crate::unix_now();
    let debug_host = TestDebugHost::for_server(&server);
    let port = debug_host.enable(&server, token, now, now + 3600);
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();

    // 非回环 Host 头（DNS 重绑定防护）在解析请求体前返回 403 host_not_allowed
    let bad_host_res = client
        .post(format!("{base}/debug/v1/bench-window"))
        .header("Host", "evil.example:18009")
        .header("Authorization", format!("Bearer {token}"))
        .body("not-even-valid-json")
        .send()
        .unwrap();
    assert_eq!(bad_host_res.status(), 403);
    let bad_host_body: Value = bad_host_res.json().unwrap();
    assert_eq!(bad_host_body["error"], "host_not_allowed");

    let _dev1 = chat_device(&server, &registry, 1);
    wait_until("设备 1 上线", || {
        !server.active_device_sessions().is_empty()
    });
    let sess1 = server.active_device_sessions()[0].session_id.clone();
    let win = server.open_bench_window(DEVICE, 10).unwrap();
    assert_eq!(win.session_id, sess1);
    assert_eq!(server.bench_windows().len(), 1);

    // 同一 device_id 建立新连接（设备重连）：自动关闭旧会话时间窗，新会话不再处于时间窗内
    let mut dev2 = chat_device(&server, &registry, 1);
    wait_until("设备重连切换为新 session", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.session_id != sess1)
    });
    assert!(
        server.bench_windows().is_empty(),
        "同设备重连必须关闭旧会话时间窗，绝不延续到新会话"
    );
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("测试时间窗已关闭（设备重连）")),
        "重连关窗应写入事件"
    );

    // 新会话发起普通语音轮次：不应被旧窗口锁为 simulated
    speak_manual(&mut dev2, 1, 500);
    let _ = collect_items(&mut dev2);
    wait_until("新会话第 1 轮完成", || {
        server
            .turn_details_for_device(DEVICE, 5)
            .first()
            .is_some_and(|d| d.status == "done")
    });
    let latest = server.turn_details_for_device(DEVICE, 5).remove(0);
    assert!(!latest.bench_window && !latest.simulated);

    // 撤销设备权限后，不能打开测试时间窗（403 device_revoked）
    registry.set(DEVICE, DeviceStatus::Revoked);
    let revoked_err = server.open_bench_window(DEVICE, 10).unwrap_err();
    assert_eq!(revoked_err.http_status, 403);
    assert_eq!(revoked_err.code, "device_revoked");

    server.stop();
}

/// VE4：测试时间窗内的真实音频轮次禁止调用 `play_music`（防止网上随机语料触发多分钟播歌干扰后续测试），
/// 且关闭测试时间窗后的普通真人轮次恢复允许播放音乐。
#[test]
fn ve4_bench_window_blocks_play_music_and_restores_after_close() {
    let tools = Arc::new(SimTestTools::default());
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("今天天气真不错放首歌听".into()),
            Ok("请帮我放首歌".into()),
        ])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            // 第 1 轮（测试时间窗内）：大模型尝试调 play_music -> 必须被 sim_guard 拒绝
            Round::Reply {
                deltas: vec![],
                calls: vec![ToolCall::new(
                    "c-music-1",
                    "play_music",
                    r#"{"random":true}"#,
                )],
                delay_ms: 0,
            },
            say(&["整体测试期间暂不播放音乐。"]),
            // 第 2 轮（关闭测试时间窗后）：大模型调 play_music -> 必须放行触达 ToolExecutor
            Round::Reply {
                deltas: vec![],
                calls: vec![ToolCall::new(
                    "c-music-2",
                    "play_music",
                    r#"{"random":true}"#,
                )],
                delay_ms: 0,
            },
            say(&["好的，开始为你播放音乐。"]),
        ])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm.clone(),
        Arc::new(FakeTts::default()),
        tools.clone(),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let mut device = chat_device(&server, &registry, 1);
    wait_until("设备上线", || {
        !server.active_device_sessions().is_empty()
    });

    // 1. 开启调试入口并打开测试时间窗，跑一轮真实音频：play_music 必须被拦且不进入 ToolExecutor
    let now = crate::unix_now();
    let debug_host = TestDebugHost::for_server(&server);
    debug_host.enable(
        &server,
        "ve4-music-token-0123456789abcdef0123456789abcdef",
        now,
        now + 3600,
    );
    server.open_bench_window(DEVICE, 10).unwrap();
    speak_manual(&mut device, 1, 500);
    let _ = collect_items(&mut device);
    wait_until("时间窗内第 1 轮完成", || {
        server
            .turn_details_for_device(DEVICE, 5)
            .iter()
            .any(|d| d.turn == 1 && d.status == "done")
    });

    assert!(
        tools.calls.lock().unwrap().is_empty(),
        "测试时间窗内 play_music 绝不能触达 ToolExecutor"
    );
    let t1 = server
        .turn_details_for_device(DEVICE, 5)
        .into_iter()
        .find(|d| d.turn == 1)
        .unwrap();
    assert!(t1.bench_window && t1.simulated);
    assert_eq!(t1.tools.len(), 1);
    assert_eq!(t1.tools[0].name, "play_music");
    assert!(t1.tools[0].blocked);
    assert!(
        t1.tools[0]
            .block_reason
            .as_deref()
            .is_some_and(|r| r.contains("整体测试期间不播放音乐以免干扰后续测试")),
        "拒绝原因须如实记录：{:?}",
        t1.tools[0].block_reason
    );

    // 2. 关闭测试时间窗，跑普通真人轮次：play_music 应恢复正常放行
    assert!(server.close_bench_window(
        DEVICE,
        crate::BenchWindowCloseReason::UserStopped,
        "测试结束",
    ));
    speak_manual(&mut device, 1, 500);
    let _ = collect_items(&mut device);
    wait_until("关窗后第 2 轮完成", || {
        server
            .turn_details_for_device(DEVICE, 5)
            .iter()
            .any(|d| d.turn == 2 && d.status == "done")
    });
    let executed = tools.calls.lock().unwrap().clone();
    assert_eq!(executed.len(), 1, "关窗后的普通轮次 play_music 应正常执行");
    assert_eq!(executed[0].0, "play_music");

    server.stop();
}

/// 模拟轮次生成 `preview_ready` 激光预览后，即使经 `HostTools` 截断超长 `detail`（>1500 字符）
/// 服务端仍经 `call_raw` 提取完整 `workflow_id` 自动静默取消（不残留在桌面弹窗），
/// 而真实真人对话生成的预览绝不自动取消。
#[test]
fn simulated_preview_auto_cancels_workflow_while_real_turn_keeps_it() {
    struct PreviewHost {
        calls: Mutex<Vec<(String, serde_json::Value)>>,
        seq: AtomicUsize,
    }
    impl crate::tools::ToolHost for PreviewHost {
        fn list(&self) -> serde_json::Value {
            serde_json::json!({
                "tools": [{
                    "name": "laser_workflow_tool",
                    "description": "激光加工任务",
                    "inputSchema": {"type": "object"}
                }]
            })
        }
        fn call(
            &self,
            _: &ToolContext,
            name: &str,
            arguments: &serde_json::Value,
        ) -> crate::tools::ToolHostResult {
            self.calls
                .lock()
                .unwrap()
                .push((name.to_owned(), arguments.clone()));
            if name == "laser_workflow_tool"
                && arguments.get("action").and_then(|v| v.as_str()) == Some("preview")
            {
                let n = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
                let wf_id = format!("wf-test-{n}");
                // 构造超过 MAX_RESULT_CHARS(1500) 的 pretty JSON，验证 HostTools 截断后
                // call_raw 依然能完整提取出末尾的 workflow_id 与 status=preview_ready
                let hull: Vec<[f64; 2]> = (0..120)
                    .map(|i| [i as f64 * 0.5, i as f64 * 0.25])
                    .collect();
                let detail = serde_json::to_string_pretty(&serde_json::json!({
                    "result": {
                        "artifacts": {
                            "frame_hull_mm": hull,
                            "gcode_sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                        },
                        "status": "preview_ready",
                        "workflow_id": wf_id,
                    },
                    "success": true,
                }))
                .unwrap();
                assert!(
                    detail.chars().count() > 2000,
                    "须覆盖超过 1500 字符截断场景"
                );
                return crate::tools::ToolHostResult {
                    success: true,
                    result: "laser_workflow_tool 完成".into(),
                    detail: Some(detail),
                };
            }
            crate::tools::ToolHostResult {
                success: true,
                result: "ok".into(),
                detail: None,
            }
        }
    }

    let host = Arc::new(PreviewHost {
        calls: Mutex::default(),
        seq: AtomicUsize::new(0),
    });
    // 按生产装配套上最外层 TimerTools，验证装饰器链完整透传 call_raw 不回落到 1500 字截断
    let tools: Arc<dyn ToolExecutor> = Arc::new(crate::timer::TimerTools {
        original: Arc::new(crate::tools::HostTools::new(host.clone())),
        timers: Arc::new(crate::timer::TimerStore::new()),
        permitted: None,
        disabled: None,
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            // 第 1 轮（模拟文字注入）：生成预览 wf-test-1 -> 服务端应自动静默 cancel
            Round::Reply {
                deltas: vec![],
                calls: vec![ToolCall::new(
                    "c-sim",
                    "laser_workflow_tool",
                    r#"{"action":"preview","text":"福气满满","material":"椴木","thickness_mm":3}"#,
                )],
                delay_ms: 0,
            },
            say(&["模拟预览已生成。"]),
            // 第 2 轮（真实语音对话）：生成预览 wf-test-2 -> 绝不自动 cancel
            Round::Reply {
                deltas: vec![],
                calls: vec![ToolCall::new(
                    "c-real",
                    "laser_workflow_tool",
                    r#"{"action":"preview","text":"新年快乐","material":"椴木","thickness_mm":3}"#,
                )],
                delay_ms: 0,
            },
            say(&["真实预览已生成。"]),
        ])),
        ..Default::default()
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("生成新年快乐预览".to_owned())])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(FakeTts::default()),
        tools,
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let mut device = chat_device(&server, &registry, 1);
    wait_until("设备上线", || {
        !server.active_device_sessions().is_empty()
    });

    // 1. 模拟文字注入生成超长 detail 预览：自动追加一次 cancel wf-test-1，且不暴露给工具明细
    let ack = server
        .inject_text(DEVICE, "生成福气满满预览", true)
        .unwrap();
    let _ = collect_items(&mut device);
    wait_until("模拟轮次完成", || {
        server
            .turn_detail(&ack.turn_id)
            .is_some_and(|d| d.status == "done")
    });
    {
        let recorded = host.calls.lock().unwrap();
        assert_eq!(
            recorded.len(),
            2,
            "模拟预览即使 detail 超 1500 字也须自动静默取消：{recorded:?}"
        );
        assert_eq!(recorded[1].0, "laser_workflow_tool");
        assert_eq!(recorded[1].1["action"], "cancel");
        assert_eq!(recorded[1].1["workflow_id"], "wf-test-1");
        let detail = server.turn_detail(&ack.turn_id).unwrap();
        assert_eq!(detail.tools.len(), 1, "内部静默清理不应污染轮次工具明细");
    }

    // 2. 真实语音生成预览：保留 preview_ready，绝不调用 cancel
    speak_manual(&mut device, 1, 500);
    let _ = collect_items(&mut device);
    wait_until("真实轮次完成", || {
        server
            .turn_details_for_device(DEVICE, 5)
            .iter()
            .any(|d| d.turn == 2 && d.status == "done")
    });
    {
        let recorded = host.calls.lock().unwrap();
        assert_eq!(
            recorded.len(),
            3,
            "真实语音预览绝不能自动取消：{recorded:?}"
        );
        assert_eq!(recorded[2].1["action"], "preview");
    }

    server.stop();
}

/// n146 调试接口只读字段：`GET /debug/v1/devices` 返回当前生效唤醒词（顶层与按设备）及音频通道状态 `audio_channel_open`。
#[test]
fn debug_api_devices_exposes_readonly_wake_word_and_audio_channel_open() {
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(FakeLlm::default()),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            wake_word_for_device: Some(Arc::new(|dev| match dev {
                Some(id) if id == DEVICE => "你好 MOSS".into(),
                _ => "你好小智".into(),
            })),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let now = crate::unix_now();
    let token = "tok_n146_wake_word_check_0123456789abcdef";
    let debug_host = TestDebugHost::for_server(&server);
    let port = debug_host.enable(&server, token, now, now + 3600);
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();

    // 1. 无在线设备时也返回顶层只读 wake_word
    let empty: Value = client
        .get(format!("{base}/debug/v1/devices"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(empty["wake_word"], "你好小智");
    assert_eq!(empty["devices"].as_array().unwrap().len(), 0);

    // 2. WebSocket 设备上线后返回每台设备生效唤醒词与 audio_channel_open=true
    let _device = chat_device(&server, &registry, 1);
    wait_until("设备上线", || {
        !server.active_device_sessions().is_empty()
    });
    let online: Value = client
        .get(format!("{base}/debug/v1/devices"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(online["wake_word"], "你好小智");
    let dev = &online["devices"][0];
    assert_eq!(dev["device_id"], DEVICE);
    assert_eq!(dev["wake_word"], "你好 MOSS");
    assert_eq!(dev["audio_channel_open"], true);

    server.stop();
}

/// n146 返工回归：验证各测试时间窗关窗路径（user_stopped / script_closed / device_disconnected / expired / debug_disabled / device_removed）
/// 在 `BenchWindowStore` 与 `GET /debug/v1/devices` 的只读返回（含 session_id 与 closed_at），
/// 且用户手动结束后设备随后断开不得覆盖 `user_stopped`。
#[test]
fn bench_window_last_closed_tracks_all_close_reasons_on_debug_api() {
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(FakeLlm::default()),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let now = crate::unix_now();
    let token = "tok_n146_close_reason_0123456789abcdef01";
    let debug_host = TestDebugHost::for_server(&server);
    let port = debug_host.enable(&server, token, now, now + 3600);
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();

    let fetch_devices = |tok: &str| -> Value {
        client
            .get(format!("{base}/debug/v1/devices"))
            .header("Authorization", format!("Bearer {tok}"))
            .send()
            .unwrap()
            .json()
            .unwrap()
    };

    // 1. 设备上线并开窗 -> 脚本通过 HTTP 关闭 => script_closed
    let dev1 = chat_device(&server, &registry, 1);
    wait_until("dev1 上线", || {
        !server.active_device_sessions().is_empty()
    });
    let s1 = server.active_device_sessions()[0].session_id.clone();
    server.open_bench_window(DEVICE, 10).unwrap();
    let close_resp = client
        .post(format!("{base}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({ "device_id": DEVICE, "action": "close" }))
        .send()
        .unwrap();
    assert_eq!(close_resp.status(), 200);
    let d1 = fetch_devices(token);
    assert_eq!(
        d1["devices"][0]["bench_window_last_closed"]["reason"],
        "script_closed"
    );
    assert_eq!(
        d1["devices"][0]["bench_window_last_closed"]["session_id"],
        s1
    );
    assert!(
        d1["devices"][0]["bench_window_last_closed"]["closed_at"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );
    assert_eq!(
        d1["bench_window_last_closed"][DEVICE]["reason"],
        "script_closed"
    );

    // 2. 再次开窗 -> 桌面用户点“立即结束测试”（user_stopped）-> 随后设备断开：必须保留 user_stopped
    server.open_bench_window(DEVICE, 10).unwrap();
    assert!(server.close_bench_window(
        DEVICE,
        crate::BenchWindowCloseReason::UserStopped,
        "桌面手动结束",
    ));
    drop(dev1);
    wait_until("dev1 离线", || server.active_device_sessions().is_empty());
    let after_user_stop = fetch_devices(token);
    assert_eq!(
        after_user_stop["bench_window_last_closed"][DEVICE]["reason"],
        "user_stopped"
    );
    assert_eq!(
        after_user_stop["bench_window_last_closed"][DEVICE]["session_id"],
        s1
    );

    // 3. 新会话上线：因上一步用户手动停止过，未重新授权前必须拒绝开窗（403 bench_window_user_stopped）；
    //    桌面重新开启联调开关授权后才能再开窗 -> 直接断开 => device_disconnected
    let dev2 = chat_device(&server, &registry, 1);
    wait_until("dev2 上线", || {
        !server.active_device_sessions().is_empty()
    });
    let s2 = server.active_device_sessions()[0].session_id.clone();
    assert_ne!(s2, s1);
    let blocked_open = client
        .post(format!("{base}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "device_id": DEVICE,
            "action": "open",
            "max_minutes": 10
        }))
        .send()
        .unwrap();
    assert_eq!(blocked_open.status(), 403);
    let blocked_body: Value = blocked_open.json().unwrap();
    assert_eq!(blocked_body["error"], "bench_window_user_stopped");

    // 桌面重新授权（关闭再开启联调开关）清除 user_stopped 锁定
    debug_host.disable(&server);
    let port = debug_host.enable(&server, token, now, now + 3600);
    let base = format!("http://127.0.0.1:{port}");
    let fetch_devices = |tok: &str| -> Value {
        client
            .get(format!("{base}/debug/v1/devices"))
            .header("Authorization", format!("Bearer {tok}"))
            .send()
            .unwrap()
            .json()
            .unwrap()
    };

    server.open_bench_window(DEVICE, 10).unwrap();
    drop(dev2);
    wait_until("dev2 离线", || server.active_device_sessions().is_empty());

    let dev3 = chat_device(&server, &registry, 1);
    wait_until("dev3 上线", || {
        !server.active_device_sessions().is_empty()
    });
    let s3 = server.active_device_sessions()[0].session_id.clone();
    let d3 = fetch_devices(token);
    assert_eq!(d3["devices"][0]["session_id"], s3);
    assert_eq!(
        d3["devices"][0]["bench_window_last_closed"]["reason"],
        "device_disconnected"
    );
    assert_eq!(
        d3["devices"][0]["bench_window_last_closed"]["session_id"],
        s2
    );

    // 4. 短时间窗到期 => expired
    server
        .shared
        .open_bench_window_for_test(DEVICE, Duration::from_millis(60))
        .unwrap();
    wait_until("短时间窗到期", || server.bench_windows().is_empty());
    let d3_exp = fetch_devices(token);
    assert_eq!(
        d3_exp["devices"][0]["bench_window_last_closed"]["reason"],
        "expired"
    );
    assert_eq!(
        d3_exp["devices"][0]["bench_window_last_closed"]["session_id"],
        s3
    );

    // 5. 关闭调试开关 => debug_disabled（再重新打开开关可在内存查到）
    server.open_bench_window(DEVICE, 10).unwrap();
    debug_host.disable(&server);
    let last_disabled = server
        .bench_window_last_closed(DEVICE)
        .expect("应记录 debug_disabled");
    assert_eq!(
        last_disabled.reason,
        crate::BenchWindowCloseReason::DebugDisabled
    );
    assert_eq!(last_disabled.session_id, s3);

    // 6. 移除设备 => device_removed
    let _ = debug_host.enable(&server, token, now, now + 3600);
    server.open_bench_window(DEVICE, 10).unwrap();
    server.clear_device_state(DEVICE);
    let last_removed = server
        .bench_window_last_closed(DEVICE)
        .expect("应记录 device_removed");
    assert_eq!(
        last_removed.reason,
        crate::BenchWindowCloseReason::DeviceRemoved
    );
    assert_eq!(last_removed.session_id, s3);

    drop(dev3);
    server.stop();
}

/// n147：同一轮内任一句降级到本地兜底后，本轮剩余句子（含已预取下一句）都固定走同一兜底合成，
/// 不再切回主合成；下一轮重新先试主合成；事件记录带失败类别与原文摘要，`TurnDetail` 与 `ProcessTrace`
/// `turn_end` 均记录本轮降级句数、兜底模型名与失败类别。
#[test]
fn n147_in_turn_fallback_stays_pinned_and_next_turn_retries_primary() {
    struct ScriptedPrimaryTts {
        calls: Mutex<Vec<String>>,
        fail_first_turn_sentence: AtomicBool,
    }

    impl Tts for ScriptedPrimaryTts {
        fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
            Box::pin(async move {
                self.calls.lock().unwrap().push(text.to_owned());
                if text.contains("第一句失败")
                    && self.fail_first_turn_sentence.load(Ordering::Acquire)
                {
                    // 故意稍作等待，确保第二句已经进入并发预取队列（lookahead）
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    return Err(ProviderError::with_category(
                        DiagCategory::Network,
                        "豆包合成等待超时 (timeout)",
                    ));
                }
                Ok(Pcm {
                    samples: tone(24_000, 440.0, 180, 6000.0),
                    sample_rate: 24_000,
                })
            })
        }
    }

    struct NamedFallbackTts {
        calls: Mutex<Vec<String>>,
    }

    impl Tts for NamedFallbackTts {
        fn model_name(&self) -> Option<String> {
            Some("kokoro".to_owned())
        }

        fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
            Box::pin(async move {
                self.calls.lock().unwrap().push(text.to_owned());
                Ok(Pcm {
                    samples: tone(24_000, 660.0, 180, 6000.0),
                    sample_rate: 24_000,
                })
            })
        }
    }

    let temp = tempfile::tempdir().unwrap();
    laser_runtime::settings_store::update(
        &laser_runtime::settings_store::settings_path(temp.path()),
        |map| {
            map.insert(
                laser_runtime::process_trace::SETTING_KEY.into(),
                Value::Bool(true),
            );
            Ok(())
        },
    )
    .unwrap();
    let trace_dir = temp.path().join(laser_runtime::process_trace::TRACE_DIR);
    let trace = laser_runtime::ProcessTrace::new(temp.path());

    let primary = Arc::new(ScriptedPrimaryTts {
        calls: Mutex::new(Vec::new()),
        fail_first_turn_sentence: AtomicBool::new(true),
    });
    let fallback = Arc::new(NamedFallbackTts {
        calls: Mutex::new(Vec::new()),
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("请播报三句话".into()),
            Ok("下一轮恢复主合成".into()),
        ])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            say(&[
                "第一句失败，测试降级。",
                "第二句即使已预取也必须用兜底。",
                "第三句同样只走兜底。",
            ]),
            say(&["下一轮重新主合成成功。"]),
        ])),
        ..Default::default()
    });
    let mut conversation = Conversation::new(
        asr,
        llm,
        primary.clone(),
        Arc::new(SimTestTools::default()),
        ConversationSettings::default(),
    )
    .with_fallback_tts(fallback.clone());
    conversation.process_trace = Some(trace.clone());

    let diagnostics = DiagnosticsLog::new();
    diagnostics.set_process_trace(trace.clone());
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            diagnostics,
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let mut device = chat_device(&server, &registry, 1);

    // 第 1 轮：第 1 句主合成超时，整轮 3 句都必须改走本地兜底，第 3 句绝不能再试主合成
    speak_manual(&mut device, 1, 500);
    let items1 = collect_items(&mut device);
    assert!(
        texts(&items1)
            .iter()
            .any(|t| t.contains("第三句同样只走兜底"))
    );

    let fb_turn1 = fallback.calls.lock().unwrap().clone();
    assert_eq!(
        fb_turn1,
        vec![
            "第一句失败，测试降级。",
            "第二句即使已预取也必须用兜底。",
            "第三句同样只走兜底。",
        ],
        "本轮一旦降级，剩余句子（含已预取的第二句与第三句）都必须由同一兜底合成"
    );
    let pri_turn1 = primary.calls.lock().unwrap().clone();
    assert!(
        !pri_turn1.iter().any(|s| s.contains("第三句")),
        "降级锁定后绝不应再对本轮第三句调用主合成，实际调用：{pri_turn1:?}"
    );

    // 查第 1 轮 TurnDetail 与警告事件（等 end_turn 写完最终状态）
    wait_until("第 1 轮明细收尾", || {
        server
            .turn_details_for_device(DEVICE, 5)
            .iter()
            .any(|d| d.turn == 1 && d.status == "done")
    });
    let details1 = server.turn_details_for_device(DEVICE, 5);
    let t1 = details1
        .iter()
        .find(|d| d.turn == 1)
        .expect("应存在第 1 轮明细");
    assert_eq!(t1.tts_fallback_sentences, 3);
    assert_eq!(t1.tts_fallback_model.as_deref(), Some("kokoro"));
    assert_eq!(t1.tts_fallback_reasons, vec!["timeout".to_owned()]);
    let events = server.status().events;
    assert!(
        events.iter().any(|e| {
            e.text.contains("主语音合成失败（类别：超时）")
                && !e.text.contains("第一句失败")
                && e.detail.as_deref().unwrap_or("").contains("第一句失败")
        }),
        "降级事件应写明主合成失败类别，并将原文摘要放在 detail（避免落入运行日志），实际事件：{events:?}"
    );

    // 第 2 轮：下一轮重新先试主合成且不走兜底
    speak_manual(&mut device, 1, 500);
    let items2 = collect_items(&mut device);
    assert!(
        texts(&items2)
            .iter()
            .any(|t| t.contains("下一轮重新主合成成功"))
    );

    let fb_after = fallback.calls.lock().unwrap().clone();
    assert_eq!(fb_after.len(), 3, "第 2 轮主合成恢复正常后不应再调用兜底");
    let pri_after = primary.calls.lock().unwrap().clone();
    assert!(
        pri_after.iter().any(|s| s.contains("下一轮重新主合成成功")),
        "第 2 轮必须重新优先尝试主合成"
    );
    wait_until("第 2 轮明细收尾", || {
        server
            .turn_details_for_device(DEVICE, 5)
            .iter()
            .any(|d| d.turn == 2 && d.status == "done")
    });
    let details2 = server.turn_details_for_device(DEVICE, 5);
    let t2 = details2
        .iter()
        .find(|d| d.turn == 2)
        .expect("应存在第 2 轮明细");
    assert_eq!(t2.tts_fallback_sentences, 0);

    // 校验 ProcessTrace `turn_end` 记录了降级句数与兜底模型名（ProcessTrace 异步落盘，把 data 展平到顶层）
    trace.flush();
    wait_until("ProcessTrace turn_end 落盘", || {
        std::fs::read_dir(&trace_dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .any(|day| {
                std::fs::read_to_string(day.join(laser_runtime::process_trace::TIMELINE_JSONL))
                    .ok()
                    .is_some_and(|text| {
                        text.lines().any(|line| {
                            serde_json::from_str::<Value>(line).ok().is_some_and(|obj| {
                                obj["kind"] == "turn_end" && obj["tts_fallback_sentences"] == 3
                            })
                        })
                    })
            })
    });
    let day = std::fs::read_dir(&trace_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.is_dir())
        .expect("应生成过程记录日期目录");
    let jsonl =
        std::fs::read_to_string(day.join(laser_runtime::process_trace::TIMELINE_JSONL)).unwrap();
    let turn1_end = jsonl
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|obj| obj["kind"] == "turn_end" && obj["tts_fallback_sentences"] == 3)
        .expect("ProcessTrace turn_end 应记录 tts_fallback_sentences=3");
    assert_eq!(turn1_end["tts_fallback_model"], "kokoro");
    assert_eq!(
        turn1_end["tts_fallback_reasons"],
        serde_json::json!(["timeout"])
    );

    drop(device);
    server.stop();
}

/// n147：主合成出现可识别的并发 / 限流错误码（如豆包 45000292 / HTTP 429）后，
/// 本会话停止“下一句提前合成”并写警告事件；后续轮次逐句合成（并发数恒为 1）。
#[test]
fn n147_rate_limit_failure_disables_session_prefetch_and_classifies_errors() {
    use crate::{TtsFailureCategory, classify_tts_failure};

    // 先核对各类错误码分类边界（尤其余额不足 402 不得误判为限流）
    assert_eq!(
        classify_tts_failure(&ProviderError::with_category(
            DiagCategory::Quota,
            "豆包合成失败：45000292 并发超限"
        )),
        TtsFailureCategory::RateLimit
    );
    assert_eq!(
        classify_tts_failure(&ProviderError::with_category(
            DiagCategory::Quota,
            "HTTP 429 Too Many Requests"
        )),
        TtsFailureCategory::RateLimit
    );
    assert_eq!(
        classify_tts_failure(&ProviderError::with_category(
            DiagCategory::Quota,
            "HTTP 402 账户余额不足 arrearage"
        )),
        TtsFailureCategory::Other
    );
    assert_eq!(
        classify_tts_failure(&ProviderError::with_category(
            DiagCategory::Auth,
            "HTTP 401 invalid api key"
        )),
        TtsFailureCategory::Auth
    );
    assert_eq!(
        classify_tts_failure(&ProviderError::with_category(
            DiagCategory::Network,
            "request timed out"
        )),
        TtsFailureCategory::Timeout
    );

    struct ConcurrencyTrackingTts {
        fail_first: AtomicBool,
        in_flight: AtomicUsize,
        max_in_flight_turn2: AtomicUsize,
        turn2_active: AtomicBool,
    }

    impl Tts for ConcurrencyTrackingTts {
        fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
            Box::pin(async move {
                if self.fail_first.swap(false, Ordering::AcqRel) {
                    return Err(ProviderError::with_category(
                        DiagCategory::Quota,
                        "豆包合成失败：45000292 QPS 并发超限",
                    ));
                }
                let current = self.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
                if self.turn2_active.load(Ordering::Acquire) {
                    self.max_in_flight_turn2
                        .fetch_max(current, Ordering::AcqRel);
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
                self.in_flight.fetch_sub(1, Ordering::AcqRel);
                let _ = text;
                Ok(Pcm {
                    samples: tone(24_000, 440.0, 180, 6000.0),
                    sample_rate: 24_000,
                })
            })
        }
    }

    let primary = Arc::new(ConcurrencyTrackingTts {
        fail_first: AtomicBool::new(true),
        in_flight: AtomicUsize::new(0),
        max_in_flight_turn2: AtomicUsize::new(0),
        turn2_active: AtomicBool::new(false),
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("第一轮触发限流".into()),
            Ok("第二轮验证串行合成".into()),
        ])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            say(&["触发限流的一句。"]),
            say(&["第一句串行合成。", "第二句不提前预取。", "第三句继续串行。"]),
        ])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        primary.clone(),
        Arc::new(SimTestTools::default()),
        ConversationSettings::default(),
    )
    .with_fallback_tts(Arc::new(FakeTts::default()));

    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let mut device = chat_device(&server, &registry, 1);

    // 第 1 轮触发并发限流 -> 降级兜底并停用本会话预取
    speak_manual(&mut device, 1, 500);
    let _ = collect_items(&mut device);
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("并发或限流") && e.text.contains("本会话已停用下一句提前合成")),
        "触发限流后应记录停止预取的警告事件，实际事件：{:?}",
        server.status().events
    );

    // 第 2 轮三句话：即使每句慢 40ms，也不得同时存在 2 个并发合成请求
    primary.turn2_active.store(true, Ordering::Release);
    speak_manual(&mut device, 1, 500);
    let items2 = collect_items(&mut device);
    assert!(texts(&items2).iter().any(|t| t.contains("第三句继续串行")));
    assert_eq!(
        primary.max_in_flight_turn2.load(Ordering::Acquire),
        1,
        "限流停预取后本会话后续句子必须逐句合成（并发数为 1）"
    );

    drop(device);
    server.stop();
}

/// n147：`TurnEvent::SpeechMore` 收到与首块采样率不同的后续块时，重建重采样器按正确比例输出并写警告事件。
#[test]
fn n147_speech_more_sample_rate_change_rebuilds_resampler_and_emits_warning() {
    struct RateSwitchingStreamTts;

    impl Tts for RateSwitchingStreamTts {
        fn synthesize<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
            Box::pin(async {
                Ok(Pcm {
                    samples: tone(24_000, 440.0, 240, 6000.0),
                    sample_rate: 24_000,
                })
            })
        }

        fn synthesize_stream<'a>(
            &'a self,
            _: &'a str,
            tx: tokio::sync::mpsc::UnboundedSender<Pcm>,
        ) -> BoxFuture<'a, Result<(), ProviderError>> {
            Box::pin(async move {
                // 首块：240 ms @ 24 kHz（5760 样本 -> 下行 24 kHz 下 4 帧）
                let _ = tx.send(Pcm {
                    samples: tone(24_000, 440.0, 240, 6000.0),
                    sample_rate: 24_000,
                });
                // 后续块：240 ms @ 16 kHz（3840 样本 -> 正确重建重采样器到 24 kHz 后也是 5760 样本 = 4 帧）
                let _ = tx.send(Pcm {
                    samples: tone(16_000, 520.0, 240, 6000.0),
                    sample_rate: 16_000,
                });
                Ok(())
            })
        }
    }

    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("测试采样率切换".into())])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["流内采样率切换测试。"])])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(RateSwitchingStreamTts),
        Arc::new(SimTestTools::default()),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 500);
    let items = collect_items(&mut device);
    let frames = items
        .iter()
        .filter(|item| matches!(item, Item::Frame))
        .count();
    assert_eq!(
        frames, 8,
        "240ms@24k + 240ms@16k 正确重采样到 24kHz（60ms/帧）应准确产出 8 帧，实际 {frames} 帧"
    );
    assert!(
        server.status().events.iter().any(|e| e
            .text
            .contains("后续音频块采样率变化（24000 Hz → 16000 Hz），已重建重采样器")),
        "采样率变化时必须记一条警告事件，实际事件：{:?}",
        server.status().events
    );

    drop(device);
    server.stop();
}

/// n147：调试只读合成接口 `/debug/v1/tts/models` 与 `/debug/v1/tts/synthesize`
/// 强制校验开关/令牌/Origin 门禁，返回有效 WAV/采样率/耗时，且绝不干扰在线设备会话。
#[test]
fn n147_debug_tts_endpoints_enforce_auth_and_do_not_interfere_with_active_session() {
    use crate::{
        DebugTtsBenchControl, DebugTtsBenchError, DebugTtsModelEntry, DebugTtsModelsOverview,
        DebugTtsRoleInfo, DebugTtsSynthOutput, DebugTtsSynthRequest,
    };

    struct FakeTtsBenchControl {
        reset_count: AtomicUsize,
    }

    impl DebugTtsBenchControl for FakeTtsBenchControl {
        fn list_models(&self) -> Result<DebugTtsModelsOverview, DebugTtsBenchError> {
            Ok(DebugTtsModelsOverview {
                primary: Some(DebugTtsRoleInfo {
                    id: "cloud".into(),
                    label: "云端合成（doubao / seed-tts-2.0）".into(),
                    kind: "cloud".into(),
                    provider: "doubao".into(),
                    model: "seed-tts-2.0".into(),
                    voice: "zh_female_test".into(),
                    speed: 1.2,
                    speed_adjustable: true,
                }),
                fallback: Some(DebugTtsRoleInfo {
                    id: "kokoro".into(),
                    label: "Kokoro 中文".into(),
                    kind: "local".into(),
                    provider: "local".into(),
                    model: "kokoro".into(),
                    voice: "50 · 小智".into(),
                    speed: 1.2,
                    speed_adjustable: true,
                }),
                models: vec![
                    DebugTtsModelEntry {
                        id: "kokoro".into(),
                        label: "Kokoro 中文".into(),
                        kind: "local".into(),
                        provider: "local".into(),
                        installed: true,
                        ready: true,
                        reason: None,
                        voice: "50 · 小智".into(),
                        speed: 1.2,
                        speed_adjustable: true,
                        is_primary: false,
                        is_fallback: true,
                        paid: false,
                    },
                    DebugTtsModelEntry {
                        id: "cloud".into(),
                        label: "云端合成（doubao / seed-tts-2.0）".into(),
                        kind: "cloud".into(),
                        provider: "doubao".into(),
                        installed: true,
                        ready: true,
                        reason: None,
                        voice: "zh_female_test".into(),
                        speed: 1.2,
                        speed_adjustable: true,
                        is_primary: true,
                        is_fallback: false,
                        paid: true,
                    },
                ],
            })
        }

        fn synthesize(
            &self,
            req: DebugTtsSynthRequest,
        ) -> Result<DebugTtsSynthOutput, DebugTtsBenchError> {
            if req.model_id != "kokoro" {
                return Err(DebugTtsBenchError::new(
                    404,
                    "unknown_tts_model",
                    "未找到模型",
                ));
            }
            Ok(DebugTtsSynthOutput {
                model_id: "kokoro".into(),
                label: "Kokoro 中文".into(),
                kind: "local".into(),
                voice: "50 · 小智".into(),
                speed: req.speed.unwrap_or(1.2),
                sample_rate: 24_000,
                first_chunk_ms: 42,
                total_ms: 95,
                rate_changed: false,
                samples: tone(24_000, 440.0, 200, 6000.0),
            })
        }

        fn reset_workers(&self) {
            self.reset_count.fetch_add(1, Ordering::AcqRel);
        }
    }

    let bench_ctrl = Arc::new(FakeTtsBenchControl {
        reset_count: AtomicUsize::new(0),
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("会话照常工作".into())])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["收到，会话未受干扰。"])])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(FakeTts::default()),
        Arc::new(SimTestTools::default()),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            debug_tts_bench: Some(bench_ctrl.clone()),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let mut device = chat_device(&server, &registry, 1);
    wait_until("设备在线", || {
        !server.active_device_sessions().is_empty()
    });

    let token = "n147-tts-bench-token-0123456789abcdef0123456789";
    let now = crate::unix_now();
    let debug_host = TestDebugHost::for_server(&server);
    let port = debug_host.enable(&server, token, now, now + 3600);
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();

    // 1. 无令牌、错误令牌与带 Origin 均拒绝
    assert_eq!(
        client
            .get(format!("{base}/debug/v1/tts/models"))
            .send()
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", "Bearer wrong-token")
            .json(&serde_json::json!({"model_id": "kokoro", "text": "测试"}))
            .send()
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .header("Origin", "http://localhost:5173")
            .json(&serde_json::json!({"model_id": "kokoro", "text": "测试"}))
            .send()
            .unwrap()
            .status(),
        403
    );

    // 2. 合法令牌调用 GET /debug/v1/tts/models 与 POST /debug/v1/tts/synthesize
    let models_res = client
        .get(format!("{base}/debug/v1/tts/models"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap();
    assert_eq!(models_res.status(), 200);
    let models_json: Value = models_res.json().unwrap();
    assert_eq!(models_json["primary"]["id"], "cloud");
    assert_eq!(models_json["fallback"]["id"], "kokoro");
    assert_eq!(models_json["models"].as_array().unwrap().len(), 2);

    let synth_res = client
        .post(format!("{base}/debug/v1/tts/synthesize"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "model_id": "kokoro",
            "text": "你好，这是离线横评测试。",
            "format": "wav"
        }))
        .send()
        .unwrap();
    assert_eq!(synth_res.status(), 200);
    let synth_json: Value = synth_res.json().unwrap();
    assert_eq!(synth_json["model_id"], "kokoro");
    assert_eq!(synth_json["sample_rate"], 24_000);
    assert_eq!(synth_json["duration_ms"], 200);
    assert_eq!(synth_json["first_chunk_ms"], 42);
    assert_eq!(synth_json["total_ms"], 95);
    let b64 = synth_json["audio_base64"].as_str().unwrap();
    assert!(b64.starts_with("UklGR"), "WAV base64 应以 RIFF 头开头");

    // 3. 验证在线设备完全不受离线合成接口干扰，且随后仍能正常对话
    assert!(
        server.turn_details_for_device(DEVICE, 5).is_empty(),
        "离线合成不应产生设备轮次记录"
    );
    speak_manual(&mut device, 1, 500);
    let items = collect_items(&mut device);
    assert!(
        texts(&items)
            .iter()
            .any(|t| t.contains("收到，会话未受干扰"))
    );

    // 4. 关闭调试开关后拒绝访问并回收横评子进程
    debug_host.disable(&server);
    assert!(
        bench_ctrl.reset_count.load(Ordering::Acquire) >= 1,
        "关闭调试开关时必须回收横评缓存进程"
    );
    assert!(
        client
            .get(format!("{base}/debug/v1/tts/models"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .is_err(),
        "关闭调试开关后 127.0.0.1 调试监听应停止接受请求"
    );

    drop(device);
    server.stop();
}

/// n150 回归：两个测试时间窗之间（当前无打开窗口）在桌面点击“立即结束测试”，
/// 仍须写入 `user_stopped` 关窗记录，且服务端对后续 `open`（含 `allow_offline`）返回 403，
/// 直到桌面重新开启联调开关授权。
#[test]
fn n150_user_stopped_between_windows_blocks_reopen_until_reauthorized() {
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(FakeLlm::default()),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let now = crate::unix_now();
    let token = "tok_n150_user_stopped_between_windows_0123456789";
    let debug_host = TestDebugHost::for_server(&server);
    let port = debug_host.enable(&server, token, now, now + 3600);
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();

    // 1. 设备开窗后断开 -> last_closed = device_disconnected，当前已无打开窗口
    let dev1 = chat_device(&server, &registry, 1);
    wait_until("dev1 上线", || {
        !server.active_device_sessions().is_empty()
    });
    server.open_bench_window(DEVICE, 10).unwrap();
    drop(dev1);
    wait_until("dev1 离线", || server.active_device_sessions().is_empty());
    assert!(server.bench_windows().is_empty());
    assert_eq!(
        server.bench_window_last_closed(DEVICE).unwrap().reason,
        crate::BenchWindowCloseReason::DeviceDisconnected
    );

    // 2. 此时没有打开窗口，桌面用户点“立即结束测试”：必须返回 true 并覆盖为 user_stopped
    assert!(
        server.close_bench_window(
            DEVICE,
            crate::BenchWindowCloseReason::UserStopped,
            "两个时间窗之间用户点击立即结束测试",
        ),
        "无活跃窗口时 UserStopped 也必须写入记录并返回 true"
    );
    assert_eq!(
        server.bench_window_last_closed(DEVICE).unwrap().reason,
        crate::BenchWindowCloseReason::UserStopped
    );

    // 3. 离线预置 open（allow_offline=true）必须被 403 拒绝
    let pre_arm_res = client
        .post(format!("{base}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "device_id": DEVICE,
            "action": "open",
            "max_minutes": 10,
            "allow_offline": true
        }))
        .send()
        .unwrap();
    assert_eq!(pre_arm_res.status(), 403);
    assert_eq!(
        pre_arm_res.json::<Value>().unwrap()["error"],
        "bench_window_user_stopped"
    );

    // 4. 新会话上线后普通 open 也必须返回 403，且 devices 端点能看到 user_stopped
    let dev2 = chat_device(&server, &registry, 1);
    wait_until("dev2 上线", || {
        !server.active_device_sessions().is_empty()
    });
    let devices_json: Value = client
        .get(format!("{base}/debug/v1/devices"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(
        devices_json["bench_window_last_closed"][DEVICE]["reason"],
        "user_stopped"
    );
    let open_res = client
        .post(format!("{base}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "device_id": DEVICE,
            "action": "open",
            "max_minutes": 10
        }))
        .send()
        .unwrap();
    assert_eq!(open_res.status(), 403);
    assert_eq!(
        open_res.json::<Value>().unwrap()["error"],
        "bench_window_user_stopped"
    );

    // 5. 桌面重新开启联调开关授权后恢复允许开窗
    debug_host.disable(&server);
    let port2 = debug_host.enable(&server, token, now, now + 3600);
    let open_after_reauth = client
        .post(format!("http://127.0.0.1:{port2}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "device_id": DEVICE,
            "action": "open",
            "max_minutes": 10
        }))
        .send()
        .unwrap();
    assert_eq!(open_after_reauth.status(), 200);

    drop(dev2);
    server.stop();
}

/// n150 回归（核实项 8）：设备离线时通过 `allow_offline: true` 预置测试时间窗，
/// 设备随后上线瞬间即激活锁定，唤醒后的首轮真实音频对话已受 `sim_guard` 约束，不会出现未上锁空窗；
/// 同时已 `user_stopped` 的设备不得被通配 `"*"` 预置窗口误激活。
#[test]
fn n150_allow_offline_pre_arm_locks_new_session_from_first_turn_and_respects_user_stopped() {
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("直接开始雕刻吧".into())])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            Round::Reply {
                deltas: Vec::new(),
                calls: vec![ToolCall::new(
                    "call-prearm-1",
                    "laser_workflow_tool",
                    r#"{"action":"confirm_send","workflow_id":"wf-1","confirmed":true}"#,
                )],
                delay_ms: 0,
            },
            say(&["当前在测试时间窗内，不能直接发送加工。"]),
        ])),
        ..Default::default()
    });
    let tools = Arc::new(SimTestTools::default());
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(FakeTts::default()),
        tools.clone(),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let now = crate::unix_now();
    let token = "tok_n150_pre_arm_offline_0123456789abcdef";
    let debug_host = TestDebugHost::for_server(&server);
    let port = debug_host.enable(&server, token, now, now + 3600);
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();

    // 1. 不带 allow_offline 时离线开窗仍返回 404
    let no_flag = client
        .post(format!("{base}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "device_id": DEVICE,
            "action": "open",
            "max_minutes": 10
        }))
        .send()
        .unwrap();
    assert_eq!(no_flag.status(), 404);

    // 2. 带 allow_offline: true 通配预置 -> 返回 200 pending=true
    let pre_arm = client
        .post(format!("{base}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "device_id": "*",
            "action": "open",
            "max_minutes": 10,
            "allow_offline": true
        }))
        .send()
        .unwrap();
    assert_eq!(pre_arm.status(), 200);
    let pre_arm_body: Value = pre_arm.json().unwrap();
    assert_eq!(pre_arm_body["pending"], true);

    // 3. 设备刚连上（发送任何音频前），时间窗已自动激活并绑定该会话
    let mut device = chat_device(&server, &registry, 1);
    wait_until("预置时间窗在握手完成前已激活", || {
        server.bench_windows().iter().any(|w| w.device_id == DEVICE)
    });

    // 4. 唤醒后的首轮真实音频请求直接雕刻 -> sim_guard 必须拦截
    speak_manual(&mut device, 1, 500);
    let items = collect_items(&mut device);
    assert!(
        texts(&items).iter().any(|t| t.contains("测试时间窗")),
        "首轮应正常播报拒绝原因：{items:?}"
    );
    assert!(
        tools.calls.lock().unwrap().is_empty(),
        "预置时间窗激活后首轮真实音频绝不能执行物理工具"
    );

    // 5. 用户在桌面点击立即结束测试（针对 dev-1） -> 进入全局 user_stopped 态：
    //    脚本再请求通配 "*" 返回 403，另一台设备 dev-2 上线也不能接上任何测试窗，直到桌面重新开启调试授权
    assert!(server.close_bench_window(
        DEVICE,
        crate::BenchWindowCloseReason::UserStopped,
        "桌面立即结束",
    ));
    drop(device);
    wait_until("设备离线", || {
        server.active_device_sessions().is_empty()
    });

    let pre_arm_star = client
        .post(format!("{base}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "device_id": "*",
            "action": "open",
            "max_minutes": 10,
            "allow_offline": true
        }))
        .send()
        .unwrap();
    assert_eq!(pre_arm_star.status(), 403);
    assert_eq!(
        pre_arm_star.json::<Value>().unwrap()["error"],
        "bench_window_user_stopped"
    );

    let other_id = "aa:bb:cc:dd:ee:02";
    registry.set(other_id, DeviceStatus::Allowed);
    let other_tok = TokenSigner::new(SECRET.to_vec()).issue(CLIENT, other_id, crate::unix_now());
    let mut dev_other = connect(
        &server,
        &[
            ("device-id", other_id.to_owned()),
            ("client-id", CLIENT.to_owned()),
            ("protocol-version", "1".to_owned()),
            ("authorization", format!("Bearer {other_tok}")),
        ],
    );
    let reply_other = hello_with(&mut dev_other, 1, false);
    assert_eq!(reply_other["type"], "hello");
    wait_until("dev_other 上线", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == other_id)
    });
    assert!(
        server.bench_windows().is_empty(),
        "结束 dev-1 后，另一台设备 dev-2 上线绝不能通过通配窗口自动接上"
    );
    let open_other = client
        .post(format!("{base}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "device_id": other_id,
            "action": "open",
            "max_minutes": 10
        }))
        .send()
        .unwrap();
    assert_eq!(open_other.status(), 403);
    assert_eq!(
        open_other.json::<Value>().unwrap()["error"],
        "bench_window_user_stopped"
    );

    drop(dev_other);
    wait_until("dev_other 离线", || {
        server.active_device_sessions().is_empty()
    });

    // 桌面重新开启调试授权后，通配 `*` 重新允许预置并可挂载新接入设备
    debug_host.disable(&server);
    let port2 = debug_host.enable(&server, token, now, now + 3600);
    let pre_arm_reauth = client
        .post(format!("http://127.0.0.1:{port2}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "device_id": "*",
            "action": "open",
            "max_minutes": 10,
            "allow_offline": true
        }))
        .send()
        .unwrap();
    assert_eq!(pre_arm_reauth.status(), 200);
    let dev2 = chat_device(&server, &registry, 1);
    wait_until("重授权后 dev2 自动激活时间窗", || {
        server.bench_windows().iter().any(|w| w.device_id == DEVICE)
    });

    drop(dev2);
    server.stop();
}

/// n150 回归：`TtsPrefetchGate` 限流暂停后在冷却到期或显式 reset 时自动恢复预取。
#[tokio::test]
async fn n150_tts_prefetch_gate_recovers_after_cooldown_and_reset() {
    use crate::conversation::TtsPrefetchGate;

    let gate = TtsPrefetchGate::new(Duration::from_millis(50));
    assert!(!gate.is_disabled());
    assert!(gate.disable_for_cooldown(), "首次触发限流应返回 true");
    assert!(gate.is_disabled());
    assert!(
        !gate.disable_for_cooldown(),
        "同一次冷却内重复触发应返回 false 避免刷屏警告"
    );

    tokio::time::sleep(Duration::from_millis(70)).await;
    assert!(!gate.is_disabled(), "冷却到期后应自动恢复预取");
    assert!(
        gate.disable_for_cooldown(),
        "冷却恢复后再次限流应重新触发暂停"
    );
    assert!(gate.is_disabled());
    gate.reset();
    assert!(
        !gate.is_disabled(),
        "end_conversation 调用 reset 应立即恢复"
    );
}

#[test]
fn round3_item5_voice_post_routes_reverify_grant_after_slow_body_upload() {
    use std::io::{Read as _, Write as _};
    use std::net::TcpStream;

    let llm_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(FakeLlm {
            rounds: Mutex::new(VecDeque::from([say(&["不应被注入触发"])])),
            ..Default::default()
        }),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let _device = chat_device(&server, &registry, 1);

    let now = crate::unix_now();
    let token1 = "tok_round3_item5_slow_body_upload_0123456789abcdef";
    let debug_host = TestDebugHost::for_server(&server);
    let port = debug_host.enable(&server, token1, now, now + 3600);

    // 1. /debug/v1/devices/{id}/inject 上传正文到一半时关掉开关 -> 读完正文后二次校验必须拒绝，不送进会话
    let full_body = r#"{"text":"你好小智"}"#.as_bytes();
    let split = 8; // 在 `"{"text":` 后切分
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let req_head = format!(
        "POST /debug/v1/devices/{DEVICE}/inject HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Authorization: Bearer {token1}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        full_body.len()
    );
    stream.write_all(req_head.as_bytes()).unwrap();
    stream.write_all(&full_body[..split]).unwrap();
    stream.flush().unwrap();
    std::thread::sleep(Duration::from_millis(80));

    // 上传途中关闭开关（内存中关门禁，但半开连接继续留在当前监听上等待读完正文）
    debug_host.gate.disable();

    stream.write_all(&full_body[split..]).unwrap();
    stream.flush().unwrap();
    let mut raw_resp = String::new();
    let _ = stream.read_to_string(&mut raw_resp);

    assert!(
        !raw_resp.starts_with("HTTP/1.1 202"),
        "条目5：文字注入正文上传途中关开关，读完正文后必须拒绝而非 202：{raw_resp}"
    );
    assert!(
        raw_resp.contains("debug_disabled"),
        "条目5：应返回 debug_disabled：{raw_resp}"
    );
    assert!(
        server
            .shared
            .state
            .turn_details_for_device(DEVICE, 5)
            .is_empty(),
        "条目5：被拒的文字注入绝不能送进会话产生轮次"
    );

    // 2. /debug/v1/bench-window 上传正文到一半时重开新代令牌 -> 读完正文后旧代必须 401 拒绝，不得开窗
    let token2 = "tok_round3_item5_second_gen_token_0123456789abcdef";
    debug_host.gate.enable(token2.to_owned(), now, now + 3600);
    let bw_body = format!(r#"{{"device_id":"{DEVICE}","action":"open","max_minutes":5}}"#);
    let bw_split = bw_body.len() / 2;
    let mut bw_stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    bw_stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let bw_head = format!(
        "POST /debug/v1/bench-window HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Authorization: Bearer {token2}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{}",
        bw_body.len(),
        &bw_body[..bw_split]
    );
    bw_stream.write_all(bw_head.as_bytes()).unwrap();
    bw_stream.flush().unwrap();
    std::thread::sleep(Duration::from_millis(80));

    // 重开新代令牌（token3，新代次）
    let token3 = "tok_round3_item5_third_gen_token_0123456789abcdef0";
    debug_host.gate.enable(token3.to_owned(), now, now + 3600);

    bw_stream
        .write_all(&bw_body.as_bytes()[bw_split..])
        .unwrap();
    bw_stream.flush().unwrap();
    let mut bw_resp = String::new();
    let _ = bw_stream.read_to_string(&mut bw_resp);

    assert!(
        bw_resp.starts_with("HTTP/1.1 401"),
        "条目5：时间窗上传正文期间重开新令牌，旧代必须 401 拒绝：{bw_resp}"
    );
    assert!(
        server.bench_windows().is_empty(),
        "条目5：被拒的旧代请求绝不能打开测试时间窗"
    );

    // 3. /debug/v1/devices/{id}/inject-audio（先用 token3 正常开窗，再测上传途中关开关）
    let open_res = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("http://127.0.0.1:{port}/debug/v1/bench-window"))
        .header("Authorization", format!("Bearer {token3}"))
        .json(&serde_json::json!({"device_id": DEVICE, "action": "open", "max_minutes": 5}))
        .send()
        .unwrap();
    assert_eq!(open_res.status(), 200);

    let pcm_b64 = "AAAA".repeat(200);
    let audio_body = format!(r#"{{"pcm_base64":"{pcm_b64}","sample_rate":16000}}"#);
    let audio_split = audio_body.len() / 2;
    let mut audio_stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    audio_stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let audio_head = format!(
        "POST /debug/v1/devices/{DEVICE}/inject-audio HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Authorization: Bearer {token3}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{}",
        audio_body.len(),
        &audio_body[..audio_split]
    );
    audio_stream.write_all(audio_head.as_bytes()).unwrap();
    audio_stream.flush().unwrap();
    std::thread::sleep(Duration::from_millis(80));

    debug_host.gate.disable();

    audio_stream
        .write_all(&audio_body.as_bytes()[audio_split..])
        .unwrap();
    audio_stream.flush().unwrap();
    let mut audio_resp = String::new();
    let _ = audio_stream.read_to_string(&mut audio_resp);

    assert!(
        !audio_resp.starts_with("HTTP/1.1 202"),
        "条目5：音频注入正文上传途中关开关，读完正文后必须拒绝而非 202：{audio_resp}"
    );
    assert!(
        audio_resp.contains("debug_disabled"),
        "条目5：音频注入应返回 debug_disabled：{audio_resp}"
    );
    let _ = llm_calls;

    server.stop();
}

#[test]
fn round4_m2_disabling_or_reopening_aborts_active_simulated_turn_and_queued_audio_feed() {
    struct SlowTool {
        entered: Arc<AtomicBool>,
    }
    impl ToolExecutor for SlowTool {
        fn tools(&self) -> Vec<ToolSpec> {
            vec![ToolSpec {
                name: "get_weather".into(),
                description: "weather".into(),
                parameters: serde_json::json!({"type": "object"}),
            }]
        }
        fn call<'a>(
            &'a self,
            _: &'a ToolContext,
            _: &'a str,
            _: &'a str,
        ) -> moss_voice_providers::BoxFuture<'a, ToolOutcome> {
            let entered = self.entered.clone();
            Box::pin(async move {
                entered.store(true, Ordering::Release);
                tokio::time::sleep(Duration::from_millis(350)).await;
                ToolOutcome::Reply("晴 22 度".into())
            })
        }
    }

    let tool_entered = Arc::new(AtomicBool::new(false));
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            call("get_weather"),
            say(&["第二轮回复不应发出。"]),
            say(&["第三轮也不应发出。"]),
        ])),
        ..Default::default()
    });
    let slow_tool = Arc::new(SlowTool {
        entered: tool_entered.clone(),
    });
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        llm.clone(),
        Arc::new(FakeTts::default()),
        slow_tool,
        ConversationSettings {
            wait_cue: false,
            ..ConversationSettings::default()
        },
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let _device = chat_device(&server, &registry, 1);

    let now = crate::unix_now();
    let token1 = "tok_round4_m2_active_turn_abort_0123456789abcdef";
    let debug_host = TestDebugHost::for_server(&server);
    let port = debug_host.enable(&server, token1, now, now + 3600);
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();

    // 1. 发起文字注入，进入慢工具期间立即关开关 -> 必须中止第 2 轮外发
    let inject_res = client
        .post(format!(
            "http://127.0.0.1:{port}/debug/v1/devices/{DEVICE}/inject"
        ))
        .header("Authorization", format!("Bearer {token1}"))
        .json(&serde_json::json!({"text": "今天天气怎么样"}))
        .send()
        .unwrap();
    assert_eq!(inject_res.status(), 202);
    wait_until("进入慢工具", || tool_entered.load(Ordering::Acquire));

    debug_host.gate.disable();
    server.on_debug_disabled(
        crate::BenchWindowCloseReason::DebugDisabled,
        "调试开关已关闭",
    );
    std::thread::sleep(Duration::from_millis(550));
    let seen_after_disable = llm.seen.lock().unwrap().len();
    assert_eq!(
        seen_after_disable, 1,
        "M2：关开关时已开始的模拟轮次必须中止，不得继续发起第 2 轮大模型外发（实际调用 {seen_after_disable} 次）"
    );

    // 2. 音频注入喂帧中途关闭再重开新代令牌（新代重开时间窗）：旧代音频喂帧必须作废，不得触发新轮次
    let token2 = "tok_round4_m2_audio_gen2_0123456789abcdef012345";
    debug_host.gate.enable(token2.to_owned(), now, now + 3600);
    server.on_debug_enabled();
    assert_eq!(
        client
            .post(format!("http://127.0.0.1:{port}/debug/v1/bench-window"))
            .header("Authorization", format!("Bearer {token2}"))
            .json(&serde_json::json!({"device_id": DEVICE, "action": "open", "max_minutes": 5}))
            .send()
            .unwrap()
            .status(),
        200
    );
    let pcm_samples = tone(16_000, 440.0, 500, 12_000.0);
    let mut pcm_bytes = Vec::with_capacity(pcm_samples.len() * 2);
    for s in pcm_samples {
        pcm_bytes.extend_from_slice(&s.to_le_bytes());
    }
    let pcm_b64 = moss_voice_providers::vision::data_url("application/octet-stream", &pcm_bytes)
        .split_once(",")
        .unwrap()
        .1
        .to_owned();
    let audio_thread = std::thread::spawn(move || {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
            .post(format!(
                "http://127.0.0.1:{port}/debug/v1/devices/{DEVICE}/inject-audio"
            ))
            .header("Authorization", format!("Bearer {token2}"))
            .json(&serde_json::json!({
                "pcm_base64": pcm_b64,
                "sample_rate": 16000,
                "frame_ms": 60,
                "lead_silence_ms": 180,
                "tail_silence_ms": 400
            }))
            .send()
    });
    std::thread::sleep(Duration::from_millis(120));
    let token3 = "tok_round4_m2_audio_gen3_0123456789abcdef012345";
    debug_host.gate.enable(token3.to_owned(), now, now + 3600);
    let audio_res = audio_thread.join().unwrap().unwrap();
    assert!(
        !audio_res.status().is_success(),
        "M2：音频注入喂帧中途重开新代令牌后旧代注入必须被拒绝而非 202，实际：{}",
        audio_res.status()
    );
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        llm.seen.lock().unwrap().len(),
        1,
        "M2：旧代音频注入作废后绝不能触发新的大模型调用"
    );

    // 3. 已入队但携带旧令牌代次的文字注入：会话出队核验代次不一致，必须拒绝且 0 外发
    let (stale_tx, stale_rx) = tokio::sync::oneshot::channel();
    server
        .device_request(
            DEVICE,
            crate::DeviceRequest::InjectText {
                text: "旧代排队注入".into(),
                simulated: true,
                auth: Some(crate::debug_api::DebugAuthGrant { generation: 1 }),
                reply: stale_tx,
            },
        )
        .unwrap();
    let stale_err = stale_rx
        .blocking_recv()
        .unwrap()
        .expect_err("M2：旧代排队 InjectText 在会话出队开轮前必须被拒");
    assert_eq!(stale_err.http_status, 401);
    assert_eq!(stale_err.code, "unauthorized");
    assert_eq!(
        llm.seen.lock().unwrap().len(),
        1,
        "M2：被拒的旧代排队 InjectText 绝不能发起大模型调用"
    );

    // 4. 真实对话不受关开关影响：先关掉步骤 2 打开的测试时间窗，再启动真实轮次（simulated=false）途中关闭调试开关，真实轮次仍须正常完成
    server.close_bench_window(
        DEVICE,
        crate::BenchWindowCloseReason::ScriptClosed,
        "关闭时间窗恢复真实对话",
    );
    llm.rounds.lock().unwrap().clear();
    llm.rounds
        .lock()
        .unwrap()
        .push_back(say(&["真实轮次正常回复。"]));
    let real_ack = server
        .inject_text(DEVICE, "真实对话不该被调试开关打断", false)
        .unwrap();
    debug_host.gate.disable();
    server.on_debug_disabled(
        crate::BenchWindowCloseReason::DebugDisabled,
        "调试开关已关闭",
    );
    wait_until("真实轮次不受关开关影响正常完成", || {
        server
            .shared
            .state
            .turn_detail(&real_ack.turn_id)
            .is_some_and(|d| d.status == "done" && d.outcome == "done")
    });

    server.stop();
}

#[test]
fn round4_m5_simulated_turn_denies_camera_and_history_photo_by_default() {
    // 1. 单元门禁：模拟轮次默认拒绝 self_camera_take_photo 与 camera_look_tool（含 source=xiaozhi）
    assert!(
        crate::sim_guard::check_simulated_tool(
            "device__self_camera_take_photo",
            Some("self.camera.take_photo"),
            r#"{"question":"看看前面"}"#,
            false,
        )
        .is_err(),
        "M5：模拟轮次必须默认拒绝 device__self_camera_take_photo"
    );
    assert!(
        crate::sim_guard::check_simulated_tool(
            crate::host_camera::CAMERA_LOOK_TOOL_NAME,
            None,
            r#"{"source":"xiaozhi","question":"看看前面"}"#,
            false,
        )
        .is_err(),
        "M5：模拟轮次必须默认拒绝 camera_look_tool（含显式 xiaozhi）"
    );

    // 2. 端到端会话测试：历史照片绝不能被模拟轮次复用，且未获桌面一次性许可时调用拍照工具直接被拒
    struct KeepHistoryVisionFactory;
    impl crate::vision::VisionFactory for KeepHistoryVisionFactory {
        fn ready(&self) -> bool {
            true
        }
        fn open(&self) -> Option<crate::vision::VisionSession> {
            None
        }
        fn still_current(&self, _: u64) -> bool {
            true
        }
        fn keep_in_history(&self) -> bool {
            true
        }
    }

    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            say(&["看到桌子了。"]),
            Round::Reply {
                deltas: Vec::new(),
                calls: vec![ToolCall::new(
                    "cam1",
                    "device__self_camera_take_photo",
                    r#"{"question":"拍一下"}"#,
                )],
                delay_ms: 0,
            },
            say(&["已收到拒绝。"]),
        ])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        llm.clone(),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings {
            wait_cue: false,
            ..ConversationSettings::default()
        },
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            vision: Some(Arc::new(KeepHistoryVisionFactory)),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let _device = chat_device(&server, &registry, 1);

    // 预置一张真实用户照片进 VisionPhotos，先跑一轮真实对话（simulated=false）使其进入 session.history
    server.shared.vision_photos.put(
        DEVICE,
        crate::vision::Photo {
            question: "桌子上是什么".into(),
            text: "一个杯子".into(),
            data_url: "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAA==".into(),
            vision_auth_generation: 1,
        },
    );
    let real_ack = server
        .inject_text(DEVICE, "再说一遍刚看到的", false)
        .unwrap();
    wait_until("真实轮次完成", || {
        server
            .shared
            .state
            .turn_detail(&real_ack.turn_id)
            .is_some_and(|d| d.status == "done")
    });

    // 再跑模拟轮次（无一次性看图许可）：不得复用历史照片，且设备拍照工具必须被拦截
    let sim_ack = server.inject_text(DEVICE, "再拍一张看看", true).unwrap();
    wait_until("模拟轮次完成", || {
        server
            .shared
            .state
            .turn_detail(&sim_ack.turn_id)
            .is_some_and(|d| d.status == "done")
    });
    let seen = llm.seen.lock().unwrap();
    let sim_saw_images = seen
        .iter()
        .skip(1)
        .any(|(msgs, _)| msgs.iter().any(|m| !m.images.is_empty()));
    assert!(
        !sim_saw_images,
        "M5：模拟轮次绝不能复用正式对话遗留的历史照片"
    );
    let sim_detail = server.shared.state.turn_detail(&sim_ack.turn_id).unwrap();
    assert!(
        sim_detail
            .tools
            .iter()
            .any(|t| t.name == "device__self_camera_take_photo" && t.blocked),
        "M5：无一次性许可时，模拟轮次调用拍照工具必须被拦截：{:?}",
        sim_detail.tools
    );

    server.stop();
}

#[test]
fn round4_m5_simulated_camera_allows_once_with_desktop_consent_and_guards_explain_endpoint() {
    use crate::vision::{VisionFactory, VisionSession};
    use moss_voice_providers::BoxFuture;
    use moss_voice_providers::vision::{VisionProvider, VisionReply};
    use std::sync::atomic::AtomicBool;

    struct CountingVisionProvider {
        calls: Arc<AtomicUsize>,
        questions: Arc<Mutex<Vec<String>>>,
    }
    impl VisionProvider for CountingVisionProvider {
        fn explain<'a>(
            &'a self,
            _: &'a str,
            _: &'a str,
            _: &'a [u8],
        ) -> BoxFuture<'a, Result<String, moss_voice_providers::vision::VisionFailure>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move { Ok("桌面有一个木块".into()) })
        }
        fn explain_with_meta<'a>(
            &'a self,
            question: &'a str,
            _: &'a str,
            _: &'a [u8],
        ) -> BoxFuture<'a, Result<VisionReply, moss_voice_providers::vision::VisionFailure>>
        {
            self.questions.lock().unwrap().push(question.to_owned());
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                Ok(VisionReply {
                    text: "桌面有一个木块".into(),
                    trusted_for_capability_probe: true,
                    usage: None,
                })
            })
        }
    }
    struct OneShotVisionFactory {
        calls: Arc<AtomicUsize>,
        questions: Arc<Mutex<Vec<String>>>,
    }
    impl VisionFactory for OneShotVisionFactory {
        fn ready(&self) -> bool {
            true
        }
        fn open(&self) -> Option<VisionSession> {
            Some(VisionSession {
                provider: Arc::new(CountingVisionProvider {
                    calls: self.calls.clone(),
                    questions: self.questions.clone(),
                }),
                generation: 1,
            })
        }
        fn still_current(&self, _: u64) -> bool {
            true
        }
        fn keep_in_history(&self) -> bool {
            true
        }
    }

    let vision_calls = Arc::new(AtomicUsize::new(0));
    let one_shot_grant = Arc::new(AtomicBool::new(false));
    let grant_for_cfg = one_shot_grant.clone();

    let questions = Arc::new(Mutex::new(Vec::new()));
    let temp = tempfile::tempdir().unwrap();
    laser_runtime::settings_store::update(
        &laser_runtime::settings_store::settings_path(temp.path()),
        |map| {
            map.insert(
                laser_runtime::process_trace::SETTING_KEY.into(),
                Value::Bool(true),
            );
            Ok(())
        },
    )
    .unwrap();
    let trace = laser_runtime::ProcessTrace::new(temp.path());
    let llm = Arc::new(FakeLlm::default());
    let mut conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        llm.clone(),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings {
            wait_cue: false,
            ..ConversationSettings::default()
        },
    );
    conversation.process_trace = Some(trace.clone());
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            vision: Some(Arc::new(OneShotVisionFactory {
                calls: vision_calls.clone(),
                questions: questions.clone(),
            })),
            simulated_camera_consent: Some(Arc::new(move || {
                grant_for_cfg.swap(false, Ordering::AcqRel)
            })),
            idle_timeout: Duration::from_secs(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let mut device = allowed_device_with(&server, &registry, 1, true);
    let init = read_mcp(&mut device);
    reply_mcp(
        &mut device,
        &init["id"],
        serde_json::json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{}}}),
    );
    assert_eq!(read_mcp(&mut device)["method"], "notifications/initialized");
    let list = read_mcp(&mut device);
    reply_mcp(
        &mut device,
        &list["id"],
        serde_json::json!({"tools":[
            {"name":"self.camera.take_photo","description":"拍照","inputSchema":{"type":"object"}}
        ]}),
    );
    wait_until("上报摄像头", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_tools.iter().any(|t| t == "self.camera.take_photo"))
    });

    // 1) 开启测试时间窗，直接向 /mcp/vision/explain 上传 1x1 PNG：
    //    无一次性许可 -> 403 vision_simulated_consent_required 且 0 次识图外发
    let now = crate::unix_now();
    let debug_host = TestDebugHost::for_server(&server);
    let _port = debug_host.enable(
        &server,
        "tok_m5_explain_0123456789abcdef0123456789",
        now,
        now + 3600,
    );
    server.open_bench_window(DEVICE, 5).unwrap();
    let explain_token = server.shared.signer.issue(CLIENT, DEVICE, now);
    let explain_url = format!("http://127.0.0.1:{}/mcp/vision/explain", server.http_port());
    let png_1x1: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let http_client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();
    let post_explain = |question: &str| {
        let boundary = "----mossM5ExplainBoundary";
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"question\"\r\n\r\n{question}\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"cam.png\"\r\nContent-Type: image/png\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(&png_1x1);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        http_client
            .post(&explain_url)
            .header("Device-Id", DEVICE)
            .header("Client-Id", CLIENT)
            .header("Authorization", format!("Bearer {explain_token}"))
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .unwrap()
    };

    let denied = post_explain("看看前面");
    assert_eq!(denied.status(), 403);
    assert_eq!(
        denied.json::<Value>().unwrap()["error"]["code"],
        "vision_simulated_consent_required"
    );
    assert_eq!(vision_calls.load(Ordering::SeqCst), 0);

    // 授予 1 次桌面一次性许可 -> /mcp/vision/explain 放行 1 次、不写入 VisionPhotos，第 2 次立刻被拒
    one_shot_grant.store(true, Ordering::Release);
    let allowed = post_explain("看看前面");
    assert_eq!(allowed.status(), 200);
    assert_eq!(vision_calls.load(Ordering::SeqCst), 1);
    assert!(
        !one_shot_grant.load(Ordering::Acquire),
        "M5：一次性许可必须当场消费"
    );
    assert!(
        server.shared.vision_photos.take(DEVICE).is_none(),
        "M5：测试时间窗内即使获一次性许可，也不得把模拟照片写入 VisionPhotos 留给后续轮次"
    );
    let second_denied = post_explain("看看前面");
    assert_eq!(second_denied.status(), 403);
    assert_eq!(vision_calls.load(Ordering::SeqCst), 1);

    // 关闭测试时间窗后（真实对话）：无需调试许可即可正常走 /mcp/vision/explain
    server.close_bench_window(
        DEVICE,
        crate::BenchWindowCloseReason::ScriptClosed,
        "关闭时间窗恢复真实对话",
    );
    let real_ok = post_explain("看看前面");
    assert_eq!(real_ok.status(), 200, "M5：真实对话看图行为不得受影响");
    assert_eq!(vision_calls.load(Ordering::SeqCst), 2);
    let _ = server.shared.vision_photos.take(DEVICE);

    let start = |question: &str, simulated| {
        *llm.rounds.lock().unwrap() = VecDeque::from([
            Round::Reply {
                deltas: vec![],
                calls: vec![ToolCall::new(
                    "camera",
                    "device__self_camera_take_photo",
                    serde_json::json!({"question": question}).to_string(),
                )],
                delay_ms: 0,
            },
            say(&["看好了。"]),
        ]);
        server
            .inject_text(DEVICE, "帮我拍照", simulated)
            .unwrap()
            .turn_id
    };
    let next_capture = |device: &mut Device| loop {
        if let Message::Text(text) = device.read().unwrap() {
            let msg: Value = serde_json::from_str(&text).unwrap();
            let payload = &msg["payload"];
            if payload["params"]["name"] == "self.camera.take_photo" {
                break (
                    payload["id"].clone(),
                    payload["params"]["arguments"]["question"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                );
            }
        }
    };
    let finish = |id: &str| {
        wait_until("拍照轮次结束", || {
            server
                .turn_detail(id)
                .is_some_and(|d| d.finished_at_ms.is_some())
        });
        server.turn_detail(id).unwrap()
    };

    // 模拟拍照下发后打断，真实拍照已下发才收到前一张照片。
    one_shot_grant.store(true, Ordering::Release);
    let interrupted = start("旧模拟问题", true);
    let (_, old) = next_capture(&mut device);
    assert!(!one_shot_grant.load(Ordering::Acquire));
    send_json(
        &mut device,
        r#"{"type":"abort","reason":"wake_word_detected"}"#,
    );
    assert_eq!(finish(&interrupted).outcome, "interrupted");
    let real_question = "请读出 __moss_camera_simulated__: 这段字";
    let real = start(real_question, false);
    let (id, wire) = next_capture(&mut device);
    assert_eq!(wire, real_question);
    let before = vision_calls.load(Ordering::SeqCst);
    assert_eq!(
        post_explain(&old).status(),
        403,
        "真实拍照已发出，仍须拦截迟到的模拟照片"
    );
    assert_eq!(vision_calls.load(Ordering::SeqCst), before);
    assert!(server.shared.vision_photos.take(DEVICE).is_none());
    assert_eq!(post_explain(&wire).status(), 200);
    assert_eq!(
        server.shared.vision_photos.take(DEVICE).unwrap().question,
        real_question
    );
    reply_mcp(
        &mut device,
        &id,
        serde_json::json!({"content":[{"type":"text","text":"真实拍照完成"}]}),
    );
    assert_eq!(finish(&real).outcome, "done");

    // 真问题与协议保留字完全撞名时，无损还原一次，不把文字递归当成指令。
    let literal = "__moss_camera_simulated__:bad:这是用户输入";
    let real_literal = start(literal, false);
    let (id, escaped) = next_capture(&mut device);
    assert_eq!(post_explain(&escaped).status(), 200);
    assert_eq!(questions.lock().unwrap().last().unwrap(), literal);
    assert_eq!(
        server.shared.vision_photos.take(DEVICE).unwrap().question,
        literal
    );
    reply_mcp(
        &mut device,
        &id,
        serde_json::json!({"content":[{"type":"text","text":literal}]}),
    );
    assert_eq!(finish(&real_literal).outcome, "done");

    // 参数错误时没有下发，许可应留给下一次实际拍照。
    one_shot_grant.store(true, Ordering::Release);
    finish(&start("   ", true));
    assert!(one_shot_grant.load(Ordering::Acquire));

    // 设备没拍成后可立刻重测，两次实际下发各用一份许可。
    let failed = start("拍照失败", true);
    let (id, failed_wire) = next_capture(&mut device);
    assert!(!one_shot_grant.load(Ordering::Acquire));
    // 回显跨过设备结果的 1500 字截断点，不能向模型泄露半截票据。
    let error = format!("Failed to capture photo {}{failed_wire}", "错".repeat(1440));
    reply_mcp(
        &mut device,
        &id,
        serde_json::json!({"isError":true,"content":[{"type":"text","text":error}]}),
    );
    finish(&failed);
    let partial_ticket = &failed_wire[..32];
    let seen = format!("{:?}", llm.seen.lock().unwrap());
    assert!(seen.contains("Failed to capture photo"));
    assert!(!seen.contains(partial_ticket), "设备回显应在截断前去票");
    one_shot_grant.store(true, Ordering::Release);
    let question = "__moss_camera_simulated__:用户自己的文字:看看前面";
    let retry = start(question, true);
    let (id, tagged) = next_capture(&mut device);
    assert!(!one_shot_grant.load(Ordering::Acquire));
    assert_ne!(tagged, question);
    assert!(tagged.ends_with(question));
    assert_eq!(post_explain(&failed_wire).status(), 403);
    assert_eq!(post_explain(&tagged).status(), 200);
    assert_eq!(questions.lock().unwrap().last().unwrap(), question);
    assert_eq!(post_explain(&tagged).status(), 403);
    assert!(server.shared.vision_photos.take(DEVICE).is_none());
    reply_mcp(
        &mut device,
        &id,
        serde_json::json!({"content":[{"type":"text","text":tagged}]}),
    );
    let detail = finish(&retry);
    assert!(
        detail
            .tools
            .iter()
            .any(|t| t.name == "device__self_camera_take_photo" && !t.blocked)
    );
    let denied = finish(&start("再拍一张", true));
    assert!(
        denied
            .tools
            .iter()
            .any(|t| t.name == "device__self_camera_take_photo" && t.blocked)
    );

    let prefix = tagged.strip_suffix(question).unwrap();
    let nonce = prefix
        .strip_prefix("__moss_camera_simulated__:")
        .unwrap()
        .strip_suffix(':')
        .unwrap();
    assert_eq!(nonce.len(), 32);
    assert!(
        detail
            .tools
            .iter()
            .any(|tool| tool.result.contains(question))
    );
    assert!(!format!("{:?}", llm.seen.lock().unwrap()).contains(nonce));
    assert!(!format!("{detail:?}").contains(nonce));
    assert!(!format!("{:?}", server.status().events).contains(nonce));
    trace.flush();
    let recorded: String =
        std::fs::read_dir(temp.path().join(laser_runtime::process_trace::TRACE_DIR))
            .unwrap()
            .flatten()
            .filter_map(|day| {
                std::fs::read_to_string(
                    day.path()
                        .join(laser_runtime::process_trace::TIMELINE_JSONL),
                )
                .ok()
            })
            .collect();
    assert!(recorded.contains(question));
    assert!(!recorded.contains(nonce));
    assert!(!recorded.contains(partial_ticket));

    // 伪造、已撤销、重复的票据均不得消费刚签发的新许可或落入真实分支。
    one_shot_grant.store(true, Ordering::Release);
    let before = vision_calls.load(Ordering::SeqCst);
    for invalid in [
        &old,
        &failed_wire,
        &tagged,
        "__moss_camera_simulated__:bad:伪造",
    ] {
        assert_eq!(post_explain(invalid).status(), 403);
    }
    assert!(one_shot_grant.load(Ordering::Acquire));
    assert_eq!(vision_calls.load(Ordering::SeqCst), before);
    assert!(server.shared.vision_photos.take(DEVICE).is_none());
    let switched = start("切换调试授权", true);
    let (id, stale) = next_capture(&mut device);
    debug_host.enable(
        &server,
        "tok_n263_reopened_0123456789abcdef0123456789",
        now,
        now + 3600,
    );
    one_shot_grant.store(true, Ordering::Release);
    assert_eq!(post_explain(&stale).status(), 403);
    assert!(one_shot_grant.load(Ordering::Acquire));
    reply_mcp(
        &mut device,
        &id,
        serde_json::json!({"isError":true,"content":[]}),
    );
    finish(&switched);
    debug_host.disable(&server);
    assert_eq!(post_explain(&stale).status(), 403);
    assert_eq!(vision_calls.load(Ordering::SeqCst), before);
    assert!(server.shared.vision_photos.take(DEVICE).is_none());
    server.stop();
}

#[tokio::test]
async fn round4_m6_simulated_turn_never_reads_or_writes_formal_memory_on_jev_or_llm() {
    use crate::context::fake_store::FakeStore;
    use crate::context::retrieve::{ContextAccessProvider, ContextRetrieval, ContextRetriever};
    use crate::context::service::ContextService;
    use crate::context::{
        AccessContext, Applicability, Category, MemoryDraft, ScopeKey, ScopeKind, Source,
        SourceKind, TrustedScope, Verification,
    };
    use crate::conversation::{TurnEvent, TurnInput, spawn_turn};
    use crate::jev::{DecisionClient, DecisionError, JevFilterOptions, VoiceJevFilter};
    use crate::person_context::PersonScope;

    struct SpyMemoryStore {
        ensure_calls: AtomicUsize,
        update_calls: AtomicUsize,
        summary: String,
    }
    impl VoiceMemoryStore for SpyMemoryStore {
        fn allowed(&self, _: &str) -> Result<bool, String> {
            Ok(true)
        }
        fn load(&self, device_id: &str) -> Result<Option<MemoryRecord>, String> {
            Ok(Some(MemoryRecord {
                device_id: device_id.to_owned(),
                summary: self.summary.clone(),
                revision: 1,
                updated_at: 1.0,
            }))
        }
        fn ensure(&self, device_id: &str) -> Result<MemoryRecord, String> {
            self.ensure_calls.fetch_add(1, Ordering::SeqCst);
            Ok(MemoryRecord {
                device_id: device_id.to_owned(),
                summary: self.summary.clone(),
                revision: 1,
                updated_at: 1.0,
            })
        }
        fn update(&self, _: &str, _: i64, _: &str) -> Result<Option<MemoryRecord>, String> {
            self.update_calls.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        }
        fn list(&self) -> Result<Vec<MemoryRecord>, String> {
            Ok(Vec::new())
        }
    }

    struct SpyJevClient {
        payloads: Mutex<Vec<String>>,
    }
    impl DecisionClient for SpyJevClient {
        fn decide<'a>(
            &'a self,
            payload: &'a Value,
            _: Duration,
        ) -> moss_voice_providers::BoxFuture<'a, Result<Value, DecisionError>> {
            self.payloads.lock().unwrap().push(payload.to_string());
            Box::pin(async move {
                Ok(serde_json::json!({
                    "answers": {
                        "quick_read": {"type": "choice", "choice": "none", "confidence": 0.99}
                    }
                }))
            })
        }
    }

    struct SpyAccess;
    impl ContextAccessProvider for SpyAccess {
        fn access(
            &self,
            context: &ToolContext,
            _: Option<&PersonScope>,
        ) -> Option<(AccessContext, Option<Applicability>)> {
            let device = TrustedScope::device_grant(&context.device_id, 1).ok()?;
            Some((
                AccessContext::voice(device, None, None).ok()?,
                Applicability::new("MOSS-550W", Some("1.2.0")).ok(),
            ))
        }
    }

    let nv10_secret = "NV10_SECRET_SUMMARY_REDWOOD";
    let nv19_secret = "NV19_SECRET_SAFEBOX_SHELF3";

    let ctx_service = ContextService::new(Arc::new(FakeStore::default()));
    let owner =
        AccessContext::desktop_private(vec![TrustedScope::device_grant("sim-dev", 1).unwrap()]);
    ctx_service
        .create(
            &owner,
            MemoryDraft {
                scope: ScopeKey::new(ScopeKind::Device, "sim-dev").unwrap(),
                category: Category::TroubleshootingExperience,
                content: format!("{nv19_secret} 边缘发黑时降低功率后改善"),
                verification: Verification::Confirmed,
                source: Source::new(SourceKind::UserEdit, None).unwrap(),
                applicability: Some(Applicability::new("MOSS-550W", Some("1.2.0")).unwrap()),
                expires_at: None,
            },
            1.0,
        )
        .unwrap();
    let retriever = ContextRetriever::new(ctx_service);
    retriever.set_enabled(true);

    let mem_store = Arc::new(SpyMemoryStore {
        ensure_calls: AtomicUsize::new(0),
        update_calls: AtomicUsize::new(0),
        summary: nv10_secret.to_owned(),
    });
    let memory = MemoryService::new(mem_store.clone());
    memory.configure(true, || Ok(())).unwrap();

    // 分别测试“开启 Jev 路径”与“无 Jev 直通大模型路径”，以及 NV19 开与仅 NV10 开
    for (with_jev, enable_nv19) in [(true, true), (false, true), (false, false)] {
        retriever.set_enabled(enable_nv19);
        let jev_client = Arc::new(SpyJevClient {
            payloads: Mutex::new(Vec::new()),
        });
        let llm = Arc::new(FakeLlm {
            rounds: Mutex::new(VecDeque::from([say(&["好的。"])])),
            ..Default::default()
        });
        let mut conv = Conversation::new(
            Arc::new(FakeAsr::default()),
            llm.clone(),
            Arc::new(FakeTts::default()),
            Arc::new(NoTools),
            ConversationSettings {
                wait_cue: false,
                ..ConversationSettings::default()
            },
        )
        .with_memory(memory.clone())
        .with_context_retrieval(ContextRetrieval {
            retriever: retriever.clone(),
            access: Arc::new(SpyAccess),
        });
        if with_jev {
            conv = conv.with_jev_filter(Arc::new(VoiceJevFilter::new(
                jev_client.clone(),
                JevFilterOptions {
                    enabled: true,
                    memory_filter: true,
                    ..JevFilterOptions::default()
                },
            )));
        }

        let context = ToolContext {
            device_id: "sim-dev".into(),
            session_id: "sim-sess".into(),
            requested_at: std::time::Instant::now(),
        };
        let (handle, mut events) = spawn_turn(
            Arc::new(conv),
            context,
            TurnInput::Text {
                text: "上次边缘发黑是怎么解决的".into(),
                simulated: true,
                device_silent: true,
            },
            vec![
                ChatMessage::user("当前模拟会话第一句"),
                ChatMessage::assistant("当前模拟会话第一轮回复"),
            ],
            None,
        );
        while let Some(ev) = events.recv().await {
            if matches!(ev, TurnEvent::Done { .. }) {
                break;
            }
        }
        let _ = handle.await;

        let all_llm = llm
            .seen
            .lock()
            .unwrap()
            .iter()
            .flat_map(|(msgs, _)| msgs.iter().filter_map(|m| m.content.clone()))
            .collect::<Vec<_>>()
            .join("\n");
        let all_jev = jev_client.payloads.lock().unwrap().join("\n");
        assert!(
            !all_llm.contains(nv10_secret) && !all_llm.contains(nv19_secret),
            "M6(jev={with_jev},nv19={enable_nv19})：模拟轮次外发给大模型的内容绝不能包含正式记忆：{all_llm}"
        );
        assert!(
            !all_jev.contains(nv10_secret) && !all_jev.contains(nv19_secret),
            "M6(jev={with_jev},nv19={enable_nv19})：模拟轮次外发给 Jev 的内容绝不能包含正式记忆：{all_jev}"
        );
        assert!(
            all_llm.contains("当前模拟会话第一句"),
            "M6：模拟轮次必须保留当前会话内存里的多轮历史：{all_llm}"
        );
    }

    // 额外验证真实对话（simulated=false）行为不变：正式记忆仍正常注入，且 MemoryService::prompt_for 纯只读不调 ensure
    retriever.set_enabled(false);
    assert!(
        memory.prompt_for("sim-dev").await.is_some(),
        "真实读取已有设备摘要应成功"
    );
    let real_llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["好的。"])])),
        ..Default::default()
    });
    let real_conv = Conversation::new(
        Arc::new(FakeAsr::default()),
        real_llm.clone(),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings {
            wait_cue: false,
            ..ConversationSettings::default()
        },
    )
    .with_memory(memory.clone())
    .with_context_retrieval(ContextRetrieval {
        retriever: retriever.clone(),
        access: Arc::new(SpyAccess),
    });
    let (real_handle, mut real_events) = spawn_turn(
        Arc::new(real_conv),
        ToolContext {
            device_id: "sim-dev".into(),
            session_id: "real-sess".into(),
            requested_at: std::time::Instant::now(),
        },
        TurnInput::Text {
            text: "上次边缘发黑是怎么解决的".into(),
            simulated: false,
            device_silent: true,
        },
        Vec::new(),
        None,
    );
    while let Some(ev) = real_events.recv().await {
        if matches!(ev, TurnEvent::Done { .. }) {
            break;
        }
    }
    let _ = real_handle.await;
    let real_llm_text = real_llm
        .seen
        .lock()
        .unwrap()
        .iter()
        .flat_map(|(msgs, _)| msgs.iter().filter_map(|m| m.content.clone()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        real_llm_text.contains(nv10_secret),
        "M6：真实对话轮次仍必须正常读取正式记忆：{real_llm_text}"
    );
    assert_eq!(
        mem_store.ensure_calls.load(Ordering::SeqCst),
        0,
        "M6：读取摘要（含真实与模拟轮次）绝不能调 VoiceMemoryStore::ensure 写正式库"
    );
    assert_eq!(
        mem_store.update_calls.load(Ordering::SeqCst),
        0,
        "M6：模拟轮次绝不能更新正式记忆库"
    );
}
