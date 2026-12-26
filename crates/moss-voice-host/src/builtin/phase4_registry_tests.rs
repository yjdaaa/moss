//! Phase 4 / PR-10 & PR-11 & PR-12 语音 5 槽接入、热换即时吊销与 A11 `A → B → A` 单调代次集成测试。

use super::*;
use moss_voice_server::vision::VisionFactory;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

fn api_json(
    host: &laser_host::HostApplication,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|v| serde_json::to_vec(&v).unwrap())
        .unwrap_or_default();
    let resp_bytes = host.api_service.handle_http_with_ctx(
        &format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            payload.len()
        )
        .into_bytes()
        .into_iter()
        .chain(payload)
        .collect::<Vec<u8>>(),
        laser_contracts::CallerContext::Desktop,
    );
    let raw = String::from_utf8_lossy(&resp_bytes);
    let (head, body_str) = raw.split_once("\r\n\r\n").unwrap();
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, serde_json::from_str(body_str).unwrap())
}

fn create_provider(
    host: &laser_host::HostApplication,
    name: &str,
    protocol: &str,
    base_url: &str,
    key: Option<&str>,
    expected_rev: u64,
) -> (String, Value, u64) {
    let (status, val) = api_json(
        host,
        "POST",
        "/api/ai/providers",
        Some(json!({
            "name": name,
            "protocol": protocol,
            "gateway_preset": if protocol == "local_gateway" { json!("custom_loopback") } else { Value::Null },
            "enabled": true,
            "base_url": base_url,
            "key_requirement": if key.is_some() { "required" } else { "optional" },
            "api_key": key,
            "expected_registry_revision": expected_rev,
        })),
    );
    assert_eq!(status, 200, "create_provider {name} failed: {val}");
    let rev = val["result"]["registry_revision"].as_u64().unwrap();
    let data = val["result"]["data"].clone();
    let id = data["id"].as_str().unwrap().to_owned();
    (id, data["binding_scope"].clone(), rev)
}

fn bind_slot(
    host: &laser_host::HostApplication,
    slot: &str,
    binding: Value,
    expected_rev: u64,
) -> u64 {
    let (status, val) = api_json(
        host,
        "PUT",
        &format!("/api/ai/slots/{slot}"),
        Some(json!({
            "binding": binding,
            "expected_registry_revision": expected_rev,
        })),
    );
    assert_eq!(status, 200, "bind_slot {slot} failed: {val}");
    val["result"]["registry_revision"].as_u64().unwrap()
}

/// 断言 A11（宿主侧 `A → B → A` 严格单调代次 + 探针缓存按 `(binding_scope, credential_fingerprint)` 隔离）：
/// - 切到 `A` → 拿到代次 `g1` → 切到 `B` → 再切回完全相同的 `A`，拿到代次 `g3 > g2 > g1`；
/// - `factory.still_current(g1)` 必须返回 `false`（旧在途照片绝不复活）；
/// - 同一 URL + 模型但不同 `binding_scope` 或不同 `credential_fingerprint`（如两家账本供应商 `key_revision` 同为 1），不共享 `DialogVisionProbeCache`。
#[test]
fn assertion_a11_vision_auth_tracker_a_b_a_monotonic_and_probe_cache_scope_isolation() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let (p_a, scope_a, rev) = create_provider(
        &host,
        "Vision-A",
        "openai_compat",
        "https://relay.example.test/tenant-a/v1",
        Some("sk-vision-a"),
        0,
    );
    let (p_b, scope_b, rev) = create_provider(
        &host,
        "Vision-B",
        "openai_compat",
        "https://relay.example.test/tenant-b/v1",
        Some("sk-vision-b"),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_vision",
        json!({
            "mode": "registry_ref",
            "provider_id": p_a,
            "model_id": "gpt-4o-mini",
            "expected_binding_scope": scope_a,
            "extras": {},
        }),
        rev,
    );

    // 启用视觉总开关（不改动旧云端凭据，允许在 registry_ref 下开关总开关）
    builtin
        .vision_save(&json!({
            "settings": { "source": "dedicated", "url": "", "model": "", "local_model": "", "keep_in_history": true },
            "key": { "action": "keep" },
        }))
        .expect("保存看图来源应放行");

    let factory = builtin.vision_factory();
    let s_a1 = factory.open().expect("A 态应可打开视觉会话");
    let g_a1 = s_a1.generation;
    assert!(factory.still_current(g_a1));

    // A → B
    let rev = bind_slot(
        &host,
        "voice_vision",
        json!({
            "mode": "registry_ref",
            "provider_id": p_b,
            "model_id": "gpt-4o-mini",
            "expected_binding_scope": scope_b,
            "extras": {},
        }),
        rev,
    );
    let s_b = factory.open().expect("B 态应可打开视觉会话");
    let g_b = s_b.generation;
    assert!(g_b > g_a1, "切到 B 后代次必须严格递增");
    assert!(
        !factory.still_current(g_a1),
        "切到 B 后旧代次 g_a1 必须失效"
    );

    // B → A（切回原供应商 A，完全相同模型与密钥）
    let _rev = bind_slot(
        &host,
        "voice_vision",
        json!({
            "mode": "registry_ref",
            "provider_id": p_a,
            "model_id": "gpt-4o-mini",
            "expected_binding_scope": scope_a,
            "extras": {},
        }),
        rev,
    );
    let s_a2 = factory.open().expect("切回 A 态应可打开视觉会话");
    let g_a2 = s_a2.generation;
    assert!(
        g_a2 > g_b && g_a2 > g_a1,
        "A → B → A 必须严格单调递增：g_a1={g_a1}, g_b={g_b}, g_a2={g_a2}"
    );
    assert!(
        !factory.still_current(g_a1),
        "A11 硬断言：A → B → A 切回后，旧代次 g_a1 绝不可重新变回 true"
    );
    assert!(factory.still_current(g_a2));

    // 探针缓存按 (binding_scope, credential_fingerprint) 隔离（两家账本供应商 key_revision 同为 1 时也不撞号）
    let k1 = DialogVisionProbeKey {
        origin_kind: "registry:openai_compat".into(),
        url: "https://relay.example.test/v1".into(),
        model: "qwen-vl".into(),
        binding_scope: "openai_compat|https://relay.example.test:443|/tenant-a".into(),
        credential_fingerprint: moss_voice_providers::openai::credential_fingerprint("sk-acct-a"),
    };
    let k_diff_scope = DialogVisionProbeKey {
        binding_scope: "openai_compat|https://relay.example.test:443|/tenant-b".into(),
        ..k1.clone()
    };
    let k_diff_key = DialogVisionProbeKey {
        credential_fingerprint: moss_voice_providers::openai::credential_fingerprint("sk-acct-b"),
        ..k1.clone()
    };
    builtin
        .vision_probe_cache
        .set_key(&k1, DialogVisionSupport::Supports);
    assert_eq!(
        builtin.vision_probe_cache.get_key(&k1),
        DialogVisionSupport::Supports
    );
    assert_eq!(
        builtin.vision_probe_cache.get_key(&k_diff_scope),
        DialogVisionSupport::Unknown,
        "不同租户 binding_scope 绝不可复用旧探测缓存"
    );
    assert_eq!(
        builtin.vision_probe_cache.get_key(&k_diff_key),
        DialogVisionSupport::Unknown,
        "同地址同模型不同密钥（即使账本 key_revision 同为 1）绝不可复用旧探测缓存"
    );

    // 真实通过 ResolvedVisionEndpoint::probe_key 验证两个账本供应商 key_revision 同为 1 时不会撞号
    let ep_acct_a = ResolvedVisionEndpoint {
        url: "https://relay.example.test/v1".into(),
        model: "qwen-vl".into(),
        api_key: Some("sk-reg-a".into()),
        is_loopback: false,
        origin_kind: "registry:openai_compat".into(),
        binding_scope: "openai_compat|https://relay.example.test:443|".into(),
        key_revision: 1,
    };
    let ep_acct_b = ResolvedVisionEndpoint {
        api_key: Some("sk-reg-b".into()),
        ..ep_acct_a.clone()
    };
    assert_ne!(
        ep_acct_a.probe_key(),
        ep_acct_b.probe_key(),
        "两家账本供应商 key_revision 同为 1 但密钥不同，probe_key 不得撞号"
    );
    let ep_acct_a_resaved = ResolvedVisionEndpoint {
        key_revision: 2,
        ..ep_acct_a.clone()
    };
    assert_eq!(
        ep_acct_a.probe_key(),
        ep_acct_a_resaved.probe_key(),
        "同一把密钥重存推进 key_revision 后仍复用同一探测缓存"
    );
}

/// 验证语音 5 槽接入、来源优先级（Colab 接管/退出不叠两层备用）、所有消费方切换与视觉云端字段不可经旧入口改写。
#[test]
fn voice_five_slots_precedence_colab_takeover_exit_and_vision_cloud_field_guard() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let (p_ds, scope_ds, rev) = create_provider(
        &host,
        "百炼主号",
        "dashscope",
        "https://dashscope.aliyuncs.com",
        Some("sk-ds-voice-main"),
        0,
    );
    let (p_fb, scope_fb, rev) = create_provider(
        &host,
        "备用兼容网关",
        "openai_compat",
        "https://compat.example.test/v1",
        Some("sk-compat-fb"),
        rev,
    );
    let (p_or, scope_or, rev) = create_provider(
        &host,
        "OpenRouter-Jev",
        "openrouter",
        "https://openrouter.ai/api/v1",
        Some("sk-or-jev"),
        rev,
    );

    let (port, hits, bodies, stop, handle) = spawn_recording_openai_stub();
    let (p_asr, scope_asr, rev) = create_provider(
        &host,
        "兼容 Whisper",
        "openai_compat",
        &format!("http://127.0.0.1:{port}/v1"),
        Some("sk-test-whisper"),
        rev,
    );
    // 绑定全部语音 5 槽（voice_llm 带单层备用）
    let rev = bind_slot(
        &host,
        "voice_llm",
        json!({
            "mode": "registry_ref",
            "provider_id": p_ds,
            "model_id": "qwen-plus",
            "expected_binding_scope": scope_ds,
            "extras": {},
            "fallback": {
                "provider_id": p_fb,
                "model_id": "gpt-4o-mini",
                "expected_binding_scope": scope_fb,
                "cloud_egress_confirmed": false,
            }
        }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_vision",
        json!({
            "mode": "registry_ref",
            "provider_id": p_ds,
            "model_id": "qwen-vl-max",
            "expected_binding_scope": scope_ds,
            "extras": {},
        }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({
            "mode": "registry_ref",
            "provider_id": p_ds,
            "model_id": "qwen3-tts-flash",
            "expected_binding_scope": scope_ds,
            "extras": { "voice": "Cherry", "speed": 1.15 },
        }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_asr",
        json!({
            "mode": "registry_ref",
            "provider_id": p_asr,
            "model_id": "whisper-1",
            "expected_binding_scope": scope_asr,
            "extras": {},
        }),
        rev,
    );
    let _rev = bind_slot(
        &host,
        "voice_jev",
        json!({
            "mode": "registry_ref",
            "provider_id": p_or,
            "model_id": "typesafe/jev-1.14",
            "expected_binding_scope": scope_or,
            "extras": {},
        }),
        rev,
    );

    let asr = builtin.resolve_cloud_voice_asr(&[]).unwrap().unwrap().0;
    let text = crate::block_on(asr.transcribe(&[0; 320], 16000)).unwrap();
    assert_eq!(text, "测试通过");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert!(bodies.lock().unwrap()[0].contains("whisper-1"));
    stop.store(true, Ordering::Release);
    handle.join().unwrap();
    // 1) 状态视图与 chat_ready 全部按统一账本就绪，且旧 models 与 jev 云端密钥字段已彻底移除
    let st = builtin.status();
    assert_eq!(st["mode"], "chat");
    assert!(st.get("models").is_none(), "status 不得再返回顶层 models");
    assert!(st["jev"].get("url").is_none());
    assert!(st["jev"].get("active_id").is_none());
    assert!(st["jev"].get("profiles").is_none());
    assert!(st["jev"].get("key_set").is_none());
    assert!(st["jev"].get("openrouter_llm_key_set").is_none());
    assert_eq!(st["local"]["ready"]["llm"], true);
    assert_eq!(st["local"]["ready"]["asr"], true);
    assert_eq!(st["local"]["ready"]["tts"], true);
    assert_eq!(st["local"]["jev_key_configured"], true);
    assert_eq!(
        st["registry_bindings"]["voice_llm"]["binding_mode"],
        "registry_ref"
    );
    assert_eq!(st["registry_bindings"]["voice_tts"]["voice"], "Cherry");
    assert_eq!(st["jev"]["binding_mode"], "registry_ref");

    let vst = builtin.vision_status();
    assert_eq!(vst["binding_mode"], "registry_ref");
    assert_eq!(vst["dialog_llm"]["model"], "qwen-plus");
    assert_eq!(vst["dialog_llm"]["from_registry"], true);

    // 2) plugins_status 识别统一账本绑定的百炼原生联网搜索
    let pst = builtin.plugins_status();
    assert_eq!(pst["llm_native_search"]["configured"], true);
    assert_eq!(pst["llm_native_search"]["model"], "qwen-plus");
    assert_eq!(pst["llm_native_search"]["supported"], true);

    // 3) vision_save 仅允许保存开关/来源/本地模型等本地字段，云端字段一律覆回已保存旧值且不写旧密钥；
    //    Jev 语音开关改走 local_save
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_vision.url = "https://preserved-vision.example/v1".into();
        s.builtin_vision.model = "preserved-vl".into();
        Ok(())
    })
    .unwrap();
    builtin
        .vision_save(&json!({
            "api_key": "sk-legacy-hijack",
            "settings": { "source": "dedicated", "url": "https://other.example/v1", "model": "vl-hijack", "local_model": "" },
            "key": { "action": "set", "value": "sk-legacy-hijack" },
        }))
        .expect("vision_save 应保留有效视觉开关与来源并忽略云端字段");
    let saved_vis = builtin.settings().builtin_vision;
    assert_eq!(
        saved_vis.source,
        Some(moss_voice::settings::VisionSource::Dedicated)
    );
    assert_eq!(saved_vis.url, "https://preserved-vision.example/v1");
    assert_eq!(saved_vis.model, "preserved-vl");
    assert!(
        host.db
            .lock()
            .unwrap()
            .get_secret("voice.vision.main")
            .unwrap()
            .is_none(),
        "vision_save 绝不得写入旧视觉密钥"
    );

    builtin
        .local_save(&json!({ "jev_filter_enabled": true }))
        .expect("经 local_save 切换 Jev 语音筛选开关应放行");

    // 4) 来源优先级：Colab 接管时主模型为 Colab、单层备用为非 Colab 主槽（不叠两层），退出 Colab 后恢复账本主备
    let settings = builtin.settings();
    let normal_llm = builtin
        .resolve_voice_llm(None)
        .unwrap()
        .expect("非 Colab 态应解析出统一账本 voice_llm");
    assert_eq!(normal_llm.model, "qwen-plus");
    assert_eq!(
        normal_llm.fallback.as_ref().map(|(_, _, m)| m.as_str()),
        Some("gpt-4o-mini")
    );

    let fake_colab = (
        moss_voice::colab::BuiltinColab {
            enabled: true,
            url: "https://colab.example.test/v1".into(),
            llm_model: "qwen3-colab-32b".into(),
            tts_model: "cosyvoice".into(),
            tts_voice: "default".into(),
            tts_speed: 1.0,
        },
        "sk-colab-token".to_owned(),
    );
    let colab_llm = builtin
        .resolve_voice_llm(Some(&fake_colab))
        .unwrap()
        .expect("Colab 激活应接管主模型");
    assert_eq!(colab_llm.model, "qwen3-colab-32b");
    assert_eq!(
        colab_llm.fallback.as_ref().map(|(_, _, m)| m.as_str()),
        Some("qwen-plus"),
        "Colab 接管时单层备用应复用非 Colab 主模型，不叠两层"
    );

    // conversation() 可从纯统一账本完整装配对话流水线
    let mut local_parts = LocalParts::default();
    let built = builtin
        .conversation(
            &mut local_parts,
            &settings.builtin_local,
            None,
            Arc::new(moss_voice_server::TimerStore::new()),
        )
        .expect("纯统一账本 5 槽应能直接装配 Conversation");
    assert!(built.is_some());
}

