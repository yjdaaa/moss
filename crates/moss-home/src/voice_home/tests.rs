use super::*;
use std::sync::atomic::AtomicBool;

pub(super) fn sample_states() -> Vec<u8> {
    serde_json::to_vec(&json!([
            {"entity_id":"light.desk","state":"off","last_updated":"2026-10-11T00:00:00Z","attributes":{"brightness":0}},
            {"entity_id":"switch.fan","state":"on","last_updated":"2026-10-11T00:00:00Z","attributes":{}},
            {"entity_id":"climate.room","state":"heat","last_updated":"2026-10-11T00:00:00Z","attributes":{"min_temp":17.0,"max_temp":28.0}},
            {"entity_id":"lock.front","state":"locked","last_updated":"2026-10-11T00:00:00Z","attributes":{}},
            {"entity_id":"alarm_control_panel.home","state":"disarmed","last_updated":"2026-10-11T00:00:00Z","attributes":{}},
            {"entity_id":"cover.blinds","state":"closed","last_updated":"2026-10-11T00:00:00Z","attributes":{}},
            {"entity_id":"media_player.room","state":"idle","last_updated":"2026-10-11T00:00:00Z","attributes":{}},
            {"entity_id":"light.unavailable","state":"unavailable","last_updated":"2026-10-11T00:00:00Z","attributes":{}},
            {"entity_id":"light.not_selected","state":"off","last_updated":"2026-10-11T00:00:00Z","attributes":{"private":"never-share"}}
        ])).unwrap()
}
pub(super) fn sample_services() -> Vec<u8> {
    serde_json::to_vec(&json!([
            {"domain":"light","services":{"turn_on":{},"turn_off":{}}},
            {"domain":"switch","services":{"turn_on":{},"turn_off":{}}},
            {"domain":"climate","services":{"set_temperature":{}}},
            {"domain":"lock","services":{"lock":{},"unlock":{}}},
            {"domain":"alarm_control_panel","services":{"alarm_arm_home":{},"alarm_arm_away":{},"alarm_disarm":{}}},
            {"domain":"cover","services":{"open_cover":{},"close_cover":{},"stop_cover":{}}},
            {"domain":"media_player","services":{"play_media":{}}}
        ])).unwrap()
}
pub(super) fn selected() -> Vec<AllowedEntity> {
    [
        ("light.desk", "台灯"),
        ("switch.fan", "风扇"),
        ("climate.room", "空调"),
        ("lock.front", "门锁"),
        ("alarm_control_panel.home", "警报"),
        ("cover.blinds", "窗帘"),
        ("media_player.room", "音箱"),
        ("light.unavailable", "离线灯"),
    ]
    .into_iter()
    .map(|(id, alias)| AllowedEntity {
        entity_id: id.into(),
        alias: alias.into(),
        enabled: true,
        policy: HomePolicy::Ask,
        media: if id == "media_player.room" {
            vec![AllowedMedia {
                id: "library_demo_song".into(),
                media_type: "music".into(),
            }]
        } else {
            vec![]
        },
    })
    .collect()
}
fn catalog() -> HomeCatalog {
    HomeCatalog::from_snapshots(&sample_states(), &sample_services(), selected(), 7, 9).unwrap()
}
#[test]
fn unsafe_home_assistant_attributes_are_never_exposed() {
    let mut states: Value = serde_json::from_slice(&sample_states()).unwrap();
    states[0]["attributes"]["pin"] = json!("1234");
    states[0]["attributes"]["token"] = json!("NV15_SENSITIVE_CANARY");
    states[0]["attributes"]["secret_object"] = json!({"deep":"private"});
    let index = HomeCatalog::from_snapshots(
        &serde_json::to_vec(&states).unwrap(),
        &sample_services(),
        selected(),
        7,
        9,
    )
    .unwrap();
    let shown = index.lookup("台灯").unwrap();
    let serialized = serde_json::to_string(&shown.attributes).unwrap();
    assert!(!serialized.contains("NV15_SENSITIVE_CANARY"));
    assert!(!serialized.contains("pin"));
    assert!(!serialized.contains("secret_object"));
    assert_eq!(shown.attributes["brightness"], 0);
}

