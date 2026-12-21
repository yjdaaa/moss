//! 对话装配：本地模型挂载、本地合成兜底与识别/大模型/合成提供方构建。

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RunningLocalSpec {
    vad: Option<(&'static str, std::path::PathBuf)>,
    /// 命令词检测模型目录（随本地判停运行，n101）
    kws: Option<(&'static str, std::path::PathBuf)>,
    pub(super) asr: Option<(&'static str, std::path::PathBuf, bool, Vec<String>)>,
    pub(super) tts: Option<(
        &'static str,
        std::path::PathBuf,
        moss_voice_providers::local::TtsInfo,
    )>,
}

impl RunningLocalSpec {
    /// 辅助程序里真正加载成功的本地模型（类别 → 模型编号），供完整过程记录写服务启动情况（n110）。
    pub(super) fn loaded_ids(&self) -> Vec<(ModelKind, &'static str)> {
        [
            (ModelKind::Vad, self.vad.as_ref().map(|v| v.0)),
            (ModelKind::Kws, self.kws.as_ref().map(|v| v.0)),
            (ModelKind::Asr, self.asr.as_ref().map(|v| v.0)),
            (ModelKind::Tts, self.tts.as_ref().map(|v| v.0)),
        ]
        .into_iter()
        .filter_map(|(kind, id)| id.map(|id| (kind, id)))
        .collect()
    }
}

/// 本次启动用到的本地模型。
#[derive(Default)]
pub(super) struct LocalParts {
    pub(super) asr: Option<LocalAsr>,
    /// 选用流式识别模型时：边说边识别（整段识别 `asr` 作为它失败时的退路）
    pub(super) streaming_asr: Option<Arc<dyn StreamingAsr>>,
    pub(super) tts: Option<Arc<dyn Tts>>,
    /// 选用 `speech.cpp`（Qwen3-TTS）时的长驻子进程句柄。
    pub(super) speech_worker: Option<SpeechCppWorker>,
    /// 选用 `audio.cpp`（Qwen3-TTS 声音克隆）时的长驻子进程句柄（n131）。
    pub(super) audiocpp_worker: Option<AudioCppWorker>,
    /// 主用云端 TTS 时，若本机已安装本地合成模型，挂作失败时的按需自动降级兜底。
    pub(super) fallback_tts: Option<Arc<dyn Tts>>,
    /// 用于在停止服务与删除模型时隔离并回收本地兜底子进程的句柄。
    pub(super) fallback_tts_handle: Option<Arc<LazyLocalFallbackTts>>,
    pub(super) vad: Option<Arc<dyn VadFactory>>,
    pub(super) vad_active: Option<&'static str>,
    pub(super) kws_active: Option<&'static str>,
    pub(super) tts_promoted_fallback: bool,
    pub(super) pending_clone_load: Option<super::managed_clone::PendingManagedCloneLoad>,
}

/// n229 P1 热替换 TTS 构造结果。
pub(super) enum HotSwapTtsBuild {
    Ready {
        bundle: moss_voice_server::TtsBundle,
        next_speech_worker: Option<SpeechCppWorker>,
        reused_speech_worker: bool,
        next_audiocpp_worker: Option<AudioCppWorker>,
        reused_audiocpp_worker: bool,
        next_fallback_tts: Option<Arc<LazyLocalFallbackTts>>,
    },
    FallbackToRestart,
}

#[derive(Default)]
pub(super) struct ChainTestLocalGuard {
    _helper: Option<LocalHelper>,
    speech_worker: Option<SpeechCppWorker>,
    audiocpp_worker: Option<AudioCppWorker>,
    fallback_tts: Option<Arc<LazyLocalFallbackTts>>,
}

impl Drop for ChainTestLocalGuard {
    fn drop(&mut self) {
        if let Some(fb) = self.fallback_tts.take() {
            fb.terminate_all();
        }
        if let Some(worker) = self.speech_worker.take() {
            worker.terminate();
        }
        if let Some(worker) = self.audiocpp_worker.take() {
            worker.terminate();
        }
        if let Some(helper) = self._helper.take() {
            helper.terminate();
        }
    }
}

pub(super) fn resolve_model_entry_file(
    dir_or_file: &std::path::Path,
    spec: &moss_voice::local_models::ModelSpec,
) -> std::path::PathBuf {
    match spec.archive {
        moss_voice::local_models::Archive::File => dir_or_file.to_path_buf(),
        moss_voice::local_models::Archive::Directory { .. }
        | moss_voice::local_models::Archive::TarBz2 { .. }
        | moss_voice::local_models::Archive::TarGz { .. }
            if !spec.path.is_empty() =>
        {
            dir_or_file.join(moss_voice::local_models::installed_rel_path(spec.path))
        }
        _ => dir_or_file.to_path_buf(),
    }
}

pub(super) fn helper_asr_engine(engine: Engine) -> AsrEngine {
    match engine {
        Engine::StreamingTransducer => AsrEngine::StreamingTransducer,
        Engine::StreamingParaformer => AsrEngine::StreamingParaformer,
        Engine::Qwen3Asr => AsrEngine::Qwen3Asr,
        Engine::FireRedAsr2Ctc => AsrEngine::FireRedAsr2Ctc,
        _ => AsrEngine::SenseVoice,
    }
}

pub(super) fn helper_tts_engine(engine: Engine) -> Option<TtsEngine> {
    match engine {
        Engine::Kokoro => Some(TtsEngine::Kokoro),
        Engine::Matcha => Some(TtsEngine::Matcha),
        Engine::ZipVoice => Some(TtsEngine::ZipVoice),
        Engine::Vits => Some(TtsEngine::Vits),
        _ => None,
    }
}

#[derive(Clone)]
pub(super) enum FallbackTtsBackend {
    Helper(TtsEngine),
    SpeechCpp {
        model_file: std::path::PathBuf,
    },
    AudioCpp {
        model_file: std::path::PathBuf,
    },
    #[cfg(test)]
    Mock(Arc<dyn Tts>),
}

impl std::fmt::Debug for FallbackTtsBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Helper(engine) => f.debug_tuple("Helper").field(engine).finish(),
            Self::SpeechCpp { model_file } => f
                .debug_struct("SpeechCpp")
                .field("model_file", model_file)
                .finish(),
            Self::AudioCpp { model_file } => f
                .debug_struct("AudioCpp")
                .field("model_file", model_file)
                .finish(),
            #[cfg(test)]
            Self::Mock(_) => f.write_str("Mock(..)"),
        }
    }
}

