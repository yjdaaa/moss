//! n147 离线合成横评：本机 `127.0.0.1` 调试入口的只读合成控制实现。
//!
//! 严格隔离：
//! - 只读读取当前模型配置与密钥（绝不回显密钥、URL 或本机绝对路径），不修改 `settings.json`；
//! - 不影响任何正在进行的语音会话，不下发设备；
//! - 本地合成全部在独立临时子进程中运行（复用单槽缓存加速同一模型多句横评），
//!   并接入 `enter_in_flight_tts_preview` 卸载门禁；调试开关关闭或服务停止时立即回收子进程。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use moss_voice::local_models::{self, ModelKind, ModelSpec};
use moss_voice_providers::audio_cpp::{AudioCppTts, AudioCppWorker};
use moss_voice_providers::local::{LocalHelper, LocalTts};
use moss_voice_providers::openai::OpenAiTts;
use moss_voice_providers::speech_cpp::{SpeechCppTts, SpeechCppWorker};
use moss_voice_providers::{Pcm, Tts};
use moss_voice_server::{
    DebugTtsBenchControl, DebugTtsBenchError, DebugTtsModelEntry, DebugTtsModelsOverview,
    DebugTtsRoleInfo, DebugTtsSynthOutput, DebugTtsSynthRequest, classify_tts_failure,
};

use super::conversation::{
    FallbackTtsBackend, fallback_candidates_for_settings, helper_tts_engine,
    resolve_model_entry_file,
};
use super::tts_preview::PreviewRunner;
use super::{BuiltinVoice, helper_path};

enum CachedBenchRunner {
    Helper { helper: LocalHelper, speakers: u32 },
    SpeechCpp(SpeechCppWorker),
    AudioCpp(AudioCppWorker),
}

impl CachedBenchRunner {
    fn is_alive(&self) -> bool {
        match self {
            Self::Helper { helper, .. } => helper.is_alive(),
            Self::SpeechCpp(w) => w.is_alive(),
            Self::AudioCpp(worker) => worker.is_alive(),
        }
    }

    fn terminate(&self) {
        match self {
            Self::Helper { helper, .. } => helper.terminate_with_reason("离线合成横评已结束"),
            Self::SpeechCpp(w) => w.terminate_with_reason("离线合成横评已结束"),
            Self::AudioCpp(worker) => worker.terminate_with_reason("离线合成横评已结束"),
        }
    }

    fn as_preview_runner(&self) -> PreviewRunner {
        match self {
            Self::Helper { helper, .. } => PreviewRunner::Helper(helper.clone()),
            Self::SpeechCpp(w) => PreviewRunner::SpeechCpp(w.clone()),
            Self::AudioCpp(worker) => PreviewRunner::AudioCpp(worker.clone()),
        }
    }
}

impl Drop for CachedBenchRunner {
    fn drop(&mut self) {
        self.terminate();
    }
}

struct CachedBenchWorker {
    model_id: &'static str,
    dir: PathBuf,
    runner: CachedBenchRunner,
}

/// 离线合成横评隔离控制器。
///
/// 唯一锁顺序（严禁反向嵌套）：
/// `BuiltinVoice::server` -> `debug_inject` -> `debug_listener` -> `debug_tts_bench` -> `DesktopTtsBenchControl::worker` -> `tts_preview_warmer`。
/// - `worker` 持锁期间只做内存读取、取出或写入（落槽前会经 `preview_guard.is_cancelled()` 短时只读 `tts_preview_warmer`），
///   绝不在持 `worker` 锁时调用 `check_heavy_tts_vram_conflict`、启动子进程或等待子进程退出；
/// - `tts_preview_warmer` 持锁期间绝不获取 `debug_tts_bench` 或 `worker`（`begin_tts_model_delete` 先释放试听锁再调 `drop_model`）；
/// - `drop_model`、`clear_cached_worker`、`stop_cached_worker` 均按 `debug_tts_bench -> worker` 取出旧进程，
///   在释放 `worker` 锁之后再 `drop` 终止子进程。
pub(super) struct DesktopTtsBenchControl {
    builtin: Weak<BuiltinVoice>,
    worker: Mutex<Option<CachedBenchWorker>>,
    stopping: std::sync::atomic::AtomicBool,
}

