use super::*;

#[test]
fn n59_role_settings_apply_without_restart_and_spoken_switch_is_saved() {
    let server_ids: Vec<&str> = moss_voice_server::persona::BUILTINS
        .iter()
        .map(|b| b.id)
        .collect();
    assert_eq!(
        server_ids,
        moss_voice::settings::BUILTIN_PERSONA_IDS,
        "settings and server role lists must match"
    );

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    assert_eq!(
        builtin.persona.system_prompt(),
        moss_voice_server::conversation::DEFAULT_SYSTEM_PROMPT
    );

    let saved = builtin
                .local_save(&serde_json::json!({
                    "custom_personas": [{"id": "custom_a1", "name": " 老师傅 ", "prompt": "话少，先说结论"}],
                    "persona_style": "custom_a1",
                }))
                .unwrap();
    assert_eq!(saved["local"]["settings"]["persona_style"], "custom_a1");
    assert_eq!(
        saved["local"]["settings"]["custom_personas"][0]["name"],
        "老师傅"
    );
    assert!(
        builtin
            .persona
            .system_prompt()
            .contains("当前说话角色：老师傅"),
        "UI save applies to the running role at once"
    );

    assert!(
        builtin
            .local_save(&serde_json::json!({"persona_style": "custom_zz"}))
            .is_err()
    );
    assert!(builtin
                .local_save(&serde_json::json!({"custom_personas": [{"id": "custom_a1", "name": "老师傅", "prompt": "直接发 G1 X10"}]}))
                .is_err());
    assert_eq!(
        builtin.settings().builtin_local.persona_style,
        "custom_a1",
        "rejected saves change nothing"
    );

    // Spoken switch goes through the same settings file.
    // n75：旧叫法“任务简报”换到合并后的 MOSS
    assert_eq!(builtin.persona.switch("任务简报").unwrap(), "MOSS");
    assert_eq!(
        builtin.settings().builtin_local.persona_style,
        "moss_station"
    );
    // n75：“附把握和风险”开关所有角色可用，界面保存立即生效、不重启服务
    let saved = builtin
        .local_save(&serde_json::json!({"persona_risk_notes": true}))
        .unwrap();
    assert_eq!(saved["hot_applied"], true);
    assert_eq!(saved["restarted"], false);
    assert_eq!(saved["local"]["settings"]["persona_risk_notes"], true);
    assert!(builtin.persona.system_prompt().contains("把握较大"));
    let cleared_risk = builtin
        .local_save(&serde_json::json!({"persona_risk_notes": false}))
        .unwrap();
    assert_eq!(cleared_risk["hot_applied"], true);
    assert!(!builtin.persona.system_prompt().contains("把握较大"));

    // Deleting the active custom role falls back to the default role.
    builtin
        .local_save(&serde_json::json!({"persona_style": "custom_a1"}))
        .unwrap();
    let removed = builtin
        .local_save(&serde_json::json!({"custom_personas": []}))
        .unwrap();
    assert_eq!(removed["local"]["settings"]["persona_style"], "workshop");
    assert_eq!(
        builtin.persona.system_prompt(),
        moss_voice_server::conversation::DEFAULT_SYSTEM_PROMPT
    );

    // A spoken switch to a role the UI just deleted on disk fails instead of claiming success.
    builtin
                .local_save(&serde_json::json!({"custom_personas": [{"id": "custom_b1", "name": "守门员", "prompt": "话少"}]}))
                .unwrap();
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.custom_personas.clear();
        Ok(())
    })
    .unwrap();
    assert!(builtin.persona.switch("守门员").is_err());
    assert_eq!(
        builtin.persona.config(),
        persona_config(&builtin.settings().builtin_local)
    );

    // UI saves and spoken switches racing each other leave the running role equal to the file.
    std::thread::scope(|scope| {
        let ui = &builtin;
        scope.spawn(move || {
                    for (i, style) in ["moss_station", "moss_risk", "beginner_guide"].iter().cycle().take(15).enumerate() {
                        ui.local_save(&serde_json::json!({"persona_style": style, "persona_prompt": format!("背景{i}")})).unwrap();
                    }
                });
        let voice = &builtin;
        scope.spawn(move || {
            for name in ["守夜", "任务简报", "冷面幽默"].iter().cycle().take(15) {
                voice.persona.switch(name).unwrap();
            }
        });
    });
    assert_eq!(
        builtin.persona.config(),
        persona_config(&builtin.settings().builtin_local)
    );
}

