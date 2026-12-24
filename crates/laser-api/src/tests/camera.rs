//! 局域网 MJPEG 摄像头代理安全白名单、解析器、凭据隔离与真实 TCP 流式集成测试（Phase 2 / r118）。
//!
//! 全部上游与后端均为进程内临时回环桩与临时目录，不访问真实局域网设备或外部网络。

use super::*;
use crate::camera::endpoint::{CameraNetworkPolicy, LocalLanSubnet, validate_camera_endpoint};
use crate::camera::multipart::{MultipartError, MultipartParser};
use image::{Rgb, RgbImage};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DESKTOP: laser_contracts::CallerContext = laser_contracts::CallerContext::Desktop;

fn make_solid_jpeg(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let img = RgbImage::from_pixel(width, height, Rgb(rgb));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

fn service_with_camera_env(
    temp: &tempfile::TempDir,
    policy: CameraNetworkPolicy,
) -> (Arc<ApiService>, String) {
    let db = laser_runtime::RuntimeDb::open(temp.path().join("runtime.db")).unwrap();
    let auth = Arc::new(AuthManager::with_runtime_path(temp.path().to_path_buf()));
    let service = Arc::new(
        ApiService::new(
            test_loopback_settings(),
            laser_contracts::builtin_material_library(),
        )
        .with_runtime_path(temp.path().to_path_buf())
        .with_runtime_db(Arc::new(Mutex::new(db)))
        .with_auth(auth)
        .with_camera_network_policy(policy),
    );
    let desktop_token = service.enable_desktop_session().unwrap();
    (service, desktop_token)
}

fn spawn_api_http_server(service: Arc<ApiService>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let _ = ApiService::serve(listener, service);
    });
    port
}

fn read_http_head_and_carry(stream: &mut TcpStream) -> (String, Vec<u8>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = stream.read(&mut chunk).unwrap();
        assert!(n > 0, "unexpected EOF while reading HTTP response head");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos]).to_string();
            let carry = buf[pos + 4..].to_vec();
            return (head, carry);
        }
    }
}

fn read_exact_with_carry(
    stream: &mut TcpStream,
    carry: &mut Vec<u8>,
    n: usize,
) -> std::io::Result<Vec<u8>> {
    while carry.len() < n {
        let mut tmp = [0u8; 4096];
        let got = stream.read(&mut tmp)?;
        if got == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "stream closed before reading expected bytes",
            ));
        }
        carry.extend_from_slice(&tmp[..got]);
    }
    let out = carry.drain(..n).collect();
    Ok(out)
}

fn read_binary_jpeg_frame(stream: &mut TcpStream, carry: &mut Vec<u8>) -> std::io::Result<Vec<u8>> {
    let len_bytes = read_exact_with_carry(stream, carry, 4)?;
    let len = u32::from_be_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]]) as usize;
    assert!(len > 0 && len <= 2 * 1024 * 1024, "invalid frame len {len}");
    read_exact_with_carry(stream, carry, len)
}

fn http_status_from_head(head: &str) -> u16 {
    head.lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0)
}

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
        crate::camera::endpoint::effective_ipv4_netmask_for_platform(
            Ipv4Addr::new(255, 255, 255, 255),
            24,
            true,
        ),
        Ipv4Addr::new(255, 255, 255, 0)
    );
    assert_eq!(
        crate::camera::endpoint::effective_ipv4_netmask_for_platform(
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
            crate::camera::endpoint::is_excluded_tunnel_interface(excluded),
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
            !crate::camera::endpoint::is_excluded_tunnel_interface(physical),
            "expected physical LAN interface allowed: {physical}"
        );
    }

    // 回归 P2-I-1 / P2-R2-2：Windows 友好名可被任意改名时，按 IfType（PPP=23 / PROP_VIRTUAL=53 / TUNNEL=131）与驱动描述排除；
    // Hyper-V 外部虚拟交换机持有 IPv4 网关时必须放行，无网关内部交换机仍排除，WSL / WireGuard 即使有网关也无条件排除。
    assert!(crate::camera::endpoint::is_excluded_adapter_metadata(
        "office",
        "Generic Network Adapter",
        Some(131),
        true,
    ));
    assert!(crate::camera::endpoint::is_excluded_adapter_metadata(
        "以太网 2",
        "Generic Network Adapter",
        Some(53),
        false,
    ));
    assert!(crate::camera::endpoint::is_excluded_adapter_metadata(
        "work",
        "WireGuard Tunnel",
        Some(6),
        true,
    ));
    assert!(crate::camera::endpoint::is_excluded_adapter_metadata(
        "以太网 3",
        "TAP-Windows Adapter V9",
        Some(6),
        false,
    ));
    assert!(
        !crate::camera::endpoint::is_excluded_adapter_metadata(
            "vEthernet (External)",
            "Hyper-V Virtual Ethernet Adapter #2",
            Some(6),
            true,
        ),
        "Hyper-V 外部虚拟交换机持有 IPv4 网关，必须保留以允许物理局域网连接"
    );
    assert!(
        crate::camera::endpoint::is_excluded_adapter_metadata(
            "vEthernet (Internal)",
            "Hyper-V Virtual Ethernet Adapter #3",
            Some(6),
            false,
        ),
        "无网关的 Hyper-V 内部交换机必须排除"
    );
    assert!(
        crate::camera::endpoint::is_excluded_adapter_metadata(
            "vEthernet (WSL)",
            "Hyper-V Virtual Ethernet Adapter #4",
            Some(6),
            true,
        ),
        "WSL 交换机即使带网关也必须无条件排除"
    );
    assert!(!crate::camera::endpoint::is_excluded_adapter_metadata(
        "WLAN",
        "Intel(R) Wi-Fi 6E AX211",
        Some(71),
        true,
    ));
}

