use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use laser_runtime::jev_feedback::OfficialCloudJevOrigin;
use laser_runtime::provider_registry::SlotProbeErrorCategory;
use moss_ai_protocol::registry::{LocalGatewayPreset, ModelSlotKind, ProviderProtocolFamily};
use serde_json::{Value, json};

use super::provider_probe::{provider_probe_budget, provider_test_endpoint};
use super::slot_probe::slot_probe_budget;
use super::slot_probe_image::image_catalog_url;
use super::*;
use crate::ApiService;

#[test]
fn typesafe_urls_and_probe_deadlines() {
    let protocol = ProviderProtocolFamily::TypeSafe;
    let official = OfficialCloudJevOrigin::TypeSafe;
    let base = protocol.default_base_url();
    for url in [base, &format!("{base}/"), official.decisions_url()] {
        assert_eq!(
            format!("{}/models", provider_models_base(protocol, url)),
            official.models_url()
        );
        assert_eq!(
            provider_test_endpoint(protocol, None, url).unwrap(),
            official.models_url()
        );
    }
    let start = Instant::now();
    assert_eq!(
        provider_probe_budget(protocol, start),
        (start + PROBE_TIMEOUT, PROBE_TIMEOUT.as_secs())
    );
    assert_eq!(
        provider_probe_budget(ProviderProtocolFamily::OpenAiCompat, start),
        (start + Duration::from_secs(10), 10)
    );
    let (deadline, secs) = provider_probe_budget(protocol, start - TYPESAFE_PROBE_TIMEOUT);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let err = rt
        .block_on(probe_typesafe_systemone_async(
            &reqwest::Client::new(),
            "http://127.0.0.1/v1/systemone",
            protocol.auth_header_scheme(),
            Some("test-key"),
            laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL,
            deadline,
            secs,
        ))
        .unwrap_err();
    assert_eq!(err, (None, format!("已发出请求，{secs} 秒内没有结果")));
}

#[test]
fn slot_probe_budgets_and_image_catalog_urls() {
    use ModelSlotKind::{DrawImage, DrawText, LaserFeedback, VoiceJev, VoiceLlm, VoiceTts};
    use ProviderProtocolFamily::{
        DashScope, GeminiNative, GptSovits, LocalGateway, OpenRouter, TypeSafe,
    };

    assert_eq!(
        slot_probe_budget(DrawImage, OpenRouter),
        Duration::from_secs(10)
    );
    assert_eq!(
        slot_probe_budget(DrawImage, LocalGateway),
        Duration::from_secs(10)
    );
    assert_eq!(
        slot_probe_budget(DrawText, LocalGateway),
        Duration::from_secs(30)
    );
    assert_eq!(
        slot_probe_budget(VoiceJev, LocalGateway),
        Duration::from_secs(30)
    );
    assert_eq!(
        slot_probe_budget(LaserFeedback, LocalGateway),
        Duration::from_secs(30)
    );
    assert_eq!(
        slot_probe_budget(VoiceLlm, LocalGateway),
        Duration::from_secs(30)
    );
    assert_eq!(
        slot_probe_budget(VoiceTts, LocalGateway),
        Duration::from_secs(30)
    );
    assert_eq!(
        slot_probe_budget(VoiceTts, GptSovits),
        Duration::from_secs(30)
    );
    assert_eq!(
        slot_probe_budget(VoiceLlm, OpenRouter),
        Duration::from_secs(20)
    );
    assert_eq!(
        slot_probe_budget(VoiceTts, DashScope),
        Duration::from_secs(20)
    );
    for protocol in [OpenRouter, DashScope, TypeSafe, GeminiNative] {
        assert_eq!(
            slot_probe_budget(DrawText, protocol),
            Duration::from_secs(20),
            "{protocol:?}"
        );
        assert_eq!(
            slot_probe_budget(VoiceJev, protocol),
            Duration::from_secs(20),
            "{protocol:?}"
        );
        assert_eq!(
            slot_probe_budget(LaserFeedback, protocol),
            Duration::from_secs(20),
            "{protocol:?}"
        );
    }

    let gemini = image_catalog_url(
        GeminiNative,
        None,
        "https://generativelanguage.googleapis.com",
    )
    .unwrap();
    assert!(gemini.ends_with("/v1beta/models"), "{gemini}");
    assert!(!gemini.contains("pageSize"), "{gemini}");

    let openrouter = image_catalog_url(OpenRouter, None, "https://openrouter.ai/api/v1").unwrap();
    assert!(openrouter.ends_with("/images/models"), "{openrouter}");
    assert!(!openrouter.contains("/key"), "{openrouter}");

    let dashscope =
        image_catalog_url(DashScope, None, "https://dashscope.aliyuncs.com/api/v1").unwrap();
    assert!(
        dashscope.contains("compatible-mode/v1/models"),
        "{dashscope}"
    );

    let ollama = image_catalog_url(
        LocalGateway,
        Some(LocalGatewayPreset::Ollama),
        "http://127.0.0.1:11434/v1",
    )
    .unwrap();
    assert!(ollama.ends_with("/api/tags"), "{ollama}");
    assert!(image_catalog_url(TypeSafe, None, "https://api.typesafe.ai/v1").is_err());
}

