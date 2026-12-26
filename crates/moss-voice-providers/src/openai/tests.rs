//! 用本机假 HTTP 服务测试请求格式、流式解析与错误处理（不访问外网，不需要真实密钥）。

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};

use super::*;

const KEY: &str = "sk-test-secret-123";

struct Recorded {
    head: String,
    body: Vec<u8>,
}

/// 接受一个连接，记录请求，按片段（片段之间停 20 ms）写回响应后关闭。
async fn serve_once(parts: Vec<Vec<u8>>) -> (String, oneshot::Receiver<Recorded>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = oneshot::channel();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut chunk).await.unwrap();
            buffer.extend_from_slice(&chunk[..n]);
            if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
        };
        let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let length = head
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|v| v.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        while buffer.len() < header_end + length {
            let n = stream.read(&mut chunk).await.unwrap();
            buffer.extend_from_slice(&chunk[..n]);
        }
        let _ = tx.send(Recorded {
            head,
            body: buffer[header_end..header_end + length].to_vec(),
        });
        for part in parts {
            stream.write_all(&part).await.unwrap();
            stream.flush().await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    (url, rx)
}

fn response(status: &str, content_type: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", body.len())
        .into_bytes();
    out.extend_from_slice(body);
    out
}

fn sse_head() -> Vec<u8> {
    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n".to_vec()
}

#[test]
fn urls_are_normalized() {
    assert_eq!(
        llm_base_url(" https://h/v1/chat/completions/ "),
        "https://h/v1"
    );
    assert_eq!(
        llm_base_url("https://maas.qianwenaiapi.com/compatible-mo\n  de/v1/"),
        "https://maas.qianwenaiapi.com/compatible-mode/v1"
    );
    assert_eq!(
        llm_base_url("https://maas.qianwenaiapi.com/"),
        "https://maas.qianwenaiapi.com/compatible-mode/v1"
    );
    assert_eq!(
        llm_base_url("https://token-plan.maas.qianwenaiapi.com"),
        "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"
    );
    assert_eq!(
        asr_full_url("https://h/v1/"),
        "https://h/v1/audio/transcriptions"
    );
    assert_eq!(
        tts_full_url("https://h/v1/audio/speech"),
        "https://h/v1/audio/speech"
    );
    for host_url in [
        "https://maas.qianwenaiapi.com/compatible-mode/v1",
        "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
        "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
        "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1",
    ] {
        let params = thinking_off_params(host_url, "qwen3.8-flash").expect(host_url);
        assert_eq!(params.get("enable_thinking"), Some(&json!(false)));
    }
}

#[test]
fn sse_decoder_handles_split_lines_and_utf8() {
    let mut decoder = SseDecoder::default();
    let text = "data: {\"a\":\"你好\"}\r\n\r\ndata: [DONE]\n\n";
    let bytes = text.as_bytes();
    let mut events = Vec::new();
    // 逐字节送入，覆盖半个汉字、\r\n 被拆开的情况
    for byte in bytes {
        events.extend(decoder.push(std::slice::from_ref(byte)));
    }
    assert_eq!(events, vec!["{\"a\":\"你好\"}", "[DONE]"]);
    assert!(decoder.finish().is_none());
    let mut decoder = SseDecoder::default();
    assert!(
        decoder
            .push(b": comment\nevent: x\ndata: 1\ndata: 2")
            .is_empty()
    );
    assert_eq!(decoder.finish().as_deref(), Some("1\n2"));
}

#[test]
fn accumulator_merges_tool_call_fragments() {
    let mut accumulator = StreamAccumulator::default();
    let chunks = [
        json!({"choices":[{"delta":{"role":"assistant","content":"好的"}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_a","type":"function","function":{"name":"get_","arguments":""}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"time","arguments":"{\"tz\":"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":1,"function":{"name":"status"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"cn\"}"}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ];
    let mut text = Vec::new();
    for chunk in &chunks {
        text.extend(accumulator.apply(chunk).unwrap());
    }
    assert_eq!(text, vec!["好的"]);
    let reply = accumulator.finish();
    assert_eq!(reply.text, "好的");
    assert_eq!(
        reply.tool_calls,
        vec![
            ToolCall::new("call_a", "get_time", r#"{"tz":"cn"}"#),
            ToolCall::new("call_1", "status", "{}")
        ]
    );
    let mut accumulator = StreamAccumulator::default();
    let error = accumulator
        .apply(&json!({"error":{"message":"model overloaded"}}))
        .unwrap_err();
    assert!(error.message.contains("model overloaded"));
}

#[tokio::test]
async fn llm_streams_deltas_and_tool_calls() {
    let mut parts = vec![sse_head()];
    let stream = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"你好，\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"我是 MOSS。\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"get_time\",\"arguments\":\"{}\"}}]}}]}\n\n",
        "data: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"DONE 之后的内容被忽略\"}}]}\n\n",
    );
    // 在汉字中间切开
    let bytes = stream.as_bytes();
    parts.push(bytes[..40].to_vec());
    parts.push(bytes[40..].to_vec());
    let (url, recorded) = serve_once(parts).await;
    let llm = OpenAiLlm::new(&format!("{url}/v1/chat/completions"), KEY, "test-model").unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let tools = vec![ToolSpec {
        name: "get_time".into(),
        description: "时间".into(),
        parameters: json!({"type":"object"}),
    }];
    let reply = llm
        .chat(
            &[ChatMessage::system("s"), ChatMessage::user("你好")],
            &tools,
            tx,
        )
        .await
        .unwrap();
    assert_eq!(reply.text, "你好，我是 MOSS。");
    assert_eq!(
        reply.tool_calls,
        vec![ToolCall::new("c1", "get_time", "{}")]
    );
    let mut deltas = Vec::new();
    while let Ok(delta) = rx.try_recv() {
        deltas.push(delta);
    }
    assert_eq!(deltas, vec!["你好，", "我是 MOSS。"]);
    let request = recorded.await.unwrap();
    assert!(
        request.head.starts_with("POST /v1/chat/completions "),
        "{}",
        request.head
    );
    assert!(
        request
            .head
            .to_ascii_lowercase()
            .contains(&format!("authorization: bearer {KEY}").to_ascii_lowercase())
    );
    assert!(
        request
            .head
            .to_ascii_lowercase()
            .contains("user-agent: moss/"),
        "{}",
        request.head
    );
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["stream"], true);
    assert_eq!(body["messages"][1]["content"], "你好");
    assert_eq!(body["tools"][0]["function"]["name"], "get_time");
    assert_eq!(body["tool_choice"], "auto");
}

#[tokio::test]
async fn llm_accepts_non_streaming_json_and_omits_empty_tools() {
    let full =
        json!({"choices":[{"message":{"role":"assistant","content":"直接回答"}}]}).to_string();
    let (url, recorded) = serve_once(vec![response(
        "200 OK",
        "application/json",
        full.as_bytes(),
    )])
    .await;
    let llm = OpenAiLlm::new(&format!("{url}/v1"), "", "m").unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let reply = llm.chat(&[ChatMessage::user("hi")], &[], tx).await.unwrap();
    assert_eq!(reply.text, "直接回答");
    assert_eq!(rx.try_recv().unwrap(), "直接回答");
    let request = recorded.await.unwrap();
    assert!(
        !request.head.to_ascii_lowercase().contains("authorization"),
        "没有密钥时不发 Authorization"
    );
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert!(body.get("tools").is_none() && body.get("tool_choice").is_none());

    // 兼容 Cline 等网关在非流式下返回的 `{ success: true, data: { choices: [...] } }` 包裹结构
    let wrapped = json!({
        "success": true,
        "data": {
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": "套壳回答",
                    "tool_calls": [{"id": "c9", "type": "function", "function": {"name": "get_time", "arguments": "{}"}}]
                }
            }]
        }
    })
    .to_string();
    let (url, _) = serve_once(vec![response(
        "200 OK",
        "application/json",
        wrapped.as_bytes(),
    )])
    .await;
    let llm = OpenAiLlm::new(
        &format!("{url}/api/v1"),
        KEY,
        "cline-pass/deepseek-v4.1-flash",
    )
    .unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let reply = llm.chat(&[ChatMessage::user("hi")], &[], tx).await.unwrap();
    assert_eq!(reply.text, "套壳回答");
    assert_eq!(
        reply.tool_calls,
        vec![ToolCall::new("c9", "get_time", "{}")]
    );
}

#[tokio::test]
async fn errors_never_contain_key_or_url() {
    let body =
        json!({"error":{"message":"Incorrect API key provided: sk-test-secret-123"}}).to_string();
    let (url, _) = serve_once(vec![response(
        "401 Unauthorized",
        "application/json",
        body.as_bytes(),
    )])
    .await;
    let llm = OpenAiLlm::new(&url, KEY, "m").unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let error = llm
        .chat(&[ChatMessage::user("hi")], &[], tx)
        .await
        .unwrap_err();
    assert!(
        error.message.contains("HTTP 401") && error.message.contains("密钥"),
        "{error}"
    );
    assert_eq!(error.category, crate::DiagCategory::Auth);
    assert!(
        error
            .hint
            .as_deref()
            .is_some_and(|hint| hint.contains("密钥")),
        "{error:?}"
    );
    let full = format!("{error} {:?}", error.hint);
    assert!(
        !full.contains(KEY) && !full.contains("127.0.0.1") && !full.contains("sk-test-secret-123"),
        "{full}"
    );

    // 连不上：端口已关闭
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = closed.local_addr().unwrap();
    drop(closed);
    let tts = OpenAiTts::new(&format!("http://{address}/v1"), KEY, "m", "v", 1.0).unwrap();
    let error = tts.synthesize("你好").await.unwrap_err();
    assert!(error.message.contains("无法连接"), "{error}");
    assert_eq!(error.category, crate::DiagCategory::Network);
    assert!(
        !error.to_string().contains(&address.to_string()) && !error.to_string().contains(KEY),
        "{error}"
    );

    // 流中返回错误对象
    let parts = vec![
        sse_head(),
        b"data: {\"error\":{\"message\":\"rate limited\"}}\n\n".to_vec(),
    ];
    let (url, _) = serve_once(parts).await;
    let llm = OpenAiLlm::new(&url, KEY, "m").unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    assert!(
        llm.chat(&[ChatMessage::user("hi")], &[], tx)
            .await
            .unwrap_err()
            .to_string()
            .contains("rate limited")
    );
}

