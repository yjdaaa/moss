//! 请求在后端排队等待期间按下急停（2026-12-24，技术书 r137）：等待结束后不得再连接设备或下发任何内容，
//! 用户重新确认后照常执行。

use super::*;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const GCODE: &str = "G21\nG90\nG0 X0 Y0\nG1 X10 Y10 F1000\nM5\n";

struct Rig {
    service: Arc<ApiService>,
    written: Arc<Mutex<Vec<String>>>,
    _temp: tempfile::TempDir,
}

fn rig(strict: bool) -> Rig {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("wait.gcode"), GCODE).unwrap();
    let written = Arc::new(Mutex::new(Vec::new()));
    let db = Arc::new(Mutex::new(laser_runtime::RuntimeDb::open_memory().unwrap()));
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_generated_root(temp.path().to_path_buf())
    .with_preview_roots(vec![temp.path().to_path_buf()])
    .with_transport_factory(recording_transport_factory(200_000, written.clone()))
    .with_store(Arc::new(laser_runtime::MemoryStore::new()))
    .with_strict_mode(strict)
    .with_runtime_db(db.clone())
    .with_approval_service(Arc::new(
        approval::ApprovalService::new(db).with_ttl_seconds(120),
    ));
    Rig {
        service: Arc::new(service),
        written,
        _temp: temp,
    }
}

fn put_workflow(rig: &Rig, id: &str, status: &str) {
    let sha = hex::encode(sha2::Sha256::digest(GCODE.as_bytes()));
    let files = serde_json::json!({
        "gcode_file": "wait.gcode",
        "gcode_sha256": sha,
        "frame_mm": {"min_x": 0.0, "max_x": 10.0, "min_y": 0.0, "max_y": 10.0},
    });
    rig.service
        .store
        .as_ref()
        .unwrap()
        .put(&laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: id.into(),
            status: Some(status.into()),
            payload: serde_json::json!({
                "workflow_id": id,
                "status": status,
                "material": "椴木",
                "thickness_mm": 3.0,
                "artifacts": files,
                "confirmation_snapshot": files,
                "send_result": {
                    "success": false, "target": "127.0.0.1:23", "lines_sent": 2,
                    "lines_completed": 2, "resumable_from_line": 2,
                    "resume_boundary_source": "device_hold_ln", "total_lines": 5,
                    "can_resume": status == "cancelled"
                }
            }),
        })
        .unwrap();
}

fn desktop(service: &ApiService, route: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    service.dispatch_json(
        "POST",
        route,
        &body,
        laser_contracts::CallerContext::Desktop,
    )
}

fn workflow_body(id: &str, action: &str) -> serde_json::Value {
    serde_json::json!({
        "action": action, "workflow_id": id, "confirmed": true,
        "connection_mode": "network", "network_host": "127.0.0.1", "network_telnet_port": 23
    })
}

fn estop(service: &ApiService, target: serde_json::Value) {
    let mut body = serde_json::json!({"action": "emergency_stop", "confirmed": true});
    body.as_object_mut()
        .unwrap()
        .extend(target.as_object().unwrap().clone());
    let _ = desktop(service, "/api/safe-action", body);
}

fn device_target() -> serde_json::Value {
    serde_json::json!({"connection_mode": "network", "host": "127.0.0.1", "telnet_port": 23})
}

/// 刀路落盘被卡住时发出请求，等它确实停在等待里再按急停，然后放行落盘，返回请求结果。
fn request_while_materializing(
    rig: &Rig,
    workflow_id: &str,
    route: &str,
    body: serde_json::Value,
    stop: impl FnOnce(&ApiService),
) -> (u16, serde_json::Value) {
    let slot = rig
        .service
        .gcode_materializer
        .reserve_slot(workflow_id.into(), "wait.gcode".into());
    let idle_refs = Arc::strong_count(&slot);
    let service = rig.service.clone();
    let route = route.to_owned();
    let request = std::thread::spawn(move || desktop(&service, &route, body));
    let deadline = Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(&slot) == idle_refs {
        assert!(Instant::now() < deadline, "请求没有停在落盘等待里");
        std::thread::sleep(Duration::from_millis(2));
    }
    stop(&rig.service);
    slot.finish_ready_for_test();
    request.join().unwrap()
}

fn assert_estop_pressed((status, body): &(u16, serde_json::Value), what: &str) {
    assert_eq!(*status, 409, "{what}: {body}");
    assert_eq!(body["detail"]["error_code"], "estop_pressed", "{what}");
    assert_eq!(body["result"], "已按急停，本次未发送，请重新确认", "{what}");
}

