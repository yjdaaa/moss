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
/// 已试听待启用或停服态已启用待下次启动复用的克隆子进程最大空闲保留时长（10 分钟）；
/// 超时自动结束进程归还数 GB 内存 / 显存，正在服务对话的 active 进程不受此超时限制。
pub(super) const TESTED_WARM_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// active 与另一引擎的 tested 子进程同时驻留时至少需保留的系统可用物理内存（2 GiB）；
/// 低于此阈值时优先保留正在服务对话的 active 进程，提前释放 tested 暂存进程。
const WARM_COEXIST_MIN_FREE_BYTES: u64 = 2 * (1 << 30);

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
    enabling: Option<runtime::Engine>,
    finishing: bool,
    /// 正在重装 GPT-SoVITS 的共用 Python 环境：期间不启动新的 GPT-SoVITS 进程（Windows 上它会锁住 DLL）。
    reinstalling_gpt: bool,
    stage: String,
    tested: Option<TestedClone>,
}

#[derive(Clone)]
pub(super) enum WarmCloneWorker {
    Index(Arc<Mutex<runtime::IndexWorker>>),
    Gpt {
        variant: gpt::GptSovitsVariant,
        worker: Arc<Mutex<gpt::GptSovitsWorker>>,
    },
}

#[derive(Default)]
pub(super) struct WarmCloneSlots {
    /// 内置语音服务当前正在使用的受管克隆子进程（服务运行及设置变更重启期间固定保留）。
    active: Option<WarmCloneWorker>,
    /// 已试听待启用、正在启用或停服态已启用待下次 `start` 复用的受管克隆子进程（受空闲超时与参考音代次约束）。
    tested: Option<TestedWarmClone>,
}

struct TestedWarmClone {
    worker: WarmCloneWorker,
    engine: runtime::Engine,
    generation: Option<u64>,
    armed_at: Instant,
    /// 停服态下用户已点「启用」：回执已消费，保留子进程供下一次启动服务直接复用。
    awaiting_start: bool,
}

impl WarmCloneSlots {
    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.active.is_none() && self.tested.is_none()
    }
}

fn engine_memory_need(engine: runtime::Engine) -> u64 {
    match engine {
        runtime::Engine::IndexTts => runtime::index_memory_need(),
        runtime::Engine::GptSovits | runtime::Engine::GptSovitsV5 => engine
            .gpt_sovits_variant()
            .map_or(0, gpt::GptSovitsVariant::ram_need),
        runtime::Engine::Qwen => 0,
    }
}

impl WarmCloneWorker {
    fn matches_engine(&self, engine: runtime::Engine) -> bool {
        match (self, engine) {
            (Self::Index(_), runtime::Engine::IndexTts) => true,
            (Self::Gpt { variant, .. }, other) => other.gpt_sovits_variant() == Some(*variant),
            _ => false,
        }
    }

    fn is_alive(&self) -> bool {
        match self {
            Self::Index(worker) => match worker.lock() {
                Ok(mut w) => w.is_alive(),
                Err(poisoned) => poisoned.into_inner().is_alive(),
            },
            Self::Gpt { worker, .. } => match worker.lock() {
                Ok(mut w) => w.is_alive(),
                Err(poisoned) => poisoned.into_inner().is_alive(),
            },
        }
    }

    fn stop(&self) {
        match self {
            Self::Index(worker) => match worker.lock() {
                Ok(mut w) => w.stop(),
                Err(poisoned) => poisoned.into_inner().stop(),
            },
            Self::Gpt { worker, .. } => match worker.lock() {
                Ok(mut w) => w.stop(),
                Err(poisoned) => poisoned.into_inner().stop(),
            },
        }
    }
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
    worker: Arc<Mutex<runtime::IndexWorker>>,
    clone_root: PathBuf,
    speed: f32,
}

