use super::*;

#[test]
fn llm_test_streams_and_stops_at_first_tool_call_delta() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut buf = [0u8; 4096];
        let _ = stream.read(&mut buf);
        let head = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Cache-Control: no-cache\r\n",
            "Connection: close\r\n\r\n",
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"reasoning_content\":\"thinking...\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_time\",\"arguments\":\"\"}}]}}]}\n\n"
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.flush();
        // 故意延迟后续 chunk：探针应在收到首个 tool_calls 分片后立即断开返回，不等待此处 5 秒
        std::thread::sleep(Duration::from_secs(5));
        let _ = stream.write_all(b"data: [DONE]\n\n");
    });
    let base = format!("http://127.0.0.1:{port}/v1");
    let resolved = resolve(
        Section::Llm,
        &input(&base, "sk-stream-secret", "deepseek-reasoner"),
    )
    .unwrap()
    .unwrap();
    // 同上：先建好共享客户端，计时只量流式提前结束
    client().unwrap();
    let result = test_section(&resolved);
    assert!(result.ok, "{result:?}");
    assert!(
        result.elapsed_ms < 2_000,
        "应在首包 tool_calls 到达时立即结束，实际耗时 {} ms",
        result.elapsed_ms
    );
    assert!(
        !serde_json::to_string(&result)
            .unwrap()
            .contains("sk-stream-secret")
    );

    // SSE 流内返回 error 事件时按失败报告且脱敏
    let sse_err = b"data: {\"error\":{\"message\":\"Rate limit exceeded for sk-stream-secret\"}}\n\ndata: [DONE]\n\n";
    let (err_base, _rx) = serve_once(
        "HTTP/1.1 200 OK",
        "Content-Type: text/event-stream\r\n",
        sse_err.to_vec(),
    );
    let err_resolved = resolve(
        Section::Llm,
        &input(&format!("{err_base}/v1"), "sk-stream-secret", "m"),
    )
    .unwrap()
    .unwrap();
    let err_res = test_section(&err_resolved);
    assert!(!err_res.ok, "{err_res:?}");
    assert!(
        err_res.detail.contains("Rate limit exceeded"),
        "{err_res:?}"
    );
    assert!(!err_res.detail.contains("sk-stream-secret"));

    // Jev Decisions 探针：校验 noul 响应且绝不泄露密钥
    let (jev_ok_url, _rx) = serve_once(
        "HTTP/1.1 200 OK",
        "Content-Type: application/json\r\n",
        br#"{"answers":{"probe":{"type":"noul","noul":0.92}}}"#.to_vec(),
    );
    let jev_ok = test_jev_decisions(
        &format!("{jev_ok_url}/api/alpha/decisions"),
        "sk-jev-secret",
        "typesafe/jev-1.14",
    );
    assert_eq!(jev_ok["ok"], true, "{jev_ok}");
    assert!(!jev_ok.to_string().contains("sk-jev-secret"));

    let (jev_err_url, _rx) = serve_once(
        "HTTP/1.1 401 Unauthorized",
        "Content-Type: application/json\r\n",
        br#"{"error":{"message":"Invalid key sk-jev-secret"}}"#.to_vec(),
    );
    let jev_err = test_jev_decisions(
        &format!("{jev_err_url}/api/alpha/decisions"),
        "sk-jev-secret",
        "typesafe/jev-1.14",
    );
    assert_eq!(jev_err["ok"], false);
    assert!(!jev_err.to_string().contains("sk-jev-secret"));
}
#[test]
fn truncation_redacts_before_slicing_and_openrouter_origin_is_exact() {
    // 160 字符截断点恰好落在测试密钥内部时，必须在截断前完成脱敏，绝不泄露前半截密钥片段
    let boundary_secret = format!("firsthalf_{}_secondhalf", "a".repeat(14));
    let prefix = "Upstream gateway rejected request with diagnostic context: ".to_owned()
        + &"x".repeat(80)
        + " Invalid key ";
    assert!(prefix.chars().count() < 155 && prefix.chars().count() + boundary_secret.len() > 168);
    let body =
        serde_json::json!({"error": {"message": format!("{prefix}{boundary_secret}")}}).to_string();
    let (trunc_url, _rx) = serve_once(
        "HTTP/1.1 401 Unauthorized",
        "Content-Type: application/json\r\n",
        body.into_bytes(),
    );
    let trunc_err = test_jev_decisions(
        &format!("{trunc_url}/api/alpha/decisions"),
        &boundary_secret,
        "typesafe/jev-1.14",
    );
    let trunc_str = trunc_err.to_string();
    assert!(
        !trunc_str.contains("firsthalf_"),
        "密钥前缀片段不得因截断泄漏: {trunc_str}"
    );
    assert!(
        !trunc_str.contains("_secondhalf"),
        "密钥后段不得泄漏: {trunc_str}"
    );

    // HTTP 200 SSE 流内错误在 160 字符边界截断前同样须传入当前密钥脱敏，不得回显密钥前缀
    let sse_line = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({"error": {"message": format!("{prefix}{boundary_secret}")}})
    );
    let (sse_trunc_base, _rx) = serve_once(
        "HTTP/1.1 200 OK",
        "Content-Type: text/event-stream\r\n",
        sse_line.into_bytes(),
    );
    let sse_resolved = resolve(
        Section::Llm,
        &input(&format!("{sse_trunc_base}/v1"), &boundary_secret, "m"),
    )
    .unwrap()
    .unwrap();
    let sse_res = test_section(&sse_resolved);
    assert!(!sse_res.ok, "{sse_res:?}");
    assert!(
        !sse_res.detail.contains("firsthalf_"),
        "SSE 流内错误不得泄露密钥前缀: {:?}",
        sse_res.detail
    );
    assert!(
        !sse_res.detail.contains("_secondhalf"),
        "SSE 流内错误不得泄露密钥后段: {:?}",
        sse_res.detail
    );

    // OpenRouter origin 严格校验：拒绝伪后缀域名、userinfo、http、非标端口及路径/query 伪装
    assert!(is_openrouter_https_url("https://openrouter.ai/api/v1"));
    assert!(is_openrouter_https_url(
        "https://OPENROUTER.AI:443/api/v1/chat/completions"
    ));
    for bad in [
        "https://openrouter.ai.example/v1",
        "https://evil-openrouter.ai/v1",
        "https://sub.openrouter.ai/v1",
        "http://openrouter.ai/api/v1",
        "https://openrouter.ai:8443/api/v1",
        "https://user:pass@openrouter.ai/api/v1",
        "https://example.com/v1?redirect=https://openrouter.ai",
        "https://example.com/openrouter.ai/v1",
    ] {
        assert!(!is_openrouter_https_url(bad), "{bad} must be rejected");
    }
}

