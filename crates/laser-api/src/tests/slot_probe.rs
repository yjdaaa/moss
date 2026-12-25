//! 槽位真测与免费账号检查。上游一律是回环桩，不连真实服务。

use super::draw_ai_phase3::{CapturedReq, StubHttpServer};
use super::*;

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use laser_contracts::CallerContext;
use serde_json::{Value, json};

const DESKTOP: CallerContext = CallerContext::Desktop;

fn service() -> (tempfile::TempDir, ApiService) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = laser_runtime::RuntimeDb::open(dir.path().join("moss.sqlite")).expect("open db");
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(dir.path().to_path_buf())
    .with_runtime_db(Arc::new(Mutex::new(db)));
    (dir, service)
}

fn create_provider(service: &ApiService, mut body: Value) -> (String, Value, u64) {
    let (_, list) = service.dispatch_json("GET", "/api/ai/providers", &Value::Null, DESKTOP);
    let rev = list["result"]["registry_revision"].as_u64().unwrap_or(0);
    body["expected_registry_revision"] = json!(rev);
    let (status, created) = service.dispatch_json("POST", "/api/ai/providers", &body, DESKTOP);
    assert_eq!(status, 200, "{created}");
    let id = created["result"]["data"]["id"]
        .as_str()
        .expect("provider id")
        .to_owned();
    let scope = created["result"]["data"]["binding_scope"].clone();
    let rev = created["result"]["registry_revision"].as_u64().unwrap();
    (id, scope, rev)
}

fn bind_slot(
    service: &ApiService,
    slot: &str,
    provider_id: &str,
    model_id: &str,
    scope: &Value,
    rev: u64,
    fallback: Option<Value>,
) -> u64 {
    let mut binding = json!({
        "mode": "registry_ref",
        "provider_id": provider_id,
        "model_id": model_id,
        "expected_binding_scope": scope,
    });
    if let Some(fallback) = fallback {
        binding["fallback"] = fallback;
    }
    let (status, body) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/slots/{slot}"),
        &json!({
            "binding": binding,
            "expected_registry_revision": rev,
        }),
        DESKTOP,
    );
    assert_eq!(status, 200, "{slot}: {body}");
    body["result"]["registry_revision"].as_u64().unwrap()
}

fn anchor(service: &ApiService) -> (u64, Value) {
    let (status, body) = service.dispatch_json("GET", "/api/ai/providers", &Value::Null, DESKTOP);
    assert_eq!(status, 200, "{body}");
    (
        body["result"]["registry_revision"].as_u64().unwrap(),
        body["result"]["slots"].clone(),
    )
}

fn post_slot(service: &ApiService, slot: &str, body: Value) -> (u16, Value) {
    service.dispatch_json(
        "POST",
        &format!("/api/ai/slots/{slot}/test"),
        &body,
        DESKTOP,
    )
}

fn probe_body(provider_id: &str, model_id: &str) -> Value {
    json!({
        "provider_id": provider_id,
        "model_id": model_id,
    })
}

fn json_of(req: &CapturedReq) -> Value {
    serde_json::from_str(req.body()).unwrap_or_else(|err| panic!("{err}: {}", req.body()))
}

fn chat_ok(content: &str) -> Vec<u8> {
    json!({
        "choices": [{
            "message": {"role": "assistant", "content": content}
        }]
    })
    .to_string()
    .into_bytes()
}

fn is_image_api(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    // OpenRouter 免费生图目录是 `/images/models`，不是出图接口。
    if path
        .split('?')
        .next()
        .unwrap_or(&path)
        .ends_with("/images/models")
    {
        return false;
    }
    path.contains("/images")
        || path.contains("generations")
        || path.contains("/edits")
        || path.contains("multimodal-generation")
        || path.contains("image-synthesis")
        || path.contains("image-generation")
}

fn assert_no_image_api(stub: &StubHttpServer) {
    for req in stub.captured() {
        assert!(
            !is_image_api(&req.path),
            "生图接口不得被调用: {} {}",
            req.method,
            req.path
        );
    }
}

#[test]
fn typesafe_account_check_uses_free_models_get() {
    let mode = Arc::new(AtomicU16::new(200));
    let mode_for_stub = Arc::clone(&mode);
    let stub = StubHttpServer::start(move |req| {
        assert!(
            !req.path.contains("systemone"),
            "账号检查不得打到决策端点: {}",
            req.path
        );
        let status = mode_for_stub.load(Ordering::SeqCst);
        let body = if status == 200 {
            json!({"data": [{"id": "jev-latest"}]})
                .to_string()
                .into_bytes()
        } else {
            b"{}".to_vec()
        };
        (status, "application/json".into(), body, Duration::ZERO)
    });
    let (_dir, mut service) = service();
    service.jev_endpoint_override = Some(stub.base_url.clone());
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "TypeSafe 账号检查",
            "protocol": "typesafe",
            "enabled": true,
            "base_url": "https://api.typesafe.ai/v1",
            "key_requirement": "required",
            "api_key": "ts-account-secret-42",
        }),
    );

    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &json!({"provider_id": pid}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["ok"], true);
    assert_eq!(body["result"]["mode"], "account_only");
    assert_eq!(body["result"]["protocol"], "typesafe");
    assert_eq!(body["result"]["http_status"], 200);
    assert_eq!(body["result"]["message"], "账号检查通过，未测试具体模型");

    for code in [401_u16, 403] {
        mode.store(code, Ordering::SeqCst);
        let (status, body) = service.dispatch_json(
            "POST",
            "/api/ai/providers/test",
            &json!({"provider_id": pid}),
            DESKTOP,
        );
        assert_eq!(status, 502, "{code}: {body}");
        assert_eq!(body["detail"]["error_code"], "provider_test_failed");
        let message = body["result"].as_str().unwrap();
        assert!(message.starts_with("测试连接失败"), "{message}");
        assert!(!body.to_string().contains("ts-account-secret-42"));
    }

    mode.store(404, Ordering::SeqCst);
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &json!({"provider_id": pid}),
        DESKTOP,
    );
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["result"], "这家不提供模型列表，请到具体功能里测试模型");
    assert_eq!(body["detail"]["error_code"], "provider_test_failed");
    assert_eq!(body["detail"]["http_status"], 404);

    let seen = stub.captured();
    assert_eq!(seen.len(), 4, "{seen:?}");
    for req in &seen {
        assert_eq!(req.method, "GET");
        assert_eq!(req.path, "/v1/models");
        assert_eq!(
            req.header("authorization"),
            Some("Bearer ts-account-secret-42")
        );
        assert!(req.header("x-api-key").is_none());
        assert!(req.header("x-goog-api-key").is_none());
    }

    let before = seen.len();
    let (status, body) = post_slot(&service, "draw_text", probe_body(&pid, "jev-latest"));
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["detail"]["error_code"], "invalid_input");
    assert_eq!(stub.captured().len(), before, "拒绝画板文本时不得发网");
}

#[test]
fn typesafe_illegal_path_is_invalid_input_without_network() {
    let (_dir, service) = service();
    let started = Instant::now();
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &json!({
            "draft": {
                "protocol": "typesafe",
                "base_url": "https://api.typesafe.ai/tenant/v1",
                "key_requirement": "required",
                "api_key": "ts-test-key",
            }
        }),
        DESKTOP,
    );
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["detail"]["error_code"], "invalid_input");
    assert!(
        body["result"]
            .as_str()
            .unwrap()
            .contains("TypeSafe 账号检查仅允许官方 /v1/models"),
        "{body}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "非法路径必须在发网前拒绝，实际 {:?}",
        started.elapsed()
    );
}

