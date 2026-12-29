//! 内置语音服务编排核心（设备登记、对话流水线、本地模型、视觉、家居、唤醒词、固件与 USB 配网；零 Tauri/UI 依赖）。

use std::sync::{Arc, Mutex};

use moss_voice::local_models::{self, Engine, ModelKind, ModelManager};
use moss_voice::settings::BuiltinLocal;
use moss_voice::{CenterError, ProviderKind, Section, VoiceMode};
use moss_voice_providers::assemblyai::AssemblyAiAsr;
use moss_voice_providers::audio_cpp::{AudioCppTts, AudioCppVoiceRef, AudioCppWorker};
use moss_voice_providers::dashscope::DashscopeTts;
use moss_voice_providers::deepgram::{DeepgramAsr, DeepgramTts};
use moss_voice_providers::doubao::{DoubaoAsr, DoubaoTts};
use moss_voice_providers::edge::EdgeTts;
use moss_voice_providers::elevenlabs::ElevenLabsTts;
use moss_voice_providers::fish::FishTts;
use moss_voice_providers::gpt_sovits::GptSovitsTts;
use moss_voice_providers::local::{
    AsrEngine, HELPER_FILE, LocalAsr, LocalHelper, LocalStreamingAsr, LocalTts, TtsEngine,
    VadEngine, VadParams,
};
use moss_voice_providers::openai::{OpenAiAsr, OpenAiLlm, OpenAiTts};
use moss_voice_providers::speech_cpp::{SpeechCppTts, SpeechCppWorker};
use moss_voice_providers::{Asr, StreamingAsr, Tts};
use moss_voice_server::{
    Conversation, ConversationSettings, DeviceRegistry, DeviceStatus, DeviceVisit, DiagCategory,
    EnergyVad, EventRecord, HostTools, JevFilterOptions, LocalVadFactory, OpenRouterDecisionClient,
    ServerConfig, ServerMode, ToolContext, ToolHost, ToolHostResult, Vad, VadConfig, VadEvent,
    VadFactory, VoiceJevFilter, VoiceServer,
};
use serde_json::Value;

const TOKEN_SECRET_NAME: &str = "voice.device_token_secret";
/// 流式合成与批量合成播放前攒的音频（3 帧预缓冲 + 2 帧服务端余量 = 300 ms，避免首轮连发后立即欠载）
const STREAMING_PLAYBACK_START_MS: u32 = 300;

use moss_voice_server::memory::{MemoryRecord, MemoryService, VoiceMemoryStore};
use moss_voice_server::person_context::{
    CalibrationReport, CalibrationSample, IdentityRequest, IdentityResolver, PersonContext,
    PersonMemoryStore, PersonScope, PersonSummary, SpeakerTemplate, match_embedding,
};

use moss_voice_server::ToolExecutor;
use moss_voice_server::home_tools::{HomeAvailability, HomeHost, HomeTools};
use moss_voice_server::plugins::runtime::{CombinedTools, InfoTools, PluginHost};

use moss_voice_server::firmware::sha256_hex;
use moss_voice_server::persona::{
    CustomRole, PersonaConfig, PersonaStore, PersonaSwitch, PersonaTools,
};

mod ai_test;
mod ai_test_asr;
mod ai_test_senses;
mod asr_corpus;
mod bench_recordings;
mod camera_host;
mod chain_test;
mod chat_log;
mod colab;
mod colab_runner;
mod conversation;
mod debug_inject;
mod devices;
mod enable_after_download;
mod firmware;
mod home;
mod laya_jev;
mod lifecycle;
mod managed_clone;
pub(crate) mod memory;
pub use managed_clone::CloneAction;
mod models;
mod music;
mod paths;
mod plugins;
mod registry_bridge;
mod scheme_latency;
mod settings;
mod slot_probe;
mod speaker;
mod status;
mod tool_host;
mod tts_bench;
mod tts_bench_fish;
mod tts_preview;
mod usb_provision;
mod vision;
mod wakeword;

#[cfg(test)]
mod agent_tests;
#[cfg(test)]
mod binding_switch_tests;
#[cfg(test)]
mod device_switch_tests;
#[cfg(test)]
mod enable_after_download_tests;
#[cfg(test)]
mod local_runtime_tests;
#[cfg(test)]
mod local_vision_tests;
#[cfg(test)]
mod phase4_registry_tests;