#[tokio::test]
async fn asr_uploads_wav_multipart() {
    let (url, recorded) = serve_once(vec![response(
        "200 OK",
        "application/json",
        r#"{"text":" 打开 "}"#.as_bytes(),
    )])
    .await;
    let asr = OpenAiAsr::new(&format!("{url}/v1"), KEY, "whisper-1", Some("zh"))
        .unwrap()
        .with_hotwords(&["椴木".into(), "亚克力".into()]);
    let pcm = vec![100i16; 1600];
    assert_eq!(asr.transcribe(&pcm, 16_000).await.unwrap(), "打开");
    let request = recorded.await.unwrap();
    assert!(request.head.starts_with("POST /v1/audio/transcriptions "));
    assert!(
        request
            .head
            .contains("multipart/form-data; boundary=moss-voice-7d1a5c0e9b")
    );
    let body = String::from_utf8_lossy(&request.body);
    assert!(body.contains("name=\"file\"; filename=\"speech.wav\""));
    assert!(body.contains("RIFF") && body.contains("WAVEfmt "));
    assert!(body.contains("name=\"model\"\r\n\r\nwhisper-1"));
    assert!(body.contains("name=\"language\"\r\n\r\nzh"));
    assert!(body.contains("name=\"prompt\"\r\n\r\n椴木、亚克力"));
    assert!(body.trim_end().ends_with("--moss-voice-7d1a5c0e9b--"));
    // WAV 内容完整：16 位 1600 个样本
    let wav_start = request.body.windows(4).position(|w| w == b"RIFF").unwrap();
    let pcm_back = crate::wav::decode_wav(&request.body[wav_start..wav_start + 44 + 3200]).unwrap();
    assert_eq!(pcm_back.samples, pcm);

    let (url, _) = serve_once(vec![response(
        "200 OK",
        "text/plain",
        "纯文本结果\n".as_bytes(),
    )])
    .await;
    let asr = OpenAiAsr::new(&url, "", "m", None).unwrap();
    assert_eq!(asr.transcribe(&pcm, 16_000).await.unwrap(), "纯文本结果");
}

#[tokio::test]
async fn asr_rejects_http_200_html_and_keeps_json_text() {
    let html = b"<!DOCTYPE html><html><body>bad gateway sk-test-secret-123</body></html>";
    let (url, _) = serve_once(vec![response("200 OK", "text/html; charset=utf-8", html)]).await;
    let asr = OpenAiAsr::new(&url, KEY, "whisper-1", None).unwrap();
    let err = asr.transcribe(&[1, 2, 3], 16_000).await.unwrap_err();
    assert!(err.message.contains("网页"), "{err}");
    assert!(
        !err.message.contains(KEY) && !err.to_string().contains("<html"),
        "{err}"
    );

    let (url, _) = serve_once(vec![response(
        "200 OK",
        "text/plain",
        b"<html lang=\"zh\">not a transcript",
    )])
    .await;
    let asr = OpenAiAsr::new(&url, KEY, "m", None).unwrap();
    let err = asr.transcribe(&[1], 16_000).await.unwrap_err();
    assert!(err.message.contains("网页"), "{err}");

    let (url, _) = serve_once(vec![response(
        "200 OK",
        "application/json",
        r#"{"text":"你好"}"#.as_bytes(),
    )])
    .await;
    let asr = OpenAiAsr::new(&url, KEY, "whisper-1", None).unwrap();
    assert_eq!(asr.transcribe(&[1, 2, 3], 16_000).await.unwrap(), "你好");

    let (url, _) = serve_once(vec![response(
        "200 OK",
        "application/json",
        br#"{"text":""}"#,
    )])
    .await;
    let asr = OpenAiAsr::new(&url, KEY, "m", None).unwrap();
    assert_eq!(asr.transcribe(&[1], 16_000).await.unwrap(), "");

    let (url, _) = serve_once(vec![response(
        "200 OK",
        "text/html; charset=utf-8",
        r#"{"text":"你好"}"#.as_bytes(),
    )])
    .await;
    let asr = OpenAiAsr::new(&url, KEY, "whisper-1", None).unwrap();
    assert_eq!(asr.transcribe(&[1, 2, 3], 16_000).await.unwrap(), "你好");
}

#[tokio::test]
async fn asr_slot_probe_does_not_retry_a_hung_request() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_task = Arc::clone(&hits);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            hits_task.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
    let asr =
        OpenAiAsr::for_slot_probe(&url, KEY, "whisper-1", Duration::from_millis(300)).unwrap();
    let err = asr.transcribe(&[1, 2], 16_000).await.unwrap_err();
    assert!(
        err.message.contains("超时") || err.message.contains("无法连接"),
        "{err}"
    );
    assert!(!err.message.contains(KEY), "{err}");
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn tts_requests_wav_and_decodes_it() {
    let wav = crate::wav::encode_wav(&[1, 2, 3, 4], 22_050);
    let (url, recorded) = serve_once(vec![response("200 OK", "audio/wav", &wav)]).await;
    let tts = OpenAiTts::new(&format!("{url}/v1"), KEY, "tts-1", "alloy", 1.2).unwrap();
    let pcm = tts.synthesize("你好").await.unwrap();
    assert_eq!(
        pcm,
        Pcm {
            samples: vec![1, 2, 3, 4],
            sample_rate: 22_050
        }
    );
    let request = recorded.await.unwrap();
    assert!(request.head.starts_with("POST /v1/audio/speech "));
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["input"], "你好");
    assert_eq!(body["voice"], "alloy");
    assert_eq!(body["response_format"], "wav");
    assert!((body["speed"].as_f64().unwrap() - 1.2).abs() < 1e-6);

    let (url, _) = serve_once(vec![response("200 OK", "audio/mpeg", b"ID3\x04\x00mp3")]).await;
    let tts = OpenAiTts::new(&url, KEY, "m", "v", 1.0).unwrap();
    assert!(
        tts.synthesize("你好")
            .await
            .unwrap_err()
            .to_string()
            .contains("不是 WAV")
    );
}

/// n68：网络错误按底层原因分开说（假输入，不联网）。
#[test]
fn transport_errors_are_split_into_distinguishable_plain_causes() {
    use super::classify_transport_error as classify;
    use crate::DiagCategory::Network;
    let cases = [
        (
            classify("大模型", true, false, "operation timed out"),
            "请求超时",
        ),
        (
            classify("大模型", true, true, "operation timed out"),
            "建连超时",
        ),
        (
            classify(
                "大模型",
                false,
                true,
                "dns error: failed to lookup address information: nodename nor servname provided, or not known",
            ),
            "找不到服务器",
        ),
        (
            classify(
                "大模型",
                false,
                true,
                "tcp connect error: Connection refused (os error 61)",
            ),
            "拒绝了连接",
        ),
        (
            classify(
                "大模型",
                false,
                true,
                "invalid peer certificate: UnknownIssuer",
            ),
            "TLS",
        ),
        (
            classify(
                "大模型",
                false,
                true,
                "tcp connect error: Network is unreachable (os error 51)",
            ),
            "网络不通",
        ),
        (
            classify("大模型", false, false, "connection reset by peer"),
            "中途断开",
        ),
        (
            classify("大模型", false, true, "something else"),
            "无法连接到该地址",
        ),
        (classify("大模型", false, false, "weird"), "网络传输出错"),
    ];
    let mut messages = std::collections::BTreeSet::new();
    for (error, expected) in &cases {
        assert_eq!(error.category, Network);
        assert!(
            error.message.starts_with("大模型") && error.message.contains(expected),
            "{error:?}"
        );
        assert!(error.hint.is_some(), "每种原因都给出下一步：{error:?}");
        assert!(error.detail.is_some(), "保留底层原因：{error:?}");
        messages.insert(error.message.clone());
    }
    assert_eq!(messages.len(), cases.len(), "每种原因的说法互不相同");
    let connect_timeout = classify("大模型", true, true, "operation timed out");
    assert!(
        connect_timeout.message.contains("建连超时")
            && connect_timeout.message.contains("无法连接"),
        "{connect_timeout:?}"
    );
    assert!(connect_timeout.is_connect_failed(), "{connect_timeout:?}");
    assert_ne!(connect_timeout.message, "大模型无法连接到该地址");
    let pure_timeout = classify("大模型", true, false, "operation timed out");
    assert!(
        pure_timeout.message.contains("请求超时") && !pure_timeout.is_connect_failed(),
        "{pure_timeout:?}"
    );
    let leak = classify(
        "识别",
        false,
        true,
        "tcp connect error 192.168.3.7:9000: Connection refused",
    );
    assert!(!leak.detail.unwrap().contains("192.168.3.7"));
}

#[test]
fn http_status_maps_to_category_and_keeps_upstream_text_as_detail() {
    use super::classify_http_status as classify;
    use crate::DiagCategory::*;
    for (status, category, needle) in [
        (401, Auth, "密钥"),
        (403, Auth, "权限"),
        (402, Quota, "余额"),
        (429, Quota, "频繁"),
        (404, Config, "模型名"),
        (400, Config, "参数"),
        (302, Config, "跳转"),
        (503, Model, "服务方服务器出错"),
    ] {
        let error = classify("合成", status, None);
        assert_eq!(error.category, category, "{status}");
        assert!(
            error.message.contains(&format!("HTTP {status}")) && error.message.contains(needle),
            "{error:?}"
        );
        assert!(error.hint.is_some());
    }
    let error = classify("大模型", 503, Some("model overloaded".into()));
    assert_eq!(
        error.detail.as_deref(),
        Some("服务方原话：model overloaded")
    );
    assert!(
        error.to_string().contains("model overloaded"),
        "Display 不丢服务方原话"
    );
}

