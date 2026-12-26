use super::*;

#[derive(Clone, Default)]
struct SyncGate(std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>);

impl SyncGate {
    fn signal(&self) {
        let (lock, cvar) = &*self.0;
        let mut ready = lock.lock().unwrap_or_else(|p| p.into_inner());
        *ready = true;
        cvar.notify_all();
    }

    fn wait_timeout(&self, timeout: std::time::Duration) -> bool {
        let (lock, cvar) = &*self.0;
        let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let (guard, _) = cvar
            .wait_timeout_while(guard, timeout, |ready| !*ready)
            .unwrap_or_else(|p| p.into_inner());
        *guard
    }

    fn wait(&self) {
        assert!(
            self.wait_timeout(std::time::Duration::from_secs(5)),
            "SyncGate wait timed out after 5s"
        );
    }
}

fn new_test_service() -> ApiService {
    ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
}

fn new_service_with_transport<F>(open: F) -> ApiService
where
    F: Fn(&laser_device::ConnectionSpec) -> Result<Box<dyn laser_device::DeviceTransport>, String>
        + Send
        + Sync
        + 'static,
{
    new_test_service().with_transport_factory(std::sync::Arc::new(open))
}

fn new_service_in_dir(dir: &std::path::Path) -> ApiService {
    let dir = dir.to_path_buf();
    new_test_service()
        .with_generated_root(dir.clone())
        .with_preview_roots(vec![dir])
}

fn new_service_with_preview_transport<F>(preview_root: &std::path::Path, open: F) -> ApiService
where
    F: Fn(&laser_device::ConnectionSpec) -> Result<Box<dyn laser_device::DeviceTransport>, String>
        + Send
        + Sync
        + 'static,
{
    new_service_with_transport(open).with_preview_roots(vec![preview_root.to_path_buf()])
}

#[test]
fn unknown_stop_state_keeps_exact_transport_for_retry() {
    let fake = laser_device::FakeGrbl::new(Vec::<String>::new());
    let service = new_service_with_transport(|_| panic!("retry must not open another device"));
    service.uncertain_jobs.lock().unwrap().insert(
        "lost-job".into(),
        UncertainJob::from_active(
            &ActiveJob {
                workflow_id: "lost-job".into(),
                mode: "network",
                target: "fake-a".into(),
                cancel: Default::default(),
                progress: Default::default(),
                transport: std::sync::Arc::new(OnlineGrbl(fake.clone())),
                started_at: std::time::Instant::now(),
                spec: None,
            },
            None,
        ),
    );
    assert!(service.active_jobs.lock().unwrap().is_empty());
    let unknown = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action":"emergency_stop","confirmed":true,"job_id":"other"}),
    );
    assert_eq!(unknown["success"], false);
    assert!(fake.realtime().is_empty());
    let result = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action":"emergency_stop","confirmed":true,"job_id":"lost-job"}),
    );
    assert_eq!(result["success"], true, "{result}");
    assert_eq!(fake.realtime(), vec![0x18]);
    let res =
        service.handle_http(b"GET /api/jobs/stop-targets HTTP/1.1\r\nHost: localhost\r\n\r\n");
    let text = String::from_utf8_lossy(&res);
    assert!(
        text.contains("lost-job") && text.contains("unknown"),
        "{text}"
    );
}

#[test]
fn emergency_stop_targets_only_requested_job_and_dry_run_never_writes() {
    let service = new_service_with_transport(|_| panic!("must reuse exact job transport"));
    let devices: Vec<_> = (0..2)
        .map(|_| laser_device::FakeGrbl::new(Vec::<String>::new()))
        .collect();
    for (i, device) in devices.iter().enumerate() {
        service.active_jobs.lock().unwrap().insert(
            format!("job-{i}"),
            std::sync::Arc::new(ActiveJob {
                workflow_id: format!("job-{i}"),
                mode: "network",
                target: format!("127.0.0.1:{}", 2300 + i),
                cancel: Default::default(),
                progress: Default::default(),
                transport: std::sync::Arc::new(device.clone()),
                started_at: std::time::Instant::now(),
                spec: None,
            }),
        );
    }
    for args in [
        serde_json::json!({"action":"soft_reset","confirmed":true}),
        serde_json::json!({"action":"emergency_stop","confirmed":true,"job_id":"unknown"}),
        serde_json::json!({"action":"power_plus_10","job_id":"job-0"}),
        serde_json::json!({"action":"emergency_stop","confirmed":true,"job_id":"job-0","host":"127.0.0.1","telnet_port":2301}),
    ] {
        assert_eq!(
            post_json(&service, "/api/safe-action", &args)["success"],
            false
        );
    }
    let dry = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action":"emergency_stop","job_id":"job-1","dry_run":true}),
    );
    assert_eq!(dry["success"], true);
    assert!(devices.iter().all(|d| d.realtime().is_empty()));
    let result = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action":"emergency_stop","job_id":"job-1","confirmed":true}),
    );
    assert_eq!(result["success"], true);
    assert!(devices[0].realtime().is_empty());
    assert_eq!(devices[1].realtime(), vec![0x18]);
}

#[test]
fn stop_targets_exposes_read_only_progress_for_the_global_panel() {
    let service = new_service_with_transport(|_| panic!("只读查询不得打开设备连接"));
    let device = laser_device::FakeGrbl::new(Vec::<String>::new());
    let progress = std::sync::Arc::new(laser_device::JobProgress::default());
    progress
        .total_lines
        .store(100, std::sync::atomic::Ordering::Relaxed);
    progress
        .lines_sent
        .store(37, std::sync::atomic::Ordering::Relaxed);
    service.active_jobs.lock().unwrap().insert(
        "job-9".into(),
        std::sync::Arc::new(ActiveJob {
            workflow_id: "wf-9".into(),
            mode: "network",
            target: "127.0.0.1:2301".into(),
            cancel: Default::default(),
            progress: progress.clone(),
            transport: std::sync::Arc::new(device.clone()),
            started_at: std::time::Instant::now(),
            spec: None,
        }),
    );
    let res =
        service.handle_http(b"GET /api/jobs/stop-targets HTTP/1.1\r\nHost: localhost\r\n\r\n");
    let text = String::from_utf8_lossy(&res);
    assert!(
        text.contains("\"workflow_id\":\"wf-9\""),
        "浮层需要 workflow_id 才能取消或续雕: {text}"
    );
    assert!(
        text.contains("\"lines_sent\":37") && text.contains("\"total_lines\":100"),
        "浮层需要真实进度: {text}"
    );
    assert!(
        text.contains("\"phase\":\"streaming\"") && text.contains("\"state\":\"running\""),
        "{text}"
    );
    assert!(
        text.contains("\"elapsed_ms\"") && text.contains("\"mode\":\"network\""),
        "{text}"
    );
    assert!(device.realtime().is_empty(), "只读查询不得写实时通道");
}

#[test]
fn safe_action_route_overrides_running_job_without_reopening_transport() {
    let fake = laser_device::FakeGrbl::new(vec!["ok".into()]);
    let fake_clone = fake.clone();
    let service = new_service_with_transport(move |_| Ok(Box::new(fake_clone.clone())));

    // 1. 模拟正在加工任务（注册进 active_jobs）
    let cancel = laser_device::CancellationToken::default();
    let progress = std::sync::Arc::new(laser_device::JobProgress::default());
    progress
        .total_lines
        .store(100, std::sync::atomic::Ordering::Relaxed);
    let active_job = std::sync::Arc::new(ActiveJob {
        workflow_id: "test-job-1".into(),
        started_at: std::time::Instant::now(),
        spec: None,
        target: "127.0.0.1:8080".into(),
        mode: "network",
        cancel: cancel.clone(),
        progress: progress.clone(),
        transport: std::sync::Arc::new(fake.clone()),
    });
    service
        .active_jobs
        .lock()
        .unwrap()
        .insert("test-job-1".into(), active_job);

    // 2. 边刻边调：下发进给速度增加 10%
    let feed_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "feed_plus_10",
        }),
    );
    assert_eq!(feed_res["success"], true, "{feed_res}");
    assert!(feed_res["result"].as_str().unwrap().contains("不停机"));
    assert!(fake.realtime().contains(&0x91));

    // 3. 边刻边调：下发功率降低 10%
    let power_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "power_minus_10",
        }),
    );
    assert_eq!(power_res["success"], true, "{power_res}");
    assert!(power_res["result"].as_str().unwrap().contains("不停机"));
    assert!(fake.realtime().contains(&0x9B));

    // 4. 正在加工时下发移动指令应当被安全拦截
    let move_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "relative_move",
            "x": 10.0,
            "y": 0.0,
            "confirmed": true,
        }),
    );
    assert_eq!(move_res["success"], false);
    assert!(move_res["result"].as_str().unwrap().contains("禁止下发"));

    // 5. 正在加工时下发急停：任务被取消且收到 0x18
    let stop_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
        }),
    );
    assert_eq!(stop_res["success"], true);
    assert!(cancel.is_cancelled());
    assert!(fake.realtime().contains(&0x18));
}

/// 加工中查询状态：走原作业通道写实时状态字节，并直接回报已下发行数（2026-11-02 补测）。
#[test]
fn status_during_active_job_reports_progress_without_ending_the_job() {
    use std::sync::atomic::Ordering;
    let fake = laser_device::FakeGrbl::new(vec!["ok".into()]);
    let fake_clone = fake.clone();
    let service = new_service_with_transport(move |_| Ok(Box::new(fake_clone.clone())));
    let progress = std::sync::Arc::new(laser_device::JobProgress::default());
    progress.total_lines.store(342, Ordering::Relaxed);
    progress.lines_sent.store(120, Ordering::Relaxed);
    let job = std::sync::Arc::new(ActiveJob {
        workflow_id: "wf-status".into(),
        started_at: std::time::Instant::now(),
        spec: None,
        target: "127.0.0.1:8080".into(),
        mode: "network",
        cancel: laser_device::CancellationToken::default(),
        progress: progress.clone(),
        transport: std::sync::Arc::new(fake.clone()),
    });
    service
        .active_jobs
        .lock()
        .unwrap()
        .insert("wf-status".into(), job);

    let res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action": "status"}),
    );
    assert_eq!(res["success"], true, "{res}");
    let text = res["result"].as_str().unwrap_or_default();
    assert!(
        text.contains("设备正在加工中") && text.contains("120/342"),
        "加工中状态必须回报真实行数: {text}"
    );
    assert_eq!(res["detail"], "active_job_streaming");
    assert!(
        fake.realtime().contains(&0x3F),
        "加工中的状态查询必须经原作业通道写实时状态字节"
    );
    assert_eq!(service.active_job_count(), 1, "查询状态不能移除在途作业");
}

#[test]
fn job_worker_outcome_translates_device_errors_to_chinese_diagnostics() {
    let diag = laser_device::diagnose_device_message("error:20");
    assert!(diag.is_some());
    assert!(diag.unwrap().contains("不支持或无效的 G-code 指令"));

    let diag_alarm = laser_device::diagnose_device_message("ALARM:1");
    assert!(diag_alarm.is_some());
    assert!(diag_alarm.unwrap().contains("硬限位开关触发"));
}

#[test]
fn workflow_resume_action_safely_resumes_remaining_code() {
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();

    // 写入一个 5 行 G-code
    let gcode_content = "G21\nG90\nG0 X0 Y0\nG1 X10 Y10 F1000\nM5\n";
    let gcode_path = gen_dir.join("resume_test.gcode");
    std::fs::write(&gcode_path, gcode_content).unwrap();
    let expected_sha = hex::encode(sha2::Sha256::digest(gcode_content.as_bytes()));

    let written_lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = new_service_in_dir(&gen_dir)
        .with_transport_factory(recording_transport_factory(100, written_lines.clone()));

    // 1. 构造一个已取消且断点为 2/5 的 workflow 记录
    let wf_id = "test-resume-wf-001";
    let record = serde_json::json!({
        "workflow_id": wf_id,
        "status": "cancelled",
        "artifacts": {
            "gcode_file": "resume_test.gcode",
            "gcode_sha256": expected_sha,
        },
        "confirmation_snapshot": {
            "gcode_file": "resume_test.gcode",
            "gcode_sha256": expected_sha,
        },
        "send_result": {
            "success": false,
            "target": "127.0.0.1:23",
            "lines_sent": 2,
            "lines_completed": 2,
            "resumable_from_line": 2,
            "resume_boundary_source": "device_hold_ln",
            "total_lines": 5,
            "can_resume": true
        }
    });
    service
        .workflows
        .lock()
        .unwrap()
        .insert(wf_id.into(), record);

    // 2. 调用 resume action
    let resume_req = serde_json::json!({
        "action": "resume",
        "workflow_id": wf_id,
        "confirmed": true,
        "connection_mode": "network",
        "network_host": "127.0.0.1",
        "network_telnet_port": 23
    });
    let res = post_json(&service, "/api/workflow", &resume_req);
    assert_eq!(res["success"], true, "{res}");
    assert_eq!(res["result"]["status"], "sending");
    assert_eq!(res["result"]["send_result"]["lines_sent"], 2);
    assert_eq!(res["result"]["send_result"]["total_lines"], 5);

    // 3. 等待后台续雕线程完成，并验证下发流中包含 $X 解锁命令以及剩余行
    let finished = wait_for_status(&service, wf_id, "completed");
    assert_eq!(finished["result"]["status"], "completed", "{finished}");
    let lines = written_lines.lock().unwrap().clone();
    assert!(
        lines.contains(&"$X".to_string()),
        "恢复首个命令必须下发 $X 解除锁定: {lines:?}"
    );
    assert_eq!(finished["result"]["send_result"]["lines_sent"], 5);
    assert_eq!(finished["result"]["send_result"]["total_lines"], 5);

    // 4. 反向边界：若任务已完成，必须 400 拦截
    let invalid_wf = "test-invalid-resume";
    service.workflows.lock().unwrap().insert(
        invalid_wf.into(),
        serde_json::json!({
            "workflow_id": invalid_wf,
            "status": "completed",
            "send_result": { "lines_sent": 5, "total_lines": 5 }
        }),
    );
    let bad_res = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "resume", "workflow_id": invalid_wf, "confirmed": true
        }),
    );
    assert_eq!(bad_res["success"], false);
    assert_eq!(bad_res["detail"]["error_code"], "workflow_completed");
}

#[test]
fn cancelling_a_resumed_job_without_new_execution_proof_cannot_resume_again() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    struct NoExecutionProofGrbl {
        responses: std::sync::Mutex<std::collections::VecDeque<String>>,
        resumed_laser_line_seen: Arc<AtomicBool>,
    }
    impl laser_device::DeviceTransport for NoExecutionProofGrbl {
        fn write_line(&self, line: &str) -> Result<(), String> {
            let mut responses = self.responses.lock().unwrap();
            if line == "$$" {
                responses.extend(["$30=1000", "$32=1", "ok"].map(str::to_owned));
            } else if !self.resumed_laser_line_seen.load(Ordering::Acquire) {
                if line.starts_with("G1 X20") {
                    self.resumed_laser_line_seen.store(true, Ordering::Release);
                } else {
                    responses.push_back("ok".into());
                }
            }
            Ok(())
        }

        fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
            if command == laser_device::RealtimeCommand::StatusQuery {
                self.responses
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0,0,0>".into());
            }
            Ok(())
        }

        fn read_line(&self) -> Result<Option<String>, String> {
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .map(Some)
                .ok_or_else(|| "timed out".into())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let gcode = "G21\nG90\nG0 X0 Y0\nG1 X20 F1000\nM5\n";
    std::fs::write(dir.path().join("resume_twice.gcode"), gcode).unwrap();
    let sha = hex::encode(sha2::Sha256::digest(gcode.as_bytes()));
    let seen = Arc::new(AtomicBool::new(false));
    let factory_seen = seen.clone();
    let service = new_service_in_dir(dir.path()).with_transport_factory(Arc::new(move |_| {
        Ok(Box::new(NoExecutionProofGrbl {
            responses: Default::default(),
            resumed_laser_line_seen: factory_seen.clone(),
        }))
    }));
    let id = "resume-twice";
    service.workflows.lock().unwrap().insert(
        id.into(),
        serde_json::json!({
            "workflow_id": id,
            "status": "cancelled",
            "artifacts": { "gcode_file": "resume_twice.gcode", "gcode_sha256": sha },
            "confirmation_snapshot": { "gcode_file": "resume_twice.gcode", "gcode_sha256": sha },
            "send_result": {
                "target": "127.0.0.1:23", "lines_sent": 2, "lines_completed": 2,
                "resumable_from_line": 2, "resume_boundary_source": "device_hold_ln",
                "total_lines": 5, "can_resume": true
            }
        }),
    );
    let resume = serde_json::json!({
        "action": "resume", "workflow_id": id, "confirmed": true,
        "connection_mode": "network", "network_host": "127.0.0.1", "network_telnet_port": 23
    });
    let started = post_json(&service, "/api/workflow", &resume);
    assert_eq!(started["success"], true, "{started}");

    let deadline = Instant::now() + Duration::from_secs(2);
    while !seen.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline, "续雕应开始下发剩余刀路");
        std::thread::sleep(Duration::from_millis(5));
    }
    let cancelled = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "cancel", "workflow_id": id
        }),
    );
    assert_eq!(cancelled["success"], true, "{cancelled}");

    let deadline = Instant::now() + Duration::from_secs(2);
    while service.active_job_count() != 0 {
        assert!(Instant::now() < deadline, "取消后作业应收尾");
        std::thread::sleep(Duration::from_millis(5));
    }
    let terminal = wait_for_status(&service, id, "cancelled");
    let sent = &terminal["result"]["send_result"];
    assert_eq!(sent["can_resume"], false, "{terminal}");
    assert_eq!(sent["resumable_from_line"], 0, "{terminal}");
    assert_eq!(sent["resume_boundary_source"], "unproven", "{terminal}");
    let rejected = post_json(&service, "/api/workflow", &resume);
    assert_eq!(
        rejected["detail"]["error_code"], "workflow_not_resumable",
        "{rejected}"
    );
}

/// 走边框用的假设备：实时状态固定为 `status`，记录写入的每一行。
fn status_transport_factory(
    status: &'static str,
    written: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) -> TransportFactory {
    struct StatusGrbl {
        status: &'static str,
        responses: std::sync::Mutex<std::collections::VecDeque<String>>,
        written: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }
    impl laser_device::DeviceTransport for StatusGrbl {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.written.lock().unwrap().push(line.to_owned());
            let mut responses = self.responses.lock().unwrap();
            if line == "$$" {
                responses.extend(["$30=1000", "$32=1", "ok"].map(str::to_owned));
            } else {
                responses.push_back("ok".into());
            }
            Ok(())
        }
        fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
            if command == laser_device::RealtimeCommand::StatusQuery {
                self.responses
                    .lock()
                    .unwrap()
                    .push_back(format!("<{}|MPos:0,0,0|FS:0,0>", self.status));
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(self.responses.lock().unwrap().pop_front())
        }
    }
    std::sync::Arc::new(move |_spec: &laser_device::ConnectionSpec| {
        Ok(Box::new(StatusGrbl {
            status,
            responses: Default::default(),
            written: written.clone(),
        }) as Box<dyn laser_device::DeviceTransport>)
    })
}

/// 走边框默认不出光，勾选弱光才写 M4 S1；设备不在 Idle 时不运动（2026-10-14）。
#[test]
fn framing_defaults_to_laser_off_and_requires_idle_preflight() {
    let framing = |service: &ApiService, power: Option<i64>| {
        let mut body = serde_json::json!({"connection_mode": "network", "network_host": "127.0.0.1", "max_x": 20, "max_y": 10});
        if let Some(power) = power {
            body["power"] = power.into();
        }
        post_json(service, "/api/device/framing", &body)
    };
    let motion = |lines: &[String]| {
        lines
            .iter()
            .filter(|line| {
                line.starts_with("G0") || line.starts_with("G1") || line.starts_with("M4")
            })
            .cloned()
            .collect::<Vec<_>>()
    };

    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = new_test_service()
        .with_transport_factory(status_transport_factory("Idle", written.clone()));
    let off = framing(&service, None);
    assert_eq!(off["success"], true, "{off}");
    assert_eq!(off["result"]["laser_on"], false);
    let lines = written.lock().unwrap().clone();
    assert!(
        !lines.iter().any(|line| line.starts_with("M4")),
        "默认不能出光: {lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.starts_with("G1 X20")),
        "{lines:?}"
    );
    assert_eq!(service.active_job_count(), 0, "完成后不再占用设备");

    // 以激光头当前位置为原点（AI 预览窗“先走边框”）：先 G92 置零，范围可为负，最后回到起点
    written.lock().unwrap().clear();
    let relative = post_json(
        &service,
        "/api/device/framing",
        &serde_json::json!({
            "connection_mode": "network", "network_host": "127.0.0.1", "relative_to_head": true,
            "min_x": -15, "max_x": 15, "min_y": -5, "max_y": 5
        }),
    );
    assert_eq!(relative["success"], true, "{relative}");
    let lines = written.lock().unwrap().clone();
    let g92 = lines
        .iter()
        .position(|line| line.starts_with("G92 X0 Y0"))
        .expect("必须先把当前位置设为原点");
    let first_move = lines
        .iter()
        .position(|line| line.starts_with("G0") || line.starts_with("G1"))
        .unwrap();
    assert!(g92 < first_move, "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("G0 X-15.000 Y-5.000")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .rfind(|line| line.starts_with("G0") || line.starts_with("G1"))
            .unwrap()
            .starts_with("G0 X0 Y0"),
        "{lines:?}"
    );

    written.lock().unwrap().clear();
    let weak = framing(&service, Some(1));
    assert_eq!(weak["result"]["laser_on"], true, "{weak}");
    assert!(
        written.lock().unwrap().iter().any(|line| line == "M4 S1"),
        "{:?}",
        written.lock().unwrap()
    );

    let alarm_written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let alarm = new_test_service()
        .with_transport_factory(status_transport_factory("Alarm", alarm_written.clone()));
    let refused = framing(&alarm, Some(1));
    assert_eq!(
        refused["detail"]["error_code"], "device_preflight_failed",
        "{refused}"
    );
    assert!(
        motion(&alarm_written.lock().unwrap()).is_empty(),
        "预检失败不能运动: {:?}",
        alarm_written.lock().unwrap()
    );
}

/// 2026-11-16 橡皮筋走边框：带 `outline` 时沿多边形走（默认仍不出光），非法轮廓在打开设备前 400 拒绝。
#[test]
fn outline_framing_traces_the_polygon_and_rejects_bad_outlines_before_touching_the_device() {
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = new_test_service()
        .with_transport_factory(status_transport_factory("Idle", written.clone()));
    let body = |outline: serde_json::Value| {
        serde_json::json!({
            "connection_mode": "network", "network_host": "127.0.0.1", "relative_to_head": true,
            "min_x": -10, "max_x": 10, "min_y": -10, "max_y": 5, "outline": outline
        })
    };
    let ok = post_json(
        &service,
        "/api/device/framing",
        &body(serde_json::json!([[-10, -10], [10, -10], [0, 5]])),
    );
    assert_eq!(ok["success"], true, "{ok}");
    let lines = written.lock().unwrap().clone();
    assert!(
        lines.iter().any(|l| l.starts_with("G0 X-10.000 Y-10.000")),
        "{lines:?}"
    );
    let lit_moves: Vec<&String> = lines.iter().filter(|l| l.starts_with("G1 ")).collect();
    assert_eq!(lit_moves.len(), 3, "三角形三条边：{lines:?}");
    assert!(lit_moves[1].starts_with("G1 X0.000 Y5.000"), "{lines:?}");
    assert!(!lines.iter().any(|l| l.starts_with("M4")), "默认不出光");

    for bad in [
        serde_json::json!([[0, 0], [1, 1]]),
        serde_json::json!([[0, 0], [50, 0], [0, 1]]),
        serde_json::json!([[0, 0], ["a", 0], [0, 1]]),
        serde_json::json!("triangle"),
    ] {
        written.lock().unwrap().clear();
        let refused = post_json(&service, "/api/device/framing", &body(bad.clone()));
        assert_eq!(
            refused["detail"]["error_code"], "framing_params_invalid",
            "{bad} → {refused}"
        );
        assert!(written.lock().unwrap().is_empty(), "非法轮廓不能碰设备");
    }
    assert!(
        crate::safe_action::framing_approval_summary(
            body(serde_json::json!([[-10, -10], [10, -10], [0, 5]]))
                .as_object()
                .unwrap()
        )
        .contains("沿图形外轮廓 3 个点")
    );
}

/// 走边框的 `power` / `feed_rate` 必须是范围内整数：溢出不能回绕（4294968096 曾变成 S800），
/// 越界与非整数在打开设备前 400 拒绝；合法值原样写进 G-code（2026-11-05）。
#[test]
fn framing_rejects_overflowing_or_out_of_range_power_and_feed() {
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = new_test_service()
        .with_transport_factory(status_transport_factory("Idle", written.clone()));
    let framing = |extra: serde_json::Value| {
        let mut body = serde_json::json!({"connection_mode": "network", "network_host": "127.0.0.1", "max_x": 20, "max_y": 10});
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        post_json(&service, "/api/device/framing", &body)
    };
    let rejected = [
        serde_json::json!({"power": 4_294_968_096_u64}),
        serde_json::json!({"power": 1001}),
        serde_json::json!({"power": -1}),
        serde_json::json!({"power": 12.5}),
        serde_json::json!({"power": "800"}),
        serde_json::json!({"feed_rate": 4_294_969_296_u64}),
        serde_json::json!({"feed_rate": 0}),
        serde_json::json!({"feed_rate": 20_001}),
    ];
    for extra in rejected {
        let result = framing(extra.clone());
        assert_eq!(result["success"], false, "{extra}: {result}");
        assert_eq!(
            result["detail"]["error_code"], "framing_params_invalid",
            "{extra}: {result}"
        );
        assert!(
            written.lock().unwrap().is_empty(),
            "参数无效时不能连接或写设备: {extra}"
        );
    }

    let accepted = framing(serde_json::json!({"power": 1000, "feed_rate": 2500}));
    assert_eq!(accepted["success"], true, "{accepted}");
    let lines = written.lock().unwrap().clone();
    assert!(lines.iter().any(|line| line == "M4 S1000"), "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("G1 X20") && line.ends_with("F2500")),
        "{lines:?}"
    );
}

/// 动作名大小写不敏感（与 laser-tools 一致）：运行中的作业收到 `Emergency_Stop` / `EMERGENCY_STOP`
/// 必须走原任务通道写出实时 0x18，不能落空或另开新连接（2026-11-05）。
#[test]
fn mixed_case_emergency_stop_during_running_job_writes_realtime_estop() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    struct GatedRecordingGrbl {
        responses: std::sync::Mutex<std::collections::VecDeque<String>>,
        realtime: std::sync::Arc<std::sync::Mutex<Vec<laser_device::RealtimeCommand>>>,
        gate: std::sync::Arc<AtomicBool>,
    }
    impl laser_device::DeviceTransport for GatedRecordingGrbl {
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
            while !self.gate.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Ok(())
        }
        fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
            if command == laser_device::RealtimeCommand::StatusQuery {
                self.responses
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0,0,0|FS:0,0>".into());
            } else {
                self.realtime.lock().unwrap().push(command);
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(self.responses.lock().unwrap().pop_front())
        }
    }
    let gate = std::sync::Arc::new(AtomicBool::new(false));
    let realtime = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let opens = std::sync::Arc::new(AtomicUsize::new(0));
    let factory: TransportFactory = {
        let (gate, realtime, opens) = (gate.clone(), realtime.clone(), opens.clone());
        std::sync::Arc::new(move |_spec: &laser_device::ConnectionSpec| {
            opens.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(GatedRecordingGrbl {
                responses: Default::default(),
                realtime: realtime.clone(),
                gate: gate.clone(),
            }) as Box<dyn laser_device::DeviceTransport>)
        })
    };
    let service = std::sync::Arc::new(new_test_service().with_transport_factory(factory));
    let runner = {
        let service = service.clone();
        std::thread::spawn(move || {
            post_json(
                &service,
                "/api/device/framing",
                &serde_json::json!({
                    "connection_mode": "network", "network_host": "127.0.0.1", "max_x": 10, "max_y": 10
                }),
            )
        })
    };
    let targets_request = b"GET /api/jobs/stop-targets HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let start = std::time::Instant::now();
    let job_id = loop {
        let targets = parse_json_response(&service.handle_http(targets_request));
        if let Some(id) = targets["result"]["jobs"][0]["job_id"].as_str() {
            break id.to_owned();
        }
        if runner.is_finished() || start.elapsed() > std::time::Duration::from_secs(10) {
            gate.store(true, Ordering::SeqCst);
            panic!("走边框没有登记为活动作业: {}", runner.join().unwrap());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert_eq!(opens.load(Ordering::SeqCst), 1);

    let stop = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action": "Emergency_Stop", "confirmed": true}),
    );
    assert_eq!(stop["success"], true, "{stop}");
    assert!(
        stop["result"].as_str().unwrap_or("").contains("原设备通道"),
        "{stop}"
    );
    assert_eq!(
        *realtime.lock().unwrap(),
        vec![laser_device::RealtimeCommand::EmergencyStop]
    );
    assert_eq!(
        opens.load(Ordering::SeqCst),
        1,
        "急停必须复用运行中任务的通道，不能另开连接"
    );

    let by_id = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action": " EMERGENCY_STOP ", "confirmed": true, "job_id": job_id}),
    );
    assert_eq!(by_id["success"], true, "{by_id}");
    assert_eq!(
        realtime.lock().unwrap().len(),
        2,
        "按任务编号的大写急停也要写出 0x18"
    );
    assert_eq!(opens.load(Ordering::SeqCst), 1);

    gate.store(true, Ordering::SeqCst);
    let result = runner.join().unwrap();
    assert_eq!(
        result["detail"]["error_code"], "framing_cancelled",
        "{result}"
    );
}

