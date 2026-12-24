//! 基本对话轮次：逐句播报、工具往返、退出与再见、打断合并、半句等待与空闲收尾。
use super::*;

#[test]
fn chat_mode_requires_conversation() {
    let config = ServerConfig {
        bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
        ws_port: 0,
        http_port: 0,
        mode: ServerMode::Chat,
        ..ServerConfig::default()
    };
    assert!(
        VoiceServer::start(config, Arc::new(FakeRegistry::default()))
            .err()
            .unwrap()
            .contains("对话模式")
    );
}

#[test]
fn answer_is_spoken_sentence_by_sentence_with_synced_text_and_history() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            say(&["你好，", "我是 MOSS。", "很高兴见到你。"]),
            say(&["记得。"]),
        ])),
        ..FakeLlm::default()
    };
    let (server, registry, fakes) = start_chat(
        llm,
        &["今天天气怎么样", "你还记得吗"],
        Duration::from_secs(120),
    );
    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 1000);
    let items = collect_items(&mut device);
    assert_eq!(
        texts(&items),
        vec![
            "听:今天天气怎么样",
            "tts:start",
            "句:你好，我是 MOSS。",
            "句:很高兴见到你。",
            "tts:stop"
        ]
    );
    // 每句的文字紧挨着这句的第一帧：两句文字之间有音频帧，第一帧在第一句文字之后
    let positions: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| matches!(item, Item::Text(value) if value["state"] == "sentence_start"))
        .map(|(index, _)| index)
        .collect();
    let first_frame = items
        .iter()
        .position(|item| matches!(item, Item::Frame))
        .unwrap();
    assert!(first_frame == positions[0] + 1);
    for pair in positions.windows(2) {
        assert!(
            items[pair[0]..pair[1]]
                .iter()
                .filter(|item| matches!(item, Item::Frame))
                .count()
                >= 4,
            "{pair:?}"
        );
    }
    // 2 句合并后各 300 ms → 24 kHz 下 10 帧
    assert_eq!(
        items
            .iter()
            .filter(|item| matches!(item, Item::Frame))
            .count(),
        10
    );
    // 每句合成经 tokio::spawn 启动且播放第 1 句时会提前预取第 2 句，多线程首次轮询顺序不保证；
    // 实际播放顺序已由上方的字幕顺序与帧位置断言、下方的对话历史断言覆盖，这里按多重集合核对合成文本。
    let mut said = fakes.tts.said.lock().unwrap().clone();
    said.sort();
    let mut expected_said = vec!["你好，我是 MOSS。".to_owned(), "很高兴见到你。".to_owned()];
    expected_said.sort();
    assert_eq!(said, expected_said);
    // 1000 ms 在设备端编成 17 个 60 ms 帧（最后一帧补零），识别收到全部 17 × 960 个样本
    assert_eq!(
        fakes.asr.heard.lock().unwrap()[0],
        17 * 960,
        "识别收到完整的手动录音"
    );

    speak_manual(&mut device, 1, 600);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec!["听:你还记得吗", "tts:start", "句:记得。", "tts:stop"]
    );
    let seen = fakes.llm.seen.lock().unwrap();
    let (second, tools) = &seen[1];
    assert_eq!(
        *tools, 2,
        "工具定义随请求发送（含宿主保留的 end_conversation）"
    );
    let roles: Vec<Role> = second.iter().map(|message| message.role).collect();
    assert_eq!(
        roles,
        vec![
            Role::System,
            Role::User,
            Role::Assistant,
            Role::System,
            Role::User
        ],
        "n175：动态时间 system 块置于对话历史之后、本轮新用户消息之前"
    );
    assert_eq!(
        second[2].content.as_deref(),
        Some("你好，我是 MOSS。很高兴见到你。")
    );
    let events = server.status().events;
    assert!(
        events
            .iter()
            .any(|event| event.text.contains("识别完成：7 字"))
    );
    assert!(
        events
            .iter()
            .any(|event| event.text.starts_with("首句延迟："))
    );
    assert!(
        !events.iter().any(|event| event.text.contains("天气")),
        "识别文字不写入事件"
    );
}

#[test]
fn tool_results_go_back_to_the_model_and_speak_outcome_skips_it() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            call("get_time"),
            say(&["现在十二点。"]),
            call("announce"),
        ])),
        ..FakeLlm::default()
    };
    let (server, registry, fakes) =
        start_chat(llm, &["几点了", "播报一下"], Duration::from_secs(120));
    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 600);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec!["听:几点了", "tts:start", "句:现在十二点。", "tts:stop"]
    );
    {
        let seen = fakes.llm.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        let second = &seen[1].0;
        let call_message = &second[second.len() - 2];
        assert_eq!(call_message.tool_calls[0].function.name, "get_time");
        let result = second.last().unwrap();
        assert_eq!(
            (
                result.role,
                result.content.as_deref(),
                result.tool_call_id.as_deref()
            ),
            (Role::Tool, Some("12:00"), Some("call-get_time"))
        );
    }
    assert_eq!(
        fakes.tools.calls.lock().unwrap()[0],
        ("get_time".to_owned(), DEVICE.to_owned()),
        "工具收到设备身份"
    );

    // “直接播报”的结果不再询问模型
    speak_manual(&mut device, 1, 600);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec!["听:播报一下", "tts:start", "句:已经播报", "tts:stop"]
    );
    assert_eq!(fakes.llm.seen.lock().unwrap().len(), 3);
}

#[test]
fn endless_tool_calls_stop_after_five_rounds() {
    let llm = FakeLlm {
        repeat: Some(call("get_time")),
        ..FakeLlm::default()
    };
    let (server, registry, fakes) = start_chat(llm, &["一直查"], Duration::from_secs(120));
    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 600);
    let spoken = texts(&collect_items(&mut device));
    let spoken_lines: String = spoken
        .iter()
        .filter_map(|item| item.strip_prefix("句:"))
        .collect();
    assert_eq!(spoken_lines, "工具调用次数超限，换个说法试试");
    assert_eq!(
        fakes.llm.seen.lock().unwrap().len(),
        6,
        "5 轮工具 + 第 6 次回复仍要调用工具时停止"
    );
    assert_eq!(fakes.tools.calls.lock().unwrap().len(), 5);
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|event| event.text.contains("超过 5 轮"))
    );
}

#[test]
fn model_errors_and_failed_sentences_are_handled() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            Round::Fail("大模型返回 HTTP 401，密钥无效或没有权限"),
            say(&["第一句。", "这句失败。", "第三句。"]),
        ])),
        ..FakeLlm::default()
    };
    let (server, registry, _fakes) =
        start_chat(llm, &["你好", "再试一次"], Duration::from_secs(120));
    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 600);
    // 错误提示按具体故障类别播报大白话原因；超过设备一行（320 px、20 px 字号约 14 个汉字）时在标点处分段随音频显示
    let first_turn = texts(&collect_items(&mut device));
    assert_eq!(first_turn.first().map(String::as_str), Some("听:你好"));
    assert_eq!(first_turn.get(1).map(String::as_str), Some("tts:start"));
    assert_eq!(first_turn.last().map(String::as_str), Some("tts:stop"));
    let first_spoken: String = first_turn
        .iter()
        .filter_map(|item| item.strip_prefix("句:"))
        .collect();
    assert_eq!(first_spoken, "大模型密钥无效或没权限");
    assert!(
        server.status().events.iter().any(|event| event
            .text
            .contains("对话出错：大模型返回 HTTP 401")
            && event.level == crate::EventLevel::Error
            && event.category == crate::DiagCategory::Model),
        "对话失败记为错误级别并带分类"
    );
    // 合成失败的句子跳过，其余照常
    speak_manual(&mut device, 1, 600);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:再试一次",
            "tts:start",
            "句:第一句。",
            "句:第三句。",
            "tts:stop"
        ]
    );
}

#[test]
fn n158_all_tts_sentences_failing_marks_tts_failed_and_skips_history_and_memory() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            // FakeTts 对包含“失败”的句子返回 Err：第 1 轮两句纯问答全部合成失败（0 帧音频）
            say(&["第一句合成失败。", "第二句也合成失败。"]),
            // 第 2 轮已执行工具，但工具后的口头汇报合成失败：工具记录须保留进历史（n114），未播出的口头文本不入历史
            call("get_time"),
            say(&["工具后的口头汇报合成失败。"]),
            // 第 3 轮正常出声：核对第 1 轮纯问答未混入历史、第 2 轮工具调用与结果保留而未播文本不混入
            say(&["这次正常出声了。"]),
        ])),
        ..FakeLlm::default()
    };
    let (server, registry, fakes) = start_chat(
        llm,
        &["第一问", "查时间", "第三问"],
        Duration::from_secs(120),
    );
    server.set_debug_enabled(true);
    let mut device = chat_device(&server, &registry, 1);

    speak_manual(&mut device, 1, 600);
    let _ = collect_items(&mut device);

    // finish_timing 先写计时、后写对话记录：等对话记录本身落盘，避免高负载下读到尚未写入的 debug_traces
    wait_until("第 1 轮问答记为 tts_failed", || {
        let status = server.status();
        status.timings.iter().any(|t| t.outcome == "tts_failed")
            && status
                .debug_traces
                .iter()
                .any(|t| t.raw_asr == "第一问" && t.outcome == "tts_failed")
    });
    let status1 = server.status();
    assert!(
        status1.debug_traces.iter().any(|t| {
            t.raw_asr == "第一问"
                && t.outcome == "tts_failed"
                && t.spoken.is_empty()
                && t.audio_expected == Some(true)
        }),
        "debug_traces 应记录 tts_failed、spoken 为空且 audio_expected=Some(true)：{:?}",
        status1.debug_traces
    );

    speak_manual(&mut device, 1, 600);
    let _ = collect_items(&mut device);
    wait_until(
        "第 2 轮带工具但未出声同样记为 tts_failed",
        || {
            server
                .status()
                .debug_traces
                .iter()
                .any(|t| t.raw_asr == "查时间" && t.outcome == "tts_failed")
        },
    );

    // n246：没出声的一轮随后给出屏幕提示
    assert_eq!(read_json(&mut device)["type"], "alert");
    speak_manual(&mut device, 1, 600);
    let third_items = texts(&collect_items(&mut device));
    assert_eq!(
        third_items,
        vec!["听:第三问", "tts:start", "句:这次正常出声了。", "tts:stop"]
    );
    wait_until("第 3 轮正常出声记录落盘", || {
        server
            .status()
            .debug_traces
            .iter()
            .any(|t| t.raw_asr == "第三问" && t.outcome == "done")
    });
    assert!(
        server
            .status()
            .debug_traces
            .iter()
            .all(|t| t.audio_expected == Some(true)),
        "非静音待机、非纯文字直通的正常语音轮次 audio_expected 均应为 Some(true)"
    );
    let seen = fakes.llm.seen.lock().unwrap();
    let last_prompt = &seen.last().unwrap().0;
    assert!(
        !last_prompt.iter().any(|m| {
            m.content.as_deref().is_some_and(|c| {
                c.contains("第一句合成失败") || c.contains("工具后的口头汇报合成失败")
            })
        }),
        "用户未听见的哑巴回复不得写入后续轮次对话历史：{last_prompt:?}"
    );
    assert!(
        last_prompt
            .iter()
            .any(|m| m.role == moss_voice_providers::Role::Tool),
        "本轮已执行过的工具调用与结果必须保留进历史防止重复执行：{last_prompt:?}"
    );
}

/// 退出词前后带称呼或语气词也算整句退出；否定句、带其他内容的话留给大模型。
#[test]
fn exit_phrases_tolerate_address_and_particles_but_not_other_content() {
    for (heard, exits) in [
        ("退下吧。", true),
        ("退下退下", true),
        ("退下退下退下", true),
        ("再见再见！", true),
        ("小智退下退下吧", true),
        ("小智，退下", true),
        ("好了你退下吧", true),
        ("那你先去休息吧", true),
        ("没事了", true),
        // 整链实测：SenseVoice 常把“退下”听成“退一下”
        ("退一下。", true),
        ("小智退一下吧", true),
        ("往后退一下", false),
        ("不要退下", false),
        ("退出登录", false),
        ("帮我退下刀头", false),
    ] {
        let (server, registry, fakes) =
            start_chat(FakeLlm::default(), &[heard], Duration::from_secs(120));
        let mut device = chat_device(&server, &registry, 1);
        speak_manual(&mut device, 1, 600);
        let _ = collect_items(&mut device);
        assert_eq!(fakes.llm.seen.lock().unwrap().is_empty(), exits, "{heard}");
        if exits {
            expect_closed(&mut device);
        }
    }
}

#[test]
fn spoken_errors_explain_category_in_plain_chinese_without_leaking_secrets() {
    use crate::conversation::{DEFAULT_ERROR_REPLY, ErrorStage, spoken_error_reply};
    use moss_voice_providers::DiagCategory;

    let llm_403 = ProviderError::with_category(
        DiagCategory::Auth,
        "大模型返回 HTTP 403，密钥无效或没有权限",
    )
    .detail("服务方原话：Error 403: not subscribed sk-secret-123456 https://api.example.com/v1");
    let spoken = spoken_error_reply(DEFAULT_ERROR_REPLY, ErrorStage::Llm, &llm_403);
    assert_eq!(spoken, "大模型密钥无效或没权限");
    assert!(!spoken.contains("sk-") && !spoken.contains("http") && !spoken.contains("403"));

    let llm_429 = ProviderError::with_category(
        DiagCategory::Quota,
        "大模型返回 HTTP 429，请求太频繁或额度不足",
    );
    assert_eq!(
        spoken_error_reply(DEFAULT_ERROR_REPLY, ErrorStage::Llm, &llm_429),
        "大模型额度用完或请求太快"
    );

    let llm_timeout = ProviderError::with_category(
        DiagCategory::Network,
        "大模型请求超时：对方服务器太久没有回应",
    );
    assert_eq!(
        spoken_error_reply(DEFAULT_ERROR_REPLY, ErrorStage::Llm, &llm_timeout),
        "连接大模型超时"
    );

    let asr_auth = ProviderError::with_category(
        DiagCategory::Auth,
        "语音识别返回 HTTP 401，密钥无效或没有权限",
    );
    assert_eq!(
        spoken_error_reply(DEFAULT_ERROR_REPLY, ErrorStage::Asr, &asr_auth),
        "语音识别密钥无效或没权限"
    );

    // 调用方显式自定义 error_reply 时优先保留自定义话术
    assert_eq!(
        spoken_error_reply("自定义故障提示", ErrorStage::Llm, &llm_403),
        "自定义故障提示"
    );
}

#[test]
fn network_error_replies_are_prewarmed_and_read_failures_never_speak_raw_tool_text() {
    use crate::conversation::{
        ASR_OFFLINE_REPLY, ASR_TIMEOUT_REPLY, DEFAULT_ERROR_REPLY, LLM_OFFLINE_REPLY,
        LLM_SLOW_NO_REPLY, LLM_TIMEOUT_REPLY, MAX_SPEECH_CACHE_ENTRIES, read_failure_speech,
    };
    let conversation = |error_reply: &str| {
        Conversation::new(
            Arc::new(FakeAsr::default()),
            Arc::new(FakeLlm::default()),
            Arc::new(FakeTts::default()),
            Arc::new(FakeTools::default()),
            ConversationSettings {
                error_reply: error_reply.into(),
                ..ConversationSettings::default()
            },
        )
        .fixed_phrases()
    };
    // 断网时云端合成也连不上：断网 / 超时类原因必须启动时就预合成，默认设置下不再念的笼统话术不占缓存
    let phrases = conversation(DEFAULT_ERROR_REPLY);
    for reply in [
        LLM_TIMEOUT_REPLY,
        LLM_OFFLINE_REPLY,
        ASR_TIMEOUT_REPLY,
        ASR_OFFLINE_REPLY,
    ] {
        assert!(phrases.iter().any(|p| p == reply), "{reply}");
    }
    for reply in LLM_SLOW_NO_REPLY {
        assert!(phrases.iter().any(|p| p == reply), "{reply}");
    }
    assert!(!phrases.iter().any(|p| p == DEFAULT_ERROR_REPLY));
    assert!(
        phrases.len() < MAX_SPEECH_CACHE_ENTRIES,
        "固定话术不能挤满合成缓存上限（{} < {}）",
        phrases.len(),
        MAX_SPEECH_CACHE_ENTRIES
    );
    // 自定义话术时照旧只预合成自定义的那句
    let custom = conversation("自定义故障提示");
    assert!(custom.iter().any(|p| p == "自定义故障提示"));
    assert!(!custom.iter().any(|p| p == LLM_OFFLINE_REPLY));
    assert!(
        !custom
            .iter()
            .any(|p| LLM_SLOW_NO_REPLY.contains(&p.as_str()))
    );

    for (raw, expect) in [
        ("工具执行超时", "查询超时，请稍后再问"),
        ("语音设备授权已失效，请重新连接", "设备授权失效，请重新连接"),
        ("服务正在关闭，已拒绝新的工具调用", "MOSS 正在关闭"),
        ("设备未就绪（当前状态: Alarm）", "激光机还没就绪"),
        (
            "设备连接失败 (<device-ip>): Connection refused (os error 61)",
            "激光机没连上，请检查连接",
        ),
        (
            "laser_workflow_tool 调用 moss-host 失败: error sending request",
            "查询失败，详情看桌面端",
        ),
    ] {
        let spoken = read_failure_speech(raw, "查询失败");
        assert_eq!(spoken, expect, "{raw}");
        assert!(!spoken.contains("device-ip") && !spoken.contains("error"));
    }
    assert_eq!(
        read_failure_speech("参数校验失败: thickness_mm 必填", "材料参数查询失败"),
        "材料参数查询失败，详情看桌面端"
    );
}

