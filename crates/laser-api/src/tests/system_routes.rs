use super::*;

#[test]
fn jev_key_is_masked_without_leaking_the_middle() {
    assert_eq!(mask_secret("sk-1234567890"), "sk-12••••••••7890");
    assert_eq!(mask_secret("short"), "••••••••");
    assert_eq!(
        mask_secret("测试密钥一二三四五六七八九"),
        "测试密钥一••••••••六七八九"
    );
    assert_eq!(mask_secret("中文短密钥"), "••••••••");
}

/// 设置写不进 settings.json 时返回错误，不显示“已保存”；能写时一次写入并保留其他键（2026-10-14）。
#[test]
fn settings_save_reports_write_failure_instead_of_success() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("settings.json"),
        r#"{"voice":{"mode":"official"}}"#,
    )
    .unwrap();
    let service = cors_test_service().with_runtime_path(temp.path().to_path_buf());
    let saved = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"web_port": 9888, "lan_access": true, "jev_enabled": false}),
    );
    assert_eq!(saved["success"], true, "{saved}");
    let file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(temp.path().join("settings.json")).unwrap()).unwrap();
    assert_eq!(file["web_port"], 9888);
    assert_eq!(file["lan_access"], true);
    assert_eq!(file["voice"]["mode"], "official", "其他键必须保留");
    assert!(!temp.path().join("settings.json.tmp").exists());

    // 运行目录指向一个文件：无法写入 settings.json
    let blocker = temp.path().join("not-a-dir");
    std::fs::write(&blocker, b"x").unwrap();
    let broken = cors_test_service().with_runtime_path(blocker);
    let failed = post_json(
        &broken,
        "/api/settings",
        &serde_json::json!({"lan_access": false}),
    );
    assert_eq!(failed["success"], false, "{failed}");
    assert_eq!(failed["detail"]["error_code"], "settings_write_failed");

    let no_runtime = post_json(
        &cors_test_service(),
        "/api/settings",
        &serde_json::json!({"web_port": 9888}),
    );
    assert_eq!(
        no_runtime["detail"]["error_code"], "settings_write_failed",
        "{no_runtime}"
    );
}

#[test]
fn settings_route_never_accepts_export_dir() {
    // 技术书 §9.7.3：导出目录只能由桌面壳经系统选择框修改，HTTP 接口不接受
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("settings.json"),
        br#"{"export":{"dir":"D:\\exports","ask_each_time":false}}"#,
    )
    .unwrap();
    let service = cors_test_service().with_runtime_path(temp.path().to_path_buf());
    let body = r#"{"export":{"dir":"C:\\Windows\\System32","ask_each_time":true},"export.dir":"C:\\evil"}"#;
    let request = format!(
        "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let _ = service.handle_http(request.as_bytes());
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(temp.path().join("settings.json")).unwrap()).unwrap();
    assert_eq!(saved["export"]["dir"], "D:\\exports");
    assert_eq!(saved["export"]["ask_each_time"], false);
    assert!(saved.get("export.dir").is_none());

    // 后端写其他设置时保留桌面壳写入的 export 键
    let port = r#"{"web_port":9777}"#;
    let request = format!(
        "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nContent-Length: {}\r\n\r\n{port}",
        port.len()
    );
    let _ = service.handle_http(request.as_bytes());
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(temp.path().join("settings.json")).unwrap()).unwrap();
    assert_eq!(saved["web_port"], 9777);
    assert_eq!(saved["export"]["dir"], "D:\\exports");
}

#[test]
fn mcp_status_reports_only_real_telemetry() {
    // A-72：已配置但从未连接——不得出现任何编造值
    let empty = laser_contracts::McpTelemetrySnapshot::default();
    let status = mcp_status_json(
        Some("wss://example.test/mcp/?token=secret"),
        &empty,
        19,
        true,
    );
    assert_eq!(status["configured"], true);
    assert_eq!(status["connected"], false);
    assert_eq!(status["endpoint"], "wss://example.test/mcp/?token=***");
    assert_eq!(status["client_info"], "");
    assert_eq!(status["last_request"], "");
    assert_eq!(status["messages_count"], 0);
    assert_eq!(status["recent_events"], serde_json::json!([]));
    assert_eq!(status["tools_count"], 19);
    assert_eq!(status["protocol_version"], "", "未握手时不写死协议版本");
    assert!(!status.to_string().contains("xz-mcp-broker"));
    assert!(!status.to_string().contains("16:00:02"));

    // 未配置
    let unconfigured = mcp_status_json(None, &empty, 20, true);
    assert_eq!(unconfigured["configured"], false);
    assert_eq!(unconfigured["endpoint"], "");
    assert_eq!(unconfigured["tools_count"], 20);

    // 已连接：原样反映真实遥测
    let live = laser_contracts::McpTelemetrySnapshot {
        connected: true,
        client_name: "client-a".into(),
        client_version: "1.2".into(),
        last_request: "tools/list (查询工具列表)".into(),
        last_request_time: "10:00:00".into(),
        messages_count: 4,
        recent_events: vec!["10:00:00 [RECV] initialize (client: client-a v1.2)".into()],
        protocol_version: "2024-11-05".into(),
        endpoints: vec![laser_contracts::EndpointLink {
            id: "primary".into(),
            endpoint: "wss://example.test/mcp/".into(),
            connected: true,
            connections: 2,
            ..Default::default()
        }],
        ..Default::default()
    };
    let status = mcp_status_json(Some("wss://example.test/mcp/"), &live, 19, true);
    assert_eq!(status["connected"], true);
    assert_eq!(status["client_info"], "client-a v1.2");
    assert_eq!(
        status["protocol_version"], "2024-11-05",
        "握手后显示实际应答的版本"
    );
    assert_eq!(status["messages_count"], 4);
    assert_eq!(status["recent_events"].as_array().unwrap().len(), 1);
    // NV8：各接入点的状态
    assert_eq!(status["endpoints"][0]["id"], "primary");
    assert_eq!(status["endpoints"][0]["connections"], 2);
    assert_eq!(empty_endpoints(&mcp_status_json(None, &empty, 19, true)), 0);
}

#[test]
fn mcp_status_hides_endpoint_and_telemetry_when_details_hidden() {
    let endpoint = "wss://fakeuser:fakepass@example.invalid/mcp?k=fake1&token=fake2#frag";
    let telemetry = laser_contracts::McpTelemetrySnapshot {
        connected: true,
        client_name: "client-a".into(),
        client_version: "1.2".into(),
        last_request: "tools/list".into(),
        last_request_time: "10:00:00".into(),
        messages_count: 7,
        recent_events: vec!["10:00:00 [RECV] fake1".into()],
        protocol_version: "2024-11-05".into(),
        endpoints: vec![laser_contracts::EndpointLink {
            id: "primary".into(),
            endpoint: endpoint.into(),
            connected: true,
            connected_at: None,
            connections: 1,
            last_error: Some("dial fakeuser".into()),
            client: String::new(),
        }],
        ..Default::default()
    };

    let public_view = mcp_status_json(Some(endpoint), &telemetry, 19, false);
    assert_eq!(public_view["configured"], true);
    assert_eq!(public_view["connected"], true);
    assert_eq!(public_view["tools_count"], 19);
    assert_eq!(public_view["endpoint"], "");
    assert_eq!(public_view["client_info"], "");
    assert_eq!(public_view["last_request"], "");
    assert_eq!(public_view["last_request_time"], "");
    assert_eq!(public_view["messages_count"], 0);
    assert_eq!(public_view["protocol_version"], "");
    assert_eq!(public_view["recent_events"], serde_json::json!([]));
    assert_eq!(public_view["endpoints"], serde_json::json!([]));
    let raw_public = public_view.to_string();
    for secret in [
        "example.invalid",
        "fakeuser",
        "fakepass",
        "fake1",
        "fake2",
        "frag",
    ] {
        assert!(
            !raw_public.contains(secret),
            "{secret} leaked in {raw_public}"
        );
    }

    let authed_view = mcp_status_json(Some(endpoint), &telemetry, 19, true);
    assert_eq!(
        authed_view["endpoint"],
        "wss://***@example.invalid/mcp?k=***&token=***#***"
    );
    assert_eq!(
        authed_view["endpoints"][0]["endpoint"],
        "wss://***@example.invalid/mcp?k=***&token=***#***"
    );
    assert_eq!(authed_view["messages_count"], 7);
    let raw_authed = authed_view.to_string();
    for secret in ["fakeuser", "fakepass", "fake1", "fake2", "frag"] {
        assert!(
            !raw_authed.contains(secret),
            "{secret} leaked in {raw_authed}"
        );
    }
}

fn empty_endpoints(status: &serde_json::Value) -> usize {
    status["endpoints"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(usize::MAX)
}

/// 回环假 GRBL：应答一次 `$$` 握手，`$32` 由参数决定。
fn fake_grbl_handshake(laser_mode: u8) -> u16 {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok() && !line.is_empty() {
                match line.trim().trim_start_matches('?') {
                    "$$" => {
                        let _ = write!(writer, "$0=10\r\n$32={laser_mode}\r\nok\r\n");
                    }
                    "$CD" | "$I" => {
                        let _ = write!(writer, "error:3\r\n");
                    }
                    _ => {
                        let _ = write!(writer, "ok\r\n");
                    }
                }
                line.clear();
            }
        }
    });
    port
}

fn check_connection(service: &ApiService, port: u16, ctx: Option<laser_contracts::CallerContext>) {
    let body = format!(
        r#"{{"connection_mode":"network","network_host":"127.0.0.1","network_telnet_port":{port},"network_timeout":2}}"#
    );
    let request = format!(
        "POST /api/connection/check HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = match ctx {
        Some(ctx) => service.handle_http_with_ctx(request.as_bytes(), ctx),
        None => service.handle_http(request.as_bytes()),
    };
}

/// 桌面版里工作台总带桌面会话：不带会话的本机回环进程不能改连通态，
/// 否则任何本机进程都能 check / disconnect 翻转 `laser_connected`，绕过“未连接 → 语音 / MCP 拦截”门禁。
#[test]
fn desktop_session_required_for_connection_check_disconnect_and_presence() {
    let temp = tempfile::tempdir().unwrap();
    let service = cors_test_service().with_runtime_path(temp.path().to_path_buf());
    let session = service.enable_desktop_session().unwrap();

    // 回环无会话的握手探测不得记下连接 / 翻转连通态
    check_connection(&service, fake_grbl_handshake(1), None);
    assert!(!service.is_laser_connected());
    assert!(service.verified_connection().is_none());

    // 带会话的桌面端握手成功后才翻成已连接
    let port = fake_grbl_handshake(1);
    let body = serde_json::json!({
        "connection_mode": "network", "network_host": "127.0.0.1",
        "network_telnet_port": port, "network_timeout": 2
    });
    let (status, _) = desktop_request(
        &service,
        "POST",
        "/api/connection/check",
        Some(&body),
        Some(&session),
    );
    assert_eq!(status, 200);
    assert!(service.is_laser_connected());

    // 回环无会话：disconnect / presence 一律 403，连通态不变
    for route in ["/api/connection/disconnect", "/api/connection/presence"] {
        let (status, json) =
            desktop_request(&service, "POST", route, Some(&serde_json::json!({})), None);
        assert_eq!(status, 403, "{route}: {json}");
        assert_eq!(
            json["detail"]["error_code"],
            "connection_control_not_allowed"
        );
        assert!(service.is_laser_connected(), "{route} must not flip state");
    }

    // 带会话的桌面端可以断开
    let (status, _) = desktop_request(
        &service,
        "POST",
        "/api/connection/disconnect",
        Some(&serde_json::json!({})),
        Some(&session),
    );
    assert_eq!(status, 200);
    assert!(!service.is_laser_connected());
}

/// n73：工作台握手成功的连接被记下并写进设置（重启后还在）；握手失败、或语音 / 接入点调用的检查不记。
#[test]
fn workbench_handshake_success_is_remembered_for_ai_tools() {
    let temp = tempfile::tempdir().unwrap();
    let service = cors_test_service().with_runtime_path(temp.path().to_path_buf());
    assert!(service.verified_connection().is_none());

    // 激光模式没开（$32=0）：握手不算成功，不记
    check_connection(&service, fake_grbl_handshake(0), None);
    assert!(service.verified_connection().is_none());

    // 语音身份做的检查不记（只认工作台）
    check_connection(
        &service,
        fake_grbl_handshake(1),
        Some(laser_contracts::CallerContext::Voice {
            device_id: "d".into(),
            session_id: "s".into(),
        }),
    );
    assert!(service.verified_connection().is_none());

    let port = fake_grbl_handshake(1);
    check_connection(&service, port, None);
    let record = service.verified_connection().expect("握手成功要记下");
    assert_eq!(record["mode"], "network");
    assert_eq!(record["fields"]["network_host"], "127.0.0.1");
    assert_eq!(record["fields"]["host"], "127.0.0.1");
    assert_eq!(record["fields"]["network_telnet_port"], port);
    assert_eq!(record["fields"]["connection_mode"], "network");

    let reloaded = cors_test_service().with_runtime_path(temp.path().to_path_buf());
    assert_eq!(
        reloaded.verified_connection().unwrap()["fields"],
        record["fields"],
        "写进 settings.json，重启后还记得"
    );
    // 设置文件里被改坏的记录不采用
    std::fs::write(
        temp.path().join("settings.json"),
        r#"{"laser_verified_connection":{"fields":{"connection_mode":"serial","port":""}}}"#,
    )
    .unwrap();
    assert!(
        cors_test_service()
            .with_runtime_path(temp.path().to_path_buf())
            .verified_connection()
            .is_none()
    );
}

#[test]
fn connection_check_exposes_fluidnc_has_estop_or_fault_pin_and_null_features_for_plain_grbl() {
    let grbl_port = fake_grbl_handshake(1);
    let service = cors_test_service();
    let grbl_body = format!(
        r#"{{"connection_mode":"network","network_host":"127.0.0.1","network_telnet_port":{grbl_port},"network_timeout":2}}"#
    );
    let grbl_resp = parse_json_response(
        &service.handle_http(
            format!(
                "POST /api/connection/check HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                grbl_body.len(),
                grbl_body
            )
            .as_bytes(),
        ),
    );
    assert_eq!(grbl_resp["result"]["connected"], true, "{grbl_resp}");
    assert!(
        grbl_resp["result"]["features"].is_null(),
        "普通 GRBL 不返回 $CD YAML，features 应保持 null: {grbl_resp}"
    );

    let fluid_port = {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut writer = stream;
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok() && !line.is_empty() {
                    match line.trim().trim_start_matches('?') {
                        "$$" => {
                            let _ = write!(writer, "$0=10\r\n$32=1\r\nok\r\n");
                        }
                        "$CD" => {
                            let _ = write!(
                                writer,
                                "axes:\r\n  x:\r\n    max_travel_mm: 220\r\n  y:\r\n    max_travel_mm: 180\r\ncontrol:\r\n  estop_pin: gpio.4:low\r\n  safety_door_pin: NO_PIN\r\nLaser:\r\n  speed_map: 0=0% 1000=100%\r\n  off_on_alarm: true\r\nok\r\n"
                            );
                        }
                        _ => {
                            let _ = write!(writer, "ok\r\n");
                        }
                    }
                    line.clear();
                }
            }
        });
        port
    };
    let fluid_body = format!(
        r#"{{"connection_mode":"network","network_host":"127.0.0.1","network_telnet_port":{fluid_port},"network_timeout":2}}"#
    );
    let fluid_resp = parse_json_response(
        &service.handle_http(
            format!(
                "POST /api/connection/check HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                fluid_body.len(),
                fluid_body
            )
            .as_bytes(),
        ),
    );
    assert_eq!(fluid_resp["result"]["connected"], true, "{fluid_resp}");
    assert_eq!(
        fluid_resp["result"]["features"]["axes"],
        serde_json::json!(["x", "y"]),
        "{fluid_resp}"
    );
    assert_eq!(
        fluid_resp["result"]["features"]["has_estop_or_fault_pin"], true,
        "{fluid_resp}"
    );
    assert_eq!(
        fluid_resp["result"]["features"]["has_door"], false,
        "{fluid_resp}"
    );
    assert_eq!(
        fluid_resp["result"]["features"]["speed_map"], "0=0% 1000=100%",
        "{fluid_resp}"
    );
}

#[test]
fn system_info_tools_count_matches_actual_catalog() {
    let service = cors_test_service();
    let value = parse_json_response(
        &service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    let catalog = laser_tools::ToolCatalog::from_environment();
    let expected = catalog.specs().len();
    assert_eq!(value["result"]["mcp"]["tools_count"], expected);
    assert_eq!(value["result"]["voice"]["mode"], "official");
    assert!(value["result"]["voice"]["device_sessions"].is_null());
    // NV8：关闭的工具不计入
    service.set_disabled_tools([
        "material_params_tool".to_owned(),
        "laser_safe_action_tool".to_owned(),
    ]);
    let value = parse_json_response(
        &service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(
        value["result"]["mcp"]["tools_count"],
        expected - 1,
        "停止类工具不能关闭，只少一个"
    );
}

/// 技术书 §9.4.6 / A-68：语音中心只以桌面端 Tauri 命令提供，HTTP 后端（含 `moss-host serve`
/// 与 Android）没有 `/v1/voice/*`；内置链路下顶栏读取内置服务写入的设备会话数（§9.5.3）。
/// 2026-11-17 删除的自建链路：遗留的 `self_hosted` 按内置链路报告。
#[test]
fn voice_routes_are_not_served_over_http_and_system_info_reads_sessions() {
    let temp = tempfile::tempdir().unwrap();
    let service = cors_test_service().with_runtime_path(temp.path().to_path_buf());
    for raw in [
        &b"GET /v1/voice/status HTTP/1.1\r\nHost: localhost\r\n\r\n"[..],
        &b"GET /v1/voice/server/log?tail=200 HTTP/1.1\r\nHost: localhost\r\n\r\n"[..],
    ] {
        let response = service.handle_http(raw);
        assert!(
            String::from_utf8_lossy(&response).starts_with("HTTP/1.1 404"),
            "{}",
            String::from_utf8_lossy(&response)
        );
    }
    std::fs::write(
        temp.path().join("settings.json"),
        br#"{"voice":{"mode":"self_hosted"}}"#,
    )
    .unwrap();
    laser_contracts::global_voice_telemetry().set_device_sessions(Some(0));
    let value = parse_json_response(
        &service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    laser_contracts::global_voice_telemetry().set_device_sessions(None);
    assert_eq!(value["result"]["voice"]["mode"], "builtin");
    assert_eq!(value["result"]["voice"]["device_sessions"], 0);
    // 内置链路（NV5）：会话数来自内置语音服务
    std::fs::write(
        temp.path().join("settings.json"),
        br#"{"voice":{"mode":"builtin"}}"#,
    )
    .unwrap();
    laser_contracts::global_voice_telemetry().set_device_sessions(Some(2));
    laser_contracts::global_voice_telemetry().set_pulse(Some("speaking"), 76);
    let builtin = parse_json_response(
        &service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    laser_contracts::global_voice_telemetry().set_device_sessions(None);
    assert_eq!(builtin["result"]["voice"]["mode"], "builtin");
    assert_eq!(builtin["result"]["voice"]["device_sessions"], 2);
    assert_eq!(builtin["result"]["voice"]["phase"], "speaking");
    assert_eq!(builtin["result"]["voice"]["level"], 76);
    // 未知（内置服务尚未上报）时为 null，不猜
    let value = parse_json_response(
        &service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert!(value["result"]["voice"]["device_sessions"].is_null());
}

#[test]
fn serial_ports_route_reports_enumerated_ports_and_first_as_default() {
    let service = cors_test_service().with_serial_port_lister(std::sync::Arc::new(|| {
        vec!["COM3".to_owned(), "COM7".to_owned()]
    }));
    let value = parse_json_response(
        &service.handle_http(b"GET /api/ui/serial-ports HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(value["success"], true);
    assert_eq!(
        value["result"]["ports"],
        serde_json::json!(["COM3", "COM7"])
    );
    assert_eq!(value["result"]["default_port"], "COM3");
    assert_eq!(value["result"]["baudrate"], 115200);
}

#[test]
fn system_info_and_settings_routes_work() {
    let temp = tempfile::tempdir().unwrap();
    let service = ApiService::new(
        laser_runtime::LaserSettings {
            default_connection_mode: "network".into(),
            engraving_mode: "raster".into(),
            web_host: "127.0.0.1".into(),
            web_port: 9666,
            material_params_file: None,
        },
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf());

    service.set_actual_port(9666);
    let resp_info = String::from_utf8(
        service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    )
    .unwrap();
    assert!(resp_info.contains("\"actual_port\":9666"));

    let req_set = b"POST /api/settings HTTP/1.1\r\nHost: localhost\r\nContent-Length: 17\r\n\r\n{\"web_port\":9888}";
    let resp_set = String::from_utf8(service.handle_http(req_set)).unwrap();
    assert!(resp_set.contains("\"success\":true"));

    let saved = std::fs::read_to_string(temp.path().join("settings.json")).unwrap();
    assert!(saved.contains("9888"));

    let endpoint = "wss://example.test/mcp/?token=secret";
    let body = format!(r#"{{"mcp_endpoint":"{endpoint}"}}"#);
    let request = format!(
        "POST /api/settings HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let resp_endpoint = String::from_utf8(service.handle_http(request.as_bytes())).unwrap();
    assert!(resp_endpoint.contains("\"success\":true"));
    let saved = std::fs::read_to_string(temp.path().join("settings.json")).unwrap();
    assert!(saved.contains(endpoint));

    let invalid = br#"POST /api/settings HTTP/1.1
Host: localhost
Content-Length: 30

{"mcp_endpoint":"http://invalid"}"#;
    let resp_invalid = String::from_utf8(service.handle_http(invalid)).unwrap();
    assert!(resp_invalid.contains("\"success\":false"));
}

#[test]
fn non_loopback_system_info_hides_mcp_details_until_authenticated() {
    let temp = tempfile::tempdir().unwrap();
    let endpoint = "wss://fakeuser:fakepass@example.invalid/mcp?k=fake1&token=fake2";
    std::fs::write(
        temp.path().join("settings.json"),
        serde_json::json!({ "mcp_endpoint": endpoint }).to_string(),
    )
    .unwrap();
    let auth = std::sync::Arc::new(AuthManager::new());
    let challenge = auth.issue_code(unix_seconds()).unwrap();
    let (token, _) = auth
        .pair("10.0.0.8", &challenge.code, unix_seconds())
        .unwrap();
    let service = ApiService::new(
        laser_runtime::LaserSettings {
            default_connection_mode: "network".into(),
            engraving_mode: "raster".into(),
            web_host: "0.0.0.0".into(),
            web_port: 9666,
            material_params_file: None,
        },
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_auth(auth);

    // 1. 非回环未鉴权：允许 /api/system/info，但隐藏 MCP endpoint 和遥测细节
    let anon = parse_json_response(&service.handle_http_from(
        b"GET /api/system/info HTTP/1.1\r\nHost: 192.168.1.10:9666\r\n\r\n",
        false,
        "10.0.0.8",
        None,
    ));
    assert_eq!(anon["success"], true);
    assert_eq!(anon["result"]["mcp"]["configured"], true);
    assert_eq!(anon["result"]["mcp"]["endpoint"], "");
    assert_eq!(anon["result"]["mcp"]["endpoints"], serde_json::json!([]));
    assert_eq!(
        anon["result"]["mcp"]["recent_events"],
        serde_json::json!([])
    );
    assert_eq!(anon["result"]["mcp"]["messages_count"], 0);
    let raw_anon = anon.to_string();
    for secret in ["example.invalid", "fakeuser", "fakepass", "fake1", "fake2"] {
        assert!(!raw_anon.contains(secret), "{secret} leaked in {raw_anon}");
    }

    // 2. 非回环携带无效 Bearer token：仍隐藏 MCP 敏感细节
    let bad_auth = parse_json_response(&service.handle_http_from(
        b"GET /api/system/info HTTP/1.1\r\nHost: 192.168.1.10:9666\r\nAuthorization: Bearer invalid-token\r\n\r\n",
        false,
        "10.0.0.8",
        None,
    ));
    assert_eq!(bad_auth["success"], true);
    assert_eq!(bad_auth["result"]["mcp"]["endpoint"], "");

    // 3. 非回环携带合法 Bearer token：返回脱敏后的 endpoint（userinfo 和全部 query 参数已遮蔽）
    let req_authed = format!(
        "GET /api/system/info HTTP/1.1\r\nHost: 192.168.1.10:9666\r\nAuthorization: Bearer {token}\r\n\r\n"
    );
    let authed = parse_json_response(&service.handle_http_from(
        req_authed.as_bytes(),
        false,
        "10.0.0.8",
        None,
    ));
    assert_eq!(authed["success"], true);
    assert_eq!(
        authed["result"]["mcp"]["endpoint"],
        "wss://***@example.invalid/mcp?k=***&token=***"
    );
    let raw_authed = authed.to_string();
    for secret in ["fakeuser", "fakepass", "fake1", "fake2"] {
        assert!(
            !raw_authed.contains(secret),
            "{secret} leaked in {raw_authed}"
        );
    }
}

#[test]
fn version_comparison_and_loopback_update_check_work() {
    assert!(is_newer_version("0.3.0", "0.2.0"));
    assert!(is_newer_version("v1.0.0", "0.9.9"));
    assert!(!is_newer_version("0.2.0", "0.2.0"));
    assert!(!is_newer_version("0.1.9", "0.2.0"));
    assert!(is_newer_version("0.2.0", "0.2.0-beta.1"));
    assert!(is_newer_version("0.2.0-beta.10", "0.2.0-beta.2"));
    assert!(!is_newer_version("0.2.0-beta.1", "0.2.0"));

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = std::io::Read::read(&mut stream, &mut buf);
            let body = r#"[{"tag_name":"v0.3.1","prerelease":false,"draft":false,"published_at":"2026-11-04T08:00:00Z","html_url":"https://github.com/yjdaaa/moss/releases/tag/v0.3.1","body":"新增持久配对与自动检查更新"}]"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = std::io::Write::write_all(&mut stream, resp.as_bytes());
        }
    });
    let report =
        check_github_release_update("0.2.0", false, &format!("http://{addr}/releases")).unwrap();
    let _ = handle.join();
    assert_eq!(report["has_update"], true);
    assert_eq!(report["latest_version"], "0.3.1");
    assert_eq!(report["current_version"], "0.2.0");

    let temp_dir = tempfile::tempdir().unwrap();
    let service = ApiService::new(
        laser_runtime::LaserSettings {
            default_connection_mode: "network".into(),
            engraving_mode: "raster".into(),
            web_host: "127.0.0.1".into(),
            web_port: 9666,
            material_params_file: None,
        },
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp_dir.path().to_path_buf());
    let info_default = service.handle_http_from(
        b"GET /api/system/info HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        true,
        "127.0.0.1",
        None,
    );
    let default_json: serde_json::Value = serde_json::from_slice(
        &info_default[info_default
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .unwrap()
            + 4..],
    )
    .unwrap();
    assert_eq!(
        default_json["result"]["auto_check_update"], true,
        "新安装默认开启启动自动检查更新"
    );

    let body = br#"{"auto_check_update":false}"#;
    let save_req = format!(
        "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let mut raw_post = save_req.into_bytes();
    raw_post.extend_from_slice(body);
    let save_resp = service.handle_http_from(&raw_post, true, "127.0.0.1", None);
    assert!(String::from_utf8_lossy(&save_resp).starts_with("HTTP/1.1 200"));
    let info_after = service.handle_http_from(
        b"GET /api/system/info HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        true,
        "127.0.0.1",
        None,
    );
    let after_json: serde_json::Value = serde_json::from_slice(
        &info_after[info_after
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .unwrap()
            + 4..],
    )
    .unwrap();
    assert_eq!(
        after_json["result"]["auto_check_update"], false,
        "用户关闭后持久化生效"
    );
}

#[test]
fn desktop_session_guards_settings_and_jev_reveal_against_unauthenticated_loopback() {
    let temp = tempfile::tempdir().unwrap();
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    db.lock()
        .unwrap()
        .set_secret(JEV_API_KEY_SECRET, "sk-test-desktop-only", 1.0)
        .unwrap();
    let service = cors_test_service()
        .with_runtime_path(temp.path().to_path_buf())
        .with_runtime_db(db);
    let session = service.enable_desktop_session().unwrap();

    // 已下线的 /api/jev/reveal 无论是否携带桌面会话均返回 404 且绝不泄露密钥；未携带桌面会话的本机回环禁止篡改设置
    let (code, reveal_denied) = desktop_request(
        &service,
        "POST",
        "/api/jev/reveal",
        Some(&serde_json::json!({})),
        None,
    );
    assert_eq!(code, 404, "{reveal_denied}");
    assert!(!reveal_denied.to_string().contains("sk-test-desktop-only"));

    let (code, settings_denied) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({"lan_access": true})),
        None,
    );
    assert_eq!(code, 403, "{settings_denied}");
    assert_eq!(
        settings_denied["detail"]["error_code"],
        "desktop_session_required"
    );
    assert!(!temp.path().join("settings.json").exists());

    // 携带有效桌面会话时：已下线的 /api/jev/reveal 仍返回 404，/api/settings 正常放行
    let (code, reveal_gone) = desktop_request(
        &service,
        "POST",
        "/api/jev/reveal",
        Some(&serde_json::json!({})),
        Some(&session),
    );
    assert_eq!(code, 404, "{reveal_gone}");
    assert!(!reveal_gone.to_string().contains("sk-test-desktop-only"));

    let (code, settings_ok) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({"lan_access": true})),
        Some(&session),
    );
    assert_eq!(code, 200, "{settings_ok}");
    assert!(temp.path().join("settings.json").exists());
}

/// 本机假 TCP 设备：`grbl` 时对 `?` 回状态报告、对 `$I` 回固件信息；否则一连上就回一行别的协议横幅。
fn spawn_fake_tcp_device(grbl: bool) -> u16 {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let Ok(mut stream) = stream else { continue };
            if !grbl {
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
                let _ = stream.write_all(b"SSH-2.0-OpenSSH_9.6\r\n");
                let _ = stream.flush();
                // 等客户端读到非 GRBL 横幅主动断开（Ok(0)）后再释放连接，避免提前关 socket 触发 RST 丢包
                let mut drain = [0u8; 64];
                while let Ok(n) = stream.read(&mut drain) {
                    if n == 0 {
                        break;
                    }
                }
                continue;
            }
            // 满负载下客户端两次写入之间可能被挂起较久：读超时放宽，避免假设备提前断开
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
            let mut seen = Vec::new();
            let mut buf = [0u8; 256];
            let (mut status_sent, mut version_sent) = (false, false);
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                seen.extend_from_slice(&buf[..n]);
                if !status_sent && seen.contains(&b'?') {
                    let _ = stream.write_all(b"<Idle|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
                    status_sent = true;
                }
                if !version_sent && seen.windows(2).any(|w| w == b"$I") {
                    let _ = stream.write_all(b"[VER:4.1 FluidNC v4.1.1 (esp32-wifi) :yisu\r\n[OPT:PHS\r\n[MSG:Machine: Yisu V1.0]\r\nok\r\n");
                    version_sent = true;
                }
                // 回完也不主动断开：像真实 FluidNC 一样等客户端关闭。先关会让晚到的字节触发 RST，
                // 客户端缓冲里还没读的回复随之被丢弃
            }
        }
    });
    port
}

/// 2026-11-09：局域网扫描只返回按 GRBL / FluidNC 回应的设备（不再把广播 _http 的打印机、
/// 路由器当成雕刻机）；正在加工的目标不另开连接，单独列出；连不上或不是 GRBL 的只计数。
#[test]
fn lan_discovery_lists_only_devices_that_answer_like_grbl() {
    let grbl_port = spawn_fake_tcp_device(true);
    let ssh_port = spawn_fake_tcp_device(false);
    let closed_port = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().port()
    };
    let busy_port = 2399u16;
    let candidate = |port: u16, hostname: &str, source: &'static str| ControllerCandidate {
        ip: "127.0.0.1".into(),
        telnet_port: port,
        hostname: hostname.into(),
        http_port: Some(80),
        source,
    };
    let candidates = vec![
        candidate(grbl_port, "fluidnc", "mdns"),
        candidate(ssh_port, "printer", "mdns"),
        candidate(closed_port, "", "scan"),
        candidate(busy_port, "", "scan"),
    ];
    let service = cors_test_service()
        .with_controller_candidates(std::sync::Arc::new(
            move |emit: &(dyn Fn(ControllerCandidate) + Sync)| {
                for candidate in &candidates {
                    emit(candidate.clone());
                }
            },
        ))
        .with_discovery_reply_timeout(std::time::Duration::from_secs(5));
    service.active_jobs.lock().unwrap().insert(
        "wf-busy".into(),
        std::sync::Arc::new(ActiveJob {
            workflow_id: "wf-busy".into(),
            mode: "network",
            target: format!("127.0.0.1:{busy_port}"),
            cancel: Default::default(),
            progress: Default::default(),
            transport: std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new())),
            started_at: std::time::Instant::now(),
            spec: None,
        }),
    );
    let response = service.handle("POST", "/api/ui/discover-controllers", b"{}");
    assert_eq!(response.status, 200);
    let result = &response.body["result"];
    let controllers = result["controllers"].as_array().unwrap();
    assert_eq!(controllers.len(), 1, "{result}");
    assert_eq!(controllers[0]["telnet_port"], grbl_port);
    assert_eq!(controllers[0]["hostname"], "fluidnc");
    assert_eq!(controllers[0]["firmware"], "FluidNC v4.1.1");
    assert_eq!(controllers[0]["machine"], "Yisu V1.0");
    assert_eq!(controllers[0]["state"], "Idle");
    assert_eq!(
        result["busy"][0]["workflow_id"], "wf-busy",
        "正在加工的目标不另开连接"
    );
    assert_eq!(result["checked"], 4);
    assert_eq!(result["not_controllers"], 2, "SSH 横幅与连不上的都不算");
    assert_eq!(result["hint"], "");

    let none = cors_test_service().with_controller_candidates(std::sync::Arc::new(
        |_: &(dyn Fn(ControllerCandidate) + Sync)| {},
    ));
    let empty = none.handle("POST", "/api/ui/discover-controllers", b"{}");
    assert!(
        empty.body["result"]["controllers"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let hint = empty.body["result"]["hint"].as_str().unwrap();
    assert!(
        hint.contains("没找到可能的控制器") || hint.contains("没有找到可用的局域网网卡"),
        "{hint}"
    );
}

/// 2026-11-09：激光侧事件——加工结束（完成 / 停止 / 失败带原因与行号）、握手失败与急停都会发出，
/// 桌面端接到语音中心“记录与诊断”并标为“激光雕刻”。
#[test]
fn laser_events_cover_job_outcomes_handshake_failure_and_estop() {
    let done = job_terminal_event(
        "wf-1",
        "completed",
        &serde_json::json!({"lines_sent": 400, "total_lines": 400, "target": "192.0.2.20:23"}),
    );
    assert_eq!(done.level, LaserEventLevel::Info);
    assert_eq!(done.text, "加工完成：wf-1，共 400 行（192.0.2.20:23）");
    let stopped = job_terminal_event(
        "wf-2",
        "cancelled",
        &serde_json::json!({"lines_sent": 120, "total_lines": 400, "can_resume": true}),
    );
    assert_eq!(stopped.level, LaserEventLevel::Warn);
    assert!(
        stopped.text.contains("停在第 120/400 行"),
        "{}",
        stopped.text
    );
    assert!(stopped.hint.unwrap().contains("断点继续"));
    let failed = job_terminal_event(
        "wf-3",
        "failed",
        &serde_json::json!({"lines_sent": 88, "total_lines": 400, "error": "ALARM:2 (软限位超程（目标运动坐标超出了设置的最大行程，已安全拦截，可执行 $X 解锁）)"}),
    );
    assert_eq!(failed.level, LaserEventLevel::Error);
    assert!(
        failed.text.contains("停在第 88/400 行") && failed.text.contains("ALARM:2"),
        "{}",
        failed.text
    );
    assert!(failed.hint.as_deref().unwrap().contains("超出了机器行程"));
    assert!(failed.detail.unwrap().contains("软限位"));
    assert!(
        laser_failure_hint("控制器连续 500ms 无响应，已判定失联")
            .unwrap()
            .contains("握手探测")
    );
    assert!(laser_failure_hint("一切正常").is_none());

    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<LaserEvent>::new()));
    let service = cors_test_service().with_transport_factory(fake_transport_factory(10));
    let sink_events = events.clone();
    service.set_event_sink(std::sync::Arc::new(move |event| {
        sink_events.lock().unwrap().push(event)
    }));
    // 握手失败：连一个没人监听的本机端口
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    post_json(
        &service,
        "/api/connection/check",
        &serde_json::json!({"connection_mode": "network", "network_host": "127.0.0.1", "network_telnet_port": closed, "network_timeout": 0.5}),
    );
    // 急停
    post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action": "emergency_stop", "confirmed": true, "connection_mode": "network", "host": "127.0.0.1", "telnet_port": 2302}),
    );
    // 状态查询不记
    post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action": "status", "connection_mode": "network", "host": "127.0.0.1", "telnet_port": 2302}),
    );
    let events = events.lock().unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.level == LaserEventLevel::Warn && e.text.starts_with("连接雕刻机失败")),
        "{events:?}"
    );
    assert!(events.iter().any(|e| e.text.contains("急停")), "{events:?}");
    assert!(
        !events.iter().any(|e| e.text.contains("status")),
        "状态查询不写事件: {events:?}"
    );
}

