//! 思考期间“用户接着说”与本地判停模型的配合（2026-11-15 整链实测发现）：
//! 用了本地判停模型时，能量检测听到的声响要等模型也认为是人声才放弃已备好的回答；
//! 模型不认的声响（气泵咔嗒、敲击）照常回答，也不会把会话卡在“等说完”。
use super::*;
use crate::audio::{Vad, VadConfig, VadEvent, VadFactory};
use crate::conversation::{STOP_ERR_SPEECH, STOP_OK_SPEECH};
use std::sync::atomic::{AtomicUsize, Ordering};

/// 像 Silero 那样只认“有声调的语音”：以 20 ms 为一格，响度够且过零率低（浊音）才算人声；
/// 连续 160 ms 人声判开口，开口后连续 400 ms 非人声判说完。宽带噪声冲击过零率高，永远不算。
#[derive(Default)]
struct VoicedOnlyVad {
    pending: Vec<i16>,
    voiced_ms: u32,
    quiet_ms: u32,
    speaking: bool,
}

impl Vad for VoicedOnlyVad {
    fn accept(&mut self, pcm: &[i16]) -> Vec<VadEvent> {
        const CELL: usize = 320;
        self.pending.extend_from_slice(pcm);
        let mut events = Vec::new();
        while self.pending.len() >= CELL {
            let cell: Vec<i16> = self.pending.drain(..CELL).collect();
            let crossings = cell.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
            let voiced = rms(&cell) > 1000.0 && crossings < 40;
            if voiced {
                self.voiced_ms += 20;
                self.quiet_ms = 0;
                if !self.speaking && self.voiced_ms >= 160 {
                    self.speaking = true;
                    events.push(VadEvent::SpeechStart);
                }
            } else {
                self.voiced_ms = 0;
                self.quiet_ms += 20;
                if self.speaking && self.quiet_ms >= 400 {
                    self.speaking = false;
                    events.push(VadEvent::SpeechEnd);
                }
            }
        }
        events
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn in_speech(&self) -> bool {
        self.speaking
    }
}

#[derive(Default)]
struct VoicedOnlyFactory {
    /// 判停线程已经处理过的样本数
    judged: Arc<AtomicUsize>,
}

struct CountedVad {
    inner: VoicedOnlyVad,
    judged: Arc<AtomicUsize>,
}

impl Vad for CountedVad {
    fn accept(&mut self, pcm: &[i16]) -> Vec<VadEvent> {
        let events = self.inner.accept(pcm);
        self.judged.fetch_add(pcm.len(), Ordering::AcqRel);
        events
    }

    fn reset(&mut self) {
        self.inner.reset();
    }

    fn in_speech(&self) -> bool {
        self.inner.in_speech()
    }
}

impl VadFactory for VoicedOnlyFactory {
    fn create(&self, _rate: u32, _config: &VadConfig) -> Option<Box<dyn Vad>> {
        Some(Box::new(CountedVad {
            inner: VoicedOnlyVad::default(),
            judged: self.judged.clone(),
        }))
    }
}

/// 上传一段很长的人声：每批等判停线程处理完再发下一批。真机每 60 ms 才发一帧；一口气灌进几百帧时，
/// 判停线程稍慢一点就超过 64 帧的积压上限，服务端按设计断开连接，测到的就不是续说逻辑了。
fn send_long_speech(device: &mut Device, judged: &AtomicUsize, ms: u32) {
    const BATCH: usize = 16;
    let mut expected = judged.load(Ordering::Acquire);
    for batch in uplink(&tone(UP, 300.0, ms, 8000.0)).chunks(BATCH) {
        send_audio(device, 1, batch);
        expected += batch.len() * UP as usize * 60 / 1000;
        wait_until("判停线程处理完这一批长语音", || {
            judged.load(Ordering::Acquire) >= expected
        });
    }
}

/// 宽带噪声冲击（敲击、气泵咔嗒）：响度足以让能量检测认为“有人接着说”。
fn bang(ms: u32) -> Vec<i16> {
    let mut seed = 0x2545_f491_u32;
    (0..UP * ms / 1000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 16) as i16 / 3
        })
        .collect()
}

fn start_with_model_vad(
    llm: FakeLlm,
    asr: &[&str],
) -> (VoiceServer, Arc<FakeRegistry>, Arc<FakeAsr>) {
    start_with_model_vad_config(llm, asr, false)
}

fn start_with_model_vad_config(
    llm: FakeLlm,
    asr: &[&str],
    barge_in: bool,
) -> (VoiceServer, Arc<FakeRegistry>, Arc<FakeAsr>) {
    let (server, registry, asr, _) = start_with_counted_vad(llm, asr, barge_in);
    (server, registry, asr)
}

