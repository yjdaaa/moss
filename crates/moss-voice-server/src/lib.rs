//! MOSS 内置语音服务（`docs/integration/moss-native-voice-spec.md`）。
//!
//! NV1 内容：
//! - OTA 接口（默认 8003 端口）：`GET/POST /xiaozhi/ota/`，登记设备，已允许的设备下发 WebSocket 地址与 token；
//! - WebSocket（默认 8000 端口，任意路径，固件默认 `/xiaozhi/v1/`）：校验 token，hello 握手，每台设备一个会话；
//! - 设备允许流程：未允许 / 已撤销 / token 失效的设备在握手后收到提示（`alert`）并断开；
//! - 回声模式：把设备说的话原样播回，用于验证连接、音频帧格式与播放节奏。
//!
//! NV2 内容（[`audio`]）：上行 Opus 解码、自动拾音模式的语音活动检测（静音 200 ms 判停）、
//! 下行重采样与 Opus 编码、播放节奏泵（起播保护间隔、按设备端缓冲余量发送、供不上时不发帧）、设备打断。
//! 回声模式改为“解码 → 判停 → 重采样到 24 kHz → 重新编码”播回，覆盖整条音频链路。
//!
//! NV3 内容（[`conversation`]）：对话模式——OpenAI 兼容识别 / 大模型（流式 + 工具调用）/ 合成（提供方见
//! `moss-voice-providers`），切句后逐句合成并与文字同步播放；对话历史按长度截断；唤醒回应、退出词、空闲说再见。
//!
//! 运行在专用的 tokio 运行时中（2 个工作线程），只在用户启用内置语音时创建；停止时整个运行时随之关闭，
//! 不影响 MOSS 现有的 HTTP 服务、发送线程与急停路径。设备登记与 token 密钥由宿主通过 [`DeviceRegistry`] 提供。

pub mod audio;
mod barge;
pub mod context; // NV19 结构化长期记忆、资料库与恢复摘要（宿主接入见 moss-voice-host/src/context.rs）
pub mod conversation;
pub mod debug_api; // VA2 #4–#5 本机 127.0.0.1 调试文字直通入口（独立于 0.0.0.0 OTA 路由）
pub mod fast;
pub mod firmware; // NV17 固件 OTA：逐台确认推送（2026-10-15）
pub use moss_xiaozhi_display::{glyph_font, goggle_bot, screen_pack};
pub mod home_tools;
pub mod host_camera; // n235 统一多源语音看图（局域网 MJPEG + 仅外置 USB 摄像头）
pub mod jev;
pub mod jobs; // 加工结束主动播报（2026-11-02 用户决定）
mod link; // n71 会话底下的设备连接：WebSocket 或常连模式
pub mod memory;
mod mqtt; // n71 常连模式：内置精简 MQTT 服务端 + UDP 语音（2026-11-08 用户决定）
pub mod music;
pub mod notify_audio; // n163 常连待机语音通知（官方固件 2.5.0 起的 notify）
mod ota;
pub mod person_context;
pub mod persona; // n59 说话角色（只改语气，安全铁律锁死在末尾）
pub mod plugins;
pub mod preview_push;
mod safe_fs; // shared read-only path safety (NV14 music, NV19-05 knowledge)
mod session;
pub mod sim_guard; // VA2 模拟轮次工具门禁（独立于提示词与桌面审批）
pub mod speaker_enrollment;
mod state;
pub mod timer; // r77 / n144 内置语音计时提醒（仅内存，到点播报给发起设备）
mod tools;
pub mod vision;
pub mod wake_assets; // n61 设备唤醒词资源包：本机主窗口逐台确认推送（n67 起取消独立安全窗口）

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

pub use moss_xiaozhi_proto::TextFontCapability;
use moss_xiaozhi_proto::TokenSigner;
use serde::Serialize;

pub use audio::{EnergyVad, LocalVadFactory, Vad, VadConfig, VadEvent, VadFactory};

/// 将 Unix 毫秒时间戳转换为本机时区 `YYYY-MM-DD` 日期字符串（供过程记录录音与真值标注目录定位复用）。
pub fn local_date_from_ms(ms: u64) -> String {
    use chrono::{Local, TimeZone};
    let secs = (ms / 1000) as i64;
    let nanos = ((ms % 1000) * 1_000_000) as u32;
    Local
        .timestamp_opt(secs, nanos)
        .single()
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| Local::now().format("%Y-%m-%d").to_string())
}

/// 当前电脑系统时区相对于 UTC 的分钟偏移（如北京时间返回 `480`，美东标准时返回 `-300`）。
pub fn local_utc_offset_minutes() -> i32 {
    chrono::Local::now().offset().local_minus_utc() / 60
}

/// 将会话编号与轮次规范化为安全文件标识符 `<session>-t<turn>`。
pub fn sanitize_turn_id(session_id: &str, turn: u64) -> String {
    let safe_session: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(48)
        .collect();
    let prefix = if safe_session.is_empty() {
        "session"
    } else {
        safe_session.as_str()
    };
    format!("{prefix}-t{turn}")
}
pub use conversation::{
    Conversation, ConversationSettings, NoTools, PhraseGroup, PhrasePicker, PipelineBundle,
    RevokedAsr, RevokedLlm, RevokedTts, SpeechStore, THINKING_WAIT_CUE, THINKING_WAIT_CUE_DELAY,
    THINKING_WAIT_CUE_GRACE, ToolContext, ToolExecutor, ToolOutcome, TtsBundle, TtsFailureCategory,
    WaitCueStyle, classify_tts_failure, generate_thinking_tone_pcm, is_thinking_wait_cue,
};
pub use debug_api::{
    BenchWindowCloseReason, BenchWindowCloseRecord, BenchWindowView, DEFAULT_BENCH_WINDOW_MINUTES,
    DebugTtsBenchControl, DebugTtsBenchError, DebugTtsModelEntry, DebugTtsModelsOverview,
    DebugTtsRoleInfo, DebugTtsSynthOutput, DebugTtsSynthRequest, MAX_BENCH_WINDOW_MINUTES,
};
pub use goggle_bot::{BotPose, GoggleBotGifItem, ScreenCardStyle, cached_goggle_bot_gifs};
pub use host_camera::{
    CAMERA_LOOK_TOOL_NAME, CAMERA_TOOL_TIMEOUT, CameraCapture, CameraTools, HOST_VISION_TIMEOUT,
    HostCameraAvailability, HostCameraError, HostCameraFrame, HostCameraKind, HostCameraSource,
    LAN_CAPTURE_TIMEOUT, USB_CAPTURE_TIMEOUT, VoiceCamerasPolicy, VoiceCamerasPolicyProvider,
    camera_look_tool_spec,
};
pub use jev::{
    DecisionClient, DecisionError, JevFilterOptions, OpenRouterDecisionClient, VoiceJevFilter,
};
pub use ota::{
    MDNS_HOST_LABEL, is_virtual_or_tunnel_ipv4, lan_ipv4_addrs, local_ip as primary_lan_ip,
};
pub use preview_push::{StyleSceneGifCatalog, cached_style_scene_gifs};
pub use session::{classify_turn_input_source, device_short};
pub use state::{
    DebugToolTrace, DiagCategory, DiagSource, DiagnosticsLog, EventDrops, EventLevel, EventRecord,
    LATENCY_SUMMARY_WINDOW, MAX_INFO_EVENTS, MAX_PROBLEM_EVENTS, MAX_TIMINGS, PlaybackDetail,
    ServerEvent, SessionView, ToolTiming, TurnDebugTrace, TurnDetail, TurnTiming, TurnToolDetail,
    VoiceLatencySummary, compute_voice_to_voice_ms, scrub_debug_text, summarize_voice_to_voice_ms,
};
pub use timer::{
    FiredTimer, MAX_ACTIVE_TIMERS, MAX_TIMER_SECONDS, MIN_TIMER_SECONDS, ManualTimerClock,
    TIMER_TOOL, TIMER_TOOL_DESCRIPTION, TimerClock, TimerSnapshot, TimerStore, TimerTools,
    timer_tool_spec,
};
pub use tools::{HostTools, ToolHost, ToolHostResult};
pub use vision::{HostExplainError, HostExplainSuccess, HostLook};
/// 设备登记状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceStatus {
    Pending,
    Allowed,
    Revoked,
}

/// 一次设备来访（OTA 或 WebSocket）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceVisit {
    pub device_id: String,
    pub client_id: String,
    pub model: String,
    pub firmware_version: String,
    pub ip: String,
}
/// 上位机为单台设备记忆的硬件偏好（断电重连握手后按设备已声明能力静默回放）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HardwarePrefs {
    pub volume: Option<u8>,
    pub brightness: Option<u8>,
    pub theme: Option<String>,
    pub talk_mode: Option<String>,
    /// n70 已刷入的 MOSS 全屏画风包标记（`moss-screen-1:moss_hud`），见 [`screen_pack`]。
    pub screen_pack: Option<String>,
}

/// 宿主提供的设备登记与密钥。实现须线程安全；调用很快（本地数据库），在运行时线程中直接调用。
pub trait DeviceRegistry: Send + Sync {
    /// 记录来访并返回登记状态（新设备登记为待允许）。
    fn seen(&self, visit: &DeviceVisit) -> Result<DeviceStatus, String>;
    /// 设备 token 的签名密钥（首次调用时由宿主生成并保存）。
    fn token_secret(&self) -> Result<Vec<u8>, String>;
    /// Register a token-verified session against CURRENT authorization, after hello.
    fn open_session(
        &self,
        device: &str,
        client: &str,
        session: &str,
    ) -> Result<Arc<std::sync::atomic::AtomicBool>, String>;
    /// NV12 pure read-only authorization, no seen/last_seen writes or session creation.
    /// Default deny protects other registry implementations until explicitly updated.
    /// Returns the current grant generation; a previously acquired HTTP permit may
    /// not revive after revoke and allow, even if both happen while a model is working.
    fn authorize_http(&self, _device: &str, _client: &str) -> Result<Option<u64>, String> {
        Ok(None)
    }
    /// n133：设备在 `Pending` 状态下已跑过开机 OTA（当时未获发 token），随后用户在桌面端点击了「允许」：
    /// 宿主可在宽限期内（允许后 7 天内且尚未完成下次已绑定的开机 OTA）按已绑定的 `(device_id, client_id)` 放行无 token WebSocket 连接，
    /// 使设备免去手动重启即可直接唤醒对话；默认返回 `false`。
    fn allow_tokenless_session(&self, _device: &str, _client: &str) -> bool {
        false
    }
    fn close_session(&self, session: &str);
    /// 已连接（通过授权）的设备会话数变化（NV5：桌面端据此更新顶栏的设备状态）。
    fn sessions_changed(&self, _count: usize) {}
    /// 汇总在线会话的主状态（`idle`/`listening`/`thinking`/`speaking`，无会话时 `None`）与归一化音量（0..=100）。
    fn pulse_changed(&self, _phase: Option<&str>, _level: u8) {}

    /// 记录设备快照（开机 OTA 上报 / hello 握手 / 实时状态），`kind` 取 [`SNAPSHOT_INFO`] 等。
    /// 默认忽略：不关心设备信息的宿主不必实现。
    fn device_snapshot(&self, _device: &str, _kind: &str, _json: &str) {}

    /// 读取用户在上位机为该设备记忆的硬件偏好；无设置时返回 `None`，连接握手不额外发指令。
    fn device_hardware_prefs(&self, _device: &str) -> Option<HardwarePrefs> {
        None
    }

    /// 读取设备最近一次 `hello` 握手快照中已确认支持 `glyph_push` 的字库规格（常连模式开机尚未唤醒前恢复动态补字）。
    fn device_text_font(&self, _device: &str) -> Option<TextFontCapability> {
        None
    }

    /// n163 读取设备最近一次开机 OTA 上报的固件版本（判断支不支持待机语音通知 `notify`）；读不到返回 `None`。
    fn device_firmware_version(&self, _device: &str) -> Option<String> {
        None
    }

    /// 设备把推送的资源包整包下载完（最后一块已交给连接）。宿主据此把“已推送、等下载”的
    /// 全屏画风标记转为已装（2026-11-09：此前一推送就记为已刷，设备没下载也显示“已刷”）。
    fn assets_downloaded(&self, _device: &str) {}

    /// n81 记录一轮已脱敏的语音对话（说了什么、调了什么工具、回了什么），由宿主持久化到本机数据库。
    fn record_chat_turn(&self, _trace: &TurnDebugTrace) {}

    /// n81/#19 带代次快照的持久化入口：宿主在写入 SQLite 前校验开关与代次未发生停用/清空。
    fn record_chat_turn_at(&self, trace: &TurnDebugTrace, _epoch: u64) {
        self.record_chat_turn(trace);
    }
}
/// A live permission that cannot become valid again after revoke, disconnect or shutdown.
pub(crate) struct SessionLease {
    pub allowed: Arc<std::sync::atomic::AtomicBool>,
    pub registry: Arc<dyn DeviceRegistry>,
    pub session: String,
}
impl Drop for SessionLease {
    fn drop(&mut self) {
        self.allowed
            .store(false, std::sync::atomic::Ordering::Release);
        self.registry.close_session(&self.session);
    }
}

/// 会话模式。后续阶段（NV3 起）增加对话模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerMode {
    /// 把设备说的话播回（经过完整的解码、判停、重采样与编码）
    Echo,
    /// 对话（NV3）：识别 → 大模型 → 合成；需要 [`ServerConfig::conversation`]
    Chat,
}

