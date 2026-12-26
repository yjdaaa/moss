//! `X-Moss-Bench: dryrun | readonly` 后端收紧门禁与 TOCTOU 防护测试（2026-12-25，技术书 r140）。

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
        assert!(
            self.service.uncertain_jobs.lock().unwrap().is_empty(),
            "{context}：不得残留 uncertain_jobs"
        );
        assert!(
            self.service
                .launching_workflows
                .lock()
                .unwrap()
                .active
                .is_empty(),
            "{context}：不得残留 launching_workflows"
        );
    }

    fn assert_workflow_status(&self, id: &str, expected: &str) {
        let rec = self
            .service
            .store
            .as_ref()
            .unwrap()
            .get(laser_runtime::RecordKind::Workflow, id)
            .unwrap()
            .expect("workflow exists");
        assert_eq!(
            rec.payload["status"], expected,
            "被拒绝后 workflow {id} 状态不得被篡改，实际：{}",
            rec.payload["status"]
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
    rig.assert_workflow_status("wf-dry-off", "preview_ready");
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
    rig.assert_workflow_status("wf-send", "preview_ready");
    rig.assert_workflow_status("wf-resume", "cancelled");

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
    rig.assert_workflow_status("wf-send", "preview_ready");
    rig.assert_workflow_status("wf-resume", "cancelled");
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
        let id = begin_run(&rig.service);
        rig.clear_written();
        let svc = rig.service.clone();
        *rig.connect_hook.lock().unwrap() = Some(Box::new(move || {
            // 模拟建连间隙空跑关闭/到期（在 DryRunTransport::wrap 锁存之前）
            svc.dry_run.disable();
        }));
        let (st, resp) = post_http(&rig.service, route, &body, Some(&bench_tag(&id)), None);
        rig.wait_idle();
        assert_eq!(st, 409, "TOCTOU {label}: 必须返回 409，实际 {st}: {resp}");
        assert_eq!(
            resp["detail"]["error_code"], "dry_run_required",
            "TOCTOU {label}: {resp}"
        );
        rig.assert_zero_device_writes(&format!("TOCTOU {label}"));
    }
    rig.assert_workflow_status("wf-toctou-send", "preview_ready");
    rig.assert_workflow_status("wf-toctou-resume", "cancelled");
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
    let id = begin_run(&strict_rig.service);
    strict_rig.clear_written();
    let (st, body) = post_http(
        &strict_rig.service,
        "/api/workflow",
        &merge(
            net_conn(),
            serde_json::json!({"action": "confirm_send", "workflow_id": "wf-strict", "confirmed": true}),
        ),
        Some(&bench_tag(&id)),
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

    rig.service
        .set_laser_connected_spec(&laser_device::ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 24,
        });
    let other = begin_run(&rig.service);
    rig.clear_written();
    let (st, body) = post_http(
        &rig.service,
        &format!("/v1/approvals/{approval_id}/approve"),
        &serde_json::json!({"digest":digest}),
        Some(&bench_tag(&other)),
        Some(&desktop_token),
    );
    assert_eq!(st, 409, "{body}");
    assert_eq!(body["detail"]["error_code"], "bench_run_target_mismatch");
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
    rig.assert_zero_device_writes("设备不匹配的空跑授权不得消耗审批");
    rig.connect_and_set_dry_run(true);
    // 3) 空跑开启进入批准，但建连前关闭（TOCTOU）-> 嵌套 execute_approval 继承 dryrun 标签并拦截 409，零写入
    let id = begin_run(&rig.service);
    rig.clear_written();
    let svc = rig.service.clone();
    *rig.connect_hook.lock().unwrap() = Some(Box::new(move || {
        svc.dry_run.disable();
    }));
    let (st, body) = post_http(
        &rig.service,
        &format!("/v1/approvals/{approval_id}/approve"),
        &serde_json::json!({"digest": digest}),
        Some(&bench_tag(&id)),
        Some(&desktop_token),
    );
    rig.wait_idle();
    assert_eq!(st, 409, "审批重放 TOCTOU 必须 409: {body}");
    assert_eq!(body["detail"]["error_code"], "dry_run_required", "{body}");
    rig.assert_zero_device_writes("审批重放 TOCTOU");
}

