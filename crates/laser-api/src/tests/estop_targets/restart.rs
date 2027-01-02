use super::*;
use laser_runtime::RuntimeDb;
use serde_json::json;
use std::collections::VecDeque;
use std::sync::Condvar;

type Db = Arc<Mutex<RuntimeDb>>;
fn disk() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = RuntimeDb::open(dir.path().join("test.db")).unwrap();
    (dir, Arc::new(Mutex::new(db)))
}
fn boot(db: &Db) -> (ApiService, Arc<Shop>) {
    let (s, devices) = shop();
    (
        Arc::into_inner(s).unwrap().with_runtime_db(db.clone()),
        devices,
    )
}
fn running(s: &ApiService, id: &str, target: &str, air: bool) -> (Arc<ActiveJob>, StopGuard) {
    let job = run_job_on(
        s,
        id,
        target,
        tcp(target),
        Arc::new(laser_device::FakeGrbl::new(["Grbl 1.1".to_string()])),
    );
    let mut guard = StopGuard::register(s, &job, &tcp(target));
    guard
        .begin(s, &[if air { "M8" } else { "G90" }.into()])
        .unwrap();
    guard.armed = false;
    (job, guard)
}
fn failed(s: &ApiService, target: &str, lost: bool) -> Arc<UncertainJob> {
    let (job, g) = running(s, "same", target, true);
    job.progress.uses_air_assist.store(true, Ordering::Release);
    job.progress.connection_lost.store(lost, Ordering::Release);
    let entry = UncertainJob::for_run(&job, Some(tcp(target)), false, false, g.run.clone());
    handoff(
        &s.active_jobs,
        &s.uncertain_jobs,
        &s.manual_air_off_alerts,
        entry.clone(),
    );
    entry
}
fn ack_without(s: &ApiService, id: &str) -> u16 {
    post(
        s,
        "/api/jobs/acknowledge-stop",
        json!({"job_id":id,"confirmed":true}),
    )
    .0
}

#[test]
fn killed_before_cleanup_restores_stop_and_air_only_on_demand() {
    for (id, air) in [
        ("wf-test", true),
        ("cal-test", false),
        ("framing-test", false),
        ("pointer-test", false),
        ("sd-test", true),
    ] {
        let (dir, db) = disk();
        let (s, _) = boot(&db);
        drop(running(&s, id, A, air));
        drop(s);
        drop(db);
        let db = Arc::new(Mutex::new(
            RuntimeDb::open(dir.path().join("test.db")).unwrap(),
        ));
        let (s, m) = boot(&db);
        let view = alerts(&s);
        let j = &view["jobs"][0];
        assert_eq!(j["job_id"], id);
        assert_eq!(j["recovered"], true);
        assert!(j["started_at"].as_u64().unwrap() > 0);
        assert_eq!(view["air_assist_manual_off_required"], air);
        assert_eq!(ack_without(&s, id), 409);
        s.abort_all_active_jobs().unwrap();
        assert!(m.dialed().is_empty());
        let fake = m.power_on(A);
        assert_eq!(press(&s).0, 200);
        assert_eq!(stops(&fake), 1);
        let token = alerts(&s)["jobs"][0]["confirm_token"].clone();
        drop(s);
        let (s, _) = boot(&db);
        assert_eq!(ack(&s, id, &token), 409);
        assert_eq!(ack(&s, id, &alerts(&s)["jobs"][0]["confirm_token"]), 200);
        assert!(db.lock().unwrap().unresolved_stops().unwrap().is_empty());
        assert_eq!(alerts(&boot(&db).0)["jobs"], json!([]));
    }
}

