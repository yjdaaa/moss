use super::*;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

/// 服务端收到的内容：地址、鉴权头、音频字节数。
struct Seen {
    uri: String,
    auth: Vec<String>,
    audio_bytes: usize,
}

/// 假服务：先发 `early`（说话期间的结果），收到 `CloseStream` 后发 `late`，最后按 `close` 关闭。
async fn fake_server(
    early: Vec<&'static str>,
    late: Vec<&'static str>,
    close: Option<CloseFrame>,
) -> (String, tokio::task::JoinHandle<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/v1/listen", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut seen = Seen {
            uri: String::new(),
            auth: Vec::new(),
            audio_bytes: 0,
        };
        #[allow(clippy::result_large_err)]
        let mut ws =
            tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response: Response| {
                seen.uri = request.uri().to_string();
                seen.auth = request
                    .headers()
                    .get_all("authorization")
                    .iter()
                    .map(|value| value.to_str().unwrap().to_owned())
                    .collect();
                Ok::<_, ErrorResponse>(response)
            })
            .await
            .unwrap();
        for message in early {
            ws.send(WsMessage::text(message)).await.unwrap();
        }
        while let Some(Ok(message)) = ws.next().await {
            match message {
                WsMessage::Binary(data) => seen.audio_bytes += data.len(),
                WsMessage::Text(text) => {
                    assert_eq!(text.as_str(), r#"{"type":"CloseStream"}"#);
                    break;
                }
                _ => {}
            }
        }
        for message in late {
            ws.send(WsMessage::text(message)).await.unwrap();
        }
        let _ = ws.close(close).await;
        seen
    });
    (url, task)
}

/// 握手阶段直接返回 HTTP 错误的假服务。
async fn rejecting_server(status: &'static str, body: &'static str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/v1/listen", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = [0u8; 4096];
        let _ = stream.read(&mut buffer).await;
        let reply = format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(reply.as_bytes()).await;
    });
    url
}

const INTERIM: &str =
    r#"{"type":"Results","is_final":false,"channel":{"alternatives":[{"transcript":"今天天"}]}}"#;
const FINAL_1: &str =
    r#"{"type":"Results","is_final":true,"channel":{"alternatives":[{"transcript":"今天天气"}]}}"#;
const FINAL_2: &str = r#"{"type":"Results","is_final":true,"from_finalize":true,"channel":{"alternatives":[{"transcript":"怎么样"}]}}"#;
const EMPTY: &str =
    r#"{"type":"Results","is_final":true,"channel":{"alternatives":[{"transcript":""}]}}"#;
const METADATA: &str = r#"{"type":"Metadata","duration":1.0}"#;
const SPEECH_STARTED: &str = r#"{"type":"SpeechStarted","timestamp":0.1}"#;

fn asr(url: &str) -> DeepgramAsr {
    DeepgramAsr::new(url, "dg-key", "nova-2", &["马斯克".into()]).unwrap()
}

#[tokio::test]
async fn accumulates_final_segments_and_shows_interim() {
    let (url, server) = fake_server(
        vec![SPEECH_STARTED, INTERIM, FINAL_1, EMPTY],
        vec![FINAL_2, METADATA],
        None,
    )
    .await;
    let mut stream = asr(&url).start();
    stream.feed(&[1i16; 2_000]);
    while stream.next_interim().await != "今天天气" {}
    assert_eq!(stream.finish().await.unwrap(), "今天天气怎么样");
    let seen = server.await.unwrap();
    assert_eq!(seen.auth, ["Token dg-key"]);
    assert_eq!(seen.audio_bytes, 4_000, "不足一包的尾巴也要送出");
    assert!(seen.uri.contains("model=nova-2") && seen.uri.contains("language=zh-CN"));
    assert!(!seen.uri.contains("dg-key") && !seen.uri.contains("keyterm"));
}

#[tokio::test]
async fn silence_gives_empty_text_instead_of_error() {
    let (url, server) = fake_server(vec![], vec![EMPTY, METADATA], None).await;
    assert_eq!(asr(&url).transcribe(&[0; 8_000], 8_000).await.unwrap(), "");
    let sent = server.await.unwrap().audio_bytes;
    assert!(
        (31_990..=32_000).contains(&sent),
        "8 kHz 应重采样到 16 kHz，实际 {sent}"
    );
}

#[tokio::test]
async fn abnormal_close_is_an_error_and_never_returns_partial_text() {
    let frame = CloseFrame {
        code: CloseCode::Error,
        reason: "NET-0000".into(),
    };
    let (url, _server) = fake_server(vec![FINAL_1], vec![], Some(frame)).await;
    let error = asr(&url).transcribe(&[0; 1_600], 16_000).await.unwrap_err();
    assert!(error.detail.unwrap().contains("NET-0000"));
}

