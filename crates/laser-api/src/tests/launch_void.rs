//! 启动编号（`launch_id`）与原子作废（技术书 r142）：
//! 1. 落盘挂起、审批挂起、请求晚到三种情况下，作废确认后设备一行都不能收到；
//! 2. 接着刻（resume）与试刻（material-lab/send）接入同一套启动编号；
//! 3. 作废表数量上限淘汰与时长上限淘汰后，旧请求仍不能启动；
//! 4. 并发作废与启动同时发生时，只会得到“已作废且不启动”或“已启动且如实返回”两种结果；
//! 5. 不带 `launch_id` 的旧调用行为不变。

use super::*;
use std::{
    sync::{Arc, Barrier, Mutex},
    time::{Duration, Instant},
};

pub(super) const GCODE: &str = "G21\nG90\nG0 X0 Y0\nG1 X10 Y10 F1000\nM5\n";

pub(super) struct Rig {
    pub(super) service: Arc<ApiService>,
    pub(super) written: Arc<Mutex<Vec<String>>>,
    _temp: tempfile::TempDir,
}

pub(super) fn rig(strict: bool) -> Rig {
    let db = Arc::new(Mutex::new(laser_runtime::RuntimeDb::open_memory().unwrap()));
    rig_with(strict, Arc::new(laser_runtime::MemoryStore::new()), db)
}

/// 可注入记录存储与审批数据库的同一套测试台，供故障注入测试复用。
pub(super) fn rig_with(
    strict: bool,
    store: Arc<dyn laser_runtime::RuntimeStore + Send + Sync>,
    db: Arc<Mutex<laser_runtime::RuntimeDb>>,
) -> Rig {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("job.gcode"), GCODE).unwrap();
    let written = Arc::new(Mutex::new(Vec::new()));
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_generated_root(temp.path().to_path_buf())
    .with_preview_roots(vec![temp.path().to_path_buf()])
    .with_transport_factory(recording_transport_factory(200_000, written.clone()))
    .with_strict_mode(strict)
    .with_runtime_db(db.clone())
    .with_store(store)
    .with_approval_service(Arc::new(
        approval::ApprovalService::new(db).with_ttl_seconds(120),
    ));
    Rig {
        service: Arc::new(service),
        written,
        _temp: temp,
    }
}

pub(super) fn fresh_launch_id(suffix: &str) -> String {
    format!("lnch-{}-{suffix}", unix_millis())
}

pub(super) fn put_workflow(rig: &Rig, id: &str, status: &str) {
    let sha = hex::encode(sha2::Sha256::digest(GCODE.as_bytes()));
    let files = serde_json::json!({
        "gcode_file": "job.gcode",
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
                    "success": false,
                    "target": "127.0.0.1:23",
                    "lines_sent": 2,
                    "lines_completed": 2,
                    "resumable_from_line": 2,
                    "resume_boundary_source": "device_hold_ln",
                    "total_lines": 5,
                    "can_resume": status == "cancelled"
                }
            }),
        })
        .unwrap();
}

pub(super) fn put_calibration(rig: &Rig, id: &str) {
    let sha = hex::encode(sha2::Sha256::digest(GCODE.as_bytes()));
    let files = serde_json::json!({
        "gcode_file": "job.gcode",
        "gcode_sha256": sha,
    });
    rig.service
        .store
        .as_ref()
        .unwrap()
        .put(&laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Calibration,
            id: id.into(),
            status: Some("prepared".into()),
            payload: serde_json::json!({
                "calibration_id": id,
                "status": "prepared",
                "material": "椴木",
                "thickness_mm": 3.0,
                "gcode_file": "job.gcode",
                "gcode_sha256": sha,
                "artifacts": files,
                "confirmation_snapshot": files,
            }),
        })
        .unwrap();
}

pub(super) fn desktop(
    service: &ApiService,
    route: &str,
    body: serde_json::Value,
) -> (u16, serde_json::Value) {
    service.dispatch_json(
        "POST",
        route,
        &body,
        laser_contracts::CallerContext::Desktop,
    )
}

pub(super) fn send_body(id: &str, action: &str, launch_id: Option<&str>) -> serde_json::Value {
    let mut body = serde_json::json!({
        "action": action,
        "workflow_id": id,
        "confirmed": true,
        "connection_mode": "network",
        "network_host": "127.0.0.1",
        "network_telnet_port": 23
    });
    if let Some(lid) = launch_id {
        body["launch_id"] = serde_json::json!(lid);
    }
    body
}

pub(super) fn wait_idle(service: &ApiService) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !service.active_jobs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "作业没有收尾");
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(super) fn assert_device_zero_lines(rig: &Rig, label: &str) {
    assert!(
        rig.service.active_jobs.lock().unwrap().is_empty(),
        "{label}"
    );
    assert_eq!(
        *rig.written.lock().unwrap(),
        Vec::<String>::new(),
        "{label}：设备一行都不能收到"
    );
}