impl ManagedIndexTts {
    fn provider(&self) -> Result<GptSovitsTts, ProviderError> {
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
    worker: Arc<Mutex<gpt::GptSovitsWorker>>,
    clone_root: PathBuf,
    speed: f32,
    variant: gpt::GptSovitsVariant,
}

impl ManagedGptSovits {
    fn provider(&self) -> Result<GptSovitsTts, ProviderError> {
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

    fn device(&self) -> &'static str {
        self.worker
            .lock()
            .map(|worker| worker.device().as_str())
            .unwrap_or("cpu")
    }
}

fn worker_alive(worker: &Mutex<gpt::GptSovitsWorker>) -> bool {
    match worker.lock() {
        Ok(mut w) => w.is_alive(),
        Err(poisoned) => poisoned.into_inner().is_alive(),
    }
}

fn stop_gpt_worker(worker: &Mutex<gpt::GptSovitsWorker>) {
    match worker.lock() {
        Ok(mut w) => w.stop(),
        Err(poisoned) => poisoned.into_inner().stop(),
    }
}

/// 清理已退出的受管 GPT-SoVITS 弱引用，返回当前全部存活的实例。
fn retain_alive_gpt(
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

    fn supports_startup_prewarm(&self) -> bool {
        false
    }

    fn model_name(&self) -> Option<String> {
        Some(self.variant.label().into())
    }
}

impl BuiltinVoice {
    fn warm_clone_blocked(&self, worker: &WarmCloneWorker) -> bool {
        if self.clone_shutting_down.load(Ordering::Acquire) {
            return true;
        }
        matches!(worker, WarmCloneWorker::Gpt { .. })
            && self
                .clone_setup
                .lock()
                .map(|s| s.reinstalling_gpt)
                .unwrap_or(false)
    }

