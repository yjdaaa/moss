//! 合成整轮失败时的提示，以及固定话术落盘（2026-12-23）。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::conversation::{SpeechStore, TTS_FAILED_SPEECH};
use moss_voice_providers::DiagCategory;

/// 带音色身份的假云端合成；`broken` 打开后所有请求都按密钥失效报错。
struct CloudTts {
    voice: &'static str,
    said: Mutex<Vec<String>>,
    broken: AtomicBool,
}

impl CloudTts {
    fn new(voice: &'static str) -> Arc<Self> {
        Arc::new(Self {
            voice,
            said: Mutex::default(),
            broken: AtomicBool::new(false),
        })
    }

    fn requests(&self) -> usize {
        self.said.lock().unwrap().len()
    }
}

impl Tts for CloudTts {
    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        Box::pin(async move {
            self.said.lock().unwrap().push(text.to_owned());
            if self.broken.load(Ordering::Acquire) {
                return Err(ProviderError::with_category(
                    DiagCategory::Auth,
                    "语音合成返回 HTTP 401",
                ));
            }
            Ok(Pcm {
                samples: tone(16_000, 300.0, 300, 6000.0),
                sample_rate: 16_000,
            })
        })
    }

    fn voice_identity(&self) -> Option<String> {
        Some(self.voice.to_owned())
    }
}

fn conversation(
    tts: Arc<CloudTts>,
    answers: &[&'static str],
    store: Option<&Path>,
) -> Conversation {
    let llm = FakeLlm {
        rounds: Mutex::new(answers.iter().map(|answer| say(&[answer])).collect()),
        ..FakeLlm::default()
    };
    let mut conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(llm),
        tts,
        Arc::new(FakeTools::default()),
        ConversationSettings::default(),
    );
    conversation.speech_store = store.map(|dir| SpeechStore::new(dir.to_owned()));
    conversation
}

fn start(conversation: Conversation) -> (VoiceServer, Arc<FakeRegistry>) {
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
    (server, registry)
}

fn assert_alert(alert: &Value, answer: &str) {
    assert_eq!(alert["type"], "alert", "{alert}");
    assert_eq!(alert["status"], "合成密钥无效", "{alert}");
    assert_eq!(alert["message"], answer, "回答原文要留在屏幕上：{alert}");
}

#[test]
fn failed_answer_shows_one_alert_with_reason_and_keeps_answer_on_screen() {
    let tts = CloudTts::new("甲");
    tts.broken.store(true, Ordering::Release);
    let (server, registry) = start(conversation(tts.clone(), &["今天晴。", "好的。"], None));
    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 600);
    let items = texts(&collect_items(&mut device));
    assert_eq!(items, ["听:你好", "tts:start", "句:今天晴。", "tts:stop"]);
    assert_alert(&read_json(&mut device), "今天晴。");
    assert_eq!(
        tts.requests(),
        1,
        "没有缓存好的提示音时，绝不为提示再发合成请求"
    );

    // 恢复后下一轮正常出声，不会补发旧提示
    tts.broken.store(false, Ordering::Release);
    speak_manual(&mut device, 1, 600);
    let items = texts(&collect_items(&mut device));
    assert_eq!(items, ["听:你好", "tts:start", "句:好的。", "tts:stop"]);
}

#[test]
fn failed_answer_plays_cached_notice_then_alert_without_new_request() {
    let tts = CloudTts::new("甲");
    let conversation = conversation(tts.clone(), &["今天晴。"], None);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(conversation.prewarm_cache());
    let before = tts.requests();
    tts.broken.store(true, Ordering::Release);

    let (server, registry) = start(conversation);
    let mut device = chat_device(&server, &registry, 1);
    speak_manual(&mut device, 1, 600);
    let _ = collect_items(&mut device);
    let notice = collect_items(&mut device);
    assert_eq!(
        texts(&notice),
        [
            "tts:start".to_owned(),
            format!("句:{TTS_FAILED_SPEECH}"),
            "tts:stop".to_owned()
        ]
    );
    assert!(
        notice.iter().any(|item| matches!(item, Item::Frame)),
        "提示要真的出声"
    );
    assert_alert(&read_json(&mut device), "今天晴。");
    assert_eq!(tts.requests(), before + 1, "只有回答那一句发过请求");
}

#[tokio::test]
async fn fixed_phrases_are_synthesized_once_per_voice_across_restarts() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("voice-phrases");
    let restart = |voice, store| {
        let tts = CloudTts::new(voice);
        (conversation(tts.clone(), &[], store), tts)
    };

    let (first, tts) = restart("甲", Some(&dir));
    let phrases = first.fixed_phrases().len();
    assert_eq!(first.prewarm_cache().await, phrases);
    assert_eq!(tts.requests(), phrases);

    // 重启：一次请求都不发，且声音与刚合成时一致
    let (second, tts) = restart("甲", Some(&dir));
    assert_eq!(second.prewarm_cache().await, phrases);
    assert_eq!(tts.requests(), 0);
    assert_eq!(
        first
            .cached_speech_if_ready(TTS_FAILED_SPEECH)
            .unwrap()
            .samples,
        second
            .cached_speech_if_ready(TTS_FAILED_SPEECH)
            .unwrap()
            .samples
    );

    // 换音色才重新合成；换回来仍直接读盘
    let (other, tts) = restart("乙", Some(&dir));
    other.prewarm_cache().await;
    assert_eq!(tts.requests(), phrases);
    let (back, tts) = restart("甲", Some(&dir));
    back.prewarm_cache().await;
    assert_eq!(tts.requests(), 0);

    // 坏一个文件只补这一句
    let damaged = std::fs::read_dir(&dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(&damaged, b"RIFF").unwrap();
    let mut requests = 0;
    for voice in ["甲", "乙"] {
        let (repaired, tts) = restart(voice, Some(&dir));
        repaired.prewarm_cache().await;
        requests += tts.requests();
    }
    assert_eq!(requests, 1);

    // 清单以外的句子（可能含对话内容）绝不写盘
    let files = std::fs::read_dir(&dir).unwrap().count();
    second.prewarm_or_speak_for_test("明天下午三点去医院").await;
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), files);

    // 不接落盘缓存（改之前的行为）：每次重启都全部重新合成
    let (old, tts) = restart("甲", None);
    old.prewarm_cache().await;
    assert_eq!(tts.requests(), phrases);
}