fn assert_nothing_written(rig: &Rig, what: &str) {
    assert!(rig.service.active_jobs.lock().unwrap().is_empty(), "{what}");
    assert_eq!(
        *rig.written.lock().unwrap(),
        Vec::<String>::new(),
        "{what}：设备不得收到任何一行"
    );
}

fn wait_idle(service: &ApiService) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !service.active_jobs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "作业没有收尾");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn estop_while_gcode_is_materializing_blocks_send_resume_and_frame() {
    for (action, status) in [
        ("confirm_send", "preview_ready"),
        ("send", "preview_ready"),
        ("resume", "cancelled"),
        ("frame", "preview_ready"),
    ] {
        let rig = rig(false);
        put_workflow(&rig, "wf-wait", status);
        let blocked = request_while_materializing(
            &rig,
            "wf-wait",
            "/api/workflow",
            workflow_body("wf-wait", action),
            |service| estop(service, device_target()),
        );
        assert_estop_pressed(&blocked, action);
        assert_nothing_written(&rig, action);

        let (code, again) = desktop(
            &rig.service,
            "/api/workflow",
            workflow_body("wf-wait", action),
        );
        assert_eq!(code, 200, "{action} 急停后重新确认应能执行: {again}");
        wait_idle(&rig.service);
        assert!(!rig.written.lock().unwrap().is_empty(), "{action}");
    }
}

#[test]
fn estop_for_another_device_does_not_block_but_an_untargeted_one_does() {
    let other =
        serde_json::json!({"connection_mode": "network", "host": "127.0.0.2", "telnet_port": 23});
    let rig_other = rig(false);
    put_workflow(&rig_other, "wf-wait", "preview_ready");
    let (code, body) = request_while_materializing(
        &rig_other,
        "wf-wait",
        "/api/workflow",
        workflow_body("wf-wait", "confirm_send"),
        |service| estop(service, other),
    );
    assert_eq!(code, 200, "停的是另一台机器: {body}");
    wait_idle(&rig_other.service);

    let rig = rig(false);
    put_workflow(&rig, "wf-wait", "preview_ready");
    let blocked = request_while_materializing(
        &rig,
        "wf-wait",
        "/api/workflow",
        workflow_body("wf-wait", "confirm_send"),
        |service| estop(service, serde_json::json!({})),
    );
    assert_estop_pressed(&blocked, "没说明目标的急停");
    assert_nothing_written(&rig, "没说明目标的急停");
}

#[test]
fn estop_while_approval_waits_keeps_it_pending_and_sends_nothing() {
    let rig = rig(true);
    put_workflow(&rig, "wf-wait", "preview_ready");
    let (code, created) = rig.service.dispatch_json(
        "POST",
        "/api/workflow",
        &workflow_body("wf-wait", "confirm_send"),
        laser_contracts::CallerContext::McpBridge,
    );
    assert_eq!(code, 202, "{created}");
    let id = created["result"]["approval_id"].as_str().unwrap();
    let (_, listed) = rig.service.dispatch_json(
        "GET",
        "/v1/approvals?status=pending",
        &serde_json::Value::Null,
        laser_contracts::CallerContext::Desktop,
    );
    let digest = listed["result"]["approvals"][0]["digest"].clone();
    let route = format!("/v1/approvals/{id}/approve");

    let blocked = request_while_materializing(
        &rig,
        "wf-wait",
        &route,
        serde_json::json!({"digest": digest}),
        |service| estop(service, device_target()),
    );
    assert_estop_pressed(&blocked, "审批");
    assert_eq!(blocked.1["detail"]["approval"]["status"], "pending");
    assert_nothing_written(&rig, "审批");

    let (code, again) = desktop(&rig.service, &route, serde_json::json!({"digest": digest}));
    assert_eq!(code, 200, "重新核对后可以再批准: {again}");
    wait_idle(&rig.service);
    assert!(!rig.written.lock().unwrap().is_empty());
}

