use super::*;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

/// 服务端收到的内容：地址、鉴权头、每帧音频字节数。
struct Seen {
    uri: String,
    auth: Vec<String>,
    frames: Vec<usize>,
}

/// 假服务：先发 `early`，收到 `Terminate` 后发 `late`，最后按 `close` 关闭。
async fn fake_server(
    early: Vec<&'static str>,
    late: Vec<&'static str>,
    close: Option<CloseFrame>,
) -> (String, tokio::task::JoinHandle<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/v3/ws", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut seen = Seen {
            uri: String::new(),
            auth: Vec::new(),
            frames: Vec::new(),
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
        if close.is_none() {
            while let Some(Ok(message)) = ws.next().await {
                match message {
                    WsMessage::Binary(data) => seen.frames.push(data.len()),
                    WsMessage::Text(text) => {
                        assert_eq!(text.as_str(), r#"{"type":"Terminate"}"#);
                        break;
                    }
                    _ => {}
                }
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

const BEGIN: &str = r#"{"type":"Begin","id":"s1","expires_at":1}"#;
const SPEECH: &str = r#"{"type":"SpeechStarted","timestamp":10}"#;
const PARTIAL: &str = r#"{"type":"Turn","turn_order":0,"end_of_turn":false,"transcript":"今天天"}"#;
const FINAL_0: &str =
    r#"{"type":"Turn","turn_order":0,"end_of_turn":true,"transcript":"今天天气怎么样？"}"#;
const FINAL_1: &str =
    r#"{"type":"Turn","turn_order":1,"end_of_turn":true,"transcript":"明天呢？"}"#;
const TERMINATION: &str = r#"{"type":"Termination","audio_duration_seconds":1}"#;

fn asr(url: &str) -> AssemblyAiAsr {
    AssemblyAiAsr::new(url, " aai-key ", "assemblyai-stt-3-7-realtime-agent", &[]).unwrap()
}

#[tokio::test]
async fn recognizes_chinese_turns_with_bare_authorization_header() {
    let (url, server) = fake_server(
        vec![BEGIN, SPEECH, PARTIAL],
        vec![FINAL_0, FINAL_1, TERMINATION],
        None,
    )
    .await;
    let mut stream = asr(&url).start();
    stream.feed(&[1i16; 1_700]);
    while stream.next_interim().await != "今天天" {}
    assert_eq!(stream.finish().await.unwrap(), "今天天气怎么样？明天呢？");
    let seen = server.await.unwrap();
    assert_eq!(seen.auth, ["aai-key"], "不能带 Bearer / Token 前缀");
    assert_eq!(seen.frames, [3_200, 640], "尾巴不足 20 ms 时补齐再送");
    for part in [
        "speech_model=assemblyai-stt-3-7-realtime-agent",
        "language_codes=%5B%22zh%22%5D",
        "sample_rate=16000",
        "encoding=pcm_s16le",
        "mode=manual",
    ] {
        assert!(seen.uri.contains(part), "{part}: {}", seen.uri);
    }
    assert!(!seen.uri.contains("aai-key") && !seen.uri.contains("keyterms_prompt"));
}

#[tokio::test]
async fn silence_gives_empty_text_instead_of_error() {
    let (url, server) = fake_server(vec![BEGIN], vec![TERMINATION], None).await;
    assert_eq!(asr(&url).transcribe(&[0; 8_000], 8_000).await.unwrap(), "");
    let sent: usize = server.await.unwrap().frames.iter().sum();
    assert!(
        (31_990..=32_640).contains(&sent),
        "8 kHz 应重采样到 16 kHz，实际 {sent}"
    );
}

#[tokio::test]
async fn server_errors_are_classified_with_original_words() {
    for (reason, category) in [
        (
            "Unauthorized Connection: Invalid API key",
            DiagCategory::Auth,
        ),
        ("Insufficient funds", DiagCategory::Quota),
        ("Too many concurrent sessions", DiagCategory::Quota),
        ("Invalid speech model", DiagCategory::Model),
    ] {
        // 有的错误先发 Error 帧，有的只在关闭帧里带原因
        let frame = Box::leak(
            serde_json::json!({"type": "Error", "error_code": 1008, "error": reason})
                .to_string()
                .into_boxed_str(),
        );
        let close = CloseFrame {
            code: CloseCode::Policy,
            reason: reason.into(),
        };
        for early in [vec![&*frame], vec![]] {
            let (url, _server) = fake_server(early, vec![], Some(close.clone())).await;
            let error = asr(&url).transcribe(&[0; 1_600], 16_000).await.unwrap_err();
            assert_eq!(error.category, category, "{reason}");
            assert!(error.detail.as_deref().unwrap_or_default().contains(reason));
            assert!(!format!("{error:?}").contains("aai-key"));
        }
    }
}

#[tokio::test]
async fn closing_midway_never_returns_partial_text() {
    let (url, _server) = fake_server(vec![BEGIN, FINAL_0], vec![], None).await;
    assert!(asr(&url).transcribe(&[0; 1_600], 16_000).await.is_err());
}

#[test]
fn hotwords_are_capped_and_manual_mode_only_for_agent_model() {
    let words: Vec<String> = (0..150)
        .map(|i| format!("热词{i}"))
        .chain(["长".repeat(51), " ".into()])
        .collect();
    let asr = AssemblyAiAsr::new(
        "wss://streaming.assemblyai.com/v3/ws",
        "k",
        "universal-3-6-pro",
        &words,
    )
    .unwrap();
    let url = reqwest::Url::parse(&asr.config.url).unwrap();
    let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
    let terms: Vec<String> = serde_json::from_str(&query["keyterms_prompt"]).unwrap();
    assert_eq!(terms.len(), MAX_KEYTERMS);
    assert!(!query.contains_key("mode"));
    for (url, key) in [
        ("https://streaming.assemblyai.com/v3/ws", "k"),
        ("wss://streaming.assemblyai.com/v3/ws", " "),
    ] {
        assert!(AssemblyAiAsr::new(url, key, "universal-3-6-pro", &[]).is_err());
    }
}
