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
fn drain(s: &ApiService) {
    assert!(
        s.drain_stop_writes(Duration::from_secs(2)),
        "停机记录队列没有排空"
    );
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
        drain(&s);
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
    drain(&s);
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
    drain(&s);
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
    drain(&s);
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
    drain(&s);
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
    drain(&s);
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
    drain(&s);
    let rows = db.lock().unwrap().unresolved_stops().unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].air_pending && rows[0].stop_pending);
    current.run.as_ref().unwrap().complete();
    drain(&s);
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
        drain(&s);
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
    drain(&s);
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
    drain(&s);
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
        drain(&s);
        drop(s);
        assert_eq!(alerts(&boot(&db).0)["jobs"], json!([]));
    }
    let (s, m) = boot(&db);
    m.power_on(A);
    let (_, reply) = post(&s, "/api/device/framing", request());
    assert_eq!(reply["success"], false);
    drain(&s);
    drop(s);
    assert_eq!(alerts(&boot(&db).0)["jobs"], json!([]));
}

#[test]
fn specified_machine_estop_stops_only_that_target() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    failed(&s, A, true);
    failed(&s, B, true);
    drain(&s);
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
    drain(&s);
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
    drain(&s);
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
    drain(&s);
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
    let run = new_run(s.stop_writer.as_ref(), &job2, &tcp(A), false);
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
    drain(&s);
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
    stops: std::sync::atomic::AtomicUsize,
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
            stops: std::sync::atomic::AtomicUsize::new(0),
        }
    }
    fn push(&self, line: &str) {
        self.queue.lock().unwrap().push_back(line.into());
    }
    fn reset(&self) {
        self.queue.lock().unwrap().clear();
        self.stops.store(0, Ordering::Relaxed);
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
        if command == laser_device::RealtimeCommand::EmergencyStop {
            self.0.stops.fetch_add(1, Ordering::Relaxed);
        }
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
    wait_until("发送完成后删除停机行", || {
        db.lock().unwrap().unresolved_stops().unwrap().is_empty()
    });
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
    drain(&s);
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
    wait_until("发送完成后删除停机行", || {
        db.lock().unwrap().unresolved_stops().unwrap().is_empty()
    });
    assert!(db.lock().unwrap().unresolved_stops().unwrap().is_empty());
}

fn park(
    s: &ApiService,
    id: &str,
    target: &str,
    transport: Option<Arc<dyn laser_device::DeviceTransport>>,
    spec: Option<laser_device::ConnectionSpec>,
) {
    let mut jobs = s.uncertain_jobs.lock().unwrap();
    let n = jobs.len();
    jobs.insert(
        format!("u-{id}-{target}-{n}"),
        Arc::new(UncertainJob {
            run: None,
            generation: Default::default(),
            workflow_id: id.into(),
            mode: "network",
            target: target.into(),
            spec,
            cancel: Default::default(),
            transport: std::sync::Mutex::new(transport),
            discarded: Default::default(),
            banner_wait_active: Default::default(),
            last_banner_outcome: std::sync::Mutex::new(None),
            uses_air_assist: false,
            connection_lost: Default::default(),
            result_unknown: true,
            fallback_estop_failed: false,
        }),
    );
}

fn job_action(s: &ApiService, action: &str) -> serde_json::Value {
    post(
        s,
        "/api/safe-action",
        json!({"action": action, "confirmed": true, "job_id": "same"}),
    )
    .1
}

#[test]
fn same_machine_resume_window_stop_reset_and_status_use_the_running_job() {
    for action in ["status", "emergency_stop", "soft_reset"] {
        let (s, _) = shop();
        let wire = Arc::new(laser_device::FakeGrbl::new(["ok".into()]));
        run_job_on(&s, "same", A, tcp(A), wire.clone());
        park(&s, "same", A, None, Some(tcp(A)));
        let body = job_action(&s, action);
        let text = body.to_string();
        assert!(
            !text.contains("多台设备"),
            "{action} 同机不该报歧义: {text}"
        );
        assert_eq!(body["success"], true, "{action} {text}");
        if action == "status" {
            assert_eq!(body["detail"], "active_job_streaming", "{text}");
            assert_eq!(stops(&wire), 0);
        } else {
            assert_eq!(stops(&wire), 1, "{action} {text}");
        }
    }
    let (s, _) = shop();
    run_job_on(
        &s,
        "same",
        A,
        tcp(A),
        Arc::new(laser_device::FakeGrbl::new(["ok".into()])),
    );
    park(&s, "same", B, None, Some(tcp(B)));
    for action in ["status", "soft_reset"] {
        let text = job_action(&s, action).to_string();
        assert!(text.contains("多台设备"), "{action} {text}");
    }
}