fn test_ai_service() -> (tempfile::TempDir, ApiService) {
    let dir = tempfile::tempdir().unwrap();
    let db = laser_runtime::RuntimeDb::open(dir.path().join("moss.sqlite")).unwrap();
    let service = ApiService::new(
        laser_runtime::LaserSettings::from_env_with_runtime_dir(Some(dir.path())).unwrap(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(dir.path().to_path_buf())
    .with_runtime_db(Arc::new(std::sync::Mutex::new(db)));
    (dir, service)
}

#[test]
fn ai_providers_and_slots_http_routes_remain_desktop_only() {
    let (_temp, service) = test_ai_service();
    let _ = service.enable_desktop_session().unwrap();

    let non_desktop = [
        laser_contracts::CallerContext::Loopback,
        laser_contracts::CallerContext::Lan {
            pairing_id: "lan-1".into(),
        },
        laser_contracts::CallerContext::Voice {
            device_id: "dev-1".into(),
            session_id: "sess-1".into(),
        },
        laser_contracts::CallerContext::McpBridge,
    ];
    for ctx in non_desktop {
        let (status_list, _) =
            service.dispatch_json("GET", "/api/ai/providers", &Value::Null, ctx.clone());
        assert_eq!(
            status_list, 403,
            "GET /api/ai/providers 必须拒绝非 Desktop 身份：{ctx:?}"
        );
        let (status_slot, _) = service.dispatch_json(
            "PUT",
            "/api/ai/slots/voice_llm",
            &json!({"mode": "unbound"}),
            ctx.clone(),
        );
        assert_eq!(
            status_slot, 403,
            "PUT /api/ai/slots/voice_llm 必须拒绝非 Desktop 身份：{ctx:?}"
        );
        let (status_test, _) = service.dispatch_json(
            "POST",
            "/api/ai/slots/voice_llm/test",
            &json!({"provider_id": "p1", "model_id": "m1"}),
            ctx.clone(),
        );
        assert_eq!(
            status_test, 403,
            "POST /api/ai/slots/voice_llm/test 必须拒绝非 Desktop 身份：{ctx:?}"
        );
    }
}

#[test]
fn trusted_ai_slot_test_reports_elapsed_and_cancels_releasing_permit() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let (_temp, service) = test_ai_service();
    let service = std::sync::Arc::new(service);

    // 1. 假上游返回 401 -> 窄方法返回 Ok(ok=false) 且带 elapsed_ms、http_status=401、category=Authentication
    let listener_401 = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr_401 = listener_401.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener_401.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
            );
        }
    });
    let (_, list) = service.dispatch_json(
        "GET",
        "/api/ai/providers",
        &Value::Null,
        laser_contracts::CallerContext::Desktop,
    );
    let rev0 = list["result"]["registry_revision"].as_u64().unwrap_or(0);
    let (st_create, created) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "expected_registry_revision": rev0,
            "name": "假筛选网关",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": format!("http://{addr_401}/v1"),
            "key_requirement": "optional",
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_create, 200, "{created}");
    let pid_401 = created["result"]["data"]["id"].as_str().unwrap().to_owned();
    let rev1 = created["result"]["registry_revision"].as_u64().unwrap();

    let (_tx1, rx1) = tokio::sync::watch::channel(false);
    // 传入过期 revision 应立即 409 拒绝且 0 外发
    let stale_err = service
        .run_trusted_ai_slot_test(
            ModelSlotKind::VoiceJev,
            &pid_401,
            "onejev_1_6_4b",
            Some(rev1.saturating_add(99)),
            rx1.clone(),
        )
        .unwrap_err();
    assert_eq!(stale_err.http_status, 409);

    let report = service
        .run_trusted_ai_slot_test(
            ModelSlotKind::VoiceJev,
            &pid_401,
            "onejev_1_6_4b",
            Some(rev1),
            rx1,
        )
        .expect("已发网的 401 失败应返回结构化报告");
    assert!(!report.ok);
    assert_eq!(report.provider_id, pid_401);
    assert_eq!(report.provider_name, "假筛选网关");
    assert_eq!(report.http_status, Some(401));
    assert_eq!(
        report.error.as_ref().map(|e| e.category),
        Some(SlotProbeErrorCategory::Authentication)
    );
    assert_eq!(service.ai_probe_permits.active_count(), 0);

    // 2. 挂起上游 + 取消信号 -> 迅速返回 409 test_cancelled 并释放 ai_probe_permits
    let listener_hang = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr_hang = listener_hang.local_addr().unwrap();
    let entered = std::sync::Arc::new(AtomicBool::new(false));
    let entered_bg = std::sync::Arc::clone(&entered);
    let release_hang = std::sync::Arc::new(AtomicBool::new(false));
    let release_bg = std::sync::Arc::clone(&release_hang);
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener_hang.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            entered_bg.store(true, Ordering::SeqCst);
            while !release_bg.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    });
    let (st_hang, created_hang) = service.dispatch_json(
        "POST",
        "/api/ai/providers",
        &json!({
            "expected_registry_revision": rev1,
            "name": "挂起网关",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": format!("http://{addr_hang}/v1"),
            "key_requirement": "optional",
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_hang, 200, "{created_hang}");
    let pid_hang = created_hang["result"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let svc_bg = std::sync::Arc::clone(&service);
    let pid_bg = pid_hang.clone();
    let handle = std::thread::spawn(move || {
        svc_bg.run_trusted_ai_slot_test(
            ModelSlotKind::VoiceJev,
            &pid_bg,
            "onejev_1_6_4b",
            None,
            cancel_rx,
        )
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while !entered.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "未进入挂起上游");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(service.ai_probe_permits.active_count(), 1);
    let _ = cancel_tx.send(true);
    let reject = handle.join().unwrap().unwrap_err();
    assert_eq!(reject.http_status, 409);
    assert_eq!(reject.code, "test_cancelled");
    assert_eq!(
        service.ai_probe_permits.active_count(),
        0,
        "取消后必须立即释放 ai_probe_permits"
    );
    release_hang.store(true, Ordering::SeqCst);
}