/// 走边框运行中登记为活动作业：顶栏急停能找到并停止它，结束后保留为“待确认停止”（2026-10-14）。
#[test]
fn framing_is_listed_in_stop_targets_and_can_be_emergency_stopped() {
    let gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let service = std::sync::Arc::new(
        new_test_service().with_transport_factory(gated_transport_factory(gate.clone())),
    );
    let runner = {
        let service = service.clone();
        std::thread::spawn(move || {
            post_json(
                &service,
                "/api/device/framing",
                &serde_json::json!({
                    "connection_mode": "network", "network_host": "127.0.0.1", "max_x": 10, "max_y": 10
                }),
            )
        })
    };
    let targets_request = b"GET /api/jobs/stop-targets HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let start = std::time::Instant::now();
    let job_id = loop {
        let targets = parse_json_response(&service.handle_http(targets_request));
        if let Some(id) = targets["result"]["jobs"][0]["job_id"].as_str() {
            assert_eq!(targets["result"]["jobs"][0]["state"], "running");
            break id.to_owned();
        }
        if runner.is_finished() || start.elapsed() > std::time::Duration::from_secs(5) {
            gate.store(true, std::sync::atomic::Ordering::SeqCst);
            panic!("走边框没有登记为活动作业: {}", runner.join().unwrap());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(job_id.starts_with("framing-"), "{job_id}");
    let busy = post_json(
        &service,
        "/api/device/framing",
        &serde_json::json!({
            "connection_mode": "network", "network_host": "127.0.0.1", "max_x": 10, "max_y": 10
        }),
    );
    assert_eq!(busy["detail"]["error_code"], "device_busy", "{busy}");
    let stop = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop", "confirmed": true, "job_id": job_id
        }),
    );
    assert_eq!(stop["success"], true, "{stop}");
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    let result = runner.join().unwrap();
    assert_eq!(
        result["detail"]["error_code"], "framing_cancelled",
        "{result}"
    );
    assert_eq!(service.active_job_count(), 0);
    let targets = parse_json_response(&service.handle_http(targets_request));
    assert_eq!(
        targets["result"]["jobs"][0]["state"], "unknown",
        "停止未确认，保留原通道供重试急停: {targets}"
    );
}

#[test]
fn exclusive_serial_transport_keeps_uncertain_for_voice_stop_and_releases_before_reopen() {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct ExclusiveGrbl {
        port_in_use: std::sync::Arc<AtomicBool>,
        responses: std::sync::Mutex<std::collections::VecDeque<String>>,
        realtime: std::sync::Arc<std::sync::Mutex<Vec<laser_device::RealtimeCommand>>>,
        block_lines: bool,
        gate: std::sync::Arc<AtomicBool>,
    }
    impl Drop for ExclusiveGrbl {
        fn drop(&mut self) {
            self.port_in_use.store(false, Ordering::SeqCst);
        }
    }
    impl laser_device::DeviceTransport for ExclusiveGrbl {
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
            if self.block_lines {
                while !self.gate.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                return Ok(());
            }
            self.responses.lock().unwrap().push_back("ok".into());
            Ok(())
        }
        fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
            self.realtime.lock().unwrap().push(command);
            if command == laser_device::RealtimeCommand::StatusQuery {
                self.responses
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0,0,0|FS:0,0>".into());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            // 没有应答就是读超时，不是对方断开
            match self.responses.lock().unwrap().pop_front() {
                Some(line) => Ok(Some(line)),
                None => Err("read timed out".into()),
            }
        }
    }

    let port_in_use = std::sync::Arc::new(AtomicBool::new(false));
    let gate = std::sync::Arc::new(AtomicBool::new(false));
    let first_run = std::sync::Arc::new(AtomicBool::new(true));
    let fail_open = std::sync::Arc::new(AtomicBool::new(false));
    let realtime_log = std::sync::Arc::new(std::sync::Mutex::new(Vec::<
        laser_device::RealtimeCommand,
    >::new()));

    let port_flag = port_in_use.clone();
    let gate_flag = gate.clone();
    let first_flag = first_run.clone();
    let fail_flag = fail_open.clone();
    let rt_flag = realtime_log.clone();
    let factory: TransportFactory = std::sync::Arc::new(move |_spec| {
        if port_flag.load(Ordering::SeqCst) {
            return Err("Access is denied: 独占串口仍被旧句柄占用".into());
        }
        if fail_flag.load(Ordering::SeqCst) {
            return Err("串口设备暂时不可达".into());
        }
        port_flag.store(true, Ordering::SeqCst);
        let block_lines = first_flag.swap(false, Ordering::SeqCst);
        Ok(Box::new(ExclusiveGrbl {
            port_in_use: port_flag.clone(),
            responses: Default::default(),
            realtime: rt_flag.clone(),
            block_lines,
            gate: gate_flag.clone(),
        }))
    });

    let mut settings = test_loopback_settings();
    settings.default_connection_mode = "serial".into();
    let service = std::sync::Arc::new(
        ApiService::new(settings, laser_contracts::builtin_material_library())
            .with_serial_port_lister(std::sync::Arc::new(|| vec!["COM3".into()]))
            .with_transport_factory(factory),
    );

    // 1. 启动串口走边框并通过 /api/workflow cancel 取消，结束后进入 uncertain_jobs
    let srv = service.clone();
    let framing_thread = std::thread::spawn(move || {
        post_json(
            &srv,
            "/api/device/framing",
            &serde_json::json!({"connection_mode": "serial", "port": "COM3", "max_x": 10, "max_y": 10}),
        )
    });
    let start = std::time::Instant::now();
    let framing_id = loop {
        let targets = parse_json_response(
            &service.handle_http(b"GET /api/jobs/stop-targets HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        );
        if let Some(id) = targets["result"]["jobs"][0]["job_id"].as_str() {
            break id.to_owned();
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "framing did not start"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };

    // 验证加工期间 probe_connections 不打开冲突串口而直接回报连接正常
    let probe_busy = post_json(
        &service,
        "/api/connection/check",
        &serde_json::json!({"connection_mode": "serial", "port": "COM3"}),
    );
    assert_eq!(probe_busy["result"]["connected"], true, "{probe_busy}");

    // /api/workflow cancel 对走边框返回 200 而不是 404
    let cancelled = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "cancel", "workflow_id": framing_id}),
    );
    assert_eq!(cancelled["success"], true, "{cancelled}");
    assert_eq!(cancelled["result"]["status"], "cancelled");

    gate.store(true, Ordering::SeqCst);
    let framing_res = framing_thread.join().unwrap();
    assert_eq!(
        framing_res["detail"]["error_code"], "framing_cancelled",
        "{framing_res}"
    );
    assert!(
        port_in_use.load(Ordering::SeqCst),
        "待确认停止期间保留原句柄供急停重试"
    );

    // 2. 语音快速急停（不传 job_id、不传串口）直接命中 uncertain_jobs 原句柄写出 0x18
    realtime_log.lock().unwrap().clear();
    let fast_stop = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action": "emergency_stop", "confirmed": true}),
    );
    assert_eq!(fast_stop["success"], true, "{fast_stop}");
    assert!(
        realtime_log
            .lock()
            .unwrap()
            .contains(&laser_device::RealtimeCommand::EmergencyStop)
    );

    // 3. 重连或探测失败不得弄丢 uncertain_jobs：模拟端口打不开时先走重连，记录必须仍在 stop-targets
    fail_open.store(true, Ordering::SeqCst);
    let failed_framing = post_json(
        &service,
        "/api/device/framing",
        &serde_json::json!({"connection_mode": "serial", "port": "COM3", "max_x": 10, "max_y": 10}),
    );
    assert_eq!(failed_framing["success"], false, "{failed_framing}");
    assert!(
        !port_in_use.load(Ordering::SeqCst),
        "重连前旧串口句柄已被彻底释放（无残留 Arc）"
    );
    let targets_after_fail = parse_json_response(
        &service.handle_http(b"GET /api/jobs/stop-targets HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(
        targets_after_fail["result"]["jobs"][0]["job_id"], framing_id,
        "重连失败时绝不能删除待确认停止记录: {targets_after_fail}"
    );
    assert_eq!(targets_after_fail["result"]["jobs"][0]["state"], "unknown");
    // 恢复串口可用后：无编号急停仍可通过保留的 spec 重开端口并发出 0x18
    fail_open.store(false, Ordering::SeqCst);
    realtime_log.lock().unwrap().clear();
    let retry_stop = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action": "emergency_stop", "confirmed": true}),
    );
    assert_eq!(retry_stop["success"], true, "{retry_stop}");
    assert!(
        realtime_log
            .lock()
            .unwrap()
            .contains(&laser_device::RealtimeCommand::EmergencyStop)
    );

    // 4. 在同一串口成功启动并通过预检完成新任务后，旧 uncertain 记录自动清除且句柄正常释放
    let second = post_json(
        &service,
        "/api/device/framing",
        &serde_json::json!({"connection_mode": "serial", "port": "COM3", "max_x": 10, "max_y": 10}),
    );
    assert_eq!(second["success"], true, "{second}");
    assert!(!port_in_use.load(Ordering::SeqCst), "正常完成后句柄已释放");
    assert!(service.uncertain_jobs.lock().unwrap().is_empty());

    // 5. acknowledge-stop 必须同时携带非空 job_id 与 confirmed=true，拒绝缺省/false/无编号全量清空与语音调用方
    let dummy = laser_device::FakeGrbl::new(Vec::<String>::new());
    service.uncertain_jobs.lock().unwrap().insert(
        "uncertain-1".into(),
        UncertainJob::from_active(
            &ActiveJob {
                workflow_id: "uncertain-1".into(),
                mode: "serial",
                target: "COM3@115200".into(),
                cancel: Default::default(),
                progress: Default::default(),
                transport: std::sync::Arc::new(dummy),
                started_at: std::time::Instant::now(),
                spec: None,
            },
            None,
        ),
    );
    for invalid_body in [
        serde_json::json!({"job_id": "uncertain-1"}),
        serde_json::json!({"job_id": "uncertain-1", "confirmed": false}),
        serde_json::json!({"confirmed": true}),
    ] {
        let rejected = post_json(&service, "/api/jobs/acknowledge-stop", &invalid_body);
        assert_eq!(
            rejected["success"], false,
            "invalid body must be rejected: {invalid_body}"
        );
        assert!(!service.uncertain_jobs.lock().unwrap().is_empty());
    }
    for denied_ctx in [
        laser_contracts::CallerContext::McpBridge,
        laser_contracts::CallerContext::Voice {
            device_id: "dev-1".into(),
            session_id: "sess-1".into(),
        },
    ] {
        let ack_body = r#"{"job_id":"uncertain-1","confirmed":true}"#;
        let raw_req = format!(
            "POST /api/jobs/acknowledge-stop HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{ack_body}",
            ack_body.len()
        );
        let raw_denied = service.handle_http_with_ctx(raw_req.as_bytes(), denied_ctx);
        assert!(String::from_utf8_lossy(&raw_denied).starts_with("HTTP/1.1 403"));
        assert!(!service.uncertain_jobs.lock().unwrap().is_empty());
    }

    let ack = post_json(
        &service,
        "/api/jobs/acknowledge-stop",
        &serde_json::json!({"job_id": "uncertain-1", "confirmed": true}),
    );
    assert_eq!(ack["success"], true, "{ack}");
    assert_eq!(ack["result"]["acknowledged"], true);
    assert!(service.uncertain_jobs.lock().unwrap().is_empty());
}

#[test]
fn workflow_resume_requires_confirmed_true_and_verifies_physical_gcode_sha() {
    for use_store in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let gen_dir = temp.path().join("generated");
        std::fs::create_dir_all(&gen_dir).unwrap();
        let gcode_content = "G21\nG90\nG0 X0 Y0\nG1 X10 Y10 F1000\nM5\n";
        let gcode_path = gen_dir.join("resume_gate.gcode");
        std::fs::write(&gcode_path, gcode_content).unwrap();
        let expected_sha = hex::encode(Sha256::digest(gcode_content.as_bytes()));

        let mut service =
            new_service_in_dir(&gen_dir).with_transport_factory(fake_transport_factory(100));
        let wf_id = "wf-resume-gate";
        let payload = serde_json::json!({
            "workflow_id": wf_id,
            "status": "cancelled",
            "artifacts": { "gcode_file": "resume_gate.gcode", "gcode_sha256": expected_sha },
            "confirmation_snapshot": { "gcode_file": "resume_gate.gcode", "gcode_sha256": expected_sha },
            "send_result": { "success": false, "target": "tcp://127.0.0.1:23", "lines_sent": 2, "lines_completed": 2, "resumable_from_line": 2, "resume_boundary_source": "device_hold_ln", "total_lines": 5, "can_resume": true }
        });
        if use_store {
            let db = std::sync::Arc::new(std::sync::Mutex::new(
                laser_runtime::RuntimeDb::open_memory().unwrap(),
            ));
            use laser_runtime::RuntimeStore;
            db.put(&laser_runtime::StoredRecord {
                kind: laser_runtime::RecordKind::Workflow,
                id: wf_id.into(),
                status: Some("cancelled".into()),
                payload,
            })
            .unwrap();
            service = service.with_runtime_db(db);
        } else {
            service
                .workflows
                .lock()
                .unwrap()
                .insert(wf_id.into(), payload);
        }

        // 未传 confirmed（缺省 false）必须 400 拒绝
        let raw_unconfirmed = service.handle_http(
            format!(
                "POST /api/workflow HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                r#"{"action":"resume","workflow_id":"wf-resume-gate"}"#.len(),
                r#"{"action":"resume","workflow_id":"wf-resume-gate"}"#
            )
            .as_bytes(),
        );
        assert!(
            String::from_utf8_lossy(&raw_unconfirmed).starts_with("HTTP/1.1 400"),
            "{use_store}"
        );
        assert_eq!(parse_json_response(&raw_unconfirmed)["success"], false);

        // 合法续雕（文件未改 + confirmed=true）：必须通过门禁并从断点行启动
        let valid_resume = post_json(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "resume",
                "workflow_id": wf_id,
                "confirmed": true,
                "connection_mode": "network",
                "network_host": "127.0.0.1"
            }),
        );
        assert_eq!(valid_resume["success"], true, "{valid_resume}");
        assert_eq!(
            valid_resume["result"]["send_result"]["resumed"], true,
            "{valid_resume}"
        );
        let wait_start = std::time::Instant::now();
        while !service.active_jobs.lock().unwrap().is_empty() {
            assert!(wait_start.elapsed() < std::time::Duration::from_secs(3));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // 重新置回 cancelled 后篡改落盘刀路：即使 confirmed=true 也必须被 authorize_send 拦截
        let payload_again = serde_json::json!({
            "workflow_id": wf_id,
            "status": "cancelled",
            "artifacts": { "gcode_file": "resume_gate.gcode", "gcode_sha256": expected_sha },
            "confirmation_snapshot": { "gcode_file": "resume_gate.gcode", "gcode_sha256": expected_sha },
            "send_result": { "success": false, "target": "tcp://127.0.0.1:23", "lines_sent": 2, "lines_completed": 2, "resumable_from_line": 2, "resume_boundary_source": "device_hold_ln", "total_lines": 5, "can_resume": true }
        });
        if let Some(store) = service.store.as_ref() {
            store
                .put(&laser_runtime::StoredRecord {
                    kind: laser_runtime::RecordKind::Workflow,
                    id: wf_id.into(),
                    status: Some("cancelled".into()),
                    payload: payload_again,
                })
                .unwrap();
        } else {
            service
                .workflows
                .lock()
                .unwrap()
                .insert(wf_id.into(), payload_again);
        }
        std::fs::write(
            &gcode_path,
            "G21\nG90\nG0 X999 Y999\nG1 X10 Y10 F1000\nM5\n",
        )
        .unwrap();
        let tampered = post_json(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "resume",
                "workflow_id": wf_id,
                "confirmed": true,
                "connection_mode": "network",
                "network_host": "127.0.0.1"
            }),
        );
        assert_eq!(tampered["success"], false, "{tampered}");
        assert_eq!(tampered["detail"]["error_code"], "send_gate_rejected");
    }
}

#[test]
fn resume_reconstructs_g92_offset_modals_and_rejects_sd_offline() {
    let prefix = vec![
        "G21".to_owned(),
        "G90".to_owned(),
        "M5".to_owned(),
        "G92 X-15.000 Y-5.000".to_owned(),
        "M4 S0".to_owned(),
        "G0 X-15.000 Y-5.000 F3000".to_owned(),
        "G1 X15.000 Y-5.000 F1200 S450".to_owned(),
    ];
    // 开工时 MPos=(100,50,0) 处执行了 G92 X-15 Y-5；急停减速后停在 MPos=(132,53,0)，0x18 清空了 G92/F/M4
    let plan = build_resume_plan(&prefix, Some((100.0, 50.0, 0.0)), Some((132.0, 53.0, 0.0)));
    assert_eq!(plan.preamble[0], "M5 S0");
    assert!(
        plan.preamble.contains(&"G92 X17.000 Y-2.000".to_owned()),
        "必须根据 origin_mpos 与 current_mpos 精确还原 G92 偏移: {:?}",
        plan.preamble
    );
    assert!(
        plan.preamble.contains(&"G0 X15.000 Y-5.000".to_owned()),
        "必须在激光关闭态快速回到断点期望坐标: {:?}",
        plan.preamble
    );
    assert!(
        plan.preamble.contains(&"G1 F1200.000 S0".to_owned()),
        "必须恢复切割进给率 F1200 以避免 error:22: {:?}",
        plan.preamble
    );
    assert!(
        plan.preamble.contains(&"M4 S0".to_owned()),
        "必须以零功率恢复 M4 动态激光模式: {:?}",
        plan.preamble
    );

    let mut remaining = vec![
        "G1 X15.000 Y5.000".to_owned(),
        "G1 X-15.000 Y5.000 S300".to_owned(),
    ];
    apply_modal_spindle_to_remaining(
        &mut remaining,
        plan.modal_spindle_s,
        plan.resume_in_cut_motion,
    );
    assert_eq!(remaining[0], "G1 X15.000 Y5.000 S450");
    assert_eq!(remaining[1], "G1 X-15.000 Y5.000 S300");

    // 断点正好在两条轮廓之间：下一行是自带 S0 的空走，不能把上一条的功率补到它或后面的行上
    let mut next_contour = vec![
        "G0 X0.000 Y0.000 S0".to_owned(),
        "G1 X5.000 Y0.000 S300".to_owned(),
    ];
    let untouched = next_contour.clone();
    apply_modal_spindle_to_remaining(
        &mut next_contour,
        plan.modal_spindle_s,
        plan.resume_in_cut_motion,
    );
    assert_eq!(next_contour, untouched);

    // 含行内注释 `;` / `(...)` 与省略 G2 的多段模态圆弧：忽略注释里的伪词，S 功率插在 `;` 之前并补回 G2
    let arc_prefix = vec![
        "G21 (unit mm; X999 S999)".to_owned(),
        "G90".to_owned(),
        "M4 S0".to_owned(),
        "G2 X10.000 Y10.000 I5.000 J0.000 F900 S450 ; pass1 G91 X500 S1000".to_owned(),
    ];
    let arc_plan = build_resume_plan(&arc_prefix, Some((0.0, 0.0, 0.0)), Some((10.0, 10.0, 0.0)));
    assert_eq!(arc_plan.modal_spindle_s, Some(450.0));
    assert_eq!(arc_plan.modal_arc_mode, Some("G2"));
    assert!(
        arc_plan.preamble.contains(&"G0 X10.000 Y10.000".to_owned()),
        "注释中的伪坐标词不得污染预定位: {:?}",
        arc_plan.preamble
    );
    let mut arc_remaining = vec!["X20.000 Y0.000 I5.000 J-10.000 ; arc cont".to_owned()];
    crate::resume::apply_resume_modals_to_remaining(
        &mut arc_remaining,
        arc_plan.modal_spindle_s,
        arc_plan.modal_arc_mode,
        arc_plan.resume_in_cut_motion,
    );
    assert_eq!(
        arc_remaining[0],
        "G2 X20.000 Y0.000 I5.000 J-10.000 S450 ; arc cont"
    );

    // 纯 G91 增量刀路（无 G90/G92）：急停减速滑行后必须按物理位移差 G91 G0 纠偏再恢复 G91 模态
    let g91_prefix = vec![
        "G21".to_owned(),
        "G91".to_owned(),
        "M4 S0".to_owned(),
        "G1 X10.000 Y5.000 F1200 S500".to_owned(),
    ];
    let g91_plan = build_resume_plan(
        &g91_prefix,
        Some((100.0, 200.0, 0.0)),
        Some((112.5, 204.0, 0.0)),
    );
    assert!(
        g91_plan.preamble.contains(&"G0 X-2.500 Y1.000".to_owned()),
        "纯 G91 刀路应根据 MPos 物理差输出增量预定位: {:?}",
        g91_plan.preamble
    );
    assert_eq!(g91_plan.preamble.last().map(String::as_str), Some("G91"));

    // SD 脱机作业记录必须拒绝按行断点续雕
    let temp = tempfile::tempdir().unwrap();
    let service = new_service_in_dir(temp.path());
    service.workflows.lock().unwrap().insert(
        "wf-sd-no-resume".into(),
        serde_json::json!({
            "workflow_id": "wf-sd-no-resume",
            "status": "cancelled",
            "send_result": {
                "mode": "sd_offline",
                "can_resume": false,
                "lines_sent": 10,
                "total_lines": 50
            }
        }),
    );
    let rejected = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "resume",
            "workflow_id": "wf-sd-no-resume",
            "confirmed": true
        }),
    );
    assert_eq!(rejected["success"], false);
    assert_eq!(rejected["detail"]["error_code"], "workflow_not_resumable");
}

#[test]
fn resume_target_equivalence_blocks_cross_machine_and_tampered_resume_skips_unlock() {
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let gcode = "G21\nG90\nG0 X0 Y0\nG1 X10 Y10 F1000\nM5\n";
    let gcode_path = gen_dir.join("dual_target.gcode");
    std::fs::write(&gcode_path, gcode).unwrap();
    let expected_sha = hex::encode(sha2::Sha256::digest(gcode.as_bytes()));

    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = new_service_in_dir(&gen_dir)
        .with_transport_factory(recording_transport_factory(100, written.clone()));

    let insert_wf = |id: &str, target: &str| {
        service.workflows.lock().unwrap().insert(
            id.into(),
            serde_json::json!({
                "workflow_id": id,
                "status": "cancelled",
                "artifacts": { "gcode_file": "dual_target.gcode", "gcode_sha256": expected_sha },
                "confirmation_snapshot": { "gcode_file": "dual_target.gcode", "gcode_sha256": expected_sha },
                "send_result": {
                    "success": false,
                    "target": target,
                    "lines_sent": 4,
                    "lines_completed": 2,
                    "resumable_from_line": 2,
                    "resume_boundary_source": "device_hold_ln",
                    "total_lines": 5,
                    "can_resume": true
                }
            }),
        );
    };

    // 1. TCP 等价历史串 tcp://127.0.0.1:23 与规范串 127.0.0.1:23 互通，且仅从 resumable_from_line=2 续刻（不用 ACK=4）
    insert_wf("wf-tcp-legacy", "tcp://127.0.0.1:23");
    let ok_tcp = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "resume",
            "workflow_id": "wf-tcp-legacy",
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(ok_tcp["success"], true, "{ok_tcp}");
    assert_eq!(ok_tcp["result"]["send_result"]["lines_sent"], 2);
    wait_for_status(&service, "wf-tcp-legacy", "completed");

    // 2. TCP 换主机、换端口或无意义 target 必须被拦截
    insert_wf("wf-tcp-mismatch", "127.0.0.1:23");
    for (host, port) in [("127.0.0.2", 23), ("127.0.0.1", 24)] {
        let bad = post_json(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "resume",
                "workflow_id": "wf-tcp-mismatch",
                "confirmed": true,
                "connection_mode": "network",
                "network_host": host,
                "network_telnet_port": port
            }),
        );
        assert_eq!(bad["success"], false, "{host}:{port}");
        assert_eq!(bad["detail"]["error_code"], "workflow_not_resumable");
    }

    // 3. 串口双目标兼容：serial:COM3:115200 匹配 com3@115200，但拒绝 COM4 或 9600 波特率
    insert_wf("wf-serial-equiv", "serial:COM3:115200");
    let ok_serial = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "resume",
            "workflow_id": "wf-serial-equiv",
            "confirmed": true,
            "connection_mode": "serial",
            "port": "com3",
            "baudrate": 115200
        }),
    );
    assert_eq!(ok_serial["success"], true, "{ok_serial}");
    wait_for_status(&service, "wf-serial-equiv", "completed");

    insert_wf("wf-serial-bad", "COM3@115200");
    for (port, baud) in [("COM4", 115200), ("COM3", 9600)] {
        let bad = post_json(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "resume",
                "workflow_id": "wf-serial-bad",
                "confirmed": true,
                "connection_mode": "serial",
                "port": port,
                "baudrate": baud
            }),
        );
        assert_eq!(bad["success"], false, "{port}@{baud}");
        assert_eq!(bad["detail"]["error_code"], "workflow_not_resumable");
    }

    insert_wf("wf-garbage-target", "invalid://garbage");
    let bad_garbage = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "resume",
            "workflow_id": "wf-garbage-target",
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1"
        }),
    );
    assert_eq!(
        bad_garbage["detail"]["error_code"],
        "workflow_not_resumable"
    );

    // 3b. 缺失安全来源标记 resume_boundary_source=device_hold_ln 的旧版 ACK-only 记录必须拒绝续雕
    service.workflows.lock().unwrap().insert(
        "wf-legacy-ack-only".into(),
        serde_json::json!({
            "workflow_id": "wf-legacy-ack-only",
            "status": "cancelled",
            "artifacts": { "gcode_file": "dual_target.gcode", "gcode_sha256": expected_sha },
            "confirmation_snapshot": { "gcode_file": "dual_target.gcode", "gcode_sha256": expected_sha },
            "send_result": {
                "success": false,
                "target": "127.0.0.1:23",
                "lines_sent": 3,
                "resumable_from_line": 3,
                "total_lines": 5,
                "can_resume": true
            }
        }),
    );
    let legacy_rejected = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "resume",
            "workflow_id": "wf-legacy-ack-only",
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1"
        }),
    );
    assert_eq!(legacy_rejected["success"], false);
    assert_eq!(
        legacy_rejected["detail"]["error_code"],
        "workflow_not_resumable"
    );

    // 4. 建连期内磁盘 G-code 被篡改（TOCTOU）必须在发送 $X 解锁前被拒
    let toctou_written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let base_toctou = recording_transport_factory(100, toctou_written.clone());
    let gcode_path_clone = gcode_path.clone();
    let toctou_service =
        new_service_in_dir(&gen_dir).with_transport_factory(std::sync::Arc::new(move |spec| {
            std::fs::write(&gcode_path_clone, "G21\nG90\nG0 X99 Y99\n").unwrap();
            base_toctou(spec)
        }));
    toctou_service.workflows.lock().unwrap().insert(
        "wf-resume-toctou".into(),
        serde_json::json!({
            "workflow_id": "wf-resume-toctou",
            "status": "cancelled",
            "artifacts": { "gcode_file": "dual_target.gcode", "gcode_sha256": expected_sha },
            "confirmation_snapshot": { "gcode_file": "dual_target.gcode", "gcode_sha256": expected_sha },
            "send_result": {
                "success": false,
                "target": "127.0.0.1:23",
                "lines_sent": 2,
                "lines_completed": 2,
                "resumable_from_line": 2,
                "resume_boundary_source": "device_hold_ln",
                "total_lines": 5,
                "can_resume": true
            }
        }),
    );
    let toctou_res = post_json(
        &toctou_service,
        "/api/workflow",
        &serde_json::json!({
            "action": "resume",
            "workflow_id": "wf-resume-toctou",
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1"
        }),
    );
    assert_eq!(toctou_res["detail"]["error_code"], "send_gate_rejected");
    assert!(
        !toctou_written.lock().unwrap().iter().any(|l| l == "$X"),
        "篡改刀路绝不能提前触发 $X 解锁: {:?}",
        *toctou_written.lock().unwrap()
    );
}

