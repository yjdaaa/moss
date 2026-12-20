use super::*;

impl BuiltinVoice {
    pub(super) fn warm_clone_blocked(&self, worker: &WarmCloneWorker) -> bool {
        if self
            .managed_clone
            .clone_shutting_down
            .load(Ordering::Acquire)
        {
            return true;
        }
        matches!(worker, WarmCloneWorker::Gpt { .. })
            && self
                .managed_clone
                .clone_setup
                .lock()
                .map(|s| s.reinstalling_gpt)
                .unwrap_or(false)
    }

    pub(super) fn pin_active_warm_clone(&self, next: WarmCloneWorker) {
        if self.warm_clone_blocked(&next) {
            next.stop();
            return;
        }
        let (rejected, replaced_active, consumed_tested) = {
            let mut slots = self
                .managed_clone
                .warm_clone
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if self
                .managed_clone
                .clone_shutting_down
                .load(Ordering::Acquire)
            {
                (Some(next), None, None)
            } else {
                let consumed = if slots.tested.as_ref().is_some_and(|t| {
                    t.awaiting_start
                        && t.worker.matches_engine(match &next {
                            WarmCloneWorker::Index(_) => runtime::Engine::IndexTts,
                            WarmCloneWorker::Gpt { variant, .. } => {
                                runtime::Engine::from_variant(*variant)
                            }
                        })
                }) {
                    slots.tested.take()
                } else {
                    None
                };
                let replaced = slots.active.replace(next);
                (None, replaced, consumed)
            }
        };
        drop(replaced_active);
        drop(consumed_tested);
        if let Some(worker) = rejected {
            worker.stop();
        }
    }

    pub(super) fn set_tested_warm_clone(
        &self,
        next: WarmCloneWorker,
        engine: runtime::Engine,
        generation: Option<u64>,
    ) {
        if self.warm_clone_blocked(&next) {
            next.stop();
            return;
        }
        let (rejected, replaced) = {
            let mut slots = self
                .managed_clone
                .warm_clone
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if self
                .managed_clone
                .clone_shutting_down
                .load(Ordering::Acquire)
            {
                (Some(next), None)
            } else {
                let prev = slots.tested.replace(TestedWarmClone {
                    worker: next,
                    engine,
                    generation,
                    armed_at: Instant::now(),
                    awaiting_start: false,
                });
                (None, prev)
            }
        };
        drop(replaced);
        if let Some(worker) = rejected {
            worker.stop();
        }
    }

    pub(super) fn mark_warm_clone_awaiting_start(
        &self,
        engine: runtime::Engine,
        generation: Option<u64>,
    ) {
        let mut slots = self
            .managed_clone
            .warm_clone
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(staged) = slots.tested.as_mut()
            && staged.worker.matches_engine(engine)
        {
            staged.engine = engine;
            staged.generation = generation;
            staged.armed_at = Instant::now();
            staged.awaiting_start = true;
        }
    }

    /// 准备试听新引擎前，仅释放非当前试听目标的 `tested` 暂存句柄，绝不解除正在服务对话的 `active` 固定句柄。
    pub(super) fn evict_tested_warm_clone_except(&self, keep: runtime::Engine) {
        let evicted = {
            let mut slots = self
                .managed_clone
                .warm_clone
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if slots
                .tested
                .as_ref()
                .is_some_and(|t| !t.worker.matches_engine(keep))
            {
                slots.tested.take()
            } else {
                None
            }
        };
        drop(evicted);
    }

    pub(super) fn clear_warm_gpt(&self) {
        let (active_gpt, tested_gpt) = {
            let mut slots = self
                .managed_clone
                .warm_clone
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let active = if matches!(slots.active.as_ref(), Some(WarmCloneWorker::Gpt { .. })) {
                slots.active.take()
            } else {
                None
            };
            let tested = if matches!(
                slots.tested.as_ref().map(|t| &t.worker),
                Some(WarmCloneWorker::Gpt { .. })
            ) {
                slots.tested.take()
            } else {
                None
            };
            (active, tested)
        };
        if let Some(warm) = active_gpt {
            warm.stop();
        }
        if let Some(staged) = tested_gpt {
            staged.worker.stop();
        }
    }

    /// 手动停止语音服务或退出 MOSS 时，结束并清空全部保活的受管声音克隆子进程。
    pub(in crate::builtin) fn clear_warm_clone(&self) {
        let (active, tested) = {
            let mut slots = self
                .managed_clone
                .warm_clone
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (slots.active.take(), slots.tested.take())
        };
        if let Some(warm) = active {
            warm.stop();
        }
        if let Some(staged) = tested {
            staged.worker.stop();
        }
    }

