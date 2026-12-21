use super::*;

#[test]
fn urls_are_normalized_to_final_values() {
    assert_eq!(llm_base_url(" https://h/v1/ "), "https://h/v1");
    assert_eq!(
        llm_base_url("https://h/v1/chat/completions"),
        "https://h/v1"
    );
    assert_eq!(
        asr_full_url("https://h/v1"),
        "https://h/v1/audio/transcriptions"
    );
    assert_eq!(
        asr_full_url("https://h/v1/audio/transcriptions/"),
        "https://h/v1/audio/transcriptions"
    );
    assert_eq!(tts_full_url("https://h/v1/"), "https://h/v1/audio/speech");
    assert_eq!(
        tts_full_url("https://h/v1/audio/speech"),
        "https://h/v1/audio/speech"
    );
}

#[test]
fn resolve_validates_and_blank_means_unchanged() {
    assert_eq!(
        resolve(Section::Llm, &SectionInput::default()).unwrap(),
        None
    );
    assert!(resolve(Section::Llm, &input("ftp://h", "k", "m")).is_err());
    assert!(resolve(Section::Llm, &input("https://h/v1", "k", "")).is_err());
    assert!(resolve(Section::Llm, &input("https://<host>/v1", "k", "m")).is_err());
    let tts = SectionInput {
        voice: String::new(),
        ..input("https://h/v1", "k", "tts-1")
    };
    assert!(resolve(Section::Tts, &tts).unwrap_err().contains("音色"));
    let tts = SectionInput {
        voice: "alloy".into(),
        speed: Some(9.0),
        ..input("https://h/v1", "k", "tts-1")
    };
    assert!(resolve(Section::Tts, &tts).unwrap_err().contains("语速"));
    let resolved = resolve(Section::Asr, &input("https://h/v1", " k ", "whisper-1"))
        .unwrap()
        .unwrap();
    assert_eq!(resolved.url, "https://h/v1/audio/transcriptions");
    assert_eq!(resolved.api_key, "k");
    // Debug 输出不含密钥
    let debug = format!(
        "{resolved:?} {:?}",
        input("https://h", "sk-secret-123", "m")
    );
    assert!(!debug.contains("sk-secret-123"), "{debug}");
}

#[test]
fn llm_test_checks_tool_calls_and_sends_key_only_in_header() {
    let reply = br#"{"choices":[{"message":{"role":"assistant","tool_calls":[{"id":"1","type":"function","function":{"name":"get_time","arguments":"{}"}}]}}]}"#;
    let (base, rx) = serve_once(
        "HTTP/1.1 200 OK",
        "Content-Type: application/json\r\n",
        reply.to_vec(),
    );
    let resolved = resolve(
        Section::Llm,
        &input(&format!("{base}/v1"), "sk-fake-llm-key", "m1"),
    )
    .unwrap()
    .unwrap();
    let result = test_section(&resolved);
    assert!(result.ok, "{result:?}");
    assert_eq!(result.final_url, format!("{base}/v1"));
    let received = rx.recv().unwrap();
    assert!(
        received.head.starts_with("POST /v1/chat/completions"),
        "{}",
        received.head
    );
    assert!(
        received
            .head
            .to_ascii_lowercase()
            .contains("authorization: bearer sk-fake-llm-key")
    );
    let body: serde_json::Value = serde_json::from_slice(&received.body).unwrap();
    assert_eq!(body["model"], "m1");
    assert_eq!(body["tools"][0]["function"]["name"], "get_time");
    let shown = serde_json::to_string(&result).unwrap();
    assert!(!shown.contains("sk-fake-llm-key"));

    // 有回答但没有工具调用：不算通过
    let reply = br#"{"choices":[{"message":{"role":"assistant","content":"12:00"}}]}"#;
    let (base, _rx) = serve_once(
        "HTTP/1.1 200 OK",
        "Content-Type: application/json\r\n",
        reply.to_vec(),
    );
    let resolved = resolve(Section::Llm, &input(&base, "k", "m"))
        .unwrap()
        .unwrap();
    let result = test_section(&resolved);
    assert!(!result.ok);
    assert!(result.detail.contains("工具调用"), "{result:?}");
}

