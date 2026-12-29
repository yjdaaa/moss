use super::*;

impl BuiltinVoice {
    #[cfg(test)]
    pub(in crate::builtin) fn set_test_clone_spawner(
        &self,
        spawner: Option<TestCloneWorkerSpawner>,
    ) {
        *self
            .managed_clone
            .test_clone_spawner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = spawner;
    }

    pub(in crate::builtin) fn managed_clone_status_fields(
        &self,
    ) -> (Option<&'static str>, Option<u64>, Option<String>) {
        let guard = self
            .managed_clone
            .managed_clone_runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(runtime) = guard.as_ref() else {
            return (None, None, None);
        };
        match runtime.status_snapshot() {
            Some((state, elapsed, error)) => (Some(state), Some(elapsed), error),
            None => (None, None, None),
        }
    }

    pub(in crate::builtin) fn cancel_managed_clone_runtime(&self) {
        if let Some(runtime) = self
            .managed_clone
            .managed_clone_runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .cloned()
        {
            runtime.cancel();
        }
    }

    pub(in crate::builtin) fn cancel_and_clear_managed_clone_runtime(&self) {
        let taken = self
            .managed_clone
            .managed_clone_runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(runtime) = taken {
            runtime.cancel();
        }
    }

    pub(super) fn cancel_gpt_managed_clone_runtime(&self) {
        if let Some(runtime) = self
            .managed_clone
            .managed_clone_runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .filter(|rt| rt.engine.gpt_sovits_variant().is_some())
            .cloned()
        {
            runtime.cancel();
        }
    }

    pub(in crate::builtin) fn wait_managed_clone_bg_loads(&self) {
        let (lock, cvar) = &self.managed_clone.clone_bg_loads;
        let guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = cvar.wait_timeout_while(guard, Duration::from_secs(10), |count| *count > 0);
    }

    pub(super) fn tts_for_warm_clone(&self, warm: &WarmCloneWorker, speed: f32) -> Arc<dyn Tts> {
        let clone_root = self.local_clone_root();
        match warm {
            WarmCloneWorker::Index(worker) => Arc::new(ManagedIndexTts {
                worker: worker.clone(),
                clone_root,
                speed,
            }),
            WarmCloneWorker::Gpt { variant, worker } => Arc::new(ManagedGptSovits {
                worker: worker.clone(),
                clone_root,
                speed,
                variant: *variant,
            }),
        }
    }

    pub(super) fn register_weak_clone_worker(&self, warm: &WarmCloneWorker) {
        match warm {
            WarmCloneWorker::Index(worker) => {
                if let Ok(mut slot) = self.managed_clone.managed_index.try_lock() {
                    let already = slot.upgrade().is_some_and(|cur| Arc::ptr_eq(&cur, worker));
                    if !already {
                        *slot = Arc::downgrade(worker);
                    }
                }
            }
            WarmCloneWorker::Gpt { worker, .. } => {
                if let Ok(mut list) = self.managed_clone.managed_gpt.try_lock() {
                    let alive = retain_alive_gpt(&mut list);
                    if !alive.iter().any(|cur| Arc::ptr_eq(cur, worker)) {
                        list.push(Arc::downgrade(worker));
                    }
                }
            }
        }
    }

    pub(super) fn find_ready_warm_clone_for_start(
        &self,
        engine: runtime::Engine,
    ) -> Option<WarmCloneWorker> {
        let reinstalling_gpt = self
            .managed_clone
            .clone_setup
            .lock()
            .map(|s| s.reinstalling_gpt)
            .unwrap_or(false);
        if matches!(
            engine,
            runtime::Engine::GptSovits | runtime::Engine::GptSovitsV5
        ) && reinstalling_gpt
        {
            return None;
        }
        let from_warm = {
            let slots = self
                .managed_clone
                .warm_clone
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            slots
                .active
                .as_ref()
                .filter(|w| w.matches_engine(engine) && w.is_alive())
                .cloned()
                .or_else(|| {
                    slots
                        .tested
                        .as_ref()
                        .filter(|t| t.worker.matches_engine(engine) && t.worker.is_alive())
                        .map(|t| t.worker.clone())
                })
        };
        from_warm.or_else(|| self.find_live_worker(engine, reinstalling_gpt))
    }

