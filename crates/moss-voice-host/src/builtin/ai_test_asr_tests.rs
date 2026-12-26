use super::*;
use base64::Engine as _;
use moss_ai_protocol::capability::ModelCapability;
use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

fn read_debug_token(runtime_dir: &std::path::Path) -> String {
    std::fs::read_to_string(runtime_dir.join(DEBUG_TOKEN_REL))
        .unwrap()
        .trim()
        .to_owned()
}

fn blocking_client() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
}

fn enable_debug(builtin: &BuiltinVoice, rt: &std::path::Path) -> (String, String) {
    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(rt);
    (format!("http://127.0.0.1:{port}"), token)
}

fn synthetic_wav_b64(sample_rate: u32, duration_ms: u32) -> String {
    let count = (sample_rate as usize * duration_ms as usize) / 1000;
    let samples: Vec<i16> = (0..count)
        .map(|i| {
            let phase = 2.0 * std::f32::consts::PI * 440.0 * (i as f32) / (sample_rate as f32);
            (phase.sin() * 6000.0) as i16
        })
        .collect();
    let wav = moss_voice_providers::wav::encode_wav(&samples, sample_rate);
    base64::engine::general_purpose::STANDARD.encode(wav)
}

struct CapturedHttpRequest {
    body: Vec<u8>,
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Option<CapturedHttpRequest> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut header_end = None;
    let mut content_len = 0usize;
    loop {
        let n = stream.read(&mut tmp).unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if header_end.is_none()
            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let head = String::from_utf8_lossy(&buf[..pos + 4]);
            for line in head.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse().unwrap_or(0);
                }
            }
        }
        if let Some(end) = header_end
            && buf.len() >= end + content_len
        {
            break;
        }
    }
    let end = header_end?;
    let body = buf[end..buf.len().min(end + content_len)].to_vec();
    Some(CapturedHttpRequest { body })
}

fn spawn_fake_asr_http_server(
    handler: impl Fn(CapturedHttpRequest, usize) -> (String, String, Vec<u8>) + Send + Sync + 'static,
) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = hits.clone();
    let handler = Arc::new(handler);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let Some(req) = read_http_request(&mut stream) else {
                continue;
            };
            let hit_no = hits_bg.fetch_add(1, Ordering::SeqCst) + 1;
            let (status_line, content_type, body) = handler(req, hit_no);
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    (format!("http://{addr}/v1"), hits)
}

fn register_manual_asr_model(
    host: &laser_host::HostApplication,
    provider_id: &str,
    model_id: &str,
) {
    use laser_runtime::provider_registry::{
        UpsertProviderModelInput, evaluate_registry_lifecycle, now_ms, upsert_provider_model,
    };
    let db = host.db.lock().unwrap();
    let rev = evaluate_registry_lifecycle(&db).unwrap().registry_revision;
    upsert_provider_model(
        &db,
        provider_id,
        model_id,
        UpsertProviderModelInput {
            display_name: Some(model_id.to_owned()),
            capability_overrides: Some(vec![ModelCapability::Asr]),
            expected_registry_revision: rev,
        },
        now_ms(),
    )
    .unwrap();
}

