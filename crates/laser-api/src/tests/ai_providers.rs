use super::draw_ai_phase3::StubHttpServer;
use super::*;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use laser_contracts::CallerContext;
use laser_contracts::draw_ai::DrawAiExpectedTarget;
use serde_json::{Value, json};

fn build_test_service() -> (tempfile::TempDir, ApiService) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = laser_runtime::RuntimeDb::open(dir.path().join("moss.sqlite")).expect("open db");
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(dir.path().to_path_buf())
    .with_runtime_db(Arc::new(std::sync::Mutex::new(db)));
    (dir, service)
}

fn tiny_png_data_url() -> String {
    let img = image::GrayImage::from_pixel(16, 16, image::Luma([128]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    img.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
    )
}

fn tiny_png_bytes() -> Vec<u8> {
    let img = image::GrayImage::from_pixel(32, 32, image::Luma([40]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    img.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

#[test]
fn desktop_only_auth_matrix_and_minimal_readiness_for_lan_and_cli() {
    let (_dir, service) = build_test_service();
    {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        db.voice_device_seen("dev-1", "client-1", "", "", "", 0.0)
            .unwrap();
        db.set_voice_device_status("dev-1", laser_runtime::VOICE_DEVICE_ALLOWED, 0.0)
            .unwrap();
    }
    service
        .register_voice_session("dev-1", "client-1", "sess-1")
        .unwrap();

    // 1) Desktop 允许创建与读取完整账本
    let (st, created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "OpenRouter 官方",
            "protocol": "openrouter",
            "enabled": true,
            "base_url": "https://openrouter.ai/api/v1",
            "key_requirement": "required",
            "api_key": "sk-or-auth-matrix-secret",
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{created}");
    let pid = created["result"]["data"]["id"].as_str().unwrap().to_owned();

    // 2) 非 Desktop 调用方（LAN / Loopback / Voice / Mcp / Gateway）全部被拦
    let non_desktop = [
        (
            CallerContext::Lan {
                pairing_id: "pair-1".into(),
            },
            "lan_read_only",
        ),
        (CallerContext::Loopback, "desktop_session_required"),
        (
            CallerContext::Voice {
                device_id: "dev-1".into(),
                session_id: "sess-1".into(),
            },
            "desktop_session_required",
        ),
        (CallerContext::McpBridge, "desktop_session_required"),
        (
            CallerContext::Gateway {
                session_id: "gw-1".into(),
            },
            "desktop_session_required",
        ),
    ];

    for (ctx, expected_code) in &non_desktop {
        let (st_get, body_get) =
            service.dispatch_json("GET", "/api/ai/providers", &json!(null), ctx.clone());
        assert_eq!(st_get, 403, "GET /api/ai/providers for {ctx:?}: {body_get}");
        assert_eq!(body_get["detail"]["error_code"], *expected_code);

        let (st_post, body_post) = service.dispatch_json(
            "POST",
            "/api/ai/providers/test",
            &json!({"provider_id": pid}),
            ctx.clone(),
        );
        assert_eq!(st_post, 403, "test for {ctx:?}: {body_post}");
        assert_eq!(body_post["detail"]["error_code"], *expected_code);

        let (st_slot, body_slot) = service.dispatch_json(
            "PUT",
            "/api/ai/slots/draw_image",
            &json!({"binding": {"mode": "unbound"}, "expected_registry_revision": 1}),
            ctx.clone(),
        );
        assert_eq!(st_slot, 403, "slot for {ctx:?}: {body_slot}");
        assert_eq!(body_slot["detail"]["error_code"], *expected_code);

        // 最小 /api/ai/readiness 对所有已鉴权调用方开放，且绝不含 URL / 密钥 / 模型目录
        let (st_ready, body_ready) =
            service.dispatch_json("GET", "/api/ai/readiness", &json!(null), ctx.clone());
        assert_eq!(st_ready, 200, "readiness for {ctx:?}: {body_ready}");
        let raw_ready = body_ready.to_string();
        assert!(!raw_ready.contains("openrouter.ai"));
        assert!(!raw_ready.contains("sk-or-auth-matrix-secret"));
        assert_eq!(body_ready["result"]["initialized"], true);
        assert_eq!(body_ready["result"]["slots"]["draw_image"], "unbound");
    }

    // 3) 真实 HTTP 报文头认证矩阵（I13：经 handle_http_from 实测 Bearer / Desktop Session 解析）
    let auth = Arc::new(crate::AuthManager::new());
    let challenge = auth.issue_code(crate::unix_seconds()).unwrap();
    let (lan_token, _) = auth
        .pair("192.0.2.99", &challenge.code, crate::unix_seconds())
        .unwrap();
    let dir_http = tempfile::tempdir().expect("tempdir");
    let db_http =
        laser_runtime::RuntimeDb::open(dir_http.path().join("moss.sqlite")).expect("open db");
    let svc_http = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(dir_http.path().to_path_buf())
    .with_runtime_db(Arc::new(std::sync::Mutex::new(db_http)))
    .with_auth(auth);

    // 3a-pre) I13：桌面会话尚未启用时，真实本机回环 HTTP 请求同样被严守为 403 desktop_session_required，但 /api/ai/readiness 放行
    let raw_loop_pre_sess = b"GET /api/ai/providers HTTP/1.1\r\nHost: 127.0.0.1:9666\r\n\r\n";
    let resp_loop_pre =
        parse_json_response(&svc_http.handle_http_from(raw_loop_pre_sess, true, "127.0.0.1", None));
    assert_eq!(
        resp_loop_pre["detail"]["error_code"], "desktop_session_required",
        "未启用桌面会话时回环 HTTP 同样不得降级成桌面写权限: {resp_loop_pre}"
    );
    let raw_loop_pre_ready = b"GET /api/ai/readiness HTTP/1.1\r\nHost: 127.0.0.1:9666\r\n\r\n";
    let resp_loop_pre_ready = parse_json_response(&svc_http.handle_http_from(
        raw_loop_pre_ready,
        true,
        "127.0.0.1",
        None,
    ));
    assert_eq!(
        resp_loop_pre_ready["success"], true,
        "{resp_loop_pre_ready}"
    );

    let desktop_token = svc_http.enable_desktop_session().unwrap();

    // 3a) 未带 X-Moss-Desktop-Session 的本机回环请求 -> 403 desktop_session_required
    let raw_loop_no_sess = b"GET /api/ai/providers HTTP/1.1\r\nHost: 127.0.0.1:9666\r\n\r\n";
    let resp_loop =
        parse_json_response(&svc_http.handle_http_from(raw_loop_no_sess, true, "127.0.0.1", None));
    assert_eq!(
        resp_loop["detail"]["error_code"],
        "desktop_session_required"
    );

    // 3b) 错误桌面会话头 -> 403 desktop_session_invalid
    let raw_bad_sess = b"GET /api/ai/providers HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nX-Moss-Desktop-Session: forged-token\r\n\r\n";
    let resp_bad =
        parse_json_response(&svc_http.handle_http_from(raw_bad_sess, true, "127.0.0.1", None));
    assert_eq!(resp_bad["detail"]["error_code"], "desktop_session_invalid");

    // 3c) 有效桌面会话头 -> 200
    let raw_desktop = format!(
        "GET /api/ai/providers HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nX-Moss-Desktop-Session: {desktop_token}\r\n\r\n"
    );
    let resp_desktop = parse_json_response(&svc_http.handle_http_from(
        raw_desktop.as_bytes(),
        true,
        "127.0.0.1",
        None,
    ));
    assert_eq!(resp_desktop["success"], true, "{resp_desktop}");

    // 3d) 有效局域网 Bearer 令牌访问管理路由 -> 403 lan_read_only；访问 /api/ai/readiness -> 200
    let raw_lan_admin = format!(
        "GET /api/ai/providers HTTP/1.1\r\nHost: 192.0.2.10:9666\r\nAuthorization: Bearer {lan_token}\r\n\r\n"
    );
    let resp_lan_admin = parse_json_response(&svc_http.handle_http_from(
        raw_lan_admin.as_bytes(),
        false,
        "192.0.2.99",
        None,
    ));
    assert_eq!(resp_lan_admin["detail"]["error_code"], "lan_read_only");

    let raw_lan_ready = format!(
        "GET /api/ai/readiness HTTP/1.1\r\nHost: 192.0.2.10:9666\r\nAuthorization: Bearer {lan_token}\r\n\r\n"
    );
    let resp_lan_ready = parse_json_response(&svc_http.handle_http_from(
        raw_lan_ready.as_bytes(),
        false,
        "192.0.2.99",
        None,
    ));
    assert_eq!(resp_lan_ready["success"], true, "{resp_lan_ready}");
}

#[test]
fn key_reveal_is_desktop_only_no_store_and_never_leaks_elsewhere() {
    let (dir, service) = build_test_service();
    let settings_file = laser_runtime::settings_store::settings_path(dir.path());
    laser_runtime::settings_store::update(&settings_file, |m| {
        m.insert("process_trace_enabled".into(), json!(true));
        Ok(())
    })
    .unwrap();
    if let Some(trace) = service.process_trace() {
        trace.invalidate();
    }
    let secret = "test-reveal-fake-key-4321";
    let create = |protocol: &str, base_url: &str, key: Option<&str>, revision: u64| {
        let (st, created) = service.dispatch_json(
            "POST",
            "/api/ai/providers",
            &json!({
                "name": protocol,
                "protocol": protocol,
                "enabled": true,
                "base_url": base_url,
                "key_requirement": if key.is_some() { "required" } else { "optional" },
                "api_key": key,
                "expected_registry_revision": revision
            }),
            CallerContext::Desktop,
        );
        assert_eq!(st, 200, "{created}");
        created["result"]["data"]["id"].as_str().unwrap().to_owned()
    };
    let with_key = create(
        "openai_compat",
        "https://relay.example.com/v1",
        Some(secret),
        0,
    );
    let without_key = create("local_gateway", "http://127.0.0.1:3425/v1", None, 1);
    let reveal_route = format!("/api/ai/providers/{with_key}/key/reveal");

    // 桌面主窗口拿到完整密钥，且响应明确禁止缓存
    let raw =
        service.dispatch_authenticated("POST", &reveal_route, b"{}", &CallerContext::Desktop, None);
    let raw = String::from_utf8(raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(
        head.to_ascii_lowercase()
            .contains("cache-control: no-store"),
        "{head}"
    );
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["result"]["api_key"], secret);

    // 其余来源一律拒绝，拒绝内容里没有明文
    for ctx in [
        CallerContext::Lan {
            pairing_id: "pair-1".into(),
        },
        CallerContext::Loopback,
        CallerContext::McpBridge,
        CallerContext::Gateway {
            session_id: "gw-1".into(),
        },
    ] {
        let (st, body) = service.dispatch_json("POST", &reveal_route, &json!({}), ctx.clone());
        assert_eq!(st, 403, "{ctx:?}: {body}");
        assert!(!body.to_string().contains(secret));
    }

    // 不存在、无密钥、方法不对各有明确错误
    let (st, body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/p_missing/key/reveal",
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st, 404, "{body}");
    assert_eq!(body["detail"]["error_code"], "provider_not_found");
    let (st, body) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{without_key}/key/reveal"),
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st, 400, "{body}");
    assert_eq!(body["detail"]["error_code"], "missing_api_key");
    let (st, _) = service.dispatch_json("GET", &reveal_route, &json!(null), CallerContext::Desktop);
    assert_eq!(st, 405);

    // 快照与 readiness 仍不含明文
    for route in ["/api/ai/providers", "/api/ai/readiness"] {
        let (st, body) = service.dispatch_json("GET", route, &json!(null), CallerContext::Desktop);
        assert_eq!(st, 200);
        assert!(!body.to_string().contains(secret), "{route} 泄露了密钥");
    }

    // 过程记录真实写盘（有对照请求），但没有读取密钥这一步，也没有明文
    let (st, _) = service.dispatch_json(
        "POST",
        "/api/text-origin",
        &json!({"origin": "lower_left"}),
        CallerContext::Desktop,
    );
    assert_eq!(st, 200);
    service.process_trace().unwrap().flush();
    let traced: String = walk_files(&dir.path().join("logs").join("process-trace"))
        .iter()
        .map(|file| std::fs::read_to_string(file).unwrap())
        .collect();
    assert!(traced.contains("/api/text-origin"));
    assert!(!traced.contains(secret));
    assert!(!traced.contains("key/reveal"));
}

#[test]
fn process_trace_excludes_all_ai_provider_and_slot_routes_before_auth_and_parsing() {
    let (dir, service) = build_test_service();
    let settings_file = laser_runtime::settings_store::settings_path(dir.path());
    laser_runtime::settings_store::update(&settings_file, |m| {
        m.insert("process_trace_enabled".into(), json!(true));
        Ok(())
    })
    .unwrap();
    if let Some(trace) = service.process_trace() {
        trace.invalidate();
    }

    let secret = "test-trace-guard-secret-99999";
    let (st, created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "Trace Guard",
            "protocol": "openrouter",
            "enabled": true,
            "base_url": "https://openrouter.ai/api/v1",
            "key_requirement": "required",
            "api_key": secret,
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{created}");
    let pid = created["result"]["data"]["id"].as_str().unwrap();

    // 畸形请求体（含密钥）与 403 鉴权失败与 PUT 动态路径与 /api/draw/ai-cancel 全部不得进入 ProcessTrace
    let _ = service.dispatch_authenticated(
        "PUT",
        &format!("/api/ai/providers/{pid}"),
        format!("{{\"bad_json\":\"{secret}\"").as_bytes(),
        &CallerContext::Desktop,
        None,
    );
    let _ = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_image",
        &json!({"binding": {"mode": "unbound"}, "expected_registry_revision": 1}),
        CallerContext::Lan {
            pairing_id: "lan-1".into(),
        },
    );
    let _ = service.dispatch_json(
        "POST",
        "/api/draw/ai-cancel",
        &json!({"request_id": "req-cancel-token-xyz"}),
        CallerContext::Desktop,
    );
    // 发送一条正常留痕对照请求，确保 ProcessTrace 真实落盘至 logs/process-trace/，杜绝测试空转假绿
    let (st_ctrl, _) = service.dispatch_json(
        "POST",
        "/api/text-origin",
        &json!({"origin": "lower_left"}),
        CallerContext::Desktop,
    );
    assert_eq!(st_ctrl, 200);

    if let Some(trace) = service.process_trace() {
        trace.flush();
    }
    let trace_dir = dir.path().join("logs").join("process-trace");
    assert!(
        trace_dir.exists(),
        "对照请求后 ProcessTrace 目录 logs/process-trace 必须真实存在"
    );
    let trace_files = walk_files(&trace_dir);
    assert!(
        !trace_files.is_empty(),
        "ProcessTrace 目录中至少应有 1 份真实时间线文件"
    );
    let mut saw_control_route = false;
    for entry in trace_files {
        let content = std::fs::read_to_string(&entry).unwrap_or_default();
        if content.contains("/api/text-origin") {
            saw_control_route = true;
        }
        assert!(
            !content.contains(secret),
            "ProcessTrace 文件 {entry:?} 泄露了供应商密钥!"
        );
        assert!(
            !content.contains("/api/ai/providers"),
            "ProcessTrace 文件 {entry:?} 不应记录 /api/ai/providers 路由!"
        );
        assert!(
            !content.contains("/api/ai/slots"),
            "ProcessTrace 文件 {entry:?} 不应记录 /api/ai/slots 路由!"
        );
        assert!(
            !content.contains("/api/draw/ai-cancel"),
            "ProcessTrace 文件 {entry:?} 不应记录 /api/draw/ai-cancel 路由!"
        );
    }
    assert!(
        saw_control_route,
        "ProcessTrace 时间线必须真实记录对照请求 /api/text-origin，证明零留痕断言非空转"
    );

    // I13：显式初始化应用日志器，写入非敏感对照日志并等待落盘非空，再断言应用日志中绝不泄露本次账本密钥
    let app_log_dir = laser_runtime::app_log::init(dir.path());
    let control_marker = format!(
        "ai-reg-applog-ctrl-{}",
        laser_runtime::provider_registry::now_ms()
    );
    laser_runtime::app_log::info("test_ai_providers", &control_marker);
    let app_log_file = app_log_dir.join(laser_runtime::app_log::APP_LOG_FILE);
    let mut saw_app_log_marker = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(&app_log_file)
            && text.contains(&control_marker)
        {
            saw_app_log_marker = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    assert!(
        saw_app_log_marker,
        "应用日志必须真实落盘并包含非敏感对照条目，杜绝扫描空转假绿: {app_log_file:?}"
    );
    for f in walk_files(&app_log_dir) {
        let content = std::fs::read_to_string(&f).unwrap_or_default();
        assert!(
            !content.contains(secret),
            "应用日志文件 {f:?} 泄露了统一供应商账本密钥!"
        );
    }
}

fn walk_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(walk_files(&path));
            } else {
                out.push(path);
            }
        }
    }
    out
}

const CORRUPT_REGISTRY: (u16, &str) = (500, "registry_corrupted_or_inconsistent");
const INVALID_DRAW_SETTINGS: (u16, &str) = (400, "invalid_settings");

struct OutboundFixture {
    _dir: tempfile::TempDir,
    service: ApiService,
    registry: StubHttpServer,
    legacy: StubHttpServer,
    target: DrawAiExpectedTarget,
}

impl OutboundFixture {
    fn new() -> Self {
        let (dir, mut service) = build_test_service();
        let start = || {
            StubHttpServer::start(|_| {
                (
                    401,
                    "application/json".into(),
                    b"{}".to_vec(),
                    std::time::Duration::ZERO,
                )
            })
        };
        let legacy = start();
        let registry = start();
        service.jev_endpoint_override = Some(format!("{}/decisions", legacy.base_url));
        laser_runtime::settings_store::update(
            &laser_runtime::settings_store::settings_path(dir.path()),
            |settings| {
                settings.insert("jev_enabled".into(), json!(true));
                settings.insert(
                    "draw_ai".into(),
                    json!({
                        "enabled": true,
                        "provider": "openai_compat",
                        "base_url": format!("{}/v1", legacy.base_url),
                        "image_model": "gpt-image-1",
                        "edit_model": "gpt-image-1",
                        "svg_model": "gpt-4o-mini"
                    }),
                );
                Ok(())
            },
        )
        .unwrap();
        let db = service.runtime_db.as_ref().unwrap();
        {
            let guard = db.lock().unwrap();
            guard
                .set_secret("draw_ai_api_key", "legacy-draw-key", 1.0)
                .unwrap();
            guard
                .set_secret("jev_api_key", "legacy-jev-key", 1.0)
                .unwrap();
        }
        laser_runtime::RuntimeStore::put(
            db.as_ref(),
            &laser_runtime::StoredRecord {
                kind: laser_runtime::RecordKind::Workflow,
                id: "wf-registry".into(),
                status: Some("completed".into()),
                payload: json!({
                    "workflow_id": "wf-registry", "status": "completed",
                    "input": {"material": "椴木", "thickness_mm": 3.0, "laser_mode": "engrave"},
                    "artifacts": {"actual_params": {
                        "laser_max_power": 500, "power_scale": 1000, "feed_rate": 1500, "passes": 1
                    }}
                }),
            },
        )
        .unwrap();

        let (status, created) = service.dispatch_json(
            "POST",
            "/api/ai/providers",
            &json!({
                "name": "本机网关", "protocol": "local_gateway", "gateway_preset": "one_api",
                "enabled": true, "base_url": format!("{}/v1", registry.base_url),
                "key_requirement": "optional", "api_key": "registry-local-token",
                "expected_registry_revision": 0
            }),
            CallerContext::Desktop,
        );
        assert_eq!(status, 200, "{created}");
        let provider = &created["result"]["data"];
        assert_eq!(provider["has_key"], true);
        let mut target = DrawAiExpectedTarget {
            provider_id: provider["id"].as_str().unwrap().into(),
            protocol: provider["protocol"].as_str().unwrap().into(),
            binding_scope: serde_json::from_value(provider["binding_scope"].clone()).unwrap(),
            registry_revision: created["result"]["registry_revision"].as_u64().unwrap(),
        };
        for (slot, model) in [
            ("draw_image", "gpt-image-1"),
            ("draw_text", "gpt-4o-mini"),
            ("laser_feedback", "jev-local-model"),
        ] {
            let mut binding = json!({
                "mode": "registry_ref", "provider_id": target.provider_id,
                "model_id": model, "expected_binding_scope": target.binding_scope
            });
            if slot == "draw_text" {
                binding["fallback"] = json!({
                    "provider_id": target.provider_id, "model_id": "backup-text",
                    "expected_binding_scope": target.binding_scope
                });
            }
            let (status, bound) = service.dispatch_json(
                "PUT",
                &format!("/api/ai/slots/{slot}"),
                &json!({"binding": binding, "expected_registry_revision": target.registry_revision}),
                CallerContext::Desktop,
            );
            assert_eq!(status, 200, "{slot}: {bound}");
            target.registry_revision = bound["result"]["registry_revision"].as_u64().unwrap();
        }
        Self {
            _dir: dir,
            service,
            registry,
            legacy,
            target,
        }
    }

    fn corrupt(&self, sql: &str) {
        self.service
            .runtime_db
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .test_execute_batch(sql)
            .unwrap();
    }

    fn assert_rejected(&self, case: &str, path: &str, body: Value, expected: (u16, &str)) {
        let session = self.service.enable_desktop_session().unwrap();
        let payload = body.to_string();
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:8766\r\nX-Moss-Desktop-Session: {session}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}",
            payload.len()
        );
        let raw = self
            .service
            .handle_http_from(request.as_bytes(), true, "127.0.0.1", None);
        let response = parse_json_response(&raw);
        for stub in [&self.registry, &self.legacy] {
            let requests = stub.captured();
            assert!(
                requests
                    .iter()
                    .all(|req| req.header("authorization").is_none()),
                "{case} {path} 向 {} 外发了 Authorization",
                stub.base_url
            );
            assert_eq!(requests.len(), 0, "{case} {path} 命中 {}", stub.base_url);
        }
        let (status, code) = expected;
        assert!(
            raw.starts_with(format!("HTTP/1.1 {status} ").as_bytes()),
            "{case} {path}: {response}"
        );
        if path == "/api/feedback" {
            // 加工反馈路由以纯文本 500 返回真实原因，不带结构化 error_code
            assert!(
                response["result"].as_str().unwrap().contains("账本"),
                "{case} {path}: {response}"
            );
            return;
        }
        assert_eq!(
            response["detail"]["error_code"], code,
            "{case} {path}: {response}"
        );
        if expected == INVALID_DRAW_SETTINGS || expected == CORRUPT_REGISTRY {
            assert!(
                response["result"].as_str().unwrap().contains("账本"),
                "{case} {path}: {response}"
            );
        }
    }
}

fn edit_body(target: &DrawAiExpectedTarget) -> Value {
    json!({
        "image_data_url": tiny_png_data_url(), "instruction": "加深轮廓",
        "size": {"width_mm": 50.0, "height_mm": 50.0}, "expected_target": target
    })
}

fn feedback_body() -> Value {
    json!({"workflow_id": "wf-registry", "feedback_text": "雕刻偏浅"})
}

fn generate_body() -> Value {
    json!({"prompt": "一只猫", "preset": "line_art"})
}

#[test]
fn assertion_a01_http_tampered_base_url_blocks_draw_and_probe_at_both_origins() {
    let fixture = OutboundFixture::new();
    fixture.corrupt(&format!(
        "UPDATE ai_providers SET base_url = '{}/v1'",
        fixture.legacy.base_url
    ));
    fixture.assert_rejected(
        "A01",
        "/api/draw/ai-generate",
        generate_body(),
        INVALID_DRAW_SETTINGS,
    );
    fixture.assert_rejected(
        "A01",
        "/api/ai/providers/test",
        json!({"provider_id": fixture.target.provider_id}),
        CORRUPT_REGISTRY,
    );
}

