//! 上下文与人设：NV19 记忆检索注入、口头切换人设、人设风格与识别纠错端到端。
use super::*;

/// NV19-04: the optional retrieval hook injects labelled memory for real questions only;
/// small talk still reaches the model without a search, stop words never reach either.
#[tokio::test]
async fn nv19_context_retrieval_hook_injects_memory_only_for_questions() {
    use crate::context::fake_store::FakeStore;
    use crate::context::retrieve::{ContextAccessProvider, ContextRetrieval, ContextRetriever};
    use crate::context::service::ContextService;
    use crate::context::{
        AccessContext, Applicability, Category, MemoryDraft, ScopeKey, ScopeKind, Source,
        SourceKind, TrustedScope, Verification,
    };
    use crate::conversation::{TurnEvent, TurnInput, spawn_turn};
    use crate::person_context::PersonScope;

    struct Access;
    impl ContextAccessProvider for Access {
        fn access(
            &self,
            context: &ToolContext,
            _person: Option<&PersonScope>,
        ) -> Option<(AccessContext, Option<Applicability>)> {
            let device = TrustedScope::device_grant(&context.device_id, 1).ok()?;
            Some((
                AccessContext::voice(device, None, None).ok()?,
                Applicability::new("MOSS-550W", Some("1.2.0")).ok(),
            ))
        }
    }
    let service = ContextService::new(Arc::new(FakeStore::default()));
    let owner =
        AccessContext::desktop_private(vec![TrustedScope::device_grant("fake-device", 1).unwrap()]);
    service
        .create(
            &owner,
            MemoryDraft {
                scope: ScopeKey::new(ScopeKind::Device, "fake-device").unwrap(),
                category: Category::TroubleshootingExperience,
                content: "边缘发黑时降低功率后改善".into(),
                verification: Verification::Confirmed,
                source: Source::new(SourceKind::UserEdit, None).unwrap(),
                applicability: Some(Applicability::new("MOSS-550W", Some("1.2.0")).unwrap()),
                expires_at: None,
            },
            1.0,
        )
        .unwrap();
    let retriever = ContextRetriever::new(service);
    retriever.set_enabled(true);

    for (text, expect_llm, expect_memory) in [
        ("上次边缘发黑是怎么解决的", true, true),
        ("你好", true, false),
        ("急停", false, false),
    ] {
        let llm = Arc::new(FakeLlm::default());
        let asr = Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok(text.into())])),
            ..Default::default()
        });
        let conversation = Conversation::new(
            asr,
            llm.clone(),
            Arc::new(FakeTts::default()),
            Arc::new(FastTools::default()),
            ConversationSettings::default(),
        )
        .with_context_retrieval(ContextRetrieval {
            retriever: retriever.clone(),
            access: Arc::new(Access),
        });
        let context = ToolContext {
            device_id: "fake-device".into(),
            session_id: "fake-session".into(),
        };
        let (handle, mut events) = spawn_turn(
            Arc::new(conversation),
            context,
            TurnInput::Utterance {
                pcm: vec![0; 960],
                sample_rate: UP,
                stream: None,
            },
            vec![],
            None,
        );
        while let Some(event) = events.recv().await {
            let _: TurnEvent = event;
        }
        handle.await.unwrap();
        let seen = llm.seen.lock().unwrap();
        assert_eq!(!seen.is_empty(), expect_llm, "{text}");
        let injected = seen
            .iter()
            .flat_map(|(messages, _)| messages.iter())
            .any(|m| {
                m.role == Role::System
                    && m.content
                        .as_deref()
                        .is_some_and(|c| c.contains("长期记忆检索结果") && c.contains("降低功率"))
            });
        assert_eq!(injected, expect_memory, "{text}");
    }
    assert_eq!(retriever.searches(), 1, "只有真正的问题会查库");
}

