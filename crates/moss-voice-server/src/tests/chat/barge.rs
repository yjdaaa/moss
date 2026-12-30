//! NV8b：仅回环假设备与假模型，无真实麦克风、云端或激光设备。
use super::*;

/// 合成成 6 秒语音的首句：插话要落在它播完之前，留足几秒余量。
const LONG_FIRST_SENTENCE: &str = "第一句话很长很长要慢慢地讲给你听才行。";

struct LongTts;
impl Tts for LongTts {
    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        Box::pin(async move {
            let ms = match text {
                "好。" => 240,
                LONG_FIRST_SENTENCE => 6000,
                _ => 1200,
            };
            Ok(Pcm {
                samples: tone(UP, 300.0, ms, 6000.0),
                sample_rate: UP,
            })
        })
    }
}

#[derive(Default)]
struct CaptureStream {
    sizes: Arc<Mutex<Vec<usize>>>,
}
impl StreamingAsr for CaptureStream {
    fn start(&self) -> AsrStream {
        let sizes = self.sizes.clone();
        let index = {
            let mut values = sizes.lock().unwrap();
            let index = values.len();
            values.push(0);
            index
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<i16>>();
        let (done, result) = tokio::sync::oneshot::channel();
        let handle = tokio::spawn(async move {
            while let Some(pcm) = rx.recv().await {
                sizes.lock().unwrap()[index] += pcm.len();
            }
            let text = if index == 0 { "讲故事" } else { "换话题" };
            let _ = done.send(Ok(text.into()));
        });
        AsrStream::new(tx, result, handle)
    }
}

fn start_barge(
    enabled: bool,
    streaming: Option<Arc<CaptureStream>>,
    first_text: &str,
    round: Round,
) -> (VoiceServer, Arc<FakeRegistry>, Arc<FakeAsr>, Arc<FakeLlm>) {
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok(first_text.into()), Ok("换话题".into())])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([round, say(&["好。"])])),
        ..Default::default()
    });
    let mut conversation = Conversation::new(
        asr.clone(),
        llm.clone(),
        Arc::new(LongTts),
        Arc::new(FakeTools::default()),
        ConversationSettings::default(),
    );
    if let Some(streaming) = streaming {
        conversation = conversation.with_streaming_asr(streaming);
    }
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            barge_in: enabled,
            barge_in_ms: 400,
            ..Default::default()
        },
        registry.clone(),
    )
    .unwrap();
    (server, registry, asr, llm)
}

fn begin(device: &mut Device, mode: &str) {
    send_json(
        device,
        &serde_json::json!({"type":"listen","state":"start","mode":mode}).to_string(),
    );
    send_audio(device, 1, &uplink(&tone(UP, 300.0, 600, 8000.0)));
    send_json(device, r#"{"type":"listen","state":"stop"}"#);
}

fn first_frame(device: &mut Device) {
    while !matches!(device.read().unwrap(), Message::Binary(_)) {}
}

/// 等待服务端真正发出指定数量的下行音频帧，同时保留期间的全部文本消息避免漏检异常句首。
pub(super) fn wait_frames(device: &mut Device, count: usize) -> Vec<Item> {
    let mut items = Vec::new();
    let mut frames = 0;
    while frames < count {
        match device.read().unwrap() {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(text.as_str()).unwrap();
                items.push(Item::Text(value));
            }
            Message::Binary(_) => {
                items.push(Item::Frame);
                frames += 1;
            }
            _ => {}
        }
    }
    items
}

fn interrupted(server: &VoiceServer) -> bool {
    server
        .status()
        .events
        .iter()
        .any(|event| event.text.starts_with("自然插话："))
}

#[test]
fn realtime_barge_replays_head_immediately_and_keeps_only_started_sentences() {
    // 提前编好插话音频，避免调试构建下 Opus 编码耗时挤占“第一句中途打断”的窗口。
    let mut barge_pcm = tone(UP, 500.0, 480, 8000.0);
    barge_pcm.extend(silence(UP, 500));
    let barge = uplink(&barge_pcm);
    for stream in [false, true] {
        let capture = Arc::new(CaptureStream::default());
        let (server, registry, asr, llm) = start_barge(
            true,
            stream.then(|| capture.clone()),
            "讲故事",
            say(&[LONG_FIRST_SENTENCE, "未播出的第二句。"]),
        );
        let mut device = chat_device(&server, &registry, 1);
        begin(&mut device, "realtime");
        // 首句 6000ms = 100 帧（开头突发 5 帧 + 每 60ms 一帧）；等实际发出 15 帧（已过 600ms > 300ms 开播保护，
        // 19*15/100 = 2 字稳保 heard 以“第一”开头，且距第 100 帧第二句仍有约 5 秒余量），不受调度快慢影响。
        let mut before = wait_frames(&mut device, 15);
        // 听到插话先暂停；说完识别出“换话题”才确认打断（此时才发 tts stop）
        send_audio(&mut device, 1, &barge);
        before.extend(collect_items(&mut device));
        let previous = texts(&before);
        assert!(!previous.iter().any(|text| text.contains("未播出的第二句")));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !interrupted(&server) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            interrupted(&server),
            "tts stop may reach the device before the status event is published"
        );
        if stream {
            let deadline = Instant::now() + Duration::from_secs(2);
            while capture.sizes.lock().unwrap().get(1).copied().unwrap_or(0) < 16 * 420
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(
                capture.sizes.lock().unwrap()[1] >= 16 * 420,
                "判停前已经补送到流式识别"
            );
        }
        // 某些固件在 stop 后再次发 start：不能丢掉已经收下的开头。
        send_json(
            &mut device,
            r#"{"type":"listen","state":"start","mode":"realtime"}"#,
        );
        send_audio(&mut device, 1, &uplink(&silence(UP, 500)));
        // n100 起先让大模型判断是不是对小智说的，识别结果在作废原回答（tts stop）之前就已发给设备
        let later = texts(&collect_items(&mut device));
        assert!(
            previous
                .iter()
                .chain(&later)
                .any(|text| text == "听:换话题"),
            "{previous:?} {later:?}"
        );
        if !stream {
            assert!(
                asr.heard.lock().unwrap()[1] >= 16 * 480,
                "整段识别保留插话开头"
            );
        }
        let seen = llm.seen.lock().unwrap();
        let history = &seen[1].0;
        assert_eq!(history[1].content.as_deref(), Some("讲故事"));
        // 只记实际播出来的部分：这句 6 秒，插话时只播了开头；已合成但没播的第二句标为没说出口（n100）
        let reply = history[2].content.as_deref().unwrap();
        let (heard, unsaid) = reply.split_once("【被打断，没说出口的：").expect(reply);
        assert!(heard.starts_with("第一"), "{reply}");
        assert!(
            !heard.contains("第二句"),
            "模型生成已完成但未播内容不能当作已说：{reply}"
        );
        assert!(unsaid.contains("未播出的第二句。"), "{reply}");
        assert!(
            history[0]
                .content
                .as_deref()
                .unwrap()
                .contains("被打断约定"),
            "下一轮提示词说明标记的含义，话题回来时能接上"
        );
        drop(seen);
        assert!(
            server
                .status()
                .timings
                .iter()
                .any(|timing| timing.outcome == "interrupted")
        );
        // 实时模式正常播完后无须另发 start，直接下一句话。
        let mut next = tone(UP, 300.0, 480, 8000.0);
        next.extend(silence(UP, 500));
        send_audio(&mut device, 1, &uplink(&next));
        collect_items(&mut device);
        assert_eq!(llm.seen.lock().unwrap().len(), 3);
    }
}