#[test]
fn llm_failure_after_preamble_and_tool_call_still_speaks_concise_error() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            Round::Reply {
                deltas: vec!["好，我看下。"],
                calls: vec![ToolCall::new("call-get_time", "get_time", "{}")],
                delay_ms: 0,
            },
            Round::Fail("大模型返回 HTTP 429，请求太频繁或额度不足"),
        ])),
        ..FakeLlm::default()
    };
    let (server, registry, _fakes) = start_chat(llm, &["现在几点"], Duration::from_secs(120));
    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 600);
    let spoken: String = texts(&collect_items(&mut device))
        .iter()
        .filter_map(|item| item.strip_prefix("句:"))
        .collect();
    assert_eq!(spoken, "好，我看下。大模型额度用完或请求太快");
}

/// 没命中退出词时，大模型调用宿主保留的 end_conversation：说完告别语后结束对话，同轮其他工具不执行。
#[test]
fn model_can_end_the_conversation_with_the_reserved_tool() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([Round::Reply {
            deltas: Vec::new(),
            calls: vec![
                ToolCall::new(
                    "call-exit",
                    "end_conversation",
                    r#"{"farewell":"好的，您忙"}"#,
                ),
                ToolCall::new("call-other", "announce", "{}"),
            ],
            delay_ms: 0,
        }])),
        ..FakeLlm::default()
    };
    let (server, registry, fakes) = start_chat(llm, &["我先去忙别的了"], Duration::from_secs(120));
    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 600);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:我先去忙别的了",
            "tts:start",
            "句:好的，您忙",
            "tts:stop"
        ]
    );
    expect_closed(&mut device);
    assert_eq!(fakes.llm.seen.lock().unwrap().len(), 1, "不再回问大模型");
    assert!(
        fakes.tools.calls.lock().unwrap().is_empty(),
        "同轮其他工具不执行"
    );
    drop(server);
}

/// 官方固件收到 tts start 后要经主任务调度才切到说话状态，此前到达的音频帧会被丢弃：
/// 首帧音频不得早于保护间隔。
#[test]
fn first_audio_frame_waits_for_the_device_to_enter_speaking() {
    let (server, registry, _fakes) =
        start_chat(FakeLlm::default(), &["你好"], Duration::from_secs(120));
    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 600);
    let mut started = None;
    let gap = loop {
        match device.read().unwrap() {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(text.as_str()).unwrap();
                if value["type"] == "tts" && value["state"] == "start" {
                    started = Some(Instant::now());
                }
            }
            Message::Binary(_) => break started.expect("音频帧先于 tts start").elapsed(),
            _ => {}
        }
    };
    assert!(
        gap >= Duration::from_millis(150),
        "首帧距 tts start 仅 {gap:?}"
    );
    drop(server);
}

#[test]
fn exit_word_says_goodbye_and_closes() {
    let (server, registry, fakes) =
        start_chat(FakeLlm::default(), &["再见！"], Duration::from_secs(120));
    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 600);
    let goodbye = ConversationSettings::default().goodbye;
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:再见！".to_owned(),
            "tts:start".into(),
            format!("句:{goodbye}"),
            "tts:stop".into()
        ]
    );
    expect_closed(&mut device);
    assert!(
        fakes.llm.seen.lock().unwrap().is_empty(),
        "退出词不经过大模型"
    );
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|event| event.text.contains("用户说了退出词"))
    );
}

/// “退一下”= 道别后回到待命（2026-11-15 用户确认）：这一场对话的语音通道关掉，设备回到待命、
/// 重新监听唤醒词；再喊唤醒词（设备重新连上来）就是新的一场对话，照常回答。
#[test]
fn saying_tui_yi_xia_goes_to_standby_and_the_wake_word_starts_a_new_conversation() {
    let (server, registry, fakes) = start_chat(
        FakeLlm::default(),
        &["退一下。", "现在几点"],
        Duration::from_secs(120),
    );
    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 600);
    let goodbye = ConversationSettings::default().goodbye;
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:退一下。".to_owned(),
            "tts:start".into(),
            format!("句:{goodbye}"),
            "tts:stop".into()
        ]
    );
    // 说完再见断开：固件收到后回到待命（不再“聆听中”），只等唤醒词
    expect_closed(&mut device);
    assert!(
        fakes.llm.seen.lock().unwrap().is_empty(),
        "退出词不经过大模型"
    );
    // 喊唤醒词：设备重新连上来开始新的一场，正常对话
    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 600);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec!["听:现在几点", "tts:start", "句:好的。", "tts:stop"]
    );
    let seen = fakes.llm.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(
        !seen[0].0.iter().any(|message| message
            .content
            .as_deref()
            .is_some_and(|text| text.contains("退一下"))),
        "新的一场不带上一场的对话"
    );
}

#[test]
fn abort_cancels_turn_and_keeps_partial_history() {
    let slow = Round::Reply {
        deltas: vec!["第一句。", "第二句。", "第三句。", "第四句。", "第五句。"],
        calls: Vec::new(),
        delay_ms: 400,
    };
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([slow, say(&["好。"])])),
        ..FakeLlm::default()
    };
    let (server, registry, fakes) =
        start_chat(llm, &["讲个长故事", "算了"], Duration::from_secs(120));
    let mut device = chat_device(&server, &registry, 2);
    speak_manual(&mut device, 2, 600);
    // 等到第一帧音频后打断
    loop {
        if let Message::Binary(_) = device.read().unwrap() {
            break;
        }
    }
    send_json(
        &mut device,
        r#"{"type":"abort","reason":"wake_word_detected"}"#,
    );
    loop {
        if let Message::Text(text) = device.read().unwrap()
            && text.as_str().contains(r#""state":"stop""#)
        {
            break;
        }
    }
    device
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(1500)))
        .unwrap();
    match device.read() {
        Ok(Message::Binary(_)) => panic!("打断后仍在发送音频"),
        Ok(Message::Text(text)) => panic!("打断后仍有消息：{text}"),
        _ => {}
    }
    device
        .get_mut()
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    assert!(
        fakes.tts.said.lock().unwrap().len() < 5,
        "打断后不再合成后面的句子"
    );
    speak_manual(&mut device, 2, 600);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec!["听:算了", "tts:start", "句:好。", "tts:stop"]
    );
    let seen = fakes.llm.seen.lock().unwrap();
    let history = &seen[1].0;
    assert_eq!(history[1].content.as_deref(), Some("讲个长故事"));
    assert_eq!(history[2].role, Role::Assistant);
    // 刚收到第一帧就打断：设备里还缓冲着那几帧、用户几乎什么都没听到（固件收到 abort 立即停播），
    // 已发出的“第一句”记为没说出口的，后面还没合成的句子不出现（n100）
    let reply = history[2].content.as_deref().unwrap();
    let (heard, unsaid) = reply.split_once("【被打断，没说出口的：").expect(reply);
    assert!(!heard.contains("第一句"), "{reply}");
    assert!(unsaid.contains("句。"), "{reply}");
    assert!(!reply.contains("第三句"), "{reply}");
}

/// 话说一半停顿被判停后，在小智开口前接着说（官方服务端思考期间照常收音）：
/// 放弃还没开口的回答，前半句与后半句拼成一段重新识别，前半句不单独进历史。
#[test]
fn speaking_on_while_thinking_merges_both_halves_into_one_turn() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            Round::Reply {
                deltas: vec!["只听到半句的回答。"],
                calls: Vec::new(),
                delay_ms: 3000,
            },
            say(&["完整的回答。"]),
        ])),
        ..FakeLlm::default()
    };
    let (server, registry, fakes) = start_chat(
        llm,
        &["帮我把功率", "帮我把功率调到八十"],
        Duration::from_secs(120),
    );
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut first = tone(UP, 300.0, 600, 8000.0);
    first.extend(silence(UP, 600));
    send_audio(&mut device, 1, &uplink(&first));
    assert_eq!(read_json(&mut device)["text"], "帮我把功率");
    // 大模型还在想：设备仍在聆听状态并继续上传，用户接着把话说完
    let mut second = tone(UP, 300.0, 600, 8000.0);
    second.extend(silence(UP, 600));
    send_audio(&mut device, 1, &uplink(&second));
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:帮我把功率调到八十",
            "tts:start",
            "句:完整的回答。",
            "tts:stop"
        ]
    );
    let heard = fakes.asr.heard.lock().unwrap().clone();
    assert_eq!(heard.len(), 2);
    assert!(
        heard[1] > heard[0] + UP as usize / 2,
        "第二次识别的是前半句 + 后半句：{heard:?}"
    );
    let seen = fakes.llm.seen.lock().unwrap();
    let users: Vec<_> = seen
        .last()
        .unwrap()
        .0
        .iter()
        .filter(|message| message.role == Role::User)
        .filter_map(|message| message.content.clone())
        .collect();
    assert_eq!(users, vec!["帮我把功率调到八十"], "前半句不单独进历史");
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|event| event.text.starts_with("思考中用户接着说"))
    );
}

/// 抢跑：静音 250 ms 就开始识别与请求大模型，但这句话明显没说完时先扣住——不开口、不执行工具；
/// 用户接着说完，合并重来，被放弃的那一轮里大模型发起的工具调用一次都没执行。
#[test]
fn unfinished_sentence_is_held_and_its_tool_call_never_runs_when_the_user_continues() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([call("get_time"), say(&["调好了。"])])),
        ..FakeLlm::default()
    };
    let (server, registry, fakes) = start_chat(
        llm,
        &["帮我把功率调到", "帮我把功率调到八十"],
        Duration::from_secs(120),
    );
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut half = tone(UP, 300.0, 600, 8000.0);
    half.extend(silence(UP, 600));
    send_audio(&mut device, 1, &uplink(&half));
    assert_eq!(read_json(&mut device)["text"], "帮我把功率调到");
    // 大模型瞬间就要调工具，但这句话停在“调到”上：闸门没放行
    std::thread::sleep(Duration::from_millis(300));
    assert!(fakes.tools.calls.lock().unwrap().is_empty());
    send_audio(&mut device, 1, &uplink(&half));
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:帮我把功率调到八十",
            "tts:start",
            "句:调好了。",
            "tts:stop"
        ]
    );
    assert!(
        fakes.tools.calls.lock().unwrap().is_empty(),
        "被放弃那一轮的工具调用没有执行"
    );
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|event| event.text.contains("像是还没说完"))
    );
}

/// 抢跑扣住时大模型调用了保留工具 `end_conversation`：在闸门放行前不能发告别语音或结束会话；
/// 用户紧接着说完后，被放弃那一轮的 `end_conversation` 不会生效。
#[test]
fn held_turn_gates_end_conversation_until_release() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            call("end_conversation"),
            say(&["灯已关。"]),
        ])),
        ..FakeLlm::default()
    };
    let (server, registry, fakes) = start_chat(
        llm,
        &["不用了帮我把", "不用了帮我把灯关掉", "现在几点"],
        Duration::from_secs(120),
    );
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut half = tone(UP, 300.0, 600, 8000.0);
    half.extend(silence(UP, 600));
    send_audio(&mut device, 1, &uplink(&half));
    assert_eq!(read_json(&mut device)["text"], "不用了帮我把");
    // 大模型立刻返回了 end_conversation，但句子停在“把”上：闸门未放行前绝不合成告别语也不关会话
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        fakes.tts.said.lock().unwrap().is_empty(),
        "未放行前不能由 end_conversation 触发告别语合成"
    );
    send_audio(&mut device, 1, &uplink(&half));
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:不用了帮我把灯关掉",
            "tts:start",
            "句:灯已关。",
            "tts:stop"
        ]
    );
    assert_eq!(fakes.tts.said.lock().unwrap().as_slice(), ["灯已关。"]);
    // 会话没有被上一轮作废的 end_conversation 关闭，还能继续下一轮对话
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut next = tone(UP, 300.0, 600, 8000.0);
    next.extend(silence(UP, 600));
    send_audio(&mut device, 1, &uplink(&next));
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec!["听:现在几点", "tts:start", "句:好的。", "tts:stop"]
    );
}

/// 明显没说完但用户确实不说了：到点照常回应，工具只执行一次；明显说完的句子不额外等待。
#[test]
fn held_turn_is_released_on_time_and_complete_sentences_are_not_held() {
    for (heard, min_ms, max_ms) in [("帮我把功率调到", 900, 2500), ("现在几点了", 0, 700)]
    {
        let llm = FakeLlm {
            rounds: Mutex::new(VecDeque::from([call("get_time"), say(&["十二点。"])])),
            ..FakeLlm::default()
        };
        let (server, registry, fakes) = start_chat(llm, &[heard], Duration::from_secs(120));
        let mut device = chat_device(&server, &registry, 1);
        send_json(
            &mut device,
            r#"{"type":"listen","state":"start","mode":"auto"}"#,
        );
        let mut pcm = tone(UP, 300.0, 600, 8000.0);
        pcm.extend(silence(UP, 600));
        send_audio(&mut device, 1, &uplink(&pcm));
        assert_eq!(read_json(&mut device)["text"], heard);
        let heard_at = Instant::now();
        loop {
            if let Message::Text(text) = device.read().unwrap()
                && text.as_str().contains("\"start\"")
                && text.as_str().contains("\"tts\"")
            {
                break;
            }
        }
        let waited = heard_at.elapsed().as_millis();
        assert!(
            (min_ms..=max_ms).contains(&waited),
            "{heard}：识别完到开口 {waited} ms"
        );
        let _ = collect_items(&mut device);
        assert_eq!(fakes.tools.calls.lock().unwrap().len(), 1, "{heard}");
        drop(server);
    }
}

/// 这一轮已经开始执行工具时，用户接着说话不会让整轮重来（工具可能有副作用）。
#[test]
fn speaking_on_while_a_tool_is_running_does_not_restart_the_turn() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            call("get_time"),
            Round::Reply {
                deltas: vec!["现在十二点。"],
                calls: Vec::new(),
                delay_ms: 1500,
            },
        ])),
        ..FakeLlm::default()
    };
    let (server, registry, fakes) = start_chat(llm, &["几点了"], Duration::from_secs(120));
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut first = tone(UP, 300.0, 600, 8000.0);
    first.extend(silence(UP, 600));
    send_audio(&mut device, 1, &uplink(&first));
    assert_eq!(read_json(&mut device)["text"], "几点了");
    wait_until("工具已执行且进入第二轮回复等待", || {
        !fakes.tools.calls.lock().unwrap().is_empty() && fakes.llm.seen.lock().unwrap().len() >= 2
    });
    send_audio(&mut device, 1, &uplink(&tone(UP, 300.0, 600, 8000.0)));
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec!["tts:start", "句:现在十二点。", "tts:stop"]
    );
    assert_eq!(fakes.asr.heard.lock().unwrap().len(), 1, "没有重新识别");
    assert_eq!(fakes.tools.calls.lock().unwrap().len(), 1, "工具只执行一次");
    drop(server);
}

#[test]
fn empty_transcript_keeps_listening_in_auto_mode() {
    let (server, registry, fakes) =
        start_chat(FakeLlm::default(), &["", "开始"], Duration::from_secs(120));
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut pcm = tone(UP, 300.0, 600, 8000.0);
    pcm.extend(silence(UP, 600));
    send_audio(&mut device, 1, &uplink(&pcm));
    // 第一次识别为空：不回复，继续拾音；不发 listen start 再说一次
    wait_until("空识别收尾并重新进入自动拾音", || {
        let status = server.status();
        status
            .events
            .iter()
            .any(|event| event.text.contains("没有识别出文字"))
            && status.sessions.iter().any(|s| s.state == "listening")
    });
    send_audio(&mut device, 1, &uplink(&pcm));
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec!["听:开始", "tts:start", "句:好的。", "tts:stop"]
    );
    assert_eq!(fakes.asr.heard.lock().unwrap().len(), 2);
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|event| event.text.contains("没有识别出文字"))
    );
}