#[test]
fn draw_text_probe_checks_the_requested_model_only() {
    let stub = StubHttpServer::start(|req| {
        if is_image_api(&req.path) {
            return (500, "text/plain".into(), b"image".to_vec(), Duration::ZERO);
        }
        if req.method == "GET" && req.path.ends_with("/models") {
            return (
                200,
                "application/json".into(),
                json!({"data": [
                    {"id": "probe-ok"},
                    {"id": "probe-402"},
                    {"id": "probe-403"}
                ]})
                .to_string()
                .into_bytes(),
                Duration::ZERO,
            );
        }
        if !(req.method == "POST" && req.path.contains("chat/completions")) {
            return (
                404,
                "application/json".into(),
                b"{}".to_vec(),
                Duration::ZERO,
            );
        }
        let body = json_of(req);
        let model = body["model"].as_str().unwrap_or("");
        let reply = match model {
            "probe-ok" => (200, chat_ok("OK")),
            "probe-think" => (
                200,
                json!({
                    "choices": [{
                        "message": {
                            "role": "assistant",
                            "content": "",
                            "reasoning_content": "先想一下"
                        }
                    }]
                })
                .to_string()
                .into_bytes(),
            ),
            "probe-empty" => (
                200,
                json!({"choices": [{"message": {"role": "assistant", "content": ""}}]})
                    .to_string()
                    .into_bytes(),
            ),
            "probe-500" => (500, b"{}".to_vec()),
            "probe-402" => (402, b"{\"error\":\"billing\"}".to_vec()),
            "probe-403" => (403, b"{\"error\":\"denied\"}".to_vec()),
            "probe-param" => {
                if body.get("max_completion_tokens").is_some() {
                    (200, chat_ok("OK"))
                } else {
                    (
                        400,
                        br#"{"error":{"message":"max_tokens is an unsupported parameter"}}"#
                            .to_vec(),
                    )
                }
            }
            _ => (500, format!("unexpected model {model}").into_bytes()),
        };
        (reply.0, "application/json".into(), reply.1, Duration::ZERO)
    });
    let (_dir, service) = service();
    let base = format!("{}/v1", stub.base_url);
    let (local_id, scope, _) = create_provider(
        &service,
        json!({
            "name": "本机文本桩",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": base.clone(),
            "key_requirement": "required",
            "api_key": "local-probe-key",
        }),
    );
    let (compat_id, _, _) = create_provider(
        &service,
        json!({
            "name": "兼容文本桩",
            "protocol": "openai_compat",
            "enabled": true,
            "base_url": base.clone(),
            "key_requirement": "required",
            "api_key": "sk-compat-probe",
        }),
    );
    let openrouter_base = format!("{}/api/v1", stub.base_url);
    let (openrouter_id, _, rev) = create_provider(
        &service,
        json!({
            "name": "OpenRouter 回环",
            "protocol": "openrouter",
            "enabled": true,
            "base_url": openrouter_base,
            "key_requirement": "required",
            "api_key": "sk-or-probe",
        }),
    );
    bind_slot(
        &service,
        "draw_text",
        &local_id,
        "bound-primary",
        &scope,
        rev,
        Some(json!({
            "provider_id": local_id,
            "model_id": "bound-fallback",
            "expected_binding_scope": scope,
        })),
    );
    let saved = anchor(&service);

    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &json!({"provider_id": local_id}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["mode"], "account_only");
    assert_eq!(body["result"]["message"], "账号检查通过，未测试具体模型");

    let (status, body) = post_slot(&service, "draw_text", probe_body(&local_id, "probe-ok"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["ok"], true);
    assert_eq!(body["result"]["mode"], "model_probe");
    assert_eq!(body["result"]["protocol"], "local_gateway");
    assert_eq!(body["result"]["model_id"], "probe-ok");
    assert_eq!(body["result"]["message"], "模型可用");
    assert!(body["result"]["warning"].is_null(), "{body}");
    assert_eq!(body["result"]["http_status"], 200);

    let (status, body) = post_slot(&service, "draw_text", probe_body(&compat_id, "probe-ok"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["protocol"], "openai_compat");
    assert_eq!(body["result"]["message"], "模型可用");

    let (status, body) = post_slot(
        &service,
        "draw_text",
        probe_body(&openrouter_id, "probe-ok"),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["protocol"], "openrouter");
    assert_eq!(body["result"]["message"], "模型可用");

    let (status, body) = post_slot(&service, "draw_text", probe_body(&local_id, "probe-think"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["message"], "模型可用，但思考占满输出");
    assert_eq!(
        body["result"]["warning"],
        "通了，但思考占满输出（日常建议换轻量非思考模型）"
    );

    let (status, body) = post_slot(&service, "draw_text", probe_body(&local_id, "probe-empty"));
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["detail"]["error_code"], "slot_test_failed");
    assert!(
        body["result"]
            .as_str()
            .unwrap()
            .contains("没有返回可用内容"),
        "{body}"
    );

    let (status, body) = post_slot(&service, "draw_text", probe_body(&local_id, "probe-500"));
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["detail"]["error_code"], "slot_test_failed");
    assert!(
        body["result"].as_str().unwrap().contains("HTTP 500"),
        "{body}"
    );

    let (status, body) = post_slot(&service, "draw_text", probe_body(&local_id, "probe-param"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["message"], "模型可用");

    let (status, body) = post_slot(&service, "draw_text", probe_body(&local_id, "probe-402"));
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["detail"]["error_code"], "slot_test_failed");
    assert!(
        body["result"].as_str().unwrap().contains("账户额度不足"),
        "{body}"
    );

    let (status, body) = post_slot(&service, "draw_text", probe_body(&local_id, "probe-403"));
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["detail"]["error_code"], "slot_test_failed");
    assert!(
        body["result"]
            .as_str()
            .unwrap()
            .contains("密钥无效或没有权限"),
        "{body}"
    );

    assert_eq!(anchor(&service), saved, "测模型不得改绑定或账本版本");
    assert_no_image_api(&stub);

    let chats: Vec<_> = stub
        .captured()
        .into_iter()
        .filter(|req| req.method == "POST" && req.path.contains("chat/completions"))
        .collect();
    let models_of = |model: &str| {
        chats
            .iter()
            .filter(|req| json_of(req)["model"] == model)
            .count()
    };
    assert_eq!(models_of("probe-500"), 1, "500 不得重发");
    assert_eq!(models_of("probe-402"), 1, "402 不得重发");
    assert_eq!(models_of("probe-403"), 1, "403 不得重发");
    assert_eq!(models_of("probe-empty"), 1);
    assert_eq!(models_of("probe-think"), 1);
    assert_eq!(models_of("probe-ok"), 3);
    assert_eq!(models_of("probe-param"), 2, "参数被拒最多重试 1 次");
    assert_eq!(models_of("bound-primary"), 0);
    assert_eq!(models_of("bound-fallback"), 0);

    let param: Vec<_> = chats
        .iter()
        .filter(|req| json_of(req)["model"] == "probe-param")
        .map(json_of)
        .collect();
    assert_eq!(param[0]["max_tokens"], 512);
    assert!(param[0].get("max_completion_tokens").is_none(), "{param:?}");
    assert_eq!(param[1]["max_completion_tokens"], 512);
    assert!(param[1].get("max_tokens").is_none(), "{param:?}");
    for req in &param {
        assert_eq!(req["messages"][0]["content"], "请只回复 OK");
    }
    for req in chats
        .iter()
        .filter(|req| json_of(req)["model"] == "probe-ok")
    {
        let body = json_of(req);
        assert_eq!(body["max_tokens"], 512);
        assert_eq!(body["messages"][0]["content"], "请只回复 OK");
    }
}