#[test]
fn disabled_non_realtime_short_bursts_and_startup_guard_do_not_interrupt() {
    for (enabled, mode, wait, speech) in [
        (false, "realtime", 350, 600),
        (true, "auto", 350, 600),
        (true, "manual", 350, 600),
        (true, "realtime", 350, 180),
        (true, "realtime", 0, 600),
    ] {
        let (server, registry, asr, _) =
            start_barge(enabled, None, "讲故事", say(&["第一句。", "第二句。"]));
        let mut device = chat_device(&server, &registry, 1);
        begin(&mut device, mode);
        first_frame(&mut device);
        std::thread::sleep(Duration::from_millis(wait));
        let mut audio = tone(UP, 500.0, speech, 8000.0);
        audio.extend(silence(UP, 180));
        if speech < 400 {
            audio.extend(tone(UP, 500.0, speech, 8000.0));
            audio.extend(silence(UP, 180));
        }
        send_audio(&mut device, 1, &uplink(&audio));
        collect_items(&mut device);
        assert!(
            !interrupted(&server),
            "enabled={enabled} mode={mode} wait={wait} speech={speech}"
        );
        assert_eq!(asr.heard.lock().unwrap().len(), 1);
    }
}

#[test]
fn greetings_and_exit_goodbyes_are_protected() {
    for goodbye in [false, true] {
        let (server, registry, _, _) = start_barge(true, None, "再见", say(&["不用模型。"]));
        let mut device = chat_device(&server, &registry, 1);
        if goodbye {
            begin(&mut device, "realtime");
        } else {
            send_json(
                &mut device,
                r#"{"type":"listen","state":"detect","text":"你好小智"}"#,
            );
            send_json(
                &mut device,
                r#"{"type":"listen","state":"start","mode":"realtime"}"#,
            );
        }
        first_frame(&mut device);
        std::thread::sleep(Duration::from_millis(350));
        send_audio(&mut device, 1, &uplink(&tone(UP, 500.0, 600, 8000.0)));
        collect_items(&mut device);
        assert!(!interrupted(&server));
        if goodbye {
            expect_closed(&mut device);
        }
    }
}

#[test]
fn realtime_can_interrupt_thinking_before_any_audio() {
    let (server, registry, _, llm) = start_barge(true, None, "讲故事", never_answers("原回答。"));
    let mut device = chat_device(&server, &registry, 1);
    begin(&mut device, "realtime");
    assert_eq!(read_json(&mut device)["type"], "stt");
    send_audio(&mut device, 1, &uplink(&tone(UP, 500.0, 480, 8000.0)));
    assert_eq!(texts(&collect_items(&mut device)), ["tts:stop"]);
    send_audio(&mut device, 1, &uplink(&silence(UP, 500)));
    assert!(texts(&collect_items(&mut device)).contains(&"听:换话题".into()));
    assert!(interrupted(&server));
    let seen = llm.seen.lock().unwrap();
    assert_eq!(
        seen[1]
            .0
            .iter()
            .filter(|message| message.role == Role::Assistant)
            .count(),
        0
    );
}

/// 回答播到一半用户应了一声“嗯嗯”：先暂停，识别出只是附和就接着把话说完，不打断、不进历史。
#[test]
fn backchannel_during_playback_pauses_then_resumes_the_answer() {
    let (server, registry, asr, llm) =
        start_barge(true, None, "讲故事", say(&["第一句。", "后面的第二句。"]));
    asr.replies.lock().unwrap()[1] = Ok("嗯嗯。".into());
    let mut device = chat_device(&server, &registry, 1);
    begin(&mut device, "realtime");
    first_frame(&mut device);
    std::thread::sleep(Duration::from_millis(350));
    let mut hum = tone(UP, 500.0, 480, 8000.0);
    hum.extend(silence(UP, 500));
    send_audio(&mut device, 1, &uplink(&hum));
    let rest = texts(&collect_items(&mut device));
    assert!(
        rest.contains(&"句:后面的第二句。".into()),
        "附和之后接着说完：{rest:?}"
    );
    assert!(!rest.iter().any(|text| text.starts_with("听:")), "{rest:?}");
    assert_eq!(asr.heard.lock().unwrap().len(), 2, "插话照常送去识别");
    assert_eq!(llm.seen.lock().unwrap().len(), 1, "附和不交给大模型");
    assert!(!interrupted(&server));
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|event| event.text.contains("只是附和，接着说"))
    );
}

#[test]
fn invalid_barge_duration_is_rejected_before_listening() {
    for ms in [0, 299, 601, u32::MAX] {
        let config = ServerConfig {
            barge_in_ms: ms,
            ..Default::default()
        };
        assert!(
            VoiceServer::start(config, Arc::new(FakeRegistry::default()))
                .err()
                .unwrap()
                .contains("插话时长")
        );
    }
}

/// 播报暂停等待自然插话结果时若识别报错：记录警告并继续原回答，绝不能播报错话术把好好的原回答杀掉。
#[test]
fn barge_asr_error_during_pause_resumes_paused_answer() {
    let (server, registry, asr, llm) =
        start_barge(true, None, "讲故事", say(&["第一句。", "后面的第二句。"]));
    asr.replies.lock().unwrap()[1] = Err(ProviderError::new("asr boom"));
    let mut device = chat_device(&server, &registry, 1);
    begin(&mut device, "realtime");
    first_frame(&mut device);
    std::thread::sleep(Duration::from_millis(350));
    let mut barge = tone(UP, 500.0, 480, 8000.0);
    barge.extend(silence(UP, 500));
    send_audio(&mut device, 1, &uplink(&barge));
    let rest = texts(&collect_items(&mut device));
    assert!(
        rest.contains(&"句:后面的第二句。".into()),
        "插话识别出错后应继续原回答：{rest:?}"
    );
    assert!(
        !rest.iter().any(|text| text.starts_with("听:")),
        "识别失败不应误当作真插话：{rest:?}"
    );
    assert_eq!(asr.heard.lock().unwrap().len(), 2);
    assert_eq!(llm.seen.lock().unwrap().len(), 1);
    assert!(!interrupted(&server));
    let events = server.status().events;
    assert!(
        events
            .iter()
            .any(|event| event.text.contains("插话识别出错，继续原回答")),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|event| event.text.contains("识别失败，接着说")),
        "{events:?}"
    );
}

/// 暂停播报并处于插话拾音期间收到 abort：立即停播并将残留 Listening 清回 Idle，后续静音不再误触发新轮次。
#[test]
fn abort_during_paused_barge_listening_clears_buffer_and_stops_tts() {
    let (server, registry, asr, llm) =
        start_barge(true, None, "讲故事", say(&["第一句。", "未播出的第二句。"]));
    let mut device = chat_device(&server, &registry, 1);
    begin(&mut device, "realtime");
    first_frame(&mut device);
    std::thread::sleep(Duration::from_millis(350));
    send_audio(&mut device, 1, &uplink(&tone(UP, 500.0, 480, 8000.0)));
    send_json(
        &mut device,
        r#"{"type":"abort","reason":"wake_word_detected"}"#,
    );
    let items = texts(&collect_items(&mut device));
    assert!(items.contains(&"tts:stop".into()), "{items:?}");
    assert!(
        !items.iter().any(|text| text.contains("未播出的第二句")),
        "{items:?}"
    );
    // 此前积压在 paused-listening 里的 480ms 人声已被清掉，之后发静音不会误提交第二轮识别
    send_audio(&mut device, 1, &uplink(&silence(UP, 600)));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(asr.heard.lock().unwrap().len(), 1, "残留录音不应再送识别");
    assert_eq!(llm.seen.lock().unwrap().len(), 1, "残留录音不应触发大模型");
}

