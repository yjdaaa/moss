use super::*;

#[test]
fn barge_settings_default_and_bounds() {
    let old: BuiltinLocal = serde_json::from_str("{}").unwrap();
    assert_eq!(old.barge_in_mode, BargeInMode::Auto);
    assert!(old.barge_in);
    assert!(old.wait_cue);
    assert_eq!(old.barge_in_ms, 400);
    for value in [300, 400, 600] {
        assert_eq!(validate_barge_in_ms(value).unwrap(), value as u32);
    }
    for value in [0, 299, 601, u64::MAX] {
        assert!(validate_barge_in_ms(value).is_err());
    }
    assert_eq!(validate_barge_in_mode("auto").unwrap(), BargeInMode::Auto);
    assert_eq!(validate_barge_in_mode(" off ").unwrap(), BargeInMode::Off);
    for bad in ["", "on", "true", "AUTO", "realtime"] {
        assert!(validate_barge_in_mode(bad).is_err(), "{bad}");
    }

    // n239：旧配置仅有 `"barge_in": false` 且缺 `barge_in_mode` 时自动迁为 `Auto`
    let legacy_false: BuiltinLocal = serde_json::from_str(r#"{"barge_in": false}"#).unwrap();
    assert_eq!(legacy_false.barge_in_mode, BargeInMode::Auto);

    // 显式 `"barge_in_mode": "off"` 保持关闭
    let explicit_off: BuiltinLocal = serde_json::from_str(r#"{"barge_in_mode": "off"}"#).unwrap();
    assert_eq!(explicit_off.barge_in_mode, BargeInMode::Off);
    assert!(serde_json::from_str::<BuiltinLocal>(r#"{"barge_in_mode": "always"}"#).is_err());

    let disabled = BuiltinLocal {
        barge_in_mode: BargeInMode::Off,
        barge_in: false,
        barge_in_ms: 600,
        wait_cue: false,
        ..Default::default()
    };
    let value = serde_json::to_string(&disabled).unwrap();
    assert_eq!(
        serde_json::from_str::<BuiltinLocal>(&value).unwrap(),
        disabled
    );

    // 落盘读写迁移：老文件 `barge_in: false` 读取并回写后自动迁为 `auto` + `true`，显式 `off` 保持 `off` + `false`
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    std::fs::write(
        &file,
        r#"{"voice":{"builtin_local":{"barge_in":false,"vad":true}}}"#,
    )
    .unwrap();
    let loaded = load(&file);
    assert_eq!(loaded.builtin_local.barge_in_mode, BargeInMode::Auto);
    assert!(loaded.builtin_local.barge_in);
    update_voice(&file, |_| Ok(())).unwrap();
    let raw_migrated: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        raw_migrated["voice"]["builtin_local"]["barge_in_mode"],
        "auto"
    );
    assert_eq!(raw_migrated["voice"]["builtin_local"]["barge_in"], true);

    std::fs::write(
        &file,
        r#"{"voice":{"builtin_local":{"barge_in_mode":"off"}}}"#,
    )
    .unwrap();
    let loaded_off = load(&file);
    assert_eq!(loaded_off.builtin_local.barge_in_mode, BargeInMode::Off);
    assert!(!loaded_off.builtin_local.barge_in);
    save(&file, &loaded_off).unwrap();
    let raw_off: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(raw_off["voice"]["builtin_local"]["barge_in_mode"], "off");
    assert_eq!(raw_off["voice"]["builtin_local"]["barge_in"], false);
}

#[test]
fn jev_voice_filter_defaults_disabled_and_round_trips() {
    let old: BuiltinLocal = serde_json::from_str("{}").unwrap();
    assert!(!old.jev_filter_enabled);
    assert_eq!(old.jev_model, DEFAULT_JEV_MODEL);
    assert_eq!(
        validate_jev_model(" typesafe/jev-1.13 ").unwrap(),
        "typesafe/jev-1.13"
    );
    assert_eq!(
        validate_jev_model("laya_multilingual").unwrap(),
        LOCAL_LAYA_JEV_MODEL
    );
    assert_eq!(
        validate_jev_model("OmniJev/OneJev1.6-0.8B").unwrap(),
        LOCAL_ONEJEV_0_8B_MODEL
    );
    assert_eq!(
        validate_jev_model("onejev_1_6_4b").unwrap(),
        LOCAL_ONEJEV_4B_MODEL
    );
    assert_eq!(
        validate_jev_model("onejev1.6-9b").unwrap(),
        LOCAL_ONEJEV_9B_MODEL
    );
    assert_eq!(
        local_jev_upstream_model_name(LOCAL_LAYA_JEV_MODEL),
        "multilingual"
    );
    assert_eq!(
        local_jev_upstream_model_name(LOCAL_ONEJEV_0_8B_MODEL),
        "jev-latest"
    );
    assert!(validate_jev_model("openai/gpt-4o").is_err());
    assert!(validate_jev_model("typesafe/jev-../x").is_err());
    let custom = BuiltinLocal {
        jev_filter_enabled: true,
        jev_model: "typesafe/jev-1.13".into(),
        ..Default::default()
    };
    let text = serde_json::to_string(&custom).unwrap();
    assert_eq!(serde_json::from_str::<BuiltinLocal>(&text).unwrap(), custom);
}

/// n253：这些开关已去掉、固定用默认。旧设置里存过“关”的不能继续悄悄关着，下次保存时一并清掉。
#[test]
fn removed_switches_in_old_settings_are_ignored_and_dropped_on_save() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let removed = [
        "read_only_shortcuts",
        "asr_beam_search",
        "asr_homophone_fix",
        "screen_preview_sync",
        "job_done_announce",
        "ignore_bystanders",
        "llm_fast_reply",
        "jev_unfinished_hold",
        "jev_fast_route",
        "jev_tool_prune",
        "jev_memory_filter",
    ];
    let mut local = serde_json::json!({ "persona_prompt": "工坊" });
    for key in removed {
        local[key] = false.into();
    }
    std::fs::write(
        &file,
        serde_json::json!({ "voice": { "builtin_local": local } }).to_string(),
    )
    .unwrap();
    let loaded = load(&file);
    assert_eq!(loaded.builtin_local.persona_prompt, "工坊");
    save(&file, &loaded).unwrap();
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    for key in removed {
        assert!(raw["voice"]["builtin_local"].get(key).is_none(), "{key}");
    }
}

#[test]
fn search_provider_migration_keeps_tavily_and_separate_metaso_host() {
    let old: BuiltinPlugins = serde_json::from_value(
        serde_json::json!({"search_enabled":true,"search_host":"https://search.example.org"}),
    )
    .unwrap();
    assert_eq!(old.search_provider, SearchProvider::Tavily);
    assert_eq!(old.metaso_host, "https://metaso.cn");
    assert_eq!(old.search_host, "https://search.example.org");
    for (name, provider) in [
        ("exa", SearchProvider::Exa),
        ("keenable", SearchProvider::Keenable),
    ] {
        let switched = BuiltinPlugins {
            search_provider: provider,
            ..old.clone()
        };
        let saved = serde_json::to_value(&switched).unwrap();
        assert_eq!(saved["search_provider"], name);
        assert_eq!(saved["search_host"], "https://search.example.org");
        assert_eq!(
            serde_json::from_value::<BuiltinPlugins>(saved).unwrap(),
            switched
        );
    }
    let metaso = BuiltinPlugins {
        search_provider: SearchProvider::Metaso,
        ..old
    };
    assert_eq!(
        serde_json::from_value::<BuiltinPlugins>(serde_json::to_value(&metaso).unwrap()).unwrap(),
        metaso
    );
    assert!(
        serde_json::from_value::<BuiltinPlugins>(serde_json::json!({"search_provider":"unknown"}))
            .is_err()
    );
    assert!(!BuiltinPlugins::default().search_enabled);
    assert!(!BuiltinPlugins::default().llm_web_search);
    assert!(!old.llm_web_search);
    let native_search = BuiltinPlugins {
        llm_web_search: true,
        ..BuiltinPlugins::default()
    };
    assert!(
        serde_json::from_value::<BuiltinPlugins>(serde_json::to_value(&native_search).unwrap())
            .unwrap()
            .llm_web_search
    );
}

#[test]
fn chat_readiness_counts_installed_local_models() {
    let dir = tempfile::tempdir().unwrap();
    let models = dir.path().join("models");
    let cloud = |url: &str| BuiltinProvider {
        kind: ProviderKind::Openai,
        url: url.into(),
        model: "m".into(),
        voice: "v".into(),
        prompt_text: String::new(),
        speed: 1.0,
    };
    let mut voice = VoiceSettings::default();
    voice.builtin_models.llm = Some(cloud("https://llm.test/v1"));
    assert!(!voice.builtin_chat_ready(&models));
    voice.builtin_local.asr = true;
    voice.builtin_local.tts = true;
    assert!(
        !voice.builtin_chat_ready(&models),
        "开关打开但模型未安装不算可用"
    );
    let install = |id: &str| {
        let spec = crate::local_models::spec(id).unwrap();
        let root = crate::local_models::install_path(&models, spec);
        for item in spec.required {
            let path = root.join(item);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"x").unwrap();
        }
    };
    // 装好默认的 SenseVoice 与 Kokoro 所需文件
    install("sense_voice");
    install("kokoro");
    assert!(voice.builtin_chat_ready(&models));
    // 改选流式识别：未安装就不算可用；装好后可用
    voice.builtin_local.asr_model = "x_asr_streaming".into();
    assert!(!voice.builtin_section_ready(Section::Asr, &models));
    install("x_asr_streaming");
    assert!(voice.builtin_section_ready(Section::Asr, &models));
    assert_eq!(
        voice
            .builtin_local
            .selected(ModelKind::Asr)
            .map(|spec| spec.id),
        Some("x_asr_streaming")
    );
    // 无效或类别不符的模型 id 不算选中
    voice.builtin_local.tts_model = "ten_vad".into();
    assert!(voice.builtin_local.selected(ModelKind::Tts).is_none());
    assert!(!voice.builtin_section_ready(Section::Tts, &models));
    voice.builtin_local.tts_model = "kokoro".into();
    voice.builtin_models.llm = None;
    assert!(!voice.builtin_chat_ready(&models), "大模型只有云端");
    voice.builtin_models.llm = Some(cloud("https://llm.test/v1"));
    voice.builtin_local.tts = false;
    assert!(!voice.builtin_section_ready(Section::Tts, &models));
    voice.builtin_models.tts = Some(cloud("https://tts.test/v1/audio/speech"));
    assert!(voice.builtin_chat_ready(&models), "合成走云端");
}

#[test]
fn managed_gpt_sovits_selection_is_backward_compatible_and_exclusive_of_readiness() {
    use crate::managed_gpt_sovits::GptSovitsVariant;
    // 旧设置没有这个字段：读出来是未启用，再保存也不写出
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    std::fs::write(
        &file,
        r#"{"voice":{"builtin_local":{"tts":false,"managed_indextts":true}}}"#,
    )
    .unwrap();
    let loaded = load(&file);
    assert_eq!(loaded.builtin_local.managed_gpt_sovits, None);
    assert_eq!(
        loaded.builtin_local.managed_clone_engine(),
        Some("indextts")
    );
    save(&file, &loaded).unwrap();
    let raw = std::fs::read_to_string(&file).unwrap();
    assert!(!raw.contains("managed_gpt_sovits"), "{raw}");
    // 两个版本按固定标识读写
    for (id, variant) in [
        ("gpt_sovits", GptSovitsVariant::V2ProPlus),
        ("gpt_sovits_v5", GptSovitsVariant::V5),
    ] {
        std::fs::write(
            &file,
            format!(r#"{{"voice":{{"builtin_local":{{"managed_gpt_sovits":"{id}"}}}}}}"#),
        )
        .unwrap();
        let loaded = load(&file);
        assert_eq!(loaded.builtin_local.managed_gpt_sovits, Some(variant));
        assert_eq!(loaded.builtin_local.managed_clone_engine(), Some(id));
        assert!(loaded.builtin_local.managed_clone_active());
        // 没有准备好的环境时，合成分区不算可用
        let models = dir.path().join("models");
        assert!(!loaded.builtin_section_ready(Section::Tts, &models));
        assert!(!loaded.builtin_local.managed_clone_prepared(&models));
        save(&file, &loaded).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains(id));
    }
}

#[test]
fn legacy_removed_addon_fields_are_ignored_on_load_and_dropped_on_save() {
    // n184 / n185：旧设置文件携带已移除的前端降噪与语义判停键值时照常读取不报错，再次保存后不再写出这些字段
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    std::fs::write(
        &file,
        r#"{"voice":{"builtin_local":{"vad":true,"denoise":true,"denoise_model":"gtcrn","turn":true,"turn_model":"smart_turn_v3"}}}"#,
    )
    .unwrap();
    let loaded = load(&file);
    assert!(loaded.builtin_local.vad);
    save(&file, &loaded).unwrap();
    let saved_raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let local_obj = saved_raw["voice"]["builtin_local"].as_object().unwrap();
    assert_eq!(local_obj.get("vad"), Some(&serde_json::Value::Bool(true)));
    assert!(!local_obj.contains_key("denoise"));
    assert!(!local_obj.contains_key("denoise_model"));
    assert!(!local_obj.contains_key("turn"));
    assert!(!local_obj.contains_key("turn_model"));
}

#[test]
fn n178_wait_cue_style_defaults_to_tone_migrates_legacy_false_and_validates() {
    let fresh: BuiltinLocal = serde_json::from_str("{}").unwrap();
    assert!(fresh.wait_cue);
    assert_eq!(fresh.wait_cue_style, "tone");
    assert_eq!(effective_wait_cue_style(&fresh), "tone");

    assert_eq!(validate_wait_cue_style("").unwrap(), "tone");
    assert_eq!(validate_wait_cue_style(" tone ").unwrap(), "tone");
    assert_eq!(validate_wait_cue_style("voice").unwrap(), "voice");
    assert_eq!(validate_wait_cue_style("off").unwrap(), "off");
    assert!(validate_wait_cue_style("beep").is_err());

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    std::fs::write(&file, r#"{"voice":{"builtin_local":{"wait_cue":false}}}"#).unwrap();
    let loaded = load(&file);
    assert!(!loaded.builtin_local.wait_cue);
    assert_eq!(loaded.builtin_local.wait_cue_style, "off");

    update_voice(&file, |_| Ok(())).unwrap();
    let raw_after_noop: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(raw_after_noop["voice"]["builtin_local"]["wait_cue"], false);
    assert_eq!(
        raw_after_noop["voice"]["builtin_local"]["wait_cue_style"],
        "off"
    );

    update_voice(&file, |v| {
        v.builtin_local.wait_cue_style = "voice".into();
        v.builtin_local.wait_cue = true;
        Ok(())
    })
    .unwrap();
    let voice_mode = load(&file);
    assert!(voice_mode.builtin_local.wait_cue);
    assert_eq!(voice_mode.builtin_local.wait_cue_style, "voice");
}

#[test]
fn lunar_timezone_defaults_to_system_and_migrates_legacy_non_default_offset() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");

    // 1. 全新安装默认跟随系统时区（lunar_timezone_custom = false）
    let fresh = load(&file);
    assert!(!fresh.builtin_plugins.lunar_timezone_custom);

    // 2. 旧版未手动改过时区的配置（缺 lunar_timezone_custom 且为旧默认 480）读取为跟随系统时区
    std::fs::write(
        &file,
        r#"{"voice":{"builtin_plugins":{"lunar_enabled":true,"lunar_utc_offset_minutes":480}}}"#,
    )
    .unwrap();
    let untouched = load(&file);
    assert!(untouched.builtin_plugins.lunar_enabled);
    assert!(!untouched.builtin_plugins.lunar_timezone_custom);

    // 3. 旧版曾手动改过非 480 偏移的配置自动保留为手动指定时区，且经过 update_voice 无关写盘也不被抹回 false
    std::fs::write(
        &file,
        r#"{"voice":{"builtin_plugins":{"lunar_enabled":true,"lunar_utc_offset_minutes":-300}}}"#,
    )
    .unwrap();
    let migrated = load(&file);
    assert!(migrated.builtin_plugins.lunar_timezone_custom);
    assert_eq!(migrated.builtin_plugins.lunar_utc_offset_minutes, -300);
    update_voice(&file, |_| Ok(())).unwrap();
    let after_update = load(&file);
    assert!(after_update.builtin_plugins.lunar_timezone_custom);
    assert_eq!(after_update.builtin_plugins.lunar_utc_offset_minutes, -300);

    // 4. 新版显式手动指定北京 480 时严格按手动固定读取
    std::fs::write(
        &file,
        r#"{"voice":{"builtin_plugins":{"lunar_enabled":true,"lunar_timezone_custom":true,"lunar_utc_offset_minutes":480}}}"#,
    )
    .unwrap();
    let explicit_beijing = load(&file);
    assert!(explicit_beijing.builtin_plugins.lunar_timezone_custom);
    assert_eq!(
        explicit_beijing.builtin_plugins.lunar_utc_offset_minutes,
        480
    );
}
