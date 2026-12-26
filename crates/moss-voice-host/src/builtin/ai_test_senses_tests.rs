use super::*;
use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};
use moss_local_camera::{CameraDeviceKind, CameraError, CapturedFrame, LocalCameraDevice};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;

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

fn enable_debug_and_get_base(builtin: &BuiltinVoice, rt: &std::path::Path) -> (String, String) {
    let enabled = builtin
        .local_save(&json!({"debug_text_inject_enabled": true}))
        .unwrap();
    let port = enabled["debug_inject"]["port"].as_u64().unwrap() as u16;
    let token = read_debug_token(rt);
    (format!("http://127.0.0.1:{port}"), token)
}

fn encode_rgb_jpeg(width: u32, height: u32, pixel_fn: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
    let mut img = image::RgbImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            img.put_pixel(x, y, image::Rgb(pixel_fn(x, y)));
        }
    }
    let mut out = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut out);
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut cursor, image::ImageFormat::Jpeg)
        .unwrap();
    out
}

fn make_textured_jpeg() -> Vec<u8> {
    encode_rgb_jpeg(160, 120, |x, y| {
        if ((x / 10) + (y / 10)) % 2 == 0 {
            [210, 190, 160]
        } else {
            [45, 70, 110]
        }
    })
}

fn make_black_jpeg() -> Vec<u8> {
    encode_rgb_jpeg(160, 120, |_, _| [2, 2, 2])
}

fn make_uniform_gray_jpeg() -> Vec<u8> {
    encode_rgb_jpeg(160, 120, |_, _| [128, 128, 128])
}

fn spawn_fake_openai_server(
    status_line: &'static str,
    content_type: &'static str,
    response_body: String,
    delay: Duration,
) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 16384];
            let _ = stream.read(&mut buf);
            hits_bg.fetch_add(1, Ordering::SeqCst);
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
            let header = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response_body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(response_body.as_bytes());
        }
    });
    (format!("http://{addr}/v1"), hits)
}

fn fake_install_model(builtin: &BuiltinVoice, id: &str) {
    let spec = moss_voice::local_models::spec(id).unwrap();
    let target = moss_voice::local_models::install_path(builtin.models.root_for(id), spec);
    if matches!(spec.archive, moss_voice::local_models::Archive::File) {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::File::create(&target)
            .unwrap()
            .set_len(spec.size)
            .unwrap();
    } else {
        std::fs::create_dir_all(&target).unwrap();
        let main_path = target.join(spec.path);
        if let Some(parent) = main_path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::File::create(&main_path)
            .unwrap()
            .set_len(spec.size)
            .unwrap();
        for extra in spec.extras {
            let extra_path = target.join(extra.path);
            if let Some(parent) = extra_path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::File::create(&extra_path)
                .unwrap()
                .set_len(extra.size)
                .unwrap();
        }
    }
    assert!(builtin.models.path_if_installed(id).is_some());
}

fn unit_vec_192(seed: usize) -> Vec<f32> {
    let mut v = vec![0.0_f32; 192];
    v[seed % 192] = 1.0;
    v[(seed + 7) % 192] = 0.25;
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.into_iter().map(|x| x / norm).collect()
}

fn perturbed_vec_192(base: &[f32], noise_idx: usize, eps: f32) -> Vec<f32> {
    let mut v = base.to_vec();
    v[noise_idx % 192] += eps;
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.into_iter().map(|x| x / norm).collect()
}

// ---------- A. 摄像头门禁与质量测试 ----------

