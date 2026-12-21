use super::*;
use moss_agent::Provider;
use moss_voice::models::ProviderKind;
use moss_voice::settings::{BuiltinAgents, BuiltinModels, BuiltinMusic, BuiltinProvider};

#[test]
fn agent_save_allows_disabling_with_stale_paths_and_clears_inherited_dead_cli() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = temp.path().join("runtime");
    let work = temp.path().join("work");
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let sensitive = [runtime];

    let old = BuiltinAgents {
        enabled: true,
        workspace: "C:\\old-device\\agent-work".into(),
        codex_executable: "C:\\old-device\\codex.exe".into(),
        claude_executable: "/Users/old-user/.local/bin/claude".into(),
    };

    // 1. 换电脑后直接关掉开关点保存：不被旧工作目录或旧命令路径拦住
    let mut turn_off = old.clone();
    turn_off.enabled = false;
    let saved_off = normalize_agent_save(turn_off.clone(), &old, &sensitive, |_| None).unwrap();
    assert!(!saved_off.enabled);
    assert_eq!(saved_off.workspace, turn_off.workspace);

    // 2. 换电脑后保持开启、只改新电脑的工作目录：沿用的旧失效 CLI 路径自动清空并走自动读取
    let mut migrated = old.clone();
    migrated.workspace = work.display().to_string();
    let detected_claude = temp.path().join("claude-auto");
    let saved_on = normalize_agent_save(migrated, &old, &sensitive, |kind| {
        (kind == Provider::ClaudeCode).then(|| detected_claude.clone())
    })
    .unwrap();
    assert!(saved_on.enabled);
    assert!(
        saved_on.codex_executable.is_empty(),
        "旧设备的失效 Codex 路径应清空回退自动读取"
    );
    assert!(
        saved_on.claude_executable.is_empty(),
        "旧账户的失效 Claude 路径应清空回退自动读取"
    );

    // 3. 开启状态下若用户新填了一个不存在的手动路径，照常报错拦截
    let freshly_typed_bad = BuiltinAgents {
        enabled: true,
        workspace: work.display().to_string(),
        codex_executable: temp
            .path()
            .join("nonexistent-codex.exe")
            .display()
            .to_string(),
        claude_executable: String::new(),
    };
    let err = normalize_agent_save(
        freshly_typed_bad,
        &BuiltinAgents::default(),
        &sensitive,
        |_| Some(detected_claude.clone()),
    )
    .unwrap_err();
    assert_eq!(err.code, "agent_config_invalid");

    // 4. 开启状态下若工作目录仍是旧电脑不存在的路径，照常报错拦截
    let stale_work = BuiltinAgents {
        enabled: true,
        workspace: temp.path().join("missing-work").display().to_string(),
        codex_executable: String::new(),
        claude_executable: String::new(),
    };
    assert!(
        normalize_agent_save(stale_work, &old, &sensitive, |_| Some(
            detected_claude.clone()
        ))
        .is_err()
    );
}

#[test]
fn builtin_voice_starts_cleanly_when_migrated_music_dir_and_speaker_model_are_missing() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let ws_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let http_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();

    // 模拟从旧电脑拷来的数据库与配置：配齐云端对话三件套、开启了不存在的旧音乐目录、开启了声纹按人记忆但新电脑还没装声纹模型
    {
        let db = host.db.lock().unwrap();
        db.set_secret("voice.llm.main", "sk-test-llm", 1.0).unwrap();
        db.set_secret("voice.asr.main", "sk-test-asr", 1.0).unwrap();
        db.set_secret("voice.tts.main", "sk-test-tts", 1.0).unwrap();

        let mut v1 = vec![0.0f32; 192];
        v1[0] = 1.0;
        let mut v2 = vec![0.0f32; 192];
        v2[1] = 1.0;
        db.enroll_voice_speaker(
            "sp-a",
            "甲",
            SPEAKER_MODEL,
            &[v1.clone(), v1.clone(), v1],
            1.0,
        )
        .unwrap();
        db.enroll_voice_speaker(
            "sp-b",
            "乙",
            SPEAKER_MODEL,
            &[v2.clone(), v2.clone(), v2],
            1.0,
        )
        .unwrap();
        let cal = Calibration {
            report: CalibrationReport {
                threshold: 0.72,
                margin: 0.05,
                people: 2,
                genuine_trials: 6,
                genuine_accepted: 6,
                impostor_trials: 6,
                false_accepts: 0,
                max_impostor_score: 0.2,
            },
            directory: speaker_directory([("sp-a", 1), ("sp-b", 1)].into_iter()),
            calibrated_at: 2.0,
        };
        db.set_secret(
            SPEAKER_CALIBRATION_KEY,
            &serde_json::to_string(&cal).unwrap(),
            2.0,
        )
        .unwrap();
    }

    let mut voice_settings = moss_voice::VoiceSettings {
        builtin_ws_port: ws_port,
        builtin_http_port: http_port,
        ..Default::default()
    };
    voice_settings.builtin_models = BuiltinModels {
        llm: Some(BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://llm.example.test/v1".into(),
            model: "gpt-test".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        }),
        asr: Some(BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://asr.example.test/v1/audio/transcriptions".into(),
            model: "whisper-1".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        }),
        tts: Some(BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://tts.example.test/v1/audio/speech".into(),
            model: "tts-1".into(),
            voice: "alloy".into(),
            prompt_text: String::new(),
            speed: 1.0,
        }),
        ..BuiltinModels::default()
    };
    voice_settings.builtin_music = BuiltinMusic {
        enabled: true,
        directory: temp
            .path()
            .join("unplugged-old-music-drive")
            .display()
            .to_string(),
    };
    voice_settings.builtin_person_memory_enabled = true;
    moss_voice::settings::save(&temp.path().join("settings.json"), &voice_settings).unwrap();

    let state = init(Some(host));
    let builtin = state.0.unwrap();

    let status = builtin
        .start()
        .expect("旧音乐目录缺失与声纹模型未安装不应阻断内置语音主服务启动");
    assert_eq!(status["running"], true);
    assert_eq!(status["mode"], "chat");

    let music_view = builtin.music_status();
    assert!(
        music_view["warning"]
            .as_str()
            .unwrap_or_default()
            .contains("本地音乐目录当前不可用"),
        "{music_view}"
    );

    let speaker_view = builtin
        .speaker_manage(&serde_json::json!({"action": "status"}))
        .unwrap();
    assert!(
        speaker_view["warning"]
            .as_str()
            .unwrap_or_default()
            .contains("声纹按人记忆暂未生效"),
        "{speaker_view}"
    );

    // n68：降级提示出现在状态里，也写进诊断记录（警告级别、带分类与下一步）
    let warnings = status["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 2, "{status}");
    let events = builtin.status()["events"].as_array().unwrap().clone();
    let music_event = events
        .iter()
        .find(|e| {
            e["text"]
                .as_str()
                .unwrap()
                .contains("本地音乐目录当前不可用")
        })
        .expect("音乐降级写进记录");
    assert_eq!(music_event["level"], "warn");
    assert_eq!(music_event["category"], "config");
    assert!(music_event["hint"].is_string());
    assert!(
        events.iter().any(|e| e["level"] == "warn"
            && e["text"].as_str().unwrap().contains("声纹按人记忆暂未生效"))
    );
    assert!(events.iter().any(|e| {
        e["text"]
            .as_str()
            .unwrap()
            .starts_with("内置语音服务已启动")
    }));

    builtin.stop();
    assert!(builtin.music_status()["warning"].is_null());
    assert!(
        builtin
            .speaker_manage(&serde_json::json!({"action": "status"}))
            .unwrap()["warning"]
            .is_null()
    );
    let after_stop = builtin.status();
    assert_eq!(after_stop["running"], false);
    assert!(after_stop["warnings"].as_array().unwrap().is_empty());
    assert_eq!(
        after_stop["events"].as_array().unwrap().len(),
        events.len(),
        "停止服务不清空诊断记录"
    );

    // 诊断包：整份记录 + 附带脱敏运行日志尾部 + 不含任何密钥与 IP
    let app_log_dir = laser_runtime::app_log::log_dir(&builtin.host.runtime_root.path);
    std::fs::create_dir_all(&app_log_dir).unwrap();
    let filler = "运行日志条目：正常启动完成。".repeat(200);
    std::fs::write(
        app_log_dir.join(laser_runtime::app_log::APP_LOG_FILE),
        format!(
            "2026-12-14 10:00:00.000 WARN [desktop] 连接 192.168.31.88 失败 api_key=sk-bundlelogsecret999\n{filler}\n"
        ),
    )
    .unwrap();
    // 同时写入一条统一供应商账本密钥，确认 diagnostics_bundle 绝不泄露 ai.provider.* 密钥（PR-05 / I13）
    {
        let db = builtin.host.db.lock().unwrap();
        db.set_secret(
            "ai.provider.prov_diag.api_key",
            "tok-reg-diag-secret-77889",
            1.0,
        )
        .unwrap();
    }
    let bundle = builtin.diagnostics_bundle();
    assert_eq!(bundle["format"], "moss-voice-diagnostics");
    assert_eq!(bundle["format_version"], 2);
    assert_eq!(bundle["app"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(bundle["events"].as_array().unwrap().len(), events.len());
    assert_eq!(bundle["events_dropped"]["info"], 0);
    assert_eq!(bundle["approvals"]["limit"], APPROVALS_IN_BUNDLE);
    assert!(bundle["approvals"]["items"].is_array() && bundle["approvals"]["error"].is_null());
    assert_eq!(bundle["models"]["llm"]["model"], "gpt-test");
    assert_eq!(bundle["models"]["llm"]["key_set"], true);
    let log_tail = bundle["app_log_tail"].as_str().unwrap();
    assert!(
        log_tail.len() > 2500,
        "app_log_tail 不应被 scrub_diagnostic_text 按 2000 字截断：len={}",
        log_tail.len()
    );
    assert!(
        log_tail.contains("<ip>"),
        "导出诊断包须遮盖运行日志中的 IP：{log_tail}"
    );
    assert!(!log_tail.contains("192.168.31.88"));
    assert!(!log_tail.contains("sk-bundlelogsecret999"));
    assert!(
        bundle["included"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.as_str() == Some("最近运行日志（已脱敏）"))
    );
    let text = bundle.to_string();
    for secret in [
        "sk-test-llm",
        "sk-test-asr",
        "sk-test-tts",
        "tok-reg-diag-secret-77889",
    ] {
        assert!(!text.contains(secret), "诊断包泄露了 {secret}");
    }
    assert!(
        bundle["excluded"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.as_str().unwrap().contains("密钥"))
    );
}

/// n68：诊断包脱敏覆盖每一个字符串字段（键值写法的密钥、Bearer、带凭据地址、设备 IP）。
#[test]
fn diagnostics_bundle_scrub_masks_every_string() {
    let mut bundle = serde_json::json!({
        "events": [{"text": "OTA 请求被拒绝（192.168.31.20）", "detail": "api_key: sk-abc123 Authorization: Bearer tok.en"}],
        "models": {"llm": {"url": "https://user:pw@llm.example.test/v1?key=zzz", "model": "gpt-test"}},
        "sessions": [{"ip": "10.1.2.3", "device_id": "aa:bb:cc:11:22:33"}],
        "nested": [["token=abcd"]],
        "number": 42,
    });
    scrub_bundle(&mut bundle);
    let text = bundle.to_string();
    for leak in [
        "192.168.31.20",
        "sk-abc123",
        "tok.en",
        "user:pw",
        "zzz",
        "10.1.2.3",
        "abcd",
    ] {
        assert!(!text.contains(leak), "{leak} 未脱敏：{text}");
    }
    assert_eq!(
        bundle["models"]["llm"]["url"],
        "https://[REDACTED]@llm.example.test/v1?[REDACTED]"
    );
    assert_eq!(bundle["models"]["llm"]["model"], "gpt-test");
    assert_eq!(bundle["sessions"][0]["ip"], "<ip>");
    assert_eq!(
        bundle["sessions"][0]["device_id"], "aa:bb:cc:11:22:33",
        "设备编号保留用于排障"
    );
    assert_eq!(bundle["number"], 42);
}

#[test]
fn models_list_uses_stored_section_secret_without_echoing_it() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap_or(0);
        let head = String::from_utf8_lossy(&buf[..n]).to_string();
        let body = br#"{"object":"list","data":[{"id":"FunAudioLLM/SenseVoiceSmall"},{"id":"Qwen/Qwen2.5-7B-Instruct"}]}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.write_all(body);
        let _ = tx.send(head);
    });

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    host.db
        .lock()
        .unwrap()
        .set_secret("voice.asr.main", "sk-stored-asr-secret", 1.0)
        .unwrap();
    let builtin = init(Some(host)).0.unwrap();
    let mut initial_settings = builtin.settings();
    initial_settings.builtin_models.asr = Some(moss_voice::settings::BuiltinProvider {
        kind: ProviderKind::Openai,
        url: format!("http://127.0.0.1:{port}/v1/audio/transcriptions"),
        model: "FunAudioLLM/SenseVoiceSmall".into(),
        voice: String::new(),
        prompt_text: String::new(),
        speed: 1.0,
    });
    moss_voice::settings::save(&builtin.settings_file(), &initial_settings).unwrap();

    let input = SectionInput {
        url: format!("http://127.0.0.1:{port}/v1/audio/transcriptions"),
        ..Default::default()
    };
    let out = builtin.models_list(Section::Asr, &input).unwrap();
    assert_eq!(out["ok"], true);
    assert_eq!(
        out["models"],
        serde_json::json!(["FunAudioLLM/SenseVoiceSmall", "Qwen/Qwen2.5-7B-Instruct"])
    );
    assert!(!out.to_string().contains("sk-stored-asr-secret"));
    let head = rx.recv().unwrap();
    assert!(head.starts_with("GET /v1/models "), "{head}");
    assert!(
        head.to_ascii_lowercase()
            .contains("authorization: bearer sk-stored-asr-secret"),
        "{head}"
    );

    // 同基础地址跨分区复用已保存密钥（例如 TTS 填同一个基础地址且留空密钥时，自动沿用 ASR 已保存的本机密钥）
    let mut settings = builtin.settings();
    settings.builtin_models.asr = Some(moss_voice::settings::BuiltinProvider {
        kind: ProviderKind::Openai,
        url: format!("http://127.0.0.1:{port}/v1/audio/transcriptions"),
        model: "FunAudioLLM/SenseVoiceSmall".into(),
        voice: String::new(),
        prompt_text: String::new(),
        speed: 1.0,
    });
    moss_voice::settings::save(&builtin.settings_file(), &settings).unwrap();
    let tts_input = SectionInput {
        url: format!("http://127.0.0.1:{port}/v1"),
        ..Default::default()
    };
    assert_eq!(
        builtin
            .secret_or_same_origin(Section::Tts, &tts_input)
            .unwrap()
            .as_deref(),
        Some("sk-stored-asr-secret")
    );

    // 切换服务商或域名且密钥留空时：严禁将本分区旧服务商密钥发往新域名，若有新域名同源分区密钥则改用新同源密钥，无同源密钥则在保存时清掉旧密钥
    builtin
        .models_save(
            &moss_voice::models::ModelsInput {
                llm: Some(SectionInput {
                    url: "https://maas.qianwenaiapi.com/compatible-mode/v1".into(),
                    api_key: "sk-qianwen-llm-secret".into(),
                    model: "qwen3.8-flash".into(),
                    ..Default::default()
                }),
                tts: Some(SectionInput {
                    url: "https://old-tts.example.test/v1".into(),
                    api_key: "sk-old-tts-vendor-secret".into(),
                    model: "tts-1".into(),
                    voice: "alloy".into(),
                    speed: Some(1.0),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    let other_vendor_tts = SectionInput {
        url: "https://another-vendor.example.test/v1".into(),
        model: "tts-1".into(),
        voice: "alloy".into(),
        ..Default::default()
    };
    assert_eq!(
        builtin
            .secret_or_same_origin(Section::Tts, &other_vendor_tts)
            .unwrap(),
        None,
        "切换第三方域名且留空密钥时不得外泄旧 TTS 密钥"
    );
    let dashscope_tts = SectionInput {
        kind: ProviderKind::Dashscope,
        url: "https://maas.qianwenaiapi.com/api/v1".into(),
        model: "qwen-audio-3.1-tts-flash".into(),
        voice: "longanhuan_v3.1".into(),
        speed: Some(1.0),
        ..Default::default()
    };
    assert_eq!(
        builtin
            .secret_or_same_origin(Section::Tts, &dashscope_tts)
            .unwrap()
            .as_deref(),
        Some("sk-qianwen-llm-secret"),
        "切到千问合成且留空密钥时应复用同源千问大模型密钥而非旧 TTS 密钥"
    );
    builtin
        .models_save(
            &moss_voice::models::ModelsInput {
                tts: Some(dashscope_tts),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(
        builtin
            .host
            .db
            .lock()
            .unwrap()
            .get_secret("voice.tts.main")
            .unwrap()
            .as_deref(),
        Some("sk-qianwen-llm-secret"),
        "保存新服务商且留空密钥时应覆盖为新同源密钥"
    );
    builtin
        .models_save(
            &moss_voice::models::ModelsInput {
                tts: Some(SectionInput {
                    url: "http://127.0.0.1:11434/v1".into(),
                    model: "local-tts".into(),
                    voice: "alloy".into(),
                    speed: Some(1.0),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(
        builtin
            .host
            .db
            .lock()
            .unwrap()
            .get_secret("voice.tts.main")
            .unwrap(),
        None,
        "切换到无同源密钥的本机服务且留空密钥时应清掉旧云端密钥"
    );
}

#[test]
fn jev_save_shares_system_secret_switches_model_and_clears_cleanly() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    // 初始未配置
    let initial = builtin.status();
    assert_eq!(initial["jev"]["key_set"], false);
    assert_eq!(initial["jev"]["model"], "typesafe/jev-1.14");

    // 保存 Jev 配置：写入与系统设置共用的 app_secrets["jev_api_key"] 与顶层 jev_enabled，且返回状态不回显密钥
    let saved = builtin
        .jev_save(
            Some(&serde_json::json!({
                "api_key": "sk-or-shared-jev-secret",
                "model": "typesafe/jev-1.13",
                "voice_enabled": true,
                "feedback_enabled": true,
            })),
            false,
        )
        .unwrap();
    assert_eq!(saved["jev"]["key_set"], true);
    assert_eq!(saved["jev"]["model"], "typesafe/jev-1.13");
    assert_eq!(saved["jev"]["voice_enabled"], true);
    assert_eq!(saved["jev"]["feedback_enabled"], true);
    assert!(!saved.to_string().contains("sk-or-shared-jev-secret"));
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .get_secret("jev_api_key")
            .unwrap()
            .as_deref(),
        Some("sk-or-shared-jev-secret")
    );
    assert!(moss_voice::settings::jev_feedback_enabled(
        &builtin.settings_file()
    ));

    // 顶部第 5 栏下拉框通过 local_save 切换模型版本与开关
    let switched = builtin
        .local_save(&serde_json::json!({
            "jev_filter_enabled": true,
            "jev_model": "typesafe/jev-1.14",
        }))
        .unwrap();
    assert_eq!(switched["jev"]["model"], "typesafe/jev-1.14");
    assert!(
        builtin
            .local_save(&serde_json::json!({"jev_model": "gpt-4o"}))
            .is_err()
    );

    // 删除此项：清理 jev_api_key，并重置语音筛选与加工反馈开关
    let cleared = builtin.jev_save(None, true).unwrap();
    assert_eq!(cleared["jev"]["key_set"], false);
    assert_eq!(cleared["jev"]["voice_enabled"], false);
    assert_eq!(cleared["jev"]["feedback_enabled"], false);
    assert_eq!(
        host.db.lock().unwrap().get_secret("jev_api_key").unwrap(),
        None
    );
}

#[test]
fn screen_pack_auto_keep_is_opt_in_and_only_retries_once_a_day() {
    use moss_voice::settings::DeviceHardwarePrefs;
    use moss_voice_server::ScreenCardStyle;
    const NOW: u64 = 1_790_000_000;
    let hud = moss_voice_server::screen_pack::pack_marker(ScreenCardStyle::MossHud);
    let bot = moss_voice_server::screen_pack::pack_marker(ScreenCardStyle::GoggleBot);
    // 判定：没记录 / 没装 → 推；版本+画风+指纹完全一致 → 不推；无指纹旧两段式或指纹不符 → 推；等下载未过期 → 不推；过期 → 推；一天内自动推过 → 不推
    assert!(screen_pack_auto_due(None, &hud, NOW));
    assert!(screen_pack_auto_due(
        Some(&DeviceHardwarePrefs::default()),
        &hud,
        NOW
    ));
    let installed = DeviceHardwarePrefs {
        screen_pack: Some(hud.clone()),
        ..DeviceHardwarePrefs::default()
    };
    assert!(!screen_pack_auto_due(Some(&installed), &hud, NOW));
    let legacy_unfingerprinted = DeviceHardwarePrefs {
        screen_pack: Some("moss-screen-2:moss_hud".into()),
        ..DeviceHardwarePrefs::default()
    };
    assert!(
        screen_pack_auto_due(Some(&legacy_unfingerprinted), &hud, NOW),
        "旧两段式无指纹标记要自动同步重刷补齐指纹"
    );
    let stale_fp = DeviceHardwarePrefs {
        screen_pack: Some("moss-screen-2:moss_hud:0000000000000000".into()),
        ..DeviceHardwarePrefs::default()
    };
    assert!(
        screen_pack_auto_due(Some(&stale_fp), &hud, NOW),
        "底包或字库指纹变化后要自动更新"
    );
    let old_version = DeviceHardwarePrefs {
        screen_pack: Some("moss-screen-1:moss_hud".into()),
        ..DeviceHardwarePrefs::default()
    };
    let other_style = DeviceHardwarePrefs {
        screen_pack: Some(bot.clone()),
        ..DeviceHardwarePrefs::default()
    };
    assert!(
        screen_pack_auto_due(Some(&other_style), &hud, NOW),
        "换了画风要重刷，开机待命画面才跟着换"
    );
    assert!(
        screen_pack_auto_due(Some(&old_version), &hud, NOW),
        "旧无字库版 moss-screen-1 要自动升级重刷补回中文字库"
    );
    let pending = DeviceHardwarePrefs {
        screen_pack_pending: Some(hud.clone()),
        screen_pack_pending_at: Some(NOW - 60),
        ..DeviceHardwarePrefs::default()
    };
    assert!(
        !screen_pack_auto_due(Some(&pending), &hud, NOW),
        "等下载时不重复推"
    );
    let expired = DeviceHardwarePrefs {
        screen_pack_pending_at: Some(NOW - 31 * 60),
        ..pending.clone()
    };
    assert!(screen_pack_auto_due(Some(&expired), &hud, NOW));
    let tried = DeviceHardwarePrefs {
        screen_pack_auto_at: Some(NOW - 3600),
        ..DeviceHardwarePrefs::default()
    };
    assert!(
        !screen_pack_auto_due(Some(&tried), &hud, NOW),
        "失败也不在一天内反复重启设备"
    );
    assert!(screen_pack_auto_due(Some(&tried), &hud, NOW + 24 * 3600));

    // 开关默认关；关着或服务没运行时什么也不推
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    assert!(!builtin.settings().builtin_local.screen_pack_auto_keep);
    assert_eq!(builtin.screen_pack_auto_tick(NOW), None);
    let saved = builtin
        .local_save(&serde_json::json!({"screen_pack_auto_keep": true}))
        .unwrap();
    assert_eq!(saved["local"]["settings"]["screen_pack_auto_keep"], true);
    assert_eq!(saved["restarted"], false, "开关热生效，不重启服务");
    assert_eq!(builtin.screen_pack_auto_tick(NOW), None, "服务没运行时不推");
    assert!(
        builtin
            .local_save(&serde_json::json!({"screen_pack_auto_keep": "yes"}))
            .is_err()
    );
    // 换画风：清掉“一天内已自动推过”，开着自动保持时马上按新画风重刷；状态里旧画风标为 style_outdated
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        let entry = s.builtin_device_prefs.entry("dev-1".into()).or_default();
        entry.screen_pack = Some(hud.clone());
        entry.screen_pack_auto_at = Some(NOW);
        Ok(())
    })
    .unwrap();
    builtin
        .local_save(&serde_json::json!({"screen_card_style": "moss_hud"}))
        .unwrap();
    assert_eq!(
        moss_voice::settings::load(&builtin.settings_file()).builtin_device_prefs["dev-1"]
            .screen_pack_auto_at,
        Some(NOW),
        "画风没变不清"
    );
    builtin
        .local_save(&serde_json::json!({"screen_card_style": "goggle_bot"}))
        .unwrap();
    let settings = moss_voice::settings::load(&builtin.settings_file());
    assert_eq!(
        settings.builtin_device_prefs["dev-1"].screen_pack_auto_at,
        None
    );
    assert_eq!(current_screen_pack_marker(&settings), bot);
    assert!(screen_pack_auto_due(
        settings.builtin_device_prefs.get("dev-1"),
        &current_screen_pack_marker(&settings),
        NOW
    ));

    // n84：导入 / 移除基础资源包会立即刷新指纹并清掉 24 小时自动节流；重复导入同一份底包不清节流
    let base_file = temp.path().join("custom-base.bin");
    let base_bytes = moss_voice_server::wake_assets::pack_assets(&[
        moss_voice_server::wake_assets::AssetEntry {
            name: "font.bin".into(),
            data: vec![1, 2, 3, 4],
            width: 0,
            height: 0,
        },
        moss_voice_server::wake_assets::AssetEntry {
            name: "index.json".into(),
            data: br#"{"version":1,"text_font":"font.bin"}"#.to_vec(),
            width: 0,
            height: 0,
        },
    ])
    .unwrap();
    std::fs::write(&base_file, &base_bytes).unwrap();
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        let entry = s.builtin_device_prefs.entry("dev-1".into()).or_default();
        entry.screen_pack = Some(bot.clone());
        entry.screen_pack_auto_at = Some(NOW);
        Ok(())
    })
    .unwrap();
    builtin.wakeword_import_base(&base_file).unwrap();
    let after_import = moss_voice::settings::load(&builtin.settings_file());
    assert_eq!(
        after_import.builtin_device_prefs["dev-1"].screen_pack_auto_at, None,
        "导入新底包后清掉自动节流"
    );
    let expected_with_base = expected_device_screen_pack_marker(
        ScreenCardStyle::GoggleBot,
        Some((20, 4)),
        Some((320, 240)),
        false,
        None,
        builtin.base_pack_fingerprint(),
        Some(&bot),
    );
    assert_ne!(expected_with_base, bot, "导入底包后期望标记指纹已更新");
    assert_eq!(
        moss_voice_server::screen_pack::compare_pack_marker(Some(&bot), &expected_with_base),
        moss_voice_server::screen_pack::PackMatchState::AssetsOutdated
    );

    // 重复导入内容完全一致的底包：不清空自动节流
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_device_prefs
            .get_mut("dev-1")
            .unwrap()
            .screen_pack_auto_at = Some(NOW);
        Ok(())
    })
    .unwrap();
    builtin.wakeword_import_base(&base_file).unwrap();
    assert_eq!(
        moss_voice::settings::load(&builtin.settings_file()).builtin_device_prefs["dev-1"]
            .screen_pack_auto_at,
        Some(NOW),
        "重复导入相同底包不清节流"
    );

    // 移除底包：恢复无底包指纹并清掉自动节流
    builtin
        .wakeword_manage(&serde_json::json!({"action": "clear_base", "confirmed": true}))
        .unwrap();
    assert_eq!(
        moss_voice::settings::load(&builtin.settings_file()).builtin_device_prefs["dev-1"]
            .screen_pack_auto_at,
        None,
        "移除底包后清掉自动节流"
    );
    let expected_after_clear = expected_device_screen_pack_marker(
        ScreenCardStyle::GoggleBot,
        Some((20, 4)),
        Some((320, 240)),
        false,
        None,
        builtin.base_pack_fingerprint(),
        Some(&bot),
    );
    assert_eq!(expected_after_clear, bot);

    // 超大屏（800×480）因 8 MB 分区限制回退装入 20_4 字库后，常连模式重启重连尚未发 hello
    // （hello_json 快照仍留刷前 30_4，或固件报非标准 24_4）：已装 20_4 指纹仍应判为最新，底包变了立即判过期
    {
        let db = builtin.host.db.lock().unwrap();
        db.voice_device_seen("dev-800", "cli-800", "board", "2.0.4", "192.0.2.8", 1.0)
            .unwrap();
        db.voice_device_snapshot(
            "dev-800",
            "hello",
            r#"{"text_font":{"size":30,"bpp":4}}"#,
            2.0,
        )
        .unwrap();
    }
    let dev_800 = builtin
        .host
        .db
        .lock()
        .unwrap()
        .voice_device("dev-800")
        .unwrap();
    let none_fp = builtin.base_pack_fingerprint();
    let fallback_800_20 = moss_voice_server::screen_pack::pack_marker_for(
        ScreenCardStyle::GoggleBot,
        (800, 480),
        Some(moss_voice_server::glyph_font::PROFILES[2]),
        none_fp,
    )
    .unwrap();
    assert_eq!(
        expected_device_screen_pack_marker(
            ScreenCardStyle::GoggleBot,
            None,
            Some((800, 480)),
            false,
            dev_800.as_ref(),
            none_fp,
            Some(&fallback_800_20),
        ),
        fallback_800_20,
        "常连重连未发 hello、快照仍为 30_4 时，已装 20_4 回退包应视为最新"
    );
    assert_eq!(
        expected_device_screen_pack_marker(
            ScreenCardStyle::GoggleBot,
            Some((24, 4)),
            Some((800, 480)),
            false,
            dev_800.as_ref(),
            none_fp,
            Some(&fallback_800_20),
        ),
        fallback_800_20,
        "超大屏上报非标准字号时，已装 20_4 回退包同样视为最新"
    );
    let custom_fp = moss_voice_server::wake_assets::fingerprint_base_pack(Some(&base_bytes));
    assert_ne!(
        expected_device_screen_pack_marker(
            ScreenCardStyle::GoggleBot,
            None,
            Some((800, 480)),
            false,
            dev_800.as_ref(),
            custom_fp,
            Some(&fallback_800_20),
        ),
        fallback_800_20,
        "底包变更后 20_4 回退包必须立即判为过期"
    );

    // base-assets.bin 存在但暂不可读（这里用同名目录模拟 metadata 成功、fs::read 失败）：不得把空指纹写进缓存
    let bad_base = builtin.wakeword_dir().join("base-assets.bin");
    std::fs::create_dir_all(&bad_base).unwrap();
    assert_eq!(builtin.base_pack_fingerprint(), none_fp);
    assert!(
        builtin.wakeword_base_fp_cache.lock().unwrap().is_none(),
        "读取失败时不得污染底包指纹缓存"
    );
    std::fs::remove_dir_all(&bad_base).unwrap();
}

#[test]
fn chat_logs_are_on_by_default_persist_across_restarts_and_clear_on_demand() {
    use moss_voice_server::DeviceRegistry;
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let initial = builtin.status();
    assert_eq!(initial["debug_enabled"], true, "默认开启对话记录");
    assert_eq!(initial["debug_traces"].as_array().unwrap().len(), 0);

    let registry = DbRegistry {
        db: host.db.clone(),
        host: host.clone(),
        settings_file: builtin.settings_file(),
        chat_log_enabled: builtin.debug_trace_enabled.clone(),
        chat_log_epoch: builtin.chat_log_epoch.clone(),
    };
    registry.record_chat_turn(&moss_voice_server::TurnDebugTrace {
        id: 0,
        at_ms: 1_790_000_123,
        device_id: "dev-chat".into(),
        session_id: "s-chat".into(),
        turn: 1,
        at: 1_790_000,
        raw_asr: "今天天气怎么样".into(),
        corrected_asr: "今天天气怎么样".into(),
        tools: vec![moss_voice_server::DebugToolTrace {
            name: "get_weather".into(),
            arguments: "{}".into(),
            result: "晴，22度".into(),
            ..Default::default()
        }],
        reply: "今天天气晴朗，气温22度，非常适合出门。".into(),
        spoken: "今天天气晴朗，".into(),
        outcome: "interrupted".into(),
        truncated: false,
        tools_dropped: 0,
        simulated: false,
        bench_window: false,
        voice_to_voice_ms: Some(1_240),
        audio_expected: Some(true),
        ..Default::default()
    });

    // 模拟重启 BuiltinVoice 实例：历史记录仍在
    let restarted = init(Some(host)).0.unwrap();
    let after = restarted.status();
    assert_eq!(after["latency_summary"]["window"], 20);
    assert_eq!(after["latency_summary"]["sample_count"], 0);
    assert!(after["latency_summary"]["median_ms"].is_null());
    assert!(after["latency_summary"]["p90_ms"].is_null());
    let traces = after["debug_traces"].as_array().unwrap();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0]["device_id"], "dev-chat");
    assert_eq!(traces[0]["raw_asr"], "今天天气怎么样");
    assert_eq!(traces[0]["reply"], "今天天气晴朗，气温22度，非常适合出门。");
    assert_eq!(traces[0]["spoken"], "今天天气晴朗，");
    assert_eq!(traces[0]["outcome"], "interrupted");
    assert_eq!(traces[0]["voice_to_voice_ms"], 1_240);
    assert_eq!(traces[0]["audio_expected"], true);

    // 关掉开关：停录且导出诊断包不含历史对话，但本机数据库里的旧记录不被误删
    let toggled = restarted
        .local_save(&serde_json::json!({"chat_log_enabled": false}))
        .unwrap();
    assert_eq!(toggled["hot_applied"], true);
    assert_eq!(toggled["restarted"], false);
    assert_eq!(toggled["debug_enabled"], false);
    assert_eq!(toggled["debug_traces"].as_array().unwrap().len(), 1);
    let bundle = restarted.diagnostics_bundle();
    assert_eq!(bundle["debug_traces"].as_array().unwrap().len(), 0);

    let restarted_registry = DbRegistry {
        db: restarted.host.db.clone(),
        host: restarted.host.clone(),
        settings_file: restarted.settings_file(),
        chat_log_enabled: restarted.debug_trace_enabled.clone(),
        chat_log_epoch: restarted.chat_log_epoch.clone(),
    };
    let secret_turn = || moss_voice_server::TurnDebugTrace {
        id: 0,
        at_ms: 1_790_000_200,
        device_id: "dev-chat".into(),
        session_id: "s-chat".into(),
        turn: 2,
        at: 1_790_000,
        raw_asr: "Authorization Bearer fake_val api_key fake_api_val".into(),
        corrected_asr: "password fake_pw_val".into(),
        tools: vec![moss_voice_server::DebugToolTrace {
            name: "fetch".into(),
            arguments: r#"{"token":"fake_json_tok"}"#.into(),
            result: "https://fakeuser:fakepass@example.invalid/x?token=fake2".into(),
            ..Default::default()
        }],
        reply: "Bearer fake_reply_tok".into(),
        spoken: "done".into(),
        outcome: "done".into(),
        truncated: false,
        tools_dropped: 0,
        simulated: false,
        bench_window: false,
        ..Default::default()
    };
    restarted_registry.record_chat_turn(&secret_turn());
    assert_eq!(
        restarted
            .host
            .db
            .lock()
            .unwrap()
            .list_voice_chat_logs(20)
            .unwrap()
            .len(),
        1,
        "关闭对话记录期间新轮次不得写入数据库"
    );

    // #11：重新开启后，含空格分隔和键值写法的合成凭据经 record_chat_turn -> DB -> 诊断导出整条链路都不得留存原文
    let reenabled = restarted
        .local_save(&serde_json::json!({"chat_log_enabled": true}))
        .unwrap();
    restarted_registry.record_chat_turn(&secret_turn());
    let reenabled_status = restarted.status();
    let exported = restarted.diagnostics_bundle();
    let db_rows = restarted
        .host
        .db
        .lock()
        .unwrap()
        .list_voice_chat_logs(20)
        .unwrap();
    assert_eq!(db_rows.len(), 2, "重新开启后应持久化第 2 轮脱敏记录");
    let combined = format!("{}{}{}{:?}", reenabled, reenabled_status, exported, db_rows);
    for leak in [
        "fake_val",
        "fake_api_val",
        "fake_pw_val",
        "fake_json_tok",
        "fakeuser",
        "fakepass",
        "fake2",
        "fake_reply_tok",
    ] {
        assert!(
            !combined.contains(leak),
            "{leak} leaked across DB/export: {combined}"
        );
    }

    // 显式清空：本机记录清零
    let cleared = restarted
        .local_save(&serde_json::json!({"clear_debug_traces": true}))
        .unwrap();
    assert_eq!(cleared["hot_applied"], true);
    assert_eq!(cleared["restarted"], false);
    assert_eq!(cleared["debug_traces"].as_array().unwrap().len(), 0);
}