#[test]
fn redirects_are_not_followed_and_auth_errors_are_explained() {
    let (base, _rx) = serve_once(
        "HTTP/1.1 302 Found",
        "Location: http://127.0.0.1:1/elsewhere\r\n",
        Vec::new(),
    );
    let resolved = resolve(
        Section::Tts,
        &SectionInput {
            voice: "alloy".into(),
            ..input(&base, "k", "tts-1")
        },
    )
    .unwrap()
    .unwrap();
    let result = test_section(&resolved);
    assert!(!result.ok);
    assert_eq!(result.http_status, Some(302));
    assert!(result.detail.contains("不跟随"), "{result:?}");

    let (base, _rx) = serve_once(
        "HTTP/1.1 401 Unauthorized",
        "Content-Type: application/json\r\n",
        br#"{"error":{"message":"Incorrect API key provided: sk-fake***"}}"#.to_vec(),
    );
    let resolved = resolve(Section::Llm, &input(&base, "sk-fake-key", "m"))
        .unwrap()
        .unwrap();
    let result = test_section(&resolved);
    assert!(!result.ok);
    assert!(result.detail.contains("鉴权失败"), "{result:?}");
    assert!(!result.detail.contains("sk-fake-key"));
}

#[test]
fn asr_sends_multipart_audio_and_tts_expects_audio() {
    let (base, rx) = serve_once(
        "HTTP/1.1 200 OK",
        "Content-Type: application/json\r\n",
        br#"{"text":""}"#.to_vec(),
    );
    let resolved = resolve(Section::Asr, &input(&base, "k", "whisper-1"))
        .unwrap()
        .unwrap();
    let result = test_section(&resolved);
    assert!(result.ok, "{result:?}");
    let received = rx.recv().unwrap();
    assert!(
        received.head.starts_with("POST /audio/transcriptions"),
        "{}",
        received.head
    );
    assert!(received.head.contains("multipart/form-data; boundary="));
    let text = String::from_utf8_lossy(&received.body);
    assert!(
        text.contains("name=\"model\"")
            && text.contains("whisper-1")
            && text.contains("name=\"language\"")
            && text.contains("\r\n\r\nzh\r\n")
            && text.contains("RIFF")
    );

    let (base, rx) = serve_once(
        "HTTP/1.1 200 OK",
        "Content-Type: audio/mpeg\r\n",
        vec![0xFF, 0xFB, 0x90, 0x00, 1, 2, 3],
    );
    let tts = SectionInput {
        voice: "alloy".into(),
        speed: Some(1.2),
        ..input(&base, "k", "tts-1")
    };
    let result = test_section(&resolve(Section::Tts, &tts).unwrap().unwrap());
    assert!(result.ok, "{result:?}");
    let body: serde_json::Value = serde_json::from_slice(&rx.recv().unwrap().body).unwrap();
    assert_eq!(body["voice"], "alloy");
    assert_eq!(body["speed"], 1.2);

    let (base, _rx) = serve_once(
        "HTTP/1.1 200 OK",
        "Content-Type: application/json\r\n",
        br#"{"error":"x"}"#.to_vec(),
    );
    let tts = SectionInput {
        voice: "alloy".into(),
        ..input(&base, "k", "tts-1")
    };
    assert!(!test_section(&resolve(Section::Tts, &tts).unwrap().unwrap()).ok);
}

