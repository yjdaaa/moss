//! 桌面端本机克隆向导：试听通过后签发一次性启用凭据。

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use moss_voice::{
    audio_cpp, managed_clone as runtime, managed_gpt_sovits as gpt, settings::VoiceSettings,
};
use moss_voice_providers::{BoxFuture, Pcm, ProviderError};
use serde::Deserialize;
use serde_json::json;

use super::*;

const QWEN: &str = local_models::QWEN3_TTS_1_7B_CLONE_ID;
const SAMPLE_TEXT: &str = "你好，我是 MOSS。这段语音是在你的电脑上合成的。";

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum CloneAction {
    Detect,
    PreviewActive,
    Progress,
    Prepare {
        engine: runtime::Engine,
        /// 已按 CPU 准备好、现在显卡达标时，明确要求把共用环境改成 CUDA 版重新准备（只接受 `"cuda"`）。
        #[serde(default)]
        switch_backend: Option<SwitchBackend>,
    },
    Cancel,
    Enable {
        receipt: String,
    },
}

/// `prepare` 的 `switch_backend` 取值；目前只有从 CPU 改用显卡一种。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchBackend {
    Cuda,
}

#[derive(Default)]
pub(super) struct CloneSetup {
    running: Option<Arc<AtomicBool>>,
    enabling: bool,
    /// 正在重装 GPT-SoVITS 的共用 Python 环境：期间不启动新的 GPT-SoVITS 进程（Windows 上它会锁住 DLL）。
    reinstalling_gpt: bool,
    stage: String,
    tested: Option<TestedClone>,
}

struct TestedClone {
    receipt: String,
    engine: runtime::Engine,
    generation: Option<u64>,
    tts_selection: Value,
}

/// 清除“正在重装 GPT-SoVITS 环境”标记（安装成功、失败或取消都要清）。
struct GptReinstallGuard<'a>(&'a Mutex<CloneSetup>);

impl Drop for GptReinstallGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.lock() {
            state.reinstalling_gpt = false;
        }
    }
}

fn setup_failed(message: impl Into<String>) -> CenterError {
    CenterError::new("clone_setup_failed", 409, message.into())
}

fn tts_selection(settings: &VoiceSettings) -> Value {
    let local = &settings.builtin_local;
    json!([
        local.tts,
        local.managed_indextts,
        local.managed_gpt_sovits,
        local.tts_model,
        local.tts_speed,
        local.tts_speaker,
        settings.builtin_models.tts,
        settings.builtin_models.active_id(Section::Tts),
        settings.builtin_colab,
    ])
}

fn seed_demo(root: &Path) -> Result<u64, CenterError> {
    let b64 = moss_voice::models::audio_data_url(runtime::SAMPLE_WAV, "audio/wav");
    let wav = audio_cpp::parse_clone_wav_upload(&b64, "晓晓.wav").map_err(setup_failed)?;
    audio_cpp::store_clone_reference(root, &wav, runtime::SAMPLE_TRANSCRIPT)
        .map(|meta| meta.generation)
        .map_err(setup_failed)
}

pub(super) struct ManagedIndexTts {
    worker: Mutex<runtime::IndexWorker>,
    clone_root: PathBuf,
    speed: f32,
}