impl DesktopTtsBenchControl {
    pub(super) fn new(builtin: Weak<BuiltinVoice>) -> Self {
        Self {
            builtin,
            worker: Mutex::new(None),
            stopping: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub(super) fn drop_model(&self, model_id: &str) {
        let dropped = self.worker.lock().ok().and_then(|mut slot| {
            if slot.as_ref().is_some_and(|w| w.model_id == model_id) {
                slot.take()
            } else {
                None
            }
        });
        drop(dropped);
    }

    /// 仅在内置语音服务停止时调用：永久标记 `stopping` 并回收缓存子进程（关调试开关请用 [`Self::clear_cached_worker`]）。
    pub(super) fn stop_cached_worker(&self) -> bool {
        self.stopping
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.clear_cached_worker()
    }

    /// 关闭调试开关或重置横评缓存时调用：仅回收缓存子进程（在 `worker` 锁外终止），绝不置 `stopping` 标志。
    pub(super) fn clear_cached_worker(&self) -> bool {
        let dropped = self.worker.lock().ok().and_then(|mut slot| slot.take());
        let had = dropped.is_some();
        drop(dropped);
        had
    }

    #[cfg(test)]
    pub(super) fn is_stopping_for_test(&self) -> bool {
        self.stopping.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 离线横评单槽缓存里是否正运行着重型 GPU 合成子进程（Qwen3-TTS / 声音克隆），用于防显存冲突。
    pub(super) fn has_alive_heavy_worker(&self) -> bool {
        self.worker.lock().ok().is_some_and(|slot| {
            slot.as_ref().is_some_and(|w| {
                matches!(
                    w.runner,
                    CachedBenchRunner::SpeechCpp(_) | CachedBenchRunner::AudioCpp(_)
                ) && w.runner.is_alive()
            })
        })
    }

    #[cfg(test)]
    pub(super) fn lock_worker_for_test(&self) -> BenchWorkerLockGuard<'_> {
        BenchWorkerLockGuard(self.worker.lock().unwrap())
    }
}

#[cfg(test)]
pub(super) struct BenchWorkerLockGuard<'a>(
    #[allow(dead_code)] std::sync::MutexGuard<'a, Option<CachedBenchWorker>>,
);

impl DesktopTtsBenchControl {
    fn upgrade(&self) -> Result<Arc<BuiltinVoice>, DebugTtsBenchError> {
        self.builtin.upgrade().ok_or_else(|| {
            DebugTtsBenchError::new(503, "builtin_unavailable", "内置语音宿主已停止")
        })
    }

    fn speaker_label(spec: &ModelSpec, speaker: i32) -> String {
        if spec.engine.uses_audiocpp_runtime() {
            return "本地声音克隆参考音色".to_owned();
        }
        if let Some(meta) = moss_voice::tts_voices::tts_speaker_meta(spec.id, speaker) {
            return format!("{} · {}", meta.id, meta.name);
        }
        format!("音色 {speaker}")
    }

    fn candidate_speaker_for(spec: &ModelSpec, local: &moss_voice::settings::BuiltinLocal) -> i32 {
        let is_preferred = local.tts_model == spec.id;
        let default_speaker = spec.voices.map(|v| v.default).unwrap_or(0);
        let out_of_range = spec
            .voices
            .is_some_and(|v| local.tts_speaker < 0 || local.tts_speaker > v.max);
        if !is_preferred
            || out_of_range
            || (spec.id == "kokoro" && !(45..=52).contains(&local.tts_speaker))
            || (spec.id == "kokoro_v11" && !(3..=102).contains(&local.tts_speaker))
        {
            default_speaker
        } else {
            local.tts_speaker
        }
    }

