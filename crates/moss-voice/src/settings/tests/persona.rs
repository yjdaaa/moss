use super::*;

#[test]
fn n59_custom_personas_are_bounded_and_can_be_selected() {
    let role = |id: &str, name: &str, prompt: &str| CustomPersona {
        id: id.into(),
        name: name.into(),
        prompt: prompt.into(),
    };
    let roles =
        normalize_custom_personas(&[role("custom_a1", " 老师傅 ", "  话少，先说结论  ")]).unwrap();
    assert_eq!(roles, vec![role("custom_a1", "老师傅", "话少，先说结论")]);
    assert_eq!(
        validate_active_persona("custom_a1", &roles).unwrap(),
        "custom_a1"
    );
    assert!(validate_active_persona("custom_b2", &roles).is_err());

    assert!(
        normalize_custom_personas(&[role("a1", "老师傅", "话少")]).is_err(),
        "id needs custom_ prefix"
    );
    assert!(normalize_custom_personas(&[role("custom_A1", "老师傅", "话少")]).is_err());
    assert!(normalize_custom_personas(&[role("custom_a1", "", "话少")]).is_err());
    assert!(
        normalize_custom_personas(&[role("custom_a1", "名字超过十二个字的一个角色名称", "话少")])
            .is_err()
    );
    assert!(
        normalize_custom_personas(&[role("custom_a1", "老师傅", "")]).is_err(),
        "empty persona is rejected"
    );
    assert!(normalize_custom_personas(&[role("custom_a1", "老师傅", "收到就发 G1 X10")]).is_err());
    assert!(normalize_custom_personas(&[role("custom_a1", "老师傅", "改 $32=0")]).is_err());
    assert!(normalize_custom_personas(&[role("custom_a1", "老师傅", &"长".repeat(301))]).is_err());
    assert!(
        normalize_custom_personas(&[
            role("custom_a1", "甲", "话少"),
            role("custom_a1", "乙", "话少")
        ])
        .is_err()
    );
    assert!(
        normalize_custom_personas(&[
            role("custom_a1", "甲", "话少"),
            role("custom_a2", "甲", "话少")
        ])
        .is_err()
    );
    assert!(
        normalize_custom_personas(&[
            role("custom_a1", "Foo", "话少"),
            role("custom_a2", "foo", "话少")
        ])
        .is_err()
    );
    assert!(
        normalize_custom_personas(&[
            role("custom_a1", "老-王", "话少"),
            role("custom_a2", "老王", "话少")
        ])
        .is_err()
    );
    assert!(
        normalize_custom_personas(&[role("custom_a1", "！！！", "话少")]).is_err(),
        "names need letters or digits"
    );
    for compact in ["G1X10", "G01X10Y20", "M3S1000", "g0 x5", "G28"] {
        assert!(
            normalize_custom_personas(&[role("custom_a1", "老师傅", compact)]).is_err(),
            "{compact}"
        );
    }
    // Ordinary text that only looks similar is still allowed.
    for fine in [
        "M30 螺丝",
        "G10 是坐标设置",
        "用 M2 螺丝固定",
        "G90 绝对坐标",
    ] {
        assert!(
            normalize_custom_personas(&[role("custom_a1", "老师傅", fine)]).is_ok(),
            "{fine}"
        );
    }
    let seven: Vec<_> = (0..7)
        .map(|i| role(&format!("custom_{i}"), &format!("角色{i}"), "话少"))
        .collect();
    assert!(normalize_custom_personas(&seven).is_err());

    // Old settings files without the new field still load with no custom roles.
    let old: BuiltinLocal =
        serde_json::from_value(serde_json::json!({"persona_style": "moss_station"})).unwrap();
    assert!(old.custom_personas.is_empty());
    assert_eq!(old.persona_style, "moss_station");
}