#[test]
fn jev_test_requires_operator_session_and_status_redacts_masked_key() {
    let temp = tempfile::tempdir().unwrap();
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    db.lock()
        .unwrap()
        .set_secret(JEV_API_KEY_SECRET, "sk-or-v1-secret-9876", 1.0)
        .unwrap();
    let service = cors_test_service()
        .with_runtime_path(temp.path().to_path_buf())
        .with_runtime_db(db);
    let session = service.enable_desktop_session().unwrap();

    let (code, test_denied) = desktop_request(
        &service,
        "POST",
        "/api/jev/test",
        Some(&serde_json::json!({})),
        None,
    );
    assert_eq!(code, 403, "{test_denied}");
    assert_eq!(
        test_denied["detail"]["error_code"],
        "desktop_session_required"
    );

    let bridge_denied = parse_json_response(&service.handle_http_with_ctx(
        b"POST /api/jev/test HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nContent-Length: 2\r\n\r\n{}",
        laser_contracts::CallerContext::McpBridge,
    ));
    assert_eq!(
        bridge_denied["detail"]["error_code"],
        "desktop_session_required"
    );

    let (code, unauth_status) = desktop_request(&service, "GET", "/api/jev/status", None, None);
    assert_eq!(code, 200, "{unauth_status}");
    assert_eq!(unauth_status["result"]["masked_key"], "");

    let (code, auth_status) =
        desktop_request(&service, "GET", "/api/jev/status", None, Some(&session));
    assert_eq!(code, 200, "{auth_status}");
    assert!(
        !auth_status["result"]["masked_key"]
            .as_str()
            .unwrap_or("")
            .is_empty()
    );

    // 无桌面会话（独立 moss-host 模式）时，局域网配对会话读取 /api/jev/status 同样隐藏 masked_key，
    // 且 MCP 桥 / 语音调用方不得触发 /api/system/check-update 外联检查。
    let host_db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    host_db
        .lock()
        .unwrap()
        .set_secret(JEV_API_KEY_SECRET, "sk-or-v1-secret-9876", 1.0)
        .unwrap();
    let host_service = cors_test_service()
        .with_runtime_path(temp.path().to_path_buf())
        .with_runtime_db(host_db);
    let lan_status = parse_json_response(&host_service.handle_http_with_ctx(
        b"GET /api/jev/status HTTP/1.1\r\nHost: 127.0.0.1:9666\r\n\r\n",
        laser_contracts::CallerContext::Lan {
            pairing_id: "phone-1".into(),
        },
    ));
    assert_eq!(lan_status["result"]["masked_key"], "", "{lan_status}");

    let bridge_update = parse_json_response(&host_service.handle_http_with_ctx(
            b"POST /api/system/check-update HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nContent-Length: 2\r\n\r\n{}",
            laser_contracts::CallerContext::McpBridge,
        ));
    assert_eq!(
        bridge_update["detail"]["error_code"], "desktop_session_required",
        "{bridge_update}"
    );
}

#[test]
fn n190_settings_jev_api_key_update_and_delete_sync_openrouter_voice_jev_profile_without_touching_relay()
 {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("settings.json"),
        serde_json::json!({
            "jev_enabled": true,
            "voice": {
                "builtin_jev": {
                    "active_profile": "default",
                    "profiles": [
                        {
                            "id": "default",
                            "name": "OpenRouter",
                            "url": "https://openrouter.ai/api/alpha/decisions",
                            "model": "typesafe/jev-1.14"
                        },
                        {
                            "id": "relay",
                            "name": "Relay",
                            "url": "https://jev-relay.example.test/v1/decisions",
                            "model": "typesafe/jev-1.14"
                        }
                    ]
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    {
        let guard = db.lock().unwrap();
        guard
            .set_secret(JEV_API_KEY_SECRET, "sk-or-old", 1.0)
            .unwrap();
        guard
            .set_secret("voice.jev.profile.default", "sk-or-old", 1.0)
            .unwrap();
        guard
            .set_secret("voice.jev.profile.relay", "sk-relay-keep", 1.0)
            .unwrap();
    }
    let service = cors_test_service()
        .with_runtime_path(temp.path().to_path_buf())
        .with_runtime_db(db.clone());
    let session = service.enable_desktop_session().unwrap();

    let (code, saved) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({ "jev_api_key": "sk-or-new" })),
        Some(&session),
    );
    assert_eq!(code, 200, "{saved}");
    {
        let guard = db.lock().unwrap();
        assert_eq!(
            guard.get_secret(JEV_API_KEY_SECRET).unwrap().as_deref(),
            Some("sk-or-new")
        );
        assert_eq!(
            guard
                .get_secret("voice.jev.profile.default")
                .unwrap()
                .as_deref(),
            Some("sk-or-new")
        );
        assert_eq!(
            guard
                .get_secret("voice.jev.profile.relay")
                .unwrap()
                .as_deref(),
            Some("sk-relay-keep")
        );
    }

    let (code, deleted) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({ "jev_delete_api_key": true })),
        Some(&session),
    );
    assert_eq!(code, 200, "{deleted}");
    {
        let guard = db.lock().unwrap();
        assert!(guard.get_secret(JEV_API_KEY_SECRET).unwrap().is_none());
        assert!(
            guard
                .get_secret("voice.jev.profile.default")
                .unwrap()
                .is_none()
        );
        assert_eq!(
            guard
                .get_secret("voice.jev.profile.relay")
                .unwrap()
                .as_deref(),
            Some("sk-relay-keep")
        );
    }
}

#[test]
fn draw_state_persists_across_port_changes_and_enforces_caller_and_validation_boundaries() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_path = temp.path().to_path_buf();
    let service = cors_test_service().with_runtime_path(runtime_path.clone());

    let (code, initial) = desktop_request(&service, "GET", "/api/draw/state", None, None);
    assert_eq!(code, 200, "{initial}");
    assert_eq!(initial["result"]["exists"], false);
    assert!(initial["result"]["scene"].is_null());

    let fp = "a".repeat(64);
    let (code, saved) = desktop_request(
        &service,
        "POST",
        "/api/draw/state",
        Some(&serde_json::json!({
            "scene": "{\"version\":1,\"elements\":[{\"id\":\"r1\"}]}",
            "last_preview": "{\"workflowId\":\"wf-1\",\"sceneRev\":\"r1:1:1\",\"formSig\":\"{}\"}",
            "form": {
                "material": "椴木",
                "width_mm": "80",
                "halftone_cell_mm": "0.8",
                "halftone_angle_deg": "45",
                "gray_min_power_percent": "12",
            },
            "last_accepted_fingerprint": fp.to_ascii_uppercase(),
        })),
        None,
    );
    assert_eq!(code, 200, "{saved}");
    assert_eq!(saved["result"]["exists"], true);
    assert_eq!(saved["result"]["last_accepted_fingerprint"], fp);
    assert_eq!(saved["result"]["form"]["halftone_cell_mm"], "0.8");
    assert_eq!(saved["result"]["form"]["halftone_angle_deg"], "45");
    assert_eq!(saved["result"]["form"]["gray_min_power_percent"], "12");

    // 部分字段补丁不得清掉已保存的画布和预览指针
    let (code, patched) = desktop_request(
        &service,
        "POST",
        "/api/draw/state",
        Some(&serde_json::json!({
            "form": { "width_mm": "120" }
        })),
        None,
    );
    assert_eq!(code, 200, "{patched}");
    assert_eq!(
        patched["result"]["scene"],
        "{\"version\":1,\"elements\":[{\"id\":\"r1\"}]}"
    );
    assert_eq!(patched["result"]["form"]["material"], "椴木");
    assert_eq!(patched["result"]["form"]["width_mm"], "120");
    assert_eq!(patched["result"]["form"]["halftone_cell_mm"], "0.8");
    assert_eq!(patched["result"]["form"]["halftone_angle_deg"], "45");
    assert_eq!(patched["result"]["form"]["gray_min_power_percent"], "12");

    // 模拟桌面端端口回退重启后的新 ApiService 实例（仅共享同一 RuntimeRoot）
    let restarted = cors_test_service().with_runtime_path(runtime_path);
    let (code, reloaded) = desktop_request(&restarted, "GET", "/api/draw/state", None, None);
    assert_eq!(code, 200, "{reloaded}");
    assert_eq!(reloaded["result"]["exists"], true);
    assert_eq!(
        reloaded["result"]["last_preview"],
        "{\"workflowId\":\"wf-1\",\"sceneRev\":\"r1:1:1\",\"formSig\":\"{}\"}"
    );
    assert_eq!(reloaded["result"]["form"]["material"], "椴木");
    assert_eq!(reloaded["result"]["form"]["halftone_cell_mm"], "0.8");
    assert_eq!(reloaded["result"]["form"]["halftone_angle_deg"], "45");
    assert_eq!(reloaded["result"]["form"]["gray_min_power_percent"], "12");
    assert_eq!(reloaded["result"]["last_accepted_fingerprint"], fp);

    // 失败路径：非法参数返回 400；局域网（LAN）读写与语音/MCP 桥全部 403
    let (code, bad_form) = desktop_request(
        &restarted,
        "POST",
        "/api/draw/state",
        Some(&serde_json::json!({ "form": { "bad-key!": "x" } })),
        None,
    );
    assert_eq!(code, 400, "{bad_form}");
    let (code, bad_fp) = desktop_request(
        &restarted,
        "POST",
        "/api/draw/state",
        Some(&serde_json::json!({ "last_accepted_fingerprint": "not-hex" })),
        None,
    );
    assert_eq!(code, 400, "{bad_fp}");

    let parse_with_status = |raw: Vec<u8>| -> (u16, serde_json::Value) {
        let status = String::from_utf8_lossy(&raw[9..12]).parse::<u16>().unwrap();
        (status, parse_json_response(&raw))
    };

    let (lan_read_status, lan_read) = parse_with_status(restarted.handle_http_with_ctx(
        b"GET /api/draw/state HTTP/1.1\r\nHost: 127.0.0.1:9666\r\n\r\n",
        laser_contracts::CallerContext::Lan {
            pairing_id: "phone-1".into(),
        },
    ));
    assert_eq!(lan_read_status, 403, "{lan_read}");
    assert_eq!(lan_read["success"], false, "{lan_read}");
    assert!(
        lan_read["result"].as_str().unwrap_or("").contains("本机"),
        "{lan_read}"
    );

    let (lan_write_status, lan_write) = parse_with_status(restarted.handle_http_with_ctx(
        b"POST /api/draw/state HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nContent-Length: 2\r\n\r\n{}",
        laser_contracts::CallerContext::Lan {
            pairing_id: "phone-1".into(),
        },
    ));
    assert_eq!(lan_write_status, 403, "{lan_write}");
    assert_eq!(lan_write["success"], false, "{lan_write}");
    assert!(
        lan_write["result"]
            .as_str()
            .unwrap_or("")
            .contains("局域网")
            || lan_write["result"].as_str().unwrap_or("").contains("只读"),
        "{lan_write}"
    );

    let (bridge_read_status, bridge_read) = parse_with_status(restarted.handle_http_with_ctx(
        b"GET /api/draw/state HTTP/1.1\r\nHost: 127.0.0.1:9666\r\n\r\n",
        laser_contracts::CallerContext::McpBridge,
    ));
    assert_eq!(bridge_read_status, 403, "{bridge_read}");
    assert_eq!(bridge_read["success"], false, "{bridge_read}");
}

#[test]
fn draw_state_recovers_corrupt_files_and_discards_connection_fields() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("draw_state.json");
    let service = cors_test_service().with_runtime_path(root.path().to_path_buf());
    // GET 和 POST 都应自行处理损坏文件，逐个保留原始字节。
    std::fs::write(&file, "{broken").unwrap();
    let (code, empty) = desktop_request(&service, "GET", "/api/draw/state", None, None);
    assert_eq!(code, 200, "{empty}");
    assert_eq!(empty["result"]["exists"], false);
    std::fs::write(&file, r#"{"scene":42}"#).unwrap();
    let (code, saved) = desktop_request(
        &service,
        "POST",
        "/api/draw/state",
        Some(&serde_json::json!({ "form": {
            "material": "椴木", "network_host": "example.invalid", "port": "COM9",
            "host": "example.invalid", "network_telnet_port": "23",
            "connection_mode": "network", "token": {"test_value": true}
        }})),
        None,
    );
    assert_eq!(code, 200, "{saved}");
    assert_eq!(
        saved["result"]["form"],
        serde_json::json!({"material":"椴木"})
    );
    let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(stored["form"], serde_json::json!({"material":"椴木"}));
    let mut backups = std::fs::read_dir(root.path())
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("draw_state.json.corrupt-")
        })
        .map(|entry| std::fs::read_to_string(entry.path()).unwrap())
        .collect::<Vec<_>>();
    backups.sort_unstable();
    assert_eq!(backups, [r#"{"scene":42}"#, "{broken"]);
}

#[test]
fn d5_system_info_includes_engrave_route_and_text_origin() {
    let temp = tempfile::tempdir().unwrap();
    let service = cors_test_service().with_runtime_path(temp.path().to_path_buf());

    let (code, info_default) = desktop_request(&service, "GET", "/api/system/info", None, None);
    assert_eq!(code, 200, "{info_default}");
    assert_eq!(
        info_default["result"]["laser_engrave_route"], "vector",
        "默认雕刻路线应随 /api/system/info 返回：{info_default}"
    );
    assert_eq!(
        info_default["result"]["laser_text_origin"], "center",
        "默认文字对刀起点应随 /api/system/info 返回：{info_default}"
    );

    let (code, _) = desktop_request(
        &service,
        "POST",
        "/api/engrave-route",
        Some(&serde_json::json!({ "route": "image" })),
        None,
    );
    assert_eq!(code, 200);
    let (code, _) = desktop_request(
        &service,
        "POST",
        "/api/text-origin",
        Some(&serde_json::json!({ "origin": "lower_left" })),
        None,
    );
    assert_eq!(code, 200);

    let (code, info_updated) = desktop_request(&service, "GET", "/api/system/info", None, None);
    assert_eq!(code, 200, "{info_updated}");
    assert_eq!(info_updated["result"]["laser_engrave_route"], "image");
    assert_eq!(info_updated["result"]["laser_text_origin"], "lower_left");

    // 局域网只读客户端轮询 /api/system/info 同样能同步到最新雕刻路线与文字对刀起点
    let lan_info = parse_json_response(&service.handle_http_with_ctx(
        b"GET /api/system/info HTTP/1.1\r\nHost: 192.0.2.5:8080\r\n\r\n",
        laser_contracts::CallerContext::Lan {
            pairing_id: "lan-test".into(),
        },
    ));
    assert_eq!(lan_info["result"]["laser_engrave_route"], "image");
    assert_eq!(lan_info["result"]["laser_text_origin"], "lower_left");
}

#[test]
fn d5_draw_state_persists_custom_params_and_selected_only() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_path = temp.path().to_path_buf();
    let service = cors_test_service().with_runtime_path(runtime_path.clone());

    let (code, saved) = desktop_request(
        &service,
        "POST",
        "/api/draw/state",
        Some(&serde_json::json!({
            "form": {
                "material": "椴木",
                "custom_params": "true",
                "custom_power": "65",
                "custom_feed": "1100",
                "custom_passes": "3",
                "selected_only": "true",
            }
        })),
        None,
    );
    assert_eq!(code, 200, "{saved}");
    assert_eq!(saved["result"]["form"]["custom_params"], "true", "{saved}");
    assert_eq!(saved["result"]["form"]["custom_power"], "65", "{saved}");
    assert_eq!(saved["result"]["form"]["custom_feed"], "1100", "{saved}");
    assert_eq!(saved["result"]["form"]["custom_passes"], "3", "{saved}");
    assert_eq!(saved["result"]["form"]["selected_only"], "true", "{saved}");

    let restarted = cors_test_service().with_runtime_path(runtime_path);
    let (code, reloaded) = desktop_request(&restarted, "GET", "/api/draw/state", None, None);
    assert_eq!(code, 200, "{reloaded}");
    assert_eq!(reloaded["result"]["form"]["custom_params"], "true");
    assert_eq!(reloaded["result"]["form"]["custom_power"], "65");
    assert_eq!(reloaded["result"]["form"]["custom_feed"], "1100");
    assert_eq!(reloaded["result"]["form"]["custom_passes"], "3");
    assert_eq!(reloaded["result"]["form"]["selected_only"], "true");
}

/// n105 完整过程记录：默认开（n213）；只有桌面（或无桌面会话时的本机回环）能开关、查看与清空，语音 / 局域网一律拒绝。
#[test]
fn process_trace_switch_status_and_clear_are_desktop_only() {
    let temp = tempfile::tempdir().unwrap();
    let service = cors_test_service().with_runtime_path(temp.path().to_path_buf());
    let info = parse_json_response(
        &service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(
        info["result"]["process_trace_enabled"], true,
        "未设置时默认开启（n213）"
    );
    assert!(
        info["result"].get("process_trace_dir").is_none(),
        "公开的系统信息不带本机目录"
    );

    let status = post_json(
        &service,
        "/api/process-trace",
        &serde_json::json!({"action": "status"}),
    );
    assert_eq!(status["success"], true, "{status}");
    assert_eq!(status["result"]["enabled"], true);
    assert_eq!(status["result"]["custom_dir"], serde_json::Value::Null);
    assert_eq!(status["result"]["available"], true);
    assert_eq!(status["result"]["error"], serde_json::Value::Null);
    assert_eq!(status["result"]["bytes"], 0);
    assert_eq!(
        status["result"]["retention_days"], 0,
        "未设置保留时长按永久保存"
    );
    assert!(status["result"]["low_disk"].is_boolean(), "{status}");
    assert!(
        status["result"].get("max_bytes").is_none(),
        "n110 起不按大小限制"
    );
    assert!(
        status["result"]["dir"]
            .as_str()
            .unwrap()
            .ends_with("process-trace")
    );

    let bad = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"process_trace_enabled": "yes"}),
    );
    assert_eq!(bad["success"], false, "{bad}");

    let off = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"process_trace_enabled": false}),
    );
    assert_eq!(off["success"], true, "{off}");
    assert_eq!(
        parse_json_response(
            &service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: localhost\r\n\r\n")
        )["result"]["process_trace_enabled"],
        false,
        "用户显式关闭的保持关闭"
    );
    let saved = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"process_trace_enabled": true}),
    );
    assert_eq!(saved["success"], true, "{saved}");
    assert_eq!(
        parse_json_response(
            &service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: localhost\r\n\r\n")
        )["result"]["process_trace_enabled"],
        true
    );
    // 保存后立即生效（不用等 2 秒缓存）
    let trace = service.process_trace().unwrap();
    assert!(trace.enabled());
    trace.record(
        "laser",
        "激光",
        "generate",
        "生成预览",
        serde_json::json!({"text": "你好"}),
    );
    let status = post_json(
        &service,
        "/api/process-trace",
        &serde_json::json!({"action": "status"}),
    );
    assert!(status["result"]["bytes"].as_u64().unwrap() > 0, "{status}");
    assert_eq!(status["result"]["days"], 1);

    // 语音身份与局域网不能开关、查看或清空
    for ctx in [
        laser_contracts::CallerContext::Voice {
            device_id: "d".into(),
            session_id: "s".into(),
        },
        laser_contracts::CallerContext::Lan {
            pairing_id: "p".into(),
        },
    ] {
        for (path, body) in [
            ("/api/process-trace", r#"{"action":"clear"}"#),
            ("/api/settings", r#"{"process_trace_enabled":false}"#),
        ] {
            let request = format!(
                "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let denied =
                parse_json_response(&service.handle_http_with_ctx(request.as_bytes(), ctx.clone()));
            assert_eq!(denied["success"], false, "{path} {denied}");
        }
    }
    assert!(trace.enabled(), "被拒绝的请求不改开关");
    assert!(trace.usage().bytes > 0, "被拒绝的请求不清空");
    assert!(
        is_reference_data_write("POST", "/api/process-trace", b"{}"),
        "手机连接不允许操作"
    );

    let cleared = post_json(
        &service,
        "/api/process-trace",
        &serde_json::json!({"action": "clear"}),
    );
    assert_eq!(cleared["result"]["bytes"], 0, "{cleared}");
    let unknown = post_json(
        &service,
        "/api/process-trace",
        &serde_json::json!({"action": "delete_all"}),
    );
    assert_eq!(unknown["success"], false);
}

#[test]
fn system_info_process_trace_enabled_matches_effective_trace_when_settings_corrupt() {
    let temp = tempfile::tempdir().unwrap();
    let service = cors_test_service().with_runtime_path(temp.path().to_path_buf());
    let off = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"process_trace_enabled": false}),
    );
    assert_eq!(off["success"], true, "{off}");

    // 用户显式关掉后 settings.json 损坏：/api/system/info 必须与 ProcessTrace 一致报 false，不能误报开启
    let settings_file = laser_runtime::settings_store::settings_path(temp.path());
    std::fs::write(&settings_file, b"{corrupt").unwrap();
    service.process_trace().unwrap().invalidate();
    let info = parse_json_response(
        &service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(info["result"]["process_trace_enabled"], false, "{info}");

    // 启动时 settings.json 已损坏（从未读到有效值）：同样报 false
    let fresh = tempfile::tempdir().unwrap();
    std::fs::write(
        laser_runtime::settings_store::settings_path(fresh.path()),
        b"{corrupt",
    )
    .unwrap();
    let fresh_service = cors_test_service().with_runtime_path(fresh.path().to_path_buf());
    let fresh_info = parse_json_response(
        &fresh_service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(
        fresh_info["result"]["process_trace_enabled"], false,
        "{fresh_info}"
    );
}

#[test]
fn process_trace_directory_is_reported_but_http_cannot_change_it() {
    let temp = tempfile::tempdir().unwrap();
    let selected = tempfile::tempdir().unwrap();
    let service = cors_test_service().with_runtime_path(temp.path().to_path_buf());
    let trace = service.process_trace().unwrap();
    trace.set_directory(Some(selected.path())).unwrap();
    let chosen = trace.dir();
    assert!(chosen.ends_with("moss-process-trace"));
    assert_eq!(
        chosen.parent().unwrap().canonicalize().unwrap(),
        selected.path().canonicalize().unwrap()
    );
    let status = post_json(
        &service,
        "/api/process-trace",
        &serde_json::json!({"action": "status"}),
    );
    assert_eq!(status["result"]["dir"], serde_json::json!(chosen));
    assert_eq!(status["result"]["custom_dir"], serde_json::json!(chosen));
    assert_eq!(status["result"]["available"], true);
    // 2026-12-04（n213）起默认开启：先显式关闭，再验证被拒绝的请求不会顺带打开它
    let off = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"process_trace_enabled": false}),
    );
    assert_eq!(off["success"], true, "{off}");
    assert!(!trace.enabled());
    for value in [serde_json::json!(temp.path()), serde_json::Value::Null] {
        let rejected = post_json(
            &service,
            "/api/settings",
            &serde_json::json!({"process_trace_dir": value, "process_trace_enabled": true}),
        );
        assert_eq!(rejected["success"], false, "{rejected}");
        assert_eq!(
            rejected["result"],
            "过程记录保存位置只能通过桌面文件夹选择框修改"
        );
        assert_eq!(trace.dir(), chosen);
        assert!(!trace.enabled(), "拒绝整个请求，不能部分保存其他设置");
    }
    let body = serde_json::json!({"process_trace_dir": temp.path()}).to_string();
    let request = format!(
        "PATCH /api/settings HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let rejected = parse_json_response(&service.handle_http(request.as_bytes()));
    assert_eq!(rejected["success"], false, "PATCH 也没有设置路径入口");
    assert_eq!(trace.dir(), chosen);

    let info = parse_json_response(
        &service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert!(info["result"].get("process_trace_dir").is_none());
    assert!(info["result"].get("custom_dir").is_none());
    assert!(
        !info
            .to_string()
            .contains(&chosen.to_string_lossy().to_string())
    );

    let unplugged = chosen.with_file_name("unplugged");
    std::fs::rename(&chosen, &unplugged).unwrap();
    let unavailable = post_json(
        &service,
        "/api/process-trace",
        &serde_json::json!({"action": "status"}),
    );
    assert_eq!(unavailable["result"]["available"], false);
    assert!(unavailable["result"]["error"].is_string());
    assert_eq!(unavailable["result"]["dir"], serde_json::json!(chosen));
    assert!(!chosen.exists(), "状态查询不能重建缺失的自选目录");
    std::fs::rename(&unplugged, &chosen).unwrap();
    let restored = post_json(
        &service,
        "/api/process-trace",
        &serde_json::json!({"action": "status"}),
    );
    assert_eq!(restored["result"]["available"], true);
}

/// n105：完整过程记录打开后，改动类接口调用按先后记进时间线（发起方、做什么、结果），密钥隐藏，只读轮询不记。
#[test]
fn process_trace_timeline_records_api_calls_in_order_and_hides_secrets() {
    let temp = tempfile::tempdir().unwrap();
    let service = cors_test_service().with_runtime_path(temp.path().to_path_buf());
    let enabled = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"process_trace_enabled": true}),
    );
    assert_eq!(enabled["success"], true, "{enabled}");
    post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"auto_check_update": false}),
    );
    post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"jev_api_key": "fake-jev-value-for-trace-test"}),
    );
    post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"mcp_endpoint": "wss://mcp.example.com/ws?TOKEN=secret-ep-token-123"}),
    );
    post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
    );
    // 缺省 action 的 /api/workflow 等价只读 status，以及无 action 的材料实验室只读 POST，均不记入时间线
    post_json(&service, "/api/workflow", &serde_json::json!({}));
    post_json(
        &service,
        "/api/material-lab/status",
        &serde_json::json!({"calibration_id": "cal-1"}),
    );
    post_json(&service, "/api/material-lab/recent", &serde_json::json!({}));
    post_json(
        &service,
        "/api/process-trace",
        &serde_json::json!({"action": "status"}),
    );
    service.process_trace().unwrap().flush();
    let day = std::fs::read_dir(temp.path().join(laser_runtime::process_trace::TRACE_DIR))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let timeline =
        std::fs::read_to_string(day.join(laser_runtime::process_trace::TIMELINE_JSONL)).unwrap();
    assert!(
        !timeline.contains("fake-jev-value-for-trace-test"),
        "密钥不进记录：{timeline}"
    );
    assert!(
        !timeline.contains("secret-ep-token-123"),
        "端点 URL 中的大小写 token 也不进记录：{timeline}"
    );
    let lines: Vec<serde_json::Value> = timeline
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let steps: Vec<&str> = lines.iter().filter_map(|l| l["step"].as_str()).collect();
    // n110：每次改动类调用记开始与结束两步，共 4 次调用 8 条（只读轮询全部过滤）；
    // 打开开关那次调用开始时开关还关着，处理完补记开始这一步
    assert_eq!(lines.len(), 8, "{steps:?}");
    let kinds: Vec<&str> = lines.iter().map(|l| l["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["api_begin", "api_call"].repeat(4), "{steps:?}");
    for pair in lines.chunks(2) {
        assert_eq!(pair[0]["call"], pair[1]["call"], "开始与结束编号对得上");
    }
    assert!(
        steps[0].contains("修改设置：process_trace_enabled（开始处理"),
        "{steps:?}"
    );
    assert!(
        steps[1].contains("修改设置：process_trace_enabled → 成功"),
        "{steps:?}"
    );
    assert!(
        steps[3].contains("修改设置：auto_check_update → 成功"),
        "{steps:?}"
    );
    assert!(steps[4].contains("修改设置：jev_api_key"), "{steps:?}");
    assert_eq!(lines[4]["request"]["jev_api_key"], "[已隐藏]");
    assert_eq!(
        lines[6]["request"]["mcp_endpoint"], "wss://mcp.example.com/ws?TOKEN=[已隐藏]",
        "只隐藏令牌本身，地址其余部分保留"
    );
    assert_eq!(lines[0]["flow"], "激光");
    let seqs: Vec<u64> = lines.iter().map(|l| l["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "按先后编号：{seqs:?}");
    assert!(!timeline.contains("\"recent\""), "只读轮询不进时间线");
    assert!(
        !timeline.contains("/api/material-lab/status")
            && !timeline.contains("/api/material-lab/recent"),
        "材料实验室只读 POST 不进时间线：{timeline}"
    );
    let readable =
        std::fs::read_to_string(day.join(laser_runtime::process_trace::TIMELINE_TXT)).unwrap();
    assert_eq!(readable.lines().count(), 8);
    assert!(
        !readable.contains("secret-ep-token-123")
            && !readable.contains("fake-jev-value-for-trace-test"),
        "可读时间线不得泄露凭据：{readable}"
    );
    assert!(
        readable.contains("[激光] 本机发起的修改设置：auto_check_update → 成功"),
        "{readable}"
    );
}

#[test]
fn system_info_and_stop_targets_expose_caller_capability_flags() {
    let service = cors_test_service();
    let token = service.enable_desktop_session().unwrap();

    // 1. 携带桌面会话的本机请求：拥有操作员设置、材料/路线写入与确认停稳三项权限
    let desktop_info_req = format!(
        "GET /api/system/info HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nX-Moss-Desktop-Session: {token}\r\n\r\n"
    );
    let desktop_info = parse_json_response(&service.handle_http(desktop_info_req.as_bytes()));
    assert_eq!(desktop_info["result"]["can_edit_operator_settings"], true);
    assert_eq!(desktop_info["result"]["can_write_reference_data"], true);
    assert_eq!(desktop_info["result"]["can_acknowledge_stop"], true);

    let desktop_targets_req = format!(
        "GET /api/jobs/stop-targets HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nX-Moss-Desktop-Session: {token}\r\n\r\n"
    );
    let desktop_targets = parse_json_response(&service.handle_http(desktop_targets_req.as_bytes()));
    assert_eq!(desktop_targets["result"]["can_acknowledge_stop"], true);

    // 2. 桌面版运行时同机外部浏览器（无桌面会话）：不能改操作员设置、不能确认停稳，回环仍可读写材料与路线
    let loopback_browser_info = parse_json_response(
        &service.handle_http(b"GET /api/system/info HTTP/1.1\r\nHost: 127.0.0.1:9666\r\n\r\n"),
    );
    assert_eq!(
        loopback_browser_info["result"]["can_edit_operator_settings"],
        false
    );
    assert_eq!(
        loopback_browser_info["result"]["can_write_reference_data"],
        true
    );
    assert_eq!(
        loopback_browser_info["result"]["can_acknowledge_stop"],
        false
    );

    let loopback_browser_targets = parse_json_response(
        &service
            .handle_http(b"GET /api/jobs/stop-targets HTTP/1.1\r\nHost: 127.0.0.1:9666\r\n\r\n"),
    );
    assert_eq!(
        loopback_browser_targets["result"]["can_acknowledge_stop"],
        false
    );

    // 3. 局域网非回环访问：不能改设置、不能写材料/路线
    let lan_info = parse_json_response(&service.handle_http_from(
        b"GET /api/system/info HTTP/1.1\r\nHost: 192.0.2.10:9666\r\n\r\n",
        false,
        "192.0.2.50",
        None,
    ));
    assert_eq!(lan_info["result"]["can_edit_operator_settings"], false);
    assert_eq!(lan_info["result"]["can_write_reference_data"], false);
    assert_eq!(lan_info["result"]["can_acknowledge_stop"], false);
}

#[test]
fn connection_check_reports_soft_limits_homing_identity_and_remembers_firmware_work_area() {
    use std::io::{BufRead, BufReader, Write};
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let service = cors_test_service()
        .with_runtime_path(temp.path().to_path_buf())
        .with_generated_root(gen_dir);

    // 1) 未握手记下固件行程时，省略 work_area_* 回退默认 100 mm：180 mm 宽矩阵被拦截，而显式带 work_area 时按请求值放行
    let matrix_150 = serde_json::json!({
        "material": "椴木",
        "thickness_mm": 3,
        "laser_mode": "engrave",
        "engraving_mode": "raster",
        "rows": 2,
        "columns": 12,
        "cell_size_mm": 10.0,
        "cell_gap_mm": 2.0
    });
    let unprobed_body = matrix_150.to_string();
    let unprobed_resp = parse_json_response(
        &service.handle_http(
            format!(
                "POST /api/material-lab/preview HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                unprobed_body.len(),
                unprobed_body
            )
            .as_bytes(),
        ),
    );
    assert_eq!(
        unprobed_resp["success"], false,
        "未记下固件行程且未传 work_area 时应回退 100 mm 拦截: {unprobed_resp}"
    );
    assert!(
        unprobed_resp["result"]
            .as_str()
            .unwrap_or("")
            .contains("100×100"),
        "{unprobed_resp}"
    );

    let mut explicit_matrix = matrix_150.clone();
    explicit_matrix["work_area_width_mm"] = serde_json::json!(220);
    explicit_matrix["work_area_height_mm"] = serde_json::json!(150);
    let explicit_body = explicit_matrix.to_string();
    let explicit_resp = parse_json_response(
        &service.handle_http(
            format!(
                "POST /api/material-lab/preview HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                explicit_body.len(),
                explicit_body
            )
            .as_bytes(),
        ),
    );
    assert_eq!(
        explicit_resp["success"], true,
        "显式传 work_area_* 时优先按请求值校验: {explicit_resp}"
    );

    // 2) 工作台握手成功后，返回 soft_limits_enabled、homing_enabled、identity，并将固件 X/Y 行程持久化到 laser_verified_connection
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok() && !line.is_empty() {
                match line.trim().trim_start_matches('?') {
                    "$$" => {
                        let _ = write!(
                            writer,
                            "$20=0\r\n$22=1\r\n$23=0\r\n$32=1\r\n$110=5000.0\r\n$111=3000.0\r\n$120=900.0\r\n$121=800.0\r\n$130=320.0\r\n$131=220.0\r\nok\r\n"
                        );
                    }
                    "$CD" => {
                        let _ = write!(writer, "error:3\r\n");
                    }
                    "$I" => {
                        let _ = write!(writer, "[VER:1.1h.20190825:]\r\n[OPT:V,15,128]\r\nok\r\n");
                    }
                    _ => {
                        let _ = write!(writer, "ok\r\n");
                    }
                }
                line.clear();
            }
        }
    });
    let check_body = format!(
        r#"{{"connection_mode":"network","network_host":"127.0.0.1","network_telnet_port":{port},"network_timeout":2}}"#
    );
    let check_resp = parse_json_response(
        &service.handle_http(
            format!(
                "POST /api/connection/check HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                check_body.len(),
                check_body
            )
            .as_bytes(),
        ),
    );
    assert_eq!(check_resp["result"]["connected"], true, "{check_resp}");
    assert_eq!(check_resp["result"]["soft_limits_enabled"], false);
    assert_eq!(check_resp["result"]["homing_enabled"], true);
    assert_eq!(
        check_resp["result"]["identity"],
        serde_json::json!({
            "firmware": "Grbl",
            "version": "1.1h.20190825",
            "machine_name": null
        })
    );
    let remembered = service.verified_connection().expect("verified_connection");
    assert_eq!(remembered["machine_limits"]["x_travel_mm"], 320.0);
    assert_eq!(remembered["machine_limits"]["y_travel_mm"], 220.0);

    // 3) 之后省略 work_area_* 的生成路由（矩阵、文字等）自动采用记下的 320×220 mm 固件行程；重启后同样生效
    let reloaded = cors_test_service()
        .with_runtime_path(temp.path().to_path_buf())
        .with_generated_root(temp.path().join("generated"));
    let remembered_resp = parse_json_response(
        &reloaded.handle_http(
            format!(
                "POST /api/material-lab/preview HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                unprobed_body.len(),
                unprobed_body
            )
            .as_bytes(),
        ),
    );
    assert_eq!(
        remembered_resp["success"], true,
        "省略 work_area_* 且已握手时应采用记忆的 320×220 mm 固件行程: {remembered_resp}"
    );

    // 显式传更小的 work_area_width_mm=120 时仍以请求参数为准，不拿 320 mm 覆盖请求值
    let mut smaller_explicit = matrix_150;
    smaller_explicit["work_area_width_mm"] = serde_json::json!(120);
    smaller_explicit["work_area_height_mm"] = serde_json::json!(120);
    let smaller_body = smaller_explicit.to_string();
    let smaller_resp = parse_json_response(
        &reloaded.handle_http(
            format!(
                "POST /api/material-lab/preview HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                smaller_body.len(),
                smaller_body
            )
            .as_bytes(),
        ),
    );
    assert_eq!(
        smaller_resp["success"], false,
        "显式传 work_area 时不得被记忆的固件行程覆盖: {smaller_resp}"
    );

    // 4) 省略 machine_motion 的 AI/MCP 生成请求自动沿用握手记忆的固件最大速度与加速度，触发超速提示
    let ai_fast_text = serde_json::json!({
        "text": "MOSS",
        "material": "椴木",
        "thickness_mm": 3,
        "manual_params": {"power_percent": 40, "feed_rate": 4500, "passes": 1}
    })
    .to_string();
    let ai_fast_resp = parse_json_response(
        &reloaded.handle_http(
            format!(
                "POST /api/text-task/generate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                ai_fast_text.len(),
                ai_fast_text
            )
            .as_bytes(),
        ),
    );
    assert_eq!(ai_fast_resp["success"], true, "{ai_fast_resp}");
    assert_eq!(
        ai_fast_resp["result"]["artifacts"]["warnings"][0].as_str(),
        Some(
            "雕刻速度 4500 mm/min 超过固件最大速度 3000 mm/min，固件会自动降速，工时与出光效果会偏离设定"
        ),
        "省略 machine_motion 时应沿用握手记下的固件最大速度告警: {ai_fast_resp}"
    );

    // 5) 请求显式带了另一台未握手的连接目标时，不得套用旧机器记忆的 320×220 mm 行程
    let mut other_target_req = serde_json::json!({
        "material": "椴木",
        "thickness_mm": 3,
        "rows": 8,
        "columns": 8,
        "connection_mode": "network",
        "network_host": "192.0.2.99",
        "network_telnet_port": 23
    });
    let other_body = other_target_req.to_string();
    let other_resp = parse_json_response(
        &reloaded.handle_http(
            format!(
                "POST /api/material-lab/preview HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                other_body.len(),
                other_body
            )
            .as_bytes(),
        ),
    );
    assert_eq!(
        other_resp["success"], false,
        "请求指定了不同于 verified_connection 的设备目标时应回退 100×100 mm: {other_resp}"
    );
    let unconfigured_serial_req = serde_json::json!({
        "material": "椴木",
        "thickness_mm": 3,
        "rows": 8,
        "columns": 8,
        "connection_mode": "serial",
        "port": ""
    })
    .to_string();
    let unconfigured_serial_resp = parse_json_response(
        &reloaded.handle_http(
            format!(
                "POST /api/material-lab/preview HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                unconfigured_serial_req.len(),
                unconfigured_serial_req
            )
            .as_bytes(),
        ),
    );
    assert_eq!(
        unconfigured_serial_resp["success"], false,
        "显式切到未选串口模式时不得沿用旧网络机器记忆行程: {unconfigured_serial_resp}"
    );
    other_target_req["network_host"] = serde_json::json!("127.0.0.1");
    other_target_req["network_telnet_port"] = serde_json::json!(port);
    let same_target_body = other_target_req.to_string();
    let same_target_resp = parse_json_response(
        &reloaded.handle_http(
            format!(
                "POST /api/material-lab/preview HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                same_target_body.len(),
                same_target_body
            )
            .as_bytes(),
        ),
    );
    assert_eq!(
        same_target_resp["success"], true,
        "请求目标与 verified_connection 一致时沿用 320×220 mm 行程: {same_target_resp}"
    );
}

