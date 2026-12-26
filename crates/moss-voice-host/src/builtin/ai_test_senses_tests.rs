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

    // 4. 关开关中止在途识图请求并释放单飞锁（等假上游真正收到请求后再关开关）
    let (slow_url, slow_hits) = spawn_fake_openai_server(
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
    let req_handle = std::thread::spawn(move || {
        blocking_client()
            .post(format!("{base_bg}/debug/v1/camera/capture"))
            .header("Authorization", format!("Bearer {token_bg}"))
            .json(&json!({"describe": true}))
            .send()
    });
    // 等假上游真正收到识图请求后再关开关，防止在排队/建连前提前关掉掩盖真取消故障
    let wait_hit = Instant::now() + Duration::from_secs(5);
    while slow_hits.load(Ordering::SeqCst) == 0 && Instant::now() < wait_hit {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        slow_hits.load(Ordering::SeqCst),
        1,
        "关开关前必须确认在途识图请求已到达假上游"
    );
    let cancel_started = Instant::now();
    builtin
        .local_save(&json!({"debug_text_inject_enabled": false}))
        .unwrap();
    let join_res = req_handle.join().unwrap();
    assert!(
        cancel_started.elapsed() < Duration::from_secs(2),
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

    // 4. 关开关取消在途提取：等假上游真正命中后再关开关，并强制要求临时目录存在过且取消后必被删
    let (slow_url, slow_hits) = spawn_fake_openai_server(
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
    let handle = std::thread::spawn(move || {
        blocking_client()
            .post(format!("{base_bg}/debug/v1/memory/check"))
            .header("Authorization", format!("Bearer {token_bg}"))
            .json(&json!({"extract": true, "accept_cost": true}))
            .send()
    });
    let wait_hit = Instant::now() + Duration::from_secs(5);
    while slow_hits.load(Ordering::SeqCst) == 0 && Instant::now() < wait_hit {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        slow_hits.load(Ordering::SeqCst),
        1,
        "关开关前必须确认在途记忆提取请求已到达假上游"
    );
    let cancel_started = Instant::now();
    builtin
        .local_save(&json!({"debug_text_inject_enabled": false}))
        .unwrap();
    let join_res = handle.join().unwrap();
    assert!(
        cancel_started.elapsed() < Duration::from_secs(2),
        "关开关后在途记忆提取请求应迅速中止，不得拖满 5 秒"
    );
    if let Ok(resp) = join_res {
        assert_ne!(resp.status(), 200);
    }
    let cancel_temp = builtin
        .last_memory_temp_dir_for_test
        .lock()
        .unwrap()
        .clone()
        .expect("取消前必须已实际创建隔离临时目录，不能跳过断言");
    assert!(
        !cancel_temp.exists(),
        "关开关取消后本次临时目录必须已被清理：{cancel_temp:?}"
    );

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
    let lan_status_calls = lan_calls.clone();
    *builtin.camera_test_overrides.lock().unwrap() = Some(TestCameraOverrides {
        permission_status: Arc::new(|| CameraPermission::NotDetermined),
        request_permission: Arc::new(|| panic!("绝不弹窗")),
        list_devices: Arc::new(|| Ok(Vec::new())),
        capture_jpeg: Arc::new(|_, _, _, _| Err(CameraError::DeviceNotFound)),
        lan_status: Some(Arc::new(move || laser_api::VoiceCameraMjpegStatus {
            revision: Some(if lan_status_calls.load(Ordering::SeqCst) < 2 {
                1
            } else {
                2
            }),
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

    // 第二次抓拍时切换 MJPEG 地址，语音授权开关未变。
    let changed = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .bearer_auth(&token)
        .json(&json!({"source":"lan"}))
        .send()
        .unwrap();
    assert_eq!(changed.status(), 409);
    assert_eq!(changed.json::<Value>().unwrap()["error"], "config_changed");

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

// ---------- D. 返工回归测试（M1 / M2 / M3 / 暗光 / 代次 / Panic） ----------

#[test]
fn dark_background_with_bright_object_passes_while_near_black_fails() {
    // 暗背景（亮度 3）+ 4% 亮物体区域（亮度 220）：平均亮度 < 12，但明暗差高（stddev > 35），属于正常暗场拍到亮物体，应判通过
    let dark_with_bright = encode_rgb_jpeg(160, 120, |x, y| {
        if (68..92).contains(&x) && (44..76).contains(&y) {
            [220, 220, 220]
        } else {
            [3, 3, 3]
        }
    });
    let q_bright = analyze_captured_jpeg(&dark_with_bright);
    assert!(
        q_bright.mean_luma < MIN_MEAN_LUMA,
        "测试夹具应满足均值低于 MIN_MEAN_LUMA，实际={}",
        q_bright.mean_luma
    );
    assert!(
        q_bright.ok,
        "暗背景加亮物体（明暗差高）不应误判为全黑，实际：{q_bright:?}"
    );

    // 真正近乎全黑（均值 < 12 且明暗差极低）必须判不通过
    let q_black = analyze_captured_jpeg(&make_black_jpeg());
    assert!(!q_black.ok);
    assert_eq!(q_black.status, "too_dark");

    // 黑底加小块白字/时间台标水印（约 0.6% 亮像素）：标准差约 19 超过 12，但暗像素占比 >= 98%，仍必须判全黑不通过
    let black_with_watermark = encode_rgb_jpeg(160, 120, |x, y| {
        if (6..30).contains(&x) && (6..11).contains(&y) {
            [255, 255, 255]
        } else {
            [2, 2, 2]
        }
    });
    let q_watermark = analyze_captured_jpeg(&black_with_watermark);
    assert!(
        q_watermark.luma_stddev >= DARK_MAX_LUMA_STDDEV,
        "水印夹具标准差应超过 12 以覆盖原绕过场景，实际={:.2}",
        q_watermark.luma_stddev
    );
    assert!(
        !q_watermark.ok && q_watermark.status == "too_dark",
        "带小块白字水印的全黑画面必须判 too_dark 不通过，实际：{q_watermark:?}"
    );
}

#[test]
fn camera_describe_aborts_with_config_changed_when_vision_config_changes_mid_capture() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let (old_url, old_hits) = spawn_fake_openai_server(
        "200 OK",
        "application/json",
        json!({"choices": [{"message": {"content": "旧模型不应收到照片"}, "finish_reason": "stop"}]})
            .to_string(),
        Duration::ZERO,
    );
    let (new_url, new_hits) = spawn_fake_openai_server(
        "200 OK",
        "application/json",
        json!({"choices": [{"message": {"content": "新模型也不应自动收到"}, "finish_reason": "stop"}]})
            .to_string(),
        Duration::ZERO,
    );
    super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceVision,
        ProviderProtocolFamily::LocalGateway,
        &old_url,
        Some("sk-old-vision"),
        "vl-old",
        SlotExtras::default(),
    );
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.source = Some(moss_voice::settings::VisionSource::Dedicated);
        s.builtin_vision.local_model.clear();
        s.builtin_vision.voice_cameras.usb_enabled = true;
        s.builtin_vision.voice_cameras.usb_device_id = "usb-ext-1".into();
        Ok(())
    })
    .unwrap();

    // 在拍照回调途中把视觉槽切换为另一地址/模型/密钥（模拟 6 秒抓拍期间用户在桌面改了识图设置或停用了旧目标）
    let host_mid = host.clone();
    let new_url_mid = new_url.clone();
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
            super::registry_bridge::test_bind_quick_slot(
                &host_mid,
                ModelSlotKind::VoiceVision,
                ProviderProtocolFamily::LocalGateway,
                &new_url_mid,
                Some("sk-new-vision"),
                "vl-new",
                SlotExtras::default(),
            );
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
    builtin.grant_debug_camera_view().unwrap();

    let res = client
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"describe": true, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(
        res.status(),
        409,
        "拍照中途变更识图设置必须返回 409 config_changed"
    );
    assert_eq!(res.json::<Value>().unwrap()["error"], "config_changed");
    assert_eq!(
        old_hits.load(Ordering::SeqCst),
        0,
        "拍照期间识图配置已变更，绝不得向旧目标外发照片"
    );
    assert_eq!(
        new_hits.load(Ordering::SeqCst),
        0,
        "拍照期间识图配置已变更，绝不得改发新目标"
    );
    assert_eq!(
        builtin.debug_camera_view_grant_status()["granted"],
        false,
        "许可已消费不得退还"
    );
    assert_eq!(
        builtin.read_debug_quota_snapshot_for_token(&token).reserved,
        1,
        "配额已预扣不得退还"
    );

    builtin.shutdown();
}

#[test]
fn memory_check_verifies_bilateral_isolation_positive_controls() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();

    let body: Value = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(body["ok"], true);
    let iso = body["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "isolation")
        .unwrap();
    assert_eq!(
        iso["other_device_self_recalled"], true,
        "隔离验证必须先确认设备 B 能查到自己的记忆"
    );
    assert_eq!(
        iso["other_person_self_recalled"], true,
        "隔离验证必须先确认说话人 2 能查到自己的记忆"
    );
    assert_eq!(iso["other_device_isolated"], true);
    assert_eq!(iso["other_person_isolated"], true);
    assert_eq!(
        iso["other_device_auto_isolated"], true,
        "隔离验证必须经 retrieve_candidates 覆盖设备 B 自动附带记忆（先见自己、不见别人）"
    );
    assert_eq!(
        iso["other_person_auto_isolated"], true,
        "隔离验证必须经 retrieve_candidates 覆盖说话人 2 自动附带记忆（先见自己、不见别人）"
    );
    let del = body["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "delete_and_forget")
        .unwrap();
    assert_eq!(
        del["device_auto_forgotten"], true,
        "删后校验必须经 retrieve_candidates 覆盖设备 A 自动附带记忆已遗忘（先见保留记忆、不见已删记忆）"
    );
    assert_eq!(
        del["person_auto_forgotten"], true,
        "删后校验必须经 retrieve_candidates 覆盖说话人 1 自动附带记忆已遗忘（先见保留记忆、不见已删记忆）"
    );
    assert_eq!(
        del["other_device_intact"], true,
        "删后校验必须确认设备 B 自己的记忆不受删除影响"
    );

    builtin.shutdown();
}

#[test]
fn isolated_temp_dir_cleans_up_on_panic() {
    let recorded = Arc::new(Mutex::new(None::<PathBuf>));
    let rec_bg = recorded.clone();
    let res = std::panic::catch_unwind(move || {
        let dir = IsolatedTempDir::create("moss-ai-test-panic-").unwrap();
        let p = dir.path().to_path_buf();
        std::fs::write(p.join("probe.txt"), b"hello").unwrap();
        *rec_bg.lock().unwrap() = Some(p);
        panic!("simulated panic before normal cleanup");
    });
    assert!(res.is_err());
    let path = recorded.lock().unwrap().clone().unwrap();
    assert!(!path.exists(), "panic 展开时临时目录必须已被 Drop 清理");
}

#[test]
fn debug_token_generation_blocks_stale_session_and_stale_camera_view_grant() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    // 开启第 1 代调试令牌并签发看图许可
    let _ = enable_debug_and_get_base(&builtin, temp.path());
    let gen1 = builtin.current_debug_auth_grant_for_test();
    builtin.grant_debug_camera_view().unwrap();

    // 关开关后重开（第 2 代令牌），并在第 2 代重新签发看图许可
    builtin
        .local_save(&json!({"debug_text_inject_enabled": false}))
        .unwrap();
    let _ = enable_debug_and_get_base(&builtin, temp.path());
    let gen2 = builtin.current_debug_auth_grant_for_test();
    assert_ne!(gen1.generation, gen2.generation);
    builtin.grant_debug_camera_view().unwrap();

    // 拿着第 1 代的旧 auth 凭证直调三项执行入口，必须全部被 DebugTestSession 代次核对拒绝，且不消耗第 2 代看图许可
    let (tx1, rx1) = tokio::sync::watch::channel(false);
    let err_cam = builtin
        .execute_debug_camera_capture(
            gen1,
            DebugCameraCaptureRequest {
                source: None,
                include_image: true,
                describe: false,
                question: None,
                accept_cost: false,
            },
            tx1,
            rx1,
        )
        .unwrap_err();
    assert_eq!(err_cam.http_status, 401);
    assert_eq!(
        builtin.debug_camera_view_grant_status()["granted"],
        true,
        "旧代请求被拦截后绝不得消费新代的看图许可"
    );

    let (tx2, rx2) = tokio::sync::watch::channel(false);
    let err_spk = builtin
        .execute_debug_speaker_check(gen1, tx2, rx2)
        .unwrap_err();
    assert_eq!(err_spk.http_status, 401);

    let (tx3, rx3) = tokio::sync::watch::channel(false);
    let err_mem = builtin
        .execute_debug_memory_check(
            gen1,
            DebugMemoryCheckRequest {
                extract: false,
                accept_cost: false,
            },
            tx3,
            rx3,
        )
        .unwrap_err();
    assert_eq!(err_mem.http_status, 401);

    builtin.shutdown();
}

#[test]
fn memory_extract_returns_error_when_colab_secret_read_fails_instead_of_falling_back() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 账本里配好一个正常 voice_llm，但开启 Colab 并把 app_secrets 里的 Colab 密钥破坏使其读密失败
    let (llm_url, llm_hits) = spawn_fake_openai_server(
        "200 OK",
        "text/event-stream",
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [{"delta": {"content": "{\"operations\":[]}"}, "finish_reason": "stop"}]})
        ),
        Duration::ZERO,
    );
    super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &llm_url,
        Some("sk-fallback-llm"),
        "llm-fallback",
        SlotExtras::default(),
    );
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_colab.enabled = true;
        s.builtin_colab.url = "https://example.trycloudflare.com".into();
        Ok(())
    })
    .unwrap();
    {
        // SQLite 列类型为 BLOB 时 rusqlite get::<String> 返回 InvalidColumnType，真实触发 db.get_secret 失败
        let db = host.db.lock().unwrap();
        db.test_execute_batch(&format!(
            "INSERT OR REPLACE INTO app_secrets(name, value, updated_at) VALUES('{}', X'deadbeef', 1.0);",
            moss_voice::colab::COLAB_SECRET_NAME
        ))
        .unwrap();
    }

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();
    let res = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"extract": true, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(
        res.status(),
        500,
        "Colab 密钥读取失败必须直接返回 500 报错，绝不能悄悄回退到账本模型"
    );
    let body: Value = res.json().unwrap();
    assert_eq!(body["error"], "colab_unavailable");
    assert_eq!(
        llm_hits.load(Ordering::SeqCst),
        0,
        "Colab 密钥读取失败时绝不得向账本模型发出请求"
    );

    builtin.shutdown();
}