/// 同 [`start_with_model_vad_config`]，另返回判停线程已处理的样本数。
fn start_with_counted_vad(
    llm: FakeLlm,
    asr: &[&str],
    barge_in: bool,
) -> (
    VoiceServer,
    Arc<FakeRegistry>,
    Arc<FakeAsr>,
    Arc<AtomicUsize>,
) {
    let factory = Arc::new(VoicedOnlyFactory::default());
    let judged = factory.judged.clone();
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(asr.iter().map(|text| Ok((*text).to_owned())).collect()),
        heard: Mutex::default(),
    });
    let conversation = Conversation::new(
        asr.clone(),
        Arc::new(llm),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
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
            vad_factory: Some(factory),
            barge_in,
            barge_in_ms: 400,
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    (server, registry, asr, judged)
}

/// 第一轮一直在想、等着被续说或“停”取代；第二轮立即回答。
fn thinking_llm() -> FakeLlm {
    scripted(vec![
        never_answers("第一轮的回答。"),
        say(&["合并后的回答。"]),
    ])
}

fn scripted(rounds: Vec<Round>) -> FakeLlm {
    FakeLlm {
        rounds: Mutex::new(rounds.into()),
        ..FakeLlm::default()
    }
}

/// 同连接发一次 ping/pong，确认此前发出的上行音频帧已被会话消费并启动 `follow_probe` 计时。
fn sync_probe_started(device: &mut Device) {
    send_json(device, r#"{"type":"ping"}"#);
    loop {
        if read_json(device)["type"] == "pong" {
            return;
        }
    }
}

/// 思考中发送一段真实续说（人声 + 尾静音）：先发人声并等判停线程确认切回拾音态，再发尾静音收尾，
/// 避免 0ms 内把人声与尾静音一次性灌入套接字、在判停线程回报前触发 `track_quiet` 提前消费一次 `FakeAsr`。
fn send_thinking_follow_up(
    server: &VoiceServer,
    device: &mut Device,
    version: u32,
    voice_ms: u32,
    silence_ms: u32,
) {
    send_audio(device, version, &uplink(&tone(UP, 300.0, voice_ms, 8000.0)));
    wait_until(
        "判停模型确认思考中人声并切回拾音态",
        || {
            server
                .status()
                .sessions
                .first()
                .is_some_and(|s| s.state == "listening")
        },
    );
    send_audio(device, version, &uplink(&silence(UP, silence_ms)));
}

/// 思考中传来一阵敲击声：能量检测会当成“接着说”，判停模型不认——照常回答，不放弃、不重新识别。
#[test]
fn a_bang_while_thinking_does_not_throw_away_the_answer_when_the_model_vad_hears_no_speech() {
    let (thinking, answer) = held(&["第一轮的回答。"]);
    let (server, registry, asr) = start_with_model_vad(
        scripted(vec![thinking, say(&["合并后的回答。"])]),
        &["帮我看看状态", "不该识别"],
    );
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut first = tone(UP, 300.0, 600, 8000.0);
    first.extend(silence(UP, 700));
    send_audio(&mut device, 1, &uplink(&first));
    assert_eq!(read_json(&mut device)["text"], "帮我看看状态");
    // 设备按实时节奏上传：确认敲击声已被服务端消费后再等待 700ms 确认窗口到期
    send_audio(&mut device, 1, &uplink(&bang(300)));
    sync_probe_started(&mut device);
    std::thread::sleep(Duration::from_millis(800));
    send_audio(&mut device, 1, &uplink(&silence(UP, 120)));
    // 复核完才让大模型回答：否则机器一慢，回答先开口，这阵声音就不再算“思考中”
    wait_until("那阵声音单独送去复核", || {
        asr.heard.lock().unwrap().len() == 2
    });
    answer.add_permits(1);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec!["tts:start", "句:第一轮的回答。", "tts:stop"]
    );
    // 那阵声音只单独识别一次看是不是“停”（不是），没有和前半句合并重新识别
    let heard = asr.heard.lock().unwrap().clone();
    assert_eq!(heard.len(), 2, "{heard:?}");
    assert!(heard[1] < UP as usize, "只送了那阵声音：{heard:?}");
    let events = server.status().events;
    assert!(
        !events
            .iter()
            .any(|event| event.text.starts_with("思考中用户接着说")),
        "{:?}",
        events.iter().map(|event| &event.text).collect::<Vec<_>>()
    );
}