#[test]
fn wake_word_gets_cached_greeting_then_listens() {
    let (server, registry, fakes) =
        start_chat(FakeLlm::default(), &["开灯"], Duration::from_secs(120));
    let mut device = chat_device(&server, &registry, 1);
    for round in 0..2 {
        // 固件：检测到唤醒词后先发 detect，紧接着发 listen start（自动模式）
        send_json(
            &mut device,
            r#"{"type":"listen","state":"detect","text":"你好小智"}"#,
        );
        send_json(
            &mut device,
            r#"{"type":"listen","state":"start","mode":"auto"}"#,
        );
        assert_eq!(
            texts(&collect_items(&mut device)),
            vec!["tts:start", "句:我在", "tts:stop"],
            "第 {round} 次唤醒"
        );
    }
    assert_eq!(
        fakes
            .tts
            .said
            .lock()
            .unwrap()
            .iter()
            .filter(|text| *text == "我在")
            .count(),
        1,
        "问候语只合成一次"
    );
    // 问候播完后已在拾音：直接说话即可
    let mut pcm = tone(UP, 300.0, 600, 8000.0);
    pcm.extend(silence(UP, 600));
    send_audio(&mut device, 1, &uplink(&pcm));
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec!["听:开灯", "tts:start", "句:好的。", "tts:stop"]
    );
}

#[test]
fn idle_session_says_goodbye_then_closes() {
    let (server, registry, _fakes) =
        start_chat(FakeLlm::default(), &[], Duration::from_millis(800));
    let mut device = chat_device(&server, &registry, 1);
    let started = Instant::now();
    let goodbye = ConversationSettings::default().goodbye;
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "tts:start".to_owned(),
            format!("句:{goodbye}"),
            "tts:stop".into()
        ]
    );
    assert!(started.elapsed() >= Duration::from_millis(700));
    expect_closed(&mut device);
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|event| event.text.contains("没有对话，已说再见"))
    );
}

/// n146 回归：WebSocket 唤醒后的正常自动模式语音对话，分别经 fast_exit（“再见”）与大模型 `end_conversation` 工具退出，
/// 均严格按 stt → tts start → 句字幕/音频帧 → tts stop → 关连接收尾，服务端会话清空。
#[test]
fn ws_awake_normal_voice_exit_via_fast_exit_and_end_conversation_closes_cleanly() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([Round::Reply {
            deltas: vec![],
            calls: vec![ToolCall::new(
                "exit-1",
                "end_conversation",
                r#"{"farewell":"好的，有需要再叫我。"}"#,
            )],
            delay_ms: 0,
        }])),
        ..Default::default()
    };
    let (server, registry, fakes) =
        start_chat(llm, &["再见", "我先去忙了"], Duration::from_secs(60));
    let goodbye = ConversationSettings::default().goodbye;

    // 1. fast_exit：唤醒后自动拾音模式说“再见”
    let mut dev1 = chat_device(&server, &registry, 1);
    send_json(
        &mut dev1,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut pcm = tone(UP, 300.0, 500, 8000.0);
    pcm.extend(silence(UP, 600));
    send_audio(&mut dev1, 1, &uplink(&pcm));
    let items1 = collect_items(&mut dev1);
    assert!(
        items1.iter().any(|i| matches!(i, Item::Frame)),
        "fast_exit 须播报再见音频"
    );
    assert_eq!(
        texts(&items1),
        vec![
            "听:再见".to_owned(),
            "tts:start".into(),
            format!("句:{goodbye}"),
            "tts:stop".into()
        ]
    );
    expect_closed(&mut dev1);
    wait_until("WS fast_exit 会话已清理", || {
        server.status().sessions.is_empty()
    });
    assert!(fakes.llm.seen.lock().unwrap().is_empty());

    // 2. end_conversation 工具：再次唤醒后说非固定退出词，由大模型调用 end_conversation
    let mut dev2 = chat_device(&server, &registry, 1);
    send_json(
        &mut dev2,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    send_audio(&mut dev2, 1, &uplink(&pcm));
    let items2 = collect_items(&mut dev2);
    assert!(
        items2.iter().any(|i| matches!(i, Item::Frame)),
        "end_conversation 须播报道别音频"
    );
    assert_eq!(
        texts(&items2),
        vec![
            "听:我先去忙了".to_owned(),
            "tts:start".into(),
            "句:好的，有需要再叫我。".into(),
            "tts:stop".into()
        ]
    );
    expect_closed(&mut dev2);
    wait_until("WS end_conversation 会话已清理", || {
        server.status().sessions.is_empty()
    });
}

#[tokio::test]
async fn n162_llm_8s_first_token_timeout_switches_to_fallback_or_speaks_plain_notice_and_ends_failed()
 {
    use crate::conversation::{LLM_SLOW_NO_REPLY, TurnEvent, TurnInput, spawn_turn};
    use moss_voice_providers::openai::{LLM_FIRST_TOKEN_TIMEOUT, llm_first_token_timeout_error};
    use std::sync::atomic::{AtomicUsize, Ordering};

    assert_eq!(
        ConversationSettings::default().llm_first_token_timeout,
        Duration::from_secs(8)
    );
    assert_eq!(
        llm_first_token_timeout_error(LLM_FIRST_TOKEN_TIMEOUT).message,
        "大模型 8 秒没回应"
    );

    struct HungLlm {
        calls: AtomicUsize,
    }
    impl Llm for HungLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            _: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                tokio::time::sleep(Duration::from_secs(5)).await;
                Ok(LlmReply {
                    text: "不该等到这里".into(),
                    tool_calls: Vec::new(),
                    usage: None,
                })
            })
        }
    }

    struct NamedBackupLlm {
        calls: AtomicUsize,
    }
    impl Llm for NamedBackupLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                let text = "备用模型接手回答。";
                let _ = deltas.send(text.into());
                Ok(LlmReply {
                    text: text.into(),
                    tool_calls: Vec::new(),
                    usage: None,
                })
            })
        }
        fn model_name(&self) -> Option<String> {
            Some("backup-qwen".into())
        }
    }

    let ctx = ToolContext {
        device_id: "d-n162".into(),
        session_id: "s-n162".into(),
        requested_at: std::time::Instant::now(),
    };
    let fast_settings = ConversationSettings {
        llm_first_token_timeout: Duration::from_millis(100),
        ..ConversationSettings::default()
    };

    // 1. 有备用大模型：主模型首字超时 -> 警告写明“没回应”并切到备用模型重试一次，本轮正常回答
    let primary = Arc::new(HungLlm {
        calls: AtomicUsize::new(0),
    });
    let backup = Arc::new(NamedBackupLlm {
        calls: AtomicUsize::new(0),
    });
    let conv_with_fb = Arc::new(
        Conversation::new(
            Arc::new(FakeAsr {
                replies: Mutex::new(VecDeque::from([Ok("刻一块木牌".into())])),
                ..Default::default()
            }),
            primary.clone(),
            Arc::new(FakeTts::default()),
            Arc::new(FakeTools::default()),
            fast_settings.clone(),
        )
        .with_fallback_llm(backup.clone()),
    );
    let (h1, mut rx1) = spawn_turn(
        conv_with_fb,
        ctx.clone(),
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![],
        None,
    );
    let mut warnings1 = Vec::new();
    let mut spoken1 = Vec::new();
    let mut marked_failed1 = false;
    while let Some(ev) = rx1.recv().await {
        match ev {
            TurnEvent::Warning(err) => warnings1.push(err.message),
            TurnEvent::Speech { text, .. } => spoken1.push(text),
            TurnEvent::MarkTurnFailed => marked_failed1 = true,
            _ => {}
        }
    }
    h1.await.unwrap();
    assert_eq!(primary.calls.load(Ordering::SeqCst), 1);
    assert_eq!(backup.calls.load(Ordering::SeqCst), 1);
    assert!(!marked_failed1, "备用模型重试成功时本轮不应标失败");
    assert_eq!(spoken1, vec!["备用模型接手回答。"]);
    assert!(
        warnings1
            .iter()
            .any(|w| w.contains("没回应") && w.contains("backup-qwen")),
        "警告须写明没回应与备用模型名：{warnings1:?}"
    );

    // 2. 无备用大模型：首字超时 -> 诊断错误写清“没回应”，小智播大白话，标记失败并收尾
    let primary2 = Arc::new(HungLlm {
        calls: AtomicUsize::new(0),
    });
    let conv_no_fb = Arc::new(Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("帮我想个词".into())])),
            ..Default::default()
        }),
        primary2.clone(),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
        fast_settings.clone(),
    ));
    let (h2, mut rx2) = spawn_turn(
        conv_no_fb,
        ctx.clone(),
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![],
        None,
    );
    let mut errors2 = Vec::new();
    let mut spoken2 = Vec::new();
    let mut marked_failed2 = false;
    let mut done_msgs2 = None;
    while let Some(ev) = rx2.recv().await {
        match ev {
            TurnEvent::Failed(err) => errors2.push(err.message),
            TurnEvent::Speech { text, .. } => spoken2.push(text),
            TurnEvent::MarkTurnFailed => marked_failed2 = true,
            TurnEvent::Done { messages, close } => {
                assert!(!close);
                done_msgs2 = Some(messages);
            }
            _ => {}
        }
    }
    h2.await.unwrap();
    assert!(marked_failed2, "无兜底首个输出超时须标记本轮失败");
    assert_eq!(errors2, vec!["大模型 100 ms 没回应".to_owned()]);
    assert_eq!(spoken2.len(), 1, "{spoken2:?}");
    assert!(
        LLM_SLOW_NO_REPLY.contains(&spoken2[0].as_str()),
        "{spoken2:?}"
    );
    assert_eq!(
        done_msgs2,
        Some(Vec::new()),
        "0 输出超时收尾不向历史塞入未回答的用户问句"
    );

    // 3. 推理模型先吐 <think> 思考超 280ms（> 100ms 上限）再出正文：首个思考块即解除上限，不切兜底也不播思考内容
    struct ThinkingFirstLlm;
    impl Llm for ThinkingFirstLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            Box::pin(async move {
                let _ = deltas.send("<think>先推理十几秒".into());
                tokio::time::sleep(Duration::from_millis(280)).await;
                let _ = deltas.send("</think>思考完的正文。".into());
                Ok(LlmReply {
                    text: "<think>先推理十几秒</think>思考完的正文。".into(),
                    tool_calls: Vec::new(),
                    usage: None,
                })
            })
        }
    }
    let backup3 = Arc::new(NamedBackupLlm {
        calls: AtomicUsize::new(0),
    });
    let conv_think = Arc::new(
        Conversation::new(
            Arc::new(FakeAsr {
                replies: Mutex::new(VecDeque::from([Ok("怎么调功率".into())])),
                ..Default::default()
            }),
            Arc::new(ThinkingFirstLlm),
            Arc::new(FakeTts::default()),
            Arc::new(FakeTools::default()),
            fast_settings,
        )
        .with_fallback_llm(backup3.clone()),
    );
    let (h3, mut rx3) = spawn_turn(
        conv_think,
        ctx,
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![],
        None,
    );
    let mut spoken3 = Vec::new();
    let mut marked_failed3 = false;
    while let Some(ev) = rx3.recv().await {
        match ev {
            TurnEvent::Speech { text, .. } => spoken3.push(text),
            TurnEvent::MarkTurnFailed | TurnEvent::Failed(_) => marked_failed3 = true,
            _ => {}
        }
    }
    h3.await.unwrap();
    assert_eq!(
        backup3.calls.load(Ordering::SeqCst),
        0,
        "推理思考中模型有输出，不得误切备用模型"
    );
    assert!(!marked_failed3, "推理思考中不应触发 8 秒无输出失败");
    assert_eq!(spoken3, vec!["思考完的正文。".to_owned()]);

    // 4. P0 隐私门禁：本轮历史含照片附件时，主模型首字超时绝不把照片跨来源转发给备用云端模型
    let primary4 = Arc::new(HungLlm {
        calls: AtomicUsize::new(0),
    });
    let backup4 = Arc::new(NamedBackupLlm {
        calls: AtomicUsize::new(0),
    });
    let conv_photo = Arc::new(
        Conversation::new(
            Arc::new(FakeAsr {
                replies: Mutex::new(VecDeque::from([Ok("这张图是什么材质".into())])),
                ..Default::default()
            }),
            primary4.clone(),
            Arc::new(FakeTts::default()),
            Arc::new(FakeTools::default()),
            ConversationSettings {
                llm_first_token_timeout: Duration::from_millis(80),
                ..ConversationSettings::default()
            },
        )
        .with_fallback_llm(backup4.clone()),
    );
    let mut photo_msg = moss_voice_providers::ChatMessage::user("照片上下文");
    photo_msg
        .images
        .push("data:image/jpeg;base64,/9j/4AAQ".into());
    let (h4, mut rx4) = spawn_turn(
        conv_photo,
        ToolContext {
            device_id: "dev-photo-privacy".into(),
            session_id: "s-photo-privacy".into(),
            requested_at: std::time::Instant::now(),
        },
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![photo_msg],
        None,
    );
    let mut warnings4 = Vec::new();
    while let Some(ev) = rx4.recv().await {
        if let TurnEvent::Warning(err) = ev {
            warnings4.push(err.message);
        }
    }
    h4.await.unwrap();
    assert_eq!(primary4.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        backup4.calls.load(Ordering::SeqCst),
        0,
        "含照片的历史消息超时时严禁跨来源转发给备用云端模型"
    );
    assert!(
        warnings4
            .iter()
            .any(|w| w.contains("照片") && w.contains("不向备用")),
        "应提示因隐私门禁未切备用模型：{warnings4:?}"
    );

    // 5) keep_in_history() 为 false 时，Turn::answer 在发往大模型前剥离历史图片并发出 StripHistoryImages 事件
    struct CapturingLlm {
        saw_images: Arc<std::sync::atomic::AtomicBool>,
    }
    impl Llm for CapturingLlm {
        fn chat<'a>(
            &'a self,
            messages: &'a [ChatMessage],
            _: &'a [ToolSpec],
            delta: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            if messages.iter().any(|m| !m.images.is_empty()) {
                self.saw_images.store(true, Ordering::SeqCst);
            }
            Box::pin(async move {
                let _ = delta.send("收到。".into());
                Ok(LlmReply {
                    text: "收到。".into(),
                    ..LlmReply::default()
                })
            })
        }
    }
    struct DenyKeepHistoryVision;
    impl crate::vision::VisionFactory for DenyKeepHistoryVision {
        fn ready(&self) -> bool {
            false
        }
        fn open(&self) -> Option<crate::vision::VisionSession> {
            None
        }
        fn still_current(&self, _: u64) -> bool {
            false
        }
        fn keep_in_history(&self) -> bool {
            false
        }
    }
    let saw_images = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let conv_strip = Arc::new(Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("刚才那张图怎么样".into())])),
            ..Default::default()
        }),
        Arc::new(CapturingLlm {
            saw_images: saw_images.clone(),
        }),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
        ConversationSettings::default(),
    ));
    let mut old_photo = moss_voice_providers::ChatMessage::user("旧照片");
    old_photo
        .images
        .push("data:image/jpeg;base64,/9j/4AAQ".into());
    let tts_b = conv_strip.snapshot_tts();
    let pipe_b = conv_strip.snapshot_pipeline();
    let (h5, mut rx5) = crate::conversation::spawn_turn_traced(
        conv_strip,
        tts_b,
        pipe_b,
        ToolContext {
            device_id: "dev-strip".into(),
            session_id: "s-strip".into(),
            requested_at: std::time::Instant::now(),
        },
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![old_photo],
        None,
        None,
        None,
        None,
        false,
        None,
        Arc::new(crate::conversation::TtsPrefetchGate::default()),
        None,
        None,
        None,
        Some(Arc::new(DenyKeepHistoryVision)),
    );
    let mut saw_strip_event = false;
    while let Some(ev) = rx5.recv().await {
        if matches!(ev, TurnEvent::StripHistoryImages) {
            saw_strip_event = true;
        }
    }
    h5.await.unwrap();
    assert!(
        !saw_images.load(Ordering::SeqCst),
        "keep_in_history() 为 false 时严禁将历史照片送入大模型"
    );
    assert!(
        saw_strip_event,
        "keep_in_history() 拒绝时应向会话发出 StripHistoryImages 就地清理本地缓存"
    );
}

#[test]
fn n162_session_records_failed_outcome_when_llm_first_token_times_out() {
    struct StallLlm;
    impl Llm for StallLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            _: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            Box::pin(async move {
                tokio::time::sleep(Duration::from_secs(5)).await;
                Ok(LlmReply::default())
            })
        }
    }

    let conversation = Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("今天刻什么".into())])),
            ..Default::default()
        }),
        Arc::new(StallLlm),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
        ConversationSettings {
            llm_first_token_timeout: Duration::from_millis(120),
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
            idle_timeout: Duration::from_secs(120),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    server.set_debug_enabled(true);
    let mut device = chat_device(&server, &registry, 1);

    speak_manual(&mut device, 1, 600);
    let items = collect_items(&mut device);
    let line_texts = texts(&items);
    assert_eq!(
        line_texts.first().map(String::as_str),
        Some("听:今天刻什么")
    );
    assert_eq!(line_texts.last().map(String::as_str), Some("tts:stop"));
    let spoken: String = line_texts
        .iter()
        .filter_map(|s| s.strip_prefix("句:"))
        .collect();
    assert!(
        crate::conversation::LLM_SLOW_NO_REPLY.contains(&spoken.as_str()),
        "{spoken}"
    );

    wait_until("对话记录与计时落盘为 failed", || {
        let st = server.status();
        st.timings.iter().any(|t| t.outcome == "failed")
            && st
                .debug_traces
                .iter()
                .any(|t| t.raw_asr == "今天刻什么" && t.outcome == "failed")
    });
    let st = server.status();
    let timing = st.timings.iter().find(|t| t.outcome == "failed").unwrap();
    assert_eq!(
        timing.voice_to_voice_ms, None,
        "失败轮次不得计入说完到出声速度统计"
    );
    assert!(
        st.events
            .iter()
            .any(|ev| ev.level == crate::EventLevel::Error && ev.text.contains("没回应")),
        "诊断事件须记录没回应错误：{:?}",
        st.events
    );
}