/// 快速回答（n73）：只对认识的服务商给关闭思考参数，各家写法不同；不认识的地址不加任何参数。
#[test]
fn thinking_off_params_follow_each_provider() {
    let param = |url: &str, model: &str| thinking_off_params(url, model).map(Value::Object);
    assert_eq!(
        param(
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "qwen3-max"
        ),
        Some(json!({"enable_thinking": false}))
    );
    assert_eq!(
        param("https://api.siliconflow.cn/v1", "Qwen/Qwen3-8B"),
        Some(json!({"enable_thinking": false}))
    );
    assert_eq!(
        param(
            "https://ark.cn-beijing.volces.com/api/v3",
            "doubao-seed-1-6"
        ),
        Some(json!({"thinking": {"type": "disabled"}}))
    );
    assert_eq!(
        param("https://open.bigmodel.cn/api/paas/v4", "glm-4.6"),
        Some(json!({"thinking": {"type": "disabled"}}))
    );
    assert_eq!(
        param("https://openrouter.ai/api/v1", "qwen/qwen3-32b"),
        Some(json!({"reasoning": {"enabled": false}}))
    );
    assert_eq!(
        param("https://api.openai.com/v1", "gpt-5-mini"),
        Some(json!({"reasoning_effort": "minimal"}))
    );
    // GPT-4o 不认 reasoning_effort；DeepSeek、本机 Ollama、冒充域名都不加
    assert_eq!(param("https://api.openai.com/v1", "gpt-4o"), None);
    assert_eq!(param("https://api.deepseek.com/v1", "deepseek-chat"), None);
    assert_eq!(param("http://127.0.0.1:11434/v1", "qwen3"), None);
    assert_eq!(
        param("https://dashscope.aliyuncs.com.evil.test/v1", "qwen3"),
        None
    );
}

#[tokio::test]
async fn fast_reply_adds_thinking_param_and_drops_it_when_the_service_rejects_it() {
    let base = |url: &str| format!("{url}/v1");
    let model = format!("fast-reply-{}", std::process::id());
    let off = json!({"enable_thinking": false})
        .as_object()
        .cloned()
        .unwrap();
    let sse = |text: &str| {
        let mut parts = vec![sse_head()];
        parts.push(
            format!(
                "data: {}\n\n",
                json!({"choices":[{"delta":{"content": text}}]})
            )
            .into_bytes(),
        );
        parts.push(b"data: [DONE]\n\n".to_vec());
        parts
    };

    // 服务认参数：请求里带上，正常回答
    let (url, recorded) = serve_once(sse("好的")).await;
    let llm = OpenAiLlm::new(&base(&url), KEY, &model)
        .unwrap()
        .with_thinking_off(off.clone());
    let (tx, _rx) = mpsc::unbounded_channel();
    assert_eq!(
        llm.chat(&[ChatMessage::user("hi")], &[], tx)
            .await
            .unwrap()
            .text,
        "好的"
    );
    let body: Value = serde_json::from_slice(&recorded.await.unwrap().body).unwrap();
    assert_eq!(body["enable_thinking"], false);

    // 服务不认（400）：去掉参数重试一次成功，并记住这个地址 + 模型不再携带
    let rejecting = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", rejecting.local_addr().unwrap());
    let (bodies_tx, mut bodies) = mpsc::unbounded_channel::<Value>();
    tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut stream, _) = rejecting.accept().await.unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 8192];
            let header_end = loop {
                let n = stream.read(&mut chunk).await.unwrap();
                buffer.extend_from_slice(&chunk[..n]);
                if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                    break at + 4;
                }
            };
            let head = String::from_utf8_lossy(&buffer[..header_end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|l| {
                    l.strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while buffer.len() < header_end + length {
                let n = stream.read(&mut chunk).await.unwrap();
                buffer.extend_from_slice(&chunk[..n]);
            }
            let _ = bodies_tx
                .send(serde_json::from_slice(&buffer[header_end..header_end + length]).unwrap());
            let reply = if attempt == 0 {
                response(
                    "400 Bad Request",
                    "application/json",
                    br#"{"error":{"message":"unknown parameter enable_thinking"}}"#,
                )
            } else {
                let mut out = sse_head();
                out.extend_from_slice(
                    format!(
                        "data: {}\n\ndata: [DONE]\n\n",
                        json!({"choices":[{"delta":{"content":"重试成功"}}]})
                    )
                    .as_bytes(),
                );
                out
            };
            stream.write_all(&reply).await.unwrap();
            stream.flush().await.unwrap();
        }
    });
    let llm = OpenAiLlm::new(&base(&url), KEY, &model)
        .unwrap()
        .with_thinking_off(off.clone());
    let (tx, _rx) = mpsc::unbounded_channel();
    let reply = llm.chat(&[ChatMessage::user("hi")], &[], tx).await.unwrap();
    assert_eq!(reply.text, "重试成功");
    assert_eq!(
        bodies.recv().await.unwrap()["enable_thinking"],
        false,
        "第一次带参数"
    );
    assert!(
        bodies
            .recv()
            .await
            .unwrap()
            .get("enable_thinking")
            .is_none(),
        "重试去掉参数"
    );
    let again = OpenAiLlm::new(&base(&url), KEY, &model)
        .unwrap()
        .with_thinking_off(off);
    assert!(
        again
            .request_body(&[ChatMessage::user("hi")], &[])
            .get("enable_thinking")
            .is_none(),
        "已证实不支持后，同一地址与模型不再携带"
    );
}

#[tokio::test]
async fn llm_first_token_timeout_only_bounds_first_output_not_subsequent_stream_intervals() {
    use super::{LLM_FIRST_TOKEN_TIMEOUT, llm_first_token_timeout_error};
    assert_eq!(LLM_FIRST_TOKEN_TIMEOUT, Duration::from_secs(8));
    let eight_sec_err = llm_first_token_timeout_error(LLM_FIRST_TOKEN_TIMEOUT);
    assert_eq!(eight_sec_err.message, "大模型 8 秒没回应");
    assert!(eight_sec_err.first_token_timeout);
    assert_eq!(eight_sec_err.category, crate::DiagCategory::Network);

    // 1) 发完 SSE 响应头与空 role 声明但无任何实际输出即卡住 -> 命中首个输出超时
    let listener1 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr1 = listener1.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener1.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf).await;
        stream.write_all(&sse_head()).await.unwrap();
        stream
            .write_all(
                "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n"
                    .as_bytes(),
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
    });
    let llm1 = OpenAiLlm::new(&format!("http://{addr1}/v1"), KEY, "slow-model").unwrap();
    let (tx1, _rx1) = mpsc::unbounded_channel();
    let err = llm1
        .chat_dialog(
            &[ChatMessage::user("你好")],
            &[],
            tx1,
            Duration::from_millis(120),
        )
        .await
        .unwrap_err();
    assert!(err.first_token_timeout, "{err:?}");
    assert!(err.message.contains("没回应"), "{err}");

    // 2) 首个增量在上限（120 ms）内到达，后续两块间隔 220 ms（> 首字上限、但 < 30 秒空闲超时）-> 正常流完
    let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener2.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf).await;
        stream.write_all(&sse_head()).await.unwrap();
        stream
            .write_all("data: {\"choices\":[{\"delta\":{\"content\":\"先出\"}}]}\n\n".as_bytes())
            .await
            .unwrap();
        stream.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(220)).await;
        stream
            .write_all(
                "data: {\"choices\":[{\"delta\":{\"content\":\"后半句\"}}]}\n\ndata: [DONE]\n\n"
                    .as_bytes(),
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();
    });
    let llm2 = OpenAiLlm::new(&format!("http://{addr2}/v1"), KEY, "stream-model").unwrap();
    assert_eq!(llm2.model_name().as_deref(), Some("stream-model"));
    let (tx2, _rx2) = mpsc::unbounded_channel();
    let reply = llm2
        .chat_dialog(
            &[ChatMessage::user("你好")],
            &[],
            tx2,
            Duration::from_millis(120),
        )
        .await
        .unwrap();
    assert_eq!(reply.text, "先出后半句");
}

