use super::*;

/// Phase 4 / PR-10：撤销/停用/热换失败时的即时 fail-closed 阻断占位提供方（0 次外发，不触发切备）。
/// 在途轮次继续用旧快照自然收尾；下一轮立即命中此处阻断，杜绝复用内存旧凭据。
#[derive(Debug, Clone)]
pub struct RevokedLlm {
    pub reason: String,
}

impl RevokedLlm {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

impl Llm for RevokedLlm {
    fn chat<'a>(
        &'a self,
        _: &'a [ChatMessage],
        _: &'a [ToolSpec],
        _: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> moss_voice_providers::BoxFuture<'a, Result<moss_voice_providers::LlmReply, ProviderError>>
    {
        let reason = self.reason.clone();
        Box::pin(async move {
            Err(ProviderError::with_category(
                moss_voice_providers::DiagCategory::Config,
                reason,
            ))
        })
    }

    fn chat_dialog_gated<'a>(
        &'a self,
        _: &'a [ChatMessage],
        _: &'a [ToolSpec],
        _: tokio::sync::mpsc::UnboundedSender<String>,
        _: Duration,
        _: bool,
    ) -> moss_voice_providers::BoxFuture<'a, Result<moss_voice_providers::LlmReply, ProviderError>>
    {
        let reason = self.reason.clone();
        Box::pin(async move {
            Err(ProviderError::with_category(
                moss_voice_providers::DiagCategory::Config,
                reason,
            ))
        })
    }
}

#[derive(Debug, Clone)]
pub struct RevokedAsr {
    pub reason: String,
}

impl RevokedAsr {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

impl Asr for RevokedAsr {
    fn transcribe<'a>(
        &'a self,
        _: &'a [i16],
        _: u32,
    ) -> moss_voice_providers::BoxFuture<'a, Result<String, ProviderError>> {
        let reason = self.reason.clone();
        Box::pin(async move {
            Err(ProviderError::with_category(
                moss_voice_providers::DiagCategory::Config,
                reason,
            ))
        })
    }
}

#[derive(Debug, Clone)]
pub struct RevokedTts {
    pub reason: String,
}

impl RevokedTts {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

impl Tts for RevokedTts {
    fn supports_startup_prewarm(&self) -> bool {
        false
    }

    fn synthesize<'a>(
        &'a self,
        _: &'a str,
    ) -> moss_voice_providers::BoxFuture<'a, Result<Pcm, ProviderError>> {
        let reason = self.reason.clone();
        Box::pin(async move {
            Err(ProviderError::with_category(
                moss_voice_providers::DiagCategory::Config,
                reason,
            ))
        })
    }
}

/// 语音合成链路快照：每轮对话开场抓一份 `Arc<TtsBundle>`，运行中热替换 TTS 不腰斩在途朗读；
/// 所有在途轮次释放旧快照后，宿主凭 `Weak<TtsBundle>` 安全退出旧本地合成进程（n229 P1）。
#[derive(Clone)]
pub struct TtsBundle {
    pub tts: Arc<dyn Tts>,
    /// 主合成失败且未产出本句音频时的本地降级 TTS（如本机已安装的 Kokoro / Matcha）。
    pub fallback_tts: Option<Arc<dyn Tts>>,
    /// 覆盖本次合成的起播预缓冲（`None` 沿用 `ServerConfig::playback_start_ms`）。
    pub playback_start_ms: Option<u32>,
    /// 诊断耗时记录中的合成标签（例如 `"TTS:edge/zh-CN-XiaoxiaoNeural"`；`None` 沿用初始 `settings.model_labels`）。
    pub label: Option<String>,
    /// 单调递增代次（由 [`Conversation::replace_tts`] 写入，防止旧轮次或旧预热与新音色互相污染缓存）。
    pub generation: u64,
}

impl TtsBundle {
    pub fn new(tts: Arc<dyn Tts>) -> Self {
        Self {
            tts,
            fallback_tts: None,
            playback_start_ms: None,
            label: None,
            generation: 0,
        }
    }
}