#[test]
fn preview_warns_when_feed_exceeds_firmware_max_rate_without_clamping() {
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let service = cors_test_service().with_generated_root(gen_dir);

    let text_req = serde_json::json!({
        "text": "MOSS",
        "material": "椴木",
        "thickness_mm": 3,
        "manual_params": {"power_percent": 40, "feed_rate": 4500, "passes": 1},
        "machine_motion": {
            "x_max_rate_mm_per_min": 5000,
            "y_max_rate_mm_per_min": 3000
        }
    })
    .to_string();
    let text_resp = parse_json_response(
        &service.handle_http(
            format!(
                "POST /api/text-task/generate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                text_req.len(),
                text_req
            )
            .as_bytes(),
        ),
    );
    assert_eq!(text_resp["success"], true, "{text_resp}");
    assert_eq!(
        text_resp["result"]["artifacts"]["actual_params"]["feed_rate"].as_f64(),
        Some(4500.0),
        "速度不得被夹紧改动"
    );
    let warnings = text_resp["result"]["artifacts"]["warnings"]
        .as_array()
        .expect("应返回超速警告数组");
    assert_eq!(
        warnings[0].as_str(),
        Some(
            "雕刻速度 4500 mm/min 超过固件最大速度 3000 mm/min，固件会自动降速，工时与出光效果会偏离设定"
        )
    );

    // 未超过两轴较小最大速度时不返回超速警告
    let ok_req = serde_json::json!({
        "text": "MOSS",
        "material": "椴木",
        "thickness_mm": 3,
        "manual_params": {"power_percent": 40, "feed_rate": 2800, "passes": 1},
        "machine_motion": {
            "x_max_rate_mm_per_min": 5000,
            "y_max_rate_mm_per_min": 3000
        }
    })
    .to_string();
    let ok_resp = parse_json_response(
        &service.handle_http(
            format!(
                "POST /api/text-task/generate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                ok_req.len(),
                ok_req
            )
            .as_bytes(),
        ),
    );
    assert_eq!(ok_resp["success"], true, "{ok_resp}");
    assert!(ok_resp["result"]["artifacts"]["warnings"].is_null());
}

/// LB1：HTTP / MCP / 语音三条入口调用 home 时，固件 `$22=0` 必须在握手预检拦截，不发 `$H`、不触发急停兜底也不留下待确认任务。
#[test]
fn lb1_home_rejected_across_http_mcp_and_voice_when_dollar22_is_zero() {
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let realtime = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let w_clone = written.clone();
    let r_clone = realtime.clone();
    let factory: TransportFactory = std::sync::Arc::new(move |_| {
        struct RecTransport {
            inner: laser_device::FakeGrbl,
            lines: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
            rt: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        }
        impl laser_device::DeviceTransport for RecTransport {
            fn write_line(&self, line: &str) -> Result<(), String> {
                self.lines.lock().unwrap().push(line.to_owned());
                self.inner.write_line(line)
            }
            fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
                self.rt.lock().unwrap().push(cmd.byte());
                self.inner.write_realtime(cmd)
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                self.inner.read_line()
            }
        }
        Ok(Box::new(RecTransport {
            inner: laser_device::FakeGrbl::new([
                "$22=0".to_owned(),
                "$32=1".to_owned(),
                "ok".to_owned(),
                "error:3".to_owned(),
            ]),
            lines: w_clone.clone(),
            rt: r_clone.clone(),
        }))
    });
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    {
        let guard = db.lock().unwrap();
        guard
            .voice_device_seen("dev-lb1", "client-lb1", "", "", "", 0.0)
            .unwrap();
        guard
            .set_voice_device_status("dev-lb1", laser_runtime::VOICE_DEVICE_ALLOWED, 0.0)
            .unwrap();
    }
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_db(db)
    .with_transport_factory(factory);
    let voice_session_id = "voice-lb1-test";
    service
        .register_voice_session("dev-lb1", "client-lb1", voice_session_id)
        .unwrap();

    for ctx in [
        laser_contracts::CallerContext::Desktop,
        laser_contracts::CallerContext::McpBridge,
        laser_contracts::CallerContext::Voice {
            device_id: "dev-lb1".into(),
            session_id: voice_session_id.into(),
        },
    ] {
        written.lock().unwrap().clear();
        realtime.lock().unwrap().clear();
        let (status, body) = service.dispatch_json(
            "POST",
            "/api/safe-action",
            &serde_json::json!({
                "action": "home",
                "confirmed": true,
                "connection_mode": "network",
                "host": "127.0.0.1",
                "telnet_port": 23
            }),
            ctx.clone(),
        );
        assert_eq!(status, 400, "{ctx:?}: {body}");
        assert_eq!(body["success"], false);
        assert_eq!(body["detail"], "homing_disabled", "{body}");
        assert!(
            !written.lock().unwrap().iter().any(|l| l == "$H"),
            "{ctx:?} must not send $H: {:?}",
            written.lock().unwrap()
        );
        assert!(
            realtime.lock().unwrap().is_empty(),
            "{ctx:?} must not send 0x18 fallback: {:?}",
            realtime.lock().unwrap()
        );
        // 也不留下待确认停止任务
        let (_, targets) = service.dispatch_json(
            "GET",
            "/api/jobs/stop-targets",
            &serde_json::Value::Null,
            laser_contracts::CallerContext::Loopback,
        );
        assert_eq!(targets["result"]["jobs"].as_array().unwrap().len(), 0);
    }
}

/// LB2：空跑开关门禁（仅桌面主窗口可开关，局域网/语音/MCP/无桌面会话的回环/带测试头脚本一律 403）+ 限速校验 + 全出口强制改写与关闭恢复。
#[test]
fn lb2_dry_run_switch_gate_and_backend_forced_rewriting() {
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    {
        let guard = db.lock().unwrap();
        guard
            .voice_device_seen("dev-lb2", "client-lb2", "", "", "", 0.0)
            .unwrap();
        guard
            .set_voice_device_status("dev-lb2", laser_runtime::VOICE_DEVICE_ALLOWED, 0.0)
            .unwrap();
    }
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_runtime_db(db)
    .with_generated_root(gen_dir)
    .with_transport_factory(recording_transport_factory(20_000, written.clone()));
    let desktop_token = service.enable_desktop_session().unwrap();
    let voice_sid = "voice-lb2-gate";
    service
        .register_voice_session("dev-lb2", "client-lb2", voice_sid)
        .unwrap();

    // 默认关闭
    let (_, info0) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::Value::Null,
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(info0["result"]["laser_dry_run_enabled"], false);
    assert_eq!(info0["result"]["dry_run_max_feed_mm_min"], 2000);

    // 局域网 / 语音 / MCP / 网关 / 无桌面会话回环 均禁止开关
    for ctx in [
        laser_contracts::CallerContext::Lan {
            pairing_id: "p1".into(),
        },
        laser_contracts::CallerContext::Voice {
            device_id: "dev-lb2".into(),
            session_id: voice_sid.into(),
        },
        laser_contracts::CallerContext::McpBridge,
        laser_contracts::CallerContext::Gateway {
            session_id: "gw".into(),
        },
        laser_contracts::CallerContext::Loopback,
    ] {
        let (st, body) = service.dispatch_json(
            "POST",
            "/api/settings",
            &serde_json::json!({"laser_dry_run_enabled": true}),
            ctx.clone(),
        );
        assert_eq!(st, 403, "{ctx:?} must be denied: {body}");
    }

    // 带 X-Moss-Bench 头的请求即使带桌面会话也禁止开关空跑
    let bench_payload = r#"{"laser_dry_run_enabled":true}"#;
    let bench_req = format!(
        "POST /api/settings HTTP/1.1\r\nHost: localhost\r\nX-Moss-Desktop-Session: {desktop_token}\r\nX-Moss-Bench: dryrun\r\nContent-Length: {}\r\n\r\n{bench_payload}",
        bench_payload.len()
    );
    let bench_resp = parse_json_response(&service.handle_http(bench_req.as_bytes()));
    assert_eq!(bench_resp["success"], false);
    assert_eq!(
        bench_resp["detail"]["error_code"],
        "bench_cannot_toggle_dry_run"
    );

    // 速度上限越界拒绝
    let (bad_st, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": true, "dry_run_max_feed_mm_min": 200}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(bad_st, 400);
    let (bad_st2, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": true, "dry_run_max_feed_mm_min": 6000}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(bad_st2, 400);

    // 未连接激光机时开启空跑返回 409 laser_not_connected（关闭空跑仍放行）
    let (unconn_st, unconn_body) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": true, "dry_run_max_feed_mm_min": 1600}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(unconn_st, 409, "{unconn_body}");
    assert_eq!(unconn_body["detail"]["error_code"], "laser_not_connected");
    assert!(!service.is_dry_run_active());
    let (unconn_off_st, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": false}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(unconn_off_st, 200);

    // 激光模式未开（$32=0）的握手失败不算连通，仍拒绝开启空跑
    let bad_port = fake_grbl_handshake(0);
    let (bad_probe_st, bad_probe_body) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": bad_port,
            "network_timeout": 2
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(bad_probe_st, 200, "{bad_probe_body}");
    assert_eq!(
        bad_probe_body["result"]["connected"], false,
        "{bad_probe_body}"
    );
    assert!(!service.is_laser_connected());

    // 工作台握手连通激光机后，允许开启空跑（限速 1600 -> 折算 200% 倍率后下发上限 F800）
    let port = fake_grbl_handshake(1);
    let (probe_st, probe_body) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": port,
            "network_timeout": 2
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(probe_st, 200, "{probe_body}");
    assert_eq!(probe_body["result"]["connected"], true, "{probe_body}");
    assert!(service.is_laser_connected());

    let (ok_st, ok_body) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": true, "dry_run_max_feed_mm_min": 1600}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(ok_st, 200, "{ok_body}");
    assert_eq!(ok_body["result"]["laser_dry_run_enabled"], true);
    assert_eq!(ok_body["result"]["dry_run_max_feed_mm_min"], 1600);
    assert_eq!(
        ok_body["result"]["laser_dry_run_effective_max_feed_mm_min"],
        800
    );
    assert!(
        ok_body["result"]["laser_dry_run_remaining_seconds"]
            .as_u64()
            .unwrap()
            > 3500
    );

    // 1) 点射（原本带 M3 S10）在空跑期也强制变成 S0
    written.lock().unwrap().clear();
    let (pf_st, pf_body) = service.dispatch_json(
        "POST",
        "/api/device/pointer-fire",
        &serde_json::json!({
            "confirmed": true,
            "power": 10,
            "duration_ms": 50,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 23
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(pf_st, 200, "{pf_body}");
    let pf_lines = written.lock().unwrap().clone();
    assert!(
        pf_lines.iter().any(|l| l == "G21 G94 G1 M5 S0 F800"),
        "{pf_lines:?}"
    );
    assert!(pf_lines.iter().any(|l| l == "M3 S0"), "{pf_lines:?}");
    assert!(
        !pf_lines.iter().any(|l| l.contains("S10")),
        "点射不得出光: {pf_lines:?}"
    );

    // 2) 相对移动（原本发 G0 X5 Y0 F3000）被改写为 G1 X5.000 Y0.000 F800 S0
    written.lock().unwrap().clear();
    let (mv_st, mv_body) = service.dispatch_json(
        "POST",
        "/api/safe-action",
        &serde_json::json!({
            "action": "relative_move",
            "x": 5.0,
            "y": 0.0,
            "feed_rate": 3000.0,
            "confirmed": true,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 23
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(mv_st, 200, "{mv_body}");
    let mv_lines = written.lock().unwrap().clone();
    assert!(
        mv_lines.iter().any(|l| l == "G21 G94 G1 M5 S0 F800"),
        "{mv_lines:?}"
    );
    assert!(
        mv_lines.iter().any(|l| l == "G1 X5.000 Y0.000 F800 S0"),
        "{mv_lines:?}"
    );
    assert!(
        !mv_lines.iter().any(|l| l.starts_with("G0")),
        "G0 须全部改写为限速 G1: {mv_lines:?}"
    );

    // 3) 若中途断连，已开启的空跑仍允许随时手动关闭；关闭后再开则被 409 拒绝
    service.set_laser_connected(false);
    let (off_st, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": false}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(off_st, 200);
    let (re_on_st, re_on_body) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": true}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(re_on_st, 409, "{re_on_body}");
    assert_eq!(re_on_body["detail"]["error_code"], "laser_not_connected");
    written.lock().unwrap().clear();
    let (pf2_st, _) = service.dispatch_json(
        "POST",
        "/api/device/pointer-fire",
        &serde_json::json!({
            "confirmed": true,
            "power": 10,
            "duration_ms": 50,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 23
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(pf2_st, 200);
    assert!(
        written.lock().unwrap().iter().any(|l| l == "M3 S10"),
        "关闭空跑后须恢复原样: {:?}",
        written.lock().unwrap()
    );
}

/// LB4：X-Moss-Bench 请求头只作 ProcessTrace 来源标签（不授任何权限），空跑开启时手动操作也标“空跑模式”。
#[test]
fn lb4_process_trace_tags_bench_sources_and_dry_run_without_granting_privileges() {
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_generated_root(gen_dir);
    let desktop_token = service.enable_desktop_session().unwrap();

    // 打开完整过程记录
    let (st, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({"process_trace_enabled": true}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200);

    // 1) X-Moss-Bench: readonly 绝不授予桌面权限（尝试改设置仍 403）
    let denied_body = r#"{"auto_check_update":false}"#;
    let denied_req = format!(
        "POST /api/settings HTTP/1.1\r\nHost: localhost\r\nX-Moss-Bench: readonly\r\nContent-Length: {}\r\n\r\n{denied_body}",
        denied_body.len()
    );
    let denied_raw = service.handle_http(denied_req.as_bytes());
    assert!(
        denied_raw.starts_with(b"HTTP/1.1 403"),
        "X-Moss-Bench 不得授予权限"
    );

    // 2) 带 X-Moss-Bench: readonly 的生成/检查请求记为 ai_laser_bench_readonly + AI 激光测试 · 只读核对
    let ro_body = r#"{"text":"RO","material":"椴木","thickness_mm":3}"#;
    let ro_req = format!(
        "POST /api/text-task/generate HTTP/1.1\r\nHost: localhost\r\nX-Moss-Bench: readonly\r\nContent-Length: {}\r\n\r\n{ro_body}",
        ro_body.len()
    );
    let ro_resp = parse_json_response(&service.handle_http(ro_req.as_bytes()));
    assert_eq!(ro_resp["success"], true, "{ro_resp}");

    // 3) 握手连通并开启空跑模式后：
    //    - 普通桌面手动请求（无 X-Moss-Bench 头）标上 dry_run:true 与“空跑模式”；
    //    - 带 X-Moss-Bench: dryrun 的请求同时标上 ai_laser_bench_dryrun、“AI 激光测试 · 空跑”与“空跑模式”。
    let port = fake_grbl_handshake(1);
    let (probe_st, probe_body) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": port,
            "network_timeout": 2
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(probe_st, 200, "{probe_body}");
    assert_eq!(probe_body["result"]["connected"], true, "{probe_body}");
    let (on_st, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": true}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(on_st, 200);

    let manual_body = r#"{"text":"MAN","material":"椴木","thickness_mm":3}"#;
    let manual_req = format!(
        "POST /api/text-task/generate HTTP/1.1\r\nHost: localhost\r\nX-Moss-Desktop-Session: {desktop_token}\r\nContent-Length: {}\r\n\r\n{manual_body}",
        manual_body.len()
    );
    let manual_resp = parse_json_response(&service.handle_http(manual_req.as_bytes()));
    assert_eq!(manual_resp["success"], true);

    let dry_body = r#"{"text":"DRY","material":"椴木","thickness_mm":3}"#;
    let dry_req = format!(
        "POST /api/text-task/generate HTTP/1.1\r\nHost: localhost\r\nX-Moss-Bench: dryrun\r\nContent-Length: {}\r\n\r\n{dry_body}",
        dry_body.len()
    );
    let dry_resp = parse_json_response(&service.handle_http(dry_req.as_bytes()));
    assert_eq!(dry_resp["success"], true);

    service.process_trace().unwrap().flush();
    let day = std::fs::read_dir(temp.path().join(laser_runtime::process_trace::TRACE_DIR))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_dir())
        .expect("trace day dir");
    let jsonl =
        std::fs::read_to_string(day.join(laser_runtime::process_trace::TIMELINE_JSONL)).unwrap();
    let txt =
        std::fs::read_to_string(day.join(laser_runtime::process_trace::TIMELINE_TXT)).unwrap();
    let records: Vec<serde_json::Value> = jsonl
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();

    assert!(
        records
            .iter()
            .any(|r| r["source"] == "ai_laser_bench_readonly"),
        "缺少 ai_laser_bench_readonly 来源字段: {jsonl}"
    );
    assert!(
        records
            .iter()
            .any(|r| r["source"] == "ai_laser_bench_dryrun" && r["dry_run"] == true),
        "缺少 ai_laser_bench_dryrun + dry_run 标记: {jsonl}"
    );
    assert!(
        records
            .iter()
            .any(|r| r["origin"] == "desktop" && r.get("source").is_none() && r["dry_run"] == true),
        "空跑期手动操作也必须标上 dry_run:true: {jsonl}"
    );
    assert!(txt.contains("AI 激光测试 · 只读核对"), "{txt}");
    assert!(txt.contains("AI 激光测试 · 空跑"), "{txt}");
    assert!(txt.contains("空跑模式"), "{txt}");
}

/// LC：空跑模式发送预检拒绝含 G28 / G30 / G93 的文件（G28.1 放行），传输层兜底替换为无运动注释并写带来源标签的过程告警。
#[test]
fn lc_dry_run_blocks_g28_g30_in_send_preflight_and_transport_fallback_logs_warning() {
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    let upload_dir = temp.path().join("uploads");
    std::fs::create_dir_all(&gen_dir).unwrap();
    std::fs::create_dir_all(&upload_dir).unwrap();
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));

    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_generated_root(gen_dir)
    .with_upload_root(upload_dir.clone())
    .with_transport_factory(recording_transport_factory(20_000, written.clone()));

    // 先握手连通激光机，再开启完整过程记录与空跑模式
    let port = fake_grbl_handshake(1);
    let (probe_st, probe_body) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": port,
            "network_timeout": 2
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(probe_st, 200, "{probe_body}");
    assert_eq!(probe_body["result"]["connected"], true, "{probe_body}");
    let (st, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "process_trace_enabled": true,
            "laser_dry_run_enabled": true,
            "dry_run_max_feed_mm_min": 1600
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200);

    // 1) 含 G28 / G30 / G93 的外部 G-code 在发送预检阶段直接被拒，零设备写入
    for (filename, content, expected_code) in [
        (
            "has-g28.gcode",
            "G21\nG90\nG28 X0 Y0\nG1 X5 Y0 F600 S200\nM5\n",
            "dry_run_rapid_home_blocked",
        ),
        (
            "has-g30.gcode",
            "G21\nG90\ng30\nG1 X5 Y0 F600 S200\nM5\n",
            "dry_run_rapid_home_blocked",
        ),
        (
            "has-g93.gcode",
            "G21\nG93\nG1 X5 Y0 F60 S200\nM5\n",
            "dry_run_speed_mode_blocked",
        ),
    ] {
        std::fs::write(upload_dir.join(filename), content).unwrap();
        let (prev_st, prev_body) = service.dispatch_json(
            "POST",
            "/api/workflow",
            &serde_json::json!({
                "action": "preview",
                "source_type": "gcode",
                "gcode_file": filename,
                "material": "椴木",
                "thickness_mm": 3
            }),
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(prev_st, 200, "{filename}: {prev_body}");
        let wf_id = prev_body["result"]["workflow_id"].as_str().unwrap();

        written.lock().unwrap().clear();
        let (send_st, send_body) = service.dispatch_json(
            "POST",
            "/api/workflow",
            &serde_json::json!({
                "action": "confirm_send",
                "workflow_id": wf_id,
                "confirmed": true,
                "connection_mode": "network",
                "host": "127.0.0.1",
                "telnet_port": 23
            }),
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(send_st, 400, "{filename} 必须被空跑预检拒绝: {send_body}");
        assert_eq!(
            send_body["detail"]["error_code"], expected_code,
            "{filename}: {send_body}"
        );
        assert!(
            written.lock().unwrap().is_empty(),
            "{filename} 被拒后绝不能向设备写入任何字节: {:?}",
            written.lock().unwrap()
        );
    }

    // 2) 仅含 G28.1（存储位置、不运动）的外部 G-code 在空跑模式下放行
    std::fs::write(
        upload_dir.join("store-g28-1.gcode"),
        "G21\nG90\nG28.1\nG1 X5 Y0 F600 S200\nM5\n",
    )
    .unwrap();
    let (prev_ok_st, prev_ok_body) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "gcode",
            "gcode_file": "store-g28-1.gcode",
            "material": "椴木",
            "thickness_mm": 3
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(prev_ok_st, 200, "{prev_ok_body}");
    let wf_ok_id = prev_ok_body["result"]["workflow_id"].as_str().unwrap();
    let (send_ok_st, send_ok_body) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_ok_id,
            "confirmed": true,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 23
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(send_ok_st, 200, "G28.1 应放行发送: {send_ok_body}");
    // 等后台发送线程结束，避免与其他断言竞争同一目标锁
    for _ in 0..80 {
        let (_, status_body) = service.dispatch_json(
            "POST",
            "/api/workflow",
            &serde_json::json!({"action": "status", "workflow_id": wf_ok_id}),
            laser_contracts::CallerContext::Desktop,
        );
        if matches!(
            status_body["result"]["status"].as_str(),
            Some("completed" | "failed" | "cancelled")
        ) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    // 3) 传输层兜底：即使绕过预检直接通过 open_device_transport 写入 G28 X0 Y0，
    //    也不会发运动指令，而是替换为 `; dry-run blocked G28` 并向 ProcessTrace 记告警（带来源标签）
    written.lock().unwrap().clear();
    {
        let _scope = crate::process_trace::enter_bench_trace_scope(Some(
            crate::process_trace::BenchTraceSource::Dryrun,
        ));
        let transport = service
            .open_device_transport(&laser_device::ConnectionSpec::Tcp {
                host: "127.0.0.1".into(),
                port: 23,
            })
            .unwrap();
        transport.write_line("G28 X0 Y0").unwrap();
    }
    assert_eq!(
        written.lock().unwrap().as_slice(),
        &["; dry-run blocked G28".to_string()]
    );

    service.process_trace().unwrap().flush();
    let day = std::fs::read_dir(temp.path().join(laser_runtime::process_trace::TRACE_DIR))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_dir())
        .expect("trace day dir");
    let jsonl =
        std::fs::read_to_string(day.join(laser_runtime::process_trace::TIMELINE_JSONL)).unwrap();
    let txt =
        std::fs::read_to_string(day.join(laser_runtime::process_trace::TIMELINE_TXT)).unwrap();
    let records: Vec<serde_json::Value> = jsonl
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        records.iter().any(|r| {
            r["kind"] == "dry_run_blocked"
                && r["level"] == "warn"
                && r["code"] == "G28"
                && r["source"] == "ai_laser_bench_dryrun"
                && r["dry_run"] == true
        }),
        "传输层兜底必须写带来源与空跑标签的告警事件: {jsonl}"
    );
    assert!(
        txt.contains("[AI 激光测试 · 空跑 · 空跑模式] 空跑传输层兜底拦截 G28"),
        "{txt}"
    );
}

/// r77（2026-11-28）：`/api/connection/check` 连上时返回整理好的 `capabilities` 与中文摘要；
/// 有效行程按“手填 → 固件 → 默认 100 mm”逐轴取值并标来源，固件未报字段一律写“未知”。
#[test]
fn connection_check_reports_structured_capabilities_and_unknown_for_missing_fields() {
    use std::io::{BufRead, BufReader, Write};

    let spawn_grbl =
        |dollar_dollar: &'static str, dollar_cd: &'static str, dollar_i: &'static str| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                if let Ok((stream, _)) = listener.accept() {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut writer = stream;
                    let mut line = String::new();
                    while reader.read_line(&mut line).is_ok() && !line.is_empty() {
                        match line.trim().trim_start_matches('?') {
                            "$$" => {
                                let _ = write!(writer, "{dollar_dollar}");
                            }
                            "$CD" => {
                                let _ = write!(writer, "{dollar_cd}");
                            }
                            "$I" => {
                                let _ = write!(writer, "{dollar_i}");
                            }
                            _ => {
                                let _ = write!(writer, "ok\r\n");
                            }
                        }
                        line.clear();
                    }
                }
            });
            port
        };

    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    );

    // 1. 完整 FluidNC 响应 + X 轴手填覆盖
    let full_port = spawn_grbl(
        "$20=1\r\n$22=1\r\n$30=1000\r\n$32=1\r\n$130=300.000\r\n$131=200.000\r\nok\r\n",
        "axes:\r\n  x:\r\n    max_travel_mm: 300\r\n    soft_limits: true\r\n    homing:\r\n      cycle: 1\r\n  y:\r\n    max_travel_mm: 200\r\n    soft_limits: true\r\nok\r\n",
        "[VER:4.1 FluidNC v4.1.1 (esp32-wifi) :g1234]\r\n[MSG:Machine: Yisu-3020]\r\nok\r\n",
    );
    let (st, body) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": full_port,
            "auto_fallback": false,
            "work_area_width_mm": 260
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["result"]["connected"], true, "{body}");
    let caps = &body["result"]["capabilities"];
    assert_eq!(caps["effective_travel_mm"]["x"], 260.0);
    assert_eq!(caps["effective_travel_mm"]["x_source"], "manual");
    assert_eq!(caps["effective_travel_mm"]["y"], 200.0);
    assert_eq!(caps["effective_travel_mm"]["y_source"], "firmware");
    assert_eq!(caps["homing_enabled"], true);
    assert_eq!(caps["soft_limits_enabled"], true);
    assert_eq!(caps["spindle_max_s"], 1000.0);
    assert_eq!(caps["laser_mode_enabled"], true);
    assert_eq!(caps["firmware_type"], "FluidNC v4.1.1");
    let cap_summary = caps["summary"].as_str().unwrap();
    assert!(cap_summary.contains("X 260 mm（手填）"), "{cap_summary}");
    assert!(cap_summary.contains("Y 200 mm（固件）"), "{cap_summary}");
    assert!(cap_summary.contains("回零已开启"), "{cap_summary}");
    assert!(cap_summary.contains("S 上限1000"), "{cap_summary}");

    // 2. 极简响应（缺 $130/$131/$20/$22/$30/$CD/$I）：行程默认 100 mm，其余全标“未知”
    let minimal_port = spawn_grbl("$32=1\r\nok\r\n", "error:3\r\n", "error:3\r\n");
    let (st2, body2) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": minimal_port,
            "auto_fallback": false
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st2, 200, "{body2}");
    let caps2 = &body2["result"]["capabilities"];
    assert_eq!(caps2["effective_travel_mm"]["x"], 100.0);
    assert_eq!(caps2["effective_travel_mm"]["x_source"], "default");
    assert_eq!(caps2["homing_label"], "未知");
    assert_eq!(caps2["soft_limits_label"], "未知");
    assert_eq!(caps2["spindle_max_s_label"], "未知");
    assert_eq!(caps2["firmware_type"], "未知");
    assert_eq!(caps2["laser_mode_label"], "已开启");
}

/// r77（2026-11-28）：`laser_workflow_tool(action=status)`（带或不带 workflow_id）基于工时估算与实时进度计算 `remaining_seconds`，
/// 缺少估算或总行数时返回 `null` 与“未知”，不编造。
#[test]
fn workflow_status_computes_remaining_seconds_and_reports_unknown_when_missing() {
    use std::sync::atomic::Ordering;

    // 1. 纯计算单元测试：流式、awaiting_completion、SD 脱机与缺失估算
    let streaming = serde_json::json!({
        "phase": "streaming",
        "mode": "stream",
        "lines_sent": 50,
        "total_lines": 200,
        "elapsed_ms": 25_000,
        "paused": false
    });
    assert_eq!(
        crate::jobs::compute_remaining_seconds(Some(120.0), &streaming),
        Some(90.0)
    );
    assert_eq!(
        crate::jobs::compute_remaining_seconds(None, &streaming),
        None,
        "缺少 time_estimate 时不得编造剩余秒数"
    );

    let awaiting = serde_json::json!({
        "phase": "awaiting_completion",
        "mode": "stream",
        "lines_sent": 200,
        "total_lines": 200,
        "elapsed_ms": 100_000
    });
    assert_eq!(
        crate::jobs::compute_remaining_seconds(Some(120.0), &awaiting),
        Some(20.0)
    );

    let sd_running = serde_json::json!({
        "phase": "streaming",
        "mode": "sd_offline",
        "lines_sent": 0,
        "total_lines": 0,
        "last_status_report": "<Run|MPos:0,0,0|SD:25.00,/sd/job.nc>"
    });
    assert_eq!(
        crate::jobs::compute_remaining_seconds(Some(200.0), &sd_running),
        Some(150.0)
    );

    // 2. 端到端 `/api/workflow {action:"status"}`（带 workflow_id 与不带 workflow_id）
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    {
        let guard = db.lock().unwrap();
        guard
            .voice_device_seen("dev-1", "client-1", "", "", "", 0.0)
            .unwrap();
        guard
            .set_voice_device_status("dev-1", laser_runtime::VOICE_DEVICE_ALLOWED, 0.0)
            .unwrap();
    }
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_db(db.clone());
    service
        .register_voice_session("dev-1", "client-1", "s-1")
        .unwrap();
    let wf_id = "wf-rem-test";
    laser_runtime::RuntimeStore::put(
        db.as_ref(),
        &laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: wf_id.into(),
            status: Some("sending".into()),
            payload: serde_json::json!({
                "workflow_id": wf_id,
                "status": "sending",
                "artifacts": {
                    "time_estimate": {
                        "estimated_seconds": 120.0,
                        "raw_estimated_seconds": 100.0
                    }
                },
                "updated_at": unix_seconds()
            }),
        },
    )
    .unwrap();
    let progress = std::sync::Arc::new(laser_device::JobProgress::default());
    progress.lines_sent.store(60, Ordering::Relaxed);
    progress.total_lines.store(120, Ordering::Relaxed);
    let fake_transport: std::sync::Arc<dyn laser_device::DeviceTransport> =
        std::sync::Arc::new(laser_device::FakeGrbl::new(vec!["ok".to_string()]));
    service.active_jobs.lock().unwrap().insert(
        wf_id.into(),
        std::sync::Arc::new(crate::jobs::ActiveJob {
            workflow_id: wf_id.into(),
            mode: "stream",
            target: "127.0.0.1:23".into(),
            cancel: laser_device::CancellationToken::default(),
            progress,
            transport: fake_transport,
            started_at: std::time::Instant::now(),
            spec: None,
        }),
    );

    let (st_by_id, body_by_id) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": wf_id}),
        laser_contracts::CallerContext::Voice {
            device_id: "dev-1".into(),
            session_id: "s-1".into(),
        },
    );
    assert_eq!(st_by_id, 200, "{body_by_id}");
    assert_eq!(body_by_id["result"]["remaining_seconds"], 60.0);
    assert_eq!(
        body_by_id["result"]["send_result"]["remaining_seconds"],
        60.0
    );
    assert_eq!(body_by_id["result"]["remaining_text"], "约 1 分钟");
    assert_eq!(
        body_by_id["result"]["send_result"]["progress_percent"],
        50.0
    );

    // 不带 workflow_id 的 status 同样叠加实时进度与中文剩余时间播报
    let (st_no_id, body_no_id) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({"action": "status"}),
        laser_contracts::CallerContext::Voice {
            device_id: "dev-1".into(),
            session_id: "s-1".into(),
        },
    );
    assert_eq!(st_no_id, 200, "{body_no_id}");
    let speech = body_no_id["result"]["speech"].as_str().unwrap();
    assert!(
        speech.contains("60/120") && speech.contains("约 1 分钟"),
        "{speech}"
    );
    assert_eq!(
        body_no_id["result"]["workflows"][0]["remaining_seconds"],
        60.0
    );

    // 缺少 time_estimate 的活动任务：remaining_seconds=null、remaining_text="未知"
    let wf_no_est = "wf-rem-unknown";
    laser_runtime::RuntimeStore::put(
        db.as_ref(),
        &laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: wf_no_est.into(),
            status: Some("sending".into()),
            payload: serde_json::json!({
                "workflow_id": wf_no_est,
                "status": "sending",
                "artifacts": {},
                "updated_at": unix_seconds()
            }),
        },
    )
    .unwrap();
    let progress2 = std::sync::Arc::new(laser_device::JobProgress::default());
    progress2.lines_sent.store(10, Ordering::Relaxed);
    progress2.total_lines.store(100, Ordering::Relaxed);
    service.active_jobs.lock().unwrap().insert(
        wf_no_est.into(),
        std::sync::Arc::new(crate::jobs::ActiveJob {
            workflow_id: wf_no_est.into(),
            mode: "stream",
            target: "127.0.0.1:24".into(),
            cancel: laser_device::CancellationToken::default(),
            progress: progress2,
            transport: std::sync::Arc::new(laser_device::FakeGrbl::new(vec!["ok".to_string()])),
            started_at: std::time::Instant::now(),
            spec: None,
        }),
    );
    let (st_unk, body_unk) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": wf_no_est}),
        laser_contracts::CallerContext::Voice {
            device_id: "dev-1".into(),
            session_id: "s-1".into(),
        },
    );
    assert_eq!(st_unk, 200, "{body_unk}");
    assert!(body_unk["result"]["remaining_seconds"].is_null());
    assert_eq!(body_unk["result"]["remaining_text"], "未知");
}

/// r78（2026-11-28）：后端机器档案（按 `target_key` 分桶，上限 16）与全局 `laser_framing_shape`：
/// 读写持久化、旧设置文件兼容、操作者设置门禁（只读客户端与非桌面调用方拒绝写）、
/// 未鉴权局域网脱敏（不泄露串口号 / 控制器 IP）与一次性迁移不覆盖后端已有值。
#[test]
fn r78_machine_profiles_crud_cap_legacy_compat_and_access_gate() {
    let temp = tempfile::tempdir().unwrap();

    // 1. 旧设置文件不含新字段（以及损坏格式）均按空处理，不报错不丢旧设置
    std::fs::write(
        temp.path().join("settings.json"),
        serde_json::json!({
            "web_port": 9666,
            "laser_machine_profiles": "corrupt-legacy-value"
        })
        .to_string(),
    )
    .unwrap();

    let auth = std::sync::Arc::new(AuthManager::new());
    let challenge = auth.issue_code(unix_seconds()).unwrap();
    let (lan_token, _) = auth
        .pair("10.0.0.12", &challenge.code, unix_seconds())
        .unwrap();

    let service = ApiService::new(
        laser_runtime::LaserSettings {
            default_connection_mode: "network".into(),
            engraving_mode: "raster".into(),
            web_host: "0.0.0.0".into(),
            web_port: 9666,
            material_params_file: None,
        },
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_auth(auth.clone());
    let session = service.enable_desktop_session().unwrap();

    let (st, info0) = desktop_request(&service, "GET", "/api/system/info", None, Some(&session));
    assert_eq!(st, 200, "{info0}");
    assert_eq!(
        info0["result"]["machine_profiles"],
        serde_json::json!({ "targets": {} })
    );
    assert_eq!(info0["result"]["laser_framing_shape"], "box");
    assert_eq!(info0["result"]["can_edit_operator_settings"], true);
    assert_eq!(info0["result"]["active_job_count"], 0);
    assert_eq!(info0["result"]["pending_approval_sig"], "");
    assert_eq!(info0["result"]["ai_preview_sig"], "");

    // 2. 门禁：无桌面会话回环、局域网只读、语音、MCP 桥均拒绝写入 machine_profile_patch / laser_framing_shape
    let patch_body = serde_json::json!({
        "machine_profile_patch": {
            "target_key": "network:10.0.0.20:23",
            "manual_travel": { "x_travel_mm": 320, "y_travel_mm": 220 },
            "manual_motion": { "acceleration_mm_s2": 600 },
            "scan_offset_mm": 0.15,
            "scan_offset_table": [[1000, 0.1], [2500, 0.25]]
        },
        "laser_framing_shape": "hull"
    });
    let (st_no_sess, denied_no_sess) =
        desktop_request(&service, "POST", "/api/settings", Some(&patch_body), None);
    assert_eq!(st_no_sess, 403, "{denied_no_sess}");

    for caller in [
        laser_contracts::CallerContext::Lan {
            pairing_id: "pair-1".into(),
        },
        laser_contracts::CallerContext::Voice {
            device_id: "dev-1".into(),
            session_id: "s-1".into(),
        },
        laser_contracts::CallerContext::McpBridge,
    ] {
        let (st_ro, denied_ro) =
            service.dispatch_json("POST", "/api/settings", &patch_body, caller);
        assert_eq!(st_ro, 403, "{denied_ro}");
    }

    // 3. 桌面主窗口带有效会话写入成功并持久化到 settings.json，重启后读回一致
    let (st_ok, saved) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&patch_body),
        Some(&session),
    );
    assert_eq!(st_ok, 200, "{saved}");
    assert_eq!(saved["result"]["laser_framing_shape"], "hull");
    let target_prof = &saved["result"]["machine_profiles"]["targets"]["network:10.0.0.20:23"];
    assert_eq!(target_prof["manual_travel"]["x_travel_mm"], 320.0);
    assert_eq!(target_prof["manual_travel"]["y_travel_mm"], 220.0);
    assert_eq!(target_prof["manual_motion"]["x_accel_mm_s2"], 600.0);
    assert_eq!(target_prof["manual_motion"]["y_accel_mm_s2"], 600.0);
    assert_eq!(target_prof["scan_offset_mm"], 0.15);
    assert_eq!(
        target_prof["scan_offset_table"],
        serde_json::json!([[1000.0, 0.1], [2500.0, 0.25]])
    );

    // 4. 未鉴权局域网 GET /api/system/info 隐藏含设备地址的 machine_profiles；已配对局域网可读但不可写
    let anon_info = parse_json_response(&service.handle_http_from(
        b"GET /api/system/info HTTP/1.1\r\nHost: 192.168.1.10:9666\r\n\r\n",
        false,
        "10.0.0.12",
        None,
    ));
    assert_eq!(anon_info["success"], true);
    assert_eq!(
        anon_info["result"]["machine_profiles"],
        serde_json::json!({ "targets": {} }),
        "未鉴权局域网不得暴露含设备 IP/串口号的档案键"
    );
    assert!(anon_info["result"]["active_job_count"].is_null());
    assert!(anon_info["result"]["pending_approval_sig"].is_null());
    assert!(anon_info["result"]["ai_preview_sig"].is_null());
    assert!(!anon_info.to_string().contains("10.0.0.20"));

    let authed_req = format!(
        "GET /api/system/info HTTP/1.1\r\nHost: 192.168.1.10:9666\r\nAuthorization: Bearer {lan_token}\r\n\r\n"
    );
    let lan_info = parse_json_response(&service.handle_http_from(
        authed_req.as_bytes(),
        false,
        "10.0.0.12",
        None,
    ));
    assert_eq!(lan_info["result"]["can_edit_operator_settings"], false);
    assert_eq!(lan_info["result"]["active_job_count"], 0);
    assert!(lan_info["result"]["pending_approval_sig"].is_null());
    assert!(lan_info["result"]["ai_preview_sig"].is_null());
    assert_eq!(lan_info["result"]["laser_framing_shape"], "hull");
    assert_eq!(
        lan_info["result"]["machine_profiles"]["targets"]["network:10.0.0.20:23"]["manual_travel"]
            ["x_travel_mm"],
        320.0
    );

    // 5. 一次性迁移（r78 / r81）：后端已有该目标档案时整目标跳过不回填子字段，只迁入后端从未有过的新目标
    let migrate_body = serde_json::json!({
        "laser_framing_shape_migrate": "box",
        "machine_profiles_migrate": {
            "targets": {
                "network:10.0.0.20:23": {
                    "manual_travel": { "x_travel_mm": 999, "z_travel_mm": 45 },
                    "scan_offset_mm": 0.99
                },
                "serial:/dev/ttyUSB0:115200": {
                    "manual_travel": { "x_travel_mm": 180, "y_travel_mm": 160 }
                }
            }
        }
    });
    let (st_mig, migrated) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&migrate_body),
        Some(&session),
    );
    assert_eq!(st_mig, 200, "{migrated}");
    assert_eq!(
        migrated["result"]["laser_framing_shape"], "hull",
        "后端已设置的 framing_shape 不得被迁移覆盖"
    );
    let existing = &migrated["result"]["machine_profiles"]["targets"]["network:10.0.0.20:23"];
    assert_eq!(existing["manual_travel"]["x_travel_mm"], 320.0);
    assert!(
        existing["manual_travel"].get("z_travel_mm").is_none(),
        "后端已有目标档案时迁移不得回填缺失子字段（防已清空字段复活）: {existing}"
    );
    assert_eq!(existing["scan_offset_mm"], 0.15);
    assert_eq!(
        migrated["result"]["machine_profiles"]["targets"]["serial:/dev/ttyUSB0:115200"]["manual_travel"]
            ["x_travel_mm"],
        180.0
    );

    // 6. 最多保留 16 个目标（写入第 17 个淘汰最旧项），并验证重启后重新从 settings.json 读回一致
    for idx in 1..=17 {
        let key = format!("network:10.0.1.{idx}:23");
        let (st_i, body_i) = desktop_request(
            &service,
            "POST",
            "/api/settings",
            Some(&serde_json::json!({
                "machine_profile_patch": {
                    "target_key": key,
                    "manual_travel": { "x_travel_mm": 100 + idx, "y_travel_mm": 100 + idx }
                }
            })),
            Some(&session),
        );
        assert_eq!(st_i, 200, "{body_i}");
    }
    let reloaded = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf());
    let profiles = reloaded.machine_profiles_json();
    let map = profiles["targets"].as_object().unwrap();
    assert_eq!(map.len(), 16, "机器档案最多保留 16 个连接目标");
    assert!(
        !map.contains_key("network:10.0.0.20:23") && !map.contains_key("network:10.0.1.1:23"),
        "最旧目标应被淘汰: {:?}",
        map.keys().collect::<Vec<_>>()
    );
    assert!(map.contains_key("network:10.0.1.17:23"));
    assert_eq!(reloaded.framing_shape().as_str(), "hull");

    // 7. 清除单个目标后立即从档案移除
    let (st_clr, cleared) = reloaded.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": "network:10.0.1.17:23",
                "clear": true
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_clr, 200, "{cleared}");
    assert!(
        cleared["result"]["machine_profiles"]["targets"]
            .get("network:10.0.1.17:23")
            .is_none()
    );
}