#[test]
fn memory_check_aborts_with_config_changed_and_cleans_temp_db_when_registry_changes_mid_run() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let (llm_url, llm_hits) = spawn_fake_openai_server(
        "200 OK",
        "text/event-stream",
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [{"delta": {"content": "{\"operations\":[]}"}, "finish_reason": "stop"}]})
        ),
        Duration::ZERO,
    );
    let (llm_url_2, llm_hits_2) = spawn_fake_openai_server(
        "200 OK",
        "text/event-stream",
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [{"delta": {"content": "{\"operations\":[]}"}, "finish_reason": "stop"}]})
        ),
        Duration::ZERO,
    );
    super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &llm_url,
        Some("sk-old-mem-llm"),
        "llm-v1",
        SlotExtras::default(),
    );

    // 写入临时库后、提取发网前在中途改动供应商账本，模拟并发配置变更
    let url2_clone = llm_url_2.clone();
    *builtin.memory_check_after_write_hook.lock().unwrap() = Some(Arc::new(move |_temp_db, h| {
        super::registry_bridge::test_bind_quick_slot(
            h,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::LocalGateway,
            &url2_clone,
            Some("sk-new-mem-llm"),
            "llm-v2",
            SlotExtras::default(),
        );
    }));

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();
    let res = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"extract": true, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(
        res.status(),
        409,
        "账本中途变更必须返回 409 config_changed，绝不发往旧模型"
    );
    let body: Value = res.json().unwrap();
    assert_eq!(body["error"], "config_changed");
    assert!(
        body["message"]
            .as_str()
            .unwrap_or("")
            .contains("临时测试库已清理"),
        "账本中途变更退出文案必须按实际清理结果回报：{body}"
    );
    assert_eq!(llm_hits.load(Ordering::SeqCst), 0, "旧模型零外发");
    assert_eq!(llm_hits_2.load(Ordering::SeqCst), 0, "新模型零外发");

    let recorded_dir = builtin
        .last_memory_temp_dir_for_test
        .lock()
        .unwrap()
        .clone()
        .expect("必须已创建过临时目录");
    assert!(
        !recorded_dir.exists(),
        "账本中途变更提前返回前必须先释放持库对象并彻底删净临时目录：{}",
        recorded_dir.display()
    );

    builtin.shutdown();
}