use self::camera_host::*;
use self::colab::*;
use self::conversation::*;
use self::debug_inject::*;
use self::devices::*;
use self::enable_after_download::EnableAfterDownload;
use self::firmware::*;
use self::home::*;
use self::laya_jev::*;
use self::lifecycle::*;
pub use self::lifecycle::{BuiltinState, autostart, init, record_moss_event};
use self::managed_clone::ManagedCloneState;
use self::memory::*;
use self::music::*;
use self::paths::*;
use self::plugins::*;
use self::registry_bridge::*;
use self::scheme_latency::SchemeLatencyStore;
use self::settings::*;
use self::speaker::*;
use self::status::*;
use self::tool_host::*;
use self::tts_preview::*;
use self::vision::*;
use self::wakeword::*;

pub struct BuiltinVoice {
    #[cfg_attr(test, allow(dead_code))]
    self_weak: std::sync::Weak<BuiltinVoice>,
    host: Arc<laser_host::HostApplication>,
    /// 串行化启停与重启编排，避免加载本地模型/扫描音乐时长时间阻塞 `self.server` 状态轮询。
    lifecycle: Mutex<()>,
    server: Arc<Mutex<Option<VoiceServer>>>,
    agent_epoch: Arc<Mutex<moss_agent::engine::AgentSettingsEpoch>>,
    /// 仅内存、重启即清的实时对话调试流总开关（与持久配置同步，并与 DbRegistry 共享）
    debug_trace_enabled: Arc<std::sync::atomic::AtomicBool>,
    /// 大模型服务端原生联网搜索实时开关（随 `voice_plugins_save` 即时更新，无需重启服务断连小智）
    llm_web_search_enabled: Arc<std::sync::atomic::AtomicBool>,
    /// 对话记录关闭/清空代次：每次关闭或清表递增，防止在途轮次回写数据库
    chat_log_epoch: Arc<std::sync::atomic::AtomicU64>,
    /// VA2 #4 本机 AI 调试注入令牌与端口运行态（随开关热启停、24 小时自动作废）
    debug_inject: Arc<Mutex<DebugInjectRuntime>>,
    /// 宿主持有的唯一调试入口门禁（由宿主启停与计时过期，语音服务启动时共享同一实例）
    debug_gate: Arc<moss_voice_server::debug_api::DebugApiGate>,
    /// 宿主持有的唯一 `127.0.0.1` 调试 HTTP 监听句柄（与语音服务启停独立）
    debug_listener: Arc<Mutex<Option<ai_test::DebugListenerHandle>>>,
    /// 调试监听器代次号（单调递增，确保旧监听收尾退出绝不清掉新监听的自环保护与句柄槽）
    debug_listener_gen_seq: std::sync::atomic::AtomicU64,
    /// 所有仍持有 OS 套接字（含正在排空的旧代）的调试监听端口集合（`generation -> port`）
    debug_listener_live_ports: Arc<Mutex<std::collections::HashMap<u64, u16>>>,
    /// 调试入口全站测试单飞互斥标记（同一时间最多运行一个测试）
    ai_test_busy: Arc<std::sync::atomic::AtomicBool>,
    /// 活跃调试测试（槽位/整链/离线合成）按令牌代次标记的取消广播发送端：关开关、重开、过期或退出桌面时精准中止
    active_ai_test_cancels: Mutex<Vec<ai_test::ActiveAiTestCancelEntry>>,
    /// 24 小时调试配额文件读写与原子预扣串行锁
    debug_quota_lock: Arc<Mutex<()>>,
    /// 当前令牌在进程内存中的配额最高已用水位（`(token_sha256, max_reserved)`），防止手动改小磁盘配额文件绕过上限
    debug_quota_high_water: Mutex<Option<(String, u32)>>,
    /// 桌面主窗口「允许 AI 看下一张照片」签发的一次性 5 分钟有效内存许可（关开关/过期/重开/重启均自动作废）
    debug_camera_view_grant: Mutex<Option<ai_test_senses::CameraViewGrant>>,
    memory: Arc<MemoryService>,
    speaker: Arc<moss_voice_server::speaker_enrollment::SpeakerEnrollment>,
    speaker_backend: Arc<DesktopSpeakerBackend>,
    personal: Arc<PersonContext>,
    identity: Arc<DesktopIdentity>,
    home_control: Arc<moss_home::HomeControlCoordinator>,
    /// 最近一次自动启动失败的原因（语音链路为内置服务时随 MOSS 启动）
    last_error: Mutex<Option<String>>,
    /// 诊断记录本（2026-11-07 n68）：服务事件、对话耗时与桌面端后台失败（本地模型、Laya、固件记录等），
    /// 传给每次启动的语音服务，停止、重启、崩溃重启都不清空；导出诊断包时整份写出。
    diagnostics: Arc<moss_voice_server::DiagnosticsLog>,
    /// 本地模型一键套用方案的真机实测与试跑估算耗时落盘存储（`<runtime_root>/voice-scheme-latencies.json`）
    scheme_latencies: Arc<SchemeLatencyStore>,
    /// 本地音乐目录换机或拔盘不可用时的降级提示（不阻断内置语音主服务启动）
    music_warning: Mutex<Option<String>>,
    /// 声纹模型或辅助程序未就绪时的降级提示（保持个人上下文隔离，不回退共享设备记忆）
    speaker_warning: Mutex<Option<String>>,
    /// 本地主合成（Qwen3-TTS / 声音克隆）启动失败、已改用备用本地合成时的降级提示（n156：不阻断内置语音启动）
    tts_warning: Mutex<Option<String>>,
    /// Windows 系统重置后检测到 `Windows.old` 同名用户目录下仍有未迁回的旧版语音配置或模型时的启动提示
    windows_old_notice: Option<WindowsOldMossNotice>,
    /// 本地模型下载与安装（默认运行目录 `models/`，可通过 `MOSS_LAYA_ROOT` 指定外置 `<path>/models`）
    models: ModelManager,
    /// 受管本机声音克隆向导、保活槽位与后台延迟加载状态
    managed_clone: ManagedCloneState,
    /// Laya 的 Python 运行环境自动准备（2026-11-07：点下载 Laya 时在软件目录创建虚拟环境并安装 laya[serve]）
    laya_setup: moss_voice::laya_env::LayaSetup,
    /// 测试用：覆盖激光任务状态探测（验证有任务 Some(true) 与未知 None 均拒绝测试）
    #[cfg(test)]
    laser_job_probe_override: Mutex<Option<Option<bool>>>,
    /// 测试用：模拟已有重型本地语音合成占用显存
    #[cfg(test)]
    heavy_tts_conflict_for_test: std::sync::atomic::AtomicBool,
    /// 测试用：模拟存在进行中的真实语音对话
    #[cfg(test)]
    active_voice_turn_for_test: std::sync::atomic::AtomicBool,
    /// 测试用 Laya 根目录（测试中不碰真实用户目录下的虚拟环境）
    #[cfg(test)]
    laya_root_for_test: Mutex<Option<std::path::PathBuf>>,
    /// 测试用：整链各步读取完绑定之后、外发之前触发的钩子（验证账本修订核对紧贴外发）
    #[cfg(test)]
    on_chain_step_resolved_for_test: Mutex<Option<Arc<dyn Fn(&'static str) + Send + Sync>>>,
    /// 测试用：云端识别调试接口在预扣前与外发前触发的钩子（验证改绑定与重开令牌阻断外发）
    #[cfg(test)]
    on_asr_debug_stage_for_test: Mutex<Option<Arc<dyn Fn(&'static str) + Send + Sync>>>,
    /// 测试用摄像头采集与权限替身（验证未授权绝不弹窗、内置摄像头拒拍、全黑帧不通过等）
    #[cfg(test)]
    camera_test_overrides: Mutex<Option<TestCameraOverrides>>,
    /// 测试用：记录最近一次长期记忆检查创建的隔离临时目录精确路径，供并行单测无竞态断言其已彻底删除
    #[cfg(test)]
    last_memory_temp_dir_for_test: Mutex<Option<std::path::PathBuf>>,
    /// 测试用：覆盖临时目录删除行为（模拟 Windows 文件仍被占用时的重试与清理失败诚实上报）
    #[cfg(test)]
    memory_temp_dir_remove_override:
        Mutex<Option<Arc<dyn Fn(&std::path::Path) -> std::io::Result<()> + Send + Sync>>>,
    /// 测试用：长期记忆临时库完成写入步骤后触发的回调（模拟账本中途变更、查库报错与锁占用超时等回归场景）
    #[cfg(test)]
    memory_check_after_write_hook: Mutex<
        Option<
            Arc<
                dyn Fn(&Arc<Mutex<laser_runtime::RuntimeDb>>, &Arc<laser_host::HostApplication>)
                    + Send
                    + Sync,
            >,
        >,
    >,
    /// 运行中的本地模型辅助程序（随内置服务启停）
    helper: Mutex<Option<LocalHelper>>,
    /// 运行中的 `speech.cpp`（Qwen3-TTS）长驻子进程（随内置服务启停）
    speech_worker: Mutex<Option<SpeechCppWorker>>,
    /// 运行中的 `audio.cpp`（Qwen3-TTS 1.7B Base 声音克隆）长驻子进程（随内置服务启停，n131）
    audiocpp_worker: Mutex<Option<AudioCppWorker>>,
    /// 串行化本机离线克隆参考音色（`local-tts-clone/`）的原子写入与清理（n131）
    local_clone_io: Mutex<()>,
    /// 运行中的本地降级兜底合成句柄（用于停止服务与删除模型时隔离和回收延迟加载的子进程）
    fallback_tts: Mutex<Option<Arc<LazyLocalFallbackTts>>>,
    /// n229 P1 热替换后等待在途轮次自然释放的旧 TTS 进程句柄（`Weak<TtsBundle>` 强引用归零后立即回收）
    retiring_tts: Mutex<
        Vec<(
            std::sync::Weak<moss_voice_server::TtsBundle>,
            RetiringTtsResources,
        )>,
    >,
    /// n229 P1 当前运行中 VoiceServer 实际已生效的设置基线与待应用密钥标记（防热替换失败后磁盘设置与运行态静默漂移）
    applied_runtime: Mutex<Option<AppliedRuntimeBaseline>>,
    /// n147 离线合成横评隔离控制器（卸载模型与停止服务时回收横评临时子进程）
    debug_tts_bench: Mutex<Option<Arc<tts_bench::DesktopTtsBenchControl>>>,
    /// 运行中 `helper` 已加载的本地模型规格快照（配置一致时供全链连贯试跑直接复用，免去另起子进程重载模型）
    running_local: Mutex<Option<RunningLocalSpec>>,
    /// 全链路连贯试跑单飞互斥（拒绝并发重入）
    chain_test_lock: Mutex<()>,
    /// 串行化本地 Jev 决策服务（OneJev / Laya）启动与模型切换，不阻塞 `stop_laya`
    jev_start_lock: Arc<Mutex<()>>,
    /// n74 本地视觉模型运行管理
    local_vision: Arc<LocalVision>,
    /// n235 宿主侧多源语音看图运行态（停服取消信号、USB 单飞互斥锁、设备列表短缓存与最近抓拍无图摘要）
    camera_runtime: Arc<HostCameraRuntime>,
    /// 「下载并启用」的意图（n254）：只在内存里，与下载任务同生命周期
    enable_after_download: Mutex<EnableAfterDownload>,
    /// n229 P1 / Phase 4：对话大模型是否支持看图的内存探测缓存（按 `(origin_kind, url, model, binding_scope, credential_fingerprint)` 分键）
    vision_probe_cache: Arc<DialogVisionProbeCache>,
    /// Phase 4 / A11：严格单调递增的视觉授权代次跟踪器（任意维度切换即递增，防 `A → B → A` 撞回旧代次）
    vision_auth_tracker: Arc<VisionAuthTracker>,
    /// Phase 4 / PR-10~11：统一账本语音热同步的纯叶锁状态（合并后台修订号、5 槽运行态指纹与吊销摘要；绝不在持锁期间调外部锁）
    registry_sync_state: Mutex<RegistrySyncRuntime>,
    /// n80 Colab CLI 登录检测、参考音频同步与后台云端 T4 会话托管
    colab: ColabState,
    /// 运行中的本地 Jev `/v1/systemone` 决策服务（OneJev `llama-server` 网关或 Laya 子进程，随本地 Jev 开关启停）
    laya: Arc<Mutex<LocalLayaRunner>>,
    /// NV19 长期记忆、资料与恢复摘要；检索与提取默认关闭
    context: Arc<crate::context::ContextHost>,
    /// n59 当前说话角色（全部设备共用；语音与界面切换都即时生效，不重启服务）
    persona: Arc<PersonaSwitch>,
    /// 轻量轮询（`lite = true`）复用的磁盘/网卡环境探测短缓存，避免 2s 轮询反复扫盘与序列化大 GIF
    status_probe_cache: Mutex<Option<StatusProbeCache>>,
    /// 本地合成模型各音色试听语音的后台自动缓存队列（下载完自动预热，独立临时进程合成完毕即退出）
    tts_preview_warmer: (Mutex<TtsPreviewWarmState>, std::sync::Condvar),
    /// n84 `base-assets.bin` 内容指纹缓存（按文件字节数 + 修改时间校验；导入/移除时主动刷新，免去轮询重复读盘哈希）
    wakeword_base_fp_cache: Mutex<Option<BasePackFpCache>>,
    /// USB 一键配网串口互斥锁，防止双击同时打开同一个串口
    usb_provision_lock: Mutex<()>,
}

impl BuiltinVoice {
    pub(super) fn local_clone_root(&self) -> std::path::PathBuf {
        self.host.runtime_root.path.join("local-tts-clone")
    }

    pub(super) fn clone_voice_ref_resolver(
        &self,
    ) -> moss_voice_providers::audio_cpp::VoiceRefResolver {
        let clone_root = self.local_clone_root();
        Arc::new(move || {
            let binding = moss_voice::audio_cpp::resolve_clone_voice_binding(&clone_root, None)
                .map_err(|msg| {
                    moss_voice_providers::ProviderError::with_category(
                        moss_voice_providers::DiagCategory::Config,
                        msg,
                    )
                })?;
            Ok(AudioCppVoiceRef {
                voice_name: binding.voice_name,
                transcript: binding.transcript,
            })
        })
    }

    pub fn agent_stop(&self, run_id: &str) -> Value {
        let stopped = self.host.api_service.agent_stop(run_id);
        let mut status = self.agent_status();
        status["stopped"] = Value::Bool(stopped);
        status
    }
    pub fn agent_status(&self) -> Value {
        let mut status = self.host.api_service.agent_status();
        status["settings"] =
            serde_json::to_value(self.settings().builtin_agents).unwrap_or(Value::Null);
        status
    }
    /// NV13 Agent 配置（2026-10-15 起可开启；2026-10-25 支持留空自动读取本机 CLI 与换机自动适配）：
    /// 开启时必须有工作目录，且本机至少有一个手动填写或自动检测到的 CLI；始终要求严格模式。
    pub fn agent_save(&self, input: &Value) -> Result<Value, CenterError> {
        use moss_agent::detect_cli;
        use moss_voice::settings::BuiltinAgents;
        let invalid = |message: &str| CenterError::new("agent_config_invalid", 400, message);
        let mut raw: BuiltinAgents =
            serde_json::from_value(input.clone()).map_err(|_| invalid("Agent 配置格式无效"))?;
        let sensitive = [self.host.runtime_root.path.clone()];
        let mut validation_err: Option<CenterError> = None;
        let mut epoch = self
            .agent_epoch
            .lock()
            .map_err(|_| invalid("无法锁定 Agent 设置"))?;
        let mut changed = false;
        moss_voice::settings::update_voice(&self.settings_file(), |settings| {
            let previous = &settings.builtin_agents;
            let has_mode = input.get("permission_mode").is_some();
            if has_mode
                && raw.permission_mode == moss_agent::Mode::FullAccess
                && previous.permission_mode != raw.permission_mode
                && input["confirm_full_access"] != true
            {
                validation_err = Some(invalid("开启完全访问需要再次确认"));
                return Err(String::new());
            }
            if has_mode && input.get("enabled").is_none() {
                // 单独切档不提交表单里的未保存路径，也不因旧目录失效而阻止收回权限。
                changed = raw.permission_mode != previous.permission_mode;
                settings.builtin_agents.permission_mode = raw.permission_mode;
                return Ok(());
            }
            if !has_mode {
                raw.permission_mode = previous.permission_mode;
            }
            match normalize_agent_save(raw, &settings.builtin_agents, &sensitive, detect_cli) {
                Ok(config) => {
                    changed = config != settings.builtin_agents;
                    settings.builtin_agents = config;
                    Ok(())
                }
                Err(err) => {
                    validation_err = Some(err);
                    Err(String::new())
                }
            }
        })
        .map_err(|_| {
            validation_err
                .unwrap_or_else(|| CenterError::new("agent_save_failed", 500, "Agent 配置保存失败"))
        })?;
        if changed {
            epoch.invalidate();
        }
        if changed
            && let Some(approvals) = self.host.api_service.agent_approvals()
            && let Err(error) = approvals.expire_agent_requests()
        {
            laser_runtime::app_log::warn(
                "voice",
                format!("旧 Agent 审批已失效，清理待批记录失败：{}", error.code()),
            );
        }
        drop(epoch);
        Ok(self.agent_status())
    }
}

/// 校验并清理 Agent 保存输入：
/// 1. 关闭开关（`enabled = false`）时只检查长度与控制字符，不因旧电脑遗留的目录或命令路径拦住保存；
/// 2. 开启状态下，若 CLI 路径明显来自异构系统，或沿用上次保存的旧路径但在本机已失效，自动清空切回自动读取；
/// 3. 开启状态下，新填写或仍保留的手动路径及工作目录照常严格校验。
fn normalize_agent_save(
    mut config: moss_voice::settings::BuiltinAgents,
    previous: &moss_voice::settings::BuiltinAgents,
    sensitive: &[std::path::PathBuf],
    detect: impl Fn(moss_agent::Provider) -> Option<std::path::PathBuf>,
) -> Result<moss_voice::settings::BuiltinAgents, CenterError> {
    use moss_agent::{Provider, executable, is_foreign_os_path, workspace};
    let invalid = |message: &str| CenterError::new("agent_config_invalid", 400, message);
    for text in [
        &config.workspace,
        &config.codex_executable,
        &config.claude_executable,
    ] {
        if text.len() > 1024 || text.chars().any(char::is_control) {
            return Err(invalid("Agent 路径最长 1024 字节且不能包含控制字符"));
        }
    }
    if !config.enabled {
        return Ok(config);
    }
    if config.workspace.trim().is_empty() {
        return Err(invalid("开启 Agent 前必须先填写工作目录"));
    }
    for (field, old_field, provider) in [
        (
            &mut config.codex_executable,
            &previous.codex_executable,
            Provider::Codex,
        ),
        (
            &mut config.claude_executable,
            &previous.claude_executable,
            Provider::ClaudeCode,
        ),
    ] {
        let trimmed = field.trim();
        if trimmed.is_empty() {
            continue;
        }
        let inherited_broken = trimmed == old_field.trim()
            && executable(std::path::Path::new(trimmed), provider).is_err();
        if is_foreign_os_path(trimmed) || inherited_broken {
            field.clear();
        }
    }
    if config.codex_executable.trim().is_empty()
        && config.claude_executable.trim().is_empty()
        && detect(Provider::Codex).is_none()
        && detect(Provider::ClaudeCode).is_none()
    {
        return Err(invalid(
            "未在本机自动检测到 Codex 或 Claude Code，请先安装或手动填写路径",
        ));
    }
    workspace(std::path::Path::new(&config.workspace), sensitive)
        .map_err(|_| invalid("工作目录必须为现有、独立、非敏感的本地目录"))?;
    if !config.codex_executable.trim().is_empty() {
        executable(
            std::path::Path::new(config.codex_executable.trim()),
            Provider::Codex,
        )
        .map_err(|_| invalid("Codex 路径无效：请填写本机原生可执行文件，或留空自动读取"))?;
    }
    if !config.claude_executable.trim().is_empty() {
        executable(
            std::path::Path::new(config.claude_executable.trim()),
            Provider::ClaudeCode,
        )
        .map_err(|_| invalid("Claude Code 路径无效：请填写本机原生可执行文件，或留空自动读取"))?;
    }
    Ok(config)
}

impl BuiltinVoice {
    /// MOSS 退出时停止内置语音服务、Colab CLI 后台进程及本地 Jev（OneJev / Laya）子进程（在急停之后调用）。
    pub fn shutdown(&self) {
        // 退出一开始立即在内存里关调试门禁并广播取消（不等试听收尾与停服），同时保留磁盘令牌与配额供重启恢复。
        self.debug_gate.disable();
        self.broadcast_cancel_active_ai_tests();
        self.camera_runtime.signal_cancel();
        self.camera_runtime.clear_last_capture();
        self.managed_clone
            .clone_shutting_down
            .store(true, std::sync::atomic::Ordering::Release);
        self.cancel_clone_setup();
        self.cancel_managed_clone_runtime();
        self.cancel_colab_cli_runner(None);
        self.laya_setup.cancel_and_wait();
        self.stop_all_tts_preview_warmups();
        self.stop();
        self.stop_debug_api_listener_for_shutdown();
        self.wait_clone_setup_shutdown();
        self.wait_managed_clone_bg_loads();
        self.clear_warm_clone();
        // 等待已被取消中断的本地视觉与 Jev（OneJev / Laya）后台启动线程完成子进程回收，杜绝退出时残留孤儿 llama-server
        self.local_vision.stop_and_wait();
        self.stop_laya_and_wait();
    }
}

/// 语音中心校验用的豆包默认值与模型提供方的默认值一致（两个 crate 各自定义，避免互相依赖）。
#[cfg(test)]
#[test]
fn doubao_defaults_match_the_provider() {
    use moss_voice::models::{
        DOUBAO_ASR_RESOURCE, DOUBAO_ASR_URL, DOUBAO_TTS_RESOURCE, DOUBAO_TTS_URL,
    };
    use moss_voice_providers::doubao;
    assert_eq!(DOUBAO_ASR_URL, doubao::DEFAULT_ASR_URL);
    assert_eq!(DOUBAO_ASR_RESOURCE, doubao::DEFAULT_ASR_RESOURCE);
    assert_eq!(DOUBAO_TTS_URL, doubao::DEFAULT_TTS_URL);
    assert_eq!(DOUBAO_TTS_RESOURCE, doubao::DEFAULT_TTS_RESOURCE);
    for sample in [
        "https://api.cline.bot/api/v1",
        "https://cline.bot/v1",
        "https://openrouter.ai/api/v1",
        "https://evil-cline.bot/v1",
    ] {
        assert_eq!(
            moss_voice::models::is_cline_api_url(sample),
            moss_voice_providers::openai::is_cline_api_url(sample),
            "Cline URL 判定须在 moss-voice 与 moss-voice-providers 间保持一致: {sample}"
        );
    }
}

fn attach_agent(
    host: &laser_host::HostApplication,
    setting_path: &std::path::Path,
    server: &Arc<Mutex<Option<VoiceServer>>>,
    epoch: &Arc<Mutex<moss_agent::engine::AgentSettingsEpoch>>,
    diagnostics: &moss_voice_server::DiagnosticsLog,
) {
    let weak = Arc::downgrade(server);
    if let Err(error) = moss_agent::AgentCoordinator::attach(
        &host.api_service,
        host.db.clone(),
        setting_path.to_owned(),
        vec![host.runtime_root.path.clone()],
        epoch.clone(),
        move |device| {
            let Some(server) = weak.upgrade() else {
                return true;
            };
            let guard = server
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.as_ref().is_none_or(|server| {
                server
                    .bench_windows()
                    .iter()
                    .any(|w| w.active && w.device_id == device)
            })
        },
    ) {
        laser_runtime::app_log::warn("voice", format!("AgentRun 工具不可用：{error}"));
        diagnostics.push_from(
            moss_voice_server::DiagSource::Moss,
            EventRecord::warn(
                DiagCategory::Internal,
                "本机 Agent 工具未能启动，语音暂时无法发起任务",
            )
            .hint("重启 MOSS 再试；不用 Agent 功能可以忽略")
            .detail(&error),
        );
    }
}