/// 第一次 `SecPolicyCreateSSL` 会扫可执行文件所在目录。测试二进制在
/// `target/debug/deps`，目录很大时这一次要好几秒，3 秒抓拍预算和 5 秒读超时
/// 会被耗完，自签证书就被看成超时。安装后的应用是正常的 .app，这一步是瞬间的。
/// 计时开始前先做完这一次，后面的断言仍然只接受「证书不受信任」。
fn warm_macos_ssl_policy_bundle_lookup() {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "CoreFoundation", kind = "framework")]
        unsafe extern "C" {
            fn CFRelease(cf: *const std::ffi::c_void);
        }
        #[link(name = "Security", kind = "framework")]
        unsafe extern "C" {
            fn SecPolicyCreateSSL(
                server: u8,
                hostname: *const std::ffi::c_void,
            ) -> *const std::ffi::c_void;
        }
        unsafe {
            let policy = SecPolicyCreateSSL(1, std::ptr::null());
            if !policy.is_null() {
                CFRelease(policy);
            }
        }
    }
}

#[test]
fn https_self_signed_camera_returns_tls_untrusted_without_sending_credentials() {
    warm_macos_ssl_policy_bundle_lookup();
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

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let saw_http_request = Arc::new(AtomicBool::new(false));
    let saw_req_bg = Arc::clone(&saw_http_request);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let server_thread = std::thread::spawn(move || {
        let _ = listener.set_nonblocking(true);
        while !stop_bg.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((sock, _)) => {
                    let _ = sock.set_nonblocking(false);
                    let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
                    if let Ok(conn) = rustls::ServerConnection::new(Arc::clone(&server_cfg)) {
                        let mut tls = rustls::StreamOwned::new(conn, sock);
                        let mut buf = [0u8; 2048];
                        if let Ok(n) = tls.read(&mut buf)
                            && n > 0
                        {
                            saw_req_bg.store(true, Ordering::Release);
                        }
                    }
                    break;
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
            allowed_ports: vec![port],
        },
    );
    let url = format!("https://127.0.0.1:{port}/stream");
    let (st, save_body) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": url,
            "credentials": {
                "action": "set",
                "username": "cam_admin",
                "password": "synthetic-secret-password"
            }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "save https camera failed: {save_body}");
    let rev = save_body["result"]["revision"].as_u64().unwrap();
    let (st, sess_body) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/session",
        &serde_json::json!({
            "expected_revision": rev,
            "share_lan": false
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "create https session failed: {sess_body}");
    let session_id = sess_body["result"]["session_id"].as_str().unwrap();

    let api_port = spawn_api_http_server(Arc::clone(&service));
    let mut client = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let payload = serde_json::json!({ "session_id": session_id }).to_string();
    write!(
        client,
        "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nX-MOSS-Desktop-Session: {desktop_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    )
    .unwrap();
    let (head, body) = read_http_head_and_carry(&mut client);
    let mut rest = body;
    let _ = client.read_to_end(&mut rest);
    let json: serde_json::Value = serde_json::from_slice(&rest).unwrap();
    assert_eq!(http_status_from_head(&head), 502, "head={head} body={json}");
    assert_eq!(
        json["detail"]["error_code"], "camera_tls_untrusted",
        "unexpected body: {json}"
    );
    assert!(
        !saw_http_request.load(Ordering::Acquire),
        "自签证书握手阶段必须直接失败，严禁向未信任上游发送 Authorization 请求头"
    );
    stop.store(true, Ordering::Release);
    let _ = server_thread.join();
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
fn settings_credentials_isolation_revision_and_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let policy = CameraNetworkPolicy::InjectedSubnets(vec![LocalLanSubnet {
        local_ip: Ipv4Addr::new(192, 168, 1, 50),
        netmask: Ipv4Addr::new(255, 255, 255, 0),
    }]);
    let (service, _) = service_with_camera_env(&temp, policy);

    // 初始未配置
    let (st, body) = service.dispatch_json(
        "GET",
        "/api/camera/mjpeg/settings",
        &serde_json::Value::Null,
        DESKTOP,
    );
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["result"]["configured"], false);
    assert_eq!(body["result"]["revision"], 0);

    // 拒绝查询参数
    let (st, body) = service.dispatch_json(
        "GET",
        "/api/camera/mjpeg/settings?url=http://192.168.1.23:81/stream",
        &serde_json::Value::Null,
        DESKTOP,
    );
    assert_eq!(st, 400, "{body}");

    // 拒绝明文 HTTP 保存凭据
    let (st, body) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": "http://192.168.1.23:81/stream",
            "credentials": { "action": "set", "username": "cam", "password": "secret" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 400, "{body}");
    assert_eq!(
        body["detail"]["error_code"],
        "camera_credentials_require_https"
    );

    // 拒绝重复 JSON 键
    let dup_raw = service.dispatch_authenticated(
        "POST",
        "/api/camera/mjpeg/settings",
        br#"{"action":"save","action":"forget","expected_revision":0}"#,
        &DESKTOP,
        None,
    );
    let dup_json = parse_json_response(&dup_raw);
    assert_eq!(dup_json["success"], false);
    assert_eq!(dup_json["detail"]["error_code"], "invalid_settings");

    // 保存 HTTPS + Basic Auth，核实 settings.json 绝不含明文凭据且 GET 不返回凭据
    let (st, body) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": "https://192.168.1.23:8443/stream",
            "credentials": { "action": "set", "username": "cam_user", "password": "cam_super_secret" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["result"]["configured"], true);
    assert_eq!(body["result"]["auth"], "basic");
    assert_eq!(body["result"]["has_credentials"], true);
    assert_eq!(body["result"]["revision"], 1);
    assert!(!body.to_string().contains("cam_super_secret"));
    assert!(!body.to_string().contains("cam_user"));

    let settings_text = std::fs::read_to_string(temp.path().join("settings.json")).unwrap();
    assert!(!settings_text.contains("cam_super_secret"));
    assert!(!settings_text.contains("cam_user"));

    // 并发版本冲突 -> 409
    let (st, body) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": "http://192.168.1.24:81/stream",
            "credentials": { "action": "clear" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 409, "{body}");
    assert_eq!(body["detail"]["error_code"], "camera_config_changed");

    // 换地址时用 credentials: keep -> 拒绝（绝不把旧凭据带给新地址）
    let (st, body) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 1,
            "url": "https://192.168.1.24:8443/stream",
            "credentials": { "action": "keep" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 400, "{body}");

    // 同地址 keep -> 成功并推进 revision 至 2
    let (st, body) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 1,
            "url": "https://192.168.1.23:8443/stream",
            "credentials": { "action": "keep" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["result"]["revision"], 2);
    assert_eq!(body["result"]["has_credentials"], true);

    // 删除底层 secret 后，auth=basic 创建会话必须 fail-closed 拒绝（绝不降级匿名），但 GET /settings 暴露可恢复状态
    {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        db.delete_secret(crate::camera::CAMERA_MJPEG_SECRET_KEY)
            .unwrap();
    }
    let (st, body) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/session",
        &serde_json::json!({ "expected_revision": 2, "share_lan": false }),
        DESKTOP,
    );
    assert_eq!(st, 400, "{body}");
    assert_eq!(body["detail"]["error_code"], "invalid_settings");

    // 底层 secret 损坏时：POST /session 依然 400 fail-closed，但 GET /settings 返回 corrupted=true 供桌面清除或重写恢复
    {
        let db = service.runtime_db.as_ref().unwrap().lock().unwrap();
        db.set_secret(
            crate::camera::CAMERA_MJPEG_SECRET_KEY,
            "{not-valid-json",
            1.0,
        )
        .unwrap();
    }
    let (st, view_body) = service.dispatch_json(
        "GET",
        "/api/camera/mjpeg/settings",
        &serde_json::Value::Null,
        DESKTOP,
    );
    assert_eq!(st, 200, "{view_body}");
    assert_eq!(view_body["result"]["corrupted"], true);
    assert_eq!(view_body["result"]["revision"], 2);
    let (st, sess_err) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/session",
        &serde_json::json!({ "expected_revision": 2, "share_lan": false }),
        DESKTOP,
    );
    assert_eq!(st, 400, "{sess_err}");

    // Forget 清除配置并推进 revision 至 3
    let (st, body) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({ "action": "forget", "expected_revision": 2 }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["result"]["configured"], false);
    assert_eq!(body["result"]["revision"], 3);

    // 仅 camera_mjpeg 子字段损坏（根 settings.json 合法）：POST /session 仍 400 fail-closed，
    // GET /settings 报 corrupted=true + revision，且 POST /settings 拒 keep 但允许 forget/save 自愈
    laser_runtime::settings_store::update(
        &laser_runtime::settings_store::settings_path(temp.path()),
        |root| {
            root.insert(
                crate::camera::CAMERA_MJPEG_SETTINGS_KEY.to_owned(),
                serde_json::json!({ "version": 99, "revision": 7 }),
            );
            Ok(())
        },
    )
    .unwrap();
    let (st, sub_view) = service.dispatch_json(
        "GET",
        "/api/camera/mjpeg/settings",
        &serde_json::Value::Null,
        DESKTOP,
    );
    assert_eq!(st, 200, "{sub_view}");
    assert_eq!(sub_view["result"]["corrupted"], true);
    assert_eq!(sub_view["result"]["revision"], 7);
    let (st, _) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/session",
        &serde_json::json!({ "expected_revision": 7, "share_lan": false }),
        DESKTOP,
    );
    assert_eq!(st, 400);
    let (st, keep_err) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 7,
            "url": "http://192.168.1.23:81/stream",
            "credentials": { "action": "keep" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 400, "{keep_err}");
    let (st, healed) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({ "action": "forget", "expected_revision": 7 }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{healed}");
    assert_eq!(healed["result"]["revision"], 8);

    // 损坏根 settings.json -> 全链路严格 fail-closed 400
    std::fs::write(temp.path().join("settings.json"), "{broken json").unwrap();
    let (st, body) = service.dispatch_json(
        "GET",
        "/api/camera/mjpeg/settings",
        &serde_json::Value::Null,
        DESKTOP,
    );
    assert_eq!(st, 400, "{body}");
    assert_eq!(body["detail"]["error_code"], "invalid_settings");
}