/// 不论等在哪里（请求体没传完、数据库锁、模型思考），急停之前收到的请求一律不执行；停机类动作不受影响。
#[test]
fn every_motion_entry_rejects_requests_received_before_the_estop() {
    let rig = rig(false);
    put_workflow(&rig, "wf-old", "preview_ready");
    let received_at = Instant::now();
    estop(&rig.service, device_target());

    let target = device_target();
    let network = serde_json::json!({"connection_mode": "network", "network_host": "127.0.0.1", "network_telnet_port": 23});
    let with = |base: &serde_json::Value, extra: serde_json::Value| {
        let mut body = base.clone();
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        body
    };
    let safe = |extra| ("/api/safe-action", with(&target, extra));
    let old_requests = [
        safe(serde_json::json!({"action": "home", "confirmed": true})),
        safe(serde_json::json!({"action": "unlock", "confirmed": true})),
        safe(serde_json::json!({"action": "relative_move", "x": 1.0, "y": 0.0, "confirmed": true})),
        (
            "/api/device/framing",
            with(
                &network,
                serde_json::json!({"min_x": 0, "min_y": 0, "max_x": 5, "max_y": 5}),
            ),
        ),
        (
            "/api/device/pointer-fire",
            with(
                &network,
                serde_json::json!({"power": 5, "duration_ms": 50, "confirmed": true}),
            ),
        ),
        (
            "/api/device/link-check",
            with(&network, serde_json::json!({"confirmed": true})),
        ),
        ("/api/workflow", workflow_body("wf-old", "confirm_send")),
    ];
    for (route, body) in old_requests {
        let (_, reply) = {
            let _scope = laser_contracts::request_scope::enter(received_at);
            desktop(&rig.service, route, body.clone())
        };
        assert_eq!(reply["success"], false, "{route} {body}: {reply}");
        assert!(
            reply["detail"] == "estop_pressed" || reply["detail"]["error_code"] == "estop_pressed",
            "{route} {body}: {reply}"
        );
    }
    assert_nothing_written(&rig, "急停之前收到的请求");

    let _scope = laser_contracts::request_scope::enter(received_at);
    for action in ["emergency_stop", "laser_off"] {
        let (code, reply) = desktop(
            &rig.service,
            "/api/safe-action",
            with(
                &target,
                serde_json::json!({"action": action, "confirmed": true}),
            ),
        );
        assert_eq!(code, 200, "{action} 不能被急停挡住: {reply}");
    }
}

/// 标定矩阵与工作流共用同一条下发链路。
#[test]
fn calibration_send_received_before_the_estop_is_rejected() {
    let rig = rig(false);
    let sha = hex::encode(sha2::Sha256::digest(GCODE.as_bytes()));
    let files = serde_json::json!({"gcode_file": "wait.gcode", "gcode_sha256": sha});
    rig.service
        .store
        .as_ref()
        .unwrap()
        .put(&laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Calibration,
            id: "cal-old".into(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "calibration_id": "cal-old", "status": "preview_ready", "material": "椴木",
                "thickness_mm": 3.0, "gcode_file": "wait.gcode", "gcode_sha256": sha,
                "artifacts": files, "confirmation_snapshot": files
            }),
        })
        .unwrap();
    let received_at = Instant::now();
    estop(&rig.service, device_target());
    let _scope = laser_contracts::request_scope::enter(received_at);
    let reply = desktop(
        &rig.service,
        "/api/material-lab/send",
        serde_json::json!({
            "calibration_id": "cal-old", "confirmed": true, "connection_mode": "network",
            "network_host": "127.0.0.1", "network_telnet_port": 23
        }),
    );
    assert_estop_pressed(&reply, "标定矩阵");
    assert_nothing_written(&rig, "标定矩阵");
}

/// 真实 TCP 入口：请求体还没传完时按急停，传完后也不执行。
#[test]
fn http_request_still_uploading_when_estop_is_pressed_is_rejected() {
    use std::io::{Read, Write};
    let rig = rig(false);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let service = rig.service.clone();
    std::thread::spawn(move || {
        let _ = ApiService::serve(listener, service);
    });
    let body = r#"{"min_x":0,"min_y":0,"max_x":5,"max_y":5,"connection_mode":"network","network_host":"127.0.0.1","network_telnet_port":23}"#;
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    stream
        .write_all(
            format!(
                "POST /api/device/framing HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                &body[..10]
            )
            .as_bytes(),
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(150));
    estop(&rig.service, device_target());
    stream.write_all(&body.as_bytes()[10..]).unwrap();
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).unwrap();
    let json = parse_json_response(&reply);
    assert_eq!(json["detail"]["error_code"], "estop_pressed", "{json}");
    assert_nothing_written(&rig, "上传中的请求");
}
