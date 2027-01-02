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
    assert_eq!(db.voice_devices().unwrap().len(), 64);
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