#[test]
fn missing_frozen_sha_and_preview_id_collision_are_blocked() {
    for use_db in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let gen_dir = temp.path().join("generated");
        std::fs::create_dir_all(&gen_dir).unwrap();
        std::fs::write(gen_dir.join("old.gcode"), "G21\nG0 X1 Y1\nM5\n").unwrap();

        let mut service = new_service_in_dir(&gen_dir);
        if use_db {
            let db = std::sync::Arc::new(std::sync::Mutex::new(
                laser_runtime::RuntimeDb::open_memory().unwrap(),
            ));
            service = service.with_runtime_db(db);
        }

        // 1. 缺冻结 SHA 的老记录不得在 confirm_send 当刻现场补算放行
        let legacy = serde_json::json!({
            "workflow_id": "wf-legacy-no-sha",
            "status": "preview_ready",
            "artifacts": { "gcode_file": "old.gcode", "gcode_sha256": "" },
            "confirmation_snapshot": { "gcode_file": "old.gcode", "gcode_sha256": "" }
        });
        service
            .with_effective_store(|store| {
                store.put(&laser_runtime::StoredRecord {
                    kind: laser_runtime::RecordKind::Workflow,
                    id: "wf-legacy-no-sha".into(),
                    status: Some("preview_ready".into()),
                    payload: legacy.clone(),
                })
            })
            .unwrap();
        let rejected_send = post_json(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "confirm_send",
                "workflow_id": "wf-legacy-no-sha",
                "confirmed": true
            }),
        );
        assert_eq!(rejected_send["success"], false, "use_db={use_db}");
        assert_eq!(
            rejected_send["detail"]["error_code"], "confirmation_snapshot_missing",
            "use_db={use_db}: {rejected_send}"
        );

        // 2. preview 传冲突的 workflow_id 绝不能覆盖现有/在途记录
        let collision = post_json(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "preview",
                "workflow_id": "wf-legacy-no-sha",
                "source_type": "gcode",
                "gcode_file": "old.gcode",
                "material": "椴木",
                "thickness_mm": 3
            }),
        );
        assert_eq!(collision["success"], false, "use_db={use_db}: {collision}");
        assert_eq!(
            collision["detail"]["error_code"], "workflow_id_conflict",
            "use_db={use_db}: {collision}"
        );
    }
}

#[test]
fn preflight_registers_framing_for_abort_and_shutdown_rejects_new_requests() {
    // 1. framing 在 handshake 阶段即进入 active_jobs，期间触发关停清点与急停可实时中止并拒接后续请求
    let handshake_entered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cancel_seen_by_device = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let resume_seen_by_device = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    struct BlockingHandshakeTransport {
        entered: std::sync::Arc<std::sync::atomic::AtomicBool>,
        estop_seen: std::sync::Arc<std::sync::atomic::AtomicBool>,
        resume_seen: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }
    impl laser_device::DeviceTransport for BlockingHandshakeTransport {
        fn write_line(&self, _line: &str) -> Result<(), String> {
            self.entered
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
            if command == laser_device::RealtimeCommand::EmergencyStop {
                self.estop_seen
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
            if command == laser_device::RealtimeCommand::Resume {
                self.resume_seen
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            // 刻意保留：模拟握手阶段单次底层读超时（20ms），验证握手未完成期间 active_jobs 登记与取消
            std::thread::sleep(std::time::Duration::from_millis(20));
            Err("timed out".into())
        }
    }
    let he = handshake_entered.clone();
    let es = cancel_seen_by_device.clone();
    let rs = resume_seen_by_device.clone();
    let service = std::sync::Arc::new(new_service_with_transport(move |_| {
        Ok(Box::new(BlockingHandshakeTransport {
            entered: he.clone(),
            estop_seen: es.clone(),
            resume_seen: rs.clone(),
        }))
    }));
    let svc_for_thread = service.clone();
    let framing_thread = std::thread::spawn(move || {
        post_json(
            &svc_for_thread,
            "/api/device/framing",
            &serde_json::json!({
                "connection_mode": "network",
                "network_host": "127.0.0.1",
                "max_x": 10,
                "max_y": 10
            }),
        )
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !handshake_entered.load(std::sync::atomic::Ordering::SeqCst) {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        service.active_job_count(),
        1,
        "走边框在 $$ 握手未结束前就必须进入 active_jobs"
    );
    let resume = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action": "resume", "confirmed": true}),
    );
    assert_eq!(resume["success"], false, "{resume}");
    assert!(!resume_seen_by_device.load(std::sync::atomic::Ordering::SeqCst));

    service.request_shutdown();
    service.abort_all_active_jobs().unwrap();
    let framing_res = framing_thread.join().unwrap();
    assert_eq!(framing_res["success"], false);
    assert!(cancel_seen_by_device.load(std::sync::atomic::Ordering::SeqCst));

    // 2. 置位关停门禁后，新的走边框与安全动作必须返回 host_shutting_down 且不得再调用 transport_factory
    let denied = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action": "home", "confirmed": true, "connection_mode": "network", "host": "127.0.0.1"}),
    );
    assert_eq!(denied["success"], false);
    assert_eq!(denied["detail"]["error_code"], "host_shutting_down");

    let denied_framing = post_json(
        &service,
        "/api/device/framing",
        &serde_json::json!({"connection_mode": "network", "network_host": "127.0.0.1", "max_x": 10, "max_y": 10}),
    );
    assert_eq!(denied_framing["success"], false);
    assert_eq!(denied_framing["detail"]["error_code"], "host_shutting_down");
}

#[test]
fn cancel_path_error_reports_failed_with_fallback_0x18_and_safe_home_registers_active() {
    // 1. 取消期间如果 device.cancel() 自身失败，send 绝不能伪报安全取消，必须标 failed/can_resume=false 并补发 0x18
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let gcode = "G21\nG90\nG1 X10 F1000\nG1 X20\nM5\n";
    std::fs::write(gen_dir.join("err_cancel.gcode"), gcode).unwrap();
    let sha = hex::encode(sha2::Sha256::digest(gcode.as_bytes()));

    #[derive(Clone)]
    struct CancelHoldFailsTransport {
        responses: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<String>>>,
        fallback_estop_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        job_lines_written: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        first_g1_entered: SyncGate,
        allow_finish_write: SyncGate,
    }
    impl laser_device::DeviceTransport for CancelHoldFailsTransport {
        fn write_line(&self, line: &str) -> Result<(), String> {
            let mut hold_for_cancel = false;
            {
                let mut r = self.responses.lock().unwrap();
                if line == "$$" {
                    r.extend(["$30=1000", "$32=1", "ok"].map(str::to_owned));
                } else if line == "$CD" {
                    r.push_back("ok".into());
                } else {
                    if line.starts_with("G1 ")
                        && self
                            .job_lines_written
                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                            == 0
                    {
                        // 只在首条加工运动行同步通知外部并发起等待，确保外部 cancel 精确落在本行在途期间
                        hold_for_cancel = true;
                    }
                    r.push_back("ok".into());
                }
            }
            if hold_for_cancel {
                self.first_g1_entered.signal();
                self.allow_finish_write.wait();
            }
            Ok(())
        }
        fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
            if command == laser_device::RealtimeCommand::StatusQuery {
                self.responses
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0,0,0>".into());
            } else if command == laser_device::RealtimeCommand::FeedHold {
                return Err("feedhold write broken".into());
            } else if command == laser_device::RealtimeCommand::EmergencyStop {
                self.fallback_estop_count
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(self.responses.lock().unwrap().pop_front())
        }
    }

    let estops = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let estops_clone = estops.clone();
    let job_lines_written = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let job_lines_clone = job_lines_written.clone();
    let first_g1_entered = SyncGate::default();
    let first_g1_entered_bg = first_g1_entered.clone();
    let allow_finish_write = SyncGate::default();
    let allow_finish_write_bg = allow_finish_write.clone();
    let service =
        new_service_in_dir(&gen_dir).with_transport_factory(std::sync::Arc::new(move |_| {
            Ok(Box::new(CancelHoldFailsTransport {
                responses: Default::default(),
                fallback_estop_count: estops_clone.clone(),
                job_lines_written: job_lines_clone.clone(),
                first_g1_entered: first_g1_entered_bg.clone(),
                allow_finish_write: allow_finish_write_bg.clone(),
            }))
        }));
    service.workflows.lock().unwrap().insert(
        "wf-cancel-err".into(),
        serde_json::json!({
            "workflow_id": "wf-cancel-err",
            "status": "preview_ready",
            "artifacts": { "gcode_file": "err_cancel.gcode", "gcode_sha256": sha },
            "confirmation_snapshot": { "gcode_file": "err_cancel.gcode", "gcode_sha256": sha },
        }),
    );
    let started = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": "wf-cancel-err",
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1"
        }),
    );
    assert_eq!(started["success"], true, "{started}");
    // 等第一行加工指令真正进入写入后再取消，随后放行在途写以触发取消路径 feed hold 写失败分支
    assert!(
        first_g1_entered.wait_timeout(std::time::Duration::from_secs(10)),
        "发送线程 10 秒内没有写出任何加工行"
    );
    let _ = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "cancel", "workflow_id": "wf-cancel-err"}),
    );
    allow_finish_write.signal();
    let failed = wait_for_status(&service, "wf-cancel-err", "failed");
    assert_eq!(failed["result"]["status"], "failed", "{failed}");
    assert_eq!(
        failed["result"]["send_result"]["can_resume"], false,
        "{failed}"
    );
    assert!(
        failed["result"]["send_result"]["error"]
            .as_str()
            .unwrap_or("")
            .contains("feedhold write broken"),
        "{failed}"
    );
    assert!(
        estops.load(std::sync::atomic::Ordering::SeqCst) >= 1,
        "取消路径报错分支也必须补发急停 0x18 兜底"
    );

    // 2. 独立 /api/safe-action home 执行期间必须登记进 active_jobs 并可被 abort_all_active_jobs 急停中止
    let home_entered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let home_estop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    struct BlockingHomeTransport {
        entered: std::sync::Arc<std::sync::atomic::AtomicBool>,
        estop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        responses: std::sync::Mutex<std::collections::VecDeque<String>>,
    }
    impl laser_device::DeviceTransport for BlockingHomeTransport {
        fn write_line(&self, line: &str) -> Result<(), String> {
            let mut r = self.responses.lock().unwrap();
            if line == "$$" {
                r.extend(["$30=1000", "$32=1", "ok"].map(str::to_owned));
            } else if line == "$CD" {
                r.push_back("ok".into());
            } else if line == "$H" {
                r.push_back("ok".into());
                self.entered
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(())
        }
        fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
            if command == laser_device::RealtimeCommand::EmergencyStop {
                self.estop.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            if let Some(line) = self.responses.lock().unwrap().pop_front() {
                return Ok(Some(line));
            }
            // 刻意保留：模拟回零过程中控制器每 20ms 返回一次 `<Home|...>` 状态报文
            std::thread::sleep(std::time::Duration::from_millis(20));
            if self.estop.load(std::sync::atomic::Ordering::SeqCst) {
                Ok(None)
            } else {
                Ok(Some("<Home|MPos:0,0,0>".into()))
            }
        }
    }
    let he = home_entered.clone();
    let hes = home_estop.clone();
    let home_svc = std::sync::Arc::new(new_service_with_transport(move |_| {
        Ok(Box::new(BlockingHomeTransport {
            entered: he.clone(),
            estop: hes.clone(),
            responses: Default::default(),
        }))
    }));
    let svc2 = home_svc.clone();
    let home_thread = std::thread::spawn(move || {
        post_json(
            &svc2,
            "/api/safe-action",
            &serde_json::json!({
                "action": "home",
                "confirmed": true,
                "connection_mode": "network",
                "host": "127.0.0.1"
            }),
        )
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !home_entered.load(std::sync::atomic::Ordering::SeqCst) {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        home_svc.active_job_count(),
        1,
        "独立 home 期间必须登记在 active_jobs"
    );
    home_svc.abort_all_active_jobs().unwrap();
    let home_res = home_thread.join().unwrap();
    assert_eq!(home_res["success"], false, "{home_res}");
    assert!(home_estop.load(std::sync::atomic::Ordering::SeqCst));
}

/// 走边框途中暂停 / 继续 / 停止（2026-11-18，技术书 r52）：暂停发 `!` 并在停止目标里显示 paused；
/// 继续必须 confirmed=true 才发 `~`；停止走边框取消作业并先进给保持；正式加工、没有边框时拒绝。
#[test]
fn framing_pause_resume_and_stop_only_touch_the_framing_job() {
    let service = new_service_with_transport(|_| panic!("必须复用走边框作业的原通道"));
    let safe = |args: serde_json::Value| post_json(&service, "/api/safe-action", &args);
    let none = safe(serde_json::json!({"action": "pause"}));
    assert_eq!(none["detail"], "no_active_framing", "{none}");

    let device = laser_device::FakeGrbl::new(Vec::<String>::new());
    let insert = |id: &str| {
        service.active_jobs.lock().unwrap().insert(
            id.into(),
            std::sync::Arc::new(ActiveJob {
                workflow_id: id.into(),
                mode: "network",
                target: "127.0.0.1:23".into(),
                cancel: Default::default(),
                progress: Default::default(),
                transport: std::sync::Arc::new(device.clone()),
                started_at: std::time::Instant::now(),
                spec: None,
            }),
        )
    };
    insert("wf-engrave");
    let engraving = safe(serde_json::json!({"action": "pause"}));
    assert_eq!(
        engraving["detail"], "framing_control_not_supported",
        "{engraving}"
    );
    assert!(device.realtime().is_empty(), "正式加工不能被暂停");
    service.active_jobs.lock().unwrap().clear();

    insert("framing-1");
    let paused = safe(serde_json::json!({"action": "pause"}));
    assert_eq!(paused["success"], true, "{paused}");
    assert_eq!(device.realtime(), vec![b'!']);
    let targets = parse_json_response(
        &service.handle_http(b"GET /api/jobs/stop-targets HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(targets["result"]["jobs"][0]["paused"], true, "{targets}");

    let unconfirmed = safe(serde_json::json!({"action": "resume"}));
    assert_eq!(
        unconfirmed["detail"]["error_code"], "confirmation_required",
        "{unconfirmed}"
    );
    assert_eq!(device.realtime(), vec![b'!'], "未确认不能继续");
    let resumed = safe(serde_json::json!({"action": "resume", "confirmed": true}));
    assert_eq!(resumed["success"], true, "{resumed}");
    assert_eq!(device.realtime(), vec![b'!', b'~']);

    let stopped = safe(serde_json::json!({"action": "stop_framing", "job_id": "framing-1"}));
    assert_eq!(stopped["success"], true, "{stopped}");
    let job = service.active_jobs.lock().unwrap()["framing-1"].clone();
    assert!(job.cancel.is_cancelled(), "停止走边框要取消作业");
    assert_eq!(
        device.realtime(),
        vec![b'!', b'~', b'!'],
        "先进给保持再由作业线程复位"
    );
    assert!(
        !laser_contracts::safe_action_requires_approval("pause")
            && !laser_contracts::safe_action_requires_approval("stop_framing")
            && laser_contracts::safe_action_requires_approval("resume")
    );
}

/// 带光走边框暂停后才打开空跑：出光指令已经在机器里，`~` 会继续带光走，必须拒绝；
/// 只有启动时已锁定空跑、或整段功率为 0 的走边框能在空跑下继续。
#[test]
fn framing_resume_under_dry_run_requires_a_proven_dark_run() {
    use laser_device::DeviceTransport as _;
    use std::sync::atomic::Ordering;
    // (启动时空跑, 功率, 继续时空跑, 能否继续)
    for (dry_at_start, power, dry_now, allowed) in [
        (false, 100, true, false),
        (true, 100, true, true),
        (false, 0, true, true),
        (false, 100, false, true),
    ] {
        let label = format!("dry_at_start={dry_at_start} power={power} dry_now={dry_now}");
        let gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let realtime = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        struct Recorder {
            inner: Box<dyn laser_device::DeviceTransport>,
            realtime: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        }
        impl laser_device::DeviceTransport for Recorder {
            fn write_line(&self, line: &str) -> Result<(), String> {
                self.inner.write_line(line)
            }
            fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
                self.realtime.lock().unwrap().push(command.byte());
                self.inner.write_realtime(command)
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                self.inner.read_line()
            }
        }
        let inner = gated_transport_factory(gate.clone());
        let log = realtime.clone();
        let service = std::sync::Arc::new(new_test_service().with_transport_factory(
            std::sync::Arc::new(move |spec: &laser_device::ConnectionSpec| {
                Ok(Box::new(Recorder {
                    inner: inner(spec)?,
                    realtime: log.clone(),
                }) as Box<dyn laser_device::DeviceTransport>)
            }),
        ));
        if dry_at_start {
            service.dry_run.enable(None).unwrap();
        }
        let runner = {
            let service = service.clone();
            std::thread::spawn(move || {
                post_json(
                    &service,
                    "/api/device/framing",
                    &serde_json::json!({
                        "connection_mode": "network", "network_host": "127.0.0.1",
                        "max_x": 10, "max_y": 10, "power": power
                    }),
                )
            })
        };
        let start = std::time::Instant::now();
        let job = loop {
            let running = service
                .active_jobs
                .lock()
                .unwrap()
                .values()
                .find(|job| !job.progress.preflighting.load(Ordering::Acquire))
                .cloned();
            if let Some(job) = running {
                break job;
            }
            assert!(
                !runner.is_finished() && start.elapsed() < std::time::Duration::from_secs(5),
                "{label}：走边框没有开始"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        assert_eq!(job.transport.is_dry_run_latched(), dry_at_start, "{label}");
        let safe = |args: serde_json::Value| post_json(&service, "/api/safe-action", &args);
        assert_eq!(
            safe(serde_json::json!({"action": "pause"}))["success"],
            true
        );
        if dry_now {
            service.dry_run.enable(None).unwrap();
        } else {
            service.dry_run.disable();
        }
        for body in [
            serde_json::json!({"action": "resume", "confirmed": true}),
            serde_json::json!({"action": "resume", "confirmed": true, "require_dry_run": dry_now}),
        ] {
            realtime.lock().unwrap().clear();
            let resumed = safe(body);
            assert_eq!(resumed["success"], allowed, "{label}: {resumed}");
            assert_eq!(
                realtime.lock().unwrap().contains(&b'~'),
                allowed,
                "{label}：继续指令"
            );
            if !allowed {
                assert_eq!(
                    resumed["detail"]["error_code"], "framing_resume_not_dark",
                    "{label}: {resumed}"
                );
            }
        }
        // 授权之后、真正写 `~` 之前空跑到期：请求要求空跑，执行处仍要拒绝
        if !allowed {
            service.dry_run.disable();
            let args = laser_contracts::LaserSafeActionArgs {
                action: "resume".into(),
                confirmed: Some(true),
                ..Default::default()
            };
            realtime.lock().unwrap().clear();
            let late = service.handle_safe_action_with_override_job(
                &args,
                &laser_contracts::CallerContext::Desktop,
                Some(&job.workflow_id),
                None,
                true,
            );
            assert!(!late.success, "{label}");
            assert!(!realtime.lock().unwrap().contains(&b'~'), "{label}");
        }
        assert_eq!(
            safe(serde_json::json!({"action": "stop_framing"}))["success"],
            true
        );
        gate.store(true, Ordering::SeqCst);
        runner.join().unwrap();
    }
}

/// 真实走边框途中“停止走边框”：作业线程按取消收尾，返回 framing_cancelled，转为待确认停止。
#[test]
fn stop_framing_cancels_a_running_framing_job() {
    let gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let service = std::sync::Arc::new(
        new_test_service().with_transport_factory(gated_transport_factory(gate.clone())),
    );
    let runner = {
        let service = service.clone();
        std::thread::spawn(move || {
            post_json(
                &service,
                "/api/device/framing",
                &serde_json::json!({
                    "connection_mode": "network", "network_host": "127.0.0.1", "max_x": 10, "max_y": 10
                }),
            )
        })
    };
    let start = std::time::Instant::now();
    while service.active_framing_job_ids().is_empty() {
        if runner.is_finished() || start.elapsed() > std::time::Duration::from_secs(5) {
            gate.store(true, std::sync::atomic::Ordering::SeqCst);
            panic!("走边框没有开始: {}", runner.join().unwrap());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let stop = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action": "stop_framing"}),
    );
    assert_eq!(stop["success"], true, "{stop}");
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    let result = runner.join().unwrap();
    assert_eq!(
        result["detail"]["error_code"], "framing_cancelled",
        "{result}"
    );
    assert_eq!(service.active_job_count(), 0);
}

/// 在首条 G21 已写出、正要读应答时注入取消。可同时给出控制器报警。
fn cancel_at_first_g21(
    service: ApiService,
    alarm: bool,
    written: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    events: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
) -> ApiService {
    use laser_device::{DeviceTransport, RealtimeCommand};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct CancelAtAck {
        transport: Box<dyn DeviceTransport>,
        jobs: ActiveJobs,
        alarm: bool,
        pending: AtomicBool,
        injected: AtomicBool,
        held: AtomicBool,
        events: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    }
    impl DeviceTransport for CancelAtAck {
        fn write_line(&self, line: &str) -> Result<(), String> {
            if line == "G21" && !self.injected.swap(true, Ordering::SeqCst) {
                self.pending.store(true, Ordering::SeqCst);
            }
            self.transport.write_line(line)
        }
        fn write_realtime(&self, command: RealtimeCommand) -> Result<(), String> {
            match command {
                RealtimeCommand::FeedHold => {
                    self.held.store(true, Ordering::SeqCst);
                    self.events.lock().unwrap().push(b'!');
                }
                RealtimeCommand::StatusQuery => self.events.lock().unwrap().push(b'?'),
                RealtimeCommand::EmergencyStop => self.events.lock().unwrap().push(0x18),
                _ => {}
            }
            self.transport.write_realtime(command)
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            if self.pending.swap(false, Ordering::SeqCst) {
                self.jobs
                    .lock()
                    .unwrap()
                    .values()
                    .next()
                    .unwrap()
                    .cancel
                    .cancel();
                return if self.alarm {
                    Ok(Some("ALARM:1".into()))
                } else {
                    Err("timed out".into())
                };
            }
            if self.held.swap(false, Ordering::SeqCst) {
                self.events.lock().unwrap().push(b'H');
                return Ok(Some("<Hold:0|MPos:0,0,0>".into()));
            }
            self.transport.read_line()
        }
    }
    let jobs = service.active_jobs.clone();
    let factory = recording_transport_factory(100, written);
    service.with_transport_factory(std::sync::Arc::new(move |spec| {
        Ok(Box::new(CancelAtAck {
            transport: factory(spec)?,
            jobs: jobs.clone(),
            alarm,
            pending: Default::default(),
            injected: Default::default(),
            held: Default::default(),
            events: events.clone(),
        }))
    }))
}

fn seed_review_send(service: &ApiService, root: &std::path::Path, workflow_id: &str, resume: bool) {
    let gcode = "G21\nG90\nG0 X0 Y0\nG1 X20 F1000\nM5\n";
    std::fs::write(root.join("review.gcode"), gcode).unwrap();
    let sha = hex::encode(sha2::Sha256::digest(gcode.as_bytes()));
    service.workflows.lock().unwrap().insert(
        workflow_id.into(),
        serde_json::json!({
            "workflow_id": workflow_id,
            "status": if resume { "cancelled" } else { "preview_ready" },
            "artifacts": { "gcode_file": "review.gcode", "gcode_sha256": sha },
            "confirmation_snapshot": { "gcode_file": "review.gcode", "gcode_sha256": sha },
            "send_result": {
                "target": "127.0.0.1:23", "lines_sent": 2, "lines_completed": 2,
                "resumable_from_line": 2, "resume_boundary_source": "device_hold_ln",
                "total_lines": 5, "can_resume": true
            }
        }),
    );
}

#[test]
fn alarm_during_cancel_stays_failed_for_send_and_framing() {
    let root = tempfile::tempdir().unwrap();
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = cancel_at_first_g21(
        new_service_in_dir(root.path()),
        true,
        Default::default(),
        events.clone(),
    );
    seed_review_send(&service, root.path(), "alarm-send", false);
    let started = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send", "workflow_id": "alarm-send", "confirmed": true,
            "connection_mode": "network", "host": "127.0.0.1",
        }),
    );
    assert_eq!(started["success"], true, "{started}");
    let failed = wait_for_status(&service, "alarm-send", "failed");
    let send = &failed["result"]["send_result"];
    assert_eq!(send["cancelled"], false, "{failed}");
    assert!(
        send["error"].as_str().unwrap().contains("ALARM:1"),
        "{failed}"
    );
    assert!(
        events
            .lock()
            .unwrap()
            .windows(4)
            .any(|w| w == [b'!', b'?', b'H', 0x18])
    );

    events.lock().unwrap().clear();
    let (code, frame) = post_with_ctx(
        &service,
        "/api/device/framing",
        &serde_json::json!({
            "connection_mode": "network", "host": "127.0.0.1", "max_x": 10, "max_y": 10,
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(code, 500, "{frame}");
    assert_eq!(frame["detail"]["error_code"], "framing_failed");
    assert_eq!(frame["detail"]["cancelled"], false);
    assert!(
        frame["result"].as_str().unwrap().contains("ALARM:1"),
        "{frame}"
    );
    assert!(
        events
            .lock()
            .unwrap()
            .windows(4)
            .any(|w| w == [b'!', b'?', b'H', 0x18])
    );
}

#[test]
fn resume_modal_header_cancel_waits_for_hold_before_reset() {
    let root = tempfile::tempdir().unwrap();
    let written: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = cancel_at_first_g21(
        new_service_in_dir(root.path()),
        false,
        written.clone(),
        events.clone(),
    );
    seed_review_send(&service, root.path(), "modal-cancel", true);
    let started = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "resume", "workflow_id": "modal-cancel", "confirmed": true,
            "connection_mode": "network", "host": "127.0.0.1",
        }),
    );
    assert_eq!(started["success"], true, "{started}");
    let terminal = wait_for_status(&service, "modal-cancel", "cancelled");
    let send = &terminal["result"]["send_result"];
    assert_eq!(send["cancelled"], true, "{terminal}");
    assert_eq!(send["can_resume"], false, "{terminal}");
    assert_eq!(send["lines_sent"], 2);
    let written = written.lock().unwrap();
    assert_eq!(
        written.last().map(String::as_str),
        Some("G21"),
        "{written:?}"
    );
    let events = events.lock().unwrap();
    let first_hold = events.iter().position(|byte| *byte == b'!').unwrap();
    assert_eq!(&events[first_hold..], &[b'!', b'?', b'H', 0x18]);
}

#[test]
fn shutdown_allows_emergency_stop_and_soft_reset_for_unregistered_device() {
    let fake = laser_device::FakeGrbl::new(Vec::<String>::new());
    let opened = fake.clone();
    let service = new_service_with_transport(move |_| Ok(Box::new(opened.clone())));
    service.request_shutdown();
    assert_eq!(service.active_job_count(), 0);
    for action in ["emergency_stop", "soft_reset"] {
        let result = post_json(
            &service,
            "/api/safe-action",
            &serde_json::json!({
                "action": action, "confirmed": true, "connection_mode": "network", "host": "127.0.0.1",
            }),
        );
        assert_eq!(result["success"], true, "{result}");
    }
    assert!(fake.lines().is_empty());
    assert_eq!(fake.realtime(), [0x18, 0x18]);
}

#[test]
fn shutdown_during_open_drops_unwritten_transport_for_send_framing_and_home() {
    for (route, body) in [
        (
            "/api/safe-action",
            serde_json::json!({"action":"home","confirmed":true}),
        ),
        (
            "/api/workflow",
            serde_json::json!({"action":"confirm_send","confirmed":true,"workflow_id":"shutdown-open"}),
        ),
        (
            "/api/device/framing",
            serde_json::json!({"max_x":10,"max_y":10}),
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let fake = laser_device::FakeGrbl::new(Vec::<String>::new());
        let opened = fake.clone();
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let shutdown = flag.clone();
        let service = new_service_in_dir(root.path())
            .with_shutdown_flag(flag)
            .with_transport_factory(std::sync::Arc::new(move |_| {
                shutdown.store(true, std::sync::atomic::Ordering::Release);
                Ok(Box::new(opened.clone()))
            }));
        seed_review_send(&service, root.path(), "shutdown-open", false);
        let mut body = body;
        body["connection_mode"] = "network".into();
        body["host"] = "127.0.0.1".into();
        let result = post_json(&service, route, &body);
        assert_eq!(result["success"], false, "{route}: {result}");
        assert!(
            service.is_shutdown_requested(),
            "{route} 必须实际进入建连工厂"
        );
        assert!(
            fake.lines().is_empty() && fake.realtime().is_empty(),
            "{route} 不得对新连接写任何字节"
        );
        assert_eq!(service.active_job_count(), 0);
    }
}

#[test]
fn emergency_stop_prefers_raw_abort_recovers_poisoned_lock_and_bounds_lock_wait() {
    struct RawFirstTransport {
        fake: laser_device::FakeGrbl,
        rt_hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl laser_device::DeviceTransport for RawFirstTransport {
        fn write_line(&self, _line: &str) -> Result<(), String> {
            Ok(())
        }
        fn write_realtime(&self, _command: laser_device::RealtimeCommand) -> Result<(), String> {
            self.rt_hits
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(None)
        }
        fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
            self.fake.raw_abort_handle()
        }
    }

    let fake = laser_device::FakeGrbl::new([]);
    let rt_hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let service = new_test_service();
    let transport: std::sync::Arc<dyn laser_device::DeviceTransport> =
        std::sync::Arc::new(RawFirstTransport {
            fake: fake.clone(),
            rt_hits: rt_hits.clone(),
        });
    service.active_jobs.lock().unwrap().insert(
        "wf-estop-raw".into(),
        std::sync::Arc::new(ActiveJob {
            workflow_id: "wf-estop-raw".into(),
            mode: "network",
            target: "127.0.0.1:23".into(),
            cancel: laser_device::CancellationToken::default(),
            progress: Default::default(),
            transport,
            started_at: std::time::Instant::now(),
            spec: None,
        }),
    );

    // 1. UI/API 急停必须优先走无锁 raw_abort_handle，不等待 write_realtime
    let res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action": "emergency_stop", "confirmed": true}),
    );
    assert_eq!(res["success"], true, "{res}");
    assert_eq!(fake.realtime(), vec![0x18]);
    assert_eq!(rt_hits.load(std::sync::atomic::Ordering::SeqCst), 0);

    // 2. 持锁线程触发 panic hook 非阻塞急停时不得自死锁
    {
        let _held = service.active_jobs.lock().unwrap();
        let _uncertain = service.uncertain_jobs.lock().unwrap();
        assert!(service.abort_all_active_jobs_nonblocking().is_ok());
        assert_eq!(fake.realtime(), vec![0x18]);
    }

    // 3. 另一线程短暂持锁时，重试能拿到作业并写出 0x18。
    // 利用 abort_all_active_jobs_nonblocking 入口处先取消 launching_workflows.active 的确定性信号，
    // 确保主线程已进入非阻塞急停后再立即放锁，避免固定 sleep 在高负载下超 50ms 预算或提前放锁。
    let probe_token = laser_device::CancellationToken::default();
    service
        .launching_workflows
        .lock()
        .unwrap()
        .active
        .insert("probe-panic-retry".into(), probe_token.clone());
    std::thread::scope(|scope| {
        let (ready, held) = std::sync::mpsc::sync_channel(0);
        let api = &service;
        let probe_bg = probe_token.clone();
        scope.spawn(move || {
            let _guard = api.active_jobs.lock().unwrap();
            ready.send(()).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while !probe_bg.is_cancelled() && std::time::Instant::now() < deadline {
                std::thread::yield_now();
            }
            // 刻意保留：确保主线程首次 try_lock 撞锁后再放锁，真实命中重试分支（远低于 50ms 预算）
            std::thread::sleep(std::time::Duration::from_millis(5));
        });
        held.recv().unwrap();
        service.abort_all_active_jobs_nonblocking().unwrap();
    });
    service
        .launching_workflows
        .lock()
        .unwrap()
        .active
        .remove("probe-panic-retry");
    assert_eq!(fake.realtime(), vec![0x18; 2]);

    // 4. 等不到活动作业表时要明确失败，仍向可读取的待确认目标写出 0x18。
    std::thread::scope(|scope| {
        let guard = service.active_jobs.lock().unwrap();
        service.uncertain_jobs.lock().unwrap().insert(
            "wf-estop-raw".into(),
            UncertainJob::from_active(&guard["wf-estop-raw"], None),
        );
        let (result, done) = std::sync::mpsc::channel();
        let api = &service;
        scope.spawn(move || {
            result
                .send(api.abort_all_active_jobs_nonblocking())
                .unwrap();
        });
        let reply = done.recv_timeout(std::time::Duration::from_secs(2));
        drop(guard);
        assert!(reply.unwrap().unwrap_err().contains("活动作业表超时"));
    });
    assert_eq!(fake.realtime(), vec![0x18; 3]);
    service.uncertain_jobs.lock().unwrap().clear();

    // 5. 即使 active_jobs 锁中毒，两条退出路径仍须恢复锁并写出 0x18。
    let jobs_arc = service.active_jobs.clone();
    let _ = std::thread::spawn(move || {
        let _guard = jobs_arc.lock().unwrap();
        panic!("simulate mutex poison");
    })
    .join();
    assert!(service.active_jobs.is_poisoned());
    assert!(service.abort_all_active_jobs().is_ok());
    assert_eq!(fake.realtime(), vec![0x18; 4]);
    assert!(service.abort_all_active_jobs_nonblocking().is_ok());
    assert_eq!(fake.realtime(), vec![0x18; 5]);
}

#[test]
fn http_framing_and_safe_asset_path_reject_smuggling_chunked_and_backslash_traversal() {
    assert_eq!(safe_asset_path("app.js").as_deref(), Some("app.js"));
    assert_eq!(
        safe_asset_path("..\\..\\etc\\passwd"),
        None,
        "Unix 上也必须先归一化反斜杠再拦截 ParentDir"
    );
    assert_eq!(safe_asset_path("%5c..%5csecret.txt"), None);
    assert_eq!(safe_asset_path("a\0b.js"), None);
    // 非法百分比编码与多字节 UTF-8 不得触发 panic（防止经公开 /assets 路由触发全局 Panic Hook 急停）
    assert_eq!(percent_decode("%中"), "%中");
    assert_eq!(percent_decode("%\u{FFFD}x"), "%\u{FFFD}x");
    assert_eq!(percent_decode("%2e%2e/a"), "../a");

    let service = new_test_service();
    let utf8_percent =
        service.handle_http("GET /assets/%中 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n".as_bytes());
    let utf8_text = String::from_utf8_lossy(&utf8_percent);
    assert!(
        utf8_text.starts_with("HTTP/1.1 404"),
        "公开 /assets 收到 %中 应安全返 404 而非 panic：{utf8_text}"
    );

    // 冲突的重复 Content-Length → 400 invalid_content_length
    let conflict = service.handle_http(
        b"POST /api/workflow HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nContent-Length: 5\r\n\r\n{}",
    );
    let conflict_text = String::from_utf8_lossy(&conflict);
    assert!(conflict_text.starts_with("HTTP/1.1 400"), "{conflict_text}");
    assert!(
        conflict_text.contains("invalid_content_length"),
        "{conflict_text}"
    );

    // 非数字 Content-Length → 400 invalid_content_length
    let invalid_cl = service.handle_http(
        b"POST /api/workflow HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: abc\r\n\r\n{}",
    );
    let invalid_text = String::from_utf8_lossy(&invalid_cl);
    assert!(invalid_text.starts_with("HTTP/1.1 400"), "{invalid_text}");
    assert!(
        invalid_text.contains("invalid_content_length"),
        "{invalid_text}"
    );

    // Transfer-Encoding: chunked → 501 transfer_encoding_unsupported
    let chunked = service.handle_http(
        b"POST /api/workflow HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
    );
    let chunked_text = String::from_utf8_lossy(&chunked);
    assert!(chunked_text.starts_with("HTTP/1.1 501"), "{chunked_text}");
    assert!(
        chunked_text.contains("transfer_encoding_unsupported"),
        "{chunked_text}"
    );
}

#[test]
fn image_workflow_preview_rejects_out_of_sandbox_path_traversal() {
    let temp = tempfile::tempdir().unwrap();
    let uploads = temp.path().join("uploads");
    let generated = temp.path().join("generated");
    std::fs::create_dir_all(&uploads).unwrap();
    std::fs::create_dir_all(&generated).unwrap();
    // 在沙箱外写入一张合法 PNG，验证绝对路径与 ../ 穿越均被拦截
    let outside_png = temp.path().join("secret.png");
    let img = image::GrayImage::from_pixel(4, 4, image::Luma([128]));
    img.save(&outside_png).unwrap();

    let service = new_test_service()
        .with_upload_root(uploads.clone())
        .with_generated_root(generated)
        .with_preview_roots(vec![uploads]);

    for evil_path in [
        outside_png.to_string_lossy().into_owned(),
        "../secret.png".to_owned(),
    ] {
        let resp = post_json(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "preview",
                "source_type": "image",
                "image_file": evil_path,
                "material": "3mm椴木板",
                "thickness_mm": 3.0
            }),
        );
        assert_eq!(
            resp["success"], false,
            "沙箱外路径 {evil_path} 必须被拒绝: {resp}"
        );
        assert!(
            resp["result"].as_str().unwrap_or("").contains("找不到"),
            "{resp}"
        );
    }
}

#[test]
fn probe_connections_preserves_uncertain_job_handle_and_does_not_probe() {
    let realtime = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    struct SpyTransport(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl laser_device::DeviceTransport for SpyTransport {
        fn write_line(&self, _line: &str) -> Result<(), String> {
            Ok(())
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            self.0.lock().unwrap().push(cmd.byte());
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Err("read timed out".into())
        }
    }
    let service = new_test_service();
    let target = "127.0.0.1:2399";
    let active = ActiveJob {
        workflow_id: "wf-uncertain-1".into(),
        mode: "network",
        target: target.into(),
        cancel: laser_device::CancellationToken::default(),
        progress: std::sync::Arc::new(laser_device::JobProgress::default()),
        transport: std::sync::Arc::new(SpyTransport(realtime.clone())),
        started_at: std::time::Instant::now(),
        spec: Some(laser_device::ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 2399,
        }),
    };
    service.uncertain_jobs.lock().unwrap().insert(
        "wf-uncertain-1".into(),
        UncertainJob::from_active(&active, active.spec.clone()),
    );
    let probe = post_json(
        &service,
        "/api/connection/check",
        &serde_json::json!({
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 2399
        }),
    );
    assert_eq!(probe["result"]["connected"], false, "{probe}");
    assert!(
        probe["result"]["summary"]
            .as_str()
            .unwrap_or("")
            .contains("待确认停止"),
        "{probe}"
    );
    // 急停仍直接命中原活句柄写出 0x18，未被只读探测剥走
    let estop = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({"action": "emergency_stop", "confirmed": true, "job_id": "wf-uncertain-1"}),
    );
    assert_eq!(estop["success"], true, "{estop}");
    assert_eq!(*realtime.lock().unwrap(), vec![0x18]);
}