#[tokio::test(flavor = "current_thread")]
async fn n162_thinking_over_10s_and_reasoning_content_lift_8s_timeout_while_zero_output_triggers_at_8s()
 {
    use super::LLM_FIRST_TOKEN_TIMEOUT;
    use tokio::time::Instant;

    async fn advance_paused(dur: Duration) {
        // 先让回环 socket 把已发出的字节交给客户端任务，再暂停时钟精确推进
        tokio::time::sleep(Duration::from_millis(20)).await;
        tokio::time::pause();
        tokio::time::advance(dur).await;
        tokio::time::resume();
    }

    // 1) 只吐 <think> 思考内容长达 12 秒（> 10 秒）后才出正文：不触发 8 秒超时，最终正文正常返回且过滤思考内容
    let listener_think = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_think = listener_think.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener_think.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf).await;
        stream.write_all(&sse_head()).await.unwrap();
        stream
            .write_all(
                "data: {\"choices\":[{\"delta\":{\"content\":\"<think>第一步推理参数\"}}]}\n\n"
                    .as_bytes(),
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();
        advance_paused(Duration::from_secs(6)).await;
        stream
            .write_all(
                "data: {\"choices\":[{\"delta\":{\"content\":\"第二步核对行程\"}}]}\n\n".as_bytes(),
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();
        advance_paused(Duration::from_secs(6)).await;
        stream
            .write_all(
                "data: {\"choices\":[{\"delta\":{\"content\":\"</think>最终正文回答。\"}}]}\n\ndata: [DONE]\n\n"
                    .as_bytes(),
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();
    });
    let llm_think = OpenAiLlm::new(&format!("http://{addr_think}/v1"), KEY, "deepseek-r1").unwrap();
    let (tx_think, mut rx_think) = mpsc::unbounded_channel();
    let t0 = Instant::now();
    let reply_think = llm_think
        .chat_dialog(
            &[ChatMessage::user("怎么切 3 毫米椴木")],
            &[],
            tx_think,
            LLM_FIRST_TOKEN_TIMEOUT,
        )
        .await
        .expect("<think> 持续输出超 10 秒不应触发 8 秒无输出超时");
    assert!(t0.elapsed() >= Duration::from_secs(12));
    assert_eq!(
        crate::text::strip_think(&reply_think.text),
        "最终正文回答。"
    );
    let mut filter = crate::text::ThinkFilter::default();
    let mut visible = String::new();
    while let Ok(delta) = rx_think.try_recv() {
        visible.push_str(&filter.push(&delta));
    }
    visible.push_str(&filter.finish());
    assert_eq!(visible, "最终正文回答。", "思考内容绝不进入可见播报文本");

    // 2) 只吐 reasoning_content / reasoning 思考字段长达 12 秒（> 10 秒）后才出正文：不触发 8 秒超时，思考字段绝不进入正文或 deltas
    let listener_rc = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_rc = listener_rc.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener_rc.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf).await;
        stream.write_all(&sse_head()).await.unwrap();
        stream
            .write_all(
                "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"先看木材密度\"}}]}\n\n"
                    .as_bytes(),
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();
        advance_paused(Duration::from_secs(6)).await;
        stream
            .write_all(
                "data: {\"choices\":[{\"delta\":{\"reasoning\":\"再算进给速度\"}}]}\n\n".as_bytes(),
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();
        advance_paused(Duration::from_secs(6)).await;
        stream
            .write_all(
                "data: {\"choices\":[{\"delta\":{\"content\":\"建议功率 85%，速度 240。\"}}]}\n\ndata: [DONE]\n\n"
                    .as_bytes(),
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();
    });
    let llm_rc = OpenAiLlm::new(&format!("http://{addr_rc}/v1"), KEY, "qwen3-thinking").unwrap();
    let (tx_rc, mut rx_rc) = mpsc::unbounded_channel();
    let t1 = Instant::now();
    let reply_rc = llm_rc
        .chat_dialog(
            &[ChatMessage::user("参数建议")],
            &[],
            tx_rc,
            LLM_FIRST_TOKEN_TIMEOUT,
        )
        .await
        .expect("reasoning_content 持续输出超 10 秒不应触发 8 秒无输出超时");
    assert!(t1.elapsed() >= Duration::from_secs(12));
    assert_eq!(reply_rc.text, "建议功率 85%，速度 240。");
    let mut rc_deltas = Vec::new();
    while let Ok(d) = rx_rc.try_recv() {
        rc_deltas.push(d);
    }
    assert_eq!(
        rc_deltas,
        vec!["建议功率 85%，速度 240。".to_owned()],
        "reasoning_content / reasoning 字段不得送入朗读流"
    );

    // 3) 完全无输出满 8 秒（发完响应头后 0 增量）：准时在 8 秒触发“大模型 8 秒没回应”
    let listener_silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_silent = listener_silent.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener_silent.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf).await;
        stream.write_all(&sse_head()).await.unwrap();
        stream.flush().await.unwrap();
        advance_paused(Duration::from_millis(8050)).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let llm_silent =
        OpenAiLlm::new(&format!("http://{addr_silent}/v1"), KEY, "stuck-model").unwrap();
    let (tx_silent, _rx_silent) = mpsc::unbounded_channel();
    let t2 = Instant::now();
    let err_silent = llm_silent
        .chat_dialog(
            &[ChatMessage::user("还在吗")],
            &[],
            tx_silent,
            LLM_FIRST_TOKEN_TIMEOUT,
        )
        .await
        .unwrap_err();
    let elapsed_silent = t2.elapsed();
    assert!(
        elapsed_silent >= Duration::from_secs(8) && elapsed_silent < Duration::from_secs(9),
        "应在 8 秒准时触发无输出超时，实际 {elapsed_silent:?}"
    );
    assert!(err_silent.first_token_timeout);
    assert_eq!(err_silent.message, "大模型 8 秒没回应");
}

#[tokio::test]
async fn n175_stream_options_allowlist_and_usage_parsing_covers_openai_deepseek_and_missing() {
    use crate::LlmUsage;

    for allowed_url in [
        "https://api.deepseek.com/v1",
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
        "https://maas.qianwenaiapi.com/compatible-mode/v1",
        "https://ark.cn-beijing.volces.com/api/v3",
        "https://api.openai.com/v1",
        "https://openrouter.ai/api/v1",
        "https://api.siliconflow.cn/v1",
    ] {
        let llm = OpenAiLlm::new(allowed_url, KEY, "test-model").unwrap();
        let body = llm.request_body(&[ChatMessage::user("你好")], &[]);
        assert_eq!(
            body.get("stream_options"),
            Some(&json!({"include_usage": true})),
            "白名单主机应自动附带 stream_options.include_usage：{allowed_url}"
        );
    }

    for unlisted_url in [
        "http://127.0.0.1:11434/v1",
        "https://custom-gateway.example.com/v1",
        "https://api.cline.bot/api/v1",
        "https://evildeepseek.com/v1",
    ] {
        let llm = OpenAiLlm::new(unlisted_url, KEY, "test-model").unwrap();
        let body = llm.request_body(&[ChatMessage::user("你好")], &[]);
        assert!(
            body.get("stream_options").is_none(),
            "名单外主机绝不发送 stream_options 以免触发 400：{unlisted_url}"
        );
    }

    // 1) OpenAI / 百炼 / 方舟形态：中间分片带 usage:null，末尾 choices:[] 分片带 prompt_tokens_details.cached_tokens
    let openai_sse = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"你好，\"}}],\"usage\":null}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"缓存命中。\"}}],\"usage\":null}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":900,\"prompt_tokens_details\":{\"cached_tokens\":512}}}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1450,\"completion_tokens\":18,\"prompt_tokens_details\":{\"cached_tokens\":1234}}}\n\n",
        "data: [DONE]\n\n",
    );
    let (url_oa, rec_oa) = serve_once(vec![sse_head(), openai_oa_bytes(openai_sse)]).await;
    let llm_oa = OpenAiLlm::new(&format!("{url_oa}/v1"), KEY, "gpt-4o-mini").unwrap();
    let (tx_oa, mut rx_oa) = mpsc::unbounded_channel();
    let reply_oa = llm_oa
        .chat(&[ChatMessage::user("测试")], &[], tx_oa)
        .await
        .unwrap();
    assert_eq!(reply_oa.text, "你好，缓存命中。");
    assert_eq!(rx_oa.try_recv().unwrap(), "你好，");
    assert_eq!(rx_oa.try_recv().unwrap(), "缓存命中。");
    assert_eq!(
        reply_oa.usage,
        Some(LlmUsage {
            prompt_tokens: 1450,
            cached_prompt_tokens: Some(1234),
        }),
        "应取最后一个带 usage 分片的 prompt_tokens 与 cached_tokens"
    );
    let wire_body: Value = serde_json::from_slice(&rec_oa.await.unwrap().body).unwrap();
    assert!(
        wire_body.get("stream_options").is_none(),
        "回环非白名单地址实发请求体不应包含 stream_options"
    );

    // 2) DeepSeek 形态：末包带 prompt_cache_hit_tokens
    let deepseek_sse = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"收到。\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":2048,\"prompt_cache_hit_tokens\":1920,\"prompt_cache_miss_tokens\":128}}\n\n",
        "data: [DONE]\n\n",
    );
    let (url_ds, _) = serve_once(vec![sse_head(), openai_oa_bytes(deepseek_sse)]).await;
    let llm_ds = OpenAiLlm::new(&format!("{url_ds}/v1"), KEY, "deepseek-chat").unwrap();
    let (tx_ds, _rx_ds) = mpsc::unbounded_channel();
    let reply_ds = llm_ds
        .chat(&[ChatMessage::user("测试")], &[], tx_ds)
        .await
        .unwrap();
    assert_eq!(reply_ds.text, "收到。");
    assert_eq!(
        reply_ds.usage,
        Some(LlmUsage {
            prompt_tokens: 2048,
            cached_prompt_tokens: Some(1920),
        })
    );

    // 3a) 完全不返回 usage：usage 为 None（未知）
    let no_usage_sse = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"无用量。\"}}]}\n\n",
        "data: [DONE]\n\n",
    );
    let (url_none, _) = serve_once(vec![sse_head(), openai_oa_bytes(no_usage_sse)]).await;
    let llm_none = OpenAiLlm::new(&format!("{url_none}/v1"), KEY, "custom-llm").unwrap();
    let (tx_none, _rx_none) = mpsc::unbounded_channel();
    let reply_none = llm_none
        .chat(&[ChatMessage::user("测试")], &[], tx_none)
        .await
        .unwrap();
    assert_eq!(reply_none.text, "无用量。");
    assert_eq!(reply_none.usage, None);

    // 3b) 返回了 prompt_tokens 但没有任何缓存命中字段：cached_prompt_tokens 记为 None（未知，不伪造 0）
    let partial_usage_sse = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"仅有总数。\"}}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":800,\"completion_tokens\":12}}\n\n",
        "data: [DONE]\n\n",
    );
    let (url_partial, _) = serve_once(vec![sse_head(), openai_oa_bytes(partial_usage_sse)]).await;
    let llm_partial = OpenAiLlm::new(&format!("{url_partial}/v1"), KEY, "custom-llm").unwrap();
    let (tx_partial, _rx_partial) = mpsc::unbounded_channel();
    let reply_partial = llm_partial
        .chat(&[ChatMessage::user("测试")], &[], tx_partial)
        .await
        .unwrap();
    assert_eq!(reply_partial.text, "仅有总数。");
    assert_eq!(
        reply_partial.usage,
        Some(LlmUsage {
            prompt_tokens: 800,
            cached_prompt_tokens: None,
        })
    );

    fn openai_oa_bytes(s: &str) -> Vec<u8> {
        s.as_bytes().to_vec()
    }
}

#[test]
fn stream_accumulator_bounds_tool_call_index_and_scrubs_sse_error_secrets() {
    let mut acc = StreamAccumulator::default();
    let huge_idx = serde_json::json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 4_294_967_295_u64,
                    "id": "call_1",
                    "function": { "name": "test_fn", "arguments": "{}" }
                }]
            }
        }]
    });
    let err = acc.apply(&huge_idx).unwrap_err().to_string();
    assert!(err.contains("下标越界"), "{err}");

    let leaked_err = serde_json::json!({
        "error": {
            "message": format!("upstream auth failed for api_key={KEY} and x-api-access-key: test-doubao-secret")
        }
    });
    let scrubbed = acc.apply(&leaked_err).unwrap_err().to_string();
    assert!(!scrubbed.contains(KEY), "{scrubbed}");
    assert!(!scrubbed.contains("test-doubao-secret"), "{scrubbed}");
}

