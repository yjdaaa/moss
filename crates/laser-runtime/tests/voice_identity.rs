use laser_runtime::{RuntimeDb, VOICE_DEVICE_ALLOWED, VOICE_DEVICE_PENDING};
use std::sync::{Arc, Barrier};

fn visit(db: &RuntimeDb, client: &str) -> laser_runtime::VoiceDeviceRecord {
    db.voice_device_seen("dev", client, "", "", "", 1.).unwrap()
}

#[test]
fn pending_identity_conflict_survives_restart_and_requires_rebind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("voice.db");
    {
        let db = RuntimeDb::open(&path).unwrap();
        visit(&db, "first");
        visit(&db, "other");
        visit(&db, "first");
    }
    let db = RuntimeDb::open(&path).unwrap();
    for i in 0..70 {
        db.voice_device_seen(&format!("other-{i}"), "one", "", "", "", i as f64 + 2.)
            .unwrap();
    }
    let devices = db.voice_devices().unwrap();
    assert_eq!(devices.len(), 65);
    assert_eq!(devices.iter().filter(|d| !d.identity_conflict).count(), 64);
    assert!(db.voice_device("other-5").unwrap().is_none());
    assert!(db.voice_device("other-6").unwrap().is_some());
    let error = db
        .set_voice_device_status("dev", VOICE_DEVICE_ALLOWED, 2.)
        .unwrap_err();
    assert!(format!("{error:?}").contains("voice_device_identity_conflict"));
    let row = db.voice_device("dev").unwrap().unwrap();
    assert_eq!(row.status, VOICE_DEVICE_PENDING);
    assert_eq!(row.client_id, "first");
    assert_eq!(
        serde_json::to_value(&row).unwrap()["identity_conflict"],
        true
    );
    let bound = db
        .bind_usb_voice_device("dev", "usb", "", Some(row.status_revision), false, 3.)
        .unwrap()
        .unwrap();
    assert!(bound.is_allowed());
    assert_eq!(bound.client_id, "usb");
    assert_eq!(
        serde_json::to_value(&bound).unwrap()["identity_conflict"],
        false
    );
    assert_eq!(visit(&db, "other"), bound);
    db.delete_voice_device("dev", 4.).unwrap();
    visit(&db, "first");
    visit(&db, "other");
    db.delete_voice_device("dev", 5.).unwrap();
    visit(&db, "other");
    visit(&db, "");
    assert!(
        db.set_voice_device_status("dev", VOICE_DEVICE_ALLOWED, 6.)
            .unwrap()
    );
}

#[test]
fn concurrent_conflict_and_allow_serialize() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("race.db");
    let db = RuntimeDb::open(&path).unwrap();
    let peer = RuntimeDb::open(&path).unwrap();
    visit(&db, "first");
    let barrier = Arc::new(Barrier::new(2));
    let start = barrier.clone();
    let other = std::thread::spawn(move || {
        start.wait();
        visit(&peer, "other")
    });
    barrier.wait();
    let result = db.set_voice_device_status("dev", VOICE_DEVICE_ALLOWED, 2.);
    let observed = other.join().unwrap();
    let row = db.voice_device("dev").unwrap().unwrap();
    assert_eq!(row.client_id, "first");
    if observed.is_allowed() {
        assert!(result.unwrap());
        assert!(row.is_allowed());
    } else {
        assert!(format!("{:?}", result.unwrap_err()).contains("voice_device_identity_conflict"));
        assert_eq!(row.status, VOICE_DEVICE_PENDING);
    }
}

#[test]
fn full_conflict_queue_preserves_normal_registration_and_rejects_overflow() {
    let dir = tempfile::tempdir().unwrap();
    let db = RuntimeDb::open(dir.path().join("voice.db")).unwrap();
    for i in 0..64 {
        for client in ["first", "second"] {
            db.voice_device_seen(&format!("conflict-{i}"), client, "", "", "", 1.)
                .unwrap();
        }
    }
    visit(&db, "legit");
    assert!(
        db.set_voice_device_status("dev", VOICE_DEVICE_ALLOWED, 2.)
            .unwrap()
    );
    db.voice_device_seen("extra", "first", "", "", "", 3.)
        .unwrap();
    let error = db
        .voice_device_seen("extra", "second", "", "", "", 4.)
        .unwrap_err();
    assert!(format!("{error:?}").contains("voice_device_conflict_limit"));
    assert!(db.voice_device("extra").unwrap().is_none());
    assert!(
        !db.set_voice_device_status("extra", VOICE_DEVICE_ALLOWED, 5.)
            .unwrap()
    );
    for i in 0..64 {
        assert!(
            db.voice_device(&format!("conflict-{i}"))
                .unwrap()
                .unwrap()
                .identity_conflict
        );
    }
    assert!(db.voice_device("dev").unwrap().unwrap().is_allowed());
}

#[test]
fn only_conflicted_revocations_can_be_removed_and_registered_again() {
    use laser_runtime::{DeleteVoiceDeviceOutcome, VOICE_DEVICE_REVOKED};
    let dir = tempfile::tempdir().unwrap();
    let db = RuntimeDb::open(dir.path().join("voice.db")).unwrap();
    visit(&db, "first");
    visit(&db, "second");
    db.set_voice_device_status("dev", VOICE_DEVICE_REVOKED, 2.)
        .unwrap();
    assert_eq!(
        db.delete_voice_device("dev", 3.).unwrap(),
        DeleteVoiceDeviceOutcome::Deleted
    );
    assert!(db.voice_devices().unwrap().is_empty());
    assert!(
        !db.set_voice_device_status("dev", VOICE_DEVICE_ALLOWED, 4.)
            .unwrap()
    );
    assert_eq!(visit(&db, "second").status, VOICE_DEVICE_PENDING);
    assert!(
        db.set_voice_device_status("dev", VOICE_DEVICE_ALLOWED, 5.)
            .unwrap()
    );
    db.set_voice_device_status("dev", VOICE_DEVICE_REVOKED, 6.)
        .unwrap();
    assert_eq!(
        db.delete_voice_device("dev", 7.).unwrap(),
        DeleteVoiceDeviceOutcome::Revoked
    );
}