#[test]
fn same_machine_uncertain_prefers_live_handle_then_spec() {
    let (s, m) = shop();
    let live = laser_device::FakeGrbl::new(["Grbl 1.1f ['$' for help]".into()]);
    // 裸 FakeGrbl 读空会当成对方断开，急停会再重连一次。这里包成在线机器，才能看出选的是活句柄。
    park(
        &s,
        "same",
        A,
        Some(Arc::new(OnlineGrbl(live.clone()))),
        None,
    );
    park(&s, "same", A, None, Some(tcp(A)));
    let body = job_action(&s, "emergency_stop");
    assert_eq!(body["success"], true, "{body}");
    assert_eq!(stops(&live), 1, "{body}");
    assert!(m.dialed().is_empty(), "有活句柄时不该另开连接: {body}");

    let (s, m) = shop();
    park(&s, "same", A, None, None);
    park(&s, "same", A, None, Some(tcp(A)));
    let machine = m.power_on(A);
    let body = job_action(&s, "emergency_stop");
    assert_eq!(stops(&machine), 1, "{body}");
}

#[test]
fn explicit_target_does_not_cancel_other_machine_same_id_launch() {
    let (s, _) = shop();
    let token = laser_device::CancellationToken::default();
    {
        let mut launching = s.launching_workflows.lock().unwrap();
        launching.active.insert("same".into(), token.clone());
        launching.active_targets.insert("same".into(), A.into());
    }
    run_job_on(
        &s,
        "same",
        A,
        tcp(A),
        Arc::new(laser_device::FakeGrbl::new(["ok".into()])),
    );
    let before = crate::jobs::current_target_estop_epoch(&s.target_estop_epochs, A);
    let (_, body) = post(
        &s,
        "/api/safe-action",
        json!({"action":"emergency_stop","confirmed":true,"job_id":"same","connection_mode":"network","host":"192.0.2.2","telnet_port":23}),
    );
    assert!(!token.is_cancelled(), "指明乙机却取消了甲机启动: {body}");
    assert_eq!(
        crate::jobs::current_target_estop_epoch(&s.target_estop_epochs, A),
        before,
        "指明乙机却推进了甲机急停纪元: {body}"
    );
    let open = laser_device::CancellationToken::default();
    {
        let mut launching = s.launching_workflows.lock().unwrap();
        launching.active.insert("same".into(), open.clone());
        launching.active_targets.insert("same".into(), A.into());
    }
    let _ = job_action(&s, "emergency_stop");
    assert!(open.is_cancelled(), "没指明机器时应取消该编号的启动");
}

#[test]
fn serial_disconnect_estop_writes_0x18_while_stop_row_is_locked() {
    let spec = laser_device::ConnectionSpec::Serial {
        port: "MOSS-PLACEHOLDER".into(),
        baud_rate: 230400,
    };
    let target = spec.canonical_target_key();
    let (_dir, db) = disk();
    let (s, m) = boot(&db);
    let held = Arc::new(laser_device::FakeGrbl::new(["Grbl 1.1".into()]));
    let job = run_job_on(&s, "wf", &target, spec.clone(), held);
    job.progress.connection_lost.store(true, Ordering::Release);
    let mut guard = StopGuard::register(&s, &job, &spec);
    guard.begin(&s, &["G90".into()]).unwrap();
    job.cancel.cancel();
    guard.armed = true;
    let machine = m.power_on(&target);
    let lock = db.lock().unwrap();
    let sent = std::thread::scope(|scope| {
        let (started, ready) = std::sync::mpsc::channel();
        scope.spawn(move || {
            started.send(()).unwrap();
            drop(guard);
            drop(job);
        });
        ready.recv().unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let estop = scope.spawn(|| press(&s));
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut wrote = false;
        while Instant::now() < deadline {
            if stops(&machine) > 0 {
                wrote = true;
                break;
            }
            std::thread::yield_now();
        }
        drop(lock);
        let _ = estop.join();
        wrote
    });
    assert!(sent, "库锁住时急停仍应重连写出 0x18");
}