/// 真的接着说（判停模型也听到人声）：仍然放弃还没开口的回答，前后半句合并成一段识别。
#[test]
fn speaking_on_while_thinking_still_merges_when_the_model_vad_confirms_speech() {
    let (server, registry, asr) =
        start_with_model_vad(thinking_llm(), &["帮我把功率", "帮我把功率调到八十"]);
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut first = tone(UP, 300.0, 600, 8000.0);
    first.extend(silence(UP, 700));
    send_audio(&mut device, 1, &uplink(&first));
    assert_eq!(read_json(&mut device)["text"], "帮我把功率");
    send_thinking_follow_up(&server, &mut device, 1, 600, 700);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:帮我把功率调到八十",
            "tts:start",
            "句:合并后的回答。",
            "tts:stop"
        ]
    );
    let heard = asr.heard.lock().unwrap().clone();
    assert_eq!(heard.len(), 2);
    assert!(
        heard[1] > heard[0] + UP as usize / 2,
        "前半句 + 后半句：{heard:?}"
    );
}

/// 审查修正：思考中短促的一声“停”短于判停模型判开口所需的最短语音、模型不认——仍识别一遍，
/// 是停止说法就作废准备好的回答、执行停止，不能让回答（和它的工具）照常进行。
#[test]
fn a_short_stop_while_thinking_is_not_lost_when_the_model_vad_misses_it() {
    let (server, registry, asr) = start_with_model_vad(thinking_llm(), &["帮我看看状态", "停"]);
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut first = tone(UP, 300.0, 600, 8000.0);
    first.extend(silence(UP, 700));
    send_audio(&mut device, 1, &uplink(&first));
    assert_eq!(read_json(&mut device)["text"], "帮我看看状态");
    // 判停模型不认的一阵声音（这里用宽带冲击模拟）；确认已被消费后等 700ms 窗口到期，下一帧触发识别
    send_audio(&mut device, 1, &uplink(&bang(300)));
    sync_probe_started(&mut device);
    std::thread::sleep(Duration::from_millis(800));
    send_audio(&mut device, 1, &uplink(&silence(UP, 120)));
    let items = texts(&collect_items(&mut device));
    assert!(
        !items.contains(&"句:第一轮的回答。".into()),
        "准备好的回答不能照常播出：{items:?}"
    );
    assert_eq!(asr.heard.lock().unwrap().len(), 2, "那阵声音送去识别了");
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|event| event.text.starts_with("思考中听到“停”"))
    );
}

/// n115：思考中一声判停模型不认的“停”说完、安静了 250 ms 就送去复核，不等 700 ms 确认窗口到点——
/// 这里之后再没有音频，原先要等下一帧、窗口到点才复核，这声“停”就丢了。
#[test]
fn a_short_stop_is_rechecked_as_soon_as_it_is_followed_by_quiet() {
    let (server, registry, asr) = start_with_model_vad(thinking_llm(), &["帮我看看状态", "停"]);
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut first = tone(UP, 300.0, 600, 8000.0);
    first.extend(silence(UP, 700));
    send_audio(&mut device, 1, &uplink(&first));
    assert_eq!(read_json(&mut device)["text"], "帮我看看状态");
    // 冲击声的拖尾占掉一帧（60 ms），之后再安静约 340 ms
    let mut stop = bang(300);
    stop.extend(silence(UP, 400));
    send_audio(&mut device, 1, &uplink(&stop));
    let items = texts(&collect_items(&mut device));
    assert!(
        !items.contains(&"句:第一轮的回答。".into()),
        "准备好的回答不能照常播出：{items:?}"
    );
    assert_eq!(asr.heard.lock().unwrap().len(), 2, "那阵声音送去识别了");
}

/// 实时模式下说话中一声敲击触发了插话暂停：补送开头后判停模型没听到人声，直接收尾识别
/// （识别不出内容就接着说），不会卡在“等说完”。
#[test]
fn a_bang_during_playback_resumes_the_answer_when_the_model_vad_hears_no_speech() {
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&[
            "第一句。",
            "第二句。",
            "第三句。",
            "第四句。",
        ])])),
        ..FakeLlm::default()
    };
    let (server, registry, _) = start_with_model_vad_config(llm, &["讲故事", ""], true);
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"realtime"}"#,
    );
    let mut first = tone(UP, 300.0, 600, 8000.0);
    first.extend(silence(UP, 700));
    send_audio(&mut device, 1, &uplink(&first));
    while !matches!(device.read().unwrap(), Message::Binary(_)) {}
    std::thread::sleep(Duration::from_millis(350));
    send_audio(&mut device, 1, &uplink(&bang(500)));
    let items = texts(&collect_items(&mut device));
    assert!(
        items.contains(&"句:第四句。".into()),
        "回答接着说完：{items:?}"
    );
    let events: Vec<String> = server
        .status()
        .events
        .iter()
        .map(|event| event.text.clone())
        .collect();
    assert!(
        events
            .iter()
            .any(|text| text.starts_with("补送的开头里判停模型没听到")),
        "{events:?}"
    );
    assert!(
        events.iter().any(|text| text.starts_with("插话没听出内容")),
        "{events:?}"
    );
}