    fn pin_active_warm_clone(&self, next: WarmCloneWorker) {
        if self.warm_clone_blocked(&next) {
            next.stop();
            return;
        }
        let (rejected, replaced_active, consumed_tested) = {
            let mut slots = self
                .warm_clone
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if self.clone_shutting_down.load(Ordering::Acquire) {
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

    fn set_tested_warm_clone(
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
                .warm_clone
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if self.clone_shutting_down.load(Ordering::Acquire) {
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

    fn mark_warm_clone_awaiting_start(&self, engine: runtime::Engine, generation: Option<u64>) {
        let mut slots = self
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
    fn evict_tested_warm_clone_except(&self, keep: runtime::Engine) {
        let evicted = {
            let mut slots = self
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

    fn clear_warm_gpt(&self) {
        let (active_gpt, tested_gpt) = {
            let mut slots = self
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
    pub(super) fn clear_warm_clone(&self) {
        let (active, tested) = {
            let mut slots = self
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
    pub(super) fn reap_expired_warm_clone(&self, now: Instant) {
        let expired = self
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

    fn find_live_worker(
        &self,
        engine: runtime::Engine,
        reinstalling_gpt: bool,
    ) -> Option<WarmCloneWorker> {
        match engine {
            runtime::Engine::IndexTts => {
                let slot = self.managed_index.try_lock().ok()?;
                let worker = slot.upgrade()?;
                worker
                    .lock()
                    .is_ok_and(|mut w| w.is_alive())
                    .then_some(WarmCloneWorker::Index(worker))
            }
            runtime::Engine::GptSovits | runtime::Engine::GptSovitsV5 if !reinstalling_gpt => {
                let variant = engine.gpt_sovits_variant()?;
                let mut workers = self.managed_gpt.try_lock().ok()?;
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
    pub(super) fn evict_unused_warm_clone(&self, service_restarting: bool) {
        self.evict_unused_warm_clone_with(
            service_restarting,
            Instant::now(),
            runtime::available_memory_bytes(),
        );
    }

    pub(super) fn evict_unused_warm_clone_with(
        &self,
        service_restarting: bool,
        now: Instant,
        available_bytes: Option<u64>,
    ) {
        if self.clone_shutting_down.load(Ordering::Acquire) {
            self.clear_warm_clone();
            return;
        }
        let settings = self.settings();
        let current_sel = tts_selection(&settings);
        let current_gen =
            audio_cpp::read_clone_meta(&self.local_clone_root()).map(|m| m.generation);
        let configured_engine = if self.active_colab(&settings).ok().flatten().is_some() {
            None
        } else if let Some(variant) = settings.builtin_local.managed_gpt_sovits {
            Some(runtime::Engine::from_variant(variant))
        } else if settings.builtin_local.managed_indextts {
            Some(runtime::Engine::IndexTts)
        } else {
            None
        };
        let non_qwen = |engine: runtime::Engine| match engine {
            runtime::Engine::Qwen => None,
            other => Some(other),
        };
        let (tested_receipt_engine, enabling_engine, reinstalling_gpt) = {
            let mut setup = self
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
                && !self.clone_shutting_down.load(Ordering::Acquire)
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

    pub(super) fn managed_index_tts(
        &self,
        speed: f32,
        cancel: &AtomicBool,
    ) -> Result<Arc<ManagedIndexTts>, CenterError> {
        let worker = {
            let mut slot = self
                .managed_index
                .lock()
                .map_err(|_| internal("IndexTTS 状态锁失败"))?;
            if cancel.load(Ordering::Acquire) || self.clone_shutting_down.load(Ordering::Acquire) {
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
                    &self.clone_shutting_down,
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

    pub(super) fn managed_gpt_sovits_tts(
        &self,
        variant: gpt::GptSovitsVariant,
        speed: f32,
        cancel: &AtomicBool,
    ) -> Result<Arc<ManagedGptSovits>, CenterError> {
        let worker = {
            let mut workers = self
                .managed_gpt
                .lock()
                .map_err(|_| internal("GPT-SoVITS 状态锁失败"))?;
            if cancel.load(Ordering::Acquire) || self.clone_shutting_down.load(Ordering::Acquire) {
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
    pub(super) fn managed_clone_tts(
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
                (tts as Arc<dyn Tts>, "IndexTTS 2.5".to_owned())
            })
        })
    }

    /// 受管 IndexTTS 进程是否在跑或正在加载（锁被占着说明正在启动，按在跑算）。
    fn managed_index_alive(&self) -> bool {
        match self.managed_index.try_lock() {
            Ok(slot) => slot
                .upgrade()
                .is_some_and(|worker| worker.lock().is_ok_and(|mut w| w.is_alive())),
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
        self.clear_warm_gpt();
        loop {
            match self.managed_gpt.try_lock() {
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
        if self.clone_shutting_down.load(Ordering::Acquire) {
            return Err(setup_failed("MOSS 正在退出"));
        }
        self.reap_expired_warm_clone(Instant::now());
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
                    if state.running.is_some() || state.enabling.is_some() || state.finishing {
                        return Err(setup_failed("已有本机克隆引擎正在准备"));
                    }
                    state.running = Some(cancel.clone());
                    state.tested = None;
                    state.stage = "检查本机运行条件".into();
                }
                let result = self.prepare_clone(engine, switch_backend, &cancel);
                let finish_idle = |me: &Self| {
                    if let Ok(mut state) = me.clone_setup.lock() {
                        state.running = None;
                        state.finishing = false;
                        state.stage.clear();
                        me.clone_idle.notify_all();
                    }
                };
                if cancel.load(Ordering::Acquire)
                    || self.clone_shutting_down.load(Ordering::Acquire)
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
                    if self.clone_shutting_down.load(Ordering::Acquire) {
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
                    if result.is_err() && !self.clone_shutting_down.load(Ordering::Acquire) {
                        state.tested = Some(tested);
                    }
                }
                self.evict_unused_warm_clone(false);
                if let Ok(mut state) = self.clone_setup.lock() {
                    state.finishing = false;
                    self.clone_idle.notify_all();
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
                    s.running.is_some() || s.enabling.is_some() || s.finishing
                });
        }
    }

    fn prepare_clone(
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
            if let Ok(mut state) = self.clone_setup.lock() {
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
                (
                    self.local_tts_preview_at(
                        &json!({"model_id": QWEN, "speaker": 0}),
                        reference,
                        &|| cancel.load(Ordering::Acquire),
                    )?,
                    None,
                )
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

    fn preview_index(
        &self,
        speed: f32,
        cancel: &AtomicBool,
    ) -> Result<(Value, WarmCloneWorker), CenterError> {
        let tts = self.managed_index_tts(speed, cancel)?;
        let warm = WarmCloneWorker::Index(tts.worker.clone());
        let preview = self.preview_tts(tts, "IndexTTS", None, cancel)?;
        Ok((preview, warm))
    }

    fn preview_gpt_sovits(
        &self,
        variant: gpt::GptSovitsVariant,
        speed: f32,
        cancel: &AtomicBool,
    ) -> Result<(Value, WarmCloneWorker), CenterError> {
        let tts = self.managed_gpt_sovits_tts(variant, speed, cancel)?;
        let warm = WarmCloneWorker::Gpt {
            variant,
            worker: tts.worker.clone(),
        };
        let device = tts.device();
        let preview = self.preview_tts(tts, variant.label(), Some(device), cancel)?;
        Ok((preview, warm))
    }

    /// 试听当前选中的受管克隆引擎（不向保活槽位写入新句柄，避免停服态试听残留常驻进程）。
    fn preview_managed_clone(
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
                if let Ok(mut state) = self.clone_setup.lock() {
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

    fn spawn_dummy_child() -> std::process::Child {
        #[cfg(windows)]
        {
            std::process::Command::new("ping")
                .args(["-n", "30", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            std::process::Command::new("sleep")
                .arg("30")
                .process_group(0)
                .spawn()
                .unwrap()
        }
    }

    #[test]
    fn all_live_gpt_workers_are_tracked_reused_and_stopped_together() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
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
        assert_eq!(builtin.managed_gpt.lock().unwrap().len(), 1);

        // 对话拿着 v2、试听又起了 v5 时，stop_managed_gpt 必须把保活槽位与所有活着的实例一起停掉
        let active_v5 = spawn_dummy("active-v5", gpt::GptSovitsVariant::V5);
        builtin
            .managed_gpt
            .lock()
            .unwrap()
            .push(Arc::downgrade(&active_v5));
        assert!(worker_alive(&chat_v2) && worker_alive(&active_v5));
        builtin.stop_managed_gpt(&AtomicBool::new(false)).unwrap();
        assert!(!worker_alive(&chat_v2));
        assert!(!worker_alive(&active_v5));
        assert!(!builtin.managed_gpt_alive());
        assert!(builtin.managed_gpt.lock().unwrap().is_empty());
        assert!(builtin.warm_clone.lock().unwrap().is_empty());
    }

    fn spawn_mock_wav_server(expected_requests: usize) -> (u16, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let wav = moss_voice_providers::wav::encode_wav(&[1200, -1200, 2400, -2400], 24_000);
        let handle = std::thread::spawn(move || {
            for _ in 0..expected_requests {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = Vec::with_capacity(1024);
                let mut chunk = [0u8; 512];
                let mut content_len = 0usize;
                let mut header_end = None;
                while let Ok(n) = stream.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        let end = pos + 4;
                        header_end = Some(end);
                        let head = String::from_utf8_lossy(&buf[..end]);
                        content_len = head
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                    }
                    if let Some(end) = header_end
                        && buf.len() >= end + content_len
                    {
                        break;
                    }
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&wav);
                let _ = stream.flush();
            }
        });
        (port, handle)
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
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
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
        *builtin.managed_index.lock().unwrap() = Arc::downgrade(&transient);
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
        assert!(builtin.warm_clone.lock().unwrap().is_empty());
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
        *builtin.managed_index.lock().unwrap() = Arc::downgrade(&idx_worker);
        let preview_handle = builtin
            .managed_index_tts(1.0, &AtomicBool::new(false))
            .unwrap();
        assert!(Arc::ptr_eq(&preview_handle.worker, &idx_worker));
        let sel = tts_selection(&builtin.settings());
        builtin.clone_setup.lock().unwrap().tested = Some(TestedClone {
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
        builtin.clone_setup.lock().unwrap().tested = None;
        builtin.evict_unused_warm_clone(false);
        assert!(
            !builtin.managed_index_alive(),
            "停服态无有效凭据时不得仅凭静态设置滞留保活进程"
        );

        // 2) 服务运行中启用并调语速重启：0 秒复用同一子进程，不重新拉起 Python
        let running_worker = spawn_index("running-index");
        let expected_ptr = Arc::as_ptr(&running_worker);
        *builtin.managed_index.lock().unwrap() = Arc::downgrade(&running_worker);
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
        assert!(builtin.warm_clone.lock().unwrap().is_empty());

        // 4) 显式停止内置语音服务（stop）也会立即结束保活进程
        let idx_worker_2 = spawn_index("active-index-2");
        *builtin.managed_index.lock().unwrap() = Arc::downgrade(&idx_worker_2);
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
        assert!(builtin.warm_clone.lock().unwrap().is_empty());
        assert!(
            late_weak
                .upgrade()
                .is_none_or(|w| !w.lock().unwrap().is_alive()),
            "退出阶段不得再滞留任何保活子进程"
        );
    }

    fn init_chat_ready_builtin(temp: &Path) -> Arc<BuiltinVoice> {
        let free_port = || {
            std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        };
        let host =
            Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp)).unwrap());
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
        moss_voice::settings::save(&temp.join("settings.json"), &initial).unwrap();
        init(Some(host)).0.unwrap()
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
            builtin.warm_clone.lock().unwrap().active.is_some(),
            "准备其他引擎试听时不得解除当前正在使用的 active 固定句柄"
        );
        let idx_worker = Arc::new(Mutex::new(runtime::IndexWorker::from_child_for_test(
            spawn_dummy_child(),
            temp.path().join("tested-index"),
        )));
        *builtin.managed_index.lock().unwrap() = Arc::downgrade(&idx_worker);
        builtin.clone_setup.lock().unwrap().tested = Some(TestedClone {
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
        builtin.warm_clone.lock().unwrap().active = None;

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
            builtin.managed_index.lock().unwrap().upgrade().unwrap()
        } else {
            let fresh = Arc::new(Mutex::new(runtime::IndexWorker::from_child_for_test(
                spawn_dummy_child(),
                temp.path().join("tested-index-2"),
            )));
            *builtin.managed_index.lock().unwrap() = Arc::downgrade(&fresh);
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
        *builtin.managed_index.lock().unwrap() = Arc::downgrade(&cold_tested_idx);
        builtin.clone_setup.lock().unwrap().tested = Some(TestedClone {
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

    #[test]
    fn tested_warm_clone_reuses_on_enable_and_stopped_start_and_expires_on_idle_or_generation_change()
     {
        let temp = tempfile::tempdir().unwrap();
        let builtin = init_chat_ready_builtin(temp.path());
        runtime::fake_install_index_for_test(builtin.models.root());

        let spawn_index = |name: &str| {
            Arc::new(Mutex::new(runtime::IndexWorker::from_child_for_test(
                spawn_dummy_child(),
                temp.path().join(name),
            )))
        };

        // 1) 服务运行状态下点「启用」（enabling 保留路径）：消耗回执、停掉旧引擎并 0 秒复用已试听 worker
        let old_gpt = Arc::new(Mutex::new(gpt::GptSovitsWorker::from_child_for_test(
            spawn_dummy_child(),
            temp.path().join("old-gpt"),
            gpt::GptSovitsVariant::V2ProPlus,
            gpt::Backend::Cpu,
        )));
        builtin
            .managed_gpt
            .lock()
            .unwrap()
            .push(Arc::downgrade(&old_gpt));
        moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
            s.builtin_local.managed_gpt_sovits = Some(gpt::GptSovitsVariant::V2ProPlus);
            Ok(())
        })
        .unwrap();
        builtin.start().unwrap();
        drop(old_gpt);
        assert!(builtin.managed_gpt_alive());

        let tested_running = spawn_index("enable-while-running");
        let tested_running_ptr = Arc::as_ptr(&tested_running);
        *builtin.managed_index.lock().unwrap() = Arc::downgrade(&tested_running);
        builtin.clone_setup.lock().unwrap().tested = Some(TestedClone {
            receipt: "rcpt-enable-running".into(),
            engine: runtime::Engine::IndexTts,
            generation: None,
            tts_selection: tts_selection(&builtin.settings()),
        });
        builtin.set_tested_warm_clone(
            WarmCloneWorker::Index(tested_running),
            runtime::Engine::IndexTts,
            None,
        );
        let res = builtin
            .managed_clone_action(CloneAction::Enable {
                receipt: "rcpt-enable-running".into(),
            })
            .unwrap();
        assert_eq!(res["restarted"], true);
        assert!(
            !builtin.managed_gpt_alive(),
            "启用新克隆引擎后旧 GPT-SoVITS 进程须立即释放"
        );
        assert!(builtin.managed_index_alive());
        let active_idx = builtin
            .managed_index_tts(1.0, &AtomicBool::new(false))
            .unwrap();
        assert_eq!(
            Arc::as_ptr(&active_idx.worker),
            tested_running_ptr,
            "运行态启用必须经 enabling 路径直接复用已试听子进程"
        );
        drop(active_idx);

        // 2) 服务停止状态下点「启用」，随后调 start()：启用后 worker 保持存活并在 start 时 0 秒复用
        builtin.stop();
        assert!(!builtin.running() && !builtin.managed_index_alive());
        moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
            s.builtin_local.managed_indextts = false;
            Ok(())
        })
        .unwrap();

        let tested_stopped = spawn_index("enable-while-stopped");
        let tested_stopped_ptr = Arc::as_ptr(&tested_stopped);
        *builtin.managed_index.lock().unwrap() = Arc::downgrade(&tested_stopped);
        builtin.clone_setup.lock().unwrap().tested = Some(TestedClone {
            receipt: "rcpt-enable-stopped".into(),
            engine: runtime::Engine::IndexTts,
            generation: None,
            tts_selection: tts_selection(&builtin.settings()),
        });
        builtin.set_tested_warm_clone(
            WarmCloneWorker::Index(tested_stopped),
            runtime::Engine::IndexTts,
            None,
        );
        let res = builtin
            .managed_clone_action(CloneAction::Enable {
                receipt: "rcpt-enable-stopped".into(),
            })
            .unwrap();
        assert_eq!(res["restarted"], false);
        assert!(!builtin.running());
        assert!(
            builtin.managed_index_alive(),
            "停服态点击启用消耗回执后必须继续保留已试听子进程至下次启动"
        );
        builtin.start().unwrap();
        assert!(builtin.running());
        let started_idx = builtin
            .managed_index_tts(1.0, &AtomicBool::new(false))
            .unwrap();
        assert_eq!(
            Arc::as_ptr(&started_idx.worker),
            tested_stopped_ptr,
            "停服态启用后下次 start 必须直接复用该子进程"
        );
        assert!(
            builtin.warm_clone.lock().unwrap().tested.is_none(),
            "启动服务接管到 active 后清空 awaiting_start 暂存项"
        );
        drop(started_idx);

        // 3) 空闲超时释放：tested 在未超时前保留，满 TESTED_WARM_IDLE_TIMEOUT 立即释放，而 active 不受空闲超时影响
        let active_ptr_before_idle = Arc::as_ptr(
            &builtin
                .managed_index_tts(1.0, &AtomicBool::new(false))
                .unwrap()
                .worker,
        );
        let idle_gpt = Arc::new(Mutex::new(gpt::GptSovitsWorker::from_child_for_test(
            spawn_dummy_child(),
            temp.path().join("idle-tested-gpt"),
            gpt::GptSovitsVariant::V2ProPlus,
            gpt::Backend::Cpu,
        )));
        builtin
            .managed_gpt
            .lock()
            .unwrap()
            .push(Arc::downgrade(&idle_gpt));
        builtin.clone_setup.lock().unwrap().tested = Some(TestedClone {
            receipt: "rcpt-idle".into(),
            engine: runtime::Engine::GptSovits,
            generation: None,
            tts_selection: tts_selection(&builtin.settings()),
        });
        builtin.set_tested_warm_clone(
            WarmCloneWorker::Gpt {
                variant: gpt::GptSovitsVariant::V2ProPlus,
                worker: idle_gpt,
            },
            runtime::Engine::GptSovits,
            None,
        );
        let armed_at = builtin
            .warm_clone
            .lock()
            .unwrap()
            .tested
            .as_ref()
            .unwrap()
            .armed_at;
        builtin
            .reap_expired_warm_clone(armed_at + TESTED_WARM_IDLE_TIMEOUT - Duration::from_secs(1));
        assert!(
            builtin.managed_gpt_alive(),
            "未达空闲上限前不得提前杀掉待启用进程"
        );
        builtin.reap_expired_warm_clone(armed_at + TESTED_WARM_IDLE_TIMEOUT);
        assert!(
            !builtin.managed_gpt_alive(),
            "达到 TESTED_WARM_IDLE_TIMEOUT 后必须释放未启用的试听子进程"
        );
        assert_eq!(
            Arc::as_ptr(
                &builtin
                    .managed_index_tts(1.0, &AtomicBool::new(false))
                    .unwrap()
                    .worker
            ),
            active_ptr_before_idle,
            "正在服务对话的 active 进程不受试听空闲超时影响"
        );

        // 4) 参考音 generation 变化释放：上传新参考录音后立即释放试听待启用子进程，旧回执启用报“参考音色已更换”
        builtin.stop();
        moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
            s.builtin_local.managed_indextts = false;
            Ok(())
        })
        .unwrap();
        let gen_worker = spawn_index("gen-change-index");
        *builtin.managed_index.lock().unwrap() = Arc::downgrade(&gen_worker);
        builtin.clone_setup.lock().unwrap().tested = Some(TestedClone {
            receipt: "rcpt-gen".into(),
            engine: runtime::Engine::IndexTts,
            generation: None,
            tts_selection: tts_selection(&builtin.settings()),
        });
        builtin.set_tested_warm_clone(
            WarmCloneWorker::Index(gen_worker),
            runtime::Engine::IndexTts,
            None,
        );
        assert!(builtin.managed_index_alive());

        let samples: Vec<i16> = (0..24_000 * 5)
            .map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16)
            .collect();
        let wav = moss_voice_providers::wav::encode_wav(&samples, 24_000);
        let b64 = moss_voice::models::audio_data_url(&wav, "audio/wav");
        builtin
            .local_tts_clone_manage(&json!({
                "action": "upload",
                "audio_base64": b64,
                "file_name": "new_ref.wav",
                "transcript": "这是新上传的参考录音原话。"
            }))
            .unwrap();
        assert!(
            !builtin.managed_index_alive(),
            "上传新参考录音改变 generation 后必须立即释放旧试听保活进程"
        );
        let gen_err = builtin
            .managed_clone_action(CloneAction::Enable {
                receipt: "rcpt-gen".into(),
            })
            .unwrap_err();
        assert!(
            gen_err.message.contains("参考音色已更换"),
            "{}",
            gen_err.message
        );

        builtin.shutdown();
    }

    #[test]
    fn managed_index_worker_switches_to_short_steady_timeout_after_first_successful_synthesis() {
        let temp = tempfile::tempdir().unwrap();
        let builtin = init_chat_ready_builtin(temp.path());
        let (port, mock_srv) = spawn_mock_wav_server(1);
        let worker = Arc::new(Mutex::new(
            runtime::IndexWorker::from_child_for_test(
                spawn_dummy_child(),
                temp.path().join("timeout-switch-index"),
            )
            .with_port_for_test(port),
        ));
        *builtin.managed_index.lock().unwrap() = Arc::downgrade(&worker);

        {
            let w = worker.lock().unwrap();
            assert!(!w.has_synthesized());
            assert!(w.audio_timeout() >= Duration::from_secs(60));
        }

        let tts = builtin
            .managed_index_tts(1.0, &AtomicBool::new(false))
            .unwrap();
        let pcm = crate::block_on(tts.synthesize("首句合成成功后切换短超时")).unwrap();
        assert!(!pcm.samples.is_empty());
        mock_srv.join().unwrap();

        {
            let w = worker.lock().unwrap();
            assert!(w.has_synthesized());
            assert_eq!(w.audio_timeout(), runtime::STEADY_AUDIO_TIMEOUT);
        }
        let next_provider = tts.provider().unwrap();
        drop(next_provider);
        drop(tts);
        drop(worker);
        builtin.shutdown();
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