#[test]
fn caller_context_matrix_enforces_desktop_only_on_control_routes() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _) = service_with_camera_env(&temp, CameraNetworkPolicy::SystemLan);

    let non_desktop_callers = [
        laser_contracts::CallerContext::Loopback,
        laser_contracts::CallerContext::Lan {
            pairing_id: "pair-1".into(),
        },
        laser_contracts::CallerContext::Voice {
            device_id: "dev-1".into(),
            session_id: "sess-1".into(),
        },
        laser_contracts::CallerContext::McpBridge,
        laser_contracts::CallerContext::Gateway {
            session_id: "gw-1".into(),
        },
        laser_contracts::CallerContext::Approval {
            approval_id: "ap-1".into(),
        },
    ];

    for caller in non_desktop_callers {
        for (method, path, payload) in [
            ("GET", "/api/camera/mjpeg/settings", serde_json::Value::Null),
            (
                "POST",
                "/api/camera/mjpeg/settings",
                serde_json::json!({"action": "forget", "expected_revision": 0}),
            ),
            (
                "POST",
                "/api/camera/mjpeg/session",
                serde_json::json!({"expected_revision": 0, "share_lan": false}),
            ),
            (
                "POST",
                "/api/camera/mjpeg/stop",
                serde_json::json!({"session_id": "abc"}),
            ),
        ] {
            let (st, body) = service.dispatch_json(method, path, &payload, caller.clone());
            assert_eq!(
                st, 403,
                "expected 403 for {caller:?} on {method} {path}, got {st}: {body}"
            );
        }
    }
}

