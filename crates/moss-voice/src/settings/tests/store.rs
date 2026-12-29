use super::*;

#[test]
fn new_install_picks_the_measured_combo_but_existing_users_keep_theirs() {
    let combo = BuiltinLocal::new_install();
    assert!(combo.vad && combo.asr && combo.tts && combo.kws);
    for (kind, id) in [
        (ModelKind::Vad, "silero_vad_v6"),
        (ModelKind::Asr, "qwen3_asr_0_6b"),
        (ModelKind::Tts, "qwen3_tts_1_7b"),
        (ModelKind::Kws, "kws_zipformer_zh"),
    ] {
        assert_eq!(combo.selected(kind).map(|spec| spec.id), Some(id));
    }
    assert_eq!(combo.tts_speaker, 0, "Qwen3-TTS 默认音色 0 Vivian");
    assert_eq!(
        BuiltinLocal::default().tts_model,
        "kokoro",
        "Default 不变，老用户没写进文件的合成模型仍是 Kokoro"
    );
    assert_ne!(
        combo,
        BuiltinLocal::default(),
        "不等于默认值，第一次保存就会写进设置文件"
    );
    assert!(
        !BuiltinLocal::default().any(),
        "Default 不变：老用户没写进文件的本地设置仍按全关读取"
    );

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    // 已有 voice 分区但从没改过本地模型（builtin_local 等于默认值时不写入文件）：保持全关
    std::fs::write(&file, br#"{"voice": {"mode": "builtin"}}"#).unwrap();
    assert_eq!(load(&file).builtin_local, BuiltinLocal::default());
    // 新安装第一次保存其他设置时，默认组合随之落盘，之后按文件读取
    std::fs::remove_file(&file).unwrap();
    update_voice(&file, |voice| {
        voice.mode = VoiceMode::Builtin;
        Ok(())
    })
    .unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(
        saved["voice"]["builtin_local"]["asr_model"],
        "qwen3_asr_0_6b"
    );
    assert_eq!(load(&file).builtin_local, BuiltinLocal::new_install());
}

#[test]
fn old_settings_without_voice_load_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    // n111：全新安装（没有设置文件，或从没写过 voice 分区）用新安装默认组合
    assert_eq!(load(&file), VoiceSettings::new_install());
    std::fs::write(
        &file,
        br#"{"web_port": 9666, "mcp_endpoint": "wss://example.test/mcp/?token=t"}"#,
    )
    .unwrap();
    let voice = load(&file);
    assert_eq!(voice.mode, VoiceMode::Official);
    assert_eq!(voice.builtin_local, BuiltinLocal::new_install());
    // 设置文件损坏时不当成新安装
    std::fs::write(&file, b"{broken").unwrap();
    assert_eq!(load(&file), VoiceSettings::default());
    // voice 字段部分缺失也能读
    std::fs::write(&file, br#"{"voice": {"mode": "builtin"}}"#).unwrap();
    assert_eq!(load(&file).mode, VoiceMode::Builtin);
    assert!(load(&file).builtin_models.is_empty());
    assert_eq!(load(&file).builtin_local, BuiltinLocal::default());
    assert!(
        !load(&file).builtin_memory_enabled,
        "旧配置不能自动开启会话记忆"
    );
    assert!(
        !load(&file).builtin_person_memory_enabled,
        "旧配置不能自动开启按人记忆"
    );
    assert_eq!(
        load(&file).builtin_context,
        BuiltinContext::default(),
        "旧配置不能自动开启长期记忆检索或提取"
    );
    assert!(!load(&file).builtin_home.enabled);
    assert!(load(&file).builtin_home.entities.is_empty());
    assert!(!load(&file).builtin_music.enabled);
    assert!(load(&file).builtin_music.directory.is_empty());
    let plugins = load(&file).builtin_plugins;
    assert!(
        !plugins.weather_enabled
            && !plugins.lunar_enabled
            && !plugins.news_enabled
            && !plugins.search_enabled
            && !plugins.rag_enabled
    );
    assert!(plugins.news_sources.is_empty() && plugins.rag_dataset_ids.is_empty());
    // 2026-11-17 删除的自建链路：旧模式与旧键都不能让读取失败（不能退回默认值丢掉其他设置）
    std::fs::write(
        &file,
        br#"{"voice": {"mode": "self_hosted", "server_dir": "D:/srv", "python": "py", "args": ["app.py"], "server_port": 8100, "endpoint_health_url": "http://h/health?key=k", "builtin_http_port": 8013}}"#,
    )
    .unwrap();
    let voice = load(&file);
    assert_eq!(voice.mode, VoiceMode::Builtin);
    assert_eq!(voice.builtin_http_port, 8013, "其他设置照常读取");
}

/// 2026-11-17：自建链路删除后的一次性迁移——改为内置链路、恢复备份的官方接入点、删掉旧键、保留其他键。
#[test]
fn legacy_self_hosted_mode_migrates_to_builtin_and_restores_official_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    const OFFICIAL: &str = "wss://official.test/mcp/?token=official";
    const SELF_HOSTED: &str = "ws://127.0.0.1:8004/mcp_endpoint/mcp/?token=self";
    // 文件缺失：不需要迁移，也不创建文件
    assert_eq!(migrate_legacy_self_hosted(&file), Ok(false));
    assert!(!file.exists());

    std::fs::write(
        &file,
        serde_json::json!({
            "web_port": 9666,
            "mcp_endpoint": SELF_HOSTED,
            "mcp_extra_endpoints": ["wss://extra.test/mcp/?token=x"],
            "voice": {
                "mode": "self_hosted",
                "server_dir": "D:/srv",
                "python": "py",
                "args": ["app.py"],
                "server_port": 8000,
                "self_hosted_mcp_endpoint": SELF_HOSTED,
                "official_mcp_endpoint": OFFICIAL,
                "endpoint_health_url": "http://127.0.0.1:8004/mcp_endpoint/health?key=k",
                "builtin_http_port": 8013,
                "mcp_full_tool_list": true
            }
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(migrate_legacy_self_hosted(&file), Ok(true));
    let root: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(root["voice"]["mode"], "builtin");
    assert_eq!(
        root["mcp_endpoint"], OFFICIAL,
        "恢复切到自建前备份的官方接入点"
    );
    for key in LEGACY_SELF_HOSTED_KEYS {
        assert!(root["voice"].get(key).is_none(), "旧键 {key} 应删除");
    }
    assert_eq!(root["web_port"], 9666);
    assert_eq!(
        root["mcp_extra_endpoints"][0],
        "wss://extra.test/mcp/?token=x"
    );
    assert_eq!(root["voice"]["builtin_http_port"], 8013);
    let voice = load(&file);
    assert_eq!(voice.mode, VoiceMode::Builtin);
    assert_eq!(
        voice.builtin_http_port, 8013,
        "旧文件残留 mcp_full_tool_list 时应正常读取并保留其余设置"
    );
    // 已迁移：再调用不改文件
    let before = std::fs::read(&file).unwrap();
    assert_eq!(migrate_legacy_self_hosted(&file), Ok(false));
    assert_eq!(std::fs::read(&file).unwrap(), before);

    // 没有官方备份（或备份为空）：顶层接入点是用户另设的地址时原样不动
    for backup in [None, Some("  ")] {
        let mut voice = serde_json::json!({"mode": "self_hosted", "server_dir": "D:/srv"});
        if let Some(backup) = backup {
            voice["official_mcp_endpoint"] = backup.into();
        }
        std::fs::write(
            &file,
            serde_json::json!({"mcp_endpoint": SELF_HOSTED, "voice": voice}).to_string(),
        )
        .unwrap();
        assert_eq!(migrate_legacy_self_hosted(&file), Ok(true));
        let root: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(root["voice"]["mode"], "builtin");
        assert_eq!(root["mcp_endpoint"], SELF_HOSTED, "{backup:?}");
        assert!(root["voice"].get("server_dir").is_none());
        assert!(root["voice"].get("official_mcp_endpoint").is_none());
    }

    // 没有官方备份、顶层接入点还是原来的自建接入点：清掉（那个服务端已不再由 MOSS 启动）
    std::fs::write(
        &file,
        serde_json::json!({"mcp_endpoint": SELF_HOSTED, "voice": {
            "mode": "self_hosted", "self_hosted_mcp_endpoint": SELF_HOSTED}})
        .to_string(),
    )
    .unwrap();
    assert_eq!(migrate_legacy_self_hosted(&file), Ok(true));
    let root: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(root["voice"]["mode"], "builtin");
    assert!(root.get("mcp_endpoint").is_none(), "{root}");

    // 官方 / 内置链路的文件不动（即使带着旧键）
    for mode in ["official", "builtin"] {
        let text = serde_json::json!({"mcp_endpoint": OFFICIAL, "voice": {"mode": mode, "server_dir": "D:/srv"}}).to_string();
        std::fs::write(&file, &text).unwrap();
        assert_eq!(migrate_legacy_self_hosted(&file), Ok(false), "{mode}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }

    // 文件损坏：报错且不覆盖
    std::fs::write(&file, b"{broken").unwrap();
    assert!(migrate_legacy_self_hosted(&file).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"{broken");
}

#[test]
fn save_keeps_other_keys_and_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    std::fs::write(&file, br#"{"web_port": 9777, "export": {"dir": "X"}, "mcp_endpoint": "wss://official.test/?token=a"}"#).unwrap();
    let voice = VoiceSettings {
        mcp_servers: Vec::new(),
        mode: VoiceMode::Builtin,
        builtin_ws_port: 8100,
        builtin_http_port: 8103,
        builtin_mqtt_enabled: true,
        builtin_mqtt_port: 1884,
        builtin_udp_port: 8889,
        builtin_models: BuiltinModels {
            llm: Some(BuiltinProvider {
                kind: ProviderKind::Openai,
                url: "https://llm.test/v1".into(),
                model: "m".into(),
                voice: String::new(),
                prompt_text: String::new(),
                speed: 1.0,
            }),
            asr: None,
            tts: Some(BuiltinProvider {
                kind: ProviderKind::Doubao,
                url: "wss://tts.test/api/v3/tts/bidirection".into(),
                model: "seed-tts-2.0".into(),
                voice: "v".into(),
                prompt_text: String::new(),
                speed: 1.2,
            }),
            ..BuiltinModels::default()
        },
        builtin_plugins: BuiltinPlugins::default(),
        builtin_agents: BuiltinAgents::default(),
        builtin_home: BuiltinHomeAssistant::default(),
        builtin_music: BuiltinMusic::default(),
        builtin_vision: BuiltinVision::default(),
        builtin_jev: BuiltinJevCloud::default(),
        builtin_memory_enabled: false,
        builtin_person_memory_enabled: false,
        builtin_context: BuiltinContext::default(),
        builtin_local: BuiltinLocal {
            asr: true,
            mirror: Some("https://mirror.test/x".into()),
            ..BuiltinLocal::default()
        },
        builtin_colab: BuiltinColab::default(),
        builtin_device_prefs: std::collections::BTreeMap::new(),
    };
    save(&file, &voice).unwrap();
    let mut expected = voice.clone();
    expected.builtin_models.sync_all();
    assert_eq!(load(&file), expected);
    let root: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(root["web_port"], 9777);
    assert_eq!(root["export"]["dir"], "X");
    assert_eq!(
        mcp_endpoint(&file).as_deref(),
        Some("wss://official.test/?token=a")
    );
    let text = std::fs::read_to_string(&file).unwrap();
    // NV11 weather_auth may legitimately contain the literal "api_key" as an auth-mode label.
    // Assert that no actual credential field or secret value is serialized.
    assert!(
        !text.contains("\"api_key\":"),
        "设置不能包含原始 API 密钥字段"
    );
    assert!(!text.contains("sk-test-secret-value"), "设置不能包含密钥值");
    let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(
        saved["voice"]["builtin_models"].get("asr").is_none(),
        "未配置的分区不写入"
    );
    assert!(
        saved["voice"]["builtin_models"]["llm"]
            .get("kind")
            .is_none(),
        "OpenAI 兼容不写 kind，旧版程序可读"
    );
    assert_eq!(saved["voice"]["builtin_models"]["tts"]["kind"], "doubao");
    assert_eq!(saved["voice"]["builtin_local"]["asr"], true);
    assert_eq!(saved["voice"]["builtin_local"]["asr_model"], "sense_voice");
    // NV6 保存的旧设置没有 *_model：按默认模型读取；升级后 debug_camera_view_enabled 默认关闭
    let old: BuiltinLocal =
        serde_json::from_value(serde_json::json!({"asr": true, "tts_speaker": 3})).unwrap();
    assert!(!old.debug_text_inject_enabled);
    assert!(!old.debug_camera_view_enabled);
    assert!(!BuiltinLocal::default().debug_camera_view_enabled);
    assert!(!BuiltinLocal::new_install().debug_camera_view_enabled);
    let enabled_cam: BuiltinLocal = serde_json::from_value(serde_json::json!({
        "debug_text_inject_enabled": true,
        "debug_camera_view_enabled": true
    }))
    .unwrap();
    assert!(enabled_cam.debug_camera_view_enabled);
    assert_eq!(
        (
            old.vad_model.as_str(),
            old.asr_model.as_str(),
            old.tts_model.as_str()
        ),
        ("silero_vad", "sense_voice", "kokoro")
    );
    assert_eq!(
        old.selected(ModelKind::Asr).map(|spec| spec.id),
        Some("sense_voice")
    );
    assert!(old.selected(ModelKind::Tts).is_none(), "开关关闭");

    save_all(
        &file,
        &voice,
        Some(Some("wss://official.test/?token=b")),
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        mcp_endpoint(&file).as_deref(),
        Some("wss://official.test/?token=b")
    );
    save_all(&file, &VoiceSettings::default(), Some(None), None, None).unwrap();
    assert_eq!(mcp_endpoint(&file), None);
    assert_eq!(load(&file), VoiceSettings::default());
    assert!(!dir.path().join("settings.json.tmp").exists());
}

#[test]
fn update_voice_and_root_writes_serialize_concurrent_subsection_writes_and_reject_corrupt_json() {
    use std::sync::{Arc, Barrier};
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    std::fs::write(&file, br#"{"web_port": 9666}"#).unwrap();

    let barrier = Arc::new(Barrier::new(5));
    let mut handles = Vec::new();

    {
        let file = file.clone();
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            for i in 0..20 {
                update_voice(&file, |v| {
                    v.builtin_context.project_id = format!("p-{i}");
                    v.builtin_context.project_generation =
                        v.builtin_context.project_generation.wrapping_add(1);
                    Ok(())
                })
                .unwrap();
            }
        }));
    }
    {
        let file = file.clone();
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            for i in 0..20 {
                update_voice(&file, |v| {
                    v.builtin_agents.workspace = format!("work-{i}");
                    Ok(())
                })
                .unwrap();
            }
        }));
    }
    {
        let file = file.clone();
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            for i in 0..20 {
                update_voice(&file, |v| {
                    v.builtin_music.directory = format!("music-{i}");
                    v.builtin_person_memory_enabled = true;
                    Ok(())
                })
                .unwrap();
            }
        }));
    }
    {
        let file = file.clone();
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            for i in 0..20 {
                // 桌面壳导出设置等顶层写入方直接走 settings_store，须与语音分区写入共用同一把锁
                laser_runtime::settings_store::update(&file, |root| {
                    root.insert(
                        "export".into(),
                        serde_json::json!({"dir": format!("exp-{i}"), "ask_each_time": true}),
                    );
                    Ok(())
                })
                .unwrap();
            }
        }));
    }

    barrier.wait();
    for handle in handles {
        handle.join().unwrap();
    }

    let final_voice = load(&file);
    assert_eq!(final_voice.builtin_context.project_generation, 20);
    assert_eq!(final_voice.builtin_context.project_id, "p-19");
    assert_eq!(final_voice.builtin_agents.workspace, "work-19");
    assert_eq!(final_voice.builtin_music.directory, "music-19");
    assert!(final_voice.builtin_person_memory_enabled);
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(raw["web_port"], 9666);
    assert_eq!(raw["export"]["dir"], "exp-19");

    let corrupt = dir.path().join("corrupt.json");
    std::fs::write(&corrupt, b"{broken-json").unwrap();
    assert_eq!(
        laser_runtime::settings_store::update(&corrupt, |r| {
            r.insert("x".into(), serde_json::json!(1));
            Ok(())
        })
        .unwrap_err(),
        "settings.json 格式损坏，拒绝覆盖"
    );
    assert_eq!(
        update_voice(&corrupt, |v| {
            v.builtin_memory_enabled = true;
            Ok(())
        })
        .unwrap_err(),
        "settings.json 格式损坏，拒绝覆盖"
    );
    assert_eq!(
        save(&corrupt, &VoiceSettings::default()).unwrap_err(),
        "settings.json 格式损坏，拒绝覆盖"
    );
    assert_eq!(std::fs::read(&corrupt).unwrap(), b"{broken-json");

    // 顶层 JSON 合法但 voice 子分区已损坏：update_voice / update_voice_with_root / save 均必须拒绝覆盖写盘
    let bad_voice = dir.path().join("bad_voice.json");
    let original = br#"{"web_port":9666,"voice":{"mode":12345,"builtin_memory_enabled":"oops"}}"#;
    std::fs::write(&bad_voice, original).unwrap();
    let err = update_voice(&bad_voice, |v| {
        v.builtin_memory_enabled = true;
        Ok(())
    })
    .unwrap_err();
    assert!(err.contains("voice 分区格式已损坏"), "{err}");
    let err_root = update_voice_with_root(
        &bad_voice,
        |_, v| {
            v.builtin_memory_enabled = true;
            Ok::<_, String>(((), RootVoiceUpdate::default()))
        },
        |e| e,
    )
    .unwrap_err();
    assert!(err_root.contains("voice 分区格式已损坏"), "{err_root}");
    let err_save = save(&bad_voice, &VoiceSettings::default()).unwrap_err();
    assert!(err_save.contains("voice 分区格式已损坏"), "{err_save}");
    assert_eq!(std::fs::read(&bad_voice).unwrap(), original);
}

