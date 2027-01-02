use super::*;

#[test]
fn i2_i6_m1_m2_m3_m5_and_i7_chunking_regressions() {
    let jpeg1 = make_solid_jpeg(16, 16, [200, 50, 50]);
    let jpeg2 = make_solid_jpeg(16, 16, [50, 200, 50]);

    // 1) I7 案例 1：精确 2 MiB JPEG（用合法 COM 注释段填充至恰好 2_097_152 字节），
    //    先喂 2 MiB - 1 KiB，再一次性喂 16 KiB（含本帧尾 1 KiB + 分隔符 + 下一帧完整内容），绝不可误报 FrameTooLarge
    let pad_jpeg_exact_2mib = |base: &[u8]| -> Vec<u8> {
        let mut out = Vec::with_capacity(moss_lan_camera::test_fixtures::MAX_JPEG_FRAME_BYTES);
        out.extend_from_slice(&base[..2]); // SOI FF D8
        let target = moss_lan_camera::test_fixtures::MAX_JPEG_FRAME_BYTES;
        let mut remaining_pad = target - base.len();
        while remaining_pad > 0 {
            // 每个 JPEG COM 段：FF FE <2B 大端长度(含自身2B)> <payload>，最大 payload 65533
            assert!(remaining_pad >= 4);
            let seg_total = if remaining_pad > 65535 + 4 {
                65535
            } else if remaining_pad > 65535 {
                remaining_pad - 4
            } else {
                remaining_pad
            };
            let len_field = (seg_total - 2) as u16;
            out.push(0xFF);
            out.push(0xFE);
            out.extend_from_slice(&len_field.to_be_bytes());
            out.resize(out.len() + (seg_total - 4), 0x41);
            remaining_pad -= seg_total;
        }
        out.extend_from_slice(&base[2..]);
        assert_eq!(out.len(), target);
        out
    };
    {
        let exact_2mib = pad_jpeg_exact_2mib(&jpeg1);
        let mut wire = Vec::new();
        wire.extend_from_slice(
            format!(
                "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                exact_2mib.len()
            )
            .as_bytes(),
        );
        let split_at = wire.len() + exact_2mib.len() - 1024;
        wire.extend_from_slice(&exact_2mib);
        wire.extend_from_slice(
            format!(
                "\r\n--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                jpeg2.len()
            )
            .as_bytes(),
        );
        wire.extend_from_slice(&jpeg2);
        wire.extend_from_slice(b"\r\n--frame--\r\n");

        let mut parser = MultipartParser::new("multipart/x-mixed-replace; boundary=frame").unwrap();
        let f1 = parser.push(&wire[..split_at]).unwrap();
        assert!(f1.is_empty());
        let f2 = parser.push(&wire[split_at..]).unwrap();
        assert_eq!(
            f2.len(),
            2,
            "2 MiB exact frame + next frame in same chunk must both parse"
        );
        assert_eq!(
            f2[0].bytes.len(),
            moss_lan_camera::test_fixtures::MAX_JPEG_FRAME_BYTES
        );
        assert_eq!(f2[1].bytes, jpeg2);
        assert!(parser.is_finished());
    }

    // 2) I7 案例 2：精确 8192 字节分片头，终止符 `\r\n\r\n` 的首个 `\r` 单独到达（缓冲 8193 字节）绝不可误判超限
    {
        let prefix = b"Content-Type: image/jpeg\r\nX-Pad: ";
        let pad_len = moss_lan_camera::test_fixtures::MAX_PART_HEADER_BYTES - prefix.len();
        let mut part = Vec::new();
        part.extend_from_slice(b"--frame\r\n");
        part.extend_from_slice(prefix);
        part.resize(part.len() + pad_len, b'a');
        let split_at = part.len() + 1; // 仅含 `\r`
        part.extend_from_slice(b"\r\n\r\n");
        part.extend_from_slice(&jpeg1);
        part.extend_from_slice(b"\r\n--frame--\r\n");

        let mut parser = MultipartParser::new("multipart/x-mixed-replace; boundary=frame").unwrap();
        assert!(parser.push(&part[..split_at]).unwrap().is_empty());
        let frames = parser.push(&part[split_at..]).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].bytes, jpeg1);
    }

    // 3) I7 案例 3：定长 JPEG 后结束分隔符 `--frame--` 在最后两个 `-` 之间拆包，不得提前报 NoMatch
    {
        let mut p1 = Vec::new();
        p1.extend_from_slice(
            format!(
                "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                jpeg1.len()
            )
            .as_bytes(),
        );
        p1.extend_from_slice(&jpeg1);
        p1.extend_from_slice(b"\r\n--frame-");
        let mut parser = MultipartParser::new("multipart/x-mixed-replace; boundary=frame").unwrap();
        let frames = parser.push(&p1).unwrap();
        assert_eq!(frames.len(), 1);
        assert!(!parser.is_finished());
        let rest = parser.push(b"-\r\n").unwrap();
        assert!(rest.is_empty());
        assert!(parser.is_finished());
    }

    // 4) M1：混用 LF 与 CRLF（最后一个头字段以 LF 结尾、空行使用 CRLF：`\n\r\n`）
    {
        let mut wire = Vec::new();
        wire.extend_from_slice(b"--frame\nContent-Type: image/jpeg\n\r\n");
        wire.extend_from_slice(&jpeg1);
        wire.extend_from_slice(b"\n--frame--\n");
        let mut parser = MultipartParser::new("multipart/x-mixed-replace; boundary=frame").unwrap();
        let frames = parser.push(&wire).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].bytes, jpeg1);
    }

    // 5) I2：撤销全部令牌（kick_lan_viewers）必须同步作废待消费票据与启动中的 share_lan 授权
    {
        let hub = Arc::new(moss_lan_camera::CameraMjpegHub::new());
        let cam = MockMjpegCamera::start(jpeg1.clone(), jpeg2.clone(), Duration::from_millis(40));
        let policy = CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![cam.port],
        };
        let ep =
            validate_camera_endpoint(&format!("http://127.0.0.1:{}/stream", cam.port), &policy)
                .unwrap();
        // 5a) 票据尚未消费前触发 kick_lan_viewers
        let (sid, _) = hub.create_session(1, true).unwrap();
        hub.kick_lan_viewers();
        let (_guard, _) = hub.start_desktop_stream(&sid, 1, ep.clone(), None).unwrap();
        assert!(
            !hub.is_lan_sharing_active(),
            "kick_lan_viewers must clear share_lan on pending session"
        );
        drop(_guard);

        // 5b) 等待旧 worker 退出期间触发 kick_lan_viewers
        let old_gen = hub.install_busy_worker_for_test("old-busy");
        let (sid2, _) = hub.create_session(1, true).unwrap();
        let claimed = hub.claim_desktop_start(&sid2, 1, ep, None).unwrap();
        hub.kick_lan_viewers();
        hub.finish_busy_worker_for_test(old_gen);
        let (_guard2, _) = hub.complete_desktop_start(claimed).unwrap();
        assert!(
            !hub.is_lan_sharing_active(),
            "kick_lan_viewers must clear share_lan on in-flight starting session"
        );
    }

    // 6) I6：app_secrets 中合法 JSON 但空用户名/空密码必须判定为 corrupted 并拒绝建连
    {
        let temp = tempfile::tempdir().unwrap();
        let policy = CameraNetworkPolicy::InjectedSubnets(vec![LocalLanSubnet {
            local_ip: Ipv4Addr::new(192, 168, 1, 50),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
        }]);
        let (service, _) = service_with_camera_env(&temp, policy);
        let (st, saved) = service.dispatch_json(
            "POST",
            "/api/camera/mjpeg/settings",
            &serde_json::json!({
                "action": "save",
                "expected_revision": 0,
                "url": "https://192.168.1.23:8443/stream",
                "credentials": { "action": "set", "username": "u", "password": "p" }
            }),
            DESKTOP,
        );
        assert_eq!(st, 200);
        let rev = saved["result"]["revision"].as_u64().unwrap();
        let sha = crate::sha256_hex(b"https://192.168.1.23:8443/stream");
        // 直接把 app_secrets 篡改为合法 JSON 但 username 为空字符串
        {
            let db_arc = service.runtime_db.as_ref().unwrap();
            let db = db_arc.lock().unwrap();
            db.set_secret(
                "camera.mjpeg.basic.v1",
                &serde_json::json!({
                    "endpoint_sha256": sha,
                    "revision": rev,
                    "username": "",
                    "password": "p"
                })
                .to_string(),
                1.0,
            )
            .unwrap();
        }
        let (st, view) = service.dispatch_json(
            "GET",
            "/api/camera/mjpeg/settings",
            &serde_json::json!({}),
            DESKTOP,
        );
        assert_eq!(st, 200);
        assert_eq!(
            view["result"]["corrupted"], true,
            "empty username secret must report corrupted: {view}"
        );
        assert_eq!(view["result"]["has_credentials"], false);
        let (st_sess, _) = service.dispatch_json(
            "POST",
            "/api/camera/mjpeg/session",
            &serde_json::json!({ "expected_revision": rev, "share_lan": false }),
            DESKTOP,
        );
        assert_eq!(
            st_sess, 400,
            "corrupt empty-username secret must reject session creation"
        );
    }

    // 7) M2 + M5 + Wi-Fi 流中偶发截断帧容忍与连续坏帧拦截
    {
        // M2：双 Content-Encoding（identity + gzip）必须拒绝
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let cam_port = listener.local_addr().unwrap().port();
        let j1 = jpeg1.clone();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut tmp = [0u8; 1024];
                let _ = s.read(&mut tmp);
                let mut resp = b"HTTP/1.1 200 OK\r\nContent-Encoding: identity\r\nContent-Encoding: gzip\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\n\r\n--frame\r\nContent-Type: image/jpeg\r\n\r\n".to_vec();
                resp.extend_from_slice(&j1);
                resp.extend_from_slice(b"\r\n--frame--\r\n");
                let _ = s.write_all(&resp);
            }
        });
        let hub = Arc::new(moss_lan_camera::CameraMjpegHub::new());
        let policy = CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![cam_port],
        };
        let ep = validate_camera_endpoint(&format!("http://127.0.0.1:{cam_port}/stream"), &policy)
            .unwrap();
        let (sid, _) = hub.create_session(1, false).unwrap();
        let err = hub
            .start_desktop_stream(&sid, 1, ep, None)
            .err()
            .expect("second gzip Content-Encoding must be rejected");
        assert_eq!(err.code, "camera_invalid_stream");

        // M5：明文 HTTP 收到 401 必须明确提示明文 HTTP 仅支持匿名、需认证请用 HTTPS
        let l401 = TcpListener::bind("127.0.0.1:0").unwrap();
        let p401 = l401.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l401.accept() {
                let mut tmp = [0u8; 1024];
                let _ = s.read(&mut tmp);
                let _ = s.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let ep401 = validate_camera_endpoint(
            &format!("http://127.0.0.1:{p401}/stream"),
            &CameraNetworkPolicy::TestLoopback {
                allowed_ports: vec![p401],
            },
        )
        .unwrap();
        let (sid401, _) = hub.create_session(1, false).unwrap();
        let err401 = hub
            .start_desktop_stream(&sid401, 1, ep401, None)
            .err()
            .unwrap();
        assert_eq!(err401.code, "camera_auth_failed");
        assert!(
            err401.message.contains("匿名") && err401.message.contains("HTTPS"),
            "unexpected M5 msg: {}",
            err401.message
        );

        // Wi-Fi 抖动偶发 2 帧截断：首帧正常 -> 2 帧截断 -> 第 4 帧恢复正常，流不断开且收到第 4 帧
        let l_wifi = TcpListener::bind("127.0.0.1:0").unwrap();
        let p_wifi = l_wifi.local_addr().unwrap().port();
        let j1c = jpeg1.clone();
        let j2c = jpeg2.clone();
        let wifi_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let wifi_done_srv = Arc::clone(&wifi_done);
        let wifi_srv = std::thread::spawn(move || {
            if let Ok((mut s, _)) = l_wifi.accept() {
                let mut tmp = [0u8; 1024];
                let _ = s.read(&mut tmp);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\n\r\n");
                let _ = s.write_all(
                    format!(
                        "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                        j1c.len()
                    )
                    .as_bytes(),
                );
                let _ = s.write_all(&j1c);
                let _ = s.write_all(b"\r\n");
                let _ = s.flush();
                std::thread::sleep(Duration::from_millis(50));
                // 连续 2 帧截断坏 JPEG（不超过 MAX_CONSECUTIVE_CORRUPT_FRAMES=3）
                for _ in 0..2 {
                    let bad = b"\xFF\xD8\x00\x01truncated";
                    let _ = s.write_all(
                        format!(
                            "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                            bad.len()
                        )
                        .as_bytes(),
                    );
                    let _ = s.write_all(bad);
                    let _ = s.write_all(b"\r\n");
                    let _ = s.flush();
                    std::thread::sleep(Duration::from_millis(30));
                }
                // 随后恢复正常帧 jpeg2，并保持连接直到测试收到恢复帧再优雅收尾
                let _ = s.write_all(
                    format!(
                        "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                        j2c.len()
                    )
                    .as_bytes(),
                );
                let _ = s.write_all(&j2c);
                let _ = s.write_all(b"\r\n");
                let _ = s.flush();
                let wait_start = Instant::now();
                while !wifi_done_srv.load(Ordering::Acquire)
                    && wait_start.elapsed() < Duration::from_secs(3)
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = s.write_all(b"--frame--\r\n");
                let _ = s.flush();
            }
        });
        let ep_wifi = validate_camera_endpoint(
            &format!("http://127.0.0.1:{p_wifi}/stream"),
            &CameraNetworkPolicy::TestLoopback {
                allowed_ports: vec![p_wifi],
            },
        )
        .unwrap();
        let (sid_w, _) = hub.create_session(1, false).unwrap();
        let (guard_w, first_w) = hub.start_desktop_stream(&sid_w, 1, ep_wifi, None).unwrap();
        assert_eq!(*first_w.bytes, jpeg1);
        let next_w = hub.wait_next_frame(
            guard_w.generation(),
            first_w.seq,
            false,
            Duration::from_secs(2),
        );
        wifi_done.store(true, Ordering::Release);
        match next_w {
            moss_lan_camera::FrameWaitOutcome::Frame(f) => assert_eq!(*f.bytes, jpeg2),
            other => panic!("expected recovery frame after 2 truncated frames, got {other:?}"),
        }
        drop(guard_w);
        let _ = wifi_srv.join();

        // 连续 4 帧截断坏 JPEG（超过容忍上限 3）必须 fail-closed 断流
        let l_wifi_fail = TcpListener::bind("127.0.0.1:0").unwrap();
        let p_wifi_fail = l_wifi_fail.local_addr().unwrap().port();
        let j1f = jpeg1.clone();
        let wifi_fail_srv = std::thread::spawn(move || {
            if let Ok((mut s, _)) = l_wifi_fail.accept() {
                let mut tmp = [0u8; 1024];
                let _ = s.read(&mut tmp);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\n\r\n");
                let _ = s.write_all(
                    format!(
                        "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                        j1f.len()
                    )
                    .as_bytes(),
                );
                let _ = s.write_all(&j1f);
                let _ = s.write_all(b"\r\n");
                let _ = s.flush();
                std::thread::sleep(Duration::from_millis(40));
                for _ in 0..4 {
                    let bad = b"\xFF\xD8\x00\x01truncated";
                    let _ = s.write_all(
                        format!(
                            "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                            bad.len()
                        )
                        .as_bytes(),
                    );
                    let _ = s.write_all(bad);
                    let _ = s.write_all(b"\r\n");
                    let _ = s.flush();
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        });
        let ep_wifi_fail = validate_camera_endpoint(
            &format!("http://127.0.0.1:{p_wifi_fail}/stream"),
            &CameraNetworkPolicy::TestLoopback {
                allowed_ports: vec![p_wifi_fail],
            },
        )
        .unwrap();
        let (sid_wf, _) = hub.create_session(1, false).unwrap();
        let (guard_wf, first_wf) = hub
            .start_desktop_stream(&sid_wf, 1, ep_wifi_fail, None)
            .unwrap();
        assert_eq!(*first_wf.bytes, jpeg1);
        let next_wf = hub.wait_next_frame(
            guard_wf.generation(),
            first_wf.seq,
            false,
            Duration::from_secs(2),
        );
        assert!(
            matches!(next_wf, moss_lan_camera::FrameWaitOutcome::Closed),
            "4 consecutive corrupt frames must fail-closed, got {next_wf:?}"
        );
        drop(guard_wf);
        let _ = wifi_fail_srv.join();

        // 分块不变性回归：[Corrupt, Corrupt, Good, Corrupt, Corrupt, Good] 合并在同一 TCP 分块里发出，
        // 中间的 Good 必须立刻清零坏帧计数，绝不因合包而误判连续 4 坏帧断流
        let l_coalesce = TcpListener::bind("127.0.0.1:0").unwrap();
        let p_coalesce = l_coalesce.local_addr().unwrap().port();
        let j1_co = jpeg1.clone();
        let j2_co = jpeg2.clone();
        let co_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let co_done_srv = Arc::clone(&co_done);
        let co_srv = std::thread::spawn(move || {
            if let Ok((mut s, _)) = l_coalesce.accept() {
                let mut tmp = [0u8; 1024];
                let _ = s.read(&mut tmp);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\n\r\n");
                let push_part = |buf: &mut Vec<u8>, body: &[u8]| {
                    buf.extend_from_slice(
                        format!(
                            "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                            body.len()
                        )
                        .as_bytes(),
                    );
                    buf.extend_from_slice(body);
                    buf.extend_from_slice(b"\r\n");
                };
                // 首帧单独送出，随后把 [Bad, Bad, Good(j1), Bad, Bad, Good(j2)] 合并为单次 write
                let mut first_buf = Vec::new();
                push_part(&mut first_buf, &j1_co);
                let _ = s.write_all(&first_buf);
                let _ = s.flush();
                std::thread::sleep(Duration::from_millis(40));

                let bad = b"\xFF\xD8\x00\x01truncated";
                let mut batch = Vec::new();
                push_part(&mut batch, bad);
                push_part(&mut batch, bad);
                push_part(&mut batch, &j1_co);
                push_part(&mut batch, bad);
                push_part(&mut batch, bad);
                push_part(&mut batch, &j2_co);
                let _ = s.write_all(&batch);
                let _ = s.flush();

                let wait_start = Instant::now();
                while !co_done_srv.load(Ordering::Acquire)
                    && wait_start.elapsed() < Duration::from_secs(3)
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = s.write_all(b"--frame--\r\n");
                let _ = s.flush();
            }
        });
        let ep_co = validate_camera_endpoint(
            &format!("http://127.0.0.1:{p_coalesce}/stream"),
            &CameraNetworkPolicy::TestLoopback {
                allowed_ports: vec![p_coalesce],
            },
        )
        .unwrap();
        let (sid_co, _) = hub.create_session(1, false).unwrap();
        let (guard_co, first_co) = hub.start_desktop_stream(&sid_co, 1, ep_co, None).unwrap();
        assert_eq!(*first_co.bytes, jpeg1);
        let mut last_seq = first_co.seq;
        let mut saw_j2 = false;
        let deadline_co = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline_co {
            match hub.wait_next_frame(
                guard_co.generation(),
                last_seq,
                false,
                Duration::from_secs(1),
            ) {
                moss_lan_camera::FrameWaitOutcome::Frame(f) => {
                    last_seq = f.seq;
                    if *f.bytes == jpeg2 {
                        saw_j2 = true;
                        break;
                    }
                }
                other => {
                    panic!("coalesced [Bad,Bad,Good,Bad,Bad,Good] must stay alive, got {other:?}")
                }
            }
        }
        co_done.store(true, Ordering::Release);
        assert!(saw_j2, "must eventually observe final recovery frame jpeg2");
        drop(guard_co);
        let _ = co_srv.join();

        // 分块不变性回归 2：4 帧带合法 JPEG 头（SOI/SOF/EOI）但扫描区损坏的帧合并在单次 TCP write 中，
        // 也必须按流序逐帧计入坏帧并在第 4 帧 fail-closed 断流（绝不因合包覆盖而漏计）
        let sos_pos = jpeg1
            .windows(2)
            .position(|w| w == [0xFF, 0xDA])
            .expect("valid jpeg must have SOS marker");
        let mut bad_entropy_valid_header = jpeg1[..sos_pos].to_vec();
        bad_entropy_valid_header.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9]);
        assert!(
            moss_lan_camera::test_fixtures::verify_jpeg_full_decode(&bad_entropy_valid_header)
                .is_err(),
            "corrupted entropy payload must fail full decode"
        );
        let l_bad4 = TcpListener::bind("127.0.0.1:0").unwrap();
        let p_bad4 = l_bad4.local_addr().unwrap().port();
        let j1_b4 = jpeg1.clone();
        let bad4_srv = std::thread::spawn(move || {
            if let Ok((mut s, _)) = l_bad4.accept() {
                let mut tmp = [0u8; 1024];
                let _ = s.read(&mut tmp);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\n\r\n");
                let push_part = |buf: &mut Vec<u8>, body: &[u8]| {
                    buf.extend_from_slice(
                        format!(
                            "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                            body.len()
                        )
                        .as_bytes(),
                    );
                    buf.extend_from_slice(body);
                    buf.extend_from_slice(b"\r\n");
                };
                let mut first = Vec::new();
                push_part(&mut first, &j1_b4);
                let _ = s.write_all(&first);
                let _ = s.flush();
                std::thread::sleep(Duration::from_millis(40));

                let mut burst = Vec::new();
                for _ in 0..4 {
                    push_part(&mut burst, &bad_entropy_valid_header);
                }
                let _ = s.write_all(&burst);
                let _ = s.flush();
                std::thread::sleep(Duration::from_millis(400));
            }
        });
        let ep_bad4 = validate_camera_endpoint(
            &format!("http://127.0.0.1:{p_bad4}/stream"),
            &CameraNetworkPolicy::TestLoopback {
                allowed_ports: vec![p_bad4],
            },
        )
        .unwrap();
        let (sid_b4, _) = hub.create_session(1, false).unwrap();
        let (guard_b4, first_b4) = hub.start_desktop_stream(&sid_b4, 1, ep_bad4, None).unwrap();
        assert_eq!(*first_b4.bytes, jpeg1);
        let outcome_b4 = hub.wait_next_frame(
            guard_b4.generation(),
            first_b4.seq,
            false,
            Duration::from_secs(2),
        );
        assert!(
            matches!(outcome_b4, moss_lan_camera::FrameWaitOutcome::Closed),
            "4 coalesced valid-header/corrupt-entropy frames must fail-closed, got {outcome_b4:?}"
        );
        drop(guard_b4);
        let _ = bad4_srv.join();
    }

    // 8) M3：手机 GET /api/camera/mjpeg/stream 带 Transfer-Encoding 或非空 Content-Length 必须在入口拦截
    {
        let temp = tempfile::tempdir().unwrap();
        let (service, _) = service_with_camera_env(
            &temp,
            CameraNetworkPolicy::TestLoopback {
                allowed_ports: vec![81],
            },
        );
        let raw_chunked_get = b"GET /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nTransfer-Encoding: chunked\r\n\r\n";
        let res = service
            .try_prepare_camera_stream(raw_chunked_get, true)
            .unwrap();
        let err_resp = res
            .err()
            .expect("GET with Transfer-Encoding must fail with 501");
        assert!(String::from_utf8_lossy(&err_resp.head).contains("501"));

        let raw_body_get = b"GET /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nContent-Length: 4\r\n\r\nabcd";
        let res2 = service
            .try_prepare_camera_stream(raw_body_get, true)
            .unwrap();
        let err_resp2 = res2
            .err()
            .expect("GET with non-zero body must fail with 400");
        assert!(String::from_utf8_lossy(&err_resp2.head).contains("400"));
    }
}