/// 识别、大模型与 Jev 筛选链路快照：每轮对话开场抓一份 `Arc<PipelineBundle>`，
/// 支持运行中热替换云端大模型 / 云端识别 / Jev 而不打断在途对话或断开设备（n229 P1）。
#[derive(Clone)]
pub struct PipelineBundle {
    pub asr: Arc<dyn Asr>,
    /// 流式识别（NV7）；有时会话边说边识别，`asr` 作为它失败时的退路。
    pub streaming_asr: Option<Arc<dyn StreamingAsr>>,
    pub llm: Arc<dyn Llm>,
    /// 后台记忆整理与提取专用的无联网大模型（未设置时回退 `llm`）。
    pub background_llm: Option<Arc<dyn Llm>>,
    /// 主大模型首字 8 秒没回应时的备用大模型（如开启 Colab T4 接管时本机已保存的云端大模型）。
    pub fallback_llm: Option<Arc<dyn Llm>>,
    /// 主大模型首字超时阈值（`None` 沿用 `settings.llm_first_token_timeout`）。
    pub llm_first_token_timeout: Option<Duration>,
    /// 可选 Jev 信息筛选与快答分流器；默认未挂载，开启后不携带任何动作授权。
    pub jev_filter: Option<Arc<crate::jev::VoiceJevFilter>>,
    /// 诊断耗时记录中的识别标签（`None` 沿用初始 `settings.model_labels`）。
    pub asr_label: Option<String>,
    /// 诊断耗时记录中的大模型标签（`None` 沿用初始 `settings.model_labels`）。
    pub llm_label: Option<String>,
    /// 诊断耗时记录中的 Jev 标签（`Some(Some(s))` 覆写、`Some(None)` 移除、`None` 沿用初始 `settings.model_labels`）。
    pub jev_label: Option<Option<String>>,
    /// Phase 4 / A11：该管线切入生效时的视觉单调代次下限（0 表示未限制，兼容纯单测）。
    pub min_vision_generation: u64,
    /// Phase 4 / A11：本快照绑定的对话大模型已被热换或吊销接管时置 `true`，
    /// 阻止持有旧快照的在途轮次把切换窗口内产生的新代次照片发给即将吊销的旧模型。
    pub llm_superseded: Arc<std::sync::atomic::AtomicBool>,
}

