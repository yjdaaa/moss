//! `X-Moss-Bench: dryrun | readonly` 后端收紧门禁与 TOCTOU 防护测试（2026-12-25，技术书 r138）。

use super::*;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const HOT_GCODE: &str = "G21\nG90\nG0 X0 Y0\nM4 S800\nG1 X10 Y10 F1000 S800\nM5 S0\n";

fn parse_http_status_and_json(raw: &[u8]) -> (u16, serde_json::Value) {
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http header separator");
    let head = String::from_utf8_lossy(&raw[..sep]);
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .expect("http status code");
    let body = serde_json::from_slice(&raw[sep + 4..]).expect("json body");
    (status, body)
}

fn post_http(
    service: &ApiService,
    route: &str,
    body: &serde_json::Value,
    bench_header: Option<&str>,
    desktop_token: Option<&str>,
) -> (u16, serde_json::Value) {
    let payload = body.to_string();
    let mut req = format!("POST {route} HTTP/1.1\r\nHost: localhost\r\n");
    if let Some(bench) = bench_header {
        req.push_str(&format!("X-Moss-Bench: {bench}\r\n"));
    }
    if let Some(token) = desktop_token {
        req.push_str(&format!("X-Moss-Desktop-Session: {token}\r\n"));
    }
    req.push_str(&format!(
        "Content-Length: {}\r\n\r\n{payload}",
        payload.len()
    ));
    parse_http_status_and_json(&service.handle_http(req.as_bytes()))
}

struct RecordedTransport {
    responses: Mutex<VecDeque<String>>,
    written_lines: Arc<Mutex<Vec<String>>>,
    written_realtime: Arc<Mutex<Vec<laser_device::RealtimeCommand>>>,
    remaining: AtomicUsize,
}

impl laser_device::DeviceTransport for RecordedTransport {
    fn write_line(&self, line: &str) -> Result<(), String> {
        self.written_lines.lock().unwrap().push(line.to_string());
        let mut q = self.responses.lock().unwrap();
        if line == "$$" {
            q.extend(
                ["$22=1", "$30=1000", "$32=1", "$130=300", "$131=200", "ok"].map(str::to_owned),
            );
        } else if line == "$CD"
            || line == "$I"
            || line.starts_with("$RI=")
            || line == "$X"
            || line == "$H"
            || line == "G4 P0"
            || self.remaining.fetch_sub(1, Ordering::Relaxed) > 0
        {
            q.push_back("ok".into());
        }
        Ok(())
    }

    fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
        self.written_realtime.lock().unwrap().push(command);
        let mut q = self.responses.lock().unwrap();
        if command == laser_device::RealtimeCommand::StatusQuery {
            q.push_back("<Idle|MPos:0.000,0.000,0.000|FS:0,0>".into());
        } else if command == laser_device::RealtimeCommand::EmergencyStop {
            q.push_back("Grbl 1.1h ['$' for help]".into());
        }
        Ok(())
    }

    fn read_line(&self) -> Result<Option<String>, String> {
        Ok(self.responses.lock().unwrap().pop_front())
    }
}

struct BenchRig {
    service: Arc<ApiService>,
    written_lines: Arc<Mutex<Vec<String>>>,
    written_realtime: Arc<Mutex<Vec<laser_device::RealtimeCommand>>>,
    connect_hook: Arc<Mutex<Option<Box<dyn Fn() + Send + Sync>>>>,
    _temp: tempfile::TempDir,
}