fn seed_chat_logs(builtin: &BuiltinVoice, rows: &[(i64, &str)]) {
    let db = builtin.host.db.lock().unwrap();
    for (at_ms, raw) in rows {
        db.append_voice_chat_log(&laser_runtime::VoiceChatLogRecord {
            at_ms: *at_ms,
            device_id: "dev-chat".into(),
            session_id: "s-chat".into(),
            turn: 1,
            raw_asr: (*raw).into(),
            corrected_asr: (*raw).into(),
            reply: "好的".into(),
            spoken: "好的".into(),
            tools_json: "[]".into(),
            outcome: "done".into(),
            ..Default::default()
        })
        .unwrap();
    }
}

#[test]
fn chat_log_list_pages_and_searches_in_backend_and_status_only_keeps_a_recent_slice() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    let now = 1_790_000_000_000i64;
    // 超过旧的 500 条上限，且远多于状态里的最近 30 条
    let texts: Vec<String> = (0..520).map(|i| format!("第{i}句话")).collect();
    let rows: Vec<(i64, &str)> = texts
        .iter()
        .enumerate()
        .map(|(i, t)| (now + i as i64 * 1000, t.as_str()))
        .collect();
    seed_chat_logs(&builtin, &rows);

    let status = builtin.status();
    assert_eq!(
        status["debug_traces"].as_array().unwrap().len(),
        30,
        "状态只带最近一小段给实时视图，历史走 chat_log_list"
    );
    assert_eq!(status["debug_traces"][0]["raw_asr"], "第519句话");
    assert_eq!(status["chat_log_retention_days"], 0, "默认永久保存");

    // 游标翻页走完全部 520 条
    let mut seen = 0usize;
    let mut cursor = serde_json::Value::Null;
    let mut pages = 0;
    loop {
        let page = builtin
            .asr_corpus_manage(
                &serde_json::json!({"action": "chat_log_list", "limit": 200, "before": cursor}),
            )
            .unwrap();
        let items = page["items"].as_array().unwrap();
        seen += items.len();
        pages += 1;
        if page["has_more"] != true {
            assert!(page["next_cursor"].is_null());
            break;
        }
        cursor = page["next_cursor"].clone();
        assert!(cursor["id"].as_i64().is_some());
    }
    assert_eq!((seen, pages), (520, 3));

    // 搜索在后端做，命中的记录再多也分页
    let hit = builtin
        .asr_corpus_manage(
            &serde_json::json!({"action": "chat_log_list", "query": "第300句", "limit": 10}),
        )
        .unwrap();
    let items = hit["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["raw_asr"], "第300句话");
    assert_eq!(hit["has_more"], false);
    // 设备名对应出的设备号也能命中
    let by_device = builtin
        .asr_corpus_manage(&serde_json::json!({"action": "chat_log_list", "query": "不存在", "device_ids": ["dev-chat"], "limit": 5}))
        .unwrap();
    assert_eq!(by_device["items"].as_array().unwrap().len(), 5);
    assert_eq!(by_device["has_more"], true);
    // 导出用精简模式：只给文字内容，不带录音与标注字段
    let plain = builtin
        .asr_corpus_manage(
            &serde_json::json!({"action": "chat_log_list", "limit": 3, "plain": true}),
        )
        .unwrap();
    let first = &plain["items"][0];
    assert_eq!(first["raw_asr"], "第519句话");
    assert!(first["tools"].is_array());
    assert!(first.get("has_audio").is_none() && first.get("trace_audio_file").is_none());
    // 参数不对
    assert!(
        builtin
            .asr_corpus_manage(
                &serde_json::json!({"action": "chat_log_list", "before": {"at_ms": 1}})
            )
            .is_err()
    );
}

#[test]
fn chat_log_retention_needs_confirmation_before_deleting_then_prunes_and_survives_restart() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let day = 86_400_000i64;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    seed_chat_logs(
        &builtin,
        &[
            (now_ms - 400 * day, "一年多前"),
            (now_ms - 100 * day, "三个多月前"),
            (now_ms - 10 * day, "十天前"),
            (now_ms - 1000, "刚才"),
        ],
    );
    // 过程记录里放一个很旧的日期目录，验证录音天数也计入预估并同步到期
    let trace = host.api_service.process_trace().unwrap().clone();
    // 固定一个远早于任何保留档位的日期目录
    let old_day = "2020-01-01";
    let old_files = trace.dir().join(old_day).join("voice-files");
    std::fs::create_dir_all(&old_files).unwrap();
    std::fs::write(old_files.join("a.wav"), vec![0u8; 4096]).unwrap();

    let stats = builtin
        .asr_corpus_manage(&serde_json::json!({"action": "chat_log_stats", "retention_days": 90}))
        .unwrap();
    assert_eq!(stats["count"], 4);
    assert!(stats["approx_bytes"].as_i64().unwrap() > 0);
    assert_eq!(stats["oldest_at_ms"], now_ms - 400 * day);
    assert_eq!(stats["retention_days"], 0);
    assert_eq!(
        stats["would_delete"]["count"], 2,
        "400 天前和 100 天前早于 90 天线"
    );
    assert_eq!(stats["would_delete"]["trace_days"], 1);
    assert!(stats["would_delete"]["trace_bytes"].as_u64().unwrap() >= 4096);
    assert_eq!(stats["trace"]["enabled"], true, "过程记录默认开启");
    let forever = builtin
        .asr_corpus_manage(&serde_json::json!({"action": "chat_log_stats", "retention_days": 0}))
        .unwrap();
    assert_eq!(forever["would_delete"]["count"], 0, "永久不删任何东西");
    assert!(
        builtin
            .asr_corpus_manage(
                &serde_json::json!({"action": "chat_log_stats", "retention_days": 7})
            )
            .is_err(),
        "只接受 永久 / 365 / 90 / 30"
    );

    // 没确认：拒绝，什么都不删、设置不变
    let refused = builtin
        .local_save(&serde_json::json!({"chat_log_retention_days": 90}))
        .unwrap_err();
    assert_eq!(refused.code, "history_delete_unconfirmed");
    assert!(
        refused.message.contains("2 条对话记录"),
        "{}",
        refused.message
    );
    assert_eq!(builtin.status()["chat_log_retention_days"], 0);
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .voice_chat_log_stats(None)
            .unwrap()
            .count,
        4
    );
    assert!(old_files.join("a.wav").exists());

    // 确认后：保存、立即清理文字与录音
    let saved = builtin
        .local_save(&serde_json::json!({"chat_log_retention_days": 90, "chat_log_retention_confirmed": true}))
        .unwrap();
    assert_eq!(saved["hot_applied"], true);
    assert_eq!(saved["restarted"], false);
    assert_eq!(saved["chat_log_retention_days"], 90);
    let left: Vec<String> = host
        .db
        .lock()
        .unwrap()
        .list_voice_chat_logs(10)
        .unwrap()
        .into_iter()
        .map(|r| r.raw_asr)
        .collect();
    assert_eq!(left, ["刚才", "十天前"]);
    assert!(!old_files.join("a.wav").exists(), "录音随同一保留时长到期");
    assert_eq!(trace.retention_days(), 90);

    // 放宽（改回永久）不删东西，不需要确认；非法档位拒绝
    assert!(
        builtin
            .local_save(&serde_json::json!({"chat_log_retention_days": 14}))
            .is_err()
    );
    let forever = builtin
        .local_save(&serde_json::json!({"chat_log_retention_days": 0}))
        .unwrap();
    assert_eq!(forever["chat_log_retention_days"], 0);

    // 重启后保留时长仍在
    builtin
        .local_save(&serde_json::json!({"chat_log_retention_days": 30, "chat_log_retention_confirmed": true}))
        .unwrap();
    let restarted = init(Some(host)).0.unwrap();
    assert_eq!(restarted.status()["chat_log_retention_days"], 30);
}

#[test]
fn recording_a_turn_prunes_expired_rows_only_when_a_retention_is_chosen() {
    use moss_voice_server::DeviceRegistry;
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let registry = DbRegistry {
        db: host.db.clone(),
        host: host.clone(),
        settings_file: builtin.settings_file(),
        chat_log_enabled: builtin.debug_trace_enabled.clone(),
        chat_log_epoch: builtin.chat_log_epoch.clone(),
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let turn = |at_ms: u64, text: &str| moss_voice_server::TurnDebugTrace {
        at_ms,
        device_id: "dev-chat".into(),
        session_id: "s".into(),
        turn: 1,
        raw_asr: text.into(),
        corrected_asr: text.into(),
        reply: "好".into(),
        outcome: "done".into(),
        ..Default::default()
    };
    let old = now_ms - 400 * 86_400_000;
    // 永久（默认）：很旧的记录照常保存，追加新记录不会顺带删它
    registry.record_chat_turn(&turn(old, "很旧的一句"));
    registry.record_chat_turn(&turn(now_ms, "刚才一句"));
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .voice_chat_log_stats(None)
            .unwrap()
            .count,
        2
    );

    // 选了 90 天：下一次追加后检查到期（同一进程最多每小时一次，这里是第一次）
    builtin
        .local_save(&serde_json::json!({"chat_log_retention_days": 90, "chat_log_retention_confirmed": true}))
        .unwrap();
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .voice_chat_log_stats(None)
            .unwrap()
            .count,
        1
    );
    // 本进程第一次追加后的检查：过期的旧记录当场被清掉，新记录保留
    registry.record_chat_turn(&turn(old, "又补进来的旧记录"));
    registry.record_chat_turn(&turn(now_ms + 1, "新的一句"));
    let rows = host.db.lock().unwrap().list_voice_chat_logs(10).unwrap();
    assert_eq!(
        rows.iter().map(|r| r.raw_asr.as_str()).collect::<Vec<_>>(),
        ["新的一句", "刚才一句"]
    );
    // 一小时内不重复检查：这条旧记录先留着，等下一轮
    registry.record_chat_turn(&turn(old, "一小时内补进来的旧记录"));
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .voice_chat_log_stats(None)
            .unwrap()
            .count,
        3
    );
}

#[test]
fn chat_log_single_delete_and_clear_process_trace_are_separate_from_clear_all() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    seed_chat_logs(
        &builtin,
        &[(1_790_000_000_000, "第一句"), (1_790_000_001_000, "第二句")],
    );
    let first_id = builtin
        .asr_corpus_manage(&serde_json::json!({"action": "chat_log_list", "limit": 10}))
        .unwrap()["items"][1]["id"]
        .as_i64()
        .unwrap();
    let trace = host.api_service.process_trace().unwrap().clone();
    trace.record("voice", "语音", "asr", "识别结果", serde_json::json!({}));
    trace.flush();
    assert_eq!(trace.usage().days, 1);

    let deleted = builtin
        .asr_corpus_manage(&serde_json::json!({"action": "chat_log_delete", "id": first_id}))
        .unwrap();
    assert_eq!(deleted["deleted"], true);
    let again = builtin
        .asr_corpus_manage(&serde_json::json!({"action": "chat_log_delete", "id": first_id}))
        .unwrap();
    assert_eq!(again["deleted"], false);
    assert_eq!(
        builtin.status()["debug_traces"].as_array().unwrap().len(),
        1
    );

    // 清空全部对话记录不碰过程记录（两者共享同一条时间线，按域拆不开）
    builtin
        .local_save(&serde_json::json!({"clear_debug_traces": true}))
        .unwrap();
    assert_eq!(trace.usage().days, 1, "清空对话记录不删过程记录与录音");
    builtin
        .asr_corpus_manage(&serde_json::json!({"action": "chat_log_clear_process_trace"}))
        .unwrap();
    assert_eq!(trace.usage().days, 0);
}

