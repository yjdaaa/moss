//! 普通请求与桌面批准重放的空跑承诺，独立于 X-Moss-Bench 门禁。
use super::*;
use laser_contracts::CallerContext;
use laser_device::{ConnectionSpec, DryRunTransport, FakeGrbl};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const ROUTE: &str = "/api/safe-action";
const BLOCKED: &str = "dry_run_required_but_disabled";

fn spec() -> ConnectionSpec {
    ConnectionSpec::Tcp {
        host: "127.0.0.1".into(),
        port: 23,
    }
}

fn service() -> ApiService {
    let db = Arc::new(Mutex::new(laser_runtime::RuntimeDb::open_memory().unwrap()));
    let svc = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_transport_factory(Arc::new(|_| panic!("在途任务不得另开连接")))
    .with_strict_mode(true)
    .with_runtime_db(db.clone())
    .with_approval_service(Arc::new(approval::ApprovalService::new(db)));
    svc.set_laser_connected_spec(&spec());
    svc
}

fn running(svc: &ApiService, id: &str) -> FakeGrbl {
    let fake = FakeGrbl::new([]);
    let transport = Arc::new(DryRunTransport::wrap(fake.clone(), svc.dry_run.clone()));
    let job = Arc::new(ActiveJob {
        workflow_id: id.into(),
        mode: "network",
        target: spec().canonical_target_key(),
        spec: Some(spec()),
        progress: Default::default(),
        cancel: Default::default(),
        started_at: std::time::Instant::now(),
        transport,
    });
    assert_eq!(job.transport.is_dry_run_latched(), svc.is_dry_run_active());
    svc.active_jobs.lock().unwrap().insert(id.into(), job);
    fake
}

fn action(name: &str) -> Value {
    json!({"connection_mode":"network", "host":"127.0.0.1", "telnet_port":23,
           "action":name, "confirmed":true, "require_dry_run":true})
}

fn request(svc: &ApiService, body: &Value) -> (u16, Value) {
    post_with_ctx(svc, ROUTE, body, CallerContext::Desktop)
}

fn assert_blocked((status, body): (u16, Value), fake: &FakeGrbl) {
    assert_eq!(
        status,
        400,
        "{body}, lines={:?}, realtime={:?}",
        fake.lines(),
        fake.realtime()
    );
    assert_eq!(body["success"], false, "{body}");
    assert_eq!(body["detail"]["error_code"], BLOCKED, "{body}");
    assert_eq!(
        body["result"],
        crate::workflow::DRY_RUN_REQUIRED_BLOCKED_MSG
    );
    assert!(fake.lines().is_empty() && fake.realtime().is_empty());
}

fn assert_replay_blocked(svc: &ApiService, route: &str, mut body: Value, fake: &FakeGrbl) {
    // 仅由批准时的 expected_dry_run 注入，原请求不带 require_dry_run。
    body.as_object_mut().unwrap().remove("require_dry_run");
    let session = svc.enable_desktop_session().unwrap();
    let (status, pending) = post_with_ctx(
        svc,
        route,
        &body,
        CallerContext::Lan {
            pairing_id: "dry-run-test".into(),
        },
    );
    assert_eq!(status, 202, "{pending}");
    let id = pending["result"]["approval_id"].as_str().unwrap();
    let approvals = svc.approvals().unwrap();
    let digest = approvals.get(id).unwrap().digest;
    assert!(fake.wire_events().is_empty());
    let response = desktop_request(
        svc,
        "POST",
        &format!("/v1/approvals/{id}/approve"),
        Some(&json!({"digest":digest, "expected_dry_run":true})),
        Some(&session),
    );
    assert_blocked(response, fake);
    let outcome = approvals.get(id).unwrap().outcome.unwrap();
    assert!(!outcome.success);
    assert_eq!(outcome.phase, Some(laser_contracts::ApprovalPhase::Failed));
    assert_eq!(outcome.error_code.as_deref(), Some(BLOCKED));
}