impl PartialEq for FallbackTtsBackend {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Helper(a), Self::Helper(b)) => a == b,
            (Self::SpeechCpp { model_file: a }, Self::SpeechCpp { model_file: b }) => a == b,
            (Self::AudioCpp { model_file: a }, Self::AudioCpp { model_file: b }) => a == b,
            #[cfg(test)]
            (Self::Mock(a), Self::Mock(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

#[derive(Clone)]
pub(super) struct LocalFallbackCandidate {
    pub(super) id: &'static str,
    pub(super) dir: std::path::PathBuf,
    pub(super) backend: FallbackTtsBackend,
    pub(super) preferred_speaker: i32,
    pub(super) default_speaker: i32,
}

/// n147 计算本地兜底合成语速：跟随当前主合成语速设置（Colab / 云端主合成 / 本地主合成），避免降级后语速突变。
pub(super) fn effective_fallback_tts_speed(
    models: &moss_voice::settings::BuiltinModels,
    local: &BuiltinLocal,
    colab: Option<&moss_voice::colab::BuiltinColab>,
) -> f32 {
    let raw = if let Some(c) = colab {
        c.tts_speed
    } else if !local.tts
        && let Some(cloud) = &models.tts
    {
        cloud.speed
    } else {
        local.tts_speed
    };
    if raw.is_finite() {
        raw.clamp(0.5, 2.0)
    } else {
        1.0
    }
}

/// 按当前合成设置筛选本地降级候选：
/// - 始终按「轻量 Helper（复用已运行 helper，几乎不增内存）→ SpeechCpp → AudioCpp（3.8 GB 重型克隆兜底垫底）」排序，
///   同档内保持 `ordered_local_tts_candidates` 原序；
/// - 主合成本身就是本地模型时，排除该主模型自身。
pub(super) fn fallback_candidates_for_settings(
    local: &BuiltinLocal,
    colab_tts_override: bool,
    path_if_installed: impl FnMut(&str) -> Option<std::path::PathBuf>,
) -> Vec<LocalFallbackCandidate> {
    let mut cands =
        ordered_local_tts_candidates(&local.tts_model, local.tts_speaker, path_if_installed);
    if local.tts && !colab_tts_override {
        cands.retain(|c| c.id != local.tts_model);
    }
    cands.sort_by_key(|c| match c.backend {
        FallbackTtsBackend::Helper(_) => 0u8,
        FallbackTtsBackend::SpeechCpp { .. } => 1u8,
        FallbackTtsBackend::AudioCpp { .. } => 2u8,
        #[cfg(test)]
        FallbackTtsBackend::Mock(_) => 0u8,
    });
    cands
}

/// 仅当承载 VAD/ASR 的共享 helper 进程仍存活时，允许本地 helper TTS 加载失败降级到备用本地合成；
/// 若加载失败导致 helper 进程已退出，必须中止启动以防 VAD/ASR 静默失效。
fn allow_helper_tts_fallback_after_load_error(helper_alive: bool, for_chain_test: bool) -> bool {
    !for_chain_test && helper_alive
}

fn fallback_candidate_memory_error(
    id: &str,
    need_bytes: u64,
    available_bytes: Option<u64>,
) -> Option<moss_voice_providers::ProviderError> {
    const GIB: f64 = (1024 * 1024 * 1024) as f64;
    let avail = available_bytes?;
    if avail >= need_bytes {
        return None;
    }
    Some(moss_voice_providers::ProviderError::with_category(
        DiagCategory::Model,
        format!(
            "本机可用内存不足（{:.1} GB / 约需 {:.1} GB），跳过重型兜底合成模型 {id}",
            avail as f64 / GIB,
            need_bytes as f64 / GIB,
        ),
    ))
}

/// 按「用户指定模型优先 → 其余已安装本地 TTS 模型顺延」顺序生成候选列表。
/// 顺延到非用户所选的另一款模型（或音色编号落在 Kokoro 英文音色区 / 超出模型音色范围）时，回退为该候选模型自带的默认中文音色。
pub(super) fn ordered_local_tts_candidates(
    preferred_id: &str,
    preferred_speaker: i32,
    mut path_if_installed: impl FnMut(&str) -> Option<std::path::PathBuf>,
) -> Vec<LocalFallbackCandidate> {
    let mut candidates = Vec::new();
    let to_candidate = |spec: &'static moss_voice::local_models::ModelSpec,
                        dir: std::path::PathBuf,
                        is_preferred_model: bool| {
        let backend = if spec.engine.uses_speech_runtime() {
            FallbackTtsBackend::SpeechCpp {
                model_file: resolve_model_entry_file(&dir, spec),
            }
        } else if spec.engine.uses_audiocpp_runtime() {
            FallbackTtsBackend::AudioCpp {
                model_file: resolve_model_entry_file(&dir, spec),
            }
        } else {
            FallbackTtsBackend::Helper(helper_tts_engine(spec.engine)?)
        };
        let default_speaker = spec.voices.map(|v| v.default).unwrap_or(0);
        let out_of_spec_range = spec
            .voices
            .is_some_and(|v| preferred_speaker < 0 || preferred_speaker > v.max);
        let candidate_speaker = if !is_preferred_model
            || out_of_spec_range
            || (spec.id == "kokoro" && !(45..=52).contains(&preferred_speaker))
            || (spec.id == "kokoro_v11" && !(3..=102).contains(&preferred_speaker))
        {
            default_speaker
        } else {
            preferred_speaker
        };
        Some(LocalFallbackCandidate {
            id: spec.id,
            dir,
            backend,
            preferred_speaker: candidate_speaker,
            default_speaker,
        })
    };
    if let Some(spec) = moss_voice::local_models::spec_of(preferred_id, ModelKind::Tts)
        && let Some(dir) = path_if_installed(spec.id)
        && let Some(cand) = to_candidate(spec, dir, true)
    {
        candidates.push(cand);
    }
    for spec in moss_voice::local_models::CATALOG
        .iter()
        .filter(|spec| spec.kind == ModelKind::Tts)
    {
        if candidates.iter().any(|c| c.id == spec.id) {
            continue;
        }
        if let Some(dir) = path_if_installed(spec.id)
            && let Some(cand) = to_candidate(spec, dir, false)
        {
            candidates.push(cand);
        }
    }
    candidates
}

enum LoadedFallbackTts {
    Helper {
        tts: LocalTts,
        owns_helper: bool,
    },
    SpeechCpp {
        worker: SpeechCppWorker,
        voice: String,
        /// Qwen3-TTS 1.7B 按语速选的说话指令（其他为空，n126）
        instructions: String,
    },
    AudioCpp {
        worker: AudioCppWorker,
        resolve_ref: moss_voice_providers::audio_cpp::VoiceRefResolver,
    },
    #[cfg(test)]
    Mock(Arc<dyn Tts>),
}

impl Drop for LoadedFallbackTts {
    fn drop(&mut self) {
        match self {
            Self::Helper { tts, owns_helper } => {
                if *owns_helper {
                    tts.helper.terminate();
                }
            }
            Self::SpeechCpp { worker, .. } => {
                worker.terminate();
            }
            Self::AudioCpp { worker, .. } => {
                worker.terminate();
            }
            #[cfg(test)]
            Self::Mock(_) => {}
        }
    }
}

impl LoadedFallbackTts {
    fn is_alive(&self) -> bool {
        match self {
            Self::Helper { tts, .. } => tts.helper.is_alive(),
            Self::SpeechCpp { worker, .. } => worker.is_alive(),
            Self::AudioCpp { worker, .. } => worker.is_alive(),
            #[cfg(test)]
            Self::Mock(_) => true,
        }
    }

    fn into_reusable_helper(mut self) -> Option<(LocalHelper, bool)> {
        match &mut self {
            Self::Helper { tts, owns_helper } if tts.helper.is_alive() => {
                let owns = std::mem::replace(owns_helper, false);
                Some((tts.helper.clone(), owns))
            }
            _ => None,
        }
    }

    fn to_arc_tts(&self) -> Arc<dyn Tts> {
        match self {
            Self::Helper { tts, .. } => Arc::new(LocalTts {
                helper: tts.helper.clone(),
                speaker: tts.speaker,
                speed: tts.speed,
            }),
            Self::SpeechCpp {
                worker,
                voice,
                instructions,
            } => Arc::new(SpeechCppTts {
                worker: worker.clone(),
                voice: voice.clone(),
                instructions: instructions.clone(),
            }),
            Self::AudioCpp {
                worker,
                resolve_ref,
            } => Arc::new(AudioCppTts {
                worker: worker.clone(),
                resolve_ref: resolve_ref.clone(),
            }),
            #[cfg(test)]
            Self::Mock(tts) => tts.clone(),
        }
    }
}

struct OwnedHelperCache(Option<(LocalHelper, bool)>);

impl Drop for OwnedHelperCache {
    fn drop(&mut self) {
        if let Some((helper, true)) = self.0.take() {
            helper.terminate();
        }
    }
}

#[derive(Default)]
struct FallbackRuntimeState {
    loaded: Option<(usize, LoadedFallbackTts)>,
    /// 当前持 `init_lock` 正在初始化加载的候选模型 ID（供删除无关模型时免等 `init_lock`）。
    initializing: Option<&'static str>,
    /// 刚从 `loaded` 取出、尚未释放底层 helper 句柄的旧候选模型 ID。
    reclaiming: Option<&'static str>,
    /// n147 固定兜底模型游标：优先用户选中的本地模型（0）；仅在整句失败顺延并成功后固定为新索引，不再跳回前面坏掉的模型。
    pinned_index: usize,
    deleting: std::collections::HashSet<String>,
    cancelled: bool,
}

#[derive(Default)]
pub(super) struct FallbackTtsDeleteGuard {
    state: Option<Arc<Mutex<FallbackRuntimeState>>>,
    id: String,
}

impl Drop for FallbackTtsDeleteGuard {
    fn drop(&mut self) {
        if let Some(state) = self.state.take()
            && let Ok(mut guard) = state.lock()
        {
            guard.deleting.remove(&self.id);
        }
    }
}

/// 云端 TTS 失败且当句尚未产出音频时，按需加载本机已安装的本地 TTS（优先用户选定模型，坏了自动顺延本机其他已安装模型）。
pub(super) struct LazyLocalFallbackTts {
    helper_exe: Option<std::path::PathBuf>,
    speech_exe: Option<std::path::PathBuf>,
    audiocpp_exe: Option<std::path::PathBuf>,
    audiocpp_voice_dir: std::path::PathBuf,
    audiocpp_backend: &'static str,
    audiocpp_resolve_ref: moss_voice_providers::audio_cpp::VoiceRefResolver,
    candidates: Vec<LocalFallbackCandidate>,
    speed: f32,
    shared_helper: Option<LocalHelper>,
    init_lock: Arc<Mutex<()>>,
    state: Arc<Mutex<FallbackRuntimeState>>,
}

impl LazyLocalFallbackTts {
    pub(super) fn terminate_all(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.cancelled = true;
            guard.loaded = None;
        }
    }

    /// 检查该惰性兜底合成句柄当前是否已加载或正在拉起/回收重型 GPU 推理进程（`speech.cpp` / `audio.cpp`），
    /// 供热替换新重型 GPU 合成前做 8 GB 显存互斥保护。
    pub(super) fn has_loaded_heavy_gpu_worker(&self) -> bool {
        let Ok(guard) = self.state.lock() else {
            return false;
        };
        let loaded_heavy = guard
            .loaded
            .as_ref()
            .is_some_and(|(_, loaded)| match loaded {
                LoadedFallbackTts::SpeechCpp { worker, .. } => worker.is_alive(),
                LoadedFallbackTts::AudioCpp { worker, .. } => worker.is_alive(),
                _ => false,
            });
        let inflight_heavy = [guard.initializing, guard.reclaiming]
            .into_iter()
            .flatten()
            .any(|id| {
                moss_voice::local_models::spec(id).is_some_and(|spec| {
                    spec.engine.uses_speech_runtime() || spec.engine.uses_audiocpp_runtime()
                })
            });
        loaded_heavy || inflight_heavy
    }

    pub(super) fn invalidate_audiocpp(&self) {
        if let Ok(mut guard) = self.state.lock()
            && guard
                .loaded
                .as_ref()
                .is_some_and(|(_, entry)| matches!(entry, LoadedFallbackTts::AudioCpp { .. }))
        {
            guard.loaded = None;
        }
    }

    #[cfg(test)]
    pub(super) fn for_test_loaded(
        id: &'static str,
        dir: std::path::PathBuf,
        other_id: &'static str,
        other_dir: std::path::PathBuf,
        helper: LocalHelper,
    ) -> Arc<Self> {
        let state = FallbackRuntimeState {
            loaded: Some((
                0,
                LoadedFallbackTts::Helper {
                    tts: LocalTts {
                        helper,
                        speaker: 0,
                        speed: 1.0,
                    },
                    owns_helper: true,
                },
            )),
            initializing: None,
            reclaiming: None,
            pinned_index: 0,
            deleting: Default::default(),
            cancelled: false,
        };
        Arc::new(Self {
            helper_exe: None,
            speech_exe: None,
            audiocpp_exe: None,
            audiocpp_voice_dir: std::path::PathBuf::new(),
            audiocpp_backend: "cpu",
            audiocpp_resolve_ref: Arc::new(|| {
                Err(moss_voice_providers::ProviderError::new("test"))
            }),
            candidates: vec![
                LocalFallbackCandidate {
                    id,
                    dir,
                    backend: FallbackTtsBackend::Helper(TtsEngine::ZipVoice),
                    preferred_speaker: 0,
                    default_speaker: 0,
                },
                LocalFallbackCandidate {
                    id: other_id,
                    dir: other_dir,
                    backend: FallbackTtsBackend::Helper(TtsEngine::Kokoro),
                    preferred_speaker: 50,
                    default_speaker: 50,
                },
            ],
            speed: 1.0,
            shared_helper: None,
            init_lock: Arc::new(Mutex::new(())),
            state: Arc::new(Mutex::new(state)),
        })
    }

    #[cfg(test)]
    pub(super) fn for_test_mocks(
        items: Vec<(&'static str, Arc<dyn Tts>)>,
        speed: f32,
    ) -> Arc<Self> {
        let candidates = items
            .into_iter()
            .map(|(id, tts)| LocalFallbackCandidate {
                id,
                dir: std::path::PathBuf::new(),
                backend: FallbackTtsBackend::Mock(tts),
                preferred_speaker: 0,
                default_speaker: 0,
            })
            .collect();
        Arc::new(Self {
            helper_exe: None,
            speech_exe: None,
            audiocpp_exe: None,
            audiocpp_voice_dir: std::path::PathBuf::new(),
            audiocpp_backend: "cpu",
            audiocpp_resolve_ref: Arc::new(|| {
                Err(moss_voice_providers::ProviderError::new("test"))
            }),
            candidates,
            speed: speed.clamp(0.5, 2.0),
            shared_helper: None,
            init_lock: Arc::new(Mutex::new(())),
            state: Arc::new(Mutex::new(FallbackRuntimeState::default())),
        })
    }

    pub(super) fn active_model_id(&self) -> Option<&'static str> {
        let guard = self.state.lock().ok()?;
        if let Some((idx, _)) = guard.loaded.as_ref()
            && let Some(cand) = self.candidates.get(*idx)
        {
            return Some(cand.id);
        }
        self.candidates
            .get(guard.pinned_index)
            .or_else(|| self.candidates.first())
            .map(|c| c.id)
    }

    pub(super) fn configured_speed(&self) -> f32 {
        self.speed.clamp(0.5, 2.0)
    }

    fn current_start_index(&self) -> usize {
        self.state
            .lock()
            .map(|g| g.pinned_index.min(self.candidates.len().saturating_sub(1)))
            .unwrap_or(0)
    }

    fn pin_index(&self, idx: usize) {
        if let Ok(mut guard) = self.state.lock()
            && idx < self.candidates.len()
        {
            guard.pinned_index = idx;
        }
    }

    /// n150 固定位置及其后续候选均不可用时重置回 0（用户所选本地模型优先）并释放失效实例。
    fn reset_pin(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.pinned_index = 0;
            guard.loaded = None;
        }
    }

    #[cfg(test)]
    pub(super) fn is_deleting(&self, id: &str) -> bool {
        self.state
            .lock()
            .map(|g| g.deleting.contains(id))
            .unwrap_or(false)
    }

    async fn get_or_init_in_range(
        &self,
        start_index: usize,
        end_exclusive: usize,
    ) -> Result<(usize, Arc<dyn Tts>), moss_voice_providers::ProviderError> {
        let end = end_exclusive.min(self.candidates.len());
        if start_index >= end {
            return Err(moss_voice_providers::ProviderError::new(
                "没有可用的本地降级语音合成模型",
            ));
        }
        if let Ok(mut guard) = self.state.lock()
            && let Some((idx, existing)) = guard.loaded.as_ref()
            && *idx >= start_index
            && *idx < end
            && existing.is_alive()
            && !guard.deleting.contains(self.candidates[*idx].id)
        {
            let audiocpp_unready = matches!(
                self.candidates[*idx].backend,
                FallbackTtsBackend::AudioCpp { .. }
            ) && (self.audiocpp_resolve_ref)().is_err();
            if audiocpp_unready {
                guard.loaded = None;
            } else {
                return Ok((*idx, existing.to_arc_tts()));
            }
        }
        let helper_exe = self.helper_exe.clone();
        let speech_exe = self.speech_exe.clone();
        let audiocpp_exe = self.audiocpp_exe.clone();
        let audiocpp_voice_dir = self.audiocpp_voice_dir.clone();
        let audiocpp_backend = self.audiocpp_backend;
        let audiocpp_resolve_ref = self.audiocpp_resolve_ref.clone();
        let candidates = self.candidates.clone();
        let speed = self.speed.clamp(0.5, 2.0);
        let shared_helper = self.shared_helper.clone();
        let init_lock = self.init_lock.clone();
        let state_slot = self.state.clone();

        tokio::task::spawn_blocking(move || {
            let _init_guard = init_lock
                .lock()
                .map_err(|_| moss_voice_providers::ProviderError::new("本地降级合成锁失败"))?;
            struct ReclaimGuard<'a>(&'a Mutex<FallbackRuntimeState>);
            impl Drop for ReclaimGuard<'_> {
                fn drop(&mut self) {
                    if let Ok(mut g) = self.0.lock() {
                        g.reclaiming = None;
                    }
                }
            }
            struct InitCandGuard<'a> {
                slot: &'a Mutex<FallbackRuntimeState>,
                active: bool,
            }
            impl Drop for InitCandGuard<'_> {
                fn drop(&mut self) {
                    if self.active
                        && let Ok(mut g) = self.slot.lock()
                    {
                        g.initializing = None;
                    }
                }
            }

            let reused = {
                let mut guard = state_slot
                    .lock()
                    .map_err(|_| moss_voice_providers::ProviderError::new("本地降级合成锁失败"))?;
                if guard.cancelled {
                    return Err(moss_voice_providers::ProviderError::new(
                        "本地降级合成已停止",
                    ));
                }
                if let Some((idx, existing)) = guard.loaded.as_ref()
                    && *idx >= start_index
                    && *idx < end
                    && existing.is_alive()
                    && !guard.deleting.contains(candidates[*idx].id)
                {
                    let audiocpp_unready = matches!(
                        candidates[*idx].backend,
                        FallbackTtsBackend::AudioCpp { .. }
                    ) && (audiocpp_resolve_ref)().is_err();
                    if audiocpp_unready {
                        guard.loaded = None;
                    } else {
                        return Ok((*idx, existing.to_arc_tts()));
                    }
                }
                let taken = guard.loaded.take();
                guard.reclaiming = taken
                    .as_ref()
                    .and_then(|(old_idx, _)| candidates.get(*old_idx).map(|c| c.id));
                taken
                    .and_then(|(_, existing)| existing.into_reusable_helper())
                    .or_else(|| shared_helper.filter(|h| h.is_alive()).map(|h| (h, false)))
            };
            // 先声明 _reclaim_guard，使 helper_cache 先析构释放文件句柄后再清空 reclaiming。
            let _reclaim_guard = ReclaimGuard(&state_slot);
            let mut helper_cache = OwnedHelperCache(reused);
            let mut last_err =
                moss_voice_providers::ProviderError::new("没有可用的本地降级语音合成模型");
            // 两趟扫描：首趟在可用内存吃紧时跳过重型 SpeechCpp/AudioCpp 候选并暂存到 deferred_tight，
            // 优先尝试更轻的兜底模型；仅当首趟全部候选均未成功（如仅装了重型模型或轻模型损坏）时，
            // 第二趟再放行重型候选，避免把“加载慢”变成“彻底失声”。
            let mut deferred_tight: Vec<usize> = Vec::new();
            for pass in 0..2 {
                let enforce_mem_gate = pass == 0;
                let pass_indices: Vec<usize> = if pass == 0 {
                    (start_index..end).collect()
                } else {
                    if deferred_tight.is_empty() {
                        break;
                    }
                    std::mem::take(&mut deferred_tight)
                };
                for idx in pass_indices {
                    let cand = &candidates[idx];
                    {
                        let mut guard = state_slot.lock().map_err(|_| {
                            moss_voice_providers::ProviderError::new("本地降级合成锁失败")
                        })?;
                        if guard.cancelled || guard.deleting.contains(cand.id) {
                            continue;
                        }
                        guard.initializing = Some(cand.id);
                    }
                    let mut cand_init_guard = InitCandGuard {
                        slot: &state_slot,
                        active: true,
                    };
                    let blocked = || {
                        state_slot
                            .lock()
                            .map(|g| g.cancelled || g.deleting.contains(cand.id))
                            .unwrap_or(true)
                    };
                    let loaded_entry = match &cand.backend {
                        FallbackTtsBackend::SpeechCpp { model_file } => {
                            let Some(exe) = speech_exe.as_deref() else {
                                continue;
                            };
                            let need =
                                moss_voice_providers::speech_cpp::estimated_speech_need_bytes(
                                    model_file,
                                );
                            if enforce_mem_gate
                                && let Some(err) = fallback_candidate_memory_error(
                                    cand.id,
                                    need,
                                    moss_voice::managed_clone::available_memory_bytes(),
                                )
                            {
                                last_err = err;
                                deferred_tight.push(idx);
                                continue;
                            }
                            match SpeechCppWorker::spawn_as_cancellable(
                                exe,
                                model_file,
                                "本地兜底 Qwen3-TTS",
                                &blocked,
                            ) {
                                Ok(worker) => {
                                    let voice = moss_voice::tts_voices::qwen3_tts_voice_slug(
                                        cand.preferred_speaker,
                                    )
                                    .to_owned();
                                    let instructions =
                                        moss_voice::local_models::spec_of(cand.id, ModelKind::Tts)
                                            .map(|spec| {
                                                moss_voice::tts_voices::speech_tts_instructions(
                                                    spec, speed,
                                                )
                                            })
                                            .unwrap_or_default()
                                            .to_owned();
                                    LoadedFallbackTts::SpeechCpp {
                                        worker,
                                        voice,
                                        instructions,
                                    }
                                }
                                Err(err) => {
                                    last_err = err;
                                    continue;
                                }
                            }
                        }
                        FallbackTtsBackend::AudioCpp { model_file } => {
                            let Some(exe) = audiocpp_exe.as_deref() else {
                                continue;
                            };
                            if (audiocpp_resolve_ref)().is_err() {
                                continue;
                            }
                            let need =
                                moss_voice_providers::audio_cpp::estimated_audiocpp_need_bytes(
                                    model_file,
                                );
                            if enforce_mem_gate
                                && let Some(err) = fallback_candidate_memory_error(
                                    cand.id,
                                    need,
                                    moss_voice::managed_clone::available_memory_bytes(),
                                )
                            {
                                last_err = err;
                                deferred_tight.push(idx);
                                continue;
                            }
                            match AudioCppWorker::spawn_as_cancellable(
                                exe,
                                model_file,
                                &audiocpp_voice_dir,
                                audiocpp_backend,
                                "本地兜底克隆合成",
                                &blocked,
                            ) {
                                Ok(worker) => LoadedFallbackTts::AudioCpp {
                                    worker,
                                    resolve_ref: audiocpp_resolve_ref.clone(),
                                },
                                Err(err) => {
                                    last_err = err;
                                    continue;
                                }
                            }
                        }
                        FallbackTtsBackend::Helper(engine) => {
                            let (helper, owns_helper) = match helper_cache.0.take() {
                                Some((h, owns)) if h.is_alive() => (h, owns),
                                old => {
                                    if let Some((h, true)) = old {
                                        h.terminate();
                                    }
                                    let Some(exe) = helper_exe.as_deref() else {
                                        continue;
                                    };
                                    match LocalHelper::spawn(exe) {
                                        Ok(h) => (h, true),
                                        Err(err) => {
                                            last_err = err;
                                            continue;
                                        }
                                    }
                                }
                            };
                            let res = helper.load_tts(&cand.dir, *engine);
                            match res {
                                Ok(info) => {
                                    let speaker = if info.speakers > 1 {
                                        if cand.preferred_speaker >= 0
                                            && (cand.preferred_speaker as u32) < info.speakers
                                        {
                                            cand.preferred_speaker
                                        } else {
                                            cand.default_speaker
                                                .clamp(0, (info.speakers as i32) - 1)
                                        }
                                    } else {
                                        0
                                    };
                                    LoadedFallbackTts::Helper {
                                        tts: LocalTts {
                                            helper,
                                            speaker,
                                            speed,
                                        },
                                        owns_helper,
                                    }
                                }
                                Err(err) => {
                                    if helper.is_alive() {
                                        helper_cache.0 = Some((helper, owns_helper));
                                    } else if owns_helper {
                                        helper.terminate();
                                    }
                                    last_err = err;
                                    continue;
                                }
                            }
                        }
                        #[cfg(test)]
                        FallbackTtsBackend::Mock(mock_tts) => {
                            LoadedFallbackTts::Mock(mock_tts.clone())
                        }
                    };
                    let mut guard = state_slot.lock().map_err(|_| {
                        moss_voice_providers::ProviderError::new("本地降级合成锁失败")
                    })?;
                    cand_init_guard.active = false;
                    guard.initializing = None;
                    if guard.cancelled {
                        return Err(moss_voice_providers::ProviderError::new(
                            "本地降级合成已停止",
                        ));
                    }
                    if guard.deleting.contains(cand.id) {
                        continue;
                    }
                    let tts = loaded_entry.to_arc_tts();
                    guard.loaded = Some((idx, loaded_entry));
                    return Ok((idx, tts));
                }
            }
            Err(last_err)
        })
        .await
        .map_err(|_| moss_voice_providers::ProviderError::new("本地降级合成线程异常退出"))?
    }

    fn invalidate_index(&self, failed_idx: usize) {
        if let Ok(mut guard) = self.state.lock()
            && guard
                .loaded
                .as_ref()
                .is_some_and(|(idx, _)| *idx == failed_idx)
        {
            guard.loaded = None;
        }
    }
}