/// 本机 SSE 服务：按顺序写出各段（每段之间停 `gap_ms`），最后停 `tail_ms` 再结束，模拟慢速流。
fn serve_sse(chunks: Vec<String>, gap_ms: u64, tail_ms: u64) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut buf = [0u8; 8192];
        let _ = stream.read(&mut buf);
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        );
        for chunk in chunks {
            let _ = stream.write_all(format!("data: {chunk}\n\n").as_bytes());
            let _ = stream.flush();
            std::thread::sleep(Duration::from_millis(gap_ms));
        }
        std::thread::sleep(Duration::from_millis(tail_ms));
        let _ = stream.write_all(b"data: [DONE]\n\n");
    });
    format!("http://127.0.0.1:{port}/v1")
}

fn delta(node: serde_json::Value) -> String {
    serde_json::json!({"choices": [{"delta": node}]}).to_string()
}

fn tool_call_chunk() -> String {
    delta(
        serde_json::json!({"tool_calls": [{"index": 0, "id": "c1", "type": "function", "function": {"name": "get_time", "arguments": ""}}]}),
    )
}

/// n73：测试结果拆开显示首次响应 / 思考 / 工具调用耗时；检测到先思考时提示每轮都会多等。
#[test]
fn llm_probe_reports_thinking_time_and_hint() {
    let base = serve_sse(
        vec![
            delta(serde_json::json!({"reasoning_content": "先想一想"})),
            delta(serde_json::json!({"reasoning_content": "再想一想"})),
            tool_call_chunk(),
        ],
        300,
        0,
    );
    let resolved = resolve(Section::Llm, &input(&base, "", "qwen3"))
        .unwrap()
        .unwrap();
    let result = test_section(&resolved);
    assert!(result.ok, "{result:?}");
    assert!(result.detail.contains("首次响应"), "{}", result.detail);
    assert!(result.detail.contains("先思考约"), "{}", result.detail);
    assert!(result.detail.contains("工具调用"), "{}", result.detail);
    assert!(result.detail.contains("思考型模型"), "{}", result.detail);
    assert_eq!(result.thinking_off, None);

    // 不思考的模型：只有首次响应与工具调用，不出现思考提示
    let base = serve_sse(vec![tool_call_chunk()], 0, 0);
    let resolved = resolve(Section::Llm, &input(&base, "", "fast"))
        .unwrap()
        .unwrap();
    let result = test_section(&resolved);
    assert!(
        result.ok && !result.detail.contains("思考"),
        "{}",
        result.detail
    );
}

