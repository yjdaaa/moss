use super::*;
use laser_host::HostApplication;
use std::{
    sync::{atomic::AtomicUsize, mpsc},
    thread,
};

fn coordinator() -> Arc<HomeControlCoordinator> {
    Arc::new(HomeControlCoordinator {
        api: Weak::new(),
        db: Weak::new(),
        settings_file: PathBuf::new(),
        pending: Mutex::new(HashMap::new()),
        send_fence: Mutex::new(()),
        test_fixture: None,
    })
}
fn add_fake_pending(
    coordinator: &HomeControlCoordinator,
    id: &str,
    active: Arc<AtomicBool>,
    voice: Arc<AtomicBool>,
) {
    let plan = HomeControlPlan {
        action: HomeAction::TurnOn,
        arguments: json!({}),
        service_path: "/api/services/light/turn_on".into(),
        body: json!({"entity_id":"light.synthetic"}),
        entity_id: "light.synthetic".into(),
        policy_revision: 1,
        credential_revision: 1,
        requires_dedicated_approval: true,
    };
    coordinator.pending.lock().unwrap().insert(
        id.to_owned(),
        Pending {
            device: "fake-device".into(),
            session: "fake-session".into(),
            permit: voice,
            active,
            approving: Arc::new(AtomicBool::new(false)),
            fingerprint: "fake".into(),
            plan,
        },
    );
}

#[test]
fn nv15_invalidation_does_not_revoke_unrelated_voice_session() {
    let manager = coordinator();
    let voice = Arc::new(AtomicBool::new(true));
    let first = Arc::new(AtomicBool::new(true));
    let second = Arc::new(AtomicBool::new(true));
    add_fake_pending(&manager, "first", first.clone(), voice.clone());
    add_fake_pending(&manager, "second", second.clone(), voice.clone());
    manager.invalidate_request("first").unwrap();
    assert!(!first.load(Ordering::Acquire));
    assert!(second.load(Ordering::Acquire));
    assert!(voice.load(Ordering::Acquire));
    manager.invalidate_pending().unwrap();
    assert!(!second.load(Ordering::Acquire));
    assert!(voice.load(Ordering::Acquire));
    assert!(manager.pending.lock().unwrap().is_empty());
}

#[test]
fn nv15_revocation_cannot_pass_final_post_send_fence() {
    let manager = coordinator();
    let voice = Arc::new(AtomicBool::new(true));
    let active = Arc::new(AtomicBool::new(true));
    add_fake_pending(&manager, "one", active.clone(), voice.clone());
    let entered = manager.send_fence.lock().unwrap();
    let (tx, rx) = mpsc::channel();
    let gate = manager.clone();
    let mutator = thread::spawn(move || {
        gate.fence_sensitive_change(|| {
            tx.send("credential-revoked").unwrap();
        })
        .unwrap();
    });
    // The occupied send fence linearizes an already-started send before
    // revocation; invalidation and credential mutation share the fence.
    assert!(active.load(Ordering::Acquire));
    assert!(
        rx.try_recv().is_err(),
        "mutation cannot pass an occupied fence"
    );
    drop(entered);
    mutator.join().unwrap();
    assert!(!active.load(Ordering::Acquire));
    assert_eq!(rx.try_recv().unwrap(), "credential-revoked");
    assert!(voice.load(Ordering::Acquire));
    // A synthetic sender after the fence cannot issue a command, even if
    // the original independent voice permit is still allowed.
    let sends = AtomicUsize::new(0);
    {
        let _guard = manager.send_fence.lock().unwrap();
        if active.load(Ordering::Acquire) && voice.load(Ordering::Acquire) {
            sends.fetch_add(1, Ordering::AcqRel);
        }
    }
    assert_eq!(sends.load(Ordering::Acquire), 0);
}