#[test]
fn assertion_a02_http_optional_gateway_wrong_key_scope_blocks_draw_and_feedback_without_auth() {
    let fixture = OutboundFixture::new();
    fixture.corrupt(&format!(
        "UPDATE app_secrets SET value = json_set(value, '$.canonical_origin', '{}')
         WHERE name GLOB 'ai.provider.*.binding_scope'",
        fixture.legacy.base_url
    ));
    fixture.assert_rejected(
        "A02",
        "/api/draw/ai-generate",
        generate_body(),
        INVALID_DRAW_SETTINGS,
    );
    fixture.assert_rejected("A02", "/api/feedback", feedback_body(), CORRUPT_REGISTRY);
}

#[test]
fn assertion_a03_http_corruption_matrix_blocks_registry_and_legacy_outbound() {
    const RESET_FLAG: &str = "UPDATE ai_registry_meta SET initialized = 0;
        DELETE FROM ai_slots; DELETE FROM ai_providers; DELETE FROM app_secrets WHERE name GLOB 'ai.provider.*'";
    for sql in [
        "UPDATE ai_slots SET binding_json = '{' WHERE slot_kind = 'draw_text'",
        "UPDATE ai_providers SET binding_scope_json = '{'",
        "UPDATE ai_providers SET models_json = '{'",
        "UPDATE app_secrets SET value = '{' WHERE name GLOB 'ai.provider.*.binding_scope'",
        "DROP TABLE ai_slots",
        "DROP TABLE ai_registry_meta",
        "DROP TABLE ai_providers",
        "DELETE FROM ai_slots WHERE slot_kind = 'draw_image'",
        "UPDATE ai_registry_meta SET schema_version = 99",
        "DELETE FROM app_secrets WHERE name GLOB 'ai.provider.*.binding_scope'",
        "UPDATE ai_slots SET binding_json = json_set(binding_json, '$.provider_id', 'prov_missing')
         WHERE slot_kind = 'draw_image'",
        "UPDATE ai_slots SET binding_json = json_set(binding_json, '$.fallback.provider_id', 'prov_missing')
         WHERE slot_kind = 'draw_text'",
        RESET_FLAG,
    ] {
        let fixture = OutboundFixture::new();
        fixture.corrupt(sql);
        let id = &fixture.target.provider_id;
        let refresh = format!("/api/ai/providers/{id}/models/refresh");
        // 按 ID 的两个入口先查供应商，全部记录被清空时直接返回 404。
        let by_id = if sql == RESET_FLAG { (404, "provider_not_found") } else { CORRUPT_REGISTRY };
        for (path, body, error) in [
            ("/api/draw/ai-generate", generate_body(), INVALID_DRAW_SETTINGS),
            ("/api/draw/ai-edit", edit_body(&fixture.target), INVALID_DRAW_SETTINGS),
            ("/api/draw/ai-parse-instruction", json!({
                "instruction": "加粗", "is_bitmap": true,
                "current_width_mm": 40.0, "current_height_mm": 40.0, "surface_only_material": false
            }), INVALID_DRAW_SETTINGS),
            ("/api/feedback", feedback_body(), CORRUPT_REGISTRY),
            ("/api/ai/providers/test", json!({"provider_id": id}), by_id),
            (refresh.as_str(), json!({}), by_id),
        ] {
            fixture.assert_rejected(sql, path, body, error);
        }
    }
}

#[test]
fn assertion_d5_d6_import_legacy_removed_and_cleanup_legacy_whitelisted_revision_gated() {
    let (dir, service) = build_test_service();
    let legacy_names = [
        "draw_ai_api_key",
        "jev_api_key",
        "voice.llm.main",
        "voice.tts.key_origin",
        "voice.jev.profile.custom",
    ];
    let preserved_names = [
        "voice.colab.main",
        "voice.plugin.weather",
        "voice.homeassistant.token",
        "voice.speaker.main",
        "voice.builtin.device_token",
    ];
    {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        for name in legacy_names {
            db.set_secret(name, "sk-legacy-secret", 1.0).unwrap();
        }
        for name in preserved_names {
            db.set_secret(name, "keep-protected-secret", 1.0).unwrap();
        }
    }
    let settings_file = laser_runtime::settings_store::settings_path(dir.path());
    laser_runtime::settings_store::update(&settings_file, |m| {
        m.insert(
            "draw_ai".into(),
            json!({
                "enabled": false,
                "provider": "openrouter",
                "base_url": "https://openrouter.ai/api/v1",
                "image_model": "openai/gpt-image-1",
                "svg_model": "openai/gpt-4o-mini"
            }),
        );
        Ok(())
    })
    .unwrap();

    // 1) 已下线 POST /api/ai/providers/import-legacy 返回非 2xx 且 0 写库
    let (st_imp, imp_body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/import-legacy",
        &json!({"dry_run": true}),
        CallerContext::Desktop,
    );
    assert!(
        !(200..300).contains(&st_imp),
        "已下线 import-legacy 必须返回非 2xx: {st_imp} {imp_body}"
    );
    let (status, snapshot) = service.dispatch_json(
        "GET",
        "/api/ai/providers",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(status, 200, "{snapshot}");
    assert_eq!(snapshot["result"]["initialized"], false);
    assert_eq!(snapshot["result"]["providers"], json!([]));
    assert_eq!(snapshot["result"]["registry_revision"], 0);

    // 2) 未初始化账本调用 cleanup-legacy 返回 400 invalid_input 且不删旧密钥
    let (st_uninit, uninit_body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/cleanup-legacy",
        &json!({"expected_registry_revision": 0}),
        CallerContext::Desktop,
    );
    assert_eq!(st_uninit, 400, "{uninit_body}");
    assert_eq!(uninit_body["detail"]["error_code"], "invalid_input");

    // 3) 传入旧字段 secret_names 被 deny_unknown_fields 拒绝（400）
    let (st_extra, extra_body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/cleanup-legacy",
        &json!({
            "expected_registry_revision": 0,
            "secret_names": ["draw_ai_api_key"]
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_extra, 400, "{extra_body}");

    // 4) 初始化账本并创建供应商（含 ai.provider.* 密钥），再测版本冲突与合法清理
    let (st_create, created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "OpenRouter",
            "protocol": "openrouter",
            "enabled": true,
            "base_url": "https://openrouter.ai/api/v1",
            "key_requirement": "required",
            "api_key": "sk-or-active-registry-key",
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_create, 200, "{created}");
    let pid = created["result"]["data"]["id"].as_str().unwrap().to_owned();
    let rev = created["result"]["registry_revision"].as_u64().unwrap();
    assert_eq!(rev, 1);

    let (st_conflict, conflict_body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/cleanup-legacy",
        &json!({"expected_registry_revision": 0}),
        CallerContext::Desktop,
    );
    assert_eq!(st_conflict, 409, "{conflict_body}");
    assert_eq!(
        conflict_body["detail"]["error_code"],
        "registry_revision_conflict"
    );

    let (st_clean, clean_body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/cleanup-legacy",
        &json!({"expected_registry_revision": rev}),
        CallerContext::Desktop,
    );
    assert_eq!(st_clean, 200, "{clean_body}");
    assert_eq!(clean_body["result"]["registry_revision"], rev + 1);
    assert!(
        clean_body["result"]
            .get("skipped_referenced_names")
            .is_none(),
        "cleanup-legacy 新响应不得再包含 skipped_referenced_names: {clean_body}"
    );
    assert!(clean_body["result"].get("voice_sync").is_some());
    let deleted: Vec<String> = clean_body["result"]["deleted_secret_names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    for name in legacy_names {
        assert!(
            deleted.iter().any(|item| item == name),
            "应删除旧模型密钥 {name}: {deleted:?}"
        );
    }

    {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        for name in legacy_names {
            assert!(
                db.get_secret(name).unwrap().is_none(),
                "旧密钥 {name} 应已被清除"
            );
        }
        for name in preserved_names {
            assert_eq!(
                db.get_secret(name).unwrap().as_deref(),
                Some("keep-protected-secret"),
                "非模型密钥 {name} 必须原样保留"
            );
        }
        assert_eq!(
            db.get_secret(&format!("ai.provider.{pid}.api_key"))
                .unwrap()
                .as_deref(),
            Some("sk-or-active-registry-key"),
            "账本供应商密钥必须原样保留"
        );
        assert!(
            db.get_secret(&format!("ai.provider.{pid}.binding_scope"))
                .unwrap()
                .is_some(),
            "账本 binding_scope 必须原样保留"
        );
    }

    // 5) 幂等二次清理返回空列表且不空增版本号
    let (st_clean2, clean_body2) = service.dispatch_json(
        "POST",
        "/api/ai/providers/cleanup-legacy",
        &json!({"expected_registry_revision": rev + 1}),
        CallerContext::Desktop,
    );
    assert_eq!(st_clean2, 200, "{clean_body2}");
    assert_eq!(clean_body2["result"]["deleted_secret_names"], json!([]));
    assert_eq!(clean_body2["result"]["registry_revision"], rev + 1);
}

/// 删除在用的供应商：不带确认返回 409 并列出槽位，带 `unbind_in_use` 一次删干净并通知语音侧。
#[test]
fn delete_in_use_provider_requires_explicit_unbind() {
    let (_temp, service) = build_test_service();
    let call = |method: &str, path: &str, body: &Value| {
        service.dispatch_json(method, path, body, CallerContext::Desktop)
    };
    let (status, created) = call(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "OpenRouter", "protocol": "openrouter", "enabled": true,
            "base_url": "https://openrouter.ai/api/v1", "key_requirement": "required",
            "api_key": "sk-or-delete-me", "expected_registry_revision": 0
        }),
    );
    assert_eq!(status, 200, "{created}");
    let provider = &created["result"]["data"];
    let path = format!("/api/ai/providers/{}", provider["id"].as_str().unwrap());
    let (status, bound) = call(
        "PUT",
        "/api/ai/slots/voice_llm",
        &json!({
            "binding": {
                "mode": "registry_ref", "provider_id": provider["id"], "model_id": "openai/gpt-5",
                "expected_binding_scope": provider["binding_scope"], "extras": {}
            },
            "expected_registry_revision": created["result"]["registry_revision"]
        }),
    );
    assert_eq!(status, 200, "{bound}");
    let revision = bound["result"]["registry_revision"].as_u64().unwrap();

    let (status, refused) = call(
        "DELETE",
        &path,
        &json!({ "expected_registry_revision": revision }),
    );
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["detail"]["error_code"], "provider_in_use");
    assert_eq!(refused["detail"]["bound_slots"], json!(["voice_llm"]));

    let (status, deleted) = call(
        "DELETE",
        &path,
        &json!({ "expected_registry_revision": revision, "unbind_in_use": true }),
    );
    assert_eq!(status, 200, "{deleted}");
    assert!(deleted["result"].get("voice_sync").is_some(), "{deleted}");
    let (_, snapshot) = call("GET", "/api/ai/providers", &json!({}));
    assert_eq!(snapshot["result"]["providers"], json!([]));
    assert_eq!(snapshot["result"]["slots"]["voice_llm"]["mode"], "unbound");
}

#[test]
fn assertion_a06_http_edit_rejects_stale_revision_alone_without_upload() {
    let fixture = OutboundFixture::new();
    let target = &fixture.target;
    let (status, updated) = fixture.service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{}/models/unrelated", target.provider_id),
        &json!({"expected_registry_revision": target.registry_revision}),
        CallerContext::Desktop,
    );
    assert_eq!(status, 200, "{updated}");
    assert_eq!(
        updated["result"]["registry_revision"],
        target.registry_revision + 1
    );
    fixture.assert_rejected(
        "只改修订号",
        "/api/draw/ai-edit",
        edit_body(target),
        (409, "draw_ai_target_changed"),
    );
}

#[test]
fn assertion_a06_http_edit_rejects_protocol_only_drift_without_upload() {
    let fixture = OutboundFixture::new();
    let mut target = fixture.target.clone();
    target.protocol = "openai_compat".into();
    fixture.assert_rejected(
        "只改协议字段",
        "/api/draw/ai-edit",
        edit_body(&target),
        (409, "draw_ai_target_changed"),
    );
    target.binding_scope.protocol = target.protocol.clone();
    fixture.assert_rejected(
        "同源同前缀换协议",
        "/api/draw/ai-edit",
        edit_body(&target),
        (409, "draw_ai_target_changed"),
    );
}

#[test]
fn assertion_a06_registry_ref_edit_rejects_tenant_path_or_revision_drift_with_zero_uploads() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_server = Arc::clone(&hits);
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(tiny_png_bytes());
    let server = std::thread::spawn(move || {
        // 仅允许接受 1 次最终合法上传请求
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = vec![0u8; 65536];
        let _ = stream.read(&mut buf);
        hits_server.fetch_add(1, Ordering::SeqCst);
        let body = json!({
            "output": {
                "choices": [{
                    "message": {
                        "content": [{ "image": format!("data:image/png;base64,{png_b64}") }]
                    }
                }]
            }
        })
        .to_string();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes());
    });

    let (_dir, service) = build_test_service();

    // 1) 创建百炼中转 /tenant-a 供应商并绑定 draw_image
    let (_, p_res) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "百炼中转",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": format!("http://{addr}/tenant-a/compatible-mode/v1"),
            "key_requirement": "required",
            "api_key": "sk-tenant-a",
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    let pid = p_res["result"]["data"]["id"].as_str().unwrap().to_owned();
    let scope_a = p_res["result"]["data"]["binding_scope"].clone();
    let rev1 = p_res["result"]["registry_revision"].as_u64().unwrap();

    let (st_bind, bind_res) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_image",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": pid,
                "model_id": "qwen-image-edit",
                "expected_binding_scope": scope_a
            },
            "expected_registry_revision": rev1
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_bind, 200, "{bind_res}");
    let rev2 = bind_res["result"]["registry_revision"].as_u64().unwrap();

    let img_url = tiny_png_data_url();

    // 2) 缺少必填 expected_target → 400 invalid_request，0 次上传
    let (st_missing, body_missing) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &json!({
            "image_data_url": img_url,
            "instruction": "轮廓加清晰",
            "size": {"width_mm": 50.0, "height_mm": 50.0}
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_missing, 400, "{body_missing}");
    assert_eq!(body_missing["detail"]["error_code"], "invalid_request");
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // 3) 模拟用户刚确认 tenant-a，但后台同源切到了 tenant-b 且【尚未重绑槽位】（I10）→ 必须立即返 409 draw_ai_target_changed 且 0 次上传
    let (_, upd_res) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{pid}"),
        &json!({
            "name": "百炼中转",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": format!("http://{addr}/tenant-b/compatible-mode/v1"),
            "key_requirement": "required",
            "key_action": {"action": "set", "value": "sk-tenant-b"},
            "expected_registry_revision": rev2
        }),
        CallerContext::Desktop,
    );
    let scope_b = upd_res["result"]["data"]["binding_scope"].clone();
    let rev3 = upd_res["result"]["registry_revision"].as_u64().unwrap();

    let (st_unrebound, body_unrebound) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &json!({
            "image_data_url": img_url,
            "instruction": "轮廓加清晰",
            "size": {"width_mm": 50.0, "height_mm": 50.0},
            "expected_target": {
                "provider_id": pid,
                "protocol": "dashscope",
                "binding_scope": scope_a,
                "registry_revision": rev2
            }
        }),
        CallerContext::Desktop,
    );
    assert_eq!(
        st_unrebound, 409,
        "改址尚未重绑槽位时也必须返 409: {body_unrebound}"
    );
    assert_eq!(
        body_unrebound["detail"]["error_code"],
        "draw_ai_target_changed"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // 3b) 重新绑定槽位到 tenant-b 后，仍拿旧 expected_target 提交同样返 409 且 0 次上传
    let (_, rebind_res) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_image",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": pid,
                "model_id": "qwen-image-edit",
                "expected_binding_scope": scope_b
            },
            "expected_registry_revision": rev3
        }),
        CallerContext::Desktop,
    );
    let rev4 = rebind_res["result"]["registry_revision"].as_u64().unwrap();

    let (st_drift, body_drift) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &json!({
            "image_data_url": img_url,
            "instruction": "轮廓加清晰",
            "size": {"width_mm": 50.0, "height_mm": 50.0},
            "expected_target": {
                "provider_id": pid,
                "protocol": "dashscope",
                "binding_scope": scope_a,
                "registry_revision": rev2
            }
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_drift, 409, "{body_drift}");
    assert_eq!(body_drift["detail"]["error_code"], "draw_ai_target_changed");
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "A06：租户路径变更后图片上传请求必须为 0 次"
    );

    // 3c) I11：若 draw_text 绑定了已停用供应商，即便带最新 draw_edit expected_target，后端 ai-edit 也必须中止且 0 次上传
    let (_, text_prov_res) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "停用文字通道",
            "protocol": "dashscope",
            "enabled": false,
            "base_url": format!("http://{addr}/tenant-text/compatible-mode/v1"),
            "key_requirement": "required",
            "api_key": "tok-disabled-text",
            "expected_registry_revision": rev4
        }),
        CallerContext::Desktop,
    );
    let text_pid = text_prov_res["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let text_scope = text_prov_res["result"]["data"]["binding_scope"].clone();
    let rev5 = text_prov_res["result"]["registry_revision"]
        .as_u64()
        .unwrap();
    let (_, bind_text_res) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_text",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": text_pid,
                "model_id": "qwen-plus",
                "expected_binding_scope": text_scope
            },
            "expected_registry_revision": rev5
        }),
        CallerContext::Desktop,
    );
    let rev6 = bind_text_res["result"]["registry_revision"]
        .as_u64()
        .unwrap();
    let (st_text_dis, body_text_dis) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &json!({
            "image_data_url": img_url,
            "instruction": "轮廓加清晰",
            "size": {"width_mm": 50.0, "height_mm": 50.0},
            "expected_target": {
                "provider_id": pid,
                "protocol": "dashscope",
                "binding_scope": scope_b,
                "registry_revision": rev6
            }
        }),
        CallerContext::Desktop,
    );
    assert_eq!(
        st_text_dis, 409,
        "draw_text 停用时 ai-edit 必须中止: {body_text_dis}"
    );
    assert_eq!(body_text_dis["detail"]["error_code"], "draw_ai_disabled");
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // 解绑 draw_text 为 Unbound 后恢复正常改图验证
    let (_, unbind_text_res) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_text",
        &json!({
            "binding": { "mode": "unbound" },
            "expected_registry_revision": rev6
        }),
        CallerContext::Desktop,
    );
    let rev4 = unbind_text_res["result"]["registry_revision"]
        .as_u64()
        .unwrap();

    // 4) 用最新确认的 tenant-b expected_target 提交 → 正常成功且上游收到恰好 1 次请求
    let (st_ok, body_ok) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &json!({
            "image_data_url": img_url,
            "instruction": "轮廓加清晰",
            "size": {"width_mm": 50.0, "height_mm": 50.0},
            "expected_target": {
                "provider_id": pid,
                "protocol": "dashscope",
                "binding_scope": scope_b,
                "registry_revision": rev4
            }
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_ok, 200, "{body_ok}");
    server.join().unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[test]
fn local_gateway_magpie_ollama_discovery_anonymous_draw_and_self_port_and_path_guards() {
    // 1) Magpie 模拟桩：/v1/models + /v1/models?kind=image + 匿名 /v1/chat/completions + /v1/images/generations + /files/out.png
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let png_bytes = tiny_png_bytes();
    let server = std::thread::spawn(move || {
        // 预计收到 6 次请求：models、models?kind=image、chat/completions(无 auth)、images/generations(返回非法路径)、images/generations(返回 /files/out.png)、GET /files/out.png
        let mut gen_count = 0usize;
        for _ in 0..6 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let first_line = req.lines().next().unwrap_or("");
            let path = first_line.split_whitespace().nth(1).unwrap_or("/");
            let has_auth = req.to_ascii_lowercase().contains("\nauthorization:");
            if path == "/v1/models" {
                let body = json!({"data": [{"id": "qwen2.5:7b"}]}).to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            } else if path == "/v1/models?kind=image" {
                let body = json!({"data": [{"id": "flux-schnell-local"}]}).to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            } else if path == "/v1/chat/completions" {
                assert!(!has_auth, "匿名本机网关不得发送 Authorization 请求头");
                let body = json!({
                    "choices": [{
                        "message": {
                            "content": "{\"route\":\"local\",\"actions\":[{\"action\":\"thicken\"}]}"
                        }
                    }]
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            } else if path == "/v1/images/generations" {
                assert!(!has_auth, "匿名本机网关不得发送 Authorization 请求头");
                gen_count += 1;
                let url = if gen_count == 1 {
                    // 非法非静态路径，必须被本机网关路径白名单拦截
                    format!("http://{addr}/api/settings")
                } else {
                    format!("http://{addr}/files/out.png")
                };
                let body = json!({"data": [{"url": url}]}).to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            } else if path == "/files/out.png" {
                assert!(!has_auth, "防 SSRF 下载器不得发送 Authorization 请求头");
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    png_bytes.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&png_bytes);
            }
        }
    });

    let (_dir, service) = build_test_service();

    // 自环端口实时拦截验证
    service.set_live_voice_ports(vec![19876]);
    let (st_self, body_self) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "自环攻击测试",
            "protocol": "local_gateway",
            "gateway_preset": "magpie",
            "enabled": true,
            "base_url": "http://127.0.0.1:19876/v1",
            "key_requirement": "optional",
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_self, 400, "{body_self}");
    assert_eq!(
        body_self["detail"]["error_code"],
        "self_loopback_port_forbidden"
    );

    // 正常创建 Magpie 匿名本机网关
    let (st_p, p_res) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "本机 Magpie",
            "protocol": "local_gateway",
            "gateway_preset": "magpie",
            "enabled": true,
            "base_url": format!("http://{addr}/v1"),
            "key_requirement": "optional",
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_p, 200, "{p_res}");
    let pid = p_res["result"]["data"]["id"].as_str().unwrap().to_owned();
    let scope = p_res["result"]["data"]["binding_scope"].clone();

    // 刷新模型列表：验证 Magpie ?kind=image 自动打上 image_gen + images_generations
    let (st_ref, ref_res) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{pid}/models/refresh"),
        &json!(null),
        CallerContext::Desktop,
    );
    assert_eq!(st_ref, 200, "{ref_res}");
    let rev = ref_res["result"]["registry_revision"].as_u64().unwrap();
    let models = ref_res["result"]["provider"]["models"].as_array().unwrap();
    let img_model = models
        .iter()
        .find(|m| m["id"] == "flux-schnell-local")
        .expect("应发现 Magpie kind=image 模型");
    assert!(
        img_model["detected_capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("image_gen"))
    );
    assert!(
        img_model["supported_endpoints"]
            .as_array()
            .unwrap()
            .contains(&json!("images_generations"))
    );

    // 绑定 draw_text 与 draw_image
    let (_, b1) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_text",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": pid,
                "model_id": "qwen2.5:7b",
                "expected_binding_scope": scope
            },
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    let rev2 = b1["result"]["registry_revision"].as_u64().unwrap();
    let (_, b2) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_image",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": pid,
                "model_id": "flux-schnell-local",
                "expected_binding_scope": scope
            },
            "expected_registry_revision": rev2
        }),
        CallerContext::Desktop,
    );
    assert_eq!(b2["success"], true);

    // 匿名驱动指令解析
    let (st_parse, parse_res) = service.dispatch_json(
        "POST",
        "/api/draw/ai-parse-instruction",
        &json!({
            "instruction": "线条加粗一点",
            "is_bitmap": true,
            "current_width_mm": 50.0,
            "current_height_mm": 50.0,
            "surface_only_material": false
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_parse, 200, "{parse_res}");
    assert_eq!(parse_res["result"]["route"], "local");

    // 本机网关返回非静态路径 /api/settings → 必须拦截（DrawAiInvalidOutput）
    let (st_bad_path, bad_path_res) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({
            "prompt": "一只猫",
            "preset": "line_art"
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_bad_path, 502, "{bad_path_res}");
    assert_eq!(
        bad_path_res["detail"]["error_code"],
        "draw_ai_invalid_output"
    );

    // 本机网关返回合法静态路径 /files/out.png → 成功
    let (st_good_path, good_path_res) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({
            "prompt": "一只猫",
            "preset": "line_art"
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_good_path, 200, "{good_path_res}");

    server.join().unwrap();
}

#[test]
fn ollama_show_discovery_and_dual_slot_disabled_readiness_and_jev_registry_no_reveal_no_mask() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let ollama_server = std::thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/");
            let body = if path == "/api/tags" {
                json!({"models": [{"name": "my-custom-ollama:latest"}]}).to_string()
            } else {
                json!({"capabilities": ["completion", "tools", "vision", "thinking"]}).to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let (_dir, service) = build_test_service();

    // 1) Ollama /api/tags + /api/show 原生探测
    let (_, ol_res) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "本机 Ollama",
            "protocol": "local_gateway",
            "gateway_preset": "ollama",
            "enabled": true,
            "base_url": format!("http://{addr}/v1"),
            "key_requirement": "optional",
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    let ol_id = ol_res["result"]["data"]["id"].as_str().unwrap().to_owned();
    let ol_scope = ol_res["result"]["data"]["binding_scope"].clone();

    let (st_ref, ref_res) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{ol_id}/models/refresh"),
        &json!(null),
        CallerContext::Desktop,
    );
    assert_eq!(st_ref, 200, "{ref_res}");
    ollama_server.join().unwrap();
    let rev = ref_res["result"]["registry_revision"].as_u64().unwrap();
    let caps = ref_res["result"]["provider"]["models"][0]["detected_capabilities"]
        .as_array()
        .unwrap();
    assert!(caps.contains(&json!("chat")));
    assert!(caps.contains(&json!("tool_use")));
    assert!(caps.contains(&json!("vision")));
    assert!(caps.contains(&json!("reasoning")));

    // 2) 绑定 draw_text 后停用该供应商 → 四态就绪必须报 disabled（绝不报 unconfigured），且解析直接报错
    let (_, b_text) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_text",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": ol_id,
                "model_id": "my-custom-ollama:latest",
                "expected_binding_scope": ol_scope
            },
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    let rev2 = b_text["result"]["registry_revision"].as_u64().unwrap();
    let (_, dis_res) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{ol_id}"),
        &json!({
            "name": "本机 Ollama",
            "protocol": "local_gateway",
            "gateway_preset": "ollama",
            "enabled": false,
            "base_url": format!("http://{addr}/v1"),
            "key_requirement": "optional",
            "key_action": {"action": "keep"},
            "expected_registry_revision": rev2
        }),
        CallerContext::Desktop,
    );
    let rev3 = dis_res["result"]["registry_revision"].as_u64().unwrap();

    let (st_cfg, cfg_res) = service.dispatch_json(
        "GET",
        "/api/draw/ai-settings",
        &json!(null),
        CallerContext::Desktop,
    );
    assert_eq!(st_cfg, 200, "{cfg_res}");
    assert_eq!(cfg_res["result"]["draw_text"]["readiness"], "disabled");
    assert_eq!(cfg_res["result"]["draw_image"]["readiness"], "unconfigured");

    let (st_parse_fail, _) = service.dispatch_json(
        "POST",
        "/api/draw/ai-parse-instruction",
        &json!({
            "instruction": "加粗",
            "is_bitmap": true,
            "current_width_mm": 40.0,
            "current_height_mm": 40.0,
            "surface_only_material": false
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_parse_fail, 409);

    // 3) 绑定 laser_feedback 至官方 OpenRouter 账本供应商 → source == "registry_openrouter"，不含 key_owner/key_target/masked_key，已下线的 /api/jev/reveal 统一返回 404
    let (_, or_res) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "OpenRouter Jev",
            "protocol": "openrouter",
            "enabled": true,
            "base_url": "https://openrouter.ai/api/v1",
            "key_requirement": "required",
            "api_key": "sk-or-short9",
            "expected_registry_revision": rev3
        }),
        CallerContext::Desktop,
    );
    let or_id = or_res["result"]["data"]["id"].as_str().unwrap().to_owned();
    let or_scope = or_res["result"]["data"]["binding_scope"].clone();
    let rev4 = or_res["result"]["registry_revision"].as_u64().unwrap();

    let (st_fb, fb_res) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/laser_feedback",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": or_id,
                "model_id": "typesafe/jev-1.14",
                "expected_binding_scope": or_scope
            },
            "expected_registry_revision": rev4
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_fb, 200, "{fb_res}");

    let (st_jev_st, jev_st) = service.dispatch_json(
        "GET",
        "/api/jev/status",
        &json!(null),
        CallerContext::Desktop,
    );
    assert_eq!(st_jev_st, 200, "{jev_st}");
    assert_eq!(jev_st["result"]["source"], "registry_openrouter");
    assert_eq!(jev_st["result"]["configured"], true);
    assert!(jev_st["result"].get("key_owner").is_none(), "{jev_st}");
    assert!(jev_st["result"].get("key_target").is_none(), "{jev_st}");
    assert!(jev_st["result"].get("masked_key").is_none(), "{jev_st}");
    assert!(!jev_st.to_string().contains("sk-or-short9"));

    let (st_rev, rev_body) = service.dispatch_json(
        "POST",
        "/api/jev/reveal",
        &json!(null),
        CallerContext::Desktop,
    );
    assert_eq!(st_rev, 404, "{rev_body}");
    assert!(!rev_body.to_string().contains("sk-or-short9"));
}

