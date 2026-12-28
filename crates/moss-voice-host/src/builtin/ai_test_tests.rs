use super::*;
use std::io::{Read, Write};
use std::net::TcpStream;

fn read_debug_token(runtime_dir: &std::path::Path) -> String {
    std::fs::read_to_string(runtime_dir.join(DEBUG_TOKEN_REL))
        .unwrap()
        .trim()
        .to_owned()
}

fn blocking_client() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
}

#[test]
fn host_debug_listener_works_without_voice_service_enforces_exact_host_port_and_protects_loopback()
{
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 1. 官方小智模式 / 语音服务未启动下打开调试开关：宿主监听器独立就绪
    let enabled = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    assert_eq!(enabled["debug_inject"]["enabled"], true);
    assert_eq!(enabled["debug_inject"]["active"], true);
    let port = enabled["debug_inject"]["port"]
        .as_u64()
        .expect("语音未启动时宿主调试端口也必须已绑定") as u16;
    assert!(port > 0);
    assert!(
        host.api_service.forbid_loopback_ports().contains(&port),
        "宿主调试端口必须进入自环 SSRF 保护集合"
    );

    let token = read_debug_token(temp.path());
    let base = format!("http://127.0.0.1:{port}");
    let client = blocking_client();

    // 2. 语音未启动时，语音路由返回 503 voice_service_not_running + next_step
    for (method, path, body) in [
        ("GET", "/debug/v1/devices", None),
        ("GET", "/debug/v1/tts/models", None),
        (
            "POST",
            "/debug/v1/bench-window",
            Some(serde_json::json!({"device_id": "d1", "action": "open"})),
        ),
        (
            "POST",
            "/debug/v1/process-trace",
            Some(serde_json::json!({"enabled": false})),
        ),
        (
            "POST",
            "/debug/v1/tts/synthesize",
            Some(serde_json::json!({"model_id": "kokoro", "text": "你好"})),
        ),
    ] {
        let mut req = match method {
            "GET" => client.get(format!("{base}{path}")),
            _ => client.post(format!("{base}{path}")),
        }
        .header("Authorization", format!("Bearer {token}"));
        if let Some(b) = body {
            req = req.json(&b);
        }
        let res = req.send().unwrap();
        assert_eq!(res.status(), 503, "{method} {path} 应返回 503");
        let json: Value = res.json().unwrap();
        assert_eq!(json["error"], "voice_service_not_running");
        assert!(
            json["next_step"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
            "503 响应必须附带 next_step"
        );
    }

    // 3. 精确端口 Host 校验：同回环不同端口或省略端口均 403 host_not_allowed
    let wrong_port = if port == 18009 { 18010 } else { 18009 };
    for bad_host in [format!("127.0.0.1:{wrong_port}"), "127.0.0.1".to_owned()] {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let raw = format!(
            "GET /debug/v1/devices HTTP/1.1\r\nHost: {bad_host}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(raw.as_bytes()).unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        assert!(
            resp.starts_with("HTTP/1.1 403"),
            "Host={bad_host} 应返回 403，实际：{resp}"
        );
        assert!(resp.contains("host_not_allowed"), "{resp}");
    }

    // 4. 启动再停止内置语音服务：调试入口不断开、端口不变，语音路由 503 -> 200 -> 503，自环端口始终受保护
    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_ws_port = 0;
    vs.builtin_http_port = 0;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    builtin.start().unwrap();
    let after_start = client
        .get(format!("{base}/debug/v1/devices"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap();
    assert_eq!(
        after_start.status(),
        200,
        "启动语音后原调试端口应立即提供语音路由"
    );
    assert!(
        host.api_service.forbid_loopback_ports().contains(&port),
        "语音运行中宿主调试端口持续受保护"
    );

    // 调试构建下调用真实 DesktopTtsBenchControl（/debug/v1/tts/models 与 /synthesize）不得触发 moss-voice block_on 断言
    let tts_models = client
        .get(format!("{base}/debug/v1/tts/models"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap();
    assert_eq!(tts_models.status(), 200);
    let tts_synth_missing = client
        .post(format!("{base}/debug/v1/tts/synthesize"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"model_id": "nonexistent_tts", "text": "测试"}))
        .send()
        .unwrap();
    assert_eq!(tts_synth_missing.status(), 404);

    builtin.stop();
    let after_stop = client
        .get(format!("{base}/debug/v1/devices"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap();
    assert_eq!(
        after_stop.status(),
        503,
        "停止语音服务后原调试入口不断开，语音路由恢复返回 503"
    );
    assert_eq!(
        after_stop.json::<Value>().unwrap()["error"],
        "voice_service_not_running"
    );
    assert!(
        host.api_service.forbid_loopback_ports().contains(&port),
        "停止语音服务后宿主调试端口绝不能从自环保护列表清空"
    );

    // 5. 关闭调试开关后停止监听并解除自环端口占用
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
        .unwrap();
    assert!(
        !host.api_service.forbid_loopback_ports().contains(&port),
        "关闭调试开关后应同步移除已释放的调试端口"
    );
    assert!(
        client
            .get(format!("{base}/debug/v1/devices"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .is_err(),
        "关闭开关后原调试端口应已停止监听"
    );

    builtin.shutdown();
}

#[test]
fn host_debug_listener_restores_token_across_restart_and_cleans_on_expiry() {
    let temp = tempfile::tempdir().unwrap();
    let client = blocking_client();

    // 第 1 次启动：开启调试开关并关闭宿主（模拟桌面重启）
    let token_before = {
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host)).0.unwrap();
        let enabled = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        assert_eq!(enabled["debug_inject"]["active"], true);
        let tok = read_debug_token(temp.path());
        builtin.shutdown();
        tok
    };

    // shutdown 后令牌与元数据文件保留，供重启恢复
    assert!(temp.path().join(DEBUG_TOKEN_REL).is_file());
    assert!(temp.path().join(DEBUG_META_REL).is_file());

    // 第 2 次启动（未启动内置语音服务）：init 自动恢复原令牌并拉起监听
    let host2 =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin2 = init(Some(host2.clone())).0.unwrap();
    let st2 = builtin2.status();
    assert_eq!(st2["debug_inject"]["enabled"], true);
    assert_eq!(st2["debug_inject"]["active"], true);
    let port2 = st2["debug_inject"]["port"].as_u64().unwrap() as u16;
    assert!(host2.api_service.forbid_loopback_ports().contains(&port2));

    let res = client
        .get(format!("http://127.0.0.1:{port2}/debug/v1/devices"))
        .header("Authorization", format!("Bearer {token_before}"))
        .send()
        .unwrap();
    assert_eq!(res.status(), 503, "重启恢复的原令牌应通过鉴权并到达路由");

    // 模拟满 24 小时过期：状态同步立即清理开关、停止监听并删档
    builtin2.expire_debug_inject_for_test();
    let after_exp = builtin2.status();
    assert_eq!(after_exp["debug_inject"]["enabled"], false);
    assert_eq!(after_exp["debug_inject"]["active"], false);
    assert!(!temp.path().join(DEBUG_TOKEN_REL).exists());
    assert!(!temp.path().join(DEBUG_META_REL).exists());
    assert!(!host2.api_service.forbid_loopback_ports().contains(&port2));

    builtin2.shutdown();
}

fn spawn_counting_wav_tts_server() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_bg = hits.clone();
    let wav = moss_voice_providers::wav::encode_wav(&[1200, -1200, 800, -800], 16_000);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                wav.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&wav);
        }
    });
    (format!("http://{addr}/v1"), hits)
}

#[test]
fn quota_persists_across_restart_fails_closed_on_tamper_and_caps_concurrent_and_100_requests() {
    use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};

    let temp = tempfile::tempdir().unwrap();
    let (tts_url, tts_hits) = spawn_counting_wav_tts_server();
    let client = blocking_client();

    // 1. 首次开启：配额文件为 0600，重启后不归零；重新开关才重置
    {
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host)).0.unwrap();
        let enabled = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        assert_eq!(enabled["debug_inject"]["quota"]["limit"], 100);
        assert_eq!(enabled["debug_inject"]["quota"]["reserved"], 0);
        assert_eq!(enabled["debug_inject"]["quota"]["remaining"], 100);
        let quota_path = temp.path().join(DEBUG_QUOTA_REL);
        assert!(quota_path.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&quota_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "配额文件权限必须为 0600");
        }
        let auth1 = builtin.current_debug_auth_grant_for_test();
        let after_7 = builtin.reserve_debug_quota_for(auth1, 7).unwrap();
        assert_eq!(after_7.reserved, 7);
        assert_eq!(after_7.remaining, 93);
        builtin.shutdown();
    }

    // 重启恢复：保留 reserved = 7，绝不清零
    let host2 =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin2 = init(Some(host2.clone())).0.unwrap();
    let st2 = builtin2.status();
    assert_eq!(st2["debug_inject"]["quota"]["reserved"], 7);
    assert_eq!(st2["debug_inject"]["quota"]["remaining"], 93);

    // 2. 删除 / 写坏 / 篡改指纹 -> 一律按已用完 429 拒绝，绝不当成 0
    let quota_path = temp.path().join(DEBUG_QUOTA_REL);
    let backup = fs::read(&quota_path).unwrap();
    let auth2 = builtin2.current_debug_auth_grant_for_test();

    fs::remove_file(&quota_path).unwrap();
    assert_eq!(
        builtin2.reserve_debug_quota_for(auth2, 1).unwrap_err().code,
        "quota_exhausted"
    );
    assert_eq!(builtin2.status()["debug_inject"]["quota"]["remaining"], 0);

    fs::write(&quota_path, "{corrupt json").unwrap();
    assert_eq!(
        builtin2.reserve_debug_quota_for(auth2, 1).unwrap_err().code,
        "quota_exhausted"
    );

    let mut wrong_fp: Value = serde_json::from_slice(&backup).unwrap();
    wrong_fp["token_sha256"] = Value::String("0".repeat(64));
    fs::write(&quota_path, serde_json::to_vec(&wrong_fp).unwrap()).unwrap();
    assert_eq!(
        builtin2.reserve_debug_quota_for(auth2, 1).unwrap_err().code,
        "quota_exhausted"
    );

    // 3. 重新开开关（新令牌）才重置为 0/100
    builtin2
        .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
        .unwrap();
    assert!(!quota_path.exists(), "关开关必须清理配额文件");
    let reopened = builtin2
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    assert_eq!(reopened["debug_inject"]["quota"]["reserved"], 0);
    assert_eq!(reopened["debug_inject"]["quota"]["remaining"], 100);
    let auth3 = builtin2.current_debug_auth_grant_for_test();

    // 4. 并发 16 线程各预扣 10 次 -> 恰好 10 次成功、6 次 429，绝不超扣
    let mut threads = Vec::new();
    for _ in 0..16 {
        let b = builtin2.clone();
        threads.push(std::thread::spawn(move || {
            b.reserve_debug_quota_for(auth3, 10).is_ok()
        }));
    }
    let ok_count = threads
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|ok| *ok)
        .count();
    assert_eq!(ok_count, 10, "并发预扣最多允许 10 × 10 = 100，绝不能超扣");
    assert_eq!(
        builtin2.reserve_debug_quota_for(auth3, 1).unwrap_err().code,
        "quota_exhausted"
    );

    // 5. 真实 HTTP /debug/v1/tts/synthesize（云端假上游）：
    //    - 未传 accept_cost -> 403 cost_not_accepted，0 次外发，0 次预扣
    //    - 配额剩余 2 时连续发 3 次 accept_cost:true -> 前 2 次 200（外发 2 次），第 3 次 429 且总外发仍为 2（满 100 后 0 次外发）
    //    - EdgeTts 在 /debug/v1/tts/models 中 paid=false
    super::super::registry_bridge::test_bind_quick_slot(
        &host2,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::LocalGateway,
        &tts_url,
        Some("sk-tts-quota-test"),
        "tts-1",
        SlotExtras {
            voice: Some("alloy".into()),
            speed: Some(1.0),
            ..Default::default()
        },
    );
    let settings_file = builtin2.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_local.tts = false;
    vs.builtin_ws_port = 0;
    vs.builtin_http_port = 0;
    moss_voice::settings::save(&settings_file, &vs).unwrap();

    let re2 = builtin2
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = re2["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    builtin2.start().unwrap();

    // 先预扣 98 次，剩余 2 次
    let auth4 = builtin2.current_debug_auth_grant_for_test();
    assert_eq!(
        builtin2
            .reserve_debug_quota_for(auth4, 98)
            .unwrap()
            .remaining,
        2
    );

    let base = format!("http://127.0.0.1:{port}");
    // 未带 accept_cost -> 403 cost_not_accepted，0 外发，剩余仍为 2
    let no_cost = client
        .post(format!("{base}/debug/v1/tts/synthesize"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"model_id": "cloud", "text": "你好"}))
        .send()
        .unwrap();
    assert_eq!(no_cost.status(), 403);
    assert_eq!(
        no_cost.json::<Value>().unwrap()["error"],
        "cost_not_accepted"
    );
    assert_eq!(tts_hits.load(Ordering::SeqCst), 0);
    assert_eq!(builtin2.status()["debug_inject"]["quota"]["remaining"], 2);

    // 带 accept_cost: true -> 第 99、100 次成功，第 101 次 429 且假上游计数停在 2（0 次额外外发）
    for round in 1..=2 {
        let ok_res = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": "cloud", "text": "你好", "accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(ok_res.status(), 200, "第 {round} 次云端合成应成功");
    }
    assert_eq!(tts_hits.load(Ordering::SeqCst), 2);
    assert_eq!(builtin2.status()["debug_inject"]["quota"]["remaining"], 0);

    let over = client
        .post(format!("{base}/debug/v1/tts/synthesize"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"model_id": "cloud", "text": "超额", "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(over.status(), 429);
    assert_eq!(over.json::<Value>().unwrap()["error"], "quota_exhausted");
    assert_eq!(
        tts_hits.load(Ordering::SeqCst),
        2,
        "满 100 次后绝不能再向上游发任何请求"
    );

    // 切到 EdgeTts：/debug/v1/tts/models 标为 paid=false
    super::super::registry_bridge::test_bind_quick_slot(
        &host2,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::EdgeTts,
        "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
        None,
        "edge-tts",
        SlotExtras::default(),
    );
    let models_res: Value = client
        .get(format!("{base}/debug/v1/tts/models"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let edge_entry = models_res["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "cloud")
        .expect("Edge 应列出");
    assert_eq!(edge_entry["paid"], false, "Edge TTS 不得误标为付费");

    builtin2.shutdown();
}

#[test]
fn manifest_models_and_slot_test_work_without_voice_service_enforce_gates_and_redact() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 假上游：支持 /v1/chat/completions（SSE 含 reasoning + tool_calls）与 /v1/models（含敏感密钥/URL 错误测试）
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_bg = hits.clone();
    let fake_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = fake_listener.local_addr().unwrap();
    let test_secret = ["sk", "fake", "redact0123456789abcdef"].join("-");
    let test_local_path = ["/Users", "demo", "private"].join("/");
    let test_secret_bg = test_secret.clone();
    let test_path_bg = test_local_path.clone();
    std::thread::spawn(move || {
        for stream in fake_listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            hits_bg.fetch_add(1, Ordering::SeqCst);
            if head.starts_with("GET /v1/models") {
                let body = br#"{"data":[{"id":"demo-img"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            } else if head.contains("bad-key-model") {
                let body = format!(
                    r#"{{"error":{{"message":"invalid {test_secret_bg} at https://secret.example.com/v1 from {test_path_bg}"}}}}"#
                )
                .into_bytes();
                let resp = format!(
                    "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&body);
            } else {
                let sse = concat!(
                    "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"想一下\"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"get_time\",\"arguments\":\"\"}}]}}]}\n\n",
                    "data: [DONE]\n\n"
                )
                .as_bytes();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    sse.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(sse);
            }
        }
    });

    let base_fake = format!("http://{fake_addr}/v1");
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &base_fake,
        Some(&test_secret),
        "fast-llm",
        moss_ai_protocol::registry::SlotExtras::default(),
    );
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::DrawImage,
        ProviderProtocolFamily::LocalGateway,
        &base_fake,
        Some(&test_secret),
        "demo-img",
        moss_ai_protocol::registry::SlotExtras::default(),
    );

    // 在官方模式 / 语音服务未启动下开启调试开关
    let enabled = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = enabled["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let base = format!("http://127.0.0.1:{port}");
    let client = blocking_client();

    // 1. GET /debug/v1/manifest：语音未跑时可用，不含密钥/URL/key_hint
    let manifest_res = client
        .get(format!("{base}/debug/v1/manifest"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap();
    assert_eq!(manifest_res.status(), 200);
    let manifest: Value = manifest_res.json().unwrap();
    let manifest_text = serde_json::to_string(&manifest).unwrap();
    assert!(!manifest_text.contains(&test_secret));
    assert!(!manifest_text.contains(&base_fake));
    assert!(!manifest_text.contains("key_hint"));
    assert_eq!(manifest["schema_version"], 1);
    assert_eq!(manifest["voice_service_running"], false);
    assert_eq!(manifest["busy"]["laser_job_active"], false);
    assert_eq!(manifest["quota"]["unit"], "upstream_requests");
    assert_eq!(manifest["quota"]["limit"], 100);
    assert_eq!(manifest["quota"]["remaining"], 100);
    let slots = manifest["slots"].as_array().unwrap();
    assert_eq!(slots.len(), 8);
    let img_slot = slots.iter().find(|s| s["slot"] == "draw_image").unwrap();
    assert_eq!(img_slot["may_bill"], "no");
    assert_eq!(img_slot["reserve"], 0);
    let llm_slot = slots.iter().find(|s| s["slot"] == "voice_llm").unwrap();
    assert_eq!(llm_slot["bound"], true);
    assert_eq!(llm_slot["may_bill"], "unknown");
    assert_eq!(llm_slot["reserve"], 2);
    let bound_pid = llm_slot["provider_id"].as_str().unwrap().to_owned();

    // 2. GET /debug/v1/ai/models?slot=voice_llm：列出已启用模型，不含 URL 与 key_hint
    let models_res = client
        .get(format!("{base}/debug/v1/ai/models?slot=voice_llm"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap();
    assert_eq!(models_res.status(), 200);
    let models: Value = models_res.json().unwrap();
    let models_text = serde_json::to_string(&models).unwrap();
    assert!(!models_text.contains(&base_fake));
    assert!(!models_text.contains("key_hint"));
    assert!(
        models["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["model_id"] == "fast-llm")
    );

    // 3. 拒绝未知字段与单边 provider_id/model_id（0 外发、0 预扣）
    let unknown_field = client
        .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": true, "extra_bad": 1}))
        .send()
        .unwrap();
    assert_eq!(unknown_field.status(), 400);
    assert_eq!(
        unknown_field.json::<Value>().unwrap()["error"],
        "invalid_request"
    );

    let half_target = client
        .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": true, "model_id": "fast-llm"}))
        .send()
        .unwrap();
    assert_eq!(half_target.status(), 400);
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // 4. draw_image 免费检查：不传 accept_cost 也能跑，且预扣 0
    let img_res = client
        .post(format!("{base}/debug/v1/ai/slots/draw_image/test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": false}))
        .send()
        .unwrap();
    assert_eq!(img_res.status(), 200);
    let img_body: Value = img_res.json().unwrap();
    assert_eq!(img_body["ok"], true);
    assert_eq!(img_body["quota"]["reserved"], 0);
    assert_eq!(img_body["quota"]["remaining"], 100);

    // 5. voice_llm 未传 accept_cost -> 403 cost_not_accepted，0 外发、0 预扣
    let hits_before_llm = hits.load(Ordering::SeqCst);
    let no_cost = client
        .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": false}))
        .send()
        .unwrap();
    assert_eq!(no_cost.status(), 403);
    assert_eq!(
        no_cost.json::<Value>().unwrap()["error"],
        "cost_not_accepted"
    );
    assert_eq!(hits.load(Ordering::SeqCst), hits_before_llm);
    assert_eq!(builtin.status()["debug_inject"]["quota"]["reserved"], 0);

    // 6. voice_llm 带 accept_cost:true -> 200，带 stages（headers_ms/first_reasoning_ms/tool_call_ms）并预扣 2
    let llm_ok = client
        .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(llm_ok.status(), 200);
    let llm_body: Value = llm_ok.json().unwrap();
    assert_eq!(llm_body["ok"], true);
    assert_eq!(llm_body["slot"], "voice_llm");
    assert_eq!(llm_body["provider_id"], bound_pid);
    assert_eq!(llm_body["model_id"], "fast-llm");
    assert!(llm_body["elapsed_ms"].as_u64().is_some());
    assert!(llm_body["stages"]["headers_ms"].as_u64().is_some());
    assert!(llm_body["stages"]["first_reasoning_ms"].as_u64().is_some());
    assert!(llm_body["stages"]["tool_call_ms"].as_u64().is_some());
    assert_eq!(llm_body["quota"]["reserved"], 2);
    assert_eq!(llm_body["quota"]["remaining"], 98);

    // 7. 上游 401 失败（先登记并绑定 bad-key-model 使之位于合法候选集内）-> 仍返回 HTTP 200，ok=false，带 elapsed_ms、http_status=401、category=authentication，且响应脱敏
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &base_fake,
        Some(&test_secret),
        "bad-key-model",
        moss_ai_protocol::registry::SlotExtras::default(),
    );
    let bad_models: Value = client
        .get(format!("{base}/debug/v1/ai/models?slot=voice_llm"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let bad_pid = bad_models["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["model_id"] == "bad-key-model")
        .unwrap()["provider_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let llm_401 = client
        .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "accept_cost": true,
            "provider_id": bad_pid,
            "model_id": "bad-key-model",
        }))
        .send()
        .unwrap();
    assert_eq!(llm_401.status(), 200);
    let body_401: Value = llm_401.json().unwrap();
    let text_401 = serde_json::to_string(&body_401).unwrap();
    assert_eq!(body_401["ok"], false);
    assert!(body_401["elapsed_ms"].as_u64().is_some());
    assert_eq!(body_401["http_status"], 401);
    assert_eq!(body_401["error"]["category"], "authentication");
    assert!(
        !text_401.contains(&test_secret),
        "错误体绝不能回显密钥：{text_401}"
    );
    assert!(
        !text_401.contains("secret.example.com"),
        "错误体绝不能回显 URL：{text_401}"
    );
    assert!(
        !text_401.contains(&test_local_path),
        "错误体绝不能回显本机路径：{text_401}"
    );
    assert_eq!(body_401["quota"]["reserved"], 4, "失败后预扣配额不退还");

    // 8. 未绑定槽位 -> 409 slot_unbound，0 外发、0 预扣
    let unbound = client
        .post(format!("{base}/debug/v1/ai/slots/voice_asr/test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(unbound.status(), 409);
    assert_eq!(unbound.json::<Value>().unwrap()["error"], "slot_unbound");
    assert_eq!(builtin.status()["debug_inject"]["quota"]["reserved"], 4);

    // 9. 存在活动激光任务（Some(true)）或激光状态未知（None）时均拒绝（409 laser_job_active，0 外发、0 预扣）
    let hits_before_laser = hits.load(Ordering::SeqCst);
    for (override_val, expected_manifest_val) in
        [(Some(true), Value::Bool(true)), (None, Value::Null)]
    {
        *builtin.laser_job_probe_override.lock().unwrap() = Some(override_val);
        let m: Value = client
            .get(format!("{base}/debug/v1/manifest"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap()
            .json()
            .unwrap();
        assert_eq!(m["busy"]["laser_job_active"], expected_manifest_val);

        let laser_busy = client
            .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(laser_busy.status(), 409);
        assert_eq!(
            laser_busy.json::<Value>().unwrap()["error"],
            "laser_job_active"
        );
        assert_eq!(hits.load(Ordering::SeqCst), hits_before_laser);
        assert_eq!(builtin.status()["debug_inject"]["quota"]["reserved"], 4);
    }
    *builtin.laser_job_probe_override.lock().unwrap() = None;

    // 9b. 有进行中的真实语音对话时拒绝（409 voice_turn_active，0 外发、0 预扣）
    builtin
        .active_voice_turn_for_test
        .store(true, Ordering::Release);
    let hits_before_voice = hits.load(Ordering::SeqCst);
    let m_voice: Value = client
        .get(format!("{base}/debug/v1/manifest"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(m_voice["busy"]["voice_turn_active"], true);
    let slot_voice_busy = client
        .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(slot_voice_busy.status(), 409);
    assert_eq!(
        slot_voice_busy.json::<Value>().unwrap()["error"],
        "voice_turn_active"
    );
    let chain_voice_busy = client
        .post(format!("{base}/debug/v1/voice/chain-test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(chain_voice_busy.status(), 409);
    assert_eq!(
        chain_voice_busy.json::<Value>().unwrap()["error"],
        "voice_turn_active"
    );
    assert_eq!(hits.load(Ordering::SeqCst), hits_before_voice);
    assert_eq!(builtin.status()["debug_inject"]["quota"]["reserved"], 4);
    builtin
        .active_voice_turn_for_test
        .store(false, Ordering::Release);

    // 10. 客户端中途断开连接：立即触发取消并释放 test_busy 锁，后续请求不再报 409 test_busy
    let hang_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let hang_addr = hang_listener.local_addr().unwrap();
    let hang_entered = Arc::new(AtomicBool::new(false));
    let hang_entered_bg = hang_entered.clone();
    let hang_release = Arc::new(AtomicBool::new(false));
    let hang_release_bg = hang_release.clone();
    std::thread::spawn(move || {
        if let Ok((mut s, _)) = hang_listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            hang_entered_bg.store(true, Ordering::SeqCst);
            while !hang_release_bg.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    });
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceJev,
        ProviderProtocolFamily::LocalGateway,
        &format!("http://{hang_addr}/v1"),
        None,
        "onejev_1_6_4b",
        moss_ai_protocol::registry::SlotExtras::default(),
    );
    {
        let mut raw_stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let body = r#"{"accept_cost":true}"#;
        let raw_req = format!(
            "POST /debug/v1/ai/slots/voice_jev/test HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        raw_stream.write_all(raw_req.as_bytes()).unwrap();
        raw_stream.flush().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !hang_entered.load(Ordering::SeqCst) {
            assert!(std::time::Instant::now() < deadline, "挂起上游未收到请求");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(builtin.is_ai_test_busy(), "执行期间应占住单飞锁");
        // 主动断开客户端连接
        drop(raw_stream);
    }
    let release_deadline = std::time::Instant::now() + Duration::from_secs(3);
    while builtin.is_ai_test_busy() {
        assert!(
            std::time::Instant::now() < release_deadline,
            "客户端断开后必须迅速取消测试并释放单飞互斥锁"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    hang_release.store(true, Ordering::SeqCst);

    builtin.shutdown();
}

fn make_speech_like_wav(sample_rate: u32, duration_ms: u64) -> Vec<u8> {
    let count = ((u64::from(sample_rate) * duration_ms) / 1000) as usize;
    let samples: Vec<i16> = (0..count)
        .map(|i| {
            let phase = 2.0 * std::f32::consts::PI * 300.0 * (i as f32) / (sample_rate as f32);
            (phase.sin() * 12_000.0).round() as i16
        })
        .collect();
    moss_voice_providers::wav::encode_wav(&samples, sample_rate)
}

#[test]
fn chain_test_endpoint_caps_sentences_respects_quota_timeout_vram_and_keeps_desktop_unchanged() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let asr_hits = Arc::new(AtomicUsize::new(0));
    let jev_hits = Arc::new(AtomicUsize::new(0));
    let llm_hits = Arc::new(AtomicUsize::new(0));
    let tts_hits = Arc::new(AtomicUsize::new(0));
    let fail_tts_seed = Arc::new(AtomicBool::new(false));
    let slow_llm = Arc::new(AtomicBool::new(false));

    let asr_h = asr_hits.clone();
    let jev_h = jev_hits.clone();
    let llm_h = llm_hits.clone();
    let tts_h = tts_hits.clone();
    let fail_seed_bg = fail_tts_seed.clone();
    let slow_llm_bg = slow_llm.clone();
    let wav_bytes = make_speech_like_wav(16_000, 600);

    let fake_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = fake_listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in fake_listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let header_end = loop {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break 0;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            if header_end == 0 {
                continue;
            }
            let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
            let content_len = head
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            while buf.len() < header_end + content_len {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let first_line = head.lines().next().unwrap_or("");
            if first_line.contains("/audio/speech") {
                tts_h.fetch_add(1, Ordering::SeqCst);
                if fail_seed_bg.load(Ordering::Acquire) {
                    let body = br#"{"error":{"message":"tts down"}}"#;
                    let resp = format!(
                        "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        wav_bytes.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(&wav_bytes);
                }
            } else if first_line.contains("/audio/transcriptions") {
                asr_h.fetch_add(1, Ordering::SeqCst);
                let body = r#"{"text":"你好，三毫米椴木刻字一般要注意什么？"}"#.as_bytes();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            } else if first_line.contains("/systemone") || first_line.contains("/decisions") {
                jev_h.fetch_add(1, Ordering::SeqCst);
                let body = serde_json::json!({
                    "answers": {
                        "quick_read": {"type": "choice", "choice": "none", "confidence": 0.99},
                        "tool_laser_query": {"type": "noul", "noul": 0.1},
                        "tool_laser_generate": {"type": "noul", "noul": 0.1},
                        "tool_laser_control": {"type": "noul", "noul": 0.1},
                        "tool_info_plugin": {"type": "noul", "noul": 0.1},
                        "tool_home_agent": {"type": "noul", "noul": 0.1},
                        "tool_music_device": {"type": "noul", "noul": 0.1},
                        "mem_0": {"type": "noul", "noul": 0.8},
                    }
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            } else if first_line.contains("/chat/completions") {
                llm_h.fetch_add(1, Ordering::SeqCst);
                if slow_llm_bg.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(400));
                }
                // 返回 5 句明显分隔的中文长句，检验 AI 模式最多合成 3 句、桌面模式不截断
                let content = "第一句请注意调好焦距并放平木板。第二句三毫米椴木刻字建议中等速度和较低功率。第三句记得先走边框确认图案不会超界。第四句雕刻时打开排风并戴好护目镜。第五句结束后检查边缘有没有焦痕。";
                let sse = format!(
                    "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{content}\"}}}}]}}\n\ndata: [DONE]\n\n"
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    sse.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(sse.as_bytes());
            }
        }
    });

    let fake_base = format!("http://{fake_addr}/v1");
    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_local.vad = false;
    vs.builtin_local.asr = false;
    vs.builtin_local.tts = false;
    vs.builtin_local.jev_filter_enabled = true;
    vs.builtin_local.jev_model = "typesafe/jev-1.14".into();
    moss_voice::settings::save(&settings_file, &vs).unwrap();

    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceAsr,
        ProviderProtocolFamily::LocalGateway,
        &fake_base,
        None,
        "whisper-1",
        moss_ai_protocol::registry::SlotExtras::default(),
    );
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceJev,
        ProviderProtocolFamily::LocalGateway,
        &fake_base,
        None,
        "onejev_1_6_4b",
        moss_ai_protocol::registry::SlotExtras::default(),
    );
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &fake_base,
        None,
        "chain-llm",
        moss_ai_protocol::registry::SlotExtras::default(),
    );
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::LocalGateway,
        &fake_base,
        None,
        "tts-1",
        moss_ai_protocol::registry::SlotExtras {
            voice: Some("alloy".into()),
            speed: Some(1.0),
            ..Default::default()
        },
    );

    let enabled = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = enabled["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let base = format!("http://127.0.0.1:{port}");
    let client = blocking_client();

    // 1. manifest 中 ai.chain 全云端预扣 10（种子 1 + 识别 2 + 粗筛 1 + 大模型 3 + 合成 3）
    let manifest: Value = client
        .get(format!("{base}/debug/v1/manifest"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let chain_meta = manifest["tests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "ai.chain")
        .unwrap();
    assert_eq!(chain_meta["available"], true);
    assert_eq!(chain_meta["reserve"], 10);

    // 2. 不传 accept_cost -> 403 cost_not_accepted，0 外发、0 预扣
    let no_cost = client
        .post(format!("{base}/debug/v1/voice/chain-test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": false}))
        .send()
        .unwrap();
    assert_eq!(no_cost.status(), 403);
    assert_eq!(
        no_cost.json::<Value>().unwrap()["error"],
        "cost_not_accepted"
    );
    assert_eq!(asr_hits.load(Ordering::SeqCst), 0);
    assert_eq!(tts_hits.load(Ordering::SeqCst), 0);

    // 3. 带 accept_cost:true 跑免麦全云端整链：
    //    - HTTP 200，ok=true，恰好 5 步，含 prepare_ms / first_audio_ms / llm.first_token_ms / recognized_chars / reply_chars
    //    - 不含音频、识别原文、回复原文、URL
    //    - 尾步 TTS 最多 3 句（含种子 1 次共 ≤ 4 次），总上游请求 <= 预扣 10 次
    //    - 不写 voice-scheme-latencies.json
    let scheme_file = temp.path().join("voice-scheme-latencies.json");
    assert!(!scheme_file.exists());
    let ok_res = client
        .post(format!("{base}/debug/v1/voice/chain-test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(ok_res.status(), 200);
    let body: Value = ok_res.json().unwrap();
    let body_text = serde_json::to_string(&body).unwrap();
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["failed_step"], Value::Null);
    assert_eq!(body["input_source"], "synthesized");
    assert!(body["prepare_ms"].as_u64().is_some());
    assert!(body["first_audio_ms"].as_u64().is_some());
    assert!(body["recognized_chars"].as_u64().unwrap() > 0);
    assert!(body["reply_chars"].as_u64().unwrap() > 0);
    assert_eq!(body["quota"]["reserved"], 10);
    assert_eq!(body["quota"]["remaining"], 90);
    let steps = body["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 5);
    assert_eq!(
        steps
            .iter()
            .map(|s| s["key"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["vad", "asr", "jev", "llm", "tts"]
    );
    for st in steps {
        assert_eq!(st["status"], "passed", "{st}");
    }
    assert!(
        steps[3]["first_token_ms"].as_u64().is_some(),
        "llm 应给出结构化首字耗时"
    );
    assert!(
        steps[4]["first_token_ms"].as_u64().is_some(),
        "tts 应给出首块耗时"
    );
    // 脱敏校验：不含音频、原文或 URL
    assert!(!body_text.contains("第一句请注意"), "绝不能返回回复原文");
    assert!(!body_text.contains("三毫米椴木刻字"), "绝不能返回识别原文");
    assert!(!body_text.contains("data:audio"), "绝不能返回音频");
    assert!(!body_text.contains(&fake_base), "绝不能返回上游 URL");
    // 实际请求次数 <= 预扣（种子 1 + 尾步最多 3 句 = 4 次 TTS；ASR 1；Jev 1；LLM 1；合计 7 <= 10）
    let tts_count = tts_hits.load(Ordering::SeqCst);
    assert!(
        tts_count <= 4,
        "AI 整链尾步最多合成 3 句（含种子共 ≤ 4 次），实际 TTS 请求 {tts_count}"
    );
    let total_upstream = asr_hits.load(Ordering::SeqCst)
        + jev_hits.load(Ordering::SeqCst)
        + llm_hits.load(Ordering::SeqCst)
        + tts_count;
    assert!(
        total_upstream <= 10,
        "总上游请求 {total_upstream} 不得超过预扣 10"
    );
    assert!(
        !scheme_file.exists(),
        "AI 整链不得写入 voice-scheme-latencies.json"
    );

    // 4. 种子录音失败：单独表达 failed_step: "seed"，五步全部 not_run
    fail_tts_seed.store(true, Ordering::Release);
    let seed_fail = client
        .post(format!("{base}/debug/v1/voice/chain-test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(seed_fail.status(), 200);
    let seed_body: Value = seed_fail.json().unwrap();
    assert_eq!(seed_body["ok"], false);
    assert_eq!(seed_body["failed_step"], "seed");
    for st in seed_body["steps"].as_array().unwrap() {
        assert_eq!(
            st["status"], "not_run",
            "种子失败时五步均须为 not_run：{st}"
        );
    }
    fail_tts_seed.store(false, Ordering::Release);

    // 5. 总时限超时：短总时限在 slow_llm 期间中断并返回 category = timeout
    slow_llm.store(true, Ordering::Release);
    let timeout_out = builtin
        .run_chain_test_with_options(
            &serde_json::json!({}),
            ChainTestOptions {
                max_tts_sentences: Some(3),
                total_timeout: Some(Duration::from_millis(120)),
                cancel_rx: None,
                record_scheme_latency: false,
                disable_http_retries: true,
                skip_unbound_jev: true,
                check_vram_conflict: true,
                expected_registry_revision: None,
                frozen_snapshot: None,
                before_outbound: None,
            },
        )
        .unwrap();
    assert!(!timeout_out.structured.ok);
    let failed_key = timeout_out.structured.failed_step.as_deref().unwrap();
    let failed_step = timeout_out
        .structured
        .steps
        .iter()
        .find(|s| s.key == failed_key)
        .unwrap();
    assert_eq!(
        failed_step.category,
        Some(laser_runtime::provider_registry::SlotProbeErrorCategory::Timeout)
    );
    slow_llm.store(false, Ordering::Release);

    // 6. 显存冲突保护：已有重型合成占用显存时返回 409 vram_conflict（0 预扣）
    let mut vs_clone = moss_voice::settings::load(&settings_file);
    vs_clone.builtin_local.managed_indextts = true;
    moss_voice::settings::save(&settings_file, &vs_clone).unwrap();
    builtin
        .heavy_tts_conflict_for_test
        .store(true, Ordering::Release);
    let quota_before_vram = builtin.status()["debug_inject"]["quota"]["reserved"]
        .as_u64()
        .unwrap();
    let vram_res = client
        .post(format!("{base}/debug/v1/voice/chain-test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(vram_res.status(), 409);
    assert_eq!(vram_res.json::<Value>().unwrap()["error"], "vram_conflict");
    assert_eq!(
        builtin.status()["debug_inject"]["quota"]["reserved"]
            .as_u64()
            .unwrap(),
        quota_before_vram
    );
    builtin
        .heavy_tts_conflict_for_test
        .store(false, Ordering::Release);
    vs_clone.builtin_local.managed_indextts = false;
    moss_voice::settings::save(&settings_file, &vs_clone).unwrap();

    // 7. 桌面按钮 chain_test 原行为与返回字段不变（含 audio_data_url、reply_text、recognized_text，且写方案估算文件）
    let tts_before_desktop = tts_hits.load(Ordering::SeqCst);
    let desktop_out = builtin.chain_test(&serde_json::json!({})).unwrap();
    assert_eq!(desktop_out["section"], "chain");
    assert_eq!(desktop_out["ok"], true, "{desktop_out}");
    assert!(
        desktop_out["reply_text"]
            .as_str()
            .unwrap()
            .contains("第一句请注意")
    );
    assert!(
        desktop_out["recognized_text"]
            .as_str()
            .unwrap()
            .contains("三毫米椴木")
    );
    assert!(
        desktop_out["reply_audio_data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:audio/wav;base64,")
    );
    assert!(desktop_out["steps"]["vad"]["ok"].as_bool().unwrap());
    assert!(desktop_out["steps"]["tts"]["ok"].as_bool().unwrap());
    assert!(
        tts_hits.load(Ordering::SeqCst) - tts_before_desktop >= 5,
        "桌面按钮不截断 3 句上限（种子 1 + 全部 5 句）"
    );
    assert!(
        scheme_file.is_file(),
        "桌面按钮照常写回 voice-scheme-latencies.json"
    );

    builtin.shutdown();
}

/// 端到端联调：用真实宿主 127.0.0.1 调试监听 + 假上游运行真实 `node scripts/ai-test.mjs run ai.slot` 与 `run ai.chain`，
/// 证明 CLI 命令、validateDebugResponse 契约校验与后端真实实现完全对齐（仅联调证据，非真实云端实测）。
#[test]
fn e2e_real_host_listener_with_ai_test_cli_slot_and_chain() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::process::Command;

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let wav_bytes = make_speech_like_wav(16_000, 600);
    let fake_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = fake_listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in fake_listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let header_end = loop {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break 0;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            if header_end == 0 {
                continue;
            }
            let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
            let content_len = head
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            while buf.len() < header_end + content_len {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let first_line = head.lines().next().unwrap_or("");
            let req_body = String::from_utf8_lossy(&buf[header_end..]);
            if first_line.starts_with("GET /v1/models") {
                let body = br#"{"data":[{"id":"demo-img"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            } else if first_line.contains("/audio/speech") {
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav_bytes.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&wav_bytes);
            } else if first_line.contains("/audio/transcriptions") {
                let body = r#"{"text":"你好，三毫米椴木怎么刻字？"}"#.as_bytes();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            } else if first_line.contains("/systemone") || first_line.contains("/decisions") {
                let body = serde_json::json!({
                    "answers": {
                        "quick_read": {"type": "choice", "choice": "none", "confidence": 0.99},
                        "tool_laser_query": {"type": "noul", "noul": 0.1},
                        "tool_laser_generate": {"type": "noul", "noul": 0.1},
                        "tool_laser_control": {"type": "noul", "noul": 0.1},
                        "tool_info_plugin": {"type": "noul", "noul": 0.1},
                        "tool_home_agent": {"type": "noul", "noul": 0.1},
                        "tool_music_device": {"type": "noul", "noul": 0.1},
                        "mem_0": {"type": "noul", "noul": 0.8},
                    }
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            } else if first_line.contains("/chat/completions") {
                let sse = if req_body.contains("get_time") {
                    "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"get_time\",\"arguments\":\"\"}}]}}]}\n\ndata: [DONE]\n\n"
                } else {
                    "data: {\"choices\":[{\"delta\":{\"content\":\"三毫米椴木刻字建议用中等速度并保持通风。\"}}]}\n\ndata: [DONE]\n\n"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    sse.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(sse.as_bytes());
            }
        }
    });

    let fake_base = format!("http://{fake_addr}/v1");
    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_local.vad = false;
    vs.builtin_local.asr = false;
    vs.builtin_local.tts = false;
    vs.builtin_local.jev_filter_enabled = true;
    vs.builtin_local.jev_model = "typesafe/jev-1.14".into();
    moss_voice::settings::save(&settings_file, &vs).unwrap();

    for (slot, model) in [
        (ModelSlotKind::DrawImage, "demo-img"),
        (ModelSlotKind::VoiceLlm, "e2e-llm"),
        (ModelSlotKind::VoiceAsr, "whisper-1"),
        (ModelSlotKind::VoiceJev, "onejev_1_6_4b"),
        (ModelSlotKind::VoiceTts, "tts-1"),
    ] {
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            slot,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            model,
            if slot == ModelSlotKind::VoiceTts {
                moss_ai_protocol::registry::SlotExtras {
                    voice: Some("alloy".into()),
                    speed: Some(1.0),
                    ..Default::default()
                }
            } else {
                moss_ai_protocol::registry::SlotExtras::default()
            },
        );
    }

    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();

    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let script = repo_root.join("scripts/ai-test.mjs");

    // 1. node scripts/ai-test.mjs run ai.slot --slot voice_llm --count 2 --accept-cost --json
    let slot_out = Command::new("node")
        .arg(&script)
        .args([
            "run",
            "ai.slot",
            "--slot",
            "voice_llm",
            "--count",
            "2",
            "--accept-cost",
            "--runtime-dir",
            temp.path().to_str().unwrap(),
            "--json",
        ])
        .current_dir(repo_root)
        .output()
        .expect("spawn node ai-test.mjs ai.slot");
    let slot_stdout = String::from_utf8_lossy(&slot_out.stdout);
    let slot_stderr = String::from_utf8_lossy(&slot_out.stderr);
    assert!(
        slot_out.status.success(),
        "ai.slot CLI 失败（code={:?}）\nstdout: {slot_stdout}\nstderr: {slot_stderr}",
        slot_out.status.code()
    );
    let slot_json: Value = serde_json::from_str(slot_stdout.trim()).unwrap();
    println!("E2E ai.slot stdout: {}", slot_stdout.trim());
    assert_eq!(slot_json["exit_code"], 0, "{slot_stdout}");
    assert_eq!(slot_json["results"][0]["status"], "passed");
    assert_eq!(slot_json["results"][0]["passed_samples"], 2);

    // 2. node scripts/ai-test.mjs run ai.chain --count 1 --accept-cost --json
    let chain_out = Command::new("node")
        .arg(&script)
        .args([
            "run",
            "ai.chain",
            "--count",
            "1",
            "--accept-cost",
            "--runtime-dir",
            temp.path().to_str().unwrap(),
            "--json",
        ])
        .current_dir(repo_root)
        .output()
        .expect("spawn node ai-test.mjs ai.chain");
    let chain_stdout = String::from_utf8_lossy(&chain_out.stdout);
    let chain_stderr = String::from_utf8_lossy(&chain_out.stderr);
    assert!(
        chain_out.status.success(),
        "ai.chain CLI 失败（code={:?}）\nstdout: {chain_stdout}\nstderr: {chain_stderr}",
        chain_out.status.code()
    );
    let chain_json: Value = serde_json::from_str(chain_stdout.trim()).unwrap();
    println!("E2E ai.chain stdout: {}", chain_stdout.trim());
    assert_eq!(chain_json["exit_code"], 0, "{chain_stdout}");
    assert_eq!(chain_json["results"][0]["status"], "passed");
    assert_eq!(chain_json["results"][0]["passed_samples"], 1);

    builtin.shutdown();
}

#[test]
fn item2_reopen_while_old_listener_draining_keeps_new_port_protected() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 开启第一代监听 A
    let st1 = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port_a = st1["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token_a = read_debug_token(temp.path());

    // 挂起一个慢上游请求，让第一代监听 A 的 graceful shutdown 推迟退出
    let hang_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let hang_addr = hang_listener.local_addr().unwrap();
    let hang_entered = Arc::new(AtomicBool::new(false));
    let hang_entered_bg = hang_entered.clone();
    let hang_release = Arc::new(AtomicBool::new(false));
    let hang_release_bg = hang_release.clone();
    std::thread::spawn(move || {
        if let Ok((mut s, _)) = hang_listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            hang_entered_bg.store(true, Ordering::SeqCst);
            while !hang_release_bg.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
            let body = br#"{"answers":{}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(resp.as_bytes());
            let _ = s.write_all(body);
        }
    });
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceJev,
        ProviderProtocolFamily::LocalGateway,
        &format!("http://{hang_addr}/v1"),
        None,
        "onejev_1_6_4b",
        moss_ai_protocol::registry::SlotExtras::default(),
    );

    let token_a_bg = token_a.clone();
    let inflight = std::thread::spawn(move || {
        let _ = blocking_client()
            .post(format!(
                "http://127.0.0.1:{port_a}/debug/v1/ai/slots/voice_jev/test"
            ))
            .header("Authorization", format!("Bearer {token_a_bg}"))
            .json(&serde_json::json!({"accept_cost": true}))
            .send();
    });
    let dl = std::time::Instant::now() + Duration::from_secs(3);
    while !hang_entered.load(Ordering::SeqCst) {
        assert!(std::time::Instant::now() < dl);
        std::thread::sleep(Duration::from_millis(10));
    }

    // 测试进行中关开关：旧监听 A 释放监听 socket 后仍在排空旧连接；
    // 立刻用同端口（模拟生产默认 18009）开启第二代监听 B，再放行旧请求让旧监听 A 退出收尾。
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
        .unwrap();
    let new_exp = unix_now_secs() + 3600;
    let port_b = builtin
        .ensure_host_debug_listener(port_a, new_exp)
        .expect("同端口重开第二代监听 B 应成功");
    assert_eq!(
        port_b, port_a,
        "生产默认端口 18009 场景下新旧两代可能复用同一端口"
    );
    builtin.sync_live_voice_ports_for(None);
    assert!(
        host.api_service.forbid_loopback_ports().contains(&port_b),
        "重开后新端口必须已加入自环保护"
    );

    hang_release.store(true, Ordering::SeqCst);
    let _ = inflight.join();
    // 给旧监听 A 的 drop 回调足够时间执行完毕
    std::thread::sleep(Duration::from_millis(150));

    assert!(
        host.api_service.forbid_loopback_ports().contains(&port_b),
        "旧监听 A 收尾退出绝不能清掉新监听 B（port={port_b}）的自环保护"
    );
    assert_eq!(builtin.bound_host_debug_api_port(), Some(port_b));

    // 过期瞬间竞态：把监听器定时到已过期（但不触发 on_expired 清理 debug_listener 槽位），
    // 等监听器自然退出后再立刻调用 ensure_host_debug_listener，绝不能复用已停监听！
    builtin.debug_gate.set_on_expired(None);
    builtin.debug_gate.enable(token_a, 1, 1);
    if let Ok(slot) = builtin.debug_listener.lock()
        && let Some(h) = slot.as_ref()
    {
        h.update_expires_at(1);
    }
    std::thread::sleep(Duration::from_millis(150));
    let fresh_exp = unix_now_secs() + 3600;
    let fresh_token = "a".repeat(64);
    builtin
        .debug_gate
        .enable(fresh_token.clone(), unix_now_secs(), fresh_exp);
    let port_c = builtin
        .ensure_host_debug_listener(0, fresh_exp)
        .expect("过期瞬间重开应重建新监听");
    let ok = blocking_client()
        .get(format!("http://127.0.0.1:{port_c}/debug/v1/manifest"))
        .header("Authorization", format!("Bearer {fresh_token}"))
        .send()
        .expect("过期瞬间重开的新监听必须存活可访问（绝不能拿到已停监听）");
    assert_eq!(ok.status(), 200);

    builtin.shutdown();
}

#[test]
fn item3_disable_switch_mid_chain_cancels_and_stops_further_upstream_calls() {
    use std::net::TcpListener;

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let wav = make_speech_like_wav(16_000, 600);
    let asr_entered = Arc::new(AtomicBool::new(false));
    let asr_entered_bg = asr_entered.clone();
    let asr_release = Arc::new(AtomicBool::new(false));
    let asr_release_bg = asr_release.clone();
    let llm_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let llm_hits_bg = llm_hits.clone();
    let tts_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let tts_hits_bg = tts_hits.clone();

    let fake = TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = fake.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in fake.incoming().flatten() {
            let mut stream = stream;
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let header_end = loop {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break 0;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            if header_end == 0 {
                continue;
            }
            let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
            let content_len = head
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            while buf.len() < header_end + content_len {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let first_line = head.lines().next().unwrap_or("");
            if first_line.contains("/audio/transcriptions") {
                asr_entered_bg.store(true, Ordering::SeqCst);
                while !asr_release_bg.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(15));
                }
                let body = r#"{"text":"你好，三毫米椴木怎么刻？"}"#.as_bytes();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            } else if first_line.contains("/chat/completions") {
                llm_hits_bg.fetch_add(1, Ordering::SeqCst);
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"好的。\"}}]}\n\ndata: [DONE]\n\n";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    sse.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(sse.as_bytes());
            } else if first_line.contains("/audio/speech") {
                tts_hits_bg.fetch_add(1, Ordering::SeqCst);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&wav);
            }
        }
    });

    let fake_base = format!("http://{fake_addr}/v1");
    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_local.vad = false;
    vs.builtin_local.asr = false;
    vs.builtin_local.tts = false;
    vs.builtin_local.jev_filter_enabled = false;
    moss_voice::settings::save(&settings_file, &vs).unwrap();

    for (slot, model) in [
        (ModelSlotKind::VoiceAsr, "whisper-1"),
        (ModelSlotKind::VoiceLlm, "cancel-llm"),
        (ModelSlotKind::VoiceTts, "tts-1"),
    ] {
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            slot,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            model,
            moss_ai_protocol::registry::SlotExtras {
                voice: (slot == ModelSlotKind::VoiceTts).then(|| "alloy".into()),
                speed: (slot == ModelSlotKind::VoiceTts).then_some(1.0),
                ..Default::default()
            },
        );
    }

    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_ws_port = 0;
    vs.builtin_http_port = 0;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let audio_b64 = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        make_speech_like_wav(16_000, 600),
    );

    let chain_done = Arc::new(AtomicBool::new(false));
    let chain_done_bg = chain_done.clone();
    let chain_thread = std::thread::spawn(move || {
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap();
        let _ = client
            .post(format!("http://127.0.0.1:{port}/debug/v1/voice/chain-test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({
                "accept_cost": true,
                "audio_wav_base64": audio_b64,
            }))
            .send();
        chain_done_bg.store(true, Ordering::SeqCst);
    });

    let dl = std::time::Instant::now() + Duration::from_secs(3);
    while !asr_entered.load(Ordering::SeqCst) {
        assert!(std::time::Instant::now() < dl, "ASR 未进入假上游");
        std::thread::sleep(Duration::from_millis(10));
    }

    // 整链在 ASR 挂起期间关闭调试开关：宿主必须立即向在途整链发取消信号（不等 ASR 放行，整链即刻结束），
    // 且放行 ASR 后绝不再发 LLM 或 TTS 请求。
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
        .unwrap();
    let cancel_dl = std::time::Instant::now() + Duration::from_secs(2);
    while !chain_done.load(Ordering::SeqCst) && std::time::Instant::now() < cancel_dl {
        std::thread::sleep(Duration::from_millis(20));
    }
    let cancelled_while_asr_hung = chain_done.load(Ordering::SeqCst);
    asr_release.store(true, Ordering::SeqCst);
    let _ = chain_thread.join();
    std::thread::sleep(Duration::from_millis(100));

    assert!(
        cancelled_while_asr_hung,
        "关闭调试开关时必须主动取消在途整链，不等上游超时"
    );
    assert_eq!(
        llm_hits.load(Ordering::SeqCst),
        0,
        "关闭调试开关后整链必须立即停止，不得继续发 LLM 请求"
    );
    assert_eq!(
        tts_hits.load(Ordering::SeqCst),
        0,
        "关闭调试开关后整链必须立即停止，不得继续发 TTS 请求"
    );
    builtin.shutdown();
}

#[test]
fn item5_desktop_chain_test_unaffected_by_ai_vram_conflict_gate() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_local.managed_indextts = true;
    moss_voice::settings::save(&settings_file, &vs).unwrap();

    builtin
        .heavy_tts_conflict_for_test
        .store(true, Ordering::Release);

    // 桌面按钮 chain_test 不启用 AI 显存冲突拦截（不会返回 409 vram_conflict）
    let desktop_res = builtin.chain_test(&serde_json::json!({}));
    assert!(
        !matches!(&desktop_res, Err(err) if err.code == "vram_conflict"),
        "桌面按钮 chain_test 行为不应受 AI 显存冲突预检改变，实际：{desktop_res:?}"
    );

    builtin.shutdown();
}

#[test]
fn item6_tts_synthesize_enforces_laser_and_voice_turn_gates_for_edge_and_local() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 绑定免费 EdgeTts
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::EdgeTts,
        "wss://127.0.0.1:9/edge",
        None,
        "zh-CN-XiaoxiaoNeural",
        moss_ai_protocol::registry::SlotExtras {
            voice: Some("zh-CN-XiaoxiaoNeural".into()),
            speed: Some(1.0),
            ..Default::default()
        },
    );
    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_ws_port = 0;
    vs.builtin_http_port = 0;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    builtin.start().unwrap();
    let base = format!("http://127.0.0.1:{port}");
    let client = blocking_client();

    // 激光忙碌 / 状态未知 / 真实对话活跃时，Edge（免费云端）与本地合成均必须返回 409
    for (model_id, label) in [("cloud", "EdgeTts"), ("kokoro", "local")] {
        *builtin.laser_job_probe_override.lock().unwrap() = Some(Some(true));
        let res_laser = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": model_id, "text": "你好"}))
            .send()
            .unwrap();
        assert_eq!(
            res_laser.status(),
            409,
            "{label} 在激光任务活跃时必须 409 拒绝，实际：{}",
            res_laser.status()
        );
        assert_eq!(
            res_laser.json::<Value>().unwrap()["error"],
            "laser_job_active"
        );

        *builtin.laser_job_probe_override.lock().unwrap() = Some(None);
        let res_unknown = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": model_id, "text": "你好"}))
            .send()
            .unwrap();
        assert_eq!(res_unknown.status(), 409, "{label} 激光状态未知必须 409");
        *builtin.laser_job_probe_override.lock().unwrap() = None;

        builtin
            .active_voice_turn_for_test
            .store(true, Ordering::Release);
        let res_voice = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": model_id, "text": "你好"}))
            .send()
            .unwrap();
        assert_eq!(res_voice.status(), 409, "{label} 真实对话活跃时必须 409");
        assert_eq!(
            res_voice.json::<Value>().unwrap()["error"],
            "voice_turn_active"
        );
        builtin
            .active_voice_turn_for_test
            .store(false, Ordering::Release);
    }

    // 重型本地合成（Qwen3-TTS）在显存冲突时返回 409 vram_conflict
    let qwen_spec = local_models::spec("qwen3_tts_0_6b").unwrap();
    let qwen_dir = local_models::install_path(builtin.models.root(), qwen_spec);
    fs::create_dir_all(&qwen_dir).unwrap();
    for rel in qwen_spec.required {
        let f = fs::File::create(qwen_dir.join(rel)).unwrap();
        if *rel == qwen_spec.path {
            f.set_len(qwen_spec.size).unwrap();
        }
    }
    builtin
        .heavy_tts_conflict_for_test
        .store(true, Ordering::Release);
    let vram_local = client
        .post(format!("{base}/debug/v1/tts/synthesize"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"model_id": "qwen3_tts_0_6b", "text": "你好"}))
        .send()
        .unwrap();
    assert_eq!(vram_local.status(), 409);
    assert_eq!(
        vram_local.json::<Value>().unwrap()["error"],
        "vram_conflict"
    );
    builtin
        .heavy_tts_conflict_for_test
        .store(false, Ordering::Release);

    builtin.shutdown();
}

#[test]
fn item7_ws_slot_probe_returns_null_http_status_and_local_tts_error_reports_local_source() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 1. 注入一个返回 http_status: None 的 WebSocket 槽位探针，核验调试接口如实返 null 而非编造 200
    struct NullStatusWsProbe;
    impl laser_runtime::provider_registry::VoiceSlotProbeRunner for NullStatusWsProbe {
        fn run(
            &self,
            _req: laser_runtime::provider_registry::VoiceSlotProbeRequest,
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
            Box::pin(async {
                let wav = moss_voice_providers::wav::encode_wav(&[100, -100], 16_000);
                let url = format!(
                    "data:audio/wav;base64,{}",
                    moss_voice::models::encode_base64(&wav)
                );
                Ok(laser_runtime::provider_registry::VoiceSlotProbeResult {
                    http_status: None,
                    elapsed_ms: 5,
                    message: "模型可用".into(),
                    warning: None,
                    audio_data_url: Some(url),
                    stages: None,
                })
            })
        }
    }
    host.api_service
        .set_voice_slot_probe_runner(Arc::new(NullStatusWsProbe));
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::EdgeTts,
        "wss://127.0.0.1:9/edge",
        None,
        "zh-CN-XiaoxiaoNeural",
        moss_ai_protocol::registry::SlotExtras {
            voice: Some("zh-CN-XiaoxiaoNeural".into()),
            speed: Some(1.0),
            ..Default::default()
        },
    );
    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_ws_port = 0;
    vs.builtin_http_port = 0;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let base = format!("http://127.0.0.1:{port}");
    let res = blocking_client()
        .post(format!("{base}/debug/v1/ai/slots/voice_tts/test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": false}))
        .send()
        .unwrap();
    assert_eq!(res.status(), 200);
    let body: Value = res.json().unwrap();
    assert_eq!(body["ok"], true);
    assert!(
        body["http_status"].is_null(),
        "WebSocket 协议无 HTTP 状态码时必须返回 null，绝不能编造 200：{body}"
    );

    // 2. 整链本地合成未安装（用真实录音绕过种子步骤，进入第 5 棒 TTS 构造失败）-> steps[tts].source 必须为 "local" 而非 "cloud"
    let fake = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = fake.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in fake.incoming().flatten() {
            let mut stream = stream;
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let header_end = loop {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break 0;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            if header_end == 0 {
                continue;
            }
            let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
            let content_len = head
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            while buf.len() < header_end + content_len {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let first_line = head.lines().next().unwrap_or("");
            if first_line.contains("/audio/transcriptions") {
                let body = r#"{"text":"测试本地合成来源"}"#.as_bytes();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            } else if first_line.contains("/chat/completions") {
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"你好。\"}}]}\n\ndata: [DONE]\n\n";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    sse.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(sse.as_bytes());
            }
        }
    });
    let fake_base = format!("http://{fake_addr}/v1");
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceAsr,
        ProviderProtocolFamily::LocalGateway,
        &fake_base,
        None,
        "whisper-1",
        moss_ai_protocol::registry::SlotExtras::default(),
    );
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &fake_base,
        None,
        "local-src-llm",
        moss_ai_protocol::registry::SlotExtras::default(),
    );
    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_local.vad = false;
    vs.builtin_local.asr = false;
    vs.builtin_local.jev_filter_enabled = false;
    vs.builtin_local.tts = true;
    vs.builtin_local.tts_model = "kokoro".into();
    // 启用未准备好的受管克隆（优先级高于云端绑定），触发第 5 棒本地克隆构造失败
    vs.builtin_local.managed_indextts = true;
    moss_voice::settings::save(&settings_file, &vs).unwrap();

    let audio_b64 = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        make_speech_like_wav(16_000, 600),
    );
    let out = builtin
        .run_chain_test_with_options(
            &serde_json::json!({"audio_wav_base64": audio_b64}),
            ChainTestOptions {
                max_tts_sentences: Some(3),
                total_timeout: Some(Duration::from_secs(10)),
                cancel_rx: None,
                record_scheme_latency: false,
                disable_http_retries: true,
                skip_unbound_jev: true,
                check_vram_conflict: false,
                expected_registry_revision: None,
                frozen_snapshot: None,
                before_outbound: None,
            },
        )
        .unwrap();
    assert_eq!(out.structured.failed_step.as_deref(), Some("tts"));
    let tts_step = out
        .structured
        .steps
        .iter()
        .find(|s| s.key == "tts")
        .unwrap();
    assert_eq!(
        tts_step.source,
        Some("local"),
        "本地/受管克隆合成构造失败时 source 必须如实标为 local，实际：{tts_step:?}"
    );

    builtin.shutdown();
}

#[test]
fn item8_explicit_slot_model_must_be_in_shared_candidate_list_else_404_zero_outbound() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_bg = hits.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                sse.len()
            );
            let _ = s.write_all(resp.as_bytes());
        }
    });
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &format!("http://{addr}/v1"),
        None,
        "registered-model-a",
        moss_ai_protocol::registry::SlotExtras::default(),
    );
    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let base = format!("http://127.0.0.1:{port}");
    let client = blocking_client();

    let listed: Value = client
        .get(format!("{base}/debug/v1/ai/models?slot=voice_llm"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let pid = listed["models"][0]["provider_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 指定未登记在账本或绑定中的任意模型名 -> 404 model_not_found，0 外发、0 预扣
    let bad = client
        .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "accept_cost": true,
            "provider_id": pid,
            "model_id": "unregistered-random-model-xyz",
        }))
        .send()
        .unwrap();
    assert_eq!(
        bad.status(),
        404,
        "未登记在候选列表里的模型必须返回 404 model_not_found，实际：{}",
        bad.status()
    );
    assert_eq!(bad.json::<Value>().unwrap()["error"], "model_not_found");
    assert_eq!(hits.load(Ordering::SeqCst), 0, "拒测必须 0 外发");
    assert_eq!(
        builtin.status()["debug_inject"]["quota"]["reserved"],
        0,
        "拒测必须 0 预扣"
    );

    builtin.shutdown();
}