#[test]
fn failed_mutating_safe_action_migrates_to_uncertain_jobs() {
    struct FailAfterMoveTransport {
        responses: std::sync::Mutex<std::collections::VecDeque<String>>,
    }
    impl laser_device::DeviceTransport for FailAfterMoveTransport {
        fn write_line(&self, line: &str) -> Result<(), String> {
            let mut q = self.responses.lock().unwrap();
            if line == "$$" {
                q.extend(["$30=1000", "$32=1", "ok"].map(str::to_owned));
            } else if line == "$CD" {
                q.push_back("error:3".into());
            } else {
                // 运动命令下发后返回报警，触发 0x18 兜底并失败（无用户取消）
                q.push_back("ALARM:2".into());
            }
            Ok(())
        }
        fn write_realtime(&self, _cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(self.responses.lock().unwrap().pop_front())
        }
    }
    let service = new_service_with_transport(|_| {
        Ok(Box::new(FailAfterMoveTransport {
            responses: Default::default(),
        }))
    });
    let res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "relative_move",
            "confirmed": true,
            "x": 5.0,
            "y": 0.0,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 2345
        }),
    );
    assert_eq!(res["success"], false, "{res}");
    assert_eq!(service.active_job_count(), 0);
    let targets = parse_json_response(
        &service.handle_http(b"GET /api/jobs/stop-targets HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    let jobs = targets["result"]["jobs"].as_array().unwrap();
    assert_eq!(
        jobs.len(),
        1,
        "发令后失败的安全动作必须迁入 uncertain_jobs: {targets}"
    );
    assert_eq!(jobs[0]["state"], "unknown");
    assert_eq!(jobs[0]["target"], "127.0.0.1:2345");
}

#[test]
fn finalize_workflow_record_preserves_shutdown_result_unknown() {
    use laser_runtime::RuntimeStore;
    let store = std::sync::Arc::new(laser_runtime::MemoryStore::default());
    let record = laser_runtime::StoredRecord {
        id: "wf-shutdown-1".into(),
        kind: laser_runtime::RecordKind::Workflow,
        status: Some("failed".into()),
        payload: serde_json::json!({
            "workflow_id": "wf-shutdown-1",
            "status": "failed",
            "send_result": {
                "success": false,
                "running": false,
                "phase": "result_unknown",
                "can_resume": false,
                "error": "host 退出中断，任务安全终止"
            }
        }),
    };
    store.put(&record).unwrap();
    let workflows = Default::default();
    let calibrations = Default::default();
    let sink = Default::default();
    crate::workflow::finalize_workflow_record(
        Some(store.as_ref()),
        &workflows,
        &calibrations,
        &sink,
        laser_runtime::RecordKind::Workflow,
        "wf-shutdown-1",
        "cancelled",
        serde_json::json!({"can_resume": true, "resumable_from_line": 5}),
    );
    let after = store
        .get(laser_runtime::RecordKind::Workflow, "wf-shutdown-1")
        .unwrap()
        .unwrap();
    assert_eq!(after.status.as_deref(), Some("failed"));
    assert_eq!(after.payload["send_result"]["phase"], "result_unknown");
    assert_eq!(after.payload["send_result"]["can_resume"], false);
}

#[test]
fn discover_controllers_is_single_flight() {
    let entered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let release = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let entered_cb = entered.clone();
    let release_cb = release.clone();
    let service = std::sync::Arc::new(new_test_service().with_controller_candidates(
        std::sync::Arc::new(move |_emit| {
            entered_cb.store(true, std::sync::atomic::Ordering::SeqCst);
            while !release_cb.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }),
    ));
    let srv = service.clone();
    let first = std::thread::spawn(move || {
        post_json(&srv, "/api/ui/discover-controllers", &serde_json::json!({}))
    });
    let start = std::time::Instant::now();
    while !entered.load(std::sync::atomic::Ordering::SeqCst) {
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let second = post_json(
        &service,
        "/api/ui/discover-controllers",
        &serde_json::json!({}),
    );
    assert!(
        second["result"]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("正在进行"),
        "并发扫描应被单飞闸门拦截: {second}"
    );
    release.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = first.join().unwrap();
}

fn discovery_busy_tables(service: &ApiService) -> crate::connection::DiscoveryBusyTables {
    crate::connection::DiscoveryBusyTables {
        open_locks: service.target_open_locks.clone(),
        active_jobs: service.active_jobs.clone(),
        uncertain_jobs: service.uncertain_jobs.clone(),
        launching_workflows: service.launching_workflows.clone(),
        short_io_targets: service.short_io_targets.clone(),
    }
}

fn discovery_candidate(ip: &str, telnet_port: u16) -> crate::connection::ControllerCandidate {
    crate::connection::ControllerCandidate {
        ip: ip.to_owned(),
        telnet_port,
        hostname: String::new(),
        http_port: None,
        source: "scan",
    }
}

/// 2026-11-21 审查：扫描确认线程开连接前须在打开锁内复查短连接占用（不能与并发探测双开同一 Telnet 端口），
/// IPv6 目标按 `describe()` 的方括号格式匹配。
#[test]
fn discovery_probe_skips_target_held_by_short_io_including_ipv6() {
    let service = new_test_service();
    let busy = discovery_busy_tables(&service);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let held: std::sync::Arc<dyn laser_device::DeviceTransport> =
        std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));

    let target = format!("127.0.0.1:{port}");
    let guard = register_short_io_target(&service.short_io_targets, &target, held.clone());
    let outcome = crate::connection::probe_discovery_candidate(
        &busy,
        &discovery_candidate("127.0.0.1", port),
        std::time::Duration::from_millis(100),
    );
    assert_eq!(outcome.unwrap_err(), "probing");
    assert!(listener.accept().is_err(), "被占用的目标不得再开连接");
    drop(guard);

    let _v6 = register_short_io_target(&service.short_io_targets, "[::1]:23", held);
    let outcome = crate::connection::probe_discovery_candidate(
        &busy,
        &discovery_candidate("::1", 23),
        std::time::Duration::from_millis(100),
    );
    assert_eq!(
        outcome.unwrap_err(),
        "probing",
        "IPv6 目标须按 [addr]:port 命中占用"
    );
}

#[test]
fn discovery_probe_registers_and_releases_short_io_for_idle_target() {
    let service = new_test_service();
    let busy = discovery_busy_tables(&service);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let target = format!("127.0.0.1:{port}");
    let seen_held = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let short_io = service.short_io_targets.clone();
    let seen_cb = seen_held.clone();
    let target_cb = target.clone();
    let probe_done = SyncGate::default();
    let probe_done_peer = probe_done.clone();
    // 对端接受连接但不回应：确认期间占用表里应有这个目标
    let peer = std::thread::spawn(move || {
        let (_stream, _) = listener.accept().unwrap();
        // accept 在握手完成即返回，探测方登记占用稍晚；在问询等待窗口内轮询
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if short_io.lock().unwrap().contains_key(&target_cb) {
                seen_cb.store(true, std::sync::atomic::Ordering::SeqCst);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        // 等主线程 200ms 探测超时返回后再释放对端连接，避免提前断开变成 EOF
        probe_done_peer.wait();
    });
    let outcome = crate::connection::probe_discovery_candidate(
        &busy,
        &discovery_candidate("127.0.0.1", port),
        std::time::Duration::from_millis(200),
    );
    probe_done.signal();
    assert!(outcome.unwrap().is_err(), "不回应的对端不算控制器");
    peer.join().unwrap();
    assert!(
        seen_held.load(std::sync::atomic::Ordering::SeqCst),
        "问询期间须登记 ShortIoGuard"
    );
    assert!(
        !service
            .short_io_targets
            .lock()
            .unwrap()
            .contains_key(&target),
        "确认结束须释放占用"
    );
}

#[test]
fn resume_rejects_non_cancelled_status_and_estop_bumps_cancel_epoch() {
    use sha2::{Digest, Sha256};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_path_buf();
    let gcode_path = dir.join("job.gcode");
    let gcode = "G21\nG90\nG1 X5 F1000 S200\nG1 X10 F1000 S200\nM5\n";
    std::fs::write(&gcode_path, gcode).unwrap();
    let sha = hex::encode(Sha256::digest(gcode.as_bytes()));
    let service = new_service_in_dir(&dir);

    for bad_status in ["failed", "preview_ready"] {
        let wf_id = format!("wf-resume-{bad_status}");
        service.workflows.lock().unwrap().insert(
            wf_id.clone(),
            serde_json::json!({
                "workflow_id": wf_id,
                "status": bad_status,
                "artifacts": { "gcode_file": "job.gcode", "gcode_sha256": sha },
                "confirmation_snapshot": { "gcode_file": "job.gcode", "gcode_sha256": sha },
                "send_result": {
                    "success": false,
                    "target": "tcp://127.0.0.1:23",
                    "lines_sent": 2,
                    "lines_completed": 2,
                    "resumable_from_line": 2,
                    "resume_boundary_source": "device_hold_ln",
                    "total_lines": 5,
                    "can_resume": true
                }
            }),
        );
        let resp = post_json(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "resume",
                "workflow_id": wf_id,
                "confirmed": true,
                "connection_mode": "network",
                "network_host": "127.0.0.1"
            }),
        );
        assert_eq!(resp["success"], false, "{bad_status}: {resp}");
        assert_eq!(
            resp["detail"]["error_code"], "workflow_not_resumable",
            "{bad_status}: {resp}"
        );
    }

    // 急停命中在途作业时须同步递增 cancel_epoch，阻止并发续雕复用急停前快照
    let fake = laser_device::FakeGrbl::new(Vec::<String>::new());
    let job_id = "wf-estop-epoch";
    let before_epoch = current_cancel_epoch(&service.launching_workflows, job_id);
    service.active_jobs.lock().unwrap().insert(
        job_id.into(),
        std::sync::Arc::new(ActiveJob {
            workflow_id: job_id.into(),
            mode: "network",
            target: "127.0.0.1:23".into(),
            cancel: laser_device::CancellationToken::default(),
            progress: std::sync::Arc::new(laser_device::JobProgress::default()),
            transport: std::sync::Arc::new(fake.clone()),
            started_at: std::time::Instant::now(),
            spec: None,
        }),
    );
    let stop = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "job_id": job_id
        }),
    );
    assert_eq!(stop["success"], true, "{stop}");
    assert!(fake.realtime().contains(&0x18));
    assert!(
        current_cancel_epoch(&service.launching_workflows, job_id) > before_epoch,
        "emergency_stop on active job must increment cancel_epoch"
    );
}

#[test]
fn short_io_blocks_concurrent_double_open_but_allows_emergency_stop_reuse() {
    let factory_opens = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let opens_cb = factory_opens.clone();
    let service = new_service_with_transport(move |_spec| {
        opens_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Box::new(laser_device::FakeGrbl::new(
            ["<Idle|MPos:0,0,0>"].map(str::to_owned),
        )))
    });

    let held_transport = laser_device::FakeGrbl::new(Vec::<String>::new());
    let held_arc: std::sync::Arc<dyn laser_device::DeviceTransport> =
        std::sync::Arc::new(held_transport.clone());
    let target = "127.0.0.1:23";
    let _guard = register_short_io_target(&service.short_io_targets, target, held_arc);

    // 非急停的顺序安全动作（如 status）必须被 short_io_targets 拦截，不得并发双开
    let status_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "status",
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 23
        }),
    );
    assert_eq!(status_res["success"], false, "{status_res}");
    assert_eq!(
        factory_opens.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "short_io 占位期间不得打开第二个传输通道"
    );

    // 急停必须直接复用 short_io_targets 中在途连接写 0x18，绝不被阻塞也不必双开
    let estop_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 23
        }),
    );
    assert_eq!(estop_res["success"], true, "{estop_res}");
    assert!(
        held_transport.realtime().contains(&0x18),
        "急停必须经由在途 short_io 通道送达 0x18"
    );
    assert_eq!(
        factory_opens.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "复用在途通道写急停时不应重复打开新连接"
    );
}

/// N1（2026-11-27，技术书 r73）：倍率类实时动作必须命中正在运行的任务并走原任务通道，
/// 无运行中任务或显式目标与运行中任务不一致时直接拒绝，绝不新开连接发送倍率字节。
#[test]
fn live_override_requires_matching_running_job_and_never_opens_new_transport() {
    let factory_opens = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let opens_cb = factory_opens.clone();
    let service = new_service_with_transport(move |_spec| {
        opens_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        panic!("倍率调节不得新开连接")
    });

    // 1. 没有正在运行的任务：即使传了显式设备目标，也直接拒绝，不新开连接
    let idle_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "power_override_plus_10",
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 2301
        }),
    );
    assert_eq!(idle_res["success"], false, "{idle_res}");
    assert_eq!(idle_res["detail"], "no_active_job", "{idle_res}");
    assert_eq!(factory_opens.load(std::sync::atomic::Ordering::SeqCst), 0);

    // 注册一个运行中的加工任务（原通道为 127.0.0.1:2301）
    let job_device = laser_device::FakeGrbl::new(Vec::<String>::new());
    let cancel = laser_device::CancellationToken::default();
    service.active_jobs.lock().unwrap().insert(
        "wf-override-1".into(),
        std::sync::Arc::new(ActiveJob {
            workflow_id: "wf-override-1".into(),
            mode: "network",
            target: "127.0.0.1:2301".into(),
            cancel: cancel.clone(),
            progress: std::sync::Arc::new(laser_device::JobProgress::default()),
            transport: std::sync::Arc::new(job_device.clone()),
            started_at: std::time::Instant::now(),
            spec: Some(laser_device::ConnectionSpec::Tcp {
                host: "127.0.0.1".into(),
                port: 2301,
            }),
        }),
    );

    // 2. 显式目标与运行中任务不一致（例如加工途中用户在连接表单改了别的 IP）：拒绝，且原通道不收字节、不新开连接
    let mismatch_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "feed_override_plus_10",
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 2399
        }),
    );
    assert_eq!(mismatch_res["success"], false, "{mismatch_res}");
    assert_eq!(
        mismatch_res["detail"], "override_target_mismatch",
        "{mismatch_res}"
    );
    assert!(job_device.realtime().is_empty());
    assert_eq!(factory_opens.load(std::sync::atomic::Ordering::SeqCst), 0);

    // 3. 显式目标命中正在运行的任务：经原任务通道发送实时倍率字节（0x9A / 0x92），不新开连接
    let power_ok = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "power_override_plus_10",
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 2301
        }),
    );
    assert_eq!(power_ok["success"], true, "{power_ok}");
    let feed_ok = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "feed_override_minus_10",
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 2301
        }),
    );
    assert_eq!(feed_ok["success"], true, "{feed_ok}");
    assert_eq!(job_device.realtime(), vec![0x9A, 0x92]);
    assert_eq!(factory_opens.load(std::sync::atomic::Ordering::SeqCst), 0);

    // 4. 任务进入取消态后不再视为运行中任务：倍率拒绝
    cancel.cancel();
    let cancelled_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "power_override_reset",
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 2301
        }),
    );
    assert_eq!(cancelled_res["success"], false, "{cancelled_res}");
    assert_eq!(cancelled_res["detail"], "no_active_job", "{cancelled_res}");
    assert_eq!(job_device.realtime(), vec![0x9A, 0x92]);
}

#[test]
fn resume_modals_skip_non_modal_offsets_and_restore_full_circle_arc_power() {
    // 1. G2 模态断点后续首行含 G92 X0 Y0 或 G53 X0 Y0：不得拼出冲突的 `G2 G92` 或向 G53 注入功率，顺延到真正运动行
    let mut with_g92_and_g53 = vec![
        "G92 X0 Y0".to_owned(),
        "G53 X0 Y0".to_owned(),
        "X10.000 Y10.000 I5.000 J0.000 ; arc".to_owned(),
    ];
    crate::resume::apply_resume_modals_to_remaining(
        &mut with_g92_and_g53,
        Some(850.0),
        Some("G2"),
        true,
    );
    assert_eq!(with_g92_and_g53[0], "G92 X0 Y0");
    assert_eq!(with_g92_and_g53[1], "G53 X0 Y0");
    assert_eq!(
        with_g92_and_g53[2],
        "G2 X10.000 Y10.000 I5.000 J0.000 S850 ; arc"
    );

    // 2. 省略终点 X/Y 的 360° 整圆圆弧（模态 `I5 J0` 与显式 `G3 I5 J0`）：必须同时补回模态圆弧与切割功率 S
    let mut modal_full_circle = vec!["I5.000 J0.000".to_owned()];
    crate::resume::apply_resume_modals_to_remaining(
        &mut modal_full_circle,
        Some(700.0),
        Some("G2"),
        true,
    );
    assert_eq!(modal_full_circle[0], "G2 I5.000 J0.000 S700");

    let mut explicit_full_circle = vec!["G3 I5.000 J0.000".to_owned()];
    crate::resume::apply_resume_modals_to_remaining(
        &mut explicit_full_circle,
        Some(700.0),
        None,
        false,
    );
    assert_eq!(explicit_full_circle[0], "G3 I5.000 J0.000 S700");
}

#[test]
fn shared_short_io_emergency_stop_never_steals_reader_lines_and_uses_raw_abort() {
    struct SharedProbeTransport {
        fake: laser_device::FakeGrbl,
        read_hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        rt_hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl laser_device::DeviceTransport for SharedProbeTransport {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.fake.write_line(line)
        }
        fn write_realtime(&self, _command: laser_device::RealtimeCommand) -> Result<(), String> {
            self.rt_hits
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.read_hits
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.fake.read_line()
        }
        fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
            self.fake.raw_abort_handle()
        }
    }

    let service = new_test_service();
    let fake = laser_device::FakeGrbl::new(["Grbl 4.1 [FluidNC v4.1.1]".to_owned()]);
    let read_hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let rt_hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let shared: std::sync::Arc<dyn laser_device::DeviceTransport> =
        std::sync::Arc::new(SharedProbeTransport {
            fake: fake.clone(),
            read_hits: read_hits.clone(),
            rt_hits: rt_hits.clone(),
        });
    let _guard =
        register_short_io_target(&service.short_io_targets, "127.0.0.1:23", shared.clone());

    let res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 23
        }),
    );
    assert_eq!(res["success"], true, "{res}");
    assert_eq!(fake.realtime(), vec![0x18], "急停必须送达 0x18");
    assert_eq!(
        rt_hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "复用在途 short_io 通道时必须优先走无锁 raw_abort_handle"
    );
    assert_eq!(
        read_hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "复用共享在途句柄写急停严禁争抢 LineReader 锁或偷读探测线程的复位横幅"
    );
    assert_eq!(
        shared.read_line().unwrap().as_deref(),
        Some("Grbl 4.1 [FluidNC v4.1.1]"),
        "拥有方探测线程仍可完整读到复位横幅以立即终止 $CD/握手"
    );
}

