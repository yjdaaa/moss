use super::*;

#[test]
fn voice_snapshot_reuses_active_desktop_stream_waits_for_fresh_frame_and_keeps_stream_alive() {
    let jpeg_old = make_solid_jpeg(32, 24, [240, 20, 20]);
    let jpeg_new = make_solid_jpeg(48, 36, [20, 210, 60]);
    let jpeg_after = make_solid_jpeg(48, 36, [30, 80, 240]);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let cam_port = listener.local_addr().unwrap().port();
    let connections = Arc::new(AtomicUsize::new(0));
    let allow_frame_2 = Arc::new(AtomicBool::new(false));
    let allow_frame_3 = Arc::new(AtomicBool::new(false));
    let stop_upstream = Arc::new(AtomicBool::new(false));

    let conns_bg = Arc::clone(&connections);
    let gate2_bg = Arc::clone(&allow_frame_2);
    let gate3_bg = Arc::clone(&allow_frame_3);
    let stop_bg = Arc::clone(&stop_upstream);
    let j_old = jpeg_old.clone();
    let j_new = jpeg_new.clone();
    let j_after = jpeg_after.clone();
    let upstream_thread = std::thread::spawn(move || {
        if let Ok((mut sock, _)) = listener.accept() {
            conns_bg.fetch_add(1, Ordering::AcqRel);
            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
            let mut req_buf = [0u8; 2048];
            let _ = sock.read(&mut req_buf);
            let _ = sock.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\nConnection: close\r\n\r\n",
            );
            let send_part = |s: &mut TcpStream, bytes: &[u8]| -> bool {
                let head = format!(
                    "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                    bytes.len()
                );
                s.write_all(head.as_bytes()).is_ok()
                    && s.write_all(bytes).is_ok()
                    && s.write_all(b"\r\n").is_ok()
                    && s.flush().is_ok()
            };

            // 1) 首帧（语音开口前的旧画面）
            if !send_part(&mut sock, &j_old) {
                return;
            }
            while !gate2_bg.load(Ordering::Acquire) && !stop_bg.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
            }
            if stop_bg.load(Ordering::Acquire) || !send_part(&mut sock, &j_new) {
                return;
            }
            while !gate3_bg.load(Ordering::Acquire) && !stop_bg.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
            }
            if !stop_bg.load(Ordering::Acquire) {
                let _ = send_part(&mut sock, &j_after);
            }
            while !stop_bg.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    });

    let temp = tempfile::tempdir().unwrap();
    let (service, desktop_token) = service_with_camera_env(
        &temp,
        CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![cam_port],
        },
    );
    let api_port = spawn_api_http_server(Arc::clone(&service));

    let (st, save) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": format!("http://127.0.0.1:{cam_port}/stream"),
            "credentials": { "action": "clear" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{save}");
    let rev = save["result"]["revision"].as_u64().unwrap();
    let (st, sess) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/session",
        &serde_json::json!({ "expected_revision": rev, "share_lan": false }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{sess}");
    let sid = sess["result"]["session_id"].as_str().unwrap().to_owned();

    // 桌面端建立实时预览流并收到第 1 帧（seq == 1）
    let mut desk_stream = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
    desk_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let body = format!("{{\"session_id\":\"{sid}\"}}");
    let req = format!(
        "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    desk_stream.write_all(req.as_bytes()).unwrap();
    let (h, mut carry) = read_http_head_and_carry(&mut desk_stream);
    assert_eq!(http_status_from_head(&h), 200, "{h}");
    let first_desk = read_binary_jpeg_frame(&mut desk_stream, &mut carry).unwrap();
    assert_eq!(first_desk, jpeg_old);

    let (gen_before, seq_before) = service
        .camera_mjpeg_hub()
        .active_generation_and_seq()
        .expect("desktop stream must be active");
    assert_eq!(seq_before, 1);
    assert_eq!(connections.load(Ordering::Acquire), 1);

    // 发起语音单帧抓拍：在新帧到达前绝不能立即返回旧缓存帧 jpeg_old
    let snap_done = Arc::new(AtomicBool::new(false));
    let snap_done_bg = Arc::clone(&snap_done);
    let svc_snap = Arc::clone(&service);
    let snap_thread = std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let res = svc_snap.voice_camera_mjpeg_snapshot(Duration::from_secs(3), &cancel);
        snap_done_bg.store(true, Ordering::Release);
        res
    });

    std::thread::sleep(Duration::from_millis(70));
    assert!(
        !snap_done.load(Ordering::Acquire),
        "voice_camera_mjpeg_snapshot must wait for a fresh frame after invocation instead of returning cached frame"
    );
    assert_eq!(
        connections.load(Ordering::Acquire),
        1,
        "must reuse existing upstream without opening a second connection"
    );

    // 放行第 2 帧（48x36 新画面），语音抓拍立即拿到新帧且 seq > seq_before
    allow_frame_2.store(true, Ordering::Release);
    let got_snap = snap_thread
        .join()
        .unwrap()
        .expect("voice snapshot over active desktop stream must succeed");
    assert_eq!(got_snap.width, 48);
    assert_eq!(got_snap.height, 36);
    assert_eq!(got_snap.jpeg_bytes, jpeg_new);

    let (gen_after, seq_after) = service
        .camera_mjpeg_hub()
        .active_generation_and_seq()
        .expect("desktop stream must remain active after voice snapshot exits");
    assert_eq!(gen_after, gen_before);
    assert!(
        seq_after > seq_before,
        "expected seq_after ({seq_after}) > seq_before ({seq_before})"
    );
    assert_eq!(connections.load(Ordering::Acquire), 1);

    // 上游暂时无后续新帧时，短预算抓拍返回 Timeout，且绝不关闭桌面预览流
    let cancel_no = AtomicBool::new(false);
    let timeout_err = service
        .voice_camera_mjpeg_snapshot(Duration::from_millis(90), &cancel_no)
        .expect_err("stalled next frame must return Timeout");
    assert_eq!(timeout_err, crate::VoiceCameraError::Timeout);
    assert_eq!(
        service.camera_mjpeg_hub().active_generation_and_seq(),
        Some((gen_before, seq_after))
    );

    // 若磁盘配置版本已偏离当前活跃流（不同配置），返回 Busy 且绝不踢掉桌面流
    laser_runtime::settings_store::update(
        &laser_runtime::settings_store::settings_path(temp.path()),
        |root| {
            root.insert(
                crate::camera::CAMERA_MJPEG_SETTINGS_KEY.to_owned(),
                serde_json::json!({
                    "version": 1,
                    "revision": rev + 1,
                    "url": format!("http://127.0.0.1:{cam_port}/stream"),
                    "auth": "none"
                }),
            );
            Ok(())
        },
    )
    .unwrap();
    let busy_err = service
        .voice_camera_mjpeg_snapshot(Duration::from_secs(1), &cancel_no)
        .expect_err("mismatched config revision while streaming must return Busy");
    assert_eq!(busy_err, crate::VoiceCameraError::Busy);

    // 放行第 3 帧，确认桌面流全程存活并继续正常收帧
    allow_frame_3.store(true, Ordering::Release);
    let next_desk = read_binary_jpeg_frame(&mut desk_stream, &mut carry).unwrap();
    assert!(next_desk == jpeg_new || next_desk == jpeg_after);
    assert_eq!(connections.load(Ordering::Acquire), 1);

    stop_upstream.store(true, Ordering::Release);
    service.stop_camera_mjpeg_streams();
    drop(desk_stream);
    let _ = upstream_thread.join();
}