/// 建连并锁存 `DryRunTransport` 之后再关闭空跑开关：已锁存的该次发送仍全程强制 `S0`，绝不写出 `S800`。
#[test]
fn untagged_latched_during_connect_stays_s0_even_if_disabled_after_latch() {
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
        None,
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
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    rig.clear_written();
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
        Some(&bench_tag(&id)),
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
    rig.clear_written();

    // 3) 空跑开着，但走边框启动时没锁定空跑：带 dryrun 标签的 resume 一律拒绝，绝不发 ~。
    //    带光的先被“全程不出光”核对拦下；零功率的过得了那一关，必须由 control_framing 内的锁存复核拦截
    for (zero_power, status, code) in [
        (false, 400, "framing_resume_not_dark"),
        (true, 409, "dry_run_required"),
    ] {
        let progress = laser_device::JobProgress::default();
        progress.zero_power.store(zero_power, Ordering::Release);
        let manual_framing_job = Arc::new(ActiveJob {
            workflow_id: "framing-manual-1".into(),
            mode: "network",
            target: "127.0.0.1:23".into(),
            cancel: laser_device::CancellationToken::default(),
            progress: Arc::new(progress),
            transport: Arc::new(RecordedTransport {
                responses: Mutex::new(VecDeque::new()),
                written_lines: rig.written_lines.clone(),
                written_realtime: rig.written_realtime.clone(),
                remaining: AtomicUsize::new(100),
            }),
            started_at: Instant::now(),
            spec: Some(laser_device::ConnectionSpec::Tcp {
                host: "127.0.0.1".into(),
                port: 23,
            }),
        });
        rig.connect_and_set_dry_run(true);
        let id = begin_run(&rig.service);
        rig.clear_written();
        rig.service
            .active_jobs
            .lock()
            .unwrap()
            .insert("framing-manual-1".into(), manual_framing_job);

        let (st, body) = post_http(
            &rig.service,
            "/api/safe-action",
            &merge(
                safe_conn(),
                serde_json::json!({"action": "resume", "job_id": "framing-manual-1", "confirmed": true}),
            ),
            Some(&bench_tag(&id)),
            None,
        );
        assert_eq!(st, status, "zero_power={zero_power}: {body}");
        assert_eq!(body["detail"]["error_code"], code, "{body}");
        assert!(
            !rig.written_realtime
                .lock()
                .unwrap()
                .contains(&laser_device::RealtimeCommand::Resume),
            "zero_power={zero_power}：被拒的 resume 不得发出 ~ 字节"
        );
        rig.service.active_jobs.lock().unwrap().clear();
    }
}