/// 进程内伪造局域网 MJPEG 上游服务器：记录收到的请求头并持续推送合法 multipart JPEG 帧。
struct MockMjpegCamera {
    port: u16,
    stop: Arc<AtomicBool>,
    received_headers: Arc<Mutex<Vec<String>>>,
    connections: Arc<AtomicUsize>,
}

impl MockMjpegCamera {
    fn start(frame_a: Vec<u8>, frame_b: Vec<u8>, interval: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let received_headers = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));

        let stop_bg = Arc::clone(&stop);
        let headers_bg = Arc::clone(&received_headers);
        let conns_bg = Arc::clone(&connections);
        std::thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            while !stop_bg.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut sock, _)) => {
                        conns_bg.fetch_add(1, Ordering::AcqRel);
                        let stop_conn = Arc::clone(&stop_bg);
                        let headers_conn = Arc::clone(&headers_bg);
                        let f1 = frame_a.clone();
                        let f2 = frame_b.clone();
                        std::thread::spawn(move || {
                            let _ = sock.set_nonblocking(false);
                            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
                            let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
                            let mut raw = Vec::new();
                            let mut buf = [0u8; 4096];
                            while raw.len() < 4096 {
                                match sock.read(&mut buf) {
                                    Ok(0) => break,
                                    Ok(n) => {
                                        raw.extend_from_slice(&buf[..n]);
                                        if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                                            break;
                                        }
                                    }
                                    Err(_) => break,
                                }
                            }
                            if !raw.is_empty() {
                                headers_conn
                                    .lock()
                                    .unwrap()
                                    .push(String::from_utf8_lossy(&raw).to_string());
                            }
                            let head = "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=mossframe\r\nConnection: close\r\n\r\n";
                            if sock.write_all(head.as_bytes()).is_err() {
                                return;
                            }
                            let mut idx = 0usize;
                            while !stop_conn.load(Ordering::Acquire) {
                                let frame = if idx.is_multiple_of(2) { &f1 } else { &f2 };
                                idx += 1;
                                let part_head = format!(
                                    "--mossframe\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                                    frame.len()
                                );
                                if sock.write_all(part_head.as_bytes()).is_err()
                                    || sock.write_all(frame).is_err()
                                    || sock.write_all(b"\r\n").is_err()
                                    || sock.flush().is_err()
                                {
                                    break;
                                }
                                std::thread::sleep(interval);
                            }
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            stop,
            received_headers,
            connections,
        }
    }
}

impl Drop for MockMjpegCamera {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[test]
fn real_tcp_desktop_stream_lifecycle_stop_and_non_interference() {
    let frame_a = make_solid_jpeg(32, 24, [240, 30, 30]);
    let frame_b = make_solid_jpeg(32, 24, [30, 210, 80]);
    let cam = MockMjpegCamera::start(frame_a.clone(), frame_b.clone(), Duration::from_millis(45));

    let temp = tempfile::tempdir().unwrap();
    let (service, desktop_token) = service_with_camera_env(
        &temp,
        CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![cam.port],
        },
    );
    let api_port = spawn_api_http_server(Arc::clone(&service));
    let cam_url = format!("http://127.0.0.1:{}/stream", cam.port);