/// 实时模式开启自然插话且由静音判停进入思考时：短续说（160–400ms）照常合并重认，不漏工具闸门，也不多发 tts stop。
#[test]
fn realtime_barge_thinking_continuation_merges_short_follow_up_and_gates_tools() {
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("帮我把功率调到".into()),
            Ok("帮我把功率调到八十".into()),
        ])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([call("get_time"), say(&["调好了。"])])),
        ..Default::default()
    });
    let tools = Arc::new(FakeTools::default());
    let conversation = Conversation::new(
        asr.clone(),
        llm.clone(),
        Arc::new(LongTts),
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
            barge_in: true,
            barge_in_ms: 400,
            ..Default::default()
        },
        registry.clone(),
    )
    .unwrap();
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"realtime"}"#,
    );
    let mut first = tone(UP, 300.0, 600, 8000.0);
    first.extend(silence(UP, 600));
    send_audio(&mut device, 1, &uplink(&first));
    assert_eq!(read_json(&mut device)["text"], "帮我把功率调到");
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        tools.calls.lock().unwrap().is_empty(),
        "抢跑闸门未放行不应调工具"
    );

    // 240ms 短续说（大于 follow 160ms，小于 barge_in_ms 400ms），过去在 realtime+barge_in 下会被丢弃或退化
    let mut second = tone(UP, 300.0, 240, 8000.0);
    second.extend(silence(UP, 600));
    send_audio(&mut device, 1, &uplink(&second));
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:帮我把功率调到八十",
            "tts:start",
            "句:调好了。",
            "tts:stop"
        ]
    );
    let heard = asr.heard.lock().unwrap().clone();
    assert_eq!(heard.len(), 2);
    assert!(heard[1] > heard[0], "合并前后两段重新识别：{heard:?}");
    assert!(
        tools.calls.lock().unwrap().is_empty(),
        "被放弃轮的工具未执行"
    );
    let seen = llm.seen.lock().unwrap();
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

/// 回答播到一半被插话：先暂停，此时还在生成的这一轮后面才要发起的工具调用必须停住——
/// 插话确认是真打断就一次都不执行；只是附和就接着说完并照常执行一次。
fn assert_paused_answer_tool_gate_after_barge(barge_text: &str, expected_calls: usize) {
    struct GatedLlm {
        release_tool_call: Arc<tokio::sync::Notify>,
        tool_call_sent: Arc<std::sync::atomic::AtomicBool>,
        round: std::sync::atomic::AtomicUsize,
    }

    impl Llm for GatedLlm {
        fn chat<'a>(
            &'a self,
            _messages: &'a [ChatMessage],
            _tools: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            let round = self
                .round
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let release = self.release_tool_call.clone();
            let sent = self.tool_call_sent.clone();
            Box::pin(async move {
                if round == 0 {
                    // 先吐出两句进入播放，再等会话确认“已暂停播放并关闭闸门”后才返回工具调用，
                    // 避免依赖固定 wall-clock sleep 导致高负载 CI 上工具调用抢在暂停之前返回。
                    let _ = deltas.send("第一句。".to_owned());
                    let _ = deltas.send("第二句。".to_owned());
                    release.notified().await;
                    sent.store(true, std::sync::atomic::Ordering::Release);
                    Ok(LlmReply {
                        text: "第一句。第二句。".into(),
                        tool_calls: vec![ToolCall::new("call-get_time", "get_time", "{}")],
                        usage: None,
                    })
                } else {
                    let _ = deltas.send("好。".to_owned());
                    Ok(LlmReply {
                        text: "好。".into(),
                        tool_calls: Vec::new(),
                        usage: None,
                    })
                }
            })
        }
    }

    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("讲故事".into()), Ok(barge_text.into())])),
        ..Default::default()
    });
    let release_tool_call = Arc::new(tokio::sync::Notify::new());
    let tool_call_sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let llm = Arc::new(GatedLlm {
        release_tool_call: release_tool_call.clone(),
        tool_call_sent: tool_call_sent.clone(),
        round: std::sync::atomic::AtomicUsize::new(0),
    });
    let tools = Arc::new(FakeTools::default());
    let conversation = Conversation::new(
        asr.clone(),
        llm,
        Arc::new(LongTts),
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
            barge_in: true,
            barge_in_ms: 400,
            ..Default::default()
        },
        registry.clone(),
    )
    .unwrap();
    // 提前编好人声与静音帧，避免调试构建下 Opus 编码耗时挤占时序窗口。
    let barge_voice = uplink(&tone(UP, 500.0, 600, 8000.0));
    let barge_silence = uplink(&silence(UP, 500));

    let mut device = chat_device(&server, &registry, 1);
    begin(&mut device, "realtime");
    first_frame(&mut device);
    // 跳过开播后 300ms 的插话保护期。
    std::thread::sleep(Duration::from_millis(350));
    send_audio(&mut device, 1, &barge_voice);
    wait_until("插话触发暂停播放并关闭第一轮闸门", || {
        server
            .status()
            .events
            .iter()
            .any(|event| event.text.starts_with("听到插话，先暂停播放"))
    });
    assert!(
        tools.calls.lock().unwrap().is_empty(),
        "插话“{barge_text}”刚暂停播放时不应已执行工具"
    );

    // 确认已处于“已暂停、还没决定”窗口后，再放行第一轮的工具调用并观察其必须被闸门拦住。
    release_tool_call.notify_one();
    wait_until("第一轮大模型已返回工具调用", || {
        tool_call_sent.load(std::sync::atomic::Ordering::Acquire)
    });
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        tools.calls.lock().unwrap().is_empty(),
        "插话“{barge_text}”尚未判定前，被暂停回答不应执行工具调用"
    );

    // 送入静音判停，完成插话识别与打断/附和判定。
    send_audio(&mut device, 1, &barge_silence);
    let deadline = Instant::now() + Duration::from_secs(8);
    while asr.heard.lock().unwrap().len() < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        asr.heard.lock().unwrap().len() >= 2,
        "插话“{barge_text}”应已完成二次识别"
    );
    if expected_calls > 0 {
        wait_until("附和插话恢复后执行原计划工具调用", || {
            tools.calls.lock().unwrap().len() >= expected_calls
        });
    } else {
        wait_until("打断插话判定完成并中止原回答", || {
            interrupted(&server)
        });
    }
    // 保留负向观察窗：打断分支确认零执行，附和分支确认仅执行一次绝不重复执行。
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        tools.calls.lock().unwrap().len(),
        expected_calls,
        "插话“{barge_text}”之后的工具执行次数"
    );
    drop(server);
}

#[test]
fn paused_answer_cannot_start_tools_until_barge_in_decided_interrupt() {
    assert_paused_answer_tool_gate_after_barge("换话题", 0);
}

#[test]
fn paused_answer_cannot_start_tools_until_barge_in_decided_backchannel() {
    assert_paused_answer_tool_gate_after_barge("嗯嗯。", 1);
}

/// 记下每次请求给了大模型哪些工具（检查“不是对我说的”选项只在自动 / 实时拾音时出现）。
struct NamesLlm {
    inner: FakeLlm,
    tools: Mutex<Vec<Vec<String>>>,
}

impl Llm for NamesLlm {
    fn chat<'a>(
        &'a self,
        messages: &'a [ChatMessage],
        tools: &'a [ToolSpec],
        deltas: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
        self.tools
            .lock()
            .unwrap()
            .push(tools.iter().map(|tool| tool.name.clone()).collect());
        self.inner.chat(messages, tools, deltas)
    }
}