#[test]
fn memory_check_retries_cleanup_and_honestly_reports_when_temp_dir_stays_locked() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();

    // 情况 1：前 2 次删除模拟 Windows 句柄占用失败，第 3 次成功 -> 重试删净并返回 temp_db_cleaned=true
    let transient_attempts = Arc::new(AtomicUsize::new(0));
    let transient_attempts_bg = transient_attempts.clone();
    *builtin.memory_temp_dir_remove_override.lock().unwrap() = Some(Arc::new(move |p: &Path| {
        let n = transient_attempts_bg.fetch_add(1, Ordering::SeqCst);
        if n < 2 {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "simulated transient file lock",
            ))
        } else {
            std::fs::remove_dir_all(p)
        }
    }));
    let res1 = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(res1.status(), 200);
    let b1: Value = res1.json().unwrap();
    assert_eq!(b1["ok"], true, "瞬时占用在重试预算内删净应通过：{b1}");
    assert_eq!(b1["temp_db_cleaned"], true);
    assert!(
        transient_attempts.load(Ordering::SeqCst) >= 3,
        "必须至少重试 3 次直到删除成功"
    );
    let dir1 = builtin
        .last_memory_temp_dir_for_test
        .lock()
        .unwrap()
        .clone()
        .expect("情况 1 必须记录临时目录");
    assert!(!dir1.exists());

    // 情况 2：目录始终处于占用（模拟删除持续失败）-> 必须如实报 ok=false、temp_db_cleaned=false，
    // 且绝不能在删除失败时提前解除 Drop（析构时必须还会再补删一次）
    let locked_attempts = Arc::new(AtomicUsize::new(0));
    let locked_attempts_bg = locked_attempts.clone();
    *builtin.memory_temp_dir_remove_override.lock().unwrap() = Some(Arc::new(move |_p: &Path| {
        locked_attempts_bg.fetch_add(1, Ordering::SeqCst);
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "simulated persistent db lock",
        ))
    }));
    let res2 = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(res2.status(), 200);
    let b2: Value = res2.json().unwrap();
    assert_eq!(b2["ok"], false, "删库失败绝不得报 ok=true：{b2}");
    assert_eq!(b2["temp_db_cleaned"], false);
    assert!(
        b2["cleanup_note"]
            .as_str()
            .unwrap_or("")
            .contains("清理失败"),
        "cleanup_note 必须如实说明清理失败：{b2}"
    );
    assert!(
        locked_attempts.load(Ordering::SeqCst) >= 3,
        "重试与 Drop 补删必须多次尝试删除，绝不得一次失败就解除 Drop"
    );
    let dir2 = builtin
        .last_memory_temp_dir_for_test
        .lock()
        .unwrap()
        .clone()
        .expect("情况 2 必须记录临时目录");
    assert!(dir2.exists(), "模拟持续占用的目录在测试收尾前仍真实存在");
    // 清理本测试制造的模拟残留目录
    let _ = std::fs::remove_dir_all(&dir2);

    // 直接核对 IsolatedTempDir：cleanup_with_retry 失败后绝不解除 Drop，析构时必再补删一次
    let direct_calls = Arc::new(AtomicUsize::new(0));
    let direct_calls_bg = direct_calls.clone();
    let direct_path = {
        let mut dir = IsolatedTempDir::create("moss-ai-test-drop-")
            .unwrap()
            .with_remove_override(Some(Arc::new(move |_p: &Path| {
                direct_calls_bg.fetch_add(1, Ordering::SeqCst);
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "locked",
                ))
            })));
        let p = dir.path().to_path_buf();
        assert!(!dir.cleanup_with_retry(Duration::from_millis(45), None));
        let calls_after_retry = direct_calls.load(Ordering::SeqCst);
        assert!(calls_after_retry >= 2);
        drop(dir);
        assert_eq!(
            direct_calls.load(Ordering::SeqCst),
            calls_after_retry + 1,
            "cleanup_with_retry 失败时绝不能解除 Drop，析构必须再尝试补删一次"
        );
        p
    };
    let _ = std::fs::remove_dir_all(&direct_path);

    builtin.shutdown();
}

