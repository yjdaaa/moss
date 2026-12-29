use super::*;

#[test]
fn nv15_portable_profile_excludes_secrets_and_resets_all_authorizations() {
    let temp = tempfile::tempdir().unwrap();
    let origin = temp.path().join("origin.json");
    let destination = temp.path().join("restored.json");
    let fake_token = "NV15_ONLY_SYNTHETIC_SENSITIVE_MIGRATION_TOKEN_ABC";
    let initial = serde_json::json!({
        "voice": {
            "builtin_home_revision": 2,
            "builtin_home": {
                "enabled":false,
                "base_url":"https://ha.example.test:8123/",
                "entities":[
                  {"entity_id":"light.desk","alias":"台灯","enabled":true,"policy":"allow","media":[]},
                  {"entity_id":"lock.front","alias":"前门","enabled":true,"policy":"ask","media":[]}
                ]
            },
            "builtin_llm":{"key":fake_token},
            "mcp_servers":[{"authorization":fake_token}],
            "home_voice_grant":fake_token
        },
        "other_private_secret":fake_token
    });
    std::fs::write(&origin, initial.to_string()).unwrap();
    let (mut legacy, revision) = read_home_offline(&origin).unwrap();
    assert_eq!(legacy.entities[0].policy, HomeApprovalPreference::Ask);
    legacy.entities[0].policy = HomeApprovalPreference::Allow;
    legacy.entities[0].direct_confirmed = true;
    save_home_offline(&origin, &legacy, revision).unwrap();
    let clean = temp.path().join("clean.json");
    save_home_offline(&clean, &legacy, 0).unwrap();
    save(&clean, &load(&clean)).unwrap();
    assert_eq!(read_home_offline(&clean).unwrap().0, legacy);
    assert_eq!(read_home_offline(&origin).unwrap().0, legacy);
    let backup = export_home_portable(&origin).unwrap();
    assert!(!backup.contains(fake_token));
    assert!(!backup.contains("builtin_llm") && !backup.contains("mcp_servers"));
    assert!(!backup.contains("other_private_secret") && !backup.contains("home_voice_grant"));
    assert!(!backup.contains("https://ha.example.test"));
    assert!(!backup.contains("ha.example.test"));
    assert!(!backup.contains("media_player_private_library_id"));
    assert!(backup.contains("reenter_on_restore"));
    let restored = validate_home_portable(backup.as_bytes()).unwrap();
    assert!(restored.base_url.is_empty());
    assert!(restored.entities.iter().all(|entry| entry.media.is_empty()));
    assert!(!restored.enabled);
    assert!(
        restored
            .entities
            .iter()
            .all(|e| !e.enabled && !e.direct_confirmed && e.policy == HomeApprovalPreference::Ask)
    );
    assert_eq!(restored.entities.len(), 2);
    assert_eq!(save_home_offline(&destination, &restored, 0).unwrap(), 1);
    let (roundtrip, rev) = read_home_offline(&destination).unwrap();
    assert_eq!(rev, 1);
    assert_eq!(roundtrip, restored);
    assert!(
        !std::fs::read_to_string(&destination)
            .unwrap()
            .contains(fake_token)
    );
}
#[test]
fn nv15_portable_profile_rejects_credentials_nested_or_old_schema() {
    let temp = tempfile::tempdir().unwrap();
    let cfg = temp.path().join("settings.json");
    let backup = export_home_portable(&cfg).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&backup).unwrap();
    for field in [
        "token",
        "dpapi",
        "app_secrets",
        "approvals",
        "voice_control_consent",
    ] {
        value[field] = serde_json::json!("SYNTHETIC_CREDENTIAL");
        assert!(
            validate_home_portable(value.to_string().as_bytes()).is_err(),
            "{field}"
        );
        value.as_object_mut().unwrap().remove(field);
    }
    value["home"]["token"] = serde_json::json!("LEAK");
    assert!(validate_home_portable(value.to_string().as_bytes()).is_err());
    value["home"].as_object_mut().unwrap().remove("token");
    value["credentials"] = serde_json::json!("include");
    assert!(validate_home_portable(value.to_string().as_bytes()).is_err());
    value["credentials"] = serde_json::json!("reenter_on_restore");
    value["format"] = serde_json::json!("moss-home-profile-v0");
    assert!(validate_home_portable(value.to_string().as_bytes()).is_err());
    assert!(validate_home_portable(&vec![b'a'; 65537]).is_err());
    assert!(validate_home_portable(b"{}").is_err());
}
#[test]
fn nv15_home_configuration_is_inert_default_denied_and_never_accepts_secret_fields() {
    assert!(!BuiltinHomeAssistant::default().enabled);
    assert!(BuiltinHomeAssistant::default().validate_offline().is_ok());
    let valid = BuiltinHomeAssistant {
        enabled: false,
        base_url: "https://ha.example.test:8123/".into(),
        entities: vec![BuiltinHomeEntity {
            entity_id: "light.desk".into(),
            alias: "书桌灯".into(),
            enabled: true,
            policy: HomeApprovalPreference::Ask,
            direct_confirmed: false,
            media: vec![],
        }],
    };
    assert!(valid.validate_offline().is_ok());
    {
        let enabled = true;
        let next = BuiltinHomeAssistant {
            enabled,
            ..valid.clone()
        };
        assert!(next.validate_offline().is_err());
    }
    for url in [
        "http://127.0.0.1:8123/",
        "https://user:secret@ha.example.test/",
        "https://ha.example.test/api/services/light/turn_on",
        "https://ha.example.test/?token=secret",
        "file:///C:/private",
        "https://ha.example.test/#authorization",
    ] {
        let next = BuiltinHomeAssistant {
            base_url: url.into(),
            ..valid.clone()
        };
        assert!(next.validate_offline().is_err(), "{url}");
    }
    let credential = serde_json::json!({
        "enabled":false,"base_url":"","entities":[],"token":"NV15_SHOULD_NOT_SAVE"
    });
    assert!(serde_json::from_value::<BuiltinHomeAssistant>(credential).is_err());
    let text = serde_json::to_string(&valid).unwrap();
    assert!(!text.contains("token") && !text.contains("password") && !text.contains("api_key"));
}