fn start_addressee(
    barge_in: bool,
    heard: &[&str],
    rounds: Vec<Round>,
) -> (VoiceServer, Arc<FakeRegistry>, Arc<NamesLlm>) {
    let (server, registry, llm, _) = start_addressee_with_tools(barge_in, heard, rounds);
    (server, registry, llm)
}

fn start_addressee_with_tools(
    barge_in: bool,
    heard: &[&str],
    rounds: Vec<Round>,
) -> (
    VoiceServer,
    Arc<FakeRegistry>,
    Arc<NamesLlm>,
    Arc<FakeTools>,
) {
    let tools = Arc::new(FakeTools::default());
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(heard.iter().map(|text| Ok((*text).to_owned())).collect()),
        ..Default::default()
    });
    let llm = Arc::new(NamesLlm {
        inner: FakeLlm {
            rounds: Mutex::new(rounds.into()),
            ..Default::default()
        },
        tools: Mutex::default(),
    });
    let conversation = Conversation::new(
        asr,
        llm.clone(),
        Arc::new(LongTts),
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
            barge_in,
            barge_in_ms: 400,
            ..Default::default()
        },
        registry.clone(),
    )
    .unwrap();
    (server, registry, llm, tools)
}

fn said_anywhere(messages: &[ChatMessage], needle: &str) -> bool {
    messages.iter().any(|message| {
        message
            .content
            .as_deref()
            .is_some_and(|text| text.contains(needle))
    })
}

/// n100：小智说着话，用户转头跟旁人说了一句——大模型判断不是对小智说的，被暂停的回答接着说完，
/// 这句话不进历史；原回答完整记入历史。
#[test]
fn speech_to_someone_else_while_speaking_lets_the_paused_answer_carry_on() {
    let (server, registry, llm) = start_addressee(
        true,
        &["讲故事", "老婆把螺丝刀递给我", "现在几点"],
        vec![
            say(&["第一句。", "第二句。"]),
            call("stay_silent"),
            say(&["三点。"]),
        ],
    );
    let mut device = chat_device(&server, &registry, 1);
    begin(&mut device, "realtime");
    first_frame(&mut device);
    std::thread::sleep(Duration::from_millis(350));
    let mut aside = tone(UP, 500.0, 480, 8000.0);
    aside.extend(silence(UP, 500));
    send_audio(&mut device, 1, &uplink(&aside));
    let items = texts(&collect_items(&mut device));
    assert!(
        items.contains(&"句:第二句。".into()),
        "原回答接着说完：{items:?}"
    );
    assert_eq!(
        items.iter().filter(|text| *text == "tts:stop").count(),
        1,
        "{items:?}"
    );
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|event| event.text == "插话不是对小智说的，接着说")
    );
    assert!(llm.tools.lock().unwrap()[1].contains(&"stay_silent".into()));
    // 实时模式接着说下一句：历史里有完整的原回答，没有跟旁人说的那句
    let mut next = tone(UP, 300.0, 480, 8000.0);
    next.extend(silence(UP, 500));
    send_audio(&mut device, 1, &uplink(&next));
    collect_items(&mut device);
    let seen = llm.inner.seen.lock().unwrap();
    let history = &seen[2].0;
    assert!(!said_anywhere(history, "螺丝刀"), "{history:?}");
    assert!(
        history
            .iter()
            .any(|message| message.content.as_deref() == Some("第一句。第二句。")),
        "{history:?}"
    );
    assert!(!said_anywhere(&history[1..], "被打断"));
}

/// n100：自动拾音下小智说完后旁人说了一句：不回应（不发 tts start），也不进历史；之后对小智说的照常回答。
#[test]
fn speech_to_someone_else_after_an_answer_gets_no_reply() {
    let (server, registry, llm) = start_addressee(
        false,
        &["讲故事", "你先去吃饭吧", "现在几点"],
        vec![say(&["好的。"]), call("stay_silent"), say(&["三点。"])],
    );
    let mut device = chat_device(&server, &registry, 1);
    let listen = r#"{"type":"listen","state":"start","mode":"auto"}"#;
    let mut speech = tone(UP, 300.0, 600, 8000.0);
    speech.extend(silence(UP, 700));
    send_json(&mut device, listen);
    send_audio(&mut device, 1, &uplink(&speech));
    collect_items(&mut device);
    // 固件播完重新拾音：先是旁人的一句，再是对小智说的一句
    send_json(&mut device, listen);
    send_audio(&mut device, 1, &uplink(&speech));
    wait_until(
        "旁人话语已判定非对小智说并回到自动拾音",
        || {
            let status = server.status();
            status
                .events
                .iter()
                .any(|event| event.text.starts_with("这句不是对小智说的"))
                && status.sessions.iter().any(|s| s.state == "listening")
        },
    );
    send_audio(&mut device, 1, &uplink(&speech));
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:你先去吃饭吧",
            "听:现在几点",
            "tts:start",
            "句:三点。",
            "tts:stop"
        ]
    );
    let seen = llm.inner.seen.lock().unwrap();
    assert!(!said_anywhere(&seen[2].0, "吃饭"));
    drop(seen);
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|event| event.text.starts_with("这句不是对小智说的"))
    );
}

/// 按键说话（manual）一定是对小智说的：不给“不是对我说的”选项。
#[test]
fn push_to_talk_never_offers_staying_silent() {
    let (server, registry, llm) = start_addressee(false, &["讲故事"], vec![say(&["好的。"])]);
    let mut device = chat_device(&server, &registry, 1);
    begin(&mut device, "manual");
    collect_items(&mut device);
    let tools = llm.tools.lock().unwrap();
    assert!(!tools[0].contains(&"stay_silent".into()), "{tools:?}");
    assert!(tools[0].contains(&"end_conversation".into()));
}

/// 审查修正：`stay_silent` 混在别的工具里（比如大模型同时调了急停）时不当真，别的工具照常执行。
#[test]
fn staying_silent_never_swallows_other_tools_in_the_same_batch() {
    let (server, registry, _, tools) = start_addressee_with_tools(
        false,
        &["快把激光关掉"],
        vec![
            Round::Reply {
                deltas: Vec::new(),
                calls: vec![
                    ToolCall::new("call-silent", "stay_silent", "{}"),
                    ToolCall::new("call-stop", "laser_safe_action_tool", "{}"),
                ],
                delay_ms: 0,
            },
            say(&["已经停了。"]),
        ],
    );
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut speech = tone(UP, 300.0, 600, 8000.0);
    speech.extend(silence(UP, 700));
    send_audio(&mut device, 1, &uplink(&speech));
    let items = texts(&collect_items(&mut device));
    assert!(items.contains(&"句:已经停了。".into()), "{items:?}");
    let calls = tools.calls.lock().unwrap();
    assert!(
        calls
            .iter()
            .any(|(name, _)| name == "laser_safe_action_tool"),
        "{calls:?}"
    );
    assert!(!calls.iter().any(|(name, _)| name == "stay_silent"));
}

/// 审查修正：已经执行过工具后才调 `stay_silent`，当这一轮正常结束（不当成“不是对我说的”丢掉整轮）。
#[test]
fn staying_silent_after_a_tool_round_ends_the_turn_normally() {
    let (server, registry, llm, tools) = start_addressee_with_tools(
        false,
        &["现在几点", "好的谢谢"],
        vec![call("get_time"), call("stay_silent"), say(&["不客气。"])],
    );
    let mut device = chat_device(&server, &registry, 1);
    let listen = r#"{"type":"listen","state":"start","mode":"auto"}"#;
    let mut speech = tone(UP, 300.0, 600, 8000.0);
    speech.extend(silence(UP, 700));
    send_json(&mut device, listen);
    send_audio(&mut device, 1, &uplink(&speech));
    wait_until(
        "执行过工具的无声轮次正常收尾并回到自动拾音",
        || {
            let status = server.status();
            status.timings.iter().any(|t| t.outcome == "done")
                && status.sessions.iter().any(|s| s.state == "listening")
        },
    );
    assert!(
        !server
            .status()
            .events
            .iter()
            .any(|event| event.text.starts_with("这句不是对小智说的")),
        "执行过工具的轮次不能当成没听见"
    );
    send_audio(&mut device, 1, &uplink(&speech));
    collect_items(&mut device);
    assert_eq!(tools.calls.lock().unwrap().len(), 1);
    // 这一轮（问题 + 工具调用与结果）照常进了历史
    let seen = llm.inner.seen.lock().unwrap();
    assert!(said_anywhere(&seen[2].0, "现在几点"), "{:?}", seen[2].0);
}