#[test]
fn memory_check_fails_isolation_and_delete_when_search_errors_instead_of_faking_pass() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 写入成功后删掉临时库 FTS 触发器与 FTS 虚表，使 delete 仍能成功而 service.search 返回 SQL 错误
    *builtin.memory_check_after_write_hook.lock().unwrap() = Some(Arc::new(|temp_db, _host| {
        temp_db
            .lock()
            .unwrap()
            .test_execute_batch(
                "DROP TRIGGER IF EXISTS context_memories_fts_ai;
                 DROP TRIGGER IF EXISTS context_memories_fts_ad;
                 DROP TRIGGER IF EXISTS context_memories_fts_au;
                 DROP TABLE IF EXISTS context_memories_fts;",
            )
            .unwrap();
    }));

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();
    let res = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(res.status(), 200);
    let body: Value = res.json().unwrap();
    assert_eq!(
        body["ok"], false,
        "查询报错绝不得被当成已隔离/已遗忘而通过：{body}"
    );
    let steps = body["steps"].as_array().unwrap();
    let recall = steps.iter().find(|s| s["key"] == "recall").unwrap();
    assert_eq!(
        recall["ok"], false,
        "FTS 搜索坏了时 recall 绝不能只靠自动附带的偏好偷渡通过：{recall}"
    );
    let iso = steps.iter().find(|s| s["key"] == "isolation").unwrap();
    assert_eq!(iso["ok"], false, "查询失败时 isolation 必须判失败：{iso}");
    assert_eq!(iso["other_device_isolated"], false);
    assert_eq!(iso["other_person_isolated"], false);
    assert!(
        iso["error"].as_str().is_some_and(|e| e.contains("失败")),
        "isolation 必须汇报具体查询错误：{iso}"
    );

    let del = steps
        .iter()
        .find(|s| s["key"] == "delete_and_forget")
        .unwrap();
    assert_eq!(
        del["ok"], false,
        "删后查询报错时 delete_and_forget 必须判失败：{del}"
    );
    assert_eq!(del["device_deleted_and_forgotten"], false);
    assert_eq!(del["person_deleted_and_forgotten"], false);
    assert!(
        del["error"]
            .as_str()
            .is_some_and(|e| e.contains("删后复查失败")),
        "delete_and_forget 必须汇报删后查询错误：{del}"
    );

    let recorded_dir = builtin
        .last_memory_temp_dir_for_test
        .lock()
        .unwrap()
        .clone()
        .expect("必须已创建过临时目录");
    assert!(!recorded_dir.exists(), "查询报错后临时目录仍须彻底删净");
    assert_eq!(body["temp_db_cleaned"], true);

    builtin.shutdown();
}