/// 模型直接回文字、迟迟不调工具：读够几十个字就判定，不等整段回答（服务端故意再拖 5 秒）。
#[test]
fn llm_probe_stops_early_when_model_answers_without_tool() {
    let base = serve_sse(
        vec![
            delta(
                serde_json::json!({"content": "现在是下午三点整，我无法调用工具，但可以直接告诉你大概的时间。"}),
            ),
            delta(
                serde_json::json!({"content": "如果需要更准确的时间，请查看设备上的时钟或者联网同步一下系统时间。"}),
            ),
        ],
        10,
        5_000,
    );
    let resolved = resolve(Section::Llm, &input(&base, "", "chatty"))
        .unwrap()
        .unwrap();
    // 计时只量流式提前结束：先建好共享客户端。nextest 每个测试独立进程，首次建客户端要读系统根证书，
    // 多进程并发时可达数秒，会被算进 elapsed_ms。
    client().unwrap();
    let result = test_section(&resolved);
    assert!(!result.ok);
    assert!(
        result.detail.contains("没有返回工具调用"),
        "{}",
        result.detail
    );
    assert!(
        result.elapsed_ms < 2_000,
        "应提前判定，实际 {} ms",
        result.elapsed_ms
    );

    // `<think>` 包裹在正文里的推理不算作答：后面照常等到工具调用
    let thinking = "思".repeat(80);
    let base = serve_sse(
        vec![
            delta(serde_json::json!({"content": format!("<think>{thinking}")})),
            delta(serde_json::json!({"content": "</think>"})),
            tool_call_chunk(),
        ],
        10,
        0,
    );
    let resolved = resolve(Section::Llm, &input(&base, "", "think-tag"))
        .unwrap()
        .unwrap();
    let result = test_section(&resolved);
    assert!(result.ok, "{result:?}");
    assert!(result.detail.contains("先思考约"), "{}", result.detail);
}

/// 快速回答：带上关闭思考参数；服务返回 400 时去掉参数重测，结果标记 `unsupported`。
#[test]
fn llm_thinking_off_param_is_sent_and_dropped_when_rejected() {
    use std::io::{Read, Write};
    let off = serde_json::json!({"enable_thinking": false})
        .as_object()
        .cloned()
        .unwrap();

    let (base, received) = serve_once(
        "HTTP/1.1 200 OK",
        "Content-Type: text/event-stream\r\n",
        format!("data: {}\n\ndata: [DONE]\n\n", tool_call_chunk()).into_bytes(),
    );
    let resolved = resolve(Section::Llm, &input(&format!("{base}/v1"), "", "qwen3"))
        .unwrap()
        .unwrap();
    let result = test_section_with(&resolved, Some(&off));
    assert!(result.ok, "{result:?}");
    assert_eq!(result.thinking_off.as_deref(), Some("applied"));
    let body: serde_json::Value = serde_json::from_slice(&received.recv().unwrap().body).unwrap();
    assert_eq!(body["enable_thinking"], false);

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let tool = tool_call_chunk();
    std::thread::spawn(move || {
        for attempt in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buffer).to_string();
                if let Some(pos) = text.find("\r\n\r\n") {
                    let length = text[..pos]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if buffer.len() >= pos + 4 + length {
                        let _ = tx.send(
                            String::from_utf8_lossy(&buffer[pos + 4..pos + 4 + length]).to_string(),
                        );
                        break;
                    }
                }
            }
            let reply = if attempt == 0 {
                let body = r#"{"error":{"message":"unknown field enable_thinking"}}"#;
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            } else {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {tool}\n\ndata: [DONE]\n\n"
                )
            };
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    let resolved = resolve(
        Section::Llm,
        &input(&format!("http://127.0.0.1:{port}/v1"), "", "qwen3"),
    )
    .unwrap()
    .unwrap();
    let result = test_section_with(&resolved, Some(&off));
    assert!(result.ok, "{result:?}");
    assert_eq!(result.thinking_off.as_deref(), Some("unsupported"));
    assert!(
        result.detail.contains("不认关闭思考参数"),
        "{}",
        result.detail
    );
    assert!(
        rx.recv().unwrap().contains("enable_thinking"),
        "第一次带参数"
    );
    assert!(
        !rx.recv().unwrap().contains("enable_thinking"),
        "重测去掉参数"
    );
}

