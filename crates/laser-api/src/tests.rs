use super::*;

mod ai_providers;
mod bench_dry_run_gate;
mod calibration_wizard;
mod camera;
mod csp_headers;
mod draft_and_recent;
mod draw_ai;
mod draw_ai_cloud;
mod draw_ai_phase3;
mod draw_canvas_scale;
mod engrave_route;
mod estop_targets;
mod estop_waits;
mod golden;
mod launch_rules;
mod launch_void;
mod material_routes;
mod material_test_routes;
mod origin_support;
mod p3_pipeline;
mod preview;
mod registration;
mod safe_action_dry_run;
mod send_gate;
mod shapes;
mod slot_probe;
mod stop_and_resume;
mod strict_mode;
mod system_routes;
mod web;

fn parse_json_response(response: &[u8]) -> serde_json::Value {
    let start = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap()
        + 4;
    serde_json::from_slice(&response[start..]).unwrap()
}

fn test_loopback_settings() -> laser_runtime::LaserSettings {
    laser_runtime::LaserSettings {
        default_connection_mode: "network".into(),
        engraving_mode: "raster".into(),
        web_host: "127.0.0.1".into(),
        web_port: 8766,
        material_params_file: None,
    }
}

fn fake_transport_factory(ok_lines: usize) -> TransportFactory {
    fake_transport_factory_with_settings(ok_lines, &[])
}

/// 同 `fake_transport_factory`，`$$` 额外回报 `extra_settings`（如 `$130=100`）。
fn fake_transport_factory_with_settings(
    ok_lines: usize,
    extra_settings: &[&str],
) -> TransportFactory {
    struct ResponsiveGrbl {
        responses: std::sync::Mutex<std::collections::VecDeque<String>>,
        remaining: std::sync::atomic::AtomicUsize,
        extra_settings: Vec<String>,
    }
    impl laser_device::DeviceTransport for ResponsiveGrbl {
        fn write_line(&self, line: &str) -> Result<(), String> {
            let mut responses = self.responses.lock().unwrap();
            if line == "$$" {
                responses.extend(self.extra_settings.iter().cloned());
                responses.extend(["$30=1000", "$32=1", "ok"].map(str::to_owned));
            } else if line == "$CD" || line == "$I" || line.starts_with("$RI=") {
                // 模拟 FluidNC：配置读取、身份查询与自动上报设置都只回 ok，不占用 G-code 行的 ack 配额
                responses.push_back("ok".into());
            } else if line == "G4 P0"
                || self
                    .remaining
                    .fetch_sub(1, std::sync::atomic::Ordering::Relaxed)
                    > 0
            {
                responses.push_back("ok".into());
            }
            Ok(())
        }
        fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
            if command == laser_device::RealtimeCommand::StatusQuery {
                self.responses
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0,0,0|FS:0,0>".into());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(self.responses.lock().unwrap().pop_front())
        }
    }
    let extra: Vec<String> = extra_settings
        .iter()
        .map(|line| (*line).to_owned())
        .collect();
    std::sync::Arc::new(move |_spec: &laser_device::ConnectionSpec| {
        Ok(Box::new(ResponsiveGrbl {
            responses: Default::default(),
            remaining: std::sync::atomic::AtomicUsize::new(ok_lines),
            extra_settings: extra.clone(),
        }) as Box<dyn laser_device::DeviceTransport>)
    })
}

/// 在线但眼下没话说的机器：读空时是超时，不像裸 `FakeGrbl` 那样读空就当对方断开。
#[derive(Clone)]
struct OnlineGrbl(laser_device::FakeGrbl);

impl laser_device::DeviceTransport for OnlineGrbl {
    fn write_line(&self, line: &str) -> Result<(), String> {
        self.0.write_line(line)
    }
    fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
        self.0.write_realtime(command)
    }
    fn send_latched_emergency_stop(&self) -> Result<(), String> {
        self.0.send_latched_emergency_stop()
    }
    fn is_estop_latched(&self) -> bool {
        self.0.is_estop_latched()
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        match self.0.read_line()? {
            Some(line) => Ok(Some(line)),
            None => {
                std::thread::sleep(std::time::Duration::from_millis(5));
                Err("read timed out".into())
            }
        }
    }
}