/// 第二次起的识别先压着（模拟云端识别慢），等测试看到准备好的回答已经开口再放行。
struct SlowLaterAsr {
    inner: Arc<FakeAsr>,
    calls: AtomicUsize,
    release: tokio::sync::Semaphore,
}

impl Asr for SlowLaterAsr {
    fn transcribe<'a>(
        &'a self,
        pcm: &'a [i16],
        sample_rate: u32,
    ) -> BoxFuture<'a, Result<String, ProviderError>> {
        Box::pin(async move {
            if self.calls.fetch_add(1, Ordering::AcqRel) > 0 {
                self.release.acquire().await.unwrap().forget();
            }
            self.inner.transcribe(pcm, sample_rate).await
        })
    }
}

/// 增量审查修正：识别出“停”时回答已经开口（或已开始执行工具），照样打断、执行停止，不能因为错过了思考阶段就吞掉。
#[test]
fn a_late_recognized_stop_still_interrupts_an_answer_that_already_started() {
    let asr = Arc::new(SlowLaterAsr {
        inner: Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("讲个长故事".into()), Ok("停".into())])),
            heard: Mutex::default(),
        }),
        calls: AtomicUsize::new(0),
        release: tokio::sync::Semaphore::new(0),
    });
    let (round, sentences) = held(&["第一句。", "第二句。", "第三句。", "第四句。", "第五句。"]);
    let conversation = Conversation::new(
        asr.clone(),
        Arc::new(scripted(vec![round])),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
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
            vad_factory: Some(Arc::new(VoicedOnlyFactory::default())),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut first = tone(UP, 300.0, 600, 8000.0);
    first.extend(silence(UP, 700));
    send_audio(&mut device, 1, &uplink(&first));
    assert_eq!(read_json(&mut device)["text"], "讲个长故事");
    // 思考中一声判停模型不认的短促声音；确认窗口到期后送去识别，识别没回来时回答先开口了
    send_audio(&mut device, 1, &uplink(&bang(300)));
    sync_probe_started(&mut device);
    std::thread::sleep(Duration::from_millis(800));
    send_audio(&mut device, 1, &uplink(&silence(UP, 120)));
    wait_until("那阵声音送去识别", || {
        asr.calls.load(Ordering::Acquire) == 2
    });
    sentences.add_permits(1);
    let mut answer = super::barge::wait_frames(&mut device, 1);
    asr.release.add_permits(1);
    answer.extend(collect_items(&mut device));
    let answer = texts(&answer);
    assert!(
        answer.contains(&"tts:start".into()),
        "回答已经开口：{answer:?}"
    );
    assert!(
        !answer.contains(&"句:第五句。".into()),
        "回答被打断：{answer:?}"
    );
    let stop = texts(&collect_items(&mut device));
    assert!(
        stop.iter()
            .any(|text| text == &format!("句:{STOP_OK_SPEECH}")
                || text == &format!("句:{STOP_ERR_SPEECH}")),
        "执行了停止：{stop:?}"
    );
}

/// 像命令词模型那样：在宽带噪声冲击里“听到”指定的命令词（模拟噪声里识别听错、命令词模型认出来），
/// 判停仍按 [`VoicedOnlyVad`]（只认浊音）。
struct KeywordVad {
    inner: VoicedOnlyVad,
    keyword: moss_voice_providers::local::CommandKeyword,
    reported: bool,
    /// 听到后再过这么多样本才报（模拟真实命令词模型要在词后再听一小段才出结果）
    delay: usize,
    /// 听到后已经过去的样本数
    since: Option<usize>,
}

impl Vad for KeywordVad {
    fn accept(&mut self, pcm: &[i16]) -> Vec<VadEvent> {
        let mut events = self.inner.accept(pcm);
        let crossings = pcm.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
        if self.since.is_none() && rms(pcm) > 1000.0 && crossings * 320 > pcm.len() * 40 {
            self.since = Some(0);
        }
        if let Some(since) = self.since.as_mut() {
            if !self.reported && *since >= self.delay {
                self.reported = true;
                events.push(VadEvent::Keyword(self.keyword));
            }
            *since += pcm.len();
        }
        events
    }

    fn reset(&mut self) {
        self.inner.reset();
        self.reported = false;
        self.since = None;
    }

    fn in_speech(&self) -> bool {
        self.inner.in_speech()
    }
}

struct KeywordFactory(moss_voice_providers::local::CommandKeyword, usize);

impl VadFactory for KeywordFactory {
    fn create(&self, _rate: u32, _config: &VadConfig) -> Option<Box<dyn Vad>> {
        Some(Box::new(KeywordVad {
            inner: VoicedOnlyVad::default(),
            keyword: self.0,
            reported: false,
            delay: self.1,
            since: None,
        }))
    }
}