    /// 构造内置语音服务使用的延迟加载（或直接复用）受管克隆合成器：
    /// 若已有存活的 `active` / `tested` 子进程则直接挂上不起线程，否则返回 `Loading` 态句柄待服务启动成功后后台加载。
    pub(in crate::builtin) fn prepare_managed_clone_for_service(
        &self,
        local: &moss_voice::settings::BuiltinLocal,
    ) -> Option<(Arc<dyn Tts>, String, PendingManagedCloneLoad)> {
        let (engine, label) = if let Some(variant) = local.managed_gpt_sovits {
            (runtime::Engine::from_variant(variant), variant.label())
        } else if local.managed_indextts {
            (runtime::Engine::IndexTts, Self::MANAGED_INDEXTTS_LABEL)
        } else {
            return None;
        };
        if let Some(warm) = self.find_ready_warm_clone_for_start(engine) {
            self.register_weak_clone_worker(&warm);
            self.pin_active_warm_clone(warm.clone());
            let ready_tts = self.tts_for_warm_clone(&warm, local.tts_speed);
            let rt = ManagedCloneRuntime::new_ready(engine, label, ready_tts);
            let lazy = Arc::new(LazyManagedCloneTts {
                runtime: rt.clone(),
            });
            return Some((
                lazy,
                label.to_owned(),
                PendingManagedCloneLoad::AlreadyReady(rt),
            ));
        }
        let rt = ManagedCloneRuntime::new_loading(engine, label);
        let lazy = Arc::new(LazyManagedCloneTts {
            runtime: rt.clone(),
        });
        Some((
            lazy,
            label.to_owned(),
            PendingManagedCloneLoad::SpawnInBackground {
                runtime: rt,
                speed: local.tts_speed,
            },
        ))
    }