#[test]
fn polish_glued_path_redaction_quota_high_water_and_token_restore_bounds() {
    // 1. 粘连路径与 Windows 路径脱敏
    let glued = scrub_and_truncate_debug_text(
        r#"读取失败：/Users/alice/secret.txt 与(/home/bob/data.db)及路径:C:\Users\alice\cfg.json和"D:/private/a.txt"，访问(https://secret.example.com/v1/x)"#,
        240,
    );
    assert!(
        !glued.contains("/Users/alice"),
        "未脱敏 macOS 粘连路径：{glued}"
    );
    assert!(
        !glued.contains("/home/bob"),
        "未脱敏 Linux 括号粘连路径：{glued}"
    );
    assert!(
        !glued.contains("C:\\Users\\alice"),
        "未脱敏 Windows 粘连路径：{glued}"
    );
    assert!(
        !glued.contains("D:/private"),
        "未脱敏 Windows 正斜杠路径：{glued}"
    );
    assert!(
        !glued.contains("secret.example.com"),
        "未脱敏括号粘连 URL：{glued}"
    );

    // 2. 配额内存高水位：磁盘文件被改小（reserved 从 12 改为 1）时取大值，绝不倒退
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let auth = builtin.current_debug_auth_grant_for_test();
    assert_eq!(
        builtin.reserve_debug_quota_for(auth, 12).unwrap().reserved,
        12
    );

    let quota_path = temp.path().join(DEBUG_QUOTA_REL);
    let mut q: Value = serde_json::from_slice(&fs::read(&quota_path).unwrap()).unwrap();
    q["reserved"] = serde_json::json!(1);
    fs::write(&quota_path, serde_json::to_vec(&q).unwrap()).unwrap();

    let after_tamper = builtin.reserve_debug_quota_for(auth, 1).unwrap();
    assert_eq!(
        after_tamper.reserved, 13,
        "配额文件被改小时必须取内存高水位（12）再加 1 = 13，实际：{after_tamper:?}"
    );

    // 3. 令牌恢复时间边界：未来 issued_at 或有效期超过 24 小时一律拒绝恢复
    builtin.shutdown();
    let now = unix_now_secs();
    for (issued_at, expires_at, label) in [
        (now + 3600, now + 7200, "未来 issued_at"),
        (
            now.saturating_sub(10),
            now + 48 * 3600,
            "有效期超过 24 小时",
        ),
    ] {
        let meta_path = temp.path().join(DEBUG_META_REL);
        let bad_meta = serde_json::json!({
            "host": "127.0.0.1",
            "port": 18009,
            "issued_at": issued_at,
            "expires_at": expires_at,
            "token_file": DEBUG_TOKEN_REL,
        });
        fs::write(&meta_path, serde_json::to_vec(&bad_meta).unwrap()).unwrap();
        let host_bad = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let b_bad = init(Some(host_bad)).0.unwrap();
        assert_eq!(
            b_bad.status()["debug_inject"]["enabled"],
            false,
            "{label} 必须拒绝恢复并作废令牌"
        );
        b_bad.shutdown();
        // 重写设置与令牌供下一轮测试
        let _ = moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_local.debug_text_inject_enabled = true;
            Ok(())
        });
        let _ = fs::create_dir_all(temp.path().join(DEBUG_DIR_REL));
        let _ = fs::write(
            temp.path().join(DEBUG_TOKEN_REL),
            format!("{}\n", "b".repeat(64)),
        );
    }
}

