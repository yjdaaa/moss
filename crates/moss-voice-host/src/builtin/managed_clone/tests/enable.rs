use super::*;

#[test]
fn clone_activation_requires_a_successful_preview_and_preserves_existing_tts() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    let before = tts_selection(&builtin.settings());
    let error = builtin
        .managed_clone_action(CloneAction::Enable {
            receipt: "unissued".into(),
        })
        .unwrap_err();
    assert!(error.message.contains("成功试听"));
    let error = builtin
        .local_save(&json!({"tts": true, "tts_model": QWEN}))
        .unwrap_err();
    assert!(error.message.contains("试听"));
    assert_eq!(tts_selection(&builtin.settings()), before);
    assert!(audio_cpp::read_clone_meta(&builtin.local_clone_root()).is_none());
}

#[test]
fn gpt_sovits_actions_use_the_contract_ids_and_reject_unprepared_enable() {
    let action: CloneAction =
        serde_json::from_str(r#"{"action":"prepare","engine":"gpt_sovits_v5"}"#).unwrap();
    assert!(matches!(
        action,
        CloneAction::Prepare {
            engine: runtime::Engine::GptSovitsV5,
            switch_backend: None,
        }
    ));
    // 改用显卡重新准备：只认 "cuda"，其他取值与未知字段值一律拒绝
    let action: CloneAction = serde_json::from_str(
        r#"{"action":"prepare","engine":"gpt_sovits","switch_backend":"cuda"}"#,
    )
    .unwrap();
    assert!(matches!(
        action,
        CloneAction::Prepare {
            engine: runtime::Engine::GptSovits,
            switch_backend: Some(SwitchBackend::Cuda),
        }
    ));
    assert!(
        serde_json::from_str::<CloneAction>(
            r#"{"action":"prepare","engine":"gpt_sovits","switch_backend":"cpu"}"#
        )
        .is_err()
    );
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    // 没有当前受管引擎时不能试听
    let error = builtin
        .managed_clone_action(CloneAction::PreviewActive)
        .unwrap_err();
    assert!(error.message.contains("未启用"));
    // 引擎环境已移除时，带着旧凭据启用也要失败，且不改设置、不留示例参考音
    let before = tts_selection(&builtin.settings());
    let tested = TestedClone {
        receipt: "r".into(),
        engine: runtime::Engine::GptSovits,
        generation: None,
        tts_selection: before.clone(),
    };
    let error = builtin.enable_tested_clone(&tested).unwrap_err();
    assert!(error.message.contains("已移除"), "{}", error.message);
    assert_eq!(tts_selection(&builtin.settings()), before);
    assert_eq!(builtin.settings().builtin_local.managed_gpt_sovits, None);
    // 选用的版本进入试听选择指纹：版本变了，旧试听凭据不能再用来启用
    let mut changed = builtin.settings();
    changed.builtin_local.managed_gpt_sovits = Some(gpt::GptSovitsVariant::V2ProPlus);
    assert_ne!(tts_selection(&changed), before);
}

#[test]
fn switching_to_cuda_is_validated_server_side_and_blocks_new_gpt_workers_while_reinstalling() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    // 什么都没准备好（环境不是按 CPU 准备的）：前端说要改用显卡也不照办，且不开始下载
    let error = builtin
        .managed_clone_action(CloneAction::Prepare {
            engine: runtime::Engine::GptSovits,
            switch_backend: Some(SwitchBackend::Cuda),
        })
        .unwrap_err();
    assert_eq!(error.code, "clone_setup_failed");
    assert!(
        error.message.contains("现在不能改用显卡重新准备"),
        "{}",
        error.message
    );
    assert!(
        builtin
            .managed_clone
            .clone_setup
            .lock()
            .unwrap()
            .running
            .is_none()
    );
    let downloaded = std::fs::read_dir(builtin.models.root().join(".runtime"))
        .map(|entries| {
            entries
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("gpt-sovits"))
        })
        .unwrap_or(false);
    assert!(!downloaded, "校验不通过时不能开始准备");
    // 重装环境期间不启动新的 GPT-SoVITS 进程；守卫结束后标记清除
    {
        let _guard = builtin
            .begin_gpt_reinstall(&AtomicBool::new(false))
            .unwrap();
        assert!(
            builtin
                .managed_clone
                .clone_setup
                .lock()
                .unwrap()
                .reinstalling_gpt
        );
        let error = builtin
            .managed_gpt_sovits_tts(
                gpt::GptSovitsVariant::V2ProPlus,
                1.0,
                &AtomicBool::new(false),
            )
            .err()
            .unwrap();
        assert!(error.message.contains("重新准备"), "{}", error.message);
    }
    assert!(
        !builtin
            .managed_clone
            .clone_setup
            .lock()
            .unwrap()
            .reinstalling_gpt
    );
    let error = builtin
        .managed_gpt_sovits_tts(
            gpt::GptSovitsVariant::V2ProPlus,
            1.0,
            &AtomicBool::new(false),
        )
        .err()
        .unwrap();
    assert!(!error.message.contains("重新准备"), "{}", error.message);
}