impl BenchRig {
    fn new(strict: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("hot.gcode"), HOT_GCODE).unwrap();
        let written_lines = Arc::new(Mutex::new(Vec::new()));
        let written_realtime = Arc::new(Mutex::new(Vec::new()));
        let connect_hook: Arc<Mutex<Option<Box<dyn Fn() + Send + Sync>>>> =
            Arc::new(Mutex::new(None));
        let wl = written_lines.clone();
        let wr = written_realtime.clone();
        let hook = connect_hook.clone();
        let factory: TransportFactory = Arc::new(move |_spec| {
            if let Some(cb) = hook.lock().unwrap().take() {
                cb();
            }
            Ok(Box::new(RecordedTransport {
                responses: Mutex::new(VecDeque::new()),
                written_lines: wl.clone(),
                written_realtime: wr.clone(),
                remaining: AtomicUsize::new(200_000),
            }) as Box<dyn laser_device::DeviceTransport>)
        });
        let db = Arc::new(Mutex::new(laser_runtime::RuntimeDb::open_memory().unwrap()));
        let service = ApiService::new(
            test_loopback_settings(),
            laser_contracts::builtin_material_library(),
        )
        .with_runtime_path(temp.path().to_path_buf())
        .with_generated_root(temp.path().to_path_buf())
        .with_preview_roots(vec![temp.path().to_path_buf()])
        .with_transport_factory(factory)
        .with_store(Arc::new(laser_runtime::MemoryStore::new()))
        .with_strict_mode(strict)
        .with_runtime_db(db.clone())
        .with_approval_service(Arc::new(
            approval::ApprovalService::new(db).with_ttl_seconds(120),
        ));
        Self {
            service: Arc::new(service),
            written_lines,
            written_realtime,
            connect_hook,
            _temp: temp,
        }
    }

    fn connect_and_set_dry_run(&self, enabled: bool) {
        self.service
            .set_laser_connected_spec(&laser_device::ConnectionSpec::Tcp {
                host: "127.0.0.1".into(),
                port: 23,
            });
        let (st, body) = self.service.dispatch_json(
            "POST",
            "/api/settings",
            &serde_json::json!({
                "laser_dry_run_enabled": enabled,
                "dry_run_max_feed_mm_min": 2000
            }),
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(st, 200, "{body}");
        assert_eq!(body["result"]["laser_dry_run_enabled"], enabled, "{body}");
        self.clear_written();
    }

    fn clear_written(&self) {
        self.written_lines.lock().unwrap().clear();
        self.written_realtime.lock().unwrap().clear();
    }

    fn put_workflow(&self, id: &str, status: &str, dry_run_breakpoint: bool) {
        let sha = hex::encode(sha2::Sha256::digest(HOT_GCODE.as_bytes()));
        let files = serde_json::json!({
            "gcode_file": "hot.gcode",
            "gcode_sha256": sha,
            "frame_mm": {"min_x": 0.0, "max_x": 10.0, "min_y": 0.0, "max_y": 10.0},
        });
        let mut send_result = serde_json::json!({
            "success": false,
            "target": "127.0.0.1:23",
            "lines_sent": 2,
            "lines_completed": 2,
            "resumable_from_line": 2,
            "resume_boundary_source": "device_hold_ln",
            "total_lines": 6,
            "can_resume": status == "cancelled",
        });
        if dry_run_breakpoint {
            send_result["dry_run"] = serde_json::json!(true);
        }
        self.service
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
                    "send_result": send_result,
                }),
            })
            .unwrap();
    }

    fn put_calibration(&self, id: &str) {
        let sha = hex::encode(sha2::Sha256::digest(HOT_GCODE.as_bytes()));
        let files = serde_json::json!({
            "gcode_file": "hot.gcode",
            "gcode_sha256": sha,
        });
        self.service
            .store
            .as_ref()
            .unwrap()
            .put(&laser_runtime::StoredRecord {
                kind: laser_runtime::RecordKind::Calibration,
                id: id.into(),
                status: Some("preview_ready".into()),
                payload: serde_json::json!({
                    "calibration_id": id,
                    "status": "preview_ready",
                    "material": "椴木",
                    "thickness_mm": 3.0,
                    "gcode_file": "hot.gcode",
                    "gcode_sha256": sha,
                    "artifacts": files,
                    "confirmation_snapshot": files,
                }),
            })
            .unwrap();
    }

    fn wait_idle(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.service.active_jobs.lock().unwrap().is_empty() {
            assert!(Instant::now() < deadline, "active_jobs 未在 5 秒内清空");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn assert_zero_device_writes(&self, context: &str) {
        assert!(
            self.written_lines.lock().unwrap().is_empty(),
            "{context}：不得向设备写入任何 G-code 行，实际：{:?}",
            *self.written_lines.lock().unwrap()
        );
        assert!(
            self.written_realtime.lock().unwrap().is_empty(),
            "{context}：不得向设备写入任何实时字节，实际：{:?}",
            *self.written_realtime.lock().unwrap()
        );
        assert!(
            self.service.active_jobs.lock().unwrap().is_empty(),
            "{context}：不得残留 active_jobs"
        );
    }
}

fn net_conn() -> serde_json::Value {
    serde_json::json!({
        "connection_mode": "network",
        "network_host": "127.0.0.1",
        "network_telnet_port": 23
    })
}

fn safe_conn() -> serde_json::Value {
    serde_json::json!({
        "connection_mode": "network",
        "host": "127.0.0.1",
        "telnet_port": 23
    })
}

fn merge(base: serde_json::Value, extra: serde_json::Value) -> serde_json::Value {
    let mut map = base.as_object().unwrap().clone();
    map.extend(extra.as_object().unwrap().clone());
    serde_json::Value::Object(map)
}

/// 核心漏洞复现：开空跑 → 关空跑 → 带 `X-Moss-Bench: dryrun` 发 `confirm_send`，
/// 修前会按正常功率写出 `S800`；修后必须返回 409 `dry_run_required` 且设备零写入。
#[test]
fn dryrun_tag_confirm_send_after_dry_run_disabled_returns_409_and_writes_zero_bytes() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    rig.connect_and_set_dry_run(false);
    rig.put_workflow("wf-dry-off", "preview_ready", false);

    let (status, body) = post_http(
        &rig.service,
        "/api/workflow",
        &merge(
            net_conn(),
            serde_json::json!({
                "action": "confirm_send",
                "workflow_id": "wf-dry-off",
                "confirmed": true
            }),
        ),
        Some("dryrun"),
        None,
    );
    rig.wait_idle();
    let written = rig.written_lines.lock().unwrap().clone();
    assert_eq!(
        status, 409,
        "空跑关闭后带 dryrun 标签发送必须 409（修前已写出刀路：{written:?}）: {body}"
    );
    assert_eq!(body["success"], false, "{body}");
    assert_eq!(body["detail"]["error_code"], "dry_run_required", "{body}");
    rig.assert_zero_device_writes("空跑关闭后带 dryrun confirm_send");
}