/// 续修 #1：严格模式 + 空跑开时，带 `X-Moss-Bench` 标签且会触发审批的运动/发送请求不得创建审批
/// （防止审批记录丢掉标签，空跑到期后桌面正常批准变成真出光），直接返回 409 `bench_approval_not_supported`。
#[test]
fn bench_tag_strict_mode_rejects_creating_approval_with_409_bench_approval_not_supported() {
    let rig = BenchRig::new(true);
    rig.connect_and_set_dry_run(true);
    rig.put_workflow("wf-strict-lan", "preview_ready", false);
    rig.put_calibration("cal-strict-lan");

    let lan_ctx = laser_contracts::CallerContext::Lan {
        pairing_id: "pair-lan-1".into(),
    };
    let cases: Vec<(&str, serde_json::Value)> = vec![
        (
            "/api/workflow",
            merge(
                net_conn(),
                serde_json::json!({"action": "confirm_send", "workflow_id": "wf-strict-lan", "confirmed": true}),
            ),
        ),
        (
            "/api/material-lab/send",
            merge(
                net_conn(),
                serde_json::json!({"calibration_id": "cal-strict-lan", "confirmed": true}),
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
            "/api/safe-action",
            merge(
                safe_conn(),
                serde_json::json!({"action": "relative_move", "x": 2, "y": 0, "confirmed": true}),
            ),
        ),
    ];

    for (route, body) in &cases {
        let id = begin_run(&rig.service);
        rig.clear_written();
        let payload = body.to_string();
        let req = format!(
            "POST {route} HTTP/1.1\r\nHost: localhost\r\nX-Moss-Bench: dryrun\r\nX-Moss-Bench-Run: {id}\r\nContent-Length: {}\r\n\r\n{payload}",
            payload.len()
        );
        let raw = rig
            .service
            .route_http_wire(req.as_bytes(), true, "127.0.0.1", Some(lan_ctx.clone()))
            .into_bytes();
        let (st, resp) = parse_http_status_and_json(&raw);
        assert_eq!(
            st, 409,
            "严格模式带 dryrun 标签不得创建审批: {route} => {resp}"
        );
        assert_eq!(
            resp["detail"]["error_code"], "bench_approval_not_supported",
            "{route} => {resp}"
        );
    }
    let approvals = rig
        .service
        .approvals
        .as_ref()
        .unwrap()
        .list(None, 50)
        .unwrap();
    assert!(
        approvals.is_empty(),
        "绝不得创建任何审批记录，实际：{approvals:?}"
    );
    rig.assert_zero_device_writes("严格模式带 dryrun 标签拒建审批");
}

/// 续修 #3：`X-Moss-Bench` 头存在但值未知、为空或出现多个头时，对运动/发送类请求返回 400 `bench_tag_invalid` 且设备零写入；
/// 急停、停止、取消、只读 `status` 与生成照常放行；开关空跑仍被拒绝。
#[test]
fn invalid_or_duplicate_bench_header_blocks_motion_with_400_and_allows_stop_and_readonly() {
    let rig = BenchRig::new(false);
    let desktop_token = rig.service.enable_desktop_session().unwrap();
    rig.connect_and_set_dry_run(true);
    rig.put_workflow("wf-bad-hdr", "preview_ready", false);

    let send_raw = |route: &str, body: &serde_json::Value, extra_headers: &str| {
        let payload = body.to_string();
        let req = format!(
            "POST {route} HTTP/1.1\r\nHost: localhost\r\n{extra_headers}Content-Length: {}\r\n\r\n{payload}",
            payload.len()
        );
        parse_http_status_and_json(&rig.service.handle_http(req.as_bytes()))
    };

    let bad_headers = [
        ("typo", "X-Moss-Bench: dry-run\r\n"),
        ("empty", "X-Moss-Bench:   \r\n"),
        (
            "dup_same",
            "X-Moss-Bench: dryrun\r\nX-Moss-Bench: dryrun\r\n",
        ),
        (
            "dup_diff",
            "X-Moss-Bench: dryrun\r\nX-Moss-Bench: readonly\r\n",
        ),
        ("comma_multi", "X-Moss-Bench: dryrun, readonly\r\n"),
    ];

    let motion_cases: Vec<(&str, serde_json::Value)> = vec![
        (
            "/api/workflow",
            merge(
                net_conn(),
                serde_json::json!({"action": "confirm_send", "workflow_id": "wf-bad-hdr", "confirmed": true}),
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
            "/api/safe-action",
            merge(
                safe_conn(),
                serde_json::json!({"action": "relative_move", "x": 2, "y": 0, "confirmed": true}),
            ),
        ),
    ];

    for (label, hdr) in bad_headers {
        for (route, body) in &motion_cases {
            let (st, resp) = send_raw(route, body, hdr);
            assert_eq!(st, 400, "非法头 {label} 在 {route} 必须返 400: {resp}");
            assert_eq!(
                resp["detail"]["error_code"], "bench_tag_invalid",
                "非法头 {label} 在 {route}: {resp}"
            );
        }
        // 非法标签同样不能开关空跑设置
        let (st, resp) = send_raw(
            "/api/settings",
            &serde_json::json!({"laser_dry_run_enabled": false}),
            &format!("X-Moss-Desktop-Session: {desktop_token}\r\n{hdr}"),
        );
        assert_eq!(st, 403, "非法头 {label} 不得开关空跑: {resp}");
        assert_eq!(
            resp["detail"]["error_code"], "bench_cannot_toggle_dry_run",
            "{label}: {resp}"
        );
    }
    rig.assert_zero_device_writes("非法/重复 X-Moss-Bench 拦截");

    // 急停、只读 status、关激光、取消在非法头下照常放行
    let (st, body) = send_raw(
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action": "emergency_stop", "confirmed": true}),
        ),
        "X-Moss-Bench: dry-run\r\n",
    );
    assert_eq!(st, 200, "非法头急停必须照常放行: {body}");
    assert!(
        rig.written_realtime
            .lock()
            .unwrap()
            .contains(&laser_device::RealtimeCommand::EmergencyStop)
    );

    let (st, body) = send_raw(
        "/api/safe-action",
        &merge(safe_conn(), serde_json::json!({"action": "status"})),
        "X-Moss-Bench: dry-run\r\n",
    );
    assert_eq!(st, 200, "非法头 status 必须照常放行: {body}");

    let (st, body) = send_raw(
        "/api/workflow",
        &serde_json::json!({"action": "cancel", "workflow_id": "wf-bad-hdr"}),
        "X-Moss-Bench: dry-run\r\n",
    );
    assert_eq!(st, 200, "非法头 cancel 必须照常放行: {body}");
}

/// 续修 #4：持久长连接复用分支（`!has_custom_transport_factory`：`open_or_checkout_device_transport` 与
/// `safe_action` 借出已有 `persistent_session`）的建连间隙 TOCTOU 复核：
/// 利用 `target_open_mutex` 确定性停住入口通过后的请求，期间关闭空跑，再放行借出长连接，
/// 必须返回 409 `dry_run_required`、零字节写入持久句柄、无残留活动/待确认/预约任务且预览状态不变。
#[test]
fn dryrun_tag_persistent_session_reuse_toctou_blocks_with_zero_writes() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("hot.gcode"), HOT_GCODE).unwrap();
    let written_lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let written_realtime = Arc::new(Mutex::new(Vec::<laser_device::RealtimeCommand>::new()));
    let wl = written_lines.clone();
    let wr = written_realtime.clone();
    let factory: TransportFactory = Arc::new(move |_spec| {
        Ok(Box::new(RecordedTransport {
            responses: Mutex::new(VecDeque::new()),
            written_lines: wl.clone(),
            written_realtime: wr.clone(),
            remaining: AtomicUsize::new(200_000),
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
        .with_persistent_transport_factory(factory)
        .with_store(Arc::new(laser_runtime::MemoryStore::new())),
    );
    let spec = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 23,
    };
    let target = spec.canonical_target_key();
    service.set_laser_connected_spec(&spec);

    let sha = hex::encode(sha2::Sha256::digest(HOT_GCODE.as_bytes()));
    let files = serde_json::json!({
        "gcode_file": "hot.gcode",
        "gcode_sha256": sha,
        "frame_mm": {"min_x": 0.0, "max_x": 10.0, "min_y": 0.0, "max_y": 10.0},
    });
    service
        .store
        .as_ref()
        .unwrap()
        .put(&laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-persist-toctou".into(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-persist-toctou",
                "status": "preview_ready",
                "material": "椴木",
                "thickness_mm": 3.0,
                "artifacts": files,
                "confirmation_snapshot": files,
            }),
        })
        .unwrap();

    let paths: Vec<(&str, &str, serde_json::Value)> = vec![
        (
            "persistent_confirm_send",
            "/api/workflow",
            merge(
                net_conn(),
                serde_json::json!({"action": "confirm_send", "workflow_id": "wf-persist-toctou", "confirmed": true}),
            ),
        ),
        (
            "persistent_framing",
            "/api/device/framing",
            merge(
                net_conn(),
                serde_json::json!({"min_x": 0, "max_x": 10, "min_y": 0, "max_y": 10, "feed_rate": 1000, "power": 0}),
            ),
        ),
        (
            "persistent_relative_move",
            "/api/safe-action",
            merge(
                safe_conn(),
                serde_json::json!({"action": "relative_move", "x": 2, "y": 0, "confirmed": true}),
            ),
        ),
    ];

    for (label, route, body) in paths {
        // 先放入一条真实的持久长连接会话并开启空跑
        let raw_persistent: Arc<dyn laser_device::DeviceTransport> = Arc::new(RecordedTransport {
            responses: Mutex::new(VecDeque::new()),
            written_lines: written_lines.clone(),
            written_realtime: written_realtime.clone(),
            remaining: AtomicUsize::new(200_000),
        });
        service.store_persistent_session(crate::service::PersistentTargetSession {
            target_key: crate::machine_profiles::connection_target_key(&spec),
            canonical_target: target.clone(),
            raw_transport: raw_persistent,
            deferred_handshake: false,
        });
        let (st, _) = service.dispatch_json(
            "POST",
            "/api/settings",
            &serde_json::json!({"laser_dry_run_enabled": true, "dry_run_max_feed_mm_min": 2000}),
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(st, 200);
        let id = begin_run(&service);
        written_lines.lock().unwrap().clear();
        written_realtime.lock().unwrap().clear();

        // 持住 target_open_mutex，让请求通过入口门禁后确定性停在建连锁前
        let open_mutex = crate::target_open_mutex(&service.target_open_locks, &target);
        let guard = open_mutex.lock().unwrap();
        let svc_for_thread = service.clone();
        let route_owned = route.to_owned();
        let body_owned = body.clone();
        let handle = std::thread::spawn(move || {
            post_http(
                &svc_for_thread,
                &route_owned,
                &body_owned,
                Some(&bench_tag(&id)),
                None,
            )
        });
        // 等待请求登记启动预约（已过入口门禁，正等 target_open_mutex）
        let deadline = Instant::now() + Duration::from_secs(5);
        while service
            .launching_workflows
            .lock()
            .unwrap()
            .active
            .is_empty()
        {
            assert!(
                Instant::now() < deadline,
                "{label}: 请求未在预期时间内到达建连锁"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        // 在借出持久长连接并包裹 DryRunTransport 之前关闭空跑开关
        service.dry_run.disable();
        drop(guard);

        let (resp_st, resp_body) = handle.join().unwrap();
        assert_eq!(
            resp_st, 409,
            "{label} 持久长连接 TOCTOU 必须返回 409: {resp_body}"
        );
        assert_eq!(
            resp_body["detail"]["error_code"], "dry_run_required",
            "{label}: {resp_body}"
        );
        assert!(
            written_lines.lock().unwrap().is_empty(),
            "{label}: 持久长连接不得写入任何 G-code 行，实际：{:?}",
            *written_lines.lock().unwrap()
        );
        assert!(
            written_realtime.lock().unwrap().is_empty(),
            "{label}: 持久长连接不得写入任何实时字节"
        );
        assert!(service.active_jobs.lock().unwrap().is_empty());
        assert!(service.uncertain_jobs.lock().unwrap().is_empty());
        assert!(
            service
                .launching_workflows
                .lock()
                .unwrap()
                .active
                .is_empty()
        );
    }

    let rec = service
        .store
        .as_ref()
        .unwrap()
        .get(laser_runtime::RecordKind::Workflow, "wf-persist-toctou")
        .unwrap()
        .unwrap();
    assert_eq!(rec.payload["status"], "preview_ready");
}

/// M1：`/api/system/info` 与 `POST /api/settings` 必须声明 `laser_bench_run_lease: true`，
/// 供新 L2 脚本与统一命令识别后端是否支持强制空跑门禁，拒绝误连旧版 MOSS。
#[test]
fn system_info_and_settings_report_laser_bench_run_lease_true() {
    let rig = BenchRig::new(false);
    let (info_st, info_body) = rig.service.dispatch_json(
        "GET",
        "/api/system/info",
        &serde_json::Value::Null,
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(info_st, 200, "{info_body}");
    assert_eq!(
        info_body["result"]["laser_bench_run_lease"], true,
        "/api/system/info 必须显式返回 laser_bench_run_lease: true: {info_body}"
    );

    rig.service
        .set_laser_connected_spec(&laser_device::ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 23,
        });
    let (set_st, set_body) = rig.service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": true}),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(set_st, 200, "{set_body}");
    assert_eq!(
        set_body["result"]["laser_bench_run_lease"], true,
        "/api/settings 必须显式返回 laser_bench_run_lease: true: {set_body}"
    );
}

fn run_request(svc: &ApiService, action: &str, id: Option<&str>) -> (u16, serde_json::Value) {
    let tag = id.map(|id| format!("dryrun\r\nX-Moss-Bench-Run: {id}"));
    post_http(
        svc,
        &format!("/api/bench/run/{action}"),
        &serde_json::json!({}),
        Some(tag.as_deref().unwrap_or("dryrun")),
        None,
    )
}

fn begin_run(svc: &ApiService) -> String {
    let (status, data) = run_request(svc, "start", None);
    assert_eq!(status, 200, "{data}");
    data["result"]["run_id"].as_str().unwrap().to_owned()
}

fn bench_tag(id: &str) -> String {
    format!("dryrun\r\nX-Moss-Bench-Run: {id}")
}

fn assert_revoked(rig: &BenchRig, id: &str, reason: &str) {
    let (st, data) = run_request(&rig.service, "status", Some(id));
    assert_eq!(st, 200, "{data}");
    assert_eq!(data["result"]["valid"], false, "{data}");
    assert_eq!(data["result"]["reason"], reason, "{data}");
    assert_eq!(run_request(&rig.service, "heartbeat", Some(id)).0, 409);
    rig.clear_written();
    let (st, body) = post_http(
        &rig.service,
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action":"home","confirmed":true}),
        ),
        Some(&bench_tag(id)),
        None,
    );
    assert_eq!(st, 409, "{body}");
    rig.assert_zero_device_writes("作废后回零");
}

#[test]
fn bench_run_requires_id_even_with_switch_on() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let (st, data) = post_http(
        &rig.service,
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action":"home","confirmed":true}),
        ),
        Some("dryrun"),
        None,
    );
    assert_eq!(st, 409, "{data}");
    assert_eq!(data["detail"]["error_code"], "bench_run_required");
    rig.assert_zero_device_writes("缺授权");
    let id = begin_run(&rig.service);
    rig.clear_written();
    for header in [
        format!("{}\r\nX-Moss-Bench-Run: {id}", bench_tag(&id)),
        bench_tag("bad"),
        bench_tag(&format!("{id},{id}")),
    ] {
        let (st, body) = post_http(
            &rig.service,
            "/api/safe-action",
            &merge(
                safe_conn(),
                serde_json::json!({"action":"home","confirmed":true}),
            ),
            Some(&header),
            None,
        );
        assert_eq!(st, 409, "{body}");
        assert_eq!(body["detail"]["error_code"], "bench_run_required");
        rig.assert_zero_device_writes("授权头畸形或重复");
    }
}