impl Tts for LazyLocalFallbackTts {
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
    ) -> moss_voice_providers::BoxFuture<
        'a,
        Result<moss_voice_providers::Pcm, moss_voice_providers::ProviderError>,
    > {
        Box::pin(async move {
            let initial_start = self.current_start_index();
            let mut start_idx = initial_start;
            let mut last_err =
                moss_voice_providers::ProviderError::new("没有可用的本地降级语音合成模型");
            while start_idx < self.candidates.len() {
                match self
                    .get_or_init_in_range(start_idx, self.candidates.len())
                    .await
                {
                    Ok((idx, tts)) => match tts.synthesize(text).await {
                        Ok(pcm) => {
                            self.pin_index(idx);
                            return Ok(pcm);
                        }
                        Err(err) => {
                            self.invalidate_index(idx);
                            last_err = err;
                            start_idx = idx + 1;
                        }
                    },
                    Err(err) => {
                        last_err = err;
                        break;
                    }
                }
            }
            // n150 固定位置及其后续候选均不可用时，重置回 0 再试前半段（优先回到用户所选本地模型）
            if initial_start > 0 {
                self.reset_pin();
                let mut wrap_idx = 0;
                while wrap_idx < initial_start {
                    match self.get_or_init_in_range(wrap_idx, initial_start).await {
                        Ok((idx, tts)) => match tts.synthesize(text).await {
                            Ok(pcm) => {
                                self.pin_index(idx);
                                return Ok(pcm);
                            }
                            Err(err) => {
                                self.invalidate_index(idx);
                                last_err = err;
                                wrap_idx = idx + 1;
                            }
                        },
                        Err(err) => {
                            last_err = err;
                            break;
                        }
                    }
                }
            }
            Err(last_err)
        })
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        chunks: tokio::sync::mpsc::UnboundedSender<moss_voice_providers::Pcm>,
    ) -> moss_voice_providers::BoxFuture<'a, Result<(), moss_voice_providers::ProviderError>> {
        Box::pin(async move {
            let initial_start = self.current_start_index();
            let mut start_idx = initial_start;
            let mut last_err =
                moss_voice_providers::ProviderError::new("没有可用的本地降级语音合成模型");
            while start_idx < self.candidates.len() {
                match self
                    .get_or_init_in_range(start_idx, self.candidates.len())
                    .await
                {
                    Ok((idx, tts)) => {
                        let (stage_tx, mut stage_rx) = tokio::sync::mpsc::unbounded_channel();
                        let res = tts.synthesize_stream(text, stage_tx).await;
                        let mut emitted = false;
                        while let Ok(pcm) = stage_rx.try_recv() {
                            emitted = true;
                            let _ = chunks.send(pcm);
                        }
                        match res {
                            Ok(()) => {
                                self.pin_index(idx);
                                return Ok(());
                            }
                            Err(err) if !emitted => {
                                self.invalidate_index(idx);
                                last_err = err;
                                start_idx = idx + 1;
                            }
                            Err(err) => return Err(err),
                        }
                    }
                    Err(err) => {
                        last_err = err;
                        break;
                    }
                }
            }
            // n150 未发出任何音频即全部失败时，重置回 0 再试 0..initial_start
            if initial_start > 0 {
                self.reset_pin();
                let mut wrap_idx = 0;
                while wrap_idx < initial_start {
                    match self.get_or_init_in_range(wrap_idx, initial_start).await {
                        Ok((idx, tts)) => {
                            let (stage_tx, mut stage_rx) = tokio::sync::mpsc::unbounded_channel();
                            let res = tts.synthesize_stream(text, stage_tx).await;
                            let mut emitted = false;
                            while let Ok(pcm) = stage_rx.try_recv() {
                                emitted = true;
                                let _ = chunks.send(pcm);
                            }
                            match res {
                                Ok(()) => {
                                    self.pin_index(idx);
                                    return Ok(());
                                }
                                Err(err) if !emitted => {
                                    self.invalidate_index(idx);
                                    last_err = err;
                                    wrap_idx = idx + 1;
                                }
                                Err(err) => return Err(err),
                            }
                        }
                        Err(err) => {
                            last_err = err;
                            break;
                        }
                    }
                }
            }
            Err(last_err)
        })
    }

    fn model_name(&self) -> Option<String> {
        self.active_model_id().map(str::to_owned)
    }

    fn first_pause_min_chars(&self) -> usize {
        if self.active_model_id().is_some_and(|id| {
            moss_voice::local_models::spec_of(id, ModelKind::Tts).is_some_and(|spec| {
                spec.engine.uses_speech_runtime() || spec.engine.uses_audiocpp_runtime()
            })
        }) {
            moss_voice_providers::text::QWEN3_FIRST_PAUSE_MIN_CHARS
        } else {
            moss_voice_providers::text::DEFAULT_FIRST_PAUSE_MIN_CHARS
        }
    }
}

impl LazyLocalFallbackTts {
    pub(super) fn prepare_delete(
        self: &Arc<Self>,
        id: &str,
        service_running: bool,
    ) -> Result<FallbackTtsDeleteGuard, CenterError> {
        if self.candidates.iter().all(|c| c.id != id) {
            return Ok(FallbackTtsDeleteGuard::default());
        }
        let should_wait_init = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let matches_loaded = state
                .loaded
                .as_ref()
                .is_some_and(|(idx, _)| self.candidates.get(*idx).is_some_and(|c| c.id == id));
            if matches_loaded {
                let still_alive = state
                    .loaded
                    .as_ref()
                    .is_some_and(|(_, entry)| entry.is_alive());
                if still_alive && service_running {
                    return Err(CenterError::new(
                        "local_model_in_use",
                        409,
                        "内置服务正在使用本地兜底合成模型，请先停止内置服务再删除",
                    ));
                }
                state.loaded = None;
            }
            let matches_in_flight = state.initializing == Some(id) || state.reclaiming == Some(id);
            state.deleting.insert(id.to_owned());
            matches_loaded || matches_in_flight
        };
        if should_wait_init {
            // 锁顺序：先释放 self.state 再获取 self.init_lock（加载线程持 self.init_lock 后仅短暂获取 self.state，绝不逆序同时持有）。
            // 仅当被删模型正是已加载、刚换出或正在后台加载的候选时才等待 init_lock；无关模型正在初始化时不阻塞删除。
            let _wait_init = self.init_lock.lock().unwrap_or_else(|p| p.into_inner());
        }
        Ok(FallbackTtsDeleteGuard {
            state: Some(self.state.clone()),
            id: id.to_owned(),
        })
    }
}

impl BuiltinVoice {
    pub(super) fn begin_fallback_tts_delete(
        &self,
        id: &str,
    ) -> Result<FallbackTtsDeleteGuard, CenterError> {
        let Some(fb) = self.fallback_tts.lock().ok().and_then(|g| g.clone()) else {
            return Ok(FallbackTtsDeleteGuard::default());
        };
        fb.prepare_delete(id, self.running())
    }

    fn attach_fallback_tts(
        &self,
        parts: &mut LocalParts,
        local: &BuiltinLocal,
        shared_helper: Option<LocalHelper>,
        colab_tts_override: bool,
        fallback_speed: f32,
    ) {
        if parts.fallback_tts.is_none()
            && let Some(fb) =
                self.local_fallback_tts(local, shared_helper, colab_tts_override, fallback_speed)
        {
            parts.fallback_tts_handle = Some(fb.clone());
            parts.fallback_tts = Some(fb);
        }
    }

    /// 查找本机已安装的备用 TTS 模型作为主合成失败时的自动降级兜底：
    /// - 主用云端 / Colab 时，优先使用用户选中的 `local.tts_model`，坏了自动顺延其他已安装模型并固定；
    /// - 主用本地模型时，排除该主模型自身并优先使用轻量的 `moss-voice-local` ONNX 模型（如 Kokoro / VITS），防止 `Qwen3-TTS` 异常时整轮失声。
    fn local_fallback_tts(
        &self,
        local: &BuiltinLocal,
        shared_helper: Option<LocalHelper>,
        colab_tts_override: bool,
        fallback_speed: f32,
    ) -> Option<Arc<LazyLocalFallbackTts>> {
        let helper_exe = helper_path().filter(|path| path.is_file());
        let speech_exe =
            moss_voice::speech_cpp::resolve_speech_binary(self.models.speech_runtime_root());
        let audiocpp_exe =
            moss_voice::audio_cpp::resolve_audiocpp_binary(self.models.audiocpp_runtime_root());
        let audiocpp_backend = audiocpp_exe
            .as_deref()
            .map(moss_voice::audio_cpp::recommended_audiocpp_backend)
            .unwrap_or("cpu");
        let clone_root = self.local_clone_root();
        let candidates: Vec<_> =
            fallback_candidates_for_settings(local, colab_tts_override, |id| {
                self.models.path_if_installed(id)
            })
            .into_iter()
            .filter(|cand| match &cand.backend {
                FallbackTtsBackend::Helper(_) => helper_exe.is_some(),
                FallbackTtsBackend::SpeechCpp { .. } => speech_exe.is_some(),
                FallbackTtsBackend::AudioCpp { .. } => audiocpp_exe.is_some(),
                #[cfg(test)]
                FallbackTtsBackend::Mock(_) => true,
            })
            .collect();
        if candidates.is_empty() {
            return None;
        }
        Some(Arc::new(LazyLocalFallbackTts {
            helper_exe,
            speech_exe,
            audiocpp_exe,
            audiocpp_voice_dir: moss_voice::audio_cpp::clone_voices_dir(&clone_root),
            audiocpp_backend,
            audiocpp_resolve_ref: self.clone_voice_ref_resolver(),
            candidates,
            speed: if fallback_speed.is_finite() {
                fallback_speed.clamp(0.5, 2.0)
            } else {
                local.tts_speed.clamp(0.5, 2.0)
            },
            shared_helper,
            init_lock: Arc::new(Mutex::new(())),
            state: Arc::new(Mutex::new(FallbackRuntimeState::default())),
        }))
    }

    /// 按开关启动辅助程序或 `speech.cpp` 并加载选用且已安装的本地模型。没有打开任何本地开关（或模型未安装）时不启动子进程。
    pub(super) fn local_parts(
        &self,
        local: &BuiltinLocal,
        colab_tts_override: bool,
        fallback_speed: f32,
    ) -> Result<(LocalParts, Option<(LocalHelper, RunningLocalSpec)>), CenterError> {
        self.local_parts_inner(local, colab_tts_override, fallback_speed, false)
    }