#[test]
fn asr_transcribe_enforces_auth_accept_cost_strict_fields_and_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let (fake_url, hits) = spawn_fake_asr_http_server(|_, _| {
        (
            "200 OK".into(),
            "application/json".into(),
            r#"{"text":"三毫米椴木"}"#.as_bytes().to_vec(),
        )
    });
    let (pid, _, _) = super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceAsr,
        ProviderProtocolFamily::LocalGateway,
        &fake_url,
        Some("sk-asr-gate-key-123456"),
        "whisper-1",
        SlotExtras::default(),
    );

    let (base, token) = enable_debug(&builtin, temp.path());
    let client = blocking_client();
    let wav_b64 = synthetic_wav_b64(16_000, 300);

    // 1. manifest 包含 /debug/v1/asr/transcribe 且 available=true, reserve=1
    let manifest: Value = client
        .get(format!("{base}/debug/v1/manifest"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let asr_entry = manifest["tests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["path"] == "/debug/v1/asr/transcribe")
        .expect("manifest 必须列出 /debug/v1/asr/transcribe");
    assert_eq!(asr_entry["available"], true);
    assert_eq!(asr_entry["reserve"], 1);

    // 2. 无令牌 -> 401 unauthorized, 0 外发 0 预扣
    let no_tok = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(no_tok.status(), 401);
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert_eq!(
        builtin.read_debug_quota_snapshot_for_token(&token).reserved,
        0
    );

    // 3. 无 accept_cost -> 403 cost_not_accepted, 0 外发 0 预扣
    let no_cost = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"audio_wav_base64": wav_b64}))
        .send()
        .unwrap();
    assert_eq!(no_cost.status(), 403);
    assert_eq!(
        no_cost.json::<Value>().unwrap()["error"],
        "cost_not_accepted"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert_eq!(
        builtin.read_debug_quota_snapshot_for_token(&token).reserved,
        0
    );

    // 4. 未知字段 -> 400 invalid_request; provider_id/model_id 只传一个 -> 400 invalid_request
    let extra_field = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true, "rogue": 1}))
        .send()
        .unwrap();
    assert_eq!(extra_field.status(), 400);
    assert_eq!(
        extra_field.json::<Value>().unwrap()["error"],
        "invalid_request"
    );

    let half_target = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true, "provider_id": pid}))
        .send()
        .unwrap();
    assert_eq!(half_target.status(), 400);
    assert_eq!(
        half_target.json::<Value>().unwrap()["error"],
        "invalid_request"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert_eq!(
        builtin.read_debug_quota_snapshot_for_token(&token).reserved,
        0
    );

    builtin.shutdown();
}

#[test]
fn asr_transcribe_validates_explicit_candidate_and_rejects_unregistered_model() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let (primary_url, primary_hits) = spawn_fake_asr_http_server(|_, _| {
        (
            "200 OK".into(),
            "application/json".into(),
            r#"{"text":"主模型输出"}"#.as_bytes().to_vec(),
        )
    });
    let (alt_url, alt_hits) = spawn_fake_asr_http_server(|_, _| {
        (
            "200 OK".into(),
            "application/json".into(),
            r#"{"text":"候选模型输出"}"#.as_bytes().to_vec(),
        )
    });

    let (primary_pid, _, _) = super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceAsr,
        ProviderProtocolFamily::LocalGateway,
        &primary_url,
        Some("sk-primary-asr-key"),
        "whisper-primary",
        SlotExtras::default(),
    );
    let (alt_pid, _, _) = super::super::registry_bridge::test_create_registry_provider(
        &host,
        "https://private-asr.example/test",
        ProviderProtocolFamily::LocalGateway,
        &alt_url,
        Some("sk-alt-asr-key"),
    );
    register_manual_asr_model(&host, &alt_pid, "whisper-alt");

    let (base, token) = enable_debug(&builtin, temp.path());
    let client = blocking_client();
    let wav_b64 = synthetic_wav_b64(16_000, 300);

    // 未登记模型 -> 404 model_not_found, 0 外发 0 预扣
    let bad = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "audio_wav_base64": wav_b64,
            "accept_cost": true,
            "provider_id": primary_pid,
            "model_id": "unregistered-ghost-model"
        }))
        .send()
        .unwrap();
    assert_eq!(bad.status(), 404);
    assert_eq!(bad.json::<Value>().unwrap()["error"], "model_not_found");
    assert_eq!(primary_hits.load(Ordering::SeqCst), 0);
    assert_eq!(alt_hits.load(Ordering::SeqCst), 0);
    assert_eq!(
        builtin.read_debug_quota_snapshot_for_token(&token).reserved,
        0
    );

    // 显式指定已登记的候选模型 -> 200 并准确路由到 alt_url
    let ok = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "audio_wav_base64": wav_b64,
            "accept_cost": true,
            "provider_id": alt_pid,
            "model_id": "whisper-alt"
        }))
        .send()
        .unwrap();
    assert_eq!(ok.status(), 200);
    let body: Value = ok.json().unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["text"], "候选模型输出");
    assert_eq!(body["provider_id"], alt_pid);
    assert_eq!(body["provider_name"], alt_pid);
    assert_eq!(body["model_id"], "whisper-alt");
    assert_eq!(body["source"], "local_gateway");
    assert_eq!(body["http_status"], 200);
    assert_eq!(body["quota"]["remaining"], 99);
    assert_eq!(primary_hits.load(Ordering::SeqCst), 0);
    assert_eq!(alt_hits.load(Ordering::SeqCst), 1);

    builtin.shutdown();
}

