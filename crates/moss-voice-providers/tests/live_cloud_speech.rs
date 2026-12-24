//! 云端语音真实接口互测（手动跑）：一家念、另一家听，听回来的文字要和原句对得上。
//!
//! 需要环境变量 `DEEPGRAM_API_KEY`、`ELEVENLABS_API_KEY`、`ASSEMBLYAI_API_KEY`、`FISH_API_KEY`：
//! `cargo test -p moss-voice-providers --test live_cloud_speech -- --ignored --nocapture`

use std::time::Duration;

use moss_ai_protocol::catalog::{elevenlabs_default_voice_id, elevenlabs_voices_url};
use moss_voice_providers::assemblyai::AssemblyAiAsr;
use moss_voice_providers::deepgram::{DeepgramAsr, DeepgramTts};
use moss_voice_providers::elevenlabs::{ElevenLabsTts, list_voices};
use moss_voice_providers::fish::FishTts;
use moss_voice_providers::resample::Resampler;
use moss_voice_providers::{Asr, StreamingAsr, Tts, wav};

const CHINESE: &str = "今天天气很好，我们一起去公园散步。";

fn key(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("需要 {name}"))
}

/// 只留文字与数字、统一小写，比较时不受标点和空格影响
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[tokio::test]
#[ignore = "调用真实 Deepgram 接口，需要密钥"]
async fn deepgram_speaks_english_and_hears_it_back() {
    let key = key("DEEPGRAM_API_KEY");
    let pcm = DeepgramTts::new(
        "https://api.deepgram.com/v1/speak",
        &key,
        "aura-2-thalia-en",
        1.0,
    )
    .unwrap()
    .synthesize("The laser engraver is ready to start.")
    .await
    .unwrap();
    // MOSS 的识别固定用中文，听英文要直接调官方整段接口并指定英文
    let reply: serde_json::Value = reqwest::Client::new()
        .post("https://api.deepgram.com/v1/listen?model=nova-2&language=en")
        .header("Authorization", format!("Token {key}"))
        .header("Content-Type", "audio/wav")
        .body(wav::encode_wav(&pcm.samples, pcm.sample_rate))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let text = reply["results"]["channels"][0]["alternatives"][0]["transcript"]
        .as_str()
        .unwrap();
    println!("Deepgram 念英文 → Deepgram 听到：{text}");
    assert_eq!(plain(text), "thelaserengraverisreadytostart");
}

#[tokio::test]
#[ignore = "调用真实 ElevenLabs 与 Deepgram 接口，需要密钥"]
async fn elevenlabs_speaks_chinese_and_deepgram_hears_it() {
    let eleven = key("ELEVENLABS_API_KEY");
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let pcm = ElevenLabsTts::new(
        "https://api.elevenlabs.io/v1/text-to-speech",
        &eleven,
        "eleven_multilingual_v2",
        elevenlabs_default_voice_id(now),
        1.0,
    )
    .unwrap()
    .synthesize(CHINESE)
    .await
    .unwrap();
    let text = DeepgramAsr::new(
        "wss://api.deepgram.com/v1/listen",
        &key("DEEPGRAM_API_KEY"),
        "nova-2",
        &[],
    )
    .unwrap()
    .transcribe(&pcm.samples, pcm.sample_rate)
    .await
    .unwrap();
    println!("ElevenLabs 念中文 → Deepgram 听到：{text}");
    let heard = plain(&text);
    assert!(heard.contains("天气很好") && heard.contains("公园散步"));
}

#[tokio::test]
#[ignore = "调用真实 ElevenLabs 接口，需要密钥"]
async fn elevenlabs_lists_account_voices() {
    let voices = list_voices(
        &elevenlabs_voices_url("https://api.elevenlabs.io").unwrap(),
        &key("ELEVENLABS_API_KEY"),
    )
    .await
    .unwrap();
    println!("ElevenLabs 账号音色 {} 个", voices.len());
    assert!(!voices.is_empty());
}

#[tokio::test]
#[ignore = "调用真实 Fish Audio 与 AssemblyAI 接口，需要密钥"]
async fn fish_speaks_chinese_and_assemblyai_hears_it() {
    let pcm = FishTts::new(
        "https://api.fish.audio/v1/tts",
        &key("FISH_API_KEY"),
        "s3-pro-free",
        "",
        1.0,
    )
    .unwrap()
    .synthesize(CHINESE)
    .await
    .unwrap();
    let samples = Resampler::new(pcm.sample_rate, 16_000).process(&pcm.samples);
    let assembly = key("ASSEMBLYAI_API_KEY");
    for model in [
        "assemblyai-stt-3-7-realtime-agent",
        "assemblyai-stt-3-7-realtime",
        "universal-3-6-pro",
    ] {
        let asr = AssemblyAiAsr::new(
            "wss://streaming.assemblyai.com/v3/ws",
            &assembly,
            model,
            &["公园".into()],
        )
        .unwrap();
        // 按真人说话的速度送，和小智实际使用一致
        let mut stream = asr.start();
        for chunk in samples.chunks(960) {
            stream.feed(chunk);
            tokio::select! {
                text = stream.next_interim() => println!("  … {text}"),
                () = tokio::time::sleep(Duration::from_millis(60)) => {}
            }
        }
        let spoken = std::time::Instant::now();
        let text = stream.finish().await.unwrap();
        println!(
            "Fish 念中文 → AssemblyAI {model} 听到：{text}（说完后 {:?}）",
            spoken.elapsed()
        );
        let heard = plain(&text);
        assert!(
            heard.contains("天气很好") && heard.contains("公园散步"),
            "{model}"
        );
    }
}