/// 同步失败或吊销只属于当时那次运行：服务重新启动成功后，`voice_sync` 不得还停在旧错误上，
/// 界面据此判断槽位是否真的在用。启动途中账本又变时，以修订号更大的那次同步为准。
#[test]
fn voice_sync_error_clears_after_service_starts_successfully() {
    use laser_runtime::provider_registry::RegistrySyncOutcome;
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_ws_port = 0;
        s.builtin_http_port = 0;
        s.builtin_mqtt_enabled = false;
        Ok(())
    })
    .unwrap();
    let (p_id, scope, mut rev) = create_provider(
        &host,
        "Local-Voice",
        "local_gateway",
        "http://127.0.0.1:9/v1",
        Some("local-token"),
        0,
    );
    for slot in ["voice_llm", "voice_asr", "voice_tts"] {
        rev = bind_slot(
            &host,
            slot,
            json!({ "mode": "registry_ref", "provider_id": p_id, "model_id": "m", "expected_binding_scope": scope, "extras": {} }),
            rev,
        );
    }
    host.api_service
        .update_voice_sync_state(RegistrySyncOutcome {
            saved_registry_revision: rev,
            applied_voice_registry_revision: rev - 1,
            applied_mode: "error".into(),
            last_sync_error: Some("端口被占用".into()),
            revoked_slots: vec!["voice_asr".into()],
        });

    builtin.start().expect("服务应成功启动");
    assert_eq!(builtin.status()["mode"], "chat");
    let sync = builtin.status()["voice_sync"].clone();
    assert_eq!(sync["applied_mode"], "restarted", "{sync}");
    assert_eq!(sync["applied_voice_registry_revision"], rev);
    assert!(sync.get("last_sync_error").is_none(), "{sync}");
    assert!(sync.get("revoked_slots").is_none(), "{sync}");
    let _ = builtin.stop();
}

/// 停用供应商后运行态即时止血测试：
/// - 启动真实运行中的 `VoiceServer`（`voice_llm` / `voice_asr` / `voice_tts` 指向本机计数 stub）；
/// - 调用 `PUT /api/ai/providers/{id}` 停用供应商；
/// - 响应中 `voice_sync.revoked_slots` 立刻包含已吊销槽位，且运行中 `VoiceServer` 的 LLM 已被替换为 `RevokedLlm`，
///   下一轮调用立刻失败且本机 stub 收到 **0** 次出站请求！
#[test]
fn post_disable_hot_swap_revokes_voice_llm_immediately_with_zero_old_outbound() {
    let stub_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let stub_port = stub_listener.local_addr().unwrap().port();
    let stub_hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&stub_hits);
    let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop_flag);
    stub_listener.set_nonblocking(true).unwrap();
    let stub_thread = std::thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match stub_listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    hits_bg.fetch_add(1, Ordering::SeqCst);
                    use std::io::Write as _;
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    );
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 使用随机端口避免冲突
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_ws_port = 0;
        s.builtin_http_port = 0;
        s.builtin_mqtt_enabled = false;
        Ok(())
    })
    .unwrap();

    let stub_url = format!("http://127.0.0.1:{stub_port}/v1");
    let (p_id, scope, rev) = create_provider(
        &host,
        "Local-Voice-Stub",
        "local_gateway",
        &stub_url,
        Some("local-token-old"),
        0,
    );
    let rev = bind_slot(
        &host,
        "voice_llm",
        json!({
            "mode": "registry_ref",
            "provider_id": p_id,
            "model_id": "local-chat",
            "expected_binding_scope": scope,
            "extras": {},
        }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_asr",
        json!({
            "mode": "registry_ref",
            "provider_id": p_id,
            "model_id": "local-asr",
            "expected_binding_scope": scope,
            "extras": {},
        }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({
            "mode": "registry_ref",
            "provider_id": p_id,
            "model_id": "local-tts",
            "expected_binding_scope": scope,
            "extras": {},
        }),
        rev,
    );

    builtin
        .start()
        .expect("基于统一账本的内置语音服务应成功启动");
    assert_eq!(builtin.status()["running"], true);
    assert_eq!(builtin.status()["mode"], "chat");

    // 停用供应商：必须立即触发锁外 sync_provider_registry 并注入 Revoked*
    let (status, put_val) = api_json(
        &host,
        "PUT",
        &format!("/api/ai/providers/{p_id}"),
        Some(json!({
            "name": "Local-Voice-Stub",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": false,
            "base_url": stub_url,
            "key_requirement": "required",
            "key_action": { "action": "keep" },
            "expected_registry_revision": rev,
        })),
    );
    assert_eq!(status, 200, "停用供应商应成功: {put_val}");
    let voice_sync = &put_val["result"]["voice_sync"];
    assert_eq!(voice_sync["applied_mode"], "hot_swapped_with_revoked");
    let revoked: Vec<&str> = voice_sync["revoked_slots"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        revoked.contains(&"voice_llm"),
        "voice_llm 应立即吊销: {revoked:?}"
    );
    assert!(
        revoked.contains(&"voice_asr"),
        "voice_asr 应立即吊销: {revoked:?}"
    );
    assert!(
        revoked.contains(&"voice_tts"),
        "voice_tts 应立即吊销: {revoked:?}"
    );

    // 停用前启动预热可能已完成若干次旧请求；记录停用生效后的基线计数，验证此后 0 次外发
    std::thread::sleep(std::time::Duration::from_millis(50));
    let hits_after_disable = stub_hits.load(Ordering::SeqCst);

    // 直接向运行中 VoiceServer 当前流水线的 LLM / ASR / TTS 发起调用：必须立即本地拒绝，旧 stub 增量严格为 0
    let (live_pipe, live_tts) = {
        let guard = builtin.server.lock().unwrap();
        let server = guard.as_ref().unwrap();
        (
            server.snapshot_pipeline().unwrap(),
            server.snapshot_tts().unwrap(),
        )
    };
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let llm_res = crate::block_on(live_pipe.llm.chat(&[], &[], tx));
    assert!(
        llm_res.is_err(),
        "停用后运行中 LLM 必须立即 fail-closed 报错"
    );
    let asr_res = crate::block_on(live_pipe.asr.transcribe(&[0i16; 320], 16_000));
    assert!(
        asr_res.is_err(),
        "停用后运行中 ASR 必须立即 fail-closed 报错"
    );
    let tts_res = crate::block_on(live_tts.tts.synthesize("测试"));
    assert!(
        tts_res.is_err(),
        "停用后运行中 TTS 必须立即 fail-closed 报错"
    );
    assert_eq!(
        stub_hits.load(Ordering::SeqCst),
        hits_after_disable,
        "硬断言：停用供应商后运行中语音流水线绝不得再向旧凭据端点发任何请求"
    );

    let _ = builtin.stop();
    stop_flag.store(true, Ordering::Relaxed);
    let _ = stub_thread.join();
}

/// 启动一个本机 HTTP 记录桩：记录请求总数与每次请求完整正文，对 `/chat/completions` 返回标准 OpenAI SSE 流，
/// 其他路径返回 `200 {}`。返回 `(port, hits, captured_bodies, stop_flag, join_handle)`。
fn spawn_recording_openai_stub() -> (
    u16,
    Arc<AtomicUsize>,
    Arc<Mutex<Vec<String>>>,
    Arc<std::sync::atomic::AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let bodies = Arc::new(Mutex::new(Vec::<String>::new()));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hits_bg = Arc::clone(&hits);
    let bodies_bg = Arc::clone(&bodies);
    let stop_bg = Arc::clone(&stop);
    listener.set_nonblocking(true).unwrap();
    let handle = std::thread::spawn(move || {
        use std::io::{Read as _, Write as _};
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // Windows 下 accept 的 socket 会继承 listener 的 nonblocking 状态，必须显式切回阻塞模式，
                    // 否则 stream.read 会立即返回 WouldBlock 导致未读完请求就提前写响应并关闭触发 RST。
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(2)));
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    while let Ok(n) = stream.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if header_end.is_none()
                            && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let head_str = String::from_utf8_lossy(&raw[..pos]);
                            for line in head_str.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.trim().eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && raw.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let req_text = String::from_utf8_lossy(&raw).into_owned();
                    let first_line = req_text.lines().next().unwrap_or("").to_owned();
                    let body = header_end
                        .map(|end| String::from_utf8_lossy(&raw[end..]).into_owned())
                        .unwrap_or_default();
                    hits_bg.fetch_add(1, Ordering::SeqCst);
                    if let Ok(mut list) = bodies_bg.lock() {
                        list.push(body);
                    }
                    if first_line.starts_with("POST /v1/audio/transcriptions ") {
                        let data = r#"{"text":"测试通过"}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                            data.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    } else if first_line.starts_with(
                        "POST /tenant/api/v1/services/aigc/multimodal-generation/generation ",
                    ) {
                        let data = r#"{"output":{"audio":{"data":"AQACAA=="}}}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                            data.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    } else if first_line.contains("/chat/completions") {
                        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"收到\"}}]}\n\ndata: [DONE]\n\n";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            sse.len(),
                            sse
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    } else {
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                        );
                    }
                    let _ = stream.flush();
                    let _ = stream.shutdown(std::net::Shutdown::Write);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(200)));
                    let mut drain = [0u8; 64];
                    while matches!(stream.read(&mut drain), Ok(n) if n > 0) {}
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    (port, hits, bodies, stop, handle)
}

/// P0 审查 #1（Blocker）回归：视觉 Auto 模式下，若 `voice_vision` 绑定账本但对应供应商失效，
/// 必须 fail-closed（`registry_vision_invalid`），绝不静默回退到对话大模型；
/// 且 `voice_llm` 绑定失效时 `vision_status()["dialog_llm"]` 不得回显旧 `builtin_models.llm`。
#[test]
fn fix1_auto_vision_invalid_registry_slot_fails_closed_without_dialog_fallback() {
    let (dialog_port, dialog_hits, _, stop_dialog, h_dialog) = spawn_recording_openai_stub();
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 预埋旧配置，验证失效时绝不泄露回旧配置
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_models.llm = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://legacy-leaked.example.test/v1".into(),
            model: "legacy-llm".into(),
            voice: String::new(),
            speed: 1.0,
            prompt_text: String::new(),
        });
        s.builtin_vision.source = Some(moss_voice::settings::VisionSource::Auto);
        s.builtin_vision.local_model.clear();
        Ok(())
    })
    .unwrap();
    host.db
        .lock()
        .unwrap()
        .set_secret("voice.llm.main", "sk-legacy-llm", 0.0)
        .unwrap();

    let dialog_url = format!("http://127.0.0.1:{dialog_port}/v1");
    let (p_dialog, scope_dialog, rev) = create_provider(
        &host,
        "Dialog-OK",
        "local_gateway",
        &dialog_url,
        Some("sk-dialog"),
        0,
    );
    let (p_vis, scope_vis, rev) = create_provider(
        &host,
        "Dedicated-Vis",
        "openai_compat",
        "https://vis.example.test/v1",
        Some("sk-vis"),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_llm",
        json!({
            "mode": "registry_ref",
            "provider_id": p_dialog,
            "model_id": "dialog-vl",
            "expected_binding_scope": scope_dialog,
            "extras": {},
        }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_vision",
        json!({
            "mode": "registry_ref",
            "provider_id": p_vis,
            "model_id": "vis-vl",
            "expected_binding_scope": scope_vis,
            "extras": {},
        }),
        rev,
    );

    // 停用专用视觉供应商 P_vis
    let (st, val) = api_json(
        &host,
        "PUT",
        &format!("/api/ai/providers/{p_vis}"),
        Some(json!({
            "name": "Dedicated-Vis",
            "protocol": "openai_compat",
            "enabled": false,
            "base_url": "https://vis.example.test/v1",
            "key_requirement": "required",
            "key_action": { "action": "keep" },
            "expected_registry_revision": rev,
        })),
    );
    assert_eq!(st, 200, "停用视觉供应商应成功: {val}");
    let rev = val["result"]["registry_revision"].as_u64().unwrap();

    // 1) Auto 模式下 factory.open() 必须返回 None，绝不回退到对话模型
    let factory = builtin.vision_factory();
    assert!(
        factory.open().is_none(),
        "Blocker 回归：Auto 模式专用视觉槽失效时绝不可回退到对话模型"
    );
    let vst = builtin.vision_status();
    assert_eq!(vst["resolved_target"]["kind"], "unconfigured");
    assert_eq!(vst["resolved_target"]["reason"], "registry_vision_invalid");

    // 2) 「自动」随时能选，但专用视觉失效时仍不得改用对话模型，并说得出原因
    let saved = builtin
        .vision_save(&json!({
            "settings": { "source": "auto", "url": "", "model": "", "local_model": "" },
            "key": { "action": "keep" },
        }))
        .unwrap();
    assert_eq!(saved["ready"], false);
    assert_eq!(
        saved["resolved_target"]["reason"],
        "registry_vision_invalid"
    );
    let spoken = moss_voice_server::vision::VisionFactory::unavailable_reason(&factory)
        .expect("看不了图时必须有能说给用户听的原因");
    assert!(spoken.contains("供应商可能已停用"), "{spoken}");

    // 3) vision_test 仅接受空输入，Auto 槽失效时同样拒绝回退到对话模型且对话桩收到 0 次请求；
    //    非空草稿输入直接 400 拒绝
    let test_err = builtin.vision_test(None).unwrap_err();
    assert_eq!(test_err.status, 409);
    assert!(
        test_err.message.contains("统一供应商账本") || test_err.message.contains("已停用"),
        "unexpected error: {}",
        test_err.message
    );
    let draft_err = builtin
        .vision_test(Some(&json!({
            "settings": { "source": "auto", "url": "", "model": "", "local_model": "" },
        })))
        .unwrap_err();
    assert_eq!(draft_err.status, 400);
    assert_eq!(draft_err.code, "vision_invalid");
    assert_eq!(
        dialog_hits.load(Ordering::SeqCst),
        0,
        "硬断言：Auto 视觉槽失效时对话模型桩必须收到 0 次请求"
    );

    // 4) 停用 voice_llm 供应商后，vision_status()["dialog_llm"] 不得回显旧 builtin_models.llm
    let (st, val) = api_json(
        &host,
        "PUT",
        &format!("/api/ai/providers/{p_dialog}"),
        Some(json!({
            "name": "Dialog-OK",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": false,
            "base_url": dialog_url,
            "key_requirement": "required",
            "key_action": { "action": "keep" },
            "expected_registry_revision": rev,
        })),
    );
    assert_eq!(st, 200, "{val}");
    let vst2 = builtin.vision_status();
    assert_eq!(vst2["dialog_llm"]["configured"], false);
    assert_eq!(vst2["dialog_llm"]["from_registry"], true);
    assert_eq!(
        vst2["dialog_llm"]["model"], "",
        "voice_llm 账本失效时绝不可把旧 builtin_models.llm 展示成 photos target"
    );

    stop_dialog.store(true, Ordering::Relaxed);
    let _ = h_dialog.join();
}