    /// 后台定时与入口轻量检查：仅当存在已超空闲时限的 `tested` 进程时触发回收，日常无磁盘开销。
    pub(in crate::builtin) fn reap_expired_warm_clone(&self, now: Instant) {
        let expired = self
            .managed_clone
            .warm_clone
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .tested
            .as_ref()
            .is_some_and(|t| now.saturating_duration_since(t.armed_at) >= TESTED_WARM_IDLE_TIMEOUT);
        if expired {
            self.evict_unused_warm_clone_with(false, now, None);
        }
    }

    pub(super) fn find_live_worker(
        &self,
        engine: runtime::Engine,
        reinstalling_gpt: bool,
    ) -> Option<WarmCloneWorker> {
        match engine {
            runtime::Engine::IndexTts => {
                let slot = self.managed_clone.managed_index.try_lock().ok()?;
                let worker = slot.upgrade()?;
                worker
                    .lock()
                    .is_ok_and(|mut w| w.is_alive())
                    .then_some(WarmCloneWorker::Index(worker))
            }
            runtime::Engine::GptSovits | runtime::Engine::GptSovitsV5 if !reinstalling_gpt => {
                let variant = engine.gpt_sovits_variant()?;
                let mut workers = self.managed_clone.managed_gpt.try_lock().ok()?;
                let worker = retain_alive_gpt(&mut workers)
                    .into_iter()
                    .find(|w| w.lock().is_ok_and(|g| g.variant() == variant))?;
                Some(WarmCloneWorker::Gpt { variant, worker })
            }
            _ => None,
        }
    }

    /// 按最新运行状态、待启用凭据、参考音代次、空闲时限与可用内存清理保活句柄：
    /// 区分正在使用的 `active` 与待启用的 `tested`；内存吃紧时 `active` 优先于 `tested`。
    pub(in crate::builtin) fn evict_unused_warm_clone(&self, service_restarting: bool) {
        self.evict_unused_warm_clone_with(
            service_restarting,
            Instant::now(),
            runtime::available_memory_bytes(),
        );
    }

    /// 检查当前是否仍有存活或正在加载中的受管声音克隆子进程（保活槽或仍在运行的 IndexTTS / GPT-SoVITS 进程），
    /// 供热替换拉起 `speech.cpp` / `audio.cpp` 前做 8 GB 显存互斥保护；
    /// 所有外层与内层锁均使用 `try_lock`，遇 `WouldBlock` 保守判为存活，绝不在持有 `lifecycle` 锁时阻塞等待克隆加载。
    pub(in crate::builtin) fn has_live_warm_clone(&self) -> bool {
        match self.managed_clone.warm_clone.try_lock() {
            Ok(slots) => {
                if slots.active.as_ref().is_some_and(WarmCloneWorker::is_alive)
                    || slots
                        .tested
                        .as_ref()
                        .is_some_and(|tested| tested.worker.is_alive())
                {
                    return true;
                }
            }
            Err(std::sync::TryLockError::WouldBlock) => return true,
            Err(std::sync::TryLockError::Poisoned(p)) => {
                let slots = p.into_inner();
                if slots.active.as_ref().is_some_and(WarmCloneWorker::is_alive)
                    || slots
                        .tested
                        .as_ref()
                        .is_some_and(|tested| tested.worker.is_alive())
                {
                    return true;
                }
            }
        }
        let check_index =
            |weak: &std::sync::Weak<Mutex<moss_voice::managed_clone::IndexWorker>>| {
                weak.upgrade()
                    .is_some_and(|worker| match worker.try_lock() {
                        Ok(mut guard) => guard.is_alive(),
                        Err(std::sync::TryLockError::WouldBlock) => true,
                        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner().is_alive(),
                    })
            };
        match self.managed_clone.managed_index.try_lock() {
            Ok(weak) => {
                if check_index(&weak) {
                    return true;
                }
            }
            Err(std::sync::TryLockError::WouldBlock) => return true,
            Err(std::sync::TryLockError::Poisoned(p)) => {
                if check_index(&p.into_inner()) {
                    return true;
                }
            }
        }
        let check_gpt = |workers: &[std::sync::Weak<
            Mutex<moss_voice::managed_gpt_sovits::GptSovitsWorker>,
        >]| {
            workers.iter().any(|weak| {
                weak.upgrade()
                    .is_some_and(|worker| match worker.try_lock() {
                        Ok(mut guard) => guard.is_alive(),
                        Err(std::sync::TryLockError::WouldBlock) => true,
                        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner().is_alive(),
                    })
            })
        };
        match self.managed_clone.managed_gpt.try_lock() {
            Ok(workers) => check_gpt(&workers),
            Err(std::sync::TryLockError::WouldBlock) => true,
            Err(std::sync::TryLockError::Poisoned(p)) => check_gpt(&p.into_inner()),
        }
    }