/// 所有运动、出光与发送入口在 `X-Moss-Bench: dryrun`（空跑关）返 409 `dry_run_required`，
/// 在 `X-Moss-Bench: readonly`（即使空跑开着）返 409 `bench_readonly_blocked`，且设备零写入。
#[test]
fn bench_tags_block_all_motion_and_send_entries_with_zero_writes() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(false);
    rig.put_workflow("wf-send", "preview_ready", false);
    rig.put_workflow("wf-resume", "cancelled", false);
    rig.put_calibration("cal-send");

    let cases: Vec<(&str, serde_json::Value)> = vec![
        (
            "/api/workflow",
            merge(
                net_conn(),
                serde_json::json!({"action": "confirm_send", "workflow_id": "wf-send", "confirmed": true}),
            ),
        ),
        (
            "/api/workflow",
            merge(
                net_conn(),
                serde_json::json!({"action": "send", "workflow_id": "wf-send", "confirmed": true}),
            ),
        ),
        (
            "/api/workflow",
            merge(
                net_conn(),
                serde_json::json!({"action": "resume", "workflow_id": "wf-resume", "confirmed": true}),
            ),
        ),
        (
            "/api/workflow",
            merge(
                net_conn(),
                serde_json::json!({"action": "frame", "workflow_id": "wf-send", "confirmed": true}),
            ),
        ),
        (
            "/api/text-task/send",
            merge(
                net_conn(),
                serde_json::json!({"workflow_id": "wf-send", "confirmed": true}),
            ),
        ),
        (
            "/api/material-lab/send",
            merge(
                net_conn(),
                serde_json::json!({"calibration_id": "cal-send", "confirmed": true}),
            ),
        ),
        (
            "/api/device/framing",
            merge(
                net_conn(),
                serde_json::json!({"min_x": 0, "max_x": 10, "min_y": 0, "max_y": 10, "feed_rate": 1000, "power": 0}),
            ),
        ),
        (
            "/api/device/pointer-fire",
            merge(
                net_conn(),
                serde_json::json!({"power": 5, "duration_ms": 50, "confirmed": true}),
            ),
        ),
        (
            "/api/device/link-check",
            merge(net_conn(), serde_json::json!({"confirmed": true})),
        ),
        (
            "/api/safe-action",
            merge(
                safe_conn(),
                serde_json::json!({"action": "relative_move", "x": 2, "y": 0, "confirmed": true}),
            ),
        ),
        (
            "/api/safe-action",
            merge(
                safe_conn(),
                serde_json::json!({"action": "absolute_move", "x": 0, "y": 0, "confirmed": true}),
            ),
        ),
        (
            "/api/safe-action",
            merge(
                safe_conn(),
                serde_json::json!({"action": "home", "confirmed": true}),
            ),
        ),
        (
            "/api/safe-action",
            merge(
                safe_conn(),
                serde_json::json!({"action": "unlock", "confirmed": true}),
            ),
        ),
        (
            "/api/safe-action",
            merge(
                safe_conn(),
                serde_json::json!({"action": "set_origin", "confirmed": true}),
            ),
        ),
        (
            "/api/safe-action",
            merge(
                safe_conn(),
                serde_json::json!({"action": "resume", "confirmed": true}),
            ),
        ),
        (
            "/api/safe-action",
            merge(
                safe_conn(),
                serde_json::json!({"action": "feed_override_plus_10"}),
            ),
        ),
    ];

    for (route, body) in &cases {
        let (st, resp) = post_http(&rig.service, route, body, Some("dryrun"), None);
        assert_eq!(st, 409, "dryrun off: {route} {body} => {resp}");
        assert_eq!(
            resp["detail"]["error_code"], "dry_run_required",
            "dryrun off: {route} {body} => {resp}"
        );
    }
    rig.assert_zero_device_writes("dryrun 全入口拦截");

    // 开启空跑后，readonly 标签仍必须全部返回 409 bench_readonly_blocked 且零写入
    rig.connect_and_set_dry_run(true);
    for (route, body) in &cases {
        let (st, resp) = post_http(&rig.service, route, body, Some("readonly"), None);
        assert_eq!(st, 409, "readonly: {route} {body} => {resp}");
        assert_eq!(
            resp["detail"]["error_code"], "bench_readonly_blocked",
            "readonly: {route} {body} => {resp}"
        );
    }
    rig.assert_zero_device_writes("readonly 全入口拦截");
}