#[test]
fn nv15_private_cancel_serializes_and_disallows_stale_approval_send() {
    let manager = coordinator();
    let voice = Arc::new(AtomicBool::new(true));
    let item = Arc::new(AtomicBool::new(true));
    add_fake_pending(&manager, "approval-A", item.clone(), voice.clone());
    let _other = Arc::new(AtomicBool::new(true));
    add_fake_pending(&manager, "approval-B", _other.clone(), voice.clone());
    let guard = manager.send_fence.lock().unwrap();
    let first = manager.clone();
    let cancellation = thread::spawn(move || {
        first
            .fence_request_change("approval-A", || "cancelled")
            .unwrap()
    });
    assert!(item.load(Ordering::Acquire));
    assert!(
        _other.load(Ordering::Acquire),
        "another approval stays independent"
    );
    drop(guard);
    assert_eq!(cancellation.join().unwrap(), "cancelled");
    assert!(!item.load(Ordering::Acquire));
    assert!(manager.pending.lock().unwrap().get("approval-A").is_none());
    assert!(manager.pending.lock().unwrap().get("approval-B").is_some());
}

#[test]
fn without_configuration_or_consent_nothing_is_planned_or_approved() {
    let manager = coordinator();
    assert!(!manager.enabled());
    assert!(!manager.can_approve("missing"));
    assert_eq!(manager.consent(true, 1, 1, true), Err("home_disabled"));
    assert_eq!(
        manager.prepare("fake", "fake", "hass_set_state", &json!({}), &[], |_| true),
        Err("home_disabled")
    );
    assert_eq!(
        manager.approve("fake", "fake", false),
        Err("home_confirmation_required")
    );
    assert_eq!(manager.approve("fake", "fake", true), Err("home_disabled"));
    assert!(manager.pending.lock().unwrap().is_empty());
}

/// 2026-10-14 起：配置齐全但用户没有同意（没有 GRANT）时，语音不能发起控制，也不显示为已开启。
#[test]
fn configured_but_unconsented_home_control_stays_off() {
    let f = integrated(false);
    f.host.db.lock().unwrap().delete_secret(GRANT).unwrap();
    let plain = Arc::new(HomeControlCoordinator {
        api: Arc::downgrade(&f.host.api_service),
        db: Arc::downgrade(&f.host.db),
        settings_file: f.host.runtime_root.path.join("settings.json"),
        pending: Mutex::new(HashMap::new()),
        send_fence: Mutex::new(()),
        test_fixture: None,
    });
    assert!(!plain.enabled());
    assert_eq!(
        plain.prepare(
            "synthetic-device",
            "synthetic-session",
            "hass_set_state",
            &json!({"entity":"台灯","action":"turn_on"}),
            &["台灯".into()],
            |_| true
        ),
        Err("home_disabled")
    );
    assert_eq!(f.calls.lock().unwrap().sends, 0);
}