#[test]
fn same_workflow_two_machines_survive_and_confirm_separately() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    failed(&s, A, true);
    failed(&s, B, true);
    assert_eq!(alerts(&s)["jobs"].as_array().unwrap().len(), 2);
    assert_eq!(ack_without(&s, "same"), 409);
    drop(s);
    let (s, m) = boot(&db);
    let a = m.power_on(A);
    let b = m.power_on(B);
    let (_, res) = post(
        &s,
        "/api/safe-action",
        json!({"action":"emergency_stop","confirmed":true,"job_id":"same"}),
    );
    assert_eq!((stops(&a), stops(&b)), (1, 1), "{res}");
    let view = alerts(&s);
    let job = view["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["target"] == A)
        .unwrap();
    assert_eq!(ack(&s, "same", &job["confirm_token"]), 200);
    drop(s);
    let view = alerts(&boot(&db).0);
    for key in ["jobs", "manual_air_off_alerts"] {
        assert_eq!(view[key].as_array().unwrap().len(), 1);
        assert_eq!(view[key][0]["target"], B);
    }
}

#[test]
fn reset_then_late_eof_then_idle_keeps_only_air() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    let entry = failed(&s, A, false);
    assert_eq!(
        alerts(&boot(&db).0)["air_assist_manual_off_required"],
        false
    );
    entry.record_banner_outcome(
        laser_device::PostResetBannerOutcome::Eof,
        Some(&s.manual_air_off_alerts),
    );
    wait_until("EOF 写入", || {
        db.lock().unwrap().unresolved_stops().unwrap()[0].air_pending
    });
    assert_eq!(alerts(&boot(&db).0)["air_assist_manual_off_required"], true);
    s.uncertain_jobs.lock().unwrap().clear();
    clear_idle(&[entry]);
    drop(s);
    let (s, _) = boot(&db);
    let view = alerts(&s);
    assert_eq!(view["jobs"], json!([]));
    assert_eq!(ack_without(&s, "same"), 409);
    assert_eq!(
        ack(
            &s,
            "same",
            &view["manual_air_off_alerts"][0]["confirm_token"]
        ),
        200
    );
    assert!(db.lock().unwrap().unresolved_stops().unwrap().is_empty());
}

#[test]
fn delayed_clear_never_deletes_reused_job() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    let old = failed(&s, A, true);
    let run = old.run.as_ref().unwrap();
    let (_, current) = running(&s, "same", A, true);
    std::thread::scope(|scope| {
        scope.spawn(|| run.complete());
        scope.spawn(|| clear_idle(std::slice::from_ref(&old)));
    });
    let rows = db.lock().unwrap().unresolved_stops().unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].air_pending && rows[0].stop_pending);
    current.run.as_ref().unwrap().complete();
    assert!(db.lock().unwrap().unresolved_stops().unwrap().is_empty());
}

#[test]
fn cancel_preflight_and_exit_active_keep_stop() {
    for exit in [false, true] {
        let (_dir, db) = disk();
        let (s, _) = boot(&db);
        let (job, mut guard) = running(&s, "wf", A, true);
        if exit {
            s.abort_all_active_jobs().unwrap();
        } else {
            job.cancel.cancel();
        }
        assert!(job.cancel.is_cancelled());
        guard.armed = true;
        drop(guard);
        drop(s);
        let view = alerts(&boot(&db).0);
        assert_eq!(view["jobs"][0]["job_id"], "wf");
        assert_eq!(view["air_assist_manual_off_required"], false);
    }
}

#[test]
fn broken_connection_is_visible_and_acknowledgeable() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    failed(&s, A, true);
    failed(&s, B, false);
    drop(s);
    db.lock()
        .unwrap()
        .test_execute_batch("UPDATE unresolved_stops SET connection=x'FF' WHERE air_pending=1")
        .unwrap();
    let (s, m) = boot(&db);
    assert!(m.dialed().is_empty());
    assert_eq!(alerts(&s)["jobs"].as_array().unwrap().len(), 2);
    assert!(
        s.uncertain_jobs
            .lock()
            .unwrap()
            .values()
            .find(|j| j.target == A)
            .unwrap()
            .spec
            .is_none()
    );
    let v = alerts(&s);
    let j = v["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["target"] == A)
        .unwrap();
    assert_eq!(ack(&s, "same", &j["confirm_token"]), 200);
    assert!(m.dialed().is_empty());
    assert_eq!(db.lock().unwrap().unresolved_stops().unwrap()[0].target, B);
}

