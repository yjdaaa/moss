use super::*;

impl BuiltinVoice {
    pub(super) fn clone_recommendation(&self, cancel: &AtomicBool) -> runtime::Recommendation {
        // 模型可来自升级前的目录，沿用现有下载器的运行时查找顺序。
        let index_running = self
            .managed_clone
            .managed_index
            .try_lock()
            .ok()
            .and_then(|slot| slot.upgrade())
            .is_some_and(|worker| worker.lock().is_ok_and(|mut w| w.is_alive()));
        let gpt_running = self.managed_gpt_alive();
        runtime::detect(
            self.models.root(),
            self.models.root_for(QWEN),
            self.models.path_if_installed(QWEN).is_some(),
            index_running,
            gpt_running,
            cancel,
        )
    }

    pub fn managed_clone_action(&self, action: CloneAction) -> Result<Value, CenterError> {
        if self
            .managed_clone
            .clone_shutting_down
            .load(Ordering::Acquire)
        {
            return Err(setup_failed("MOSS 正在退出"));
        }
        self.reap_expired_warm_clone(Instant::now());
        let lock = || {
            self.managed_clone
                .clone_setup
                .lock()
                .map_err(|_| internal("克隆准备状态锁失败"))
        };
        match action {
            CloneAction::Detect => {
                self.evict_unused_warm_clone(false);
                let mut rec = self.clone_recommendation(&AtomicBool::new(false));
                let settings = self.settings();
                let current_sel = tts_selection(&settings);
                let current_gen =
                    audio_cpp::read_clone_meta(&self.local_clone_root()).map(|m| m.generation);
                rec.active_engine = self.configured_managed_clone_engine(&settings);
                let valid_tested_engine = {
                    let mut setup = self
                        .managed_clone
                        .clone_setup
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if setup
                        .tested
                        .as_ref()
                        .is_some_and(|t| t.tts_selection != current_sel)
                    {
                        setup.tested = None;
                    }
                    setup
                        .tested
                        .as_ref()
                        .filter(|t| t.generation == current_gen)
                        .map(|t| t.engine)
                };
                rec.tested = valid_tested_engine.map(|engine| {
                    let warm = if engine == runtime::Engine::Qwen {
                        false
                    } else {
                        let slots = self
                            .managed_clone
                            .warm_clone
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        let tested_warm = slots.tested.as_ref().is_some_and(|t| {
                            !t.awaiting_start
                                && t.engine == engine
                                && t.generation == current_gen
                                && t.worker.is_alive()
                        });
                        let active_warm = slots
                            .active
                            .as_ref()
                            .is_some_and(|w| w.matches_engine(engine) && w.is_alive());
                        tested_warm || active_warm
                    };
                    runtime::TestedCloneStatus {
                        engine,
                        generation_ok: true,
                        warm,
                    }
                });
                Ok(serde_json::to_value(rec).map_err(|err| internal(err.to_string()))?)
            }
            CloneAction::PreviewActive => {
                let settings = self.settings();
                if !settings.builtin_local.managed_clone_active()
                    || self.active_colab(&settings)?.is_some()
                {
                    return Err(setup_failed("当前未启用本机受管克隆引擎"));
                }
                self.preview_managed_clone(&settings.builtin_local, &AtomicBool::new(false))
            }
            CloneAction::Progress => {
                let state = lock()?;
                Ok(json!({"running": state.running.is_some(), "stage": state.stage}))
            }
            CloneAction::Cancel => {
                self.cancel_clone_setup();
                Ok(json!({}))
            }
            CloneAction::Prepare {
                engine,
                switch_backend,
            } => {
                let cancel = Arc::new(AtomicBool::new(false));
                {
                    let mut state = lock()?;
                    if self
                        .managed_clone
                        .clone_shutting_down
                        .load(Ordering::Acquire)
                    {
                        return Err(setup_failed("MOSS 正在退出"));
                    }
                    if state.running.is_some() || state.enabling.is_some() || state.finishing {
                        return Err(setup_failed("已有本机克隆引擎正在准备"));
                    }
                    state.running = Some(cancel.clone());
                    state.tested = None;
                    state.stage = "检查本机运行条件".into();
                }
                let result = self.prepare_clone(engine, switch_backend, &cancel);
                let finish_idle = |me: &Self| {
                    if let Ok(mut state) = me.managed_clone.clone_setup.lock() {
                        state.running = None;
                        state.finishing = false;
                        state.stage.clear();
                        me.managed_clone.clone_idle.notify_all();
                    }
                };
                if cancel.load(Ordering::Acquire)
                    || self
                        .managed_clone
                        .clone_shutting_down
                        .load(Ordering::Acquire)
                {
                    drop(result);
                    self.evict_unused_warm_clone(false);
                    finish_idle(self);
                    return Err(setup_failed("已取消准备"));
                }
                match result {
                    Ok((tested, mut preview, warm)) => {
                        preview["receipt"] = json!(tested.receipt);
                        let generation = tested.generation;
                        {
                            let mut state = lock()?;
                            state.tested = Some(tested);
                        }
                        if let Some(warm) = warm {
                            self.set_tested_warm_clone(warm, engine, generation);
                        }
                        finish_idle(self);
                        Ok(preview)
                    }
                    Err(err) => {
                        self.evict_unused_warm_clone(false);
                        finish_idle(self);
                        Err(err)
                    }
                }
            }
            CloneAction::Enable { receipt } => {
                let tested = {
                    let mut state = lock()?;
                    if self
                        .managed_clone
                        .clone_shutting_down
                        .load(Ordering::Acquire)
                    {
                        return Err(setup_failed("MOSS 正在退出"));
                    }
                    if state.running.is_some() || state.enabling.is_some() || state.finishing {
                        return Err(setup_failed("已有本机克隆引擎正在准备"));
                    }
                    if !state
                        .tested
                        .as_ref()
                        .is_some_and(|tested| tested.receipt == receipt)
                    {
                        return Err(setup_failed("请先准备引擎并成功试听"));
                    }
                    let tested = state
                        .tested
                        .take()
                        .ok_or_else(|| internal("试听凭据已失效"))?;
                    state.enabling = Some(tested.engine);
                    tested
                };
                let result = self.enable_tested_clone(&tested);
                {
                    let mut state = lock()?;
                    state.enabling = None;
                    state.finishing = true;
                    if result.is_err()
                        && !self
                            .managed_clone
                            .clone_shutting_down
                            .load(Ordering::Acquire)
                    {
                        state.tested = Some(tested);
                    }
                }
                self.evict_unused_warm_clone(false);
                if let Ok(mut state) = self.managed_clone.clone_setup.lock() {
                    state.finishing = false;
                    self.managed_clone.clone_idle.notify_all();
                }
                result
            }
        }
    }