    fn local_parts_inner(
        &self,
        local: &BuiltinLocal,
        colab_tts_override: bool,
        fallback_speed: f32,
        for_chain_test: bool,
    ) -> Result<(LocalParts, Option<(LocalHelper, RunningLocalSpec)>), CenterError> {
        struct TerminateSpeechOnErr(Option<SpeechCppWorker>);
        impl Drop for TerminateSpeechOnErr {
            fn drop(&mut self) {
                if let Some(worker) = self.0.take() {
                    worker.terminate();
                }
            }
        }
        struct TerminateAudioCppOnErr(Option<AudioCppWorker>);
        impl Drop for TerminateAudioCppOnErr {
            fn drop(&mut self) {
                if let Some(worker) = self.0.take() {
                    worker.terminate();
                }
            }
        }

        let pick = |kind| {
            local.selected(kind).and_then(|spec| {
                self.models
                    .path_if_installed(spec.id)
                    .map(|path| (spec, path))
            })
        };
        let vad = pick(ModelKind::Vad);
        let asr = pick(ModelKind::Asr);
        let tts = if colab_tts_override {
            None
        } else {
            pick(ModelKind::Tts)
        };
        // 命令词检测跑在本地判停流上：没开本地判停时不加载
        let kws = if vad.is_some() {
            pick(ModelKind::Kws)
        } else {
            None
        };
        let (speech_tts, audiocpp_tts, helper_tts) = match tts {
            Some((spec, dir)) if spec.engine.uses_speech_runtime() => {
                (Some((spec, dir)), None, None)
            }
            Some((spec, dir)) if spec.engine.uses_audiocpp_runtime() => {
                (None, Some((spec, dir)), None)
            }
            other => (None, None, other),
        };
        let mut parts = LocalParts::default();
        let mut speech_guard = TerminateSpeechOnErr(None);
        let mut audiocpp_guard = TerminateAudioCppOnErr(None);
        let mut primary_tts_failure: Option<(&'static str, String)> = None;
        if !for_chain_test && let Ok(mut slot) = self.tts_warning.lock() {
            *slot = None;
        }
        if let Some((spec, dir)) = speech_tts {
            if let Some(voices) = spec.voices
                && (local.tts_speaker < 0 || local.tts_speaker > voices.max)
            {
                return Err(start_error(format!(
                    "{} 的音色编号须在 0 ~ {} 之间",
                    spec.label, voices.max
                )));
            }
            let model_file = resolve_model_entry_file(&dir, spec);
            let spawned =
                moss_voice::speech_cpp::resolve_speech_binary(self.models.root_for(spec.id))
                    .ok_or_else(|| {
                        "未找到 Qwen3-TTS 推理引擎 speech，请删除并重新下载 Qwen3-TTS 模型包"
                            .to_owned()
                    })
                    .and_then(|speech_exe| {
                        SpeechCppWorker::spawn(&speech_exe, &model_file).map_err(|e| e.to_string())
                    });
            match spawned {
                Ok(worker) => {
                    let voice =
                        moss_voice::tts_voices::qwen3_tts_voice_slug(local.tts_speaker).to_owned();
                    let instructions =
                        moss_voice::tts_voices::speech_tts_instructions(spec, local.tts_speed)
                            .to_owned();
                    parts.tts = Some(Arc::new(SpeechCppTts {
                        worker: worker.clone(),
                        voice,
                        instructions,
                    }));
                    speech_guard.0 = Some(worker);
                }
                // 显卡、显存、驱动等机器差异导致起不来：先记下，稍后改用备用本地合成启动（n156）
                Err(error) => primary_tts_failure = Some((spec.label, error)),
            }
        } else if let Some((spec, dir)) = audiocpp_tts {
            let voice_dir = moss_voice::audio_cpp::clone_voices_dir(&self.local_clone_root());
            let model_file = resolve_model_entry_file(&dir, spec);
            let spawned = moss_voice::audio_cpp::resolve_audiocpp_binary(
                self.models.root_for(spec.id),
            )
            .ok_or_else(|| {
                "未找到声音克隆推理引擎 audiocpp_server，请删除并重新下载 Qwen3-TTS 声音克隆模型"
                    .to_owned()
            })
            .and_then(|audiocpp_exe| {
                let backend = moss_voice::audio_cpp::recommended_audiocpp_backend(&audiocpp_exe);
                AudioCppWorker::spawn(&audiocpp_exe, &model_file, &voice_dir, backend)
                    .map_err(|e| e.to_string())
            });
            match spawned {
                Ok(worker) => {
                    parts.tts = Some(Arc::new(AudioCppTts {
                        worker: worker.clone(),
                        resolve_ref: self.clone_voice_ref_resolver(),
                    }));
                    audiocpp_guard.0 = Some(worker);
                }
                Err(error) => primary_tts_failure = Some((spec.label, error)),
            }
        }
        if for_chain_test && let Some((label, error)) = primary_tts_failure {
            return Err(start_error(format!("本地合成（{label}）：{error}")));
        }
        let needs_helper = vad.is_some() || asr.is_some() || helper_tts.is_some();
        if !needs_helper {
            self.attach_fallback_tts(&mut parts, local, None, colab_tts_override, fallback_speed);
            if !for_chain_test {
                self.promote_fallback_if_primary_failed(&mut parts, primary_tts_failure)?;
            }
            parts.speech_worker = speech_guard.0.take();
            parts.audiocpp_worker = audiocpp_guard.0.take();
            return Ok((parts, None));
        }
        let exe = helper_path().ok_or_else(|| start_error("无法确定 MOSS 程序所在目录"))?;
        let helper = LocalHelper::spawn(&exe).map_err(|error| start_error(error.to_string()))?;
        let mut running_spec = RunningLocalSpec {
            vad: None,
            kws: None,
            asr: None,
            tts: None,
        };
        if let Some((spec, model)) = vad {
            let engine = if spec.engine == Engine::TenVad {
                VadEngine::Ten
            } else {
                VadEngine::Silero
            };
            // 单文件（Silero v4 / TEN）即文件本身；目录包（Silero v6.2）取目录内的模型文件
            let model = resolve_model_entry_file(&model, spec);
            helper
                .load_vad(&model, VadParams::for_engine(engine), engine)
                .map_err(|error| start_error(format!("本地判停（{}）：{}", spec.label, error)))?;
            running_spec.vad = Some((spec.id, model));
            parts.vad_active = Some(spec.id);
            parts.vad = Some(Arc::new(LocalVadFactory::new(
                helper.clone(),
                format!("本地判停 {}（{}）", spec.label, spec.id),
            )));
            if let Some((spec, dir)) = kws {
                helper.load_kws(Some(&dir)).map_err(|error| {
                    start_error(format!("命令词抗噪（{}）：{}", spec.label, error))
                })?;
                running_spec.kws = Some((spec.id, dir));
                parts.kws_active = Some(spec.id);
            }
        }
        if let Some((spec, dir)) = asr {
            let engine = helper_asr_engine(spec.engine);
            let hotwords = self.hotwords(local);
            helper
                .load_asr_with_options(
                    &dir,
                    engine,
                    moss_voice_providers::local::AsrDecodeOptions {
                        beam_search: local.asr_beam_search,
                        hotwords: hotwords.clone(),
                    },
                )
                .map_err(|error| start_error(format!("本地识别（{}）：{}", spec.label, error)))?;
            running_spec.asr = Some((spec.id, dir, local.asr_beam_search, hotwords));
            parts.asr = Some(LocalAsr {
                helper: helper.clone(),
            });
            if engine.streaming() {
                parts.streaming_asr = Some(Arc::new(LocalStreamingAsr {
                    helper: helper.clone(),
                }));
            }
        }
        if let Some((spec, dir)) = helper_tts {
            let engine = helper_tts_engine(spec.engine)
                .ok_or_else(|| start_error(format!("不支持的本地合成引擎：{}", spec.label)))?;
            match helper.load_tts(&dir, engine) {
                Ok(info) => {
                    running_spec.tts = Some((spec.id, dir, info));
                    // 单音色模型忽略音色编号
                    let speaker = if info.speakers > 1 {
                        if local.tts_speaker < 0 || local.tts_speaker as u32 >= info.speakers {
                            return Err(start_error(format!(
                                "{} 的音色编号须在 0 ~ {} 之间",
                                spec.label,
                                info.speakers - 1
                            )));
                        }
                        local.tts_speaker
                    } else {
                        0
                    };
                    parts.tts = Some(Arc::new(LocalTts {
                        helper: helper.clone(),
                        speaker,
                        speed: local.tts_speed,
                    }));
                    // 主合成已占用当前 helper 的 TTS 槽位，备用合成不共享该 helper，真触发降级时按需拉起独立进程
                    self.attach_fallback_tts(
                        &mut parts,
                        local,
                        None,
                        colab_tts_override,
                        fallback_speed,
                    );
                }
                Err(error)
                    if !allow_helper_tts_fallback_after_load_error(
                        helper.is_alive(),
                        for_chain_test,
                    ) =>
                {
                    return Err(start_error(format!(
                        "本地合成（{}）：{}",
                        spec.label, error
                    )));
                }
                Err(error) => {
                    primary_tts_failure = Some((spec.label, error.to_string()));
                    self.attach_fallback_tts(
                        &mut parts,
                        local,
                        Some(helper.clone()),
                        colab_tts_override,
                        fallback_speed,
                    );
                }
            }
        } else {
            self.attach_fallback_tts(
                &mut parts,
                local,
                Some(helper.clone()),
                colab_tts_override,
                fallback_speed,
            );
        }
        if !for_chain_test {
            self.promote_fallback_if_primary_failed(&mut parts, primary_tts_failure)?;
        }
        parts.speech_worker = speech_guard.0.take();
        parts.audiocpp_worker = audiocpp_guard.0.take();
        Ok((parts, Some((helper, running_spec))))
    }

    /// 本地主合成（Qwen3-TTS / 声音克隆）启动失败时（n156）：有备用本地合成就把它升为主合成继续启动，
    /// 并写诊断记录与语音中心降级提示；连备用都没有才报启动失败——换到显卡、显存或驱动不合适的电脑上，
    /// 小智至少还能用备用音色出声，而不是整个语音模式起不来。
    pub(super) fn promote_fallback_if_primary_failed(
        &self,
        parts: &mut LocalParts,
        failure: Option<(&'static str, String)>,
    ) -> Result<(), CenterError> {
        let Some((label, error)) = failure else {
            return Ok(());
        };
        // 升为主合成后不再同时挂成它自己的兜底（句柄 fallback_tts_handle 仍保留，停服时照常回收）
        let Some(fallback) = parts.fallback_tts.take() else {
            return Err(start_error(format!("本地合成（{label}）：{error}")));
        };
        parts.tts = Some(fallback);
        parts.tts_promoted_fallback = true;
        let warning = format!(
            "本地合成（{label}）在这台电脑上没能启动（{error}），已临时改用备用本地合成出声，音色会不同"
        );
        laser_runtime::app_log::warn("voice", &warning);
        self.diagnostics.push_from(
            moss_voice_server::DiagSource::Moss,
            EventRecord::warn(DiagCategory::Model, warning.clone())
                .hint("可在“本地模型”里换一个更轻的合成模型，或查看过程记录里的设备尝试与报错"),
        );
        if let Ok(mut slot) = self.tts_warning.lock() {
            *slot = Some(warning);
        }
        Ok(())
    }

    /// 全链连贯试跑：当内置服务已运行且已加载同款本地模型时直接复用现有进程（零重载），否则按需启动临时子进程。
    pub(super) fn local_parts_for_chain_test(
        &self,
        local: &BuiltinLocal,
        colab_tts_override: bool,
        fallback_speed: f32,
    ) -> Result<(LocalParts, ChainTestLocalGuard), CenterError> {
        let pick = |kind| {
            local.selected(kind).and_then(|spec| {
                self.models
                    .path_if_installed(spec.id)
                    .map(|path| (spec, path))
            })
        };
        let vad = pick(ModelKind::Vad);
        let asr = pick(ModelKind::Asr);
        let tts = if colab_tts_override {
            None
        } else {
            pick(ModelKind::Tts)
        };
        let kws = if vad.is_some() {
            pick(ModelKind::Kws)
        } else {
            None
        };
        if vad.is_none() && asr.is_none() && tts.is_none() {
            let mut parts = LocalParts::default();
            self.attach_fallback_tts(&mut parts, local, None, colab_tts_override, fallback_speed);
            let guard = ChainTestLocalGuard {
                _helper: None,
                speech_worker: None,
                audiocpp_worker: None,
                fallback_tts: parts.fallback_tts_handle.take(),
            };
            return Ok((parts, guard));
        }
        let (speech_tts, audiocpp_tts, helper_tts) = match tts {
            Some((spec, dir)) if spec.engine.uses_speech_runtime() => {
                (Some((spec, dir)), None, None)
            }
            Some((spec, dir)) if spec.engine.uses_audiocpp_runtime() => {
                (None, Some((spec, dir)), None)
            }
            other => (None, None, other),
        };
        let needs_helper = vad.is_some() || asr.is_some() || helper_tts.is_some();
        let hotwords = self.hotwords(local);
        let reusable_helper = if needs_helper {
            let helper_guard = self.helper.lock().ok();
            let spec_guard = self.running_local.lock().ok();
            if let (Some(Some(helper)), Some(Some(running_spec))) =
                (helper_guard.as_deref(), spec_guard.as_deref())
                && helper.is_alive()
            {
                let vad_matches = match &vad {
                    Some((spec, path)) => {
                        running_spec.vad.as_ref()
                            == Some(&(spec.id, resolve_model_entry_file(path, spec)))
                    }
                    None => true,
                };
                let kws_matches = running_spec.kws.as_ref()
                    == kws
                        .as_ref()
                        .map(|(spec, dir)| (spec.id, dir.clone()))
                        .as_ref();
                let asr_matches = match &asr {
                    Some((spec, dir)) => {
                        running_spec.asr.as_ref()
                            == Some(&(
                                spec.id,
                                dir.clone(),
                                local.asr_beam_search,
                                hotwords.clone(),
                            ))
                    }
                    None => true,
                };
                let tts_info = match &helper_tts {
                    Some((spec, dir)) => running_spec
                        .tts
                        .as_ref()
                        .filter(|(id, loaded_dir, _)| *id == spec.id && loaded_dir == dir)
                        .map(|(_, _, info)| Some(*info)),
                    None => Some(None),
                };
                if vad_matches
                    && kws_matches
                    && asr_matches
                    && let Some(tts_info) = tts_info
                {
                    Some((helper.clone(), tts_info))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        if !needs_helper || reusable_helper.is_some() {
            let mut parts = LocalParts::default();
            let mut guard = ChainTestLocalGuard::default();
            if let Some((helper, tts_info)) = reusable_helper {
                if let Some((spec, _)) = kws {
                    parts.kws_active = Some(spec.id);
                }
                if let Some((spec, _)) = vad {
                    parts.vad_active = Some(spec.id);
                    parts.vad = Some(Arc::new(LocalVadFactory::new(
                        helper.clone(),
                        format!("本地判停 {}（{}）", spec.label, spec.id),
                    )));
                }
                if let Some((spec, _)) = asr {
                    parts.asr = Some(LocalAsr {
                        helper: helper.clone(),
                    });
                    if helper_asr_engine(spec.engine).streaming() {
                        parts.streaming_asr = Some(Arc::new(LocalStreamingAsr {
                            helper: helper.clone(),
                        }));
                    }
                }
                if let (Some((spec, _)), Some(info)) = (helper_tts, tts_info) {
                    let speaker = if info.speakers > 1 {
                        if local.tts_speaker < 0 || local.tts_speaker as u32 >= info.speakers {
                            return Err(start_error(format!(
                                "{} 的音色编号须在 0 ~ {} 之间",
                                spec.label,
                                info.speakers - 1
                            )));
                        }
                        local.tts_speaker
                    } else {
                        0
                    };
                    parts.tts = Some(Arc::new(LocalTts {
                        helper: helper.clone(),
                        speaker,
                        speed: local.tts_speed,
                    }));
                }
            }
            if let Some((spec, dir)) = speech_tts {
                if let Some(voices) = spec.voices
                    && (local.tts_speaker < 0 || local.tts_speaker > voices.max)
                {
                    return Err(start_error(format!(
                        "{} 的音色编号须在 0 ~ {} 之间",
                        spec.label, voices.max
                    )));
                }
                let model_file = resolve_model_entry_file(&dir, spec);
                let reusable_worker = self.speech_worker.lock().ok().and_then(|w| {
                    w.as_ref()
                        .filter(|worker| worker.is_alive() && worker.model_path() == model_file)
                        .cloned()
                });
                let worker = match reusable_worker {
                    Some(w) => w,
                    None => {
                        let speech_exe = moss_voice::speech_cpp::resolve_speech_binary(
                            self.models.root_for(spec.id),
                        )
                        .ok_or_else(|| {
                            start_error("未找到 Qwen3-TTS 推理引擎 speech，请删除并重新下载 Qwen3-TTS 模型包")
                        })?;
                        let spawned =
                            SpeechCppWorker::spawn(&speech_exe, &model_file).map_err(|error| {
                                start_error(format!("本地合成（{}）：{}", spec.label, error))
                            })?;
                        guard.speech_worker = Some(spawned.clone());
                        spawned
                    }
                };
                let voice =
                    moss_voice::tts_voices::qwen3_tts_voice_slug(local.tts_speaker).to_owned();
                let instructions =
                    moss_voice::tts_voices::speech_tts_instructions(spec, local.tts_speed)
                        .to_owned();
                parts.tts = Some(Arc::new(SpeechCppTts {
                    worker,
                    voice,
                    instructions,
                }));
            } else if let Some((spec, dir)) = audiocpp_tts {
                let model_file = resolve_model_entry_file(&dir, spec);
                let voice_dir = moss_voice::audio_cpp::clone_voices_dir(&self.local_clone_root());
                let reusable_worker = self.audiocpp_worker.lock().ok().and_then(|w| {
                    w.as_ref()
                        .filter(|worker| {
                            worker.is_alive()
                                && worker.model_path() == model_file
                                && worker.voice_dir() == voice_dir
                        })
                        .cloned()
                });
                let worker = match reusable_worker {
                    Some(w) => w,
                    None => {
                        let audiocpp_exe = moss_voice::audio_cpp::resolve_audiocpp_binary(
                            self.models.root_for(spec.id),
                        )
                        .ok_or_else(|| {
                            start_error("未找到声音克隆推理引擎 audiocpp_server，请删除并重新下载 Qwen3-TTS 声音克隆模型")
                        })?;
                        let backend =
                            moss_voice::audio_cpp::recommended_audiocpp_backend(&audiocpp_exe);
                        let spawned =
                            AudioCppWorker::spawn(&audiocpp_exe, &model_file, &voice_dir, backend)
                                .map_err(|error| {
                                    start_error(format!("本地合成（{}）：{}", spec.label, error))
                                })?;
                        guard.audiocpp_worker = Some(spawned.clone());
                        spawned
                    }
                };
                parts.tts = Some(Arc::new(AudioCppTts {
                    worker,
                    resolve_ref: self.clone_voice_ref_resolver(),
                }));
            }
            // 兜底合成不向常驻运行中的 helper 发 LoadTts（避免覆盖线上槽位或永久滞留 ONNX 会话）；
            // 主合成正常时惰性不拉起任何进程，真触发兜底时单独拉起临时进程并在试跑结束后自动回收。
            self.attach_fallback_tts(&mut parts, local, None, colab_tts_override, fallback_speed);
            guard.fallback_tts = parts.fallback_tts_handle.take();
            return Ok((parts, guard));
        }
        let (mut parts, spawned) =
            self.local_parts_inner(local, colab_tts_override, fallback_speed, true)?;
        let guard = ChainTestLocalGuard {
            _helper: spawned.map(|(h, _)| h),
            speech_worker: parts.speech_worker.take(),
            audiocpp_worker: parts.audiocpp_worker.take(),
            fallback_tts: parts.fallback_tts_handle.take(),
        };
        Ok((parts, guard))
    }

    /// 构造云端识别提供方（`conversation()` 与 n229 P1 热替换共用同一套逻辑）。
    pub(super) fn build_cloud_asr_provider(
        &self,
        cloud: &moss_voice::settings::BuiltinProvider,
        hotwords: &[String],
    ) -> Result<(Arc<dyn Asr>, Option<Arc<dyn StreamingAsr>>, String), CenterError> {
        let secret = self.secret(Section::Asr)?.unwrap_or_default();
        let invalid = |error: moss_voice_providers::ProviderError| {
            CenterError::new("builtin_models_invalid", 400, error.to_string())
        };
        if cloud.kind == ProviderKind::Doubao {
            let doubao = Arc::new(
                DoubaoAsr::new(&cloud.url, &secret, &cloud.model)
                    .map_err(invalid)?
                    .with_hotwords(hotwords),
            );
            return Ok((doubao.clone(), Some(doubao), format!("ASR:{}", cloud.model)));
        }
        let asr = Arc::new(
            OpenAiAsr::new(&cloud.url, &secret, &cloud.model, Some("zh"))
                .map_err(invalid)?
                .with_hotwords(hotwords),
        );
        Ok((asr, None, format!("ASR:{}", cloud.model)))
    }

    /// 云端 TTS 的诊断标签值（不含 `TTS:` 前缀），`conversation()`、`chain_test` 与 `status` 共用。
    pub(super) fn cloud_tts_model_tag(cloud: &moss_voice::settings::BuiltinProvider) -> String {
        match cloud.kind {
            ProviderKind::Edge => {
                let voice = cloud.voice.trim();
                if voice.is_empty() {
                    String::new()
                } else {
                    format!("edge/{voice}")
                }
            }
            ProviderKind::Doubao
            | ProviderKind::Dashscope
            | ProviderKind::GptSovits
            | ProviderKind::Openai => cloud.model.clone(),
        }
    }

    /// 受管 IndexTTS 诊断标签常量（`managed_clone_model_tag`、`prepare_managed_clone_for_service` 与 `managed_clone_tts` 共用）。
    pub(super) const MANAGED_INDEXTTS_LABEL: &'static str = "IndexTTS 2.5";

    /// 受管本机声音克隆的诊断标签值（不含 `TTS:` 前缀），与 `prepare_managed_clone_for_service` 同源。
    pub(super) fn managed_clone_model_tag(local: &BuiltinLocal) -> Option<&'static str> {
        if let Some(variant) = local.managed_gpt_sovits {
            Some(variant.label())
        } else if local.managed_indextts {
            Some(Self::MANAGED_INDEXTTS_LABEL)
        } else {
            None
        }
    }

    /// 按当前已保存设置推导对话组合键（供内置服务未运行时展示当前组合的已记录实测或试跑耗时）。
    pub(super) fn configured_combo_key(
        &self,
        settings: &moss_voice::VoiceSettings,
        colab_active: bool,
    ) -> Option<String> {
        let experience = &settings.builtin_local;
        let models = &settings.builtin_models;
        let vad = if experience.vad
            && self
                .models
                .path_if_installed(&experience.vad_model)
                .is_some()
        {
            experience.vad_model.as_str()
        } else {
            "energy"
        };
        let kws = (experience.vad
            && experience.kws
            && self
                .models
                .path_if_installed(&experience.kws_model)
                .is_some())
        .then_some(experience.kws_model.as_str());
        let llm = if colab_active {
            format!("colab/{}", settings.builtin_colab.llm_model)
        } else if let Some(reg_opt) =
            self.registry_slot_model_tag(moss_ai_protocol::registry::ModelSlotKind::VoiceLlm)
        {
            reg_opt?
        } else {
            models.llm.as_ref()?.model.clone()
        };
        let asr = if experience.asr
            && self
                .models
                .path_if_installed(&experience.asr_model)
                .is_some()
        {
            experience.asr_model.clone()
        } else if let Some(reg_opt) =
            self.registry_slot_model_tag(moss_ai_protocol::registry::ModelSlotKind::VoiceAsr)
        {
            reg_opt?
        } else {
            models.asr.as_ref()?.model.clone()
        };
        let tts = if colab_active {
            format!("colab/{}", settings.builtin_colab.tts_model)
        } else if let Some(clone_label) = Self::managed_clone_model_tag(experience) {
            clone_label.to_owned()
        } else if experience.tts
            && self
                .models
                .path_if_installed(&experience.tts_model)
                .is_some()
        {
            experience.tts_model.clone()
        } else if let Some(reg_opt) =
            self.registry_slot_model_tag(moss_ai_protocol::registry::ModelSlotKind::VoiceTts)
        {
            reg_opt?
        } else {
            Self::cloud_tts_model_tag(models.tts.as_ref()?)
        };
        super::scheme_latency::SchemeLatencyStore::combo_key(vad, kws, &asr, &tts, &llm)
    }

    /// 构造云端语音合成提供方（`conversation()` 与 n229 P1 热替换共用）。
    /// 返回 `(provider, streaming_tts, label)`。
    pub(super) fn build_cloud_tts_provider(
        &self,
        cloud: &moss_voice::settings::BuiltinProvider,
    ) -> Result<(Arc<dyn Tts>, bool, String), CenterError> {
        let key = || self.secret(Section::Tts).map(Option::unwrap_or_default);
        let invalid = |error: moss_voice_providers::ProviderError| {
            CenterError::new("builtin_models_invalid", 400, error.to_string())
        };
        let label = format!("TTS:{}", Self::cloud_tts_model_tag(cloud));
        match cloud.kind {
            ProviderKind::Doubao => {
                let secret = key()?;
                let doubao =
                    DoubaoTts::new(&cloud.url, &secret, &cloud.model, &cloud.voice, cloud.speed)
                        .map_err(invalid)?;
                Ok((Arc::new(doubao), true, label))
            }
            ProviderKind::Dashscope => {
                let secret = key()?;
                let dashscope =
                    DashscopeTts::new(&cloud.url, &secret, &cloud.model, &cloud.voice, cloud.speed)
                        .map_err(invalid)?;
                Ok((Arc::new(dashscope), true, label))
            }
            ProviderKind::Edge => {
                let edge = EdgeTts::new(&cloud.url, &cloud.voice, cloud.speed).map_err(invalid)?;
                Ok((Arc::new(edge), true, label))
            }
            ProviderKind::GptSovits => {
                let secret = key()?;
                let gpt_sovits = GptSovitsTts::new(
                    &cloud.url,
                    &secret,
                    &cloud.model,
                    &cloud.voice,
                    &cloud.prompt_text,
                    cloud.speed,
                )
                .map_err(invalid)?;
                Ok((Arc::new(gpt_sovits), true, label))
            }
            ProviderKind::Openai => {
                let secret = key()?;
                let openai =
                    OpenAiTts::new(&cloud.url, &secret, &cloud.model, &cloud.voice, cloud.speed)
                        .map_err(invalid)?;
                Ok((Arc::new(openai), false, label))
            }
        }
    }

    /// 构造主大模型与后台无联网总结大模型（`conversation()` 与 n229 P1 热替换共用）。
    pub(super) fn build_llm_providers(
        &self,
        llm_url: &str,
        llm_key: &str,
        llm_model: &str,
        fast_reply: bool,
    ) -> Result<
        (
            Arc<dyn moss_voice_providers::Llm>,
            Arc<dyn moss_voice_providers::Llm>,
            std::time::Duration,
        ),
        CenterError,
    > {
        let invalid = |error: moss_voice_providers::ProviderError| {
            CenterError::new("builtin_models_invalid", 400, error.to_string())
        };
        let llm = OpenAiLlm::new(llm_url, llm_key, llm_model)
            .map_err(invalid)?
            .with_fast_reply(fast_reply)
            .with_web_search_gate(self.llm_web_search_enabled.clone());
        let background_llm = OpenAiLlm::new(llm_url, llm_key, llm_model)
            .map_err(invalid)?
            .with_fast_reply(fast_reply);
        let first_timeout = moss_voice_providers::openai::llm_first_token_timeout_for(llm_url);
        Ok((Arc::new(llm), Arc::new(background_llm), first_timeout))
    }

    /// 按当前配置构造 Jev 筛选器与诊断标签（`conversation()` 与 n229 P1 热替换共用）。
    pub(super) fn build_jev_filter_and_label(
        &self,
        experience: &BuiltinLocal,
    ) -> Result<(Option<Arc<VoiceJevFilter>>, Option<String>), CenterError> {
        let mut jev_options = JevFilterOptions {
            enabled: experience.jev_filter_enabled,
            unfinished_hold: experience.jev_unfinished_hold,
            fast_route: experience.read_only_shortcuts && experience.jev_fast_route,
            tool_prune: experience.jev_tool_prune,
            memory_filter: experience.jev_memory_filter,
        };
        let jev_model = moss_voice::settings::validate_jev_model(&experience.jev_model)
            .unwrap_or_else(|_| moss_voice::settings::default_jev_model());
        let local_jev_id = moss_voice::settings::canonical_local_jev_model(&jev_model);
        // 2026-11-07：本地 OneJev 按档位与是否有显卡加速决定等待预算；来不及时关闭“没说完”判断（界面另有说明）
        let local_budget = local_jev_id
            .and_then(|id| moss_voice::onejev::local_jev_budget(id, self.onejev_uses_gpu(id)));
        if local_budget.is_some_and(|budget| budget.hold_ms.is_none()) {
            jev_options.unfinished_hold = false;
        }
        if !jev_options.active() {
            return Ok((None, None));
        }
        if let Some(local_id) = local_jev_id {
            let jev_ready = self.models.path_if_installed(local_id).is_some();
            let label = jev_ready.then(|| format!("Jev:{jev_model}"));
            let reader: moss_voice_server::jev::SecretReader =
                Arc::new(|| Some("moss-local-jev".to_owned()));
            let upstream_model = moss_voice::settings::local_jev_upstream_model_name(local_id);
            let client = Arc::new(OpenRouterDecisionClient::with_endpoint(
                moss_voice::models::DEFAULT_LOCAL_LAYA_DECISIONS_URL,
                reader,
                upstream_model,
            ));
            let filter = match local_budget {
                Some(budget) => VoiceJevFilter::new(client, jev_options).with_timeouts(
                    std::time::Duration::from_millis(budget.turn_ms),
                    std::time::Duration::from_millis(budget.hold_ms.unwrap_or(0)),
                ),
                None => VoiceJevFilter::new(client, jev_options),
            };
            return Ok((Some(Arc::new(filter)), label));
        }
        match self.resolve_cloud_voice_jev()? {
            ResolvedCloudJev::Registry {
                endpoint,
                model,
                allow_anonymous_loopback,
                secret_reader,
            } => {
                let label = Some(format!("Jev:{model}"));
                let client = Arc::new(
                    OpenRouterDecisionClient::with_endpoint(endpoint, secret_reader, model)
                        .with_optional_loopback_auth(allow_anonymous_loopback),
                );
                let filter = VoiceJevFilter::new(client, jev_options);
                Ok((Some(Arc::new(filter)), label))
            }
            ResolvedCloudJev::Legacy => {
                let jev_ready = self.jev_effective_secret()?.is_some();
                let db = self.host.db.clone();
                let settings_file = self.settings_file();
                let active_profile = self.settings().builtin_jev.active().cloned();
                let raw_jev_url = active_profile
                    .as_ref()
                    .map(|p| p.url.clone())
                    .unwrap_or_else(|| moss_voice::models::DEFAULT_JEV_DECISIONS_URL.to_owned());
                let active_jev_url = moss_voice::models::normalize_jev_decisions_url(&raw_jev_url)
                    .unwrap_or_else(|_| moss_voice::models::DEFAULT_JEV_DECISIONS_URL.to_owned());
                let effective_model =
                    if moss_ai_protocol::url::is_typesafe_https_url(&active_jev_url) {
                        if laser_runtime::jev_feedback::is_valid_typesafe_jev_model(&jev_model) {
                            jev_model
                        } else if let Some(m) = active_profile
                            .as_ref()
                            .map(|p| p.model.as_str())
                            .filter(|m| laser_runtime::jev_feedback::is_valid_typesafe_jev_model(m))
                        {
                            m.to_owned()
                        } else {
                            laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL.to_owned()
                        }
                    } else if moss_ai_protocol::url::is_openrouter_https_url(&active_jev_url) {
                        if laser_runtime::jev_feedback::is_valid_openrouter_jev_model(&jev_model) {
                            jev_model
                        } else if let Some(m) = active_profile
                            .as_ref()
                            .map(|p| p.model.as_str())
                            .filter(|m| {
                                laser_runtime::jev_feedback::is_valid_openrouter_jev_model(m)
                            })
                        {
                            m.to_owned()
                        } else {
                            moss_voice::settings::default_jev_model()
                        }
                    } else {
                        jev_model
                    };
                let label = jev_ready.then(|| format!("Jev:{effective_model}"));
                let expected_jev_url = active_jev_url.clone();
                let reader = Arc::new(move || {
                    let guard = db.lock().ok()?;
                    let (current_url, secret, _) =
                        super::settings::resolve_jev_endpoint_and_secret_locked(
                            &guard,
                            &settings_file,
                        )
                        .ok()?;
                    if !moss_voice::models::same_cloud_origin_key(&current_url, &expected_jev_url) {
                        return None;
                    }
                    secret
                });
                let client = Arc::new(OpenRouterDecisionClient::with_endpoint(
                    active_jev_url,
                    reader,
                    effective_model,
                ));
                let filter = VoiceJevFilter::new(client, jev_options);
                Ok((Some(Arc::new(filter)), label))
            }
        }
    }

    /// n229 P1 热替换期间构造新的 `TtsBundle`（调用方已持有 `lifecycle` 锁，且已完成重型 GPU / Colab / ManagedClone 前置分流）。
    /// 若发现当前必须走完整重启（例如需要 `helper` 但无运行中 `helper`，或热换不同 `helper` TTS 时有在途轮次），返回 `FallbackToRestart`。
    pub(super) fn build_hot_swap_tts_bundle(
        &self,
        settings: &moss_voice::settings::VoiceSettings,
        has_active_turn: bool,
    ) -> Result<HotSwapTtsBuild, CenterError> {
        let local = &settings.builtin_local;
        let models = &settings.builtin_models;
        let fallback_speed = if !local.tts {
            self.effective_cloud_tts_speed_from_registry()
                .map(|s| {
                    if s.is_finite() {
                        s.clamp(0.5, 2.0)
                    } else {
                        1.0
                    }
                })
                .unwrap_or_else(|| effective_fallback_tts_speed(models, local, None))
        } else {
            effective_fallback_tts_speed(models, local, None)
        };
        let selected_local_tts = local.selected(ModelKind::Tts).and_then(|spec| {
            self.models
                .path_if_installed(spec.id)
                .map(|dir| (spec, dir))
        });

        let mut next_speech_worker: Option<SpeechCppWorker> = None;
        let mut reused_speech_worker = false;
        let mut next_audiocpp_worker: Option<AudioCppWorker> = None;
        let mut reused_audiocpp_worker = false;

        let (tts, streaming_tts, tts_label): (Arc<dyn Tts>, bool, String) = if let Some((
            spec,
            dir,
        )) =
            selected_local_tts
        {
            if spec.engine.uses_speech_runtime() {
                if let Some(voices) = spec.voices
                    && (local.tts_speaker < 0 || local.tts_speaker > voices.max)
                {
                    return Err(start_error(format!(
                        "{} 的音色编号须在 0 ~ {} 之间",
                        spec.label, voices.max
                    )));
                }
                let model_file = resolve_model_entry_file(&dir, spec);
                let existing = self.speech_worker.lock().ok().and_then(|g| {
                    g.as_ref()
                        .filter(|w| w.is_alive() && w.model_path() == model_file)
                        .cloned()
                });
                let worker = match existing {
                    Some(w) => {
                        reused_speech_worker = true;
                        w
                    }
                    None => {
                        if self.has_conflicting_heavy_gpu_tts() {
                            return Ok(HotSwapTtsBuild::FallbackToRestart);
                        }
                        let speech_exe = moss_voice::speech_cpp::resolve_speech_binary(
                                self.models.root_for(spec.id),
                            )
                            .ok_or_else(|| {
                                start_error(
                                    "未找到 Qwen3-TTS 推理引擎 speech，请删除并重新下载 Qwen3-TTS 模型包",
                                )
                            })?;
                        let spawned = SpeechCppWorker::spawn(&speech_exe, &model_file)
                            .map_err(|e| start_error(format!("本地合成（{}）：{e}", spec.label)))?;
                        next_speech_worker = Some(spawned.clone());
                        spawned
                    }
                };
                let voice =
                    moss_voice::tts_voices::qwen3_tts_voice_slug(local.tts_speaker).to_owned();
                let instructions =
                    moss_voice::tts_voices::speech_tts_instructions(spec, local.tts_speed)
                        .to_owned();
                (
                    Arc::new(SpeechCppTts {
                        worker,
                        voice,
                        instructions,
                    }),
                    true,
                    format!("TTS:{}", spec.id),
                )
            } else if spec.engine.uses_audiocpp_runtime() {
                let model_file = resolve_model_entry_file(&dir, spec);
                let voice_dir = moss_voice::audio_cpp::clone_voices_dir(&self.local_clone_root());
                let existing = self.audiocpp_worker.lock().ok().and_then(|g| {
                    g.as_ref()
                        .filter(|w| {
                            w.is_alive()
                                && w.model_path() == model_file
                                && w.voice_dir() == voice_dir
                        })
                        .cloned()
                });
                let worker = match existing {
                    Some(w) => {
                        reused_audiocpp_worker = true;
                        w
                    }
                    None => {
                        if self.has_conflicting_heavy_gpu_tts() {
                            return Ok(HotSwapTtsBuild::FallbackToRestart);
                        }
                        let audiocpp_exe = moss_voice::audio_cpp::resolve_audiocpp_binary(
                                self.models.root_for(spec.id),
                            )
                            .ok_or_else(|| {
                                start_error(
                                    "未找到声音克隆推理引擎 audiocpp_server，请删除并重新下载 Qwen3-TTS 声音克隆模型",
                                )
                            })?;
                        let backend =
                            moss_voice::audio_cpp::recommended_audiocpp_backend(&audiocpp_exe);
                        let spawned =
                            AudioCppWorker::spawn(&audiocpp_exe, &model_file, &voice_dir, backend)
                                .map_err(|e| {
                                    start_error(format!("本地合成（{}）：{e}", spec.label))
                                })?;
                        next_audiocpp_worker = Some(spawned.clone());
                        spawned
                    }
                };
                (
                    Arc::new(AudioCppTts {
                        worker,
                        resolve_ref: self.clone_voice_ref_resolver(),
                    }),
                    true,
                    format!("TTS:{}", spec.id),
                )
            } else {
                if let Some(voices) = spec.voices
                    && (local.tts_speaker < 0 || local.tts_speaker > voices.max)
                {
                    return Err(start_error(format!(
                        "{} 的音色编号须在 0 ~ {} 之间",
                        spec.label, voices.max
                    )));
                }
                let engine = helper_tts_engine(spec.engine)
                    .ok_or_else(|| start_error(format!("不支持的本地合成引擎：{}", spec.label)))?;
                let helper = self
                    .helper
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().filter(|h| h.is_alive()).cloned());
                let Some(helper) = helper else {
                    return Ok(HotSwapTtsBuild::FallbackToRestart);
                };
                let loaded_tts = self
                    .running_local
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().and_then(|s| s.tts.clone()));
                let info = match loaded_tts {
                    Some((loaded_id, loaded_dir, info))
                        if loaded_id == spec.id && loaded_dir == dir =>
                    {
                        info
                    }
                    Some(_) if has_active_turn => {
                        // helper 单 TTS 槽位在有在途对话时切换不同模型会改坏正在播的音色，退回 P0 护栏重启
                        return Ok(HotSwapTtsBuild::FallbackToRestart);
                    }
                    _ => match helper.load_tts(&dir, engine) {
                        Ok(info) => {
                            // helper 进程内 TTS 槽位已实际切换，立即同步 running_local 避免后续校验失败时元数据失真
                            if let Ok(mut slot) = self.running_local.lock()
                                && let Some(running) = slot.as_mut()
                            {
                                running.tts = Some((spec.id, dir.clone(), info));
                            }
                            info
                        }
                        Err(error) => {
                            if !helper.is_alive()
                                && let Ok(mut slot) = self.running_local.lock()
                                && let Some(running) = slot.as_mut()
                            {
                                running.tts = None;
                            }
                            return Err(start_error(format!(
                                "本地合成（{}）：{error}",
                                spec.label
                            )));
                        }
                    },
                };
                let speaker = if info.speakers > 1 {
                    if local.tts_speaker < 0 || local.tts_speaker as u32 >= info.speakers {
                        return Err(start_error(format!(
                            "{} 的音色编号须在 0 ~ {} 之间",
                            spec.label,
                            info.speakers - 1
                        )));
                    }
                    local.tts_speaker
                } else {
                    0
                };
                (
                    Arc::new(LocalTts {
                        helper,
                        speaker,
                        speed: local.tts_speed,
                    }),
                    true,
                    format!("TTS:{}", spec.id),
                )
            }
        } else if let Some((tts, streaming, label, _, _)) =
            self.resolve_cloud_voice_tts_for_models(models)?
        {
            (tts, streaming, label)
        } else {
            return Ok(HotSwapTtsBuild::FallbackToRestart);
        };

        // 热替换后的兜底合成保持完全惰性、不复用运行中 helper 的主 TTS 槽位，避免在途轮次或下次热换相互覆盖
        let next_fallback_tts = self.local_fallback_tts(local, None, false, fallback_speed);
        let playback_start_ms = if streaming_tts {
            STREAMING_PLAYBACK_START_MS
        } else {
            ServerConfig::default().playback_start_ms
        };
        let mut bundle = moss_voice_server::TtsBundle::new(tts);
        bundle.fallback_tts = next_fallback_tts
            .as_ref()
            .map(|fb| fb.clone() as Arc<dyn Tts>);
        bundle.playback_start_ms = Some(playback_start_ms);
        bundle.label = Some(tts_label);
        Ok(HotSwapTtsBuild::Ready {
            bundle,
            next_speech_worker,
            reused_speech_worker,
            next_audiocpp_worker,
            reused_audiocpp_worker,
            next_fallback_tts,
        })
    }

    /// 三个分区都可用时构造对话（本地识别 / 合成优先于云端；开启 Colab T4 联动时临时接管大模型与合成）；否则返回 `None`（回声模式）。
    /// 第二项为合成是否流式（豆包），用于缩短播放启动缓冲。
    pub(super) fn conversation(
        &self,
        models: &moss_voice::settings::BuiltinModels,
        local: &mut LocalParts,
        experience: &BuiltinLocal,
        colab: Option<&(moss_voice::colab::BuiltinColab, String)>,
        timers: Arc<moss_voice_server::TimerStore>,
    ) -> Result<Option<(Conversation, bool)>, CenterError> {
        let invalid = |error: moss_voice_providers::ProviderError| {
            CenterError::new("builtin_models_invalid", 400, error.to_string())
        };
        let Some(resolved_llm) = self.resolve_voice_llm_for_models(models, colab)? else {
            return Ok(None);
        };
        let hotwords = self.hotwords(experience);
        let streaming_asr: Option<Arc<dyn StreamingAsr>>;
        let asr_label: String;
        let asr: Arc<dyn Asr> = match local.asr.take() {
            Some(local_asr) => {
                streaming_asr = local.streaming_asr.take();
                asr_label = format!("ASR:{}", experience.asr_model.as_str());
                Arc::new(local_asr)
            }
            None => match self.resolve_cloud_voice_asr_for_models(models, &hotwords)? {
                Some((cloud_asr, cloud_streaming, diag_label, _, _)) => {
                    streaming_asr = cloud_streaming;
                    asr_label = diag_label;
                    cloud_asr
                }
                None => return Ok(None),
            },
        };
        let primary_tts: Result<Option<(Arc<dyn Tts>, bool, String)>, CenterError> =
            match (colab, local.tts.take()) {
                (Some((c, c_key)), _) => {
                    OpenAiTts::new(&c.url, c_key, &c.tts_model, &c.tts_voice, c.tts_speed)
                        .map(|openai| {
                            Some((
                                Arc::new(openai) as Arc<dyn Tts>,
                                false,
                                format!("TTS:colab/{}", c.tts_model),
                            ))
                        })
                        .map_err(invalid)
                }
                (None, _) if experience.managed_clone_active() => {
                    match self.prepare_managed_clone_for_service(experience) {
                        Some((tts, label, pending_load)) => {
                            local.pending_clone_load = Some(pending_load);
                            Ok(Some((tts, true, format!("TTS:{label}"))))
                        }
                        None => Err(internal("未选中受管克隆引擎")),
                    }
                }
                (None, Some(local_tts)) => Ok(Some((
                    local_tts,
                    true,
                    if local.tts_promoted_fallback {
                        "TTS:fallback".to_owned()
                    } else {
                        format!("TTS:{}", experience.tts_model.as_str())
                    },
                ))),
                (None, None) => self
                    .resolve_cloud_voice_tts_for_models(models)
                    .map(|opt| opt.map(|(tts, streaming, label, _, _)| (tts, streaming, label))),
            };
        let (tts, streaming_tts, tts_label): (Arc<dyn Tts>, bool, String) = match primary_tts {
            Ok(Some(resolved)) => resolved,
            Ok(None) => return Ok(None),
            Err(err) => {
                // 启动/重启时主 TTS 构造失败不让整服停摆：若有备用本地合成，先降级顶上并写告警
                let Some(fallback) = local.fallback_tts.take() else {
                    return Err(err);
                };
                local.tts_promoted_fallback = true;
                let warning = format!(
                    "主语音合成初始化失败（{}），已临时改用备用本地合成出声，服务照常运行",
                    err.message
                );
                laser_runtime::app_log::warn("voice", &warning);
                self.diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    EventRecord::warn(DiagCategory::Model, warning.clone())
                        .hint("请检查当前合成配置与密钥，或切到可用的合成模型"),
                );
                if let Ok(mut slot) = self.tts_warning.lock() {
                    *slot = Some(warning);
                }
                (fallback, true, "TTS:fallback".to_owned())
            }
        };
        let (jev_filter, jev_label) = self.build_jev_filter_and_label(experience)?;
        let mut labels = vec![
            format!("VAD:{}", local.vad_active.unwrap_or("energy")),
            resolved_llm.diag_label,
            asr_label,
            tts_label,
        ];
        if let Some(jev_lbl) = jev_label {
            labels.push(jev_lbl);
        }
        if let Some(kws_id) = local.kws_active {
            labels.push(format!("Kws:{kws_id}"));
        }
        let (llm, background_llm, llm_first_token_timeout) = self.build_llm_providers(
            &resolved_llm.url,
            &resolved_llm.api_key,
            &resolved_llm.model,
            experience.llm_fast_reply,
        )?;
        // n162 / Phase 4 PR-11：单层备用大模型（Colab 接管时复用非 Colab 主模型；非 Colab 时取 voice_llm 绑定备用槽，绝不叠两层）
        let fallback_llm: Option<Arc<dyn moss_voice_providers::Llm>> = resolved_llm
            .fallback
            .and_then(|(fb_url, fb_key, fb_model)| {
                OpenAiLlm::new(&fb_url, &fb_key, &fb_model)
                    .ok()
                    .map(|fb| {
                        fb.with_fast_reply(experience.llm_fast_reply)
                            .with_web_search_gate(self.llm_web_search_enabled.clone())
                    })
                    .map(|fb| Arc::new(fb) as Arc<dyn moss_voice_providers::Llm>)
            });

        self.persona.configure(persona_config(experience));
        let tools = self.base_tool_executor_with_timers(timers)?;
        let system_prompt = self.persona.system_prompt();
        let asr_corrections = moss_voice::settings::effective_asr_corrections(
            experience.asr_homophone_fix,
            &experience.custom_asr_corrections,
        );
        let mut conversation = Conversation::new(
            asr,
            llm,
            tts,
            tools,
            ConversationSettings {
                system_prompt,
                asr_corrections,
                tts_readings: moss_voice::settings::effective_tts_readings(
                    &experience.custom_tts_readings,
                ),
                read_only_shortcuts: experience.read_only_shortcuts,
                announce_job_done: experience.job_done_announce,
                ignore_bystanders: experience.ignore_bystanders,
                command_keywords: local.kws_active.is_some(),
                screen_preview_sync: experience.screen_preview_sync,
                wait_cue: moss_voice::settings::effective_wait_cue_style(experience) != "off",
                wait_cue_style: moss_voice_server::WaitCueStyle::from_setting(
                    moss_voice::settings::effective_wait_cue_style(experience),
                ),
                model_labels: labels,
                llm_first_token_timeout,
                ..Default::default()
            },
        )
        .with_background_llm(background_llm)
        .with_memory(self.memory.clone())
        .with_speaker_enrollment(self.speaker.clone())
        .with_persona(self.persona.clone());
        // n105 完整过程记录（默认关）：与激光侧共用同一个记录器，开关在偏好设置里，改了不用重启
        conversation.process_trace = self.host.api_service.process_trace().cloned();
        if let Some(fallback_llm) = fallback_llm {
            conversation = conversation.with_fallback_llm(fallback_llm);
        }
        if let Some(fallback_tts) = local.fallback_tts.take() {
            conversation = conversation.with_fallback_tts(fallback_tts);
        }
        if let Some(filter) = jev_filter {
            conversation = conversation.with_jev_filter(filter);
        }
        // NV19: both hooks stay inert until the user switches them on in the private window.
        let (retrieval, extraction) = self.context.hooks();
        conversation = conversation
            .with_context_retrieval(retrieval)
            .with_context_extraction(extraction);
        if self.identity.valid_calibration().is_some()
            && self.settings().builtin_person_memory_enabled
        {
            // 换设备后若尚未下载声纹模型，仍必须挂上个人上下文：未知身份绝不回退共享设备记忆，同时不阻断语音服务启动
            match self.prepare_speaker_helper() {
                Ok(()) => {
                    if let Ok(mut slot) = self.speaker_warning.lock() {
                        *slot = None;
                    }
                }
                Err(error) => {
                    let warning = format!(
                        "声纹按人记忆暂未生效（{}）：当前按未知身份处理、不会回退共享设备记忆，请下载声纹模型后重启内置服务",
                        error.message
                    );
                    laser_runtime::app_log::warn("voice", &warning);
                    self.diagnostics.push_from(
                        moss_voice_server::DiagSource::Moss,
                        EventRecord::warn(DiagCategory::Model, warning.clone())
                            .hint("到“隐私与家居 → 声纹”下载声纹模型，再重启内置服务"),
                    );
                    if let Ok(mut slot) = self.speaker_warning.lock() {
                        *slot = Some(warning);
                    }
                }
            }
            conversation = conversation.with_personal_context(self.personal.clone());
        } else if let Ok(mut slot) = self.speaker_warning.lock() {
            *slot = None;
        }
        if let Some(streaming) = streaming_asr {
            conversation = conversation.with_streaming_asr(streaming);
        }
        Ok(Some((conversation, streaming_tts)))
    }

    pub(super) fn base_tool_executor(&self) -> Result<Arc<dyn ToolExecutor>, CenterError> {
        self.base_tool_executor_with_timers(Arc::new(moss_voice_server::TimerStore::new()))
    }

    pub(super) fn base_tool_executor_with_timers(
        &self,
        timers: Arc<moss_voice_server::TimerStore>,
    ) -> Result<Arc<dyn ToolExecutor>, CenterError> {
        let original: Arc<dyn ToolExecutor> = Arc::new(HostTools::new(Arc::new(DesktopToolHost {
            host: self.host.clone(),
        })));
        let plugin_host = Arc::new(DesktopInfoHost {
            host: self.host.clone(),
        });
        let info =
            InfoTools::new(plugin_host).map_err(|_| internal("信息插件 HTTP 客户端初始化失败"))?;
        let combined: Arc<dyn ToolExecutor> = Arc::new(CombinedTools {
            original,
            info: Arc::new(info),
        });
        let tools: Arc<dyn ToolExecutor> = Arc::new(HomeTools {
            original: combined,
            home: Arc::new(DesktopHomeHost {
                host: self.host.clone(),
                control: self.home_control.clone(),
            }),
        });
        let persona_host = self.host.clone();
        let persona_tools: Arc<dyn ToolExecutor> = Arc::new(PersonaTools {
            original: tools,
            persona: self.persona.clone(),
            permitted: Some(Arc::new(move |ctx: &ToolContext| {
                persona_host
                    .api_service
                    .voice_session_allowed(&ctx.device_id, &ctx.session_id)
            })),
        });
        let timer_host = self.host.clone();
        let timer_disabled_host = self.host.clone();
        let timer_tools: Arc<dyn ToolExecutor> = Arc::new(moss_voice_server::TimerTools {
            original: persona_tools,
            timers,
            permitted: Some(Arc::new(move |ctx: &ToolContext| {
                timer_host
                    .api_service
                    .voice_session_allowed(&ctx.device_id, &ctx.session_id)
            })),
            disabled: Some(Arc::new(move || {
                timer_disabled_host
                    .api_service
                    .tool_disabled(moss_voice_server::TIMER_TOOL)
            })),
        });
        Ok(Arc::new(moss_voice_server::CameraTools::new(
            timer_tools,
            self.voice_cameras_policy_provider(),
        )))
    }

    /// 构造与真机一致的完整工具规格清单（仅用于 Jev 工具组评估，不执行任何调用）。
    pub(super) fn jev_tool_specs(
        &self,
        music: &moss_voice::settings::BuiltinMusic,
    ) -> Result<Vec<moss_voice_providers::ToolSpec>, CenterError> {
        let mut list = self.base_tool_executor()?.tools();
        if music::scan_music_for_start(music, true).0.is_some() {
            list.retain(|tool| tool.name != "play_music");
            list.push(moss_voice_server::music::play_music_tool_spec());
        }
        Ok(list)
    }
}

#[cfg(test)]
mod local_fallback_tests {
    use super::ordered_local_tts_candidates;
    use std::path::PathBuf;