impl ManagedIndexTts {
    fn provider(&self) -> Result<GptSovitsTts, ProviderError> {
        let voice = audio_cpp::read_clone_meta(&self.clone_root)
            .map(|meta| format!("ref_{}.wav", meta.generation))
            .unwrap_or_else(|| "default".into());
        let worker = self
            .worker
            .lock()
            .map_err(|_| ProviderError::new("IndexTTS 状态锁失败"))?;
        GptSovitsTts::new(
            &worker.endpoint(),
            worker.token(),
            "indextts",
            &voice,
            "",
            self.speed,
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

    fn supports_startup_prewarm(&self) -> bool {
        false
    }

    fn model_name(&self) -> Option<String> {
        Some("IndexTTS 2.5".into())
    }
}

/// 本次合成用的参考录音文件名与参考原话：用户保存过参考录音就用它，没有保存时用内置示例。
/// 录音长度与原话不符合当前版本的要求时直接给出怎么改的中文说明，不让合成请求到了桥接程序才报错。
fn gpt_reference(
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

pub(super) struct ManagedGptSovits {
    worker: Mutex<gpt::GptSovitsWorker>,
    clone_root: PathBuf,
    speed: f32,
    variant: gpt::GptSovitsVariant,
}

impl ManagedGptSovits {
    fn provider(&self) -> Result<GptSovitsTts, ProviderError> {
        let (voice, prompt_text) = gpt_reference(self.variant, &self.clone_root)?;
        let worker = self
            .worker
            .lock()
            .map_err(|_| ProviderError::new("GPT-SoVITS 状态锁失败"))?;
        Ok(GptSovitsTts::new(
            &worker.endpoint(),
            worker.token(),
            "gpt-sovits",
            &voice,
            &prompt_text,
            self.speed,
        )?
        .with_first_audio_timeout(gpt::first_audio_timeout(worker.device()))
        .managed())
    }

    fn device(&self) -> &'static str {
        self.worker
            .lock()
            .map(|worker| worker.device().as_str())
            .unwrap_or("cpu")
    }

    fn is_alive(&self) -> bool {
        match self.worker.lock() {
            Ok(mut worker) => worker.is_alive(),
            Err(poisoned) => poisoned.into_inner().is_alive(),
        }
    }

    /// 结束桥接进程；之后的合成请求会连接失败，直到宿主重新启动一个实例。
    fn stop(&self) {
        match self.worker.lock() {
            Ok(mut worker) => worker.stop(),
            Err(poisoned) => poisoned.into_inner().stop(),
        }
    }
}

/// 清理已退出的受管 GPT-SoVITS 弱引用，返回当前全部存活的实例。
fn retain_alive_gpt(
    workers: &mut Vec<std::sync::Weak<ManagedGptSovits>>,
) -> Vec<Arc<ManagedGptSovits>> {
    let mut alive = Vec::with_capacity(workers.len());
    workers.retain(|weak| {
        let Some(tts) = weak.upgrade() else {
            return false;
        };
        if tts.is_alive() {
            alive.push(tts);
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

    fn supports_startup_prewarm(&self) -> bool {
        false
    }

    fn model_name(&self) -> Option<String> {
        Some(self.variant.label().into())
    }
}

impl BuiltinVoice {
    pub(super) fn managed_index_tts(
        &self,
        speed: f32,
        cancel: &AtomicBool,
    ) -> Result<Arc<ManagedIndexTts>, CenterError> {
        let mut slot = self
            .managed_index
            .lock()
            .map_err(|_| internal("IndexTTS 状态锁失败"))?;
        if cancel.load(Ordering::Acquire) || self.clone_shutting_down.load(Ordering::Acquire) {
            return Err(setup_failed("已取消加载 IndexTTS"));
        }
        if let Some(tts) = slot.upgrade()
            && tts.speed == speed
            && tts.worker.lock().is_ok_and(|mut w| w.is_alive())
        {
            return Ok(tts);
        }
        // 对话里正占着另一个受管模型（旧的 IndexTTS 实例、GPT-SoVITS）时，新进程要装得进可用内存
        let other_alive = slot
            .upgrade()
            .is_some_and(|tts| tts.worker.lock().is_ok_and(|mut w| w.is_alive()))
            || self.managed_gpt_alive();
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
            &self.clone_shutting_down,
        )
        .map_err(setup_failed)?;
        let tts = Arc::new(ManagedIndexTts {
            worker: Mutex::new(worker),
            clone_root,
            speed,
        });
        *slot = Arc::downgrade(&tts);
        Ok(tts)
    }

    pub(super) fn managed_gpt_sovits_tts(
        &self,
        variant: gpt::GptSovitsVariant,
        speed: f32,
        cancel: &AtomicBool,
    ) -> Result<Arc<ManagedGptSovits>, CenterError> {
        let mut workers = self
            .managed_gpt
            .lock()
            .map_err(|_| internal("GPT-SoVITS 状态锁失败"))?;
        if cancel.load(Ordering::Acquire) || self.clone_shutting_down.load(Ordering::Acquire) {
            return Err(setup_failed(format!("已取消加载 {}", variant.label())));
        }
        let alive = retain_alive_gpt(&mut workers);
        if let Some(tts) = alive
            .iter()
            .find(|tts| tts.speed == speed && tts.variant == variant)
        {
            return Ok(tts.clone());
        }
        if self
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
            &self.clone_shutting_down,
        )
        .map_err(setup_failed)?;
        let tts = Arc::new(ManagedGptSovits {
            worker: Mutex::new(worker),
            clone_root,
            speed,
            variant,
        });
        workers.push(Arc::downgrade(&tts));
        Ok(tts)
    }

    /// 当前设置选中的受管克隆合成；没有选中受管引擎时为 `None`。
    pub(super) fn managed_clone_tts(
        &self,
        local: &moss_voice::settings::BuiltinLocal,
        cancel: &AtomicBool,
    ) -> Option<Result<(Arc<dyn Tts>, String), CenterError>> {
        if let Some(variant) = local.managed_gpt_sovits {
            return Some(
                self.managed_gpt_sovits_tts(variant, local.tts_speed, cancel)
                    .map(|tts| (tts as Arc<dyn Tts>, variant.label().to_owned())),
            );
        }
        local.managed_indextts.then(|| {
            self.managed_index_tts(local.tts_speed, cancel)
                .map(|tts| (tts as Arc<dyn Tts>, "IndexTTS 2.5".to_owned()))
        })
    }

    /// 受管 IndexTTS 进程是否在跑或正在加载（锁被占着说明正在启动，按在跑算）。
    fn managed_index_alive(&self) -> bool {
        match self.managed_index.try_lock() {
            Ok(slot) => slot
                .upgrade()
                .is_some_and(|tts| tts.worker.lock().is_ok_and(|mut w| w.is_alive())),
            Err(_) => true,
        }
    }

    /// 受管 GPT-SoVITS 进程是否在跑或正在加载。
    fn managed_gpt_alive(&self) -> bool {
        match self.managed_gpt.try_lock() {
            Ok(mut workers) => !retain_alive_gpt(&mut workers).is_empty(),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                !retain_alive_gpt(&mut poisoned.into_inner()).is_empty()
            }
            Err(std::sync::TryLockError::WouldBlock) => true,
        }
    }

    /// 结束所有在跑的受管 GPT-SoVITS 进程。启动中占着槽位锁时等它结束（可被取消）。
    fn stop_managed_gpt(&self, cancel: &AtomicBool) -> Result<(), CenterError> {
        loop {
            match self.managed_gpt.try_lock() {
                Ok(mut workers) => {
                    for tts in retain_alive_gpt(&mut workers) {
                        tts.stop();
                    }
                    workers.clear();
                    return Ok(());
                }
                Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                    let mut workers = poisoned.into_inner();
                    for tts in retain_alive_gpt(&mut workers) {
                        tts.stop();
                    }
                    workers.clear();
                    return Ok(());
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    if cancel.load(Ordering::Acquire)
                        || self.clone_shutting_down.load(Ordering::Acquire)
                    {
                        return Err(setup_failed("已取消准备"));
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }

    fn clone_recommendation(&self, cancel: &AtomicBool) -> runtime::Recommendation {
        // 模型可来自升级前的目录，沿用现有下载器的运行时查找顺序。
        let index_running = self
            .managed_index
            .try_lock()
            .ok()
            .and_then(|slot| slot.upgrade())
            .is_some_and(|tts| tts.worker.lock().is_ok_and(|mut worker| worker.is_alive()));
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
        if self.clone_shutting_down.load(Ordering::Acquire) {
            return Err(setup_failed("MOSS 正在退出"));
        }
        let lock = || {
            self.clone_setup
                .lock()
                .map_err(|_| internal("克隆准备状态锁失败"))
        };
        match action {
            CloneAction::Detect => Ok(serde_json::to_value(
                self.clone_recommendation(&AtomicBool::new(false)),
            )
            .map_err(|err| internal(err.to_string()))?),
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
                    if self.clone_shutting_down.load(Ordering::Acquire) {
                        return Err(setup_failed("MOSS 正在退出"));
                    }
                    if state.running.is_some() || state.enabling {
                        return Err(setup_failed("已有本机克隆引擎正在准备"));
                    }
                    state.running = Some(cancel.clone());
                    state.tested = None;
                    state.stage = "检查本机运行条件".into();
                }
                let result = self.prepare_clone(engine, switch_backend, &cancel);
                let mut state = lock()?;
                state.running = None;
                state.stage.clear();
                self.clone_idle.notify_all();
                if cancel.load(Ordering::Acquire) {
                    return Err(setup_failed("已取消准备"));
                }
                let (tested, mut preview) = result?;
                preview["receipt"] = json!(tested.receipt);
                state.tested = Some(tested);
                Ok(preview)
            }
            CloneAction::Enable { receipt } => {
                let tested = {
                    let mut state = lock()?;
                    if self.clone_shutting_down.load(Ordering::Acquire) {
                        return Err(setup_failed("MOSS 正在退出"));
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
                    state.enabling = true;
                    tested
                };
                let result = self.enable_tested_clone(&tested);
                let mut state = lock()?;
                state.enabling = false;
                self.clone_idle.notify_all();
                if result.is_err() {
                    state.tested = Some(tested);
                }
                result
            }
        }
    }

    pub(super) fn cancel_clone_setup(&self) {
        if let Ok(state) = self.clone_setup.lock()
            && let Some(cancel) = &state.running
        {
            cancel.store(true, Ordering::Release);
        }
    }

    pub(super) fn wait_clone_setup_shutdown(&self) {
        if let Ok(state) = self.clone_setup.lock() {
            let _ = self
                .clone_idle
                .wait_timeout_while(state, Duration::from_secs(4), |s| {
                    s.running.is_some() || s.enabling
                });
        }
    }

    fn prepare_clone(
        &self,
        engine: runtime::Engine,
        switch_backend: Option<SwitchBackend>,
        cancel: &AtomicBool,
    ) -> Result<(TestedClone, Value), CenterError> {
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
            if let Ok(mut state) = self.clone_setup.lock() {
                state.stage = stage.to_owned();
            }
        };
        let preview = match engine {
            runtime::Engine::IndexTts => {
                let mirrors =
                    runtime::DownloadMirrors::from_setting(current.builtin_local.mirror.as_deref());
                runtime::prepare_index(self.models.root(), &mirrors, cancel, &report)
                    .map_err(setup_failed)?;
                report("启动 IndexTTS 并生成试听音频");
                self.preview_index(current.builtin_local.tts_speed, cancel)?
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
                self.preview_gpt_sovits(variant, current.builtin_local.tts_speed, cancel)?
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
                self.local_tts_preview_at(
                    &json!({"model_id": QWEN, "speaker": 0}),
                    reference,
                    &|| cancel.load(Ordering::Acquire),
                )?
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
        Ok((tested, preview))
    }

    /// 重装 GPT-SoVITS 环境前：标记“正在重装”（期间不启动新实例），再停掉在跑的实例。返回的守卫在安装结束时清除标记。
    fn begin_gpt_reinstall(
        &self,
        cancel: &AtomicBool,
    ) -> Result<GptReinstallGuard<'_>, CenterError> {
        self.clone_setup
            .lock()
            .map_err(|_| internal("克隆准备状态锁失败"))?
            .reinstalling_gpt = true;
        let guard = GptReinstallGuard(&self.clone_setup);
        self.stop_managed_gpt(cancel)?;
        Ok(guard)
    }

    fn preview_index(&self, speed: f32, cancel: &AtomicBool) -> Result<Value, CenterError> {
        let tts = self.managed_index_tts(speed, cancel)?;
        self.preview_tts(tts, "IndexTTS", None, cancel)
    }

    fn preview_gpt_sovits(
        &self,
        variant: gpt::GptSovitsVariant,
        speed: f32,
        cancel: &AtomicBool,
    ) -> Result<Value, CenterError> {
        let tts = self.managed_gpt_sovits_tts(variant, speed, cancel)?;
        let device = tts.device();
        self.preview_tts(tts, variant.label(), Some(device), cancel)
    }

    /// 试听当前选中的受管克隆引擎。
    fn preview_managed_clone(
        &self,
        local: &moss_voice::settings::BuiltinLocal,
        cancel: &AtomicBool,
    ) -> Result<Value, CenterError> {
        match local.managed_gpt_sovits {
            Some(variant) => self.preview_gpt_sovits(variant, local.tts_speed, cancel),
            None => self.preview_index(local.tts_speed, cancel),
        }
    }

    fn preview_tts(
        &self,
        tts: Arc<dyn Tts>,
        label: &str,
        device: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<Value, CenterError> {
        let started = Instant::now();
        let pcm = crate::block_on(async {
            let cancelled = || {
                cancel.load(Ordering::Acquire) || self.clone_shutting_down.load(Ordering::Acquire)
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
        Ok(
            json!({"ok": true, "detail": format!("{label} 已在本机生成试听音频"), "device": device, "elapsed_ms": started.elapsed().as_millis() as u64, "audio_data_url": moss_voice::models::audio_data_url(&wav, "audio/wav")}),
        )
    }

    fn prepare_qwen(&self, cancel: &AtomicBool, report: &dyn Fn(&str)) -> Result<(), CenterError> {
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

    fn enable_tested_clone(&self, tested: &TestedClone) -> Result<Value, CenterError> {
        let _lifecycle = self
            .lifecycle
            .lock()
            .map_err(|_| internal("内置语音服务状态锁失败"))?;
        if self.clone_shutting_down.load(Ordering::Acquire) {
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
        }
        let mut status = self.status();
        status["restarted"] = Value::Bool(restarted);
        Ok(status)
    }
}

pub(super) async fn wait_cancelled(cancelled: &(dyn Fn() -> bool + Sync)) {
    let mut tick = tokio::time::interval(Duration::from_millis(150));
    while !cancelled() {
        tick.tick().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_activation_requires_a_successful_preview_and_preserves_existing_tts() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host)).0.unwrap();
        let before = tts_selection(&builtin.settings());
        let error = builtin
            .managed_clone_action(CloneAction::Enable {
                receipt: "unissued".into(),
            })
            .unwrap_err();
        assert!(error.message.contains("成功试听"));
        let error = builtin
            .local_save(&json!({"tts": true, "tts_model": QWEN}))
            .unwrap_err();
        assert!(error.message.contains("试听"));
        assert_eq!(tts_selection(&builtin.settings()), before);
        assert!(audio_cpp::read_clone_meta(&builtin.local_clone_root()).is_none());
    }

    #[test]
    fn gpt_sovits_actions_use_the_contract_ids_and_reject_unprepared_enable() {
        let action: CloneAction =
            serde_json::from_str(r#"{"action":"prepare","engine":"gpt_sovits_v5"}"#).unwrap();
        assert!(matches!(
            action,
            CloneAction::Prepare {
                engine: runtime::Engine::GptSovitsV5,
                switch_backend: None,
            }
        ));
        // 改用显卡重新准备：只认 "cuda"，其他取值与未知字段值一律拒绝
        let action: CloneAction = serde_json::from_str(
            r#"{"action":"prepare","engine":"gpt_sovits","switch_backend":"cuda"}"#,
        )
        .unwrap();
        assert!(matches!(
            action,
            CloneAction::Prepare {
                engine: runtime::Engine::GptSovits,
                switch_backend: Some(SwitchBackend::Cuda),
            }
        ));
        assert!(
            serde_json::from_str::<CloneAction>(
                r#"{"action":"prepare","engine":"gpt_sovits","switch_backend":"cpu"}"#
            )
            .is_err()
        );
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host)).0.unwrap();
        // 没有当前受管引擎时不能试听
        let error = builtin
            .managed_clone_action(CloneAction::PreviewActive)
            .unwrap_err();
        assert!(error.message.contains("未启用"));
        // 引擎环境已移除时，带着旧凭据启用也要失败，且不改设置、不留示例参考音
        let before = tts_selection(&builtin.settings());
        let tested = TestedClone {
            receipt: "r".into(),
            engine: runtime::Engine::GptSovits,
            generation: None,
            tts_selection: before.clone(),
        };
        let error = builtin.enable_tested_clone(&tested).unwrap_err();
        assert!(error.message.contains("已移除"), "{}", error.message);
        assert_eq!(tts_selection(&builtin.settings()), before);
        assert_eq!(builtin.settings().builtin_local.managed_gpt_sovits, None);
        // 选用的版本进入试听选择指纹：版本变了，旧试听凭据不能再用来启用
        let mut changed = builtin.settings();
        changed.builtin_local.managed_gpt_sovits = Some(gpt::GptSovitsVariant::V2ProPlus);
        assert_ne!(tts_selection(&changed), before);
    }

    #[test]
    fn switching_to_cuda_is_validated_server_side_and_blocks_new_gpt_workers_while_reinstalling() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host)).0.unwrap();
        // 什么都没准备好（环境不是按 CPU 准备的）：前端说要改用显卡也不照办，且不开始下载
        let error = builtin
            .managed_clone_action(CloneAction::Prepare {
                engine: runtime::Engine::GptSovits,
                switch_backend: Some(SwitchBackend::Cuda),
            })
            .unwrap_err();
        assert_eq!(error.code, "clone_setup_failed");
        assert!(
            error.message.contains("现在不能改用显卡重新准备"),
            "{}",
            error.message
        );
        assert!(builtin.clone_setup.lock().unwrap().running.is_none());
        let downloaded = std::fs::read_dir(builtin.models.root().join(".runtime"))
            .map(|entries| {
                entries
                    .flatten()
                    .any(|e| e.file_name().to_string_lossy().starts_with("gpt-sovits"))
            })
            .unwrap_or(false);
        assert!(!downloaded, "校验不通过时不能开始准备");
        // 重装环境期间不启动新的 GPT-SoVITS 进程；守卫结束后标记清除
        {
            let _guard = builtin
                .begin_gpt_reinstall(&AtomicBool::new(false))
                .unwrap();
            assert!(builtin.clone_setup.lock().unwrap().reinstalling_gpt);
            let error = builtin
                .managed_gpt_sovits_tts(
                    gpt::GptSovitsVariant::V2ProPlus,
                    1.0,
                    &AtomicBool::new(false),
                )
                .err()
                .unwrap();
            assert!(error.message.contains("重新准备"), "{}", error.message);
        }
        assert!(!builtin.clone_setup.lock().unwrap().reinstalling_gpt);
        let error = builtin
            .managed_gpt_sovits_tts(
                gpt::GptSovitsVariant::V2ProPlus,
                1.0,
                &AtomicBool::new(false),
            )
            .err()
            .unwrap();
        assert!(!error.message.contains("重新准备"), "{}", error.message);
    }

    #[test]
    fn all_live_gpt_workers_are_tracked_reused_and_stopped_together() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host)).0.unwrap();
        let spawn_dummy = |name: &str, variant: gpt::GptSovitsVariant| {
            let child = if cfg!(windows) {
                std::process::Command::new("ping")
                    .args(["-n", "30", "127.0.0.1"])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap()
            } else {
                use std::os::unix::process::CommandExt;
                std::process::Command::new("sleep")
                    .arg("30")
                    .process_group(0)
                    .spawn()
                    .unwrap()
            };
            let worker = gpt::GptSovitsWorker::from_child_for_test(
                child,
                temp.path().join(name),
                variant,
                gpt::Backend::Cpu,
            );
            Arc::new(ManagedGptSovits {
                worker: Mutex::new(worker),
                clone_root: builtin.local_clone_root(),
                speed: 1.0,
                variant,
            })
        };

        assert!(!builtin.managed_gpt_alive());
        let chat_v2 = spawn_dummy("chat-v2", gpt::GptSovitsVariant::V2ProPlus);
        let preview_v5 = spawn_dummy("preview-v5", gpt::GptSovitsVariant::V5);
        builtin
            .managed_gpt
            .lock()
            .unwrap()
            .extend([Arc::downgrade(&chat_v2), Arc::downgrade(&preview_v5)]);
        assert!(builtin.managed_gpt_alive());

        // 试听另一个版本结束后 preview_v5 释放并退出，但对话持有的 chat_v2 仍在跑：
        // 存活判断不能因最近启动的实例已退出而漏判，且同参数请求仍复用 chat_v2 并顺手清理失效弱引用
        drop(preview_v5);
        assert!(builtin.managed_gpt_alive());
        let reused = builtin
            .managed_gpt_sovits_tts(
                gpt::GptSovitsVariant::V2ProPlus,
                1.0,
                &AtomicBool::new(false),
            )
            .unwrap();
        assert!(Arc::ptr_eq(&reused, &chat_v2));
        assert_eq!(builtin.managed_gpt.lock().unwrap().len(), 1);

        // 对话拿着 v2、试听又起了 v5 时，stop_managed_gpt 必须把所有活着的实例一起停掉
        let active_v5 = spawn_dummy("active-v5", gpt::GptSovitsVariant::V5);
        builtin
            .managed_gpt
            .lock()
            .unwrap()
            .push(Arc::downgrade(&active_v5));
        assert!(chat_v2.is_alive() && active_v5.is_alive());
        builtin.stop_managed_gpt(&AtomicBool::new(false)).unwrap();
        assert!(!chat_v2.is_alive());
        assert!(!active_v5.is_alive());
        assert!(!builtin.managed_gpt_alive());
        assert!(builtin.managed_gpt.lock().unwrap().is_empty());
    }