#[test]
fn resume_dollar_x_failure_keeps_row_and_sends_0x18() {
    let (dir, db) = disk();
    let hold = Arc::new(SendHold::new(db.clone()));
    let s = Arc::new(launch_service(&db, &hold));
    let (file, sha) = launch_file(dir.path(), "wf-xfail");
    put_workflow(&s, "wf-xfail");
    let service = s.clone();
    let file_for_thread = file.clone();
    let body = send_body(1);
    let worker = std::thread::spawn(move || {
        service.launch_send_job(
            "wf-xfail",
            file_for_thread,
            &sha,
            body.as_object().unwrap(),
            &laser_contracts::CallerContext::Desktop,
        )
    });
    let (line, rows) = hold.wait_action();
    assert_eq!(line, "$X");
    assert_eq!(rows, 1);
    hold.release(Some(1));
    let err = worker.join().unwrap().unwrap_err();
    assert!(hold.stops.load(Ordering::Relaxed) > 0, "{err:?}");
    drain(&s);
    let left = db.lock().unwrap().unresolved_stops().unwrap();
    assert_eq!(left.len(), 1, "{err:?}");
    assert_eq!(left[0].job_id, "wf-xfail");
    drop(s);
    assert_eq!(alerts(&boot(&db).0)["jobs"][0]["job_id"], "wf-xfail");
}

#[test]
fn resume_spawn_failure_after_dollar_x_keeps_row_and_sends_0x18() {
    let (dir, db) = disk();
    let hold = Arc::new(SendHold::new(db.clone()));
    let s = Arc::new(launch_service(&db, &hold));
    s.fail_next_send_spawn.store(true, Ordering::SeqCst);
    let (file, sha) = launch_file(dir.path(), "wf-spawn");
    put_workflow(&s, "wf-spawn");
    let service = s.clone();
    let file_for_thread = file;
    let body = send_body(1);
    let worker = std::thread::spawn(move || {
        service.launch_send_job(
            "wf-spawn",
            file_for_thread,
            &sha,
            body.as_object().unwrap(),
            &laser_contracts::CallerContext::Desktop,
        )
    });
    let (line, _) = hold.wait_action();
    assert_eq!(line, "$X");
    hold.release(None);
    let err = worker.join().unwrap().unwrap_err();
    assert!(hold.stops.load(Ordering::Relaxed) > 0, "{err:?}");
    drain(&s);
    assert_eq!(
        db.lock().unwrap().unresolved_stops().unwrap().len(),
        1,
        "{err:?}"
    );
}

#[test]
fn resume_reject_before_action_byte_clears_the_row() {
    let (dir, db) = disk();
    // 握手第一行就失败，续雕 `$X` 还没写。
    let s = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_transport_factory(Arc::new(|_| {
        Ok(Box::new(DeadHandshake) as Box<dyn laser_device::DeviceTransport>)
    }))
    .with_runtime_db(db.clone());
    let (file, sha) = launch_file(dir.path(), "wf-zero");
    put_workflow(&s, "wf-zero");
    let err = s
        .launch_send_job(
            "wf-zero",
            file,
            &sha,
            send_body(1).as_object().unwrap(),
            &laser_contracts::CallerContext::Desktop,
        )
        .unwrap_err();
    drain(&s);
    assert!(
        db.lock().unwrap().unresolved_stops().unwrap().is_empty(),
        "{err:?}"
    );
}

struct DeadHandshake;
impl laser_device::DeviceTransport for DeadHandshake {
    fn write_line(&self, _line: &str) -> Result<(), String> {
        Err("设备断开".into())
    }
    fn write_realtime(&self, _command: laser_device::RealtimeCommand) -> Result<(), String> {
        Err("设备断开".into())
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        Err("read timeout".into())
    }
}