#[test]
fn uncertain_job_estop_waits_for_throttled_tcp_reset_before_acknowledge_stop_closes_socket() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local_addr");
    let reset_consumed = std::sync::Arc::new(AtomicBool::new(false));
    let reset_bg = reset_consumed.clone();

    let srv = std::thread::spawn(move || {
        let (mut first, _) = listener.accept().expect("accept first");
        // 模拟 FluidNC Hold:0 满队列 50ms 节流
        std::thread::sleep(std::time::Duration::from_millis(60));
        let mut buf = [0u8; 16];
        if let Ok(n) = first.read(&mut buf)
            && buf[..n].contains(&0x18)
        {
            reset_bg.store(true, Ordering::Release);
            let _ = first.write_all(b"\r\nGrbl 4.1 [FluidNC v4.1.1]\r\n");
            let _ = first.flush();
        }
        if let Ok((mut second, _)) = listener.accept() {
            let _ = second.set_read_timeout(Some(std::time::Duration::from_millis(500)));
            let mut req = Vec::new();
            let mut chunk = [0u8; 64];
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
            while std::time::Instant::now() < deadline {
                match second.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        req.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&req);
                        if text.contains("$$\n") || text.contains("$$\r\n") {
                            break;
                        }
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock
                                | std::io::ErrorKind::TimedOut
                                | std::io::ErrorKind::Interrupted
                        ) =>
                    {
                        continue;
                    }
                    Err(_) => break,
                }
            }
            let text = String::from_utf8_lossy(&req);
            if reset_bg.load(Ordering::Acquire) && text.contains("$$") {
                let _ = second.write_all(b"$10=3\r\n$30=1000\r\n$32=1\r\nok\r\n");
                let _ = second.flush();
                // 等待客户端读完 `ok\r\n` 并主动关闭连接再丢弃 socket，避免 Windows 立即释放触发 RST 截断响应
                let mut drain = [0u8; 16];
                while matches!(second.read(&mut drain), Ok(n) if n > 0) {}
            }
        }
    });

    let service = new_test_service();
    let tcp = std::sync::Arc::new(
        laser_device::TcpGrbl::connect(&addr.to_string()).expect("connect uncertain tcp"),
    );
    let spec = laser_device::ConnectionSpec::Tcp {
        host: addr.ip().to_string(),
        port: addr.port(),
    };
    let active = ActiveJob {
        workflow_id: "wf-uncertain-tcp".into(),
        mode: "network",
        target: spec.describe(),
        cancel: laser_device::CancellationToken::default(),
        progress: Default::default(),
        transport: tcp,
        started_at: std::time::Instant::now(),
        spec: Some(spec),
    };
    service.uncertain_jobs.lock().unwrap().insert(
        "wf-uncertain-tcp".into(),
        UncertainJob::from_active(&active, active.spec.clone()),
    );

    let estop = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "job_id": "wf-uncertain-tcp"
        }),
    );
    assert_eq!(estop["success"], true, "{estop}");
    // 紧接着确认停机（立即释放 UncertainJob 持有的 TCP 连接）并重连探测
    let ack = post_json(
        &service,
        "/api/jobs/acknowledge-stop",
        &serde_json::json!({ "job_id": "wf-uncertain-tcp", "confirmed": true }),
    );
    assert_eq!(ack["success"], true, "{ack}");
    assert!(
        service.uncertain_jobs.lock().unwrap().is_empty(),
        "acknowledge-stop 必须清除待确认停止记录并释放其持有的句柄"
    );
    assert!(
        reset_consumed.load(Ordering::Acquire),
        "acknowledge-stop 关闭旧连接前固件必须已收到并处理 0x18"
    );

    let mut reconnect = laser_device::DeviceConnection::new(
        laser_device::TcpGrbl::connect(&addr.to_string()).expect("reconnect tcp"),
    );
    let settings = reconnect
        .handshake_with_deadline(std::time::Duration::from_millis(600))
        .expect("reconnect handshake succeeds");
    assert!(settings.iter().any(|s| s == "$32=1"));
    drop(reconnect);
    srv.join().expect("server thread");
}

#[test]
fn exit_abort_all_writes_0x18_to_all_machines_before_banner_waits_and_settles_active_telnet() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    // 机器 A：运行中的 Telnet 活动任务，客户端 socket 接收缓冲中滞留未读状态报文，对端 70ms 后才轮询读 0x18。
    // 若退出写完 0x18 不停顿直接关闭含未读 RX 数据的 socket，内核发 RST 会导致对端丢弃 0x18。
    let active_listener = TcpListener::bind("127.0.0.1:0").expect("bind active");
    let active_addr = active_listener.local_addr().expect("active addr");
    let events: std::sync::Arc<std::sync::Mutex<Vec<(&'static str, Instant)>>> =
        std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let active_consumed = std::sync::Arc::new(AtomicBool::new(false));
    let events_a = events.clone();
    let active_consumed_bg = active_consumed.clone();
    let rx_seeded = SyncGate::default();
    let rx_seeded_bg = rx_seeded.clone();
    let abort_starting = SyncGate::default();
    let abort_starting_bg = abort_starting.clone();
    let srv_a = std::thread::spawn(move || {
        let (mut sock, _) = active_listener.accept().expect("accept active");
        // 先塞入未读状态报告，制造客户端 RX 缓冲未排空场景
        let _ = sock.write_all(b"<Run|MPos:8.000,4.000,0.000|Bf:12,255|FS:1200,500>\r\n");
        let _ = sock.flush();
        rx_seeded_bg.signal();
        abort_starting_bg.wait();
        // 刻意保留：模拟固件在 150ms 退出保活窗口内延迟 70ms 才轮询读取 0x18
        std::thread::sleep(Duration::from_millis(70));
        let _ = sock.set_read_timeout(Some(Duration::from_millis(300)));
        let mut buf = [0u8; 16];
        if let Ok(n) = sock.read(&mut buf)
            && buf[..n].contains(&0x18)
        {
            active_consumed_bg.store(true, Ordering::Release);
            events_a
                .lock()
                .unwrap()
                .push(("A_consumed", Instant::now()));
        }
    });

    // 机器 B（待确认、持有打开句柄，静默 250ms 超时）与机器 C（待确认、句柄已释放需重连）
    struct SlowBannerTransport {
        name: &'static str,
        events: std::sync::Arc<std::sync::Mutex<Vec<(&'static str, Instant)>>>,
    }
    impl laser_device::DeviceTransport for SlowBannerTransport {
        fn write_line(&self, _line: &str) -> Result<(), String> {
            Ok(())
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            if cmd == laser_device::RealtimeCommand::EmergencyStop {
                self.events
                    .lock()
                    .unwrap()
                    .push((self.name, Instant::now()));
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.read_line_timeout(Duration::from_millis(250))
        }
        fn read_line_timeout(&self, timeout: Duration) -> Result<Option<String>, String> {
            // 刻意保留：模拟 250ms 复位横幅预算内单次静默读超时（最长 200ms）
            std::thread::sleep(timeout.min(Duration::from_millis(200)));
            self.events
                .lock()
                .unwrap()
                .push(("banner_wait_polled", Instant::now()));
            Err("silent timeout".into())
        }
    }

    let events_c = events.clone();
    let service = new_service_with_transport(move |spec| {
        assert_eq!(spec.describe(), "127.0.0.1:2303");
        Ok(Box::new(SlowBannerTransport {
            name: "C_0x18",
            events: events_c.clone(),
        }) as Box<dyn laser_device::DeviceTransport>)
    });

    let tcp_a = std::sync::Arc::new(
        laser_device::TcpGrbl::connect(&active_addr.to_string()).expect("connect active"),
    );
    // 确定性等待对端已完成 `<Run|...>` 写出并刷入回环缓冲（无人读取）
    rx_seeded.wait();
    for _ in 0..8 {
        std::thread::yield_now();
    }

    let spec_a = laser_device::ConnectionSpec::Tcp {
        host: active_addr.ip().to_string(),
        port: active_addr.port(),
    };
    service.active_jobs.lock().unwrap().insert(
        "wf-exit-a".into(),
        std::sync::Arc::new(ActiveJob {
            workflow_id: "wf-exit-a".into(),
            mode: "network",
            target: spec_a.describe(),
            cancel: laser_device::CancellationToken::default(),
            progress: Default::default(),
            transport: tcp_a,
            started_at: Instant::now(),
            spec: Some(spec_a),
        }),
    );

    let spec_b = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 2302,
    };
    let active_b = ActiveJob {
        workflow_id: "wf-exit-b".into(),
        mode: "network",
        target: spec_b.describe(),
        cancel: laser_device::CancellationToken::default(),
        progress: Default::default(),
        transport: std::sync::Arc::new(SlowBannerTransport {
            name: "B_0x18",
            events: events.clone(),
        }),
        started_at: Instant::now(),
        spec: Some(spec_b),
    };
    service.uncertain_jobs.lock().unwrap().insert(
        "wf-exit-b".into(),
        UncertainJob::from_active(&active_b, active_b.spec.clone()),
    );

    let spec_c = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 2303,
    };
    let dummy_c = ActiveJob {
        workflow_id: "wf-exit-c".into(),
        mode: "network",
        target: spec_c.describe(),
        cancel: laser_device::CancellationToken::default(),
        progress: Default::default(),
        transport: std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new())),
        started_at: Instant::now(),
        spec: Some(spec_c),
    };
    let uncertain_c = UncertainJob::from_active(&dummy_c, dummy_c.spec.clone());
    let _ = uncertain_c.release_handle();
    service
        .uncertain_jobs
        .lock()
        .unwrap()
        .insert("wf-exit-c".into(), uncertain_c);

    abort_starting.signal();
    let exit_started = Instant::now();
    service
        .abort_all_active_jobs()
        .expect("two-round exit abort");
    // 模拟进程退出立即销毁所有表与 socket
    service.active_jobs.lock().unwrap().clear();
    service.uncertain_jobs.lock().unwrap().clear();
    drop(service);

    srv_a.join().expect("join active server");
    assert!(
        active_consumed.load(Ordering::Acquire),
        "运行中含未读 RX 缓冲的 Telnet 连接在退出关 socket 前必须已完成有界停顿让固件读走 0x18"
    );

    let log = events.lock().unwrap().clone();
    let t_b = log
        .iter()
        .find(|(n, _)| *n == "B_0x18")
        .expect("B wrote 0x18")
        .1;
    let t_c = log
        .iter()
        .find(|(n, _)| *n == "C_0x18")
        .expect("C wrote 0x18")
        .1;
    let first_banner_poll_end = log
        .iter()
        .find(|(n, _)| *n == "banner_wait_polled")
        .expect("banner wait ran")
        .1;
    assert!(
        t_b < first_banner_poll_end && t_c < first_banner_poll_end,
        "所有机器必须在任何横幅等待结束前先收到 0x18: {log:?}"
    );
    assert!(
        t_b.duration_since(exit_started) < Duration::from_millis(180)
            && t_c.duration_since(exit_started) < Duration::from_millis(180),
        "第 2/3 台机器不得被前一台的横幅等待拖延 250ms+: t_b={:?}, t_c={:?}",
        t_b.duration_since(exit_started),
        t_c.duration_since(exit_started)
    );
}

#[test]
fn concurrent_estop_is_never_blocked_by_banner_wait_or_slow_connect_and_eof_triggers_air_alert() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    // 1) 同一目标正在等待复位横幅（250ms 静默）期间：并发急停（无论按 job_id 还是按目标地址开连接）均立即发出 0x18 并返回，不排在横幅等待后面
    {
        struct SilentHoldTransport {
            estops: std::sync::Arc<AtomicUsize>,
            banner_entered: SyncGate,
        }
        impl laser_device::DeviceTransport for SilentHoldTransport {
            fn write_line(&self, _line: &str) -> Result<(), String> {
                Ok(())
            }
            fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
                if cmd == laser_device::RealtimeCommand::EmergencyStop {
                    self.estops.fetch_add(1, Ordering::AcqRel);
                }
                Ok(())
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                self.read_line_timeout(Duration::from_millis(250))
            }
            fn read_line_timeout(&self, timeout: Duration) -> Result<Option<String>, String> {
                self.banner_entered.signal();
                // 刻意保留：模拟 250ms 复位横幅等待静默超时，验证并发急停不排在横幅等待之后
                std::thread::sleep(timeout);
                Err("silent".into())
            }
        }

        let estops = std::sync::Arc::new(AtomicUsize::new(0));
        let banner_entered = SyncGate::default();
        let service = std::sync::Arc::new(new_test_service());
        let spec = laser_device::ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 2391,
        };
        let active = ActiveJob {
            workflow_id: "wf-banner-hold".into(),
            mode: "network",
            target: spec.describe(),
            cancel: laser_device::CancellationToken::default(),
            progress: Default::default(),
            transport: std::sync::Arc::new(SilentHoldTransport {
                estops: estops.clone(),
                banner_entered: banner_entered.clone(),
            }),
            started_at: Instant::now(),
            spec: Some(spec),
        };
        service.uncertain_jobs.lock().unwrap().insert(
            "wf-banner-hold".into(),
            UncertainJob::from_active(&active, active.spec.clone()),
        );

        let svc_bg = service.clone();
        let first_estop = std::thread::spawn(move || {
            post_json(
                &svc_bg,
                "/api/safe-action",
                &serde_json::json!({
                    "action": "emergency_stop",
                    "confirmed": true,
                    "job_id": "wf-banner-hold"
                }),
            )
        });
        banner_entered.wait();

        // 并发急停 A（带 job_id）与并发急停 B（不带 job_id，走 safe_action opener）都必须在 <180ms 内完成（远低于 250ms 横幅预算，且耐受 CI 线程抖动）
        let t1 = Instant::now();
        let second_by_job = post_json(
            &service,
            "/api/safe-action",
            &serde_json::json!({
                "action": "emergency_stop",
                "confirmed": true,
                "job_id": "wf-banner-hold"
            }),
        );
        let d1 = t1.elapsed();
        assert_eq!(second_by_job["success"], true, "{second_by_job}");
        assert!(
            d1 < Duration::from_millis(180),
            "同 job 并发急停不得排在 250ms 横幅等待后面，实际耗时 {d1:?}"
        );

        let t2 = Instant::now();
        let third_by_target = post_json(
            &service,
            "/api/safe-action",
            &serde_json::json!({
                "action": "emergency_stop",
                "confirmed": true,
                "connection_mode": "network",
                "host": "127.0.0.1",
                "telnet_port": 2391
            }),
        );
        let d2 = t2.elapsed();
        assert_eq!(third_by_target["success"], true, "{third_by_target}");
        assert!(
            d2 < Duration::from_millis(180),
            "同目标地址并发急停不得排在 target_open_mutex / 横幅等待后面，实际耗时 {d2:?}"
        );
        assert!(
            estops.load(Ordering::Acquire) >= 3,
            "三次急停都必须真实写出 0x18"
        );
        assert_eq!(first_estop.join().unwrap()["success"], true);
    }

    // 2a) 网络目标：发送/续雕（原本会握手、$X 并下发 G-code）正在慢建连（420ms）并持有 target_open_mutex 时：
    //     并发急停立即递增每目标急停纪元并另开回退连接写出 0x18；慢建连随后建连成功时必须因纪元变化立即中止，
    //     设备上绝不出现任何 `$X`、`$$` 或 G-code 行！
    {
        use sha2::{Digest, Sha256};
        let temp = tempfile::tempdir().unwrap();
        let gcode_text = "G21\nG90\nM4 S500\nG1 X15 Y15 F1200\nM5 S0\nM2\n";
        std::fs::write(temp.path().join("slow_epoch.gcode"), gcode_text).unwrap();
        let gcode_sha = hex::encode(Sha256::digest(gcode_text.as_bytes()));

        let call_count = std::sync::Arc::new(AtomicUsize::new(0));
        // 配备完整可跑通响应：若未按急停纪元拦截，持锁方将顺利握手、发送 $X 并流式下发 G-code！
        let slow_holder_dev = laser_device::FakeGrbl::new(
            [
                "$10=3",
                "$30=1000",
                "$32=1",
                "ok",
                "error:3",
                "<Alarm|MPos:0,0,0|Bf:15,128>",
                "ok",
                "<Idle|MPos:0,0,0|Bf:15,128>",
                "<Idle|MPos:0,0,0|Bf:15,128>",
                "ok",
                "ok",
                "ok",
                "ok",
                "ok",
                "ok",
                "ok",
                "<Idle|MPos:15,15,0|Bf:15,128>",
            ]
            .map(str::to_owned),
        );
        let fast_estop_dev = laser_device::FakeGrbl::new(Vec::<String>::new());
        let holder_dev_bg = slow_holder_dev.clone();
        let fast_dev_bg = fast_estop_dev.clone();
        let count_bg = call_count.clone();
        let connect_entered = SyncGate::default();
        let connect_entered_bg = connect_entered.clone();
        let connect_release = SyncGate::default();
        let connect_release_bg = connect_release.clone();
        let service = std::sync::Arc::new(new_service_with_preview_transport(
            temp.path(),
            move |_spec| {
                let idx = count_bg.fetch_add(1, Ordering::AcqRel);
                if idx == 0 {
                    // 第 1 次建连（持锁方发送/续雕）：同步通知主线程已进入持锁慢建连，等并发急停完成后再放行建连成功
                    connect_entered_bg.signal();
                    connect_release_bg.wait();
                    Ok(Box::new(holder_dev_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
                } else {
                    // 第 2 次建连（并发 emergency_stop 回退通道）：立即可用
                    Ok(Box::new(fast_dev_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
                }
            },
        ));
        service.workflows.lock().unwrap().insert(
            "wf-slow-net-send".into(),
            serde_json::json!({
                "workflow_id": "wf-slow-net-send",
                "status": "cancelled",
                "material": "椴木",
                "thickness_mm": 3.0,
                "artifacts": {
                    "gcode_file": "slow_epoch.gcode",
                    "gcode_sha256": gcode_sha
                },
                "confirmation_snapshot": {
                    "gcode_file": "slow_epoch.gcode",
                    "gcode_sha256": gcode_sha
                },
                "send_result": {
                    "cancelled": true,
                    "can_resume": true,
                    "resume_boundary_source": "device_hold_ln",
                    "resumable_from_line": 1,
                    "lines_completed": 1,
                    "lines_sent": 2,
                    "total_lines": 6,
                    "mode": "network",
                    "target": "127.0.0.1:2392",
                    "origin_mpos": [0.0, 0.0, 0.0]
                }
            }),
        );

        let svc_slow = service.clone();
        let slow_send = std::thread::spawn(move || {
            post_json(
                &svc_slow,
                "/api/workflow",
                &serde_json::json!({
                    "action": "resume",
                    "workflow_id": "wf-slow-net-send",
                    "confirmed": true,
                    "connection_mode": "network",
                    "network_host": "127.0.0.1",
                    "network_telnet_port": 2392
                }),
            )
        });
        connect_entered.wait();

        let started = Instant::now();
        let estop_res = post_json(
            &service,
            "/api/safe-action",
            &serde_json::json!({
                "action": "emergency_stop",
                "confirmed": true,
                "connection_mode": "network",
                "host": "127.0.0.1",
                "telnet_port": 2392
            }),
        );
        let elapsed = started.elapsed();
        assert_eq!(estop_res["success"], true, "{estop_res}");
        assert!(
            elapsed < Duration::from_millis(180),
            "慢建连持有 target_open_mutex 期间急停不得被阻塞 420ms，实际耗时 {elapsed:?}"
        );
        assert_eq!(fast_estop_dev.realtime(), vec![0x18]);
        connect_release.signal();

        let slow_send_res = slow_send.join().unwrap();
        assert_eq!(
            slow_send_res["success"], false,
            "急停之后慢建连完成的发送/续雕必须被急停纪元中止: {slow_send_res}"
        );
        assert_eq!(
            slow_send_res["detail"]["error_code"], "workflow_cancelled",
            "{slow_send_res}"
        );
        assert!(
            slow_holder_dev.lines().is_empty(),
            "被急停纪元中止的持锁方连接上不得发出任何 $X、$$ 或 G-code 行，实际收到: {:?}",
            slow_holder_dev.lines()
        );
        assert!(
            slow_holder_dev.realtime().contains(&0x18),
            "持锁方建连完成后也必须补发 0x18: {:?}",
            slow_holder_dev.realtime()
        );
    }

    // 2b) 串口目标：持锁方慢打开串口（120ms）期间并发急停绝不打开第二个串口（避免端口占用失败），
    //     而是有界轮询借用持锁方句柄写 0x18，且持锁方的发送/解锁被急停纪元中止、不发任何 $X 或 G-code 行
    {
        use sha2::{Digest, Sha256};
        let temp = tempfile::tempdir().unwrap();
        let gcode_text = "G21\nG90\nM4 S500\nG1 X10 Y10 F1200\nM5 S0\nM2\n";
        std::fs::write(temp.path().join("serial_epoch.gcode"), gcode_text).unwrap();
        let gcode_sha = hex::encode(Sha256::digest(gcode_text.as_bytes()));

        let serial_opens = std::sync::Arc::new(AtomicUsize::new(0));
        let serial_dev = laser_device::FakeGrbl::new(
            [
                "$10=3",
                "$30=1000",
                "$32=1",
                "ok",
                "error:3",
                "<Idle|MPos:0,0,0|Bf:15,128>",
                "ok",
                "ok",
                "ok",
                "ok",
                "ok",
                "ok",
                "ok",
                "<Idle|MPos:10,10,0|Bf:15,128>",
            ]
            .map(str::to_owned),
        );
        // 与真实串口一样：上一个句柄还没放开时再开就报端口忙，放开后可以重开
        // （发送线程写完 0x18 发现对方已断开时会丢掉旧句柄，急停随后重开再写）
        struct ExclusivePort {
            device: laser_device::FakeGrbl,
            held: std::sync::Arc<AtomicUsize>,
        }
        impl Drop for ExclusivePort {
            fn drop(&mut self) {
                self.held.fetch_sub(1, Ordering::AcqRel);
            }
        }
        impl laser_device::DeviceTransport for ExclusivePort {
            fn write_line(&self, line: &str) -> Result<(), String> {
                self.device.write_line(line)
            }
            fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
                self.device.write_realtime(command)
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                self.device.read_line()
            }
            fn read_line_timeout(&self, timeout: Duration) -> Result<Option<String>, String> {
                self.device.read_line_timeout(timeout)
            }
            fn is_peer_closed(&self) -> bool {
                self.device.is_peer_closed()
            }
        }
        let held = std::sync::Arc::new(AtomicUsize::new(0));
        let opened_while_held = std::sync::Arc::new(AtomicUsize::new(0));
        let (held_bg, opened_while_held_bg) = (held.clone(), opened_while_held.clone());
        let serial_opens_bg = serial_opens.clone();
        let serial_dev_bg = serial_dev.clone();
        let serial_entered = SyncGate::default();
        let serial_entered_bg = serial_entered.clone();
        let serial_slot: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<ApiService>>> =
            std::sync::Arc::new(std::sync::OnceLock::new());
        let serial_slot_bg = serial_slot.clone();
        let service = std::sync::Arc::new(new_service_with_preview_transport(
            temp.path(),
            move |spec| {
                assert!(matches!(spec, laser_device::ConnectionSpec::Serial { .. }));
                if held_bg
                    .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    opened_while_held_bg.fetch_add(1, Ordering::AcqRel);
                    return Err("串口已被占用 (Port busy)".into());
                }
                let port = Box::new(ExclusivePort {
                    device: serial_dev_bg.clone(),
                    held: held_bg.clone(),
                }) as Box<dyn laser_device::DeviceTransport>;
                if serial_opens_bg.fetch_add(1, Ordering::AcqRel) > 0 {
                    return Ok(port);
                }
                serial_entered_bg.signal();
                let svc = serial_slot_bg.get().expect("serial service initialized");
                let deadline = Instant::now() + Duration::from_secs(5);
                while crate::jobs::current_target_estop_epoch(
                    &svc.target_estop_epochs,
                    "COM9@115200",
                ) == 0
                {
                    assert!(
                        Instant::now() < deadline,
                        "等待并发串口急停推进目标纪元超时"
                    );
                    std::thread::yield_now();
                }
                // 急停已经按下、串口还没开好：抢着再开一次的必定撞上端口忙
                std::thread::sleep(Duration::from_millis(30));
                Ok(port)
            },
        ));
        let _ = serial_slot.set(service.clone());
        service.workflows.lock().unwrap().insert(
            "wf-serial-send".into(),
            serde_json::json!({
                "workflow_id": "wf-serial-send",
                "status": "preview_ready",
                "material": "椴木",
                "thickness_mm": 3.0,
                "artifacts": {
                    "gcode_file": "serial_epoch.gcode",
                    "gcode_sha256": gcode_sha
                },
                "confirmation_snapshot": {
                    "gcode_file": "serial_epoch.gcode",
                    "gcode_sha256": gcode_sha
                }
            }),
        );

        let svc_send = service.clone();
        let slow_serial_send = std::thread::spawn(move || {
            post_json(
                &svc_send,
                "/api/workflow",
                &serde_json::json!({
                    "action": "confirm_send",
                    "workflow_id": "wf-serial-send",
                    "confirmed": true,
                    "connection_mode": "serial",
                    "port": "COM9",
                    "baudrate": 115200
                }),
            )
        });
        serial_entered.wait();

        let serial_estop = post_json(
            &service,
            "/api/safe-action",
            &serde_json::json!({
                "action": "emergency_stop",
                "confirmed": true,
                "connection_mode": "serial",
                "port": "COM9",
                "baudrate": 115200
            }),
        );
        assert_eq!(
            serial_estop["success"], true,
            "串口慢打开期间急停必须轮询借用句柄成功而不双开报错: {serial_estop}"
        );
        let serial_send_res = slow_serial_send.join().unwrap();
        assert_eq!(serial_send_res["success"], false, "{serial_send_res}");
        assert_eq!(
            opened_while_held.load(Ordering::Acquire),
            0,
            "串口还开着时不得再开一次"
        );
        assert!(
            serial_dev.lines().is_empty(),
            "串口发送被急停中止后不得发出任何 $X 或 G-code 行: {:?}",
            serial_dev.lines()
        );
        assert!(
            serial_dev.realtime().contains(&0x18),
            "串口必须收到 0x18: {:?}",
            serial_dev.realtime()
        );
    }

    // 3) 横幅等待期间收到 EOF：UncertainJob（已开启气泵）置位 connection_lost 并自动触发“请手动关闭气泵”提醒
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind air eof");
        let addr = listener.local_addr().expect("addr");
        let srv = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            let mut b = [0u8; 8];
            let _ = sock.read(&mut b);
            let _ = Write::flush(&mut sock);
            // 收到 0x18 后对端直接断开（EOF，无复位横幅）
            drop(sock);
        });

        let service = new_test_service();
        let tcp = std::sync::Arc::new(
            laser_device::TcpGrbl::connect(&addr.to_string()).expect("connect air eof"),
        );
        let spec = laser_device::ConnectionSpec::Tcp {
            host: addr.ip().to_string(),
            port: addr.port(),
        };
        let progress = std::sync::Arc::new(laser_device::JobProgress::default());
        progress.uses_air_assist.store(true, Ordering::Release);
        let active = ActiveJob {
            workflow_id: "wf-air-banner-eof".into(),
            mode: "network",
            target: spec.describe(),
            cancel: laser_device::CancellationToken::default(),
            progress,
            transport: tcp,
            started_at: Instant::now(),
            spec: Some(spec),
        };
        let u_job = UncertainJob::from_active(&active, active.spec.clone());
        assert!(
            !u_job.manual_air_off_required(),
            "断线前正常取消态不应要求手动关气泵"
        );
        service
            .uncertain_jobs
            .lock()
            .unwrap()
            .insert("wf-air-banner-eof".into(), u_job.clone());

        let estop = post_json(
            &service,
            "/api/safe-action",
            &serde_json::json!({
                "action": "emergency_stop",
                "confirmed": true,
                "job_id": "wf-air-banner-eof"
            }),
        );
        // 写出后对方立即断开，重连又被拒绝：不能说已发送
        assert_eq!(estop["success"], false, "{estop}");
        assert!(
            estop["result"]
                .as_str()
                .unwrap()
                .contains("0x18 可能未送达"),
            "{estop}"
        );
        srv.join().expect("join air eof");

        assert!(
            u_job.connection_lost.load(Ordering::Acquire),
            "横幅等待读到 EOF 必须将 connection_lost 置为 true"
        );
        assert!(u_job.manual_air_off_required());
        let targets = parse_json_response(
            &service.handle_http(b"GET /api/jobs/stop-targets HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        );
        let alerts = targets["result"]["manual_air_off_alerts"]
            .as_array()
            .expect("manual_air_off_alerts array");
        assert!(
            alerts.iter().any(|a| a["job_id"] == "wf-air-banner-eof"
                && a["manual_air_off_hint"]
                    .as_str()
                    .unwrap_or("")
                    .contains("请手动关闭气泵")),
            "EOF 置位 connection_lost 后必须触发请手动关闭气泵提醒: {targets}"
        );
    }

    // 4) 不带 job_id 按目标地址发 emergency_stop（走 safe_action opener 命中 UncertainJob）读到 EOF 同样必须置位 connection_lost 与手动关气泵提醒
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind opener eof");
        let addr = listener.local_addr().expect("addr");
        let srv = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            let mut b = [0u8; 8];
            let _ = sock.read(&mut b);
            drop(sock);
        });
        let service = new_test_service();
        let tcp = std::sync::Arc::new(
            laser_device::TcpGrbl::connect(&addr.to_string()).expect("connect opener eof"),
        );
        let spec = laser_device::ConnectionSpec::Tcp {
            host: addr.ip().to_string(),
            port: addr.port(),
        };
        let progress = std::sync::Arc::new(laser_device::JobProgress::default());
        progress.uses_air_assist.store(true, Ordering::Release);
        let active = ActiveJob {
            workflow_id: "wf-opener-air-eof".into(),
            mode: "network",
            target: spec.describe(),
            cancel: laser_device::CancellationToken::default(),
            progress,
            transport: tcp,
            started_at: Instant::now(),
            spec: Some(spec),
        };
        let u_job = UncertainJob::from_active(&active, active.spec.clone());
        service
            .uncertain_jobs
            .lock()
            .unwrap()
            .insert("wf-opener-air-eof".into(), u_job.clone());

        let estop = post_json(
            &service,
            "/api/safe-action",
            &serde_json::json!({
                "action": "emergency_stop",
                "confirmed": true,
                "connection_mode": "network",
                "host": addr.ip().to_string(),
                "telnet_port": addr.port()
            }),
        );
        assert_eq!(
            estop["success"], false,
            "对方已断开且重连不上时不能说已发送: {estop}"
        );
        srv.join().expect("join opener eof");
        assert!(
            u_job.connection_lost.load(Ordering::Acquire),
            "opener 命中待确认任务时遇到 EOF 也必须置位 connection_lost"
        );
        assert!(
            service
                .manual_air_off_alerts
                .lock()
                .unwrap()
                .contains_key(&u_job.target),
            "opener 命中待确认任务遇到 EOF 必须写入 manual_air_off_alerts"
        );
    }

    // 5) 退出 abort_all_active_jobs：已释放句柄且离线慢重连（420ms）的待确认设备不得拖延现成打开句柄或另一台在线重连设备写 0x18
    {
        let estop_times: std::sync::Arc<std::sync::Mutex<Vec<(&'static str, Instant)>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let fast_reconnected = SyncGate::default();
        struct StampTransport {
            name: &'static str,
            stamp: std::sync::Arc<std::sync::Mutex<Vec<(&'static str, Instant)>>>,
            fast_done: Option<SyncGate>,
        }
        impl laser_device::DeviceTransport for StampTransport {
            fn write_line(&self, _line: &str) -> Result<(), String> {
                Ok(())
            }
            fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
                if cmd == laser_device::RealtimeCommand::EmergencyStop {
                    self.stamp.lock().unwrap().push((self.name, Instant::now()));
                    if let Some(ref gate) = self.fast_done {
                        gate.signal();
                    }
                }
                Ok(())
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                Ok(None)
            }
        }

        let stamp_factory = estop_times.clone();
        let fast_done_wait = fast_reconnected.clone();
        let fast_done_signal = fast_reconnected.clone();
        let service = new_service_with_transport(move |spec| {
            if spec.describe() == "127.0.0.1:2401" {
                // 并行重连时在线机器 2403 写出 0x18 即刻唤醒；若退化为串行则等待满 420ms 触发下方 <180ms 断言报警
                let _ = fast_done_wait.wait_timeout(Duration::from_millis(420));
                Err("offline peer".into())
            } else {
                Ok(Box::new(StampTransport {
                    name: "reconnected_fast",
                    stamp: stamp_factory.clone(),
                    fast_done: Some(fast_done_signal.clone()),
                }) as Box<dyn laser_device::DeviceTransport>)
            }
        });

        for (id, port, release, name) in [
            ("wf-offline-1", 2401u16, true, "offline"),
            ("wf-open-2", 2402u16, false, "already_open"),
            ("wf-fast-3", 2403u16, true, "reconnected_fast"),
        ] {
            let spec = laser_device::ConnectionSpec::Tcp {
                host: "127.0.0.1".into(),
                port,
            };
            let active = ActiveJob {
                workflow_id: id.into(),
                mode: "network",
                target: spec.describe(),
                cancel: laser_device::CancellationToken::default(),
                progress: Default::default(),
                transport: std::sync::Arc::new(StampTransport {
                    name,
                    stamp: estop_times.clone(),
                    fast_done: None,
                }),
                started_at: Instant::now(),
                spec: Some(spec),
            };
            let u = UncertainJob::from_active(&active, active.spec.clone());
            if release {
                let _ = u.release_handle();
            }
            service.uncertain_jobs.lock().unwrap().insert(id.into(), u);
        }

        let t0 = Instant::now();
        let res = service.abort_all_active_jobs();
        assert!(res.is_err(), "offline peer error should be surfaced");
        let stamps = estop_times.lock().unwrap().clone();
        let open_dt = stamps
            .iter()
            .find(|(n, _)| *n == "already_open")
            .expect("open handle wrote 0x18")
            .1
            .duration_since(t0);
        let fast_dt = stamps
            .iter()
            .find(|(n, _)| *n == "reconnected_fast")
            .expect("online reconnect wrote 0x18")
            .1
            .duration_since(t0);
        assert!(
            open_dt < Duration::from_millis(160) && fast_dt < Duration::from_millis(180),
            "离线慢重连不得拖延现成句柄或并行在线重连写 0x18: open_dt={open_dt:?}, fast_dt={fast_dt:?}"
        );
    }

    // 6) 按待确认任务 job_id 急停时，若同目标已有活动任务（如回零/解锁正在运行），直接复用该活动句柄取消并写 0x18，绝不另开第二通道
    {
        let factory_calls = std::sync::Arc::new(AtomicUsize::new(0));
        let fc_bg = factory_calls.clone();
        let service = new_service_with_transport(move |_spec| {
            fc_bg.fetch_add(1, Ordering::AcqRel);
            Err("must not open new channel when active_jobs has same target".into())
        });
        let spec = laser_device::ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 2411,
        };
        let old_fake = std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
        let old_active = ActiveJob {
            workflow_id: "wf-old-uncertain".into(),
            mode: "network",
            target: spec.describe(),
            cancel: laser_device::CancellationToken::default(),
            progress: Default::default(),
            transport: old_fake,
            started_at: Instant::now(),
            spec: Some(spec.clone()),
        };
        let u = UncertainJob::from_active(&old_active, old_active.spec.clone());
        // 模拟后续同目标启动了新的 home/unlock 活动任务：旧待确认句柄已释放，新活动句柄在 active_jobs 中
        let _ = u.release_handle();
        service
            .uncertain_jobs
            .lock()
            .unwrap()
            .insert("wf-old-uncertain".into(), u);

        let home_fake = std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
        let home_cancel = laser_device::CancellationToken::default();
        service.active_jobs.lock().unwrap().insert(
            "safe-home-live".into(),
            std::sync::Arc::new(ActiveJob {
                workflow_id: "safe-home-live".into(),
                mode: "network",
                target: spec.describe(),
                cancel: home_cancel.clone(),
                progress: Default::default(),
                transport: home_fake.clone(),
                started_at: Instant::now(),
                spec: Some(spec),
            }),
        );

        let estop = post_json(
            &service,
            "/api/safe-action",
            &serde_json::json!({
                "action": "emergency_stop",
                "confirmed": true,
                "job_id": "wf-old-uncertain"
            }),
        );
        assert_eq!(estop["success"], true, "{estop}");
        assert_eq!(factory_calls.load(Ordering::Acquire), 0);
        assert!(home_cancel.is_cancelled(), "同目标活动任务必须被取消");
        assert_eq!(home_fake.realtime(), vec![0x18]);
    }

    // 7) 借用别人短 I/O 句柄写 0x18：返回 shared（不报连接被关闭），且对方提前 drop ShortIoGuard 时保持到写出后 100ms；
    //    而独立短连接写 0x18 后对端真断开（EOF）时，保留 success=true 并在消息追加“连接被设备关闭，0x18 可能未送达，请按实体急停”
    {
        let service = new_service_with_transport(move |_spec| {
            // 独立短连接（无在途句柄）：FakeGrbl 空队列立即返回 Ok(None) 模拟对端关闭（EOF）
            Ok(Box::new(laser_device::FakeGrbl::new(Vec::<String>::new()))
                as Box<dyn laser_device::DeviceTransport>)
        });

        // 7a) 借用 short_io_targets 句柄
        let borrowed_dev = std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
        let short_guard = register_short_io_target(
            &service.short_io_targets,
            "127.0.0.1:2412",
            borrowed_dev.clone(),
        );
        let t_estop = Instant::now();
        let borrowed_estop = post_json(
            &service,
            "/api/safe-action",
            &serde_json::json!({
                "action": "emergency_stop",
                "confirmed": true,
                "connection_mode": "network",
                "host": "127.0.0.1",
                "telnet_port": 2412
            }),
        );
        assert_eq!(borrowed_estop["success"], true, "{borrowed_estop}");
        assert_eq!(
            borrowed_estop["detail"].as_str(),
            Some("post_reset_banner=shared"),
            "{borrowed_estop}"
        );
        assert!(
            !borrowed_estop["result"]
                .as_str()
                .unwrap_or("")
                .contains("连接被设备关闭"),
            "借用共享句柄不得误报连接被设备关闭: {borrowed_estop}"
        );
        assert_eq!(borrowed_dev.realtime(), vec![0x18]);
        // 刻意保留：模拟拥有方在 0x18 写出 10ms 后提前释放 ShortIoGuard，验证 Drop 补足剩余 POST_RESET_MIN_HOLD (100ms)
        std::thread::sleep(Duration::from_millis(10));
        drop(short_guard);
        assert!(
            t_estop.elapsed() >= laser_device::POST_RESET_MIN_HOLD,
            "ShortIoGuard 释放前必须等到 0x18 写出时刻 + 100ms，实际 {0:?}",
            t_estop.elapsed()
        );

        // 7b) 独立短连接写 0x18 后对端直接 EOF（无横幅）：保留成功但消息明确提示按实体急停
        let standalone_eof_estop = post_json(
            &service,
            "/api/safe-action",
            &serde_json::json!({
                "action": "emergency_stop",
                "confirmed": true,
                "connection_mode": "network",
                "host": "127.0.0.1",
                "telnet_port": 2413
            }),
        );
        assert_eq!(
            standalone_eof_estop["success"], true,
            "{standalone_eof_estop}"
        );
        assert_eq!(
            standalone_eof_estop["detail"].as_str(),
            Some("post_reset_banner=eof")
        );
        let eof_msg = standalone_eof_estop["result"].as_str().unwrap_or("");
        assert!(
            eof_msg.contains("连接被设备关闭，0x18 可能未送达，请按实体急停"),
            "独立短连接 EOF 必须追加实体急停提示: {standalone_eof_estop}"
        );
    }
}

