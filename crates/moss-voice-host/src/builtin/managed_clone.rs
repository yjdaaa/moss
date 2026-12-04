//! 桌面端本机克隆向导：试听通过后签发一次性启用凭据。

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use moss_voice::{audio_cpp, managed_clone as runtime, settings::VoiceSettings};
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
    Prepare { engine: runtime::Engine },
    Cancel,
    Enable { receipt: String },
}

#[derive(Default)]
pub(super) struct CloneSetup {
    running: Option<Arc<AtomicBool>>,
    enabling: bool,
    stage: String,
    tested: Option<TestedClone>,
}

struct TestedClone {
    receipt: String,
    engine: runtime::Engine,
    generation: Option<u64>,
    tts_selection: Value,
}

fn setup_failed(message: impl Into<String>) -> CenterError {
    CenterError::new("clone_setup_failed", 409, message.into())
}

fn tts_selection(settings: &VoiceSettings) -> Value {
    let local = &settings.builtin_local;
    json!([
        local.tts,
        local.managed_indextts,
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

    fn clone_recommendation(&self, cancel: &AtomicBool) -> runtime::Recommendation {
        // 模型可来自升级前的目录，沿用现有下载器的运行时查找顺序。
        let index_running = self
            .managed_index
            .try_lock()
            .ok()
            .and_then(|slot| slot.upgrade())
            .is_some_and(|tts| tts.worker.lock().is_ok_and(|mut worker| worker.is_alive()));
        runtime::detect(
            self.models.root(),
            self.models.root_for(QWEN),
            self.models.path_if_installed(QWEN).is_some(),
            index_running,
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
                if !settings.builtin_local.managed_indextts
                    || self.active_colab(&settings)?.is_some()
                {
                    return Err(setup_failed("当前未启用本机 IndexTTS"));
                }
                self.preview_index(settings.builtin_local.tts_speed, &AtomicBool::new(false))
            }
            CloneAction::Progress => {
                let state = lock()?;
                Ok(json!({"running": state.running.is_some(), "stage": state.stage}))
            }
            CloneAction::Cancel => {
                self.cancel_clone_setup();
                Ok(json!({}))
            }
            CloneAction::Prepare { engine } => {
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
                let result = self.prepare_clone(engine, &cancel);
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

    fn preview_index(&self, speed: f32, cancel: &AtomicBool) -> Result<Value, CenterError> {
        let started = Instant::now();
        let tts = self.managed_index_tts(speed, cancel)?;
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
            return Err(setup_failed("IndexTTS 没有生成可播放的音频"));
        }
        let wav = moss_voice_providers::wav::encode_wav(&pcm.samples, pcm.sample_rate);
        Ok(
            json!({"ok": true, "detail": "IndexTTS 已在本机生成试听音频", "elapsed_ms": started.elapsed().as_millis() as u64, "audio_data_url": moss_voice::models::audio_data_url(&wav, "audio/wav")}),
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
}
