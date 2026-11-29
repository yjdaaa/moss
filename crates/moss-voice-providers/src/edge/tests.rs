//! 微软 Edge 免费朗读合成单测：全部使用本机回环假 WebSocket 服务端，绝不访问真实微软接口。

use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{HeaderMap, StatusCode};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use super::*;

type ServerWs = WebSocketStream<TcpStream>;

const FIXTURE_MP3: &[u8] =
    include_bytes!("../../../moss-voice-server/tests/fixtures/sine-48k-stereo.mp3");

#[derive(Clone)]
struct CapturedHandshake {
    uri: String,
    headers: HeaderMap,
}

struct FakeEdgeServer {
    url: String,
    connections: Arc<AtomicUsize>,
    handshakes: Arc<Mutex<Vec<CapturedHandshake>>>,
}

async fn serve_edge<F, Fut>(reject: Option<StatusCode>, handler: F) -> FakeEdgeServer
where
    F: Fn(ServerWs, usize) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "ws://{}/consumer/speech/synthesize/readaloud/edge/v1",
        listener.local_addr().unwrap()
    );
    let connections = Arc::new(AtomicUsize::new(0));
    let handshakes = Arc::new(Mutex::new(Vec::new()));
    let handler = Arc::new(handler);
    let (count, seen) = (connections.clone(), handshakes.clone());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let index = count.fetch_add(1, Ordering::SeqCst);
            let (seen, handler) = (seen.clone(), handler.clone());
            tokio::spawn(async move {
                let callback =
                    |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
                        seen.lock().unwrap().push(CapturedHandshake {
                            uri: request.uri().to_string(),
                            headers: request.headers().clone(),
                        });
                        match reject {
                            Some(status) => {
                                let mut err = ErrorResponse::new(Some(
                                    "Forbidden: Sec-MS-GEC rejected".to_owned(),
                                ));
                                *err.status_mut() = status;
                                Err(err)
                            }
                            None => Ok(response),
                        }
                    };
                if let Ok(ws) = tokio_tungstenite::accept_hdr_async(stream, callback).await {
                    handler(ws, index).await;
                }
            });
        }
    });
    FakeEdgeServer {
        url,
        connections,
        handshakes,
    }
}

fn make_audio_binary_frame(request_id: &str, content_type: &str, audio_chunk: &[u8]) -> Vec<u8> {
    let header = format!(
        "X-RequestId:{request_id}\r\nContent-Type:{content_type}\r\nX-StreamId:stream-1\r\nPath:audio\r\n"
    );
    let header_bytes = header.as_bytes();
    let header_len = u16::try_from(header_bytes.len()).unwrap();
    let mut out = Vec::with_capacity(2 + header_bytes.len() + audio_chunk.len());
    out.extend_from_slice(&header_len.to_be_bytes());
    out.extend_from_slice(header_bytes);
    out.extend_from_slice(audio_chunk);
    out
}

fn assert_valid_v2_sec_ms_gec(token: &str) {
    let parts: Vec<&str> = token.split('-').collect();
    assert_eq!(parts.len(), 2, "Sec-MS-GEC v2 须为两段式：{token}");
    assert_eq!(
        parts[0].len(),
        16,
        "第一段 CS64 须为 16 位大写十六进制：{token}"
    );
    assert_eq!(
        parts[1].len(),
        64,
        "第二段哈希须为 64 位大写十六进制：{token}"
    );
    assert!(
        parts.iter().all(|seg| seg
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase())),
        "Sec-MS-GEC 须全部为大写十六进制：{token}"
    );
}

#[test]
fn n167_sec_ms_gec_v2_matches_composite_format_and_is_deterministic() {
    let fixed_a = drm::generate_sec_ms_gec_for_ticks(134_056_110_000_000_000);
    let fixed_b = drm::generate_sec_ms_gec_for_ticks(134_056_110_000_000_000);
    let next_window = drm::generate_sec_ms_gec_for_ticks(134_056_113_000_000_000);
    assert_eq!(fixed_a, fixed_b);
    assert_ne!(fixed_a, next_window, "不同 5 分钟时间窗须生成不同令牌");
    assert_valid_v2_sec_ms_gec(&fixed_a);
    assert_valid_v2_sec_ms_gec(&drm::generate_sec_ms_gec());
}