    #[test]
    fn user_selected_fallback_model_is_prioritized_then_other_installed_models_follow() {
        let both_installed = |id: &str| match id {
            "kokoro" | "matcha_zh_en" => Some(PathBuf::from(format!("/models/{id}"))),
            _ => None,
        };
        let matcha_first = ordered_local_tts_candidates("matcha_zh_en", 0, both_installed);
        assert_eq!(
            matcha_first.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec!["matcha_zh_en", "kokoro"],
            "用户指定 Matcha 兜底时应先试 Matcha，若失败再顺延 Kokoro"
        );

        let kokoro_first = ordered_local_tts_candidates("kokoro", 50, both_installed);
        assert_eq!(
            kokoro_first.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec!["kokoro", "matcha_zh_en"],
            "用户指定 Kokoro 兜底时应先试 Kokoro，若失败再顺延 Matcha"
        );

        let only_kokoro = ordered_local_tts_candidates("matcha_zh_en", 0, |id| {
            (id == "kokoro").then(|| PathBuf::from("/models/kokoro"))
        });
        assert_eq!(
            only_kokoro.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec!["kokoro"],
            "用户所选未安装时自动顺延本机已安装的另一个模型"
        );
        assert_eq!(
            only_kokoro[0].preferred_speaker, 50,
            "跨模型顺延到 Kokoro v1.0 时须使用其默认中文音色 50，避免把 0/3 号英文音色带入导致洋腔读中文"
        );
        let v11_to_v10 = ordered_local_tts_candidates("kokoro_v11", 3, |id| {
            (id == "kokoro").then(|| PathBuf::from("/models/kokoro"))
        });
        assert_eq!(v11_to_v10[0].preferred_speaker, 50);
    }