#[test]
fn n162_session_plays_wait_cue_and_hot_toggles_without_polluting_spoken_or_voice_to_voice_ms() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            Round::Reply {
                deltas: vec!["叫晨光吧。"],
                calls: Vec::new(),
                delay_ms: 360,
            },
            Round::Reply {
                deltas: vec!["叫星河吧。"],
                calls: Vec::new(),
                delay_ms: 360,
            },
        ])),
        ..Default::default()
    };
    let conversation = Arc::new(Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([
                Ok("想个名字".into()),
                Ok("再想一个".into()),
            ])),
            ..Default::default()
        }),
        Arc::new(llm),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
        ConversationSettings {
            wait_cue_style: crate::conversation::WaitCueStyle::Voice,
            wait_cue_delay: Duration::from_millis(100),
            ..ConversationSettings::default()
        },
    ));
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(conversation.clone()),
            idle_timeout: Duration::from_secs(120),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    server.prewarm_speech_cache();
    wait_until("固定话术预热就绪", || {
        crate::conversation::THINKING_WAIT_CUE
            .iter()
            .all(|cue| conversation.cached_speech_if_ready(cue).is_some())
    });
    server.set_debug_enabled(true);
    let mut device = chat_device(&server, &registry, 1);

    speak_manual(&mut device, 1, 600);
    let items1 = collect_items(&mut device);
    let t1 = texts(&items1);
    assert_eq!(t1.len(), 5, "{t1:?}");
    assert_eq!(t1[0], "听:想个名字");
    assert_eq!(t1[1], "tts:start");
    let wait_line1 = t1[2].strip_prefix("句:").expect("wait cue sentence");
    assert!(
        crate::conversation::THINKING_WAIT_CUE.contains(&wait_line1),
        "等待提示语须属于 THINKING_WAIT_CUE 组：{t1:?}"
    );
    assert_eq!(t1[3], "句:叫晨光吧。");
    assert_eq!(t1[4], "tts:stop");
    wait_until("首轮对话记录落盘", || {
        server
            .status()
            .debug_traces
            .iter()
            .any(|t| t.raw_asr == "想个名字")
    });
    let st1 = server.status();
    let trace1 = st1
        .debug_traces
        .iter()
        .find(|t| t.raw_asr == "想个名字")
        .unwrap();
    assert_eq!(
        trace1.spoken, "叫晨光吧。",
        "等待提示语不得混入对话记录 spoken"
    );
    assert!(
        trace1.voice_to_voice_ms.is_some_and(|ms| ms >= 300),
        "说完到出声耗时须以正式回复首帧为准，不被 100ms 等待提示语压低：{:?}",
        trace1.voice_to_voice_ms
    );

    // 热关闭开关立即生效，无需重启服务
    server.set_wait_cue_enabled(false);
    speak_manual(&mut device, 1, 600);
    let items2 = collect_items(&mut device);
    assert_eq!(
        texts(&items2),
        vec!["听:再想一个", "tts:start", "句:叫星河吧。", "tts:stop"]
    );
}

#[tokio::test]
async fn n162_wait_cue_plays_once_after_turn_gate_release_never_when_abandoned_or_with_tool_filler_and_hot_switches()
 {
    use crate::conversation::{
        SLOW_QUERY_FILLER, THINKING_WAIT_CUE, ToolLatch, TurnEvent, TurnGate, TurnInput,
        WaitCueStyle, spawn_turn_gated,
    };

    assert!(ConversationSettings::default().wait_cue);
    assert_eq!(
        ConversationSettings::default().wait_cue_style,
        WaitCueStyle::Tone
    );
    assert_eq!(
        ConversationSettings::default().wait_cue_delay,
        Duration::from_secs(3)
    );

    struct ScriptedSlowLlm {
        script: Mutex<VecDeque<(Duration, Vec<ToolCall>, &'static str)>>,
    }
    impl Llm for ScriptedSlowLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            let (delay, tool_calls, text) =
                self.script
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or((Duration::ZERO, Vec::new(), ""));
            Box::pin(async move {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                if !text.is_empty() {
                    let _ = deltas.send(text.into());
                }
                Ok(LlmReply {
                    text: text.into(),
                    tool_calls,
                    usage: None,
                })
            })
        }
    }

    struct SlowSearchAndCheckTools;
    impl ToolExecutor for SlowSearchAndCheckTools {
        fn tools(&self) -> Vec<ToolSpec> {
            vec![
                ToolSpec {
                    name: "web_search".into(),
                    description: "联网搜索".into(),
                    parameters: serde_json::json!({"type": "object"}),
                },
                ToolSpec {
                    name: "check_laser_connection_tool".into(),
                    description: "检查机器连接".into(),
                    parameters: serde_json::json!({"type": "object"}),
                },
            ]
        }
        fn call<'a>(
            &'a self,
            _: &'a ToolContext,
            name: &'a str,
            _: &'a str,
        ) -> BoxFuture<'a, ToolOutcome> {
            let sleep_dur = if name == "web_search" {
                Duration::from_millis(1650)
            } else {
                Duration::from_millis(80)
            };
            Box::pin(async move {
                tokio::time::sleep(sleep_dur).await;
                ToolOutcome::Reply("工具完成".into())
            })
        }
    }

    let tts = Arc::new(FakeTts::default());
    let llm = Arc::new(ScriptedSlowLlm {
        script: Mutex::new(VecDeque::from([
            // 轮次 1（抢跑未放行 -> 被作废）：慢 1s
            (Duration::from_secs(1), Vec::new(), "作废轮回答"),
            // 轮次 2（抢跑 120ms 后放行，总计 460ms，放行后 340ms > 160ms）：播一次“稍等”
            (Duration::from_millis(460), Vec::new(), "真正回答。"),
            // 轮次 4（260ms > 160ms 才返回慢工具调用）：160ms 已播“稍等”，后续工具不再叠播垫音
            (
                Duration::from_millis(260),
                vec![ToolCall::new("c-chk", "check_laser_connection_tool", "{}")],
                "",
            ),
            (Duration::from_millis(20), Vec::new(), "检查完回答。"),
            // 轮次 5（静音待机 device_silent=true）：慢 320ms > 160ms 也不播提示语
            (Duration::from_millis(320), Vec::new(), "静音文字回答。"),
            // 轮次 6（热关闭开关 set_wait_cue_enabled(false)）：慢 320ms > 160ms 不播提示语
            (Duration::from_millis(320), Vec::new(), "关掉开关后的回答。"),
        ])),
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("半句话".into()),
            Ok("请帮我想一想".into()),
            Ok("看下机器".into()),
            Ok("关掉提示语后问一句".into()),
        ])),
        ..Default::default()
    });
    let conversation = Arc::new(Conversation::new(
        asr,
        llm,
        tts.clone(),
        Arc::new(SlowSearchAndCheckTools),
        ConversationSettings {
            wait_cue_style: WaitCueStyle::Voice,
            wait_cue_delay: Duration::from_millis(160),
            ..ConversationSettings::default()
        },
    ));
    let _ = conversation.prewarm_cache().await;
    let synth_before = tts.said.lock().unwrap().len();
    assert!(
        THINKING_WAIT_CUE
            .iter()
            .all(|cue| conversation.cached_speech_if_ready(cue).is_some()),
        "预热后缓存中须已有全部 THINKING_WAIT_CUE 说法"
    );

    let ctx = ToolContext {
        device_id: "d-cue".into(),
        session_id: "s-cue".into(),
        requested_at: std::time::Instant::now(),
    };
    let mk_gate = |released: bool| {
        let (tx, rx) = tokio::sync::watch::channel(released);
        let latch = Arc::new(ToolLatch::default());
        (
            tx,
            latch.clone(),
            TurnGate {
                release: rx,
                tool_latch: latch,
                speculative: !released,
                hold_llm: false,
                fresh_history: Arc::new(Mutex::new(None)),
                allow_silent: false,
                allow_background: false,
                command_hint: Arc::new(Mutex::new(None)),
                command_hint_until: None,
                far_field_reference_peak: None,
            },
        )
    };

    // 1. 抢先生成尚未放行（已过 340ms > 2 × 160ms）绝不播；被作废后也绝不播
    let (tx1, latch1, gate1) = mk_gate(false);
    let (h1, mut rx1) = spawn_turn_gated(
        conversation.clone(),
        ctx.clone(),
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![],
        None,
        None,
        Some(gate1),
    );
    tokio::time::sleep(Duration::from_millis(340)).await;
    while let Ok(ev) = rx1.try_recv() {
        assert!(
            !matches!(ev, TurnEvent::WaitCue { .. }),
            "TurnGate 放行前严禁播等待提示语：{ev:?}"
        );
    }
    assert!(latch1.try_abandon());
    drop(tx1);
    h1.abort();
    let _ = h1.await;
    while let Ok(ev) = rx1.try_recv() {
        assert!(
            !matches!(ev, TurnEvent::WaitCue { .. }),
            "被作废轮次严禁播等待提示语：{ev:?}"
        );
    }

    // 2. 抢跑 120ms 后放行：放行后 60ms 仍未播，满 160ms 播一次且仅播一次，不发起新 TTS 合成，不写入历史
    let (tx2, _latch2, gate2) = mk_gate(false);
    let (h2, mut rx2) = spawn_turn_gated(
        conversation.clone(),
        ctx.clone(),
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![],
        None,
        None,
        Some(gate2),
    );
    tokio::time::sleep(Duration::from_millis(120)).await;
    tx2.send(true).unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    while let Ok(ev) = rx2.try_recv() {
        assert!(
            !matches!(ev, TurnEvent::WaitCue { .. }),
            "放行后未到阈值不应提前播：{ev:?}"
        );
    }
    let mut cues2 = Vec::new();
    let mut speeches2 = Vec::new();
    let mut done2 = Vec::new();
    while let Some(ev) = rx2.recv().await {
        match ev {
            TurnEvent::WaitCue { text, .. } => cues2.push(text),
            TurnEvent::Speech { text, .. } => speeches2.push(text),
            TurnEvent::Done { messages, .. } => done2 = messages,
            _ => {}
        }
    }
    h2.await.unwrap();
    assert_eq!(cues2.len(), 1, "每轮最多播一次：{cues2:?}");
    let cue2_text = cues2[0].as_deref().expect("voice wait cue");
    assert!(
        THINKING_WAIT_CUE.contains(&cue2_text),
        "提示语须属于 THINKING_WAIT_CUE：{cues2:?}"
    );
    assert_eq!(speeches2, vec!["真正回答。".to_owned()]);
    assert_eq!(
        tts.said.lock().unwrap().len() - synth_before,
        1,
        "提示语必须直接命中预合成缓存，只为正式回答调用一次 TTS"
    );
    assert!(
        done2.iter().all(|m| !m
            .content
            .as_deref()
            .is_some_and(|c| THINKING_WAIT_CUE.contains(&c))),
        "提示语不写入对话历史：{done2:?}"
    );

    // 3. 真实 3s 默认阈值下：已播慢工具提示语（慢查询垫音在 ~1.03s 播出，整轮持续 ~3.18s > 3s）时，3s 到期也不再重复播等待提示
    let prod_conv = Arc::new(Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("查今天天气".into())])),
            ..Default::default()
        }),
        Arc::new(ScriptedSlowLlm {
            script: Mutex::new(VecDeque::from([
                (
                    Duration::from_millis(30),
                    vec![ToolCall::new("c-s1", "web_search", "{}")],
                    "",
                ),
                (Duration::from_millis(1500), Vec::new(), "查完回答。"),
            ])),
        }),
        Arc::new(FakeTts::default()),
        Arc::new(SlowSearchAndCheckTools),
        ConversationSettings::default(),
    ));
    let _ = prod_conv.prewarm_cache().await;
    let (_tx3, _latch3, gate3) = mk_gate(true);
    let (h3, mut rx3) = spawn_turn_gated(
        prod_conv,
        ctx.clone(),
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![],
        None,
        None,
        Some(gate3),
    );
    let mut cues3 = Vec::new();
    let mut speeches3 = Vec::new();
    while let Some(ev) = rx3.recv().await {
        match ev {
            TurnEvent::WaitCue { text, .. } => cues3.push(text),
            TurnEvent::Speech { text, .. } => speeches3.push(text),
            _ => {}
        }
    }
    h3.await.unwrap();
    assert!(cues3.is_empty(), "已播工具提示语时不再播等待提示语");
    assert_eq!(speeches3.len(), 2, "{speeches3:?}");
    assert!(
        SLOW_QUERY_FILLER.contains(&speeches3[0].as_str()),
        "{speeches3:?}"
    );
    assert_eq!(speeches3[1], "查完回答。");

    // 4. 反向互斥：已播过等待提示语后，后续触发慢工具不再叠播工具垫音；且同会话不与上一轮重复
    let (_tx4, _latch4, gate4) = mk_gate(true);
    let (h4, mut rx4) = spawn_turn_gated(
        conversation.clone(),
        ctx.clone(),
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![],
        None,
        None,
        Some(gate4),
    );
    let mut cues4 = Vec::new();
    let mut speeches4 = Vec::new();
    while let Some(ev) = rx4.recv().await {
        match ev {
            TurnEvent::WaitCue { text, .. } => cues4.push(text),
            TurnEvent::Speech { text, .. } => speeches4.push(text),
            _ => {}
        }
    }
    h4.await.unwrap();
    assert_eq!(cues4.len(), 1, "{cues4:?}");
    let cue4_text = cues4[0].as_deref().expect("voice wait cue");
    assert!(
        THINKING_WAIT_CUE.contains(&cue4_text),
        "提示语须属于 THINKING_WAIT_CUE：{cues4:?}"
    );
    assert_ne!(cue2_text, cue4_text, "同一会话内连续两次等待提示语不得重复");
    assert_eq!(
        speeches4,
        vec!["检查完回答。".to_owned()],
        "已播等待提示语后不再叠播慢工具垫音"
    );

    // 5. 静音待机（device_silent=true）与热关闭开关（set_wait_cue_enabled(false)）均不播
    let (h5, mut rx5) = spawn_turn_gated(
        conversation.clone(),
        ctx.clone(),
        TurnInput::Text {
            text: "静音测试".into(),
            simulated: true,
            device_silent: true,
        },
        vec![],
        None,
        None,
        None,
    );
    while let Some(ev) = rx5.recv().await {
        assert!(
            !matches!(ev, TurnEvent::WaitCue { .. }),
            "静音待机时不播等待提示语"
        );
    }
    h5.await.unwrap();

    conversation.set_wait_cue_enabled(false);
    let (_tx6, _latch6, gate6) = mk_gate(true);
    let (h6, mut rx6) = spawn_turn_gated(
        conversation.clone(),
        ctx,
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        vec![],
        None,
        None,
        Some(gate6),
    );
    while let Some(ev) = rx6.recv().await {
        assert!(
            !matches!(ev, TurnEvent::WaitCue { .. }),
            "热关闭开关后立即不播等待提示语"
        );
    }
    h6.await.unwrap();
}

