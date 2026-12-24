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
    for core_vendor in [
        "openrouter",
        "typesafe",
        "dashscope",
        "gemini",
        "magpie",
        "deepseek",
        "moonshot",
        "zhipu",
        "minimax",
        "volcengine",
        "xai",
        "groq",
        "siliconflow",
    ] {
        assert!(
            vendor_ids.contains(core_vendor),
            "missing core vendor {core_vendor} in {vendor_ids:?}"
        );
    }

    let find_vendor_json = |id: &str| -> &Value {
        result["vendors"]
            .as_array()
            .expect("vendors array")
            .iter()
            .find(|v| v["id"] == id)
            .unwrap_or_else(|| panic!("missing vendor {id}"))
    };

    type ExpectedRegionSpec<'a> = (&'a str, &'a str, &'a [&'a str]);
    let expected_openai_compat_presets: &[(&str, &[ExpectedRegionSpec<'_>], &[&str])] = &[
        (
            "deepseek",
            &[("default", "https://api.deepseek.com/v1", &["openai_chat"])],
            &[],
        ),
        (
            "moonshot",
            &[
                ("global", "https://api.moonshot.ai/v1", &["openai_chat"]),
                ("cn", "https://api.moonshot.cn/v1", &["openai_chat"]),
            ],
            &[],
        ),
        (
            "zhipu",
            &[
                (
                    "api",
                    "https://open.bigmodel.cn/api/paas/v4",
                    &["openai_chat"],
                ),
                (
                    "coding",
                    "https://open.bigmodel.cn/api/coding/paas/v4",
                    &["openai_chat"],
                ),
            ],
            &[],
        ),
        (
            "minimax",
            &[
                ("global", "https://api.minimax.io/v1", &["openai_chat"]),
                ("cn", "https://api.minimaxi.com/v1", &["openai_chat"]),
            ],
            &[],
        ),
        (
            "volcengine",
            &[
                (
                    "api",
                    "https://ark.cn-beijing.volces.com/api/v3",
                    &["openai_chat"],
                ),
                (
                    "coding",
                    "https://ark.cn-beijing.volces.com/api/coding/v3",
                    &["openai_chat"],
                ),
                (
                    "agent",
                    "https://ark.cn-beijing.volces.com/api/plan/v3",
                    &["openai_chat"],
                ),
            ],
            &[],
        ),
        (
            "xai",
            &[("default", "https://api.x.ai/v1", &["openai_chat"])],
            &["xai-"],
        ),
        (
            "groq",
            &[(
                "default",
                "https://api.groq.com/openai/v1",
                &["openai_chat", "openai_transcribe"],
            )],
            &["gsk_"],
        ),
        (
            "siliconflow",
            &[
                (
                    "cn",
                    "https://api.siliconflow.cn/v1",
                    &[
                        "openai_chat",
                        "openai_images",
                        "openai_speech",
                        "openai_transcribe",
                    ],
                ),
                (
                    "intl",
                    "https://api.siliconflow.com/v1",
                    &[
                        "openai_chat",
                        "openai_images",
                        "openai_speech",
                        "openai_transcribe",
                    ],
                ),
            ],
            &["sk-"],
        ),
    ];

    for &(vid, expected_regions, expected_hints) in expected_openai_compat_presets {
        let v = find_vendor_json(vid);
        assert_eq!(
            v["legacy_protocol"], "openai_compat",
            "vendor {vid} must use openai_compat"
        );
        assert!(
            v["keys_url"].is_null(),
            "vendor {vid} keys_url must be null"
        );
        assert_eq!(v["is_local"], false, "vendor {vid} must be cloud vendor");
        let actual_hints: Vec<&str> = v["key_prefix_hints"]
            .as_array()
            .expect("key_prefix_hints array")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(
            actual_hints, expected_hints,
            "vendor {vid} key_prefix_hints mismatch"
        );

        let regions = v["regions"].as_array().expect("regions array");
        let actual_region_ids: Vec<&str> =
            regions.iter().filter_map(|r| r["id"].as_str()).collect();
        let wanted_region_ids: Vec<&str> =
            expected_regions.iter().map(|&(rid, _, _)| rid).collect();
        assert_eq!(
            actual_region_ids, wanted_region_ids,
            "vendor {vid} regions mismatch"
        );

        for &(rid, expected_url, expected_wires_slice) in expected_regions {
            let region = regions
                .iter()
                .find(|r| r["id"] == rid)
                .unwrap_or_else(|| panic!("missing region {rid} on vendor {vid}"));
            let endpoints = region["endpoints"].as_array().expect("endpoints array");
            assert!(
                !endpoints.is_empty(),
                "vendor {vid} region {rid} must have endpoints"
            );
            for ep in endpoints {
                let url = ep["base_url"].as_str().expect("endpoint base_url");
                assert_eq!(
                    url, expected_url,
                    "vendor {vid} region {rid} base_url mismatch"
                );
                assert!(
                    !url.contains("aff=") && !url.contains("utm_"),
                    "vendor {vid} region {rid} endpoint must not embed referral params: {url}"
                );
            }
            let actual_wires: Vec<&str> = endpoints
                .iter()
                .filter_map(|ep| ep["wire"].as_str())
                .collect();
            assert_eq!(
                actual_wires, expected_wires_slice,
                "vendor {vid} region {rid} wires mismatch"
            );
        }
    }

    let wires: BTreeSet<&str> = result["wires"]
        .as_array()
        .expect("wires array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let expected_wires: BTreeSet<&str> = [
        "openai_chat",
        "openai_images",
        "gemini_generate",
        "dashscope_async_image",
        "openai_speech",
        "openai_transcribe",
        "dashscope_tts",
        "dashscope_asr",
        "doubao_asr_ws",
        "doubao_tts_ws",
        "edge_tts",
        "deepgram_asr_ws",
        "fish_tts",
        "deepgram_tts",
        "elevenlabs_tts",
        "assemblyai_asr_ws",
        "local_engine",
        "decide_openrouter",
        "decide_systemone",
    ]
    .into_iter()
    .collect();
    assert_eq!(wires.len(), 19, "must expose all 19 WireKind entries");
    assert_eq!(wires, expected_wires, "wires set must match 19 WireKind");
    assert!(
        !wires.contains("doubao_openspeech_ws"),
        "legacy merged doubao_openspeech_ws must be split into doubao_asr_ws and doubao_tts_ws"
    );

    let doubao_wires: BTreeSet<&str> = result["vendors"]
        .as_array()
        .expect("vendors array")
        .iter()
        .find(|v| v["id"] == "doubao")
        .expect("doubao vendor")["regions"]
        .as_array()
        .expect("doubao regions")
        .iter()
        .flat_map(|r| r["endpoints"].as_array().expect("endpoints"))
        .filter_map(|ep| ep["wire"].as_str())
        .collect();
    assert_eq!(
        doubao_wires,
        ["doubao_asr_ws", "doubao_tts_ws"].into_iter().collect(),
        "doubao endpoints must expose both doubao_asr_ws and doubao_tts_ws"
    );

    let local_onejev = result["vendors"]
        .as_array()
        .expect("vendors array")
        .iter()
        .find(|v| v["id"] == "local_onejev")
        .expect("local_onejev vendor");
    let local_onejev_urls: Vec<&str> = local_onejev["regions"]
        .as_array()
        .expect("local_onejev regions")
        .iter()
        .flat_map(|r| r["endpoints"].as_array().expect("endpoints"))
        .filter_map(|ep| ep["base_url"].as_str())
        .collect();
    assert_eq!(
        local_onejev_urls,
        vec!["http://127.0.0.1:18090/v1"],
        "local_onejev base_url must omit /systemone suffix"
    );
    assert!(
        local_onejev_urls
            .iter()
            .all(|url| !url.contains("/systemone")),
        "local_onejev endpoints must not embed /systemone"
    );

    let find_slot_json = |id: &str| -> &Value {
        result["slots"]
            .as_array()
            .expect("slots array")
            .iter()
            .find(|s| s["id"] == id)
            .unwrap_or_else(|| panic!("missing slot {id}"))
    };
    let slot_wires = |id: &str| -> BTreeSet<&str> {
        find_slot_json(id)["accepted_wires"]
            .as_array()
            .expect("accepted_wires")
            .iter()
            .filter_map(Value::as_str)
            .collect()
    };
    let slot_policies = |id: &str| -> BTreeSet<&str> {
        find_slot_json(id)["policies"]
            .as_array()
            .expect("policies")
            .iter()
            .filter_map(Value::as_str)
            .collect()
    };
    let slot_protocols = |id: &str| -> BTreeSet<&str> {
        find_slot_json(id)["accepted_legacy_protocols"]
            .as_array()
            .expect("accepted_legacy_protocols")
            .iter()
            .filter_map(Value::as_str)
            .collect()
    };

    assert!(slot_wires("voice_asr").contains("doubao_asr_ws"));
    assert!(!slot_wires("voice_asr").contains("doubao_tts_ws"));
    assert!(slot_wires("voice_tts").contains("doubao_tts_ws"));
    assert!(!slot_wires("voice_tts").contains("doubao_asr_ws"));

    for id in ["draw_image", "voice_tts", "voice_asr"] {
        assert!(
            slot_policies(id).contains("no_token_plan_credential"),
            "slot {id} must declare NoTokenPlanCredential"
        );
    }
    for id in [
        "draw_text",
        "laser_feedback",
        "voice_llm",
        "voice_vision",
        "voice_jev",
    ] {
        assert!(
            !slot_policies(id).contains("no_token_plan_credential"),
            "slot {id} must not declare NoTokenPlanCredential"
        );
    }

    assert!(slot_policies("voice_jev").contains("official_or_loopback_only"));
    assert_eq!(
        slot_protocols("voice_jev"),
        ["openrouter", "typesafe", "local_gateway"]
            .into_iter()
            .collect()
    );
    assert!(!slot_protocols("voice_tts").contains("openrouter"));
    assert!(!slot_protocols("voice_asr").contains("openrouter"));
    assert!(!slot_protocols("voice_asr").contains("dashscope"));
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