    pub(super) fn configured_managed_clone_engine(
        &self,
        settings: &VoiceSettings,
    ) -> Option<runtime::Engine> {
        if self.active_colab(settings).ok().flatten().is_some() {
            None
        } else if let Some(variant) = settings.builtin_local.managed_gpt_sovits {
            Some(runtime::Engine::from_variant(variant))
        } else if settings.builtin_local.managed_indextts {
            Some(runtime::Engine::IndexTts)
        } else {
            None
        }
    }

    pub(in crate::builtin) fn evict_unused_warm_clone_with(
        &self,
        service_restarting: bool,
        now: Instant,
        available_bytes: Option<u64>,
    ) {
        if self
            .managed_clone
            .clone_shutting_down
            .load(Ordering::Acquire)
        {
            self.clear_warm_clone();
            return;
        }
        let settings = self.settings();
        let current_sel = tts_selection(&settings);
        let current_gen =
            audio_cpp::read_clone_meta(&self.local_clone_root()).map(|m| m.generation);
        let configured_engine = self.configured_managed_clone_engine(&settings);
        let non_qwen = |engine: runtime::Engine| match engine {
            runtime::Engine::Qwen => None,
            other => Some(other),
        };
        let (tested_receipt_engine, enabling_engine, reinstalling_gpt) = {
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
            (
                setup
                    .tested
                    .as_ref()
                    .filter(|t| t.generation == current_gen)
                    .and_then(|t| non_qwen(t.engine)),
                setup.enabling.and_then(non_qwen),
                setup.reinstalling_gpt,
            )
        };
        let service_active = service_restarting || self.running();
        let active_engine = if service_active {
            configured_engine
        } else {
            None
        };
        let repin_candidate =
            active_engine.and_then(|eng| self.find_live_worker(eng, reinstalling_gpt));
        let (evicted_active, evicted_tested) = {
            let mut slots = self
                .managed_clone
                .warm_clone
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let keep_active = slots.active.as_ref().is_some_and(|w| {
                !(matches!(w, WarmCloneWorker::Gpt { .. }) && reinstalling_gpt)
                    && w.is_alive()
                    && active_engine.is_some_and(|e| w.matches_engine(e))
            });
            let evicted_active = if keep_active {
                None
            } else {
                slots.active.take()
            };
            if slots.active.is_none()
                && !self
                    .managed_clone
                    .clone_shutting_down
                    .load(Ordering::Acquire)
                && let Some(eng) = active_engine
            {
                let from_tested = slots.tested.as_ref().and_then(|t| {
                    let blocked =
                        matches!(t.worker, WarmCloneWorker::Gpt { .. }) && reinstalling_gpt;
                    (!blocked && t.worker.matches_engine(eng) && t.worker.is_alive())
                        .then(|| t.worker.clone())
                });
                if let Some(worker) = from_tested {
                    slots.active = Some(worker);
                    if slots.tested.as_ref().is_some_and(|t| t.awaiting_start) {
                        slots.tested = None;
                    }
                } else if let Some(worker) = repin_candidate {
                    slots.active = Some(worker);
                }
            }
            let keep_tested = slots.tested.as_ref().is_some_and(|staged| {
                let blocked =
                    matches!(staged.worker, WarmCloneWorker::Gpt { .. }) && reinstalling_gpt;
                let is_enabling = enabling_engine == Some(staged.engine);
                let fresh = is_enabling
                    || (now.saturating_duration_since(staged.armed_at) < TESTED_WARM_IDLE_TIMEOUT
                        && staged.generation == current_gen);
                let has_reason = is_enabling
                    || (!staged.awaiting_start && tested_receipt_engine == Some(staged.engine))
                    || (staged.awaiting_start
                        && !service_active
                        && configured_engine == Some(staged.engine));
                let memory_evict = !is_enabling
                    && active_engine.is_some_and(|act| {
                        !staged.worker.matches_engine(act)
                            && match available_bytes {
                                Some(avail) if slots.active.is_none() => {
                                    avail < engine_memory_need(act)
                                }
                                Some(avail) => avail < WARM_COEXIST_MIN_FREE_BYTES,
                                None => false,
                            }
                    });
                !blocked && staged.worker.is_alive() && fresh && has_reason && !memory_evict
            });
            let evicted_tested = if keep_tested {
                None
            } else {
                slots.tested.take()
            };
            (evicted_active, evicted_tested)
        };
        drop(evicted_active);
        drop(evicted_tested);
    }
}