#[test]
fn live_overrides_require_original_latch_even_when_switch_is_on() {
    let svc = service();
    let fake = running(&svc, "wf-live");
    svc.dry_run.enable(None).unwrap();
    for name in ["power_plus_10", "feed_plus_10"] {
        assert_blocked(request(&svc, &action(name)), &fake);
    }
    let (status, body) = request(&svc, &json!({"action":"power_plus_10"}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(fake.realtime(), [0x9a]);
}

#[test]
fn approved_override_cannot_raise_live_job_power() {
    let svc = service();
    let fake = running(&svc, "wf-live");
    svc.dry_run.enable(None).unwrap();
    assert_replay_blocked(&svc, ROUTE, action("power_plus_10"), &fake);
}

#[test]
fn latched_job_accepts_realtime_overrides() {
    let svc = service();
    svc.dry_run.enable(None).unwrap();
    let fake = running(&svc, "wf-dry");
    for name in ["power_plus_10", "feed_plus_10"] {
        let (status, body) = request(&svc, &action(name));
        assert_eq!(status, 200, "{body}");
    }
    assert_eq!(fake.realtime(), [0x9a, 0x91]);
}

fn move_request() -> Value {
    let mut body = action("relative_move");
    body["x"] = json!(2);
    body["y"] = json!(0);
    body["feed_rate"] = json!(2000);
    body
}

fn moving_service(disable_on_open: bool, persistent: bool) -> (ApiService, FakeGrbl) {
    let svc = service();
    svc.dry_run.enable(Some(2000)).unwrap();
    let state = svc.dry_run.clone();
    let fake =
        FakeGrbl::new(["$32=1", "ok", "ok", "ok", "ok", "ok", "ok", "ok"].map(str::to_owned));
    let device = fake.clone();
    let factory: TransportFactory = Arc::new(move |_| {
        if disable_on_open {
            state.disable();
        }
        Ok(Box::new(device.clone()))
    });
    let svc = if persistent {
        svc.with_persistent_transport_factory(factory)
    } else {
        svc.with_transport_factory(factory)
    };
    (svc, fake)
}

fn assert_released(svc: &ApiService) {
    assert_eq!(svc.active_job_count(), 0);
    assert!(svc.uncertain_jobs.lock().unwrap().is_empty());
    assert!(svc.short_io_targets.lock().unwrap().is_empty());
    assert!(!svc.has_persistent_session());
    let target = jobs::target_open_mutex(&svc.target_open_locks, &spec().canonical_target_key());
    assert!(target.try_lock().is_ok());
    let launches = svc.launching_workflows.lock().unwrap();
    assert!(launches.active.is_empty() && launches.active_targets.is_empty());
}

#[test]
fn move_rechecks_latch_before_handshake_and_releases_reservation() {
    for persistent in [false, true] {
        let (svc, fake) = moving_service(true, persistent);
        let response = request(&svc, &move_request());
        assert!(!svc.is_dry_run_active(), "必须走到建连回调");
        assert_blocked(response, &fake);
        assert_released(&svc);
        assert_blocked(request(&svc, &move_request()), &fake);
    }
}

#[test]
fn approved_move_records_latch_failure_without_writes() {
    let (svc, fake) = moving_service(true, false);
    assert_replay_blocked(&svc, ROUTE, move_request(), &fake);
    assert!(!svc.is_dry_run_active());
    assert_released(&svc);
}

#[test]
fn approved_framing_records_latch_failure_without_writes() {
    let (svc, fake) = moving_service(true, false);
    assert_replay_blocked(
        &svc,
        "/api/device/framing",
        json!({
            "connection_mode":"network","network_host":"127.0.0.1","network_telnet_port":23,
            "min_x":0,"min_y":0,"max_x":10,"max_y":10,"power":0
        }),
        &fake,
    );
    assert!(!svc.is_dry_run_active());
    assert_released(&svc);
}

#[test]
fn latched_move_is_speed_limited_and_unrequested_move_is_unchanged() {
    for dry in [true, false] {
        let (svc, fake) = moving_service(false, false);
        let mut body = move_request();
        if !dry {
            svc.dry_run.disable();
            body.as_object_mut().unwrap().remove("require_dry_run");
        }
        let (status, reply) = request(&svc, &body);
        assert_eq!(status, 200, "{reply}");
        let lines = fake.lines();
        let movement = lines.iter().find(|line| line.contains("X2.000")).unwrap();
        if dry {
            assert!(
                movement.contains("G1") && movement.contains("S0") && movement.contains("F1000"),
                "{lines:?}"
            );
        } else {
            assert_eq!(movement, "G0 X2.000 Y0.000 F2000");
        }
        assert_released(&svc);
    }
}

#[test]
fn stop_and_status_ignore_dry_run_requirement() {
    for enabled in [false, true] {
        for name in [
            "emergency_stop",
            "soft_reset",
            "status",
            "pause",
            "stop_framing",
        ] {
            let svc = service();
            let fake = running(&svc, "framing-live");
            if enabled {
                svc.dry_run.enable(None).unwrap();
            }
            let (status, body) = request(&svc, &action(name));
            assert_eq!(status, 200, "{name}: {body}");
            let byte = match name {
                "status" => b'?',
                "pause" | "stop_framing" => b'!',
                _ => 0x18,
            };
            assert!(fake.realtime().contains(&byte), "{name}");
        }
    }
}

#[test]
fn laser_off_ignores_dry_run_requirement_even_if_switch_changes() {
    for (enabled, disable_on_open) in [(false, false), (true, false), (true, true)] {
        let (svc, fake) = moving_service(disable_on_open, false);
        if !enabled {
            svc.dry_run.disable();
        }
        let (status, body) = request(&svc, &action("laser_off"));
        assert_eq!(status, 200, "{body}");
        assert!(fake.lines().ends_with(&["M5".into(), "S0".into()]));
    }
}
