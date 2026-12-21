//! 内置语音的初始化、随 MOSS 自动启动与服务启停编排。

use super::*;
use serde_json::json;

/// Tauri 托管状态：后端未启动时为空。
pub struct BuiltinState(pub Option<Arc<BuiltinVoice>>);

/// n229 P1 热替换后等待在途轮次自然释放的旧 TTS 进程句柄。
#[derive(Default)]
pub(super) struct RetiringTtsResources {
    pub(super) speech_worker: Option<SpeechCppWorker>,
    pub(super) audiocpp_worker: Option<AudioCppWorker>,
    pub(super) fallback_tts: Option<Arc<LazyLocalFallbackTts>>,
}

impl RetiringTtsResources {
    pub(super) fn is_empty(&self) -> bool {
        self.speech_worker.is_none()
            && self.audiocpp_worker.is_none()
            && self.fallback_tts.is_none()
    }

    pub(super) fn terminate_all(mut self) {
        if let Some(fb) = self.fallback_tts.take() {
            fb.terminate_all();
        }
        if let Some(w) = self.speech_worker.take() {
            w.terminate();
        }
        if let Some(w) = self.audiocpp_worker.take() {
            w.terminate();
        }
    }
}

/// 标记本次设置保存是否修改了各环节对应密钥（即便配置结构体字段未变，换了密钥也须热替换）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct SecretChanges {
    pub(super) asr: bool,
    pub(super) llm: bool,
    pub(super) tts: bool,
    pub(super) jev: bool,
}

impl SecretChanges {
    pub(super) fn merge(&mut self, other: Self) {
        self.asr |= other.asr;
        self.llm |= other.llm;
        self.tts |= other.tts;
        self.jev |= other.jev;
    }
}

/// 当前运行中 `VoiceServer` 实际生效的设置快照与待生效密钥标记：
/// 若一次热替换失败（磁盘已保存新配置但运行态保持旧组件），下次保存仍能以真实运行态为基线重新对齐，不静默漂移。
#[derive(Clone)]
pub(super) struct AppliedRuntimeBaseline {
    pub(super) settings: moss_voice::settings::VoiceSettings,
    pub(super) pending_secrets: SecretChanges,
}