#[test]
fn local_laya_device_selection_lifecycle_and_jev_save_preserve_local_routing() {
    assert_eq!(
        BuiltinVoice::select_laya_device(true, false, None),
        "cuda:0"
    );
    assert_eq!(BuiltinVoice::select_laya_device(true, true, None), "cuda:0");
    assert_eq!(BuiltinVoice::select_laya_device(false, true, None), "mps");
    assert_eq!(BuiltinVoice::select_laya_device(false, false, None), "cpu");
    assert_eq!(
        BuiltinVoice::select_laya_device(false, true, Some(" cuda:1 ")),
        "cuda:1"
    );
    assert_eq!(
        BuiltinVoice::select_laya_device(true, false, Some("   ")),
        "cuda:0"
    );
    assert!(!BuiltinVoice::probe_laya_cuda_available(
        std::path::Path::new("nonexistent-python"),
        true
    ));
    assert!(!BuiltinVoice::probe_laya_cuda_available(
        std::path::Path::new("nonexistent-python"),
        false
    ));
    assert!(!BuiltinVoice::probe_laya_mps_available(
        std::path::Path::new("nonexistent-python"),
        true
    ));
    assert!(!BuiltinVoice::probe_laya_mps_available(
        std::path::Path::new("nonexistent-python"),
        false
    ));

    let temp = tempfile::tempdir().unwrap();
    let fake_install = |model_id: &str| {
        let spec = local_models::spec(model_id).unwrap();
        let dir = temp.path().join("models").join(model_id);
        for (rel, len) in std::iter::once((spec.path, spec.size))
            .chain(spec.extras.iter().map(|e| (e.path, e.size)))
        {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::File::create(&p).unwrap().set_len(len).unwrap();
        }
    };
    fake_install("laya_multilingual");
    fake_install("onejev_1_6_0_8b");
    fake_install("onejev_1_6_4b");

    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let mut voice_settings = moss_voice::VoiceSettings {
        mode: VoiceMode::Official,
        ..Default::default()
    };
    voice_settings.builtin_local.jev_model = "laya_multilingual".into();
    voice_settings.builtin_local.jev_filter_enabled = true;
    moss_voice::settings::save_with_jev_feedback(
        &temp.path().join("settings.json"),
        &voice_settings,
        Some(false),
    )
    .unwrap();

    let builtin = init(Some(host.clone())).0.unwrap();
    assert!(builtin.should_run_local_laya());
    assert!(!builtin.should_run_local_laya_for_feedback());
    assert!(builtin.status()["local"]["onejev_env"]["accelerator"].is_string());
    assert!(builtin.status()["local"]["onejev_env"]["accelerator_label"].is_string());
    assert!(builtin.status()["local"]["laya_env"]["accelerator"].is_string());

    // 可在本地 OneJev 0.8B / 4B / 9B 与 Laya 之间自由切换（未安装的 9B 在启用时会给出明确下载提示）
    assert!(
        builtin
            .precheck_jev_save_input(
                Some(&serde_json::json!({
                    "model": "onejev_1_6_9b",
                    "voice_enabled": true,
                })),
                false,
                &ModelsInput::default(),
                &[],
            )
            .is_err(),
        "未下载的 OneJev 9B 不允许直接作为启用态保存"
    );
    let switched_onejev = builtin
        .local_save(&serde_json::json!({
            "jev_filter_enabled": true,
            "jev_model": "onejev_1_6_4b",
        }))
        .unwrap();
    assert_eq!(switched_onejev["jev"]["model"], "onejev_1_6_4b");
    assert_eq!(
        switched_onejev["jev"]["endpoint"],
        moss_voice::models::DEFAULT_LOCAL_LAYA_DECISIONS_URL
    );
    assert_eq!(switched_onejev["jev"]["local_installed"], true);
    assert_eq!(switched_onejev["local"]["jev_key_configured"], true);
    assert!(builtin.should_run_local_laya());

    // 本地 Jev 实际运行情况：已下载已启用但未拉起 → stopped；在途启动 → starting；
    // 后台启动失败 → failed 并带原因；切到云端模型 → cloud（2026-11-07）
    let runtime = |b: &BuiltinVoice| b.status()["local"]["jev_runtime"].clone();
    assert_eq!(runtime(&builtin)["model"], "onejev_1_6_4b");
    assert_eq!(runtime(&builtin)["state"], "stopped");
    {
        let mut runner = builtin.laya.lock().unwrap();
        runner.starting_model = Some("onejev_1_6_4b".to_owned());
        runner.starting_cancel = Some(Arc::new(std::sync::atomic::AtomicBool::new(false)));
    }
    assert_eq!(runtime(&builtin)["state"], "starting");
    {
        let mut runner = builtin.laya.lock().unwrap();
        runner.starting_model = None;
        runner.starting_cancel = None;
        runner.last_failure = Some(("onejev_1_6_4b".to_owned(), "OneJev 模型加载超时".to_owned()));
    }
    assert_eq!(runtime(&builtin)["state"], "failed");
    assert_eq!(runtime(&builtin)["error"], "OneJev 模型加载超时");
    builtin.laya.lock().unwrap().last_failure =
        Some(("onejev_1_6_0_8b".to_owned(), "别的档位的旧失败".to_owned()));
    assert_eq!(
        runtime(&builtin)["state"],
        "stopped",
        "其他档位的失败不串到当前模型"
    );
    builtin.laya.lock().unwrap().last_failure = None;
    let cpu_gpu = moss_voice::onejev::expected_gpu(builtin.models.root_for("onejev_1_6_4b"));
    assert_eq!(
        runtime(&builtin)["notice"].as_str(),
        moss_voice::onejev::local_jev_budget("onejev_1_6_4b", cpu_gpu)
            .unwrap()
            .notice
    );

    // 切回 laya_multilingual 继续验证免密钥与备用密钥共存
    builtin
        .local_save(&serde_json::json!({
            "jev_filter_enabled": true,
            "jev_model": "laya_multilingual",
        }))
        .unwrap();

    // 省略 model 且无 OpenRouter API Key：保留 laya_multilingual，并允许单独开启加工反馈、关闭语音筛选
    builtin
        .precheck_jev_save_input(
            Some(&serde_json::json!({
                "voice_enabled": false,
                "feedback_enabled": true,
            })),
            false,
            &ModelsInput::default(),
            &[],
        )
        .unwrap();

    let saved_feedback_only = builtin
        .jev_save(
            Some(&serde_json::json!({
                "voice_enabled": false,
                "feedback_enabled": true,
            })),
            false,
        )
        .unwrap();
    assert_eq!(saved_feedback_only["jev"]["model"], "laya_multilingual");
    assert_eq!(saved_feedback_only["jev"]["voice_enabled"], false);
    assert_eq!(saved_feedback_only["jev"]["feedback_enabled"], true);
    assert!(
        builtin.should_run_local_laya_for_feedback(),
        "仅开启加工反馈且非内置语音模式时，应用启动也应拉起本地 Jev 服务"
    );

    // 录入备用 OpenRouter 密钥但不传/不改本地模型：写入密钥且不覆盖本地路由
    let saved_backup_key = builtin
        .jev_save(
            Some(&serde_json::json!({
                "api_key": "sk-or-backup-only",
                "model": "",
            })),
            false,
        )
        .unwrap();
    assert_eq!(saved_backup_key["jev"]["model"], "laya_multilingual");
    assert_eq!(saved_backup_key["jev"]["feedback_enabled"], true);
    assert_eq!(
        host.db
            .lock()
            .unwrap()
            .get_secret("jev_api_key")
            .unwrap()
            .as_deref(),
        Some("sk-or-backup-only")
    );

    // 删除未激活的 onejev_1_6_0_8b 不递增当前运行代次；切换到 onejev_1_6_4b 后删除闲置 laya_multilingual 也不误停当前网关
    let gen_before = builtin.laya.lock().unwrap().generation;
    builtin.model_delete("onejev_1_6_0_8b").unwrap();
    assert_eq!(builtin.laya.lock().unwrap().generation, gen_before);
    builtin
        .local_save(&serde_json::json!({
            "jev_filter_enabled": true,
            "jev_model": "onejev_1_6_4b",
        }))
        .unwrap();
    let gen_on_onejev = builtin.laya.lock().unwrap().generation;
    // 2026-11-07：删除 Laya 时连同 MOSS 创建（带标记）的虚拟环境与 tmp 一起删
    let laya_root = temp.path().join("laya-env");
    std::fs::create_dir_all(laya_root.join(".venv").join("bin")).unwrap();
    std::fs::write(
        laya_root
            .join(".venv")
            .join(moss_voice::laya_env::MANAGED_MARKER),
        b"",
    )
    .unwrap();
    std::fs::create_dir_all(laya_root.join("tmp")).unwrap();
    *builtin.laya_root_for_test.lock().unwrap() = Some(laya_root.clone());
    assert_eq!(builtin.status()["local"]["laya_setup"]["state"], "idle");
    builtin.model_delete("laya_multilingual").unwrap();
    assert!(
        !laya_root.exists(),
        "MOSS 创建的 Laya 虚拟环境随模型一起删除"
    );
    assert_eq!(
        builtin.laya.lock().unwrap().generation,
        gen_on_onejev,
        "运行 onejev_1_6_4b 时删除闲置 laya_multilingual 不得误停当前 Jev 进程"
    );
    // 当反馈关闭、仅语音筛选开启时：原地重启（keep_local_jev=true）不打断在途预热，完整停止（false）才回收
    builtin
        .jev_save(
            Some(&serde_json::json!({
                "voice_enabled": true,
                "feedback_enabled": false,
                "model": "onejev_1_6_4b",
            })),
            false,
        )
        .unwrap();
    let in_flight_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let mut runner = builtin.laya.lock().unwrap();
        runner.starting_model = Some("onejev_1_6_4b".to_owned());
        runner.starting_cancel = Some(in_flight_cancel.clone());
    }
    let gen_keep = builtin.laya.lock().unwrap().generation;
    builtin.stop_locked_inner(true);
    assert!(!in_flight_cancel.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(builtin.laya.lock().unwrap().generation, gen_keep);
    builtin.stop_locked_inner(false);
    assert!(in_flight_cancel.load(std::sync::atomic::Ordering::SeqCst));
    assert!(builtin.laya.lock().unwrap().generation > gen_keep);

    // 删除正在后台加载权重的模型时：必须先置位取消并等待 jev_start_lock 释放，才允许删除磁盘目录
    let bg_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let bg_cleaned_before_delete = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let mut runner = builtin.laya.lock().unwrap();
        runner.starting_model = Some("onejev_1_6_4b".to_owned());
        runner.starting_cancel = Some(bg_cancel.clone());
    }
    let start_lock_clone = builtin.jev_start_lock.clone();
    let model_dir_check = builtin.models.path_if_installed("onejev_1_6_4b").unwrap();
    let cancel_for_bg = bg_cancel.clone();
    let cleaned_flag = bg_cleaned_before_delete.clone();
    let lock_acquired = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let lock_acquired_bg = lock_acquired.clone();
    let bg_worker = std::thread::spawn(move || {
        let _g = start_lock_clone.lock().unwrap();
        lock_acquired_bg.store(true, std::sync::atomic::Ordering::SeqCst);
        while !cancel_for_bg.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        // 在释放 jev_start_lock 前，模型权重目录必须尚未被删除（Windows 下否则触发共享冲突）
        if model_dir_check.exists() {
            cleaned_flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });
    while !lock_acquired.load(std::sync::atomic::Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let gen_before_del = builtin.laya.lock().unwrap().generation;
    builtin.model_delete("onejev_1_6_4b").unwrap();
    bg_worker.join().unwrap();
    assert!(bg_cleaned_before_delete.load(std::sync::atomic::Ordering::SeqCst));
    assert!(builtin.laya.lock().unwrap().generation > gen_before_del);
    assert!(builtin.models.path_if_installed("onejev_1_6_4b").is_none());

    // 先切回 off 触发非阻塞取消（starting_model -> cancelling_model），紧接着删 onejev_1_6_9b 也必须等 jev_start_lock 释放
    fake_install("onejev_1_6_9b");
    let cancel_9b = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let mut runner = builtin.laya.lock().unwrap();
        runner.starting_model = Some("onejev_1_6_9b".to_owned());
        runner.starting_cancel = Some(cancel_9b.clone());
    }
    let lock_9b = builtin.jev_start_lock.clone();
    let dir_9b_check = builtin.models.path_if_installed("onejev_1_6_9b").unwrap();
    let survived_until_unlock = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let survived_bg = survived_until_unlock.clone();
    let locked_9b = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let locked_9b_bg = locked_9b.clone();
    let cancel_9b_bg = cancel_9b.clone();
    let worker_9b = std::thread::spawn(move || {
        let _g = lock_9b.lock().unwrap();
        locked_9b_bg.store(true, std::sync::atomic::Ordering::SeqCst);
        while !cancel_9b_bg.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        if dir_9b_check.exists() {
            survived_bg.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });
    while !locked_9b.load(std::sync::atomic::Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    builtin
        .local_save(&serde_json::json!({
            "jev_filter_enabled": false,
            "jev_model": "typesafe/jev-latest",
        }))
        .unwrap();
    assert_eq!(
        builtin.laya.lock().unwrap().cancelling_model.as_deref(),
        Some("onejev_1_6_9b")
    );
    builtin.model_delete("onejev_1_6_9b").unwrap();
    worker_9b.join().unwrap();
    assert!(survived_until_unlock.load(std::sync::atomic::Ordering::SeqCst));
    assert!(builtin.laya.lock().unwrap().cancelling_model.is_none());
    assert!(builtin.models.path_if_installed("onejev_1_6_9b").is_none());

    assert!(parse_abs_env_path(None).is_none());
    assert!(parse_abs_env_path(Some(std::ffi::OsStr::new(""))).is_none());
    assert!(parse_abs_env_path(Some(std::ffi::OsStr::new("   "))).is_none());
    assert!(parse_abs_env_path(Some(std::ffi::OsStr::new("relative/laya"))).is_none());
    let abs_sample = std::env::temp_dir().join("moss-laya-sample");
    let abs_padded = format!("  {}  ", abs_sample.display());
    assert_eq!(
        parse_abs_env_path(Some(std::ffi::OsStr::new(&abs_padded))),
        Some(abs_sample.clone())
    );
    assert!(parse_non_empty_env_path(None).is_none());
    assert!(parse_non_empty_env_path(Some(std::ffi::OsStr::new("  "))).is_none());
    assert_eq!(
        parse_non_empty_env_path(Some(std::ffi::OsStr::new("  python3  "))),
        Some(std::path::PathBuf::from("python3"))
    );

    if moss_laya_root_env().is_none() && moss_laya_python_env().is_none() {
        let (laya_root, laya_py) = BuiltinVoice::resolve_laya_python();
        let tmp = std::env::temp_dir();
        assert!(
            !laya_root.starts_with(&tmp) && !laya_py.starts_with(&tmp),
            "resolve_laya_python must never probe world-writable temp_dir"
        );
    }
    let saved_speed = builtin
        .local_save(&serde_json::json!({ "tts_speed": 1.25 }))
        .unwrap();
    assert_eq!(saved_speed["local"]["settings"]["tts_speed"], 1.25);
    assert_eq!(saved_speed["hot_applied"], false);

    builtin
        .precheck_jev_save_input(
            Some(&serde_json::json!({
                "voice_enabled": false,
                "feedback_enabled": false,
            })),
            false,
            &ModelsInput::default(),
            &[],
        )
        .unwrap();
    let turned_off = builtin
        .jev_save(
            Some(&serde_json::json!({
                "voice_enabled": false,
                "feedback_enabled": false,
            })),
            false,
        )
        .unwrap();
    assert_eq!(turned_off["jev"]["voice_enabled"], false);
    assert_eq!(turned_off["jev"]["feedback_enabled"], false);
    assert!(builtin.laya.lock().unwrap().generation > gen_before);
}

#[test]
fn probe_laya_http_rejects_non_http_tcp_listener_and_accepts_http() {
    use std::io::{Read, Write};
    let non_http = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let non_http_addr = non_http.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = non_http.accept() {
            let mut buf = [0u8; 128];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(b"NOT_HTTP_BANNER\r\n");
        }
    });
    assert!(
        probe_local_jev_health_model(non_http_addr, std::time::Duration::from_millis(200))
            .is_none()
    );

    for bad_http in [
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nnot found".as_slice(),
                b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 5\r\n\r\nerror".as_slice(),
                b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 13\r\n\r\n<html></html>".as_slice(),
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 18\r\n\r\n{\"status\":\"error\"}".as_slice(),
            ] {
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let addr = listener.local_addr().unwrap();
                let reply = bad_http.to_vec();
                std::thread::spawn(move || {
                    if let Ok((mut stream, _)) = listener.accept() {
                        let mut buf = [0u8; 256];
                        let _ = stream.read(&mut buf);
                        let _ = stream.write_all(&reply);
                    }
                });
                assert!(probe_local_jev_health_model(addr, std::time::Duration::from_millis(200)).is_none());
            }

    let http = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let http_addr = http.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = http.accept() {
            let mut buf = [0u8; 256];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 15\r\n\r\n{\"status\":\"ok\"}",
                    );
        }
    });
    assert_eq!(
        probe_local_jev_health_model(http_addr, std::time::Duration::from_millis(200)).as_deref(),
        Some("laya_multilingual")
    );

    let onejev_http = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let onejev_addr = onejev_http.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = onejev_http.accept() {
            let mut buf = [0u8; 256];
            let _ = stream.read(&mut buf);
            let body = serde_json::to_vec(&moss_voice::onejev::health_payload(
                "onejev_1_6_4b",
                "Apple Metal GPU",
            ))
            .unwrap();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    assert_eq!(
        probe_local_jev_health_model(onejev_addr, std::time::Duration::from_millis(200)).as_deref(),
        Some("onejev_1_6_4b")
    );

    // 外部上游 qev / OneJev 服务（不含 engine 字段，但含 fork_mode 与自定义 model）不得被误判为 laya_multilingual
    let ext_http = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let ext_addr = ext_http.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = ext_http.accept() {
            let mut buf = [0u8; 256];
            let _ = stream.read(&mut buf);
            let body = br#"{"status":"ok","fork_mode":"llama.cpp","model":"custom-qev"}"#;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    assert_eq!(
        probe_local_jev_health_model(ext_addr, std::time::Duration::from_millis(200)).as_deref(),
        Some("external_onejev:custom-qev")
    );
}