#[test]
fn bench_run_end_is_permanent_and_exclusive() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    assert_eq!(run_request(&rig.service, "start", None).0, 409);
    assert_eq!(run_request(&rig.service, "heartbeat", Some(&id)).0, 200);
    assert_eq!(run_request(&rig.service, "end", Some(&id)).0, 200);
    assert_revoked(&rig, &id, "ended");
    let next = begin_run(&rig.service);
    assert_ne!(id, next);
    assert_eq!(run_request(&rig.service, "end", Some(&id)).0, 409);
    assert_eq!(run_request(&rig.service, "heartbeat", Some(&next)).0, 200);
}

#[test]
fn bench_run_target_estop_invalidates_only_the_same_machine() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    crate::jobs::bump_target_estop_epoch(&rig.service.target_estop_epochs, "other:23");
    assert_eq!(run_request(&rig.service, "heartbeat", Some(&id)).0, 200);
    crate::jobs::bump_target_estop_epoch(&rig.service.target_estop_epochs, "127.0.0.1:23");
    assert_revoked(&rig, &id, "estop");
}

#[test]
fn bench_run_global_estop_invalidates_idle_run() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    crate::jobs::bump_untargeted_estop_epoch(&rig.service.target_estop_epochs);
    assert_revoked(&rig, &id, "estop");
}