#[test]
fn i1_and_i3_lan_pairing_eviction_before_first_frame_and_mid_stream_cutoff() {
    let frame_a = make_solid_jpeg(20, 20, [30, 180, 90]);
    let frame_b = make_solid_jpeg(20, 20, [190, 90, 30]);
    let cam = MockMjpegCamera::start(frame_a.clone(), frame_b.clone(), Duration::from_millis(35));

    let temp = tempfile::tempdir().unwrap();
    let (service, desktop_token) = service_with_camera_env(
        &temp,
        CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![cam.port],
        },
    );
    let api_port = spawn_api_http_server(Arc::clone(&service));

    let (st, save) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": format!("http://127.0.0.1:{}/videofeed", cam.port),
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

    // 开启带手机分享的桌面流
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
    let (h, mut c) = read_http_head_and_carry(&mut desk_stream);
    assert_eq!(http_status_from_head(&h), 200, "{h}");
    let _ = read_binary_jpeg_frame(&mut desk_stream, &mut c).unwrap();

    // I1 场景 A：配对手机 1 通过 try_prepare 后、写首帧之前被 64 槽淘汰（不调用 revoke_all）-> 绝不可发出 200 OK
    let auth = service.auth.as_ref().unwrap();
    let ch1 = auth.issue_code(crate::unix_seconds()).unwrap();
    let (tok1, pid1) = auth
        .pair("192.168.1.91", &ch1.code, crate::unix_seconds())
        .unwrap();
    let raw_get1 = format!(
        "GET /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 192.168.1.50:{api_port}\r\nAuthorization: Bearer {tok1}\r\nConnection: close\r\n\r\n"
    );
    let plan1 = match service.try_prepare_camera_stream(raw_get1.as_bytes(), false) {
        Some(Ok(plan)) => plan,
        _ => panic!("expected LAN plan1 before eviction"),
    };
    auth.evict_pairing_for_test(&pid1);

    let l1 = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client1 = TcpStream::connect(("127.0.0.1", l1.local_addr().unwrap().port())).unwrap();
    client1
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (mut srv1, _) = l1.accept().unwrap();
    service.run_camera_stream(&mut srv1, plan1);
    drop(srv1);
    let mut raw_resp1 = Vec::new();
    let _ = client1.read_to_end(&mut raw_resp1);
    let head1 = String::from_utf8_lossy(&raw_resp1);
    assert_ne!(
        http_status_from_head(&head1),
        200,
        "evicted pairing must never receive 200 OK / first frame: {head1}"
    );
    assert_eq!(http_status_from_head(&head1), 401, "{head1}");

    // I1 场景 B：配对手机 2 已进入推流后，仅淘汰其配对令牌（不调用 kick_lan_viewers）-> 流必须在 1 秒内自行断开
    let ch2 = auth.issue_code(crate::unix_seconds()).unwrap();
    let (tok2, pid2) = auth
        .pair("192.168.1.92", &ch2.code, crate::unix_seconds())
        .unwrap();
    let raw_get2 = format!(
        "GET /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 192.168.1.50:{api_port}\r\nAuthorization: Bearer {tok2}\r\nConnection: close\r\n\r\n"
    );
    let plan2 = match service.try_prepare_camera_stream(raw_get2.as_bytes(), false) {
        Some(Ok(plan)) => plan,
        _ => panic!("expected LAN plan2"),
    };
    let l2 = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client2 = TcpStream::connect(("127.0.0.1", l2.local_addr().unwrap().port())).unwrap();
    client2
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (mut srv2, _) = l2.accept().unwrap();
    let svc2 = Arc::clone(&service);
    let th2 = std::thread::spawn(move || svc2.run_camera_stream(&mut srv2, plan2));

    let (head2, mut carry2) = read_http_head_and_carry(&mut client2);
    assert_eq!(http_status_from_head(&head2), 200, "{head2}");
    let _ = read_binary_jpeg_frame(&mut client2, &mut carry2).unwrap();

    auth.evict_pairing_for_test(&pid2);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if read_binary_jpeg_frame(&mut client2, &mut carry2).is_err() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "evicted phone stream must terminate without kick_lan_viewers"
        );
    }
    th2.join().unwrap();

    // I3：桌面主连接主动调用 kick_lan_viewers 时立即 shutdown 手机套接字，绝不拖满 2 秒写超时
    let ch3 = auth.issue_code(crate::unix_seconds()).unwrap();
    let (tok3, _pid3) = auth
        .pair("192.168.1.93", &ch3.code, crate::unix_seconds())
        .unwrap();
    let raw_get3 = format!(
        "GET /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 192.168.1.50:{api_port}\r\nAuthorization: Bearer {tok3}\r\nConnection: close\r\n\r\n"
    );
    let plan3 = match service.try_prepare_camera_stream(raw_get3.as_bytes(), false) {
        Some(Ok(plan)) => plan,
        _ => panic!("expected LAN plan3"),
    };
    let l3 = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client3 = TcpStream::connect(("127.0.0.1", l3.local_addr().unwrap().port())).unwrap();
    client3
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (mut srv3, _) = l3.accept().unwrap();
    let svc3 = Arc::clone(&service);
    let th3 = std::thread::spawn(move || svc3.run_camera_stream(&mut srv3, plan3));

    let (head3, mut carry3) = read_http_head_and_carry(&mut client3);
    assert_eq!(http_status_from_head(&head3), 200, "{head3}");
    let _ = read_binary_jpeg_frame(&mut client3, &mut carry3).unwrap();

    let kicked_at = Instant::now();
    service.camera_mjpeg_hub().kick_lan_viewers();
    th3.join().unwrap();
    assert!(
        kicked_at.elapsed() < Duration::from_secs(1),
        "kick_lan_viewers must actively shutdown LAN viewer socket quickly"
    );

    service.stop_camera_mjpeg_streams();
    drop(desk_stream);
}