#[test]
fn asr_transcribe_matches_real_dialog_parity_handles_empty_text_and_never_retries_on_5xx() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 配置自定义热词，确保请求带上的热词与语言参数与真实对话同口径
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.custom_hotwords = vec!["翼宿激光".into(), "阳极氧化铝".into()];
        Ok(())
    })
    .unwrap();

    let captured_body = Arc::new(Mutex::new(Vec::<u8>::new()));
    let captured_bg = captured_body.clone();
    let mode = Arc::new(AtomicUsize::new(0)); // 0=ok, 1=empty, 2=502
    let mode_bg = mode.clone();
    let (fake_url, hits) = spawn_fake_asr_http_server(move |req, _| {
        *captured_bg.lock().unwrap() = req.body;
        match mode_bg.load(Ordering::SeqCst) {
            0 => (
                "200 OK".into(),
                "application/json".into(),
                r#"{"text":"翼宿激光刻阳极氧化铝"}"#.as_bytes().to_vec(),
            ),
            1 => (
                "200 OK".into(),
                "application/json".into(),
                br#"{"text":"   "}"#.to_vec(),
            ),
            _ => (
                "502 Bad Gateway".into(),
                "application/json".into(),
                br#"{"error":{"message":"upstream overloaded"}}"#.to_vec(),
            ),
        }
    });

    let (pid, scope, _) = super::super::registry_bridge::test_create_registry_provider(
        &host,
        "https://private-asr.example/test",
        ProviderProtocolFamily::LocalGateway,
        &fake_url,
        Some("sk-parity-test-key-0001"),
    );
    super::super::registry_bridge::test_bind_registry_slot(
        &host,
        ModelSlotKind::VoiceAsr,
        &pid,
        "whisper-1",
        scope,
        SlotExtras::default(),
    );

    let (base, token) = enable_debug(&builtin, temp.path());
    let client = blocking_client();

    // 1. 传入 24 kHz WAV -> 服务端应重采样为 16 kHz，带上 language="zh" 与热词，并在 notes 说明差异
    let wav_24k = synthetic_wav_b64(24_000, 300);
    let no_cost = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .bearer_auth(&token)
        .json(&serde_json::json!({"audio_wav_base64":wav_24k}))
        .send()
        .unwrap()
        .json::<Value>()
        .unwrap();
    assert_eq!(no_cost["error"], "cost_not_accepted");
    assert!(!no_cost.to_string().contains("private-asr"));
    let ok_res = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"audio_wav_base64": wav_24k, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(ok_res.status(), 200);
    let ok_json: Value = ok_res.json().unwrap();
    assert_eq!(ok_json["ok"], true);
    assert_eq!(ok_json["text"], "翼宿激光刻阳极氧化铝");
    assert_eq!(ok_json["http_status"], 200);
    assert_eq!(ok_json["parity"]["sample_rate"], 16_000);
    assert_eq!(ok_json["parity"]["input_sample_rate"], 24_000);
    assert_eq!(ok_json["parity"]["resampled"], true);
    assert_eq!(ok_json["parity"]["language"], "zh");
    assert!(ok_json["parity"]["hotwords_count"].as_u64().unwrap() >= 2);
    assert!(ok_json["notes"].as_array().is_some_and(|n| !n.is_empty()));

    let raw_multipart = captured_body.lock().unwrap().clone();
    let multipart_str = String::from_utf8_lossy(&raw_multipart);
    assert!(
        multipart_str.contains("name=\"language\"\r\n\r\nzh"),
        "必须按真实对话口径传 language=zh"
    );
    assert!(
        multipart_str.contains("翼宿激光") && multipart_str.contains("阳极氧化铝"),
        "必须按真实对话口径携带热词 prompt"
    );
    // 校验上传给上游的 WAV 头部采样率是 16000 Hz
    let riff_pos = raw_multipart
        .windows(4)
        .position(|w| w == b"RIFF")
        .expect("multipart 必须包含 WAV");
    let uploaded_rate = u32::from_le_bytes(
        raw_multipart[riff_pos + 24..riff_pos + 28]
            .try_into()
            .unwrap(),
    );
    assert_eq!(
        uploaded_rate, 16_000,
        "发送给上游的 WAV 必须统一重采样为 16 kHz"
    );

    // 2. 空文字如实返回，绝不能当成功
    mode.store(1, Ordering::SeqCst);
    let empty_res = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"audio_wav_base64": synthetic_wav_b64(16_000, 300), "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(empty_res.status(), 200);
    let empty_json: Value = empty_res.json().unwrap();
    assert_eq!(empty_json["ok"], false, "空文字绝不能算成功：{empty_json}");
    assert_eq!(empty_json["text"], "");
    assert_eq!(empty_json["http_status"], 200);
    assert_eq!(empty_json["error"]["code"], "empty_transcript");

    // 3. 上游 5xx 只外发预扣的 1 次，绝不自动重试
    mode.store(2, Ordering::SeqCst);
    let hits_before = hits.load(Ordering::SeqCst);
    let err_res = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"audio_wav_base64": synthetic_wav_b64(16_000, 300), "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(err_res.status(), 200);
    let err_json: Value = err_res.json().unwrap();
    assert_eq!(err_json["ok"], false);
    assert_eq!(err_json["http_status"], 502);
    assert_eq!(err_json["error"]["category"], "server");
    assert_eq!(
        hits.load(Ordering::SeqCst) - hits_before,
        1,
        "上游 5xx 必须严格只发 1 次请求，禁止底层自动重试"
    );
    assert_eq!(err_json["quota"]["reserved"], 3);
    assert_eq!(err_json["quota"]["remaining"], 97);
    for result in [ok_json, empty_json, err_json] {
        assert_eq!(result["provider_name"], pid);
    }

    builtin.shutdown();
}