    pub(in crate::builtin) fn cancel_clone_setup(&self) {
        if let Ok(state) = self.managed_clone.clone_setup.lock()
            && let Some(cancel) = &state.running
        {
            cancel.store(true, Ordering::Release);
        }
    }

    pub(in crate::builtin) fn wait_clone_setup_shutdown(&self) {
        if let Ok(state) = self.managed_clone.clone_setup.lock() {
            let _ = self.managed_clone.clone_idle.wait_timeout_while(
                state,
                Duration::from_secs(4),
                |s| s.running.is_some() || s.enabling.is_some() || s.finishing,
            );
        }
    }

    pub(super) fn enable_tested_clone(&self, tested: &TestedClone) -> Result<Value, CenterError> {
        let _lifecycle = self
            .lifecycle
            .lock()
            .map_err(|_| internal("内置语音服务状态锁失败"))?;
        if self
            .managed_clone
            .clone_shutting_down
            .load(Ordering::Acquire)
        {
            return Err(setup_failed("MOSS 正在退出"));
        }
        let clone_root = self.local_clone_root();
        let file = self.settings_file();
        let colab_key_set = self.colab_secret()?.is_some();
        let mut seeded = None;
        let (previous, saved) = {
            let _io = self
                .local_clone_io
                .lock()
                .map_err(|_| internal("本地参考音色锁失败"))?;
            if audio_cpp::read_clone_meta(&clone_root).map(|m| m.generation) != tested.generation {
                return Err(setup_failed("参考音色已更换，请重新试听"));
            }
            match tested.engine {
                runtime::Engine::Qwen
                    if self.models.path_if_installed(QWEN).is_none()
                        || audio_cpp::resolve_audiocpp_binary(self.models.root_for(QWEN))
                            .is_none() =>
                {
                    return Err(setup_failed("Qwen3-TTS 模型或推理组件已移除，请重新准备"));
                }
                runtime::Engine::IndexTts if !runtime::is_prepared(self.models.root()) => {
                    return Err(setup_failed("IndexTTS 运行环境已移除，请重新准备"));
                }
                engine
                    if engine
                        .gpt_sovits_variant()
                        .is_some_and(|variant| !gpt::is_prepared(self.models.root(), variant)) =>
                {
                    return Err(setup_failed("GPT-SoVITS 运行环境或模型已移除，请重新准备"));
                }
                _ => {}
            }
            let written = moss_voice::settings::update_voice(&file, |latest| {
                if latest.builtin_colab.active(colab_key_set) {
                    return Err("当前语音合成由 Colab 接管，请先关闭 Colab 再启用本机克隆".into());
                }
                if tts_selection(latest) != tested.tts_selection {
                    return Err("当前语音合成设置已变化，请重新试听".into());
                }
                if tested.engine == runtime::Engine::Qwen && tested.generation.is_none() {
                    seeded = Some(seed_demo(&clone_root).map_err(|err| err.message)?);
                }
                let local = &mut latest.builtin_local;
                let previous = local.clone();
                local.managed_indextts = tested.engine == runtime::Engine::IndexTts;
                local.managed_gpt_sovits = tested.engine.gpt_sovits_variant();
                local.tts = tested.engine == runtime::Engine::Qwen;
                if local.tts {
                    local.tts_model = QWEN.into();
                    local.tts_speaker = 0;
                    local.tts_speed = 1.0;
                }
                Ok((previous, tts_selection(latest)))
            });
            match written {
                Ok(saved) => saved,
                Err(error) => {
                    if let Some(generation) = seeded {
                        audio_cpp::rollback_clone_reference(&clone_root, generation).map_err(
                            |err| setup_failed(format!("{error}。撤销示例参考音失败：{err}")),
                        )?;
                    }
                    return Err(setup_failed(error));
                }
            }
        };
        let restarted = self.running();
        if restarted {
            self.evict_unused_warm_clone(true);
            self.stop_locked_for(self.should_run_local_laya(), true);
            let started = self.start_locked().and_then(|()| {
                if let Some(warning) = self
                    .tts_warning
                    .lock()
                    .map_err(|_| internal("合成状态锁失败"))?
                    .clone()
                {
                    return Err(setup_failed(warning));
                }
                Ok(())
            });
            if let Err(error) = started {
                if self.running() {
                    self.stop_locked_for(self.should_run_local_laya(), true);
                }
                let cleanup = (|| {
                    let _io = self
                        .local_clone_io
                        .lock()
                        .map_err(|_| internal("本地参考音色锁失败"))?;
                    let rolled_back = moss_voice::settings::update_voice(&file, |latest| {
                        if tts_selection(latest) != saved {
                            return Ok(false);
                        }
                        let local = &mut latest.builtin_local;
                        local.managed_indextts = previous.managed_indextts;
                        local.managed_gpt_sovits = previous.managed_gpt_sovits;
                        local.tts = previous.tts;
                        local.tts_model = previous.tts_model;
                        local.tts_speaker = previous.tts_speaker;
                        local.tts_speed = previous.tts_speed;
                        Ok(true)
                    })
                    .map_err(|err| {
                        setup_failed(format!("{}。恢复原语音设置失败：{err}", error.message))
                    })?;
                    if rolled_back && let Some(generation) = seeded {
                        audio_cpp::rollback_clone_reference(&clone_root, generation).map_err(
                            |err| {
                                setup_failed(format!(
                                    "{}。撤销示例参考音失败：{err}",
                                    error.message
                                ))
                            },
                        )?;
                    }
                    Ok::<(), CenterError>(())
                })();
                if let Ok(mut state) = self.managed_clone.clone_setup.lock() {
                    state.enabling = None;
                }
                self.evict_unused_warm_clone(true);
                let recovery = self.start_locked();
                recovery.map_err(|err| {
                    setup_failed(format!(
                        "{}。恢复语音服务失败：{}",
                        error.message, err.message
                    ))
                })?;
                cleanup?;
                return Err(error);
            }
        } else if tested.engine != runtime::Engine::Qwen {
            self.mark_warm_clone_awaiting_start(tested.engine, tested.generation);
        }
        let mut status = self.status();
        status["restarted"] = Value::Bool(restarted);
        Ok(status)
    }
}
