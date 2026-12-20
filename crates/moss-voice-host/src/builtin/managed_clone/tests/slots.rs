use super::*;

#[test]
fn all_live_gpt_workers_are_tracked_reused_and_stopped_together() {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    let spawn_dummy = |name: &str, variant: gpt::GptSovitsVariant| {
        let worker = gpt::GptSovitsWorker::from_child_for_test(
            spawn_dummy_child(),
            temp.path().join(name),
            variant,
            gpt::Backend::Cpu,
        );
        Arc::new(Mutex::new(worker))
    };

    assert!(!builtin.managed_gpt_alive());
    let chat_v2 = spawn_dummy("chat-v2", gpt::GptSovitsVariant::V2ProPlus);
    let preview_v5 = spawn_dummy("preview-v5", gpt::GptSovitsVariant::V5);
    builtin
        .managed_clone
        .managed_gpt
        .lock()
        .unwrap()
        .extend([Arc::downgrade(&chat_v2), Arc::downgrade(&preview_v5)]);
    assert!(builtin.managed_gpt_alive());

    // 试听另一个版本结束后 preview_v5 释放并退出，但对话持有的 chat_v2 仍在跑：
    // 存活判断不能因最近启动的实例已退出而漏判，且不同语速请求也直接复用同一 chat_v2 子进程并清理失效弱引用
    drop(preview_v5);
    assert!(builtin.managed_gpt_alive());
    let reused = builtin
        .managed_gpt_sovits_tts(
            gpt::GptSovitsVariant::V2ProPlus,
            1.25,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert!(Arc::ptr_eq(&reused.worker, &chat_v2));
    assert_eq!(reused.speed, 1.25);
    assert_eq!(builtin.managed_clone.managed_gpt.lock().unwrap().len(), 1);

    // 对话拿着 v2、试听又起了 v5 时，stop_managed_gpt 必须把保活槽位与所有活着的实例一起停掉
    let active_v5 = spawn_dummy("active-v5", gpt::GptSovitsVariant::V5);
    builtin
        .managed_clone
        .managed_gpt
        .lock()
        .unwrap()
        .push(Arc::downgrade(&active_v5));
    assert!(worker_alive(&chat_v2) && worker_alive(&active_v5));
    builtin.stop_managed_gpt(&AtomicBool::new(false)).unwrap();
    assert!(!worker_alive(&chat_v2));
    assert!(!worker_alive(&active_v5));
    assert!(!builtin.managed_gpt_alive());
    assert!(builtin.managed_clone.managed_gpt.lock().unwrap().is_empty());
    assert!(builtin.managed_clone.warm_clone.lock().unwrap().is_empty());
}

#[test]
fn warm_clone_worker_survives_preview_and_restarts_until_switched_or_stopped() {
    let temp = tempfile::tempdir().unwrap();
    let free_port = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    {
        let db = host.db.lock().unwrap();
        db.set_secret("voice.llm.main", "sk-test-llm", 1.0).unwrap();
        db.set_secret("voice.asr.main", "sk-test-asr", 1.0).unwrap();
    }
    let cloud = |url: &str, model: &str| moss_voice::settings::BuiltinProvider {
        kind: ProviderKind::Openai,
        url: url.into(),
        model: model.into(),
        voice: "alloy".into(),
        prompt_text: String::new(),
        speed: 1.0,
    };
    let mut initial = VoiceSettings {
        builtin_ws_port: free_port(),
        builtin_http_port: free_port(),
        ..Default::default()
    };
    initial.builtin_models.llm = Some(cloud("https://llm.example.test/v1", "gpt-test"));
    initial.builtin_models.asr = Some(cloud(
        "https://asr.example.test/v1/audio/transcriptions",
        "whisper-1",
    ));
    moss_voice::settings::save(&temp.path().join("settings.json"), &initial).unwrap();

    let builtin = init(Some(host)).0.unwrap();
    let spawn_index = |name: &str| {
        Arc::new(Mutex::new(runtime::IndexWorker::from_child_for_test(
            spawn_dummy_child(),
            temp.path().join(name),
        )))
    };

    // 0) 服务未运行时走真实的 PreviewActive（preview_managed_clone）与整链试跑（managed_clone_tts(pin_warm=false)）：
    // 两者都不得向 warm_clone 写入任何槽位，临时句柄释放即回收进程
    let (mock_port, mock_srv) = spawn_mock_wav_server(1);
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_indextts = true;
        Ok(())
    })
    .unwrap();
    let transient = Arc::new(Mutex::new(
        runtime::IndexWorker::from_child_for_test(
            spawn_dummy_child(),
            temp.path().join("transient-index"),
        )
        .with_port_for_test(mock_port),
    ));
    *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&transient);
    let preview_res = builtin
        .managed_clone_action(CloneAction::PreviewActive)
        .unwrap();
    assert_eq!(preview_res["ok"], true);
    mock_srv.join().unwrap();
    let (chain_tts, _) = builtin
        .managed_clone_tts(
            &builtin.settings().builtin_local,
            &AtomicBool::new(false),
            false,
        )
        .unwrap()
        .unwrap();
    assert!(builtin.managed_clone.warm_clone.lock().unwrap().is_empty());
    drop(chain_tts);
    drop(transient);
    assert!(
        !builtin.managed_index_alive(),
        "停服态 PreviewActive 与 pin_warm=false 整链测试结束后不得暗中常驻子进程"
    );
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_indextts = false;
        Ok(())
    })
    .unwrap();

    // 1) 试听成功签发凭据时写入 warm_clone.tested：临时 ManagedIndexTts 被 drop 后子进程保持存活供启用
    let idx_worker = spawn_index("preview-index");
    *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&idx_worker);
    let preview_handle = builtin
        .managed_index_tts(1.0, &AtomicBool::new(false))
        .unwrap();
    assert!(Arc::ptr_eq(&preview_handle.worker, &idx_worker));
    let sel = tts_selection(&builtin.settings());
    builtin.managed_clone.clone_setup.lock().unwrap().tested = Some(TestedClone {
        receipt: "rcpt-1".into(),
        engine: runtime::Engine::IndexTts,
        generation: None,
        tts_selection: sel,
    });
    builtin.set_tested_warm_clone(
        WarmCloneWorker::Index(preview_handle.worker.clone()),
        runtime::Engine::IndexTts,
        None,
    );
    drop(preview_handle);
    drop(idx_worker);
    builtin.evict_unused_warm_clone(false);
    assert!(
        builtin.managed_index_alive(),
        "试听结束后子进程须保持存活供启用"
    );

    // 1b) 停服态下即使 settings.json 勾选了受管克隆，一旦试听凭据失效/取消，evict 立即回收保活进程
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_indextts = true;
        Ok(())
    })
    .unwrap();
    builtin.managed_clone.clone_setup.lock().unwrap().tested = None;
    builtin.evict_unused_warm_clone(false);
    assert!(
        !builtin.managed_index_alive(),
        "停服态无有效凭据时不得仅凭静态设置滞留保活进程"
    );

    // 2) 服务运行中启用并调语速重启：0 秒复用同一子进程，不重新拉起 Python
    let running_worker = spawn_index("running-index");
    let expected_ptr = Arc::as_ptr(&running_worker);
    *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&running_worker);
    builtin.pin_active_warm_clone(WarmCloneWorker::Index(running_worker));
    builtin.start().unwrap();
    assert!(builtin.running());
    builtin.local_save(&json!({"tts_speed": 1.2})).unwrap();
    let fast_handle = builtin
        .managed_index_tts(1.2, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(Arc::as_ptr(&fast_handle.worker), expected_ptr);
    assert_eq!(fast_handle.speed, 1.2);
    drop(fast_handle);
    assert!(
        builtin.managed_index_alive(),
        "服务运行中普通设置重启须复用同一子进程"
    );

    // 3) 切换为其他 TTS 来源（如关闭本地/受管合成改走云端）：立即释放保活进程
    builtin.local_save(&json!({"tts": false})).unwrap();
    assert!(
        !builtin.managed_index_alive(),
        "切走 TTS 来源后立即结束受管克隆进程"
    );
    assert!(builtin.managed_clone.warm_clone.lock().unwrap().is_empty());

    // 4) 显式停止内置语音服务（stop）也会立即结束保活进程
    let idx_worker_2 = spawn_index("active-index-2");
    *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&idx_worker_2);
    builtin.pin_active_warm_clone(WarmCloneWorker::Index(idx_worker_2));
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_indextts = true;
        Ok(())
    })
    .unwrap();
    builtin.restart_if_running().unwrap();
    assert!(builtin.managed_index_alive());
    builtin.stop();
    assert!(
        !builtin.managed_index_alive(),
        "显式停止服务时立即回收受管克隆子进程"
    );

    // 5) 退出阶段（clone_shutting_down = true）晚到的保活写入立即终止进程且不入槽位
    let late_worker = spawn_index("late-shutdown-index");
    let late_weak = Arc::downgrade(&late_worker);
    builtin.shutdown();
    builtin.pin_active_warm_clone(WarmCloneWorker::Index(late_worker));
    assert!(builtin.managed_clone.warm_clone.lock().unwrap().is_empty());
    assert!(
        late_weak
            .upgrade()
            .is_none_or(|w| !w.lock().unwrap().is_alive()),
        "退出阶段不得再滞留任何保活子进程"
    );
}

