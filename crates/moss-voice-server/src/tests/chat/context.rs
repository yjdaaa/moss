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
    let base = second.split("\n对话连贯约束：").next().unwrap();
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
    assert_eq!(sys1, sys2, "n175：同一会话第 1 条 system 必须逐字不变");
    assert!(
        sys1.contains("对话连贯约束：")
            && sys1.contains("被打断约定：")
            && !sys1.contains("当前本机时间：")
    );
    let dyn1 = seen[0].0[seen[0].0.len() - 2].content.as_deref().unwrap();
    let dyn2 = seen[1].0[seen[1].0.len() - 2].content.as_deref().unwrap();
    assert_eq!(seen[0].0[seen[0].0.len() - 2].role, Role::System);
    assert_eq!(seen[1].0[seen[1].0.len() - 2].role, Role::System);
    assert!(dyn1.contains("当前本机时间：") && dyn2.contains("当前本机时间："));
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

/// n175：同一会话连续多轮（跨分钟、首轮→次轮→三轮、出现【被打断，没说出口的：…】标记）发给大模型的第 1 条 `system`
/// 与 `tools` JSON 列表逐字相同；动态时间/记忆块排在聊天历史之后、本轮用户话之前，且绝不写入对话历史；
/// 同时验证 `LlmUsage` 流向 `debug_traces` 与 `timings`（含命中数与未知 `None`）。
#[test]
fn n175_session_prefix_and_tools_stay_identical_across_minutes_turns_and_interrupted_history() {
    use crate::conversation::{INTERRUPTED_GUIDE, LASER_TOOL_GUIDE, ONGOING_DIALOGUE_GUIDE};
    use crate::memory::{MemoryRecord, MemoryService, VoiceMemoryStore};
    use moss_voice_providers::LlmUsage;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct LaserAndReadTools;
    impl ToolExecutor for LaserAndReadTools {
        fn tools(&self) -> Vec<ToolSpec> {
            vec![
                ToolSpec {
                    name: "laser_workflow_tool".into(),
                    description: "激光雕刻预览与发送".into(),
                    parameters: serde_json::json!({"type": "object"}),
                },
                ToolSpec {
                    name: "check_laser_connection_tool".into(),
                    description: "检查连接".into(),
                    parameters: serde_json::json!({"type": "object"}),
                },
            ]
        }
        fn call<'a>(
            &'a self,
            _: &'a ToolContext,
            _: &'a str,
            _: &'a str,
        ) -> BoxFuture<'a, ToolOutcome> {
            Box::pin(async { ToolOutcome::Reply("ok".into()) })
        }
    }

    struct DynamicDeviceMemory(AtomicUsize);
    impl VoiceMemoryStore for DynamicDeviceMemory {
        fn allowed(&self, _: &str) -> Result<bool, String> {
            Ok(true)
        }
        fn load(&self, id: &str) -> Result<Option<MemoryRecord>, String> {
            let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(Some(MemoryRecord {
                device_id: id.into(),
                summary: format!("设备记忆第{n}版：常用 3mm 椴木"),
                revision: n as i64,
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

    struct RecordingUsageLlm {
        script: Mutex<VecDeque<(&'static str, Option<LlmUsage>)>>,
        requests: Mutex<Vec<(Vec<ChatMessage>, Vec<Value>)>>,
    }
    impl Llm for RecordingUsageLlm {
        fn chat<'a>(
            &'a self,
            messages: &'a [ChatMessage],
            tools: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            let serialized_tools: Vec<Value> = tools.iter().map(ToolSpec::to_openai).collect();
            self.requests
                .lock()
                .unwrap()
                .push((messages.to_vec(), serialized_tools));
            let (text, usage) = self
                .script
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(("好的。", None));
            Box::pin(async move {
                let _ = deltas.send(text.to_owned());
                Ok(LlmReply {
                    text: text.to_owned(),
                    tool_calls: Vec::new(),
                    usage,
                })
            })
        }
    }

    struct LongFirstSentenceTts;
    impl Tts for LongFirstSentenceTts {
        fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
            let ms = if text.contains("第一句") {
                1200
            } else {
                240
            };
            Box::pin(async move {
                Ok(Pcm {
                    samples: tone(16_000, 300.0, ms, 6000.0),
                    sample_rate: 16_000,
                })
            })
        }
    }

    let clocks = [
        "当前本机时间：2026-11-30（星期一）14:01。",
        "当前本机时间：2026-11-30（星期一）14:02。",
        "当前本机时间：2026-11-30（星期一）14:03。",
    ];
    let clock_idx = Arc::new(AtomicUsize::new(0));
    let clock_idx_hook = clock_idx.clone();

    let memory = MemoryService::new(Arc::new(DynamicDeviceMemory(AtomicUsize::new(0))));
    memory.configure(true, || Ok(())).unwrap();

    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("讲个椴木故事".into()),
            Ok("刚才说到哪了".into()),
            Ok("那记下了".into()),
        ])),
        heard: Mutex::default(),
    });
    let llm = Arc::new(RecordingUsageLlm {
        script: Mutex::new(VecDeque::from([
            (
                "第一句椴木纹理很细腻。未播出的第二句功率用八十。",
                Some(LlmUsage {
                    prompt_tokens: 1200,
                    cached_prompt_tokens: Some(0),
                }),
            ),
            (
                "刚才说到功率用八十。",
                Some(LlmUsage {
                    prompt_tokens: 1450,
                    cached_prompt_tokens: Some(1234),
                }),
            ),
            (
                "好嘞。",
                Some(LlmUsage {
                    prompt_tokens: 1520,
                    cached_prompt_tokens: None,
                }),
            ),
        ])),
        requests: Mutex::default(),
    });

    let conversation = Conversation::new(
        asr,
        llm.clone(),
        Arc::new(LongFirstSentenceTts),
        Arc::new(LaserAndReadTools),
        ConversationSettings {
            system_prompt: "你是工坊助手 MOSS。".into(),
            include_local_clock: true,
            read_only_shortcuts: false,
            ..ConversationSettings::default()
        },
    )
    .with_memory(memory)
    .with_clock(Arc::new(move || {
        let i = clock_idx_hook.fetch_add(1, Ordering::SeqCst);
        clocks[i.min(clocks.len() - 1)].to_owned()
    }));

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
    server.set_debug_enabled(true);

    let mut device = chat_device(&server, &registry, 1);

    // 第 1 轮（14:01，会话首轮无历史）：首帧音频到达后立即发送 abort，使历史产生【被打断，没说出口的：…】标记
    speak_manual(&mut device, 1, 600);
    loop {
        match device.read().unwrap() {
            Message::Binary(_) => break,
            Message::Text(_) => {}
            other => panic!("unexpected ws message: {other:?}"),
        }
    }
    send_json(
        &mut device,
        r#"{"type":"abort","reason":"wake_word_detected"}"#,
    );
    loop {
        match device.read().unwrap() {
            Message::Text(t) => {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "tts" && v["state"] == "stop" {
                    break;
                }
            }
            Message::Binary(_) => {}
            other => panic!("unexpected ws message: {other:?}"),
        }
    }

    // 第 2 轮（14:02，跨分钟 + 首轮→后续轮次 + 历史含打断标记）
    speak_manual(&mut device, 1, 600);
    let items2 = texts(&collect_items(&mut device));
    assert!(
        items2.contains(&"句:刚才说到功率用八十。".to_owned()),
        "{items2:?}"
    );

    // 第 3 轮（14:03，再次跨分钟，验证前两轮动态 system 块均未进入会话历史）
    speak_manual(&mut device, 1, 600);
    let items3 = texts(&collect_items(&mut device));
    assert!(items3.contains(&"句:好嘞。".to_owned()), "{items3:?}");

    let reqs = llm.requests.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    let (msgs1, tools1) = &reqs[0];
    let (msgs2, tools2) = &reqs[1];
    let (msgs3, tools3) = &reqs[2];

    // 1) 第 1 条 system 与工具定义在三轮间逐字相同
    assert_eq!(
        msgs1[0], msgs2[0],
        "第 1 轮→第 2 轮的第 1 条 system 必须逐字一致"
    );
    assert_eq!(
        msgs2[0], msgs3[0],
        "第 2 轮→第 3 轮的第 1 条 system 必须逐字一致"
    );
    assert_eq!(
        tools1, tools2,
        "第 1 轮→第 2 轮的工具列表 JSON 必须逐字一致"
    );
    assert_eq!(
        tools2, tools3,
        "第 2 轮→第 3 轮的工具列表 JSON 必须逐字一致"
    );

    let static_sys = msgs1[0].content.as_deref().unwrap();
    assert!(static_sys.starts_with("你是工坊助手 MOSS。\n"));
    assert!(static_sys.contains(LASER_TOOL_GUIDE));
    assert!(static_sys.contains(ONGOING_DIALOGUE_GUIDE));
    assert!(static_sys.contains(INTERRUPTED_GUIDE));
    assert!(
        !static_sys.contains("当前本机时间：") && !static_sys.contains("设备记忆"),
        "动态时间与摘要不得混入第 1 条固定 system：{static_sys}"
    );

    // 2) 第 2 轮消息顺序：[静态 system, 历史 user, 历史被打断 assistant, 动态 system, 本轮 user]
    let roles2: Vec<Role> = msgs2.iter().map(|m| m.role).collect();
    assert_eq!(
        roles2,
        vec![
            Role::System,
            Role::User,
            Role::Assistant,
            Role::System,
            Role::User,
        ]
    );
    assert_eq!(msgs2[1].content.as_deref(), Some("讲个椴木故事"));
    assert!(
        msgs2[2]
            .content
            .as_deref()
            .unwrap()
            .contains("【被打断，没说出口的："),
        "第 1 轮被打断标记应留在历史里：{:?}",
        msgs2[2]
    );
    let dyn2 = msgs2[3].content.as_deref().unwrap();
    let clock_pos = dyn2
        .find("当前本机时间：2026-11-30（星期一）14:02。")
        .expect(dyn2);
    let mem_pos = dyn2.find("设备记忆第2版：常用 3mm 椴木").expect(dyn2);
    assert!(
        clock_pos < mem_pos,
        "动态块内部保持原有顺序（时间在前、摘要在后）：{dyn2}"
    );
    assert_eq!(msgs2[4].content.as_deref(), Some("刚才说到哪了"));

    // 3) 第 3 轮消息顺序：[静态 system, u1, a1, u2, a2, 动态 system(14:03), u3]，历史中绝无动态 system 块
    let roles3: Vec<Role> = msgs3.iter().map(|m| m.role).collect();
    assert_eq!(
        roles3,
        vec![
            Role::System,
            Role::User,
            Role::Assistant,
            Role::User,
            Role::Assistant,
            Role::System,
            Role::User,
        ],
        "历史消息中不得残留前几轮的动态 system 块：{msgs3:?}"
    );
    assert!(
        msgs3[5]
            .content
            .as_deref()
            .unwrap()
            .contains("当前本机时间：2026-11-30（星期一）14:03。")
    );
    assert_eq!(msgs3[6].content.as_deref(), Some("那记下了"));

    // 4) 缓存命中数同步进入 debug_traces 与 timings，未知记为 None
    wait_until("三轮对话记录均已写入", || {
        server.status().debug_traces.len() == 3
    });
    let status = server.status();
    let trace_t2 = status.debug_traces.iter().find(|t| t.turn == 2).unwrap();
    assert_eq!(trace_t2.prompt_tokens, Some(1450));
    assert_eq!(trace_t2.cached_prompt_tokens, Some(1234));
    let trace_t3 = status.debug_traces.iter().find(|t| t.turn == 3).unwrap();
    assert_eq!(trace_t3.prompt_tokens, Some(1520));
    assert_eq!(trace_t3.cached_prompt_tokens, None);
    let timing_t2 = status.timings.iter().find(|t| t.turn == 2).unwrap();
    assert_eq!(timing_t2.prompt_tokens, Some(1450));
    assert_eq!(timing_t2.cached_prompt_tokens, Some(1234));

    server.stop();
}