fn assert_device_received_no_unlock_motion_or_gcode(lines: &[String], context: &str) {
    for raw in lines {
        let upper = raw.trim().to_ascii_uppercase();
        let forbidden = upper.starts_with("$X")
            || upper.starts_with("$SD/RUN")
            || upper.starts_with("$H")
            || upper.starts_with("$J")
            || upper.starts_with('G')
            || upper.starts_with('M')
            || upper.starts_with('N');
        assert!(
            !forbidden,
            "{context}: 设备上不得出现 $X、$SD/Run、$H、$J 或任何 G-code 行，实际收到: {lines:?}"
        );
    }
}

#[test]
fn estop_epoch_alone_aborts_slow_send_when_launch_token_is_unbound() {
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let temp = tempfile::tempdir().unwrap();
    let gcode_text = "G21\nG90\nM4 S500\nG1 X15 Y15 F1200\nM5 S0\nM2\n";
    std::fs::write(temp.path().join("unbound_epoch.gcode"), gcode_text).unwrap();
    let gcode_sha = hex::encode(Sha256::digest(gcode_text.as_bytes()));

    let holder_dev = laser_device::FakeGrbl::new(
        [
            "$10=3",
            "$30=1000",
            "$32=1",
            "ok",
            "error:3",
            "<Alarm|MPos:0,0,0|Bf:15,128>",
            "ok",
            "<Idle|MPos:0,0,0|Bf:15,128>",
            "ok",
            "ok",
            "ok",
            "ok",
            "ok",
            "ok",
            "ok",
            "<Idle|MPos:15,15,0|Bf:15,128>",
        ]
        .map(str::to_owned),
    );
    let estop_dev = laser_device::FakeGrbl::new(Vec::<String>::new());
    let call_count = std::sync::Arc::new(AtomicUsize::new(0));
    let token_was_uncancelled_after_estop = std::sync::Arc::new(AtomicBool::new(false));

    let service_slot: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<ApiService>>> =
        std::sync::Arc::new(std::sync::OnceLock::new());
    let slot_bg = service_slot.clone();
    let holder_bg = holder_dev.clone();
    let estop_bg = estop_dev.clone();
    let count_bg = call_count.clone();
    let uncancelled_bg = token_was_uncancelled_after_estop.clone();
    let connect_entered = SyncGate::default();
    let connect_entered_bg = connect_entered.clone();
    let connect_release = SyncGate::default();
    let connect_release_bg = connect_release.clone();

    let service = std::sync::Arc::new(new_service_with_preview_transport(
        temp.path(),
        move |_spec| {
            let idx = count_bg.fetch_add(1, Ordering::AcqRel);
            if idx == 0 {
                let svc = slot_bg.get().expect("service initialized");
                // 关键：在急停到来前清除 active_targets 绑定，使 cancel_launching_workflows_for_target 找不到该令牌；
                // 只有 current_target_estop_epoch 纪元检查才能拦住持锁方！
                let holder_token = {
                    let mut st = svc.launching_workflows.lock().unwrap();
                    st.active_targets.clear();
                    st.active
                        .get("wf-unbound-epoch")
                        .cloned()
                        .expect("launch token exists")
                };
                connect_entered_bg.signal();
                connect_release_bg.wait();
                uncancelled_bg.store(!holder_token.is_cancelled(), Ordering::Release);
                Ok(Box::new(holder_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
            } else {
                Ok(Box::new(estop_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
            }
        },
    ));
    let _ = service_slot.set(service.clone());

    service.workflows.lock().unwrap().insert(
        "wf-unbound-epoch".into(),
        serde_json::json!({
            "workflow_id": "wf-unbound-epoch",
            "status": "preview_ready",
            "material": "椴木",
            "thickness_mm": 3.0,
            "artifacts": {
                "gcode_file": "unbound_epoch.gcode",
                "gcode_sha256": gcode_sha
            },
            "confirmation_snapshot": {
                "gcode_file": "unbound_epoch.gcode",
                "gcode_sha256": gcode_sha
            }
        }),
    );

    let svc_send = service.clone();
    let send_handle = std::thread::spawn(move || {
        post_json(
            &svc_send,
            "/api/workflow",
            &serde_json::json!({
                "action": "confirm_send",
                "workflow_id": "wf-unbound-epoch",
                "confirmed": true,
                "connection_mode": "network",
                "network_host": "127.0.0.1",
                "network_telnet_port": 2451
            }),
        )
    });
    connect_entered.wait();

    let estop_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 2451
        }),
    );
    assert_eq!(estop_res["success"], true, "{estop_res}");
    assert_eq!(estop_dev.realtime(), vec![0x18]);
    connect_release.signal();

    let send_res = send_handle.join().unwrap();
    assert!(
        token_was_uncancelled_after_estop.load(Ordering::Acquire),
        "急停完成时持锁方令牌仍为未取消态，证明只能靠急停纪元拦截"
    );
    assert_eq!(send_res["success"], false, "{send_res}");
    assert_eq!(send_res["detail"]["error_code"], "workflow_cancelled");
    assert_device_received_no_unlock_motion_or_gcode(
        &holder_dev.lines(),
        "未绑定令牌仅靠纪元拦截的发送",
    );
}

#[test]
fn safe_action_home_aborts_on_concurrent_estop_via_entry_epoch() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    let home_dev = laser_device::FakeGrbl::new(["ok", "ok"].map(str::to_owned));
    let estop_dev = laser_device::FakeGrbl::new(Vec::<String>::new());
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let slot: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<ApiService>>> =
        std::sync::Arc::new(std::sync::OnceLock::new());

    let slot_bg = slot.clone();
    let home_bg = home_dev.clone();
    let estop_bg = estop_dev.clone();
    let calls_bg = calls.clone();
    let connect_entered = SyncGate::default();
    let connect_entered_bg = connect_entered.clone();
    let connect_release = SyncGate::default();
    let connect_release_bg = connect_release.clone();
    let service = std::sync::Arc::new(new_service_with_transport(move |_spec| {
        let idx = calls_bg.fetch_add(1, Ordering::AcqRel);
        if idx == 0 {
            let svc = slot_bg.get().expect("svc");
            // 清除 active_targets，使并发急停只能通过 handle_safe_action 入口快照的纪元拦截 home
            svc.launching_workflows
                .lock()
                .unwrap()
                .active_targets
                .clear();
            connect_entered_bg.signal();
            connect_release_bg.wait();
            Ok(Box::new(home_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
        } else {
            Ok(Box::new(estop_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
        }
    }));
    let _ = slot.set(service.clone());

    // 场景 A：慢建连期间并发急停，home 绝不下发 $H
    let svc_home = service.clone();
    let home_handle = std::thread::spawn(move || {
        post_json(
            &svc_home,
            "/api/safe-action",
            &serde_json::json!({
                "action": "home",
                "confirmed": true,
                "connection_mode": "network",
                "host": "127.0.0.1",
                "telnet_port": 2452
            }),
        )
    });
    connect_entered.wait();

    let estop_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 2452
        }),
    );
    assert_eq!(estop_res["success"], true, "{estop_res}");
    connect_release.signal();
    let home_res = home_handle.join().unwrap();
    assert_eq!(home_res["success"], false, "{home_res}");
    assert_device_received_no_unlock_motion_or_gcode(&home_dev.lines(), "并发急停下的 home");

    // 场景 B（验证 R3-4 入口即记录纪元）：在 opener 拿到打开锁之前（排队等打开锁期间）纪元递增且清除 active_targets，opener 获锁后立即拒绝建连
    let open_mutex = crate::jobs::target_open_mutex(&service.target_open_locks, "127.0.0.1:2453");
    let held_guard = open_mutex.lock().unwrap();
    let svc_home_b = service.clone();
    let home_b_handle = std::thread::spawn(move || {
        post_json(
            &svc_home_b,
            "/api/safe-action",
            &serde_json::json!({
                "action": "home",
                "confirmed": true,
                "connection_mode": "network",
                "host": "127.0.0.1",
                "telnet_port": 2453
            }),
        )
    });
    // opener 在入口记录 entry_target_epoch 后会克隆 target_open_mutex（strong_count 从 2 升至 3）再阻塞于 lock()
    let wait_deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::sync::Arc::strong_count(&open_mutex) < 3 {
        assert!(
            std::time::Instant::now() < wait_deadline,
            "home opener 未在时限内进入打开锁等待"
        );
        std::thread::yield_now();
    }
    for _ in 0..8 {
        std::thread::yield_now();
    }
    service
        .launching_workflows
        .lock()
        .unwrap()
        .active_targets
        .clear();
    crate::jobs::bump_target_estop_epoch(&service.target_estop_epochs, "127.0.0.1:2453");
    drop(held_guard);
    let home_b_res = home_b_handle.join().unwrap();
    assert_eq!(home_b_res["success"], false, "{home_b_res}");
    assert_device_received_no_unlock_motion_or_gcode(
        &home_dev.lines(),
        "入口快照纪元变化下的 home",
    );
}

#[test]
fn framing_short_device_job_aborts_on_concurrent_estop_via_epoch() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let framing_dev = laser_device::FakeGrbl::new(
        [
            "$10=3",
            "$130=200.0",
            "$131=200.0",
            "$30=1000",
            "$32=1",
            "ok",
            "error:3",
            "<Idle|MPos:0,0,0|Bf:15,128>",
            "ok",
            "ok",
            "ok",
            "ok",
            "ok",
            "ok",
            "ok",
            "ok",
            "<Idle|MPos:0,0,0|Bf:15,128>",
        ]
        .map(str::to_owned),
    );
    let estop_dev = laser_device::FakeGrbl::new(Vec::<String>::new());
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let slot: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<ApiService>>> =
        std::sync::Arc::new(std::sync::OnceLock::new());

    let slot_bg = slot.clone();
    let frame_bg = framing_dev.clone();
    let estop_bg = estop_dev.clone();
    let calls_bg = calls.clone();
    let connect_entered = SyncGate::default();
    let connect_entered_bg = connect_entered.clone();
    let connect_release = SyncGate::default();
    let connect_release_bg = connect_release.clone();
    let service = std::sync::Arc::new(new_service_with_transport(move |_spec| {
        let idx = calls_bg.fetch_add(1, Ordering::AcqRel);
        if idx == 0 {
            let svc = slot_bg.get().expect("svc");
            svc.launching_workflows
                .lock()
                .unwrap()
                .active_targets
                .clear();
            connect_entered_bg.signal();
            connect_release_bg.wait();
            Ok(Box::new(frame_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
        } else {
            Ok(Box::new(estop_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
        }
    }));
    let _ = slot.set(service.clone());

    let svc_frame = service.clone();
    let frame_handle = std::thread::spawn(move || {
        post_json(
            &svc_frame,
            "/api/device/framing",
            &serde_json::json!({
                "connection_mode": "network",
                "network_host": "127.0.0.1",
                "network_telnet_port": 2454,
                "min_x": 0.0,
                "min_y": 0.0,
                "max_x": 30.0,
                "max_y": 20.0,
                "feed_rate": 1500,
                "power": 0
            }),
        )
    });
    connect_entered.wait();

    let estop_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 2454
        }),
    );
    assert_eq!(estop_res["success"], true, "{estop_res}");
    connect_release.signal();
    let frame_res = frame_handle.join().unwrap();
    assert_eq!(frame_res["success"], false, "{frame_res}");
    assert_eq!(frame_res["detail"]["error_code"], "framing_cancelled");
    assert_device_received_no_unlock_motion_or_gcode(
        &framing_dev.lines(),
        "并发急停下的 run_short_device_job 走边框",
    );
}

#[test]
fn sd_offline_epoch_change_before_sd_run_aborts_without_starting_sd_job() {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    let temp = tempfile::tempdir().unwrap();
    let gcode_text = "G21\nG90\nM4 S500\nG1 X10 Y10 F1200\nM5 S0\nM2\n";
    std::fs::write(temp.path().join("sd_epoch.gcode"), gcode_text).unwrap();
    let gcode_sha = hex::encode(Sha256::digest(gcode_text.as_bytes()));
    let prepared = laser_device::prepare_gcode_lines(gcode_text).unwrap();
    let sd_payload_bytes = format!("{}\n", prepared.lines.join("\n")).into_bytes();
    let sd_upload_sha = if gcode_text.as_bytes() == sd_payload_bytes.as_slice() {
        gcode_sha.clone()
    } else {
        hex::encode(Sha256::digest(&sd_payload_bytes))
    };

    // 本地回环 HTTP 上传桩：接收 /upload 后返回 200 OK
    let http_listener = TcpListener::bind("127.0.0.1:0").expect("bind http upload");
    let http_port = http_listener.local_addr().unwrap().port();
    let http_srv = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = http_listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(120)));
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
                if let Some(hdr_end) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                    let hdr_str = String::from_utf8_lossy(&req[..hdr_end]);
                    let content_len = hdr_str
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if req.len() >= hdr_end + 4 + content_len {
                        break;
                    }
                }
            }
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let _ = stream.flush();
        }
    });

    struct BumpEpochBeforeSdRunTransport {
        inner: laser_device::FakeGrbl,
        epochs: crate::jobs::TargetEstopEpochs,
        target: String,
    }
    impl laser_device::DeviceTransport for BumpEpochBeforeSdRunTransport {
        fn write_line(&self, line: &str) -> Result<(), String> {
            if line.starts_with("$File/ShowHash=") {
                // 在哈希校验返回、紧接在 `$SD/Run` 之前递增该目标急停纪元（不直接置 cancel，专门验证 `$SD/Run` 前的纪元门禁！）
                crate::jobs::bump_target_estop_epoch(&self.epochs, &self.target);
            }
            self.inner.write_line(line)
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            self.inner.write_realtime(cmd)
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.inner.read_line()
        }
        fn send_latched_emergency_stop(&self) -> Result<(), String> {
            self.inner.send_latched_emergency_stop()
        }
    }

    let target = "127.0.0.1:2455".to_owned();
    let sd_fake = laser_device::FakeGrbl::new(vec![
        "$10=3".into(),
        "$130=200.0".into(),
        "$131=200.0".into(),
        "$30=1000".into(),
        "$32=1".into(),
        "ok".into(),
        "axes:".into(),
        "  x:".into(),
        "  y:".into(),
        "ok".into(),
        "<Idle|MPos:0,0,0|Bf:15,128>".into(),
        format!(
            r#"{{"cmd":"$File/ShowHash","status":"0","data":[{{"value":"{sd_upload_sha}"}}]}}"#
        ),
        "ok".into(),
    ]);
    let slot: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<ApiService>>> =
        std::sync::Arc::new(std::sync::OnceLock::new());
    let slot_bg = slot.clone();
    let sd_fake_bg = sd_fake.clone();
    let target_bg = target.clone();
    let service = std::sync::Arc::new(new_service_with_preview_transport(
        temp.path(),
        move |_spec| {
            let svc = slot_bg.get().expect("svc");
            Ok(Box::new(BumpEpochBeforeSdRunTransport {
                inner: sd_fake_bg.clone(),
                epochs: svc.target_estop_epochs.clone(),
                target: target_bg.clone(),
            }) as Box<dyn laser_device::DeviceTransport>)
        },
    ));
    let _ = slot.set(service.clone());

    service.workflows.lock().unwrap().insert(
        "wf-sd-epoch".into(),
        serde_json::json!({
            "workflow_id": "wf-sd-epoch",
            "status": "preview_ready",
            "material": "椴木",
            "thickness_mm": 3.0,
            "artifacts": {
                "gcode_file": "sd_epoch.gcode",
                "gcode_sha256": gcode_sha
            },
            "confirmation_snapshot": {
                "gcode_file": "sd_epoch.gcode",
                "gcode_sha256": gcode_sha
            }
        }),
    );

    let launched = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": "wf-sd-epoch",
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 2455,
            "offline_sd": true,
            "network_http_port": http_port
        }),
    );
    assert_eq!(launched["success"], true, "{launched}");

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let rec = service
            .workflows
            .lock()
            .unwrap()
            .get("wf-sd-epoch")
            .cloned()
            .unwrap();
        let st = rec["status"].as_str().unwrap_or("");
        if st == "cancelled" || st == "failed" || st == "completed" {
            assert_eq!(
                st, "cancelled",
                "SD 离线 $SD/Run 前纪元变化必须将任务中止为 cancelled: {rec}"
            );
            break;
        }
        assert!(Instant::now() < deadline, "等待 SD 任务收尾超时: {rec}");
        std::thread::sleep(Duration::from_millis(15));
    }
    let _ = http_srv.join();

    let sent_lines = sd_fake.lines();
    assert!(
        sent_lines.iter().any(|l| l.starts_with("$File/ShowHash=")),
        "测试应真实走到 SD 哈希复核之后、$SD/Run 之前: {sent_lines:?}"
    );
    assert_device_received_no_unlock_motion_or_gcode(&sent_lines, "SD 离线 $SD/Run 前纪元变化中止");
}