#[test]
fn polish_jev_connectivity_vs_timeout_and_manifest_tts_paid_consistency() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 绑定 LocalGateway 到 voice_tts -> tts_bench 列表与 manifest voice.tts 必须均视为可能计费（paid=true / reserve=1）
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::LocalGateway,
        "http://127.0.0.1:9/v1",
        None,
        "tts-1",
        moss_ai_protocol::registry::SlotExtras {
            voice: Some("alloy".into()),
            speed: Some(1.0),
            ..Default::default()
        },
    );
    use moss_voice_server::DebugTtsBenchControl as _;
    let ctrl = super::tts_bench::DesktopTtsBenchControl::new(Arc::downgrade(&builtin));
    let overview = ctrl.list_models().unwrap();
    let cloud_entry = overview.models.iter().find(|m| m.id == "cloud").unwrap();
    assert!(
        cloud_entry.paid,
        "离线合成列表中的 LocalGateway 必须与实际预扣一致标为 paid=true"
    );

    let manifest = builtin.build_debug_manifest();
    let tts_test = manifest["tests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "voice.tts")
        .unwrap();
    assert_ne!(
        tts_test["may_bill"], "no",
        "已配置付费/未知计费云端合成时，manifest voice.tts 必须如实标注可能收费：{tts_test}"
    );
    assert_eq!(tts_test["reserve"], 1, "{tts_test}");

    // Jev 连接被拒 -> 结构化分类必须为 connectivity（不能落成 unknown）
    let dead_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceJev,
        ProviderProtocolFamily::LocalGateway,
        &format!("http://127.0.0.1:{dead_port}/v1"),
        None,
        "onejev_1_6_4b",
        moss_ai_protocol::registry::SlotExtras::default(),
    );
    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let jev_res: Value = blocking_client()
        .post(format!(
            "http://127.0.0.1:{port}/debug/v1/ai/slots/voice_jev/test"
        ))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": true}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(jev_res["ok"], false);
    assert_eq!(
        jev_res["error"]["category"], "connectivity",
        "Jev 连不上必须归类 connectivity 而非 unknown：{jev_res}"
    );

    builtin.shutdown();
}

