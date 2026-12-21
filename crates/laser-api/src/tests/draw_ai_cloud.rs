//! 创作画板 AI 生图配置、测试连接与生成（DA-07 / DA-08a）路由测试。上游全部是本机回环桩，不连真实服务。

use super::*;
use image::{GrayImage, Luma};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
struct Recorded {
    method: String,
    path: String,
    headers: String,
    body: serde_json::Value,
    raw_body: Vec<u8>,
}

/// 回环 HTTP 桩：每个连接一个线程，按处理函数返回 (状态码, 正文, 延迟毫秒)。
struct MockUpstream {
    base_url: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl MockUpstream {
    fn start(handler: impl Fn(&Recorded) -> (u16, String, u64) + Send + Sync + 'static) -> Self {
        Self::start_bytes(move |req| {
            let (status, body, delay) = handler(req);
            (status, "application/json", body.into_bytes(), delay)
        })
    }

    fn start_bytes(
        handler: impl Fn(&Recorded) -> (u16, &'static str, Vec<u8>, u64) + Send + Sync + 'static,
    ) -> Self {
        type BytesHandler = dyn Fn(&Recorded) -> (u16, &'static str, Vec<u8>, u64) + Send + Sync;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!(
            "http://127.0.0.1:{}/api/v1",
            listener.local_addr().unwrap().port()
        );
        let requests = Arc::new(Mutex::new(Vec::new()));
        let handler: Arc<BytesHandler> = Arc::new(handler);
        let log = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let handler = handler.clone();
                let log = log.clone();
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                    let mut buf = Vec::new();
                    let mut chunk = [0_u8; 8192];
                    let (head_end, length) = loop {
                        let n = stream.read(&mut chunk).unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                            let length = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            break (pos + 4, length);
                        }
                    };
                    while buf.len() < head_end + length {
                        let n = stream.read(&mut chunk).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let first = head.lines().next().unwrap_or_default().to_owned();
                    let mut parts = first.split_whitespace();
                    let raw_body =
                        buf[head_end..head_end + length.min(buf.len() - head_end)].to_vec();
                    let recorded = Recorded {
                        method: parts.next().unwrap_or_default().to_owned(),
                        path: parts.next().unwrap_or_default().to_owned(),
                        headers: head.to_lowercase(),
                        body: serde_json::from_slice(&raw_body).unwrap_or(serde_json::Value::Null),
                        raw_body,
                    };
                    log.lock().unwrap().push(recorded.clone());
                    let (status, content_type, body, delay) = handler(&recorded);
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                    let location = if (300..400).contains(&status) {
                        "Location: /api/v1/elsewhere\r\n"
                    } else {
                        ""
                    };
                    let head_reply = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head_reply.as_bytes());
                    let _ = stream.write_all(&body);
                });
            }
        });
        Self { base_url, requests }
    }

    fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

fn png_b64(image: &GrayImage) -> String {
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    base64::engine::general_purpose::STANDARD.encode(out.into_inner())
}

/// 白底黑环（字母 O），200×200。
fn ring_image() -> GrayImage {
    GrayImage::from_fn(200, 200, |x, y| {
        let d = ((f64::from(x) - 100.0).powi(2) + (f64::from(y) - 100.0).powi(2)).sqrt();
        Luma([if (40.0..=80.0).contains(&d) { 0 } else { 255 }])
    })
}

fn images_reply(image: &GrayImage) -> String {
    serde_json::json!({"created": 1, "data": [{"b64_json": png_b64(image), "media_type": "image/png"}]}).to_string()
}

fn service_with_db(temp: &tempfile::TempDir) -> ApiService {
    let db = laser_runtime::RuntimeDb::open(temp.path().join("runtime.db")).unwrap();
    ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_runtime_db(Arc::new(Mutex::new(db)))
}

const DESKTOP: laser_contracts::CallerContext = laser_contracts::CallerContext::Desktop;

fn lan() -> laser_contracts::CallerContext {
    laser_contracts::CallerContext::Lan {
        pairing_id: "pair-1".into(),
    }
}