/// P0 审查 #2 回归：`tts_bench` 必须遵守 `voice_tts` 统一账本（失效时报错且旧 TTS 桩收到 0 次请求）。
#[test]
fn fix2_tts_bench_uses_registry_and_blocks_legacy_outbound_when_disabled() {
    use moss_voice_server::{DebugTtsBenchControl as _, DebugTtsSynthRequest};

    let (legacy_port, legacy_hits, _, stop_legacy, h_legacy) = spawn_recording_openai_stub();
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 预埋旧独立云端 TTS 配置指向本地计数桩
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_local.tts = false;
        s.builtin_models.tts = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: format!("http://127.0.0.1:{legacy_port}/v1/audio/speech"),
            model: "legacy-tts-1".into(),
            voice: "alloy".into(),
            speed: 1.0,
            prompt_text: String::new(),
        });
        Ok(())
    })
    .unwrap();
    host.db
        .lock()
        .unwrap()
        .set_secret("voice.tts.main", "sk-legacy-tts", 0.0)
        .unwrap();

    let (p_tts, scope_tts, rev) = create_provider(
        &host,
        "Registry-TTS",
        "openai_compat",
        "https://tts.example.test/v1",
        Some("sk-reg-tts"),
        0,
    );
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({
            "mode": "registry_ref",
            "provider_id": p_tts,
            "model_id": "reg-tts-pro",
            "expected_binding_scope": scope_tts,
            "extras": { "voice": "nova", "speed": 1.1 },
        }),
        rev,
    );
    // 停用账本 TTS 供应商
    let (st, val) = api_json(
        &host,
        "PUT",
        &format!("/api/ai/providers/{p_tts}"),
        Some(json!({
            "name": "Registry-TTS",
            "protocol": "openai_compat",
            "enabled": false,
            "base_url": "https://tts.example.test/v1",
            "key_requirement": "required",
            "key_action": { "action": "keep" },
            "expected_registry_revision": rev,
        })),
    );
    assert_eq!(st, 200, "{val}");

    let bench = super::tts_bench::DesktopTtsBenchControl::new(Arc::downgrade(&builtin));
    let overview = bench.list_models().expect("list_models 应返回账本失效态");
    let cloud_entry = overview
        .models
        .iter()
        .find(|m| m.id == "cloud")
        .expect("应列出云端账本条目");
    assert!(
        !cloud_entry.ready,
        "voice_tts 账本已停用时列表不得显示 ready=true"
    );
    assert!(
        cloud_entry.label.contains("reg-tts-pro"),
        "列表应展示账本模型而非旧配置: {}",
        cloud_entry.label
    );

    let auth = builtin.enable_debug_gate_for_test();
    let synth_err = bench
        .synthesize(DebugTtsSynthRequest {
            model_id: "cloud".into(),
            text: "测速文本".into(),
            speaker: None,
            speed: None,
            accept_cost: true,
            auth,
            cancel_tx: None,
            cancel_rx: None,
        })
        .unwrap_err();
    assert!(
        synth_err.http_status >= 400,
        "停用账本 TTS 后横评合成必须报错"
    );
    assert_eq!(
        legacy_hits.load(Ordering::SeqCst),
        0,
        "硬断言：voice_tts 绑定账本失效时绝不得绕过账本向旧 TTS 桩发任何请求"
    );

    stop_legacy.store(true, Ordering::Relaxed);
    let _ = h_legacy.join();
}