#[derive(Default)]
struct Calls {
    sends: usize,
    reads: usize,
}
struct FakeTransport {
    calls: Arc<Mutex<Calls>>,
    fail: bool,
}
impl HomeControlTransport for FakeTransport {
    fn submit_once(&mut self, path: &str, body: &Value) -> Result<(), ()> {
        assert_eq!(path, "/api/services/light/turn_on");
        assert_eq!(body, &json!({"entity_id":"light.desk"}));
        self.calls.lock().unwrap().sends += 1;
        if self.fail { Err(()) } else { Ok(()) }
    }
    fn read_target_state(&mut self, id: &str, budget: std::time::Duration) -> Result<String, ()> {
        assert_eq!(id, "light.desk");
        assert!(!budget.is_zero());
        self.calls.lock().unwrap().reads += 1;
        Ok("on".into())
    }
}
struct Integrated {
    coordinator: Arc<HomeControlCoordinator>,
    host: Arc<HostApplication>,
    calls: Arc<Mutex<Calls>>,
    _root: tempfile::TempDir,
}
fn integrated(fail: bool) -> Integrated {
    use moss_voice::settings::{BuiltinHomeEntity, HomeApprovalPreference};
    let root = tempfile::tempdir().unwrap();
    let host = Arc::new(HostApplication::init_with_runtime_dir(Some(root.path())).unwrap());
    let mut config = BuiltinHomeAssistant {
        enabled: false,
        base_url: "https://ha.example.test/".into(),
        entities: vec![BuiltinHomeEntity {
            entity_id: "light.desk".into(),
            alias: "台灯".into(),
            enabled: true,
            policy: HomeApprovalPreference::Ask,
            direct_confirmed: false,
            media: vec![],
        }],
    };
    let mut second = config.entities[0].clone();
    second.entity_id = "light.hall".into();
    second.alias = "走廊灯".into();
    config.entities.push(second);
    let policy = moss_voice::settings::save_home_offline(
        &host.runtime_root.path.join("settings.json"),
        &config,
        0,
    )
    .unwrap();
    let credential = {
        let db = host.db.lock().unwrap();
        db.voice_device_seen("synthetic-device", "synthetic-client", "", "", "", now())
            .unwrap();
        let revision = db
            .update_home_token_if_revision(
                0,
                Some("synthetic-home-token-not-real-credentials"),
                now(),
            )
            .unwrap()
            .unwrap();
        db.set_secret(
            GRANT,
            &format!("{policy}:{revision}:{}", "a".repeat(64)),
            now(),
        )
        .unwrap();
        revision
    };
    host.api_service
        .set_voice_device_status(
            "synthetic-device",
            laser_runtime::VOICE_DEVICE_ALLOWED,
            now(),
        )
        .unwrap();
    host.api_service
        .register_voice_session("synthetic-device", "synthetic-client", "synthetic-session")
        .unwrap();
    let mut discovery = home_readonly::Discovery {
        policy_revision: policy,
        credential_revision: credential,
        entities: vec![home_readonly::DiscoveredEntity {
            entity_id: "light.desk".into(),
            state: "off".into(),
            last_updated: "synthetic-now".into(),
            attributes: json!({}),
            actions_available: vec!["turn_on".into(), "turn_off".into()],
        }],
    };
    let mut second = discovery.entities[0].clone();
    second.entity_id = "light.hall".into();
    discovery.entities.push(second);
    let calls = Arc::new(Mutex::new(Calls::default()));
    let coordinator = Arc::new(HomeControlCoordinator {
        api: Arc::downgrade(&host.api_service),
        db: Arc::downgrade(&host.db),
        settings_file: host.runtime_root.path.join("settings.json"),
        pending: Mutex::new(HashMap::new()),
        send_fence: Mutex::new(()),
        test_fixture: Some(TestFixture {
            discovery,
            transport: Mutex::new(Some(Box::new(FakeTransport {
                calls: calls.clone(),
                fail,
            }))),
        }),
    });
    Integrated {
        coordinator,
        host,
        calls,
        _root: root,
    }
}
fn request(f: &Integrated) -> (String, String) {
    let reply = f
        .coordinator
        .prepare(
            "synthetic-device",
            "synthetic-session",
            "hass_set_state",
            &json!({"entity":"台灯","action":"turn_on"}),
            &["台灯".into()],
            |_| true,
        )
        .unwrap();
    let id = reply["approval_id"].as_str().unwrap().to_owned();
    let record = ApprovalService::new(f.host.db.clone()).get(&id).unwrap();
    assert_eq!(record.status, ApprovalStatus::Pending);
    assert_eq!(f.calls.lock().unwrap().sends, 0);
    (id, record.digest)
}
#[test]
fn integrated_home_plan_approval_consumption_and_replay_use_real_sqlite() {
    let f = integrated(false);
    let (id, digest) = request(&f);
    assert!(f.coordinator.can_approve(&id));
    let reply = f.coordinator.approve(&id, &digest, true).unwrap();
    assert_eq!(reply["status"], "executed");
    let calls = f.calls.lock().unwrap();
    assert_eq!(calls.sends, 1);
    assert_eq!(calls.reads, 1);
    drop(calls);
    assert!(!f.coordinator.can_approve(&id));
    assert!(f.coordinator.approve(&id, &digest, true).is_err());
    assert_eq!(f.calls.lock().unwrap().sends, 1);
    assert!(
        ApprovalService::new(f.host.db.clone())
            .get(&id)
            .unwrap()
            .outcome
            .is_some()
    );
}
#[test]
fn integrated_home_private_cancel_revoke_and_digest_reject_before_any_send() {
    let f = integrated(false);
    let (id, digest) = request(&f);
    let service = ApprovalService::new(f.host.db.clone());
    let cancelled = f
        .coordinator
        .fence_request_change(&id, || service.cancel_home_control(&id, &digest))
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.status, ApprovalStatus::Rejected);
    assert!(f.coordinator.approve(&id, &digest, true).is_err());
    assert_eq!(f.calls.lock().unwrap().sends, 0);
    let f = integrated(false);
    let (id, _digest) = request(&f);
    assert!(f.coordinator.approve(&id, &"0".repeat(64), true).is_err());
    assert_eq!(f.calls.lock().unwrap().sends, 0);
    // Different fixture so its fake transport remains available for the
    // revocation assertion, independent of a failed digest attempt.
    let f = integrated(false);
    let (id, digest) = request(&f);
    f.host
        .api_service
        .set_voice_device_status(
            "synthetic-device",
            laser_runtime::VOICE_DEVICE_REVOKED,
            now(),
        )
        .unwrap();
    assert!(!f.coordinator.can_approve(&id));
    assert!(f.coordinator.approve(&id, &digest, true).is_err());
    assert_eq!(f.calls.lock().unwrap().sends, 0);
}
#[test]
fn integrated_home_unknown_delivery_is_persisted_and_never_replayed() {
    let f = integrated(true);
    let (id, digest) = request(&f);
    let reply = f.coordinator.approve(&id, &digest, true).unwrap();
    assert_eq!(reply["status"], "failed");
    assert_eq!(f.calls.lock().unwrap().sends, 1);
    assert_eq!(f.calls.lock().unwrap().reads, 0);
    let record = ApprovalService::new(f.host.db.clone()).get(&id).unwrap();
    assert_eq!(
        record.outcome.unwrap().phase,
        Some(laser_contracts::ApprovalPhase::Unknown)
    );
    assert!(f.coordinator.approve(&id, &digest, true).is_err());
    assert_eq!(f.calls.lock().unwrap().sends, 1);
}
#[test]
fn external_rejection_drops_stale_pending_in_can_approve_and_approve() {
    // Case 1: rejected via ApprovalService (/v1/approvals/{id}/reject) then checked via can_approve
    let f = integrated(false);
    let (id, digest) = request(&f);
    assert!(f.coordinator.pending.lock().unwrap().contains_key(&id));
    ApprovalService::new(f.host.db.clone())
        .reject(&id, Some("user rejected"))
        .unwrap();
    assert!(!f.coordinator.can_approve(&id));
    assert!(!f.coordinator.pending.lock().unwrap().contains_key(&id));
    assert_eq!(f.calls.lock().unwrap().sends, 0);

    // Case 2: rejected via ApprovalService (/v1/approvals/{id}/reject) then approve called directly
    let f = integrated(false);
    let (id, digest_two) = request(&f);
    let _ = digest;
    assert!(f.coordinator.pending.lock().unwrap().contains_key(&id));
    ApprovalService::new(f.host.db.clone())
        .reject(&id, Some("user rejected"))
        .unwrap();
    assert!(f.coordinator.approve(&id, &digest_two, true).is_err());
    assert!(!f.coordinator.pending.lock().unwrap().contains_key(&id));
    assert_eq!(f.calls.lock().unwrap().sends, 0);
}