    #[test]
    fn qwen3_and_zipvoice_fallback_candidates_respect_engine_and_speaker_bounds() {
        use super::FallbackTtsBackend;
        use moss_voice_providers::local::TtsEngine;

        let installed = |id: &str| match id {
            "qwen3_tts_0_6b" => Some(PathBuf::from("/models/qwen3-tts-0.6b-customvoice")),
            "zipvoice_distill" => Some(PathBuf::from("/models/zipvoice-zh-en-distill")),
            "kokoro" => Some(PathBuf::from("/models/kokoro")),
            _ => None,
        };
        let qwen_first = ordered_local_tts_candidates("qwen3_tts_0_6b", 5, installed);
        assert_eq!(
            qwen_first.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec!["qwen3_tts_0_6b", "kokoro", "zipvoice_distill"]
        );
        assert_eq!(qwen_first[0].preferred_speaker, 5);
        assert_eq!(
            qwen_first[0].backend,
            FallbackTtsBackend::SpeechCpp {
                model_file: PathBuf::from(
                    "/models/qwen3-tts-0.6b-customvoice/Qwen3-TTS-12Hz-0.6B-CustomVoice-Q8_0.gguf"
                ),
            }
        );
        assert_eq!(qwen_first[1].preferred_speaker, 50);
        assert_eq!(
            qwen_first[2].backend,
            FallbackTtsBackend::Helper(TtsEngine::ZipVoice)
        );
        assert_eq!(qwen_first[2].preferred_speaker, 0);

        let zip_invalid_spk = ordered_local_tts_candidates("zipvoice_distill", 99, installed);
        assert_eq!(zip_invalid_spk[0].id, "zipvoice_distill");
        assert_eq!(
            zip_invalid_spk[0].preferred_speaker, 0,
            "音色编号超出模型上限时须回退为该模型默认中文音色"
        );
    }