#[test]
fn managed_index_worker_switches_to_short_steady_timeout_after_first_successful_synthesis() {
    let temp = tempfile::tempdir().unwrap();
    let builtin = init_chat_ready_builtin(temp.path());
    let (port, mock_srv) = spawn_mock_wav_server(1);
    let worker = Arc::new(Mutex::new(
        runtime::IndexWorker::from_child_for_test(
            spawn_dummy_child(),
            temp.path().join("timeout-switch-index"),
        )
        .with_port_for_test(port),
    ));
    *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&worker);

    {
        let w = worker.lock().unwrap();
        assert!(!w.has_synthesized());
        assert!(w.audio_timeout() >= Duration::from_secs(60));
    }

    let tts = builtin
        .managed_index_tts(1.0, &AtomicBool::new(false))
        .unwrap();
    let pcm = crate::block_on(tts.synthesize("首句合成成功后切换短超时")).unwrap();
    assert!(!pcm.samples.is_empty());
    mock_srv.join().unwrap();

    {
        let w = worker.lock().unwrap();
        assert!(w.has_synthesized());
        assert_eq!(w.audio_timeout(), runtime::STEADY_AUDIO_TIMEOUT);
    }
    let next_provider = tts.provider().unwrap();
    drop(next_provider);
    drop(tts);
    drop(worker);
    builtin.shutdown();
}

#[test]
fn managed_gpt_sovits_reference_follows_the_variant_rules() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    // 没有保存过参考录音：用内置示例（4 秒多，两个版本都满足要求）
    for variant in gpt::GptSovitsVariant::ALL {
        let (voice, prompt) = gpt_reference(variant, root).unwrap();
        assert_eq!(voice, gpt::SAMPLE_VOICE);
        assert_eq!(prompt, runtime::SAMPLE_TRANSCRIPT);
    }
    let store = |seconds: usize, transcript: &str| {
        let samples: Vec<i16> = (0..24_000 * seconds)
            .map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16)
            .collect();
        let wav = moss_voice_providers::wav::encode_wav(&samples, 24_000);
        let b64 = moss_voice::models::audio_data_url(&wav, "audio/wav");
        let wav = audio_cpp::parse_clone_wav_upload(&b64, "mine.wav").unwrap();
        audio_cpp::store_clone_reference(root, &wav, transcript).unwrap()
    };
    // 8 秒带原话：两个版本都按原样使用
    let meta = store(8, "你好，今天天气不错。");
    for variant in gpt::GptSovitsVariant::ALL {
        let (voice, prompt) = gpt_reference(variant, root).unwrap();
        assert_eq!(voice, format!("ref_{}.wav", meta.generation));
        assert_eq!(prompt, "你好，今天天气不错。");
    }
    // 12 秒：v2ProPlus 由桥接程序截取并不带原话；v5 要求重录，说明里写明当前时长
    store(12, "你好，今天天气不错。");
    let (_, prompt) = gpt_reference(gpt::GptSovitsVariant::V2ProPlus, root).unwrap();
    assert_eq!(prompt, "");
    let error = gpt_reference(gpt::GptSovitsVariant::V5, root).unwrap_err();
    assert!(error.message.contains("12.0") && error.message.contains("重新录"));
    // 没写原话：v2ProPlus 可以，v5 提示补原话
    store(6, "");
    assert!(gpt_reference(gpt::GptSovitsVariant::V2ProPlus, root).is_ok());
    let error = gpt_reference(gpt::GptSovitsVariant::V5, root).unwrap_err();
    assert!(error.message.contains("原话"));
}