    fn resolve_active_fallback_id(
        builtin: &BuiltinVoice,
        local: &moss_voice::settings::BuiltinLocal,
        colab_active: bool,
    ) -> Option<&'static str> {
        if let Some(active) = builtin
            .fallback_tts
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|fb| fb.active_model_id()))
        {
            return Some(active);
        }
        let helper_ready = helper_path().is_some_and(|p| p.is_file());
        let speech_ready =
            moss_voice::speech_cpp::resolve_speech_binary(builtin.models.speech_runtime_root())
                .is_some();
        let audiocpp_ready =
            moss_voice::audio_cpp::resolve_audiocpp_binary(builtin.models.audiocpp_runtime_root())
                .is_some()
                && (builtin.clone_voice_ref_resolver())().is_ok();
        fallback_candidates_for_settings(local, colab_active, |id| {
            builtin.models.path_if_installed(id)
        })
        .into_iter()
        .find(|cand| match &cand.backend {
            FallbackTtsBackend::Helper(_) => helper_ready,
            FallbackTtsBackend::SpeechCpp { .. } => speech_ready,
            FallbackTtsBackend::AudioCpp { .. } => audiocpp_ready,
            #[cfg(test)]
            FallbackTtsBackend::Mock(_) => true,
        })
        .map(|cand| cand.id)
    }

    /// 返回 `(tts, label, kind, voice, speed, is_free)`。
    /// 其中 `is_free` 仅在明确免费协议（`EdgeTts`）时为 `true`，`LocalGateway` 等无法确认计费的协议按收费处理。
    fn build_cloud_tts(
        builtin: &BuiltinVoice,
        settings: &moss_voice::settings::VoiceSettings,
        speed_override: Option<f32>,
    ) -> Result<(Arc<dyn Tts>, String, String, String, f32, bool), DebugTtsBenchError> {
        let colab = builtin.active_colab(settings).map_err(|e| {
            DebugTtsBenchError::new(
                400,
                "cloud_tts_invalid",
                format!("Colab 配置无效：{}", e.message),
            )
        })?;
        if let Some((c, c_key)) = colab {
            let speed = speed_override.unwrap_or(c.tts_speed).clamp(0.5, 2.0);
            let tts = OpenAiTts::new(&c.url, &c_key, &c.tts_model, &c.tts_voice, speed)
                .and_then(OpenAiTts::without_http_retries)
                .map_err(|e| {
                    DebugTtsBenchError::new(400, "cloud_tts_invalid", e.to_string())
                        .with_category(classify_tts_failure(&e).as_str())
                })?;
            return Ok((
                Arc::new(tts),
                format!("Colab 合成（{}）", c.tts_model),
                "colab".to_owned(),
                c.tts_voice,
                speed,
                false,
            ));
        }
        match builtin.resolve_cloud_voice_tts_detailed(speed_override, true) {
            Ok(Some(resolved)) => {
                // 使用同一次账本解析结果判断免计费，彻底消除两次读库之间的 TOCTOU
                let is_free = resolved.protocol
                    == moss_ai_protocol::registry::ProviderProtocolFamily::EdgeTts;
                Ok((
                    resolved.tts,
                    resolved.bench_label,
                    "cloud".to_owned(),
                    resolved.voice,
                    resolved.speed,
                    is_free,
                ))
            }
            Ok(None) => Err(DebugTtsBenchError::new(
                404,
                "cloud_tts_unconfigured",
                "未配置云端语音合成模型",
            )),
            Err(err) => Err(DebugTtsBenchError::new(err.status, err.code, err.message)),
        }
    }

    fn build_tts_from_runner(
        builtin: &BuiltinVoice,
        spec: &'static ModelSpec,
        runner: &CachedBenchRunner,
        speaker: i32,
        effective_speed: f32,
    ) -> (PreviewRunner, Arc<dyn Tts>, String) {
        let preview_runner = runner.as_preview_runner();
        let (tts, voice_label): (Arc<dyn Tts>, String) = match runner {
            CachedBenchRunner::Helper { helper, speakers } => {
                let clamped_speaker = if *speakers > 1 {
                    let default_sp = spec.voices.map(|v| v.default).unwrap_or(0);
                    if speaker >= 0 && (speaker as u32) < *speakers {
                        speaker
                    } else {
                        default_sp.clamp(0, (*speakers as i32) - 1)
                    }
                } else {
                    0
                };
                let tts: Arc<dyn Tts> = Arc::new(LocalTts {
                    helper: helper.clone(),
                    speaker: clamped_speaker,
                    speed: effective_speed,
                });
                (tts, Self::speaker_label(spec, clamped_speaker))
            }
            CachedBenchRunner::SpeechCpp(worker) => {
                let voice = moss_voice::tts_voices::qwen3_tts_voice_slug(speaker).to_owned();
                let instructions =
                    moss_voice::tts_voices::speech_tts_instructions(spec, effective_speed)
                        .to_owned();
                let tts: Arc<dyn Tts> = Arc::new(SpeechCppTts {
                    worker: worker.clone(),
                    voice,
                    instructions,
                });
                (tts, Self::speaker_label(spec, speaker))
            }
            CachedBenchRunner::AudioCpp(worker) => {
                let tts: Arc<dyn Tts> = Arc::new(AudioCppTts {
                    worker: worker.clone(),
                    resolve_ref: builtin.clone_voice_ref_resolver(),
                });
                (tts, Self::speaker_label(spec, 0))
            }
        };
        (preview_runner, tts, voice_label)
    }

    fn build_local_tts(
        &self,
        builtin: &BuiltinVoice,
        spec: &'static ModelSpec,
        speaker: i32,
        requested_speed: f32,
        preview_guard: &super::tts_preview::TtsInFlightPreviewGuard<'_>,
        cancel_rx: &tokio::sync::watch::Receiver<bool>,
    ) -> Result<(Arc<dyn Tts>, String, f32), DebugTtsBenchError> {
        let Some(dir) = builtin.models.path_if_installed(spec.id) else {
            return Err(DebugTtsBenchError::new(
                404,
                "local_tts_not_installed",
                format!("本地合成模型 {} 尚未安装", spec.label),
            ));
        };
        let effective_speed = if spec.tts_speed_adjustable() == Some(true) {
            requested_speed.clamp(0.5, 2.0)
        } else {
            1.0
        };
        let root = builtin.models.root_for(spec.id);

        // 1. 仅短暂持 worker 叶锁：命中同款存活进程直接克隆句柄返回；否则取出旧进程并在锁外释放。
        let old_worker = {
            let mut slot = self
                .worker
                .lock()
                .map_err(|_| DebugTtsBenchError::new(500, "bench_lock_failed", "横评合成锁异常"))?;
            let reusable = slot
                .as_ref()
                .is_some_and(|w| w.model_id == spec.id && w.dir == dir && w.runner.is_alive());
            if reusable {
                let cached = slot.as_ref().expect("reusable checked");
                let (preview_runner, tts, voice_label) = Self::build_tts_from_runner(
                    builtin,
                    spec,
                    &cached.runner,
                    speaker,
                    effective_speed,
                );
                drop(slot);
                preview_guard
                    .attach_helper(preview_runner)
                    .map_err(|e| DebugTtsBenchError::new(e.status, e.code, e.message))?;
                return Ok((tts, voice_label, effective_speed));
            }
            slot.take()
        };
        // 先在 worker 锁外终止横评自己的旧进程，避免换模型时误拦自己，并保证后续显存检查绝不自死锁。
        drop(old_worker);

        // 2. 在未持有 worker 锁的前提下执行真实显存冲突检查（遵循 debug_tts_bench -> worker 唯一锁序）。
        if spec.engine.uses_audiocpp_runtime() {
            let model_file = resolve_model_entry_file(&dir, spec);
            let voice_dir = moss_voice::audio_cpp::clone_voices_dir(&builtin.local_clone_root());
            builtin
                .check_heavy_tts_vram_conflict(super::conversation::HeavyTtsRequest::AudioCpp(
                    &model_file,
                    &voice_dir,
                ))
                .map_err(|e| DebugTtsBenchError::new(e.status, e.code, e.message))?;
        } else if spec.engine.uses_speech_runtime() {
            let model_file = resolve_model_entry_file(&dir, spec);
            builtin
                .check_heavy_tts_vram_conflict(super::conversation::HeavyTtsRequest::SpeechCpp(
                    &model_file,
                ))
                .map_err(|e| DebugTtsBenchError::new(e.status, e.code, e.message))?;
        }

        // 3. 在 worker 锁外启动新子进程，避免模型加载阻塞 drop_model / clear_cached_worker / has_alive_heavy_worker。
        let is_aborted = || {
            preview_guard.is_cancelled()
                || *cancel_rx.borrow()
                || self.stopping.load(std::sync::atomic::Ordering::SeqCst)
        };
        if is_aborted() {
            return Err(DebugTtsBenchError::new(
                409,
                "test_cancelled",
                "调试开关已关闭或测试已取消",
            ));
        }
        let runner = if spec.engine.uses_audiocpp_runtime() {
            let voice_dir = moss_voice::audio_cpp::clone_voices_dir(&builtin.local_clone_root());
            (builtin.clone_voice_ref_resolver())().map_err(|e| {
                DebugTtsBenchError::new(
                    409,
                    "clone_voice_missing",
                    format!("声音克隆模型缺少参考录音：{e}"),
                )
            })?;
            let exe = moss_voice::audio_cpp::resolve_audiocpp_binary(root).ok_or_else(|| {
                DebugTtsBenchError::new(
                    409,
                    "local_runtime_missing",
                    "未找到声音克隆推理引擎 audiocpp_server",
                )
            })?;
            let backend = moss_voice::audio_cpp::recommended_audiocpp_backend(&exe);
            let model_file = resolve_model_entry_file(&dir, spec);
            let worker = AudioCppWorker::spawn_as_cancellable(
                &exe,
                &model_file,
                &voice_dir,
                backend,
                "离线合成横评程序",
                &is_aborted,
            )
            .map_err(|e| {
                DebugTtsBenchError::new(500, "local_tts_load_failed", format!("加载失败：{e}"))
            })?;
            CachedBenchRunner::AudioCpp(worker)
        } else if spec.engine.uses_speech_runtime() {
            let exe = moss_voice::speech_cpp::resolve_speech_binary(root).ok_or_else(|| {
                DebugTtsBenchError::new(
                    409,
                    "local_runtime_missing",
                    "未找到 Qwen3-TTS 推理引擎 speech",
                )
            })?;
            let model_file = resolve_model_entry_file(&dir, spec);
            let worker = SpeechCppWorker::spawn_as_cancellable(
                &exe,
                &model_file,
                "离线合成横评程序",
                &is_aborted,
            )
            .map_err(|e| {
                DebugTtsBenchError::new(500, "local_tts_load_failed", format!("加载失败：{e}"))
            })?;
            CachedBenchRunner::SpeechCpp(worker)
        } else {
            let exe = helper_path().filter(|p| p.is_file()).ok_or_else(|| {
                DebugTtsBenchError::new(
                    409,
                    "local_helper_missing",
                    "未找到本地模型辅助程序 moss-voice-local",
                )
            })?;
            let engine = helper_tts_engine(spec.engine).ok_or_else(|| {
                DebugTtsBenchError::new(
                    400,
                    "unsupported_tts_engine",
                    format!("不支持的本地合成引擎：{}", spec.label),
                )
            })?;
            let helper = LocalHelper::spawn_as(&exe, "离线合成横评程序").map_err(|e| {
                DebugTtsBenchError::new(500, "local_helper_failed", format!("启动失败：{e}"))
            })?;
            let info = helper.load_tts(&dir, engine).map_err(|e| {
                helper.terminate();
                DebugTtsBenchError::new(500, "local_tts_load_failed", format!("加载失败：{e}"))
            })?;
            CachedBenchRunner::Helper {
                helper,
                speakers: info.speakers,
            }
        };

        let (preview_runner, tts, voice_label) =
            Self::build_tts_from_runner(builtin, spec, &runner, speaker, effective_speed);

        // 4. 短暂持 worker 锁落槽，落槽前复核未取消/未停服；若已取消则在锁外立即终止新进程。
        let replaced_or_aborted = {
            let mut slot = self
                .worker
                .lock()
                .map_err(|_| DebugTtsBenchError::new(500, "bench_lock_failed", "横评合成锁异常"))?;
            if is_aborted() {
                drop(slot);
                drop(runner);
                return Err(DebugTtsBenchError::new(
                    409,
                    "test_cancelled",
                    "调试开关已关闭或测试已取消",
                ));
            }
            slot.replace(CachedBenchWorker {
                model_id: spec.id,
                dir,
                runner,
            })
        };
        drop(replaced_or_aborted);

        preview_guard
            .attach_helper(preview_runner)
            .map_err(|e| DebugTtsBenchError::new(e.status, e.code, e.message))?;
        Ok((tts, voice_label, effective_speed))
    }

    fn run_stream_synth(
        tts: Arc<dyn Tts>,
        text: &str,
        mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(Vec<i16>, u32, u64, u64, bool), DebugTtsBenchError> {
        if *cancel_rx.borrow() {
            return Err(DebugTtsBenchError::new(
                409,
                "test_cancelled",
                "调试开关已关闭或客户端已断开，合成已取消",
            ));
        }
        let input = text.to_owned();
        crate::block_on(async move {
            if *cancel_rx.borrow() {
                return Err(DebugTtsBenchError::new(
                    409,
                    "test_cancelled",
                    "调试开关已关闭或客户端已断开，合成已取消",
                ));
            }
            let started = Instant::now();
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Pcm>();
            let synth_tts = tts.clone();
            let synth_text = input.clone();
            let handle =
                tokio::spawn(async move { synth_tts.synthesize_stream(&synth_text, tx).await });
            let mut samples = Vec::new();
            let mut sample_rate = 0u32;
            let mut first_chunk_ms: Option<u64> = None;
            let mut rate_changed = false;
            loop {
                if *cancel_rx.borrow() {
                    handle.abort();
                    return Err(DebugTtsBenchError::new(
                        409,
                        "test_cancelled",
                        "调试开关已关闭或测试已取消",
                    ));
                }
                tokio::select! {
                    biased;
                    changed = cancel_rx.changed() => {
                        if changed.is_ok() && *cancel_rx.borrow() {
                            handle.abort();
                            return Err(DebugTtsBenchError::new(
                                409,
                                "test_cancelled",
                                "调试开关已关闭或测试已取消",
                            ));
                        }
                    }
                    chunk = rx.recv() => {
                        let Some(chunk) = chunk else {
                            break;
                        };
                        if chunk.samples.is_empty() || chunk.sample_rate == 0 {
                            continue;
                        }
                        if first_chunk_ms.is_none() {
                            first_chunk_ms = Some(started.elapsed().as_millis() as u64);
                        }
                        if sample_rate == 0 {
                            sample_rate = chunk.sample_rate;
                        } else if chunk.sample_rate != sample_rate {
                            rate_changed = true;
                            sample_rate = chunk.sample_rate;
                        }
                        samples.extend_from_slice(&chunk.samples);
                    }
                }
            }
            let synth_res = handle.await.map_err(|_| {
                DebugTtsBenchError::new(500, "tts_task_aborted", "离线合成任务异常中断")
            })?;
            if let Err(err) = synth_res {
                let cat = classify_tts_failure(&err);
                return Err(
                    DebugTtsBenchError::new(502, "tts_synth_failed", err.to_string())
                        .with_category(cat.as_str()),
                );
            }
            let total_ms = started.elapsed().as_millis() as u64;
            let first_ms = first_chunk_ms.unwrap_or(total_ms);
            Ok((samples, sample_rate, first_ms, total_ms, rate_changed))
        })
    }
}