/// r78（2026-11-28）：取值优先级（请求显式值 > 后端手填档案 > 固件 > 默认），
/// 语音 / MCP 无前端参与也能拿到手填行程、手填加速度、双向扫描偏移表与全局走边框形状，
/// 且发送前仍按当场读到的固件行程拦截超行程刀路（r65 / r68 不变）。
#[test]
fn r78_backend_profile_priority_voice_mcp_framing_and_firmware_send_gate() {
    use std::io::{BufRead, BufReader, Write};

    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    image::GrayImage::from_fn(200, 100, |x, _| image::Luma([(x * 255 / 199) as u8]))
        .save(gen_dir.join("wide_r78.png"))
        .unwrap();

    // 模拟真实 TCP GRBL 控制器（响应 $$ / $CD / $I），固件报行程 100×100、加速度 800 mm/s²
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let probe_port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(4) {
            let Ok(stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok() && !line.is_empty() {
                match line.trim().trim_start_matches('?') {
                    "$$" => {
                        let _ = write!(
                            writer,
                            "$20=1\r\n$22=1\r\n$30=1000\r\n$32=1\r\n$120=800.000\r\n$121=800.000\r\n$130=100.000\r\n$131=100.000\r\nok\r\n"
                        );
                    }
                    "$CD" | "$I" => {
                        let _ = write!(writer, "error:3\r\n");
                    }
                    _ => {
                        let _ = write!(writer, "ok\r\n");
                    }
                }
                line.clear();
            }
        }
    });

    let written_lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    {
        let guard = db.lock().unwrap();
        guard
            .voice_device_seen("dev-r78", "cli-r78", "", "", "", 0.0)
            .unwrap();
        guard
            .set_voice_device_status("dev-r78", laser_runtime::VOICE_DEVICE_ALLOWED, 0.0)
            .unwrap();
    }

    let firmware_100_factory: TransportFactory = std::sync::Arc::new(move |_spec| {
        // 发送前探查仍读到固件 100×100（绝不被手填 260×200 覆盖）
        let mut replies = vec![
            "$20=1".to_string(),
            "$30=1000".to_string(),
            "$32=1".to_string(),
            "$120=800.000".to_string(),
            "$121=800.000".to_string(),
            "$130=100.000".to_string(),
            "$131=100.000".to_string(),
            "ok".to_string(),
        ];
        replies.extend(std::iter::repeat_n("ok".to_string(), 20_000));
        let fake = laser_device::FakeGrbl::new(replies);
        Ok(Box::new(fake))
    });

    let target_key = format!("network:127.0.0.1:{probe_port}");
    let voice_ctx = laser_contracts::CallerContext::Voice {
        device_id: "dev-r78".into(),
        session_id: "sess-r78".into(),
    };
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_runtime_db(db)
    .with_generated_root(gen_dir.clone())
    .with_preview_roots(vec![gen_dir.clone()])
    .with_transport_factory(firmware_100_factory);
    service
        .register_voice_session("dev-r78", "cli-r78", "sess-r78")
        .unwrap();

    // 1. 先由桌面端握手探测，建立已验证连接与固件行程（100×100）+ 固件加速度（800）
    let (st_chk0, chk0) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": probe_port,
            "auto_fallback": false
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_chk0, 200, "{chk0}");
    assert_eq!(chk0["result"]["connected"], true, "{chk0}");
    assert_eq!(
        chk0["result"]["capabilities"]["effective_travel_mm"]["x_source"],
        "firmware"
    );

    // 2. 桌面主窗口在后端保存该机器的手填行程（260×200）、手填加速度（200 mm/s²）与双向扫描偏移表
    let (st_set, set_body) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": target_key,
                "manual_travel": { "x_travel_mm": 260, "y_travel_mm": 200 },
                "manual_motion": { "acceleration_mm_s2": 200 },
                "scan_offset_mm": 0.15,
                "scan_offset_table": [[1000, 0.12], [3000, 0.36]]
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_set, 200, "{set_body}");

    // 3. 语音不传 work_area_* 调用 /api/connection/check：自动按“手填 → 固件 → 默认”拿到 260×200（手填）
    let (st_chk1, chk1) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": probe_port,
            "auto_fallback": false
        }),
        voice_ctx.clone(),
    );
    assert_eq!(st_chk1, 200, "{chk1}");
    assert_eq!(
        chk1["result"]["capabilities"]["effective_travel_mm"]["x"],
        260.0
    );
    assert_eq!(
        chk1["result"]["capabilities"]["effective_travel_mm"]["x_source"],
        "manual"
    );
    assert!(
        chk1["result"]["capabilities"]["summary"]
            .as_str()
            .unwrap()
            .contains("有效行程 260×200 mm（手填）"),
        "{chk1}"
    );
    // 请求显式传 work_area_width_mm=180 时仍以请求为准
    let (st_chk_exp, chk_exp) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": probe_port,
            "auto_fallback": false,
            "work_area_width_mm": 180
        }),
        voice_ctx.clone(),
    );
    assert_eq!(st_chk_exp, 200, "{chk_exp}");
    assert_eq!(
        chk_exp["result"]["capabilities"]["effective_travel_mm"]["x"],
        180.0
    );

    // 4. 语音 / MCP（laser_workflow_tool preview 转发到 /api/text-task/generate）不传 work_area_*、
    //    machine_motion、fill_options 生成填充文字预览：
    //    自动套用后端手填行程（允许超过固件 100mm）、手填加速度（200 mm/s²）与双向扫描偏移表
    let (st_pv, pv) = service.dispatch_json(
        "POST",
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "MOSS LASER TEST",
            "font_size_mm": 18,
            "text_fill": "fill",
            "material": "椴木",
            "thickness_mm": 3
        }),
        voice_ctx.clone(),
    );
    assert_eq!(st_pv, 200, "{pv}");
    let art = &pv["result"]["artifacts"];
    assert_eq!(
        art["time_estimate"]["acceleration_origin"], "manual",
        "{art}"
    );
    assert_eq!(art["time_estimate"]["acceleration_mm_s2"]["x"], 200.0);
    assert_eq!(
        art["fill_options"]["scan_offset_origin"], "machine_profile",
        "{art}"
    );
    assert_eq!(
        art["fill_options"]["scan_offset_table"],
        serde_json::json!([[1000.0, 0.12], [3000.0, 0.36]])
    );
    let est_manual = art["time_estimate"]["estimated_seconds"].as_f64().unwrap();

    // 请求显式传 machine_motion 与 fill_options 时以请求为准
    let (st_exp, exp) = service.dispatch_json(
        "POST",
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "MOSS LASER TEST",
            "font_size_mm": 18,
            "text_fill": "fill",
            "material": "椴木",
            "thickness_mm": 3,
            "machine_motion": { "x_accel_mm_s2": 4000, "y_accel_mm_s2": 4000 },
            "fill_options": { "bidirectional": true, "scan_offset_mm": 0.04 }
        }),
        voice_ctx.clone(),
    );
    assert_eq!(st_exp, 200, "{exp}");
    let art_exp = &exp["result"]["artifacts"];
    assert_eq!(
        art_exp["time_estimate"]["acceleration_origin"], "request",
        "{art_exp}"
    );
    assert_eq!(art_exp["time_estimate"]["acceleration_mm_s2"]["x"], 4000.0);
    assert_eq!(art_exp["fill_options"]["scan_offset_origin"], "request");
    assert_eq!(art_exp["fill_options"]["scan_offset_mm"], 0.04);
    assert!(
        est_manual
            > art_exp["time_estimate"]["estimated_seconds"]
                .as_f64()
                .unwrap(),
        "更低的手填加速度应算出更长的工时"
    );

    // 5. 语音图片预览不传 work_area_* / fill_options：用后端手填行程（260×200，可刻 150 mm 宽）和扫描偏移表
    let (st_img, img) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": "wide_r78.png",
            "width_mm": 150,
            "material": "椴木",
            "thickness_mm": 3
        }),
        voice_ctx.clone(),
    );
    assert_eq!(st_img, 200, "{img}");
    let img_art = &img["result"]["artifacts"];
    assert_eq!(img_art["width_mm"].as_f64().unwrap().round(), 150.0);
    assert_eq!(
        img_art["scan_options"]["scan_offset_origin"], "machine_profile",
        "{img_art}"
    );
    assert_eq!(
        img_art["scan_options"]["scan_offset_table"],
        serde_json::json!([[1000.0, 0.12], [3000.0, 0.36]])
    );
    assert_eq!(img_art["time_estimate"]["acceleration_origin"], "manual");

    // 6. 安全不变量（r65 / r68 / r78）：即使后端手填行程允许生成 150 mm 宽预览，
    //    发送前仍按当场读到的固件行程（100×100）拦截！
    let wide_wf_id = img["result"]["workflow_id"].as_str().unwrap();
    let (st_send, send_blocked) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wide_wf_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": probe_port
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_send, 400, "{send_blocked}");
    assert_eq!(
        send_blocked["detail"]["error_code"], "job_exceeds_travel",
        "手填行程绝不能绕过发送前固件复核: {send_blocked}"
    );

    // 7. 清掉手填运动参数后回落到固件加速度 800（acceleration_origin="firmware"）
    let (st_clr_m, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": target_key,
                "manual_motion": null
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_clr_m, 200);
    let (st_fw, pv_fw) = service.dispatch_json(
        "POST",
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "HI",
            "font_size_mm": 12,
            "text_fill": "fill",
            "material": "椴木",
            "thickness_mm": 3
        }),
        voice_ctx.clone(),
    );
    assert_eq!(st_fw, 200, "{pv_fw}");
    assert_eq!(
        pv_fw["result"]["artifacts"]["time_estimate"]["acceleration_origin"],
        "firmware"
    );
    assert_eq!(
        pv_fw["result"]["artifacts"]["time_estimate"]["acceleration_mm_s2"]["x"],
        800.0
    );

    // 8. 全局走边框形状（laser_framing_shape）：语音 workflow(action=frame) 跟随全局设置，
    //    hull 时只取预览冻结的 frame_hull_mm（忽略请求自带 outline，仍强制 power=0）
    let small_wf_id = pv_fw["result"]["workflow_id"].as_str().unwrap();
    let frame_service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_runtime_db(service.runtime_db.clone().unwrap())
    .with_generated_root(gen_dir.clone())
    .with_preview_roots(vec![gen_dir])
    .with_transport_factory(recording_transport_factory(20_000, written_lines.clone()));
    frame_service
        .register_voice_session("dev-r78", "cli-r78", "sess-r78")
        .unwrap();

    // 默认 box：走外接矩形
    let (st_box, res_box) = frame_service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "frame",
            "workflow_id": small_wf_id,
            "confirmed": true,
            "outline": [[99, 99], [99, 98], [98, 98]],
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
        voice_ctx.clone(),
    );
    assert_eq!(st_box, 200, "{res_box}");
    assert_eq!(res_box["result"]["framing_shape"], "box");
    let box_lines = std::mem::take(&mut *written_lines.lock().unwrap());
    assert!(
        !box_lines.iter().any(|l| l.contains("99.000")),
        "请求自带 outline 必须被忽略: {box_lines:?}"
    );

    // 切换全局 laser_framing_shape = "hull"：语音走边框改沿服务器冻结的 frame_hull_mm 走，仍忽略请求 outline 且不出光
    let (st_sh, _) = frame_service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({ "laser_framing_shape": "hull" }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_sh, 200);
    let (st_hull, res_hull) = frame_service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "frame",
            "workflow_id": small_wf_id,
            "confirmed": true,
            "outline": [[99, 99], [99, 98], [98, 98]],
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
        voice_ctx,
    );
    assert_eq!(st_hull, 200, "{res_hull}");
    assert_eq!(res_hull["result"]["framing_shape"], "hull");
    let hull_lines = std::mem::take(&mut *written_lines.lock().unwrap());
    assert!(
        !hull_lines.iter().any(|l| l.contains("99.000")),
        "hull 模式下仍不得信任请求自带 outline: {hull_lines:?}"
    );
    assert!(
        !hull_lines
            .iter()
            .any(|l| l.contains("M3") || l.contains("M4")),
        "语音走边框永不出光: {hull_lines:?}"
    );
    assert_ne!(
        box_lines, hull_lines,
        "box 与 hull 的实际走边框轨迹应当不同"
    );
}

/// r81（#2）：请求未点名端口/主机时，不论 connection_mode 都优先用已握手目标；
/// 既无已握手目标又未点名时返回 None，绝不枚举系统首个串口猜测机器档案。
#[test]
fn r81_resolve_target_key_never_guesses_serial_port() {
    let service = ApiService::new(
        laser_runtime::LaserSettings {
            default_connection_mode: "serial".into(),
            engraving_mode: "raster".into(),
            web_host: "127.0.0.1".into(),
            web_port: 9666,
            material_params_file: None,
        },
        laser_contracts::builtin_material_library(),
    )
    .with_serial_port_lister(std::sync::Arc::new(|| vec!["/dev/ttyUSB0".into()]));

    // 分别给串口与网络目标保存不同的手填行程
    let (st1, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": "serial:/dev/ttyUSB0:115200",
                "manual_travel": { "x_travel_mm": 400, "y_travel_mm": 400 }
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st1, 200);
    let (st2, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": "network:10.0.0.20:23",
                "manual_travel": { "x_travel_mm": 260, "y_travel_mm": 180 }
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st2, 200);

    // 1. 没有已握手目标且未点名具体目标：无论传 serial / network 还是空对象都必须返回 None
    for payload in [
        serde_json::json!({}),
        serde_json::json!({ "connection_mode": "serial" }),
        serde_json::json!({ "connection_mode": "serial", "port": "" }),
        serde_json::json!({ "connection_mode": "network" }),
    ] {
        let obj = payload.as_object().unwrap();
        assert_eq!(
            service.resolve_target_key_for_request(obj),
            None,
            "无已握手目标且未点名时不得猜测系统串口: {payload}"
        );
        assert_eq!(service.remembered_work_area(obj), (None, None));
    }

    // 2. 已有握手目标 network:10.0.0.20:23：未给 connection_mode 或同为 network 时回退到已握手目标；
    //    显式切到不同模式（connection_mode=serial 且未点名 port）则视为未知机器，绝不跨通道借用 Wi-Fi 机档案
    service.remember_verified_connection(&laser_device::ConnectionSpec::Tcp {
        host: "10.0.0.20".into(),
        port: 23,
    });
    for payload in [
        serde_json::json!({}),
        serde_json::json!({ "connection_mode": "network" }),
    ] {
        let obj = payload.as_object().unwrap();
        assert_eq!(
            service.resolve_target_key_for_request(obj).as_deref(),
            Some("network:10.0.0.20:23"),
            "未点名目标且未跨通道时应优先用已握手目标: {payload}"
        );
        assert_eq!(
            service.remembered_work_area(obj),
            (Some(260.0), Some(180.0))
        );
    }
    let cross_channel = serde_json::json!({ "connection_mode": "serial" });
    let cross_obj = cross_channel.as_object().unwrap();
    assert_eq!(
        service.resolve_target_key_for_request(cross_obj),
        None,
        "显式 serial 且未填串口时不得跨通道借用已握手 Wi-Fi 机"
    );
    assert_eq!(service.remembered_work_area(cross_obj), (None, None));

    // 3. 显式点名具体目标（即使未传 connection_mode）按点名目标取值，不猜测系统串口
    let net_only = serde_json::json!({ "network_host": "10.0.0.20", "network_telnet_port": 23 });
    assert_eq!(
        service
            .resolve_target_key_for_request(net_only.as_object().unwrap())
            .as_deref(),
        Some("network:10.0.0.20:23")
    );
    let serial_explicit =
        serde_json::json!({ "connection_mode": "serial", "port": "/dev/ttyUSB0" });
    assert_eq!(
        service
            .resolve_target_key_for_request(serial_explicit.as_object().unwrap())
            .as_deref(),
        Some("serial:/dev/ttyUSB0:115200")
    );
}

/// r81（#3）：连接检查在 Active / Busy / Uncertain 时保持原连通标记，不误清为 false；
/// 明确连不上或工作台切换到另一连接目标时清掉旧标记。
#[test]
fn r81_connection_check_preserves_connected_on_active_busy_uncertain_and_clears_on_switch() {
    use std::io::{BufRead, BufReader, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port1 = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok() && !line.is_empty() {
                match line.trim().trim_start_matches('?') {
                    "$$" => {
                        let _ = write!(writer, "$30=1000\r\n$32=1\r\nok\r\n");
                        let _ = writer.flush();
                    }
                    "$CD" => {
                        let _ = write!(writer, "error:3\r\n");
                        let _ = writer.flush();
                    }
                    "$I" => {
                        let _ = write!(writer, "[VER:1.1h:]\r\nok\r\n");
                        let _ = writer.flush();
                    }
                    _ => {
                        let _ = write!(writer, "ok\r\n");
                        let _ = writer.flush();
                    }
                }
                line.clear();
            }
        }
    });

    let closed_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port2 = closed_listener.local_addr().unwrap().port();
    drop(closed_listener);

    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    );
    let spec1 = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: port1,
    };
    let spec2 = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: port2,
    };
    let target1 = spec1.describe();
    let target2 = spec2.describe();
    let probe_t1 = serde_json::json!({
        "connection_mode": "network",
        "network_host": "127.0.0.1",
        "network_telnet_port": port1,
        "auto_fallback": false,
        "network_timeout": 1
    });
    let probe_t2 = serde_json::json!({
        "connection_mode": "network",
        "network_host": "127.0.0.1",
        "network_telnet_port": port2,
        "auto_fallback": false,
        "network_timeout": 1
    });

    // 1. 初始未连接时遇到 Active，保持 false（不误标为已通过完整握手）
    let fake_transport: std::sync::Arc<dyn laser_device::DeviceTransport> =
        std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
    let active_job = std::sync::Arc::new(crate::jobs::ActiveJob {
        workflow_id: "wf-active-1".into(),
        mode: "network",
        target: target1.clone(),
        cancel: laser_device::CancellationToken::default(),
        progress: std::sync::Arc::new(laser_device::JobProgress::default()),
        transport: fake_transport.clone(),
        started_at: std::time::Instant::now(),
        spec: Some(laser_device::ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: port1,
        }),
    });
    service
        .active_jobs
        .lock()
        .unwrap()
        .insert("wf-active-1".into(), active_job.clone());
    let (st0, body0) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &probe_t1,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st0, 200, "{body0}");
    assert_eq!(body0["result"]["connected"], true);
    assert!(
        !service.is_laser_connected(),
        "初始未连接遇到 Active 应保持原值 false"
    );
    service.active_jobs.lock().unwrap().remove("wf-active-1");

    // 2. 完整握手成功后置为 true
    let (st1, body1) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &probe_t1,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st1, 200, "{body1}");
    assert_eq!(body1["result"]["connected"], true);
    assert!(service.is_laser_connected());

    // 3. 加工中（Active）检查同一目标：保持 true 不清零
    service
        .active_jobs
        .lock()
        .unwrap()
        .insert("wf-active-1".into(), active_job);
    let (st_act, body_act) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &probe_t1,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_act, 200, "{body_act}");
    assert!(service.is_laser_connected(), "Active 时不得清掉已连接标记");
    service.active_jobs.lock().unwrap().remove("wf-active-1");

    // 4. Busy（另一次短 I/O 占用）检查同一目标：保持 true 不清零
    {
        let _guard = crate::jobs::register_short_io_target(
            &service.short_io_targets,
            &target1,
            fake_transport.clone(),
        );
        let (st_busy, body_busy) = service.dispatch_json(
            "POST",
            "/api/connection/check",
            &probe_t1,
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(st_busy, 200, "{body_busy}");
        assert!(service.is_laser_connected(), "Busy 时不得清掉已连接标记");
    }

    // 5. Uncertain（待确认停机任务）检查同一目标：保持 true 不清零
    let uncertain_job = std::sync::Arc::new(crate::jobs::UncertainJob {
        workflow_id: "wf-uncertain-1".into(),
        mode: "network",
        target: target1.clone(),
        spec: Some(laser_device::ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: port1,
        }),
        cancel: laser_device::CancellationToken::default(),
        transport: std::sync::Mutex::new(Some(fake_transport.clone())),
        banner_wait_active: std::sync::atomic::AtomicBool::new(false),
        last_banner_outcome: std::sync::Mutex::new(None),
        uses_air_assist: false,
        connection_lost: std::sync::atomic::AtomicBool::new(false),
        result_unknown: false,
        fallback_estop_failed: false,
    });
    service
        .uncertain_jobs
        .lock()
        .unwrap()
        .insert("wf-uncertain-1".into(), uncertain_job);
    let (st_unc, body_unc) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &probe_t1,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_unc, 200, "{body_unc}");
    assert!(
        service.is_laser_connected(),
        "Uncertain 时不得清掉已连接标记"
    );
    service
        .uncertain_jobs
        .lock()
        .unwrap()
        .remove("wf-uncertain-1");

    // 6. 工作台切换到另一连接目标（即便新目标处于 Busy），旧目标的已连接标记必须立即清掉
    {
        let _guard2 = crate::jobs::register_short_io_target(
            &service.short_io_targets,
            &target2,
            fake_transport,
        );
        let (st_sw, body_sw) = service.dispatch_json(
            "POST",
            "/api/connection/check",
            &probe_t2,
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(st_sw, 200, "{body_sw}");
        assert!(
            !service.is_laser_connected(),
            "切换到不同连接目标时必须清掉旧目标已连接标记"
        );
    }

    // 7. 明确连不上（OpenFailed）置为 false
    service.set_laser_connected_target(format!("network:127.0.0.1:{port2}"));
    assert!(service.is_laser_connected());
    let (st_fail, body_fail) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &probe_t2,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_fail, 200, "{body_fail}");
    assert_eq!(body_fail["result"]["connected"], false);
    assert!(!service.is_laser_connected(), "明确连不上时必须写 false");
}

/// r81（#5 / #6）：空跑已生效时允许未连接状态下调整限速；任意校验失败或写盘失败不留部分落盘/内存污染。
#[test]
fn r81_dry_run_update_when_active_and_settings_atomicity() {
    let temp = tempfile::tempdir().unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf());

    // 1. 先连上并开启空跑
    service.set_laser_connected_target("network:10.0.0.5:23".into());
    let (st_on, on_body) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "laser_dry_run_enabled": true,
            "dry_run_max_feed_mm_min": 1800
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_on, 200, "{on_body}");
    assert_eq!(on_body["result"]["laser_dry_run_enabled"], true);
    assert_eq!(on_body["result"]["dry_run_max_feed_mm_min"], 1800);

    // 2. 中途断连但空跑仍在生效：带 laser_dry_run_enabled=true + 新限速不得被 409 拒绝
    service.set_laser_connected(false);
    let (st_adj, adj_body) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "laser_dry_run_enabled": true,
            "dry_run_max_feed_mm_min": 1200
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        st_adj, 200,
        "空跑已生效时调整限速不应被 409 拒绝: {adj_body}"
    );
    assert_eq!(adj_body["result"]["laser_dry_run_enabled"], true);
    assert_eq!(adj_body["result"]["dry_run_max_feed_mm_min"], 1200);

    // 3. 关闭空跑后（从关到开），未连接仍被 409 拒绝，且同请求里的机器档案与走边框形状不得落盘
    let (st_off, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({ "laser_dry_run_enabled": false }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_off, 200);

    let (st_409, body_409) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "laser_dry_run_enabled": true,
            "machine_profile_patch": {
                "target_key": "network:10.0.0.5:23",
                "manual_travel": { "x_travel_mm": 350 }
            },
            "laser_framing_shape": "hull"
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_409, 409, "{body_409}");
    assert_eq!(
        service.machine_profiles_json(),
        serde_json::json!({ "targets": {} }),
        "409 失败时机器档案不得被写入内存"
    );
    assert_eq!(service.framing_shape().as_str(), "box");

    // 4. 组合请求里 jev_api_key 因无 runtime_db 返回 503 时，同样不得落盘机器档案/走边框或打开空跑
    service.set_laser_connected_target("network:10.0.0.5:23".into());
    let (st_503, body_503) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "laser_dry_run_enabled": true,
            "dry_run_max_feed_mm_min": 1400,
            "jev_api_key": "sk-test-placeholder",
            "machine_profile_patch": {
                "target_key": "network:10.0.0.5:23",
                "manual_travel": { "x_travel_mm": 360 }
            },
            "laser_framing_shape": "hull"
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_503, 503, "{body_503}");
    assert!(!service.is_dry_run_active(), "503 失败时不得开启空跑");
    assert_eq!(
        service.machine_profiles_json(),
        serde_json::json!({ "targets": {} })
    );
    assert_eq!(service.framing_shape().as_str(), "box");

    // 5. 写盘失败（runtime_path 指向普通文件而非目录）返回 500 时，空跑状态必须回滚且不改内存档案
    let not_a_dir = temp.path().join("blocked_runtime_file");
    std::fs::write(&not_a_dir, "not a directory").unwrap();
    let bad_disk = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(not_a_dir);
    bad_disk.set_laser_connected_target("network:10.0.0.5:23".into());
    let (st_500, body_500) = bad_disk.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "laser_dry_run_enabled": true,
            "dry_run_max_feed_mm_min": 1500,
            "machine_profile_patch": {
                "target_key": "network:10.0.0.5:23",
                "manual_travel": { "x_travel_mm": 370 }
            },
            "laser_framing_shape": "hull"
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_500, 500, "{body_500}");
    assert!(
        !bad_disk.is_dry_run_active(),
        "写盘 500 失败必须回滚空跑开关"
    );
    assert_eq!(bad_disk.dry_run_snapshot().max_feed_mm_min, 2000);
    assert_eq!(
        bad_disk.machine_profiles_json(),
        serde_json::json!({ "targets": {} })
    );
    assert_eq!(bad_disk.framing_shape().as_str(), "box");
}

