use super::*;
use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};
use moss_local_camera::{CameraDeviceKind, CapturedFrame, LocalCameraDevice};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;

fn blocking_client() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
}

fn read_debug_token(runtime_dir: &std::path::Path) -> String {
    std::fs::read_to_string(runtime_dir.join(DEBUG_TOKEN_REL))
        .unwrap()
        .trim()
        .to_owned()
}

fn enable_debug_and_get_base(builtin: &BuiltinVoice, rt: &std::path::Path) -> (String, String) {
    let enabled = builtin
        .local_save(&json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = enabled["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(rt);
    (format!("http://127.0.0.1:{port}"), token)
}

fn make_textured_jpeg() -> Vec<u8> {
    let mut img = image::RgbImage::new(160, 120);
    for y in 0..120 {
        for x in 0..160 {
            let color = if ((x / 10) + (y / 10)) % 2 == 0 {
                [210, 190, 160]
            } else {
                [45, 70, 110]
            };
            img.put_pixel(x, y, image::Rgb(color));
        }
    }
    let mut out = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut out);
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut cursor, image::ImageFormat::Jpeg)
        .unwrap();
    out
}

fn install_fake_usb(
    builtin: &BuiltinVoice,
    capture_fn: impl Fn() -> Result<CapturedFrame, moss_local_camera::CameraError>
    + Send
    + Sync
    + 'static,
) {
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.voice_cameras.usb_enabled = true;
        s.builtin_vision.voice_cameras.usb_device_id = "usb-ext-1".into();
        Ok(())
    })
    .unwrap();
    builtin
        .camera_runtime
        .refresh_policy_cache(&builtin.settings_file(), &builtin.settings().builtin_vision);
    *builtin.camera_test_overrides.lock().unwrap() = Some(TestCameraOverrides {
        permission_status: Arc::new(|| CameraPermission::Authorized),
        request_permission: Arc::new(|| panic!("绝不能弹窗")),
        list_devices: Arc::new(|| {
            Ok(vec![LocalCameraDevice {
                id: "usb-ext-1".into(),
                name: "USB Cam".into(),
                kind: CameraDeviceKind::ExternalUsb,
                transport_detail: Some("usb".into()),
            }])
        }),
        capture_jpeg: Arc::new(move |_, _, _, _| capture_fn()),
        lan_status: None,
        lan_snapshot: None,
    });
}

fn spawn_fake_vision(delay: Duration) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = hits.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 16384];
            let _ = stream.read(&mut buf);
            hits_bg.fetch_add(1, Ordering::SeqCst);
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
            let body = json!({
                "choices": [{"message": {"content": "木板与格纹"}, "finish_reason": "stop"}]
            })
            .to_string();
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body.as_bytes());
        }
    });
    (format!("http://{addr}/v1"), hits)
}