#[test]
fn llm_probe_switches_to_max_completion_tokens_when_max_tokens_is_rejected() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel::<serde_json::Value>();
    let tool = tool_call_chunk();
    std::thread::spawn(move || {
        for attempt in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buffer).to_string();
                if let Some(pos) = text.find("\r\n\r\n") {
                    let length = text[..pos]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if buffer.len() >= pos + 4 + length {
                        let parsed =
                            serde_json::from_slice(&buffer[pos + 4..pos + 4 + length]).unwrap();
                        let _ = tx.send(parsed);
                        break;
                    }
                }
            }
            let reply = if attempt == 0 {
                let body = r#"{"error":{"message":"Unsupported parameter: 'max_tokens' is not supported. Use 'max_completion_tokens' instead."}}"#;
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            } else {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {tool}\n\ndata: [DONE]\n\n"
                )
            };
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    let resolved = resolve(
        Section::Llm,
        &input(&format!("http://127.0.0.1:{port}/v1"), "", "gpt-5.2-relay"),
    )
    .unwrap()
    .unwrap();
    let result = test_section_with(&resolved, None);
    assert!(result.ok, "{result:?}");
    let first = rx.recv().unwrap();
    let second = rx.recv().unwrap();
    assert_eq!(first["max_tokens"], 512);
    assert!(first.get("max_completion_tokens").is_none());
    assert!(second.get("max_tokens").is_none());
    assert_eq!(second["max_completion_tokens"], 512);
}

#[test]
fn llm_probe_retry_stream_error_does_not_mark_thinking_off_unsupported() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for attempt in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let reply = if attempt == 0 {
                let body = r#"{"error":{"message":"unknown parameter enable_thinking"}}"#;
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            } else {
                let body = r#"{"error":{"message":"rate limit exceeded"}}"#;
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            };
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    let off = serde_json::json!({"enable_thinking": false})
        .as_object()
        .cloned()
        .unwrap();
    let resolved = resolve(
        Section::Llm,
        &input(&format!("http://127.0.0.1:{port}/v1"), "", "qwen-test"),
    )
    .unwrap()
    .unwrap();
    let result = test_section_with(&resolved, Some(&off));
    assert!(!result.ok, "{result:?}");
    assert_eq!(
        result.thinking_off, None,
        "重试返回 HTTP 200 流式报错时绝不得标记 thinking_off=unsupported 污染全局缓存"
    );
}