/// n57: once structured retrieval is on, the old NV10 per-device summary is not injected.
#[tokio::test]
async fn nv19_retrieval_on_replaces_the_nv10_device_summary() {
    use crate::context::fake_store::FakeStore;
    use crate::context::retrieve::{ContextAccessProvider, ContextRetrieval, ContextRetriever};
    use crate::context::service::ContextService;
    use crate::context::{AccessContext, Applicability, TrustedScope};
    use crate::conversation::{TurnEvent, TurnInput, spawn_turn};
    use crate::memory::{MemoryRecord, MemoryService, VoiceMemoryStore};
    use crate::person_context::PersonScope;

    struct Summary;
    impl VoiceMemoryStore for Summary {
        fn allowed(&self, _: &str) -> Result<bool, String> {
            Ok(true)
        }
        fn load(&self, id: &str) -> Result<Option<MemoryRecord>, String> {
            Ok(Some(MemoryRecord {
                device_id: id.into(),
                summary: "旧设备摘要：喜欢绿茶".into(),
                revision: 0,
                updated_at: 0.0,
            }))
        }
        fn ensure(&self, id: &str) -> Result<MemoryRecord, String> {
            Ok(self.load(id)?.unwrap())
        }
        fn update(&self, _: &str, _: i64, _: &str) -> Result<Option<MemoryRecord>, String> {
            Ok(None)
        }
        fn list(&self) -> Result<Vec<MemoryRecord>, String> {
            Ok(vec![])
        }
    }
    struct Access;
    impl ContextAccessProvider for Access {
        fn access(
            &self,
            context: &ToolContext,
            _person: Option<&PersonScope>,
        ) -> Option<(AccessContext, Option<Applicability>)> {
            Some((
                AccessContext::voice(
                    TrustedScope::device_grant(&context.device_id, 1).ok()?,
                    None,
                    None,
                )
                .ok()?,
                None,
            ))
        }
    }
    let memory = MemoryService::new(Arc::new(Summary));
    memory.configure(true, || Ok(())).unwrap();
    let retriever = ContextRetriever::new(ContextService::new(Arc::new(FakeStore::default())));
    for (retrieval_on, expect_summary) in [(false, true), (true, false)] {
        retriever.set_enabled(retrieval_on);
        let llm = Arc::new(FakeLlm::default());
        let asr = Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("我喜欢喝什么茶".into())])),
            ..Default::default()
        });
        let conversation = Conversation::new(
            asr,
            llm.clone(),
            Arc::new(FakeTts::default()),
            Arc::new(FastTools::default()),
            ConversationSettings::default(),
        )
        .with_memory(memory.clone())
        .with_context_retrieval(ContextRetrieval {
            retriever: retriever.clone(),
            access: Arc::new(Access),
        });
        let context = ToolContext {
            device_id: "fake-device".into(),
            session_id: "fake-session".into(),
        };
        let (handle, mut events) = spawn_turn(
            Arc::new(conversation),
            context,
            TurnInput::Utterance {
                pcm: vec![0; 960],
                sample_rate: UP,
                stream: None,
            },
            vec![],
            None,
        );
        while let Some(event) = events.recv().await {
            let _: TurnEvent = event;
        }
        handle.await.unwrap();
        let seen = llm.seen.lock().unwrap();
        let injected = seen
            .iter()
            .flat_map(|(messages, _)| messages.iter())
            .any(|m| {
                m.content
                    .as_deref()
                    .is_some_and(|c| c.contains("旧设备摘要"))
            });
        assert_eq!(injected, expect_summary, "检索开关 {retrieval_on}");
    }
}