#[test]
fn integrated_set_temperature_confirms_via_guarded_snapshot_on_second_poll() {
    use moss_voice::settings::{BuiltinHomeEntity, HomeApprovalPreference};

    struct ClimateFake {
        calls: Arc<Mutex<Calls>>,
    }
    impl HomeControlTransport for ClimateFake {
        fn submit_once(&mut self, path: &str, body: &Value) -> Result<(), ()> {
            assert_eq!(path, "/api/services/climate/set_temperature");
            assert_eq!(
                body,
                &json!({"entity_id": "climate.room", "temperature": 24.0})
            );
            self.calls.lock().unwrap().sends += 1;
            Ok(())
        }
        fn read_target_state(&mut self, _: &str, _: std::time::Duration) -> Result<String, ()> {
            unreachable!("SetTemperature must observe via read_target_snapshot")
        }
        fn read_target_snapshot(
            &mut self,
            id: &str,
            budget: std::time::Duration,
        ) -> Result<(String, Value), ()> {
            assert_eq!(id, "climate.room");
            assert!(!budget.is_zero());
            let mut guard = self.calls.lock().unwrap();
            guard.reads += 1;
            if guard.reads == 1 {
                Ok(("heat".into(), json!({"temperature": 20.0})))
            } else {
                Ok(("heat".into(), json!({"temperature": 24.0})))
            }
        }
    }

    let root = tempfile::tempdir().unwrap();
    let host = Arc::new(HostApplication::init_with_runtime_dir(Some(root.path())).unwrap());
    let config = BuiltinHomeAssistant {
        enabled: false,
        base_url: "https://ha.example.test/".into(),
        entities: vec![BuiltinHomeEntity {
            entity_id: "climate.room".into(),
            alias: "空调".into(),
            enabled: true,
            policy: HomeApprovalPreference::Ask,
            direct_confirmed: false,
            media: vec![],
        }],
    };
    let policy = moss_voice::settings::save_home_offline(
        &host.runtime_root.path.join("settings.json"),
        &config,
        0,
    )
    .unwrap();
    let credential = {
        let db = host.db.lock().unwrap();
        db.voice_device_seen("synthetic-device", "synthetic-client", "", "", "", now())
            .unwrap();
        let revision = db
            .update_home_token_if_revision(
                0,
                Some("synthetic-home-token-not-real-credentials"),
                now(),
            )
            .unwrap()
            .unwrap();
        db.set_secret(
            GRANT,
            &format!("{policy}:{revision}:{}", "b".repeat(64)),
            now(),
        )
        .unwrap();
        revision
    };
    host.api_service
        .set_voice_device_status(
            "synthetic-device",
            laser_runtime::VOICE_DEVICE_ALLOWED,
            now(),
        )
        .unwrap();
    host.api_service
        .register_voice_session("synthetic-device", "synthetic-client", "synthetic-session")
        .unwrap();
    let discovery = home_readonly::Discovery {
        policy_revision: policy,
        credential_revision: credential,
        entities: vec![home_readonly::DiscoveredEntity {
            entity_id: "climate.room".into(),
            state: "heat".into(),
            last_updated: "synthetic-now".into(),
            attributes: json!({"min_temp": 17.0, "max_temp": 28.0, "temperature": 20.0}),
            actions_available: vec!["set_temperature".into()],
        }],
    };
    let calls = Arc::new(Mutex::new(Calls::default()));
    let coordinator = Arc::new(HomeControlCoordinator {
        api: Arc::downgrade(&host.api_service),
        db: Arc::downgrade(&host.db),
        settings_file: host.runtime_root.path.join("settings.json"),
        pending: Mutex::new(HashMap::new()),
        send_fence: Mutex::new(()),
        test_fixture: Some(TestFixture {
            discovery,
            transport: Mutex::new(Some(Box::new(ClimateFake {
                calls: calls.clone(),
            }))),
        }),
    });
    let reply = coordinator
        .prepare(
            "synthetic-device",
            "synthetic-session",
            "hass_set_state",
            &json!({"entity": "空调", "action": "set_temperature", "temperature": 24.0}),
            &["空调".into()],
            |_| true,
        )
        .unwrap();
    let id = reply["approval_id"].as_str().unwrap().to_owned();
    let digest = ApprovalService::new(host.db.clone())
        .get(&id)
        .unwrap()
        .digest;
    let outcome = coordinator.approve(&id, &digest, true).unwrap();
    assert_eq!(outcome["status"], "executed");
    assert_eq!(outcome["outcome"]["success"], true);
    assert_eq!(outcome["outcome"]["phase"], "completed");
    let c = calls.lock().unwrap();
    assert_eq!((c.sends, c.reads), (1, 2));
}

