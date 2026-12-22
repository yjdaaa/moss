use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use image::{GrayImage, Luma};
use laser_contracts::CallerContext;
use serde_json::{Value, json};

use super::test_loopback_settings;
use crate::ApiService;

const DESKTOP: CallerContext = CallerContext::Desktop;

fn lan(id: &str) -> CallerContext {
    CallerContext::Lan {
        pairing_id: id.into(),
    }
}

fn service_with_db(dir: &tempfile::TempDir) -> ApiService {
    let db = laser_runtime::RuntimeDb::open(dir.path().join("runtime.db")).expect("open db");
    let mut svc = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(dir.path().to_path_buf())
    .with_runtime_db(Arc::new(Mutex::new(db)));
    svc.draw_ai_poll_interval_override_ms = Some(20);
    svc
}

fn sample_png_bytes(size: u32, shade: u8) -> Vec<u8> {
    let mut img = GrayImage::from_pixel(size, size, Luma([255]));
    for y in (size / 4)..(size * 3 / 4) {
        for x in (size / 4)..(size * 3 / 4) {
            img.put_pixel(x, y, Luma([shade]));
        }
    }
    let mut cursor = std::io::Cursor::new(Vec::new());
    img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
    cursor.into_inner()
}

fn sample_png_b64(size: u32, shade: u8) -> String {
    base64::engine::general_purpose::STANDARD.encode(sample_png_bytes(size, shade))
}

fn sample_png_data_url(size: u32, shade: u8) -> String {
    format!("data:image/png;base64,{}", sample_png_b64(size, shade))
}

#[derive(Clone, Debug)]
pub(super) struct CapturedReq {
    pub(super) method: String,
    pub(super) path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl CapturedReq {
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub(super) fn body(&self) -> &str {
        &self.body
    }
}

pub(super) struct StubHttpServer {
    pub(super) base_url: String,
    requests: Arc<Mutex<Vec<CapturedReq>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for StubHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl StubHttpServer {
    pub(super) fn start<F>(handler: F) -> Self
    where
        F: Fn(&CapturedReq) -> (u16, String, Vec<u8>, Duration) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub");
        listener.set_nonblocking(true).expect("nonblocking");
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let reqs_clone = Arc::clone(&requests);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop);
        let handler = Arc::new(handler);

        std::thread::spawn(move || {
            while !stop_clone.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let reqs = Arc::clone(&reqs_clone);
                        let h = Arc::clone(&handler);
                        std::thread::spawn(move || {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                            let Some(req) = read_raw_request(&mut stream) else {
                                return;
                            };
                            reqs.lock().unwrap().push(req.clone());
                            let (status, content_type, body, delay) = h(&req);
                            if !delay.is_zero() {
                                let step = Duration::from_millis(20);
                                let started = Instant::now();
                                while started.elapsed() < delay {
                                    // 对端取消或断开时提前结束模拟慢响应，避免孤儿线程
                                    if crate::server::is_tcp_peer_closed(&stream) {
                                        return;
                                    }
                                    std::thread::sleep(step);
                                }
                            }
                            let reason = match status {
                                200 => "OK",
                                400 => "Bad Request",
                                401 => "Unauthorized",
                                404 => "Not Found",
                                500 => "Internal Server Error",
                                502 => "Bad Gateway",
                                _ => "HTTP",
                            };
                            let head = format!(
                                "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(head.as_bytes());
                            let _ = stream.write_all(&body);
                            let _ = stream.flush();
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base_url: format!("http://127.0.0.1:{port}"),
            requests,
            stop,
        }
    }

    pub(super) fn captured(&self) -> Vec<CapturedReq> {
        self.requests.lock().unwrap().clone()
    }
}

fn read_raw_request(stream: &mut TcpStream) -> Option<CapturedReq> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end;
    loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            head_end = pos;
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let path = parts.next().unwrap_or("").to_owned();
    let mut headers = Vec::new();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_owned();
            let val = v.trim().to_owned();
            if key.eq_ignore_ascii_case("content-length") {
                content_len = val.parse().unwrap_or(0);
            }
            headers.push((key, val));
        }
    }
    let body_start = head_end + 4;
    while buf.len() < body_start + content_len {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let end = (body_start + content_len).min(buf.len());
    let body = String::from_utf8_lossy(&buf[body_start..end]).into_owned();
    Some(CapturedReq {
        method,
        path,
        headers,
        body,
    })
}

fn create_provider_and_bind(
    service: &ApiService,
    name: &str,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    slot: &str,
    model_id: &str,
    extras: Value,
) -> (String, Value, u64) {
    let (_, list_body) = service.dispatch_json("GET", "/api/ai/providers", &Value::Null, DESKTOP);
    let rev = list_body["result"]["registry_revision"]
        .as_u64()
        .unwrap_or(0);
    let (status, created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": name,
            "protocol": protocol,
            "base_url": base_url,
            "key_requirement": "required",
            "api_key": api_key,
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(status, 200, "create provider {name}: {created}");
    let prov = created["result"]["data"].clone();
    let pid = prov["id"].as_str().expect("provider id").to_owned();
    let scope = prov["binding_scope"].clone();
    let rev2 = created["result"]["registry_revision"].as_u64().unwrap();

    let (bind_status, bound) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/slots/{slot}"),
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": pid,
                "model_id": model_id,
                "expected_binding_scope": scope,
                "extras": extras,
            },
            "expected_registry_revision": rev2,
        }),
        DESKTOP,
    );
    assert_eq!(bind_status, 200, "bind slot {slot}: {bound}");
    let rev3 = bound["result"]["registry_revision"].as_u64().unwrap();
    (pid, scope, rev3)
}

fn send_raw_tcp_http(port: u16, raw_req: &str) -> (u16, Value) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect tcp");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    stream.write_all(raw_req.as_bytes()).expect("write req");
    stream.flush().expect("flush");
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http response separator");
    let head = String::from_utf8_lossy(&raw[..sep]);
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(500);
    let body = serde_json::from_slice(&raw[sep + 4..]).unwrap_or(Value::Null);
    (status, body)
}

fn build_post_http(path: &str, body: &Value, desktop_session: Option<&str>) -> String {
    let payload = serde_json::to_string(body).unwrap();
    let sess = desktop_session
        .map(|tok| format!("X-Moss-Desktop-Session: {tok}\r\n"))
        .unwrap_or_default();
    format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n{sess}Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    )
}

#[test]
fn chat_multimodal_openrouter_inline_only_and_compat_structured_url_no_cross_protocol_retry() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_with_db(&dir);

    let png_data_url = sample_png_data_url(64, 24);
    let png_raw = sample_png_bytes(64, 40);
    let mode = Arc::new(Mutex::new("inline".to_owned()));
    let download_hits = Arc::new(AtomicUsize::new(0));
    let admin_hits = Arc::new(AtomicUsize::new(0));
    let mode_clone = Arc::clone(&mode);
    let dl_clone = Arc::clone(&download_hits);
    let admin_clone = Arc::clone(&admin_hits);

    let stub = StubHttpServer::start(move |req| {
        if req.path.starts_with("/files/gen.png") {
            dl_clone.fetch_add(1, Ordering::SeqCst);
            return (200, "image/png".into(), png_raw.clone(), Duration::ZERO);
        }
        if req.path.starts_with("/admin/") {
            admin_clone.fetch_add(1, Ordering::SeqCst);
            return (200, "image/png".into(), png_raw.clone(), Duration::ZERO);
        }
        assert_eq!(req.path, "/v1/chat/completions", "must not retry /images");
        let parsed: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(parsed["modalities"], json!(["image", "text"]));
        let cur = mode_clone.lock().unwrap().clone();
        let reply = match cur.as_str() {
            "inline" => json!({
                "choices": [{
                    "message": {
                        "content": "",
                        "images": [{"image_url": {"url": png_data_url}}]
                    }
                }]
            }),
            "external_structured" => json!({
                "choices": [{
                    "message": {
                        "content": [{"type": "image_url", "image_url": {"url": format!("http://{}/files/gen.png", req.header("host").unwrap())}}]
                    }
                }]
            }),
            "disallowed_loopback_path" => json!({
                "choices": [{
                    "message": {
                        "content": [{"type": "image_url", "image_url": {"url": format!("http://{}/admin/x.png", req.header("host").unwrap())}}]
                    }
                }]
            }),
            "markdown_external" => json!({
                "choices": [{
                    "message": {
                        "content": format!("![out](http://{}/files/gen.png)", req.header("host").unwrap())
                    }
                }]
            }),
            _ => json!({"error": {"message": "upstream boom"}}),
        };
        (
            200,
            "application/json".into(),
            serde_json::to_vec(&reply).unwrap(),
            Duration::ZERO,
        )
    });

    // 1. OpenRouter + ChatMultimodal：内联成功，外链结构化与 Markdown 外链均被拦截且 0 次下载
    create_provider_and_bind(
        &service,
        "OR-ChatImg",
        "openrouter",
        &format!("{}/v1", stub.base_url),
        "test-or-key-p3",
        "draw_image",
        "google/gemini-2.5-flash-image",
        json!({"image_dialect": "chat_multimodal"}),
    );
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "line_art", "prompt": "一只猫"}),
        DESKTOP,
    );
    assert_eq!(s, 200, "openrouter chat multimodal inline: {b}");
    assert_eq!(b["result"]["output"]["kind"], "bitmap");

    *mode.lock().unwrap() = "external_structured".into();
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "line_art", "prompt": "一只狗"}),
        DESKTOP,
    );
    assert_eq!(s, 502, "openrouter must reject external url: {b}");
    assert_eq!(
        download_hits.load(Ordering::SeqCst),
        0,
        "OpenRouter 绝不拉取外部链接"
    );

    *mode.lock().unwrap() = "markdown_external".into();
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "line_art", "prompt": "一朵花"}),
        DESKTOP,
    );
    assert_eq!(s, 502, "markdown external url must be blocked: {b}");
    assert_eq!(download_hits.load(Ordering::SeqCst), 0);

    // 2. OpenAiCompat + ChatMultimodal：允许结构化外部链接（无鉴权下载），但 Markdown 外链仍拒且失败零跨协议重发
    let (pid_compat, scope_compat, rev_compat) = create_provider_and_bind(
        &service,
        "Compat-ChatImg",
        "openai_compat",
        &format!("{}/v1", stub.base_url),
        "test-compat-key-p3",
        "draw_image",
        "gemini-2.5-flash-image",
        json!({"image_dialect": "chat_multimodal"}),
    );
    *mode.lock().unwrap() = "external_structured".into();
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "灯塔"}),
        DESKTOP,
    );
    assert_eq!(s, 200, "compat structured url download: {b}");
    assert_eq!(download_hits.load(Ordering::SeqCst), 1);

    // 验证下载请求不携带 Authorization 头
    let dl_req = stub
        .captured()
        .into_iter()
        .find(|r| r.path == "/files/gen.png")
        .expect("download req");
    assert!(dl_req.header("authorization").is_none());

    // P1-B 回归：账本中非 local_gateway（如 openai_compat）指向回环地址时，同样必须强制同源静态路径白名单
    *mode.lock().unwrap() = "disallowed_loopback_path".into();
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "海港"}),
        DESKTOP,
    );
    assert_eq!(s, 502, "disallowed loopback path must fail 502: {b}");
    assert_eq!(b["detail"]["error_code"], "draw_ai_invalid_output");
    assert_eq!(
        admin_hits.load(Ordering::SeqCst),
        0,
        "非白名单同源回环路径绝不得发网"
    );

    // Markdown 外链在 compat 下默认同样关闭（0 次新增下载）
    *mode.lock().unwrap() = "markdown_external".into();
    let (s, _) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "山峰"}),
        DESKTOP,
    );
    assert_eq!(s, 502);
    assert_eq!(download_hits.load(Ordering::SeqCst), 1);

    // 单参考图改图走 ChatMultimodal（带 expected_target）
    *mode.lock().unwrap() = "inline".into();
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &json!({
            "image_data_url": sample_png_data_url(64, 30),
            "instruction": "把背景变干净",
            "size": {"width_mm": 60.0, "height_mm": 40.0},
            "expected_target": {
                "provider_id": pid_compat,
                "protocol": "openai_compat",
                "binding_scope": scope_compat,
                "registry_revision": rev_compat,
            }
        }),
        DESKTOP,
    );
    assert_eq!(s, 200, "compat chat multimodal edit: {b}");

    // 失败后严格 0 次跨协议重发（仅命中 /v1/chat/completions，从未命中 /images/generations）
    let before = stub.captured().len();
    *mode.lock().unwrap() = "fail".into();
    let (s, _) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "woodcut", "prompt": "森林"}),
        DESKTOP,
    );
    assert_eq!(s, 502);
    let after = stub.captured();
    assert_eq!(after.len() - before, 1, "失败后严禁跨协议重发");
    assert!(after.iter().all(|r| !r.path.contains("/images")));
}