/// n59：对小智说“换成 XX”时模型调用 `voice_persona_tool`，切换话术直接朗读，下一轮起系统提示换成新角色，
/// 安全铁律仍在末尾。
#[tokio::test]
async fn n59_spoken_persona_switch_changes_the_next_turn_prompt_and_keeps_safety_rules() {
    use crate::conversation::{IMMUTABLE_SAFETY_RULES, TurnEvent, TurnInput, spawn_turn};
    use crate::persona::{PERSONA_TOOL, PersonaConfig, PersonaSwitch, PersonaTools};

    let persona = Arc::new(PersonaSwitch::new(PersonaConfig::default(), None));
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            Round::Reply {
                deltas: Vec::new(),
                calls: vec![ToolCall::new(
                    "call-persona",
                    PERSONA_TOOL,
                    r#"{"action":"switch","name":"冷面幽默"}"#,
                )],
                delay_ms: 0,
            },
            say(&["收到。"]),
        ])),
        ..FakeLlm::default()
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("换成冷面幽默".into()),
            Ok("现在几点".into()),
        ])),
        ..Default::default()
    });
    let tools: Arc<dyn ToolExecutor> = Arc::new(PersonaTools {
        original: Arc::new(FastTools::default()),
        persona: persona.clone(),
        permitted: None,
    });
    let conversation = Arc::new(
        Conversation::new(
            asr,
            llm.clone(),
            Arc::new(FakeTts::default()),
            tools,
            ConversationSettings {
                read_only_shortcuts: false,
                ..ConversationSettings::default()
            },
        )
        .with_persona(persona.clone()),
    );
    let context = ToolContext {
        device_id: "fake-device".into(),
        session_id: "fake-session".into(),
    };
    let mut spoken = Vec::new();
    for _ in 0..2 {
        let (handle, mut events) = spawn_turn(
            conversation.clone(),
            context.clone(),
            TurnInput::Utterance {
                pcm: vec![0; 960],
                sample_rate: UP,
                stream: None,
            },
            vec![],
            None,
        );
        while let Some(event) = events.recv().await {
            if let TurnEvent::Speech { text, .. } = event {
                spoken.push(text);
            }
        }
        handle.await.unwrap();
    }
    assert_eq!(
        spoken,
        vec![
            "好的，已切换为MOSS 冷面幽默。".to_owned(),
            "收到。".to_owned()
        ]
    );
    let seen = llm.seen.lock().unwrap();
    assert_eq!(
        seen.len(),
        2,
        "the switch reply is spoken without asking the model again"
    );
    let first = seen[0].0[0].content.clone().unwrap();
    let second = seen[1].0[0].content.clone().unwrap();
    assert!(!first.contains("冷面幽默风格"));
    assert!(
        second.contains("冷面幽默风格"),
        "next turn uses the new role"
    );
    let base = second.split("\n当前本机时间").next().unwrap();
    assert!(
        base.ends_with(IMMUTABLE_SAFETY_RULES),
        "safety rules stay last in the role prompt"
    );
}

#[test]
fn persona_style_clock_anti_parrot_asr_corrections_and_debug_traces_work_end_to_end() {
    use crate::conversation::{IMMUTABLE_SAFETY_RULES, compose_persona_system_prompt};

    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("帮我切 3 毫米段木".into()),
            Ok("再看一下一宿状态".into()),
        ])),
        heard: Mutex::default(),
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            say(&["已按椴木准备。"]),
            say(&["翼宿正常。"]),
        ])),
        repeat: None,
        seen: Mutex::default(),
    });
    let tts = Arc::new(FakeTts::default());
    let prompt = compose_persona_system_prompt("moss_station", "工坊常用 5W 蓝光模组");
    assert!(prompt.contains("领航员空间站"));
    assert!(prompt.contains("工坊常用 5W 蓝光模组"));
    assert!(
        prompt.ends_with(IMMUTABLE_SAFETY_RULES),
        "底层安全铁律必须锁死在系统提示末尾"
    );

    let conversation = Conversation::new(
        asr,
        llm.clone(),
        tts,
        Arc::new(FakeTools::default()),
        ConversationSettings {
            system_prompt: prompt,
            include_local_clock: true,
            asr_corrections: vec![
                ("段木".into(), "椴木".into()),
                ("一宿".into(), "翼宿".into()),
            ],
            read_only_shortcuts: false,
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
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    assert!(!server.status().debug_enabled);
    server.set_debug_enabled(true);

    let mut device = chat_device(&server, &registry, 1);
    // 第 1 轮：同音纠偏生效、系统提示含本机时间、首轮不加“后续轮次禁重复称呼”
    speak_manual(&mut device, 1, 600);
    let first_items = collect_items(&mut device);
    assert!(texts(&first_items).contains(&"听:帮我切 3 毫米椴木".to_owned()));

    // 第 2 轮：自动附带同一会话防复读机称呼约束
    speak_manual(&mut device, 1, 600);
    let second_items = collect_items(&mut device);
    assert!(texts(&second_items).contains(&"听:再看一下翼宿状态".to_owned()));

    let seen = llm.seen.lock().unwrap();
    let sys1 = seen[0].0[0].content.as_deref().unwrap();
    let sys2 = seen[1].0[0].content.as_deref().unwrap();
    assert!(sys1.contains("当前本机时间：") && !sys1.contains("对话连贯约束："));
    assert!(sys2.contains("当前本机时间：") && sys2.contains("对话连贯约束："));
    assert_eq!(
        seen[0].0.last().unwrap().content.as_deref(),
        Some("帮我切 3 毫米椴木")
    );
    assert_eq!(
        seen[1].0.last().unwrap().content.as_deref(),
        Some("再看一下翼宿状态")
    );

    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while server.status().debug_traces.len() < 2 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let traces = server.status().debug_traces;
    assert_eq!(traces.len(), 2);
    assert_eq!(traces[1].raw_asr, "帮我切 3 毫米段木");
    assert_eq!(traces[1].corrected_asr, "帮我切 3 毫米椴木");
    assert_eq!(traces[0].raw_asr, "再看一下一宿状态");
    assert_eq!(traces[0].corrected_asr, "再看一下翼宿状态");

    server.set_debug_enabled(false);
    assert!(server.status().debug_traces.is_empty());
}

/// r77 / n144：计时提醒到点时如果设备正在对话中，不打断当前轮次，等当前轮次播完后再播“提醒：<内容>”。
#[test]
fn r77_timer_reminder_waits_for_active_turn_without_interrupting_and_speaks_after() {
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([Round::Reply {
            deltas: vec!["正在回答你原来的问题。"],
            calls: Vec::new(),
            delay_ms: 120,
        }])),
        ..FakeLlm::default()
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("今天天气怎么样".into())])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(FakeTts::default()),
        Arc::new(FastTools::default()),
        ConversationSettings {
            read_only_shortcuts: false,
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
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let mut device = chat_device(&server, &registry, 1);

    // 发起正常对话轮次（大模型思考约 120ms），在其尚未结束时投递一条到点提醒
    speak_manual(&mut device, 1, 300);
    assert_eq!(read_json(&mut device)["text"], "今天天气怎么样");
    server
        .device_request(
            DEVICE,
            crate::DeviceRequest::TimerReminder {
                id: "t-busy".into(),
                speech: "提醒：关掉气泵".into(),
            },
        )
        .unwrap();

    // 第一轮必须完整播完，不被提醒打断
    let first = collect_items(&mut device);
    assert_eq!(
        texts(&first),
        vec!["tts:start", "句:正在回答你原来的问题。", "tts:stop"]
    );
    // 紧接着才播报排队等待的计时提醒
    let reminder = collect_items(&mut device);
    assert_eq!(
        texts(&reminder),
        vec!["tts:start", "句:提醒：关掉气泵", "tts:stop"]
    );
}