/// n175：覆盖开/关当前时间 × 开/关记忆四种组合；全关时不额外塞空动态 `system` 消息。
#[tokio::test]
async fn n175_dynamic_tail_system_message_respects_clock_and_memory_toggles() {
    use crate::conversation::{TurnEvent, TurnInput, spawn_turn};
    use crate::memory::{MemoryRecord, MemoryService, VoiceMemoryStore};

    struct FixedMemory;
    impl VoiceMemoryStore for FixedMemory {
        fn allowed(&self, _: &str) -> Result<bool, String> {
            Ok(true)
        }
        fn load(&self, id: &str) -> Result<Option<MemoryRecord>, String> {
            Ok(Some(MemoryRecord {
                device_id: id.into(),
                summary: "偏好：雕刻速度 1200".into(),
                revision: 1,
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

    for (clock_on, memory_on) in [(true, true), (true, false), (false, true), (false, false)] {
        let llm = Arc::new(FakeLlm::default());
        let asr = Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("继续刻".into())])),
            ..Default::default()
        });
        let memory = MemoryService::new(Arc::new(FixedMemory));
        memory.configure(memory_on, || Ok(())).unwrap();

        let conversation = Conversation::new(
            asr,
            llm.clone(),
            Arc::new(FakeTts::default()),
            Arc::new(NoTools),
            ConversationSettings {
                system_prompt: "角色设定".into(),
                include_local_clock: clock_on,
                ignore_bystanders: false,
                read_only_shortcuts: false,
                ..ConversationSettings::default()
            },
        )
        .with_memory(memory)
        .with_clock(Arc::new(|| {
            "当前本机时间：2026-11-30（星期一）15:00。".into()
        }));

        let history = vec![
            ChatMessage::user("上一句"),
            ChatMessage::assistant("上一句回答"),
        ];
        let (handle, mut events) = spawn_turn(
            Arc::new(conversation),
            ToolContext {
                device_id: "dev-toggle".into(),
                session_id: "s-toggle".into(),
            },
            TurnInput::Utterance {
                pcm: vec![1200; 960],
                sample_rate: UP,
                stream: None,
            },
            history,
            None,
        );
        let mut done_messages = Vec::new();
        while let Some(ev) = events.recv().await {
            if let TurnEvent::Done { messages, .. } = ev {
                done_messages = messages;
            }
        }
        handle.await.unwrap();

        let seen = llm.seen.lock().unwrap();
        let msgs = &seen[0].0;
        assert!(
            !msgs[0]
                .content
                .as_deref()
                .unwrap()
                .contains("当前本机时间：")
                && !msgs[0]
                    .content
                    .as_deref()
                    .unwrap()
                    .contains("偏好：雕刻速度"),
            "clock={clock_on} memory={memory_on}: 第 1 条 system 始终不含动态内容"
        );
        if !clock_on && !memory_on {
            let roles: Vec<Role> = msgs.iter().map(|m| m.role).collect();
            assert_eq!(
                roles,
                vec![Role::System, Role::User, Role::Assistant, Role::User],
                "时间和记忆全关时不应插入空动态 system 消息"
            );
        } else {
            let roles: Vec<Role> = msgs.iter().map(|m| m.role).collect();
            assert_eq!(
                roles,
                vec![
                    Role::System,
                    Role::User,
                    Role::Assistant,
                    Role::System,
                    Role::User,
                ],
                "clock={clock_on} memory={memory_on}: 动态 system 应位于历史后、当前 user 前"
            );
            let dyn_sys = msgs[3].content.as_deref().unwrap();
            assert_eq!(
                dyn_sys.contains("当前本机时间：2026-11-30（星期一）15:00。"),
                clock_on
            );
            assert_eq!(dyn_sys.contains("偏好：雕刻速度 1200"), memory_on);
        }
        assert_eq!(
            done_messages.iter().map(|m| m.role).collect::<Vec<_>>(),
            vec![Role::User, Role::Assistant],
            "写回会话历史的只有用户话与助手回答，动态 system 不进历史"
        );
    }
}