#[test]
fn stop_session_returns_last_upstream_error_once_and_timeout_mentions_esp32() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let cam_port = listener.local_addr().unwrap().port();
    let jpeg = make_solid_jpeg(16, 16, [255, 0, 0]);
    let _cam_thread = std::thread::spawn(move || {
        if let Ok((mut sock, _)) = listener.accept() {
            let mut tmp = [0u8; 2048];
            let _ = sock.set_read_timeout(Some(Duration::from_secs(1)));
            let _ = sock.read(&mut tmp);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\n\r\n--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                jpeg.len()
            );
            let _ = sock.write_all(head.as_bytes());
            let _ = sock.write_all(&jpeg);
            let _ = sock.write_all(b"\r\n");
            let _ = sock.flush();
            // 发出首帧后停滞等待上游帧停滞超时
            std::thread::sleep(Duration::from_millis(800));
        }
    });

    let temp = tempfile::tempdir().unwrap();
    let (service, _desktop_token) = service_with_camera_env(
        &temp,
        CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![cam_port],
        },
    );
    service
        .camera_mjpeg_hub()
        .set_test_timeouts(Duration::from_secs(2), Duration::from_millis(250));

    let cam_url = format!("http://127.0.0.1:{cam_port}/stream");
    let endpoint = validate_camera_endpoint(
        &cam_url,
        &CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![cam_port],
        },
    )
    .unwrap();
    let (sid, _) = service.camera_mjpeg_hub().create_session(1, false).unwrap();
    let (desk_guard, _first) = service
        .camera_mjpeg_hub()
        .start_desktop_stream(&sid, 1, endpoint, None)
        .unwrap();

    // 等待上游 250ms 停滞超时后触发 mark_worker_finished 写入 last_failed
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if matches!(
            service.camera_mjpeg_hub().wait_next_frame(
                desk_guard.generation(),
                1,
                false,
                Duration::from_millis(50),
            ),
            moss_lan_camera::FrameWaitOutcome::Closed
        ) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "upstream stall should close stream"
        );
    }
    drop(desk_guard);

    // 其他会话 ID 调用 /stop 不得读走或消费 sid 的 last_error
    let (st_other, stop_other) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/stop",
        &serde_json::json!({ "session_id": "other-session" }),
        DESKTOP,
    );
    assert_eq!(st_other, 200, "{stop_other}");
    assert!(
        stop_other["result"].get("last_error").is_none(),
        "{stop_other}"
    );

    let (st1, stop1) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/stop",
        &serde_json::json!({ "session_id": sid }),
        DESKTOP,
    );
    assert_eq!(st1, 200, "{stop1}");
    assert_eq!(stop1["result"]["last_error"]["code"], "camera_timeout");
    assert!(
        stop1["result"]["last_error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("未收到新画面"),
        "{stop1}"
    );

    // 同一会话第二次调用 /stop 不再重复返回已消费的 last_error
    let (st2, stop2) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/stop",
        &serde_json::json!({ "session_id": sid }),
        DESKTOP,
    );
    assert_eq!(st2, 200, "{stop2}");
    assert!(stop2["result"].get("last_error").is_none(), "{stop2}");

    // 主动 stop_session 与上游报错竞态：先置 Stopped 后注入 Some(err) 也不得写入 last_failed
    let manual_gen = service
        .camera_mjpeg_hub()
        .install_busy_worker_for_test("manual-stop-race");
    let (manual_stopped, manual_err) = service.camera_mjpeg_hub().stop_session("manual-stop-race");
    assert!(manual_stopped);
    assert!(manual_err.is_none());
    service
        .camera_mjpeg_hub()
        .finish_busy_worker_with_error_for_test(
            manual_gen,
            moss_lan_camera::CameraError::new(
                504,
                "camera_timeout",
                "长时间未收到新画面，已自动断开局域网视频",
            ),
        );
    let (st3, stop3) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/stop",
        &serde_json::json!({ "session_id": "manual-stop-race" }),
        DESKTOP,
    );
    assert_eq!(st3, 200, "{stop3}");
    assert!(stop3["result"].get("last_error").is_none(), "{stop3}");

    // 建连/首帧超时提示须包含 ESP32-CAM 单观看端指引
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(50))
        .build()
        .unwrap();
    let timeout_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let timeout_port = timeout_listener.local_addr().unwrap().port();
    let _hold = std::thread::spawn(move || {
        if let Ok((_sock, _)) = timeout_listener.accept() {
            std::thread::sleep(Duration::from_millis(300));
        }
    });
    let req_err = client
        .get(format!("http://127.0.0.1:{timeout_port}/stream"))
        .send()
        .unwrap_err();
    let mapped = moss_lan_camera::test_fixtures::map_reqwest_error(&req_err);
    assert_eq!(mapped.code, "camera_timeout");
    assert!(
        mapped.message.contains("ESP32-CAM"),
        "expected ESP32-CAM single-viewer hint: {}",
        mapped.message
    );
}