#[test]
fn camera_capture_never_prompts_permission_and_blocks_builtin_camera() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    // 配置一台选定的外置 USB 摄像头
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.voice_cameras.usb_enabled = true;
        s.builtin_vision.voice_cameras.usb_device_id = "usb-ext-1".into();
        s.builtin_vision.voice_cameras.usb_device_name = "Logitech C920".into();
        Ok(())
    })
    .unwrap();

    let request_perm_calls = Arc::new(AtomicUsize::new(0));
    let capture_calls = Arc::new(AtomicUsize::new(0));
    let perm_state = Arc::new(Mutex::new(CameraPermission::NotDetermined));

    let req_perm_bg = request_perm_calls.clone();
    let cap_bg = capture_calls.clone();
    let perm_bg = perm_state.clone();
    let perm_bg2 = perm_state.clone();

    *builtin.camera_test_overrides.lock().unwrap() = Some(TestCameraOverrides {
        permission_status: Arc::new(move || *perm_bg.lock().unwrap()),
        request_permission: Arc::new(move || {
            req_perm_bg.fetch_add(1, Ordering::SeqCst);
            *perm_bg2.lock().unwrap() = CameraPermission::Authorized;
            CameraPermission::Authorized
        }),
        list_devices: Arc::new(|| {
            Ok(vec![
                LocalCameraDevice {
                    id: "builtin-facetime".into(),
                    name: "FaceTime HD Camera".into(),
                    kind: CameraDeviceKind::BuiltinOrVirtual,
                    transport_detail: Some("bltn".into()),
                },
                LocalCameraDevice {
                    id: "usb-ext-1".into(),
                    name: "Logitech C920".into(),
                    kind: CameraDeviceKind::ExternalUsb,
                    transport_detail: Some("usb".into()),
                },
            ])
        }),
        capture_jpeg: Arc::new(move |_, _, _, _| {
            cap_bg.fetch_add(1, Ordering::SeqCst);
            Ok(CapturedFrame {
                jpeg_bytes: make_textured_jpeg(),
                width: 160,
                height: 120,
            })
        }),
        lan_status: None,
        lan_snapshot: None,
    });

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();

    // 1. 未授权（NotDetermined）：AI 调试入口返回 403 且绝不调用 request_permission、绝不拍照
    let res = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"source": "usb"}))
        .send()
        .unwrap();
    assert_eq!(res.status(), 403);
    let body: Value = res.json().unwrap();
    assert_eq!(body["error"], "camera_permission_not_determined");
    assert_eq!(
        request_perm_calls.load(Ordering::SeqCst),
        0,
        "AI 入口绝不能触发系统权限弹窗 request_permission"
    );
    assert_eq!(capture_calls.load(Ordering::SeqCst), 0);

    // 2. 反向对照：桌面主窗口「测试拍一张」会正常触发一次 request_permission 并拍照成功
    let desktop_res = builtin
        .voice_camera_test(&json!({"source": "usb"}))
        .unwrap();
    assert_eq!(desktop_res["ok"], true);
    assert_eq!(
        request_perm_calls.load(Ordering::SeqCst),
        1,
        "桌面主窗口按钮路径应保留原弹窗行为"
    );
    assert_eq!(capture_calls.load(Ordering::SeqCst), 1);

    // 3. 把配置指向电脑内置摄像头：无论 source=usb 还是 auto 均 403 camera_builtin_forbidden 且 0 拍照
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.voice_cameras.usb_device_id = "builtin-facetime".into();
        Ok(())
    })
    .unwrap();
    for src in ["usb", "auto"] {
        let r = client
            .post(format!("{base}/debug/v1/camera/capture"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({"source": src}))
            .send()
            .unwrap();
        assert_eq!(r.status(), 403, "source={src} 必须拒绝内置摄像头");
        let b: Value = r.json().unwrap();
        assert_eq!(b["error"], "camera_builtin_forbidden");
    }
    assert_eq!(
        capture_calls.load(Ordering::SeqCst),
        1,
        "拒绝内置摄像头时绝不能调用 capture_jpeg"
    );

    builtin.shutdown();
}

#[test]
fn camera_capture_detects_dark_and_uniform_frames_and_returns_metrics_without_image_by_default() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.voice_cameras.usb_enabled = true;
        s.builtin_vision.voice_cameras.usb_device_id = "usb-ext-1".into();
        Ok(())
    })
    .unwrap();

    let next_frame = Arc::new(Mutex::new(make_black_jpeg()));
    let next_bg = next_frame.clone();
    *builtin.camera_test_overrides.lock().unwrap() = Some(TestCameraOverrides {
        permission_status: Arc::new(|| CameraPermission::Authorized),
        request_permission: Arc::new(|| panic!("AI 入口绝不能调 request_permission")),
        list_devices: Arc::new(|| {
            Ok(vec![LocalCameraDevice {
                id: "usb-ext-1".into(),
                name: "USB Studio Cam".into(),
                kind: CameraDeviceKind::ExternalUsb,
                transport_detail: Some("usb".into()),
            }])
        }),
        capture_jpeg: Arc::new(move |_, _, _, _| {
            Ok(CapturedFrame {
                jpeg_bytes: next_bg.lock().unwrap().clone(),
                width: 160,
                height: 120,
            })
        }),
        lan_status: None,
        lan_snapshot: None,
    });

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();

    // 1. 近乎全黑 -> 200 ok=false, quality.status=too_dark, 无图片回传
    let black_res = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(black_res.status(), 200);
    let black_json: Value = black_res.json().unwrap();
    assert_eq!(black_json["ok"], false);
    assert_eq!(black_json["quality"]["ok"], false);
    assert_eq!(black_json["quality"]["status"], "too_dark");
    assert!(
        black_json["quality"]["reason"]
            .as_str()
            .unwrap()
            .contains("全黑")
    );
    assert!(black_json["image"].is_null(), "默认绝不回传图片");

    // 2. 纯灰纯色 -> 200 ok=false, quality.status=uniform_or_blank
    *next_frame.lock().unwrap() = make_uniform_gray_jpeg();
    let flat_res: Value = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(flat_res["ok"], false);
    assert_eq!(flat_res["quality"]["ok"], false);
    assert_eq!(flat_res["quality"]["status"], "uniform_or_blank");
    assert!(flat_res["image"].is_null());

    // 3. 正常有纹理画面 -> 200 ok=true，包含真实像素亮度与清晰度，默认无图片、不落盘
    *next_frame.lock().unwrap() = make_textured_jpeg();
    let ok_res: Value = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(ok_res["ok"], true);
    assert_eq!(ok_res["source"], "usb");
    assert_eq!(ok_res["width"], 160);
    assert_eq!(ok_res["height"], 120);
    assert!(ok_res["bytes"].as_u64().unwrap() > 100);
    assert!(ok_res["quality"]["ok"].as_bool().unwrap());
    assert!(ok_res["quality"]["mean_luma"].as_f64().unwrap() > 50.0);
    assert!(
        ok_res["quality"]["sharpness_laplacian_var"]
            .as_f64()
            .unwrap()
            > 50.0
    );
    assert!(ok_res["image"].is_null(), "默认绝不回传图片");
    assert_eq!(ok_res["consent_consumed"], false);

    // 确认运行目录未落盘任何摄像头照片文件
    for entry in walk_files(temp.path()) {
        let ext = entry.extension().and_then(|e| e.to_str()).unwrap_or("");
        assert_ne!(ext.to_ascii_lowercase(), "jpg", "不得落盘照片：{entry:?}");
        assert_ne!(ext.to_ascii_lowercase(), "jpeg", "不得落盘照片：{entry:?}");
    }

    builtin.shutdown();
}