#[test]
fn same_machine_rerun_is_one_confirm_scope() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    failed(&s, A, true);
    let (job, guard) = running(&s, "same", A, true);
    job.progress.uses_air_assist.store(true, Ordering::Release);
    job.progress.connection_lost.store(true, Ordering::Release);
    let entry = UncertainJob::for_run(&job, Some(tcp(A)), false, false, guard.run.clone());
    handoff(
        &s.active_jobs,
        &s.uncertain_jobs,
        &s.manual_air_off_alerts,
        entry,
    );
    drop(guard);
    drop(job);
    let view = alerts(&s);
    assert_eq!(view["jobs"].as_array().unwrap().len(), 1, "{view}");
    let token = view["jobs"][0]["confirm_token"].clone();
    let airs = view["manual_air_off_alerts"].as_array().unwrap();
    assert!(airs.len() >= 2, "{view}");
    for air in airs {
        assert_eq!(air["confirm_token"], token, "{view}");
        assert_eq!(air["clears_stop"], true, "{view}");
    }
    assert_eq!(ack_without(&s, "same"), 200, "{view}");
}

#[test]
fn bad_run_id_row_still_alerts_and_confirms_offline() {
    let (_dir, db) = disk();
    db.lock()
        .unwrap()
        .test_execute_batch(
            "INSERT INTO unresolved_stops(run_id,job_id,mode,target,connection,stop_pending,air_pending,started_at)
             VALUES ('good','job-good','network','192.0.2.1:23','192.0.2.1:23',1,0,1),
                    (x'FF','job-bad','network','192.0.2.2:23','192.0.2.2:23',1,0,2);",
        )
        .unwrap();
    let (s, _) = boot(&db);
    let view = alerts(&s);
    assert_eq!(view["jobs"].as_array().unwrap().len(), 2, "{view}");
    let bad = view["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["job_id"] == "job-bad")
        .unwrap();
    assert_eq!(ack(&s, "job-bad", &bad["confirm_token"]), 200, "{view}");
    drain(&s);
    let rows = db.lock().unwrap().unresolved_stops().unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].job_id, "job-good");
}

#[test]
fn invalid_utf8_text_confirms_offline_and_stays_deleted() {
    let (_dir, db) = disk();
    db.lock().unwrap().test_execute_batch(
        "INSERT INTO unresolved_stops VALUES(CAST(x'FF' AS TEXT),'bad','serial','bad','bad',1,1,1)"
    ).unwrap();
    let (s, _) = boot(&db);
    let token = alerts(&s)["jobs"][0]["confirm_token"].clone();
    assert!(token.is_string());
    assert_eq!(ack(&s, "bad", &token), 200);
    drain(&s);
    assert!(db.lock().unwrap().unresolved_stops().unwrap().is_empty());
    assert_eq!(alerts(&boot(&db).0)["jobs"], json!([]));
}

#[test]
fn recovered_only_estop_still_dials_the_startup_candidate() {
    let (dir, db) = disk();
    let (s, _) = boot(&db);
    drop(running(&s, "old", A, false));
    drop(s);
    let (s, m) = boot(&db);
    let a = m.power_on(A);
    let b = m.power_on(B);
    let (code, reply) = press_with_candidate(&s, B);
    assert_eq!(code, 200, "{reply}");
    assert_eq!((stops(&a), stops(&b)), (1, 1), "{reply}");
    let _ = dir;
}

#[test]
fn recovered_estop_does_not_refuse_when_default_device_is_unknown() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    drop(running(&s, "old", A, false));
    drop(s);
    let (s, m) = boot(&db);
    let a = m.power_on(A);
    let (code, reply) = press(&s);
    assert_eq!(code, 200, "{reply}");
    assert!(!reply.to_string().contains("无法确定设备"), "{reply}");
    assert_eq!(stops(&a), 1, "{reply}");
}

#[test]
fn confirm_deletes_one_stop_run_once() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    drop(running(&s, "same", A, true));
    drop(s);
    let (s, _) = boot(&db);
    db.lock()
        .unwrap()
        .test_execute_batch(
            "CREATE TABLE sync_hits(n INTEGER);
             CREATE TRIGGER count_stop_delete AFTER DELETE ON unresolved_stops BEGIN
               INSERT INTO sync_hits VALUES(1);
               INSERT INTO unresolved_stops(run_id,job_id,mode,target,connection,stop_pending,air_pending,started_at)
               VALUES (OLD.run_id,OLD.job_id,OLD.mode,OLD.target,OLD.connection,0,0,OLD.started_at);
             END;",
        )
        .unwrap();
    let token = alerts(&s)["jobs"][0]["confirm_token"].clone();
    assert_eq!(ack(&s, "same", &token), 200);
    drain(&s);
    let hits = db
        .lock()
        .unwrap()
        .test_query_i64("SELECT COUNT(*) FROM sync_hits")
        .unwrap();
    assert_eq!(hits, 1, "同一条停机记录确认时只能写一次库");
}

