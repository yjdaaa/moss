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
    assert_eq!(
        auth.pair("fresh", "357901", 106),
        Err(AuthError::Locked(3594))
    );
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
    let service = ApiService::new(
        laser_runtime::LaserSettings {
            default_connection_mode: "network".into(),
            engraving_mode: "raster".into(),
            web_host: "0.0.0.0".into(),
            web_port: 8766,
            material_params_file: None,
        },
        laser_contracts::builtin_material_library(),
    )
    .with_auth(auth);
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
            Err(AuthError::Locked(3599))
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