#[test]
fn locked_db_never_delays_estop_during_registration() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    let wire = laser_device::FakeGrbl::new(["Grbl 1.1".to_string()]);
    let job = run_job_on(&s, "wf", A, tcp(A), Arc::new(wire.clone()));
    let g = StopGuard::register(&s, &job, &tcp(A));
    let service = &s;
    let lock = db.lock().unwrap();
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        let begin = scope.spawn(move || {
            let mut g = g;
            tx.send(()).unwrap();
            let result = g.begin(service, &["M7".into()]);
            drop(g);
            result
        });
        rx.recv().unwrap();
        let stop = scope.spawn(move || press(service));
        let deadline = Instant::now() + Duration::from_secs(4);
        while stops(&wire) == 0 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let sent = stops(&wire);
        drop(lock);
        begin.join().unwrap().unwrap();
        stop.join().unwrap();
        assert!(sent > 0);
        assert!(job.cancel.is_cancelled());
    });
    assert_eq!(alerts(&boot(&db).0)["jobs"][0]["job_id"], "wf");
}

fn request() -> serde_json::Value {
    json!({"connection_mode":"network","host":"192.0.2.1","network_host":"192.0.2.1","telnet_port":23,"confirmed":true,"max_x":10,"max_y":10})
}

#[test]
fn broken_db_blocks_send_and_short_jobs_but_allows_off_move_estop() {
    let (dir, db) = disk();
    let (s, _) = boot(&db);
    let lines = Arc::new(Mutex::new(Vec::new()));
    let s = s.with_transport_factory(recording_transport_factory(100, lines.clone()));
    db.lock()
        .unwrap()
        .test_execute_batch("DROP TABLE unresolved_stops")
        .unwrap();
    let file = dir.path().join("job.gcode");
    let gcode = b"G90\nM8\nG1 X1 F100\nM5\n";
    std::fs::write(&file, gcode).unwrap();
    for offline in [false, true] {
        let mut body = request();
        body["offline_sd"] = offline.into();
        let (_, reply) = s
            .launch_send_job(
                "wf",
                file.clone(),
                &crate::sha256_hex(gcode),
                body.as_object().unwrap(),
                &laser_contracts::CallerContext::Desktop,
            )
            .unwrap_err();
        assert_eq!(
            reply["detail"]["error_code"], "stop_persist_failed",
            "{reply}"
        );
    }
    for route in ["/api/device/framing", "/api/device/pointer-fire"] {
        let (_, res) = post(&s, route, request());
        assert_eq!(res["detail"]["error_code"], "stop_persist_failed", "{res}");
    }
    assert_eq!(s.active_job_count(), 0);
    assert!(lines.lock().unwrap().is_empty());
    for action in ["laser_off", "relative_move"] {
        let mut body = request();
        body["action"] = action.into();
        body["x"] = 1.into();
        body["y"] = 0.into();
        let (_, res) = post(&s, "/api/safe-action", body);
        assert_eq!(res["success"], true, "{res}");
    }
    assert!(!lines.lock().unwrap().is_empty());
    let wire = laser_device::FakeGrbl::new(["Grbl 1.1".to_owned()]);
    run_job(&s, "live", A, Arc::new(wire.clone()));
    press(&s);
    assert!(stops(&wire) > 0);
}

#[test]
fn completed_short_jobs_and_rejected_preflight_clear_row() {
    let (_dir, db) = disk();
    for route in ["/api/device/framing", "/api/device/pointer-fire"] {
        let (s, _) = boot(&db);
        let lines = Arc::new(Mutex::new(Vec::new()));
        let s = s.with_transport_factory(recording_transport_factory(100, lines.clone()));
        let (_, reply) = post(&s, route, request());
        assert_eq!(reply["success"], true, "{reply}");
        assert!(lines.lock().unwrap().iter().any(|l| l.starts_with('G')));
        drop(s);
        assert_eq!(alerts(&boot(&db).0)["jobs"], json!([]));
    }
    let (s, m) = boot(&db);
    m.power_on(A);
    let (_, reply) = post(&s, "/api/device/framing", request());
    assert_eq!(reply["success"], false);
    drop(s);
    assert_eq!(alerts(&boot(&db).0)["jobs"], json!([]));
}