/// TOCTOU：请求入口时空跑仍开启，但建连拿到传输句柄前空跑关闭/到期——
/// 发送、续雕（含普通断点，不能在 workflow.rs:1413 丢失要求）、走边框、点动、回零均必须返回 409 `dry_run_required` 且零字节写入。
#[test]
fn dryrun_tag_toctou_disabled_during_connect_blocks_all_paths_with_zero_writes() {
    let rig = BenchRig::new(false);
    rig.put_workflow("wf-toctou-send", "preview_ready", false);
    // 故意把 dry_run_breakpoint=false，验证 workflow.rs:1413 清掉并重算 _require_dry_run 时不丢掉 bench 要求
    rig.put_workflow("wf-toctou-resume", "cancelled", false);
    rig.put_calibration("cal-toctou");

    let paths: Vec<(&str, &str, serde_json::Value)> = vec![
        (
            "confirm_send",
            "/api/workflow",
            merge(
                net_conn(),
                serde_json::json!({"action": "confirm_send", "workflow_id": "wf-toctou-send", "confirmed": true}),
            ),
        ),
        (
            "resume",
            "/api/workflow",
            merge(
                net_conn(),
                serde_json::json!({"action": "resume", "workflow_id": "wf-toctou-resume", "confirmed": true}),
            ),
        ),
        (
            "material_lab_send",
            "/api/material-lab/send",
            merge(
                net_conn(),
                serde_json::json!({"calibration_id": "cal-toctou", "confirmed": true}),
            ),
        ),
        (
            "framing",
            "/api/device/framing",
            merge(
                net_conn(),
                serde_json::json!({"min_x": 0, "max_x": 10, "min_y": 0, "max_y": 10, "feed_rate": 1000, "power": 0}),
            ),
        ),
        (
            "relative_move",
            "/api/safe-action",
            merge(
                safe_conn(),
                serde_json::json!({"action": "relative_move", "x": 2, "y": 0, "confirmed": true}),
            ),
        ),
        (
            "home",
            "/api/safe-action",
            merge(
                safe_conn(),
                serde_json::json!({"action": "home", "confirmed": true}),
            ),
        ),
    ];

    for (label, route, body) in paths {
        rig.connect_and_set_dry_run(true);
        let svc = rig.service.clone();
        *rig.connect_hook.lock().unwrap() = Some(Box::new(move || {
            // 模拟建连间隙空跑关闭/到期（在 DryRunTransport::wrap 锁存之前）
            svc.dry_run.disable();
        }));
        let (st, resp) = post_http(&rig.service, route, &body, Some("dryrun"), None);
        rig.wait_idle();
        assert_eq!(st, 409, "TOCTOU {label}: 必须返回 409，实际 {st}: {resp}");
        assert_eq!(
            resp["detail"]["error_code"], "dry_run_required",
            "TOCTOU {label}: {resp}"
        );
        rig.assert_zero_device_writes(&format!("TOCTOU {label}"));
    }
}