#[test]
fn consent_disable_expires_open_home_control_approvals_in_sqlite_without_touching_others() {
    let f = integrated(false);
    let read_grant_key = "voice.homeassistant.voice_read_consent";
    {
        let db = f.host.db.lock().unwrap();
        db.set_secret(read_grant_key, "1:1", now()).unwrap();
    }
    let (home_id, _digest) = request(&f);
    let service = ApprovalService::new(f.host.db.clone());
    let framing = service
        .create(NewApproval {
            owner: None,
            voice_permit: None,
            kind: ApprovalKind::Framing,
            target_record: "framing".into(),
            source: ApprovalSource::Lan,
            session_id: Some("lan-session".into()),
            request_id: None,
            summary: "无关走边框待批单".into(),
            facts: serde_json::Map::new(),
            connection: ApprovalConnection::Network {
                host: "192.0.2.10".into(),
                port: 23,
            },
            request: serde_json::Map::new(),
            client: "lan:test".into(),
            removed_fields: vec![],
        })
        .unwrap();

    f.coordinator.consent(false, 1, 1, true).unwrap();

    assert!(!f.coordinator.enabled());
    assert!(!f.coordinator.can_approve(&home_id));
    assert_eq!(
        service.get(&home_id).unwrap().status,
        ApprovalStatus::Expired,
        "关闭语音控制后，SQLite 里未结的 home_control 待批单必须同步置为 expired"
    );
    let pending_home = service
        .list_active_readonly(Some(ApprovalStatus::Pending), 50)
        .unwrap()
        .into_iter()
        .filter(|r| r.kind == ApprovalKind::HomeControl)
        .count();
    assert_eq!(
        pending_home, 0,
        "关闭语音控制后待批列表不得残留 home_control"
    );
    assert_eq!(
        service.get(&framing.approval_id).unwrap().status,
        ApprovalStatus::Pending,
        "关闭家居控制不得误伤其他类别审批"
    );
    assert_eq!(
        f.host
            .db
            .lock()
            .unwrap()
            .get_secret(read_grant_key)
            .unwrap()
            .as_deref(),
        Some("1:1"),
        "关闭家居语音控制不得误删只读查询授权"
    );
}

