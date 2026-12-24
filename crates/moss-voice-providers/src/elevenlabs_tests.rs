use super::*;
use crate::test_http::fake_server;
use tokio::sync::mpsc::unbounded_channel;

fn tts(root: &str, speed: f32) -> ElevenLabsTts {
    let url = format!("{root}/v1/text-to-speech");
    ElevenLabsTts::new(
        &url,
        " el-key ",
        "eleven_multilingual_v2",
        " voice1 ",
        speed,
    )
    .unwrap()
}

#[tokio::test]
async fn sends_only_xi_api_key_and_streams_pcm() {
    let (root, server) = fake_server(
        "200 OK",
        "content-type: audio/pcm\r\n",
        vec![vec![1, 0, 2], vec![0, 3, 0]],
    )
    .await;
    let (tx, mut rx) = unbounded_channel();
    tts(&root, 9.0).synthesize_stream("你好", tx).await.unwrap();
    let mut samples = Vec::new();
    while let Some(part) = rx.recv().await {
        assert_eq!(part.sample_rate, 16_000);
        samples.extend(part.samples);
    }
    assert_eq!(samples, [1, 2, 3]);
    let request = server.await.unwrap();
    let (head, body) = request.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("POST /v1/text-to-speech/voice1?output_format=pcm_16000 "));
    let head = head.to_ascii_lowercase();
    assert_eq!(head.matches("\r\nxi-api-key: el-key\r\n").count(), 1);
    assert!(!head.contains("authorization"), "只能有一个鉴权头");
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["text"], "你好");
    assert_eq!(body["model_id"], "eleven_multilingual_v2");
    let speed = body["voice_settings"]["speed"].as_f64().unwrap();
    assert!((speed - 1.2).abs() < 1e-6, "语速超范围时取官方上限");
}

#[tokio::test]
async fn normal_speed_keeps_the_voice_own_settings() {
    let (root, server) =
        fake_server("200 OK", "content-type: audio/pcm\r\n", vec![vec![1, 0]]).await;
    assert_eq!(tts(&root, 1.0).synthesize("好").await.unwrap().samples, [1]);
    assert!(!server.await.unwrap().contains("voice_settings"));
}

#[tokio::test]
async fn http_errors_are_classified_with_upstream_words_and_no_key() {
    let message = r#"{"detail":{"type":"x","code":"y","message":"voice is gone"}}"#;
    let invalid = r#"{"detail":[{"loc":["body"],"msg":"voice is gone","type":"z"}]}"#;
    for (status, body, category) in [
        ("401 Unauthorized", message, DiagCategory::Auth),
        ("402 Payment Required", message, DiagCategory::Quota),
        ("429 Too Many Requests", message, DiagCategory::Quota),
        ("400 Bad Request", message, DiagCategory::Config),
        ("404 Not Found", message, DiagCategory::Config),
        ("422 Unprocessable Entity", invalid, DiagCategory::Config),
        ("503 Service Unavailable", message, DiagCategory::Model),
    ] {
        let (root, _server) = fake_server(status, "", vec![body.as_bytes().to_vec()]).await;
        let error = tts(&root, 1.0).synthesize("好").await.unwrap_err();
        assert_eq!(error.category, category, "{status}");
        assert!(
            error
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("voice is gone"),
            "{status}: {error:?}"
        );
        assert!(!format!("{error:?}").contains("el-key"));
    }
}

#[tokio::test]
async fn library_voice_refusal_for_free_accounts_is_not_reported_as_no_balance() {
    let body = r#"{"detail":{"message":"Free users cannot use library voices via the API."}}"#;
    let (root, _server) =
        fake_server("402 Payment Required", "", vec![body.as_bytes().to_vec()]).await;
    let error = tts(&root, 1.0).synthesize("好").await.unwrap_err();
    assert_eq!(error.category, DiagCategory::Config);
    assert!(error.message.contains("HTTP 402，免费账号用不了这个音色"));
    assert!(error.hint.unwrap().contains("刷新音色"));
    assert_eq!(error.upstream_error.unwrap().raw_status, Some(402));
}

#[tokio::test]
async fn empty_or_non_audio_reply_is_an_error() {
    for (headers, body) in [
        ("content-type: audio/pcm\r\n", vec![]),
        ("content-type: application/json\r\n", b"{}".to_vec()),
    ] {
        let (root, _server) = fake_server("200 OK", headers, vec![body]).await;
        assert!(tts(&root, 1.0).synthesize("好").await.is_err());
    }
}

#[tokio::test]
async fn lists_voices_with_the_same_single_auth_header() {
    let body = r#"{"voices":[{"voice_id":"v1","name":"Talia","category":"premade","labels":{}},{"voice_id":"v2","name":"我的声音"}]}"#;
    let (root, server) = fake_server(
        "200 OK",
        "content-type: application/json\r\n",
        vec![body.as_bytes().to_vec()],
    )
    .await;
    let voices = list_voices(&format!("{root}/v1/voices"), "el-key")
        .await
        .unwrap();
    assert_eq!(voices.len(), 2);
    assert_eq!(voices[1].voice_id, "v2");
    assert_eq!(voices[1].name, "我的声音");
    let head = server.await.unwrap().to_ascii_lowercase();
    assert!(head.starts_with("get /v1/voices "));
    assert_eq!(head.matches("xi-api-key: el-key").count(), 1);
    assert!(!head.contains("authorization"));

    let (root, _server) = fake_server(
        "401 Unauthorized",
        "",
        vec![br#"{"detail":{"message":"bad key"}}"#.to_vec()],
    )
    .await;
    let error = list_voices(&format!("{root}/v1/voices"), "el-key")
        .await
        .unwrap_err();
    assert_eq!(error.category, DiagCategory::Auth);
    let (root, _server) = fake_server("200 OK", "", vec![b"{\"items\":[]}".to_vec()]).await;
    assert!(
        list_voices(&format!("{root}/v1/voices"), "el-key")
            .await
            .is_err(),
        "缺 voices 字段不能当成空列表"
    );
}

#[test]
fn blank_key_or_unsafe_voice_is_rejected_before_any_request() {
    let url = "https://api.elevenlabs.io/v1/text-to-speech";
    let error = ElevenLabsTts::new(url, " ", "eleven_multilingual_v2", "voice1", 1.0).unwrap_err();
    assert_eq!(error.category, DiagCategory::Auth);
    let error = ElevenLabsTts::new(url, "k", "eleven_multilingual_v2", "../user", 1.0).unwrap_err();
    assert_eq!(error.category, DiagCategory::Config);
    let tts = ElevenLabsTts::new(url, "el-key", "eleven_multilingual_v2", "voice1", 1.0).unwrap();
    assert!(!format!("{tts:?}").contains("el-key"));
    assert!(!tts.voice_identity().unwrap().contains("el-key"));
}