#[derive(Clone)]
pub struct ServerConfig {
    pub bind: IpAddr,
    /// WebSocket 端口（0 表示由系统分配，测试用）
    pub ws_port: u16,
    /// OTA 端口（0 表示由系统分配，测试用）
    pub http_port: u16,
    pub mode: ServerMode,
    /// 对话模式使用的模型与工具（回声模式忽略）
    pub conversation: Option<Arc<Conversation>>,
    /// NV14: user-approved read-only local music index; None never scans.
    pub music: Option<Arc<music::MusicIndex>>,
    /// NV12: independently opt-in HTTP image explanation, no device camera access.
    pub vision: Option<Arc<dyn vision::VisionFactory>>,
    /// n235 主机摄像头采集源与实时策略（局域网 MJPEG + 仅外置 USB 摄像头）；默认 `None` 保持零回归现状。
    pub camera_capture: Option<host_camera::CameraCapture>,
    /// NV10: optional opt-in memory service.
    pub memory: Option<Arc<memory::MemoryService>>,
    /// NV17：固件推送记录与文件；None 时 OTA 不下发固件、下载地址一律 404。
    pub firmware: Option<Arc<dyn firmware::FirmwareHost>>,
    /// 自动拾音模式下的语音活动检测参数
    pub vad: VadConfig,
    /// NV8b / n239：允许在设备 `realtime` 拾音模式下检测自然插话（默认开启，非 `realtime` 模式下不触发）；
    /// 须由设备端开启回声消除，回声消除不佳的开发板可在设置中将 `barge_in_mode` 设为 `off` 关闭。
    pub barge_in: bool,
    /// 连续语音阈值，300..=600 ms；默认 400 ms。
    pub barge_in_ms: u32,
    /// 判停器工厂（NV6：本地 Silero）；为空或创建失败时用能量判停
    pub vad_factory: Option<Arc<dyn VadFactory>>,
    /// 下行（播放）采样率，与 xiaozhi-esp32-server 一致默认 24 kHz
    pub downlink_sample_rate: u32,
    /// 流式播放开始前先攒多少毫秒音频（NV3 起用于合成；回声模式数据一次给齐，不受影响）
    pub playback_start_ms: u32,
    /// 多久没有说话也没有文本消息就断开（自动模式下设备上传的静音帧不算）
    pub idle_timeout: Duration,
    /// 下发给设备的帧协议版本（OTA 响应 `websocket.version`）
    pub protocol_version: u32,
    /// 加工结束播报与实时副屏 HUD 的轮询间隔；默认 4 秒，测试用小值加速。
    pub job_poll_interval: Duration,
    /// 彩屏雕刻预览确认窗口内的无声续期节拍（克服官方固件 5 秒自动隐藏预览计时器，默认 4 秒）。
    pub preview_hold_interval: Duration,
    /// 彩屏雕刻预览确认窗口的最长保留时长（默认 24 秒；用户开口/确认/打断立即终止）。
    pub preview_hold_duration: Duration,
    /// 小智彩屏卡片视觉画风（`MossHud` 硬核太空舱 / `GoggleBot` 可爱护目镜小机器人）。
    pub screen_card_style: ScreenCardStyle,
    /// 诊断记录本（事件与耗时）。宿主传入同一个 `Arc`，服务停止、重启后记录仍在（2026-11-07 n68）。
    pub diagnostics: Arc<DiagnosticsLog>,
    /// n71 常连模式（MQTT + UDP）：`None` 为关（默认），设备照旧用 WebSocket。
    pub mqtt: Option<MqttConfig>,
    /// n83 小智官方服务端全量动态补字分片目录（`models/noto_v1_full`）；`None` 或尚未下载完成时对 `basic` 设备回退内置 `common` 字库，下载就位后热生效。
    pub full_font_dir: Option<std::path::PathBuf>,
    /// #19 与宿主共享的对话记录代次计数器：关闭/清空会递增它，使在途记录被宿主识别为过期。
    pub debug_epoch: Arc<std::sync::atomic::AtomicU64>,
    /// 回声模式（尚未配置对话模型）下连接建立时是否同样立即执行设备端 MCP `initialize` 与 `tools/list`，
    /// 以便新装机未填模型密钥时桌面端也能读取 `self.assets.set_download_url` 与屏幕分辨率并推送唤醒词/全屏画风。
    pub eager_device_mcp: bool,
    /// 等设备端 MCP 请求回包的最长时间（默认 60 秒；测试可设短值加速验证超时重试）。
    pub mcp_pending_ttl: Duration,
    /// 会话无上行报文满多久后主动发一次静默存活探测（默认 20 秒；WebSocket 发 `Ping` 帧，常连 MQTT 发静默 MCP 探测）。
    pub liveness_probe_interval: Duration,
    /// 发出存活探测后等待设备任意上行应答的最长时间（默认 5 秒；超时判定断电/掉线并关闭半开连接）。
    pub liveness_probe_timeout: Duration,
    /// 桌面端快捷控制（音量/亮度/主题/按键模式/刷新信息等）等待设备实际应答的超时（默认 3 秒；超时报错并立即踢掉死连接）。
    pub device_control_timeout: Duration,
    /// VA2/VA4 可选只读回调：查询当前是否有活跃的激光加工/走边框任务（不引入对 `laser-api` 的 crate 依赖）。
    pub active_laser_job: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    /// n146 可选只读回调：查询当前生效唤醒词（传 `Some(device_id)` 查该设备唤醒词，`None` 查全局默认；缺省为“你好小智”）。
    pub wake_word_for_device: Option<Arc<dyn Fn(Option<&str>) -> String + Send + Sync>>,
    /// VA2 #5 本机调试入口的过程记录启停控制（由宿主注入，读写 `settings.json` 与 `ProcessTrace`）。
    pub debug_process_trace: Option<Arc<dyn debug_api::ProcessTraceControl>>,
    /// n147 本机调试入口的只读离线合成横评回调（由宿主注入，不改设置、不影响会话、不下发设备）。
    pub debug_tts_bench: Option<Arc<dyn debug_api::DebugTtsBenchControl>>,
    /// r77 / n144 内置语音计时提醒存储（仅存内存，重启清空；与 `TimerTools` 共用同一实例）。
    pub timers: Arc<timer::TimerStore>,
    /// 端口遇 `AddrInUse` 时的短重试次数（默认 0：冷启动立报冲突；重启路径设为 5、每次间隔 200ms 吸收 Windows 端口释放延迟）。
    pub bind_retry_attempts: u8,
}

/// n71 常连模式的两个端口。MQTT 端口不能用 8883：官方固件见到 8883 会改走 TLS。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MqttConfig {
    pub port: u16,
    pub udp_port: u16,
}

impl Default for MqttConfig {
    fn default() -> Self {
        Self {
            port: 1883,
            udp_port: 8888,
        }
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            ws_port: 8000,
            http_port: 8003,
            mode: ServerMode::Echo,
            conversation: None,
            music: None,
            vision: None,
            camera_capture: None,
            memory: None,
            firmware: None,
            vad: VadConfig::default(),
            barge_in: true,
            barge_in_ms: 400,
            vad_factory: None,
            downlink_sample_rate: 24_000,
            playback_start_ms: 300,
            idle_timeout: Duration::from_secs(120),
            protocol_version: 1,
            job_poll_interval: jobs::DEFAULT_POLL_INTERVAL,
            preview_hold_interval: Duration::from_secs(4),
            preview_hold_duration: Duration::from_secs(24),
            mqtt: None,
            full_font_dir: None,
            debug_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            eager_device_mcp: false,
            mcp_pending_ttl: session::MCP_PENDING_TTL,
            liveness_probe_interval: Duration::from_secs(20),
            liveness_probe_timeout: Duration::from_secs(5),
            device_control_timeout: Duration::from_secs(3),
            active_laser_job: None,
            wake_word_for_device: None,
            debug_process_trace: None,
            debug_tts_bench: None,
            timers: Arc::new(timer::TimerStore::new()),
            bind_retry_attempts: 0,
            screen_card_style: ScreenCardStyle::MossHud,
            diagnostics: DiagnosticsLog::new(),
        }
    }
}

/// 页面显示用的服务状态。
#[derive(Debug, Clone, Serialize)]
pub struct ServerStatusView {
    pub running: bool,
    pub mode: ServerMode,
    pub ws_port: u16,
    pub http_port: u16,
    /// n71 常连模式实际监听的 MQTT 端口（没开为 `None`）
    #[serde(default)]
    pub mqtt_port: Option<u16>,
    /// n71 常连模式语音 UDP 端口
    #[serde(default)]
    pub udp_port: Option<u16>,
    pub sessions: Vec<SessionView>,
    pub events: Vec<ServerEvent>,
    /// 被覆盖的事件 / 耗时计数（界面显示“有 N 条较早的记录已被覆盖”）
    pub events_dropped: EventDrops,
    pub timings: Vec<TurnTiming>,
    pub latency_summary: VoiceLatencySummary,
    #[serde(default)]
    pub debug_enabled: bool,
    #[serde(default)]
    pub debug_traces: Vec<TurnDebugTrace>,
}

/// 设备快照种类（与 `laser_runtime::VOICE_SNAPSHOT_*` 是同一组字符串）。
pub const SNAPSHOT_INFO: &str = "info";
/// 在线 MCP 刷新设备信息快照（仅更新 `info_json`，不改 `info_at`，避免破坏无 token 免重启宽限期）。
pub const SNAPSHOT_INFO_LIVE: &str = "info_live";
pub const SNAPSHOT_HELLO: &str = "hello";
pub const SNAPSHOT_STATUS: &str = "status";
/// 设备实际使用的拾音模式（`auto` / `manual` / `realtime`）。
pub const SNAPSHOT_LISTEN: &str = "listen";

/// VA1 文字直通注入成功回执。
#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct InjectTurnAck {
    pub turn_id: String,
    pub device_id: String,
    pub session_id: String,
    pub turn: u64,
    pub simulated: bool,
}

/// VA1 文字直通注入拒绝/失败信息。
#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct InjectTurnError {
    pub code: String,
    pub http_status: u16,
    pub message: String,
}

impl InjectTurnError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: "invalid_text".into(),
            http_status: 400,
            message: message.into(),
        }
    }
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self {
            code: "device_revoked".into(),
            http_status: 403,
            message: message.into(),
        }
    }
    pub fn offline(message: impl Into<String>) -> Self {
        Self {
            code: "device_offline".into(),
            http_status: 404,
            message: message.into(),
        }
    }
    pub fn busy(phase: &str) -> Self {
        Self {
            code: "device_busy".into(),
            http_status: 409,
            message: format!("设备当前正忙（{phase}），为不打断正在进行的对话，本次文字注入已拒绝"),
        }
    }
    pub fn conflict(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            http_status: 409,
            message: message.into(),
        }
    }
}

/// 桌面端可以对一台已连接设备发起的即时请求（2026-11-02：设备信息刷新与重启）。
#[derive(Debug)]
pub enum DeviceRequest {
    /// VA1 文字直通注入：在设备空闲时把文字作为“刚识别出的话”送入完整对话链路。
    InjectText {
        text: String,
        simulated: bool,
        reply: tokio::sync::oneshot::Sender<Result<InjectTurnAck, InjectTurnError>>,
    },
    /// VC2 数字音频对照注入：仅允许在测试时间窗内按设备上行帧节奏注入 16/24 kHz PCM。
    InjectAudio {
        pcm: Vec<i16>,
        sample_rate: u32,
        frame_ms: u32,
        lead_silence_ms: u32,
        tail_silence_ms: u32,
        reply: tokio::sync::oneshot::Sender<Result<InjectTurnAck, InjectTurnError>>,
    },
    /// 取设备自带 MCP 的 `self.get_device_status`，结果写成设备快照
    RefreshInfo,
    /// 取 `self.reboot`：设备重启后会重新请求 OTA，固件版本随之刷新
    Reboot,
    /// 设置设备扬声器音量 `0..=100` 并随后刷新状态快照
    SetVolume(u8),
    /// 设置设备屏幕亮度 `0..=100` 并随后刷新状态快照
    SetBrightness(u8),
    /// 设置设备屏幕主题 `"light"` / `"dark"` 并随后刷新状态快照
    SetTheme(String),
    /// 切换设备按键对话模式（`self.set_press_to_talk`：`"click_to_talk"` / `"press_to_talk"`）
    SetTalkMode(String),
    /// 自适应推送雕刻预览：彩屏（支持 `self.screen.preview_image` 且非单色 OLED）推送 1:1 PNG 缩略图与参数底栏；
    /// 普通单色 OLED 或无图片预览能力的官方固件自动推送屏幕文字预览卡。
    PreviewScreen {
        token: Option<String>,
        summary: String,
    },
    /// n61：让设备下载已暂存的唤醒词资源包（`self.assets.set_download_url` 后 `self.reboot`）。
    /// 只由私密窗口逐台确认后发起；设备固件没有该工具时不发送。
    InstallAssets { token: String },
    /// 桌面端「摄像头」标签页主动抓拍一张画面（下发一次性票据，仅存内存，不调外部视觉模型）。
    CapturePhoto { ticket: String },
    /// n70 已刷全屏画风包的设备：直接切到某个全屏场景试看（发 `llm` 表情名，不写闪存、不推图）。
    ShowScene {
        scene: BotPose,
        style: ScreenCardStyle,
    },
    /// 按需握手并拉取设备自带 MCP 工具清单（幂等，已拉取完成或正在拉取时忽略）。
    SyncTools,
    /// r77 / n144 计时提醒到点：仅投递给发起提醒的那台小智；设备正忙时排队等本轮结束再播，不打断。
    TimerReminder { id: String, speech: String },
    /// n163 后台合成好的待机语音通知：会话确认设备仍待机后下发 `notify`，否则改为语音轮次或屏幕提示。
    StandbyNotify {
        token: String,
        speech: String,
        duration_ms: u64,
        alert: moss_xiaozhi_proto::ServerMessage,
    },
    /// n163 待机语音通知用不了（固件不支持、合成失败或设备没来取音频）时改发的屏幕提示。
    StandbyAlert {
        alert: moss_xiaozhi_proto::ServerMessage,
        reason: String,
    },
    /// 桌面端交互操作确认包装：从入队起按统一 `deadline` 计时，下发前与底层写出前复核取消与授权，并区分「未下发」与「结果未知」。
    Confirmed {
        inner: Box<DeviceRequest>,
        deadline: tokio::time::Instant,
        state: Arc<ConfirmedWriteState>,
        ack: tokio::sync::oneshot::Sender<Result<DeviceDelivery, String>>,
    },
}