#[test]
fn specified_machine_estop_stops_only_that_target() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    failed(&s, A, true);
    failed(&s, B, true);
    drop(s);
    let (s, m) = boot(&db);
    let a = m.power_on(A);
    let b = m.power_on(B);
    let (_, res) = post(
        &s,
        "/api/safe-action",
        json!({"action":"emergency_stop","confirmed":true,"job_id":"same","connection_mode":"network","host":"192.0.2.1","telnet_port":23}),
    );
    assert_eq!((stops(&a), stops(&b)), (1, 0), "{res}");
}

#[test]
fn normal_finish_then_restart_has_no_alert() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    let (_job, guard) = running(&s, "wf", A, true);
    guard.run.as_ref().unwrap().complete();
    drop(guard);
    drop(s);
    let view = alerts(&boot(&db).0);
    assert_eq!(view["jobs"], json!([]));
    assert_eq!(view["air_assist_manual_off_required"], false);
}

#[test]
fn confirm_seals_out_late_eof() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    let entry = failed(&s, A, true);
    let token = alerts(&s)["jobs"][0]["confirm_token"].clone();
    assert_eq!(ack(&s, "same", &token), 200);
    entry.record_banner_outcome(
        laser_device::PostResetBannerOutcome::Eof,
        Some(&s.manual_air_off_alerts),
    );
    assert!(s.manual_air_off_alerts.lock().unwrap().is_empty());
    assert!(db.lock().unwrap().unresolved_stops().unwrap().is_empty());
    drop(s);
    let view = alerts(&boot(&db).0);
    assert_eq!(view["jobs"], json!([]));
    assert_eq!(view["air_assist_manual_off_required"], false);
}

#[test]
fn failed_sync_keeps_same_machine_stop_bit() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    let (job, guard) = running(&s, "old-job", A, false);
    let old = UncertainJob::for_run(&job, Some(tcp(A)), false, false, guard.run.clone());
    handoff(
        &s.active_jobs,
        &s.uncertain_jobs,
        &s.manual_air_off_alerts,
        old,
    );
    let old_row = db.lock().unwrap().unresolved_stops().unwrap();
    assert_eq!(old_row.len(), 1);
    assert!(old_row[0].stop_pending);
    db.lock()
        .unwrap()
        .test_execute_batch(
            "CREATE TRIGGER deny_new_unresolved_stop BEFORE INSERT ON unresolved_stops BEGIN SELECT RAISE(ABORT,'deny'); END;",
        )
        .unwrap();
    let job2 = run_job_on(
        &s,
        "new-job",
        A,
        tcp(A),
        Arc::new(laser_device::FakeGrbl::new(["ok".into()])),
    );
    let run = new_run(s.runtime_db.as_ref(), &job2, &tcp(A), false);
    let entry = UncertainJob::for_run(&job2, Some(tcp(A)), true, false, run);
    handoff(
        &s.active_jobs,
        &s.uncertain_jobs,
        &s.manual_air_off_alerts,
        entry,
    );
    let pending: Vec<_> = s
        .uncertain_jobs
        .lock()
        .unwrap()
        .values()
        .map(|j| j.workflow_id.clone())
        .collect();
    assert_eq!(pending, vec!["new-job".to_string()]);
    let rows = db.lock().unwrap().unresolved_stops().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].job_id, "old-job");
    assert!(rows[0].stop_pending);
}