#[test]
fn llm_probe_empty_delta_and_unrelated_400_do_not_mark_thinking_off_unsupported() {
    use std::io::{Read, Write};
    let off = serde_json::json!({"enable_thinking": false})
        .as_object()
        .cloned()
        .unwrap();

    // 1) 400 拒关思考后重试返回空 delta（仅 role: assistant）+ [DONE]：answer_chars == 0 不得标 unsupported
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for attempt in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let reply = if attempt == 0 {
                let body = r#"{"error":{"message":"unknown parameter enable_thinking"}}"#;
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            } else {
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\ndata: [DONE]\n\n".to_owned()
            };
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    let resolved = resolve(
        Section::Llm,
        &input(&format!("http://127.0.0.1:{port}/v1"), "", "empty-delta"),
    )
    .unwrap()
    .unwrap();
    let res = test_section_with(&resolved, Some(&off));
    assert_eq!(
        res.thinking_off, None,
        "空 delta SSE 不得标记 thinking_off=unsupported: {res:?}"
    );

    // 2) 泛化/无关 400（风控/额度）仍按既有 PR-02 语义去参重试 1 次，但不标记 unsupported
    let listener_bad = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let bad_port = listener_bad.local_addr().unwrap().port();
    let (bad_tx, bad_rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for attempt in 0..2 {
            let (mut stream, _) = listener_bad.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let _ = bad_tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
            let reply = if attempt == 0 {
                let body = r#"{"error":{"message":"content moderation failed"}}"#;
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            } else {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {}\n\ndata: [DONE]\n\n",
                    tool_call_chunk()
                )
            };
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    let resolved_bad = resolve(
        Section::Llm,
        &input(&format!("http://127.0.0.1:{bad_port}/v1"), "", "mod-fail"),
    )
    .unwrap()
    .unwrap();
    let res_bad = test_section_with(&resolved_bad, Some(&off));
    assert!(res_bad.ok, "无关 400 去参重试成功后应返回成功: {res_bad:?}");
    assert_eq!(
        res_bad.thinking_off, None,
        "非明确拒关思考的 400 即使重试成功也不得标记 unsupported"
    );
    assert!(bad_rx.recv().unwrap().contains("enable_thinking"));
    assert!(!bad_rx.recv().unwrap().contains("enable_thinking"));
}

#[test]
fn send_error_prefers_connect_failure_over_timeout_and_drops_the_old_15s_text() {
    assert_eq!(describe_send_error_kind(true, true), "无法连接到该地址");
    assert_eq!(describe_send_error_kind(false, true), "请求超时");
    assert!(!describe_send_error_kind(false, true).contains("15 秒"));
}

#[test]
fn probe_llm_slot_accepts_a_tool_call_and_warns_when_only_text_comes_back() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn once(body: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 8192];
            let _ = stream.read(&mut buf);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        });
        format!("http://127.0.0.1:{port}/v1/chat/completions")
    }

    let tool = once(
        b"data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_time\",\"arguments\":\"\"}}]}}]}\n\n",
    );
    let hit = probe_llm_slot(
        &tool,
        "sk-probe",
        "m",
        Duration::from_secs(3),
        Duration::from_secs(1),
    )
    .expect("tool");
    assert_eq!(hit.message, "模型可用");
    assert!(hit.warning.is_none(), "{hit:?}");
    assert!(!format!("{hit:?}").contains("sk-probe"));

    let text = once(b"data: {\"choices\":[{\"delta\":{\"content\":\"\xe4\xbd\xa0\xe5\xa5\xbd\"}}]}\n\ndata: [DONE]\n\n");
    let hit = probe_llm_slot(
        &text,
        "",
        "m",
        Duration::from_secs(3),
        Duration::from_secs(1),
    )
    .expect("text");
    assert_eq!(hit.message, "模型可用");
    assert!(
        hit.warning
            .as_deref()
            .is_some_and(|warning| warning.contains("未触发工具调用")),
        "{hit:?}"
    );
}

