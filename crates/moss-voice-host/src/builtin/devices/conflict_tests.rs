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