#[test]
fn killed_serial_and_ipv6_restore_params_and_estop_writes_0x18() {
    let specs = [
        laser_device::ConnectionSpec::Serial {
            port: "MOSS-PLACEHOLDER".into(),
            baud_rate: 230400,
        },
        laser_device::ConnectionSpec::Tcp {
            host: "2001:db8::1".into(),
            port: 23,
        },
    ];
    for spec in specs {
        let (dir, db) = disk();
        let (s, _) = boot(&db);
        let target = spec.canonical_target_key();
        let job = run_job_on(
            &s,
            "wf",
            &target,
            spec.clone(),
            Arc::new(laser_device::FakeGrbl::new(["Grbl 1.1".into()])),
        );
        let mut guard = StopGuard::register(&s, &job, &spec);
        guard.begin(&s, &["G90".into()]).unwrap();
        guard.armed = false;
        drop(guard);
        drop(s);
        drop(db);
        let db = Arc::new(Mutex::new(
            RuntimeDb::open(dir.path().join("test.db")).unwrap(),
        ));
        let (s, m) = boot(&db);
        let row = db.lock().unwrap().unresolved_stops().unwrap();
        assert_eq!(row.len(), 1);
        assert_eq!(row[0].connection, spec.describe());
        let restored = s
            .uncertain_jobs
            .lock()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .spec
            .clone();
        assert_eq!(restored.as_ref(), Some(&spec));
        assert!(m.dialed().is_empty());
        let fake = m.power_on(&target);
        assert_eq!(press(&s).0, 200);
        assert_eq!(stops(&fake), 1);
        assert!(m.dialed().contains(&target));
    }
}

struct SendHold {
    db: Db,
    queue: Mutex<VecDeque<String>>,
    state: Mutex<SendHoldState>,
    cv: Condvar,
}
struct SendHoldState {
    phase: u8,
    seen: usize,
    first_action: Option<String>,
    row_at_action: Option<usize>,
    fail_at: Option<usize>,
}
impl SendHold {
    fn new(db: Db) -> Self {
        Self {
            db,
            queue: Mutex::new(VecDeque::new()),
            state: Mutex::new(SendHoldState {
                phase: 0,
                seen: 0,
                first_action: None,
                row_at_action: None,
                fail_at: None,
            }),
            cv: Condvar::new(),
        }
    }
    fn push(&self, line: &str) {
        self.queue.lock().unwrap().push_back(line.into());
    }
    fn reset(&self) {
        self.queue.lock().unwrap().clear();
        *self.state.lock().unwrap() = SendHoldState {
            phase: 0,
            seen: 0,
            first_action: None,
            row_at_action: None,
            fail_at: None,
        };
    }
    fn wait_action(&self) -> (String, usize) {
        let mut st = self.state.lock().unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while st.first_action.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "没有等到动作字节");
            let (next, timeout) = self.cv.wait_timeout(st, left).unwrap();
            st = next;
            assert!(
                !timeout.timed_out() || st.first_action.is_some(),
                "没有等到动作字节"
            );
        }
        (st.first_action.clone().unwrap(), st.row_at_action.unwrap())
    }
    fn release(&self, fail_at: Option<usize>) {
        let mut st = self.state.lock().unwrap();
        st.fail_at = fail_at;
        st.phase = 2;
        self.cv.notify_all();
    }
}
struct SendProbe(Arc<SendHold>);
impl laser_device::DeviceTransport for SendProbe {
    fn write_line(&self, line: &str) -> Result<(), String> {
        let action = line == "$X" || !line.starts_with('$');
        if action {
            let mut st = self.0.state.lock().unwrap();
            st.seen += 1;
            let seen = st.seen;
            if seen == 1 {
                let rows = self.0.db.lock().unwrap().unresolved_stops().unwrap().len();
                st.first_action = Some(line.to_string());
                st.row_at_action = Some(rows);
                st.phase = 1;
                self.0.cv.notify_all();
                while st.phase == 1 {
                    st = self.0.cv.wait(st).unwrap();
                }
            }
            if st.fail_at == Some(seen) {
                return Err("设备断开".into());
            }
        }
        if line == "$$" {
            self.0.push("$30=1000");
            self.0.push("$32=1");
            self.0.push("ok");
        } else if line == "$CD" {
            self.0.push("error:3");
        } else {
            self.0.push("ok");
        }
        Ok(())
    }
    fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
        if command == laser_device::RealtimeCommand::StatusQuery {
            self.0.push("<Idle|MPos:0.000,0.000,0.000|FS:0,0>");
        }
        Ok(())
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        match self.0.queue.lock().unwrap().pop_front() {
            Some(line) => Ok(Some(line)),
            None => Err("read timeout".into()),
        }
    }
}

