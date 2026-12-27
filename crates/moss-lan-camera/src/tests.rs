use crate::endpoint::{CameraNetworkPolicy, LocalLanSubnet, validate_camera_endpoint};
use crate::multipart::{MultipartError, MultipartParser};
use crate::test_fixtures::{MockMjpegCamera, make_solid_jpeg};
use std::net::Ipv4Addr;
use std::sync::{Arc, atomic::Ordering};
use std::time::{Duration, Instant};

#[test]
fn endpoint_ssrf_and_allowlist_matrix() {
    let policy = CameraNetworkPolicy::InjectedSubnets(vec![LocalLanSubnet {
        local_ip: Ipv4Addr::new(192, 168, 1, 50),
        netmask: Ipv4Addr::new(255, 255, 255, 0),
    }]);

    // 合法同子网 RFC1918 + 允许端口与路径
    let valid_cases = [
        (
            "http://192.168.1.23:81/stream",
            "http://192.168.1.23:81/stream",
        ),
        ("http://192.168.1.23:80/video", "http://192.168.1.23/video"),
        ("http://192.168.1.23/video", "http://192.168.1.23/video"),
        (
            "https://192.168.1.23:443/cam.mjpeg",
            "https://192.168.1.23/cam.mjpeg",
        ),
        (
            "https://192.168.1.23:8443/mjpeg/1",
            "https://192.168.1.23:8443/mjpeg/1",
        ),
        (
            "http://192.168.1.23:8080/mjpeg",
            "http://192.168.1.23:8080/mjpeg",
        ),
        (
            "http://192.168.1.23:8080/videofeed",
            "http://192.168.1.23:8080/videofeed",
        ),
        (
            "http://192.168.1.23:8080/live",
            "http://192.168.1.23:8080/live",
        ),
        (
            "HTTP://192.168.1.23:8081/stream",
            "http://192.168.1.23:8081/stream",
        ),
    ];
    for (raw, expected) in valid_cases {
        let ok = validate_camera_endpoint(raw, &policy)
            .unwrap_or_else(|e| panic!("expected valid for {raw}, got {e:?}"));
        assert_eq!(ok.canonical_url, expected);
        assert_eq!(ok.endpoint_sha256.len(), 64);
    }

    // 非法目标必须全部拦截为 400 camera_address_blocked
    let blocked_cases = [
        "",
        "ftp://192.168.1.23:81/stream",
        "http://192.168.1.50:81/stream",           // 本机自身 IP
        "http://192.168.1.0:81/stream",            // 子网网络地址
        "http://192.168.1.255:81/stream",          // 子网广播地址
        "http://192.168.2.23:81/stream",           // 不同子网
        "http://10.0.0.5:81/stream",               // 未直连的其他私网段
        "http://8.8.8.8:81/stream",                // 公网 IP
        "http://127.0.0.1:81/stream",              // 回环
        "http://169.254.169.254:80/stream",        // 云元数据 / 链路本地
        "http://100.64.0.1:8080/video",            // CGNAT
        "http://198.18.0.1:8080/video",            // TUN 基准段
        "http://[::1]:81/stream",                  // IPv6
        "http://[::ffff:192.168.1.23]:81/stream",  // IPv4-mapped IPv6
        "http://192.168.01.23:81/stream",          // 前导零八进制绕过
        "http://0xc0.168.1.23:81/stream",          // 十六进制绕过
        "http://3232235799:81/stream",             // 整数 IP 绕过
        "http://192.168.1:81/stream",              // 短 IP 绕过
        "http://cam.local:81/stream",              // .local mDNS
        "http://camera.example.com:81/stream",     // 域名
        "http://user:pass@192.168.1.23:81/stream", // 内嵌凭据
        "http://192.168.1.23:81/stream?token=1",   // 查询参数
        "http://192.168.1.23:81/stream#frag",      // 锚点
        "http://192.168.1.23:81/stream%2f1",       // 百分号编码
        "http://192.168.1.23:81\\stream",          // 反斜杠
        "http://192.168.1.23:8766/stream",         // 未允许端口（如 MOSS 自身端口）
        "http://192.168.1.23:22/stream",           // SSH 端口
        "http://192.168.1.23:081/stream",          // 端口前导零
        "http://192.168.1.23:81/",                 // 根路径
        "http://192.168.1.23:81/admin",            // 非允许路径
        "http://192.168.1.23:81/stream/",          // 尾斜杠
        "http://192.168.1.23:81/stream/../video",  // 路径穿越
    ];
    for raw in blocked_cases {
        let err = validate_camera_endpoint(raw, &policy)
            .expect_err(&format!("expected blocked for {raw}"));
        assert_eq!(err.status, 400, "wrong status for {raw}");
        assert_eq!(err.code, "camera_address_blocked", "wrong code for {raw}");
    }

    // 多网卡重叠子网：192.168.1.50/24 与 192.168.0.10/16 共存时，/24 的网络与广播地址仍必须跨网卡拦截
    let overlap_policy = CameraNetworkPolicy::InjectedSubnets(vec![
        LocalLanSubnet {
            local_ip: Ipv4Addr::new(192, 168, 1, 50),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
        },
        LocalLanSubnet {
            local_ip: Ipv4Addr::new(192, 168, 0, 10),
            netmask: Ipv4Addr::new(255, 255, 0, 0),
        },
    ]);
    assert!(validate_camera_endpoint("http://192.168.1.0:81/stream", &overlap_policy).is_err());
    assert!(validate_camera_endpoint("http://192.168.1.255:81/stream", &overlap_policy).is_err());
    assert!(validate_camera_endpoint("http://192.168.1.23:81/stream", &overlap_policy).is_ok());

    // 超宽掩码（如 192.168.x.x 配 /8 掩码）必须直接拒绝
    let wide_mask_policy = CameraNetworkPolicy::InjectedSubnets(vec![LocalLanSubnet {
        local_ip: Ipv4Addr::new(192, 168, 1, 50),
        netmask: Ipv4Addr::new(255, 0, 0, 0),
    }]);
    assert!(validate_camera_endpoint("http://192.168.1.23:81/stream", &wide_mask_policy).is_err());

    // 回归 I5：Windows 下 if-addrs 的 netmask 可能命中 /32 主机前缀，必须优先用 prefixlen=24 还原 /24
    assert_eq!(
        crate::endpoint::effective_ipv4_netmask_for_platform(
            Ipv4Addr::new(255, 255, 255, 255),
            24,
            true,
        ),
        Ipv4Addr::new(255, 255, 255, 0)
    );
    assert_eq!(
        crate::endpoint::effective_ipv4_netmask_for_platform(
            Ipv4Addr::new(255, 255, 255, 0),
            32,
            true,
        ),
        Ipv4Addr::new(255, 255, 255, 0)
    );

    // 回归 I4 / P2-I-1：VPN / TUN / 容器 / 虚拟机网桥接口必须被排除，普通物理网卡名与 Hyper-V 外部交换机名必须保留
    for excluded in [
        "utun3",
        "tun0",
        "wg0",
        "bridge100",
        "br-abcdef123456",
        "vmnet8",
        "vboxnet0",
        "veth1234abcd",
        "Tailscale",
        "Wintun Userspace Tunnel",
        "Clash",
        "vEthernet (WSL)",
        "vEthernet (Default Switch)",
        "VMware Network Adapter VMnet8",
    ] {
        assert!(
            crate::endpoint::is_excluded_tunnel_interface(excluded),
            "expected tunnel/VPN/virtual interface excluded: {excluded}"
        );
    }
    for physical in [
        "en0",
        "en1",
        "eth0",
        "wlan0",
        "Wi-Fi",
        "以太网",
        "vEthernet (External)",
    ] {
        assert!(
            !crate::endpoint::is_excluded_tunnel_interface(physical),
            "expected physical LAN interface allowed: {physical}"
        );
    }

    // 回归 P2-I-1 / P2-R2-2：Windows 友好名可被任意改名时，按 IfType（PPP=23 / PROP_VIRTUAL=53 / TUNNEL=131）与驱动描述排除；
    // Hyper-V 外部虚拟交换机持有 IPv4 网关时必须放行，无网关内部交换机仍排除，WSL / WireGuard 即使有网关也无条件排除。
    assert!(crate::endpoint::is_excluded_adapter_metadata(
        "office",
        "Generic Network Adapter",
        Some(131),
        true,
    ));
    assert!(crate::endpoint::is_excluded_adapter_metadata(
        "以太网 2",
        "Generic Network Adapter",
        Some(53),
        false,
    ));
    assert!(crate::endpoint::is_excluded_adapter_metadata(
        "work",
        "WireGuard Tunnel",
        Some(6),
        true,
    ));
    assert!(crate::endpoint::is_excluded_adapter_metadata(
        "以太网 3",
        "TAP-Windows Adapter V9",
        Some(6),
        false,
    ));
    assert!(
        !crate::endpoint::is_excluded_adapter_metadata(
            "vEthernet (External)",
            "Hyper-V Virtual Ethernet Adapter #2",
            Some(6),
            true,
        ),
        "Hyper-V 外部虚拟交换机持有 IPv4 网关，必须保留以允许物理局域网连接"
    );
    assert!(
        crate::endpoint::is_excluded_adapter_metadata(
            "vEthernet (Internal)",
            "Hyper-V Virtual Ethernet Adapter #3",
            Some(6),
            false,
        ),
        "无网关的 Hyper-V 内部交换机必须排除"
    );
    assert!(
        crate::endpoint::is_excluded_adapter_metadata(
            "vEthernet (WSL)",
            "Hyper-V Virtual Ethernet Adapter #4",
            Some(6),
            true,
        ),
        "WSL 交换机即使带网关也必须无条件排除"
    );
    assert!(!crate::endpoint::is_excluded_adapter_metadata(
        "WLAN",
        "Intel(R) Wi-Fi 6E AX211",
        Some(71),
        true,
    ));
}