    #[test]
    fn managed_gpt_sovits_reference_follows_the_variant_rules() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        // 没有保存过参考录音：用内置示例（4 秒多，两个版本都满足要求）
        for variant in gpt::GptSovitsVariant::ALL {
            let (voice, prompt) = gpt_reference(variant, root).unwrap();
            assert_eq!(voice, gpt::SAMPLE_VOICE);
            assert_eq!(prompt, runtime::SAMPLE_TRANSCRIPT);
        }
        let store = |seconds: usize, transcript: &str| {
            let samples: Vec<i16> = (0..24_000 * seconds)
                .map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16)
                .collect();
            let wav = moss_voice_providers::wav::encode_wav(&samples, 24_000);
            let b64 = moss_voice::models::audio_data_url(&wav, "audio/wav");
            let wav = audio_cpp::parse_clone_wav_upload(&b64, "mine.wav").unwrap();
            audio_cpp::store_clone_reference(root, &wav, transcript).unwrap()
        };
        // 8 秒带原话：两个版本都按原样使用
        let meta = store(8, "你好，今天天气不错。");
        for variant in gpt::GptSovitsVariant::ALL {
            let (voice, prompt) = gpt_reference(variant, root).unwrap();
            assert_eq!(voice, format!("ref_{}.wav", meta.generation));
            assert_eq!(prompt, "你好，今天天气不错。");
        }
        // 12 秒：v2ProPlus 由桥接程序截取并不带原话；v5 要求重录，说明里写明当前时长
        store(12, "你好，今天天气不错。");
        let (_, prompt) = gpt_reference(gpt::GptSovitsVariant::V2ProPlus, root).unwrap();
        assert_eq!(prompt, "");
        let error = gpt_reference(gpt::GptSovitsVariant::V5, root).unwrap_err();
        assert!(error.message.contains("12.0") && error.message.contains("重新录"));
        // 没写原话：v2ProPlus 可以，v5 提示补原话
        store(6, "");
        assert!(gpt_reference(gpt::GptSovitsVariant::V2ProPlus, root).is_ok());
        let error = gpt_reference(gpt::GptSovitsVariant::V5, root).unwrap_err();
        assert!(error.message.contains("原话"));
    }
}