#[test]
fn mixed_engine_preview_preserves_active_across_unrelated_restart_and_prioritizes_active_under_memory_pressure()
 {
    let temp = tempfile::tempdir().unwrap();
    let builtin = init_chat_ready_builtin(temp.path());

    // 1) 服务在 GPT-SoVITS v2 上运行并固定在 active 槽位
    let v2_worker = Arc::new(Mutex::new(gpt::GptSovitsWorker::from_child_for_test(
        spawn_dummy_child(),
        temp.path().join("active-gpt-v2"),
        gpt::GptSovitsVariant::V2ProPlus,
        gpt::Backend::Cpu,
    )));
    let v2_ptr = Arc::as_ptr(&v2_worker);
    builtin
        .managed_clone
        .managed_gpt
        .lock()
        .unwrap()
        .push(Arc::downgrade(&v2_worker));
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_gpt_sovits = Some(gpt::GptSovitsVariant::V2ProPlus);
        Ok(())
    })
    .unwrap();
    builtin.start().unwrap();
    drop(v2_worker);
    assert!(builtin.running() && builtin.managed_gpt_alive());

    // 2) 用户对 IndexTTS「准备并试听」：evict_tested_warm_clone_except 不得接触 active 槽位里的 v2
    builtin.evict_tested_warm_clone_except(runtime::Engine::IndexTts);
    assert!(
        builtin
            .managed_clone
            .warm_clone
            .lock()
            .unwrap()
            .active
            .is_some(),
        "准备其他引擎试听时不得解除当前正在使用的 active 固定句柄"
    );
    let idx_worker = Arc::new(Mutex::new(runtime::IndexWorker::from_child_for_test(
        spawn_dummy_child(),
        temp.path().join("tested-index"),
    )));
    *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&idx_worker);
    builtin.managed_clone.clone_setup.lock().unwrap().tested = Some(TestedClone {
        receipt: "rcpt-mixed".into(),
        engine: runtime::Engine::IndexTts,
        generation: None,
        tts_selection: tts_selection(&builtin.settings()),
    });
    builtin.set_tested_warm_clone(
        WarmCloneWorker::Index(idx_worker),
        runtime::Engine::IndexTts,
        None,
    );

    // 模拟极端情况：即使重启前 active 槽位曾为空，restart_if_running 也必须先重新固定运行中的 v2 再停对话
    builtin.managed_clone.warm_clone.lock().unwrap().active = None;

    // 3) 用户不启用 IndexTTS，改一个无关设置（barge_in）触发 restart_if_running：v2 零冷加载原址复用
    builtin.local_save(&json!({"barge_in": false})).unwrap();
    assert!(builtin.running());
    let reused_v2 = builtin
        .managed_gpt_sovits_tts(
            gpt::GptSovitsVariant::V2ProPlus,
            1.0,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(
        Arc::as_ptr(&reused_v2.worker),
        v2_ptr,
        "改无关设置重启后必须原址复用运行中的 GPT v2，不得冷加载"
    );
    drop(reused_v2);
    assert!(builtin.managed_gpt_alive());

    // 4) 内存宽裕时 tested（IndexTTS）保留；内存吃紧时 active 优先，自动释放 tested（IndexTTS）
    let idx_for_pressure = if builtin.managed_index_alive() {
        builtin
            .managed_clone
            .managed_index
            .lock()
            .unwrap()
            .upgrade()
            .unwrap()
    } else {
        let fresh = Arc::new(Mutex::new(runtime::IndexWorker::from_child_for_test(
            spawn_dummy_child(),
            temp.path().join("tested-index-2"),
        )));
        *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&fresh);
        builtin.set_tested_warm_clone(
            WarmCloneWorker::Index(fresh.clone()),
            runtime::Engine::IndexTts,
            None,
        );
        fresh
    };
    drop(idx_for_pressure);
    builtin.evict_unused_warm_clone_with(false, Instant::now(), Some(16 << 30));
    assert!(builtin.managed_gpt_alive() && builtin.managed_index_alive());

    // 可用内存跌破共存下限时：优先保留 active（GPT v2），立即释放 tested（IndexTTS）
    builtin.evict_unused_warm_clone_with(true, Instant::now(), Some(1 << 30));
    assert!(
        builtin.managed_gpt_alive(),
        "内存紧张时必须优先保留正在对话的 active 进程"
    );
    assert!(
        !builtin.managed_index_alive(),
        "内存紧张时必须释放未启用的 tested 进程"
    );

    // 5) active 尚未加载而 tested 占着另一引擎、剩余内存不足以再加载 active（如剩 3 GiB < v2 所需 6 GiB）时：
    // 启动前必须先释放 tested 为 active 腾出内存，避免 second_worker_check 拒绝 active
    builtin.stop();
    let cold_tested_idx = Arc::new(Mutex::new(runtime::IndexWorker::from_child_for_test(
        spawn_dummy_child(),
        temp.path().join("tested-blocks-cold-active"),
    )));
    *builtin.managed_clone.managed_index.lock().unwrap() = Arc::downgrade(&cold_tested_idx);
    builtin.managed_clone.clone_setup.lock().unwrap().tested = Some(TestedClone {
        receipt: "rcpt-cold-active".into(),
        engine: runtime::Engine::IndexTts,
        generation: None,
        tts_selection: tts_selection(&builtin.settings()),
    });
    builtin.set_tested_warm_clone(
        WarmCloneWorker::Index(cold_tested_idx),
        runtime::Engine::IndexTts,
        None,
    );
    assert!(builtin.managed_index_alive() && !builtin.managed_gpt_alive());
    builtin.evict_unused_warm_clone_with(true, Instant::now(), Some(3 << 30));
    assert!(
        !builtin.managed_index_alive(),
        "active 即将冷加载且剩余内存装不下双模型时，必须优先释放 tested"
    );

    builtin.shutdown();
}
