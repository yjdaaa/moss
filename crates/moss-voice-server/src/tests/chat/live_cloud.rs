//! Deepgram + Fish Audio 真实接口的整轮对话（手动跑）：真实语音服务 + 模拟设备上行 Opus，大模型是替身。
//!
//! `DEEPGRAM_API_KEY=… FISH_API_KEY=… MOSS_TEST_WAV=<16k 单声道 wav> cargo test -p moss-voice-server live_deepgram_fish -- --ignored --nocapture`

use moss_voice_providers::deepgram::DeepgramAsr;
use moss_voice_providers::fish::FishTts;

use super::*;

#[test]
#[ignore = "调用真实 Deepgram 与 Fish Audio 接口，需要密钥"]
fn live_deepgram_fish_full_turn() {
    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("需要 {name}"));
    let wav = std::fs::read(env("MOSS_TEST_WAV")).unwrap();
    let speech = moss_voice_providers::wav::decode_wav(&wav).unwrap();
    assert_eq!(speech.sample_rate, UP);

    let run = |deepgram_key: &str, fish_key: &str| {
        let asr = Arc::new(
            DeepgramAsr::new(
                "wss://api.deepgram.com/v1/listen",
                deepgram_key,
                "nova-2",
                &[],
            )
            .unwrap(),
        );
        let tts = FishTts::new(
            "https://api.fish.audio/v1/tts",
            fish_key,
            "s3-pro-free",
            "",
            1.1,
        )
        .unwrap();
        let llm = FakeLlm {
            rounds: Mutex::new(VecDeque::from([say(&["今天晴，", "适合出门。"])])),
            ..FakeLlm::default()
        };
        let conversation = Conversation::new(
            asr.clone(),
            Arc::new(llm),
            Arc::new(tts),
            Arc::new(FakeTools::default()),
            ConversationSettings::default(),
        )
        .with_streaming_asr(asr);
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
        let mut device = chat_device(&server, &registry, 1);
        device
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        send_json(
            &mut device,
            r#"{"type":"listen","state":"start","mode":"manual"}"#,
        );
        // 按真机节奏每 60 ms 送一帧，流式识别才会边说边出字
        for (index, frame) in uplink(&speech.samples).iter().enumerate() {
            device
                .send(Message::binary(
                    encode_frame(1, frame, index as u32 * 60).unwrap(),
                ))
                .unwrap();
            std::thread::sleep(Duration::from_millis(60));
        }
        let spoken = Instant::now();
        send_json(&mut device, r#"{"type":"listen","state":"stop"}"#);
        let items = collect_items(&mut device);
        let frames = items
            .iter()
            .filter(|item| matches!(item, Item::Frame))
            .count();
        println!(
            "{:?}，{frames} 帧，说完到播完 {:?}",
            texts(&items),
            spoken.elapsed()
        );
        for timing in &server.status().timings {
            println!("  {timing:?}");
        }
        (items, frames, device, server)
    };

    let (items, frames, _device, _server) = run(&env("DEEPGRAM_API_KEY"), &env("FISH_API_KEY"));
    let texts_ok = texts(&items);
    assert!(texts_ok[0].contains("天气"), "{texts_ok:?}");
    assert!(frames > 10, "应有真实语音下发");

    // 合成密钥失效：真实 401 必须变成一条带原因的屏幕提示
    let (_, frames, mut device, _server) = run(&env("DEEPGRAM_API_KEY"), "invalid-key");
    assert_eq!(frames, 0);
    let alert = read_json(&mut device);
    println!("{alert}");
    assert_eq!(alert["status"], "合成密钥无效");
}