#[test]
fn chat_log_export_streams_every_page_to_the_chosen_file() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let now = 1_790_000_000_000i64;
    // 跨多页（每页 200 条）：旧的前端导出会把这些全拼进内存
    let texts: Vec<String> = (0..520).map(|i| format!("第{i}句话")).collect();
    let rows: Vec<(i64, &str)> = texts
        .iter()
        .enumerate()
        .map(|(i, t)| (now + i as i64 * 1000, t.as_str()))
        .collect();
    seed_chat_logs(&builtin, &rows);
    let out = tempfile::tempdir().unwrap();

    let plan = builtin
        .chat_log_export_plan(&serde_json::json!({"format": "json"}))
        .unwrap();
    assert_eq!(plan["count"], 520);
    assert_eq!(plan["extension"], "json");
    assert!(
        plan["file_name"]
            .as_str()
            .unwrap()
            .starts_with("moss-chat-log-")
    );

    let target = out.path().join("all.json");
    let saved = builtin
        .chat_log_export_to_file(&serde_json::json!({"format": "json"}), &target)
        .unwrap();
    assert_eq!(saved["saved"], true);
    assert_eq!(saved["count"], 520);
    assert_eq!(saved["file_name"], "all.json");
    assert!(
        !saved
            .to_string()
            .contains(&out.path().display().to_string()),
        "返回值不含本机路径"
    );
    let parsed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
    assert_eq!(parsed["count"], 520);
    let records = parsed["records"].as_array().unwrap();
    assert_eq!(records.len(), 520);
    assert_eq!(records[0]["raw_asr"], "第519句话", "最新的在前");
    assert_eq!(records[519]["raw_asr"], "第0句话");
    assert_eq!(parsed["filter"], serde_json::Value::Null);
    assert_eq!(
        saved["bytes"].as_u64().unwrap(),
        std::fs::metadata(&target).unwrap().len()
    );
    assert!(
        std::fs::read_dir(out.path()).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("moss-part")),
        "写完不留临时文件"
    );

    // 搜索结果导出：条数与文件头一致，Markdown 带搜索词
    let md = out.path().join("hit.md");
    let saved_md = builtin
        .chat_log_export_to_file(
            &serde_json::json!({"format": "markdown", "query": "第30"}),
            &md,
        )
        .unwrap();
    assert_eq!(saved_md["count"], 11, "第30句、第300~309句");
    let text = std::fs::read_to_string(&md).unwrap();
    assert!(text.contains("共 11 条 · 搜索：第30"), "{text}");
    assert_eq!(text.matches("\n## ").count(), 11);

    // 没有可导出的记录：不创建文件
    let none = out.path().join("none.json");
    let empty = builtin
        .chat_log_export_to_file(
            &serde_json::json!({"format": "json", "query": "绝对不存在的话"}),
            &none,
        )
        .unwrap();
    assert_eq!(empty["saved"], false);
    assert_eq!(empty["count"], 0);
    assert!(!none.exists());

    // 扩展名不在白名单：拒绝，且不创建任何文件
    for bad in ["x.exe", "x.bat", "x.json.ps1"] {
        let path = out.path().join(bad);
        assert!(
            builtin
                .chat_log_export_to_file(&serde_json::json!({"format": "json"}), &path)
                .is_err(),
            "{bad}"
        );
        assert!(!path.exists());
    }
    assert!(
        builtin
            .chat_log_export_to_file(
                &serde_json::json!({"format": "markdown"}),
                &out.path().join("md-as.json")
            )
            .is_err(),
        "Markdown 不能存成 .json"
    );
    // 参数不对
    assert!(
        builtin
            .chat_log_export_plan(&serde_json::json!({"format": "csv"}))
            .is_err()
    );
    assert!(
        builtin
            .chat_log_export_plan(&serde_json::json!({"format": "json", "query": "字".repeat(201)}))
            .is_err()
    );

    // 目标目录不存在：报错，不留半截文件
    let missing = out.path().join("missing-dir").join("a.json");
    assert!(
        builtin
            .chat_log_export_to_file(&serde_json::json!({"format": "json"}), &missing)
            .is_err()
    );
    assert!(!missing.exists());
}

#[test]
fn chat_log_export_snapshot_includes_higher_id_after_wall_clock_rollback() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    {
        let db = host.db.lock().unwrap();
        for (expected_id, at_ms, text) in [
            (1, 100, "第一条"),
            (2, 300, "墙钟偏快第二条"),
            (3, 200, "校正后第三条"),
        ] {
            let id = db
                .append_voice_chat_log(&laser_runtime::VoiceChatLogRecord {
                    at_ms,
                    device_id: "dev-clock".into(),
                    session_id: "s1".into(),
                    turn: expected_id,
                    raw_asr: text.into(),
                    corrected_asr: text.into(),
                    reply: "收到".into(),
                    outcome: "done".into(),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(id, expected_id);
        }
    }
    let plan = builtin
        .chat_log_export_plan(&serde_json::json!({"format": "json"}))
        .unwrap();
    assert_eq!(plan["count"], 3, "快照上界按 MAX(id) 取，不能漏掉 id=3");

    let out = tempfile::tempdir().unwrap();
    let target = out.path().join("clock-skew.json");
    let saved = builtin
        .chat_log_export_to_file(&serde_json::json!({"format": "json"}), &target)
        .unwrap();
    assert_eq!(saved["count"], 3);
    let parsed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
    assert_eq!(parsed["count"], 3);
    let exported_texts: Vec<&str> = parsed["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["raw_asr"].as_str().unwrap())
        .collect();
    assert_eq!(
        exported_texts,
        ["墙钟偏快第二条", "校正后第三条", "第一条"],
        "三条记录全部按 (at_ms, id) 倒序导出"
    );
}

#[test]
fn chat_log_export_protects_existing_files_part_files_and_cleans_up_on_midway_errors() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let now = 1_790_000_000_000i64;
    let long_texts: Vec<String> = (0..250)
        .map(|i| format!("第{i}轮长对话内容-{}", "测".repeat(64)))
        .collect();
    let rows: Vec<(i64, &str)> = long_texts
        .iter()
        .enumerate()
        .map(|(i, text)| (now + i as i64 * 1000, text.as_str()))
        .collect();
    seed_chat_logs(&builtin, &rows);
    let out = tempfile::tempdir().unwrap();
    let out_dir_str = out.path().display().to_string();

    // H4-1：无后缀路径补全 .json / .md 后若同名文件已存在，拒绝静默覆盖且错误不含完整路径
    let existing_json = out.path().join("report.json");
    std::fs::write(&existing_json, "ORIGINAL-JSON").unwrap();
    let err_no_ext = builtin
        .chat_log_export_to_file(
            &serde_json::json!({"format": "json"}),
            &out.path().join("report"),
        )
        .unwrap_err();
    assert_eq!(err_no_ext.code, "chat_log_export_failed");
    assert!(
        !err_no_ext.message.contains(&out_dir_str),
        "{}",
        err_no_ext.message
    );
    assert_eq!(
        std::fs::read_to_string(&existing_json).unwrap(),
        "ORIGINAL-JSON"
    );

    // H4-2：临时文件 .moss-part 已存在（普通文件或符号链接）时 create_new 拒绝，不截断、不跟随链接、也不误删原有 .moss-part
    let guarded_target = out.path().join("guarded.json");
    let guarded_part = out.path().join("guarded.json.moss-part");
    std::fs::write(&guarded_target, "KEEP-TARGET").unwrap();
    std::fs::write(&guarded_part, "IN-PROGRESS-PART").unwrap();
    let err_part = builtin
        .chat_log_export_to_file(&serde_json::json!({"format": "json"}), &guarded_target)
        .unwrap_err();
    assert_eq!(err_part.code, "chat_log_export_failed");
    assert!(
        !err_part.message.contains(&out_dir_str),
        "{}",
        err_part.message
    );
    assert_eq!(
        std::fs::read_to_string(&guarded_part).unwrap(),
        "IN-PROGRESS-PART",
        "已有的 .moss-part 不得被截断或删除"
    );
    assert_eq!(
        std::fs::read_to_string(&guarded_target).unwrap(),
        "KEEP-TARGET"
    );
    std::fs::remove_file(&guarded_part).unwrap();

    #[cfg(unix)]
    {
        let victim = out.path().join("victim.txt");
        std::fs::write(&victim, "PRECIOUS-DATA").unwrap();
        let sym_target = out.path().join("symlinked.json");
        let sym_part = out.path().join("symlinked.json.moss-part");
        std::os::unix::fs::symlink(&victim, &sym_part).unwrap();
        let err_sym = builtin
            .chat_log_export_to_file(&serde_json::json!({"format": "json"}), &sym_target)
            .unwrap_err();
        assert_eq!(err_sym.code, "chat_log_export_failed");
        assert_eq!(
            std::fs::read_to_string(&victim).unwrap(),
            "PRECIOUS-DATA",
            "符号链接目标绝不能被截断覆盖"
        );
        assert!(
            std::fs::symlink_metadata(&sym_part).is_ok(),
            "预置符号链接本身也不得被误删"
        );
        std::fs::remove_file(&sym_part).unwrap();
    }

    // H7-1：写到一半出错时，已落盘的半截 .moss-part 被删除，目标位置原有文件内容不变
    let half_target = out.path().join("half-failed.json");
    let half_part = out.path().join("half-failed.json.moss-part");
    std::fs::write(&half_target, "UNTOUCHED-BEFORE-FAIL").unwrap();
    let mut saw_non_empty_part = false;
    let err_mid_write = builtin
        .export_chat_log_to_file(
            &serde_json::json!({"format": "json"}),
            &half_target,
            |page_idx| {
                if page_idx == 1 {
                    let len = std::fs::metadata(&half_part)?.len();
                    saw_non_empty_part = len > 0;
                    return Err(std::io::Error::other("simulated disk full"));
                }
                Ok(())
            },
        )
        .unwrap_err();
    assert_eq!(err_mid_write.code, "chat_log_export_failed");
    assert!(saw_non_empty_part, "第 1 页 200 条长记录已刷入 .moss-part");
    assert!(!half_part.exists(), "中途写入失败后必须删除临时文件");
    assert_eq!(
        std::fs::read_to_string(&half_target).unwrap(),
        "UNTOUCHED-BEFORE-FAIL",
        "目标位置原有文件内容保持不变"
    );

    // H7-2：导出期间有记录被删除时返回明确错误、删除临时文件并保留目标原有文件
    let del_target = out.path().join("deleted-during-export.json");
    let del_part = out.path().join("deleted-during-export.json.moss-part");
    std::fs::write(&del_target, "UNTOUCHED-ON-ROW-DELETE").unwrap();
    let oldest_id = host
        .db
        .lock()
        .unwrap()
        .search_voice_chat_logs(&laser_runtime::VoiceChatLogQuery {
            limit: 1,
            before: Some((now + 1000, i64::MAX)),
            ..Default::default()
        })
        .unwrap()[0]
        .id;
    let db_for_hook = host.db.clone();
    let err_deleted = builtin
        .export_chat_log_to_file(
            &serde_json::json!({"format": "json"}),
            &del_target,
            |page_idx| {
                if page_idx == 1 {
                    assert!(del_part.exists());
                    assert!(
                        db_for_hook
                            .lock()
                            .unwrap()
                            .delete_voice_chat_log(oldest_id)
                            .unwrap()
                    );
                }
                Ok(())
            },
        )
        .unwrap_err();
    assert_eq!(err_deleted.code, "chat_log_export_failed");
    assert!(
        err_deleted.message.contains("导出期间有记录被删除"),
        "{}",
        err_deleted.message
    );
    assert!(!del_part.exists(), "条数不一致报错后必须清理临时文件");
    assert_eq!(
        std::fs::read_to_string(&del_target).unwrap(),
        "UNTOUCHED-ON-ROW-DELETE"
    );
}

#[test]
fn corrupt_settings_display_matches_effective_process_trace_and_retention() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    builtin
        .local_save(&serde_json::json!({
            "chat_log_retention_days": 90,
            "chat_log_retention_confirmed": true
        }))
        .unwrap();
    builtin
        .asr_corpus_manage(&serde_json::json!({"action": "set_process_trace", "enabled": false}))
        .unwrap();
    assert_eq!(builtin.status()["chat_log_retention_days"], 90);
    assert_eq!(builtin.status()["process_trace_enabled"], false);

    // settings.json 损坏后：状态与统计显示都沿用上次生效的“录音关、90 天”，不误报“录音开、永久”
    std::fs::write(builtin.settings_file(), b"{corrupt").unwrap();
    host.api_service.process_trace().unwrap().invalidate();
    let status = builtin.status();
    assert_eq!(status["process_trace_enabled"], false);
    assert_eq!(status["chat_log_retention_days"], 90);
    let stats = builtin
        .asr_corpus_manage(&serde_json::json!({"action": "chat_log_stats"}))
        .unwrap();
    assert_eq!(stats["retention_days"], 90);
    assert_eq!(stats["trace"]["enabled"], false);

    // 从未读到过有效设置即损坏：按安全值“录音关、永久（0）”显示
    let fresh = tempfile::tempdir().unwrap();
    std::fs::write(
        laser_runtime::settings_store::settings_path(fresh.path()),
        b"{corrupt",
    )
    .unwrap();
    let fresh_host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(fresh.path())).unwrap());
    let fresh_builtin = init(Some(fresh_host)).0.unwrap();
    let fresh_status = fresh_builtin.status();
    assert_eq!(fresh_status["process_trace_enabled"], false);
    assert_eq!(fresh_status["chat_log_retention_days"], 0);
}

#[test]
fn chat_log_stats_counts_labeled_turns_across_all_history_only_when_asked() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let trace_root = host.api_service.process_trace().unwrap().dir();
    // 三个不同日期、都远多于状态里的最近 30 条切片
    let mut expected_labeled = 0;
    for day in ["2026-10-01", "2026-10-02", "2026-10-03"] {
        let files = trace_root.join(day).join("voice-files");
        std::fs::create_dir_all(&files).unwrap();
        for turn in 0..40 {
            let stem = format!("120000000-{turn:06}-dev-t{turn}-user");
            std::fs::write(files.join(format!("{stem}.wav")), b"RIFF").unwrap();
            std::fs::write(
                files.join(format!("{stem}.label.json")),
                serde_json::json!({"reference_text": "正确文字"}).to_string(),
            )
            .unwrap();
            expected_labeled += 1;
        }
    }
    let files = trace_root.join("2026-10-03").join("voice-files");
    // 只有问题标记、没填正确文字：不算“已标注真值”，但算已标记问题
    std::fs::write(files.join("only-issue-t1-user.wav"), b"RIFF").unwrap();
    std::fs::write(
        files.join("only-issue-t1-user.label.json"),
        serde_json::json!({"issue": {"type": "wrong_word"}}).to_string(),
    )
    .unwrap();
    // 有正确文字但录音已不在：不算
    std::fs::write(
        files.join("orphan-t1-user.label.json"),
        serde_json::json!({"reference_text": "孤儿"}).to_string(),
    )
    .unwrap();
    // 损坏的标注文件当作没有
    std::fs::write(files.join("broken-t1-user.wav"), b"RIFF").unwrap();
    std::fs::write(files.join("broken-t1-user.label.json"), b"{not json").unwrap();

    let plain = builtin
        .asr_corpus_manage(&serde_json::json!({"action": "chat_log_stats"}))
        .unwrap();
    assert!(plain["labels"].is_null(), "不要就不遍历标注文件");
    let counted = builtin
        .asr_corpus_manage(&serde_json::json!({"action": "chat_log_stats", "labels": true}))
        .unwrap();
    assert_eq!(counted["labels"]["labeled"], expected_labeled);
    assert_eq!(counted["labels"]["issues"], 1);
}

#[test]
fn screen_pack_counts_as_installed_only_after_the_device_downloads_it() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let registry = DbRegistry {
        db: host.db.clone(),
        host: host.clone(),
        settings_file: builtin.settings_file(),
        chat_log_enabled: builtin.debug_trace_enabled.clone(),
        chat_log_epoch: builtin.chat_log_epoch.clone(),
    };
    // 推送后先“等下载”：握手读到的偏好里还没有画风标记，不会按全屏发画面
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        let entry = s.builtin_device_prefs.entry("dev-1".into()).or_default();
        entry.screen_pack_pending = Some("moss-screen-1:moss_hud".into());
        entry.screen_pack_pending_at = Some(1);
        entry.wake_target = Some("default".into());
        Ok(())
    })
    .unwrap();
    assert_eq!(
        registry.device_hardware_prefs("dev-1").unwrap().screen_pack,
        None
    );
    registry.assets_downloaded("someone-else");
    registry.assets_downloaded("dev-1");
    let prefs = moss_voice::settings::load(&builtin.settings_file()).builtin_device_prefs;
    let entry = &prefs["dev-1"];
    assert_eq!(entry.screen_pack.as_deref(), Some("moss-screen-1:moss_hud"));
    assert_eq!(entry.screen_pack_pending, None);
    assert_eq!(
        entry.wake_target.as_deref(),
        Some("default"),
        "一键刷入沿用上次的唤醒词"
    );
    assert!(
        !prefs.contains_key("someone-else"),
        "没推送过的设备不新增记录"
    );
    assert_eq!(
        registry
            .device_hardware_prefs("dev-1")
            .unwrap()
            .screen_pack
            .as_deref(),
        Some("moss-screen-1:moss_hud"),
        "下载完后重连握手按全屏画风显示"
    );
}

#[test]
fn n61_wake_word_settings_base_package_and_push_guards() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    let status = builtin.wakeword_status().unwrap();
    assert_eq!(
        status["word"]["text"], "你好 MOSS",
        "default suggestion is MOSS"
    );
    assert_eq!(status["word"]["command"], "ni hao mo si");
    assert!(status["base"].is_null() && status["devices"].as_array().unwrap().is_empty());

    let saved = builtin.wakeword_manage(&serde_json::json!({"action": "save", "text": " MOSS MOSS ", "command": "Mo Si  mo si", "threshold": 0.3})).unwrap();
    assert_eq!(
        saved["word"],
        serde_json::json!({"text": "MOSS MOSS", "command": "mo si mo si", "threshold": 0.3})
    );
    for bad in [
        serde_json::json!({"action": "save", "text": "MOSS", "command": "moss", "threshold": 0.2}),
        serde_json::json!({"action": "save", "text": "", "command": "mo si", "threshold": 0.2}),
        serde_json::json!({"action": "save", "text": "MOSS", "command": "mo si", "threshold": 2.0}),
        serde_json::json!({"action": "save", "text": "MOSS", "command": "mo si", "threshold": 0.2, "extra": 1}),
        serde_json::json!({"action": "push", "device_id": "dev", "target": "custom"}),
        serde_json::json!({"action": "push", "device_id": "dev", "target": "custom", "confirmed": false}),
        serde_json::json!({"action": "clear_base", "confirmed": false}),
        serde_json::json!({"action": "flash"}),
        // n70：screen_pack 只能是布尔值，且不能夹带别的字段
        serde_json::json!({"action": "push", "device_id": "dev", "target": "custom", "confirmed": true, "screen_pack": "yes"}),
        serde_json::json!({"action": "push", "device_id": "dev", "target": "custom", "confirmed": true, "screen_pack": true, "extra": 1}),
    ] {
        assert!(builtin.wakeword_manage(&bad).is_err(), "{bad}");
    }
    assert_eq!(
        builtin.wakeword_status().unwrap()["word"]["command"],
        "mo si mo si",
        "rejected saves change nothing"
    );
    let push = builtin.wakeword_manage(&serde_json::json!({"action": "push", "device_id": "never-allowed", "target": "custom", "confirmed": true}));
    assert_eq!(
        push.unwrap_err().code,
        "wakeword_device_invalid",
        "only allowed devices"
    );
    let push = builtin.wakeword_manage(&serde_json::json!({"action": "push", "device_id": "never-allowed", "target": "custom", "confirmed": true, "screen_pack": true}));
    assert_eq!(
        push.unwrap_err().code,
        "wakeword_device_invalid",
        "the full-screen pack follows the same per-device guard"
    );

    let base_path = temp.path().join("picked-assets.bin");
    let base = moss_voice_server::wake_assets::pack_assets(&[
        moss_voice_server::wake_assets::AssetEntry {
            name: "index.json".into(),
            data: br#"{"version":1,"text_font":"f.bin"}"#.to_vec(),
            width: 0,
            height: 0,
        },
        moss_voice_server::wake_assets::AssetEntry {
            name: "f.bin".into(),
            data: vec![1; 10],
            width: 0,
            height: 0,
        },
    ])
    .unwrap();
    std::fs::write(&base_path, &base).unwrap();
    assert_eq!(
        builtin.wakeword_import_base(&base_path).unwrap()["text_font"],
        "f.bin"
    );
    assert_eq!(builtin.wakeword_status().unwrap()["base"]["files"], 2);
    std::fs::write(&base_path, b"not a package").unwrap();
    assert!(builtin.wakeword_import_base(&base_path).is_err());
    assert_eq!(
        builtin.wakeword_status().unwrap()["base"]["files"],
        2,
        "a bad import keeps the old base"
    );
    builtin
        .wakeword_manage(&serde_json::json!({"action": "clear_base", "confirmed": true}))
        .unwrap();
    assert!(builtin.wakeword_status().unwrap()["base"].is_null());
}

/// n110：完整过程记录打开时，服务启动写一步“启动了什么”（端口、对话模型、每类本地模型选了什么 / 装没装 /
/// 加载上没有），停止时写一步；本地模型程序的启动、输出与意外退出由观察者写进“语音·本地模型程序”。
#[test]
fn service_start_and_stop_are_traced_with_every_local_model_kind() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let port = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    {
        let db = host.db.lock().unwrap();
        db.set_secret("voice.llm.main", "sk-test-llm", 1.0).unwrap();
        db.set_secret("voice.asr.main", "sk-test-asr", 1.0).unwrap();
        db.set_secret("voice.tts.main", "sk-test-tts", 1.0).unwrap();
    }
    let cloud = |url: &str, model: &str| BuiltinProvider {
        kind: ProviderKind::Openai,
        url: url.into(),
        model: model.into(),
        voice: "alloy".into(),
        prompt_text: String::new(),
        speed: 1.0,
    };
    let mut voice_settings = moss_voice::VoiceSettings {
        builtin_ws_port: port(),
        builtin_http_port: port(),
        ..Default::default()
    };
    voice_settings.builtin_models = BuiltinModels {
        llm: Some(cloud("https://llm.example.test/v1", "gpt-test")),
        asr: Some(cloud(
            "https://asr.example.test/v1/audio/transcriptions",
            "whisper-1",
        )),
        tts: Some(cloud("https://tts.example.test/v1/audio/speech", "tts-1")),
        ..BuiltinModels::default()
    };
    // 选了本地判停但这台电脑没装：如实写“选了但没安装”
    voice_settings.builtin_local.vad = true;
    voice_settings.builtin_local.vad_model = "silero_vad_v6".into();
    moss_voice::settings::save(&temp.path().join("settings.json"), &voice_settings).unwrap();
    laser_runtime::settings_store::update(
        &laser_runtime::settings_store::settings_path(temp.path()),
        |map| {
            map.insert(
                laser_runtime::process_trace::SETTING_KEY.into(),
                serde_json::json!(true),
            );
            Ok(())
        },
    )
    .unwrap();

    let builtin = init(Some(host.clone())).0.unwrap();
    builtin.start().unwrap();
    builtin.stop();
    let trace = host.api_service.process_trace().unwrap().clone();
    trace.flush();
    let mut lines = Vec::new();
    for day in std::fs::read_dir(trace.dir()).unwrap().flatten() {
        let text = std::fs::read_to_string(
            day.path()
                .join(laser_runtime::process_trace::TIMELINE_JSONL),
        )
        .unwrap_or_default();
        lines.extend(
            text.lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok()),
        );
    }
    let start = lines
        .iter()
        .find(|line| line["kind"] == "service_start")
        .expect("服务启动写进记录");
    assert_eq!(start["flow"], "语音·服务");
    assert_eq!(start["mode"], "chat");
    assert_eq!(
        start["ws_port"].as_u64(),
        Some(u64::from(voice_settings.builtin_ws_port))
    );
    let kinds: Vec<&str> = start["local_models"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["kind"].as_str())
        .collect();
    assert_eq!(kinds, vec!["判停", "命令词抗噪", "识别", "合成"]);
    let vad = &start["local_models"][0];
    assert_eq!(vad["model_id"], "silero_vad_v6");
    assert_eq!(vad["installed"], false);
    assert_eq!(vad["loaded"], false);
    assert_eq!(vad["status"], "选了但没安装，这次没用上");
    let step = start["step"].as_str().unwrap();
    assert!(
        step.starts_with("内置语音服务启动：设备连接端口 "),
        "{step}"
    );
    assert!(step.contains("LLM:gpt-test"), "{step}");
    assert!(step.contains("判停 "), "{step}");
    assert!(
        !start.to_string().contains("sk-test"),
        "记录里不出现密钥：{start}"
    );
    // 命令词没开：写“未开启”，不冒充云端（n110 复审 7）
    assert_eq!(start["local_models"][1]["status"], "未开启");
    assert_eq!(start["local_models"][2]["status"], "未开启（用云端）");
    assert_eq!(start["local_models"][3]["status"], "未开启（用云端）");
    let stop = lines
        .iter()
        .find(|line| line["kind"] == "service_stop")
        .expect("服务停止写进记录");
    assert!(stop["seq"].as_u64() > start["seq"].as_u64());
    // 纯云端：没有本地模型程序，不说“结束了本地模型程序”；手动停止不是重启
    assert_eq!(stop["step"], "内置语音服务停止");
    assert_eq!(stop["restarting"], false);
    assert_eq!(stop["ended"], serde_json::json!([]));
}