#[test]
fn doubao_is_only_for_builtin_asr_and_tts() {
    let doubao = |url: &str, model: &str| SectionInput {
        kind: ProviderKind::Doubao,
        ..input(url, "k", model)
    };
    // 外部服务端链路不接受豆包
    assert!(
        resolve(Section::Asr, &doubao("", ""))
            .unwrap_err()
            .contains("外部服务端")
    );
    assert!(
        resolve_builtin(Section::Llm, &doubao("", ""))
            .unwrap_err()
            .contains("OpenAI 兼容")
    );
    // 地址与资源 ID 留空用默认值
    let asr = resolve_builtin(Section::Asr, &doubao("", ""))
        .unwrap()
        .unwrap();
    assert_eq!(
        (asr.kind, asr.url.as_str(), asr.model.as_str()),
        (ProviderKind::Doubao, DOUBAO_ASR_URL, DOUBAO_ASR_RESOURCE)
    );
    let custom = resolve_builtin(
        Section::Asr,
        &doubao(
            "wss://h/api/v3/sauc/bigmodel/",
            "volc.seedasr.sauc.duration",
        ),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        (custom.url.as_str(), custom.model.as_str()),
        ("wss://h/api/v3/sauc/bigmodel", "volc.seedasr.sauc.duration")
    );
    assert!(
        resolve_builtin(Section::Asr, &doubao("https://h", ""))
            .unwrap_err()
            .contains("wss://")
    );
    // 合成：音色必填，语速 0.5 ~ 2.0
    assert!(
        resolve_builtin(Section::Tts, &doubao("", ""))
            .unwrap_err()
            .contains("音色")
    );
    let tts = SectionInput {
        voice: "zh_female_test".into(),
        speed: Some(1.5),
        ..doubao("", "")
    };
    let resolved = resolve_builtin(Section::Tts, &tts).unwrap().unwrap();
    assert_eq!(
        (
            resolved.url.as_str(),
            resolved.model.as_str(),
            resolved.speed
        ),
        (DOUBAO_TTS_URL, DOUBAO_TTS_RESOURCE, 1.5)
    );
    assert!(
        resolve_builtin(
            Section::Tts,
            &SectionInput {
                speed: Some(3.0),
                ..tts.clone()
            }
        )
        .unwrap_err()
        .contains("0.5")
    );
    // 接口类型参与“测试通过的就是保存的”比对
    let openai = resolve_builtin(
        Section::Tts,
        &SectionInput {
            kind: ProviderKind::Openai,
            url: "https://h/v1".into(),
            model: "tts-1".into(),
            ..tts
        },
    )
    .unwrap()
    .unwrap();
    assert_ne!(openai.fingerprint(), resolved.fingerprint());
    // 旧版输入没有 kind：按 OpenAI 兼容处理
    let legacy: SectionInput =
        serde_json::from_str(r#"{"url":"https://h/v1","model":"m"}"#).unwrap();
    assert_eq!(legacy.kind, ProviderKind::Openai);
}

#[test]
fn unreachable_address_reports_without_url() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let resolved = resolve(
        Section::Llm,
        &input(&format!("http://127.0.0.1:{port}/v1?key=abc"), "k", "m"),
    )
    .unwrap()
    .unwrap();
    let result = test_section(&resolved);
    assert!(!result.ok);
    assert!(!result.detail.contains("key=abc"), "{result:?}");
}

#[test]
fn test_wav_is_a_valid_one_second_pcm_file() {
    let wav = test_wav();
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(wav.len(), 44 + 32_000);
}