/// P0 审查 #3 回归：纯统一账本用户（无旧 `builtin_models.{asr,llm,tts}`）切换 Jev 粗筛必须热替换，不整机重启。
#[test]
fn fix3_pure_registry_local_save_hot_swaps_without_restart() {
    let (stub_port, _, _, stop_stub, h_stub) = spawn_recording_openai_stub();
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_ws_port = 0;
        s.builtin_http_port = 0;
        s.builtin_mqtt_enabled = false;
        s.builtin_models.llm = None;
        s.builtin_models.asr = None;
        s.builtin_models.tts = None;
        Ok(())
    })
    .unwrap();

    let stub_url = format!("http://127.0.0.1:{stub_port}/v1");
    let (p_id, scope, rev) = create_provider(
        &host,
        "Pure-Reg",
        "local_gateway",
        &stub_url,
        Some("sk-pure"),
        0,
    );
    let rev = bind_slot(
        &host,
        "voice_llm",
        json!({ "mode": "registry_ref", "provider_id": p_id, "model_id": "m-llm", "expected_binding_scope": scope, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_asr",
        json!({ "mode": "registry_ref", "provider_id": p_id, "model_id": "m-asr", "expected_binding_scope": scope, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({ "mode": "registry_ref", "provider_id": p_id, "model_id": "m-tts", "expected_binding_scope": scope, "extras": {} }),
        rev,
    );
    let _rev = bind_slot(
        &host,
        "voice_jev",
        json!({ "mode": "registry_ref", "provider_id": p_id, "model_id": "typesafe/jev-1.14", "expected_binding_scope": scope, "extras": {} }),
        rev,
    );

    builtin.start().expect("纯账本应启动进入对话模式");
    let ws_before = builtin.status()["ws_port"].as_u64().unwrap();
    assert_eq!(builtin.status()["mode"], "chat");

    let res = builtin
        .local_save(&json!({ "jev_filter_enabled": true }))
        .expect("切换 Jev 粗筛应成功");
    assert_eq!(
        res["hot_applied"], true,
        "纯账本用户切换 Jev 粗筛 必须走热替换: {res}"
    );
    assert_eq!(
        res["restarted"], false,
        "纯账本用户切换 Jev 粗筛 不得触发整机重启: {res}"
    );
    assert_eq!(
        builtin.status()["ws_port"].as_u64().unwrap(),
        ws_before,
        "未整机重启时运行中监听端口应保持不变"
    );

    let _ = builtin.stop();
    stop_stub.store(true, Ordering::Relaxed);
    let _ = h_stub.join();
}

/// P0 审查 #4 回归：回声模式下未就绪时不得伪推进 `applied_voice_registry_revision`；三槽修好后自动重启进入对话模式并标 `restarted`。
#[test]
fn fix4_echo_mode_holds_applied_revision_and_auto_restarts_to_chat_when_repaired() {
    let (stub_port, _, _, stop_stub, h_stub) = spawn_recording_openai_stub();
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_ws_port = 0;
        s.builtin_http_port = 0;
        s.builtin_mqtt_enabled = false;
        s.builtin_models.llm = None;
        s.builtin_models.asr = None;
        s.builtin_models.tts = None;
        Ok(())
    })
    .unwrap();

    let stub_url = format!("http://127.0.0.1:{stub_port}/v1");
    let (p_ok, scope_ok, rev) = create_provider(
        &host,
        "Audio-OK",
        "local_gateway",
        &stub_url,
        Some("sk-ok"),
        0,
    );
    let (p_llm, scope_llm, rev) = create_provider(
        &host,
        "Llm-Repair",
        "local_gateway",
        &stub_url,
        Some("sk-llm"),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_asr",
        json!({ "mode": "registry_ref", "provider_id": p_ok, "model_id": "m-asr", "expected_binding_scope": scope_ok, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({ "mode": "registry_ref", "provider_id": p_ok, "model_id": "m-tts", "expected_binding_scope": scope_ok, "extras": {} }),
        rev,
    );

    // 缺少 voice_llm：启动进入回声模式
    builtin.start().expect("缺少大模型应以回声模式启动");
    assert_eq!(builtin.status()["mode"], "echo");

    // 停用 p_llm 并绑定到 voice_llm：三槽仍未齐，不得把 applied_voice_registry_revision 推进到最新
    let (st, val) = api_json(
        &host,
        "PUT",
        &format!("/api/ai/providers/{p_llm}"),
        Some(json!({
            "name": "Llm-Repair",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": false,
            "base_url": stub_url,
            "key_requirement": "required",
            "key_action": { "action": "keep" },
            "expected_registry_revision": rev,
        })),
    );
    assert_eq!(st, 200, "{val}");
    let rev = val["result"]["registry_revision"].as_u64().unwrap();
    let (st, bind_val) = api_json(
        &host,
        "PUT",
        "/api/ai/slots/voice_llm",
        Some(json!({
            "binding": { "mode": "registry_ref", "provider_id": p_llm, "model_id": "m-llm", "expected_binding_scope": scope_llm, "extras": {} },
            "expected_registry_revision": rev,
        })),
    );
    assert_eq!(st, 200, "{bind_val}");
    let rev = bind_val["result"]["registry_revision"].as_u64().unwrap();
    assert_eq!(
        bind_val["result"]["voice_sync"]["applied_mode"],
        "echo_mode"
    );
    assert!(
        bind_val["result"]["voice_sync"]["applied_voice_registry_revision"]
            .as_u64()
            .unwrap()
            < rev,
        "回声模式未就绪时绝不得把 applied_voice_registry_revision 推进到 saved_registry_revision"
    );

    // 恢复启用 p_llm：后台自动重启切入对话模式并回写 restarted
    let (st, repair_val) = api_json(
        &host,
        "PUT",
        &format!("/api/ai/providers/{p_llm}"),
        Some(json!({
            "name": "Llm-Repair",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": true,
            "base_url": stub_url,
            "key_requirement": "required",
            "key_action": { "action": "keep" },
            "expected_registry_revision": rev,
        })),
    );
    assert_eq!(st, 200, "{repair_val}");
    let target_rev = repair_val["result"]["registry_revision"].as_u64().unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut final_sync = repair_val["result"]["voice_sync"].clone();
    while final_sync["applied_mode"] == "pending" && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(30));
        let (_, snap) = api_json(&host, "GET", "/api/ai/providers", None);
        final_sync = snap["result"]["voice_sync"].clone();
    }
    assert_eq!(
        final_sync["applied_mode"], "restarted",
        "回声模式补齐三槽后应自动重启并报告 restarted: {final_sync}"
    );
    assert_eq!(
        final_sync["applied_voice_registry_revision"].as_u64(),
        Some(target_rev)
    );
    assert_eq!(builtin.status()["mode"], "chat");

    let _ = builtin.stop();
    stop_stub.store(true, Ordering::Relaxed);
    let _ = h_stub.join();
}

/// P0 审查 #5 回归：持有 `lifecycle` 锁时，账本 PUT 必须在 1 秒内返回 `pending` 不阻塞 HTTP 名额，
/// 锁释放后后台合并线程自动补齐吊销并更新 `GET /api/ai/providers` 的 `voice_sync`。
#[test]
fn fix5_registry_write_returns_pending_within_1s_while_lifecycle_locked() {
    let (stub_port, _, _, stop_stub, h_stub) = spawn_recording_openai_stub();
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_ws_port = 0;
        s.builtin_http_port = 0;
        s.builtin_mqtt_enabled = false;
        Ok(())
    })
    .unwrap();

    let stub_url = format!("http://127.0.0.1:{stub_port}/v1");
    let (p_id, scope, rev) = create_provider(
        &host,
        "Lock-Test",
        "local_gateway",
        &stub_url,
        Some("sk-lock"),
        0,
    );
    let rev = bind_slot(
        &host,
        "voice_llm",
        json!({ "mode": "registry_ref", "provider_id": p_id, "model_id": "m-llm", "expected_binding_scope": scope, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_asr",
        json!({ "mode": "registry_ref", "provider_id": p_id, "model_id": "m-asr", "expected_binding_scope": scope, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({ "mode": "registry_ref", "provider_id": p_id, "model_id": "m-tts", "expected_binding_scope": scope, "extras": {} }),
        rev,
    );

    builtin.start().unwrap();
    assert_eq!(builtin.status()["mode"], "chat");

    // 模拟 start/restart 长时间占用 lifecycle 锁
    let life_guard = builtin.lifecycle.lock().unwrap();
    let started = std::time::Instant::now();
    let (st, put_val) = api_json(
        &host,
        "PUT",
        &format!("/api/ai/providers/{p_id}"),
        Some(json!({
            "name": "Lock-Test",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": false,
            "base_url": stub_url,
            "key_requirement": "required",
            "key_action": { "action": "keep" },
            "expected_registry_revision": rev,
        })),
    );
    let elapsed = started.elapsed();
    assert_eq!(st, 200, "{put_val}");
    assert!(
        elapsed < std::time::Duration::from_secs(1),
        "持 lifecycle 锁时账本 PUT 必须在 1 秒内返回，实测 {elapsed:?}"
    );
    assert_eq!(put_val["result"]["voice_sync"]["applied_mode"], "pending");
    let target_rev = put_val["result"]["registry_revision"].as_u64().unwrap();

    // 释放 lifecycle 锁：后台线程应自动完成热换吊销并回写状态
    drop(life_guard);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut final_sync = put_val["result"]["voice_sync"].clone();
    while final_sync["applied_mode"] == "pending" && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let (_, snap) = api_json(&host, "GET", "/api/ai/providers", None);
        final_sync = snap["result"]["voice_sync"].clone();
    }
    assert_eq!(
        final_sync["applied_mode"], "hot_swapped_with_revoked",
        "释放 lifecycle 锁后后台应自动补齐吊销: {final_sync}"
    );
    assert_eq!(
        final_sync["applied_voice_registry_revision"].as_u64(),
        Some(target_rev)
    );

    let live_pipe = builtin
        .server
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .snapshot_pipeline()
        .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    assert!(
        crate::block_on(live_pipe.llm.chat(&[], &[], tx)).is_err(),
        "后台补齐吊销后 LLM 应已替换为 RevokedLlm"
    );

    let _ = builtin.stop();
    stop_stub.store(true, Ordering::Relaxed);
    let _ = h_stub.join();
}

/// P0 审查 #6 回归：修改无关槽位（`draw_image`）不得清空 `VisionPhotos`、不得重建语音流水线、不得触发 TTS 预热；
/// 修改 `voice_tts` 本身热换时也不得触发云端 TTS 预热（`rewarm = false`）且不得清空 `VisionPhotos`。
#[test]
fn fix6_unrelated_slot_write_preserves_vision_photos_and_zero_tts_prewarm() {
    let (llm_port, _, _, stop_llm, h_llm) = spawn_recording_openai_stub();
    let (tts1_port, tts1_hits, _, stop_tts1, h_tts1) = spawn_recording_openai_stub();
    let (tts2_port, tts2_hits, _, stop_tts2, h_tts2) = spawn_recording_openai_stub();
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_ws_port = 0;
        s.builtin_http_port = 0;
        s.builtin_mqtt_enabled = false;
        s.builtin_vision.source = Some(moss_voice::settings::VisionSource::Dedicated);
        s.builtin_vision.keep_in_history = true;
        Ok(())
    })
    .unwrap();

    let llm_url = format!("http://127.0.0.1:{llm_port}/v1");
    let tts1_url = format!("http://127.0.0.1:{tts1_port}/v1");
    let tts2_url = format!("http://127.0.0.1:{tts2_port}/v1");
    let (p_llm, scope_llm, rev) = create_provider(
        &host,
        "Voice-Core",
        "local_gateway",
        &llm_url,
        Some("sk-core"),
        0,
    );
    let (p_tts1, scope_tts1, rev) = create_provider(
        &host,
        "Voice-Tts-1",
        "local_gateway",
        &tts1_url,
        Some("sk-tts1"),
        rev,
    );
    let (p_tts2, scope_tts2, rev) = create_provider(
        &host,
        "Voice-Tts-2",
        "local_gateway",
        &tts2_url,
        Some("sk-tts2"),
        rev,
    );
    let (p_draw, scope_draw, rev) = create_provider(
        &host,
        "Draw-Only",
        "openai_compat",
        "https://draw.example.test/v1",
        Some("sk-draw"),
        rev,
    );

    let rev = bind_slot(
        &host,
        "voice_llm",
        json!({ "mode": "registry_ref", "provider_id": p_llm, "model_id": "m-llm", "expected_binding_scope": scope_llm, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_asr",
        json!({ "mode": "registry_ref", "provider_id": p_llm, "model_id": "m-asr", "expected_binding_scope": scope_llm, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_vision",
        json!({ "mode": "registry_ref", "provider_id": p_llm, "model_id": "m-vis", "expected_binding_scope": scope_llm, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({ "mode": "registry_ref", "provider_id": p_tts1, "model_id": "m-tts1", "expected_binding_scope": scope_tts1, "extras": {} }),
        rev,
    );

    builtin.start().unwrap();
    assert_eq!(builtin.status()["mode"], "chat");
    // 等待启动期异步预热彻底停稳（不再按固定 120ms 拍快照，避免高负载 CI 下预热半途采样把后续正常启动预热误算成 draw_image 触发）
    let settle_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut last_hits = tts1_hits.load(Ordering::SeqCst);
    let mut stable_since = std::time::Instant::now();
    while std::time::Instant::now() < settle_deadline {
        std::thread::sleep(std::time::Duration::from_millis(25));
        let cur = tts1_hits.load(Ordering::SeqCst);
        if cur != last_hits {
            last_hits = cur;
            stable_since = std::time::Instant::now();
        } else if cur > 0 && stable_since.elapsed() >= std::time::Duration::from_millis(200) {
            break;
        }
    }
    let tts1_baseline = tts1_hits.load(Ordering::SeqCst);

    // 存入一张当前有效代次的真实暂存照片
    let factory = builtin.vision_factory();
    let photo_gen = factory.open().expect("视觉会话应可打开").generation;
    let photos = builtin
        .server
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .vision_photos();
    photos.put(
        "dev-draw",
        moss_voice_server::vision::Photo {
            question: "这是什么".into(),
            text: "一块木板".into(),
            data_url: "data:image/png;base64,iVBORw0KGgo=".into(),
            vision_auth_generation: photo_gen,
        },
    );
    assert!(photos.peek_message("dev-draw").is_some());

    // 1) 改 draw_image（与语音无关）：applied_mode = unchanged，照片保留，TTS 零调用
    let (st, draw_val) = api_json(
        &host,
        "PUT",
        "/api/ai/slots/draw_image",
        Some(json!({
            "binding": { "mode": "registry_ref", "provider_id": p_draw, "model_id": "img-1", "expected_binding_scope": scope_draw, "extras": {} },
            "expected_registry_revision": rev,
        })),
    );
    assert_eq!(st, 200, "{draw_val}");
    let rev = draw_val["result"]["registry_revision"].as_u64().unwrap();
    assert_eq!(
        draw_val["result"]["voice_sync"]["applied_mode"],
        "unchanged"
    );
    std::thread::sleep(std::time::Duration::from_millis(80));
    assert!(
        photos.peek_message("dev-draw").is_some(),
        "修改 draw_image 绝不得清空 VisionPhotos"
    );
    assert_eq!(
        tts1_hits.load(Ordering::SeqCst),
        tts1_baseline,
        "修改 draw_image 绝不得重新触发 TTS 合成预热"
    );

    // 2) 仅切换 voice_tts 到新桩 tts2：不触发收费预热（new_tts_hits == 0），且不清空 VisionPhotos
    let (st, tts_val) = api_json(
        &host,
        "PUT",
        "/api/ai/slots/voice_tts",
        Some(json!({
            "binding": { "mode": "registry_ref", "provider_id": p_tts2, "model_id": "m-tts2", "expected_binding_scope": scope_tts2, "extras": {} },
            "expected_registry_revision": rev,
        })),
    );
    assert_eq!(st, 200, "{tts_val}");
    assert_eq!(
        tts_val["result"]["voice_sync"]["applied_mode"],
        "hot_swapped"
    );
    std::thread::sleep(std::time::Duration::from_millis(80));
    assert_eq!(
        tts2_hits.load(Ordering::SeqCst),
        0,
        "账本热换 voice_tts 不得触发云端 TTS 固定话术预热（rewarm=false）"
    );
    assert!(
        photos.peek_message("dev-draw").is_some(),
        "仅改 voice_tts 不得清空 VisionPhotos"
    );

    let _ = builtin.stop();
    stop_llm.store(true, Ordering::Relaxed);
    stop_tts1.store(true, Ordering::Relaxed);
    stop_tts2.store(true, Ordering::Relaxed);
    let _ = h_llm.join();
    let _ = h_tts1.join();
    let _ = h_tts2.join();
}

/// P0 审查 #7 & #8 回归：使用真实 `DesktopVisionFactory` + 真实运行中 `VoiceServer` + 真实本机 HTTP 大模型桩，
/// 端到端验证 A11 全部负向路径与反向泄漏阻断：
/// 1) `open()` 拿到旧代次 `g_a1` → 账本切 `A → B` 触发 `sync` → 已存照片被清空、迟到 `put(g_a1)` 被拒（`take() == None`）、真实发给 `B` 的请求含 0 张图；
/// 2) 反向泄漏阻断（#7）：切换前快照的旧管线 `old_pipe_a` 被标 `llm_superseded`，即使拿到 `B` 态新代次 `g_b` 照片，发给 `A` 的请求仍含 0 张图；而新管线 `B` 收到 `g_b` 时正常带图（正对照）；
/// 3) `A → B → A` 切回后，旧代次 `g_a1` 迟到 `put` 被拒且真实发给 `A` 的请求仍含 0 张图。
#[test]
fn fix7_and_fix8_real_e2e_a11_desktop_factory_running_server_and_reverse_leak() {
    use moss_voice_providers::ChatMessage;
    use moss_voice_server::conversation::{TurnEvent, TurnInput, spawn_turn_with_vision};

    let (port_a, _, bodies_a, stop_a, h_a) = spawn_recording_openai_stub();
    let (port_b, _, bodies_b, stop_b, h_b) = spawn_recording_openai_stub();
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_ws_port = 0;
        s.builtin_http_port = 0;
        s.builtin_mqtt_enabled = false;
        s.builtin_vision.source = Some(moss_voice::settings::VisionSource::Dedicated);
        s.builtin_vision.keep_in_history = true;
        Ok(())
    })
    .unwrap();

    let url_a = format!("http://127.0.0.1:{port_a}/v1");
    let url_b = format!("http://127.0.0.1:{port_b}/v1");
    let (p_a, scope_a, rev) =
        create_provider(&host, "Llm-A", "local_gateway", &url_a, Some("sk-a"), 0);
    let (p_b, scope_b, rev) =
        create_provider(&host, "Llm-B", "local_gateway", &url_b, Some("sk-b"), rev);
    let rev = bind_slot(
        &host,
        "voice_llm",
        json!({ "mode": "registry_ref", "provider_id": p_a, "model_id": "model-a", "expected_binding_scope": scope_a, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_asr",
        json!({ "mode": "registry_ref", "provider_id": p_a, "model_id": "asr-a", "expected_binding_scope": scope_a, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({ "mode": "registry_ref", "provider_id": p_a, "model_id": "tts-a", "expected_binding_scope": scope_a, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_vision",
        json!({ "mode": "registry_ref", "provider_id": p_a, "model_id": "vis-a", "expected_binding_scope": scope_a, "extras": {} }),
        rev,
    );

    // 预先把 A 与 B 标为支持看图，确保正向测试里 keep_in_history() 为 true
    let settings_a = builtin.settings();
    let (_, ep_a) = BuiltinVoice::resolve_vision_slot_endpoints(&host, &settings_a);
    let probe_a = ep_a.as_ready().expect("A 态对话端点应有效").probe_key();
    builtin
        .vision_probe_cache
        .set_key(&probe_a, DialogVisionSupport::Supports);

    builtin.start().expect("真实 VoiceServer 应成功启动");
    assert_eq!(builtin.status()["mode"], "chat");

    let (conversation, photos, old_pipe_a) = {
        let guard = builtin.server.lock().unwrap();
        let server = guard.as_ref().unwrap();
        (
            server.conversation().unwrap(),
            server.vision_photos(),
            server.snapshot_pipeline().unwrap(),
        )
    };

    let factory = builtin.vision_factory();
    let g_a1 = factory.open().expect("A 态 open 应成功").generation;
    assert!(factory.keep_in_history());
    host.api_service
        .set_disabled_tools([moss_voice_server::CAMERA_LOOK_TOOL_NAME.to_owned()]);
    assert!(
        !factory.keep_in_history() && factory.dialog_history_probe().is_none(),
        "关掉看图工具后，已留在对话里的照片也不能再发给大模型"
    );
    host.api_service.set_disabled_tools([]);

    // 在切换前先放入一张有效照片，验证 sync 会立刻清空运行中 VisionPhotos
    photos.put(
        "dev-pre",
        moss_voice_server::vision::Photo {
            question: "看看".into(),
            text: "旧木板".into(),
            data_url: "data:image/png;base64,iVBORw0KGgo=".into(),
            vision_auth_generation: g_a1,
        },
    );
    assert!(photos.peek_message("dev-pre").is_some());

    // 1) A → B 切换（触发真实 sync_provider_registry → 前后双 bump + invalidate_vision_generation）
    let rev = bind_slot(
        &host,
        "voice_llm",
        json!({ "mode": "registry_ref", "provider_id": p_b, "model_id": "model-b", "expected_binding_scope": scope_b, "extras": {} }),
        rev,
    );
    let settings_b = builtin.settings();
    let (_, ep_b) = BuiltinVoice::resolve_vision_slot_endpoints(&host, &settings_b);
    let probe_b = ep_b.as_ready().expect("B 态对话端点应有效").probe_key();
    builtin
        .vision_probe_cache
        .set_key(&probe_b, DialogVisionSupport::Supports);

    assert!(
        photos.take("dev-pre").is_none(),
        "sync_provider_registry 必须清空切换前已暂存的运行中照片"
    );
    // 模拟在途视觉请求迟到完成：用旧代次 g_a1 调 put 必须被原子拒绝
    photos.put(
        "dev-late",
        moss_voice_server::vision::Photo {
            question: "迟到照片".into(),
            text: "旧照片".into(),
            data_url: "data:image/png;base64,iVBORw0KGgo=".into(),
            vision_auth_generation: g_a1,
        },
    );
    assert!(
        photos.take("dev-late").is_none(),
        "A11 硬断言：账本切换后用旧代次 g_a1 调 put，take() 必须返回 None"
    );

    let run_real_turn = |pipeline_override: Option<Arc<moss_voice_server::PipelineBundle>>,
                         photo_gen: u64| {
        let conv = conversation.clone();
        let vis: Arc<dyn moss_voice_server::vision::VisionFactory> =
            Arc::new(builtin.vision_factory());
        let history = vec![ChatMessage::photo_with_generation(
            "看看刚才拍的：旧摘要",
            "data:image/png;base64,iVBORw0KGgo=",
            photo_gen,
        )];
        crate::block_on(async move {
            let (_handle, mut rx) = spawn_turn_with_vision(
                conv,
                pipeline_override,
                ToolContext {
                    device_id: "dev-a11".into(),
                    session_id: "sess-a11".into(),
                    requested_at: std::time::Instant::now(),
                },
                TurnInput::Text {
                    text: "帮我描述一下刚才的图片".into(),
                    simulated: false,
                    device_silent: true,
                },
                history,
                Some(vis),
            );
            while let Some(ev) = rx.recv().await {
                if matches!(ev, TurnEvent::Done { .. }) {
                    break;
                }
            }
        });
    };

    // 1b) 携带旧代次 g_a1 的历史照片走真实 Conversation + 真实 DesktopVisionFactory → B 桩必须收到 0 张图
    bodies_b.lock().unwrap().clear();
    run_real_turn(None, g_a1);
    {
        let b_reqs = bodies_b.lock().unwrap();
        assert!(
            !b_reqs.is_empty(),
            "B 桩应收到本轮对话请求（仅文本、无旧图）"
        );
        assert!(
            b_reqs.iter().all(|body| !body.contains("image_url")),
            "A11 硬断言：旧代次 g_a1 照片绝不得发给 B 桩: {b_reqs:?}"
        );
    }

    // 2) 反向泄漏阻断（#7）：旧管线 old_pipe_a 已被标记 llm_superseded；
    // 即使拿到 B 态刚采集的新代次 g_b，发往 A 桩的请求仍必须含 0 张图；而新管线 B 收到 g_b 时正常带图（正对照）。
    let g_b = factory.open().expect("B 态 open 应成功").generation;
    assert!(g_b > g_a1);
    assert!(
        old_pipe_a.is_llm_superseded(),
        "切走后旧管线快照必须标记 llm_superseded"
    );

    bodies_a.lock().unwrap().clear();
    run_real_turn(Some(old_pipe_a), g_b);
    {
        let a_reqs = bodies_a.lock().unwrap();
        assert!(
            a_reqs.iter().all(|body| !body.contains("image_url")),
            "A11 反向泄漏硬断言：旧管线 old_pipe_a 绝不得把 B 态新代次 g_b 照片发给旧模型 A: {a_reqs:?}"
        );
    }

    bodies_b.lock().unwrap().clear();
    run_real_turn(None, g_b);
    {
        let b_reqs = bodies_b.lock().unwrap();
        assert!(
            b_reqs.iter().any(|body| body.contains("image_url")),
            "正对照失败：B 态新管线收到合法新代次 g_b 照片时应正常携带 image_url: {b_reqs:?}"
        );
    }

    // 3) B → A 切回完全相同的原供应商 A：旧代次 g_a1 仍绝不可复活（put 被拒 + 真实发往 A 含 0 张图）
    let _rev = bind_slot(
        &host,
        "voice_llm",
        json!({ "mode": "registry_ref", "provider_id": p_a, "model_id": "model-a", "expected_binding_scope": scope_a, "extras": {} }),
        rev,
    );
    let g_a2 = factory.open().expect("切回 A 态 open 应成功").generation;
    assert!(g_a2 > g_b && g_a2 > g_a1);
    photos.put(
        "dev-aba",
        moss_voice_server::vision::Photo {
            question: "切回迟到".into(),
            text: "旧图".into(),
            data_url: "data:image/png;base64,iVBORw0KGgo=".into(),
            vision_auth_generation: g_a1,
        },
    );
    assert!(
        photos.take("dev-aba").is_none(),
        "A11 硬断言：A → B → A 切回后旧代次 g_a1 的 put 仍必须被拒绝"
    );

    bodies_a.lock().unwrap().clear();
    run_real_turn(None, g_a1);
    {
        let a_reqs = bodies_a.lock().unwrap();
        assert!(!a_reqs.is_empty(), "切回 A 后本轮对话应发往 A 桩（仅文本）");
        assert!(
            a_reqs.iter().all(|body| !body.contains("image_url")),
            "A11 硬断言：A → B → A 切回后旧代次 g_a1 照片发往 A 桩仍必须为 0 张: {a_reqs:?}"
        );
    }

    let _ = builtin.stop();
    stop_a.store(true, Ordering::Relaxed);
    stop_b.store(true, Ordering::Relaxed);
    let _ = h_a.join();
    let _ = h_b.join();
}

/// P0 第 2 轮审查 #1 回归：并发账本停用 `voice_llm`（通知挂起）期间若 `try_hot_swap_locked` 仅热换了 Jev 等其他槽，
/// 绝不得用构建后的最新账本指纹覆写未重建的 `voice_llm` 指纹，否则后续 `sync_provider_registry` 会误判 `unchanged` 漏掉吊销。
#[test]
fn r2_fix1_hot_swap_other_slot_does_not_swallow_concurrent_registry_revocation() {
    use laser_runtime::provider_registry::{KeyAction, UpdateProviderInput, update_provider};
    use moss_ai_protocol::registry::{KeyRequirement, LocalGatewayPreset, ProviderProtocolFamily};

    let (stub_port, stub_hits, _, stop_stub, h_stub) = spawn_recording_openai_stub();
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_ws_port = 0;
        s.builtin_http_port = 0;
        s.builtin_mqtt_enabled = false;
        s.builtin_models.llm = None;
        s.builtin_models.asr = None;
        s.builtin_models.tts = None;
        Ok(())
    })
    .unwrap();

    let stub_url = format!("http://127.0.0.1:{stub_port}/v1");
    let (p_id, scope, rev) = create_provider(
        &host,
        "Concurrent-Revoke",
        "local_gateway",
        &stub_url,
        Some("sk-concurrent"),
        0,
    );
    let rev = bind_slot(
        &host,
        "voice_llm",
        json!({ "mode": "registry_ref", "provider_id": p_id, "model_id": "m-llm", "expected_binding_scope": scope, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_asr",
        json!({ "mode": "registry_ref", "provider_id": p_id, "model_id": "m-asr", "expected_binding_scope": scope, "extras": {} }),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({ "mode": "registry_ref", "provider_id": p_id, "model_id": "m-tts", "expected_binding_scope": scope, "extras": {} }),
        rev,
    );

    builtin.start().expect("纯账本服务应启动进入对话模式");
    assert_eq!(builtin.status()["mode"], "chat");
    std::thread::sleep(std::time::Duration::from_millis(80));

    // 模拟并发账本停用已提交 SQLite，但通知尚在排队等待 lifecycle 锁
    let new_rev = {
        let db = host.db.lock().unwrap();
        update_provider(
            &db,
            &p_id,
            UpdateProviderInput {
                name: "Concurrent-Revoke".into(),
                protocol: ProviderProtocolFamily::LocalGateway,
                gateway_preset: Some(LocalGatewayPreset::CustomLoopback),
                enabled: false,
                base_url: stub_url.clone(),
                key_requirement: KeyRequirement::Required,
                key_action: KeyAction::Keep {},
                vendor_id: None,
                region_id: None,
                expected_registry_revision: rev,
            },
            laser_runtime::provider_registry::now_ms(),
        )
        .expect("直接停用供应商应成功")
        .registry_revision
    };

    // 触发一次只热换 Jev 开关的 try_hot_swap_locked（模拟并发期间正在热换其他槽、绝不重建 voice_llm）
    let mut next_settings = builtin.settings();
    next_settings.builtin_local.jev_filter_enabled =
        !next_settings.builtin_local.jev_filter_enabled;
    let swap_outcome = {
        let _life = builtin.lifecycle.lock().unwrap();
        builtin
            .try_hot_swap_locked(&next_settings, false, false, true, false)
            .expect("只热换 Jev 开关应成功")
    };
    assert!(
        matches!(swap_outcome, HotSwapOutcome::Applied),
        "必须真实执行完 try_hot_swap_locked 热换路径，才能验证其尾部不会覆写 voice_llm 指纹"
    );

    // 挂起的后台通知拿到锁后执行 sync_provider_registry：必须仍检测到 voice_llm 已停用并注入 RevokedLlm
    let outcome = builtin.sync_provider_registry(new_rev);
    assert_eq!(
        outcome.applied_mode, "hot_swapped_with_revoked",
        "其他槽热换绝不可吞掉并发账本停用，必须仍识别为 hot_swapped_with_revoked: {outcome:?}"
    );
    assert!(
        outcome.revoked_slots.iter().any(|s| s == "voice_llm"),
        "revoked_slots 必须包含 voice_llm: {:?}",
        outcome.revoked_slots
    );

    let hits_before = stub_hits.load(Ordering::SeqCst);
    let live_pipe = builtin
        .server
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .snapshot_pipeline()
        .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    assert!(
        crate::block_on(live_pipe.llm.chat(&[], &[], tx)).is_err(),
        "并发停用后运行中 LLM 必须已替换为 RevokedLlm"
    );
    assert_eq!(
        stub_hits.load(Ordering::SeqCst),
        hits_before,
        "硬断言：旧凭据桩服务新增请求必须严格为 0"
    );

    let _ = builtin.stop();
    stop_stub.store(true, Ordering::Relaxed);
    let _ = h_stub.join();
}

#[test]
fn typesafe_voice_jev_slot_and_full_voice_jev_filter_with_non_decision_slot_rejection() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let (p_ts, scope_ts, rev) = create_provider(
        &host,
        "TypeSafe 官方直连",
        "typesafe",
        "https://api.typesafe.ai/v1",
        Some("ts-voice-jev-secret"),
        0,
    );

    // 1) voice_llm / voice_vision / voice_tts / voice_asr 显式拒绝 TypeSafe
    for slot in ["voice_llm", "voice_vision", "voice_tts", "voice_asr"] {
        let (st, body) = host.api_service.dispatch_json(
            "PUT",
            &format!("/api/ai/slots/{slot}"),
            &json!({
                "binding": {
                    "mode": "registry_ref",
                    "provider_id": p_ts,
                    "model_id": "jev-latest",
                    "expected_binding_scope": scope_ts,
                    "extras": {}
                },
                "expected_registry_revision": rev
            }),
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(st, 400, "非决策语音槽位 {slot} 必须拒绝 TypeSafe: {body}");
    }

    // 2) voice_jev 允许 TypeSafe + jev-latest，effective_url 归一化为 https://api.typesafe.ai/v1/systemone
    let _rev = bind_slot(
        &host,
        "voice_jev",
        json!({
            "mode": "registry_ref",
            "provider_id": p_ts,
            "model_id": "jev-latest",
            "expected_binding_scope": scope_ts,
            "extras": {}
        }),
        rev,
    );

    let resolved = builtin
        .resolve_cloud_voice_jev()
        .expect("TypeSafe 绑定 voice_jev 应解析成功")
        .expect("预期解析出 RegistryCloudJev");
    assert_eq!(resolved.endpoint, laser_contracts::TYPESAFE_SYSTEMONE_URL);
    assert_eq!(resolved.model, laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL);
    assert!(!resolved.allow_anonymous_loopback);
    assert_eq!(
        (resolved.secret_reader)().as_deref(),
        Some("ts-voice-jev-secret")
    );

    // 3) 启用 TypeSafe 后与本地 OneJev / OpenRouter 走完全同一套全量 VoiceJevFilter 任务
    let experience = moss_voice::settings::BuiltinLocal {
        jev_filter_enabled: true,
        jev_model: laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL.into(),
        ..Default::default()
    };

    let (filter_opt, label_opt) = builtin
        .build_jev_filter_and_label(&experience)
        .expect("TypeSafe 构造全量 VoiceJevFilter 不应报错");
    assert!(
        filter_opt.is_some(),
        "TypeSafe 必须构造出全量 VoiceJevFilter"
    );
    assert_eq!(label_opt.as_deref(), Some("Jev:jev-latest"));

    let st = builtin.status();
    assert_eq!(st["jev"]["binding_mode"], "registry_ref");
    assert_eq!(st["local"]["jev_key_configured"], true);
}

#[test]
fn dashscope_asr_rejected_on_save_and_for_old_bindings_before_recording_upload() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let (port, hits, bodies, stop, handle) = spawn_recording_openai_stub();
    let (pid, scope, rev) = create_provider(
        &host,
        "百炼识别",
        "dashscope",
        &format!("http://127.0.0.1:{port}"),
        Some("sk-test"),
        0,
    );
    let binding = json!({"mode":"registry_ref","provider_id":pid,"model_id":"qwen3-asr-flash","expected_binding_scope":scope,"extras":{}});
    let (status, body) = api_json(
        &host,
        "PUT",
        "/api/ai/slots/voice_asr",
        Some(json!({"binding":binding, "expected_registry_revision":rev})),
    );
    assert_eq!(status, 400, "{body}");
    assert!(body.to_string().contains("/audio/transcriptions"), "{body}");
    // 模拟旧版已经落库的绑定，验证升级后未重新保存也不能发送。
    host.db
        .lock()
        .unwrap()
        .test_connection()
        .execute(
            "UPDATE ai_slots SET binding_json = ?1 WHERE slot_kind = 'voice_asr'",
            [binding.to_string()],
        )
        .unwrap();
    let result = builtin.resolve_cloud_voice_asr(&[]);
    let Err(err) = result else {
        panic!("旧百炼识别槽必须拒绝解析");
    };
    assert_eq!(err.status, 400);
    assert!(err.message.contains("/audio/transcriptions"));
    assert!(
        !builtin
            .compute_voice_registry_fingerprint()
            .voice_asr
            .outbound_ok
    );
    stop.store(true, Ordering::Release);
    handle.join().unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert!(bodies.lock().unwrap().is_empty());
}

#[test]
fn dashscope_registry_tts_preserves_tenant_scope_through_synthesis() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let (port, hits, bodies, stop, handle) = spawn_recording_openai_stub();
    let (pid, scope, rev) = create_provider(
        &host,
        "百炼合成",
        "dashscope",
        &format!("http://127.0.0.1:{port}/tenant/compatible-mode/v1"),
        Some("sk-test"),
        0,
    );
    bind_slot(
        &host,
        "voice_tts",
        json!({
            "mode": "registry_ref",
            "provider_id": pid,
            "model_id": "qwen3-tts-flash",
            "expected_binding_scope": scope,
            "extras": {"voice": "Cherry", "speed": 1.25}
        }),
        rev,
    );
    assert!(
        builtin
            .compute_voice_registry_fingerprint()
            .voice_tts
            .outbound_ok
    );
    let (tts, streaming, _, _, _) = builtin.resolve_cloud_voice_tts().unwrap().unwrap();
    assert!(streaming);
    let pcm = crate::block_on(tts.synthesize("木板")).unwrap();
    stop.store(true, Ordering::Release);
    handle.join().unwrap();
    assert_eq!(pcm.samples, [1, 2]);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let body: Value = serde_json::from_str(&bodies.lock().unwrap()[0]).unwrap();
    assert_eq!(
        body,
        json!({"model":"qwen3-tts-flash","input":{"voice":"Cherry","text":"木板"}})
    );
}

#[test]
fn token_plan_relay_tts_is_rejected_on_save_and_for_existing_bindings() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let (pid, scope, rev) = create_provider(
        &host,
        "套餐中转",
        "dashscope",
        "https://token-plan.relay.example",
        Some("sk-test"),
        0,
    );
    let binding = json!({
        "mode": "registry_ref", "provider_id": pid, "model_id": "qwen3-tts-flash",
        "expected_binding_scope": scope, "extras": {"voice": "Cherry"}
    });
    let (status, body) = api_json(
        &host,
        "PUT",
        "/api/ai/slots/voice_tts",
        Some(json!({"binding":binding, "expected_registry_revision":rev})),
    );
    assert_eq!(status, 400, "{body}");
    assert!(body.to_string().contains("Token Plan"), "{body}");

    // 模拟旧版本的绑定，运行时和指纹检查不能依赖保存入口。
    let changed = host
        .db
        .lock()
        .unwrap()
        .test_connection()
        .execute(
            "UPDATE ai_slots SET binding_json = ?1 WHERE slot_kind = 'voice_tts'",
            [binding.to_string()],
        )
        .unwrap();
    assert_eq!(changed, 1);
    let Err(err) = builtin.resolve_cloud_voice_tts() else {
        panic!("套餐中转不能用于语音合成");
    };
    assert_eq!(err.status, 400);
    assert!(err.message.contains("Token Plan"), "{}", err.message);
    assert!(
        !builtin
            .compute_voice_registry_fingerprint()
            .voice_tts
            .outbound_ok
    );
}

#[test]
fn voice_jev_c4_c6_and_audio_c5_closed_via_catalog_single_source() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let (p_compat, scope_compat, rev) = create_provider(
        &host,
        "Compat-Jev",
        "openai_compat",
        "https://relay.example.test/v1",
        Some("sk-compat"),
        0,
    );
    let (p_ds, scope_ds, rev) = create_provider(
        &host,
        "DashScope-Jev",
        "dashscope",
        "https://dashscope.aliyuncs.com",
        Some("sk-ds"),
        rev,
    );
    let (p_or, scope_or, rev) = create_provider(
        &host,
        "OpenRouter-Official",
        "openrouter",
        "https://openrouter.ai/api/v1",
        Some("sk-or"),
        rev,
    );

    // 1) C4：旧库残留的 openai_compat / dashscope / 非 typesafe/jev-* OpenRouter 绑在 voice_jev 时，运行期与指纹均 fail-closed
    for (pid, scope, model) in [
        (&p_compat, &scope_compat, "gpt-4o-mini"),
        (&p_ds, &scope_ds, "qwen-plus"),
        (&p_or, &scope_or, "google/gemini-2.5-flash"),
    ] {
        let binding = json!({
            "mode": "registry_ref",
            "provider_id": pid,
            "model_id": model,
            "expected_binding_scope": scope,
            "extras": {},
        });
        host.db
            .lock()
            .unwrap()
            .test_connection()
            .execute(
                "UPDATE ai_slots SET binding_json = ?1 WHERE slot_kind = 'voice_jev'",
                [binding.to_string()],
            )
            .unwrap();
        let err = match builtin.resolve_cloud_voice_jev() {
            Ok(_) => panic!("voice_jev 必须拒绝非合规旧绑定 ({pid}/{model})"),
            Err(err) => err,
        };
        assert_eq!(err.status, 400, "unexpected error: {}", err.message);
        assert!(
            !builtin
                .compute_voice_registry_fingerprint()
                .voice_jev
                .outbound_ok
        );
    }

    // 2) C5：旧库残留的 OpenRouter 绑在 voice_tts / voice_asr 时，运行期按协议族 fail-closed
    for (slot_kind, label) in [("voice_tts", "tts"), ("voice_asr", "asr")] {
        let binding = json!({
            "mode": "registry_ref",
            "provider_id": p_or,
            "model_id": "whisper-1",
            "expected_binding_scope": scope_or,
            "extras": {},
        });
        host.db
            .lock()
            .unwrap()
            .test_connection()
            .execute(
                "UPDATE ai_slots SET binding_json = ?1 WHERE slot_kind = ?2",
                [binding.to_string(), slot_kind.to_owned()],
            )
            .unwrap();
        let fp = builtin.compute_voice_registry_fingerprint();
        if label == "tts" {
            let Err(err) = builtin.resolve_cloud_voice_tts() else {
                panic!("OpenRouter 绑定 voice_tts 必须拒绝解析");
            };
            assert_eq!(err.status, 400);
            assert!(!fp.voice_tts.outbound_ok);
        } else {
            let Err(err) = builtin.resolve_cloud_voice_asr(&[]) else {
                panic!("OpenRouter 绑定 voice_asr 必须拒绝解析");
            };
            assert_eq!(err.status, 400);
            assert!(!fp.voice_asr.outbound_ok);
        }
    }

    // 3) I-1 / C6：local_gateway 合法基础地址绑 voice_jev 经 resolve_cloud_voice_jev 归一为 /systemone，
    //    带操作后缀（/v1/systemone、/v1/decisions、/v1/models、/v1/chat/completions）的地址在真实
    //    set_slot_binding 与 resolve_cloud_voice_jev 均明确返回“本机网关决策槽位请填基础地址”而非 EffectiveUrlScopeMismatch
    let mut next_rev = rev;
    for (idx, (base_url, expected_endpoint)) in [
        (
            "http://127.0.0.1:18090/v1",
            "http://127.0.0.1:18090/v1/systemone",
        ),
        ("http://127.0.0.1:18090", "http://127.0.0.1:18090/systemone"),
    ]
    .into_iter()
    .enumerate()
    {
        let (p_local, scope_local, r1) = create_provider(
            &host,
            &format!("Local-Jev-{idx}"),
            "local_gateway",
            base_url,
            None,
            next_rev,
        );
        next_rev = bind_slot(
            &host,
            "voice_jev",
            json!({
                "mode": "registry_ref",
                "provider_id": p_local,
                "model_id": "onejev_1_6_4b",
                "expected_binding_scope": scope_local,
                "extras": {},
            }),
            r1,
        );
        let resolved_local = builtin
            .resolve_cloud_voice_jev()
            .expect("local_gateway voice_jev 应解析成功")
            .expect("预期解析出 RegistryCloudJev");
        assert_eq!(resolved_local.endpoint, expected_endpoint);
        assert!(resolved_local.allow_anonymous_loopback);
        assert!(
            builtin
                .compute_voice_registry_fingerprint()
                .voice_jev
                .outbound_ok
        );
    }

    for (idx, suffix_url) in [
        "http://127.0.0.1:18090/v1/systemone",
        "http://127.0.0.1:18090/v1/decisions",
        "http://127.0.0.1:18090/v1/models",
        "http://127.0.0.1:18090/v1/chat/completions",
    ]
    .into_iter()
    .enumerate()
    {
        let (p_bad, scope_bad, r1) = create_provider(
            &host,
            &format!("Local-Jev-Suffix-{idx}"),
            "local_gateway",
            suffix_url,
            None,
            next_rev,
        );
        next_rev = r1;
        let binding = json!({
            "mode": "registry_ref",
            "provider_id": p_bad,
            "model_id": "onejev_1_6_4b",
            "expected_binding_scope": scope_bad,
            "extras": {},
        });
        let (st, body) = api_json(
            &host,
            "PUT",
            "/api/ai/slots/voice_jev",
            Some(json!({
                "binding": binding,
                "expected_registry_revision": next_rev,
            })),
        );
        assert_eq!(
            st, 400,
            "set_slot_binding 必须拒绝带操作后缀的 local_gateway ({suffix_url}): {body}"
        );
        assert!(
            body.to_string().contains("本机网关决策槽位请填基础地址"),
            "set_slot_binding 应返回基础地址提示 ({suffix_url}): {body}"
        );

        // 模拟旧库残留绑定：resolve_cloud_voice_jev 必须直接报基础地址错（绝不漂成 403 effective_url_scope_mismatch）
        host.db
            .lock()
            .unwrap()
            .test_connection()
            .execute(
                "UPDATE ai_slots SET binding_json = ?1 WHERE slot_kind = 'voice_jev'",
                [binding.to_string()],
            )
            .unwrap();
        let err = match builtin.resolve_cloud_voice_jev() {
            Ok(_) => panic!("旧库残留操作后缀地址必须拒绝解析 ({suffix_url})"),
            Err(err) => err,
        };
        assert_eq!(
            err.status, 400,
            "不应落入 403 EffectiveUrlScopeMismatch ({suffix_url}): {err:?}"
        );
        assert!(
            err.message.contains("本机网关决策槽位请填基础地址"),
            "resolve_cloud_voice_jev 应返回基础地址提示 ({suffix_url}): {}",
            err.message
        );
        assert!(
            !builtin
                .compute_voice_registry_fingerprint()
                .voice_jev
                .outbound_ok
        );
    }
}

/// 启动一个本机单次或多次 WebSocket 握手请求头捕获桩（返回 HTTP 401 干净结束握手，不连任何真实外网）。
fn spawn_ws_handshake_header_stub() -> (
    u16,
    Arc<Mutex<Vec<(String, Vec<(String, String)>)>>>,
    Arc<std::sync::atomic::AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let captured = Arc::new(Mutex::new(Vec::<(String, Vec<(String, String)>)>::new()));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cap_bg = Arc::clone(&captured);
    let stop_bg = Arc::clone(&stop);
    listener.set_nonblocking(true).unwrap();
    let handle = std::thread::spawn(move || {
        use std::io::{Read as _, Write as _};
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(2)));
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = stream.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let head_str = String::from_utf8_lossy(&raw);
                    let mut lines = head_str.lines();
                    let req_line = lines.next().unwrap_or("").to_owned();
                    let mut headers = Vec::new();
                    for line in lines {
                        if line.trim().is_empty() {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_owned()));
                        }
                    }
                    if let Ok(mut list) = cap_bg.lock() {
                        list.push((req_line, headers));
                    }
                    let _ = stream.write_all(
                        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    let _ = stream.flush();
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    (port, captured, stop, handle)
}

/// 启动一个本机 GPT-SoVITS `/tts` 流式 WAV 记录桩：记录每次请求行、请求头、JSON 正文并返回有效 24 kHz WAV。
fn spawn_recording_gpt_sovits_stub() -> (
    u16,
    Arc<AtomicUsize>,
    Arc<Mutex<Vec<(String, Vec<(String, String)>, Value)>>>,
    Arc<std::sync::atomic::AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let requests = Arc::new(Mutex::new(
        Vec::<(String, Vec<(String, String)>, Value)>::new(),
    ));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hits_bg = Arc::clone(&hits);
    let reqs_bg = Arc::clone(&requests);
    let stop_bg = Arc::clone(&stop);
    listener.set_nonblocking(true).unwrap();
    let handle = std::thread::spawn(move || {
        use std::io::{Read as _, Write as _};
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(2)));
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    while let Ok(n) = stream.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if header_end.is_none()
                            && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let head_str = String::from_utf8_lossy(&raw[..pos]);
                            for line in head_str.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.trim().eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && raw.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let head_bytes = &raw[..header_end.unwrap_or(raw.len())];
                    let head_str = String::from_utf8_lossy(head_bytes);
                    let mut lines = head_str.lines();
                    let req_line = lines.next().unwrap_or("").to_owned();
                    let mut headers = Vec::new();
                    for line in lines {
                        if line.trim().is_empty() {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_owned()));
                        }
                    }
                    let body_json = header_end
                        .and_then(|end| serde_json::from_slice::<Value>(&raw[end..]).ok())
                        .unwrap_or(Value::Null);
                    hits_bg.fetch_add(1, Ordering::SeqCst);
                    if let Ok(mut list) = reqs_bg.lock() {
                        list.push((req_line, headers, body_json));
                    }
                    let wav =
                        moss_voice_providers::wav::encode_wav(&[120, -120, 240, -240], 24_000);
                    let resp_head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        wav.len()
                    );
                    let _ = stream.write_all(resp_head.as_bytes());
                    let _ = stream.write_all(&wav);
                    let _ = stream.flush();
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    (port, hits, requests, stop, handle)
}

/// Slice 4：验证 `DoubaoWs` 统一账本绑定 `voice_asr`（含 `StreamingAsr`）与 `voice_tts`，
/// 同一供应商跨 ASR/TTS 共享绑定范围，单框密钥严格按新版 `X-Api-Key` 与旧版 `X-Api-App-Key`+`X-Api-Access-Key`
/// 二选一互斥发送请求头（绝不双头并喷、绝不附带 `Authorization`），且缺音色或停用时 fail-closed 不回退旧配置。
#[test]
fn slice4_doubao_ws_registry_asr_and_tts_single_box_exclusive_auth_and_fail_closed() {
    let (ws_port, captured, stop_ws, h_ws) = spawn_ws_handshake_header_stub();
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 预埋旧配置，确认账本绑定失效或停用时绝不静默回退
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_models.asr = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://legacy-asr-never.example.test/v1/audio/transcriptions".into(),
            model: "legacy-whisper".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        s.builtin_models.tts = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://legacy-tts-never.example.test/v1/audio/speech".into(),
            model: "legacy-tts".into(),
            voice: "alloy".into(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        Ok(())
    })
    .unwrap();

    // 1) 新版单 API Key：同一豆包供应商同时绑 voice_asr 与 voice_tts
    let ws_base = format!("ws://127.0.0.1:{ws_port}/api/v3/sauc/bigmodel_async");
    let (p_db_v3, scope_v3, rev) = create_provider(
        &host,
        "豆包语音新控制台",
        "doubao_ws",
        &ws_base,
        Some("doubao-v3-api-key"),
        0,
    );
    let rev = bind_slot(
        &host,
        "voice_asr",
        json!({
            "mode": "registry_ref",
            "provider_id": p_db_v3,
            "model_id": "volc.bigasr.sauc.duration",
            "expected_binding_scope": scope_v3,
            "extras": {},
        }),
        rev,
    );

    // 先绑一个未填 voice 的豆包 TTS：必须标为未就绪且构造报明确缺音色错误，绝不回退旧配置
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({
            "mode": "registry_ref",
            "provider_id": p_db_v3,
            "model_id": "seed-tts-2.0",
            "expected_binding_scope": scope_v3,
            "extras": {},
        }),
        rev,
    );
    assert_eq!(builtin.status()["local"]["ready"]["tts"], false);
    assert_eq!(
        builtin.status()["registry_bindings"]["voice_tts"]["valid"],
        false
    );
    let missing_voice_err = match builtin.resolve_cloud_voice_tts() {
        Ok(_) => panic!("豆包 TTS 未填音色必须拒绝构造"),
        Err(err) => err,
    };
    assert_eq!(missing_voice_err.status, 400);
    assert!(
        missing_voice_err.message.contains("音色"),
        "{}",
        missing_voice_err.message
    );

    // 补齐 extras.voice 后就绪
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({
            "mode": "registry_ref",
            "provider_id": p_db_v3,
            "model_id": "seed-tts-2.0",
            "expected_binding_scope": scope_v3,
            "extras": { "voice": "zh_female_vv_uranus_bigtts", "speed": 1.1 },
        }),
        rev,
    );
    assert_eq!(builtin.status()["local"]["ready"]["asr"], true);
    assert_eq!(builtin.status()["local"]["ready"]["tts"], true);

    let (asr_v3, streaming_v3, asr_diag, _, _) = builtin
        .resolve_cloud_voice_asr(&["椴木".into()])
        .unwrap()
        .expect("豆包 voice_asr 应解析出实例");
    assert!(
        streaming_v3.is_some(),
        "豆包 voice_asr 走统一账本时必须同时提供 StreamingAsr"
    );
    assert_eq!(asr_diag, "ASR:volc.bigasr.sauc.duration");

    let (tts_v3, tts_streaming, tts_diag, _, _) = builtin
        .resolve_cloud_voice_tts()
        .unwrap()
        .expect("豆包 voice_tts 应解析出实例");
    assert!(tts_streaming, "豆包 voice_tts 应启用流式播放缓冲");
    assert_eq!(tts_diag, "TTS:seed-tts-2.0");

    // 触发真实回环 WebSocket 握手，核查路径分流与单一鉴权头
    let _ = crate::block_on(asr_v3.transcribe(&[0i16; 320], 16_000));
    let _ = crate::block_on(tts_v3.synthesize("测试"));
    {
        let cap = captured.lock().unwrap();
        assert_eq!(cap.len(), 2, "ASR 与 TTS 应各触发 1 次握手: {cap:?}");
        assert!(
            cap[0].0.starts_with("GET /api/v3/sauc/bigmodel_async "),
            "ASR 路径错误: {}",
            cap[0].0
        );
        assert!(
            cap[1].0.starts_with("GET /api/v3/tts/bidirection "),
            "TTS 应自动解析至双向合成端点: {}",
            cap[1].0
        );
        for (req_line, headers) in cap.iter() {
            let get_all = |name: &str| -> Vec<&str> {
                headers
                    .iter()
                    .filter(|(k, _)| k == name)
                    .map(|(_, v)| v.as_str())
                    .collect()
            };
            assert_eq!(
                get_all("x-api-key"),
                vec!["doubao-v3-api-key"],
                "{req_line} 应仅发 x-api-key: {headers:?}"
            );
            assert!(
                get_all("x-api-app-key").is_empty()
                    && get_all("x-api-access-key").is_empty()
                    && get_all("authorization").is_empty(),
                "新版豆包密钥严禁同时附带旧版头或 Authorization: {headers:?}"
            );
        }
    }
    captured.lock().unwrap().clear();

    // 2) 旧版 APPID:Token 单框密钥：必须切换为 X-Api-App-Key + X-Api-Access-Key，严禁发 X-Api-Key 或 Authorization
    let (p_db_legacy_pair, scope_pair, rev) = create_provider(
        &host,
        "豆包旧版控制台",
        "doubao_ws",
        &ws_base,
        Some("12345678:legacy-access-tok"),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_asr",
        json!({
            "mode": "registry_ref",
            "provider_id": p_db_legacy_pair,
            "model_id": "volc.bigasr.sauc.duration",
            "expected_binding_scope": scope_pair,
            "extras": {},
        }),
        rev,
    );
    let _rev = bind_slot(
        &host,
        "voice_tts",
        json!({
            "mode": "registry_ref",
            "provider_id": p_db_legacy_pair,
            "model_id": "seed-tts-2.0",
            "expected_binding_scope": scope_pair,
            "extras": { "voice": "zh_female_vv_uranus_bigtts" },
        }),
        rev,
    );

    let (asr_pair, _, _, _, _) = builtin.resolve_cloud_voice_asr(&[]).unwrap().unwrap();
    let (tts_pair, _, _, _, _) = builtin.resolve_cloud_voice_tts().unwrap().unwrap();
    let _ = crate::block_on(asr_pair.transcribe(&[0i16; 320], 16_000));
    let _ = crate::block_on(tts_pair.synthesize("测试"));
    {
        let cap = captured.lock().unwrap();
        assert_eq!(cap.len(), 2);
        for (_, headers) in cap.iter() {
            let get_all = |name: &str| -> Vec<&str> {
                headers
                    .iter()
                    .filter(|(k, _)| k == name)
                    .map(|(_, v)| v.as_str())
                    .collect()
            };
            assert_eq!(get_all("x-api-app-key"), vec!["12345678"]);
            assert_eq!(get_all("x-api-access-key"), vec!["legacy-access-tok"]);
            assert!(
                get_all("x-api-key").is_empty() && get_all("authorization").is_empty(),
                "旧版 APPID:Token 严禁同时发 X-Api-Key 或 Authorization: {headers:?}"
            );
        }
    }

    stop_ws.store(true, Ordering::Release);
    h_ws.join().unwrap();
}