fn install_stub_tts_model(builtin: &BuiltinVoice, model_id: &str) {
    let spec = local_models::spec(model_id).unwrap();
    let dir = local_models::install_path(builtin.models.root(), spec);
    fs::create_dir_all(&dir).unwrap();
    for rel in spec.required {
        let f = fs::File::create(dir.join(rel)).unwrap();
        if *rel == spec.path {
            f.set_len(spec.size).unwrap();
        }
    }
}

#[cfg(unix)]
fn install_fake_speech_script(builtin: &BuiltinVoice, script_body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = builtin.models.speech_runtime_root().join("speech");
    fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("speech");
    fs::write(&bin, script_body).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

#[test]
fn round2_m1_heavy_local_tts_bench_must_not_deadlock_and_switches_models_cleanly() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_ws_port = 0;
    vs.builtin_http_port = 0;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    builtin.start().unwrap();

    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let base = format!("http://127.0.0.1:{port}");

    // 真实路径：绝不开 heavy_tts_conflict_for_test，安装重型模型 qwen3_tts_0_6b
    install_stub_tts_model(&builtin, "qwen3_tts_0_6b");

    // 1. 不得自死锁：3 秒内必须返回响应（缺 speech 引擎应返回 409 local_runtime_missing，绝不能卡死）
    let (tx, rx) = std::sync::mpsc::channel();
    let base_c = base.clone();
    let tok_c = token.clone();
    std::thread::spawn(move || {
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let res = client
            .post(format!("{base_c}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {tok_c}"))
            .json(&serde_json::json!({"model_id": "qwen3_tts_0_6b", "text": "你好"}))
            .send()
            .map(|r| {
                (
                    r.status().as_u16(),
                    r.json::<Value>().unwrap_or(Value::Null),
                )
            });
        let _ = tx.send(res);
    });
    let (status, body) = rx
        .recv_timeout(Duration::from_secs(4))
        .expect("M1：重型本地合成走真实显存冲突检查时卡死（死锁）")
        .expect("M1：请求超时或断连（疑似死锁）");
    assert_eq!(status, 409, "无 speech 引擎应返 409：{body}");
    assert_eq!(body["error"], "local_runtime_missing", "{body}");

    // 2. Unix 下用真子进程桩验证：横评占着重型模型时外部显存检查能看见冲突，横评自己切模型时先放旧再起新不自拦
    #[cfg(unix)]
    {
        install_stub_tts_model(&builtin, "qwen3_tts_1_7b");
        // 假 speech：devices 立即退出；serve 输出 ready，收到合成请求返回一段合法 24kHz PCM
        let wav_b64 = {
            let pcm_bytes: Vec<u8> = vec![0u8; 4800];
            moss_voice::models::encode_base64(&pcm_bytes)
        };
        let script = format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"devices\" ]; then exit 0; fi\n\
             printf '{{\"type\":\"ready\"}}\\n'\n\
             while IFS= read -r line; do\n\
               id=$(printf '%s' \"$line\" | sed -n 's/.*\"id\":\"\\([^\"]*\\)\".*/\\1/p')\n\
               [ -z \"$id\" ] && id=1\n\
               printf '{{\"type\":\"chunk\",\"id\":\"%s\",\"seq\":0,\"pcm\":\"{wav_b64}\"}}\\n' \"$id\"\n\
               printf '{{\"type\":\"end\",\"id\":\"%s\"}}\\n' \"$id\"\n\
             done\n"
        );
        install_fake_speech_script(&builtin, &script);
        let client = blocking_client();

        let r1 = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": "qwen3_tts_0_6b", "text": "你好"}))
            .send()
            .unwrap();
        assert_eq!(
            r1.status(),
            200,
            "首次启动重型本地模型应成功：{}",
            r1.text().unwrap_or_default()
        );

        // 外部整链/真实对话视角必须看得到横评正在占用重型显存
        let ext_local = moss_voice::settings::BuiltinLocal {
            tts: true,
            tts_model: "qwen3_tts_1_7b".into(),
            ..Default::default()
        };
        let ext_err = builtin
            .precheck_chain_vram_conflict(&ext_local, false)
            .expect_err("横评存活着重型子进程时，外部整链/对话检查必须看到显存冲突");
        assert_eq!(ext_err.code, "vram_conflict");

        // 横评自己换另一款重型模型：先释放旧进程再起新进程，绝不能误拦自己
        let r2 = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": "qwen3_tts_1_7b", "text": "你好"}))
            .send()
            .unwrap();
        assert_eq!(
            r2.status(),
            200,
            "横评自己切换重型模型应先释旧再起新，不能误拦自己：{}",
            r2.text().unwrap_or_default()
        );
    }

    builtin.shutdown();
}

