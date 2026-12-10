use base64::Engine;
use sha1::Digest;
#[cfg(test)]
use sha2::Sha256;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;

/// 复用工作区 `ring`（支持 Apple Silicon ARMv8 / x86 SHA-NI 硬件汇编加速）计算标准 SHA-256 十六进制摘要。
#[inline]
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

/// 流式计算物理文件 SHA-256 十六进制摘要（64 KiB 分块 + 硬件指令，避免大文件整包读入内存）。
pub(crate) fn sha256_file_hex(path: &std::path::Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0_u8; 65536];
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        ctx.update(&buf[..n]);
    }
    Ok(hex::encode(ctx.finish().as_ref()))
}

pub mod agent_runs;
pub mod approval;
pub mod external_tools;
mod feedback;
mod voice_authority;

mod access;
mod auth;
mod connection;
mod draw_state;
mod engrave_route;
mod events;
mod files;
mod generation;
mod guardian;
mod http;
mod jobs;
mod machine_profiles;
mod material_lab;
mod material_lab_patterns;
mod materials;
mod process_trace;
mod registration;
mod resume;
mod routes;
mod safe_action;
mod send;
mod server;
mod service;
mod settings;
mod sketch;
mod time_calibration;
mod twin_bundle_cache;
mod update;
mod workflow;

pub use access::*;
pub use auth::*;
pub use connection::*;
pub use events::*;
pub use files::*;
use generation::*;
pub use http::*;
pub use jobs::*;
use materials::*;
use resume::*;
use safe_action::*;
use send::*;
#[cfg(test)]
use server::*;
use settings::*;
pub use update::*;
pub use workflow::record_transition_guard;
use workflow::*;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(rust_embed::RustEmbed)]
#[folder = "../../frontend/dist/"]
pub struct FrontendFixture;

/// 移动端窗口直接加载 Tauri 资源协议内嵌包且不对外提供局域网 Web 页面，跳过重复内嵌 `frontend/dist`。
#[cfg(any(target_os = "android", target_os = "ios"))]
pub struct FrontendFixture;

#[cfg(any(target_os = "android", target_os = "ios"))]
impl FrontendFixture {
    pub fn get(_file_path: &str) -> Option<rust_embed::EmbeddedFile> {
        None
    }
}