#[test]
fn multipart_parser_boundaries_chunking_and_malformed_matrix() {
    let jpeg1 = make_solid_jpeg(16, 12, [220, 40, 40]);
    let jpeg2 = make_solid_jpeg(24, 18, [40, 180, 90]);

    // 1) 标准带引号 boundary + Content-Length，按 1 字节切块输入
    {
        let mut parser =
            MultipartParser::new("multipart/x-mixed-replace; boundary=\"frame\"").unwrap();
        let mut raw = Vec::new();
        raw.extend_from_slice(b"preamble text\r\n--frame\r\nContent-Type: image/jpeg\r\n");
        raw.extend_from_slice(format!("Content-Length: {}\r\n\r\n", jpeg1.len()).as_bytes());
        raw.extend_from_slice(&jpeg1);
        raw.extend_from_slice(b"\r\n--frame\r\nContent-Type: image/jpeg; charset=binary\r\n\r\n");
        raw.extend_from_slice(&jpeg2);
        raw.extend_from_slice(b"\r\n--frame--\r\n");

        let mut frames = Vec::new();
        for b in &raw {
            frames.extend(parser.push(&[*b]).unwrap());
        }
        assert!(parser.is_finished());
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].width, 16);
        assert_eq!(frames[0].height, 12);
        assert_eq!(frames[0].bytes, jpeg1);
        assert_eq!(frames[1].width, 24);
        assert_eq!(frames[1].height, 18);
        assert_eq!(frames[1].bytes, jpeg2);
    }

    // 2) Android IP Webcam 风格：boundary 头自带 `--` 且正文分隔线不重复加 `--`
    {
        let mut parser =
            MultipartParser::new("multipart/x-mixed-replace; boundary=--Ba4oTvQMY8ew04N8dcnM")
                .unwrap();
        let mut raw = Vec::new();
        raw.extend_from_slice(b"--Ba4oTvQMY8ew04N8dcnM\r\nContent-Type: image/jpeg\r\n\r\n");
        raw.extend_from_slice(&jpeg1);
        raw.extend_from_slice(b"\r\n--Ba4oTvQMY8ew04N8dcnM--\r\n");
        let frames = parser.push(&raw).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].bytes, jpeg1);
    }

    // 3) 拒绝非法 Content-Type / 缺 boundary / 重复 boundary
    assert!(MultipartParser::new("text/html; charset=utf-8").is_err());
    assert!(MultipartParser::new("multipart/x-mixed-replace").is_err());
    assert!(MultipartParser::new("multipart/x-mixed-replace; boundary=a; boundary=b").is_err());

    // 4) 拒绝非 image/jpeg（HTML/SVG 投毒）
    {
        let mut parser = MultipartParser::new("multipart/x-mixed-replace; boundary=f").unwrap();
        let bad = b"--f\r\nContent-Type: image/svg+xml\r\nContent-Length: 10\r\n\r\n<svg></svg>";
        assert!(matches!(
            parser.push(bad),
            Err(MultipartError::InvalidStream(_))
        ));
    }

    // 5) 拒绝重复且冲突的 Content-Length
    {
        let mut parser = MultipartParser::new("multipart/x-mixed-replace; boundary=f").unwrap();
        let bad =
            b"--f\r\nContent-Type: image/jpeg\r\nContent-Length: 10\r\nContent-Length: 12\r\n\r\n";
        assert!(matches!(
            parser.push(bad),
            Err(MultipartError::InvalidStream(_))
        ));
    }

    // 6) 拒绝单分片压缩编码
    {
        let mut parser = MultipartParser::new("multipart/x-mixed-replace; boundary=f").unwrap();
        let bad = b"--f\r\nContent-Type: image/jpeg\r\nContent-Encoding: gzip\r\n\r\n";
        assert!(matches!(
            parser.push(bad),
            Err(MultipartError::InvalidStream(_))
        ));
    }

    // 7) 拒绝超过 2 MiB 的 Content-Length（立即返回 FrameTooLarge）
    {
        let mut parser = MultipartParser::new("multipart/x-mixed-replace; boundary=f").unwrap();
        let bad = b"--f\r\nContent-Type: image/jpeg\r\nContent-Length: 2097153\r\n\r\n";
        assert_eq!(parser.push(bad).unwrap_err(), MultipartError::FrameTooLarge);
    }

    // 8) 拒绝超过 8 KiB 的分片头部
    {
        let mut parser = MultipartParser::new("multipart/x-mixed-replace; boundary=f").unwrap();
        let mut bad = b"--f\r\nX-Pad: ".to_vec();
        bad.extend(vec![b'a'; 9000]);
        assert!(matches!(
            parser.push(&bad),
            Err(MultipartError::InvalidStream(_))
        ));
    }

    // 9) 拒绝伪造 SOI/EOI 的损坏 JPEG
    {
        let mut parser = MultipartParser::new("multipart/x-mixed-replace; boundary=f").unwrap();
        let fake_jpeg = b"\xff\xd8NOT_A_REAL_JPEG_BODY\xff\xd9";
        let mut raw = b"--f\r\nContent-Type: image/jpeg\r\n".to_vec();
        raw.extend_from_slice(format!("Content-Length: {}\r\n\r\n", fake_jpeg.len()).as_bytes());
        raw.extend_from_slice(fake_jpeg);
        assert!(matches!(
            parser.push(&raw),
            Err(MultipartError::InvalidStream(_))
        ));
    }

    // 10) 拒绝小体积高分辨率解压炸弹（4200x16 纯色 JPEG 体积 < 2 MiB，但单边超过 4096）
    {
        let bomb_jpeg = make_solid_jpeg(4200, 16, [10, 20, 30]);
        assert!(bomb_jpeg.len() < 100 * 1024);
        let mut parser = MultipartParser::new("multipart/x-mixed-replace; boundary=f").unwrap();
        let mut raw = b"--f\r\nContent-Type: image/jpeg\r\n".to_vec();
        raw.extend_from_slice(format!("Content-Length: {}\r\n\r\n", bomb_jpeg.len()).as_bytes());
        raw.extend_from_slice(&bomb_jpeg);
        assert!(matches!(
            parser.push(&raw),
            Err(MultipartError::InvalidStream(_))
        ));
    }

    // 11) 无 Content-Length 推流端帧尾多带 1 组空行（\r\n\r\n--boundary）且流以无尾换行 `--f--` 结束
    {
        let mut parser = MultipartParser::new("multipart/x-mixed-replace; boundary=f").unwrap();
        let mut raw = b"--f\r\nContent-Type: image/jpeg\r\n\r\n".to_vec();
        raw.extend_from_slice(&jpeg1);
        raw.extend_from_slice(b"\r\n\r\n--f--");
        let frames1 = parser.push(&raw).unwrap();
        assert!(frames1.is_empty(), "bare --f-- waits for EOL or EOF");
        let frames2 = parser.finish_eof().unwrap();
        assert_eq!(frames2.len(), 1);
        assert_eq!(frames2[0].bytes, jpeg1);
        assert!(parser.is_finished());
    }

    // 12) 分块无关性：`--f--X` 无论单块还是在 `--f--` 处劈成两块，均不得误判为 EndStream
    {
        let mut p_single = MultipartParser::new("multipart/x-mixed-replace; boundary=f").unwrap();
        let mut p_split = MultipartParser::new("multipart/x-mixed-replace; boundary=f").unwrap();
        let head = format!(
            "--f\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
            jpeg1.len()
        );
        let mut payload = head.into_bytes();
        payload.extend_from_slice(&jpeg1);
        payload.extend_from_slice(b"\r\n--f--X\r\n");
        assert!(p_single.push(&payload).is_err());

        let split_at = payload.len() - 3; // 正好落在 `--f--` 后、`X` 前
        let _ = p_split.push(&payload[..split_at]).unwrap();
        assert!(
            !p_split.is_finished(),
            "不得在未见下一字节前提前判定 EndStream"
        );
        assert!(p_split.push(&payload[split_at..]).is_err());
    }
}