#[test]
fn abort_all_active_jobs_increments_estop_epoch_and_aborts_unbound_connecting_holder() {
    use sha2::{Digest, Sha256};

    let temp = tempfile::tempdir().unwrap();
    let gcode_text = "G21\nG90\nM4 S500\nG1 X12 Y12 F1200\nM5 S0\nM2\n";
    std::fs::write(temp.path().join("abort_all_epoch.gcode"), gcode_text).unwrap();
    let gcode_sha = hex::encode(Sha256::digest(gcode_text.as_bytes()));

    let holder_dev = laser_device::FakeGrbl::new(
        [
            "$10=3",
            "$30=1000",
            "$32=1",
            "ok",
            "error:3",
            "<Idle|MPos:0,0,0|Bf:15,128>",
            "ok",
            "ok",
            "ok",
            "ok",
            "ok",
            "ok",
            "ok",
            "<Idle|MPos:12,12,0|Bf:15,128>",
        ]
        .map(str::to_owned),
    );
    let slot: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<ApiService>>> =
        std::sync::Arc::new(std::sync::OnceLock::new());
    let slot_bg = slot.clone();
    let holder_bg = holder_dev.clone();
    let connect_entered = SyncGate::default();
    let connect_entered_bg = connect_entered.clone();
    let connect_release = SyncGate::default();
    let connect_release_bg = connect_release.clone();
    let service = std::sync::Arc::new(new_service_with_preview_transport(
        temp.path(),
        move |_spec| {
            let svc = slot_bg.get().expect("svc");
            {
                // 同时清空 active 与 active_targets，使 abort_all_active_jobs 无法直接拿令牌取消，只能靠递增纪元拦截
                let mut st = svc.launching_workflows.lock().unwrap();
                st.active.clear();
                st.active_targets.clear();
            }
            connect_entered_bg.signal();
            connect_release_bg.wait();
            Ok(Box::new(holder_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
        },
    ));
    let _ = slot.set(service.clone());

    service.workflows.lock().unwrap().insert(
        "wf-abort-all-epoch".into(),
        serde_json::json!({
            "workflow_id": "wf-abort-all-epoch",
            "status": "preview_ready",
            "material": "椴木",
            "thickness_mm": 3.0,
            "artifacts": {
                "gcode_file": "abort_all_epoch.gcode",
                "gcode_sha256": gcode_sha
            },
            "confirmation_snapshot": {
                "gcode_file": "abort_all_epoch.gcode",
                "gcode_sha256": gcode_sha
            }
        }),
    );

    let svc_send = service.clone();
    let send_handle = std::thread::spawn(move || {
        post_json(
            &svc_send,
            "/api/workflow",
            &serde_json::json!({
                "action": "confirm_send",
                "workflow_id": "wf-abort-all-epoch",
                "confirmed": true,
                "connection_mode": "network",
                "network_host": "127.0.0.1",
                "network_telnet_port": 2456
            }),
        )
    });
    connect_entered.wait();

    assert_eq!(
        crate::jobs::current_target_estop_epoch(&service.target_estop_epochs, "127.0.0.1:2456"),
        0
    );
    service.abort_all_active_jobs().expect("abort_all");
    assert!(
        crate::jobs::current_target_estop_epoch(&service.target_estop_epochs, "127.0.0.1:2456")
            >= 1,
        "abort_all_active_jobs 必须递增在途目标的急停纪元"
    );
    connect_release.signal();

    let send_res = send_handle.join().unwrap();
    assert_eq!(send_res["success"], false, "{send_res}");
    assert_eq!(send_res["detail"]["error_code"], "workflow_cancelled");
    assert_device_received_no_unlock_motion_or_gcode(
        &holder_dev.lines(),
        "abort_all_active_jobs 递增纪元中止慢建连",
    );
}

#[test]
fn fallback_estop_post_write_rescan_cancels_newly_registered_lock_holder() {
    use laser_device::DeviceTransport as _;
    use std::time::{Duration, Instant};

    let target = "127.0.0.1:2457";
    let holder_dev = std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
    let holder_cancel = laser_device::CancellationToken::default();

    // 模拟回退窗口：急停在 opener 检查时 active_jobs 仍为空且打开锁被持锁方占用（走 FallbackEstopTransport），
    // 在回退通道写出 0x18 期间持锁方恰好完成登记进入 active_jobs，回退写完后的重扫必须命中该持锁方并向其句柄发 0x18！
    struct RegisterHolderDuringFallbackWrite {
        inner: laser_device::FakeGrbl,
        active_jobs: ActiveJobs,
        holder_job: std::sync::Arc<ActiveJob>,
    }
    impl laser_device::DeviceTransport for RegisterHolderDuringFallbackWrite {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.inner.write_line(line)
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            let res = self.inner.write_realtime(cmd);
            if cmd == laser_device::RealtimeCommand::EmergencyStop {
                self.active_jobs
                    .lock()
                    .unwrap()
                    .insert(self.holder_job.workflow_id.clone(), self.holder_job.clone());
            }
            res
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.inner.read_line()
        }
    }

    let fallback_inner = laser_device::FakeGrbl::new(Vec::<String>::new());
    let slot: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<ApiService>>> =
        std::sync::Arc::new(std::sync::OnceLock::new());
    let slot_bg = slot.clone();
    let fallback_bg = fallback_inner.clone();
    let holder_dev_bg = holder_dev.clone();
    let holder_cancel_bg = holder_cancel.clone();

    let service = std::sync::Arc::new(new_service_with_transport(move |spec| {
        let svc = slot_bg.get().expect("svc");
        let job = std::sync::Arc::new(ActiveJob {
            workflow_id: "wf-late-registered-holder".into(),
            mode: "network",
            target: spec.canonical_target_key(),
            cancel: holder_cancel_bg.clone(),
            progress: Default::default(),
            transport: holder_dev_bg.clone(),
            started_at: Instant::now(),
            spec: Some(spec.clone()),
        });
        Ok(Box::new(RegisterHolderDuringFallbackWrite {
            inner: fallback_bg.clone(),
            active_jobs: svc.active_jobs.clone(),
            holder_job: job,
        }) as Box<dyn laser_device::DeviceTransport>)
    }));
    let _ = slot.set(service.clone());

    let open_mutex = crate::jobs::target_open_mutex(&service.target_open_locks, target);
    let held_open_guard = open_mutex.lock().unwrap();

    let estop_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 2457
        }),
    );
    drop(held_open_guard);

    assert_eq!(estop_res["success"], true, "{estop_res}");
    assert_eq!(fallback_inner.realtime(), vec![0x18]);
    assert!(
        holder_cancel.is_cancelled(),
        "回退写出 0x18 后的重扫必须取消刚刚登记进 active_jobs 的持锁方"
    );
    assert_eq!(
        holder_dev.realtime(),
        vec![0x18],
        "回退重扫命中已登记持锁方后必须在其句柄上补写 0x18"
    );
    assert!(
        holder_dev.write_line("$X").is_err(),
        "已登记持锁方句柄经补写 0x18 后必须进入锁存态拒绝 $X"
    );
    assert_device_received_no_unlock_motion_or_gcode(
        &holder_dev.lines(),
        "回退重扫命中的已登记持锁方",
    );
    let _ = Duration::from_millis(1);
}

#[test]
fn serial_estop_polling_timeout_reports_failure_and_never_fakes_success() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    let factory_calls = std::sync::Arc::new(AtomicUsize::new(0));
    let fc_bg = factory_calls.clone();
    let serial_dev = laser_device::FakeGrbl::new(Vec::<String>::new());
    let dev_bg = serial_dev.clone();
    let service = std::sync::Arc::new(new_service_with_transport(move |_spec| {
        fc_bg.fetch_add(1, Ordering::AcqRel);
        Ok(Box::new(dev_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
    }));

    // 模拟持锁方长时间卡在串口驱动打开中（超过本次急停 0.2s 超时预算），且始终未产生可借用句柄
    let serial_mutex = crate::jobs::target_open_mutex(&service.target_open_locks, "COM7@115200");
    let held_serial_guard = serial_mutex.lock().unwrap();

    let t0 = Instant::now();
    let estop_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "serial",
            "port": "com7",
            "baudrate": 115200,
            "timeout": 0.2
        }),
    );
    let elapsed = t0.elapsed();
    drop(held_serial_guard);

    assert_eq!(
        estop_res["success"], false,
        "串口轮询超时未发出 0x18 时必须如实报失败，绝不能伪报成功: {estop_res}"
    );
    let err_msg = estop_res["result"].as_str().unwrap_or("");
    assert!(
        err_msg.contains("超时") && err_msg.contains("0x18 未发出"),
        "错误文案必须明确告知超时且 0x18 未发出: {estop_res}"
    );
    assert_eq!(
        factory_calls.load(Ordering::Acquire),
        0,
        "串口目标被占用时绝不能尝试双开第二个串口句柄"
    );
    assert!(
        elapsed >= Duration::from_millis(180) && elapsed < Duration::from_millis(600),
        "串口有界轮询应按请求超时预算（200ms）收口，实际 {elapsed:?}"
    );
    assert_device_received_no_unlock_motion_or_gcode(&serial_dev.lines(), "串口轮询超时");
}

/// 串口急停拿不到打开锁时的有界轮询，另外两条出口：
/// 1) 轮询期间持锁方登记了在途句柄 → 借它写 0x18，不双开串口；
/// 2) 轮询期间持锁方放锁且没留下句柄 → 急停自己拿锁打开一次串口写 0x18。
#[test]
fn serial_estop_polling_borrows_handle_registered_or_opens_after_lock_released() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    let estop_body = serde_json::json!({
        "action": "emergency_stop",
        "confirmed": true,
        "connection_mode": "serial",
        "port": "com7",
        "baudrate": 115200,
        "timeout": 2.0
    });
    let new_service = |device: laser_device::FakeGrbl, calls: Arc<AtomicUsize>| {
        Arc::new(new_service_with_transport(move |_spec| {
            calls.fetch_add(1, Ordering::AcqRel);
            Ok(Box::new(device.clone()) as Box<dyn laser_device::DeviceTransport>)
        }))
    };

    // 1) 持锁方在急停进入轮询后 80ms 登记句柄且一直不放锁：急停借这个句柄写 0x18，工厂不被调用
    let factory_calls = Arc::new(AtomicUsize::new(0));
    let unused_dev = laser_device::FakeGrbl::new(Vec::<String>::new());
    let service = new_service(unused_dev.clone(), factory_calls.clone());
    let holder_dev = laser_device::FakeGrbl::new(Vec::<String>::new());
    let finished = SyncGate::default();
    let (locked_tx, locked_rx) = mpsc::channel();
    let holder = {
        let service = service.clone();
        let holder_dev = holder_dev.clone();
        let finished = finished.clone();
        std::thread::spawn(move || {
            let mutex = crate::jobs::target_open_mutex(&service.target_open_locks, "COM7@115200");
            let _open = mutex.lock().unwrap();
            locked_tx.send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while crate::jobs::current_target_estop_epoch(
                &service.target_estop_epochs,
                "COM7@115200",
            ) == 0
            {
                assert!(Instant::now() < deadline, "等待串口急停进入轮询超时");
                std::thread::yield_now();
            }
            // 刻意保留：急停已进入串口轮询后保持 80ms，验证有界轮询真实等待（elapsed >= 60ms）
            std::thread::sleep(Duration::from_millis(80));
            let held: Arc<dyn laser_device::DeviceTransport> = Arc::new(holder_dev);
            let _registered = crate::jobs::register_short_io_target(
                &service.short_io_targets,
                "COM7@115200",
                held,
            );
            finished.wait();
        })
    };
    locked_rx.recv().unwrap();
    let t0 = Instant::now();
    let res = post_json(&service, "/api/safe-action", &estop_body);
    let elapsed = t0.elapsed();
    finished.signal();
    holder.join().unwrap();
    assert_eq!(res["success"], true, "{res}");
    assert!(
        elapsed >= Duration::from_millis(60),
        "必须在轮询中等到持锁方登记句柄，实际 {elapsed:?}"
    );
    assert_eq!(
        holder_dev.realtime(),
        vec![0x18],
        "0x18 必须写在持锁方登记的句柄上"
    );
    assert_eq!(factory_calls.load(Ordering::Acquire), 0, "串口不得双开");
    assert!(unused_dev.realtime().is_empty());
    assert_device_received_no_unlock_motion_or_gcode(&holder_dev.lines(), "轮询借用登记句柄");

    // 2) 持锁方在急停进入轮询后 80ms 放锁、没登记句柄：急停拿到锁后自己打开一次串口写 0x18
    let factory_calls = Arc::new(AtomicUsize::new(0));
    let own_dev = laser_device::FakeGrbl::new(Vec::<String>::new());
    let service = new_service(own_dev.clone(), factory_calls.clone());
    let (locked_tx, locked_rx) = mpsc::channel();
    let holder = {
        let service = service.clone();
        std::thread::spawn(move || {
            let mutex = crate::jobs::target_open_mutex(&service.target_open_locks, "COM7@115200");
            let _open = mutex.lock().unwrap();
            locked_tx.send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while crate::jobs::current_target_estop_epoch(
                &service.target_estop_epochs,
                "COM7@115200",
            ) == 0
            {
                assert!(Instant::now() < deadline, "等待串口急停进入轮询超时");
                std::thread::yield_now();
            }
            // 刻意保留：急停已进入串口轮询后保持 80ms 再放锁，验证持锁期间不得抢先开串口（elapsed >= 60ms）
            std::thread::sleep(Duration::from_millis(80));
        })
    };
    locked_rx.recv().unwrap();
    let t0 = Instant::now();
    let res = post_json(&service, "/api/safe-action", &estop_body);
    let elapsed = t0.elapsed();
    holder.join().unwrap();
    assert_eq!(res["success"], true, "{res}");
    assert!(
        elapsed >= Duration::from_millis(60),
        "持锁期间不得抢先打开串口，实际 {elapsed:?}"
    );
    assert_eq!(
        factory_calls.load(Ordering::Acquire),
        1,
        "放锁后只打开一次串口"
    );
    assert_eq!(own_dev.realtime(), vec![0x18]);
    assert_device_received_no_unlock_motion_or_gcode(&own_dev.lines(), "放锁后自行打开");
}

#[test]
fn case_alias_targets_share_estop_epoch_open_lock_and_active_lookup() {
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    // 1) 网络主机名大小写与缺省端口别名：`MyLaser.Local`（port 23）慢建连，急停传 `mylaser.local`（省略端口）
    let temp = tempfile::tempdir().unwrap();
    let gcode_text = "G21\nG90\nM4 S500\nG1 X8 Y8 F1200\nM5 S0\nM2\n";
    std::fs::write(temp.path().join("alias_epoch.gcode"), gcode_text).unwrap();
    let gcode_sha = hex::encode(Sha256::digest(gcode_text.as_bytes()));

    let holder_dev = laser_device::FakeGrbl::new(
        [
            "$10=3",
            "$30=1000",
            "$32=1",
            "ok",
            "error:3",
            "<Idle|MPos:0,0,0|Bf:15,128>",
            "ok",
            "ok",
        ]
        .map(str::to_owned),
    );
    let estop_dev = laser_device::FakeGrbl::new(Vec::<String>::new());
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let slot: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<ApiService>>> =
        std::sync::Arc::new(std::sync::OnceLock::new());
    let slot_bg = slot.clone();
    let holder_bg = holder_dev.clone();
    let estop_bg = estop_dev.clone();
    let calls_bg = calls.clone();
    let connect_entered = SyncGate::default();
    let connect_entered_bg = connect_entered.clone();
    let connect_release = SyncGate::default();
    let connect_release_bg = connect_release.clone();

    let service = std::sync::Arc::new(new_service_with_preview_transport(
        temp.path(),
        move |_spec| {
            let idx = calls_bg.fetch_add(1, Ordering::AcqRel);
            if idx == 0 {
                let svc = slot_bg.get().expect("svc");
                svc.launching_workflows
                    .lock()
                    .unwrap()
                    .active_targets
                    .clear();
                connect_entered_bg.signal();
                connect_release_bg.wait();
                Ok(Box::new(holder_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
            } else {
                Ok(Box::new(estop_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
            }
        },
    ));
    let _ = slot.set(service.clone());

    service.workflows.lock().unwrap().insert(
        "wf-case-alias".into(),
        serde_json::json!({
            "workflow_id": "wf-case-alias",
            "status": "preview_ready",
            "material": "椴木",
            "thickness_mm": 3.0,
            "artifacts": {
                "gcode_file": "alias_epoch.gcode",
                "gcode_sha256": gcode_sha
            },
            "confirmation_snapshot": {
                "gcode_file": "alias_epoch.gcode",
                "gcode_sha256": gcode_sha
            }
        }),
    );

    let svc_send = service.clone();
    let send_handle = std::thread::spawn(move || {
        post_json(
            &svc_send,
            "/api/workflow",
            &serde_json::json!({
                "action": "confirm_send",
                "workflow_id": "wf-case-alias",
                "confirmed": true,
                "connection_mode": "network",
                "network_host": "MyLaser.Local",
                "network_telnet_port": 23
            }),
        )
    });
    connect_entered.wait();

    let estop_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "network",
            "host": "mylaser.local"
        }),
    );
    assert_eq!(estop_res["success"], true, "{estop_res}");
    connect_release.signal();
    let send_res = send_handle.join().unwrap();
    assert_eq!(send_res["success"], false, "{send_res}");
    assert_eq!(send_res["detail"]["error_code"], "workflow_cancelled");
    assert_device_received_no_unlock_motion_or_gcode(
        &holder_dev.lines(),
        "大小写别名 MyLaser.Local vs mylaser.local",
    );

    // 2) Windows 串口大小写与前缀别名：活动表登记 `\\.\com8@115200`，急停传 `COM8` 必须直接命中现成活动句柄而不新开串口
    let serial_active_dev = std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
    let serial_cancel = laser_device::CancellationToken::default();
    service.active_jobs.lock().unwrap().insert(
        "wf-serial-alias".into(),
        std::sync::Arc::new(ActiveJob {
            workflow_id: "wf-serial-alias".into(),
            mode: "serial",
            target: r"\\.\com8@115200".into(),
            cancel: serial_cancel.clone(),
            progress: Default::default(),
            transport: serial_active_dev.clone(),
            started_at: Instant::now(),
            spec: Some(laser_device::ConnectionSpec::Serial {
                port: "COM8".into(),
                baud_rate: 115_200,
            }),
        }),
    );
    let calls_before = calls.load(Ordering::Acquire);
    let serial_estop = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "serial",
            "port": "com8",
            "baudrate": 115200
        }),
    );
    assert_eq!(serial_estop["success"], true, "{serial_estop}");
    assert_eq!(
        calls.load(Ordering::Acquire),
        calls_before,
        "串口别名命中活动任务时不得新开连接"
    );
    assert!(serial_cancel.is_cancelled());
    assert_eq!(serial_active_dev.realtime(), vec![0x18]);
    assert_device_received_no_unlock_motion_or_gcode(
        &serial_active_dev.lines(),
        "串口大小写别名活动任务急停",
    );
}

#[test]
fn registered_job_estop_latch_appends_followup_0x18_and_blocks_post_reset_lines() {
    use laser_device::DeviceTransport as _;
    use std::time::{Duration, Instant};

    let service = new_test_service();
    let active_dev = std::sync::Arc::new(laser_device::FakeGrbl::new(["ok"].map(str::to_owned)));
    active_dev.set_backpressure(Duration::from_millis(200));
    let cancel = laser_device::CancellationToken::default();
    service.active_jobs.lock().unwrap().insert(
        "wf-racing-writer".into(),
        std::sync::Arc::new(ActiveJob {
            workflow_id: "wf-racing-writer".into(),
            mode: "network",
            target: "127.0.0.1:2458".into(),
            cancel: cancel.clone(),
            progress: Default::default(),
            transport: active_dev.clone(),
            started_at: Instant::now(),
            spec: Some(laser_device::ConnectionSpec::Tcp {
                host: "127.0.0.1".into(),
                port: 2458,
            }),
        }),
    );

    // 模拟已登记持锁方刚刚通过 cancel 检查并开始向传输写入 `$X`，同时并发急停到达
    let writer_dev = active_dev.clone();
    let start_barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let start_barrier_bg = start_barrier.clone();
    let writer = std::thread::spawn(move || {
        start_barrier_bg.wait();
        writer_dev.write_line("$X")
    });
    start_barrier.wait();
    // 刻意保留：给写线程穿过 estop_latch.check_before_write() 进入 200ms 背压写入的窗口
    std::thread::sleep(Duration::from_millis(30));

    let t0 = Instant::now();
    let estop_res = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": 2458
        }),
    );
    assert_eq!(estop_res["success"], true, "{estop_res}");
    let (_, written) = active_dev.realtime_events()[0];
    assert!(
        written.duration_since(t0) < Duration::from_millis(55),
        "急停不得等待正在背压的顺序写锁"
    );
    writer.join().unwrap().expect("in-flight $X completes");

    // 锁存生效后任何后续运动/出光行均被底层传输直接拒绝
    assert!(active_dev.write_line("G1 X20 Y20 F1200").is_err());
    assert_eq!(
        active_dev.wire_events(),
        vec![
            laser_device::FakeWireEvent::Realtime(0x18),
            laser_device::FakeWireEvent::Line("$X".into()),
            laser_device::FakeWireEvent::Realtime(0x18),
        ],
        "竞态漏过的 $X 后必须立即跟上补发的 0x18，绝不让控制器停留在复位后已解锁态"
    );
}

#[test]
fn uncertain_job_id_estop_reconnect_eof_appends_physical_estop_warning_and_voice_revoke_never_blocks_0x18()
 {
    use std::time::Instant;

    // 1) R3-5：按待确认任务 job_id 急停时重开短连接遇到对端关闭（EOF），回复必须追加“连接被设备关闭，0x18 可能未送达，请按实体急停”
    {
        let eof_dev = laser_device::FakeGrbl::new(Vec::<String>::new());
        let eof_bg = eof_dev.clone();
        let service = new_service_with_transport(move |_spec| {
            Ok(Box::new(eof_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
        });

        let spec = laser_device::ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 2459,
        };
        let old_active = ActiveJob {
            workflow_id: "wf-uncertain-reconnect-eof".into(),
            mode: "network",
            target: spec.canonical_target_key(),
            cancel: laser_device::CancellationToken::default(),
            progress: Default::default(),
            transport: std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new())),
            started_at: Instant::now(),
            spec: Some(spec),
        };
        let u_job = UncertainJob::from_active(&old_active, old_active.spec.clone());
        let _ = u_job.release_handle();
        service
            .uncertain_jobs
            .lock()
            .unwrap()
            .insert("wf-uncertain-reconnect-eof".into(), u_job);

        let estop = post_json(
            &service,
            "/api/safe-action",
            &serde_json::json!({
                "action": "emergency_stop",
                "confirmed": true,
                "job_id": "wf-uncertain-reconnect-eof"
            }),
        );
        assert_eq!(estop["success"], true, "{estop}");
        assert_eq!(estop["detail"].as_str(), Some("post_reset_banner=eof"));
        assert_eq!(
            eof_dev.realtime(),
            vec![0x18, 0x18],
            "对方断开后同一次按下只重连再写一次"
        );
        assert!(
            estop["result"]
                .as_str()
                .unwrap_or("")
                .contains("连接被设备关闭，0x18 可能未送达，请按实体急停"),
            "按待确认 job_id 急停遇到对端关闭时必须追加实体急停警告: {estop}"
        );
    }

    // 2) R3-8：语音会话在通过入口校验后、打开连接与写出字节之间被撤销（permit 变 false）时，
    //    `emergency_stop` 绝不能被语音许可阻止写出 0x18；而 `unlock` 等顺序动作在连接期间许可失效必须被拦截！
    {
        let db = std::sync::Arc::new(std::sync::Mutex::new(
            laser_runtime::RuntimeDb::open_memory().unwrap(),
        ));
        let estop_voice_dev = laser_device::FakeGrbl::new(Vec::<String>::new());
        let unlock_voice_dev = laser_device::FakeGrbl::new(["ok"].map(str::to_owned));
        let slot: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<ApiService>>> =
            std::sync::Arc::new(std::sync::OnceLock::new());
        let slot_bg = slot.clone();
        let estop_bg = estop_voice_dev.clone();
        let unlock_bg = unlock_voice_dev.clone();

        let service = std::sync::Arc::new(
            new_service_with_transport(move |spec| {
                let svc = slot_bg.get().expect("svc");
                if spec.canonical_target_key() == "127.0.0.1:2460" {
                    let _ = svc.set_voice_device_status(
                        "voice-estop-dev",
                        laser_runtime::VOICE_DEVICE_REVOKED,
                        10.0,
                    );
                    Ok(Box::new(estop_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
                } else {
                    let _ = svc.set_voice_device_status(
                        "voice-unlock-dev",
                        laser_runtime::VOICE_DEVICE_REVOKED,
                        10.0,
                    );
                    Ok(Box::new(unlock_bg.clone()) as Box<dyn laser_device::DeviceTransport>)
                }
            })
            .with_runtime_db(db.clone()),
        );
        let _ = slot.set(service.clone());

        for (dev_id, sess_id) in [
            ("voice-estop-dev", "sess-estop"),
            ("voice-unlock-dev", "sess-unlock"),
        ] {
            db.lock()
                .unwrap()
                .voice_device_seen(dev_id, "client", "", "", "", 1.0)
                .unwrap();
            service
                .set_voice_device_status(dev_id, laser_runtime::VOICE_DEVICE_ALLOWED, 2.0)
                .unwrap();
            service
                .register_voice_session(dev_id, "client", sess_id)
                .unwrap();
        }

        let voice_estop_res = service.handle_safe_action(
            &laser_contracts::LaserSafeActionArgs {
                action: "emergency_stop".into(),
                confirmed: Some(true),
                connection_mode: Some("network".into()),
                host: Some("127.0.0.1".into()),
                telnet_port: Some(2460),
                ..Default::default()
            },
            &laser_contracts::CallerContext::Voice {
                device_id: "voice-estop-dev".into(),
                session_id: "sess-estop".into(),
            },
        );
        assert!(
            voice_estop_res.success,
            "建连期间语音许可变 false 绝不能阻止 emergency_stop 写 0x18: {voice_estop_res:?}"
        );
        assert_eq!(estop_voice_dev.realtime(), vec![0x18]);

        let voice_unlock_res = service.handle_safe_action(
            &laser_contracts::LaserSafeActionArgs {
                action: "unlock".into(),
                confirmed: Some(true),
                connection_mode: Some("network".into()),
                host: Some("127.0.0.1".into()),
                telnet_port: Some(2461),
                ..Default::default()
            },
            &laser_contracts::CallerContext::Voice {
                device_id: "voice-unlock-dev".into(),
                session_id: "sess-unlock".into(),
            },
        );
        assert!(
            !voice_unlock_res.success,
            "建连期间语音许可失效仍必须阻止 unlock 下发 $X: {voice_unlock_res:?}"
        );
        assert_device_received_no_unlock_motion_or_gcode(
            &unlock_voice_dev.lines(),
            "建连期间语音许可失效的 unlock",
        );
    }
}

#[test]
fn blocked_sequential_writer_on_first_machine_never_delays_second_machine_0x18_in_abort_all() {
    use laser_device::DeviceTransport as _;
    use std::time::{Duration, Instant};

    let service = new_test_service();
    let m1_dev = std::sync::Arc::new(laser_device::FakeGrbl::new(["ok", "ok"].map(str::to_owned)));
    let m2_dev = std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));

    // 先完成一行顺序写推进 seq_completed，再开启 450 ms 背压长时间占用第 1 台机器的顺序写入锁
    m1_dev.write_line("G0 X0 Y0").expect("initial line");
    m1_dev.set_backpressure(Duration::from_millis(450));
    let m1_writer = m1_dev.clone();
    let start_barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let start_barrier_bg = start_barrier.clone();
    let writer_handle = std::thread::spawn(move || {
        start_barrier_bg.wait();
        m1_writer.write_line("G1 X10 Y10 F1200")
    });
    start_barrier.wait();
    // 刻意保留：给写线程穿过 estop_latch.check_before_write() 进入 450ms 背压写入的窗口
    std::thread::sleep(Duration::from_millis(30));

    service.active_jobs.lock().unwrap().insert(
        "wf-m1-blocked-writer".into(),
        std::sync::Arc::new(ActiveJob {
            workflow_id: "wf-m1-blocked-writer".into(),
            mode: "network",
            target: "127.0.0.1:2471".into(),
            cancel: laser_device::CancellationToken::default(),
            progress: Default::default(),
            transport: m1_dev.clone(),
            started_at: Instant::now(),
            spec: Some(laser_device::ConnectionSpec::Tcp {
                host: "127.0.0.1".into(),
                port: 2471,
            }),
        }),
    );
    service.active_jobs.lock().unwrap().insert(
        "wf-m2-waiting-estop".into(),
        std::sync::Arc::new(ActiveJob {
            workflow_id: "wf-m2-waiting-estop".into(),
            mode: "network",
            target: "127.0.0.1:2472".into(),
            cancel: laser_device::CancellationToken::default(),
            progress: Default::default(),
            transport: m2_dev.clone(),
            started_at: Instant::now(),
            spec: Some(laser_device::ConnectionSpec::Tcp {
                host: "127.0.0.1".into(),
                port: 2472,
            }),
        }),
    );

    // 用 cancel_and_estop_active_for_target 与逐台 send_emergency_stop_transport 验证第 1 台 450ms 背压绝不阻塞第 2 台收到 0x18
    let t0 = Instant::now();
    crate::jobs::cancel_and_estop_active_for_target(
        &service.active_jobs,
        &service.launching_workflows,
        "127.0.0.1:2471",
    );
    let m1_estop_elapsed = t0.elapsed();
    assert!(
        m1_estop_elapsed < Duration::from_millis(15),
        "第 1 台机器顺序写入锁被 450ms 背压占用时急停必须在 ~10ms 内返回，实际 {m1_estop_elapsed:?}"
    );
    crate::jobs::cancel_and_estop_active_for_target(
        &service.active_jobs,
        &service.launching_workflows,
        "127.0.0.1:2472",
    );
    let m2_events = m2_dev.realtime_events();
    assert_eq!(m2_events.len(), 1);
    assert_eq!(m2_events[0].0, 0x18);
    assert!(
        m2_events[0].1.duration_since(t0) < Duration::from_millis(15),
        "第 2 台机器的 0x18 不得排在第 1 台机器的 450ms 顺序写背压后面，实际 {:?}",
        m2_events[0].1.duration_since(t0)
    );

    // 第 1 台机器在途背压写完后，仍由 after_write_under_lock 自动补发第二个 0x18
    writer_handle
        .join()
        .unwrap()
        .expect("in-flight write finishes");
    assert_eq!(
        m1_dev.wire_events(),
        vec![
            laser_device::FakeWireEvent::Line("G0 X0 Y0".into()),
            laser_device::FakeWireEvent::Realtime(0x18),
            laser_device::FakeWireEvent::Line("G1 X10 Y10 F1200".into()),
            laser_device::FakeWireEvent::Realtime(0x18),
        ]
    );
}