/// 本次保存后运行态实际采取的生效方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AppliedMode {
    NotRunning,
    HotSwapped,
    Restarted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsApplyKind {
    None,
    HotSwap {
        tts: bool,
        asr: bool,
        llm: bool,
        jev: bool,
    },
    FullRestart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EffectiveTtsBackend {
    None,
    Cloud,
    Helper(&'static str),
    SpeechCpp(&'static str),
    AudioCpp(&'static str),
    ManagedClone,
}

impl EffectiveTtsBackend {
    fn is_heavy_gpu(self) -> bool {
        matches!(
            self,
            Self::SpeechCpp(_) | Self::AudioCpp(_) | Self::ManagedClone
        )
    }
}

#[derive(Default)]
pub(super) struct RegistrySyncRuntime {
    pub(super) desired_revision: u64,
    pub(super) worker_running: bool,
    pub(super) last_applied_revision: u64,
    pub(super) last_voice_fingerprint: Option<VoiceRegistryFingerprint>,
    pub(super) revoked_slots: Vec<String>,
    pub(super) last_sync_error: Option<String>,
}

enum RegistrySyncAction {
    Done(laser_runtime::provider_registry::RegistrySyncOutcome),
    NeedsBackgroundRestart { applied_revision: u64 },
}

pub(super) enum HotSwapOutcome {
    Applied,
    FallbackToRestart,
}

/// 宿主持有的诊断记录本（内置语音初始化时登记），供更新模块、本地模型进程等写“MOSS 软件”事件。
static HOST_LOG: std::sync::OnceLock<Arc<moss_voice_server::DiagnosticsLog>> =
    std::sync::OnceLock::new();

/// 写一条“MOSS 软件”事件到语音中心“记录与诊断”（2026-11-09）；后端没起来时静默丢弃。
pub fn record_moss_event(record: EventRecord) {
    if let Some(log) = HOST_LOG.get() {
        log.push_from(moss_voice_server::DiagSource::Moss, record);
    }
}

/// 完整过程记录里“本地模型程序”这条流程的名字。
const HELPER_FLOW: &str = "语音·本地模型程序";
/// 完整过程记录里内置语音服务启停这条流程的名字。
const SERVICE_FLOW: &str = "语音·服务";

/// 把本地模型程序（判停 / 识别 / 合成辅助程序、声纹程序）的启动、标准错误输出、意外退出写进
/// 完整过程记录（n110；记录关着时什么都不做）。输出先去掉疑似密钥再写。
pub(super) struct TraceHelperObserver {
    pub(super) trace: laser_runtime::ProcessTrace,
    seen_advisories: std::sync::Mutex<Vec<(String, String)>>,
}

impl TraceHelperObserver {
    pub(super) fn new(trace: laser_runtime::ProcessTrace) -> Self {
        Self {
            trace,
            seen_advisories: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn record(&self, kind: &str, step: String, data: Value) {
        if self.trace.enabled() {
            self.trace.record("voice", HELPER_FLOW, kind, &step, data);
        }
    }
}

fn scrub_line(text: &str) -> String {
    moss_voice_providers::scrub_text_with_options(text, false, 0, false).0
}

/// sherpa-onnx 在 Qwen3-ASR 启用热词时每句重复打印的说明性建议（非错误、非真实截断告警）：
/// 同一模型进程启动后保留首条便于排查热词 token 数，后续逐字相同的重复提示不再刷屏过程记录。
fn is_repeatable_qwen3_advisory(line: &str) -> bool {
    line.contains("Qwen3LogMaxTotalLenSuggestions:") || line.contains("qwen3-asr: hotwords add ")
}

impl moss_voice_providers::local::HelperObserver for TraceHelperObserver {
    fn started(&self, role: &str, pid: Option<u32>) {
        if let Ok(mut seen) = self.seen_advisories.lock() {
            seen.retain(|(seen_role, _)| seen_role != role);
        }
        self.record(
            "helper_start",
            format!("{role}已启动"),
            json!({"role": role, "pid": pid}),
        );
    }

    fn stderr_line(&self, role: &str, line: &str) {
        if !self.trace.enabled() {
            return;
        }
        let line = scrub_line(line);
        if is_repeatable_qwen3_advisory(&line)
            && let Ok(mut seen) = self.seen_advisories.lock()
        {
            if seen
                .iter()
                .any(|(seen_role, seen_line)| seen_role == role && seen_line == &line)
            {
                return;
            }
            if seen.len() >= 32 {
                seen.remove(0);
            }
            seen.push((role.to_owned(), line.clone()));
        }
        let shown: String = line.chars().take(200).collect();
        self.record(
            "helper_stderr",
            format!("{role}输出：{shown}"),
            json!({"role": role, "line": line}),
        );
    }

    fn exited(&self, role: &str, detail: &str) {
        self.record(
            "helper_exit",
            format!("{role}停了：{}", scrub_line(detail)),
            json!({"role": role, "detail": scrub_line(detail)}),
        );
    }
}

pub fn init(host: Option<Arc<laser_host::HostApplication>>) -> BuiltinState {
    BuiltinState(host.map(|host| {
            let diagnostics = moss_voice_server::DiagnosticsLog::new();
            let scheme_latencies = SchemeLatencyStore::load(&host.runtime_root.path);
            {
                let sink = scheme_latencies.clone();
                diagnostics.set_timing_observer(Arc::new(move |timing| {
                    sink.record_real_turn(timing);
                }));
            }
            if let Some(trace) = host.api_service.process_trace() {
                diagnostics.set_process_trace(trace.clone());
                moss_voice_providers::local::set_helper_observer(Some(Arc::new(
                    TraceHelperObserver::new(trace.clone()),
                )));
            }
            let _ = HOST_LOG.set(diagnostics.clone());
            // 2026-11-09：激光雕刻机相关事件也写进同一本记录，标为“激光雕刻”（语音中心“记录与诊断”）
            {
                let laser_log = diagnostics.clone();
                host.api_service
                    .set_event_sink(Arc::new(move |event: laser_api::LaserEvent| {
                        let level = match event.level {
                            laser_api::LaserEventLevel::Info => moss_voice_server::EventLevel::Info,
                            laser_api::LaserEventLevel::Warn => moss_voice_server::EventLevel::Warn,
                            laser_api::LaserEventLevel::Error => {
                                moss_voice_server::EventLevel::Error
                            }
                        };
                        let mut record = EventRecord::new(level, DiagCategory::Device, event.text);
                        if let Some(hint) = event.hint {
                            record = record.hint(hint);
                        }
                        if let Some(detail) = event.detail {
                            record = record.detail(detail);
                        }
                        laser_log.push_from(moss_voice_server::DiagSource::Laser, record);
                    }));
            }
            let setting_path = host.runtime_root.path.join("settings.json");
            if let Err(error) = moss_agent::AgentCoordinator::attach(
                &host.api_service,
                host.db.clone(),
                setting_path.clone(),
                vec![host.runtime_root.path.clone()],
            ) {
                laser_runtime::app_log::warn(
                    "voice",
                    format!("AgentRun 只读工具不可用：{error}"),
                );
                diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    EventRecord::warn(
                        DiagCategory::Internal,
                        "本机 Agent 的只读工具没能挂上，语音里暂时用不了 Agent 查询",
                    )
                    .hint("重启 MOSS 再试；不用 Agent 功能可以忽略")
                    .detail(&error),
                );
            }
            let (default_models_dir, fallback_models_dirs) =
                resolve_model_roots(&host.runtime_root.path);
            let mut models = ModelManager::new(default_models_dir)
                .with_fallback_roots(fallback_models_dirs);
            if !cfg!(test)
                && let Some(env_root) = moss_laya_root_env()
            {
                let e_models = env_root.join("models");
                if std::fs::create_dir_all(&e_models).is_ok() {
                    for id in moss_voice::settings::LOCAL_JEV_MODEL_IDS {
                        let installed_in_env = local_models::spec(id)
                            .is_some_and(|spec| local_models::installed(&e_models, spec));
                        if installed_in_env || models.path_if_installed(id).is_none() {
                            models = models.with_root_override(id, e_models.clone());
                        }
                    }
                }
            }
            // 2026-11-07：清掉上次中途退出（强关、崩溃、断电）留下的半截下载与解压目录
            let cleaned = models.clean_leftovers();
            moss_usb_provision::sweep_usb_temp_dir(&host.runtime_root.path.join("usb-nvs-tmp"));
            if cleaned > 0 {
                laser_runtime::app_log::info(
                    "voice",
                    format!("已清理 {cleaned} 个本地模型下载残留"),
                );
                diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    EventRecord::info(
                        DiagCategory::Model,
                        format!(
                            "已清理 {cleaned} 个本地模型下载残留（上次下载中途退出留下的半截文件）"
                        ),
                    ),
                );
            }
            // 2026-11-07：macOS / Linux 上 MOSS 崩溃或被强制结束后，OneJev 推理进程会被系统收养继续占着内存；
            // 启动时只结束 MOSS 模型目录里 OneJev 权重对应、父进程已不在的那些（Windows 由 Job Object 自动处理）
            if !cfg!(test) {
                let mut roots = models.all_roots();
                roots.sort();
                roots.dedup();
                let reaped = moss_voice::onejev::reap_orphaned_llama_servers(&roots);
                if reaped > 0 {
                    laser_runtime::app_log::warn(
                        "voice",
                        format!(
                            "已结束 {reaped} 个上次异常退出遗留的本地 OneJev 推理进程"
                        ),
                    );
                    diagnostics.push_from(
                        moss_voice_server::DiagSource::Moss,
                        EventRecord::warn(
                            DiagCategory::Model,
                            format!("已结束 {reaped} 个上次异常退出遗留的本地 OneJev 推理进程"),
                        )
                        .hint(
                            "说明 MOSS 上次没有正常退出（崩溃、强制结束或断电）；偶尔一次不用处理",
                        ),
                    );
                }
                let clone_root = host.runtime_root.path.join("local-tts-clone");
                let mut audiocpp_roots = roots;
                audiocpp_roots.push(clone_root.clone());
                let reaped_audio =
                    moss_voice::audio_cpp::reap_orphaned_audiocpp_servers(&audiocpp_roots);
                let _ = moss_voice::audio_cpp::sweep_leftover_audiocpp_configs(&clone_root);
                if reaped_audio > 0 {
                    laser_runtime::app_log::warn(
                        "voice",
                        format!(
                            "已结束 {reaped_audio} 个上次异常退出遗留的本地声音克隆推理进程"
                        ),
                    );
                    diagnostics.push_from(
                        moss_voice_server::DiagSource::Moss,
                        EventRecord::warn(
                            DiagCategory::Model,
                            format!(
                                "已结束 {reaped_audio} 个上次异常退出遗留的本地声音克隆推理进程"
                            ),
                        )
                        .hint(
                            "说明 MOSS 上次没有正常退出（崩溃、强制结束或断电）；偶尔一次不用处理",
                        ),
                    );
                }
            }
            let memory = MemoryService::new(Arc::new(DbMemoryStore {
                db: host.db.clone(),
            }));
            let enabled = moss_voice::settings::load(&host.runtime_root.path.join("settings.json"))
                .builtin_memory_enabled;
            let _ = memory.configure(enabled, || Ok(()));
            let home_control = moss_home::HomeControlCoordinator::attach(
                &host.api_service,
                &host.db,
                host.runtime_root.path.join("settings.json"),
            );
            let speaker_backend = Arc::new(DesktopSpeakerBackend {
                db: host.db.clone(),
                helper: Mutex::new(None),
                personal: Mutex::new(None),
                tests: Mutex::new(Default::default()),
            });
            let speaker = moss_voice_server::speaker_enrollment::SpeakerEnrollment::new(
                speaker_backend.clone(),
            );
            let saved_calibration = host
                .db
                .lock()
                .ok()
                .and_then(|db| db.get_secret(SPEAKER_CALIBRATION_KEY).ok().flatten())
                .and_then(|text| serde_json::from_str::<Calibration>(&text).ok());
            let identity = Arc::new(DesktopIdentity {
                host: Arc::downgrade(&host),
                backend: speaker_backend.clone(),
                calibration: Mutex::new(saved_calibration),
                workers: Arc::new(tokio::sync::Semaphore::new(2)),
            });
            let personal = PersonContext::new(
                identity.clone(),
                Arc::new(DbPersonStore {
                    db: host.db.clone(),
                }),
            );
            if let Ok(mut slot) = speaker_backend.personal.lock() {
                *slot = Some(Arc::downgrade(&personal));
            }
            if let Ok(db) = host.db.lock()
                && let Err(error) = db.recover_firmware_downloads(now())
            {
                laser_runtime::app_log::error(
                    "voice",
                    "固件下载记录恢复失败，固件传输仍禁用",
                );
                diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    EventRecord::error(
                        DiagCategory::Firmware,
                        "固件下载记录恢复失败，这次运行不能给设备推送固件",
                    )
                    .hint("重启 MOSS 再试；一直失败请导出诊断包反馈")
                    .detail(format!("{error:?}")),
                );
            }
            let identity_for_context = identity.clone();
            let db_for_context = host.db.clone();
            let calibrated_speakers: crate::context::CalibratedSpeakersFn =
                Arc::new(move || {
                    if identity_for_context.valid_calibration().is_none() {
                        return Vec::new();
                    }
                    db_for_context
                        .lock()
                        .ok()
                        .and_then(|db| db.list_voice_speakers().ok())
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|r| {
                            r.model_id == SPEAKER_MODEL && r.dimension == 192 && r.revision > 0
                        })
                        .map(|r| (r.id, r.name, r.revision))
                        .collect()
                });
            let context = crate::context::ContextHost::with_speakers(
                host.db.clone(),
                setting_path.clone(),
                calibrated_speakers,
            );
            let initial_settings = moss_voice::settings::load(&setting_path);
            let windows_old_notice = if cfg!(test) {
                None
            } else {
                detect_windows_old_moss()
            };
            if let Some(notice) = &windows_old_notice
                && let Some(event) = notice.event_record(&models, &initial_settings)
            {
                if let Some(warn) = notice.warning_text(&models, &initial_settings) {
                    laser_runtime::app_log::warn("voice", &warn);
                }
                diagnostics.push_from(moss_voice_server::DiagSource::Moss, event);
            }
            let initial_local = initial_settings.builtin_local;
            let initial_chat_log = initial_local.chat_log_enabled;
            let initial_llm_web_search = initial_settings.builtin_plugins.llm_web_search;
            let persona = Arc::new(PersonaSwitch::new(
                persona_config(&initial_local),
                Some(Arc::new(DesktopPersonaStore {
                    settings_file: setting_path.clone(),
                })),
            ));
            let builtin = Arc::new_cyclic(|weak| BuiltinVoice {
                self_weak: weak.clone(),
                host,
                memory,
                speaker,
                speaker_backend,
                personal,
                identity,
                home_control,
                lifecycle: Mutex::new(()),
                server: Arc::new(Mutex::new(None)),
                debug_trace_enabled: Arc::new(std::sync::atomic::AtomicBool::new(initial_chat_log)),
                llm_web_search_enabled: Arc::new(std::sync::atomic::AtomicBool::new(
                    initial_llm_web_search,
                )),
                chat_log_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                debug_inject: Arc::new(Mutex::new(DebugInjectRuntime::default())),
                last_error: Mutex::new(None),
                diagnostics,
                scheme_latencies,
                music_warning: Mutex::new(None),
                speaker_warning: Mutex::new(None),
                tts_warning: Mutex::new(None),
                windows_old_notice,
                models,
                managed_clone: ManagedCloneState::new(),
                laya_setup: moss_voice::laya_env::LayaSetup::new(Arc::new(
                    moss_voice::laya_env::SystemHost,
                )),
                #[cfg(test)]
                laya_root_for_test: Mutex::new(None),
                helper: Mutex::new(None),
                speech_worker: Mutex::new(None),
                audiocpp_worker: Mutex::new(None),
                local_clone_io: Mutex::new(()),
                fallback_tts: Mutex::new(None),
                retiring_tts: Mutex::new(Vec::new()),
                applied_runtime: Mutex::new(None),
                debug_tts_bench: Mutex::new(None),
                running_local: Mutex::new(None),
                chain_test_lock: Mutex::new(()),
                jev_start_lock: Arc::new(Mutex::new(())),
                local_vision: Arc::new(LocalVision::default()),
                camera_runtime: Arc::new(HostCameraRuntime::new()),
                vision_probe_cache: Arc::new(DialogVisionProbeCache::default()),
                vision_auth_tracker: Arc::new(VisionAuthTracker::new()),
                registry_sync_state: Mutex::new(RegistrySyncRuntime::default()),
                colab: ColabState::new(),
                laya: Arc::new(Mutex::new(LocalLayaRunner {
                    active_model: None,
                    starting_model: None,
                    starting_cancel: None,
                    cancelling_model: None,
                    child: None,
                    job: None,
                    onejev: None,
                    generation: 0,
                    last_failure: None,
                })),
                context,
                persona,
                status_probe_cache: Mutex::new(None),
                tts_preview_warmer: (
                    Mutex::new(TtsPreviewWarmState::default()),
                    std::sync::Condvar::new(),
                ),
                wakeword_base_fp_cache: Mutex::new(None),
                usb_provision_lock: Mutex::new(()),
            });
            let weak_for_tts_cache = Arc::downgrade(&builtin);
            builtin.models.set_on_installed(move |installed_id| {
                if let Some(target) = weak_for_tts_cache.upgrade() {
                    if installed_id == local_models::XIAOZHI_NOTO_V1_FULL_ID {
                        target.sync_running_full_font_dir();
                        target.diagnostics.push_from(
                            moss_voice_server::DiagSource::Moss,
                            EventRecord::from(
                                "小智全量补字库（Noto v1 · 48,662 字）已就绪，生僻字与多语种动态补字已热生效",
                            ),
                        );
                    } else if local_models::spec_of(installed_id, ModelKind::Vision).is_some() {
                        target.sync_local_vision(true);
                    } else {
                        target.schedule_tts_preview_warmup(installed_id);
                    }
                }
            });
            let weak_for_registry_sync = Arc::downgrade(&builtin);
            builtin
                .host
                .api_service
                .set_registry_sync_notifier(Arc::new(RegistrySyncCallback {
                    voice: weak_for_registry_sync,
                }));
            builtin
        }))
}

/// 本地 Jev（OneJev / Laya）启动失败 → 诊断事件。
pub(super) fn local_jev_failure(what: &str, err: &str) -> EventRecord {
    EventRecord::warn(DiagCategory::Model, what)
            .hint("Jev 只做信息筛选，失败时语音照常可用；到“服务 → 本地模型”检查模型是否下载完整、运行环境是否就绪")
            .detail(err)
}

/// 内置语音服务启动失败 → 诊断事件（端口占用归网络类，其余按配置类）。
fn start_failure_event(what: &str, error: &CenterError) -> EventRecord {
    let category = if error.message.contains("端口") {
        DiagCategory::Network
    } else {
        DiagCategory::Config
    };
    EventRecord::error(category, format!("{what}：{}", error.message))
        .hint("按提示改好后，在“服务”标签点“启动”重试")
        .detail(format!("错误码 {}", error.code))
}

/// 语音链路为“内置服务”时，在后台启动内置语音服务；若启用了本地 Laya 加工反馈，即使当前非内置语音模式也在后台拉起本地 Laya。
pub fn autostart(state: &BuiltinState) {
    let Some(builtin) = state.0.clone() else {
        return;
    };
    // 在拉起任何内置语音或 Laya 后台线程前同步执行一次幂等的旧配置自动迁入账本；
    // 挂在 autostart 而非 init 以避免 6B 清理前存量 LegacyStandalone 单测夹具在 init() 时被改写为 RegistryRef。
    builtin.auto_migrate_legacy_on_startup();
    // 2026-11-09 自动保持全屏画风：开关默认关，开着时每 20 秒看一眼在线小智（只持弱引用，随 MOSS 退出）
    let weak = Arc::downgrade(&builtin);
    let _ = std::thread::Builder::new()
        .name("voice-screen-pack-keeper".into())
        .spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(20));
                let Some(builtin) = weak.upgrade() else {
                    break;
                };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                builtin.reap_expired_warm_clone(std::time::Instant::now());
                builtin.reap_retired_tts(false);
                builtin.screen_pack_auto_tick(now);
            }
        });
    // 已安装但尚未补齐试听缓存的本地 TTS 模型，启动 2 秒后在后台静默预热缓存（不抢首屏 CPU）
    let weak_for_tts_warm = Arc::downgrade(&builtin);
    let _ = std::thread::Builder::new()
        .name("voice-tts-preview-boot-check".into())
        .spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let Some(builtin) = weak_for_tts_warm.upgrade() else {
                return;
            };
            for spec in local_models::CATALOG
                .iter()
                .filter(|s| s.kind == ModelKind::Tts)
            {
                builtin.schedule_tts_preview_warmup(spec.id);
            }
        });
    let start_voice = builtin.settings().mode == VoiceMode::Builtin;
    let start_feedback_laya = builtin.should_run_local_laya_for_feedback();
    if !start_voice && !start_feedback_laya {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("voice-builtin-autostart".into())
        .spawn(move || {
            if start_feedback_laya && let Err(err) = builtin.ensure_laya_running(false) {
                laser_runtime::app_log::warn(
                    "voice-jev",
                    format!("本地 Laya 决策服务自动启动失败：{err}"),
                );
                builtin.diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    local_jev_failure("MOSS 启动时自动拉起本地 Jev 决策服务失败", &err),
                );
            }
            if start_voice && let Err(error) = builtin.start() {
                laser_runtime::app_log::error(
                    "voice",
                    format!("内置语音服务自动启动失败：{}", error.message),
                );
                if let Ok(mut last) = builtin.last_error.lock() {
                    *last = Some(error.message);
                }
            }
        });
}

const RESTART_BIND_RETRY_ATTEMPTS: u8 = 5;
const RESTART_ACTIVE_TURN_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(15);
const RESTART_ACTIVE_TURN_POLL: std::time::Duration = std::time::Duration::from_millis(100);