/// r81（#7）：断点续刻进入 awaiting_completion 时按剩余占比折算预计时长，不再用整份工时高估剩余时间。
#[test]
fn r81_resumed_job_remaining_seconds_scales_awaiting_completion() {
    use std::sync::atomic::Ordering;

    // 1. streaming 阶段：total_lines 为整份行数、lines_sent 含 start_from_line
    let resumed_streaming = serde_json::json!({
        "phase": "streaming",
        "mode": "network",
        "start_from_line": 800,
        "lines_sent": 900,
        "total_lines": 1000,
        "elapsed_ms": 10_000
    });
    assert_eq!(
        crate::jobs::compute_remaining_seconds(Some(100.0), &resumed_streaming),
        Some(10.0)
    );

    // 2. awaiting_completion 阶段：本轮续刻仅占 20%（20s），已耗时 15s -> 预计剩 5s（原 bug 会误算成 85s）
    let resumed_awaiting = serde_json::json!({
        "phase": "awaiting_completion",
        "mode": "network",
        "start_from_line": 800,
        "lines_sent": 1000,
        "total_lines": 1000,
        "elapsed_ms": 15_000
    });
    assert_eq!(
        crate::jobs::compute_remaining_seconds(Some(100.0), &resumed_awaiting),
        Some(5.0)
    );

    // 3. 超过续刻占比预计时长时归零（不出现负数）
    let resumed_over = serde_json::json!({
        "phase": "awaiting_completion",
        "mode": "network",
        "start_from_line": 800,
        "lines_sent": 1000,
        "total_lines": 1000,
        "elapsed_ms": 25_000
    });
    assert_eq!(
        crate::jobs::compute_remaining_seconds(Some(100.0), &resumed_over),
        Some(0.0)
    );

    // 4. ActiveJob::live_send_result 在 start_from_line > 0 时透出 start_from_line 与 resumed=true
    let progress = std::sync::Arc::new(laser_device::JobProgress::default());
    progress.total_lines.store(1000, Ordering::Relaxed);
    progress.lines_sent.store(1000, Ordering::Relaxed);
    progress.start_from_line.store(800, Ordering::Relaxed);
    progress.awaiting_completion.store(true, Ordering::Release);
    let job = crate::jobs::ActiveJob {
        workflow_id: "wf-resume-rem".into(),
        mode: "network",
        target: "tcp://127.0.0.1:23".into(),
        cancel: laser_device::CancellationToken::default(),
        progress,
        transport: std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new())),
        started_at: std::time::Instant::now(),
        spec: None,
    };
    let live = job.live_send_result();
    assert_eq!(live["start_from_line"], 800);
    assert_eq!(live["resumed"], true);
    let mut payload = serde_json::json!({
        "status": "sending",
        "artifacts": { "time_estimate": { "estimated_seconds": 100.0 } },
        "send_result": live
    });
    crate::jobs::enrich_progress_timing(&mut payload);
    let rem = payload["remaining_seconds"].as_f64().unwrap();
    assert!(
        rem <= 20.0,
        "续刻收尾剩余时间必须按剩余 20% 占比估算（<= 20s），实际 {rem}"
    );
}

/// r81（#8）：后端清空某字段或整个目标档案后，另一可写客户端的旧 localStorage 迁移不得将其复活（含重启持久化）。
#[test]
fn r81_machine_profile_migration_does_not_resurrect_cleared_fields_or_targets() {
    let temp = tempfile::tempdir().unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf());

    // 1. 客户端 A 写入目标档案，随后清空 scan_offset_mm
    let (st_save, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": "network:10.0.0.20:23",
                "manual_travel": { "x_travel_mm": 300, "y_travel_mm": 200 },
                "scan_offset_mm": 0.2
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_save, 200);
    let (st_clr_field, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": "network:10.0.0.20:23",
                "scan_offset_mm": null
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_clr_field, 200);

    // 2. 另一可写客户端 B 携旧本地值发起迁移：不得复活已清空的 scan_offset_mm，也不得回填 z_travel_mm
    let (st_mig1, mig1) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profiles_migrate": {
                "targets": {
                    "network:10.0.0.20:23": {
                        "manual_travel": { "x_travel_mm": 999, "z_travel_mm": 50 },
                        "scan_offset_mm": 0.2
                    }
                }
            }
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(st_mig1, 200, "{mig1}");
    let prof = &mig1["result"]["machine_profiles"]["targets"]["network:10.0.0.20:23"];
    assert_eq!(prof["manual_travel"]["x_travel_mm"], 300.0);
    assert!(prof["manual_travel"].get("z_travel_mm").is_none());
    assert!(prof.get("scan_offset_mm").is_none());

    // 3. 客户端 A 清空整机（手动清空全部字段）与显式 clear=true 清空另一目标，并重启重新加载
    let (st_empty, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": "network:10.0.0.20:23",
                "manual_travel": null
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_empty, 200);
    let (st_clear, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": "serial:/dev/ttyUSB1:115200",
                "clear": true
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_clear, 200);

    let reloaded = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf());
    // 对外接口不暴露内部 cleared_targets 墓碑
    assert_eq!(
        reloaded.machine_profiles_json(),
        serde_json::json!({ "targets": {} })
    );

    // 4. 重启后客户端 B 再次发迁移：已清空的两个目标均不得复活，从未见过的第三目标正常迁入
    let (st_mig2, mig2) = reloaded.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profiles_migrate": {
                "targets": {
                    "network:10.0.0.20:23": {
                        "manual_travel": { "x_travel_mm": 300, "y_travel_mm": 200 }
                    },
                    "serial:/dev/ttyUSB1:115200": {
                        "manual_travel": { "x_travel_mm": 220 }
                    },
                    "serial:/dev/ttyUSB2:115200": {
                        "manual_travel": { "x_travel_mm": 180, "y_travel_mm": 150 }
                    }
                }
            }
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(st_mig2, 200, "{mig2}");
    let targets = mig2["result"]["machine_profiles"]["targets"]
        .as_object()
        .unwrap();
    assert!(!targets.contains_key("network:10.0.0.20:23"));
    assert!(!targets.contains_key("serial:/dev/ttyUSB1:115200"));
    assert_eq!(
        targets["serial:/dev/ttyUSB2:115200"]["manual_travel"]["x_travel_mm"],
        180.0
    );
}

#[test]
fn system_info_poll_signatures_cover_present_empty_and_error_as_null() {
    use std::sync::atomic::{AtomicBool, Ordering};

    // 1. 纯函数映射校验：无审批服务→空串，无待批准→空串，有待批准→逗号签名，查询报错→None(null)，非桌面→None(null)
    assert_eq!(
        ApiService::compute_pending_approval_sig::<&str>(false, None),
        None
    );
    assert_eq!(
        ApiService::compute_pending_approval_sig::<&str>(true, None),
        Some(String::new()),
        "没有挂载审批服务时确定无待批准，返回空串"
    );
    assert_eq!(
        ApiService::compute_pending_approval_sig::<&str>(true, Some(Ok(Vec::new()))),
        Some(String::new())
    );
    assert_eq!(
        ApiService::compute_pending_approval_sig::<&str>(true, Some(Err("sqlite busy"))),
        None,
        "审批查询出错必须返回 None（JSON null），不能返回空串导致前端停止轮询"
    );
    assert_eq!(
        ApiService::compute_ai_preview_sig::<&str>(false, Ok(Vec::new())),
        None
    );
    assert_eq!(
        ApiService::compute_ai_preview_sig::<&str>(true, Err("sqlite busy")),
        None,
        "工作流列表查询出错必须返回 None（JSON null）"
    );

    // 2. ApiService 端到端：无审批服务时返回空串；挂载审批服务后覆盖无待批准、有待批准与 AI 预览、查询出错返回 null
    let temp = tempfile::tempdir().unwrap();
    let no_approval_svc = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_generated_root(temp.path().to_path_buf());
    let (_, info_no_svc) = no_approval_svc.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(info_no_svc["result"]["pending_approval_sig"], "");
    assert_eq!(info_no_svc["result"]["ai_preview_sig"], "");

    struct ToggleFailStore {
        inner: laser_runtime::MemoryStore,
        fail_list: AtomicBool,
    }
    impl laser_runtime::RuntimeStore for ToggleFailStore {
        fn get(
            &self,
            kind: laser_runtime::RecordKind,
            id: &str,
        ) -> Result<Option<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
            self.inner.get(kind, id)
        }
        fn put(
            &self,
            record: &laser_runtime::StoredRecord,
        ) -> Result<(), laser_runtime::SchemaError> {
            self.inner.put(record)
        }
        fn set_status(
            &self,
            kind: laser_runtime::RecordKind,
            id: &str,
            status: &str,
            now: f64,
        ) -> Result<bool, laser_runtime::SchemaError> {
            self.inner.set_status(kind, id, status, now)
        }
        fn list_recent(
            &self,
            kind: laser_runtime::RecordKind,
            limit: usize,
        ) -> Result<Vec<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
            if self.fail_list.load(Ordering::SeqCst) {
                return Err(laser_runtime::SchemaError::Busy);
            }
            self.inner.list_recent(kind, limit)
        }
        fn save_feedback(
            &self,
            workflow_id: &str,
            feedback: &serde_json::Value,
        ) -> Result<bool, laser_runtime::SchemaError> {
            self.inner.save_feedback(workflow_id, feedback)
        }
        fn adopt_feedback(
            &self,
            workflow_id: &str,
            feedback: &serde_json::Value,
            preview: &laser_runtime::StoredRecord,
        ) -> Result<bool, laser_runtime::SchemaError> {
            self.inner.adopt_feedback(workflow_id, feedback, preview)
        }
    }

    let store = std::sync::Arc::new(ToggleFailStore {
        inner: laser_runtime::MemoryStore::new(),
        fail_list: AtomicBool::new(false),
    });
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_generated_root(temp.path().to_path_buf())
    .with_store(store.clone())
    .with_runtime_db(db.clone())
    .with_approval_service(std::sync::Arc::new(
        approval::ApprovalService::new(db.clone()).with_ttl_seconds(120),
    ))
    .with_strict_mode(true);

    // 2a. 挂载审批服务且初始空闲：两者均为空串
    let (_, info_empty) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(info_empty["result"]["pending_approval_sig"], "");
    assert_eq!(info_empty["result"]["ai_preview_sig"], "");

    // 2b. MCP 桥生成预览 + 发起严格模式发送审批：签名同时反映活跃 AI 预览与待批准 ID
    let (st_prev, prev_res) = service.dispatch_json(
        "POST",
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "POLL",
            "material": "椴木",
            "thickness_mm": 3.0,
            "font_size_mm": 12
        }),
        laser_contracts::CallerContext::McpBridge,
    );
    assert_eq!(st_prev, 200, "{prev_res}");
    let wf_id = prev_res["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st_apr, apr_res) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
        laser_contracts::CallerContext::McpBridge,
    );
    assert_eq!(st_apr, 202, "{apr_res}");
    let pending_list = service
        .approvals()
        .unwrap()
        .list(Some(laser_contracts::ApprovalStatus::Pending), 10)
        .unwrap();
    assert_eq!(pending_list.len(), 1);
    let apr_id = pending_list[0].approval_id.clone();

    let (_, info_active) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(info_active["result"]["pending_approval_sig"], apr_id);
    assert_eq!(
        info_active["result"]["ai_preview_sig"],
        format!("{wf_id}:preview_ready")
    );

    // 非桌面上下文不得暴露这两个签名
    let (_, info_loopback) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Loopback,
    );
    assert!(info_loopback["result"]["pending_approval_sig"].is_null());
    assert!(info_loopback["result"]["ai_preview_sig"].is_null());

    // 2c. 存储查询出错与审批锁/表出错时，两个签名均返回 null 而非空串
    store.fail_list.store(true, Ordering::SeqCst);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = db.lock().unwrap();
        panic!("simulate approval db failure");
    }));
    let (st_err, info_err) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_err, 200, "{info_err}");
    assert!(
        info_err["result"]["pending_approval_sig"].is_null(),
        "审批查询出错时 pending_approval_sig 必须为 null：{info_err}"
    );
    assert!(
        info_err["result"]["ai_preview_sig"].is_null(),
        "工作流查询出错时 ai_preview_sig 必须为 null：{info_err}"
    );
}

