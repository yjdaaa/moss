use super::*;
use crate::test_http::fake_server;
use tokio::sync::mpsc::unbounded_channel;

fn tts(url: &str, voice: &str, speed: f32) -> FishTts {
    FishTts::new(url, "fish-key", "s3-pro-free", voice, speed).unwrap()
}

#[tokio::test]
async fn streams_pcm_and_rejoins_split_samples() {
    // 1、2、3 三个样本，从第二个样本中间切开
    let (url, server) = fake_server(
        "200 OK",
        "content-type: audio/pcm\r\n",
        vec![vec![1, 0, 2], vec![0, 3, 0]],
    )
    .await;
    let (tx, mut rx) = unbounded_channel();
    tts(&url, " voice-1 ", 9.0)
        .synthesize_stream("你好", tx)
        .await
        .unwrap();
    let mut samples = Vec::new();
    while let Some(part) = rx.recv().await {
        assert_eq!(part.sample_rate, 24_000);
        samples.extend(part.samples);
    }
    assert_eq!(samples, [1, 2, 3]);
    let request = server.await.unwrap();
    let (head, body) = request.split_once("\r\n\r\n").unwrap();
    let head = head.to_ascii_lowercase();
    assert_eq!(head.matches("authorization: bearer fish-key").count(), 1);
    assert!(head.contains("\r\nmodel: s3-pro-free"));
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["reference_id"], "voice-1");
    assert_eq!(body["prosody"]["speed"], 2.0, "语速超范围时取官方上限");
    assert_eq!(body["format"], "pcm");
    assert!(
        body.get("latency").is_none(),
        "s3-pro-free 不应发送 latency 字段"
    );
}

#[tokio::test]
async fn s3_pro_sends_low_latency_by_default_and_free_never_sends_latency() {
    // 1. s3-pro 默认发送 latency="low"
    let (url, server) =
        fake_server("200 OK", "content-type: audio/pcm\r\n", vec![vec![1, 0]]).await;
    FishTts::new(&url, "fish-key", "s3-pro", "v1", 1.0)
        .unwrap()
        .synthesize("你好")
        .await
        .unwrap();
    let req = server.await.unwrap();
    let (head, body) = req.split_once("\r\n\r\n").unwrap();
    assert!(head.to_ascii_lowercase().contains("\r\nmodel: s3-pro\r\n"));
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["latency"], "low");

    // 2. s3-pro 显式指定 balanced 时发送 latency="balanced"
    let (url, server) =
        fake_server("200 OK", "content-type: audio/pcm\r\n", vec![vec![1, 0]]).await;
    FishTts::new(&url, "fish-key", "s3-pro", "v1", 1.0)
        .unwrap()
        .with_latency(FishLatency::Balanced)
        .synthesize("你好")
        .await
        .unwrap();
    let req = server.await.unwrap();
    let (_, body) = req.split_once("\r\n\r\n").unwrap();
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["latency"], "balanced");

    // 3. s3-pro-free 即使显式调用 with_latency(Low) 也绝不发送 latency 字段
    let (url, server) =
        fake_server("200 OK", "content-type: audio/pcm\r\n", vec![vec![1, 0]]).await;
    FishTts::new(&url, "fish-key", "s3-pro-free", "v1", 1.0)
        .unwrap()
        .with_latency(FishLatency::Low)
        .synthesize("你好")
        .await
        .unwrap();
    let req = server.await.unwrap();
    let (_, body) = req.split_once("\r\n\r\n").unwrap();
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert!(
        body.get("latency").is_none(),
        "s3-pro-free 必须忽略 latency 参数，实际：{body}"
    );
}

#[tokio::test]
async fn omits_voice_when_blank() {
    let (url, server) =
        fake_server("200 OK", "content-type: audio/pcm\r\n", vec![vec![1, 0]]).await;
    assert_eq!(
        tts(&url, " ", 1.0).synthesize("好").await.unwrap().samples,
        [1]
    );
    assert!(!server.await.unwrap().contains("reference_id"));
}

#[tokio::test]
async fn http_errors_are_classified_without_leaking_key() {
    for (status, category) in [
        ("401 Unauthorized", DiagCategory::Auth),
        ("402 Payment Required", DiagCategory::Quota),
        ("429 Too Many Requests", DiagCategory::Quota),
        ("400 Bad Request", DiagCategory::Config),
        ("302 Found", DiagCategory::Config),
        ("503 Service Unavailable", DiagCategory::Model),
    ] {
        let headers = "location: http://127.0.0.1:1/\r\n";
        let (url, _server) = fake_server(
            status,
            headers,
            vec![br#"{"message":"Reference not found"}"#.to_vec()],
        )
        .await;
        let error = tts(&url, "", 1.0).synthesize("好").await.unwrap_err();
        assert_eq!(error.category, category, "{status}");
        assert!(
            error
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("Reference not found")
        );
        assert!(!format!("{error:?}").contains("fish-key"));
    }
}

#[tokio::test]
async fn empty_or_non_audio_reply_is_an_error() {
    for (headers, body) in [
        ("content-type: audio/pcm\r\n", vec![]),
        ("content-type: application/json\r\n", b"{}".to_vec()),
    ] {
        let (url, _server) = fake_server("200 OK", headers, vec![body]).await;
        assert!(tts(&url, "", 1.0).synthesize("好").await.is_err());
    }
}

#[test]
fn unknown_model_is_rejected_before_any_request() {
    let error =
        FishTts::new("https://api.fish.audio/v1/tts", "k", "s3-pro-fre", "", 1.0).unwrap_err();
    assert_eq!(error.category, DiagCategory::Config);
    assert!(FishTts::new("https://api.fish.audio/v1/tts", "", "s3-pro-free", "", 1.0).is_err());
}

/// 真实接口（手动跑，约 10 字，用免费模型）：`FISH_API_KEY=… cargo test -p moss-voice-providers fish_live -- --ignored --nocapture`
#[tokio::test]
#[ignore = "调用真实 Fish Audio 接口，需要密钥"]
async fn fish_live() {
    let key = std::env::var("FISH_API_KEY").expect("需要 FISH_API_KEY");
    let tts = FishTts::new(
        "https://api.fish.audio/v1/tts",
        &key,
        "s3-pro-free",
        "",
        1.1,
    )
    .unwrap();
    let (tx, mut rx) = unbounded_channel();
    let started = std::time::Instant::now();
    let (result, (first, blocks, samples)) =
        tokio::join!(tts.synthesize_stream("你好，我是小智。", tx), async {
            let (mut first, mut blocks, mut samples) = (None, 0, 0);
            while let Some(part) = rx.recv().await {
                first.get_or_insert_with(|| started.elapsed());
                blocks += 1;
                samples += part.samples.len();
            }
            (first, blocks, samples)
        });
    result.unwrap();
    println!(
        "首块 {first:?}，共 {blocks} 块，{:.1} 秒声音，总耗时 {:?}",
        samples as f32 / 24_000.0,
        started.elapsed()
    );
    assert!(samples > 12_000);
}