fn configure_provider(
    service: &ApiService,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    image_model: &str,
    edit_model: Option<&str>,
    svg_model: &str,
) -> (String, serde_json::Value, u64) {
    let (_, snap) = service.dispatch_json(
        "GET",
        "/api/ai/providers",
        &serde_json::Value::Null,
        DESKTOP,
    );
    let rev = snap["result"]["registry_revision"].as_u64().unwrap_or(0);
    let (status, created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &serde_json::json!({
            "name": format!("Draw-{protocol}"),
            "protocol": protocol,
            "enabled": true,
            "base_url": base_url,
            "key_requirement": "required",
            "api_key": api_key,
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(status, 200, "create provider {protocol}: {created}");
    let pid = created["result"]["data"]["id"].as_str().unwrap().to_owned();
    let scope = created["result"]["data"]["binding_scope"].clone();
    let mut rev = created["result"]["registry_revision"].as_u64().unwrap();

    if !image_model.is_empty() {
        let extras = match edit_model {
            Some(em) if !em.is_empty() => serde_json::json!({"edit_model_id": em}),
            _ => serde_json::json!({}),
        };
        let (st, bound) = service.dispatch_json(
            "PUT",
            "/api/ai/slots/draw_image",
            &serde_json::json!({
                "binding": {
                    "mode": "registry_ref",
                    "provider_id": pid,
                    "model_id": image_model,
                    "expected_binding_scope": scope,
                    "extras": extras,
                },
                "expected_registry_revision": rev,
            }),
            DESKTOP,
        );
        assert_eq!(st, 200, "bind draw_image: {bound}");
        rev = bound["result"]["registry_revision"].as_u64().unwrap();
    }
    if !svg_model.is_empty() {
        let (st, bound) = service.dispatch_json(
            "PUT",
            "/api/ai/slots/draw_text",
            &serde_json::json!({
                "binding": {
                    "mode": "registry_ref",
                    "provider_id": pid,
                    "model_id": svg_model,
                    "expected_binding_scope": scope,
                    "extras": {},
                },
                "expected_registry_revision": rev,
            }),
            DESKTOP,
        );
        assert_eq!(st, 200, "bind draw_text: {bound}");
        rev = bound["result"]["registry_revision"].as_u64().unwrap();
    }
    (pid, scope, rev)
}

fn configure(service: &ApiService, base_url: &str) -> (String, serde_json::Value, u64) {
    configure_provider(
        service,
        "openrouter",
        base_url,
        "sk-or-test-draw-key",
        "vendor/image-model",
        None,
        "vendor/text-model",
    )
}

fn expected_target_json(
    provider_id: &str,
    protocol: &str,
    scope: &serde_json::Value,
    registry_revision: u64,
) -> serde_json::Value {
    serde_json::json!({
        "provider_id": provider_id,
        "protocol": protocol,
        "binding_scope": scope,
        "registry_revision": registry_revision,
    })
}

fn generate(
    service: &ApiService,
    body: serde_json::Value,
    caller: laser_contracts::CallerContext,
) -> (u16, serde_json::Value) {
    service.dispatch_json("POST", "/api/draw/ai-generate", &body, caller)
}

#[test]
fn settings_status_defaults_unbound_reflects_registry_and_removed_post_routes_reject() {
    let temp = tempfile::tempdir().unwrap();
    let service = service_with_db(&temp);
    let (status, body) = service.dispatch_json(
        "GET",
        "/api/draw/ai-settings",
        &serde_json::Value::Null,
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    let res = body["result"].as_object().unwrap();
    assert_eq!(res.len(), 5, "{body}");
    assert!(res.get("settings").is_none());
    assert!(res.get("has_key").is_none());
    assert_eq!(res["can_edit"], true);
    assert_eq!(res["registry_revision"], 0);
    for ch in ["draw_image", "draw_edit", "draw_text"] {
        assert_eq!(res[ch]["binding_mode"], "unbound", "{ch}: {body}");
        assert_eq!(res[ch]["readiness"], "unconfigured", "{ch}: {body}");
    }

    let (_, body) = service.dispatch_json(
        "GET",
        "/api/draw/ai-settings",
        &serde_json::Value::Null,
        lan(),
    );
    assert_eq!(body["result"]["can_edit"], false, "手机只能看只读就绪态");

    // 已下线 POST /api/draw/ai-settings 与 POST /api/draw/ai-test 统一返回非 2xx 且 0 写库、0 落盘
    for (route, payload) in [
        (
            "/api/draw/ai-settings",
            serde_json::json!({"settings": {"enabled": true}, "api_key": "sk-legacy-blocked"}),
        ),
        ("/api/draw/ai-test", serde_json::json!({"action": "test"})),
    ] {
        for caller in [DESKTOP, lan(), laser_contracts::CallerContext::McpBridge] {
            let (st, resp) = service.dispatch_json("POST", route, &payload, caller);
            assert!(
                !(200..300).contains(&st),
                "已下线路由 {route} 必须返回非 2xx: {st} {resp}"
            );
        }
    }
    assert!(!temp.path().join("settings.json").exists());
    assert!(
        service
            .runtime_db
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .get_secret("draw_ai_api_key")
            .unwrap()
            .is_none()
    );

    // 经统一账本创建并绑定后，GET /api/draw/ai-settings 反映就绪态并跨重启保留且绝不回传密钥
    let (_, _, rev) = configure(&service, "https://openrouter.ai/api/v1");
    drop(service);
    let restarted = service_with_db(&temp);
    let (status, body) = restarted.dispatch_json(
        "GET",
        "/api/draw/ai-settings",
        &serde_json::Value::Null,
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["registry_revision"], rev);
    assert_eq!(body["result"]["draw_image"]["binding_mode"], "registry_ref");
    assert_eq!(body["result"]["draw_image"]["readiness"], "ready");
    assert_eq!(body["result"]["draw_edit"]["readiness"], "ready");
    assert_eq!(body["result"]["draw_text"]["readiness"], "ready");
    assert!(
        !body.to_string().contains("sk-or-test-draw-key"),
        "接口绝不回传密钥"
    );
}

#[test]
fn removed_draw_settings_and_edit_missing_expected_target_reject_with_zero_outbound() {
    let temp = tempfile::tempdir().unwrap();
    let mock = MockUpstream::start(|_| (200, images_reply(&ring_image()), 0));
    let service = service_with_db(&temp);
    let _ = configure(&service, &mock.base_url);

    // 缺少必填 expected_target 或携带已删除的旧字段 expected_provider / expected_base_url 必须 400 且 0 外发
    let source = format!("data:image/png;base64,{}", png_b64(&ring_image()));
    for bad in [
        serde_json::json!({
            "image_data_url": source,
            "instruction": "加一顶帽子",
            "size": {"width_mm": 50.0, "height_mm": 50.0},
        }),
        serde_json::json!({
            "image_data_url": source,
            "instruction": "加一顶帽子",
            "size": {"width_mm": 50.0, "height_mm": 50.0},
            "expected_provider": "openrouter",
            "expected_base_url": mock.base_url,
        }),
    ] {
        let (status, body) = service.dispatch_json("POST", "/api/draw/ai-edit", &bad, DESKTOP);
        assert_eq!(status, 400, "{bad} → {body}");
        assert_eq!(body["detail"]["error_code"], "invalid_request");
    }
    assert_eq!(mock.requests().len(), 0);
}

#[test]
fn generate_requires_bound_enabled_slot_and_ignores_legacy_secret_while_lan_may_call() {
    let temp = tempfile::tempdir().unwrap();
    let mock = MockUpstream::start(|_| (200, images_reply(&ring_image()), 0));
    let service = service_with_db(&temp);
    // 即使残留旧 draw_ai_api_key 与 settings.json["draw_ai"]，未绑定槽位仍返 409 draw_ai_not_configured 且 0 外发
    service
        .runtime_db
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .set_secret("draw_ai_api_key", "sk-legacy-never-used", 1.0)
        .unwrap();
    std::fs::write(
        temp.path().join("settings.json"),
        serde_json::json!({
            "draw_ai": {
                "enabled": true,
                "provider": "openrouter",
                "base_url": mock.base_url,
                "image_model": "vendor/image-model",
                "svg_model": "vendor/text-model"
            }
        })
        .to_string(),
    )
    .unwrap();

    let request = serde_json::json!({"preset": "line_art", "prompt": "一只猫"});
    let (status, body) = generate(&service, request.clone(), lan());
    assert_eq!(status, 409, "局域网能调到路由本身：{body}");
    assert_eq!(body["detail"]["error_code"], "draw_ai_not_configured");
    assert_eq!(mock.requests().len(), 0);

    // 绑定供应商后再停用该供应商 → 409 draw_ai_disabled 且 0 外发
    let (pid, _, rev) = configure(&service, &mock.base_url);
    let (st_dis, dis_body) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{pid}"),
        &serde_json::json!({
            "name": "Draw-openrouter",
            "protocol": "openrouter",
            "enabled": false,
            "base_url": mock.base_url,
            "key_requirement": "required",
            "key_action": {"action": "keep"},
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(st_dis, 200, "{dis_body}");
    let (status, body) = generate(&service, request, lan());
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["detail"]["error_code"], "draw_ai_disabled");
    assert_eq!(mock.requests().len(), 0);

    let (status, body) = generate(
        &service,
        serde_json::json!({"preset": "line_art", "prompt": "  "}),
        DESKTOP,
    );
    assert_eq!(status, 400, "{body}");
    let (status, _) = generate(
        &service,
        serde_json::json!({"preset": "oil_painting", "prompt": "x"}),
        DESKTOP,
    );
    assert_eq!(status, 400);
}

#[test]
fn line_art_generation_calls_images_api_and_returns_cleaned_bitmap_with_original() {
    let temp = tempfile::tempdir().unwrap();
    let mock = MockUpstream::start(|req| match req.path.as_str() {
        "/api/v1/images" => (200, images_reply(&ring_image()), 0),
        _ => (404, "{}".into(), 0),
    });
    let service = service_with_db(&temp);
    configure(&service, &mock.base_url);
    let (status, body) = generate(
        &service,
        serde_json::json!({
            "preset": "line_art",
            "prompt": "一只猫",
            "target_long_side_mm": 60,
            "work_area": {"width_mm": 50, "height_mm": 100},
            "raster_px_per_mm": 5,
        }),
        lan(),
    );
    assert_eq!(status, 200, "{body}");
    let result = &body["result"];
    assert_eq!(result["layer"], "image");
    assert_eq!(result["model"], "vendor/image-model");
    assert_eq!(result["output"]["kind"], "bitmap");
    assert!(
        result["output"]["image_data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    assert!(
        result["output"]["original_data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    // 幅面短边 50 mm × 80% = 40 mm 封顶
    assert_eq!(result["size"]["width_mm"], 40.0);
    assert_eq!(result["stats"]["island_count"], 1);

    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let req = &requests[0];
    assert_eq!(
        (req.method.as_str(), req.path.as_str()),
        ("POST", "/api/v1/images")
    );
    assert!(
        req.headers
            .contains("authorization: bearer sk-or-test-draw-key")
    );
    assert_eq!(req.body["model"], "vendor/image-model");
    assert_eq!(req.body["n"], 1);
    assert_eq!(req.body["response_format"], "b64_json");
    let prompt = req.body["prompt"].as_str().unwrap();
    assert!(
        prompt.contains("一只猫") && prompt.contains("no gray tones"),
        "{prompt}"
    );
}

#[test]
fn silhouette_is_traced_to_cut_svg_with_dropout_warning_and_svg_preset_uses_chat() {
    let temp = tempfile::tempdir().unwrap();
    let mock = MockUpstream::start(|req| {
        match req.path.as_str() {
        "/api/v1/images" => (200, images_reply(&ring_image()), 0),
        "/api/v1/chat/completions" => (
            200,
            serde_json::json!({"choices": [{"message": {"content": "好的：\n<svg viewBox=\"0 0 40 20\"><rect x=\"1\" y=\"1\" width=\"38\" height=\"18\"/></svg>"}}]}).to_string(),
            0,
        ),
        _ => (404, "{}".into(), 0),
    }
    });
    let service = service_with_db(&temp);
    configure(&service, &mock.base_url);
    let (status, body) = generate(
        &service,
        serde_json::json!({"preset": "cut_silhouette", "prompt": "字母 O"}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    let result = &body["result"];
    assert_eq!(result["layer"], "cut");
    assert_eq!(result["output"]["kind"], "svg");
    let svg = result["output"]["svg"].as_str().unwrap();
    assert!(svg.starts_with("<svg") && svg.contains("fill-rule=\"evenodd\""));
    assert_eq!(svg.matches('Z').count(), 2, "外轮廓 + 内孔");
    assert_eq!(result["stats"]["dropout_count"], 1);
    assert!(
        result["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("掉出 1 块"))
    );

    let (status, body) = generate(
        &service,
        serde_json::json!({"preset": "simple_svg", "prompt": "门牌 101"}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["layer"], "engrave");
    assert_eq!(body["result"]["model"], "vendor/text-model");
    assert!(
        body["result"]["output"]["svg"]
            .as_str()
            .unwrap()
            .starts_with("<svg viewBox")
    );
    assert_eq!(
        body["result"]["size"]["height_mm"], 25.0,
        "按 viewBox 2:1 定尺寸"
    );
    let chat = mock
        .requests()
        .into_iter()
        .find(|r| r.path == "/api/v1/chat/completions")
        .unwrap();
    assert_eq!(chat.body["model"], "vendor/text-model");
    assert!(
        chat.body["messages"][1]["content"]
            .as_str()
            .unwrap()
            .contains("门牌 101")
    );
}

#[test]
fn upstream_failures_are_short_and_redirects_are_not_followed() {
    let temp = tempfile::tempdir().unwrap();
    let mode = Arc::new(Mutex::new(401_u16));
    let current = mode.clone();
    let mock = MockUpstream::start(move |req| {
        if req.path == "/api/v1/elsewhere" {
            return (200, images_reply(&ring_image()), 0);
        }
        match *current.lock().unwrap() {
            200 => (
                200,
                serde_json::json!({"data": [{"url": "https://example.invalid/a.png"}]}).to_string(),
                0,
            ),
            201 => (
                200,
                images_reply(&GrayImage::from_pixel(4097, 1, Luma([0]))),
                0,
            ),
            code => (
                code,
                "{\"error\":{\"message\":\"upstream-secret-detail sk-or-test-draw-key\"}}".into(),
                0,
            ),
        }
    });
    let service = service_with_db(&temp);
    configure(&service, &mock.base_url);
    let request = serde_json::json!({"preset": "photo_engrave", "prompt": "风景"});
    for (code, status, error_code, text) in [
        (401, 502, "draw_ai_upstream_failed", "密钥无效"),
        (402, 502, "draw_ai_upstream_failed", "额度不足"),
        (500, 502, "draw_ai_upstream_failed", "HTTP 500"),
        (302, 502, "draw_ai_upstream_failed", "拒绝跟随"),
        (200, 502, "draw_ai_invalid_output", "下载链接"),
        (201, 502, "draw_ai_invalid_output", "太大"),
    ] {
        *mode.lock().unwrap() = code;
        let (got, body) = generate(&service, request.clone(), DESKTOP);
        assert_eq!(got, status, "{code}: {body}");
        assert_eq!(body["detail"]["error_code"], error_code, "{code}");
        let message = body["result"].as_str().unwrap();
        assert!(message.contains(text), "{code}: {message}");
        assert!(
            !body.to_string().contains("upstream-secret-detail"),
            "不回显上游正文"
        );
        assert!(
            !body.to_string().contains("sk-or-test-draw-key"),
            "不回显密钥"
        );
    }
    assert!(
        !mock
            .requests()
            .iter()
            .any(|r| r.path == "/api/v1/elsewhere"),
        "跳转没有被跟随"
    );
}

#[test]
fn timeout_busy_and_other_routes_stay_responsive_during_generation() {
    let temp = tempfile::tempdir().unwrap();
    let mock = MockUpstream::start(|req| {
        let delay = if req.body["prompt"]
            .as_str()
            .unwrap_or_default()
            .contains("慢")
        {
            3_000
        } else {
            1_200
        };
        (200, images_reply(&ring_image()), delay)
    });
    let mut service = service_with_db(&temp);
    service.draw_ai_timeout_override = Some(2);
    configure(&service, &mock.base_url);
    let service = Arc::new(service);

    let (status, body) = generate(
        &service,
        serde_json::json!({"preset": "woodcut", "prompt": "慢一点"}),
        DESKTOP,
    );
    assert_eq!(status, 504, "{body}");
    assert_eq!(body["detail"]["error_code"], "draw_ai_upstream_timeout");

    let first = {
        let service = service.clone();
        std::thread::spawn(move || {
            generate(
                &service,
                serde_json::json!({"preset": "woodcut", "prompt": "山"}),
                DESKTOP,
            )
        })
    };
    std::thread::sleep(std::time::Duration::from_millis(300));
    let (status, body) = generate(
        &service,
        serde_json::json!({"preset": "woodcut", "prompt": "水"}),
        lan(),
    );
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["detail"]["error_code"], "draw_ai_busy");
    let began = std::time::Instant::now();
    let (status, _) = service.dispatch_json(
        "GET",
        "/api/draw/ai-settings",
        &serde_json::Value::Null,
        DESKTOP,
    );
    assert_eq!(status, 200);
    assert!(
        began.elapsed() < std::time::Duration::from_millis(500),
        "生成进行中其他路由照常即时响应"
    );
    let (status, body) = first.join().unwrap();
    assert_eq!(status, 200, "{body}");
    let (status, _) = generate(
        &service,
        serde_json::json!({"preset": "woodcut", "prompt": "云"}),
        DESKTOP,
    );
    assert_eq!(status, 200, "上一个结束后释放占用");
}

#[test]
fn connection_test_and_model_refresh_use_unified_registry_desktop_only_and_legacy_route_is_gone() {
    let temp = tempfile::tempdir().unwrap();
    let mock = MockUpstream::start(|req| {
        match req.path.as_str() {
        "/api/v1/key" => (200, "{\"data\":{\"label\":\"sk-or-...\"}}".into(), 0),
        "/api/v1/models" => (
            200,
            serde_json::json!({"data": [
                {"id": "vendor/a", "name": "A"},
                {"id": "vendor/b", "name": "B"}
            ]})
            .to_string(),
            0,
        ),
        "/api/v1/images/models" => (
            200,
            serde_json::json!({"data": [
                {"id": "vendor/a", "name": "A", "supported_parameters": {"input_references": {"max": 14}}},
                {"id": "vendor/b", "name": "B"},
            ]})
            .to_string(),
            0,
        ),
        _ => (404, "{}".into(), 0),
    }
    });
    let service = service_with_db(&temp);
    // 已下线 POST /api/draw/ai-test 返回非 2xx 且 0 外发
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-test",
        &serde_json::json!({"action": "test"}),
        DESKTOP,
    );
    assert!(!(200..300).contains(&status), "{body}");
    assert_eq!(mock.requests().len(), 0);

    let (pid, _, _) = configure(&service, &mock.base_url);
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &serde_json::json!({"provider_id": pid}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert!(
        body["result"]["message"]
            .as_str()
            .unwrap()
            .contains("连接正常")
    );
    let key_req = mock
        .requests()
        .into_iter()
        .find(|r| r.path == "/api/v1/key")
        .unwrap();
    assert_eq!(key_req.method, "GET");

    let (status, body) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{pid}/models/refresh"),
        &serde_json::json!({}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert!(body["result"]["discovered_count"].as_u64().unwrap() >= 2);

    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &serde_json::json!({"provider_id": pid}),
        lan(),
    );
    assert_eq!(status, 403);
    assert_eq!(body["detail"]["error_code"], "lan_read_only");
}

/// DA-10：每个图片类预设的后处理产物都能经 `/api/draw/preview` 出 G-code——
/// 剪影 / 印章描出的闭合轮廓按导入矢量（`moss_vector`）走矢量链路，位图按光栅链路，尺寸与建议尺寸一致。
/// `simple_svg` 的 SVG 由前端「导入 SVG」同一套清洗换成矢量数据，那一段由前端测试覆盖。
#[test]
fn every_image_preset_output_generates_gcode_through_draw_preview() {
    let temp = tempfile::tempdir().unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_generated_root(temp.path().to_path_buf());
    let gcode_extent = |res: &serde_json::Value| {
        let file = res["result"]["artifacts"]["gcode_file"].as_str().unwrap();
        let gcode = std::fs::read_to_string(temp.path().join(file)).unwrap();
        assert!(gcode.lines().any(|l| l.starts_with("G1")), "有加工移动");
        laser_core::gcode::motion_extents(&gcode).unwrap().unwrap()
    };
    let ring = ring_image();
    for preset in [
        laser_contracts::draw_ai::CraftStylePreset::LineArt,
        laser_contracts::draw_ai::CraftStylePreset::CutSilhouette,
        laser_contracts::draw_ai::CraftStylePreset::StampSeal,
        laser_contracts::draw_ai::CraftStylePreset::Woodcut,
        laser_contracts::draw_ai::CraftStylePreset::PhotoEngrave,
    ] {
        let result = crate::draw_ai_cloud::post_process(preset, &ring, 40.0, 10.0, false).unwrap();
        let (w, h) = (result.size.width_mm, result.size.height_mm);
        let body = match &result.output {
            laser_contracts::draw_ai::DrawAiOutput::Bitmap { bitmap, .. } => serde_json::json!({
                "image_data_url": bitmap.image_data_url, "material": "椴木", "thickness_mm": 3.0,
                "mode": "raster", "width_mm": w, "height_mm": h,
            }),
            laser_contracts::draw_ai::DrawAiOutput::Svg { svg } => {
                // 把描出的 `M … L … Z` 换成导入矢量数据（与前端 svgImport 的 rings 同形）
                let d = svg
                    .split(" d=\"")
                    .nth(1)
                    .unwrap()
                    .split('"')
                    .next()
                    .unwrap();
                let rings: Vec<Vec<[f64; 2]>> = d
                    .split('Z')
                    .filter(|part| !part.trim().is_empty())
                    .map(|part| {
                        let nums: Vec<f64> = part
                            .split(|c: char| c == 'M' || c == 'L' || c.is_whitespace())
                            .filter(|s| !s.is_empty())
                            .map(|s| s.parse().unwrap())
                            .collect();
                        let mut ring: Vec<[f64; 2]> =
                            nums.chunks(2).map(|p| [p[0], p[1]]).collect();
                        ring.push(ring[0]);
                        ring
                    })
                    .collect();
                assert!(
                    !rings.is_empty()
                        && rings.iter().all(|r| r.len() >= 4 && r.first() == r.last()),
                    "闭合轮廓"
                );
                let cut = result.layer == laser_contracts::draw_ai::DrawLayerTarget::Cut;
                serde_json::json!({
                    "image_data_url": draw_png_placeholder(), "material": "椴木", "thickness_mm": 3.0,
                    "mode": "vector", "vector_style": if cut { "cut" } else { "outline" },
                    "scene_json": {"elements": [{
                        "type": "image", "x": 0, "y": 0, "width": w * 4.0, "height": h * 4.0, "fileId": "ai",
                        "customData": {"moss_vector": {
                            "version": 1, "size": [w, h], "canvas_mm_per_unit": 0.25,
                            "paths": [{"rings": rings, "open": [], "fill": true, "stroke": true}],
                        }},
                    }]},
                })
            }
        };
        let res = post_json(&service, "/api/draw/preview", &body);
        assert_eq!(res["success"], true, "{preset:?}: {res}");
        let e = gcode_extent(&res);
        // 建议尺寸含四周少量白边，刀路沿内容走：落在建议尺寸内且占满大部分；
        // 光栅扫描在 X 方向两端带加减速引线（overscan），X 允许多出几毫米
        let raster = matches!(
            result.output,
            laser_contracts::draw_ai::DrawAiOutput::Bitmap { .. }
        );
        let x_slack = if raster { 4.0 } else { 0.5 };
        assert!(
            e.width() <= w + x_slack
                && e.height() <= h + 0.5
                && e.width() >= w * 0.85
                && e.height() >= h * 0.85,
            "{preset:?} 刀路范围 {e:?} 应落在建议尺寸 {w}×{h} mm 内并占满大部分"
        );
    }
}

fn draw_png_placeholder() -> String {
    super::preview::draw_test_png()
}

/// DA-11：改图把选中位图作为 `input_references` 发出（灰度 PNG、按原图比例选 `aspect_ratio`、用改图模型），
/// 结果按预设清理；只改位图、超大图拦截、失败不返回半成品。
#[test]
fn edit_sends_selected_bitmap_as_reference_and_rejects_non_bitmap_presets() {
    let temp = tempfile::tempdir().unwrap();
    let fail = Arc::new(Mutex::new(false));
    let failing = fail.clone();
    let mock = MockUpstream::start(move |_| {
        if *failing.lock().unwrap() {
            (500, "{\"error\":\"boom\"}".into(), 0)
        } else {
            (200, images_reply(&ring_image()), 0)
        }
    });
    let service = service_with_db(&temp);
    let (pid, scope, rev) = configure_provider(
        &service,
        "openrouter",
        &mock.base_url,
        "sk-or-test-draw-key",
        "vendor/image-model",
        Some("vendor/edit-model"),
        "",
    );
    let source = format!("data:image/png;base64,{}", png_b64(&ring_image()));
    let request = |preset: Option<&str>| {
        let mut body = serde_json::json!({
            "image_data_url": source, "instruction": "加一顶帽子",
            "size": {"width_mm": 60.0, "height_mm": 40.0},
            "expected_target": expected_target_json(&pid, "openrouter", &scope, rev),
        });
        if let Some(preset) = preset {
            body["preset"] = serde_json::json!(preset);
        }
        body
    };
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &request(Some("line_art")),
        lan(),
    );
    assert_eq!(status, 200, "局域网也能改图：{body}");
    assert_eq!(body["result"]["layer"], "image");
    assert_eq!(body["result"]["model"], "vendor/edit-model");
    assert_eq!(body["result"]["output"]["kind"], "bitmap");
    let sent = mock.requests().pop().unwrap();
    assert_eq!(sent.path, "/api/v1/images");
    assert_eq!(sent.body["model"], "vendor/edit-model");
    assert_eq!(sent.body["aspect_ratio"], "3:2", "60×40 mm 选 3:2");
    assert!(sent.body["prompt"].as_str().unwrap().contains("加一顶帽子"));
    let reference = &sent.body["input_references"][0];
    assert_eq!(reference["type"], "image_url");
    assert!(
        reference["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );

    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &request(Some("cut_silhouette")),
        DESKTOP,
    );
    assert_eq!(status, 400, "{body}");
    assert!(body["result"].as_str().unwrap().contains("只能改图片"));
    let (status, body) =
        service.dispatch_json("POST", "/api/draw/ai-edit", &request(None), DESKTOP);
    assert_eq!(status, 200, "不传预设按写实处理：{body}");
    assert_eq!(body["result"]["preset"], "photo_engrave");

    let mut huge = request(None);
    huge["image_data_url"] = serde_json::json!(format!(
        "data:image/png;base64,{}",
        png_b64(&GrayImage::from_pixel(4097, 2, Luma([0])))
    ));
    let before = mock.requests().len();
    let (status, body) = service.dispatch_json("POST", "/api/draw/ai-edit", &huge, DESKTOP);
    assert_eq!(status, 413, "{body}");
    assert_eq!(body["detail"]["error_code"], "image_too_large");
    assert_eq!(mock.requests().len(), before, "超大图不外发");

    *fail.lock().unwrap() = true;
    let (status, body) =
        service.dispatch_json("POST", "/api/draw/ai-edit", &request(None), DESKTOP);
    assert_eq!(status, 502, "{body}");
    assert!(
        body["result"].is_string() && body["result"]["output"].is_null(),
        "失败不返回半成品"
    );
    let (status, _) = service.dispatch_json("POST", "/api/draw/ai-edit", &request(None), DESKTOP);
    assert_eq!(status, 502, "失败后释放占用，可以再试");
}

/// DA-13：线稿勾选“转成单线矢量”后出开放中心线 SVG、落矢量雕刻层，并能经 `/api/draw/preview` 出 G-code；
/// 别的预设带这个开关 400。
#[test]
fn line_art_centerline_becomes_single_stroke_vector_and_generates_gcode() {
    let temp = tempfile::tempdir().unwrap();
    let mock = MockUpstream::start(|_| {
        // 白底上一笔 8 像素粗的 L 形
        let image = GrayImage::from_fn(200, 200, |x, y| {
            let vertical = (20..28).contains(&x) && (20..180).contains(&y);
            let horizontal = (20..180).contains(&x) && (172..180).contains(&y);
            Luma([if vertical || horizontal { 0 } else { 255 }])
        });
        (200, images_reply(&image), 0)
    });
    let service = service_with_db(&temp).with_generated_root(temp.path().to_path_buf());
    configure(&service, &mock.base_url);
    let (status, body) = generate(
        &service,
        serde_json::json!({"preset": "woodcut", "prompt": "x", "centerline": true}),
        DESKTOP,
    );
    assert_eq!(status, 400, "{body}");
    let (status, body) = generate(
        &service,
        serde_json::json!({"preset": "line_art", "prompt": "一条线", "centerline": true, "target_long_side_mm": 40}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    let result = &body["result"];
    assert_eq!(result["layer"], "engrave");
    let svg = result["output"]["svg"].as_str().unwrap();
    assert!(svg.contains("fill=\"none\"") && svg.contains("stroke=\"#000000\""));
    assert_eq!(
        svg.matches('M').count(),
        1,
        "一条中心线，不是两条描边：{svg}"
    );
    assert!(!svg.contains('Z'), "开放折线");

    let d = svg
        .split(" d=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let nums: Vec<f64> = d
        .split(|c: char| c == 'M' || c == 'L' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap())
        .collect();
    let line: Vec<[f64; 2]> = nums.chunks(2).map(|p| [p[0], p[1]]).collect();
    let (w, h) = (
        result["size"]["width_mm"].as_f64().unwrap(),
        result["size"]["height_mm"].as_f64().unwrap(),
    );
    let preview = post_json(
        &service,
        "/api/draw/preview",
        &serde_json::json!({
            "image_data_url": draw_png_placeholder(), "material": "椴木", "thickness_mm": 3.0,
            "mode": "vector", "vector_style": "outline",
            "scene_json": {"elements": [{
                "type": "image", "x": 0, "y": 0, "width": w * 4.0, "height": h * 4.0, "fileId": "ai",
                "customData": {"moss_vector": {
                    "version": 1, "size": [w, h], "canvas_mm_per_unit": 0.25,
                    "paths": [{"rings": [], "open": [line], "fill": false, "stroke": true}],
                }},
            }]},
        }),
    );
    assert_eq!(preview["success"], true, "{preview}");
    let gcode = std::fs::read_to_string(
        temp.path().join(
            preview["result"]["artifacts"]["gcode_file"]
                .as_str()
                .unwrap(),
        ),
    )
    .unwrap();
    let e = laser_core::gcode::motion_extents(&gcode).unwrap().unwrap();
    assert!(
        e.width() <= w + 0.5
            && e.height() <= h + 0.5
            && e.width() > w * 0.7
            && e.height() > h * 0.7,
        "中心线刀路落在建议尺寸内：{e:?} vs {w}×{h}"
    );
    let burns = gcode
        .lines()
        .filter(|l| l.starts_with("G1") && l.contains('S') && !l.contains("S0"))
        .count();
    assert!(burns >= 2, "L 形至少两段出光移动：{burns}");
}

#[test]
fn openai_compat_supports_test_models_generate_b64_and_url_edit_multipart_and_svg() {
    let temp = tempfile::tempdir().unwrap();
    let mut png_raw = std::io::Cursor::new(Vec::new());
    ring_image()
        .write_to(&mut png_raw, image::ImageFormat::Png)
        .unwrap();
    let png_bytes = Arc::new(png_raw.into_inner());
    let return_url = Arc::new(Mutex::new(false));
    let return_url_ref = return_url.clone();
    let png_ref = png_bytes.clone();
    let origin_holder: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    let origin_ref = origin_holder.clone();
    let mock = MockUpstream::start_bytes(move |req| {
        if req.method == "GET" && req.path == "/api/v1/models" {
            assert!(req.headers.contains("authorization: bearer sk-compat-key"));
            return (
                200,
                "application/json",
                serde_json::json!({"data": [{"id": "gpt-image-1"}, {"id": "gpt-4o-mini"}]})
                    .to_string()
                    .into_bytes(),
                0,
            );
        }
        if req.method == "GET" && req.path == "/files/out.png?sig=1" {
            assert!(
                !req.headers.contains("authorization:"),
                "图片下载绝不能携带 API Key：{:?}",
                req.headers
            );
            return (200, "image/png", (*png_ref).clone(), 0);
        }
        if req.method == "POST" && req.path == "/api/v1/images/generations" {
            assert_eq!(req.body["size"], "1024x1024");
            assert!(
                req.body.get("response_format").is_none(),
                "gpt-image-* 首请求须省略 response_format"
            );
            if *return_url_ref.lock().unwrap() {
                let origin = origin_ref.lock().unwrap().clone();
                return (
                    200,
                    "application/json",
                    serde_json::json!({"data": [{"url": format!("{origin}/files/out.png?sig=1")}]})
                        .to_string()
                        .into_bytes(),
                    0,
                );
            }
            return (
                200,
                "application/json",
                images_reply(&ring_image()).into_bytes(),
                0,
            );
        }
        if req.method == "POST" && req.path == "/api/v1/images/edits" {
            assert!(
                req.headers
                    .contains("content-type: multipart/form-data; boundary=moss-"),
                "改图应走 multipart/form-data：{:?}",
                req.headers
            );
            let raw_lossy = String::from_utf8_lossy(&req.raw_body);
            assert!(raw_lossy.contains("name=\"model\"\r\n\r\ngpt-image-edit"));
            assert!(raw_lossy.contains("name=\"n\"\r\n\r\n1"));
            assert!(
                !raw_lossy.contains("name=\"response_format\""),
                "gpt-image-* 改图首请求须省略 response_format"
            );
            assert!(raw_lossy.contains("name=\"image\"; filename=\"image.png\""));
            assert!(req.raw_body.windows(8).any(|w| w == b"\x89PNG\r\n\x1a\n"));
            return (
                200,
                "application/json",
                images_reply(&ring_image()).into_bytes(),
                0,
            );
        }
        if req.method == "POST" && req.path == "/api/v1/chat/completions" {
            return (
                200,
                "application/json",
                serde_json::json!({
                    "choices": [{"message": {"content": "<svg viewBox=\"0 0 100 50\"><rect width=\"100\" height=\"50\"/></svg>"}}]
                })
                .to_string()
                .into_bytes(),
                0,
            );
        }
        (404, "application/json", b"{}".to_vec(), 0)
    });
    let origin = reqwest::Url::parse(&mock.base_url)
        .unwrap()
        .origin()
        .ascii_serialization();
    *origin_holder.lock().unwrap() = origin;

    let service = service_with_db(&temp);
    let (pid, scope, _initial_rev) = configure_provider(
        &service,
        "openai_compat",
        &mock.base_url,
        "sk-compat-key",
        "gpt-image-1",
        Some("gpt-image-edit"),
        "gpt-4o-mini",
    );

    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &serde_json::json!({"provider_id": pid}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    let (status, body) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{pid}/models/refresh"),
        &serde_json::json!({}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["discovered_count"], 2);
    let rev = body["result"]["registry_revision"].as_u64().unwrap();

    // b64_json 生图
    let (status, body) = generate(
        &service,
        serde_json::json!({"preset": "woodcut", "prompt": "猫"}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["output"]["kind"], "bitmap");

    // URL 兜底下载生图
    *return_url.lock().unwrap() = true;
    let (status, body) = generate(
        &service,
        serde_json::json!({"preset": "woodcut", "prompt": "狗"}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["output"]["kind"], "bitmap");

    // multipart 改图
    let source = format!("data:image/png;base64,{}", png_b64(&ring_image()));
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &serde_json::json!({
            "image_data_url": source,
            "instruction": "加一顶帽子",
            "size": {"width_mm": 40.0, "height_mm": 40.0},
            "expected_target": expected_target_json(&pid, "openai_compat", &scope, rev),
        }),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["model"], "gpt-image-edit");

    // simple_svg
    let (status, body) = generate(
        &service,
        serde_json::json!({"preset": "simple_svg", "prompt": "门牌"}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["output"]["kind"], "svg");
}

#[test]
fn dashscope_normalizes_origin_and_supports_multimodal_gen_edit_and_compatible_text() {
    let temp = tempfile::tempdir().unwrap();
    let mut png_raw = std::io::Cursor::new(Vec::new());
    ring_image()
        .write_to(&mut png_raw, image::ImageFormat::Png)
        .unwrap();
    let png_bytes = Arc::new(png_raw.into_inner());
    let png_ref = png_bytes.clone();
    let origin_holder: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    let origin_ref = origin_holder.clone();

    let mock = MockUpstream::start_bytes(move |req| {
        if req.method == "GET" && req.path == "/compatible-mode/v1/models" {
            assert!(req.headers.contains("authorization: bearer sk-dash-key"));
            return (
                200,
                "application/json",
                serde_json::json!({"data": [{"id": "qwen-image-plus"}, {"id": "qwen-turbo"}]})
                    .to_string()
                    .into_bytes(),
                0,
            );
        }
        if req.method == "GET" && req.path == "/files/dash.png?Expires=1" {
            assert!(!req.headers.contains("authorization:"));
            return (200, "image/png", (*png_ref).clone(), 0);
        }
        if req.method == "POST"
            && req.path == "/api/v1/services/aigc/multimodal-generation/generation"
        {
            let content = req
                .body
                .pointer("/input/messages/0/content")
                .and_then(serde_json::Value::as_array)
                .unwrap();
            assert_eq!(req.body["parameters"]["watermark"], false);
            if content.len() == 1 {
                // 文生图：返回临时 URL
                assert_eq!(req.body["parameters"]["size"], "1024*1024");
                assert_eq!(req.body["parameters"]["prompt_extend"], false);
                let origin = origin_ref.lock().unwrap().clone();
                return (
                    200,
                    "application/json",
                    serde_json::json!({
                        "output": {
                            "choices": [{
                                "message": {"content": [{"image": format!("{origin}/files/dash.png?Expires=1")}]}
                            }]
                        }
                    })
                    .to_string()
                    .into_bytes(),
                    0,
                );
            }
            // 图生图：返回 data URL
            assert!(
                content[0]["image"]
                    .as_str()
                    .unwrap()
                    .starts_with("data:image/png;base64,")
            );
            let data_url = format!("data:image/png;base64,{}", png_b64(&ring_image()));
            return (
                200,
                "application/json",
                serde_json::json!({
                    "output": {
                        "choices": [{
                            "message": {"content": [{"image": data_url}]}
                        }]
                    }
                })
                .to_string()
                .into_bytes(),
                0,
            );
        }
        if req.method == "POST" && req.path == "/compatible-mode/v1/chat/completions" {
            return (
                200,
                "application/json",
                serde_json::json!({
                    "choices": [{"message": {"content": "<svg viewBox=\"0 0 60 60\"><circle cx=\"30\" cy=\"30\" r=\"20\"/></svg>"}}]
                })
                .to_string()
                .into_bytes(),
                0,
            );
        }
        (404, "application/json", b"{}".to_vec(), 0)
    });
    let origin = reqwest::Url::parse(&mock.base_url)
        .unwrap()
        .origin()
        .ascii_serialization();
    *origin_holder.lock().unwrap() = origin.clone();

    let service = service_with_db(&temp);
    // 故意传入带 /compatible-mode/v1 后缀的 base_url，后端按源站自动规范化
    let base_with_suffix = format!("{origin}/compatible-mode/v1");
    let (pid, scope, rev) = configure_provider(
        &service,
        "dashscope",
        &base_with_suffix,
        "sk-dash-key",
        "qwen-image-plus",
        Some("qwen-image-edit-plus"),
        "qwen-turbo",
    );

    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &serde_json::json!({"provider_id": pid}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");

    let (status, body) = generate(
        &service,
        serde_json::json!({"preset": "line_art", "prompt": "祥云"}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["output"]["kind"], "bitmap");

    let source = format!("data:image/png;base64,{}", png_b64(&ring_image()));
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &serde_json::json!({
            "image_data_url": source,
            "instruction": "去掉多余背景",
            "size": {"width_mm": 50.0, "height_mm": 50.0},
            "expected_target": expected_target_json(&pid, "dashscope", &scope, rev),
        }),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["model"], "qwen-image-edit-plus");

    let (status, body) = generate(
        &service,
        serde_json::json!({"preset": "simple_svg", "prompt": "圆形徽章"}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["output"]["kind"], "svg");
}

#[test]
fn service_change_guards_old_key_and_edit_rejects_mismatched_expected_target() {
    let temp = tempfile::tempdir().unwrap();
    let mock = MockUpstream::start(|_| (200, images_reply(&ring_image()), 0));
    let service = service_with_db(&temp);
    let (pid, scope, rev) = configure(&service, &mock.base_url);

    // 已有密钥时直接切换协议或源站且 key_action=keep → 400 binding_scope_changed_requires_key_reset，防旧密钥发给新服务
    let (status, body) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{pid}"),
        &serde_json::json!({
            "name": "Draw-dashscope",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": "https://dashscope.aliyuncs.com",
            "key_requirement": "required",
            "key_action": {"action": "keep"},
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(status, 400, "{body}");
    assert_eq!(
        body["detail"]["error_code"],
        "binding_scope_changed_requires_key_reset"
    );

    // 带错 protocol、错 binding_scope 或旧 registry_revision 调 ai-edit → 409 draw_ai_target_changed 且零上游请求
    let source = format!("data:image/png;base64,{}", png_b64(&ring_image()));
    let before = mock.requests().len();
    for bad_target in [
        expected_target_json(&pid, "openai_compat", &scope, rev),
        serde_json::json!({
            "provider_id": pid,
            "protocol": "openrouter",
            "binding_scope": {
                "protocol": "openrouter",
                "canonical_origin": "https://other.example.com:443",
                "approved_service_path_prefix": "/v1",
            },
            "registry_revision": rev,
        }),
        expected_target_json(&pid, "openrouter", &scope, rev + 99),
    ] {
        let (status, body) = service.dispatch_json(
            "POST",
            "/api/draw/ai-edit",
            &serde_json::json!({
                "image_data_url": source,
                "instruction": "加顶帽子",
                "size": {"width_mm": 40.0, "height_mm": 40.0},
                "expected_target": bad_target,
            }),
            DESKTOP,
        );
        assert_eq!(status, 409, "{body}");
        assert_eq!(body["detail"]["error_code"], "draw_ai_target_changed");
    }
    assert_eq!(mock.requests().len(), before, "目标不匹配不得外发图片");
}

#[test]
fn ai_parse_instruction_parses_compound_actions_downgrades_invalid_and_redacts_trace() {
    let temp = tempfile::tempdir().unwrap();
    let reply_content = Arc::new(Mutex::new(
        "```json\n{\"route\":\"local\",\"actions\":[{\"action\":\"scale_to_mm\",\"width_mm\":80},{\"action\":\"move_to_layer\",\"layer\":\"cut\"}]}\n```".to_owned(),
    ));
    let reply_ref = reply_content.clone();
    let mock = MockUpstream::start(move |req| {
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/api/v1/chat/completions");
        let content = reply_ref.lock().unwrap().clone();
        (
            200,
            serde_json::json!({"choices": [{"message": {"content": content}}]}).to_string(),
            0,
        )
    });
    let service = service_with_db(&temp);
    let trace_dir = service.process_trace().expect("默认启用过程记录").dir();
    configure(&service, &mock.base_url);

    // 1. 复合指令（含 markdown 代码块围栏）+ 局域网允许调用
    let secret_phrase = "缩到 80mm 宽并挪到切割层-私密描述";
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-parse-instruction",
        &serde_json::json!({
            "instruction": secret_phrase,
            "is_bitmap": false,
            "current_width_mm": 40.0,
            "current_height_mm": 20.0,
            "surface_only_material": false,
        }),
        lan(),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["route"], "local");
    let actions = body["result"]["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0]["action"], "scale_to_mm");
    assert_eq!(actions[0]["width_mm"], 80.0);
    assert_eq!(actions[1]["action"], "move_to_layer");
    assert_eq!(actions[1]["layer"], "cut");

    // 2. 验证过程记录只记指令字符数与解析动作类型，不落盘指令原文
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut trace_text = String::new();
    while std::time::Instant::now() < deadline {
        trace_text.clear();
        if let Ok(entries) = std::fs::read_dir(&trace_dir) {
            for entry in entries.flatten() {
                let p = entry.path().join("timeline.jsonl");
                if let Ok(text) = std::fs::read_to_string(p) {
                    trace_text.push_str(&text);
                }
            }
        }
        if trace_text.contains("\"scale_to_mm\"") && trace_text.contains("\"instruction_chars\"") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        trace_text.contains("\"instruction_chars\""),
        "应记录指令字符数：{trace_text}"
    );
    assert!(
        trace_text.contains("\"scale_to_mm\"") && trace_text.contains("\"move_to_layer\""),
        "应记录动作类型：{trace_text}"
    );
    assert!(
        !trace_text.contains("私密描述"),
        "绝不能落盘指令原文：{trace_text}"
    );

    // 3. 显式返回 {"route":"semantic_edit"} 时正常返回 200 semantic_edit
    *reply_content.lock().unwrap() = r#"{"route":"semantic_edit"}"#.to_owned();
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-parse-instruction",
        &serde_json::json!({
            "instruction": "把猫变可爱",
            "is_bitmap": true,
            "surface_only_material": false,
        }),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["route"], "semantic_edit");

    // 4. 模型返回空正文 / 坏 JSON / 越界尺寸 / 超过 3 步 / 未知字段 → 一律 502 draw_ai_invalid_output 中止，绝不静默升级收费重绘
    for bad in [
        "",
        "不是 JSON",
        r#"["semantic_edit"]"#,
        r#"{"route":"local","actions":[["thicken"]]}"#,
        r#"{"route":"local","actions":[{"action":"scale_to_mm","width_mm":5000}]}"#,
        r#"{"route":"local","actions":[{"action":"thicken"},{"action":"thin"},{"action":"denoise"},{"action":"thicken"}]}"#,
        r#"{"route":"local","actions":[{"action":"thicken","extra":1}]}"#,
    ] {
        *reply_content.lock().unwrap() = bad.to_owned();
        let (status, body) = service.dispatch_json(
            "POST",
            "/api/draw/ai-parse-instruction",
            &serde_json::json!({
                "instruction": "把猫变可爱",
                "is_bitmap": true,
                "surface_only_material": false,
            }),
            DESKTOP,
        );
        assert_eq!(status, 502, "{bad}: {body}");
        assert_eq!(
            body["detail"]["error_code"], "draw_ai_invalid_output",
            "{bad}"
        );
    }
}

#[test]
fn corrupted_registry_and_unbound_slots_refuse_outbound_requests_without_leaking_key() {
    let temp = tempfile::tempdir().unwrap();
    let mock = MockUpstream::start(|_| (200, r#"{"data":[]}"#.to_owned(), 0));
    let service = service_with_db(&temp);

    // 1) 未绑定槽位且存在旧 draw_ai_api_key + settings.json["draw_ai"] → 409 draw_ai_not_configured 且 0 外发
    service
        .runtime_db
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .set_secret("draw_ai_api_key", "sk-legacy-never-send", 1.0)
        .unwrap();
    std::fs::write(
        laser_runtime::settings_store::settings_path(temp.path()),
        serde_json::json!({
            "draw_ai": {
                "enabled": true,
                "provider": "openrouter",
                "base_url": mock.base_url,
                "image_model": "model-a",
                "svg_model": "model-b"
            }
        })
        .to_string(),
    )
    .unwrap();
    let (st_unb, body_unb) = service.dispatch_json(
        "POST",
        "/api/draw/ai-parse-instruction",
        &serde_json::json!({
            "instruction": "宽改成 80mm",
            "is_bitmap": false,
            "surface_only_material": false,
        }),
        DESKTOP,
    );
    assert_eq!(st_unb, 409, "{body_unb}");
    assert_eq!(body_unb["detail"]["error_code"], "draw_ai_not_configured");
    assert_eq!(mock.requests().len(), 0);

    // 2) 绑定账本后破坏 SQLite 绑定范围 JSON → 全部出站请求 fail-closed 400 invalid_settings 且 0 外发
    let (pid, _, _) = configure(&service, &mock.base_url);
    service
        .runtime_db
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .test_execute_batch("UPDATE ai_providers SET binding_scope_json = '{';")
        .unwrap();

    let (status_parse, body_parse) = service.dispatch_json(
        "POST",
        "/api/draw/ai-parse-instruction",
        &serde_json::json!({
            "instruction": "宽改成 80mm",
            "is_bitmap": false,
            "surface_only_material": false,
        }),
        DESKTOP,
    );
    assert_eq!(status_parse, 400, "{body_parse}");
    assert_eq!(body_parse["detail"]["error_code"], "invalid_settings");
    let (status_test, body_test) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &serde_json::json!({"provider_id": pid}),
        DESKTOP,
    );
    assert_eq!(status_test, 500, "{body_test}");
    assert_eq!(
        body_test["detail"]["error_code"],
        "registry_corrupted_or_inconsistent"
    );
    assert_eq!(
        mock.requests().len(),
        0,
        "账本损坏时严禁携带已有密钥向任何远端发请求"
    );
}

#[test]
fn draw_ai_text_and_images_handle_thinking_max_completion_gpt_image_and_http_200_errors() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let temp = tempfile::tempdir().unwrap();
    let png_b64 = draw_png_placeholder()
        .strip_prefix("data:image/png;base64,")
        .unwrap()
        .to_owned();
    let call_idx = Arc::new(AtomicUsize::new(0));
    let mode = Arc::new(Mutex::new("parse_max_comp".to_owned()));
    let mode_ref = mode.clone();
    let idx_ref = call_idx.clone();
    let png_ref = png_b64.clone();

    let mock = MockUpstream::start(move |_req| {
        let n = idx_ref.fetch_add(1, Ordering::SeqCst);
        let cur_mode = mode_ref.lock().unwrap().clone();
        match cur_mode.as_str() {
            "parse_max_comp" => {
                if n == 0 {
                    (
                        400,
                        r#"{"error":{"message":"Unsupported parameter: 'max_tokens' is not supported. Use 'max_completion_tokens' instead."}}"#.to_owned(),
                        0,
                    )
                } else {
                    (
                        200,
                        serde_json::json!({
                            "choices": [{
                                "finish_reason": "stop",
                                "message": {
                                    "content": [
                                        {"type": "thinking", "text": "先分析一下用户要求"},
                                        {"type": "text", "text": "<think>再想一步</think>{\"route\":\"local\",\"actions\":[{\"action\":\"scale_to_mm\",\"width_mm\":80}]}"}
                                    ]
                                }
                            }]
                        })
                        .to_string(),
                        0,
                    )
                }
            }
            "parse_length_retry" => {
                if n == 0 {
                    (
                        200,
                        r#"{"choices":[{"finish_reason":"length","message":{"content":""}}],"usage":{"completion_tokens_details":{"reasoning_tokens":512}}}"#.to_owned(),
                        0,
                    )
                } else {
                    (
                        200,
                        r#"{"choices":[{"finish_reason":"stop","message":{"content":"{\"route\":\"local\",\"actions\":[{\"action\":\"denoise\"}]}"}}]}"#.to_owned(),
                        0,
                    )
                }
            }
            "http_200_error" => (
                200,
                r#"{"error":{"message":"invalid api key"}}"#.to_owned(),
                0,
            ),
            "svg_with_think" => (
                200,
                serde_json::json!({
                    "choices": [{
                        "finish_reason": "stop",
                        "message": {
                            "content": "<THINK>示例 <svg viewBox=\"0 0 1 1\"><rect width=\"1\" height=\"1\"/></svg></THINK><svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 40 40\"><circle cx=\"20\" cy=\"20\" r=\"15\" fill=\"none\" stroke=\"#000\"/></svg>"
                        }
                    }]
                })
                .to_string(),
                0,
            ),
            "test_ok_code_zero" => (
                200,
                r#"{"code":"0","message":"ok","error":null,"data":[]}"#.to_owned(),
                0,
            ),
            "test_ok_code_200" => (
                200,
                r#"{"code":"200","message":"success","data":[]}"#.to_owned(),
                0,
            ),
            "test_err_numeric_code" => (
                200,
                r#"{"code":401,"message":"invalid api key"}"#.to_owned(),
                0,
            ),
            "test_err_output_null" => (
                200,
                r#"{"output":null,"code":"InvalidApiKey","message":"bad key"}"#.to_owned(),
                0,
            ),
            "test_err_success_false" => (
                200,
                r#"{"success":false,"message":"unauthorized"}"#.to_owned(),
                0,
            ),
            "gpt_image_direct" => (
                200,
                serde_json::json!({"data": [{"b64_json": png_ref}]}).to_string(),
                0,
            ),
            "compat_resp_fmt_retry" => {
                if n == 0 {
                    (
                        400,
                        r#"{"error":{"message":"Unknown parameter: 'response_format'."}}"#
                            .to_owned(),
                        0,
                    )
                } else {
                    (
                        200,
                        serde_json::json!({"data": [{"b64_json": png_ref}]}).to_string(),
                        0,
                    )
                }
            }
            "compat_500_no_retry" => (500, r#"{"error":{"message":"internal"}}"#.to_owned(), 0),
            _ => (500, "{}".to_owned(), 0),
        }
    });

    let service = service_with_db(&temp);
    let (pid, scope, mut rev) = configure_provider(
        &service,
        "openai_compat",
        &mock.base_url,
        "sk-test-compat-key",
        "gpt-image-2.6-flare",
        Some("gpt-image-2.6-flare"),
        "think-model-unique-1",
    );
    let mut rebind_compat_image = |image_model: &str| {
        let (st, b) = service.dispatch_json(
            "PUT",
            "/api/ai/slots/draw_image",
            &serde_json::json!({
                "binding": {
                    "mode": "registry_ref",
                    "provider_id": pid,
                    "model_id": image_model,
                    "expected_binding_scope": scope,
                    "extras": {"edit_model_id": image_model},
                },
                "expected_registry_revision": rev,
            }),
            DESKTOP,
        );
        assert_eq!(st, 200, "{b}");
        rev = b["result"]["registry_revision"].as_u64().unwrap();
    };

    // 1) ai-parse-instruction：不带 temperature，512 起步，400 max_tokens 切 max_completion_tokens，
    //    并正确解析数组 content + 剥离 <think>
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-parse-instruction",
        &serde_json::json!({
            "instruction": "宽改成 80mm",
            "is_bitmap": false,
            "surface_only_material": false,
        }),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["actions"][0]["width_mm"], 80.0);
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 2);
    let r0 = &reqs[0].body;
    let r1 = &reqs[1].body;
    assert!(
        r0.get("temperature").is_none(),
        "解析请求不得硬传 temperature"
    );
    assert_eq!(r0["max_tokens"], 512);
    assert!(r1.get("max_tokens").is_none());
    assert_eq!(r1["max_completion_tokens"], 512);

    // 2) 隐藏推理耗尽 512 → 放宽至 2048 重试 1 次成功
    *mode.lock().unwrap() = "parse_length_retry".to_owned();
    call_idx.store(0, Ordering::SeqCst);
    let before = mock.requests().len();
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-parse-instruction",
        &serde_json::json!({
            "instruction": "去杂点",
            "is_bitmap": true,
            "surface_only_material": false,
        }),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["actions"][0]["action"], "denoise");
    let reqs = mock.requests();
    assert_eq!(reqs.len() - before, 2);
    let r_len = &reqs[before + 1].body;
    assert_eq!(r_len["max_completion_tokens"], 2048);

    // 3) HTTP 200 内嵌 error：测试连接和指令解析均返回 502（绝不误报可用或升级重绘）
    *mode.lock().unwrap() = "http_200_error".to_owned();
    call_idx.store(0, Ordering::SeqCst);
    let (st_test, body_test) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &serde_json::json!({"provider_id": pid}),
        DESKTOP,
    );
    assert_eq!(st_test, 502, "{body_test}");
    assert_eq!(body_test["detail"]["error_code"], "provider_test_failed");
    let (st_parse, body_parse) = service.dispatch_json(
        "POST",
        "/api/draw/ai-parse-instruction",
        &serde_json::json!({
            "instruction": "加粗",
            "is_bitmap": true,
            "surface_only_material": false,
        }),
        DESKTOP,
    );
    assert_eq!(st_parse, 502, "{body_parse}");
    assert_eq!(
        body_parse["detail"]["error_code"],
        "draw_ai_upstream_failed"
    );

    // 4) SimpleSvg 剥离 <think> 里的示例 <svg>，正确提取真实输出 <circle>
    *mode.lock().unwrap() = "svg_with_think".to_owned();
    let (st_svg, body_svg) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &serde_json::json!({
            "preset": "simple_svg",
            "prompt": "一个圆环",
            "target_long_side_mm": 40.0,
        }),
        DESKTOP,
    );
    assert_eq!(st_svg, 200, "{body_svg}");
    let svg = body_svg["result"]["output"]["svg"].as_str().unwrap();
    assert!(
        svg.contains("<circle"),
        "应跳过 <think> 内假示例提取真实 SVG：{svg}"
    );
    assert!(
        !svg.contains("<rect"),
        "不得把 <think> 内的示例 SVG 误当成品：{svg}"
    );

    // 5) OpenAiCompat + gpt-image-2.6-flare：首请求即省略 response_format（仅 1 次请求）
    *mode.lock().unwrap() = "gpt_image_direct".to_owned();
    let before = mock.requests().len();
    let (st_img, body_img) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &serde_json::json!({
            "preset": "photo_engrave",
            "prompt": "小猫",
            "target_long_side_mm": 50.0,
        }),
        DESKTOP,
    );
    assert_eq!(st_img, 200, "{body_img}");
    let reqs = mock.requests();
    assert_eq!(reqs.len() - before, 1);
    let img_req = &reqs[before].body;
    assert!(
        img_req.get("response_format").is_none(),
        "gpt-image-* 首请求应直接省略 response_format"
    );

    // 6) 未知兼容生图模型遇 400 Unknown parameter response_format → 去参重试 1 次成功；500 绝不重试防重复计费
    rebind_compat_image("custom-flux-proxy");
    *mode.lock().unwrap() = "compat_resp_fmt_retry".to_owned();
    call_idx.store(0, Ordering::SeqCst);
    let before = mock.requests().len();
    let (st_retry, body_retry) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &serde_json::json!({
            "preset": "photo_engrave",
            "prompt": "小狗",
            "target_long_side_mm": 50.0,
        }),
        DESKTOP,
    );
    assert_eq!(st_retry, 200, "{body_retry}");
    let reqs = mock.requests();
    assert_eq!(reqs.len() - before, 2);
    let r_a = &reqs[before].body;
    let r_b = &reqs[before + 1].body;
    assert_eq!(r_a["response_format"], "b64_json");
    assert!(r_b.get("response_format").is_none());

    *mode.lock().unwrap() = "compat_500_no_retry".to_owned();
    call_idx.store(0, Ordering::SeqCst);
    let before = mock.requests().len();
    let (st_500, _) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &serde_json::json!({
            "preset": "photo_engrave",
            "prompt": "小鸟",
            "target_long_side_mm": 50.0,
        }),
        DESKTOP,
    );
    assert_eq!(st_500, 502);
    assert_eq!(
        mock.requests().len() - before,
        1,
        "生图遇到 500 绝不得自动重试，避免重复计费"
    );

    // 7) edit_multipart 遇 400 Unknown parameter response_format → 重建 multipart 去参重试 1 次成功
    *mode.lock().unwrap() = "compat_resp_fmt_retry".to_owned();
    call_idx.store(0, Ordering::SeqCst);
    let before = mock.requests().len();
    let (st_edit_retry, body_edit_retry) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &serde_json::json!({
            "image_data_url": draw_png_placeholder(),
            "instruction": "加一顶帽子",
            "size": {"width_mm": 40.0, "height_mm": 40.0},
            "expected_target": expected_target_json(&pid, "openai_compat", &scope, rev),
        }),
        DESKTOP,
    );
    assert_eq!(st_edit_retry, 200, "{body_edit_retry}");
    assert_eq!(
        mock.requests().len() - before,
        2,
        "edit_multipart 遇 400 response_format 应去参重试 1 次"
    );

    // 8) HTTP 200 内嵌错误分类：成功码 "0"/"200" 与 error:null 不误杀；数值错误码 401、output:null+code 与 success:false 必拦
    for ok_mode in ["test_ok_code_zero", "test_ok_code_200"] {
        *mode.lock().unwrap() = ok_mode.to_owned();
        let (st, b) = service.dispatch_json(
            "POST",
            "/api/ai/providers/test",
            &serde_json::json!({"provider_id": pid}),
            DESKTOP,
        );
        assert_eq!(st, 200, "{ok_mode} 不应被误杀：{b}");
    }
    for err_mode in [
        "test_err_numeric_code",
        "test_err_output_null",
        "test_err_success_false",
    ] {
        *mode.lock().unwrap() = err_mode.to_owned();
        let (st, b) = service.dispatch_json(
            "POST",
            "/api/ai/providers/test",
            &serde_json::json!({"provider_id": pid}),
            DESKTOP,
        );
        assert_eq!(st, 502, "{err_mode} 必须被拒收：{b}");
        assert_eq!(b["detail"]["error_code"], "provider_test_failed");
    }

    // 9) summary_only 非 2xx 过程记录仅附白名单 error_code，不含提示词与上游原文
    let trace_dir = service.process_trace().expect("默认启用过程记录").dir();
    *mode.lock().unwrap() = "compat_500_no_retry".to_owned();
    let (st_traced, _) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &serde_json::json!({
            "preset": "photo_engrave",
            "prompt": "秘密画布描述不要落盘",
            "target_long_side_mm": 50.0,
        }),
        DESKTOP,
    );
    assert_eq!(st_traced, 502);
    let mut trace_dump = String::new();
    for _ in 0..40 {
        let mut found = String::new();
        if let Ok(days) = std::fs::read_dir(&trace_dir) {
            for day in days.flatten() {
                if let Ok(text) = std::fs::read_to_string(day.path().join("timeline.jsonl")) {
                    found.push_str(&text);
                }
            }
        }
        if found.contains("\"error_code\":\"draw_ai_upstream_failed\"") {
            trace_dump = found;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        trace_dump.contains("\"error_code\":\"draw_ai_upstream_failed\""),
        "summary_only 非 2xx 应写入白名单 error_code：{trace_dump}"
    );
    assert!(
        !trace_dump.contains("秘密画布描述"),
        "不得落盘提示词原文：{trace_dump}"
    );
}