#[test]
fn connection_disconnect_presence_and_single_channel_probe_guards() {
    use std::io::{BufRead, BufReader, Write};
    use std::sync::{Arc, Mutex};

    let ports_state = Arc::new(Mutex::new(vec!["COM7".to_string()]));
    let lister_ports = ports_state.clone();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_serial_port_lister(Arc::new(move || lister_ports.lock().unwrap().clone()));

    // 1. 默认单通道探测：即使系统存在可用串口 COM7，网络探测失败时默认也不得自动跨物理通道去开串口
    let closed_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let (st_check, single_probe) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": closed_port,
            "network_timeout": 0.5,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_check, 200, "{single_probe}");
    let attempts = single_probe["result"]["attempts"].as_array().unwrap();
    assert_eq!(
        attempts.len(),
        1,
        "默认不得静默回退打开串口：{single_probe}"
    );
    assert_eq!(attempts[0]["mode"], "network");

    // 2. 启动一台可控回环 GRBL 设备，连接成功后 /api/system/info 返回 laser_connected 与 target_key，未鉴权局域网脱敏
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let live_port = listener.local_addr().unwrap().port();
    let alive_srv = alive.clone();
    let srv_handle = std::thread::spawn(move || {
        while alive_srv.load(std::sync::atomic::Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut writer = stream;
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 0 {
                        let trimmed = line.trim().trim_start_matches('?');
                        if line.contains('?') {
                            let _ = write!(writer, "<Idle|MPos:0.000,0.000,0.000>\r\n");
                        }
                        if trimmed == "$$" {
                            let _ = write!(writer, "$30=1000\r\n$32=1\r\nok\r\n");
                        } else if trimmed == "$CD" {
                            let _ = write!(writer, "error:3\r\n");
                        } else if trimmed == "$I" {
                            let _ = write!(writer, "[VER:1.1h.20190825:]\r\nok\r\n");
                        } else if !trimmed.is_empty() {
                            let _ = write!(writer, "ok\r\n");
                        }
                        line.clear();
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let (_, ok_probe) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": live_port,
            "network_timeout": 1.5,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(ok_probe["result"]["connected"], true, "{ok_probe}");
    let expected_net_key = format!("network:127.0.0.1:{live_port}");

    let (_, sys_desktop) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(sys_desktop["result"]["laser_connected"], true);
    assert_eq!(
        sys_desktop["result"]["laser_connected_target_key"],
        expected_net_key
    );

    let (_, sys_unauth_lan) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Lan {
            pairing_id: String::new(),
        },
    );
    assert_eq!(
        sys_unauth_lan["result"]["laser_connected"], false,
        "未鉴权局域网不得暴露激光连通态"
    );
    assert!(sys_unauth_lan["result"]["laser_connected_target_key"].is_null());

    // 3. 非工作台身份（语音 / MCP 桥 / 空 pairing_id 的未鉴权局域网）调用 disconnect 与 presence 一律 403
    for bad_caller in [
        laser_contracts::CallerContext::McpBridge,
        laser_contracts::CallerContext::Lan {
            pairing_id: String::new(),
        },
    ] {
        let (st_disc, _) = service.dispatch_json(
            "POST",
            "/api/connection/disconnect",
            &serde_json::json!({}),
            bad_caller.clone(),
        );
        assert_eq!(st_disc, 403);
        let (st_pres, _) = service.dispatch_json(
            "POST",
            "/api/connection/presence",
            &serde_json::json!({}),
            bad_caller,
        );
        assert_eq!(st_pres, 403);
    }

    // 4. 网络在线时 presence 返回 connected=true, lost=false；启动预约（launching_workflows）与待确认停机任务期间 disconnect 返回 409 device_busy 且 presence 返回 busy=true
    let (_, pres_ok) = service.dispatch_json(
        "POST",
        "/api/connection/presence",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(pres_ok["result"]["connected"], true, "{pres_ok}");
    assert_eq!(pres_ok["result"]["lost"], false, "{pres_ok}");

    let net_spec = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: live_port,
    };
    {
        let mut launching = service.launching_workflows.lock().unwrap();
        launching.active.insert(
            "wf-launching".into(),
            laser_device::CancellationToken::default(),
        );
        launching
            .active_targets
            .insert("wf-launching".into(), net_spec.canonical_target_key());
    }
    let (st_launch_disc, launch_disc) = service.dispatch_json(
        "POST",
        "/api/connection/disconnect",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_launch_disc, 409, "{launch_disc}");
    assert_eq!(launch_disc["detail"]["workflow_id"], "wf-launching");
    let (_, pres_launching) = service.dispatch_json(
        "POST",
        "/api/connection/presence",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(pres_launching["result"]["busy"], true, "{pres_launching}");
    assert_eq!(
        pres_launching["result"]["connected"],
        serde_json::Value::Null,
        "启动预约占用期间无法在线探活，presence 须返回 connected=null"
    );
    {
        let mut launching = service.launching_workflows.lock().unwrap();
        launching.active.clear();
        launching.active_targets.clear();
    }
    service.uncertain_jobs.lock().unwrap().insert(
        "wf-busy".into(),
        Arc::new(crate::jobs::UncertainJob {
            workflow_id: "wf-busy".into(),
            mode: "network",
            target: net_spec.canonical_target_key(),
            spec: Some(net_spec.clone()),
            cancel: laser_device::CancellationToken::default(),
            transport: std::sync::Mutex::new(None),
            banner_wait_active: std::sync::atomic::AtomicBool::new(false),
            last_banner_outcome: std::sync::Mutex::new(None),
            uses_air_assist: false,
            connection_lost: std::sync::atomic::AtomicBool::new(false),
            result_unknown: true,
            fallback_estop_failed: false,
        }),
    );
    let (st_busy_disc, busy_disc) = service.dispatch_json(
        "POST",
        "/api/connection/disconnect",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_busy_disc, 409, "{busy_disc}");
    assert_eq!(busy_disc["detail"]["error_code"], "device_busy");
    assert!(service.is_laser_connected(), "忙碌拒绝断开后仍须保持已连接");

    let (_, pres_busy) = service.dispatch_json(
        "POST",
        "/api/connection/presence",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(pres_busy["result"]["busy"], true, "{pres_busy}");
    assert_eq!(
        pres_busy["result"]["connected"],
        serde_json::Value::Null,
        "待确认停机但尚未证实断线时，presence 须返回 connected=null 而非假报在线"
    );
    service.uncertain_jobs.lock().unwrap().clear();

    // 5. 关停设备后，网络 presence 自动检出掉线并清零 laser_connected
    alive.store(false, std::sync::atomic::Ordering::Release);
    let _ = srv_handle.join();
    let (_, pres_lost_net) = service.dispatch_json(
        "POST",
        "/api/connection/presence",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        pres_lost_net["result"]["connected"], false,
        "{pres_lost_net}"
    );
    assert_eq!(pres_lost_net["result"]["lost"], true, "{pres_lost_net}");
    assert!(!service.is_laser_connected());

    // 6. 串口拔线检测（零打开串口）与主动断开连接
    let serial_spec = laser_device::ConnectionSpec::Serial {
        port: "COM7".into(),
        baud_rate: 115_200,
    };
    service.set_laser_connected_spec(&serial_spec);
    assert!(service.is_laser_connected());
    let (_, pres_serial_ok) = service.dispatch_json(
        "POST",
        "/api/connection/presence",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(pres_serial_ok["result"]["connected"], true);
    assert_eq!(pres_serial_ok["result"]["lost"], false);

    // 主动断开
    let (st_disc_ok, disc_ok) = service.dispatch_json(
        "POST",
        "/api/connection/disconnect",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_disc_ok, 200, "{disc_ok}");
    assert!(!service.is_laser_connected());
    assert_eq!(
        disc_ok["result"]["disconnected_target_key"],
        "serial:COM7:115200"
    );

    // 再次建立串口连接后模拟物理拔掉 USB（串口从系统枚举消失）
    service.set_laser_connected_spec(&serial_spec);
    ports_state.lock().unwrap().clear();
    let (_, pres_serial_lost) = service.dispatch_json(
        "POST",
        "/api/connection/presence",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        pres_serial_lost["result"]["connected"], false,
        "{pres_serial_lost}"
    );
    assert_eq!(pres_serial_lost["result"]["lost"], true);
    assert!(!service.is_laser_connected());
}

#[test]
fn background_guardian_auto_detects_disconnects_and_tolerates_single_tcp_blip() {
    use std::sync::{Arc, Mutex};
    let ports_state = Arc::new(Mutex::new(vec!["COM9".to_owned()]));
    let ports_reader = ports_state.clone();
    let service = Arc::new(
        ApiService::new(
            test_loopback_settings(),
            laser_contracts::builtin_material_library(),
        )
        .with_serial_port_lister(Arc::new(move || ports_reader.lock().unwrap().clone()))
        .with_guardian_config(crate::guardian::GuardianConfig {
            presence_interval: std::time::Duration::from_millis(45),
            tcp_retry_delay: std::time::Duration::from_millis(15),
            disk_check_interval: std::time::Duration::from_secs(60),
            maintenance_interval: std::time::Duration::from_secs(3600),
        }),
    );
    ApiService::spawn_background_guardian(&service);

    let grbl_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let live_port = grbl_listener.local_addr().unwrap().port();
    grbl_listener.set_nonblocking(true).unwrap();
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let drop_next_conn = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let accepted_conns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let alive_srv = alive.clone();
    let drop_srv = drop_next_conn.clone();
    let count_srv = accepted_conns.clone();
    let srv_handle = std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Write};
        while alive_srv.load(std::sync::atomic::Ordering::Acquire) {
            match grbl_listener.accept() {
                Ok((stream, _)) => {
                    count_srv.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    if drop_srv.swap(false, std::sync::atomic::Ordering::AcqRel) {
                        // 模拟单次无线抖动（立即断开而不回任何 GRBL 状态）
                        drop(stream);
                        continue;
                    }
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(250)));
                    let mut writer = match stream.try_clone() {
                        Ok(w) => w,
                        Err(_) => continue,
                    };
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 0 {
                        let trimmed = line.trim().trim_start_matches('?');
                        if line.contains('?') {
                            let _ = write!(writer, "<Idle|MPos:0.000,0.000,0.000>\r\n");
                        }
                        if trimmed == "$$" {
                            let _ = write!(writer, "$30=1000\r\n$32=1\r\nok\r\n");
                        } else if trimmed == "$CD" {
                            let _ = write!(writer, "error:3\r\n");
                        } else if trimmed == "$I" {
                            let _ = write!(writer, "[VER:1.1h.20190825:]\r\nok\r\n");
                        } else if !trimmed.is_empty() {
                            let _ = write!(writer, "ok\r\n");
                        }
                        line.clear();
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    // 1. 建立 Wi-Fi 网络连接，注入一次瞬时断包：后台线程重试通过后必须保持在线，不误报断连
    drop_next_conn.store(false, std::sync::atomic::Ordering::Release);
    let (_, ok_probe) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": live_port,
            "network_timeout": 1.5,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(ok_probe["result"]["connected"], true, "{ok_probe}");
    let after_handshake_conns = accepted_conns.load(std::sync::atomic::Ordering::Acquire);
    drop_next_conn.store(true, std::sync::atomic::Ordering::Release);

    let blip_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while accepted_conns.load(std::sync::atomic::Ordering::Acquire) < after_handshake_conns + 2 {
        assert!(
            std::time::Instant::now() < blip_deadline,
            "后台守护线程未在时限内完成单次抖动后的复核探测"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        service.is_laser_connected(),
        "单次无线抖动复核成功后必须维持已连接状态"
    );

    // 2. 关停设备（不调用前端 /api/connection/presence）：后台守护线程在识别周期自动更新为离线并填充掉线原因
    alive.store(false, std::sync::atomic::Ordering::Release);
    let _ = srv_handle.join();

    let net_lost_deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while service.is_laser_connected() {
        assert!(
            std::time::Instant::now() < net_lost_deadline,
            "设备下线后后台守护线程未在识别周期内自动清零连通态"
        );
        std::thread::sleep(std::time::Duration::from_millis(15));
    }

    let expected_net_key = format!("network:127.0.0.1:{live_port}");
    let (_, info_after_net_loss) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(info_after_net_loss["result"]["laser_connected"], false);
    assert_eq!(
        info_after_net_loss["result"]["laser_disconnect_target_key"],
        expected_net_key
    );
    assert!(
        info_after_net_loss["result"]["laser_disconnect_reason"]
            .as_str()
            .unwrap_or("")
            .contains("网络连接已断开"),
        "{info_after_net_loss}"
    );
    assert!(
        info_after_net_loss["result"]["laser_disconnect_at_ms"]
            .as_u64()
            .unwrap_or(0)
            > 0,
        "{info_after_net_loss}"
    );

    // 未鉴权局域网访问必须脱敏掉线目标与原因
    let (_, info_unauth_lan) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Lan {
            pairing_id: String::new(),
        },
    );
    assert!(info_unauth_lan["result"]["laser_disconnect_target_key"].is_null());
    assert!(info_unauth_lan["result"]["laser_disconnect_reason"].is_null());
    assert!(info_unauth_lan["result"]["laser_disconnect_at_ms"].is_null());

    // 3. 重新连接 USB 串口应清空旧掉线通知；拔掉 USB（从系统枚举列表消失）后后台线程自动检出拔线
    let serial_spec = laser_device::ConnectionSpec::Serial {
        port: "COM9".into(),
        baud_rate: 115_200,
    };
    service.set_laser_connected_spec(&serial_spec);
    let (_, info_reconnected) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(info_reconnected["result"]["laser_connected"], true);
    assert!(info_reconnected["result"]["laser_disconnect_reason"].is_null());
    assert!(info_reconnected["result"]["laser_disconnect_at_ms"].is_null());

    ports_state.lock().unwrap().clear();
    let serial_lost_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while service.is_laser_connected() {
        assert!(
            std::time::Instant::now() < serial_lost_deadline,
            "USB 串口拔出后后台守护线程未在识别周期内自动更新离线状态"
        );
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    let (_, info_serial_loss) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        info_serial_loss["result"]["laser_disconnect_target_key"],
        "serial:COM9:115200"
    );
    assert!(
        info_serial_loss["result"]["laser_disconnect_reason"]
            .as_str()
            .unwrap_or("")
            .contains("COM9"),
        "{info_serial_loss}"
    );
}

#[test]
fn background_guardian_expires_approvals_and_runs_idle_maintenance_safely() {
    use std::sync::{Arc, Mutex};
    let temp = tempfile::tempdir().unwrap();
    let uploads_dir = temp.path().join("uploads");
    let generated_dir = temp.path().join("generated_assets");
    let previews_dir = temp.path().join("previews");
    std::fs::create_dir_all(&uploads_dir).unwrap();
    std::fs::create_dir_all(&generated_dir).unwrap();
    std::fs::create_dir_all(&previews_dir).unwrap();

    // 用户上传目录中的文件即使在任意表无引用也绝不能被后台孤儿清理误删
    let user_upload_file = uploads_dir.join("user_keep.gcode");
    std::fs::write(&user_upload_file, b"G0 X0 Y0\n").unwrap();

    let db_path = temp.path().join("runtime.sqlite");
    let db = Arc::new(Mutex::new(
        laser_runtime::RuntimeDb::open(&db_path).unwrap(),
    ));
    let clock = Arc::new(Mutex::new(1_000.0_f64));
    let clock_reader = clock.clone();
    let approval_svc = Arc::new(
        crate::approval::ApprovalService::new(db.clone())
            .with_ttl_seconds(30)
            .with_clock(Arc::new(move || *clock_reader.lock().unwrap())),
    );

    let service = Arc::new(
        ApiService::new(
            test_loopback_settings(),
            laser_contracts::builtin_material_library(),
        )
        .with_runtime_path(temp.path().to_path_buf())
        .with_upload_root(uploads_dir.clone())
        .with_generated_root(generated_dir)
        .with_preview_roots(vec![previews_dir, uploads_dir])
        .with_runtime_db(db.clone())
        .with_approval_service(approval_svc.clone())
        .with_guardian_config(crate::guardian::GuardianConfig {
            presence_interval: std::time::Duration::from_millis(60),
            tcp_retry_delay: std::time::Duration::from_millis(15),
            disk_check_interval: std::time::Duration::from_millis(40),
            maintenance_interval: std::time::Duration::from_millis(50),
        }),
    );
    ApiService::spawn_background_guardian(&service);

    let wf_doc = serde_json::json!({
        "workflow_id": "wf_bg_exp",
        "input": {"material": "椴木板", "thickness_mm": 3.0, "power": 300, "feed_rate": 1500, "passes": 1},
        "artifacts": {"gcode_file": "job.gcode", "gcode_sha256": "a".repeat(64)},
    });
    let created = approval_svc
        .create(crate::approval::NewApproval {
            owner: Some("peer-1".into()),
            voice_permit: None,
            kind: laser_contracts::ApprovalKind::WorkflowConfirmSend,
            target_record: "wf_bg_exp".into(),
            source: laser_contracts::ApprovalSource::McpBridge,
            session_id: None,
            request_id: Some("req-bg-1".into()),
            summary: "测试后台审批到期".into(),
            facts: crate::approval::record_digest_facts(&wf_doc, &serde_json::Map::new()),
            connection: laser_contracts::ApprovalConnection::Network {
                host: "192.0.2.10".into(),
                port: 23,
            },
            request: serde_json::Map::new(),
            client: "mcp".into(),
            removed_fields: Vec::new(),
        })
        .unwrap();

    let (_, info_before) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        info_before["result"]["pending_approval_sig"],
        created.approval_id
    );
    assert!(
        info_before["result"]["process_trace_low_disk"].is_boolean(),
        "桌面端应返回低磁盘布尔状态: {info_before}"
    );

    // 推进时钟跨过 TTL，不调用 /api/system/info 或 approvals.list()：由后台守护线程主动将审批置为 Expired 并写审计
    *clock.lock().unwrap() = 1_040.0;
    service.notify_background_guardian();

    let exp_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let has_expired_audit = db
            .lock()
            .unwrap()
            .recent_audit(20)
            .unwrap()
            .iter()
            .any(|e| e.action == laser_contracts::AuditAction::ApprovalExpired);
        if has_expired_audit {
            break;
        }
        assert!(
            std::time::Instant::now() < exp_deadline,
            "后台守护线程未在审批到期后主动落库写入 ApprovalExpired 审计"
        );
        std::thread::sleep(std::time::Duration::from_millis(15));
    }

    let (_, info_after) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(info_after["result"]["pending_approval_sig"], "");
    assert!(
        user_upload_file.exists(),
        "后台空闲维护绝不能误删 uploads 用户上传目录中的文件"
    );
}

/// r99 ① (A1) + C1：工作台断开连接后，语音 / MCP / 网关等非桌面手动发起方不得使用记住的连接开连接，
/// 返回明确中文错误“设备已断开，请先在桌面工作台连接设备”（停止与急停不受影响）；
/// 桌面手动发送与走边框仍可用，且仅在真正握手与预检成功时把该目标重新标记为已连接。
#[test]
fn disconnect_isolates_non_workbench_callers_while_desktop_manual_send_marks_connected_on_real_handshake()
 {
    use std::sync::{Arc, Mutex};
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated_assets");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let db = Arc::new(Mutex::new(
        laser_runtime::RuntimeDb::open(temp.path().join("runtime.sqlite")).unwrap(),
    ));
    {
        let guard = db.lock().unwrap();
        guard
            .voice_device_seen("dev-iso", "cli-iso", "", "", "", 0.0)
            .unwrap();
        guard
            .set_voice_device_status("dev-iso", laser_runtime::VOICE_DEVICE_ALLOWED, 0.0)
            .unwrap();
    }
    let approvals = Arc::new(crate::approval::ApprovalService::new(db.clone()));

    let laser_mode_setting = Arc::new(std::sync::atomic::AtomicU8::new(1));
    let opened_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let written = Arc::new(Mutex::new(Vec::new()));
    let base_ok_factory = recording_transport_factory(20_000, written);
    let laser_mode_for_factory = laser_mode_setting.clone();
    let opened_for_factory = opened_count.clone();
    let factory: crate::TransportFactory = Arc::new(move |spec| {
        opened_for_factory.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let lm = laser_mode_for_factory.load(std::sync::atomic::Ordering::Acquire);
        if lm == 0 {
            return Ok(Box::new(laser_device::FakeGrbl::new([
                "$30=1000".to_owned(),
                "$32=0".to_owned(),
                "ok".to_owned(),
            ])));
        }
        base_ok_factory(spec)
    });

    let grbl_port = fake_grbl_handshake(1);
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_generated_root(gen_dir)
    .with_store(db.clone())
    .with_runtime_db(db)
    .with_approval_service(approvals.clone())
    .with_transport_factory(factory);
    service
        .register_voice_session("dev-iso", "cli-iso", "sess-iso")
        .unwrap();
    let voice_ctx = laser_contracts::CallerContext::Voice {
        device_id: "dev-iso".into(),
        session_id: "sess-iso".into(),
    };

    // 1. 桌面工作台握手连接成功，记住连接（verified_connection）并置 laser_connected=true
    let (st_conn, conn_body) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": grbl_port,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_conn, 200, "{conn_body}");
    assert!(service.is_laser_connected());
    assert!(service.verified_connection().is_some());

    // 2. 桌面工作台点击“断开连接”：laser_connected=false，但 verified_connection 能力缓存仍保留
    let (st_disc, disc_body) = service.dispatch_json(
        "POST",
        "/api/connection/disconnect",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_disc, 200, "{disc_body}");
    assert!(!service.is_laser_connected());
    assert!(service.verified_connection().is_some());

    // 生成一份待发送预览
    let (st_prev, prev_body) = service.dispatch_json(
        "POST",
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "ISO",
            "material": "椴木",
            "thickness_mm": 3.0,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_prev, 200, "{prev_body}");
    let wf_id = prev_body["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 3. 断开状态下：语音、MCP 桥与网关无论是省去连接参数回退，还是重放已断开的记住目标，一律被拒且不触碰设备
    let before_opens = opened_count.load(std::sync::atomic::Ordering::Acquire);
    for strict in [false, true] {
        service.set_strict_mode(strict);
        for caller in [
            voice_ctx.clone(),
            laser_contracts::CallerContext::McpBridge,
            laser_contracts::CallerContext::Gateway {
                session_id: "gw-1".into(),
            },
        ] {
            for send_payload in [
                serde_json::json!({
                    "action": "confirm_send",
                    "workflow_id": wf_id,
                    "confirmed": true,
                }),
                serde_json::json!({
                    "action": "confirm_send",
                    "workflow_id": wf_id,
                    "confirmed": true,
                    "connection_mode": "network",
                    "network_host": "127.0.0.1",
                    "network_telnet_port": grbl_port,
                }),
            ] {
                let (st_send, res_send) =
                    service.dispatch_json("POST", "/api/workflow", &send_payload, caller.clone());
                assert_eq!(
                    st_send, 409,
                    "strict={strict} caller={caller:?}: {res_send}"
                );
                assert_eq!(res_send["result"], "设备已断开，请先在桌面工作台连接设备");
                assert_eq!(res_send["detail"]["error_code"], "laser_not_connected");
            }
            let (st_frame, res_frame) = service.dispatch_json(
                "POST",
                "/api/workflow",
                &serde_json::json!({
                    "action": "frame",
                    "workflow_id": wf_id,
                    "confirmed": true,
                }),
                caller.clone(),
            );
            assert_eq!(st_frame, 409, "{res_frame}");
            assert_eq!(res_frame["result"], "设备已断开，请先在桌面工作台连接设备");

            let (st_safe, res_safe) = service.dispatch_json(
                "POST",
                "/api/safe-action",
                &serde_json::json!({
                    "action": "unlock",
                    "confirmed": true,
                }),
                caller,
            );
            assert!(!res_safe["success"].as_bool().unwrap_or(true), "{res_safe}");
            assert_eq!(st_safe, 409, "{res_safe}");
            assert_eq!(res_safe["result"], "设备已断开，请先在桌面工作台连接设备");
        }
    }
    service.set_strict_mode(false);
    assert_eq!(
        opened_count.load(std::sync::atomic::Ordering::Acquire),
        before_opens,
        "断开隔离拦截期间绝不能打开任何传输通道"
    );
    assert!(
        approvals.list(None, 10).unwrap().is_empty(),
        "断开隔离拦截在严格模式下也不得创建废审批"
    );

    // 急停动作即使在断开后显式指向该目标也绝不被断开隔离拦下
    let (st_estop, res_estop) = service.dispatch_json(
        "POST",
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": grbl_port,
        }),
        voice_ctx,
    );
    assert_eq!(st_estop, 200, "断开隔离绝不能阻断急停: {res_estop}");

    // 4. C1：桌面手动发送若握手失败（$32=0），不得把设备标为已连接
    laser_mode_setting.store(0, std::sync::atomic::Ordering::Release);
    let (st_fail_send, fail_send_body) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": grbl_port,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_fail_send, 400, "{fail_send_body}");
    assert!(
        !service.is_laser_connected(),
        "握手未通过时绝不能标记为已连接"
    );

    // 5. C1：桌面手动走边框与手动发送在真实通信握手（$32=1）通过后，自动将该目标标记为已连接
    laser_mode_setting.store(1, std::sync::atomic::Ordering::Release);
    let (st_desk_frame, desk_frame_body) = service.dispatch_json(
        "POST",
        "/api/device/framing",
        &serde_json::json!({
            "min_x": 0.0,
            "min_y": 0.0,
            "max_x": 20.0,
            "max_y": 15.0,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": grbl_port,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_desk_frame, 200, "{desk_frame_body}");
    assert!(
        service.is_laser_connected(),
        "桌面手动走边框真实握手成功后应同步置为已连接"
    );
    assert_eq!(
        service.laser_connected_target_key().as_deref(),
        Some(format!("network:127.0.0.1:{grbl_port}").as_str())
    );

    // 再次断开后验证桌面手动 confirm_send 同样在真实握手通过后同步置为已连接
    service.set_laser_connected(false);
    assert!(!service.is_laser_connected());
    let (st_desk_send, desk_send_body) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": grbl_port,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_desk_send, 200, "{desk_send_body}");
    assert!(
        service.is_laser_connected(),
        "桌面手动发送握手通过后后端应将该目标标记为已连接"
    );
    let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let (_, st_wf) = service.dispatch_json(
            "POST",
            "/api/workflow",
            &serde_json::json!({"action": "status", "workflow_id": wf_id}),
            laser_contracts::CallerContext::Desktop,
        );
        if st_wf["result"]["status"] == "completed" {
            break;
        }
        assert!(
            std::time::Instant::now() < wait_deadline,
            "桌面发送未在时限内完成: {st_wf}"
        );
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    assert!(
        service.is_laser_connected(),
        "发送完成后连通态保持为 true，不再被 /api/system/info 轮询刷回未连接"
    );
}

/// A2 + A3 + A4：
/// - A2：显式 `/api/connection/presence` 遇到 Wi-Fi 单次抖动自动重试保持已连接，连续两次失败才判掉线；
/// - A3：存在进行中或待确认任务时返回 `connected: null, busy: true`，若待确认任务已 `connection_lost=true` 则落为掉线；
/// - A4：未绑定目标的启动预约（`launching_workflows`）只让无关目标探测返回 Busy（`connected: false`），绝不报 `connected: true`。
#[test]
fn presence_retry_unknown_busy_lost_and_unbound_launch_busy_semantics() {
    use std::sync::Arc;
    let grbl_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let live_port = grbl_listener.local_addr().unwrap().port();
    grbl_listener.set_nonblocking(true).unwrap();
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let fail_budget = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let alive_srv = alive.clone();
    let fail_srv = fail_budget.clone();
    let srv_handle = std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Write};
        while alive_srv.load(std::sync::atomic::Ordering::Acquire) {
            match grbl_listener.accept() {
                Ok((stream, _)) => {
                    let cur = fail_srv.load(std::sync::atomic::Ordering::Acquire);
                    if cur > 0
                        && fail_srv
                            .compare_exchange(
                                cur,
                                cur - 1,
                                std::sync::atomic::Ordering::AcqRel,
                                std::sync::atomic::Ordering::Acquire,
                            )
                            .is_ok()
                    {
                        // 模拟已接入、吐出 GRBL 横幅后链路被掐断的真实失败。
                        // 注意：连接后零输出就被挂断是 FluidNC 槽位已满，presence 按忙碌处理而非掉线（见
                        // `presence_treats_telnet_slot_full_eof_as_busy_not_lost`）。
                        use std::io::Read;
                        let mut stream = stream;
                        let _ = stream.set_nonblocking(false);
                        let _ =
                            stream.set_read_timeout(Some(std::time::Duration::from_millis(300)));
                        let mut byte = [0u8; 1];
                        let _ = stream.read(&mut byte);
                        let _ = write!(stream, "Grbl 1.1h ['$' for help]\r\n");
                        drop(stream);
                        continue;
                    }
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(250)));
                    let Ok(mut writer) = stream.try_clone() else {
                        continue;
                    };
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 0 {
                        let trimmed = line.trim().trim_start_matches('?');
                        if line.contains('?') {
                            let _ = write!(writer, "<Idle|MPos:0.000,0.000,0.000>\r\n");
                        }
                        if trimmed == "$$" {
                            let _ = write!(writer, "$30=1000\r\n$32=1\r\nok\r\n");
                        } else if trimmed == "$CD" {
                            let _ = write!(writer, "error:3\r\n");
                        } else if trimmed == "$I" {
                            let _ = write!(writer, "[VER:1.1h.20190825:]\r\nok\r\n");
                        }
                        line.clear();
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    );
    let net_spec = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: live_port,
    };
    service.set_laser_connected_spec(&net_spec);

    // A2：单次失败（fail_budget=1）后重试一次通过，保持 connected=true
    fail_budget.store(1, std::sync::atomic::Ordering::Release);
    let pres_single_blip =
        service.check_connected_target_presence_with_retry(std::time::Duration::from_millis(10));
    assert_eq!(pres_single_blip["connected"], true, "{pres_single_blip}");
    assert_eq!(pres_single_blip["lost"], false, "{pres_single_blip}");
    assert!(service.is_laser_connected());

    // A2：连续两次失败（fail_budget=2）才判定掉线并清零 laser_connected
    fail_budget.store(2, std::sync::atomic::Ordering::Release);
    let pres_double_fail =
        service.check_connected_target_presence_with_retry(std::time::Duration::from_millis(10));
    assert_eq!(pres_double_fail["connected"], false, "{pres_double_fail}");
    assert_eq!(pres_double_fail["lost"], true, "{pres_double_fail}");
    assert!(!service.is_laser_connected());

    // A3：重新置为已连接，待确认任务 connection_lost=false 时返回 connected=null；connection_lost=true 时直接落为掉线
    service.set_laser_connected_spec(&net_spec);
    let uncertain_job = Arc::new(crate::jobs::UncertainJob {
        workflow_id: "wf-uncertain-a3".into(),
        mode: "network",
        target: net_spec.canonical_target_key(),
        spec: Some(net_spec.clone()),
        cancel: laser_device::CancellationToken::default(),
        transport: std::sync::Mutex::new(None),
        banner_wait_active: std::sync::atomic::AtomicBool::new(false),
        last_banner_outcome: std::sync::Mutex::new(None),
        uses_air_assist: false,
        connection_lost: std::sync::atomic::AtomicBool::new(false),
        result_unknown: true,
        fallback_estop_failed: false,
    });
    service
        .uncertain_jobs
        .lock()
        .unwrap()
        .insert("wf-uncertain-a3".into(), uncertain_job.clone());
    let (_, pres_unknown) = service.dispatch_json(
        "POST",
        "/api/connection/presence",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert!(
        pres_unknown["result"]["connected"].is_null(),
        "{pres_unknown}"
    );
    assert_eq!(pres_unknown["result"]["busy"], true);
    assert_eq!(pres_unknown["result"]["lost"], false);
    assert!(service.is_laser_connected());

    uncertain_job
        .connection_lost
        .store(true, std::sync::atomic::Ordering::Release);
    let (_, pres_lost_from_job) = service.dispatch_json(
        "POST",
        "/api/connection/presence",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        pres_lost_from_job["result"]["connected"], false,
        "{pres_lost_from_job}"
    );
    assert_eq!(pres_lost_from_job["result"]["lost"], true);
    assert_eq!(pres_lost_from_job["result"]["busy"], true);
    assert!(!service.is_laser_connected());
    service.uncertain_jobs.lock().unwrap().clear();

    // A4：未绑定目标的启动预约（仅在 active 中、未登记 active_targets）对无关目标探测只能返回 Busy（connected: false）
    service.launching_workflows.lock().unwrap().active.insert(
        "wf-unbound-launch".into(),
        laser_device::CancellationToken::default(),
    );
    let (_, check_unrelated) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "192.0.2.77",
            "network_telnet_port": 23,
            "auto_fallback": false,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        check_unrelated["result"]["connected"], false,
        "未绑定目标的启动预约不得为无关目标报 connected=true: {check_unrelated}"
    );
    assert_eq!(check_unrelated["result"]["attempts"][0]["connected"], false);
    service.launching_workflows.lock().unwrap().active.clear();

    alive.store(false, std::sync::atomic::Ordering::Release);
    let _ = srv_handle.join();
}

#[test]
fn multi_device_persistent_sessions_sync_live_status_handle_busy_join_and_connection_limit() {
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let alive = Arc::new(AtomicBool::new(true));
    let active_clients = Arc::new(AtomicUsize::new(0));
    let total_accepts = Arc::new(AtomicUsize::new(0));
    let status_line = Arc::new(Mutex::new(
        "<Idle|MPos:0.000,0.000,0.000|FS:0,0>".to_owned(),
    ));
    let sequential_cmds = Arc::new(Mutex::new(Vec::<String>::new()));

    let alive_srv = alive.clone();
    let active_srv = active_clients.clone();
    let accepts_srv = total_accepts.clone();
    let status_srv = status_line.clone();
    let cmds_srv = sequential_cmds.clone();
    let srv_handle = std::thread::spawn(move || {
        let mut workers = Vec::new();
        while alive_srv.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    accepts_srv.fetch_add(1, Ordering::AcqRel);
                    let prev = active_srv.fetch_add(1, Ordering::AcqRel);
                    if prev >= 4 {
                        // FluidNC Wi-Fi Telnet 最多 4 路并发连接：第 5 路立即关闭
                        active_srv.fetch_sub(1, Ordering::AcqRel);
                        drop(stream);
                        continue;
                    }
                    let alive_conn = alive_srv.clone();
                    let active_conn = active_srv.clone();
                    let status_conn = status_srv.clone();
                    let cmds_conn = cmds_srv.clone();
                    workers.push(std::thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ =
                            stream.set_read_timeout(Some(std::time::Duration::from_millis(100)));
                        let mut buf = [0u8; 256];
                        let mut line_buf = String::new();
                        while alive_conn.load(Ordering::Acquire) {
                            match stream.read(&mut buf) {
                                Ok(0) => break,
                                Ok(n) => {
                                    for &b in &buf[..n] {
                                        if b == b'?' {
                                            let cur = status_conn.lock().unwrap().clone();
                                            let _ = write!(stream, "{cur}\r\n");
                                            let _ = stream.flush();
                                            continue;
                                        }
                                        if b == 0x18 {
                                            let _ = write!(
                                                stream,
                                                "\r\nGrbl 3.7 [FluidNC v3.7.8 '$' for help]\r\n"
                                            );
                                            let _ = stream.flush();
                                            continue;
                                        }
                                        line_buf.push(b as char);
                                    }
                                    while let Some(pos) = line_buf.find('\n') {
                                        let line = line_buf[..pos]
                                            .trim_end_matches('\r')
                                            .trim()
                                            .to_owned();
                                        line_buf.drain(..=pos);
                                        if line.is_empty() {
                                            continue;
                                        }
                                        cmds_conn.lock().unwrap().push(line.clone());
                                        match line.as_str() {
                                            "$$" => {
                                                let _ = write!(
                                                    stream,
                                                    "$10=3\r\n$30=1000\r\n$32=1\r\n$130=300.0\r\n$131=200.0\r\nok\r\n"
                                                );
                                            }
                                            "$CD" => {
                                                let _ = write!(
                                                    stream,
                                                    "axes:\r\n  x:\r\n    max_travel_mm: 300\r\n  y:\r\n    max_travel_mm: 200\r\nok\r\n"
                                                );
                                            }
                                            "$I" => {
                                                let _ = write!(
                                                    stream,
                                                    "[VER:3.7 FluidNC v3.7.8:]\r\n[MSG:Machine: Yisu-Multi]\r\nok\r\n"
                                                );
                                            }
                                            _ => {
                                                let _ = write!(stream, "ok\r\n");
                                            }
                                        }
                                        let _ = stream.flush();
                                    }
                                }
                                Err(ref e)
                                    if matches!(
                                        e.kind(),
                                        std::io::ErrorKind::WouldBlock
                                            | std::io::ErrorKind::TimedOut
                                    ) => {}
                                Err(_) => break,
                            }
                        }
                        active_conn.fetch_sub(1, Ordering::AcqRel);
                    }));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
        for w in workers {
            let _ = w.join();
        }
    });

    let make_client = || {
        let svc = Arc::new(
            ApiService::new(
                test_loopback_settings(),
                laser_contracts::builtin_material_library(),
            )
            .with_guardian_config(crate::guardian::GuardianConfig {
                presence_interval: std::time::Duration::from_millis(60),
                tcp_retry_delay: std::time::Duration::from_millis(40),
                disk_check_interval: std::time::Duration::from_secs(3600),
                maintenance_interval: std::time::Duration::from_secs(3600),
            }),
        );
        ApiService::spawn_background_guardian(&svc);
        svc
    };

    let check_payload = serde_json::json!({
        "connection_mode": "network",
        "network_host": "127.0.0.1",
        "network_telnet_port": port,
        "network_timeout": 1.5,
    });

    // 1. 3 台设备在空闲时同时连上同一台激光机并保持长连接
    let client_a = make_client();
    let client_b = make_client();
    let client_c = make_client();
    for c in [&client_a, &client_b, &client_c] {
        let (_, resp) = c.dispatch_json(
            "POST",
            "/api/connection/check",
            &check_payload,
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(resp["result"]["connected"], true, "{resp}");
        assert!(resp["result"]["deferred_handshake"].is_null());
    }
    assert_eq!(active_clients.load(Ordering::Acquire), 3);
    let accepts_after_3 = total_accepts.load(Ordering::Acquire);
    assert_eq!(accepts_after_3, 3, "3 台设备各持 1 条持久长连接");

    // 2. 激光机进入加工状态：3 台设备全部通过单字节 `?` 自动同步实时状态、坐标与功率，且零重连、零顺序指令
    sequential_cmds.lock().unwrap().clear();
    *status_line.lock().unwrap() =
        "<Run|MPos:35.200,18.400,0.000|FS:1600,900|Ov:100,100,90>".to_owned();

    let sync_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    for c in [&client_a, &client_b, &client_c] {
        loop {
            let (_, info) = c.dispatch_json(
                "GET",
                "/api/system/info",
                &serde_json::json!({}),
                laser_contracts::CallerContext::Desktop,
            );
            if info["result"]["laser_live_status"]["state"] == "Run" {
                assert_eq!(info["result"]["laser_live_status"]["busy"], true);
                assert_eq!(info["result"]["laser_live_status"]["non_idle"], true);
                assert_eq!(info["result"]["laser_live_status"]["local_active"], false);
                assert_eq!(info["result"]["laser_live_status"]["feed_rate"], 1600.0);
                assert_eq!(info["result"]["laser_live_status"]["spindle_speed"], 900.0);
                assert_eq!(
                    info["result"]["laser_live_status"]["mpos"],
                    serde_json::json!([35.2, 18.4, 0.0])
                );
                break;
            }
            assert!(
                std::time::Instant::now() < sync_deadline,
                "旁观设备未在时限内同步到激光机实时加工状态"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    assert_eq!(
        total_accepts.load(Ordering::Acquire),
        accepts_after_3,
        "持久长连接巡检期间不得反复断开重连"
    );
    assert!(
        sequential_cmds.lock().unwrap().is_empty(),
        "加工期间后台巡检只能发单字节 `?`，禁止发送任何顺序指令"
    );

    // 未鉴权局域网访问必须脱敏 laser_live_status
    let (_, unauth_info) = client_a.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Lan {
            pairing_id: String::new(),
        },
    );
    assert!(unauth_info["result"]["laser_live_status"].is_null());

    // 3. 雕刻中途第 4 台设备新连上来：柔和接入（零顺序指令打扰，deferred_handshake=true，立刻显示实时状态）
    let client_d = make_client();
    // 预置一台旧机器 verified_connection，验证忙碌柔和接入新机器期间语音/MCP 默认连接目标立即指向当前新机器而非旧机器
    client_d.remember_verified_connection(&laser_device::ConnectionSpec::Tcp {
        host: "198.51.100.99".to_owned(),
        port: 23,
    });
    let (_, join_busy) = client_d.dispatch_json(
        "POST",
        "/api/connection/check",
        &check_payload,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(join_busy["result"]["connected"], true, "{join_busy}");
    assert_eq!(join_busy["result"]["deferred_handshake"], true);
    assert_eq!(join_busy["result"]["live_status"]["state"], "Run");
    assert_eq!(
        client_d.verified_connection().unwrap()["fields"]["network_host"],
        "198.51.100.99",
        "尚未校验 $32=1 前不提前覆盖旧 verified_connection 磁盘缓存"
    );
    let active_fields = client_d
        .active_default_connection_fields()
        .expect("柔和接入期间 active_default_connection_fields 必须返回当前已连接机器");
    assert_eq!(active_fields["network_host"], "127.0.0.1");
    assert_eq!(active_fields["network_telnet_port"], port);
    // 借出并归还持久句柄（safe-action status）不得弄丢 deferred_handshake 权威状态
    let (d_st_code, d_st_resp) = client_d.dispatch_json(
        "POST",
        "/api/safe-action",
        &serde_json::json!({
            "action": "status",
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": port,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(d_st_code, 200, "{d_st_resp}");
    let (_, d_info_mid) = client_d.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        d_info_mid["result"]["laser_live_status"]["deferred_handshake"], true,
        "借出归还连接后 deferred_handshake 必须保持为 true: {d_info_mid}"
    );
    assert!(
        sequential_cmds.lock().unwrap().is_empty(),
        "第 4 台设备在雕刻中途接入及 status 查询时不得发送 $$ / $CD / $I"
    );
    assert_eq!(active_clients.load(Ordering::Acquire), 4);

    // 4. 第 5 台 Wi-Fi 设备尝试连接（超出 FluidNC 4 路 Telnet 上限）：明确提示控制器连接数已满
    let client_limit = make_client();
    let (_, limit_resp) = client_limit.dispatch_json(
        "POST",
        "/api/connection/check",
        &check_payload,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(limit_resp["result"]["connected"], false, "{limit_resp}");
    assert_eq!(
        limit_resp["result"]["error_code"],
        laser_device::CONTROLLER_CONNECTION_LIMIT_CODE,
        "{limit_resp}"
    );
    assert!(
        limit_resp["result"]["summary"]
            .as_str()
            .unwrap_or("")
            .contains("控制器连接数已满"),
        "{limit_resp}"
    );

    // 5. 激光机雕刻结束回到 Idle：第 4 台设备自动在原长连接上补齐 $$ / $CD / $I 握手并记下固件行程
    *status_line.lock().unwrap() = "<Idle|MPos:0.000,0.000,0.000|FS:0,0>".to_owned();
    let defer_done_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        if let Some(verified) = client_d.verified_connection()
            && verified["fields"]["network_host"] == "127.0.0.1"
        {
            assert_eq!(verified["machine_limits"]["x_travel_mm"], 300.0);
            break;
        }
        assert!(
            std::time::Instant::now() < defer_done_deadline,
            "机器回到 Idle 后柔和接入设备未自动补齐完整握手"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    // 6. 主动断开第 4 台设备后释放槽位，刚才被拒的设备即可正常连入
    let (disc_code, _) = client_d.dispatch_json(
        "POST",
        "/api/connection/disconnect",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(disc_code, 200);
    let slot_free_deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while active_clients.load(Ordering::Acquire) >= 4 {
        assert!(std::time::Instant::now() < slot_free_deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (_, retry_ok) = client_limit.dispatch_json(
        "POST",
        "/api/connection/check",
        &check_payload,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(retry_ok["result"]["connected"], true, "{retry_ok}");

    // 7. 串口持久连接复用验证：首次连接只打开 1 次端口，后续后台 `?` 巡检、安全动作与急停全部复用同一句柄（零重复开串口防 CH340 DTR 复位）
    struct MockLiveSerialTransport {
        status: Arc<Mutex<String>>,
        inbox: Mutex<std::collections::VecDeque<String>>,
        realtime_log: Arc<Mutex<Vec<u8>>>,
    }
    impl laser_device::DeviceTransport for MockLiveSerialTransport {
        fn write_line(&self, line: &str) -> Result<(), String> {
            let mut q = self.inbox.lock().unwrap();
            match line.trim() {
                "$$" => {
                    q.push_back("$30=1000".to_owned());
                    q.push_back("$32=1".to_owned());
                    q.push_back("ok".to_owned());
                }
                "$CD" => q.push_back("error:3".to_owned()),
                "$I" => {
                    q.push_back("[VER:3.7 FluidNC v3.7.8:]".to_owned());
                    q.push_back("ok".to_owned());
                }
                "$X" => {
                    *self.status.lock().unwrap() =
                        "<Idle|MPos:14.000,7.500,0.000|FS:0,0>".to_owned();
                    q.push_back("ok".to_owned());
                }
                _ => q.push_back("ok".to_owned()),
            }
            Ok(())
        }
        fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
            self.realtime_log.lock().unwrap().push(command.byte());
            let mut q = self.inbox.lock().unwrap();
            match command {
                laser_device::RealtimeCommand::StatusQuery => {
                    q.push_back(self.status.lock().unwrap().clone());
                }
                laser_device::RealtimeCommand::EmergencyStop => {
                    *self.status.lock().unwrap() =
                        "<Alarm|MPos:14.000,7.500,0.000|FS:0,0>".to_owned();
                    q.push_back("Grbl 3.7 [FluidNC '$' for help]".to_owned());
                }
                _ => {}
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.read_line_timeout(std::time::Duration::from_millis(20))
        }
        fn read_line_timeout(
            &self,
            timeout: std::time::Duration,
        ) -> Result<Option<String>, String> {
            if let Some(line) = self.inbox.lock().unwrap().pop_front() {
                return Ok(Some(line));
            }
            // 刻意保留：模拟串口接收缓冲为空时的单次 10ms 读超时
            std::thread::sleep(timeout.min(std::time::Duration::from_millis(10)));
            Err("read timeout".to_owned())
        }
    }

    let serial_open_count = Arc::new(AtomicUsize::new(0));
    let serial_status = Arc::new(Mutex::new(
        "<Idle|MPos:0.000,0.000,0.000|FS:0,0>".to_owned(),
    ));
    let serial_realtime_log = Arc::new(Mutex::new(Vec::<u8>::new()));
    let open_counter = serial_open_count.clone();
    let serial_status_for_factory = serial_status.clone();
    let serial_rt_for_factory = serial_realtime_log.clone();
    let serial_ports = Arc::new(Mutex::new(vec!["COM3".to_owned()]));
    let serial_ports_lister = serial_ports.clone();
    let serial_client = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_serial_port_lister(Arc::new(move || {
        serial_ports_lister.lock().unwrap().clone()
    }))
    .with_persistent_transport_factory(Arc::new(move |_spec| {
        open_counter.fetch_add(1, Ordering::AcqRel);
        Ok(Box::new(MockLiveSerialTransport {
            status: serial_status_for_factory.clone(),
            inbox: Mutex::new(std::collections::VecDeque::new()),
            realtime_log: serial_rt_for_factory.clone(),
        }))
    }));
    let (_, serial_check) = serial_client.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "serial",
            "port": "COM3",
            "baudrate": 115200,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(serial_check["result"]["connected"], true, "{serial_check}");
    assert_eq!(serial_open_count.load(Ordering::Acquire), 1);
    // 语音 / MCP 的“检查连接”借用工作台串口长连接探测，探测成功后必须原样归还，不能关掉（r101）
    let (_, mcp_check) = serial_client.dispatch_json(
        "POST",
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "serial",
            "port": "COM3",
            "baudrate": 115200,
        }),
        laser_contracts::CallerContext::McpBridge,
    );
    assert_eq!(mcp_check["result"]["connected"], true, "{mcp_check}");
    assert!(
        serial_client.has_persistent_session(),
        "非工作台检查连接后工作台串口长连接必须仍在"
    );
    assert_eq!(serial_open_count.load(Ordering::Acquire), 1);

    *serial_status.lock().unwrap() = "<Run|MPos:12.000,6.500,0.000|FS:1200,750>".to_owned();
    let pres_serial =
        serial_client.check_connected_target_presence_with_retry(std::time::Duration::ZERO);
    assert_eq!(pres_serial["connected"], true);
    assert_eq!(pres_serial["live_status"]["state"], "Run");
    assert_eq!(pres_serial["live_status"]["spindle_speed"], 750.0);
    assert_eq!(
        serial_open_count.load(Ordering::Acquire),
        1,
        "串口后台状态同步必须复用已打开句柄，绝不重复打开串口"
    );

    let (st_code, st_resp) = serial_client.dispatch_json(
        "POST",
        "/api/safe-action",
        &serde_json::json!({
            "action": "status",
            "connection_mode": "serial",
            "port": "COM3",
            "baudrate": 115200,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_code, 200, "{st_resp}");
    assert_eq!(
        serial_open_count.load(Ordering::Acquire),
        1,
        "安全动作 status 应借用并归还持久串口句柄"
    );

    let (es_code, es_resp) = serial_client.dispatch_json(
        "POST",
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "serial",
            "port": "COM3",
            "baudrate": 115200,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(es_code, 200, "{es_resp}");
    assert_eq!(
        serial_open_count.load(Ordering::Acquire),
        1,
        "旁观串口按急停应直接借用已打开持久句柄写出 0x18，避免 Windows 串口独占冲突"
    );
    assert!(serial_realtime_log.lock().unwrap().contains(&0x18));
    assert!(
        serial_client.has_persistent_session(),
        "旁观串口独占急停后应保持未锁存的干净持久句柄，无需重开串口"
    );
    let (_, serial_info_after_estop) = serial_client.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        serial_info_after_estop["result"]["laser_live_status"]["state"], "Alarm",
        "旁观串口急停后实时状态必须立刻从 Run 刷新为 Alarm，不得卡在 Run 锁死界面: {serial_info_after_estop}"
    );
    let (unlock_code, unlock_resp) = serial_client.dispatch_json(
        "POST",
        "/api/safe-action",
        &serde_json::json!({
            "action": "unlock",
            "confirmed": true,
            "connection_mode": "serial",
            "port": "COM3",
            "baudrate": 115200,
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(unlock_code, 200, "{unlock_resp}");
    assert_eq!(
        serial_open_count.load(Ordering::Acquire),
        1,
        "旁观串口急停后紧跟 $X 解锁应继续复用同一句柄，全程只开过 1 次串口"
    );

    drop(client_a);
    drop(client_b);
    drop(client_c);
    drop(client_d);
    drop(client_limit);
    alive.store(false, Ordering::Release);
    let _ = srv_handle.join();
}

/// 复审 #2：先连 A 机、再用忙碌柔和接入（deferred）切到 B 机后，`verified_connection` 仍是 A 机的握手记录；
/// 未点名目标的请求不得把 A 机的固件行程 / 气泵能力套给 B 机（能力以当前连接固件读回为准，读不到按未知）。
#[test]
fn remembered_firmware_capabilities_ignore_stale_record_of_previous_machine() {
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_serial_port_lister(std::sync::Arc::new(Vec::new));
    let machine_a = laser_device::ConnectionSpec::Tcp {
        host: "10.0.0.31".into(),
        port: 23,
    };
    let machine_b = laser_device::ConnectionSpec::Tcp {
        host: "10.0.0.32".into(),
        port: 23,
    };
    service.set_laser_connected_spec(&machine_a);
    service.remember_verified_connection_with_capabilities(
        &machine_a,
        Some(&serde_json::json!({"x_travel_mm": 410.0, "y_travel_mm": 400.0})),
        Some(&serde_json::json!({"state": "present", "command": "M8"})),
    );
    let implicit = serde_json::Map::new();
    assert_eq!(
        service.remembered_firmware_work_area(&implicit),
        (Some(410.0), Some(400.0)),
        "A 机已连接时应取 A 机握手行程"
    );
    assert!(
        matches!(
            service.remembered_air_assist(&implicit),
            laser_contracts::AirAssistCapability::Present { .. }
        ),
        "A 机已连接时应取 A 机握手气泵能力"
    );

    // 柔和接入 B 机：不会改写 verified_connection（仍是 A 机记录）
    service.set_laser_connected_spec_with_deferred(&machine_b, true);
    assert_eq!(
        service.remembered_firmware_work_area(&implicit),
        (None, None),
        "当前连接是 B 机，不得沿用 A 机行程"
    );
    assert_eq!(
        service.remembered_air_assist(&implicit),
        laser_contracts::AirAssistCapability::Unknown,
        "当前连接是 B 机，不得沿用 A 机气泵能力"
    );
    assert_eq!(service.remembered_work_area(&implicit), (None, None));
    let generated = service.with_remembered_work_area(&implicit);
    assert!(
        generated
            .get("work_area_width_mm")
            .is_none_or(serde_json::Value::is_null),
        "不得把 A 机行程补进 B 机的生成请求: {generated:?}"
    );

    // 显式点名 A 机时记录仍然是 A 机自己的握手结果，照常可用
    let explicit_a = serde_json::json!({"network_host": "10.0.0.31", "network_telnet_port": 23});
    assert_eq!(
        service.remembered_firmware_work_area(explicit_a.as_object().unwrap()),
        (Some(410.0), Some(400.0))
    );
    // 显式点名 B 机与记录不符：不用 A 机记录
    let explicit_b = serde_json::json!({"network_host": "10.0.0.32", "network_telnet_port": 23});
    assert_eq!(
        service.remembered_firmware_work_area(explicit_b.as_object().unwrap()),
        (None, None)
    );
}

/// 复审 #3：FluidNC Telnet 槽位已满时新连接被立即挂断（未回任何 GRBL 输出）。
/// 这属于“暂时进不去”，presence 必须报忙碌未知而不是连续两次失败后误判掉线。
#[test]
fn presence_treats_telnet_slot_full_eof_as_busy_not_lost() {
    use std::io::Read;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let alive = Arc::new(AtomicBool::new(true));
    let alive_srv = alive.clone();
    let srv = std::thread::spawn(move || {
        while alive_srv.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // 读走客户端的 `?` 再关闭，避免未读数据触发 RST 干扰 EOF 判定
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(300)));
                    let mut byte = [0u8; 1];
                    let _ = stream.read(&mut byte);
                    drop(stream);
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
    });

    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    );
    let spec = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port,
    };
    service.set_laser_connected_spec(&spec);
    for round in 0..2 {
        let presence = service
            .check_connected_target_presence_with_retry(std::time::Duration::from_millis(10));
        assert_eq!(presence["lost"], false, "round {round}: {presence}");
        assert_eq!(presence["busy"], true, "round {round}: {presence}");
        assert!(presence["connected"].is_null(), "round {round}: {presence}");
        assert!(
            service.is_laser_connected(),
            "槽位已满不得清零 laser_connected (round {round})"
        );
    }
    alive.store(false, Ordering::Release);
    let _ = srv.join();
}

/// 传输层写 `?` 就失败（如串口句柄已失效），读不到任何字节。
struct BrokenWriteTransport;
impl laser_device::DeviceTransport for BrokenWriteTransport {
    fn write_line(&self, _line: &str) -> Result<(), String> {
        Err("broken pipe".into())
    }
    fn write_realtime(&self, _command: laser_device::RealtimeCommand) -> Result<(), String> {
        Err("broken pipe".into())
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
}

/// 复审：`store_persistent_session` / `recycle_clean_raw_transport` 通过连通检查后、取槽锁前若已完整执行过断开，
/// 不得把打开的会话停进槽里（持槽锁复核）。测试持有槽锁卡住两个写入者，再在其背后断开。
#[test]
fn persistent_session_not_parked_when_disconnect_races_before_slot_replace() {
    use std::sync::{Arc, Condvar, Mutex};

    struct PreLockSignalTransport {
        inner: laser_device::FakeGrbl,
        entered: Arc<(Mutex<bool>, Condvar)>,
    }
    impl laser_device::DeviceTransport for PreLockSignalTransport {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.inner.write_line(line)
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            self.inner.write_realtime(cmd)
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.inner.read_line()
        }
        fn is_estop_latched(&self) -> bool {
            let (lock, cvar) = &*self.entered;
            let mut flag = lock.lock().unwrap();
            *flag = true;
            cvar.notify_all();
            self.inner.is_estop_latched()
        }
    }
    let new_entered_gate = || Arc::new((Mutex::new(false), Condvar::new()));
    let wait_entered = |gate: &Arc<(Mutex<bool>, Condvar)>| {
        let (lock, cvar) = &**gate;
        let guard = lock.lock().unwrap();
        let (guard, _) = cvar
            .wait_timeout_while(guard, std::time::Duration::from_secs(5), |ready| !*ready)
            .unwrap();
        assert!(*guard, "写入线程未在时限内进入槽锁前置检查");
    };

    let spec = laser_device::ConnectionSpec::Serial {
        port: "COM7".into(),
        baud_rate: 115_200,
    };
    let target_key = crate::machine_profiles::connection_target_key(&spec);
    let canonical = spec.canonical_target_key();
    let make_session_with_gate =
        |entered: Arc<(Mutex<bool>, Condvar)>| crate::service::PersistentTargetSession {
            target_key: target_key.clone(),
            canonical_target: canonical.clone(),
            raw_transport: Arc::new(PreLockSignalTransport {
                inner: laser_device::FakeGrbl::new(Vec::<String>::new()),
                entered,
            }),
            deferred_handshake: false,
        };
    let disconnect_behind_the_back = |service: &ApiService| {
        // 等同 `set_laser_connected(false)` 的前半段（清标记与目标）；槽清理排在后面，会被被测写入者抢先
        *service.laser_connected_target.write().unwrap() = None;
        service
            .laser_connected
            .store(false, std::sync::atomic::Ordering::Release);
    };

    // store_persistent_session
    let service = Arc::new(ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    ));
    service.set_laser_connected_spec(&spec);
    let slot_guard = service.persistent_session.lock().unwrap();
    let entered = new_entered_gate();
    let worker = {
        let service = service.clone();
        let session = make_session_with_gate(entered.clone());
        std::thread::spawn(move || service.store_persistent_session(session))
    };
    wait_entered(&entered);
    // 刻意保留：等被测线程跨过 is_laser_connected 预检并阻塞在 persistent_session 槽锁上，防止预检早退假通过
    std::thread::sleep(std::time::Duration::from_millis(50));
    disconnect_behind_the_back(&service);
    drop(slot_guard);
    worker.join().unwrap();
    assert!(
        !service.has_persistent_session(),
        "store_persistent_session parked a session after disconnect"
    );

    // recycle_clean_raw_transport
    let service = Arc::new(ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    ));
    service.set_laser_connected_spec(&spec);
    let slot_guard = service.persistent_session.lock().unwrap();
    let open_mutex = crate::jobs::target_open_mutex(&service.target_open_locks, &canonical);
    let entered = new_entered_gate();
    let worker = {
        let service = service.clone();
        let spec = spec.clone();
        let entered = entered.clone();
        std::thread::spawn(move || {
            crate::service::recycle_clean_raw_transport(
                &service.persistent_session,
                &service.laser_connected,
                &service.laser_connected_target,
                &service.shutdown_requested,
                &service.active_jobs,
                &service.uncertain_jobs,
                &service.short_io_targets,
                &service.target_open_locks,
                &service.guardian_wake,
                &spec,
                Arc::new(PreLockSignalTransport {
                    inner: laser_device::FakeGrbl::new(Vec::<String>::new()),
                    entered,
                }),
            )
        })
    };
    wait_entered(&entered);
    // 用 Arc::strong_count 零加锁观测已克隆进入 target_open_mutex 分支（绝不能用 try_lock 与被测函数的 try_lock 互抢）
    let lock_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while Arc::strong_count(&open_mutex) < 3 {
        assert!(
            std::time::Instant::now() < lock_deadline,
            "recycle_clean_raw_transport 未在时限内获取 target_open_mutex"
        );
        std::thread::yield_now();
    }
    // 刻意保留：等被测线程跨过预检与 try_lock 复检并阻塞在 persistent_session 槽锁上，防止预检早退假通过
    std::thread::sleep(std::time::Duration::from_millis(50));
    disconnect_behind_the_back(&service);
    drop(slot_guard);
    worker.join().unwrap();
    assert!(
        !service.has_persistent_session(),
        "recycle_clean_raw_transport parked a session after disconnect"
    );

    // 对照：仍连接时两条路径都应正常停进槽
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    );
    service.set_laser_connected_spec(&spec);
    service.store_persistent_session(make_session_with_gate(new_entered_gate()));
    assert!(service.has_persistent_session());
}

/// 复审：发送 / 安全动作直接切到另一台目标并标记已连接时，槽里旧目标的长连接必须释放（不再占着旧串口），
/// 且新目标随后的干净句柄能停进槽；同一目标重复标记不得误关现有长连接。
#[test]
fn switching_connected_target_releases_previous_persistent_session() {
    use std::sync::Arc;

    let spec_a = laser_device::ConnectionSpec::Serial {
        port: "COM7".into(),
        baud_rate: 115_200,
    };
    let spec_b = laser_device::ConnectionSpec::Serial {
        port: "COM8".into(),
        baud_rate: 115_200,
    };
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    );
    service.set_laser_connected_spec(&spec_a);
    let raw_a: Arc<dyn laser_device::DeviceTransport> =
        Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
    let weak_a = Arc::downgrade(&raw_a);
    service.store_persistent_session(crate::service::PersistentTargetSession {
        target_key: crate::machine_profiles::connection_target_key(&spec_a),
        canonical_target: spec_a.canonical_target_key(),
        raw_transport: raw_a,
        deferred_handshake: false,
    });
    assert!(service.has_persistent_session());

    // 同一目标重复标记：长连接保留
    service.set_laser_connected_spec(&spec_a);
    assert!(service.has_persistent_session(), "同一目标不得释放长连接");
    assert!(weak_a.upgrade().is_some());

    // 切到 B：A 的长连接释放并关闭
    service.set_laser_connected_spec(&spec_b);
    assert!(
        !service.has_persistent_session(),
        "切换目标后旧目标长连接仍占着槽"
    );
    assert!(weak_a.upgrade().is_none(), "旧目标句柄未关闭，串口仍被占用");

    // B 的干净句柄可以停进槽
    crate::service::recycle_clean_raw_transport(
        &service.persistent_session,
        &service.laser_connected,
        &service.laser_connected_target,
        &service.shutdown_requested,
        &service.active_jobs,
        &service.uncertain_jobs,
        &service.short_io_targets,
        &service.target_open_locks,
        &service.guardian_wake,
        &spec_b,
        Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new())),
    );
    assert!(service.has_persistent_session(), "新目标句柄应能停进槽");
}

/// 复审：忙碌接入的机器回到空闲后补握手约需 2 秒；补完时连接目标已切到另一台，不得把上一台写进记住的连接。
#[test]
fn deferred_handshake_completion_after_target_switch_keeps_remembered_connection() {
    use std::sync::Arc;

    let spec_a = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 2471,
    };
    let spec_b = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 2472,
    };
    let key_a = crate::machine_profiles::connection_target_key(&spec_a);
    let key_b = crate::machine_profiles::connection_target_key(&spec_b);
    // `$$` 设置 + 终止 ok；`$CD` 与 `$I` 回 error:3（非 FluidNC，跳过）
    let session_a = || crate::service::PersistentTargetSession {
        target_key: key_a.clone(),
        canonical_target: spec_a.canonical_target_key(),
        raw_transport: Arc::new(laser_device::FakeGrbl::new(
            ["$32=1", "ok", "error:3", "error:3"].map(str::to_owned),
        )),
        deferred_handshake: true,
    };

    // 对照：仍连着 A，补握手通过后记住 A 并清掉待补握手标记
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    );
    service.set_laser_connected_spec_with_deferred(&spec_a, true);
    let mut session = session_a();
    assert!(
        service
            .finish_deferred_handshake_on_idle(&spec_a, &key_a, &mut session)
            .is_ok()
    );
    assert_eq!(
        service.verified_connection_target_key().as_deref(),
        Some(key_a.as_str())
    );
    assert!(!session.deferred_handshake);

    // 补握手期间已切到 B 并记住 B：A 的补握手结果不得覆盖
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    );
    service.set_laser_connected_spec(&spec_b);
    service.remember_verified_connection_with_capabilities(&spec_b, None, None);
    let mut session = session_a();
    assert_eq!(
        service.finish_deferred_handshake_on_idle(&spec_a, &key_a, &mut session),
        Ok(false),
        "已不是当前目标的句柄不应被当成可归还"
    );
    assert_eq!(
        service.verified_connection_target_key().as_deref(),
        Some(key_b.as_str()),
        "上一台机器的补握手覆盖了当前记住的连接"
    );
}

/// 复审：Wi-Fi 单次探活失败后的复核间隔必须等满，守护线程的频繁唤醒不能把它提前打断。
#[test]
fn tcp_presence_retry_waits_full_delay_despite_guardian_wakeups() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    // 绑定后立即释放：连接被拒，每轮探活都失败
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let service = Arc::new(ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    ));
    let spec = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port,
    };
    service.set_laser_connected_spec(&spec);
    let stop = Arc::new(AtomicBool::new(false));
    let waker = {
        let service = service.clone();
        let stop = stop.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                service.notify_background_guardian();
                // 刻意保留：每 5ms 高频唤醒守护线程，验证 400ms 探活复核间隔不会被提前打断
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        })
    };
    let delay = std::time::Duration::from_millis(400);
    let started = std::time::Instant::now();
    let presence = service.check_connected_target_presence_with_retry(delay);
    let elapsed = started.elapsed();
    stop.store(true, Ordering::Release);
    waker.join().unwrap();
    assert_eq!(presence["lost"], true, "{presence}");
    assert!(
        elapsed >= delay,
        "复核间隔被唤醒提前打断：只等了 {elapsed:?}（应至少 {delay:?}）"
    );
}