#[test]
fn round2_m2_reopen_switch_does_not_permanently_break_heavy_local_tts() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_ws_port = 0;
    vs.builtin_http_port = 0;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    builtin.start().unwrap();

    install_stub_tts_model(&builtin, "qwen3_tts_0_6b");
    #[cfg(unix)]
    {
        let script = "#!/bin/sh\n\
             if [ \"$1\" = \"devices\" ]; then exit 0; fi\n\
             sleep 0.1\n\
             printf '{\"type\":\"fatal\",\"error\":{\"message\":\"reached_real_spawn_after_reopen\"}}\\n'\n";
        install_fake_speech_script(&builtin, script);
    }

    // 开启 -> 关闭 -> 再开启（不重启语音服务）
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
        .unwrap();
    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    assert!(port > 0 && !token.is_empty(), "重开后应有调试端口和令牌");
    // 跨平台校验 stopping 标志未被关开关永久置真
    let bench_ctrl = builtin
        .debug_tts_bench
        .lock()
        .unwrap()
        .clone()
        .expect("语音运行中应存在 debug_tts_bench");
    assert!(
        !bench_ctrl.is_stopping_for_test(),
        "M2：关闭调试开关绝不能把横评控制器的 stopping 永久置真"
    );
    #[cfg(unix)]
    {
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap();
        let res = client
            .post(format!("http://127.0.0.1:{port}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": "qwen3_tts_0_6b", "text": "你好"}))
            .send()
            .expect("M2：重开后重型合成不得死锁或超时");
        let body: Value = res.json().unwrap();
        let msg = body["message"].as_str().unwrap_or("");
        assert!(
            msg.contains("reached_real_spawn_after_reopen"),
            "M2：关开关后重开，重型合成必须能走到真正启动子进程，不能因残留 stopping 永远报已取消：{body}"
        );
    }

    builtin.shutdown();
}

#[test]
fn round2_s2_disable_switch_broadcasts_cancel_and_does_not_hold_server_lock_waiting_worker() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_ws_port = 0;
    vs.builtin_http_port = 0;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    builtin.start().unwrap();
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();

    // 模拟在途测试取消通道 + 正在加载/占用横评 worker 锁的慢任务
    let auth = builtin.current_debug_auth_grant_for_test();
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let _active_cancel = builtin
        .register_active_ai_test_cancel_for(auth, cancel_tx)
        .unwrap();
    let bench_ctrl = builtin
        .debug_tts_bench
        .lock()
        .unwrap()
        .clone()
        .expect("语音运行中应存在 debug_tts_bench");
    let worker_held = bench_ctrl.lock_worker_for_test();

    let builtin_bg = builtin.clone();
    let disable_thread = std::thread::spawn(move || {
        builtin_bg
            .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
            .unwrap();
    });

    // 等待短时间让关开关跑到回收横评进程一步
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !*cancel_rx.borrow() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        *cancel_rx.borrow(),
        "S2：关开关必须在等待子进程回收前先广播取消信号"
    );
    // 即使横评 worker 锁尚未释放，server 锁也必须已经放开（绝不拿着 server 锁等模型加载结束）
    let mut server_free = false;
    let server_deadline = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < server_deadline {
        if builtin.server.try_lock().is_ok() {
            server_free = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(worker_held);
    disable_thread.join().unwrap();
    assert!(
        server_free,
        "S2：关开关回收子进程期间绝不能持有 server 锁阻塞状态查询与停服"
    );

    builtin.shutdown();
}

#[cfg(unix)]
#[test]
fn round2_s3_tts_bench_error_messages_are_scrubbed() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_ws_port = 0;
    vs.builtin_http_port = 0;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    builtin.start().unwrap();
    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());

    install_stub_tts_model(&builtin, "qwen3_tts_0_6b");
    let script = "#!/bin/sh\n\
         if [ \"$1\" = \"devices\" ]; then exit 0; fi\n\
         printf '{\"type\":\"fatal\",\"error\":{\"message\":\"模型文件不存在：/Users/张三/Library/Application Support/MOSS/qwen.gguf\"}}\\n'\n";
    install_fake_speech_script(&builtin, script);

    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(4))
        .build()
        .unwrap();
    let res = client
        .post(format!("http://127.0.0.1:{port}/debug/v1/tts/synthesize"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"model_id": "qwen3_tts_0_6b", "text": "你好"}))
        .send()
        .expect("S3：请求不应超时");
    assert_eq!(res.status(), 500);
    let body: Value = res.json().unwrap();
    let msg = body["message"].as_str().unwrap_or("");
    assert!(
        !msg.contains("/Users/")
            && !msg.contains("张三")
            && !msg.contains("Application Support")
            && !msg.contains("qwen.gguf"),
        "S3：离线合成报错不得原样泄露完整本机路径：{msg}"
    );
    assert!(
        msg.contains("<path>"),
        "S3：离线合成报错路径应脱敏为 <path>：{msg}"
    );

    builtin.shutdown();
}