#[test]
fn ultra_faint_far_field_drops_bystander_chatter_but_never_swallows_stop_or_addressed_speech() {
    use crate::conversation::{ToolLatch, TurnEvent, TurnGate, TurnInput, spawn_turn_gated};

    let rt = tokio::runtime::Runtime::new().unwrap();
    let run_case = |asr_text: &str, pcm: Vec<i16>, allow_silent: bool| {
        let asr = Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok(asr_text.to_owned())])),
            ..Default::default()
        });
        let llm = Arc::new(FakeLlm {
            rounds: Mutex::new(VecDeque::from([say(&["收到。"])])),
            ..FakeLlm::default()
        });
        let tools = Arc::new(FakeTools::default());
        let conversation = Arc::new(Conversation::new(
            asr,
            llm.clone(),
            Arc::new(FakeTts::default()),
            tools.clone(),
            ConversationSettings::default(),
        ));
        let (_release, gate_rx) = tokio::sync::watch::channel(true);
        let events = rt.block_on(async {
            let (handle, mut rx) = spawn_turn_gated(
                conversation,
                ToolContext {
                    device_id: "far-field-test".into(),
                    session_id: "s1".into(),
                    requested_at: std::time::Instant::now(),
                },
                TurnInput::Utterance {
                    pcm,
                    sample_rate: UP,
                    stream: None,
                },
                Vec::new(),
                None,
                None,
                Some(TurnGate {
                    release: gate_rx,
                    tool_latch: Arc::new(ToolLatch::default()),
                    speculative: false,
                    hold_llm: false,
                    fresh_history: Arc::default(),
                    allow_silent,
                    allow_background: false,
                    command_hint: Arc::default(),
                    command_hint_until: None,
                    far_field_reference_peak: None,
                }),
            );
            let mut out = Vec::new();
            while let Some(ev) = rx.recv().await {
                out.push(ev);
            }
            let _ = handle.await;
            out
        });
        let llm_calls = llm.seen.lock().unwrap().clone();
        let tool_calls = tools.calls.lock().unwrap().clone();
        (events, llm_calls, tool_calls)
    };

    // 1. 极低电平远场旁人闲聊（peak ≈ 0.015）：不调大模型、直接 NotForMe 且不下发屏幕 stt
    let ultra_faint = tone(UP, 300.0, 300, 500.0);
    let (events, llm_calls, _) = run_case("说到底，就是想挣钱。", ultra_faint.clone(), true);
    assert!(
        events.iter().any(|e| matches!(e, TurnEvent::NotForMe)),
        "极低电平远场旁人应返回 NotForMe"
    );
    assert!(
        !events.iter().any(|e| matches!(e, TurnEvent::Heard(_))),
        "极低电平静默丢弃不应把旁人文字推上屏幕"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, TurnEvent::RawHeard { .. })),
        "极低电平底噪识别幻觉不应写入桌面聊天记录"
    );
    assert!(llm_calls.is_empty(), "不应调用大模型: {llm_calls:?}");

    // 2. 安全红线：同等极低电平下喊“停”仍必须立刻执行急停快路径
    let (events, llm_calls, tool_calls) = run_case("停", ultra_faint.clone(), true);
    assert!(
        !events.iter().any(|e| matches!(e, TurnEvent::NotForMe)),
        "远场低音量喊停绝不能被静默丢弃"
    );
    assert!(llm_calls.is_empty(), "停止应走 0ms 快路径");
    assert!(
        tool_calls
            .iter()
            .any(|(name, _)| name == "laser_safe_action_tool"),
        "远场喊停必须触发安全停止工具: {tool_calls:?}"
    );

    // 3. 显式呼叫小智/MOSS、非整句急停/关光口语，或关闭 allow_silent（按键模式）时即使极低电平也照常放行
    let (_, llm_calls, _) = run_case("小智，帮我看一下", ultra_faint.clone(), true);
    assert_eq!(llm_calls.len(), 1, "显式呼唤小智必须豁免");
    let (_, llm_calls, _) = run_case("快停下来", ultra_faint.clone(), true);
    assert_eq!(llm_calls.len(), 1, "远场非整句停止指令必须豁免");
    let (_, llm_calls, _) = run_case("赶紧关光", ultra_faint.clone(), true);
    assert_eq!(llm_calls.len(), 1, "远场关光指令必须豁免");
    let (_, llm_calls, _) = run_case("说到底，就是想挣钱。", ultra_faint.clone(), false);
    assert_eq!(llm_calls.len(), 1, "关闭旁人静默/按键说话不应丢弃");
    // 远处旁人一句“再说一遍”不重播上一句回答（n211）；按键说话照常走重说
    let (events, _, _) = run_case("再说一遍", ultra_faint.clone(), true);
    assert!(
        events.iter().any(|e| matches!(e, TurnEvent::NotForMe)),
        "极低电平的“再说一遍”按旁人处理: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, TurnEvent::Route("fast_repeat")))
    );
    let (events, _, _) = run_case("再说一遍", ultra_faint, false);
    assert!(!events.iter().any(|e| matches!(e, TurnEvent::NotForMe)));

    // 4. 偏弱远场（peak ≈ 0.067，短突发有声）不硬丢，但在当轮动态系统块附上旁人规则与声学提示
    let mut weak = silence(UP, 300);
    weak.extend(tone(UP, 300.0, 20, 2200.0));
    weak.extend(silence(UP, 300));
    let (_, llm_calls, _) = run_case("刚拿个盒子给他买。", weak, true);
    assert_eq!(llm_calls.len(), 1);
    let weak_msgs = &llm_calls[0].0;
    assert!(
        !weak_msgs[0]
            .content
            .as_deref()
            .unwrap_or("")
            .contains("声学提示"),
        "声学提示应进当轮动态块，不污染前缀缓存 messages[0]"
    );
    assert!(
        said_anywhere(weak_msgs, "旁人静默规则") && said_anywhere(weak_msgs, "声学提示"),
        "偏弱远场应附带旁人规则与声学低音量提示: {weak_msgs:?}"
    );

    // 5. 正常近场轻声（peak ≈ 0.107，带前后静音）：只附旁人规则，不附声学弱音提示
    let mut normal_quiet = silence(UP, 800);
    normal_quiet.extend(tone(UP, 300.0, 240, 3500.0));
    normal_quiet.extend(silence(UP, 400));
    let (_, llm_calls, _) = run_case("你好。", normal_quiet, true);
    assert_eq!(llm_calls.len(), 1);
    let normal_msgs = &llm_calls[0].0;
    assert!(said_anywhere(normal_msgs, "旁人静默规则"));
    assert!(
        !said_anywhere(normal_msgs, "声学提示"),
        "正常轻声不应误标远场弱音: {normal_msgs:?}"
    );
}