#[tokio::test]
async fn n177_wait_cue_watches_visible_text_with_grace_window_and_ignores_thinking_only_deltas() {
    use crate::conversation::{
        THINKING_WAIT_CUE, THINKING_WAIT_CUE_GRACE, ToolLatch, TurnEvent, TurnGate, TurnInput,
        WaitCueStyle, spawn_turn_gated,
    };

    assert!(THINKING_WAIT_CUE.contains(&"我想想") && THINKING_WAIT_CUE.len() >= 3);
    assert_eq!(
        ConversationSettings::default().wait_cue_grace,
        THINKING_WAIT_CUE_GRACE
    );
    assert_eq!(THINKING_WAIT_CUE_GRACE, Duration::from_secs(1));

    struct ChunkedScriptLlm {
        script: Mutex<VecDeque<(Vec<(Duration, &'static str)>, Vec<ToolCall>)>>,
    }
    impl Llm for ChunkedScriptLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            let (chunks, tool_calls) = self.script.lock().unwrap().pop_front().unwrap_or_default();
            Box::pin(async move {
                let mut full = String::new();
                for (wait, piece) in chunks {
                    if !wait.is_zero() {
                        tokio::time::sleep(wait).await;
                    }
                    if !piece.is_empty() {
                        full.push_str(piece);
                        let _ = deltas.send(piece.to_owned());
                    }
                }
                Ok(LlmReply {
                    text: full,
                    tool_calls,
                    usage: None,
                })
            })
        }
    }

    struct DelayedTts {
        armed: std::sync::atomic::AtomicBool,
        delays: Mutex<VecDeque<Duration>>,
    }
    impl Tts for DelayedTts {
        fn synthesize<'a>(&'a self, _text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
            let delay = if self.armed.load(std::sync::atomic::Ordering::Acquire) {
                self.delays
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(Duration::ZERO)
            } else {
                Duration::ZERO
            };
            Box::pin(async move {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                Ok(Pcm {
                    samples: tone(16_000, 300.0, 240, 6000.0),
                    sample_rate: 16_000,
                })
            })
        }
    }

    // 阈值 delay = 160ms，宽限 grace = 200ms（合计 360ms）
    let delay = Duration::from_millis(160);
    let grace = Duration::from_millis(200);

    let llm = Arc::new(ChunkedScriptLlm {
        script: Mutex::new(VecDeque::from([
            // 用例 1：60ms (< 160ms) 开始吐正文，TTS 合成耗 150ms（210ms > 160ms 但 < 360ms 宽限内出声）→ 不播提示语
            (
                vec![(Duration::from_millis(60), "第一句已经在合成了。")],
                Vec::new(),
            ),
            // 用例 2：60ms (< 160ms) 开始吐正文，TTS 合成耗 420ms（480ms > 360ms 宽限到期仍未出声）→ 在阈值+宽限处播一次
            (
                vec![(Duration::from_millis(60), "合成比较慢的回答。")],
                Vec::new(),
            ),
            // 用例 3：320ms (> 160ms) 才吐出首个正文 → 在 160ms 阈值立即播一次，不等宽限
            (
                vec![(Duration::from_millis(320), "慢一点才出字的回答。")],
                Vec::new(),
            ),
            // 用例 4a：阈值前只吐 <think>...</think> 与空白（40ms + 40ms = 80ms < 160ms），正文到 320ms 才开始 → 视为文字未开始，在 160ms 阈值立即播
            (
                vec![
                    (Duration::from_millis(40), "<think>先推理材料与厚度"),
                    (Duration::from_millis(40), "再核对速度</think>\n\n"),
                    (Duration::from_millis(240), "建议功率八十。"),
                ],
                Vec::new(),
            ),
            // 用例 4b：模拟 reasoning/tool_calls 流（无可见正文进入 deltas，320ms 后返回快速工具调用）→ 视为文字未开始，在 160ms 阈值立即播
            (
                vec![(Duration::from_millis(320), "")],
                vec![ToolCall::new("c-fast", "fast_noop", "{}")],
            ),
            (
                vec![(Duration::from_millis(10), "工具后回答。")],
                Vec::new(),
            ),
        ])),
    });
    let tts = Arc::new(DelayedTts {
        armed: std::sync::atomic::AtomicBool::new(false),
        delays: Mutex::new(VecDeque::from([
            Duration::from_millis(150), // 用例 1 正式回答合成耗时
            Duration::from_millis(420), // 用例 2 正式回答合成耗时
            Duration::ZERO,             // 用例 3
            Duration::ZERO,             // 用例 4a
            Duration::ZERO,             // 用例 4b
        ])),
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("第一问".into()),
            Ok("第二问".into()),
            Ok("第三问".into()),
            Ok("第四问".into()),
            Ok("第五问".into()),
        ])),
        ..Default::default()
    });
    let conversation = Arc::new(Conversation::new(
        asr,
        llm,
        tts.clone(),
        Arc::new(FakeTools::default()),
        ConversationSettings {
            wait_cue_style: WaitCueStyle::Voice,
            wait_cue_delay: delay,
            wait_cue_grace: grace,
            ..ConversationSettings::default()
        },
    ));
    let _ = conversation.prewarm_cache().await;
    assert!(
        THINKING_WAIT_CUE
            .iter()
            .all(|cue| conversation.cached_speech_if_ready(cue).is_some()),
        "预热缓存须包含全部 THINKING_WAIT_CUE 说法"
    );
    tts.armed.store(true, std::sync::atomic::Ordering::Release);

    let ctx = ToolContext {
        device_id: "d-n177".into(),
        session_id: "s-n177".into(),
        requested_at: std::time::Instant::now(),
    };
    let run_one = || async {
        let (_tx, rx) = tokio::sync::watch::channel(true);
        let gate = TurnGate {
            release: rx,
            tool_latch: Arc::new(ToolLatch::default()),
            speculative: false,
            hold_llm: false,
            fresh_history: Arc::new(Mutex::new(None)),
            allow_silent: false,
            allow_background: false,
            command_hint: Arc::new(Mutex::new(None)),
            command_hint_until: None,
            far_field_reference_peak: None,
        };
        let t0 = std::time::Instant::now();
        let (handle, mut events) = spawn_turn_gated(
            conversation.clone(),
            ctx.clone(),
            TurnInput::Utterance {
                pcm: vec![800; 960],
                sample_rate: UP,
                stream: None,
            },
            vec![],
            None,
            None,
            Some(gate),
        );
        let mut cues: Vec<(Option<String>, Duration)> = Vec::new();
        let mut speeches: Vec<(String, Duration)> = Vec::new();
        while let Some(ev) = events.recv().await {
            match ev {
                TurnEvent::WaitCue { text, .. } => cues.push((text, t0.elapsed())),
                TurnEvent::Speech { text, .. } => speeches.push((text, t0.elapsed())),
                _ => {}
            }
        }
        handle.await.unwrap();
        (cues, speeches)
    };

    // 1) 文字在阈值前开始（60ms < 160ms）、声音在宽限内出来（~210ms < 360ms）→ 不播提示语
    let (cues1, speeches1) = run_one().await;
    assert!(
        cues1.is_empty(),
        "正文已在阈值前开始且声音在宽限内就绪时不应播提示语：{cues1:?}"
    );
    assert_eq!(speeches1.len(), 1);
    assert_eq!(speeches1[0].0, "第一句已经在合成了。");
    assert!(
        speeches1[0].1 >= delay,
        "声音实际在 160ms 阈值之后才就绪，旧逻辑会误播，新逻辑靠宽限抑制：{:?}",
        speeches1[0].1
    );

    // 2) 文字在阈值前开始（60ms < 160ms）、宽限到了仍没声音（合成到 ~480ms > 360ms）→ 在阈值 + 宽限时播一次
    let (cues2, speeches2) = run_one().await;
    assert_eq!(cues2.len(), 1, "宽限到期仍未出声时播且仅播一次：{cues2:?}");
    assert!(
        cues2[0]
            .0
            .as_deref()
            .is_some_and(|c| THINKING_WAIT_CUE.contains(&c)),
        "{cues2:?}"
    );
    assert!(
        cues2[0].1 >= Duration::from_millis(340),
        "提示语须等满 delay(160ms)+grace(200ms)=360ms 才播，实际 {:?}",
        cues2[0].1
    );
    assert_eq!(speeches2[0].0, "合成比较慢的回答。");

    // 3) 阈值时文字未开始（320ms > 160ms）→ 按阈值立即播一次（不等宽限）
    let (cues3, speeches3) = run_one().await;
    assert_eq!(cues3.len(), 1);
    assert!(
        cues3[0]
            .0
            .as_deref()
            .is_some_and(|c| THINKING_WAIT_CUE.contains(&c)),
        "{cues3:?}"
    );
    assert_ne!(cues2[0].0, cues3[0].0, "同会话连续两次提示语不重复");
    assert!(
        cues3[0].1 >= Duration::from_millis(145) && cues3[0].1 < Duration::from_millis(310),
        "文字未开始时应在 160ms 阈值立即播而不等 360ms，实际 {:?}",
        cues3[0].1
    );
    assert_eq!(speeches3[0].0, "慢一点才出字的回答。");

    // 4a) 阈值前只有 <think>...</think> 与空白、没有可见正文 → 视为文字未开始，按阈值立即播一次
    let (cues4a, speeches4a) = run_one().await;
    assert_eq!(cues4a.len(), 1);
    assert!(
        cues4a[0]
            .0
            .as_deref()
            .is_some_and(|c| THINKING_WAIT_CUE.contains(&c)),
        "{cues4a:?}"
    );
    assert_ne!(cues3[0].0, cues4a[0].0, "同会话连续两次提示语不重复");
    assert!(
        cues4a[0].1 >= Duration::from_millis(145) && cues4a[0].1 < Duration::from_millis(310),
        "只有 <think> 思考内容而无正文时不应进入宽限，应在 160ms 阈值播，实际 {:?}",
        cues4a[0].1
    );
    assert_eq!(speeches4a[0].0, "建议功率八十。");

    // 4b) 阈值前只有 reasoning / 工具调用增量而无正文 → 视为文字未开始，按阈值立即播一次
    let (cues4b, speeches4b) = run_one().await;
    assert_eq!(cues4b.len(), 1);
    assert!(
        cues4b[0]
            .0
            .as_deref()
            .is_some_and(|c| THINKING_WAIT_CUE.contains(&c)),
        "{cues4b:?}"
    );
    assert_ne!(cues4a[0].0, cues4b[0].0, "同会话连续两次提示语不重复");
    assert!(
        cues4b[0].1 >= Duration::from_millis(145) && cues4b[0].1 < Duration::from_millis(310),
        "无正文（仅思考字段或工具调用）时应在 160ms 阈值播，实际 {:?}",
        cues4b[0].1
    );
    assert_eq!(speeches4b[0].0, "工具后回答。");
}

#[test]
fn n170_interim_stt_shows_only_single_line_tail_while_speaking_then_full_sentence_once_on_finish() {
    struct LongUtteranceStreamingAsr {
        turn: std::sync::atomic::AtomicUsize,
    }

    impl StreamingAsr for LongUtteranceStreamingAsr {
        fn start(&self) -> AsrStream {
            let turn_idx = self.turn.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<i16>>();
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            let (interim_tx, interim_rx) = tokio::sync::watch::channel(String::new());
            let handle = tokio::spawn(async move {
                let mut step = 0usize;
                let mut pending = 0usize;
                while let Some(chunk) = rx.recv().await {
                    pending += chunk.len();
                    let threshold = if step == 0 { 5_120 } else { 8_000 };
                    if pending < threshold {
                        continue;
                    }
                    pending = 0;
                    step += 1;
                    let partial = match step {
                        1 => "帮我把三毫米椴木",
                        2 => "帮我把三毫米椴木的切割功率调到百分之",
                        _ => "帮我把三毫米椴木的切割功率调到百分之六十再打开吹气泵",
                    };
                    interim_tx.send_replace(partial.into());
                }
                let final_text = if turn_idx == 0 {
                    "帮我把三毫米椴木的切割功率调到百分之六十再打开吹气泵"
                } else {
                    "请把排风扇和吹气泵现在都打开"
                };
                let _ = done_tx.send(Ok(final_text.into()));
            });
            AsrStream::new(tx, done_rx, handle).with_interim(interim_rx)
        }
    }

    let unit_width =
        |s: &str| -> usize { s.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum() };
    let asr = Arc::new(LongUtteranceStreamingAsr {
        turn: std::sync::atomic::AtomicUsize::new(0),
    });
    let conversation = Arc::new(
        Conversation::new(
            Arc::new(FakeAsr::default()),
            Arc::new(FakeLlm::default()),
            Arc::new(FakeTts::default()),
            Arc::new(FakeTools::default()),
            ConversationSettings::default(),
        )
        .with_streaming_asr(asr),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(conversation),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    // 1. 默认未知屏宽/字号（按约 14 个汉字 = 28 半角单位估算单行尾部）
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"manual"}"#,
    );
    wait_until("进入手动拾音状态", || {
        server
            .status()
            .sessions
            .iter()
            .any(|s| s.state == "listening")
    });

    let full_partials = [
        "帮我把三毫米椴木",
        "帮我把三毫米椴木的切割功率调到百分之",
        "帮我把三毫米椴木的切割功率调到百分之六十再打开吹气泵",
    ];
    let mut live_stts = Vec::new();
    std::thread::sleep(Duration::from_millis(320));
    send_audio(&mut device, 1, &uplink(&tone(UP, 300.0, 360, 8000.0)));
    let msg1 = read_json(&mut device);
    assert_eq!(msg1["type"], "stt");
    live_stts.push(msg1["text"].as_str().unwrap().to_owned());

    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(430));
        send_audio(&mut device, 1, &uplink(&tone(UP, 300.0, 540, 8000.0)));
        let msg = read_json(&mut device);
        assert_eq!(msg["type"], "stt");
        live_stts.push(msg["text"].as_str().unwrap().to_owned());
    }

    assert_eq!(live_stts.len(), 3);
    for (idx, live) in live_stts.iter().enumerate() {
        assert!(
            unit_width(live) <= 28,
            "说话时实时字幕宽度不得超过一行估值 28 单位（14 汉字）: {live} ({})",
            unit_width(live)
        );
        assert!(
            full_partials[idx].ends_with(live.as_str()),
            "说话时实时字幕必须是原话尾部: live={live}, full={}",
            full_partials[idx]
        );
    }
    assert_eq!(live_stts[0], "帮我把三毫米椴木");
    assert_eq!(live_stts[1], "毫米椴木的切割功率调到百分之");
    assert_eq!(live_stts[2], "率调到百分之六十再打开吹气泵");

    // 说完（listen stop）：完整整句下发且仅下发一次
    send_json(&mut device, r#"{"type":"listen","state":"stop"}"#);
    let after_stop = texts(&collect_items(&mut device));
    let final_stts: Vec<&str> = after_stop
        .iter()
        .filter_map(|s| s.strip_prefix("听:"))
        .collect();
    assert_eq!(
        final_stts,
        vec!["帮我把三毫米椴木的切割功率调到百分之六十再打开吹气泵"],
        "说完后应发且只发一次完整整句: {after_stop:?}"
    );

    // 2. 设备 hello 上报字号（30 px）+ MCP 上报屏宽（240 px）时，按真实屏宽/字号收缩单行估值（(240-16)/30-1=6 汉字=12 单位）
    let mut small_screen = allowed_device_with(&server, &registry, 1, true);
    let init = read_mcp(&mut small_screen);
    reply_mcp(
        &mut small_screen,
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(
        read_mcp(&mut small_screen)["method"],
        "notifications/initialized"
    );
    let list = read_mcp(&mut small_screen);
    reply_mcp(
        &mut small_screen,
        &list["id"],
        serde_json::json!({
            "tools": [{
                "name": "self.screen.get_info",
                "description": "screen info",
                "inputSchema": {"type": "object", "properties": {}}
            }]
        }),
    );
    let get_info = read_mcp(&mut small_screen);
    assert_eq!(get_info["params"]["name"], "self.screen.get_info");
    reply_mcp(
        &mut small_screen,
        &get_info["id"],
        serde_json::json!({"content": [{"type": "text", "text": "{\"width\":240,\"height\":240}"}]}),
    );
    send_json(
        &mut small_screen,
        r#"{"type":"hello","version":1,"features":{"mcp":true,"glyph_push":true},"text_font":{"bundle":"noto-v1","charset":"common","size":30,"bpp":4}}"#,
    );
    send_json(
        &mut small_screen,
        r#"{"type":"listen","state":"start","mode":"manual"}"#,
    );
    std::thread::sleep(Duration::from_millis(340));
    send_audio(&mut small_screen, 1, &uplink(&tone(UP, 300.0, 360, 8000.0)));
    let small_live = read_json(&mut small_screen);
    assert_eq!(small_live["type"], "stt");
    let small_text = small_live["text"].as_str().unwrap();
    assert!(
        unit_width(small_text) <= 12 && "帮我把三毫米椴木".ends_with(small_text),
        "240px/30px 设备应按 6 汉字（12 单位）截取尾部，实际={small_text}"
    );
    send_json(&mut small_screen, r#"{"type":"listen","state":"stop"}"#);
    assert_eq!(
        texts(&collect_items(&mut small_screen)),
        vec![
            "听:请把排风扇和吹气泵现在都打开",
            "tts:start",
            "句:好的。",
            "tts:stop"
        ]
    );
}

#[test]
fn n170_reply_subtitles_emit_once_per_display_sentence_with_at_most_one_catchup_and_keep_spoken_clauses()
 {
    struct ScriptedSubtitleLlm {
        round: std::sync::atomic::AtomicUsize,
        release_rest: Arc<tokio::sync::Notify>,
    }

    impl Llm for ScriptedSubtitleLlm {
        fn chat<'a>(
            &'a self,
            _messages: &'a [ChatMessage],
            _tools: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            let idx = self.round.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let release_rest = self.release_rest.clone();
            Box::pin(async move {
                if idx == 0 {
                    // 第 1 轮（常规快流式）：3 个逗号分句（第 2 段满 40 字超长从句）组成同一显示句 + 句号后新显示句
                    let parts = [
                        "第一段满六个字逗号，",
                        "第二段继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，",
                        "最后再认真核对一遍焦距才收尾。",
                        "接着是新的一句话。",
                    ];
                    let mut all = String::new();
                    for p in parts {
                        all.push_str(p);
                        let _ = deltas.send(p.into());
                    }
                    Ok(LlmReply {
                        text: all,
                        tool_calls: vec![],
                        usage: None,
                    })
                } else {
                    // 第 2 轮（慢流式）：首段开播时整句尚未生成完，放行后继续吐第 2（满 40 字）、第 3 逗号分句及下一显示句
                    let head = "第一段满六个字逗号，第二段先吐一半";
                    let tail = "继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，最后再认真核对一遍焦距才收尾。第二句照常换新字幕。";
                    let _ = deltas.send(head.into());
                    release_rest.notified().await;
                    let _ = deltas.send(tail.into());
                    Ok(LlmReply {
                        text: format!("{head}{tail}"),
                        tool_calls: vec![],
                        usage: None,
                    })
                }
            })
        }
    }

    let release_rest = Arc::new(tokio::sync::Notify::new());
    let llm = Arc::new(ScriptedSubtitleLlm {
        round: std::sync::atomic::AtomicUsize::new(0),
        release_rest: release_rest.clone(),
    });
    let tts = Arc::new(FakeTts::default());
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("第一问".to_owned()),
            Ok("第二问".to_owned()),
        ])),
        heard: Mutex::default(),
    });
    let runtime = tempfile::tempdir().unwrap();
    laser_runtime::settings_store::update(
        &laser_runtime::settings_store::settings_path(runtime.path()),
        |map| {
            map.insert(
                laser_runtime::process_trace::SETTING_KEY.into(),
                serde_json::Value::Bool(true),
            );
            Ok(())
        },
    )
    .unwrap();
    let trace = laser_runtime::ProcessTrace::new(runtime.path());
    let mut conversation = Conversation::new(
        asr,
        llm,
        tts.clone(),
        Arc::new(FakeTools::default()),
        ConversationSettings {
            wait_cue: false,
            ..ConversationSettings::default()
        },
    );
    conversation.process_trace = Some(trace.clone());
    let diagnostics = crate::DiagnosticsLog::new();
    diagnostics.set_process_trace(trace);
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            playback_start_ms: 60,
            diagnostics,
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    server.set_debug_enabled(true);

    let mut device = chat_device(&server, &registry, 1);

    // 第 1 轮：3 个逗号合成分句只在开头下发 1 次整句字幕，句号后才切新字幕；TTS 与 spoken 仍保持 4 个分句
    speak_manual(&mut device, 1, 600);
    let items1 = collect_items(&mut device);
    assert_eq!(
        texts(&items1),
        vec![
            "听:第一问",
            "tts:start",
            "句:第一段满六个字逗号，第二段继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，最后再认真核对一遍焦距才收尾。",
            "句:接着是新的一句话。",
            "tts:stop",
        ]
    );
    let mut said1 = tts.said.lock().unwrap().clone();
    said1.sort();
    let mut expected_said1 = vec![
        "第一段满六个字逗号，".to_owned(),
        "第二段继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，".to_owned(),
        "最后再认真核对一遍焦距才收尾。".to_owned(),
        "接着是新的一句话。".to_owned(),
    ];
    expected_said1.sort();
    assert_eq!(said1, expected_said1, "合成分句切分集合保持不变");
    wait_until("第 1 轮对话记录落库", || {
        server
            .status()
            .debug_traces
            .iter()
            .any(|t| t.raw_asr == "第一问")
    });
    let trace1 = server
        .status()
        .debug_traces
        .into_iter()
        .find(|t| t.raw_asr == "第一问")
        .unwrap();
    assert_eq!(
        trace1.spoken,
        "第一段满六个字逗号，第二段继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，最后再认真核对一遍焦距才收尾。接着是新的一句话。"
    );

    // 第 2 轮：首段开播时整句尚未生成完 -> 先发已知前半句 -> 放行后第 2 分句开播补发 1 次完整整句 -> 第 3 分句不重发 -> 句号后换新句
    tts.said.lock().unwrap().clear();
    speak_manual(&mut device, 1, 600);
    let mut items2 = Vec::new();
    loop {
        match device.read().unwrap() {
            Message::Text(text) => {
                let v: serde_json::Value = serde_json::from_str(text.as_str()).unwrap();
                if v["type"] == "tts"
                    && v["state"] == "sentence_start"
                    && v["text"] == "第一段满六个字逗号，第二段先吐一半"
                {
                    release_rest.notify_one();
                }
                let stop = v["type"] == "tts" && v["state"] == "stop";
                items2.push(Item::Text(v));
                if stop {
                    break;
                }
            }
            Message::Binary(_) => items2.push(Item::Frame),
            _ => {}
        }
    }
    let seen2 = texts(&items2);
    assert_eq!(
        seen2,
        vec![
            "听:第二问",
            "tts:start",
            "句:第一段满六个字逗号，第二段先吐一半",
            "句:第一段满六个字逗号，第二段先吐一半继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，最后再认真核对一遍焦距才收尾。",
            "句:第二句照常换新字幕。",
            "tts:stop",
        ],
        "首段未生成完时后续第 1 分句补发 1 次完整整句，第 3 分句不再重发，新句号后换字幕"
    );
    let mut said2 = tts.said.lock().unwrap().clone();
    said2.sort();
    let mut expected_said2 = vec![
        "第一段满六个字逗号，".to_owned(),
        "第二段先吐一半继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，".to_owned(),
        "最后再认真核对一遍焦距才收尾。".to_owned(),
        "第二句照常换新字幕。".to_owned(),
    ];
    expected_said2.sort();
    assert_eq!(said2, expected_said2);
    wait_until("第 2 轮过程记录落盘", || {
        server
            .status()
            .debug_traces
            .iter()
            .any(|t| t.raw_asr == "第二问")
    });
    let trace_dir = runtime.path().join(laser_runtime::process_trace::TRACE_DIR);
    let mut spoken_arrays = Vec::new();
    wait_until("第 1/2 轮过程记录 turn_end 落盘", || {
        spoken_arrays.clear();
        if let Ok(days) = std::fs::read_dir(&trace_dir) {
            for day in days.flatten() {
                if let Ok(text) = std::fs::read_to_string(
                    day.path()
                        .join(laser_runtime::process_trace::TIMELINE_JSONL),
                ) {
                    for line in text.lines() {
                        if let Ok(val) = serde_json::from_str::<serde_json::Value>(line)
                            && val["kind"] == "turn_end"
                        {
                            spoken_arrays.push(val["spoken"].clone());
                        }
                    }
                }
            }
        }
        spoken_arrays.len() >= 2
    });
    assert!(
        spoken_arrays.contains(&serde_json::json!([
            "第一段满六个字逗号，",
            "第二段继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，",
            "最后再认真核对一遍焦距才收尾。",
            "接着是新的一句话。",
        ])),
        "过程记录里的 spoken 必须按实际播出的合成分句记录: {spoken_arrays:?}"
    );
}