fn recording_transport_factory(
    ok_lines: usize,
    written_lines: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) -> TransportFactory {
    struct RecordingGrbl {
        responses: std::sync::Mutex<std::collections::VecDeque<String>>,
        remaining: std::sync::atomic::AtomicUsize,
        written: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }
    impl laser_device::DeviceTransport for RecordingGrbl {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.written.lock().unwrap().push(line.to_string());
            let mut responses = self.responses.lock().unwrap();
            if line == "$$" {
                responses.extend(["$30=1000", "$32=1", "ok"].map(str::to_owned));
            } else if line == "$CD"
                || line == "$I"
                || line.starts_with("$RI=")
                || line == "$X"
                || line == "G4 P0"
                || self
                    .remaining
                    .fetch_sub(1, std::sync::atomic::Ordering::Relaxed)
                    > 0
            {
                responses.push_back("ok".into());
            }
            Ok(())
        }
        fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
            if command == laser_device::RealtimeCommand::StatusQuery {
                self.responses
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0,0,0|FS:0,0>".into());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(self.responses.lock().unwrap().pop_front())
        }
    }
    std::sync::Arc::new(move |_spec: &laser_device::ConnectionSpec| {
        Ok(Box::new(RecordingGrbl {
            responses: Default::default(),
            remaining: std::sync::atomic::AtomicUsize::new(ok_lines),
            written: written_lines.clone(),
        }) as Box<dyn laser_device::DeviceTransport>)
    })
}