#[test]
fn asr_template_hallucinations_are_ignored_before_llm_while_tagged_real_text_is_kept() {
    use crate::conversation::{TurnEvent, TurnInput, spawn_turn};

    let rt = tokio::runtime::Runtime::new().unwrap();
    for hallucination in ["system", "Assistant.", "<|im_start|>system<|im_end|>"] {
        let asr = Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok(hallucination.to_owned())])),
            ..Default::default()
        });
        let llm = Arc::new(FakeLlm {
            rounds: Mutex::new(VecDeque::from([say(&["不应该回复。"])])),
            ..FakeLlm::default()
        });
        let conversation = Arc::new(Conversation::new(
            asr,
            llm.clone(),
            Arc::new(FakeTts::default()),
            Arc::new(FakeTools::default()),
            ConversationSettings::default(),
        ));
        let events = rt.block_on(async {
            let (handle, mut rx) = spawn_turn(
                conversation,
                ToolContext {
                    device_id: "asr-clean-test".into(),
                    session_id: "s1".into(),
                    requested_at: std::time::Instant::now(),
                },
                TurnInput::Utterance {
                    pcm: tone(UP, 300.0, 240, 8000.0),
                    sample_rate: UP,
                    stream: None,
                },
                Vec::new(),
                None,
            );
            let mut out = Vec::new();
            while let Some(ev) = rx.recv().await {
                out.push(ev);
            }
            let _ = handle.await;
            out
        });
        assert!(
            events.iter().any(|e| matches!(e, TurnEvent::Ignored)),
            "{hallucination} 应被静默忽略"
        );
        assert!(
            llm.seen.lock().unwrap().is_empty(),
            "{hallucination} 不应送进大模型"
        );
    }

    // 正常句子带有控制标签且正文含英文词 system：剥标签后正常送大模型
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok(
            "<|asr_text|>查一下 system 状态<|im_end|>".to_owned(),
        )])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["状态正常。"])])),
        ..FakeLlm::default()
    });
    let conversation = Arc::new(Conversation::new(
        asr,
        llm.clone(),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
        ConversationSettings::default(),
    ));
    rt.block_on(async {
        let (handle, mut rx) = spawn_turn(
            conversation,
            ToolContext {
                device_id: "asr-clean-test".into(),
                session_id: "s2".into(),
                requested_at: std::time::Instant::now(),
            },
            TurnInput::Utterance {
                pcm: tone(UP, 300.0, 240, 8000.0),
                sample_rate: UP,
                stream: None,
            },
            Vec::new(),
            None,
        );
        while rx.recv().await.is_some() {}
        let _ = handle.await;
    });
    let seen = llm.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(
        seen[0]
            .0
            .iter()
            .any(|m| m.content.as_deref() == Some("查一下 system 状态")),
        "应剥离控制标签并保留正文: {:?}",
        seen[0].0
    );
}

#[test]
fn tagged_fast_stop_and_kws_stop_with_template_artifact_still_trigger_emergency_stop() {
    use crate::conversation::{
        FastStopSource, ToolLatch, TurnEvent, TurnGate, TurnInput, spawn_turn, spawn_turn_gated,
    };
    use moss_voice_providers::local::CommandKeyword;

    let rt = tokio::runtime::Runtime::new().unwrap();

    // 1. 审查回归：FastStop 携带未剥标签的原始中间文本（如 `<|asr_text|>停`）时必须剥标签并执行急停
    let tools_fast = Arc::new(FakeTools::default());
    let conv_fast = Arc::new(Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(FakeLlm::default()),
        Arc::new(FakeTts::default()),
        tools_fast.clone(),
        ConversationSettings::default(),
    ));
    let events_fast = rt.block_on(async {
        let (handle, mut rx) = spawn_turn(
            conv_fast,
            ToolContext {
                device_id: "fast-stop-tag".into(),
                session_id: "s1".into(),
                requested_at: std::time::Instant::now(),
            },
            TurnInput::FastStop {
                text: "<|asr_text|>停".into(),
                source: FastStopSource::Interim,
            },
            Vec::new(),
            None,
        );
        let mut out = Vec::new();
        while let Some(ev) = rx.recv().await {
            out.push(ev);
        }
        let _ = handle.await;
        out
    });
    assert!(
        tools_fast
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|(name, _)| name == "laser_safe_action_tool"),
        "带控制标签的 FastStop 必须执行急停工具"
    );
    assert!(
        events_fast
            .iter()
            .any(|e| matches!(e, TurnEvent::Heard(text) if text == "停")),
        "FastStop 上屏文字应剥离标签: {events_fast:?}"
    );

    // 2. 审查回归：ASR 吐出纯控制标签 `<|endoftext|>` 或孤立 `system`、但 KWS 听到 Stop 时，
    //    必须允许 KWS 融合救回“停”并立即执行急停，绝不被模板幻觉判定吞掉。
    for raw in ["<|endoftext|>", "system"] {
        let asr = Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok(raw.to_owned())])),
            ..Default::default()
        });
        let tools_kws = Arc::new(FakeTools::default());
        let conv_kws = Arc::new(Conversation::new(
            asr,
            Arc::new(FakeLlm::default()),
            Arc::new(FakeTts::default()),
            tools_kws.clone(),
            ConversationSettings::default(),
        ));
        let (_release, gate_rx) = tokio::sync::watch::channel(true);
        let events_kws = rt.block_on(async {
            let (handle, mut rx) = spawn_turn_gated(
                conv_kws,
                ToolContext {
                    device_id: "kws-rescue-tag".into(),
                    session_id: "s2".into(),
                    requested_at: std::time::Instant::now(),
                },
                TurnInput::Utterance {
                    // 哪怕在极低电平远场下，KWS 救回的急停也必须 100% 放行
                    pcm: tone(UP, 300.0, 240, 500.0),
                    sample_rate: UP,
                    stream: None,
                },
                Vec::new(),
                None,
                None,
                Some(TurnGate {
                    release: gate_rx,
                    tool_latch: Arc::new(ToolLatch::default()),
                    speculative: false,
                    hold_llm: false,
                    fresh_history: Arc::default(),
                    allow_silent: true,
                    allow_background: false,
                    command_hint: Arc::new(Mutex::new(Some(CommandKeyword::Stop))),
                    command_hint_until: None,
                    far_field_reference_peak: None,
                }),
            );
            let mut out = Vec::new();
            while let Some(ev) = rx.recv().await {
                out.push(ev);
            }
            let _ = handle.await;
            out
        });
        assert!(
            !events_kws
                .iter()
                .any(|e| matches!(e, TurnEvent::Ignored | TurnEvent::NotForMe)),
            "KWS 命中 Stop 时不得被模板幻觉或远场过滤吞掉（raw={raw}）: {events_kws:?}"
        );
        assert!(
            tools_kws
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(name, _)| name == "laser_safe_action_tool"),
            "KWS 救回的急停必须调用安全停止工具（raw={raw}）"
        );
    }
}