    #[test]
    fn n147_fallback_speed_follows_primary_cloud_and_colab_speed() {
        use super::effective_fallback_tts_speed;
        use moss_voice::models::ProviderKind;
        use moss_voice::settings::{BuiltinColab, BuiltinLocal, BuiltinModels, BuiltinProvider};

        let mut local = BuiltinLocal {
            tts: false,
            tts_speed: 0.85,
            ..BuiltinLocal::default()
        };

        let cloud_models = BuiltinModels {
            tts: Some(BuiltinProvider {
                kind: ProviderKind::Doubao,
                url: "wss://example.invalid/tts".into(),
                model: "seed-tts-2.0".into(),
                voice: "zh_female_test".into(),
                prompt_text: String::new(),
                speed: 1.35,
            }),
            ..BuiltinModels::default()
        };
        assert!(
            (effective_fallback_tts_speed(&cloud_models, &local, None) - 1.35).abs() < 1e-4,
            "云端为主合成时，本地兜底语速应跟随云端语速 1.35 而非本地默认 0.85"
        );

        let colab = BuiltinColab {
            enabled: true,
            url: "https://example.invalid/v1".into(),
            tts_speed: 1.25,
            ..BuiltinColab::default()
        };
        assert!(
            (effective_fallback_tts_speed(&cloud_models, &local, Some(&colab)) - 1.25).abs() < 1e-4,
            "Colab 接管合成时，本地兜底语速应跟随 Colab 语速 1.25"
        );

        local.tts = true;
        assert!(
            (effective_fallback_tts_speed(&cloud_models, &local, None) - 0.85).abs() < 1e-4,
            "主合成本身就是本地模型时保持本地语速设置不变"
        );
    }

    #[test]
    fn n147_lazy_fallback_pins_candidate_and_only_switches_on_whole_sentence_failure() {
        use super::LazyLocalFallbackTts;
        use moss_voice_providers::{BoxFuture, DiagCategory, Pcm, ProviderError, Tts};
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicU8, Ordering},
        };

        // mode: 0 = 正常, 1 = 已发半截音频后报错（半句失败）, 2 = 未发音频直接报错（整句失败）
        struct MockCandidate {
            mode: AtomicU8,
            calls: Mutex<Vec<String>>,
        }