/// Slice 4：验证 `EdgeTts` 免密绑定与 `GptSovits`（携带 `extras.prompt_text`）绑定 `voice_tts`、
/// `tts_bench` 音色回显、`prompt_text` 变更触发热同步指纹更新，以及停用供应商后严格 fail-closed（0 外发）。
#[test]
fn slice4_edge_tts_and_gpt_sovits_prompt_text_registry_tts_and_fail_closed() {
    use moss_voice_server::DebugTtsBenchControl as _;

    let (edge_port, edge_cap, stop_edge, h_edge) = spawn_ws_handshake_header_stub();
    let (sovits_port, sovits_hits, sovits_reqs, stop_sovits, h_sovits) =
        spawn_recording_gpt_sovits_stub();
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 开启云端 TTS 模式（关闭本地 TTS）供 tts_bench 检查主合成角色
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_local.tts = false;
        s.builtin_models.tts = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://legacy-never-fallback.example.test/v1/audio/speech".into(),
            model: "legacy-tts".into(),
            voice: "alloy".into(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        Ok(())
    })
    .unwrap();

    // 1) EdgeTts：免密创建并绑定 voice_tts，未填 extras.voice 时自动采用默认中文音色且 model_tag 对齐 edge/<voice>
    let edge_url =
        format!("ws://127.0.0.1:{edge_port}/consumer/speech/synthesize/readaloud/edge/v1");
    let (p_edge, scope_edge, rev) =
        create_provider(&host, "Edge 免费朗读", "edge_tts", &edge_url, None, 0);
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({
            "mode": "registry_ref",
            "provider_id": p_edge,
            "model_id": "edge-tts",
            "expected_binding_scope": scope_edge,
            "extras": {},
        }),
        rev,
    );
    let (edge_tts, edge_streaming, edge_diag, _, edge_tag) = builtin
        .resolve_cloud_voice_tts()
        .unwrap()
        .expect("EdgeTts 应免密解析成功");
    assert!(edge_streaming);
    assert_eq!(edge_tag, "edge/zh-CN-XiaoxiaoNeural");
    assert_eq!(edge_diag, "TTS:edge/zh-CN-XiaoxiaoNeural");
    assert_eq!(
        builtin.registry_slot_model_tag(moss_ai_protocol::registry::ModelSlotKind::VoiceTts),
        Some("edge/zh-CN-XiaoxiaoNeural".into())
    );

    let bench = super::tts_bench::DesktopTtsBenchControl::new(Arc::downgrade(&builtin));
    let bench_overview = bench.list_models().unwrap();
    let bench_primary = bench_overview
        .primary
        .expect("tts_bench 应展示 EdgeTts 主合成");
    assert_eq!(bench_primary.provider, "edge_tts");
    assert_eq!(bench_primary.voice, "zh-CN-XiaoxiaoNeural");

    let _ = crate::block_on(edge_tts.synthesize("你好"));
    {
        let cap = edge_cap.lock().unwrap();
        assert_eq!(cap.len(), 1);
        assert!(cap[0].0.contains("TrustedClientToken="), "{}", cap[0].0);
        assert!(cap[0].0.contains("Sec-MS-GEC="), "{}", cap[0].0);
        assert!(
            cap[0]
                .1
                .iter()
                .all(|(k, _)| k != "authorization" && k != "x-api-key"),
            "EdgeTts 免密接口不得携带任何 API Key 鉴权头: {:?}",
            cap[0].1
        );
    }

    // 2) GptSovits：绑定 voice_tts 并传入 extras.prompt_text，验证真实流式 WAV 合成、单 Bearer 鉴权头与热同步指纹
    let sovits_base = format!("http://127.0.0.1:{sovits_port}");
    let (p_sovits, scope_sovits, rev) = create_provider(
        &host,
        "局域网克隆机",
        "gpt_sovits",
        &sovits_base,
        Some("sovits-secret-1"),
        rev,
    );
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({
            "mode": "registry_ref",
            "provider_id": p_sovits,
            "model_id": "gpt-sovits",
            "expected_binding_scope": scope_sovits,
            "extras": {
                "voice": "voices/moss_ref.wav",
                "prompt_text": "让人类永远保持理智，确实是一种奢求",
                "speed": 1.2,
            },
        }),
        rev,
    );
    let st = builtin.status();
    assert_eq!(
        st["registry_bindings"]["voice_tts"]["prompt_text"],
        "让人类永远保持理智，确实是一种奢求"
    );
    let fp_before = builtin.compute_voice_registry_fingerprint();
    assert!(fp_before.voice_tts.outbound_ok);

    let (sovits_tts, sovits_streaming, sovits_diag, _, _) = builtin
        .resolve_cloud_voice_tts()
        .unwrap()
        .expect("GptSovits 应解析成功");
    assert!(sovits_streaming);
    assert_eq!(sovits_diag, "TTS:gpt-sovits");
    let pcm = crate::block_on(sovits_tts.synthesize("木板已经放好")).unwrap();
    assert_eq!(pcm.sample_rate, 24_000);
    assert_eq!(pcm.samples, vec![120, -120, 240, -240]);
    {
        let reqs = sovits_reqs.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].0.starts_with("POST /tts "), "{}", reqs[0].0);
        assert_eq!(reqs[0].2["ref_audio_path"], "voices/moss_ref.wav");
        assert_eq!(
            reqs[0].2["prompt_text"],
            "让人类永远保持理智，确实是一种奢求"
        );
        assert!((reqs[0].2["speed_factor"].as_f64().unwrap() - 1.2).abs() < 1e-4);
        let auths: Vec<&str> = reqs[0]
            .1
            .iter()
            .filter(|(k, _)| k.starts_with("authorization") || k.starts_with("x-"))
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(
            auths,
            vec!["Bearer sovits-secret-1"],
            "GptSovits 应仅携带单一 Authorization: Bearer 头: {:?}",
            reqs[0].1
        );
    }

    // 仅更新 prompt_text：必须推进 voice_tts 指纹并使新实例携带新原话
    let rev = bind_slot(
        &host,
        "voice_tts",
        json!({
            "mode": "registry_ref",
            "provider_id": p_sovits,
            "model_id": "gpt-sovits",
            "expected_binding_scope": scope_sovits,
            "extras": {
                "voice": "voices/moss_ref.wav",
                "prompt_text": "更新后的第二句参考原话",
                "speed": 1.2,
            },
        }),
        rev,
    );
    let fp_after = builtin.compute_voice_registry_fingerprint();
    assert_ne!(
        fp_before.voice_tts, fp_after.voice_tts,
        "修改 extras.prompt_text 必须触发 voice_tts 热同步指纹变化"
    );
    let (sovits_tts_v2, _, _, _, _) = builtin.resolve_cloud_voice_tts().unwrap().unwrap();
    let _ = crate::block_on(sovits_tts_v2.synthesize("第二次合成")).unwrap();
    assert_eq!(
        sovits_reqs.lock().unwrap()[1].2["prompt_text"],
        "更新后的第二句参考原话"
    );

    // 停用供应商：必须 fail-closed 拒发，绝不静默回退预埋旧配置
    let (disable_st, disable_body) = api_json(
        &host,
        "PUT",
        &format!("/api/ai/providers/{p_sovits}"),
        Some(json!({
            "name": "局域网克隆机",
            "protocol": "gpt_sovits",
            "enabled": false,
            "base_url": sovits_base,
            "key_requirement": "required",
            "key_action": { "action": "keep" },
            "expected_registry_revision": rev,
        })),
    );
    assert_eq!(disable_st, 200, "{disable_body}");
    let hits_before_fail = sovits_hits.load(Ordering::SeqCst);
    let disabled_err = match builtin.resolve_cloud_voice_tts() {
        Ok(_) => panic!("停用 GptSovits 供应商后必须 fail-closed"),
        Err(err) => err,
    };
    assert_eq!(disabled_err.status, 400);
    assert_eq!(disabled_err.code, "provider_disabled");
    assert_eq!(sovits_hits.load(Ordering::SeqCst), hits_before_fail);

    stop_edge.store(true, Ordering::Release);
    stop_sovits.store(true, Ordering::Release);
    h_edge.join().unwrap();
    h_sovits.join().unwrap();
}