/// 急停 0x18、软复位、关激光、只读 status、取消、连接检查在空跑关闭与 readonly 标签下必须照常放行；
/// 同时验证 `X-Moss-Bench: dryrun` 绝不授予严格模式权限。
#[test]
fn bench_tags_allow_estop_stop_cancel_status_and_never_grant_privilege() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(false);
    rig.put_workflow("wf-cancel-ok", "preview_ready", false);

    for tag in ["dryrun", "readonly"] {
        rig.clear_written();
        let (st, body) = post_http(
            &rig.service,
            "/api/safe-action",
            &merge(
                safe_conn(),
                serde_json::json!({"action": "emergency_stop", "confirmed": true}),
            ),
            Some(tag),
            None,
        );
        assert_eq!(st, 200, "{tag} emergency_stop 必须放行: {body}");
        assert!(
            rig.written_realtime
                .lock()
                .unwrap()
                .contains(&laser_device::RealtimeCommand::EmergencyStop),
            "{tag} emergency_stop 必须实际发出 0x18"
        );

        let (st, body) = post_http(
            &rig.service,
            "/api/safe-action",
            &merge(safe_conn(), serde_json::json!({"action": "status"})),
            Some(tag),
            None,
        );
        assert_eq!(st, 200, "{tag} status 必须放行: {body}");

        let (st, body) = post_http(
            &rig.service,
            "/api/safe-action",
            &merge(
                safe_conn(),
                serde_json::json!({"action": "laser_off", "confirmed": true}),
            ),
            Some(tag),
            None,
        );
        assert_eq!(st, 200, "{tag} laser_off 必须放行: {body}");
    }

    let (st, body) = post_http(
        &rig.service,
        "/api/workflow",
        &serde_json::json!({"action": "cancel", "workflow_id": "wf-cancel-ok"}),
        Some("dryrun"),
        None,
    );
    assert_eq!(st, 200, "dryrun cancel 必须放行: {body}");

    // 标签绝不授予严格模式权限（空跑开着但无桌面会话 -> 依然 403 strict_mode_blocked）
    let strict_rig = BenchRig::new(true);
    strict_rig.connect_and_set_dry_run(true);
    strict_rig.put_workflow("wf-strict", "preview_ready", false);
    let (st, body) = post_http(
        &strict_rig.service,
        "/api/workflow",
        &merge(
            net_conn(),
            serde_json::json!({"action": "confirm_send", "workflow_id": "wf-strict", "confirmed": true}),
        ),
        Some("dryrun"),
        None,
    );
    assert_eq!(
        st, 403,
        "严格模式下 dryrun 标签不得绕过桌面会话门禁: {body}"
    );
    assert_eq!(
        body["detail"]["error_code"], "strict_mode_blocked",
        "{body}"
    );
    strict_rig.assert_zero_device_writes("严格模式无桌面会话");
}

/// 不带 `X-Moss-Bench` 标签的正常请求行为完全不变；空跑关闭时正常发送写出真实功率，
/// 且无标签续雕空跑断点仍返回既有 400 `resume_from_dry_run_blocked`。
#[test]
fn requests_without_bench_tag_behave_unchanged() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(false);
    rig.put_workflow("wf-normal", "preview_ready", false);
    rig.put_workflow("wf-dry-bp", "cancelled", true);

    let (st, body) = post_http(
        &rig.service,
        "/api/workflow",
        &merge(
            net_conn(),
            serde_json::json!({"action": "confirm_send", "workflow_id": "wf-normal", "confirmed": true}),
        ),
        None,
        None,
    );
    assert_eq!(st, 200, "无标签发送应照常成功: {body}");
    let done = wait_for_status(&rig.service, "wf-normal", "completed");
    assert_eq!(done["result"]["status"], "completed", "{done}");
    rig.wait_idle();
    let lines = rig.written_lines.lock().unwrap().clone();
    assert!(
        lines.iter().any(|l| l.contains("S800")),
        "无标签正常发送应保留原始 S800 功率，实际：{lines:?}"
    );

    let (st, body) = post_http(
        &rig.service,
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action": "relative_move", "x": 2, "y": 0, "confirmed": true}),
        ),
        None,
        None,
    );
    assert_eq!(st, 200, "无标签点动应照常成功: {body}");

    // 无标签续雕空跑断点仍按 r112 返回 400 resume_from_dry_run_blocked
    rig.clear_written();
    let (st, body) = post_http(
        &rig.service,
        "/api/workflow",
        &merge(
            net_conn(),
            serde_json::json!({"action": "resume", "workflow_id": "wf-dry-bp", "confirmed": true}),
        ),
        None,
        None,
    );
    assert_eq!(st, 400, "无标签空跑断点续雕仍应 400: {body}");
    assert_eq!(
        body["detail"]["error_code"], "resume_from_dry_run_blocked",
        "{body}"
    );
    rig.assert_zero_device_writes("无标签空跑断点续雕");

    // 防御：客户端伪造 `_require_dry_run` 在不带标签时仍被丢弃（既有契约）
    let called = AtomicBool::new(false);
    *rig.connect_hook.lock().unwrap() = Some(Box::new(move || {
        called.store(true, Ordering::Release);
    }));
    rig.put_workflow("wf-spoof", "preview_ready", false);
    let (st, body) = post_http(
        &rig.service,
        "/api/workflow",
        &merge(
            net_conn(),
            serde_json::json!({
                "action": "confirm_send",
                "workflow_id": "wf-spoof",
                "confirmed": true,
                "_require_dry_run": true
            }),
        ),
        None,
        None,
    );
    assert_eq!(st, 200, "外部伪造 _require_dry_run 应被剔除: {body}");
    let done2 = wait_for_status(&rig.service, "wf-spoof", "completed");
    assert_eq!(done2["result"]["status"], "completed", "{done2}");
    rig.wait_idle();
}