const WRITE_STATE_OPEN: u8 = 0;
const WRITE_STATE_DISPATCHED: u8 = 1;
const WRITE_STATE_CANCELLED: u8 = 2;

/// 确认式设备请求的原子状态机：通过单一 `AtomicU8` 的 CAS 将 `OPEN -> DISPATCHED` 与 `OPEN -> CANCELLED` 互斥化，
/// 消除「调用方超时判未下发」与「写协程随后写套接字」之间的竞态窗口。
#[derive(Debug, Default)]
pub struct ConfirmedWriteState(std::sync::atomic::AtomicU8);

impl ConfirmedWriteState {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self(std::sync::atomic::AtomicU8::new(WRITE_STATE_OPEN)))
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Acquire) == WRITE_STATE_CANCELLED
    }

    pub(crate) fn was_dispatched(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Acquire) == WRITE_STATE_DISPATCHED
    }

    /// 原子取消请求并返回此前是否已有业务载荷下发到连接。
    pub(crate) fn cancel_and_was_dispatched(&self) -> bool {
        loop {
            match self.0.load(std::sync::atomic::Ordering::Acquire) {
                WRITE_STATE_DISPATCHED => return true,
                WRITE_STATE_CANCELLED => return false,
                cur => {
                    if self
                        .0
                        .compare_exchange_weak(
                            cur,
                            WRITE_STATE_CANCELLED,
                            std::sync::atomic::Ordering::AcqRel,
                            std::sync::atomic::Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        return false;
                    }
                }
            }
        }
    }

    fn try_claim_write(&self, marks_dispatched: bool) -> bool {
        if !marks_dispatched {
            return !self.is_cancelled();
        }
        loop {
            match self.0.load(std::sync::atomic::Ordering::Acquire) {
                WRITE_STATE_CANCELLED => return false,
                WRITE_STATE_DISPATCHED => return true,
                cur => {
                    if self
                        .0
                        .compare_exchange_weak(
                            cur,
                            WRITE_STATE_DISPATCHED,
                            std::sync::atomic::Ordering::AcqRel,
                            std::sync::atomic::Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        return true;
                    }
                }
            }
        }
    }
}

/// 贯穿会话与底层 MQTT 写协程的确认式写入门禁：在实际写套接字前原子核对未取消、未撤权且未超截止时间。
#[derive(Clone)]
pub(crate) struct ConfirmedWriteGuard {
    pub deadline: tokio::time::Instant,
    pub state: Arc<ConfirmedWriteState>,
    pub permission: Arc<std::sync::atomic::AtomicBool>,
    pub skipped_unsent: Arc<std::sync::atomic::AtomicBool>,
}

impl ConfirmedWriteGuard {
    pub(crate) fn can_write_now(&self) -> bool {
        !self.state.is_cancelled()
            && self.permission.load(std::sync::atomic::Ordering::Acquire)
            && tokio::time::Instant::now() < self.deadline
    }

    pub(crate) fn was_dispatched(&self) -> bool {
        self.state.was_dispatched()
    }