#[test]
fn round2_m3_listener_exit_callback_waiting_on_server_lock_must_not_overwrite_new_port() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();

    // 按真实竞态顺序复现：先拿住 server 锁 -> 清空旧代端口 -> 启动退出回调并让它卡在 server 锁上
    // -> 在持有 server 锁期间登记新代端口并同步 -> 释放 server 锁让旧回调继续跑完 -> 新端口绝不能被旧列表覆盖
    let server_guard = builtin.server.lock().unwrap();
    builtin.debug_listener_live_ports.lock().unwrap().clear();
    let exit_cb = builtin.make_on_listener_exit_callback();
    exit_cb();
    // 等待退出回调后台线程启动并阻塞在 server 锁上（旧代码此处已提前把空列表抄走）
    std::thread::sleep(Duration::from_millis(80));

    let new_port: u16 = 19888;
    builtin
        .debug_listener_live_ports
        .lock()
        .unwrap()
        .insert(9999, new_port);
    builtin.sync_live_voice_ports_for(server_guard.as_ref());
    assert!(
        host.api_service.forbid_loopback_ports().contains(&new_port),
        "新端口刚登记时应在保护集合中"
    );

    // 放行等待在 server 锁上的旧监听退出回调
    drop(server_guard);
    std::thread::sleep(Duration::from_millis(120));

    assert!(
        host.api_service.forbid_loopback_ports().contains(&new_port),
        "M3：旧监听退出回调等在 server 锁上放行后，绝不能用旧端口列表覆盖新端口 {new_port}（实际：{:?}）",
        host.api_service.forbid_loopback_ports()
    );

    builtin.shutdown();
}

#[test]
fn round2_m4a_slow_body_upload_across_close_reopen_must_not_spend_new_quota() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_bg = hits.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        while let Ok((mut s, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                sse.len()
            );
            let _ = s.write_all(resp.as_bytes());
        }
    });
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &format!("http://{addr}/v1"),
        None,
        "m4-model",
        moss_ai_protocol::registry::SlotExtras::default(),
    );

    // 开启第 1 代开关
    let st1 = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port1 = st1["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token1 = read_debug_token(temp.path());

    // 用第 1 代令牌发请求头 + 半截请求体，让请求通过鉴权中间件后停在读请求体阶段
    let full_body = r#"{"accept_cost":true}"#;
    let split = full_body.len() / 2;
    let mut stream = TcpStream::connect(("127.0.0.1", port1)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let head = format!(
        "POST /debug/v1/ai/slots/voice_llm/test HTTP/1.1\r\n\
         Host: 127.0.0.1:{port1}\r\n\
         Authorization: Bearer {token1}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{}",
        full_body.len(),
        &full_body[..split]
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.flush().unwrap();
    std::thread::sleep(Duration::from_millis(80));

    // 请求体传到一半时关闭开关再重新开启（签发第 2 代新令牌与新 100 配额）
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
        .unwrap();
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();

    // 补发剩余半截请求体
    stream.write_all(&full_body.as_bytes()[split..]).unwrap();
    stream.flush().unwrap();
    let mut raw_resp = String::new();
    let _ = stream.read_to_string(&mut raw_resp);

    assert!(
        !raw_resp.starts_with("HTTP/1.1 200"),
        "M4a：旧令牌请求在关后重开后补完请求体绝不能返回 200：{raw_resp}"
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "M4a：旧令牌请求在关后重开后必须 0 外发，实际：{}",
        hits.load(Ordering::SeqCst)
    );
    assert_eq!(
        builtin.status()["debug_inject"]["quota"]["reserved"],
        0,
        "M4a：旧令牌请求绝不能扣用第 2 代新令牌配额（实际：{}）",
        builtin.status()["debug_inject"]["quota"]
    );

    builtin.shutdown();
}

#[test]
fn round2_m4b_reopen_and_expiry_cleanup_cancel_old_gen_without_touching_new_gen() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    // 第 1 代开启并登记旧代任务取消通道
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let old_token = read_debug_token(temp.path());
    let old_auth = builtin.current_debug_auth_grant_for_test();
    let (old_tx, old_rx) = tokio::sync::watch::channel(false);
    let _old_guard = builtin
        .register_active_ai_test_cancel_for(old_auth, old_tx)
        .unwrap();

    // 模拟第 1 代过期后用户抢先重开（不经过关闭，直接开启第 2 代）
    builtin.expire_debug_inject_for_test();
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let new_auth = builtin.current_debug_auth_grant_for_test();
    assert_ne!(old_auth.generation, new_auth.generation);
    let (new_tx, new_rx) = tokio::sync::watch::channel(false);
    let _new_guard = builtin
        .register_active_ai_test_cancel_for(new_auth, new_tx)
        .unwrap();

    assert!(
        *old_rx.borrow(),
        "M4b：重开开关时必须先取消第 1 代已登记任务"
    );
    assert!(!*new_rx.borrow(), "M4b：新代已登记任务绝不能被重开误取消");

    // 模拟旧代过期回调延迟到达时已有新令牌：必须精准取消旧代遗留任务，且绝不动新代任务或新令牌
    let (late_old_tx, late_old_rx) = tokio::sync::watch::channel(false);
    builtin
        .active_ai_test_cancels
        .lock()
        .unwrap()
        .push(ActiveAiTestCancelEntry {
            generation: old_auth.generation,
            tx: late_old_tx,
        });
    builtin.revoke_debug_inject_after_expiry(
        Some(&old_token),
        Some(old_auth.generation),
        moss_voice_server::BenchWindowCloseReason::TokenExpired,
        "调试令牌已失效",
    );
    assert!(
        *late_old_rx.borrow(),
        "M4b：延迟到达的旧代过期清理必须取消旧代已登记任务"
    );
    assert!(!*new_rx.borrow(), "M4b：旧代过期清理绝不能动新代已登记任务");
    assert_eq!(
        builtin.status()["debug_inject"]["enabled"],
        true,
        "M4b：旧代过期清理绝不能关闭已重开的新入口"
    );
    // 旧代 auth 试图直接预扣或登记必须被拒绝且 0 预扣
    assert_eq!(
        builtin
            .reserve_debug_quota_for(old_auth, 1)
            .unwrap_err()
            .http_status,
        401
    );
    assert_eq!(builtin.status()["debug_inject"]["quota"]["reserved"], 0);

    builtin.shutdown();
}

#[test]
fn round2_m4c_shutdown_window_disables_gate_before_cancel_and_preserves_disk_token() {
    let temp = tempfile::tempdir().unwrap();
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_bg = hits.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        while let Ok((mut s, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                sse.len()
            );
            let _ = s.write_all(resp.as_bytes());
        }
    });

    let token1 = {
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::LocalGateway,
            &format!("http://{addr}/v1"),
            None,
            "m4c-model",
            moss_ai_protocol::registry::SlotExtras::default(),
        );
        let st1 = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        let port1 = st1["debug_inject"]["port"].as_u64().unwrap() as u16;
        let token1 = read_debug_token(temp.path());

        let full_body = r#"{"accept_cost":true}"#;
        let split = full_body.len() / 2;
        let mut stream = TcpStream::connect(("127.0.0.1", port1)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let head = format!(
            "POST /debug/v1/ai/slots/voice_llm/test HTTP/1.1\r\n\
             Host: 127.0.0.1:{port1}\r\n\
             Authorization: Bearer {token1}\r\n\
             Content-Type: application/json\r\n\
             Content-Length: {}\r\n\
             Connection: close\r\n\r\n{}",
            full_body.len(),
            &full_body[..split]
        );
        stream.write_all(head.as_bytes()).unwrap();
        stream.flush().unwrap();
        std::thread::sleep(Duration::from_millis(80));

        // 退出窗口：触发 stop_debug_api_listener_for_shutdown（同时半截请求补齐剩余正文）
        let builtin_sd = builtin.clone();
        let sd_thread = std::thread::spawn(move || {
            builtin_sd.stop_debug_api_listener_for_shutdown();
        });
        std::thread::sleep(Duration::from_millis(50));

        stream.write_all(&full_body.as_bytes()[split..]).unwrap();
        stream.flush().unwrap();
        let mut raw_resp = String::new();
        let _ = stream.read_to_string(&mut raw_resp);
        sd_thread.join().unwrap();

        assert!(
            !raw_resp.starts_with("HTTP/1.1 200"),
            "M4c：退出程序窗口内补完的请求绝不能返回 200：{raw_resp}"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "M4c：退出窗口内绝不能发出任何上游请求"
        );
        builtin.shutdown();
        token1
    };

    // 磁盘令牌、元数据与配额文件完整保留，重启仍能恢复且已用为 0
    assert!(temp.path().join(DEBUG_TOKEN_REL).is_file());
    assert!(temp.path().join(DEBUG_QUOTA_REL).is_file());
    let host2 =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin2 = init(Some(host2)).0.unwrap();
    let st2 = builtin2.status();
    assert_eq!(st2["debug_inject"]["enabled"], true, "重启后应恢复令牌");
    assert_eq!(st2["debug_inject"]["quota"]["reserved"], 0);
    assert_eq!(read_debug_token(temp.path()), token1);
    builtin2.shutdown();
}

#[test]
fn round2_s1_mid_chain_registry_change_aborts_subsequent_cloud_outbound() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 生成合法 16 kHz 人声波形 WAV
    let mut pcm = vec![0i16; 16_000];
    for (i, sample) in pcm.iter_mut().enumerate().skip(1600).take(11_200) {
        let t = i as f32 / 16_000.0;
        *sample = ((t * 440.0 * std::f32::consts::TAU).sin() * 14_000.0) as i16;
    }
    let wav_bytes = moss_voice_providers::wav::encode_wav(&pcm, 16_000);
    let wav_b64 = moss_voice::models::encode_base64(&wav_bytes);

    let llm_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mutate_on_asr = Arc::new(AtomicBool::new(true));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = listener.local_addr().unwrap();
    let fake_base = format!("http://{fake_addr}/v1");
    let host_bg = host.clone();
    let fake_base_bg = fake_base.clone();
    let llm_hits_bg = llm_hits.clone();
    let mutate_flag = mutate_on_asr.clone();
    let wav_bg = wav_bytes.clone();
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            while let Ok(n) = stream.read(&mut tmp) {
                if n == 0 {
                    break;
                }
                req_buf.extend_from_slice(&tmp[..n]);
                if header_end.is_none()
                    && let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let head = String::from_utf8_lossy(&req_buf[..pos]);
                    for line in head.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = header_end
                    && req_buf.len() >= end + content_len
                {
                    break;
                }
            }
            let first_line = String::from_utf8_lossy(&req_buf)
                .lines()
                .next()
                .unwrap_or("")
                .to_owned();
            if first_line.contains("/audio/transcriptions") {
                // 整链中途（ASR 执行期间）篡改账本绑定，触发 registry_revision 递增
                if mutate_flag.swap(false, Ordering::SeqCst) {
                    super::super::registry_bridge::test_bind_quick_slot(
                        &host_bg,
                        ModelSlotKind::VoiceLlm,
                        ProviderProtocolFamily::LocalGateway,
                        &fake_base_bg,
                        None,
                        "mutated-mid-chain-llm",
                        moss_ai_protocol::registry::SlotExtras::default(),
                    );
                }
                let body = r#"{"text":"你好，请简短回答"}"#.as_bytes();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            } else if first_line.contains("/chat/completions") {
                llm_hits_bg.fetch_add(1, Ordering::SeqCst);
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"收到。\"}}]}\n\ndata: [DONE]\n\n";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                    sse.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            } else if first_line.contains("/audio/speech") {
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav_bg.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&wav_bg);
            }
        }
    });

    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_local.vad = false;
    vs.builtin_local.asr = false;
    vs.builtin_local.tts = false;
    vs.builtin_local.jev_filter_enabled = false;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    for (slot, model) in [
        (ModelSlotKind::VoiceAsr, "whisper-1"),
        (ModelSlotKind::VoiceLlm, "initial-llm"),
        (ModelSlotKind::VoiceTts, "tts-1"),
    ] {
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            slot,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            model,
            moss_ai_protocol::registry::SlotExtras {
                voice: Some("alloy".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );
    }

    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let res = blocking_client()
        .post(format!("http://127.0.0.1:{port}/debug/v1/voice/chain-test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "accept_cost": true,
            "audio_wav_base64": wav_b64,
        }))
        .send()
        .unwrap();
    assert_eq!(
        res.status(),
        409,
        "S1：整链中途账本变更必须中止后续云端外发并返回 409 config_changed，实际：{}",
        res.status()
    );
    let body: Value = res.json().unwrap();
    assert_eq!(body["error"], "config_changed", "{body}");
    assert_eq!(
        llm_hits.load(Ordering::SeqCst),
        0,
        "S1：整链中途改绑定后，后续大模型必须 0 外发"
    );

    // 桌面整链行为不变：即使中途账本变更，桌面按钮仍继续跑完不因 AI 修订锁中断
    mutate_on_asr.store(true, Ordering::SeqCst);
    let desktop_out = builtin
        .chain_test(&serde_json::json!({"audio_wav_base64": wav_b64}))
        .unwrap();
    assert_eq!(
        desktop_out["ok"], true,
        "S1：桌面整链不受 AI 入口账本修订中止门禁影响：{desktop_out}"
    );
    assert!(llm_hits.load(Ordering::SeqCst) >= 1);

    builtin.shutdown();
}

#[test]
fn round2_s4_path_redaction_covers_cjk_usernames_and_spaces() {
    let cases = [
        (
            "模型文件不存在：/Users/张三/moss/data.json，请重试",
            &["张三", "moss", "data.json", "/Users"][..],
            &["模型文件不存在：", "<path>", "，请重试"][..],
        ),
        (
            "读取 /Users/alice/Library/Application Support/MOSS/models/qwen.gguf 失败",
            &["alice", "Application", "Support", "MOSS", "qwen.gguf"][..],
            &["读取 ", "<path>"][..],
        ),
        (
            r"找不到 C:\Users\张三\AppData\Local\My App\bin\speech.exe（错误 2）",
            &["张三", "AppData", "My App", "speech.exe"][..],
            &["找不到 ", "<path>", "（错误 2）"][..],
        ),
        (
            r"加载 C:\Program Files (x86)\MOSS\a.bin，请检查",
            &["Program Files", "(x86)", "MOSS", "a.bin"][..],
            &["加载 ", "<path>", "，请检查"][..],
        ),
        (
            "错误 (/home/李四/桌面/项目 文件/a.txt)",
            &["李四", "桌面", "项目", "a.txt"][..],
            &["(<path>)"][..],
        ),
    ];
    for (raw, forbidden, required) in cases {
        let out = scrub_and_truncate_debug_text(raw, 240);
        for bad in forbidden {
            assert!(
                !out.contains(bad),
                "S4：路径脱敏不得残留敏感片段 `{bad}`\n原文：{raw}\n结果：{out}"
            );
        }
        for must in required {
            assert!(
                out.contains(must),
                "S4：路径脱敏应保留上下文或 <path> `{must}`\n原文：{raw}\n结果：{out}"
            );
        }
    }
}

#[test]
fn round2_s5_slot_probe_reports_real_http_status_not_hardcoded_200() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 所有 3 个槽位均让假上游返回真实的 HTTP 201 Created，验证后端传真实状态码而非写死 200
    let wav_bytes = moss_voice_providers::wav::encode_wav(&vec![1000i16; 3200], 16_000);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = listener.local_addr().unwrap();
    let wav_bg = wav_bytes.clone();
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            while let Ok(n) = stream.read(&mut tmp) {
                if n == 0 {
                    break;
                }
                req_buf.extend_from_slice(&tmp[..n]);
                if header_end.is_none()
                    && let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let head = String::from_utf8_lossy(&req_buf[..pos]);
                    for line in head.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = header_end
                    && req_buf.len() >= end + content_len
                {
                    break;
                }
            }
            let first_line = String::from_utf8_lossy(&req_buf)
                .lines()
                .next()
                .unwrap_or("")
                .to_owned();
            if first_line.contains("/chat/completions") {
                let body = r#"{"choices":[{"message":{"content":"OK"}}]}"#.as_bytes();
                let resp = format!(
                    "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            } else if first_line.contains("/audio/transcriptions") {
                let body = r#"{"text":"你好"}"#.as_bytes();
                let resp = format!(
                    "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            } else if first_line.contains("/audio/speech") {
                let resp = format!(
                    "HTTP/1.1 201 Created\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav_bg.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&wav_bg);
            }
        }
    });

    let fake_base = format!("http://{fake_addr}/v1");
    for (slot, model) in [
        (ModelSlotKind::DrawText, "draw-text-201"),
        (ModelSlotKind::VoiceAsr, "whisper-201"),
        (ModelSlotKind::VoiceTts, "tts-201"),
    ] {
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            slot,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            model,
            moss_ai_protocol::registry::SlotExtras {
                voice: Some("alloy".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );
    }

    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let client = blocking_client();

    for slot_name in ["draw_text", "voice_asr", "voice_tts"] {
        let body: Value = client
            .post(format!(
                "http://127.0.0.1:{port}/debug/v1/ai/slots/{slot_name}/test"
            ))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": true}))
            .send()
            .unwrap()
            .json()
            .unwrap();
        assert_eq!(body["ok"], true, "{slot_name}: {body}");
        assert_eq!(
            body["http_status"], 201,
            "S5：{slot_name} 必须返回真实状态码 201 而非写死的 200：{body}"
        );
    }

    builtin.shutdown();
}