    // 1) 保存配置并创建一次性会话
    let (st, save_resp) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": cam_url,
            "credentials": { "action": "clear" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{save_resp}");
    let rev = save_resp["result"]["revision"].as_u64().unwrap();

    let (st, sess_resp) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/session",
        &serde_json::json!({ "expected_revision": rev, "share_lan": false }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{sess_resp}");
    let session_id = sess_resp["result"]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 2) 未带桌面会话头访问 POST /stream -> 403 desktop_session_required
    {
        let mut s = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let body = format!("{{\"session_id\":\"{session_id}\"}}");
        let req = format!(
            "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        let (head, _) = read_http_head_and_carry(&mut s);
        assert_eq!(http_status_from_head(&head), 403, "{head}");
    }

    // 3) 非法 Origin 访问 POST /stream -> 403 origin_not_allowed
    {
        let mut s = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let body = format!("{{\"session_id\":\"{session_id}\"}}");
        let req = format!(
            "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nOrigin: http://evil.example\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        let (head, _) = read_http_head_and_carry(&mut s);
        assert_eq!(http_status_from_head(&head), 403, "{head}");
    }

    // 4) 合法桌面端打开二进制视频流并接收至少 2 帧完整 JPEG
    let mut stream = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let body = format!("{{\"session_id\":\"{session_id}\"}}");
    let req = format!(
        "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).unwrap();

    let (head, mut carry) = read_http_head_and_carry(&mut stream);
    assert_eq!(http_status_from_head(&head), 200, "{head}");
    let head_lower = head.to_ascii_lowercase();
    assert!(head_lower.contains("content-type: application/octet-stream"));
    assert!(head_lower.contains("cache-control: no-store"));
    assert!(head_lower.contains("x-content-type-options: nosniff"));
    assert!(head_lower.contains("connection: close"));

    let got1 = read_binary_jpeg_frame(&mut stream, &mut carry).unwrap();
    let got2 = read_binary_jpeg_frame(&mut stream, &mut carry).unwrap();
    assert!(got1 == frame_a || got1 == frame_b);
    assert!(got2 == frame_a || got2 == frame_b);

    // 确认上游绝未收到 MOSS 桌面会话或 Bearer 头
    let upstream_reqs = cam.received_headers.lock().unwrap().clone();
    assert_eq!(upstream_reqs.len(), 1);
    let up_lower = upstream_reqs[0].to_ascii_lowercase();
    assert!(!up_lower.contains("x-moss-desktop-session"));
    assert!(!up_lower.contains("authorization:"));

    // 5) 重放同一个 session_id -> 410 camera_session_expired
    {
        let mut s = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let (h, _) = read_http_head_and_carry(&mut s);
        assert_eq!(http_status_from_head(&h), 410, "{h}");
    }

    // 6) 流活跃期间常规 HTTP（如 /api/health）不受阻塞
    {
        let mut s = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let health_req = format!(
            "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nConnection: close\r\n\r\n"
        );
        s.write_all(health_req.as_bytes()).unwrap();
        let (h, _) = read_http_head_and_carry(&mut s);
        assert_eq!(http_status_from_head(&h), 200, "{h}");
    }

    // 7) 调用 POST /stop 后流连接干净结束
    let (st, stop_resp) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/stop",
        &serde_json::json!({ "session_id": session_id }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{stop_resp}");
    assert_eq!(stop_resp["result"]["stopped"], true);

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if read_binary_jpeg_frame(&mut stream, &mut carry).is_err() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "desktop stream did not close after /stop"
        );
    }
    assert_eq!(cam.connections.load(Ordering::Acquire), 1);
}

#[test]
fn upstream_error_mapping_auth_redirect_invalid_and_stall_timeout() {
    fn spawn_one_shot_upstream(
        response_bytes: Vec<u8>,
        stall_after_accept: Option<Duration>,
    ) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut tmp = [0u8; 2048];
                let _ = sock.set_read_timeout(Some(Duration::from_secs(1)));
                let _ = sock.read(&mut tmp);
                if let Some(delay) = stall_after_accept {
                    std::thread::sleep(delay);
                    return;
                }
                let _ = sock.write_all(&response_bytes);
                let _ = sock.flush();
            }
        });
        port
    }

    let cases: [(&str, Vec<u8>, Option<Duration>, u16, &str); 4] = [
        (
            "401 auth failed",
            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            None,
            502,
            "camera_auth_failed",
        ),
        (
            "302 redirect rejected",
            b"HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            None,
            502,
            "camera_invalid_stream",
        ),
        (
            "200 non-multipart html",
            b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 13\r\nConnection: close\r\n\r\n<html></html>".to_vec(),
            None,
            502,
            "camera_invalid_stream",
        ),
        (
            "first frame stall timeout",
            Vec::new(),
            Some(Duration::from_millis(900)),
            504,
            "camera_timeout",
        ),
    ];

    for (label, raw_resp, stall, expected_status, expected_code) in cases {
        let cam_port = spawn_one_shot_upstream(raw_resp, stall);
        let temp = tempfile::tempdir().unwrap();
        let (service, desktop_token) = service_with_camera_env(
            &temp,
            CameraNetworkPolicy::TestLoopback {
                allowed_ports: vec![cam_port],
            },
        );
        service
            .camera_mjpeg_hub()
            .set_test_timeouts(Duration::from_millis(300), Duration::from_millis(300));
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
        assert_eq!(st, 200, "{label}: {save}");
        let rev = save["result"]["revision"].as_u64().unwrap();
        let (st, sess) = service.dispatch_json(
            "POST",
            "/api/camera/mjpeg/session",
            &serde_json::json!({ "expected_revision": rev, "share_lan": false }),
            DESKTOP,
        );
        assert_eq!(st, 200, "{label}: {sess}");
        let sid = sess["result"]["session_id"].as_str().unwrap();

        let mut s = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let body = format!("{{\"session_id\":\"{sid}\"}}");
        let req = format!(
            "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut resp_buf = Vec::new();
        let _ = s.read_to_end(&mut resp_buf);
        let head = String::from_utf8_lossy(&resp_buf);
        assert_eq!(
            http_status_from_head(&head),
            expected_status,
            "{label}: {head}"
        );
        let json = parse_json_response(&resp_buf);
        assert_eq!(
            json["detail"]["error_code"], expected_code,
            "{label}: {json}"
        );
    }
}