#[test]
fn gpt_sovits_resolves_lan_url_prompt_text_and_rejects_public_http() {
    let lan_input = SectionInput {
        kind: ProviderKind::GptSovits,
        url: "http://192.168.0.2:9880".into(),
        model: String::new(),
        voice: "voices/moss.wav".into(),
        prompt_text: "你好，我是 MOSS。".into(),
        speed: Some(1.1),
        ..Default::default()
    };
    let resolved = resolve_builtin(Section::Tts, &lan_input).unwrap().unwrap();
    assert_eq!(resolved.kind, ProviderKind::GptSovits);
    assert_eq!(resolved.url, "http://192.168.0.2:9880/tts");
    assert_eq!(resolved.model, GPT_SOVITS_DEFAULT_MODEL);
    assert_eq!(resolved.voice, "voices/moss.wav");
    assert_eq!(resolved.prompt_text, "你好，我是 MOSS。");

    let mut changed_prompt = lan_input.clone();
    changed_prompt.prompt_text = "换一句参考台词".into();
    let resolved_b = resolve_builtin(Section::Tts, &changed_prompt)
        .unwrap()
        .unwrap();
    assert_ne!(resolved.fingerprint(), resolved_b.fingerprint());

    // 公网明文 HTTP 拒绝，Tailscale 100.64.0.0/10 放行
    let pub_http = SectionInput {
        kind: ProviderKind::GptSovits,
        url: "http://tts.example.com:9880".into(),
        voice: "default".into(),
        ..Default::default()
    };
    assert!(resolve_builtin(Section::Tts, &pub_http).is_err());

    let tailscale_in = SectionInput {
        kind: ProviderKind::GptSovits,
        url: "http://100.64.0.2:9881".into(),
        model: "indextts".into(),
        voice: "default".into(),
        ..Default::default()
    };
    let ts_resolved = resolve_builtin(Section::Tts, &tailscale_in)
        .unwrap()
        .unwrap();
    assert_eq!(ts_resolved.url, "http://100.64.0.2:9881/tts");
    assert_eq!(ts_resolved.model, "indextts");

    // GPT-SoVITS 不支持填 default，空路径按引擎分别给出角色包或 --ref-audio 指引
    let sovits_default_voice = SectionInput {
        kind: ProviderKind::GptSovits,
        url: "http://127.0.0.1:9880".into(),
        model: "gpt-sovits".into(),
        voice: "default".into(),
        ..Default::default()
    };
    assert!(
        resolve_builtin(Section::Tts, &sovits_default_voice)
            .unwrap_err()
            .contains("不支持填 default")
    );
}

#[test]
fn dashscope_voice_model_selects_matching_endpoint_and_only_supported_modes() {
    assert!(DASHSCOPE_TTS_MODELS.contains(&"qwen3-tts-flash"));
    let mut config = SectionInput {
        kind: ProviderKind::Dashscope,
        voice: "Cherry".into(),
        ..input(
            "https://relay.example/tenant/compatible-mode/v1",
            "sk-test",
            "qwen3-tts-flash",
        )
    };
    for model in [
        "qwen3-tts-flash",
        "qwen-tts-latest",
        "qwen-audio-3.1-tts-flash",
        "cosyvoice-v3.5-plus",
    ] {
        config.model = model.into();
        let resolved = resolve_builtin(Section::Tts, &config).unwrap().unwrap();
        let suffix = if model.starts_with("qwen3-") || model.starts_with("qwen-tts") {
            "aigc/multimodal-generation/generation"
        } else {
            "audio/tts/SpeechSynthesizer"
        };
        assert_eq!(
            resolved.url,
            format!("https://relay.example/tenant/api/v1/services/{suffix}")
        );
        assert_eq!(
            resolve_list_request(Section::Tts, &config).unwrap().url,
            resolved.url
        );
    }
    config.model = "qwen3-tts-flash-realtime".into();
    assert!(resolve_builtin(Section::Tts, &config).is_err());
    assert!(
        resolve_builtin(
            Section::Asr,
            &input("https://dashscope.aliyuncs.com", "sk-test", "whisper-1")
        )
        .unwrap_err()
        .contains("/audio/transcriptions")
    );
}

#[test]
fn dashscope_audio_rejects_third_party_token_plan_host() {
    let err = validate_dashscope_gateway_and_key(
        "https://token-plan.relay.example/tenant/v1",
        "sk-test",
        "qwen3-tts-flash",
    )
    .unwrap_err();
    assert!(err.contains("Token Plan 套餐端点"), "{err}");
    assert!(
        validate_dashscope_gateway_and_key(
            "https://relay.example/tenant/v1",
            "sk-test",
            "qwen3-tts-flash",
        )
        .is_ok()
    );
}