fn start_with_keyword_vad(
    keyword: moss_voice_providers::local::CommandKeyword,
    llm: FakeLlm,
    asr: &[&str],
) -> (VoiceServer, Arc<FakeRegistry>) {
    start_with_keyword_vad_delayed(keyword, 0, llm, asr)
}

fn start_with_keyword_vad_delayed(
    keyword: moss_voice_providers::local::CommandKeyword,
    delay: usize,
    llm: FakeLlm,
    asr: &[&str],
) -> (VoiceServer, Arc<FakeRegistry>) {
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(asr.iter().map(|text| Ok((*text).to_owned())).collect()),
        heard: Mutex::default(),
    });
    let conversation = Conversation::new(
        asr,
        Arc::new(llm),
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
        ConversationSettings {
            command_keywords: true,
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
            vad_factory: Some(Arc::new(KeywordFactory(keyword, delay))),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    (server, registry)
}

/// 一段说话：浊音（判停认作人声）里夹一阵宽带噪声（命令词模型在这里“听到”命令词）。
fn command_in_noise() -> Vec<i16> {
    let mut pcm = tone(UP, 300.0, 400, 8000.0);
    pcm.extend(bang(200));
    pcm.extend(tone(UP, 300.0, 200, 8000.0));
    pcm.extend(silence(UP, 700));
    pcm
}

/// n101：噪声里识别把“退下”听成了“问一下”，命令词模型听到了退出词——按退出处理，道别后回到待命。
#[test]
fn a_misheard_exit_word_still_exits_when_the_keyword_model_heard_it() {
    use moss_voice_providers::local::CommandKeyword;
    let (server, registry) =
        start_with_keyword_vad(CommandKeyword::Exit, FakeLlm::default(), &["问一下"]);
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    send_audio(&mut device, 1, &uplink(&command_in_noise()));
    let goodbye = ConversationSettings::default().goodbye;
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:退下".to_owned(),
            "tts:start".into(),
            format!("句:{goodbye}"),
            "tts:stop".into()
        ]
    );
    expect_closed(&mut device);
}

/// 长句一律以识别为准：命令词模型听到了“退下”，但识别出的是一整句话，照常交给大模型。
#[test]
fn the_keyword_model_never_overrides_a_full_sentence() {
    use moss_voice_providers::local::CommandKeyword;
    let llm = FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["好的。"])])),
        ..FakeLlm::default()
    };
    let (server, registry) =
        start_with_keyword_vad(CommandKeyword::Exit, llm, &["帮我问一下今天天气怎么样"]);
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    send_audio(&mut device, 1, &uplink(&command_in_noise()));
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "听:帮我问一下今天天气怎么样",
            "tts:start",
            "句:好的。",
            "tts:stop"
        ]
    );
}

/// 思考中的一阵声音里命令词模型听到了“停”：不用等识别，立即打断准备好的回答、执行停止。
#[test]
fn a_stop_word_heard_by_the_keyword_model_while_thinking_stops_at_once() {
    use moss_voice_providers::local::CommandKeyword;
    let (server, registry) =
        start_with_keyword_vad(CommandKeyword::Stop, thinking_llm(), &["帮我看看状态"]);
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let mut first = tone(UP, 300.0, 600, 8000.0);
    first.extend(silence(UP, 700));
    send_audio(&mut device, 1, &uplink(&first));
    assert_eq!(read_json(&mut device)["text"], "帮我看看状态");
    send_audio(&mut device, 1, &uplink(&bang(300)));
    let items = texts(&collect_items(&mut device));
    assert!(!items.contains(&"句:第一轮的回答。".into()), "{items:?}");
    assert!(
        items
            .iter()
            .any(|text| text == &format!("句:{STOP_OK_SPEECH}")
                || text == &format!("句:{STOP_ERR_SPEECH}")),
        "{items:?}"
    );
}

/// 边按 60 ms 节拍补发静音尾音、边读服务端回包直到 `tts:stop`；
/// 避免退出类命令先播完并关连接后，测试循环仍往已关闭 socket 写帧触发 BrokenPipe。
fn collect_items_while_sending_tail(device: &mut Device, max_frames: usize) -> Vec<Item> {
    let quiet = encode_frame(1, &uplink(&silence(UP, 60))[0], 0).unwrap();
    let mut items = Vec::new();
    let mut sent = 0;
    device
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(60)))
        .unwrap();
    loop {
        match device.read() {
            Ok(Message::Text(text)) => {
                let value: Value = serde_json::from_str(text.as_str()).unwrap();
                let stop = value["type"] == "tts" && value["state"] == "stop";
                items.push(Item::Text(value));
                if stop {
                    device
                        .get_mut()
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    return items;
                }
            }
            Ok(Message::Binary(_)) => items.push(Item::Frame),
            Ok(_) => {}
            Err(tungstenite::Error::Io(err))
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) && sent < max_frames =>
            {
                sent += 1;
                if device.send(Message::binary(quiet.clone())).is_err() {
                    device
                        .get_mut()
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    items.extend(collect_items(device));
                    return items;
                }
            }
            Err(err) => panic!("reading tail response failed: {err:?}"),
        }
        if sent == max_frames {
            device
                .get_mut()
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            items.extend(collect_items(device));
            return items;
        }
    }
}