/// 本地模型程序的输出与意外退出写进“语音·本地模型程序”，写之前去掉疑似密钥；记录关着时什么都不写。
#[test]
fn helper_observer_traces_output_and_exit_with_secrets_scrubbed() {
    use moss_voice_providers::local::HelperObserver;
    let temp = tempfile::tempdir().unwrap();
    // 2026-12-04（n213）起默认开启：用户显式关闭才不写
    laser_runtime::settings_store::update(
        &laser_runtime::settings_store::settings_path(temp.path()),
        |map| {
            map.insert(
                laser_runtime::process_trace::SETTING_KEY.into(),
                serde_json::json!(false),
            );
            Ok(())
        },
    )
    .unwrap();
    let trace = laser_runtime::ProcessTrace::new(temp.path());
    let observer = TraceHelperObserver::new(trace.clone());
    observer.stderr_line("本地模型程序", "关着时不写");
    trace.flush();
    assert!(!trace.dir().exists(), "开关关着不建记录目录");
    laser_runtime::settings_store::update(
        &laser_runtime::settings_store::settings_path(temp.path()),
        |map| {
            map.insert(
                laser_runtime::process_trace::SETTING_KEY.into(),
                serde_json::json!(true),
            );
            Ok(())
        },
    )
    .unwrap();
    // 开关每 2 秒最多读一次设置文件：换一个新记录器，免得测试干等缓存过期
    let trace = laser_runtime::ProcessTrace::new(temp.path());
    let observer = TraceHelperObserver::new(trace.clone());
    observer.started("本地模型程序", Some(42));
    observer.stderr_line(
        "本地模型程序",
        "onnxruntime warning token=sk-abcdefghijklmnopqrstuv",
    );
    // Qwen3-ASR 重复的说明性热词建议同进程只记首条；真正的报错继续每次都记；重启后重新记首条
    let advisory = "offline-recognizer-qwen3-asr-impl.cc:Qwen3LogMaxTotalLenSuggestions:66 The max_total_len (512) caps prompt + audio KV";
    observer.stderr_line("本地模型程序", advisory);
    observer.stderr_line("本地模型程序", advisory);
    observer.stderr_line("本地模型程序", "real decoder error");
    observer.stderr_line("本地模型程序", "real decoder error");
    observer.started("本地模型程序", Some(43));
    observer.stderr_line("本地模型程序", advisory);
    observer.exited("声纹程序", "意外退出（退出码 3）");
    trace.flush();
    let day = std::fs::read_dir(trace.dir())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let text =
        std::fs::read_to_string(day.join(laser_runtime::process_trace::TIMELINE_JSONL)).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let kinds: Vec<&str> = lines.iter().filter_map(|l| l["kind"].as_str()).collect();
    assert_eq!(
        kinds,
        vec![
            "helper_start",
            "helper_stderr",
            "helper_stderr",
            "helper_stderr",
            "helper_stderr",
            "helper_start",
            "helper_stderr",
            "helper_exit",
        ]
    );
    assert!(lines.iter().all(|l| l["flow"] == "语音·本地模型程序"));
    assert!(!text.contains("sk-abcdefghijklmnopqrstuv"), "{text}");
    assert!(
        lines[1]["step"]
            .as_str()
            .unwrap()
            .starts_with("本地模型程序输出：onnxruntime warning")
    );
    assert_eq!(
        lines
            .iter()
            .filter(|l| l["line"]
                .as_str()
                .is_some_and(|s| s.contains("Qwen3LogMaxTotalLenSuggestions")))
            .count(),
        2,
        "首次启动记 1 次、重启后记 1 次，同进程重复项应去重"
    );
    assert_eq!(
        lines
            .iter()
            .filter(|l| l["line"].as_str() == Some("real decoder error"))
            .count(),
        2,
        "非说明性报错绝不去重"
    );
    assert_eq!(lines[7]["step"], "声纹程序停了：意外退出（退出码 3）");
}

#[test]
fn auto_allow_devices_and_tokenless_grace_period_for_bound_allowed_device() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    assert!(!builtin.settings().builtin_local.auto_allow_devices);

    let registry = DbRegistry {
        db: host.db.clone(),
        host: host.clone(),
        settings_file: builtin.settings_file(),
        chat_log_enabled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        chat_log_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
    };

    // 1. 默认关闭自动允许：新设备首次连入为 Pending，不允许无 token 建会话
    let visit_a = DeviceVisit {
        device_id: "aa:bb:cc:00:00:01".into(),
        client_id: "client-uuid-a".into(),
        model: "lichuang-dev".into(),
        firmware_version: "2.2.0".into(),
        ip: "192.0.2.10".into(),
    };
    assert_eq!(registry.seen(&visit_a).unwrap(), DeviceStatus::Pending);
    assert!(!registry.allow_tokenless_session("aa:bb:cc:00:00:01", "client-uuid-a"));

    // 2. 允许后、OTA 快照写入前：放行；冒用或空 Client-Id 仍拒绝
    builtin
        .set_device_status("aa:bb:cc:00:00:01", "allowed")
        .unwrap();
    assert!(registry.allow_tokenless_session("aa:bb:cc:00:00:01", "client-uuid-a"));
    assert!(!registry.allow_tokenless_session("aa:bb:cc:00:00:01", "spoofed-client"));
    assert!(!registry.allow_tokenless_session("aa:bb:cc:00:00:01", ""));

    // 3. 设备重启完成已绑定 OTA（写入 SNAPSHOT_INFO 快照并获签 token）后：宽限期自动关闭，无 token 拒绝
    registry.device_snapshot(
        "aa:bb:cc:00:00:01",
        moss_voice_server::SNAPSHOT_INFO,
        r#"{"application":{"version":"2.2.0"}}"#,
    );
    assert!(
        !registry.allow_tokenless_session("aa:bb:cc:00:00:01", "client-uuid-a"),
        "已完成绑定 OTA 的设备须携带有效 token，不能继续免 token 直连"
    );

    // 4. 撤销后再重新允许：宽限期重新打开，直到下一次绑定 OTA
    std::thread::sleep(std::time::Duration::from_millis(2));
    builtin
        .set_device_status("aa:bb:cc:00:00:01", "revoked")
        .unwrap();
    assert!(!registry.allow_tokenless_session("aa:bb:cc:00:00:01", "client-uuid-a"));
    builtin
        .set_device_status("aa:bb:cc:00:00:01", "allowed")
        .unwrap();
    assert!(
        registry.allow_tokenless_session("aa:bb:cc:00:00:01", "client-uuid-a"),
        "撤销后再允许应重新打开免 token 宽限期"
    );
    // 在线无 token 会话自动刷新 self.get_system_info 走 SNAPSHOT_INFO_LIVE：只更新 info_json，绝不关闭宽限期
    registry.device_snapshot(
        "aa:bb:cc:00:00:01",
        moss_voice_server::SNAPSHOT_INFO_LIVE,
        r#"{"minimum_free_heap_size":91234}"#,
    );
    assert!(
        registry.allow_tokenless_session("aa:bb:cc:00:00:01", "client-uuid-a"),
        "在线 MCP 刷新设备信息快照不得误关免重启宽限期"
    );
    registry.device_snapshot(
        "aa:bb:cc:00:00:01",
        moss_voice_server::SNAPSHOT_INFO,
        r#"{"application":{"version":"2.2.1"}}"#,
    );
    assert!(
        !registry.allow_tokenless_session("aa:bb:cc:00:00:01", "client-uuid-a"),
        "重新允许后一旦完成下次 OTA，宽限期再次关闭"
    );

    // 5. decided_at 超过 7 天（即使从未写过 SNAPSHOT_INFO）：拒绝无 token 连接
    let visit_expired = DeviceVisit {
        device_id: "aa:bb:cc:00:00:09".into(),
        client_id: "client-uuid-expired".into(),
        model: "lichuang-dev".into(),
        firmware_version: "2.2.0".into(),
        ip: "192.0.2.19".into(),
    };
    assert_eq!(
        registry.seen(&visit_expired).unwrap(),
        DeviceStatus::Pending
    );
    host.db
        .lock()
        .unwrap()
        .set_voice_device_status(
            "aa:bb:cc:00:00:09",
            laser_runtime::VOICE_DEVICE_ALLOWED,
            now() - TOKENLESS_GRACE_SECS - 1.0,
        )
        .unwrap();
    assert!(
        !registry.allow_tokenless_session("aa:bb:cc:00:00:09", "client-uuid-expired"),
        "decided_at 超过 7 天宽限期后须拒绝无 token 连接"
    );

    // 6. 开启 auto_allow_devices 后：不批量放行已在排队的存量 Pending 设备（仍需逐台允许），
    //    仅对之后新连入的陌生设备自动设为 Allowed，且已手动 Revoked 的设备仍保持 Revoked
    builtin
        .set_device_status("aa:bb:cc:00:00:01", "revoked")
        .unwrap();
    let visit_b = DeviceVisit {
        device_id: "aa:bb:cc:00:00:02".into(),
        client_id: "client-uuid-b".into(),
        model: "lichuang-dev".into(),
        firmware_version: "2.2.0".into(),
        ip: "192.0.2.11".into(),
    };
    assert_eq!(registry.seen(&visit_b).unwrap(), DeviceStatus::Pending);

    let saved = builtin
        .local_save(&serde_json::json!({"auto_allow_devices": true}))
        .unwrap();
    assert_eq!(saved["local"]["settings"]["auto_allow_devices"], true);
    assert_eq!(saved["restarted"], false, "自动允许开关热生效，不重启服务");
    assert!(
        !registry.allow_tokenless_session("aa:bb:cc:00:00:02", "client-uuid-b"),
        "开启自动允许时不得批量放行已在排队的存量 Pending 设备"
    );
    assert_eq!(
        registry.seen(&visit_b).unwrap(),
        DeviceStatus::Pending,
        "存量 Pending 设备重连时仍保持 Pending，需由用户逐台确认"
    );

    let visit_c = DeviceVisit {
        device_id: "aa:bb:cc:00:00:03".into(),
        client_id: "client-uuid-c".into(),
        model: "box-3".into(),
        firmware_version: "2.2.0".into(),
        ip: "192.0.2.12".into(),
    };
    assert_eq!(
        registry.seen(&visit_c).unwrap(),
        DeviceStatus::Allowed,
        "开启自动允许后新连入设备直接记为 Allowed"
    );
    assert_eq!(
        registry.seen(&visit_a).unwrap(),
        DeviceStatus::Revoked,
        "已被手动撤销的设备不因自动允许开关而放行"
    );
}

#[test]
fn remove_device_clears_records_prefs_approvals_deliveries_rejects_revoked_and_reenters_pending() {
    use laser_contracts::{ApprovalKind, ApprovalRecord, ApprovalSource, ApprovalStatus};

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let registry = DbRegistry {
        db: host.db.clone(),
        host: host.clone(),
        settings_file: builtin.settings_file(),
        chat_log_enabled: builtin.debug_trace_enabled.clone(),
        chat_log_epoch: builtin.chat_log_epoch.clone(),
    };

    let visit_allowed = DeviceVisit {
        device_id: "aa:bb:cc:00:01:01".into(),
        client_id: "client-allowed-1".into(),
        model: "lichuang-dev".into(),
        firmware_version: "2.2.0".into(),
        ip: "192.0.2.21".into(),
    };
    let visit_pending = DeviceVisit {
        device_id: "aa:bb:cc:00:01:02".into(),
        client_id: "client-pending-2".into(),
        model: "box-3".into(),
        firmware_version: "2.2.0".into(),
        ip: "192.0.2.22".into(),
    };
    let visit_revoked = DeviceVisit {
        device_id: "aa:bb:cc:00:01:03".into(),
        client_id: "client-revoked-3".into(),
        model: "lichuang-dev".into(),
        firmware_version: "2.1.0".into(),
        ip: "192.0.2.23".into(),
    };
    let visit_keep = DeviceVisit {
        device_id: "aa:bb:cc:00:01:04".into(),
        client_id: "client-keep-4".into(),
        model: "lichuang-dev".into(),
        firmware_version: "2.2.0".into(),
        ip: "192.0.2.24".into(),
    };
    for v in [&visit_allowed, &visit_pending, &visit_revoked, &visit_keep] {
        assert_eq!(registry.seen(v).unwrap(), DeviceStatus::Pending);
    }
    builtin
        .set_device_status(&visit_allowed.device_id, "allowed")
        .unwrap();
    builtin
        .set_device_status(&visit_revoked.device_id, "revoked")
        .unwrap();
    builtin
        .set_device_status(&visit_keep.device_id, "allowed")
        .unwrap();

    // 写入四类快照、在线会话租约、有效设备 HMAC token、快捷控制偏好（含唤醒词/画风待下载标记）、
    // 待推送固件记录、未处理语音审批，以及不应被删除的对话记录与设备记忆摘要
    for (kind, payload) in [
        (
            moss_voice_server::SNAPSHOT_INFO,
            r#"{"application":{"version":"2.2.0"}}"#,
        ),
        (
            moss_voice_server::SNAPSHOT_HELLO,
            r#"{"protocol_version":1,"mcp":true}"#,
        ),
        (
            moss_voice_server::SNAPSHOT_STATUS,
            r#"{"audio_speaker":{"volume":55}}"#,
        ),
        (moss_voice_server::SNAPSHOT_LISTEN, r#"{"mode":"realtime"}"#),
    ] {
        registry.device_snapshot(&visit_allowed.device_id, kind, payload);
    }
    let live_lease = registry
        .open_session(
            &visit_allowed.device_id,
            &visit_allowed.client_id,
            "sess-live-1",
        )
        .unwrap();
    let keep_lease = registry
        .open_session(&visit_keep.device_id, &visit_keep.client_id, "sess-keep-4")
        .unwrap();
    let secret = registry.token_secret().unwrap();
    let signer = moss_xiaozhi_proto::TokenSigner::new(secret);
    let issued_at = (now() as u64).max(1);
    let old_valid_token = signer.issue(
        &visit_allowed.client_id,
        &visit_allowed.device_id,
        issued_at,
    );
    assert!(signer.verify(
        &old_valid_token,
        &visit_allowed.client_id,
        &visit_allowed.device_id,
        issued_at + 10,
    ));

    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        let p1 = s
            .builtin_device_prefs
            .entry(visit_allowed.device_id.clone())
            .or_default();
        p1.volume = Some(35);
        p1.brightness = Some(70);
        p1.theme = Some("dark".into());
        p1.talk_mode = Some("press_to_talk".into());
        p1.wake_target = Some("default".into());
        p1.screen_pack_pending = Some("moss-screen-2:moss_hud".into());
        p1.screen_pack_pending_at = Some(1_790_000_000);
        let p4 = s
            .builtin_device_prefs
            .entry(visit_keep.device_id.clone())
            .or_default();
        p4.volume = Some(80);
        Ok(())
    })
    .unwrap();

    let make_approval = |id: &str, dev_id: &str, status: ApprovalStatus| ApprovalRecord {
        approval_id: id.into(),
        status,
        kind: ApprovalKind::WorkflowConfirmSend,
        target_record: "wf-test".into(),
        digest: "sha256:test".into(),
        summary: "测试语音审批".into(),
        source: ApprovalSource::Voice,
        session_id: Some(dev_id.into()),
        request_id: None,
        connection: None,
        created_at: 1000.0,
        decided_at: None,
        expires_at: 2000.0,
        updated_at: 1000.0,
        outcome: None,
        request: None,
    };
    {
        let db = host.db.lock().unwrap();
        db.insert_approval(&make_approval(
            "appr-pending-1",
            &visit_allowed.device_id,
            ApprovalStatus::Pending,
        ))
        .unwrap();
        db.insert_approval(&make_approval(
            "appr-approved-1",
            &visit_allowed.device_id,
            ApprovalStatus::Approved,
        ))
        .unwrap();
        db.insert_approval(&make_approval(
            "appr-keep-4",
            &visit_keep.device_id,
            ApprovalStatus::Pending,
        ))
        .unwrap();

        let sha_a = "a".repeat(64);
        let sha_b = "b".repeat(64);
        db.add_firmware_artifact(&sha_a, "2.3.0", "", 1024, 1000.0)
            .unwrap();
        db.add_firmware_artifact(&sha_b, "2.3.1", "", 1024, 1000.0)
            .unwrap();
        db.create_firmware_offer(
            "deliv-inflight-1",
            &visit_allowed.device_id,
            &sha_a,
            "2.3.0",
            &"2".repeat(32),
            9_999_999_999.0,
            1000.0,
        )
        .unwrap();
        assert!(
            db.update_firmware_download_if_revision("deliv-inflight-1", 0, "downloading", 1000.5)
                .unwrap()
        );
        db.create_firmware_offer(
            "deliv-pending-1",
            &visit_allowed.device_id,
            &sha_b,
            "2.3.1",
            &"1".repeat(32),
            9_999_999_999.0,
            1001.0,
        )
        .unwrap();
        db.create_firmware_offer(
            "deliv-keep-4",
            &visit_keep.device_id,
            &sha_a,
            "2.3.0",
            &"4".repeat(32),
            9_999_999_999.0,
            1001.0,
        )
        .unwrap();

        db.ensure_voice_memory(&visit_allowed.device_id, 1000.0)
            .unwrap();
        db.update_voice_memory_if_revision(&visit_allowed.device_id, 0, "偏好 3mm 椴木", 1001.0)
            .unwrap();
        db.append_voice_chat_log(&laser_runtime::VoiceChatLogRecord {
            id: 0,
            at_ms: 1_790_000_000_000,
            device_id: visit_allowed.device_id.clone(),
            session_id: "sess-live-1".into(),
            turn: 1,
            raw_asr: "你好".into(),
            corrected_asr: "你好".into(),
            reply: "我在".into(),
            spoken: "我在".into(),
            tools_json: "[]".into(),
            outcome: "done".into(),
            truncated: false,
            tools_dropped: 0,
            simulated: false,
            bench_window: false,
            voice_to_voice_ms: None,
            audio_expected: None,
        })
        .unwrap();
    }

    // 1. 移除 allowed 设备成功：会话断开、审批过期、设备行与快照删除、偏好与待推送固件清理、对话记录与记忆保留
    let after_allowed = builtin.remove_device(&visit_allowed.device_id).unwrap();
    assert!(
        !live_lease.load(std::sync::atomic::Ordering::Acquire),
        "移除设备须立即断开其在线会话租约"
    );
    assert!(
        !host
            .api_service
            .voice_session_allowed(&visit_allowed.device_id, "sess-live-1")
    );
    assert!(
        keep_lease.load(std::sync::atomic::Ordering::Acquire),
        "其他设备的在线会话不受影响"
    );
    assert!(
        !after_allowed["devices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["device_id"] == visit_allowed.device_id)
    );
    let prefs_after = moss_voice::settings::load(&builtin.settings_file()).builtin_device_prefs;
    assert!(
        !prefs_after.contains_key(&visit_allowed.device_id),
        "移除后须删掉该设备的快捷控制与唤醒词/画风待推送偏好"
    );
    assert_eq!(prefs_after[&visit_keep.device_id].volume, Some(80));
    {
        let db = host.db.lock().unwrap();
        assert!(
            db.voice_device(&visit_allowed.device_id).unwrap().is_none(),
            "voice_devices 记录及同行快照须已删除"
        );
        assert_eq!(
            db.get_approval("appr-pending-1").unwrap().unwrap().status,
            ApprovalStatus::Expired
        );
        assert_eq!(
            db.get_approval("appr-approved-1").unwrap().unwrap().status,
            ApprovalStatus::Expired
        );
        assert_eq!(
            db.get_approval("appr-keep-4").unwrap().unwrap().status,
            ApprovalStatus::Pending
        );
        let deliveries = db.list_firmware_deliveries().unwrap();
        assert!(
            !deliveries
                .iter()
                .any(|d| d.delivery_id == "deliv-pending-1"),
            "仅针对该设备的待推送固件记录须已删除"
        );
        assert!(
            deliveries.iter().any(|d| d.delivery_id == "deliv-keep-4"),
            "其他设备的待推送固件记录须保留"
        );
        assert!(
            db.firmware_offer_by_token(&"2".repeat(32), 1002.0)
                .unwrap()
                .is_none(),
            "该设备未上报的下载中固件令牌须同步作废"
        );
        assert_eq!(
            db.voice_memory(&visit_allowed.device_id)
                .unwrap()
                .unwrap()
                .summary,
            "偏好 3mm 椴木",
            "设备记忆等用户数据不删除"
        );
        assert_eq!(
            db.list_voice_chat_logs(10).unwrap().len(),
            1,
            "对话记录不删除"
        );
    }

    // 2. 移除后设备持有的旧有效 HMAC token 不能建立会话
    assert!(
        registry
            .open_session(
                &visit_allowed.device_id,
                &visit_allowed.client_id,
                "sess-replay-1"
            )
            .is_err(),
        "设备记录被移除后，即使旧 HMAC token 签名未过期也不能建立会话"
    );
    assert_eq!(
        registry
            .authorize_http(&visit_allowed.device_id, &visit_allowed.client_id)
            .unwrap(),
        None
    );

    // 3. 移除 pending 设备同样成功
    builtin.remove_device(&visit_pending.device_id).unwrap();
    assert!(
        host.db
            .lock()
            .unwrap()
            .voice_device(&visit_pending.device_id)
            .unwrap()
            .is_none()
    );

    // 4. 移除 revoked 设备被后端 409 拒绝，记录保持 revoked 不变（防止删记录绕过撤销）
    let err = builtin.remove_device(&visit_revoked.device_id).unwrap_err();
    assert_eq!(err.status, 409);
    assert_eq!(err.code, "voice_device_revoked");
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .voice_device(&visit_revoked.device_id)
            .unwrap()
            .unwrap()
            .status,
        laser_runtime::VOICE_DEVICE_REVOKED
    );

    // 不存在的设备返回 404 voice_device_not_found
    let not_found = builtin.remove_device("aa:bb:cc:99:99:99").unwrap_err();
    assert_eq!(not_found.status, 404);
    assert_eq!(not_found.code, "voice_device_not_found");

    // 5. 移除后的设备再次来访：关闭自动允许时重新登记为 Pending（旧有效 token 仍建不了会话）；开启自动允许时直接放行为 Allowed
    assert_eq!(
        registry.seen(&visit_allowed).unwrap(),
        DeviceStatus::Pending,
        "移除后再来访视为新设备，重新进入 Pending"
    );
    assert!(
        registry
            .open_session(
                &visit_allowed.device_id,
                &visit_allowed.client_id,
                "sess-replay-2"
            )
            .is_err(),
        "重新进入 Pending 后未允许前，旧 token 依然不能建立会话"
    );
    builtin
        .local_save(&serde_json::json!({"auto_allow_devices": true}))
        .unwrap();
    assert_eq!(
        registry.seen(&visit_pending).unwrap(),
        DeviceStatus::Allowed,
        "已开启自动允许时，移除后的设备再次连入按新设备直接放行"
    );
}

#[test]
fn debug_text_inject_switch_creates_0600_token_hot_applies_and_revokes_on_disable_or_expiry() {
    let temp = tempfile::tempdir().unwrap();
    let host = std::sync::Arc::new(
        laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
    );
    let builtin = init(Some(host)).0.unwrap();

    // 1. 默认关闭，且直接注入返回 403 debug_inject_disabled
    let initial = builtin.status();
    assert_eq!(initial["debug_inject"]["enabled"], false);
    assert_eq!(
        initial["local"]["settings"]["debug_text_inject_enabled"],
        false
    );
    let err = builtin
        .device_request(
            "aa:bb:cc:11:22:33",
            "inject_text",
            Some(&serde_json::json!({"text": "激光机现在什么状态"})),
        )
        .unwrap_err();
    assert_eq!(err.status, 403);
    assert_eq!(err.code, "debug_inject_disabled");

    // 2. 开启开关：热生效不重启，生成 0600 令牌文件与无密钥元数据，status() 绝不泄露令牌原文
    let enabled = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    assert_eq!(enabled["hot_applied"], true);
    assert_eq!(enabled["restarted"], false);
    assert_eq!(enabled["debug_inject"]["enabled"], true);
    assert_eq!(
        enabled["debug_inject"]["token_file_rel"],
        "debug/voice-debug.token"
    );
    let token_path = temp.path().join("debug/voice-debug.token");
    let meta_path = temp.path().join("debug/voice-debug.json");
    assert!(token_path.is_file(), "开启后必须生成令牌文件");
    assert!(meta_path.is_file(), "开启后必须生成元数据文件");
    let token = std::fs::read_to_string(&token_path).unwrap();
    let token = token.trim().to_owned();
    assert!(token.len() >= 64);
    let meta_text = std::fs::read_to_string(&meta_path).unwrap();
    assert!(!meta_text.contains(&token), "元数据文件绝不能包含令牌原文");
    let status_text = serde_json::to_string(&enabled).unwrap();
    assert!(
        !status_text.contains(&token),
        "status 响应绝不能泄露令牌原文"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&token_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "令牌文件权限必须为 0600");
    }

    // 3. 关闭开关：立即作废并删除令牌与元数据文件
    let disabled = builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
        .unwrap();
    assert_eq!(disabled["hot_applied"], true);
    assert_eq!(disabled["debug_inject"]["enabled"], false);
    assert!(!token_path.exists(), "关闭开关后必须删除令牌文件");
    assert!(!meta_path.exists(), "关闭开关后必须删除元数据文件");

    // 4. 开启满 24 小时后自动作废并清理文件，再次注入被拒绝
    builtin
        .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
        .unwrap();
    assert!(token_path.is_file());
    builtin.expire_debug_inject_for_test();
    let after_expire = builtin.status();
    assert_eq!(after_expire["debug_inject"]["enabled"], false);
    assert!(!token_path.exists(), "过期后应立即清理令牌文件");
    let err2 = builtin
        .device_request(
            "aa:bb:cc:11:22:33",
            "inject_text",
            Some(&serde_json::json!({"text": "测试"})),
        )
        .unwrap_err();
    assert_eq!(err2.status, 403);
    assert_eq!(err2.code, "debug_inject_disabled");
}

