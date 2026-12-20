use super::*;

#[test]
fn background_clone_load_lifecycle_starts_nonblocking_cancels_on_stop_and_restarts_without_lock_stall()
 {
    let temp = tempfile::tempdir().unwrap();
    let builtin = init_chat_ready_builtin(temp.path());
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_gpt_sovits = Some(gpt::GptSovitsVariant::V2ProPlus);
        Ok(())
    })
    .unwrap();

    // 1) fake worker 仍在加载时 start() 立即返回且 running() 为真，status 从 loading 变为 ready 并写诊断事件
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let spawn_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls_for_spawner = spawn_calls.clone();
    let work_root = temp.path().to_path_buf();
    builtin.set_test_clone_spawner(Some(Arc::new(move |_engine, cancel| {
        calls_for_spawner.fetch_add(1, Ordering::SeqCst);
        let _ = entered_tx.send(());
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            if release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_millis(20))
                .is_ok()
            {
                break;
            }
        }
        let worker = Arc::new(Mutex::new(gpt::GptSovitsWorker::from_child_for_test(
            spawn_dummy_child(),
            work_root.join("bg-gpt-1"),
            gpt::GptSovitsVariant::V2ProPlus,
            gpt::Backend::Cpu,
        )));
        Ok(TestSpawnedCloneWorker {
            worker: WarmCloneWorker::Gpt {
                variant: gpt::GptSovitsVariant::V2ProPlus,
                worker,
            },
            device: "cpu",
            fell_back_from_cuda: true,
            cuda_fallback_reason: Some("CUDA 显存不足".into()),
        })
    })));

    // 假加载在测试后面 `release_tx.send` 之前一直卡住：start() 能返回、且返回时状态仍是 loading、
    // 加载线程还没被放行，就确定地证明 start() 没被冷加载阻塞（不用挂钟计时，满载并行时不误报）
    let started_status = builtin.start().unwrap();
    assert_eq!(
        started_status["local"]["managed_clone_state"], "loading",
        "start() 不得被受管克隆模型冷加载阻塞：返回时后台加载必须尚未完成"
    );
    assert!(builtin.running());
    assert_eq!(started_status["local"]["managed_clone_state"], "loading");
    assert!(started_status["local"]["managed_clone_elapsed_secs"].is_u64());
    assert!(started_status["local"]["managed_clone_error"].is_null());
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(
        builtin.status()["local"]["managed_clone_state"],
        "loading",
        "worker 未就绪前状态保持 loading"
    );

    // 放行后台加载完成 → 状态变为 ready、固定到 active、写诊断事件（含耗时与从 CUDA 退回 CPU）
    release_tx.send(()).unwrap();
    let wait_deadline = Instant::now() + Duration::from_secs(3);
    while builtin.status()["local"]["managed_clone_state"] != "ready" {
        assert!(Instant::now() < wait_deadline, "等待 ready 超时");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        builtin
            .managed_clone
            .warm_clone
            .lock()
            .unwrap()
            .active
            .is_some()
    );
    let events = builtin.status()["events"].as_array().cloned().unwrap();
    assert!(
        events.iter().any(|ev| {
            ev["text"]
                .as_str()
                .is_some_and(|t| t.contains("从 CUDA 退回 CPU 加载完成") && t.contains("耗时"))
        }),
        "加载完成须记录包含耗时与 CUDA→CPU 回退的诊断事件: {events:?}"
    );

    // 已有存活 active worker 时改设置重启：直接挂上，不再启动后台加载线程
    assert_eq!(spawn_calls.load(Ordering::SeqCst), 1);
    builtin.local_save(&json!({"barge_in": false})).unwrap();
    assert_eq!(
        spawn_calls.load(Ordering::SeqCst),
        1,
        "重启路径已有存活 active worker 时不得重新拉起后台加载"
    );
    assert_eq!(builtin.status()["local"]["managed_clone_state"], "ready");

    // 2) 加载中调用 stop()：立即取消加载，即使后台刚构造出 worker 也不得固定进 active 或残留存活进程
    builtin.stop();
    assert!(builtin.managed_clone.warm_clone.lock().unwrap().is_empty());
    let (stop_entered_tx, stop_entered_rx) = std::sync::mpsc::channel::<()>();
    let late_worker_holder: Arc<Mutex<Option<Arc<Mutex<runtime::IndexWorker>>>>> =
        Arc::new(Mutex::new(None));
    let holder_clone = late_worker_holder.clone();
    let cancel_observed = Arc::new(AtomicBool::new(false));
    let cancel_observed_clone = cancel_observed.clone();
    let work_root_2 = temp.path().to_path_buf();
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_gpt_sovits = None;
        s.builtin_local.managed_indextts = true;
        Ok(())
    })
    .unwrap();
    builtin.set_test_clone_spawner(Some(Arc::new(move |_engine, cancel| {
        let _ = stop_entered_tx.send(());
        while !cancel.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(15));
        }
        cancel_observed_clone.store(true, Ordering::Release);
        // 模拟极端竞态：取消发生的同一瞬间底层刚产出子进程句柄
        let w = Arc::new(Mutex::new(runtime::IndexWorker::from_child_for_test(
            spawn_dummy_child(),
            work_root_2.join("late-cancelled-index"),
        )));
        *holder_clone.lock().unwrap() = Some(w.clone());
        Ok(TestSpawnedCloneWorker {
            worker: WarmCloneWorker::Index(w),
            device: "cuda",
            fell_back_from_cuda: false,
            cuda_fallback_reason: None,
        })
    })));
    builtin.start().unwrap();
    stop_entered_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    let stop_began = Instant::now();
    let stopped_status = builtin.stop();
    assert!(
        stop_began.elapsed() < Duration::from_secs(2),
        "加载中停止服务不得被后台加载卡住"
    );
    assert!(!builtin.running());
    assert!(stopped_status["local"]["managed_clone_state"].is_null());
    builtin.wait_managed_clone_bg_loads();
    assert!(cancel_observed.load(Ordering::Acquire));
    assert!(
        builtin.managed_clone.warm_clone.lock().unwrap().is_empty(),
        "停止后不得把被取消启动的 worker 留进 active"
    );
    let late = late_worker_holder.lock().unwrap().take().unwrap();
    assert!(
        !late.lock().unwrap().is_alive(),
        "已被取消的服务启动所产出的晚到子进程必须立即终止"
    );

    // 3) 加载中修改设置触发重启：不被 lifecycle 锁卡住，取消旧加载并切换到新一次启动
    let gen_counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gen_counter_clone = gen_counter.clone();
    let (first_in_tx, first_in_rx) = std::sync::mpsc::channel::<()>();
    let (second_go_tx, second_go_rx) = std::sync::mpsc::channel::<()>();
    let second_go_rx = Arc::new(Mutex::new(second_go_rx));
    let first_cancelled = Arc::new(AtomicBool::new(false));
    let first_cancelled_clone = first_cancelled.clone();
    let work_root_3 = temp.path().to_path_buf();
    builtin.set_test_clone_spawner(Some(Arc::new(move |_engine, cancel| {
        let seq = gen_counter_clone.fetch_add(1, Ordering::SeqCst) + 1;
        if seq == 1 {
            let _ = first_in_tx.send(());
            while !cancel.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(15));
            }
            first_cancelled_clone.store(true, Ordering::Release);
            return Err("已取消".into());
        }
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            if second_go_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_millis(20))
                .is_ok()
            {
                break;
            }
        }
        let w = Arc::new(Mutex::new(runtime::IndexWorker::from_child_for_test(
            spawn_dummy_child(),
            work_root_3.join("restarted-index"),
        )));
        Ok(TestSpawnedCloneWorker {
            worker: WarmCloneWorker::Index(w),
            device: "cuda",
            fell_back_from_cuda: false,
            cuda_fallback_reason: None,
        })
    })));
    builtin.start().unwrap();
    first_in_rx.recv_timeout(Duration::from_secs(2)).unwrap();

    let save_began = Instant::now();
    let saved = builtin.local_save(&json!({"barge_in": true})).unwrap();
    assert!(
        save_began.elapsed() < Duration::from_secs(2),
        "加载中设置重启不得被 lifecycle 锁卡住"
    );
    assert_eq!(saved["restarted"], true);
    assert_eq!(saved["local"]["managed_clone_state"], "loading");

    second_go_tx.send(()).unwrap();
    let ready_deadline = Instant::now() + Duration::from_secs(3);
    while builtin.status()["local"]["managed_clone_state"] != "ready" {
        assert!(Instant::now() < ready_deadline, "重启后等待 ready 超时");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(first_cancelled.load(Ordering::Acquire));
    assert!(
        builtin
            .managed_clone
            .warm_clone
            .lock()
            .unwrap()
            .active
            .is_some()
    );

    builtin.shutdown();
}