#[test]
fn round2_s6_loopback_gateway_chain_steps_report_local_gateway_source() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let mut pcm = vec![0i16; 16_000];
    for (i, sample) in pcm.iter_mut().enumerate().skip(1600).take(11_200) {
        let t = i as f32 / 16_000.0;
        *sample = ((t * 440.0 * std::f32::consts::TAU).sin() * 14_000.0) as i16;
    }
    let wav_bytes = moss_voice_providers::wav::encode_wav(&pcm, 16_000);
    let wav_b64 = moss_voice::models::encode_base64(&wav_bytes);

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = listener.local_addr().unwrap();
    let wav_bg = wav_bytes.clone();
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            while let Ok(n) = stream.read(&mut tmp) {
                if n == 0 {
                    break;
                }
                req_buf.extend_from_slice(&tmp[..n]);
                if header_end.is_none()
                    && let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let head = String::from_utf8_lossy(&req_buf[..pos]);
                    for line in head.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = header_end
                    && req_buf.len() >= end + content_len
                {
                    break;
                }
            }
            let first_line = String::from_utf8_lossy(&req_buf)
                .lines()
                .next()
                .unwrap_or("")
                .to_owned();
            if first_line.contains("/audio/transcriptions") {
                let body = r#"{"text":"你好，请简短回答"}"#.as_bytes();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            } else if first_line.contains("/chat/completions") {
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"收到。\"}}]}\n\ndata: [DONE]\n\n";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                    sse.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            } else if first_line.contains("/audio/speech") {
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav_bg.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&wav_bg);
            }
        }
    });

    let fake_base = format!("http://{fake_addr}/v1");
    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_local.vad = false;
    vs.builtin_local.asr = false;
    vs.builtin_local.tts = false;
    vs.builtin_local.jev_filter_enabled = false;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    for (slot, model) in [
        (ModelSlotKind::VoiceAsr, "whisper-gw"),
        (ModelSlotKind::VoiceLlm, "llm-gw"),
        (ModelSlotKind::VoiceTts, "tts-gw"),
    ] {
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            slot,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            model,
            moss_ai_protocol::registry::SlotExtras {
                voice: Some("alloy".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );
    }

    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());

    // 计费与预扣判断不变（仍为 unknown、仍需预扣）
    let manifest: Value = blocking_client()
        .get(format!("http://127.0.0.1:{port}/debug/v1/manifest"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let chain_entry = manifest["tests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "ai.chain")
        .unwrap();
    assert_eq!(chain_entry["may_bill"], "unknown");
    assert!(chain_entry["reserve"].as_u64().unwrap() > 0);

    let body: Value = blocking_client()
        .post(format!("http://127.0.0.1:{port}/debug/v1/voice/chain-test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "accept_cost": true,
            "audio_wav_base64": wav_b64,
        }))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(body["ok"], true, "{body}");
    let steps = body["steps"].as_array().unwrap();
    let step_source = |k: &str| {
        steps
            .iter()
            .find(|s| s["key"] == k)
            .and_then(|s| s["source"].as_str())
            .unwrap_or("")
            .to_owned()
    };
    assert_eq!(step_source("vad"), "local");
    assert_eq!(
        step_source("llm"),
        "local_gateway",
        "S6：本机回环网关上的大模型来源必须标为 local_gateway，而非 cloud：{body}"
    );
    assert_eq!(step_source("asr"), "local_gateway", "{body}");
    assert_eq!(step_source("tts"), "local_gateway", "{body}");
    assert!(
        body["quota"]["reserved"].as_u64().unwrap() > 0,
        "S6：本机网关预扣配额规则不变：{body}"
    );

    builtin.shutdown();
}

#[test]
fn round3_item2_shutdown_disables_debug_gate_and_cancels_before_waiting_on_voice_stop() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let auth = builtin.current_debug_auth_grant_for_test();
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let _cancel_guard = builtin
        .register_active_ai_test_cancel_for(auth, cancel_tx)
        .unwrap();

    // 占住 server 锁让 shutdown() 里的 self.stop() 暂停等待，验证 shutdown() 一开始就已关门禁并广播取消
    let server_guard = builtin.server.lock().unwrap();
    let builtin_bg = builtin.clone();
    let shutdown_thread = std::thread::spawn(move || {
        builtin_bg.shutdown();
    });

    let deadline = std::time::Instant::now() + Duration::from_millis(600);
    while (builtin.debug_gate.is_enabled_valid() || !*cancel_rx.borrow())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let gate_closed_early = !builtin.debug_gate.is_enabled_valid();
    let grant_rejected_early = builtin.verify_debug_auth_grant(auth).is_err();
    let cancelled_early = *cancel_rx.borrow();

    drop(server_guard);
    shutdown_thread.join().unwrap();

    assert!(
        gate_closed_early && grant_rejected_early,
        "条目2：shutdown() 必须在等待停服前就立即在内存里关闭调试门禁"
    );
    assert!(
        cancelled_early,
        "条目2：shutdown() 必须在等待停服前就立即广播取消在途调试测试"
    );
    assert!(
        temp.path().join(DEBUG_TOKEN_REL).is_file(),
        "条目2：shutdown() 必须保留磁盘令牌供重启恢复"
    );
}

#[test]
fn round3_item3_disable_switch_still_reaps_worker_and_syncs_ports_when_settings_write_fails() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_ws_port = 0;
    vs.builtin_http_port = 0;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    builtin.start().unwrap();

    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    assert!(!token.is_empty(), "关闭前应已生成调试令牌");
    // 启动一个存活的假重型子进程放入横评缓存
    #[cfg(unix)]
    {
        install_stub_tts_model(&builtin, "qwen3_tts_0_6b");
        let wav_b64 = moss_voice::models::encode_base64(&vec![0u8; 4800]);
        let script = format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"devices\" ]; then exit 0; fi\n\
             printf '{{\"type\":\"ready\"}}\\n'\n\
             while IFS= read -r line; do\n\
               id=$(printf '%s' \"$line\" | sed -n 's/.*\"id\":\"\\([^\"]*\\)\".*/\\1/p')\n\
               [ -z \"$id\" ] && id=1\n\
               printf '{{\"type\":\"chunk\",\"id\":\"%s\",\"seq\":0,\"pcm\":\"{wav_b64}\"}}\\n' \"$id\"\n\
               printf '{{\"type\":\"end\",\"id\":\"%s\"}}\\n' \"$id\"\n\
             done\n"
        );
        install_fake_speech_script(&builtin, &script);
        let res = blocking_client()
            .post(format!("http://127.0.0.1:{port}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": "qwen3_tts_0_6b", "text": "你好"}))
            .send()
            .unwrap();
        assert_eq!(res.status(), 200);
        let bench_ctrl = builtin.debug_tts_bench.lock().unwrap().clone().unwrap();
        assert!(
            bench_ctrl.has_alive_heavy_worker(),
            "前置：缓存重型进程应存活"
        );
    }

    // 把 settings.json 替换成非空目录，强制 update_voice 写盘失败
    let _ = fs::remove_file(&settings_file);
    fs::create_dir_all(settings_file.join("blocker")).unwrap();

    let err = builtin
        .set_debug_text_inject_enabled(false)
        .expect_err("settings.json 写盘失败应返回错误");
    assert_eq!(err.code, "voice_settings_write_failed");

    // 即使设置写盘失败，也必须已完成横评子进程回收与自环端口同步
    #[cfg(unix)]
    {
        let bench_ctrl = builtin.debug_tts_bench.lock().unwrap().clone().unwrap();
        assert!(
            !bench_ctrl.has_alive_heavy_worker(),
            "条目3：关开关写盘失败后仍必须回收横评缓存子进程"
        );
    }
    assert!(
        !host.api_service.forbid_loopback_ports().contains(&port),
        "条目3：关开关写盘失败后仍必须等待监听退出并同步移除旧调试端口 {port}（实际：{:?}）",
        host.api_service.forbid_loopback_ports()
    );

    // 恢复目录避免 shutdown 异常
    let _ = fs::remove_dir_all(&settings_file);
    builtin.shutdown();
}

#[test]
fn round3_item4_pipe_separator_preserves_trailing_reason_after_local_path() {
    let raw =
        "加载失败：/Users/张三/Library/Application Support/MOSS/qwen.gguf | 显存不足，请换小模型";
    let out = scrub_and_truncate_debug_text(raw, 240);
    assert!(
        !out.contains("/Users/")
            && !out.contains("张三")
            && !out.contains("Application Support")
            && !out.contains("qwen.gguf"),
        "条目4：路径部分必须完整脱敏：{out}"
    );
    assert!(
        out.contains("<path>") && out.contains("| 显存不足，请换小模型"),
        "条目4：多行拼接分隔符 ` | ` 之后的失败原因不得被路径脱敏一起遮掉：{out}"
    );
}

#[test]
fn round3_item6_chain_checks_registry_revision_after_resolving_binding_before_outbound() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let mut pcm = vec![0i16; 16_000];
    for (i, sample) in pcm.iter_mut().enumerate().skip(1600).take(11_200) {
        let t = i as f32 / 16_000.0;
        *sample = ((t * 440.0 * std::f32::consts::TAU).sin() * 14_000.0) as i16;
    }
    let wav_bytes = moss_voice_providers::wav::encode_wav(&pcm, 16_000);
    let wav_b64 = moss_voice::models::encode_base64(&wav_bytes);

    let llm_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let llm_hits_bg = llm_hits.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = listener.local_addr().unwrap();
    let fake_base = format!("http://{fake_addr}/v1");
    let wav_bg = wav_bytes.clone();
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            while let Ok(n) = stream.read(&mut tmp) {
                if n == 0 {
                    break;
                }
                req_buf.extend_from_slice(&tmp[..n]);
                if header_end.is_none()
                    && let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let head = String::from_utf8_lossy(&req_buf[..pos]);
                    for line in head.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = header_end
                    && req_buf.len() >= end + content_len
                {
                    break;
                }
            }
            let first_line = String::from_utf8_lossy(&req_buf)
                .lines()
                .next()
                .unwrap_or("")
                .to_owned();
            if first_line.contains("/audio/transcriptions") {
                let body = r#"{"text":"你好，请简短回答"}"#.as_bytes();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            } else if first_line.contains("/chat/completions") {
                llm_hits_bg.fetch_add(1, Ordering::SeqCst);
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"收到。\"}}]}\n\ndata: [DONE]\n\n";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                    sse.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            } else if first_line.contains("/audio/speech") {
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav_bg.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&wav_bg);
            }
        }
    });

    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_local.vad = false;
    vs.builtin_local.asr = false;
    vs.builtin_local.tts = false;
    vs.builtin_local.jev_filter_enabled = false;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    for (slot, model) in [
        (ModelSlotKind::VoiceAsr, "whisper-1"),
        (ModelSlotKind::VoiceLlm, "llm-before"),
        (ModelSlotKind::VoiceTts, "tts-1"),
    ] {
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            slot,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            model,
            moss_ai_protocol::registry::SlotExtras {
                voice: Some("alloy".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );
    }

    // 精准在“LLM 读取完绑定之后、发起 HTTP 外发之前”修改账本绑定
    let host_hook = host.clone();
    let base_hook = fake_base.clone();
    let mutated_once = Arc::new(AtomicBool::new(false));
    let mutated_hook = mutated_once.clone();
    *builtin.on_chain_step_resolved_for_test.lock().unwrap() = Some(Arc::new(move |step| {
        if step == "llm" && !mutated_hook.swap(true, Ordering::SeqCst) {
            super::super::registry_bridge::test_bind_quick_slot(
                &host_hook,
                ModelSlotKind::VoiceLlm,
                ProviderProtocolFamily::LocalGateway,
                &base_hook,
                None,
                "llm-mutated-after-resolve",
                moss_ai_protocol::registry::SlotExtras::default(),
            );
        }
    }));

    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let res = blocking_client()
        .post(format!("http://127.0.0.1:{port}/debug/v1/voice/chain-test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "accept_cost": true,
            "audio_wav_base64": wav_b64,
        }))
        .send()
        .unwrap();
    assert_eq!(
        res.status(),
        409,
        "条目6：读取绑定之后、外发之前改绑定必须拦截返 409 config_changed，实际：{}",
        res.status()
    );
    assert_eq!(res.json::<Value>().unwrap()["error"], "config_changed");
    assert_eq!(
        llm_hits.load(Ordering::SeqCst),
        0,
        "条目6：读取绑定之后、外发之前改绑定必须 0 外发"
    );

    // 桌面整链不受影响，照常完成
    mutated_once.store(false, Ordering::SeqCst);
    let desktop_out = builtin
        .chain_test(&serde_json::json!({"audio_wav_base64": wav_b64}))
        .unwrap();
    assert_eq!(desktop_out["ok"], true, "桌面整链行为不变：{desktop_out}");
    assert!(llm_hits.load(Ordering::SeqCst) >= 1);

    *builtin.on_chain_step_resolved_for_test.lock().unwrap() = None;
    builtin.shutdown();
}

#[cfg(unix)]
fn is_unix_pid_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(unix)]
#[test]
fn round3_loading_fake_speech_exits_on_disable_switch_and_on_voice_stop() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_ws_port = 0;
    vs.builtin_http_port = 0;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    builtin.start().unwrap();

    install_stub_tts_model(&builtin, "qwen3_tts_0_6b");
    let pid_file = temp.path().join("fake-speech.pid");
    let script = format!(
        "#!/bin/sh\n\
         if [ \"$1\" = \"devices\" ]; then exit 0; fi\n\
         echo $$ > \"{}\"\n\
         exec sleep 30\n",
        pid_file.display()
    );
    install_fake_speech_script(&builtin, &script);

    let wait_for_pid = |path: &std::path::Path| -> u32 {
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while std::time::Instant::now() < deadline {
            if let Ok(raw) = fs::read_to_string(path)
                && let Ok(pid) = raw.trim().parse::<u32>()
            {
                return pid;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        panic!("假引擎未在时限内启动并写出 PID");
    };
    let wait_pid_dead = |pid: u32, scene: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while is_unix_pid_alive(pid) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !is_unix_pid_alive(pid),
            "{scene}：假引擎进程 {pid} 停在加载阶段时必须被立即终止退出"
        );
    };

    // 场景 A：假引擎卡在加载阶段 -> 关闭调试开关 -> 进程退出
    let st_a = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port_a = st_a["debug_inject"]["port"].as_u64().unwrap() as u16;
    let tok_a = read_debug_token(temp.path());
    let req_a = std::thread::spawn(move || {
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(6))
            .build()
            .unwrap();
        client
            .post(format!("http://127.0.0.1:{port_a}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {tok_a}"))
            .json(&serde_json::json!({"model_id": "qwen3_tts_0_6b", "text": "你好"}))
            .send()
    });
    let pid_a = wait_for_pid(&pid_file);
    assert!(is_unix_pid_alive(pid_a), "场景 A：假引擎应已进入加载阶段");

    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
        .unwrap();
    wait_pid_dead(pid_a, "关调试开关");
    let res_a = req_a.join().unwrap();
    assert!(
        res_a.as_ref().map_or(true, |r| !r.status().is_success()),
        "关开关后加载中请求不得返回 200"
    );

    // 场景 B：重开开关后假引擎再次卡在加载阶段 -> 停止内置语音服务 -> 进程退出
    let _ = fs::remove_file(&pid_file);
    let st_b = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port_b = st_b["debug_inject"]["port"].as_u64().unwrap() as u16;
    let tok_b = read_debug_token(temp.path());
    let req_b = std::thread::spawn(move || {
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(6))
            .build()
            .unwrap();
        client
            .post(format!("http://127.0.0.1:{port_b}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {tok_b}"))
            .json(&serde_json::json!({"model_id": "qwen3_tts_0_6b", "text": "你好"}))
            .send()
    });
    let pid_b = wait_for_pid(&pid_file);
    assert!(is_unix_pid_alive(pid_b), "场景 B：假引擎应已进入加载阶段");

    builtin.stop();
    wait_pid_dead(pid_b, "停内置语音服务");
    let res_b = req_b.join().unwrap();
    assert!(
        res_b.as_ref().map_or(true, |r| !r.status().is_success()),
        "停服务后加载中请求不得返回 200"
    );

    builtin.shutdown();
}