fn damage_connection(db: &Db) {
    let (s, _) = boot(db);
    drop(running(&s, "old", A, true));
    drop(s);
    db.lock()
        .unwrap()
        .test_execute_batch(
            "UPDATE unresolved_stops SET connection='not-a-connection' WHERE job_id='old'",
        )
        .unwrap();
}

fn default_stop(s: &ApiService) -> laser_contracts::ToolCallResult {
    s.stop_without_target(
        &laser_contracts::LaserSafeActionArgs {
            action: "emergency_stop".into(),
            confirmed: Some(true),
            host: Some("192.0.2.1".into()),
            telnet_port: Some(23),
            connection_mode: Some("network".into()),
            ..Default::default()
        },
        &laser_contracts::CallerContext::Desktop,
        None,
    )
    .result
}

#[test]
fn recovered_same_machine_keeps_dialing_and_uses_the_candidate_spec() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    drop(running(&s, "old", A, true));
    drop(s);
    let (s, m) = boot(&db);
    let shop = m.clone();
    let watcher = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if !shop.dialed().is_empty() {
                return shop.power_on(A);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        shop.power_on(A)
    });
    let (code, reply) = press_with_candidate(&s, A);
    let machine = watcher.join().unwrap();
    assert_eq!(code, 200, "{reply}");
    assert_eq!(stops(&machine), 1, "{reply}");
    let view = alerts(&s);
    let token = view["jobs"][0]["confirm_token"].as_str().unwrap();
    assert!(!token.is_empty(), "{view}");
    let air = view["manual_air_off_alerts"].as_array().unwrap();
    assert!(
        air.iter().any(|item| item["confirm_token"] == token),
        "急停后停机和气泵仍共用同一凭证: {view}"
    );
    let outcome = *s
        .uncertain_jobs
        .lock()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .last_banner_outcome
        .lock()
        .unwrap();
    assert!(
        outcome.is_some(),
        "换路线后急停结果仍要记回待确认记录: {reply}"
    );
}

#[test]
fn damaged_recovered_connection_uses_the_candidate_and_the_default_device() {
    let (_dir, db) = disk();
    damage_connection(&db);
    let (s, m) = boot(&db);
    let machine = m.power_on(A);
    let (code, reply) = press_with_candidate(&s, A);
    assert_eq!(code, 200, "{reply}");
    assert_eq!(stops(&machine), 1, "{reply}");

    let (_dir, db) = disk();
    damage_connection(&db);
    let (s, m) = boot(&db);
    let machine = m.power_on(A);
    let result = default_stop(&s);
    assert!(result.success, "{result:?}");
    assert_eq!(stops(&machine), 1, "{result:?}");
    assert_eq!(m.dialed().len(), 1, "默认设备同机只拨一次: {result:?}");

    let (_dir, db) = disk();
    damage_connection(&db);
    let (s, m) = boot(&db);
    let result = default_stop(&s);
    assert_eq!(m.dialed().len(), 1, "连不上时默认设备也不重拨: {result:?}");
    assert!(!result.success, "{result:?}");
}

#[test]
fn baud_600_job_stops_by_the_same_address() {
    let (s, _) = shop();
    let spec = laser_device::ConnectionSpec::Serial {
        port: "MOSS-PLACEHOLDER".into(),
        baud_rate: 600,
    };
    let held = Arc::new(laser_device::FakeGrbl::new(["ok".into()]));
    run_job_on(
        &s,
        "job-600",
        &spec.canonical_target_key(),
        spec,
        held.clone(),
    );
    let (code, reply) = post(
        &s,
        "/api/safe-action",
        json!({
            "action": "emergency_stop",
            "confirmed": true,
            "job_id": "job-600",
            "connection_mode": "serial",
            "port": "MOSS-PLACEHOLDER",
            "baudrate": 600
        }),
    );
    assert_eq!(code, 200, "{reply}");
    assert_eq!(stops(&held), 1, "{reply}");
}