#[test]
fn background_clone_synthesis_waits_for_ready_is_interruptible_skips_fallback_while_loading_and_falls_back_on_failure()
 {
    struct CountingFallbackTts {
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl Tts for CountingFallbackTts {
        fn synthesize<'a>(&'a self, _text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                Ok(Pcm {
                    samples: vec![600, -600, 600, -600],
                    sample_rate: 24_000,
                })
            })
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let builtin = init_chat_ready_builtin(temp.path());
    moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
        s.builtin_local.managed_indextts = true;
        Ok(())
    })
    .unwrap();

    // 1) 加载期间合成等待就绪信号，绝不提前切去备用音色；就绪后用克隆音色回答
    let (mock_port, mock_srv) = spawn_mock_wav_server(1);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
    let ready_rx = Arc::new(Mutex::new(ready_rx));
    let work_root = temp.path().to_path_buf();
    builtin.set_test_clone_spawner(Some(Arc::new(move |_engine, cancel| {
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            if ready_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_millis(20))
                .is_ok()
            {
                break;
            }
        }
        let w = Arc::new(Mutex::new(
            runtime::IndexWorker::from_child_for_test(
                spawn_dummy_child(),
                work_root.join("synth-wait-index"),
            )
            .with_port_for_test(mock_port),
        ));
        Ok(TestSpawnedCloneWorker {
            worker: WarmCloneWorker::Index(w),
            device: "cuda",
            fell_back_from_cuda: false,
            cuda_fallback_reason: None,
        })
    })));

    let fallback_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let settings = builtin.settings();
    let mut parts = super::conversation::LocalParts {
        fallback_tts: Some(Arc::new(CountingFallbackTts {
            calls: fallback_calls.clone(),
        })),
        ..Default::default()
    };
    let (chat, _) = builtin
        .conversation(
            &settings.builtin_models,
            &mut parts,
            &settings.builtin_local,
            None,
            Arc::new(moss_voice_server::TimerStore::new()),
        )
        .unwrap()
        .unwrap();
    let chat_tts = chat.snapshot_tts().tts.clone();
    builtin.activate_managed_clone_load(parts.pending_clone_load.take());

    crate::block_on(async {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Pcm>();
        let tts_for_task = chat_tts.clone();
        let synth_task =
            tokio::spawn(async move { tts_for_task.synthesize_stream("你好世界", tx).await });

        // 加载尚未完成：合成保持等待，且备用音色一次都未被调用
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(!synth_task.is_finished(), "模型未就绪前合成请求须等待");
        assert_eq!(fallback_calls.load(Ordering::SeqCst), 0);

        // 放行就绪：立即由克隆模型合成出音频，仍不走备用音色
        ready_tx.send(()).unwrap();
        let res = tokio::time::timeout(Duration::from_secs(3), synth_task)
            .await
            .expect("就绪后合成不应超时")
            .unwrap();
        res.unwrap();
        let first = rx.recv().await.expect("应收到克隆模型输出的音频块");
        assert!(!first.samples.is_empty());
        assert_eq!(
            fallback_calls.load(Ordering::SeqCst),
            0,
            "正常等待克隆模型加载完成时绝不走备用音色"
        );
    });
    mock_srv.join().unwrap();
    builtin.cancel_and_clear_managed_clone_runtime();
    builtin.clear_warm_clone();

    // 2) 加载中等待可被用户插话（关闭 chunks_rx）与服务停止（stop）立即打断
    builtin.set_test_clone_spawner(Some(Arc::new(move |_engine, cancel| {
        while !cancel.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(20));
        }
        Err("已取消".into())
    })));
    builtin.start().unwrap();
    let loading_rt = builtin
        .managed_clone
        .managed_clone_runtime
        .lock()
        .unwrap()
        .clone()
        .unwrap();
    let interruptible_tts: Arc<dyn Tts> = Arc::new(LazyManagedCloneTts {
        runtime: loading_rt,
    });
    crate::block_on(async {
        // 2a) 用户插话关闭接收通道：立即返回 Ok(())，不报错、不触发备用音色
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Pcm>();
        let t1 = interruptible_tts.clone();
        let barge_task = tokio::spawn(async move { t1.synthesize_stream("插话打断", tx).await });
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(!barge_task.is_finished());
        drop(rx);
        let barge_res = tokio::time::timeout(Duration::from_millis(500), barge_task)
            .await
            .expect("关闭接收通道后等待必须立即结束")
            .unwrap();
        assert!(barge_res.is_ok());

        // 2b) 服务停止：整段 synthesize 等待也立即解除
        let t2 = interruptible_tts.clone();
        let stop_task = tokio::spawn(async move { t2.synthesize("停止服务打断").await });
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(!stop_task.is_finished());
        builtin.stop();
        let stop_res = tokio::time::timeout(Duration::from_millis(500), stop_task)
            .await
            .expect("停止服务后等待必须立即解除")
            .unwrap();
        assert!(stop_res.is_err());
    });
    builtin.wait_managed_clone_bg_loads();

    // 3) 加载失败时：等待者收到错误并走现有备用合成路径；status 暴露中文脱敏原因且不含路径与密钥
    let (fail_go_tx, fail_go_rx) = std::sync::mpsc::channel::<()>();
    let fail_go_rx = Arc::new(Mutex::new(fail_go_rx));
    let secret_path = temp.path().join("private_dir").join("weights.pth");
    builtin.set_test_clone_spawner(Some(Arc::new(move |_engine, _cancel| {
        let _ = fail_go_rx
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(2));
        Err(format!(
            "IndexTTS 加载失败：File \"{}\", Authorization: Bearer sk-supersecret987654321 CUDA out of memory",
            secret_path.display()
        ))
    })));
    builtin.start().unwrap();
    let fail_rt = builtin
        .managed_clone
        .managed_clone_runtime
        .lock()
        .unwrap()
        .clone()
        .unwrap();
    let fail_primary: Arc<dyn Tts> = Arc::new(LazyManagedCloneTts { runtime: fail_rt });
    let fb_for_fail: Arc<dyn Tts> = Arc::new(CountingFallbackTts {
        calls: fallback_calls.clone(),
    });
    crate::block_on(async {
        let p = fail_primary.clone();
        let fb = fb_for_fail.clone();
        let call_with_fallback = tokio::spawn(async move {
            match p.synthesize("加载失败自动走兜底").await {
                Ok(pcm) => Ok(pcm),
                Err(_) => fb.synthesize("加载失败自动走兜底").await,
            }
        });
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(
            fallback_calls.load(Ordering::SeqCst),
            0,
            "失败发生前仍不调用备用音色"
        );
        fail_go_tx.send(()).unwrap();
        let pcm = tokio::time::timeout(Duration::from_secs(2), call_with_fallback)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(!pcm.samples.is_empty());
        assert_eq!(
            fallback_calls.load(Ordering::SeqCst),
            1,
            "加载失败后按现有失败路径走备用音色"
        );
    });
    let failed_status = builtin.status();
    assert_eq!(failed_status["local"]["managed_clone_state"], "failed");
    let err_text = failed_status["local"]["managed_clone_error"]
        .as_str()
        .expect("失败状态须给出中文原因");
    assert!(err_text.contains("IndexTTS 加载失败"), "{err_text}");
    assert!(
        !err_text.contains("sk-supersecret")
            && !err_text.contains("private_dir")
            && !err_text.contains("weights.pth"),
        "失败原因不得泄露本机路径或密钥: {err_text}"
    );
    let events = failed_status["events"].as_array().cloned().unwrap();
    assert!(
        events.iter().any(|ev| {
            ev["level"] == "error"
                && ev["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("加载失败") && t.contains("耗时"))
        }),
        "加载失败须写入带耗时的诊断事件: {events:?}"
    );

    builtin.shutdown();
}
