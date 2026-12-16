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
                            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
                            let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
                            let mut buf = [0u8; 4096];
                            if let Ok(n) = sock.read(&mut buf) {
                                headers_conn
                                    .lock()
                                    .unwrap()
                                    .push(String::from_utf8_lossy(&buf[..n]).to_string());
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
    assert!(
        hub.stop_session(&sid_b),
        "stop_session must cancel in-flight starting session"
    );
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