#[test]
fn air_only_same_machine_shares_one_token() {
    let (_dir, db) = disk();
    let (s, _) = boot(&db);
    {
        let mut alerts = s.manual_air_off_alerts.lock().unwrap();
        for (key, target) in [("a1", A), ("a2", A), ("b1", B)] {
            alerts.insert(
                key.into(),
                ManualAirOffAlert {
                    run: None,
                    generation: Default::default(),
                    job_id: "pump".into(),
                    target: target.into(),
                    hint: key.into(),
                    created_at: 1,
                },
            );
        }
    }
    let view = alerts(&s);
    let airs = view["manual_air_off_alerts"].as_array().unwrap();
    let token_of = |target| {
        airs.iter().find(|item| item["target"] == target).unwrap()["confirm_token"].clone()
    };
    assert_eq!(airs.len(), 3, "{view}");
    assert_eq!(
        token_of(A),
        airs.iter()
            .filter(|item| item["target"] == A)
            .nth(1)
            .unwrap()["confirm_token"]
    );
    assert_ne!(token_of(A), token_of(B), "{view}");
    assert!(view["jobs"].as_array().unwrap().is_empty(), "{view}");
}

mod locked;

struct FrameControl {
    gate: Mutex<Option<locked::Gate>>,
    next: std::sync::atomic::AtomicUsize,
    dropped: std::sync::atomic::AtomicUsize,
    motion: AtomicBool,
    release: AtomicBool,
    disconnect: AtomicBool,
    stops: Mutex<Vec<Vec<u8>>>,
    lines: Mutex<Vec<String>>,
}

struct FrameLink {
    control: Arc<FrameControl>,
    index: usize,
    queue: Mutex<VecDeque<String>>,
    eof: AtomicBool,
    life: Arc<()>,
}

impl FrameControl {
    fn new(disconnect: bool) -> Arc<Self> {
        Arc::new(Self {
            gate: Mutex::default(),
            next: Default::default(),
            dropped: Default::default(),
            motion: AtomicBool::new(false),
            release: AtomicBool::new(false),
            disconnect: AtomicBool::new(disconnect),
            stops: Mutex::new(Vec::new()),
            lines: Mutex::new(Vec::new()),
        })
    }
    fn saw_stop(&self, index: usize) -> bool {
        self.stops
            .lock()
            .unwrap()
            .get(index)
            .is_some_and(|bytes| bytes.contains(&0x18))
    }
}

impl Drop for FrameLink {
    fn drop(&mut self) {
        self.control.dropped.fetch_add(1, Ordering::Release);
    }
}

impl FrameLink {
    fn open(control: Arc<FrameControl>) -> Result<Self, String> {
        let index = control
            .next
            .try_update(Ordering::AcqRel, Ordering::Acquire, |next| {
                (next == control.dropped.load(Ordering::Acquire)).then_some(next + 1)
            })
            .map_err(|_| "串口已独占")?;
        Ok(Self {
            control,
            index,
            queue: Mutex::new(VecDeque::new()),
            eof: AtomicBool::new(false),
            life: Arc::new(()),
        })
    }
    fn push(&self, line: &str) {
        self.queue.lock().unwrap().push_back(line.into());
    }
    fn reply(&self, line: &str) {
        if line == "$$" {
            for item in ["$32=1", "$30=1000", "$10=1", "$130=300", "$131=300", "ok"] {
                self.push(item);
            }
        } else if line.eq_ignore_ascii_case("$CD") || line.eq_ignore_ascii_case("$I") {
            self.push("error:3");
        } else if !line.is_empty() {
            self.push("ok");
        }
    }
}