impl PipelineBundle {
    pub fn new(asr: Arc<dyn Asr>, llm: Arc<dyn Llm>) -> Self {
        Self {
            asr,
            streaming_asr: None,
            llm,
            background_llm: None,
            fallback_llm: None,
            llm_first_token_timeout: None,
            jev_filter: None,
            asr_label: None,
            llm_label: None,
            jev_label: None,
            min_vision_generation: 0,
            llm_superseded: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    pub fn mark_llm_superseded(&self) {
        self.llm_superseded
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub fn is_llm_superseded(&self) -> bool {
        self.llm_superseded
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// 替换新大模型前重置新快照自身的取代标记，避免与旧快照共享同一个 `AtomicBool`。
    pub fn reset_llm_lifecycle(&mut self, min_vision_generation: u64) {
        self.min_vision_generation = min_vision_generation;
        self.llm_superseded = Arc::new(std::sync::atomic::AtomicBool::new(false));
    }
}

pub(super) fn apply_model_label(labels: &mut Vec<String>, prefix: &str, value: Option<&str>) {
    match value {
        Some(next) => {
            if let Some(slot) = labels.iter_mut().find(|item| item.starts_with(prefix)) {
                *slot = next.to_owned();
            } else {
                labels.push(next.to_owned());
            }
        }
        None => {
            labels.retain(|item| !item.starts_with(prefix));
        }
    }
}

impl Conversation {
    pub fn new(
        asr: Arc<dyn Asr>,
        llm: Arc<dyn Llm>,
        tts: Arc<dyn Tts>,
        tools: Arc<dyn ToolExecutor>,
        settings: ConversationSettings,
    ) -> Self {
        let initial_wait_style = if settings.wait_cue {
            settings.wait_cue_style
        } else {
            WaitCueStyle::Off
        };
        let mut initial_tts = TtsBundle::new(tts);
        initial_tts.label = settings
            .model_labels
            .iter()
            .find(|l| l.starts_with("TTS:"))
            .cloned();
        let mut initial_pipeline = PipelineBundle::new(asr, llm);
        initial_pipeline.asr_label = settings
            .model_labels
            .iter()
            .find(|l| l.starts_with("ASR:"))
            .cloned();
        initial_pipeline.llm_label = settings
            .model_labels
            .iter()
            .find(|l| l.starts_with("LLM:"))
            .cloned();
        initial_pipeline.jev_label = Some(
            settings
                .model_labels
                .iter()
                .find(|l| l.starts_with("Jev:"))
                .cloned(),
        );
        Self {
            tts_slot: RwLock::new(Arc::new(initial_tts)),
            tts_generation: std::sync::atomic::AtomicU64::new(0),
            pipeline_slot: RwLock::new(Arc::new(initial_pipeline)),
            tools,
            settings,
            memory: None,
            speaker_enrollment: None,
            personal_context: None,
            context_retrieval: None,
            context_extraction: None,
            persona: None,
            process_trace: None,
            cache: Mutex::new(Vec::new()),
            speech_store: None,
            cache_epoch: std::sync::atomic::AtomicU64::new(0),
            wait_cue_style: std::sync::atomic::AtomicU8::new(initial_wait_style.to_u8()),
            downlink_sample_rate: std::sync::atomic::AtomicU32::new(24_000),
            clock_override: None,
            phrase_seed: None,
            standalone_pickers: Mutex::new(Vec::new()),
        }
    }

    /// 抓一份当前生效的合成链路快照（无锁读或短读锁）。
    pub fn snapshot_tts(&self) -> Arc<TtsBundle> {
        self.tts_slot
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// 抓一份当前生效的识别 / 大模型 / Jev 链路快照。
    pub fn snapshot_pipeline(&self) -> Arc<PipelineBundle> {
        self.pipeline_slot
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// 热替换语音合成链路（n229 P1）：递增代次、清空旧音色固定话术缓存，并返回指向旧快照的 `Weak`
    /// 供宿主在所有在途轮次自然释放后安全回收旧本地合成进程。
    pub fn replace_tts(&self, mut bundle: TtsBundle) -> Weak<TtsBundle> {
        let next_gen = self
            .tts_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        bundle.generation = next_gen;
        let old = {
            let mut slot = self.tts_slot.write().unwrap_or_else(|p| p.into_inner());
            std::mem::replace(&mut *slot, Arc::new(bundle))
        };
        self.invalidate_speech_cache();
        Arc::downgrade(&old)
    }

    /// 热替换识别 / 大模型 / Jev 链路（n229 P1）：在途轮次继续使用开场快照，下一轮自动切到新快照。
    pub fn replace_pipeline(&self, bundle: PipelineBundle) {
        let mut slot = self
            .pipeline_slot
            .write()
            .unwrap_or_else(|p| p.into_inner());
        *slot = Arc::new(bundle);
    }

    /// 汇总当前生效的模型诊断标签（保留静态 `VAD:` / `Kws:`，叠加最新热替换的 `ASR:` / `LLM:` / `TTS:` / `Jev:`）。
    pub fn model_labels(&self) -> Vec<String> {
        let tts = self.snapshot_tts();
        let pipeline = self.snapshot_pipeline();
        self.model_labels_from(&tts, &pipeline)
    }

    pub(crate) fn model_labels_from(
        &self,
        tts: &TtsBundle,
        pipeline: &PipelineBundle,
    ) -> Vec<String> {
        let mut labels = self.settings.model_labels.clone();
        if let Some(asr_label) = pipeline.asr_label.as_deref() {
            apply_model_label(&mut labels, "ASR:", Some(asr_label));
        }
        if let Some(llm_label) = pipeline.llm_label.as_deref() {
            apply_model_label(&mut labels, "LLM:", Some(llm_label));
        }
        if let Some(tts_label) = tts.label.as_deref() {
            apply_model_label(&mut labels, "TTS:", Some(tts_label));
        }
        if let Some(jev_override) = &pipeline.jev_label {
            apply_model_label(&mut labels, "Jev:", jev_override.as_deref());
        }
        labels
    }

    /// 为初始 TTS 快照设置起播预缓冲（毫秒）。
    pub fn with_playback_start_ms(mut self, start_ms: u32) -> Self {
        Arc::make_mut(self.tts_slot.get_mut().unwrap_or_else(|p| p.into_inner()))
            .playback_start_ms = Some(start_ms);
        self
    }

    /// 注入固定话术随机种子（供测试复现确定序列）。
    pub fn with_phrase_seed(mut self, seed: u64) -> Self {
        self.phrase_seed = Some(seed);
        self
    }

    pub(crate) fn new_session_phrase_picker(&self) -> Arc<PhrasePicker> {
        match self.phrase_seed {
            Some(seed) => Arc::new(PhrasePicker::with_seed(seed)),
            None => Arc::new(PhrasePicker::new()),
        }
    }

    pub(crate) fn standalone_phrase_picker(&self, session_id: &str) -> Arc<PhrasePicker> {
        let mut guard = self
            .standalone_pickers
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some((_, existing)) = guard.iter().find(|(id, _)| id == session_id) {
            return existing.clone();
        }
        let picker = self.new_session_phrase_picker();
        if guard.len() >= 16 {
            guard.remove(0);
        }
        guard.push((session_id.to_owned(), picker.clone()));
        picker
    }

    #[cfg(test)]
    pub(crate) fn with_clock(mut self, clock: Arc<dyn Fn() -> String + Send + Sync>) -> Self {
        self.clock_override = Some(clock);
        self
    }

    pub(super) fn clock_line(&self) -> String {
        match &self.clock_override {
            Some(clock) => clock(),
            None => local_clock_line(),
        }
    }

    /// 挂载 n59 说话角色：提示词随语音或界面切换即时更新。
    pub fn with_persona(mut self, persona: Arc<crate::persona::PersonaSwitch>) -> Self {
        self.persona = Some(persona);
        self
    }

    /// 本轮的基础系统提示：挂了角色用角色的，否则用固定设置。
    pub fn system_prompt(&self) -> String {
        match &self.persona {
            Some(persona) => persona.system_prompt(),
            None => self.settings.system_prompt.clone(),
        }
    }

    pub fn with_memory(mut self, memory: Arc<crate::memory::MemoryService>) -> Self {
        self.memory = Some(memory);
        self
    }

    /// 注入会话关闭后台总结/提取专用大模型（隔离服务端原生联网开关，防止后台总结触发搜索扣费或外发摘要）。
    pub fn with_background_llm(mut self, llm: Arc<dyn Llm>) -> Self {
        Arc::make_mut(
            self.pipeline_slot
                .get_mut()
                .unwrap_or_else(|p| p.into_inner()),
        )
        .background_llm = Some(llm);
        self
    }

    pub fn with_speaker_enrollment(
        mut self,
        enrollment: Arc<crate::speaker_enrollment::SpeakerEnrollment>,
    ) -> Self {
        self.speaker_enrollment = Some(enrollment);
        self
    }
    pub fn with_personal_context(
        mut self,
        context: Arc<crate::person_context::PersonContext>,
    ) -> Self {
        self.personal_context = Some(context);
        self
    }
    pub fn with_context_retrieval(
        mut self,
        retrieval: crate::context::retrieve::ContextRetrieval,
    ) -> Self {
        self.context_retrieval = Some(retrieval);
        self
    }
    pub fn with_context_extraction(
        mut self,
        extraction: crate::context::extract::ContextExtraction,
    ) -> Self {
        self.context_extraction = Some(extraction);
        self
    }
    pub fn with_jev_filter(mut self, filter: Arc<crate::jev::VoiceJevFilter>) -> Self {
        Arc::make_mut(
            self.pipeline_slot
                .get_mut()
                .unwrap_or_else(|p| p.into_inner()),
        )
        .jev_filter = Some(filter);
        self
    }

    /// 启用流式识别（NV7）。
    pub fn with_streaming_asr(mut self, streaming_asr: Arc<dyn StreamingAsr>) -> Self {
        Arc::make_mut(
            self.pipeline_slot
                .get_mut()
                .unwrap_or_else(|p| p.into_inner()),
        )
        .streaming_asr = Some(streaming_asr);
        self
    }

    /// 配置主大模型 8 秒首字未回应时的备用大模型（仅在 0 字输出首字超时时重试一次）。
    pub fn with_fallback_llm(mut self, fallback_llm: Arc<dyn Llm>) -> Self {
        Arc::make_mut(
            self.pipeline_slot
                .get_mut()
                .unwrap_or_else(|p| p.into_inner()),
        )
        .fallback_llm = Some(fallback_llm);
        self
    }

    /// 配置主 TTS 失败时的本地降级 TTS（当句尚未产出音频即报错时自动降级，避免整轮静音）。
    pub fn with_fallback_tts(mut self, fallback_tts: Arc<dyn Tts>) -> Self {
        Arc::make_mut(self.tts_slot.get_mut().unwrap_or_else(|p| p.into_inner())).fallback_tts =
            Some(fallback_tts);
        self
    }

    /// 热切换等待提示方式（`tone` / `voice` / `off`，立即生效，无需重启服务）。
    pub fn set_wait_cue_style(&self, style: WaitCueStyle) {
        self.wait_cue_style
            .store(style.to_u8(), std::sync::atomic::Ordering::Release);
    }

    /// 当前生效的等待提示方式。
    pub fn wait_cue_style(&self) -> WaitCueStyle {
        WaitCueStyle::from_u8(
            self.wait_cue_style
                .load(std::sync::atomic::Ordering::Acquire),
        )
    }

    /// 热更新等待提示开关（兼容布尔接口：关闭设为 `Off`，开启时若原为 `Off` 则恢复默认 `Tone`）。
    pub fn set_wait_cue_enabled(&self, enabled: bool) {
        if enabled {
            if self.wait_cue_style() == WaitCueStyle::Off {
                self.set_wait_cue_style(WaitCueStyle::Tone);
            }
        } else {
            self.set_wait_cue_style(WaitCueStyle::Off);
        }
    }

    /// 当前是否启用等待提示（非 `Off`）。
    pub fn wait_cue_enabled(&self) -> bool {
        self.wait_cue_style() != WaitCueStyle::Off
    }

    pub(crate) fn set_downlink_sample_rate(&self, sample_rate: u32) {
        if sample_rate > 0 {
            self.downlink_sample_rate
                .store(sample_rate, std::sync::atomic::Ordering::Release);
        }
    }

    pub(crate) fn downlink_sample_rate(&self) -> u32 {
        self.downlink_sample_rate
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// 仅从现有固定话术预合成内存缓存中读取音频；未命中时返回 `None`，绝不发起新合成流程。
    pub fn cached_speech_if_ready(&self, text: &str) -> Option<Pcm> {
        self.cache.lock().ok().and_then(|cache| {
            cache
                .iter()
                .find(|(key, _)| key == text)
                .map(|(_, pcm)| pcm.clone())
        })
    }

    /// 仅当当前合成代次仍与调用轮次快照一致时读取固定话术缓存，避免在途轮次混播热替换后的新音色。
    pub(super) fn cached_speech_if_ready_for_generation(
        &self,
        text: &str,
        generation: u64,
    ) -> Option<Pcm> {
        if self
            .tts_generation
            .load(std::sync::atomic::Ordering::Acquire)
            != generation
        {
            return None;
        }
        let pcm = self.cached_speech_if_ready(text)?;
        (self
            .tts_generation
            .load(std::sync::atomic::Ordering::Acquire)
            == generation)
            .then_some(pcm)
    }
    /// 整句退出意图：去掉称呼、起头词与句尾语气词后与退出词（或其连说两三遍，如“退下退下”“再见再见”）完全相等
    /// （“小智退下吧”“好了你退下”算，“不要退下”“退出登录”不算，留给正常对话）。
    pub(crate) fn is_exit(&self, text: &str) -> bool {
        is_exit_phrase(text, &self.settings.exit_words)
    }

    pub(super) fn postprocess_fixed_pcm(mut pcm: Pcm) -> Pcm {
        crate::audio::trim_trailing_silence_i16(
            &mut pcm.samples,
            pcm.sample_rate,
            crate::audio::TRAILING_SILENCE_KEEP_MS,
            crate::audio::TRAILING_SILENCE_TRIGGER_MS,
        );
        crate::audio::fade_head_i16(
            &mut pcm.samples,
            pcm.sample_rate,
            crate::audio::BOUNDARY_FADE_MS,
        );
        crate::audio::fade_tail_i16(
            &mut pcm.samples,
            pcm.sample_rate,
            crate::audio::BOUNDARY_FADE_MS,
        );
        pcm
    }

    pub(super) async fn synthesize_fixed_fallback(
        fallback: &Arc<dyn Tts>,
        text: &str,
    ) -> Result<Pcm, ProviderError> {
        let pcm = fallback.synthesize(text).await?;
        Ok(Self::postprocess_fixed_pcm(pcm))
    }

    /// n163 常连待机语音通知：主合成一句（失败时用备用合成），不进固定话术缓存。
    pub(crate) async fn notice_pcm(&self, text: &str) -> Result<Pcm, ProviderError> {
        let bundle = self.snapshot_tts();
        let spoken = apply_tts_readings(text, &self.settings.tts_readings);
        let text = spoken.as_str();
        match bundle.tts.synthesize(text).await {
            Ok(pcm) => Ok(Self::postprocess_fixed_pcm(pcm)),
            Err(primary) => match &bundle.fallback_tts {
                Some(fallback) => Self::synthesize_fixed_fallback(fallback, text)
                    .await
                    .map_err(|_| primary),
                None => Err(primary),
            },
        }
    }

    #[cfg(test)]
    pub(super) async fn cached_speech(&self, text: &str) -> Result<Pcm, ProviderError> {
        let bundle = self.snapshot_tts();
        self.cached_speech_detailed_with(text, &bundle)
            .await
            .map(|(pcm, _)| pcm)
    }

    /// 固定话术合成：返回 `(pcm, fallback_primary_error)`。
    /// 备用合成结果绝不写入缓存（n114）；若主合成失败并由备用合成完成，第二项返回主合成原始错误供本轮记录与锁定兜底。
    pub(super) async fn cached_speech_detailed_with(
        &self,
        text: &str,
        bundle: &TtsBundle,
    ) -> Result<(Pcm, Option<ProviderError>), ProviderError> {
        let is_current_generation = || {
            self.tts_generation
                .load(std::sync::atomic::Ordering::Acquire)
                == bundle.generation
        };
        if is_current_generation()
            && let Ok(cache) = self.cache.lock()
            && is_current_generation()
            && let Some((_, pcm)) = cache.iter().find(|(key, _)| key == text)
        {
            return Ok((pcm.clone(), None));
        }
        let epoch_before = self.cache_epoch.load(std::sync::atomic::Ordering::Acquire);
        // 备用合成出的音色和主合成不同，只用这一次、不进缓存（n114）：启动预热时云端还连不上，
        // 否则固定话术会一直是本地音色，直到重启
        let spoken = apply_tts_readings(text, &self.settings.tts_readings);
        // 只有固定话术清单里的句子落盘，对话内容绝不写入磁盘
        let stored = self
            .speech_store
            .as_ref()
            .zip(bundle.tts.voice_identity())
            .filter(|_| self.fixed_phrases().iter().any(|phrase| phrase == text));
        let from_disk = stored
            .as_ref()
            .and_then(|(store, voice)| store.load(voice, &spoken));
        let saved = from_disk.is_some();
        let synthesized = match from_disk {
            Some(pcm) => Ok(pcm),
            None => bundle.tts.synthesize(&spoken).await,
        };
        let (pcm, fallback_primary_err) = match synthesized {
            Ok(pcm) => (pcm, None),
            Err(primary_err) => {
                if let Some(fallback) = &bundle.fallback_tts {
                    let fb_pcm = fallback
                        .synthesize(&spoken)
                        .await
                        .map_err(|_| primary_err.clone())?;
                    (fb_pcm, Some(primary_err))
                } else {
                    return Err(primary_err);
                }
            }
        };
        // 落盘的是合成原声，和刚合成的走同一套后处理
        if let Some((store, voice)) = &stored
            && !saved
            && fallback_primary_err.is_none()
            && let Err(error) = store.save(voice, &spoken, &pcm)
        {
            // 磁盘满或目录不可写：这次照常播放，下次启动会重新合成
            laser_runtime::app_log::warn("moss-voice", format!("固定话术缓存写入失败：{error}"));
        }
        let pcm = Self::postprocess_fixed_pcm(pcm);
        if fallback_primary_err.is_none()
            && is_current_generation()
            && self.cache_epoch.load(std::sync::atomic::Ordering::Acquire) == epoch_before
            && let Ok(mut cache) = self.cache.lock()
            && is_current_generation()
            && self.cache_epoch.load(std::sync::atomic::Ordering::Acquire) == epoch_before
            && !cache.iter().any(|(key, _)| key == text)
        {
            if cache.len() >= MAX_SPEECH_CACHE_ENTRIES {
                let pinned = self.fixed_phrases();
                let evict_idx = cache
                    .iter()
                    .position(|(key, _)| !pinned.iter().any(|p| p == key))
                    .unwrap_or(0);
                cache.remove(evict_idx);
            }
            cache.push((text.to_owned(), pcm.clone()));
        }
        Ok((pcm, fallback_primary_err))
    }
    /// 返回需要预合成缓存的高频固定话术清单（去重、过滤空白）。
    pub fn fixed_phrases(&self) -> Vec<String> {
        let mut phrases = Vec::with_capacity(36);
        let mut push_unique = |text: &str| {
            let trimmed = text.trim();
            if !trimmed.is_empty() && !phrases.iter().any(|existing| existing == trimmed) {
                phrases.push(trimmed.to_owned());
            }
        };
        if let Some(wake) = self.settings.wake_reply.as_deref() {
            push_unique(wake);
        }
        push_unique(&self.settings.goodbye);
        if self.settings.error_reply == DEFAULT_ERROR_REPLY {
            // 默认设置下出错改说具体原因（n116 / n186），旧的笼统话术不会再念；断网与首字超时多说法要预合成，断网时才念得出来
            for reply in LLM_SLOW_NO_REPLY {
                push_unique(reply);
            }
            for reply in NETWORK_ERROR_REPLIES {
                push_unique(reply);
            }
        } else {
            push_unique(&self.settings.error_reply);
        }
        push_unique(STOP_OK_SPEECH);
        push_unique(STOP_ERR_SPEECH);
        push_unique(TTS_FAILED_SPEECH);
        push_unique(crate::tools::APPROVAL_SPEECH);
        push_unique(crate::tools::SUBMITTED_APPROVAL_SPEECH);
        for phrase in SLOW_QUERY_FILLER {
            push_unique(phrase);
        }
        for phrase in SLOW_GENERATE_FILLER {
            push_unique(phrase);
        }
        for phrase in SLOW_CHECK_FILLER {
            push_unique(phrase);
        }
        for phrase in SLOW_LOOK_FILLER {
            push_unique(phrase);
        }
        for phrase in BACKGROUND_QUERY_FILLER {
            push_unique(phrase);
        }
        for phrase in THINKING_WAIT_CUE {
            push_unique(phrase);
        }
        phrases
    }

    /// 清空固定话术内存缓存并递增代次（热更换本地克隆参考音色或台词时调用，n131）。
    pub fn invalidate_speech_cache(&self) {
        self.cache_epoch
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if let Ok(mut cache) = self.cache.lock() {
            cache.clear();
        }
    }

    /// 当前主合成提供方是否支持启动批量预合成（`gpt_sovits` 单卡克隆返回 `false`，固定话术改为按需现合成）。
    pub fn supports_startup_prewarm(&self) -> bool {
        self.snapshot_tts().tts.supports_startup_prewarm()
    }

    /// 提前合成高频固定话术与慢工具过渡垫音并写入内存缓存，返回成功缓存的条数。
    /// 单条合成失败不会中断其余条目，后续实际触发时仍会按需重试合成。
    pub async fn prewarm_cache(&self) -> usize {
        let bundle = self.snapshot_tts();
        if !bundle.tts.supports_startup_prewarm() {
            return 0;
        }
        let mut warmed = 0;
        for phrase in self.fixed_phrases() {
            if self
                .tts_generation
                .load(std::sync::atomic::Ordering::Acquire)
                != bundle.generation
            {
                break;
            }
            if self
                .cached_speech_detailed_with(&phrase, &bundle)
                .await
                .is_ok()
            {
                warmed += 1;
            }
        }
        warmed
    }

    #[cfg(test)]
    pub(crate) async fn prewarm_or_speak_for_test(&self, text: &str) {
        let _ = self.cached_speech(text).await;
    }

    #[cfg(test)]
    pub(crate) fn speech_cache_len_for_test(&self) -> usize {
        self.cache.lock().map(|c| c.len()).unwrap_or(0)
    }
}