#[test]
fn probe_llm_slot_timeout_sends_one_request_and_does_not_say_15_seconds() {
    use std::io::Read;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_thread = Arc::clone(&hits);
    std::thread::spawn(move || {
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            hits_thread.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    let url = format!("http://127.0.0.1:{port}/v1/chat/completions");
    let err = probe_llm_slot(
        &url,
        "sk-probe",
        "m",
        Duration::from_millis(300),
        Duration::from_millis(200),
    )
    .expect_err("timeout");
    let message = err.1;
    assert!(
        message.contains("请求超时") || message.contains("连接超时"),
        "{message}"
    );
    assert!(!message.contains("15 秒"), "{message}");
    assert!(!message.contains("sk-probe"), "{message}");
    assert_eq!(hits.load(Ordering::SeqCst), 1, "超时不得重发");
}

#[test]
fn llm_probe_body_matches_daily_thinking_off_and_gpt5_token_field() {
    let dash = llm_probe_body(
        "qwen-plus",
        false,
        moss_ai_protocol::dialect::thinking_off_params_pure(
            "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
            "qwen-plus",
        )
        .as_ref(),
    );
    assert_eq!(dash["enable_thinking"], false);
    assert_eq!(dash["max_tokens"], 512);
    assert!(dash.get("max_completion_tokens").is_none());

    let openai = "https://api.openai.com/v1/chat/completions";
    let gpt = llm_probe_body(
        "gpt-5",
        moss_ai_protocol::dialect::prefers_max_completion_tokens_pure(openai, "gpt-5"),
        moss_ai_protocol::dialect::thinking_off_params_pure(openai, "gpt-5").as_ref(),
    );
    assert_eq!(gpt["max_completion_tokens"], 512);
    assert!(gpt.get("max_tokens").is_none());
    assert_eq!(gpt["reasoning_effort"], "minimal");
    assert_eq!(gpt["stream"], true);
}

#[test]
fn probe_llm_slot_passes_reasoning_only_and_rejects_an_empty_reply() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn once(body: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 8192];
            let _ = stream.read(&mut buf);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        });
        format!("http://127.0.0.1:{port}/v1/chat/completions")
    }

    let reasoning = once(
        b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"\\u60f3\\u4e86\\u60f3\"}}]}\n\ndata: [DONE]\n\n",
    );
    let hit = probe_llm_slot(
        &reasoning,
        "sk-probe",
        "m",
        Duration::from_secs(3),
        Duration::from_secs(1),
    )
    .expect("reasoning");
    assert_eq!(hit.message, "模型可用");
    assert_eq!(
        hit.warning.as_deref(),
        Some("通了，但思考占满输出（日常建议换轻量非思考模型）")
    );

    let empty = once(b"data: {\"choices\":[{\"delta\":{}}]}\n\ndata: [DONE]\n\n");
    let err = probe_llm_slot(
        &empty,
        "",
        "m",
        Duration::from_secs(3),
        Duration::from_secs(1),
    )
    .expect_err("empty");
    assert!(err.1.contains("没有返回正文"), "{}", err.1);
}

#[test]
fn probe_llm_slot_retries_max_tokens_once_and_never_retries_status_or_loopback_thinking() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn serve(replies: Vec<(u16, &'static str)>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = Arc::clone(&seen);
        std::thread::spawn(move || {
            for (status, body) in replies {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end = loop {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break 0;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                if header_end > 0 {
                    let head = String::from_utf8_lossy(&buf[..header_end]);
                    let len = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    while buf.len() < header_end + len {
                        let n = stream.read(&mut tmp).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    if buf.len() >= header_end + len {
                        seen_thread.lock().unwrap().push(
                            String::from_utf8_lossy(&buf[header_end..header_end + len])
                                .into_owned(),
                        );
                    }
                }
                let reason = match status {
                    200 => "OK",
                    400 => "Bad Request",
                    429 => "Too Many Requests",
                    _ => "Internal Server Error",
                };
                let content_type = if status == 200 {
                    "text/event-stream"
                } else {
                    "application/json"
                };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
        });
        (format!("http://127.0.0.1:{port}/v1/chat/completions"), seen)
    }

    let tool = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_time\",\"arguments\":\"\"}}]}}]}\n\n";
    let (url, seen) = serve(vec![
        (
            400,
            r#"{"error":{"message":"max_tokens is not supported, use max_completion_tokens"}}"#,
        ),
        (200, tool),
    ]);
    let hit = probe_llm_slot(
        &url,
        "sk-probe",
        "m",
        Duration::from_secs(3),
        Duration::from_secs(1),
    )
    .expect("retry");
    assert_eq!(hit.message, "模型可用");
    let bodies = seen.lock().unwrap();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[0].contains("\"max_tokens\""));
    assert!(bodies[1].contains("\"max_completion_tokens\""));
    assert!(!bodies[1].contains("\"max_tokens\""));
    drop(bodies);

    let (url, seen) = serve(vec![(
        400,
        r#"{"error":{"message":"enable_thinking is unsupported"}}"#,
    )]);
    let err = probe_llm_slot(
        &url,
        "",
        "m",
        Duration::from_secs(3),
        Duration::from_secs(1),
    )
    .expect_err("thinking");
    assert_eq!(err.0, Some(400));
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "回环没有关思考参数，不得重发"
    );

    for status in [429u16, 500] {
        let (url, seen) = serve(vec![(status, r#"{"error":{"message":"later"}}"#)]);
        let err = probe_llm_slot(
            &url,
            "sk-probe",
            "m",
            Duration::from_secs(3),
            Duration::from_secs(1),
        )
        .expect_err("status");
        assert_eq!(err.0, Some(status));
        assert!(!err.1.contains("sk-probe"), "{}", err.1);
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(seen.lock().unwrap().len(), 1, "{status} 不得重发");
    }
}

#[test]
fn probe_llm_slot_structured_classifies_stream_read_timeout_as_timeout() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            let _ = stream.flush();
            std::thread::sleep(Duration::from_millis(600));
        }
    });

    let err = probe_llm_slot_structured(
        &format!("http://{addr}/v1/chat/completions"),
        "",
        "slow-stream-model",
        Duration::from_millis(180),
        Duration::from_millis(150),
    )
    .expect_err("读流超时应返回错误");
    assert_eq!(
        err.kind,
        LlmSlotProbeErrorKind::Timeout,
        "读流超时必须归类为 Timeout，实际：{err:?}"
    );
    let _ = handle.join();
}

