use super::*;

#[test]
fn global_pin_budget_survives_challenges_and_success() {
    let auth = AuthManager::new();
    auth.set_static_pin_at(Some("357901"), 100).unwrap();
    for i in 0..19 {
        assert_eq!(
            auth.pair(&format!("peer-{i}"), "wrong", 100),
            Err(AuthError::Invalid)
        );
    }
    auth.pair("phone", "357901", 101).unwrap();
    let code = auth.issue_code(102).unwrap();
    auth.pair("tablet", &code.code, 103).unwrap();
    assert_eq!(
        auth.pair("next", "wrong", 104),
        Err(AuthError::Locked(3596))
    );
    let code = auth.issue_code(105).unwrap();
    assert_eq!(auth.pair("fresh", "357901", 106), Err(AuthError::Invalid));
    auth.pair("phone", &code.code, 107).unwrap();
    assert_eq!(
        auth.pair("fresh", "357901", 108),
        Err(AuthError::Locked(3592))
    );
    auth.pair("fresh", "357901", 3700).unwrap();
}

#[test]
fn twenty_failures_invalidate_only_current_challenge() {
    let auth = AuthManager::new();
    let old = auth.issue_code(100).unwrap();
    for i in 0..20 {
        assert!(auth.pair(&format!("peer-{i}"), "wrong", 101).is_err());
    }
    assert_eq!(auth.pair("phone", &old.code, 102), Err(AuthError::Invalid));
    let fresh = auth.issue_code(102).unwrap();
    auth.pair("phone", &fresh.code, 103).unwrap();
}

#[test]
fn paused_pin_http_returns_retry_after() {
    let auth = std::sync::Arc::new(AuthManager::new());
    auth.set_static_pin(Some("357901")).unwrap();
    let now = unix_seconds();
    for i in 0..20 {
        assert!(auth.pair(&format!("peer-{i}"), "wrong", now).is_err());
    }
    let service = phone_service(auth.clone());
    let body = r#"{"pairing_code":"357901"}"#;
    let req = format!(
        "POST /v1/auth/pair HTTP/1.1\r\nHost: remote\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let response = service.handle_http_from(req.as_bytes(), false, "192.0.2.1", None);
    let text = String::from_utf8_lossy(&response);
    assert!(text.starts_with("HTTP/1.1 429"));
    assert!(text.to_lowercase().contains("retry-after: "));
    let code = auth.issue_code(now).unwrap().code;
    let wrong = req.replace("357901", "xxxxxx");
    let response = service.handle_http_from(wrong.as_bytes(), false, "192.0.2.1", None);
    let text = String::from_utf8_lossy(&response);
    assert!(text.starts_with("HTTP/1.1 400") && !text.to_lowercase().contains("retry-after"));
    let right = req.replace("357901", &code);
    let response = service.handle_http_from(right.as_bytes(), false, "192.0.2.1", None);
    assert!(response.starts_with(b"HTTP/1.1 200"));
}

#[test]
fn legacy_credentials_age_from_first_load_and_touch_once_daily() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_owned();
    let pin = crate::sha256_hex(b"357901");
    let key = crate::sha256_hex(b"legacy");
    let bearer = base64::engine::general_purpose::STANDARD.encode(b"legacy");
    update_runtime_settings(Some(&path), |map| {
        map.insert("lan_static_pin_hash".into(), serde_json::json!(pin));
        map.insert(
            "lan_paired_tokens".into(),
            serde_json::json!({(key.clone()):"pair-old"}),
        );
    })
    .unwrap();
    let start = 10_000;
    let restored = AuthManager::load_at(path.clone(), start);
    assert_eq!(restored.pin_status(start).0, Some(start + LIFETIME));
    assert!(restored.is_pairing_active_at("pair-old", start));
    drop(restored);
    let auth = AuthManager::load_at(path.clone(), start + DAY);
    assert_eq!(auth.pin_status(start + DAY).0, Some(start + LIFETIME));
    assert!(auth.pair("p", "357901", start + LIFETIME - 1).is_ok());
    assert_eq!(
        auth.pair("p", "357901", start + LIFETIME),
        Err(AuthError::Invalid)
    );
    assert!(!auth.is_pairing_active_at("pair-old", start + LIFETIME));
    assert_eq!(
        auth.authorize_at(&bearer, start + LIFETIME),
        Err(AuthError::Unauthorized)
    );
    let auth = AuthManager::load_at(path.clone(), start + DAY);
    assert_eq!(auth.authorize_at(&bearer, start + DAY).unwrap(), "pair-old");
    let before = read_runtime_settings(Some(&path));
    assert_eq!(
        before["lan_paired_tokens"][&key]["last_used_at"],
        start + DAY
    );
    auth.authorize_at(&bearer, start + DAY + 1).unwrap();
    assert_eq!(read_runtime_settings(Some(&path)), before);
    assert!(auth.is_pairing_active_at("pair-old", start + DAY + LIFETIME));
    assert!(!auth.is_pairing_active_at("pair-old", start + DAY + 1 + LIFETIME));
    let reloaded = AuthManager::load_at(path, start + LIFETIME);
    assert!(reloaded.is_pairing_active_at("pair-old", start + LIFETIME));
    assert!(!reloaded.is_pairing_active_at("pair-old", start + DAY + LIFETIME));
}