#[test]
fn gemini_native_image_gen_edit_svg_parse_auth_header_thought_filter_and_safety() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_with_db(&dir);

    let thought_b64 = sample_png_b64(32, 200);
    let formal_b64 = sample_png_b64(64, 10);
    let behavior = Arc::new(Mutex::new("normal_image".to_owned()));
    let b_clone = Arc::clone(&behavior);

    let stub = StubHttpServer::start(move |req| {
        assert_eq!(
            req.header("x-goog-api-key"),
            Some("test-gem-key-p3"),
            "Gemini 必须通过 x-goog-api-key 头鉴权"
        );
        assert!(
            req.header("authorization").is_none(),
            "Gemini 不得携带 Bearer 头"
        );
        assert!(
            !req.path.contains("test-gem-key-p3") && !req.path.contains("key="),
            "Gemini URL 绝不能包含 API Key: {}",
            req.path
        );
        let parsed: Value = serde_json::from_str(&req.body).unwrap();
        let cur = b_clone.lock().unwrap().clone();
        let reply = match cur.as_str() {
            "normal_image" => {
                // 校验比例表不包含 1:2 或 9:21
                if let Some(ratio) = parsed
                    .pointer("/generationConfig/imageConfig/aspectRatio")
                    .and_then(Value::as_str)
                {
                    assert!(
                        !matches!(ratio, "1:2" | "9:21"),
                        "不得复用 OpenRouter 比例 {ratio}"
                    );
                }
                json!({
                    "candidates": [{
                        "finishReason": "STOP",
                        "content": {
                            "parts": [
                                {"thought": true, "inlineData": {"mimeType": "image/png", "data": thought_b64}},
                                {"inlineData": {"mimeType": "image/png", "data": formal_b64}}
                            ]
                        }
                    }]
                })
            }
            "safety_block" => json!({
                "candidates": [{
                    "finishReason": "IMAGE_SAFETY",
                    "content": {"parts": []}
                }]
            }),
            "svg_text" => {
                assert_eq!(
                    parsed.pointer("/generationConfig/responseModalities"),
                    Some(&json!(["TEXT"]))
                );
                json!({
                    "candidates": [{
                        "finishReason": "STOP",
                        "content": {
                            "parts": [
                                {"thought": true, "text": "<svg>ignore me</svg>"},
                                {"text": "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 100 50\"><rect x=\"5\" y=\"5\" width=\"90\" height=\"40\" fill=\"none\" stroke=\"#000\"/></svg>"}
                            ]
                        }
                    }]
                })
            }
            "parse_text" => json!({
                "candidates": [{
                    "finishReason": "STOP",
                    "content": {
                        "parts": [{"text": r#"{"route":"local","actions":[{"action":"scale_to_mm","width_mm":80}]}"#}]
                    }
                }]
            }),
            other if other.starts_with("custom_b64:") => {
                let raw_b64 = &other["custom_b64:".len()..];
                json!({
                    "candidates": [{
                        "finishReason": "STOP",
                        "content": {
                            "parts": [{"inlineData": {"mimeType": "image/png", "data": raw_b64}}]
                        }
                    }]
                })
            }
            _ => json!({"candidates": []}),
        };
        (
            200,
            "application/json".into(),
            serde_json::to_vec(&reply).unwrap(),
            Duration::ZERO,
        )
    });

    let (pid, scope, _) = create_provider_and_bind(
        &service,
        "Gemini-Native",
        "gemini_native",
        &stub.base_url,
        "test-gem-key-p3",
        "draw_image",
        "gemini-2.5-flash-image",
        json!({}),
    );

    // 绑定同一 Gemini 供应商到 draw_text
    let (_, list_body) = service.dispatch_json("GET", "/api/ai/providers", &Value::Null, DESKTOP);
    let rev = list_body["result"]["registry_revision"].as_u64().unwrap();
    let (bs, bound) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_text",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": pid,
                "model_id": "gemini-2.5-flash",
                "expected_binding_scope": scope,
            },
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(bs, 200, "bind draw_text gemini: {bound}");
    let rev_latest = bound["result"]["registry_revision"].as_u64().unwrap();

    // 1. 生图：跳过 thought: true（32x32），仅解码正式 64x64 图（craft_post 裁剪白边后内框 32+padding=36px，而非 thought 的 20px）
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "竹子"}),
        DESKTOP,
    );
    assert_eq!(s, 200, "gemini image gen: {b}");
    assert_eq!(b["result"]["output"]["width_px"], 36);

    // 2. 单参考图改图（2:1 宽图 → Gemini 不发 1:2 / 9:21）
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &json!({
            "image_data_url": sample_png_data_url(64, 30),
            "instruction": "加上圆框",
            "size": {"width_mm": 100.0, "height_mm": 40.0},
            "expected_target": {
                "provider_id": pid,
                "protocol": "gemini_native",
                "binding_scope": scope,
                "registry_revision": rev_latest,
            }
        }),
        DESKTOP,
    );
    assert_eq!(s, 200, "gemini image edit: {b}");

    // 3. 安全终止原因 IMAGE_SAFETY 明确拦截
    *behavior.lock().unwrap() = "safety_block".into();
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "测试拦截"}),
        DESKTOP,
    );
    assert_eq!(s, 502, "safety block: {b}");
    assert!(
        b["result"].as_str().unwrap_or("").contains("安全策略"),
        "{b}"
    );

    // 4. simple_svg 与 ai-parse-instruction 走 Gemini responseModalities: ["TEXT"]（跳过 thought 文本）
    *behavior.lock().unwrap() = "svg_text".into();
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "simple_svg", "prompt": "门牌"}),
        DESKTOP,
    );
    assert_eq!(s, 200, "gemini simple_svg: {b}");
    assert_eq!(b["result"]["output"]["kind"], "svg");
    assert!(
        !b["result"]["output"]["svg"]
            .as_str()
            .unwrap()
            .contains("ignore me")
    );

    *behavior.lock().unwrap() = "parse_text".into();
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-parse-instruction",
        &json!({
            "instruction": "缩到80mm宽",
            "is_bitmap": true,
            "current_width_mm": 50.0,
            "current_height_mm": 50.0,
            "surface_only_material": false,
        }),
        DESKTOP,
    );
    assert_eq!(s, 200, "gemini parse instruction: {b}");
    assert_eq!(b["result"]["route"], "local");

    // 5. 超大尺寸（4200x16 超过 decode_limited 4096 最大长边）被 laser-api 拒绝
    let huge_png_b64 = {
        let img = GrayImage::from_pixel(4200, 16, Luma([128]));
        let mut cur = std::io::Cursor::new(Vec::new());
        img.write_to(&mut cur, image::ImageFormat::Png).unwrap();
        base64::engine::general_purpose::STANDARD.encode(cur.into_inner())
    };
    *behavior.lock().unwrap() = format!("custom_b64:{huge_png_b64}");
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "超宽图"}),
        DESKTOP,
    );
    assert_eq!(
        s, 502,
        "oversized >4096px must be rejected by decode_limited: {b}"
    );
    assert_eq!(b["detail"]["error_code"], "draw_ai_invalid_output");
}