#[test]
fn start_desktop_stream_aborts_cleanly_on_stop_all_and_stop_session_during_wait() {
    // 回归 R1 Blocker #1：确定性复现旧上游尚未退出（worker_exited=false）时，
    // 新会话在 wait_timeout 释放锁窗口内收到 stop_all / stop_session，必须立刻返回 410 且 0 次新连上游。
    let frame = make_solid_jpeg(16, 16, [80, 140, 220]);
    let cam = MockMjpegCamera::start(frame.clone(), frame, Duration::from_millis(60));
    let policy = CameraNetworkPolicy::TestLoopback {
        allowed_ports: vec![cam.port],
    };
    let endpoint =
        validate_camera_endpoint(&format!("http://127.0.0.1:{}/stream", cam.port), &policy)
            .unwrap();
    let hub = Arc::new(crate::stream::CameraMjpegHub::new());

    // 场景 A：旧 worker 未退出期间调用 stop_all()（模拟托盘隐藏或 Forget）
    let old_gen_a = hub.install_busy_worker_for_test("old-a");
    let (sid_a, _) = hub.create_session(1, true).unwrap();
    let hub_a = Arc::clone(&hub);
    let ep_a = endpoint.clone();
    let sid_a_bg = sid_a.clone();
    let handle_a = std::thread::spawn(move || hub_a.start_desktop_stream(&sid_a_bg, 1, ep_a, None));

    let wait_start = Instant::now();
    while !hub.is_starting_session(&sid_a) {
        assert!(wait_start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    }
    hub.stop_all();
    hub.finish_busy_worker_for_test(old_gen_a);
    let err_a = handle_a
        .join()
        .unwrap()
        .err()
        .expect("stop_all during wait_timeout must abort new session");
    assert_eq!(err_a.status, 410);
    assert_eq!(err_a.code, "camera_session_expired");
    assert_eq!(cam.connections.load(Ordering::Acquire), 0);

    // 场景 B：旧 worker 未退出期间调用 stop_session(sid_b)（模拟用户点击取消连接）
    let old_gen_b = hub.install_busy_worker_for_test("old-b");
    let (sid_b, _) = hub.create_session(1, true).unwrap();
    let hub_b = Arc::clone(&hub);
    let ep_b = endpoint.clone();
    let sid_b_bg = sid_b.clone();
    let handle_b = std::thread::spawn(move || hub_b.start_desktop_stream(&sid_b_bg, 1, ep_b, None));

    let wait_start_b = Instant::now();
    while !hub.is_starting_session(&sid_b) {
        assert!(wait_start_b.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    }
    let (stopped_b, last_err_b) = hub.stop_session(&sid_b);
    assert!(
        stopped_b,
        "stop_session must cancel in-flight starting session"
    );
    assert!(last_err_b.is_none());
    hub.finish_busy_worker_for_test(old_gen_b);
    let err_b = handle_b
        .join()
        .unwrap()
        .err()
        .expect("stop_session during wait_timeout must abort new session");
    assert_eq!(err_b.status, 410);
    assert_eq!(err_b.code, "camera_session_expired");
    assert_eq!(cam.connections.load(Ordering::Acquire), 0);
}