#[test]
fn camera_view_switch_persists_across_restart_and_upgrade_defaults_to_off() {
    let temp = tempfile::tempdir().unwrap();
    let rt = temp.path();

    // 1. 升级场景：旧 settings.json 仅有 debug_text_inject_enabled，缺 debug_camera_view_enabled -> 默认关闭
    let settings_file = laser_runtime::settings_store::settings_path(rt);
    std::fs::write(
        &settings_file,
        serde_json::to_string_pretty(&json!({
            "voice": {
                "builtin_local": { "debug_text_inject_enabled": false }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let host1 = Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(rt)).unwrap());
    let builtin1 = init(Some(host1)).0.unwrap();
    assert!(!builtin1.settings().builtin_local.debug_camera_view_enabled);
    assert!(!builtin1.is_debug_camera_view_enabled());

    // 同时打开调试开关和看照片开关，退出程序（非手动关闭）
    let (_base1, token1) = enable_debug_and_get_base(&builtin1, rt);
    builtin1
        .local_save(&json!({"debug_camera_view_enabled": true}))
        .unwrap();
    assert!(builtin1.is_debug_camera_view_enabled());
    assert!(builtin1.settings().builtin_local.debug_camera_view_enabled);
    builtin1.shutdown();
    // 退出后内存立即关闭，但磁盘仍保留两者为 true 供下次启动恢复
    assert!(!builtin1.is_debug_camera_view_enabled());
    let persisted = moss_voice::settings::load(&settings_file);
    assert!(persisted.builtin_local.debug_text_inject_enabled);
    assert!(persisted.builtin_local.debug_camera_view_enabled);

    // 2. 重启恢复：两个开关均保持开启且沿用原令牌，可直接连续拍图
    let host2 = Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(rt)).unwrap());
    let builtin2 = init(Some(host2)).0.unwrap();
    assert!(builtin2.is_debug_camera_view_enabled());
    let st2 = builtin2.status();
    assert_eq!(st2["debug_inject"]["enabled"], true);
    assert_eq!(st2["debug_inject"]["camera_view_enabled"], true);
    let port2 = st2["debug_inject"]["port"].as_u64().unwrap() as u16;
    assert_eq!(read_debug_token(rt), token1);

    install_fake_usb(&builtin2, || {
        Ok(CapturedFrame {
            jpeg_bytes: make_textured_jpeg(),
            width: 160,
            height: 120,
        })
    });
    let client = blocking_client();
    let manifest: Value = client
        .get(format!("http://127.0.0.1:{port2}/debug/v1/manifest"))
        .header("Authorization", format!("Bearer {token1}"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(manifest["senses"]["camera"]["camera_view_enabled"], true);
    assert!(manifest["senses"]["camera"].get("view_grant").is_none());

    for _ in 0..2 {
        let resp = client
            .post(format!("http://127.0.0.1:{port2}/debug/v1/camera/capture"))
            .header("Authorization", format!("Bearer {token1}"))
            .json(&json!({"include_image": true}))
            .send()
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body: Value = resp.json().unwrap();
        assert_eq!(body["camera_view_allowed"], true);
    }

    // 3. 手动关闭看照片开关后重启，保持关闭
    builtin2
        .local_save(&json!({"debug_camera_view_enabled": false}))
        .unwrap();
    builtin2.shutdown();
    let host3 = Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(rt)).unwrap());
    let builtin3 = init(Some(host3)).0.unwrap();
    assert!(builtin3.status()["debug_inject"]["enabled"] == true);
    assert!(!builtin3.is_debug_camera_view_enabled());
    assert!(!builtin3.settings().builtin_local.debug_camera_view_enabled);
    builtin3.shutdown();

    // 4. 异常/手改配置（debug=false 但 camera_view=true）启动时 fail-closed 自动归零
    moss_voice::settings::update_voice(&settings_file, |s| {
        s.builtin_local.debug_text_inject_enabled = false;
        s.builtin_local.debug_camera_view_enabled = true;
        Ok(())
    })
    .unwrap();
    let host4 = Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(rt)).unwrap());
    let builtin4 = init(Some(host4)).0.unwrap();
    assert!(!builtin4.is_debug_camera_view_enabled());
    assert!(!builtin4.settings().builtin_local.debug_camera_view_enabled);
    builtin4.shutdown();
}