/// n150 回归：
/// 1. 自动聆听模式（mode=auto）且用户安静时，到点计时提醒必须立刻播报，不被 `listening_occupied` 永久卡住；
/// 2. 计时提醒播报期间收到紧随上轮结束的固件 `listen start`，不得打断提醒，播完再恢复聆听；
/// 3. 计时提醒在开口发首帧前被打断或合成失败，保留在队首且不记“正在播报”，冷却后重试成功；
///    连续达到上限（3 次）失败时出队并写警告事件；
/// 4. WebSocket 会话优雅关闭前若仍有未播计时提醒，先下发屏幕 `Alert` 再断开并记事件。
#[test]
fn n150_timer_auto_listening_trailing_listen_start_retry_and_ws_close_alert() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // --- 场景 1 & 2：自动聆听下安静可播 + 紧随的 listen start 不打断提醒 ---
    let llm1 = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["当前状态正常。"])])),
        ..FakeLlm::default()
    });
    let asr1 = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("今天天气怎么样".into())])),
        ..Default::default()
    });
    let conv1 = Conversation::new(
        asr1,
        llm1,
        Arc::new(FakeTts::default()),
        Arc::new(FastTools::default()),
        ConversationSettings {
            read_only_shortcuts: false,
            ..ConversationSettings::default()
        },
    );
    let registry1 = Arc::new(FakeRegistry::default());
    let server1 = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conv1)),
            ..ServerConfig::default()
        },
        registry1.clone(),
    )
    .unwrap();
    let mut dev1 = chat_device(&server1, &registry1, 1);

    // 进入自动聆听模式且保持安静（未发上行语音）
    send_json(
        &mut dev1,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    wait_until("进入自动聆听态", || {
        server1
            .active_device_sessions()
            .iter()
            .any(|s| s.state == "listening")
    });
    server1
        .device_request(
            DEVICE,
            crate::DeviceRequest::TimerReminder {
                id: "t-auto-quiet".into(),
                speech: "提醒：检查水冷".into(),
            },
        )
        .unwrap();
    let auto_items = collect_items(&mut dev1);
    assert_eq!(
        texts(&auto_items),
        vec!["tts:start", "句:提醒：检查水冷", "tts:stop"],
        "自动聆听安静期到点计时提醒应立即播报"
    );

    // 紧接着测试：正常对话播报期间到点 -> 提醒开始 tts:start 后收到固件补发 listen start，不能打断提醒
    speak_manual(&mut dev1, 1, 300);
    assert_eq!(read_json(&mut dev1)["text"], "今天天气怎么样");
    server1
        .device_request(
            DEVICE,
            crate::DeviceRequest::TimerReminder {
                id: "t-trailing-listen".into(),
                speech: "提醒：清理排风".into(),
            },
        )
        .unwrap();
    let first = collect_items(&mut dev1);
    assert_eq!(
        texts(&first),
        vec!["tts:start", "句:当前状态正常。", "tts:stop"]
    );
    // 等提醒开始播报（tts:start）瞬间补发固件 listen start（模拟固件收到上轮 tts:stop 后紧跟发来的消息）
    let mut reminder_events = Vec::new();
    let mut sent_trailing_listen = false;
    loop {
        match dev1.read().unwrap() {
            Message::Text(t) => {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "tts" {
                    let st = v["state"].as_str().unwrap_or("");
                    match st {
                        "start" => {
                            reminder_events.push("tts:start".to_owned());
                            if !sent_trailing_listen {
                                sent_trailing_listen = true;
                                send_json(
                                    &mut dev1,
                                    r#"{"type":"listen","state":"start","mode":"auto"}"#,
                                );
                            }
                        }
                        "sentence_start" => {
                            reminder_events
                                .push(format!("句:{}", v["text"].as_str().unwrap_or("")));
                        }
                        "stop" => {
                            reminder_events.push("tts:stop".to_owned());
                            break;
                        }
                        _ => {}
                    }
                }
            }
            Message::Binary(_) => {}
            other => panic!("意外消息：{other:?}"),
        }
    }
    assert_eq!(
        reminder_events,
        vec!["tts:start", "句:提醒：清理排风", "tts:stop"],
        "计时提醒播报期间收到紧随的 listen start 不得打断提醒"
    );
    wait_until(
        "提醒播完后自动进入补发请求的 listening 态",
        || {
            server1
                .active_device_sessions()
                .iter()
                .any(|s| s.state == "listening")
        },
    );
    drop(dev1);
    server1.stop();

    // --- 场景 3：开口发首帧前失败/打断时保留队首重试，超 3 次放弃并记警告 ---
    struct ScriptedTimerTts {
        fail_until: AtomicUsize,
        calls: AtomicUsize,
    }
    impl Tts for ScriptedTimerTts {
        fn synthesize<'a>(&'a self, _text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
            Box::pin(async move {
                let n = self.calls.fetch_add(1, Ordering::AcqRel) + 1;
                if n <= self.fail_until.load(Ordering::Acquire) {
                    return Err(ProviderError::new("合成临时失败"));
                }
                Ok(Pcm {
                    samples: tone(24_000, 440.0, 160, 6000.0),
                    sample_rate: 24_000,
                })
            })
        }
    }
    let tts3 = Arc::new(ScriptedTimerTts {
        fail_until: AtomicUsize::new(1),
        calls: AtomicUsize::new(0),
    });
    let conv3 = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(FakeLlm::default()),
        tts3.clone(),
        Arc::new(NoTools),
        ConversationSettings::default(),
    );
    let registry3 = Arc::new(FakeRegistry::default());
    let server3 = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conv3)),
            ..ServerConfig::default()
        },
        registry3.clone(),
    )
    .unwrap();
    let mut dev3 = chat_device(&server3, &registry3, 1);

    // 第 1 次合成失败（未发首帧）-> 不出队、不记“正在播报”，500ms 退避后第 2 次重试成功
    server3
        .device_request(
            DEVICE,
            crate::DeviceRequest::TimerReminder {
                id: "t-retry-ok".into(),
                speech: "提醒：重试播报".into(),
            },
        )
        .unwrap();
    let retried = collect_items(&mut dev3);
    assert_eq!(
        texts(&retried),
        vec!["tts:start", "句:提醒：重试播报", "tts:stop"]
    );
    assert!(
        retried.iter().any(|it| matches!(it, Item::Frame)),
        "重试成功后应实际发出音频帧"
    );
    assert_eq!(tts3.calls.load(Ordering::Acquire), 2);
    let spoken_count = server3
        .status()
        .events
        .iter()
        .filter(|e| e.text.contains("正在播报：提醒：重试播报"))
        .count();
    assert_eq!(spoken_count, 1, "真正开口后只应记 1 次“正在播报”");

    // 连续 3 次未开口即失败 -> 放弃并写入警告事件
    tts3.fail_until.store(usize::MAX, Ordering::Release);
    server3
        .device_request(
            DEVICE,
            crate::DeviceRequest::TimerReminder {
                id: "t-retry-drop".into(),
                speech: "提醒：彻底失败".into(),
            },
        )
        .unwrap();
    wait_until("连续 3 次失败后出队并记警告事件", || {
        server3.status().events.iter().any(|e| {
            e.text.contains("连续 3 次被打断或合成失败，未播报")
                && e.text.contains("提醒：彻底失败")
        })
    });
    assert!(
        !server3
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("正在播报：提醒：彻底失败")),
        "未发首帧的失败提醒绝不能误记“正在播报”"
    );
    drop(dev3);
    server3.stop();

    // --- 场景 4：WebSocket 退出关闭前仍有未播计时提醒 -> 先发屏幕 Alert 再断开并记事件 ---
    let conv4 = Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("再见".into())])),
            ..Default::default()
        }),
        Arc::new(FakeLlm::default()),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings::default(),
    );
    let registry4 = Arc::new(FakeRegistry::default());
    let server4 = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conv4)),
            ..ServerConfig::default()
        },
        registry4.clone(),
    )
    .unwrap();
    let mut dev4 = chat_device(&server4, &registry4, 1);
    speak_manual(&mut dev4, 1, 300);
    assert_eq!(read_json(&mut dev4)["text"], "再见");
    // 等退出轮进入 tts:start 后投递计时提醒（此时正在播报再见，不会打断退出）
    loop {
        let v = read_json(&mut dev4);
        if v["type"] == "tts" && v["state"] == "start" {
            break;
        }
    }
    server4
        .device_request(
            DEVICE,
            crate::DeviceRequest::TimerReminder {
                id: "t-ws-close".into(),
                speech: "提醒：带走钥匙".into(),
            },
        )
        .unwrap();

    let mut saw_tts_stop = false;
    let mut alert_msg: Option<Value> = None;
    loop {
        match dev4.read() {
            Ok(Message::Text(t)) => {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "tts" && v["state"] == "stop" {
                    saw_tts_stop = true;
                } else if v["type"] == "alert" {
                    assert!(saw_tts_stop, "Alert 应在退出再见 tts:stop 之后下发");
                    alert_msg = Some(v);
                }
            }
            Ok(Message::Binary(_)) => {}
            Ok(Message::Close(_)) | Err(_) => break,
            _ => {}
        }
    }
    let alert = alert_msg.expect("WebSocket 断开前必须先下发屏幕 Alert");
    assert_eq!(alert["status"], "计时提醒");
    assert_eq!(alert["message"], "提醒：带走钥匙");
    wait_until("写入连接关闭前已在屏幕提示事件", || {
        server4.status().events.iter().any(|e| {
            e.text.contains("连接即将关闭，已在屏幕提示") && e.text.contains("提醒：带走钥匙")
        })
    });
    server4.stop();
}