impl DebugTtsBenchControl for DesktopTtsBenchControl {
    fn list_models(&self) -> Result<DebugTtsModelsOverview, DebugTtsBenchError> {
        let builtin = self.upgrade()?;
        let settings = builtin.settings();
        let local = &settings.builtin_local;
        let colab = builtin.active_colab(&settings).ok().flatten();
        let tts_registry =
            builtin.inspect_voice_slot_binding(moss_ai_protocol::registry::ModelSlotKind::VoiceTts);
        let fallback_speed = builtin
            .effective_fallback_tts_speed_with_registry(local, colab.as_ref().map(|(c, _)| c));
        let active_fallback_id = Self::resolve_active_fallback_id(&builtin, local, colab.is_some());

        let primary_local_id = if colab.is_none() && local.tts {
            local_models::spec_of(&local.tts_model, ModelKind::Tts).map(|s| s.id)
        } else {
            None
        };

        let primary = if let Some((c, _)) = &colab {
            Some(DebugTtsRoleInfo {
                id: "cloud".to_owned(),
                label: format!("Colab 合成（{}）", c.tts_model),
                kind: "colab".to_owned(),
                provider: "colab".to_owned(),
                model: c.tts_model.clone(),
                voice: c.tts_voice.clone(),
                speed: c.tts_speed.clamp(0.5, 2.0),
                speed_adjustable: true,
            })
        } else if let Some(spec) =
            primary_local_id.and_then(|id| local_models::spec_of(id, ModelKind::Tts))
        {
            let speaker = Self::candidate_speaker_for(spec, local);
            let adj = spec.tts_speed_adjustable().unwrap_or(false);
            Some(DebugTtsRoleInfo {
                id: spec.id.to_owned(),
                label: spec.label.to_owned(),
                kind: "local".to_owned(),
                provider: "local".to_owned(),
                model: spec.id.to_owned(),
                voice: Self::speaker_label(spec, speaker),
                speed: if adj {
                    local.tts_speed.clamp(0.5, 2.0)
                } else {
                    1.0
                },
                speed_adjustable: adj,
            })
        } else {
            match &tts_registry {
                Ok(laser_runtime::provider_registry::SlotBindingInspection::RegistryRef {
                    provider_id,
                    provider_name,
                    protocol,
                    model_id,
                    extras,
                    ..
                }) => {
                    let default_voice =
                        super::registry_bridge::default_registry_tts_voice(*protocol);
                    let voice = extras
                        .voice
                        .as_deref()
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .unwrap_or(default_voice)
                        .to_owned();
                    let speed = extras.speed.unwrap_or(1.0).clamp(0.5, 2.0);
                    let safe_name =
                        super::ai_test::sanitize_debug_provider_name(provider_name, provider_id);
                    Some(DebugTtsRoleInfo {
                        id: "cloud".to_owned(),
                        label: format!("云端合成（{safe_name} / {model_id}）"),
                        kind: "cloud".to_owned(),
                        provider: protocol.as_str().to_owned(),
                        model: model_id.clone(),
                        voice,
                        speed,
                        speed_adjustable: true,
                    })
                }
                Ok(laser_runtime::provider_registry::SlotBindingInspection::Unbound { .. })
                | Err(_) => None,
            }
        };

        let fallback = active_fallback_id
            .and_then(|id| local_models::spec_of(id, ModelKind::Tts))
            .map(|spec| {
                let speaker = Self::candidate_speaker_for(spec, local);
                let adj = spec.tts_speed_adjustable().unwrap_or(false);
                let speed = builtin
                    .fallback_tts
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|fb| fb.configured_speed()))
                    .unwrap_or(fallback_speed);
                DebugTtsRoleInfo {
                    id: spec.id.to_owned(),
                    label: spec.label.to_owned(),
                    kind: "local".to_owned(),
                    provider: "local".to_owned(),
                    model: spec.id.to_owned(),
                    voice: Self::speaker_label(spec, speaker),
                    speed: if adj { speed.clamp(0.5, 2.0) } else { 1.0 },
                    speed_adjustable: adj,
                }
            });

        let helper_ready = helper_path().is_some_and(|p| p.is_file());
        let clone_ref_ok = (builtin.clone_voice_ref_resolver())().is_ok();
        let mut models = Vec::new();
        for spec in local_models::CATALOG
            .iter()
            .filter(|spec| spec.kind == ModelKind::Tts)
        {
            let installed = builtin.models.path_if_installed(spec.id).is_some();
            let root = builtin.models.root_for(spec.id);
            let (ready, reason) = if !installed {
                (false, Some("未安装".to_owned()))
            } else if spec.engine.uses_audiocpp_runtime() {
                if moss_voice::audio_cpp::resolve_audiocpp_binary(root).is_none() {
                    (false, Some("缺少 audiocpp_server 推理引擎".to_owned()))
                } else if !clone_ref_ok {
                    (false, Some("尚未上传声音克隆参考录音".to_owned()))
                } else {
                    (true, None)
                }
            } else if spec.engine.uses_speech_runtime() {
                if moss_voice::speech_cpp::resolve_speech_binary(root).is_none() {
                    (false, Some("缺少 Qwen3-TTS 推理引擎 speech".to_owned()))
                } else {
                    (true, None)
                }
            } else if !helper_ready {
                (false, Some("缺少本地辅助程序 moss-voice-local".to_owned()))
            } else {
                (true, None)
            };
            let speaker = Self::candidate_speaker_for(spec, local);
            let adj = spec.tts_speed_adjustable().unwrap_or(false);
            let target_speed = if primary_local_id == Some(spec.id) {
                local.tts_speed.clamp(0.5, 2.0)
            } else {
                fallback_speed
            };
            models.push(DebugTtsModelEntry {
                id: spec.id.to_owned(),
                label: spec.label.to_owned(),
                kind: "local".to_owned(),
                provider: "local".to_owned(),
                installed,
                ready,
                reason,
                voice: Self::speaker_label(spec, speaker),
                speed: if adj { target_speed } else { 1.0 },
                speed_adjustable: adj,
                is_primary: primary_local_id == Some(spec.id),
                is_fallback: active_fallback_id == Some(spec.id),
                paid: false,
            });
        }

        if let Some((c, _)) = &colab {
            models.push(DebugTtsModelEntry {
                id: "cloud".to_owned(),
                label: format!("Colab 合成（{}）", c.tts_model),
                kind: "colab".to_owned(),
                provider: "colab".to_owned(),
                installed: true,
                ready: true,
                reason: None,
                voice: c.tts_voice.clone(),
                speed: c.tts_speed.clamp(0.5, 2.0),
                speed_adjustable: true,
                is_primary: true,
                is_fallback: false,
                paid: true,
            });
        } else {
            match &tts_registry {
                Ok(laser_runtime::provider_registry::SlotBindingInspection::RegistryRef {
                    provider_id,
                    provider_name,
                    protocol,
                    model_id,
                    extras,
                    valid,
                    reason,
                    ..
                }) => {
                    let default_voice =
                        super::registry_bridge::default_registry_tts_voice(*protocol);
                    let voice = extras
                        .voice
                        .as_deref()
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .unwrap_or(default_voice)
                        .to_owned();
                    let speed = extras.speed.unwrap_or(1.0).clamp(0.5, 2.0);
                    let outbound_err = if *valid {
                        builtin
                            .resolve_cloud_voice_tts_with_speed(None)
                            .err()
                            .map(|e| e.message)
                    } else {
                        reason
                            .clone()
                            .or_else(|| Some("统一账本语音合成槽已失效".to_owned()))
                    };
                    let ready = *valid && outbound_err.is_none();
                    let safe_name =
                        super::ai_test::sanitize_debug_provider_name(provider_name, provider_id);
                    models.push(DebugTtsModelEntry {
                        id: "cloud".to_owned(),
                        label: format!("云端合成（{safe_name} / {model_id}）"),
                        kind: "cloud".to_owned(),
                        provider: protocol.as_str().to_owned(),
                        installed: true,
                        ready,
                        reason: (!ready).then(|| {
                            super::ai_test::scrub_and_truncate_debug_text(
                                &outbound_err
                                    .unwrap_or_else(|| "统一账本语音合成槽已失效".to_owned()),
                                240,
                            )
                        }),
                        voice,
                        speed,
                        speed_adjustable: true,
                        is_primary: !local.tts,
                        is_fallback: false,
                        paid: *protocol
                            != moss_ai_protocol::registry::ProviderProtocolFamily::EdgeTts,
                    });
                }
                Err(err) => {
                    models.push(DebugTtsModelEntry {
                        id: "cloud".to_owned(),
                        label: "云端合成（统一账本异常）".to_owned(),
                        kind: "cloud".to_owned(),
                        provider: "registry".to_owned(),
                        installed: true,
                        ready: false,
                        reason: Some(super::ai_test::scrub_and_truncate_debug_text(
                            &err.message,
                            240,
                        )),
                        voice: String::new(),
                        speed: 1.0,
                        speed_adjustable: true,
                        is_primary: !local.tts,
                        is_fallback: false,
                        paid: true,
                    });
                }
                Ok(laser_runtime::provider_registry::SlotBindingInspection::Unbound { .. }) => {}
            }
        }

        Ok(DebugTtsModelsOverview {
            primary,
            fallback,
            models,
        })
    }

    fn synthesize(
        &self,
        req: DebugTtsSynthRequest,
    ) -> Result<DebugTtsSynthOutput, DebugTtsBenchError> {
        self.synthesize_inner(req).map_err(|mut err| {
            err.message = super::ai_test::scrub_and_truncate_debug_text(&err.message, 240);
            err
        })
    }

    fn reset_workers(&self) {
        let _ = self.clear_cached_worker();
    }
}