#[test]
fn web_search_vendor_and_body_shapes_cover_bailian_openrouter_and_zhipu() {
    use super::web_search_vendor_label;
    assert_eq!(
        web_search_vendor_label(
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "qwen-plus"
        ),
        Some("阿里云百炼 / 千问")
    );
    assert_eq!(
        web_search_vendor_label(
            "https://maas.qianwenaiapi.com/v1",
            "deepseek-v4.1-flash-1017"
        ),
        Some("阿里云百炼 / 千问")
    );
    assert_eq!(
        web_search_vendor_label("https://openrouter.ai/api/v1", "deepseek/deepseek-chat"),
        Some("OpenRouter")
    );
    assert_eq!(
        web_search_vendor_label("https://open.bigmodel.cn/api/paas/v4", "glm-4-plus"),
        Some("智谱 GLM")
    );
    assert_eq!(
        web_search_vendor_label("https://api.deepseek.com/v1", "deepseek-chat"),
        None
    );
    assert_eq!(
        web_search_vendor_label("http://127.0.0.1:11434/v1", "qwen3:8b"),
        None
    );

    // 默认关闭：请求体不携带任何联网参数
    let bailian_off = OpenAiLlm::new(
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
        KEY,
        "qwen-plus",
    )
    .unwrap();
    assert!(
        bailian_off
            .request_body(&[ChatMessage::user("今天北京天气")], &[])
            .get("enable_search")
            .is_none()
    );

    // 百炼开启：附带顶层 enable_search: true
    let bailian_on = bailian_off.with_web_search(true);
    assert_eq!(
        bailian_on.request_body(&[ChatMessage::user("今天北京天气")], &[])["enable_search"],
        true
    );

    // OpenRouter 开启：附带 plugins: [{"id": "web"}]；若模型名已自带 :online 后缀则不重复附加
    let or_on = OpenAiLlm::new(
        "https://openrouter.ai/api/v1",
        KEY,
        "deepseek/deepseek-chat",
    )
    .unwrap()
    .with_web_search(true);
    assert_eq!(
        or_on.request_body(&[ChatMessage::user("今日新闻")], &[])["plugins"],
        json!([{"id": "web"}])
    );
    let or_online = OpenAiLlm::new(
        "https://openrouter.ai/api/v1",
        KEY,
        "deepseek/deepseek-chat:online",
    )
    .unwrap()
    .with_web_search(true);
    assert!(or_online.uses_native_web_search());
    let or_online_body = or_online.request_body(&[ChatMessage::user("今日新闻")], &[]);
    assert_eq!(or_online_body["model"], "deepseek/deepseek-chat:online");
    assert!(
        or_online_body.get("plugins").is_none(),
        "开启且已带 :online 时无需重复挂 plugins"
    );

    // OpenRouter 关闭或后台默认实例：即使模型名带 :online，也必须剥离后缀并显式传 plugins=[{id:"web",enabled:false}]
    let or_online_bg = OpenAiLlm::new(
        "https://openrouter.ai/api/v1",
        KEY,
        "deepseek/deepseek-chat:ONLINE",
    )
    .unwrap();
    assert!(!or_online_bg.uses_native_web_search());
    let or_bg_body = or_online_bg.request_body(&[ChatMessage::user("后台摘要")], &[]);
    assert_eq!(or_bg_body["model"], "deepseek/deepseek-chat");
    assert_eq!(
        or_bg_body["plugins"],
        json!([{"id": "web", "enabled": false}])
    );

    let or_gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let or_gated = OpenAiLlm::new(
        "https://openrouter.ai/api/v1",
        KEY,
        "openai/gpt-4o-mini:online",
    )
    .unwrap()
    .with_web_search_gate(or_gate.clone());
    assert!(!or_gated.uses_native_web_search());
    let or_off_body = or_gated.request_body(&[ChatMessage::user("关闭态")], &[]);
    assert_eq!(or_off_body["model"], "openai/gpt-4o-mini");
    assert_eq!(
        or_off_body["plugins"],
        json!([{"id": "web", "enabled": false}])
    );
    or_gate.store(true, std::sync::atomic::Ordering::Release);
    assert!(or_gated.uses_native_web_search());
    let or_re_on = or_gated.request_body(&[ChatMessage::user("重开态")], &[]);
    assert_eq!(or_re_on["model"], "openai/gpt-4o-mini:online");
    assert!(or_re_on.get("plugins").is_none());

    // 智谱开启：无函数工具时不挂 tool_choice="auto"；有函数工具时共存；已有同名外部 web_search 工具时不重复注入
    let zhipu = OpenAiLlm::new("https://open.bigmodel.cn/api/paas/v4", KEY, "glm-4-plus")
        .unwrap()
        .with_web_search(true);
    let body_no_fn = zhipu.request_body(&[ChatMessage::user("新闻")], &[]);
    assert_eq!(
        body_no_fn["tools"],
        json!([{"type": "web_search", "web_search": {"enable": true}}])
    );
    assert!(body_no_fn.get("tool_choice").is_none());

    let laser_tool = ToolSpec {
        name: "laser_safe_action_tool".into(),
        description: "查机器状态".into(),
        parameters: json!({"type": "object"}),
    };
    let body_with_fn = zhipu.request_body(&[ChatMessage::user("机器状态")], &[laser_tool]);
    assert_eq!(body_with_fn["tools"].as_array().unwrap().len(), 2);
    assert_eq!(body_with_fn["tool_choice"], "auto");

    let ext_search_tool = ToolSpec {
        name: "web_search".into(),
        description: "外部搜索".into(),
        parameters: json!({"type": "object"}),
    };
    let body_dedup = zhipu.request_body(&[ChatMessage::user("搜一下")], &[ext_search_tool]);
    assert_eq!(body_dedup["tools"].as_array().unwrap().len(), 1);
    assert_eq!(body_dedup["tools"][0]["type"], "function");
}