#[test]
fn camera_view_grant_is_required_single_use_expires_revokes_on_disable_and_non_refundable_on_failure()
 {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.voice_cameras.usb_enabled = true;
        s.builtin_vision.voice_cameras.usb_device_id = "usb-ext-1".into();
        Ok(())
    })
    .unwrap();

    let capture_calls = Arc::new(AtomicUsize::new(0));
    let fail_capture = Arc::new(AtomicBool::new(false));
    let cap_bg = capture_calls.clone();
    let fail_bg = fail_capture.clone();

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
        capture_jpeg: Arc::new(move |_, _, _, _| {
            cap_bg.fetch_add(1, Ordering::SeqCst);
            if fail_bg.load(Ordering::Acquire) {
                return Err(CameraError::CaptureFailed("模拟硬件抓取失败".into()));
            }
            Ok(CapturedFrame {
                jpeg_bytes: make_textured_jpeg(),
                width: 160,
                height: 120,
            })
        }),
        lan_status: None,
        lan_snapshot: None,
    });

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();

    // 1. 无许可请求 include_image / describe 一律 403 且绝不拍照
    for payload in [
        json!({"include_image": true}),
        json!({"describe": true, "accept_cost": true}),
    ] {
        let r = client
            .post(format!("{base}/debug/v1/camera/capture"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&payload)
            .send()
            .unwrap();
        assert_eq!(r.status(), 403);
        assert_eq!(
            r.json::<Value>().unwrap()["error"],
            "camera_view_consent_required"
        );
    }
    assert_eq!(capture_calls.load(Ordering::SeqCst), 0, "无许可时绝不拍照");

    // HTTP 调试入口绝不存在可自签许可的路径
    let no_grant_route = client
        .post(format!("{base}/debug/v1/camera/grant"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(no_grant_route.status(), 404);

    // 2. 桌面主窗口签发许可 -> 用一次成功拿图，第二次立刻失效且不拍照
    let st_granted = builtin.grant_debug_camera_view().unwrap();
    assert_eq!(
        st_granted["debug_inject"]["camera_view_grant"]["granted"],
        true
    );
    let first = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"include_image": true}))
        .send()
        .unwrap();
    assert_eq!(first.status(), 200);
    let first_json: Value = first.json().unwrap();
    assert_eq!(first_json["ok"], true);
    assert_eq!(first_json["consent_consumed"], true);
    assert!(first_json["image"]["base64"].as_str().unwrap().len() > 50);
    assert_eq!(capture_calls.load(Ordering::SeqCst), 1);

    let second = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"include_image": true}))
        .send()
        .unwrap();
    assert_eq!(second.status(), 403);
    assert_eq!(
        capture_calls.load(Ordering::SeqCst),
        1,
        "用完一次后第二次绝不拍照"
    );

    // 3. 许可先消费再拍摄：抓拍失败也不退许可
    builtin.grant_debug_camera_view().unwrap();
    fail_capture.store(true, Ordering::Release);
    let failed_cap = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"include_image": true}))
        .send()
        .unwrap();
    assert_eq!(failed_cap.status(), 409);
    assert_eq!(capture_calls.load(Ordering::SeqCst), 2);
    fail_capture.store(false, Ordering::Release);
    let after_fail = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"include_image": true}))
        .send()
        .unwrap();
    assert_eq!(after_fail.status(), 403, "抓拍失败后许可不得退还");
    assert_eq!(capture_calls.load(Ordering::SeqCst), 2);

    // 4. 5 分钟到期立即作废
    builtin.grant_debug_camera_view().unwrap();
    if let Ok(mut slot) = builtin.debug_camera_view_grant.lock()
        && let Some(g) = slot.as_mut()
    {
        g.expires_at = 1;
    }
    let expired = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"include_image": true}))
        .send()
        .unwrap();
    assert_eq!(expired.status(), 403);
    assert_eq!(capture_calls.load(Ordering::SeqCst), 2);

    // 5. 关闭调试开关即作废（重开后也不复活）
    builtin.grant_debug_camera_view().unwrap();
    builtin
        .local_save(&json!({"debug_text_inject_enabled": false}))
        .unwrap();
    assert_eq!(
        builtin.debug_camera_view_grant_status()["granted"],
        false,
        "关开关后许可必须立即清除"
    );
    let (base2, token2) = enable_debug_and_get_base(&builtin, temp.path());
    let after_reopen = client
        .post(format!("{base2}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token2}"))
        .json(&json!({"include_image": true}))
        .send()
        .unwrap();
    assert_eq!(after_reopen.status(), 403);

    builtin.shutdown();
}