#[test]
fn review_round1_regressions_cross_mode_a06_voice_ports_jev_local_auth_and_corrupt_fail_closed() {
    let (dir, service) = build_test_service();

    // 1) 旧画板配置与旧密钥在场且 draw_image 未绑定时：已下线路由非 2xx 且 0 外发，改图返回 409 draw_ai_not_configured 且 0 次上传
    let legacy_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let legacy_addr = legacy_listener.local_addr().unwrap();
    let legacy_hits = Arc::new(AtomicUsize::new(0));
    let legacy_hits_srv = legacy_hits.clone();
    legacy_listener.set_nonblocking(true).unwrap();
    let legacy_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let legacy_stop_srv = legacy_stop.clone();
    let legacy_server = std::thread::spawn(move || {
        while !legacy_stop_srv.load(Ordering::Acquire) {
            if let Ok((mut stream, _)) = legacy_listener.accept() {
                let _ = stream.set_nonblocking(false);
                legacy_hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            } else {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    });

    let settings_file = laser_runtime::settings_store::settings_path(dir.path());
    laser_runtime::settings_store::update(&settings_file, |m| {
        m.insert(
            "draw_ai".into(),
            json!({
                "enabled": true,
                "provider": "openai_compat",
                "base_url": format!("http://{legacy_addr}/v1"),
                "image_model": "gpt-image-1",
                "edit_model": "gpt-image-1",
                "svg_model": "gpt-4o-mini"
            }),
        );
        Ok(())
    })
    .unwrap();
    service
        .runtime_db
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .set_secret("draw_ai_api_key", "legacy-test-key", 1.0)
        .unwrap();

    let (st_cfg, cfg_res) = service.dispatch_json(
        "POST",
        "/api/draw/ai-settings",
        &json!({
            "settings": {
                "enabled": true,
                "provider": "openai_compat",
                "base_url": format!("http://{legacy_addr}/v1"),
                "image_model": "gpt-image-1",
                "edit_model": "gpt-image-1",
                "svg_model": "gpt-4o-mini"
            },
            "api_key": "legacy-test-key"
        }),
        CallerContext::Desktop,
    );
    assert!(
        !(200..300).contains(&st_cfg),
        "已下线 POST /api/draw/ai-settings 必须返回非 2xx: {st_cfg} {cfg_res}"
    );

    let (_, created_local) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "本机网关",
            "protocol": "local_gateway",
            "gateway_preset": "magpie",
            "enabled": true,
            "base_url": "http://127.0.0.1:3425/v1",
            "key_requirement": "optional",
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    let local_id = created_local["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let local_scope = created_local["result"]["data"]["binding_scope"].clone();
    let rev1 = created_local["result"]["registry_revision"]
        .as_u64()
        .unwrap();

    let (st_cross, cross_body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-edit",
        &json!({
            "image_data_url": tiny_png_data_url(),
            "instruction": "重绘",
            "size": {"width_mm": 50.0, "height_mm": 50.0},
            "expected_target": {
                "provider_id": local_id,
                "protocol": "local_gateway",
                "binding_scope": local_scope,
                "registry_revision": rev1
            }
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_cross, 409, "{cross_body}");
    assert_eq!(cross_body["detail"]["error_code"], "draw_ai_not_configured");
    assert_eq!(
        legacy_hits.load(Ordering::SeqCst),
        0,
        "draw_image 未绑定且旧密钥在场时绝不得静默上传到旧云端"
    );
    // 2) settings.json["voice"] 真实键名（builtin_ws_port / builtin_http_port）须纳入自环端口拦截
    laser_runtime::settings_store::update(&settings_file, |m| {
        m.insert(
            "voice".into(),
            json!({
                "mode": "builtin",
                "builtin_ws_port": 18000,
                "builtin_http_port": 18003,
                "builtin_mqtt_enabled": true,
                "builtin_mqtt_port": 11883,
                "builtin_udp_port": 18888
            }),
        );
        Ok(())
    })
    .unwrap();
    for blocked_port in [18000u16, 18003, 11883, 18888] {
        let (st_blk, blk_body) = service.dispatch_json(
            "POST",
            "/api/ai/providers/test",
            &json!({
                "draft": {
                    "protocol": "local_gateway",
                    "gateway_preset": "custom_loopback",
                    "base_url": format!("http://127.0.0.1:{blocked_port}/v1"),
                    "key_requirement": "optional"
                }
            }),
            CallerContext::Desktop,
        );
        assert_eq!(st_blk, 400, "端口 {blocked_port} 应被拦截: {blk_body}");
        assert_eq!(
            blk_body["detail"]["error_code"],
            "self_loopback_port_forbidden"
        );
    }

    // 3) POST /api/feedback 绑定本机网关：验证合法 Jev 响应 source == local_jev、有密钥发真实密钥、
    //    普通格式令牌回显绝不进入 ProcessTrace（I2），以及匿名可选网关不发 Authorization 头（I13）
    laser_runtime::settings_store::update(&settings_file, |m| {
        m.insert("process_trace_enabled".into(), json!(true));
        Ok(())
    })
    .unwrap();
    if let Some(trace) = service.process_trace() {
        trace.invalidate();
    }

    let jev_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let jev_addr = jev_listener.local_addr().unwrap();
    let saw_auth_headers = Arc::new(std::sync::Mutex::new(Vec::<Option<String>>::new()));
    let saw_auth_srv = saw_auth_headers.clone();
    let jev_server = std::thread::spawn(move || {
        for _ in 0..2 {
            if let Ok((mut stream, _)) = jev_listener.accept() {
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let mut found_auth = None;
                for line in req.lines() {
                    if let Some((k, v)) = line.split_once(':')
                        && k.trim().eq_ignore_ascii_case("authorization")
                    {
                        found_auth = Some(v.trim().to_owned());
                    }
                }
                saw_auth_srv.lock().unwrap().push(found_auth);
                // 返回真实合法 Jev 协议结构，并在 model 与 message 两个字段同时故意回显无前缀令牌，测试 I2 全链路零留痕
                let body = json!({
                    "model": "plain-gw-tok-98765",
                    "message": "echo plain-gw-tok-98765",
                    "answers": {
                        "feedback_type": {
                            "type": "choice",
                            "choice": "too_light",
                            "confidence": 0.92
                        }
                    }
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });

    let (_, created_jev_gw) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "本机反馈网关",
            "protocol": "local_gateway",
            "gateway_preset": "one_api",
            "enabled": true,
            "base_url": format!("http://{jev_addr}/v1"),
            "key_requirement": "required",
            "api_key": "plain-gw-tok-98765",
            "expected_registry_revision": rev1
        }),
        CallerContext::Desktop,
    );
    let jev_gw_id = created_jev_gw["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let jev_gw_scope = created_jev_gw["result"]["data"]["binding_scope"].clone();
    let rev2 = created_jev_gw["result"]["registry_revision"]
        .as_u64()
        .unwrap();

    let (st_bind_fb, bind_fb_res) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/laser_feedback",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": jev_gw_id,
                "model_id": "jev-local-model",
                "expected_binding_scope": jev_gw_scope
            },
            "expected_registry_revision": rev2
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_bind_fb, 200);
    let rev3 = bind_fb_res["result"]["registry_revision"].as_u64().unwrap();
    laser_runtime::settings_store::update(&settings_file, |m| {
        m.insert("jev_enabled".into(), json!(true));
        Ok(())
    })
    .unwrap();
    // 存入一条待反馈 workflow 记录并调用 POST /api/feedback
    let wf_id = "wf-jev-local-auth";
    laser_runtime::RuntimeStore::put(
        service.runtime_db.as_ref().unwrap().as_ref(),
        &laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: wf_id.into(),
            status: Some("completed".into()),
            payload: json!({
                "workflow_id": wf_id,
                "status": "completed",
                "input": {
                    "material": "椴木",
                    "thickness_mm": 3.0,
                    "laser_mode": "engrave",
                    "engraving_mode": "raster"
                },
                "artifacts": {
                    "actual_params": {
                        "laser_max_power": 500,
                        "power_scale": 1000,
                        "feed_rate": 1500,
                        "passes": 1
                    }
                }
            }),
        },
    )
    .unwrap();
    let (st_fb_call, fb_call_res) = service.dispatch_json(
        "POST",
        "/api/feedback",
        &json!({"workflow_id": wf_id, "feedback_text": "雕刻偏浅"}),
        CallerContext::Desktop,
    );
    assert_eq!(st_fb_call, 200, "{fb_call_res}");
    assert_eq!(
        fb_call_res["result"]["source"], "local_jev",
        "合法 Jev 响应必须命中 local_jev 而非降级 local_rules: {fb_call_res}"
    );
    assert_eq!(
        fb_call_res["result"]["decision"]["model"], "jev-local-model",
        "I2: 账本来源的 decision.model 必须取实际请求模型名，绝不回显上游 model 字段"
    );
    assert!(
        !fb_call_res.to_string().contains("plain-gw-tok-98765"),
        "I2: HTTP 反馈响应绝不可泄露上游在 model/message 回显的普通格式令牌"
    );
    let (st_fb_hist, fb_hist_res) = service.dispatch_json(
        "GET",
        &format!("/api/feedback/history?workflow_id={wf_id}"),
        &json!(null),
        CallerContext::Desktop,
    );
    assert_eq!(st_fb_hist, 200, "{fb_hist_res}");
    assert!(
        !fb_hist_res.to_string().contains("plain-gw-tok-98765"),
        "I2: 持久化反馈历史绝不可包含上游回显的普通格式令牌"
    );

    // 3b) 清空密钥并切为 Optional 匿名本机网关后再次提交反馈：不得携带任何 Authorization 头
    let (st_anon_upd, anon_upd_res) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{jev_gw_id}"),
        &json!({
            "name": "本机反馈网关",
            "protocol": "local_gateway",
            "gateway_preset": "magpie",
            "enabled": true,
            "base_url": format!("http://{jev_addr}/v1"),
            "key_requirement": "optional",
            "key_action": {"action": "clear"},
            "expected_registry_revision": rev3
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_anon_upd, 200, "{anon_upd_res}");
    let (st_fb_anon, fb_anon_res) = service.dispatch_json(
        "POST",
        "/api/feedback",
        &json!({"workflow_id": wf_id, "feedback_text": "雕刻偏浅"}),
        CallerContext::Desktop,
    );
    assert_eq!(st_fb_anon, 200, "{fb_anon_res}");
    assert_eq!(fb_anon_res["result"]["source"], "local_jev");

    jev_server.join().unwrap();
    let seen = saw_auth_headers.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0].as_deref(),
        Some("Bearer plain-gw-tok-98765"),
        "RegistryLocalGateway 必须发真实网关令牌，绝不可发硬编码 moss-local-laya"
    );
    assert_eq!(
        seen[1], None,
        "匿名 Optional 本机网关绝不可发送任何 Authorization 头"
    );

    // 3c) I2 + I13 扫描 ProcessTrace 文件：确认存在反馈记录，且上游回显的普通格式令牌完全未落盘
    if let Some(trace) = service.process_trace() {
        trace.flush();
    }
    let trace_files = walk_files(&dir.path().join("logs").join("process-trace"));
    assert!(!trace_files.is_empty(), "应有真实反馈过程记录用于脱敏断言");
    let mut saw_feedback_entry = false;
    for f in &trace_files {
        let content = std::fs::read_to_string(f).unwrap_or_default();
        if content.contains("加工反馈") {
            saw_feedback_entry = true;
        }
        assert!(
            !content.contains("plain-gw-tok-98765"),
            "ProcessTrace 不得落盘本机网关回显的普通格式令牌: {f:?}"
        );
    }
    assert!(saw_feedback_entry, "对照反馈留痕必须存在");

    // 4) I6 + I7：已停用供应商测连/刷新必须 0 请求拦截；账本损坏时草稿测连也必须 0 请求拦截
    let probe_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let probe_addr = probe_listener.local_addr().unwrap();
    let probe_hits = Arc::new(AtomicUsize::new(0));
    let probe_hits_srv = probe_hits.clone();
    probe_listener.set_nonblocking(true).unwrap();
    let stop_probe = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_probe_srv = stop_probe.clone();
    let probe_thread = std::thread::spawn(move || {
        while !stop_probe_srv.load(Ordering::SeqCst) {
            if let Ok((mut s, _)) = probe_listener.accept() {
                let _ = s.set_nonblocking(false);
                probe_hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
            } else {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    });

    let rev_now = anon_upd_res["result"]["registry_revision"]
        .as_u64()
        .unwrap();
    let (st_dis_create, dis_create) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "已停用网关",
            "protocol": "local_gateway",
            "gateway_preset": "magpie",
            "enabled": false,
            "base_url": format!("http://{probe_addr}/v1"),
            "key_requirement": "required",
            "api_key": "tok-disabled-gw",
            "expected_registry_revision": rev_now
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_dis_create, 200, "{dis_create}");
    let dis_pid = dis_create["result"]["data"]["id"].as_str().unwrap();

    let (st_dis_test, dis_test_res) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &json!({"provider_id": dis_pid}),
        CallerContext::Desktop,
    );
    assert_eq!(st_dis_test, 400, "{dis_test_res}");
    assert_eq!(dis_test_res["detail"]["error_code"], "provider_disabled");

    let (st_dis_ref, dis_ref_res) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{dis_pid}/models/refresh"),
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_dis_ref, 400, "{dis_ref_res}");
    assert_eq!(dis_ref_res["detail"]["error_code"], "provider_disabled");
    assert_eq!(
        probe_hits.load(Ordering::SeqCst),
        0,
        "I7: 已停用供应商不得发网"
    );

    // 账本损坏时：POST /api/draw/ai-generate 与 POST /api/ai/providers/test (draft) 均必须 fail-closed 且 0 请求，
    // 已下线的 POST /api/draw/ai-test 返回非 2xx 且 0 请求
    {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        db.test_execute_batch("DELETE FROM ai_slots WHERE slot_kind = 'draw_image';")
            .unwrap();
    }
    let (st_draft_corrupt, draft_corrupt_res) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &json!({
            "draft": {
                "protocol": "local_gateway",
                "gateway_preset": "magpie",
                "base_url": format!("http://{probe_addr}/v1"),
                "key_requirement": "required",
                "api_key": "tok-draft-should-not-send"
            }
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_draft_corrupt, 500, "{draft_corrupt_res}");
    assert_eq!(
        draft_corrupt_res["detail"]["error_code"],
        "registry_corrupted_or_inconsistent"
    );
    assert_eq!(
        probe_hits.load(Ordering::SeqCst),
        0,
        "I6: 账本损坏时草稿测连必须 0 请求"
    );
    let (st_gen_fail, gen_fail_res) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"prompt": "一只猫", "preset": "line_art"}),
        CallerContext::Desktop,
    );
    assert_eq!(st_gen_fail, 400, "{gen_fail_res}");
    assert_eq!(gen_fail_res["detail"]["error_code"], "invalid_settings");
    let (st_test_fail, test_fail_res) = service.dispatch_json(
        "POST",
        "/api/draw/ai-test",
        &json!({"action": "test"}),
        CallerContext::Desktop,
    );
    assert!(
        !(200..300).contains(&st_test_fail),
        "已下线 /api/draw/ai-test 必须返回非 2xx: {st_test_fail} {test_fail_res}"
    );
    stop_probe.store(true, Ordering::SeqCst);
    probe_thread.join().unwrap();
    legacy_stop.store(true, Ordering::Release);
    legacy_server.join().unwrap();
    assert_eq!(legacy_hits.load(Ordering::SeqCst), 0);
    assert_eq!(probe_hits.load(Ordering::SeqCst), 0);

    // 5) settings.json 损坏时 /api/jev/status 必须 fail-closed 返回 500，绝不静默变空对象回退
    std::fs::write(&settings_file, "{broken json").unwrap();
    let (st_jev_corrupt, _) = service.dispatch_json(
        "GET",
        "/api/jev/status",
        &json!(null),
        CallerContext::Desktop,
    );
    assert_eq!(st_jev_corrupt, 500);
}