/// 审批重放路径：带 `X-Moss-Bench: dryrun`（空跑关）或 `readonly` 调用 `/v1/approvals/{id}/approve`
/// 必须返回 409 且不消耗审批（仍为 `pending`）；建连间隙空跑关闭时嵌套重放也保留标签并拦截零写入。
#[test]
fn bench_tags_block_approval_replay_without_consuming_approval() {
    let rig = BenchRig::new(true);
    let desktop_token = rig.service.enable_desktop_session().unwrap();
    rig.connect_and_set_dry_run(false);
    rig.put_workflow("wf-apr-bench", "preview_ready", false);

    // 经配对局域网创建一条待审批的 WorkflowConfirmSend
    let (create_st, create_body) = rig.service.dispatch_json(
        "POST",
        "/api/workflow",
        &merge(
            net_conn(),
            serde_json::json!({
                "action": "confirm_send",
                "workflow_id": "wf-apr-bench",
                "confirmed": true
            }),
        ),
        laser_contracts::CallerContext::Lan {
            pairing_id: "pair-bench-1".into(),
        },
    );
    assert_eq!(create_st, 202, "应创建待审批: {create_body}");
    let approval_id = create_body["result"]["approval_id"]
        .as_str()
        .expect("approval_id")
        .to_owned();
    let stored = rig
        .service
        .approvals
        .as_ref()
        .unwrap()
        .get(&approval_id)
        .unwrap();
    let digest = stored.digest.clone();

    // 1) 空跑关闭时带 dryrun 标签批准 -> 409 dry_run_required，审批仍 pending，零写入
    let (st, body) = post_http(
        &rig.service,
        &format!("/v1/approvals/{approval_id}/approve"),
        &serde_json::json!({"digest": digest}),
        Some("dryrun"),
        Some(&desktop_token),
    );
    assert_eq!(st, 409, "空跑关闭带 dryrun 批准必须 409: {body}");
    assert_eq!(body["detail"]["error_code"], "dry_run_required", "{body}");
    assert_eq!(
        rig.service
            .approvals
            .as_ref()
            .unwrap()
            .get(&approval_id)
            .unwrap()
            .status,
        laser_contracts::ApprovalStatus::Pending
    );
    rig.assert_zero_device_writes("审批 dryrun 拒绝");

    // 2) 空跑开启时带 readonly 标签批准 -> 409 bench_readonly_blocked，审批仍 pending，零写入
    rig.connect_and_set_dry_run(true);
    let (st, body) = post_http(
        &rig.service,
        &format!("/v1/approvals/{approval_id}/approve"),
        &serde_json::json!({"digest": digest}),
        Some("readonly"),
        Some(&desktop_token),
    );
    assert_eq!(st, 409, "readonly 批准必须 409: {body}");
    assert_eq!(
        body["detail"]["error_code"], "bench_readonly_blocked",
        "{body}"
    );
    assert_eq!(
        rig.service
            .approvals
            .as_ref()
            .unwrap()
            .get(&approval_id)
            .unwrap()
            .status,
        laser_contracts::ApprovalStatus::Pending
    );
    rig.assert_zero_device_writes("审批 readonly 拒绝");

    // 3) 空跑开启进入批准，但建连前关闭（TOCTOU）-> 嵌套 execute_approval 继承 dryrun 标签并拦截 409，零写入
    let svc = rig.service.clone();
    *rig.connect_hook.lock().unwrap() = Some(Box::new(move || {
        svc.dry_run.disable();
    }));
    let (st, body) = post_http(
        &rig.service,
        &format!("/v1/approvals/{approval_id}/approve"),
        &serde_json::json!({"digest": digest}),
        Some("dryrun"),
        Some(&desktop_token),
    );
    rig.wait_idle();
    assert_eq!(st, 409, "审批重放 TOCTOU 必须 409: {body}");
    assert_eq!(body["detail"]["error_code"], "dry_run_required", "{body}");
    rig.assert_zero_device_writes("审批重放 TOCTOU");
}