fn policy_edit(confirmed: bool) -> HomeEdit {
    HomeEdit::Policy {
        entity_ids: vec!["light.desk".into()],
        policy: moss_voice::settings::HomeApprovalPreference::Allow,
        confirmed,
        expected_revision: 1,
        expected_credential_revision: 1,
    }
}

fn direct_fixture(fail: bool) -> Integrated {
    let mut f = integrated(fail);
    let (id, _) = request(&f);
    assert!(f.coordinator.save_settings(policy_edit(false)).is_err());
    assert!(f.coordinator.can_approve(&id));
    f.coordinator.save_settings(policy_edit(true)).unwrap();
    assert!(f.coordinator.enabled());
    assert_eq!(
        ApprovalService::new(f.host.db.clone())
            .get(&id)
            .unwrap()
            .status,
        ApprovalStatus::Expired
    );
    Arc::get_mut(&mut f.coordinator)
        .unwrap()
        .test_fixture
        .as_mut()
        .unwrap()
        .discovery
        .policy_revision = 2;
    f
}

fn control(
    f: &Integrated,
    targets: &[String],
    valid: impl Fn(&str) -> bool,
) -> Result<Value, &'static str> {
    f.coordinator.prepare(
        "synthetic-device",
        "synthetic-session",
        "hass_set_state",
        &json!({"entity":"台灯","action":"turn_on"}),
        targets,
        valid,
    )
}