/// n150 回归：内置语音服务停机时，把仍未到期的计时提醒逐条写入来源小智的警告事件并清空计时器表。
#[test]
fn n150_voice_server_shutdown_logs_unfired_timers() {
    use crate::state::{DiagSource, DiagnosticsLog, EventLevel};
    use crate::timer::TimerStore;

    let diagnostics = DiagnosticsLog::new();
    let timers = Arc::new(TimerStore::new());
    timers.set("dev-a", 120, Some("关掉气泵")).unwrap();
    timers.set("dev-b", 300, None).unwrap();
    assert_eq!(timers.active_count(), 2);

    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Echo,
            diagnostics: diagnostics.clone(),
            timers: timers.clone(),
            ..ServerConfig::default()
        },
        Arc::new(FakeRegistry::default()),
    )
    .unwrap();
    server.stop();

    assert_eq!(timers.active_count(), 0, "停机后未到期计时器应已清空");
    let events = diagnostics.events();
    let lost_events: Vec<_> = events
        .iter()
        .filter(|e| {
            e.source == DiagSource::Xiaozhi
                && e.level == EventLevel::Warn
                && e.text.contains("内置语音服务已停止，未到期计时提醒已丢失")
        })
        .collect();
    assert_eq!(
        lost_events.len(),
        2,
        "每条未到期提醒停机时都应逐条写入来源小智的警告事件，实际：{events:?}"
    );
    assert!(lost_events.iter().any(|e| e.text.contains("关掉气泵")));
    assert!(lost_events.iter().any(|e| e.text.contains("计时时间到了")));
}