#[tokio::test]
async fn web_search_400_fallback_preserves_fast_reply_and_respects_live_gate() {
    use super::{WebSearchPatch, is_web_search_marked_unsupported};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let base = |url: &str| format!("{url}/v1");
    let model = format!("web-search-fallback-{}", std::process::id());
    let off = json!({"enable_thinking": false})
        .as_object()
        .cloned()
        .unwrap();
    let search_patch =
        WebSearchPatch::BodyFields(json!({"enable_search": true}).as_object().cloned().unwrap());

    // 1) 实时开关关闭时不携带 enable_search，打开后立即生效
    let gate = Arc::new(AtomicBool::new(false));
    let gated_llm = OpenAiLlm::new("http://127.0.0.1:9/v1", KEY, &model)
        .unwrap()
        .with_web_search_gate(gate.clone())
        .with_web_search_patch(search_patch.clone());
    assert!(
        gated_llm
            .request_body(&[ChatMessage::user("hi")], &[])
            .get("enable_search")
            .is_none()
    );
    gate.store(true, Ordering::Release);
    assert_eq!(
        gated_llm.request_body(&[ChatMessage::user("hi")], &[])["enable_search"],
        true
    );

    // 2) 服务认 enable_thinking 但拒绝 enable_search（返回 400）：第一次去掉 enable_search 重试成功，
    //    仅把 enable_search 记为不支持，保留 enable_thinking=false（不误伤“快速回答”）
    let rejecting = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", rejecting.local_addr().unwrap());
    let (bodies_tx, mut bodies) = mpsc::unbounded_channel::<Value>();
    tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut stream, _) = rejecting.accept().await.unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 8192];
            let header_end = loop {
                let n = stream.read(&mut chunk).await.unwrap();
                buffer.extend_from_slice(&chunk[..n]);
                if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                    break at + 4;
                }
            };
            let head = String::from_utf8_lossy(&buffer[..header_end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|l| {
                    l.strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while buffer.len() < header_end + length {
                let n = stream.read(&mut chunk).await.unwrap();
                buffer.extend_from_slice(&chunk[..n]);
            }
            let body: Value =
                serde_json::from_slice(&buffer[header_end..header_end + length]).unwrap();
            let _ = bodies_tx.send(body);
            let reply = if attempt == 0 {
                response(
                    "400 Bad Request",
                    "application/json",
                    br#"{"error":{"message":"enable_search is not supported for this model"}}"#,
                )
            } else {
                let mut out = sse_head();
                out.extend_from_slice(
                    format!(
                        "data: {}\n\ndata: [DONE]\n\n",
                        json!({"choices":[{"delta":{"content":"退回无联网成功"}}]})
                    )
                    .as_bytes(),
                );
                out
            };
            stream.write_all(&reply).await.unwrap();
            stream.flush().await.unwrap();
        }
    });

    let llm = OpenAiLlm::new(&base(&url), KEY, &model)
        .unwrap()
        .with_thinking_off(off.clone())
        .with_web_search_patch(search_patch.clone());
    let (tx, _rx) = mpsc::unbounded_channel();
    let reply = llm.chat(&[ChatMessage::user("hi")], &[], tx).await.unwrap();
    assert_eq!(reply.text, "退回无联网成功");

    let first_body = bodies.recv().await.unwrap();
    assert_eq!(first_body["enable_thinking"], false);
    assert_eq!(first_body["enable_search"], true);

    let retry_body = bodies.recv().await.unwrap();
    assert_eq!(
        retry_body["enable_thinking"], false,
        "重试仍须保留快速回答 enable_thinking=false"
    );
    assert!(
        retry_body.get("enable_search").is_none(),
        "重试应单独去掉 enable_search"
    );
    assert!(is_web_search_marked_unsupported(&base(&url), &model));

    let next_body = llm.request_body(&[ChatMessage::user("next")], &[]);
    assert_eq!(next_body["enable_thinking"], false);
    assert!(next_body.get("enable_search").is_none());

    // 3) 百炼单次搜索结果触发内容风控（HTTP 400 DataInspectionFailed）：当轮无搜索重试成功，
    //    但绝不把模型永久标为不支持联网，下一轮继续带 enable_search=true
    let moderation_model = format!("web-search-moderation-{}", std::process::id());
    let mod_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mod_url = format!("http://{}", mod_listener.local_addr().unwrap());
    let (mod_tx, mut mod_bodies) = mpsc::unbounded_channel::<Value>();
    tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut stream, _) = mod_listener.accept().await.unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 8192];
            let header_end = loop {
                let n = stream.read(&mut chunk).await.unwrap();
                buffer.extend_from_slice(&chunk[..n]);
                if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                    break at + 4;
                }
            };
            let head = String::from_utf8_lossy(&buffer[..header_end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|l| {
                    l.strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while buffer.len() < header_end + length {
                let n = stream.read(&mut chunk).await.unwrap();
                buffer.extend_from_slice(&chunk[..n]);
            }
            let body: Value =
                serde_json::from_slice(&buffer[header_end..header_end + length]).unwrap();
            let _ = mod_tx.send(body);
            let reply = if attempt == 0 {
                response(
                    "400 Bad Request",
                    "application/json",
                    br#"{"error":{"code":"DataInspectionFailed","message":"Input data may contain inappropriate content."}}"#,
                )
            } else {
                let mut out = sse_head();
                out.extend_from_slice(
                    format!(
                        "data: {}\n\ndata: [DONE]\n\n",
                        json!({"choices":[{"delta":{"content":"单轮回退成功"}}]})
                    )
                    .as_bytes(),
                );
                out
            };
            stream.write_all(&reply).await.unwrap();
            stream.flush().await.unwrap();
        }
    });

    let mod_llm = OpenAiLlm::new(&base(&mod_url), KEY, &moderation_model)
        .unwrap()
        .with_web_search_patch(search_patch);
    let (tx2, _rx2) = mpsc::unbounded_channel();
    let mod_reply = mod_llm
        .chat(&[ChatMessage::user("今天某条热点")], &[], tx2)
        .await
        .unwrap();
    assert_eq!(mod_reply.text, "单轮回退成功");
    let first_mod = mod_bodies.recv().await.unwrap();
    let second_mod = mod_bodies.recv().await.unwrap();
    assert_eq!(first_mod["enable_search"], true);
    assert!(second_mod.get("enable_search").is_none());
    assert!(
        !is_web_search_marked_unsupported(&base(&mod_url), &moderation_model),
        "DataInspectionFailed 内容风控不得永久关闭该模型的联网搜索"
    );
    assert_eq!(
        mod_llm.request_body(&[ChatMessage::user("下一轮提问")], &[])["enable_search"],
        true
    );

    // 4) OpenRouter 兼容代理或组织策略拒绝 plugins 字段（HTTP 400）时：
    //    在保持 :online 已剥离与 enable_thinking=false 不误伤的前提下，回退去掉 plugins 成功完成请求
    let or_reject_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let or_reject_port = or_reject_listener.local_addr().unwrap().port();
    let (or_tx, mut or_bodies) = mpsc::unbounded_channel::<Value>();
    tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut stream, _) = or_reject_listener.accept().await.unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 8192];
            let header_end = loop {
                let n = stream.read(&mut chunk).await.unwrap();
                buffer.extend_from_slice(&chunk[..n]);
                if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                    break at + 4;
                }
            };
            let head = String::from_utf8_lossy(&buffer[..header_end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|l| {
                    l.strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while buffer.len() < header_end + length {
                let n = stream.read(&mut chunk).await.unwrap();
                buffer.extend_from_slice(&chunk[..n]);
            }
            let body: Value =
                serde_json::from_slice(&buffer[header_end..header_end + length]).unwrap();
            let _ = or_tx.send(body);
            let reply = if attempt == 0 {
                response(
                    "400 Bad Request",
                    "application/json",
                    br#"{"error":{"message":"unknown parameter plugins"}}"#,
                )
            } else {
                let mut out = sse_head();
                out.extend_from_slice(
                    format!(
                        "data: {}\n\ndata: [DONE]\n\n",
                        json!({"choices":[{"delta":{"content":"剥离 plugins 成功"}}]})
                    )
                    .as_bytes(),
                );
                out
            };
            stream.write_all(&reply).await.unwrap();
            stream.flush().await.unwrap();
        }
    });
    let mut or_proxy_llm = OpenAiLlm::new(
        &format!("http://127.0.0.1:{or_reject_port}/v1"),
        KEY,
        "openai/gpt-4o-mini:online",
    )
    .unwrap()
    .with_thinking_off(off);
    // 将 base_url 模拟指向本地回环上的 openrouter 子域路由（通过构造请求体与回退路径核验）：
    // 用带 search_patch 模拟 plugins 字段被拒时的回退与保留 enable_thinking
    or_proxy_llm = or_proxy_llm.with_web_search_patch(WebSearchPatch::BodyFields(
        json!({"plugins": [{"id": "web", "enabled": false}]})
            .as_object()
            .cloned()
            .unwrap(),
    ));
    let (tx3, _rx3) = mpsc::unbounded_channel();
    let or_reply = or_proxy_llm
        .chat(&[ChatMessage::user("测试")], &[], tx3)
        .await
        .unwrap();
    assert_eq!(or_reply.text, "剥离 plugins 成功");
    let first_or = or_bodies.recv().await.unwrap();
    let second_or = or_bodies.recv().await.unwrap();
    assert!(first_or.get("plugins").is_some());
    assert_eq!(first_or["enable_thinking"], false);
    assert!(second_or.get("plugins").is_none());
    assert_eq!(second_or["enable_thinking"], false);

    // 5) 多字节中文模型名不越界切入 UTF-8 字符内部，且 OpenRouter 关闭态遇到 extra 400 回退时仍保留显式关闭 plugins
    let zh_off = OpenAiLlm::new("https://openrouter.ai/api/v1", KEY, "vendor/中文模型")
        .unwrap()
        .with_thinking_off(
            json!({"enable_thinking": false})
                .as_object()
                .cloned()
                .unwrap(),
        );
    let zh_body = zh_off.request_body(&[ChatMessage::user("你好")], &[]);
    assert_eq!(zh_body["model"], "vendor/中文模型");
    assert_eq!(zh_body["plugins"], json!([{"id": "web", "enabled": false}]));
    let zh_online_off = OpenAiLlm::new(
        "https://openrouter.ai/api/v1",
        KEY,
        "vendor/中文模型:ONLINE",
    )
    .unwrap();
    assert_eq!(
        zh_online_off.request_body(&[ChatMessage::user("你好")], &[])["model"],
        "vendor/中文模型"
    );
    // 验证 request_body_with(None, None)（即 400 去掉 extra 重试体）仍保留 plugins:[{id:"web",enabled:false}]
    let retry_off_body = zh_off.request_body_with(&[ChatMessage::user("你好")], &[], None, None);
    assert_eq!(
        retry_off_body["plugins"],
        json!([{"id": "web", "enabled": false}]),
        "OpenRouter 关闭态 400 回退不得剥掉显式关闭搜索参数"
    );
    assert!(retry_off_body.get("enable_thinking").is_none());

    // 6) chat_dialog_gated(allow_web_search = false) 在门禁热切换为 true 时仍硬封锁本轮搜索参数
    let race_gate = Arc::new(AtomicBool::new(false));
    let (race_url, race_recorded) = serve_once(vec![
        sse_head(),
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"content": "未带搜索"}}]})
        )
        .into_bytes(),
        b"data: [DONE]\n\n".to_vec(),
    ])
    .await;
    let race_llm = OpenAiLlm::new(&base(&race_url), KEY, "race-search-model")
        .unwrap()
        .with_web_search_gate(race_gate.clone())
        .with_web_search_patch(WebSearchPatch::BodyFields(
            json!({"enable_search": true}).as_object().cloned().unwrap(),
        ));
    // 模拟会话侧刚判关（allow_web_search = false），在发请求前热打开开关
    race_gate.store(true, Ordering::Release);
    let (race_tx, _race_rx) = mpsc::unbounded_channel();
    let race_reply = race_llm
        .chat_dialog_gated(
            &[ChatMessage::user("抢跑测试")],
            &[],
            race_tx,
            Duration::from_secs(5),
            false,
        )
        .await
        .unwrap();
    assert_eq!(race_reply.text, "未带搜索");
    let race_sent: Value = serde_json::from_slice(&race_recorded.await.unwrap().body).unwrap();
    assert!(
        race_sent.get("enable_search").is_none(),
        "未等 TurnGate 的抢跑轮即使中途热开联网也不得附带 enable_search"
    );

    // 7) 断言 A07：上游返回 400 头后迟迟不发完错误正文：受预算约束及时收尾，但必须保持确定性 400（绝不置 first_token_timeout 或放行切备）
    let hung_err_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hung_err_url = format!("http://{}", hung_err_listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut stream, _) = hung_err_listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf).await;
        stream
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n",
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
    });
    let hung_err_llm = OpenAiLlm::new(&base(&hung_err_url), KEY, "hung-400-model")
        .unwrap()
        .with_web_search_patch(WebSearchPatch::BodyFields(
            json!({"enable_search": true}).as_object().cloned().unwrap(),
        ));
    let (hung_tx, _hung_rx) = mpsc::unbounded_channel();
    let started = std::time::Instant::now();
    let hung_err = hung_err_llm
        .chat_dialog(
            &[ChatMessage::user("你好")],
            &[],
            hung_tx,
            Duration::from_millis(120),
        )
        .await
        .unwrap_err();
    assert!(
        !hung_err.first_token_timeout,
        "A07: 400 错误正文卡死绝不得误标为 first_token_timeout：{hung_err:?}"
    );
    assert!(
        !hung_err.allows_stateless_failover(),
        "A07: 400 错误正文卡死必须保持确定性拒绝、禁止切备：{hung_err:?}"
    );
    let ue = hung_err
        .upstream_error
        .as_ref()
        .expect("A07: 应携带结构化 UpstreamError");
    assert_eq!(ue.raw_status, Some(400));
    assert_eq!(
        ue.failure_stage,
        moss_ai_protocol::error::FailureStage::ErrorBodyRead
    );
    assert!(
        started.elapsed() < Duration::from_millis(800),
        "耗时过长：{:?}",
        started.elapsed()
    );
}