#[test]
fn n172_fast_repeat_replays_completed_or_interrupted_answer_without_llm_or_markers_and_falls_back_when_empty_or_non_exact()
 {
    use crate::memory::{MemoryRecord, VoiceMemoryStore};
    struct InMemorySummaryStore;
    impl VoiceMemoryStore for InMemorySummaryStore {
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

    let memory = crate::memory::MemoryService::new(Arc::new(InMemorySummaryStore));
    memory.configure(true, || Ok(())).unwrap();

    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            // 第 1 轮（本会话首句没有可重说内容 -> 走大模型）
            say(&[
                "三毫米椴木建议用六十功率，速度一千二百毫米每分钟。",
                "雕刻前记得先打开吹气泵。",
            ]),
            // 第 3 轮（“你说什么颜色”包含但不等于 -> 走大模型，返回一段较长回答供中途打断）
            say(&[
                "第一句外壳是深空灰。",
                "第二句指示灯在待机时是柔和的蓝光，工作时变成琥珀色提醒注意护目镜。",
            ]),
            // 第 5 轮（触发主合成失败，0 帧播出）
            say(&["这句合成失败。"]),
            // 第 6 轮（上一轮 0 帧没出声 -> “没听见”走正常大模型）
            say(&["刚才合成出了点问题，现在恢复正常了。"]),
            // 会话关闭时 MemoryService 摘要请求消费的一轮
            say(&["用户询问了椴木参数与外壳颜色。"]),
        ])),
        ..FakeLlm::default()
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("没听清".to_owned()),
            Ok("再说一遍吧！".to_owned()),
            Ok("你说什么颜色".to_owned()),
            Ok("你刚才说什么？".to_owned()),
            Ok("测试无声轮".to_owned()),
            Ok("没听见".to_owned()),
        ])),
        heard: Mutex::default(),
    });
    let tts = Arc::new(FakeTts::default());
    let conversation = Arc::new(
        Conversation::new(
            asr,
            llm.clone(),
            tts.clone(),
            Arc::new(FakeTools::default()),
            ConversationSettings {
                wait_cue: false,
                ..ConversationSettings::default()
            },
        )
        .with_memory(memory),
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

    // 1. 本会话第一句说“没听清”：没有可重说内容，正常走大模型
    speak_manual(&mut device, 1, 600);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:没听清",
            "tts:start",
            "句:三毫米椴木建议用六十功率，速度一千二百毫米每分钟。",
            "句:雕刻前记得先打开吹气泵。",
            "tts:stop",
        ]
    );
    assert_eq!(
        llm.seen.lock().unwrap().len(),
        1,
        "首句无可重说内容应走大模型"
    );

    // 2. 正常重说：“再说一遍吧！”不调大模型，文字与上一轮实际听到一致，字幕按显示句下发
    speak_manual(&mut device, 1, 600);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:再说一遍吧！",
            "tts:start",
            "句:三毫米椴木建议用六十功率，速度一千二百毫米每分钟。",
            "句:雕刻前记得先打开吹气泵。",
            "tts:stop",
        ]
    );
    assert_eq!(
        llm.seen.lock().unwrap().len(),
        1,
        "命中快速重说不得调用大模型"
    );
    let sid = server.status().sessions[0].session_id.clone();
    wait_until("第 2 轮详情落定", || {
        server
            .turn_detail(&format!("{sid}:2"))
            .is_some_and(|d| d.status == "done")
    });
    assert_eq!(
        server.turn_detail(&format!("{sid}:2")).unwrap().route,
        "fast_repeat"
    );

    // 3. “你说什么颜色”包含“你说什么”但整句不相等 -> 不命中快速重说，正常走大模型；
    //    且第 3 轮开始后在首句播完、第 2 句未播完时按手动拾音打断
    speak_manual(&mut device, 1, 600);
    let mut frames_after_first = 0usize;
    let mut saw_first_sentence = false;
    loop {
        match device.read().unwrap() {
            Message::Text(t) => {
                let v: serde_json::Value = serde_json::from_str(t.as_str()).unwrap();
                if v["type"] == "tts"
                    && v["state"] == "sentence_start"
                    && v["text"] == "第一句外壳是深空灰。"
                {
                    saw_first_sentence = true;
                }
            }
            Message::Binary(_) if saw_first_sentence => {
                frames_after_first += 1;
                if frames_after_first >= 6 {
                    break;
                }
            }
            _ => {}
        }
    }
    assert_eq!(
        llm.seen.lock().unwrap().len(),
        2,
        "“你说什么颜色”不得误判为快速重说"
    );
    {
        let seen = llm.seen.lock().unwrap();
        let turn3_msgs = &seen[1].0;
        assert!(
            turn3_msgs
                .iter()
                .any(|m| m.role == Role::User && m.content.as_deref() == Some("再说一遍吧！"))
                && turn3_msgs.iter().any(|m| {
                    m.role == Role::Assistant
                        && m.content.as_deref()
                            == Some("三毫米椴木建议用六十功率，速度一千二百毫米每分钟。雕刻前记得先打开吹气泵。")
                }),
            "快速重说轮次应记入当前会话对话历史: {turn3_msgs:?}"
        );
    }

    // 4. 在第 3 轮播放中途直接按下手动说话打断，并说“你刚才说什么？” -> 重说（已听到的 + 没说出口的），且不含【】与省略号标记
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"manual"}"#,
    );
    send_audio(&mut device, 1, &uplink(&tone(UP, 300.0, 600, 8000.0)));
    send_json(&mut device, r#"{"type":"listen","state":"stop"}"#);
    // 先跳过打断旧轮收尾的 tts:stop，再收集第 4 轮完整输出
    let mut turn4_items = Vec::new();
    let mut turn4_started = false;
    loop {
        match device.read().unwrap() {
            Message::Text(t) => {
                let v: serde_json::Value = serde_json::from_str(t.as_str()).unwrap();
                if v["type"] == "stt" && v["text"] == "你刚才说什么？" {
                    turn4_started = true;
                }
                if !turn4_started {
                    continue;
                }
                let stop = v["type"] == "tts" && v["state"] == "stop";
                turn4_items.push(Item::Text(v));
                if stop {
                    break;
                }
            }
            Message::Binary(_) if turn4_started => turn4_items.push(Item::Frame),
            _ => {}
        }
    }
    let turn4_texts = texts(&turn4_items);
    assert_eq!(
        llm.seen.lock().unwrap().len(),
        2,
        "被打断后快速重说不得调用大模型"
    );
    let repeated_joined: String = turn4_texts
        .iter()
        .filter_map(|s| s.strip_prefix("句:"))
        .collect();
    assert_eq!(
        repeated_joined,
        "第一句外壳是深空灰。第二句指示灯在待机时是柔和的蓝光，工作时变成琥珀色提醒注意护目镜。"
    );
    assert!(
        !repeated_joined.contains('【')
            && !repeated_joined.contains('】')
            && !repeated_joined.contains("被打断")
            && !repeated_joined.contains("……"),
        "重说内容绝不能把【被打断，没说出口的：…】标记念出来: {repeated_joined}"
    );

    // 5. 上一轮合成失败 0 帧没出声 -> 再说“没听见”时无可重说声音，走正常大模型
    speak_manual(&mut device, 1, 600);
    let turn5_texts = texts(&collect_items(&mut device));
    assert_eq!(
        turn5_texts,
        vec![
            "听:测试无声轮",
            "tts:start",
            "句:这句合成失败。",
            "tts:stop"
        ]
    );
    let alert = read_json(&mut device);
    assert_eq!(alert["type"], "alert");
    assert_eq!(alert["message"], "这句合成失败。");
    assert_eq!(llm.seen.lock().unwrap().len(), 3);

    speak_manual(&mut device, 1, 600);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:没听见",
            "tts:start",
            "句:刚才合成出了点问题，现在恢复正常了。",
            "tts:stop",
        ]
    );
    assert_eq!(
        llm.seen.lock().unwrap().len(),
        4,
        "上一轮 0 帧未出声时，“没听见”应走正常大模型流程"
    );

    // 6. 断开连接触发长期记忆摘要：验证第 2 轮与第 4 轮快速重说没有往长期记忆里重复塞两份同样的长回答
    let _ = device.close(None);
    wait_until("长期记忆摘要请求发出", || {
        llm.seen.lock().unwrap().len() >= 5
    });
    let seen = llm.seen.lock().unwrap();
    let summary_prompt = seen[4]
        .0
        .iter()
        .filter_map(|m| m.content.as_deref())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        summary_prompt
            .matches("三毫米椴木建议用六十功率，速度一千二百毫米每分钟。")
            .count(),
        1,
        "长期记忆摘要输入中长回答只出现 1 次，不重复塞入重说副本: {summary_prompt}"
    );
    assert!(
        !summary_prompt.contains("再说一遍吧！"),
        "快速重说轮次不重复写入 memory_history: {summary_prompt}"
    );
}

