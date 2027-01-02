use base64::Engine;
use sha1::Digest;
#[cfg(test)]
use sha2::Sha256;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;

/// 复用工作区 `ring`（支持 Apple Silicon ARMv8 / x86 SHA-NI 硬件汇编加速）计算标准 SHA-256 原始 32 字节摘要。
#[inline]
pub(crate) fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = [0_u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

/// 复用工作区 `ring`（支持 Apple Silicon ARMv8 / x86 SHA-NI 硬件汇编加速）计算标准 SHA-256 十六进制摘要。
#[inline]
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(sha256_bytes(bytes))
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
mod ai_providers;
mod ai_tasks;
mod auth;
mod bench_run;
pub(crate) mod camera;
mod connection;
mod draw_ai;
mod draw_ai_cloud;
mod draw_state;
mod engrave_route;
mod estop;
mod events;
mod files;
mod gcode_materializer;
mod generation;
mod guardian;
mod http;
mod jobs;
mod link_capacity;
mod machine_profiles;
mod machine_registry;
mod material_lab;
mod material_lab_patterns;
mod materials;
mod process_trace;
mod raster_dag_cache;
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
pub use ai_providers::{TrustedSlotTestError, TrustedSlotTestReject, TrustedSlotTestReport};
pub use auth::*;
pub use camera::{VoiceCameraError, VoiceCameraFrame, VoiceCameraMjpegStatus};
pub use connection::*;
use estop::*;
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
    stop_writer: Option<StopWriter>,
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
    #[cfg(test)]
    fail_next_send_spawn: std::sync::atomic::AtomicBool,
    pending_restores: std::sync::Mutex<HashMap<String, SavedSendingRecord>>,
    launch_generation: String,
    launching_workflows: LaunchReservations,
    /// 启动编号状态变更条件变量（与 `launching_workflows` 互斥锁配对，供并发 `void` 在 `Connecting` 阶段等待原子落定）。
    launch_cv: std::sync::Arc<std::sync::Condvar>,
    target_open_locks: TargetOpenLocks,
    target_estop_epochs: TargetEstopEpochs,
    bench_runs: bench_run::BenchRuns,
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
    /// 用户最近一次主动断开的时刻，重新连上后清空：在它之前打开的页面，急停不按启动地址去连。
    user_disconnected_at: std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    /// 工作台点“连接设备”后保持不挂断的持久传输通道（多设备同连单台激光机时借出执行本地动作，空闲时由守护线程发单字节 `?` 同步状态）。
    persistent_session: service::PersistentSessionSlot,
    /// 最近一次从激光控制器读回的实时状态报告（供 `/api/system/info` 多端同步展示与防撞机门禁使用）。
    live_machine_status: service::LiveMachineStatusSlot,
    /// 过程记录目录低磁盘空间缓存（由 `moss-bg-guardian` 低频刷新，避免高频 `/api/system/info` 每次查盘）。
    low_disk_cached: std::sync::atomic::AtomicBool,
    /// 数字孪生二进制刀路包（`MTPB` v1）有界 32 MiB 内存 LRU 缓存。
    twin_bundle_cache: std::sync::Arc<twin_bundle_cache::TwinBundleCache>,
    /// 光栅图片三级内容寻址 DAG 内存 LRU 缓存（224 MiB 严格字节预算）。
    raster_dag_cache: raster_dag_cache::RasterDagCache,
    /// 可选后台 `.gcode` 延迟物化引擎（仅 `defer_gcode=true` 显式 opt-in 启用，默认同步落盘）。
    gcode_materializer: gcode_materializer::GcodeMaterializer,
    /// `settings.json` 元数据校验缓存，避免高频 `/api/system/info` 反复读盘与 JSON 反序列化。
    runtime_settings_cache: std::sync::RwLock<Option<settings::CachedRuntimeSettings>>,
    /// 材料库 `Arc` 版本缓存（按 SQLite/文件单调写代数即时失效，热路径零磁盘与 SQLite I/O）。
    material_library_cache: std::sync::RwLock<Option<materials::CachedMaterialLibrary>>,
    /// 数字孪生流式 SSE（`/v1/events?stream=1`）唤醒器与独立并发流计数（与 HTTP 紧急停机槽隔离）。
    twin_event_wake: std::sync::Arc<guardian::GuardianWake>,
    active_sse_streams: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    guardian_wake: std::sync::Arc<guardian::GuardianWake>,
    guardian_started: std::sync::atomic::AtomicBool,
    guardian_config: guardian::GuardianConfig,
    /// 慢 AI 独立异步运行时（惰性初始化 2 线程 Tokio 运行时，用于 `tokio::select!` 可中断取消与 TCP 断连感知）。
    ai_runtime: std::sync::OnceLock<tokio::runtime::Runtime>,
    /// 慢 AI 分类型非阻塞有界并发许可池（满额立即拒，零排队；仅任务真正 `Drop` 退出时释放）。
    ai_image_permits: std::sync::Arc<ai_tasks::SlowPermitPool>,
    ai_text_permits: std::sync::Arc<ai_tasks::SlowPermitPool>,
    ai_probe_permits: std::sync::Arc<ai_tasks::SlowPermitPool>,
    /// 公开模型目录同步进程内单飞防重入锁（HTTP 手动同步与 24 小时后台自动同步共用）。
    model_catalog_sync_permits: std::sync::Arc<ai_tasks::SlowPermitPool>,
    /// 24 小时后台自动同步幂等启动标记与停机唤醒器。
    model_catalog_auto_sync_started: std::sync::atomic::AtomicBool,
    model_catalog_sync_wake: std::sync::Arc<guardian::GuardianWake>,
    /// 慢 AI 在途取消登记表（绑定 caller + request_id + task_generation）。
    ai_tasks: std::sync::Arc<ai_tasks::AiTaskRegistry>,
    /// 当前占用的普通 HTTP 连接并发槽计数（慢 AI 与 SSE/摄像头升级后立即归还，供断言 A12 观测）。
    active_http_conns: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// 同时进行的画板本地微调数（上限 `draw_ai::LOCAL_OP_MAX_INFLIGHT`，防止局域网并发把内存堆起来）。
    draw_local_op_inflight: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// 局域网 MJPEG 摄像头配置与密钥短锁（与激光设备/作业锁完全隔离）。
    camera_config_lock: std::sync::Mutex<()>,
    /// 局域网 MJPEG 单活流与手机旁观代理枢纽（绝不占用激光/HTTP 急停槽）。
    camera_mjpeg: std::sync::Arc<moss_lan_camera::CameraMjpegHub>,
    /// 局域网 MJPEG 目标网络白名单策略（生产固定为本机直连 RFC1918 子网，测试可注入）。
    camera_network_policy: moss_lan_camera::CameraNetworkPolicy,
    /// 当前内置语音服务动态监听端口集合（由桌面/语音宿主实时更新，防本机网关自环调用自身端口）。
    live_voice_ports: std::sync::RwLock<Vec<u16>>,
    /// Phase 4 / PR-10：账本写变更后的锁外语音热同步通知器（由 `moss-voice-host` 注入，保持零反向依赖）。
    registry_sync_notifier: std::sync::RwLock<
        Option<std::sync::Arc<dyn laser_runtime::provider_registry::RegistrySyncNotifier>>,
    >,
    /// 语音四槽真测（由 `moss-voice-host` 注入）。未注入时语音槽测试不发网。
    voice_slot_probe_runner: std::sync::RwLock<
        Option<std::sync::Arc<dyn laser_runtime::provider_registry::VoiceSlotProbeRunner>>,
    >,
    /// Phase 4 / PR-10：最近一次账本变更向内置语音同步的结构化版本结果（`saved` vs `applied` + `last_sync_error`）。
    voice_sync_state: std::sync::Mutex<laser_runtime::provider_registry::RegistrySyncOutcome>,
    #[cfg(test)]
    pub(crate) jev_endpoint_override: Option<String>,
    #[cfg(test)]
    pub(crate) draw_ai_timeout_override: Option<u64>,
    #[cfg(test)]
    pub(crate) draw_ai_poll_interval_override_ms: Option<u64>,
    #[cfg(test)]
    pub(crate) model_catalog_sync_url_override: Option<String>,
    #[cfg(test)]
    pub(crate) model_catalog_sync_date_override: Option<String>,
    #[cfg(test)]
    pub(crate) model_catalog_auto_sync_delay_override: Option<std::time::Duration>,
}