/// n114：刚说完那句的尾音里命令词模型才报出“停”（“别停”的尾音里也有“停”）：不再直接急停，
/// 由识别出的文字决定——“别停”照常回答；听错成“挺”的仍按停止处理。
#[test]
fn a_stop_word_in_the_tail_of_the_utterance_is_judged_by_the_recognized_text() {
    use moss_voice_providers::local::CommandKeyword;
    for (heard, stops) in [("别停", false), ("挺", true)] {
        let llm = FakeLlm {
            rounds: Mutex::new(VecDeque::from([say(&["好的。"])])),
            ..FakeLlm::default()
        };
        // 噪声后约 1.1 秒才报：已经过了判停说完，落在这句话的尾音里
        let (server, registry) = start_with_keyword_vad_delayed(
            CommandKeyword::Stop,
            UP as usize * 11 / 10,
            llm,
            &[heard],
        );
        let mut device = chat_device(&server, &registry, 1);
        send_json(
            &mut device,
            r#"{"type":"listen","state":"start","mode":"auto"}"#,
        );
        send_audio(&mut device, 1, &uplink(&command_in_noise()));
        let items = texts(&collect_items_while_sending_tail(&mut device, 12));
        let stopped = items.iter().any(|text| {
            text.starts_with("句:已发送停止请求") || text.starts_with("句:停止请求发送失败")
        });
        assert_eq!(stopped, stops, "{heard}: {items:?}");
        if !stops {
            assert!(items.contains(&format!("听:{heard}")), "{items:?}");
            assert!(items.contains(&"句:好的。".to_owned()), "{items:?}");
        }
    }
}

/// 判停事件里命令词事件排在最后时，“还在说”看的是最后一个开始 / 结束事件（n114）。
#[test]
fn a_keyword_event_after_speech_start_still_counts_as_speaking() {
    use crate::audio::VadEvent;
    use crate::session::still_speaking;
    use moss_voice_providers::local::CommandKeyword::Stop;
    assert!(still_speaking(&[
        VadEvent::SpeechStart,
        VadEvent::Keyword(Stop)
    ]));
    assert!(!still_speaking(&[
        VadEvent::SpeechStart,
        VadEvent::SpeechEnd,
        VadEvent::Keyword(Stop)
    ]));
    assert!(!still_speaking(&[VadEvent::Keyword(Stop)]));
}

/// 命令词纠正的条件：实测的听错说法都纠正，常见的短回答（“好的”“挺好”“嗯”）在命令词模型误报时也不改成命令。
#[test]
fn only_misheard_commands_are_corrected_by_the_keyword_hint() {
    use crate::conversation::command_hint_fits;
    use moss_voice_providers::local::CommandKeyword::{Exit, Stop};
    for misheard in [
        "跪下",
        "跪一下",
        "会一下",
        "不理下",
        "看一下",
        "问一下",
        "待见",
        "",
    ] {
        assert!(command_hint_fits(Exit, misheard), "{misheard}");
    }
    for misheard in ["天下", "听", "挺", ""] {
        assert!(command_hint_fits(Stop, misheard), "{misheard}");
    }
    for normal in ["好的", "挺好", "可以", "对对", "谢谢你", "好", "嗯", "对"] {
        assert!(!command_hint_fits(Stop, normal), "{normal}");
        assert!(!command_hint_fits(Exit, normal), "{normal}");
    }
    // 停止类会走急停：带否定或“暂 / 等”的说法一律不纠正（n114）
    for negated in ["别停", "不要停", "没停", "暂停", "先暂停", "等一下"] {
        assert!(!command_hint_fits(Stop, negated), "{negated}");
    }
    // 长句一律以识别为准
    assert!(!command_hint_fits(Exit, "帮我问一下今天天气"));
    // “一 / 再”太常见：只因为有它不算像退出命令，不等命令词结果（n115）
    for normal in ["第一个", "再来一次", "一百", "再说"] {
        assert!(!command_hint_fits(Exit, normal), "{normal}");
    }
}