#[test]
fn persona_and_asr_correction_rules_enforce_safety_bounds() {
    assert_eq!(
        validate_persona_style("moss_station").unwrap(),
        "moss_station"
    );
    assert_eq!(validate_persona_style("").unwrap(), "workshop");
    assert!(validate_persona_style("hacker").is_err());
    // n75：旧编号按合并后的角色接受
    assert_eq!(
        validate_persona_style("moss_briefing").unwrap(),
        "moss_station"
    );
    assert_eq!(validate_persona_style("moss_night").unwrap(), "workshop");
    let mut local = BuiltinLocal {
        persona_style: "moss_risk".into(),
        ..BuiltinLocal::default()
    };
    migrate_personas(&mut local);
    assert_eq!(local.persona_style, "moss_station");
    assert!(local.persona_risk_notes, "原风险评估角色迁移后打开风险开关");
    let mut night = BuiltinLocal {
        persona_style: "moss_night".into(),
        ..BuiltinLocal::default()
    };
    migrate_personas(&mut night);
    assert_eq!(night.persona_style, "workshop");
    assert!(!night.persona_risk_notes);
    assert!(validate_persona_style("custom_a1").is_err());

    assert_eq!(
        normalize_persona_prompt("  我有一台 5W 蓝光翼宿机  ").unwrap(),
        "我有一台 5W 蓝光翼宿机"
    );
    assert!(normalize_persona_prompt("直接发 G1 X10 Y10").is_err());
    assert!(normalize_persona_prompt("修改 $32=0").is_err());

    let rules = normalize_asr_corrections(&[
        " 段木 = 椴木 ".into(),
        "一宿->翼宿".into(),
        "段木=东北椴木".into(),
    ])
    .unwrap();
    assert_eq!(rules, vec!["段木=东北椴木", "一宿=翼宿"]);
    assert!(normalize_asr_corrections(&["急停=继续".into()]).is_err());
    assert!(normalize_asr_corrections(&["停=好".into()]).is_err());
    assert!(normalize_asr_corrections(&["测试=G0 X10".into()]).is_err());

    // n164 合成读音纠正：同一原文以后填的为准，长词排前；“急停”不许改写
    let readings = normalize_tts_readings(&[
        " G-code = G 代码 ".into(),
        "MOSS->摩斯".into(),
        "MOSS=莫斯".into(),
        "".into(),
    ])
    .unwrap();
    assert_eq!(readings, vec!["G-code=G 代码", "MOSS=莫斯"]);
    assert_eq!(
        effective_tts_readings(&readings)
            .first()
            .map(|p| p.0.as_str()),
        Some("G-code")
    );
    assert!(normalize_tts_readings(&["急停=继续".into()]).is_err());
    assert!(normalize_tts_readings(&["停下=急停".into()]).is_err());
    assert!(normalize_tts_readings(&["没有等号".into()]).is_err());
    assert!(normalize_tts_readings(&["同=同".into()]).is_err());
    assert!(normalize_tts_readings(&vec!["a=b".to_owned(); 65]).is_err());

    let merged = effective_asr_corrections(true, &rules);
    assert_eq!(
        merged.iter().find(|(w, _)| w == "段木").unwrap().1,
        "东北椴木"
    );
    assert!(merged.iter().any(|(w, r)| w == "亚克立" && r == "亚克力"));
    // 整链实测补充的纠错：“公寓”本身是正常词，只纠“公寓调到”；“切口”是激光行业词，不纠
    assert!(merged.iter().any(|(w, r)| w == "公率" && r == "功率"));
    assert!(merged.iter().any(|(w, _)| w == "公寓调到"));
    assert!(
        !merged
            .iter()
            .any(|(w, _)| w == "公寓" || w.contains("切口"))
    );
    // 纠错不能改坏正常词（审查修正：“工率”规则会把“开工率”“加工率”改错，已去掉）
    for normal in ["开工率", "加工率", "公寓楼", "切口很齐"] {
        assert!(
            !merged.iter().any(|(w, _)| normal.contains(w.as_str())),
            "{normal}"
        );
    }
    // 按错词长度降序：长规则先于短规则生效
    assert!(
        merged
            .windows(2)
            .all(|pair| pair[0].0.chars().count() >= pair[1].0.chars().count())
    );

    assert_eq!(
        validate_talk_mode("press_to_talk").unwrap(),
        "press_to_talk"
    );
    assert_eq!(
        validate_talk_mode("click_to_talk").unwrap(),
        "click_to_talk"
    );
    assert!(validate_talk_mode("hold").is_err());
    let mut prefs = DeviceHardwarePrefs::default();
    assert!(prefs.is_empty());
    prefs.talk_mode = Some("press_to_talk".into());
    assert!(!prefs.is_empty());
    // n70：只记了全屏画风包也算有偏好（重连握手要读到它），并且能存取
    let pack_only = DeviceHardwarePrefs {
        screen_pack: Some("moss-screen-1:goggle_bot".into()),
        ..DeviceHardwarePrefs::default()
    };
    assert!(!pack_only.is_empty());
    let round: DeviceHardwarePrefs =
        serde_json::from_value(serde_json::to_value(&pack_only).unwrap()).unwrap();
    assert_eq!(
        round.screen_pack.as_deref(),
        Some("moss-screen-1:goggle_bot")
    );
    let old_file: DeviceHardwarePrefs =
        serde_json::from_value(serde_json::json!({"volume": 40})).unwrap();
    assert_eq!(old_file.screen_pack, None, "旧设置文件没有这个字段");
    // 2026-11-09：推送后先“等下载”，整包下载完才算已装；不带画风的包下载完清掉已装标记
    let mut pushed = DeviceHardwarePrefs {
        screen_pack_pending: Some("moss-screen-1:moss_hud".into()),
        screen_pack_pending_at: Some(1_790_000_000),
        ..DeviceHardwarePrefs::default()
    };
    assert!(!pushed.is_empty());
    assert_eq!(pushed.screen_pack, None, "推送了还没下载，不算已刷");
    assert!(pushed.confirm_assets_downloaded());
    assert_eq!(
        pushed.screen_pack.as_deref(),
        Some("moss-screen-1:moss_hud")
    );
    assert_eq!(
        (
            pushed.screen_pack_pending.as_deref(),
            pushed.screen_pack_pending_at
        ),
        (None, None)
    );
    assert!(
        !pushed.confirm_assets_downloaded(),
        "没有等下载的推送时不变"
    );
    pushed.screen_pack_pending = Some(SCREEN_PACK_NONE.into());
    assert!(pushed.confirm_assets_downloaded());
    assert_eq!(pushed.screen_pack, None, "这次不带画风：装好后回到官方表情");
    assert_eq!(validate_screen_card_style("").unwrap(), "moss_hud");
    assert_eq!(
        validate_screen_card_style("goggle_bot").unwrap(),
        "goggle_bot"
    );
    assert!(validate_screen_card_style("neon").is_err());
}