/// 建连并锁存 `DryRunTransport` 之后再关闭空跑开关：已锁存的该次发送仍全程强制 `S0`，绝不写出 `S800`。
#[test]
fn dryrun_tag_latched_during_connect_stays_s0_even_if_disabled_after_latch() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("hot.gcode"), HOT_GCODE).unwrap();
    let written = Arc::new(Mutex::new(Vec::<String>::new()));
    let svc_slot: Arc<Mutex<Option<Arc<ApiService>>>> = Arc::new(Mutex::new(None));

    struct DisableOnFirstWriteTransport {
        responses: Mutex<VecDeque<String>>,
        written: Arc<Mutex<Vec<String>>>,
        svc_slot: Arc<Mutex<Option<Arc<ApiService>>>>,
        disabled_once: AtomicBool,
    }
    impl laser_device::DeviceTransport for DisableOnFirstWriteTransport {
        fn write_line(&self, line: &str) -> Result<(), String> {
            // 建连并包裹 DryRunTransport（已锁存）之后、首行握手写出时关闭空跑开关
            if !self.disabled_once.swap(true, Ordering::AcqRel)
                && let Some(svc) = self.svc_slot.lock().unwrap().as_ref()
            {
                svc.dry_run.disable();
            }
            self.written.lock().unwrap().push(line.to_string());
            let mut q = self.responses.lock().unwrap();
            if line == "$$" {
                q.extend(["$30=1000", "$32=1", "$130=300", "$131=200", "ok"].map(str::to_owned));
            } else {
                q.push_back("ok".into());
            }
            Ok(())
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            if cmd == laser_device::RealtimeCommand::StatusQuery {
                self.responses
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0.000,0.000,0.000|FS:0,0>".into());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(self.responses.lock().unwrap().pop_front())
        }
    }

    let wl = written.clone();
    let slot_for_factory = svc_slot.clone();
    let factory: TransportFactory = Arc::new(move |_| {
        Ok(Box::new(DisableOnFirstWriteTransport {
            responses: Mutex::new(VecDeque::new()),
            written: wl.clone(),
            svc_slot: slot_for_factory.clone(),
            disabled_once: AtomicBool::new(false),
        }) as Box<dyn laser_device::DeviceTransport>)
    });
    let service = Arc::new(
        ApiService::new(
            test_loopback_settings(),
            laser_contracts::builtin_material_library(),
        )
        .with_runtime_path(temp.path().to_path_buf())
        .with_generated_root(temp.path().to_path_buf())
        .with_preview_roots(vec![temp.path().to_path_buf()])
        .with_transport_factory(factory)
        .with_store(Arc::new(laser_runtime::MemoryStore::new())),
    );
    *svc_slot.lock().unwrap() = Some(service.clone());
    service.set_laser_connected_spec(&laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 23,
    });
    let (st, _) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": true, "dry_run_max_feed_mm_min": 2000}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200);
    let sha = hex::encode(sha2::Sha256::digest(HOT_GCODE.as_bytes()));
    let files = serde_json::json!({"gcode_file": "hot.gcode", "gcode_sha256": sha});
    service
        .store
        .as_ref()
        .unwrap()
        .put(&laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-latched".into(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-latched",
                "status": "preview_ready",
                "material": "椴木",
                "thickness_mm": 3.0,
                "artifacts": files,
                "confirmation_snapshot": files,
            }),
        })
        .unwrap();

    let (st, body) = post_http(
        &service,
        "/api/workflow",
        &merge(
            net_conn(),
            serde_json::json!({"action": "confirm_send", "workflow_id": "wf-latched", "confirmed": true}),
        ),
        Some("dryrun"),
        None,
    );
    assert_eq!(st, 200, "已锁存空跑策略的任务应安全完成: {body}");
    let done = wait_for_status(&service, "wf-latched", "completed");
    assert_eq!(done["result"]["status"], "completed", "{done}");
    let lines = written.lock().unwrap().clone();
    assert!(
        lines.iter().any(|l| l.contains("X10")),
        "应已执行刀路：{lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.contains("S800")),
        "锁存后关开关绝不得出现 S800：{lines:?}"
    );
    assert!(!service.is_dry_run_active(), "空跑开关确实已在发送中途关闭");
}