#[test]
fn detect_reports_tested_and_active_engine_and_clears_tested_on_generation_or_tts_change() {
    let temp = tempfile::tempdir().unwrap();
    let builtin = init_chat_ready_builtin(temp.path());

    let initial = builtin.managed_clone_action(CloneAction::Detect).unwrap();
    assert!(initial["tested"].is_null());
    assert!(initial["active_engine"].is_null());

    // 1) 试听成功后（warm 存活）：Detect 返回 tested { engine, generation_ok: true, warm: true }，绝不泄露 receipt 原文
    let idx_worker = Arc::new(Mutex::new(runtime::IndexWorker::from_child_for_test(
        spawn_dummy_child(),
        temp.path().join("detect-tested-index"),
    )));
    *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&idx_worker);
    builtin.managed_clone.clone_setup.lock().unwrap().tested = Some(TestedClone {
        receipt: "secret-receipt-never-expose".into(),
        engine: runtime::Engine::IndexTts,
        generation: None,
        tts_selection: tts_selection(&builtin.settings()),
    });
    builtin.set_tested_warm_clone(
        WarmCloneWorker::Index(idx_worker),
        runtime::Engine::IndexTts,
        None,
    );
    let detected = builtin.managed_clone_action(CloneAction::Detect).unwrap();
    let raw_json = serde_json::to_string(&detected).unwrap();
    assert!(
        !raw_json.contains("secret-receipt-never-expose"),
        "Detect 不得返回一次性回执字符串本身"
    );
    assert_eq!(
        detected["tested"],
        json!({"engine": "index_tts", "generation_ok": true, "warm": true})
    );

    // 2) 预热进程空闲超时回收后：回执仍有效，warm 变为 false
    let armed_at = builtin
        .managed_clone
        .warm_clone
        .lock()
        .unwrap()
        .tested
        .as_ref()
        .unwrap()
        .armed_at;
    builtin.reap_expired_warm_clone(armed_at + TESTED_WARM_IDLE_TIMEOUT);
    let cold_detected = builtin.managed_clone_action(CloneAction::Detect).unwrap();
    assert_eq!(
        cold_detected["tested"],
        json!({"engine": "index_tts", "generation_ok": true, "warm": false})
    );

    // 3) 参考音 generation 变化后：Detect 返回的 tested 清空
    let samples: Vec<i16> = (0..24_000 * 5)
        .map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16)
        .collect();
    let wav = moss_voice_providers::wav::encode_wav(&samples, 24_000);
    let b64 = moss_voice::models::audio_data_url(&wav, "audio/wav");
    builtin
        .local_tts_clone_manage(&json!({
            "action": "upload",
            "audio_base64": b64,
            "file_name": "gen_change.wav",
            "transcript": "参考音色代次变化测试。"
        }))
        .unwrap();
    let after_gen = builtin.managed_clone_action(CloneAction::Detect).unwrap();
    assert!(
        after_gen["tested"].is_null(),
        "参考音 generation 变化后 Detect.tested 必须清空: {}",
        after_gen["tested"]
    );

    // 4) 重新签发匹配当前 generation 的试听记录，随后修改 TTS 选择：Detect 返回的 tested 清空
    let cur_gen = audio_cpp::read_clone_meta(&builtin.local_clone_root()).map(|m| m.generation);
    builtin.managed_clone.clone_setup.lock().unwrap().tested = Some(TestedClone {
        receipt: "rcpt-tts-change".into(),
        engine: runtime::Engine::GptSovits,
        generation: cur_gen,
        tts_selection: tts_selection(&builtin.settings()),
    });
    let matched = builtin.managed_clone_action(CloneAction::Detect).unwrap();
    assert_eq!(matched["tested"]["engine"], "gpt_sovits");
    builtin.local_save(&json!({"tts_speed": 1.3})).unwrap();
    let after_tts = builtin.managed_clone_action(CloneAction::Detect).unwrap();
    assert!(
        after_tts["tested"].is_null(),
        "TTS 选择变化后 Detect.tested 必须清空: {}",
        after_tts["tested"]
    );

    // 5) active_engine 反映当前已启用的受管引擎（含 indextts -> index_tts），Colab 接管时为空
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_indextts = true;
        s.builtin_local.managed_gpt_sovits = None;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        builtin.managed_clone_action(CloneAction::Detect).unwrap()["active_engine"],
        "index_tts"
    );
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_indextts = false;
        s.builtin_local.managed_gpt_sovits = Some(gpt::GptSovitsVariant::V2ProPlus);
        Ok(())
    })
    .unwrap();
    assert_eq!(
        builtin.managed_clone_action(CloneAction::Detect).unwrap()["active_engine"],
        "gpt_sovits"
    );
    {
        let db = builtin.host.db.lock().unwrap();
        db.set_secret(moss_voice::colab::COLAB_SECRET_NAME, "colab-key", 1.0)
            .unwrap();
    }
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_colab.enabled = true;
        s.builtin_colab.url = "https://colab.example.test/v1".into();
        Ok(())
    })
    .unwrap();
    assert!(builtin.managed_clone_action(CloneAction::Detect).unwrap()["active_engine"].is_null());

    builtin.shutdown();
}