#[test]
fn policy_executes_once_and_records_source_even_on_unknown_delivery() {
    for fail in [false, true] {
        let f = direct_fixture(fail);
        let reply = control(&f, &["台灯".into()], |_| true).unwrap();
        let id = reply["approval_id"].as_str().unwrap();
        let record = ApprovalService::new(f.host.db.clone()).get(id).unwrap();
        assert_eq!(record.request.unwrap()["approved_by"], "policy");
        assert_eq!(
            record.outcome.unwrap().phase,
            Some(if fail {
                laser_contracts::ApprovalPhase::Unknown
            } else {
                laser_contracts::ApprovalPhase::Completed
            })
        );
        assert!(f.coordinator.approve(id, &record.digest, true).is_err());
        assert_eq!(f.calls.lock().unwrap().sends, 1);
        assert_eq!(f.calls.lock().unwrap().reads, usize::from(!fail));
    }
}

#[test]
fn mixed_batch_requires_desktop_even_for_direct_light() {
    let f = direct_fixture(false);
    let reply = control(&f, &["台灯".into(), "light.hall".into()], |_| true).unwrap();
    assert_eq!(reply["approval_required"], true);
    assert_eq!(f.calls.lock().unwrap().sends, 0);
}

#[test]
fn withdrawn_before_post_never_sends() {
    for allowed_checks in 0..4 {
        let f = direct_fixture(false);
        let checks = AtomicUsize::new(0);
        let _ = control(&f, &["台灯".into()], |_| {
            checks.fetch_add(1, Ordering::SeqCst) < allowed_checks
        });
        assert_eq!(f.calls.lock().unwrap().sends, 0);
    }
}

#[test]
fn revocation_during_policy_dispatch_prevents_post() {
    for change in ["policy", "token", "control"] {
        let f = direct_fixture(false);
        let (before_tx, before_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        thread::scope(|scope| {
            let manager = &f.coordinator;
            let sender = scope.spawn(move || {
                let checks = AtomicUsize::new(0);
                manager.prepare(
                    "synthetic-device",
                    "synthetic-session",
                    "hass_set_state",
                    &json!({"entity":"台灯","action":"turn_on"}),
                    &["台灯".into()],
                    |_| {
                        // Pause after policy approval and before one-shot consumption.
                        if checks.fetch_add(1, Ordering::SeqCst) == 2 {
                            before_tx.send(()).unwrap();
                            resume_rx.recv().unwrap();
                        }
                        true
                    },
                )
            });
            before_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            match change {
                "policy" => manager
                    .save_settings(HomeEdit::Policy {
                        entity_ids: vec!["light.desk".into()],
                        policy: moss_voice::settings::HomeApprovalPreference::Ask,
                        confirmed: false,
                        expected_revision: 2,
                        expected_credential_revision: 1,
                    })
                    .unwrap(),
                "token" => {
                    manager
                        .fence_sensitive_change(|| {
                            assert_eq!(
                                f.host
                                    .db
                                    .lock()
                                    .unwrap()
                                    .update_home_token_if_revision(1, None, now())
                                    .unwrap(),
                                Some(2)
                            );
                        })
                        .unwrap();
                }
                _ => manager.consent(false, 2, 1, true).unwrap(),
            }
            resume_tx.send(()).unwrap();
            assert!(sender.join().unwrap().is_err());
        });
        assert_eq!(f.calls.lock().unwrap().sends, 0);
    }
}