#[test]
fn bench_recordings_validates_quality_stores_per_speaker_excludes_diagnostics_and_requires_confirm_to_clear()
 {
    use base64::Engine as _;

    let temp = tempfile::tempdir().unwrap();
    let host = std::sync::Arc::new(
        laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
    );
    let builtin = init(Some(host)).0.unwrap();

    let make_wav_b64 = |sample_rate: u32, duration_ms: u64, amplitude: f32| -> String {
        let count = ((u64::from(sample_rate) * duration_ms) / 1000) as usize;
        let samples: Vec<i16> = (0..count)
            .map(|i| {
                let phase = 2.0 * std::f32::consts::PI * 440.0 * (i as f32) / (sample_rate as f32);
                (phase.sin() * amplitude * 32767.0)
                    .round()
                    .clamp(-32768.0, 32767.0) as i16
            })
            .collect();
        let wav = moss_voice_providers::wav::encode_wav(&samples, sample_rate);
        format!(
            "data:audio/wav;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&wav)
        )
    };

    // 1. 初始列表包含默认语料且无录音
    let initial = builtin
        .bench_recordings_manage(&serde_json::json!({"action": "list"}))
        .unwrap();
    assert_eq!(initial["recordings_dir_rel"], "voice-bench/recordings");
    assert_eq!(initial["total_recordings"], 0);
    assert!(initial["corpus_count"].as_u64().unwrap() >= 12);

    // 2. 质量校验：过短(<0.5s)、过长(>15s)、过轻、削顶、路径穿越均必须拒绝
    let too_short = builtin
        .bench_recordings_manage(&serde_json::json!({
            "action": "save",
            "speaker": "我",
            "corpus_id": "status_fast_read",
            "audio_wav_base64": make_wav_b64(16_000, 200, 0.35),
        }))
        .unwrap_err();
    assert_eq!(too_short.code, "bench_recording_quality_failed");

    let too_quiet = builtin
        .bench_recordings_manage(&serde_json::json!({
            "action": "save",
            "speaker": "我",
            "corpus_id": "status_fast_read",
            "audio_wav_base64": make_wav_b64(16_000, 1200, 0.002),
        }))
        .unwrap_err();
    assert_eq!(too_quiet.code, "bench_recording_quality_failed");

    let clipped_samples: Vec<i16> = vec![32767; 16_000];
    let clipped_b64 = base64::engine::general_purpose::STANDARD.encode(
        moss_voice_providers::wav::encode_wav(&clipped_samples, 16_000),
    );
    let clipped = builtin
        .bench_recordings_manage(&serde_json::json!({
            "action": "save",
            "speaker": "我",
            "corpus_id": "status_fast_read",
            "audio_wav_base64": clipped_b64,
        }))
        .unwrap_err();
    assert_eq!(clipped.code, "bench_recording_quality_failed");

    let bad_speaker = builtin
        .bench_recordings_manage(&serde_json::json!({
            "action": "save",
            "speaker": "../escape",
            "corpus_id": "status_fast_read",
            "audio_wav_base64": make_wav_b64(48_000, 1500, 0.4),
        }))
        .unwrap_err();
    assert_eq!(bad_speaker.code, "bench_recordings_invalid");

    // 3. 合法录音（48 kHz 自动重采样至 16 kHz）落盘到 <runtime>/voice-bench/recordings/<speaker>/<corpus-id>.{wav,json}
    let speaker_canary = "说话人CANARY_家人A";
    let saved = builtin
        .bench_recordings_manage(&serde_json::json!({
            "action": "save",
            "speaker": speaker_canary,
            "corpus_id": "status_fast_read",
            "audio_wav_base64": make_wav_b64(48_000, 1500, 0.4),
        }))
        .unwrap();
    assert_eq!(saved["total_recordings"], 1);
    assert_eq!(saved["saved"]["sample_rate"], 16_000);
    assert_eq!(saved["saved"]["speaker"], speaker_canary);
    let wav_path = temp
        .path()
        .join("voice-bench")
        .join("recordings")
        .join(speaker_canary)
        .join("status_fast_read.wav");
    let json_path = temp
        .path()
        .join("voice-bench")
        .join("recordings")
        .join(speaker_canary)
        .join("status_fast_read.json");
    assert!(wav_path.is_file(), "应写入 16 kHz WAV 文件");
    assert!(json_path.is_file(), "应写入元数据 JSON 文件");
    let decoded =
        moss_voice_providers::wav::decode_wav(&std::fs::read(&wav_path).unwrap()).unwrap();
    assert_eq!(decoded.sample_rate, 16_000);

    // 读取试听音频 Data URL（不暴露绝对路径）
    let audio = builtin
        .bench_recordings_manage(&serde_json::json!({
            "action": "audio",
            "speaker": speaker_canary,
            "corpus_id": "status_fast_read",
        }))
        .unwrap();
    assert!(
        audio["audio_data_url"]
            .as_str()
            .is_some_and(|u| u.starts_with("data:audio/wav;base64,"))
    );
    let audio_json = serde_json::to_string(&audio).unwrap();
    assert!(!audio_json.contains(&temp.path().to_string_lossy().to_string()));

    // 4. 诊断包绝不能包含测试录音内容、说话人标签或目录路径
    let bundle = builtin.diagnostics_bundle();
    let bundle_json = serde_json::to_string(&bundle).unwrap();
    assert!(
        !bundle_json.contains(speaker_canary),
        "诊断包绝不能包含测试录音说话人标签"
    );
    assert!(
        !bundle_json.contains("voice-bench/recordings"),
        "诊断包绝不能包含测试录音路径"
    );
    assert!(
        bundle["excluded"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v == "本机整体测试真人录音与元数据")),
        "诊断包 excluded 应显式注明排除本机测试真人录音"
    );

    // 5. 清空必须显式 confirmed: true，确认后删除全部录音
    let clear_unconfirmed = builtin
        .bench_recordings_manage(&serde_json::json!({"action": "clear"}))
        .unwrap_err();
    assert_eq!(clear_unconfirmed.code, "confirmation_required");

    let cleared = builtin
        .bench_recordings_manage(&serde_json::json!({"action": "clear", "confirmed": true}))
        .unwrap();
    assert_eq!(cleared["deleted_count"], 1);
    assert_eq!(cleared["total_recordings"], 0);
    assert!(!wav_path.exists());
}

/// n146 唤醒词条目与动态唤醒词：
/// 1. `e2e-corpus.json` 含 `wake_word`（`purpose: "wake"`），不计入 13 句标准语料覆盖率；
/// 2. 唤醒词文本动态跟随 MOSS 当前生效唤醒词（默认“你好小智”，推送自定义后跟随自定义唤醒词）。
#[test]
fn bench_recordings_wake_item_follows_effective_wake_word_and_excludes_from_standard_count() {
    use base64::Engine as _;

    let temp = tempfile::tempdir().unwrap();
    let host = std::sync::Arc::new(
        laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
    );
    let builtin = init(Some(host)).0.unwrap();

    let samples: Vec<i16> = (0..16_000)
        .map(|i| {
            let phase = 2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 16_000.0;
            (phase.sin() * 0.4 * 32767.0).round() as i16
        })
        .collect();
    let wav_b64 = base64::engine::general_purpose::STANDARD
        .encode(moss_voice_providers::wav::encode_wav(&samples, 16_000));

    // 默认未推自定义唤醒词：生效唤醒词为“你好小智”，标准语料数恒为 13，列表含 14 条（含 1 条 wake）
    let list = builtin
        .bench_recordings_manage(&serde_json::json!({"action": "list"}))
        .unwrap();
    assert_eq!(list["wake_word"], "你好小智");
    assert_eq!(list["wake_word_recorded"], false);
    assert_eq!(list["corpus_count"], 13);
    let items = list["corpus_items"].as_array().unwrap();
    assert_eq!(items.len(), 14);
    assert_eq!(items[0]["id"], "wake_word");
    assert_eq!(items[0]["purpose"], "wake");
    assert_eq!(items[0]["text"], "你好小智");

    // 仅录唤醒词：不计入 13 句标准语料覆盖率，但 wake_word_recorded 变为 true
    let saved_wake = builtin
        .bench_recordings_manage(&serde_json::json!({
            "action": "save",
            "speaker": "我",
            "corpus_id": "wake_word",
            "audio_wav_base64": wav_b64,
        }))
        .unwrap();
    assert_eq!(saved_wake["saved"]["text"], "你好小智");
    assert_eq!(saved_wake["corpus_count"], 13);
    assert_eq!(saved_wake["wake_word_recorded"], true);
    assert_eq!(saved_wake["speakers"][0]["recorded_count"], 0);
    assert_eq!(saved_wake["speakers"][0]["corpus_count"], 13);
    assert_eq!(saved_wake["speakers"][0]["complete"], false);

    // 保存自定义唤醒词并标记设备 dev-custom 已推送自定义唤醒词：按设备与全局动态跟随新唤醒词
    builtin
        .wakeword_manage(&serde_json::json!({
            "action": "save",
            "text": "你好大白",
            "command": "ni hao da bai",
            "threshold": 0.25,
        }))
        .unwrap();
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_device_prefs
            .entry("dev-custom".into())
            .or_default()
            .wake_target = Some("custom".into());
        s.builtin_device_prefs
            .entry("dev-default".into())
            .or_default()
            .wake_target = Some("default".into());
        Ok(())
    })
    .unwrap();
    assert_eq!(builtin.effective_wake_word(Some("dev-custom")), "你好大白");
    assert_eq!(builtin.effective_wake_word(Some("dev-default")), "你好小智");
    assert_eq!(builtin.effective_wake_word(Some("dev-unknown")), "你好小智");
    assert_eq!(builtin.effective_wake_word(None), "你好大白");

    let list_custom = builtin
        .bench_recordings_manage(&serde_json::json!({"action": "list"}))
        .unwrap();
    assert_eq!(list_custom["wake_word"], "你好大白");
    assert_eq!(list_custom["corpus_items"][0]["text"], "你好大白");
    assert_eq!(
        list_custom["wake_word_recorded"], false,
        "旧录音文本是“你好小智”，切换为“你好大白”后不再视作当前唤醒词已录"
    );
    assert_eq!(list_custom["wake_word_online_matched"], false);

    // 网上目录缺少许可字段（license）的样本不算匹配；补齐 4 字段后 wake_word_online_matched 变为 true
    let online_dir = temp.path().join("voice-bench/recordings/online");
    std::fs::create_dir_all(&online_dir).unwrap();
    let wav_bytes = moss_voice_providers::wav::encode_wav(&samples, 16_000);
    std::fs::write(online_dir.join("wake_missing_lic.wav"), &wav_bytes).unwrap();
    std::fs::write(
        online_dir.join("wake_missing_lic.json"),
        serde_json::json!({
            "text": "你好大白",
            "dataset": "open-zh",
            "source_url": "https://example.org/a.wav"
        })
        .to_string(),
    )
    .unwrap();
    let summary_missing = builtin.bench_recordings_summary();
    assert_eq!(summary_missing["wake_word_recorded"], false);
    assert_eq!(
        summary_missing["wake_word_online_matched"], false,
        "online 样本缺少 license 字段时不得视为有效唤醒词样本"
    );

    std::fs::write(online_dir.join("wake_valid.wav"), &wav_bytes).unwrap();
    std::fs::write(
        online_dir.join("wake_valid.json"),
        serde_json::json!({
            "text": "你好，大白！",
            "dataset": "open-zh",
            "license": "CC0-1.0",
            "source_url": "https://example.org/b.wav"
        })
        .to_string(),
    )
    .unwrap();
    let summary_online = builtin.bench_recordings_summary();
    assert_eq!(summary_online["wake_word_recorded"], false);
    assert_eq!(
        summary_online["wake_word_online_matched"], true,
        "带完整 4 字段且规范化文字匹配的 online 样本应使 wake_word_online_matched 为 true"
    );
}

/// n148：标准语料去除写死“小智”称呼，且录音台按规范化句子文字核对“已录”与“已录齐”，
/// 语料文字更新后旧录音标为“句子已更新，请重录”、不计入已录数与录齐统计，重录后恢复。
#[test]
fn n148_bench_recordings_marks_stale_on_text_mismatch_and_excludes_from_completion() {
    use base64::Engine as _;

    let temp = tempfile::tempdir().unwrap();
    let host = std::sync::Arc::new(
        laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
    );
    let builtin = init(Some(host)).0.unwrap();

    let samples: Vec<i16> = (0..16_000)
        .map(|i| {
            let phase = 2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 16_000.0;
            (phase.sin() * 0.4 * 32767.0).round() as i16
        })
        .collect();
    let wav_b64 = base64::engine::general_purpose::STANDARD
        .encode(moss_voice_providers::wav::encode_wav(&samples, 16_000));

    let list0 = builtin
        .bench_recordings_manage(&serde_json::json!({"action": "list"}))
        .unwrap();
    let items = list0["corpus_items"].as_array().unwrap();
    let standard_items: Vec<&serde_json::Value> = items
        .iter()
        .filter(|it| {
            it["purpose"].as_str() != Some("wake") && it["id"].as_str() != Some("wake_word")
        })
        .collect();
    assert_eq!(standard_items.len(), 13);

    // 确认标准语料已改为第二人称且不再写死“小智”称呼
    for it in &standard_items {
        let text = it["text"].as_str().unwrap_or("");
        assert!(
            !text.contains("小智"),
            "标准语料 {} 不应写死“小智”称呼，实际：{}",
            it["id"],
            text
        );
    }
    let vol_item = standard_items
        .iter()
        .find(|it| it["id"] == "device_volume")
        .unwrap();
    let bri_item = standard_items
        .iter()
        .find(|it| it["id"] == "device_brightness")
        .unwrap();
    assert_eq!(vol_item["text"], "把你的音量调到五十");
    assert_eq!(bri_item["text"], "把你的屏幕亮度调到七十");

    // 录齐 13 句，但 device_volume 故意存旧文本“把小智音量调到五十”，device_brightness 带末尾标点（规范化后应视为一致）
    for it in &standard_items {
        let id = it["id"].as_str().unwrap();
        let save_text = if id == "device_volume" {
            "把小智音量调到五十".to_owned()
        } else if id == "device_brightness" {
            format!("{}。", it["text"].as_str().unwrap())
        } else {
            it["text"].as_str().unwrap().to_owned()
        };
        builtin
            .bench_recordings_manage(&serde_json::json!({
                "action": "save",
                "speaker": "我",
                "corpus_id": id,
                "text": save_text,
                "audio_wav_base64": wav_b64,
            }))
            .unwrap();
    }

    let listed = builtin
        .bench_recordings_manage(&serde_json::json!({"action": "list"}))
        .unwrap();
    assert_eq!(listed["stale_recordings_count"], 1);
    assert_eq!(listed["complete_speaker_count"], 0);
    assert_eq!(listed["speakers"][0]["recorded_count"], 12);
    assert_eq!(listed["speakers"][0]["stale_count"], 1);
    assert_eq!(listed["speakers"][0]["complete"], false);

    let recs = listed["recordings"].as_array().unwrap();
    let vol_rec = recs
        .iter()
        .find(|r| r["corpus_id"] == "device_volume")
        .unwrap();
    assert_eq!(vol_rec["stale"], true);
    assert_eq!(vol_rec["stale_reason"], "句子已更新，请重录");
    assert_eq!(vol_rec["expected_text"], "把你的音量调到五十");
    let bri_rec = recs
        .iter()
        .find(|r| r["corpus_id"] == "device_brightness")
        .unwrap();
    assert_eq!(
        bri_rec["stale"], false,
        "仅标点/空白差异在规范化后应判定为一致"
    );

    let summary = builtin.bench_recordings_summary();
    assert_eq!(summary["complete_speaker_count"], 0);
    assert_eq!(summary["stale_recordings_count"], 1);
    assert_eq!(summary["speakers"][0]["recorded_count"], 12);
    assert_eq!(summary["speakers"][0]["stale_count"], 1);
    assert_eq!(summary["speakers"][0]["complete"], false);

    // 按当前句子重录 device_volume 后恢复为 13/13 已录齐
    let fixed = builtin
        .bench_recordings_manage(&serde_json::json!({
            "action": "save",
            "speaker": "我",
            "corpus_id": "device_volume",
            "audio_wav_base64": wav_b64,
        }))
        .unwrap();
    assert_eq!(fixed["stale_recordings_count"], 0);
    assert_eq!(fixed["complete_speaker_count"], 1);
    assert_eq!(fixed["speakers"][0]["recorded_count"], 13);
    assert_eq!(fixed["speakers"][0]["stale_count"], 0);
    assert_eq!(fixed["speakers"][0]["complete"], true);
}

#[cfg(unix)]
#[test]
fn bench_recordings_rejects_symlinked_parent_dir_on_read_and_delete() {
    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_speaker = outside.path().join("我");
    std::fs::create_dir_all(&outside_speaker).unwrap();
    let outside_wav = outside_speaker.join("status_fast_read.wav");
    std::fs::write(&outside_wav, b"outside-secret-wav").unwrap();

    let vb_dir = temp.path().join("voice-bench");
    std::fs::create_dir_all(&vb_dir).unwrap();
    std::os::unix::fs::symlink(outside.path(), vb_dir.join("recordings")).unwrap();

    let host = std::sync::Arc::new(
        laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
    );
    let builtin = init(Some(host)).0.unwrap();

    for req in [
        serde_json::json!({"action": "list"}),
        serde_json::json!({"action": "audio", "speaker": "我", "corpus_id": "status_fast_read"}),
        serde_json::json!({"action": "delete", "speaker": "我", "corpus_id": "status_fast_read"}),
        serde_json::json!({"action": "clear", "confirmed": true}),
    ] {
        let err = builtin
            .bench_recordings_manage(&req)
            .expect_err("软链录音目录必须在读写删前全部拒绝");
        assert_eq!(err.status, 500);
    }
    assert!(outside_wav.is_file(), "绝不能穿透软链删除外部目录文件");
}

#[test]
fn process_trace_prefixed_wav_pairs_with_trace_audio_label_and_excludes_from_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let host = std::sync::Arc::new(
        laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
    );
    let builtin = init(Some(host.clone())).0.unwrap();

    // 1. 已下线的独立语料管理动作一律返回 400；过程记录开关可经 set_process_trace 热切换
    let legacy_err = builtin
        .asr_corpus_manage(&serde_json::json!({"action": "list"}))
        .unwrap_err();
    assert_eq!(legacy_err.status, 400);
    assert_eq!(legacy_err.code, "asr_corpus_invalid");

    let trace_on = builtin
        .asr_corpus_manage(&serde_json::json!({"action": "set_process_trace", "enabled": true}))
        .unwrap();
    assert_eq!(trace_on["process_trace_enabled"], true);

    // 2. 写入两条对话日志：一条无过程记录 WAV，一条有 ProcessTrace 带前缀的真实 WAV
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let date = moss_voice_server::local_date_from_ms(now_ms);
    let voice_files_dir = temp
        .path()
        .join(laser_runtime::process_trace::TRACE_DIR)
        .join(&date)
        .join("voice-files");
    std::fs::create_dir_all(&voice_files_dir).unwrap();
    let prefixed_stem = "2233-t1-user";
    let prefixed_name = format!("154730123-000001-{prefixed_stem}.wav");
    let wav_bytes = moss_voice_providers::wav::encode_wav(&vec![500; 3_200], 16_000);
    std::fs::write(voice_files_dir.join(&prefixed_name), &wav_bytes).unwrap();
    {
        let db = host.db.lock().unwrap();
        db.append_voice_chat_log(&laser_runtime::db::VoiceChatLogRecord {
            id: 0,
            at_ms: now_ms as i64,
            device_id: "aa:bb:cc:11:22:33".into(),
            session_id: "sess-no-wav".into(),
            turn: 9,
            raw_asr: "没有保存录音的轮次".into(),
            corrected_asr: "没有保存录音的轮次".into(),
            tools_json: "[]".into(),
            reply: "收到".into(),
            spoken: "收到".into(),
            outcome: "done".into(),
            truncated: false,
            tools_dropped: 0,
            simulated: false,
            bench_window: false,
            voice_to_voice_ms: None,
            audio_expected: None,
        })
        .unwrap();
        db.append_voice_chat_log(&laser_runtime::db::VoiceChatLogRecord {
            id: 0,
            at_ms: (now_ms + 1_000) as i64,
            device_id: "aa:bb:cc:11:22:33".into(),
            session_id: "sess-pt".into(),
            turn: 1,
            raw_asr: "三毫米段木".into(),
            corrected_asr: "三毫米椴木".into(),
            tools_json: "[]".into(),
            reply: "已查参数".into(),
            spoken: "已查参数".into(),
            outcome: "done".into(),
            truncated: false,
            tools_dropped: 0,
            simulated: false,
            bench_window: false,
            voice_to_voice_ms: None,
            audio_expected: Some(true),
        })
        .unwrap();
    }

    // 3. 无过程记录 WAV 的轮次返回 404 trace_audio_not_found
    let missing = builtin
        .asr_corpus_manage(&serde_json::json!({
            "action": "trace_audio",
            "date": &date,
            "device_id": "aa:bb:cc:11:22:33",
            "session_id": "sess-no-wav",
            "turn": 9
        }))
        .unwrap_err();
    assert_eq!(missing.status, 404);
    assert_eq!(missing.code, "trace_audio_not_found");

    // 4. ProcessTrace 带时间戳序号前缀的 WAV 必须被 trace_audio / trace_label 与 status 精准配对
    let pt_audio = builtin
        .asr_corpus_manage(&serde_json::json!({
            "action": "trace_audio",
            "date": &date,
            "device_id": "aa:bb:cc:11:22:33",
            "session_id": "sess-pt",
            "turn": 1,
            "at_ms": now_ms + 1_000
        }))
        .unwrap();
    assert_eq!(
        pt_audio["trace_audio_file"],
        format!("{date}/voice-files/{prefixed_name}")
    );
    assert!(
        pt_audio["audio_data_url"]
            .as_str()
            .is_some_and(|u| u.starts_with("data:audio/wav;base64,"))
    );

    let label_canary = "过程记录隐私真值CANARY_三毫米椴木";
    builtin
        .asr_corpus_manage(&serde_json::json!({
            "action": "trace_label",
            "date": &date,
            "device_id": "aa:bb:cc:11:22:33",
            "session_id": "sess-pt",
            "turn": 1,
            "at_ms": now_ms + 1_000,
            "raw_text": "三毫米段木",
            "reference_text": label_canary,
            "input_source": "live_mic",
            "verified_correct": false
        }))
        .unwrap();
    let expected_label =
        voice_files_dir.join(format!("154730123-000001-{prefixed_stem}.label.json"));
    assert!(
        expected_label.is_file(),
        "trace_label 必须与带前缀的过程记录 WAV 同名配对写出"
    );

    let st = builtin.status();
    assert!(st.get("asr_corpus").is_none());
    let traces = st["debug_traces"].as_array().unwrap();
    let no_wav_trace = traces
        .iter()
        .find(|t| t["session_id"] == "sess-no-wav")
        .unwrap();
    assert_eq!(no_wav_trace["has_audio"], false);
    assert!(no_wav_trace["reference_text"].is_null());

    let pt_trace = traces
        .iter()
        .find(|t| t["session_id"] == "sess-pt")
        .unwrap();
    assert_eq!(pt_trace["has_audio"], true);
    assert_eq!(pt_trace["reference_text"], label_canary);
    assert_eq!(
        pt_trace["trace_audio_file"],
        format!("{date}/voice-files/{prefixed_name}")
    );

    let bundle_json = serde_json::to_string(&builtin.diagnostics_bundle()).unwrap();
    assert!(!bundle_json.contains(label_canary));
    assert!(!bundle_json.contains(&prefixed_name));
}