fn launch_service(db: &Db, hold: &Arc<SendHold>) -> ApiService {
    let shared = hold.clone();
    ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_transport_factory(Arc::new(move |_| {
        Ok(Box::new(SendProbe(shared.clone())) as Box<dyn laser_device::DeviceTransport>)
    }))
    .with_runtime_db(db.clone())
}
fn put_workflow(s: &ApiService, id: &str) {
    s.with_effective_store(|store| {
        store.put(&laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: id.into(),
            status: Some("preview_ready".into()),
            payload: json!({"workflow_id": id, "status": "preview_ready"}),
        })
    })
    .unwrap();
}
fn send_body(resume_from: u64) -> serde_json::Value {
    let mut body = request();
    if resume_from > 0 {
        body["start_from_line"] = resume_from.into();
    }
    body
}
fn launch_file(dir: &std::path::Path, id: &str) -> (std::path::PathBuf, String) {
    let file = dir.join(format!("{id}.gcode"));
    let gcode = b"M4 S1000\nG1 X1 F100\nM5\n";
    std::fs::write(&file, gcode).unwrap();
    (file, crate::sha256_hex(gcode))
}
fn wait_idle(s: &ApiService) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while s.active_job_count() > 0 {
        assert!(Instant::now() < deadline, "发送没有结束");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn launch_send_row_exists_while_sending_clears_on_finish_keeps_on_disconnect() {
    let (dir, db) = disk();
    let hold = Arc::new(SendHold::new(db.clone()));
    let s = launch_service(&db, &hold);
    let (file, sha) = launch_file(dir.path(), "wf-finish");
    put_workflow(&s, "wf-finish");
    let started = s
        .launch_send_job(
            "wf-finish",
            file,
            &sha,
            send_body(0).as_object().unwrap(),
            &laser_contracts::CallerContext::Desktop,
        )
        .unwrap();
    assert_eq!(started["status"], "sending");
    let (line, rows) = hold.wait_action();
    assert!(!line.starts_with('$'), "{line}");
    assert_eq!(rows, 1);
    assert_eq!(db.lock().unwrap().unresolved_stops().unwrap().len(), 1);
    hold.release(None);
    wait_idle(&s);
    assert!(db.lock().unwrap().unresolved_stops().unwrap().is_empty());

    hold.reset();
    let (file, sha) = launch_file(dir.path(), "wf-drop");
    put_workflow(&s, "wf-drop");
    let started = s
        .launch_send_job(
            "wf-drop",
            file,
            &sha,
            send_body(0).as_object().unwrap(),
            &laser_contracts::CallerContext::Desktop,
        )
        .unwrap();
    assert_eq!(started["status"], "sending");
    let (_line, rows) = hold.wait_action();
    assert_eq!(rows, 1);
    hold.release(Some(2));
    wait_idle(&s);
    let rows = db.lock().unwrap().unresolved_stops().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].job_id, "wf-drop");
    assert!(rows[0].stop_pending);
    drop(s);
    assert_eq!(alerts(&boot(&db).0)["jobs"][0]["job_id"], "wf-drop");
}

#[test]
fn launch_send_row_exists_when_first_byte_including_resume_dollar_x_arrives() {
    let (dir, db) = disk();
    let hold = Arc::new(SendHold::new(db.clone()));
    let s = Arc::new(launch_service(&db, &hold));
    let (file, sha) = launch_file(dir.path(), "wf-resume");
    put_workflow(&s, "wf-resume");
    let service = s.clone();
    let file_for_thread = file.clone();
    let body = send_body(1);
    let worker = std::thread::spawn(move || {
        service.launch_send_job(
            "wf-resume",
            file_for_thread,
            &sha,
            body.as_object().unwrap(),
            &laser_contracts::CallerContext::Desktop,
        )
    });
    let (line, rows) = hold.wait_action();
    assert_eq!(line, "$X");
    assert_eq!(rows, 1);
    assert_eq!(db.lock().unwrap().unresolved_stops().unwrap().len(), 1);
    hold.release(None);
    worker.join().unwrap().unwrap();
    wait_idle(&s);
    assert!(db.lock().unwrap().unresolved_stops().unwrap().is_empty());
}