#[test]
fn b3_legacy_jev_secrets_unbound_and_corrupt_settings_fail_closed_with_zero_outbound() {
    let (dir, mut service) = build_test_service();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_srv = stop.clone();
    let server = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::SeqCst) {
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.set_nonblocking(false);
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
            } else {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    });
    service.jev_endpoint_override = Some(format!("http://{addr}/decisions"));

    {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        db.set_secret("voice.jev.profile.relay", "tok-relay-must-not-leak", 1.0)
            .unwrap();
        db.set_secret("jev_api_key", "tok-legacy-jev-must-not-leak", 1.0)
            .unwrap();
    }
    let settings_file = laser_runtime::settings_store::settings_path(dir.path());
    laser_runtime::settings_store::update(&settings_file, |m| {
        m.insert("jev_enabled".into(), json!(true));
        m.insert(
            "voice".into(),
            json!({
                "builtin_jev": {
                    "active_profile": "relay",
                    "profiles": [
                        { "id": "relay", "name": "私有中转", "url": format!("http://{addr}/decisions"), "model": "typesafe/jev-1.14" }
                    ]
                }
            }),
        );
        Ok(())
    })
    .unwrap();
    let wf_id = "wf-b3-corrupt-jev";
    laser_runtime::RuntimeStore::put(
        service.runtime_db.as_ref().unwrap().as_ref(),
        &laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: wf_id.into(),
            status: Some("completed".into()),
            payload: json!({
                "workflow_id": wf_id,
                "status": "completed",
                "input": { "material": "椴木", "thickness_mm": 3.0, "laser_mode": "engrave" },
                "artifacts": {
                    "actual_params": { "laser_max_power": 500, "power_scale": 1000, "feed_rate": 1500, "passes": 1 }
                }
            }),
        },
    )
    .unwrap();

    // 1) 旧 Jev 密钥与配置在场但 laser_feedback 未绑定：/api/jev/status 报 unconfigured，/api/jev/test、/api/feedback、已下线 import-legacy 均 0 外发
    let (st_status, status_body) = service.dispatch_json(
        "GET",
        "/api/jev/status",
        &json!(null),
        CallerContext::Desktop,
    );
    assert_eq!(st_status, 200, "{status_body}");
    assert_eq!(status_body["result"]["configured"], false);
    assert_eq!(status_body["result"]["source"], "unconfigured");

    let (st_test, _) =
        service.dispatch_json("POST", "/api/jev/test", &json!({}), CallerContext::Desktop);
    assert_eq!(st_test, 404);

    let (st_fb, fb_body) = service.dispatch_json(
        "POST",
        "/api/feedback",
        &json!({"workflow_id": wf_id, "feedback_text": "雕刻偏浅"}),
        CallerContext::Desktop,
    );
    assert_eq!(st_fb, 200, "{fb_body}");
    assert_eq!(
        fb_body["result"]["source"], "local_rules",
        "未绑定时加工反馈只能走离线规则，绝不外发旧中转: {fb_body}"
    );
    assert!(
        fb_body["result"]["fallback_reason"]
            .as_str()
            .unwrap_or("")
            .contains("加工反馈"),
        "{fb_body}"
    );

    let (st_imp, imp_body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/import-legacy",
        &json!({"dry_run": true}),
        CallerContext::Desktop,
    );
    assert!(
        !(200..300).contains(&st_imp),
        "已下线 import-legacy 必须返回非 2xx: {st_imp} {imp_body}"
    );

    // 2) settings.json 损坏时：/api/jev/status、/api/jev/test、/api/feedback 均 fail-closed 返回 500 且 0 次外发
    std::fs::write(&settings_file, "{broken settings json").unwrap();
    let (st_status_500, _) = service.dispatch_json(
        "GET",
        "/api/jev/status",
        &json!(null),
        CallerContext::Desktop,
    );
    assert_eq!(st_status_500, 500);
    let (st_test_500, _) =
        service.dispatch_json("POST", "/api/jev/test", &json!({}), CallerContext::Desktop);
    assert_eq!(st_test_500, 500);
    let (st_fb_500, _) = service.dispatch_json(
        "POST",
        "/api/feedback",
        &json!({"workflow_id": wf_id, "feedback_text": "雕刻偏浅"}),
        CallerContext::Desktop,
    );
    assert_eq!(st_fb_500, 500);

    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "B3: 旧密钥在场未绑定或 settings.json 损坏时绝不可外发任何请求"
    );

    // 同步核验 app_log 文件（若存在）与 redact_line 脱敏规则不泄露任何密钥
    let app_log_dir = dir.path().join("logs").join("app");
    if app_log_dir.exists() {
        for f in walk_files(&app_log_dir) {
            let text = std::fs::read_to_string(&f).unwrap_or_default();
            assert!(!text.contains("tok-relay-must-not-leak"));
            assert!(!text.contains("tok-legacy-jev-must-not-leak"));
        }
    }
}