#[test]
fn memory_check_fails_recall_when_retriever_times_out() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 占用临时库锁 420ms（超过 retrieve_candidates 内部 300ms FAST_TIMEOUT），真实触发内部检索超时返回空；
    // 同时验证超时后的后台 spawn_blocking 任务短暂持库时，M1 收尾等待释放句柄并删净临时目录
    *builtin.memory_check_after_write_hook.lock().unwrap() = Some(Arc::new(|temp_db, _host| {
        let db_bg = Arc::clone(temp_db);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _guard = db_bg.lock().unwrap();
            let _ = tx.send(());
            std::thread::sleep(Duration::from_millis(420));
        });
        let _ = rx.recv();
    }));

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let client = blocking_client();
    let res = client
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(res.status(), 200);
    let body: Value = res.json().unwrap();
    assert_eq!(body["ok"], false, "检索超时必须判不通过：{body}");
    let steps = body["steps"].as_array().unwrap();
    let recall = steps.iter().find(|s| s["key"] == "recall").unwrap();
    assert_eq!(recall["ok"], false, "recall 步骤必须判失败：{recall}");
    assert!(
        recall["error"]
            .as_str()
            .is_some_and(|e| e.contains("未命中或检索超时")),
        "recall 空结果必须如实写明“未命中或检索超时”：{recall}"
    );
    // 即使 recall 的后台检索任务曾超时，收尾等待释放句柄后临时目录仍须彻底清理干净
    assert_eq!(body["temp_db_cleaned"], true);
    let recorded_dir = builtin
        .last_memory_temp_dir_for_test
        .lock()
        .unwrap()
        .clone()
        .expect("必须已创建过临时目录");
    assert!(!recorded_dir.exists(), "检索超时后临时目录仍须彻底删净");

    builtin.shutdown();
}