/// 6B-1b 负向核心回归：槽位处于 `Unbound`（含 `Uninitialized` 与 `RegistryActive`）且旧 `settings.json`
/// `builtin_models`/`builtin_vision` 与旧 `app_secrets` 仍在场时，运行期绝不回退旧配置、状态全部不就绪、
/// 0 次外发；账本损坏时严格 `fail-closed` 且依然 0 次外发。
#[test]
fn unbound_slots_with_legacy_config_and_secrets_present_are_not_ready_and_zero_outbound() {
    use laser_runtime::provider_registry::evaluate_registry_lifecycle;
    use moss_ai_protocol::registry::{ModelSlotKind, RegistryLifecycleState};
    use moss_voice_server::{DebugTtsBenchControl as _, DebugTtsSynthRequest};

    let (stub_port, stub_hits, _, stop_stub, h_stub) = spawn_recording_openai_stub();
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 在初始化完成之后写入旧 settings.json 与旧密钥，指向实时记录桩，验证运行期彻底不读取旧配置/旧密钥
    let stub_base = format!("http://127.0.0.1:{stub_port}/v1");
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_ws_port = 0;
        s.builtin_http_port = 0;
        s.builtin_mqtt_enabled = false;
        s.builtin_local.asr = false;
        s.builtin_local.tts = false;
        s.builtin_local.jev_filter_enabled = true;
        s.builtin_models.llm = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: stub_base.clone(),
            model: "legacy-llm".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        s.builtin_models.asr = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: format!("{stub_base}/audio/transcriptions"),
            model: "legacy-whisper".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        s.builtin_models.tts = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: format!("{stub_base}/audio/speech"),
            model: "legacy-tts".into(),
            voice: "alloy".into(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        s.builtin_vision.source = Some(moss_voice::settings::VisionSource::Dedicated);
        s.builtin_vision.url = stub_base.clone();
        s.builtin_vision.model = "legacy-vl".into();
        Ok(())
    })
    .unwrap();
    {
        let db = host.db.lock().unwrap();
        db.set_secret("voice.llm.main", "sk-legacy-llm", 1.0)
            .unwrap();
        db.set_secret("voice.asr.main", "sk-legacy-asr", 1.0)
            .unwrap();
        db.set_secret("voice.tts.main", "sk-legacy-tts", 1.0)
            .unwrap();
        db.set_secret("voice.vision.main", "sk-legacy-vis", 1.0)
            .unwrap();
        db.set_secret("jev_api_key", "sk-legacy-jev", 1.0).unwrap();
    }

    let assert_all_unbound_zero_outbound = |label: &str| {
        let st = builtin.status();
        assert!(st.get("models").is_none(), "{label}: status 不得含 models");
        assert!(
            builtin.diagnostics_bundle().get("models").is_none(),
            "{label}: diagnostics_bundle 不得含 models"
        );
        assert_eq!(st["mode"], "echo", "{label}: 未绑定槽位应处于回声模式");
        assert_eq!(st["local"]["ready"]["llm"], false, "{label}");
        assert_eq!(st["local"]["ready"]["asr"], false, "{label}");
        assert_eq!(st["local"]["ready"]["tts"], false, "{label}");
        assert_eq!(st["local"]["jev_key_configured"], false, "{label}");
        assert_eq!(st["jev"]["binding_mode"], "unbound", "{label}");
        for slot in [
            "voice_llm",
            "voice_asr",
            "voice_tts",
            "voice_vision",
            "voice_jev",
        ] {
            assert_eq!(
                st["registry_bindings"][slot]["binding_mode"], "unbound",
                "{label}: {slot} 应为 unbound"
            );
        }

        assert!(builtin.resolve_voice_llm(None).unwrap().is_none());
        assert!(builtin.resolve_cloud_voice_asr(&[]).unwrap().is_none());
        assert!(builtin.resolve_cloud_voice_tts().unwrap().is_none());
        assert!(builtin.resolve_cloud_voice_jev().unwrap().is_none());
        let (vis_ep, dialog_ep) =
            BuiltinVoice::resolve_vision_slot_endpoints(&host, &builtin.settings());
        assert!(matches!(vis_ep, VisionSlotEndpoint::Unbound));
        assert!(matches!(dialog_ep, VisionSlotEndpoint::Unbound));

        let vst = builtin.vision_status();
        assert_eq!(vst["binding_mode"], "unbound", "{label}");
        assert_eq!(vst["dialog_llm"]["configured"], false, "{label}");
        assert!(!builtin.vision_factory().ready(), "{label}");
        assert_eq!(builtin.vision_test(None).unwrap_err().status, 409);

        let bench = super::tts_bench::DesktopTtsBenchControl::new(Arc::downgrade(&builtin));
        let overview = bench.list_models().unwrap();
        assert!(
            overview.models.iter().all(|m| m.id != "cloud"),
            "{label}: 未绑定 voice_tts 时 tts_bench 不得把旧配置列成云端模型"
        );
        let auth = builtin.enable_debug_gate_for_test();
        assert_eq!(
            bench
                .synthesize(DebugTtsSynthRequest {
                    model_id: "cloud".into(),
                    text: "旧配置绝不得出站".into(),
                    speaker: None,
                    speed: None,
                    accept_cost: true,
                    auth,
                    cancel_tx: None,
                    cancel_rx: None,
                })
                .unwrap_err()
                .http_status,
            404
        );

        let chain_out = builtin.chain_test(&json!({})).unwrap();
        assert_eq!(
            chain_out["ok"], false,
            "{label}: 未绑定时 chain_test 须失败"
        );
        assert_eq!(
            stub_hits.load(Ordering::SeqCst),
            0,
            "{label}: 负向硬断言失败——槽位 Unbound 时旧配置/旧密钥仍在场绝不得向外部桩发出任何请求"
        );
    };

    // 阶段 1：全新库 Uninitialized（全部槽位隐式 Unbound）+ 旧配置/旧密钥仍在场
    assert_eq!(
        evaluate_registry_lifecycle(&host.db.lock().unwrap())
            .unwrap()
            .lifecycle,
        RegistryLifecycleState::Uninitialized
    );
    assert_all_unbound_zero_outbound("Uninitialized");

    // 真实启动服务：必须落入 echo 模式且 0 次外发
    builtin.start().expect("未绑定槽位应以回声模式启动");
    assert_eq!(builtin.status()["mode"], "echo");
    builtin.stop();
    assert_eq!(stub_hits.load(Ordering::SeqCst), 0);

    // 阶段 2：推进至 RegistryActive 且 5 个语音槽位显式 Unbound + 旧配置/旧密钥仍在场
    let (_, _, _) = create_provider(
        &host,
        "Unused-Provider",
        "openai_compat",
        "https://unused.example.test/v1",
        Some("sk-unused"),
        0,
    );
    for slot in [
        ModelSlotKind::VoiceLlm,
        ModelSlotKind::VoiceAsr,
        ModelSlotKind::VoiceTts,
        ModelSlotKind::VoiceVision,
        ModelSlotKind::VoiceJev,
    ] {
        test_unbind_registry_slot(&host, slot);
    }
    assert_eq!(
        evaluate_registry_lifecycle(&host.db.lock().unwrap())
            .unwrap()
            .lifecycle,
        RegistryLifecycleState::RegistryActive
    );
    assert_all_unbound_zero_outbound("RegistryActive+Unbound");

    // 阶段 3：账本损坏时全部解析器严格 fail-closed，status 报 corrupted，且依然 0 次外发
    host.db
        .lock()
        .unwrap()
        .test_connection()
        .execute(
            "UPDATE ai_registry_meta SET schema_version = 99 WHERE id = 1",
            [],
        )
        .unwrap();
    let corrupt_llm_err = builtin
        .resolve_voice_llm(None)
        .err()
        .expect("账本损坏时 resolve_voice_llm 须返回错误");
    assert_eq!(corrupt_llm_err.status, 500);
    assert_eq!(corrupt_llm_err.code, "registry_corrupted_or_inconsistent");
    assert_eq!(
        builtin.resolve_cloud_voice_asr(&[]).err().unwrap().status,
        500
    );
    assert_eq!(builtin.resolve_cloud_voice_tts().err().unwrap().status, 500);
    assert_eq!(builtin.resolve_cloud_voice_jev().err().unwrap().status, 500);
    let (vis_corrupt, dialog_corrupt) =
        BuiltinVoice::resolve_vision_slot_endpoints(&host, &builtin.settings());
    assert!(matches!(
        vis_corrupt,
        VisionSlotEndpoint::RegistryInvalid { .. }
    ));
    assert!(matches!(
        dialog_corrupt,
        VisionSlotEndpoint::RegistryInvalid { .. }
    ));
    let corrupt_st = builtin.status();
    assert_eq!(
        corrupt_st["registry_bindings"]["voice_llm"]["binding_mode"],
        "corrupted"
    );
    assert_eq!(
        stub_hits.load(Ordering::SeqCst),
        0,
        "账本损坏时同样必须严格 0 外发"
    );

    stop_stub.store(true, Ordering::Release);
    let _ = h_stub.join();
}