impl Drop for ApiService {
    fn drop(&mut self) {
        self.shutdown_requested
            .store(true, std::sync::atomic::Ordering::Release);
        self.ai_tasks.cancel_all();
        self.camera_mjpeg.stop_all();
        self.guardian_wake.notify();
        self.twin_event_wake.notify();
        self.model_catalog_sync_wake.notify();
        self.gcode_materializer.shutdown();
    }
}

impl ApiService {
    pub(crate) fn materialize_store_target(&self) -> gcode_materializer::MaterializeStoreTarget {
        gcode_materializer::MaterializeStoreTarget {
            store: self.store.clone(),
            workflows: std::sync::Arc::clone(&self.workflows),
            twin_bundle_cache: std::sync::Arc::clone(&self.twin_bundle_cache),
            twin_event_wake: std::sync::Arc::clone(&self.twin_event_wake),
            shutdown_requested: std::sync::Arc::clone(&self.shutdown_requested),
        }
    }

    /// 统一发送/审批/走边框/对位门禁：若该 `workflow_id` 正在后台物化 `.gcode`，阻塞等待其原子落盘并冻结 `gcode_sha256`。
    pub(crate) fn ensure_gcode_materialized(
        &self,
        workflow_id: &str,
    ) -> Result<(), (u16, serde_json::Value)> {
        self.gcode_materializer.ensure_workflow_ready(workflow_id)
    }

    /// 可响应取消令牌的后台 `.gcode` 物化等待：启动编号作废或急停取消时立即退出等待，绝不拖延请求线程。
    pub(crate) fn ensure_gcode_materialized_cancellable(
        &self,
        workflow_id: &str,
        cancel: Option<&laser_device::CancellationToken>,
    ) -> Result<(), (u16, serde_json::Value)> {
        self.gcode_materializer
            .ensure_workflow_ready_cancellable(workflow_id, cancel)
    }

    /// 按 `.gcode` 文件名等待后台物化完成（供 `/preview?path=*.gcode` 与 `&download=1` 使用）。
    pub(crate) fn ensure_gcode_materialized_by_file(
        &self,
        filename: &str,
    ) -> Result<(), (u16, serde_json::Value)> {
        self.gcode_materializer.ensure_file_ready(filename)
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
