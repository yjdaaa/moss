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

/// 受管本机声音克隆向导、保活槽位与后台延迟加载状态（锁序恒为 `managed_clone_runtime -> warm_clone`）。
pub(super) struct ManagedCloneState {
    clone_setup: Mutex<CloneSetup>,
    clone_idle: std::sync::Condvar,
    pub(super) clone_shutting_down: std::sync::atomic::AtomicBool,
    managed_index: Mutex<std::sync::Weak<Mutex<moss_voice::managed_clone::IndexWorker>>>,
    managed_gpt:
        Mutex<Vec<std::sync::Weak<Mutex<moss_voice::managed_gpt_sovits::GptSovitsWorker>>>>,
    /// 分别保活当前对话正在使用（active）与试听待启用/停服已启用待启动（tested）的受管声音克隆子进程。
    warm_clone: Mutex<WarmCloneSlots>,
    /// 内置语音服务当前会话的受管克隆延迟加载运行态（Loading / Ready / Failed，停服清空）。
    managed_clone_runtime: Mutex<Option<Arc<ManagedCloneRuntime>>>,
    /// 在途的受管克隆后台加载线程计数，供退出时等待取消后的线程完成子进程回收。
    clone_bg_loads: (Mutex<usize>, std::sync::Condvar),
    #[cfg(test)]
    test_clone_spawner: Mutex<Option<TestCloneWorkerSpawner>>,
}

impl ManagedCloneState {
    pub(super) fn has_alive_warm_clone_other_than(
        &self,
        requested: Option<runtime::Engine>,
    ) -> bool {
        let Ok(slots) = self.warm_clone.lock() else {
            return false;
        };
        let is_other_alive = |w: &WarmCloneWorker| {
            w.is_alive() && requested.is_none_or(|engine| !w.matches_engine(engine))
        };
        slots.active.as_ref().is_some_and(is_other_alive)
            || slots
                .tested
                .as_ref()
                .is_some_and(|t| is_other_alive(&t.worker))
    }

    pub(super) fn new() -> Self {
        Self {
            clone_setup: Mutex::default(),
            clone_idle: std::sync::Condvar::new(),
            clone_shutting_down: std::sync::atomic::AtomicBool::new(false),
            managed_index: Mutex::default(),
            managed_gpt: Mutex::default(),
            warm_clone: Mutex::default(),
            managed_clone_runtime: Mutex::new(None),
            clone_bg_loads: (Mutex::new(0), std::sync::Condvar::new()),
            #[cfg(test)]
            test_clone_spawner: Mutex::new(None),
        }
    }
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

    fn same_instance(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Index(a), Self::Index(b)) => Arc::ptr_eq(a, b),
            (Self::Gpt { worker: a, .. }, Self::Gpt { worker: b, .. }) => Arc::ptr_eq(a, b),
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

mod actions;
mod bg_load;
mod prepare;
mod sanitize;
mod service_tts;
mod tts;
mod warm_slots;

use sanitize::*;
use tts::*;

#[cfg(test)]
pub(super) struct TestSpawnedCloneWorker {
    pub(super) worker: WarmCloneWorker,
    pub(super) device: &'static str,
    pub(super) fell_back_from_cuda: bool,
    pub(super) cuda_fallback_reason: Option<String>,
}

#[cfg(test)]
pub(super) type TestCloneWorkerSpawner = Arc<
    dyn Fn(runtime::Engine, &AtomicBool) -> Result<TestSpawnedCloneWorker, String> + Send + Sync,
>;

#[derive(Clone)]
enum ManagedClonePhase {
    Loading,
    Ready(Arc<dyn Tts>),
    Failed(String),
    Cancelled,
}

pub(super) struct ManagedCloneRuntime {
    engine: runtime::Engine,
    label: &'static str,
    started_at: Instant,
    finished_elapsed_secs: std::sync::atomic::AtomicU64,
    cancel: Arc<AtomicBool>,
    phase_tx: tokio::sync::watch::Sender<ManagedClonePhase>,
    phase_rx: tokio::sync::watch::Receiver<ManagedClonePhase>,
}

impl ManagedCloneRuntime {
    fn new_loading(engine: runtime::Engine, label: &'static str) -> Arc<Self> {
        let (phase_tx, phase_rx) = tokio::sync::watch::channel(ManagedClonePhase::Loading);
        Arc::new(Self {
            engine,
            label,
            started_at: Instant::now(),
            finished_elapsed_secs: std::sync::atomic::AtomicU64::new(0),
            cancel: Arc::new(AtomicBool::new(false)),
            phase_tx,
            phase_rx,
        })
    }

    fn new_ready(engine: runtime::Engine, label: &'static str, tts: Arc<dyn Tts>) -> Arc<Self> {
        let (phase_tx, phase_rx) = tokio::sync::watch::channel(ManagedClonePhase::Ready(tts));
        Arc::new(Self {
            engine,
            label,
            started_at: Instant::now(),
            finished_elapsed_secs: std::sync::atomic::AtomicU64::new(0),
            cancel: Arc::new(AtomicBool::new(false)),
            phase_tx,
            phase_rx,
        })
    }

    pub(super) fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        self.phase_tx.send_if_modified(|phase| {
            if matches!(phase, ManagedClonePhase::Loading) {
                *phase = ManagedClonePhase::Cancelled;
                true
            } else {
                false
            }
        });
    }

    fn mark_ready(&self, tts: Arc<dyn Tts>, elapsed: Duration) -> bool {
        self.finished_elapsed_secs
            .store(elapsed.as_secs(), Ordering::Release);
        self.phase_tx.send_if_modified(|phase| {
            if matches!(phase, ManagedClonePhase::Loading) {
                *phase = ManagedClonePhase::Ready(tts);
                true
            } else {
                false
            }
        })
    }

    fn mark_failed(&self, error: String, elapsed: Duration) -> bool {
        self.finished_elapsed_secs
            .store(elapsed.as_secs(), Ordering::Release);
        self.phase_tx.send_if_modified(|phase| {
            if matches!(phase, ManagedClonePhase::Loading) {
                *phase = ManagedClonePhase::Failed(error);
                true
            } else {
                false
            }
        })
    }

    pub(super) fn status_snapshot(&self) -> Option<(&'static str, u64, Option<String>)> {
        match &*self.phase_rx.borrow() {
            ManagedClonePhase::Loading => {
                Some(("loading", self.started_at.elapsed().as_secs(), None))
            }
            ManagedClonePhase::Ready(_) => Some((
                "ready",
                self.finished_elapsed_secs.load(Ordering::Acquire),
                None,
            )),
            ManagedClonePhase::Failed(error) => Some((
                "failed",
                self.finished_elapsed_secs.load(Ordering::Acquire),
                Some(error.clone()),
            )),
            ManagedClonePhase::Cancelled => None,
        }
    }
}

pub(super) enum PendingManagedCloneLoad {
    AlreadyReady(Arc<ManagedCloneRuntime>),
    SpawnInBackground {
        runtime: Arc<ManagedCloneRuntime>,
        speed: f32,
    },
}

struct SpawnedCloneWorker {
    worker: WarmCloneWorker,
    device: &'static str,
    fell_back_from_cuda: bool,
    cuda_fallback_reason: Option<String>,
}

pub(super) async fn wait_cancelled(cancelled: &(dyn Fn() -> bool + Sync)) {
    let mut tick = tokio::time::interval(Duration::from_millis(150));
    while !cancelled() {
        tick.tick().await;
    }
}

#[cfg(test)]
mod tests;