#[test]
fn draw_text_gemini_and_dashscope_probe_once() {
    let gemini = StubHttpServer::start(|req| {
        let model = req
            .path
            .split("/models/")
            .nth(1)
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("");
        if model == "gemini-fail" {
            return (
                500,
                "application/json".into(),
                b"{}".to_vec(),
                Duration::ZERO,
            );
        }
        (
            200,
            "application/json".into(),
            json!({"candidates": [{"content": {"parts": [{"text": "OK"}]}}]})
                .to_string()
                .into_bytes(),
            Duration::ZERO,
        )
    });
    let dash = StubHttpServer::start(|req| {
        assert!(
            req.path.contains("/compatible-mode/v1/chat/completions"),
            "{}",
            req.path
        );
        (
            200,
            "application/json".into(),
            chat_ok("OK"),
            Duration::ZERO,
        )
    });
    let (_dir, service) = service();
    let (gemini_id, _, _) = create_provider(
        &service,
        json!({
            "name": "Gemini 回环",
            "protocol": "gemini_native",
            "enabled": true,
            "base_url": gemini.base_url,
            "key_requirement": "required",
            "api_key": "gem-test-key",
        }),
    );
    let (dash_id, _, _) = create_provider(
        &service,
        json!({
            "name": "百炼回环",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": dash.base_url,
            "key_requirement": "required",
            "api_key": "sk-dash-test",
        }),
    );
    let saved = anchor(&service);

    let (status, body) = post_slot(&service, "draw_text", probe_body(&gemini_id, "gemini-ok"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["protocol"], "gemini_native");
    assert_eq!(body["result"]["message"], "模型可用");
    let (status, body) = post_slot(&service, "draw_text", probe_body(&gemini_id, "gemini-fail"));
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["detail"]["error_code"], "slot_test_failed");
    let (status, body) = post_slot(&service, "draw_text", probe_body(&dash_id, "qwen-plus"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["protocol"], "dashscope");
    assert_eq!(body["result"]["message"], "模型可用");
    assert_eq!(anchor(&service), saved);

    assert_eq!(gemini.captured().len(), 2, "Gemini 失败不得重发");
    assert_eq!(
        gemini
            .captured()
            .iter()
            .filter(|req| req.path.contains("gemini-fail"))
            .count(),
        1
    );
    let ok = gemini
        .captured()
        .into_iter()
        .find(|req| req.path.contains("gemini-ok"))
        .expect("gemini ok");
    assert!(ok.path.contains(":generateContent"), "{}", ok.path);
    assert_eq!(ok.header("x-goog-api-key"), Some("gem-test-key"));
    assert!(ok.header("authorization").is_none());
    let payload = json_of(&ok);
    assert_eq!(payload["generationConfig"]["maxOutputTokens"], 512);
    assert_eq!(payload["contents"][0]["parts"][0]["text"], "请只回复 OK");

    assert_eq!(dash.captured().len(), 1);
    let dash_req = &dash.captured()[0];
    let payload = json_of(dash_req);
    assert_eq!(payload["model"], "qwen-plus");
    assert_eq!(payload["max_tokens"], 512);
    assert_eq!(payload["messages"][0]["content"], "请只回复 OK");
    assert_eq!(
        dash_req.header("authorization"),
        Some("Bearer sk-dash-test")
    );
}

#[test]
fn voice_jev_and_laser_feedback_probe_without_rebinding() {
    let stub = StubHttpServer::start(|req| {
        let payload = json_of(req);
        let model = payload["model"].as_str().unwrap_or("");
        let delay = if model == "local-jev" {
            Duration::from_millis(800)
        } else {
            Duration::ZERO
        };
        let body = if payload["questions"].get("is_test").is_some() {
            json!({"answers": {"is_test": {"type": "noul", "noul": 0.91}}})
        } else {
            json!({
                "answers": {
                    "feedback_type": {"type": "choice", "choice": "too_dark", "confidence": 0.88}
                }
            })
        };
        (
            200,
            "application/json".into(),
            body.to_string().into_bytes(),
            delay,
        )
    });
    let (_dir, mut service) = service();
    service.jev_endpoint_override = Some(stub.base_url.clone());
    let (local_id, scope, _) = create_provider(
        &service,
        json!({
            "name": "本机决策桩",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": format!("{}/v1", stub.base_url),
            "key_requirement": "optional",
            "api_key": "local-jev-key",
        }),
    );
    let (typesafe_id, _, _) = create_provider(
        &service,
        json!({
            "name": "TypeSafe 决策",
            "protocol": "typesafe",
            "enabled": true,
            "base_url": "https://api.typesafe.ai/v1",
            "key_requirement": "required",
            "api_key": "ts-slot-secret",
        }),
    );
    let (openrouter_id, _, rev) = create_provider(
        &service,
        json!({
            "name": "OpenRouter 决策",
            "protocol": "openrouter",
            "enabled": true,
            "base_url": "https://openrouter.ai/api/v1",
            "key_requirement": "required",
            "api_key": "sk-or-jev",
        }),
    );
    let rev = bind_slot(
        &service,
        "voice_jev",
        &local_id,
        "bound-voice",
        &scope,
        rev,
        None,
    );
    bind_slot(
        &service,
        "laser_feedback",
        &local_id,
        "bound-laser",
        &scope,
        rev,
        None,
    );
    let saved = anchor(&service);

    let mut stale = probe_body(&typesafe_id, "jev-latest");
    stale["expected_registry_revision"] = json!(rev);
    let (code, _) = post_slot(&service, "voice_jev", stale);
    assert_eq!(code, 409);
    assert!(stub.captured().is_empty());

    let cases = [
        (
            "voice_jev",
            local_id.as_str(),
            "local-jev",
            "/v1/systemone",
            true,
        ),
        (
            "laser_feedback",
            local_id.as_str(),
            "local-laser",
            "/v1/systemone",
            false,
        ),
        (
            "voice_jev",
            typesafe_id.as_str(),
            "jev-latest",
            "/v1/systemone",
            true,
        ),
        (
            "laser_feedback",
            typesafe_id.as_str(),
            "jev-latest",
            "/v1/systemone",
            false,
        ),
        (
            "voice_jev",
            openrouter_id.as_str(),
            "typesafe/jev-latest",
            "/api/alpha/decisions",
            true,
        ),
        (
            "laser_feedback",
            openrouter_id.as_str(),
            "typesafe/jev-latest",
            "/api/alpha/decisions",
            false,
        ),
    ];
    for (slot, provider_id, model_id, path, voice) in cases {
        let (status, body) = post_slot(&service, slot, probe_body(provider_id, model_id));
        assert_eq!(status, 200, "{slot} {model_id}: {body}");
        assert_eq!(body["result"]["mode"], "model_probe");
        assert_eq!(body["result"]["model_id"], model_id);
        assert_eq!(body["result"]["message"], "模型可用");
        assert_eq!(body["result"]["http_status"], 200);
        let elapsed = body["result"]["elapsed_ms"].as_u64().unwrap();
        if voice && model_id == "local-jev" {
            assert!(elapsed > 750, "{elapsed}");
            let warning = body["result"]["warning"].as_str().unwrap();
            assert!(warning.contains("0.75"), "{warning}");
            assert!(warning.contains("可能经常被跳过"), "{warning}");
        } else if voice {
            let warning = &body["result"]["warning"];
            if elapsed > 750 {
                let text = warning.as_str().unwrap();
                assert!(text.contains("0.75"), "{text}");
            } else {
                assert!(warning.is_null(), "{body}");
            }
        } else {
            assert!(body["result"]["warning"].is_null(), "{body}");
        }
        let req = stub
            .captured()
            .into_iter()
            .rev()
            .find(|req| json_of(req)["model"] == model_id && req.path == path)
            .unwrap_or_else(|| panic!("缺少 {path} {model_id}"));
        assert_eq!(req.method, "POST");
        let payload = json_of(&req);
        if voice {
            assert_eq!(payload["state"]["text"], "ping");
            assert_eq!(payload["questions"]["is_test"]["type"], "noul");
            assert_eq!(
                payload["questions"]["is_test"]["instructions"],
                "Is this a test?"
            );
        } else {
            assert_eq!(payload["questions"]["feedback_type"]["type"], "choice");
            for class in [
                "too_dark",
                "too_light",
                "not_cut_through",
                "rough_edge",
                "broken_line",
                "acceptable",
                "unknown",
            ] {
                assert!(
                    payload["questions"]["feedback_type"]["criteria"]
                        .get(class)
                        .is_some(),
                    "{class}"
                );
            }
        }
    }

    assert_eq!(anchor(&service), saved);
    let dumped = stub
        .captured()
        .iter()
        .map(|req| req.body().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!dumped.contains("bound-voice"), "{dumped}");
    assert!(!dumped.contains("bound-laser"), "{dumped}");
    assert_no_image_api(&stub);
}

#[test]
fn draw_image_probe_is_catalog_only() {
    let mode = Arc::new(AtomicU16::new(0));
    let mode_for_stub = Arc::clone(&mode);
    let stub = StubHttpServer::start(move |req| {
        if is_image_api(&req.path) {
            return (500, "text/plain".into(), b"image".to_vec(), Duration::ZERO);
        }
        assert_eq!(req.method, "GET");
        assert!(req.path.ends_with("/models"), "{}", req.path);
        match mode_for_stub.load(Ordering::SeqCst) {
            0 => (
                200,
                "application/json".into(),
                json!({"data": [{"id": "models/probe-img"}, {"id": "other-model"}]})
                    .to_string()
                    .into_bytes(),
                Duration::ZERO,
            ),
            1 => (
                200,
                "application/json".into(),
                json!({"data": [{"id": "other-model"}]})
                    .to_string()
                    .into_bytes(),
                Duration::ZERO,
            ),
            2 => (
                404,
                "application/json".into(),
                b"{}".to_vec(),
                Duration::ZERO,
            ),
            4 => (
                200,
                "application/json".into(),
                b"not-json".to_vec(),
                Duration::ZERO,
            ),
            _ => (
                401,
                "application/json".into(),
                b"{}".to_vec(),
                Duration::ZERO,
            ),
        }
    });
    let (_dir, service) = service();
    let (pid, _, rev) = create_provider(
        &service,
        json!({
            "name": "本机生图桩",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": format!("{}/v1", stub.base_url),
            "key_requirement": "optional",
            "api_key": "local-image-key",
        }),
    );

    let (status, body) = post_slot(&service, "draw_image", probe_body(&pid, "probe-img"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["mode"], "account_only");
    assert_eq!(body["result"]["in_catalog"], true);
    assert!(body["result"]["warning"].is_null(), "{body}");
    assert_eq!(
        body["result"]["message"],
        "账号检查通过，所选模型在可用列表中（生图不自动出测试图，避免产生费用）"
    );

    let (status, body) = post_slot(
        &service,
        "draw_image",
        json!({"provider_id": pid, "model_id": "probe-img", "for_edit": true}),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["in_catalog"], true);
    assert_eq!(body["result"]["mode"], "account_only");

    mode.store(1, Ordering::SeqCst);
    let (status, body) = post_slot(&service, "draw_image", probe_body(&pid, "probe-img"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["in_catalog"], false);
    assert_eq!(body["result"]["http_status"], 200);
    assert_eq!(
        body["result"]["message"],
        "账号检查通过（生图不自动出测试图，避免产生费用）"
    );
    assert_eq!(
        body["result"]["warning"],
        "未在远端模型列表中找到该模型，可在画板直接生成验证"
    );

    mode.store(1, Ordering::SeqCst);
    let (status, upserted) = service.dispatch_json(
        "PUT",
        &format!("/api/ai/providers/{pid}/models/saved-typo"),
        &json!({"expected_registry_revision": rev}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{upserted}");
    let saved = anchor(&service);
    let (status, body) = post_slot(&service, "draw_image", probe_body(&pid, "saved-typo"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["result"]["in_catalog"], false,
        "已保存的拼错模型不能算在远端列表里"
    );
    assert!(body["result"]["in_builtin_preset"].is_null(), "{body}");
    assert_eq!(
        body["result"]["warning"],
        "未在远端模型列表中找到该模型，可在画板直接生成验证"
    );
    assert_eq!(anchor(&service), saved);

    mode.store(2, Ordering::SeqCst);
    let (status, body) = post_slot(&service, "draw_image", probe_body(&pid, "probe-img"));
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["detail"]["error_code"], "slot_test_failed");
    assert_eq!(
        body["result"],
        "该服务商不提供模型列表接口（HTTP 404），无法通过免费检查确认账号，请直接在画板生成验证"
    );
    assert!(
        !body["result"].as_str().unwrap().contains("账号检查通过"),
        "{body}"
    );

    mode.store(4, Ordering::SeqCst);
    let (status, body) = post_slot(&service, "draw_image", probe_body(&pid, "probe-img"));
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["result"], "响应不是有效 JSON");
    assert!(
        !body["result"].as_str().unwrap().contains("HTTP 200"),
        "{body}"
    );

    mode.store(3, Ordering::SeqCst);
    let (status, body) = post_slot(&service, "draw_image", probe_body(&pid, "probe-img"));
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["detail"]["error_code"], "slot_test_failed");
    assert!(
        body["result"].as_str().unwrap().contains("密钥无效"),
        "{body}"
    );
    assert_no_image_api(&stub);
    assert!(stub.captured().iter().all(|req| req.method == "GET"));
}

#[test]
fn dashscope_image_probe_uses_preset_and_rejects_bad_edit() {
    let mode = Arc::new(AtomicU16::new(0));
    let mode_for_stub = Arc::clone(&mode);
    let stub = StubHttpServer::start(move |req| {
        assert_eq!(req.method, "GET");
        assert!(
            req.path.ends_with("/compatible-mode/v1/models"),
            "{}",
            req.path
        );
        assert!(!is_image_api(&req.path), "{}", req.path);
        if mode_for_stub.load(Ordering::SeqCst) == 0 {
            (
                200,
                "application/json".into(),
                json!({"data": [{"id": "qwen-plus"}]})
                    .to_string()
                    .into_bytes(),
                Duration::ZERO,
            )
        } else {
            (
                404,
                "application/json".into(),
                b"{}".to_vec(),
                Duration::ZERO,
            )
        }
    });
    let (_dir, service) = service();
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "百炼生图桩",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "required",
            "api_key": "sk-dash-image",
        }),
    );
    let (status, body) = post_slot(
        &service,
        "draw_image",
        json!({
            "provider_id": pid,
            "model_id": "qwen-image-2.0-pro",
            "for_edit": true,
        }),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["mode"], "account_only");
    assert_eq!(body["result"]["in_catalog"], false);
    assert_eq!(body["result"]["in_builtin_preset"], true);
    assert_eq!(body["result"]["http_status"], 200);
    assert_eq!(body["result"]["message"], "账号检查通过");
    assert_eq!(
        body["result"]["warning"],
        "该模型为内置官方预设（未出现在兼容列表接口中），可在画板直接生成验证"
    );
    assert!(
        !body["result"]["warning"]
            .as_str()
            .unwrap()
            .contains("账号检查通过"),
        "{body}"
    );
    assert_eq!(stub.captured().len(), 1);

    let (status, body) = post_slot(
        &service,
        "draw_image",
        json!({
            "provider_id": pid,
            "model_id": "z-image-turbo",
            "for_edit": true,
        }),
    );
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["detail"]["error_code"], "invalid_input");
    assert_eq!(stub.captured().len(), 1, "改图模型不合法时不得发网");

    let (status, body) = post_slot(&service, "draw_image", probe_body(&pid, "custom-sketch"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["in_catalog"], false);
    assert!(body["result"]["in_builtin_preset"].is_null(), "{body}");
    assert_eq!(
        body["result"]["warning"],
        "未在远端模型列表中找到该模型，可在画板直接生成验证"
    );
    assert_eq!(stub.captured().len(), 2);

    mode.store(1, Ordering::SeqCst);
    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&pid, "qwen-image-2.0-pro"),
    );
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["detail"]["error_code"], "slot_test_failed");
    assert_eq!(
        body["result"],
        "该服务商不提供模型列表接口（HTTP 404），无法通过免费检查确认账号，请直接在画板生成验证"
    );
    assert_eq!(stub.captured().len(), 3);
    assert_no_image_api(&stub);
}

