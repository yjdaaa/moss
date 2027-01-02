use super::*;

fn registry(path: &std::path::Path) -> DbRegistry {
    let host = Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(path)).unwrap());
    DbRegistry {
        db: host.db.clone(),
        host,
        settings_file: laser_runtime::settings_store::settings_path(path),
        chat_log_enabled: Default::default(),
        chat_log_epoch: Default::default(),
    }
}

fn visit(device: &str, client: &str) -> DeviceVisit {
    DeviceVisit {
        device_id: device.into(),
        client_id: client.into(),
        model: String::new(),
        firmware_version: String::new(),
        ip: String::new(),
    }
}

#[test]
fn removed_conflicts_require_manual_allow_after_restart_and_eviction() {
    for revoke in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        {
            let r = registry(path);
            r.seen(&visit("dev", "first")).unwrap();
            r.seen(&visit("dev", "second")).unwrap();
            let db = r.db.lock().unwrap();
            if revoke {
                db.set_voice_device_status("dev", "revoked", 2.).unwrap();
            }
            assert_eq!(
                db.delete_voice_device("dev", 3.).unwrap(),
                laser_runtime::DeleteVoiceDeviceOutcome::Deleted
            );
            moss_voice::settings::update_voice(&r.settings_file, |s| {
                s.builtin_local.auto_allow_devices = true;
                Ok(())
            })
            .unwrap();
        }
        let r = registry(path);
        assert_eq!(
            r.seen(&visit("fresh", "new")).unwrap(),
            DeviceStatus::Allowed
        );
        let next = visit("dev", "second");
        assert_eq!(r.seen(&next).unwrap(), DeviceStatus::Pending);
        assert!(!r.allow_tokenless_session("dev", "second"));
        {
            let db = r.db.lock().unwrap();
            for i in 0..64 {
                db.voice_device_seen(&format!("other-{i}"), "other", "", "", "", now() + 1.)
                    .unwrap();
            }
            assert!(db.voice_device("dev").unwrap().is_none());
        }
        assert_eq!(r.seen(&next).unwrap(), DeviceStatus::Pending);
        assert!(
            r.db.lock()
                .unwrap()
                .set_voice_device_status("dev", "allowed", now())
                .unwrap()
        );
        assert_eq!(r.seen(&next).unwrap(), DeviceStatus::Allowed);
    }
}

#[test]
fn conflict_limit_reports_registration_error_code() {
    let temp = tempfile::tempdir().unwrap();
    let r = registry(temp.path());
    for i in 0..64 {
        let id = format!("dev-{i}");
        r.seen(&visit(&id, "first")).unwrap();
        r.seen(&visit(&id, "second")).unwrap();
    }
    r.seen(&visit("extra", "first")).unwrap();
    assert_eq!(
        r.seen(&visit("extra", "second")).unwrap_err(),
        "voice_device_conflict_limit"
    );
}

#[test]
fn full_conflicts_pause_auto_allow_until_a_slot_is_freed() {
    let temp = tempfile::tempdir().unwrap();
    let r = registry(temp.path());
    for i in 0..64 {
        let id = format!("dev-{i}");
        r.seen(&visit(&id, "first")).unwrap();
        r.seen(&visit(&id, "second")).unwrap();
    }
    r.seen(&visit("overflow", "first")).unwrap();
    moss_voice::settings::update_voice(&r.settings_file, |s| {
        s.builtin_local.auto_allow_devices = true;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        r.seen(&visit("overflow", "second")).unwrap_err(),
        "voice_device_conflict_limit"
    );
    assert!(
        r.db.lock()
            .unwrap()
            .voice_device("overflow")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        r.seen(&visit("overflow", "second")).unwrap(),
        DeviceStatus::Pending
    );
    assert_eq!(
        r.seen(&visit("fresh", "one")).unwrap(),
        DeviceStatus::Pending
    );
    {
        let db = r.db.lock().unwrap();
        assert!(
            db.set_voice_device_status("fresh", "allowed", now())
                .unwrap()
        );
        assert!(db.voice_device("fresh").unwrap().unwrap().is_allowed());
        db.delete_voice_device("dev-0", now()).unwrap();
        db.delete_voice_device("overflow", now()).unwrap();
    }
    assert_eq!(r.seen(&visit("new", "one")).unwrap(), DeviceStatus::Allowed);
    assert_eq!(
        r.seen(&visit("overflow", "second")).unwrap(),
        DeviceStatus::Allowed
    );
    assert_eq!(
        r.seen(&visit("dev-0", "second")).unwrap(),
        DeviceStatus::Pending
    );
}

#[test]
fn stale_allow_dialog_cannot_approve_replacement_client() {
    let temp = tempfile::tempdir().unwrap();
    let r = registry(temp.path());
    let builtin = init(Some(r.host.clone())).0.unwrap();
    r.seen(&visit("dev", "opened")).unwrap();
    let reviewed = r.db.lock().unwrap().voice_device("dev").unwrap().unwrap();
    r.db.lock()
        .unwrap()
        .delete_voice_device("dev", now())
        .unwrap();
    r.seen(&visit("dev", "replacement")).unwrap();
    let result = builtin.set_device_status_checked(
        &reviewed.device_id,
        "allowed",
        Some(&reviewed.client_id),
    );
    assert!(result.is_err(), "旧弹窗不能授权替换后的设备");
    let error = result.unwrap_err();
    assert_eq!(error.status, 409);
    assert_eq!(error.code, "voice_device_identity_changed");
    assert_eq!(error.message, "这台设备的身份刚刚变了，请重新核对后再允许");
    let current = r.db.lock().unwrap().voice_device("dev").unwrap().unwrap();
    assert_eq!(current.status, "pending");
    assert_eq!(current.client_id, "replacement");
    builtin
        .set_device_status_checked(&current.device_id, "allowed", Some(&current.client_id))
        .unwrap();
    assert!(
        r.db.lock()
            .unwrap()
            .voice_device("dev")
            .unwrap()
            .unwrap()
            .is_allowed()
    );
}