#[test]
fn chain_test_runs_five_steps_end_to_end_and_reports_exact_failing_stage() {
    use std::io::{Read, Write};

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    // 1. 尚未配置任何 TTS 且未提供麦克风录音时，明确报告 tts 阶段未配置
    let unconfigured = builtin.chain_test(&serde_json::json!({})).unwrap();
    assert_eq!(unconfigured["ok"], false);
    assert_eq!(unconfigured["failed_step"], "tts");
    assert_eq!(unconfigured["steps"]["tts"]["ok"], false);
    assert!(unconfigured["first_audio_ms"].is_null());

    // 2. 启动本机回环假 OpenAI 语音 + 对话服务端（覆盖 TTS 种子语音 + ASR 识别 + LLM 流式回复 + TTS 最终合成）
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let asr_wav_samples = Arc::new(Mutex::new(Vec::<i16>::new()));
    let asr_wav_samples_srv = asr_wav_samples.clone();
    let tts_call_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let tts_call_count_srv = tts_call_count.clone();
    let server_handle = std::thread::spawn(move || {
        // 共接收 5 个连接：0 棒种子 TTS (1) + 2 棒 ASR (1) + 4 棒 LLM (1) + 5 棒分 2 句流式 TTS (2)
        for _ in 0..5 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .ok();
            let mut req_buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        req_buf.extend_from_slice(&chunk[..n]);
                        if header_end.is_none()
                            && let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            let head_str = String::from_utf8_lossy(&req_buf[..pos]);
                            for line in head_str.lines() {
                                if let Some(rest) =
                                    line.to_ascii_lowercase().strip_prefix("content-length:")
                                {
                                    content_len = rest.trim().parse().unwrap_or(0);
                                }
                            }
                            header_end = Some(pos + 4);
                        }
                        if let Some(h_end) = header_end
                            && req_buf.len() >= h_end + content_len
                        {
                            break;
                        }
                    }
                }
            }
            let req_head = String::from_utf8_lossy(&req_buf);
            let first_line = req_head.lines().next().unwrap_or("");
            if first_line.contains("/audio/speech") {
                let call_idx = tts_call_count_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if call_idx == 2 {
                    // 第 2 句回复合成故意延迟 60ms，验证非流式 TTS 下首音频只算第 1 句整句耗时、不含第 2 句
                    std::thread::sleep(std::time::Duration::from_millis(60));
                }
                let samples: Vec<i16> = if call_idx == 0 {
                    // 第 0 棒种子音频：两段人声中间隔 360 ms 逗号静音（> 250ms 静音判停阈值），验证不会在“你好，”处提前截断后半句
                    let mut two_clauses = Vec::with_capacity(5_600 + 5_760 + 7_200);
                    for i in 0..5_600 {
                        two_clauses.push(
                            ((i as f64 / 16_000.0 * 320.0 * std::f64::consts::TAU).sin() * 12_000.0)
                                as i16,
                        );
                    }
                    two_clauses.resize(two_clauses.len() + 5_760, 0i16);
                    for i in 0..7_200 {
                        two_clauses.push(
                            ((i as f64 / 16_000.0 * 360.0 * std::f64::consts::TAU).sin() * 12_000.0)
                                as i16,
                        );
                    }
                    two_clauses
                } else {
                    (0..6_400)
                        .map(|i| {
                            ((i as f64 / 16_000.0 * 320.0 * std::f64::consts::TAU).sin() * 10_000.0)
                                as i16
                        })
                        .collect()
                };
                let wav = moss_voice_providers::wav::encode_wav(&samples, 16_000);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&wav);
            } else if first_line.contains("/audio/transcriptions") {
                if let Some(riff_pos) = req_buf.windows(4).position(|w| w == b"RIFF")
                    && req_buf.len() >= riff_pos + 8
                {
                    let chunk_size = u32::from_le_bytes([
                        req_buf[riff_pos + 4],
                        req_buf[riff_pos + 5],
                        req_buf[riff_pos + 6],
                        req_buf[riff_pos + 7],
                    ]) as usize;
                    let wav_end = (riff_pos + 8 + chunk_size).min(req_buf.len());
                    if let Ok(decoded) =
                        moss_voice_providers::wav::decode_wav(&req_buf[riff_pos..wav_end])
                    {
                        *asr_wav_samples_srv.lock().unwrap() = decoded.samples;
                    }
                }
                // 返回含同音错词“段木”的识别结果，顺带验证链内同音纠偏生效
                let body = r#"{"text":"你好三毫米段木刻字要注意什么"}"#.as_bytes();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
            } else if first_line.contains("/chat/completions") {
                let sse_first = "data: {\"choices\":[{\"delta\":{\"content\":\"<think>先过一遍椴木参数</think>😊 三毫米椴木建议先对准焦距，\"}}]}\n\n";
                let sse_second = concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"雕刻前走一遍边框确认位置。\"}}]}\n\n",
                    "data: [DONE]\n\n"
                );
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    sse_first.len() + sse_second.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(sse_first.as_bytes());
                let _ = stream.flush();
                // 第 1 句切出后再等 60ms 发第 2 句，验证 first_sentence_ms 早于整轮 llm_ms
                std::thread::sleep(std::time::Duration::from_millis(60));
                let _ = stream.write_all(sse_second.as_bytes());
            }
        }
    });

    let base_url = format!("http://{addr}/v1");
    builtin
                .models_save(
                    &serde_json::from_value(serde_json::json!({
                        "asr": { "kind": "openai", "url": format!("{base_url}/audio/transcriptions"), "api_key": "test-key", "model": "whisper-1" },
                        "llm": { "kind": "openai", "url": base_url, "api_key": "test-key", "model": "qwen-test" },
                        "tts": { "kind": "openai", "url": format!("http://{addr}/v1/audio/speech"), "api_key": "test-key", "model": "tts-1", "voice": "alloy", "speed": 1.0 }
                    }))
                    .unwrap(),
                    &[],
                )
                .unwrap();

    let out = builtin.chain_test(&serde_json::json!({})).unwrap();
    let _ = server_handle.join();

    assert_eq!(out["ok"], true, "five-step chain test failed: {out}");
    assert!(out["failed_step"].is_null());
    let uploaded_asr = asr_wav_samples.lock().unwrap().clone();
    assert!(
        uploaded_asr.len() >= 25_000,
        "ASR 应收到含前置缓冲与合并两段气口后的完整音频（>=1.56s），实际仅 {} 采样点",
        uploaded_asr.len()
    );
    let active_tail = uploaded_asr[uploaded_asr.len() - 8_000..]
        .iter()
        .filter(|s| s.unsigned_abs() > 3_000)
        .count();
    assert!(
        active_tail > 500,
        "逗号停顿后的第二段人声不得被提前截断，尾段高幅值采样数: {active_tail}"
    );
    assert!(
        out["steps"]["vad"]["detail"]
            .as_str()
            .unwrap_or("")
            .contains("合并 2 段气口"),
        "VAD 详情应标明合并了逗号分隔的两段语音: {}",
        out["steps"]["vad"]["detail"]
    );
    assert_eq!(
        out["recognized_text"], "你好三毫米椴木刻字要注意什么",
        "同音纠偏应在连贯识别环节生效"
    );
    assert_eq!(
        out["reply_text"], "三毫米椴木建议先对准焦距，雕刻前走一遍边框确认位置。",
        "连贯试跑展示文案应剥除 <think> 与仅用于小智副屏切换的句首表情"
    );
    assert!(
        out["steps"]["tts"]["detail"]
            .as_str()
            .unwrap_or("")
            .contains("分 2 句流式合成"),
        "TTS 应按 Segmenter 切句逐句流式合成: {}",
        out["steps"]["tts"]["detail"]
    );
    assert_eq!(
        tts_call_count.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "TTS 调用次数应为 1 次种子生成 + 2 次分句流式合成"
    );
    assert!(
        out["input_audio_data_url"]
            .as_str()
            .unwrap_or("")
            .starts_with("data:audio/wav;base64,")
    );
    assert!(
        out["reply_audio_data_url"]
            .as_str()
            .unwrap_or("")
            .starts_with("data:audio/wav;base64,")
    );
    for step in ["vad", "asr", "jev", "llm", "tts"] {
        assert_eq!(out["steps"][step]["ok"], true, "step {step} failed: {out}");
    }
    assert_eq!(out["steps"]["jev"]["skipped"], true);
    let first_audio_ms = out["first_audio_ms"]
        .as_u64()
        .expect("连贯试跑通过时须返回 first_audio_ms 估算");
    let breakdown = &out["first_audio_breakdown"];
    let asr_step_ms = out["steps"]["asr"]["elapsed_ms"].as_u64().unwrap();
    let llm_step_ms = out["steps"]["llm"]["elapsed_ms"].as_u64().unwrap();
    let tts_step_ms = out["steps"]["tts"]["elapsed_ms"].as_u64().unwrap();
    let first_sent_ms = breakdown["first_sentence_ms"].as_u64().unwrap();
    let first_tts_ms = breakdown["tts_first_chunk_ms"].as_u64().unwrap();
    assert_eq!(breakdown["asr_ms"].as_u64(), Some(asr_step_ms));
    assert!(
        first_sent_ms < llm_step_ms,
        "first_sentence_ms ({first_sent_ms}) 应早于整段 llm_ms ({llm_step_ms})"
    );
    assert!(
        first_tts_ms < tts_step_ms,
        "非流式多句合成下首句整句耗时 ({first_tts_ms}) 应小于全部两句总耗时 ({tts_step_ms})"
    );
    assert_eq!(first_audio_ms, asr_step_ms + first_sent_ms + first_tts_ms);
    assert!(first_audio_ms < out["total_ms"].as_u64().unwrap());

    // 2a-stream. 流式 TTS（千问原生 SSE 分块）：合成首包耗时取流式首块而非整句完成时刻
    {
        use base64::Engine as _;
        let mic_samples: Vec<i16> = (0..9_600)
            .map(|i| {
                ((i as f64 / 16_000.0 * 320.0 * std::f64::consts::TAU).sin() * 12_000.0) as i16
            })
            .collect();
        let mic_b64 = base64::engine::general_purpose::STANDARD
            .encode(moss_voice_providers::wav::encode_wav(&mic_samples, 16_000));
        let stream_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stream_addr = stream_listener.local_addr().unwrap();
        let stream_srv = std::thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut s, _)) = stream_listener.accept() else {
                    break;
                };
                s.set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .ok();
                let mut req_buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    match s.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            req_buf.extend_from_slice(&chunk[..n]);
                            if header_end.is_none()
                                && let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n")
                            {
                                let head_str = String::from_utf8_lossy(&req_buf[..pos]);
                                for line in head_str.lines() {
                                    if let Some(rest) =
                                        line.to_ascii_lowercase().strip_prefix("content-length:")
                                    {
                                        content_len = rest.trim().parse().unwrap_or(0);
                                    }
                                }
                                header_end = Some(pos + 4);
                            }
                            if let Some(h_end) = header_end
                                && req_buf.len() >= h_end + content_len
                            {
                                break;
                            }
                        }
                    }
                }
                let first_line = String::from_utf8_lossy(&req_buf)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_owned();
                if first_line.contains("/audio/transcriptions") {
                    let body = r#"{"text":"你好"}"#.as_bytes();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(head.as_bytes());
                    let _ = s.write_all(body);
                } else if first_line.contains("/chat/completions") {
                    let sse = concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"我在待命。\"}}]}\n\n",
                        "data: [DONE]\n\n"
                    );
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        sse.len()
                    );
                    let _ = s.write_all(head.as_bytes());
                    let _ = s.write_all(sse.as_bytes());
                } else if first_line.contains("SpeechSynthesizer") {
                    let pcm_a: Vec<u8> = (0..2_400).flat_map(|_| 4_000i16.to_le_bytes()).collect();
                    let pcm_b: Vec<u8> = (0..2_400).flat_map(|_| 3_000i16.to_le_bytes()).collect();
                    let b64_a = base64::engine::general_purpose::STANDARD.encode(&pcm_a);
                    let b64_b = base64::engine::general_purpose::STANDARD.encode(&pcm_b);
                    let ev1 = format!(
                        "id:1\nevent:result\ndata:{{\"output\":{{\"finish_reason\":\"null\",\"audio\":{{\"data\":\"{b64_a}\"}}}}}}\n\n"
                    );
                    let ev2 = format!(
                        "id:2\nevent:result\ndata:{{\"output\":{{\"finish_reason\":\"stop\",\"audio\":{{\"data\":\"{b64_b}\"}}}}}}\n\n"
                    );
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        ev1.len() + ev2.len()
                    );
                    let _ = s.write_all(head.as_bytes());
                    let _ = s.write_all(ev1.as_bytes());
                    let _ = s.flush();
                    std::thread::sleep(std::time::Duration::from_millis(80));
                    let _ = s.write_all(ev2.as_bytes());
                }
            }
        });
        let stream_base = format!("http://{stream_addr}/v1");
        builtin
            .models_save(
                &serde_json::from_value(serde_json::json!({
                    "asr": { "kind": "openai", "url": format!("{stream_base}/audio/transcriptions"), "api_key": "test-key", "model": "whisper-1" },
                    "llm": { "kind": "openai", "url": stream_base, "api_key": "test-key", "model": "qwen-test" },
                    "tts": { "kind": "dashscope", "url": format!("http://{stream_addr}/compatible-mode/v1"), "api_key": "test-key", "model": "qwen-audio-3.1-tts-flash", "voice": "longanhuan_v3.1", "speed": 1.0 }
                }))
                .unwrap(),
                &[],
            )
            .unwrap();
        let stream_out = builtin
            .chain_test(&serde_json::json!({ "audio_wav_base64": mic_b64 }))
            .unwrap();
        let _ = stream_srv.join();
        assert_eq!(stream_out["ok"], true, "{stream_out}");
        let stream_tts_total = stream_out["steps"]["tts"]["elapsed_ms"].as_u64().unwrap();
        let stream_tts_first = stream_out["first_audio_breakdown"]["tts_first_chunk_ms"]
            .as_u64()
            .unwrap();
        assert!(
            stream_tts_first + 40 <= stream_tts_total,
            "流式 TTS 应记录首块到达耗时 ({stream_tts_first} ms) 而非整句完成耗时 ({stream_tts_total} ms)"
        );
        assert_eq!(
            stream_out["first_audio_ms"].as_u64().unwrap(),
            stream_out["first_audio_breakdown"]["asr_ms"]
                .as_u64()
                .unwrap()
                + stream_out["first_audio_breakdown"]["first_sentence_ms"]
                    .as_u64()
                    .unwrap()
                + stream_tts_first
        );
    }
    // n111：新安装默认选着本地判停 / 识别 / 合成，但都还没下载——和实际对话一样退回能量判停与云端，并如实写明
    assert_eq!(
        builtin.settings().builtin_local.tts_model,
        "qwen3_tts_1_7b",
        "临时目录没有设置文件，按新安装默认组合（n128 起合成为 Qwen3-TTS 1.7B）"
    );
    assert!(
        out.to_string().contains("还没下载，和实际对话一样先用它"),
        "退回时要写明本地模型还没下载：{out}"
    );

    // 2b. 纯标点/语气杂音识别在 ASR 阶段拦截；“停”受同音纠偏保护且开启 Jev 时按真机快路径免 Jev 直通而不误报 Jev 失败
    {
        use base64::Engine as _;
        let mic_samples: Vec<i16> = (0..9_600)
            .map(|i| {
                ((i as f64 / 16_000.0 * 320.0 * std::f64::consts::TAU).sin() * 12_000.0) as i16
            })
            .collect();
        let mic_b64 = base64::engine::general_purpose::STANDARD
            .encode(moss_voice_providers::wav::encode_wav(&mic_samples, 16_000));

        let listener2 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let handle2 = std::thread::spawn(move || {
            // 第 1 次：ASR 返回纯标点“。。。” -> 应在 asr 结束，不请求后续环节
            // 第 2 次：ASR 返回“停机” -> 保护“停机”不被同音纠偏改写、Jev skipped 直通，再完成 LLM + TTS（3 次连接）
            // 第 3 次：ASR 返回“退下” -> 退出短令按真机快路径免 Jev 直通，再完成 LLM + TTS（3 次连接）
            // 第 4 次：ASR 返回“加工进度” -> 本地只读快答按真机快路径免 Jev 直通，再完成 LLM + TTS（3 次连接）
            // 第 5 次：ASR 返回带逗号的“你好，看看激光参数”且仅开 unfinished_hold + fast_route（未配 Jev 密钥） -> 不可静默跳过，应在 jev 报错停止（1 次连接）
            let mut asr_turn = 0usize;
            for _ in 0..11 {
                let Ok((mut stream, _)) = listener2.accept() else {
                    break;
                };
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .ok();
                let mut req_buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            req_buf.extend_from_slice(&chunk[..n]);
                            if header_end.is_none()
                                && let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n")
                            {
                                let head_str = String::from_utf8_lossy(&req_buf[..pos]);
                                for line in head_str.lines() {
                                    if let Some(rest) =
                                        line.to_ascii_lowercase().strip_prefix("content-length:")
                                    {
                                        content_len = rest.trim().parse().unwrap_or(0);
                                    }
                                }
                                header_end = Some(pos + 4);
                            }
                            if let Some(h_end) = header_end
                                && req_buf.len() >= h_end + content_len
                            {
                                break;
                            }
                        }
                    }
                }
                let first_line = String::from_utf8_lossy(&req_buf)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_owned();
                if first_line.contains("/audio/transcriptions") {
                    let body = match asr_turn {
                        0 => r#"{"text":"。。。"}"#.as_bytes(),
                        1 => r#"{"text":"停机"}"#.as_bytes(),
                        2 => r#"{"text":"退下"}"#.as_bytes(),
                        3 => r#"{"text":"加工进度"}"#.as_bytes(),
                        _ => r#"{"text":"你好，看看激光参数"}"#.as_bytes(),
                    };
                    asr_turn += 1;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(body);
                } else if first_line.contains("/chat/completions") {
                    let sse = concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"收到。\"}}]}\n\n",
                        "data: [DONE]\n\n"
                    );
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        sse.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(sse.as_bytes());
                } else if first_line.contains("/audio/speech") {
                    let samples: Vec<i16> = (0..6_400).map(|_| 4_000i16).collect();
                    let wav = moss_voice_providers::wav::encode_wav(&samples, 16_000);
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        wav.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&wav);
                }
            }
        });

        let base_url2 = format!("http://{addr2}/v1");
        builtin
            .models_save(
                &serde_json::from_value(serde_json::json!({
                    "asr": { "kind": "openai", "url": format!("{base_url2}/audio/transcriptions"), "api_key": "test-key", "model": "whisper-1" },
                    "llm": { "kind": "openai", "url": base_url2, "api_key": "test-key", "model": "qwen-test" },
                    "tts": { "kind": "openai", "url": format!("http://{addr2}/v1/audio/speech"), "api_key": "test-key", "model": "tts-1", "voice": "alloy", "speed": 1.0 }
                }))
                .unwrap(),
                &[],
            )
            .unwrap();
        builtin
            .local_save(&serde_json::json!({
                "jev_filter_enabled": true,
                "jev_unfinished_hold": true,
                "jev_fast_route": true,
                "jev_tool_prune": false,
                "jev_memory_filter": false,
                "custom_asr_corrections": ["机=鸡"]
            }))
            .unwrap();

        let full_specs = builtin
            .jev_tool_specs(&builtin.settings().builtin_music)
            .unwrap();
        assert!(
            full_specs.iter().any(|s| s.name == "voice_persona_tool"),
            "Jev 评估工具清单应包含 PersonaTools"
        );

        let punct_out = builtin
            .chain_test(&serde_json::json!({ "audio_wav_base64": mic_b64 }))
            .unwrap();
        assert_eq!(punct_out["ok"], false);
        assert_eq!(punct_out["failed_step"], "asr", "{punct_out}");

        let stop_out = builtin
            .chain_test(&serde_json::json!({ "audio_wav_base64": mic_b64 }))
            .unwrap();
        assert_eq!(stop_out["ok"], true, "{stop_out}");
        assert_eq!(stop_out["recognized_text"], "停机");
        assert_eq!(stop_out["steps"]["jev"]["skipped"], true);

        let exit_out = builtin
            .chain_test(&serde_json::json!({ "audio_wav_base64": mic_b64 }))
            .unwrap();
        assert_eq!(exit_out["ok"], true, "{exit_out}");
        assert_eq!(exit_out["recognized_text"], "退下");
        assert_eq!(exit_out["steps"]["jev"]["skipped"], true);

        let read_out = builtin
            .chain_test(&serde_json::json!({ "audio_wav_base64": mic_b64 }))
            .unwrap();
        assert_eq!(read_out["ok"], true, "{read_out}");
        assert_eq!(read_out["recognized_text"], "加工进度");
        assert_eq!(read_out["steps"]["jev"]["skipped"], true);

        // 带逗号的句子在仅开 unfinished_hold + fast_route 时不得静默跳过 Jev：未配密钥应报 jev 失败，配了不可达本地 Jev 也应报 jev 失败
        let comma_no_key = builtin
            .chain_test(&serde_json::json!({ "audio_wav_base64": mic_b64 }))
            .unwrap();
        let _ = handle2.join();
        assert_eq!(comma_no_key["ok"], false, "{comma_no_key}");
        assert_eq!(comma_no_key["failed_step"], "jev", "{comma_no_key}");
    }

    // 3. 单飞互斥锁生效：占住 chain_test_lock 期间再次调用立即返回 409 chain_test_busy
    {
        let _held = builtin.chain_test_lock.lock().unwrap();
        let busy_err = builtin.chain_test(&serde_json::json!({})).unwrap_err();
        assert_eq!(busy_err.code, "chain_test_busy");
        assert_eq!(busy_err.status, 409);
    }

    // 4. Colab CLI 边角回归：abort_colab_starting 将挂起的 starting 复位为 error，clear_ref_audio 不静默吞掉非 NotFound 错误
    {
        {
            let mut st = builtin.colab.colab_cli.lock().unwrap();
            st.generation = 7;
            st.runner_state = "starting".into();
            st.runner_step = "正在通过 Colab CLI 自动拉起云端 T4...".into();
        }
        BuiltinVoice::abort_colab_starting(
            &builtin.colab.colab_cli,
            7,
            "未找到 Colab CLI 可执行文件".into(),
        );
        let st = builtin.colab.colab_cli.lock().unwrap();
        assert_eq!(st.runner_state, "error");
        assert!(
            st.runner_error
                .as_deref()
                .unwrap_or("")
                .contains("Colab CLI")
        );
    }
    {
        let ref_wav = builtin.colab_ref_audio_path();
        std::fs::create_dir_all(&ref_wav).unwrap();
        let gen_before = builtin.colab.colab_cli.lock().unwrap().ref_sync_gen;
        let err = builtin
            .handle_colab_cli_action(&serde_json::json!({ "action": "clear_ref_audio" }))
            .unwrap_err();
        assert_eq!(err.code, "colab_ref_clear_failed");
        assert_eq!(
            builtin.colab.colab_cli.lock().unwrap().ref_sync_gen,
            gen_before
        );
        std::fs::remove_dir_all(&ref_wav).unwrap();
        builtin
            .handle_colab_cli_action(&serde_json::json!({ "action": "clear_ref_audio" }))
            .unwrap();
        let st = builtin.colab.colab_cli.lock().unwrap();
        assert_eq!(st.ref_sync_gen, gen_before + 1);
        assert_eq!(st.synced_ref_gen, 0);
    }
}