#[tokio::test]
async fn n167_fake_ws_verifies_ssml_voice_auth_params_and_decodes_mp3_and_pcm() {
    // 1. 默认 MP3 模式：校验握手参数、请求头、speech.config、SSML（音色 + 语速 + XML 转义）与多帧 MP3 解码
    let client_frames: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = client_frames.clone();
    let mp3_srv = serve_edge(None, move |mut ws, _| {
        let captured = captured.clone();
        async move {
            for _ in 0..2 {
                if let Some(Ok(WsMessage::Text(text))) = ws.next().await {
                    captured.lock().unwrap().push(text.to_string());
                }
            }
            let _ = ws
                .send(WsMessage::Text(
                    "X-RequestId:r1\r\nContent-Type:application/json; charset=utf-8\r\nPath:turn.start\r\n\r\n{}"
                        .into(),
                ))
                .await;
            let mid = FIXTURE_MP3.len() / 2;
            let _ = ws
                .send(WsMessage::Binary(
                    make_audio_binary_frame("r1", "audio/mpeg", &FIXTURE_MP3[..mid]).into(),
                ))
                .await;
            let _ = ws
                .send(WsMessage::Binary(
                    make_audio_binary_frame("r1", "audio/mpeg", &FIXTURE_MP3[mid..]).into(),
                ))
                .await;
            // 尾随空音频帧（微软真实服务常在 turn.end 前发一帧 0 字节 Path:audio）
            let _ = ws
                .send(WsMessage::Binary(
                    make_audio_binary_frame("r1", "audio/mpeg", &[]).into(),
                ))
                .await;
            let _ = ws
                .send(WsMessage::Text(
                    "X-RequestId:r1\r\nContent-Type:application/json; charset=utf-8\r\nPath:turn.end\r\n\r\n{}"
                        .into(),
                ))
                .await;
        }
    })
    .await;

    let edge_mp3 = EdgeTts::new(&mp3_srv.url, "zh-CN-YunxiNeural", 1.25).unwrap();
    assert_eq!(
        edge_mp3.model_name().as_deref(),
        Some("edge/zh-CN-YunxiNeural")
    );
    let pcm_from_mp3 = edge_mp3.synthesize("功率 < 80% & 速度").await.unwrap();
    assert!(!pcm_from_mp3.samples.is_empty());
    assert_eq!(pcm_from_mp3.sample_rate, 48_000);

    let hs = mp3_srv.handshakes.lock().unwrap()[0].clone();
    assert!(
        hs.uri
            .contains(&format!("TrustedClientToken={TRUSTED_CLIENT_TOKEN}")),
        "握手 URL 须携带 TrustedClientToken: {}",
        hs.uri
    );
    assert!(hs.uri.contains("ConnectionId="), "{}", hs.uri);
    assert!(
        hs.uri
            .contains(&format!("Sec-MS-GEC-Version={SEC_MS_GEC_VERSION}")),
        "{}",
        hs.uri
    );
    let gec_value = hs
        .uri
        .split('?')
        .nth(1)
        .unwrap()
        .split('&')
        .find_map(|kv| kv.strip_prefix("Sec-MS-GEC="))
        .expect("握手 URL 须携带 Sec-MS-GEC");
    assert_valid_v2_sec_ms_gec(gec_value);
    assert_eq!(
        hs.headers.get("Origin").and_then(|v| v.to_str().ok()),
        Some(EDGE_ORIGIN)
    );
    assert!(
        hs.headers
            .get("Cookie")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|c| c.starts_with("muid="))
    );

    let sent = client_frames.lock().unwrap().clone();
    assert_eq!(sent.len(), 2, "每句应依次发送 speech.config 与 ssml 两帧");
    assert!(sent[0].contains("Path:speech.config"), "{}", sent[0]);
    assert!(
        sent[0].contains(r#""outputFormat":"audio-24khz-48kbitrate-mono-mp3""#),
        "{}",
        sent[0]
    );
    assert!(sent[1].contains("Path:ssml"), "{}", sent[1]);
    assert!(
        sent[1].contains("<voice name='zh-CN-YunxiNeural'>"),
        "{}",
        sent[1]
    );
    assert!(sent[1].contains("rate='+25%'"), "{}", sent[1]);
    assert!(
        sent[1].contains("功率 &lt; 80% &amp; 速度"),
        "SSML 正文须正确转义特殊字符: {}",
        sent[1]
    );

    // 2. 原始 PCM 模式（raw-24khz-16bit-mono-pcm）解码验证 + 服务端返回 1007 拒收时自动回退 MP3
    let expected_samples: Vec<i16> = vec![0, 1200, -1200, 4800, -4800, 320];
    let raw_pcm_bytes: Vec<u8> = expected_samples
        .iter()
        .flat_map(|s| s.to_le_bytes())
        .collect();
    let raw_copy = raw_pcm_bytes.clone();
    let pcm_srv = serve_edge(None, move |mut ws, _| {
        let raw_copy = raw_copy.clone();
        async move {
            let Some(Ok(WsMessage::Text(cfg))) = ws.next().await else {
                return;
            };
            assert!(cfg.contains("raw-24khz-16bit-mono-pcm"), "{cfg}");
            let _ = ws.next().await;
            let _ = ws
                .send(WsMessage::Binary(
                    make_audio_binary_frame("r2", "audio/pcm", &raw_copy).into(),
                ))
                .await;
            let _ = ws
                .send(WsMessage::Text(
                    "X-RequestId:r2\r\nPath:turn.end\r\n\r\n{}".into(),
                ))
                .await;
        }
    })
    .await;

    let edge_pcm = EdgeTts::new(&pcm_srv.url, "zh-CN-XiaoxiaoNeural", 1.0)
        .unwrap()
        .with_output_format(EdgeOutputFormat::Raw24k16BitMonoPcm);
    let decoded_pcm = edge_pcm.synthesize("你好").await.unwrap();
    assert_eq!(decoded_pcm.sample_rate, 24_000);
    assert_eq!(decoded_pcm.samples, expected_samples);

    // 模拟微软线上真实行为：首连请求 raw PCM 被 1007 拒收，自动重连改请求 MP3 并成功解码
    let fallback_srv = serve_edge(None, move |mut ws, conn_idx| async move {
        let Some(Ok(WsMessage::Text(cfg))) = ws.next().await else {
            return;
        };
        let _ = ws.next().await;
        if conn_idx == 0 {
            assert!(cfg.contains("raw-24khz-16bit-mono-pcm"), "{cfg}");
            let _ = ws
                .send(WsMessage::Close(Some(CloseFrame {
                    code: CloseCode::Invalid,
                    reason: "Unsupported output format".into(),
                })))
                .await;
        } else {
            assert!(cfg.contains("audio-24khz-48kbitrate-mono-mp3"), "{cfg}");
            let _ = ws
                .send(WsMessage::Binary(
                    make_audio_binary_frame("r3", "audio/mpeg", FIXTURE_MP3).into(),
                ))
                .await;
            let _ = ws
                .send(WsMessage::Text(
                    "X-RequestId:r3\r\nPath:turn.end\r\n\r\n{}".into(),
                ))
                .await;
        }
    })
    .await;
    let auto_fallback = EdgeTts::new(&fallback_srv.url, "zh-CN-XiaoxiaoNeural", 1.0)
        .unwrap()
        .with_output_format(EdgeOutputFormat::Raw24k16BitMonoPcm);
    let recovered = auto_fallback.synthesize("测试回退").await.unwrap();
    assert!(!recovered.samples.is_empty());
    assert_eq!(fallback_srv.connections.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn n167_fake_ws_returns_clear_errors_when_rejected_closed_or_empty() {
    // 1. 握手阶段 HTTP 403 拒绝（例如微软调整了 Sec-MS-GEC 校验规则）
    let reject_srv = serve_edge(Some(StatusCode::FORBIDDEN), |_, _| async {}).await;
    let tts_403 = EdgeTts::new(&reject_srv.url, "zh-CN-XiaoxiaoNeural", 1.0).unwrap();
    let err_403 = tts_403.synthesize("你好").await.unwrap_err();
    assert_eq!(err_403.category, DiagCategory::Auth);
    assert!(err_403.message.contains("HTTP 403"), "{}", err_403.message);
    assert!(
        err_403.message.contains("非官方接口"),
        "{}",
        err_403.message
    );
    assert!(!err_403.to_string().contains("127.0.0.1"));

    // 2. WebSocket 建连后被服务端异常关闭（如 1008 策略拒绝）
    let close_srv = serve_edge(None, |mut ws, _| async move {
        let _ = ws.next().await;
        let _ = ws.next().await;
        let _ = ws
            .send(WsMessage::Close(Some(CloseFrame {
                code: CloseCode::Policy,
                reason: "Policy violation".into(),
            })))
            .await;
    })
    .await;
    let tts_close = EdgeTts::new(&close_srv.url, "zh-CN-XiaoxiaoNeural", 1.0).unwrap();
    let err_close = tts_close.synthesize("你好").await.unwrap_err();
    assert_eq!(err_close.category, DiagCategory::Model);
    assert!(err_close.message.contains("1008"), "{}", err_close.message);

    // 3. 收到 turn.end 但没有任何音频字节
    let empty_srv = serve_edge(None, |mut ws, _| async move {
        let _ = ws.next().await;
        let _ = ws.next().await;
        let _ = ws
            .send(WsMessage::Text(
                "X-RequestId:r0\r\nPath:turn.end\r\n\r\n{}".into(),
            ))
            .await;
    })
    .await;
    let tts_empty = EdgeTts::new(&empty_srv.url, "zh-CN-XiaoxiaoNeural", 1.0).unwrap();
    let err_empty = tts_empty.synthesize("你好").await.unwrap_err();
    assert_eq!(err_empty.category, DiagCategory::Model);
    assert!(
        err_empty.message.contains("未返回任何音频"),
        "{}",
        err_empty.message
    );
}