    pub(in crate::builtin) fn activate_managed_clone_load(
        &self,
        pending: Option<PendingManagedCloneLoad>,
    ) {
        match pending {
            None => {
                self.cancel_and_clear_managed_clone_runtime();
            }
            Some(PendingManagedCloneLoad::AlreadyReady(runtime)) => {
                let prev = self
                    .managed_clone
                    .managed_clone_runtime
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .replace(runtime);
                if let Some(old) = prev {
                    old.cancel();
                }
            }
            Some(PendingManagedCloneLoad::SpawnInBackground { runtime, speed }) => {
                let prev = self
                    .managed_clone
                    .managed_clone_runtime
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .replace(runtime.clone());
                if let Some(old) = prev {
                    old.cancel();
                }
                let Some(me) = self.self_weak.upgrade() else {
                    runtime.cancel();
                    return;
                };
                {
                    let (lock, _) = &self.managed_clone.clone_bg_loads;
                    *lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) += 1;
                }
                let spawned = std::thread::Builder::new()
                    .name("voice-managed-clone-loader".into())
                    .spawn(move || {
                        struct BgGuard<'a>(&'a (Mutex<usize>, std::sync::Condvar));
                        impl Drop for BgGuard<'_> {
                            fn drop(&mut self) {
                                let (lock, cvar) = self.0;
                                let mut count =
                                    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                                *count = count.saturating_sub(1);
                                if *count == 0 {
                                    cvar.notify_all();
                                }
                            }
                        }
                        let _guard = BgGuard(&me.managed_clone.clone_bg_loads);
                        me.run_background_managed_clone_load(runtime, speed);
                    });
                if spawned.is_err() {
                    let (lock, cvar) = &self.managed_clone.clone_bg_loads;
                    let mut count = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        cvar.notify_all();
                    }
                }
            }
        }
    }

    pub(super) fn sanitize_clone_error(&self, raw: &str) -> String {
        let mut roots = self.models.all_roots();
        roots.push(self.host.runtime_root.path.clone());
        sanitize_clone_failure_text(raw, &roots)
    }

    pub(super) fn load_managed_clone_worker_raw(
        &self,
        engine: runtime::Engine,
        cancel: &AtomicBool,
    ) -> Result<SpawnedCloneWorker, String> {
        #[cfg(test)]
        if let Some(spawner) = self
            .managed_clone
            .test_clone_spawner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            return spawner(engine, cancel).map(|res| SpawnedCloneWorker {
                worker: res.worker,
                device: res.device,
                fell_back_from_cuda: res.fell_back_from_cuda,
                cuda_fallback_reason: res.cuda_fallback_reason,
            });
        }
        match engine {
            runtime::Engine::IndexTts => {
                let mut slot = self
                    .managed_clone
                    .managed_index
                    .lock()
                    .map_err(|_| "IndexTTS 状态锁失败".to_owned())?;
                if cancel.load(Ordering::Acquire)
                    || self
                        .managed_clone
                        .clone_shutting_down
                        .load(Ordering::Acquire)
                {
                    return Err("已取消".into());
                }
                if let Some(existing) = slot.upgrade()
                    && existing.lock().is_ok_and(|mut w| w.is_alive())
                {
                    return Ok(SpawnedCloneWorker {
                        worker: WarmCloneWorker::Index(existing),
                        device: "cuda",
                        fell_back_from_cuda: false,
                        cuda_fallback_reason: None,
                    });
                }
                let other_alive = self.managed_gpt_alive();
                runtime::second_worker_check(
                    other_alive,
                    "IndexTTS 2.5",
                    runtime::index_memory_need(),
                    runtime::available_memory_bytes(),
                )?;
                let clone_root = self.local_clone_root();
                let worker = runtime::IndexWorker::start(
                    self.models.root(),
                    &audio_cpp::clone_voices_dir(&clone_root),
                    cancel,
                    &self.managed_clone.clone_shutting_down,
                )?;
                let worker = Arc::new(Mutex::new(worker));
                *slot = Arc::downgrade(&worker);
                Ok(SpawnedCloneWorker {
                    worker: WarmCloneWorker::Index(worker),
                    device: "cuda",
                    fell_back_from_cuda: false,
                    cuda_fallback_reason: None,
                })
            }
            runtime::Engine::GptSovits | runtime::Engine::GptSovitsV5 => {
                let variant = engine
                    .gpt_sovits_variant()
                    .ok_or_else(|| "缺少 GPT-SoVITS 版本".to_owned())?;
                let mut workers = self
                    .managed_clone
                    .managed_gpt
                    .lock()
                    .map_err(|_| "GPT-SoVITS 状态锁失败".to_owned())?;
                if cancel.load(Ordering::Acquire)
                    || self
                        .managed_clone
                        .clone_shutting_down
                        .load(Ordering::Acquire)
                {
                    return Err("已取消".into());
                }
                let alive = retain_alive_gpt(&mut workers);
                if let Some(existing) = alive
                    .iter()
                    .find(|w| w.lock().is_ok_and(|g| g.variant() == variant))
                {
                    let (device, fell_back, reason) = existing
                        .lock()
                        .map(|g| {
                            (
                                g.device().as_str(),
                                g.fell_back_from_cuda(),
                                g.cuda_fallback_reason().map(str::to_owned),
                            )
                        })
                        .unwrap_or(("cpu", false, None));
                    return Ok(SpawnedCloneWorker {
                        worker: WarmCloneWorker::Gpt {
                            variant,
                            worker: existing.clone(),
                        },
                        device,
                        fell_back_from_cuda: fell_back,
                        cuda_fallback_reason: reason,
                    });
                }
                if self
                    .managed_clone
                    .clone_setup
                    .lock()
                    .map_err(|_| "克隆准备状态锁失败".to_owned())?
                    .reinstalling_gpt
                {
                    return Err(
                        "正在重新准备 GPT-SoVITS 的运行环境（改用显卡），完成前不能启动，请稍后再试"
                            .into(),
                    );
                }
                let other_alive = !alive.is_empty() || self.managed_index_alive();
                runtime::second_worker_check(
                    other_alive,
                    variant.label(),
                    variant.ram_need(),
                    runtime::available_memory_bytes(),
                )?;
                let clone_root = self.local_clone_root();
                if let Some(meta) = audio_cpp::read_clone_meta(&clone_root) {
                    gpt::check_reference(variant, meta.duration_secs, &meta.transcript)?;
                }
                let worker = gpt::GptSovitsWorker::start(
                    self.models.root(),
                    variant,
                    &audio_cpp::clone_voices_dir(&clone_root),
                    runtime::SAMPLE_WAV,
                    runtime::SAMPLE_TRANSCRIPT,
                    cancel,
                    &self.managed_clone.clone_shutting_down,
                )?;
                let device = worker.device().as_str();
                let fell_back = worker.fell_back_from_cuda();
                let reason = worker.cuda_fallback_reason().map(str::to_owned);
                let worker = Arc::new(Mutex::new(worker));
                workers.push(Arc::downgrade(&worker));
                Ok(SpawnedCloneWorker {
                    worker: WarmCloneWorker::Gpt { variant, worker },
                    device,
                    fell_back_from_cuda: fell_back,
                    cuda_fallback_reason: reason,
                })
            }
            runtime::Engine::Qwen => Err("不支持的受管克隆引擎".into()),
        }
    }

    pub(super) fn is_worker_pinned_elsewhere(&self, candidate: &WarmCloneWorker) -> bool {
        let slots = self
            .managed_clone
            .warm_clone
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        slots
            .active
            .as_ref()
            .is_some_and(|w| w.same_instance(candidate))
            || slots
                .tested
                .as_ref()
                .is_some_and(|t| t.worker.same_instance(candidate))
    }

    pub(super) fn run_background_managed_clone_load(
        &self,
        runtime: Arc<ManagedCloneRuntime>,
        speed: f32,
    ) {
        if runtime.cancel.load(Ordering::Acquire)
            || self
                .managed_clone
                .clone_shutting_down
                .load(Ordering::Acquire)
        {
            runtime.cancel();
            return;
        }
        let outcome = self.load_managed_clone_worker_raw(runtime.engine, &runtime.cancel);
        let elapsed = runtime.started_at.elapsed();
        match outcome {
            Ok(loaded) => {
                let device_upper = if loaded.device == "cuda" {
                    "CUDA"
                } else {
                    "CPU"
                };
                let record = if loaded.fell_back_from_cuda {
                    let mut ev = EventRecord::warn(
                        DiagCategory::Model,
                        format!(
                            "本机声音克隆（{}）已从 CUDA 退回 CPU 加载完成，耗时 {:.1} 秒",
                            runtime.label,
                            elapsed.as_secs_f64()
                        ),
                    )
                    .hint("显卡显存不足或 CUDA 初始化失败时会自动退回 CPU，合成速度较慢");
                    if let Some(reason) = loaded.cuda_fallback_reason {
                        ev = ev.detail(reason);
                    }
                    ev
                } else {
                    EventRecord::info(
                        DiagCategory::Model,
                        format!(
                            "本机声音克隆（{}）加载完成，耗时 {:.1} 秒（{}）",
                            runtime.label,
                            elapsed.as_secs_f64(),
                            device_upper
                        ),
                    )
                };
                // 先按锁序 `managed_clone_runtime -> warm_clone` 核对本次服务启动仍是当前这一次，
                // 防止 stop/restart 后晚到的后台线程把进程固定进 active；且先写诊断事件再 mark_ready
                // 唤醒等待者，保证调用方看到 ready 状态时诊断事件已立即可见。
                let committed = {
                    let rt_guard = self
                        .managed_clone
                        .managed_clone_runtime
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let is_current = !runtime.cancel.load(Ordering::Acquire)
                        && !self
                            .managed_clone
                            .clone_shutting_down
                            .load(Ordering::Acquire)
                        && rt_guard
                            .as_ref()
                            .is_some_and(|cur| Arc::ptr_eq(cur, &runtime));
                    if is_current {
                        self.register_weak_clone_worker(&loaded.worker);
                        self.pin_active_warm_clone(loaded.worker.clone());
                        let ready_tts = self.tts_for_warm_clone(&loaded.worker, speed);
                        self.diagnostics
                            .push_from(moss_voice_server::DiagSource::Moss, record);
                        runtime.mark_ready(ready_tts, elapsed);
                        true
                    } else {
                        false
                    }
                };
                if !committed {
                    runtime.cancel();
                    if !self.is_worker_pinned_elsewhere(&loaded.worker) {
                        loaded.worker.stop();
                    }
                }
            }
            Err(raw_error) => {
                let cancelled = runtime.cancel.load(Ordering::Acquire)
                    || self
                        .managed_clone
                        .clone_shutting_down
                        .load(Ordering::Acquire);
                if cancelled {
                    runtime.cancel();
                    return;
                }
                let clean = self.sanitize_clone_error(&raw_error);
                let planned_device = match runtime.engine {
                    runtime::Engine::IndexTts => "CUDA",
                    other => match other
                        .gpt_sovits_variant()
                        .and_then(|v| gpt::prepared_backend(self.models.root(), v))
                    {
                        Some(gpt::Backend::Cuda) => "CUDA 优先，失败退回 CPU",
                        _ => "CPU",
                    },
                };
                let record = EventRecord::error(
                    DiagCategory::Model,
                    format!(
                        "本机声音克隆（{}）加载失败（耗时 {:.1} 秒，{}）：{clean}",
                        runtime.label,
                        elapsed.as_secs_f64(),
                        planned_device
                    ),
                )
                .hint("可在语音中心「本机声音克隆」重新试听，或切换为其他语音合成模型")
                .detail(raw_error);
                let marked = {
                    let rt_guard = self
                        .managed_clone
                        .managed_clone_runtime
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let is_current = !runtime.cancel.load(Ordering::Acquire)
                        && !self
                            .managed_clone
                            .clone_shutting_down
                            .load(Ordering::Acquire)
                        && rt_guard
                            .as_ref()
                            .is_some_and(|cur| Arc::ptr_eq(cur, &runtime));
                    if is_current {
                        // 先落诊断事件再 mark_failed 唤醒等待者，避免高负载下调用方看到 failed 时事件尚未可见。
                        self.diagnostics
                            .push_from(moss_voice_server::DiagSource::Moss, record);
                        runtime.mark_failed(clean.clone(), elapsed)
                    } else {
                        false
                    }
                };
                if !marked {
                    runtime.cancel();
                }
            }
        }
    }
}
