use super::*;

pub(in crate::builtin) struct ManagedIndexTts {
    pub(super) worker: Arc<Mutex<runtime::IndexWorker>>,
    pub(super) clone_root: PathBuf,
    pub(super) speed: f32,
}

impl ManagedIndexTts {
    pub(super) fn provider(&self) -> Result<GptSovitsTts, ProviderError> {
        let voice = audio_cpp::read_clone_meta(&self.clone_root)
            .map(|meta| format!("ref_{}.wav", meta.generation))
            .unwrap_or_else(|| "default".into());
        let (endpoint, token, timeout, synthesized_flag) = {
            let worker = self
                .worker
                .lock()
                .map_err(|_| ProviderError::new("IndexTTS 状态锁失败"))?;
            (
                worker.endpoint(),
                worker.token().to_owned(),
                worker.audio_timeout(),
                worker.synthesized_flag(),
            )
        };
        Ok(
            GptSovitsTts::new(&endpoint, &token, "indextts", &voice, "", self.speed)?
                .with_first_audio_timeout(timeout)
                .managed()
                .with_synthesized_flag(synthesized_flag),
        )
    }
}

impl Tts for ManagedIndexTts {
    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        Box::pin(async move { self.provider()?.synthesize(text).await })
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        chunks: tokio::sync::mpsc::UnboundedSender<Pcm>,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move { self.provider()?.synthesize_stream(text, chunks).await })
    }

    fn first_pause_min_chars(&self) -> usize {
        moss_voice_providers::gpt_sovits::CLONE_FIRST_PAUSE_MIN_CHARS
    }

    fn supports_startup_prewarm(&self) -> bool {
        false
    }

    fn model_name(&self) -> Option<String> {
        Some("IndexTTS 2.5".into())
    }
}

/// 本次合成用的参考录音文件名与参考原话：用户保存过参考录音就用它，没有保存时用内置示例。
/// 录音长度与原话不符合当前版本的要求时直接给出怎么改的中文说明，不让合成请求到了桥接程序才报错。
pub(super) fn gpt_reference(
    variant: gpt::GptSovitsVariant,
    clone_root: &Path,
) -> Result<(String, String), ProviderError> {
    match audio_cpp::read_clone_meta(clone_root) {
        Some(meta) => {
            gpt::check_reference(variant, meta.duration_secs, &meta.transcript)
                .map_err(ProviderError::new)?;
            Ok((
                format!("ref_{}.wav", meta.generation),
                gpt::prompt_text_for(variant, meta.duration_secs, &meta.transcript),
            ))
        }
        None => Ok((
            gpt::SAMPLE_VOICE.to_owned(),
            runtime::SAMPLE_TRANSCRIPT.to_owned(),
        )),
    }
}

pub(in crate::builtin) struct ManagedGptSovits {
    pub(super) worker: Arc<Mutex<gpt::GptSovitsWorker>>,
    pub(super) clone_root: PathBuf,
    pub(super) speed: f32,
    pub(super) variant: gpt::GptSovitsVariant,
}

impl ManagedGptSovits {
    pub(super) fn provider(&self) -> Result<GptSovitsTts, ProviderError> {
        let (voice, prompt_text) = gpt_reference(self.variant, &self.clone_root)?;
        let (endpoint, token, timeout, synthesized_flag) = {
            let worker = self
                .worker
                .lock()
                .map_err(|_| ProviderError::new("GPT-SoVITS 状态锁失败"))?;
            (
                worker.endpoint(),
                worker.token().to_owned(),
                worker.audio_timeout(),
                worker.synthesized_flag(),
            )
        };
        Ok(GptSovitsTts::new(
            &endpoint,
            &token,
            "gpt-sovits",
            &voice,
            &prompt_text,
            self.speed,
        )?
        .with_first_audio_timeout(timeout)
        .managed()
        .with_synthesized_flag(synthesized_flag))
    }

    pub(super) fn device(&self) -> &'static str {
        self.worker
            .lock()
            .map(|worker| worker.device().as_str())
            .unwrap_or("cpu")
    }
}

pub(super) fn worker_alive(worker: &Mutex<gpt::GptSovitsWorker>) -> bool {
    match worker.lock() {
        Ok(mut w) => w.is_alive(),
        Err(poisoned) => poisoned.into_inner().is_alive(),
    }
}