#[test]
fn local_llm_addresses_get_a_longer_first_token_window() {
    use super::{
        LLM_FIRST_TOKEN_TIMEOUT, LOCAL_LLM_FIRST_TOKEN_TIMEOUT, llm_first_token_timeout_for,
    };
    for url in [
        "http://127.0.0.1:11434/v1",
        "http://localhost:8080/v1",
        "http://192.168.1.20:8000/v1",
        "http://10.0.0.5/v1",
        "http://172.20.0.2:9000/v1",
        "http://100.101.102.103:11434/v1",
        "http://[::1]:11434/v1",
        "http://[fd12::3]:8000/v1",
        "http://gpu-box.local:8000/v1",
    ] {
        assert_eq!(
            llm_first_token_timeout_for(url),
            LOCAL_LLM_FIRST_TOKEN_TIMEOUT,
            "{url}"
        );
    }
    for url in [
        "https://api.openai.com/v1",
        "https://ark.cn-beijing.volces.com/api/v3",
        "http://172.32.0.1/v1",
        "http://100.128.0.1/v1",
        "not a url",
    ] {
        assert_eq!(
            llm_first_token_timeout_for(url),
            LLM_FIRST_TOKEN_TIMEOUT,
            "{url}"
        );
    }
}

#[test]
fn thinking_off_and_max_completion_tokens_cover_gemini_and_gpt5_series() {
    let gemini = "https://generativelanguage.googleapis.com/v1beta/openai";
    assert_eq!(
        thinking_off_params(gemini, "gemini-2.5-flash").unwrap()["reasoning_effort"],
        "none"
    );
    assert!(
        thinking_off_params(gemini, "gemini-2.5-pro").is_none(),
        "Gemini 2.5 Pro 不可强关思考"
    );
    assert_eq!(
        thinking_off_params(gemini, "gemini-3-flash-preview").unwrap()["reasoning_effort"],
        "minimal"
    );
    assert_eq!(
        thinking_off_params(gemini, "gemini-3-pro-preview").unwrap()["reasoning_effort"],
        "low"
    );

    let openai = "https://api.openai.com/v1";
    assert_eq!(
        thinking_off_params(openai, "gpt-5.2").unwrap()["reasoning_effort"],
        "none"
    );
    assert_eq!(
        thinking_off_params(openai, "gpt-5.1-mini").unwrap()["reasoning_effort"],
        "none"
    );
    assert_eq!(
        thinking_off_params(openai, "gpt-5").unwrap()["reasoning_effort"],
        "minimal"
    );

    assert!(prefers_max_completion_tokens(openai, "gpt-5.2"));
    assert!(prefers_max_completion_tokens(openai, "o3"));
    assert!(prefers_max_completion_tokens(openai, "o4-mini"));
    assert!(!prefers_max_completion_tokens(openai, "gpt-4o-mini"));
    assert!(!prefers_max_completion_tokens(
        "https://relay.example.test/v1",
        "gpt-5.2"
    ));

    let mut acc = StreamAccumulator::default();
    let delta = serde_json::json!({
        "choices": [{
            "delta": {
                "content": [
                    {"type": "thinking", "text": "内部推理不应进入正文"},
                    {"type": "text", "text": "你好"}
                ]
            }
        }]
    });
    assert_eq!(acc.apply(&delta).unwrap().as_deref(), Some("你好"));
    assert_eq!(acc.finish().text, "你好");
}

#[tokio::test]
async fn pr02_empty_or_errored_thinking_retry_does_not_poison_dialect_cache() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let req_counter = requests.clone();
    let server = tokio::spawn(async move {
        // 第 1 轮：带 enable_thinking -> 400；重试无参 -> 200 但返回空 SSE（无内容无工具），不应写缓存！
        // 第 2 轮：带 enable_thinking 必须再次出现（证明第 1 轮未投毒缓存）-> 400；重试无参 -> 200 合法正文 -> 写入缓存！
        // 第 3 轮：不再携带 enable_thinking -> 200 合法正文
        for step in 0..5 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            req_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let has_thinking = req.contains("enable_thinking");
            let resp = match step {
                0 => {
                    assert!(has_thinking, "step 0 应带 enable_thinking");
                    "HTTP/1.1 400 Bad Request\r\nContent-Length: 29\r\nConnection: close\r\n\r\nunknown param enable_thinking"
                }
                1 => {
                    assert!(!has_thinking, "step 1 重试应去掉 enable_thinking");
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: [DONE]\n\n"
                }
                2 => {
                    assert!(
                        has_thinking,
                        "空 SSE 重试不得写缓存，step 2 必须仍带 enable_thinking"
                    );
                    "HTTP/1.1 400 Bad Request\r\nContent-Length: 29\r\nConnection: close\r\n\r\nunknown param enable_thinking"
                }
                3 => {
                    assert!(!has_thinking, "step 3 重试应去掉 enable_thinking");
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"好了\"}}]}\n\ndata: [DONE]\n\n"
                }
                _ => {
                    assert!(
                        !has_thinking,
                        "拿到有效正文后应写缓存，step 4 不再带 enable_thinking"
                    );
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"第二次\"}}]}\n\ndata: [DONE]\n\n"
                }
            };
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let base_url = format!("http://{addr}/v1");
    let model = "pr02-cache-guard-model";
    let mut extra = serde_json::Map::new();
    extra.insert("enable_thinking".into(), serde_json::json!(false));
    let mut llm = OpenAiLlm::new(&base_url, "sk-test", model).unwrap();
    llm.thinking_off = Some(extra);

    let msg = [ChatMessage::user("你好")];
    let (tx1, _) = tokio::sync::mpsc::unbounded_channel();
    let r1 = llm.chat(&msg, &[], tx1).await.unwrap();
    assert!(r1.text.is_empty());

    let (tx2, _) = tokio::sync::mpsc::unbounded_channel();
    let r2 = llm.chat(&msg, &[], tx2).await.unwrap();
    assert_eq!(r2.text, "好了");

    let (tx3, _) = tokio::sync::mpsc::unbounded_channel();
    let r3 = llm.chat(&msg, &[], tx3).await.unwrap();
    assert_eq!(r3.text, "第二次");

    server.await.unwrap();
    assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 5);
}

#[tokio::test]
async fn pr02_sse_mid_stream_eof_and_pure_think_do_not_poison_cache_while_pure_tool_calls_do() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        // 第 1 轮：400 拒 thinking -> 重试返 SSE 半途断流（无 [DONE] 且无 finish_reason）-> 不得写缓存
        // 第 2 轮：仍带 enable_thinking -> 400 -> 重试返纯 <think>...</think> 无可见正文 + [DONE] -> 不得写缓存
        // 第 3 轮：仍带 enable_thinking -> 400 -> 重试返合法纯 tool_calls + [DONE] -> 必须写缓存
        // 第 4 轮：命中缓存不再带 enable_thinking -> 返回非流式伪 200 (code+message) -> 必须报错而非静默空 Ok
        for step in 0..7 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let has_thinking = req.contains("enable_thinking");
            let resp = match step {
                0 => {
                    assert!(has_thinking, "step 0 应带 enable_thinking");
                    "HTTP/1.1 400 Bad Request\r\nContent-Length: 29\r\nConnection: close\r\n\r\nunknown param enable_thinking"
                }
                1 => {
                    assert!(!has_thinking, "step 1 重试去掉 enable_thinking");
                    // 半途直接 EOF，无 finish_reason 也无 [DONE]
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"半截\"}}]}\n\n"
                }
                2 => {
                    assert!(
                        has_thinking,
                        "SSE 半途断流不得写缓存，step 2 必须仍带 enable_thinking"
                    );
                    "HTTP/1.1 400 Bad Request\r\nContent-Length: 29\r\nConnection: close\r\n\r\nunknown param enable_thinking"
                }
                3 => {
                    assert!(!has_thinking, "step 3 重试去掉 enable_thinking");
                    // 纯 <think> 无可见正文
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"<think>只有思考</think>\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
                }
                4 => {
                    assert!(
                        has_thinking,
                        "纯 <think> 无可见正文不得写缓存，step 4 必须仍带 enable_thinking"
                    );
                    "HTTP/1.1 400 Bad Request\r\nContent-Length: 29\r\nConnection: close\r\n\r\nunknown param enable_thinking"
                }
                5 => {
                    assert!(!has_thinking, "step 5 重试去掉 enable_thinking");
                    // 纯 tool_calls 合法完结 -> 允许写缓存
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"ping\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n"
                }
                _ => {
                    assert!(
                        !has_thinking,
                        "纯 tool_calls 正常完结后应写缓存，step 6 不再带 enable_thinking"
                    );
                    // 非流式伪 200 错误（code + message）必须报错，不得静默返空 Ok
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{\"code\":\"InvalidParameter\",\"message\":\"quota exceeded\"}"
                }
            };
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let base_url = format!("http://{addr}/v1");
    let model = "pr02-sse-eof-think-tool-model";
    let mut extra = serde_json::Map::new();
    extra.insert("enable_thinking".into(), serde_json::json!(false));
    let mut llm = OpenAiLlm::new(&base_url, "sk-test", model).unwrap();
    llm.thinking_off = Some(extra);

    let msg = [ChatMessage::user("hi")];
    let (tx1, _) = tokio::sync::mpsc::unbounded_channel();
    assert_eq!(llm.chat(&msg, &[], tx1).await.unwrap().text, "半截");

    let (tx2, _) = tokio::sync::mpsc::unbounded_channel();
    let r2 = llm.chat(&msg, &[], tx2).await.unwrap();
    assert!(r2.text.contains("只有思考"));

    let (tx3, _) = tokio::sync::mpsc::unbounded_channel();
    let r3 = llm.chat(&msg, &[], tx3).await.unwrap();
    assert_eq!(r3.tool_calls.len(), 1);

    let (tx4, _) = tokio::sync::mpsc::unbounded_channel();
    let err4 = llm.chat(&msg, &[], tx4).await.unwrap_err();
    assert!(
        err4.message.contains("quota exceeded"),
        "伪 200 code+message 必须报错而非静默空 Ok: {err4:?}"
    );

    server.await.unwrap();
}