/// 实机复现回归（2026-12-02 Windows 对话）：
/// 1) 某句日常问话被误判 `stay_silent` 后，紧接着追问“为啥不回答呀？”或催促“不是你倒是回答呀”时，
///    本轮不再暴露 `stay_silent`，且自动附上刚刚被静默的原话供大模型补答（不失忆答非所问）；
/// 2) 即使大模型违规硬调 `stay_silent`，催促轮次也不会静默吞掉。
#[test]
fn urging_followup_disables_stay_silent_and_recovers_recent_silenced_utterance() {
    let (server, registry, llm) = start_addressee(
        false,
        &[
            "你知道今天发生了啥事儿吧？",
            "为啥不回答呀？",
            "不是你，到时候回答呀，哥们儿。",
        ],
        vec![
            call("stay_silent"),
            say(&["今天的事我还不清楚，你说说看。"]),
            call("stay_silent"),
            say(&["听着呢，你说。"]),
        ],
    );
    let mut device = chat_device(&server, &registry, 1);
    let listen = r#"{"type":"listen","state":"start","mode":"auto"}"#;
    let mut speech = tone(UP, 300.0, 600, 8000.0);
    speech.extend(silence(UP, 700));

    // 第 1 轮被模型误调 stay_silent 静默跳过
    send_json(&mut device, listen);
    send_audio(&mut device, 1, &uplink(&speech));
    wait_until("第 1 轮已静默收尾并回到自动拾音", || {
        let status = server.status();
        status
            .events
            .iter()
            .any(|e| e.text.starts_with("这句不是对小智说的"))
            && status.sessions.iter().any(|s| s.state == "listening")
    });

    // 第 2 轮追问“为啥不回答呀？”：不提供 stay_silent，且动态块补入第 1 轮原话
    send_audio(&mut device, 1, &uplink(&speech));
    let items = texts(&collect_items(&mut device));
    assert!(
        items.contains(&"句:今天的事我还不清楚，你说说看。".into()),
        "{items:?}"
    );
    {
        let tools = llm.tools.lock().unwrap();
        assert!(
            !tools[1].contains(&"stay_silent".into()),
            "追问为何不回答时不得再给 stay_silent: {:?}",
            tools[1]
        );
        let seen = llm.inner.seen.lock().unwrap();
        assert!(
            said_anywhere(&seen[1].0, "你知道今天发生了啥事儿吧？"),
            "追问为何不回答时应补入刚被静默的原话: {:?}",
            seen[1].0
        );
    }

    // 第 3 轮催促“不是你，到时候回答呀，哥们儿。”：即便假模型仍返回 stay_silent，也会被拦回要求正常回答
    send_json(&mut device, listen);
    send_audio(&mut device, 1, &uplink(&speech));
    let items3 = texts(&collect_items(&mut device));
    assert!(items3.contains(&"句:听着呢，你说。".into()), "{items3:?}");
}

/// 边界回归：小智正在播报回答时旁人打电话说“喂你听见没”（`hold_llm == true`），
/// 不误判为催促小智说话，仍保留 `stay_silent` 让原回答接着播完。
#[test]
fn phone_call_with_hear_me_while_speaking_still_keeps_stay_silent() {
    let (server, registry, llm) = start_addressee(
        true,
        &["讲故事", "喂老王你听见没"],
        vec![say(&["第一句。", "第二句。"]), call("stay_silent")],
    );
    let mut device = chat_device(&server, &registry, 1);
    begin(&mut device, "realtime");
    first_frame(&mut device);
    std::thread::sleep(Duration::from_millis(350));
    let mut aside = tone(UP, 500.0, 480, 8000.0);
    aside.extend(silence(UP, 500));
    send_audio(&mut device, 1, &uplink(&aside));
    let items = texts(&collect_items(&mut device));
    assert!(
        items.contains(&"句:第二句。".into()),
        "播报中途旁人打电话含“听见”时应保留 stay_silent 并接着说完：{items:?}"
    );
    assert!(
        llm.tools.lock().unwrap()[1].contains(&"stay_silent".into()),
        "hold_llm 插话判定不得剥离 stay_silent"
    );
}

#[test]
fn native_web_search_llm_waits_for_turn_gate_release_and_never_fires_when_abandoned() {
    use crate::conversation::{ToolLatch, TurnEvent, TurnGate, TurnInput, spawn_turn_gated};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct WebSearchCountingLlm {
        calls: AtomicUsize,
    }
    impl Llm for WebSearchCountingLlm {
        fn chat<'a>(
            &'a self,
            _messages: &'a [ChatMessage],
            _tools: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> moss_voice_providers::BoxFuture<'a, Result<LlmReply, ProviderError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let _ = deltas.send("联网结果已返回。".into());
            Box::pin(async {
                Ok(LlmReply {
                    text: "联网结果已返回。".into(),
                    tool_calls: Vec::new(),
                    usage: None,
                })
            })
        }

        fn uses_native_web_search(&self) -> bool {
            true
        }
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    // 1) 抢跑轮次未放行且用户接着说导致作废：0 次上游请求（不产生搜索扣费）
    let llm_abandoned = Arc::new(WebSearchCountingLlm {
        calls: AtomicUsize::new(0),
    });
    let conv_abandoned = Arc::new(Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("帮我搜一下今天的".into())])),
            heard: Mutex::default(),
        }),
        llm_abandoned.clone(),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
        ConversationSettings::default(),
    ));
    rt.block_on(async {
        let (release_tx, gate_rx) = tokio::sync::watch::channel(false);
        let latch = Arc::new(ToolLatch::default());
        let (handle, mut rx) = spawn_turn_gated(
            conv_abandoned,
            ToolContext {
                device_id: "ws-gate-1".into(),
                session_id: "s1".into(),
                requested_at: std::time::Instant::now(),
            },
            TurnInput::Utterance {
                pcm: tone(UP, 300.0, 240, 6000.0),
                sample_rate: UP,
                stream: None,
            },
            Vec::new(),
            None,
            None,
            Some(TurnGate {
                release: gate_rx,
                tool_latch: latch.clone(),
                speculative: true,
                hold_llm: false,
                fresh_history: Arc::default(),
                allow_silent: false,
                allow_background: false,
                command_hint: Arc::default(),
                command_hint_until: None,
                far_field_reference_peak: None,
            }),
        );
        // 等识别完成（Heard），确认此时尚未发联网大模型请求
        while let Some(ev) = rx.recv().await {
            if matches!(ev, TurnEvent::Heard(_)) {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(
            llm_abandoned.calls.load(Ordering::SeqCst),
            0,
            "TurnGate 未放行前严禁发出带原生联网搜索的大模型请求"
        );
        assert!(latch.try_abandon());
        drop(release_tx);
        handle.abort();
        let _ = handle.await;
    });
    assert_eq!(llm_abandoned.calls.load(Ordering::SeqCst), 0);

    // 2) TurnGate 放行后立即发出请求并正常合成回答
    let llm_released = Arc::new(WebSearchCountingLlm {
        calls: AtomicUsize::new(0),
    });
    let conv_released = Arc::new(Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("今天北京天气怎么样".into())])),
            heard: Mutex::default(),
        }),
        llm_released.clone(),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
        ConversationSettings::default(),
    ));
    rt.block_on(async {
        let (release_tx, gate_rx) = tokio::sync::watch::channel(false);
        let (handle, mut rx) = spawn_turn_gated(
            conv_released,
            ToolContext {
                device_id: "ws-gate-2".into(),
                session_id: "s2".into(),
                requested_at: std::time::Instant::now(),
            },
            TurnInput::Utterance {
                pcm: tone(UP, 300.0, 240, 6000.0),
                sample_rate: UP,
                stream: None,
            },
            Vec::new(),
            None,
            None,
            Some(TurnGate {
                release: gate_rx,
                tool_latch: Arc::new(ToolLatch::default()),
                speculative: true,
                hold_llm: false,
                fresh_history: Arc::default(),
                allow_silent: false,
                allow_background: false,
                command_hint: Arc::default(),
                command_hint_until: None,
                far_field_reference_peak: None,
            }),
        );
        while let Some(ev) = rx.recv().await {
            if matches!(ev, TurnEvent::Heard(_)) {
                break;
            }
        }
        assert_eq!(llm_released.calls.load(Ordering::SeqCst), 0);
        release_tx.send(true).unwrap();
        let mut saw_done = false;
        while let Some(ev) = rx.recv().await {
            if matches!(ev, TurnEvent::Done { .. }) {
                saw_done = true;
                break;
            }
        }
        let _ = handle.await;
        assert!(saw_done);
    });
    assert_eq!(llm_released.calls.load(Ordering::SeqCst), 1);

    // 3) 热切换竞态：会话在 generate_split 开头读到 uses_native_web_search() == false 跳过等待，
    //    紧接着在发请求前开关热翻为 true -> chat_dialog_gated 传入 allow_web_search == false 封住搜索
    struct HotFlipSearchLlm {
        flipped: std::sync::atomic::AtomicBool,
        observed_allow: Mutex<Vec<bool>>,
    }
    impl Llm for HotFlipSearchLlm {
        fn chat<'a>(
            &'a self,
            _messages: &'a [ChatMessage],
            _tools: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> moss_voice_providers::BoxFuture<'a, Result<LlmReply, ProviderError>> {
            let _ = deltas.send("答复。".into());
            Box::pin(async {
                Ok(LlmReply {
                    text: "答复。".into(),
                    tool_calls: Vec::new(),
                    usage: None,
                })
            })
        }

        fn chat_dialog_gated<'a>(
            &'a self,
            _messages: &'a [ChatMessage],
            _tools: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
            _first_token_timeout: std::time::Duration,
            allow_web_search: bool,
        ) -> moss_voice_providers::BoxFuture<'a, Result<LlmReply, ProviderError>> {
            self.observed_allow.lock().unwrap().push(allow_web_search);
            let _ = deltas.send("答复。".into());
            Box::pin(async {
                Ok(LlmReply {
                    text: "答复。".into(),
                    tool_calls: Vec::new(),
                    usage: None,
                })
            })
        }

        fn uses_native_web_search(&self) -> bool {
            // 第一次查询返回 false，模拟紧接着用户热开启使后续查询变 true
            self.flipped.swap(true, Ordering::SeqCst)
        }
    }
    let flip_llm = Arc::new(HotFlipSearchLlm {
        flipped: std::sync::atomic::AtomicBool::new(false),
        observed_allow: Mutex::new(Vec::new()),
    });
    let conv_flip = Arc::new(Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("你好呀".into())])),
            heard: Mutex::default(),
        }),
        flip_llm.clone(),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
        ConversationSettings::default(),
    ));
    rt.block_on(async {
        let (_release_tx, gate_rx) = tokio::sync::watch::channel(false);
        let (handle, mut rx) = spawn_turn_gated(
            conv_flip,
            ToolContext {
                device_id: "ws-gate-3".into(),
                session_id: "s3".into(),
                requested_at: std::time::Instant::now(),
            },
            TurnInput::Utterance {
                pcm: tone(UP, 300.0, 240, 6000.0),
                sample_rate: UP,
                stream: None,
            },
            Vec::new(),
            None,
            None,
            Some(TurnGate {
                release: gate_rx,
                tool_latch: Arc::new(ToolLatch::default()),
                speculative: true,
                hold_llm: false,
                fresh_history: Arc::default(),
                allow_silent: false,
                allow_background: false,
                command_hint: Arc::default(),
                command_hint_until: None,
                far_field_reference_peak: None,
            }),
        );
        while let Some(ev) = rx.recv().await {
            if matches!(ev, TurnEvent::SpeechSoon | TurnEvent::Speech { .. }) {
                break;
            }
        }
        handle.abort();
        let _ = handle.await;
    });
    assert_eq!(
        *flip_llm.observed_allow.lock().unwrap(),
        vec![false],
        "抢跑未放行轮次跳过等待后即使中途热开启，传入模型的 allow_web_search 也必须锁定为 false"
    );
}

