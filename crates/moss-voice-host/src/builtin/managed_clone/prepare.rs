use super::*;

impl BuiltinVoice {
    pub(super) fn prepare_clone(
        &self,
        engine: runtime::Engine,
        switch_backend: Option<SwitchBackend>,
        cancel: &AtomicBool,
    ) -> Result<(TestedClone, Value, Option<WarmCloneWorker>), CenterError> {
        self.evict_tested_warm_clone_except(engine);
        let current = self.settings();
        let clone_root = self.local_clone_root();
        let generation = audio_cpp::read_clone_meta(&clone_root).map(|m| m.generation);
        let recommendation = self.clone_recommendation(cancel);
        if !recommendation.candidates.iter().any(|c| c.engine == engine) {
            return Err(setup_failed(match engine {
                runtime::Engine::IndexTts => recommendation.index_note,
                runtime::Engine::Qwen => recommendation.qwen_note,
                runtime::Engine::GptSovits => recommendation.gpt_sovits_note,
                runtime::Engine::GptSovitsV5 => recommendation.gpt_sovits_v5_note,
            }));
        }
        let report = |stage: &str| {
            if let Ok(mut state) = self.managed_clone.clone_setup.lock() {
                state.stage = stage.to_owned();
            }
        };
        let (preview, warm) = match engine {
            runtime::Engine::IndexTts => {
                let mirrors =
                    runtime::DownloadMirrors::from_setting(current.builtin_local.mirror.as_deref());
                runtime::prepare_index(self.models.root(), &mirrors, cancel, &report)
                    .map_err(setup_failed)?;
                report("启动 IndexTTS 并生成试听音频");
                let (preview, warm) =
                    self.preview_index(current.builtin_local.tts_speed, cancel)?;
                (preview, Some(warm))
            }
            runtime::Engine::GptSovits | runtime::Engine::GptSovitsV5 => {
                let variant = engine
                    .gpt_sovits_variant()
                    .ok_or_else(|| internal("缺少 GPT-SoVITS 版本"))?;
                // 参考录音不合格时在下载前就说明怎么改，不让用户等完几 GB 下载才发现
                if let Some(meta) = audio_cpp::read_clone_meta(&clone_root) {
                    gpt::check_reference(variant, meta.duration_secs, &meta.transcript)
                        .map_err(setup_failed)?;
                }
                let planned = recommendation
                    .candidates
                    .iter()
                    .find(|c| c.engine == engine)
                    .and_then(|c| match c.backend.as_str() {
                        "cuda" => Some(gpt::Backend::Cuda),
                        "cpu" => Some(gpt::Backend::Cpu),
                        _ => None,
                    })
                    .ok_or_else(|| internal("缺少 GPT-SoVITS 运行后端"))?;
                // 两个版本共用一个环境，后端以环境为准（`planned` 已按它给出）；
                // 只有用户明确要求、且当前判定确实允许时才改用显卡，不信任前端的说法
                let switch = switch_backend.is_some();
                let backend = if switch {
                    let allowed = recommendation
                        .gpt_sovits_variants
                        .iter()
                        .any(|v| v.engine == engine && v.cuda_switch_available);
                    if !allowed {
                        let note = match engine {
                            runtime::Engine::GptSovitsV5 => &recommendation.gpt_sovits_v5_note,
                            _ => &recommendation.gpt_sovits_note,
                        };
                        return Err(setup_failed(format!(
                            "现在不能改用显卡重新准备：环境不是按 CPU 准备的，或这台电脑的显卡此刻不满足条件（{note}）"
                        )));
                    }
                    gpt::Backend::Cuda
                } else {
                    planned
                };
                let mirrors =
                    runtime::DownloadMirrors::from_setting(current.builtin_local.mirror.as_deref());
                // 新环境先在暂存目录安装成功，真正替换环境前才停掉所有在跑的实例（Windows 上运行中的进程锁着 DLL），
                // 并在替换期间拒绝启动新实例；停下的声音克隆在重新启用或试听成功后恢复
                gpt::prepare_with_swap_guard(
                    self.models.root(),
                    variant,
                    backend,
                    switch,
                    &mirrors,
                    cancel,
                    &report,
                    &mut |swap| {
                        let _guard = self
                            .begin_gpt_reinstall(cancel)
                            .map_err(|err| err.message)?;
                        swap()
                    },
                )
                .map_err(setup_failed)?;
                report(&format!("启动 {} 并生成试听音频", variant.label()));
                let (preview, warm) =
                    self.preview_gpt_sovits(variant, current.builtin_local.tts_speed, cancel)?;
                (preview, Some(warm))
            }
            runtime::Engine::Qwen => {
                self.prepare_qwen(cancel, &report)?;
                report("Qwen3-TTS 正在生成试听音频");
                let demo_root = self.host.runtime_root.path.join("local-tts-clone-demo");
                let reference = if generation.is_none() {
                    if audio_cpp::read_clone_meta(&demo_root).is_none() {
                        seed_demo(&demo_root)?;
                    }
                    &demo_root
                } else {
                    &clone_root
                };
                let mut preview = self.local_tts_preview_at(
                    &json!({"model_id": QWEN, "speaker": 0}),
                    reference,
                    &|| cancel.load(Ordering::Acquire),
                )?;
                let preview_text = preview
                    .get("sample_text")
                    .and_then(Value::as_str)
                    .unwrap_or(SAMPLE_TEXT)
                    .to_owned();
                preview["preview_text"] = json!(preview_text);
                preview["voice_source"] = json!(if generation.is_some() {
                    "reference"
                } else {
                    "sample"
                });
                (preview, None)
            }
        };
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|e| setup_failed(format!("生成试听凭据失败：{e}")))?;
        let tested = TestedClone {
            receipt: random.iter().map(|b| format!("{b:02x}")).collect(),
            engine,
            generation,
            tts_selection: tts_selection(&current),
        };
        Ok((tested, preview, warm))
    }

    /// 重装 GPT-SoVITS 环境前：标记“正在重装”（期间不启动新实例），再停掉在跑的实例。返回的守卫在安装结束时清除标记。
    pub(super) fn begin_gpt_reinstall(
        &self,
        cancel: &AtomicBool,
    ) -> Result<GptReinstallGuard<'_>, CenterError> {
        self.managed_clone
            .clone_setup
            .lock()
            .map_err(|_| internal("克隆准备状态锁失败"))?
            .reinstalling_gpt = true;
        let guard = GptReinstallGuard(&self.managed_clone.clone_setup);
        self.cancel_gpt_managed_clone_runtime();
        self.stop_managed_gpt(cancel)?;
        Ok(guard)
    }

    pub(super) fn preview_index(
        &self,
        speed: f32,
        cancel: &AtomicBool,
    ) -> Result<(Value, WarmCloneWorker), CenterError> {
        let voice_source = if audio_cpp::read_clone_meta(&self.local_clone_root()).is_some() {
            "reference"
        } else {
            "sample"
        };
        let tts = self.managed_index_tts(speed, cancel)?;
        let warm = WarmCloneWorker::Index(tts.worker.clone());
        let preview = self.preview_tts(tts, "IndexTTS", None, voice_source, cancel)?;
        Ok((preview, warm))
    }

    pub(super) fn preview_gpt_sovits(
        &self,
        variant: gpt::GptSovitsVariant,
        speed: f32,
        cancel: &AtomicBool,
    ) -> Result<(Value, WarmCloneWorker), CenterError> {
        let voice_source = if audio_cpp::read_clone_meta(&self.local_clone_root()).is_some() {
            "reference"
        } else {
            "sample"
        };
        let tts = self.managed_gpt_sovits_tts(variant, speed, cancel)?;
        let warm = WarmCloneWorker::Gpt {
            variant,
            worker: tts.worker.clone(),
        };
        let device = tts.device();
        let preview = self.preview_tts(tts, variant.label(), Some(device), voice_source, cancel)?;
        Ok((preview, warm))
    }

    /// 试听当前选中的受管克隆引擎（不向保活槽位写入新句柄，避免停服态试听残留常驻进程）。
    pub(super) fn preview_managed_clone(
        &self,
        local: &moss_voice::settings::BuiltinLocal,
        cancel: &AtomicBool,
    ) -> Result<Value, CenterError> {
        match local.managed_gpt_sovits {
            Some(variant) => self
                .preview_gpt_sovits(variant, local.tts_speed, cancel)
                .map(|(preview, _)| preview),
            None => self
                .preview_index(local.tts_speed, cancel)
                .map(|(preview, _)| preview),
        }
    }

    pub(super) fn preview_tts(
        &self,
        tts: Arc<dyn Tts>,
        label: &str,
        device: Option<&str>,
        voice_source: &str,
        cancel: &AtomicBool,
    ) -> Result<Value, CenterError> {
        let started = Instant::now();
        let pcm = crate::block_on(async {
            let cancelled = || {
                cancel.load(Ordering::Acquire)
                    || self
                        .managed_clone
                        .clone_shutting_down
                        .load(Ordering::Acquire)
            };
            tokio::select! {
                pcm = tts.synthesize(SAMPLE_TEXT) => pcm.map_err(|e| setup_failed(e.to_string())),
                () = wait_cancelled(&cancelled) => Err(setup_failed("已取消准备")),
            }
        })?;
        if pcm.sample_rate == 0 || !pcm.samples.iter().any(|&s| s != 0) {
            return Err(setup_failed(format!("{label} 没有生成可播放的音频")));
        }
        let wav = moss_voice_providers::wav::encode_wav(&pcm.samples, pcm.sample_rate);
        Ok(json!({
            "ok": true,
            "detail": format!("{label} 已在本机生成试听音频"),
            "device": device,
            "preview_text": SAMPLE_TEXT,
            "voice_source": voice_source,
            "elapsed_ms": started.elapsed().as_millis() as u64,
            "audio_data_url": moss_voice::models::audio_data_url(&wav, "audio/wav"),
        }))
    }

    pub(super) fn prepare_qwen(
        &self,
        cancel: &AtomicBool,
        report: &dyn Fn(&str),
    ) -> Result<(), CenterError> {
        let mirror = self.settings().builtin_local.mirror;
        if self.models.path_if_installed(QWEN).is_none() {
            let already_running = self
                .models
                .status()
                .into_iter()
                .find(|m| m.id == QWEN)
                .and_then(|m| m.progress)
                .is_some_and(|p| {
                    !matches!(
                        p,
                        local_models::Progress::Failed { .. } | local_models::Progress::Cancelled
                    )
                });
            let owned = if already_running {
                None
            } else {
                Some(
                    self.models
                        .download_tracked(
                            QWEN,
                            mirror.as_deref().unwrap_or(local_models::DEFAULT_BASE),
                        )
                        .map_err(setup_failed)?,
                )
            };
            loop {
                if cancel.load(Ordering::Acquire) {
                    if let Some(generation) = owned {
                        self.models.cancel_generation(QWEN, generation);
                    }
                    return Err(setup_failed("已取消准备"));
                }
                let model = self
                    .models
                    .status()
                    .into_iter()
                    .find(|m| m.id == QWEN)
                    .ok_or_else(|| internal("缺少 Qwen3-TTS 模型"))?;
                if model.installed {
                    break;
                }
                match model.progress {
                    Some(local_models::Progress::Downloading { done, total }) => report(&format!(
                        "下载 Qwen3-TTS 模型（{} / {} MB）",
                        done / 1_000_000,
                        total / 1_000_000
                    )),
                    Some(local_models::Progress::Failed { message }) => {
                        return Err(setup_failed(message));
                    }
                    Some(local_models::Progress::Cancelled) | None => {
                        return Err(setup_failed("Qwen3-TTS 下载未完成"));
                    }
                    _ => report("准备 Qwen3-TTS 模型与运行环境"),
                }
                std::thread::sleep(Duration::from_millis(450));
            }
        }
        report("检查 Qwen3-TTS 本机推理组件");
        audio_cpp::ensure_audiocpp_runtime(
            self.models.root_for(QWEN),
            mirror.as_deref(),
            cancel,
            &|_| {},
        )
        .map_err(setup_failed)?;
        Ok(())
    }
}