fn wait_for_status(service: &ApiService, workflow_id: &str, wanted: &str) -> serde_json::Value {
    let status_body = format!(r#"{{"action":"status","workflow_id":"{workflow_id}"}}"#);
    let status_request = format!(
        "POST /api/workflow HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        status_body.len(),
        status_body
    );
    let start = std::time::Instant::now();
    loop {
        let value = parse_json_response(&service.handle_http(status_request.as_bytes()));
        // 成功即返回；20 秒上限只为全工作区并行测试负载下不误报（2026-11-05）。
        if value["result"]["status"] == wanted
            || start.elapsed() > std::time::Duration::from_secs(20)
        {
            return value;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn post_json(service: &ApiService, route: &str, body: &serde_json::Value) -> serde_json::Value {
    let body = body.to_string();
    let request = format!(
        "POST {route} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    parse_json_response(&service.handle_http(request.as_bytes()))
}

fn cors_test_service() -> ApiService {
    ApiService::new(
        laser_runtime::LaserSettings {
            default_connection_mode: "network".into(),
            engraving_mode: "raster".into(),
            web_host: "127.0.0.1".into(),
            web_port: 9666,
            material_params_file: None,
        },
        laser_contracts::builtin_material_library(),
    )
}

fn post_with_ctx(
    service: &ApiService,
    route: &str,
    body: &serde_json::Value,
    ctx: laser_contracts::CallerContext,
) -> (u16, serde_json::Value) {
    let body = body.to_string();
    let request = format!(
        "POST {route} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let raw = service.handle_http_with_ctx(request.as_bytes(), ctx);
    let status = String::from_utf8_lossy(&raw[9..12]).parse::<u16>().unwrap();
    (status, parse_json_response(&raw))
}

fn desktop_request(
    service: &ApiService,
    method: &str,
    path: &str,
    body: Option<&serde_json::Value>,
    session: Option<&str>,
) -> (u16, serde_json::Value) {
    let body = body.map(|value| value.to_string()).unwrap_or_default();
    let header = session
        .map(|value| format!("X-Moss-Desktop-Session: {value}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{header}Content-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let raw = service.handle_http(request.as_bytes());
    let status = String::from_utf8_lossy(&raw[9..12]).parse::<u16>().unwrap();
    (status, parse_json_response(&raw))
}

/// 握手与预检正常，第一条加工行写入时一直阻塞到测试放行：作业确定停在“发送中”，
/// 模拟进程崩溃时的在途作业（不依赖心跳或超时的时序）。
fn gated_transport_factory(
    gate: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> TransportFactory {
    struct GatedGrbl {
        responses: std::sync::Mutex<std::collections::VecDeque<String>>,
        gate: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }
    impl laser_device::DeviceTransport for GatedGrbl {
        fn write_line(&self, line: &str) -> Result<(), String> {
            if line.starts_with('$') {
                let mut responses = self.responses.lock().unwrap();
                if line == "$$" {
                    responses.extend(["$30=1000", "$32=1", "ok"].map(str::to_owned));
                } else {
                    responses.push_back("ok".into());
                }
                return Ok(());
            }
            while !self.gate.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            // 放行当前阻塞写，让 JobWorker 在紧接的取消检查点进入正常 ! -> ? -> 0x18 取消路径（不再伪造写报错）
            Ok(())
        }
        fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
            if command == laser_device::RealtimeCommand::StatusQuery {
                self.responses
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0,0,0|FS:0,0>".into());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(self.responses.lock().unwrap().pop_front())
        }
    }
    std::sync::Arc::new(move |_spec: &laser_device::ConnectionSpec| {
        Ok(Box::new(GatedGrbl {
            responses: Default::default(),
            gate: gate.clone(),
        }) as Box<dyn laser_device::DeviceTransport>)
    })
}

#[test]
fn recent_workflows_speech_includes_cancelled_state_while_empty_keeps_default() {
    let dir = tempfile::tempdir().unwrap();
    let gen_dir = dir.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open(dir.path().join("t.sqlite")).unwrap(),
    ));
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_store(db)
    .with_runtime_path(dir.path().to_path_buf())
    .with_generated_root(gen_dir);

    let (code_empty, empty_body) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(code_empty, 200);
    assert_eq!(
        empty_body["result"]["speech"],
        "已列出最近的激光 workflow；可以用 workflow_id 继续查询、反馈或重生成。"
    );

    let (code_gen, gen_body) = service.dispatch_json(
        "POST",
        "/api/text-task/generate",
        &serde_json::json!({"text": "你", "material": "椴木", "thickness_mm": 3}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(code_gen, 200, "{gen_body}");
    let wf_id = gen_body["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (code_cancel, cancel_body) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({"action": "cancel", "workflow_id": wf_id}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(code_cancel, 200, "{cancel_body}");

    let (code_recent, recent_body) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(code_recent, 200);
    let speech = recent_body["result"]["speech"].as_str().unwrap();
    assert!(speech.contains("当前没有正在加工的任务"), "{speech}");
    assert!(speech.contains(&wf_id), "{speech}");
    assert!(speech.contains("文字「你」"), "{speech}");
    assert!(
        speech.contains("cancelled（已取消，不可继续走边框或发送）"),
        "{speech}"
    );

    // 连接就绪判定：未握手且非严格模式恒为 false；严格模式下过滤 `<...>` 占位符与越界端口，合法默认目标返回 true
    assert!(!service.has_configured_connection_with_env(&|k| {
        (k == "LASER_NETWORK_HOST").then(|| "10.0.0.8".to_owned())
    }));
    service.set_strict_mode(true);
    assert!(!service.has_configured_connection_with_env(&|k| match k {
        "LASER_DEFAULT_CONNECTION_MODE" => Some("serial".to_owned()),
        "GRBL_DEFAULT_PORT" => Some("<串口号>".to_owned()),
        _ => None,
    }));
    assert!(!service.has_configured_connection_with_env(&|k| match k {
        "LASER_NETWORK_HOST" => Some("10.0.0.8".to_owned()),
        "LASER_NETWORK_TELNET_PORT" => Some("70000".to_owned()),
        _ => None,
    }));
    assert!(service.has_configured_connection_with_env(&|k| match k {
        "LASER_DEFAULT_CONNECTION_MODE" => Some("serial".to_owned()),
        "GRBL_DEFAULT_PORT" => Some("COM3".to_owned()),
        _ => None,
    }));
}

#[test]
fn workflow_status_and_recent_speech_handle_resumable_result_unknown_and_trailing_ids() {
    let dir = tempfile::tempdir().unwrap();
    let gen_dir = dir.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open(dir.path().join("t.sqlite")).unwrap(),
    ));
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_store(db.clone())
    .with_runtime_path(dir.path().to_path_buf())
    .with_generated_root(gen_dir);

    let assert_id_only_in_trailing_note = |speech: &str, expected_ids: &[&str]| {
        let (spoken_body, tail_note) = speech
            .split_once("（workflow_id：")
            .unwrap_or_else(|| panic!("摘要缺少末尾 workflow_id 附注: {speech}"));
        assert!(
            !spoken_body.contains("wf-"),
            "要念的正文里不应出现 wf- 编号: {speech}"
        );
        assert!(
            tail_note.contains("仅供调用工具，不要念出来"),
            "末尾附注须写明不要念出来: {speech}"
        );
        for id in expected_ids {
            assert!(tail_note.contains(id), "末尾附注缺少 {id}: {speech}");
        }
    };

    // 1. can_resume=false 的已取消任务：维持“已取消，不可继续走边框或发送”
    laser_runtime::RuntimeStore::put(
        db.as_ref(),
        &laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-cancel-nores".into(),
            status: Some("cancelled".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-cancel-nores",
                "status": "cancelled",
                "input": {"text": "福", "material": "椴木", "thickness_mm": 3},
                "send_result": {"can_resume": false, "mode": "stream"},
                "updated_at": 100
            }),
        },
    )
    .unwrap();
    for action in ["status", "recent"] {
        let (code, body) = service.dispatch_json(
            "POST",
            "/api/workflow",
            &serde_json::json!({"action": action}),
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(code, 200, "{body}");
        let speech = body["result"]["speech"].as_str().unwrap();
        assert!(speech.contains("当前没有正在加工的任务"), "{speech}");
        assert!(
            speech.contains("cancelled（已取消，不可继续走边框或发送）"),
            "{speech}"
        );
        assert_id_only_in_trailing_note(speech, &["wf-cancel-nores"]);
    }

    // 2. can_resume=true（且非 sd_offline）的已取消任务：报“已取消，可以从断点继续（resume）”
    laser_runtime::RuntimeStore::put(
        db.as_ref(),
        &laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-cancel-res".into(),
            status: Some("cancelled".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-cancel-res",
                "status": "cancelled",
                "input": {"text": "春", "material": "椴木", "thickness_mm": 3},
                "send_result": {
                    "can_resume": true,
                    "mode": "stream",
                    "resumable_from_line": 12,
                    "lines_completed": 12,
                    "total_lines": 40
                },
                "updated_at": 200
            }),
        },
    )
    .unwrap();
    let (_, status_res) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({"action": "status"}),
        laser_contracts::CallerContext::Desktop,
    );
    let status_speech = status_res["result"]["speech"].as_str().unwrap();
    assert!(
        status_speech.contains("cancelled（已取消，可以从断点继续（resume））"),
        "{status_speech}"
    );
    assert!(
        !status_speech.contains("不可继续走边框或发送"),
        "{status_speech}"
    );
    assert_id_only_in_trailing_note(status_speech, &["wf-cancel-res"]);

    let (_, recent_res) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
        laser_contracts::CallerContext::Desktop,
    );
    let recent_speech = recent_res["result"]["speech"].as_str().unwrap();
    assert!(
        recent_speech.contains("cancelled（已取消，可以从断点继续（resume））"),
        "{recent_speech}"
    );
    assert_id_only_in_trailing_note(recent_speech, &["wf-cancel-res", "wf-cancel-nores"]);

    // 3. 普通 failed 报“failed（已失败）”；failed + phase=="result_unknown" 报“结果未知，停机状态待确认，请到机器旁确认”，
    //    且开头不能说“当前没有正在加工的任务”（即便后面又建了新预览也一样）
    laser_runtime::RuntimeStore::put(
        db.as_ref(),
        &laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-fail-plain".into(),
            status: Some("failed".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-fail-plain",
                "status": "failed",
                "input": {"text": "甲", "material": "椴木", "thickness_mm": 3},
                "send_result": {"can_resume": false},
                "updated_at": 300
            }),
        },
    )
    .unwrap();
    let (_, plain_fail_body) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({"action": "status"}),
        laser_contracts::CallerContext::Desktop,
    );
    let plain_fail_speech = plain_fail_body["result"]["speech"].as_str().unwrap();
    assert!(
        plain_fail_speech.contains("当前没有正在加工的任务")
            && plain_fail_speech.contains("failed（已失败）"),
        "{plain_fail_speech}"
    );

    laser_runtime::RuntimeStore::put(
        db.as_ref(),
        &laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-result-unk".into(),
            status: Some("failed".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-result-unk",
                "status": "failed",
                "input": {"text": "乙", "material": "椴木", "thickness_mm": 3},
                "send_result": {"phase": "result_unknown", "can_resume": false},
                "updated_at": 400
            }),
        },
    )
    .unwrap();
    for action in ["status", "recent"] {
        let (_, unk_body) = service.dispatch_json(
            "POST",
            "/api/workflow",
            &serde_json::json!({"action": action}),
            laser_contracts::CallerContext::Desktop,
        );
        let unk_speech = unk_body["result"]["speech"].as_str().unwrap();
        assert!(
            !unk_speech.contains("当前没有正在加工的任务"),
            "存在 result_unknown 任务时不能说当前没有正在加工的任务: {unk_speech}"
        );
        assert!(
            unk_speech.starts_with("有任务结果未知，停机状态待确认，请到机器旁确认；"),
            "{unk_speech}"
        );
        assert!(
            unk_speech.contains("结果未知，停机状态待确认，请到机器旁确认"),
            "{unk_speech}"
        );
        assert_id_only_in_trailing_note(unk_speech, &["wf-result-unk"]);
    }

    // 再新增一条更新的 preview_ready 任务，recent 开头仍须提示有任务结果未知待确认
    laser_runtime::RuntimeStore::put(
        db.as_ref(),
        &laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-after-unk".into(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-after-unk",
                "status": "preview_ready",
                "input": {"text": "丙", "material": "椴木", "thickness_mm": 3},
                "updated_at": 500
            }),
        },
    )
    .unwrap();
    let (_, recent_after_unk) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
        laser_contracts::CallerContext::Desktop,
    );
    let after_unk_speech = recent_after_unk["result"]["speech"].as_str().unwrap();
    assert!(
        !after_unk_speech.contains("当前没有正在加工的任务"),
        "{after_unk_speech}"
    );
    assert!(
        after_unk_speech.starts_with("有任务结果未知，停机状态待确认，请到机器旁确认；"),
        "{after_unk_speech}"
    );
    assert_id_only_in_trailing_note(after_unk_speech, &["wf-after-unk", "wf-result-unk"]);
}