/// 命令词结果晚于“这段话说完”才到（真实命令词模型要在词后再听一小段）：说完后尾音接着送进同一路判停流，
/// 识别结果像被听错的命令时稍等它，照样按退出处理。
#[test]
fn a_keyword_that_arrives_after_the_utterance_ended_still_counts() {
    use moss_voice_providers::local::CommandKeyword;
    // 噪声后约 1.1 秒才报：已经过了判停说完（约 0.6 秒）
    let (server, registry) = start_with_keyword_vad_delayed(
        CommandKeyword::Exit,
        UP as usize * 11 / 10,
        FakeLlm::default(),
        &["问一下"],
    );
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    send_audio(&mut device, 1, &uplink(&command_in_noise()));
    // 设备按实时节奏继续上传尾音，收到道别 tts:stop 立即停发，不向已关闭连接硬写
    let items = texts(&collect_items_while_sending_tail(&mut device, 12));
    assert_eq!(items[0], "听:退下", "{items:?}");
    expect_closed(&mut device);
}

/// n230：思考中「用户接着说」连续合并达到 3 次后封顶（即便开了 barge_in 也不丢弃本轮思考中的回答），
/// 防止持续背景人声或长连说滚雪球拖超时。
#[test]
fn n230_follow_up_caps_after_three_merges_even_with_barge_in_enabled() {
    let (capped, capped_answer) = held(&["合并三次后的正式回答。"]);
    let llm = scripted(vec![
        never_answers("不该播出1。"),
        never_answers("不该播出2。"),
        never_answers("不该播出3。"),
        capped,
        // 下一轮（3 次合并计数归零后）：前半句被续说取代，再播合并后的回答
        never_answers("下一轮被续说取代的旧回答。"),
        say(&["三次封顶后下一轮计数归零合并成功。"]),
    ]);
    let (server, registry, asr) = start_with_model_vad_config(
        llm,
        &[
            "第一段",
            "第一段第二段",
            "第一段第二段第三段",
            "第一段第二段第三段第四段",
            "杂音不是停",
            "下一轮第一段",
            "下一轮第一段加第二段",
        ],
        true,
    );
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"realtime"}"#,
    );
    let mut seg = tone(UP, 300.0, 600, 8000.0);
    seg.extend(silence(UP, 700));
    // 初始 1 段 + 连续 3 次思考中接着说合并（共 4 段语音）
    for (idx, expected) in [
        "第一段",
        "第一段第二段",
        "第一段第二段第三段",
        "第一段第二段第三段第四段",
    ]
    .into_iter()
    .enumerate()
    {
        if idx == 0 {
            send_audio(&mut device, 1, &uplink(&seg));
        } else {
            send_thinking_follow_up(&server, &mut device, 1, 600, 700);
        }
        assert_eq!(read_json(&mut device)["text"], expected);
    }
    // 已合并 3 次封顶：此时思考中再传来人声不得再作废第 4 轮（仅走 stop_watch 检查是不是“停”）
    send_audio(&mut device, 1, &uplink(&seg));
    wait_until(
        "封顶后的人声只送去复核是不是“停”",
        || asr.heard.lock().unwrap().len() == 5,
    );
    capped_answer.add_permits(1);
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec!["tts:start", "句:合并三次后的正式回答。", "tts:stop"]
    );
    let events = server.status().events;
    assert!(
        events
            .iter()
            .any(|e| e.text.contains("思考中续说已达合并上限")),
        "{:?}",
        events.iter().map(|e| &e.text).collect::<Vec<_>>()
    );
    // 复审 M3：上一轮达到 3 次合并封顶并播完后，下一轮重新拾音计数归零，须能再次正常续说合并
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"realtime"}"#,
    );
    send_audio(&mut device, 1, &uplink(&seg));
    assert_eq!(read_json(&mut device)["text"], "下一轮第一段");
    send_thinking_follow_up(&server, &mut device, 1, 600, 700);
    assert_eq!(read_json(&mut device)["text"], "下一轮第一段加第二段");
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec![
            "tts:start",
            "句:三次封顶后下一轮计数归零合并成功。",
            "tts:stop"
        ]
    );
}

/// n230：单段累计音频达到 15 秒即封顶不再合并，但思考期间喊“停”仍通过 stop_watch 立即中止。
#[test]
fn n230_follow_up_caps_at_15s_utterance_and_still_honors_stop() {
    let (server, registry, _asr, judged) = start_with_counted_vad(
        scripted(vec![never_answers("这句应该被停打断。")]),
        &["这是一段很长很长的连续语音", "停"],
        true,
    );
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"realtime"}"#,
    );
    send_long_speech(&mut device, &judged, 15_200);
    send_audio(&mut device, 1, &uplink(&silence(UP, 700)));
    assert_eq!(read_json(&mut device)["text"], "这是一段很长很长的连续语音");
    // 已满 15 秒封顶：此时喊一声“停”，不走合并重听，而是由 stop_watch 立即触发急停
    let mut stop_utt = tone(UP, 300.0, 400, 8000.0);
    stop_utt.extend(silence(UP, 400));
    send_audio(&mut device, 1, &uplink(&stop_utt));
    let items = texts(&collect_items(&mut device));
    assert!(
        !items.contains(&"句:这句应该被停打断。".into()),
        "封顶期间喊“停”必须立即中止回答：{items:?}"
    );
    let events = server.status().events;
    assert!(
        events
            .iter()
            .any(|e| e.text.contains("思考中续说已达合并上限")),
        "{:?}",
        events.iter().map(|e| &e.text).collect::<Vec<_>>()
    );
    assert!(
        events.iter().any(|e| e.text.starts_with("思考中听到“停”")),
        "{:?}",
        events.iter().map(|e| &e.text).collect::<Vec<_>>()
    );
}