#[test]
fn camera_describe_enforces_accept_cost_quota_no_retry_local_free_and_cancel_on_disable() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.source = Some(moss_voice::settings::VisionSource::Dedicated);
        s.builtin_vision.local_model.clear();
        s.builtin_vision.voice_cameras.usb_enabled = true;
        s.builtin_vision.voice_cameras.usb_device_id = "usb-ext-1".into();
        Ok(())
    })
    .unwrap();

    let capture_calls = Arc::new(AtomicUsize::new(0));
    let cap_bg = capture_calls.clone();
    *builtin.camera_test_overrides.lock().unwrap() = Some(TestCameraOverrides {
        permission_status: Arc::new(|| CameraPermission::Authorized),
        request_permission: Arc::new(|| panic!("绝不弹窗")),
        list_devices: Arc::new(|| {
            Ok(vec![LocalCameraDevice {
                id: "usb-ext-1".into(),
                name: "USB Cam".into(),
                kind: CameraDeviceKind::ExternalUsb,
                transport_detail: Some("usb".into()),
            }])
        }),
        capture_jpeg: Arc::new(move |_, _, _, _| {
            cap_bg.fetch_add(1, Ordering::SeqCst);
            Ok(CapturedFrame {
                jpeg_bytes: make_textured_jpeg(),
                width: 160,
                height: 120,
            })
        }),
        lan_status: None,
        lan_snapshot: None,
    });

    // 绑定一个返回 400 的假识图上游（验证禁用 400 改参重发，严格最多发 1 次！）
    let (bad_url, bad_hits) = spawn_fake_openai_server(
        "400 Bad Request",
        "application/json",
        json!({"error": {"message": "only support stream=true"}}).to_string(),
        Duration::ZERO,
    );
    super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceVision,
        ProviderProtocolFamily::LocalGateway,
        &bad_url,
        Some("sk-vision-test"),
        "vl-test",
        SlotExtras::default(),
    );

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();

    // 1. 缺 accept_cost -> 403 cost_not_accepted（0 拍照、0 消耗许可、0 预扣、0 外发）
    builtin.grant_debug_camera_view().unwrap();
    let no_cost = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"describe": true}))
        .send()
        .unwrap();
    assert_eq!(no_cost.status(), 403);
    assert_eq!(
        no_cost.json::<Value>().unwrap()["error"],
        "cost_not_accepted"
    );
    assert_eq!(capture_calls.load(Ordering::SeqCst), 0);
    assert_eq!(bad_hits.load(Ordering::SeqCst), 0);
    assert_eq!(
        builtin.debug_camera_view_grant_status()["granted"],
        true,
        "缺 accept_cost 未拍摄时不消耗许可"
    );

    // 2. 带 accept_cost=true -> 预扣 1 次、严格仅发 1 次请求（禁自动重试！）
    let bad_res: Value = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"describe": true, "accept_cost": true}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(bad_res["ok"], false);
    assert_eq!(bad_res["vision"]["attempted"], true);
    assert_eq!(bad_res["vision"]["ok"], false);
    assert_eq!(bad_res["quota"]["reserved"], 1);
    assert_eq!(
        bad_hits.load(Ordering::SeqCst),
        1,
        "即使上游回 400 提示 stream=true 也绝不得自动重发超过预扣"
    );

    // 3. 切到正常本地识图模型：不扣配额（reserved 仍为 1）、无需 accept_cost，仍须一次性许可
    let (local_url, local_hits) = spawn_fake_openai_server(
        "200 OK",
        "application/json",
        json!({
            "choices": [{"message": {"content": "画面里是黑白棋盘格纹理，光线均匀"}, "finish_reason": "stop"}]
        })
        .to_string(),
        Duration::ZERO,
    );
    let local_vision_id = moss_voice::local_models::CATALOG
        .iter()
        .find(|s| s.kind == moss_voice::local_models::ModelKind::Vision)
        .unwrap()
        .id;
    fake_install_model(&builtin, local_vision_id);
    builtin
        .local_vision
        .set_test_spawner(Some(Arc::new(move |launch, _| {
            Ok(TestLocalVisionServer {
                model_id: launch.model.clone(),
                base_url: local_url.clone(),
                accelerator: "test".into(),
                on_drop: None,
            })
        })));
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.source = Some(moss_voice::settings::VisionSource::Dedicated);
        s.builtin_vision.local_model = local_vision_id.into();
        Ok(())
    })
    .unwrap();

    builtin.grant_debug_camera_view().unwrap();
    let local_res = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"describe": true, "accept_cost": false}))
        .send()
        .unwrap();
    assert_eq!(local_res.status(), 200);
    let local_json: Value = local_res.json().unwrap();
    assert_eq!(local_json["ok"], true);
    assert_eq!(local_json["vision"]["source_kind"], "local");
    assert_eq!(local_json["vision"]["ok"], true);
    assert!(
        local_json["vision"]["description"]
            .as_str()
            .unwrap()
            .contains("棋盘格")
    );
    assert_eq!(
        local_json["quota"]["reserved"], 1,
        "本地识图模型绝不扣减 100 次配额"
    );
    assert_eq!(local_hits.load(Ordering::SeqCst), 1);

    // 4. 关开关中止在途识图请求并释放单飞锁
    let (slow_url, _) = spawn_fake_openai_server(
        "200 OK",
        "application/json",
        json!({"choices": [{"message": {"content": "迟到"}, "finish_reason": "stop"}]}).to_string(),
        Duration::from_secs(5),
    );
    builtin
        .local_vision
        .set_test_spawner(Some(Arc::new(move |launch, _| {
            Ok(TestLocalVisionServer {
                model_id: launch.model.clone(),
                base_url: slow_url.clone(),
                accelerator: "test".into(),
                on_drop: None,
            })
        })));
    builtin.local_vision.configure(None);
    builtin.grant_debug_camera_view().unwrap();

    let base_bg = base.clone();
    let token_bg = token.clone();
    let started_cancel = Instant::now();
    let req_handle = std::thread::spawn(move || {
        blocking_client()
            .post(format!("{base_bg}/debug/v1/camera/capture"))
            .header("Authorization", format!("Bearer {token_bg}"))
            .json(&json!({"describe": true}))
            .send()
    });
    // 等到进入 ai_test_busy 再关开关
    let wait_busy = Instant::now() + Duration::from_secs(2);
    while !builtin.is_ai_test_busy() && Instant::now() < wait_busy {
        std::thread::sleep(Duration::from_millis(10));
    }
    builtin
        .local_save(&json!({"debug_text_inject_enabled": false}))
        .unwrap();
    let join_res = req_handle.join().unwrap();
    assert!(
        started_cancel.elapsed() < Duration::from_secs(3),
        "关开关后在途识图请求应迅速中止，不得拖满 5 秒"
    );
    if let Ok(resp) = join_res {
        assert_ne!(resp.status(), 200, "被关开关中止的请求不得返回 200");
    }
    assert!(!builtin.is_ai_test_busy(), "中止后单飞锁必须释放");

    builtin.shutdown();
}

