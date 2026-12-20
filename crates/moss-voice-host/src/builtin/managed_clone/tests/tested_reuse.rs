use super::*;

#[test]
fn tested_warm_clone_reuses_on_enable_and_stopped_start_and_expires_on_idle_or_generation_change() {
    let temp = tempfile::tempdir().unwrap();
    let builtin = init_chat_ready_builtin(temp.path());
    runtime::fake_install_index_for_test(builtin.models.root());

    let spawn_index = |name: &str| {
        Arc::new(Mutex::new(runtime::IndexWorker::from_child_for_test(
            spawn_dummy_child(),
            temp.path().join(name),
        )))
    };

    // 1) 服务运行状态下点「启用」（enabling 保留路径）：消耗回执、停掉旧引擎并 0 秒复用已试听 worker
    let old_gpt = Arc::new(Mutex::new(gpt::GptSovitsWorker::from_child_for_test(
        spawn_dummy_child(),
        temp.path().join("old-gpt"),
        gpt::GptSovitsVariant::V2ProPlus,
        gpt::Backend::Cpu,
    )));
    builtin
        .managed_clone
        .managed_gpt
        .lock()
        .unwrap()
        .push(Arc::downgrade(&old_gpt));
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_gpt_sovits = Some(gpt::GptSovitsVariant::V2ProPlus);
        Ok(())
    })
    .unwrap();
    builtin.start().unwrap();
    drop(old_gpt);
    assert!(builtin.managed_gpt_alive());

    let tested_running = spawn_index("enable-while-running");
    let tested_running_ptr = Arc::as_ptr(&tested_running);
    *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&tested_running);
    builtin.managed_clone.clone_setup.lock().unwrap().tested = Some(TestedClone {
        receipt: "rcpt-enable-running".into(),
        engine: runtime::Engine::IndexTts,
        generation: None,
        tts_selection: tts_selection(&builtin.settings()),
    });
    builtin.set_tested_warm_clone(
        WarmCloneWorker::Index(tested_running),
        runtime::Engine::IndexTts,
        None,
    );
    let res = builtin
        .managed_clone_action(CloneAction::Enable {
            receipt: "rcpt-enable-running".into(),
        })
        .unwrap();
    assert_eq!(res["restarted"], true);
    assert!(
        !builtin.managed_gpt_alive(),
        "启用新克隆引擎后旧 GPT-SoVITS 进程须立即释放"
    );
    assert!(builtin.managed_index_alive());
    let active_idx = builtin
        .managed_index_tts(1.0, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(
        Arc::as_ptr(&active_idx.worker),
        tested_running_ptr,
        "运行态启用必须经 enabling 路径直接复用已试听子进程"
    );
    drop(active_idx);

    // 2) 服务停止状态下点「启用」，随后调 start()：启用后 worker 保持存活并在 start 时 0 秒复用
    builtin.stop();
    assert!(!builtin.running() && !builtin.managed_index_alive());
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_indextts = false;
        Ok(())
    })
    .unwrap();

    let tested_stopped = spawn_index("enable-while-stopped");
    let tested_stopped_ptr = Arc::as_ptr(&tested_stopped);
    *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&tested_stopped);
    builtin.managed_clone.clone_setup.lock().unwrap().tested = Some(TestedClone {
        receipt: "rcpt-enable-stopped".into(),
        engine: runtime::Engine::IndexTts,
        generation: None,
        tts_selection: tts_selection(&builtin.settings()),
    });
    builtin.set_tested_warm_clone(
        WarmCloneWorker::Index(tested_stopped),
        runtime::Engine::IndexTts,
        None,
    );
    let res = builtin
        .managed_clone_action(CloneAction::Enable {
            receipt: "rcpt-enable-stopped".into(),
        })
        .unwrap();
    assert_eq!(res["restarted"], false);
    assert!(!builtin.running());
    assert!(
        builtin.managed_index_alive(),
        "停服态点击启用消耗回执后必须继续保留已试听子进程至下次启动"
    );
    builtin.start().unwrap();
    assert!(builtin.running());
    let started_idx = builtin
        .managed_index_tts(1.0, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(
        Arc::as_ptr(&started_idx.worker),
        tested_stopped_ptr,
        "停服态启用后下次 start 必须直接复用该子进程"
    );
    assert!(
        builtin
            .managed_clone
            .warm_clone
            .lock()
            .unwrap()
            .tested
            .is_none(),
        "启动服务接管到 active 后清空 awaiting_start 暂存项"
    );
    drop(started_idx);

    // 3) 空闲超时释放：tested 在未超时前保留，满 TESTED_WARM_IDLE_TIMEOUT 立即释放，而 active 不受空闲超时影响
    let active_ptr_before_idle = Arc::as_ptr(
        &builtin
            .managed_index_tts(1.0, &AtomicBool::new(false))
            .unwrap()
            .worker,
    );
    let idle_gpt = Arc::new(Mutex::new(gpt::GptSovitsWorker::from_child_for_test(
        spawn_dummy_child(),
        temp.path().join("idle-tested-gpt"),
        gpt::GptSovitsVariant::V2ProPlus,
        gpt::Backend::Cpu,
    )));
    builtin
        .managed_clone
        .managed_gpt
        .lock()
        .unwrap()
        .push(Arc::downgrade(&idle_gpt));
    builtin.managed_clone.clone_setup.lock().unwrap().tested = Some(TestedClone {
        receipt: "rcpt-idle".into(),
        engine: runtime::Engine::GptSovits,
        generation: None,
        tts_selection: tts_selection(&builtin.settings()),
    });
    builtin.set_tested_warm_clone(
        WarmCloneWorker::Gpt {
            variant: gpt::GptSovitsVariant::V2ProPlus,
            worker: idle_gpt,
        },
        runtime::Engine::GptSovits,
        None,
    );
    let armed_at = builtin
        .managed_clone
        .warm_clone
        .lock()
        .unwrap()
        .tested
        .as_ref()
        .unwrap()
        .armed_at;
    builtin.reap_expired_warm_clone(armed_at + TESTED_WARM_IDLE_TIMEOUT - Duration::from_secs(1));
    assert!(
        builtin.managed_gpt_alive(),
        "未达空闲上限前不得提前杀掉待启用进程"
    );
    builtin.reap_expired_warm_clone(armed_at + TESTED_WARM_IDLE_TIMEOUT);
    assert!(
        !builtin.managed_gpt_alive(),
        "达到 TESTED_WARM_IDLE_TIMEOUT 后必须释放未启用的试听子进程"
    );
    assert_eq!(
        Arc::as_ptr(
            &builtin
                .managed_index_tts(1.0, &AtomicBool::new(false))
                .unwrap()
                .worker
        ),
        active_ptr_before_idle,
        "正在服务对话的 active 进程不受试听空闲超时影响"
    );

    // 4) 参考音 generation 变化释放：上传新参考录音后立即释放试听待启用子进程，旧回执启用报“参考音色已更换”
    builtin.stop();
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_indextts = false;
        Ok(())
    })
    .unwrap();
    let gen_worker = spawn_index("gen-change-index");
    *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&gen_worker);
    builtin.managed_clone.clone_setup.lock().unwrap().tested = Some(TestedClone {
        receipt: "rcpt-gen".into(),
        engine: runtime::Engine::IndexTts,
        generation: None,
        tts_selection: tts_selection(&builtin.settings()),
    });
    builtin.set_tested_warm_clone(
        WarmCloneWorker::Index(gen_worker),
        runtime::Engine::IndexTts,
        None,
    );
    assert!(builtin.managed_index_alive());

    let samples: Vec<i16> = (0..24_000 * 5)
        .map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16)
        .collect();
    let wav = moss_voice_providers::wav::encode_wav(&samples, 24_000);
    let b64 = moss_voice::models::audio_data_url(&wav, "audio/wav");
    builtin
        .local_tts_clone_manage(&json!({
            "action": "upload",
            "audio_base64": b64,
            "file_name": "new_ref.wav",
            "transcript": "这是新上传的参考录音原话。"
        }))
        .unwrap();
    assert!(
        !builtin.managed_index_alive(),
        "上传新参考录音改变 generation 后必须立即释放旧试听保活进程"
    );
    let gen_err = builtin
        .managed_clone_action(CloneAction::Enable {
            receipt: "rcpt-gen".into(),
        })
        .unwrap_err();
    assert!(
        gen_err.message.contains("参考音色已更换"),
        "{}",
        gen_err.message
    );

    builtin.shutdown();
}