#[test]
fn local_tts_voices_list_and_preview_serve_cached_wav_and_clean_on_delete() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    // 1. 未安装时仍可读取完整语言包与全部音色清单，但试听返回 409 提示先下载
    let list_uninstalled = builtin
        .local_tts_voices_list(&serde_json::json!({ "model_id": "kokoro" }))
        .unwrap();
    assert_eq!(list_uninstalled["installed"], false);
    assert_eq!(list_uninstalled["total_count"], 54);
    assert_eq!(list_uninstalled["cached_count"], 0);
    assert_eq!(list_uninstalled["languages"][0]["code"], "zh");
    let err = builtin
        .local_tts_preview(&serde_json::json!({ "model_id": "kokoro", "speaker": 45 }))
        .unwrap_err();
    assert_eq!(err.code, "local_tts_not_installed");

    // 2. 模拟模型目录已安装并写入一条本机缓存 WAV：列表显示 cached=true，试听直接秒读缓存返回 data URL
    let kokoro_spec = local_models::spec_of("kokoro", ModelKind::Tts).unwrap();
    let kokoro_dir = local_models::install_path(builtin.models.root(), kokoro_spec);
    std::fs::create_dir_all(kokoro_dir.join("espeak-ng-data")).unwrap();
    std::fs::create_dir_all(kokoro_dir.join("dict")).unwrap();
    for req in [
        "model.onnx",
        "voices.bin",
        "tokens.txt",
        "lexicon-zh.txt",
        "lexicon-us-en.txt",
    ] {
        std::fs::write(kokoro_dir.join(req), b"stub").unwrap();
    }
    let samples = vec![0i16; 2400];
    let wav = moss_voice_providers::wav::encode_wav(&samples, 24_000);
    moss_voice::tts_voices::write_cached_preview_atomic(builtin.models.root(), "kokoro", 45, &wav)
        .unwrap();

    let list_installed = builtin
        .local_tts_voices_list(&serde_json::json!({ "model_id": "kokoro" }))
        .unwrap();
    assert_eq!(list_installed["installed"], true);
    assert_eq!(list_installed["cached_count"], 1);
    assert_eq!(list_installed["speakers"][0]["id"], 45);
    assert_eq!(list_installed["speakers"][0]["cached"], true);

    let preview = builtin
        .local_tts_preview(&serde_json::json!({ "model_id": "kokoro", "speaker": 45 }))
        .unwrap();
    assert_eq!(preview["ok"], true);
    assert_eq!(preview["from_cache"], true);
    // 2026-11-25：设置页按未保存语速试一句——1.0x 仍读缓存；非 1.0x 不读缓存（桩模型当场合成必然失败），越界语速直接拒绝
    let same_speed = builtin
        .local_tts_preview(
            &serde_json::json!({ "model_id": "kokoro", "speaker": 45, "speed": 1.0 }),
        )
        .unwrap();
    assert_eq!(same_speed["from_cache"], true);
    assert_eq!(same_speed["speed"], 1.0);
    let slow = builtin.local_tts_preview(
        &serde_json::json!({ "model_id": "kokoro", "speaker": 45, "speed": 0.7 }),
    );
    assert!(
        slow.as_ref().map_or(true, |v| v["from_cache"] != true),
        "非 1.0x 语速不能拿 1.0x 的缓存冒充：{slow:?}"
    );
    let err = builtin
        .local_tts_preview(
            &serde_json::json!({ "model_id": "kokoro", "speaker": 45, "speed": 3.0 }),
        )
        .unwrap_err();
    assert_eq!(err.code, "model_input_invalid");
    assert!(
        moss_voice::tts_voices::read_cached_preview(builtin.models.root(), "kokoro", 45)
            .is_some_and(|cached| cached == wav),
        "非 1.0x 试听不覆盖 1.0x 缓存"
    );
    assert!(
        preview["audio_data_url"]
            .as_str()
            .unwrap_or("")
            .starts_with("data:audio/wav;base64,")
    );

    // 3. 删除模型时：即使后台正在用临时 LocalHelper 预热该模型，也会主动终止子进程、等待工作线程退出再删目录与缓存
    let (reader_tx, reader_rx) = std::sync::mpsc::sync_channel::<u8>(1);
    struct BlockingPipe(std::sync::mpsc::Receiver<u8>);
    impl std::io::Read for BlockingPipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.recv() {
                Ok(b) => {
                    buf[0] = b;
                    Ok(1)
                }
                Err(_) => Ok(0),
            }
        }
    }
    let (preview_tx, preview_rx) = std::sync::mpsc::sync_channel::<u8>(1);
    let fake_helper =
        LocalHelper::from_streams(Box::new(BlockingPipe(reader_rx)), Box::new(std::io::sink()));
    let fake_in_flight_helper = LocalHelper::from_streams(
        Box::new(BlockingPipe(preview_rx)),
        Box::new(std::io::sink()),
    );
    assert!(fake_helper.is_alive());
    assert!(fake_in_flight_helper.is_alive());
    {
        let mut st = builtin.tts_preview_warmer.0.lock().unwrap();
        st.active = Some("kokoro");
        st.active_helper = Some(PreviewRunner::Helper(fake_helper.clone()));
        st.in_flight_previews.push((
            1,
            "kokoro",
            Some(PreviewRunner::Helper(fake_in_flight_helper.clone())),
            false,
        ));
        st.queue.push_back("kokoro");
        st.queue.push_back("matcha_zh_en");
    }
    let builtin_for_worker = builtin.clone();
    let worker = std::thread::spawn(move || {
        let (lock, cv) = &builtin_for_worker.tts_preview_warmer;
        {
            let mut st = lock.lock().unwrap();
            while !st.cancelled.contains("kokoro") {
                st = cv.wait(st).unwrap();
            }
            assert!(
                st.deleting.contains("kokoro"),
                "卸载期间应持有 deleting 门禁"
            );
            assert_eq!(
                st.in_flight_previews
                    .iter()
                    .find(|(seq, _, _, _)| *seq == 1)
                    .map(|(_, _, _, c)| *c),
                Some(true),
                "卸载期间应将并发试听条目标记为已取消"
            );
        }
        // 模拟弹窗 1.5s 轮询在卸载中途并发调用入队：必须被 deleting 门禁拦截且不得抹掉 cancelled
        assert_eq!(
            builtin_for_worker.enqueue_tts_preview_warmup_state("kokoro"),
            (false, false)
        );
        let mut st = lock.lock().unwrap();
        assert!(st.cancelled.contains("kokoro"));
        st.active = None;
        st.in_flight_previews.retain(|(seq, _, _, _)| *seq != 1);
        st.cancelled.remove("kokoro");
        cv.notify_all();
    });

    builtin.model_delete("kokoro").unwrap();
    worker.join().unwrap();
    drop(reader_tx);
    drop(preview_tx);
    assert!(
        !fake_helper.is_alive(),
        "卸载模型时应立即终止活跃预热 LocalHelper"
    );
    assert!(
        !fake_in_flight_helper.is_alive(),
        "卸载模型时应同步终止并发试听 LocalHelper"
    );
    {
        let st = builtin.tts_preview_warmer.0.lock().unwrap();
        assert_eq!(st.active, None);
        assert!(!st.deleting.contains("kokoro"));
        assert_eq!(
            st.queue.iter().copied().collect::<Vec<_>>(),
            vec!["matcha_zh_en"]
        );
    }
    assert!(!moss_voice::tts_voices::has_cached_preview(
        builtin.models.root(),
        "kokoro",
        45
    ));

    // 4. 宿主退出门禁置位后，禁止任何迟到轮询重新入队或拉起后台预热线程
    builtin.stop_all_tts_preview_warmups();
    assert_eq!(
        builtin.enqueue_tts_preview_warmup_state("matcha_zh_en"),
        (false, false)
    );
}