#[test]
fn magpie_image_probe_merges_kind_image_list() {
    let mode = Arc::new(AtomicU16::new(0));
    let mode_for_stub = Arc::clone(&mode);
    let stub = StubHttpServer::start(move |req| {
        assert_eq!(req.method, "GET");
        assert!(req.header("authorization").is_some(), "{req:?}");
        assert!(!is_image_api(&req.path), "{}", req.path);
        if req.path.contains("kind=image") {
            return if mode_for_stub.load(Ordering::SeqCst) == 0 {
                (
                    200,
                    "application/json".into(),
                    json!({"data": [{"id": "magpie-image-only"}]})
                        .to_string()
                        .into_bytes(),
                    Duration::ZERO,
                )
            } else {
                (
                    500,
                    "application/json".into(),
                    b"{}".to_vec(),
                    Duration::ZERO,
                )
            };
        }
        assert!(
            req.path
                .split('?')
                .next()
                .unwrap_or(&req.path)
                .ends_with("/models"),
            "{}",
            req.path
        );
        (
            200,
            "application/json".into(),
            json!({"data": [{"id": "chat-only"}]})
                .to_string()
                .into_bytes(),
            Duration::ZERO,
        )
    });
    let (_dir, service) = service();
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "Magpie 生图桩",
            "protocol": "local_gateway",
            "gateway_preset": "magpie",
            "enabled": true,
            "base_url": format!("{}/v1", stub.base_url),
            "key_requirement": "optional",
            "api_key": "magpie-image-key",
        }),
    );

    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&pid, "magpie-image-only"),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["in_catalog"], true, "{body}");
    assert!(body["result"]["warning"].is_null(), "{body}");
    let hit = stub.captured();
    assert_eq!(hit.len(), 2, "{hit:?}");
    assert!(!hit[0].path.contains("kind=image"), "{}", hit[0].path);
    assert!(hit[1].path.contains("kind=image"), "{}", hit[1].path);

    mode.store(1, Ordering::SeqCst);
    let before = stub.captured().len();
    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&pid, "magpie-image-only"),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["ok"], true, "{body}");
    assert_eq!(body["result"]["in_catalog"], false, "{body}");
    assert!(body["result"]["in_builtin_preset"].is_null(), "{body}");
    assert_eq!(
        body["result"]["warning"],
        "无法确认模型是否在远端生图列表中，可在画板直接生成验证"
    );
    let missed = stub.captured().into_iter().skip(before).collect::<Vec<_>>();
    assert_eq!(missed.len(), 2, "{missed:?}");
    assert!(!missed[0].path.contains("kind=image"), "{}", missed[0].path);
    assert!(missed[1].path.contains("kind=image"), "{}", missed[1].path);
    assert_no_image_api(&stub);
}

#[test]
fn compat_image_probe_follows_has_more_to_page_two() {
    let fail_dashscope_page_two = Arc::new(AtomicU16::new(0));
    let fail_for_stub = Arc::clone(&fail_dashscope_page_two);
    let stub = StubHttpServer::start(move |req| {
        assert_eq!(req.method, "GET");
        assert!(req.header("authorization").is_some(), "{req:?}");
        assert!(!is_image_api(&req.path), "{}", req.path);
        let path = req.path.as_str();
        if path.contains("after=page-1-last") {
            if path.contains("compatible-mode") && fail_for_stub.load(Ordering::SeqCst) == 1 {
                return (
                    500,
                    "application/json".into(),
                    b"{}".to_vec(),
                    Duration::ZERO,
                );
            }
            return (
                200,
                "application/json".into(),
                json!({"data": [{"id": "image-on-page-2"}], "has_more": false})
                    .to_string()
                    .into_bytes(),
                Duration::ZERO,
            );
        }
        assert!(
            path.split('?').next().unwrap_or(path).ends_with("/models"),
            "{path}"
        );
        (
            200,
            "application/json".into(),
            json!({
                "data": [{"id": "chat-on-page-1"}],
                "has_more": true,
                "last_id": "page-1-last"
            })
            .to_string()
            .into_bytes(),
            Duration::ZERO,
        )
    });
    let (_dir, service) = service();
    let (compat_id, _, _) = create_provider(
        &service,
        json!({
            "name": "兼容生图翻页",
            "protocol": "openai_compat",
            "enabled": true,
            "base_url": format!("{}/v1", stub.base_url),
            "key_requirement": "required",
            "api_key": "sk-compat-image",
        }),
    );
    let (dash_id, _, _) = create_provider(
        &service,
        json!({
            "name": "百炼生图翻页",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "required",
            "api_key": "sk-dash-page",
        }),
    );

    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&compat_id, "image-on-page-2"),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["in_catalog"], true, "{body}");
    assert!(body["result"]["warning"].is_null(), "{body}");
    let compat_reqs = stub.captured();
    assert_eq!(compat_reqs.len(), 2, "{compat_reqs:?}");
    assert!(
        compat_reqs[1].path.contains("after=page-1-last"),
        "{}",
        compat_reqs[1].path
    );
    assert!(
        !compat_reqs[1].path.contains("compatible-mode"),
        "{}",
        compat_reqs[1].path
    );

    let before_dash = stub.captured().len();
    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&dash_id, "image-on-page-2"),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["in_catalog"], true, "{body}");
    let dash_reqs = stub
        .captured()
        .into_iter()
        .skip(before_dash)
        .collect::<Vec<_>>();
    assert_eq!(dash_reqs.len(), 2, "{dash_reqs:?}");
    assert!(
        dash_reqs[0].path.contains("/compatible-mode/v1/models"),
        "{}",
        dash_reqs[0].path
    );
    assert!(
        dash_reqs[1].path.contains("after=page-1-last"),
        "{}",
        dash_reqs[1].path
    );

    fail_dashscope_page_two.store(1, Ordering::SeqCst);
    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&dash_id, "image-on-page-2"),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["ok"], true, "{body}");
    assert_eq!(body["result"]["in_catalog"], false, "{body}");
    assert_eq!(
        body["result"]["warning"],
        "无法确认模型是否在远端生图列表中，可在画板直接生成验证"
    );
    assert_no_image_api(&stub);
}