#[test]
fn speaker_shared_scoring_matches_calibrate_bit_identically() {
    // 构造 3 组非均匀浮点向量，确认抽成共用函数后 calibrate 与逐人统计数值逐位一致
    let make_vec = |seed: usize| -> Vec<f32> {
        let mut v = vec![0.0_f32; 192];
        for (i, slot) in v.iter_mut().enumerate() {
            *slot = if i % 3 == seed % 3 {
                0.73 + (i as f32) * 0.0011
            } else {
                0.02 * ((i + seed) % 5) as f32
            };
        }
        v
    };
    let templates = vec![
        SpeakerTemplate {
            id: "sp-1".into(),
            revision: 1,
            embedding: make_vec(0),
        },
        SpeakerTemplate {
            id: "sp-2".into(),
            revision: 1,
            embedding: make_vec(1),
        },
    ];
    let mut clips_by_id: HashMap<String, Vec<Vec<f32>>> = HashMap::new();
    let mut samples = Vec::new();
    for (idx, t) in templates.iter().enumerate() {
        let mut clips = Vec::new();
        for j in 0..3 {
            let mut c = make_vec(idx);
            c[j * 7 + 1] += 0.015;
            clips.push(c.clone());
            samples.push(CalibrationSample {
                speaker_id: t.id.clone(),
                embedding: c,
            });
        }
        clips_by_id.insert(t.id.clone(), clips);
    }

    // 与抽离前的逐行公式对照，确认 threshold / margin / max_impostor_score 逐位一致
    let report = calibrate(&templates, &samples).expect("应成功标定");
    let expected_norm = |v: &[f32]| -> Vec<f32> {
        let n = v
            .iter()
            .map(|x| f64::from(*x) * f64::from(*x))
            .sum::<f64>()
            .sqrt();
        v.iter().map(|x| (f64::from(*x) / n) as f32).collect()
    };
    let norm_t: Vec<(&str, Vec<f32>)> = templates
        .iter()
        .map(|t| (t.id.as_str(), expected_norm(&t.embedding)))
        .collect();
    let mut expected_max_imp = -1.0_f32;
    for s in &samples {
        let nv = expected_norm(&s.embedding);
        for (tid, te) in &norm_t {
            if *tid != s.speaker_id.as_str() {
                let sc = nv
                    .iter()
                    .zip(te)
                    .map(|(a, b)| a * b)
                    .sum::<f32>()
                    .clamp(-1., 1.);
                expected_max_imp = expected_max_imp.max(sc);
            }
        }
    }
    let expected_threshold = (expected_max_imp + 0.05_f32).max(0.5_f32);
    assert_eq!(
        report.max_impostor_score.to_bits(),
        expected_max_imp.to_bits(),
        "max_impostor_score 必须逐位一致"
    );
    assert_eq!(
        report.threshold.to_bits(),
        expected_threshold.to_bits(),
        "threshold 必须逐位一致"
    );
    assert_eq!(report.margin.to_bits(), 0.05_f32.to_bits());

    let stats = compute_anonymous_per_person_stats(
        &templates,
        &clips_by_id,
        report.threshold,
        report.margin,
    );
    assert_eq!(stats.len(), 2);
    let total_acc: u64 = stats
        .iter()
        .map(|s| s["genuine_accepted"].as_u64().unwrap())
        .sum();
    let total_fa: u64 = stats
        .iter()
        .map(|s| s["false_accepts"].as_u64().unwrap())
        .sum();
    assert_eq!(total_acc as usize, report.genuine_accepted);
    assert_eq!(total_fa as usize, report.false_accepts);
}

#[test]
fn camera_describe_local_vision_aborts_with_config_changed_when_disabled_during_model_startup() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    let local_vision_id = moss_voice::local_models::CATALOG
        .iter()
        .find(|m| m.kind == moss_voice::local_models::ModelKind::Vision)
        .unwrap()
        .id;
    fake_install_model(&builtin, local_vision_id);

    let (local_url, local_hits) = spawn_fake_openai_server(
        "200 OK",
        "application/json",
        json!({"choices": [{"message": {"content": "停用后绝不应收到照片"}, "finish_reason": "stop"}]})
            .to_string(),
        Duration::ZERO,
    );
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.source = Some(moss_voice::settings::VisionSource::Dedicated);
        s.builtin_vision.local_model = local_vision_id.into();
        s.builtin_vision.voice_cameras.usb_enabled = true;
        s.builtin_vision.voice_cameras.usb_device_id = "usb-ext-1".into();
        Ok(())
    })
    .unwrap();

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
        capture_jpeg: Arc::new(|_, _, _, _| {
            Ok(CapturedFrame {
                jpeg_bytes: make_textured_jpeg(),
                width: 160,
                height: 120,
            })
        }),
        lan_status: None,
        lan_snapshot: None,
    });

    // 模拟在 local_vision.ensure() 启动本地模型期间，用户关闭了看图模型配置
    let settings_file_bg = builtin.settings_file();
    let local_url_bg = local_url.clone();
    builtin
        .local_vision
        .set_test_spawner(Some(Arc::new(move |launch, _| {
            moss_voice::settings::update_voice(&settings_file_bg, |s| {
                s.builtin_vision.local_model.clear();
                Ok(())
            })
            .unwrap();
            Ok(TestLocalVisionServer {
                model_id: launch.model.clone(),
                base_url: local_url_bg.clone(),
                accelerator: "test".into(),
                on_drop: None,
            })
        })));

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    builtin.grant_debug_camera_view().unwrap();
    let res = blocking_client()
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"describe": true}))
        .send()
        .unwrap();
    assert_eq!(
        res.status(),
        409,
        "本地识图模型启动期间关闭看图配置必须返 409 config_changed，绝不发送照片"
    );
    let body: Value = res.json().unwrap();
    assert_eq!(body["error"], "config_changed");
    assert_eq!(
        local_hits.load(Ordering::SeqCst),
        0,
        "配置已变时绝不得把照片发给本地识图模型"
    );

    builtin.shutdown();
}