#[test]
fn dashscope_async_version_routing_and_assertion_a09_strict_single_submit() {
    let dir = tempfile::tempdir().unwrap();
    let mut service = service_with_db(&dir);
    service.draw_ai_timeout_override = Some(1);

    let png_raw = sample_png_bytes(64, 20);
    let scenario = Arc::new(Mutex::new("wan26_ok".to_owned()));
    let poll_calls = Arc::new(AtomicUsize::new(0));
    let submit_posts = Arc::new(AtomicUsize::new(0));
    let sc_clone = Arc::clone(&scenario);
    let poll_clone = Arc::clone(&poll_calls);
    let post_clone = Arc::clone(&submit_posts);

    let stub = StubHttpServer::start(move |req| {
        if req.path == "/files/wan.png" {
            let cur = sc_clone.lock().unwrap().clone();
            if cur == "a09_download_fail" {
                return (500, "text/plain".into(), b"err".to_vec(), Duration::ZERO);
            }
            return (200, "image/png".into(), png_raw.clone(), Duration::ZERO);
        }
        if req.method == "POST" {
            post_clone.fetch_add(1, Ordering::SeqCst);
            assert_eq!(
                req.header("x-dashscope-async"),
                Some("enable"),
                "异步提交必须带 X-DashScope-Async: enable"
            );
            let body: Value = serde_json::from_str(&req.body).unwrap();
            let cur = sc_clone.lock().unwrap().clone();
            if cur == "wan26_ok" || cur == "a09_poll_timeout" || cur == "a09_download_fail" {
                assert_eq!(
                    req.path,
                    "/api/v1/services/aigc/image-generation/generation"
                );
                assert_eq!(body.pointer("/parameters/size"), Some(&json!("1280*1280")));
                assert!(body.pointer("/input/messages").is_some());
            } else if cur == "wan25_ok" {
                assert_eq!(req.path, "/api/v1/services/aigc/text2image/image-synthesis");
                assert!(body.pointer("/input/prompt").is_some());
            } else if cur == "wan_edit_ok" {
                assert_eq!(
                    req.path,
                    "/api/v1/services/aigc/image2image/image-synthesis"
                );
                assert_eq!(
                    body.pointer("/input/function"),
                    Some(&json!("description_edit"))
                );
            }
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(
                    &json!({"output": {"task_id": "task_ok_123", "task_status": "PENDING"}}),
                )
                .unwrap(),
                Duration::ZERO,
            );
        }
        // GET /api/v1/tasks/task_ok_123
        assert_eq!(req.path, "/api/v1/tasks/task_ok_123");
        let n = poll_clone.fetch_add(1, Ordering::SeqCst);
        let cur = sc_clone.lock().unwrap().clone();
        let host = req.header("host").unwrap();
        let img_url = format!("http://{host}/files/wan.png");
        match cur.as_str() {
            "wan26_ok" => {
                if n == 0 {
                    (
                        200,
                        "application/json".into(),
                        serde_json::to_vec(&json!({"output": {"task_id": "task_ok_123", "task_status": "RUNNING"}})).unwrap(),
                        Duration::ZERO,
                    )
                } else if n == 1 {
                    // 轮询瞬时 502：只继续查同一 task_id，绝不重发 POST
                    (
                        502,
                        "application/json".into(),
                        b"{}".to_vec(),
                        Duration::ZERO,
                    )
                } else {
                    (
                        200,
                        "application/json".into(),
                        serde_json::to_vec(&json!({
                            "output": {
                                "task_id": "task_ok_123",
                                "task_status": "SUCCEEDED",
                                "choices": [{"message": {"content": [{"image": img_url}]}}]
                            }
                        }))
                        .unwrap(),
                        Duration::ZERO,
                    )
                }
            }
            "wan25_ok" | "wan_edit_ok" => (
                200,
                "application/json".into(),
                serde_json::to_vec(&json!({
                    "output": {
                        "task_id": "task_ok_123",
                        "task_status": "SUCCEEDED",
                        "results": [{"url": img_url}]
                    }
                }))
                .unwrap(),
                Duration::ZERO,
            ),
            "a09_poll_timeout" => (
                200,
                "application/json".into(),
                serde_json::to_vec(
                    &json!({"output": {"task_id": "task_ok_123", "task_status": "RUNNING"}}),
                )
                .unwrap(),
                Duration::ZERO,
            ),
            "a09_download_fail" => (
                200,
                "application/json".into(),
                serde_json::to_vec(&json!({
                    "output": {
                        "task_id": "task_ok_123",
                        "task_status": "SUCCEEDED",
                        "choices": [{"message": {"content": [{"image": img_url}]}}]
                    }
                }))
                .unwrap(),
                Duration::ZERO,
            ),
            _ => (
                500,
                "application/json".into(),
                b"{}".to_vec(),
                Duration::ZERO,
            ),
        }
    });

    // 1. wan2.6-t2i 成功轮询（含中间 502 续查，POST 严格 1 次）
    let (pid, scope, rev) = create_provider_and_bind(
        &service,
        "Dash-Async",
        "dashscope",
        &stub.base_url,
        "test-ds-key-p3",
        "draw_image",
        "wan2.6-t2i",
        json!({}),
    );
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "长城"}),
        DESKTOP,
    );
    assert_eq!(s, 200, "wan2.6-t2i async ok: {b}");
    assert_eq!(submit_posts.load(Ordering::SeqCst), 1);

    // 2. wan2.6-t2i 用于改图直接 400 拦截（0 次新增 POST），且 GET /api/draw/ai-settings 报 draw_edit invalid
    let (_, st) = service.dispatch_json("GET", "/api/draw/ai-settings", &Value::Null, DESKTOP);
    assert_eq!(st["result"]["draw_image"]["readiness"], "ready");
    assert_eq!(st["result"]["draw_edit"]["readiness"], "invalid");
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &json!({
            "image_data_url": sample_png_data_url(64, 20),
            "instruction": "换颜色",
            "size": {"width_mm": 50.0, "height_mm": 50.0},
            "expected_target": {
                "provider_id": pid,
                "protocol": "dashscope",
                "binding_scope": scope,
                "registry_revision": rev,
            }
        }),
        DESKTOP,
    );
    assert_eq!(s, 400, "wan2.6-t2i must reject edit: {b}");
    assert_eq!(submit_posts.load(Ordering::SeqCst), 1);

    // 3. 断言 A09a：POST 成功 → 轮询超时 → 504，且付费 POST 提交严格 1 次
    submit_posts.store(0, Ordering::SeqCst);
    poll_calls.store(0, Ordering::SeqCst);
    *scenario.lock().unwrap() = "a09_poll_timeout".into();
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "超时验证"}),
        DESKTOP,
    );
    assert_eq!(s, 504, "A09 poll timeout: {b}");
    assert_eq!(
        submit_posts.load(Ordering::SeqCst),
        1,
        "A09: 轮询超时时付费 POST 提交必须严格为 1 次"
    );

    // 4. 断言 A09b：POST 成功 → SUCCEEDED 后图片下载 500 → 502，且付费 POST 提交严格 1 次
    submit_posts.store(0, Ordering::SeqCst);
    poll_calls.store(0, Ordering::SeqCst);
    *scenario.lock().unwrap() = "a09_download_fail".into();
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "下载失败验证"}),
        DESKTOP,
    );
    assert_eq!(s, 502, "A09 download fail: {b}");
    assert_eq!(
        submit_posts.load(Ordering::SeqCst),
        1,
        "A09: 图片下载失败时付费 POST 提交必须严格为 1 次"
    );

    // 5. wan2.5-t2i-preview 文生图 & wanx2.1-imageedit 改图
    let (_, b_slot) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_image",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": pid,
                "model_id": "wan2.5-t2i-preview",
                "expected_binding_scope": scope,
                "extras": {"edit_model_id": "wanx2.1-imageedit"},
            },
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    let rev2 = b_slot["result"]["registry_revision"].as_u64().unwrap();

    submit_posts.store(0, Ordering::SeqCst);
    *scenario.lock().unwrap() = "wan25_ok".into();
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "飞鸟"}),
        DESKTOP,
    );
    assert_eq!(s, 200, "wan2.5-t2i-preview: {b}");
    assert_eq!(submit_posts.load(Ordering::SeqCst), 1);

    submit_posts.store(0, Ordering::SeqCst);
    *scenario.lock().unwrap() = "wan_edit_ok".into();
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &json!({
            "image_data_url": sample_png_data_url(64, 20),
            "instruction": "加边框",
            "size": {"width_mm": 50.0, "height_mm": 50.0},
            "expected_target": {
                "provider_id": pid,
                "protocol": "dashscope",
                "binding_scope": scope,
                "registry_revision": rev2,
            }
        }),
        DESKTOP,
    );
    assert_eq!(s, 200, "wanx2.1-imageedit: {b}");
    assert_eq!(submit_posts.load(Ordering::SeqCst), 1);

    // 6. 未知 wan* / flux* 模型禁止盲猜端点（400，0 次 POST）
    let (_, b_unk) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_image",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": pid,
                "model_id": "wan9.9-unknown",
                "expected_binding_scope": scope,
            },
            "expected_registry_revision": rev2,
        }),
        DESKTOP,
    );
    assert_eq!(b_unk["success"], true);
    submit_posts.store(0, Ordering::SeqCst);
    let (s, b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "未知模型"}),
        DESKTOP,
    );
    assert_eq!(s, 400, "unknown wan model must reject: {b}");
    assert_eq!(submit_posts.load(Ordering::SeqCst), 0);
}