#[test]
fn nv15_home_entity_allowlist_never_grants_dangerous_device_automatic_control() {
    let entry = BuiltinHomeEntity {
        entity_id: "lock.front".into(),
        alias: "门锁".into(),
        enabled: true,
        policy: HomeApprovalPreference::Allow,
        direct_confirmed: true,
        media: vec![],
    };
    let base = BuiltinHomeAssistant {
        enabled: false,
        base_url: String::new(),
        entities: vec![entry.clone()],
    };
    assert!(base.validate_offline().is_err());
    for id in ["alarm_control_panel.home", "cover.blinds"] {
        let next = BuiltinHomeAssistant {
            entities: vec![BuiltinHomeEntity {
                entity_id: id.into(),
                ..entry.clone()
            }],
            ..base.clone()
        };
        assert!(next.validate_offline().is_err());
    }
    for id in [
        "../../etc/passwd",
        "light.desk/../../secrets",
        "script.shell_command",
        "automation.turn_on",
        "light.desk?key=secret",
    ] {
        let next = BuiltinHomeAssistant {
            entities: vec![BuiltinHomeEntity {
                entity_id: id.into(),
                policy: HomeApprovalPreference::Ask,
                direct_confirmed: false,
                ..entry.clone()
            }],
            ..base.clone()
        };
        assert!(next.validate_offline().is_err(), "{id}");
    }
    let duplicate = BuiltinHomeAssistant {
        entities: vec![
            BuiltinHomeEntity {
                entity_id: "light.desk".into(),
                alias: "台灯".into(),
                enabled: true,
                policy: HomeApprovalPreference::Ask,
                direct_confirmed: false,
                media: vec![],
            },
            BuiltinHomeEntity {
                entity_id: "switch.fan".into(),
                alias: " 台灯 ".into(),
                enabled: true,
                policy: HomeApprovalPreference::Ask,
                direct_confirmed: false,
                media: vec![],
            },
        ],
        ..base
    };
    assert!(duplicate.validate_offline().is_err());
}