#[test]
fn camera_view_switch_manual_off_mid_capture_and_mid_vision_discards_result_immediately() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let (vision_url, vision_hits) = spawn_fake_vision(Duration::ZERO);
    super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceVision,
        ProviderProtocolFamily::LocalGateway,
        &vision_url,
        Some("sk-mid-test"),
        "vl-mid",
        SlotExtras::default(),
    );
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.source = Some(moss_voice::settings::VisionSource::Dedicated);
        Ok(())
    })
    .unwrap();

    // 场景 A：抓拍途中手动关闭看照片开关（保持调试总开关开启）-> 立即作废，0 识图外发、不返回照片
    let mode = Arc::new(AtomicUsize::new(1));
    let mode_bg = mode.clone();
    let builtin_bg = builtin.clone();
    install_fake_usb(&builtin, move || {
        match mode_bg.load(Ordering::Acquire) {
            1 => {
                builtin_bg
                    .local_save(&json!({"debug_camera_view_enabled": false}))
                    .unwrap();
            }
            2 => {
                // 场景 B：抓拍途中关了又开（ABA）-> 代次变化必须作废，0 识图外发
                builtin_bg
                    .local_save(&json!({"debug_camera_view_enabled": false}))
                    .unwrap();
                builtin_bg
                    .local_save(&json!({"debug_camera_view_enabled": true}))
                    .unwrap();
            }
            _ => {}
        }
        Ok(CapturedFrame {
            jpeg_bytes: make_textured_jpeg(),
            width: 160,
            height: 120,
        })
    });

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();
    builtin
        .local_save(&json!({"debug_camera_view_enabled": true}))
        .unwrap();

    let res_a = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"include_image": true, "describe": true, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(res_a.status(), 409);
    let body_a: Value = res_a.json().unwrap();
    assert_eq!(body_a["error"], "camera_view_revoked");
    assert!(body_a.get("image").is_none());
    assert_eq!(
        vision_hits.load(Ordering::SeqCst),
        0,
        "抓拍途中关开关绝不送识图"
    );

    // 场景 B：抓拍途中 ABA 关了又开 -> 409 config_changed 且 0 外发
    mode.store(2, Ordering::Release);
    builtin
        .local_save(&json!({"debug_camera_view_enabled": true}))
        .unwrap();
    let res_b = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"include_image": true, "describe": true, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(res_b.status(), 409);
    let body_b: Value = res_b.json().unwrap();
    assert_eq!(body_b["error"], "config_changed");
    assert!(body_b.get("image").is_none());
    assert_eq!(
        vision_hits.load(Ordering::SeqCst),
        0,
        "抓拍途中 ABA 开关切换绝不送识图"
    );

    // 场景 C：识图请求已发往慢上游，返回前手动关闭看照片开关 -> 立即中止并作废结果，释放单飞锁
    let (slow_url, slow_hits) = spawn_fake_vision(Duration::from_secs(5));
    super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceVision,
        ProviderProtocolFamily::LocalGateway,
        &slow_url,
        Some("sk-slow-test"),
        "vl-slow",
        SlotExtras::default(),
    );
    mode.store(3, Ordering::Release);
    let base_bg = base.clone();
    let token_bg = token.clone();
    let handle = std::thread::spawn(move || {
        blocking_client()
            .post(format!("{base_bg}/debug/v1/camera/capture"))
            .header("Authorization", format!("Bearer {token_bg}"))
            .json(&json!({"include_image": true, "describe": true, "accept_cost": true}))
            .send()
            .unwrap()
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while slow_hits.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(slow_hits.load(Ordering::SeqCst), 1);
    let cancel_started = Instant::now();
    builtin
        .local_save(&json!({"debug_camera_view_enabled": false}))
        .unwrap();
    let resp_c = handle.join().unwrap();
    assert!(
        cancel_started.elapsed() < Duration::from_secs(2),
        "手动关闭看照片开关后在途识图必须立即中止，不得拖满 5 秒"
    );
    assert_eq!(resp_c.status(), 409);
    let body_c: Value = resp_c.json().unwrap();
    assert_eq!(body_c["error"], "camera_view_revoked");
    assert!(body_c.get("image").is_none());
    assert!(!builtin.is_ai_test_busy(), "中止后单飞锁必须释放");
    // 调试总开关仍保持开启
    assert!(builtin.status()["debug_inject"]["enabled"] == true);

    builtin.shutdown();
}

#[test]
fn non_main_window_and_http_routes_cannot_enable_debug_camera_view() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();

    // 1. 调试 HTTP 入口不能改开关（任何尝试路径均 404）
    for path in [
        "/debug/v1/camera/grant",
        "/debug/v1/camera/settings",
        "/debug/v1/settings",
        "/debug/v1/local/save",
    ] {
        let r = client
            .post(format!("{base}{path}"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({"debug_camera_view_enabled": true}))
            .send()
            .unwrap();
        assert_eq!(r.status(), 404, "{path} 不得存在");
    }

    // 2. 激光 HTTP `/api/settings`（局域网 / MCP / 语音 / 非桌面回环）均不得写入或打开 debug_camera_view_enabled
    let api_payload = json!({
        "debug_camera_view_enabled": true,
        "debug_text_inject_enabled": true
    });
    for caller in [
        laser_contracts::CallerContext::Lan {
            pairing_id: "p1".into(),
        },
        laser_contracts::CallerContext::McpBridge,
        laser_contracts::CallerContext::Voice {
            device_id: "d1".into(),
            session_id: "s1".into(),
        },
        laser_contracts::CallerContext::Loopback,
    ] {
        let (status, _) =
            host.api_service
                .dispatch_json("POST", "/api/settings", &api_payload, caller.clone());
        // 即使回环开放或桌面调用也绝不改动 voice.builtin_local.debug_camera_view_enabled
        if !matches!(caller, laser_contracts::CallerContext::Loopback) {
            assert_eq!(
                status, 403,
                "非主窗口来源 {caller:?} 改 /api/settings 必须被拒"
            );
        }
    }
    assert!(!builtin.is_debug_camera_view_enabled());
    assert!(!builtin.settings().builtin_local.debug_camera_view_enabled);

    // 3. `local_save` 拒绝同时关闭调试开关又打开看照片开关，也拒绝非法类型
    assert_eq!(
        builtin
            .local_save(&json!({
                "debug_text_inject_enabled": false,
                "debug_camera_view_enabled": true
            }))
            .unwrap_err()
            .code,
        "debug_inject_disabled"
    );
    assert_eq!(
        builtin
            .local_save(&json!({"debug_camera_view_enabled": "yes"}))
            .unwrap_err()
            .code,
        "voice_settings_invalid"
    );
    assert!(!builtin.is_debug_camera_view_enabled());

    builtin.shutdown();
}