#[test]
fn voice_slots_and_route_guards_do_not_send() {
    let stub = StubHttpServer::start(|_| {
        (
            500,
            "text/plain".into(),
            b"should not send".to_vec(),
            Duration::ZERO,
        )
    });
    let (_dir, service) = service();
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "不该被叫到",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": format!("{}/v1", stub.base_url),
            "key_requirement": "optional",
        }),
    );
    for slot in ["voice_llm", "voice_vision", "voice_asr", "voice_tts"] {
        let (status, body) = post_slot(
            &service,
            slot,
            json!({"provider_id": pid, "model_id": "any-model", "for_edit": true}),
        );
        assert_eq!(status, 400, "{slot}: {body}");
        assert_eq!(body["detail"]["error_code"], "invalid_input");
        assert!(
            body["result"].as_str().unwrap().contains("只有生图槽位"),
            "{body}"
        );
    }
    assert!(stub.captured().is_empty(), "{:?}", stub.captured());

    let hold_a = service.ai_probe_permits.try_acquire().expect("permit");
    let hold_b = service.ai_probe_permits.try_acquire().expect("permit");
    let (status, body) = post_slot(&service, "voice_llm", probe_body(&pid, "any-model"));
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["detail"]["error_code"], "voice_probe_unavailable");
    assert!(
        body["result"]
            .as_str()
            .unwrap()
            .contains("未挂载语音测试模块"),
        "{body}"
    );
    let (status, body) = post_slot(&service, "draw_text", probe_body(&pid, "any-model"));
    assert_eq!(status, 429, "{body}");
    assert_eq!(body["detail"]["error_code"], "ai_probe_busy");
    drop(hold_a);
    drop(hold_b);
    assert!(stub.captured().is_empty(), "{:?}", stub.captured());

    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/slots/draw_text/test",
        &probe_body(&pid, "any-model"),
        CallerContext::Loopback,
    );
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["detail"]["error_code"], "desktop_session_required");

    let (status, body) =
        service.dispatch_json("GET", "/api/ai/slots/draw_text/test", &Value::Null, DESKTOP);
    assert_eq!(status, 405, "{body}");
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/slots/not_a_slot/test",
        &probe_body(&pid, "m"),
        DESKTOP,
    );
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["detail"]["error_code"], "invalid_input");
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/slots//test",
        &probe_body(&pid, "m"),
        DESKTOP,
    );
    assert_eq!(status, 404, "{body}");
    let (status, body) = post_slot(
        &service,
        "draw_text",
        json!({"provider_id": pid, "model_id": "m", "for_edit": true}),
    );
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["detail"]["error_code"], "invalid_input");
    let (status, body) = post_slot(
        &service,
        "draw_text",
        json!({"provider_id": pid, "model_id": "m", "unknown": 1}),
    );
    assert_eq!(status, 400, "{body}");
    assert!(stub.captured().is_empty(), "{:?}", stub.captured());
}

struct RecordingVoiceProbe {
    seen: Mutex<Vec<laser_runtime::provider_registry::VoiceSlotProbeRequest>>,
    audio: Option<String>,
}

impl laser_runtime::provider_registry::VoiceSlotProbeRunner for RecordingVoiceProbe {
    fn run(
        &self,
        request: laser_runtime::provider_registry::VoiceSlotProbeRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        laser_runtime::provider_registry::VoiceSlotProbeResult,
                        laser_runtime::provider_registry::VoiceSlotProbeError,
                    >,
                > + Send,
        >,
    > {
        let audio = self.audio.clone();
        let slot = request.slot;
        self.seen.lock().expect("seen").push(request);
        Box::pin(async move {
            Ok(laser_runtime::provider_registry::VoiceSlotProbeResult {
                http_status: Some(200),
                elapsed_ms: 4,
                message: "模型可用".into(),
                warning: None,
                audio_data_url: if slot == moss_ai_protocol::registry::ModelSlotKind::VoiceTts {
                    audio
                } else {
                    None
                },
                stages: None,
            })
        })
    }
}

#[test]
fn voice_slot_probe_runner_receives_checked_inputs_and_blocks_bad_requests() {
    use moss_ai_protocol::registry::ModelSlotKind;

    let stub = StubHttpServer::start(|_| {
        (
            500,
            "text/plain".into(),
            b"should not send".to_vec(),
            Duration::ZERO,
        )
    });
    let (_dir, service) = service();
    let recorder = Arc::new(RecordingVoiceProbe {
        seen: Mutex::new(Vec::new()),
        audio: Some("data:audio/wav;base64,UklGRgAAAA==".into()),
    });
    service.set_voice_slot_probe_runner(recorder.clone());
    let (local_id, _, _) = create_provider(
        &service,
        json!({
            "name": "本机语音",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": format!("{}/v1", stub.base_url),
            "key_requirement": "optional",
        }),
    );
    let cases = [
        ("voice_llm", "probe-llm", "/chat/completions"),
        ("voice_vision", "probe-vision", "/chat/completions"),
        ("voice_asr", "probe-asr", "/audio/transcriptions"),
        ("voice_tts", "probe-tts", "/audio/speech"),
    ];
    for (slot, model, suffix) in cases {
        let (status, body) = post_slot(&service, slot, probe_body(&local_id, model));
        assert_eq!(status, 200, "{slot}: {body}");
        assert_eq!(body["result"]["ok"], true, "{body}");
        assert_eq!(body["result"]["mode"], "model_probe", "{body}");
        assert_eq!(body["result"]["message"], "模型可用", "{body}");
        assert!(body["result"]["warning"].is_null(), "{body}");
        if slot == "voice_tts" {
            assert_eq!(
                body["result"]["audio_data_url"], "data:audio/wav;base64,UklGRgAAAA==",
                "{body}"
            );
        } else {
            assert!(body["result"].get("audio_data_url").is_none(), "{body}");
        }
        let seen = recorder.seen.lock().expect("seen");
        let last = seen.last().expect(slot);
        assert_eq!(last.model_id, model);
        assert!(
            last.effective_url.ends_with(suffix),
            "{}",
            last.effective_url
        );
        assert_eq!(last.timeout, Duration::from_secs(30));
        assert_eq!(last.connect_timeout, Duration::from_secs(10));
        assert!(last.is_loopback);
        assert!(last.api_key.is_none(), "{slot}");
    }
    assert!(stub.captured().is_empty(), "{:?}", stub.captured());

    let (or_id, _, _) = create_provider(
        &service,
        json!({
            "name": "云端对话",
            "protocol": "openrouter",
            "enabled": true,
            "base_url": "https://openrouter.ai/api/v1",
            "key_requirement": "required",
            "api_key": "sk-or-voice-probe",
        }),
    );
    let before = recorder.seen.lock().expect("seen").len();
    let (status, body) = post_slot(
        &service,
        "voice_llm",
        probe_body(&or_id, "openai/gpt-4o-mini"),
    );
    assert_eq!(status, 200, "{body}");
    let seen = recorder.seen.lock().expect("seen");
    assert_eq!(seen.len(), before + 1);
    let last = seen.last().unwrap();
    assert_eq!(last.slot, ModelSlotKind::VoiceLlm);
    assert_eq!(last.timeout, Duration::from_secs(20));
    assert_eq!(last.connect_timeout, Duration::from_secs(10));
    assert!(!last.is_loopback);
    assert_eq!(last.api_key.as_deref(), Some("sk-or-voice-probe"));
    drop(seen);

    let (dash_id, _, _) = create_provider(
        &service,
        json!({
            "name": "百炼朗读",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": "https://dashscope.aliyuncs.com",
            "key_requirement": "required",
            "api_key": "sk-dash-voice-probe",
        }),
    );
    let (status, body) = post_slot(
        &service,
        "voice_tts",
        probe_body(&dash_id, "qwen3-tts-flash"),
    );
    assert_eq!(status, 200, "{body}");
    let seen = recorder.seen.lock().expect("seen");
    let last = seen.last().unwrap();
    assert_eq!(last.slot, ModelSlotKind::VoiceTts);
    assert_eq!(last.timeout, Duration::from_secs(20));
    assert!(!last.is_loopback);
    drop(seen);

    let (clone_id, _, _) = create_provider(
        &service,
        json!({
            "name": "克隆",
            "protocol": "gpt_sovits",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "optional",
        }),
    );
    let (status, body) = post_slot(
        &service,
        "voice_tts",
        json!({
            "provider_id": clone_id,
            "model_id": "gpt-sovits",
            "extras": {"voice": "speaker.wav", "speed": 1.25, "prompt_text": "原话"}
        }),
    );
    assert_eq!(status, 200, "{body}");
    let seen = recorder.seen.lock().expect("seen");
    let last = seen.last().unwrap();
    assert_eq!(last.timeout, Duration::from_secs(30));
    assert_eq!(last.extras.voice.as_deref(), Some("speaker.wav"));
    assert_eq!(last.extras.speed, Some(1.25));
    assert_eq!(last.extras.prompt_text.as_deref(), Some("原话"));
    let blocked_at = seen.len();
    drop(seen);

    let (plan_id, _, _) = create_provider(
        &service,
        json!({
            "name": "套餐密钥",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "required",
            "api_key": "sk-sp-plan-must-not-leak",
        }),
    );
    let (status, body) = post_slot(
        &service,
        "voice_tts",
        probe_body(&plan_id, "qwen3-tts-flash"),
    );
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["detail"]["error_code"], "invalid_input");
    assert!(
        body["result"].as_str().unwrap().contains("套餐密钥"),
        "{body}"
    );
    assert!(
        !body["result"]
            .as_str()
            .unwrap()
            .contains("sk-sp-plan-must-not-leak")
    );

    let (cloud_id, _, _) = create_provider(
        &service,
        json!({
            "name": "官方兼容",
            "protocol": "openai_compat",
            "enabled": true,
            "base_url": "https://api.openai.com/v1",
            "key_requirement": "required",
            "api_key": "sk-openai-voice",
        }),
    );
    for model in ["qwen3-asr-flash-realtime", "paraformer-filetrans-v2"] {
        let (status, body) = post_slot(&service, "voice_asr", probe_body(&cloud_id, model));
        assert_eq!(status, 400, "{model}: {body}");
        assert_eq!(body["detail"]["error_code"], "invalid_input");
    }
    let (status, body) = post_slot(
        &service,
        "voice_tts",
        json!({
            "provider_id": local_id,
            "model_id": "probe-tts",
            "extras": {"speed": 3.0}
        }),
    );
    assert_eq!(status, 400, "{body}");
    assert!(body["result"].as_str().unwrap().contains("语速"), "{body}");
    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/slots/voice_llm/test",
        &probe_body(&local_id, "probe-llm"),
        CallerContext::Loopback,
    );
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["detail"]["error_code"], "desktop_session_required");
    assert_eq!(recorder.seen.lock().expect("seen").len(), blocked_at);
    assert!(stub.captured().is_empty(), "{:?}", stub.captured());
}