        impl Tts for MockCandidate {
            fn synthesize<'a>(
                &'a self,
                text: &'a str,
            ) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
                Box::pin(async move {
                    self.calls.lock().unwrap().push(text.to_owned());
                    Ok(Pcm {
                        samples: vec![100; 240],
                        sample_rate: 24_000,
                    })
                })
            }

            fn synthesize_stream<'a>(
                &'a self,
                text: &'a str,
                tx: tokio::sync::mpsc::UnboundedSender<Pcm>,
            ) -> BoxFuture<'a, Result<(), ProviderError>> {
                Box::pin(async move {
                    self.calls.lock().unwrap().push(text.to_owned());
                    match self.mode.load(Ordering::Acquire) {
                        0 => {
                            let _ = tx.send(Pcm {
                                samples: vec![100; 240],
                                sample_rate: 24_000,
                            });
                            Ok(())
                        }
                        1 => {
                            let _ = tx.send(Pcm {
                                samples: vec![100; 120],
                                sample_rate: 24_000,
                            });
                            Err(ProviderError::with_category(
                                DiagCategory::Model,
                                "流中途中断",
                            ))
                        }
                        _ => Err(ProviderError::with_category(
                            DiagCategory::Model,
                            "整句加载失败",
                        )),
                    }
                })
            }
        }

        let first = Arc::new(MockCandidate {
            mode: AtomicU8::new(0),
            calls: Mutex::new(Vec::new()),
        });
        let second = Arc::new(MockCandidate {
            mode: AtomicU8::new(0),
            calls: Mutex::new(Vec::new()),
        });
        let fb = LazyLocalFallbackTts::for_test_mocks(
            vec![
                ("kokoro", first.clone() as Arc<dyn Tts>),
                ("matcha_zh_en", second.clone() as Arc<dyn Tts>),
            ],
            1.25,
        );
        assert_eq!(fb.active_model_id(), Some("kokoro"));
        assert!((fb.configured_speed() - 1.25).abs() < 1e-4);

        crate::block_on(async {
            // 1. 优先用首选 kokoro
            let (tx1, mut rx1) = tokio::sync::mpsc::unbounded_channel();
            fb.synthesize_stream("第一句", tx1).await.unwrap();
            assert!(rx1.recv().await.is_some());
            assert_eq!(fb.model_name().as_deref(), Some("kokoro"));
            assert_eq!(first.calls.lock().unwrap().len(), 1);
            assert_eq!(second.calls.lock().unwrap().len(), 0);

            // 2. 半句失败（已发出音频后报错）：不得顺延切换，仍固定在 kokoro
            first.mode.store(1, Ordering::Release);
            let (tx2, _rx2) = tokio::sync::mpsc::unbounded_channel();
            assert!(fb.synthesize_stream("第二句半截失败", tx2).await.is_err());
            assert_eq!(fb.model_name().as_deref(), Some("kokoro"));
            assert_eq!(
                second.calls.lock().unwrap().len(),
                0,
                "已播出一部分音频时不能顺延到下一个模型"
            );

            // 3. 整句失败（未发出任何音频）：顺延到 matcha_zh_en 并固定
            first.mode.store(2, Ordering::Release);
            let (tx3, mut rx3) = tokio::sync::mpsc::unbounded_channel();
            fb.synthesize_stream("第三句整句失败", tx3).await.unwrap();
            assert!(rx3.recv().await.is_some());
            assert_eq!(fb.model_name().as_deref(), Some("matcha_zh_en"));
            assert_eq!(second.calls.lock().unwrap().len(), 1);

            // 4. 顺延成功后，即使原模型恢复正常，本会话后续句子也固定走 matcha_zh_en，不在句间来回换
            first.mode.store(0, Ordering::Release);
            let first_calls_before = first.calls.lock().unwrap().len();
            let (tx4, mut rx4) = tokio::sync::mpsc::unbounded_channel();
            fb.synthesize_stream("第四句保持固定", tx4).await.unwrap();
            assert!(rx4.recv().await.is_some());
            assert_eq!(fb.model_name().as_deref(), Some("matcha_zh_en"));
            assert_eq!(
                first.calls.lock().unwrap().len(),
                first_calls_before,
                "顺延固定后不得再回退试旧模型"
            );
            assert_eq!(second.calls.lock().unwrap().len(), 2);
        });
    }

    #[test]
    fn n150_lazy_fallback_wraps_around_to_candidate_zero_when_pinned_candidate_fails() {
        use super::LazyLocalFallbackTts;
        use moss_voice_providers::{BoxFuture, DiagCategory, Pcm, ProviderError, Tts};
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicU8, Ordering},
        };

        // mode: 0 = 正常, 1 = 流式半句失败, 2 = 整句失败（流式与非流式均失败）
        struct MockCandidate {
            mode: AtomicU8,
            calls: Mutex<Vec<String>>,
        }

        impl Tts for MockCandidate {
            fn synthesize<'a>(
                &'a self,
                text: &'a str,
            ) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
                Box::pin(async move {
                    self.calls.lock().unwrap().push(format!("sync:{text}"));
                    if self.mode.load(Ordering::Acquire) == 0 {
                        Ok(Pcm {
                            samples: vec![100; 240],
                            sample_rate: 24_000,
                        })
                    } else {
                        Err(ProviderError::with_category(
                            DiagCategory::Model,
                            "非流式合成失败",
                        ))
                    }
                })
            }

            fn synthesize_stream<'a>(
                &'a self,
                text: &'a str,
                tx: tokio::sync::mpsc::UnboundedSender<Pcm>,
            ) -> BoxFuture<'a, Result<(), ProviderError>> {
                Box::pin(async move {
                    self.calls.lock().unwrap().push(format!("stream:{text}"));
                    match self.mode.load(Ordering::Acquire) {
                        0 => {
                            let _ = tx.send(Pcm {
                                samples: vec![100; 240],
                                sample_rate: 24_000,
                            });
                            Ok(())
                        }
                        1 => {
                            let _ = tx.send(Pcm {
                                samples: vec![100; 120],
                                sample_rate: 24_000,
                            });
                            Err(ProviderError::with_category(
                                DiagCategory::Model,
                                "流式半句失败",
                            ))
                        }
                        _ => Err(ProviderError::with_category(
                            DiagCategory::Model,
                            "流式整句失败",
                        )),
                    }
                })
            }
        }

        let cand0 = Arc::new(MockCandidate {
            mode: AtomicU8::new(2),
            calls: Mutex::new(Vec::new()),
        });
        let cand1 = Arc::new(MockCandidate {
            mode: AtomicU8::new(0),
            calls: Mutex::new(Vec::new()),
        });
        let fb = LazyLocalFallbackTts::for_test_mocks(
            vec![
                ("kokoro", cand0.clone() as Arc<dyn Tts>),
                ("matcha_zh_en", cand1.clone() as Arc<dyn Tts>),
            ],
            1.0,
        );

        crate::block_on(async {
            // 1. 流式：首选失败 -> 固定到候选 1（matcha_zh_en）
            let (tx1, mut rx1) = tokio::sync::mpsc::unbounded_channel();
            fb.synthesize_stream("第一句", tx1).await.unwrap();
            assert!(rx1.recv().await.is_some());
            assert_eq!(fb.model_name().as_deref(), Some("matcha_zh_en"));

            // 2. 流式半句失败：已发部分音频时仍不得回绕切回候选 0
            cand0.mode.store(0, Ordering::Release);
            cand1.mode.store(1, Ordering::Release);
            let calls0_before = cand0.calls.lock().unwrap().len();
            let (tx2, _rx2) = tokio::sync::mpsc::unbounded_channel();
            assert!(fb.synthesize_stream("半句失败不回绕", tx2).await.is_err());
            assert_eq!(fb.model_name().as_deref(), Some("matcha_zh_en"));
            assert_eq!(cand0.calls.lock().unwrap().len(), calls0_before);

            // 3. 流式：候选 1 整句失败且候选 0 已恢复 -> 重置固定位并回绕到候选 0 成功
            cand1.mode.store(2, Ordering::Release);
            let (tx3, mut rx3) = tokio::sync::mpsc::unbounded_channel();
            fb.synthesize_stream("回绕首选", tx3).await.unwrap();
            assert!(rx3.recv().await.is_some());
            assert_eq!(
                fb.model_name().as_deref(),
                Some("kokoro"),
                "固定候选失败时应重置并回绕到用户所选候选 0"
            );

            // 4. 非流式 synthesize 同样支持固定到候选 1 后再回绕回候选 0
            cand0.mode.store(2, Ordering::Release);
            cand1.mode.store(0, Ordering::Release);
            fb.synthesize("非流式顺延").await.unwrap();
            assert_eq!(fb.model_name().as_deref(), Some("matcha_zh_en"));

            cand0.mode.store(0, Ordering::Release);
            cand1.mode.store(2, Ordering::Release);
            fb.synthesize("非流式回绕").await.unwrap();
            assert_eq!(fb.model_name().as_deref(), Some("kokoro"));
        });
    }

    #[test]
    fn n154_local_primary_tts_excludes_self_and_prioritizes_helper_fallback_models() {
        use super::{FallbackTtsBackend, fallback_candidates_for_settings};
        use moss_voice::settings::BuiltinLocal;
        use std::path::PathBuf;

        let installed = |id: &str| match id {
            "qwen3_tts_1_7b" | "qwen3_tts_0_6b" | "kokoro" | "moss_vits" => {
                Some(PathBuf::from(format!("/fake/models/{id}")))
            }
            _ => None,
        };
        let local = BuiltinLocal {
            tts: true,
            tts_model: "qwen3_tts_1_7b".into(),
            tts_speaker: 0,
            ..BuiltinLocal::default()
        };
        let cands = fallback_candidates_for_settings(&local, false, installed);
        let ids: Vec<&str> = cands.iter().map(|c| c.id).collect();
        assert!(
            !ids.contains(&"qwen3_tts_1_7b"),
            "主用本地合成模型自身不得重复出现在降级候选中：{ids:?}"
        );
        assert!(
            matches!(cands[0].backend, FallbackTtsBackend::Helper(_))
                && matches!(cands[1].backend, FallbackTtsBackend::Helper(_)),
            "轻量 ONNX helper 模型（Kokoro / VITS）应排在另一套重型 Qwen3-TTS 之前：{ids:?}"
        );
        assert!(
            ids.contains(&"kokoro")
                && ids.contains(&"moss_vits")
                && ids.contains(&"qwen3_tts_0_6b"),
            "其余已安装模型均保留作顺延退路：{ids:?}"
        );

        // 无论主合成是 Colab 还是云端，兜底候选都把轻量 Helper 排在最前，3.8 GB 克隆模型垫底
        let installed_with_clone = |id: &str| match id {
            "qwen3_tts_1_7b_clone"
            | "qwen3_tts_1_7b"
            | "qwen3_tts_0_6b"
            | "kokoro"
            | "moss_vits" => Some(PathBuf::from(format!("/fake/models/{id}"))),
            _ => None,
        };
        let colab_cands = fallback_candidates_for_settings(&local, true, installed_with_clone);
        let colab_ids: Vec<&str> = colab_cands.iter().map(|c| c.id).collect();
        assert!(
            matches!(colab_cands[0].backend, FallbackTtsBackend::Helper(_)),
            "Colab 接管时兜底仍应优先轻量 Helper：{colab_ids:?}"
        );
        assert!(
            colab_ids.contains(&"qwen3_tts_1_7b"),
            "Colab 接管时保留本地主模型作顺延退路：{colab_ids:?}"
        );
        assert_eq!(
            colab_ids.last().copied(),
            Some("qwen3_tts_1_7b_clone"),
            "3.8 GB 克隆模型应排在兜底末尾：{colab_ids:?}"
        );

        let cloud_with_clone_pref = BuiltinLocal {
            tts: false,
            tts_model: "qwen3_tts_1_7b_clone".into(),
            tts_speaker: 0,
            ..BuiltinLocal::default()
        };
        let cloud_cands =
            fallback_candidates_for_settings(&cloud_with_clone_pref, false, installed_with_clone);
        assert!(
            matches!(cloud_cands[0].backend, FallbackTtsBackend::Helper(_)),
            "主用云端 TTS 时也不得先拉 3.8 GB 克隆模型兜底：{:?}",
            cloud_cands.iter().map(|c| c.id).collect::<Vec<_>>()
        );
        assert_eq!(
            cloud_cands.last().map(|c| c.id),
            Some("qwen3_tts_1_7b_clone")
        );
    }

    #[test]
    fn fallback_memory_gate_skips_heavy_model_when_ram_tight_and_allows_unknown() {
        use super::fallback_candidate_memory_error;
        let gib = 1024 * 1024 * 1024u64;
        // 1.6 GB 可用内存装不下 3.8 GB 克隆模型：跳过
        let err = fallback_candidate_memory_error(
            "qwen3_tts_1_7b_clone",
            3800 * 1024 * 1024,
            Some(1600 * 1024 * 1024),
        )
        .expect("可用内存不足时应跳过重型兜底模型");
        assert!(err.to_string().contains("可用内存不足"));
        // 内存充足放行
        assert!(
            fallback_candidate_memory_error(
                "qwen3_tts_1_7b_clone",
                3800 * 1024 * 1024,
                Some(6 * gib)
            )
            .is_none()
        );
        // 读不到可用内存按未知放行，不误杀
        assert!(
            fallback_candidate_memory_error("qwen3_tts_1_7b_clone", 3800 * 1024 * 1024, None)
                .is_none()
        );
    }

    #[test]
    fn dead_helper_after_tts_load_error_aborts_start_instead_of_promoting_fallback() {
        use super::allow_helper_tts_fallback_after_load_error;
        assert!(
            !allow_helper_tts_fallback_after_load_error(false, false),
            "helper 已退出时不得降级启动，否则同进程 VAD/ASR 全部失效"
        );
        assert!(
            !allow_helper_tts_fallback_after_load_error(true, true),
            "连贯试跑模式下加载失败应直接报错"
        );
        assert!(
            allow_helper_tts_fallback_after_load_error(true, false),
            "helper 仍存活且非试跑模式时才允许降级到备用本地合成"
        );
    }

    #[test]
    fn prepare_delete_only_waits_on_init_lock_for_matching_fallback_tts_model() {
        use super::LazyLocalFallbackTts;
        use moss_voice_providers::{BoxFuture, Pcm, ProviderError, Tts};
        use std::sync::{Arc, mpsc};
        use std::time::Duration;

        struct NoopTts;
        impl Tts for NoopTts {
            fn synthesize<'a>(
                &'a self,
                _text: &'a str,
            ) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
                Box::pin(async {
                    Ok(Pcm {
                        samples: vec![0; 160],
                        sample_rate: 24_000,
                    })
                })
            }
        }

        let fb = LazyLocalFallbackTts::for_test_mocks(
            vec![
                ("kokoro", Arc::new(NoopTts) as Arc<dyn Tts>),
                ("matcha_zh_en", Arc::new(NoopTts) as Arc<dyn Tts>),
            ],
            1.0,
        );
        {
            let mut state = fb.state.lock().unwrap();
            state.initializing = Some("kokoro");
        }

        let (locked_tx, locked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let holder_fb = fb.clone();
        let holder = std::thread::spawn(move || {
            let _guard = holder_fb.init_lock.lock().unwrap();
            locked_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        });
        locked_rx.recv().unwrap();

        // 1. 删除未在初始化中的候选 matcha_zh_en：立即登记 deleting 并返回，不等 init_lock
        let unrelated_fb = fb.clone();
        let (unrel_tx, unrel_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let guard = unrelated_fb.prepare_delete("matcha_zh_en", false).unwrap();
            assert!(unrelated_fb.is_deleting("matcha_zh_en"));
            drop(guard);
            unrel_tx.send(()).unwrap();
        });
        unrel_rx
            .recv_timeout(Duration::from_millis(200))
            .expect("删除无关兜底 TTS 模型不应阻塞在 init_lock 上");
        assert!(!fb.is_deleting("matcha_zh_en"));

        // 2. 删除正在初始化中的候选 kokoro：必须等待 init_lock 释放后再返回
        let target_fb = fb.clone();
        let (target_tx, target_rx) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let _guard = target_fb.prepare_delete("kokoro", false).unwrap();
            target_tx.send(()).unwrap();
        });
        assert!(
            target_rx.recv_timeout(Duration::from_millis(30)).is_err(),
            "删除正在初始化的候选模型在 init_lock 释放前必须等待"
        );
        release_tx.send(()).unwrap();
        target_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("init_lock 释放后删除等待应立即返回");
        holder.join().unwrap();
        waiter.join().unwrap();
    }
}
