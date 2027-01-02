use super::*;
use laser_runtime::RuntimeDb;
use serde_json::json;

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