#[test]
fn probe_io_copy_separates_connect_and_request_timeout() {
    use crate::draw_ai_cloud::async_upstream::{
        async_probe_get_with_client, build_async_pinned_client, describe_probe_io,
        probe_connect_timeout,
    };
    use moss_ai_protocol::registry::{AuthHeaderScheme, ImageApiDialect, ProviderProtocolFamily};

    assert_eq!(
        describe_probe_io(true, true, 20),
        "10 秒内连不上服务器（请检查网络、代理或端口）"
    );
    assert_eq!(
        describe_probe_io(true, false, 20),
        "无法连接到目标地址（请检查服务是否启动、端口和网络）"
    );
    assert_eq!(
        describe_probe_io(false, true, 20),
        "已发出请求，20 秒内没有结果"
    );
    assert_eq!(
        describe_probe_io(true, true, 8),
        "6 秒内连不上服务器（请检查网络、代理或端口）"
    );
    assert_eq!(
        describe_probe_io(true, true, 10),
        "8 秒内连不上服务器（请检查网络、代理或端口）"
    );
    assert_eq!(
        describe_probe_io(true, true, 30),
        "10 秒内连不上服务器（请检查网络、代理或端口）"
    );
    assert_eq!(
        probe_connect_timeout(Duration::from_secs(10)),
        Duration::from_secs(8)
    );
    assert_eq!(
        probe_connect_timeout(Duration::from_secs(20)),
        Duration::from_secs(10)
    );
    assert_eq!(
        probe_connect_timeout(Duration::from_secs(30)),
        Duration::from_secs(10)
    );
    assert_eq!(
        probe_connect_timeout(Duration::from_secs(3)),
        Duration::from_secs(1)
    );

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let message = rt.block_on(async {
        let url = "http://127.0.0.1:1/";
        let deadline = Instant::now() + Duration::from_secs(2);
        let client = build_async_pinned_client(url, deadline, 2, true)
            .await
            .expect("client");
        async_probe_get_with_client(
            &client,
            url,
            AuthHeaderScheme::None,
            None,
            deadline,
            2,
            1024,
        )
        .await
        .expect_err("port 1 必须失败")
        .1
    });
    assert!(
        !message.contains("已发出请求"),
        "建连失败不得说成请求已发出: {message}"
    );
    assert!(
        message.contains("无法连接到目标地址") || message.contains("连不上服务器"),
        "{message}"
    );

    let stub = StubHttpServer::start(|_| {
        (
            200,
            "application/json".into(),
            chat_ok("OK"),
            Duration::from_secs(3),
        )
    });
    let base = format!("{}/v1", stub.base_url);
    let err = rt.block_on(async {
        let target = crate::draw_ai_cloud::async_upstream::AsyncDrawTarget {
            protocol: ProviderProtocolFamily::LocalGateway,
            base_url: base,
            api_key: Some("hang-key".into()),
            strict_local_gateway: true,
            model: "probe-hang".into(),
            image_dialect: ImageApiDialect::Auto,
            model_prefers_chat_image: false,
            credential_fingerprint: 1,
            verified_scope: None,
            forbid_ports: Vec::new(),
            timeout_secs: 1,
            poll_interval_override_ms: None,
        };
        crate::draw_ai_cloud::text::probe_draw_text_model(
            &target,
            Instant::now() + Duration::from_secs(1),
        )
        .await
        .expect_err("挂起的桩必须超时")
    });
    assert_eq!(err.message, "已发出请求，1 秒内没有结果");
    assert_eq!(stub.captured().len(), 1, "{:?}", stub.captured());
    let req = &stub.captured()[0];
    assert_eq!(req.method, "POST");
    assert!(req.path.contains("chat/completions"), "{}", req.path);
    let payload = json_of(req);
    assert_eq!(payload["max_tokens"], 512);
    assert_eq!(payload["messages"][0]["content"], "请只回复 OK");

    let daily = rt.block_on(async {
        let target = crate::draw_ai_cloud::async_upstream::AsyncDrawTarget {
            protocol: ProviderProtocolFamily::LocalGateway,
            base_url: format!("{}/v1", stub.base_url),
            api_key: Some("hang-key".into()),
            strict_local_gateway: true,
            model: "probe-hang".into(),
            image_dialect: ImageApiDialect::Auto,
            model_prefers_chat_image: false,
            credential_fingerprint: 1,
            verified_scope: None,
            forbid_ports: Vec::new(),
            timeout_secs: 1,
            poll_interval_override_ms: None,
        };
        let url = format!("{}/chat/completions", target.base_url);
        crate::draw_ai_cloud::async_upstream::post_json_async(
            &target,
            &url,
            &json!({"model": "probe-hang"}),
            1024,
            Instant::now() + Duration::from_secs(1),
        )
        .await
        .expect_err("日常路径挂起也必须超时")
        .into_draw_error()
    });
    assert_eq!(
        daily.code,
        laser_contracts::draw_ai::DrawAiErrorCode::DrawAiUpstreamTimeout
    );
    assert_eq!(daily.message, "AI 服务超过 1 秒没有返回结果，请重试");
}

fn path_only(path: &str) -> &str {
    path.split('?').next().unwrap_or(path)
}

fn fat_json(min_bytes: usize) -> Vec<u8> {
    let pad = "a".repeat(min_bytes);
    json!({"data": [{"id": "black-forest-labs/flux-schnell"}, {"id": pad}]})
        .to_string()
        .into_bytes()
}

#[test]
fn openrouter_large_catalog_and_key_then_image_models() {
    let mode = Arc::new(AtomicU16::new(0));
    let mode_for_stub = Arc::clone(&mode);
    let fat = fat_json(700 * 1024);
    assert!(fat.len() > 512 * 1024, "{}", fat.len());
    let fat_for_stub = fat.clone();
    let stub = StubHttpServer::start(move |req| {
        let path = path_only(&req.path);
        assert_eq!(req.method, "GET");
        assert!(req.header("authorization").is_some(), "{req:?}");
        assert!(req.header("x-goog-api-key").is_none(), "{req:?}");
        if path.ends_with("/key") {
            let status = if mode_for_stub.load(Ordering::SeqCst) == 1 {
                401
            } else {
                200
            };
            let mut body = json!({"data": {"label": "ok", "pad": "a"}}).to_string();
            if mode_for_stub.load(Ordering::SeqCst) == 0 {
                body = String::from_utf8(fat_for_stub.clone()).unwrap();
            }
            return (
                status,
                "application/json".into(),
                body.into_bytes(),
                Duration::ZERO,
            );
        }
        if path.ends_with("/images/models") {
            let status = if mode_for_stub.load(Ordering::SeqCst) == 2 {
                404
            } else {
                200
            };
            let body = if mode_for_stub.load(Ordering::SeqCst) == 3 {
                json!({"data": [{"id": "other-model"}]})
                    .to_string()
                    .into_bytes()
            } else {
                fat_for_stub.clone()
            };
            return (status, "application/json".into(), body, Duration::ZERO);
        }
        if path.ends_with("/models") {
            return (
                200,
                "application/json".into(),
                json!({"data": [{"id": "black-forest-labs/flux-schnell"}]})
                    .to_string()
                    .into_bytes(),
                Duration::ZERO,
            );
        }
        (
            500,
            "text/plain".into(),
            b"unexpected".to_vec(),
            Duration::ZERO,
        )
    });
    let (_dir, service) = service();
    let base = format!("{}/api/v1", stub.base_url);
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "OpenRouter 生图桩",
            "protocol": "openrouter",
            "enabled": true,
            "base_url": base,
            "key_requirement": "required",
            "api_key": "sk-or-image-probe",
        }),
    );

    let (status, body) = service.dispatch_json(
        "POST",
        "/api/ai/providers/test",
        &json!({"provider_id": pid}),
        DESKTOP,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["message"], "账号检查通过，未测试具体模型");
    assert!(
        stub.captured()
            .iter()
            .all(|req| path_only(&req.path).ends_with("/key"))
    );

    let before_slot = stub.captured().len();
    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&pid, "black-forest-labs/flux-schnell"),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["in_catalog"], true);
    assert!(body["result"]["warning"].is_null(), "{body}");
    let slot_reqs = stub
        .captured()
        .into_iter()
        .skip(before_slot)
        .collect::<Vec<_>>();
    assert!(
        path_only(&slot_reqs[0].path).ends_with("/key"),
        "{:?}",
        slot_reqs[0].path
    );
    assert!(
        path_only(&slot_reqs[1].path).ends_with("/images/models"),
        "{:?}",
        slot_reqs[1].path
    );
    assert!(
        slot_reqs
            .iter()
            .all(|req| !path_only(&req.path).ends_with("/models")
                || path_only(&req.path).ends_with("/images/models")),
        "命中 /images/models 后不得再打 /models: {slot_reqs:?}"
    );
    assert_no_image_api(&stub);

    mode.store(3, Ordering::SeqCst);
    let before_miss = stub.captured().len();
    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&pid, "black-forest-labs/flux-schnell"),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["in_catalog"], false, "{body}");
    let miss_reqs = stub
        .captured()
        .into_iter()
        .skip(before_miss)
        .collect::<Vec<_>>();
    assert_eq!(miss_reqs.len(), 2, "{miss_reqs:?}");
    assert!(path_only(&miss_reqs[1].path).ends_with("/images/models"));

    mode.store(2, Ordering::SeqCst);
    let before_fallback = stub.captured().len();
    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&pid, "black-forest-labs/flux-schnell"),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["in_catalog"], true, "{body}");
    let fallback = stub
        .captured()
        .into_iter()
        .skip(before_fallback)
        .collect::<Vec<_>>();
    assert!(path_only(&fallback[0].path).ends_with("/key"));
    assert!(path_only(&fallback[1].path).ends_with("/images/models"));
    assert!(
        path_only(&fallback[2].path).ends_with("/models")
            && !path_only(&fallback[2].path).ends_with("/images/models"),
        "{:?}",
        fallback[2].path
    );

    mode.store(1, Ordering::SeqCst);
    let before_fake = stub.captured().len();
    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&pid, "black-forest-labs/flux-schnell"),
    );
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["detail"]["error_code"], "slot_test_failed");
    assert!(
        body["result"].as_str().unwrap().contains("密钥无效"),
        "{body}"
    );
    let fake_reqs = stub
        .captured()
        .into_iter()
        .skip(before_fake)
        .collect::<Vec<_>>();
    assert!(
        fake_reqs
            .iter()
            .all(|req| path_only(&req.path).ends_with("/key")),
        "假密钥不得靠列表 200 放行: {fake_reqs:?}"
    );
}