#[tokio::test]
async fn n172_fast_repeat_waits_for_turn_gate_release_and_never_speaks_when_abandoned() {
    use crate::conversation::{TurnEvent, TurnGate, TurnInput, spawn_turn_gated};
    let llm = Arc::new(FakeLlm::default());
    let tts = Arc::new(FakeTts::default());
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("再说一遍".to_owned()),
            Ok("没听清".to_owned()),
        ])),
        heard: Mutex::default(),
    });
    let conversation = Arc::new(Conversation::new(
        asr,
        llm.clone(),
        tts.clone(),
        Arc::new(FakeTools::default()),
        ConversationSettings {
            wait_cue: false,
            ..ConversationSettings::default()
        },
    ));
    let ctx = ToolContext {
        device_id: DEVICE.into(),
        session_id: "s-n171-gate".into(),
        requested_at: std::time::Instant::now(),
    };
    let prev_history = vec![
        ChatMessage::user("功率多少"),
        ChatMessage::assistant("建议用百分之六十功率。"),
    ];

    // 1. 闸门未放行前：不得合成、不得发出 SpeechSoon / Speech / fast_repeat；放行后才播报
    let (release_tx, release_rx) = tokio::sync::watch::channel(false);
    let gate = TurnGate {
        release: release_rx,
        tool_latch: Arc::new(crate::conversation::ToolLatch::default()),
        speculative: true,
        hold_llm: false,
        fresh_history: Arc::new(Mutex::new(None)),
        allow_silent: false,
        allow_background: false,
        command_hint: Arc::new(Mutex::new(None)),
        command_hint_until: None,
        far_field_reference_peak: None,
    };
    let (handle, mut rx) = spawn_turn_gated(
        conversation.clone(),
        ctx.clone(),
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        prev_history.clone(),
        None,
        None,
        Some(gate),
    );

    // 先收到 RawHeard 与 Heard，之后在未放行期间不应有任何语音或快路径事件
    let mut pre_release = Vec::new();
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(120), rx.recv()).await {
        pre_release.push(ev);
    }
    assert!(
        pre_release
            .iter()
            .any(|ev| matches!(ev, TurnEvent::Heard(t) if t == "再说一遍"))
    );
    assert!(
        !pre_release.iter().any(|ev| matches!(
            ev,
            TurnEvent::SpeechSoon | TurnEvent::Speech { .. } | TurnEvent::Route("fast_repeat")
        )),
        "TurnGate 放行前不得发起合成或输出音频事件"
    );
    assert!(
        tts.said.lock().unwrap().is_empty(),
        "TurnGate 放行前不得调用 TTS"
    );

    // 放行后立即合成并播出上一轮回答，不调大模型
    release_tx.send(true).unwrap();
    let mut post_speeches = Vec::new();
    let mut route = None;
    while let Some(ev) = rx.recv().await {
        match ev {
            TurnEvent::Route(r) => route = Some(r),
            TurnEvent::Speech { text, .. } => post_speeches.push(text),
            _ => {}
        }
    }
    handle.await.unwrap();
    assert_eq!(route, Some("fast_repeat"));
    assert_eq!(post_speeches, vec!["建议用百分之六十功率。".to_owned()]);
    assert!(llm.seen.lock().unwrap().is_empty());

    // 2. 抢跑轮次在放行前被作废（用户继续说话，丢弃 release 发送端并中止任务）：绝不调用 TTS 与 LLM
    tts.said.lock().unwrap().clear();
    let (abandon_tx, abandon_rx) = tokio::sync::watch::channel(false);
    let gate2 = TurnGate {
        release: abandon_rx,
        tool_latch: Arc::new(crate::conversation::ToolLatch::default()),
        speculative: true,
        hold_llm: false,
        fresh_history: Arc::new(Mutex::new(None)),
        allow_silent: false,
        allow_background: false,
        command_hint: Arc::new(Mutex::new(None)),
        command_hint_until: None,
        far_field_reference_peak: None,
    };
    let (handle2, mut rx2) = spawn_turn_gated(
        conversation,
        ctx,
        TurnInput::Utterance {
            pcm: vec![0; 960],
            sample_rate: UP,
            stream: None,
        },
        prev_history,
        None,
        None,
        Some(gate2),
    );
    let _ = tokio::time::timeout(Duration::from_millis(80), rx2.recv()).await;
    drop(abandon_tx);
    tokio::time::sleep(Duration::from_millis(60)).await;
    handle2.abort();
    let _ = handle2.await;
    assert!(
        tts.said.lock().unwrap().is_empty(),
        "被作废的轮次不得合成或播报"
    );
    assert!(llm.seen.lock().unwrap().is_empty());
}

#[test]
fn n178_wait_cue_defaults_to_3s_tone_without_subtitle_supports_voice_off_and_hot_switching() {
    use crate::conversation::{
        THINKING_WAIT_CUE, THINKING_WAIT_CUE_DELAY, WaitCueStyle, generate_thinking_tone_pcm,
    };

    let defaults = ConversationSettings::default();
    assert_eq!(defaults.wait_cue_delay, Duration::from_secs(3));
    assert_eq!(THINKING_WAIT_CUE_DELAY, Duration::from_secs(3));
    assert_eq!(defaults.wait_cue_style, WaitCueStyle::Tone);
    assert!(THINKING_WAIT_CUE.contains(&"我想想") && THINKING_WAIT_CUE.len() >= 3);

    // 校验代码直接生成的轻提示音：约 0.30 秒、峰值约 -20 dBFS（明显低于满幅 32767）、起止平滑为零
    let tone_pcm = generate_thinking_tone_pcm(24_000);
    assert_eq!(tone_pcm.sample_rate, 24_000);
    assert_eq!(
        tone_pcm.samples.len(),
        7_200,
        "24 kHz 下 0.30 秒应为 7200 个采样点"
    );
    let peak = tone_pcm
        .samples
        .iter()
        .map(|s| s.unsigned_abs())
        .max()
        .unwrap_or(0);
    assert!(
        (2_500..=3_500).contains(&peak),
        "轻提示音峰值应约为 -20 dBFS (~3277)，明显低于满幅 32767，实际 {peak}"
    );
    assert_eq!(tone_pcm.samples[0], 0, "淡入起点应为 0，避免爆音");
    assert_eq!(
        *tone_pcm.samples.last().unwrap(),
        0,
        "淡出终点应为 0，避免爆音"
    );

    let runtime = tempfile::tempdir().unwrap();
    laser_runtime::settings_store::update(
        &laser_runtime::settings_store::settings_path(runtime.path()),
        |map| {
            map.insert(
                laser_runtime::process_trace::SETTING_KEY.into(),
                serde_json::Value::Bool(true),
            );
            Ok(())
        },
    )
    .unwrap();
    let trace = laser_runtime::ProcessTrace::new(runtime.path());

    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            Round::Reply {
                deltas: vec!["第一轮回答。"],
                calls: Vec::new(),
                delay_ms: 420,
            },
            Round::Reply {
                deltas: vec!["第二轮回答。"],
                calls: Vec::new(),
                delay_ms: 420,
            },
            Round::Reply {
                deltas: vec!["第三轮回答。"],
                calls: Vec::new(),
                delay_ms: 420,
            },
            Round::Reply {
                deltas: vec!["第四轮回答。"],
                calls: Vec::new(),
                delay_ms: 420,
            },
        ])),
        ..Default::default()
    };
    let mut raw_conv = Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([
                Ok("第一问".into()),
                Ok("第二问".into()),
                Ok("第三问".into()),
                Ok("第四问".into()),
            ])),
            ..Default::default()
        }),
        Arc::new(llm),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
        ConversationSettings {
            // 保留默认的 wait_cue_style = WaitCueStyle::Tone，仅缩短阈值加快测试
            wait_cue_delay: Duration::from_millis(100),
            ..ConversationSettings::default()
        },
    );
    raw_conv.process_trace = Some(trace.clone());
    let conversation = Arc::new(raw_conv);
    let diagnostics = crate::DiagnosticsLog::new();
    diagnostics.set_process_trace(trace);
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(conversation.clone()),
            idle_timeout: Duration::from_secs(120),
            diagnostics,
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    server.prewarm_speech_cache();
    wait_until("固定话术预热就绪", || {
        THINKING_WAIT_CUE
            .iter()
            .all(|cue| conversation.cached_speech_if_ready(cue).is_some())
    });
    server.set_debug_enabled(true);
    let mut device = chat_device(&server, &registry, 1);

    // 第 1 轮（默认 tone）：先下发 5 帧（0.30s）轻提示音音频，但不发任何提示音字幕、不进 spoken，过程记录写“轻提示音”
    speak_manual(&mut device, 1, 600);
    let items1 = collect_items(&mut device);
    assert_eq!(
        texts(&items1),
        vec!["听:第一问", "tts:start", "句:第一轮回答。", "tts:stop"],
        "默认 tone 方式不得下发任何提示字幕"
    );
    let first_reply_sentence_pos1 = items1
        .iter()
        .position(|item| matches!(item, Item::Text(v) if v["state"] == "sentence_start"))
        .unwrap();
    let tone_frames_before_reply1 = items1[..first_reply_sentence_pos1]
        .iter()
        .filter(|item| matches!(item, Item::Frame))
        .count();
    assert_eq!(
        tone_frames_before_reply1, 5,
        "0.30s 轻提示音应在正式回答字幕之前先发出 5 个 60ms Opus 音频帧"
    );

    // 第 2 轮（热切换为 voice）：播 THINKING_WAIT_CUE 字幕与预合成语音，不进 spoken
    server.set_wait_cue_style(WaitCueStyle::Voice);
    speak_manual(&mut device, 1, 600);
    let items2 = collect_items(&mut device);
    let t2 = texts(&items2);
    assert_eq!(t2.len(), 5, "{t2:?}");
    assert_eq!(t2[0], "听:第二问");
    assert_eq!(t2[1], "tts:start");
    let voice_cue2 = t2[2].strip_prefix("句:").expect("voice wait cue");
    assert!(
        THINKING_WAIT_CUE.contains(&voice_cue2),
        "voice 方式须从 THINKING_WAIT_CUE 挑选：{t2:?}"
    );
    assert_eq!(t2[3], "句:第二轮回答。");
    assert_eq!(t2[4], "tts:stop");

    // 第 3 轮（热切换为 off）：既无提示音帧也无提示字幕
    server.set_wait_cue_style(WaitCueStyle::Off);
    speak_manual(&mut device, 1, 600);
    let items3 = collect_items(&mut device);
    assert_eq!(
        texts(&items3),
        vec!["听:第三问", "tts:start", "句:第三轮回答。", "tts:stop"]
    );
    let first_reply_sentence_pos3 = items3
        .iter()
        .position(|item| matches!(item, Item::Text(v) if v["state"] == "sentence_start"))
        .unwrap();
    let frames_before_reply3 = items3[..first_reply_sentence_pos3]
        .iter()
        .filter(|item| matches!(item, Item::Frame))
        .count();
    assert_eq!(
        frames_before_reply3, 0,
        "off 方式在正式回答前不得发出任何等待音频帧"
    );

    // 第 4 轮（再热切回 tone）：立即恢复无字幕轻提示音
    server.set_wait_cue_style(WaitCueStyle::Tone);
    speak_manual(&mut device, 1, 600);
    let items4 = collect_items(&mut device);
    assert_eq!(
        texts(&items4),
        vec!["听:第四问", "tts:start", "句:第四轮回答。", "tts:stop"]
    );
    let first_reply_sentence_pos4 = items4
        .iter()
        .position(|item| matches!(item, Item::Text(v) if v["state"] == "sentence_start"))
        .unwrap();
    let tone_frames_before_reply4 = items4[..first_reply_sentence_pos4]
        .iter()
        .filter(|item| matches!(item, Item::Frame))
        .count();
    assert_eq!(tone_frames_before_reply4, 5);

    wait_until("四轮对话记录全部落盘", || {
        let st = server.status();
        ["第一问", "第二问", "第三问", "第四问"]
            .iter()
            .all(|q| st.debug_traces.iter().any(|t| t.raw_asr == *q))
    });
    let st = server.status();
    let trace1 = st
        .debug_traces
        .iter()
        .find(|t| t.raw_asr == "第一问")
        .unwrap();
    assert_eq!(trace1.spoken, "第一轮回答。", "轻提示音不得记入 spoken");
    assert!(
        trace1.voice_to_voice_ms.is_some_and(|ms| ms >= 350),
        "说完到出声耗时须以正式回答首帧为准，不被 100ms 轻提示音压低：{:?}",
        trace1.voice_to_voice_ms
    );
    let trace2 = st
        .debug_traces
        .iter()
        .find(|t| t.raw_asr == "第二问")
        .unwrap();
    assert_eq!(trace2.spoken, "第二轮回答。", "“我想想”不得记入 spoken");

    let trace_dir = runtime.path().join(laser_runtime::process_trace::TRACE_DIR);
    let mut wait_cue_events = Vec::new();
    let mut txt_blob = String::new();
    wait_until("过程记录 wait_cue 落盘", || {
        wait_cue_events.clear();
        txt_blob.clear();
        if let Ok(days) = std::fs::read_dir(&trace_dir) {
            for day in days.flatten() {
                if let Ok(jsonl) = std::fs::read_to_string(
                    day.path()
                        .join(laser_runtime::process_trace::TIMELINE_JSONL),
                ) {
                    for line in jsonl.lines() {
                        if let Ok(val) = serde_json::from_str::<serde_json::Value>(line)
                            && val["kind"] == "wait_cue"
                        {
                            wait_cue_events.push(val);
                        }
                    }
                }
                if let Ok(txt) = std::fs::read_to_string(
                    day.path().join(laser_runtime::process_trace::TIMELINE_TXT),
                ) {
                    txt_blob.push_str(&txt);
                }
            }
        }
        wait_cue_events.len() >= 3 && txt_blob.contains("先播轻提示音")
    });
    assert_eq!(wait_cue_events[0]["style"], "tone");
    assert_eq!(wait_cue_events[0]["text"], "轻提示音");
    assert_eq!(wait_cue_events[1]["style"], "voice");
    assert_eq!(wait_cue_events[1]["text"], voice_cue2);
    assert_eq!(wait_cue_events[2]["style"], "tone");
    assert_eq!(wait_cue_events[2]["text"], "轻提示音");
}

#[test]
fn qwen3_style_tts_synthesizes_short_two_clause_reply_as_one_whole_sentence() {
    struct QwenLikeTts {
        calls: Mutex<Vec<String>>,
    }

    impl Tts for QwenLikeTts {
        fn synthesize<'a>(
            &'a self,
            text: &'a str,
        ) -> moss_voice_providers::BoxFuture<'a, Result<Pcm, ProviderError>> {
            self.calls.lock().unwrap().push(text.to_owned());
            Box::pin(async move {
                Ok(Pcm {
                    samples: tone(24_000, 440.0, 2400, 6000.0),
                    sample_rate: 24_000,
                })
            })
        }

        fn first_pause_min_chars(&self) -> usize {
            moss_voice_providers::text::QWEN3_FIRST_PAUSE_MIN_CHARS
        }
    }

    struct StreamTwoClauseLlm;
    impl moss_voice_providers::Llm for StreamTwoClauseLlm {
        fn chat<'a>(
            &'a self,
            _messages: &'a [moss_voice_providers::ChatMessage],
            _tools: &'a [moss_voice_providers::ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> moss_voice_providers::BoxFuture<
            'a,
            Result<moss_voice_providers::LlmReply, ProviderError>,
        > {
            Box::pin(async move {
                let text = "三毫米椴木刻字把握较大，主要留意别切不透。";
                for ch in text.chars() {
                    let _ = deltas.send(ch.to_string());
                }
                Ok(moss_voice_providers::LlmReply {
                    text: text.to_owned(),
                    tool_calls: Vec::new(),
                    usage: None,
                })
            })
        }
    }

    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("椴木刻字要注意啥".to_owned()),
            Ok("再说一遍".to_owned()),
        ])),
        heard: Mutex::default(),
    });
    let tts = Arc::new(QwenLikeTts {
        calls: Mutex::new(Vec::new()),
    });
    let settings = ConversationSettings {
        wait_cue_style: crate::conversation::WaitCueStyle::Off,
        ..ConversationSettings::default()
    };
    let conversation = Arc::new(Conversation::new(
        asr,
        Arc::new(StreamTwoClauseLlm),
        tts.clone(),
        Arc::new(FakeTools::default()),
        settings,
    ));
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(conversation),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 200);
    let r1 = texts(&collect_items(&mut device));
    assert!(
        r1.iter().any(|item| item == "听:椴木刻字要注意啥"),
        "{r1:?}"
    );
    assert_eq!(
        tts.calls.lock().unwrap().as_slice(),
        &["三毫米椴木刻字把握较大，主要留意别切不透。"],
        "Qwen3-TTS 16 字首逗门槛下两半句短回答应整句一次送合成，不在逗号处硬切两段"
    );

    tts.calls.lock().unwrap().clear();
    speak_manual(&mut device, 1, 200);
    let r2 = texts(&collect_items(&mut device));
    assert!(r2.iter().any(|item| item == "听:再说一遍"), "{r2:?}");
    assert_eq!(
        tts.calls.lock().unwrap().as_slice(),
        &["三毫米椴木刻字把握较大，主要留意别切不透。"],
        "快速重说路径同样沿用当前 TTS 的首逗门槛整句合成"
    );
}