#[test]
fn typesafe_refresh_reports_auth_and_redirect_errors_and_falls_back_on_unavailable_lists() {
    use std::time::Duration;
    let (_dir, mut service) = build_test_service();
    let (status, created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "TypeSafe", "protocol": "typesafe", "enabled": true,
            "base_url": "https://api.typesafe.ai/v1/", "key_requirement": "required",
            "api_key": "ts-refresh-test", "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(status, 200, "{created}");
    let id = created["result"]["data"]["id"].as_str().unwrap();
    let path = format!("/api/ai/providers/{id}/models/refresh");
    let refresh =
        |svc: &ApiService| svc.dispatch_json("POST", &path, &json!({}), CallerContext::Desktop);

    let sink = TcpListener::bind("127.0.0.1:0").unwrap();
    sink.set_nonblocking(true).unwrap();
    let redirect_addr = sink.local_addr().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    service.jev_endpoint_override = Some(format!("http://{}", listener.local_addr().unwrap()));
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let head = String::from_utf8(read_http_request(&mut stream).unwrap())
            .unwrap()
            .to_ascii_lowercase();
        assert!(head.starts_with("get /v1/models http/1.1"));
        assert_eq!(head.matches("authorization:").count(), 1);
        assert!(head.contains("authorization: bearer ts-refresh-test"));
        assert!(!head.contains("x-api-key:") && !head.contains("x-goog-api-key:"));
        write!(stream, "HTTP/1.1 302 Found\r\nLocation: http://{redirect_addr}/stolen\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    });
    let (status, body) = refresh(&service);
    assert_eq!(status, 502, "{body}");
    assert!(body.to_string().contains("重定向"), "{body}");
    server.join().unwrap();
    assert!(sink.accept().is_err(), "刷新不得跟随重定向");

    for code in [401, 403] {
        let stub = StubHttpServer::start(move |_| {
            (
                code,
                "text/plain".into(),
                b"ts-refresh-test".to_vec(),
                Duration::ZERO,
            )
        });
        service.jev_endpoint_override = Some(stub.base_url.clone());
        let (status, body) = refresh(&service);
        assert_eq!(status, 502, "{body}");
        assert_eq!(body["detail"]["error_code"], "provider_refresh_failed");
        let message = body.to_string();
        assert!(
            message.contains(&format!("HTTP {code}")) && message.contains("API Key"),
            "{message}"
        );
        assert!(!message.contains("ts-refresh-test"));
        assert_eq!(stub.captured().len(), 1);
    }

    for (code, reply, delay) in [
        (503, "unavailable", Duration::ZERO),
        (200, "not json", Duration::ZERO),
        (
            200,
            r#"{"data":[{"id":"chat"},{"id":"jev-.."}]}"#,
            Duration::ZERO,
        ),
        (200, r#"[{"id":"jev-slow"}]"#, Duration::from_secs(30)),
    ] {
        let stub = StubHttpServer::start(move |_| {
            (
                code,
                "application/json".into(),
                reply.as_bytes().to_vec(),
                delay,
            )
        });
        service.jev_endpoint_override = Some(stub.base_url.clone());
        let (status, body) = refresh(&service);
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["result"]["partial_refresh"], true, "{body}");
        assert_eq!(body["result"]["discovered_count"], 5);
        let models = body["result"]["provider"]["models"].as_array().unwrap();
        let presets = moss_ai_protocol::catalog::find_vendor("typesafe")
            .unwrap()
            .static_models;
        assert_eq!(models.len(), presets.len());
        for (model, preset) in models.iter().zip(presets) {
            assert_eq!(model["id"], preset.id);
            assert_eq!(model["display_name"], preset.label);
            assert_eq!(model["provenance"], "heuristic_rule");
        }
        assert_eq!(stub.captured().len(), 1);
    }
}

#[test]
fn typesafe_provider_probe_refresh_slot_isolation_and_draw_rejection() {
    let (_dir, mut service) = build_test_service();

    // 1) 草稿测连严格拒收非 HTTPS、自定义端口、伪域名、免密与缺密钥（0 外网请求）
    for bad_draft in [
        json!({
            "protocol": "typesafe",
            "base_url": "https://api.typesafe.ai/tenant/v1",
            "key_requirement": "required",
            "api_key": "ts-test-key"
        }),
        json!({
            "protocol": "typesafe",
            "base_url": "http://api.typesafe.ai/v1",
            "key_requirement": "required",
            "api_key": "ts-test-key"
        }),
        json!({
            "protocol": "typesafe",
            "base_url": "https://api.typesafe.ai:8443/v1",
            "key_requirement": "required",
            "api_key": "ts-test-key"
        }),
        json!({
            "protocol": "typesafe",
            "base_url": "https://api.typesafe.ai.evil.example/v1",
            "key_requirement": "required",
            "api_key": "ts-test-key"
        }),
        json!({
            "protocol": "typesafe",
            "base_url": "https://api.typesafe.ai/v1",
            "key_requirement": "optional",
            "api_key": "ts-test-key"
        }),
        json!({
            "protocol": "typesafe",
            "base_url": "https://api.typesafe.ai/v1",
            "key_requirement": "required"
        }),
    ] {
        let (st, body) = service.dispatch_json(
            "POST",
            "/api/ai/providers/test",
            &json!({"draft": bad_draft}),
            CallerContext::Desktop,
        );
        assert_eq!(st, 400, "非法 TypeSafe 草稿必须拒绝: {bad_draft} -> {body}");
    }

    // 2) 回环桩验证 probe_typesafe_systemone_async：POST /v1/systemone + Bearer + model=jev-latest + 禁重定向 + 报错脱敏 + 答案结构校验
    let redirect_sink = TcpListener::bind("127.0.0.1:0").unwrap();
    let redirect_addr = redirect_sink.local_addr().unwrap();
    redirect_sink.set_nonblocking(true).unwrap();

    let probe_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let probe_addr = probe_listener.local_addr().unwrap();
    let probe_server = std::thread::spawn(move || {
        for step in 0..4 {
            let (mut stream, _) = probe_listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .unwrap();
            let raw = read_http_request(&mut stream).unwrap();
            let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
            assert!(
                head.starts_with("post /v1/systemone http/1.1"),
                "step {step} 必须 POST /v1/systemone，绝不猜 /key 或 /models: {head}"
            );
            assert!(
                head.contains("authorization: bearer ts-probe-secret-999"),
                "step {step} 必须携带 Bearer 密钥: {head}"
            );
            let req_json: Value = serde_json::from_slice(&raw[split..]).unwrap();
            assert_eq!(
                req_json["model"],
                laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL
            );
            assert_eq!(req_json["questions"]["feedback_type"]["type"], "choice");
            match step {
                0 => {
                    let body = json!({
                        "model": "jev-latest",
                        "answers": {
                            "feedback_type": {
                                "type": "choice",
                                "choice": "acceptable",
                                "confidence": 0.94
                            }
                        }
                    })
                    .to_string();
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                }
                1 => {
                    write!(
                        stream,
                        "HTTP/1.1 302 Found\r\nLocation: http://{redirect_addr}/stolen\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap();
                }
                2 => {
                    let body = "invalid key ts-probe-secret-999 raw upstream leak";
                    write!(
                        stream,
                        "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                }
                _ => {
                    let body = json!({"ok": true}).to_string();
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                }
            }
        }
    });

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let probe_url = format!("http://{probe_addr}/v1/systemone");
    rt.block_on(async {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let client = crate::draw_ai_cloud::async_upstream::build_async_pinned_client(
            &probe_url, deadline, 5, true,
        )
        .await
        .unwrap();

        let (code, _) = crate::ai_providers::probe_typesafe_systemone_async(
            &client,
            &probe_url,
            moss_ai_protocol::registry::AuthHeaderScheme::AuthorizationBearer,
            Some("ts-probe-secret-999"),
            laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL,
            deadline,
            5,
        )
        .await
        .expect("合法 System One 响应应通过测连");
        assert_eq!(code, 200);

        let (redir_code, redir_msg) = crate::ai_providers::probe_typesafe_systemone_async(
            &client,
            &probe_url,
            moss_ai_protocol::registry::AuthHeaderScheme::AuthorizationBearer,
            Some("ts-probe-secret-999"),
            laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL,
            deadline,
            5,
        )
        .await
        .unwrap_err();
        assert_eq!(redir_code, Some(302));
        assert!(redir_msg.contains("重定向"), "{redir_msg}");
        assert!(redirect_sink.accept().is_err(), "绝不可跟随重定向");

        let (auth_code, auth_msg) = crate::ai_providers::probe_typesafe_systemone_async(
            &client,
            &probe_url,
            moss_ai_protocol::registry::AuthHeaderScheme::AuthorizationBearer,
            Some("ts-probe-secret-999"),
            laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL,
            deadline,
            5,
        )
        .await
        .unwrap_err();
        assert_eq!(auth_code, Some(401));
        assert!(!auth_msg.contains("ts-probe-secret-999"), "{auth_msg}");
        assert!(!auth_msg.contains("raw upstream leak"), "{auth_msg}");

        let (_, shape_msg) = crate::ai_providers::probe_typesafe_systemone_async(
            &client,
            &probe_url,
            moss_ai_protocol::registry::AuthHeaderScheme::AuthorizationBearer,
            Some("ts-probe-secret-999"),
            laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL,
            deadline,
            5,
        )
        .await
        .unwrap_err();
        assert!(shape_msg.contains("答案"), "{shape_msg}");
    });
    probe_server.join().unwrap();

    // 3) 官方范围核验通过后只向回环模拟服务读取列表，过滤模型与上游能力。
    let stub = StubHttpServer::start(|_| {
        (
        200, "application/json".into(),
        json!({"data":[
            {"id":"other-chat"}, {"id":"typesafe/jev-1.14"}, {"id":"jev-../bad"}, {"id":"jev-"}, {"id":7},
            {"id":" jev-preview ", "display_name":"Preview", "capabilities":["chat","tts"], "supported_endpoints":["openai_images"]},
            {"id":"jev-latest", "name":"Latest"}, {"id":"jev-preview", "name":"duplicate"}
        ], "has_more": true, "last_id":"jev-latest"}).to_string().into_bytes(),
        std::time::Duration::ZERO,
    )
    });
    service.jev_endpoint_override = Some(stub.base_url.clone());
    let (st_create, created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "TypeSafe 官方直连",
            "protocol": "typesafe",
            "enabled": true,
            "base_url": "https://api.typesafe.ai/v1",
            "key_requirement": "required",
            "api_key": "ts-registry-secret-1234",
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_create, 200, "{created}");
    let ts_id = created["result"]["data"]["id"].as_str().unwrap().to_owned();
    let ts_scope = created["result"]["data"]["binding_scope"].clone();
    assert!(created["result"]["registry_revision"].as_u64().unwrap() >= 1);

    let (st_ref, refreshed) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{ts_id}/models/refresh"),
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_ref, 200, "{refreshed}");
    assert_eq!(refreshed["result"]["discovered_count"], 2, "{refreshed}");
    assert_eq!(refreshed["result"]["partial_refresh"], false);
    let models = refreshed["result"]["provider"]["models"]
        .as_array()
        .unwrap();
    assert_eq!(models[0]["id"], "jev-preview");
    assert_eq!(models[0]["display_name"], "Preview");
    assert_eq!(models[1]["id"], laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL);
    assert_eq!(models[1]["display_name"], "Latest");
    for model in models {
        assert_eq!(model["provenance"], "upstream_metadata");
        for field in ["detected_capabilities", "supported_endpoints"] {
            assert!(model.get(field).is_none_or(|v| v == &json!([])), "{model}");
        }
    }
    let requests = stub.captured();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v1/models");
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer ts-registry-secret-1234")
    );
    assert!(requests[0].header("x-goog-api-key").is_none());
    assert!(requests[0].header("x-api-key").is_none());
    let rev2 = refreshed["result"]["registry_revision"].as_u64().unwrap();

    // 非决策槽位（含画板 2 槽与语音非 Jev 4 槽）全部显式拒绝 TypeSafe
    for forbidden_slot in [
        "draw_image",
        "draw_text",
        "voice_llm",
        "voice_vision",
        "voice_tts",
        "voice_asr",
    ] {
        let (st_bad, body_bad) = service.dispatch_json(
            "PUT",
            &format!("/api/ai/slots/{forbidden_slot}"),
            &json!({
                "binding": {
                    "mode": "registry_ref",
                    "provider_id": ts_id,
                    "model_id": "jev-latest",
                    "expected_binding_scope": ts_scope
                },
                "expected_registry_revision": rev2
            }),
            CallerContext::Desktop,
        );
        assert_eq!(
            st_bad, 400,
            "非决策槽位 {forbidden_slot} 必须拒绝 TypeSafe: {body_bad}"
        );
    }

    // 绑定 laser_feedback 成功，/api/jev/status 返回 registry_typesafe 且不暴露掩码
    let (st_bind, bound) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/laser_feedback",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": ts_id,
                "model_id": "jev-latest",
                "expected_binding_scope": ts_scope
            },
            "expected_registry_revision": rev2
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_bind, 200, "{bound}");

    let (st_jev, jev_st) = service.dispatch_json(
        "GET",
        "/api/jev/status",
        &json!(null),
        CallerContext::Desktop,
    );
    assert_eq!(st_jev, 200, "{jev_st}");
    assert_eq!(jev_st["result"]["configured"], true);
    assert_eq!(jev_st["result"]["source"], "registry_typesafe");
    assert_eq!(jev_st["result"]["provider"], "TypeSafe");
    assert_eq!(
        jev_st["result"]["endpoint"],
        laser_contracts::TYPESAFE_SYSTEMONE_URL
    );
    assert_eq!(
        jev_st["result"]["model"],
        laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL
    );
    assert!(jev_st["result"].get("key_owner").is_none(), "{jev_st}");
    assert!(jev_st["result"].get("key_target").is_none(), "{jev_st}");
    assert!(jev_st["result"].get("masked_key").is_none(), "{jev_st}");

    // 4) draw_ai_cloud::async_upstream 对 TypeSafe 显式返回 InvalidSettings，0 外发
    let ts_draw_target = crate::draw_ai_cloud::async_upstream::AsyncDrawTarget {
        protocol: moss_ai_protocol::registry::ProviderProtocolFamily::TypeSafe,
        base_url: "https://api.typesafe.ai/v1".into(),
        api_key: Some("ts-registry-secret-1234".into()),
        strict_local_gateway: false,
        model: "jev-latest".into(),
        image_dialect: moss_ai_protocol::registry::ImageApiDialect::Auto,
        model_prefers_chat_image: false,
        credential_fingerprint: 0,
        verified_scope: None,
        forbid_ports: Vec::new(),
        timeout_secs: 5,
        poll_interval_override_ms: None,
    };
    let draw_err = rt
        .block_on(crate::draw_ai_cloud::async_upstream::execute_async_image(
            &ts_draw_target,
            "一只猫",
            None,
            None,
        ))
        .unwrap_err();
    assert_eq!(
        draw_err.code,
        laser_contracts::draw_ai::DrawAiErrorCode::InvalidSettings
    );
}

#[test]
fn provider_routes_expose_validate_and_propagate_vendor_and_region_id() {
    let (_dir, service) = build_test_service();

    // 1) POST 显式传入合法 vendor_id + region_id，响应与 GET 快照均透出
    let (st, created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "阿里云百炼（国际）",
            "protocol": "dashscope",
            "vendor_id": "dashscope",
            "region_id": "intl_singapore",
            "enabled": true,
            "base_url": "https://dashscope-intl.aliyuncs.com",
            "key_requirement": "required",
            "api_key": "sk-dash-intl-valid",
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{created}");
    let pid = created["result"]["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["result"]["data"]["vendor_id"], "dashscope");
    assert_eq!(created["result"]["data"]["region_id"], "intl_singapore");
    let rev = created["result"]["registry_revision"].as_u64().unwrap();

    let (st_get, listed) = service.dispatch_json(
        "GET",
        "/api/ai/providers",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_get, 200, "{listed}");
    assert_eq!(listed["result"]["providers"][0]["vendor_id"], "dashscope");
    assert_eq!(
        listed["result"]["providers"][0]["region_id"],
        "intl_singapore"
    );

    // 2) POST 不传 vendor_id / region_id 时自动推导并写回
    let (st_auto, auto_created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "本机 Ollama",
            "protocol": "local_gateway",
            "gateway_preset": "ollama",
            "enabled": true,
            "base_url": "http://127.0.0.1:11434/v1",
            "key_requirement": "optional",
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_auto, 200, "{auto_created}");
    assert_eq!(auto_created["result"]["data"]["vendor_id"], "ollama");
    assert_eq!(auto_created["result"]["data"]["region_id"], "loopback");
    let rev = auto_created["result"]["registry_revision"]
        .as_u64()
        .unwrap();

    // 3) PUT 仅修改名称且未传 vendor_id/region_id 时保留原有值；修改 base_url 且未传时自动重推导防漂移；显式传入合法值透传落库
    let (st_keep, kept) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{pid}"),
        &json!({
            "name": "阿里云百炼（国际改名）",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": "https://dashscope-intl.aliyuncs.com",
            "key_requirement": "required",
            "key_action": {"action": "keep"},
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_keep, 200, "{kept}");
    assert_eq!(kept["result"]["data"]["vendor_id"], "dashscope");
    assert_eq!(kept["result"]["data"]["region_id"], "intl_singapore");
    let rev = kept["result"]["registry_revision"].as_u64().unwrap();

    let (st_drift, drifted) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{pid}"),
        &json!({
            "name": "阿里云百炼（切国内）",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": "https://dashscope.aliyuncs.com",
            "key_requirement": "required",
            "key_action": {"action": "set", "value": "sk-dash-cn-new"},
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_drift, 200, "{drifted}");
    assert_eq!(drifted["result"]["data"]["vendor_id"], "dashscope");
    assert_eq!(drifted["result"]["data"]["region_id"], "cn_beijing");
    let rev = drifted["result"]["registry_revision"].as_u64().unwrap();

    let (st_explicit, explicit) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{pid}"),
        &json!({
            "name": "阿里云百炼（显式千问开放平台区域）",
            "protocol": "dashscope",
            "vendor_id": "dashscope",
            "region_id": "cn_qianwen_maas",
            "enabled": true,
            "base_url": "https://maas.qianwenaiapi.com",
            "key_requirement": "required",
            "key_action": {"action": "set", "value": "sk-dash-maas-new"},
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_explicit, 200, "{explicit}");
    assert_eq!(explicit["result"]["data"]["vendor_id"], "dashscope");
    assert_eq!(explicit["result"]["data"]["region_id"], "cn_qianwen_maas");
    let rev = explicit["result"]["registry_revision"].as_u64().unwrap();

    // 4) POST 与 PUT 遇到非法字符串（未知厂商/空串/未知区域/仅传 region_id/协议错配/区域源站错配）或非法类型（数字/布尔/数组）一律返回 400
    let invalid_cases = [
        json!({"vendor_id": "no_such_vendor"}),
        json!({"vendor_id": ""}),
        json!({"vendor_id": "dashscope", "region_id": "mars"}),
        json!({"vendor_id": "dashscope", "region_id": ""}),
        json!({"vendor_id": "dashscope", "region_id": "cn_qianwen_maas"}),
        json!({"vendor_id": "openrouter", "region_id": "default"}),
        json!({"vendor_id": "local_onejev", "region_id": "loopback"}),
        json!({"region_id": "cn_beijing"}),
        json!({"vendor_id": 123}),
        json!({"vendor_id": "dashscope", "region_id": true}),
        json!({"vendor_id": ["dashscope"]}),
    ];

    for extra in &invalid_cases {
        let mut post_body = json!({
            "name": "非法厂商测试",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": "https://dashscope.aliyuncs.com",
            "key_requirement": "required",
            "api_key": "sk-bad-case",
            "expected_registry_revision": rev
        });
        for (k, v) in extra.as_object().unwrap() {
            post_body[k] = v.clone();
        }
        let (st_bad_post, body_bad_post) = service.dispatch_json(
            "POST",
            "/api/ai/providers",
            &post_body,
            CallerContext::Desktop,
        );
        assert_eq!(
            st_bad_post, 400,
            "POST 非法 vendor_id/region_id 必须返回 400 ({extra}): {body_bad_post}"
        );

        let mut put_body = json!({
            "name": "非法厂商更新测试",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": "https://dashscope.aliyuncs.com",
            "key_requirement": "required",
            "key_action": {"action": "set", "value": "sk-bad-put"},
            "expected_registry_revision": rev
        });
        for (k, v) in extra.as_object().unwrap() {
            put_body[k] = v.clone();
        }
        let (st_bad_put, body_bad_put) = service.dispatch_json(
            "PUT",
            &format!("/api/ai/providers/{pid}"),
            &put_body,
            CallerContext::Desktop,
        );
        assert_eq!(
            st_bad_put, 400,
            "PUT 非法 vendor_id/region_id 必须返回 400 ({extra}): {body_bad_put}"
        );
        assert_ne!(
            body_bad_put["detail"]["error_code"], "binding_scope_changed_requires_key_reset",
            "PUT 必须因 vendor_id/region_id 校验失败返回 400 ({extra}): {body_bad_put}"
        );
    }
}

#[test]
fn draw_image_dashscope_rotated_to_sk_sp_reports_not_ready_and_blocks_outbound() {
    let (_dir, service) = build_test_service();

    let stub = StubHttpServer::start(|_| {
        (
            200,
            "application/json".into(),
            b"{}".to_vec(),
            std::time::Duration::ZERO,
        )
    });

    // 1) 创建百炼按量付费供应商，同时绑定 draw_image（支持生图与改图）与 draw_text
    let (st_c, created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "百炼生图账号",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "required",
            "api_key": "sk-payg-normal-key",
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_c, 200, "{created}");
    let pid = created["result"]["data"]["id"].as_str().unwrap().to_owned();
    let scope = created["result"]["data"]["binding_scope"].clone();
    let rev = created["result"]["registry_revision"].as_u64().unwrap();

    let (st_bi, bi) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_image",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": pid,
                "model_id": "qwen-image-plus",
                "expected_binding_scope": scope
            },
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_bi, 200, "{bi}");
    let rev = bi["result"]["registry_revision"].as_u64().unwrap();

    let (st_bt, bt) = service.dispatch_json(
        "PUT",
        "/api/ai/slots/draw_text",
        &json!({
            "binding": {
                "mode": "registry_ref",
                "provider_id": pid,
                "model_id": "qwen-plus",
                "expected_binding_scope": scope
            },
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_bt, 200, "{bt}");
    let rev = bt["result"]["registry_revision"].as_u64().unwrap();

    // 轮换前：draw_image、draw_edit、draw_text 与 /api/ai/readiness 全部为 ready
    let (st_before, cfg_before) = service.dispatch_json(
        "GET",
        "/api/draw/ai-settings",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_before, 200, "{cfg_before}");
    assert_eq!(cfg_before["result"]["draw_image"]["readiness"], "ready");
    assert_eq!(cfg_before["result"]["draw_edit"]["readiness"], "ready");
    assert_eq!(cfg_before["result"]["draw_text"]["readiness"], "ready");

    let (st_r_before, r_before) = service.dispatch_json(
        "GET",
        "/api/ai/readiness",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_r_before, 200, "{r_before}");
    assert_eq!(r_before["result"]["slots"]["draw_image"], "ready");
    assert_eq!(r_before["result"]["slots"]["draw_text"], "ready");

    // 2) 通过 PUT /api/ai/providers/{id} 将密钥轮换为 Token Plan 套餐密钥 sk-sp-...
    let (st_rot, rotated) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{pid}"),
        &json!({
            "name": "百炼生图账号",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "required",
            "key_action": {"action": "set", "value": "sk-sp-token-plan-rotated"},
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_rot, 200, "{rotated}");
    let rev = rotated["result"]["registry_revision"].as_u64().unwrap();

    // 轮换后：draw_image 与 draw_edit 必须报 invalid 且 reason 提示 sk-sp-，绝不误报 ready；draw_text 仍为 ready
    let (st_after, cfg_after) = service.dispatch_json(
        "GET",
        "/api/draw/ai-settings",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_after, 200, "{cfg_after}");
    assert_eq!(
        cfg_after["result"]["draw_image"]["readiness"], "invalid",
        "{cfg_after}"
    );
    assert!(
        cfg_after["result"]["draw_image"]["reason"]
            .as_str()
            .unwrap_or("")
            .contains("sk-sp-"),
        "{cfg_after}"
    );
    assert_eq!(
        cfg_after["result"]["draw_edit"]["readiness"], "invalid",
        "{cfg_after}"
    );
    assert!(
        cfg_after["result"]["draw_edit"]["reason"]
            .as_str()
            .unwrap_or("")
            .contains("sk-sp-"),
        "{cfg_after}"
    );
    assert_eq!(
        cfg_after["result"]["draw_text"]["readiness"], "ready",
        "draw_text 允许使用 sk-sp- 套餐密钥: {cfg_after}"
    );

    let (st_r_after, r_after) = service.dispatch_json(
        "GET",
        "/api/ai/readiness",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_r_after, 200, "{r_after}");
    assert_eq!(r_after["result"]["slots"]["draw_image"], "invalid");
    assert_eq!(r_after["result"]["slots"]["draw_text"], "ready");

    // 实际发起生图与出站 verify.rs 保持一致：400 拒绝且 0 次发网
    let (st_gen, gen_body) = service.dispatch_json(
        "POST",
        "/api/draw/ai-generate",
        &json!({"preset": "line_art", "prompt": "一只猫"}),
        CallerContext::Desktop,
    );
    assert_eq!(st_gen, 400, "{gen_body}");
    assert!(
        gen_body["result"].as_str().unwrap_or("").contains("sk-sp-"),
        "{gen_body}"
    );
    assert_eq!(stub.captured().len(), 0, "sk-sp- 拦截后必须严格 0 次发网");

    // 3) 换回按量付费 sk- 密钥后恢复 ready
    let (st_restore, restored) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{pid}"),
        &json!({
            "name": "百炼生图账号",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "required",
            "key_action": {"action": "set", "value": "sk-payg-restored-key"},
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_restore, 200, "{restored}");

    let (_, cfg_restored) = service.dispatch_json(
        "GET",
        "/api/draw/ai-settings",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(cfg_restored["result"]["draw_image"]["readiness"], "ready");
    assert_eq!(cfg_restored["result"]["draw_edit"]["readiness"], "ready");

    let (_, r_restored) = service.dispatch_json(
        "GET",
        "/api/ai/readiness",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(r_restored["result"]["slots"]["draw_image"], "ready");

    // 4) Nit #3 回归：历史库中 draw_image 指向不支持的协议（TypeSafe）且模型名为空时，
    //    经 validate_slot_protocol 直接报 invalid（绝不误报 unconfigured，也无需占位模型名）
    let rev_ts = restored["result"]["registry_revision"].as_u64().unwrap();
    let (st_ts, ts_created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "TypeSafe 协议测试",
            "protocol": "typesafe",
            "enabled": true,
            "base_url": "https://api.typesafe.ai/v1",
            "key_requirement": "required",
            "api_key": "ts-key-nit3",
            "expected_registry_revision": rev_ts
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_ts, 200, "{ts_created}");
    let ts_id = ts_created["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ts_scope = ts_created["result"]["data"]["binding_scope"].clone();
    let raw_binding = json!({
        "mode": "registry_ref",
        "provider_id": ts_id,
        "model_id": "",
        "expected_binding_scope": ts_scope
    })
    .to_string();
    service
        .runtime_db
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .test_execute_batch(&format!(
            "UPDATE ai_slots SET binding_json = '{}' WHERE slot_kind = 'draw_image';",
            raw_binding.replace('\'', "''")
        ))
        .unwrap();

    let (st_nit3, cfg_nit3) = service.dispatch_json(
        "GET",
        "/api/draw/ai-settings",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_nit3, 200, "{cfg_nit3}");
    assert_eq!(
        cfg_nit3["result"]["draw_image"]["readiness"], "invalid",
        "{cfg_nit3}"
    );
    assert!(
        cfg_nit3["result"]["draw_image"]["reason"]
            .as_str()
            .unwrap_or("")
            .contains("TypeSafe"),
        "{cfg_nit3}"
    );
}

#[test]
fn single_auth_header_invariant_across_all_protocols_and_probe_helpers() {
    use crate::draw_ai_cloud::async_upstream::{
        apply_auth_header_scheme, apply_protocol_auth, async_probe_get_with_client,
        async_probe_post_json_with_client, build_async_pinned_client,
    };
    use moss_ai_protocol::registry::{AuthHeaderScheme, ProviderProtocolFamily};

    const ALL_AUTH_HEADER_NAMES: &[&str] = &[
        "authorization",
        "x-goog-api-key",
        "x-api-key",
        "x-api-access-key",
        "x-api-app-key",
    ];

    let client = reqwest::Client::new();
    let sample_url = "http://127.0.0.1:9/probe";
    let secret = "single-auth-secret-token";

    // 1) 穷举全部 13 个协议族：apply_protocol_auth 严格复用 protocol.auth_header_scheme()，
    //    绝不双头并喷；None 零鉴权头；DoubaoApiKeyOrPair 显式拒绝（无论有无密钥）。
    let all_protocols = [
        ProviderProtocolFamily::OpenRouter,
        ProviderProtocolFamily::TypeSafe,
        ProviderProtocolFamily::OpenAiCompat,
        ProviderProtocolFamily::DashScope,
        ProviderProtocolFamily::GeminiNative,
        ProviderProtocolFamily::LocalGateway,
        ProviderProtocolFamily::DoubaoWs,
        ProviderProtocolFamily::EdgeTts,
        ProviderProtocolFamily::GptSovits,
        ProviderProtocolFamily::Deepgram,
        ProviderProtocolFamily::FishAudio,
        ProviderProtocolFamily::ElevenLabs,
        ProviderProtocolFamily::AssemblyAi,
    ];

    for protocol in all_protocols {
        let built = apply_protocol_auth(client.get(sample_url), protocol, Some(secret));
        match protocol.auth_header_scheme() {
            AuthHeaderScheme::AuthorizationBearer => {
                let req = built.expect("Bearer 协议应成功构建请求").build().unwrap();
                let headers = req.headers();
                assert_eq!(
                    headers.get("authorization").and_then(|v| v.to_str().ok()),
                    Some("Bearer single-auth-secret-token"),
                    "{protocol:?} 必须仅携带 Authorization: Bearer"
                );
                let present: Vec<&str> = ALL_AUTH_HEADER_NAMES
                    .iter()
                    .copied()
                    .filter(|name| headers.contains_key(*name))
                    .collect();
                assert_eq!(
                    present,
                    vec!["authorization"],
                    "{protocol:?} 不得同时附带第二个鉴权头: {present:?}"
                );
            }
            AuthHeaderScheme::XGoogApiKey => {
                let req = built
                    .expect("XGoogApiKey 协议应成功构建请求")
                    .build()
                    .unwrap();
                let headers = req.headers();
                assert_eq!(
                    headers.get("x-goog-api-key").and_then(|v| v.to_str().ok()),
                    Some(secret),
                    "{protocol:?} 必须仅携带 x-goog-api-key"
                );
                let present: Vec<&str> = ALL_AUTH_HEADER_NAMES
                    .iter()
                    .copied()
                    .filter(|name| headers.contains_key(*name))
                    .collect();
                assert_eq!(
                    present,
                    vec!["x-goog-api-key"],
                    "{protocol:?} 不得同时附带第二个鉴权头: {present:?}"
                );
            }
            AuthHeaderScheme::None => {
                let req = built.expect("None 协议应成功构建无头请求").build().unwrap();
                let headers = req.headers();
                for name in ALL_AUTH_HEADER_NAMES {
                    assert!(
                        !headers.contains_key(*name),
                        "{protocol:?}（AuthHeaderScheme::None）绝不得附带 {name}"
                    );
                }
            }
            AuthHeaderScheme::DoubaoApiKeyOrPair
            | AuthHeaderScheme::AuthorizationToken
            | AuthHeaderScheme::AuthorizationRaw
            | AuthHeaderScheme::XiApiKey => {
                let err = built.expect_err("专用语音协议不走通用 HTTP 上游鉴权，必须拒绝");
                assert_eq!(
                    err.code,
                    laser_contracts::draw_ai::DrawAiErrorCode::InvalidSettings
                );
                let err_no_key = apply_protocol_auth(client.get(sample_url), protocol, None)
                    .expect_err("专用语音协议即使无密钥也不得放行 HTTP 上游");
                assert_eq!(
                    err_no_key.code,
                    laser_contracts::draw_ai::DrawAiErrorCode::InvalidSettings
                );
            }
        }
    }

    // 显式核验 apply_auth_header_scheme 对无密钥 Bearer / XGoogApiKey 均不发任何鉴权头
    for scheme in [
        AuthHeaderScheme::AuthorizationBearer,
        AuthHeaderScheme::XGoogApiKey,
        AuthHeaderScheme::None,
    ] {
        let req = apply_auth_header_scheme(client.get(sample_url), scheme, Some("   "))
            .unwrap()
            .build()
            .unwrap();
        for name in ALL_AUTH_HEADER_NAMES {
            assert!(!req.headers().contains_key(*name));
        }
    }

    // 2) 本地回环真实 HTTP 报文线缆级断言：async_probe_get_with_client / async_probe_post_json_with_client
    let stub = StubHttpServer::start(|_| {
        (
            200,
            "application/json".into(),
            b"{\"ok\":true}".to_vec(),
            std::time::Duration::ZERO,
        )
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let probe_url = format!("{}/probe", stub.base_url);
    rt.block_on(async {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let pinned = build_async_pinned_client(&probe_url, deadline, 5, true)
            .await
            .unwrap();

        async_probe_get_with_client(
            &pinned,
            &probe_url,
            AuthHeaderScheme::AuthorizationBearer,
            Some("wire-bearer-key"),
            deadline,
            5,
            64 * 1024,
        )
        .await
        .expect("GET Bearer");

        async_probe_get_with_client(
            &pinned,
            &probe_url,
            AuthHeaderScheme::XGoogApiKey,
            Some("wire-goog-key"),
            deadline,
            5,
            64 * 1024,
        )
        .await
        .expect("GET XGoogApiKey");

        async_probe_get_with_client(
            &pinned,
            &probe_url,
            AuthHeaderScheme::None,
            Some("must-not-leak-on-none"),
            deadline,
            5,
            64 * 1024,
        )
        .await
        .expect("GET None");

        let doubao_get_err = async_probe_get_with_client(
            &pinned,
            &probe_url,
            AuthHeaderScheme::DoubaoApiKeyOrPair,
            Some("appid:token"),
            deadline,
            5,
            64 * 1024,
        )
        .await
        .expect_err("GET DoubaoApiKeyOrPair 必须拒发");
        assert_eq!(doubao_get_err.0, None);

        async_probe_post_json_with_client(
            &pinned,
            &probe_url,
            AuthHeaderScheme::AuthorizationBearer,
            Some("wire-post-bearer"),
            &json!({"ping": true}),
            deadline,
            5,
            64 * 1024,
        )
        .await
        .expect("POST Bearer");

        async_probe_post_json_with_client(
            &pinned,
            &probe_url,
            AuthHeaderScheme::XGoogApiKey,
            Some("wire-post-goog"),
            &json!({"ping": true}),
            deadline,
            5,
            64 * 1024,
        )
        .await
        .expect("POST XGoogApiKey");

        async_probe_post_json_with_client(
            &pinned,
            &probe_url,
            AuthHeaderScheme::None,
            Some("must-not-leak-post"),
            &json!({"ping": true}),
            deadline,
            5,
            64 * 1024,
        )
        .await
        .expect("POST None");

        let doubao_post_err = async_probe_post_json_with_client(
            &pinned,
            &probe_url,
            AuthHeaderScheme::DoubaoApiKeyOrPair,
            Some("appid:token"),
            &json!({"ping": true}),
            deadline,
            5,
            64 * 1024,
        )
        .await
        .expect_err("POST DoubaoApiKeyOrPair 必须拒发");
        assert_eq!(doubao_post_err.0, None);
    });

    let captured = stub.captured();
    assert_eq!(
        captured.len(),
        6,
        "DoubaoApiKeyOrPair 的 GET/POST 均不得触网，应仅收到 6 次合法请求"
    );
    // 0: GET Bearer
    assert_eq!(
        captured[0].header("authorization"),
        Some("Bearer wire-bearer-key")
    );
    assert!(captured[0].header("x-goog-api-key").is_none());
    assert!(captured[0].header("x-api-key").is_none());
    // 1: GET XGoogApiKey
    assert_eq!(captured[1].header("x-goog-api-key"), Some("wire-goog-key"));
    assert!(captured[1].header("authorization").is_none());
    assert!(captured[1].header("x-api-key").is_none());
    // 2: GET None
    for name in ALL_AUTH_HEADER_NAMES {
        assert!(captured[2].header(name).is_none());
    }
    // 3: POST Bearer
    assert_eq!(
        captured[3].header("authorization"),
        Some("Bearer wire-post-bearer")
    );
    assert!(captured[3].header("x-goog-api-key").is_none());
    // 4: POST XGoogApiKey
    assert_eq!(captured[4].header("x-goog-api-key"), Some("wire-post-goog"));
    assert!(captured[4].header("authorization").is_none());
    // 5: POST None
    for name in ALL_AUTH_HEADER_NAMES {
        assert!(captured[5].header(name).is_none());
    }

    // 3) 通过真实 /api/ai/providers/test 端到端校验 GeminiNative 与 OpenAiCompat 仅发各自单一鉴权头
    let (_dir, service) = build_test_service();
    let e2e_stub = StubHttpServer::start(|req| {
        if req.path.starts_with("/v1beta/models") {
            (
                200,
                "application/json".into(),
                b"{\"models\":[]}".to_vec(),
                std::time::Duration::ZERO,
            )
        } else {
            (
                200,
                "application/json".into(),
                b"{\"data\":[]}".to_vec(),
                std::time::Duration::ZERO,
            )
        }
    });
    let (st_gem, body_gem) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &json!({
            "draft": {
                "protocol": "gemini_native",
                "base_url": e2e_stub.base_url,
                "key_requirement": "required",
                "api_key": "e2e-gemini-key"
            }
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_gem, 200, "{body_gem}");

    let (st_oai, body_oai) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &json!({
            "draft": {
                "protocol": "openai_compat",
                "base_url": format!("{}/v1", e2e_stub.base_url),
                "key_requirement": "required",
                "api_key": "e2e-openai-key"
            }
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_oai, 200, "{body_oai}");

    let e2e_reqs = e2e_stub.captured();
    assert_eq!(e2e_reqs.len(), 2);
    assert_eq!(e2e_reqs[0].header("x-goog-api-key"), Some("e2e-gemini-key"));
    assert!(e2e_reqs[0].header("authorization").is_none());
    assert_eq!(
        e2e_reqs[1].header("authorization"),
        Some("Bearer e2e-openai-key")
    );
    assert!(e2e_reqs[1].header("x-goog-api-key").is_none());
}

#[test]
fn zero_auto_paid_probe_and_no_multiprotocol_fanout_on_create_update_and_refresh() {
    let (_dir, mut service) = build_test_service();

    let stub = StubHttpServer::start(|req| {
        if req.path == "/v1/models" {
            (
                200,
                "application/json".into(),
                b"{\"data\":[{\"id\":\"custom-chat-model\"}]}".to_vec(),
                std::time::Duration::ZERO,
            )
        } else if req.path == "/api/tags" {
            (
                200,
                "application/json".into(),
                b"{\"models\":[]}".to_vec(),
                std::time::Duration::ZERO,
            )
        } else {
            (
                404,
                "application/json".into(),
                b"{\"error\":\"unexpected endpoint\"}".to_vec(),
                std::time::Duration::ZERO,
            )
        }
    });

    // 为 3 个语音协议准备非阻塞回环监听套接字，证明录入与 models/refresh 严格 0 次 TCP 建连
    let silent_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let silent_addr = silent_listener.local_addr().unwrap();
    silent_listener.set_nonblocking(true).unwrap();

    // 1) 自定义地址录入与修改：严禁自动发任何探测请求（0 触网）
    let (st_oai, oai_created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "自定义 OpenAI 兼容",
            "protocol": "openai_compat",
            "enabled": true,
            "base_url": format!("{}/v1", stub.base_url),
            "key_requirement": "required",
            "api_key": "sk-custom-no-auto-probe",
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_oai, 200, "{oai_created}");
    let oai_id = oai_created["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let rev = oai_created["result"]["registry_revision"].as_u64().unwrap();

    let (st_upd, oai_updated) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{oai_id}"),
        &json!({
            "name": "自定义 OpenAI 兼容（改名）",
            "protocol": "openai_compat",
            "enabled": true,
            "base_url": format!("{}/v1", stub.base_url),
            "key_requirement": "required",
            "key_action": {"action": "keep"},
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_upd, 200, "{oai_updated}");
    let rev = oai_updated["result"]["registry_revision"].as_u64().unwrap();

    let (st_gw, gw_created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "自定义本机网关",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": format!("{}/v1", stub.base_url),
            "key_requirement": "optional",
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_gw, 200, "{gw_created}");
    let gw_id = gw_created["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let rev = gw_created["result"]["registry_revision"].as_u64().unwrap();

    let (st_ol, ol_created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "自定义 Ollama",
            "protocol": "local_gateway",
            "gateway_preset": "ollama",
            "enabled": true,
            "base_url": format!("{}/v1", stub.base_url),
            "key_requirement": "optional",
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_ol, 200, "{ol_created}");
    let ol_id = ol_created["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let rev = ol_created["result"]["registry_revision"].as_u64().unwrap();

    let (st_ts, ts_created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "TypeSafe 决策",
            "protocol": "typesafe",
            "enabled": true,
            "base_url": "https://api.typesafe.ai/v1",
            "key_requirement": "required",
            "api_key": "ts-no-auto-probe",
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_ts, 200, "{ts_created}");
    let ts_id = ts_created["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let rev = ts_created["result"]["registry_revision"].as_u64().unwrap();

    let (st_db, db_created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "豆包语音",
            "protocol": "doubao_ws",
            "enabled": true,
            "base_url": format!("ws://{silent_addr}/api/v3/sauc/bigmodel_async"),
            "key_requirement": "required",
            "api_key": "appid123:token456",
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_db, 200, "{db_created}");
    let db_id = db_created["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let rev = db_created["result"]["registry_revision"].as_u64().unwrap();

    let (st_edge, edge_created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "微软 Edge 朗读",
            "protocol": "edge_tts",
            "enabled": true,
            "base_url": format!("ws://{silent_addr}/consumer/speech/synthesize/readaloud/edge/v1"),
            "key_requirement": "optional",
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_edge, 200, "{edge_created}");
    let edge_id = edge_created["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let rev = edge_created["result"]["registry_revision"]
        .as_u64()
        .unwrap();

    let (st_sovits, sovits_created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "自建声音克隆",
            "protocol": "gpt_sovits",
            "enabled": true,
            "base_url": format!("http://{silent_addr}"),
            "key_requirement": "optional",
            "expected_registry_revision": rev
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_sovits, 200, "{sovits_created}");
    let sovits_id = sovits_created["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    assert_eq!(
        stub.captured().len(),
        0,
        "创建和修改自定义供应商绝不得自动发任何探测请求"
    );
    assert!(
        silent_listener.accept().is_err(),
        "创建语音供应商绝不得自动建连"
    );

    // 2) TypeSafe 仅一次免费 GET，另 3 种语音协议只读离线预设。
    let ts_stub = StubHttpServer::start(|_| {
        (
            200,
            "application/json".into(),
            br#"[{"id":"jev-future"},{"id":"jev-preview"}]"#.to_vec(),
            std::time::Duration::ZERO,
        )
    });
    service.jev_endpoint_override = Some(ts_stub.base_url.clone());
    let (st_ts_ref, ts_ref) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{ts_id}/models/refresh"),
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_ts_ref, 200, "{ts_ref}");
    assert_eq!(ts_ref["result"]["discovered_count"], 2);
    assert_eq!(ts_ref["result"]["partial_refresh"], false);
    assert_eq!(
        ts_ref["result"]["provider"]["models"][0]["id"],
        "jev-future"
    );
    let ts_requests = ts_stub.captured();
    assert_eq!(ts_requests.len(), 1);
    assert_eq!(ts_requests[0].method, "GET");
    assert_eq!(ts_requests[0].path, "/v1/models");

    let (st_db_ref, db_ref) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{db_id}/models/refresh"),
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_db_ref, 200, "{db_ref}");
    let db_models = db_ref["result"]["provider"]["models"].as_array().unwrap();
    assert!(
        db_models
            .iter()
            .any(|m| m["id"] == "volc.bigasr.sauc.duration"
                && m["detected_capabilities"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("asr"))),
        "DoubaoWs 静态预设必须包含 ASR 资源 ID: {db_ref}"
    );
    assert!(
        db_models.iter().any(|m| m["id"] == "seed-tts-2.0"
            && m["detected_capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!("tts"))),
        "DoubaoWs 静态预设必须包含 TTS 资源 ID: {db_ref}"
    );

    let (st_edge_ref, edge_ref) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{edge_id}/models/refresh"),
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_edge_ref, 200, "{edge_ref}");
    let edge_models = edge_ref["result"]["provider"]["models"].as_array().unwrap();
    assert_eq!(edge_models.len(), 1);
    assert_eq!(edge_models[0]["id"], "edge-tts");
    assert!(
        edge_models[0]["detected_capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("tts"))
    );

    let (st_sv_ref, sv_ref) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{sovits_id}/models/refresh"),
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_sv_ref, 200, "{sv_ref}");
    let sv_models = sv_ref["result"]["provider"]["models"].as_array().unwrap();
    assert!(sv_models.iter().any(|m| m["id"] == "gpt-sovits"));
    assert!(sv_models.iter().any(|m| m["id"] == "indextts"));
    assert!(
        silent_listener.accept().is_err(),
        "DoubaoWs / EdgeTts / GptSovits 刷新模型绝不得发网"
    );

    // 3) 自定义 OpenAiCompat / LocalGateway(custom_loopback) 刷新最多 1 次免费 GET /models，
    //    Ollama 最多 1 次免费 GET /api/tags；绝不发付费推理 POST，绝不向多协议扇出探测
    let (st_oai_ref, oai_ref) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{oai_id}/models/refresh"),
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_oai_ref, 200, "{oai_ref}");
    let reqs_after_oai = stub.captured();
    assert_eq!(
        reqs_after_oai.len(),
        1,
        "自定义 OpenAiCompat models/refresh 必须最多发 1 次免费 GET /models，禁止多协议扇出"
    );
    assert_eq!(reqs_after_oai[0].method, "GET");
    assert_eq!(reqs_after_oai[0].path, "/v1/models");
    assert_eq!(
        reqs_after_oai[0].header("authorization"),
        Some("Bearer sk-custom-no-auto-probe")
    );
    assert!(reqs_after_oai[0].header("x-goog-api-key").is_none());

    let (st_gw_ref, gw_ref) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{gw_id}/models/refresh"),
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_gw_ref, 200, "{gw_ref}");
    let reqs_after_gw = stub.captured();
    assert_eq!(
        reqs_after_gw.len(),
        2,
        "自定义 LocalGateway models/refresh 必须最多新增 1 次免费 GET /models"
    );
    assert_eq!(reqs_after_gw[1].method, "GET");
    assert_eq!(reqs_after_gw[1].path, "/v1/models");
    assert!(reqs_after_gw[1].header("authorization").is_none());

    let (st_ol_ref, ol_ref) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{ol_id}/models/refresh"),
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_ol_ref, 200, "{ol_ref}");
    let reqs_after_ol = stub.captured();
    assert_eq!(
        reqs_after_ol.len(),
        3,
        "Ollama 空列表刷新必须仅发 1 次免费 GET /api/tags"
    );
    assert_eq!(reqs_after_ol[2].method, "GET");
    assert_eq!(reqs_after_ol[2].path, "/api/tags");
}

#[test]
fn voice_only_protocols_rejected_in_http_test_draw_slots_and_decision_slots() {
    use crate::draw_ai_cloud::async_upstream::{
        AsyncDrawTarget, execute_async_image, post_json_async,
    };
    use laser_contracts::draw_ai::DrawAiErrorCode;
    use moss_ai_protocol::registry::{ImageApiDialect, ProviderProtocolFamily};

    let (_dir, service) = build_test_service();

    let silent_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let silent_addr = silent_listener.local_addr().unwrap();
    silent_listener.set_nonblocking(true).unwrap();

    // 1) 创建 3 个语音专用协议供应商（全部指向本地静默监听端口，断言全程 0 次建连）
    let mut rev = 0u64;
    let create_voice_provider = |service: &ApiService, body: Value| -> (String, Value, u64) {
        let (st, res) =
            service.dispatch_json("POST", "/api/ai/providers", &body, CallerContext::Desktop);
        assert_eq!(st, 200, "{res}");
        let id = res["result"]["data"]["id"].as_str().unwrap().to_owned();
        let scope = res["result"]["data"]["binding_scope"].clone();
        let next_rev = res["result"]["registry_revision"].as_u64().unwrap();
        (id, scope, next_rev)
    };

    let (doubao_id, doubao_scope, next_rev) = create_voice_provider(
        &service,
        json!({
            "name": "豆包流式",
            "protocol": "doubao_ws",
            "enabled": true,
            "base_url": format!("ws://{silent_addr}/api/v3/sauc/bigmodel_async"),
            "key_requirement": "required",
            "api_key": "db-api-key-only",
            "expected_registry_revision": rev
        }),
    );
    rev = next_rev;

    let (edge_id, edge_scope, next_rev) = create_voice_provider(
        &service,
        json!({
            "name": "Edge 朗读",
            "protocol": "edge_tts",
            "enabled": true,
            "base_url": format!("ws://{silent_addr}/consumer/speech/synthesize/readaloud/edge/v1"),
            "key_requirement": "optional",
            "expected_registry_revision": rev
        }),
    );
    rev = next_rev;

    let (sovits_id, sovits_scope, next_rev) = create_voice_provider(
        &service,
        json!({
            "name": "GPT-SoVITS",
            "protocol": "gpt_sovits",
            "enabled": true,
            "base_url": format!("http://{silent_addr}"),
            "key_requirement": "optional",
            "expected_registry_revision": rev
        }),
    );
    rev = next_rev;

    // 2) /api/ai/providers/test（provider_id 与 draft 两种模式）一律诚实返回 HTTP 400 provider_test_unsupported_protocol，0 次发网
    for pid in [&doubao_id, &edge_id, &sovits_id] {
        let (st, body) = service.dispatch_json(
            "POST",
            "/api/ai/providers/test",
            &json!({"provider_id": pid}),
            CallerContext::Desktop,
        );
        assert_eq!(st, 400, "provider_id={pid} 必须返回 400: {body}");
        assert_eq!(body["success"], false);
        assert_eq!(
            body["detail"]["error_code"], "provider_test_unsupported_protocol",
            "{body}"
        );
    }
    for draft in [
        json!({
            "protocol": "doubao_ws",
            "base_url": format!("ws://{silent_addr}/api/v3/sauc/bigmodel_async"),
            "key_requirement": "required",
            "api_key": "db-draft-key"
        }),
        json!({
            "protocol": "edge_tts",
            "base_url": format!("ws://{silent_addr}/consumer/speech/synthesize/readaloud/edge/v1"),
            "key_requirement": "optional"
        }),
        json!({
            "protocol": "gpt_sovits",
            "base_url": format!("http://{silent_addr}"),
            "key_requirement": "optional"
        }),
    ] {
        let (st, body) = service.dispatch_json(
            "POST",
            "/api/ai/providers/test",
            &json!({"draft": draft}),
            CallerContext::Desktop,
        );
        assert_eq!(st, 400, "draft={draft} 必须返回 400: {body}");
        assert_eq!(body["success"], false);
        assert_eq!(
            body["detail"]["error_code"], "provider_test_unsupported_protocol",
            "{body}"
        );
    }

    // 3) 槽位越界拦截：画板（draw_image/draw_text）、决策（laser_feedback/voice_jev）、对话/视觉均拒绝 3 个语音协议；
    //    EdgeTts 与 GptSovits 也拒绝 voice_asr
    let forbidden_matrix: &[(&str, &Value, &str, &[&str])] = &[
        (
            &doubao_id,
            &doubao_scope,
            "seed-tts-2.0",
            &[
                "draw_image",
                "draw_text",
                "laser_feedback",
                "voice_llm",
                "voice_vision",
                "voice_jev",
            ],
        ),
        (
            &edge_id,
            &edge_scope,
            "edge-tts",
            &[
                "draw_image",
                "draw_text",
                "laser_feedback",
                "voice_llm",
                "voice_vision",
                "voice_jev",
                "voice_asr",
            ],
        ),
        (
            &sovits_id,
            &sovits_scope,
            "gpt-sovits",
            &[
                "draw_image",
                "draw_text",
                "laser_feedback",
                "voice_llm",
                "voice_vision",
                "voice_jev",
                "voice_asr",
            ],
        ),
    ];
    for &(pid, scope, model_id, slots) in forbidden_matrix {
        for &slot in slots {
            let (st, body) = service.dispatch_json(
                "PUT",
                &format!("/api/ai/slots/{slot}"),
                &json!({
                    "binding": {
                        "mode": "registry_ref",
                        "provider_id": pid,
                        "model_id": model_id,
                        "expected_binding_scope": scope
                    },
                    "expected_registry_revision": rev
                }),
                CallerContext::Desktop,
            );
            assert_eq!(st, 400, "槽位 {slot} 必须拒绝语音协议供应商 {pid}: {body}");
        }
    }

    // 4) 纵深防御：即使底层被直接调用或 SQLite 槽位被篡改，draw_ai_cloud / async_upstream / jev 均显式拒绝且 0 触网
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for (protocol, base_url, model) in [
        (
            ProviderProtocolFamily::DoubaoWs,
            format!("ws://{silent_addr}/api/v3/sauc/bigmodel_async"),
            "seed-tts-2.0",
        ),
        (
            ProviderProtocolFamily::EdgeTts,
            format!("ws://{silent_addr}/consumer/speech/synthesize/readaloud/edge/v1"),
            "edge-tts",
        ),
        (
            ProviderProtocolFamily::GptSovits,
            format!("http://{silent_addr}"),
            "gpt-sovits",
        ),
    ] {
        let target = AsyncDrawTarget {
            protocol,
            base_url: base_url.clone(),
            api_key: Some("voice-secret".into()),
            strict_local_gateway: false,
            model: model.into(),
            image_dialect: ImageApiDialect::Auto,
            model_prefers_chat_image: false,
            credential_fingerprint: 0,
            verified_scope: None,
            forbid_ports: Vec::new(),
            timeout_secs: 5,
            poll_interval_override_ms: None,
        };
        let img_err = rt
            .block_on(execute_async_image(&target, "一只猫", None, None))
            .unwrap_err();
        assert_eq!(
            img_err.code,
            DrawAiErrorCode::InvalidSettings,
            "{protocol:?}"
        );

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let post_err = rt
            .block_on(post_json_async(
                &target,
                &format!("http://{silent_addr}/v1/chat/completions"),
                &json!({"model": model}),
                64 * 1024,
                deadline,
            ))
            .unwrap_err()
            .into_draw_error();
        assert_eq!(
            post_err.code,
            DrawAiErrorCode::InvalidSettings,
            "{protocol:?}"
        );
    }

    // 篡改 SQLite 将 draw_image / draw_text / laser_feedback 强行指向 3 语音协议 -> 全部报 invalid / 拒绝且 0 触网
    for (pid, scope, model) in [
        (&doubao_id, &doubao_scope, "seed-tts-2.0"),
        (&edge_id, &edge_scope, "edge-tts"),
        (&sovits_id, &sovits_scope, "gpt-sovits"),
    ] {
        let raw_binding = json!({
            "mode": "registry_ref",
            "provider_id": pid,
            "model_id": model,
            "expected_binding_scope": scope
        })
        .to_string();
        let escaped = raw_binding.replace('\'', "''");
        service
            .runtime_db
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .test_execute_batch(&format!(
                "UPDATE ai_slots SET binding_json = '{escaped}' WHERE slot_kind IN ('draw_image', 'draw_text', 'laser_feedback');"
            ))
            .unwrap();

        let (st_cfg, cfg) = service.dispatch_json(
            "GET",
            "/api/draw/ai-settings",
            &Value::Null,
            CallerContext::Desktop,
        );
        assert_eq!(st_cfg, 200, "{cfg}");
        assert_eq!(cfg["result"]["draw_image"]["readiness"], "invalid", "{cfg}");
        assert_eq!(cfg["result"]["draw_text"]["readiness"], "invalid", "{cfg}");

        let (st_gen, gen_body) = service.dispatch_json(
            "POST",
            "/api/draw/ai-generate",
            &json!({"preset": "line_art", "prompt": "猫"}),
            CallerContext::Desktop,
        );
        assert_eq!(st_gen, 400, "{gen_body}");

        let (st_svg, svg_body) = service.dispatch_json(
            "POST",
            "/api/draw/ai-generate",
            &json!({"preset": "simple_svg", "prompt": "门牌"}),
            CallerContext::Desktop,
        );
        assert_eq!(st_svg, 400, "{svg_body}");

        let (st_parse, parse_body) = service.dispatch_json(
            "POST",
            "/api/draw/ai-parse-instruction",
            &json!({
                "instruction": "加粗",
                "is_bitmap": true,
                "current_width_mm": 50.0,
                "current_height_mm": 50.0,
                "surface_only_material": false
            }),
            CallerContext::Desktop,
        );
        assert_eq!(st_parse, 400, "{parse_body}");

        let (st_jev, jev_body) = service.dispatch_json(
            "GET",
            "/api/jev/status",
            &Value::Null,
            CallerContext::Desktop,
        );
        assert_eq!(st_jev, 200, "{jev_body}");
        assert_eq!(
            jev_body["result"]["configured"], false,
            "laser_feedback 指向语音协议时 /api/jev/status 必须报未就绪: {jev_body}"
        );
        assert_eq!(jev_body["result"]["source"], "unconfigured", "{jev_body}");
        assert!(jev_body["result"].get("key_owner").is_none(), "{jev_body}");
        assert!(jev_body["result"].get("key_target").is_none(), "{jev_body}");
        assert!(jev_body["result"].get("masked_key").is_none(), "{jev_body}");

        let (st_jev_test, jev_test_body) =
            service.dispatch_json("POST", "/api/jev/test", &json!({}), CallerContext::Desktop);
        assert_eq!(
            st_jev_test, 404,
            "laser_feedback 指向语音协议时 /api/jev/test 必须 404 拒绝且 0 触网: {jev_test_body}"
        );
        assert_eq!(jev_test_body["success"], false);
    }

    assert!(
        silent_listener.accept().is_err(),
        "3 个语音协议在全部越界与 HTTP 探测路径上必须严格 0 次触网"
    );
}

#[test]
fn http_ai_providers_expose_safe_key_hint_omit_when_cleared_and_remain_untraced() {
    let (dir, service) = build_test_service();
    let settings_file = laser_runtime::settings_store::settings_path(dir.path());
    laser_runtime::settings_store::update(&settings_file, |m| {
        m.insert("process_trace_enabled".into(), json!(true));
        Ok(())
    })
    .unwrap();
    if let Some(trace) = service.process_trace() {
        trace.invalidate();
    }

    let raw_or_key = concat!("sk-or-", "v1-http-secret-payload-9f2c");
    let rotated_or_key = concat!("sk-or-", "v1-http-rotated-secret-4a8d");
    let raw_doubao_key = "66554433:doubao-http-secret-token-7788";
    let raw_short_key = "tok-short11";

    // 1) POST /api/ai/providers：长密钥返回安全头尾 key_hint，绝不含明文
    let (st1, created_or) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "OpenRouter 主账号",
            "protocol": "openrouter",
            "enabled": true,
            "base_url": "https://openrouter.ai/api/v1",
            "key_requirement": "required",
            "api_key": raw_or_key,
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st1, 200, "{created_or}");
    assert_eq!(created_or["result"]["data"]["has_key"], true);
    assert_eq!(created_or["result"]["data"]["key_hint"], "sk-or-••••9f2c");
    assert!(!created_or.to_string().contains(raw_or_key));
    let or_id = created_or["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let rev1 = created_or["result"]["registry_revision"].as_u64().unwrap();

    // 2) POST /api/ai/providers：豆包旧版 APPID:Token 隐藏开头 APPID
    let (st2, created_db) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "豆包语音",
            "protocol": "doubao_ws",
            "enabled": true,
            "base_url": "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
            "key_requirement": "required",
            "api_key": raw_doubao_key,
            "expected_registry_revision": rev1
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st2, 200, "{created_db}");
    assert_eq!(created_db["result"]["data"]["has_key"], true);
    assert_eq!(created_db["result"]["data"]["key_hint"], "••••7788");
    let created_db_str = created_db.to_string();
    assert!(!created_db_str.contains(raw_doubao_key));
    assert!(!created_db_str.contains("66554433"));
    let rev2 = created_db["result"]["registry_revision"].as_u64().unwrap();

    // 3) POST /api/ai/providers：短密钥返回 ••••（后续用于测试清空密钥后省略 key_hint）
    let (st3, created_gw) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "本机网关",
            "protocol": "local_gateway",
            "gateway_preset": "ollama",
            "enabled": true,
            "base_url": "http://127.0.0.1:11434/v1",
            "key_requirement": "optional",
            "api_key": raw_short_key,
            "expected_registry_revision": rev2
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st3, 200, "{created_gw}");
    assert_eq!(created_gw["result"]["data"]["has_key"], true);
    assert_eq!(created_gw["result"]["data"]["key_hint"], "••••");
    assert!(!created_gw.to_string().contains(raw_short_key));
    let gw_id = created_gw["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let rev3 = created_gw["result"]["registry_revision"].as_u64().unwrap();

    // 4) PUT /api/ai/providers/{id}：轮换密钥更新 key_hint；清空密钥后省略 key_hint
    let (st_rot, rot_body) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{or_id}"),
        &json!({
            "name": "OpenRouter 主账号",
            "protocol": "openrouter",
            "enabled": true,
            "base_url": "https://openrouter.ai/api/v1",
            "key_requirement": "required",
            "key_action": {"action": "set", "value": rotated_or_key},
            "expected_registry_revision": rev3
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_rot, 200, "{rot_body}");
    assert_eq!(rot_body["result"]["data"]["has_key"], true);
    assert_eq!(rot_body["result"]["data"]["key_hint"], "sk-or-••••4a8d");
    assert!(!rot_body.to_string().contains(rotated_or_key));
    assert!(!rot_body.to_string().contains("9f2c"));
    let rev4 = rot_body["result"]["registry_revision"].as_u64().unwrap();

    let (st_clr, clr_body) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{gw_id}"),
        &json!({
            "name": "本机网关",
            "protocol": "local_gateway",
            "gateway_preset": "ollama",
            "enabled": true,
            "base_url": "http://127.0.0.1:11434/v1",
            "key_requirement": "optional",
            "key_action": {"action": "clear"},
            "expected_registry_revision": rev4
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_clr, 200, "{clr_body}");
    assert_eq!(clr_body["result"]["data"]["has_key"], false);
    assert!(
        clr_body["result"]["data"].get("key_hint").is_none(),
        "清空密钥后 PUT 响应必须省略 key_hint: {clr_body}"
    );

    // 5) GET /api/ai/providers 与 GET /api/ai/readiness 核验
    let (st_get, snap_body) = service.dispatch_json(
        "GET",
        "/api/ai/providers",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_get, 200, "{snap_body}");
    let snap_raw = snap_body.to_string();
    for forbidden in [
        raw_or_key,
        rotated_or_key,
        raw_doubao_key,
        "66554433",
        raw_short_key,
    ] {
        assert!(
            !snap_raw.contains(forbidden),
            "GET /api/ai/providers 泄露敏感片段 {forbidden}: {snap_raw}"
        );
    }
    let providers = snap_body["result"]["providers"].as_array().unwrap();
    let or_view = providers.iter().find(|p| p["id"] == or_id).unwrap();
    assert_eq!(or_view["has_key"], true);
    assert_eq!(or_view["key_hint"], "sk-or-••••4a8d");
    let gw_view = providers.iter().find(|p| p["id"] == gw_id).unwrap();
    assert_eq!(gw_view["has_key"], false);
    assert!(
        gw_view.get("key_hint").is_none(),
        "GET /api/ai/providers 无密钥条目必须省略 key_hint: {gw_view}"
    );

    let (st_ready, ready_body) = service.dispatch_json(
        "GET",
        "/api/ai/readiness",
        &Value::Null,
        CallerContext::Loopback,
    );
    assert_eq!(st_ready, 200, "{ready_body}");
    assert!(!ready_body.to_string().contains("key_hint"));
    assert!(!ready_body.to_string().contains("4a8d"));

    // 6) ProcessTrace 零留痕核验（对照请求证明落盘非空）
    let (st_ctrl, _) = service.dispatch_json(
        "POST",
        "/api/text-origin",
        &json!({"origin": "lower_left"}),
        CallerContext::Desktop,
    );
    assert_eq!(st_ctrl, 200);
    if let Some(trace) = service.process_trace() {
        trace.flush();
    }
    let trace_files = walk_files(&dir.path().join("logs").join("process-trace"));
    assert!(!trace_files.is_empty());
    let mut saw_ctrl = false;
    for f in trace_files {
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        if text.contains("/api/text-origin") {
            saw_ctrl = true;
        }
        for forbidden in [
            "/api/ai/providers",
            raw_or_key,
            rotated_or_key,
            raw_doubao_key,
            raw_short_key,
            "sk-or-••••4a8d",
        ] {
            assert!(
                !text.contains(forbidden),
                "ProcessTrace {f:?} 不应包含 {forbidden}"
            );
        }
    }
    assert!(saw_ctrl);
}

#[test]
fn http_get_ai_providers_exposes_model_catalog_meta_and_enriched_model_views_without_mutating_sqlite()
 {
    let _guard = ModelCatalogResetGuard::lock_and_reset();
    let stub = StubHttpServer::start(|_| {
        let body = json!({
            "object": "list",
            "data": [
                {"id": "qwen-vl-max"},
                {"id": "kimi-k2.5"},
                {"id": "deepseek-v4"},
                {"id": "glm-5"},
                {"id": "minimax-m4"}
            ]
        })
        .to_string();
        (
            200,
            "application/json".into(),
            body.into_bytes(),
            std::time::Duration::ZERO,
        )
    });
    let (_dir, service) = build_test_service();

    // 1) 未初始化快照同样包含内置公开能力目录元信息 model_catalog_meta
    let (st_init, init_snap) = service.dispatch_json(
        "GET",
        "/api/ai/providers",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_init, 200, "{init_snap}");
    let meta = &init_snap["result"]["model_catalog_meta"];
    assert_eq!(meta["source"], "models.dev");
    assert_eq!(meta["is_synced"], false);
    assert!(meta["model_count"].as_u64().unwrap_or(0) >= 200);
    assert!(meta["generated_at"].as_str().is_some_and(|s| s.len() >= 10));

    // 2) 创建本机聚合网关并刷新无能力字段的 /v1/models 响应
    let (st_create, created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "本机兼容聚合网关",
            "protocol": "local_gateway",
            "gateway_preset": "one_api",
            "enabled": true,
            "base_url": format!("{}/v1", stub.base_url),
            "key_requirement": "required",
            "api_key": "local-test-token",
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_create, 200, "{created}");
    let pid = created["result"]["data"]["id"].as_str().unwrap().to_owned();

    let (st_ref, refreshed) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{pid}/models/refresh"),
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_ref, 200, "{refreshed}");
    let rev_after_refresh = refreshed["result"]["registry_revision"].as_u64().unwrap();

    // 3) GET /api/ai/providers 返回 model_catalog_meta 与叠加后的 models[].maker / provenance / 能力 / 发布日期
    let (st_get, snap) = service.dispatch_json(
        "GET",
        "/api/ai/providers",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_get, 200, "{snap}");
    assert_eq!(snap["result"]["model_catalog_meta"]["source"], "models.dev");
    let models = snap["result"]["providers"][0]["models"]
        .as_array()
        .expect("models array");
    assert_eq!(models.len(), 5);

    let find_model = |id: &str| -> &Value {
        models
            .iter()
            .find(|m| m["id"] == id)
            .unwrap_or_else(|| panic!("missing model {id}: {models:?}"))
    };

    let qwen_vl = find_model("qwen-vl-max");
    assert_eq!(qwen_vl["maker"], "Qwen");
    assert!(matches!(
        qwen_vl["provenance"].as_str(),
        Some("public_catalog" | "heuristic_rule")
    ));
    assert!(
        qwen_vl["detected_capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("vision"))
    );

    let kimi = find_model("kimi-k2.5");
    assert_eq!(kimi["maker"], "Kimi");
    assert_eq!(kimi["provenance"], "public_catalog");
    assert!(
        kimi["detected_capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("vision"))
    );
    assert!(kimi["family"].as_str().is_some());
    assert!(kimi["release_date"].as_str().is_some());

    let dsv4 = find_model("deepseek-v4");
    assert_eq!(dsv4["maker"], "DeepSeek");
    assert!(matches!(
        dsv4["provenance"].as_str(),
        Some("public_catalog" | "heuristic_rule")
    ));
    assert!(
        dsv4["detected_capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("chat"))
    );

    let glm5 = find_model("glm-5");
    assert_eq!(glm5["maker"], "智谱");
    assert_eq!(glm5["provenance"], "public_catalog");
    assert!(glm5["family"].as_str().is_some());

    let mm4 = find_model("minimax-m4");
    assert_eq!(mm4["maker"], "MiniMax");
    assert_eq!(mm4["provenance"], "public_catalog");
    assert!(
        mm4["detected_capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("vision"))
    );

    // 4) 用户手工覆写能力优先，且 SQLite models_json 绝不写入 public_catalog 或展示附加字段
    let (st_ov, ov_body) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{pid}/models/kimi-k2.5"),
        &json!({
            "capability_overrides": ["chat"],
            "expected_registry_revision": rev_after_refresh
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_ov, 200, "{ov_body}");

    let (st_get2, snap2) = service.dispatch_json(
        "GET",
        "/api/ai/providers",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_get2, 200, "{snap2}");
    let kimi_after = snap2["result"]["providers"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "kimi-k2.5")
        .unwrap();
    assert_eq!(kimi_after["provenance"], "user_override");
    assert_eq!(kimi_after["capability_overrides"], json!(["chat"]));
    assert_eq!(kimi_after["maker"], "Kimi");

    let raw_models_json: String = {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        db.test_query_strings(&format!(
            "SELECT models_json FROM ai_providers WHERE id = '{pid}'"
        ))
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
    };
    for forbidden in [
        "public_catalog",
        "\"maker\"",
        "\"family\"",
        "\"release_date\"",
        "\"context_window\"",
    ] {
        assert!(
            !raw_models_json.contains(forbidden),
            "SQLite models_json 不得落盘视图附加字段 {forbidden}: {raw_models_json}"
        );
    }
    let _: Vec<moss_ai_protocol::capability::ProviderModelEntry> =
        serde_json::from_str(&raw_models_json)
            .expect("SQLite models_json 必须始终保持原始 ProviderModelEntry 格式");
}

/// 保护全局 `active_public_model_catalog()` 槽位的测试串行锁 + RAII 清理守卫，避免并行单测互相干扰。
static MODEL_CATALOG_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct ModelCatalogResetGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl ModelCatalogResetGuard {
    fn lock_and_reset() -> Self {
        let lock = MODEL_CATALOG_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        laser_runtime::provider_registry::set_synced_public_model_catalog(None);
        Self { _lock: lock }
    }
}

impl Drop for ModelCatalogResetGuard {
    fn drop(&mut self) {
        laser_runtime::provider_registry::set_synced_public_model_catalog(None);
    }
}

fn build_models_dev_payload(count: usize, special_model_id: Option<&str>) -> String {
    let mut models = serde_json::Map::new();
    for i in 0..count {
        models.insert(
            format!("sync-catalog-model-{i:03}"),
            json!({
                "name": format!("Sync Catalog Model {i:03}"),
                "family": "sync-catalog",
                "release_date": "2026-12-20",
                "tool_call": true,
                "reasoning": false,
                "limit": { "context": 131_072 },
                "modalities": { "input": ["text"], "output": ["text"] }
            }),
        );
    }
    if let Some(special) = special_model_id {
        models.insert(
            special.to_owned(),
            json!({
                "name": "Future Sync Vision 99",
                "family": "future-sync",
                "release_date": "2026-12-22",
                "tool_call": true,
                "reasoning": true,
                "limit": { "context": 524_288 },
                "modalities": { "input": ["text", "image"], "output": ["text"] }
            }),
        );
    }
    json!({
        "openai": {
            "models": models
        }
    })
    .to_string()
}

#[derive(Clone, Debug)]
struct CapturedCatalogReq {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

impl CapturedCatalogReq {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

struct RawCatalogServer {
    base_url: String,
    requests: Arc<std::sync::Mutex<Vec<CapturedCatalogReq>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for RawCatalogServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl RawCatalogServer {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(&CapturedCatalogReq, &mut std::net::TcpStream) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind raw catalog stub");
        listener.set_nonblocking(true).expect("nonblocking");
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let reqs_clone = Arc::clone(&requests);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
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
                            let _ =
                                stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                            let _ =
                                stream.set_write_timeout(Some(std::time::Duration::from_secs(5)));
                            let mut buf = Vec::new();
                            let mut chunk = [0u8; 4096];
                            let head_end = loop {
                                let Ok(n) = stream.read(&mut chunk) else {
                                    return;
                                };
                                if n == 0 {
                                    return;
                                }
                                buf.extend_from_slice(&chunk[..n]);
                                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                    break pos;
                                }
                            };
                            let head = String::from_utf8_lossy(&buf[..head_end]);
                            let mut lines = head.lines();
                            let Some(first) = lines.next() else {
                                return;
                            };
                            let mut parts = first.split_whitespace();
                            let method = parts.next().unwrap_or("").to_owned();
                            let path = parts.next().unwrap_or("").to_owned();
                            let mut headers = Vec::new();
                            for line in lines {
                                if let Some((k, v)) = line.split_once(':') {
                                    headers.push((k.trim().to_owned(), v.trim().to_owned()));
                                }
                            }
                            let req = CapturedCatalogReq {
                                method,
                                path,
                                headers,
                            };
                            reqs.lock().unwrap().push(req.clone());
                            h(&req, &mut stream);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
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

    fn captured(&self) -> Vec<CapturedCatalogReq> {
        self.requests.lock().unwrap().clone()
    }
}

#[test]
fn model_catalog_routes_enforce_desktop_only_and_persist_settings() {
    let _guard = ModelCatalogResetGuard::lock_and_reset();
    let (dir, service) = build_test_service();
    {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        db.voice_device_seen("dev-cat", "client-cat", "", "", "", 0.0)
            .unwrap();
        db.set_voice_device_status("dev-cat", laser_runtime::VOICE_DEVICE_ALLOWED, 0.0)
            .unwrap();
    }
    service
        .register_voice_session("dev-cat", "client-cat", "sess-cat")
        .unwrap();

    // 预置一项无关设置，验证保存 model_catalog_auto_sync 时完整保留其他字段
    let settings_file = laser_runtime::settings_store::settings_path(dir.path());
    laser_runtime::settings_store::update(&settings_file, |m| {
        m.insert("unrelated_keep_key".into(), json!("stay-intact"));
        Ok(())
    })
    .unwrap();

    // 1) 非 Desktop 调用方访问全部 3 条 model-catalog 路由均被 403 拦截
    let non_desktop = [
        (
            CallerContext::Lan {
                pairing_id: "lan-cat".into(),
            },
            "lan_read_only",
        ),
        (CallerContext::Loopback, "desktop_session_required"),
        (
            CallerContext::Voice {
                device_id: "dev-cat".into(),
                session_id: "sess-cat".into(),
            },
            "desktop_session_required",
        ),
        (CallerContext::McpBridge, "desktop_session_required"),
        (
            CallerContext::Gateway {
                session_id: "gw-cat".into(),
            },
            "desktop_session_required",
        ),
    ];
    for (ctx, expected_code) in &non_desktop {
        let (st_get, body_get) = service.dispatch_json(
            "GET",
            "/api/ai/providers/model-catalog",
            &Value::Null,
            ctx.clone(),
        );
        assert_eq!(st_get, 403, "GET model-catalog {ctx:?}: {body_get}");
        assert_eq!(body_get["detail"]["error_code"], *expected_code);

        let (st_put, body_put) = service.dispatch_json(
            "PUT",
            "/api/ai/providers/model-catalog/settings",
            &json!({"auto_sync_enabled": false}),
            ctx.clone(),
        );
        assert_eq!(st_put, 403, "PUT settings {ctx:?}: {body_put}");
        assert_eq!(body_put["detail"]["error_code"], *expected_code);

        let (st_sync, body_sync) = service.dispatch_json(
            "POST",
            "/api/ai/providers/model-catalog/sync",
            &json!({}),
            ctx.clone(),
        );
        assert_eq!(st_sync, 403, "POST sync {ctx:?}: {body_sync}");
        assert_eq!(body_sync["detail"]["error_code"], *expected_code);
    }

    // 2) Desktop GET 零外网返回内置快照默认状态
    let (st_get, get_body) = service.dispatch_json(
        "GET",
        "/api/ai/providers/model-catalog",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_get, 200, "{get_body}");
    assert_eq!(get_body["result"]["auto_sync_enabled"], true);
    assert_eq!(get_body["result"]["source"], "models.dev");
    assert_eq!(get_body["result"]["is_synced"], false);
    assert_eq!(get_body["result"]["has_etag"], false);
    assert!(get_body["result"]["model_count"].as_u64().unwrap_or(0) >= 200);

    // 3) PUT settings 拒绝未知字段（deny_unknown_fields），合法切换 false -> true 持久落盘且不破坏其他键
    let (st_bad, bad_body) = service.dispatch_json(
        "PUT",
        "/api/ai/providers/model-catalog/settings",
        &json!({"auto_sync_enabled": false, "extra": 1}),
        CallerContext::Desktop,
    );
    assert_eq!(st_bad, 400, "{bad_body}");

    let (st_off, off_body) = service.dispatch_json(
        "PUT",
        "/api/ai/providers/model-catalog/settings",
        &json!({"auto_sync_enabled": false}),
        CallerContext::Desktop,
    );
    assert_eq!(st_off, 200, "{off_body}");
    assert_eq!(off_body["result"]["auto_sync_enabled"], false);

    let (st_read_off, read_off) = service.dispatch_json(
        "GET",
        "/api/ai/providers/model-catalog",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_read_off, 200, "{read_off}");
    assert_eq!(read_off["result"]["auto_sync_enabled"], false);
    let saved_settings = laser_runtime::settings_store::read(&settings_file);
    assert_eq!(saved_settings["unrelated_keep_key"], json!("stay-intact"));
    assert_eq!(saved_settings["model_catalog_auto_sync"], json!(false));

    let (st_on, on_body) = service.dispatch_json(
        "PUT",
        "/api/ai/providers/model-catalog/settings",
        &json!({"auto_sync_enabled": true}),
        CallerContext::Desktop,
    );
    assert_eq!(st_on, 200, "{on_body}");
    assert_eq!(on_body["result"]["auto_sync_enabled"], true);

    // 4) POST /api/ai/providers/model-catalog/sync 严禁客户端覆盖同步 URL
    let (st_url_reject, url_reject) = service.dispatch_json(
        "POST",
        "/api/ai/providers/model-catalog/sync",
        &json!({"url": "http://127.0.0.1:9999/api.json"}),
        CallerContext::Desktop,
    );
    assert_eq!(st_url_reject, 400, "{url_reject}");

    // 5) 生产流式同步器（allow_loopback = false）强制拒绝 HTTP、回环、私网与云元数据地址（0 真实外发）
    let rt = service.ai_runtime().expect("ai runtime");
    for blocked in [
        "http://127.0.0.1:8080/api.json",
        "https://127.0.0.1/api.json",
        "https://localhost/api.json",
        "https://192.168.1.10/api.json",
        "https://169.254.169.254/latest/meta-data",
        "http://models.dev/api.json",
    ] {
        let res = rt.block_on(crate::ai_providers::sync_public_model_catalog_from_url(
            dir.path(),
            blocked,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            None,
        ));
        assert!(
            res.is_err(),
            "生产同步器必须拦截非法地址 {blocked}: {res:?}"
        );
    }

    // 6) 真实 HTTP 线协议鉴权核验（无会话 403 / 局域网 Bearer 403 / 有效桌面会话 200）
    let auth = Arc::new(crate::AuthManager::new());
    let challenge = auth.issue_code(crate::unix_seconds()).unwrap();
    let (lan_token, _) = auth
        .pair("192.0.2.88", &challenge.code, crate::unix_seconds())
        .unwrap();
    let dir_http = tempfile::tempdir().unwrap();
    let db_http = laser_runtime::RuntimeDb::open(dir_http.path().join("moss.sqlite")).unwrap();
    let svc_http = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(dir_http.path().to_path_buf())
    .with_runtime_db(Arc::new(std::sync::Mutex::new(db_http)))
    .with_auth(auth);
    let desktop_token = svc_http.enable_desktop_session().unwrap();

    let raw_no_sess =
        b"GET /api/ai/providers/model-catalog HTTP/1.1\r\nHost: 127.0.0.1:9666\r\n\r\n";
    let resp_no_sess =
        parse_json_response(&svc_http.handle_http_from(raw_no_sess, true, "127.0.0.1", None));
    assert_eq!(
        resp_no_sess["detail"]["error_code"],
        "desktop_session_required"
    );

    let raw_lan = format!(
        "PUT /api/ai/providers/model-catalog/settings HTTP/1.1\r\nHost: 192.0.2.10:9666\r\nAuthorization: Bearer {lan_token}\r\nContent-Type: application/json\r\nContent-Length: 27\r\n\r\n{{\"auto_sync_enabled\":false}}"
    );
    let resp_lan = parse_json_response(&svc_http.handle_http_from(
        raw_lan.as_bytes(),
        false,
        "192.0.2.88",
        None,
    ));
    assert_eq!(resp_lan["detail"]["error_code"], "lan_read_only");

    let raw_ok = format!(
        "GET /api/ai/providers/model-catalog HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nX-Moss-Desktop-Session: {desktop_token}\r\n\r\n"
    );
    let resp_ok =
        parse_json_response(&svc_http.handle_http_from(raw_ok.as_bytes(), true, "127.0.0.1", None));
    assert_eq!(resp_ok["success"], true, "{resp_ok}");
}

#[test]
fn model_catalog_sync_updates_overlay_sends_etag_handles_304_and_keeps_sqlite_unchanged() {
    let _guard = ModelCatalogResetGuard::lock_and_reset();

    // 模拟一个本机兼容网关，返回新模型 future-sync-vision-99（内置快照中不存在）
    let models_stub = StubHttpServer::start(|_| {
        let body = json!({
            "object": "list",
            "data": [
                {"id": "future-sync-vision-99"}
            ]
        })
        .to_string();
        (
            200,
            "application/json".into(),
            body.into_bytes(),
            std::time::Duration::ZERO,
        )
    });

    let catalog_payload = Arc::new(build_models_dev_payload(55, Some("future-sync-vision-99")));
    let catalog_payload_srv = Arc::clone(&catalog_payload);
    let catalog_stub = RawCatalogServer::start(move |req, stream| {
        if req.header("if-none-match") == Some("\"etag-catalog-v1\"") {
            let head = "HTTP/1.1 304 Not Modified\r\nETag: \"etag-catalog-v1\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.flush();
            return;
        }
        let bytes = catalog_payload_srv.as_bytes();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"etag-catalog-v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(bytes);
        let _ = stream.flush();
    });

    let (_dir, mut service) = build_test_service();
    service.model_catalog_sync_url_override = Some(format!("{}/api.json", catalog_stub.base_url));

    let secret_key = "local-catalog-guard-token-999";
    let (st_create, created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "name": "本机网关",
            "protocol": "local_gateway",
            "gateway_preset": "one_api",
            "enabled": true,
            "base_url": format!("{}/v1", models_stub.base_url),
            "key_requirement": "required",
            "api_key": secret_key,
            "expected_registry_revision": 0
        }),
        CallerContext::Desktop,
    );
    assert_eq!(st_create, 200, "{created}");
    let pid = created["result"]["data"]["id"].as_str().unwrap().to_owned();
    let (st_ref, refreshed) = service.dispatch_json(
        "POST",
        &format!("/api/ai/providers/{pid}/models/refresh"),
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_ref, 200, "{refreshed}");

    let raw_models_before: String = {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        db.test_query_strings(&format!(
            "SELECT models_json FROM ai_providers WHERE id = '{pid}'"
        ))
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
    };

    // 同步前：future-sync-vision-99 不在内置快照中，不应带 public_catalog 或 vision
    let (st_before, snap_before) = service.dispatch_json(
        "GET",
        "/api/ai/providers",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_before, 200, "{snap_before}");
    assert_eq!(
        snap_before["result"]["model_catalog_meta"]["is_synced"],
        false
    );
    let model_before = &snap_before["result"]["providers"][0]["models"][0];
    assert_ne!(model_before["provenance"], "public_catalog");

    // 1) 首次同步 200 OK：立即更新目录并在 GET /api/ai/providers 叠加出新模型能力，且不改 SQLite models_json
    let (st_sync1, sync1) = service.dispatch_json(
        "POST",
        "/api/ai/providers/model-catalog/sync",
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_sync1, 200, "{sync1}");
    assert_eq!(sync1["result"]["outcome"], "updated");
    assert_eq!(sync1["result"]["status"]["is_synced"], true);
    assert_eq!(sync1["result"]["status"]["has_etag"], true);
    assert_eq!(sync1["result"]["status"]["model_count"], 56);
    let checked1 = sync1["result"]["status"]["last_checked_at_ms"]
        .as_u64()
        .expect("last_checked_at_ms");
    let synced1 = sync1["result"]["status"]["last_synced_at_ms"]
        .as_u64()
        .expect("last_synced_at_ms");
    assert!(checked1 > 0 && synced1 > 0);

    let (st_after, snap_after) = service.dispatch_json(
        "GET",
        "/api/ai/providers",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_after, 200, "{snap_after}");
    assert_eq!(
        snap_after["result"]["model_catalog_meta"]["is_synced"],
        true
    );
    assert_eq!(
        snap_after["result"]["model_catalog_meta"]["model_count"],
        56
    );
    let model_after = &snap_after["result"]["providers"][0]["models"][0];
    assert_eq!(model_after["id"], "future-sync-vision-99");
    assert_eq!(model_after["provenance"], "public_catalog");
    assert_eq!(model_after["context_window"], 524_288);
    assert_eq!(model_after["release_date"], "2026-12-22");
    let caps = model_after["detected_capabilities"].as_array().unwrap();
    for expected in ["chat", "tool_use", "vision", "reasoning"] {
        assert!(
            caps.contains(&json!(expected)),
            "缺少能力 {expected}: {caps:?}"
        );
    }

    let raw_models_after: String = {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        db.test_query_strings(&format!(
            "SELECT models_json FROM ai_providers WHERE id = '{pid}'"
        ))
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
    };
    assert_eq!(
        raw_models_after, raw_models_before,
        "在线目录同步绝不得篡改 SQLite 中原始 models_json"
    );

    // 2) 校验外发请求头：仅带 Accept / User-Agent，0 Authorization / 0 API Key / 0 Cookie / 0 模型名
    let reqs1 = catalog_stub.captured();
    assert_eq!(reqs1.len(), 1);
    assert_eq!(reqs1[0].method, "GET");
    assert_eq!(reqs1[0].path, "/api.json");
    assert_eq!(reqs1[0].header("accept"), Some("application/json"));
    assert!(
        reqs1[0]
            .header("user-agent")
            .is_some_and(|ua| ua.starts_with("moss/")),
        "User-Agent 必须为 moss/<ver>: {:?}",
        reqs1[0].headers
    );
    for forbidden_hdr in ["authorization", "x-api-key", "x-goog-api-key", "cookie"] {
        assert!(
            reqs1[0].header(forbidden_hdr).is_none(),
            "公开目录同步不得携带 {forbidden_hdr}: {:?}",
            reqs1[0].headers
        );
    }
    let headers_dump = format!("{:?}", reqs1[0].headers);
    assert!(!headers_dump.contains(secret_key));
    assert!(!headers_dump.contains("future-sync-vision-99"));

    // 3) 二次同步：携带 If-None-Match 收到 304 Not Modified（0 响应体），仅推进 last_checked_at_ms，保留 last_synced_at_ms
    std::thread::sleep(std::time::Duration::from_millis(10));
    let (st_sync2, sync2) = service.dispatch_json(
        "POST",
        "/api/ai/providers/model-catalog/sync",
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_sync2, 200, "{sync2}");
    assert_eq!(sync2["result"]["outcome"], "not_modified");
    assert_eq!(sync2["result"]["status"]["is_synced"], true);
    let checked2 = sync2["result"]["status"]["last_checked_at_ms"]
        .as_u64()
        .expect("last_checked_at_ms after 304");
    let synced2 = sync2["result"]["status"]["last_synced_at_ms"]
        .as_u64()
        .expect("last_synced_at_ms after 304");
    assert!(
        checked2 > checked1,
        "304 必须推进 last_checked_at_ms: before={checked1}, after={checked2}"
    );
    assert_eq!(synced2, synced1, "304 不应改写 last_synced_at_ms");

    let reqs2 = catalog_stub.captured();
    assert_eq!(reqs2.len(), 2);
    assert_eq!(
        reqs2[1].header("if-none-match"),
        Some("\"etag-catalog-v1\""),
        "二次同步必须携带缓存的 If-None-Match"
    );
    assert!(reqs2[1].header("authorization").is_none());

    // 4) 若拉取结果日期不新于内置快照，返回 kept_builtin_newer 且保留内置快照
    let (_dir_old, mut svc_old) = build_test_service();
    svc_old.model_catalog_sync_url_override = Some(format!("{}/api.json", catalog_stub.base_url));
    svc_old.model_catalog_sync_date_override = Some("2020-01-01".into());
    let (st_old, old_body) = svc_old.dispatch_json(
        "POST",
        "/api/ai/providers/model-catalog/sync",
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_old, 200, "{old_body}");
    assert_eq!(old_body["result"]["outcome"], "kept_builtin_newer");
    assert_eq!(old_body["result"]["status"]["is_synced"], false);
}

#[test]
fn model_catalog_sync_rejects_oversize_stream_redirect_malformed_and_too_few_preserving_cache() {
    let _guard = ModelCatalogResetGuard::lock_and_reset();
    let (dir, mut service) = build_test_service();

    // 先做一次合法同步，建立已知完好的本地缓存
    let good_payload = Arc::new(build_models_dev_payload(55, Some("future-sync-keep-1")));
    let good_srv_body = Arc::clone(&good_payload);
    let good_server = RawCatalogServer::start(move |_req, stream| {
        let bytes = good_srv_body.as_bytes();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"good-etag\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(bytes);
        let _ = stream.flush();
    });

    service.model_catalog_sync_url_override = Some(format!("{}/api.json", good_server.base_url));
    let (st_ok, ok_body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/model-catalog/sync",
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_ok, 200, "{ok_body}");
    assert_eq!(ok_body["result"]["outcome"], "updated");

    let cache_path = laser_runtime::provider_registry::model_catalog_cache_path(dir.path());
    let baseline_cache_bytes = std::fs::read(&cache_path).expect("cache file must exist");

    // 1) 流式超过 16 MiB（无 Content-Length，按 256 KiB 分片连续发送至 28 MiB）必须边读边中止并断开连接
    let streamed_bytes = Arc::new(AtomicUsize::new(0));
    let stream_aborted_by_peer = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let streamed_bytes_srv = Arc::clone(&streamed_bytes);
    let stream_aborted_srv = Arc::clone(&stream_aborted_by_peer);
    let oversize_stream_srv = RawCatalogServer::start(move |_req, stream| {
        let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n";
        if stream.write_all(head.as_bytes()).is_err() {
            return;
        }
        let chunk = vec![b' '; 256 * 1024];
        for _ in 0..112 {
            // 112 * 256 KiB = 28 MiB
            if stream.write_all(&chunk).is_err() {
                stream_aborted_srv.store(true, Ordering::Release);
                break;
            }
            streamed_bytes_srv.fetch_add(chunk.len(), Ordering::AcqRel);
        }
        let _ = stream.flush();
    });
    service.model_catalog_sync_url_override =
        Some(format!("{}/api.json", oversize_stream_srv.base_url));
    let (st_over, over_body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/model-catalog/sync",
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_over, 502, "{over_body}");
    assert_eq!(
        over_body["detail"]["error_code"],
        "model_catalog_sync_failed"
    );
    assert!(
        over_body["result"]
            .as_str()
            .unwrap_or("")
            .contains("16 MiB"),
        "超限错误应明确提示 16 MiB 上限: {over_body}"
    );
    assert!(
        stream_aborted_by_peer.load(Ordering::Acquire)
            || streamed_bytes.load(Ordering::Acquire) < 28 * 1024 * 1024,
        "流式超 16 MiB 必须提前中止连接，不应把 28 MiB 全部读完: sent={}",
        streamed_bytes.load(Ordering::Acquire)
    );
    assert_eq!(std::fs::read(&cache_path).unwrap(), baseline_cache_bytes);

    // 2) Content-Length 声称 > 16 MiB 直接在读体前拒收
    let cl_over_srv = RawCatalogServer::start(|_req, stream| {
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            laser_runtime::provider_registry::MODEL_CATALOG_MAX_DOWNLOAD_BYTES + 1
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.flush();
    });
    service.model_catalog_sync_url_override = Some(format!("{}/api.json", cl_over_srv.base_url));
    let (st_cl, cl_body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/model-catalog/sync",
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_cl, 502, "{cl_body}");
    assert_eq!(cl_body["detail"]["error_code"], "model_catalog_sync_failed");
    assert_eq!(std::fs::read(&cache_path).unwrap(), baseline_cache_bytes);

    // 3) 302 重定向严禁跟随（重定向目标命中数必须为 0），且旧缓存不变
    let redirect_target_hits = Arc::new(AtomicUsize::new(0));
    let target_hits_srv = Arc::clone(&redirect_target_hits);
    let redirect_target = RawCatalogServer::start(move |_req, stream| {
        target_hits_srv.fetch_add(1, Ordering::AcqRel);
        let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
    });
    let redirect_location = format!("{}/secret.json", redirect_target.base_url);
    let redirect_srv = RawCatalogServer::start(move |_req, stream| {
        let head = format!(
            "HTTP/1.1 302 Found\r\nLocation: {redirect_location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.flush();
    });
    service.model_catalog_sync_url_override = Some(format!("{}/api.json", redirect_srv.base_url));
    let (st_redir, redir_body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/model-catalog/sync",
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_redir, 502, "{redir_body}");
    assert_eq!(
        redir_body["detail"]["error_code"],
        "model_catalog_sync_failed"
    );
    assert_eq!(
        redirect_target_hits.load(Ordering::Acquire),
        0,
        "禁止跟随 302 重定向"
    );
    assert_eq!(std::fs::read(&cache_path).unwrap(), baseline_cache_bytes);

    // 4) 畸形 JSON 拒收并保留旧缓存
    let bad_json_srv = RawCatalogServer::start(|_req, stream| {
        let body = b"{not valid json";
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
    });
    service.model_catalog_sync_url_override = Some(format!("{}/api.json", bad_json_srv.base_url));
    let (st_mal, mal_body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/model-catalog/sync",
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_mal, 502, "{mal_body}");
    assert_eq!(
        mal_body["detail"]["error_code"],
        "model_catalog_sync_failed"
    );
    assert_eq!(std::fs::read(&cache_path).unwrap(), baseline_cache_bytes);

    // 5) 少于 50 条有效模型拒收并保留旧缓存
    let tiny_payload = Arc::new(build_models_dev_payload(12, None));
    let tiny_srv_body = Arc::clone(&tiny_payload);
    let tiny_srv = RawCatalogServer::start(move |_req, stream| {
        let bytes = tiny_srv_body.as_bytes();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(bytes);
    });
    service.model_catalog_sync_url_override = Some(format!("{}/api.json", tiny_srv.base_url));
    let (st_tiny, tiny_body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/model-catalog/sync",
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_tiny, 502, "{tiny_body}");
    assert_eq!(
        tiny_body["detail"]["error_code"],
        "model_catalog_sync_failed"
    );
    assert_eq!(std::fs::read(&cache_path).unwrap(), baseline_cache_bytes);
    assert!(
        laser_runtime::provider_registry::active_public_model_catalog()
            .lookup("future-sync-keep-1", Some("openai"))
            .is_some(),
        "全部失败场景后内存活跃目录仍须保持原完好缓存"
    );
}

#[test]
fn model_catalog_sync_single_flight_busy_429_and_tcp_releases_http_conn_permit() {
    let _guard = ModelCatalogResetGuard::lock_and_reset();

    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let entered_tx = Arc::new(std::sync::Mutex::new(Some(entered_tx)));
    let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
    let payload = Arc::new(build_models_dev_payload(55, Some("future-sync-sf-1")));
    let payload_srv = Arc::clone(&payload);

    let slow_catalog = RawCatalogServer::start(move |_req, stream| {
        if let Some(tx) = entered_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        let _ = release_rx
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(5));
        let bytes = payload_srv.as_bytes();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"sf-etag\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(bytes);
        let _ = stream.flush();
    });

    let (_dir, mut service) = build_test_service();
    service.model_catalog_sync_url_override = Some(format!("{}/api.json", slow_catalog.base_url));
    let desktop_token = service.enable_desktop_session().unwrap();
    let service = Arc::new(service);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind http server");
    let port = listener.local_addr().unwrap().port();
    let srv_handle = Arc::clone(&service);
    std::thread::spawn(move || {
        let _ = ApiService::serve(listener, srv_handle);
    });

    let send_sync_req = |port: u16, token: String| -> (u16, Value) {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
        let req = format!(
            "POST /api/ai/providers/model-catalog/sync HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Moss-Desktop-Session: {token}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        stream.write_all(req.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut resp = Vec::new();
        let _ = stream.read_to_end(&mut resp);
        let head = String::from_utf8_lossy(&resp);
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        (code, parse_json_response(&resp))
    };

    let t1_token = desktop_token.clone();
    let t1 = std::thread::spawn(move || send_sync_req(port, t1_token));
    entered_rx
        .recv_timeout(std::time::Duration::from_secs(3))
        .expect("首笔同步应进入模拟上游");

    // 慢同步进行中，HTTP ConnPermit 必须已归还（active_http_conns == 0），不阻塞本机急停
    assert_eq!(
        service.active_http_conns_count(),
        0,
        "POST /api/ai/providers/model-catalog/sync 在慢 I/O 期间必须已归还 HTTP ConnPermit"
    );

    // 并发第二次请求必须命中单飞锁立即返回 429 model_catalog_sync_busy
    let (st2, body2) = send_sync_req(port, desktop_token);
    assert_eq!(st2, 429, "{body2}");
    assert_eq!(body2["detail"]["error_code"], "model_catalog_sync_busy");

    // 释放首笔同步，确认正常完结 200 updated
    let _ = release_tx.send(());
    let (st1, body1) = t1.join().expect("join t1");
    assert_eq!(st1, 200, "{body1}");
    assert_eq!(body1["result"]["outcome"], "updated");

    // 取消路径：客户端断连（disconnect_rx 置位）必须立即中断并返回 409 draw_ai_cancelled
    let (cancel_entered_tx, cancel_entered_rx) = std::sync::mpsc::channel::<()>();
    let cancel_entered_tx = Arc::new(std::sync::Mutex::new(Some(cancel_entered_tx)));
    let cancel_stub = RawCatalogServer::start(move |_req, stream| {
        if let Some(tx) = cancel_entered_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_secs(5) {
            if crate::server::is_tcp_peer_closed(stream) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });
    let (_cancel_dir, mut cancel_svc) = build_test_service();
    cancel_svc.model_catalog_sync_url_override = Some(format!("{}/api.json", cancel_stub.base_url));
    let prepared = cancel_svc
        .prepare_ai_model_catalog_sync(b"{}", &CallerContext::Desktop)
        .expect("prepare sync");
    let (disc_tx, disc_rx) = tokio::sync::watch::channel(false);
    std::thread::spawn(move || {
        let _ = cancel_entered_rx.recv_timeout(std::time::Duration::from_secs(3));
        let _ = disc_tx.send(true);
    });
    let started_cancel = std::time::Instant::now();
    let cancel_raw = cancel_svc.execute_ai_model_catalog_sync(prepared, Some(disc_rx));
    let cancel_body = parse_json_response(&cancel_raw);
    assert!(
        cancel_raw.starts_with(b"HTTP/1.1 409 "),
        "取消必须返回 409: {cancel_body}"
    );
    assert_eq!(cancel_body["detail"]["error_code"], "draw_ai_cancelled");
    assert!(
        started_cancel.elapsed() < std::time::Duration::from_secs(3),
        "取消必须在短时间内中断而不等 20s 超时: {:?}",
        started_cancel.elapsed()
    );
}

#[test]
fn model_catalog_routes_leave_zero_process_trace_and_auto_sync_works_offline_safely() {
    let _guard = ModelCatalogResetGuard::lock_and_reset();

    // 校验 UTC 时间戳格式化与禁用环境变量解析纯逻辑
    assert_eq!(
        crate::ai_providers::utc_iso_from_unix_secs(0),
        "1970-01-01T00:00:00Z"
    );
    assert_eq!(
        crate::ai_providers::utc_iso_from_unix_secs(951_827_696),
        "2000-02-29T12:34:56Z"
    );
    assert_eq!(
        crate::ai_providers::utc_iso_from_unix_secs(1_709_251_199),
        "2024-02-29T23:59:59Z"
    );
    assert!(crate::ai_providers::is_model_catalog_auto_sync_disabled_value("1"));
    assert!(crate::ai_providers::is_model_catalog_auto_sync_disabled_value("true"));
    assert!(crate::ai_providers::is_model_catalog_auto_sync_disabled_value(" TRUE "));
    assert!(!crate::ai_providers::is_model_catalog_auto_sync_disabled_value("0"));
    assert!(!crate::ai_providers::is_model_catalog_auto_sync_disabled_value("false"));
    assert!(!crate::ai_providers::is_model_catalog_auto_sync_disabled_value(""));

    let payload = Arc::new(build_models_dev_payload(55, Some("future-sync-trace-1")));
    let payload_srv = Arc::clone(&payload);
    let stub = RawCatalogServer::start(move |_req, stream| {
        let bytes = payload_srv.as_bytes();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"trace-etag\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(bytes);
        let _ = stream.flush();
    });

    let (dir, mut service) = build_test_service();
    service.model_catalog_sync_url_override = Some(format!("{}/api.json", stub.base_url));
    let settings_file = laser_runtime::settings_store::settings_path(dir.path());
    laser_runtime::settings_store::update(&settings_file, |m| {
        m.insert("process_trace_enabled".into(), json!(true));
        Ok(())
    })
    .unwrap();
    if let Some(trace) = service.process_trace() {
        trace.invalidate();
    }

    let (st_g, _) = service.dispatch_json(
        "GET",
        "/api/ai/providers/model-catalog",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_g, 200);
    let (st_p, _) = service.dispatch_json(
        "PUT",
        "/api/ai/providers/model-catalog/settings",
        &json!({"auto_sync_enabled": false}),
        CallerContext::Desktop,
    );
    assert_eq!(st_p, 200);
    let (st_s, _) = service.dispatch_json(
        "POST",
        "/api/ai/providers/model-catalog/sync",
        &json!({}),
        CallerContext::Desktop,
    );
    assert_eq!(st_s, 200);

    // 对照请求确保 ProcessTrace 确实开启并写盘，防止空目录假绿
    let (st_ctrl, _) = service.dispatch_json(
        "POST",
        "/api/text-origin",
        &json!({"origin": "lower_left"}),
        CallerContext::Desktop,
    );
    assert_eq!(st_ctrl, 200);
    if let Some(trace) = service.process_trace() {
        trace.flush();
    }

    let trace_dir = dir.path().join("logs").join("process-trace");
    let files = walk_files(&trace_dir);
    assert!(!files.is_empty(), "ProcessTrace 对照记录必须真实落盘");
    let mut saw_ctrl = false;
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        if text.contains("/api/text-origin") {
            saw_ctrl = true;
        }
        assert!(
            !text.contains("/api/ai/providers/model-catalog"),
            "ProcessTrace 绝不得记录 model-catalog 路由: {f:?}"
        );
    }
    assert!(saw_ctrl, "必须看到对照请求 /api/text-origin");

    // 后台自动同步：开启开关且无缓存时经短延迟在回环模拟服务端静默拉取一次，销毁服务即退出
    let (_auto_dir, mut auto_svc) = build_test_service();
    let auto_payload = Arc::new(build_models_dev_payload(55, Some("future-sync-auto-1")));
    let auto_srv_body = Arc::clone(&auto_payload);
    let auto_stub = RawCatalogServer::start(move |_req, stream| {
        let bytes = auto_srv_body.as_bytes();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"auto-etag\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(bytes);
        let _ = stream.flush();
    });
    auto_svc.model_catalog_sync_url_override = Some(format!("{}/api.json", auto_stub.base_url));
    auto_svc.model_catalog_auto_sync_delay_override = Some(std::time::Duration::from_millis(20));
    let auto_svc = Arc::new(auto_svc);
    ApiService::spawn_model_catalog_auto_sync(&auto_svc);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        if !auto_stub.captured().is_empty()
            && laser_runtime::provider_registry::active_public_model_catalog()
                .lookup("future-sync-auto-1", Some("openai"))
                .is_some()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(auto_stub.captured().len(), 1, "后台自动同步应静默拉取 1 次");
    assert!(
        laser_runtime::provider_registry::active_public_model_catalog()
            .lookup("future-sync-auto-1", Some("openai"))
            .is_some()
    );
    drop(auto_svc);

    // 关闭开关后后台自动同步必须 0 请求；随后通过 PUT settings 开启开关必须立即唤醒（不等 30 分钟或 24 小时）
    assert_eq!(
        crate::ai_providers::MODEL_CATALOG_AUTO_SYNC_POLL_INTERVAL,
        std::time::Duration::from_secs(30 * 60)
    );
    let (off_dir, mut off_svc) = build_test_service();
    laser_runtime::provider_registry::write_model_catalog_auto_sync(off_dir.path(), false).unwrap();
    let wake_payload = Arc::new(build_models_dev_payload(55, Some("future-sync-wake-1")));
    let wake_srv_body = Arc::clone(&wake_payload);
    let off_stub = RawCatalogServer::start(move |_req, stream| {
        let bytes = wake_srv_body.as_bytes();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"wake-etag\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(bytes);
        let _ = stream.flush();
    });
    off_svc.model_catalog_sync_url_override = Some(format!("{}/api.json", off_stub.base_url));
    off_svc.model_catalog_auto_sync_delay_override = Some(std::time::Duration::from_millis(20));
    let off_svc = Arc::new(off_svc);
    // 使用生产级 30 分钟等待上限，确保后续唤醒确实来自 Condvar 而非短超时轮询
    ApiService::spawn_model_catalog_auto_sync(&off_svc);
    std::thread::sleep(std::time::Duration::from_millis(120));
    assert_eq!(
        off_stub.captured().len(),
        0,
        "关闭自动同步开关后绝不得发起任何后台网络请求"
    );

    let (st_enable, enable_body) = off_svc.dispatch_json(
        "PUT",
        "/api/ai/providers/model-catalog/settings",
        &json!({"auto_sync_enabled": true}),
        CallerContext::Desktop,
    );
    assert_eq!(st_enable, 200, "{enable_body}");
    let wake_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < wake_deadline {
        if !off_stub.captured().is_empty()
            && laser_runtime::provider_registry::active_public_model_catalog()
                .lookup("future-sync-wake-1", Some("openai"))
                .is_some()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(
        off_stub.captured().len(),
        1,
        "PUT settings 开启自动同步后应立即唤醒后台线程检查一次"
    );
    assert!(
        laser_runtime::provider_registry::active_public_model_catalog()
            .lookup("future-sync-wake-1", Some("openai"))
            .is_some()
    );
    drop(off_svc);

    // 失败后按短周期（生产 30 分钟、测试注入 60ms）自动重试，成功后在 24h 窗口内不再重复发网
    let (_retry_dir, mut retry_svc) = build_test_service();
    let retry_attempt = Arc::new(AtomicUsize::new(0));
    let retry_attempt_srv = Arc::clone(&retry_attempt);
    let retry_payload = Arc::new(build_models_dev_payload(55, Some("future-sync-retry-1")));
    let retry_srv_body = Arc::clone(&retry_payload);
    let retry_stub = RawCatalogServer::start(move |_req, stream| {
        let n = retry_attempt_srv.fetch_add(1, Ordering::AcqRel);
        if n == 0 {
            let _ = stream.write_all(
                b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            let _ = stream.flush();
            return;
        }
        let bytes = retry_srv_body.as_bytes();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"retry-etag\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(bytes);
        let _ = stream.flush();
    });
    retry_svc.model_catalog_sync_url_override = Some(format!("{}/api.json", retry_stub.base_url));
    let retry_svc = Arc::new(retry_svc);
    ApiService::spawn_model_catalog_auto_sync_with_intervals(
        &retry_svc,
        std::time::Duration::from_millis(15),
        std::time::Duration::from_millis(60),
    );
    let retry_deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < retry_deadline {
        if retry_stub.captured().len() >= 2
            && laser_runtime::provider_registry::active_public_model_catalog()
                .lookup("future-sync-retry-1", Some("openai"))
                .is_some()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(
        retry_stub.captured().len(),
        2,
        "首次同步失败后应在下一个短周期自动重试并成功"
    );
    assert!(
        laser_runtime::provider_registry::active_public_model_catalog()
            .lookup("future-sync-retry-1", Some("openai"))
            .is_some()
    );
    // 再经历多个 poll 周期（> 3 * 60ms），已同步未满 24h 时必须 0 额外发网
    std::thread::sleep(std::time::Duration::from_millis(220));
    assert_eq!(
        retry_stub.captured().len(),
        2,
        "同步成功后在 24h 窗口内醒来应由 should_run 跳过，零额外发网"
    );
}

/// Deepgram / Fish Audio / ElevenLabs / AssemblyAI：只填密钥即可建账号；刷新读内置预设、账号检查给出指引，两者都不发网；各限本槽位，Fish 未知模型拦在绑定前。
#[test]
fn native_voice_vendors_setup_is_offline_and_slot_scoped() {
    let (_dir, service) = build_test_service();
    let call = |method: &str, path: &str, body: serde_json::Value| {
        service.dispatch_json(method, path, &body, CallerContext::Desktop)
    };
    let mut rev = 0;
    for (protocol, base_url, slot, other_slot, model, count) in [
        (
            "deepgram",
            "wss://api.deepgram.com/v1/listen",
            "voice_asr",
            "voice_llm",
            "nova-2",
            8,
        ),
        (
            "fish_audio",
            "https://api.fish.audio",
            "voice_tts",
            "voice_asr",
            "s3-pro-free",
            4,
        ),
        (
            "elevenlabs",
            "https://api.elevenlabs.io",
            "voice_tts",
            "voice_asr",
            "eleven_multilingual_v2",
            2,
        ),
        (
            "assemblyai",
            "wss://streaming.assemblyai.com/v3/ws",
            "voice_asr",
            "voice_tts",
            "assemblyai-stt-3-7-realtime-agent",
            3,
        ),
    ] {
        let (status, created) = call(
            "POST",
            "/api/ai/providers",
            json!({
                "name": protocol, "protocol": protocol, "enabled": true, "base_url": base_url,
                "key_requirement": "required", "api_key": "secret-abcdef-123456",
                "expected_registry_revision": rev
            }),
        );
        assert_eq!(status, 200, "{created}");
        let id = created["result"]["data"]["id"].as_str().unwrap().to_owned();
        let scope = created["result"]["data"]["binding_scope"].clone();
        assert_eq!(
            created["result"]["data"]["vendor_id"], protocol,
            "{created}"
        );

        let (status, refreshed) = call(
            "POST",
            &format!("/api/ai/providers/{id}/models/refresh"),
            json!({}),
        );
        assert_eq!(status, 200, "{refreshed}");
        let models = refreshed["result"]["provider"]["models"]
            .as_array()
            .unwrap();
        assert_eq!(models.len(), count, "{refreshed}");

        let (_, tested) = call("POST", "/api/ai/providers/test", json!({"provider_id": id}));
        assert_eq!(
            tested["detail"]["error_code"], "provider_test_unsupported_protocol",
            "{tested}"
        );
        assert!(!tested.to_string().contains("secret-abcdef"), "{tested}");

        rev = refreshed["result"]["registry_revision"].as_u64().unwrap();
        let bind = |slot: &str, model: &str| {
            call(
                "PUT",
                &format!("/api/ai/slots/{slot}"),
                json!({
                    "binding": {"mode": "registry_ref", "provider_id": id, "model_id": model, "expected_binding_scope": scope},
                    "expected_registry_revision": rev
                }),
            )
        };
        assert_eq!(bind(other_slot, model).0, 400);
        if protocol == "fish_audio" {
            let (status, body) = bind(slot, "s3-pro-fre");
            assert_eq!(status, 400);
            assert!(body.to_string().contains("扣费"), "{body}");
        }
        let (status, bound) = bind(slot, model);
        assert_eq!(status, 200, "{bound}");
        rev = bound["result"]["registry_revision"].as_u64().unwrap();
        if protocol == "deepgram" {
            // 同一条账本、同一个凭据范围：识别绑好后直接再绑朗读，不用重填密钥
            let (status, bound) = call(
                "PUT",
                "/api/ai/slots/voice_tts",
                json!({
                    "binding": {"mode": "registry_ref", "provider_id": id, "model_id": "aura-2-thalia-en", "expected_binding_scope": scope},
                    "expected_registry_revision": rev
                }),
            );
            assert_eq!(status, 200, "{bound}");
            rev = bound["result"]["registry_revision"].as_u64().unwrap();
        }
    }
}