#[test]
fn memory_extract_aborts_with_config_changed_when_colab_disabled_mid_run() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let (colab_url, colab_hits) = spawn_fake_openai_server(
        "200 OK",
        "text/event-stream",
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [{"delta": {"content": "{\"operations\":[]}"}, "finish_reason": "stop"}]})
        ),
        Duration::ZERO,
    );
    let (reg_url, reg_hits) = spawn_fake_openai_server(
        "200 OK",
        "text/event-stream",
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [{"delta": {"content": "{\"operations\":[]}"}, "finish_reason": "stop"}]})
        ),
        Duration::ZERO,
    );
    super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::LocalGateway,
        &reg_url,
        Some("sk-reg-llm"),
        "reg-llm",
        SlotExtras::default(),
    );
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_colab.enabled = true;
        s.builtin_colab.url = colab_url.clone();
        s.builtin_colab.llm_model = "colab-llm".into();
        s.builtin_colab.tts_model = "colab-tts".into();
        s.builtin_colab.tts_voice = "default".into();
        s.builtin_colab.tts_speed = 1.0;
        Ok(())
    })
    .unwrap();
    host.db
        .lock()
        .unwrap()
        .set_secret(moss_voice::colab::COLAB_SECRET_NAME, "colab-key-1", 1.0)
        .unwrap();

    // 写入临时库后、记忆提取外发前中途关闭 Colab（不改供应商账本版本号）
    let settings_file_bg = builtin.settings_file();
    *builtin.memory_check_after_write_hook.lock().unwrap() = Some(Arc::new(move |_, _| {
        moss_voice::settings::update_voice(&settings_file_bg, |s| {
            s.builtin_colab.enabled = false;
            Ok(())
        })
        .unwrap();
    }));

    let (base, token) = enable_debug_and_get_base(&builtin, temp.path());
    let res = blocking_client()
        .post(format!("{base}/debug/v1/memory/check"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"extract": true, "accept_cost": true}))
        .send()
        .unwrap();
    assert_eq!(
        res.status(),
        409,
        "中途关闭 Colab 必须返回 409 config_changed，绝不继续向旧 Colab 发请求"
    );
    let body: Value = res.json().unwrap();
    assert_eq!(body["error"], "config_changed");
    assert_eq!(
        colab_hits.load(Ordering::SeqCst),
        0,
        "已关闭的 Colab 零外发"
    );
    assert_eq!(reg_hits.load(Ordering::SeqCst), 0, "账本模型亦零外发");
    let recorded_dir = builtin
        .last_memory_temp_dir_for_test
        .lock()
        .unwrap()
        .clone()
        .expect("必须已创建过临时目录");
    assert!(
        !recorded_dir.exists(),
        "config_changed 中止后临时库必须清理干净"
    );

    builtin.shutdown();
}