impl laser_device::DeviceTransport for FrameLink {
    fn write_line(&self, line: &str) -> Result<(), String> {
        let line = line.trim();
        self.control
            .lines
            .lock()
            .unwrap()
            .push(format!("{}:{line}", self.index));
        if self.index == 0 {
            self.control.pause(line)?;
        }
        if self.index == 0
            && !line.is_empty()
            && !line.starts_with('$')
            && !self.control.motion.swap(true, Ordering::AcqRel)
        {
            while !self.control.release.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
            }
            if self.control.disconnect.load(Ordering::Acquire) {
                return Err("设备断开".into());
            }
        }
        self.reply(line);
        Ok(())
    }
    fn write_realtime(&self, command: laser_device::RealtimeCommand) -> Result<(), String> {
        let byte = command.byte();
        let mut stops = self.control.stops.lock().unwrap();
        if stops.len() <= self.index {
            stops.resize(self.index + 1, Vec::new());
        }
        stops[self.index].push(byte);
        drop(stops);
        if command == laser_device::RealtimeCommand::StatusQuery {
            self.push("<Idle|MPos:0.000,0.000,0.000|FS:0,0>");
        } else if command == laser_device::RealtimeCommand::EmergencyStop
            && self.control.disconnect.load(Ordering::Acquire)
            && self.index == 0
        {
            self.eof.store(true, Ordering::Release);
        } else if command == laser_device::RealtimeCommand::EmergencyStop {
            self.push("Grbl 1.1f ['$' for help]");
        }
        Ok(())
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        if let Some(line) = self.queue.lock().unwrap().pop_front() {
            return Ok(Some(line));
        }
        if self.eof.load(Ordering::Acquire) {
            return Ok(None);
        }
        Err("read timed out".into())
    }
    fn serial_lifetime(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.life)
    }
}

fn frame_service(db: &Db, control: &Arc<FrameControl>) -> Arc<ApiService> {
    let made = control.clone();
    Arc::new(
        ApiService::new(
            test_loopback_settings(),
            laser_contracts::builtin_material_library(),
        )
        .with_persistent_transport_factory(Arc::new(move |_| {
            Ok(Box::new(FrameLink::open(made.clone())?) as Box<dyn laser_device::DeviceTransport>)
        }))
        .with_runtime_db(db.clone()),
    )
}

fn framing_body() -> serde_json::Value {
    json!({
        "connection_mode": "serial",
        "port": "MOSS-PLACEHOLDER",
        "baudrate": 230400,
        "min_x": 0, "min_y": 0, "max_x": 10, "max_y": 10,
        "feed_rate": 1000,
        "power": 0
    })
}

fn wait_motion(control: &FrameControl, worker: &std::thread::JoinHandle<(u16, serde_json::Value)>) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if control.motion.load(Ordering::Acquire) {
            return;
        }
        if worker.is_finished() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let note = control.lines.lock().unwrap().join(" | ");
    panic!("走边框没有走到运动行: {note}");
}

#[test]
fn framing_disconnect_reopens_serial_while_the_stop_row_is_locked() {
    let (_dir, db) = disk();
    let control = FrameControl::new(true);
    let s = frame_service(&db, &control);
    let service = Arc::clone(&s);
    let worker = std::thread::spawn(move || post(&service, "/api/device/framing", framing_body()));
    wait_motion(&control, &worker);
    let lock = db.lock().unwrap();
    control.release.store(true, Ordering::Release);
    let wrote = std::thread::scope(|scope| {
        let deadline = Instant::now() + Duration::from_millis(800);
        while Instant::now() < deadline && control.dropped.load(Ordering::Acquire) == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let estop = scope.spawn(|| press(&s));
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut wrote = false;
        while Instant::now() < deadline {
            if control.next.load(Ordering::Acquire) >= 2 && control.saw_stop(1) {
                wrote = true;
                break;
            }
            std::thread::yield_now();
        }
        drop(lock);
        let _ = estop.join();
        wrote
    });
    drop(db);
    let (code, reply) = worker.join().unwrap();
    assert!(wrote, "库锁住时急停应重开串口写出 0x18: {code} {reply}");
}

#[test]
fn framing_finish_returns_the_connection_before_the_locked_delete() {
    let (_dir, db) = disk();
    let control = FrameControl::new(false);
    let s = frame_service(&db, &control);
    let service = Arc::clone(&s);
    let worker = std::thread::spawn(move || post(&service, "/api/device/framing", framing_body()));
    wait_motion(&control, &worker);
    let lock = db.lock().unwrap();
    control.release.store(true, Ordering::Release);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && !s.has_persistent_session() {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        s.has_persistent_session(),
        "完成时应先归还连接再写库: {}",
        control.lines.lock().unwrap().join(" | ")
    );
    let (code, reply) = press(&s);
    assert_eq!(code, 200, "{reply}");
    assert_eq!(
        control.next.load(Ordering::Acquire),
        1,
        "急停应借用归还的连接，不再另开: {reply}"
    );
    assert!(control.saw_stop(0), "{reply}");
    drop(lock);
    let (code, reply) = worker.join().unwrap();
    assert_eq!(code, 200, "{reply}");
}