/// n101：命令词抗噪（只认命令词类模型；n111 起新安装默认开，老用户默认值仍是关）与“旁人说话不接话”（默认开）都能保存并读回。
#[test]
fn command_keywords_and_bystander_settings_save_and_persist() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    let defaults = &builtin.settings().builtin_local;
    assert!(
        defaults.kws,
        "n111：没有设置文件按新安装默认组合，命令词抗噪开"
    );
    assert!(
        !moss_voice::settings::BuiltinLocal::default().kws,
        "老用户没写 builtin_local 时仍按原默认值关闭"
    );
    assert_eq!(defaults.kws_model, "kws_zipformer_zh");
    assert!(defaults.ignore_bystanders, "旁人说话不接话默认开");
    assert!(
        builtin
            .local_save(&serde_json::json!({ "kws_model": "silero_vad" }))
            .is_err(),
        "命令词模型只能选命令词类"
    );
    let saved = builtin
        .local_save(&serde_json::json!({
            "kws": false,
            "kws_model": "kws_zipformer_zh",
            "ignore_bystanders": false,
        }))
        .unwrap();
    let local = &saved["local"]["settings"];
    assert_eq!(local["kws"], false);
    assert_eq!(local["kws_model"], "kws_zipformer_zh");
    assert_eq!(local["ignore_bystanders"], false);
    assert!(
        !builtin.settings().builtin_local.kws,
        "用户关掉后按用户的来"
    );
    assert!(!builtin.settings().builtin_local.ignore_bystanders);
}

#[test]
fn new_models_save_validate_and_persist() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    // 类型不匹配或不存在的模型 id 必须拒绝
    assert!(
        builtin
            .local_save(&serde_json::json!({ "asr_model": "silero_vad" }))
            .is_err()
    );

    let saved = builtin
        .local_save(&serde_json::json!({
            "asr_model": "qwen3_asr_0_6b",
            "tts_model": "qwen3_tts_0_6b",
        }))
        .unwrap();
    let local = &saved["local"]["settings"];
    assert_eq!(local["asr_model"], "qwen3_asr_0_6b");
    assert_eq!(local["tts_model"], "qwen3_tts_0_6b");
    assert_eq!(local["tts_speaker"], 0, "切到新 TTS 模型应切到默认中文音色");

    let saved2 = builtin
        .local_save(&serde_json::json!({
            "asr_model": "firered_asr2_ctc",
            "tts_model": "zipvoice_distill",
            "tts_speaker": 1,
        }))
        .unwrap();
    assert_eq!(saved2["local"]["settings"]["asr_model"], "firered_asr2_ctc");
    assert_eq!(saved2["local"]["settings"]["tts_model"], "zipvoice_distill");
    assert_eq!(saved2["local"]["settings"]["tts_speaker"], 1);
}

#[test]
fn saving_cloud_tts_keeps_managed_clone_as_current_source() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_indextts = true;
        Ok(())
    })
    .unwrap();

    // 保存（含「测试并保存」）云端合成供应商只存不切换：本机声音克隆仍是当前来源
    let saved = builtin
        .models_save(
            &ModelsInput {
                tts: Some(SectionInput {
                    kind: ProviderKind::Edge,
                    voice: "zh-CN-XiaoxiaoNeural".into(),
                    speed: Some(1.0),
                    ..SectionInput::default()
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(saved["local"]["settings"]["managed_indextts"], true);
    assert!(builtin.settings().builtin_local.managed_indextts);
    builtin
        .models_save(&ModelsInput::default(), &[Section::Tts])
        .unwrap();
    assert!(
        builtin.settings().builtin_local.managed_indextts,
        "删除云端合成配置也不改当前来源"
    );

    // 「设为当前使用」才切走本机声音克隆
    builtin
        .local_save(&serde_json::json!({ "tts": false }))
        .unwrap();
    assert!(!builtin.settings().builtin_local.managed_indextts);
}

#[test]
fn managed_gpt_sovits_survives_cloud_tts_saves_and_is_replaced_by_set_current() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_gpt_sovits =
            Some(moss_voice::managed_gpt_sovits::GptSovitsVariant::V5);
        Ok(())
    })
    .unwrap();
    let saved = builtin
        .models_save(
            &ModelsInput {
                tts: Some(SectionInput {
                    kind: ProviderKind::Edge,
                    voice: "zh-CN-XiaoxiaoNeural".into(),
                    speed: Some(1.0),
                    ..SectionInput::default()
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(
        saved["local"]["settings"]["managed_gpt_sovits"],
        "gpt_sovits_v5"
    );
    assert_eq!(saved["local"]["managed_clone_engine"], "gpt_sovits_v5");
    assert_eq!(
        saved["local"]["managed_gpt_sovits_ready"]["gpt_sovits_v5"],
        false
    );
    assert_eq!(
        saved["local"]["managed_gpt_sovits_ready"]["gpt_sovits"],
        false
    );
    // 没有准备好时合成分区不算就绪，不会误报可对话
    assert_eq!(saved["local"]["ready"]["tts"], false);
    builtin
        .local_save(&serde_json::json!({ "tts": false }))
        .unwrap();
    assert_eq!(builtin.settings().builtin_local.managed_gpt_sovits, None);
}

#[test]
fn model_delete_blocks_during_chain_test_and_active_fallback_workers() {
    struct BlockingPipe(std::sync::mpsc::Receiver<u8>);
    impl std::io::Read for BlockingPipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.recv() {
                Ok(b) => {
                    buf[0] = b;
                    Ok(1)
                }
                Err(_) => Ok(0),
            }
        }
    }

    let install_stub_model = |root: &std::path::Path, id: &str| {
        let spec = local_models::spec(id).unwrap();
        let dir = local_models::install_path(root, spec);
        std::fs::create_dir_all(&dir).unwrap();
        for rel in spec.required {
            let p = dir.join(rel);
            if *rel == "espeak-ng-data" || *rel == "dict" {
                std::fs::create_dir_all(&p).unwrap();
            } else {
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(&p, b"stub").unwrap();
            }
        }
        dir
    };

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let root = builtin.models.root();
    let kokoro_dir = install_stub_model(root, "kokoro");
    let zip_dir = install_stub_model(root, "zipvoice_distill");

    // 1. chain_test_lock 持有期间禁止删除模型，释放后放行
    {
        let _chain_guard = builtin.chain_test_lock.lock().unwrap();
        let err = builtin.model_delete("kokoro").unwrap_err();
        assert_eq!(err.code, "local_model_in_use");
        assert_eq!(err.status, 409);
    }

    // 启动回环 Echo 服务，使 builtin.running() 为真
    let registry = Arc::new(DbRegistry {
        db: host.db.clone(),
        host: host.clone(),
        settings_file: builtin.settings_file(),
        chat_log_enabled: builtin.debug_trace_enabled.clone(),
        chat_log_epoch: builtin.chat_log_epoch.clone(),
    });
    let server = VoiceServer::start(
        ServerConfig {
            bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            ..Default::default()
        },
        registry,
    )
    .unwrap();
    *builtin.server.lock().unwrap() = Some(server);

    // 2. 运行态持有延迟加载本地兜底 TTS（zipvoice_distill）时拒绝删除该模型；未加载的候选模型（kokoro）可持 deleting 守卫安全删除
    let (fb_tx, fb_rx) = std::sync::mpsc::sync_channel::<u8>(1);
    let fb_helper =
        LocalHelper::from_streams(Box::new(BlockingPipe(fb_rx)), Box::new(std::io::sink()));
    let fb = LazyLocalFallbackTts::for_test_loaded(
        "zipvoice_distill",
        zip_dir,
        "kokoro",
        kokoro_dir,
        fb_helper.clone(),
    );
    *builtin.fallback_tts.lock().unwrap() = Some(fb.clone());

    let err = builtin.model_delete("zipvoice_distill").unwrap_err();
    assert_eq!(err.code, "local_model_in_use");
    assert_eq!(err.status, 409);
    assert!(fb_helper.is_alive());

    {
        let _deleting_guard = builtin.begin_fallback_tts_delete("kokoro").unwrap();
        assert!(fb.is_deleting("kokoro"));
    }
    assert!(!fb.is_deleting("kokoro"));
    builtin.model_delete("kokoro").unwrap();
    assert!(builtin.models.path_if_installed("kokoro").is_none());

    // 3. 停止服务后，fallback_tts 被回收终止，此后可正常删除该模型
    builtin.stop_locked_inner(false);
    drop(fb_tx);
    assert!(!fb_helper.is_alive());
    builtin.model_delete("zipvoice_distill").unwrap();
    assert!(
        builtin
            .models
            .path_if_installed("zipvoice_distill")
            .is_none()
    );
}

#[test]
fn model_delete_waits_for_lifecycle_lock_before_deleting_running_speech_worker() {
    use moss_voice_providers::speech_cpp::SpeechCppWorker;
    use std::io::Read;

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let spec = local_models::spec("qwen3_tts_0_6b").unwrap();
    let qwen_dir = local_models::install_path(builtin.models.root(), spec);
    std::fs::create_dir_all(&qwen_dir).unwrap();
    for rel in spec.required {
        let f = std::fs::File::create(qwen_dir.join(rel)).unwrap();
        if *rel == spec.path {
            f.set_len(spec.size).unwrap();
        }
    }

    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let lifecycle_guard = builtin.lifecycle.lock().unwrap();
    let builtin_bg = builtin.clone();
    let deleter = std::thread::spawn(move || {
        let _ = started_tx.send(());
        builtin_bg.model_delete("qwen3_tts_0_6b")
    });
    started_rx.recv().unwrap();

    // 模拟 start_locked_inner 在持有 lifecycle 锁末尾才写入 server 与 speech_worker 槽位
    let registry = Arc::new(DbRegistry {
        db: host.db.clone(),
        host: host.clone(),
        settings_file: builtin.settings_file(),
        chat_log_enabled: builtin.debug_trace_enabled.clone(),
        chat_log_epoch: builtin.chat_log_epoch.clone(),
    });
    let server = VoiceServer::start(
        ServerConfig {
            bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            ..Default::default()
        },
        registry,
    )
    .unwrap();
    *builtin.server.lock().unwrap() = Some(server);
    let (hold_tx, rx) = std::sync::mpsc::sync_channel::<u8>(1);
    struct HoldPipe(std::sync::mpsc::Receiver<u8>);
    impl std::io::Read for HoldPipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.recv() {
                Ok(b) => {
                    buf[0] = b;
                    Ok(1)
                }
                Err(_) => Ok(0),
            }
        }
    }
    let reader = std::io::Cursor::new(b"{\"type\":\"ready\"}\n".to_vec()).chain(HoldPipe(rx));
    let worker = SpeechCppWorker::from_streams(
        Box::new(reader),
        Box::new(std::io::sink()),
        qwen_dir.join(spec.required[0]),
    )
    .unwrap();
    *builtin.speech_worker.lock().unwrap() = Some(worker.clone());
    drop(lifecycle_guard);

    let err = deleter.join().unwrap().unwrap_err();
    assert_eq!(err.code, "local_model_in_use");
    assert_eq!(err.status, 409);
    assert!(builtin.models.path_if_installed("qwen3_tts_0_6b").is_some());

    // n154：即便子进程短暂退出等待下一句自愈重拉（!worker.is_alive()），只要服务仍在运行就拒绝删除并保留句柄
    drop(hold_tx);
    for _ in 0..50 {
        if !worker.is_alive() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!worker.is_alive());
    let err_dead_window = builtin.model_delete("qwen3_tts_0_6b").unwrap_err();
    assert_eq!(err_dead_window.code, "local_model_in_use");
    assert!(builtin.speech_worker.lock().unwrap().is_some());

    let env = builtin.status()["local"]["speech_env"].clone();
    assert!(env.get("summary").and_then(Value::as_str).is_some());
    assert!(env.get("binary_path").is_none());
    let bundle = builtin.diagnostics_bundle();
    assert!(bundle["local"]["speech_env"].is_object());
    assert!(bundle["local"]["speech_env"].get("binary_path").is_none());
    assert!(bundle["local"]["audiocpp_env"].is_object());
    assert!(bundle["local"]["audiocpp_env"].get("binary_path").is_none());
    assert_eq!(bundle["local"]["tts_clone_configured"], false);
    builtin.stop_locked_inner(false);
}