#[test]
fn voice_snapshot_when_idle_disconnects_immediately_after_one_frame_and_releases_slot() {
    let snap_jpeg = make_solid_jpeg(64, 40, [40, 170, 220]);
    let desk_jpeg = make_solid_jpeg(32, 32, [210, 120, 40]);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let cam_port = listener.local_addr().unwrap().port();
    let connections = Arc::new(AtomicUsize::new(0));
    let first_conn_frames_sent = Arc::new(AtomicUsize::new(0));
    let first_conn_peer_closed = Arc::new(AtomicBool::new(false));
    let stop_upstream = Arc::new(AtomicBool::new(false));

    let conns_bg = Arc::clone(&connections);
    let first_frames_bg = Arc::clone(&first_conn_frames_sent);
    let first_closed_bg = Arc::clone(&first_conn_peer_closed);
    let stop_bg = Arc::clone(&stop_upstream);
    let j_snap = snap_jpeg.clone();
    let j_desk = desk_jpeg.clone();
    let upstream_thread = std::thread::spawn(move || {
        let _ = listener.set_nonblocking(true);
        while !stop_bg.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut sock, _)) => {
                    let conn_no = conns_bg.fetch_add(1, Ordering::AcqRel) + 1;
                    let _ = sock.set_nonblocking(false);
                    let _ = sock.set_read_timeout(Some(Duration::from_millis(500)));
                    let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
                    let mut req_buf = [0u8; 2048];
                    let _ = sock.read(&mut req_buf);
                    let _ = sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=snap\r\nConnection: close\r\n\r\n",
                    );
                    if conn_no == 1 {
                        // 第 1 条连接（空闲语音抓拍）：送出第 1 帧后监测对端立刻主动断连，绝不继续拉第 2 帧
                        let part = format!(
                            "--snap\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                            j_snap.len()
                        );
                        if sock.write_all(part.as_bytes()).is_ok()
                            && sock.write_all(&j_snap).is_ok()
                            && sock.write_all(b"\r\n").is_ok()
                            && sock.flush().is_ok()
                        {
                            first_frames_bg.fetch_add(1, Ordering::AcqRel);
                        }
                        let mut eof_buf = [0u8; 64];
                        let wait_close = Instant::now();
                        while wait_close.elapsed() < Duration::from_secs(2) {
                            match sock.read(&mut eof_buf) {
                                Ok(0) => {
                                    first_closed_bg.store(true, Ordering::Release);
                                    break;
                                }
                                Ok(_) => continue,
                                Err(e)
                                    if e.kind() == std::io::ErrorKind::WouldBlock
                                        || e.kind() == std::io::ErrorKind::TimedOut =>
                                {
                                    continue;
                                }
                                Err(_) => {
                                    first_closed_bg.store(true, Ordering::Release);
                                    break;
                                }
                            }
                        }
                    } else {
                        // 第 2 条连接（后续桌面正常开流）
                        while !stop_bg.load(Ordering::Acquire) {
                            let part = format!(
                                "--snap\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                                j_desk.len()
                            );
                            if sock.write_all(part.as_bytes()).is_err()
                                || sock.write_all(&j_desk).is_err()
                                || sock.write_all(b"\r\n").is_err()
                                || sock.flush().is_err()
                            {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(35));
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let temp = tempfile::tempdir().unwrap();
    let trace_dir = temp.path().join("trace");
    laser_runtime::settings_store::update(
        &laser_runtime::settings_store::settings_path(temp.path()),
        |root| {
            root.insert(
                "process_trace_enabled".to_owned(),
                serde_json::Value::Bool(true),
            );
            root.insert(
                "process_trace_dir".to_owned(),
                serde_json::Value::String(trace_dir.to_string_lossy().into_owned()),
            );
            Ok(())
        },
    )
    .unwrap();
    let (service, desktop_token) = service_with_camera_env(
        &temp,
        CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![cam_port],
        },
    );
    assert!(service.is_process_trace_enabled());
    let api_port = spawn_api_http_server(Arc::clone(&service));

    let (st, save) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": format!("http://127.0.0.1:{cam_port}/stream"),
            "credentials": { "action": "clear" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{save}");
    let rev = save["result"]["revision"].as_u64().unwrap();
    let ready_status = service.voice_camera_mjpeg_status();
    assert!(ready_status.configured && ready_status.ready);

    // 空闲抓拍 1 帧：返回后单活位已立即释放，且上游第 1 条连接立刻断开
    let cancel = AtomicBool::new(false);
    let frame = service
        .voice_camera_mjpeg_snapshot(Duration::from_secs(3), &cancel)
        .expect("idle voice snapshot must succeed");
    assert_eq!(frame.width, 64);
    assert_eq!(frame.height, 40);
    assert_eq!(frame.jpeg_bytes, snap_jpeg);
    assert!(
        !service.camera_mjpeg_hub().has_active_upstream(),
        "single-active slot must be released immediately after 1-frame snapshot"
    );

    let close_wait = Instant::now();
    while !first_conn_peer_closed.load(Ordering::Acquire) {
        assert!(
            close_wait.elapsed() < Duration::from_secs(1),
            "upstream TCP connection must close immediately after first frame"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(first_conn_frames_sent.load(Ordering::Acquire), 1);
    assert_eq!(connections.load(Ordering::Acquire), 1);

    // 确认语音抓拍全程纯内存，未向 ProcessTrace 目录落盘任何 JPEG 或摄像头地址
    if trace_dir.exists() {
        let mut stack = vec![trace_dir];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let p = entry.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    let name = p
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .to_ascii_lowercase();
                    assert!(
                        !name.ends_with(".jpg") && !name.ends_with(".jpeg"),
                        "voice snapshot must never write JPEG to disk: {}",
                        p.display()
                    );
                }
            }
        }
    }

    // 随后桌面端可立即正常建立实时预览流
    let (st, sess) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/session",
        &serde_json::json!({ "expected_revision": rev, "share_lan": false }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{sess}");
    let sid = sess["result"]["session_id"].as_str().unwrap();
    let mut desk_stream = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
    desk_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let body = format!("{{\"session_id\":\"{sid}\"}}");
    let req = format!(
        "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    desk_stream.write_all(req.as_bytes()).unwrap();
    let (h, mut carry) = read_http_head_and_carry(&mut desk_stream);
    assert_eq!(http_status_from_head(&h), 200, "{h}");
    let got_desk = read_binary_jpeg_frame(&mut desk_stream, &mut carry).unwrap();
    assert_eq!(got_desk, desk_jpeg);
    assert_eq!(connections.load(Ordering::Acquire), 2);

    stop_upstream.store(true, Ordering::Release);
    service.stop_camera_mjpeg_streams();
    drop(desk_stream);
    let _ = upstream_thread.join();
}

#[test]
fn voice_snapshot_cancellation_preserves_desktop_and_lan_and_desktop_preempts_idle_snapshot() {
    // 场景 A：桌面 + 手机正在观看时，语音抓拍等待下一帧途中 cancel 置位 -> 立即返回 Cancelled 且绝不踢桌面或手机
    {
        let frame_1 = make_solid_jpeg(24, 24, [200, 60, 60]);
        let frame_2 = make_solid_jpeg(24, 24, [60, 200, 80]);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let cam_port = listener.local_addr().unwrap().port();
        let release_more = Arc::new(AtomicBool::new(false));
        let stop_cam = Arc::new(AtomicBool::new(false));
        let conns = Arc::new(AtomicUsize::new(0));

        let rel_bg = Arc::clone(&release_more);
        let stop_bg = Arc::clone(&stop_cam);
        let conns_bg = Arc::clone(&conns);
        let f1 = frame_1.clone();
        let f2 = frame_2.clone();
        let cam_th = std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                conns_bg.fetch_add(1, Ordering::AcqRel);
                let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
                let mut req_buf = [0u8; 2048];
                let _ = sock.read(&mut req_buf);
                let _ = sock.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=f\r\nConnection: close\r\n\r\n",
                );
                let head1 = format!(
                    "--f\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                    f1.len()
                );
                let _ = sock.write_all(head1.as_bytes());
                let _ = sock.write_all(&f1);
                let _ = sock.write_all(b"\r\n");
                let _ = sock.flush();

                while !rel_bg.load(Ordering::Acquire) && !stop_bg.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                while !stop_bg.load(Ordering::Acquire) {
                    let head2 = format!(
                        "--f\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                        f2.len()
                    );
                    if sock.write_all(head2.as_bytes()).is_err()
                        || sock.write_all(&f2).is_err()
                        || sock.write_all(b"\r\n").is_err()
                        || sock.flush().is_err()
                    {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(35));
                }
            }
        });

        let temp = tempfile::tempdir().unwrap();
        let (service, desktop_token) = service_with_camera_env(
            &temp,
            CameraNetworkPolicy::TestLoopback {
                allowed_ports: vec![cam_port],
            },
        );
        let api_port = spawn_api_http_server(Arc::clone(&service));
        let (st, save) = service.dispatch_json(
            "POST",
            "/api/camera/mjpeg/settings",
            &serde_json::json!({
                "action": "save",
                "expected_revision": 0,
                "url": format!("http://127.0.0.1:{cam_port}/stream"),
                "credentials": { "action": "clear" }
            }),
            DESKTOP,
        );
        assert_eq!(st, 200, "{save}");
        let rev = save["result"]["revision"].as_u64().unwrap();
        let (st, sess) = service.dispatch_json(
            "POST",
            "/api/camera/mjpeg/session",
            &serde_json::json!({ "expected_revision": rev, "share_lan": true }),
            DESKTOP,
        );
        assert_eq!(st, 200, "{sess}");
        let sid = sess["result"]["session_id"].as_str().unwrap().to_owned();

        let mut desk_stream = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
        desk_stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let body = format!("{{\"session_id\":\"{sid}\"}}");
        let req = format!(
            "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        desk_stream.write_all(req.as_bytes()).unwrap();
        let (dh, mut dcarry) = read_http_head_and_carry(&mut desk_stream);
        assert_eq!(http_status_from_head(&dh), 200);
        assert_eq!(
            read_binary_jpeg_frame(&mut desk_stream, &mut dcarry).unwrap(),
            frame_1
        );

        // 已配对手机同时接入旁观
        let auth = service.auth.as_ref().unwrap();
        let ch = auth.issue_code(crate::unix_seconds()).unwrap();
        let (phone_tok, _) = auth
            .pair("192.168.1.95", &ch.code, crate::unix_seconds())
            .unwrap();
        let raw_get = format!(
            "GET /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 192.168.1.50:{api_port}\r\nAuthorization: Bearer {phone_tok}\r\nConnection: close\r\n\r\n"
        );
        let lan_plan = match service.try_prepare_camera_stream(raw_get.as_bytes(), false) {
            Some(Ok(plan)) => plan,
            _ => panic!("expected paired phone plan"),
        };
        let phone_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut phone_client =
            TcpStream::connect(("127.0.0.1", phone_listener.local_addr().unwrap().port())).unwrap();
        phone_client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (mut phone_srv, _) = phone_listener.accept().unwrap();
        let svc_phone = Arc::clone(&service);
        let phone_th =
            std::thread::spawn(move || svc_phone.run_camera_stream(&mut phone_srv, lan_plan));
        let (ph_head, mut ph_carry) = read_http_head_and_carry(&mut phone_client);
        assert_eq!(http_status_from_head(&ph_head), 200);
        assert_eq!(
            read_binary_jpeg_frame(&mut phone_client, &mut ph_carry).unwrap(),
            frame_1
        );

        // 语音抓拍进入新帧等待，随后置位 cancel -> 必须立刻返回 Cancelled
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        let svc_snap = Arc::clone(&service);
        let snap_th = std::thread::spawn(move || {
            svc_snap.voice_camera_mjpeg_snapshot(Duration::from_secs(3), &cancel_bg)
        });
        std::thread::sleep(Duration::from_millis(45));
        let cancel_at = Instant::now();
        cancel.store(true, Ordering::Release);
        let snap_err = snap_th
            .join()
            .unwrap()
            .expect_err("cancelled voice snapshot must return Err");
        assert_eq!(snap_err, crate::VoiceCameraError::Cancelled);
        assert!(
            cancel_at.elapsed() < Duration::from_millis(500),
            "cancellation should return promptly"
        );

        // 放行新帧，确认桌面与手机旁观均未被踢断、照常收新帧
        release_more.store(true, Ordering::Release);
        assert_eq!(
            read_binary_jpeg_frame(&mut desk_stream, &mut dcarry).unwrap(),
            frame_2
        );
        assert_eq!(
            read_binary_jpeg_frame(&mut phone_client, &mut ph_carry).unwrap(),
            frame_2
        );
        assert_eq!(conns.load(Ordering::Acquire), 1);

        stop_cam.store(true, Ordering::Release);
        service.stop_camera_mjpeg_streams();
        drop(desk_stream);
        let _ = phone_th.join();
        let _ = cam_th.join();
    }

    // 场景 B：空闲语音抓拍正在等待首帧时，桌面端主动发起开流 -> 立即抢占语音抓拍（返回 Preempted）并成功打开桌面流
    {
        let desk_frame = make_solid_jpeg(28, 20, [90, 180, 240]);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let cam_port = listener.local_addr().unwrap().port();
        let snap_connected = Arc::new(AtomicBool::new(false));
        let stop_cam = Arc::new(AtomicBool::new(false));
        let conns = Arc::new(AtomicUsize::new(0));

        let snap_conn_bg = Arc::clone(&snap_connected);
        let stop_bg = Arc::clone(&stop_cam);
        let conns_bg = Arc::clone(&conns);
        let df = desk_frame.clone();
        let cam_th = std::thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            while !stop_bg.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut sock, _)) => {
                        let no = conns_bg.fetch_add(1, Ordering::AcqRel) + 1;
                        let _ = sock.set_nonblocking(false);
                        let _ = sock.set_read_timeout(Some(Duration::from_millis(300)));
                        let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
                        let mut req_buf = [0u8; 2048];
                        let _ = sock.read(&mut req_buf);
                        let _ = sock.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=p\r\nConnection: close\r\n\r\n",
                        );
                        let _ = sock.flush();
                        if no == 1 {
                            // 第 1 条连接（空闲语音抓拍）：发完响应头后故意停住不发首帧，等桌面抢占关闭连接
                            snap_conn_bg.store(true, Ordering::Release);
                            let mut probe = [0u8; 32];
                            let t0 = Instant::now();
                            while !stop_bg.load(Ordering::Acquire)
                                && t0.elapsed() < Duration::from_secs(3)
                            {
                                match sock.read(&mut probe) {
                                    Ok(0) => break,
                                    Ok(_) => continue,
                                    Err(e)
                                        if e.kind() == std::io::ErrorKind::WouldBlock
                                            || e.kind() == std::io::ErrorKind::TimedOut =>
                                    {
                                        continue;
                                    }
                                    Err(_) => break,
                                }
                            }
                        } else {
                            // 第 2 条连接（抢占后的桌面实时流）：立即正常推帧
                            while !stop_bg.load(Ordering::Acquire) {
                                let part = format!(
                                    "--p\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                                    df.len()
                                );
                                if sock.write_all(part.as_bytes()).is_err()
                                    || sock.write_all(&df).is_err()
                                    || sock.write_all(b"\r\n").is_err()
                                    || sock.flush().is_err()
                                {
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(30));
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let temp = tempfile::tempdir().unwrap();
        let (service, desktop_token) = service_with_camera_env(
            &temp,
            CameraNetworkPolicy::TestLoopback {
                allowed_ports: vec![cam_port],
            },
        );
        let api_port = spawn_api_http_server(Arc::clone(&service));
        let (st, save) = service.dispatch_json(
            "POST",
            "/api/camera/mjpeg/settings",
            &serde_json::json!({
                "action": "save",
                "expected_revision": 0,
                "url": format!("http://127.0.0.1:{cam_port}/stream"),
                "credentials": { "action": "clear" }
            }),
            DESKTOP,
        );
        assert_eq!(st, 200, "{save}");
        let rev = save["result"]["revision"].as_u64().unwrap();

        let svc_snap = Arc::clone(&service);
        let snap_th = std::thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            svc_snap.voice_camera_mjpeg_snapshot(Duration::from_secs(5), &cancel)
        });

        let wait_conn = Instant::now();
        while !snap_connected.load(Ordering::Acquire) {
            assert!(wait_conn.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            service.camera_mjpeg_hub().active_owner(),
            Some(moss_lan_camera::test_fixtures::StreamOwner::VoiceSnapshot)
        );

        // 桌面主动发起开流抢占
        let (st, sess) = service.dispatch_json(
            "POST",
            "/api/camera/mjpeg/session",
            &serde_json::json!({ "expected_revision": rev, "share_lan": false }),
            DESKTOP,
        );
        assert_eq!(st, 200, "{sess}");
        let sid = sess["result"]["session_id"].as_str().unwrap();
        let mut desk_stream = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
        desk_stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let body = format!("{{\"session_id\":\"{sid}\"}}");
        let req = format!(
            "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        desk_stream.write_all(req.as_bytes()).unwrap();

        let preempt_err = snap_th
            .join()
            .unwrap()
            .expect_err("preempted voice snapshot must fail");
        assert_eq!(preempt_err, crate::VoiceCameraError::Preempted);

        let (dh, mut dcarry) = read_http_head_and_carry(&mut desk_stream);
        assert_eq!(http_status_from_head(&dh), 200, "{dh}");
        assert_eq!(
            read_binary_jpeg_frame(&mut desk_stream, &mut dcarry).unwrap(),
            desk_frame
        );
        assert_eq!(
            service.camera_mjpeg_hub().active_owner(),
            Some(moss_lan_camera::test_fixtures::StreamOwner::DesktopPreview)
        );

        stop_cam.store(true, Ordering::Release);
        service.stop_camera_mjpeg_streams();
        drop(desk_stream);
        let _ = cam_th.join();
    }
}