/// n230（复审 M3）：封顶只在思考阶段拦住续说/插话；一旦进入 Speaking 开播，自然插话立即恢复生效，
/// 且下一轮重新拾音后合并计数归零、可再次正常续说合并。
#[test]
fn n230_follow_up_cap_restores_barge_in_when_speaking_and_resets_next_turn() {
    // 第 1 轮（已达 15 秒封顶）：先只放出第一句，后两句等插话确认后再放，给 Speaking 阶段留出插话窗口
    let (first_answer, sentences) = held(&[
        "第一句先播出来。",
        "第二句应该在插话后被截断。",
        "第三句绝不该播出来。",
    ]);
    sentences.add_permits(1);
    let llm = scripted(vec![
        first_answer,
        // 第 2 轮（Speaking 插话打断第 1 轮后的正常短回复）
        say(&["已切到新话题。"]),
        // 第 3 轮前半句：思考中被接着说取代
        never_answers("被续说取代的旧回答。"),
        // 第 3 轮续说合并后的最终回答
        say(&["下一轮计数归零后合并成功。"]),
    ]);
    let (server, registry, _asr, judged) = start_with_counted_vad(
        llm,
        &[
            "这是一段超过十五秒直接封顶的长问题",
            "切到新话题",
            "第三轮前半句",
            "第三轮前半句加上后半句",
        ],
        true,
    );
    let mut device = chat_device(&server, &registry, 1);
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"realtime"}"#,
    );

    // 1) 发一段 > 15s 的长语音直接进入封顶思考态
    send_long_speech(&mut device, &judged, 15_200);
    send_audio(&mut device, 1, &uplink(&silence(UP, 700)));
    assert_eq!(
        read_json(&mut device)["text"],
        "这是一段超过十五秒直接封顶的长问题"
    );

    let next_json = |dev: &mut Device| -> Value {
        loop {
            match dev.read().unwrap() {
                Message::Text(text) => return serde_json::from_str(&text).unwrap(),
                Message::Binary(_) | Message::Ping(_) | Message::Pong(_) => continue,
                other => panic!("期望文本消息，收到 {other:?}"),
            }
        }
    };

    // 2) 等回答真正进入 Speaking 并开始播第一句（跳过 300ms 回声保护窗）
    loop {
        let msg = next_json(&mut device);
        if msg["type"] == "tts" && msg["state"] == "sentence_start" {
            assert_eq!(msg["text"], "第一句先播出来。");
            break;
        }
    }
    std::thread::sleep(Duration::from_millis(380));

    // 3) Speaking 阶段立即插话：应直接打断旧播报（不会播出第三句），并播完第 2 轮回复
    let mut seg = tone(UP, 300.0, 600, 8000.0);
    seg.extend(silence(UP, 700));
    send_audio(&mut device, 1, &uplink(&seg));

    let mut saw_third = false;
    let mut saw_turn2_reply = false;
    loop {
        let msg = next_json(&mut device);
        if msg["type"] == "stt" {
            // 插话已确认：旧回答剩下的两句这时才生成，没被作废就会播出来
            sentences.add_permits(2);
        }
        if msg["type"] == "tts" && msg["state"] == "sentence_start" {
            if msg["text"] == "第三句绝不该播出来。" {
                saw_third = true;
            }
            if msg["text"] == "已切到新话题。" {
                saw_turn2_reply = true;
            }
        }
        if saw_turn2_reply && msg["type"] == "tts" && msg["state"] == "stop" {
            break;
        }
    }
    assert!(
        !saw_third,
        "封顶轮进入 Speaking 后必须恢复正常 barge_in 插话打断"
    );

    // 4) 第 3 轮重新拾音并思考中续说：合并计数已在重新拾音时归零，能够正常合并并播最终回答
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"realtime"}"#,
    );
    send_audio(&mut device, 1, &uplink(&seg));
    assert_eq!(next_json(&mut device)["text"], "第三轮前半句");
    send_thinking_follow_up(&server, &mut device, 1, 600, 700);
    assert_eq!(next_json(&mut device)["text"], "第三轮前半句加上后半句");
    assert_eq!(
        texts(&collect_items(&mut device)),
        vec!["tts:start", "句:下一轮计数归零后合并成功。", "tts:stop"]
    );
}