#[test]
fn gemini_image_probe_follows_next_page_token() {
    let stub = StubHttpServer::start(|req| {
        assert_eq!(req.method, "GET");
        assert_eq!(req.header("x-goog-api-key"), Some("gem-page-key"));
        assert!(req.header("authorization").is_none());
        let body = if req.path.contains("pageToken=page-2") {
            json!({"models": [{"name": "models/gemini-page-2-image"}]})
        } else {
            json!({
                "models": [{"name": "models/gemini-other"}],
                "nextPageToken": "page-2"
            })
        };
        (
            200,
            "application/json".into(),
            body.to_string().into_bytes(),
            Duration::ZERO,
        )
    });
    let (_dir, service) = service();
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "Gemini 翻页桩",
            "protocol": "gemini_native",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "required",
            "api_key": "gem-page-key",
        }),
    );
    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&pid, "gemini-page-2-image"),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["in_catalog"], true, "{body}");
    assert_eq!(stub.captured().len(), 2, "{:?}", stub.captured());
    assert!(stub.captured()[1].path.contains("pageToken=page-2"));
    assert_no_image_api(&stub);
}

#[test]
fn gemini_image_probe_second_page_failure_stays_unconfirmed() {
    let fail_page_two = Arc::new(AtomicU16::new(0));
    let fail_flag = Arc::clone(&fail_page_two);
    let stub = StubHttpServer::start(move |req| {
        if req.path.contains("pageToken=page-2") && fail_flag.load(Ordering::SeqCst) == 1 {
            return (
                500,
                "application/json".into(),
                b"{}".to_vec(),
                Duration::ZERO,
            );
        }
        let body = if req.path.contains("pageToken=page-2") {
            json!({"models": [{"name": "models/gemini-page-2-image"}]})
        } else {
            json!({
                "models": [{"name": "models/gemini-other"}],
                "nextPageToken": "page-2"
            })
        };
        (
            200,
            "application/json".into(),
            body.to_string().into_bytes(),
            Duration::ZERO,
        )
    });
    let (_dir, service) = service();
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "Gemini 第二页失败",
            "protocol": "gemini_native",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "required",
            "api_key": "gem-page-key",
        }),
    );
    fail_page_two.store(1, Ordering::SeqCst);
    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&pid, "gemini-page-2-image"),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["ok"], true, "{body}");
    assert_eq!(body["result"]["in_catalog"], false, "{body}");
    assert_eq!(
        body["result"]["warning"],
        "无法确认模型是否在远端生图列表中，可在画板直接生成验证"
    );
    assert_no_image_api(&stub);
}

#[test]
fn gemini_text_probe_treats_thoughts_without_parts_as_ok() {
    let stub = StubHttpServer::start(|req| {
        assert!(req.path.contains(":generateContent"), "{}", req.path);
        (
            200,
            "application/json".into(),
            json!({
                "candidates": [{
                    "finishReason": "MAX_TOKENS",
                    "content": {}
                }],
                "usageMetadata": {"thoughtsTokenCount": 512}
            })
            .to_string()
            .into_bytes(),
            Duration::ZERO,
        )
    });
    let (_dir, service) = service();
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "Gemini 思考占满",
            "protocol": "gemini_native",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "required",
            "api_key": "gem-think-key",
        }),
    );
    let (status, body) = post_slot(&service, "draw_text", probe_body(&pid, "gemini-think"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["ok"], true);
    assert_eq!(body["result"]["message"], "模型可用，但思考占满输出");
    assert_eq!(
        body["result"]["warning"],
        "通了，但思考占满输出（日常建议换轻量非思考模型）"
    );
    assert_eq!(stub.captured().len(), 1);
}

#[test]
fn gemini_text_probe_safety_with_thoughts_is_not_available() {
    let stub = StubHttpServer::start(|req| {
        assert!(req.path.contains(":generateContent"), "{}", req.path);
        (
            200,
            "application/json".into(),
            json!({
                "candidates": [{
                    "finishReason": "SAFETY",
                    "content": {}
                }],
                "usageMetadata": {"thoughtsTokenCount": 256}
            })
            .to_string()
            .into_bytes(),
            Duration::ZERO,
        )
    });
    let (_dir, service) = service();
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "Gemini 安全拦截",
            "protocol": "gemini_native",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "required",
            "api_key": "gem-safety-key",
        }),
    );
    let (status, body) = post_slot(&service, "draw_text", probe_body(&pid, "gemini-safety"));
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["success"], false, "{body}");
    assert_eq!(body["detail"]["error_code"], "slot_test_failed");
    let message = body["result"].as_str().unwrap();
    assert!(message.contains("安全策略"), "{message}");
    assert!(!message.contains("模型可用"), "{message}");
    assert!(!message.contains("思考占满"), "{message}");
    assert_eq!(stub.captured().len(), 1);
}

#[test]
fn dashscope_draw_image_rejects_token_plan_key_before_network() {
    let stub = StubHttpServer::start(|_| {
        (
            200,
            "application/json".into(),
            json!({"data": [{"id": "qwen-image-2.0-pro"}]})
                .to_string()
                .into_bytes(),
            Duration::ZERO,
        )
    });
    let (_dir, service) = service();
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "百炼套餐密钥",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": stub.base_url,
            "key_requirement": "required",
            "api_key": "sk-sp-plan-must-not-leak",
        }),
    );
    let (status, body) = post_slot(
        &service,
        "draw_image",
        probe_body(&pid, "qwen-image-2.0-pro"),
    );
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["detail"]["error_code"], "invalid_input");
    let message = body["result"].as_str().unwrap();
    assert!(message.contains("sk-sp-"), "{message}");
    assert!(message.contains("套餐密钥"), "{message}");
    assert!(!message.contains("sk-sp-plan-must-not-leak"), "{body}");
    assert!(stub.captured().is_empty(), "{:?}", stub.captured());
}

/// 只 `bind`、不 `listen` 的回环 TCP 口。内核不回 SYN-ACK，客户端会停在建连。
/// `192.0.2.1` 在透明代理上会先把握手做完，测不到 `connect_timeout`。
struct SilentTcpPort {
    #[cfg(unix)]
    _fd: std::os::fd::OwnedFd,
    port: u16,
}

impl SilentTcpPort {
    #[cfg(not(unix))]
    fn bind() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        Self { port }
    }

    #[cfg(unix)]
    fn bind() -> Self {
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
        #[repr(C)]
        struct SockAddrIn {
            sin_len: u8,
            sin_family: u8,
            sin_port: u16,
            sin_addr: [u8; 4],
            sin_zero: [u8; 8],
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd")))]
        #[repr(C)]
        struct SockAddrIn {
            sin_family: u16,
            sin_port: u16,
            sin_addr: [u8; 4],
            sin_zero: [u8; 8],
        }

        unsafe extern "C" {
            fn socket(domain: i32, typ: i32, protocol: i32) -> i32;
            fn bind(sockfd: i32, addr: *const SockAddrIn, addrlen: u32) -> i32;
            fn getsockname(sockfd: i32, addr: *mut SockAddrIn, addrlen: *mut u32) -> i32;
        }

        let addrlen = u32::try_from(std::mem::size_of::<SockAddrIn>()).unwrap();
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
        let mut addr = SockAddrIn {
            sin_len: u8::try_from(addrlen).unwrap(),
            sin_family: 2,
            sin_port: 0,
            sin_addr: [127, 0, 0, 1],
            sin_zero: [0; 8],
        };
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd")))]
        let mut addr = SockAddrIn {
            sin_family: 2,
            sin_port: 0,
            sin_addr: [127, 0, 0, 1],
            sin_zero: [0; 8],
        };
        // 系统调用只在测试里造一个不完成握手的端口，失败时直接把 errno 抛出来。
        let fd = unsafe { socket(2, 1, 0) };
        assert!(fd >= 0, "socket: {}", std::io::Error::last_os_error());
        let bound = unsafe { bind(fd, &addr, addrlen) };
        assert_eq!(bound, 0, "bind: {}", std::io::Error::last_os_error());
        let mut len = addrlen;
        let named = unsafe { getsockname(fd, &mut addr, &mut len) };
        assert_eq!(named, 0, "getsockname: {}", std::io::Error::last_os_error());
        let port = u16::from_be(addr.sin_port);
        assert_ne!(port, 0);
        Self {
            _fd: unsafe {
                use std::os::fd::FromRawFd as _;
                std::os::fd::OwnedFd::from_raw_fd(fd)
            },
            port,
        }
    }
}