#[tokio::test]
async fn p3_generic_400_retries_without_thinking_param_without_poisoning_cache() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        // 第 1 轮：泛化 400（未提 thinking/reasoning）→ 必须去参重试一次并正常回答，但不得写缓存
        // 第 2 轮：下一轮请求仍须携带 enable_thinking
        for step in 0..3 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let has_thinking = req.contains("enable_thinking");
            let resp = match step {
                0 => {
                    assert!(has_thinking, "step 0 应带 enable_thinking");
                    let body = r#"{"error":{"message":"Bad Request"}}"#;
                    format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                }
                1 => {
                    assert!(
                        !has_thinking,
                        "step 1 泛化 400 后应去掉 enable_thinking 重试"
                    );
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"重试成功\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_owned()
                }
                _ => {
                    assert!(
                        has_thinking,
                        "泛化 400 重试成功但未明确拒关思考时不得写入不支持缓存"
                    );
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"仍带参数\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_owned()
                }
            };
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let base_url = format!("http://{addr}/v1");
    let mut extra = serde_json::Map::new();
    extra.insert("enable_thinking".into(), serde_json::json!(false));
    let mut llm = OpenAiLlm::new(&base_url, "sk-test-generic-400", "p3-generic-400-model").unwrap();
    llm.thinking_off = Some(extra);

    let msg = [ChatMessage::user("你好")];
    let (tx1, _) = tokio::sync::mpsc::unbounded_channel();
    assert_eq!(llm.chat(&msg, &[], tx1).await.unwrap().text, "重试成功");
    let (tx2, _) = tokio::sync::mpsc::unbounded_channel();
    assert_eq!(llm.chat(&msg, &[], tx2).await.unwrap().text, "仍带参数");
    server.await.unwrap();
}

#[tokio::test]
async fn p3_llm_dialect_cache_isolates_same_url_different_keys_automatically() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        for step in 0..5 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let has_thinking = req.contains("enable_thinking");
            let resp = match step {
                0 => {
                    assert!(has_thinking, "账号 A 首包带 enable_thinking");
                    let body = r#"{"error":{"message":"unknown parameter enable_thinking"}}"#;
                    format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                }
                1 => {
                    assert!(!has_thinking, "账号 A 去参重试");
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"A1\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_owned()
                }
                2 => {
                    assert!(
                        !has_thinking,
                        "账号 A 同密钥后续轮应命中指纹缓存跳过 enable_thinking"
                    );
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"A2\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_owned()
                }
                3 => {
                    assert!(
                        !has_thinking,
                        "账号 A 同密钥重新构造（模拟仅重存推进 key_revision）仍命中缓存"
                    );
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"A3\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_owned()
                }
                _ => {
                    assert!(
                        has_thinking,
                        "账号 B（同地址同模型、不同密钥，模拟两家账本供应商 key_revision 同为 1）首包仍须携带 enable_thinking"
                    );
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"B1\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_owned()
                }
            };
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let base_url = format!("http://{addr}/v1");
    let model = "p3-cred-fp-iso-model";
    let mut extra = serde_json::Map::new();
    extra.insert("enable_thinking".into(), serde_json::json!(false));
    let mut llm_a = OpenAiLlm::new(&base_url, "sk-account-a", model).unwrap();
    llm_a.thinking_off = Some(extra.clone());
    let mut llm_a_resaved = OpenAiLlm::new(&base_url, " sk-account-a ", model).unwrap();
    llm_a_resaved.thinking_off = Some(extra.clone());
    let mut llm_b = OpenAiLlm::new(&base_url, "sk-account-b", model).unwrap();
    llm_b.thinking_off = Some(extra);

    let msg = [ChatMessage::user("hi")];
    let (tx1, _) = tokio::sync::mpsc::unbounded_channel();
    assert_eq!(llm_a.chat(&msg, &[], tx1).await.unwrap().text, "A1");
    let (tx2, _) = tokio::sync::mpsc::unbounded_channel();
    assert_eq!(llm_a.chat(&msg, &[], tx2).await.unwrap().text, "A2");
    let (tx3, _) = tokio::sync::mpsc::unbounded_channel();
    assert_eq!(llm_a_resaved.chat(&msg, &[], tx3).await.unwrap().text, "A3");
    let (tx4, _) = tokio::sync::mpsc::unbounded_channel();
    assert_eq!(llm_b.chat(&msg, &[], tx4).await.unwrap().text, "B1");
    assert_ne!(
        credential_fingerprint("sk-account-a"),
        credential_fingerprint("sk-account-b")
    );
    assert_eq!(
        credential_fingerprint("sk-account-a"),
        credential_fingerprint(" sk-account-a ")
    );
    assert_eq!(credential_fingerprint(""), 0);
    server.await.unwrap();
}

#[test]
fn post_send_transport_errors_never_allow_failover_or_spoof_connect_failed() {
    use super::classify_transport_error as classify;

    for (timeout, connect, chain, label) in [
        (false, false, "connection reset by peer", "reset"),
        (false, false, "unexpected eof while reading body", "eof"),
        (
            false,
            false,
            "tls close_notify received",
            "tls close_notify",
        ),
        (false, false, "dns error: failed to lookup address", "dns"),
        (true, false, "operation timed out", "read timeout"),
    ] {
        let err = classify("大模型", timeout, connect, chain);
        assert!(
            err.upstream_error.is_none(),
            "{label} 不得附加 upstream_error，以免改变真实对话切备与联网计费语义：{err:?}"
        );
        assert!(
            !err.allows_stateless_failover(),
            "{label} 绝不允许无状态切备：{err:?}"
        );
        assert!(
            !err.is_connect_failed(),
            "{label} 绝不能伪报建连失败（否则联网搜索会漏记账）：{err:?}"
        );
    }
}

#[tokio::test]
async fn no_retry_clients_cap_actual_upstream_requests_within_reserved_budget() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = std::sync::Arc::new(AtomicUsize::new(0));
    let hits_bg = hits.clone();
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let mut buf = vec![0u8; 4096];
            let _ = sock.read(&mut buf).await;
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let body = br#"{"error":{"message":"unsupported parameter or busy"}}"#;
            let resp = format!(
                "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.write_all(body).await;
        }
    });

    let base_url = format!("http://{addr}/v1");

    // 1. OpenAiTts::without_http_retries -> 503 仅 1 次（<= 预扣 1）
    hits.store(0, Ordering::SeqCst);
    let tts = OpenAiTts::new(&base_url, "", "tts-1", "alloy", 1.0)
        .unwrap()
        .without_http_retries()
        .unwrap();
    assert!(tts.synthesize("测试").await.is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 1, "TTS 禁重试后仅发 1 次");

    // 2. OpenAiAsr::without_http_retries -> 503 至多 2 次（<= 预扣 2）
    hits.store(0, Ordering::SeqCst);
    let asr = OpenAiAsr::new(&base_url, "", "whisper-1", None)
        .unwrap()
        .without_http_retries()
        .unwrap();
    let pcm = vec![0i16; 1600];
    assert!(asr.transcribe(&pcm, 16_000).await.is_err());
    let asr_hits = hits.load(Ordering::SeqCst);
    assert!(
        (1..=2).contains(&asr_hits),
        "ASR 禁重试后实际请求 {asr_hits} 不得超过预扣 2"
    );

    // 3. OpenAiLlm::without_http_retries -> 503 至多 3 次（<= 预扣 3）
    hits.store(0, Ordering::SeqCst);
    let llm = OpenAiLlm::new(&base_url, "", "no-retry-model")
        .unwrap()
        .without_http_retries()
        .unwrap();
    let msg = [ChatMessage::user("hello")];
    let (tx, _) = tokio::sync::mpsc::unbounded_channel();
    assert!(llm.chat(&msg, &[], tx).await.is_err());
    let llm_hits = hits.load(Ordering::SeqCst);
    assert!(
        (1..=3).contains(&llm_hits),
        "LLM 禁重试后实际请求 {llm_hits} 不得超过预扣 3"
    );

    // 4. DashscopeTts::without_http_retries -> 503 仅 1 次（<= 预扣 1）
    hits.store(0, Ordering::SeqCst);
    let ds =
        crate::dashscope::DashscopeTts::new(&base_url, "k", "cosyvoice-v2", "longxiaochun", 1.0)
            .unwrap()
            .without_http_retries()
            .unwrap();
    assert!(ds.synthesize("测试").await.is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 1, "百炼合成禁重试后仅发 1 次");

    // 5. FishTts / ElevenLabsTts / DeepgramTts（默认均使用 no_retry_client_for_url）-> 503 各仅 1 次
    hits.store(0, Ordering::SeqCst);
    let fish =
        crate::fish::FishTts::new(&format!("http://{addr}/v1/tts"), "k", "s1", "", 1.0).unwrap();
    assert!(fish.synthesize("测试").await.is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 1, "Fish 合成仅发 1 次");

    hits.store(0, Ordering::SeqCst);
    let el = crate::elevenlabs::ElevenLabsTts::new(
        &format!("http://{addr}/v1/text-to-speech"),
        "k",
        "eleven_multilingual_v2",
        "EXAVITQu4vr4xnSDxMaL",
        1.0,
    )
    .unwrap();
    assert!(el.synthesize("测试").await.is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 1, "ElevenLabs 合成仅发 1 次");

    hits.store(0, Ordering::SeqCst);
    let dg = crate::deepgram::DeepgramTts::new(
        &format!("http://{addr}/v1/speak"),
        "k",
        "aura-2-thalia-en",
        1.0,
    )
    .unwrap();
    assert!(dg.synthesize("Hello").await.is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 1, "Deepgram 合成仅发 1 次");

    server.abort();
}