impl DesktopTtsBenchControl {
    fn synthesize_inner(
        &self,
        req: DebugTtsSynthRequest,
    ) -> Result<DebugTtsSynthOutput, DebugTtsBenchError> {
        let builtin = self.upgrade()?;
        let settings = builtin.settings();
        let local = &settings.builtin_local;
        let colab = builtin.active_colab(&settings).ok().flatten();
        let fallback_speed = builtin
            .effective_fallback_tts_speed_with_registry(local, colab.as_ref().map(|(c, _)| c));

        let resolved_id: String = match req.model_id.as_str() {
            "primary" => {
                if colab.is_some() || !local.tts {
                    return Err(DebugTtsBenchError::new(
                        403,
                        "cloud_tts_requires_explicit_model",
                        "当前主合成为付费云端或 Colab 模型，禁止通过 primary 别名隐式调用；如已征得用户同意，请显式传入 model_id: \"cloud\"",
                    ));
                }
                local.tts_model.clone()
            }
            "fallback" => Self::resolve_active_fallback_id(&builtin, local, colab.is_some())
                .ok_or_else(|| {
                    DebugTtsBenchError::new(
                        404,
                        "fallback_tts_unavailable",
                        "当前没有可用的本地兜底合成模型",
                    )
                })?
                .to_owned(),
            other => other.to_owned(),
        };

        // 统一公共会话入口：核对令牌代次 + 单飞互斥 + 激光/真实对话互斥 + 原子登记同代取消通道（含 HTTP 断连取消）
        let session = match (req.cancel_tx, req.cancel_rx) {
            (Some(cancel_tx), Some(cancel_rx)) => {
                builtin.begin_debug_test_session_with_cancel(req.auth, cancel_tx, cancel_rx)
            }
            _ => builtin.begin_debug_test_session(req.auth),
        }
        .map_err(|reject| {
            DebugTtsBenchError::new(reject.http_status, reject.code, reject.message)
                .with_next_step(reject.next_step, reject.retryable)
        })?;
        let cancel_rx = session.cancel_rx();
        if *cancel_rx.borrow() {
            return Err(DebugTtsBenchError::new(
                409,
                "test_cancelled",
                "调试开关已关闭或客户端已断开，合成已取消",
            ));
        }

        if resolved_id == "cloud" {
            // 先构造客户端（纯本地读配置与校验，0 次网络请求），避免未配置/已停用时误报缺 accept_cost 或误扣配额。
            let (tts, label, kind, voice, speed, is_free) =
                Self::build_cloud_tts(&builtin, &settings, req.speed)?;
            if *cancel_rx.borrow() {
                return Err(DebugTtsBenchError::new(
                    409,
                    "test_cancelled",
                    "调试开关已关闭或客户端已断开，合成已取消",
                ));
            }
            if !is_free {
                if !req.accept_cost {
                    return Err(DebugTtsBenchError::new(
                        403,
                        "cost_not_accepted",
                        "云端语音合成可能产生上游费用，须显式传 accept_cost: true 后才能执行",
                    )
                    .with_next_step(
                        "征得用户同意后，传入 accept_cost: true（或使用 tts-bench.mjs --models cloud）重试。",
                        false,
                    ));
                }
                let _quota = session.reserve_quota(1).map_err(|reject| {
                    DebugTtsBenchError::new(reject.http_status, reject.code, reject.message)
                        .with_next_step(reject.next_step, reject.retryable)
                })?;
            }
            if *cancel_rx.borrow() {
                return Err(DebugTtsBenchError::new(
                    409,
                    "test_cancelled",
                    "调试开关已关闭或客户端已断开，合成已取消",
                ));
            }
            let (samples, sample_rate, first_chunk_ms, total_ms, rate_changed) =
                Self::run_stream_synth(tts, &req.text, cancel_rx)?;
            return Ok(DebugTtsSynthOutput {
                model_id: "cloud".to_owned(),
                label,
                kind,
                voice,
                speed,
                sample_rate,
                first_chunk_ms,
                total_ms,
                rate_changed,
                samples,
            });
        }

        let spec = local_models::spec_of(&resolved_id, ModelKind::Tts).ok_or_else(|| {
            DebugTtsBenchError::new(
                404,
                "unknown_tts_model",
                format!("不支持的合成模型：{resolved_id}"),
            )
        })?;
        if builtin.is_tts_warmup_blocked(spec.id) {
            return Err(DebugTtsBenchError::new(
                409,
                "local_tts_busy",
                "该本地合成模型正在卸载或宿主正在关闭",
            ));
        }
        let preview_guard = builtin
            .enter_in_flight_tts_preview(spec.id)
            .map_err(|e| DebugTtsBenchError::new(e.status, e.code, e.message))?;
        let speaker = req
            .speaker
            .unwrap_or_else(|| Self::candidate_speaker_for(spec, local));
        let requested_speed = req.speed.unwrap_or_else(|| {
            if local.tts && local.tts_model == spec.id && colab.is_none() {
                local.tts_speed
            } else {
                fallback_speed
            }
        });
        let (tts, voice_label, effective_speed) = self.build_local_tts(
            &builtin,
            spec,
            speaker,
            requested_speed,
            &preview_guard,
            &cancel_rx,
        )?;
        let synth_res = Self::run_stream_synth(tts, &req.text, cancel_rx);
        if synth_res.is_ok() && !preview_guard.is_cancelled() {
            preview_guard.detach_helper();
        } else {
            self.drop_model(spec.id);
        }
        let (samples, sample_rate, first_chunk_ms, total_ms, rate_changed) = synth_res?;
        Ok(DebugTtsSynthOutput {
            model_id: spec.id.to_owned(),
            label: spec.label.to_owned(),
            kind: "local".to_owned(),
            voice: voice_label,
            speed: effective_speed,
            sample_rate,
            first_chunk_ms,
            total_ms,
            rate_changed,
            samples,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::init;
    use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};

    #[test]
    fn list_models_exposes_primary_fallback_and_never_leaks_secret_or_paths() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        let fake_secret = "dummy-cloud-tts-credential-n147";
        let settings_file = builtin.host.runtime_root.path.join("settings.json");
        let mut st = moss_voice::settings::load(&settings_file);
        st.builtin_local.tts = false;
        moss_voice::settings::save(&settings_file, &st).unwrap();
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::DoubaoWs,
            "wss://openspeech.example.invalid/api/v3/tts/bidirection",
            Some(fake_secret),
            "seed-tts-2.0",
            SlotExtras {
                voice: Some("zh_female_test".into()),
                speed: Some(1.3),
                ..Default::default()
            },
        );

        let ctrl = DesktopTtsBenchControl::new(Arc::downgrade(&builtin));
        let overview = ctrl.list_models().unwrap();
        let serialized = serde_json::to_string(&overview).unwrap();

        assert!(
            !serialized.contains(fake_secret),
            "模型清单绝不能泄露云端密钥"
        );
        assert!(
            !serialized.contains(&temp.path().to_string_lossy().to_string()),
            "模型清单绝不能泄露本机运行目录绝对路径"
        );
        assert!(
            !serialized.contains("openspeech.example.invalid"),
            "模型清单绝不能泄露完整服务端 URL"
        );
        let primary = overview.primary.expect("应返回云端主合成信息");
        assert_eq!(primary.id, "cloud");
        assert_eq!(primary.kind, "cloud");
        assert_eq!(primary.provider, "doubao_ws");
        assert!((primary.speed - 1.3).abs() < 1e-4);
        assert!(
            overview
                .models
                .iter()
                .any(|m| m.id == "cloud" && m.paid && m.ready),
            "已填密钥的云端模型应标为 paid=true, ready=true"
        );
        assert!(
            overview
                .models
                .iter()
                .any(|m| m.id == "kokoro" && m.kind == "local" && !m.paid),
            "本地合成模型应标为 paid=false"
        );
    }