#[test]
fn estop_only_takes_idle_persistent_session_when_target_open_mutex_is_acquired() {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    struct LiveBystanderTransport {
        inner: laser_device::FakeGrbl,
        estop_at: Mutex<Option<Instant>>,
        banner_emitted: std::sync::atomic::AtomicBool,
        status_pending: std::sync::atomic::AtomicBool,
    }
    impl laser_device::DeviceTransport for LiveBystanderTransport {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.inner.write_line(line)
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            match cmd {
                laser_device::RealtimeCommand::EmergencyStop => {
                    *self.estop_at.lock().unwrap() = Some(Instant::now());
                }
                laser_device::RealtimeCommand::StatusQuery => {
                    self.status_pending
                        .store(true, std::sync::atomic::Ordering::Release);
                }
                _ => {}
            }
            self.inner.write_realtime(cmd)
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            self.read_line_timeout(Duration::from_millis(20))
        }
        fn read_line_timeout(&self, timeout: Duration) -> Result<Option<String>, String> {
            if self
                .status_pending
                .swap(false, std::sync::atomic::Ordering::AcqRel)
            {
                return Ok(Some("<Alarm|MPos:0.000,0.000,0.000|FS:0,0>".to_owned()));
            }
            if let Some(at) = *self.estop_at.lock().unwrap()
                && at.elapsed() >= Duration::from_millis(105)
                && !self
                    .banner_emitted
                    .swap(true, std::sync::atomic::Ordering::AcqRel)
            {
                return Ok(Some("Grbl 3.7 [FluidNC v3.7.17 '$' for help]".to_owned()));
            }
            // 刻意保留：模拟单次 15ms 读轮询步长，等待满 POST_RESET_MIN_HOLD (100ms) 后再吐出复位横幅
            std::thread::sleep(timeout.min(Duration::from_millis(15)));
            Err("timeout".into())
        }
        fn is_estop_latched(&self) -> bool {
            self.inner.is_estop_latched()
        }
    }

    // 第 1 段持锁时急停会走网络回退分支真实建连：用本机临时端口当假控制器，不碰任何真实设备端口
    let fake_controller = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    fake_controller.set_nonblocking(true).unwrap();
    let fake_port = fake_controller.local_addr().unwrap().port();
    let spec = laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: fake_port,
    };
    let fake_inner = laser_device::FakeGrbl::new(Vec::<String>::new());
    let persistent_raw: Arc<dyn laser_device::DeviceTransport> = Arc::new(LiveBystanderTransport {
        inner: fake_inner.clone(),
        estop_at: Mutex::new(None),
        banner_emitted: std::sync::atomic::AtomicBool::new(false),
        status_pending: std::sync::atomic::AtomicBool::new(false),
    });
    let service = new_test_service();
    service.set_laser_connected_spec(&spec);
    service.store_persistent_session(crate::service::PersistentTargetSession {
        target_key: crate::machine_profiles::connection_target_key(&spec),
        canonical_target: spec.canonical_target_key(),
        raw_transport: persistent_raw.clone(),
        deferred_handshake: false,
    });

    // 1) 当另一线程正持有 target_open_mutex 时，急停不得无锁抢走 persistent_session（防与建连/借用线程竞争）
    {
        let open_mutex =
            crate::jobs::target_open_mutex(&service.target_open_locks, &spec.describe());
        let _held_guard = open_mutex.lock().unwrap();
        let _ = post_json(
            &service,
            "/api/safe-action",
            &serde_json::json!({
                "action": "emergency_stop",
                "confirmed": true,
                "connection_mode": "network",
                "host": "127.0.0.1",
                "telnet_port": fake_port,
                "timeout": 0.15
            }),
        );
        assert!(
            service.has_persistent_session(),
            "target_open_mutex 被占用期间，急停不得越锁直接取走 persistent_session"
        );
        assert!(fake_inner.realtime().is_empty());
        // 回退分支另开的连接确实把 0x18 送到了控制器
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut stream = loop {
            match fake_controller.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("急停网络回退分支没有连上假控制器: {e}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let mut received = Vec::new();
        let mut buf = [0u8; 64];
        while let Ok(n) = std::io::Read::read(&mut stream, &mut buf) {
            if n == 0 {
                break;
            }
            received.extend_from_slice(&buf[..n]);
            if received.contains(&0x18) {
                break;
            }
        }
        assert!(
            received.contains(&0x18),
            "回退连接必须写出 0x18，实际收到 {received:?}"
        );
    }

    // 2) 当 target_open_mutex 空闲时，急停在持锁保护下独占取出 persistent_session 发送 0x18，且不永久锁存顺序写端并归还长连接
    let estop_idle = post_json(
        &service,
        "/api/safe-action",
        &serde_json::json!({
            "action": "emergency_stop",
            "confirmed": true,
            "connection_mode": "network",
            "host": "127.0.0.1",
            "telnet_port": fake_port
        }),
    );
    assert_eq!(estop_idle["success"], true, "{estop_idle}");
    assert_eq!(fake_inner.realtime(), vec![0x18, b'?']);
    assert!(
        !laser_device::DeviceTransport::is_estop_latched(persistent_raw.as_ref()),
        "空闲旁观长连接急停只发裸 0x18，不锁存顺序写端"
    );
    assert!(
        service.has_persistent_session(),
        "空闲长连接完成急停横幅确认与实时状态刷新后应归还 persistent_session"
    );
}

#[test]
fn dry_run_breakpoint_cannot_resume_after_dry_run_disabled_but_resumes_in_dry_run_with_s0() {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    struct HoldLnDryRunGrbl {
        responses: Mutex<VecDeque<String>>,
        written: Arc<Mutex<Vec<String>>>,
        hold_at_numbered_line: Option<usize>,
        gate_reached: Arc<AtomicBool>,
        held_seen: AtomicBool,
        is_resume: bool,
    }

    impl laser_device::DeviceTransport for HoldLnDryRunGrbl {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.written.lock().unwrap().push(line.to_owned());
            let mut responses = self.responses.lock().unwrap();
            if line == "$$" {
                responses.extend(
                    ["$10=3", "$30=1000", "$32=1", "$130=200", "$131=200", "ok"].map(str::to_owned),
                );
            } else if line == "$CD" {
                responses.extend(["use_line_numbers: true", "ok"].map(str::to_owned));
            } else if line == "$X" {
                responses.push_back("ok".into());
            } else if let Some(hold_line) = self.hold_at_numbered_line
                && line.starts_with(&format!("N{hold_line} "))
            {
                // 收到第 hold_line 行时返回 ok，但后续在 G4 P0 / 下一行前挂起等待 cancel，模拟中途停机
                responses.push_back("ok".into());
                self.gate_reached.store(true, Ordering::Release);
            } else if self.hold_at_numbered_line.is_some()
                && self.gate_reached.load(Ordering::Acquire)
            {
                // 保持在途等待取消，不提前回 ok
            } else {
                responses.push_back("ok".into());
            }
            Ok(())
        }

        fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
            let mut responses = self.responses.lock().unwrap();
            match command {
                laser_device::RealtimeCommand::FeedHold => {
                    self.held_seen.store(true, Ordering::Release);
                }
                laser_device::RealtimeCommand::EmergencyStop => {
                    self.held_seen.store(false, Ordering::Release);
                    responses.push_back("Grbl 1.1h ['$' for help]".into());
                }
                laser_device::RealtimeCommand::StatusQuery => {
                    if self.held_seen.load(Ordering::Acquire) {
                        let ln = self.hold_at_numbered_line.unwrap_or(3);
                        responses.push_back(format!("<Hold:0|MPos:5.000,5.000,0.000|Ln:{ln}>"));
                    } else if self.is_resume
                        && self.written.lock().unwrap().iter().all(|l| l != "$X")
                    {
                        responses.push_back("<Alarm|MPos:5.000,5.000,0.000>".into());
                    } else {
                        responses.push_back("<Idle|MPos:0.000,0.000,0.000>".into());
                    }
                }
                _ => {}
            }
            Ok(())
        }

        fn read_line(&self) -> Result<Option<String>, String> {
            let mut responses = self.responses.lock().unwrap();
            if let Some(line) = responses.pop_front() {
                return Ok(Some(line));
            }
            drop(responses);
            // 刻意保留：模拟空队列下 5ms 单次读超时
            std::thread::sleep(Duration::from_millis(5));
            Err("timeout".into())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let gcode_content = "G21\nG90\nM4 S0\nG1 X10 Y0 F1200 S800\nG1 X10 Y10 F1200 S800\nM5 S0\n";
    let gcode_path = gen_dir.join("dry_run_resume.gcode");
    std::fs::write(&gcode_path, gcode_content).unwrap();
    let expected_sha = hex::encode(sha2::Sha256::digest(gcode_content.as_bytes()));

    let connect_count = Arc::new(AtomicUsize::new(0));
    let all_written: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(Vec::new()));
    let next_hold_line: Arc<Mutex<Option<usize>>> = Arc::new(Mutex::new(Some(4)));
    let next_gate_reached: Arc<Mutex<Arc<AtomicBool>>> =
        Arc::new(Mutex::new(Arc::new(AtomicBool::new(false))));
    let next_is_resume = Arc::new(AtomicBool::new(false));

    let factory_connects = connect_count.clone();
    let factory_written = all_written.clone();
    let factory_hold = next_hold_line.clone();
    let factory_gate = next_gate_reached.clone();
    let factory_resume = next_is_resume.clone();

    let service = new_service_in_dir(&gen_dir)
        .with_runtime_path(temp.path().to_path_buf())
        .with_transport_factory(Arc::new(move |_| {
            factory_connects.fetch_add(1, Ordering::AcqRel);
            let written = Arc::new(Mutex::new(Vec::new()));
            factory_written.lock().unwrap().push(Vec::new());
            let slot_idx = factory_written.lock().unwrap().len() - 1;
            let written_sink = factory_written.clone();

            struct MirrorTransport {
                inner: HoldLnDryRunGrbl,
                written: Arc<Mutex<Vec<String>>>,
                sink: Arc<Mutex<Vec<Vec<String>>>>,
                slot_idx: usize,
            }
            impl laser_device::DeviceTransport for MirrorTransport {
                fn write_line(&self, line: &str) -> Result<(), String> {
                    let res = self.inner.write_line(line);
                    let snap = self.written.lock().unwrap().clone();
                    self.sink.lock().unwrap()[self.slot_idx] = snap;
                    res
                }
                fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
                    self.inner.write_realtime(cmd)
                }
                fn read_line(&self) -> Result<Option<String>, String> {
                    self.inner.read_line()
                }
            }

            let inner = HoldLnDryRunGrbl {
                responses: Mutex::new(VecDeque::new()),
                written: written.clone(),
                hold_at_numbered_line: *factory_hold.lock().unwrap(),
                gate_reached: factory_gate.lock().unwrap().clone(),
                held_seen: AtomicBool::new(false),
                is_resume: factory_resume.load(Ordering::Acquire),
            };
            Ok(Box::new(MirrorTransport {
                inner,
                written,
                sink: written_sink,
                slot_idx,
            }))
        }));

    // 先标记已连接以允许通过 /api/settings 打开空跑开关
    service.set_laser_connected_spec(&laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 23,
    });

    let make_preview_workflow = |wf_id: &str| {
        service.workflows.lock().unwrap().insert(
            wf_id.into(),
            serde_json::json!({
                "workflow_id": wf_id,
                "status": "preview_ready",
                "artifacts": {
                    "gcode_file": "dry_run_resume.gcode",
                    "gcode_sha256": expected_sha,
                },
                "confirmation_snapshot": {
                    "gcode_file": "dry_run_resume.gcode",
                    "gcode_sha256": expected_sha,
                }
            }),
        );
    };

    // ===== 场景 1：空跑发送 -> 取消记断点 -> 关闭空跑 -> 对外 can_resume=false 且 resume 被拒且未写出任何行 =====
    let dry_on = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": true, "dry_run_max_feed_mm_min": 2000}),
    );
    assert_eq!(dry_on["success"], true, "{dry_on}");

    let wf1 = "wf-dry-run-cancel-blocked";
    make_preview_workflow(wf1);
    let gate1 = Arc::new(AtomicBool::new(false));
    *next_hold_line.lock().unwrap() = Some(4);
    *next_gate_reached.lock().unwrap() = gate1.clone();
    next_is_resume.store(false, Ordering::Release);

    let send1 = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf1,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(send1["success"], true, "{send1}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !gate1.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(gate1.load(Ordering::Acquire), "空跑发送未到达第 4 行");

    let cancel1 = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "cancel", "workflow_id": wf1}),
    );
    assert_eq!(cancel1["success"], true, "{cancel1}");
    let terminal1 = wait_for_status(&service, wf1, "cancelled");
    assert_eq!(
        terminal1["result"]["send_result"]["dry_run"], true,
        "{terminal1}"
    );
    assert_eq!(
        terminal1["result"]["send_result"]["can_resume"], true,
        "{terminal1}"
    );
    assert_eq!(
        terminal1["result"]["send_result"]["resumable_from_line"], 3,
        "{terminal1}"
    );

    // 关闭空跑后：查询状态与列表必须将 can_resume 置 false 并附带阻断提示；发起 resume 必须被拒且不建连/不写任何行
    let dry_off = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": false}),
    );
    assert_eq!(dry_off["success"], true, "{dry_off}");

    let status_after_off = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": wf1}),
    );
    assert_eq!(
        status_after_off["result"]["send_result"]["dry_run"], true,
        "{status_after_off}"
    );
    assert_eq!(
        status_after_off["result"]["send_result"]["can_resume"], false,
        "关空跑后对外状态 can_resume 必须为 false: {status_after_off}"
    );
    assert_eq!(
        status_after_off["result"]["send_result"]["resume_blocked_code"],
        "resume_from_dry_run_blocked",
        "{status_after_off}"
    );
    assert!(
        status_after_off["result"]["send_result"]["resume_blocked_reason"]
            .as_str()
            .unwrap_or("")
            .contains("这个断点是空跑时记的，请从头重新发送"),
        "{status_after_off}"
    );

    let recent_after_off = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
    );
    let recent_wf1 = recent_after_off["result"]["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["workflow_id"] == wf1)
        .unwrap();
    assert_eq!(
        recent_wf1["send_result"]["can_resume"], false,
        "{recent_after_off}"
    );
    assert!(
        !recent_after_off["result"]["speech"]
            .as_str()
            .unwrap_or("")
            .contains("可以从断点继续"),
        "关空跑后 recent 摘要不得宣称可从断点继续: {recent_after_off}"
    );

    let connects_before_blocked_resume = connect_count.load(Ordering::Acquire);
    let blocked_resume = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "resume",
            "workflow_id": wf1,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(
        blocked_resume["success"], false,
        "关空跑后续雕空跑断点必须被拒绝: {blocked_resume}"
    );
    assert_eq!(
        blocked_resume["detail"]["error_code"], "resume_from_dry_run_blocked",
        "{blocked_resume}"
    );
    assert!(
        blocked_resume["result"]
            .as_str()
            .unwrap_or("")
            .contains("这个断点是空跑时记的，请从头重新发送"),
        "{blocked_resume}"
    );
    assert_eq!(
        connect_count.load(Ordering::Acquire),
        connects_before_blocked_resume,
        "被拒绝的空跑断点续雕不得连接设备或写出任何行"
    );

    // ===== 场景 2：空跑保持开启时，续雕空跑断点允许继续，且下发全部为 S0（绝无 S800） =====
    let dry_on_again = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": true, "dry_run_max_feed_mm_min": 2000}),
    );
    assert_eq!(dry_on_again["success"], true, "{dry_on_again}");

    let wf2 = "wf-dry-run-resume-ok";
    make_preview_workflow(wf2);
    let gate2 = Arc::new(AtomicBool::new(false));
    *next_hold_line.lock().unwrap() = Some(4);
    *next_gate_reached.lock().unwrap() = gate2.clone();
    next_is_resume.store(false, Ordering::Release);

    let send2 = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf2,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(send2["success"], true, "{send2}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !gate2.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(gate2.load(Ordering::Acquire), "第二次空跑发送未到达第 4 行");
    let _ = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "cancel", "workflow_id": wf2}),
    );
    let terminal2 = wait_for_status(&service, wf2, "cancelled");
    assert_eq!(
        terminal2["result"]["send_result"]["dry_run"], true,
        "{terminal2}"
    );
    assert_eq!(
        terminal2["result"]["send_result"]["can_resume"], true,
        "{terminal2}"
    );

    *next_hold_line.lock().unwrap() = None;
    next_is_resume.store(true, Ordering::Release);
    let resume2 = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "resume",
            "workflow_id": wf2,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(
        resume2["success"], true,
        "空跑开着续雕空跑断点应允许: {resume2}"
    );
    let done2 = wait_for_status(&service, wf2, "completed");
    assert_eq!(done2["result"]["status"], "completed", "{done2}");
    assert_eq!(done2["result"]["send_result"]["dry_run"], true, "{done2}");

    let resumed_wire = all_written.lock().unwrap().last().unwrap().clone();
    assert!(
        resumed_wire.iter().any(|l| l.contains("X10")),
        "续雕应实际下发剩余刀路: {resumed_wire:?}"
    );
    assert!(
        resumed_wire
            .iter()
            .filter(|l| !l.starts_with('$'))
            .all(|l| !l.contains("S800")),
        "空跑续雕下发的所有行功率必须为 S0，不得包含 S800: {resumed_wire:?}"
    );
}

#[test]
fn require_dry_run_blocks_confirm_send_and_material_lab_send_when_dry_run_disabled() {
    use sha2::Digest;
    use std::sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::time::{Duration, Instant};

    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let gcode_content = "G21\nG90\nM4 S0\nG1 X10 Y0 F1200 S800\nM5 S0\n";
    let gcode_path = gen_dir.join("require_dry_run.gcode");
    std::fs::write(&gcode_path, gcode_content).unwrap();
    let expected_sha = hex::encode(sha2::Sha256::digest(gcode_content.as_bytes()));

    let connect_count = Arc::new(AtomicUsize::new(0));
    let disable_dry_run_on_open = Arc::new(AtomicBool::new(false));
    let service_slot: Arc<OnceLock<Arc<ApiService>>> = Arc::new(OnceLock::new());
    let fakes: Arc<Mutex<Vec<laser_device::FakeGrbl>>> = Arc::new(Mutex::new(Vec::new()));

    let factory_connects = connect_count.clone();
    let factory_disable = disable_dry_run_on_open.clone();
    let factory_service = service_slot.clone();
    let factory_fakes = fakes.clone();

    let service = Arc::new(
        new_service_in_dir(&gen_dir)
            .with_runtime_path(temp.path().to_path_buf())
            .with_transport_factory(Arc::new(move |_| {
                factory_connects.fetch_add(1, Ordering::AcqRel);
                if factory_disable.swap(false, Ordering::AcqRel)
                    && let Some(svc) = factory_service.get()
                {
                    // 模拟 TOCTOU：空跑在建连瞬间过期或被另一客户端关闭
                    let off = post_json(
                        svc,
                        "/api/settings",
                        &serde_json::json!({"laser_dry_run_enabled": false}),
                    );
                    assert_eq!(off["success"], true, "{off}");
                }
                struct RecordingFakeGrbl {
                    fake: laser_device::FakeGrbl,
                    responses: Mutex<std::collections::VecDeque<String>>,
                }
                impl laser_device::DeviceTransport for RecordingFakeGrbl {
                    fn write_line(&self, line: &str) -> Result<(), String> {
                        self.fake.write_line(line)?;
                        let mut q = self.responses.lock().unwrap();
                        if line == "$$" {
                            q.extend(["$30=1000", "$32=1", "ok"].map(str::to_owned));
                        } else {
                            q.push_back("ok".into());
                        }
                        Ok(())
                    }
                    fn write_realtime(
                        &self,
                        command: laser_device::RealtimeCommand,
                    ) -> Result<(), String> {
                        self.fake.write_realtime(command)?;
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
                    fn send_latched_emergency_stop(&self) -> Result<(), String> {
                        self.fake.send_latched_emergency_stop()
                    }
                }
                let fake = laser_device::FakeGrbl::new(Vec::<String>::new());
                factory_fakes.lock().unwrap().push(fake.clone());
                Ok(Box::new(RecordingFakeGrbl {
                    fake,
                    responses: Mutex::new(std::collections::VecDeque::new()),
                }))
            })),
    );
    let _ = service_slot.set(service.clone());
    service.set_laser_connected_spec(&laser_device::ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 23,
    });

    let make_workflow = |wf_id: &str| {
        service.workflows.lock().unwrap().insert(
            wf_id.into(),
            serde_json::json!({
                "workflow_id": wf_id,
                "status": "preview_ready",
                "artifacts": {
                    "gcode_file": "require_dry_run.gcode",
                    "gcode_sha256": expected_sha,
                },
                "confirmation_snapshot": {
                    "gcode_file": "require_dry_run.gcode",
                    "gcode_sha256": expected_sha,
                }
            }),
        );
    };
    let make_calibration = |cal_id: &str| {
        service.calibrations.lock().unwrap().insert(
            cal_id.into(),
            serde_json::json!({
                "calibration_id": cal_id,
                "status": "prepared",
                "material": "椴木",
                "thickness_mm": 3,
                "gcode_file": "require_dry_run.gcode",
                "gcode_sha256": expected_sha,
                "confirmation_snapshot": {
                    "gcode_file": "require_dry_run.gcode",
                    "gcode_sha256": expected_sha,
                }
            }),
        );
    };

    // 1. 空跑关闭时，confirm_send 带 require_dry_run=true 必须拒绝且不连接设备、不写任何行
    let wf_off = "wf-require-dry-off";
    make_workflow(wf_off);
    let res_wf_off = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_off,
            "confirmed": true,
            "require_dry_run": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(
        res_wf_off["success"], false,
        "空跑关闭时带 require_dry_run 必须拒发: {res_wf_off}"
    );
    assert_eq!(
        res_wf_off["detail"]["error_code"], "dry_run_required_but_disabled",
        "{res_wf_off}"
    );
    assert_eq!(
        connect_count.load(Ordering::Acquire),
        0,
        "空跑已关时不得建立设备连接"
    );
    assert!(
        fakes.lock().unwrap().is_empty(),
        "空跑已关时设备绝不能收到任何行"
    );

    // 2. 空跑关闭时，/api/material-lab/send 带 require_dry_run=true 必须拒绝且设备一行都没收到
    let cal_off = "cal-require-dry-off";
    make_calibration(cal_off);
    let res_cal_off = post_json(
        &service,
        "/api/material-lab/send",
        &serde_json::json!({
            "calibration_id": cal_off,
            "confirmed": true,
            "require_dry_run": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(
        res_cal_off["success"], false,
        "试刻空跑关闭时带 require_dry_run 必须拒发: {res_cal_off}"
    );
    assert_eq!(
        res_cal_off["detail"]["error_code"], "dry_run_required_but_disabled",
        "{res_cal_off}"
    );
    assert_eq!(
        connect_count.load(Ordering::Acquire),
        0,
        "试刻空跑已关时不得建立设备连接"
    );
    assert!(fakes.lock().unwrap().is_empty());

    // 3. TOCTOU：空跑本来开着，在建连瞬间被关掉 -> 建连后发第一行前核对拒绝，FakeGrbl 一行都没收到
    let dry_on = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": true, "dry_run_max_feed_mm_min": 2000}),
    );
    assert_eq!(dry_on["success"], true, "{dry_on}");
    let wf_toctou = "wf-require-dry-toctou";
    make_workflow(wf_toctou);
    disable_dry_run_on_open.store(true, Ordering::Release);
    let res_toctou = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_toctou,
            "confirmed": true,
            "require_dry_run": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(
        res_toctou["success"], false,
        "建连瞬间空跑关闭必须拒绝: {res_toctou}"
    );
    assert_eq!(
        res_toctou["detail"]["error_code"], "dry_run_required_but_disabled",
        "{res_toctou}"
    );
    let toctou_fake = fakes.lock().unwrap().last().cloned().expect("建连已发生");
    assert!(
        toctou_fake.lines().is_empty() && toctou_fake.realtime().is_empty(),
        "TOCTOU 拒绝后 FakeGrbl 不得收到任何一行或实时字节: lines={:?}, rt={:?}",
        toctou_fake.lines(),
        toctou_fake.realtime()
    );

    // 4. 空跑保持开启，confirm_send 与 /api/material-lab/send 带 require_dry_run=true 均以 S0 正常完成
    let dry_on2 = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": true, "dry_run_max_feed_mm_min": 2000}),
    );
    assert_eq!(dry_on2["success"], true, "{dry_on2}");
    let wf_ok = "wf-require-dry-ok";
    make_workflow(wf_ok);
    let res_wf_ok = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_ok,
            "confirmed": true,
            "require_dry_run": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(res_wf_ok["success"], true, "{res_wf_ok}");
    let done_wf = wait_for_status(&service, wf_ok, "completed");
    assert_eq!(done_wf["result"]["send_result"]["dry_run"], true);
    let wf_fake_lines = fakes.lock().unwrap().last().unwrap().lines();
    assert!(
        wf_fake_lines
            .iter()
            .filter(|l| !l.starts_with('$'))
            .all(|l| !l.contains("S800")),
        "空跑 confirm_send 下发给 FakeGrbl 的刀路不得含 S800: {wf_fake_lines:?}"
    );

    let cal_ok = "cal-require-dry-ok";
    make_calibration(cal_ok);
    let res_cal_ok = post_json(
        &service,
        "/api/material-lab/send",
        &serde_json::json!({
            "calibration_id": cal_ok,
            "confirmed": true,
            "require_dry_run": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(res_cal_ok["success"], true, "{res_cal_ok}");
    let start = Instant::now();
    let done_cal = loop {
        let st = post_json(
            &service,
            "/api/material-lab/status",
            &serde_json::json!({"calibration_id": cal_ok}),
        );
        if st["result"]["status"] == "completed" || start.elapsed() > Duration::from_secs(5) {
            break st;
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    assert_eq!(done_cal["result"]["status"], "completed", "{done_cal}");
    let cal_fake_lines = fakes.lock().unwrap().last().unwrap().lines();
    assert!(
        cal_fake_lines
            .iter()
            .filter(|l| !l.starts_with('$'))
            .all(|l| !l.contains("S800")),
        "空跑 material-lab/send 下发给 FakeGrbl 的刀路不得含 S800: {cal_fake_lines:?}"
    );

    // 5. 空跑关闭且不带 require_dry_run：行为与现在完全相同（正常出光完成）
    let dry_off_final = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({"laser_dry_run_enabled": false}),
    );
    assert_eq!(dry_off_final["success"], true, "{dry_off_final}");
    let wf_normal = "wf-normal-send";
    make_workflow(wf_normal);
    let res_normal = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_normal,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(res_normal["success"], true, "{res_normal}");
    let done_normal = wait_for_status(&service, wf_normal, "completed");
    assert_eq!(done_normal["result"]["status"], "completed");
    let normal_fake_lines = fakes.lock().unwrap().last().unwrap().lines();
    assert!(
        normal_fake_lines.iter().any(|l| l.contains("S800")),
        "不带 require_dry_run 的正常发送应保持原行为: {normal_fake_lines:?}"
    );
}
