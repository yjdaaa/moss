use super::*;

impl BuiltinVoice {
    pub(in crate::builtin) fn managed_index_tts(
        &self,
        speed: f32,
        cancel: &AtomicBool,
    ) -> Result<Arc<ManagedIndexTts>, CenterError> {
        let worker = {
            let mut slot = self
                .managed_clone
                .managed_index
                .lock()
                .map_err(|_| internal("IndexTTS 状态锁失败"))?;
            if cancel.load(Ordering::Acquire)
                || self
                    .managed_clone
                    .clone_shutting_down
                    .load(Ordering::Acquire)
            {
                return Err(setup_failed("已取消加载 IndexTTS"));
            }
            if let Some(existing) = slot.upgrade()
                && existing.lock().is_ok_and(|mut w| w.is_alive())
            {
                existing
            } else {
                // 对话里正占着另一个受管模型（GPT-SoVITS）时，新进程要装得进可用内存
                let other_alive = self.managed_gpt_alive();
                runtime::second_worker_check(
                    other_alive,
                    "IndexTTS 2.5",
                    runtime::index_memory_need(),
                    runtime::available_memory_bytes(),
                )
                .map_err(setup_failed)?;
                let clone_root = self.local_clone_root();
                let worker = runtime::IndexWorker::start(
                    self.models.root(),
                    &audio_cpp::clone_voices_dir(&clone_root),
                    cancel,
                    &self.managed_clone.clone_shutting_down,
                )
                .map_err(setup_failed)?;
                let worker = Arc::new(Mutex::new(worker));
                *slot = Arc::downgrade(&worker);
                worker
            }
        };
        Ok(Arc::new(ManagedIndexTts {
            worker,
            clone_root: self.local_clone_root(),
            speed,
        }))
    }

    pub(in crate::builtin) fn managed_gpt_sovits_tts(
        &self,
        variant: gpt::GptSovitsVariant,
        speed: f32,
        cancel: &AtomicBool,
    ) -> Result<Arc<ManagedGptSovits>, CenterError> {
        let worker = {
            let mut workers = self
                .managed_clone
                .managed_gpt
                .lock()
                .map_err(|_| internal("GPT-SoVITS 状态锁失败"))?;
            if cancel.load(Ordering::Acquire)
                || self
                    .managed_clone
                    .clone_shutting_down
                    .load(Ordering::Acquire)
            {
                return Err(setup_failed(format!("已取消加载 {}", variant.label())));
            }
            let alive = retain_alive_gpt(&mut workers);
            if let Some(existing) = alive
                .iter()
                .find(|w| w.lock().is_ok_and(|g| g.variant() == variant))
            {
                existing.clone()
            } else {
                if self
                    .managed_clone
                    .clone_setup
                    .lock()
                    .map_err(|_| internal("克隆准备状态锁失败"))?
                    .reinstalling_gpt
                {
                    return Err(setup_failed(
                        "正在重新准备 GPT-SoVITS 的运行环境（改用显卡），完成前不能启动，请稍后再试",
                    ));
                }
                let other_alive = !alive.is_empty() || self.managed_index_alive();
                runtime::second_worker_check(
                    other_alive,
                    variant.label(),
                    variant.ram_need(),
                    runtime::available_memory_bytes(),
                )
                .map_err(setup_failed)?;
                let clone_root = self.local_clone_root();
                // 保存过参考录音时，先按当前版本的要求核对；不合格就不启动，省掉几十秒的模型加载
                if let Some(meta) = audio_cpp::read_clone_meta(&clone_root) {
                    gpt::check_reference(variant, meta.duration_secs, &meta.transcript)
                        .map_err(setup_failed)?;
                }
                let worker = gpt::GptSovitsWorker::start(
                    self.models.root(),
                    variant,
                    &audio_cpp::clone_voices_dir(&clone_root),
                    runtime::SAMPLE_WAV,
                    runtime::SAMPLE_TRANSCRIPT,
                    cancel,
                    &self.managed_clone.clone_shutting_down,
                )
                .map_err(setup_failed)?;
                let worker = Arc::new(Mutex::new(worker));
                workers.push(Arc::downgrade(&worker));
                worker
            }
        };
        Ok(Arc::new(ManagedGptSovits {
            worker,
            clone_root: self.local_clone_root(),
            speed,
            variant,
        }))
    }

    /// 当前设置选中的受管克隆合成；没有选中受管引擎时为 `None`。`pin_warm` 仅在启动内置语音服务时置 `true`。
    pub(in crate::builtin) fn managed_clone_tts(
        &self,
        local: &moss_voice::settings::BuiltinLocal,
        cancel: &AtomicBool,
        pin_warm: bool,
    ) -> Option<Result<(Arc<dyn Tts>, String), CenterError>> {
        if let Some(variant) = local.managed_gpt_sovits {
            return Some(
                self.managed_gpt_sovits_tts(variant, local.tts_speed, cancel)
                    .map(|tts| {
                        if pin_warm {
                            self.pin_active_warm_clone(WarmCloneWorker::Gpt {
                                variant,
                                worker: tts.worker.clone(),
                            });
                        }
                        (tts as Arc<dyn Tts>, variant.label().to_owned())
                    }),
            );
        }
        local.managed_indextts.then(|| {
            self.managed_index_tts(local.tts_speed, cancel).map(|tts| {
                if pin_warm {
                    self.pin_active_warm_clone(WarmCloneWorker::Index(tts.worker.clone()));
                }
                (tts as Arc<dyn Tts>, Self::MANAGED_INDEXTTS_LABEL.to_owned())
            })
        })
    }

    /// 受管 IndexTTS 进程是否在跑或正在加载（锁被占着说明正在启动，按在跑算）。
    pub(super) fn managed_index_alive(&self) -> bool {
        match self.managed_clone.managed_index.try_lock() {
            Ok(slot) => slot
                .upgrade()
                .is_some_and(|worker| worker.lock().is_ok_and(|mut w| w.is_alive())),
            Err(_) => true,
        }
    }

    /// 受管 GPT-SoVITS 进程是否在跑或正在加载。
    pub(super) fn managed_gpt_alive(&self) -> bool {
        match self.managed_clone.managed_gpt.try_lock() {
            Ok(mut workers) => !retain_alive_gpt(&mut workers).is_empty(),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                !retain_alive_gpt(&mut poisoned.into_inner()).is_empty()
            }
            Err(std::sync::TryLockError::WouldBlock) => true,
        }
    }

    /// 结束所有在跑的受管 GPT-SoVITS 进程。启动中占着槽位锁时等它结束（可被取消）。
    pub(super) fn stop_managed_gpt(&self, cancel: &AtomicBool) -> Result<(), CenterError> {
        self.clear_warm_gpt();
        loop {
            match self.managed_clone.managed_gpt.try_lock() {
                Ok(mut workers) => {
                    for worker in retain_alive_gpt(&mut workers) {
                        stop_gpt_worker(&worker);
                    }
                    workers.clear();
                    drop(workers);
                    self.clear_warm_gpt();
                    return Ok(());
                }
                Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                    let mut workers = poisoned.into_inner();
                    for worker in retain_alive_gpt(&mut workers) {
                        stop_gpt_worker(&worker);
                    }
                    workers.clear();
                    drop(workers);
                    self.clear_warm_gpt();
                    return Ok(());
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    if cancel.load(Ordering::Acquire)
                        || self
                            .managed_clone
                            .clone_shutting_down
                            .load(Ordering::Acquire)
                    {
                        return Err(setup_failed("已取消准备"));
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }
}