/// n252：看图不再有总开关。以前关着时允许过的主机摄像头不能因为升级自己恢复；开着的原样保留。
#[test]
fn legacy_vision_switch_off_revokes_host_cameras_once_and_is_never_written_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let write = |enabled: bool| {
        let root = serde_json::json!({ "voice": { "builtin_vision": {
            "enabled": enabled,
            "keep_in_history": true,
            "voice_cameras": {
                "lan_enabled": true, "usb_enabled": true,
                "usb_device_id": "sys-1", "usb_device_name": "台面摄像头",
            },
        } } });
        std::fs::write(&path, serde_json::to_vec(&root).unwrap()).unwrap();
    };
    let on_disk = || -> serde_json::Value {
        let root: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        root["voice"]["builtin_vision"].clone()
    };

    write(true);
    let cameras = load(&path).builtin_vision.voice_cameras;
    assert!(
        cameras.lan_enabled && cameras.usb_enabled,
        "以前开着的照旧能用"
    );

    write(false);
    let vision = load(&path).builtin_vision;
    assert!(!vision.voice_cameras.lan_enabled && !vision.voice_cameras.usb_enabled);
    assert_eq!(
        vision.voice_cameras.usb_device_name, "台面摄像头",
        "只关开关，不丢选过的设备"
    );
    assert!(vision.keep_in_history);

    // 用户重新打开后写回：旧字段消失，下次读取不会又把它关掉
    update_voice_with_jev_feedback(&path, |voice| {
        voice.builtin_vision.voice_cameras.usb_enabled = true;
        Ok(((), None))
    })
    .unwrap();
    assert!(on_disk().get("enabled").is_none(), "{}", on_disk());
    let cameras = load(&path).builtin_vision.voice_cameras;
    assert!(cameras.usb_enabled && !cameras.lan_enabled);
}