#[test]
fn asr_transcribe_enforces_quota_exhausted_and_streaming_single_attempt() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 1. 假 WebSocket 握手直接返回 503，验证流式协议（DoubaoWs）不会触发二次连接重发且保留状态码
    let ws_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ws_addr = ws_listener.local_addr().unwrap();
    let ws_hits = Arc::new(AtomicUsize::new(0));
    let ws_hits_bg = ws_hits.clone();
    std::thread::spawn(move || {
        for stream in ws_listener.incoming().flatten() {
            let mut stream = stream;
            let _ = read_http_request(&mut stream);
            ws_hits_bg.fetch_add(1, Ordering::SeqCst);
            let body = r#"{"message":"ws overloaded"}"#;
            let resp = format!(
                "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceAsr,
        ProviderProtocolFamily::DoubaoWs,
        &format!("ws://{ws_addr}/api/v3/sauc/bigmodel_async"),
        Some("sk-doubao-stream-test-key"),
        "volc.bigasr.sauc.duration",
        SlotExtras::default(),
    );

    let (base, token) = enable_debug(&builtin, temp.path());
    let client = blocking_client();
    let wav_b64 = synthetic_wav_b64(16_000, 300);

    // 预扣到只剩 1 次，先跑一次流式失败 -> 严格只建连 1 次、剩 0 次
    let auth = builtin.current_debug_auth_grant_for_test();
    assert_eq!(
        builtin
            .begin_debug_test_session(auth)
            .unwrap()
            .reserve_quota(99)
            .unwrap()
            .remaining,
        1
    );

    let ws_res = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(ws_res.status(), 200);
    let ws_json: Value = ws_res.json().unwrap();
    assert_eq!(ws_json["ok"], false);
    assert_eq!(ws_json["http_status"], 503);
    assert_eq!(ws_json["quota"]["remaining"], 0);
    assert_eq!(
        ws_hits.load(Ordering::SeqCst),
        1,
        "流式识别失败绝不允许二次建连重发或走备用"
    );

    // 2. 剩余配额为 0 -> 429 quota_exhausted 且 0 外发
    let over = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(over.status(), 429);
    assert_eq!(over.json::<Value>().unwrap()["error"], "quota_exhausted");
    assert_eq!(ws_hits.load(Ordering::SeqCst), 1, "配额耗尽必须 0 外发");

    builtin.shutdown();
}

#[test]
fn asr_transcribe_aborts_on_config_changed_before_reserve_and_before_outbound() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let (fake_url, hits) = spawn_fake_asr_http_server(|_, _| {
        (
            "200 OK".into(),
            "application/json".into(),
            r#"{"text":"不应到达这里"}"#.as_bytes().to_vec(),
        )
    });
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceAsr,
        ProviderProtocolFamily::LocalGateway,
        &fake_url,
        Some("sk-orig-key-123456"),
        "whisper-orig",
        SlotExtras::default(),
    );

    let (base, token) = enable_debug(&builtin, temp.path());
    let client = blocking_client();
    let wav_b64 = synthetic_wav_b64(16_000, 300);

    // 场景 A：预扣前改绑定 -> 409 config_changed，0 预扣、0 外发
    {
        let h = host.clone();
        let u = fake_url.clone();
        let fired = Arc::new(AtomicBool::new(false));
        *builtin.on_asr_debug_stage_for_test.lock().unwrap() = Some(Arc::new(move |stage| {
            if stage == "before_reserve" && !fired.swap(true, Ordering::SeqCst) {
                super::super::registry_bridge::test_bind_quick_slot(
                    &h,
                    ModelSlotKind::VoiceAsr,
                    ProviderProtocolFamily::LocalGateway,
                    &u,
                    Some("sk-changed-1"),
                    "whisper-mutated-1",
                    SlotExtras::default(),
                );
            }
        }));
        let res = client
            .post(format!("{base}/debug/v1/asr/transcribe"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(res.status(), 409);
        assert_eq!(res.json::<Value>().unwrap()["error"], "config_changed");
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert_eq!(
            builtin.read_debug_quota_snapshot_for_token(&token).reserved,
            0
        );
    }

    // 场景 B：预扣后紧贴外发前改绑定 -> 409 config_changed，0 外发
    {
        let h = host.clone();
        let u = fake_url.clone();
        let fired = Arc::new(AtomicBool::new(false));
        *builtin.on_asr_debug_stage_for_test.lock().unwrap() = Some(Arc::new(move |stage| {
            if stage == "before_outbound" && !fired.swap(true, Ordering::SeqCst) {
                super::super::registry_bridge::test_bind_quick_slot(
                    &h,
                    ModelSlotKind::VoiceAsr,
                    ProviderProtocolFamily::LocalGateway,
                    &u,
                    Some("sk-changed-2"),
                    "whisper-mutated-2",
                    SlotExtras::default(),
                );
            }
        }));
        let res = client
            .post(format!("{base}/debug/v1/asr/transcribe"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(res.status(), 409);
        assert_eq!(res.json::<Value>().unwrap()["error"], "config_changed");
        assert_eq!(hits.load(Ordering::SeqCst), 0, "外发前改绑定必须 0 外发");
    }

    *builtin.on_asr_debug_stage_for_test.lock().unwrap() = None;
    builtin.shutdown();
}

#[test]
fn asr_transcribe_cancels_on_switch_off_and_rejects_old_token_after_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 场景 A：旧令牌请求在预扣前遭遇关开关后重开（新令牌签发并重置配额）-> 旧令牌被拒、新令牌配额 0 消耗、0 外发
    let (fast_url, fast_hits) = spawn_fake_asr_http_server(|_, _| {
        (
            "200 OK".into(),
            "application/json".into(),
            r#"{"text":"不应盗用新额度"}"#.as_bytes().to_vec(),
        )
    });
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceAsr,
        ProviderProtocolFamily::LocalGateway,
        &fast_url,
        Some("sk-reopen-test"),
        "whisper-1",
        SlotExtras::default(),
    );

    let (base1, old_token) = enable_debug(&builtin, temp.path());
    let b_hook = builtin.clone();
    let reopened = Arc::new(AtomicBool::new(false));
    let reopened_bg = reopened.clone();
    *builtin.on_asr_debug_stage_for_test.lock().unwrap() = Some(Arc::new(move |stage| {
        if stage == "before_reserve" && !reopened_bg.swap(true, Ordering::SeqCst) {
            b_hook
                .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
                .unwrap();
            b_hook
                .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
                .unwrap();
        }
    }));

    let wav_b64 = synthetic_wav_b64(16_000, 300);
    let old_res = blocking_client()
        .post(format!("{base1}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {old_token}"))
        .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true}))
        .send()
        .unwrap();
    assert!(reopened.load(Ordering::SeqCst));
    assert_eq!(
        old_res.status(),
        401,
        "重开开关后的旧令牌请求必须被拒（401），不能借新额度发网"
    );
    assert_eq!(fast_hits.load(Ordering::SeqCst), 0);
    let new_token = read_debug_token(temp.path());
    assert_ne!(new_token, old_token);
    assert_eq!(
        builtin
            .read_debug_quota_snapshot_for_token(&new_token)
            .reserved,
        0,
        "旧令牌请求不得消耗新令牌配额"
    );

    // 场景 A2：旧令牌在预扣后紧贴外发前遭遇关开关后重开 -> 仍被 401 拒绝且 0 外发、新令牌配额 0 消耗
    let st_a2 = builtin.status();
    let port_a2 = st_a2["debug_inject"]["port"].as_u64().unwrap() as u16;
    let tok_a2 = read_debug_token(temp.path());
    let b_hook2 = builtin.clone();
    let reopened2 = Arc::new(AtomicBool::new(false));
    let reopened2_bg = reopened2.clone();
    *builtin.on_asr_debug_stage_for_test.lock().unwrap() = Some(Arc::new(move |stage| {
        if stage == "before_outbound" && !reopened2_bg.swap(true, Ordering::SeqCst) {
            b_hook2
                .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
                .unwrap();
            b_hook2
                .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
                .unwrap();
        }
    }));
    let old_res2 = blocking_client()
        .post(format!(
            "http://127.0.0.1:{port_a2}/debug/v1/asr/transcribe"
        ))
        .header("Authorization", format!("Bearer {tok_a2}"))
        .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true}))
        .send()
        .unwrap();
    assert!(reopened2.load(Ordering::SeqCst));
    assert_eq!(old_res2.status(), 401, "外发前重开开关也必须拒绝旧令牌");
    assert_eq!(
        fast_hits.load(Ordering::SeqCst),
        0,
        "外发前重开开关必须 0 外发"
    );
    let tok_after_a2 = read_debug_token(temp.path());
    assert_ne!(tok_after_a2, tok_a2);
    assert_eq!(
        builtin
            .read_debug_quota_snapshot_for_token(&tok_after_a2)
            .reserved,
        0
    );
    *builtin.on_asr_debug_stage_for_test.lock().unwrap() = None;

    // 场景 B：请求正在等待慢上游期间关闭调试开关 -> 立即中止释放锁，不等慢上游超时
    let slow_started = Arc::new(AtomicBool::new(false));
    let slow_started_bg = slow_started.clone();
    let (slow_url, _) = spawn_fake_asr_http_server(move |_, _| {
        slow_started_bg.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_secs(6));
        (
            "200 OK".into(),
            "application/json".into(),
            r#"{"text":"太晚了"}"#.as_bytes().to_vec(),
        )
    });
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceAsr,
        ProviderProtocolFamily::LocalGateway,
        &slow_url,
        Some("sk-slow-cancel"),
        "whisper-slow",
        SlotExtras::default(),
    );
    let st2 = builtin.status();
    let port2 = st2["debug_inject"]["port"].as_u64().unwrap() as u16;
    let tok2 = read_debug_token(temp.path());
    let wav_bg = wav_b64.clone();
    let req_started = std::time::Instant::now();
    let handle = std::thread::spawn(move || {
        blocking_client()
            .post(format!("http://127.0.0.1:{port2}/debug/v1/asr/transcribe"))
            .header("Authorization", format!("Bearer {tok2}"))
            .json(&serde_json::json!({"audio_wav_base64": wav_bg, "accept_cost": true}))
            .send()
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !slow_started.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(slow_started.load(Ordering::SeqCst), "请求应已抵达慢上游");
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
        .unwrap();
    let slow_res = handle.join().unwrap();
    assert!(
        req_started.elapsed() < Duration::from_secs(3),
        "关闭开关必须立即中止在途识别，不能干等慢上游"
    );
    assert!(
        slow_res
            .as_ref()
            .map_or(true, |r| r.status() == 409 || !r.status().is_success()),
        "关开关中止后绝不能返回 200"
    );
    assert!(!builtin.is_ai_test_busy(), "中止后单飞锁必须已释放");

    builtin.shutdown();
}

#[test]
fn asr_transcribe_scrubs_errors_and_blocks_laser_busy_voice_turn_and_unbound() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let secret_key = ["sk", "AsrErrorLeakTest9876543210ABCDEF"].join("-");
    let secret_url = "https://secret-upstream.example.internal/v1/audio?token=abc123";
    let secret_path = ["/Users", "张三", "Application Support", "moss", "secret.db"].join("/");
    let err_payload = serde_json::json!({
        "error": {
            "message": format!("bad key {secret_key} at {secret_url} reading {secret_path}")
        }
    })
    .to_string();

    let (fake_url, hits) = spawn_fake_asr_http_server(move |_, _| {
        (
            "400 Bad Request".into(),
            "application/json".into(),
            err_payload.as_bytes().to_vec(),
        )
    });

    let (base, token) = enable_debug(&builtin, temp.path());
    let client = blocking_client();
    let wav_b64 = synthetic_wav_b64(16_000, 300);

    // 1. 未绑定云端 voice_asr（即便本地开关开启）-> 409 slot_unbound, 0 外发 0 预扣
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.asr = true;
        Ok(())
    })
    .unwrap();
    let unbound = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(unbound.status(), 409);
    assert_eq!(unbound.json::<Value>().unwrap()["error"], "slot_unbound");
    assert_eq!(
        builtin.read_debug_quota_snapshot_for_token(&token).reserved,
        0
    );

    // 绑定云端
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceAsr,
        ProviderProtocolFamily::LocalGateway,
        &fake_url,
        Some(&secret_key),
        "whisper-1",
        SlotExtras::default(),
    );

    // 2. 激光忙碌或状态未知 -> 409 laser_job_active, 0 外发 0 预扣
    for probe in [Some(true), None] {
        *builtin.laser_job_probe_override.lock().unwrap() = Some(probe);
        let res = client
            .post(format!("{base}/debug/v1/asr/transcribe"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(res.status(), 409);
        assert_eq!(res.json::<Value>().unwrap()["error"], "laser_job_active");
    }
    *builtin.laser_job_probe_override.lock().unwrap() = None;

    // 3. 真实对话进行中 -> 409 voice_turn_active, 0 外发 0 预扣
    builtin
        .active_voice_turn_for_test
        .store(true, Ordering::SeqCst);
    let voice_busy = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(voice_busy.status(), 409);
    assert_eq!(
        voice_busy.json::<Value>().unwrap()["error"],
        "voice_turn_active"
    );
    builtin
        .active_voice_turn_for_test
        .store(false, Ordering::SeqCst);

    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert_eq!(
        builtin.read_debug_quota_snapshot_for_token(&token).reserved,
        0
    );

    // 4. 错误文字脱敏：不泄露密钥、URL 或含中文空格的本机路径
    let err_res = client
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"audio_wav_base64": wav_b64, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(err_res.status(), 200);
    let err_json: Value = err_res.json().unwrap();
    assert_eq!(err_json["ok"], false);
    assert_eq!(err_json["http_status"], 400);
    let raw_resp = err_json.to_string();
    assert!(!raw_resp.contains(&secret_key), "不得泄露密钥：{raw_resp}");
    assert!(
        !raw_resp.contains("secret-upstream.example.internal"),
        "不得泄露网址：{raw_resp}"
    );
    assert!(
        !raw_resp.contains("张三"),
        "不得泄露中文用户名路径：{raw_resp}"
    );
    assert!(
        !raw_resp.contains("Application Support"),
        "不得泄露空格目录路径：{raw_resp}"
    );

    builtin.shutdown();
}

/// 仅用于本测试文件的最小 SHA-1 实现（RFC 6455 Sec-WebSocket-Accept 握手计算，零外部依赖）。
fn test_sha1(input: &[u8]) -> [u8; 20] {
    let mut msg = input.to_vec();
    let bit_len = (msg.len() as u64) * 8;
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn write_ws_text_frame(stream: &mut std::net::TcpStream, payload: &str) {
    let bytes = payload.as_bytes();
    let mut frame = Vec::with_capacity(bytes.len() + 10);
    frame.push(0x81); // FIN + Text
    if bytes.len() < 126 {
        frame.push(bytes.len() as u8);
    } else if bytes.len() <= u16::MAX as usize {
        frame.push(126);
        frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    }
    frame.extend_from_slice(bytes);
    let _ = stream.write_all(&frame);
}

fn read_ws_client_frame(stream: &mut std::net::TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut hdr = [0u8; 2];
    stream.read_exact(&mut hdr).ok()?;
    let opcode = hdr[0] & 0x0f;
    let masked = (hdr[1] & 0x80) != 0;
    let mut len = (hdr[1] & 0x7f) as usize;
    if len == 126 {
        let mut ext = [0u8; 2];
        stream.read_exact(&mut ext).ok()?;
        len = u16::from_be_bytes(ext) as usize;
    } else if len == 127 {
        let mut ext = [0u8; 8];
        stream.read_exact(&mut ext).ok()?;
        len = u64::from_be_bytes(ext) as usize;
    }
    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask).ok()?;
    }
    let mut data = vec![0u8; len];
    stream.read_exact(&mut data).ok()?;
    if masked {
        for (i, b) in data.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    Some((opcode, data))
}

#[test]
fn asr_transcribe_streaming_ws_success_returns_null_http_status_and_single_connection() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 起一个零外部依赖 RFC 6455 假 Deepgram WebSocket 服务端，验证流式识别成功返回文字、http_status=null 且只建连 1 次
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ws_port = listener.local_addr().unwrap().port();
    let ws_hits = Arc::new(AtomicUsize::new(0));
    let ws_hits_bg = ws_hits.clone();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            ws_hits_bg.fetch_add(1, Ordering::SeqCst);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 1024];
            while !req_buf.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    return;
                }
                req_buf.extend_from_slice(&tmp[..n]);
            }
            let head = String::from_utf8_lossy(&req_buf);
            let ws_key = head
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.trim()
                        .eq_ignore_ascii_case("sec-websocket-key")
                        .then(|| v.trim().to_owned())
                })
                .unwrap();
            let accept_src = format!("{ws_key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
            let accept_val =
                base64::engine::general_purpose::STANDARD.encode(test_sha1(accept_src.as_bytes()));
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept_val}\r\n\r\n"
            );
            stream.write_all(resp.as_bytes()).unwrap();
            while let Some((opcode, payload)) = read_ws_client_frame(&mut stream) {
                if opcode == 0x1 && String::from_utf8_lossy(&payload).contains("CloseStream") {
                    write_ws_text_frame(
                        &mut stream,
                        r#"{"type":"Results","is_final":true,"channel":{"alternatives":[{"transcript":"流式识别成功"}]}}"#,
                    );
                    write_ws_text_frame(&mut stream, r#"{"type":"Metadata"}"#);
                    break;
                }
            }
        }
    });

    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceAsr,
        ProviderProtocolFamily::Deepgram,
        &format!("ws://127.0.0.1:{ws_port}/v1/listen"),
        Some("dg-test-key-0001"),
        "nova-3",
        SlotExtras::default(),
    );

    let (base, token) = enable_debug(&builtin, temp.path());
    let res = blocking_client()
        .post(format!("{base}/debug/v1/asr/transcribe"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "audio_wav_base64": synthetic_wav_b64(16_000, 300),
            "accept_cost": true,
        }))
        .send()
        .unwrap();
    assert_eq!(res.status(), 200);
    let body: Value = res.json().unwrap();
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["text"], "流式识别成功");
    assert_eq!(
        body["http_status"],
        Value::Null,
        "WebSocket 正常识别应填 http_status=null"
    );
    assert_eq!(body["protocol"], "deepgram");
    assert_eq!(body["parity"]["language"], "zh-CN");
    assert_eq!(ws_hits.load(Ordering::SeqCst), 1);
    assert_eq!(body["quota"]["remaining"], 99);

    // 额外验证来源判定逻辑：非回环云端协议为 "cloud"，LocalGateway 或回环为 "local_gateway"
    assert_eq!(
        super::asr_source_for(ProviderProtocolFamily::OpenAiCompat, false),
        "cloud"
    );
    assert_eq!(
        super::asr_source_for(ProviderProtocolFamily::Deepgram, false),
        "cloud"
    );
    assert_eq!(
        super::asr_source_for(ProviderProtocolFamily::LocalGateway, false),
        "local_gateway"
    );
    assert_eq!(
        super::asr_source_for(ProviderProtocolFamily::OpenAiCompat, true),
        "local_gateway"
    );

    builtin.shutdown();
}