#[test]
fn only_desktop_allowlisted_entities_visible_and_ambiguous_alias_rejected() {
    let index = catalog();
    assert_eq!(index.selected_count(), 8);
    assert_eq!(index.lookup("台灯").unwrap().state, "off");
    assert_eq!(index.lookup("light.desk").unwrap().entity_id, "light.desk");
    assert_eq!(
        index.lookup("light.not_selected"),
        Err(HomeDeny::UnknownEntity)
    );
    assert_eq!(
        index.lookup("light.desk/../../api"),
        Err(HomeDeny::UnknownEntity)
    );
    let mut items = selected();
    items[1].alias = " 台灯 ".into();
    assert!(matches!(
        HomeCatalog::from_snapshots(&sample_states(), &sample_services(), items, 7, 9),
        Err(HomeDeny::DuplicateAlias)
    ));
    let mut items = selected();
    items[3].policy = HomePolicy::Allow;
    assert!(matches!(
        HomeCatalog::from_snapshots(&sample_states(), &sample_services(), items, 7, 9),
        Err(HomeDeny::InvalidConfig)
    ));
    let mut items = selected();
    items[3].enabled = false;
    let catalog =
        HomeCatalog::from_snapshots(&sample_states(), &sample_services(), items, 7, 9).unwrap();
    assert!(matches!(
        catalog.lookup("门锁"),
        Err(HomeDeny::UnknownEntity)
    ));
}
#[test]
fn aliases_cannot_shadow_another_home_entity_id() {
    let mut items = selected();
    items[0].alias = "switch.fan".into();
    assert!(matches!(
        HomeCatalog::from_snapshots(&sample_states(), &sample_services(), items, 7, 9),
        Err(HomeDeny::DuplicateAlias)
    ));
    let mut items = selected();
    items[0].alias = " SWITCH.FAN ".into();
    assert!(matches!(
        HomeCatalog::from_snapshots(&sample_states(), &sample_services(), items, 7, 9),
        Err(HomeDeny::DuplicateAlias)
    ));
    for alias in ["light.not_selected", "switch.future_device"] {
        let mut items = selected();
        items[0].alias = alias.into();
        assert!(matches!(
            HomeCatalog::from_snapshots(&sample_states(), &sample_services(), items, 7, 9),
            Err(HomeDeny::DuplicateAlias)
        ));
    }
    let mut items = selected();
    items[0].alias = "   ".into();
    assert!(matches!(
        HomeCatalog::from_snapshots(&sample_states(), &sample_services(), items, 7, 9),
        Err(HomeDeny::InvalidConfig)
    ));
    let mut items = selected();
    items[0].alias = "light.desk".into();
    let index =
        HomeCatalog::from_snapshots(&sample_states(), &sample_services(), items, 7, 9).unwrap();
    assert_eq!(index.lookup("light.desk").unwrap().entity_id, "light.desk");
    let plan = index
        .plan(
            "switch.fan",
            HomeAction::TurnOff,
            &json!({}),
            &AtomicBool::new(true),
        )
        .unwrap();
    assert_eq!(plan.body["entity_id"], "switch.fan");
}
#[test]
fn fixed_action_map_never_generates_states_post_shell_template_or_extra_args() {
    let index = catalog();
    let permit = AtomicBool::new(true);
    let cases = [
        ("台灯", HomeAction::TurnOn, "/api/services/light/turn_on"),
        ("台灯", HomeAction::TurnOff, "/api/services/light/turn_off"),
        ("风扇", HomeAction::TurnOn, "/api/services/switch/turn_on"),
        (
            "空调",
            HomeAction::SetTemperature,
            "/api/services/climate/set_temperature",
        ),
        ("门锁", HomeAction::Lock, "/api/services/lock/lock"),
        ("门锁", HomeAction::Unlock, "/api/services/lock/unlock"),
        (
            "警报",
            HomeAction::ArmHome,
            "/api/services/alarm_control_panel/alarm_arm_home",
        ),
        (
            "警报",
            HomeAction::ArmAway,
            "/api/services/alarm_control_panel/alarm_arm_away",
        ),
        (
            "警报",
            HomeAction::Disarm,
            "/api/services/alarm_control_panel/alarm_disarm",
        ),
        (
            "窗帘",
            HomeAction::OpenCover,
            "/api/services/cover/open_cover",
        ),
        (
            "窗帘",
            HomeAction::CloseCover,
            "/api/services/cover/close_cover",
        ),
        (
            "窗帘",
            HomeAction::StopCover,
            "/api/services/cover/stop_cover",
        ),
        (
            "音箱",
            HomeAction::PlayMedia,
            "/api/services/media_player/play_media",
        ),
    ];
    for (alias, action, path) in cases {
        let parameters = match action {
            HomeAction::SetTemperature => json!({"temperature":22.0}),
            HomeAction::PlayMedia => json!({"library_id":"library_demo_song"}),
            _ => json!({}),
        };
        let plan = index.plan(alias, action, &parameters, &permit).unwrap();
        assert_eq!(plan.service_path, path);
        assert!(plan.requires_dedicated_approval);
        assert_eq!(
            execute_without_home_control_approval(&plan),
            Err(HomeDeny::ApprovalRequired)
        );
        assert_eq!(
            plan.body["entity_id"],
            index.lookup(alias).unwrap().entity_id
        );
        assert!(!plan.service_path.contains("states"));
    }
    assert_eq!(
        index.plan("风扇", HomeAction::Lock, &json!({}), &permit),
        Err(HomeDeny::InvalidParameters)
    );
    assert_eq!(
        index.plan("离线灯", HomeAction::TurnOn, &json!({}), &permit),
        Err(HomeDeny::ServiceUnavailable)
    );
}
#[test]
fn parameter_limits_media_allowlist_temperatures_and_revocation() {
    let index = catalog();
    let allow = AtomicBool::new(true);
    for body in [
        json!({"brightness":256}),
        json!({"brightness":-1}),
        json!({"brightness":42.5}),
        json!({"color":"red"}),
        json!({"entity_id":"lock.front"}),
        json!({"brightness":true}),
    ] {
        assert_eq!(
            index.plan("台灯", HomeAction::TurnOn, &body, &allow),
            Err(HomeDeny::InvalidParameters)
        );
    }
    assert_eq!(
        index
            .plan("台灯", HomeAction::TurnOn, &json!({"brightness":0}), &allow)
            .unwrap()
            .body["brightness"],
        0
    );
    assert_eq!(
        index
            .plan(
                "台灯",
                HomeAction::TurnOn,
                &json!({"brightness":255}),
                &allow
            )
            .unwrap()
            .body["brightness"],
        255
    );
    for temp in [-273.0, 16.999, 28.001, 10000.0] {
        assert_eq!(
            index.plan(
                "空调",
                HomeAction::SetTemperature,
                &json!({"temperature":temp}),
                &allow
            ),
            Err(HomeDeny::InvalidParameters)
        );
    }
    assert_eq!(
        index
            .plan(
                "空调",
                HomeAction::SetTemperature,
                &json!({"temperature":28.0}),
                &allow
            )
            .unwrap()
            .body["temperature"],
        28.0
    );
    for body in [
        json!({"library_id":"http://evil.example"}),
        json!({"library_id":"library_unknown"}),
        json!({"media_content_id":"library_demo_song"}),
        json!({"library_id":"library_demo_song","media_content_type":"video"}),
    ] {
        assert_eq!(
            index.plan("音箱", HomeAction::PlayMedia, &body, &allow),
            Err(HomeDeny::InvalidParameters)
        );
    }
    allow.store(false, Ordering::Release);
    assert_eq!(
        index.plan("台灯", HomeAction::TurnOn, &json!({}), &allow),
        Err(HomeDeny::Cancelled)
    );
}
#[test]
fn malformed_or_untrusted_snapshots_cannot_create_controls() {
    for bad in [b"{}".as_slice(), b"{}".as_slice(), b"not-json".as_slice()] {
        assert!(matches!(
            HomeCatalog::from_snapshots(bad, &sample_services(), selected(), 7, 9),
            Err(HomeDeny::InvalidSchema)
        ));
    }
    let too_large = vec![b'a'; MAX_SCHEMA_BYTES + 1];
    assert!(matches!(
        HomeCatalog::from_snapshots(&too_large, &sample_services(), selected(), 7, 9),
        Err(HomeDeny::InvalidSchema)
    ));
    assert!(
        HomeCatalog::from_snapshots(&sample_states(), b"[]", selected(), 7, 9).is_ok(),
        "missing service catalog allows read-only state but NEVER a control"
    );
    let no_services =
        HomeCatalog::from_snapshots(&sample_states(), b"[]", selected(), 7, 9).unwrap();
    assert_eq!(
        no_services.plan(
            "台灯",
            HomeAction::TurnOn,
            &json!({}),
            &AtomicBool::new(true)
        ),
        Err(HomeDeny::ServiceUnavailable)
    );
    let mut bad = selected();
    bad[0].entity_id = "light.desk/../../api/services".into();
    assert!(matches!(
        HomeCatalog::from_snapshots(&sample_states(), &sample_services(), bad, 7, 9),
        Err(HomeDeny::InvalidConfig)
    ));
    assert!(matches!(
        HomeCatalog::from_snapshots(&sample_states(), &sample_services(), selected(), 0, 9),
        Err(HomeDeny::InvalidConfig)
    ));
}