    #[test]
    fn n150_primary_alias_rejects_paid_cloud_tts_unless_explicitly_named() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        let settings_file = builtin.host.runtime_root.path.join("settings.json");
        let mut st = moss_voice::settings::load(&settings_file);
        st.builtin_local.tts = false;
        moss_voice::settings::save(&settings_file, &st).unwrap();
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::DoubaoWs,
            "wss://openspeech.example.invalid/api/v3/tts/bidirection",
            Some("dummy-secret"),
            "seed-tts-2.0",
            SlotExtras {
                voice: Some("zh_female_test".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );

        let ctrl = DesktopTtsBenchControl::new(Arc::downgrade(&builtin));
        let err = ctrl
            .synthesize(DebugTtsSynthRequest {
                model_id: "primary".into(),
                text: "测试主合成别名拦截".into(),
                speed: None,
                speaker: None,
                accept_cost: false,
                auth: builtin.enable_debug_gate_for_test(),
                cancel_tx: None,
                cancel_rx: None,
            })
            .expect_err("本地合成关闭时 primary 解析为付费云端必须拒绝");
        assert_eq!(err.http_status, 403);
        assert_eq!(err.code, "cloud_tts_requires_explicit_model");
        assert!(
            err.message.contains("cloud"),
            "报错应明确提示须显式传入 cloud：{}",
            err.message
        );
    }
}