pub struct ApiService {
    settings: laser_runtime::LaserSettings,
    materials: laser_contracts::MaterialLibrary,
    upload_root: Option<std::path::PathBuf>,
    preview_roots: Vec<std::path::PathBuf>,
    auth: Option<std::sync::Arc<AuthManager>>,
    workflows:
        std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>>,
    /// 无 SQLite 时的标定矩阵内存表（与 workflows 同构，按 calibration_id 键控）。
    calibrations:
        std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>>,
    store: Option<std::sync::Arc<dyn laser_runtime::RuntimeStore + Send + Sync>>,
    runtime_db: Option<std::sync::Arc<std::sync::Mutex<laser_runtime::RuntimeDb>>>,
    read_db: Option<std::sync::Arc<std::sync::Mutex<laser_runtime::RuntimeDb>>>,
    generated_root: Option<std::path::PathBuf>,
    actual_port: std::sync::Arc<std::sync::atomic::AtomicU16>,
    runtime_path: Option<std::path::PathBuf>,
    /// 完整过程记录（`settings.json` 的 `process_trace_enabled`，默认开（n213）；n105 / r55）：激光生成与语音共用一份。
    process_trace: Option<laser_runtime::ProcessTrace>,
    active_jobs: ActiveJobs,
    /// 已结束但物理停机未获确认的任务：保留原设备实时通道供 0x18 重试，绝不猜测其他目标。
    uncertain_jobs: UncertainJobs,
    /// 跨后续走边框 / 非气泵作业持续保留的“请手动关闭气泵”提醒表，直至操作者显式确认。
    manual_air_off_alerts: ManualAirOffAlerts,
    launching_workflows: LaunchReservations,
    target_open_locks: TargetOpenLocks,
    target_estop_epochs: TargetEstopEpochs,
    short_io_targets: ShortIoTargets,
    material_write_lock: std::sync::Mutex<()>,
    feedback_adoption: std::sync::Mutex<()>,
    draw_state_lock: std::sync::Mutex<()>,
    draw_state_memory: std::sync::Mutex<draw_state::DrawStateRecord>,
    transport_factory: TransportFactory,
    has_custom_transport_factory: bool,
    #[cfg(test)]
    use_factory_in_probe: bool,
    /// `MOSS_ALLOWED_ORIGINS` 额外允许的浏览器来源（精确匹配，已拒绝 `*`）。
    extra_allowed_origins: Vec<String>,
    /// 系统串口枚举：默认查询本机真实串口；测试注入固定列表，避免结果随插拔的设备变化。
    serial_port_lister: SerialPortLister,
    controller_candidates: ControllerCandidateFinder,
    /// 激光侧诊断事件出口（桌面端接到语音中心“记录与诊断”）
    event_sink: SharedLaserEventSink,
    /// 局域网扫描时等每台设备回应的时限（默认 1.5 秒；收齐回应即返回）
    discovery_reply_timeout: std::time::Duration,
    /// 局域网设备扫描单飞闸门：同一时刻只允许一趟扫描，防止并发触发大量探测线程耗尽系统资源。
    discovery_in_flight: std::sync::atomic::AtomicBool,
    /// 严格模式（`MOSS_FUSION_STRICT`，技术书 §6.2）：开启后 R3 动作需要桌面会话或审批授权。
    /// 语音中心的严格模式开关可在运行中改变（n27），因此用原子量。
    strict_mode: std::sync::atomic::AtomicBool,
    /// 桌面审批服务（有本地数据库时可用）。
    approvals: Option<std::sync::Arc<approval::ApprovalService>>,
    /// 桌面会话（`X-Moss-Desktop-Session`，技术书 §5.3）：只有桌面壳调用 `enable_desktop_session` 后才存在。
    desktop_session: std::sync::OnceLock<String>,
    agent_runs: std::sync::OnceLock<std::sync::Arc<dyn agent_runs::AgentRuns>>,
    external_tools: std::sync::OnceLock<std::sync::Arc<dyn external_tools::ExternalTools>>,
    /// 用户关闭的工具（`settings.json` 的 `mcp_disabled_tools`，NV8）：接入点与内置语音都不列出、不可调用。
    disabled_tools: std::sync::RwLock<std::collections::BTreeSet<String>>,
    /// n73 工作台最近一次握手成功的连接（`settings.json` 的 `laser_verified_connection`）：
    /// 语音与接入点调用激光工具时没给串口号 / IP，就用它（2026-11-08 用户决定）。
    verified_connection: std::sync::RwLock<Option<serde_json::Value>>,
    /// r78 按连接目标保存的“跟机器走”后端档案（手填行程、手填运动参数、扫描偏移校准；最多 16 个目标）。
    machine_profiles: std::sync::RwLock<machine_profiles::MachineProfileStore>,
    /// r78 全局走边框形状（`None` 表示尚未显式保存、默认 `box`；显式设置后为 `Some(Box | Hull)`）。
    framing_shape: std::sync::RwLock<Option<machine_profiles::FramingShape>>,
    voice_sessions: voice_authority::VoiceSessions,
    /// 宿主关停门禁：关停清点前置位，拒绝所有新启动的连接、发码与设备操作（急停现有在途/待确认通道除外）。
    shutdown_requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// MCP 与内置语音遥测实例：默认共享进程全局单例，测试或独立宿主可注入隔离实例避免并行串味。
    mcp_telemetry: std::sync::Arc<laser_contracts::McpTelemetry>,
    voice_telemetry: std::sync::Arc<laser_contracts::VoiceTelemetry>,
    /// LB2 真机空跑模式运行时状态（默认关闭，开启后 60 分钟自动到期，底盘传输出口强制不出光与限速）。
    dry_run: std::sync::Arc<laser_device::DryRunState>,
    /// 当前进程内工作台最近一次 `/api/connection/check` 是否握手连通（默认 false，重启清零；用于门禁开启真机空跑）。
    laser_connected: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// 与 `laser_connected` 对应的已连通目标快照（工作台切换目标、主动断开或检测到拔线/掉线时清掉旧连通态）。
    laser_connected_target:
        std::sync::Arc<std::sync::RwLock<Option<service::ConnectedTargetState>>>,
    /// 后台巡检检出物理拔线或网络掉线时记录的最近一次被动断连通知（重新连上、手动断开或切目标时清空）。
    last_laser_disconnect: std::sync::RwLock<Option<service::LaserDisconnectNotice>>,
    /// 工作台点“连接设备”后保持不挂断的持久传输通道（多设备同连单台激光机时借出执行本地动作，空闲时由守护线程发单字节 `?` 同步状态）。
    persistent_session: service::PersistentSessionSlot,
    /// 最近一次从激光控制器读回的实时状态报告（供 `/api/system/info` 多端同步展示与防撞机门禁使用）。
    live_machine_status: service::LiveMachineStatusSlot,
    /// 过程记录目录低磁盘空间缓存（由 `moss-bg-guardian` 低频刷新，避免高频 `/api/system/info` 每次查盘）。
    low_disk_cached: std::sync::atomic::AtomicBool,
    /// 数字孪生二进制刀路包（`MTPB` v1）有界 32 MiB 内存 LRU 缓存。
    twin_bundle_cache: twin_bundle_cache::TwinBundleCache,
    /// `settings.json` 元数据校验缓存，避免高频 `/api/system/info` 反复读盘与 JSON 反序列化。
    runtime_settings_cache: std::sync::RwLock<Option<settings::CachedRuntimeSettings>>,
    /// 数字孪生流式 SSE（`/v1/events?stream=1`）唤醒器与独立并发流计数（与 HTTP 紧急停机槽隔离）。
    twin_event_wake: std::sync::Arc<guardian::GuardianWake>,
    active_sse_streams: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    guardian_wake: std::sync::Arc<guardian::GuardianWake>,
    guardian_started: std::sync::atomic::AtomicBool,
    guardian_config: guardian::GuardianConfig,
    #[cfg(test)]
    pub(crate) jev_endpoint_override: Option<String>,
}

impl Drop for ApiService {
    fn drop(&mut self) {
        self.guardian_wake.notify();
        self.twin_event_wake.notify();
    }
}

fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn unix_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