/// n211：自动拾音下极低电平的话按远处旁人声丢弃时，事件写明“音量过低已忽略”，方便用户知道该靠近设备
#[test]
fn ultra_faint_speech_reports_low_volume_in_events() {
    let (server, registry, _llm) = start_addressee(
        false,
        &["讲故事", "说到底就是想挣钱"],
        vec![say(&["好的。"])],
    );
    let mut device = chat_device(&server, &registry, 1);
    let listen = r#"{"type":"listen","state":"start","mode":"auto"}"#;
    let mut speech = tone(UP, 300.0, 600, 8000.0);
    speech.extend(silence(UP, 700));
    send_json(&mut device, listen);
    send_audio(&mut device, 1, &uplink(&speech));
    collect_items(&mut device);
    send_json(&mut device, listen);
    // 刚好越过能量判停起始阈值（RMS 500），峰值 ≈ 0.024、60 ms 帧 RMS ≈ 0.017：仍属极低电平远场
    let mut faint = tone(UP, 300.0, 600, 780.0);
    faint.extend(silence(UP, 700));
    send_audio(&mut device, 1, &uplink(&faint));
    wait_until(
        "极低电平的话按旁人声丢弃并写明音量过低",
        || {
            server
                .status()
                .events
                .iter()
                .any(|event| event.text.starts_with("音量过低已忽略"))
        },
    );
}

/// r137：打断正在播的回答时，保留的开头里有一段安静的预录；急停之后才说的插话不能因此被算成急停之前说的。
#[test]
fn barge_in_after_an_estop_counts_from_its_own_voice_not_the_quiet_preroll() {
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("讲个故事".into()),
            Ok("别讲了开始雕刻".into()),
        ])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            say(&[
                "从前有座山。",
                "山里有座庙。",
                "庙里有个老和尚。",
                "他在讲故事。",
                "讲的什么呢。",
                "从前有座山。",
                "山里有座庙。",
                "庙里有个老和尚。",
                "他在讲故事。",
                "讲了很久很久。",
                "大家都爱听。",
                "故事还没讲完。",
            ]),
            call("get_time"),
            say(&["好的。"]),
        ])),
        ..Default::default()
    });
    let tools = Arc::new(FakeTools::default());
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(LongTts),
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
            barge_in: true,
            barge_in_ms: 400,
            ..Default::default()
        },
        registry.clone(),
    )
    .unwrap();
    let mut device = chat_device(&server, &registry, 1);
    // 按设备的真实节奏上传：时刻是按收到的音频长度倒推的；用单调截止时间避免忙机累加 sleep 漂移把播放耗尽
    let paced = |device: &mut Device, pcm: Vec<i16>| {
        let start = Instant::now();
        for (i, frame) in uplink(&pcm).into_iter().enumerate() {
            send_audio(device, 1, &[frame]);
            let next = start + Duration::from_millis(60 * (i as u64 + 1));
            if let Some(remaining) = next.checked_duration_since(Instant::now()) {
                std::thread::sleep(remaining);
            }
        }
    };
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"realtime"}"#,
    );
    let mut first = tone(UP, 300.0, 600, 8000.0);
    first.extend(silence(UP, 600));
    send_audio(&mut device, 1, &uplink(&first));
    while read_json(&mut device)["state"] != "sentence_start" {}
    paced(&mut device, silence(UP, 1200));
    let estop_at = Instant::now();
    let mut barge = silence(UP, 120);
    barge.extend(tone(UP, 300.0, 900, 8000.0));
    barge.extend(silence(UP, 720));
    paced(&mut device, barge);
    let deadline = Instant::now() + Duration::from_secs(8);
    while tools.requested_at.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "插话没有执行工具");
        std::thread::sleep(Duration::from_millis(20));
    }
    let requested = tools.requested_at.lock().unwrap()[0];
    let events = server.status().events;
    assert!(
        events
            .iter()
            .any(|event| event.text.starts_with("听到插话，先暂停播放")),
        "要测的是播放中的插话: {:?}",
        events.iter().map(|event| &event.text).collect::<Vec<_>>()
    );
    assert!(requested > estop_at, "急停之后的插话被误算到急停之前");
}