pub(super) fn stop_gpt_worker(worker: &Mutex<gpt::GptSovitsWorker>) {
    match worker.lock() {
        Ok(mut w) => w.stop(),
        Err(poisoned) => poisoned.into_inner().stop(),
    }
}

/// 清理已退出的受管 GPT-SoVITS 弱引用，返回当前全部存活的实例。
pub(super) fn retain_alive_gpt(
    workers: &mut Vec<std::sync::Weak<Mutex<gpt::GptSovitsWorker>>>,
) -> Vec<Arc<Mutex<gpt::GptSovitsWorker>>> {
    let mut alive = Vec::with_capacity(workers.len());
    workers.retain(|weak| {
        let Some(worker) = weak.upgrade() else {
            return false;
        };
        if worker_alive(&worker) {
            alive.push(worker);
            true
        } else {
            false
        }
    });
    alive
}

impl Tts for ManagedGptSovits {
    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        Box::pin(async move { self.provider()?.synthesize(text).await })
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        chunks: tokio::sync::mpsc::UnboundedSender<Pcm>,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move { self.provider()?.synthesize_stream(text, chunks).await })
    }

    fn first_pause_min_chars(&self) -> usize {
        moss_voice_providers::gpt_sovits::CLONE_FIRST_PAUSE_MIN_CHARS
    }

    fn supports_startup_prewarm(&self) -> bool {
        false
    }

    fn model_name(&self) -> Option<String> {
        Some(self.variant.label().into())
    }
}

pub(super) struct LazyManagedCloneTts {
    pub(super) runtime: Arc<ManagedCloneRuntime>,
}

impl LazyManagedCloneTts {
    async fn wait_ready_tts(
        &self,
        abort_rx: Option<&tokio::sync::mpsc::UnboundedSender<Pcm>>,
    ) -> Result<Option<Arc<dyn Tts>>, ProviderError> {
        if abort_rx.is_some_and(tokio::sync::mpsc::UnboundedSender::is_closed) {
            return Ok(None);
        }
        let mut rx = self.runtime.phase_rx.clone();
        loop {
            let current = rx.borrow_and_update().clone();
            match current {
                ManagedClonePhase::Ready(tts) => return Ok(Some(tts)),
                ManagedClonePhase::Failed(err) => {
                    return Err(ProviderError::with_category(
                        moss_voice_providers::DiagCategory::Model,
                        format!("本机声音克隆（{}）加载失败：{err}", self.runtime.label),
                    ));
                }
                ManagedClonePhase::Cancelled => {
                    return Err(ProviderError::with_category(
                        moss_voice_providers::DiagCategory::Model,
                        "本机声音克隆加载已取消",
                    ));
                }
                ManagedClonePhase::Loading => {
                    if self.runtime.cancel.load(Ordering::Acquire) {
                        return Err(ProviderError::with_category(
                            moss_voice_providers::DiagCategory::Model,
                            "本机声音克隆加载已取消",
                        ));
                    }
                    if let Some(chunks) = abort_rx {
                        tokio::select! {
                            biased;
                            () = chunks.closed() => return Ok(None),
                            changed = rx.changed() => {
                                if changed.is_err() {
                                    return Err(ProviderError::with_category(
                                        moss_voice_providers::DiagCategory::Model,
                                        "本机声音克隆加载已取消",
                                    ));
                                }
                            }
                        }
                    } else if rx.changed().await.is_err() {
                        return Err(ProviderError::with_category(
                            moss_voice_providers::DiagCategory::Model,
                            "本机声音克隆加载已取消",
                        ));
                    }
                }
            }
        }
    }
}

impl Tts for LazyManagedCloneTts {
    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        Box::pin(async move {
            let Some(tts) = self.wait_ready_tts(None).await? else {
                return Err(ProviderError::new("本机声音克隆合成已中断"));
            };
            tts.synthesize(text).await
        })
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        chunks: tokio::sync::mpsc::UnboundedSender<Pcm>,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move {
            let Some(tts) = self.wait_ready_tts(Some(&chunks)).await? else {
                return Ok(());
            };
            tts.synthesize_stream(text, chunks).await
        })
    }

    fn first_pause_min_chars(&self) -> usize {
        moss_voice_providers::gpt_sovits::CLONE_FIRST_PAUSE_MIN_CHARS
    }

    fn supports_startup_prewarm(&self) -> bool {
        false
    }

    fn model_name(&self) -> Option<String> {
        Some(self.runtime.label.to_owned())
    }
}