#[test]
fn bench_run_shutdown_invalidates_idle_run() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    rig.service.request_shutdown();
    assert_revoked(&rig, &id, "shutdown");
}

#[test]
fn bench_run_disable_cannot_be_undone_by_reopening_switch() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    rig.connect_and_set_dry_run(false);
    rig.connect_and_set_dry_run(true);
    assert_revoked(&rig, &id, "dry_run_closed");
}

#[test]
fn bench_run_switch_expiry() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    rig.service.dry_run.expire_if_due_at(u64::MAX);
    assert_revoked(&rig, &id, "dry_run_closed");
}

#[test]
fn bench_run_failed_motion_invalidates_before_next_request() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    let (st, _) = post_http(
        &rig.service,
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action":"home","confirmed":false}),
        ),
        Some(&bench_tag(&id)),
        None,
    );
    assert_ne!(st, 200);
    assert_revoked(&rig, &id, "motion_failed");
}

#[test]
fn bench_run_heartbeat_cannot_resurrect_expired_lease() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    std::thread::sleep(Duration::from_millis(3200));
    assert_revoked(&rig, &id, "heartbeat_timeout");
}

fn simulated_job(rig: &BenchRig, name: &str) -> Arc<ActiveJob> {
    let transport = laser_device::DryRunTransport::with_policy(
        RecordedTransport {
            responses: Mutex::default(),
            written_lines: rig.written_lines.clone(),
            written_realtime: rig.written_realtime.clone(),
            remaining: AtomicUsize::new(500),
        },
        laser_device::DryRunPolicy::new(2000),
    );
    Arc::new(ActiveJob {
        workflow_id: name.to_owned(),
        mode: "network",
        target: "127.0.0.1:23".into(),
        cancel: Default::default(),
        progress: Default::default(),
        transport: Arc::new(transport),
        started_at: Instant::now(),
        spec: None,
    })
}