/// 复审：安全动作借用长连接后，动作成功但顺序信道脏（`$$` 还欠终止 `ok`）时不得把句柄归还长连接槽；
/// 信道干净时照常归还。
#[test]
fn safe_action_does_not_recycle_dirty_persistent_session() {
    use std::sync::Arc;

    let spec = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 2473,
    };
    let run = |script: &[&str]| {
        let service = ApiService::new(
            test_loopback_settings(),
            laser_contracts::builtin_material_library(),
        );
        service.set_laser_connected_spec(&spec);
        let fake = laser_device::FakeGrbl::new(script.iter().map(|s| (*s).to_owned()));
        service.store_persistent_session(crate::service::PersistentTargetSession {
            target_key: crate::machine_profiles::connection_target_key(&spec),
            canonical_target: spec.canonical_target_key(),
            raw_transport: Arc::new(fake.clone()),
            deferred_handshake: false,
        });
        assert!(service.has_persistent_session());
        let result = service.handle_safe_action(
            &laser_contracts::LaserSafeActionArgs {
                action: "laser_off".into(),
                confirmed: Some(true),
                connection_mode: Some("network".into()),
                host: Some("127.0.0.1".into()),
                telnet_port: Some(2473),
                ..Default::default()
            },
            &laser_contracts::CallerContext::Loopback,
        );
        (service, fake, result)
    };

    // `$$` 设置行后插入 ALARM:，`$$` 的终止 ok 晚到：关光成功，但信道脏，不归还
    let (service, fake, result) = run(&["$32=1", "ALARM:1", "ok", "ok", "ok"]);
    assert!(result.success, "{result:?}");
    assert_eq!(fake.lines(), vec!["$$", "M5", "S0"]);
    assert!(
        !service.has_persistent_session(),
        "脏信道句柄被归还长连接槽"
    );

    // ALARM: 先于 `$$` 设置行到达：`$$` 的输出与 ok 仍在后面，同样标脏、不归还（2026-12-11）
    let (service, fake, result) = run(&["ALARM:1", "$32=1", "ok", "ok", "ok"]);
    assert!(result.success, "{result:?}");
    assert_eq!(fake.lines(), vec!["$$", "M5", "S0"]);
    assert!(
        !service.has_persistent_session(),
        "ALARM 先到的握手句柄被归还长连接槽"
    );

    // 对照：握手收齐终止 ok，信道干净，照常归还
    let (service, fake, result) = run(&["$32=1", "ok", "ok", "ok"]);
    assert!(result.success, "{result:?}");
    assert_eq!(fake.lines(), vec!["$$", "M5", "S0"]);
    assert!(service.has_persistent_session(), "干净句柄应归还长连接槽");
}

/// 复审 #4：持久串口句柄探活读到 EOF / 写失败时，即使端口仍在枚举表里、或连接时未枚举，也必须判定掉线；
/// 正常应答则保持在线并把句柄放回。
#[test]
fn persistent_serial_presence_marks_eof_and_write_error_as_lost() {
    use std::sync::Arc;

    let spec = laser_device::ConnectionSpec::Serial {
        port: "COM7".into(),
        baud_rate: 115_200,
    };
    let target_key = crate::machine_profiles::connection_target_key(&spec);
    let canonical = spec.canonical_target_key();
    // 两种枚举情形：连接时未枚举到（不做拔线判定）与仍在枚举表里
    for listed in [false, true] {
        let make_service = || {
            ApiService::new(
                test_loopback_settings(),
                laser_contracts::builtin_material_library(),
            )
            .with_serial_port_lister(Arc::new(move || {
                if listed {
                    vec!["COM7".to_owned()]
                } else {
                    Vec::new()
                }
            }))
        };
        let session_with = |transport: Arc<dyn laser_device::DeviceTransport>| {
            crate::service::PersistentTargetSession {
                target_key: target_key.clone(),
                canonical_target: canonical.clone(),
                raw_transport: transport,
                deferred_handshake: false,
            }
        };

        // EOF：空 FakeGrbl 读不到任何字节
        let service = make_service();
        service.set_laser_connected_spec(&spec);
        service.store_persistent_session(session_with(Arc::new(laser_device::FakeGrbl::new(
            Vec::<String>::new(),
        ))));
        assert!(service.has_persistent_session());
        let presence =
            service.check_connected_target_presence_with_retry(std::time::Duration::ZERO);
        assert_eq!(
            presence["connected"], false,
            "listed={listed} eof: {presence}"
        );
        assert_eq!(presence["lost"], true, "listed={listed} eof: {presence}");
        assert!(!service.is_laser_connected(), "listed={listed} eof");
        assert!(!service.has_persistent_session());

        // 写失败
        let service = make_service();
        service.set_laser_connected_spec(&spec);
        service.store_persistent_session(session_with(Arc::new(BrokenWriteTransport)));
        let presence =
            service.check_connected_target_presence_with_retry(std::time::Duration::ZERO);
        assert_eq!(presence["lost"], true, "listed={listed} write: {presence}");
        assert!(
            presence["summary"]
                .as_str()
                .unwrap_or_default()
                .contains("写入失败"),
            "listed={listed} write: {presence}"
        );
        assert!(!service.is_laser_connected(), "listed={listed} write");

        // 对照：控制器正常回状态报告 → 保持在线并放回句柄
        let service = make_service();
        service.set_laser_connected_spec(&spec);
        service.store_persistent_session(session_with(Arc::new(laser_device::FakeGrbl::new([
            "<Idle|MPos:0.000,0.000,0.000|FS:0,0>".to_owned(),
        ]))));
        let presence =
            service.check_connected_target_presence_with_retry(std::time::Duration::ZERO);
        assert_eq!(
            presence["connected"], true,
            "listed={listed} ok: {presence}"
        );
        assert_eq!(presence["lost"], false, "listed={listed} ok: {presence}");
        assert!(service.has_persistent_session());
    }
}

