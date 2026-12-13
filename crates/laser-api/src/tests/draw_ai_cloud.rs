//! 创作画板 AI 生图配置、测试连接与生成（DA-07 / DA-08a）路由测试。上游全部是本机回环桩，不连真实服务。

use super::*;
use image::{GrayImage, Luma};
use std::sync::{Arc, Mutex};

type Handler = dyn Fn(&Recorded) -> (u16, String, u64) + Send + Sync;

#[derive(Debug, Clone)]
struct Recorded {
    method: String,
    path: String,
    headers: String,
    body: serde_json::Value,
}

/// 回环 HTTP 桩：每个连接一个线程，按处理函数返回 (状态码, 正文, 延迟毫秒)。
struct MockUpstream {
    base_url: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl MockUpstream {
    fn start(handler: impl Fn(&Recorded) -> (u16, String, u64) + Send + Sync + 'static) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!(
            "http://127.0.0.1:{}/api/v1",
            listener.local_addr().unwrap().port()
        );
        let requests = Arc::new(Mutex::new(Vec::new()));
        let handler: Arc<Handler> = Arc::new(handler);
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
                    let recorded = Recorded {
                        method: parts.next().unwrap_or_default().to_owned(),
                        path: parts.next().unwrap_or_default().to_owned(),
                        headers: head.to_lowercase(),
                        body: serde_json::from_slice(&buf[head_end..])
                            .unwrap_or(serde_json::Value::Null),
                    };
                    log.lock().unwrap().push(recorded.clone());
                    let (status, body, delay) = handler(&recorded);
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                    let location = if (300..400).contains(&status) {
                        "Location: /api/v1/elsewhere\r\n"
                    } else {
                        ""
                    };
                    let reply = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(reply.as_bytes());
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

fn configure(service: &ApiService, base_url: &str) {
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-settings",
        &serde_json::json!({
            "settings": {
                "enabled": true,
                "provider": "openrouter",
                "base_url": base_url,
                "image_model": "vendor/image-model",
                "edit_model": "",
                "svg_model": "vendor/text-model",
            },
            "api_key": "sk-or-test-draw-key",
        }),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
}

fn generate(
    service: &ApiService,
    body: serde_json::Value,
    caller: laser_contracts::CallerContext,
) -> (u16, serde_json::Value) {
    service.dispatch_json("POST", "/api/draw/ai-generate", &body, caller)
}

#[test]
fn settings_default_off_persist_without_key_in_json_and_only_desktop_can_edit() {
    let temp = tempfile::tempdir().unwrap();
    let service = service_with_db(&temp);
    let (status, body) = service.dispatch_json(
        "GET",
        "/api/draw/ai-settings",
        &serde_json::Value::Null,
        DESKTOP,
    );
    assert_eq!(status, 200);
    assert_eq!(body["result"]["settings"]["enabled"], false, "默认关闭");
    assert_eq!(
        body["result"]["settings"]["base_url"],
        "https://openrouter.ai/api/v1"
    );
    assert_eq!(body["result"]["has_key"], false);
    assert_eq!(body["result"]["can_edit"], true);

    let (_, body) = service.dispatch_json(
        "GET",
        "/api/draw/ai-settings",
        &serde_json::Value::Null,
        lan(),
    );
    assert_eq!(body["result"]["can_edit"], false, "手机只能看是否已配置");

    configure(&service, "https://openrouter.ai/api/v1");
    let json = std::fs::read_to_string(temp.path().join("settings.json")).unwrap();
    assert!(json.contains("\"draw_ai\""));
    assert!(json.contains("vendor/image-model"));
    assert!(
        !json.contains("sk-or-test-draw-key"),
        "密钥不进 settings.json"
    );

    // 重启（新服务实例、同一运行目录与数据库）后仍在
    drop(service);
    let restarted = service_with_db(&temp);
    let (_, body) = restarted.dispatch_json(
        "GET",
        "/api/draw/ai-settings",
        &serde_json::Value::Null,
        DESKTOP,
    );
    assert_eq!(body["result"]["settings"]["enabled"], true);
    assert_eq!(body["result"]["has_key"], true);
    assert!(
        !body.to_string().contains("sk-or-test-draw-key"),
        "接口不回密钥"
    );

    // 局域网写入被只读门禁挡下；语音等调用方由本路由挡下
    let (status, body) = restarted.dispatch_json(
        "POST",
        "/api/draw/ai-settings",
        &serde_json::json!({"delete_api_key": true}),
        lan(),
    );
    assert_eq!(status, 403);
    assert_eq!(body["detail"]["error_code"], "lan_read_only");
    let (status, body) = restarted.dispatch_json(
        "POST",
        "/api/draw/ai-settings",
        &serde_json::json!({"delete_api_key": true}),
        laser_contracts::CallerContext::McpBridge,
    );
    assert_eq!(status, 403);
    assert_eq!(body["detail"]["error_code"], "settings_read_only");

    let (status, body) = restarted.dispatch_json(
        "POST",
        "/api/draw/ai-settings",
        &serde_json::json!({"delete_api_key": true}),
        DESKTOP,
    );
    assert_eq!(status, 200);
    assert_eq!(body["result"]["has_key"], false);
}

#[test]
fn settings_validation_rejects_bad_address_unknown_fields_and_bad_keys() {
    let temp = tempfile::tempdir().unwrap();
    let service = service_with_db(&temp);
    for bad in [
        serde_json::json!({"settings": {"base_url": "http://example.com/api/v1"}}),
        serde_json::json!({"settings": {"base_url": "https://user:pw@openrouter.ai/api/v1"}}),
        serde_json::json!({"settings": {"enabled": true, "surprise": 1}}),
        serde_json::json!({"api_key": "has space"}),
        serde_json::json!({"api_key": "sk", "delete_api_key": true}),
        serde_json::json!({"whatever": true}),
    ] {
        let (status, body) = service.dispatch_json("POST", "/api/draw/ai-settings", &bad, DESKTOP);
        assert_eq!(status, 400, "{bad} → {body}");
        assert_eq!(body["detail"]["error_code"], "invalid_settings", "{bad}");
    }
}

#[test]
fn generate_requires_enabled_key_and_model_but_lan_may_call() {
    let temp = tempfile::tempdir().unwrap();
    let service = service_with_db(&temp);
    let request = serde_json::json!({"preset": "line_art", "prompt": "一只猫"});
    let (status, body) = generate(&service, request.clone(), lan());
    assert_eq!(status, 409, "局域网能调到路由本身：{body}");
    assert_eq!(body["detail"]["error_code"], "draw_ai_disabled");

    let (status, _) = service.dispatch_json(
        "POST",
        "/api/draw/ai-settings",
        &serde_json::json!({"settings": {"enabled": true}}),
        DESKTOP,
    );
    assert_eq!(status, 200);
    let (status, body) = generate(&service, request, lan());
    assert_eq!(status, 409);
    assert_eq!(body["detail"]["error_code"], "draw_ai_not_configured");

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
fn connection_test_and_model_list_are_desktop_only() {
    let temp = tempfile::tempdir().unwrap();
    let mock = MockUpstream::start(|req| {
        match req.path.as_str() {
        "/api/v1/key" => (200, "{\"data\":{\"label\":\"sk-or-...\"}}".into(), 0),
        "/api/v1/images/models" => (
            200,
            serde_json::json!({"data": [
                {"id": "vendor/a", "name": "A", "supported_parameters": {"input_references": {"max": 14}}},
                {"id": "vendor/b", "name": "B"},
                {"name": "no id"},
            ]})
            .to_string(),
            0,
        ),
        _ => (404, "{}".into(), 0),
    }
    });
    let service = service_with_db(&temp);
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-test",
        &serde_json::json!({"action": "test"}),
        DESKTOP,
    );
    assert_eq!(status, 409, "没有密钥：{body}");
    configure(&service, &mock.base_url);
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-test",
        &serde_json::json!({"action": "test"}),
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
        "/api/draw/ai-test",
        &serde_json::json!({"action": "models"}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["result"]["models"],
        serde_json::json!([
            {"id": "vendor/a", "name": "A", "supports_edit": true},
            {"id": "vendor/b", "name": "B", "supports_edit": false},
        ])
    );
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-test",
        &serde_json::json!({"action": "test"}),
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
    configure(&service, &mock.base_url);
    let (status, _) = service.dispatch_json(
        "POST",
        "/api/draw/ai-settings",
        &serde_json::json!({"settings": {
            "enabled": true, "provider": "openrouter", "base_url": mock.base_url,
            "image_model": "vendor/image-model", "edit_model": "vendor/edit-model", "svg_model": ""
        }}),
        DESKTOP,
    );
    assert_eq!(status, 200);
    let source = format!("data:image/png;base64,{}", png_b64(&ring_image()));
    let request = |preset: Option<&str>| {
        let mut body = serde_json::json!({
            "image_data_url": source, "instruction": "加一顶帽子",
            "size": {"width_mm": 60.0, "height_mm": 40.0},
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