#[test]
fn lan_share_opt_in_single_phone_busy_and_token_revoke_cutoff() {
    let frame_a = make_solid_jpeg(20, 20, [20, 120, 240]);
    let frame_b = make_solid_jpeg(20, 20, [240, 200, 20]);
    let cam = MockMjpegCamera::start(frame_a.clone(), frame_b.clone(), Duration::from_millis(40));

    let temp = tempfile::tempdir().unwrap();
    let (service, desktop_token) = service_with_camera_env(
        &temp,
        CameraNetworkPolicy::TestLoopback {
            allowed_ports: vec![cam.port],
        },
    );
    let api_port = spawn_api_http_server(Arc::clone(&service));

    // 配对一台手机拿到有效 Bearer token
    let auth = service.auth.as_ref().unwrap();
    let ch = auth.issue_code(1_000).unwrap();
    let (paired_token, _pairing_id) = auth.pair("192.168.1.88", &ch.code, 1_010).unwrap();

    // 1) 未开流时，已配对手机 GET /stream 必须返回 409 camera_not_streaming（绝不自行拉上游）
    let raw_lan_get = format!(
        "GET /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 192.168.1.50:{api_port}\r\nAuthorization: Bearer {paired_token}\r\nConnection: close\r\n\r\n"
    );
    match service.try_prepare_camera_stream(raw_lan_get.as_bytes(), false) {
        Some(Err(resp)) => {
            let bytes = resp.into_bytes();
            let json = parse_json_response(&bytes);
            assert_eq!(json["detail"]["error_code"], "camera_not_streaming");
        }
        other => panic!("expected 409 camera_not_streaming, got {}", other.is_some()),
    }
    assert_eq!(cam.connections.load(Ordering::Acquire), 0);

    // 2) 保存配置，桌面先以 share_lan: false 开流 -> 手机必须拿到 403 camera_sharing_disabled
    let (st, save) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": format!("http://127.0.0.1:{}/stream", cam.port),
            "credentials": { "action": "clear" }
        }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{save}");
    let rev = save["result"]["revision"].as_u64().unwrap();

    let (st, s1) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/session",
        &serde_json::json!({ "expected_revision": rev, "share_lan": false }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{s1}");
    let sid1 = s1["result"]["session_id"].as_str().unwrap().to_owned();

    let mut desk_stream = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
    desk_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let body1 = format!("{{\"session_id\":\"{sid1}\"}}");
    let req1 = format!(
        "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body1}",
        body1.len()
    );
    desk_stream.write_all(req1.as_bytes()).unwrap();
    let (h1, mut c1) = read_http_head_and_carry(&mut desk_stream);
    assert_eq!(http_status_from_head(&h1), 200, "{h1}");
    let _ = read_binary_jpeg_frame(&mut desk_stream, &mut c1).unwrap();
    assert!(!service.camera_mjpeg_hub().is_lan_sharing_active());

    match service.try_prepare_camera_stream(raw_lan_get.as_bytes(), false) {
        Some(Err(resp)) => {
            let bytes = resp.into_bytes();
            let json = parse_json_response(&bytes);
            assert_eq!(json["detail"]["error_code"], "camera_sharing_disabled");
        }
        _ => panic!("expected 403 camera_sharing_disabled"),
    }

    // 停掉未分享的流
    let _ = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/stop",
        &serde_json::json!({ "session_id": sid1 }),
        DESKTOP,
    );
    drop(desk_stream);

    // 3) 桌面以 share_lan: true 开流 -> 第 1 台已配对手机订阅成功，第 2 台拿 429 camera_busy
    let (st, s2) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/session",
        &serde_json::json!({ "expected_revision": rev, "share_lan": true }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{s2}");
    let sid2 = s2["result"]["session_id"].as_str().unwrap().to_owned();

    let mut desk_stream2 = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
    desk_stream2
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let body2 = format!("{{\"session_id\":\"{sid2}\"}}");
    let req2 = format!(
        "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body2}",
        body2.len()
    );
    desk_stream2.write_all(req2.as_bytes()).unwrap();
    let (h2, mut c2) = read_http_head_and_carry(&mut desk_stream2);
    assert_eq!(http_status_from_head(&h2), 200, "{h2}");
    let _ = read_binary_jpeg_frame(&mut desk_stream2, &mut c2).unwrap();
    assert!(service.camera_mjpeg_hub().is_lan_sharing_active());

    // 未带 Bearer 的非回环请求 -> 401
    let unauth_lan = format!(
        "GET /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 192.168.1.50:{api_port}\r\nConnection: close\r\n\r\n"
    );
    match service.try_prepare_camera_stream(unauth_lan.as_bytes(), false) {
        Some(Err(resp)) => {
            let bytes = resp.into_bytes();
            assert_eq!(http_status_from_head(&String::from_utf8_lossy(&bytes)), 401);
        }
        _ => panic!("expected 401 for unauthenticated LAN stream"),
    }

    // 第 1 台手机通过真实 TCP 套接字读取分享帧（模拟非回环鉴权后的 run_camera_stream）
    let lan_plan = match service.try_prepare_camera_stream(raw_lan_get.as_bytes(), false) {
        Some(Ok(plan)) => plan,
        _ => panic!("expected 1st paired LAN viewer to succeed"),
    };

    // 第 2 台手机同时订阅 -> 429 camera_busy
    match service.try_prepare_camera_stream(raw_lan_get.as_bytes(), false) {
        Some(Err(resp)) => {
            let bytes = resp.into_bytes();
            let json = parse_json_response(&bytes);
            assert_eq!(json["detail"]["error_code"], "camera_busy");
        }
        _ => panic!("expected 429 camera_busy for 2nd LAN viewer"),
    }

    // 用一对本地 TCP 套接字承载第 1 台手机下行流，检验正常收帧 + 吊销配对立刻断流
    let pair_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let pair_port = pair_listener.local_addr().unwrap().port();
    let mut phone_client = TcpStream::connect(("127.0.0.1", pair_port)).unwrap();
    phone_client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (mut server_side, _) = pair_listener.accept().unwrap();

    let svc_for_phone = Arc::clone(&service);
    let phone_thread = std::thread::spawn(move || {
        svc_for_phone.run_camera_stream(&mut server_side, lan_plan);
    });

    let (ph_head, mut ph_carry) = read_http_head_and_carry(&mut phone_client);
    assert_eq!(http_status_from_head(&ph_head), 200, "{ph_head}");
    let ph_frame = read_binary_jpeg_frame(&mut phone_client, &mut ph_carry).unwrap();
    assert!(ph_frame == frame_a || ph_frame == frame_b);

    // 4) 撤销所有已配对令牌 -> 手机连接立即断开，桌面本地流保持正常收帧
    let (st, revoke_resp) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({ "lan_revoke_paired": true }),
        DESKTOP,
    );
    assert_eq!(st, 200, "{revoke_resp}");

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if read_binary_jpeg_frame(&mut phone_client, &mut ph_carry).is_err() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "phone stream did not close after token revoke"
        );
    }
    phone_thread.join().unwrap();

    // 桌面端仍能继续收新帧
    let desk_next = read_binary_jpeg_frame(&mut desk_stream2, &mut c2).unwrap();
    assert!(desk_next == frame_a || desk_next == frame_b);

    // 5) 桌面宿主收进托盘/退出调用 stop_camera_mjpeg_streams() -> 桌面流立刻断开
    service.stop_camera_mjpeg_streams();
    let deadline2 = Instant::now() + Duration::from_secs(3);
    loop {
        if read_binary_jpeg_frame(&mut desk_stream2, &mut c2).is_err() {
            break;
        }
        assert!(
            Instant::now() < deadline2,
            "desktop stream did not close after stop_camera_mjpeg_streams"
        );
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
    let hub = Arc::new(crate::camera::stream::CameraMjpegHub::new());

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

#[test]
fn process_trace_excludes_all_camera_mjpeg_routes_and_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let trace_dir = temp.path().join("trace");
    let policy = CameraNetworkPolicy::InjectedSubnets(vec![LocalLanSubnet {
        local_ip: Ipv4Addr::new(192, 168, 1, 50),
        netmask: Ipv4Addr::new(255, 255, 255, 0),
    }]);
    let db = laser_runtime::RuntimeDb::open(temp.path().join("runtime.db")).unwrap();
    // 显式开启过程记录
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
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_runtime_db(Arc::new(Mutex::new(db)))
    .with_camera_network_policy(policy);
    assert!(service.is_process_trace_enabled());

    let (st, save) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/settings",
        &serde_json::json!({
            "action": "save",
            "expected_revision": 0,
            "url": "https://192.168.1.99:8443/stream",
            "credentials": { "action": "set", "username": "trace_cam_user", "password": "trace_cam_secret_value" }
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
    let sid = sess["result"]["session_id"].as_str().unwrap();
    let (st, _) = service.dispatch_json(
        "POST",
        "/api/camera/mjpeg/stop",
        &serde_json::json!({ "session_id": sid }),
        DESKTOP,
    );
    assert_eq!(st, 200);

    // 检查过程记录目录中不能出现摄像头接口、地址或任何凭据字样
    if trace_dir.exists() {
        let mut stack = vec![trace_dir];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(text) = std::fs::read_to_string(&path) {
                    assert!(
                        !text.contains("/api/camera/mjpeg"),
                        "trace leaked camera route"
                    );
                    assert!(!text.contains("192.168.1.99"), "trace leaked camera IP");
                    assert!(!text.contains("trace_cam_user"), "trace leaked camera user");
                    assert!(
                        !text.contains("trace_cam_secret_value"),
                        "trace leaked camera secret"
                    );
                }
            }
        }
    }
}