    pub(crate) fn mark_skipped_unsent(&self) {
        if !self.state.cancel_and_was_dispatched() {
            self.skipped_unsent
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    pub(crate) fn try_begin_write(&self, marks_dispatched: bool) -> bool {
        if !self.permission.load(std::sync::atomic::Ordering::Acquire)
            || tokio::time::Instant::now() >= self.deadline
        {
            self.mark_skipped_unsent();
            return false;
        }
        if !self.state.try_claim_write(marks_dispatched) {
            if !self.state.was_dispatched() {
                self.skipped_unsent
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            return false;
        }
        true
    }
}

/// 桌面端确认式设备操作的投递回执级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceDelivery {
    /// 已收到设备端 MCP 的 JSON-RPC 成功回执（如调参、状态刷新、彩屏 `self.screen.preview_image`、重启存活探测）。
    Confirmed,
    /// 协议消息已写入连接（WebSocket 经匹配 `Pong` 核验对端接收、MQTT 经底层写协程 flush），但固件对此类消息无业务回执。
    Sent,
    /// 设备当前正处于思考或播报中，预览文字卡仅暂存在本机会话内存，待本轮语音播完后自动补发。
    Queued,
}

pub(crate) struct DeviceRequestHandle {
    pub session_id: String,
    pub supports_mcp: bool,
    pub permission: Arc<std::sync::atomic::AtomicBool>,
    pub sender: tokio::sync::mpsc::UnboundedSender<DeviceRequest>,
    /// 这个会话最近开始的对话轮次编号（0 为还没有；完整过程记录把看图等旁路请求归到这一轮，n110）
    pub turn: u64,
}

pub(crate) struct Shared {
    pub config: ServerConfig,
    pub http_port: u16,
    pub vision_quotas: Arc<vision::VisionQuotas>,
    /// 2026-10-16：待接进对话上下文的照片（只在用户打开对应开关时写入）。
    pub vision_photos: Arc<vision::VisionPhotos>,
    /// 2026-12-15：热替换对话大模型时递增，通知各活跃会话在下一轮无锁清空本地 `history` 与 `carried_photo` 里的旧图片。
    pub strip_images_epoch: std::sync::atomic::AtomicU64,
    /// 2026-12-15：按设备暂存最近一次 `/mcp/vision/explain` 失败原因码，供本轮 `self.camera.take_photo` 报错改写，避免固件固定文案 `Failed to upload photo` 误导大模型。
    pub vision_failures: Arc<vision::VisionFailureStore>,
    /// 2026-11-07：桌面端「摄像头」标签页的内存帧与一次性抓拍票据。
    pub camera_preview: Arc<vision::CameraPreviewStore>,
    /// n235 统一语音多源看图执行器（仅在宿主挂载 `ServerConfig::camera_capture` 时启用）。
    pub host_look: Option<Arc<vision::HostLook>>,
    pub preview_store: Arc<preview_push::PreviewStore>,
    /// n61：待设备下载的唤醒词资源包（只在内存里，30 分钟过期）
    pub assets_store: wake_assets::AssetsStore,
    /// n163：待设备来取的待机语音通知音频（只在内存里，2 分钟过期）
    pub notify_store: Arc<notify_audio::NotifyStore>,
    /// n83：小智三层字库服务端 `glyph_push` 协调器（支持 `noto-v1-full` 热加载与内置 `common` 离线兜底）
    pub glyph_fonts: Arc<glyph_font::GlyphFontService>,
    pub screen_card_style: std::sync::Mutex<ScreenCardStyle>,
    pub ws_port: u16,
    /// n71 常连模式实际监听的 MQTT / UDP 端口；没开或端口开不了为 `None`（OTA 不下发 MQTT）
    pub mqtt_ports: Option<MqttConfig>,
    pub signer: TokenSigner,
    pub registry: Arc<dyn DeviceRegistry>,
    pub state: state::LiveState,
    pub shutdown: tokio::sync::watch::Receiver<bool>,
    /// 同一条加工任务只让一个在线会话播报结束。
    pub job_announcements: jobs::AnnounceLog,
    /// 桌面端 → 已连接设备的即时请求：按设备 MAC 绑定当前活跃会话（带 session_id 与 MCP 能力标志）
    pub device_requests:
        std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, DeviceRequestHandle>>>,
    /// 设备快照后台落库序号门禁：保证按会话提交顺序落库，避免并发 `spawn_blocking` 旧快照覆盖新快照。
    snapshot_seq: std::sync::atomic::AtomicU64,
    snapshot_write_gate:
        Arc<std::sync::Mutex<std::collections::HashMap<(String, &'static str), u64>>>,
    /// 全网卡监听的并发连接与固件下载上限，防止局域网洪泛拖垮桌面主库或内存。
    pub ws_connections: Arc<tokio::sync::Semaphore>,
    pub http_requests: Arc<tokio::sync::Semaphore>,
    pub firmware_downloads: Arc<tokio::sync::Semaphore>,
    /// VA2/VC1 本机 127.0.0.1 调试入口鉴权门禁与测试时间窗存储。
    pub debug_gate: Arc<debug_api::DebugApiGate>,
    pub bench_windows: debug_api::BenchWindowStore,
    pub bench_window_changed: tokio::sync::Notify,
    /// r77 / n144 内置语音计时提醒（仅存内存）。
    pub timers: Arc<timer::TimerStore>,
}

/// 将到点的计时提醒投递给发起提醒的原设备；设备不在线或已撤销时记来源为小智的事件，绝不改投其他设备。
pub(crate) fn dispatch_fired_timer_to(
    device_requests: &std::sync::Mutex<std::collections::HashMap<String, DeviceRequestHandle>>,
    state: &state::LiveState,
    fired: timer::FiredTimer,
) {
    let speech = fired.speech();
    let delivered = device_requests
        .lock()
        .ok()
        .and_then(|map| {
            let handle = map.get(&fired.device_id)?;
            handle
                .permission
                .load(std::sync::atomic::Ordering::Acquire)
                .then(|| handle.sender.clone())
        })
        .is_some_and(|sender| {
            sender
                .send(DeviceRequest::TimerReminder {
                    id: fired.id.clone(),
                    speech: speech.clone(),
                })
                .is_ok()
        });
    if !delivered {
        state.event_in_flow(
            EventRecord::warn(
                DiagCategory::Device,
                format!(
                    "计时提醒已到期（设备 {} 不在线，未播报）：{speech}",
                    fired.device_id
                ),
            )
            .app_log_text(format!(
                "计时提醒已到期（设备 {} 不在线，未播报）",
                fired.device_id
            ))
            .source(DiagSource::Xiaozhi),
            session::device_flow(&fired.device_id),
        );
    }
}

/// 供宿主在释放 `VoiceServer` 外层互斥锁后向在线设备发送带应答确认的交互控制请求。
#[derive(Clone)]
pub struct DeviceCommander {
    runtime: tokio::runtime::Handle,
    shared: Arc<Shared>,
}

impl DeviceCommander {
    fn block_on_result<T: Send + 'static>(
        &self,
        fut: impl std::future::Future<Output = Result<T, String>> + Send + 'static,
    ) -> Result<T, String> {
        if tokio::runtime::Handle::try_current().is_ok() {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            self.runtime.spawn(async move {
                let _ = tx.send(fut.await);
            });
            rx.recv()
                .unwrap_or_else(|_| Err("内置语音服务请求已中止".to_owned()))
        } else {
            self.runtime.block_on(fut)
        }
    }

    /// 发送桌面端设备控制请求并等待设备侧确认；若设备断电/掉线无响应则超时报错并立即清理半开在线会话。
    pub fn request_confirmed(
        &self,
        device_id: &str,
        request: DeviceRequest,
    ) -> Result<DeviceDelivery, String> {
        let shared = self.shared.clone();
        let dev = device_id.to_owned();
        self.block_on_result(
            async move { shared.device_request_confirmed_async(&dev, request).await },
        )
    }

    /// 向指定在线设备推送全屏画风试看场景（或半屏展示卡）并等待设备侧确认。
    pub fn push_scene_confirmed(
        &self,
        device_id: &str,
        pose: BotPose,
        style_override: Option<ScreenCardStyle>,
    ) -> Result<DeviceDelivery, String> {
        let active_style = style_override.unwrap_or_else(|| self.shared.card_style());
        let summary = match active_style {
            ScreenCardStyle::MossHud => format!("MOSS太空舱 · {}", pose.moss_hud_label_zh()),
            ScreenCardStyle::GoggleBot => format!("小MOSS护目镜机器人 · {}", pose.label_zh()),
        };
        let active = self.shared.active_session(device_id);
        let request = if active.as_ref().is_some_and(|s| s.screen_pack) {
            DeviceRequest::ShowScene {
                scene: pose,
                style: active_style,
            }
        } else {
            let screen_size = active
                .as_ref()
                .and_then(|s| s.screen_width.zip(s.screen_height));
            let (cw, ch) = preview_push::optimal_canvas_for_screen(screen_size);
            let png = preview_push::make_scene_showcase_png(pose, active_style, 1, cw, ch)?;
            DeviceRequest::PreviewScreen {
                token: Some(self.shared.preview_store.stage_prebuilt_png(png)?),
                summary,
            }
        };
        self.request_confirmed(device_id, request)
    }

    /// 向指定在线设备推送雕刻预览并等待设备侧确认。
    pub fn push_preview_confirmed(
        &self,
        device_id: &str,
        source_bytes: Option<&[u8]>,
        summary: &str,
        ruler_ascii: Option<&str>,
    ) -> Result<DeviceDelivery, String> {
        let clean_summary: String = summary
            .replace(['\r', '\n'], " ")
            .trim()
            .chars()
            .take(96)
            .collect();
        let token = if let Some(bytes) = source_bytes.filter(|b| !b.is_empty()) {
            let screen_size = self
                .shared
                .active_session(device_id)
                .and_then(|s| s.screen_width.zip(s.screen_height));
            let (cw, ch) = preview_push::optimal_canvas_for_screen(screen_size);
            Some(self.shared.preview_store.stage_thumbnail_for_style(
                bytes,
                cw,
                ch,
                ruler_ascii,
                self.shared.card_style(),
            )?)
        } else {
            None
        };
        self.request_confirmed(
            device_id,
            DeviceRequest::PreviewScreen {
                token,
                summary: clean_summary,
            },
        )
    }
}

impl Shared {
    fn request_needs_device_mcp(request: &DeviceRequest) -> bool {
        match request {
            DeviceRequest::Confirmed { inner, .. } => Self::request_needs_device_mcp(inner),
            DeviceRequest::PreviewScreen { .. }
            | DeviceRequest::ShowScene { .. }
            | DeviceRequest::InjectText { .. }
            | DeviceRequest::InjectAudio { .. }
            | DeviceRequest::TimerReminder { .. } => false,
            _ => true,
        }
    }

    pub(crate) fn send_device_request(
        &self,
        device_id: &str,
        request: DeviceRequest,
    ) -> Result<(), String> {
        let sender = {
            let map = self
                .device_requests
                .lock()
                .map_err(|_| "设备会话表锁失败".to_owned())?;
            let Some(handle) = map.get(device_id) else {
                return Err(format!("设备 {device_id} 当前不在线"));
            };
            if !handle.permission.load(std::sync::atomic::Ordering::Acquire) {
                return Err(format!("设备 {device_id} 授权已撤销，请求未下发"));
            }
            if !handle.supports_mcp && Self::request_needs_device_mcp(&request) {
                return Err(format!("设备 {device_id} 未启用设备端 MCP，无法执行该操作"));
            }
            handle.sender.clone()
        };
        if sender.send(request).is_err() {
            let message = format!("设备 {device_id} 的会话刚刚结束，请求未下发");
            self.state.event(
                EventRecord::warn(DiagCategory::Device, message.clone())
                    .hint("设备刚断开：等它重新连上后再试"),
            );
            return Err(message);
        }
        Ok(())
    }

    pub(crate) async fn device_request_confirmed_async(
        &self,
        device_id: &str,
        request: DeviceRequest,
    ) -> Result<DeviceDelivery, String> {
        struct CancelOnDrop {
            state: Arc<ConfirmedWriteState>,
            armed: bool,
        }
        impl Drop for CancelOnDrop {
            fn drop(&mut self) {
                if self.armed {
                    let _ = self.state.cancel_and_was_dispatched();
                }
            }
        }
        let deadline = tokio::time::Instant::now() + self.config.device_control_timeout;
        let state = ConfirmedWriteState::new();
        let mut cancel_guard = CancelOnDrop {
            state: state.clone(),
            armed: true,
        };
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        self.send_device_request(
            device_id,
            DeviceRequest::Confirmed {
                inner: Box::new(request),
                deadline,
                state: state.clone(),
                ack: ack_tx,
            },
        )?;
        let outer_wait = self.config.device_control_timeout + Duration::from_secs(2);
        match tokio::time::timeout(outer_wait, ack_rx).await {
            Ok(Ok(res)) => {
                cancel_guard.armed = false;
                res
            }
            Ok(Err(_)) | Err(_) => {
                let sent = state.cancel_and_was_dispatched();
                cancel_guard.armed = false;
                let still_online = self.active_session(device_id).is_some();
                let tail = if still_online {
                    "当前会话尚未断开"
                } else {
                    "连接已断开"
                };
                if sent {
                    Err(format!(
                        "设备 {device_id} 无响应超时，指令已发出但执行结果未知（{tail}）"
                    ))
                } else {
                    Err(format!("设备 {device_id} 无响应超时，请求未下发（{tail}）"))
                }
            }
        }
    }

    pub(crate) fn card_style(&self) -> ScreenCardStyle {
        self.screen_card_style
            .lock()
            .map(|g| *g)
            .unwrap_or(ScreenCardStyle::MossHud)
    }

    /// 异步落库设备快照并按 `(device_id, kind)` 单调序号串行防乱序覆盖，绝不阻塞 2-worker Tokio 音频线程。
    pub(crate) fn schedule_device_snapshot(
        &self,
        device_id: &str,
        kind: &'static str,
        payload: String,
    ) {
        let seq = self
            .snapshot_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            .saturating_add(1);
        let registry = self.registry.clone();
        let gate = self.snapshot_write_gate.clone();
        let device = device_id.to_owned();
        let run = move || {
            let mut latest = gate.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let key = (device.clone(), kind);
            if latest.get(&key).copied().is_some_and(|prev| seq < prev) {
                return;
            }
            latest.insert(key, seq);
            registry.device_snapshot(&device, kind, &payload);
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn_blocking(run);
        } else {
            run();
        }
    }

    /// 取指定设备当前活跃会话（严格匹配 `device_requests` 当前登记的 `session_id`），
    /// 避免设备重启断网后旧半开连接阴影覆盖新连接，或在新连接正常断开后“复活”旧半开僵尸连接。
    pub(crate) fn active_session(&self, device_id: &str) -> Option<state::SessionView> {
        let sid = self
            .device_requests
            .lock()
            .ok()
            .and_then(|map| map.get(device_id).map(|h| h.session_id.clone()))?;
        self.state
            .session_by_id(&sid)
            .filter(|s| s.device_id == device_id)
    }

    /// 每台在线设备只保留一条当前活跃会话（规则与 [`Self::active_session`] 一致，按 `device_id` 升序）。
    pub(crate) fn active_device_sessions(&self) -> Vec<state::SessionView> {
        self.sync_bench_windows();
        let mut handles: Vec<(String, String)> = self
            .device_requests
            .lock()
            .map(|map| {
                map.iter()
                    .map(|(dev, h)| (dev.clone(), h.session_id.clone()))
                    .collect()
            })
            .unwrap_or_default();
        handles.sort_by(|a, b| a.0.cmp(&b.0));
        self.state.sessions_for_handles(&handles)
    }

    /// VC1 同步检查调试令牌过期、调试开关状态、时间窗到期与失活会话，到期立即恢复普通轮次并记录原因。
    pub(crate) fn sync_bench_windows(&self) {
        if self.debug_gate.check_expiry() {
            self.close_all_bench_windows(BenchWindowCloseReason::TokenExpired, "调试令牌已失效");
            return;
        }
        if !self.debug_gate.snapshot().enabled {
            self.close_all_bench_windows(BenchWindowCloseReason::DebugDisabled, "调试开关已关闭");
            return;
        }
        // 先判到期再判失活，避免已到期窗口在设备断开时被误记为 device_disconnected
        for expired in self.bench_windows.expire_due() {
            self.state.set_bench_window(&expired.device_id, None);
            self.state.event_in_flow(
                EventRecord::info(
                    DiagCategory::Config,
                    format!(
                        "测试时间窗已关闭（到达最长时长）：设备 {} 已恢复普通轮次",
                        expired.device_id
                    ),
                )
                .source(DiagSource::Moss),
                session::device_flow(&expired.device_id),
            );
        }
        let stale = {
            let active_handles = self.device_requests.lock().ok();
            self.bench_windows.prune_inactive(|dev, sid| {
                let Some(map) = active_handles.as_ref() else {
                    return Some(BenchWindowCloseReason::DeviceDisconnected);
                };
                match map.get(dev) {
                    Some(h)
                        if h.session_id == sid
                            && h.permission.load(std::sync::atomic::Ordering::Acquire) =>
                    {
                        None
                    }
                    Some(h) if h.session_id == sid => Some(BenchWindowCloseReason::DeviceRevoked),
                    _ => Some(BenchWindowCloseReason::DeviceDisconnected),
                }
            })
        };
        for (closed, reason_kind) in stale {
            self.state.set_bench_window(&closed.device_id, None);
            let label = match reason_kind {
                BenchWindowCloseReason::DeviceRevoked => "设备授权已撤销",
                _ => "设备断开",
            };
            self.state.event_in_flow(
                EventRecord::info(
                    DiagCategory::Config,
                    format!(
                        "测试时间窗已关闭（{label}）：设备 {} 已恢复普通轮次",
                        closed.device_id
                    ),
                )
                .source(DiagSource::Moss),
                session::device_flow(&closed.device_id),
            );
        }
    }

    pub(crate) fn is_bench_window_active(&self, device_id: &str) -> bool {
        self.sync_bench_windows();
        let sid = self
            .device_requests
            .lock()
            .ok()
            .and_then(|map| map.get(device_id).map(|h| h.session_id.clone()));
        let Some(sid) = sid else {
            return false;
        };
        self.bench_windows
            .active_for_session(device_id, &sid)
            .is_some()
    }

    pub(crate) fn is_bench_window_active_for_session(
        &self,
        device_id: &str,
        session_id: &str,
    ) -> bool {
        self.sync_bench_windows();
        self.bench_windows
            .active_for_session(device_id, session_id)
            .is_some()
    }

    pub(crate) fn bench_window_deadline_for_session(
        &self,
        device_id: &str,
        session_id: &str,
    ) -> Option<tokio::time::Instant> {
        let win_deadline = self
            .bench_windows
            .next_deadline_for_session(device_id, session_id)?;
        let token_deadline = self
            .debug_gate
            .remaining_until_expiry()
            .map(|rem| tokio::time::Instant::now() + rem);
        Some(match token_deadline {
            Some(tok) => win_deadline.min(tok),
            None => win_deadline,
        })
    }

    pub(crate) fn open_bench_window(
        &self,
        device_id: &str,
        max_minutes: u32,
    ) -> Result<BenchWindowView, InjectTurnError> {
        match self.open_bench_window_with_options(device_id, max_minutes, false)? {
            debug_api::BenchWindowOpenOutcome::Active(view) => Ok(view),
            debug_api::BenchWindowOpenOutcome::Pending(_) => Err(InjectTurnError::offline(
                format!("设备 {device_id} 当前不在线"),
            )),
        }
    }

    pub(crate) fn open_bench_window_with_options(
        &self,
        device_id: &str,
        max_minutes: u32,
        allow_offline: bool,
    ) -> Result<debug_api::BenchWindowOpenOutcome, InjectTurnError> {
        self.sync_bench_windows();
        if self.config.mode == ServerMode::Echo || self.config.conversation.is_none() {
            return Err(InjectTurnError::conflict(
                "echo_mode",
                "内置语音当前处于回声模式（未配置识别/大模型/合成），无法打开测试时间窗",
            ));
        }
        if !self.debug_gate.is_enabled_valid() {
            return Err(InjectTurnError {
                code: "debug_disabled".into(),
                http_status: 403,
                message: "本机 AI 调试注入开关未开启或令牌已失效，无法打开测试时间窗".into(),
            });
        }
        if max_minutes == 0 || max_minutes > MAX_BENCH_WINDOW_MINUTES {
            return Err(InjectTurnError {
                code: "invalid_max_minutes".into(),
                http_status: 400,
                message: format!("max_minutes 须为 1 ~ {MAX_BENCH_WINDOW_MINUTES} 分钟"),
            });
        }
        if device_id == "*" {
            if !allow_offline {
                return Err(InjectTurnError {
                    code: "invalid_device_id".into(),
                    http_status: 400,
                    message: "device_id 为 * 仅支持 allow_offline 预开窗".into(),
                });
            }
            if self.bench_windows.is_user_stopped("*") {
                return Err(InjectTurnError {
                    code: "bench_window_user_stopped".into(),
                    http_status: 403,
                    message: "用户已在桌面点击“立即结束测试”，禁止脚本重新打开测试时间窗；如需再次测试，请关闭再重新开启“允许本机 AI 调试注入”开关".into(),
                });
            }
            let pending = self
                .bench_windows
                .pre_arm("*", max_minutes, Duration::from_secs(60));
            return Ok(debug_api::BenchWindowOpenOutcome::Pending(pending));
        }
        if self.bench_windows.is_user_stopped(device_id) {
            return Err(InjectTurnError {
                code: "bench_window_user_stopped".into(),
                http_status: 403,
                message: "用户已在桌面点击“立即结束测试”，禁止脚本重新打开测试时间窗；如需再次测试，请关闭再重新开启“允许本机 AI 调试注入”开关".into(),
            });
        }
        let online = {
            let map = self.device_requests.lock().map_err(|_| {
                InjectTurnError::conflict("session_lock_failed", "设备会话表锁失败")
            })?;
            map.get(device_id)
                .map(|handle| (handle.session_id.clone(), handle.permission.clone()))
        };
        let Some((session_id, allowed)) = online else {
            if allow_offline {
                let pending =
                    self.bench_windows
                        .pre_arm(device_id, max_minutes, Duration::from_secs(120));
                return Ok(debug_api::BenchWindowOpenOutcome::Pending(pending));
            }
            return Err(InjectTurnError::offline(format!(
                "设备 {device_id} 当前不在线"
            )));
        };
        if !allowed.load(std::sync::atomic::Ordering::Acquire) {
            return Err(InjectTurnError::forbidden(
                "设备授权已撤销，无法打开测试时间窗",
            ));
        }
        let view = self.bench_windows.open(device_id, &session_id, max_minutes);
        // 防开窗与断连/重连竞态：写表后复核会话仍为当前在线且已授权会话，否则立即回滚
        let still_active = self.device_requests.lock().ok().is_some_and(|map| {
            map.get(device_id).is_some_and(|h| {
                h.session_id == session_id
                    && h.permission.load(std::sync::atomic::Ordering::Acquire)
            })
        });
        if !still_active {
            let _ = self
                .bench_windows
                .rollback_if_session(device_id, &session_id);
            return Err(if !allowed.load(std::sync::atomic::Ordering::Acquire) {
                InjectTurnError::forbidden("设备授权已撤销，无法打开测试时间窗")
            } else {
                InjectTurnError::offline(format!("设备 {device_id} 当前不在线"))
            });
        }
        self.state.set_bench_window(device_id, Some(view.clone()));
        self.bench_window_changed.notify_waiters();
        self.state.event_in_flow(
            EventRecord::info(
                DiagCategory::Config,
                format!(
                    "测试时间窗已打开（最长 {} 分钟）：设备 {} 的全部轮次将按模拟处理，物理动作已锁定",
                    view.max_minutes, device_id
                ),
            )
            .source(DiagSource::Moss),
            session::device_flow(device_id),
        );
        Ok(debug_api::BenchWindowOpenOutcome::Active(view))
    }

    /// n150 设备新会话接入（发 `hello` 之前）检查离线预开窗：若存在则立即激活锁定，消除自动唤醒后的无锁空档。
    pub(crate) fn activate_pending_bench_window(
        &self,
        device_id: &str,
        session_id: &str,
    ) -> Option<BenchWindowView> {
        if self.config.mode == ServerMode::Echo
            || self.config.conversation.is_none()
            || !self.debug_gate.is_enabled_valid()
        {
            return None;
        }
        let view = self.bench_windows.activate_pending(device_id, session_id)?;
        self.state.set_bench_window(device_id, Some(view.clone()));
        self.bench_window_changed.notify_waiters();
        self.state.event_in_flow(
            EventRecord::info(
                DiagCategory::Config,
                format!(
                    "测试时间窗已随设备接入自动锁定（最长 {} 分钟）：设备 {} 的全部轮次将按模拟处理，物理动作已锁定",
                    view.max_minutes, device_id
                ),
            )
            .source(DiagSource::Moss),
            session::device_flow(device_id),
        );
        Some(view)
    }

    #[cfg(test)]
    pub(crate) fn open_bench_window_for_test(
        &self,
        device_id: &str,
        ttl: Duration,
    ) -> Result<BenchWindowView, InjectTurnError> {
        self.sync_bench_windows();
        if !self.debug_gate.is_enabled_valid() {
            return Err(InjectTurnError {
                code: "debug_disabled".into(),
                http_status: 403,
                message: "调试开关未开启".into(),
            });
        }
        if self.bench_windows.is_user_stopped(device_id) {
            return Err(InjectTurnError {
                code: "bench_window_user_stopped".into(),
                http_status: 403,
                message: "用户已在桌面点击“立即结束测试”，禁止脚本重新打开测试时间窗".into(),
            });
        }
        let Some(session) = self.active_session(device_id) else {
            return Err(InjectTurnError::offline(format!(
                "设备 {device_id} 当前不在线"
            )));
        };
        let view = self
            .bench_windows
            .open_with_duration(device_id, &session.session_id, ttl);
        self.state.set_bench_window(device_id, Some(view.clone()));
        self.bench_window_changed.notify_waiters();
        Ok(view)
    }

    pub(crate) fn close_bench_window(
        &self,
        device_id: &str,
        kind: BenchWindowCloseReason,
        reason: &str,
    ) -> bool {
        let current_sid = self
            .device_requests
            .lock()
            .ok()
            .and_then(|map| map.get(device_id).map(|h| h.session_id.clone()));
        let (closed, changed) =
            self.bench_windows
                .close_with_session(device_id, current_sid.as_deref(), kind);
        self.state.set_bench_window(device_id, None);
        if let Some(closed) = closed {
            self.bench_window_changed.notify_waiters();
            self.state.event_in_flow(
                EventRecord::info(
                    DiagCategory::Config,
                    format!(
                        "测试时间窗已关闭（{reason}）：设备 {} 已恢复普通轮次",
                        closed.device_id
                    ),
                )
                .source(DiagSource::Moss),
                session::device_flow(&closed.device_id),
            );
            return true;
        }
        if kind == BenchWindowCloseReason::UserStopped {
            self.bench_window_changed.notify_waiters();
            self.state.event_in_flow(
                EventRecord::info(
                    DiagCategory::Config,
                    format!(
                        "已登记用户手动结束测试（{reason}，触发设备 {device_id}）：后续禁止脚本重开任何设备或通过通配 * 挂载测试时间窗，桌面重新开启调试开关后恢复"
                    ),
                )
                .source(DiagSource::Moss),
                session::device_flow(device_id),
            );
            return true;
        }
        if changed {
            self.bench_window_changed.notify_waiters();
            return true;
        }
        false
    }

    pub(crate) fn close_bench_window_for_session(
        &self,
        device_id: &str,
        session_id: &str,
        kind: BenchWindowCloseReason,
        reason: &str,
    ) -> bool {
        let Some(closed) = self
            .bench_windows
            .close_if_session(device_id, session_id, kind)
        else {
            return false;
        };
        self.state.set_bench_window(&closed.device_id, None);
        self.bench_window_changed.notify_waiters();
        self.state.event_in_flow(
            EventRecord::info(
                DiagCategory::Config,
                format!(
                    "测试时间窗已关闭（{reason}）：设备 {} 已恢复普通轮次",
                    closed.device_id
                ),
            )
            .source(DiagSource::Moss),
            session::device_flow(&closed.device_id),
        );
        true
    }

    pub(crate) fn close_all_bench_windows(
        &self,
        kind: BenchWindowCloseReason,
        reason: &str,
    ) -> usize {
        let closed = self.bench_windows.close_all(kind);
        let count = closed.len();
        for view in closed {
            self.state.set_bench_window(&view.device_id, None);
            self.state.event_in_flow(
                EventRecord::info(
                    DiagCategory::Config,
                    format!(
                        "测试时间窗已关闭（{reason}）：设备 {} 已恢复普通轮次",
                        view.device_id
                    ),
                )
                .source(DiagSource::Moss),
                session::device_flow(&view.device_id),
            );
        }
        if count > 0 {
            self.bench_window_changed.notify_waiters();
        }
        count
    }

    /// VC2 异步在测试时间窗内按设备上行帧节奏注入数字音频，用于与喇叭外放对照。
    pub(crate) async fn inject_audio_async(
        &self,
        device_id: &str,
        pcm: Vec<i16>,
        sample_rate: u32,
        frame_ms: u32,
        lead_silence_ms: u32,
        tail_silence_ms: u32,
    ) -> Result<InjectTurnAck, InjectTurnError> {
        if pcm.is_empty() {
            return Err(InjectTurnError::invalid("数字音频不能为空"));
        }
        let (session_id, sender, allowed) = {
            let map = self.device_requests.lock().map_err(|_| {
                InjectTurnError::conflict("session_lock_failed", "设备会话表锁失败")
            })?;
            let Some(handle) = map.get(device_id) else {
                return Err(InjectTurnError::offline(format!(
                    "设备 {device_id} 当前不在线"
                )));
            };
            (
                handle.session_id.clone(),
                handle.sender.clone(),
                handle.permission.clone(),
            )
        };
        if !allowed.load(std::sync::atomic::Ordering::Acquire) {
            return Err(InjectTurnError::forbidden(
                "设备授权已撤销，无法注入数字音频",
            ));
        }
        if !self.is_bench_window_active_for_session(device_id, &session_id) {
            return Err(InjectTurnError {
                code: "bench_window_required".into(),
                http_status: 403,
                message: "数字音频注入仅允许在已打开的测试时间窗内使用".into(),
            });
        }
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        if sender
            .send(DeviceRequest::InjectAudio {
                pcm,
                sample_rate,
                frame_ms,
                lead_silence_ms,
                tail_silence_ms,
                reply: reply_tx,
            })
            .is_err()
        {
            return Err(InjectTurnError::offline(format!(
                "设备 {device_id} 的会话刚刚结束，数字音频注入未送达"
            )));
        }
        match tokio::time::timeout(Duration::from_secs(45), reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(InjectTurnError::offline(format!(
                "设备 {device_id} 会话在数字音频注入完成前断开"
            ))),
            Err(_) => Err(InjectTurnError::conflict(
                "inject_audio_timeout",
                "等待数字音频注入触发轮次超时",
            )),
        }
    }

    /// 按每台设备的当前活跃会话聚合主状态与音量（避免重启残留的半开旧连接卡死顶栏脉冲）。
    pub(crate) fn active_aggregate_pulse(&self) -> (Option<String>, u8) {
        let active = self.active_device_sessions();
        state::LiveState::aggregate_pulse_of(active.iter())
    }

    /// VA1 异步向指定在线设备注入一段文字，等待会话同步受理或返回明确忙碌/离线错误。
    pub(crate) async fn inject_text_async(
        &self,
        device_id: &str,
        text: String,
        simulated: bool,
    ) -> Result<InjectTurnAck, InjectTurnError> {
        let trimmed = text.trim();
        if trimmed.is_empty()
            || trimmed.chars().count() > 500
            || trimmed.chars().any(char::is_control)
        {
            return Err(InjectTurnError::invalid(
                "注入文字须为 1~500 字且不含控制字符",
            ));
        }
        let sender = {
            let map = self.device_requests.lock().map_err(|_| {
                InjectTurnError::conflict("session_lock_failed", "设备会话表锁失败")
            })?;
            let Some(handle) = map.get(device_id) else {
                return Err(InjectTurnError::offline(format!(
                    "设备 {device_id} 当前不在线"
                )));
            };
            handle.sender.clone()
        };
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        if sender
            .send(DeviceRequest::InjectText {
                text: trimmed.to_owned(),
                simulated,
                reply: reply_tx,
            })
            .is_err()
        {
            return Err(InjectTurnError::offline(format!(
                "设备 {device_id} 的会话刚刚结束，注入未送达"
            )));
        }
        match tokio::time::timeout(Duration::from_secs(5), reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(InjectTurnError::offline(format!(
                "设备 {device_id} 会话在受理注入前断开"
            ))),
            Err(_) => Err(InjectTurnError::conflict(
                "inject_timeout",
                "等待设备会话受理注入超时，请稍后再试",
            )),
        }
    }
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn unix_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
/// 内置语音服务专用 Tokio 线程名，供同步宿主入口检查调用上下文。
pub const VOICE_SERVER_RUNTIME_THREAD_NAME: &str = "moss-voice";

/// 运行中的内置语音服务。丢弃或调用 [`stop`](Self::stop) 时关闭。
pub struct VoiceServer {
    runtime: Option<tokio::runtime::Runtime>,
    shutdown: tokio::sync::watch::Sender<bool>,
    shared: Arc<Shared>,
    ws_port: u16,
    http_port: u16,
    mdns: Option<mdns_sd::ServiceDaemon>,
    debug_listener: std::sync::Mutex<Option<(u16, tokio::sync::watch::Sender<bool>)>>,
    /// 监听器任务真实存活期间持有的 OS 端口（仅在 axum::serve 退出释放 TcpListener 后经 Drop 清零，I1）。
    debug_listener_live_port: Arc<std::sync::atomic::AtomicU16>,
    /// 监听器任务真正退出释放套接字时触发的回调（用于异步同步最新自环拦截端口集合，覆盖手动关闭/过期/回滚，I1）。
    debug_listener_exit_hook: std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

const BIND_RETRY_INTERVAL: Duration = Duration::from_millis(200);

fn bind(
    ip: IpAddr,
    port: u16,
    label: &str,
    retry_attempts: u8,
) -> Result<std::net::TcpListener, String> {
    let addr = SocketAddr::new(ip, port);
    let mut attempt = 0u8;
    let listener = loop {
        match std::net::TcpListener::bind(addr) {
            Ok(listener) => break listener,
            Err(error)
                if error.kind() == std::io::ErrorKind::AddrInUse && attempt < retry_attempts =>
            {
                attempt += 1;
                std::thread::sleep(BIND_RETRY_INTERVAL);
            }
            Err(error) => {
                return Err(if error.kind() == std::io::ErrorKind::AddrInUse {
                    format!(
                        "{label}端口 {port} 已被占用（可能有外部 xiaozhi-server 正在运行），请先停止它或在设置中换端口"
                    )
                } else {
                    format!("{label}端口 {port} 无法监听：{error}")
                });
            }
        }
    };
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("{label}端口设置失败：{error}"))?;
    Ok(listener)
}

fn bind_udp(
    ip: IpAddr,
    port: u16,
    retry_attempts: u8,
) -> Result<std::net::UdpSocket, std::io::Error> {
    let addr = SocketAddr::new(ip, port);
    let mut attempt = 0u8;
    loop {
        match std::net::UdpSocket::bind(addr) {
            Ok(socket) => return Ok(socket),
            Err(error)
                if error.kind() == std::io::ErrorKind::AddrInUse && attempt < retry_attempts =>
            {
                attempt += 1;
                std::thread::sleep(BIND_RETRY_INTERVAL);
            }
            Err(error) => return Err(error),
        }
    }
}

impl VoiceServer {
    /// 绑定端口并启动。端口被占用等错误在这里同步返回。
    pub fn start(config: ServerConfig, registry: Arc<dyn DeviceRegistry>) -> Result<Self, String> {
        if !(300..=600).contains(&config.barge_in_ms) {
            return Err("插话时长须为 300 ~ 600 毫秒".into());
        }
        if config.mode == ServerMode::Chat && config.conversation.is_none() {
            return Err("对话模式需要先配置语音识别、大模型与语音合成".into());
        }
        let secret = registry.token_secret()?;
        if secret.len() < 16 {
            return Err("设备 token 密钥过短".into());
        }
        let ws_listener = bind(
            config.bind,
            config.ws_port,
            "设备连接（WebSocket）",
            config.bind_retry_attempts,
        )?;
        let http_listener = bind(
            config.bind,
            config.http_port,
            "OTA ",
            config.bind_retry_attempts,
        )?;
        // n71 常连模式端口开不了时不影响主服务：记一条事件，OTA 照旧只下发 WebSocket
        let mut mqtt_error = None;
        let mqtt_sockets = match config.mqtt {
            Some(mqtt) if mqtt.port == 8883 => {
                mqtt_error = Some("MQTT 端口不能用 8883（小智固件会改走加密连接）".to_owned());
                None
            }
            Some(mqtt) => match (
                bind(
                    config.bind,
                    mqtt.port,
                    "常连（MQTT）",
                    config.bind_retry_attempts,
                ),
                bind_udp(config.bind, mqtt.udp_port, config.bind_retry_attempts),
            ) {
                (Ok(tcp), Ok(udp)) if udp.set_nonblocking(true).is_ok() => Some((tcp, udp)),
                (Err(error), _) => {
                    mqtt_error = Some(error);
                    None
                }
                (_, Err(error)) => {
                    mqtt_error = Some(format!(
                        "常连语音 UDP 端口 {} 无法监听：{error}",
                        mqtt.udp_port
                    ));
                    None
                }
                _ => {
                    mqtt_error = Some("常连语音 UDP 端口设置失败".to_owned());
                    None
                }
            },
            None => None,
        };
        let mqtt_ports = match &mqtt_sockets {
            Some((tcp, udp)) => Some(MqttConfig {
                port: tcp.local_addr().map_err(|e| e.to_string())?.port(),
                udp_port: udp.local_addr().map_err(|e| e.to_string())?.port(),
            }),
            None => None,
        };
        let ws_port = ws_listener.local_addr().map_err(|e| e.to_string())?.port();
        let http_port = http_listener
            .local_addr()
            .map_err(|e| e.to_string())?
            .port();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name(VOICE_SERVER_RUNTIME_THREAD_NAME)
            .enable_all()
            .build()
            .map_err(|error| format!("创建语音服务运行时失败：{error}"))?;
        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        if let Some(conv) = config.conversation.as_ref() {
            conv.set_downlink_sample_rate(config.downlink_sample_rate);
        }
        let vision_quotas = Arc::new(vision::VisionQuotas::default());
        let vision_photos = Arc::new(vision::VisionPhotos::default());
        let camera_preview = Arc::new(vision::CameraPreviewStore::default());
        let host_look = config.camera_capture.clone().map(|capture| {
            Arc::new(vision::HostLook::new(
                capture,
                config.vision.clone(),
                vision_quotas.clone(),
                vision_photos.clone(),
                camera_preview.clone(),
                config
                    .conversation
                    .as_ref()
                    .and_then(|c| c.process_trace.clone()),
            ))
        });
        let shared = Arc::new(Shared {
            config: config.clone(),
            ws_port,
            http_port,
            mqtt_ports,
            vision_quotas,
            vision_photos,
            strip_images_epoch: std::sync::atomic::AtomicU64::new(0),
            vision_failures: Arc::new(vision::VisionFailureStore::default()),
            camera_preview,
            host_look,
            preview_store: Arc::new(preview_push::PreviewStore::default()),
            assets_store: wake_assets::AssetsStore::default(),
            notify_store: Default::default(),
            glyph_fonts: Arc::new(glyph_font::GlyphFontService::new(
                config.full_font_dir.clone(),
            )),
            screen_card_style: std::sync::Mutex::new(config.screen_card_style),
            signer: TokenSigner::new(secret),
            registry,
            state: state::LiveState::with_log_and_epoch(
                config.diagnostics.clone(),
                config.debug_epoch.clone(),
            ),
            shutdown: shutdown_rx,
            job_announcements: jobs::AnnounceLog::default(),
            device_requests: Default::default(),
            snapshot_seq: std::sync::atomic::AtomicU64::new(0),
            snapshot_write_gate: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ws_connections: Arc::new(tokio::sync::Semaphore::new(64)),
            http_requests: Arc::new(tokio::sync::Semaphore::new(64)),
            firmware_downloads: Arc::new(tokio::sync::Semaphore::new(2)),
            debug_gate: Arc::new(debug_api::DebugApiGate::new()),
            bench_windows: debug_api::BenchWindowStore::new(),
            bench_window_changed: tokio::sync::Notify::new(),
            timers: config.timers.clone(),
        });
        shared.state.event(
            EventRecord::from(format!(
                "内置语音服务已启动：设备连接端口 {ws_port}，OTA 端口 {http_port}"
            ))
            .source(DiagSource::Moss),
        );
        let ws_app = session::router(shared.clone());
        let http_limit = shared.http_requests.clone();
        let http_app = ota::router(shared.clone())
            .merge(vision::router(shared.clone()))
            .merge(firmware::router(shared.clone()))
            .merge(wake_assets::router(shared.clone()))
            .merge(notify_audio::router(shared.clone()))
            .merge(preview_push::router(shared.clone()))
            .layer(axum::middleware::from_fn(
                move |req: axum::extract::Request, next: axum::middleware::Next| {
                    let limit = http_limit.clone();
                    async move {
                        let Ok(_permit) = limit.try_acquire_owned() else {
                            return axum::response::IntoResponse::into_response((
                                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                                "并发请求过多，请稍后重试",
                            ));
                        };
                        next.run(req).await
                    }
                },
            ));
        let mut stop_ws = shutdown_tx.subscribe();
        let mut stop_http = shutdown_tx.subscribe();
        // 不用 block_on：调用方可能处在另一个 tokio 运行时的阻塞线程里（Tauri 命令），嵌套 block_on 会 panic
        let events = shared.clone();
        runtime.spawn(async move {
            match tokio::net::TcpListener::from_std(ws_listener) {
                Ok(listener) => {
                    let _ = axum::serve(
                        listener,
                        ws_app.into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .with_graceful_shutdown(async move {
                        let _ = stop_ws.wait_for(|stop| *stop).await;
                    })
                    .await;
                }
                Err(error) => events.state.event(
                    EventRecord::error(
                        DiagCategory::Network,
                        "设备连接端口启动失败，小智连不上 MOSS",
                    )
                    .hint("端口可能被别的程序占用：关掉占用的程序或在设置里换端口后重启内置服务")
                    .detail(error.to_string()),
                ),
            }
        });
        let events = shared.clone();
        runtime.spawn(async move {
            match tokio::net::TcpListener::from_std(http_listener) {
                Ok(listener) => {
                    let _ = axum::serve(
                        listener,
                        http_app.into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .with_graceful_shutdown(async move {
                        let _ = stop_http.wait_for(|stop| *stop).await;
                    })
                    .await;
                }
                Err(error) => events.state.event(
                    EventRecord::error(
                        DiagCategory::Network,
                        "OTA 端口启动失败，小智开机拿不到连接地址",
                    )
                    .hint("端口可能被别的程序占用：关掉占用的程序或在设置里换端口后重启内置服务")
                    .detail(error.to_string()),
                ),
            }
        });
        if let Some(error) = mqtt_error {
            shared.state.event(
                EventRecord::error(
                    DiagCategory::Network,
                    "常连模式没能启动，设备照旧用唤醒后连接",
                )
                .source(DiagSource::Moss)
                .hint("端口被占用或被系统拒绝：在设置里换常连端口后重启内置服务")
                .detail(&error),
            );
        }
        if let (Some((tcp, udp)), Some(ports)) = (mqtt_sockets, mqtt_ports) {
            shared.state.event(format!(
                "常连模式已开启：MQTT 端口 {}，语音 UDP 端口 {}；设备重启一次后改用常连",
                ports.port, ports.udp_port
            ));
            let events = shared.clone();
            let mqtt_shared = shared.clone();
            let stop_mqtt = shutdown_tx.subscribe();
            let stop_udp = shutdown_tx.subscribe();
            runtime.spawn(async move {
                match (
                    tokio::net::TcpListener::from_std(tcp),
                    tokio::net::UdpSocket::from_std(udp),
                ) {
                    (Ok(listener), Ok(udp)) => {
                        let hub = mqtt::udp::UdpHub::new(udp);
                        tokio::spawn(hub.clone().run(stop_udp));
                        mqtt::serve(mqtt_shared, listener, hub, stop_mqtt).await;
                    }
                    (Err(error), _) | (_, Err(error)) => events.state.event(
                        EventRecord::error(DiagCategory::Network, "常连模式端口启动失败")
                            .hint("在设置里换常连端口后重启内置服务")
                            .detail(error.to_string()),
                    ),
                }
            });
        }
        let timer_shared = shared.clone();
        let mut stop_timers = shutdown_tx.subscribe();
        runtime.spawn(async move {
            loop {
                for fired in timer_shared.timers.poll_due() {
                    dispatch_fired_timer_to(
                        &timer_shared.device_requests,
                        &timer_shared.state,
                        fired,
                    );
                }
                let next_due = timer_shared.timers.next_due();
                tokio::select! {
                    _ = stop_timers.wait_for(|stop| *stop) => break,
                    _ = timer_shared.timers.notified() => {}
                    _ = async {
                        match next_due {
                            Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
                            None => std::future::pending().await,
                        }
                    } => {}
                }
            }
        });
        let mdns = if config.bind.is_unspecified() {
            ota::start_mdns_responder(http_port, ws_port)
        } else {
            None
        };
        Ok(Self {
            runtime: Some(runtime),
            shutdown: shutdown_tx,
            shared,
            ws_port,
            http_port,
            mdns,
            debug_listener: std::sync::Mutex::new(None),
            debug_listener_live_port: Arc::new(std::sync::atomic::AtomicU16::new(0)),
            debug_listener_exit_hook: std::sync::Mutex::new(None),
        })
    }

    pub fn ws_port(&self) -> u16 {
        self.ws_port
    }

    pub fn http_port(&self) -> u16 {
        self.http_port
    }

    /// n71 常连模式实际监听的端口；没开或没开成为 `None`。
    pub fn mqtt_ports(&self) -> Option<MqttConfig> {
        self.shared.mqtt_ports
    }

    pub fn status(&self) -> ServerStatusView {
        ServerStatusView {
            running: self.runtime.is_some(),
            mode: self.shared.config.mode,
            ws_port: self.ws_port,
            http_port: self.http_port,
            mqtt_port: self.shared.mqtt_ports.map(|p| p.port),
            udp_port: self.shared.mqtt_ports.map(|p| p.udp_port),
            sessions: self.shared.state.sessions(),
            events: self.shared.state.events(),
            events_dropped: self.shared.state.event_drops(),
            timings: self.shared.state.timings(),
            latency_summary: self.shared.state.latency_summary(),
            debug_enabled: self.shared.state.debug_enabled(),
            debug_traces: self.shared.state.debug_traces(),
        }
    }

    /// 轻量查询当前是否有设备正处于活跃语音交互（正在说话拾音 `level > 0`、思考推理或语音播报）。
    /// 不拷贝事件日志与对话追踪记录，供后台预热线程低开销让出 CPU。
    pub fn has_busy_voice_session(&self) -> bool {
        if self.runtime.is_none() {
            return false;
        }
        self.shared.active_device_sessions().iter().any(|r| {
            r.state == "thinking"
                || r.state == "speaking"
                || (r.state == "listening" && r.level > 0)
        })
    }

    /// 向一台已连接的设备发起即时请求（刷新设备信息 / 重启设备）。
    ///
    /// 设备不在线、未声明设备端 MCP 或会话刚断开时同步返回错误；请求入队后异步发往设备，
    /// `self.get_device_status` 的结果经 [`DeviceRegistry::device_snapshot`] 写回。
    pub fn device_request(&self, device_id: &str, request: DeviceRequest) -> Result<(), String> {
        if self.runtime.is_none() {
            return Err("内置语音服务未运行".into());
        }
        self.shared.send_device_request(device_id, request)
    }

    /// 获取可脱离 `VoiceServer` 外层锁独立等待设备确认的命令句柄。
    pub fn commander(&self) -> Option<DeviceCommander> {
        let runtime = self.runtime.as_ref()?;
        Some(DeviceCommander {
            runtime: runtime.handle().clone(),
            shared: self.shared.clone(),
        })
    }

    /// 同步发送设备控制请求并等待设备侧应答确认；设备断电/无响应时返回离线错误并立即关闭残留会话。
    pub fn device_request_confirmed(
        &self,
        device_id: &str,
        request: DeviceRequest,
    ) -> Result<DeviceDelivery, String> {
        let Some(commander) = self.commander() else {
            return Err("内置语音服务未运行".into());
        };
        commander.request_confirmed(device_id, request)
    }

    /// 每台在线设备的当前活跃会话（避免重启残留的半开旧连接遮蔽新连接状态）。
    pub fn active_device_sessions(&self) -> Vec<SessionView> {
        self.shared.active_device_sessions()
    }

    /// 是否有设备正处于活跃交互轮次（用户正在开口说话 `user_speaking`、思考推理或播报中），
    /// 供重启护栏等待本轮自然播完再停服。与 [`Self::has_busy_voice_session`]（看 `level > 0` 让出后台预热 CPU）区分：
    /// 自动/实时拾音下的环境底噪不会置位 `user_speaking`，避免安静监听时每次重启空等满 15 秒。
    pub fn has_active_turn(&self) -> bool {
        if self.runtime.is_none() {
            return false;
        }
        self.shared.active_device_sessions().into_iter().any(|s| {
            matches!(s.state.as_str(), "thinking" | "speaking")
                || (s.state == "listening" && s.user_speaking)
        })
    }

    /// 热更新小智全量动态补字分片目录（运行期卸载旧目录字库并重下到新主目录后立即生效）。
    pub fn set_full_font_dir(&self, full_font_dir: Option<std::path::PathBuf>) {
        self.shared.glyph_fonts.set_full_dir(full_font_dir);
    }

    /// 向已启用设备端 MCP 但尚未完成 `tools/list` 的在线会话发起一次非阻塞工具清单同步。
    pub fn sync_device_tools(&self) {
        if self.runtime.is_none() {
            return;
        }
        for s in self.shared.active_device_sessions() {
            if s.device_mcp_enabled && !s.device_tools_ready {
                let _ = self.device_request(&s.device_id, DeviceRequest::SyncTools);
            }
        }
    }

    /// n61：暂存唤醒词资源包并让这台在线设备去下载（设备随后重启、自己写入资源分区）。
    ///
    /// 只在设备当前活跃会话上报了 user-only 工具 `self.assets.set_download_url` 时发送；
    /// 调用方（私密窗口）负责逐台明确确认。
    pub fn install_wake_assets(&self, device_id: &str, package: Vec<u8>) -> Result<(), String> {
        let supported = self.shared.active_session(device_id).is_some_and(|s| {
            s.device_tools
                .iter()
                .any(|t| t == "self.assets.set_download_url")
        });
        if !supported {
            return Err(format!(
                "设备 {device_id} 不在线，或固件不支持网络更新资源包（需要小智固件 2.0.2 以上、v2 分区表）"
            ));
        }
        let token = self.shared.assets_store.stage(device_id, package)?;
        self.device_request(device_id, DeviceRequest::InstallAssets { token })
    }

    /// n70 能刷全屏画风包的在线设备返回其屏幕宽高：彩屏（`self.screen.get_info` 没报单色）且报了分辨率。
    pub fn screen_pack_size(&self, device_id: &str) -> Option<(u32, u32)> {
        self.shared
            .active_session(device_id)
            .filter(|s| s.screen_monochrome != Some(true))
            .and_then(|s| s.screen_width.zip(s.screen_height))
    }

    /// n81 返回在线设备已知的屏幕与字体规格 `(preferred_font, screen_size, monochrome)`，供推送资源包选内置字库。
    pub fn device_font_context(
        &self,
        device_id: &str,
    ) -> (Option<(u32, u8)>, Option<(u32, u32)>, bool) {
        let Some(s) = self.shared.active_session(device_id) else {
            return (None, None, false);
        };
        (
            s.text_font_size.zip(s.text_font_bpp),
            s.screen_width.zip(s.screen_height),
            s.screen_monochrome == Some(true),
        )
    }

    /// 桌面端「摄像头」标签页向指定在线设备发起一次抓拍：签发 15 秒一次性票据并触发 `self.camera.take_photo`。
    pub fn request_camera_capture(&self, device_id: &str) -> Result<u64, String> {
        if self.runtime.is_none() {
            return Err("内置语音服务未运行".into());
        }
        if let Some(session) = self.shared.active_session(device_id)
            && !session.device_tools.is_empty()
            && !session
                .device_tools
                .iter()
                .any(|t| t == "self.camera.take_photo")
        {
            return Err("该小智设备固件未上报摄像头工具（self.camera.take_photo）".into());
        }
        let (ticket, seq) = self
            .shared
            .camera_preview
            .issue_ticket(device_id, unix_now())?;
        if let Err(err) = self.device_request(
            device_id,
            DeviceRequest::CapturePhoto {
                ticket: ticket.clone(),
            },
        ) {
            self.shared.camera_preview.revoke_ticket(device_id, &ticket);
            return Err(err);
        }
        Ok(seq)
    }

    /// 读取指定设备的最新摄像头内存帧与在线会话状态；`after_seq` 命中时只返回 `unchanged: true`，不重复拷贝图片字节。
    pub fn camera_frame_view(&self, device_id: &str, after_seq: Option<u64>) -> serde_json::Value {
        let session = self.shared.active_session(device_id);
        let online = session.is_some();
        let session_state = session.as_ref().map(|s| s.state.clone());
        let has_camera_tool = session.as_ref().and_then(|s| {
            if s.device_mcp_enabled && !s.device_tools_ready {
                None
            } else {
                Some(s.device_tools.iter().any(|t| t == "self.camera.take_photo"))
            }
        });
        let snap = self
            .shared
            .camera_preview
            .snapshot(device_id, after_seq, unix_now());
        serde_json::json!({
            "running": self.runtime.is_some(),
            "online": online,
            "session_state": session_state,
            "has_camera_tool": has_camera_tool,
            "unchanged": snap.unchanged,
            "pending": snap.pending,
            "last_error": snap.last_error,
            "error_seq": snap.error_seq,
            "frame_seq": snap.frame_seq,
            "frame": snap.frame,
        })
    }

    /// 清除指定设备的摄像头内存帧、待处理票据与最近错误（撤销设备或手动清空时调用）。
    pub fn clear_camera_frame(&self, device_id: &str) {
        self.shared.camera_preview.clear_device(device_id);
    }

    /// n235 读取主机摄像头（局域网 / 外置 USB）最近一次语音看图的纯内存展示帧；`after_seq` 命中时只返回 `unchanged: true`。
    pub fn host_camera_frame_view(
        &self,
        kind: host_camera::HostCameraKind,
        after_seq: Option<u64>,
    ) -> serde_json::Value {
        let snap = self.shared.camera_preview.host_snapshot(kind, after_seq);
        serde_json::json!({
            "running": self.runtime.is_some(),
            "kind": kind.as_str(),
            "unchanged": snap.unchanged,
            "frame_seq": snap.frame_seq,
            "frame": snap.frame,
        })
    }

    /// n235 清除指定主机摄像头（局域网 / 外置 USB）的纯内存展示帧。
    pub fn clear_host_camera_frame(&self, kind: host_camera::HostCameraKind) {
        self.shared.camera_preview.clear_host_frame(kind);
    }

    /// 移除设备时清理服务端内存中绑定该设备的摄像头缓存、待接进对话的照片与待下载唤醒词/画风包（n134）。
    pub fn clear_device_state(&self, device_id: &str) {
        self.shared.close_bench_window(
            device_id,
            BenchWindowCloseReason::DeviceRemoved,
            "设备已移除",
        );
        self.shared.camera_preview.clear_device(device_id);
        let _ = self.shared.vision_photos.take(device_id);
        self.shared.assets_store.clear_device(device_id);
    }

    /// 动态开关仅内存对话排障流（无需重启服务；关闭时立即清空内存缓冲）。
    pub fn set_debug_enabled(&self, enabled: bool) {
        self.shared.state.set_debug_enabled(enabled);
    }
    pub fn clear_debug_traces(&self) {
        self.shared.state.clear_debug_traces();
    }

    /// 热切换小智彩屏卡片画风（无需重启 WebSocket 服务，在线设备不断连立即生效）。
    pub fn set_screen_card_style(&self, style: ScreenCardStyle) {
        if let Ok(mut guard) = self.shared.screen_card_style.lock() {
            *guard = style;
        }
    }

    pub fn screen_card_style(&self) -> ScreenCardStyle {
        self.shared.card_style()
    }

    /// 将指定场景展示卡（按当前或指定画风：`MossHud` 太空舱 / `GoggleBot` 小机器人）投送到在线小智屏幕上试看。
    pub fn push_scene_card(
        &self,
        pose: BotPose,
        style_override: Option<ScreenCardStyle>,
        target_device: Option<&str>,
    ) -> Result<usize, String> {
        if self.runtime.is_none() {
            return Err("内置语音服务未运行".into());
        }
        let active_style = style_override.unwrap_or_else(|| self.shared.card_style());
        let summary = match active_style {
            ScreenCardStyle::MossHud => format!("MOSS太空舱 · {}", pose.moss_hud_label_zh()),
            ScreenCardStyle::GoggleBot => format!("小MOSS护目镜机器人 · {}", pose.label_zh()),
        };
        let sessions = self.shared.active_device_sessions();
        // n70 已刷全屏画风包的设备直接切全屏场景；没刷的照旧推半屏试看卡
        let request_for = |device_id: &str| -> Result<DeviceRequest, String> {
            let active = sessions.iter().find(|s| s.device_id == device_id);
            if active.is_some_and(|s| s.screen_pack) {
                return Ok(DeviceRequest::ShowScene {
                    scene: pose,
                    style: active_style,
                });
            }
            let screen_size = active.and_then(|s| s.screen_width.zip(s.screen_height));
            let (cw, ch) = preview_push::optimal_canvas_for_screen(screen_size);
            let png = preview_push::make_scene_showcase_png(pose, active_style, 1, cw, ch)?;
            Ok(DeviceRequest::PreviewScreen {
                token: Some(self.shared.preview_store.stage_prebuilt_png(png)?),
                summary: summary.clone(),
            })
        };
        if let Some(device_id) = target_device {
            self.device_request(device_id, request_for(device_id)?)?;
            return Ok(1);
        }
        let mut pushed = 0usize;
        for device_id in sessions.iter().map(|s| s.device_id.clone()) {
            if self
                .device_request(&device_id, request_for(&device_id)?)
                .is_ok()
            {
                pushed += 1;
            }
        }
        Ok(pushed)
    }

    /// 带底部 5×7 ASCII 尺寸/功率标尺的自适应预览推送入口。
    pub fn push_preview_adaptive_with_ruler(
        &self,
        source_bytes: Option<&[u8]>,
        summary: &str,
        ruler_ascii: Option<&str>,
        target_device: Option<&str>,
    ) -> Result<usize, String> {
        if self.runtime.is_none() {
            return Err("内置语音服务未运行".into());
        }
        let clean_summary: String = summary
            .replace(['\r', '\n'], " ")
            .trim()
            .chars()
            .take(96)
            .collect();
        let mut staged_by_canvas: std::collections::HashMap<(u32, u32), String> =
            std::collections::HashMap::new();
        let mut stage_for_device = |device_id: &str| -> Result<Option<String>, String> {
            let Some(bytes) = source_bytes.filter(|b| !b.is_empty()) else {
                return Ok(None);
            };
            let screen_size = self
                .shared
                .active_session(device_id)
                .and_then(|s| s.screen_width.zip(s.screen_height));
            let (cw, ch) = preview_push::optimal_canvas_for_screen(screen_size);
            if let Some(tok) = staged_by_canvas.get(&(cw, ch)) {
                return Ok(Some(tok.clone()));
            }
            let tok = self.shared.preview_store.stage_thumbnail_for_style(
                bytes,
                cw,
                ch,
                ruler_ascii,
                self.shared.card_style(),
            )?;
            staged_by_canvas.insert((cw, ch), tok.clone());
            Ok(Some(tok))
        };

        if let Some(device_id) = target_device {
            let token = stage_for_device(device_id)?;
            self.device_request(
                device_id,
                DeviceRequest::PreviewScreen {
                    token,
                    summary: clean_summary,
                },
            )?;
            return Ok(1);
        }
        let online_devices: Vec<String> = self
            .shared
            .active_device_sessions()
            .into_iter()
            .map(|s| s.device_id)
            .collect();
        let mut pushed = 0usize;
        for device_id in online_devices {
            let token = stage_for_device(&device_id)?;
            if self
                .device_request(
                    &device_id,
                    DeviceRequest::PreviewScreen {
                        token,
                        summary: clean_summary.clone(),
                    },
                )
                .is_ok()
            {
                pushed += 1;
            }
        }
        Ok(pushed)
    }

    /// 后台异步预热高频固定话术与慢工具过渡垫音缓存（不阻塞启动，服务关闭时自动中止；`gpt_sovits` 单卡克隆跳过预合成）。
    pub fn prewarm_speech_cache(&self) {
        let (Some(runtime), Some(conversation)) = (
            self.runtime.as_ref(),
            self.shared.config.conversation.clone(),
        ) else {
            return;
        };
        if !conversation.supports_startup_prewarm() {
            return;
        }
        let mut stop = self.shutdown.subscribe();
        runtime.spawn(async move {
            tokio::select! {
                _ = conversation.prewarm_cache() => {}
                _ = stop.wait_for(|stopped| *stopped) => {}
            }
        });
    }

    /// 清空固定话术缓存，并可选在后台按新音色重新预热（n131 本地克隆音色热更换时调用）。
    pub fn invalidate_speech_cache(&self, rewarm: bool) {
        if let Some(conversation) = self.shared.config.conversation.as_ref() {
            conversation.invalidate_speech_cache();
        }
        if rewarm {
            self.prewarm_speech_cache();
        }
    }

    /// 当前运行模式（`Echo` 或 `Chat`）。
    pub fn mode(&self) -> ServerMode {
        self.shared.config.mode
    }

    /// 读取当前对话链路的 TTS 快照（非对话模式返回 `None`）。
    pub fn snapshot_tts(&self) -> Option<Arc<TtsBundle>> {
        self.shared
            .config
            .conversation
            .as_ref()
            .map(|c| c.snapshot_tts())
    }

    /// 读取当前对话链路的识别 / 大模型 / Jev 快照（非对话模式返回 `None`）。
    pub fn snapshot_pipeline(&self) -> Option<Arc<PipelineBundle>> {
        self.shared
            .config
            .conversation
            .as_ref()
            .map(|c| c.snapshot_pipeline())
    }

    /// 返回当前对话链路实时生效的模型诊断标签（含热替换结果；非对话模式返回 `None`）。
    pub fn model_labels(&self) -> Option<Vec<String>> {
        if self.shared.config.mode != ServerMode::Chat {
            return None;
        }
        self.shared
            .config
            .conversation
            .as_ref()
            .map(|c| c.model_labels())
    }

    /// n229 P1 热替换 TTS 链路：在途轮次继续沿用开场快照，下一轮自动切到新音色并重新预热缓存；
    /// 返回旧快照的 `Weak` 供宿主在在途轮次释放后回收旧本地合成进程。
    pub fn replace_tts(
        &self,
        bundle: TtsBundle,
        rewarm: bool,
    ) -> Option<std::sync::Weak<TtsBundle>> {
        if self.runtime.is_none() || self.shared.config.mode != ServerMode::Chat {
            return None;
        }
        let conversation = self.shared.config.conversation.as_ref()?;
        let old = conversation.replace_tts(bundle);
        if rewarm {
            self.prewarm_speech_cache();
        }
        Some(old)
    }

    /// Phase 4 / A11：推进视觉单调最小代次，原子清空全部暂存照片、声纹个人历史图片并递增 `strip_images_epoch` 通知活跃会话。
    pub fn invalidate_vision_generation(&self, next_min_generation: u64) {
        self.shared
            .vision_photos
            .invalidate_generation(next_min_generation);
        self.shared
            .strip_images_epoch
            .fetch_add(1, std::sync::atomic::Ordering::Release);
        if let Some(conversation) = self.shared.config.conversation.as_ref()
            && let Some(personal) = &conversation.personal_context
        {
            personal.strip_all_images();
        }
    }

    /// 访问运行中服务的暂存视觉照片容器（仅内存，供宿主与端到端 A11 校验读写）。
    pub fn vision_photos(&self) -> Arc<vision::VisionPhotos> {
        self.shared.vision_photos.clone()
    }

    /// 获取当前对话服务句柄（处于对话模式时返回 `Some`）。
    pub fn conversation(&self) -> Option<Arc<Conversation>> {
        self.shared.config.conversation.clone()
    }

    /// n229 P1 热替换识别 / 大模型 / Jev 链路：在途轮次继续沿用开场快照，下一轮自动切到新配置。
    pub fn replace_pipeline(&self, bundle: PipelineBundle) -> bool {
        self.replace_pipeline_with_vision_reset(bundle, true)
    }

    /// 按需热替换识别 / 大模型 / Jev 链路：仅当大模型变化时清空暂存照片与个人历史图片，
    /// 避免仅改 ASR / Jev 或无关槽位时误清上下文照片。
    pub fn replace_pipeline_with_vision_reset(
        &self,
        bundle: PipelineBundle,
        clear_vision_photos: bool,
    ) -> bool {
        if self.runtime.is_none() || self.shared.config.mode != ServerMode::Chat {
            return false;
        }
        let Some(conversation) = self.shared.config.conversation.as_ref() else {
            return false;
        };
        conversation.replace_pipeline(bundle);
        if clear_vision_photos {
            self.shared.vision_photos.clear_all();
            self.shared
                .strip_images_epoch
                .fetch_add(1, std::sync::atomic::Ordering::Release);
            if let Some(personal) = &conversation.personal_context {
                personal.strip_all_images();
            }
        }
        true
    }

    /// n162 / n177 / n178 热更新等待提示方式（`tone` 轻提示音 / `voice` 说一句“我想想” / `off` 不提示；立即生效，无需重启服务）。
    pub fn set_wait_cue_style(&self, style: WaitCueStyle) {
        if let Some(conversation) = self.shared.config.conversation.as_ref() {
            conversation.set_wait_cue_style(style);
        }
    }

    /// 兼容布尔入口：`false` 设为 `WaitCueStyle::Off`，`true` 若当前为 `Off` 则恢复默认 `WaitCueStyle::Tone`（立即生效，无需重启服务）。
    pub fn set_wait_cue_enabled(&self, enabled: bool) {
        if let Some(conversation) = self.shared.config.conversation.as_ref() {
            conversation.set_wait_cue_enabled(enabled);
        }
    }

    /// VA1 同步向指定在线设备注入一段文字（供桌面 UI 与测试调用；不阻塞或死锁 Tokio 运行时线程）。
    pub fn inject_text(
        &self,
        device_id: &str,
        text: &str,
        simulated: bool,
    ) -> Result<InjectTurnAck, InjectTurnError> {
        let Some(runtime) = self.runtime.as_ref() else {
            return Err(InjectTurnError::conflict(
                "voice_builtin_stopped",
                "内置语音服务未运行",
            ));
        };
        let shared = self.shared.clone();
        let dev = device_id.to_owned();
        let txt = text.to_owned();
        let handle = runtime.handle().clone();
        if tokio::runtime::Handle::try_current().is_ok() {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            handle.spawn(async move {
                let res = shared.inject_text_async(&dev, txt, simulated).await;
                let _ = tx.send(res);
            });
            rx.recv().unwrap_or_else(|_| {
                Err(InjectTurnError::conflict(
                    "inject_aborted",
                    "文字注入任务已中止",
                ))
            })
        } else {
            handle.block_on(async move { shared.inject_text_async(&dev, txt, simulated).await })
        }
    }

    /// VA3 查询某一轮的完整联调明细。
    pub fn turn_detail(&self, turn_id: &str) -> Option<TurnDetail> {
        self.shared.state.turn_detail(turn_id)
    }

    /// VC3 按设备查询最近的联调明细（新到旧）。
    pub fn turn_details_for_device(&self, device_id: &str, limit: usize) -> Vec<TurnDetail> {
        self.shared.state.turn_details_for_device(device_id, limit)
    }

    /// VC1 打开指定设备的测试时间窗。
    pub fn open_bench_window(
        &self,
        device_id: &str,
        max_minutes: u32,
    ) -> Result<BenchWindowView, InjectTurnError> {
        self.shared.open_bench_window(device_id, max_minutes)
    }

    /// VC1 立即关闭指定设备的测试时间窗（桌面“立即结束测试”按钮或脚本调用）。
    pub fn close_bench_window(
        &self,
        device_id: &str,
        kind: BenchWindowCloseReason,
        reason: &str,
    ) -> bool {
        self.shared.close_bench_window(device_id, kind, reason)
    }

    /// VC1 当前全部处于打开状态的测试时间窗。
    pub fn bench_windows(&self) -> Vec<BenchWindowView> {
        self.shared.sync_bench_windows();
        self.shared.bench_windows.list_active()
    }

    /// VC1 / n146 指定设备最近一次关闭测试时间窗的只读记录。
    pub fn bench_window_last_closed(&self, device_id: &str) -> Option<BenchWindowCloseRecord> {
        self.shared.sync_bench_windows();
        self.shared.bench_windows.last_closed_for(device_id)
    }

    /// VA2 #4 热启动或更新本机 `127.0.0.1` 调试 HTTP 入口（不断开已连接小智会话）；返回实际监听端口。
    pub fn enable_debug_api(
        &self,
        preferred_port: u16,
        token: String,
        issued_at: u64,
        expires_at: u64,
        on_expired: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<u16, String> {
        let Some(runtime) = self.runtime.as_ref() else {
            return Err("内置语音服务未运行".into());
        };
        let shared_for_expiry = self.shared.clone();
        let wrapped_expired: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            shared_for_expiry
                .close_all_bench_windows(BenchWindowCloseReason::TokenExpired, "调试令牌已失效");
            if let Some(cb) = on_expired.as_ref() {
                cb();
            }
        });
        self.shared.debug_gate.set_on_expired(Some(wrapped_expired));
        self.shared.debug_gate.enable(token, issued_at, expires_at);
        // 桌面主窗口重新开启调试开关视为用户重新授权：清除此前“立即结束测试”遗留的开窗拦截
        self.shared.bench_windows.clear_user_stopped();
        self.shared.bench_window_changed.notify_waiters();
        let mut slot = self
            .debug_listener
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((port, _)) = slot.as_ref() {
            return Ok(*port);
        }
        let (std_listener, actual_port) = debug_api::bind_loopback_listener(preferred_port)?;
        let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        let mut server_stop = self.shutdown.subscribe();
        let app = debug_api::router(debug_api::DebugApiState {
            shared: self.shared.clone(),
            gate: self.shared.debug_gate.clone(),
            trace_control: self.shared.config.debug_process_trace.clone(),
            tts_bench: self.shared.config.debug_tts_bench.clone(),
            active_laser_job: self.shared.config.active_laser_job.clone(),
            wake_word_for_device: self.shared.config.wake_word_for_device.clone(),
        });
        let events = self.shared.clone();
        let live_port_flag = self.debug_listener_live_port.clone();
        let exit_hook = self
            .debug_listener_exit_hook
            .lock()
            .ok()
            .and_then(|g| g.clone());
        live_port_flag.store(actual_port, std::sync::atomic::Ordering::SeqCst);
        runtime.spawn(async move {
            struct ClearPortOnDrop {
                flag: Arc<std::sync::atomic::AtomicU16>,
                port: u16,
                on_exit: Option<Arc<dyn Fn() + Send + Sync>>,
            }
            impl Drop for ClearPortOnDrop {
                fn drop(&mut self) {
                    if self
                        .flag
                        .compare_exchange(
                            self.port,
                            0,
                            std::sync::atomic::Ordering::SeqCst,
                            std::sync::atomic::Ordering::SeqCst,
                        )
                        .is_ok()
                        && let Some(cb) = self.on_exit.take()
                    {
                        cb();
                    }
                }
            }
            let _guard = ClearPortOnDrop {
                flag: live_port_flag,
                port: actual_port,
                on_exit: exit_hook,
            };
            match tokio::net::TcpListener::from_std(std_listener) {
                Ok(listener) => {
                    let _ = axum::serve(
                        listener,
                        app.into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .with_graceful_shutdown(async move {
                        tokio::select! {
                            _ = stop_rx.wait_for(|stop| *stop) => {}
                            _ = server_stop.wait_for(|stop| *stop) => {}
                        }
                    })
                    .await;
                }
                Err(error) => events.state.event(
                    EventRecord::error(DiagCategory::Network, "本机调试入口启动失败")
                        .source(DiagSource::Moss)
                        .detail(error.to_string()),
                ),
            }
        });
        *slot = Some((actual_port, stop_tx));
        self.shared.state.event(
            EventRecord::info(
                DiagCategory::Config,
                format!("本机 AI 调试注入入口已开启（仅监听 127.0.0.1:{actual_port}）"),
            )
            .source(DiagSource::Moss),
        );
        Ok(actual_port)
    }

    /// 注册调试入口监听器真正退出释放套接字后的回调，供上层同步自环端口拦截集合（I1）。
    pub fn set_debug_listener_exit_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        if let Ok(mut guard) = self.debug_listener_exit_hook.lock() {
            *guard = hook;
        }
    }

    /// VA2 #4 立即作废令牌、关闭全部测试时间窗并关闭本机调试入口（不断开已连接小智会话）。
    pub fn disable_debug_api(&self) {
        self.shared.debug_gate.disable();
        self.shared
            .close_all_bench_windows(BenchWindowCloseReason::DebugDisabled, "调试开关已关闭");
        if let Some(bench) = self.shared.config.debug_tts_bench.as_ref() {
            bench.reset_workers();
        }
        if let Ok(mut slot) = self.debug_listener.lock()
            && let Some((_, stop_tx)) = slot.take()
        {
            let _ = stop_tx.send(true);
        }
    }

    /// 本机调试入口当前监听的回环端口；未开启或未运行时为 `None`。
    pub fn debug_api_port(&self) -> Option<u16> {
        self.shared.sync_bench_windows();
        if !self.shared.debug_gate.snapshot().enabled {
            return None;
        }
        self.bound_debug_api_port()
    }

    /// 本机调试入口实际仍处于监听状态的 OS 回环端口（忽略鉴权过期标志，仅在监听器任务真正退出释放套接字后变为 `None`），
    /// 供自环 SSRF 拦截集合持续覆盖至监听器完全退出（I1）。
    pub fn bound_debug_api_port(&self) -> Option<u16> {
        if let Ok(slot) = self.debug_listener.lock()
            && let Some((port, _)) = slot.as_ref()
        {
            return Some(*port);
        }
        let live = self
            .debug_listener_live_port
            .load(std::sync::atomic::Ordering::SeqCst);
        (live > 0).then_some(live)
    }

    /// 通知所有会话结束并关闭运行时（最多等 2 秒）。
    pub fn stop(mut self) {
        self.shutdown_now();
    }

    fn shutdown_now(&mut self) {
        self.disable_debug_api();
        self.shared.camera_preview.clear_all();
        for pending in self.shared.timers.drain_all() {
            let speech = if pending.content.is_empty() {
                "提醒：计时时间到了。".to_owned()
            } else {
                format!("提醒：{}", pending.content)
            };
            let rem = timer::format_timer_duration_zh(pending.remaining_seconds);
            self.shared.state.event_in_flow(
                EventRecord::warn(
                    DiagCategory::Device,
                    format!(
                        "内置语音服务已停止，未到期计时提醒已丢失（设备 {}，剩余约 {rem}）：{speech}",
                        pending.device_id
                    ),
                )
                .app_log_text(format!(
                    "内置语音服务已停止，未到期计时提醒已丢失（设备 {}，剩余约 {rem}）",
                    pending.device_id
                ))
                .source(DiagSource::Xiaozhi),
                session::device_flow(&pending.device_id),
            );
        }
        if let Some(daemon) = self.mdns.take() {
            let _ = daemon.shutdown();
        }
        let _ = self.shutdown.send(true);
        if let Some(runtime) = self.runtime.take() {
            // 调用方可能处在别的 tokio 运行时的异步任务里（如应用内更新收尾），在那里直接
            // shutdown_timeout 会 panic；换到普通线程关闭并等待，仍最多 2 秒（2026-11-08）。
            let _ = std::thread::Builder::new()
                .name("moss-voice-stop".into())
                .spawn(move || runtime.shutdown_timeout(Duration::from_secs(2)))
                .map(|handle| handle.join());
        }
    }
}

impl Drop for VoiceServer {
    fn drop(&mut self) {
        self.shutdown_now();
    }
}

#[cfg(test)]
mod tests;