#[tokio::test]
async fn handshake_rejections_are_classified_without_leaking_key() {
    for (status, category) in [
        ("401 Unauthorized", DiagCategory::Auth),
        ("402 Payment Required", DiagCategory::Quota),
        ("429 Too Many Requests", DiagCategory::Quota),
        ("400 Bad Request", DiagCategory::Config),
        ("503 Service Unavailable", DiagCategory::Model),
    ] {
        let url = rejecting_server(status, r#"{"err_code":"X","err_msg":"nope"}"#).await;
        let error = asr(&url).transcribe(&[0; 160], 16_000).await.unwrap_err();
        assert_eq!(error.category, category, "{status}");
        assert!(!format!("{error:?}").contains("dg-key"));
    }
}

#[test]
fn keyterms_only_for_nova_3_and_capped() {
    let words: Vec<String> = (0..80).map(|i| format!("热词第{i:02}号")).collect();
    let asr = DeepgramAsr::new("wss://api.deepgram.com/v1/listen", "k", "nova-3", &words).unwrap();
    assert_eq!(
        asr.config.url.matches("keyterm=").count(),
        MAX_KEYTERM_CHARS / 6
    );
    assert!(DeepgramAsr::new("https://api.deepgram.com/v1/listen", "k", "nova-3", &[]).is_err());
    assert!(DeepgramAsr::new("wss://api.deepgram.com/v1/listen", " ", "nova-3", &[]).is_err());
}

#[test]
fn joins_chinese_directly_and_english_with_space() {
    assert_eq!(join("今天", "天气"), "今天天气");
    assert_eq!(join("hello", "world"), "hello world");
    assert_eq!(join("你好", ""), "你好");
}

fn aura(root: &str, model: &str, speed: f32) -> DeepgramTts {
    DeepgramTts::new(&format!("{root}/v1/speak"), "dg-key", model, speed).unwrap()
}

#[tokio::test]
async fn aura_uses_token_header_and_returns_wav_samples() {
    let wav = crate::wav::encode_wav(&[1, 2, 3], 16_000);
    let (root, server) =
        crate::test_http::fake_server("200 OK", "content-type: audio/wav\r\n", vec![wav]).await;
    let pcm = aura(&root, "aura-2-thalia-en", 9.0)
        .synthesize("Hello")
        .await
        .unwrap();
    assert_eq!(
        (pcm.samples.as_slice(), pcm.sample_rate),
        (&[1, 2, 3][..], 16_000)
    );
    let request = server.await.unwrap();
    let (head, body) = request.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with(
        "POST /v1/speak?model=aura-2-thalia-en&encoding=linear16&container=wav&sample_rate=16000&speed=1.50 "
    ));
    let auth: Vec<&str> = head
        .lines()
        .filter(|line| line.to_ascii_lowercase().starts_with("authorization:"))
        .collect();
    assert_eq!(auth.len(), 1);
    assert!(auth[0].ends_with(": Token dg-key"), "不能用 Bearer");
    assert_eq!(body, r#"{"text":"Hello"}"#);
}

#[tokio::test]
async fn aura_errors_are_classified_and_bad_audio_is_rejected() {
    for (status, category) in [
        ("401 Unauthorized", DiagCategory::Auth),
        ("402 Payment Required", DiagCategory::Quota),
        ("429 Too Many Requests", DiagCategory::Quota),
        ("400 Bad Request", DiagCategory::Config),
        ("503 Service Unavailable", DiagCategory::Model),
    ] {
        let body = br#"{"err_code":"X","err_msg":"nope"}"#.to_vec();
        let (root, _server) = crate::test_http::fake_server(status, "", vec![body]).await;
        let error = aura(&root, "aura-asteria-en", 1.0)
            .synthesize("Hello")
            .await
            .unwrap_err();
        assert_eq!(error.category, category, "{status}");
        assert!(error.detail.as_deref().unwrap_or_default().contains("nope"));
        assert!(!format!("{error:?}").contains("dg-key"));
    }
    for body in [b"{}".to_vec(), crate::wav::encode_wav(&[], 16_000)] {
        let (root, _server) = crate::test_http::fake_server("200 OK", "", vec![body]).await;
        assert!(
            aura(&root, "aura-asteria-en", 1.0)
                .synthesize("Hello")
                .await
                .is_err()
        );
    }
}

#[test]
fn aura_speed_follows_official_range_and_only_for_aura_2() {
    let url = |model, speed| aura("https://api.deepgram.com", model, speed).url;
    assert!(url("aura-2-thalia-en", 0.1).ends_with("&speed=0.70"));
    assert!(url("aura-2-thalia-en", 1.13).ends_with("&speed=1.15"));
    assert!(!url("aura-2-thalia-en", 1.0).contains("speed"));
    assert!(!url("aura-asteria-en", 1.3).contains("speed"));
    assert!(
        DeepgramTts::new(
            "wss://api.deepgram.com/v1/speak",
            "k",
            "aura-2-thalia-en",
            1.0
        )
        .is_err()
    );
}

/// 真实接口（手动跑）：`DEEPGRAM_API_KEY=… MOSS_TEST_WAV=<16k 单声道 wav> cargo test -p moss-voice-providers deepgram_live -- --ignored --nocapture`
#[tokio::test]
#[ignore = "调用真实 Deepgram 接口，需要密钥"]
async fn deepgram_live() {
    let key = std::env::var("DEEPGRAM_API_KEY").expect("需要 DEEPGRAM_API_KEY");
    let path = std::env::var("MOSS_TEST_WAV").expect("需要 MOSS_TEST_WAV");
    let pcm = crate::wav::decode_wav(&std::fs::read(path).unwrap()).unwrap();
    for model in ["nova-2", "nova-3"] {
        let asr = DeepgramAsr::new(
            "wss://api.deepgram.com/v1/listen",
            &key,
            model,
            &["小智".into()],
        )
        .unwrap();
        let mut stream = asr.start();
        for chunk in pcm.samples.chunks(960) {
            stream.feed(chunk);
            tokio::select! {
                text = stream.next_interim() => println!("  … {text}"),
                () = tokio::time::sleep(Duration::from_millis(60)) => {}
            }
        }
        let spoken = std::time::Instant::now();
        let text = stream.finish().await.unwrap();
        println!("{model} 流式：{text}（说完后 {:?}）", spoken.elapsed());
        assert!(!text.is_empty());
        let whole = asr.transcribe(&pcm.samples, pcm.sample_rate).await.unwrap();
        println!("{model} 整段：{whole}");
        assert!(!whole.is_empty());
    }
}