#[test]
fn dashscope_async_status_anomaly_matrix() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_with_db(&dir);

    let poll_payload = Arc::new(Mutex::new(json!({})));
    let p_clone = Arc::clone(&poll_payload);
    let post_count = Arc::new(AtomicUsize::new(0));
    let pc_clone = Arc::clone(&post_count);

    let stub = StubHttpServer::start(move |req| {
        if req.method == "POST" {
            pc_clone.fetch_add(1, Ordering::SeqCst);
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(
                    &json!({"output": {"task_id": "t_matrix_1", "task_status": "PENDING"}}),
                )
                .unwrap(),
                Duration::ZERO,
            );
        }
        let body = p_clone.lock().unwrap().clone();
        (
            200,
            "application/json".into(),
            serde_json::to_vec(&body).unwrap(),
            Duration::ZERO,
        )
    });

    create_provider_and_bind(
        &service,
        "Dash-Matrix",
        "dashscope",
        &stub.base_url,
        "test-ds-mat-p3",
        "draw_image",
        "wan2.6-t2i",
        json!({}),
    );

    let cases: &[(&str, Value)] = &[
        (
            "failed",
            json!({"output": {"task_id": "t_matrix_1", "task_status": "FAILED", "code": "InvalidParameter", "message": "bad"}}),
        ),
        (
            "canceled",
            json!({"output": {"task_id": "t_matrix_1", "task_status": "CANCELED"}}),
        ),
        (
            "unknown",
            json!({"output": {"task_id": "t_matrix_1", "task_status": "UNKNOWN"}}),
        ),
        (
            "expired",
            json!({"output": {"task_id": "t_matrix_1", "task_status": "FAILED", "code": "TaskExpired", "message": "expired"}}),
        ),
        (
            "region_mismatch",
            json!({"code": "InvalidTask", "message": "task not found in current region"}),
        ),
        (
            "succeeded_missing_image",
            json!({"output": {"task_id": "t_matrix_1", "task_status": "SUCCEEDED", "choices": []}}),
        ),
        (
            "task_id_mismatch",
            json!({"output": {"task_id": "t_hijack_999", "task_status": "SUCCEEDED"}}),
        ),
    ];

    for (name, payload) in cases {
        post_count.store(0, Ordering::SeqCst);
        *poll_payload.lock().unwrap() = payload.clone();
        let (s, b) = service.dispatch_json(
            "POST",
            "/api/draw/ai-generate",
            &json!({"preset": "photo_engrave", "prompt": name}),
            DESKTOP,
        );
        assert_eq!(s, 502, "case {name} should fail cleanly: {b}");
        assert_eq!(
            post_count.load(Ordering::SeqCst),
            1,
            "case {name}: POST 提交必须严格 1 次"
        );
    }
}

#[test]
fn assertion_a10_cancel_ownership_tombstone_idempotency_and_stale_generation() {
    let dir = tempfile::tempdir().unwrap();
    let service = Arc::new(service_with_db(&dir));

    let png_b64 = sample_png_b64(64, 30);
    let hits = Arc::new(AtomicUsize::new(0));
    let delay_ms = Arc::new(AtomicUsize::new(3_000));
    let hits_c = Arc::clone(&hits);
    let delay_c = Arc::clone(&delay_ms);

    let stub = StubHttpServer::start(move |_req| {
        hits_c.fetch_add(1, Ordering::SeqCst);
        let d = Duration::from_millis(delay_c.load(Ordering::SeqCst) as u64);
        (
            200,
            "application/json".into(),
            serde_json::to_vec(&json!({"data": [{"b64_json": png_b64}]})).unwrap(),
            d,
        )
    });

    create_provider_and_bind(
        &service,
        "Cancel-Test",
        "openrouter",
        &stub.base_url,
        "test-cancel-key",
        "draw_image",
        "google/gemini-2.5-flash-image",
        json!({}),
    );

    // 1. 先取消后登记（墓碑命中 → 409 draw_ai_cancelled，0 次外发上游）
    let (cs, cb) = service.dispatch_json(
        "POST",
        "/api/draw/ai-cancel",
        &json!({"request_id": "req_pre_cancel_1"}),
        DESKTOP,
    );
    assert_eq!(cs, 200, "{cb}");
    assert_eq!(cb["result"]["status"], "accepted_pending");

    let (gs, gb) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "预取消", "request_id": "req_pre_cancel_1"}),
        DESKTOP,
    );
    assert_eq!(gs, 409, "{gb}");
    assert_eq!(gb["detail"]["error_code"], "draw_ai_cancelled");
    assert_eq!(hits.load(Ordering::SeqCst), 0, "先取消后登记必须 0 次外发");

    // 2. 启动慢任务 req_live_1 → 跨调用方 LAN 取消返 403 → 原调用方重复取消幂等返 200 且 ≤ 50ms
    let svc_t1 = Arc::clone(&service);
    let t1 = std::thread::spawn(move || {
        svc_t1.dispatch_json(
            "POST",
            "/api/draw/ai-generate",
            &json!({"preset": "photo_engrave", "prompt": "慢任务1", "request_id": "req_live_1"}),
            DESKTOP,
        )
    });

    // 等任务登记完成
    let wait_start = Instant::now();
    let gen1 = loop {
        if let Some(g) = service.ai_tasks.active_generation("req_live_1") {
            break g;
        }
        assert!(wait_start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(10));
    };

    // 跨调用方取消必须 403 ai_cancel_forbidden
    let (fs, fb) = service.dispatch_json(
        "POST",
        "/api/draw/ai-cancel",
        &json!({"request_id": "req_live_1"}),
        lan("pair-attacker"),
    );
    assert_eq!(fs, 403, "{fb}");
    assert_eq!(fb["detail"]["error_code"], "ai_cancel_forbidden");

    // 合法调用方取消 ≤ 50ms 受理；重复取消幂等 200
    let cancel_t0 = Instant::now();
    let (c1s, c1b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-cancel",
        &json!({"request_id": "req_live_1"}),
        DESKTOP,
    );
    assert_eq!(c1s, 200, "{c1b}");
    assert_eq!(c1b["result"]["status"], "accepted");
    assert!(
        cancel_t0.elapsed() < Duration::from_millis(50),
        "取消接口须 ≤ 50ms 返回"
    );

    let (c2s, c2b) = service.dispatch_json(
        "POST",
        "/api/draw/ai-cancel",
        &json!({"request_id": "req_live_1"}),
        DESKTOP,
    );
    assert_eq!(c2s, 200, "{c2b}");
    assert!(
        matches!(
            c2b["result"]["status"].as_str(),
            Some("already_cancelled" | "already_finished")
        ),
        "{c2b}"
    );

    let (t1_status, t1_body) = t1.join().unwrap();
    assert_eq!(t1_status, 409, "{t1_body}");
    assert_eq!(t1_body["detail"]["error_code"], "draw_ai_cancelled");
    assert_eq!(service.ai_image_permits.active_count(), 0);

    // 3. 断言 A10：启动新任务 req_live_2（gen2），迟到的旧任务取消（req_live_1 以及带旧 gen1 的取消）绝不影响新任务
    delay_ms.store(250, Ordering::SeqCst);
    let svc_t2 = Arc::clone(&service);
    let t2 = std::thread::spawn(move || {
        svc_t2.dispatch_json(
            "POST",
            "/api/draw/ai-generate",
            &json!({"preset": "photo_engrave", "prompt": "新任务2", "request_id": "req_live_2"}),
            DESKTOP,
        )
    });
    let wait2 = Instant::now();
    loop {
        if service.ai_tasks.active_generation("req_live_2").is_some() {
            break;
        }
        assert!(wait2.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(10));
    }

    // 迟到的旧 request_id 取消
    let (ls1, lb1) = service.dispatch_json(
        "POST",
        "/api/draw/ai-cancel",
        &json!({"request_id": "req_live_1"}),
        DESKTOP,
    );
    assert_eq!(ls1, 200, "{lb1}");
    // 迟到的旧 task_generation（带着 gen1 指向 req_live_2）
    let (ls2, lb2) = service.dispatch_json(
        "POST",
        "/api/draw/ai-cancel",
        &json!({"request_id": "req_live_2", "task_generation": gen1}),
        DESKTOP,
    );
    assert_eq!(ls2, 200, "{lb2}");
    assert_eq!(lb2["result"]["status"], "stale_generation");
    assert_eq!(lb2["result"]["cancelled"], false);

    // 新任务不受任何影响，200 成功完成
    let (t2_status, t2_body) = t2.join().unwrap();
    assert_eq!(
        t2_status, 200,
        "A10: 新任务必须不受迟到旧取消影响: {t2_body}"
    );
}