/// Deepgram / ElevenLabs / AssemblyAI：账本绑定后走各自官方路径，每次请求只带自己那一种鉴权头；
/// Deepgram 识别与朗读共用同一条账本，绑朗读不用重填密钥。
#[test]
fn native_voice_vendors_use_own_paths_and_single_auth_header() {
    let (port, captured, stop, handle) = spawn_ws_handshake_header_stub();
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let bind = |slot: &str, id: &str, scope: &Value, model: &str, extras: Value, rev: u64| {
        bind_slot(
            &host,
            slot,
            json!({
                "mode": "registry_ref",
                "provider_id": id,
                "model_id": model,
                "expected_binding_scope": scope,
                "extras": extras,
            }),
            rev,
        )
    };
    let recognize = || {
        let (asr, streaming, ..) = builtin.resolve_cloud_voice_asr(&[]).unwrap().unwrap();
        assert!(streaming.is_some(), "必须支持边说边识别");
        let _ = crate::block_on(asr.transcribe(&[0i16; 320], 16_000));
    };
    let speak = || {
        let (tts, ..) = builtin.resolve_cloud_voice_tts().unwrap().unwrap();
        let _ = crate::block_on(tts.synthesize("Hello"));
    };

    let (deepgram, scope, rev) = create_provider(
        &host,
        "Deepgram",
        "deepgram",
        &format!("ws://127.0.0.1:{port}/v1/listen"),
        Some("dg-key"),
        0,
    );
    let rev = bind("voice_asr", &deepgram, &scope, "nova-2", json!({}), rev);
    let rev = bind(
        "voice_tts",
        &deepgram,
        &scope,
        "aura-2-thalia-en",
        json!({}),
        rev,
    );
    recognize();
    speak();

    let (elevenlabs, scope, rev) = create_provider(
        &host,
        "ElevenLabs",
        "elevenlabs",
        &format!("http://127.0.0.1:{port}"),
        Some("el-key"),
        rev,
    );
    let model = "eleven_multilingual_v2";
    let rev = bind("voice_tts", &elevenlabs, &scope, model, json!({}), rev);
    speak();
    let rev = bind(
        "voice_tts",
        &elevenlabs,
        &scope,
        model,
        json!({"voice": "MyVoice1"}),
        rev,
    );
    speak();
    let listed = builtin
        .tts_voices_list(&json!({"provider_id": elevenlabs}))
        .unwrap();
    assert_eq!(listed["ok"], false, "假服务只记录请求，不返回音色");
    assert!(!listed.to_string().contains("el-key"));
    let rev = bind(
        "voice_tts",
        &elevenlabs,
        &scope,
        model,
        json!({"voice": "../user"}),
        rev,
    );
    assert!(
        builtin.resolve_cloud_voice_tts().is_err(),
        "会拼进路径的音色必须先校验"
    );

    let (assemblyai, scope, rev) = create_provider(
        &host,
        "AssemblyAI",
        "assemblyai",
        &format!("ws://127.0.0.1:{port}/v3/ws"),
        Some("aai-key"),
        rev,
    );
    bind(
        "voice_asr",
        &assemblyai,
        &scope,
        "assemblyai-stt-3-7-realtime-agent",
        json!({}),
        rev,
    );
    recognize();

    stop.store(true, Ordering::SeqCst);
    handle.join().unwrap();
    let default_voice = moss_ai_protocol::catalog::elevenlabs_default_voice_id(
        std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_secs(),
    );
    let expected = [
        (
            "GET /v1/listen?".to_owned(),
            "authorization",
            "Token dg-key",
        ),
        (
            "POST /v1/speak?".to_owned(),
            "authorization",
            "Token dg-key",
        ),
        (
            format!("POST /v1/text-to-speech/{default_voice}?"),
            "xi-api-key",
            "el-key",
        ),
        (
            "POST /v1/text-to-speech/MyVoice1?".to_owned(),
            "xi-api-key",
            "el-key",
        ),
        ("GET /v1/voices ".to_owned(), "xi-api-key", "el-key"),
        ("GET /v3/ws?".to_owned(), "authorization", "aai-key"),
    ];
    let captured = captured.lock().unwrap();
    assert_eq!(captured.len(), expected.len(), "{captured:?}");
    for ((line, headers), (path, header, value)) in captured.iter().zip(expected) {
        assert!(line.starts_with(&path), "{line} 应为 {path}");
        let auth: Vec<(&str, &str)> = headers
            .iter()
            .filter(|(name, _)| {
                ["authorization", "xi-api-key", "x-api-key"].contains(&name.as_str())
            })
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        assert_eq!(auth, [(header, value)], "{line}");
    }
}