#[test]
fn connect_blackhole_is_not_reported_as_request_sent() {
    use crate::draw_ai_cloud::async_upstream::{
        async_probe_get_with_client, build_async_pinned_client,
    };
    use moss_ai_protocol::registry::{AuthHeaderScheme, ImageApiDialect, ProviderProtocolFamily};

    let silent = SilentTcpPort::bind();
    let url = format!("http://127.0.0.1:{}/", silent.port);
    let daily_url = format!("http://127.0.0.1:{}/v1/chat/completions", silent.port);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let started = Instant::now();
    let message = rt.block_on(async {
        let deadline = Instant::now() + Duration::from_secs(3);
        let client = build_async_pinned_client(&url, deadline, 3, true)
            .await
            .expect("client");
        async_probe_get_with_client(
            &client,
            &url,
            AuthHeaderScheme::None,
            None,
            deadline,
            3,
            1024,
        )
        .await
        .expect_err("不握手的端口必须失败")
        .1
    });
    let elapsed = started.elapsed();
    assert!(
        !message.contains("已发出请求"),
        "建连失败不得说成请求已发出: {message} ({elapsed:?})"
    );
    assert!(
        message.contains("连不上服务器") || message.contains("无法连接到目标地址"),
        "{message}"
    );
    if message.contains("连不上服务器") {
        assert!(
            elapsed < Duration::from_millis(2500),
            "建连超时应先于 3 秒总时限: {elapsed:?} {message}"
        );
        assert!(message.contains('1'), "{message}");
    }

    let daily = rt.block_on(async {
        let target = crate::draw_ai_cloud::async_upstream::AsyncDrawTarget {
            protocol: ProviderProtocolFamily::OpenAiCompat,
            base_url: format!("http://127.0.0.1:{}/v1", silent.port),
            api_key: Some("daily-key".into()),
            strict_local_gateway: false,
            model: "daily".into(),
            image_dialect: ImageApiDialect::Auto,
            model_prefers_chat_image: false,
            credential_fingerprint: 1,
            verified_scope: None,
            forbid_ports: Vec::new(),
            timeout_secs: 3,
            poll_interval_override_ms: None,
        };
        crate::draw_ai_cloud::async_upstream::post_json_async(
            &target,
            &daily_url,
            &json!({"model": "daily"}),
            1024,
            Instant::now() + Duration::from_secs(3),
        )
        .await
        .expect_err("日常路径也连不上")
        .into_draw_error()
    });
    assert!(
        !daily.message.contains("已发出请求") && !daily.message.contains("连不上服务器"),
        "日常路径不得改用探针文案: {}",
        daily.message
    );
    if daily.message.contains("AI 服务超过") {
        assert_eq!(
            daily.code,
            laser_contracts::draw_ai::DrawAiErrorCode::DrawAiUpstreamTimeout
        );
        assert_eq!(daily.message, "AI 服务超过 3 秒没有返回结果，请重试");
    } else {
        assert_eq!(
            daily.code,
            laser_contracts::draw_ai::DrawAiErrorCode::DrawAiUpstreamFailed
        );
        assert!(
            daily.message.contains("无法连接到目标地址"),
            "{}",
            daily.message
        );
    }
}

#[test]
fn draw_text_tcp_disconnect_releases_probe_permit() {
    let stub = StubHttpServer::start(|_| {
        (
            200,
            "application/json".into(),
            chat_ok("OK"),
            Duration::from_secs(8),
        )
    });
    let (_dir, service) = service();
    let token = service.enable_desktop_session().expect("desktop session");
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "断连文本桩",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": format!("{}/v1", stub.base_url),
            "key_requirement": "optional",
            "api_key": "local-drop-key",
        }),
    );
    let service = Arc::new(service);
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let svc_serve = Arc::clone(&service);
    std::thread::spawn(move || {
        let _ = ApiService::serve(listener, svc_serve);
    });

    let payload = serde_json::to_string(&probe_body(&pid, "slow-text")).unwrap();
    let req = format!(
        "POST /api/ai/slots/draw_text/test HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nX-Moss-Desktop-Session: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let mut raw = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    raw.write_all(req.as_bytes()).unwrap();
    raw.flush().unwrap();
    let wait_enter = Instant::now();
    while service.ai_probe_permits.active_count() < 1 {
        assert!(
            wait_enter.elapsed() < Duration::from_secs(2),
            "draw_text 测试未进入探测许可"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(raw);
    let wait_release = Instant::now();
    while service.ai_probe_permits.active_count() != 0 {
        assert!(
            wait_release.elapsed() < Duration::from_millis(800),
            "TCP 断连后未释放 ai_probe_permits"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
    service.request_shutdown();
}

struct StatusVoiceProbe {
    code: AtomicU16,
}

impl laser_runtime::provider_registry::VoiceSlotProbeRunner for StatusVoiceProbe {
    fn run(
        &self,
        _request: laser_runtime::provider_registry::VoiceSlotProbeRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        laser_runtime::provider_registry::VoiceSlotProbeResult,
                        laser_runtime::provider_registry::VoiceSlotProbeError,
                    >,
                > + Send,
        >,
    > {
        let code = self.code.load(Ordering::SeqCst);
        Box::pin(async move {
            Err(
                laser_runtime::provider_registry::VoiceSlotProbeError::failed(format!(
                    "上游拒绝 {code}"
                ))
                .with_status(code),
            )
        })
    }
}

#[test]
fn voice_slot_failures_keep_http_status_in_detail() {
    let (_dir, service) = service();
    let status_probe = Arc::new(StatusVoiceProbe {
        code: AtomicU16::new(402),
    });
    service.set_voice_slot_probe_runner(status_probe.clone());
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "语音失败状态",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": "http://127.0.0.1:9/v1",
            "key_requirement": "optional",
        }),
    );
    for code in [402_u16, 404] {
        status_probe.code.store(code, Ordering::SeqCst);
        for slot in ["voice_llm", "voice_vision", "voice_asr", "voice_tts"] {
            let (status, body) = post_slot(&service, slot, probe_body(&pid, "probe-model"));
            assert_eq!(status, 502, "{slot} {code}: {body}");
            assert_eq!(body["detail"]["error_code"], "slot_test_failed", "{body}");
            assert_eq!(body["detail"]["http_status"], code, "{slot}: {body}");
            assert!(
                body["result"].as_str().unwrap().contains("上游拒绝"),
                "{body}"
            );
        }
    }
}

struct BlockingVoiceProbe {
    release: Arc<AtomicBool>,
}

impl laser_runtime::provider_registry::VoiceSlotProbeRunner for BlockingVoiceProbe {
    fn run(
        &self,
        _request: laser_runtime::provider_registry::VoiceSlotProbeRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        laser_runtime::provider_registry::VoiceSlotProbeResult,
                        laser_runtime::provider_registry::VoiceSlotProbeError,
                    >,
                > + Send,
        >,
    > {
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            // 睡在阻塞线程上，异步轮询线程保持可调度。若对话探针被改回
            // run_cancellable，断连信号才能被轮询到，本测试才会失败。
            tokio::task::spawn_blocking(move || {
                let started = Instant::now();
                while !release.load(Ordering::SeqCst) {
                    if started.elapsed() > Duration::from_secs(5) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            })
            .await
            .expect("阻塞语音探针任务异常结束");
            Ok(laser_runtime::provider_registry::VoiceSlotProbeResult {
                http_status: Some(200),
                elapsed_ms: 1,
                message: "模型可用".into(),
                warning: None,
                audio_data_url: None,
                stages: None,
            })
        })
    }
}

#[test]
fn voice_llm_tcp_disconnect_holds_probe_permit_until_the_probe_ends() {
    let (_dir, service) = service();
    let token = service.enable_desktop_session().expect("desktop session");
    let release = Arc::new(AtomicBool::new(false));
    service.set_voice_slot_probe_runner(Arc::new(BlockingVoiceProbe {
        release: Arc::clone(&release),
    }));
    let (pid, _, _) = create_provider(
        &service,
        json!({
            "name": "语音断连占额",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": "http://127.0.0.1:9/v1",
            "key_requirement": "optional",
        }),
    );
    let service = Arc::new(service);
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let svc_serve = Arc::clone(&service);
    std::thread::spawn(move || {
        let _ = ApiService::serve(listener, svc_serve);
    });

    let payload = serde_json::to_string(&probe_body(&pid, "blocking-llm")).unwrap();
    let req = format!(
        "POST /api/ai/slots/voice_llm/test HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nX-Moss-Desktop-Session: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let mut raw = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    raw.write_all(req.as_bytes()).unwrap();
    raw.flush().unwrap();
    let wait_enter = Instant::now();
    while service.ai_probe_permits.active_count() < 1 {
        assert!(
            wait_enter.elapsed() < Duration::from_secs(2),
            "voice_llm 测试未进入探测许可"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(raw);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(
        service.ai_probe_permits.active_count(),
        1,
        "断连后语音对话探针还在跑，名额不能提前还"
    );
    release.store(true, Ordering::SeqCst);
    let wait_release = Instant::now();
    while service.ai_probe_permits.active_count() != 0 {
        assert!(
            wait_release.elapsed() < Duration::from_secs(2),
            "语音探针结束后未释放 ai_probe_permits"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
    service.request_shutdown();
}