impl BuiltinVoice {
    /// 启动期一次性将旧独立云端/外部模型配置自动迁入统一供应商账本（O(1) 幂等：仅 `Uninitialized` 且有可迁移旧配置时执行；
    /// `local_*` 权重与 Colab 不入云端账本；失败仅记录脱敏警告并保持当前回退或 fail-closed 门禁状态）。
    pub(super) fn auto_migrate_legacy_on_startup(&self) {
        use laser_runtime::provider_registry::{
            AutoMigrateOutcome, auto_migrate_legacy_to_registry, now_ms, registry_write_lock,
        };

        let outcome = {
            let Ok(_reg_guard) = registry_write_lock().lock() else {
                laser_runtime::app_log::warn("voice", "启动自动迁移跳过：供应商账本写锁异常");
                return;
            };
            let Ok(db) = self.host.db.lock() else {
                laser_runtime::app_log::warn("voice", "启动自动迁移跳过：运行时数据库锁异常");
                return;
            };
            auto_migrate_legacy_to_registry(&db, &self.host.runtime_root.path, now_ms() as i64)
        };

        match outcome {
            Ok(AutoMigrateOutcome::Migrated {
                registry_revision,
                created_providers,
                bound_slots,
                backup_created,
            }) => {
                let slots_text = if bound_slots.is_empty() {
                    "无自动绑定槽位".to_owned()
                } else {
                    bound_slots
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join("、")
                };
                let msg = format!(
                    "已将旧模型配置自动迁入统一供应商账本（修订号 #{registry_revision}，新建 {created_providers} 个供应商，绑定槽位：{slots_text}，备份文件：{}）",
                    if backup_created {
                        "已新建"
                    } else {
                        "沿用已有备份"
                    }
                );
                laser_runtime::app_log::info("voice", &msg);
                self.diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    EventRecord::info(DiagCategory::Config, msg),
                );
            }
            Ok(
                AutoMigrateOutcome::SkippedAlreadyInitialized { .. }
                | AutoMigrateOutcome::SkippedNoLegacyConfig,
            ) => {}
            Err(err) => {
                let scrubbed = moss_voice_providers::scrub_diagnostic_text(&err.user_message());
                laser_runtime::app_log::warn(
                    "voice",
                    format!("启动期旧配置自动迁移未执行，保持当前回退或门禁状态：{scrubbed}"),
                );
                self.diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    EventRecord::warn(
                        DiagCategory::Config,
                        "启动时自动迁移旧模型配置未完成，暂保持当前读取状态",
                    )
                    .detail(scrubbed),
                );
            }
        }
    }

    pub(super) fn start_locked(&self) -> Result<(), CenterError> {
        self.start_locked_with_bind_retries(0)
    }

    pub(super) fn start_locked_with_bind_retries(
        &self,
        bind_retry_attempts: u8,
    ) -> Result<(), CenterError> {
        let result = self.start_locked_inner(bind_retry_attempts);
        if let Err(error) = &result {
            if let Ok(mut last) = self.last_error.lock() {
                *last = Some(error.message.clone());
            }
            if let Ok(mut warn) = self.tts_warning.lock() {
                *warn = None;
            }
            self.diagnostics.push_from(
                moss_voice_server::DiagSource::Moss,
                start_failure_event("内置语音服务启动失败", error),
            );
        } else {
            // n74：选了本地视觉模型时在后台预加载，设备第一次看图不用等
            self.sync_local_vision(true);
            // n83：自动在后台补齐小智服务端全量字库包（单测环境不发起真实外网请求）
            #[cfg(not(test))]
            {
                let _ = self.ensure_full_font_ready_with_base(None);
            }
        }
        result
    }

    fn start_locked_inner(&self, bind_retry_attempts: u8) -> Result<(), CenterError> {
        if !self.running() {
            let settings = self.settings();
            let colab = self.active_colab(&settings)?;
            self.evict_unused_warm_clone(true);
            struct StartLocalCleanupGuard<'a> {
                armed: bool,
                builtin: &'a BuiltinVoice,
                helper: Option<LocalHelper>,
                speech_worker: Option<SpeechCppWorker>,
                audiocpp_worker: Option<AudioCppWorker>,
                fallback_tts: Option<Arc<LazyLocalFallbackTts>>,
            }
            impl Drop for StartLocalCleanupGuard<'_> {
                fn drop(&mut self) {
                    if !self.armed {
                        return;
                    }
                    self.builtin.cancel_and_clear_managed_clone_runtime();
                    self.builtin.evict_unused_warm_clone(false);
                    if let Some(fb) = self.fallback_tts.take() {
                        fb.terminate_all();
                    }
                    if let Some(worker) = self.speech_worker.take() {
                        worker.terminate();
                    }
                    if let Some(worker) = self.audiocpp_worker.take() {
                        worker.terminate();
                    }
                    if let Some(helper) = self.helper.take() {
                        helper.terminate();
                    }
                }
            }

            let startup_voice_fp = self.compute_voice_registry_fingerprint();
            let fallback_speed = self.effective_fallback_tts_speed_with_registry(
                &settings,
                colab.as_ref().map(|(c, _)| c),
            );
            let (mut local, helper_and_spec) =
                self.local_parts(&settings.builtin_local, colab.is_some(), fallback_speed)?;
            let (helper, running_spec) = match helper_and_spec {
                Some((h, spec)) => (Some(h), Some(spec)),
                None => (None, None),
            };
            let has_local_tts = local.tts.is_some();
            let speech_worker = local.speech_worker.take();
            let audiocpp_worker = local.audiocpp_worker.take();
            let fallback_tts_handle = local.fallback_tts_handle.take();
            let mut local_cleanup = StartLocalCleanupGuard {
                armed: true,
                builtin: self,
                helper: helper.clone(),
                speech_worker: speech_worker.clone(),
                audiocpp_worker: audiocpp_worker.clone(),
                fallback_tts: fallback_tts_handle.clone(),
            };
            let timers = Arc::new(moss_voice_server::TimerStore::new());
            let mut conversation = self.conversation(
                &settings.builtin_models,
                &mut local,
                &settings.builtin_local,
                colab.as_ref(),
                timers.clone(),
            )?;
            // n110：对话模式确定后再汇总每类本地模型的实际情况（回声模式下识别/合成未挂载，不虚报“已加载”）
            let local_models = self.local_models_report(
                &settings.builtin_local,
                running_spec.as_ref(),
                &local,
                has_local_tts,
                colab.is_some(),
                conversation.is_some(),
            );
            // No music scanning while disabled or chat unavailable;换机或拔盘目录不可用时跳过音乐索引，不阻断内置语音主服务启动。
            let (music, next_music_warning) =
                scan_music_for_start(&settings.builtin_music, conversation.is_some());
            if let (Some(index), Some((chat, _))) = (&music, conversation.as_mut()) {
                chat.tools = Arc::new(moss_voice_server::music::MusicTools::new(
                    chat.tools.clone(),
                    index.clone(),
                ));
            }
            let model_labels = conversation
                .as_ref()
                .map(|(chat, _)| chat.settings.model_labels.clone());
            let defaults = ServerConfig::default();
            let playback_start_ms = match &conversation {
                Some((_, true)) => STREAMING_PLAYBACK_START_MS,
                _ => defaults.playback_start_ms,
            };
            let active_job_api = self.host.api_service.clone();
            let weak_for_wake_word = self.self_weak.clone();
            let debug_trace_control = Arc::new(DesktopProcessTraceControl {
                settings_file: self.settings_file(),
                trace: self.host.api_service.process_trace().cloned(),
            });
            let debug_tts_bench = Arc::new(super::tts_bench::DesktopTtsBenchControl::new(
                self.self_weak.clone(),
            ));
            if let Ok(mut slot) = self.debug_tts_bench.lock() {
                *slot = Some(debug_tts_bench.clone());
            }
            self.camera_runtime.reset_for_start();
            self.camera_runtime
                .refresh_policy_cache(&self.settings_file(), &settings.builtin_vision);
            let config = ServerConfig {
                ws_port: settings.builtin_ws_port,
                http_port: settings.builtin_http_port,
                mode: if conversation.is_some() {
                    ServerMode::Chat
                } else {
                    ServerMode::Echo
                },
                conversation: conversation.map(|(conversation, _)| {
                    Arc::new(conversation.with_playback_start_ms(playback_start_ms))
                }),
                music,
                vision: Some(Arc::new(self.vision_factory())),
                camera_capture: Some(self.desktop_camera_capture()),
                firmware: Some(Arc::new(DesktopFirmwareHost {
                    db: self.host.db.clone(),
                    dir: self.firmware_dir(),
                })),
                vad_factory: local.vad.take(),
                barge_in: settings.builtin_local.barge_in_mode
                    == moss_voice::settings::BargeInMode::Auto,
                barge_in_ms: settings.builtin_local.barge_in_ms,
                playback_start_ms,
                screen_card_style: moss_voice_server::ScreenCardStyle::from_setting(
                    &settings.builtin_local.screen_card_style,
                ),
                diagnostics: self.diagnostics.clone(),
                // n71 常连模式（默认关）
                mqtt: settings
                    .builtin_mqtt_enabled
                    .then_some(moss_voice_server::MqttConfig {
                        port: settings.builtin_mqtt_port,
                        udp_port: settings.builtin_udp_port,
                    }),
                full_font_dir: Some(self.full_font_dir()),
                debug_epoch: self.chat_log_epoch.clone(),
                eager_device_mcp: true,
                active_laser_job: Some(Arc::new(move || {
                    laser_host::voice_has_active_laser_job(&active_job_api).unwrap_or(true)
                })),
                wake_word_for_device: Some(Arc::new(move |device_id| {
                    weak_for_wake_word
                        .upgrade()
                        .map(|builtin| builtin.effective_wake_word(device_id))
                        .unwrap_or_else(|| {
                            moss_voice_server::debug_api::DEFAULT_WAKE_WORD.to_owned()
                        })
                })),
                debug_process_trace: Some(debug_trace_control),
                debug_tts_bench: Some(debug_tts_bench),
                timers,
                bind_retry_attempts,
                ..defaults
            };
            let registry = Arc::new(DbRegistry {
                db: self.host.db.clone(),
                host: self.host.clone(),
                settings_file: self.settings_file(),
                chat_log_enabled: self.debug_trace_enabled.clone(),
                chat_log_epoch: self.chat_log_epoch.clone(),
            });
            let server = VoiceServer::start(config, registry)
                .map_err(|message| CenterError::new("builtin_start_failed", 409, message))?;
            self.trace_service_start(&server, local_models, model_labels);
            server.prewarm_speech_cache();
            self.attach_debug_api_if_enabled(&server);
            self.sync_live_voice_ports_for(Some(&server));
            {
                let mut guard = self
                    .server
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                // 同 server 锁重读最新设置，防止启动慢路径期间用户关闭对话记录却被开场旧快照覆盖
                let chat_log_on = moss_voice::settings::load(&self.settings_file())
                    .builtin_local
                    .chat_log_enabled;
                self.debug_trace_enabled
                    .store(chat_log_on, std::sync::atomic::Ordering::Release);
                server.set_debug_enabled(chat_log_on);
                *guard = Some(server);
            }
            self.activate_managed_clone_load(local.pending_clone_load.take());
            if let Ok(mut slot) = self.helper.lock() {
                *slot = helper;
            }
            if let Ok(mut slot) = self.speech_worker.lock() {
                *slot = speech_worker;
            }
            if let Ok(mut slot) = self.audiocpp_worker.lock() {
                *slot = audiocpp_worker;
            }
            if let Ok(mut slot) = self.fallback_tts.lock() {
                *slot = fallback_tts_handle;
            }
            if let Ok(mut slot) = self.running_local.lock() {
                *slot = running_spec;
            }
            if let Ok(mut slot) = self.applied_runtime.lock() {
                *slot = Some(AppliedRuntimeBaseline {
                    settings: settings.clone(),
                    pending_secrets: SecretChanges::default(),
                });
            }
            if let Ok(mut st) = self.registry_sync_state.lock() {
                st.last_voice_fingerprint = Some(startup_voice_fp);
                st.revoked_slots.clear();
                st.last_sync_error = None;
            }
            local_cleanup.armed = false;
            if let Some(warning) = &next_music_warning {
                self.diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    EventRecord::warn(DiagCategory::Config, warning.clone())
                        .hint("在“能力 → 本地音乐”里重新选择音乐文件夹"),
                );
            }
            if let Ok(mut slot) = self.music_warning.lock() {
                *slot = next_music_warning;
            }
            // 顶栏：服务已运行、还没有设备连接
            laser_host::set_voice_device_sessions(&self.host.api_service, Some(0));
            laser_host::set_voice_pulse(&self.host.api_service, None, 0);
            if let Ok(mut last) = self.last_error.lock() {
                *last = None;
            }
        }
        if self.should_run_local_laya()
            && let Err(err) = self.ensure_laya_running(false)
        {
            laser_runtime::app_log::warn("voice-jev", format!("本地 Laya 决策服务启动失败：{err}"));
            self.diagnostics.push_from(
                moss_voice_server::DiagSource::Moss,
                local_jev_failure("开启内置语音时拉起本地 Jev 决策服务失败", &err),
            );
        }
        Ok(())
    }

    fn stop_locked(&self) {
        self.stop_locked_inner(false);
        // n74 / n221：手动停止服务与退出时结束本地视觉与保活的受管声音克隆推理进程；设置变更触发的重启不经过这里，模型保持加载
        self.local_vision.configure(None);
        self.clear_warm_clone();
    }

    pub(super) fn stop_locked_inner(&self, keep_local_jev: bool) {
        self.stop_locked_for(keep_local_jev, false);
    }

    /// 同 [`Self::stop_locked_inner`]；`restarting` 为设置变更触发的重启（停了马上再起，完整过程记录如实写明）。
    pub(super) fn stop_locked_for(&self, keep_local_jev: bool, restarting: bool) {
        self.camera_runtime.signal_cancel();
        self.camera_runtime.clear_last_capture();
        self.personal.directory_changed();
        let _ = self.speaker.cancel();
        let had_speaker_helper = self
            .speaker_backend
            .helper
            .lock()
            .ok()
            .and_then(|mut helper| helper.take())
            .is_some();
        if let Ok(mut slot) = self.music_warning.lock() {
            *slot = None;
        }
        if let Ok(mut slot) = self.speaker_warning.lock() {
            *slot = None;
        }
        if let Ok(mut slot) = self.tts_warning.lock() {
            *slot = None;
        }
        // 先标停本地兜底再取消受管克隆后台加载，避免停止瞬间残留会话误拉起备用合成子进程
        if let Ok(fb_guard) = self.fallback_tts.lock()
            && let Some(fb) = fb_guard.as_ref()
        {
            fb.terminate_all();
        }
        self.cancel_and_clear_managed_clone_runtime();
        let server = self
            .server
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let stopped_server = server.is_some();
        if let Some(server) = server {
            server.clear_host_camera_frame(moss_voice_server::HostCameraKind::Lan);
            server.clear_host_camera_frame(moss_voice_server::HostCameraKind::Usb);
            server.stop();
            self.sync_live_voice_ports_for(None);
            laser_host::set_voice_device_sessions(&self.host.api_service, None);
            laser_host::set_voice_pulse(&self.host.api_service, None, 0);
        }
        // 结束辅助程序、声纹、本地兜底句柄与 Qwen3-TTS 子进程（记下这次真正结束了哪些）
        let mut ended: Vec<&str> = Vec::new();
        if had_speaker_helper {
            ended.push("声纹程序");
        }
        if let Ok(mut slot) = self.running_local.lock() {
            *slot = None;
        }
        if let Ok(mut slot) = self.applied_runtime.lock() {
            *slot = None;
        }
        if !restarting && let Ok(mut st) = self.registry_sync_state.lock() {
            st.last_voice_fingerprint = None;
            st.revoked_slots.clear();
            st.last_sync_error = None;
        }
        if let Ok(mut bench) = self.debug_tts_bench.lock()
            && let Some(ctrl) = bench.take()
            && ctrl.stop_cached_worker()
        {
            ended.push("离线合成横评程序");
        }
        if let Ok(mut fb) = self.fallback_tts.lock()
            && let Some(fb) = fb.take()
        {
            fb.terminate_all();
            ended.push("本地兜底合成");
        }
        if let Ok(mut worker) = self.speech_worker.lock()
            && let Some(w) = worker.take()
        {
            w.terminate();
            ended.push("Qwen3-TTS 合成程序");
        }
        if let Ok(mut worker) = self.audiocpp_worker.lock()
            && let Some(w) = worker.take()
        {
            w.terminate();
            ended.push("Qwen3-TTS 克隆程序");
        }
        if let Ok(mut helper) = self.helper.lock()
            && let Some(h) = helper.take()
        {
            h.terminate();
            ended.push("本地模型程序");
        }
        if self.reap_retired_tts(true) > 0 {
            ended.push("热替换遗留合成程序");
        }
        if !keep_local_jev && !self.should_run_local_laya_for_feedback() {
            let had_laya = self.laya.lock().ok().is_some_and(|st| {
                st.child.is_some() || st.starting_model.is_some() || st.onejev.is_some()
            });
            self.stop_laya();
            if had_laya {
                ended.push("本地 Jev 服务");
            }
        }
        if stopped_server && let Some(trace) = self.trace_on() {
            let mut step = if restarting {
                "内置语音服务停止（设置变了，马上按新设置重启）".to_owned()
            } else {
                "内置语音服务停止".to_owned()
            };
            if !ended.is_empty() {
                step.push_str(&format!("，结束了{}", ended.join("、")));
            }
            trace.record(
                "voice",
                SERVICE_FLOW,
                "service_stop",
                &step,
                json!({"restarting": restarting, "ended": ended}),
            );
        }
    }

    pub fn start(&self) -> Result<Value, CenterError> {
        {
            let _lifecycle = self
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.start_locked()?;
        }
        Ok(self.status())
    }

    pub fn stop(&self) -> Value {
        {
            let _lifecycle = self
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.stop_locked();
        }
        self.status()
    }

    fn has_active_voice_turn(&self) -> bool {
        self.server
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(VoiceServer::has_active_turn))
            .unwrap_or(false)
    }

    /// 说话/播报途中触发设置重启时，不持 `lifecycle` 锁等待当前轮自然播完（上限 `max_wait`），
    /// 既避免腰斩正在播的句子，也不阻塞用户手动点停止。
    pub(super) fn wait_active_turns_before_restart(&self, max_wait: std::time::Duration) -> bool {
        if !self.has_active_voice_turn() {
            return false;
        }
        self.diagnostics.push_from(
            moss_voice_server::DiagSource::Moss,
            EventRecord::info(
                DiagCategory::Device,
                format!(
                    "检测到设备正在对话，等待本轮播完后再重启内置语音服务（最多 {} 秒）",
                    max_wait.as_secs().max(1)
                ),
            ),
        );
        let deadline = std::time::Instant::now() + max_wait;
        while self.running() && self.has_active_voice_turn() {
            let now = std::time::Instant::now();
            if now >= deadline {
                self.diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    EventRecord::warn(
                        DiagCategory::Device,
                        "等待本轮对话结束已超时，立即按新设置重启内置语音服务",
                    ),
                );
                return true;
            }
            std::thread::sleep(RESTART_ACTIVE_TURN_POLL.min(deadline - now));
        }
        true
    }

    pub(super) fn restart_if_running(&self) -> Result<bool, CenterError> {
        if !self.running() {
            let _lifecycle = self
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !self.running() {
                self.evict_unused_warm_clone(false);
                return Ok(false);
            }
        }
        self.wait_active_turns_before_restart(RESTART_ACTIVE_TURN_WAIT_MAX);
        let _lifecycle = self
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !self.running() {
            self.evict_unused_warm_clone(false);
            return Ok(false);
        }
        let keep_local_jev = self.should_run_local_laya();
        // 先按最新设置固定正在使用的克隆子进程，再停止旧对话释放句柄，防止无关设置变更把即将复用的进程杀掉
        self.evict_unused_warm_clone(true);
        self.stop_locked_for(keep_local_jev, true);
        if let Err(err) = self.start_locked_with_bind_retries(RESTART_BIND_RETRY_ATTEMPTS) {
            self.evict_unused_warm_clone(false);
            if !self.should_run_local_laya_for_feedback() {
                self.stop_laya();
            }
            return Err(err);
        }
        Ok(true)
    }

    /// 回收已完成全部在途朗读（`Weak::strong_count() == 0`）或停服强制清理（`force == true`）的旧 TTS 进程。
    pub(super) fn reap_retired_tts(&self, force: bool) -> usize {
        let to_terminate: Vec<RetiringTtsResources> = {
            let Ok(mut list) = self.retiring_tts.lock() else {
                return 0;
            };
            let mut ready = Vec::new();
            let mut keep = Vec::with_capacity(list.len());
            for (weak, res) in list.drain(..) {
                if force || weak.strong_count() == 0 {
                    ready.push(res);
                } else {
                    keep.push((weak, res));
                }
            }
            *list = keep;
            ready
        };
        let count = to_terminate.len();
        for res in to_terminate {
            res.terminate_all();
        }
        count
    }

    /// 检查是否仍有任何存活的重型 GPU TTS 进程（在途退役中的 `speech`/`audio` 或重型兜底、当前已加载的重型兜底、
    /// 另一套仍在运行的 `speech`/`audio` 进程、或保活中的受管克隆），防止 8 GB 显存被双进程挤爆。
    pub(super) fn has_conflicting_heavy_gpu_tts(&self) -> bool {
        let retiring_heavy = self.retiring_tts.lock().ok().is_some_and(|list| {
            list.iter().any(|(weak, res)| {
                weak.strong_count() > 0
                    && (res.speech_worker.is_some()
                        || res.audiocpp_worker.is_some()
                        || res
                            .fallback_tts
                            .as_ref()
                            .is_some_and(|fb| fb.has_loaded_heavy_gpu_worker()))
            })
        });
        if retiring_heavy {
            return true;
        }
        if self
            .fallback_tts
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .is_some_and(|fb| fb.has_loaded_heavy_gpu_worker())
        {
            return true;
        }
        if self
            .speech_worker
            .lock()
            .ok()
            .is_some_and(|g| g.as_ref().is_some_and(SpeechCppWorker::is_alive))
        {
            return true;
        }
        if self
            .audiocpp_worker
            .lock()
            .ok()
            .is_some_and(|g| g.as_ref().is_some_and(AudioCppWorker::is_alive))
        {
            return true;
        }
        self.has_live_warm_clone()
    }

    pub(super) fn has_retiring_tts_for_delete(
        &self,
        is_speech_cpp: bool,
        is_audiocpp: bool,
    ) -> bool {
        self.retiring_tts.lock().ok().is_some_and(|list| {
            list.iter().any(|(weak, res)| {
                weak.strong_count() > 0
                    && ((is_speech_cpp && res.speech_worker.is_some())
                        || (is_audiocpp && res.audiocpp_worker.is_some())
                        || res.fallback_tts.is_some())
            })
        })
    }

    fn retire_tts_resources(
        &self,
        weak: std::sync::Weak<moss_voice_server::TtsBundle>,
        res: RetiringTtsResources,
    ) {
        if res.is_empty() {
            return;
        }
        if weak.strong_count() == 0 {
            res.terminate_all();
            return;
        }
        if let Ok(mut list) = self.retiring_tts.lock() {
            list.push((weak, res));
        }
        // 挂一个短周期回收线程（最多 60s，每 200ms 扫一次），在途那一句一说完立刻释放旧本地合成显存/内存
        let self_weak = self.self_weak.clone();
        let _ = std::thread::Builder::new()
            .name("voice-retiring-tts-reaper".into())
            .spawn(move || {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                while std::time::Instant::now() < deadline {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    let Some(builtin) = self_weak.upgrade() else {
                        break;
                    };
                    builtin.reap_retired_tts(false);
                    let still_pending = builtin
                        .retiring_tts
                        .lock()
                        .map(|list| !list.is_empty())
                        .unwrap_or(false);
                    if !still_pending {
                        break;
                    }
                }
            });
    }

    fn effective_tts_backend(
        &self,
        settings: &moss_voice::settings::VoiceSettings,
    ) -> EffectiveTtsBackend {
        let local = &settings.builtin_local;
        if local.managed_clone_active() {
            return EffectiveTtsBackend::ManagedClone;
        }
        if let Some(spec) = local
            .selected(ModelKind::Tts)
            .filter(|spec| self.models.path_if_installed(spec.id).is_some())
        {
            if spec.engine.uses_speech_runtime() {
                return EffectiveTtsBackend::SpeechCpp(spec.id);
            }
            if spec.engine.uses_audiocpp_runtime() {
                return EffectiveTtsBackend::AudioCpp(spec.id);
            }
            return EffectiveTtsBackend::Helper(spec.id);
        }
        match self.voice_slot_registry_state(moss_ai_protocol::registry::ModelSlotKind::VoiceTts) {
            Some(true) => EffectiveTtsBackend::Cloud,
            Some(false) => EffectiveTtsBackend::None,
            None => {
                if settings.builtin_models.tts.is_some() {
                    EffectiveTtsBackend::Cloud
                } else {
                    EffectiveTtsBackend::None
                }
            }
        }
    }

    fn effective_asr_is_local(
        &self,
        settings: &moss_voice::settings::VoiceSettings,
    ) -> Option<&'static str> {
        settings
            .builtin_local
            .selected(ModelKind::Asr)
            .filter(|spec| self.models.path_if_installed(spec.id).is_some())
            .map(|spec| spec.id)
    }

    /// 分类前后设置差异：能热替换的（TTS + 云端大模型 / 云端识别 / Jev）绝不重启服务不断连小智；
    /// 涉及本地 ASR/VAD/KWS、端口/MQTT、重型 GPU TTS 互换、受管克隆或回声↔对话模式切换时回退 P0 护栏重启。
    pub(super) fn classify_settings_change(
        &self,
        prev: &moss_voice::settings::VoiceSettings,
        next: &moss_voice::settings::VoiceSettings,
        secrets: SecretChanges,
        server_mode: ServerMode,
        has_active_turn: bool,
    ) -> SettingsApplyKind {
        if server_mode != ServerMode::Chat {
            return SettingsApplyKind::FullRestart;
        }
        if prev.builtin_colab.enabled || next.builtin_colab.enabled {
            return SettingsApplyKind::FullRestart;
        }
        let pl = &prev.builtin_local;
        let nl = &next.builtin_local;
        let infra_changed = prev.builtin_ws_port != next.builtin_ws_port
            || prev.builtin_http_port != next.builtin_http_port
            || prev.builtin_mqtt_enabled != next.builtin_mqtt_enabled
            || prev.builtin_mqtt_port != next.builtin_mqtt_port
            || prev.builtin_udp_port != next.builtin_udp_port
            || prev.builtin_person_memory_enabled != next.builtin_person_memory_enabled
            || prev.builtin_music.enabled != next.builtin_music.enabled
            || prev.builtin_music.directory != next.builtin_music.directory
            || pl.vad != nl.vad
            || pl.vad_model != nl.vad_model
            || pl.kws != nl.kws
            || pl.kws_model != nl.kws_model
            || pl.barge_in_mode != nl.barge_in_mode
            || pl.barge_in_ms != nl.barge_in_ms
            || pl.read_only_shortcuts != nl.read_only_shortcuts
            || pl.job_done_announce != nl.job_done_announce
            || pl.ignore_bystanders != nl.ignore_bystanders
            || pl.screen_preview_sync != nl.screen_preview_sync
            || pl.asr_homophone_fix != nl.asr_homophone_fix
            || pl.asr_beam_search != nl.asr_beam_search
            || pl.custom_hotwords != nl.custom_hotwords
            || pl.custom_asr_corrections != nl.custom_asr_corrections
            || pl.custom_tts_readings != nl.custom_tts_readings;
        if infra_changed {
            return SettingsApplyKind::FullRestart;
        }

        // 1) ASR
        let prev_local_asr = self.effective_asr_is_local(prev);
        let next_local_asr = self.effective_asr_is_local(next);
        let asr_reg =
            self.voice_slot_registry_state(moss_ai_protocol::registry::ModelSlotKind::VoiceAsr);
        let asr_changed = if prev_local_asr != next_local_asr {
            return SettingsApplyKind::FullRestart;
        } else if next_local_asr.is_some() {
            false
        } else {
            match asr_reg {
                Some(true) => false,
                Some(false) => return SettingsApplyKind::FullRestart,
                None => {
                    if next.builtin_models.asr.is_none() {
                        return SettingsApplyKind::FullRestart;
                    }
                    prev.builtin_models.asr != next.builtin_models.asr || secrets.asr
                }
            }
        };

        // 2) LLM
        let llm_reg =
            self.voice_slot_registry_state(moss_ai_protocol::registry::ModelSlotKind::VoiceLlm);
        let llm_available = match llm_reg {
            Some(valid) => valid,
            None => next.builtin_models.llm.is_some(),
        };
        if !llm_available {
            return SettingsApplyKind::FullRestart;
        }
        let llm_changed = (llm_reg.is_none()
            && (prev.builtin_models.llm != next.builtin_models.llm || secrets.llm))
            || pl.llm_fast_reply != nl.llm_fast_reply;

        // 3) Jev
        let jev_changed = pl.jev_filter_enabled != nl.jev_filter_enabled
            || pl.jev_unfinished_hold != nl.jev_unfinished_hold
            || pl.jev_fast_route != nl.jev_fast_route
            || pl.jev_tool_prune != nl.jev_tool_prune
            || pl.jev_memory_filter != nl.jev_memory_filter
            || pl.jev_model != nl.jev_model
            || prev.builtin_jev.active_profile != next.builtin_jev.active_profile
            || prev.builtin_jev.active().map(|p| (&p.url, &p.model))
                != next.builtin_jev.active().map(|p| (&p.url, &p.model))
            || secrets.jev;

        // 4) TTS
        let prev_tts = self.effective_tts_backend(prev);
        let next_tts = self.effective_tts_backend(next);
        if matches!(prev_tts, EffectiveTtsBackend::ManagedClone)
            || matches!(next_tts, EffectiveTtsBackend::ManagedClone)
        {
            let clone_changed = prev_tts != next_tts
                || pl.managed_indextts != nl.managed_indextts
                || pl.managed_gpt_sovits != nl.managed_gpt_sovits
                || (pl.tts_speed - nl.tts_speed).abs() > f32::EPSILON;
            if clone_changed {
                return SettingsApplyKind::FullRestart;
            }
        }
        if matches!(next_tts, EffectiveTtsBackend::None) {
            return SettingsApplyKind::FullRestart;
        }
        let prev_fb_speed =
            super::conversation::effective_fallback_tts_speed(&prev.builtin_models, pl, None);
        let next_fb_speed =
            super::conversation::effective_fallback_tts_speed(&next.builtin_models, nl, None);
        let fallback_sig =
            |local: &moss_voice::settings::BuiltinLocal| -> Vec<(&'static str, i32)> {
                super::conversation::fallback_candidates_for_settings(local, false, |id| {
                    self.models.path_if_installed(id)
                })
                .into_iter()
                .map(|c| (c.id, c.preferred_speaker))
                .collect()
            };
        let fallback_changed = fallback_sig(pl) != fallback_sig(nl);
        let tts_reg =
            self.voice_slot_registry_state(moss_ai_protocol::registry::ModelSlotKind::VoiceTts);
        let tts_changed = prev_tts != next_tts
            || fallback_changed
            || (prev_fb_speed - next_fb_speed).abs() > f32::EPSILON
            || match next_tts {
                EffectiveTtsBackend::Cloud => {
                    tts_reg.is_none()
                        && (prev.builtin_models.tts != next.builtin_models.tts || secrets.tts)
                }
                EffectiveTtsBackend::Helper(_)
                | EffectiveTtsBackend::SpeechCpp(_)
                | EffectiveTtsBackend::AudioCpp(_) => {
                    pl.tts_speaker != nl.tts_speaker
                        || (pl.tts_speed - nl.tts_speed).abs() > f32::EPSILON
                }
                EffectiveTtsBackend::ManagedClone | EffectiveTtsBackend::None => false,
            };
        if tts_changed {
            // 8 GB 显存不能同时常驻两个不同的重型 GPU 合成进程
            if prev_tts.is_heavy_gpu() && next_tts.is_heavy_gpu() && prev_tts != next_tts {
                return SettingsApplyKind::FullRestart;
            }
            // 同 helper 内切换不同 ONNX TTS 模型时若正在说话，退回护栏重启，避免覆盖在途朗读音色
            if matches!(prev_tts, EffectiveTtsBackend::Helper(_))
                && matches!(next_tts, EffectiveTtsBackend::Helper(_))
                && prev_tts != next_tts
                && has_active_turn
            {
                return SettingsApplyKind::FullRestart;
            }
        }

        if !tts_changed && !asr_changed && !llm_changed && !jev_changed {
            return SettingsApplyKind::None;
        }
        SettingsApplyKind::HotSwap {
            tts: tts_changed,
            asr: asr_changed,
            llm: llm_changed,
            jev: jev_changed,
        }
    }

    /// 按前后配置差异优先执行热替换（不断连、不腰斩在途句、失败保留旧组件）；必须重启时退回 P0 护栏重启。
    pub(super) fn apply_settings_change(
        &self,
        prev: &moss_voice::settings::VoiceSettings,
        secrets: SecretChanges,
    ) -> Result<AppliedMode, CenterError> {
        if !self.running() {
            let _lifecycle = self
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !self.running() {
                self.evict_unused_warm_clone(false);
                return Ok(AppliedMode::NotRunning);
            }
        }
        let fallback_to_restart = {
            let _lifecycle = self
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let (server_mode, has_active_turn) = {
                let guard = self
                    .server
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let Some(server) = guard.as_ref() else {
                    self.evict_unused_warm_clone(false);
                    return Ok(AppliedMode::NotRunning);
                };
                (server.mode(), server.has_active_turn())
            };
            self.reap_retired_tts(false);
            let next = self.settings();
            let (effective_prev, effective_secrets) = {
                let mut slot = self
                    .applied_runtime
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match slot.as_mut() {
                    Some(baseline) => {
                        baseline.pending_secrets.merge(secrets);
                        (baseline.settings.clone(), baseline.pending_secrets)
                    }
                    None => (prev.clone(), secrets),
                }
            };
            match self.classify_settings_change(
                &effective_prev,
                &next,
                effective_secrets,
                server_mode,
                has_active_turn,
            ) {
                SettingsApplyKind::None => {
                    if let Ok(mut slot) = self.applied_runtime.lock() {
                        *slot = Some(AppliedRuntimeBaseline {
                            settings: next,
                            pending_secrets: SecretChanges::default(),
                        });
                    }
                    return Ok(AppliedMode::HotSwapped);
                }
                SettingsApplyKind::FullRestart => true,
                SettingsApplyKind::HotSwap { tts, asr, llm, jev } => {
                    match self.try_hot_swap_locked(&next, tts, asr, llm, jev, has_active_turn)? {
                        HotSwapOutcome::Applied => {
                            if let Ok(mut slot) = self.applied_runtime.lock() {
                                *slot = Some(AppliedRuntimeBaseline {
                                    settings: next,
                                    pending_secrets: SecretChanges::default(),
                                });
                            }
                            return Ok(AppliedMode::HotSwapped);
                        }
                        HotSwapOutcome::FallbackToRestart => true,
                    }
                }
            }
        };
        if fallback_to_restart {
            let restarted = self.restart_if_running()?;
            return Ok(if restarted {
                AppliedMode::Restarted
            } else {
                AppliedMode::NotRunning
            });
        }
        Ok(AppliedMode::HotSwapped)
    }

    pub(super) fn try_hot_swap_locked(
        &self,
        next: &moss_voice::settings::VoiceSettings,
        swap_tts: bool,
        swap_asr: bool,
        swap_llm: bool,
        swap_jev: bool,
        has_active_turn: bool,
    ) -> Result<HotSwapOutcome, CenterError> {
        // 0) 构建任何新组件之前先采样当前账本指纹；热换结束时仅回写本次真正重建的槽位，
        // 防止并发账本写入的吊销在构建后被误采样进基线，导致后续后台同步误判 unchanged 漏掉吊销。
        let pre_fp = self.compute_voice_registry_fingerprint();
        // 1) 先把所有新组件在内存里完整构造好；任何一步报错直接返回，旧运行态丝毫不动（零成本回滚）
        let mut next_pipeline: Option<moss_voice_server::PipelineBundle> = None;
        if swap_asr || swap_llm || swap_jev {
            let current_pipe = {
                let guard = self
                    .server
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.as_ref().and_then(VoiceServer::snapshot_pipeline)
            };
            let Some(current_pipe) = current_pipe else {
                return Ok(HotSwapOutcome::FallbackToRestart);
            };
            let mut updated = (*current_pipe).clone();
            if swap_asr {
                let hotwords = self.hotwords(&next.builtin_local);
                let Some((asr, streaming_asr, asr_label, _, _)) =
                    self.resolve_cloud_voice_asr(next, &hotwords)?
                else {
                    return Ok(HotSwapOutcome::FallbackToRestart);
                };
                updated.asr = asr;
                updated.streaming_asr = streaming_asr;
                updated.asr_label = Some(asr_label);
            }
            if swap_llm {
                let colab = self.active_colab(next).ok().flatten();
                let Some(resolved_llm) = self.resolve_voice_llm(next, colab.as_ref())? else {
                    return Ok(HotSwapOutcome::FallbackToRestart);
                };
                let (llm, background_llm, timeout) = self.build_llm_providers(
                    &resolved_llm.url,
                    &resolved_llm.api_key,
                    &resolved_llm.model,
                    next.builtin_local.llm_fast_reply,
                )?;
                let fallback_llm = resolved_llm
                    .fallback
                    .and_then(|(fb_url, fb_key, fb_model)| {
                        OpenAiLlm::new(&fb_url, &fb_key, &fb_model)
                            .ok()
                            .map(|fb| {
                                fb.with_fast_reply(next.builtin_local.llm_fast_reply)
                                    .with_web_search_gate(self.llm_web_search_enabled.clone())
                            })
                            .map(|fb| Arc::new(fb) as Arc<dyn moss_voice_providers::Llm>)
                    });
                updated.llm = llm;
                updated.background_llm = Some(background_llm);
                updated.fallback_llm = fallback_llm;
                updated.llm_first_token_timeout = Some(timeout);
                updated.llm_label = Some(resolved_llm.diag_label);
            }
            if swap_jev {
                let (jev_filter, jev_label) =
                    self.build_jev_filter_and_label(&next.builtin_local)?;
                updated.jev_filter = jev_filter;
                updated.jev_label = Some(jev_label);
            }
            next_pipeline = Some(updated);
        }

        let built_tts = if swap_tts {
            // 热换 TTS 前先驱逐未使用的受管克隆保活进程（如试听残留的 3.8 GB IndexTTS），避免与新合成争显存
            self.evict_unused_warm_clone(false);
            match self.build_hot_swap_tts_bundle(next, has_active_turn) {
                Ok(HotSwapTtsBuild::FallbackToRestart) => {
                    return Ok(HotSwapOutcome::FallbackToRestart);
                }
                Ok(HotSwapTtsBuild::Ready {
                    bundle,
                    next_speech_worker,
                    reused_speech_worker,
                    next_audiocpp_worker,
                    reused_audiocpp_worker,
                    next_fallback_tts,
                }) => Some((
                    bundle,
                    next_speech_worker,
                    reused_speech_worker,
                    next_audiocpp_worker,
                    reused_audiocpp_worker,
                    next_fallback_tts,
                )),
                Err(err) => {
                    self.diagnostics.push_from(
                        moss_voice_server::DiagSource::Moss,
                        EventRecord::warn(
                            DiagCategory::Model,
                            format!(
                                "热替换语音合成失败（{}），已保留原运行中合成组件，在线设备不受影响",
                                err.message
                            ),
                        ),
                    );
                    return Err(err);
                }
            }
        } else {
            None
        };

        // 2) 全部构造成果就绪，先记录旧运行态标签再原子切入运行中 VoiceServer（供日志明确写出谁切到了谁）
        let mut old_asr_label: Option<String> = None;
        let mut old_llm_label: Option<String> = None;
        let mut old_jev_label: Option<String> = None;
        let mut old_tts_label: Option<String> = None;
        let new_asr_label = next_pipeline.as_ref().and_then(|p| p.asr_label.clone());
        let new_llm_label = next_pipeline.as_ref().and_then(|p| p.llm_label.clone());
        let new_jev_label = next_pipeline
            .as_ref()
            .and_then(|p| p.jev_label.clone().flatten());
        let new_tts_label = built_tts
            .as_ref()
            .and_then(|(bundle, ..)| bundle.label.clone());
        let old_tts_weak = {
            let guard = self
                .server
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(server) = guard.as_ref() else {
                // 极罕见：构建期间服务被手动停掉，清理刚新起的 worker
                if let Some((_, sw, _, aw, _, fb)) = built_tts {
                    if let Some(fb) = fb {
                        fb.terminate_all();
                    }
                    if let Some(w) = sw {
                        w.terminate();
                    }
                    if let Some(w) = aw {
                        w.terminate();
                    }
                }
                return Ok(HotSwapOutcome::FallbackToRestart);
            };
            let prev_pipe = server.snapshot_pipeline();
            if let Some(prev_pipe) = prev_pipe.as_ref() {
                old_asr_label = prev_pipe.asr_label.clone();
                old_llm_label = prev_pipe.llm_label.clone();
                old_jev_label = prev_pipe.jev_label.clone().flatten();
            }
            if let Some(prev_tts) = server.snapshot_tts() {
                old_tts_label = prev_tts.label.clone();
            }
            if let Some(mut pipeline) = next_pipeline {
                // Phase 4 / A11：仅当大模型变更时先标旧快照已取代，再切入新管线并推进后置单调代次，
                // 彻底消除切换窗口内新代次照片反向泄漏给旧模型的竞态。
                let post_gen = if swap_llm {
                    if let Some(prev) = prev_pipe.as_ref() {
                        prev.mark_llm_superseded();
                    }
                    let g = self.vision_auth_tracker.bump();
                    pipeline.reset_llm_lifecycle(g);
                    Some(g)
                } else {
                    None
                };
                if !server.replace_pipeline_with_vision_reset(pipeline, swap_llm) {
                    if let Some((_, sw, _, aw, _, fb)) = built_tts {
                        if let Some(fb) = fb {
                            fb.terminate_all();
                        }
                        if let Some(w) = sw {
                            w.terminate();
                        }
                        if let Some(w) = aw {
                            w.terminate();
                        }
                    }
                    return Ok(HotSwapOutcome::FallbackToRestart);
                }
                if let Some(g) = post_gen {
                    server.invalidate_vision_generation(g);
                }
            }
            if let Some((
                bundle,
                next_speech_worker,
                reused_speech_worker,
                next_audiocpp_worker,
                reused_audiocpp_worker,
                next_fallback_tts,
            )) = built_tts
            {
                let Some(old_weak) = server.replace_tts(bundle, true) else {
                    if let Some(fb) = next_fallback_tts {
                        fb.terminate_all();
                    }
                    if let Some(w) = next_speech_worker {
                        w.terminate();
                    }
                    if let Some(w) = next_audiocpp_worker {
                        w.terminate();
                    }
                    return Ok(HotSwapOutcome::FallbackToRestart);
                };
                Some((
                    old_weak,
                    next_speech_worker,
                    reused_speech_worker,
                    next_audiocpp_worker,
                    reused_audiocpp_worker,
                    next_fallback_tts,
                ))
            } else {
                None
            }
        };

        // 3) 交换宿主持有的 TTS 进程句柄并将旧句柄交给 Weak 回收器
        if let Some((
            old_weak,
            next_speech_worker,
            reused_speech_worker,
            next_audiocpp_worker,
            reused_audiocpp_worker,
            next_fallback_tts,
        )) = old_tts_weak
        {
            let mut retiring = RetiringTtsResources::default();
            if !reused_speech_worker && let Ok(mut slot) = self.speech_worker.lock() {
                retiring.speech_worker = slot.take();
                *slot = next_speech_worker;
            }
            if !reused_audiocpp_worker && let Ok(mut slot) = self.audiocpp_worker.lock() {
                retiring.audiocpp_worker = slot.take();
                *slot = next_audiocpp_worker;
            }
            if let Ok(mut slot) = self.fallback_tts.lock() {
                retiring.fallback_tts = slot.take();
                *slot = next_fallback_tts;
            }
            if let Ok(mut slot) = self.tts_warning.lock() {
                *slot = None;
            }
            self.retire_tts_resources(old_weak, retiring);
        }

        let mut parts: Vec<String> = Vec::new();
        let mut changes = serde_json::Map::new();
        let mut push_change =
            |kind_zh: &str, key: &str, from: Option<String>, to: Option<String>| {
                let desc = match (from.as_deref(), to.as_deref()) {
                    (Some(f), Some(t)) if f != t => format!("{kind_zh} {f} → {t}"),
                    (Some(f), Some(_)) => format!("{kind_zh} {f}（参数/地址/密钥更新）"),
                    (None, Some(t)) => format!("{kind_zh} → {t}"),
                    (Some(f), None) => format!("{kind_zh} {f} → 关闭"),
                    (None, None) => format!("{kind_zh}（未启用）"),
                };
                parts.push(desc);
                changes.insert(
                    key.to_owned(),
                    json!({
                        "from": from,
                        "to": to,
                    }),
                );
            };
        if swap_asr {
            push_change("识别", "asr", old_asr_label, new_asr_label);
        }
        if swap_jev {
            push_change("Jev", "jev", old_jev_label, new_jev_label);
        }
        if swap_llm {
            push_change("大模型", "llm", old_llm_label, new_llm_label);
        }
        if swap_tts {
            push_change("合成", "tts", old_tts_label, new_tts_label);
        }
        let summary = parts.join("；");
        self.diagnostics.push_from(
            moss_voice_server::DiagSource::Moss,
            EventRecord::info(
                DiagCategory::Model,
                format!("已热替换语音组件（{summary}），在线设备不断连、下一轮对话自动生效"),
            ),
        );
        if let Some(trace) = self.trace_on() {
            trace.record(
                "voice",
                SERVICE_FLOW,
                "service_hot_swap",
                &format!("热替换语音组件（{summary}）"),
                json!({
                    "tts": swap_tts,
                    "asr": swap_asr,
                    "llm": swap_llm,
                    "jev": swap_jev,
                    "changes": changes,
                }),
            );
        }
        let swapped_cloud_tts =
            swap_tts && matches!(self.effective_tts_backend(next), EffectiveTtsBackend::Cloud);
        if let Ok(mut st) = self.registry_sync_state.lock()
            && let Some(prev) = st.last_voice_fingerprint.as_mut()
        {
            if swap_llm {
                prev.voice_llm = pre_fp.voice_llm;
                prev.voice_vision = pre_fp.voice_vision;
            }
            if swap_asr {
                prev.voice_asr = pre_fp.voice_asr;
            }
            if swap_jev {
                prev.voice_jev = pre_fp.voice_jev;
            }
            if swapped_cloud_tts {
                prev.voice_tts = pre_fp.voice_tts;
            }
        }
        Ok(HotSwapOutcome::Applied)
    }

    /// 完整过程记录打开时返回记录器（关着时为 `None`，调用方什么都不做）。
    fn trace_on(&self) -> Option<laser_runtime::ProcessTrace> {
        self.host
            .api_service
            .process_trace()
            .filter(|trace| trace.enabled())
            .cloned()
    }

    /// 各类本地模型（判停、命令词、识别、合成）这次启动的实际情况。
    fn local_models_report(
        &self,
        local: &BuiltinLocal,
        running: Option<&RunningLocalSpec>,
        parts: &LocalParts,
        has_local_tts: bool,
        colab_tts: bool,
        chat_active: bool,
    ) -> Vec<Value> {
        if self.trace_on().is_none() {
            return Vec::new();
        }
        let loaded = running
            .map(RunningLocalSpec::loaded_ids)
            .unwrap_or_default();
        let local_vad = loaded.iter().any(|(kind, _)| *kind == ModelKind::Vad);
        [
            (ModelKind::Vad, "判停"),
            (ModelKind::Kws, "命令词抗噪"),
            (ModelKind::Asr, "识别"),
            (ModelKind::Tts, "合成"),
        ]
        .into_iter()
        .map(|(kind, name)| {
            if kind == ModelKind::Tts && local.managed_clone_active() && !colab_tts {
                let installed = local.managed_clone_prepared(self.models.root());
                let (loaded, outcome) = if parts.tts_promoted_fallback {
                    (false, "已切换备用本地合成")
                } else if !chat_active {
                    (false, "未加载，当前为回声测试模式")
                } else {
                    match &parts.pending_clone_load {
                        Some(super::managed_clone::PendingManagedCloneLoad::AlreadyReady(_)) => {
                            (true, "已加载")
                        }
                        Some(
                            super::managed_clone::PendingManagedCloneLoad::SpawnInBackground { .. },
                        ) => (false, "后台加载中"),
                        None => (false, "未加载"),
                    }
                };
                let (model_id, model) = match local.managed_gpt_sovits {
                    Some(variant) => (variant.id(), variant.label()),
                    None => ("indextts_2_5", "IndexTTS 2.5"),
                };
                return json!({"kind": name, "model_id": model_id, "model": model, "installed": installed, "loaded": loaded, "status": outcome});
            }
            let selected = local.selected(kind);
            let installed = selected.map(|spec| self.models.path_if_installed(spec.id).is_some());
            let chat_only = matches!(kind, ModelKind::Asr | ModelKind::Tts);
            let loaded_id = if chat_only && !chat_active {
                None
            } else {
                match kind {
                    ModelKind::Kws => parts.kws_active,
                    // 本地合成可能走辅助程序，也可能走 speech.cpp（Qwen3-TTS）：挂进了对话就算加载成功
                    ModelKind::Tts => has_local_tts
                        .then_some(selected)
                        .flatten()
                        .map(|spec| spec.id),
                    _ => loaded
                        .iter()
                        .find(|(loaded_kind, _)| *loaded_kind == kind)
                        .map(|(_, id)| *id),
                }
            };
            let status = match (selected, installed, loaded_id) {
                (None, _, _) => match kind {
                    ModelKind::Vad => "未开启（用能量判停）".to_owned(),
                    ModelKind::Asr | ModelKind::Tts => "未开启（用云端）".to_owned(),
                    _ => "未开启".to_owned(),
                },
                (Some(_), Some(false), _) => "选了但没安装，这次没用上".to_owned(),
                (Some(_), _, Some(_)) => "已加载".to_owned(),
                (Some(_), _, None) => match kind {
                    _ if chat_only && !chat_active => {
                        "没用上：未配好对话模型，当前为回声测试模式".to_owned()
                    }
                    ModelKind::Kws if !local_vad => {
                        "没用上：命令词检测跑在本地判停上，本地判停没开".to_owned()
                    }
                    ModelKind::Tts if colab_tts => "没用上：合成由 Colab 接管".to_owned(),
                    _ => "没用上".to_owned(),
                },
            };
            json!({
                "kind": name,
                "model_id": selected.map(|spec| spec.id),
                "model": selected.map(|spec| spec.label),
                "installed": installed,
                "loaded": loaded_id.is_some(),
                "status": status,
            })
        })
        .collect()
    }

    /// 服务启动成功：写一步“启动了什么”（端口、对话用的模型、每类本地模型的情况）。
    fn trace_service_start(
        &self,
        server: &VoiceServer,
        local_models: Vec<Value>,
        model_labels: Option<Vec<String>>,
    ) {
        let Some(trace) = self.trace_on() else {
            return;
        };
        let summary: Vec<String> = local_models
            .iter()
            .map(|item| {
                let kind = item["kind"].as_str().unwrap_or("");
                match item["model"].as_str() {
                    Some(model) => {
                        format!("{kind} {model} {}", item["status"].as_str().unwrap_or(""))
                    }
                    None => format!("{kind} {}", item["status"].as_str().unwrap_or("")),
                }
            })
            .collect();
        let step = format!(
            "内置语音服务启动：设备连接端口 {}，OTA 端口 {}；{}；本地模型：{}",
            server.ws_port(),
            server.http_port(),
            match &model_labels {
                Some(labels) => format!("对话模式（{}）", labels.join("、")),
                None => "回声测试模式（没配好识别 / 大模型 / 合成）".to_owned(),
            },
            summary.join("；")
        );
        trace.record(
            "voice",
            SERVICE_FLOW,
            "service_start",
            &step,
            json!({
                "ws_port": server.ws_port(),
                "http_port": server.http_port(),
                "mqtt": server.mqtt_ports().map(|ports| json!({"port": ports.port, "udp_port": ports.udp_port})),
                "mode": if model_labels.is_some() { "chat" } else { "echo" },
                "models": model_labels,
                "local_models": local_models,
            }),
        );
    }

    pub(super) fn invalidate_running_vision_generation(&self, next_gen: u64) {
        if let Ok(guard) = self.server.lock()
            && let Some(server) = guard.as_ref()
        {
            server.invalidate_vision_generation(next_gen);
        }
    }

    /// Phase 4 / PR-10 & PR-11：统一模型供应商账本写事务完成并在锁外触发语音运行态同步。
    /// - 绝不在 HTTP 请求线程上阻塞等待 `lifecycle` 锁或整机重启（避免占用 `ConnPermit` / 界面卡死）；
    /// - 空闲可拿锁时立即做微秒级选择性热换（仅重建实际变动的槽位、绝不无故清图或重复预热付费 TTS）；
    /// - 若 `lifecycle` 锁正被 `start`/`restart_if_running` 持有，或回声模式三槽已齐需整机重启，
    ///   立刻返回 `applied_mode: "pending"` 并交由单一后台合并线程完成后回写 `voice_sync_state`。
    pub fn sync_provider_registry(
        &self,
        saved_revision: u64,
    ) -> laser_runtime::provider_registry::RegistrySyncOutcome {
        use laser_runtime::provider_registry::RegistrySyncOutcome;

        match self.lifecycle.try_lock() {
            Ok(life) => {
                let action = self.apply_registry_sync_locked(saved_revision);
                drop(life);
                match action {
                    RegistrySyncAction::Done(outcome) => outcome,
                    RegistrySyncAction::NeedsBackgroundRestart { applied_revision } => {
                        self.schedule_background_registry_sync(saved_revision);
                        RegistrySyncOutcome::pending(saved_revision, applied_revision)
                    }
                }
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                // `start` / `restart_if_running` 正在持 `lifecycle` 锁加载模型：
                // HTTP 线程绝不阻塞；先按 5 槽指纹判断是否需要即刻推进视觉代次止血，再交后台合并线程接管。
                let curr_fp = self.compute_voice_registry_fingerprint();
                let (applied_revision, need_early_vision_bump) = {
                    let st = self
                        .registry_sync_state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let need_bump = st.last_voice_fingerprint.as_ref().is_none_or(|prev| {
                        prev.voice_llm != curr_fp.voice_llm
                            || prev.voice_vision != curr_fp.voice_vision
                    });
                    (st.last_applied_revision, need_bump)
                };
                if need_early_vision_bump {
                    let next_gen = self.vision_auth_tracker.bump();
                    self.invalidate_running_vision_generation(next_gen);
                }
                self.schedule_background_registry_sync(saved_revision);
                RegistrySyncOutcome::pending(saved_revision, applied_revision)
            }
            Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                let life = poisoned.into_inner();
                let action = self.apply_registry_sync_locked(saved_revision);
                drop(life);
                match action {
                    RegistrySyncAction::Done(outcome) => outcome,
                    RegistrySyncAction::NeedsBackgroundRestart { applied_revision } => {
                        self.schedule_background_registry_sync(saved_revision);
                        RegistrySyncOutcome::pending(saved_revision, applied_revision)
                    }
                }
            }
        }
    }

    fn schedule_background_registry_sync(&self, saved_revision: u64) {
        let should_spawn = {
            let mut st = self
                .registry_sync_state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            st.desired_revision = st.desired_revision.max(saved_revision);
            if st.worker_running {
                false
            } else {
                st.worker_running = true;
                true
            }
        };
        if !should_spawn {
            return;
        }
        let weak = self.self_weak.clone();
        let spawned = std::thread::Builder::new()
            .name("voice-registry-sync".into())
            .spawn(move || {
                loop {
                    let Some(builtin) = weak.upgrade() else {
                        break;
                    };
                    let target_rev = {
                        let st = builtin
                            .registry_sync_state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        st.desired_revision
                    };
                    let action = {
                        let _life = builtin
                            .lifecycle
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        builtin.apply_registry_sync_locked(target_rev)
                    };
                    let outcome = match action {
                        RegistrySyncAction::Done(outcome) => outcome,
                        RegistrySyncAction::NeedsBackgroundRestart { applied_revision } => {
                            match builtin.restart_if_running() {
                                Ok(true) => {
                                    let curr_mode = builtin
                                        .server
                                        .lock()
                                        .ok()
                                        .and_then(|g| g.as_ref().map(VoiceServer::mode));
                                    if curr_mode == Some(ServerMode::Chat) {
                                        if let Ok(mut st) = builtin.registry_sync_state.lock() {
                                            st.last_applied_revision =
                                                st.last_applied_revision.max(target_rev);
                                            st.revoked_slots.clear();
                                            st.last_sync_error = None;
                                        }
                                        builtin.diagnostics.push_from(
                                            moss_voice_server::DiagSource::Moss,
                                            EventRecord::info(
                                                DiagCategory::Model,
                                                format!(
                                                    "统一模型供应商账本已补齐语音槽位（修订号 #{target_rev}），内置语音服务已从回声模式自动重启进入对话模式"
                                                ),
                                            ),
                                        );
                                        laser_runtime::provider_registry::RegistrySyncOutcome {
                                            saved_registry_revision: target_rev,
                                            applied_voice_registry_revision: target_rev,
                                            applied_mode: "restarted".into(),
                                            last_sync_error: None,
                                            revoked_slots: Vec::new(),
                                        }
                                    } else {
                                        laser_runtime::provider_registry::RegistrySyncOutcome {
                                            saved_registry_revision: target_rev,
                                            applied_voice_registry_revision: applied_revision,
                                            applied_mode: "echo_mode".into(),
                                            last_sync_error: Some(
                                                "语音服务重启后仍处于回声模式，请核对识别、大模型与合成槽位"
                                                    .into(),
                                            ),
                                            revoked_slots: Vec::new(),
                                        }
                                    }
                                }
                                Ok(false) => {
                                    laser_runtime::provider_registry::RegistrySyncOutcome::not_running(
                                        target_rev,
                                    )
                                }
                                Err(err) => {
                                    laser_runtime::provider_registry::RegistrySyncOutcome {
                                        saved_registry_revision: target_rev,
                                        applied_voice_registry_revision: applied_revision,
                                        applied_mode: "error".into(),
                                        last_sync_error: Some(err.message),
                                        revoked_slots: Vec::new(),
                                    }
                                }
                            }
                        }
                    };
                    builtin.host.api_service.update_voice_sync_state(outcome);

                    let mut st = builtin
                        .registry_sync_state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if st.desired_revision <= target_rev {
                        st.worker_running = false;
                        break;
                    }
                }
            });
        if spawned.is_err()
            && let Ok(mut st) = self.registry_sync_state.lock()
        {
            st.worker_running = false;
        }
    }

    /// 持有 `lifecycle` 锁时执行一次选择性账本热同步（或判定需要锁外整机重启）。
    fn apply_registry_sync_locked(&self, saved_revision: u64) -> RegistrySyncAction {
        use laser_runtime::provider_registry::RegistrySyncOutcome;

        let (mode, current_pipe, current_tts) = {
            let guard = self
                .server
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(server) = guard.as_ref() else {
                drop(guard);
                if let Ok(mut st) = self.registry_sync_state.lock() {
                    st.last_applied_revision = st.last_applied_revision.max(saved_revision);
                    st.last_voice_fingerprint = None;
                    st.revoked_slots.clear();
                    st.last_sync_error = None;
                }
                return RegistrySyncAction::Done(RegistrySyncOutcome::not_running(saved_revision));
            };
            (
                server.mode(),
                server.snapshot_pipeline(),
                server.snapshot_tts(),
            )
        };

        let settings = self.settings();
        let curr_fp = self.compute_voice_registry_fingerprint();

        if mode != ServerMode::Chat {
            let applied_revision = self
                .registry_sync_state
                .lock()
                .map(|st| st.last_applied_revision)
                .unwrap_or(0);
            let local = &settings.builtin_local;
            let colab_active = settings.builtin_colab.active(self.has_colab_secret());
            let llm_needs_cloud = !colab_active;
            let asr_needs_cloud =
                !(local.asr && self.models.path_if_installed(&local.asr_model).is_some());
            let tts_needs_cloud = !(colab_active
                || local.managed_clone_prepared(self.models.root())
                || (local.tts && self.models.path_if_installed(&local.tts_model).is_some()));
            let llm_reg_ok = !llm_needs_cloud
                || self
                    .voice_slot_registry_state(moss_ai_protocol::registry::ModelSlotKind::VoiceLlm)
                    .is_none()
                || curr_fp.voice_llm.outbound_ok;
            let asr_reg_ok = !asr_needs_cloud
                || self
                    .voice_slot_registry_state(moss_ai_protocol::registry::ModelSlotKind::VoiceAsr)
                    .is_none()
                || curr_fp.voice_asr.outbound_ok;
            let tts_reg_ok = !tts_needs_cloud
                || self
                    .voice_slot_registry_state(moss_ai_protocol::registry::ModelSlotKind::VoiceTts)
                    .is_none()
                || curr_fp.voice_tts.outbound_ok;
            let ready_for_chat = self.all_voice_chat_sections_ready(&settings)
                && llm_reg_ok
                && asr_reg_ok
                && tts_reg_ok;
            if ready_for_chat {
                return RegistrySyncAction::NeedsBackgroundRestart { applied_revision };
            }
            let mut unready_slots = Vec::new();
            if llm_needs_cloud
                && (self
                    .voice_slot_registry_state(moss_ai_protocol::registry::ModelSlotKind::VoiceLlm)
                    == Some(false)
                    || !curr_fp.voice_llm.outbound_ok)
            {
                unready_slots.push("voice_llm".into());
            }
            if asr_needs_cloud
                && (self
                    .voice_slot_registry_state(moss_ai_protocol::registry::ModelSlotKind::VoiceAsr)
                    == Some(false)
                    || !curr_fp.voice_asr.outbound_ok)
            {
                unready_slots.push("voice_asr".into());
            }
            if tts_needs_cloud
                && (self
                    .voice_slot_registry_state(moss_ai_protocol::registry::ModelSlotKind::VoiceTts)
                    == Some(false)
                    || !curr_fp.voice_tts.outbound_ok)
            {
                unready_slots.push("voice_tts".into());
            }
            return RegistrySyncAction::Done(RegistrySyncOutcome {
                saved_registry_revision: saved_revision,
                applied_voice_registry_revision: applied_revision,
                applied_mode: "echo_mode".into(),
                last_sync_error: Some(
                    "语音服务当前处于回声模式：识别、大模型或合成槽位尚未全部就绪".into(),
                ),
                revoked_slots: unready_slots,
            });
        }

        let Some(current_pipe) = current_pipe else {
            return RegistrySyncAction::Done(RegistrySyncOutcome::not_running(saved_revision));
        };

        let (prev_fp, prev_revoked, prev_error) = {
            let st = self
                .registry_sync_state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                st.last_voice_fingerprint.clone(),
                st.revoked_slots.clone(),
                st.last_sync_error.clone(),
            )
        };
        let llm_changed = prev_fp
            .as_ref()
            .is_none_or(|p| p.voice_llm != curr_fp.voice_llm);
        let asr_changed = prev_fp
            .as_ref()
            .is_none_or(|p| p.voice_asr != curr_fp.voice_asr);
        let tts_changed = prev_fp
            .as_ref()
            .is_none_or(|p| p.voice_tts != curr_fp.voice_tts);
        let jev_changed = prev_fp
            .as_ref()
            .is_none_or(|p| p.voice_jev != curr_fp.voice_jev);
        let vision_changed = prev_fp
            .as_ref()
            .is_none_or(|p| p.voice_vision != curr_fp.voice_vision);

        if !llm_changed && !asr_changed && !tts_changed && !jev_changed && !vision_changed {
            if let Ok(mut st) = self.registry_sync_state.lock() {
                st.last_applied_revision = st.last_applied_revision.max(saved_revision);
                st.last_voice_fingerprint = Some(curr_fp);
            }
            return RegistrySyncAction::Done(RegistrySyncOutcome {
                saved_registry_revision: saved_revision,
                applied_voice_registry_revision: saved_revision,
                applied_mode: "unchanged".into(),
                last_sync_error: prev_error,
                revoked_slots: prev_revoked,
            });
        }

        // 前置止血：仅当 `voice_llm` 或 `voice_vision` 实际变动时才推进视觉代次并作废旧图；
        // 若 `voice_llm` 变动，先标旧管线快照 `llm_superseded = true`，杜绝切换窗口内新代次照片发给旧模型。
        if llm_changed {
            current_pipe.mark_llm_superseded();
        }
        if llm_changed || vision_changed {
            let pre_gen = self.vision_auth_tracker.bump();
            self.invalidate_running_vision_generation(pre_gen);
        }

        let local = &settings.builtin_local;
        let colab = self.active_colab(&settings).ok().flatten();
        let mut revoked_slots: Vec<String> = prev_revoked
            .into_iter()
            .filter(|slot| match slot.as_str() {
                "voice_llm" => !llm_changed,
                "voice_asr" => !asr_changed,
                "voice_jev" => !jev_changed,
                "voice_tts" => !tts_changed,
                _ => true,
            })
            .collect();
        let mut errors: Vec<String> = Vec::new();

        let mut next_pipeline =
            (llm_changed || asr_changed || jev_changed).then(|| (*current_pipe).clone());

        // 1) voice_llm（仅当 voice_llm 或其备用槽指纹变动时重建）
        if llm_changed && let Some(updated) = next_pipeline.as_mut() {
            match self.resolve_voice_llm(&settings, colab.as_ref()) {
                Ok(Some(resolved)) => {
                    match self.build_llm_providers(
                        &resolved.url,
                        &resolved.api_key,
                        &resolved.model,
                        local.llm_fast_reply,
                    ) {
                        Ok((llm, background_llm, timeout)) => {
                            let fallback_llm =
                                resolved.fallback.and_then(|(fb_url, fb_key, fb_model)| {
                                    OpenAiLlm::new(&fb_url, &fb_key, &fb_model)
                                        .ok()
                                        .map(|fb| {
                                            fb.with_fast_reply(local.llm_fast_reply)
                                                .with_web_search_gate(
                                                    self.llm_web_search_enabled.clone(),
                                                )
                                        })
                                        .map(|fb| {
                                            Arc::new(fb) as Arc<dyn moss_voice_providers::Llm>
                                        })
                                });
                            updated.llm = llm;
                            updated.background_llm = Some(background_llm);
                            updated.fallback_llm = fallback_llm;
                            updated.llm_first_token_timeout = Some(timeout);
                            updated.llm_label = Some(resolved.diag_label);
                        }
                        Err(err) => {
                            let revoked: Arc<dyn moss_voice_providers::Llm> =
                                Arc::new(moss_voice_server::RevokedLlm::new(err.message.clone()));
                            updated.llm = revoked.clone();
                            updated.background_llm = Some(revoked);
                            updated.fallback_llm = None;
                            updated.llm_label = Some("LLM:已停用".into());
                            revoked_slots.push("voice_llm".into());
                            errors.push(format!("voice_llm: {}", err.message));
                        }
                    }
                }
                Ok(None) => {
                    let reason = "未配置语音大模型，请在统一模型供应商账本重新绑定或填写旧配置";
                    let revoked: Arc<dyn moss_voice_providers::Llm> =
                        Arc::new(moss_voice_server::RevokedLlm::new(reason));
                    updated.llm = revoked.clone();
                    updated.background_llm = Some(revoked);
                    updated.fallback_llm = None;
                    updated.llm_label = Some("LLM:未配置".into());
                    revoked_slots.push("voice_llm".into());
                }
                Err(err) => {
                    let revoked: Arc<dyn moss_voice_providers::Llm> =
                        Arc::new(moss_voice_server::RevokedLlm::new(err.message.clone()));
                    updated.llm = revoked.clone();
                    updated.background_llm = Some(revoked);
                    updated.fallback_llm = None;
                    updated.llm_label = Some("LLM:已停用".into());
                    revoked_slots.push("voice_llm".into());
                    errors.push(format!("voice_llm: {}", err.message));
                }
            }
        }

        // 2) voice_asr（仅当 voice_asr 变动且非本地 ASR 接管时热换）
        let local_asr_active =
            local.asr && self.models.path_if_installed(&local.asr_model).is_some();
        if asr_changed
            && !local_asr_active
            && let Some(updated) = next_pipeline.as_mut()
        {
            let hotwords = self.hotwords(local);
            match self.resolve_cloud_voice_asr(&settings, &hotwords) {
                Ok(Some((asr, streaming, label, _, _))) => {
                    updated.asr = asr;
                    updated.streaming_asr = streaming;
                    updated.asr_label = Some(label);
                }
                Ok(None) => {
                    updated.asr =
                        Arc::new(moss_voice_server::RevokedAsr::new("未配置语音识别模型"));
                    updated.streaming_asr = None;
                    updated.asr_label = Some("ASR:未配置".into());
                    revoked_slots.push("voice_asr".into());
                }
                Err(err) => {
                    updated.asr = Arc::new(moss_voice_server::RevokedAsr::new(err.message.clone()));
                    updated.streaming_asr = None;
                    updated.asr_label = Some("ASR:已停用".into());
                    revoked_slots.push("voice_asr".into());
                    errors.push(format!("voice_asr: {}", err.message));
                }
            }
        }

        // 3) voice_jev（仅当 voice_jev 变动时重建）
        if jev_changed && let Some(updated) = next_pipeline.as_mut() {
            match self.build_jev_filter_and_label(local) {
                Ok((filter, label)) => {
                    updated.jev_filter = filter;
                    updated.jev_label = Some(label);
                }
                Err(err) => {
                    updated.jev_filter = None;
                    updated.jev_label = Some(None);
                    revoked_slots.push("voice_jev".into());
                    errors.push(format!("voice_jev: {}", err.message));
                }
            }
        }

        // 4) voice_tts（仅当 voice_tts 变动且非 Colab / 非受管克隆 / 非本地 TTS 接管时热换；绝不触发云端收费预热）
        let local_tts_active = colab.is_some()
            || local.managed_clone_active()
            || (local.tts && self.models.path_if_installed(&local.tts_model).is_some());
        let next_tts_bundle: Option<moss_voice_server::TtsBundle> = if tts_changed
            && !local_tts_active
        {
            match self.resolve_cloud_voice_tts(&settings) {
                Ok(Some((tts, streaming, label, _, _))) => {
                    let mut bundle = moss_voice_server::TtsBundle::new(tts);
                    bundle.fallback_tts = current_tts.as_ref().and_then(|t| t.fallback_tts.clone());
                    bundle.playback_start_ms = Some(if streaming {
                        STREAMING_PLAYBACK_START_MS
                    } else {
                        ServerConfig::default().playback_start_ms
                    });
                    bundle.label = Some(label);
                    Some(bundle)
                }
                Ok(None) => {
                    let mut bundle = moss_voice_server::TtsBundle::new(Arc::new(
                        moss_voice_server::RevokedTts::new("未配置语音合成模型"),
                    ));
                    bundle.fallback_tts = None;
                    bundle.label = Some("TTS:未配置".into());
                    revoked_slots.push("voice_tts".into());
                    Some(bundle)
                }
                Err(err) => {
                    let mut bundle = moss_voice_server::TtsBundle::new(Arc::new(
                        moss_voice_server::RevokedTts::new(err.message.clone()),
                    ));
                    bundle.fallback_tts = None;
                    bundle.label = Some("TTS:已停用".into());
                    revoked_slots.push("voice_tts".into());
                    errors.push(format!("voice_tts: {}", err.message));
                    Some(bundle)
                }
            }
        } else {
            None
        };

        // 5) 原子切入运行中 VoiceServer；新管线切入后再推进一次后置视觉代次（A11 反向泄漏闭环）
        let applied = {
            let guard = self
                .server
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(server) = guard.as_ref() {
                let mut post_vision_gen: Option<u64> = None;
                let pipe_ok = match next_pipeline {
                    Some(mut pipeline) => {
                        if llm_changed {
                            let g = self.vision_auth_tracker.bump();
                            pipeline.reset_llm_lifecycle(g);
                            post_vision_gen = Some(g);
                        }
                        server.replace_pipeline_with_vision_reset(pipeline, llm_changed)
                    }
                    None => true,
                };
                if pipe_ok && (llm_changed || vision_changed) {
                    let g = post_vision_gen.unwrap_or_else(|| self.vision_auth_tracker.bump());
                    server.invalidate_vision_generation(g);
                }
                let tts_ok = match next_tts_bundle {
                    Some(bundle) => server.replace_tts(bundle, false).is_some(),
                    None => true,
                };
                pipe_ok && tts_ok
            } else {
                false
            }
        };
        if !applied {
            return RegistrySyncAction::Done(RegistrySyncOutcome::not_running(saved_revision));
        }

        let last_sync_error = (!errors.is_empty()).then(|| errors.join("；"));
        if let Ok(mut st) = self.registry_sync_state.lock() {
            st.last_applied_revision = st.last_applied_revision.max(saved_revision);
            st.last_voice_fingerprint = Some(curr_fp);
            st.revoked_slots = revoked_slots.clone();
            st.last_sync_error = last_sync_error.clone();
        }

        if revoked_slots.is_empty() {
            self.diagnostics.push_from(
                moss_voice_server::DiagSource::Moss,
                EventRecord::info(
                    DiagCategory::Model,
                    format!(
                        "统一模型供应商账本已同步到运行中语音服务（修订号 #{saved_revision}），下一轮对话自动生效"
                    ),
                ),
            );
        } else {
            let summary = revoked_slots.join("、");
            self.diagnostics.push_from(
                moss_voice_server::DiagSource::Moss,
                EventRecord::warn(
                    DiagCategory::Model,
                    format!(
                        "统一模型供应商账本变更已即刻阻断失效语音槽位（{summary}），不再复用旧凭据"
                    ),
                )
                .detail(errors.join("；")),
            );
        }

        RegistrySyncAction::Done(RegistrySyncOutcome {
            saved_registry_revision: saved_revision,
            applied_voice_registry_revision: saved_revision,
            applied_mode: if revoked_slots.is_empty() {
                "hot_swapped".into()
            } else {
                "hot_swapped_with_revoked".into()
            },
            last_sync_error,
            revoked_slots,
        })
    }

    pub(super) fn running(&self) -> bool {
        self.server
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }
}