#[test]
fn b1_camera_first_frame_wait_releases_http_permit_before_blocking() {
    // 回归 B1：饱和全部 63 个普通 HTTP 连接槽后，第 64 个连接进入摄像头首帧等待（上游故意停顿 1.5s），
    // 摄像头升级后必须立刻归还 HTTP 槽，使第 65 个本机请求（如急停/健康检查）在首帧到达前仍获 200 而非 503。
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let cam_port = upstream.local_addr().unwrap().port();
    let upstream_accepted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let accepted_flag = Arc::clone(&upstream_accepted);
    let release_upstream = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let release_flag = Arc::clone(&release_upstream);
    let upstream_thread = std::thread::spawn(move || {
        if let Ok((mut sock, _)) = upstream.accept() {
            let mut req_buf = [0u8; 1024];
            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = sock.read(&mut req_buf);
            accepted_flag.store(true, Ordering::Release);
            let wait_start = Instant::now();
            while !release_flag.load(Ordering::Acquire)
                && wait_start.elapsed() < Duration::from_secs(3)
            {
                std::thread::sleep(Duration::from_millis(20));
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

    // 占满 MAX_CONCURRENT_HTTP - 1 = 63 个普通 HTTP 连接槽（半开连接，停在读请求头）
    let mut held_sockets = Vec::new();
    for _ in 0..(crate::server::MAX_CONCURRENT_HTTP - 1) {
        let mut s = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
        s.write_all(b"GET /api/health ").unwrap();
        held_sockets.push(s);
    }
    std::thread::sleep(Duration::from_millis(80));

    // 第 64 条连接发起摄像头拉流，消费最后一个 HTTP 槽并进入首帧等待
    let mut cam_req_sock = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
    let body = format!("{{\"session_id\":\"{sid}\"}}");
    let req = format!(
        "POST /api/camera/mjpeg/stream HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    cam_req_sock.write_all(req.as_bytes()).unwrap();

    // 等待上游已接通但尚未回首帧，证明摄像头请求确实正停在首帧等待阶段
    let t0 = Instant::now();
    while !upstream_accepted.load(Ordering::Acquire) {
        assert!(
            t0.elapsed() < Duration::from_secs(3),
            "camera upstream should connect"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // 在 63 条普通连接仍占满、且摄像头正在等待首帧时，第 65 条本机高优请求（急停/健康检查路径）必须拿到 200 而非 503
    let mut probe = TcpStream::connect(("127.0.0.1", api_port)).unwrap();
    probe
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    probe
        .write_all(
            format!("GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{api_port}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .unwrap();
    let mut probe_resp = Vec::new();
    let _ = probe.read_to_end(&mut probe_resp);
    let probe_head = String::from_utf8_lossy(&probe_resp);
    assert_eq!(
        http_status_from_head(&probe_head),
        200,
        "HTTP slot must already be released during camera first-frame wait: {probe_head}"
    );

    release_upstream.store(true, Ordering::Release);
    service.stop_camera_mjpeg_streams();
    drop(cam_req_sock);
    drop(held_sockets);
    let _ = upstream_thread.join();
}

#[test]
fn i2_i6_m1_m2_m3_m5_and_i7_chunking_regressions() {
    let jpeg1 = make_solid_jpeg(16, 16, [200, 50, 50]);
    let jpeg2 = make_solid_jpeg(16, 16, [50, 200, 50]);

    // 1) I7 案例 1：精确 2 MiB JPEG（用合法 COM 注释段填充至恰好 2_097_152 字节），
    //    先喂 2 MiB - 1 KiB，再一次性喂 16 KiB（含本帧尾 1 KiB + 分隔符 + 下一帧完整内容），绝不可误报 FrameTooLarge
    let pad_jpeg_exact_2mib = |base: &[u8]| -> Vec<u8> {
        let mut out = Vec::with_capacity(crate::camera::multipart::MAX_JPEG_FRAME_BYTES);
        out.extend_from_slice(&base[..2]); // SOI FF D8
        let target = crate::camera::multipart::MAX_JPEG_FRAME_BYTES;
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
            crate::camera::multipart::MAX_JPEG_FRAME_BYTES
        );
        assert_eq!(f2[1].bytes, jpeg2);
        assert!(parser.is_finished());
    }

    // 2) I7 案例 2：精确 8192 字节分片头，终止符 `\r\n\r\n` 的首个 `\r` 单独到达（缓冲 8193 字节）绝不可误判超限
    {
        let prefix = b"Content-Type: image/jpeg\r\nX-Pad: ";
        let pad_len = crate::camera::multipart::MAX_PART_HEADER_BYTES - prefix.len();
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
        let hub = Arc::new(crate::camera::stream::CameraMjpegHub::new());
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
        let hub = Arc::new(crate::camera::stream::CameraMjpegHub::new());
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
            crate::camera::stream::FrameWaitOutcome::Frame(f) => assert_eq!(*f.bytes, jpeg2),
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
            matches!(next_wf, crate::camera::stream::FrameWaitOutcome::Closed),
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
                crate::camera::stream::FrameWaitOutcome::Frame(f) => {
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
            crate::camera::multipart::verify_jpeg_full_decode(&bad_entropy_valid_header).is_err(),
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
            matches!(outcome_b4, crate::camera::stream::FrameWaitOutcome::Closed),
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
    let ch1 = auth.issue_code(2_000).unwrap();
    let (tok1, pid1) = auth.pair("192.168.1.91", &ch1.code, 2_010).unwrap();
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
    let ch2 = auth.issue_code(2_100).unwrap();
    let (tok2, pid2) = auth.pair("192.168.1.92", &ch2.code, 2_110).unwrap();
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
    let ch3 = auth.issue_code(2_200).unwrap();
    let (tok3, _pid3) = auth.pair("192.168.1.93", &ch3.code, 2_210).unwrap();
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
            crate::camera::stream::FrameWaitOutcome::Closed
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
            crate::camera::endpoint::CameraError::new(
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
    let mapped = crate::camera::endpoint::map_reqwest_error(&req_err);
    assert_eq!(mapped.code, "camera_timeout");
    assert!(
        mapped.message.contains("ESP32-CAM"),
        "expected ESP32-CAM single-viewer hint: {}",
        mapped.message
    );
}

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
        let ch = auth.issue_code(3_000).unwrap();
        let (phone_tok, _) = auth.pair("192.168.1.95", &ch.code, 3_010).unwrap();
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
            Some(crate::camera::stream::StreamOwner::VoiceSnapshot)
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
            Some(crate::camera::stream::StreamOwner::DesktopPreview)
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
    let ch = auth.issue_code(4_000).unwrap();
    let (paired_tok, _) = auth.pair("192.168.1.96", &ch.code, 4_010).unwrap();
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
        Some(crate::camera::stream::StreamOwner::VoiceSnapshot)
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
        crate::camera::multipart::decode_verify_jpeg_with_quality(&frame_blurry).unwrap();
    let (_, _, q_sharpest) =
        crate::camera::multipart::decode_verify_jpeg_with_quality(&frame_sharpest).unwrap();
    let (_, _, q_medium) =
        crate::camera::multipart::decode_verify_jpeg_with_quality(&frame_medium).unwrap();
    let (_, _, q_dark) =
        crate::camera::multipart::decode_verify_jpeg_with_quality(&frame_dark_noisy).unwrap();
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

    let conns_bg = Arc::clone(&connections);
    let closed_bg = Arc::clone(&peer_closed);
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
        // 第 4 次连接：慢首帧到达后总预算剩余 < 300ms（budget=500ms，延迟 260ms 发首帧后挂住不发第 2 帧）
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
            std::thread::sleep(Duration::from_millis(260));
            let part1 = format!(
                "--burst\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                f2.len()
            );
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

    // 验证慢首帧（budget=500ms，260ms 到达剩 < 300ms）拿到首帧立即返回，绝不误超时
    let tight_start = Instant::now();
    let got_tight = service
        .voice_camera_mjpeg_snapshot(Duration::from_millis(500), &cancel)
        .expect("slow first frame with <300ms remaining must return frame 1 immediately");
    assert_eq!(got_tight.jpeg_bytes, frame_sharpest);
    assert!(
        tight_start.elapsed() < Duration::from_millis(450),
        "must return immediately after slow first frame when <300ms remains: {:?}",
        tight_start.elapsed()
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
        crate::camera::multipart::decode_verify_jpeg_with_quality(&cached_before).unwrap();
    let (_, _, q_decoy) =
        crate::camera::multipart::decode_verify_jpeg_with_quality(&too_close_decoy).unwrap();
    let (_, _, q_sharpest) =
        crate::camera::multipart::decode_verify_jpeg_with_quality(&fresh_sharpest).unwrap();
    let (_, _, q_medium) =
        crate::camera::multipart::decode_verify_jpeg_with_quality(&fresh_medium).unwrap();
    let (_, _, q_blurry) =
        crate::camera::multipart::decode_verify_jpeg_with_quality(&fresh_blurry).unwrap();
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
    let stop_upstream = Arc::new(AtomicBool::new(false));

    let hub_bg = Arc::clone(service.camera_mjpeg_hub());
    let conns_bg = Arc::clone(&connections);
    let release_bg = Arc::clone(&release_burst);
    let release_slow_bg = Arc::clone(&release_slow_single);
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
            // 慢首帧场景：等待 260ms 后推 1 帧，验证 ReuseDesktop 剩余 <300ms 时立即返回首帧
            std::thread::sleep(Duration::from_millis(260));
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

    // 验证桌面流复用下慢首帧（budget=450ms，260ms 到达后剩 <300ms）同样拿到首帧立即返回不超时
    release_slow_single.store(true, Ordering::Release);
    let cancel_slow = AtomicBool::new(false);
    let tight_start = Instant::now();
    let got_slow = service
        .voice_camera_mjpeg_snapshot(Duration::from_millis(450), &cancel_slow)
        .expect("slow first frame on ReuseDesktop with <300ms left must return immediately");
    assert_eq!(got_slow.jpeg_bytes, fresh_medium);
    assert!(
        tight_start.elapsed() < Duration::from_millis(420),
        "ReuseDesktop must return frame 1 immediately when <300ms budget remains: {:?}",
        tight_start.elapsed()
    );
    assert_eq!(connections.load(Ordering::Acquire), 1);

    stop_upstream.store(true, Ordering::Release);
    service.stop_camera_mjpeg_streams();
    drop(desk_stream);
    let _ = upstream_thread.join();
}