fn bind_simulated_job(rig: &BenchRig, id: &str) -> Arc<ActiveJob> {
    let job = simulated_job(rig, "wf-bench");
    let _scope = crate::bench_run::enter(&format!("POST / HTTP/1.1\r\nX-Moss-Bench-Run: {id}\r\n"));
    let mut jobs = rig.service.active_jobs.lock().unwrap();
    crate::access::verify_bench_transport_latched(
        crate::bench_run::DRYRUN,
        &rig.service.bench_runs,
        &job,
        "send",
        false,
    )
    .unwrap();
    jobs.insert(job.workflow_id.clone(), job.clone());
    job
}

#[test]
fn bench_run_wrong_target_rejected_before_open() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    rig.clear_written();
    *rig.connect_hook.lock().unwrap() = Some(Box::new(|| panic!("不应打开另一台机器")));
    let (st, body) = post_http(
        &rig.service,
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action":"home","confirmed":true,"telnet_port":24}),
        ),
        Some(&bench_tag(&id)),
        None,
    );
    assert_eq!(st, 409, "{body}");
    assert_eq!(body["detail"]["error_code"], "bench_run_target_mismatch");
    rig.assert_zero_device_writes("目标不符");
}

#[test]
fn bench_run_no_handshake_or_alarm_or_busy() {
    let mut rig = BenchRig::new(false);
    rig.service.dry_run.enable(None).unwrap();
    assert_eq!(run_request(&rig.service, "start", None).0, 409);
    rig.connect_and_set_dry_run(true);
    let job = simulated_job(&rig, "other");
    rig.service
        .active_jobs
        .lock()
        .unwrap()
        .insert("other".to_owned(), job);
    assert_eq!(run_request(&rig.service, "start", None).0, 409);
    rig.service.active_jobs.lock().unwrap().clear();
    Arc::get_mut(&mut rig.service).unwrap().transport_factory = Arc::new(|_| {
        Ok(Box::new(RecordedTransport {
            responses: Mutex::new(VecDeque::from(["<Alarm|MPos:0,0,0|FS:0,0>".to_owned()])),
            written_lines: Default::default(),
            written_realtime: Default::default(),
            remaining: AtomicUsize::new(4),
        }))
    });
    let (st, body) = run_request(&rig.service, "start", None);
    assert_eq!(st, 409, "{body}");
    assert_eq!(body["detail"]["error_code"], "bench_not_idle");
}

#[test]
fn bench_run_pending_stop_revokes_and_blocks_restart() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    let job = simulated_job(&rig, "other");
    rig.service
        .uncertain_jobs
        .lock()
        .unwrap()
        .insert("other".to_owned(), UncertainJob::from_active(&job, None));
    let (_, status) = run_request(&rig.service, "status", Some(&id));
    assert_eq!(status["result"]["reason"], "stop_unconfirmed");
    assert_eq!(run_request(&rig.service, "start", None).0, 409);
    assert!(!job.cancel.is_cancelled());
    rig.service.uncertain_jobs.lock().unwrap().clear();
    assert_revoked(&rig, &id, "stop_unconfirmed");
}

#[test]
fn bench_run_cancelled_job_invalidates() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    let job = bind_simulated_job(&rig, &id);
    job.cancel.cancel();
    assert_eq!(
        run_request(&rig.service, "status", Some(&id)).1["result"]["reason"],
        "cancelled"
    );
}

#[test]
fn bench_run_unknown_result_invalidates() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    let job = bind_simulated_job(&rig, &id);
    job.progress.connection_lost.store(true, Ordering::Release);
    let status = run_request(&rig.service, "status", Some(&id)).1;
    assert_eq!(status["result"]["reason"], "result_unknown");
    assert_eq!(status["result"]["stopped"], false);
    assert!(job.cancel.is_cancelled());
}

#[test]
fn bench_run_persist_failure_after_motion_invalidates() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    let job = bind_simulated_job(&rig, &id);
    let saved = crate::workflow::finalize_workflow_record(
        rig.service.store.as_deref(),
        &rig.service.workflows,
        &rig.service.calibrations,
        &rig.service.event_sink,
        laser_runtime::RecordKind::Workflow,
        &job.workflow_id,
        "completed",
        serde_json::json!({}),
    );
    assert!(!saved);
    rig.service.bench_runs.finish(&job, "completed", saved);
    rig.service.active_jobs.lock().unwrap().clear();
    assert_revoked(&rig, &id, "persist_failed");
}