// ---------- B. 声纹只读校验测试 ----------

#[test]
fn speaker_check_is_readonly_anonymous_distinguishes_live_vs_saved_and_reports_missing() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();

    // 1. 模型未装 -> 409 speaker_model_missing
    let r_nomodel = client
        .post(format!("{base}/debug/v1/speaker/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(r_nomodel.status(), 409);
    assert_eq!(
        r_nomodel.json::<Value>().unwrap()["error"],
        "speaker_model_missing"
    );

    // 安装声纹模型，但人数为 0 -> 409 speaker_insufficient_people
    fake_install_model(&builtin, SPEAKER_MODEL);
    let r_nopeople = client
        .post(format!("{base}/debug/v1/speaker/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(r_nopeople.status(), 409);
    assert_eq!(
        r_nopeople.json::<Value>().unwrap()["error"],
        "speaker_insufficient_people"
    );

    // 登记两位真实用户（含隐私姓名与标识），验证全输出绝不泄露
    let v1 = unit_vec_192(1);
    let v2 = unit_vec_192(50);
    {
        let db = host.db.lock().unwrap();
        db.enroll_voice_speaker(
            "secret-speaker-id-alpha",
            "张三绝密姓名",
            SPEAKER_MODEL,
            &[
                v1.clone(),
                perturbed_vec_192(&v1, 2, 0.02),
                perturbed_vec_192(&v1, 3, 0.02),
            ],
            now(),
        )
        .unwrap();
        db.enroll_voice_speaker(
            "secret-speaker-id-beta",
            "李四绝密姓名",
            SPEAKER_MODEL,
            &[
                v2.clone(),
                perturbed_vec_192(&v2, 55, 0.02),
                perturbed_vec_192(&v2, 56, 0.02),
            ],
            now(),
        )
        .unwrap();
    }

    // 2. 尚未标定且无内存测试音 -> 409 speaker_insufficient_test_clips，说明第 1 人/第 2 人还差几段
    let r_noclips = client
        .post(format!("{base}/debug/v1/speaker/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(r_noclips.status(), 409);
    let noclips_text = r_noclips.text().unwrap();
    assert!(noclips_text.contains("speaker_insufficient_test_clips"));
    assert!(noclips_text.contains("第 1 人"));
    assert!(noclips_text.contains("第 2 人"));
    assert!(!noclips_text.contains("张三绝密姓名"));
    assert!(!noclips_text.contains("secret-speaker-id-alpha"));

    // 3. 放入内存测试音（每人 3 段）-> 实时重算返回 200 live_recomputed，且绝不写库、绝不清空内存 tests
    {
        let mut tests = builtin.speaker_backend.tests.lock().unwrap();
        tests.insert(
            "secret-speaker-id-alpha".into(),
            vec![
                perturbed_vec_192(&v1, 10, 0.03),
                perturbed_vec_192(&v1, 11, 0.03),
                perturbed_vec_192(&v1, 12, 0.03),
            ],
        );
        tests.insert(
            "secret-speaker-id-beta".into(),
            vec![
                perturbed_vec_192(&v2, 60, 0.03),
                perturbed_vec_192(&v2, 61, 0.03),
                perturbed_vec_192(&v2, 62, 0.03),
            ],
        );
    }
    let cal_secret_before = host
        .db
        .lock()
        .unwrap()
        .get_secret(SPEAKER_CALIBRATION_KEY)
        .unwrap();
    assert!(cal_secret_before.is_none());

    let r_live = client
        .post(format!("{base}/debug/v1/speaker/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(r_live.status(), 200);
    let live_raw = r_live.text().unwrap();
    assert!(!live_raw.contains("张三绝密姓名"));
    assert!(!live_raw.contains("李四绝密姓名"));
    assert!(!live_raw.contains("secret-speaker-id-alpha"));
    assert!(!live_raw.contains("secret-speaker-id-beta"));
    let live_json: Value = serde_json::from_str(&live_raw).unwrap();
    assert_eq!(live_json["ok"], true);
    assert_eq!(live_json["is_live_measurement"], true);
    assert_eq!(live_json["measurement_mode"], "live_recomputed");
    assert_eq!(live_json["authorizes_actions"], false);
    assert_eq!(live_json["report"]["genuine_trials"], 6);
    assert_eq!(live_json["report"]["genuine_accepted"], 6);
    assert_eq!(live_json["report"]["false_accepts"], 0);
    assert_eq!(live_json["people"][0]["label"], "第 1 人");
    assert_eq!(live_json["people"][1]["label"], "第 2 人");

    // 严格断言不写库、不改 calibration、不清空内存 tests
    assert!(
        host.db
            .lock()
            .unwrap()
            .get_secret(SPEAKER_CALIBRATION_KEY)
            .unwrap()
            .is_none(),
        "AI 声纹检查绝不能写入标定 secret"
    );
    assert!(builtin.identity.valid_calibration().is_none());
    assert_eq!(
        builtin.speaker_backend.tests.lock().unwrap().len(),
        2,
        "只读检查绝不能清空内存测试音"
    );

    // 4. 在桌面完成一次真实标定（会自动清空内存 tests，模拟 MOSS 持久化现状）-> AI 检查如实返回上次标定，ok=false 且 is_live_measurement=false
    builtin
        .speaker_manage(&json!({"action": "calibrate", "confirmed": true}))
        .unwrap();
    assert!(builtin.speaker_backend.tests.lock().unwrap().is_empty());

    let r_saved = client
        .post(format!("{base}/debug/v1/speaker/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(r_saved.status(), 200);
    let saved_raw = r_saved.text().unwrap();
    assert!(!saved_raw.contains("张三绝密姓名"));
    assert!(!saved_raw.contains("secret-speaker-id-alpha"));
    let saved_json: Value = serde_json::from_str(&saved_raw).unwrap();
    assert_eq!(
        saved_json["ok"], false,
        "旧标定结果不得标为本次实测 ok=true"
    );
    assert_eq!(saved_json["is_live_measurement"], false);
    assert_eq!(saved_json["measurement_mode"], "saved_calibration_only");
    assert_eq!(saved_json["saved_calibration_valid"], true);
    assert_eq!(saved_json["authorizes_actions"], false);
    assert_eq!(saved_json["saved_report"]["genuine_accepted"], 6);
    assert!(
        saved_json["note"]
            .as_str()
            .unwrap()
            .contains("不是这次实测")
    );

    builtin.shutdown();
}

// ---------- C. 长期记忆隔离、删除、正式库不变与提取校验测试 ----------

#[test]
fn memory_check_verifies_isolation_deletion_formal_readonly_and_temp_cleanup() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 在正式库写入一条含敏感标记的真实记忆，用来验证：1) 只读报条数；2) 不报内容；3) 前后完全不变
    let formal_secret_text = "正式库私有记忆_绝不泄露_XYZ999";
    {
        let db = host.db.lock().unwrap();
        let at = now();
        db.bind_usb_voice_device("formal-dev-1", "cli-f1", "board", None, false, at)
            .unwrap();
        db.insert_context_memory(&laser_runtime::ContextMemoryRow {
            id: "formal-mem-1".into(),
            scope_kind: "device".into(),
            scope_id: "formal-dev-1".into(),
            category: "preference".into(),
            content: formal_secret_text.into(),
            verification: "confirmed".into(),
            source_kind: "user_edit".into(),
            source_ref: None,
            device_model: None,
            firmware: None,
            revision: 1,
            created_at: at,
            updated_at: at,
            expires_at: None,
            deleted_at: None,
            supersedes: None,
            seen_count: 1,
            last_seen_at: None,
        })
        .unwrap();
    }
    let settings_before = std::fs::read(builtin.settings_file()).ok();
    let formal_rows_before = host
        .db
        .lock()
        .unwrap()
        .list_context_memories("device", "formal-dev-1", true, 50)
        .unwrap();

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let settings_after_enable = std::fs::read(builtin.settings_file()).unwrap();
    let client = blocking_client();

    let res = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(res.status(), 200);
    let raw_text = res.text().unwrap();
    assert!(
        !raw_text.contains(formal_secret_text),
        "响应绝不能泄露正式库记忆内容"
    );
    assert!(!raw_text.contains("formal-dev-1"));

    let body: Value = serde_json::from_str(&raw_text).unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["temp_db_cleaned"], true);
    assert_eq!(body["formal_store"]["readonly"], true);
    assert_eq!(body["formal_store"]["active_memories_count"], 1);
    assert!(body["formal_store"]["query_ms"].as_u64().is_some());

    let steps = body["steps"].as_array().unwrap();
    let step_keys: Vec<&str> = steps.iter().filter_map(|s| s["key"].as_str()).collect();
    assert_eq!(
        step_keys,
        vec![
            "migrate_and_init",
            "write",
            "recall",
            "isolation",
            "delete_and_forget"
        ]
    );
    for st in steps {
        assert_eq!(st["ok"], true, "步骤失败：{st}");
        assert!(st["elapsed_ms"].as_u64().is_some());
    }
    assert_eq!(steps[3]["other_device_isolated"], true);
    assert_eq!(steps[3]["other_person_isolated"], true);
    assert_eq!(steps[4]["device_deleted_and_forgotten"], true);
    assert_eq!(steps[4]["person_deleted_and_forgotten"], true);

    // 校验正式库前后完全不变，设置文件不变，本次临时目录已彻底删除
    let formal_rows_after = host
        .db
        .lock()
        .unwrap()
        .list_context_memories("device", "formal-dev-1", true, 50)
        .unwrap();
    assert_eq!(
        formal_rows_before, formal_rows_after,
        "正式库记录前后必须完全不变"
    );
    assert_eq!(
        std::fs::read(builtin.settings_file()).unwrap(),
        settings_after_enable,
        "检查记忆不得修改正式 settings.json"
    );
    let _ = settings_before;

    let recorded_temp = builtin
        .last_memory_temp_dir_for_test
        .lock()
        .unwrap()
        .clone()
        .expect("应记录本次隔离临时目录路径");
    assert!(
        !recorded_temp.starts_with(temp.path()),
        "临时库不得建在正式运行目录内"
    );
    assert!(
        !recorded_temp.exists(),
        "本次临时库目录必须彻底清理：{recorded_temp:?}"
    );

    builtin.shutdown();
}

#[test]
fn memory_extract_enforces_accept_cost_no_retry_real_extraction_and_fails_when_empty() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 1. 绑定一个返回合法 SSE 提取 JSON 的假大模型
    let good_json = json!({
        "operations": [{
            "op": "add",
            "category": "preference",
            "content": "平时雕刻常用三毫米椴木胶合板",
            "quote": "我平时雕刻最常用三毫米椴木胶合板"
        }]
    })
    .to_string();
    let good_sse = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices": [{"delta": {"content": good_json}, "finish_reason": "stop"}]})
    );
    let (good_url, good_hits) =
        spawn_fake_openai_server("200 OK", "text/event-stream", good_sse, Duration::ZERO);
    super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &good_url,
        Some("sk-llm-extract"),
        "llm-extract-test",
        SlotExtras::default(),
    );

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();

    // 缺 accept_cost -> 403 cost_not_accepted（0 外发、0 预扣）
    let r_nocost = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"extract": true}))
        .send()
        .unwrap();
    assert_eq!(r_nocost.status(), 403);
    assert_eq!(
        r_nocost.json::<Value>().unwrap()["error"],
        "cost_not_accepted"
    );
    assert_eq!(good_hits.load(Ordering::SeqCst), 0);

    // 带 accept_cost=true -> 预扣 1 次，真实提取入临时库并验证召回与隔离
    let r_ok: Value = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"extract": true, "accept_cost": true}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(r_ok["ok"], true, "{r_ok}");
    assert_eq!(r_ok["temp_db_cleaned"], true);
    assert_eq!(r_ok["extract"]["attempted"], true);
    assert_eq!(r_ok["extract"]["ok"], true);
    assert_eq!(r_ok["extract"]["test_input_marked"], true);
    assert_eq!(r_ok["extract"]["extracted_count"], 1);
    assert_eq!(r_ok["extract"]["recalled"], true);
    assert_eq!(r_ok["extract"]["isolated"], true);
    assert_eq!(r_ok["quota"]["reserved"], 1);
    assert_eq!(good_hits.load(Ordering::SeqCst), 1);

    // 2. 上游提取不出（返回空 operations）-> 整次 ok=false，严格只发 1 次
    let empty_sse = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices": [{"delta": {"content": "{\"operations\":[]}"}, "finish_reason": "stop"}]})
    );
    let (empty_url, empty_hits) =
        spawn_fake_openai_server("200 OK", "text/event-stream", empty_sse, Duration::ZERO);
    super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &empty_url,
        Some("sk-llm-empty"),
        "llm-empty-test",
        SlotExtras::default(),
    );
    let r_empty: Value = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"extract": true, "accept_cost": true}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(r_empty["ok"], false, "提取不出必须判为不通过");
    assert_eq!(r_empty["extract"]["ok"], false);
    assert_eq!(r_empty["extract"]["extracted_count"], 0);
    assert_eq!(r_empty["temp_db_cleaned"], true);
    assert_eq!(r_empty["quota"]["reserved"], 2);
    assert_eq!(empty_hits.load(Ordering::SeqCst), 1);

    // 3. 上游返 400 -> 禁自动重试，严格仅 1 次，配额不超
    let (err_url, err_hits) = spawn_fake_openai_server(
        "400 Bad Request",
        "application/json",
        json!({"error": {"message": "unsupported parameter"}}).to_string(),
        Duration::ZERO,
    );
    super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &err_url,
        Some("sk-llm-err"),
        "llm-err-test",
        SlotExtras::default(),
    );
    let r_err: Value = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"extract": true, "accept_cost": true}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(r_err["ok"], false);
    assert_eq!(r_err["temp_db_cleaned"], true);
    assert_eq!(r_err["quota"]["reserved"], 3);
    assert_eq!(
        err_hits.load(Ordering::SeqCst),
        1,
        "400 时绝不能重试导致超过预扣"
    );

    // 4. 关开关取消在途提取：立即中止并清干净临时目录
    let (slow_url, _) = spawn_fake_openai_server(
        "200 OK",
        "text/event-stream",
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [{"delta": {"content": "{\"operations\":[]}"}, "finish_reason": "stop"}]})
        ),
        Duration::from_secs(5),
    );
    super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &slow_url,
        Some("sk-llm-slow"),
        "llm-slow-test",
        SlotExtras::default(),
    );
    *builtin.last_memory_temp_dir_for_test.lock().unwrap() = None;
    let base_bg = base.clone();
    let token_bg = token.clone();
    let started = Instant::now();
    let handle = std::thread::spawn(move || {
        blocking_client()
            .post(format!("{base_bg}/debug/v1/memory/check"))
            .header("Authorization", format!("Bearer {token_bg}"))
            .json(&json!({"extract": true, "accept_cost": true}))
            .send()
    });
    let wait_busy = Instant::now() + Duration::from_secs(2);
    while !builtin.is_ai_test_busy() && Instant::now() < wait_busy {
        std::thread::sleep(Duration::from_millis(10));
    }
    builtin
        .local_save(&json!({"debug_text_inject_enabled": false}))
        .unwrap();
    let join_res = handle.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    if let Ok(resp) = join_res {
        assert_ne!(resp.status(), 200);
    }
    if let Some(cancel_temp) = builtin
        .last_memory_temp_dir_for_test
        .lock()
        .unwrap()
        .clone()
    {
        assert!(
            !cancel_temp.exists(),
            "关开关取消后本次临时目录必须已被清理：{cancel_temp:?}"
        );
    }

    builtin.shutdown();
}