/// n151 回归：真实对话“这轮有问题”标注扩字段读写、自动写入本机回归集、取消标记保留/移出、
/// 路径穿越与软链拦截、以及诊断包彻底剥离 `issue` 与 `regression`。
#[test]
fn n151_trace_issue_mark_auto_regression_unmark_path_safety_and_diagnostics_strip() {
    let dir = tempfile::tempdir().unwrap();
    let runtime_root = dir.path().join("runtime");
    std::fs::create_dir_all(&runtime_root).unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(&runtime_root)).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let date = moss_voice_server::local_date_from_ms(now_ms);
    let dev = "aa:bb:cc:11:22:33";
    let dev_short = moss_voice_server::device_short(dev);
    let wav_name = format!("101500123-000001-{dev_short}-t1-user.wav");
    let voice_files_dir = runtime_root
        .join(laser_runtime::process_trace::TRACE_DIR)
        .join(&date)
        .join("voice-files");
    std::fs::create_dir_all(&voice_files_dir).unwrap();
    let wav_path = voice_files_dir.join(&wav_name);
    let wav_bytes =
        b"RIFF$\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80>\0\0\0}\0\0\x02\0\x10\0data\0\0\0\0";
    std::fs::write(&wav_path, wav_bytes).unwrap();

    {
        let db = host.db.lock().unwrap();
        db.append_voice_chat_log(&laser_runtime::db::VoiceChatLogRecord {
            id: 0,
            at_ms: now_ms as i64,
            device_id: dev.into(),
            session_id: "sess-issue-1".into(),
            turn: 1,
            raw_asr: "三毫米段木".into(),
            corrected_asr: "三毫米段木".into(),
            tools_json: "[]".into(),
            reply: "没听清材料。".into(),
            spoken: "没听清材料。".into(),
            outcome: "done".into(),
            truncated: false,
            tools_dropped: 0,
            simulated: false,
            bench_window: false,
            voice_to_voice_ms: None,
            audio_expected: Some(true),
        })
        .unwrap();
    }

    // 1. 无原始录音的轮次不可标记问题（返回 404 trace_audio_not_found）
    let missing_wav_err = builtin
        .asr_corpus_manage(&serde_json::json!({
            "action": "trace_mark_issue",
            "date": &date,
            "device_id": dev,
            "session_id": "sess-no-wav",
            "turn": 9,
            "issue_type": "asr_wrong"
        }))
        .unwrap_err();
    assert_eq!(missing_wav_err.status, 404);
    assert_eq!(missing_wav_err.code, "trace_audio_not_found");

    // 2. 非法 issue_type / expected_tool / max_latency_ms 均返回 400
    assert_eq!(
        builtin
            .asr_corpus_manage(&serde_json::json!({
                "action": "trace_mark_issue",
                "date": &date,
                "device_id": dev,
                "turn": 1,
                "issue_type": "unknown_kind"
            }))
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        builtin
            .asr_corpus_manage(&serde_json::json!({
                "action": "trace_mark_issue",
                "date": &date,
                "device_id": dev,
                "turn": 1,
                "issue_type": "reply_or_action_wrong",
                "expected_tool": "../bad tool"
            }))
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        builtin
            .asr_corpus_manage(&serde_json::json!({
                "action": "trace_mark_issue",
                "date": &date,
                "device_id": dev,
                "turn": 1,
                "issue_type": "other",
                "max_latency_ms": 50
            }))
            .unwrap_err()
            .status,
        400
    );

    // 3. 标记“这轮有问题”：写入 .label.json 扩字段并自动生成 <runtime>/voice-bench/regression/<case-id>/{audio.wav,case.json}
    let note_canary = "隐私期望说明CANARY_椴木被听成段木";
    let expected_canary = "三毫米椴木书签CANARY";
    let marked = builtin
        .asr_corpus_manage(&serde_json::json!({
            "action": "trace_mark_issue",
            "date": &date,
            "device_id": dev,
            "session_id": "sess-issue-1",
            "turn": 1,
            "at_ms": now_ms,
            "raw_text": "三毫米段木",
            "corrected_text": "三毫米段木",
            "reply": "没听清材料。",
            "outcome": "done",
            "input_source": "live_mic",
            "issue_type": "asr_wrong",
            "note": note_canary,
            "expected_text": expected_canary,
            "expected_tool": "laser_workflow_tool",
            "should_reply": true,
            "max_latency_ms": 3000
        }))
        .unwrap();
    let case_id = marked["case_id"].as_str().unwrap().to_owned();
    assert!(!case_id.is_empty());
    assert_eq!(marked["regression"]["total_cases"], 1);
    assert_eq!(marked["regression"]["untested_count"], 1);

    let reg_dir = runtime_root
        .join("voice-bench")
        .join("regression")
        .join(&case_id);
    assert!(reg_dir.join("audio.wav").is_file());
    assert!(reg_dir.join("case.json").is_file());
    assert_eq!(std::fs::read(reg_dir.join("audio.wav")).unwrap(), wav_bytes);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&reg_dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(reg_dir.join("case.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    // 4. 随后调用 trace_label 更新真值不得擦除已有 issue 标记
    builtin
        .asr_corpus_manage(&serde_json::json!({
            "action": "trace_label",
            "date": &date,
            "device_id": dev,
            "session_id": "sess-issue-1",
            "turn": 1,
            "at_ms": now_ms,
            "raw_text": "三毫米段木",
            "reference_text": expected_canary,
            "input_source": "live_mic",
            "verified_correct": false
        }))
        .unwrap();
    let st = builtin.status();
    let trace_row = st["debug_traces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["session_id"] == "sess-issue-1")
        .unwrap();
    assert_eq!(trace_row["issue"]["type"], "asr_wrong");
    assert_eq!(trace_row["issue"]["note"], note_canary);
    assert_eq!(trace_row["issue"]["expected_tool"], "laser_workflow_tool");
    assert_eq!(trace_row["issue"]["case_id"], case_id);
    assert_eq!(st["regression"]["total_cases"], 1);

    // 5. 诊断包必须彻底剥离 issue、reference_text、regression，绝不泄露隐私标注与回归用例
    let bundle = builtin.diagnostics_bundle();
    assert!(bundle.get("regression").is_none());
    let bundle_json = serde_json::to_string(&bundle).unwrap();
    assert!(!bundle_json.contains(note_canary));
    assert!(!bundle_json.contains(expected_canary));
    assert!(!bundle_json.contains(&case_id));
    assert!(
        bundle["excluded"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.contains("回归集")))
    );

    // 6. 路径穿越与符号链接防护
    assert_eq!(
        builtin
            .asr_corpus_manage(&serde_json::json!({
                "action": "regression_delete",
                "case_id": "../evil"
            }))
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        builtin
            .asr_corpus_manage(&serde_json::json!({
                "action": "regression_delete",
                "clear": true
            }))
            .unwrap_err()
            .code,
        "confirmation_required"
    );
    #[cfg(unix)]
    {
        let external = dir.path().join("outside-case");
        std::fs::create_dir_all(&external).unwrap();
        std::fs::write(external.join("case.json"), "{}").unwrap();
        std::fs::write(external.join("audio.wav"), wav_bytes).unwrap();
        std::os::unix::fs::symlink(
            &external,
            runtime_root
                .join("voice-bench")
                .join("regression")
                .join("symlink_evil_case"),
        )
        .unwrap();
        let list = builtin
            .asr_corpus_manage(&serde_json::json!({"action": "regression_list"}))
            .unwrap();
        assert_eq!(
            list["cases"].as_array().unwrap().len(),
            1,
            "扫描回归集必须跳过符号链接目录"
        );
        assert!(
            builtin
                .asr_corpus_manage(&serde_json::json!({
                    "action": "regression_delete",
                    "case_id": "symlink_evil_case"
                }))
                .is_err(),
            "拒绝删除符号链接回归用例目录"
        );
        assert!(
            external.join("case.json").is_file(),
            "外部目标文件绝不能被误删"
        );
    }

    // 7. 取消标记默认保留回归集，显式 remove_regression=true 才移出回归集
    let unmark_keep = builtin
        .asr_corpus_manage(&serde_json::json!({
            "action": "trace_unmark_issue",
            "date": &date,
            "device_id": dev,
            "turn": 1,
            "at_ms": now_ms
        }))
        .unwrap();
    assert_eq!(unmark_keep["removed_regression"], false);
    assert_eq!(unmark_keep["regression"]["total_cases"], 1);
    assert!(reg_dir.join("case.json").is_file());
    let st_after_keep = builtin.status();
    let row_after_keep = st_after_keep["debug_traces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["session_id"] == "sess-issue-1")
        .unwrap();
    assert!(row_after_keep["issue"].is_null());
    assert_eq!(row_after_keep["reference_text"], expected_canary);

    // 重新标记（n152 新增“没出声 / 没回应”类型）后再取消并选择同时移出回归集
    let remarked = builtin
        .asr_corpus_manage(&serde_json::json!({
            "action": "trace_mark_issue",
            "date": &date,
            "device_id": dev,
            "session_id": "sess-issue-1",
            "turn": 1,
            "at_ms": now_ms,
            "issue_type": "no_reply",
            "note": "小智不出声",
            "should_reply": true
        }))
        .unwrap();
    assert_eq!(remarked["label"]["issue"]["type"], "no_reply");
    assert_eq!(remarked["label"]["issue"]["should_reply"], true);
    // n153：不该回却回了 / 反应太慢 / 插话打断不了 同样可落盘
    for kind in ["false_trigger", "too_slow", "cannot_interrupt"] {
        let res = builtin
            .asr_corpus_manage(&serde_json::json!({
                "action": "trace_mark_issue",
                "date": &date,
                "device_id": dev,
                "session_id": "sess-issue-1",
                "turn": 1,
                "at_ms": now_ms,
                "issue_type": kind
            }))
            .unwrap();
        assert_eq!(res["label"]["issue"]["type"], kind);
    }
    let unmark_remove = builtin
        .asr_corpus_manage(&serde_json::json!({
            "action": "trace_unmark_issue",
            "date": &date,
            "device_id": dev,
            "turn": 1,
            "at_ms": now_ms,
            "remove_regression": true
        }))
        .unwrap();
    assert_eq!(unmark_remove["removed_regression"], true);
    assert_eq!(unmark_remove["regression"]["total_cases"], 0);
    assert!(!reg_dir.exists());
}

#[test]
fn multi_provider_profiles_migrate_legacy_secrets_and_switch_cleanly_across_modules() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    // 模拟老版本单槽配置与密钥：settings.json 仅有顶层 llm / vision / jev_model，密钥仅在旧槽位
    std::fs::write(
        temp.path().join("settings.json"),
        serde_json::json!({
            "voice": {
                "mode": "builtin",
                "builtin_models": {
                    "llm": {
                        "kind": "openai",
                        "url": "https://api.deepseek.com/v1",
                        "model": "deepseek-v4.1-flash"
                    }
                },
                "builtin_vision": {
                    "enabled": true,
                    "url": "https://dashscope.aliyuncs.com/compatible-mode/v1",
                    "model": "qwen3-vl-plus",
                    "use_dialog_llm": false,
                    "keep_in_history": false
                },
                "builtin_local": {
                    "jev_filter_enabled": true,
                    "jev_model": "typesafe/jev-1.14"
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    {
        let db = host.db.lock().unwrap();
        db.set_secret("voice.llm.main", "sk-legacy-deepseek", 1.0)
            .unwrap();
        db.set_secret("voice.vision.main", "sk-legacy-qwen-vl", 1.0)
            .unwrap();
        db.set_secret("jev_api_key", "sk-or-legacy-jev", 1.0)
            .unwrap();
    }
    let builtin = init(Some(Arc::clone(&host))).0.unwrap();

    // 1) 初始状态自动将旧配置映射为 default 供应商且识别出 key_set
    let st0 = builtin.status();
    assert_eq!(st0["models"]["llm"]["active_id"], "default");
    assert_eq!(st0["models"]["llm"]["profiles"][0]["id"], "default");
    assert_eq!(st0["models"]["llm"]["profiles"][0]["key_set"], true);
    assert_eq!(st0["jev"]["active_id"], "default");
    assert_eq!(st0["jev"]["profiles"][0]["id"], "default");
    assert_eq!(st0["jev"]["profiles"][0]["key_set"], true);
    let vst0 = builtin.vision_status();
    assert_eq!(vst0["active_id"], "default");
    assert_eq!(vst0["profiles"][0]["id"], "default");
    assert_eq!(vst0["profiles"][0]["key_set"], true);

    // 2) 新增第 2 条大模型供应商（bailian，显式带 active_profile 切换）：旧 default 密钥须自动备份至 voice.llm.profile.default，绝不丢失
    let st1 = builtin
        .models_save(
            &moss_voice::models::ModelsInput {
                llm: Some(SectionInput {
                    profile_id: "bailian".into(),
                    active_profile: "bailian".into(),
                    name: "阿里百炼".into(),
                    kind: ProviderKind::Openai,
                    url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
                    api_key: "sk-new-bailian".into(),
                    model: "qwen3.6-flash".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(st1["models"]["llm"]["active_id"], "bailian");
    assert_eq!(st1["models"]["llm"]["model"], "qwen3.6-flash");
    assert_eq!(
        st1["models"]["llm"]["profiles"].as_array().unwrap().len(),
        2
    );
    assert_eq!(st1["models"]["llm"]["profiles"][0]["key_set"], true);
    assert_eq!(st1["models"]["llm"]["profiles"][1]["key_set"], true);
    assert_eq!(
        builtin.secret(Section::Llm).unwrap().as_deref(),
        Some("sk-new-bailian")
    );

    // 3) 顶部混搭栏通过 local_save({ llm_active_profile: "default" }) 一键切回第一家，主密钥同步切回
    let st2 = builtin
        .local_save(&serde_json::json!({ "llm_active_profile": "default" }))
        .unwrap();
    assert_eq!(st2["models"]["llm"]["active_id"], "default");
    assert_eq!(st2["models"]["llm"]["model"], "deepseek-v4.1-flash");
    assert_eq!(
        builtin.secret(Section::Llm).unwrap().as_deref(),
        Some("sk-legacy-deepseek")
    );

    // 4) Jev 新增第 2 条供应商（显式带 active_profile）并切回 default，密钥互不覆盖
    let st3 = builtin
        .jev_save(
            Some(&serde_json::json!({
                "profile_id": "jev-backup",
                "active_profile": "jev-backup",
                "name": "备用中转",
                "url": "https://openrouter.ai/api/alpha/decisions",
                "api_key": "sk-or-second-jev",
                "model": "typesafe/jev-1.13",
                "voice_enabled": true,
                "feedback_enabled": false
            })),
            false,
        )
        .unwrap();
    assert_eq!(st3["jev"]["active_id"], "jev-backup");
    assert_eq!(st3["jev"]["profiles"].as_array().unwrap().len(), 2);
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .get_secret("jev_api_key")
            .unwrap()
            .as_deref(),
        Some("sk-or-second-jev")
    );
    let st4 = builtin
        .local_save(&serde_json::json!({
            "jev_filter_enabled": true,
            "jev_active_profile": "default"
        }))
        .unwrap();
    assert_eq!(st4["jev"]["active_id"], "default");
    assert_eq!(st4["jev"]["model"], "typesafe/jev-1.14");
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .get_secret("jev_api_key")
            .unwrap()
            .as_deref(),
        Some("sk-or-legacy-jev")
    );

    // 5) 视觉理解新增第 2 条供应商（显式带 active_profile）、切换回 default、再删除第 2 条
    let vst1 = builtin
        .vision_save(&serde_json::json!({
            "profile_id": "ark-vl",
            "active_profile": "ark-vl",
            "name": "火山视觉",
            "settings": {
                "enabled": true,
                "use_dialog_llm": false,
                "local_model": "",
                "keep_in_history": false,
                "url": "https://ark.cn-beijing.volces.com/api/v3",
                "model": "doubao-seed-2-0-mini-260215"
            },
            "key": {
                "action": "set",
                "value": "sk-ark-vision"
            }
        }))
        .unwrap();
    assert_eq!(vst1["active_id"], "ark-vl");
    assert_eq!(vst1["profiles"].as_array().unwrap().len(), 2);
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .get_secret("voice.vision.main")
            .unwrap()
            .as_deref(),
        Some("sk-ark-vision")
    );
    let vst2 = builtin
        .vision_save(&serde_json::json!({
            "active_profile": "default",
            "settings": {
                "enabled": true,
                "use_dialog_llm": false,
                "local_model": "",
                "keep_in_history": false
            },
            "key": {
                "action": "keep",
                "value": ""
            }
        }))
        .unwrap();
    assert_eq!(vst2["active_id"], "default");
    assert_eq!(vst2["settings"]["model"], "qwen3-vl-plus");
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .get_secret("voice.vision.main")
            .unwrap()
            .as_deref(),
        Some("sk-legacy-qwen-vl")
    );
    let vst3 = builtin
        .vision_save(&serde_json::json!({
            "delete_profile_id": "ark-vl"
        }))
        .unwrap();
    assert_eq!(vst3["profiles"].as_array().unwrap().len(), 1);
    assert!(
        host.db
            .lock()
            .unwrap()
            .get_secret("voice.vision.profile.ark-vl")
            .unwrap()
            .is_none()
    );

    // 6) 安全隔离边界：免密钥 default (Ollama) 不得偷读其他激活项的 .main 密钥；非 OpenRouter 自定义 Jev 中转不得写入全局 jev_api_key；删除付费 TTS 后 Edge 激活须清空 voice.tts.main
    let temp2 = tempfile::tempdir().unwrap();
    let host2 =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp2.path())).unwrap());
    let builtin2 = init(Some(Arc::clone(&host2))).0.unwrap();
    builtin2
        .models_save(
            &moss_voice::models::ModelsInput {
                llm: Some(SectionInput {
                    profile_id: "default".into(),
                    name: "Ollama".into(),
                    kind: ProviderKind::Openai,
                    url: "http://127.0.0.1:11434/v1".into(),
                    api_key: String::new(),
                    model: "qwen3:8b".into(),
                    ..Default::default()
                }),
                tts: Some(SectionInput {
                    profile_id: "doubao".into(),
                    kind: ProviderKind::Doubao,
                    api_key: "sk-doubao-paid".into(),
                    voice: "zh_female_vv_uranus_bigtts".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    let after_paid = builtin2
        .models_save(
            &moss_voice::models::ModelsInput {
                llm: Some(SectionInput {
                    profile_id: "ds".into(),
                    active_profile: "ds".into(),
                    kind: ProviderKind::Openai,
                    url: "https://api.deepseek.com/v1".into(),
                    api_key: "sk-ds-paid".into(),
                    model: "deepseek-chat".into(),
                    ..Default::default()
                }),
                tts: Some(SectionInput {
                    profile_id: "edge-free".into(),
                    active_profile: "edge-free".into(),
                    kind: ProviderKind::Edge,
                    voice: "zh-CN-XiaoxiaoNeural".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(
        after_paid["models"]["llm"]["profiles"][0]["key_set"], false,
        "免密钥的 default 条目不得因其他激活项写入 .main 而误报 key_set"
    );
    assert!(
        builtin2.secret(Section::Tts).unwrap().is_none(),
        "独立新建的 Edge 激活时不得在 voice.tts.main 残留付费密钥"
    );
    builtin2
        .local_save(&serde_json::json!({ "llm_active_profile": "default" }))
        .unwrap();
    assert!(
        builtin2.secret(Section::Llm).unwrap().is_none(),
        "切回免密钥 Ollama 时必须清空 voice.llm.main，严禁将 DeepSeek 密钥发往明文回环"
    );
    let after_del_doubao = builtin2
        .models_save(
            &moss_voice::models::ModelsInput {
                tts: Some(SectionInput {
                    delete_profile_id: "doubao".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(after_del_doubao["models"]["tts"]["key_set"], false);
    assert!(builtin2.secret(Section::Tts).unwrap().is_none());

    builtin2
        .jev_save(
            Some(&serde_json::json!({
                "profile_id": "relay",
                "name": "自建中转",
                "url": "https://jev-relay.example.test/api/alpha/decisions",
                "api_key": "sk-relay-private",
                "model": "typesafe/jev-1.14",
                "voice_enabled": true,
                "feedback_enabled": false
            })),
            false,
        )
        .unwrap();
    assert!(
        host2
            .db
            .lock()
            .unwrap()
            .get_secret("jev_api_key")
            .unwrap()
            .is_none(),
        "非 OpenRouter 官方地址的中转密钥绝不镜像到全局 jev_api_key"
    );
    assert_eq!(
        builtin2.jev_effective_endpoint_and_secret().unwrap(),
        (
            "https://jev-relay.example.test/api/alpha/decisions".to_owned(),
            Some("sk-relay-private".to_owned())
        )
    );
}

#[test]
fn n190_vision_keep_clears_secret_when_url_origin_changes_and_validates_settings_active_profile() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(Arc::clone(&host))).0.unwrap();

    // 1) 顶层未传 active_profile 时，settings.active_profile 同样必须经过 validate_profile_id，拒绝产生孤立密钥
    for bad_id in ["bad id", "../escape", "a/b"] {
        let err = builtin
            .vision_save(&serde_json::json!({
                "settings": {
                    "enabled": true,
                    "use_dialog_llm": false,
                    "local_model": "",
                    "keep_in_history": false,
                    "url": "https://vision-a.example.test/v1",
                    "model": "vl-a",
                    "active_profile": bad_id
                },
                "key": { "action": "set", "value": "sk-orphan-must-not-write" }
            }))
            .unwrap_err();
        assert_eq!(err.code, "vision_invalid", "{bad_id}: {err:?}");
        assert_eq!(err.status, 400);
        let orphan_key = moss_voice::settings::vision_profile_secret_name(bad_id);
        assert!(
            host.db
                .lock()
                .unwrap()
                .get_secret(&orphan_key)
                .unwrap()
                .is_none()
        );
        assert!(
            host.db
                .lock()
                .unwrap()
                .get_secret("voice.vision.main")
                .unwrap()
                .is_none()
        );
    }

    // 2) 先启用并保存供应商 A 的地址与密钥
    let vst0 = builtin
        .vision_save(&serde_json::json!({
            "profile_id": "default",
            "name": "供应商 A",
            "settings": {
                "enabled": true,
                "use_dialog_llm": false,
                "local_model": "",
                "keep_in_history": false,
                "url": "https://vision-a.example.test/v1",
                "model": "vl-a"
            },
            "key": { "action": "set", "value": "sk-secret-provider-a" }
        }))
        .unwrap();
    assert_eq!(vst0["key_configured"], true);
    assert_eq!(vst0["profiles"][0]["key_set"], true);

    // 3) 禁用视觉并将地址改为异源供应商 B，密钥选 keep：必须一并清除 voice.vision.profile.default，key_set 为 false
    let vst1 = builtin
        .vision_save(&serde_json::json!({
            "profile_id": "default",
            "name": "供应商 B",
            "settings": {
                "enabled": false,
                "use_dialog_llm": false,
                "local_model": "",
                "keep_in_history": false,
                "url": "https://vision-b.example.test/v1",
                "model": "vl-b"
            },
            "key": { "action": "keep" }
        }))
        .unwrap();
    assert_eq!(vst1["key_configured"], false);
    assert_eq!(vst1["profiles"][0]["key_set"], false);
    {
        let db = host.db.lock().unwrap();
        assert!(
            db.get_secret("voice.vision.profile.default")
                .unwrap()
                .is_none(),
            "异源改地址且无同源复用密钥时必须清除条目旧密钥"
        );
        assert!(db.get_secret("voice.vision.main").unwrap().is_none());
    }

    // 4) 再启用视觉且仍选 keep：必须报错要求填写密钥，且绝不把供应商 A 的旧密钥写回 voice.vision.main
    let reenable_err = builtin
        .vision_save(&serde_json::json!({
            "profile_id": "default",
            "settings": {
                "enabled": true,
                "use_dialog_llm": false,
                "local_model": "",
                "keep_in_history": false,
                "url": "https://vision-b.example.test/v1",
                "model": "vl-b"
            },
            "key": { "action": "keep" }
        }))
        .unwrap_err();
    assert_eq!(reenable_err.code, "vision_invalid");
    assert!(
        reenable_err.message.contains("必须保存对应模型密钥"),
        "{}",
        reenable_err.message
    );
    {
        let db = host.db.lock().unwrap();
        assert!(db.get_secret("voice.vision.main").unwrap().is_none());
        assert!(
            db.get_secret("voice.vision.profile.default")
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn n190_system_settings_jev_key_syncs_with_builtin_voice_and_non_openrouter_switch_keeps_feedback_key()
 {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(Arc::clone(&host))).0.unwrap();

    let post_settings = |payload: serde_json::Value| {
        let body = payload.to_string();
        let req = format!(
            "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let raw = host.api_service.handle_http(req.as_bytes());
        let resp_text = String::from_utf8_lossy(&raw);
        assert!(
            resp_text.starts_with("HTTP/1.1 200"),
            "POST /api/settings 应返回 200：{resp_text}"
        );
    };

    // 1) 新建首个 OpenRouter Jev 与第 2 个非 OpenRouter 中转
    builtin
        .jev_save(
            Some(&serde_json::json!({
                "profile_id": "default",
                "name": "OpenRouter 官方",
                "url": "https://openrouter.ai/api/alpha/decisions",
                "api_key": "sk-or-v1",
                "model": "typesafe/jev-1.14",
                "voice_enabled": true,
                "feedback_enabled": true
            })),
            false,
        )
        .unwrap();
    builtin
        .jev_save(
            Some(&serde_json::json!({
                "profile_id": "relay",
                "name": "自建中转",
                "url": "https://jev-relay.example.test/v1/decisions",
                "api_key": "sk-relay-v1",
                "model": "typesafe/jev-1.14",
                "voice_enabled": true
            })),
            false,
        )
        .unwrap();
    assert_eq!(builtin.status()["jev"]["active_id"], "default");

    // 2) 通过 /api/settings 更换 jev_api_key：语音侧立即读到新密钥
    post_settings(serde_json::json!({ "jev_api_key": "sk-or-v2" }));
    assert_eq!(
        builtin.jev_effective_endpoint_and_secret().unwrap(),
        (
            "https://openrouter.ai/api/alpha/decisions".to_owned(),
            Some("sk-or-v2".to_owned())
        )
    );

    // 3) 语音切到非 OpenRouter 中转、以及保存修改非 OpenRouter 中转：均不得删掉加工反馈用的 jev_api_key
    builtin
        .local_save(&serde_json::json!({ "jev_active_profile": "relay" }))
        .unwrap();
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .get_secret("jev_api_key")
            .unwrap()
            .as_deref(),
        Some("sk-or-v2")
    );
    builtin
        .jev_save(
            Some(&serde_json::json!({
                "profile_id": "relay",
                "name": "自建中转改名",
                "url": "https://jev-relay.example.test/v1/decisions",
                "model": "typesafe/jev-1.14",
                "voice_enabled": true
            })),
            false,
        )
        .unwrap();
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .get_secret("jev_api_key")
            .unwrap()
            .as_deref(),
        Some("sk-or-v2")
    );

    // 4) 切回 OpenRouter default，再从 /api/settings 删除 jev_api_key：语音侧 key_set=false，再切走切回也不复活旧密钥
    builtin
        .local_save(&serde_json::json!({ "jev_active_profile": "default" }))
        .unwrap();
    post_settings(serde_json::json!({ "jev_delete_api_key": true }));
    let st_deleted = builtin.status();
    assert_eq!(st_deleted["jev"]["key_set"], false);
    assert_eq!(st_deleted["jev"]["profiles"][0]["key_set"], false);
    assert_eq!(st_deleted["jev"]["profiles"][1]["key_set"], true);

    builtin
        .local_save(&serde_json::json!({ "jev_active_profile": "relay" }))
        .unwrap();
    let st_back = builtin
        .local_save(&serde_json::json!({ "jev_active_profile": "default" }))
        .unwrap();
    assert_eq!(st_back["jev"]["key_set"], false);
    assert!(
        host.db
            .lock()
            .unwrap()
            .get_secret("jev_api_key")
            .unwrap()
            .is_none(),
        "切换供应商不得把已删除的旧 OpenRouter 密钥抄回 jev_api_key"
    );
    assert_eq!(builtin.jev_effective_endpoint_and_secret().unwrap().1, None);
}

#[test]
fn n190_saving_backup_provider_without_active_profile_keeps_active_across_llm_jev_and_vision() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(Arc::clone(&host))).0.unwrap();

    // 1) 新建第 1 个供应商（不传 active_profile）仍自动生效
    let st0 = builtin
        .models_save(
            &moss_voice::models::ModelsInput {
                llm: Some(SectionInput {
                    profile_id: "deepseek".into(),
                    name: "主力 DeepSeek".into(),
                    kind: ProviderKind::Openai,
                    url: "https://api.deepseek.com/v1".into(),
                    api_key: "sk-ds-primary".into(),
                    model: "deepseek-chat".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(st0["models"]["llm"]["active_id"], "deepseek");

    let jst0 = builtin
        .jev_save(
            Some(&serde_json::json!({
                "profile_id": "or-main",
                "name": "主力 Jev",
                "url": "https://openrouter.ai/api/alpha/decisions",
                "api_key": "sk-jev-primary",
                "model": "typesafe/jev-1.14",
                "voice_enabled": true
            })),
            false,
        )
        .unwrap();
    assert_eq!(jst0["jev"]["active_id"], "or-main");

    let vst0 = builtin
        .vision_save(&serde_json::json!({
            "profile_id": "qwen-vl",
            "name": "主力视觉",
            "settings": {
                "enabled": true,
                "use_dialog_llm": false,
                "local_model": "",
                "keep_in_history": false,
                "url": "https://dashscope.aliyuncs.com/compatible-mode/v1",
                "model": "qwen3-vl-plus"
            },
            "key": { "action": "set", "value": "sk-vis-primary" }
        }))
        .unwrap();
    assert_eq!(vst0["active_id"], "qwen-vl");

    // 2) 新增第 2 个备用供应商 + 修改备用供应商名字（均不带 active_profile）：三个模块正在用的主力均不变
    builtin
        .models_save(
            &moss_voice::models::ModelsInput {
                llm: Some(SectionInput {
                    profile_id: "bailian".into(),
                    name: "百炼备用".into(),
                    kind: ProviderKind::Openai,
                    url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
                    api_key: "sk-bl-backup".into(),
                    model: "qwen3.6-flash".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    let st_after_rename = builtin
        .models_save(
            &moss_voice::models::ModelsInput {
                llm: Some(SectionInput {
                    profile_id: "bailian".into(),
                    name: "百炼备用（已改名）".into(),
                    kind: ProviderKind::Openai,
                    url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
                    api_key: String::new(),
                    model: "qwen3.6-flash".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(st_after_rename["models"]["llm"]["active_id"], "deepseek");
    assert_eq!(st_after_rename["models"]["llm"]["model"], "deepseek-chat");
    assert_eq!(
        st_after_rename["models"]["llm"]["profiles"][1]["name"],
        "百炼备用（已改名）"
    );
    assert_eq!(
        builtin.secret(Section::Llm).unwrap().as_deref(),
        Some("sk-ds-primary")
    );

    let jst_backup = builtin
        .jev_save(
            Some(&serde_json::json!({
                "profile_id": "relay-backup",
                "name": "中转备用",
                "url": "https://jev-relay.example.test/v1/decisions",
                "api_key": "sk-jev-backup",
                "model": "typesafe/jev-1.13",
                "voice_enabled": true
            })),
            false,
        )
        .unwrap();
    assert_eq!(jst_backup["jev"]["active_id"], "or-main");
    assert_eq!(jst_backup["jev"]["model"], "typesafe/jev-1.14");
    assert_eq!(
        builtin.jev_effective_endpoint_and_secret().unwrap().1,
        Some("sk-jev-primary".to_owned())
    );

    let vst_backup = builtin
        .vision_save(&serde_json::json!({
            "profile_id": "ark-backup",
            "name": "火山备用",
            "settings": {
                "enabled": true,
                "use_dialog_llm": false,
                "local_model": "",
                "keep_in_history": false,
                "url": "https://ark.cn-beijing.volces.com/api/v3",
                "model": "doubao-seed-2-0-mini-260215"
            },
            "key": { "action": "set", "value": "sk-vis-backup" }
        }))
        .unwrap();
    assert_eq!(vst_backup["active_id"], "qwen-vl");
    assert_eq!(vst_backup["settings"]["model"], "qwen3-vl-plus");
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .get_secret("voice.vision.main")
            .unwrap()
            .as_deref(),
        Some("sk-vis-primary")
    );
}

#[test]
fn device_control_does_not_persist_fake_prefs_when_device_unreachable() {
    let temp = tempfile::tempdir().unwrap();
    let ws_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let http_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    moss_voice::settings::save(
        &temp.path().join("settings.json"),
        &moss_voice::VoiceSettings {
            builtin_ws_port: ws_port,
            builtin_http_port: http_port,
            ..Default::default()
        },
    )
    .unwrap();
    let host = std::sync::Arc::new(
        laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
    );
    let builtin = init(Some(host)).0.unwrap();
    builtin.start().unwrap();

    let err = builtin
        .device_request(
            "30:ed:a0:a6:b4:94",
            "set_volume",
            Some(&serde_json::json!({"volume": 80})),
        )
        .unwrap_err();
    assert_eq!(err.status, 409);
    assert_eq!(err.code, "voice_device_offline");
    let status = builtin.status();
    assert!(
        status["device_prefs"]["30:ed:a0:a6:b4:94"].is_null(),
        "设备不在线或断电无响应时，快捷控制不得提前把未生效参数写进偏好记忆：{}",
        status["device_prefs"]
    );
    let _ = builtin.stop();
}

#[test]
fn scheme_latencies_persist_across_restart_slide_window_and_ignore_simulated_turns() {
    let temp = tempfile::tempdir().unwrap();
    let host = std::sync::Arc::new(
        laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
    );
    let builtin = init(Some(host.clone())).0.unwrap();

    let models = vec![
        "VAD:silero_vad_v6".to_owned(),
        "LLM:deepseek-chat".to_owned(),
        "ASR:qwen3_asr_0_6b".to_owned(),
        "TTS:qwen3_tts_1_7b".to_owned(),
        "Kws:kws_zipformer_zh".to_owned(),
    ];
    let key = "silero_vad_v6|kws_zipformer_zh|qwen3_asr_0_6b|qwen3_tts_1_7b@deepseek-chat";

    builtin
        .scheme_latencies
        .record_estimate(key.to_owned(), 910, 1_000);

    // 模拟轮次、未出声轮次及误填密钥/URL/路径/unknown/fallback 的字段绝不落盘
    for bad_models in [
        vec![
            "VAD:silero_vad_v6".into(),
            "LLM:sk-secret-key-123456".into(),
            "ASR:qwen3_asr_0_6b".into(),
            "TTS:qwen3_tts_1_7b".into(),
        ],
        vec![
            "VAD:silero_vad_v6".into(),
            "LLM:https://192.168.1.2:8000/v1?token=abc".into(),
            "ASR:qwen3_asr_0_6b".into(),
            "TTS:qwen3_tts_1_7b".into(),
        ],
        vec![
            "VAD:silero_vad_v6".into(),
            "LLM:/Users/demo/model".into(),
            "ASR:qwen3_asr_0_6b".into(),
            "TTS:qwen3_tts_1_7b".into(),
        ],
        vec![
            "VAD:silero_vad_v6".into(),
            "LLM:C:\\models\\secret".into(),
            "ASR:qwen3_asr_0_6b".into(),
            "TTS:qwen3_tts_1_7b".into(),
        ],
        vec![
            "VAD:silero_vad_v6".into(),
            "LLM:fallback".into(),
            "ASR:qwen3_asr_0_6b".into(),
            "TTS:qwen3_tts_1_7b".into(),
        ],
        vec![
            "VAD:silero_vad_v6".into(),
            "LLM:deepseek-chat".into(),
            "ASR:unknown".into(),
            "TTS:qwen3_tts_1_7b".into(),
        ],
        vec![
            "VAD:silero_vad_v6".into(),
            "LLM:deepseek-chat".into(),
            "ASR:qwen3_asr_0_6b".into(),
            "TTS:fallback".into(),
        ],
        vec![
            "VAD:silero_vad_v6".into(),
            "LLM:deepseek-chat".into(),
            "ASR:Bearer secret-token".into(),
            "TTS:edge/zh-CN-XiaoxiaoNeural".into(),
        ],
        vec![
            "VAD:silero_vad_v6".into(),
            "LLM:deepseek-chat".into(),
            "ASR:qwen3_asr_0_6b".into(),
            "TTS:token my-secret-val".into(),
        ],
        vec![
            "VAD:silero_vad_v6".into(),
            "LLM:deepseek-chat".into(),
            "ASR:qwen3_asr_0_6b".into(),
            "TTS:192.168.1.9".into(),
        ],
    ] {
        builtin
            .diagnostics
            .finish_timing(moss_voice_server::TurnTiming {
                session_id: "s-bad-model".into(),
                device_id: "dev-1".into(),
                at_ms: 1_050,
                turn: 99,
                models: bad_models,
                stages: std::collections::BTreeMap::new(),
                tools: vec![],
                outcome: "done".into(),
                voice_to_voice_ms: Some(1_100),
                prompt_tokens: None,
                cached_prompt_tokens: None,
                simulated: false,
            });
    }
    assert_eq!(
        builtin.status()["scheme_latencies"]
            .as_object()
            .unwrap()
            .len(),
        1,
        "误填密钥/URL/路径/unknown/fallback/IP 的标签必须拦截不落盘"
    );

    // 模拟轮次与未出声轮次绝不计入真机实测与全服汇总
    builtin
        .diagnostics
        .finish_timing(moss_voice_server::TurnTiming {
            session_id: "s-sim".into(),
            device_id: "dev-1".into(),
            at_ms: 1_100,
            turn: 1,
            models: models.clone(),
            stages: std::collections::BTreeMap::new(),
            tools: vec![],
            outcome: "done".into(),
            voice_to_voice_ms: Some(420),
            prompt_tokens: None,
            cached_prompt_tokens: None,
            simulated: true,
        });
    builtin
        .diagnostics
        .finish_timing(moss_voice_server::TurnTiming {
            session_id: "s-real".into(),
            device_id: "dev-1".into(),
            at_ms: 1_200,
            turn: 2,
            models: models.clone(),
            stages: std::collections::BTreeMap::new(),
            tools: vec![],
            outcome: "ignored".into(),
            voice_to_voice_ms: None,
            prompt_tokens: None,
            cached_prompt_tokens: None,
            simulated: false,
        });

    assert!(
        builtin.status()["scheme_latencies"][key]["real_samples_ms"]
            .as_array()
            .is_none_or(|a| a.is_empty()),
        "模拟与静音轮次不得污染真机实测记录"
    );
    assert_eq!(
        builtin.status()["latency_summary"]["sample_count"],
        10,
        "全服开口耗时汇总只计前 10 轮非模拟轮次，不得计入模拟轮次"
    );
    assert_eq!(
        builtin.status()["latency_summary"]["latest_ms"],
        1_100,
        "模拟轮次 420ms 不得覆盖全服汇总最新耗时"
    );
    assert_eq!(
        builtin.status()["scheme_latencies"][key]["estimate_ms"],
        910
    );

    // 第 1 轮真机偶尔卡顿 3200ms，随后再聊 10 轮正常 1400..=1670ms：窗口保持最近 10 轮，旧 3200ms 自动滑出
    builtin
        .diagnostics
        .finish_timing(moss_voice_server::TurnTiming {
            session_id: "s-real".into(),
            device_id: "dev-1".into(),
            at_ms: 2_000,
            turn: 3,
            models: models.clone(),
            stages: std::collections::BTreeMap::new(),
            tools: vec![],
            outcome: "done".into(),
            voice_to_voice_ms: Some(3_200),
            prompt_tokens: None,
            cached_prompt_tokens: None,
            simulated: false,
        });
    assert_eq!(
        builtin.status()["scheme_latencies"][key]["real_samples_ms"],
        serde_json::json!([3_200])
    );

    for idx in 0..10u64 {
        builtin
            .diagnostics
            .finish_timing(moss_voice_server::TurnTiming {
                session_id: "s-real".into(),
                device_id: "dev-1".into(),
                at_ms: 3_000 + idx * 100,
                turn: 4 + idx,
                models: models.clone(),
                stages: std::collections::BTreeMap::new(),
                tools: vec![],
                outcome: "done".into(),
                voice_to_voice_ms: Some(1_400 + idx * 30),
                prompt_tokens: None,
                cached_prompt_tokens: None,
                simulated: false,
            });
    }

    // n231：云端 / Edge / Colab / 受管克隆（带空格折叠为下划线）混搭组合同样落盘并持久化
    for (combo_models, expected_key, ms) in [
        (
            vec![
                "VAD:silero_vad_v6".to_owned(),
                "LLM:deepseek-chat".to_owned(),
                "ASR:qwen3_asr_0_6b".to_owned(),
                "TTS:edge/zh-CN-XiaoxiaoNeural".to_owned(),
            ],
            "silero_vad_v6|-|qwen3_asr_0_6b|edge/zh-CN-XiaoxiaoNeural@deepseek-chat",
            2_850u64,
        ),
        (
            vec![
                "VAD:energy".to_owned(),
                "LLM:colab/qwen3-8b".to_owned(),
                "ASR:whisper-1".to_owned(),
                "TTS:colab/cosyvoice".to_owned(),
            ],
            "energy|-|whisper-1|colab/cosyvoice@colab/qwen3-8b",
            1_720u64,
        ),
        (
            vec![
                "VAD:silero_vad_v6".to_owned(),
                "LLM:deepseek-chat".to_owned(),
                "ASR:qwen3_asr_0_6b".to_owned(),
                "TTS:GPT-SoVITS v2ProPlus".to_owned(),
            ],
            "silero_vad_v6|-|qwen3_asr_0_6b|GPT-SoVITS_v2ProPlus@deepseek-chat",
            1_490u64,
        ),
        (
            vec![
                "VAD:silero_vad_v6".to_owned(),
                "LLM:deepseek-chat".to_owned(),
                "ASR:qwen3_asr_0_6b".to_owned(),
                "TTS:IndexTTS 2.5".to_owned(),
            ],
            "silero_vad_v6|-|qwen3_asr_0_6b|IndexTTS_2.5@deepseek-chat",
            1_880u64,
        ),
    ] {
        builtin
            .diagnostics
            .finish_timing(moss_voice_server::TurnTiming {
                session_id: "s-mix".into(),
                device_id: "dev-1".into(),
                at_ms: 5_000,
                turn: 1,
                models: combo_models,
                stages: std::collections::BTreeMap::new(),
                tools: vec![],
                outcome: "done".into(),
                voice_to_voice_ms: Some(ms),
                prompt_tokens: None,
                cached_prompt_tokens: None,
                simulated: false,
            });
        assert_eq!(
            builtin.status()["scheme_latencies"][expected_key]["real_samples_ms"],
            serde_json::json!([ms]),
            "混搭组合 {expected_key} 必须落盘真机耗时"
        );
    }

    // 重启 BuiltinVoice 实例：落盘文件完整保留本地预设与云端/克隆混搭耗时，且不进入诊断包
    let restarted = init(Some(host)).0.unwrap();
    let after = restarted.status();
    let samples: Vec<u64> = after["scheme_latencies"][key]["real_samples_ms"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect();
    assert_eq!(samples.len(), 10, "真机耗时保留最近 10 轮滑动窗口");
    assert!(
        !samples.contains(&3_200),
        "早于最近 10 轮的偶发高值已动态滑出窗口：{samples:?}"
    );
    assert_eq!(samples.iter().copied().max(), Some(1_670));
    assert_eq!(after["scheme_latencies"][key]["estimate_ms"], 910);
    assert_eq!(
        after["scheme_latencies"]["silero_vad_v6|-|qwen3_asr_0_6b|edge/zh-CN-XiaoxiaoNeural@deepseek-chat"]
            ["real_samples_ms"],
        serde_json::json!([2_850])
    );
    assert_eq!(
        after["scheme_latencies"]["silero_vad_v6|-|qwen3_asr_0_6b|GPT-SoVITS_v2ProPlus@deepseek-chat"]
            ["real_samples_ms"],
        serde_json::json!([1_490])
    );
    assert!(
        restarted
            .diagnostics_bundle()
            .get("scheme_latencies")
            .is_none(),
        "本地偏好耗时表不混入诊断包契约"
    );
    assert!(
        restarted
            .diagnostics_bundle()
            .get("current_combo_key")
            .is_none(),
        "当前组合键不混入诊断包契约"
    );

    // 配置云端 ASR + Edge TTS + 云端 LLM 后（服务未运行时），status.current_combo_key 由后端统一推导
    restarted
        .models_save(
            &moss_voice::models::ModelsInput {
                llm: Some(moss_voice::models::SectionInput {
                    url: "https://api.example.com/v1".into(),
                    api_key: "sk-test-llm".into(),
                    model: "deepseek-chat".into(),
                    ..Default::default()
                }),
                asr: Some(moss_voice::models::SectionInput {
                    url: "https://api.example.com/v1".into(),
                    api_key: "sk-test-asr".into(),
                    model: "whisper-1".into(),
                    ..Default::default()
                }),
                tts: Some(moss_voice::models::SectionInput {
                    kind: moss_voice::models::ProviderKind::Edge,
                    voice: "zh-CN-XiaoxiaoNeural".into(),
                    ..Default::default()
                }),
            },
            &[],
        )
        .unwrap();
    restarted
        .local_save(&serde_json::json!({
            "vad": false,
            "asr": false,
            "tts": false,
        }))
        .unwrap();
    assert_eq!(
        restarted.status()["current_combo_key"],
        serde_json::json!("energy|-|whisper-1|edge/zh-CN-XiaoxiaoNeural@deepseek-chat"),
        "停止态须按当前生效配置下发标准 current_combo_key"
    );
}

#[test]
fn n231_live_current_combo_key_matches_turn_timing_before_and_after_tts_hot_swap() {
    use moss_voice::models::{ModelsInput, ProviderKind, SectionInput};

    let temp = tempfile::tempdir().unwrap();
    let host = std::sync::Arc::new(
        laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
    );
    {
        let db = host.db.lock().unwrap();
        db.set_secret("voice.llm.main", "sk-test-llm", 1.0).unwrap();
        db.set_secret("voice.asr.main", "sk-test-asr", 1.0).unwrap();
        db.set_secret("voice.tts.main", "sk-test-tts", 1.0).unwrap();
    }
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_ws_port = 0;
        s.builtin_http_port = 0;
        s.builtin_local.vad = false;
        s.builtin_local.asr = false;
        s.builtin_local.tts = false;
        s.builtin_models.asr = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "http://127.0.0.1:1/v1/audio/transcriptions".into(),
            model: "whisper-1".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        s.builtin_models.llm = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "http://127.0.0.1:1/v1/chat/completions".into(),
            model: "gpt-4o-mini".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        s.builtin_models.tts = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "http://127.0.0.1:1/v1/audio/speech".into(),
            model: "tts-1".into(),
            voice: "alloy".into(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        Ok(())
    })
    .unwrap();

    let builtin = init(Some(host)).0.unwrap();
    builtin.start().unwrap();

    // 1) 热替换前：运行中 status.current_combo_key 与实时 model_labels / TurnTiming 键完全一致
    let live_labels_before = builtin
        .server
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .model_labels()
        .expect("对话模式必须返回实时 model_labels");
    let before_key = builtin.status()["current_combo_key"]
        .as_str()
        .expect("运行中对话模式必须返回 current_combo_key")
        .to_owned();
    assert_eq!(before_key, "energy|-|whisper-1|tts-1@gpt-4o-mini");
    let timing_before = moss_voice_server::TurnTiming {
        session_id: "s-live".into(),
        device_id: "dev-1".into(),
        at_ms: 1_000,
        turn: 1,
        models: live_labels_before,
        stages: std::collections::BTreeMap::new(),
        tools: vec![],
        outcome: "done".into(),
        voice_to_voice_ms: Some(1_550),
        prompt_tokens: None,
        cached_prompt_tokens: None,
        simulated: false,
    };
    builtin.diagnostics.finish_timing(timing_before);
    assert_eq!(
        builtin.status()["scheme_latencies"][&before_key]["real_samples_ms"],
        serde_json::json!([1_550]),
        "热替换前 TurnTiming 落盘键必须精确命中 status.current_combo_key"
    );

    // 2) 运行中热替换 TTS 为 Edge（显式指向本机关闭端口，避免预热触发外网连接）：
    //    不断服，current_combo_key 立即切到新组合并与下一轮 TurnTiming 对齐
    let swapped = builtin
        .models_save(
            &ModelsInput {
                tts: Some(SectionInput {
                    kind: ProviderKind::Edge,
                    url: "ws://127.0.0.1:1".into(),
                    voice: "zh-CN-XiaoxiaoNeural".into(),
                    speed: Some(1.0),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(swapped["hot_applied"], true);
    assert_eq!(swapped["restarted"], false);
    let after_key = swapped["current_combo_key"]
        .as_str()
        .expect("热替换后 current_combo_key 立即更新")
        .to_owned();
    assert_eq!(
        after_key,
        "energy|-|whisper-1|edge/zh-CN-XiaoxiaoNeural@gpt-4o-mini"
    );
    let live_labels_after = builtin
        .server
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .model_labels()
        .unwrap();
    builtin
        .diagnostics
        .finish_timing(moss_voice_server::TurnTiming {
            session_id: "s-live".into(),
            device_id: "dev-1".into(),
            at_ms: 2_000,
            turn: 2,
            models: live_labels_after,
            stages: std::collections::BTreeMap::new(),
            tools: vec![],
            outcome: "done".into(),
            voice_to_voice_ms: Some(2_420),
            prompt_tokens: None,
            cached_prompt_tokens: None,
            simulated: false,
        });
    assert_eq!(
        builtin.status()["scheme_latencies"][&after_key]["real_samples_ms"],
        serde_json::json!([2_420]),
        "热替换后 TurnTiming 落盘键必须精确命中新的 current_combo_key"
    );

    let _ = builtin.stop();
}

#[test]
fn n231_managed_clone_and_colab_shared_tags_align_combo_keys() {
    use super::scheme_latency::SchemeLatencyStore;
    use moss_voice::managed_gpt_sovits::GptSovitsVariant;
    use moss_voice::models::ProviderKind;

    let temp = tempfile::tempdir().unwrap();
    let host = std::sync::Arc::new(
        laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
    );
    {
        let db = host.db.lock().unwrap();
        db.set_secret("voice.llm.main", "sk-test-llm", 1.0).unwrap();
        db.set_secret("voice.asr.main", "sk-test-asr", 1.0).unwrap();
        db.set_secret(moss_voice::colab::COLAB_SECRET_NAME, "sk-colab", 1.0)
            .unwrap();
    }
    let builtin = init(Some(host)).0.unwrap();

    // 1) 受管 GPT-SoVITS v2ProPlus 与 IndexTTS 2.5：停止态推导与共享标签常量产出的组合键一致
    for (gpt_variant, use_index, expected_tts_tag) in [
        (
            Some(GptSovitsVariant::V2ProPlus),
            false,
            "GPT-SoVITS v2ProPlus",
        ),
        (None, true, BuiltinVoice::MANAGED_INDEXTTS_LABEL),
    ] {
        moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
            s.builtin_colab.enabled = false;
            s.builtin_local.vad = false;
            s.builtin_local.asr = false;
            s.builtin_local.tts = false;
            s.builtin_local.managed_gpt_sovits = gpt_variant;
            s.builtin_local.managed_indextts = use_index;
            s.builtin_models.llm = Some(moss_voice::settings::BuiltinProvider {
                kind: ProviderKind::Openai,
                url: "http://127.0.0.1:1/v1".into(),
                model: "deepseek-chat".into(),
                voice: String::new(),
                prompt_text: String::new(),
                speed: 1.0,
            });
            s.builtin_models.asr = Some(moss_voice::settings::BuiltinProvider {
                kind: ProviderKind::Openai,
                url: "http://127.0.0.1:1/v1".into(),
                model: "whisper-1".into(),
                voice: String::new(),
                prompt_text: String::new(),
                speed: 1.0,
            });
            Ok(())
        })
        .unwrap();

        let stopped_key = builtin.status()["current_combo_key"]
            .as_str()
            .expect("受管克隆停止态必须产出组合键")
            .to_owned();
        let label_key = SchemeLatencyStore::combo_key_from_labels(&[
            "VAD:energy".into(),
            "LLM:deepseek-chat".into(),
            "ASR:whisper-1".into(),
            format!("TTS:{expected_tts_tag}"),
        ])
        .unwrap();
        let shared_tag_key = SchemeLatencyStore::combo_key(
            "energy",
            None,
            "whisper-1",
            BuiltinVoice::managed_clone_model_tag(&builtin.settings().builtin_local).unwrap(),
            "deepseek-chat",
        )
        .unwrap();
        assert_eq!(stopped_key, label_key);
        assert_eq!(shared_tag_key, label_key);
    }

    // 2) Colab 接管：有效 URL 时共享标签组合键一致；非法 URL 时停止态与 active_colab() 一致回退非 Colab
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_local.managed_gpt_sovits = None;
        s.builtin_local.managed_indextts = false;
        s.builtin_colab.enabled = true;
        s.builtin_colab.url = "https://demo.trycloudflare.com".into();
        s.builtin_colab.llm_model = "qwen3-8b".into();
        s.builtin_colab.tts_model = "cosyvoice".into();
        Ok(())
    })
    .unwrap();
    let colab_stopped = builtin.status()["current_combo_key"]
        .as_str()
        .unwrap()
        .to_owned();
    let colab_label_key = SchemeLatencyStore::combo_key_from_labels(&[
        "VAD:energy".into(),
        "LLM:colab/qwen3-8b".into(),
        "ASR:whisper-1".into(),
        "TTS:colab/cosyvoice".into(),
    ])
    .unwrap();
    assert_eq!(colab_stopped, colab_label_key);
    assert_eq!(
        colab_stopped,
        "energy|-|whisper-1|colab/cosyvoice@colab/qwen3-8b"
    );

    // 非法 Colab URL（active_colab() 返回 None）：无其他 TTS 时返回 null，有云端 TTS 时回退非 Colab 组合键
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_colab.url = "http://not-https.invalid".into();
        Ok(())
    })
    .unwrap();
    assert!(
        builtin.status()["current_combo_key"].is_null(),
        "Colab URL 无法规范化且无其他 TTS 时，停止态与运行时均应返回 null"
    );
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_models.tts = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Edge,
            url: "ws://127.0.0.1:1".into(),
            model: String::new(),
            voice: "zh-CN-XiaoxiaoNeural".into(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        Ok(())
    })
    .unwrap();
    assert_eq!(
        builtin.status()["current_combo_key"],
        serde_json::json!("energy|-|whisper-1|edge/zh-CN-XiaoxiaoNeural@deepseek-chat"),
        "Colab URL 无效但存在云端 TTS 时，停止态须回退非 Colab 组合键"
    );
}

#[test]
fn device_control_does_not_resurrect_prefs_when_removed_mid_flight() {
    use std::io::{Read, Write};

    fn mqtt_encode_str(out: &mut Vec<u8>, s: &str) {
        let b = s.as_bytes();
        out.extend_from_slice(&(b.len() as u16).to_be_bytes());
        out.extend_from_slice(b);
    }
    fn mqtt_encode_packet(pkt_type_flags: u8, mut body: Vec<u8>) -> Vec<u8> {
        let mut head = vec![pkt_type_flags];
        let mut n = body.len();
        loop {
            let mut byte = (n & 0x7F) as u8;
            n >>= 7;
            if n > 0 {
                byte |= 0x80;
            }
            head.push(byte);
            if n == 0 {
                break;
            }
        }
        head.append(&mut body);
        head
    }
    fn mqtt_read_publish(stream: &mut std::net::TcpStream) -> serde_json::Value {
        loop {
            let mut first = [0u8; 1];
            stream.read_exact(&mut first).unwrap();
            let (mut len, mut shift) = (0usize, 0);
            loop {
                let mut b = [0u8; 1];
                stream.read_exact(&mut b).unwrap();
                len |= usize::from(b[0] & 0x7F) << shift;
                if b[0] & 0x80 == 0 {
                    break;
                }
                shift += 7;
            }
            let mut body = vec![0u8; len];
            stream.read_exact(&mut body).unwrap();
            if first[0] >> 4 == 3 {
                let tlen = usize::from(u16::from_be_bytes([body[0], body[1]]));
                return serde_json::from_slice(&body[2 + tlen..]).unwrap();
            }
        }
    }
    fn mqtt_publish_json(stream: &mut std::net::TcpStream, payload: &serde_json::Value) {
        let mut body = Vec::new();
        mqtt_encode_str(&mut body, "device-server");
        body.extend_from_slice(&serde_json::to_vec(payload).unwrap());
        stream.write_all(&mqtt_encode_packet(0x30, body)).unwrap();
    }

    let temp = tempfile::tempdir().unwrap();
    let ws_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let http_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mqtt_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let udp_port = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dev_id = "30:ed:a0:a6:b4:99";
    let client_id = "cid-race-remove";
    let mut initial_prefs = std::collections::BTreeMap::new();
    initial_prefs.insert(
        dev_id.to_owned(),
        moss_voice::settings::DeviceHardwarePrefs {
            volume: Some(25),
            ..Default::default()
        },
    );
    moss_voice::settings::save(
        &temp.path().join("settings.json"),
        &moss_voice::VoiceSettings {
            builtin_ws_port: ws_port,
            builtin_http_port: http_port,
            builtin_mqtt_enabled: true,
            builtin_mqtt_port: mqtt_port,
            builtin_udp_port: udp_port,
            builtin_device_prefs: initial_prefs,
            ..Default::default()
        },
    )
    .unwrap();
    let host = std::sync::Arc::new(
        laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
    );
    let builtin = std::sync::Arc::new(init(Some(host)).0.unwrap());
    builtin.start().unwrap();

    // 先跑一次 OTA 登记并允许设备，再取常连 token
    let http = reqwest::blocking::Client::new();
    let ota_url = format!("http://127.0.0.1:{http_port}/xiaozhi/ota/");
    let _ = http
        .post(&ota_url)
        .header("Device-Id", dev_id)
        .header("Client-Id", client_id)
        .json(&serde_json::json!({"application": {"version": "2.0.5"}}))
        .send()
        .unwrap();
    builtin.set_device_status(dev_id, "allowed").unwrap();
    let ota_body: serde_json::Value = http
        .post(&ota_url)
        .header("Device-Id", dev_id)
        .header("Client-Id", client_id)
        .json(&serde_json::json!({"application": {"version": "2.0.5"}}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let token = ota_body["mqtt"]["password"].as_str().unwrap().to_owned();

    let mut stream = std::net::TcpStream::connect(("127.0.0.1", mqtt_port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut conn = Vec::new();
    mqtt_encode_str(&mut conn, "MQTT");
    conn.extend_from_slice(&[4, 0xC2, 0, 30]);
    mqtt_encode_str(&mut conn, client_id);
    mqtt_encode_str(&mut conn, dev_id);
    mqtt_encode_str(&mut conn, &token);
    stream.write_all(&mqtt_encode_packet(0x10, conn)).unwrap();
    let mut connack = [0u8; 4];
    stream.read_exact(&mut connack).unwrap();
    assert_eq!(connack[0], 0x20);

    // 完成 initialize + tools/list + 历史 25% 音量重放握手
    let init_msg = mqtt_read_publish(&mut stream);
    mqtt_publish_json(
        &mut stream,
        &serde_json::json!({
            "type": "mcp",
            "payload": {"jsonrpc": "2.0", "id": init_msg["payload"]["id"], "result": {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}}
        }),
    );
    let _inited = mqtt_read_publish(&mut stream);
    let list_msg = mqtt_read_publish(&mut stream);
    mqtt_publish_json(
        &mut stream,
        &serde_json::json!({
            "type": "mcp",
            "payload": {"jsonrpc": "2.0", "id": list_msg["payload"]["id"], "result": {"tools": [
                {"name": "self.audio_speaker.set_volume", "description": "音量", "inputSchema": {"type": "object", "properties": {"volume": {"type": "integer"}}}}
            ]}}
        }),
    );
    let _replay_vol = mqtt_read_publish(&mut stream);
    let _replay_status = mqtt_read_publish(&mut stream);

    // 线程 A 发起阻塞等待确认的调音量（85%）；设备收到请求后，主线程先 remove_device 清空库与偏好，设备随即回包成功
    let builtin_for_req = builtin.clone();
    let req_thread = std::thread::spawn(move || {
        builtin_for_req.device_request(
            dev_id,
            "set_volume",
            Some(&serde_json::json!({"volume": 85})),
        )
    });

    let control_call = mqtt_read_publish(&mut stream);
    assert_eq!(
        control_call["payload"]["params"]["name"],
        "self.audio_speaker.set_volume"
    );
    let call_id = control_call["payload"]["id"].clone();

    // 在途等待期间移除设备，随后回包触发 request_confirmed 完成
    builtin.remove_device(dev_id).unwrap();
    mqtt_publish_json(
        &mut stream,
        &serde_json::json!({
            "type": "mcp",
            "payload": {"jsonrpc": "2.0", "id": call_id, "result": {"content": [{"type": "text", "text": "true"}]}}
        }),
    );
    let _ = req_thread.join().unwrap();

    let prefs_after = moss_voice::settings::load(&builtin.settings_file()).builtin_device_prefs;
    assert!(
        !prefs_after.contains_key(dev_id),
        "在途控制返回时若设备已被移除，不得在 settings.json 中复活孤儿偏好：{prefs_after:?}"
    );
    drop(stream);
    let _ = builtin.stop();
}

#[test]
fn c2_1_jev_feedback_status_matches_laser_api_across_relay_edit_and_deepseek_switch() {
    use moss_voice::models::{ProviderKind, SectionInput};

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(Arc::clone(&host))).0.unwrap();

    let get_jev_status = || -> serde_json::Value {
        let raw = host
            .api_service
            .handle_http(b"GET /api/jev/status HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        let text = String::from_utf8_lossy(&raw);
        let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        serde_json::from_str::<serde_json::Value>(body).unwrap()["result"].clone()
    };

    // 1) 配置官方 OpenRouter Jev（1.14）并开启加工反馈
    let st_or = builtin
        .jev_save(
            Some(&serde_json::json!({
                "profile_id": "default",
                "name": "OpenRouter 官方",
                "url": "https://openrouter.ai/api/alpha/decisions",
                "api_key": "sk-or-initial-secret",
                "model": "typesafe/jev-1.14",
                "voice_enabled": true,
                "feedback_enabled": true
            })),
            false,
        )
        .unwrap();
    assert_eq!(st_or["jev"]["feedback_ready"], true, "{}", st_or["jev"]);
    assert_eq!(
        st_or["jev"]["feedback_model"], "typesafe/jev-1.14",
        "{}",
        st_or["jev"]
    );
    let api_or = get_jev_status();
    assert_eq!(api_or["configured"], true, "{api_or}");
    assert_eq!(api_or["model"], "typesafe/jev-1.14", "{api_or}");

    // 2) 把这唯一一套官方 OpenRouter 条目直接改址为自定义中转：必须清理残留的旧 jev_api_key，且两端同步报未就绪
    let st_relay = builtin
        .jev_save(
            Some(&serde_json::json!({
                "profile_id": "default",
                "name": "改为中转",
                "url": "https://jev-relay.example.test/v1/decisions",
                "api_key": "sk-relay-only-secret",
                "model": "typesafe/jev-1.14",
                "voice_enabled": true,
                "feedback_enabled": true
            })),
            false,
        )
        .unwrap();
    assert_eq!(
        host.db.lock().unwrap().get_secret("jev_api_key").unwrap(),
        None,
        "将唯一官方 OpenRouter 条目改为自定义中转后，不得残留旧 jev_api_key"
    );
    assert_eq!(
        st_relay["jev"]["feedback_ready"], false,
        "{}",
        st_relay["jev"]
    );
    assert!(
        st_relay["jev"]["feedback_reason"]
            .as_str()
            .unwrap_or("")
            .contains("官方 TypeSafe / OpenRouter"),
        "{}",
        st_relay["jev"]
    );
    assert!(!st_relay.to_string().contains("sk-or-initial-secret"));
    assert!(!st_relay.to_string().contains("sk-relay-only-secret"));
    let api_relay = get_jev_status();
    assert_eq!(api_relay["configured"], false, "{api_relay}");

    // 3) 在大模型里先存 OpenRouter，再新增并切到 DeepSeek 作为激活大模型：两端统一按同一解析器复用 OpenRouter LLM 密钥
    builtin
        .models_save(
            &moss_voice::models::ModelsInput {
                llm: Some(SectionInput {
                    profile_id: "or-llm".into(),
                    name: "OpenRouter LLM".into(),
                    kind: ProviderKind::Openai,
                    url: "https://openrouter.ai/api/v1".into(),
                    api_key: "sk-or-llm-shared-secret".into(),
                    model: "openai/gpt-4o-mini".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    builtin
        .models_save(
            &moss_voice::models::ModelsInput {
                llm: Some(SectionInput {
                    profile_id: "deepseek".into(),
                    active_profile: "deepseek".into(),
                    name: "DeepSeek".into(),
                    kind: ProviderKind::Openai,
                    url: "https://api.deepseek.com/v1".into(),
                    api_key: "sk-deepseek-secret".into(),
                    model: "deepseek-chat".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    let st_ds = builtin.status();
    assert_eq!(
        st_ds["jev"]["openrouter_llm_key_set"], true,
        "{}",
        st_ds["jev"]
    );
    assert_eq!(st_ds["jev"]["feedback_ready"], true, "{}", st_ds["jev"]);
    assert_eq!(
        st_ds["jev"]["feedback_source"], "openrouter_llm_reuse",
        "{}",
        st_ds["jev"]
    );
    assert!(!st_ds.to_string().contains("sk-or-llm-shared-secret"));
    assert!(!st_ds.to_string().contains("sk-deepseek-secret"));
    let api_ds = get_jev_status();
    assert_eq!(api_ds["configured"], true, "{api_ds}");
    assert_eq!(api_ds["source"], "openrouter_llm_reuse", "{api_ds}");
    assert!(!api_ds.to_string().contains("sk-or-llm-shared-secret"));

    // 4) 删除 OpenRouter LLM 条目（只剩 DeepSeek）：两端同步变为未就绪
    builtin
        .models_save(
            &moss_voice::models::ModelsInput {
                llm: Some(SectionInput {
                    delete_profile_id: "or-llm".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    let st_only_ds = builtin.status();
    assert_eq!(
        st_only_ds["jev"]["openrouter_llm_key_set"], false,
        "{}",
        st_only_ds["jev"]
    );
    assert_eq!(
        st_only_ds["jev"]["feedback_ready"], false,
        "{}",
        st_only_ds["jev"]
    );
    let api_only_ds = get_jev_status();
    assert_eq!(api_only_ds["configured"], false, "{api_only_ds}");
}

#[test]
fn d3_speaker_manage_sessions_include_device_name() {
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let ws_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let http_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let voice_settings = moss_voice::VoiceSettings {
        builtin_ws_port: ws_port,
        builtin_http_port: http_port,
        ..Default::default()
    };
    moss_voice::settings::save(&temp.path().join("settings.json"), &voice_settings).unwrap();

    let builtin = init(Some(host.clone())).0.unwrap();
    let started = builtin.start().unwrap();
    assert_eq!(started["running"], true);

    // 预先登记并允许设备，再给它设置备注名；建立真实 WebSocket 会话后检查声纹会话列表是否带出备注名
    let dev_id = "aa:bb:cc:dd:ee:01";
    let client_id = "client-d3-speaker";
    let registry = DbRegistry {
        db: host.db.clone(),
        host: host.clone(),
        settings_file: builtin.settings_file(),
        chat_log_enabled: builtin.debug_trace_enabled.clone(),
        chat_log_epoch: builtin.chat_log_epoch.clone(),
    };
    let visit = DeviceVisit {
        device_id: dev_id.into(),
        client_id: client_id.into(),
        model: "esp32".into(),
        firmware_version: "1.0.0".into(),
        ip: "127.0.0.1".into(),
    };
    assert_eq!(registry.seen(&visit).unwrap(), DeviceStatus::Pending);
    builtin.set_device_status(dev_id, "allowed").unwrap();
    builtin.rename_device(dev_id, "工作间小智").unwrap();
    let token = {
        let db = host.db.lock().unwrap();
        db.get_secret("voice.builtin.device_token")
            .unwrap()
            .unwrap_or_default()
    };

    let mut stream = TcpStream::connect(("127.0.0.1", ws_port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    let mut req = format!(
        "GET /ws HTTP/1.1\r\n\
         Host: 127.0.0.1:{ws_port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\
         Device-Id: {dev_id}\r\n\
         Client-Id: {client_id}\r\n\
         Protocol-Version: 1\r\n"
    );
    if !token.is_empty() {
        req.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    let mut resp_buf = [0u8; 512];
    let n = stream.read(&mut resp_buf).unwrap();
    let resp_text = String::from_utf8_lossy(&resp_buf[..n]);
    assert!(
        resp_text.starts_with("HTTP/1.1 101"),
        "WebSocket 握手应成功：{resp_text}"
    );

    // 发送客户端 masked hello 文本帧（RFC 6455）
    let hello = br#"{"type":"hello","version":1,"transport":"websocket","audio_params":{"format":"opus","sample_rate":16000,"channels":1,"frame_duration":60}}"#;
    let mask = [0x12u8, 0x34, 0x56, 0x78];
    let mut frame = Vec::with_capacity(8 + hello.len());
    frame.push(0x81);
    if hello.len() < 126 {
        frame.push(0x80 | (hello.len() as u8));
    } else {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(hello.len() as u16).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (i, b) in hello.iter().enumerate() {
        frame.push(b ^ mask[i % 4]);
    }
    stream.write_all(&frame).unwrap();

    // 等待会话登记进入 speaker_manage.sessions
    let mut sessions = Vec::new();
    for _ in 0..40 {
        let view = builtin
            .speaker_manage(&serde_json::json!({"action": "status"}))
            .unwrap();
        let arr = view["sessions"].as_array().cloned().unwrap_or_default();
        if !arr.is_empty() {
            sessions = arr;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(sessions.len(), 1, "应存在 1 条在线设备会话");
    assert_eq!(sessions[0]["device_id"], dev_id);
    assert_eq!(
        sessions[0]["name"], "工作间小智",
        "声纹会话列表必须附带设备备注名：{}",
        sessions[0]
    );

    drop(stream);
    builtin.stop();
}

#[test]
fn f9_local_jev_uninstalled_status_matches_between_voice_and_api() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(Arc::clone(&host))).0.unwrap();

    // 选择本地 Jev 模型，但磁盘未下载模型文件
    let mut voice_settings = moss_voice::VoiceSettings::default();
    voice_settings.builtin_local.jev_model = "onejev_1_6_4b".into();
    moss_voice::settings::save_with_jev_feedback(
        &temp.path().join("settings.json"),
        &voice_settings,
        Some(true),
    )
    .unwrap();

    let voice_status = builtin.status();
    let raw = host
        .api_service
        .handle_http(b"GET /api/jev/status HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    let text = String::from_utf8_lossy(&raw);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    let api_status = serde_json::from_str::<serde_json::Value>(body).unwrap()["result"].clone();

    assert_eq!(
        voice_status["jev"]["feedback_ready"], false,
        "{}",
        voice_status["jev"]
    );
    assert_eq!(api_status["configured"], false, "{api_status}");
    assert_eq!(
        voice_status["jev"]["feedback_reason"], api_status["reason"],
        "语音中心与 /api/jev/status 的未安装原因必须一致：voice={}, api={api_status}",
        voice_status["jev"]
    );
    assert_eq!(
        api_status["reason"], "本地 Jev 模型尚未下载",
        "{api_status}"
    );
}

/// `laser-runtime` 判断本地 Jev 是否已下载用的是自己抄的一份文件清单（激光域不能依赖语音域）；
/// 这里按 `moss_voice::local_models` 的真实清单逐个建（稀疏）文件，要求两边对“已装好”和“缺任一文件”判断一致，
/// 以后语音侧改了模型文件而激光侧没同步时这条测试会失败。
#[test]
fn local_jev_install_manifest_matches_moss_voice_model_specs() {
    use laser_runtime::jev_feedback::{
        LOCAL_LAYA_JEV_MODEL, LOCAL_ONEJEV_0_8B_MODEL, LOCAL_ONEJEV_4B_MODEL,
        LOCAL_ONEJEV_9B_MODEL, is_local_jev_model_installed_in_root,
    };
    use moss_voice::local_models::{install_path, installed, installed_rel_path, spec};

    for id in [
        LOCAL_ONEJEV_0_8B_MODEL,
        LOCAL_ONEJEV_4B_MODEL,
        LOCAL_ONEJEV_9B_MODEL,
        LOCAL_LAYA_JEV_MODEL,
    ] {
        let model = spec(id).unwrap_or_else(|| panic!("moss-voice 没有模型 {id}"));
        let root = tempfile::tempdir().unwrap();
        let dir = install_path(root.path(), model);
        let mut files = vec![(dir.join(installed_rel_path(model.path)), model.size)];
        files.extend(
            model
                .extras
                .iter()
                .map(|extra| (dir.join(installed_rel_path(extra.path)), extra.size)),
        );
        for (path, size) in &files {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::File::create(path).unwrap().set_len(*size).unwrap();
        }
        for item in model.required {
            let path = dir.join(item);
            if !path.exists() {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::File::create(&path).unwrap().set_len(1).unwrap();
            }
        }
        assert!(
            installed(root.path(), model),
            "{id}: 按语音侧清单建好的文件应算已安装"
        );
        assert!(
            is_local_jev_model_installed_in_root(root.path(), id),
            "{id}: 激光侧清单与语音侧不一致（语音侧算已装好，激光侧不认）"
        );
        for (path, size) in &files {
            std::fs::remove_file(path).unwrap();
            assert!(
                !installed(root.path(), model),
                "{id}: 缺 {path:?} 语音侧应判未安装"
            );
            assert!(
                !is_local_jev_model_installed_in_root(root.path(), id),
                "{id}: 缺 {path:?} 时激光侧仍判已安装，清单漏了这个文件"
            );
            std::fs::File::create(path).unwrap().set_len(*size).unwrap();
        }
    }
}