#[test]
fn probe_llm_slot_structured_cancellable_stops_before_400_retry() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_bg = cancel.clone();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = hits.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        if let Some(mut stream) = listener.incoming().flatten().next() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            hits_bg.fetch_add(1, Ordering::SeqCst);
            // 收到第 1 次 400 响应前模拟取消置位，验证绝不再发改参重试的第 2 次请求
            cancel_bg.store(true, Ordering::Release);
            let body = br#"{"error":{"message":"max_tokens is not supported, use max_completion_tokens"}}"#;
            let resp = format!(
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(body);
        }
    });

    let err = probe_llm_slot_structured_cancellable(
        &format!("http://{addr}/v1/chat/completions"),
        "",
        "retry-cancel-model",
        Duration::from_secs(3),
        Duration::from_secs(1),
        Some(&cancel),
    )
    .expect_err("取消后应立即中止");
    assert_eq!(err.kind, LlmSlotProbeErrorKind::Cancelled, "{err:?}");
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "取消后 400/422 绝不能发第二次改参请求"
    );
    let _ = handle.join();
}

#[test]
fn probe_llm_slot_reuses_keepalive_connection_without_caching_api_key() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_bg = accepts.clone();
    let auth_headers = Arc::new(Mutex::new(Vec::<String>::new()));
    let auth_bg = auth_headers.clone();

    let server = std::thread::spawn(move || {
        let sse_body = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_time\",\"arguments\":\"{}\"}}]}}]}\n\n",
            "data: [DONE]\n\n"
        );
        let mut total_handled = 0usize;
        while total_handled < 2 {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            accepts_bg.fetch_add(1, Ordering::SeqCst);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            while total_handled < 2 {
                let Some(header_end) = (loop {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(pos + 4);
                    }
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break None;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }) else {
                    break;
                };
                let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                let content_len = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                let auth = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("authorization")
                            .then(|| value.trim().to_owned())
                    })
                    .unwrap_or_default();
                auth_bg.lock().unwrap().push(auth);
                while buf.len() < header_end + content_len {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                buf.drain(..header_end + content_len);
                total_handled += 1;
                let conn_hdr = if total_handled == 1 {
                    "keep-alive"
                } else {
                    "close"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: {conn_hdr}\r\n\r\n{sse_body}",
                    sse_body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        }
    });

    let url = format!("http://{addr}/v1/chat/completions");
    let first = probe_llm_slot(
        &url,
        "sk-reuse-key-1",
        "fast-model",
        Duration::from_secs(3),
        Duration::from_secs(1),
    )
    .expect("第 1 次探针应成功");
    // 给 reqwest::blocking 后台 tokio 线程短暂时间将已排空的 Keep-Alive 连接归还连接池。
    std::thread::sleep(Duration::from_millis(20));
    let second = probe_llm_slot(
        &url,
        "sk-reuse-key-2",
        "fast-model",
        Duration::from_secs(3),
        Duration::from_secs(1),
    )
    .expect("第 2 次探针应成功");
    server.join().unwrap();

    assert_eq!(first.message, "模型可用");
    assert_eq!(second.message, "模型可用");
    assert_eq!(
        accepts.load(Ordering::SeqCst),
        1,
        "连续两次单槽大模型探针必须复用同一条 Keep-Alive TCP 连接"
    );
    assert_eq!(
        *auth_headers.lock().unwrap(),
        vec!["Bearer sk-reuse-key-1", "Bearer sk-reuse-key-2"],
        "连接池绝不得缓存密钥，每次请求必须携带各自最新 Authorization"
    );
}