#[test]
fn round4_m4_camera_capture_invalidates_frame_on_mid_capture_policy_or_device_change() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 1) 只要指标不要图（include_image=false, describe=false）：
    //    抓拍期间通过 vision_save 关闭摄像头授权（或 A->B->A 切走又切回，推进 config_epoch）-> 必须 409 config_changed
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.voice_cameras.usb_enabled = true;
        s.builtin_vision.voice_cameras.usb_device_id = "usb-ext-1".into();
        s.builtin_vision.voice_cameras.lan_enabled = false;
        Ok(())
    })
    .unwrap();
    builtin
        .camera_runtime
        .refresh_policy_cache(&builtin.settings_file(), &builtin.settings().builtin_vision);

    let builtin_for_capture = builtin.clone();
    let scenario = Arc::new(std::sync::atomic::AtomicUsize::new(1));
    let scenario_cap = scenario.clone();
    *builtin.camera_test_overrides.lock().unwrap() = Some(TestCameraOverrides {
        permission_status: Arc::new(|| CameraPermission::Authorized),
        request_permission: Arc::new(|| panic!("绝不弹窗")),
        list_devices: Arc::new(|| {
            Ok(vec![
                LocalCameraDevice {
                    id: "usb-ext-1".into(),
                    name: "USB Cam 1".into(),
                    kind: CameraDeviceKind::ExternalUsb,
                    transport_detail: Some("usb".into()),
                },
                LocalCameraDevice {
                    id: "usb-ext-2".into(),
                    name: "USB Cam 2".into(),
                    kind: CameraDeviceKind::ExternalUsb,
                    transport_detail: Some("usb".into()),
                },
            ])
        }),
        capture_jpeg: Arc::new(move |_, _, _, _| {
            match scenario_cap.load(Ordering::Acquire) {
                1 => {
                    // 场景 1：仅要指标；抓拍途中关掉 USB 再打开同设备（ABA 切换，仅靠比对值会被骗过，必须靠 config_epoch 拦截）
                    builtin_for_capture
                        .vision_save(&json!({"voice_cameras": {"usb_enabled": false}}))
                        .unwrap();
                    builtin_for_capture
                        .vision_save(&json!({"voice_cameras": {"usb_enabled": true}}))
                        .unwrap();
                }
                2 => {
                    // 场景 2：include_image=true；抓拍途中把摄像头换成 usb-ext-2（模拟切换外置摄像头并刷新策略/代次）
                    moss_voice::settings::update_voice(&builtin_for_capture.settings_file(), |s| {
                        s.builtin_vision.voice_cameras.usb_device_id = "usb-ext-2".into();
                        Ok(())
                    })
                    .unwrap();
                    builtin_for_capture.camera_runtime.refresh_policy_cache(
                        &builtin_for_capture.settings_file(),
                        &builtin_for_capture.settings().builtin_vision,
                    );
                    builtin_for_capture.camera_runtime.bump_config_epoch();
                }
                3 => {
                    // 场景 3：describe=true；抓拍途中通过 vision_save 关闭摄像头授权
                    builtin_for_capture
                        .vision_save(&json!({"voice_cameras": {"usb_enabled": false}}))
                        .unwrap();
                }
                _ => {}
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

    // 场景 1：仅指标（include_image=false, describe=false），抓拍途中发生 ABA 变更 -> 必须 409 config_changed
    let res1 = blocking_client()
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"source": "usb", "include_image": false, "describe": false}))
        .send()
        .unwrap();
    let status1 = res1.status();
    let body1: Value = res1.json().unwrap();
    assert_eq!(
        status1, 409,
        "M4(场景1 仅指标 ABA 变更)：抓拍后必须校验 config_epoch 与授权，不能放行 200：{body1}"
    );
    assert_eq!(body1["error"], "config_changed");

    // 场景 2：include_image=true，抓拍途中换摄像头 -> 必须 409 config_changed 且绝不返回照片
    scenario.store(2, Ordering::Release);
    builtin.grant_debug_camera_view().unwrap();
    let res2 = blocking_client()
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"source": "usb", "include_image": true, "describe": false}))
        .send()
        .unwrap();
    let status2 = res2.status();
    let body2: Value = res2.json().unwrap();
    assert_eq!(
        status2, 409,
        "M4(场景2 换摄像头)：include_image=true 必须作废并返回 409：{body2}"
    );
    assert_eq!(body2["error"], "config_changed");
    assert!(
        body2.get("image").is_none(),
        "M4(场景2)：作废响应绝不能包含照片：{body2}"
    );

    // 场景 3：describe=true，抓拍途中关闭摄像头授权 -> 必须 409 config_changed 且 0 次识图模型外发
    let (vision_url, vision_hits) = spawn_fake_openai_server(
        "200 OK",
        "application/json",
        json!({"choices": [{"message": {"content": "木块"}, "finish_reason": "stop"}]}).to_string(),
        Duration::from_millis(200),
    );
    super::registry_bridge::test_bind_quick_slot(
        &host,
        ModelSlotKind::VoiceVision,
        ProviderProtocolFamily::LocalGateway,
        &vision_url,
        Some("sk-vis-m4"),
        "vis-m4",
        SlotExtras::default(),
    );
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_vision.source = Some(moss_voice::settings::VisionSource::Dedicated);
        s.builtin_vision.voice_cameras.usb_enabled = true;
        s.builtin_vision.voice_cameras.usb_device_id = "usb-ext-1".into();
        Ok(())
    })
    .unwrap();
    builtin
        .camera_runtime
        .refresh_policy_cache(&builtin.settings_file(), &builtin.settings().builtin_vision);
    scenario.store(3, Ordering::Release);
    builtin.grant_debug_camera_view().unwrap();
    let res3 = blocking_client()
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"source": "usb", "describe": true, "accept_cost": true}))
        .send()
        .unwrap();
    let status3 = res3.status();
    let body3: Value = res3.json().unwrap();
    assert_eq!(
        status3, 409,
        "M4(场景3 抓拍途中关摄像头)：送识图模型前必须复核并返 409：{body3}"
    );
    assert_eq!(body3["error"], "config_changed");
    assert_eq!(builtin.debug_camera_view_grant_status()["granted"], false);
    assert_eq!(
        builtin.read_debug_quota_snapshot_for_token(&token).reserved,
        1
    );
    assert_eq!(
        vision_hits.load(Ordering::SeqCst),
        0,
        "M4(场景3)：摄像头授权关闭后绝不能把照片送给识图模型"
    );

    // 场景 4：describe=true & include_image=true，识图模型推理期间（返回前）用户关掉摄像头授权 -> 返回前复核必须返 409 且不回传照片
    builtin
        .vision_save(&json!({"voice_cameras": {"usb_enabled": true}}))
        .unwrap();
    scenario.store(4, Ordering::Release);
    builtin.grant_debug_camera_view().unwrap();
    let builtin_mid_vision = builtin.clone();
    let vision_hits_before4 = vision_hits.load(Ordering::SeqCst);
    let revoker = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while vision_hits.load(Ordering::SeqCst) == vision_hits_before4
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        builtin_mid_vision
            .vision_save(&json!({"voice_cameras": {"usb_enabled": false}}))
            .unwrap();
    });
    let res4 = blocking_client()
        .post(format!("{base}/debug/v1/camera/capture"))
        .header("Authorization", format!("Bearer {token}"))
        .json(
            &json!({"source": "usb", "include_image": true, "describe": true, "accept_cost": true}),
        )
        .send()
        .unwrap();
    revoker.join().unwrap();
    let status4 = res4.status();
    let body4: Value = res4.json().unwrap();
    assert_eq!(
        status4, 409,
        "M4(场景4 返回前关摄像头)：识图期间撤销摄像头授权后，返回前复核必须返 409 不回传照片：{body4}"
    );
    assert_eq!(body4["error"], "config_changed");
    assert!(
        body4.get("image").is_none(),
        "M4(场景4)：返回前作废绝不能回传照片：{body4}"
    );

    builtin.shutdown();
}