#[test]
fn least_recently_used_phone_is_evicted() {
    let auth = AuthManager::new();
    auth.set_static_pin_at(Some("357901"), 100).unwrap();
    let paired: Vec<_> = (100..164)
        .map(|t| auth.pair("p", "357901", t).unwrap())
        .collect();
    auth.authorize_at(&paired[0].0, 164).unwrap();
    auth.pair("p", "357901", 165).unwrap();
    assert!(auth.is_pairing_active_at(&paired[0].1, 166));
    assert!(!auth.is_pairing_active_at(&paired[1].1, 166));
    for (_, id) in &paired[2..] {
        assert!(auth.is_pairing_active_at(id, 166));
    }
}

#[test]
fn revoke_and_renew_cannot_resurrect_pairing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_owned();
    let auth = std::sync::Arc::new(AuthManager::load_at(path.clone(), 100));
    let code = auth.issue_code(100).unwrap();
    let (token, id) = auth.pair("p", &code.code, 101).unwrap();
    let other = auth.clone();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let start = barrier.clone();
    let thread = std::thread::spawn(move || {
        start.wait();
        other.authorize_at(&token, 101 + DAY)
    });
    barrier.wait();
    assert_eq!(auth.revoke_all_tokens().unwrap(), 1);
    let result = thread.join().unwrap();
    assert!(result == Ok(id.clone()) || result == Err(AuthError::Unauthorized));
    assert!(!auth.is_pairing_active_at(&id, 102 + DAY));
    assert!(!AuthManager::load_at(path, 102 + DAY).is_pairing_active_at(&id, 102 + DAY));
}

#[test]
fn paused_pin_still_counts_wrong_dynamic_attempts() {
    let auth = AuthManager::new();
    auth.set_static_pin_at(Some("357901"), 100).unwrap();
    for i in 0..20 {
        assert!(auth.pair(&format!("a-{i}"), "bad", 100).is_err());
    }
    assert_eq!(auth.pin_status(101).1, Some(3700));
    let challenge = auth.issue_code(101).unwrap();
    for i in 0..20 {
        assert_eq!(
            auth.pair(&format!("b-{i}"), "bad", 101),
            Err(AuthError::Invalid)
        );
    }
    assert_eq!(
        auth.pair("p", &challenge.code, 102),
        Err(AuthError::Locked(3598))
    );
    auth.set_static_pin_at(Some("456789"), 103).unwrap();
    auth.pair("p", "456789", 104).unwrap();
    assert_eq!(
        auth.pair("p", "456789", 103 + LIFETIME),
        Err(AuthError::Invalid)
    );
}

fn phone_service(auth: std::sync::Arc<AuthManager>) -> ApiService {
    ApiService::new(
        laser_runtime::LaserSettings {
            default_connection_mode: "network".into(),
            engraving_mode: "raster".into(),
            web_host: "0.0.0.0".into(),
            web_port: 8766,
            material_params_file: None,
        },
        laser_contracts::builtin_material_library(),
    )
    .with_auth(auth)
}

fn block_writes(path: &std::path::Path) -> std::path::PathBuf {
    let temp = laser_runtime::settings_store::settings_path(path)
        .with_extension(format!("json.tmp-{}", std::process::id()));
    std::fs::create_dir(&temp).unwrap();
    temp
}

fn paired_phone(
    path: &std::path::Path,
    start: u64,
) -> (std::sync::Arc<AuthManager>, String, String) {
    let auth = std::sync::Arc::new(AuthManager::load_at(path.to_owned(), start));
    let code = auth.issue_code(start).unwrap();
    let (token, id) = auth.pair("phone", &code.code, start).unwrap();
    (auth, token, id)
}

#[test]
fn failed_renewal_allows_estop_and_retries_with_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let now = unix_seconds();
    let (auth, token, id) = paired_phone(path, now - DAY);
    let service = phone_service(auth.clone())
        .with_transport_factory(std::sync::Arc::new(|_| panic!("急停预演不应连接设备")));
    service.set_laser_connected_spec(&laser_device::ConnectionSpec::Tcp {
        host: "192.0.2.1".into(),
        port: 23,
    });
    let temp = block_writes(path);
    let body = r#"{"action":"emergency_stop","confirmed":true,"dry_run":true}"#;
    let req = format!(
        "POST /api/safe-action HTTP/1.1\r\nHost: remote\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let response = service.handle_http_from(req.as_bytes(), false, "192.0.2.1", None);
    assert!(
        response.starts_with(b"HTTP/1.1 200"),
        "{}",
        String::from_utf8_lossy(&response)
    );
    assert_eq!(auth.authorize_at(&token, now + 1), Ok(id.clone()));
    assert!(auth.is_pairing_active_at(&id, now + LIFETIME - 1));
    std::fs::remove_dir(temp).unwrap();
    let before = read_runtime_settings(Some(path));
    auth.authorize_at(&token, now + 2).unwrap();
    assert_eq!(read_runtime_settings(Some(path)), before);
    auth.authorize_at(&token, now + 120).unwrap();
    assert!(
        AuthManager::load_at(path.to_owned(), now + LIFETIME)
            .is_pairing_active_at(&id, now + LIFETIME)
    );
}