#[test]
fn bench_run_does_not_take_over_another_latched_job() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    let job = simulated_job(&rig, "other");
    rig.service
        .active_jobs
        .lock()
        .unwrap()
        .insert("other".to_owned(), job.clone());
    rig.clear_written();
    let (st, body) = post_http(
        &rig.service,
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action":"feed_override_plus_10"}),
        ),
        Some(&bench_tag(&id)),
        None,
    );
    assert_eq!(st, 409, "{body}");
    assert_eq!(body["detail"]["error_code"], "bench_run_target_mismatch");
    run_request(&rig.service, "end", Some(&id));
    assert!(!job.cancel.is_cancelled());
    assert!(rig.written_realtime.lock().unwrap().is_empty());
}

#[test]
fn bench_run_checkpoint_needs_operator_and_fresh_authorization() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    let job = bind_simulated_job(&rig, &id);
    assert_eq!(run_request(&rig.service, "checkpoint", Some(&id)).0, 200);
    assert!(job.cancel.is_cancelled());
    rig.service.bench_runs.finish(&job, "cancelled", true);
    rig.service.active_jobs.lock().unwrap().clear();
    rig.service.uncertain_jobs.lock().unwrap().insert(
        job.workflow_id.clone(),
        UncertainJob::from_active(&job, None),
    );
    let confirm = serde_json::json!({"job_id":job.workflow_id,"confirmed":true});
    assert_eq!(
        post_http(
            &rig.service,
            "/api/jobs/acknowledge-stop",
            &confirm,
            Some(&bench_tag(&id)),
            None
        )
        .0,
        403
    );
    assert_eq!(run_request(&rig.service, "start", Some(&id)).0, 409);
    assert_eq!(
        rig.service
            .dispatch_json(
                "POST",
                "/api/jobs/acknowledge-stop",
                &confirm,
                laser_contracts::CallerContext::Desktop
            )
            .0,
        200
    );
    assert_revoked(&rig, &id, "checkpoint");
    let (st, body) = run_request(&rig.service, "start", Some(&id));
    assert_eq!(st, 200, "{body}");
    assert_ne!(body["result"]["run_id"], id);
}

#[derive(Clone, Copy)]
enum JogCase {
    BusyBeforeJog,
    MovingAfterAck,
    MotionWriteFailed,
}

/// 入队即返回 ok，包括最后的 G90；只有实时查询能分辨规划器是否仍在运动。
struct JogTransport {
    inner: RecordedTransport,
    moving_until: Mutex<Option<Instant>>,
    case: JogCase,
}

impl laser_device::DeviceTransport for JogTransport {
    fn write_line(&self, line: &str) -> Result<(), String> {
        if line.contains('X') && line.contains('Y') {
            if matches!(self.case, JogCase::MotionWriteFailed) {
                // 写失败时，调用方无法知道设备收到了多少字节。
                self.inner
                    .written_lines
                    .lock()
                    .unwrap()
                    .push(line.to_owned());
                return Err("写入点动行时连接中断".to_owned());
            }
            *self.moving_until.lock().unwrap() = Some(Instant::now() + Duration::from_secs(6));
        }
        self.inner.write_line(line)
    }

    fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
        use laser_device::RealtimeCommand::{EmergencyStop, StatusQuery};
        let mut until = self.moving_until.lock().unwrap();
        if cmd == StatusQuery && until.is_some_and(|t| Instant::now() < t) {
            self.inner.written_realtime.lock().unwrap().push(cmd);
            self.inner
                .responses
                .lock()
                .unwrap()
                .push_back("<Run|MPos:1,1,0|FS:600,0>".into());
            return Ok(());
        }
        if cmd == EmergencyStop {
            *until = None;
        }
        self.inner.write_realtime(cmd)
    }

    fn read_line(&self) -> Result<Option<String>, String> {
        match self.inner.read_line()? {
            None => Err("等待下一次状态轮询".into()),
            line => Ok(line),
        }
    }
}

fn jog_after_start(case: JogCase) -> (BenchRig, String, (u16, serde_json::Value)) {
    let mut rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    rig.clear_written();
    let lines = rig.written_lines.clone();
    let rt = rig.written_realtime.clone();
    Arc::get_mut(&mut rig.service).unwrap().transport_factory = Arc::new(move |_| {
        Ok(Box::new(JogTransport {
            inner: RecordedTransport {
                responses: Mutex::default(),
                written_lines: lines.clone(),
                written_realtime: rt.clone(),
                remaining: AtomicUsize::new(100),
            },
            moving_until: Mutex::new(
                matches!(case, JogCase::BusyBeforeJog)
                    .then(|| Instant::now() + Duration::from_secs(6)),
            ),
            case,
        }))
    });
    let reply = post_http(
        &rig.service,
        "/api/safe-action",
        &merge(
            safe_conn(),
            serde_json::json!({"action":"relative_move","x":2,"y":2,"feed_rate":600,"confirmed":true}),
        ),
        Some(&bench_tag(&id)),
        None,
    );
    (rig, id, reply)
}