#[test]
fn a1_materializing_hang_tracks_launch_and_void_blocks_device_completely() {
    let rig = rig(false);
    put_workflow(&rig, "wf-mat", "preview_ready");
    let launch_id = fresh_launch_id("matblock01");

    let slot = rig
        .service
        .gcode_materializer
        .reserve_slot("wf-mat".into(), "job.gcode".into());
    let idle_refs = Arc::strong_count(&slot);
    let svc = rig.service.clone();
    let lid_clone = launch_id.clone();
    let req = std::thread::spawn(move || {
        desktop(
            &svc,
            "/api/workflow",
            send_body("wf-mat", "confirm_send", Some(&lid_clone)),
        )
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(&slot) == idle_refs {
        assert!(Instant::now() < deadline, "请求没有进入落盘等待");
        std::thread::sleep(Duration::from_millis(2));
    }

    // 落盘期间状态查询：workflow 仍是 preview_ready，但 launch 明确返回 materializing，绝不误判“未启动”
    let (st_code, st_body) = desktop(
        &rig.service,
        "/api/workflow",
        serde_json::json!({"action": "status", "workflow_id": "wf-mat", "launch_id": launch_id}),
    );
    assert_eq!(st_code, 200, "{st_body}");
    assert_eq!(st_body["result"]["status"], "preview_ready");
    assert_eq!(st_body["result"]["launch"]["state"], "materializing");

    // 发起原子作废：立刻确认作废
    let (v_code, v_body) = desktop(
        &rig.service,
        "/api/launches/void",
        serde_json::json!({"launch_id": launch_id, "record_id": "wf-mat"}),
    );
    assert_eq!(v_code, 200, "{v_body}");
    assert_eq!(v_body["result"]["state"], "voided");
    assert_eq!(v_body["result"]["voided"], true);

    // 放行落盘：被作废的请求必须返回 409 launch_voided，且设备 0 行
    slot.finish_ready_for_test();
    let (req_code, req_body) = req.join().unwrap();
    assert_eq!(req_code, 409, "{req_body}");
    assert_eq!(req_body["detail"]["error_code"], "launch_voided");
    assert_device_zero_lines(&rig, "落盘挂起后作废");
}

#[test]
fn a1_strict_approval_pending_tracks_launch_and_void_cancels_approval_with_zero_lines() {
    let rig = rig(true);
    put_workflow(&rig, "wf-apr", "preview_ready");
    let launch_id = fresh_launch_id("aprblock01");

    // 模拟局域网客户端在严格模式下提交开刻（假设 202 回包丢失）
    let (code, created) = rig.service.dispatch_json(
        "POST",
        "/api/workflow",
        &send_body("wf-apr", "confirm_send", Some(&launch_id)),
        laser_contracts::CallerContext::Lan {
            pairing_id: "lan-1".into(),
        },
    );
    assert_eq!(code, 202, "{created}");
    let approval_id = created["result"]["approval_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 查状态：后端如实报告 waiting_approval + approval_id
    let (st_code, st_body) = desktop(
        &rig.service,
        "/api/workflow",
        serde_json::json!({"action": "status", "workflow_id": "wf-apr", "launch_id": launch_id}),
    );
    assert_eq!(st_code, 200, "{st_body}");
    assert_eq!(st_body["result"]["launch"]["state"], "waiting_approval");
    assert_eq!(st_body["result"]["launch"]["approval_id"], approval_id);

    // 拿到审批摘要准备模拟后续桌面点批准
    let (_, listed) = rig.service.dispatch_json(
        "GET",
        "/v1/approvals?status=pending",
        &serde_json::Value::Null,
        laser_contracts::CallerContext::Desktop,
    );
    let digest = listed["result"]["approvals"][0]["digest"].clone();

    // 作废启动编号：原子取消待审批，确认已作废
    let (v_code, v_body) = rig.service.dispatch_json(
        "POST",
        "/api/launches/void",
        &serde_json::json!({"launch_id": launch_id, "record_id": "wf-apr"}),
        laser_contracts::CallerContext::Lan {
            pairing_id: "lan-1".into(),
        },
    );
    assert_eq!(v_code, 200, "{v_body}");
    assert_eq!(v_body["result"]["state"], "voided");
    assert_eq!(v_body["result"]["voided"], true);

    // 桌面再尝试批准该审批：必须被拒，设备 0 行
    let (apr_code, apr_body) = desktop(
        &rig.service,
        &format!("/v1/approvals/{approval_id}/approve"),
        serde_json::json!({"digest": digest}),
    );
    assert!(apr_code >= 400, "已作废的审批不得再被批准: {apr_body}");
    assert_device_zero_lines(&rig, "审批挂起后作废");
}

#[test]
fn a1_late_request_after_void_is_rejected_with_zero_lines() {
    let rig = rig(false);
    put_workflow(&rig, "wf-late", "preview_ready");
    let launch_id = fresh_launch_id("latearr01");

    // 1. 后端尚未收到请求，查状态明确返回 unknown
    let (st_code, st_body) = desktop(
        &rig.service,
        "/api/workflow",
        serde_json::json!({"action": "status", "workflow_id": "wf-late", "launch_id": launch_id}),
    );
    assert_eq!(st_code, 200, "{st_body}");
    assert_eq!(st_body["result"]["launch"]["state"], "unknown");

    // 2. 前端请求作废，后端记下作废
    let (v_code, v_body) = desktop(
        &rig.service,
        "/api/launches/void",
        serde_json::json!({"launch_id": launch_id, "record_id": "wf-late"}),
    );
    assert_eq!(v_code, 200, "{v_body}");
    assert_eq!(v_body["result"]["state"], "voided");
    assert_eq!(v_body["result"]["voided"], true);

    // 3. 晚到的同编号开刻请求到达后端：必须拒绝，设备 0 行
    let (req_code, req_body) = desktop(
        &rig.service,
        "/api/workflow",
        send_body("wf-late", "confirm_send", Some(&launch_id)),
    );
    assert_eq!(req_code, 409, "{req_body}");
    assert_eq!(req_body["detail"]["error_code"], "launch_voided");
    assert_device_zero_lines(&rig, "请求晚到被作废拦截");

    // 4. 用户换新启动编号重试：照常启动成功
    let retry_id = fresh_launch_id("lateretry2");
    let (ok_code, ok_body) = desktop(
        &rig.service,
        "/api/workflow",
        send_body("wf-late", "confirm_send", Some(&retry_id)),
    );
    assert_eq!(ok_code, 200, "{ok_body}");
    wait_idle(&rig.service);
    assert!(!rig.written.lock().unwrap().is_empty());
}

#[test]
fn a2_resume_launch_id_prevents_old_cancelled_from_masquerading_and_blocks_voided_resume() {
    let rig = rig(false);
    put_workflow(&rig, "wf-res", "cancelled");
    let launch_id = fresh_launch_id("resumeblk1");

    // 1. 落盘挂起中的 resume：workflow 本身是旧的 cancelled，但 launch 明确返回 materializing
    let slot = rig
        .service
        .gcode_materializer
        .reserve_slot("wf-res".into(), "job.gcode".into());
    let idle_refs = Arc::strong_count(&slot);
    let svc = rig.service.clone();
    let lid_clone = launch_id.clone();
    let req = std::thread::spawn(move || {
        desktop(
            &svc,
            "/api/workflow",
            send_body("wf-res", "resume", Some(&lid_clone)),
        )
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(&slot) == idle_refs {
        assert!(Instant::now() < deadline, "resume 没有进入落盘等待");
        std::thread::sleep(Duration::from_millis(2));
    }

    let (st_code, st_body) = desktop(
        &rig.service,
        "/api/workflow",
        serde_json::json!({"action": "status", "workflow_id": "wf-res", "launch_id": launch_id}),
    );
    assert_eq!(st_code, 200, "{st_body}");
    assert_eq!(st_body["result"]["status"], "cancelled");
    assert_eq!(st_body["result"]["launch"]["state"], "materializing");

    // 2. 作废它并放行落盘：必须拒绝且设备 0 行
    let (v_code, v_body) = desktop(
        &rig.service,
        "/api/launches/void",
        serde_json::json!({"launch_id": launch_id, "record_id": "wf-res"}),
    );
    assert_eq!(v_code, 200, "{v_body}");
    assert_eq!(v_body["result"]["state"], "voided");
    slot.finish_ready_for_test();
    let (req_code, req_body) = req.join().unwrap();
    assert_eq!(req_code, 409, "{req_body}");
    assert_eq!(req_body["detail"]["error_code"], "launch_voided");
    assert_device_zero_lines(&rig, "接着刻落盘挂起后作废");

    // 3. 请求未到时先作废，再晚到的 resume 也必须被拒、设备 0 行
    let late_resume_id = fresh_launch_id("resumelate2");
    let (v2, _) = desktop(
        &rig.service,
        "/api/launches/void",
        serde_json::json!({"launch_id": late_resume_id, "record_id": "wf-res"}),
    );
    assert_eq!(v2, 200);
    let (late_code, late_body) = desktop(
        &rig.service,
        "/api/workflow",
        send_body("wf-res", "resume", Some(&late_resume_id)),
    );
    assert_eq!(late_code, 409, "{late_body}");
    assert_eq!(late_body["detail"]["error_code"], "launch_voided");
    assert_device_zero_lines(&rig, "接着刻请求晚到被作废拦截");
}

#[test]
fn calibration_send_supports_launch_id_status_and_void() {
    let rig = rig(false);
    put_calibration(&rig, "cal-1");
    let launch_id = fresh_launch_id("callate01");

    // 未见过时查状态返回 unknown
    let (st_code, st_body) = desktop(
        &rig.service,
        "/api/material-lab/status",
        serde_json::json!({"calibration_id": "cal-1", "launch_id": launch_id}),
    );
    assert_eq!(st_code, 200, "{st_body}");
    assert_eq!(st_body["result"]["launch"]["state"], "unknown");

    // 作废后晚到试刻必须拒绝且设备 0 行
    let (v_code, v_body) = desktop(
        &rig.service,
        "/api/launches/void",
        serde_json::json!({"launch_id": launch_id, "record_id": "cal-1"}),
    );
    assert_eq!(v_code, 200, "{v_body}");
    assert_eq!(v_body["result"]["voided"], true);

    let (send_code, send_body_resp) = desktop(
        &rig.service,
        "/api/material-lab/send",
        serde_json::json!({
            "calibration_id": "cal-1",
            "confirmed": true,
            "launch_id": launch_id,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(send_code, 409, "{send_body_resp}");
    assert_eq!(send_body_resp["detail"]["error_code"], "launch_voided");
    assert_device_zero_lines(&rig, "试刻晚到被作废拦截");
}

#[test]
fn evicted_void_records_by_capacity_or_ttl_still_block_old_launch_requests() {
    let rig_cap = rig(false);
    put_workflow(&rig_cap, "wf-evict", "preview_ready");

    // 1. 数量上限淘汰：把表容量压到 4，先作废一个旧编号，再填满更新的作废将其挤出表，旧编号仍绝不能启动
    let now_ms = unix_millis();
    rig_cap
        .service
        .set_service_started_at_ms_for_test(now_ms.saturating_sub(60_000));
    rig_cap.service.set_launch_limits_for_test(
        4,
        Duration::from_secs(600),
        5 * 60 * 1000,
        5 * 60 * 1000,
    );
    let old_voided_id = format!("lnch-{}-oldvoid01", now_ms.saturating_sub(10_000));
    let (vc, vb) = desktop(
        &rig_cap.service,
        "/api/launches/void",
        serde_json::json!({"launch_id": old_voided_id, "record_id": "wf-evict"}),
    );
    assert_eq!(vc, 200, "{vb}");
    for i in 0..8u64 {
        let newer_id = format!("lnch-{}-fill{i:04}", now_ms.saturating_sub(5_000) + i * 10);
        let (c, _) = desktop(
            &rig_cap.service,
            "/api/launches/void",
            serde_json::json!({"launch_id": newer_id, "record_id": "wf-evict"}),
        );
        assert_eq!(c, 200);
    }
    let (ev_code, ev_body) = desktop(
        &rig_cap.service,
        "/api/workflow",
        send_body("wf-evict", "confirm_send", Some(&old_voided_id)),
    );
    assert_eq!(ev_code, 409, "数量淘汰后旧作废编号仍必须拒发: {ev_body}");
    assert_eq!(ev_body["detail"]["error_code"], "launch_voided");
    assert_device_zero_lines(&rig_cap, "数量上限淘汰后拦截");

    // 2. 收到时刻早于已淘汰作废的请求：即便编号时间戳更新，也必须被拒
    let received_before_eviction = Instant::now() - Duration::from_secs(1);
    let fresh_after_eviction_id = format!("lnch-{}-inFlight01", now_ms + 1_000);
    let (in_code, in_body) = {
        let _scope = laser_contracts::request_scope::enter(received_before_eviction);
        desktop(
            &rig_cap.service,
            "/api/workflow",
            send_body("wf-evict", "confirm_send", Some(&fresh_after_eviction_id)),
        )
    };
    assert_eq!(in_code, 409, "收到早于被淘汰作废的请求必须拒发: {in_body}");
    assert_eq!(in_body["detail"]["error_code"], "launch_voided");
    assert_device_zero_lines(&rig_cap, "早于淘汰作废收到的请求拦截");

    // 3. 时长上限淘汰：超过有效期的旧时间戳编号，即使作废记录已因 TTL 淘汰，仍因时间判断拒发
    let rig_ttl = rig(false);
    put_workflow(&rig_ttl, "wf-ttl", "preview_ready");
    rig_ttl.service.set_launch_limits_for_test(
        64,
        Duration::from_millis(5),
        1_000, // 1 秒最大有效龄
        5 * 60 * 1000,
    );
    let expired_ts = unix_millis().saturating_sub(5_000);
    rig_ttl
        .service
        .set_service_started_at_ms_for_test(expired_ts - 1_000);
    let expired_id = format!("lnch-{expired_ts}-ttlvoid01");
    let (tv_code, _) = desktop(
        &rig_ttl.service,
        "/api/launches/void",
        serde_json::json!({"launch_id": expired_id, "record_id": "wf-ttl"}),
    );
    assert_eq!(tv_code, 200);
    std::thread::sleep(Duration::from_millis(15));
    let (ttl_code, ttl_body) = desktop(
        &rig_ttl.service,
        "/api/workflow",
        send_body("wf-ttl", "confirm_send", Some(&expired_id)),
    );
    assert_eq!(ttl_code, 409, "TTL 淘汰后过期旧编号仍必须拒发: {ttl_body}");
    assert!(
        matches!(
            ttl_body["detail"]["error_code"].as_str(),
            Some("launch_expired" | "launch_voided")
        ),
        "{ttl_body}"
    );
    assert_device_zero_lines(&rig_ttl, "TTL 淘汰后拦截");
}

#[test]
fn concurrent_launch_and_void_strictly_yields_either_voided_zero_lines_or_started_reported() {
    let mut saw_voided = 0usize;
    let mut saw_started = 0usize;

    // 扫描不同微秒偏移（0 µs 到 5 ms），让 void 覆盖“未到达 / 建连预检中 / 提交点临界 / 已启动”全部并发窗口
    let void_delays_us: [u64; 32] = [
        0, 0, 0, 0, 50, 100, 150, 200, 250, 300, 400, 500, 600, 700, 800, 900, 1000, 1200, 1400,
        1600, 1800, 2000, 2500, 3000, 3500, 4000, 5000, 6000, 8000, 10000, 12000, 15000,
    ];

    for (round, delay_us) in void_delays_us.into_iter().enumerate() {
        let rig = rig(false);
        let wf_id = format!("wf-race-{round}");
        put_workflow(&rig, &wf_id, "preview_ready");
        let launch_id = fresh_launch_id(&format!("race{round:04}"));
        let barrier = Arc::new(Barrier::new(2));

        let svc1 = rig.service.clone();
        let b1 = barrier.clone();
        let wf1 = wf_id.clone();
        let lid1 = launch_id.clone();
        let t_launch = std::thread::spawn(move || {
            b1.wait();
            desktop(
                &svc1,
                "/api/workflow",
                send_body(&wf1, "confirm_send", Some(&lid1)),
            )
        });

        let svc2 = rig.service.clone();
        let b2 = barrier.clone();
        let lid2 = launch_id.clone();
        let record2 = wf_id.clone();
        let t_void = std::thread::spawn(move || {
            b2.wait();
            if delay_us > 0 {
                std::thread::sleep(Duration::from_micros(delay_us));
            }
            desktop(
                &svc2,
                "/api/launches/void",
                serde_json::json!({"launch_id": lid2, "record_id": record2}),
            )
        });

        let (launch_code, launch_body) = t_launch.join().unwrap();
        let (void_code, void_body) = t_void.join().unwrap();
        assert_eq!(void_code, 200, "round {round}: {void_body}");
        wait_idle(&rig.service);

        let voided = void_body["result"]["voided"].as_bool().unwrap_or(false);
        let void_state = void_body["result"]["state"].as_str().unwrap_or("");
        let written_lines = rig.written.lock().unwrap().clone();
        let gcode_lines_written: Vec<&String> = written_lines
            .iter()
            .filter(|line| {
                let l = line.trim();
                !l.is_empty() && !l.starts_with('$') && l != "?"
            })
            .collect();

        if voided {
            saw_voided += 1;
            assert!(
                launch_code >= 400,
                "round {round}: 作废确认后启动请求绝不能返回成功: launch={launch_code} {launch_body}, void={void_body}"
            );
            assert!(
                gcode_lines_written.is_empty(),
                "round {round}: 作废确认后设备绝不能收到任何加工行: {gcode_lines_written:?}"
            );
        } else {
            saw_started += 1;
            assert!(
                matches!(void_state, "started" | "finished"),
                "round {round}: 未作废时必须如实返回 started/finished: void={void_body}, launch={launch_code} {launch_body}"
            );
            assert_eq!(
                launch_code, 200,
                "round {round}: 既已启动则 launch 应为 200: {launch_body}"
            );
            assert!(
                !gcode_lines_written.is_empty(),
                "round {round}: 已启动应真实向设备下发刀路"
            );
        }
    }

    assert!(
        saw_voided > 0 && saw_started > 0,
        "并发测试应同时覆盖两种结果（voided={saw_voided}, started={saw_started}）"
    );
}

#[test]
fn concurrent_approval_approve_and_void_is_strictly_mutually_exclusive() {
    let mut saw_voided = 0usize;
    let mut saw_started = 0usize;

    for round in 0..24usize {
        let rig = rig(true);
        let wf_id = format!("wf-aprrace-{round}");
        put_workflow(&rig, &wf_id, "preview_ready");
        let launch_id = fresh_launch_id(&format!("aprrace{round:03}"));

        let (code, created) = rig.service.dispatch_json(
            "POST",
            "/api/workflow",
            &send_body(&wf_id, "confirm_send", Some(&launch_id)),
            laser_contracts::CallerContext::Lan {
                pairing_id: "lan-1".into(),
            },
        );
        assert_eq!(code, 202, "{created}");
        let approval_id = created["result"]["approval_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let (_, listed) = rig.service.dispatch_json(
            "GET",
            "/v1/approvals?status=pending",
            &serde_json::Value::Null,
            laser_contracts::CallerContext::Desktop,
        );
        let digest = listed["result"]["approvals"][0]["digest"].clone();

        let barrier = Arc::new(Barrier::new(2));
        let svc1 = rig.service.clone();
        let b1 = barrier.clone();
        let route1 = format!("/v1/approvals/{approval_id}/approve");
        let t_approve = std::thread::spawn(move || {
            b1.wait();
            desktop(&svc1, &route1, serde_json::json!({"digest": digest}))
        });

        let svc2 = rig.service.clone();
        let b2 = barrier.clone();
        let lid2 = launch_id.clone();
        let record2 = wf_id.clone();
        let delay_us = if round < 8 {
            0
        } else {
            (round as u64 - 7) * 800
        };
        let t_void = std::thread::spawn(move || {
            b2.wait();
            if delay_us > 0 {
                std::thread::sleep(Duration::from_micros(delay_us));
            }
            desktop(
                &svc2,
                "/api/launches/void",
                serde_json::json!({"launch_id": lid2, "record_id": record2}),
            )
        });

        let (apr_code, apr_body) = t_approve.join().unwrap();
        let (void_code, void_body) = t_void.join().unwrap();
        assert_eq!(void_code, 200, "round {round}: {void_body}");
        wait_idle(&rig.service);

        let voided = void_body["result"]["voided"].as_bool().unwrap_or(false);
        let void_state = void_body["result"]["state"].as_str().unwrap_or("");
        let written_lines = rig.written.lock().unwrap().clone();
        let gcode_lines_written: Vec<&String> = written_lines
            .iter()
            .filter(|line| {
                let l = line.trim();
                !l.is_empty() && !l.starts_with('$') && l != "?"
            })
            .collect();

        if voided {
            saw_voided += 1;
            assert!(
                apr_code >= 400,
                "round {round}: 作废确认后审批批准不得成功: apr={apr_code} {apr_body}, void={void_body}"
            );
            assert!(
                gcode_lines_written.is_empty(),
                "round {round}: 作废确认后设备不得收到任何加工行: {gcode_lines_written:?}"
            );
        } else {
            saw_started += 1;
            assert!(matches!(void_state, "started" | "finished"), "{void_body}");
            assert_eq!(apr_code, 200, "{apr_body}");
            assert!(!gcode_lines_written.is_empty());
        }
    }

    assert!(
        saw_voided > 0 && saw_started > 0,
        "审批并发测试应同时覆盖两种结果（voided={saw_voided}, started={saw_started}）"
    );
}

#[test]
fn legacy_calls_without_launch_id_remain_unchanged() {
    let rig = rig(false);
    put_workflow(&rig, "wf-legacy", "preview_ready");
    let (code, body) = desktop(
        &rig.service,
        "/api/workflow",
        send_body("wf-legacy", "confirm_send", None),
    );
    assert_eq!(code, 200, "{body}");
    wait_idle(&rig.service);
    assert!(!rig.written.lock().unwrap().is_empty());

    let (st_code, st_body) = desktop(
        &rig.service,
        "/api/workflow",
        serde_json::json!({"action": "status", "workflow_id": "wf-legacy"}),
    );
    assert_eq!(st_code, 200, "{st_body}");
    assert!(
        st_body["result"].get("launch").is_none(),
        "不带 launch_id 的状态查询不附带 launch 字段"
    );
}

#[test]
fn a4_approval_card_dry_run_disabled_before_approve_rejects_and_writes_zero_lines() {
    let rig = rig(true);
    put_workflow(&rig, "wf-a4", "preview_ready");
    rig.service.dry_run.enable(None).unwrap();

    // 1. 严格模式下创建待审批请求（例如语音/小智发起，原始请求未自带 require_dry_run）
    let (code, created) = rig.service.dispatch_json(
        "POST",
        "/api/workflow",
        &send_body("wf-a4", "confirm_send", None),
        laser_contracts::CallerContext::McpBridge,
    );
    assert_eq!(code, 202, "{created}");
    let approval_id = created["result"]["approval_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, listed) = rig.service.dispatch_json(
        "GET",
        "/v1/approvals?status=pending",
        &serde_json::Value::Null,
        laser_contracts::CallerContext::Desktop,
    );
    let digest = listed["result"]["approvals"][0]["digest"].clone();

    // 2. 审批卡上此时显示“空跑中，激光不出光”，但批准前空跑被关闭（或到期）
    rig.service.dry_run.disable();

    // 3. 桌面提交批准并携带卡片显示的 expected_dry_run=true：必须被拒、审批保持 pending、设备 0 行
    let (apr_code, apr_body) = desktop(
        &rig.service,
        &format!("/v1/approvals/{approval_id}/approve"),
        serde_json::json!({"digest": digest, "expected_dry_run": true}),
    );
    assert_eq!(
        apr_code, 409,
        "空跑关闭后带 expected_dry_run=true 的批准必须被拒: {apr_body}"
    );
    assert_eq!(
        apr_body["detail"]["error_code"],
        "dry_run_required_but_disabled"
    );
    assert_eq!(apr_body["detail"]["approval"]["status"], "pending");
    assert_device_zero_lines(&rig, "A4 空跑关闭后批准被拒");

    // 4. 反向同理：卡片显示正常出光（expected_dry_run=false），批准前空跑被打开也必须拒绝
    rig.service.dry_run.enable(None).unwrap();
    let (rev_code, rev_body) = desktop(
        &rig.service,
        &format!("/v1/approvals/{approval_id}/approve"),
        serde_json::json!({"digest": digest, "expected_dry_run": false}),
    );
    assert_eq!(rev_code, 409, "空跑状态反方向变化也必须拒批: {rev_body}");
    assert_eq!(rev_body["detail"]["error_code"], "dry_run_state_mismatch");
    assert_device_zero_lines(&rig, "A4 空跑方向不符被拒");

    // 5. 空跑状态重新一致（双方都为 true）：批准成功且全部指令按空跑改写（S0，无真出光）
    let (ok_code, ok_body) = desktop(
        &rig.service,
        &format!("/v1/approvals/{approval_id}/approve"),
        serde_json::json!({"digest": digest, "expected_dry_run": true}),
    );
    assert_eq!(ok_code, 200, "空跑一致时应放行: {ok_body}");
    wait_idle(&rig.service);
    let written = rig.written.lock().unwrap().clone();
    assert!(!written.is_empty());
    assert_eq!(ok_body["result"]["result"]["send_result"]["dry_run"], true);
}

#[test]
fn a4_approval_created_with_require_dry_run_remains_blocked_when_dry_run_turned_off() {
    let rig = rig(true);
    put_workflow(&rig, "wf-a4-req", "preview_ready");
    rig.service.dry_run.enable(None).unwrap();

    // 远端（如手机局域网）在空跑确认框点确认时带 require_dry_run=true 创建审批
    let mut body = send_body("wf-a4-req", "confirm_send", None);
    body["require_dry_run"] = serde_json::json!(true);
    let (code, created) = rig.service.dispatch_json(
        "POST",
        "/api/workflow",
        &body,
        laser_contracts::CallerContext::Lan {
            pairing_id: "lan-a4".into(),
        },
    );
    assert_eq!(code, 202, "{created}");
    let approval_id = created["result"]["approval_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, listed) = rig.service.dispatch_json(
        "GET",
        "/v1/approvals?status=pending",
        &serde_json::Value::Null,
        laser_contracts::CallerContext::Desktop,
    );
    let digest = listed["result"]["approvals"][0]["digest"].clone();

    // 空跑关闭后，即使桌面未带 expected_dry_run=true 批准，原请求的 require_dry_run 仍必须拦住真出光
    rig.service.dry_run.disable();
    let (apr_code, apr_body) = desktop(
        &rig.service,
        &format!("/v1/approvals/{approval_id}/approve"),
        serde_json::json!({"digest": digest, "expected_dry_run": false}),
    );
    assert!(
        apr_code >= 400,
        "原请求要求空跑时绝不能转为真出光: {apr_body}"
    );
    assert_eq!(
        apr_body["detail"]["error_code"],
        "dry_run_required_but_disabled"
    );
    assert_device_zero_lines(&rig, "A4 远端 require_dry_run 审批关空跑后拦截");
}

#[test]
fn expired_completed_launch_reports_finished_from_record_and_never_voids() {
    let rig = rig(false);
    put_workflow(&rig, "wf-exp-done", "preview_ready");
    put_calibration(&rig, "cal-exp-done");
    let wf_lid = fresh_launch_id("expwfdone1");
    let cal_lid = fresh_launch_id("expcaldon1");

    // 1. 正式任务与试刻都带 launch_id 正常跑完为 completed
    let (c1, b1) = desktop(
        &rig.service,
        "/api/workflow",
        send_body("wf-exp-done", "confirm_send", Some(&wf_lid)),
    );
    assert_eq!(c1, 200, "{b1}");
    wait_idle(&rig.service);
    let written_after_wf = rig.written.lock().unwrap().len();
    assert!(written_after_wf > 0);

    let (c2, b2) = desktop(
        &rig.service,
        "/api/material-lab/send",
        serde_json::json!({
            "calibration_id": "cal-exp-done",
            "confirmed": true,
            "launch_id": cal_lid,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(c2, 200, "{b2}");
    wait_idle(&rig.service);
    let written_after_both = rig.written.lock().unwrap().len();
    assert!(written_after_both > written_after_wf);

    // 2. 通过极短终态 TTL 触发真实的 prune_launches 淘汰内存登记（模拟 15 分钟后过期清理）
    rig.service.set_launch_limits_for_test(
        64,
        Duration::from_millis(5),
        5 * 60 * 1000,
        5 * 60 * 1000,
    );
    std::thread::sleep(Duration::from_millis(15));
    {
        let mut state = rig.service.launching_workflows.lock().unwrap();
        state.prune_launches(Instant::now());
        assert!(
            !state.launches.contains_key(&wf_lid) && !state.launches.contains_key(&cal_lid),
            "prune_launches 应已将终态登记清理出内存"
        );
    }

    // 3. 正式任务：状态查询（workflow status & /api/launches/status）和作废都必须如实答 finished（completed），绝不登记作废，设备 0 次新写入
    let (st_c, st_b) = desktop(
        &rig.service,
        "/api/workflow",
        serde_json::json!({"action": "status", "workflow_id": "wf-exp-done", "launch_id": wf_lid}),
    );
    assert_eq!(st_c, 200, "{st_b}");
    assert_eq!(st_b["result"]["status"], "completed");
    assert_eq!(
        st_b["result"]["launch"]["state"], "finished",
        "内存登记过期后状态查询必须对照任务记录返回 finished: {st_b}"
    );
    assert_eq!(st_b["result"]["launch"]["voided"], false);
    assert_eq!(st_b["result"]["launch"]["terminal_status"], "completed");

    let (ls_c, ls_b) = rig.service.dispatch_json(
        "GET",
        &format!("/api/launches/status?launch_id={wf_lid}&record_id=wf-exp-done"),
        &serde_json::Value::Null,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(ls_c, 200, "{ls_b}");
    assert_eq!(ls_b["result"]["state"], "finished", "{ls_b}");
    assert_eq!(ls_b["result"]["terminal_status"], "completed", "{ls_b}");

    let (v_c, v_b) = desktop(
        &rig.service,
        "/api/launches/void",
        serde_json::json!({"launch_id": wf_lid, "record_id": "wf-exp-done"}),
    );
    assert_eq!(v_c, 200, "{v_b}");
    assert_eq!(
        v_b["result"]["state"], "finished",
        "刻完的任务登记过期后作废必须答 finished 绝不能答 voided: {v_b}"
    );
    assert_eq!(v_b["result"]["voided"], false, "{v_b}");
    assert_eq!(v_b["result"]["terminal_status"], "completed", "{v_b}");
    assert!(
        !rig.service
            .launching_workflows
            .lock()
            .unwrap()
            .launches
            .contains_key(&wf_lid),
        "已对照记录确认结束的编号不得登记为作废"
    );

    // 4. 试刻记录同样：状态和作废都答 finished（completed）
    let (cs_c, cs_b) = desktop(
        &rig.service,
        "/api/material-lab/status",
        serde_json::json!({"calibration_id": "cal-exp-done", "launch_id": cal_lid}),
    );
    assert_eq!(cs_c, 200, "{cs_b}");
    assert_eq!(cs_b["result"]["launch"]["state"], "finished", "{cs_b}");
    assert_eq!(cs_b["result"]["launch"]["voided"], false, "{cs_b}");
    assert_eq!(
        cs_b["result"]["launch"]["terminal_status"], "completed",
        "{cs_b}"
    );

    let (cv_c, cv_b) = desktop(
        &rig.service,
        "/api/launches/void",
        serde_json::json!({"launch_id": cal_lid, "record_id": "cal-exp-done"}),
    );
    assert_eq!(cv_c, 200, "{cv_b}");
    assert_eq!(cv_b["result"]["state"], "finished", "{cv_b}");
    assert_eq!(cv_b["result"]["voided"], false, "{cv_b}");
    assert_eq!(cv_b["result"]["terminal_status"], "completed", "{cv_b}");

    // 设备 0 次新写入
    assert_eq!(
        rig.written.lock().unwrap().len(),
        written_after_both,
        "查询和作废期间设备必须 0 次新写入"
    );
}

#[test]
fn restart_and_expired_unseen_launches_return_indeterminate_while_fresh_unseen_still_voids() {
    let rig = rig(false);
    put_workflow(&rig, "wf-unstarted", "preview_ready");
    let now_ms = unix_millis();

    // 1. 模拟服务重启后的旧编号（编号时间早于本次服务启动，且任务记录里没对上）
    let before_restart_lid = format!("lnch-{}-oldboot01", now_ms.saturating_sub(30_000));
    let (st_c, st_b) = desktop(
        &rig.service,
        "/api/workflow",
        serde_json::json!({
            "action": "status",
            "workflow_id": "wf-unstarted",
            "launch_id": before_restart_lid
        }),
    );
    assert_eq!(st_c, 200, "{st_b}");
    assert_eq!(
        st_b["result"]["launch"]["state"], "indeterminate",
        "服务重启后早于启动时刻的旧编号必须答 indeterminate: {st_b}"
    );
    assert_eq!(st_b["result"]["launch"]["voided"], false);

    let (v_c, v_b) = desktop(
        &rig.service,
        "/api/launches/void",
        serde_json::json!({"launch_id": before_restart_lid, "record_id": "wf-unstarted"}),
    );
    assert_eq!(v_c, 200, "{v_b}");
    assert_eq!(
        v_b["result"]["state"], "indeterminate",
        "服务重启后旧编号作废必须答 indeterminate，绝不能说未启动: {v_b}"
    );
    assert_eq!(v_b["result"]["voided"], false, "{v_b}");

    // 2. 超过 5 分钟有效期的旧编号同样答 indeterminate（即使不带 record_id）
    let expired_lid = format!("lnch-{}-over5min1", now_ms.saturating_sub(6 * 60 * 1000));
    let (ev_c, ev_b) = desktop(
        &rig.service,
        "/api/launches/void",
        serde_json::json!({"launch_id": expired_lid}),
    );
    assert_eq!(ev_c, 200, "{ev_b}");
    assert_eq!(ev_b["result"]["state"], "indeterminate", "{ev_b}");
    assert_eq!(ev_b["result"]["voided"], false, "{ev_b}");

    // 3. 有效期内、晚于本次服务启动且确实没见过的编号，仍正常登记作废并返回 voided，且晚到请求被拒
    let fresh_lid = fresh_launch_id("freshvoid1");
    let (fs_c, fs_b) = desktop(
        &rig.service,
        "/api/workflow",
        serde_json::json!({
            "action": "status",
            "workflow_id": "wf-unstarted",
            "launch_id": fresh_lid
        }),
    );
    assert_eq!(fs_c, 200, "{fs_b}");
    assert_eq!(fs_b["result"]["launch"]["state"], "unknown", "{fs_b}");

    let (fv_c, fv_b) = desktop(
        &rig.service,
        "/api/launches/void",
        serde_json::json!({"launch_id": fresh_lid, "record_id": "wf-unstarted"}),
    );
    assert_eq!(fv_c, 200, "{fv_b}");
    assert_eq!(fv_b["result"]["state"], "voided", "{fv_b}");
    assert_eq!(fv_b["result"]["voided"], true, "{fv_b}");

    let (late_c, late_b) = desktop(
        &rig.service,
        "/api/workflow",
        send_body("wf-unstarted", "confirm_send", Some(&fresh_lid)),
    );
    assert_eq!(late_c, 409, "{late_b}");
    assert_eq!(late_b["detail"]["error_code"], "launch_voided");
    assert_device_zero_lines(&rig, "有效期内作废后晚到请求必须被拒");
}

#[test]
fn concurrent_duplicate_approval_rejects_second_with_409_and_executes_once_consistently() {
    // 1. 确定性验证：关联 launch 已处于 Connecting 时，第二次批准必须直接返回 409，绝不执行也不消费审批
    {
        let rig = rig(true);
        put_workflow(&rig, "wf-dup-det", "preview_ready");
        let launch_id = fresh_launch_id("dupdet001");
        let (code, created) = rig.service.dispatch_json(
            "POST",
            "/api/workflow",
            &send_body("wf-dup-det", "confirm_send", Some(&launch_id)),
            laser_contracts::CallerContext::Lan {
                pairing_id: "lan-dup".into(),
            },
        );
        assert_eq!(code, 202, "{created}");
        let approval_id = created["result"]["approval_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let (_, listed) = rig.service.dispatch_json(
            "GET",
            "/v1/approvals?status=pending",
            &serde_json::Value::Null,
            laser_contracts::CallerContext::Desktop,
        );
        let digest = listed["result"]["approvals"][0]["digest"].clone();

        // 模拟第一路批准已切入 Connecting 临界窗口
        let mut first_guard = rig
            .service
            .begin_approval_launch(&approval_id)
            .expect("first begin")
            .expect("must hold guard");

        // 第二路并发批准必须立即返回 409，不执行、设备 0 行
        let (dup_code, dup_body) = desktop(
            &rig.service,
            &format!("/v1/approvals/{approval_id}/approve"),
            serde_json::json!({"digest": digest}),
        );
        assert_eq!(
            dup_code, 409,
            "登记已是 Connecting 时第二次批准必须直接返回 409: {dup_body}"
        );
        assert_device_zero_lines(&rig, "Connecting 期间第二次批准不得执行");

        let _ = first_guard.revert_to_pending_if_not_voided();
    }

    // 2. 30 轮真实并发双批准：每轮设备只执行一次，恰好一路 200 一路 409，启动登记与实际终态完全一致
    for round in 0..30usize {
        let rig = rig(true);
        let wf_id = format!("wf-dup-apr-{round}");
        put_workflow(&rig, &wf_id, "preview_ready");
        let launch_id = fresh_launch_id(&format!("dupapr{round:03}"));

        let (code, created) = rig.service.dispatch_json(
            "POST",
            "/api/workflow",
            &send_body(&wf_id, "confirm_send", Some(&launch_id)),
            laser_contracts::CallerContext::Lan {
                pairing_id: "lan-dup".into(),
            },
        );
        assert_eq!(code, 202, "round {round}: {created}");
        let approval_id = created["result"]["approval_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let (_, listed) = rig.service.dispatch_json(
            "GET",
            "/v1/approvals?status=pending",
            &serde_json::Value::Null,
            laser_contracts::CallerContext::Desktop,
        );
        let digest = listed["result"]["approvals"][0]["digest"].clone();

        let barrier = Arc::new(Barrier::new(2));
        let route = format!("/v1/approvals/{approval_id}/approve");

        let svc1 = rig.service.clone();
        let b1 = barrier.clone();
        let r1 = route.clone();
        let d1 = digest.clone();
        let t1 = std::thread::spawn(move || {
            b1.wait();
            desktop(&svc1, &r1, serde_json::json!({"digest": d1}))
        });

        let svc2 = rig.service.clone();
        let b2 = barrier.clone();
        let r2 = route.clone();
        let d2 = digest.clone();
        let t2 = std::thread::spawn(move || {
            b2.wait();
            desktop(&svc2, &r2, serde_json::json!({"digest": d2}))
        });

        let (c1, b1_resp) = t1.join().unwrap();
        let (c2, b2_resp) = t2.join().unwrap();
        wait_idle(&rig.service);

        let mut codes = vec![c1, c2];
        codes.sort_unstable();
        assert_eq!(
            codes,
            vec![200, 409],
            "round {round}: 并发双批准必须恰好一路 200 一路 409: r1=({c1}, {b1_resp}), r2=({c2}, {b2_resp})"
        );

        let exec_count = rig
            .written
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.trim() == "G1 X10 Y10 F1000")
            .count();
        assert_eq!(
            exec_count, 1,
            "round {round}: 设备必须且只能执行一次（实际 {exec_count} 次）"
        );

        // 启动登记必须与设备已执行完成完全一致，绝不能滞留在 waiting_approval / connecting / rejected
        let (st_code, st_body) = rig.service.dispatch_json(
            "GET",
            &format!("/api/launches/status?launch_id={launch_id}&record_id={wf_id}"),
            &serde_json::Value::Null,
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(st_code, 200, "round {round}: {st_body}");
        assert_eq!(
            st_body["result"]["state"], "finished",
            "round {round}: 启动登记必须与实际完成一致: {st_body}"
        );
        assert_eq!(
            st_body["result"]["voided"], false,
            "round {round}: {st_body}"
        );
        assert_eq!(
            st_body["result"]["terminal_status"], "completed",
            "round {round}: {st_body}"
        );
    }
}