#[test]
fn round4_m1_chain_uses_single_immutable_snapshot_immune_to_aba_toggle() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let mut pcm = vec![0i16; 16_000];
    for (i, sample) in pcm.iter_mut().enumerate().skip(1600).take(11_200) {
        let t = i as f32 / 16_000.0;
        *sample = ((t * 440.0 * std::f32::consts::TAU).sin() * 14_000.0) as i16;
    }
    let wav_bytes = moss_voice_providers::wav::encode_wav(&pcm, 16_000);
    let wav_b64 = moss_voice::models::encode_base64(&wav_bytes);

    let jev_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let jev_hits_bg = jev_hits.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = listener.local_addr().unwrap();
    let fake_base = format!("http://{fake_addr}/v1");
    let wav_bg = wav_bytes.clone();
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            while let Ok(n) = stream.read(&mut tmp) {
                if n == 0 {
                    break;
                }
                req_buf.extend_from_slice(&tmp[..n]);
                if header_end.is_none()
                    && let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let head = String::from_utf8_lossy(&req_buf[..pos]);
                    for line in head.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = header_end
                    && req_buf.len() >= end + content_len
                {
                    break;
                }
            }
            let first_line = String::from_utf8_lossy(&req_buf)
                .lines()
                .next()
                .unwrap_or("")
                .to_owned();
            if first_line.contains("/audio/transcriptions") {
                let body = r#"{"text":"你好，请简短回答"}"#.as_bytes();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            } else if first_line.contains("/systemone") || first_line.contains("/decisions") {
                jev_hits_bg.fetch_add(1, Ordering::SeqCst);
                let body = serde_json::json!({
                    "answers": {
                        "quick_read": {"type": "choice", "choice": "none", "confidence": 0.99}
                    }
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            } else if first_line.contains("/chat/completions") {
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"收到。\"}}]}\n\ndata: [DONE]\n\n";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                    sse.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            } else if first_line.contains("/audio/speech") {
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav_bg.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&wav_bg);
            }
        }
    });

    // 状态 A：jev_filter_enabled = false（估价按 0 次 Jev 计价）
    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_local.vad = false;
    vs.builtin_local.asr = false;
    vs.builtin_local.tts = false;
    vs.builtin_local.jev_filter_enabled = false;
    vs.builtin_local.jev_model = "typesafe/jev-1.14".into();
    moss_voice::settings::save(&settings_file, &vs).unwrap();

    for (slot, model) in [
        (ModelSlotKind::VoiceAsr, "whisper-1"),
        (ModelSlotKind::VoiceJev, "onejev_1_6_4b"),
        (ModelSlotKind::VoiceLlm, "llm-1"),
        (ModelSlotKind::VoiceTts, "tts-1"),
    ] {
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            slot,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            model,
            moss_ai_protocol::registry::SlotExtras {
                voice: Some("alloy".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );
    }

    // 复现 A -> B -> A：
    // - priced 后切成 B（jev_filter_enabled = true）
    // - chain_test 读完设置后、before_outbound 复核前再切回 A（jev_filter_enabled = false）
    let sf_hook = settings_file.clone();
    *builtin.on_chain_step_resolved_for_test.lock().unwrap() = Some(Arc::new(move |step| {
        if step == "priced" {
            let mut s = moss_voice::settings::load(&sf_hook);
            s.builtin_local.jev_filter_enabled = true;
            moss_voice::settings::save(&sf_hook, &s).unwrap();
        } else if step == "after_chain_settings_read" {
            let mut s = moss_voice::settings::load(&sf_hook);
            s.builtin_local.jev_filter_enabled = false;
            moss_voice::settings::save(&sf_hook, &s).unwrap();
        }
    }));

    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let res = blocking_client()
        .post(format!("http://127.0.0.1:{port}/debug/v1/voice/chain-test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "accept_cost": true,
            "audio_wav_base64": wav_b64,
        }))
        .send()
        .unwrap();
    assert_eq!(res.status(), 200);
    let body: Value = res.json().unwrap();
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(
        jev_hits.load(Ordering::SeqCst),
        0,
        "M1：估价与执行必须共用同一份不可变快照，A->B->A 切换绝不能偷偷触发未计价的 Jev 外发"
    );

    *builtin.on_chain_step_resolved_for_test.lock().unwrap() = None;
    builtin.shutdown();
}

#[test]
fn round4_m3_tts_synthesize_client_disconnect_cancels_cloud_request_immediately() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let server_saw_req = Arc::new(AtomicBool::new(false));
    let server_saw_bg = server_saw_req.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        while let Ok((mut s, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            server_saw_bg.store(true, Ordering::Release);
            // 故意挂住 2.5 秒不返回正文，模拟慢云端合成
            std::thread::sleep(Duration::from_millis(2500));
            let wav = moss_voice_providers::wav::encode_wav(&vec![1000i16; 1600], 16_000);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                wav.len()
            );
            let _ = s.write_all(resp.as_bytes());
            let _ = s.write_all(&wav);
        }
    });

    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_ws_port = 0;
    vs.builtin_http_port = 0;
    vs.builtin_local.tts = false;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::LocalGateway,
        &format!("http://{fake_addr}/v1"),
        None,
        "tts-slow",
        moss_ai_protocol::registry::SlotExtras {
            voice: Some("alloy".into()),
            speed: Some(1.0),
            ..Default::default()
        },
    );
    builtin.start().unwrap();
    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());

    // 发起真实 HTTP 请求，在云端假上游收到请求后立即断开 TCP 连接
    let body = r#"{"model_id":"cloud","text":"慢合成断开取消测试","accept_cost":true}"#;
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let raw_req = format!(
        "POST /debug/v1/tts/synthesize HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(raw_req.as_bytes()).unwrap();
    stream.flush().unwrap();

    let wait_hit = std::time::Instant::now() + Duration::from_secs(3);
    while !server_saw_req.load(Ordering::Acquire) && std::time::Instant::now() < wait_hit {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        server_saw_req.load(Ordering::Acquire),
        "前置：假上游应已收到请求"
    );

    // 客户端断开连接 -> 服务端必须在远小于 2.5s 的时间内取消任务并释放单飞锁
    drop(stream);
    let release_deadline = std::time::Instant::now() + Duration::from_millis(800);
    while builtin.is_ai_test_busy() && std::time::Instant::now() < release_deadline {
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(
        !builtin.is_ai_test_busy(),
        "M3：离线合成客户端断开后必须立即取消后台合成并释放单飞锁，不能继续跑满 2.5s"
    );

    builtin.shutdown();
}

#[test]
fn round4_m8_debug_responses_sanitize_provider_name_and_fallback_to_id() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let wav_bytes = moss_voice_providers::wav::encode_wav(&vec![2000i16; 4800], 16_000);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = listener.local_addr().unwrap();
    let fake_base = format!("http://{fake_addr}/v1");
    let wav_bg = wav_bytes.clone();
    std::thread::spawn(move || {
        while let Ok((mut s, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let req = String::from_utf8_lossy(&buf);
            if req.contains("/chat/completions") {
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"ops\\\":[{\\\"op\\\":\\\"add\\\",\\\"scope\\\":\\\"person\\\",\\\"category\\\":\\\"preference\\\",\\\"content\\\":\\\"喜欢椴木\\\"}]}\"}}]}\n\ndata: [DONE]\n\n";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                    sse.len()
                );
                let _ = s.write_all(resp.as_bytes());
            } else if req.contains("/audio/speech") {
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav_bg.len()
                );
                let _ = s.write_all(resp.as_bytes());
                let _ = s.write_all(&wav_bg);
            }
        }
    });

    // 绑定一个名称为纯 URL 的供应商和一个名称含本机路径的供应商
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &fake_base,
        None,
        "llm-m8",
        moss_ai_protocol::registry::SlotExtras::default(),
    );
    super::super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::LocalGateway,
        &fake_base,
        None,
        "tts-m8",
        moss_ai_protocol::registry::SlotExtras {
            voice: Some("alloy".into()),
            speed: Some(1.0),
            ..Default::default()
        },
    );
    // 直接把账本里两个供应商的显示名改成带 URL / 本机路径的名字
    let (llm_pid, tts_pid) = {
        let db = host.db.lock().unwrap();
        let snap = read_registry_snapshot(&db).unwrap();
        let mut rev = snap.registry_revision;
        let llm_id = match snap.slots.get("voice_llm") {
            Some(SlotBinding::RegistryRef { provider_id, .. }) => provider_id.clone(),
            _ => String::new(),
        };
        let tts_id = match snap.slots.get("voice_tts") {
            Some(SlotBinding::RegistryRef { provider_id, .. }) => provider_id.clone(),
            _ => String::new(),
        };
        for p in &snap.providers {
            let new_name = if p.record.id == llm_id {
                "https://secret-gateway.example.com/v1"
            } else if p.record.id == tts_id {
                "我的网关 /Users/张三/secret/proxy"
            } else {
                continue;
            };
            let res = laser_runtime::provider_registry::update_provider(
                &db,
                &p.record.id,
                laser_runtime::provider_registry::UpdateProviderInput {
                    name: new_name.to_owned(),
                    protocol: p.record.protocol,
                    vendor_id: p.record.vendor_id.clone(),
                    region_id: p.record.region_id.clone(),
                    gateway_preset: p.record.gateway_preset,
                    enabled: p.record.enabled,
                    base_url: p.record.base_url.clone(),
                    key_requirement: p.record.key_requirement,
                    key_action: laser_runtime::provider_registry::KeyAction::Keep {},
                    expected_registry_revision: rev,
                },
                unix_now_secs() * 1000,
            )
            .unwrap();
            rev = res.registry_revision;
        }
        (llm_id, tts_id)
    };
    assert!(!llm_pid.is_empty() && !tts_pid.is_empty());

    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let base = format!("http://127.0.0.1:{port}");
    let client = blocking_client();

    // 1. manifest
    let manifest: Value = client
        .get(format!("{base}/debug/v1/manifest"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let manifest_text = serde_json::to_string(&manifest).unwrap();
    assert!(
        !manifest_text.contains("secret-gateway.example.com")
            && !manifest_text.contains("/Users/")
            && !manifest_text.contains("张三"),
        "M8：manifest 不得泄露供应商名中的网址或本机路径：{manifest_text}"
    );
    let llm_slot = manifest["slots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slot"] == "voice_llm")
        .unwrap();
    assert_eq!(
        llm_slot["provider_name"], llm_pid,
        "M8：纯网址供应商名脱敏为空后应回退成 provider_id：{llm_slot}"
    );
    let tts_slot = manifest["slots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slot"] == "voice_tts")
        .unwrap();
    assert!(
        tts_slot["provider_name"]
            .as_str()
            .unwrap()
            .contains("我的网关")
            && !tts_slot["provider_name"].as_str().unwrap().contains("张三"),
        "M8：含路径供应商名应脱敏路径：{tts_slot}"
    );

    // 2. /debug/v1/ai/models
    let models_val: Value = client
        .get(format!("{base}/debug/v1/ai/models?slot=voice_llm"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(models_val["models"][0]["provider_name"], llm_pid);

    // 3. /debug/v1/ai/slots/voice_llm/test
    let slot_val: Value = client
        .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": true}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(slot_val["provider_name"], llm_pid, "{slot_val}");

    // 4. /debug/v1/memory/check (extract: true)
    let mem_val: Value = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"extract": true, "accept_cost": true}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let mem_text = serde_json::to_string(&mem_val).unwrap();
    assert!(
        !mem_text.contains("secret-gateway.example.com"),
        "M8：memory/check 不得泄露供应商名中的网址：{mem_text}"
    );
    assert_eq!(mem_val["extract"]["provider_name"], llm_pid, "{mem_val}");

    // 确认桌面账本本身的原名未被改写
    let db = host.db.lock().unwrap();
    let snap = read_registry_snapshot(&db).unwrap();
    let raw_llm = snap
        .providers
        .iter()
        .find(|p| p.record.id == llm_pid)
        .unwrap();
    assert_eq!(raw_llm.record.name, "https://secret-gateway.example.com/v1");
    drop(db);

    builtin.shutdown();
}

/// 估价时合成走本地（不计费），估价后、整链拿到与删除互斥的锁之前模型被删：不得按旧估价改走云端。
#[test]
fn chain_test_reprices_under_lock_when_local_model_deleted_after_pricing() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_bg = hits.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        while listener.accept().is_ok() {
            hits_bg.fetch_add(1, Ordering::SeqCst);
        }
    });

    let tts_model = "qwen3_tts_0_6b";
    install_stub_tts_model(&builtin, tts_model);
    let settings_file = builtin.host.runtime_root.path.join("settings.json");
    let mut vs = moss_voice::settings::load(&settings_file);
    vs.builtin_local.vad = false;
    vs.builtin_local.asr = false;
    vs.builtin_local.tts = true;
    vs.builtin_local.tts_model = tts_model.into();
    vs.builtin_local.jev_filter_enabled = false;
    moss_voice::settings::save(&settings_file, &vs).unwrap();
    for (slot, model) in [
        (ModelSlotKind::VoiceAsr, "whisper-1"),
        (ModelSlotKind::VoiceLlm, "llm"),
        (ModelSlotKind::VoiceTts, "tts-1"),
    ] {
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            slot,
            ProviderProtocolFamily::LocalGateway,
            &base,
            None,
            model,
            moss_ai_protocol::registry::SlotExtras::default(),
        );
    }

    let model_dir = builtin.models.path_if_installed(tts_model).unwrap();
    let deleted = Arc::new(AtomicBool::new(false));
    let deleted_hook = deleted.clone();
    *builtin.on_chain_step_resolved_for_test.lock().unwrap() = Some(Arc::new(move |step| {
        if step == "priced" {
            fs::remove_dir_all(&model_dir).unwrap();
            deleted_hook.store(true, Ordering::SeqCst);
        }
    }));

    let st = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(temp.path());
    let res = blocking_client()
        .post(format!("http://127.0.0.1:{port}/debug/v1/voice/chain-test"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({"accept_cost": true}))
        .send()
        .unwrap();
    let status = res.status();
    let body = res.json::<Value>().unwrap();
    assert!(deleted.load(Ordering::SeqCst), "必须先走到估价：{body}");
    assert_eq!(
        (status.as_u16(), body["error"].as_str()),
        (409, Some("config_changed")),
        "{body}"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0, "估价失效后必须 0 外发");
    assert_eq!(
        builtin.read_debug_quota_snapshot_for_token(&token).reserved,
        0,
        "估价失效后必须 0 预扣"
    );
    builtin.shutdown();
}