#[test]
fn nv15_saved_aliases_cannot_shadow_another_entity_id() {
    let first = BuiltinHomeEntity {
        entity_id: "light.desk".into(),
        alias: "台灯".into(),
        enabled: true,
        policy: HomeApprovalPreference::Ask,
        direct_confirmed: false,
        media: vec![],
    };
    let second = BuiltinHomeEntity {
        entity_id: "switch.fan".into(),
        alias: "风扇".into(),
        enabled: false,
        policy: HomeApprovalPreference::Ask,
        direct_confirmed: false,
        media: vec![],
    };
    let mut settings = BuiltinHomeAssistant {
        enabled: false,
        base_url: String::new(),
        entities: vec![first, second],
    };
    assert!(settings.validate_offline().is_ok());
    settings.entities[0].alias = " SWITCH.FAN ".into();
    assert!(settings.validate_offline().is_err());
    for alias in ["light.not_selected", "switch.future_device"] {
        settings.entities[0].alias = alias.into();
        assert!(settings.validate_offline().is_err(), "{alias}");
    }
    settings.entities[0].alias = "light.desk".into();
    assert!(
        settings.validate_offline().is_ok(),
        "own entity ID remains unambiguous"
    );
    settings.entities[1].enabled = true;
    assert!(settings.validate_offline().is_ok());
    settings.entities[1].entity_id = "light.DESK".into();
    assert!(
        settings.validate_offline().is_err(),
        "case-variant IDs are duplicates"
    );
}
#[test]
fn nv15_generic_settings_cannot_introduce_ha_policy_on_fresh_install() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut generic = VoiceSettings::default();
    generic.builtin_home.enabled = true;
    generic.builtin_home.base_url = "https://unexpected.example.test/".into();
    save(&file, &generic).unwrap();
    let (saved, revision) = read_home_offline(&file).unwrap();
    assert_eq!(revision, 0);
    assert_eq!(saved, BuiltinHomeAssistant::default());
    assert!(!load(&file).builtin_home.enabled);
}
#[test]
fn nv15_home_versioned_save_rejects_stale_overwrite_and_preserves_other_sections() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let (empty, revision) = read_home_offline(&file).unwrap();
    assert_eq!((empty, revision), (BuiltinHomeAssistant::default(), 0));

    let mut old_settings = VoiceSettings::default();
    old_settings.builtin_music.directory = "existing-music-setting".into();
    save(&file, &old_settings).unwrap();
    let mut home = BuiltinHomeAssistant {
        enabled: false,
        base_url: "https://ha.example.test:8123/".into(),
        entities: vec![BuiltinHomeEntity {
            entity_id: "light.desk".into(),
            alias: "台灯".into(),
            enabled: true,
            policy: HomeApprovalPreference::Ask,
            direct_confirmed: false,
            media: vec![],
        }],
    };
    assert_eq!(save_home_offline(&file, &home, 0), Ok(1));
    let unchanged = std::fs::read(&file).unwrap();
    assert_eq!(
        save_home_offline(&file, &home, 0),
        Err(HomeOfflineError::Conflict)
    );
    assert_eq!(std::fs::read(&file).unwrap(), unchanged);
    assert_eq!(save_home_offline(&file, &home, 1), Ok(1));
    assert_eq!(std::fs::read(&file).unwrap(), unchanged);

    home.entities.clear(); // A later desktop revokes the visible target.
    assert_eq!(save_home_offline(&file, &home, 1), Ok(2));
    assert_eq!(
        save_home_offline(&file, &BuiltinHomeAssistant::default(), 1),
        Err(HomeOfflineError::Conflict)
    );

    // Saving a stale whole voice object must not restore the entity.
    save(&file, &old_settings).unwrap();
    assert_eq!(read_home_offline(&file).unwrap(), (home, 2));
    assert_eq!(
        load(&file).builtin_music.directory,
        "existing-music-setting"
    );
    let root = strict_root(&file).unwrap();
    assert!(root["voice"].get("builtin_home_revision").is_some());
}

#[test]
fn nv15_home_versioned_save_is_atomic_across_concurrent_desktop_writers() {
    use std::sync::{Arc, Barrier};
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let gate = Arc::new(Barrier::new(3));
    let handles: Vec<_> = (0..2)
        .map(|n| {
            let file = file.clone();
            let gate = Arc::clone(&gate);
            std::thread::spawn(move || {
                let next = BuiltinHomeAssistant {
                    enabled: false,
                    base_url: format!("https://ha{n}.example.test/"),
                    entities: vec![],
                };
                gate.wait();
                save_home_offline(&file, &next, 0)
            })
        })
        .collect();
    gate.wait();
    let results: Vec<_> = handles
        .into_iter()
        .map(|join| join.join().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|result| **result == Ok(1)).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| **result == Err(HomeOfflineError::Conflict))
            .count(),
        1
    );
    let (saved, revision) = read_home_offline(&file).unwrap();
    assert_eq!(revision, 1);
    assert!(saved.base_url.starts_with("https://ha"));
}

#[test]
fn nv15_home_corrupt_revision_and_unsafe_settings_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    std::fs::write(
        &file,
        r#"{"other":"keep","voice":{"builtin_home_revision":"bad"}}"#,
    )
    .unwrap();
    let before = std::fs::read(&file).unwrap();
    assert!(matches!(
        read_home_offline(&file),
        Err(HomeOfflineError::Invalid(_))
    ));
    assert!(matches!(
        save_home_offline(&file, &BuiltinHomeAssistant::default(), 0),
        Err(HomeOfflineError::Invalid(_))
    ));
    assert_eq!(std::fs::read(&file).unwrap(), before);

    std::fs::write(
        &file,
        r#"{"other":"keep","voice":{"builtin_home":{"enabled":true,"base_url":"","entities":[]}}}"#,
    )
    .unwrap();
    assert!(matches!(
        read_home_offline(&file),
        Err(HomeOfflineError::Invalid(_))
    ));
    assert!(matches!(
        save_home_offline(&file, &BuiltinHomeAssistant::default(), 0),
        Err(HomeOfflineError::Invalid(_))
    ));

    std::fs::write(&file, b"not-json").unwrap();
    assert!(matches!(
        read_home_offline(&file),
        Err(HomeOfflineError::Storage(_))
    ));
    assert!(matches!(
        save_home_offline(&file, &BuiltinHomeAssistant::default(), 0),
        Err(HomeOfflineError::Storage(_))
    ));
    assert_eq!(std::fs::read(&file).unwrap(), b"not-json");
}