#[test]
fn senses_endpoints_reject_when_laser_or_voice_active_and_support_lan_camera() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.voice_cameras.lan_enabled = true;
        Ok(())
    })
    .unwrap();
    let lan_calls = Arc::new(AtomicUsize::new(0));
    let lan_bg = lan_calls.clone();
    *builtin.camera_test_overrides.lock().unwrap() = Some(TestCameraOverrides {
        permission_status: Arc::new(|| CameraPermission::NotDetermined),
        request_permission: Arc::new(|| panic!("绝不弹窗")),
        list_devices: Arc::new(|| Ok(Vec::new())),
        capture_jpeg: Arc::new(|_, _, _, _| Err(CameraError::DeviceNotFound)),
        lan_status: Some(Arc::new(|| laser_api::VoiceCameraMjpegStatus {
            configured: true,
            ready: true,
            reason: None,
        })),
        lan_snapshot: Some(Arc::new(move |_, _| {
            lan_bg.fetch_add(1, Ordering::SeqCst);
            Ok(laser_api::VoiceCameraFrame {
                jpeg_bytes: make_textured_jpeg(),
                width: 160,
                height: 120,
            })
        })),
    });

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();

    // 1. 激光任务活动中：三项接口全部 409 laser_job_active，0 拍照
    *builtin.laser_job_probe_override.lock().unwrap() = Some(Some(true));
    for path in [
        "/debug/v1/camera/capture",
        "/debug/v1/speaker/check",
        "/debug/v1/memory/check",
    ] {
        let r = client
            .post(format!("{base}{path}"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({}))
            .send()
            .unwrap();
        assert_eq!(r.status(), 409, "{path} 激光忙碌时必须 409");
        assert_eq!(r.json::<Value>().unwrap()["error"], "laser_job_active");
    }
    assert_eq!(lan_calls.load(Ordering::SeqCst), 0);

    // 2. 真实语音对话进行中：三项接口全部 409 voice_turn_active
    *builtin.laser_job_probe_override.lock().unwrap() = Some(Some(false));
    builtin
        .active_voice_turn_for_test
        .store(true, Ordering::Release);
    for path in [
        "/debug/v1/camera/capture",
        "/debug/v1/speaker/check",
        "/debug/v1/memory/check",
    ] {
        let r = client
            .post(format!("{base}{path}"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({}))
            .send()
            .unwrap();
        assert_eq!(r.status(), 409, "{path} 对话中必须 409");
        assert_eq!(r.json::<Value>().unwrap()["error"], "voice_turn_active");
    }
    assert_eq!(lan_calls.load(Ordering::SeqCst), 0);

    // 3. 解除忙碌后局域网摄像头抓拍通过
    builtin
        .active_voice_turn_for_test
        .store(false, Ordering::Release);
    let ok_lan: Value = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"source": "lan"}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(ok_lan["ok"], true);
    assert_eq!(ok_lan["source"], "lan");
    assert_eq!(lan_calls.load(Ordering::SeqCst), 1);

    builtin.shutdown();
}

#[test]
fn manifest_exposes_senses_entries_and_missing_details_without_leaking_secrets() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();

    let manifest: Value = client
        .get(format!("{base}/debug/v1/manifest"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .unwrap()
        .json()
        .unwrap();

    let test_ids: Vec<&str> = manifest["tests"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["id"].as_str())
        .collect();
    assert!(test_ids.contains(&"camera.capture"));
    assert!(test_ids.contains(&"voice.speaker"));
    assert!(test_ids.contains(&"voice.memory"));
    assert_eq!(manifest["senses"]["camera"]["ready"], false);
    assert_eq!(manifest["senses"]["speaker"]["ready"], false);
    assert_eq!(manifest["senses"]["memory"]["ready"], true);

    builtin.shutdown();
}

fn walk_files(root: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk_files(&path));
        } else {
            out.push(path);
        }
    }
    out
}