#[test]
fn bench_jog_ack_is_not_idle_when_lease_expires() {
    let (rig, id, (status, body)) = jog_after_start(JogCase::MovingAfterAck);
    let lines = rig.written_lines.lock().unwrap();
    assert!(
        lines.iter().any(|l| l.contains('X') && l.contains('Y')),
        "未实际写入点动行 {lines:?}"
    );
    let (_, state) = run_request(&rig.service, "status", Some(&id));
    assert_eq!(
        state["result"]["stopped"], false,
        "点动只回了 ok，仍在运动，不能确认停稳"
    );
    assert_eq!(state["result"]["actions"][0]["stopped"], false);
    assert_eq!(state["result"]["reason"], "heartbeat_timeout");
    assert_ne!(status, 200, "{body}");
    assert!(
        lines.iter().any(|l| l.starts_with("G4 P0")),
        "缺少同步指令 {lines:?}"
    );
    assert!(
        rig.written_realtime
            .lock()
            .unwrap()
            .contains(&laser_device::RealtimeCommand::EmergencyStop),
        "点动租约到期未收到 0x18"
    );
    assert_eq!(rig.service.uncertain_jobs.lock().unwrap().len(), 1);
}

#[test]
fn bench_watchdog_resets_without_a_cooperating_worker() {
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    // 仅登记真实取消令牌和传输句柄，不启动 JobWorker，保证没有其他线程替监护任务发停止。
    let job = bind_simulated_job(&rig, &id);
    rig.clear_written();
    let started = Instant::now();
    let (status, body) = run_request(&rig.service, "end", Some(&id));
    assert_eq!(status, 200, "{body}");
    assert!(job.cancel.is_cancelled());
    let deadline = started + Duration::from_secs(2);
    while !rig
        .written_realtime
        .lock()
        .unwrap()
        .contains(&laser_device::RealtimeCommand::EmergencyStop)
    {
        assert!(Instant::now() < deadline, "仅有取消位，监护任务未补发 0x18");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(started.elapsed() >= Duration::from_millis(800));
    assert_eq!(
        run_request(&rig.service, "status", Some(&id)).1["result"]["stopped"],
        false
    );
}

#[test]
fn bench_busy_after_start_blocks_jog_before_any_line() {
    let (rig, id, (status, body)) = jog_after_start(JogCase::BusyBeforeJog);
    assert_eq!(
        rig.written_lines.lock().unwrap().as_slice(),
        &[] as &[String],
        "机器仍在 Run，点动前不得写入顺序指令"
    );
    assert_eq!(
        rig.written_realtime.lock().unwrap().as_slice(),
        &[laser_device::RealtimeCommand::StatusQuery]
    );
    assert_ne!(status, 200, "{body}");
    assert!(
        body["result"].as_str().unwrap().contains("没有发送"),
        "{body}"
    );
    let (_, state) = run_request(&rig.service, "status", Some(&id));
    assert_eq!(state["result"]["reason"], "not_sent");
    assert_eq!(state["result"]["actions"], serde_json::json!([]));
    assert_eq!(state["result"]["stopped"], true);
    assert!(rig.service.uncertain_jobs.lock().unwrap().is_empty());
}

#[test]
fn bench_failed_jog_write_keeps_stop_unconfirmed() {
    let (rig, id, (status, body)) = jog_after_start(JogCase::MotionWriteFailed);
    assert_ne!(status, 200, "{body}");
    let message = body["result"].as_str().unwrap();
    assert!(message.contains("写入点动行时连接中断"), "{body}");
    assert!(!message.contains("没有发送"), "{body}");
    let (_, state) = run_request(&rig.service, "status", Some(&id));
    assert_eq!(state["result"]["valid"], false);
    assert_eq!(state["result"]["stopped"], false);
    assert_eq!(state["result"]["actions"][0]["stopped"], false);
    assert_eq!(rig.service.uncertain_jobs.lock().unwrap().len(), 1);
}

#[test]
fn bench_each_write_rechecks_the_original_lease() {
    use laser_device::RealtimeCommand;
    let rig = BenchRig::new(false);
    rig.connect_and_set_dry_run(true);
    let id = begin_run(&rig.service);
    let _scope = crate::bench_run::enter(&format!("POST / HTTP/1.1\r\nX-Moss-Bench-Run: {id}\r\n"));
    rig.service
        .check_bench_motion_allowed(crate::bench_run::DRYRUN)
        .unwrap();
    let spec = rig
        .service
        .connected_target_snapshot()
        .unwrap()
        .spec
        .unwrap();
    let (transport, _) = rig
        .service
        .open_or_checkout_device_transport(&spec)
        .unwrap();
    // 直接复用已经锁存的通道，绕开作业线程和取消令牌，单独验证最终写入点。
    transport.write_line("G1 X1 F600 S0").unwrap();
    assert_eq!(rig.written_lines.lock().unwrap().len(), 1);
    assert_eq!(run_request(&rig.service, "end", Some(&id)).0, 200);
    assert!(
        transport.write_line("G1 X2 F600 S0").is_err(),
        "授权作废后同一传输仍接受了下一行"
    );
    assert_eq!(rig.written_lines.lock().unwrap().len(), 1);
    assert!(transport.write_realtime(RealtimeCommand::Resume).is_err());
    transport
        .write_realtime(RealtimeCommand::EmergencyStop)
        .unwrap();
}