#[test]
fn local_tts_clone_manage_persists_ref_guards_active_delete_and_redacts_bundle() {
    use base64::Engine as _;

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    let sample_rate = 24_000u32;
    let samples = sample_rate * 4;
    let data_bytes = samples * 2;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.resize(44 + data_bytes as usize, 0);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&wav);

    let uploaded = builtin
        .local_tts_clone_manage(&serde_json::json!({
            "action": "upload",
            "file_name": "../moss550w.wav",
            "audio_base64": b64,
            "transcript": "让人类永远保持理智，确实是一种奢求。",
        }))
        .unwrap();
    assert_eq!(uploaded["ok"], true);
    assert_eq!(uploaded["tts_clone_ref"]["configured"], true);
    assert_eq!(uploaded["tts_clone_ref"]["file_name"], "moss550w.wav");
    assert_eq!(uploaded["tts_clone_ref"]["mode"], "icl");

    let bundle = builtin.diagnostics_bundle();
    assert_eq!(bundle["local"]["tts_clone_configured"], true);
    assert!(
        !bundle.to_string().contains("让人类永远保持理智"),
        "诊断包不得泄露用户的参考录音台词"
    );

    let updated = builtin
        .local_tts_clone_manage(&serde_json::json!({
            "action": "update_transcript",
            "transcript": "",
        }))
        .unwrap();
    assert_eq!(updated["tts_clone_ref"]["mode"], "x_vector_only");

    // 模拟运行中的 audiocpp_worker 阻止删除正在使用的克隆模型
    let spec = moss_voice::local_models::spec("qwen3_tts_1_7b_clone").unwrap();
    let clone_dir = builtin
        .models
        .write_root_for(spec.id)
        .join("qwen3-tts-1.7b-base-clone");
    std::fs::create_dir_all(&clone_dir).unwrap();
    let model_file = clone_dir.join(spec.required[0]);
    std::fs::File::create(&model_file)
        .unwrap()
        .set_len(spec.size)
        .unwrap();
    assert!(builtin.models.path_if_installed(spec.id).is_some());

    let registry = Arc::new(DbRegistry {
        db: host.db.clone(),
        host: host.clone(),
        settings_file: builtin.settings_file(),
        chat_log_enabled: builtin.debug_trace_enabled.clone(),
        chat_log_epoch: builtin.chat_log_epoch.clone(),
    });
    let server = VoiceServer::start(
        ServerConfig {
            bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            ..Default::default()
        },
        registry,
    )
    .unwrap();
    *builtin.server.lock().unwrap() = Some(server);
    let fake_worker = moss_voice_providers::audio_cpp::AudioCppWorker::from_loopback_url(
        "http://127.0.0.1:9".into(),
        model_file,
        moss_voice::audio_cpp::clone_voices_dir(&builtin.local_clone_root()),
    )
    .unwrap();
    *builtin.audiocpp_worker.lock().unwrap() = Some(fake_worker);
    let err = builtin.model_delete(spec.id).unwrap_err();
    assert_eq!(err.code, "local_model_in_use");
    assert_eq!(err.status, 409);

    builtin.stop();
    builtin.model_delete(spec.id).unwrap();
    assert!(builtin.models.path_if_installed(spec.id).is_none());

    let cleared = builtin
        .local_tts_clone_manage(&serde_json::json!({ "action": "clear" }))
        .unwrap();
    assert_eq!(cleared["tts_clone_ref"]["configured"], false);
}

#[test]
fn n156_local_primary_tts_start_failure_promotes_fallback_instead_of_blocking_voice() {
    use super::conversation::LocalParts;
    use moss_voice_providers::{BoxFuture, Pcm, ProviderError, Tts};

    struct FakeFallback;
    impl Tts for FakeFallback {
        fn synthesize<'a>(&'a self, _text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
            Box::pin(async {
                Ok(Pcm {
                    samples: vec![1],
                    sample_rate: 16_000,
                })
            })
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    let tts_warning = || builtin.tts_warning.lock().unwrap().clone();

    // 主合成正常（没有失败）：什么都不动
    let mut parts = LocalParts::default();
    builtin
        .promote_fallback_if_primary_failed(&mut parts, None)
        .unwrap();
    assert!(parts.tts.is_none());
    assert!(tts_warning().is_none());

    // 主合成启动失败但有备用：升为主合成，不再挂成自己的兜底，并给出降级提示
    let fallback: Arc<dyn Tts> = Arc::new(FakeFallback);
    let mut parts = LocalParts {
        fallback_tts: Some(fallback.clone()),
        ..LocalParts::default()
    };
    builtin
        .promote_fallback_if_primary_failed(
            &mut parts,
            Some((
                "Qwen3-TTS 1.7B",
                "Qwen3-TTS 启动失败：ErrorOutOfDeviceMemory".to_owned(),
            )),
        )
        .expect("有备用本地合成时不得阻断内置语音启动");
    assert!(Arc::ptr_eq(parts.tts.as_ref().unwrap(), &fallback));
    assert!(
        parts.fallback_tts.is_none(),
        "升为主合成后不再同时挂成自己的兜底"
    );
    let warning = tts_warning().expect("语音中心应出现降级提示");
    assert!(
        warning.contains("Qwen3-TTS 1.7B") && warning.contains("备用本地合成"),
        "{warning}"
    );

    // 连备用都没有：才报启动失败，错误里带模型名与原因
    let mut parts = LocalParts::default();
    let err = builtin
        .promote_fallback_if_primary_failed(
            &mut parts,
            Some(("声音克隆", "启动时提前退出".to_owned())),
        )
        .unwrap_err();
    assert!(
        err.message.contains("声音克隆") && err.message.contains("启动时提前退出"),
        "{}",
        err.message
    );

    // 云端主合成构造失败（例如 Edge 配置异常）时，若有备用本地合成，同样降级顶上而不停服
    let bad_models = moss_voice::settings::BuiltinModels {
        llm: Some(moss_voice::settings::BuiltinProvider {
            kind: moss_voice::models::ProviderKind::Openai,
            url: "https://api.example.com/v1".into(),
            model: "gpt-test".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        }),
        asr: Some(moss_voice::settings::BuiltinProvider {
            kind: moss_voice::models::ProviderKind::Openai,
            url: "https://api.example.com/v1".into(),
            model: "whisper-1".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        }),
        tts: Some(moss_voice::settings::BuiltinProvider {
            kind: moss_voice::models::ProviderKind::Edge,
            url: "http://invalid-scheme.example".into(),
            model: "edge-tts".into(),
            voice: "zh-CN-XiaoxiaoNeural".into(),
            prompt_text: String::new(),
            speed: 1.0,
        }),
        ..Default::default()
    };
    {
        let db = builtin.host.db.lock().unwrap();
        db.set_secret("voice.llm.main", "sk-test-llm", 1.0).unwrap();
        db.set_secret("voice.asr.main", "sk-test-asr", 1.0).unwrap();
    }
    let experience = moss_voice::settings::BuiltinLocal::default();
    let mut parts_with_fb = LocalParts {
        fallback_tts: Some(fallback.clone()),
        ..LocalParts::default()
    };
    let (conv, streaming) = builtin
        .conversation(
            &bad_models,
            &mut parts_with_fb,
            &experience,
            None,
            Arc::new(moss_voice_server::TimerStore::new()),
        )
        .expect("云端主 TTS 构造失败但有本地兜底时不得令整服起不来")
        .expect("应成功进入对话模式");
    assert!(streaming);
    assert!(parts_with_fb.tts_promoted_fallback);
    assert!(
        conv.settings
            .model_labels
            .iter()
            .any(|l| l == "TTS:fallback"),
        "模型标签应反映降级：{:?}",
        conv.settings.model_labels
    );
    let warn = tts_warning().expect("应写入云端主合成降级提示");
    assert!(warn.contains("备用本地合成"), "{warn}");

    // 既无主合成也无备用兜底时才返回错误
    let mut parts_empty = LocalParts::default();
    let err = builtin
        .conversation(
            &bad_models,
            &mut parts_empty,
            &experience,
            None,
            Arc::new(moss_voice_server::TimerStore::new()),
        )
        .expect_err("无任何本地兜底时主 TTS 构造失败应返回错误");
    assert_eq!(err.code, "builtin_models_invalid");

    // 启动最终失败时（如端口被占）必须清掉中途写入的 tts_warning，避免停服页残留降级提示
    let blocker = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    let occupied_port = blocker.local_addr().unwrap().port();
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_ws_port = occupied_port;
        s.builtin_http_port = 0;
        Ok(())
    })
    .unwrap();
    *builtin.tts_warning.lock().unwrap() = Some("旧降级提示".into());
    assert!(builtin.start().is_err());
    assert!(
        tts_warning().is_none(),
        "启动失败后必须清空 tts_warning，不得在停服状态显示降级告警"
    );
    drop(blocker);
}

#[test]
fn n162_wait_cue_hot_applies_without_restart_and_colab_reuses_cloud_llm_as_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    let initial = builtin.status();
    assert_eq!(initial["local"]["settings"]["wait_cue"], true);
    assert_eq!(initial["local"]["settings"]["wait_cue_style"], "tone");

    let off = builtin
        .local_save(&serde_json::json!({ "wait_cue": false }))
        .unwrap();
    assert_eq!(off["local"]["settings"]["wait_cue"], false);
    assert_eq!(off["local"]["settings"]["wait_cue_style"], "off");
    assert_eq!(off["hot_applied"], true);
    assert_eq!(off["restarted"], false);

    let on = builtin
        .local_save(&serde_json::json!({ "wait_cue": true }))
        .unwrap();
    assert_eq!(on["local"]["settings"]["wait_cue"], true);
    assert_eq!(on["local"]["settings"]["wait_cue_style"], "tone");
    assert_eq!(on["hot_applied"], true);
    assert_eq!(on["restarted"], false);

    // 配置云端 ASR + TTS + LLM 后，纯云端模式无第二大模型配置（fallback_llm 为 None）；
    // 开启 Colab 接管后，自动将本机已保存的云端 LLM 挂为 fallback_llm
    {
        let guard = builtin.host.db.lock().unwrap();
        for section in [Section::Llm, Section::Asr, Section::Tts] {
            guard
                .set_secret(builtin_secret_name(section), "sk-cloud-key", 1.0)
                .unwrap();
        }
    }
    let models = moss_voice::settings::BuiltinModels {
        llm: Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://api.openai.com/v1".into(),
            model: "gpt-4o-mini".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        }),
        asr: Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://api.openai.com/v1/audio/transcriptions".into(),
            model: "whisper-1".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        }),
        tts: Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://api.openai.com/v1/audio/speech".into(),
            model: "tts-1".into(),
            voice: "alloy".into(),
            prompt_text: String::new(),
            speed: 1.0,
        }),
        ..moss_voice::settings::BuiltinModels::default()
    };
    let exp = BuiltinLocal::default();
    let (conv_cloud_only, _) = builtin
        .conversation(
            &models,
            &mut LocalParts::default(),
            &exp,
            None,
            Arc::new(moss_voice_server::TimerStore::new()),
        )
        .unwrap()
        .unwrap();
    assert!(conv_cloud_only.snapshot_pipeline().fallback_llm.is_none());

    let colab_cfg = (
        moss_voice::colab::BuiltinColab {
            enabled: true,
            url: "https://demo-colab.trycloudflare.com/v1".into(),
            llm_model: "qwen3-vl-8b".into(),
            tts_model: "qwen3-tts".into(),
            tts_voice: "moss".into(),
            tts_speed: 1.0,
        },
        "sk-colab".to_owned(),
    );
    let (conv_with_colab, _) = builtin
        .conversation(
            &models,
            &mut LocalParts::default(),
            &exp,
            Some(&colab_cfg),
            Arc::new(moss_voice_server::TimerStore::new()),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        conv_with_colab
            .snapshot_pipeline()
            .fallback_llm
            .as_ref()
            .and_then(|fb| fb.model_name())
            .as_deref(),
        Some("gpt-4o-mini")
    );
}