#[tokio::test]
async fn n187_camera_tool_guide_attaches_only_when_camera_present_and_preserves_static_prefix() {
    use crate::conversation::{CAMERA_TOOL_GUIDE, DeviceTools, TurnEvent, TurnInput, spawn_turn};
    use tokio::sync::mpsc::unbounded_channel;

    for has_camera in [false, true] {
        let llm = Arc::new(FakeLlm::default());
        let asr = Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([
                Ok("那你看看我。".into()),
                Ok("再看看桌子上有什么。".into()),
            ])),
            ..Default::default()
        });
        let conversation = Arc::new(Conversation::new(
            asr,
            llm.clone(),
            Arc::new(FakeTts::default()),
            Arc::new(NoTools),
            ConversationSettings {
                system_prompt: "角色设定".into(),
                include_local_clock: true,
                ignore_bystanders: false,
                read_only_shortcuts: false,
                ..ConversationSettings::default()
            },
        ));
        let (tx, _rx) = unbounded_channel();
        let device = if has_camera {
            Some(DeviceTools::new(
                &[serde_json::json!({
                    "name": "self.camera.take_photo",
                    "description": "take a photo",
                    "inputSchema": {"type": "object", "properties": {"question": {"type": "string"}}, "required": ["question"]}
                })],
                tx,
            ))
        } else {
            Some(DeviceTools::new(
                &[serde_json::json!({
                    "name": "self.audio_speaker.set_volume",
                    "description": "set volume",
                    "inputSchema": {"type": "object"}
                })],
                tx,
            ))
        };

        let mut history = Vec::new();
        for _ in 0..2 {
            let (handle, mut events) = spawn_turn(
                conversation.clone(),
                ToolContext {
                    device_id: "dev-cam".into(),
                    session_id: "s-cam".into(),
                },
                TurnInput::Utterance {
                    pcm: vec![1200; 960],
                    sample_rate: UP,
                    stream: None,
                },
                history.clone(),
                device.clone(),
            );
            while let Some(ev) = events.recv().await {
                if let TurnEvent::Done { messages, .. } = ev {
                    history.extend(messages);
                }
            }
            handle.await.unwrap();
        }

        let seen = llm.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        let sys1 = seen[0].0[0].content.as_deref().unwrap();
        let sys2 = seen[1].0[0].content.as_deref().unwrap();
        assert_eq!(sys1, sys2, "同一会话连续两轮静态前缀必须逐字相同");
        assert_eq!(
            sys1.contains(CAMERA_TOOL_GUIDE),
            has_camera,
            "has_camera={has_camera}: 仅在设备具备摄像头工具时附带拍照用法说明"
        );
    }
}

