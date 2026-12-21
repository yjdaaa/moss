use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use laser_api::ApiService;
use laser_contracts::CallerContext;
use serde_json::{Value, json};

fn build_loopback_service(runtime_path: Option<PathBuf>) -> ApiService {
    let service = ApiService::new(
        laser_runtime::LaserSettings {
            default_connection_mode: "network".into(),
            engraving_mode: "raster".into(),
            web_host: "127.0.0.1".into(),
            web_port: 9666,
            material_params_file: None,
        },
        laser_contracts::builtin_material_library(),
    );
    match runtime_path {
        Some(path) => service.with_runtime_path(path),
        None => service,
    }
}

fn parse_http_response(raw: &[u8]) -> (u16, Value) {
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP response header separator");
    let head = String::from_utf8_lossy(&raw[..sep]);
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .expect("HTTP status code");
    let body: Value = serde_json::from_slice(&raw[sep + 4..]).expect("JSON response body");
    (status, body)
}

fn walk_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(walk_files(&path));
        } else {
            files.push(path);
        }
    }
    files
}

#[test]
fn catalog_route_returns_full_snapshot_for_desktop_loopback() {
    let service = build_loopback_service(None);
    let desktop_token = service
        .enable_desktop_session()
        .expect("enable desktop session");

    let req = format!(
        "GET /api/ai-providers/catalog HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nX-Moss-Desktop-Session: {desktop_token}\r\n\r\n"
    );
    let (status, body) = parse_http_response(&service.handle_http(req.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["success"], true, "{body}");

    let result = &body["result"];
    assert_eq!(result["version"], 1, "{result}");

    let expected =
        serde_json::to_value(moss_ai_protocol::catalog::catalog_snapshot()).expect("serialize");
    assert_eq!(result, &expected);

    let slot_ids: BTreeSet<&str> = result["slots"]
        .as_array()
        .expect("slots array")
        .iter()
        .filter_map(|slot| slot["id"].as_str())
        .collect();
    let expected_slots: BTreeSet<&str> = [
        "draw_image",
        "draw_text",
        "laser_feedback",
        "voice_llm",
        "voice_vision",
        "voice_tts",
        "voice_asr",
        "voice_jev",
    ]
    .into_iter()
    .collect();
    assert_eq!(slot_ids, expected_slots, "must expose all 8 slots");

    let vendor_ids: BTreeSet<&str> = result["vendors"]
        .as_array()
        .expect("vendors array")
        .iter()
        .filter_map(|vendor| vendor["id"].as_str())
        .collect();
    for core_vendor in ["openrouter", "typesafe", "dashscope", "gemini", "magpie"] {
        assert!(
            vendor_ids.contains(core_vendor),
            "missing core vendor {core_vendor} in {vendor_ids:?}"
        );
    }

    assert!(
        !result["wires"].as_array().expect("wires array").is_empty(),
        "wires must not be empty"
    );
}

#[test]
fn catalog_route_rejects_non_desktop_and_non_get_methods() {
    let service = build_loopback_service(None);

    // 桌面会话尚未启用时，普通回环 HTTP 请求同样须 403 desktop_session_required
    let raw_get = b"GET /api/ai-providers/catalog HTTP/1.1\r\nHost: 127.0.0.1:9666\r\n\r\n";
    let (st_pre, body_pre) = parse_http_response(&service.handle_http(raw_get));
    assert_eq!(st_pre, 403, "{body_pre}");
    assert_eq!(body_pre["detail"]["error_code"], "desktop_session_required");

    let desktop_token = service
        .enable_desktop_session()
        .expect("enable desktop session");

    // 启用桌面会话后：缺少会话头 403 desktop_session_required，伪造会话头 403 desktop_session_invalid
    let (st_missing, body_missing) = parse_http_response(&service.handle_http(raw_get));
    assert_eq!(st_missing, 403, "{body_missing}");
    assert_eq!(
        body_missing["detail"]["error_code"],
        "desktop_session_required"
    );

    let raw_forged = b"GET /api/ai-providers/catalog HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nX-Moss-Desktop-Session: forged-session\r\n\r\n";
    let (st_forged, body_forged) = parse_http_response(&service.handle_http(raw_forged));
    assert_eq!(st_forged, 403, "{body_forged}");
    assert_eq!(
        body_forged["detail"]["error_code"],
        "desktop_session_invalid"
    );

    // 非桌面调用方矩阵（LAN / Loopback / MCP / Gateway）一律 403
    let non_desktop = [
        (
            CallerContext::Lan {
                pairing_id: "pair-1".into(),
            },
            "lan_read_only",
        ),
        (CallerContext::Loopback, "desktop_session_required"),
        (CallerContext::McpBridge, "desktop_session_required"),
        (
            CallerContext::Gateway {
                session_id: "gw-1".into(),
            },
            "desktop_session_required",
        ),
    ];
    for (ctx, expected_code) in non_desktop {
        let (st, body) =
            service.dispatch_json("GET", "/api/ai-providers/catalog", &Value::Null, ctx);
        assert_eq!(st, 403, "{body}");
        assert_eq!(body["detail"]["error_code"], expected_code);
    }

    // 桌面合法会话发起 POST / PUT / DELETE 一律 405
    let raw_post = format!(
        "POST /api/ai-providers/catalog HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Length: 2\r\n\r\n{{}}"
    );
    let (st_post, body_post) = parse_http_response(&service.handle_http(raw_post.as_bytes()));
    assert_eq!(st_post, 405, "{body_post}");
    assert_eq!(body_post["success"], false);

    for method in ["PUT", "DELETE"] {
        let (st, body) = service.dispatch_json(
            method,
            "/api/ai-providers/catalog",
            &json!({}),
            CallerContext::Desktop,
        );
        assert_eq!(st, 405, "{method}: {body}");
        assert_eq!(body["success"], false);
    }
}

#[test]
fn catalog_route_is_excluded_from_process_trace() {
    let dir = tempfile::tempdir().expect("tempdir");
    let settings_file = laser_runtime::settings_store::settings_path(dir.path());
    laser_runtime::settings_store::update(&settings_file, |m| {
        m.insert("process_trace_enabled".into(), json!(true));
        Ok(())
    })
    .expect("enable process trace");

    let service = build_loopback_service(Some(dir.path().to_path_buf()));
    if let Some(trace) = service.process_trace() {
        trace.invalidate();
    }

    let sentinel = "catalog-trace-sentinel-do-not-record";
    let (st_get, _) = service.dispatch_json(
        "GET",
        "/api/ai-providers/catalog",
        &Value::Null,
        CallerContext::Desktop,
    );
    assert_eq!(st_get, 200);

    // 即使携带请求体走 POST（405）或非桌面 POST（403），也必须在鉴权前整条排除 ProcessTrace
    let (st_post_desktop, _) = service.dispatch_json(
        "POST",
        "/api/ai-providers/catalog",
        &json!({"probe": sentinel}),
        CallerContext::Desktop,
    );
    assert_eq!(st_post_desktop, 405);

    let (st_post_loopback, _) = service.dispatch_json(
        "POST",
        "/api/ai-providers/catalog",
        &json!({"probe": sentinel}),
        CallerContext::Loopback,
    );
    assert_eq!(st_post_loopback, 403);

    // 对照请求：确保 ProcessTrace 真实落盘，杜绝空转假绿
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
    assert!(trace_dir.exists(), "ProcessTrace directory must exist");
    let trace_files = walk_files(&trace_dir);
    assert!(!trace_files.is_empty(), "must have timeline files");

    let mut saw_control = false;
    for path in trace_files {
        let content = std::fs::read_to_string(&path).unwrap_or_default();
        if content.contains("/api/text-origin") {
            saw_control = true;
        }
        assert!(
            !content.contains("/api/ai-providers/catalog"),
            "ProcessTrace file {path:?} must not record /api/ai-providers/catalog"
        );
        assert!(
            !content.contains(sentinel),
            "ProcessTrace file {path:?} must not record catalog request body"
        );
    }
    assert!(
        saw_control,
        "control request /api/text-origin must be recorded to prove ProcessTrace is active"
    );
}