#[test]
fn voice_snapshot_and_status_fail_closed_without_leaking_url_ip_or_credentials() {
    warm_macos_ssl_policy_bundle_lookup();
    fn assert_no_sensitive_leak(text: &str) {
        for forbidden in [
            "127.0.0.1",
            "192.168.1.77",
            "secret_cam_admin",
            "SuperSecretPass!99",
            "SECRET_UPSTREAM_BODY_TOKEN",
            "/stream",
            "http://",
            "https://",
        ] {
            assert!(
                !text.contains(forbidden),
                "sensitive token `{forbidden}` leaked in `{text}`"
            );
        }
    }

    let cancel = AtomicBool::new(false);

    // 1) 未配置：status configured=false, ready=false, snapshot=NotConfigured
    let temp = tempfile::tempdir().unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
    let cert_der = rustls::pki_types::CertificateDer::from(cert.cert.der().to_vec());
    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(
        rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()),
    );
    let crypto = Arc::new(rustls::crypto::ring::default_provider());
    let server_cfg = Arc::new(
        rustls::ServerConfig::builder_with_provider(crypto)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert_der], key_der)
            .unwrap(),
    );
    let tls_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let tls_port = tls_listener.local_addr().unwrap().port();
    let tls_accepts = Arc::new(AtomicUsize::new(0));
    let saw_http_request = Arc::new(AtomicBool::new(false));
    let stop_tls = Arc::new(AtomicBool::new(false));

    let tls_accepts_bg = Arc::clone(&tls_accepts);
    let saw_req_bg = Arc::clone(&saw_http_request);
    let stop_tls_bg = Arc::clone(&stop_tls);
    let tls_thread = std::thread::spawn(move || {
        let _ = tls_listener.set_nonblocking(true);
        while !stop_tls_bg.load(Ordering::Acquire) {
            match tls_listener.accept() {
                Ok((sock, _)) => {
                    tls_accepts_bg.fetch_add(1, Ordering::AcqRel);
                    let _ = sock.set_nonblocking(false);
                    let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
                    if let Ok(conn) = rustls::ServerConnection::new(Arc::clone(&server_cfg)) {
                        let mut tls = rustls::StreamOwned::new(conn, sock);
                        let mut buf = [0u8; 1024];
                        if let Ok(n) = tls.read(&mut buf)
                            && n > 0
                        {
                            saw_req_bg.store(true, Ordering::Release);
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let auth_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let auth_port = auth_listener.local_addr().unwrap().port();
    let auth_srv = std::thread::spawn(move || {
        if let Ok((mut s, _)) = auth_listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            let _ = s.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nContent-Length: 38\r\nConnection: close\r\n\r\nSECRET_UPSTREAM_BODY_TOKEN @ 127.0.0.1",
            );
        }
    });

    let big_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let big_port = big_listener.local_addr().unwrap().port();
    let big_srv = std::thread::spawn(move || {
        if let Ok((mut s, _)) = big_listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            let _ = s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=b\r\n\r\n--b\r\nContent-Type: image/jpeg\r\nContent-Length: 2097153\r\n\r\n",
            );
        }
    });

    let (service, _) = service_with_camera_env(
        &temp,
        CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![tls_port, auth_port, big_port],
        },
    );

    let st_unconf = service.voice_camera_mjpeg_status();
    assert!(!st_unconf.configured);
    assert!(!st_unconf.ready);
    assert_no_sensitive_leak(st_unconf.reason.as_deref().unwrap());
    let err_unconf = service
        .voice_camera_mjpeg_snapshot(Duration::from_secs(2), &cancel)
        .unwrap_err();
    assert_eq!(err_unconf, crate::VoiceCameraError::NotConfigured);
    assert_no_sensitive_leak(&err_unconf.to_string());
    assert_no_sensitive_leak(&format!("{err_unconf:?}"));

    // 2) 保存 HTTPS + Basic Auth：随后测试凭据损坏与凭据缺失（fail-closed，0 次连上游，绝不降级匿名）
    let https_url = format!("https://127.0.0.1:{tls_port}/stream");
    let (st, saved) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": https_url,
            "credentials": {
                "action": "set",
                "username": "secret_cam_admin",
                "password": "SuperSecretPass!99"
            }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{saved}");
    let st_ready = service.voice_camera_mjpeg_status();
    assert!(st_ready.configured && st_ready.ready && st_ready.reason.is_none());

    // 2a) 损坏 secret JSON
    let valid_secret_backup = {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        let old = db
            .get_secret(crate::camera::CAMERA_MJPEG_SECRET_KEY)
            .unwrap()
            .unwrap();
        db.set_secret(
            crate::camera::CAMERA_MJPEG_SECRET_KEY,
            "{corrupt-json:SuperSecretPass!99",
            1.0,
        )
        .unwrap();
        old
    };
    let st_corrupt = service.voice_camera_mjpeg_status();
    assert!(st_corrupt.configured);
    assert!(!st_corrupt.ready);
    assert_no_sensitive_leak(st_corrupt.reason.as_deref().unwrap());
    let err_corrupt = service
        .voice_camera_mjpeg_snapshot(Duration::from_secs(2), &cancel)
        .unwrap_err();
    assert_eq!(err_corrupt, crate::VoiceCameraError::InvalidConfig);
    assert_no_sensitive_leak(&err_corrupt.to_string());
    assert_eq!(
        tls_accepts.load(Ordering::Acquire),
        0,
        "corrupted credentials must fail-closed before connecting"
    );

    // 2b) 删除 secret（拒绝降级匿名）
    {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        db.delete_secret(crate::camera::CAMERA_MJPEG_SECRET_KEY)
            .unwrap();
    }
    let err_missing = service
        .voice_camera_mjpeg_snapshot(Duration::from_secs(2), &cancel)
        .unwrap_err();
    assert_eq!(err_missing, crate::VoiceCameraError::InvalidConfig);
    assert_eq!(tls_accepts.load(Ordering::Acquire), 0);

    // 3) 恢复有效凭据，连接自签 HTTPS 上游 -> TlsUntrusted 且绝不发出 Authorization 头
    {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        db.set_secret(
            crate::camera::CAMERA_MJPEG_SECRET_KEY,
            &valid_secret_backup,
            2.0,
        )
        .unwrap();
    }
    let err_tls = service
        .voice_camera_mjpeg_snapshot(Duration::from_secs(3), &cancel)
        .unwrap_err();
    assert_eq!(err_tls, crate::VoiceCameraError::TlsUntrusted);
    assert!(!saw_http_request.load(Ordering::Acquire));
    assert_no_sensitive_leak(&err_tls.to_string());
    assert_no_sensitive_leak(&format!("{err_tls:?}"));

    // 4) 上游 401 携带敏感正文 -> AuthFailed，绝不泄露上游正文或地址
    let rev = saved["result"]["revision"].as_u64().unwrap();
    let (st, save_auth) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": rev,
            "url": format!("http://127.0.0.1:{auth_port}/stream"),
            "credentials": { "action": "clear" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{save_auth}");
    let rev_auth = save_auth["result"]["revision"].as_u64().unwrap();
    let err_auth = service
        .voice_camera_mjpeg_snapshot(Duration::from_secs(3), &cancel)
        .unwrap_err();
    assert_eq!(err_auth, crate::VoiceCameraError::AuthFailed);
    assert_no_sensitive_leak(&err_auth.to_string());
    let _ = auth_srv.join();

    // 5) 单帧超 2 MiB -> FrameTooLarge
    let (st, save_big) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": rev_auth,
            "url": format!("http://127.0.0.1:{big_port}/stream"),
            "credentials": { "action": "clear" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{save_big}");
    let err_big = service
        .voice_camera_mjpeg_snapshot(Duration::from_secs(3), &cancel)
        .unwrap_err();
    assert_eq!(err_big, crate::VoiceCameraError::FrameTooLarge);
    assert_no_sensitive_leak(&err_big.to_string());
    let _ = big_srv.join();

    // 6) 网络切换后原保存的局域网 IP 不在当前直连子网白名单内 -> AddressBlocked 且不含 IP
    let temp_lan = tempfile::tempdir().unwrap();
    let (svc_home, _) = service_with_camera_env(
        &temp_lan,
        CameraNetworkPolicy::InjectedSubnets(vec![LocalLanSubnet {
            local_ip: Ipv4Addr::new(192, 168, 1, 50),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
        }]),
    );
    let (st, saved_lan) = svc_home.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": "http://192.168.1.77:81/stream",
            "credentials": { "action": "clear" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{saved_lan}");
    assert!(svc_home.voice_camera_mjpeg_status().ready);

    let (svc_switched, _) = service_with_camera_env(
        &temp_lan,
        CameraNetworkPolicy::InjectedSubnets(vec![LocalLanSubnet {
            local_ip: Ipv4Addr::new(10, 0, 0, 8),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
        }]),
    );
    let st_switched = svc_switched.voice_camera_mjpeg_status();
    assert!(st_switched.configured && !st_switched.ready);
    assert_no_sensitive_leak(st_switched.reason.as_deref().unwrap());
    let err_blocked = svc_switched
        .voice_camera_mjpeg_snapshot(Duration::from_secs(2), &cancel)
        .unwrap_err();
    assert_eq!(err_blocked, crate::VoiceCameraError::AddressBlocked);
    assert_no_sensitive_leak(&err_blocked.to_string());

    // 7) settings.json 中 camera_mjpeg 配置字段本身损坏时，status 同样返回 configured=true, ready=false, InvalidConfig
    laser_runtime::settings_store::update(
        &laser_runtime::settings_store::settings_path(temp_lan.path()),
        |root| {
            root.insert(
                crate::camera::CAMERA_MJPEG_SETTINGS_KEY.to_owned(),
                serde_json::json!({
                    "version": 99,
                    "revision": 5,
                    "url": "http://192.168.1.77:81/stream"
                }),
            );
            Ok(())
        },
    )
    .unwrap();
    let st_corrupt_cfg = svc_home.voice_camera_mjpeg_status();
    assert!(
        st_corrupt_cfg.configured && !st_corrupt_cfg.ready,
        "corrupted camera_mjpeg settings must report configured=true, ready=false: {st_corrupt_cfg:?}"
    );
    assert_eq!(
        st_corrupt_cfg.reason.as_deref(),
        Some(crate::VoiceCameraError::InvalidConfig.message_zh())
    );
    assert_no_sensitive_leak(st_corrupt_cfg.reason.as_deref().unwrap());

    stop_tls.store(true, Ordering::Release);
    let _ = tls_thread.join();
}

#[test]
fn voice_snapshot_never_enables_lan_sharing_and_blocks_paired_phone_snooping() {
    let jpeg = make_solid_jpeg(40, 30, [120, 200, 90]);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let cam_port = listener.local_addr().unwrap().port();
    let snap_in_flight = Arc::new(AtomicBool::new(false));
    let release_frame = Arc::new(AtomicBool::new(false));

    let in_flight_bg = Arc::clone(&snap_in_flight);
    let release_bg = Arc::clone(&release_frame);
    let j_bg = jpeg.clone();
    let cam_th = std::thread::spawn(move || {
        if let Ok((mut sock, _)) = listener.accept() {
            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf);
            let _ = sock.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=v\r\nConnection: close\r\n\r\n",
            );
            let _ = sock.flush();
            in_flight_bg.store(true, Ordering::Release);
            while !release_bg.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let part = format!(
                "--v\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                j_bg.len()
            );
            let _ = sock.write_all(part.as_bytes());
            let _ = sock.write_all(&j_bg);
            let _ = sock.write_all(b"\r\n");
            let _ = sock.flush();
        }
    });

    let temp = tempfile::tempdir().unwrap();
    let (service, _) = service_with_camera_env(
        &temp,
        CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![cam_port],
        },
    );
    let api_port = spawn_api_http_server(Arc::clone(&service));

    let (st, save) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": format!("http://127.0.0.1:{cam_port}/stream"),
            "credentials": { "action": "clear" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{save}");

    // 配对一台手机
    let auth = service.auth.as_ref().unwrap();
    let ch = auth.issue_code(crate::unix_seconds()).unwrap();
    let (paired_tok, _) = auth
        .pair("192.168.1.96", &ch.code, crate::unix_seconds())
        .unwrap();
    let raw_lan_get = format!(
        "GET /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 192.168.1.50:{api_port}\r\nAuthorization: Bearer {paired_tok}\r\nConnection: close\r\n\r\n"
    );

    let svc_snap = Arc::clone(&service);
    let snap_th = std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        svc_snap.voice_camera_mjpeg_snapshot(Duration::from_secs(3), &cancel)
    });

    let t0 = Instant::now();
    while !snap_in_flight.load(Ordering::Acquire) {
        assert!(t0.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        service.camera_mjpeg_hub().active_owner(),
        Some(moss_lan_camera::test_fixtures::StreamOwner::VoiceSnapshot)
    );
    assert!(
        !service.camera_mjpeg_hub().is_lan_sharing_active(),
        "VoiceSnapshot must never enable LAN sharing"
    );

    // 语音抓拍在途期间，已配对手机请求旁观必须被拒绝
    assert!(service.camera_mjpeg_hub().claim_lan_viewer().is_err());
    match service.try_prepare_camera_stream(raw_lan_get.as_bytes(), false) {
        Some(Err(resp)) => {
            let bytes = resp.into_bytes();
            let status = http_status_from_head(&String::from_utf8_lossy(&bytes));
            assert!(
                status == 409 || status == 403,
                "paired phone must be denied during VoiceSnapshot, got {status}"
            );
        }
        _ => panic!("paired phone must never obtain a stream plan from VoiceSnapshot"),
    }

    release_frame.store(true, Ordering::Release);
    let frame = snap_th.join().unwrap().unwrap();
    assert_eq!(frame.width, 40);
    assert_eq!(frame.height, 30);
    assert_eq!(frame.jpeg_bytes, jpeg);
    assert!(!service.camera_mjpeg_hub().is_lan_sharing_active());

    // 抓拍结束后手机请求同样被拒
    assert!(matches!(
        service.try_prepare_camera_stream(raw_lan_get.as_bytes(), false),
        Some(Err(_))
    ));
    let _ = cam_th.join();
}

fn make_checkerboard_jpeg(width: u32, height: u32, block: u32, blur_radius: i32) -> Vec<u8> {
    let base = RgbImage::from_fn(width, height, |x, y| {
        if ((x / block) + (y / block)).is_multiple_of(2) {
            Rgb([242, 242, 242])
        } else {
            Rgb([14, 14, 14])
        }
    });
    let img = if blur_radius <= 0 {
        base
    } else {
        RgbImage::from_fn(width, height, |x, y| {
            let mut sum = [0u32; 3];
            let mut cnt = 0u32;
            for dy in -blur_radius..=blur_radius {
                let ny = (y as i32 + dy).clamp(0, height as i32 - 1) as u32;
                for dx in -blur_radius..=blur_radius {
                    let nx = (x as i32 + dx).clamp(0, width as i32 - 1) as u32;
                    let p = base.get_pixel(nx, ny).0;
                    sum[0] += u32::from(p[0]);
                    sum[1] += u32::from(p[1]);
                    sum[2] += u32::from(p[2]);
                    cnt += 1;
                }
            }
            Rgb([
                (sum[0] / cnt) as u8,
                (sum[1] / cnt) as u8,
                (sum[2] / cnt) as u8,
            ])
        })
    };
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

#[test]
fn voice_snapshot_when_idle_burst_selects_sharpest_of_three_frames_and_disconnects_promptly() {
    let frame_blurry = make_checkerboard_jpeg(96, 72, 8, 6);
    let frame_sharpest = make_checkerboard_jpeg(96, 72, 8, 0);
    let frame_medium = make_checkerboard_jpeg(96, 72, 8, 2);
    let frame_after_burst = make_checkerboard_jpeg(96, 72, 4, 0);
    // 极暗噪点帧（mean_luma < 20，但高对比白点带来非零锐度）
    let frame_dark_noisy = {
        let img = RgbImage::from_fn(96, 72, |x, y| {
            if x.is_multiple_of(6) && y.is_multiple_of(6) {
                Rgb([250, 250, 250])
            } else {
                Rgb([2, 2, 2])
            }
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
        out.into_inner()
    };

    let (_, _, q_blurry) =
        moss_lan_camera::test_fixtures::decode_verify_jpeg_with_quality(&frame_blurry).unwrap();
    let (_, _, q_sharpest) =
        moss_lan_camera::test_fixtures::decode_verify_jpeg_with_quality(&frame_sharpest).unwrap();
    let (_, _, q_medium) =
        moss_lan_camera::test_fixtures::decode_verify_jpeg_with_quality(&frame_medium).unwrap();
    let (_, _, q_dark) =
        moss_lan_camera::test_fixtures::decode_verify_jpeg_with_quality(&frame_dark_noisy).unwrap();
    assert!(
        q_sharpest.sharpness > q_medium.sharpness && q_medium.sharpness > q_blurry.sharpness,
        "unexpected test frame scores: blurry={q_blurry:?}, medium={q_medium:?}, sharpest={q_sharpest:?}"
    );
    assert!(
        q_dark.mean_luma < 20.0 && q_dark.sharpness > q_blurry.sharpness,
        "dark noisy frame must be underexposed (<20) yet sharper than blurry frame: dark={q_dark:?}, blurry={q_blurry:?}"
    );

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let cam_port = listener.local_addr().unwrap().port();
    let connections = Arc::new(AtomicUsize::new(0));
    let peer_closed = Arc::new(AtomicBool::new(false));
    let slow_sent_at: Arc<std::sync::Mutex<Option<Instant>>> =
        Arc::new(std::sync::Mutex::new(None));

    let conns_bg = Arc::clone(&connections);
    let closed_bg = Arc::clone(&peer_closed);
    let slow_sent_bg = Arc::clone(&slow_sent_at);
    let f1 = frame_blurry.clone();
    let f2 = frame_sharpest.clone();
    let f3 = frame_medium.clone();
    let f4 = frame_after_burst.clone();
    let f_dark = frame_dark_noisy.clone();
    let upstream_thread = std::thread::spawn(move || {
        // 第 1 次连接：连续送出 [模糊, 最清晰, 较模糊] 3 帧后保持连接等待对端主动断开
        if let Ok((mut sock, _)) = listener.accept() {
            conns_bg.fetch_add(1, Ordering::AcqRel);
            let _ = sock.set_read_timeout(Some(Duration::from_millis(300)));
            let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
            let mut req_buf = [0u8; 2048];
            let _ = sock.read(&mut req_buf);
            let _ = sock.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=burst\r\nConnection: close\r\n\r\n",
            );
            for frame in [&f1, &f2, &f3] {
                let part = format!(
                    "--burst\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                    frame.len()
                );
                if sock.write_all(part.as_bytes()).is_err()
                    || sock.write_all(frame).is_err()
                    || sock.write_all(b"\r\n").is_err()
                    || sock.flush().is_err()
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(12));
            }
            // 等待客户端凑齐 3 帧后立即主动断连（绝不应继续消费第 4 帧）
            let mut eof_buf = [0u8; 64];
            let wait_close = Instant::now();
            while wait_close.elapsed() < Duration::from_secs(2) {
                match sock.read(&mut eof_buf) {
                    Ok(0) => {
                        closed_bg.store(true, Ordering::Release);
                        break;
                    }
                    Ok(_) => continue,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut =>
                    {
                        let part4 = format!(
                            "--burst\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                            f4.len()
                        );
                        if sock.write_all(part4.as_bytes()).is_err()
                            || sock.write_all(&f4).is_err()
                            || sock.write_all(b"\r\n").is_err()
                            || sock.flush().is_err()
                        {
                            closed_bg.store(true, Ordering::Release);
                            break;
                        }
                    }
                    Err(_) => {
                        closed_bg.store(true, Ordering::Release);
                        break;
                    }
                }
            }
        }
        // 第 2 次连接：首帧有效但第 2 帧传输截断损坏 -> 立即停读并降级返回已持有的首帧
        if let Ok((mut sock, _)) = listener.accept() {
            conns_bg.fetch_add(1, Ordering::AcqRel);
            let _ = sock.set_read_timeout(Some(Duration::from_millis(300)));
            let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
            let mut req_buf = [0u8; 2048];
            let _ = sock.read(&mut req_buf);
            let _ = sock.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=burst\r\nConnection: close\r\n\r\n",
            );
            let part1 = format!(
                "--burst\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                f3.len()
            );
            let _ = sock.write_all(part1.as_bytes());
            let _ = sock.write_all(&f3);
            let _ = sock.write_all(b"\r\n");
            let corrupt = b"\xff\xd8CORRUPT_SECOND_FRAME\xff\xd9";
            let part2 = format!(
                "--burst\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                corrupt.len()
            );
            let _ = sock.write_all(part2.as_bytes());
            let _ = sock.write_all(corrupt);
            let _ = sock.write_all(b"\r\n");
            let _ = sock.flush();
        }
        // 第 3 次连接：送出 [极暗高噪点帧, 正常亮度模糊帧, 极暗高噪点帧] -> 剔除极暗帧返回正常亮度帧
        if let Ok((mut sock, _)) = listener.accept() {
            conns_bg.fetch_add(1, Ordering::AcqRel);
            let _ = sock.set_read_timeout(Some(Duration::from_millis(300)));
            let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
            let mut req_buf = [0u8; 2048];
            let _ = sock.read(&mut req_buf);
            let _ = sock.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=burst\r\nConnection: close\r\n\r\n",
            );
            for frame in [&f_dark, &f1, &f_dark] {
                let part = format!(
                    "--burst\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                    frame.len()
                );
                let _ = sock.write_all(part.as_bytes());
                let _ = sock.write_all(frame);
                let _ = sock.write_all(b"\r\n");
                let _ = sock.flush();
            }
        }
        // 第 4 次连接：慢首帧到达后总预算剩余 < 300ms（budget=600ms，延迟 350ms 发首帧后挂住不发第 2 帧）
        // -> 必须立即返回首帧，绝不继续等补帧拖进硬超时！
        if let Ok((mut sock, _)) = listener.accept() {
            conns_bg.fetch_add(1, Ordering::AcqRel);
            let _ = sock.set_read_timeout(Some(Duration::from_millis(500)));
            let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
            let mut req_buf = [0u8; 2048];
            let _ = sock.read(&mut req_buf);
            let _ = sock.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=burst\r\nConnection: close\r\n\r\n",
            );
            let _ = sock.flush();
            std::thread::sleep(Duration::from_millis(350));
            let part1 = format!(
                "--burst\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                f2.len()
            );
            *slow_sent_bg.lock().unwrap() = Some(Instant::now());
            let _ = sock.write_all(part1.as_bytes());
            let _ = sock.write_all(&f2);
            let _ = sock.write_all(b"\r\n");
            let _ = sock.flush();
            // 故意挂住连接 1s，若客户端未按 <300ms 余量立即停读就会撞上超时
            let mut hold_buf = [0u8; 32];
            let hold_start = Instant::now();
            while hold_start.elapsed() < Duration::from_secs(1) {
                match sock.read(&mut hold_buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => continue,
                }
            }
        }
    });

    let temp = tempfile::tempdir().unwrap();
    let (service, _) = service_with_camera_env(
        &temp,
        CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![cam_port],
        },
    );
    let (st, save) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": format!("http://127.0.0.1:{cam_port}/stream"),
            "credentials": { "action": "clear" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{save}");

    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let got = service
        .voice_camera_mjpeg_snapshot(Duration::from_secs(3), &cancel)
        .expect("3-frame burst snapshot must succeed");
    assert!(
        started.elapsed() < Duration::from_millis(550),
        "3 fast frames should finish immediately without waiting full 600ms grace window: {:?}",
        started.elapsed()
    );
    assert_eq!(got.width, 96);
    assert_eq!(got.height, 72);
    assert_eq!(got.jpeg_bytes, frame_sharpest);
    assert!(!service.camera_mjpeg_hub().has_active_upstream());

    let wait_close = Instant::now();
    while !peer_closed.load(Ordering::Acquire) {
        assert!(
            wait_close.elapsed() < Duration::from_secs(1),
            "upstream socket must close promptly after 3-frame burst"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(connections.load(Ordering::Acquire), 1);

    // 验证第 2 帧损坏时直接返回已校验的第 1 帧而不报错
    let got_fallback = service
        .voice_camera_mjpeg_snapshot(Duration::from_secs(3), &cancel)
        .expect("corrupt second frame should fall back to valid first frame");
    assert_eq!(got_fallback.jpeg_bytes, frame_medium);
    assert_eq!(connections.load(Ordering::Acquire), 2);

    // 验证极暗噪点帧被剔除，选中正常亮度帧
    let got_well_lit = service
        .voice_camera_mjpeg_snapshot(Duration::from_secs(3), &cancel)
        .expect("underexposed noisy frames should be filtered in favor of well-lit frame");
    assert_eq!(got_well_lit.jpeg_bytes, frame_blurry);
    assert_eq!(connections.load(Ordering::Acquire), 3);

    // 验证慢首帧（budget=600ms，350ms 到达剩 < 300ms）拿到首帧立即返回，绝不误超时（按首帧实际发出时刻计时，避免把上游 sleep 调度抖动算成滞后）
    let got_tight = service
        .voice_camera_mjpeg_snapshot(Duration::from_millis(600), &cancel)
        .expect("slow first frame with <300ms remaining must return frame 1 immediately");
    let after_slow_frame = slow_sent_at
        .lock()
        .unwrap()
        .expect("slow first frame must have been sent")
        .elapsed();
    assert_eq!(got_tight.jpeg_bytes, frame_sharpest);
    assert!(
        after_slow_frame < Duration::from_millis(200),
        "must return immediately after slow first frame when <300ms remains: {after_slow_frame:?}",
    );
    assert_eq!(connections.load(Ordering::Acquire), 4);

    let _ = upstream_thread.join();
}

#[test]
fn voice_snapshot_reusing_desktop_stream_selects_sharpest_of_three_spaced_fresh_frames() {
    // 开口前的缓存旧帧（4px 细棋盘，锐度最高，绝不能被复用返回）
    let cached_before = make_checkerboard_jpeg(96, 72, 4, 0);
    // 过密中间帧（距第 1 帧紧随消费后即刻推送 << 120ms BURST_MIN_INTERVAL，6px 无模糊细棋盘高分诱饵，验证最小采样间隔跳过）
    let too_close_decoy = make_checkerboard_jpeg(96, 72, 6, 0);
    // 按 >= 120ms 间隔采到的 3 张候选帧：[模糊, 最清晰, 较模糊]
    let fresh_blurry = make_checkerboard_jpeg(96, 72, 8, 6);
    let fresh_sharpest = make_checkerboard_jpeg(96, 72, 8, 0);
    let fresh_medium = make_checkerboard_jpeg(96, 72, 8, 2);

    let (_, _, q_cached) =
        moss_lan_camera::test_fixtures::decode_verify_jpeg_with_quality(&cached_before).unwrap();
    let (_, _, q_decoy) =
        moss_lan_camera::test_fixtures::decode_verify_jpeg_with_quality(&too_close_decoy).unwrap();
    let (_, _, q_sharpest) =
        moss_lan_camera::test_fixtures::decode_verify_jpeg_with_quality(&fresh_sharpest).unwrap();
    let (_, _, q_medium) =
        moss_lan_camera::test_fixtures::decode_verify_jpeg_with_quality(&fresh_medium).unwrap();
    let (_, _, q_blurry) =
        moss_lan_camera::test_fixtures::decode_verify_jpeg_with_quality(&fresh_blurry).unwrap();
    assert!(q_cached.sharpness > q_decoy.sharpness);
    assert!(q_decoy.sharpness > q_sharpest.sharpness);
    assert!(q_sharpest.sharpness > q_medium.sharpness);
    assert!(q_medium.sharpness > q_blurry.sharpness);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let cam_port = listener.local_addr().unwrap().port();
    let temp = tempfile::tempdir().unwrap();
    let (service, desktop_token) = service_with_camera_env(
        &temp,
        CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![cam_port],
        },
    );
    let api_port = spawn_api_http_server(Arc::clone(&service));
    let connections = Arc::new(AtomicUsize::new(0));
    let release_burst = Arc::new(AtomicBool::new(false));
    let release_slow_single = Arc::new(AtomicBool::new(false));
    let slow_sent_at: Arc<std::sync::Mutex<Option<Instant>>> =
        Arc::new(std::sync::Mutex::new(None));
    let stop_upstream = Arc::new(AtomicBool::new(false));

    let hub_bg = Arc::clone(service.camera_mjpeg_hub());
    let conns_bg = Arc::clone(&connections);
    let release_bg = Arc::clone(&release_burst);
    let release_slow_bg = Arc::clone(&release_slow_single);
    let slow_sent_bg = Arc::clone(&slow_sent_at);
    let stop_bg = Arc::clone(&stop_upstream);
    let f_old = cached_before.clone();
    let f_decoy = too_close_decoy.clone();
    let f1 = fresh_blurry.clone();
    let f2 = fresh_sharpest.clone();
    let f3 = fresh_medium.clone();
    let upstream_thread = std::thread::spawn(move || {
        if let Ok((mut sock, _)) = listener.accept() {
            conns_bg.fetch_add(1, Ordering::AcqRel);
            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
            let mut req_buf = [0u8; 2048];
            let _ = sock.read(&mut req_buf);
            let _ = sock.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=reuse\r\nConnection: close\r\n\r\n",
            );
            let send_part = |s: &mut TcpStream, bytes: &[u8]| -> bool {
                let head = format!(
                    "--reuse\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                    bytes.len()
                );
                s.write_all(head.as_bytes()).is_ok()
                    && s.write_all(bytes).is_ok()
                    && s.write_all(b"\r\n").is_ok()
                    && s.flush().is_ok()
            };
            let wait_consumed_seq = |target_seq: u64| -> bool {
                let deadline = Instant::now() + Duration::from_secs(2);
                while Instant::now() < deadline && !stop_bg.load(Ordering::Acquire) {
                    if hub_bg.reuse_snapshot_consumed_seq() >= target_seq {
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                false
            };

            if !send_part(&mut sock, &f_old) {
                return;
            }
            while !release_bg.load(Ordering::Acquire) && !stop_bg.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
            }
            // 每帧先确认抓拍线程已实际消费（防止单槽 latest_frame 覆盖竞态），再按确定性间隔推下一帧：
            // seq=2: 候选 #1(f1) 消费完毕后立即推 seq=3 过密帧(f_decoy << 120ms 必被跳过)；
            // seq=3 跳过后补齐至距 f1 消费满 130ms -> seq=4 候选 #2(f2 最清晰，距 f1 >= 130ms)；
            // seq=4 消费后睡 130ms -> seq=5 候选 #3(f3，距 f2 >= 130ms，总耗时 ~270ms 留足 600ms 宽限窗余量)
            if stop_bg.load(Ordering::Acquire)
                || !send_part(&mut sock, &f1)
                || !wait_consumed_seq(2)
            {
                return;
            }
            let f1_consumed_at = Instant::now();
            if stop_bg.load(Ordering::Acquire)
                || !send_part(&mut sock, &f_decoy)
                || !wait_consumed_seq(3)
            {
                return;
            }
            let wait_for_f2 = Duration::from_millis(130).saturating_sub(f1_consumed_at.elapsed());
            if !wait_for_f2.is_zero() {
                std::thread::sleep(wait_for_f2);
            }
            if stop_bg.load(Ordering::Acquire)
                || !send_part(&mut sock, &f2)
                || !wait_consumed_seq(4)
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(130));
            if stop_bg.load(Ordering::Acquire)
                || !send_part(&mut sock, &f3)
                || !wait_consumed_seq(5)
            {
                return;
            }
            while !release_slow_bg.load(Ordering::Acquire) && !stop_bg.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
            }
            // 慢首帧场景：等待 350ms 后推 1 帧，验证 ReuseDesktop 剩余 <300ms 时立即返回首帧
            std::thread::sleep(Duration::from_millis(350));
            *slow_sent_bg.lock().unwrap() = Some(Instant::now());
            let _ = send_part(&mut sock, &f3);
            while !stop_bg.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    });

    let (st, save) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": format!("http://127.0.0.1:{cam_port}/stream"),
            "credentials": { "action": "clear" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{save}");
    let rev = save["result"]["revision"].as_u64().unwrap();
    let (st, sess) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/session",
        &serde_json::json!({ "expected_revision": rev, "share_lan": false }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{sess}");
    let sid = sess["result"]["session_id"].as_str().unwrap().to_owned();

    let mut desk_stream = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
    desk_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let body = format!("{{\"session_id\":\"{sid}\"}}");
    let req = format!(
        "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    desk_stream.write_all(req.as_bytes()).unwrap();
    let (h, mut carry) = read_http_head_and_carry(&mut desk_stream);
    assert_eq!(http_status_from_head(&h), 200, "{h}");
    assert_eq!(
        read_binary_jpeg_frame(&mut desk_stream, &mut carry).unwrap(),
        cached_before
    );
    let (gen_before, seq_before) = service
        .camera_mjpeg_hub()
        .active_generation_and_seq()
        .expect("desktop stream must be active");
    assert_eq!(seq_before, 1);

    let svc_snap = Arc::clone(&service);
    let snap_th = std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        svc_snap.voice_camera_mjpeg_snapshot(Duration::from_secs(3), &cancel)
    });

    // 等待语音抓拍线程确定性读取 baseline_seq == 1 并进入 ReuseDesktop 等待循环后再连推流
    let wait_ready = Instant::now();
    while service.camera_mjpeg_hub().reuse_snapshot_consumed_seq() < 1 {
        assert!(
            wait_ready.elapsed() < Duration::from_secs(2),
            "voice_snapshot must enter ReuseDesktop with baseline_seq == 1"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    release_burst.store(true, Ordering::Release);

    let got = snap_th
        .join()
        .unwrap()
        .expect("desktop-reuse 3-frame burst must succeed");
    assert_eq!(got.width, 96);
    assert_eq!(got.height, 72);
    assert_eq!(got.jpeg_bytes, fresh_sharpest);
    assert_eq!(
        connections.load(Ordering::Acquire),
        1,
        "must reuse the single active upstream connection"
    );

    let (gen_after, seq_after) = service
        .camera_mjpeg_hub()
        .active_generation_and_seq()
        .expect("desktop stream must stay alive after burst snapshot");
    assert_eq!(gen_after, gen_before);
    assert_eq!(seq_after, 5);

    // 验证桌面流复用下慢首帧（budget=600ms，350ms 到达后剩 <300ms）同样拿到首帧立即返回不超时（按首帧实际发出时刻计时，避免把上游 sleep 调度抖动算成滞后）
    release_slow_single.store(true, Ordering::Release);
    let cancel_slow = AtomicBool::new(false);
    let got_slow = service
        .voice_camera_mjpeg_snapshot(Duration::from_millis(600), &cancel_slow)
        .expect("slow first frame on ReuseDesktop with <300ms left must return immediately");
    let after_slow_frame = slow_sent_at
        .lock()
        .unwrap()
        .expect("slow first frame must have been sent")
        .elapsed();
    assert_eq!(got_slow.jpeg_bytes, fresh_medium);
    assert!(
        after_slow_frame < Duration::from_millis(200),
        "ReuseDesktop must return frame 1 immediately when <300ms budget remains: {after_slow_frame:?}",
    );
    assert_eq!(connections.load(Ordering::Acquire), 1);

    stop_upstream.store(true, Ordering::Release);
    service.stop_camera_mjpeg_streams();
    drop(desk_stream);
    let _ = upstream_thread.join();
}