#[test]
fn legacy_write_failure_keeps_every_phone_and_pin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    update_runtime_settings(Some(path), |map| {
        map.insert(
            "lan_static_pin_hash".into(),
            crate::sha256_hex(b"357901").into(),
        );
        map.insert(
            "lan_paired_tokens".into(),
            serde_json::json!({
                (crate::sha256_hex(b"a")):"first",(crate::sha256_hex(b"b")):"second"
            }),
        );
    })
    .unwrap();
    let temp = block_writes(path);
    let auth = AuthManager::load_at(path.to_owned(), 100);
    let bearer = base64::engine::general_purpose::STANDARD.encode(b"a");
    assert_eq!(auth.authorize_at(&bearer, 101).unwrap(), "first");
    std::fs::remove_dir(temp).unwrap();
    let (_, third) = auth.pair("new", "357901", 102).unwrap();
    let restored = AuthManager::load_at(path.to_owned(), 103);
    for id in ["first", "second", &third] {
        assert!(restored.is_pairing_active_at(id, 103));
    }
    assert_eq!(restored.pin_status(103).0, Some(100 + LIFETIME));
}

#[test]
fn clock_correction_preserves_loaded_and_paired_phones() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let (_, token, _) = paired_phone(path, 100);
    let ahead = 101 + LIFETIME;
    let auth = AuthManager::load_at(path.to_owned(), ahead);
    auth.authorize_at(&token, 101).unwrap();
    let code = auth.issue_code(ahead).unwrap();
    auth.pair("new", &code.code, ahead).unwrap();
    AuthManager::load_at(path.to_owned(), 102)
        .authorize_at(&token, 102)
        .unwrap();
}

#[test]
fn pin_pause_does_not_grow_on_clock_rollback() {
    let auth = AuthManager::new();
    auth.set_static_pin_at(Some("357901"), 10_000).unwrap();
    for i in 0..20 {
        assert!(auth.pair(&format!("a-{i}"), "bad", 10_000).is_err());
    }
    assert_eq!(auth.pin_status(12_000).1, Some(13_600));
    assert_eq!(
        auth.pair("phone", "357901", 100),
        Err(AuthError::Locked(1600))
    );
    assert_eq!(auth.pin_status(50).1, Some(1650));
    auth.pair("phone", "357901", 1650).unwrap();
}

#[test]
fn renewal_releases_state_during_concurrent_pair_and_revoke() {
    for revoke in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let (auth, token, id) = paired_phone(path, 100);
        let now = 100 + DAY;
        let code = auth.issue_code(now).unwrap();
        let file = laser_runtime::settings_store::settings_path(path);
        let disk = laser_runtime::settings_store::lock(&file);
        let other = auth.clone();
        let renew = std::thread::spawn(move || other.authorize_at(&token, now));
        let start = std::time::Instant::now();
        let unlocked = loop {
            if auth
                .state
                .try_lock()
                .is_ok_and(|s| s.tokens.values().any(|p| p.recent == now))
            {
                break true;
            }
            if start.elapsed().as_secs() >= 2 {
                break false;
            }
            std::thread::yield_now();
        };
        let writer = std::thread::spawn(move || {
            if revoke {
                auth.revoke_all_tokens().unwrap();
                None
            } else {
                Some(auth.pair("other", &code.code, now).unwrap().1)
            }
        });
        drop(disk);
        assert_eq!(renew.join().unwrap(), Ok(id.clone()));
        let new_id = writer.join().unwrap();
        assert!(unlocked, "续期落盘期间无法读取鉴权状态");
        let restored = AuthManager::load_at(path.to_owned(), now);
        assert_eq!(restored.is_pairing_active_at(&id, 100 + LIFETIME), !revoke);
        if let Some(new_id) = new_id {
            assert!(restored.is_pairing_active_at(&new_id, now));
        }
    }
}

#[test]
fn ip_lock_shortens_stored_deadline_after_rollback() {
    let auth = AuthManager::new();
    auth.set_static_pin_at(Some("357901"), 10_000).unwrap();
    for _ in 0..5 {
        assert_eq!(auth.pair("phone", "wrong", 10_000), Err(AuthError::Invalid));
    }
    assert_eq!(
        auth.pair("phone", "357901", 100),
        Err(AuthError::Locked(900))
    );
    assert_eq!(auth.pair("phone", "357901", 999), Err(AuthError::Locked(1)));
    auth.pair("phone", "357901", 1000).unwrap();
}