#[test]
fn preview_results_include_preview_text_and_voice_source_without_paths() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();

    let (port, srv) = spawn_mock_wav_server(3);
    let idx_worker = Arc::new(Mutex::new(
        runtime::IndexWorker::from_child_for_test(
            spawn_dummy_child(),
            temp.path().join("preview-src-idx"),
        )
        .with_port_for_test(port),
    ));
    *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&idx_worker);
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_indextts = true;
        Ok(())
    })
    .unwrap();

    // 1) 未保存参考录音：voice_source 为 "sample"，带 preview_text，不含任何路径
    let sample_preview = builtin
        .managed_clone_action(CloneAction::PreviewActive)
        .unwrap();
    assert_eq!(sample_preview["preview_text"], SAMPLE_TEXT);
    assert_eq!(sample_preview["voice_source"], "sample");
    let serialized = sample_preview.to_string();
    assert!(
        !serialized.contains(&temp.path().display().to_string()),
        "预览返回不得包含本机路径: {serialized}"
    );

    // 2) 保存用户参考录音后：PreviewActive 与 GPT-SoVITS 预览均返回 voice_source = "reference"
    let b64 = moss_voice::models::audio_data_url(runtime::SAMPLE_WAV, "audio/wav");
    let wav = audio_cpp::parse_clone_wav_upload(&b64, "user.wav").unwrap();
    audio_cpp::store_clone_reference(&builtin.local_clone_root(), &wav, "用户自己的参考原话")
        .unwrap();

    let ref_preview = builtin
        .managed_clone_action(CloneAction::PreviewActive)
        .unwrap();
    assert_eq!(ref_preview["preview_text"], SAMPLE_TEXT);
    assert_eq!(ref_preview["voice_source"], "reference");
    assert!(!ref_preview.to_string().contains("user.wav"));

    let gpt_worker = Arc::new(Mutex::new(
        gpt::GptSovitsWorker::from_child_for_test(
            spawn_dummy_child(),
            temp.path().join("preview-src-gpt"),
            gpt::GptSovitsVariant::V2ProPlus,
            gpt::Backend::Cpu,
        )
        .with_port_for_test(port),
    ));
    builtin
        .managed_clone
        .managed_gpt
        .lock()
        .unwrap()
        .push(Arc::downgrade(&gpt_worker));
    let (gpt_preview, _warm) = builtin
        .preview_gpt_sovits(
            gpt::GptSovitsVariant::V2ProPlus,
            1.0,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(gpt_preview["preview_text"], SAMPLE_TEXT);
    assert_eq!(gpt_preview["voice_source"], "reference");
    assert_eq!(gpt_preview["device"], "cpu");

    srv.join().unwrap();
    idx_worker.lock().unwrap().stop();
    gpt_worker.lock().unwrap().stop();
    builtin.shutdown();
}