#[test]
fn manual_framing_reconnect_refreshes_verified_capabilities_and_clears_deferred_handshake() {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct InteractiveFluidNcTransport {
        rx: Mutex<VecDeque<String>>,
    }
    impl laser_device::DeviceTransport for InteractiveFluidNcTransport {
        fn write_line(&self, line: &str) -> Result<(), String> {
            let mut q = self.rx.lock().unwrap();
            match line.trim() {
                "$$" => {
                    for s in [
                        "$10=3",
                        "$20=1",
                        "$30=1000",
                        "$32=1",
                        "$130=320.0",
                        "$131=220.0",
                        "ok",
                    ] {
                        q.push_back(s.to_owned());
                    }
                }
                "$CD" => {
                    for s in ["coolant:", "  flood_pin: gpio.22", "ok"] {
                        q.push_back(s.to_owned());
                    }
                }
                _ => q.push_back("ok".to_owned()),
            }
            Ok(())
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            if cmd == laser_device::RealtimeCommand::StatusQuery {
                self.rx
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0.000,0.000,0.000|Bf:15,128>".to_owned());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.rx
                .lock()
                .unwrap()
                .pop_front()
                .map(Some)
                .ok_or_else(|| "timeout".into())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let spec = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 2488,
    };

    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_transport_factory(Arc::new(move |_| {
        Ok(Box::new(InteractiveFluidNcTransport {
            rx: Mutex::new(VecDeque::new()),
        }) as Box<dyn laser_device::DeviceTransport>)
    }));

    // 先模拟此前忙碌接入残留 deferred_handshake=true，且此时未连通、无记住能力
    let target_key = crate::machine_profiles::connection_target_key(&spec);
    {
        let mut live = service.live_machine_status.write().unwrap();
        *live = Some(crate::service::LiveMachineStatus {
            target_key: target_key.clone(),
            mode: "network",
            report: laser_device::parse_status_report("<Idle|MPos:0.000,0.000,0.000|FS:0,0>")
                .unwrap(),
            updated_at_ms: 1,
            deferred_handshake: true,
        });
    }
    assert!(!service.is_laser_connected());
    assert!(service.verified_connection().is_none());

    // 桌面手动走边框真实完成 $$ + $CD 握手与预检：必须重新标记连接、刷新记住的行程与气泵能力，并清除 deferred_handshake
    let (st_frame, frame_res) = service.dispatch_json(
        "POST",
        "/api/device/framing",
        &serde_json::json!({
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 2488,
            "min_x": 0.0,
            "min_y": 0.0,
            "max_x": 40.0,
            "max_y": 30.0,
            "power": 0
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_frame, 200, "{frame_res}");
    assert_eq!(frame_res["success"], true, "{frame_res}");
    assert!(service.is_laser_connected());
    let live_after = service.live_machine_status.read().unwrap().clone().unwrap();
    assert!(
        !live_after.deferred_handshake,
        "完整握手通过后必须清除残留的 deferred_handshake"
    );
    let remembered = service
        .verified_connection()
        .expect("手动短作业真实握手后应持久化 verified_connection");
    assert_eq!(remembered["machine_limits"]["x_travel_mm"], 320.0);
    assert_eq!(remembered["machine_limits"]["y_travel_mm"], 220.0);
    assert_eq!(remembered["air_assist"]["state"], "present");
    assert_eq!(remembered["air_assist"]["command"], "M8");

    // 融合技术书 r106：走边框期间用户已切到另一台机器时，走边框照常完成，但不覆盖那台的连通态与记住的连接
    let other = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 2499,
    };
    let other_key = crate::machine_profiles::connection_target_key(&other);
    service.set_laser_connected_target(other_key.clone());
    service.remember_verified_connection(&other);
    let (st_again, again_res) = service.dispatch_json(
        "POST",
        "/api/device/framing",
        &serde_json::json!({
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 2488,
            "min_x": 0.0,
            "min_y": 0.0,
            "max_x": 40.0,
            "max_y": 30.0,
            "power": 0
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_again, 200, "{again_res}");
    assert_eq!(again_res["success"], true, "{again_res}");
    assert_eq!(
        service.laser_connected_target_key(),
        Some(other_key.clone())
    );
    assert_eq!(service.verified_connection_target_key(), Some(other_key));
}

/// 融合技术书 r108：测通信速度只发补长的 `G4` 停顿（不运动、不出光），结果按连接目标记下；图片位图预览在
/// 需要的每秒行数超过上限时给提示与建议速度、不改本次速度；客户端伪造的内部字段不起作用；只给界面的人手动用。
#[test]
fn link_check_measures_with_g4_only_and_raster_preview_warns_with_suggested_feed() {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct RecordingFluidNc {
        rx: Mutex<VecDeque<String>>,
        written: Arc<Mutex<Vec<String>>>,
    }
    impl laser_device::DeviceTransport for RecordingFluidNc {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.written.lock().unwrap().push(line.trim().to_owned());
            let mut q = self.rx.lock().unwrap();
            match line.trim() {
                "$$" => {
                    for s in ["$30=1000", "$32=1", "$130=300.0", "$131=200.0", "ok"] {
                        q.push_back(s.to_owned());
                    }
                }
                _ => q.push_back("ok".to_owned()),
            }
            Ok(())
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            if cmd == laser_device::RealtimeCommand::StatusQuery {
                self.rx
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0.000,0.000,0.000|Bf:15,128>".to_owned());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.rx
                .lock()
                .unwrap()
                .pop_front()
                .map(Some)
                .ok_or_else(|| "timeout".into())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    image::GrayImage::from_fn(200, 100, |x, _| image::Luma([(x * 255 / 199) as u8]))
        .save(gen_dir.join("ramp.png"))
        .unwrap();
    let written = Arc::new(Mutex::new(Vec::new()));
    let written_bg = written.clone();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_generated_root(gen_dir.clone())
    .with_preview_roots(vec![gen_dir.clone()])
    .with_transport_factory(Arc::new(move |_| {
        Ok(Box::new(RecordingFluidNc {
            rx: Mutex::new(VecDeque::new()),
            written: written_bg.clone(),
        }) as Box<dyn laser_device::DeviceTransport>)
    }));
    let connection = serde_json::json!({
        "connection_mode": "network", "network_host": "127.0.0.1", "network_telnet_port": 2488
    });
    let target = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 2488,
    }
    .describe();
    let with_connection = |extra: serde_json::Value| {
        let mut body = connection.clone();
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        body
    };
    let preview = |extra: serde_json::Value| {
        let mut body = serde_json::json!({
            "action": "preview", "source_type": "image", "image_file": "ramp.png",
            "material": "椴木", "thickness_mm": 3,
            "manual_params": {"power_percent": 60, "feed_rate": 3000, "passes": 1}
        });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        post_json(&service, "/api/workflow", &body)
    };

    // 没测过：没有提示；客户端伪造的内部字段被丢弃
    let spoofed = preview(with_connection(
        serde_json::json!({"_link_lines_per_sec": 1}),
    ));
    assert_eq!(spoofed["success"], true, "{spoofed}");
    assert!(
        spoofed["result"]["artifacts"]
            .get("link_feed_limit")
            .is_none(),
        "{spoofed}"
    );

    // 必须确认；语音来访不能用
    let (st, res) = service.dispatch_json(
        "POST",
        "/api/device/link-check",
        &with_connection(serde_json::json!({})),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 400, "{res}");
    assert_eq!(res["detail"]["error_code"], "confirmation_required");
    assert!(written.lock().unwrap().is_empty(), "未确认不得打开设备");
    let (st, res) = service.dispatch_json(
        "POST",
        "/api/device/link-check",
        &with_connection(serde_json::json!({"confirmed": true})),
        laser_contracts::CallerContext::Voice {
            device_id: "dev-1".into(),
            session_id: "s-1".into(),
        },
    );
    assert_eq!(st, 403, "{res}");
    assert!(written.lock().unwrap().is_empty(), "语音来访不得打开设备");

    // 测一次：除握手查询外只发 300 行 G4 P0，没有任何运动或出光指令
    let (st, res) = service.dispatch_json(
        "POST",
        "/api/device/link-check",
        &with_connection(serde_json::json!({"confirmed": true})),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{res}");
    let result = &res["result"];
    assert_eq!(result["probe_lines"], 300);
    assert_eq!(result["target"], target.as_str());
    assert!(result["lines_per_sec"].as_f64().unwrap() > 0.0, "{result}");
    assert!(
        result.get("serial_lines_limit").is_none(),
        "网络连接没有串口字节上限"
    );
    let sent = written.lock().unwrap().clone();
    // 300 行补长的测试行；另有发送线程结束时自己补的一行 G4 P0 同步
    let probe = crate::link_capacity::PROBE_LINE;
    assert_eq!(sent.iter().filter(|l| *l == probe).count(), 300, "{sent:?}");
    assert!(
        sent.iter()
            .all(|l| l == probe || l == "G4 P0" || l.starts_with('$')),
        "只允许握手查询与停顿指令：{sent:?}"
    );
    let status = service.link_capacity_status();
    assert_eq!(status["targets"][0]["target"], target.as_str(), "{status}");

    // 把记下的上限改成很小的值：同一台机器的位图预览给提示与建议速度，本次速度不变
    update_runtime_settings(Some(temp.path()), |settings| {
        crate::link_capacity::record(
            settings,
            &target,
            serde_json::json!({"lines_per_sec": 20.0, "measured_at": 1}),
        )
    })
    .unwrap();
    service.invalidate_runtime_settings_cache();
    let warned = preview(connection.clone());
    assert_eq!(warned["success"], true, "{warned}");
    let artifacts = &warned["result"]["artifacts"];
    let limit = &artifacts["link_feed_limit"];
    let suggested = limit["suggested_feed_rate"].as_f64().unwrap();
    assert!((100.0..3000.0).contains(&suggested), "{limit}");
    assert_eq!(limit["link_lines_per_sec"], 20.0);
    assert_eq!(
        artifacts["actual_params"]["feed_rate"], 3000.0,
        "不得改动本次速度"
    );
    let warnings = artifacts["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("走走停停")),
        "{warnings:?}"
    );
    // 矢量描边不受影响
    let outline = preview(with_connection(
        serde_json::json!({"engraving_mode": "outline"}),
    ));
    assert_eq!(outline["success"], true, "{outline}");
    assert!(
        outline["result"]["artifacts"]
            .get("link_feed_limit")
            .is_none()
    );
}

#[test]
fn machine_registry_merges_ip_and_serial_preserves_link_capacity_and_reassigns_address() {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct IdentityGrbl {
        rx: Mutex<VecDeque<String>>,
        machine_name: String,
    }
    impl laser_device::DeviceTransport for IdentityGrbl {
        fn write_line(&self, line: &str) -> Result<(), String> {
            let mut q = self.rx.lock().unwrap();
            match line.trim() {
                "$$" => {
                    for s in ["$30=1000", "$32=1", "$130=300.0", "$131=200.0", "ok"] {
                        q.push_back(s.to_owned());
                    }
                }
                "$CD" => {
                    for s in ["axes:", "  x:", "    max_travel_mm: 300", "ok"] {
                        q.push_back(s.to_owned());
                    }
                }
                "$I" => {
                    q.push_back("[VER:4.1 FluidNC v4.1.1 (esp32-wifi) :bench]".to_owned());
                    if !self.machine_name.is_empty() {
                        q.push_back(format!("[MSG:Machine: {}]", self.machine_name));
                    }
                    q.push_back("ok".to_owned());
                }
                _ => q.push_back("ok".to_owned()),
            }
            Ok(())
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            if cmd == laser_device::RealtimeCommand::StatusQuery {
                self.rx
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0.000,0.000,0.000|Bf:15,128>".to_owned());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.rx
                .lock()
                .unwrap()
                .pop_front()
                .map(Some)
                .ok_or_else(|| "timeout".into())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    image::GrayImage::from_fn(200, 100, |x, _| image::Luma([(x * 255 / 199) as u8]))
        .save(gen_dir.join("ramp.png"))
        .unwrap();

    // 按当前测试阶段返回不同机器名，模拟换 IP、换串口与地址易主
    let name_by_target: Arc<Mutex<std::collections::HashMap<String, String>>> =
        Arc::new(Mutex::new(std::collections::HashMap::from([
            ("127.0.0.1:2491".to_owned(), "Bench-3020".to_owned()),
            ("127.0.0.1:2492".to_owned(), "  bench-3020  ".to_owned()),
            ("COM9@115200".to_owned(), "Bench-3020".to_owned()),
        ])));
    let names_factory = name_by_target.clone();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_generated_root(gen_dir.clone())
    .with_preview_roots(vec![gen_dir.clone()])
    .with_persistent_transport_factory(Arc::new(move |spec| {
        let name = names_factory
            .lock()
            .unwrap()
            .get(&spec.describe())
            .cloned()
            .unwrap_or_default();
        Ok(Box::new(IdentityGrbl {
            rx: Mutex::new(VecDeque::new()),
            machine_name: name,
        }) as Box<dyn laser_device::DeviceTransport>)
    }));

    let check = |body: serde_json::Value| {
        service.dispatch_json(
            "POST",
            "/api/connection/check",
            &body,
            laser_contracts::CallerContext::Desktop,
        )
    };
    let preview = |extra: serde_json::Value| {
        let mut body = serde_json::json!({
            "action": "preview", "source_type": "image", "image_file": "ramp.png",
            "material": "椴木", "thickness_mm": 3,
            "manual_params": {"power_percent": 60, "feed_rate": 3000, "passes": 1}
        });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        post_json(&service, "/api/workflow", &body)
    };

    // 1. 旧 IP 握手登记
    let old_net = serde_json::json!({
        "connection_mode": "network", "network_host": "127.0.0.1", "network_telnet_port": 2491
    });
    let (st, res1) = check(old_net.clone());
    assert_eq!(st, 200, "{res1}");
    assert_eq!(res1["result"]["connected"], true, "{res1}");
    let machine_id = res1["result"]["machine"]["id"]
        .as_str()
        .expect("machine.id")
        .to_owned();
    assert_eq!(res1["result"]["machine"]["display_name"], "Bench-3020");
    assert_eq!(res1["result"]["machine"]["kind"], "network");
    assert_eq!(
        service.machine_for_target("127.0.0.1:2491"),
        Some((machine_id.clone(), "network".to_owned()))
    );

    // 2. 在旧 IP 上测通信速度并记下一条较低上限（20 行/秒），便于预览稳定触发提示
    let (st, lc_res) = service.dispatch_json(
        "POST",
        "/api/device/link-check",
        &serde_json::json!({
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 2491
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{lc_res}");
    assert_eq!(lc_res["result"]["machine"]["id"], machine_id);
    assert_eq!(lc_res["result"]["history"].as_array().unwrap().len(), 1);
    update_runtime_settings(Some(temp.path()), |settings| {
        crate::link_capacity::record(
            settings,
            "127.0.0.1:2491",
            serde_json::json!({"lines_per_sec": 20.0, "measured_at": 100}),
        );
    })
    .unwrap();
    service.invalidate_runtime_settings_cache();

    // 3. 同一台机器换新 IP 握手：归并到同一个 machine_id
    let new_net = serde_json::json!({
        "connection_mode": "network", "network_host": "127.0.0.1", "network_telnet_port": 2492
    });
    let (st, res2) = check(new_net.clone());
    assert_eq!(st, 200, "{res2}");
    assert_eq!(res2["result"]["machine"]["id"], machine_id);
    assert_eq!(res2["result"]["machine"]["kind"], "network");

    // 新 IP 没有重测通信速度，但生成预览仍按同一台机器 network 拿到 20 行/秒上限
    let warned = preview(new_net.clone());
    assert_eq!(warned["success"], true, "{warned}");
    assert_eq!(
        warned["result"]["artifacts"]["link_feed_limit"]["link_lines_per_sec"],
        20.0
    );
    // GET /api/device/link-check 对新 IP 也带 machine 与 2 条历史
    let (st, lc_status) = service.dispatch_json(
        "GET",
        "/api/device/link-check",
        &serde_json::Value::Null,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{lc_status}");
    let new_net_entry = lc_status["result"]["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["target"] == "127.0.0.1:2492")
        .expect("new ip entry in GET /api/device/link-check");
    assert_eq!(new_net_entry["machine"]["id"], machine_id);
    assert_eq!(new_net_entry["machine"]["display_name"], "Bench-3020");
    assert_eq!(new_net_entry["history"].as_array().unwrap().len(), 2);

    // 4. 同一台机器改用 USB 串口握手：归并到同一 machine_id，但通信速度独立、不混用网络上限
    let usb = serde_json::json!({
        "connection_mode": "serial", "port": "COM9", "baudrate": 115200
    });
    let (st, res3) = check(usb.clone());
    assert_eq!(st, 200, "{res3}");
    assert_eq!(res3["result"]["machine"]["id"], machine_id);
    assert_eq!(res3["result"]["machine"]["kind"], "serial");
    let usb_preview_before = preview(usb.clone());
    assert!(
        usb_preview_before["result"]["artifacts"]
            .get("link_feed_limit")
            .is_none(),
        "串口尚未测速，不得借用网络通信上限：{usb_preview_before}"
    );
    update_runtime_settings(Some(temp.path()), |settings| {
        crate::link_capacity::record(
            settings,
            "COM9@115200",
            serde_json::json!({"lines_per_sec": 18.0, "measured_at": 200}),
        );
    })
    .unwrap();
    service.invalidate_runtime_settings_cache();
    let usb_preview_after = preview(usb);
    assert_eq!(
        usb_preview_after["result"]["artifacts"]["link_feed_limit"]["link_lines_per_sec"],
        18.0
    );
    let net_preview_still = preview(new_net);
    assert_eq!(
        net_preview_still["result"]["artifacts"]["link_feed_limit"]["link_lines_per_sec"],
        20.0
    );

    // 5. 旧 IP 易主给另一台机器 Bench-4040：新建机器并把旧 IP 从 Bench-3020 移除
    name_by_target
        .lock()
        .unwrap()
        .insert("127.0.0.1:2491".to_owned(), "Bench-4040".to_owned());
    let (st, res4) = check(old_net);
    assert_eq!(st, 200, "{res4}");
    let other_id = res4["result"]["machine"]["id"]
        .as_str()
        .expect("other machine id")
        .to_owned();
    assert_ne!(other_id, machine_id);
    assert_eq!(res4["result"]["machine"]["display_name"], "Bench-4040");

    // GET /api/machines 列出两台机器且旧 IP 已从 Bench-3020 移到 Bench-4040
    let (st, list) = service.dispatch_json(
        "GET",
        "/api/machines",
        &serde_json::Value::Null,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{list}");
    let machines = list["result"]["machines"].as_array().unwrap();
    assert_eq!(machines.len(), 2, "{list}");
    let m_a = machines.iter().find(|m| m["id"] == machine_id).unwrap();
    let m_b = machines.iter().find(|m| m["id"] == other_id).unwrap();
    assert!(
        !m_a["addresses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["target"] == "127.0.0.1:2491"),
        "{m_a}"
    );
    assert!(
        m_b["addresses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["target"] == "127.0.0.1:2491"),
        "{m_b}"
    );
}

#[test]
fn active_laser_serial_port_covers_deferred_handshake_inflight_jobs_and_explicit_disconnect() {
    let temp = tempfile::tempdir().unwrap();
    let busy_serial_port = "/dev/cu.usbserial-BUSY";
    let idle_serial_port = "/dev/cu.usbserial-IDLE";
    let busy_spec = laser_device::ConnectionSpec::Serial {
        port: busy_serial_port.into(),
        baud_rate: 115200,
    };
    let idle_spec = laser_device::ConnectionSpec::Serial {
        port: idle_serial_port.into(),
        baud_rate: 115200,
    };

    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf());

    // 先写入一个历史 Wi-Fi verified_connection，验证柔和接入串口不会被旧 Wi-Fi 记录掩盖
    service.remember_verified_connection(&laser_device::ConnectionSpec::Tcp {
        host: "10.0.0.9".into(),
        port: 23,
    });
    assert!(
        service.active_laser_serial_ports().is_empty(),
        "未连接且无在途任务时不应报告占用串口"
    );

    // 1. 忙碌柔和接入（deferred_handshake=true）串口激光机：不在 verified_connection 中，但必须返回真实占用串口
    service.set_laser_connected_spec_with_deferred(&busy_spec, true);
    assert_eq!(
        service.active_laser_serial_ports(),
        std::collections::BTreeSet::from([busy_serial_port.to_owned()]),
        "忙碌柔和接入的串口激光机必须被保护，不能放行 espflash 探测"
    );

    // 2. 正常串口握手写进 verified_connection 后，主动断开（无在途任务）必须立即解除串口保护
    service.set_laser_connected_spec(&idle_spec);
    service.remember_verified_connection(&idle_spec);
    assert_eq!(
        service.active_laser_serial_ports(),
        std::collections::BTreeSet::from([idle_serial_port.to_owned()])
    );

    let (st_disc, res_disc) = service.dispatch_json(
        "POST",
        "/api/connection/disconnect",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_disc, 200, "{res_disc}");
    assert!(
        service.verified_connection().is_some(),
        "断开后历史 verified_connection 仍保留"
    );
    assert!(
        service.active_laser_serial_ports().is_empty(),
        "主动断开且无在途任务后，历史 verified_connection 串口不得再被误拦"
    );

    // 3. 即使已断开（laser_connected=false），只要存在串口在途任务（active_jobs）或待确认停机任务（uncertain_jobs），仍必须保护该串口
    let active_spec = laser_device::ConnectionSpec::Serial {
        port: "/dev/cu.usbserial-ACTIVE".into(),
        baud_rate: 115200,
    };
    let fake_transport: std::sync::Arc<dyn laser_device::DeviceTransport> =
        std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
    let active_job = std::sync::Arc::new(ActiveJob {
        workflow_id: "wf-active-serial".into(),
        mode: "serial",
        target: active_spec.canonical_target_key(),
        cancel: laser_device::CancellationToken::default(),
        progress: std::sync::Arc::new(laser_device::JobProgress::default()),
        transport: fake_transport.clone(),
        started_at: std::time::Instant::now(),
        spec: Some(active_spec),
    });
    service
        .active_jobs
        .lock()
        .unwrap()
        .insert("wf-active-serial".into(), active_job);
    assert_eq!(
        service.active_laser_serial_ports(),
        std::collections::BTreeSet::from(["/dev/cu.usbserial-ACTIVE".to_owned()]),
        "存在在途串口作业时必须保护该串口"
    );
    service.active_jobs.lock().unwrap().clear();

    let uncertain_spec = laser_device::ConnectionSpec::Serial {
        port: "/dev/cu.usbserial-UNCERTAIN".into(),
        baud_rate: 115200,
    };
    let active_for_uncertain = std::sync::Arc::new(ActiveJob {
        workflow_id: "wf-uncertain-serial".into(),
        mode: "serial",
        target: uncertain_spec.canonical_target_key(),
        cancel: laser_device::CancellationToken::default(),
        progress: std::sync::Arc::new(laser_device::JobProgress::default()),
        transport: fake_transport,
        started_at: std::time::Instant::now(),
        spec: Some(uncertain_spec.clone()),
    });
    service.uncertain_jobs.lock().unwrap().insert(
        "wf-uncertain-serial".into(),
        UncertainJob::from_active(&active_for_uncertain, Some(uncertain_spec)),
    );
    assert_eq!(
        service.active_laser_serial_ports(),
        std::collections::BTreeSet::from(["/dev/cu.usbserial-UNCERTAIN".to_owned()]),
        "存在待确认停机串口任务时必须保护该串口"
    );
    service.uncertain_jobs.lock().unwrap().clear();
    assert!(service.active_laser_serial_ports().is_empty());

    // 4. 连着 Wi-Fi 激光机且无串口在途任务时，即使历史 verified_connection 是串口也必须返回空集合
    service.set_laser_connected_spec(&laser_device::ConnectionSpec::Tcp {
        host: "10.0.0.10".into(),
        port: 23,
    });
    assert!(
        service.active_laser_serial_ports().is_empty(),
        "当前连接的是 Wi-Fi 激光机时不应封锁历史串口"
    );
}

#[test]
fn f14_active_laser_serial_ports_collects_all_occupied_ports() {
    let temp = tempfile::tempdir().unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf());

    // 1. 待确认停机任务占串口 A
    let uncertain_spec = laser_device::ConnectionSpec::Serial {
        port: "/dev/cu.usbserial-LASER-A".into(),
        baud_rate: 115200,
    };
    let fake_transport: std::sync::Arc<dyn laser_device::DeviceTransport> =
        std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
    let active_for_uncertain = std::sync::Arc::new(ActiveJob {
        workflow_id: "wf-uncertain-a".into(),
        mode: "serial",
        target: uncertain_spec.canonical_target_key(),
        cancel: laser_device::CancellationToken::default(),
        progress: std::sync::Arc::new(laser_device::JobProgress::default()),
        transport: fake_transport,
        started_at: std::time::Instant::now(),
        spec: Some(uncertain_spec.clone()),
    });
    service.uncertain_jobs.lock().unwrap().insert(
        "wf-uncertain-a".into(),
        UncertainJob::from_active(&active_for_uncertain, Some(uncertain_spec)),
    );

    // 2. 短 I/O 占串口 B
    let short_spec = laser_device::ConnectionSpec::Serial {
        port: "/dev/cu.usbserial-LASER-B".into(),
        baud_rate: 115200,
    };
    service.short_io_targets.lock().unwrap().insert(
        short_spec.describe(),
        ShortIoEntry {
            id: 1,
            transport: std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new())),
            estop_written_at: std::sync::Arc::new(std::sync::Mutex::new(None)),
        },
    );

    // 3. 当前已连接激光占串口 C
    service.set_laser_connected_spec(&laser_device::ConnectionSpec::Serial {
        port: "/dev/cu.usbserial-LASER-C".into(),
        baud_rate: 115200,
    });

    let occupied = service.active_laser_serial_ports();
    assert_eq!(
        occupied,
        std::collections::BTreeSet::from([
            "/dev/cu.usbserial-LASER-A".to_owned(),
            "/dev/cu.usbserial-LASER-B".to_owned(),
            "/dev/cu.usbserial-LASER-C".to_owned(),
        ]),
        "必须同时收集全部占用串口，不能命中最前面一条就提前返回漏掉其余串口"
    );
}

#[test]
fn send_and_short_job_handshakes_register_machine_without_blocking_on_identity_failure() {
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex};

    struct HandshakeIdentityGrbl {
        rx: Mutex<VecDeque<String>>,
        /// `Some(name)` 时 `$I` 返回该机器名，`None` 时模拟旧固件返回 `error:3`。
        machine_name: Option<String>,
    }
    impl laser_device::DeviceTransport for HandshakeIdentityGrbl {
        fn write_line(&self, line: &str) -> Result<(), String> {
            let mut q = self.rx.lock().unwrap();
            match line.trim() {
                "$$" => {
                    for s in ["$30=1000", "$32=1", "$130=300.0", "$131=200.0", "ok"] {
                        q.push_back(s.to_owned());
                    }
                }
                "$CD" => {
                    for s in ["axes:", "  x:", "    max_travel_mm: 300", "ok"] {
                        q.push_back(s.to_owned());
                    }
                }
                "$I" => match &self.machine_name {
                    Some(name) => {
                        q.push_back("[VER:4.1 FluidNC v4.1.1 (esp32-wifi) :bench]".to_owned());
                        q.push_back(format!("[MSG:Machine: {name}]"));
                        q.push_back("ok".to_owned());
                    }
                    None => q.push_back("error:3".to_owned()),
                },
                _ => q.push_back("ok".to_owned()),
            }
            Ok(())
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            if cmd == laser_device::RealtimeCommand::StatusQuery {
                self.rx
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0.000,0.000,0.000|Bf:15,128>".to_owned());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(self.rx.lock().unwrap().pop_front())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let gcode_file = gen_dir.join("send_handshake_test.gcode");
    std::fs::write(
        &gcode_file,
        "G21\nG90\nG0 X10 Y10\nG1 X20 F1200 S200\nM5 S0\nM2\n",
    )
    .unwrap();
    let target_identities: Arc<HashMap<String, Option<String>>> = Arc::new(HashMap::from([
        (
            "127.0.0.1:2501".to_owned(),
            Some("SendOnly-Laser".to_owned()),
        ),
        (
            "127.0.0.1:2502".to_owned(),
            Some("FrameOnly-Laser".to_owned()),
        ),
        ("127.0.0.1:2503".to_owned(), None),
    ]));
    let factory_map = target_identities.clone();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_generated_root(gen_dir.clone())
    .with_preview_roots(vec![gen_dir])
    .with_transport_factory(Arc::new(move |spec| {
        let machine_name = factory_map.get(&spec.describe()).cloned().flatten();
        Ok(Box::new(HandshakeIdentityGrbl {
            rx: Mutex::new(VecDeque::new()),
            machine_name,
        }) as Box<dyn laser_device::DeviceTransport>)
    }));

    // 1. 从未调用 /api/connection/check，直接经发送路径握手完成作业 -> 登记进机器名册
    let preview = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "gcode",
            "gcode_file": gcode_file.to_string_lossy()
        }),
    );
    assert_eq!(preview["success"], true, "{preview}");
    let wf_id = preview["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let send_res = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 2501
        }),
    );
    assert_eq!(send_res["success"], true, "{send_res}");
    let done = wait_for_status(&service, &wf_id, "completed");
    assert_eq!(done["result"]["status"], "completed", "{done}");

    // 2. 从未调用 /api/connection/check，直接经短作业（走边框）握手完成 -> 登记进机器名册
    let framing_res = post_json(
        &service,
        "/api/device/framing",
        &serde_json::json!({
            "min_x": 0,
            "min_y": 0,
            "max_x": 20,
            "max_y": 20,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 2502
        }),
    );
    assert_eq!(framing_res["success"], true, "{framing_res}");

    // 3. $I 返回 error:3（无法读取固件身份）时，不得阻断发送或短作业
    let preview_no_id = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "gcode",
            "gcode_file": gcode_file.to_string_lossy()
        }),
    );
    assert_eq!(preview_no_id["success"], true, "{preview_no_id}");
    let wf_no_id = preview_no_id["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let send_no_id = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_no_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 2503
        }),
    );
    assert_eq!(send_no_id["success"], true, "{send_no_id}");
    let done_no_id = wait_for_status(&service, &wf_no_id, "completed");
    assert_eq!(done_no_id["result"]["status"], "completed", "{done_no_id}");

    let no_id_framing = post_json(
        &service,
        "/api/device/framing",
        &serde_json::json!({
            "min_x": 0,
            "min_y": 0,
            "max_x": 15,
            "max_y": 15,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 2503
        }),
    );
    assert_eq!(no_id_framing["success"], true, "{no_id_framing}");

    let (st, machines) = service.dispatch_json(
        "GET",
        "/api/machines",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{machines}");
    let list = machines["result"]["machines"].as_array().unwrap();
    let find_by_addr = |addr: &str| {
        list.iter().find(|m| {
            m["addresses"]
                .as_array()
                .is_some_and(|a| a.iter().any(|item| item["target"] == addr))
        })
    };
    let send_machine = find_by_addr("127.0.0.1:2501")
        .unwrap_or_else(|| panic!("仅经发送握手的机器应登记到 GET /api/machines: {machines}"));
    assert_eq!(send_machine["display_name"], "SendOnly-Laser");
    let frame_machine = find_by_addr("127.0.0.1:2502")
        .unwrap_or_else(|| panic!("仅经短作业握手的机器应登记到 GET /api/machines: {machines}"));
    assert_eq!(frame_machine["display_name"], "FrameOnly-Laser");
    assert!(
        find_by_addr("127.0.0.1:2503").is_none(),
        "未返回固件身份的旧固件不应写入空记录: {machines}"
    );
}

#[test]
fn preflight_identity_timeout_half_read_and_timing_fail_cleanly_without_estop() {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    enum IdMode {
        SilentTimeout,
        HalfReadNoOk(String),
        Valid(String),
    }

    struct ConfigurableIdGrbl {
        rx: Mutex<VecDeque<String>>,
        mode: IdMode,
        estop_count: Arc<AtomicUsize>,
        id_query_count: Arc<AtomicUsize>,
    }

    impl laser_device::DeviceTransport for ConfigurableIdGrbl {
        fn write_line(&self, line: &str) -> Result<(), String> {
            let mut q = self.rx.lock().unwrap();
            match line.trim() {
                "$$" => {
                    for s in ["$30=1000", "$32=1", "$130=300.0", "$131=200.0", "ok"] {
                        q.push_back(s.to_owned());
                    }
                }
                "$CD" => {
                    for s in ["axes:", "  x:", "    max_travel_mm: 300", "ok"] {
                        q.push_back(s.to_owned());
                    }
                }
                "$I" => {
                    self.id_query_count.fetch_add(1, Ordering::SeqCst);
                    match &self.mode {
                        IdMode::SilentTimeout => {}
                        IdMode::HalfReadNoOk(name) => {
                            q.push_back("[VER:4.1 FluidNC v4.1.1 (esp32-wifi) :bench]".to_owned());
                            q.push_back(format!("[MSG:Machine: {name}]"));
                            // 故意不给 ok，制造返回半截后信道脏
                        }
                        IdMode::Valid(name) => {
                            q.push_back("[VER:4.1 FluidNC v4.1.1 (esp32-wifi) :bench]".to_owned());
                            q.push_back(format!("[MSG:Machine: {name}]"));
                            q.push_back("ok".to_owned());
                        }
                    }
                }
                _ => q.push_back("ok".to_owned()),
            }
            Ok(())
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            if cmd == laser_device::RealtimeCommand::EmergencyStop {
                self.estop_count.fetch_add(1, Ordering::SeqCst);
            } else if cmd == laser_device::RealtimeCommand::StatusQuery {
                self.rx
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0.000,0.000,0.000|Bf:15,128>".to_owned());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            if let Some(line) = self.rx.lock().unwrap().pop_front() {
                return Ok(Some(line));
            }
            // 刻意保留：模拟 `$I` 静默无应答或半截响应时的单次 15ms 读超时
            std::thread::sleep(std::time::Duration::from_millis(15));
            Err("read timeout".into())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let gcode_file = gen_dir.join("preflight_id_test.gcode");
    std::fs::write(
        &gcode_file,
        "G21\nG90\nG0 X10 Y10\nG1 X20 F1200 S200\nM5 S0\nM2\n",
    )
    .unwrap();

    let mode_slot: Arc<Mutex<IdMode>> = Arc::new(Mutex::new(IdMode::SilentTimeout));
    let estop_count = Arc::new(AtomicUsize::new(0));
    let id_query_count = Arc::new(AtomicUsize::new(0));
    let mode_for_factory = mode_slot.clone();
    let estop_for_factory = estop_count.clone();
    let id_count_for_factory = id_query_count.clone();

    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_generated_root(gen_dir.clone())
    .with_preview_roots(vec![gen_dir])
    .with_transport_factory(Arc::new(move |_spec| {
        Ok(Box::new(ConfigurableIdGrbl {
            rx: Mutex::new(VecDeque::new()),
            mode: mode_for_factory.lock().unwrap().clone(),
            estop_count: estop_for_factory.clone(),
            id_query_count: id_count_for_factory.clone(),
        }) as Box<dyn laser_device::DeviceTransport>)
    }));

    // 1. 发送路径：$I 无应答超时 & 返回半截信道脏 -> 预检干净失败，不打 0x18、不置 failed、不进 uncertain_jobs
    for (case_label, case_mode, port) in [
        ("silent_timeout", IdMode::SilentTimeout, 2511u16),
        (
            "half_read_dirty",
            IdMode::HalfReadNoOk("Half-Laser".to_owned()),
            2512u16,
        ),
    ] {
        *mode_slot.lock().unwrap() = case_mode;
        estop_count.store(0, Ordering::SeqCst);

        let preview = post_json(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "preview",
                "source_type": "gcode",
                "gcode_file": gcode_file.to_string_lossy()
            }),
        );
        let wf_id = preview["result"]["workflow_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let (st, send_res) = service.dispatch_json(
            "POST",
            "/api/workflow",
            &serde_json::json!({
                "action": "confirm_send",
                "workflow_id": wf_id,
                "confirmed": true,
                "connection_mode": "network",
                "network_host": "127.0.0.1",
                "network_telnet_port": port
            }),
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(st, 400, "{case_label}: 应在预检里失败: {send_res}");
        assert_eq!(
            send_res["detail"]["error_code"], "device_not_ready",
            "{case_label}: {send_res}"
        );
        assert!(
            send_res["result"]
                .as_str()
                .unwrap_or_default()
                .contains("读取机器身份没有应答，请重新连接设备后再试"),
            "{case_label}: {send_res}"
        );
        assert_eq!(
            estop_count.load(Ordering::SeqCst),
            0,
            "{case_label}: 预检失败不得打 0x18"
        );
        assert!(
            service.uncertain_jobs.lock().unwrap().is_empty(),
            "{case_label}: 预检失败不得进 uncertain_jobs"
        );
        assert!(
            service.active_jobs.lock().unwrap().is_empty(),
            "{case_label}: 预检失败应清理 active_jobs"
        );
        let status_after = post_json(
            &service,
            "/api/workflow",
            &serde_json::json!({"action": "status", "workflow_id": wf_id}),
        );
        assert_eq!(
            status_after["result"]["status"], "preview_ready",
            "{case_label}: 预检失败不得把预览记录置为 failed: {status_after}"
        );

        // 短作业（走边框）同样在预检里干净失败，且不得提前通知 ShortJobWatch Started
        let watch = crate::ShortJobWatch::new();
        let (frame_st, frame_res) = service.dispatch_json_with_watch(
            "POST",
            "/api/device/framing",
            &serde_json::json!({
                "min_x": 0,
                "min_y": 0,
                "max_x": 15,
                "max_y": 15,
                "connection_mode": "network",
                "network_host": "127.0.0.1",
                "network_telnet_port": port
            }),
            laser_contracts::CallerContext::Desktop,
            Some(&watch),
        );
        assert_eq!(frame_st, 400, "{case_label} framing: {frame_res}");
        assert!(
            frame_res["result"]
                .as_str()
                .unwrap_or_default()
                .contains("读取机器身份没有应答，请重新连接设备后再试"),
            "{case_label} framing: {frame_res}"
        );
        assert_eq!(
            estop_count.load(Ordering::SeqCst),
            0,
            "{case_label} framing: 预检失败不得打 0x18"
        );
        assert!(
            service.uncertain_jobs.lock().unwrap().is_empty(),
            "{case_label} framing: 不得进 uncertain_jobs"
        );
        assert!(
            !matches!(watch.state(), crate::ShortJobStart::Started(_)),
            "{case_label} framing: 预检未通过不得通知语音已开始"
        );
    }

    // 半截未收齐 ok 的机器名不得误写入机器名册
    assert!(
        service.machine_for_target("127.0.0.1:2512").is_none(),
        "返回半截的 $I 不得登记进机器名册"
    );

    // 2. 读身份时机：已连着同一已登记目标的连续操作不重复读 $I；断开后新建连（同址换机）重新读并清旧档案
    *mode_slot.lock().unwrap() = IdMode::Valid("Bench-A".to_owned());
    id_query_count.store(0, Ordering::SeqCst);
    let (st1, res1) = service.dispatch_json(
        "POST",
        "/api/device/framing",
        &serde_json::json!({
            "min_x": 0,
            "min_y": 0,
            "max_x": 15,
            "max_y": 15,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 2515
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st1, 200, "{res1}");
    assert_eq!(id_query_count.load(Ordering::SeqCst), 1, "首次建连应读 $I");
    assert_eq!(
        service
            .machine_summary_for_target("127.0.0.1:2515")
            .unwrap()
            .display_name,
        "Bench-A"
    );

    // 写入一份手填机器档案，验证连续操作不重复读 $I
    let target_key = "network:127.0.0.1:2515";
    let (ps, pres) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": target_key,
                "manual_travel": { "x_travel_mm": 350, "y_travel_mm": 250 }
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(ps, 200, "{pres}");

    let (st2, res2) = service.dispatch_json(
        "POST",
        "/api/device/framing",
        &serde_json::json!({
            "min_x": 0,
            "min_y": 0,
            "max_x": 15,
            "max_y": 15,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 2515
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st2, 200, "{res2}");
    assert_eq!(
        id_query_count.load(Ordering::SeqCst),
        1,
        "已连着同一已登记目标的连续操作不应重复读 $I"
    );

    // 断开连接，同地址换成 Bench-B，再发一次短作业 -> 属于新建连，必须重读 $I 并检测换机清旧档案
    service.set_laser_connected(false);
    *mode_slot.lock().unwrap() = IdMode::Valid("Bench-B".to_owned());
    let (st3, res3) = service.dispatch_json(
        "POST",
        "/api/device/framing",
        &serde_json::json!({
            "min_x": 0,
            "min_y": 0,
            "max_x": 15,
            "max_y": 15,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 2515
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st3, 200, "{res3}");
    assert_eq!(
        id_query_count.load(Ordering::SeqCst),
        2,
        "断开后新建连必须重新读 $I 检测换机"
    );
    assert_eq!(
        service
            .machine_summary_for_target("127.0.0.1:2515")
            .unwrap()
            .display_name,
        "Bench-B"
    );
    assert!(
        service
            .machine_profiles
            .read()
            .unwrap()
            .get(target_key)
            .is_none(),
        "新建连检测到同址换机时必须走 register_machine_on_handshake_detailed 清掉旧档案"
    );
}

#[test]
fn system_info_exposes_verified_connection_capabilities_for_authenticated_clients() {
    let temp = tempfile::tempdir().unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf());

    let spec = laser_device::ConnectionSpec::Tcp {
        host: "10.0.5.8".into(),
        port: 23,
    };
    service.set_laser_connected_spec(&spec);
    service.remember_verified_connection_with_capabilities(
        &spec,
        Some(&serde_json::json!({
            "x_travel_mm": 300.0,
            "y_travel_mm": 200.0,
            "x_accel_mm_s2": 1500.0
        })),
        Some(&serde_json::json!({ "state": "present", "command": "M8" })),
    );

    let (st, info) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{info}");
    let caps = &info["result"]["verified_connection_capabilities"];
    assert_eq!(caps["target_key"], "network:10.0.5.8:23", "{info}");
    assert_eq!(caps["air_assist"]["state"], "present", "{info}");
    assert_eq!(caps["air_assist"]["command"], "M8", "{info}");
    assert_eq!(caps["machine_limits"]["x_travel_mm"], 300.0, "{info}");
    assert_eq!(caps["machine_limits"]["y_travel_mm"], 200.0, "{info}");

    // 未鉴权局域网客户端不得泄露已验证连接能力
    let (lan_st, lan_info) = service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::json!({}),
        laser_contracts::CallerContext::Lan {
            pairing_id: String::new(),
        },
    );
    assert_eq!(lan_st, 200, "{lan_info}");
    assert!(
        lan_info["result"]["verified_connection_capabilities"].is_null(),
        "未鉴权局域网响应不得泄露 verified_connection_capabilities: {lan_info}"
    );
}

#[test]
fn connection_check_clears_machine_profile_on_verified_machine_swap_even_from_lan_and_preserves_otherwise()
 {
    use std::io::{BufRead, BufReader, Write};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct SwappableIdentity {
        firmware: Option<String>,
        machine_name: Option<String>,
    }

    let current_id = Arc::new(Mutex::new(Some(SwappableIdentity {
        firmware: Some("FluidNC".into()),
        machine_name: Some("Bench-A".into()),
    })));
    let stop = Arc::new(AtomicBool::new(false));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let id_for_server = Arc::clone(&current_id);
    let stop_for_server = Arc::clone(&stop);
    let server_thread = std::thread::spawn(move || {
        while let Ok((stream, _)) = listener.accept() {
            if stop_for_server.load(Ordering::Relaxed) {
                break;
            }
            let id_ref = Arc::clone(&id_for_server);
            std::thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut writer = stream;
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok() && !line.is_empty() {
                    match line.trim().trim_start_matches('?') {
                        "$$" => {
                            let _ = write!(
                                writer,
                                "$20=1\r\n$22=1\r\n$30=1000\r\n$32=1\r\n$130=300.000\r\n$131=200.000\r\nok\r\n"
                            );
                        }
                        "$CD" => {
                            let _ = write!(writer, "error:3\r\n");
                        }
                        "$I" => match id_ref.lock().unwrap().clone() {
                            Some(id) => {
                                if let Some(fw) = &id.firmware {
                                    let _ = write!(writer, "[VER:4.1 {fw} v4.1.1 (esp32) :g1]\r\n");
                                }
                                if let Some(name) = &id.machine_name {
                                    let _ = write!(writer, "[MSG:Machine: {name}]\r\n");
                                }
                                let _ = write!(writer, "ok\r\n");
                            }
                            None => {
                                let _ = write!(writer, "error:3\r\n");
                            }
                        },
                        _ => {
                            let _ = write!(writer, "ok\r\n");
                        }
                    }
                    let _ = writer.flush();
                    line.clear();
                }
            });
        }
    });

    let temp = tempfile::tempdir().unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf());

    let target_key = format!("network:127.0.0.1:{port}");
    let check_payload = serde_json::json!({
        "connection_mode": "network",
        "network_host": "127.0.0.1",
        "network_telnet_port": port,
        "auto_fallback": false
    });

    // 1. 桌面首次握手 Bench-A 并保存手填行程 / 加速度 / 扫描偏移档案
    let (st1, res1) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &check_payload,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st1, 200, "{res1}");
    assert_eq!(res1["result"]["connected"], true, "{res1}");
    assert_ne!(res1["result"]["machine_swapped"], true);

    let (st_save, saved) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": target_key,
                "manual_travel": { "x_travel_mm": 320, "y_travel_mm": 210 },
                "manual_motion": { "acceleration_mm_s2": 1600 },
                "scan_offset_mm": 0.16
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_save, 200, "{saved}");
    assert!(service.machine_profile_for_key(&target_key).is_some());

    // 2. 同机再次握手、$I 失败、同固件偶发缺 Machine 名均不得误清旧档案
    for (label, next_id) in [
        (
            "same machine",
            Some(SwappableIdentity {
                firmware: Some("FluidNC".into()),
                machine_name: Some("Bench-A".into()),
            }),
        ),
        ("missing identity", None),
        (
            "same firmware missing machine_name",
            Some(SwappableIdentity {
                firmware: Some("FluidNC".into()),
                machine_name: None,
            }),
        ),
    ] {
        *current_id.lock().unwrap() = next_id;
        let (st, res) = service.dispatch_json(
            "POST",
            "/api/connection/check",
            &check_payload,
            laser_contracts::CallerContext::Lan {
                pairing_id: "phone-1".into(),
            },
        );
        assert_eq!(st, 200, "{label}: {res}");
        assert_ne!(res["result"]["machine_swapped"], true, "{label}: {res}");
        assert!(
            service.machine_profile_for_key(&target_key).is_some(),
            "{label} 不得误清手填机器档案"
        );
    }

    // 3. 手机（已配对只读局域网）在同地址握手新机器 Bench-B：后端必须自行清旧档案并在返回里标明
    *current_id.lock().unwrap() = Some(SwappableIdentity {
        firmware: Some("FluidNC".into()),
        machine_name: Some("Bench-B".into()),
    });
    let (st_swap, swap_res) = service.dispatch_json(
        "POST",
        "/api/connection/check",
        &check_payload,
        laser_contracts::CallerContext::Lan {
            pairing_id: "phone-1".into(),
        },
    );
    stop.store(true, Ordering::Relaxed);
    let _ = std::net::TcpStream::connect(("127.0.0.1", port));
    let _ = server_thread.join();

    assert_eq!(st_swap, 200, "{swap_res}");
    assert_eq!(swap_res["result"]["connected"], true, "{swap_res}");
    assert_eq!(swap_res["result"]["machine_swapped"], true, "{swap_res}");
    assert_eq!(swap_res["result"]["profile_cleared"], true, "{swap_res}");
    assert_eq!(
        swap_res["result"]["capabilities"]["effective_travel_mm"]["x"], 300.0,
        "换机当次握手返回的有效行程应已放弃旧机手填 320 并回到新机固件 300: {swap_res}"
    );
    assert_eq!(
        swap_res["result"]["capabilities"]["effective_travel_mm"]["x_source"], "firmware",
        "{swap_res}"
    );
    assert!(
        swap_res["result"]["machine_swap_notice"]
            .as_str()
            .is_some_and(|s| s.contains("换了机器") && s.contains("已清旧档案")),
        "换机返回必须标明“换了机器，已清旧档案”: {swap_res}"
    );
    assert!(
        service.machine_profile_for_key(&target_key).is_none(),
        "后端换机后必须已清理内存中的该目标档案"
    );

    // 4. 重启后从 settings.json 重载仍为空，且已登记清零墓碑防止旧客户端迁移复活
    let reloaded = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf());
    assert!(
        reloaded.machine_profile_for_key(&target_key).is_none(),
        "持久化到 settings.json 的该目标档案必须已清理"
    );
}

#[test]
fn typesafe_settings_jev_endpoint_and_key_origin_isolation() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("settings.json"),
        serde_json::json!({
            "jev_enabled": true,
            "voice": {
                "builtin_jev": {
                    "active_profile": "ts",
                    "profiles": [
                        {
                            "id": "or",
                            "name": "OpenRouter",
                            "url": "https://openrouter.ai/api/alpha/decisions",
                            "model": "typesafe/jev-1.14"
                        },
                        {
                            "id": "ts",
                            "name": "TypeSafe",
                            "url": "https://api.typesafe.ai/v1/systemone",
                            "model": "jev-latest"
                        },
                        {
                            "id": "relay",
                            "name": "Relay",
                            "url": "https://jev-relay.example.test/v1/decisions",
                            "model": "typesafe/jev-1.14"
                        }
                    ]
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    {
        let guard = db.lock().unwrap();
        guard
            .set_secret(JEV_API_KEY_SECRET, "sk-or-keep", 1.0)
            .unwrap();
        guard
            .set_secret("voice.jev.profile.or", "sk-or-keep", 1.0)
            .unwrap();
        guard
            .set_secret("voice.jev.profile.ts", "ts-old", 1.0)
            .unwrap();
        guard
            .set_secret("voice.jev.profile.relay", "sk-relay-keep", 1.0)
            .unwrap();
    }
    let service = cors_test_service()
        .with_runtime_path(temp.path().to_path_buf())
        .with_runtime_db(db.clone());
    let session = service.enable_desktop_session().unwrap();

    // 1) 激活 TypeSafe 时更新 jev_api_key：仅更新 voice.jev.profile.ts，绝不覆写 OpenRouter jev_api_key / or / relay
    let (code, saved) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({ "jev_api_key": "ts-new" })),
        Some(&session),
    );
    assert_eq!(code, 200, "{saved}");
    {
        let guard = db.lock().unwrap();
        assert_eq!(
            guard.get_secret("voice.jev.profile.ts").unwrap().as_deref(),
            Some("ts-new")
        );
        assert_eq!(
            guard.get_secret(JEV_API_KEY_SECRET).unwrap().as_deref(),
            Some("sk-or-keep")
        );
        assert_eq!(
            guard.get_secret("voice.jev.profile.or").unwrap().as_deref(),
            Some("sk-or-keep")
        );
        assert_eq!(
            guard
                .get_secret("voice.jev.profile.relay")
                .unwrap()
                .as_deref(),
            Some("sk-relay-keep")
        );
    }

    // 2) 激活 TypeSafe 时删除密钥：仅删 voice.jev.profile.ts，不动 OpenRouter / relay
    let (code, deleted) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({ "jev_delete_api_key": true })),
        Some(&session),
    );
    assert_eq!(code, 200, "{deleted}");
    {
        let guard = db.lock().unwrap();
        assert!(guard.get_secret("voice.jev.profile.ts").unwrap().is_none());
        assert_eq!(
            guard.get_secret(JEV_API_KEY_SECRET).unwrap().as_deref(),
            Some("sk-or-keep")
        );
        assert_eq!(
            guard.get_secret("voice.jev.profile.or").unwrap().as_deref(),
            Some("sk-or-keep")
        );
        assert_eq!(
            guard
                .get_secret("voice.jev.profile.relay")
                .unwrap()
                .as_deref(),
            Some("sk-relay-keep")
        );
    }

    // 3) /api/settings 的 jev_endpoint 只接受空值或 OpenRouter 默认地址，显式拒绝 TYPESAFE_SYSTEMONE_URL（单一不变量：jev_api_key 永远只属于 OpenRouter）
    for bad_ep in [
        "https://evil.example/v1/systemone",
        laser_contracts::TYPESAFE_SYSTEMONE_URL,
    ] {
        let (code_bad_ep, bad_body) = desktop_request(
            &service,
            "POST",
            "/api/settings",
            Some(&serde_json::json!({ "jev_endpoint": bad_ep })),
            Some(&session),
        );
        assert_eq!(
            code_bad_ep, 400,
            "jev_endpoint={bad_ep} 必须被拒绝: {bad_body}"
        );
    }
    let (code_ts_with_key, ts_with_key_body) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({
            "jev_endpoint": laser_contracts::TYPESAFE_SYSTEMONE_URL,
            "jev_api_key": "ts-must-not-enter-jev-api-key"
        })),
        Some(&session),
    );
    assert_eq!(
        code_ts_with_key, 400,
        "即便是同批传入新密钥，也不允许把 jev_endpoint 指向 TypeSafe 并混用 jev_api_key: {ts_with_key_body}"
    );
    let (code_or_ok, or_ok_body) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({ "jev_endpoint": DEFAULT_JEV_ENDPOINT })),
        Some(&session),
    );
    assert_eq!(code_or_ok, 200, "{or_ok_body}");
}

#[test]
fn jev_key_target_single_source_covers_relay_fallback_local_jev_and_409_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    let service = cors_test_service()
        .with_runtime_path(temp.path().to_path_buf())
        .with_runtime_db(db.clone());
    let session = service.enable_desktop_session().unwrap();

    // 复现 1：激活自定义中转 relay + 回退到已存 TypeSafe 条目（source == "typesafe_fallback"）
    // -> /api/jev/status 必须如实报告 key_target == "openrouter"；
    // -> 传错 jev_api_key_target="typesafe" 返回 409 jev_key_target_changed 且 0 写入；
    // -> 传对 jev_api_key_target="openrouter" 写/删仅操作 OpenRouter（不动 TypeSafe 条目密钥）
    std::fs::write(
        temp.path().join("settings.json"),
        serde_json::json!({
            "jev_enabled": true,
            "voice": {
                "builtin_jev": {
                    "active_profile": "relay",
                    "profiles": [
                        {
                            "id": "relay",
                            "name": "Relay",
                            "url": "https://jev-relay.example.test/v1/decisions",
                            "model": "typesafe/jev-1.14"
                        },
                        {
                            "id": "ts",
                            "name": "TypeSafe",
                            "url": laser_contracts::TYPESAFE_SYSTEMONE_URL,
                            "model": laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL
                        },
                        {
                            "id": "or",
                            "name": "OpenRouter",
                            "url": DEFAULT_JEV_ENDPOINT,
                            "model": "typesafe/jev-1.14"
                        }
                    ]
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    {
        let guard = db.lock().unwrap();
        guard
            .set_secret("voice.jev.profile.ts", "ts-saved-keep", 1.0)
            .unwrap();
    }
    let (st_code, st_repro1) =
        desktop_request(&service, "GET", "/api/jev/status", None, Some(&session));
    assert_eq!(st_code, 200, "{st_repro1}");
    assert_eq!(
        st_repro1["result"]["source"], "typesafe_fallback",
        "{st_repro1}"
    );
    assert_eq!(
        st_repro1["result"]["key_target"], "openrouter",
        "{st_repro1}"
    );

    // 非法枚举值 -> 400
    let (code_invalid_target, _) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({
            "jev_api_key": "sk-bad",
            "jev_api_key_target": "custom"
        })),
        Some(&session),
    );
    assert_eq!(code_invalid_target, 400);

    // 目标不匹配 -> 409 jev_key_target_changed，且 0 写入（settings.json 与 app_secrets 均不变）
    let (code_mismatch, mismatch_body) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({
            "jev_enabled": false,
            "jev_api_key": "ts-wrong-target",
            "jev_api_key_target": "typesafe"
        })),
        Some(&session),
    );
    assert_eq!(code_mismatch, 409, "{mismatch_body}");
    assert_eq!(
        mismatch_body["detail"]["error_code"],
        "jev_key_target_changed"
    );
    {
        let guard = db.lock().unwrap();
        assert!(guard.get_secret(JEV_API_KEY_SECRET).unwrap().is_none());
        assert_eq!(
            guard.get_secret("voice.jev.profile.ts").unwrap().as_deref(),
            Some("ts-saved-keep")
        );
    }
    let settings_after_409 =
        laser_runtime::settings_store::read(&temp.path().join("settings.json"));
    assert_eq!(
        settings_after_409.get("jev_enabled"),
        Some(&serde_json::json!(true)),
        "409 拦截时 settings.json 同批字段亦必须 0 写入"
    );

    // 正确目标 openrouter 写入与删除 -> 仅落位 OpenRouter，绝不误改或误删 ts-saved-keep
    let (code_or_write, _) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({
            "jev_api_key": "sk-or-repro1",
            "jev_api_key_target": "openrouter"
        })),
        Some(&session),
    );
    assert_eq!(code_or_write, 200);
    {
        let guard = db.lock().unwrap();
        assert_eq!(
            guard.get_secret(JEV_API_KEY_SECRET).unwrap().as_deref(),
            Some("sk-or-repro1")
        );
        assert_eq!(
            guard.get_secret("voice.jev.profile.or").unwrap().as_deref(),
            Some("sk-or-repro1")
        );
        assert_eq!(
            guard.get_secret("voice.jev.profile.ts").unwrap().as_deref(),
            Some("ts-saved-keep")
        );
    }
    let (code_or_del, _) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({
            "jev_delete_api_key": true,
            "jev_api_key_target": "openrouter"
        })),
        Some(&session),
    );
    assert_eq!(code_or_del, 200);
    {
        let guard = db.lock().unwrap();
        assert!(guard.get_secret(JEV_API_KEY_SECRET).unwrap().is_none());
        assert!(guard.get_secret("voice.jev.profile.or").unwrap().is_none());
        assert_eq!(
            guard.get_secret("voice.jev.profile.ts").unwrap().as_deref(),
            Some("ts-saved-keep"),
            "复现 1：删除 openrouter 目标密钥绝不得误删回退到的 TypeSafe 条目密钥"
        );
    }

    // 复现 2：本地 OneJev（source == "local_jev"）+ 激活 TypeSafe 云端条目
    // -> /api/jev/status 必须如实报告 key_target == "typesafe"；
    // -> 传 jev_api_key_target="openrouter" 返回 409 且 0 写入；
    // -> 传 jev_api_key_target="typesafe" 仅写/删 voice.jev.profile.ts，绝不动 OpenRouter jev_api_key
    {
        let guard = db.lock().unwrap();
        guard
            .set_secret(JEV_API_KEY_SECRET, "sk-or-keep-repro2", 2.0)
            .unwrap();
    }
    std::fs::write(
        temp.path().join("settings.json"),
        serde_json::json!({
            "jev_enabled": true,
            "voice": {
                "builtin_local": {"jev_model": "onejev_1_6_4b"},
                "builtin_jev": {
                    "active_profile": "ts",
                    "profiles": [
                        {
                            "id": "ts",
                            "name": "TypeSafe",
                            "url": laser_contracts::TYPESAFE_SYSTEMONE_URL,
                            "model": laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL
                        },
                        {
                            "id": "or",
                            "name": "OpenRouter",
                            "url": DEFAULT_JEV_ENDPOINT,
                            "model": "typesafe/jev-1.14"
                        }
                    ]
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let (st_code2, st_repro2) =
        desktop_request(&service, "GET", "/api/jev/status", None, Some(&session));
    assert_eq!(st_code2, 200, "{st_repro2}");
    assert_eq!(st_repro2["result"]["source"], "local_jev", "{st_repro2}");
    assert_eq!(st_repro2["result"]["key_target"], "typesafe", "{st_repro2}");

    let (code_mismatch2, mismatch_body2) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({
            "jev_delete_api_key": true,
            "jev_api_key_target": "openrouter"
        })),
        Some(&session),
    );
    assert_eq!(code_mismatch2, 409, "{mismatch_body2}");
    assert_eq!(
        mismatch_body2["detail"]["error_code"],
        "jev_key_target_changed"
    );
    {
        let guard = db.lock().unwrap();
        assert_eq!(
            guard.get_secret("voice.jev.profile.ts").unwrap().as_deref(),
            Some("ts-saved-keep")
        );
        assert_eq!(
            guard.get_secret(JEV_API_KEY_SECRET).unwrap().as_deref(),
            Some("sk-or-keep-repro2")
        );
    }

    let (code_ts_write, _) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({
            "jev_api_key": "ts-repro2-new",
            "jev_api_key_target": "typesafe"
        })),
        Some(&session),
    );
    assert_eq!(code_ts_write, 200);
    {
        let guard = db.lock().unwrap();
        assert_eq!(
            guard.get_secret("voice.jev.profile.ts").unwrap().as_deref(),
            Some("ts-repro2-new")
        );
        assert_eq!(
            guard.get_secret(JEV_API_KEY_SECRET).unwrap().as_deref(),
            Some("sk-or-keep-repro2")
        );
    }
    let (code_ts_del, _) = desktop_request(
        &service,
        "POST",
        "/api/settings",
        Some(&serde_json::json!({
            "jev_delete_api_key": true,
            "jev_api_key_target": "typesafe"
        })),
        Some(&session),
    );
    assert_eq!(code_ts_del, 200);
    {
        let guard = db.lock().unwrap();
        assert!(guard.get_secret("voice.jev.profile.ts").unwrap().is_none());
        assert_eq!(
            guard.get_secret(JEV_API_KEY_SECRET).unwrap().as_deref(),
            Some("sk-or-keep-repro2")
        );
    }
}