#[test]
fn n186_phrase_groups_prewarm_all_variants_and_never_repeat_consecutively_in_session() {
    use crate::conversation::{
        ASR_OFFLINE_REPLY, ASR_TIMEOUT_REPLY, DEFAULT_ERROR_REPLY, LLM_OFFLINE_REPLY,
        LLM_TIMEOUT_REPLY, PhraseGroup, PhrasePicker, STOP_ERR_SPEECH, STOP_OK_SPEECH,
        THINKING_WAIT_CUE, WaitCueStyle,
    };
    use std::collections::HashSet;

    // 1. 安全、审批与静态错误话术必须保持单一固定文本，不参与随机轮换
    assert_eq!(STOP_OK_SPEECH, "已发送停止请求，请确认设备状态。");
    assert_eq!(
        STOP_ERR_SPEECH,
        "停止请求发送失败，请使用设备急停按钮并检查连接。"
    );
    assert_eq!(DEFAULT_ERROR_REPLY, "抱歉，我这边出了点问题，请稍后再试");
    assert_eq!(LLM_TIMEOUT_REPLY, "连接大模型超时");
    assert_eq!(LLM_OFFLINE_REPLY, "连不上大模型，请检查网络");
    assert_eq!(ASR_TIMEOUT_REPLY, "语音识别超时");
    assert_eq!(ASR_OFFLINE_REPLY, "连不上语音识别，请检查网络");
    assert!(!crate::tools::APPROVAL_SPEECH.is_empty());
    assert!(!crate::tools::SUBMITTED_APPROVAL_SPEECH.is_empty());

    // 2. 7 组可轮换话术：每组 >= 3 句、组内无重复、不以“嗯”开头、不含“马上 / 一秒”时间承诺
    for group in PhraseGroup::ALL {
        let phrases = group.phrases();
        assert!(
            phrases.len() >= 3,
            "{group:?} 至少 3 句说法，实际 {}",
            phrases.len()
        );
        let unique: HashSet<&str> = phrases.iter().copied().collect();
        assert_eq!(unique.len(), phrases.len(), "{group:?} 组内不应有重复句子");
        for phrase in phrases {
            assert!(!phrase.trim().is_empty(), "{group:?} 存在空句");
            assert!(
                !phrase.starts_with('嗯'),
                "{group:?} 不得以“嗯”开头：{phrase}"
            );
            assert!(
                !phrase.contains("马上") && !phrase.contains("一秒"),
                "{group:?} 不得包含时间承诺：{phrase}"
            );
            assert!(group.contains(phrase));
        }
    }

    // 3. 固定种子选择器：任意种子连续抽取 64 次，相邻两次绝不重复，且覆盖全部说法
    for seed in [0_u64, 1, 42, 2026_1201, u64::MAX] {
        let picker = PhrasePicker::with_seed(seed);
        for group in PhraseGroup::ALL {
            let mut prev: Option<&str> = None;
            let mut seen = HashSet::new();
            for step in 0..64 {
                let picked = picker.pick(group);
                assert!(group.contains(picked), "{group:?} picked {picked}");
                if let Some(last) = prev {
                    assert_ne!(
                        last, picked,
                        "seed={seed} {group:?} 第 {step} 次抽取与上一次重复：{picked}"
                    );
                }
                prev = Some(picked);
                seen.insert(picked);
            }
            assert_eq!(
                seen.len(),
                group.phrases().len(),
                "seed={seed} {group:?} 64 次抽取应覆盖组内全部说法"
            );
        }
    }

    // 4. 全部 7 组全部说法均进入 fixed_phrases 与预合成内存缓存；真实设备会话连续三轮等待提示互不连重且不污染 spoken
    let tts = Arc::new(FakeTts::default());
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            Round::Reply {
                deltas: vec!["第一句答复。"],
                calls: Vec::new(),
                delay_ms: 360,
            },
            Round::Reply {
                deltas: vec!["第二句答复。"],
                calls: Vec::new(),
                delay_ms: 360,
            },
            Round::Reply {
                deltas: vec!["第三句答复。"],
                calls: Vec::new(),
                delay_ms: 360,
            },
        ])),
        ..Default::default()
    };
    let conversation = Arc::new(
        Conversation::new(
            Arc::new(FakeAsr {
                replies: Mutex::new(VecDeque::from([
                    Ok("问题一".into()),
                    Ok("问题二".into()),
                    Ok("问题三".into()),
                ])),
                ..Default::default()
            }),
            Arc::new(llm),
            tts.clone(),
            Arc::new(FakeTools::default()),
            ConversationSettings {
                wait_cue_style: WaitCueStyle::Voice,
                wait_cue_delay: Duration::from_millis(90),
                ..ConversationSettings::default()
            },
        )
        .with_phrase_seed(2026),
    );
    let fixed = conversation.fixed_phrases();
    for group in PhraseGroup::ALL {
        for phrase in group.phrases() {
            assert!(
                fixed.iter().any(|p| p == phrase),
                "{group:?} 的「{phrase}」未进入 fixed_phrases"
            );
        }
    }

    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(conversation.clone()),
            idle_timeout: Duration::from_secs(120),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    server.prewarm_speech_cache();
    wait_until("全部 7 组固定话术预热就绪", || {
        PhraseGroup::ALL.iter().all(|g| {
            g.phrases()
                .iter()
                .all(|p| conversation.cached_speech_if_ready(p).is_some())
        })
    });
    let synth_after_prewarm = tts.said.lock().unwrap().len();
    server.set_debug_enabled(true);

    let mut device = chat_device(&server, &registry, 1);
    let mut cues = Vec::new();
    for (q, a) in [
        ("问题一", "第一句答复。"),
        ("问题二", "第二句答复。"),
        ("问题三", "第三句答复。"),
    ] {
        speak_manual(&mut device, 1, 600);
        let items = texts(&collect_items(&mut device));
        assert_eq!(items.len(), 5, "{items:?}");
        assert_eq!(items[0], format!("听:{q}"));
        assert_eq!(items[1], "tts:start");
        let cue = items[2]
            .strip_prefix("句:")
            .expect("wait cue sentence")
            .to_owned();
        assert!(THINKING_WAIT_CUE.contains(&cue.as_str()), "{items:?}");
        assert_eq!(items[3], format!("句:{a}"));
        assert_eq!(items[4], "tts:stop");
        cues.push(cue);
    }
    assert_ne!(cues[0], cues[1], "第 1、2 轮等待提示语不得重复：{cues:?}");
    assert_ne!(cues[1], cues[2], "第 2、3 轮等待提示语不得重复：{cues:?}");
    assert_eq!(
        tts.said.lock().unwrap().len() - synth_after_prewarm,
        3,
        "三轮等待提示语均直接命中预热缓存，底层 TTS 仅合成三条正式答复"
    );

    wait_until("三轮对话记录落盘", || {
        let st = server.status();
        ["问题一", "问题二", "问题三"]
            .iter()
            .all(|q| st.debug_traces.iter().any(|t| t.raw_asr == *q))
    });
    let st = server.status();
    for (q, a) in [
        ("问题一", "第一句答复。"),
        ("问题二", "第二句答复。"),
        ("问题三", "第三句答复。"),
    ] {
        let tr = st.debug_traces.iter().find(|t| t.raw_asr == q).unwrap();
        assert_eq!(tr.spoken, a, "等待提示语不得记入 spoken：{tr:?}");
    }
}

#[tokio::test]
async fn n229_hot_swap_tts_preserves_in_flight_turn_drops_weak_and_invalidates_cache() {
    use crate::conversation::{
        Conversation, ConversationSettings, NoTools, ToolContext, TtsBundle, TurnEvent, TurnInput,
        spawn_turn,
    };

    struct GatedTts {
        said: Mutex<Vec<String>>,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        gate_first_only: std::sync::atomic::AtomicBool,
    }

    impl moss_voice_providers::Tts for GatedTts {
        fn synthesize<'a>(
            &'a self,
            text: &'a str,
        ) -> moss_voice_providers::BoxFuture<'a, Result<Pcm, moss_voice_providers::ProviderError>>
        {
            let text = text.to_owned();
            Box::pin(async move {
                self.said.lock().unwrap().push(text.clone());
                if text.contains("第一句")
                    && self
                        .gate_first_only
                        .swap(false, std::sync::atomic::Ordering::AcqRel)
                {
                    self.entered.notify_one();
                    self.release.notified().await;
                }
                Ok(Pcm {
                    samples: vec![120; 2400],
                    sample_rate: 24_000,
                })
            })
        }
    }

    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let old_tts = Arc::new(GatedTts {
        said: Mutex::new(Vec::new()),
        entered: entered.clone(),
        release: release.clone(),
        gate_first_only: std::sync::atomic::AtomicBool::new(true),
    });
    let new_tts = Arc::new(FakeTts::default());
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            say(&["第一句旧音色。", "第二句仍用旧音色。"]),
            say(&["下一轮改用新音色。"]),
        ])),
        ..Default::default()
    });
    let conv = Arc::new(Conversation::new(
        Arc::new(FakeAsr::default()),
        llm,
        old_tts.clone(),
        Arc::new(NoTools),
        ConversationSettings {
            wait_cue: false,
            model_labels: vec![
                "VAD:silero".into(),
                "LLM:deepseek-chat".into(),
                "ASR:qwen3-asr".into(),
                "TTS:qwen3_tts".into(),
            ],
            ..Default::default()
        },
    ));
    // 先预热一条旧缓存，验证热替换会清空它
    conv.prewarm_or_speak_for_test("旧固定话术").await;
    assert_eq!(conv.speech_cache_len_for_test(), 1);

    let ctx = ToolContext {
        device_id: "dev-hot".into(),
        session_id: "sess-hot".into(),
        requested_at: std::time::Instant::now(),
    };
    let (h1, mut rx1) = spawn_turn(
        conv.clone(),
        ctx.clone(),
        TurnInput::Text {
            text: "说两句话".into(),
            simulated: false,
            device_silent: false,
        },
        Vec::new(),
        None,
    );
    entered.notified().await;

    // 正在合成第 1 句途中热替换 TTS：旧快照仍被在途轮次持有，新快照立刻更新标签与缓存
    let mut next_bundle = TtsBundle::new(new_tts.clone());
    next_bundle.playback_start_ms = Some(300);
    next_bundle.label = Some("TTS:edge/zh-CN-XiaoxiaoNeural".into());
    let old_weak = conv.replace_tts(next_bundle);

    assert!(
        old_weak.strong_count() >= 1,
        "在途轮次尚未结束时旧 TTS 快照必须保活"
    );
    assert_eq!(
        conv.speech_cache_len_for_test(),
        0,
        "热替换 TTS 必须立即清空旧音色固定话术缓存"
    );
    assert!(
        conv.model_labels()
            .contains(&"TTS:edge/zh-CN-XiaoxiaoNeural".to_owned())
    );
    assert_eq!(conv.snapshot_tts().playback_start_ms, Some(300));

    // 放行旧轮次：本轮两句话全部走旧 TTS 完成，绝不混用新音色
    release.notify_one();
    while let Some(ev) = rx1.recv().await {
        if matches!(ev, TurnEvent::Done { .. }) {
            break;
        }
    }
    h1.await.unwrap();
    assert_eq!(
        old_weak.strong_count(),
        0,
        "在途轮次结束后旧 TTS 快照计数必须归零以供宿主回收子进程"
    );
    assert!(
        new_tts.said.lock().unwrap().is_empty(),
        "旧轮次绝不能调到新 TTS"
    );
    assert!(
        old_tts.said.lock().unwrap().len() >= 2,
        "旧轮次两句都应由旧 TTS 合成：{:?}",
        old_tts.said.lock().unwrap()
    );

    // 下一轮自动使用新 TTS
    let (h2, mut rx2) = spawn_turn(
        conv.clone(),
        ctx,
        TurnInput::Text {
            text: "再来一句".into(),
            simulated: false,
            device_silent: false,
        },
        Vec::new(),
        None,
    );
    while let Some(ev) = rx2.recv().await {
        if matches!(ev, TurnEvent::Done { .. }) {
            break;
        }
    }
    h2.await.unwrap();
    assert_eq!(
        new_tts.said.lock().unwrap().as_slice(),
        ["下一轮改用新音色。"]
    );
}

#[tokio::test]
async fn n229_hot_swap_pipeline_switches_llm_asr_and_labels_cleanly() {
    use crate::conversation::{
        Conversation, ConversationSettings, NoTools, PipelineBundle, ToolContext, TurnEvent,
        TurnInput, spawn_turn,
    };

    let old_asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("旧识别结果".into())])),
        heard: Mutex::new(Vec::new()),
    });
    let new_asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("新识别结果".into())])),
        heard: Mutex::new(Vec::new()),
    });
    let old_llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["旧模型回答。"])])),
        ..Default::default()
    });
    let new_llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["新模型回答。"])])),
        ..Default::default()
    });
    let tts = Arc::new(FakeTts::default());
    let conv = Arc::new(Conversation::new(
        old_asr.clone(),
        old_llm.clone(),
        tts.clone(),
        Arc::new(NoTools),
        ConversationSettings {
            wait_cue: false,
            model_labels: vec![
                "VAD:silero".into(),
                "LLM:old-llm".into(),
                "ASR:old-asr".into(),
                "TTS:fake".into(),
                "Jev:old-jev".into(),
            ],
            ..Default::default()
        },
    ));
    let ctx = ToolContext {
        device_id: "dev-pipe".into(),
        session_id: "sess-pipe".into(),
        requested_at: std::time::Instant::now(),
    };

    // 第 1 轮走旧 ASR / LLM
    let (h1, mut rx1) = spawn_turn(
        conv.clone(),
        ctx.clone(),
        TurnInput::Utterance {
            pcm: vec![3000; 1600],
            sample_rate: 16_000,
            stream: None,
        },
        Vec::new(),
        None,
    );
    while let Some(ev) = rx1.recv().await {
        if matches!(ev, TurnEvent::Done { .. }) {
            break;
        }
    }
    h1.await.unwrap();
    assert_eq!(old_llm.seen.lock().unwrap().len(), 1);
    assert!(new_llm.seen.lock().unwrap().is_empty());

    // 热替换 Pipeline：切新云端 ASR + 新云端 LLM + 关闭 Jev
    let mut next_pipe = PipelineBundle::new(new_asr.clone(), new_llm.clone());
    next_pipe.asr_label = Some("ASR:new-cloud-asr".into());
    next_pipe.llm_label = Some("LLM:new-cloud-llm".into());
    next_pipe.jev_label = Some(None);
    conv.replace_pipeline(next_pipe);

    let labels = conv.model_labels();
    assert!(
        labels.contains(&"ASR:new-cloud-asr".to_owned()),
        "{labels:?}"
    );
    assert!(
        labels.contains(&"LLM:new-cloud-llm".to_owned()),
        "{labels:?}"
    );
    assert!(
        !labels.iter().any(|l| l.starts_with("Jev:")),
        "关闭 Jev 后应移除旧 Jev 标签：{labels:?}"
    );
    assert!(labels.contains(&"VAD:silero".to_owned()), "{labels:?}");

    // 第 2 轮自动走新 ASR / LLM
    let (h2, mut rx2) = spawn_turn(
        conv.clone(),
        ctx,
        TurnInput::Utterance {
            pcm: vec![3000; 1600],
            sample_rate: 16_000,
            stream: None,
        },
        Vec::new(),
        None,
    );
    while let Some(ev) = rx2.recv().await {
        if matches!(ev, TurnEvent::Done { .. }) {
            break;
        }
    }
    h2.await.unwrap();
    assert_eq!(new_asr.heard.lock().unwrap().len(), 1);
    assert_eq!(new_llm.seen.lock().unwrap().len(), 1);
    assert_eq!(
        tts.said.lock().unwrap().as_slice(),
        ["旧模型回答。", "新模型回答。"]
    );
}

/// r137：核对急停用的时刻从开始说这句话算起——说完到断句之间按的急停拦得住；接着说合并时取前半句的开头；
/// 急停之后新说的一句不受影响。
#[test]
fn tool_calls_carry_when_the_sentence_began_and_merges_keep_the_earliest() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            call("get_time"),
            say(&["第一句好了。"]),
            Round::Reply {
                deltas: vec!["只听到半句的回答。"],
                calls: Vec::new(),
                delay_ms: 3000,
            },
            call("get_time"),
            say(&["第二句好了。"]),
        ])),
        ..FakeLlm::default()
    };
    let (server, registry, fakes) = start_chat(
        llm,
        &["开始雕刻", "帮我把功率", "帮我把功率调到八十"],
        Duration::from_secs(120),
    );
    let mut device = chat_device(&server, &registry, 1);
    let listen = r#"{"type":"listen","state":"start","mode":"auto"}"#;
    let voice = || uplink(&tone(UP, 300.0, 600, 8000.0));
    let quiet = || uplink(&silence(UP, 600));
    let pause = || std::thread::sleep(Duration::from_millis(150));

    send_json(&mut device, listen);
    pause();
    send_audio(&mut device, 1, &voice());
    pause();
    // 说完了、还没断句：这时按的急停必须晚于这句话的时刻
    let before_endpoint = Instant::now();
    pause();
    send_audio(&mut device, 1, &quiet());
    collect_items(&mut device);
    let first = fakes.tools.requested_at.lock().unwrap()[0];
    assert!(first < before_endpoint, "断句前按的急停要拦得住");

    // 急停之后新说的一句，前半句被判停、接着说完合并
    pause();
    let after_estop = Instant::now();
    pause();
    send_json(&mut device, listen);
    pause();
    send_audio(&mut device, 1, &voice());
    pause();
    let between_halves = Instant::now();
    send_audio(&mut device, 1, &quiet());
    assert_eq!(read_json(&mut device)["text"], "帮我把功率");
    send_audio(&mut device, 1, &voice());
    send_audio(&mut device, 1, &quiet());
    collect_items(&mut device);
    let requested = fakes.tools.requested_at.lock().unwrap().clone();
    assert_eq!(requested.len(), 2);
    assert!(requested[1] > after_estop, "急停之后新说的话不能被误拦");
    assert!(requested[1] < between_halves, "合并后按前半句的开头算");
}