#[tokio::test]
async fn half_open_nv19_retrieval_does_not_burn_nv10_summary_llm_on_disconnect() {
    use crate::context::extract::{ContextExtraction, ContextExtractor};
    use crate::context::fake_store::FakeStore;
    use crate::context::retrieve::{ContextAccessProvider, ContextRetrieval, ContextRetriever};
    use crate::context::service::ContextService;
    use crate::context::{AccessContext, Applicability, TrustedScope};
    use crate::memory::{MemoryRecord, MemoryService, VoiceMemoryStore};
    use crate::person_context::PersonScope;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingSummaryStore(AtomicUsize);
    impl VoiceMemoryStore for CountingSummaryStore {
        fn allowed(&self, _: &str) -> Result<bool, String> {
            Ok(true)
        }
        fn load(&self, _: &str) -> Result<Option<MemoryRecord>, String> {
            Ok(None)
        }
        fn ensure(&self, id: &str) -> Result<MemoryRecord, String> {
            Ok(MemoryRecord {
                device_id: id.into(),
                summary: String::new(),
                revision: 0,
                updated_at: 0.0,
            })
        }
        fn update(&self, id: &str, rev: i64, s: &str) -> Result<Option<MemoryRecord>, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(Some(MemoryRecord {
                device_id: id.into(),
                summary: s.into(),
                revision: rev + 1,
                updated_at: 1.0,
            }))
        }
        fn list(&self) -> Result<Vec<MemoryRecord>, String> {
            Ok(Vec::new())
        }
    }
    struct Access;
    impl ContextAccessProvider for Access {
        fn access(
            &self,
            ctx: &ToolContext,
            _: Option<&PersonScope>,
        ) -> Option<(AccessContext, Option<Applicability>)> {
            Some((
                AccessContext::voice(
                    TrustedScope::device_grant(&ctx.device_id, 1).ok()?,
                    None,
                    None,
                )
                .ok()?,
                None,
            ))
        }
    }

    let summary_store = Arc::new(CountingSummaryStore(AtomicUsize::new(0)));
    let memory = MemoryService::new(summary_store.clone());
    memory.configure(true, || Ok(())).unwrap();

    let service = ContextService::new(Arc::new(FakeStore::default()));
    let retriever = ContextRetriever::new(service.clone());
    retriever.set_enabled(true); // 半开旧状态：retrieval=true
    let extractor = ContextExtractor::new(service); // extraction=false

    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["收到。"])])),
        ..FakeLlm::default()
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("三毫米木板推荐什么".into())])),
        heard: Mutex::default(),
    });
    let conversation = Arc::new(
        Conversation::new(
            asr,
            llm.clone(),
            Arc::new(FakeTts::default()),
            Arc::new(FakeTools::default()),
            ConversationSettings {
                wait_cue: false,
                ..ConversationSettings::default()
            },
        )
        .with_memory(memory)
        .with_context_retrieval(ContextRetrieval {
            retriever,
            access: Arc::new(Access),
        })
        .with_context_extraction(ContextExtraction {
            extractor,
            access: Arc::new(Access),
        }),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(conversation),
            playback_start_ms: 60,
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 600);
    let _ = collect_items(&mut device);
    let _ = device.close(None);
    drop(device);
    tokio::time::sleep(Duration::from_millis(80)).await;

    assert_eq!(
        llm.seen.lock().unwrap().len(),
        1,
        "retrieval=true, extraction=false 半开状态断开时不得白跑 NV10 摘要大模型"
    );
    assert_eq!(summary_store.0.load(Ordering::SeqCst), 0);
}