#[test]
fn assertion_a12_real_tcp_conn_permit_release_estop_latency_and_disconnect_abort() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_with_db(&dir).with_transport_factory(super::fake_transport_factory(4));
    let desktop_token = service.enable_desktop_session().expect("desktop session");
    let service = Arc::new(service);

    let png_b64 = sample_png_b64(64, 30);
    let upstream_active = Arc::new(AtomicUsize::new(0));
    let up_c = Arc::clone(&upstream_active);
    let stub = StubHttpServer::start(move |req| {
        up_c.fetch_add(1, Ordering::SeqCst);
        let reply = if req.path.contains("/models") || req.path.contains("/key") {
            json!({"data": {"label": "ok"}})
        } else {
            json!({"data": [{"b64_json": png_b64}]})
        };
        (
            200,
            "application/json".into(),
            serde_json::to_vec(&reply).unwrap(),
            Duration::from_secs(5),
        )
    });

    let (pid, _, _) = create_provider_and_bind(
        &service,
        "Slow-TCP",
        "openrouter",
        &stub.base_url,
        "test-tcp-key",
        "draw_image",
        "google/gemini-2.5-flash-image",
        json!({}),
    );

    // 启动真实 TCP 服务器
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind real tcp");
    let port = listener.local_addr().unwrap().port();
    let svc_serve = Arc::clone(&service);
    std::thread::spawn(move || {
        let _ = ApiService::serve(listener, svc_serve);
    });

    // 1. 发起 1 路慢生图 + 2 路慢供应商测连（全部走真实 TCP）
    let tok_img = desktop_token.clone();
    let h_img = std::thread::spawn(move || {
        let req = build_post_http(
            "/api/draw/ai-generate",
            &json!({"preset": "photo_engrave", "prompt": "慢图TCP", "request_id": "req_tcp_img_1"}),
            Some(&tok_img),
        );
        send_raw_tcp_http(port, &req)
    });

    let tok_p1 = desktop_token.clone();
    let pid_p1 = pid.clone();
    let h_p1 = std::thread::spawn(move || {
        let req = build_post_http(
            "/api/ai/providers/test",
            &json!({"provider_id": pid_p1}),
            Some(&tok_p1),
        );
        send_raw_tcp_http(port, &req)
    });

    let tok_p2 = desktop_token.clone();
    let pid_p2 = pid.clone();
    let h_p2 = std::thread::spawn(move || {
        let req = build_post_http(
            "/api/ai/providers/test",
            &json!({"provider_id": pid_p2}),
            Some(&tok_p2),
        );
        send_raw_tcp_http(port, &req)
    });

    // 等待 3 路慢任务都已进入异步执行
    let wait_in = Instant::now();
    while service.ai_image_permits.active_count() < 1 || service.ai_probe_permits.active_count() < 2
    {
        assert!(
            wait_in.elapsed() < Duration::from_secs(3),
            "慢任务未按预期进入执行"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // 断言 A12 核心 ①：3 路慢 AI 全部挂在慢上游期间，普通 HTTP ConnPermit 计数已即时归还为 0！
    let wait_zero = Instant::now();
    while service.active_http_conns_count() != 0 {
        assert!(
            wait_zero.elapsed() < Duration::from_millis(500),
            "慢 AI 未及时归还 ConnPermit，当前 active_http_conns={}",
            service.active_http_conns_count()
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // 断言 A12 核心 ②：满额并发立即非阻塞拒收（第 2 路生图 409 draw_ai_busy、第 3 路测连 429 ai_probe_busy）
    let t_busy = Instant::now();
    let (s_img2, b_img2) = send_raw_tcp_http(
        port,
        &build_post_http(
            "/api/draw/ai-generate",
            &json!({"preset": "photo_engrave", "prompt": "挤占", "request_id": "req_tcp_img_2"}),
            Some(&desktop_token),
        ),
    );
    assert_eq!(s_img2, 409, "{b_img2}");
    assert_eq!(b_img2["detail"]["error_code"], "draw_ai_busy");
    assert!(t_busy.elapsed() < Duration::from_millis(200));

    let t_probe3 = Instant::now();
    let (s_p3, b_p3) = send_raw_tcp_http(
        port,
        &build_post_http(
            "/api/ai/providers/test",
            &json!({"provider_id": pid}),
            Some(&desktop_token),
        ),
    );
    assert_eq!(s_p3, 429, "{b_p3}");
    assert_eq!(b_p3["detail"]["error_code"], "ai_probe_busy");
    assert!(t_probe3.elapsed() < Duration::from_millis(200));

    // 断言 A12 核心 ③：慢 AI 期间，真实 TCP 打入 /api/system/info 与 /api/safe-action（急停）在 <200ms 内响应
    let t_info = Instant::now();
    let (s_info, _) = send_raw_tcp_http(
        port,
        "GET /api/system/info HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(s_info, 200);
    assert!(
        t_info.elapsed() < Duration::from_millis(200),
        "系统信息响应超时"
    );

    let t_estop = Instant::now();
    let (s_estop, b_estop) = send_raw_tcp_http(
        port,
        &build_post_http(
            "/api/safe-action",
            &json!({
                "action": "emergency_stop",
                "confirmed": true,
                "connection_mode": "network",
                "host": "127.0.0.1",
                "telnet_port": 2301,
            }),
            Some(&desktop_token),
        ),
    );
    assert_eq!(s_estop, 200, "急停响应: {b_estop}");
    assert!(
        t_estop.elapsed() < Duration::from_millis(200),
        "A12: 急停响应耗时 {:?} 超过 200ms 门槛",
        t_estop.elapsed()
    );

    // 断言 A12 核心 ④：真实 TCP POST /api/draw/ai-cancel ≤ 50ms 受理，慢生图在 ≤ 300ms 内中止并释放许可
    let t_cancel = Instant::now();
    let (s_can, b_can) = send_raw_tcp_http(
        port,
        &build_post_http(
            "/api/draw/ai-cancel",
            &json!({"request_id": "req_tcp_img_1"}),
            Some(&desktop_token),
        ),
    );
    assert_eq!(s_can, 200, "{b_can}");
    assert!(t_cancel.elapsed() < Duration::from_millis(80));
    let (s_img1, b_img1) = h_img.join().unwrap();
    assert_eq!(s_img1, 409, "{b_img1}");
    assert_eq!(b_img1["detail"]["error_code"], "draw_ai_cancelled");
    assert!(t_cancel.elapsed() < Duration::from_millis(400));
    assert_eq!(service.ai_image_permits.active_count(), 0);

    // 断言 A12 核心 ⑤：客户端主动断开 TCP 连接后，慢生图自动中止并释放许可
    {
        let mut raw_client = TcpStream::connect(("127.0.0.1", port)).expect("connect disconnect");
        let req = build_post_http(
            "/api/draw/ai-generate",
            &json!({"preset": "photo_engrave", "prompt": "断连测试", "request_id": "req_tcp_drop"}),
            Some(&desktop_token),
        );
        raw_client.write_all(req.as_bytes()).unwrap();
        raw_client.flush().unwrap();
        let w = Instant::now();
        while service.ai_image_permits.active_count() < 1 {
            assert!(w.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(raw_client);
    }
    let drop_wait = Instant::now();
    while service.ai_image_permits.active_count() != 0 {
        assert!(
            drop_wait.elapsed() < Duration::from_millis(800),
            "客户端 TCP 断连后未在预期内中止慢任务并释放许可"
        );
        std::thread::sleep(Duration::from_millis(15));
    }

    // 关停服务立刻释放仍在等待中的 2 个慢测连
    service.request_shutdown();
    let _ = h_p1.join();
    let _ = h_p2.join();
    assert_eq!(service.ai_probe_permits.active_count(), 0);
}

#[test]
fn round1_review_regressions_scope_dialect_async_refresh_and_preflight_trace() {
    let dir = tempfile::tempdir().unwrap();
    let mut service = service_with_db(&dir);
    let desktop_token = service.enable_desktop_session().expect("desktop session");
    service.draw_ai_timeout_override = Some(5);

    let png_b64 = base64::engine::general_purpose::STANDARD.encode(sample_png_bytes(64, 16));
    let slow_refresh = Arc::new(AtomicBool::new(false));
    let slow_clone = Arc::clone(&slow_refresh);

    let stub = StubHttpServer::start(move |req| {
        if req.path.contains("/v1beta/models") && req.method == "GET" {
            let delay = if slow_clone.load(Ordering::SeqCst) {
                Duration::from_secs(6)
            } else {
                Duration::ZERO
            };
            let reply = json!({
                "models": [
                    { "name": "models/gemini-2.5-flash-image", "displayName": "Gemini 2.5 Flash Image" }
                ]
            });
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(&reply).unwrap(),
                delay,
            );
        }
        if req.path.contains(":generateContent") {
            assert_eq!(req.header("x-goog-api-key"), Some("gem-models-suffix-key"));
            let reply = json!({
                "candidates": [{
                    "finishReason": "STOP",
                    "content": { "parts": [{ "inlineData": { "mimeType": "image/png", "data": png_b64 } }] }
                }]
            });
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(&reply).unwrap(),
                Duration::ZERO,
            );
        }
        (
            404,
            "application/json".into(),
            b"{}".to_vec(),
            Duration::ZERO,
        )
    });

    // 1) Important #4：以 `/v1beta/models` 结尾保存 GeminiNative 供应商，测连、刷新与生图均命中同一绑定范围且成功
    let gem_base = format!("{}/v1beta/models", stub.base_url);
    let (gem_pid, gem_scope, rev) = create_provider_and_bind(
        &service,
        "Gem-Suffix",
        "gemini_native",
        &gem_base,
        "gem-models-suffix-key",
        "draw_image",
        "gemini-2.5-flash-image",
        json!({}),
    );
    let (s_test, b_test) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &json!({"provider_id": gem_pid}),
        DESKTOP,
    );
    assert_eq!(s_test, 200, "gemini /v1beta/models test: {b_test}");
    let (s_ref, b_ref) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{gem_pid}/models/refresh"),
        &json!({}),
        DESKTOP,
    );
    assert_eq!(s_ref, 200, "gemini /v1beta/models refresh: {b_ref}");
    let (s_gen, b_gen) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "photo_engrave", "prompt": "太阳"}),
        DESKTOP,
    );
    assert_eq!(s_gen, 200, "gemini /v1beta/models generate: {b_gen}");

    // 2) Important #2：槽位写入强校验 image_dialect（非 draw_image 拒绝，DashScope / GeminiNative 仅允许 auto）
    let (_, list_now) = service.dispatch_json("GET", "/api/ai/providers", &Value::Null, DESKTOP);
    let mut cur_rev = list_now["result"]["registry_revision"].as_u64().unwrap();
    assert!(cur_rev >= rev);

    // 非 draw_image 槽传 image_dialect 必须 400
    let (s_bad_text, b_bad_text) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_text",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": gem_pid,
                "model_id": "gemini-2.5-flash",
                "expected_binding_scope": gem_scope,
                "extras": { "image_dialect": "chat_multimodal" },
            },
            "expected_registry_revision": cur_rev,
        }),
        DESKTOP,
    );
    assert_eq!(
        s_bad_text, 400,
        "draw_text image_dialect must fail: {b_bad_text}"
    );

    // GeminiNative 传 chat_multimodal 必须 400
    let (s_bad_gem, b_bad_gem) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_image",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": gem_pid,
                "model_id": "gemini-2.5-flash-image",
                "expected_binding_scope": gem_scope,
                "extras": { "image_dialect": "chat_multimodal" },
            },
            "expected_registry_revision": cur_rev,
        }),
        DESKTOP,
    );
    assert_eq!(
        s_bad_gem, 400,
        "gemini_native chat_multimodal must fail: {b_bad_gem}"
    );

    // 创建 DashScope 供应商：传 async_task / images_endpoint 必须 400，传 auto 允许 200
    let (s_ds_add, b_ds_add) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "DS-Dialect",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "required",
            "api_key": "ds-key-dialect",
            "expected_registry_revision": cur_rev,
        }),
        DESKTOP,
    );
    assert_eq!(s_ds_add, 200, "{b_ds_add}");
    let ds_pid = b_ds_add["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ds_scope = b_ds_add["result"]["data"]["binding_scope"].clone();
    cur_rev = b_ds_add["result"]["registry_revision"].as_u64().unwrap();

    for forbidden in ["async_task", "images_endpoint", "chat_multimodal"] {
        let (s_bad_ds, b_bad_ds) = service.dispatch_json(
            "PUT",
            "/api/ai/slots/draw_image",
            &json!({
                "binding": {
                    "mode": "registry_ref",
                    "provider_id": ds_pid,
                    "model_id": "wan2.6-t2i",
                    "expected_binding_scope": ds_scope,
                    "extras": { "image_dialect": forbidden },
                },
                "expected_registry_revision": cur_rev,
            }),
            DESKTOP,
        );
        assert_eq!(
            s_bad_ds, 400,
            "dashscope dialect={forbidden} must fail: {b_bad_ds}"
        );
    }
    let (s_ok_ds, b_ok_ds) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_image",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": ds_pid,
                "model_id": "wan2.6-t2i",
                "expected_binding_scope": ds_scope,
                "extras": { "image_dialect": "auto" },
            },
            "expected_registry_revision": cur_rev,
        }),
        DESKTOP,
    );
    assert_eq!(s_ok_ds, 200, "dashscope dialect=auto must pass: {b_ok_ds}");

    // 3) Important #1 & #5：启动真实 TCP 服务，验证刷新超 64 KiB 拒收、慢刷新 TCP 断连立即释放许可、前置拒绝写入 ProcessTrace
    let service = Arc::new(service);
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind tcp");
    let port = listener.local_addr().unwrap().port();
    let svc_serve = Arc::clone(&service);
    std::thread::spawn(move || {
        let _ = ApiService::serve(listener, svc_serve);
    });

    // 3a) /models/refresh 超 64 KiB 请求体被立即 400 拒绝
    let huge_body = format!("{{\"pad\":\"{}\"}}", "x".repeat(70 * 1024));
    let huge_req = format!(
        "POST /api/ai/providers/{gem_pid}/models/refresh HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{huge_body}",
        huge_body.len()
    );
    let (s_huge, b_huge) = send_raw_tcp_http(port, &huge_req);
    assert_eq!(s_huge, 400, "refresh >64KiB must fail 400: {b_huge}");

    // 3b) /models/refresh 挂在 6 秒慢上游时，客户端断开 TCP 连接在 <800ms 内中止异步 I/O 并释放 ai_probe_permits
    slow_refresh.store(true, Ordering::SeqCst);
    {
        let mut raw_client = TcpStream::connect(("127.0.0.1", port)).expect("connect refresh");
        let req = build_post_http(
            &format!("/api/ai/providers/{gem_pid}/models/refresh"),
            &json!({}),
            Some(&desktop_token),
        );
        raw_client.write_all(req.as_bytes()).unwrap();
        raw_client.flush().unwrap();
        let wait_enter = Instant::now();
        while service.ai_probe_permits.active_count() < 1 {
            assert!(
                wait_enter.elapsed() < Duration::from_secs(2),
                "models/refresh 未进入慢许可执行"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(service.active_http_conns_count(), 0);
        drop(raw_client);
    }
    let wait_release = Instant::now();
    while service.ai_probe_permits.active_count() != 0 {
        assert!(
            wait_release.elapsed() < Duration::from_millis(800),
            "models/refresh 客户端断连后未在预期内中止并释放 ai_probe_permits"
        );
        std::thread::sleep(Duration::from_millis(15));
    }

    // 3c) Important #5：慢 AI 路由前置拒绝（如非法 preset 返回 400）必须在真实 TCP 路径写入 ProcessTrace error_code
    let (s_inv, b_inv) = send_raw_tcp_http(
        port,
        &build_post_http(
            "/api/draw/ai-generate",
            &json!({"preset": "no_such_preset", "prompt": "测试留痕"}),
            Some(&desktop_token),
        ),
    );
    assert_eq!(s_inv, 400, "{b_inv}");
    service.process_trace().unwrap().flush();
    let trace_dir = dir.path().join(laser_runtime::process_trace::TRACE_DIR);
    let mut trace_text = String::new();
    for entry in std::fs::read_dir(&trace_dir).unwrap() {
        let day_path = entry.unwrap().path();
        if day_path.is_dir() {
            for file in std::fs::read_dir(day_path).unwrap() {
                let p = file.unwrap().path();
                if p.extension().and_then(|s| s.to_str()) == Some("jsonl") {
                    trace_text.push_str(&std::fs::read_to_string(p).unwrap_or_default());
                }
            }
        }
    }
    assert!(
        trace_text.contains("/api/draw/ai-generate") && trace_text.contains("invalid_request"),
        "前置拒绝应写入 ProcessTrace 摘要和 error_code，实际 trace:\n{trace_text}"
    );
    assert!(
        !trace_text.contains("/api/ai/providers"),
        "供应商账本路径必须整条排除 ProcessTrace"
    );
    service.request_shutdown();
}

#[test]
fn phase4_draw_text_single_layer_fallback_and_voice_slot_validation() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_with_db(&dir);

    // 1. 两个本机 Stub：主槽模式切换（503 切备 / 401 确定性不切备 / 400 双试耗尽不切备），备用槽返回合法 SVG 与微调 JSON
    let primary_mode = Arc::new(std::sync::Mutex::new("503"));
    let primary_hits = Arc::new(AtomicUsize::new(0));
    let pm_c = Arc::clone(&primary_mode);
    let ph_c = Arc::clone(&primary_hits);
    let primary_stub = StubHttpServer::start(move |_req| {
        ph_c.fetch_add(1, Ordering::SeqCst);
        match *pm_c.lock().unwrap() {
            "503" => (
                503,
                "application/json".into(),
                br#"{"error":{"message":"upstream busy"}}"#.to_vec(),
                Duration::ZERO,
            ),
            "401" => (
                401,
                "application/json".into(),
                br#"{"error":{"message":"invalid api key"}}"#.to_vec(),
                Duration::ZERO,
            ),
            "200_err" => (
                200,
                "application/json".into(),
                br#"{"error":{"message":"insufficient_quota"}}"#.to_vec(),
                Duration::ZERO,
            ),
            "400_then_503" => {
                // 第 1 次返 400 触发 max_completion_tokens 切参重试；第 2 次返 503（瞬态错），但主槽已耗尽 2 次总预算，备用槽必须 0 次！
                if ph_c.load(Ordering::SeqCst) == 1 {
                    (
                        400,
                        "application/json".into(),
                        br#"{"error":{"message":"max_tokens is unsupported, use max_completion_tokens"}}"#
                            .to_vec(),
                        Duration::ZERO,
                    )
                } else {
                    (
                        503,
                        "application/json".into(),
                        br#"{"error":{"message":"upstream busy on second attempt"}}"#.to_vec(),
                        Duration::ZERO,
                    )
                }
            }
            _ => (
                200,
                "application/json".into(),
                b"{}".to_vec(),
                Duration::ZERO,
            ),
        }
    });

    let fallback_hits = Arc::new(AtomicUsize::new(0));
    let fh_c = Arc::clone(&fallback_hits);
    let fallback_stub = StubHttpServer::start(move |req| {
        fh_c.fetch_add(1, Ordering::SeqCst);
        let content = if req.body.contains("instruction") {
            r#"{"route":"local","actions":[{"action":"scale_to_mm","width_mm":80}]}"#
        } else {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect x="10" y="10" width="80" height="80" fill="none" stroke="black"/></svg>"#
        };
        (
            200,
            "application/json".into(),
            serde_json::to_vec(&json!({
                "choices": [{"finish_reason": "stop", "message": {"content": content}}]
            }))
            .unwrap(),
            Duration::ZERO,
        )
    });

    let (s1, p1_resp) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "Local-Primary",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": primary_stub.base_url,
            "key_requirement": "optional",
            "api_key": null,
            "expected_registry_revision": 0,
        }),
        DESKTOP,
    );
    assert_eq!(s1, 200, "{p1_resp}");
    let p1_id = p1_resp["result"]["data"]["id"].as_str().unwrap().to_owned();
    let p1_scope = p1_resp["result"]["data"]["binding_scope"].clone();
    let rev = p1_resp["result"]["registry_revision"].as_u64().unwrap();

    let (s2, p2_resp) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "Cloud-Fallback",
            "protocol": "openai_compat",
            "enabled": true,
            "base_url": fallback_stub.base_url,
            "key_requirement": "required",
            "api_key": "sk-fallback-cloud",
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(s2, 200, "{p2_resp}");
    let p2_id = p2_resp["result"]["data"]["id"].as_str().unwrap().to_owned();
    let p2_scope = p2_resp["result"]["data"]["binding_scope"].clone();
    let rev = p2_resp["result"]["registry_revision"].as_u64().unwrap();

    // 2. 本机主槽 → 云端备用槽未勾选 cloud_egress_confirmed 必须拒绝 400
    let (s_no_egress, b_no_egress) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_text",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": p1_id,
                "model_id": "local-primary-chat",
                "expected_binding_scope": p1_scope,
                "extras": {},
                "fallback": {
                    "provider_id": p2_id,
                    "model_id": "cloud-backup-chat",
                    "expected_binding_scope": p2_scope,
                    "cloud_egress_confirmed": false,
                }
            },
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(
        s_no_egress, 400,
        "未确认本机切云端出网必须拒 400: {b_no_egress}"
    );

    // 非文本槽（draw_image / voice_vision / voice_tts）配置 fallback 必须拒绝 400
    for forbidden_slot in [
        "draw_image",
        "voice_vision",
        "voice_tts",
        "voice_asr",
        "voice_jev",
        "laser_feedback",
    ] {
        let (sf, bf) = service.dispatch_json(
            "PUT",
            &format!("/api/ai/slots/{forbidden_slot}"),
            &json!({
                "binding": {
                    "mode": "registry_ref",
                    "provider_id": p1_id,
                    "model_id": "m1",
                    "expected_binding_scope": p1_scope,
                    "extras": {},
                    "fallback": {
                        "provider_id": p2_id,
                        "model_id": "m2",
                        "expected_binding_scope": p2_scope,
                        "cloud_egress_confirmed": true,
                    }
                },
                "expected_registry_revision": rev,
            }),
            DESKTOP,
        );
        assert_eq!(sf, 400, "非文本槽 {forbidden_slot} 必须拒绝 fallback: {bf}");
    }

    // 勾选 cloud_egress_confirmed: true 后成功绑定 draw_text 单层主备
    let (s_ok, b_ok) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_text",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": p1_id,
                "model_id": "local-primary-chat",
                "expected_binding_scope": p1_scope,
                "extras": {},
                "fallback": {
                    "provider_id": p2_id,
                    "model_id": "cloud-backup-chat",
                    "expected_binding_scope": p2_scope,
                    "cloud_egress_confirmed": true,
                }
            },
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(s_ok, 200, "{b_ok}");
    let rev = b_ok["result"]["registry_revision"].as_u64().unwrap();

    // 3a) 主槽 503 → 切备 1 次并成功（simple_svg 与 ai-parse-instruction 两条路径均验证）
    *primary_mode.lock().unwrap() = "503";
    primary_hits.store(0, Ordering::SeqCst);
    fallback_hits.store(0, Ordering::SeqCst);
    let (gs, gb) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "simple_svg", "prompt": "方框标牌"}),
        DESKTOP,
    );
    assert_eq!(gs, 200, "主槽 503 应切备成功: {gb}");
    assert_eq!(gb["result"]["model"], "cloud-backup-chat");
    assert_eq!(primary_hits.load(Ordering::SeqCst), 1);
    assert_eq!(fallback_hits.load(Ordering::SeqCst), 1);

    primary_hits.store(0, Ordering::SeqCst);
    fallback_hits.store(0, Ordering::SeqCst);
    let (ps, pb) = service.dispatch_json(
        "POST",
        "/api/draw/ai-parse-instruction",
        &json!({"instruction": "宽改成80毫米", "is_bitmap": false, "surface_only_material": false}),
        DESKTOP,
    );
    assert_eq!(ps, 200, "ai-parse-instruction 主槽 503 应切备成功: {pb}");
    assert_eq!(primary_hits.load(Ordering::SeqCst), 1);
    assert_eq!(fallback_hits.load(Ordering::SeqCst), 1);

    // 3b) 确定性 401、HTTP 200 内嵌错均必须 0 次调用备用槽
    for mode in ["401", "200_err"] {
        *primary_mode.lock().unwrap() = mode;
        primary_hits.store(0, Ordering::SeqCst);
        fallback_hits.store(0, Ordering::SeqCst);
        let (fs, fb) = service.dispatch_json(
            "POST",
            "/api/draw/ai-generate",
            &json!({"preset": "simple_svg", "prompt": mode}),
            DESKTOP,
        );
        assert_ne!(fs, 200, "mode={mode} 不应成功: {fb}");
        assert_eq!(
            primary_hits.load(Ordering::SeqCst),
            1,
            "mode={mode} 主槽次数不符"
        );
        assert_eq!(
            fallback_hits.load(Ordering::SeqCst),
            0,
            "硬断言 mode={mode}：确定性错误必须 0 次切备"
        );
    }

    // 3c) 主槽在 ai-parse-instruction 上因切参重试耗尽 2 次上限（第 1 次 400 切参 + 第 2 次 503 瞬态错）→ 共享 2 次上限已满，备用槽严格 0 次
    *primary_mode.lock().unwrap() = "400_then_503";
    primary_hits.store(0, Ordering::SeqCst);
    fallback_hits.store(0, Ordering::SeqCst);
    let (fs2, fb2) = service.dispatch_json(
        "POST",
        "/api/draw/ai-parse-instruction",
        &json!({"instruction": "宽改成80毫米", "is_bitmap": false, "surface_only_material": false}),
        DESKTOP,
    );
    assert_ne!(fs2, 200, "400_then_503 不应成功: {fb2}");
    assert_eq!(
        primary_hits.load(Ordering::SeqCst),
        2,
        "主槽应耗尽 2 次尝试"
    );
    assert_eq!(
        fallback_hits.load(Ordering::SeqCst),
        0,
        "硬断言：主槽已耗尽 2 次总预算后即使第 2 次返回 503，备用槽也必须严格 0 次请求"
    );

    // 4. voice_tts / voice_asr 槽位拒绝纯对话网关（OpenRouter）与 Token Plan sk-sp- 密钥
    let (s_or, p_or_resp) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "OR-Chat-Only",
            "protocol": "openrouter",
            "enabled": true,
            "base_url": "https://openrouter.ai/api/v1",
            "key_requirement": "required",
            "api_key": "sk-or-test",
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(s_or, 200, "{p_or_resp}");
    let or_id = p_or_resp["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let or_scope = p_or_resp["result"]["data"]["binding_scope"].clone();
    let rev = p_or_resp["result"]["registry_revision"].as_u64().unwrap();

    let (s_tp, p_tp_resp) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "Ali-TokenPlan",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": "https://dashscope.aliyuncs.com",
            "key_requirement": "required",
            "api_key": "sk-sp-token-plan-only",
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(s_tp, 200, "{p_tp_resp}");
    let tp_id = p_tp_resp["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let tp_scope = p_tp_resp["result"]["data"]["binding_scope"].clone();
    let rev = p_tp_resp["result"]["registry_revision"].as_u64().unwrap();

    for audio_slot in ["voice_tts", "voice_asr"] {
        let (sr1, br1) = service.dispatch_json(
            "PUT",
            &format!("/api/ai/slots/{audio_slot}"),
            &json!({
                "binding": {
                    "mode": "registry_ref",
                    "provider_id": or_id,
                    "model_id": "tts-1",
                    "expected_binding_scope": or_scope,
                    "extras": {},
                },
                "expected_registry_revision": rev,
            }),
            DESKTOP,
        );
        assert_eq!(sr1, 400, "{audio_slot} 必须拒绝 OpenRouter: {br1}");

        let (sr2, br2) = service.dispatch_json(
            "PUT",
            &format!("/api/ai/slots/{audio_slot}"),
            &json!({
                "binding": {
                    "mode": "registry_ref",
                    "provider_id": tp_id,
                    "model_id": "qwen3-tts-flash",
                    "expected_binding_scope": tp_scope,
                    "extras": {},
                },
                "expected_registry_revision": rev,
            }),
            DESKTOP,
        );
        assert_eq!(sr2, 400, "{audio_slot} 必须拒绝 sk-sp- 密钥: {br2}");
    }
}

/// P4 回归：画板 `draw_text` 方言缓存按实际密钥单向指纹隔离——
/// 1) `DialectCapabilityCache` 下 `DrawText` 同协议/同地址/同模型不同密钥互不串用；
/// 2) 账本双供应商 `key_revision` 同为 1 但密钥不同、轮换同一供应商密钥后，`credential_fingerprint` 均严格不同且非 0；
/// 3) 槽位解绑为 `unbound` 后即使 `app_secrets` 残留旧 `draw_ai_api_key` 也返回 `DrawAiNotConfigured`。
#[test]
fn p4_draw_text_dialect_cache_isolates_same_url_different_keys_for_registry_and_unbound() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_with_db(&dir);

    let dash_base = "https://relay.example.test/compatible-mode/v1";
    let model = "qwen3-draw-text-fp-iso-p4";

    // 直接用 moss-ai-protocol 真实 DialectCapabilityCache 验证 draw_cache_key 对同一 dashscope URL/模型与不同密钥的隔离
    let target_url = "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions";
    let cache = moss_ai_protocol::dialect::DialectCapabilityCache::default();
    let fp_a = moss_ai_protocol::dialect::credential_fingerprint("sk-draw-account-a");
    let fp_b = moss_ai_protocol::dialect::credential_fingerprint("sk-draw-account-b");
    let key_a = moss_ai_protocol::dialect::DialectCacheKey::new(
        moss_ai_protocol::registry::ProviderProtocolFamily::DashScope,
        target_url,
        model,
        moss_ai_protocol::dialect::CacheRequestMode::DrawText,
        fp_a,
    );
    let key_b = moss_ai_protocol::dialect::DialectCacheKey::new(
        moss_ai_protocol::registry::ProviderProtocolFamily::DashScope,
        target_url,
        model,
        moss_ai_protocol::dialect::CacheRequestMode::DrawText,
        fp_b,
    );
    assert!(
        cache
            .thinking_off_params(&key_a, target_url, model)
            .is_some(),
        "账号 A 初始应带关思考参数"
    );
    cache.record_thinking_unsupported(
        key_a.clone(),
        moss_ai_protocol::dialect::CacheResponseSignal::ValidTextContent,
    );
    assert!(
        cache
            .thinking_off_params(&key_a, target_url, model)
            .is_none(),
        "账号 A 拒参后命中缓存"
    );
    assert!(
        cache
            .thinking_off_params(&key_b, target_url, model)
            .is_some(),
        "账号 B 同地址同模型不同密钥绝不得串用 A 缓存"
    );

    // (2) 端到端校验 ResolvedDrawOutbound（RegistryRef key_revision 同为 1 & 轮换密钥 & Unbound）
    let (_, p_a) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "DS-A",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": dash_base,
            "key_requirement": "required",
            "api_key": "sk-draw-account-a",
            "expected_registry_revision": 0,
        }),
        DESKTOP,
    );
    let id_a = p_a["result"]["data"]["id"].as_str().unwrap().to_owned();
    let scope_a = p_a["result"]["data"]["binding_scope"].clone();
    let rev = p_a["result"]["registry_revision"].as_u64().unwrap();

    let (_, p_b) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "DS-B",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": dash_base,
            "key_requirement": "required",
            "api_key": "sk-draw-account-b",
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    let id_b = p_b["result"]["data"]["id"].as_str().unwrap().to_owned();
    let scope_b = p_b["result"]["data"]["binding_scope"].clone();
    let rev = p_b["result"]["registry_revision"].as_u64().unwrap();
    assert_eq!(p_a["result"]["data"]["key_revision"], 1);
    assert_eq!(p_b["result"]["data"]["key_revision"], 1);

    let (st_a, body_a) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_text",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": id_a,
                "model_id": model,
                "expected_binding_scope": scope_a,
                "extras": {},
            },
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(st_a, 200, "{body_a}");
    let out_a = service
        .resolve_draw_outbound_target_for_test(
            laser_contracts::draw_ai::DrawAiChannel::TextModel,
            false,
        )
        .unwrap();
    let rev = body_a["result"]["registry_revision"].as_u64().unwrap();

    let (st_b, body_b) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_text",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": id_b,
                "model_id": model,
                "expected_binding_scope": scope_b,
                "extras": {},
            },
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(st_b, 200, "{body_b}");
    let out_b = service
        .resolve_draw_outbound_target_for_test(
            laser_contracts::draw_ai::DrawAiChannel::TextModel,
            false,
        )
        .unwrap();
    assert_ne!(
        out_a.credential_fingerprint, out_b.credential_fingerprint,
        "两家账本供应商 key_revision 同为 1 时，draw_text 凭据指纹仍必须不同"
    );

    // 轮换同一供应商密钥后，凭据指纹也必须变化且非 0
    let rev = body_b["result"]["registry_revision"].as_u64().unwrap();
    let (st_rot, rot_body) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{id_b}"),
        &json!({
            "name": "DS-B",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": dash_base,
            "key_requirement": "required",
            "key_action": {"action": "set", "value": "sk-draw-account-b-rotated"},
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(st_rot, 200, "{rot_body}");
    let out_b_rot = service
        .resolve_draw_outbound_target_for_test(
            laser_contracts::draw_ai::DrawAiChannel::TextModel,
            false,
        )
        .unwrap();
    assert_ne!(out_b.credential_fingerprint, 0);
    assert_ne!(
        out_b.credential_fingerprint, out_b_rot.credential_fingerprint,
        "同一账本供应商轮换密钥后 draw_text 凭据指纹必须变化"
    );

    // 切为 Unbound 且存在残留旧密钥 draw_ai_api_key：必须返回 DrawAiNotConfigured，绝不回读旧密钥
    let rev = rot_body["result"]["registry_revision"].as_u64().unwrap();
    {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        db.set_secret("draw_ai_api_key", "fake-legacy-should-never-read", 1.0)
            .unwrap();
    }
    let (st_unb, unb_body) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_text",
        &json!({
            "binding": { "mode": "unbound" },
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(st_unb, 200, "{unb_body}");
    let unb_err = service
        .resolve_draw_outbound_target_for_test(
            laser_contracts::draw_ai::DrawAiChannel::TextModel,
            false,
        )
        .unwrap_err();
    assert_eq!(
        unb_err.code,
        laser_contracts::draw_ai::DrawAiErrorCode::DrawAiNotConfigured
    );
}

#[test]
fn dashscope_wan27_and_z_image_requests_obey_operation_and_pixel_limits() {
    for model in ["wan2.7-image", "wan2.7-image-pro", "z-image-turbo"] {
        let dir = tempfile::tempdir().unwrap();
        let service = service_with_db(&dir);
        let sync = model == "z-image-turbo";
        let png = sample_png_data_url(64, 32);
        let stub = StubHttpServer::start(move |req| {
            let body = if !sync && req.method == "POST" {
                json!({"output":{"task_id":"task27"}})
            } else {
                json!({"output":{"task_id":"task27","task_status":"SUCCEEDED","choices":[{"message":{"content":[{"image":png}]}}]}})
            };
            (
                200,
                "application/json".into(),
                serde_json::to_vec(&body).unwrap(),
                Duration::ZERO,
            )
        });
        let (pid, scope, rev) = create_provider_and_bind(
            &service,
            "Dash",
            "dashscope",
            &stub.base_url,
            "sk-test",
            "draw_image",
            model,
            json!({}),
        );
        let edit = |image: String| {
            service.dispatch_json(
                "POST",
                "/api/draw/ai-edit",
                &json!({
                    "image_data_url": image,
                    "instruction": "加边框",
                    "size": {"width_mm": 50, "height_mm": 50},
                    "expected_target": {
                        "provider_id": pid, "protocol": "dashscope",
                        "binding_scope": scope, "registry_revision": rev
                    }
                }),
                DESKTOP,
            )
        };
        let (status, body) = edit(sample_png_data_url(if sync { 256 } else { 239 }, 20));
        assert_eq!(status, 400, "{body}");
        assert!(
            body.to_string()
                .contains(if sync { "不支持参考改图" } else { "240" }),
            "{body}"
        );
        if !sync {
            let wide = GrayImage::from_pixel(1921, 240, Luma([20]));
            let mut bytes = std::io::Cursor::new(Vec::new());
            wide.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            let (status, body) = edit(format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
            ));
            assert_eq!(status, 400, "{body}");
            assert!(body.to_string().contains("8:1"), "{body}");
        }
        assert!(stub.captured().is_empty());
        let (status, body) = service.dispatch_json(
            "POST",
            "/api/draw/ai-generate",
            &json!({"preset":"photo_engrave","prompt":"荷花"}),
            DESKTOP,
        );
        assert_eq!(status, 200, "{model} {body}");
        if !sync {
            let (status, body) = edit(sample_png_data_url(240, 20));
            assert_eq!(status, 200, "{model} {body}");
        }
        let captured = stub.captured();
        assert_eq!(captured.len(), if sync { 1 } else { 4 });
        for (i, pair) in captured.chunks(2).enumerate() {
            let req = &pair[0];
            assert_eq!(req.method, "POST");
            let body: Value = serde_json::from_str(&req.body).unwrap();
            assert_eq!(body["model"], model);
            let content = body["input"]["messages"][0]["content"].as_array().unwrap();
            assert_eq!(content.len(), i + 1);
            assert!(content[i]["text"].is_string());
            if sync {
                assert_eq!(
                    req.path,
                    "/api/v1/services/aigc/multimodal-generation/generation"
                );
                assert_eq!(req.header("x-dashscope-async"), None);
                assert_eq!(
                    body["parameters"],
                    json!({"size":"1024*1024","prompt_extend":false})
                );
            } else {
                assert_eq!(
                    req.path,
                    "/api/v1/services/aigc/image-generation/generation"
                );
                assert_eq!(req.header("x-dashscope-async"), Some("enable"));
                let size = if i == 0 {
                    "1024*1024"
                } else {
                    assert!(
                        content[0]["image"]
                            .as_str()
                            .unwrap()
                            .starts_with("data:image/png;base64,")
                    );
                    "1K"
                };
                assert_eq!(
                    body["parameters"],
                    json!({"size":size,"n":1,"watermark":false})
                );
                assert_eq!(pair[1].method, "GET");
                assert_eq!(pair[1].path, "/api/v1/tasks/task27");
            }
        }
    }
}