#[test]
fn n167_edge_tts_keeps_existing_doubao_secret_across_switch_and_builds_conversation() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    let listed = builtin
        .models_list(
            Section::Tts,
            &SectionInput {
                kind: ProviderKind::Edge,
                ..SectionInput::default()
            },
        )
        .unwrap();
    assert_eq!(listed["ok"], true);
    assert!(
        listed["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some("zh-CN-XiaoxiaoNeural"))
    );

    // 1. 先存豆包合成密钥
    let saved_doubao = builtin
        .models_save(
            &ModelsInput {
                llm: Some(SectionInput {
                    url: "https://api.openai.com/v1".into(),
                    api_key: "sk-llm-key".into(),
                    model: "gpt-4o-mini".into(),
                    ..SectionInput::default()
                }),
                asr: Some(SectionInput {
                    url: "https://api.openai.com/v1/audio/transcriptions".into(),
                    api_key: "sk-asr-key".into(),
                    model: "whisper-1".into(),
                    ..SectionInput::default()
                }),
                tts: Some(SectionInput {
                    kind: ProviderKind::Doubao,
                    api_key: "doubao-tts-secret".into(),
                    voice: "zh_female_vv_uranus_bigtts".into(),
                    speed: Some(1.0),
                    ..SectionInput::default()
                }),
            },
            &[],
        )
        .unwrap();
    assert_eq!(saved_doubao["models"]["tts"]["kind"], "doubao");
    assert_eq!(saved_doubao["models"]["tts"]["key_set"], true);
    assert_eq!(
        builtin.secret(Section::Tts).unwrap().as_deref(),
        Some("doubao-tts-secret")
    );

    // 2. 切到微软 Edge 保存（甚至再改一次 Edge 音色）：不读、不发、不删除已保存的豆包密钥
    let saved_edge = builtin
        .models_save(
            &ModelsInput {
                tts: Some(SectionInput {
                    kind: ProviderKind::Edge,
                    voice: "zh-CN-XiaoxiaoNeural".into(),
                    speed: Some(1.1),
                    ..SectionInput::default()
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(saved_edge["models"]["tts"]["configured"], true);
    assert_eq!(saved_edge["models"]["tts"]["kind"], "edge");
    assert_eq!(saved_edge["models"]["tts"]["key_set"], true);
    assert_eq!(
        builtin.secret(Section::Tts).unwrap().as_deref(),
        Some("doubao-tts-secret")
    );

    let saved_edge_2 = builtin
        .models_save(
            &ModelsInput {
                tts: Some(SectionInput {
                    kind: ProviderKind::Edge,
                    voice: "zh-CN-YunxiNeural".into(),
                    speed: Some(1.15),
                    ..SectionInput::default()
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(saved_edge_2["models"]["tts"]["voice"], "zh-CN-YunxiNeural");
    assert_eq!(
        builtin.secret(Section::Tts).unwrap().as_deref(),
        Some("doubao-tts-secret")
    );

    // Edge 对话流水线正常组装，且 Edge 探测不会读取密钥
    assert_eq!(
        builtin
            .secret_or_same_origin(
                Section::Tts,
                &SectionInput {
                    kind: ProviderKind::Edge,
                    voice: "zh-CN-YunxiNeural".into(),
                    ..SectionInput::default()
                },
            )
            .unwrap(),
        None
    );
    let settings = builtin.settings();
    let (conv, streaming_tts) = builtin
        .conversation(
            &settings.builtin_models,
            &mut LocalParts::default(),
            &settings.builtin_local,
            None,
            Arc::new(moss_voice_server::TimerStore::new()),
        )
        .unwrap()
        .unwrap();
    assert!(
        streaming_tts,
        "n230 起 Edge TTS 支持真流式增量解码与边收边播"
    );
    assert!(
        conv.settings
            .model_labels
            .iter()
            .any(|l| l == "TTS:edge/zh-CN-YunxiNeural")
    );

    // 异源第三方地址在切回前不能偷用保留的豆包密钥
    assert_eq!(
        builtin
            .secret_or_same_origin(
                Section::Tts,
                &SectionInput {
                    kind: ProviderKind::Openai,
                    url: "https://other.example.com/v1".into(),
                    model: "tts-1".into(),
                    voice: "alloy".into(),
                    ..SectionInput::default()
                },
            )
            .unwrap(),
        None
    );

    // 3. 切回豆包（密钥栏留空）：原有豆包密钥仍在且可直接复用
    let doubao_blank_key = SectionInput {
        kind: ProviderKind::Doubao,
        api_key: String::new(),
        voice: "zh_female_vv_uranus_bigtts".into(),
        speed: Some(1.0),
        ..SectionInput::default()
    };
    assert_eq!(
        builtin
            .secret_or_same_origin(Section::Tts, &doubao_blank_key)
            .unwrap()
            .as_deref(),
        Some("doubao-tts-secret")
    );
    let restored_doubao = builtin
        .models_save(
            &ModelsInput {
                tts: Some(doubao_blank_key),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(restored_doubao["models"]["tts"]["kind"], "doubao");
    assert_eq!(restored_doubao["models"]["tts"]["key_set"], true);
    assert_eq!(
        builtin.secret(Section::Tts).unwrap().as_deref(),
        Some("doubao-tts-secret")
    );

    let dead_port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let probe = builtin
        .models_test(
            Section::Tts,
            &SectionInput {
                kind: ProviderKind::Edge,
                url: format!("ws://127.0.0.1:{dead_port}/edge/v1"),
                voice: "zh-CN-XiaoxiaoNeural".into(),
                speed: Some(1.0),
                ..SectionInput::default()
            },
        )
        .unwrap();
    assert_eq!(probe["ok"], false);
    assert!(
        probe["detail"]
            .as_str()
            .is_some_and(|d| d.contains("微软 Edge")),
        "{probe}"
    );
}

#[test]
fn n168_streaming_paraformer_maps_engine_and_saves_in_local_settings() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    assert_eq!(
        super::conversation::helper_asr_engine(Engine::StreamingParaformer),
        AsrEngine::StreamingParaformer
    );
    assert!(AsrEngine::StreamingParaformer.streaming());

    let status = builtin.status();
    let paraformer = status["local"]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "paraformer_streaming")
        .expect("local.models 应包含 paraformer_streaming");
    assert_eq!(paraformer["kind"], "asr");
    assert_eq!(paraformer["engine"], "streaming_paraformer");
    assert_eq!(paraformer["streaming"], true);
    assert_eq!(paraformer["size"], 237_202_501u64);

    let saved = builtin
        .local_save(&serde_json::json!({
            "asr": true,
            "asr_model": "paraformer_streaming"
        }))
        .unwrap();
    assert_eq!(saved["local"]["settings"]["asr"], true);
    assert_eq!(
        saved["local"]["settings"]["asr_model"],
        "paraformer_streaming"
    );
}

#[test]
fn n169_melo_tts_maps_vits_engine_and_saves_single_speaker_in_local_settings() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    assert_eq!(
        super::conversation::helper_tts_engine(Engine::Vits),
        Some(TtsEngine::Vits)
    );

    let status = builtin.status();
    let melo = status["local"]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "melo_tts_zh_en")
        .expect("local.models 应包含 melo_tts_zh_en");
    assert_eq!(melo["kind"], "tts");
    assert_eq!(melo["engine"], "vits");
    assert!(melo["voices"].is_null(), "单女声模型按单音色处理");
    assert_eq!(melo["speed_adjustable"], true);
    assert_eq!(melo["size"], 167_006_755u64);

    let saved = builtin
        .local_save(&serde_json::json!({
            "tts": true,
            "tts_model": "melo_tts_zh_en",
            "tts_speed": 1.1
        }))
        .unwrap();
    assert_eq!(saved["local"]["settings"]["tts"], true);
    assert_eq!(saved["local"]["settings"]["tts_model"], "melo_tts_zh_en");
}

#[test]
fn n178_wait_cue_style_hot_switches_all_three_modes_and_migrates_legacy_false() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("settings.json"),
        r#"{"voice":{"builtin_local":{"wait_cue":false}}}"#,
    )
    .unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    let migrated = builtin.status();
    assert_eq!(migrated["local"]["settings"]["wait_cue"], false);
    assert_eq!(migrated["local"]["settings"]["wait_cue_style"], "off");

    for (next_style, expected_bool) in [("voice", true), ("off", false), ("tone", true)] {
        let updated = builtin
            .local_save(&serde_json::json!({ "wait_cue_style": next_style }))
            .unwrap();
        assert_eq!(updated["local"]["settings"]["wait_cue_style"], next_style);
        assert_eq!(updated["local"]["settings"]["wait_cue"], expected_bool);
        assert_eq!(updated["hot_applied"], true);
        assert_eq!(updated["restarted"], false);
    }

    let err = builtin
        .local_save(&serde_json::json!({ "wait_cue_style": "beep" }))
        .unwrap_err();
    assert_eq!(err.status, 400);
}

#[test]
fn n239_barge_in_mode_migrates_legacy_false_and_validates_local_save() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("settings.json"),
        r#"{"voice":{"builtin_local":{"barge_in":false,"vad":true}}}"#,
    )
    .unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    // 旧配置 `barge_in: false`（缺 `barge_in_mode`）自动迁为 `auto` 且镜像 `barge_in: true`
    let migrated = builtin.status();
    assert_eq!(migrated["local"]["settings"]["barge_in_mode"], "auto");
    assert_eq!(migrated["local"]["settings"]["barge_in"], true);

    // 通过新字段切换 `off` 与 `auto` 同步镜像旧布尔字段
    let off = builtin
        .local_save(&serde_json::json!({ "barge_in_mode": "off" }))
        .unwrap();
    assert_eq!(off["local"]["settings"]["barge_in_mode"], "off");
    assert_eq!(off["local"]["settings"]["barge_in"], false);

    let auto = builtin
        .local_save(&serde_json::json!({ "barge_in_mode": "auto" }))
        .unwrap();
    assert_eq!(auto["local"]["settings"]["barge_in_mode"], "auto");
    assert_eq!(auto["local"]["settings"]["barge_in"], true);

    // 兼容旧调用只传布尔 `barge_in`
    let legacy_off = builtin
        .local_save(&serde_json::json!({ "barge_in": false }))
        .unwrap();
    assert_eq!(legacy_off["local"]["settings"]["barge_in_mode"], "off");
    assert_eq!(legacy_off["local"]["settings"]["barge_in"], false);

    let legacy_on = builtin
        .local_save(&serde_json::json!({ "barge_in": true }))
        .unwrap();
    assert_eq!(legacy_on["local"]["settings"]["barge_in_mode"], "auto");
    assert_eq!(legacy_on["local"]["settings"]["barge_in"], true);

    // 两字段同传且一致允许通过
    let dual_ok = builtin
        .local_save(&serde_json::json!({ "barge_in_mode": "off", "barge_in": false }))
        .unwrap();
    assert_eq!(dual_ok["local"]["settings"]["barge_in_mode"], "off");
    assert_eq!(dual_ok["local"]["settings"]["barge_in"], false);

    // 两字段同传冲突或非法值必须 400 拒绝且不改写磁盘
    for bad in [
        serde_json::json!({ "barge_in_mode": "auto", "barge_in": false }),
        serde_json::json!({ "barge_in_mode": "off", "barge_in": true }),
        serde_json::json!({ "barge_in_mode": "always" }),
        serde_json::json!({ "barge_in_mode": "" }),
        serde_json::json!({ "barge_in_mode": 123 }),
    ] {
        let err = builtin.local_save(&bad).unwrap_err();
        assert_eq!(err.status, 400, "payload={bad}");
        assert_eq!(
            builtin.settings().builtin_local.barge_in_mode,
            moss_voice::settings::BargeInMode::Off
        );
        assert!(!builtin.settings().builtin_local.barge_in);
    }
}

#[test]
fn n229_p1_hot_swap_tts_llm_jev_and_classify_boundaries() {
    use super::lifecycle::{SecretChanges, SettingsApplyKind};
    use moss_voice::models::{ModelsInput, ProviderKind, Section, SectionInput};
    use moss_voice_server::ServerMode;

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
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
            url: "https://api.openai.com/v1/audio/transcriptions".into(),
            model: "whisper-1".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        s.builtin_models.llm = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://api.openai.com/v1/chat/completions".into(),
            model: "gpt-4o-mini".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        s.builtin_models.tts = Some(moss_voice::settings::BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://api.openai.com/v1/audio/speech".into(),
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
    let initial_ws_port = builtin.server.lock().unwrap().as_ref().unwrap().ws_port();
    assert!(initial_ws_port > 0);

    // 1) 运行中从 OpenAI TTS 热切换到 Edge TTS：不重启服务（端口不变）、hot_applied=true、restarted=false
    let tts_swapped = builtin
        .models_save(
            &ModelsInput {
                tts: Some(SectionInput {
                    kind: ProviderKind::Edge,
                    voice: "zh-CN-XiaoxiaoNeural".into(),
                    speed: Some(1.0),
                    ..SectionInput::default()
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(tts_swapped["hot_applied"], true);
    assert_eq!(tts_swapped["restarted"], false);
    assert_eq!(
        builtin.server.lock().unwrap().as_ref().unwrap().ws_port(),
        initial_ws_port,
        "热替换 TTS 不得重启监听端口"
    );
    assert_eq!(
        builtin
            .server
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .snapshot_tts()
            .unwrap()
            .label
            .as_deref(),
        Some("TTS:edge/zh-CN-XiaoxiaoNeural")
    );

    // 2) 运行中热切换云端 LLM：不重启服务、PipelineBundle 同步更新
    let llm_swapped = builtin
        .models_save(
            &ModelsInput {
                llm: Some(SectionInput {
                    kind: ProviderKind::Openai,
                    url: "https://api.deepseek.com/v1/chat/completions".into(),
                    model: "deepseek-chat".into(),
                    api_key: "sk-deepseek".into(),
                    ..SectionInput::default()
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
    assert_eq!(llm_swapped["hot_applied"], true);
    assert_eq!(llm_swapped["restarted"], false);
    assert_eq!(
        builtin.server.lock().unwrap().as_ref().unwrap().ws_port(),
        initial_ws_port
    );
    assert_eq!(
        builtin
            .server
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .snapshot_pipeline()
            .unwrap()
            .llm_label
            .as_deref(),
        Some("LLM:deepseek-chat")
    );
    let diag_events = builtin
        .server
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .status()
        .events;
    assert!(
        diag_events
            .iter()
            .any(|e| e.text.contains("TTS:tts-1 → TTS:edge/zh-CN-XiaoxiaoNeural")),
        "热替换日志必须记录 TTS 从旧模型切到新模型：{:?}",
        diag_events.iter().map(|e| &e.text).collect::<Vec<_>>()
    );
    assert!(
        diag_events
            .iter()
            .any(|e| e.text.contains("LLM:gpt-4o-mini → LLM:deepseek-chat")),
        "热替换日志必须记录 LLM 从旧模型切到新模型：{:?}",
        diag_events.iter().map(|e| &e.text).collect::<Vec<_>>()
    );

    // 3) 切换云端 Jev 开启与关闭均走热替换不重启，且诊断日志明确写出「→ 模型」与「模型 → 关闭」
    let jev_on = builtin
        .jev_save(
            Some(&serde_json::json!({
                "voice_enabled": true,
                "model": "typesafe/jev-1.5-mini",
                "api_key": "sk-or-test-jev",
            })),
            false,
        )
        .unwrap();
    assert_eq!(jev_on["hot_applied"], true);
    assert_eq!(jev_on["restarted"], false);
    assert_eq!(
        builtin.server.lock().unwrap().as_ref().unwrap().ws_port(),
        initial_ws_port
    );
    let jev_off = builtin
        .local_save(&serde_json::json!({ "jev_filter_enabled": false }))
        .unwrap();
    assert_eq!(jev_off["hot_applied"], true);
    assert_eq!(jev_off["restarted"], false);
    assert_eq!(
        builtin.server.lock().unwrap().as_ref().unwrap().ws_port(),
        initial_ws_port
    );
    let jev_events = builtin
        .server
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .status()
        .events;
    assert!(
        jev_events
            .iter()
            .any(|e| e.text.contains("Jev → Jev:typesafe/jev-1.5-mini")),
        "开启 Jev 热替换日志必须记录新模型：{:?}",
        jev_events.iter().map(|e| &e.text).collect::<Vec<_>>()
    );
    assert!(
        jev_events
            .iter()
            .any(|e| e.text.contains("Jev Jev:typesafe/jev-1.5-mini → 关闭")),
        "关闭 Jev 热替换日志必须记录旧模型 → 关闭：{:?}",
        jev_events.iter().map(|e| &e.text).collect::<Vec<_>>()
    );

    // 4) 分类边界验证：重型 GPU 互换、本地 ASR、活动轮次切换不同 Helper TTS 均须回退 FullRestart
    let base = builtin.settings();
    let mut barge_next = base.clone();
    barge_next.builtin_local.barge_in_mode =
        if base.builtin_local.barge_in_mode == moss_voice::settings::BargeInMode::Auto {
            moss_voice::settings::BargeInMode::Off
        } else {
            moss_voice::settings::BargeInMode::Auto
        };
    barge_next.builtin_local.barge_in = barge_next.builtin_local.barge_in_mode.is_auto();
    assert_eq!(
        builtin.classify_settings_change(
            &base,
            &barge_next,
            SecretChanges::default(),
            ServerMode::Chat,
            false
        ),
        SettingsApplyKind::FullRestart
    );
    // 安装两个假 Helper TTS 与两个重型 GPU TTS 目录验证分流边界
    let models_root = temp.path().join("models");
    for id in ["kokoro", "matcha_zh_en", "qwen3_tts_0_6b", "qwen3_tts_1_7b"] {
        let spec = local_models::spec(id).unwrap();
        let target = local_models::install_path(&models_root, spec);
        match spec.archive {
            local_models::Archive::File => {
                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                std::fs::File::create(&target)
                    .unwrap()
                    .set_len(spec.size)
                    .unwrap();
            }
            local_models::Archive::TarBz2 { .. } | local_models::Archive::TarGz { .. } => {
                std::fs::create_dir_all(&target).unwrap();
                for req in spec.required {
                    let p = target.join(req);
                    if let Some(parent) = p.parent() {
                        std::fs::create_dir_all(parent).unwrap();
                    }
                    std::fs::write(&p, b"stub").unwrap();
                }
            }
            local_models::Archive::Directory { .. } => {
                std::fs::create_dir_all(&target).unwrap();
                for (rel, len) in std::iter::once((spec.path, spec.size))
                    .chain(spec.extras.iter().map(|e| (e.path, e.size)))
                {
                    let rel_name = rel.rsplit('/').next().unwrap_or(rel);
                    let p = target.join(rel_name);
                    std::fs::File::create(&p).unwrap().set_len(len).unwrap();
                }
            }
        }
        assert!(
            builtin.models.path_if_installed(id).is_some(),
            "测试桩模型应识别为已安装：{id}"
        );
    }
    let mut helper_a = base.clone();
    helper_a.builtin_local.tts = true;
    helper_a.builtin_local.tts_model = "kokoro".into();
    let mut helper_b = helper_a.clone();
    helper_b.builtin_local.tts_model = "matcha_zh_en".into();
    assert_eq!(
        builtin.classify_settings_change(
            &helper_a,
            &helper_b,
            SecretChanges::default(),
            ServerMode::Chat,
            true
        ),
        SettingsApplyKind::FullRestart,
        "在途播报期间切换不同 Helper TTS 必须退回 P0 护栏重启"
    );
    assert_eq!(
        builtin.classify_settings_change(
            &helper_a,
            &helper_b,
            SecretChanges::default(),
            ServerMode::Chat,
            false
        ),
        SettingsApplyKind::HotSwap {
            tts: true,
            asr: false,
            llm: false,
            jev: false
        }
    );
    let mut gpu_a = base.clone();
    gpu_a.builtin_local.tts = true;
    gpu_a.builtin_local.tts_model = "qwen3_tts_0_6b".into();
    let mut gpu_b = gpu_a.clone();
    gpu_b.builtin_local.tts_model = "qwen3_tts_1_7b".into();
    assert_eq!(
        builtin.classify_settings_change(
            &gpu_a,
            &gpu_b,
            SecretChanges::default(),
            ServerMode::Chat,
            false
        ),
        SettingsApplyKind::FullRestart,
        "不同重型 GPU TTS 互换必须走 P0 护栏重启，避免 8 GB 显存双份常驻"
    );
    assert_eq!(
        builtin.classify_settings_change(
            &gpu_a,
            &base,
            SecretChanges::default(),
            ServerMode::Chat,
            true
        ),
        SettingsApplyKind::HotSwap {
            tts: true,
            asr: false,
            llm: false,
            jev: false
        },
        "Qwen3-TTS 切到云端 Edge 即使有在途对话也应走热替换"
    );

    // 4a) 主合成为云端时，改动本地兜底模型/音色必须分类为 HotSwap { tts: true } 并真正热换，不能返回 None 忽略
    let mut fb_prev = base.clone();
    fb_prev.builtin_local.tts = false;
    fb_prev.builtin_local.tts_model = "kokoro".into();
    fb_prev.builtin_local.tts_speaker = 50;
    let mut fb_next_model = fb_prev.clone();
    fb_next_model.builtin_local.tts_model = "matcha_zh_en".into();
    assert_eq!(
        builtin.classify_settings_change(
            &fb_prev,
            &fb_next_model,
            SecretChanges::default(),
            ServerMode::Chat,
            false
        ),
        SettingsApplyKind::HotSwap {
            tts: true,
            asr: false,
            llm: false,
            jev: false,
        },
        "主合成为云端时修改本地兜底模型必须触发 TTS 热替换"
    );
    let mut fb_next_spk = fb_prev.clone();
    fb_next_spk.builtin_local.tts_speaker = 45;
    assert_eq!(
        builtin.classify_settings_change(
            &fb_prev,
            &fb_next_spk,
            SecretChanges::default(),
            ServerMode::Chat,
            false
        ),
        SettingsApplyKind::HotSwap {
            tts: true,
            asr: false,
            llm: false,
            jev: false,
        },
        "主合成为云端时修改本地兜底音色必须触发 TTS 热替换"
    );
    let fb_swapped = builtin
        .local_save(&serde_json::json!({ "tts_model": "matcha_zh_en" }))
        .unwrap();
    assert_eq!(fb_swapped["hot_applied"], true);
    assert_eq!(fb_swapped["restarted"], false);
    assert_eq!(
        builtin.server.lock().unwrap().as_ref().unwrap().ws_port(),
        initial_ws_port
    );

    // 4b) 热替换构建失败（如缺少 Qwen3-TTS 推理引擎）时保留旧运行中 Edge TTS，绝不停服；
    //     且 applied_runtime 基线停留在旧运行态，后续只改 LLM 时不会静默吞掉未生效的 TTS 差异
    let failed_gpu_swap = builtin.local_save(&serde_json::json!({
        "tts": true,
        "tts_model": "qwen3_tts_0_6b"
    }));
    assert!(failed_gpu_swap.is_err(), "缺少 speech 二进制时热替换应报错");
    assert!(builtin.running(), "热替换构建失败不得停掉正在运行的服务");
    assert_eq!(
        builtin
            .server
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .snapshot_tts()
            .unwrap()
            .label
            .as_deref(),
        Some("TTS:edge/zh-CN-XiaoxiaoNeural"),
        "热替换构建失败时原运行中 Edge TTS 必须完整保留"
    );
    let drift_check = builtin.models_save(
        &ModelsInput {
            llm: Some(SectionInput {
                kind: ProviderKind::Openai,
                url: "https://api.deepseek.com/v1/chat/completions".into(),
                model: "deepseek-reasoner".into(),
                api_key: "sk-deepseek".into(),
                ..SectionInput::default()
            }),
            ..ModelsInput::default()
        },
        &[],
    );
    assert!(
        drift_check.is_err(),
        "上次 TTS 热替换失败后，下次仅改 LLM 仍须以运行态基线尝试对齐未生效的 TTS，避免运行态与 settings.json 静默漂移"
    );
    // 恢复本地 tts=false 后，连带未生效的 LLM 改动一并热换成功且不断连
    let recovered = builtin
        .local_save(&serde_json::json!({ "tts": false }))
        .unwrap();
    assert_eq!(recovered["hot_applied"], true);
    assert_eq!(recovered["restarted"], false);
    assert_eq!(
        builtin
            .server
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .snapshot_pipeline()
            .unwrap()
            .llm_label
            .as_deref(),
        Some("LLM:deepseek-reasoner"),
        "恢复有效 TTS 后，先前未生效的 LLM 改动也应按运行态基线一并热同步"
    );
    assert!(
        !builtin.has_conflicting_heavy_gpu_tts(),
        "无重型 GPU 合成、无加载中重型兜底、无保活受管克隆时无显存冲突"
    );

    // 5) 清理 TTS 退化为 Echo 模式必须走 FullRestart
    let cleared_tts = builtin
        .models_save(&ModelsInput::default(), &[Section::Tts])
        .unwrap();
    assert_eq!(cleared_tts["restarted"], true);
    assert_eq!(cleared_tts["hot_applied"], false);
    assert_eq!(
        builtin.server.lock().unwrap().as_ref().unwrap().mode(),
        ServerMode::Echo
    );

    builtin.stop();
}