/// 运行中任务上的实时动作：在非空跑活动任务上发带 `X-Moss-Bench: dryrun` 的倍率（即使此时开了空跑）
/// 必须被锁存检查拒绝 409 `dry_run_required`；走边框暂停后关空跑，`resume` 被拒 409，而 `pause` / `stop_framing` / `emergency_stop` 照常放行。
#[test]
fn dryrun_tag_checks_latched_policy_on_active_job_overrides_and_framing_control() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(false);

    // 1) 登记一条“非空跑”活动任务（未锁存 DryRunTransport），随后开启空跑开关；
    //    带 dryrun 标签对其发实时倍率必须因底层传输未锁存空跑而被 409 dry_run_required 拒绝
    let raw_non_dry: Arc<dyn laser_device::DeviceTransport> = Arc::new(RecordedTransport {
        responses: Mutex::new(VecDeque::new()),
        written_lines: rig.written_lines.clone(),
        written_realtime: rig.written_realtime.clone(),
        remaining: AtomicUsize::new(100),
    });
    let non_dry_job = Arc::new(ActiveJob {
        workflow_id: "wf-manual-live".into(),
        mode: "network",
        target: "127.0.0.1:23".into(),
        cancel: laser_device::CancellationToken::default(),
        progress: Arc::new(laser_device::JobProgress::default()),
        transport: raw_non_dry,
        started_at: Instant::now(),
        spec: Some(laser_device::ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 23,
        }),
    });
    rig.service
        .active_jobs
        .lock()
        .unwrap()
        .insert("wf-manual-live".into(), non_dry_job);

    rig.connect_and_set_dry_run(true);
    let (st, body) = post_http(
        &rig.service,
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action": "feed_override_plus_10"}),
        ),
        Some("dryrun"),
        None,
    );
    assert_eq!(st, 409, "对非空跑任务发 dryrun 倍率必须 409: {body}");
    assert_eq!(body["detail"]["error_code"], "dry_run_required", "{body}");
    assert!(
        rig.written_realtime.lock().unwrap().is_empty(),
        "被拒绝的倍率不得写入实时字节"
    );

    // 急停照常放行并写出 0x18
    let (st, body) = post_http(
        &rig.service,
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action": "emergency_stop", "confirmed": true}),
        ),
        Some("dryrun"),
        None,
    );
    assert_eq!(st, 200, "急停必须放行: {body}");
    assert!(
        rig.written_realtime
            .lock()
            .unwrap()
            .contains(&laser_device::RealtimeCommand::EmergencyStop)
    );
    rig.service.active_jobs.lock().unwrap().clear();
    rig.clear_written();

    // 2) 登记一条锁存了空跑的走边框作业，随后关掉空跑开关：
    //    pause 与 stop_framing 必须照常放行，resume 必须返回 409 dry_run_required
    let dry_transport: Arc<dyn laser_device::DeviceTransport> =
        Arc::new(laser_device::DryRunTransport::with_policy(
            RecordedTransport {
                responses: Mutex::new(VecDeque::new()),
                written_lines: rig.written_lines.clone(),
                written_realtime: rig.written_realtime.clone(),
                remaining: AtomicUsize::new(100),
            },
            laser_device::DryRunPolicy::new(2000),
        ));
    let framing_job = Arc::new(ActiveJob {
        workflow_id: "framing-test-1".into(),
        mode: "network",
        target: "127.0.0.1:23".into(),
        cancel: laser_device::CancellationToken::default(),
        progress: Arc::new(laser_device::JobProgress::default()),
        transport: dry_transport,
        started_at: Instant::now(),
        spec: Some(laser_device::ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 23,
        }),
    });
    rig.service
        .active_jobs
        .lock()
        .unwrap()
        .insert("framing-test-1".into(), framing_job);
    rig.connect_and_set_dry_run(false);

    let (st, body) = post_http(
        &rig.service,
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action": "pause", "job_id": "framing-test-1"}),
        ),
        Some("dryrun"),
        None,
    );
    assert_eq!(st, 200, "空跑关闭后 pause 必须放行: {body}");

    let (st, body) = post_http(
        &rig.service,
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action": "resume", "job_id": "framing-test-1", "confirmed": true}),
        ),
        Some("dryrun"),
        None,
    );
    assert_eq!(st, 409, "空跑关闭后 framing resume 必须 409: {body}");
    assert_eq!(body["detail"]["error_code"], "dry_run_required", "{body}");
    assert!(
        !rig.written_realtime
            .lock()
            .unwrap()
            .contains(&laser_device::RealtimeCommand::Resume),
        "被拒的 resume 不得发出 ~ 字节"
    );

    let (st, body) = post_http(
        &rig.service,
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action": "stop_framing", "job_id": "framing-test-1"}),
        ),
        Some("dryrun"),
        None,
    );
    assert_eq!(st, 200, "空跑关闭后 stop_framing 必须放行: {body}");
    rig.service.active_jobs.lock().unwrap().clear();
}
