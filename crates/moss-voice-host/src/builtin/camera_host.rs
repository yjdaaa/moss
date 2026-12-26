//! n235 宿主侧多源语音看图接入（局域网 MJPEG + 仅外置 USB 摄像头，零 Tauri/UI 依赖）。
//!
//! 硬红线（2026-12-20 n235）：
//! - **绝不调用电脑内置摄像头或虚拟摄像头**，且绝不自动回退第一台默认镜头；
//! - **语音路径绝不调用 `moss_local_camera::request_permission()`**（仅桌面主窗口显式按钮触发）；
//! - 采集全程纯内存，绝不落盘、绝不写 `ProcessTrace` 图像附件、绝不泄露 URL/IP/凭据/USB 硬件 ID；
//! - USB 抓拍使用 `try_lock` 单飞互斥（忙则立刻返回 `Busy`，绝不排队延迟偷拍）；
//! - 外层超时/打断与宿主停服/退出取消信号经轻量转发器 <= 20ms 同步送达阻塞硬件采集，`Drop` 绝不阻塞在硬件线程上。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use moss_local_camera::{
    CameraDeviceKind, CameraError, CameraPermission, DEFAULT_MAX_EDGE, LocalCameraDevice,
};
use moss_voice::settings::{
    BuiltinVision, BuiltinVoiceCameras, VoiceCameraDefault, VoiceCameraSource,
};
use moss_voice_server::conversation::{CameraDefaultSource, CameraSource};
use moss_voice_server::{
    CAMERA_LOOK_TOOL_NAME, DiagCategory, DiagSource, DiagnosticsLog, EventRecord,
    HostCameraAvailability, HostCameraError, HostCameraFrame, HostCameraKind, HostCameraSource,
    LAN_CAPTURE_TIMEOUT, USB_CAPTURE_TIMEOUT, VoiceCamerasPolicy, VoiceCamerasPolicyProvider,
};
use serde_json::{Value, json};

use super::*;

/// `availability` 期间本地摄像头枚举缓存窗口（2 秒，避免高频选源重复枚举系统驱动）。
const DEVICE_LIST_CACHE_TTL: Duration = Duration::from_secs(2);
/// 取消转发轮询间隔（10 ms <= 20 ms 预算，兼顾响应与极低 CPU 占用）。
const CANCEL_BRIDGE_POLL: Duration = Duration::from_millis(10);
/// `allowed_devices` 白名单条目上限。
pub(super) const MAX_VOICE_CAMERA_ALLOWED_DEVICES: usize = 32;
/// `allowed_devices` 单条设备 ID 长度上限。
const MAX_ALLOWED_DEVICE_ID_LEN: usize = 128;

#[derive(Clone)]
struct CachedDeviceList {
    captured_at: Instant,
    devices: Vec<LocalCameraDevice>,
}

/// 内存缓存的视觉/摄像头配置快照（随 `settings.json` 元数据变更自动失效，并在 `vision_save` / 启服时主动刷新）。
#[derive(Clone)]
struct CachedVisionPolicy {
    file_stamp: Option<(Option<SystemTime>, u64)>,
    voice_cameras: BuiltinVoiceCameras,
}

fn settings_file_stamp(path: &std::path::Path) -> Option<(Option<SystemTime>, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

/// 主机摄像头最近一次语音抓拍的无图脱敏摘要（纯内存，随停服与设置撤销清空，供 `vision_status` 与前端轮询回显）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LastHostCaptureRecord {
    pub(super) seq: u64,
    pub(super) kind: HostCameraKind,
    pub(super) source_tag: &'static str,
    pub(super) at_ms: u64,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) bytes: usize,
    pub(super) capture_ms: u64,
    pub(super) device_name: String,
}

impl LastHostCaptureRecord {
    pub(super) fn to_json(&self) -> Value {
        json!({
            "seq": self.seq,
            "kind": self.kind.as_str(),
            "source_tag": self.source_tag,
            "at_ms": self.at_ms,
            "width": self.width,
            "height": self.height,
            "bytes": self.bytes,
            "capture_ms": self.capture_ms,
            "device_name": self.device_name,
        })
    }
}

/// 内置语音主机摄像头共享运行态（纯叶锁，绝不在持锁期间调用外部锁或 I/O）。
pub(super) struct HostCameraRuntime {
    /// 宿主停服 / 退出取消信号（`start_locked` 清零，`stop_locked_for` 与 `shutdown` 置位）。
    pub(super) shutdown_cancel: Arc<AtomicBool>,
    /// 外置 USB 摄像头单飞互斥锁（必须 `try_lock`，忙即刻返回 `Busy`）。
    pub(super) usb_capture_lock: Arc<Mutex<()>>,
    /// 摄像头授权配置代次（每次 `vision_save` 变更 `voice_cameras` 递增，阻断抓拍途中改设置后的陈旧帧提交）。
    config_epoch: Arc<AtomicU64>,
    /// 内存缓存的 `voice_cameras` 快照（避免 `CameraTools::tools()` 在异步线程每轮同步读盘解析整份 `settings.json`）。
    policy_cache: Arc<Mutex<Option<CachedVisionPolicy>>>,
    /// `availability` 用的 2 秒只读设备列表缓存（`voice_camera_devices` / `capture` 不复用旧缓存）。
    device_cache: Arc<Mutex<Option<CachedDeviceList>>>,
    /// 最近一次语音抓拍的无图摘要与单调递增通知计数器。
    last_capture: Arc<Mutex<Option<LastHostCaptureRecord>>>,
    capture_seq: Arc<AtomicU64>,
}

impl HostCameraRuntime {
    pub(super) fn new() -> Self {
        Self {
            shutdown_cancel: Arc::new(AtomicBool::new(false)),
            usb_capture_lock: Arc::new(Mutex::new(())),
            config_epoch: Arc::new(AtomicU64::new(1)),
            policy_cache: Arc::new(Mutex::new(None)),
            device_cache: Arc::new(Mutex::new(None)),
            last_capture: Arc::new(Mutex::new(None)),
            capture_seq: Arc::new(AtomicU64::new(0)),
        }
    }

    pub(super) fn reset_for_start(&self) {
        self.shutdown_cancel.store(false, Ordering::Release);
    }

    pub(super) fn signal_cancel(&self) {
        self.shutdown_cancel.store(true, Ordering::Release);
    }

    pub(super) fn config_epoch(&self) -> u64 {
        self.config_epoch.load(Ordering::Acquire)
    }

    pub(super) fn bump_config_epoch(&self) -> u64 {
        self.config_epoch.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// 主动刷新内存中的视觉/摄像头策略缓存（由 `vision_save` / 启服 / `status` 调用，纯内存叶锁）。
    pub(super) fn refresh_policy_cache(
        &self,
        settings_file: &std::path::Path,
        vision: &BuiltinVision,
    ) {
        let stamp = settings_file_stamp(settings_file);
        if let Ok(mut slot) = self.policy_cache.lock() {
            *slot = Some(CachedVisionPolicy {
                file_stamp: stamp,
                voice_cameras: vision.voice_cameras.clone(),
            });
        }
    }

    /// 读取最新 `voice_cameras`：优先命中内存缓存，仅在缓存未初始化或文件 `mtime/len` 变化时重载。
    pub(super) fn cached_vision_camera_settings(
        &self,
        settings_file: &std::path::Path,
    ) -> BuiltinVoiceCameras {
        let current_stamp = settings_file_stamp(settings_file);
        if let Ok(guard) = self.policy_cache.lock()
            && let Some(cached) = guard.as_ref()
            && cached.file_stamp == current_stamp
        {
            return cached.voice_cameras.clone();
        }
        let vision = moss_voice::settings::load(settings_file).builtin_vision;
        if let Ok(mut guard) = self.policy_cache.lock() {
            *guard = Some(CachedVisionPolicy {
                file_stamp: current_stamp,
                voice_cameras: vision.voice_cameras.clone(),
            });
        }
        vision.voice_cameras
    }

    /// 抓拍返回后复核授权配置代次与最新生效策略，防止抓拍途中用户关开关、换设备或禁用工具导致旧帧流入视觉模型。
    pub(super) fn verify_post_capture_policy(
        &self,
        policy_provider: &VoiceCamerasPolicyProvider,
        kind: HostCameraKind,
        start_epoch: u64,
        expected_usb_id: Option<&str>,
    ) -> Result<(), HostCameraError> {
        if self.shutdown_cancel.load(Ordering::Acquire) {
            return Err(HostCameraError::Unavailable("抓拍已取消".into()));
        }
        if self.config_epoch() != start_epoch {
            return Err(HostCameraError::Unavailable(
                "摄像头设置已更改，本次抓拍已作废".into(),
            ));
        }
        let latest = policy_provider();
        let still_authorized = match kind {
            HostCameraKind::Lan => latest.lan_enabled,
            HostCameraKind::Usb => {
                latest.usb_enabled
                    && expected_usb_id.is_some_and(|id| latest.usb_device_id.trim() == id)
            }
        };
        if !still_authorized {
            return Err(HostCameraError::Unavailable(
                "摄像头设置已更改，本次抓拍已作废".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn clear_last_capture(&self) {
        if let Ok(mut slot) = self.last_capture.lock() {
            *slot = None;
        }
    }

    pub(super) fn invalidate_device_cache(&self) {
        if let Ok(mut slot) = self.device_cache.lock() {
            *slot = None;
        }
    }

    pub(super) fn last_capture_json(&self) -> Value {
        self.last_capture
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(LastHostCaptureRecord::to_json))
            .unwrap_or(Value::Null)
    }

    pub(super) fn capture_count(&self) -> u64 {
        self.capture_seq.load(Ordering::Acquire)
    }

    fn record_capture(&self, kind: HostCameraKind, frame: &HostCameraFrame, device_name: String) {
        let seq = self.capture_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let record = LastHostCaptureRecord {
            seq,
            kind,
            source_tag: kind.preview_source_tag(),
            at_ms: unix_now_ms(),
            width: frame.width,
            height: frame.height,
            bytes: frame.bytes.len(),
            capture_ms: frame.capture_ms,
            device_name,
        };
        if let Ok(mut slot) = self.last_capture.lock() {
            *slot = Some(record);
        }
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) fn permission_str(perm: CameraPermission) -> &'static str {
    match perm {
        CameraPermission::Authorized => "authorized",
        CameraPermission::NotDetermined => "not_determined",
        CameraPermission::Denied => "denied",
        CameraPermission::Restricted => "restricted",
        CameraPermission::Unsupported => "unsupported",
    }
}

pub(super) fn device_kind_str(kind: CameraDeviceKind) -> &'static str {
    match kind {
        CameraDeviceKind::ExternalUsb => "external_usb",
        CameraDeviceKind::BuiltinOrVirtual => "builtin_or_virtual",
        CameraDeviceKind::Unknown => "unknown",
    }
}

pub(super) fn project_voice_camera_source(src: VoiceCameraSource) -> CameraSource {
    match src {
        VoiceCameraSource::Xiaozhi => CameraSource::Xiaozhi,
        VoiceCameraSource::Lan => CameraSource::Lan,
        VoiceCameraSource::Usb => CameraSource::Usb,
    }
}

pub(super) fn project_voice_camera_default(def: VoiceCameraDefault) -> CameraDefaultSource {
    match def {
        VoiceCameraDefault::Ask => CameraDefaultSource::Ask,
        VoiceCameraDefault::Xiaozhi => CameraDefaultSource::Xiaozhi,
        VoiceCameraDefault::Lan => CameraDefaultSource::Lan,
        VoiceCameraDefault::Usb => CameraDefaultSource::Usb,
    }
}

/// 将持久化配置 `BuiltinVoiceCameras` 投影为 `moss-voice-server` 运行策略；
/// `mcp_disabled_tools` 里关掉 `camera_look_tool` 时等效关闭全部看图（工具不暴露，主机摄像头也不可用）。
pub(super) fn project_voice_cameras_policy(
    cfg: &BuiltinVoiceCameras,
    camera_tool_disabled: bool,
) -> VoiceCamerasPolicy {
    if camera_tool_disabled {
        return VoiceCamerasPolicy {
            tool_disabled: true,
            lan_enabled: false,
            usb_enabled: false,
            usb_device_id: String::new(),
            usb_device_name: String::new(),
            default_source: project_voice_camera_default(cfg.default_source),
            auto_fallback_unavailable: false,
            priority_order: Vec::new(),
            allowed_devices: Vec::new(),
        };
    }
    VoiceCamerasPolicy {
        tool_disabled: false,
        lan_enabled: cfg.lan_enabled,
        usb_enabled: cfg.usb_enabled,
        usb_device_id: cfg.usb_device_id.trim().to_owned(),
        usb_device_name: cfg.usb_device_name.trim().to_owned(),
        default_source: project_voice_camera_default(cfg.default_source),
        auto_fallback_unavailable: cfg.auto_fallback_unavailable,
        priority_order: cfg
            .effective_priority_order()
            .into_iter()
            .map(project_voice_camera_source)
            .collect(),
        allowed_devices: cfg
            .allowed_devices
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
    }
}

/// 为 `VisionAuthFingerprint` 生成 `voice_cameras` 的关键授权指纹（任一开关/设备/默认/自动回退/顺序/白名单变化即触发代次递增）。
pub(super) fn voice_cameras_fingerprint_text(
    cfg: &BuiltinVoiceCameras,
    camera_tool_disabled: bool,
) -> String {
    let priority: Vec<&str> = cfg
        .effective_priority_order()
        .into_iter()
        .map(VoiceCameraSource::as_str)
        .collect();
    let allowed: Vec<&str> = cfg
        .allowed_devices
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    format!(
        "dis={}|lan={}|usb={}|id={}|def={}|fb={}|ord={}|allow={}",
        camera_tool_disabled,
        cfg.lan_enabled,
        cfg.usb_enabled,
        cfg.usb_device_id.trim(),
        cfg.default_source.as_str(),
        cfg.auto_fallback_unavailable,
        priority.join(","),
        allowed.join(","),
    )
}

/// `vision_save` 保存前校验并规范化 `voice_cameras`：
/// - `priority_order` 去重并校验；
/// - `allowed_devices` 去重、去空、长度限制、上限 32；
/// - `usb_device_id` / `usb_device_name` 长度与控制字符检查；
/// - `usb_enabled == true` 且 `usb_device_id` 为空表示“先打开、等用户插上并确认”（n254），允许保存，运行时恒不可用；`usb_device_id` 非空时若本机实时枚举中命中该 ID，必须满足 `is_external_usb()`（绝不允许保存内置/虚拟镜头开启 USB 授权！）；
/// - `lan_enabled == true` 允许保存（即使暂未配置局域网地址，运行时由 `availability` 如实标不可用并引导）。
pub(super) fn validate_and_normalize_voice_cameras(
    raw: BuiltinVoiceCameras,
    list_devices_fn: impl FnOnce() -> Result<Vec<LocalCameraDevice>, CameraError>,
) -> Result<BuiltinVoiceCameras, CenterError> {
    let invalid = |msg: &str| CenterError::new("vision_invalid", 400, msg);

    let usb_device_id = raw.usb_device_id.trim().to_owned();
    let mut usb_device_name = raw.usb_device_name.trim().to_owned();
    if usb_device_id.len() > 512 || usb_device_id.chars().any(char::is_control) {
        return Err(invalid("外置 USB 摄像头标识无效或过长"));
    }
    if usb_device_name.len() > 256 || usb_device_name.chars().any(char::is_control) {
        return Err(invalid("外置 USB 摄像头名称无效或过长"));
    }

    let priority_order = raw.effective_priority_order();

    let mut allowed_devices = Vec::new();
    for entry in raw.allowed_devices {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.len() > MAX_ALLOWED_DEVICE_ID_LEN || trimmed.chars().any(char::is_control) {
            return Err(invalid("允许调用摄像头的设备编号格式无效或过长"));
        }
        if !allowed_devices.iter().any(|existing| existing == trimmed) {
            allowed_devices.push(trimmed.to_owned());
        }
    }
    if allowed_devices.len() > MAX_VOICE_CAMERA_ALLOWED_DEVICES {
        return Err(invalid(&format!(
            "允许调用摄像头的小智设备白名单最多填写 {MAX_VOICE_CAMERA_ALLOWED_DEVICES} 台"
        )));
    }

    if raw.usb_enabled {
        // 还没选定时也能先打开（n254）：等用户插上并在主窗口确认，之前一直不可用
        if usb_device_id.is_empty() {
            usb_device_name.clear();
        } else if let Ok(devices) = list_devices_fn()
            && let Some(matched) = find_device_by_id(&devices, &usb_device_id)
        {
            if !matched.kind.is_external_usb() {
                return Err(invalid(
                    "所选设备属于电脑内置、虚拟或未确认为外置 USB 的摄像头，已按安全策略拒绝保存",
                ));
            }
            if usb_device_name.is_empty() {
                usb_device_name = matched.name.clone();
            }
        }
    }

    Ok(BuiltinVoiceCameras {
        lan_enabled: raw.lan_enabled,
        usb_enabled: raw.usb_enabled,
        usb_device_id,
        usb_device_name,
        default_source: raw.default_source,
        auto_fallback_unavailable: raw.auto_fallback_unavailable,
        priority_order,
        allowed_devices,
    })
}

pub(super) fn find_device_by_id<'a>(
    devices: &'a [LocalCameraDevice],
    target_id: &str,
) -> Option<&'a LocalCameraDevice> {
    if let Some(exact) = devices.iter().find(|d| d.id == target_id) {
        return Some(exact);
    }
    #[cfg(target_os = "windows")]
    {
        devices
            .iter()
            .find(|d| d.id.eq_ignore_ascii_case(target_id))
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

pub(super) fn map_voice_camera_error(err: laser_api::VoiceCameraError) -> HostCameraError {
    use laser_api::VoiceCameraError;
    match err {
        VoiceCameraError::NotConfigured => HostCameraError::NotConfigured,
        VoiceCameraError::Timeout => HostCameraError::Timeout,
        VoiceCameraError::Busy => HostCameraError::Busy,
        VoiceCameraError::InvalidStream => HostCameraError::InvalidFrame,
        VoiceCameraError::Cancelled => HostCameraError::Unavailable("抓拍已取消".into()),
        VoiceCameraError::Preempted => {
            HostCameraError::Unavailable(VoiceCameraError::Preempted.message_zh().into())
        }
        VoiceCameraError::InvalidConfig
        | VoiceCameraError::AddressBlocked
        | VoiceCameraError::TlsUntrusted
        | VoiceCameraError::AuthFailed
        | VoiceCameraError::FrameTooLarge
        | VoiceCameraError::Unreachable => HostCameraError::Unavailable(err.message_zh().into()),
    }
}

pub(super) fn map_local_camera_error(err: CameraError) -> HostCameraError {
    match err {
        CameraError::UnsupportedPlatform => {
            HostCameraError::Unavailable("当前系统不支持原生外置 USB 摄像头采集".into())
        }
        CameraError::PermissionNotDetermined | CameraError::PermissionDenied => {
            HostCameraError::PermissionDenied
        }
        CameraError::BuiltinCameraForbidden => HostCameraError::BuiltInForbidden,
        CameraError::DeviceNotFound | CameraError::Disconnected => HostCameraError::DeviceNotFound,
        CameraError::DeviceBusy => HostCameraError::Busy,
        CameraError::Timeout => HostCameraError::Timeout,
        CameraError::Cancelled => HostCameraError::Unavailable("抓拍已取消".into()),
        CameraError::CaptureFailed(_) => {
            // 脱敏防泄露底层驱动路径或硬件标识，统一返回安全短说明
            HostCameraError::Unavailable("读取外置 USB 摄像头画面失败".into())
        }
    }
}

/// 轻量 RAII 取消转发器：将外层单轮 `cancel` 与宿主停服 `shutdown_cancel` 合并转发到
/// 传给阻塞采集的 `merged_cancel`（<= 10 ms 延迟），`Drop` 时立刻通知转发线程自行退出且绝不 `join` 阻塞。
struct CancelBridgeGuard {
    done: Arc<AtomicBool>,
    merged: Arc<AtomicBool>,
}

impl CancelBridgeGuard {
    fn spawn(
        outer_cancel: Arc<AtomicBool>,
        shutdown_cancel: Arc<AtomicBool>,
    ) -> Result<Self, HostCameraError> {
        let already =
            outer_cancel.load(Ordering::Acquire) || shutdown_cancel.load(Ordering::Acquire);
        let merged = Arc::new(AtomicBool::new(already));
        let done = Arc::new(AtomicBool::new(already));
        if !already {
            let done_bg = done.clone();
            let merged_bg = merged.clone();
            std::thread::Builder::new()
                .name("moss-cam-cancel".into())
                .spawn(move || {
                    while !done_bg.load(Ordering::Acquire) {
                        if outer_cancel.load(Ordering::Acquire)
                            || shutdown_cancel.load(Ordering::Acquire)
                        {
                            merged_bg.store(true, Ordering::Release);
                            break;
                        }
                        std::thread::sleep(CANCEL_BRIDGE_POLL);
                    }
                })
                .map_err(|_| HostCameraError::Unavailable("无法创建抓拍取消监听".into()))?;
        }
        Ok(Self { done, merged })
    }

    fn merged(&self) -> Arc<AtomicBool> {
        self.merged.clone()
    }
}

impl Drop for CancelBridgeGuard {
    fn drop(&mut self) {
        // 若外层 future 被取消/drop 而提前释放守卫，顺手置位 merged_cancel 唤醒阻塞底层采集，
        // 同时标记 done 让轻量桥接线程最多 10ms 内自行退出（绝不在 Drop 里阻塞 join）。
        self.merged.store(true, Ordering::Release);
        self.done.store(true, Ordering::Release);
    }
}

/// 脱敏标签：用于诊断事件里的安全提示文本，过滤控制字符、限长、不出现路径/URL/硬件序列。
pub(super) fn sanitize_camera_display_label(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(48)
        .collect();
    if clean.is_empty() {
        "未命名设备".to_owned()
    } else {
        clean
    }
}

/// 将 USB / LAN 抓拍的硬件依赖抽象为可注入回调，便于单元测试在无物理 USB 摄像头环境下完整验证红线与取消路径。
struct UsbCameraBackend {
    permission_status: Arc<dyn Fn() -> CameraPermission + Send + Sync>,
    list_devices: Arc<dyn Fn() -> Result<Vec<LocalCameraDevice>, CameraError> + Send + Sync>,
    capture_jpeg: Arc<
        dyn Fn(
                &str,
                u32,
                Duration,
                &AtomicBool,
            ) -> Result<moss_local_camera::CapturedFrame, CameraError>
            + Send
            + Sync,
    >,
}

impl UsbCameraBackend {
    fn system() -> Self {
        Self {
            permission_status: Arc::new(moss_local_camera::permission_status),
            list_devices: Arc::new(moss_local_camera::list_devices),
            capture_jpeg: Arc::new(moss_local_camera::capture_jpeg),
        }
    }
}

/// 桌面宿主侧多源摄像头采集实现（挂载至 `ServerConfig::camera_capture`）。
pub(super) struct DesktopCameraHost {
    host: Arc<laser_host::HostApplication>,
    runtime: Arc<HostCameraRuntime>,
    policy_provider: VoiceCamerasPolicyProvider,
    diagnostics: Arc<DiagnosticsLog>,
    usb_backend: UsbCameraBackend,
}

impl DesktopCameraHost {
    pub(super) fn new(
        host: Arc<laser_host::HostApplication>,
        runtime: Arc<HostCameraRuntime>,
        policy_provider: VoiceCamerasPolicyProvider,
        diagnostics: Arc<DiagnosticsLog>,
    ) -> Self {
        Self {
            host,
            runtime,
            policy_provider,
            diagnostics,
            usb_backend: UsbCameraBackend::system(),
        }
    }

    #[cfg(test)]
    fn with_usb_backend(
        host: Arc<laser_host::HostApplication>,
        runtime: Arc<HostCameraRuntime>,
        policy_provider: VoiceCamerasPolicyProvider,
        diagnostics: Arc<DiagnosticsLog>,
        usb_backend: UsbCameraBackend,
    ) -> Self {
        Self {
            host,
            runtime,
            policy_provider,
            diagnostics,
            usb_backend,
        }
    }

    /// 供 `availability` 使用的 2 秒只读设备列表缓存（绝不亮灯、绝不弹授权框）。
    fn list_devices_cached(&self) -> Result<Vec<LocalCameraDevice>, CameraError> {
        if let Ok(guard) = self.runtime.device_cache.lock()
            && let Some(cached) = guard.as_ref()
            && cached.captured_at.elapsed() < DEVICE_LIST_CACHE_TTL
        {
            return Ok(cached.devices.clone());
        }
        let devices = (self.usb_backend.list_devices)()?;
        if let Ok(mut guard) = self.runtime.device_cache.lock() {
            *guard = Some(CachedDeviceList {
                captured_at: Instant::now(),
                devices: devices.clone(),
            });
        }
        Ok(devices)
    }

    fn record_successful_capture(
        &self,
        kind: HostCameraKind,
        frame: &HostCameraFrame,
        device_label: String,
    ) {
        self.runtime
            .record_capture(kind, frame, device_label.clone());
        // 脱敏无图诊断事件：不含 URL / IP / 凭据 / USB 硬件 ID / 图像字节
        self.diagnostics.push_from(
            DiagSource::Xiaozhi,
            EventRecord::info(
                DiagCategory::Device,
                format!(
                    "小智使用了【{}】拍了一张（{}×{}，耗时 {} ms，纯内存不落盘）",
                    kind.label_zh(),
                    frame.width,
                    frame.height,
                    frame.capture_ms,
                ),
            ),
        );
    }
}

impl HostCameraSource for DesktopCameraHost {
    fn availability(&self, policy: &VoiceCamerasPolicy) -> HostCameraAvailability {
        // 1. 局域网 MJPEG 可用性（纯本地只读状态核查，零外发、零地址/凭据泄露）
        let (lan_available, lan_reason) = if !policy.lan_enabled {
            (false, Some("局域网摄像头未开启".to_owned()))
        } else {
            let st = self.host.api_service.voice_camera_mjpeg_status();
            if st.ready {
                (true, None)
            } else {
                (
                    false,
                    st.reason.or_else(|| {
                        Some("局域网摄像头尚未就绪，请在桌面摄像头页面检查配置".to_owned())
                    }),
                )
            }
        };

        // 2. 外置 USB 摄像头可用性（硬红线：必须已选 ID、已授权、命中 2s 缓存列表且 is_external_usb()；绝不弹权限框）
        let (usb_available, usb_reason) = if !policy.usb_enabled {
            (false, Some("外置 USB 摄像头未开启".to_owned()))
        } else {
            match (self.usb_backend.permission_status)() {
                CameraPermission::Unsupported => (
                    false,
                    Some("当前系统不支持原生外置 USB 摄像头采集".to_owned()),
                ),
                CameraPermission::Denied | CameraPermission::Restricted => (
                    false,
                    Some("系统摄像头权限被拒绝或受限，请在系统隐私设置允许 MOSS 访问后重试".to_owned()),
                ),
                // 已打开但还没绑定：只说明差哪一步，绝不替用户挑一台
                _ if policy.usb_device_id.trim().is_empty() => {
                    let plugged = self
                        .list_devices_cached()
                        .is_ok_and(|devices| devices.iter().any(|d| d.kind.is_external_usb()));
                    let reason = if plugged {
                        "已经插上了，但还没确认给小智用哪一台，请到电脑 MOSS 的摄像头页面确认（不会调用电脑内置摄像头）"
                    } else {
                        "还没插上，请插好后到电脑 MOSS 的摄像头页面确认（不会调用电脑内置摄像头）"
                    };
                    (false, Some(reason.to_owned()))
                }
                CameraPermission::Authorized => match self.list_devices_cached() {
                    Ok(devices) => match find_device_by_id(&devices, policy.usb_device_id.trim()) {
                        Some(dev) if dev.kind.is_external_usb() => (true, None),
                        Some(_) => (
                            false,
                            Some("所选设备不是外置 USB 摄像头，已按安全策略禁止调用电脑内置或虚拟摄像头".to_owned()),
                        ),
                        None => (
                            false,
                            Some("选定的外置 USB 摄像头当前未连接（不会改用电脑内置摄像头）".to_owned()),
                        ),
                    },
                    Err(CameraError::UnsupportedPlatform) => (
                        false,
                        Some("当前系统不支持原生外置 USB 摄像头采集".to_owned()),
                    ),
                    Err(CameraError::PermissionNotDetermined | CameraError::PermissionDenied) => (
                        false,
                        Some("系统尚未授予 MOSS 外置 USB 摄像头权限，请在电脑主窗口点击测试拍一张完成授权".to_owned()),
                    ),
                    Err(_) => (
                        false,
                        Some("读取本机外置 USB 摄像头列表失败，请稍后重试".to_owned()),
                    ),
                },
                CameraPermission::NotDetermined => (
                    false,
                    Some("系统尚未授予 MOSS 外置 USB 摄像头权限，请在电脑主窗口点击测试拍一张完成授权".to_owned()),
                ),
            }
        };

        HostCameraAvailability {
            lan_available,
            lan_reason,
            usb_available,
            usb_reason,
        }
    }

    fn capture<'a>(
        &'a self,
        kind: HostCameraKind,
        policy: &'a VoiceCamerasPolicy,
        timeout: Duration,
        cancel: Arc<AtomicBool>,
    ) -> moss_voice_providers::BoxFuture<'a, Result<HostCameraFrame, HostCameraError>> {
        Box::pin(async move {
            let start_epoch = self.runtime.config_epoch();
            if cancel.load(Ordering::Acquire)
                || self.runtime.shutdown_cancel.load(Ordering::Acquire)
            {
                return Err(HostCameraError::Unavailable("抓拍已取消".into()));
            }
            let bridge =
                CancelBridgeGuard::spawn(cancel.clone(), self.runtime.shutdown_cancel.clone())?;
            let merged_cancel = bridge.merged();

            match kind {
                HostCameraKind::Lan => {
                    if !policy.lan_enabled {
                        return Err(HostCameraError::Disabled);
                    }
                    let api = self.host.api_service.clone();
                    let effective_timeout = if timeout.is_zero() {
                        LAN_CAPTURE_TIMEOUT
                    } else {
                        timeout
                    };
                    let started = Instant::now();
                    let res = tokio::task::spawn_blocking(move || {
                        api.voice_camera_mjpeg_snapshot(effective_timeout, &merged_cancel)
                    })
                    .await
                    .map_err(|_| HostCameraError::Unavailable("局域网摄像头抓拍任务中断".into()))?;
                    let raw = res.map_err(map_voice_camera_error)?;
                    if cancel.load(Ordering::Acquire) {
                        return Err(HostCameraError::Unavailable("抓拍已取消".into()));
                    }
                    self.runtime.verify_post_capture_policy(
                        &self.policy_provider,
                        HostCameraKind::Lan,
                        start_epoch,
                        None,
                    )?;
                    let frame = HostCameraFrame {
                        kind: HostCameraKind::Lan,
                        mime: "image/jpeg".to_owned(),
                        bytes: raw.jpeg_bytes,
                        width: raw.width,
                        height: raw.height,
                        capture_ms: started.elapsed().as_millis() as u64,
                    };
                    self.record_successful_capture(
                        HostCameraKind::Lan,
                        &frame,
                        "局域网摄像头".to_owned(),
                    );
                    Ok(frame)
                }
                HostCameraKind::Usb => {
                    if !policy.usb_enabled {
                        return Err(HostCameraError::Disabled);
                    }
                    let target_id = policy.usb_device_id.trim().to_owned();
                    if target_id.is_empty() {
                        return Err(HostCameraError::NotConfigured);
                    }
                    let expected_usb_id = target_id.clone();
                    let fallback_name = sanitize_camera_display_label(&policy.usb_device_name);
                    let usb_lock = self.runtime.usb_capture_lock.clone();
                    let perm_fn = self.usb_backend.permission_status.clone();
                    let list_fn = self.usb_backend.list_devices.clone();
                    let capture_fn = self.usb_backend.capture_jpeg.clone();
                    let effective_timeout = if timeout.is_zero() {
                        USB_CAPTURE_TIMEOUT
                    } else {
                        timeout
                    };
                    let started = Instant::now();
                    let res = tokio::task::spawn_blocking(move || {
                        // 1. 单飞 try_lock：忙立即返回 Busy，绝不排队延迟偷拍！
                        let Ok(_guard) = usb_lock.try_lock() else {
                            return Err(HostCameraError::Busy);
                        };
                        if merged_cancel.load(Ordering::Acquire) {
                            return Err(HostCameraError::Unavailable("抓拍已取消".into()));
                        }
                        // 2. 语音路径绝不调 request_permission，非 Authorized 立刻返回 PermissionDenied
                        match (perm_fn)() {
                            CameraPermission::Authorized => {}
                            CameraPermission::Unsupported => {
                                return Err(HostCameraError::Unavailable(
                                    "当前系统不支持原生外置 USB 摄像头采集".into(),
                                ));
                            }
                            CameraPermission::NotDetermined
                            | CameraPermission::Denied
                            | CameraPermission::Restricted => {
                                return Err(HostCameraError::PermissionDenied);
                            }
                        }
                        // 3. 实时枚举双重核验 target_id 存在且 is_external_usb()，绝不回退默认镜头
                        let devices = (list_fn)().map_err(map_local_camera_error)?;
                        let matched = find_device_by_id(&devices, &target_id)
                            .ok_or(HostCameraError::DeviceNotFound)?;
                        if !matched.kind.is_external_usb() {
                            return Err(HostCameraError::BuiltInForbidden);
                        }
                        let matched_id = matched.id.clone();
                        let display_name = sanitize_camera_display_label(&matched.name);
                        if merged_cancel.load(Ordering::Acquire) {
                            return Err(HostCameraError::Unavailable("抓拍已取消".into()));
                        }
                        let captured = (capture_fn)(
                            &matched_id,
                            DEFAULT_MAX_EDGE,
                            effective_timeout,
                            &merged_cancel,
                        )
                        .map_err(map_local_camera_error)?;
                        Ok((captured, display_name))
                    })
                    .await
                    .map_err(|_| {
                        HostCameraError::Unavailable("外置 USB 摄像头抓拍任务中断".into())
                    })?;
                    let (captured, display_name) = res?;
                    if cancel.load(Ordering::Acquire) {
                        return Err(HostCameraError::Unavailable("抓拍已取消".into()));
                    }
                    self.runtime.verify_post_capture_policy(
                        &self.policy_provider,
                        HostCameraKind::Usb,
                        start_epoch,
                        Some(&expected_usb_id),
                    )?;
                    let final_name = if display_name == "未命名设备" {
                        fallback_name
                    } else {
                        display_name
                    };
                    let frame = HostCameraFrame {
                        kind: HostCameraKind::Usb,
                        mime: "image/jpeg".to_owned(),
                        bytes: captured.jpeg_bytes,
                        width: captured.width,
                        height: captured.height,
                        capture_ms: started.elapsed().as_millis() as u64,
                    };
                    self.record_successful_capture(HostCameraKind::Usb, &frame, final_name);
                    Ok(frame)
                }
            }
        })
    }
}

impl BuiltinVoice {
    /// 构造供 `CameraTools` 与 `ServerConfig::camera_capture` 共享的实时策略读取回调
    /// （走内存缓存 + 文件元数据变更校验，避免每轮异步线程同步重解析整份 `settings.json`）。
    pub(super) fn voice_cameras_policy_provider(&self) -> VoiceCamerasPolicyProvider {
        let settings_file = self.settings_file();
        let api = self.host.api_service.clone();
        let runtime = self.camera_runtime.clone();
        Arc::new(move || {
            let disabled = api.tool_disabled(CAMERA_LOOK_TOOL_NAME);
            let cfg = runtime.cached_vision_camera_settings(&settings_file);
            project_voice_cameras_policy(&cfg, disabled)
        })
    }

    /// 构造挂载到 `ServerConfig::camera_capture` 的主机摄像头采集包。
    pub(super) fn desktop_camera_capture(&self) -> moss_voice_server::CameraCapture {
        let policy_provider = self.voice_cameras_policy_provider();
        let source: Arc<dyn HostCameraSource> = Arc::new(DesktopCameraHost::new(
            self.host.clone(),
            self.camera_runtime.clone(),
            policy_provider.clone(),
            self.diagnostics.clone(),
        ));
        moss_voice_server::CameraCapture::new(source, policy_provider)
    }

    /// 供 `vision_status` 附带主机摄像头实时状态摘要（零外发、零弹授权框、零 URL/IP/凭据泄露）。
    pub(super) fn voice_cameras_status_fields(&self) -> (Value, &'static str, Value, u64) {
        let lan = self.host.api_service.voice_camera_mjpeg_status();
        let lan_status = json!({
            "configured": lan.configured,
            "ready": lan.ready,
            "reason": lan.reason,
        });
        let usb_permission = permission_str(moss_local_camera::permission_status());
        let last_host_frame = self.camera_runtime.last_capture_json();
        let host_capture_count = self.camera_runtime.capture_count();
        (
            lan_status,
            usb_permission,
            last_host_frame,
            host_capture_count,
        )
    }

    /// 给桌面主窗口调用：只读枚举本机摄像头列表与局域网就绪状态（绝不亮灯、绝不弹系统权限框）。
    pub fn voice_camera_devices(&self) -> Value {
        let perm = moss_local_camera::permission_status();
        let lan = self.host.api_service.voice_camera_mjpeg_status();
        let (devices_json, list_error) = match moss_local_camera::list_devices() {
            Ok(list) => {
                // 刷新 2s 缓存，保证用户刚插拔外置 USB 后马上生效
                if let Ok(mut slot) = self.camera_runtime.device_cache.lock() {
                    *slot = Some(CachedDeviceList {
                        captured_at: Instant::now(),
                        devices: list.clone(),
                    });
                }
                let items: Vec<Value> = list
                    .into_iter()
                    .map(|dev| {
                        json!({
                            "id": dev.id,
                            "name": dev.name,
                            "kind": device_kind_str(dev.kind),
                            "is_external_usb": dev.kind.is_external_usb(),
                            "transport_detail": dev.transport_detail,
                        })
                    })
                    .collect();
                (items, None)
            }
            Err(err) => {
                let mapped = map_local_camera_error(err);
                (Vec::new(), Some(mapped.to_spoken_zh(HostCameraKind::Usb)))
            }
        };
        json!({
            "permission": permission_str(perm),
            "devices": devices_json,
            "error": list_error,
            "lan_status": {
                "configured": lan.configured,
                "ready": lan.ready,
                "reason": lan.reason,
            },
        })
    }
}

/// 桌面测试按钮与本机 AI 调试入口共用的纯内存抓拍结果（绝不落盘）。
pub(super) struct CapturedCameraFrameResult {
    pub(super) source: &'static str,
    pub(super) device_name: String,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) jpeg_bytes: Vec<u8>,
    pub(super) capture_ms: u64,
}

#[cfg(test)]
#[derive(Clone)]
pub(super) struct TestCameraOverrides {
    pub(super) permission_status: Arc<dyn Fn() -> CameraPermission + Send + Sync>,
    pub(super) request_permission: Arc<dyn Fn() -> CameraPermission + Send + Sync>,
    pub(super) list_devices:
        Arc<dyn Fn() -> Result<Vec<LocalCameraDevice>, CameraError> + Send + Sync>,
    pub(super) capture_jpeg: Arc<
        dyn Fn(
                &str,
                u32,
                Duration,
                &AtomicBool,
            ) -> Result<moss_local_camera::CapturedFrame, CameraError>
            + Send
            + Sync,
    >,
    pub(super) lan_status: Option<Arc<dyn Fn() -> laser_api::VoiceCameraMjpegStatus + Send + Sync>>,
    pub(super) lan_snapshot: Option<
        Arc<
            dyn Fn(
                    Duration,
                    &AtomicBool,
                )
                    -> Result<laser_api::VoiceCameraFrame, laser_api::VoiceCameraError>
                + Send
                + Sync,
        >,
    >,
}

impl BuiltinVoice {
    pub(super) fn usb_camera_permission_status(&self) -> CameraPermission {
        #[cfg(test)]
        if let Ok(guard) = self.camera_test_overrides.lock()
            && let Some(ov) = guard.as_ref()
        {
            return (ov.permission_status)();
        }
        moss_local_camera::permission_status()
    }

    fn usb_camera_request_permission_internal(&self) -> CameraPermission {
        #[cfg(test)]
        if let Ok(guard) = self.camera_test_overrides.lock()
            && let Some(ov) = guard.as_ref()
        {
            return (ov.request_permission)();
        }
        moss_local_camera::request_permission()
    }

    pub(super) fn usb_camera_list_devices(&self) -> Result<Vec<LocalCameraDevice>, CameraError> {
        #[cfg(test)]
        if let Ok(guard) = self.camera_test_overrides.lock()
            && let Some(ov) = guard.as_ref()
        {
            return (ov.list_devices)();
        }
        moss_local_camera::list_devices()
    }

    fn usb_camera_capture_jpeg_internal(
        &self,
        device_id: &str,
        max_edge: u32,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<moss_local_camera::CapturedFrame, CameraError> {
        #[cfg(test)]
        if let Ok(guard) = self.camera_test_overrides.lock()
            && let Some(ov) = guard.as_ref()
        {
            return (ov.capture_jpeg)(device_id, max_edge, timeout, cancel);
        }
        moss_local_camera::capture_jpeg(device_id, max_edge, timeout, cancel)
    }

    pub(super) fn lan_camera_mjpeg_status(&self) -> laser_api::VoiceCameraMjpegStatus {
        #[cfg(test)]
        if let Ok(guard) = self.camera_test_overrides.lock()
            && let Some(ov) = guard.as_ref()
            && let Some(f) = ov.lan_status.as_ref()
        {
            return f();
        }
        self.host.api_service.voice_camera_mjpeg_status()
    }

    /// 局域网摄像头共用纯内存抓拍（桌面「测试拍一张」与本机 AI 调试入口共用，绝不落盘）。
    pub(super) fn capture_lan_camera_frame(
        &self,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<CapturedCameraFrameResult, CenterError> {
        if cancel.load(Ordering::Acquire) {
            return Err(CenterError::new("camera_cancelled", 409, "抓拍已取消"));
        }
        let started = Instant::now();
        #[cfg(test)]
        let override_fn = self
            .camera_test_overrides
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|ov| ov.lan_snapshot.clone()));
        #[cfg(test)]
        let res = match override_fn {
            Some(f) => f(timeout, cancel),
            None => self
                .host
                .api_service
                .voice_camera_mjpeg_snapshot(timeout, cancel),
        };
        #[cfg(not(test))]
        let res = self
            .host
            .api_service
            .voice_camera_mjpeg_snapshot(timeout, cancel);
        let frame =
            res.map_err(|err| CenterError::new(err.code(), 409, err.message_zh().to_owned()))?;
        Ok(CapturedCameraFrameResult {
            source: "lan",
            device_name: "局域网摄像头".to_owned(),
            width: frame.width,
            height: frame.height,
            jpeg_bytes: frame.jpeg_bytes,
            capture_ms: started.elapsed().as_millis() as u64,
        })
    }

    /// 外置 USB 摄像头共用纯内存抓拍（桌面「测试拍一张」与本机 AI 调试入口共用）：
    /// - **绝不调用 `request_permission()`**（系统权限弹窗仅由桌面按钮调用方在此之前显式触发）；
    /// - 严格校验 `permission_status == Authorized`、单飞 `try_lock`、`find_device_by_id` 与 `is_external_usb()`；
    /// - 绝不调用电脑内置摄像头或虚拟摄像头，绝不回退默认镜头，绝不落盘。
    pub(super) fn capture_usb_camera_frame_authorized_only(
        &self,
        device_id: &str,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<CapturedCameraFrameResult, CenterError> {
        let trimmed_id = device_id.trim();
        if trimmed_id.is_empty() {
            return Err(CenterError::new(
                "camera_test_invalid",
                400,
                "请先选择一台外置 USB 摄像头再测试（不会调用电脑内置摄像头）",
            ));
        }
        if cancel.load(Ordering::Acquire) {
            return Err(CenterError::new("camera_cancelled", 409, "抓拍已取消"));
        }
        match self.usb_camera_permission_status() {
            CameraPermission::Authorized => {}
            CameraPermission::Unsupported => {
                return Err(CenterError::new(
                    "camera_unsupported_platform",
                    409,
                    "当前系统不支持原生外置 USB 摄像头采集",
                ));
            }
            CameraPermission::NotDetermined => {
                return Err(CenterError::new(
                    "camera_permission_not_determined",
                    403,
                    "系统尚未授予 MOSS 摄像头权限，请在桌面主窗口授权后重试",
                ));
            }
            CameraPermission::Denied | CameraPermission::Restricted => {
                return Err(CenterError::new(
                    "camera_permission_denied",
                    403,
                    "系统尚未授予 MOSS 摄像头权限，请在系统隐私设置中允许 MOSS 访问摄像头后重试",
                ));
            }
        }

        let Ok(_guard) = self.camera_runtime.usb_capture_lock.try_lock() else {
            return Err(CenterError::new(
                "camera_busy",
                409,
                "外置 USB 摄像头当前正忙，请稍后再试",
            ));
        };

        let devices = self.usb_camera_list_devices().map_err(|err| {
            let mapped = map_local_camera_error(err);
            CenterError::new(mapped.code(), 500, mapped.to_spoken_zh(HostCameraKind::Usb))
        })?;
        let matched = find_device_by_id(&devices, trimmed_id).ok_or_else(|| {
            CenterError::new(
                "camera_device_not_found",
                404,
                "未找到所选的外置 USB 摄像头，请确认已插好 USB 接口后刷新列表（不会改用电脑内置摄像头）",
            )
        })?;
        if !matched.kind.is_external_usb() {
            return Err(CenterError::new(
                "camera_builtin_forbidden",
                403,
                "禁止调用电脑内置摄像头、虚拟摄像头或未确认为外置 USB 的镜头",
            ));
        }
        if cancel.load(Ordering::Acquire) {
            return Err(CenterError::new("camera_cancelled", 409, "抓拍已取消"));
        }

        let started = Instant::now();
        let frame = self
            .usb_camera_capture_jpeg_internal(&matched.id, DEFAULT_MAX_EDGE, timeout, cancel)
            .map_err(|err| {
                let mapped = map_local_camera_error(err);
                CenterError::new(mapped.code(), 409, mapped.to_spoken_zh(HostCameraKind::Usb))
            })?;
        Ok(CapturedCameraFrameResult {
            source: "usb",
            device_name: matched.name.clone(),
            width: frame.width,
            height: frame.height,
            jpeg_bytes: frame.jpeg_bytes,
            capture_ms: started.elapsed().as_millis() as u64,
        })
    }

    /// 仅供桌面主窗口显式按钮调用：请求系统摄像头权限并返回最新权限状态。
    pub fn voice_camera_request_permission(&self) -> Value {
        let perm = self.usb_camera_request_permission_internal();
        self.camera_runtime.invalidate_device_cache();
        json!({
            "permission": permission_str(perm),
        })
    }

    /// 仅供桌面主窗口「测试拍一张」调用：
    /// - 入参 `{ source: "usb" | "lan", device_id?: "..." }`；
    /// - USB 权限为 `NotDetermined` 时先由这次显式主窗口点击调 `request_permission()`，仍非 `Authorized` 报错；
    /// - 严格执行 `is_external_usb()` 硬排除电脑内置/虚拟摄像头，绝不回退默认镜头；
    /// - 纯内存验证出图并回传尺寸、耗时与 `data_url`，绝不落盘、绝不送视觉模型！
    pub fn voice_camera_test(&self, input: &Value) -> Result<Value, CenterError> {
        let invalid = |msg: &str| CenterError::new("camera_test_invalid", 400, msg);
        let source = input
            .get("source")
            .and_then(Value::as_str)
            .map(str::trim)
            .ok_or_else(|| invalid("请指定要测试的摄像头来源（usb 或 lan）"))?;

        match source {
            "lan" => {
                let cancel = AtomicBool::new(false);
                let frame = self.capture_lan_camera_frame(LAN_CAPTURE_TIMEOUT, &cancel)?;
                let data_url = format!(
                    "data:image/jpeg;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(&frame.jpeg_bytes)
                );
                Ok(json!({
                    "ok": true,
                    "source": frame.source,
                    "width": frame.width,
                    "height": frame.height,
                    "bytes": frame.jpeg_bytes.len(),
                    "elapsed_ms": frame.capture_ms,
                    "data_url": data_url,
                }))
            }
            "usb" => {
                let device_id = input
                    .get("device_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        self.settings()
                            .builtin_vision
                            .voice_cameras
                            .usb_device_id
                            .trim()
                            .to_owned()
                    });
                if device_id.is_empty() {
                    return Err(invalid(
                        "请先选择一台外置 USB 摄像头再测试（不会调用电脑内置摄像头）",
                    ));
                }

                // 仅此处由桌面主窗口显式测试按钮触发系统权限弹窗
                let mut perm = self.usb_camera_permission_status();
                if perm == CameraPermission::NotDetermined {
                    perm = self.usb_camera_request_permission_internal();
                    self.camera_runtime.invalidate_device_cache();
                }
                match perm {
                    CameraPermission::Authorized => {}
                    CameraPermission::Unsupported => {
                        return Err(CenterError::new(
                            "camera_unsupported_platform",
                            409,
                            "当前系统不支持原生外置 USB 摄像头采集",
                        ));
                    }
                    CameraPermission::NotDetermined
                    | CameraPermission::Denied
                    | CameraPermission::Restricted => {
                        return Err(CenterError::new(
                            "camera_permission_denied",
                            403,
                            "系统尚未授予 MOSS 摄像头权限，请在系统隐私设置中允许 MOSS 访问摄像头后重试",
                        ));
                    }
                }

                let cancel = AtomicBool::new(false);
                let frame = self.capture_usb_camera_frame_authorized_only(
                    &device_id,
                    USB_CAPTURE_TIMEOUT,
                    &cancel,
                )?;
                let data_url = format!(
                    "data:image/jpeg;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(&frame.jpeg_bytes)
                );
                Ok(json!({
                    "ok": true,
                    "source": frame.source,
                    "permission": permission_str(perm),
                    "device_name": frame.device_name,
                    "width": frame.width,
                    "height": frame.height,
                    "bytes": frame.jpeg_bytes.len(),
                    "elapsed_ms": frame.capture_ms,
                    "data_url": data_url,
                }))
            }
            _ => Err(invalid("摄像头来源只能是 usb 或 lan")),
        }
    }
}

#[cfg(test)]
mod camera_host_tests {
    use super::*;
    use moss_local_camera::CapturedFrame;
    use std::sync::atomic::AtomicUsize;

    fn test_host_and_builtin() -> (
        tempfile::TempDir,
        Arc<laser_host::HostApplication>,
        Arc<BuiltinVoice>,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = super::super::init(Some(Arc::clone(&host))).0.unwrap();
        (temp, host, builtin)
    }

    #[test]
    fn desktop_camera_host_availability_enforces_external_usb_permission_and_cache() {
        let (_temp, host, builtin) = test_host_and_builtin();
        let list_calls = Arc::new(AtomicUsize::new(0));
        let perm_state = Arc::new(Mutex::new(CameraPermission::NotDetermined));

        let list_calls_bg = list_calls.clone();
        let perm_bg = perm_state.clone();
        let cam = DesktopCameraHost::with_usb_backend(
            host,
            builtin.camera_runtime.clone(),
            builtin.voice_cameras_policy_provider(),
            builtin.diagnostics.clone(),
            UsbCameraBackend {
                permission_status: Arc::new(move || *perm_bg.lock().unwrap()),
                list_devices: Arc::new(move || {
                    list_calls_bg.fetch_add(1, Ordering::SeqCst);
                    Ok(vec![
                        LocalCameraDevice {
                            id: "builtin-facetime".into(),
                            name: "FaceTime HD Camera".into(),
                            kind: CameraDeviceKind::BuiltinOrVirtual,
                            transport_detail: Some("bltn".into()),
                        },
                        LocalCameraDevice {
                            id: "usb-c920".into(),
                            name: "HD Pro Webcam C920".into(),
                            kind: CameraDeviceKind::ExternalUsb,
                            transport_detail: Some("usb".into()),
                        },
                    ])
                }),
                capture_jpeg: Arc::new(|_, _, _, _| Err(CameraError::DeviceNotFound)),
            },
        );

        let usb_policy = VoiceCamerasPolicy {
            lan_enabled: true,
            usb_enabled: true,
            usb_device_id: "usb-c920".into(),
            ..VoiceCamerasPolicy::default()
        };

        // 1. 权限未决定时 usb_available=false 且绝不触发 list_devices / 弹窗；LAN 未配置返回原因不含敏感信息
        let avail_not_det = cam.availability(&usb_policy);
        assert!(!avail_not_det.lan_available);
        assert!(
            avail_not_det
                .lan_reason
                .as_deref()
                .is_some_and(|r| r.contains("尚未配置"))
        );
        assert!(!avail_not_det.usb_available);
        assert_eq!(list_calls.load(Ordering::SeqCst), 0);

        // 2. 权限已授权：命中 ExternalUsb 返回 true，并命中 2s 缓存（二次调用不再重复枚举）
        *perm_state.lock().unwrap() = CameraPermission::Authorized;
        let avail_ok = cam.availability(&usb_policy);
        assert!(avail_ok.usb_available);
        assert!(avail_ok.usb_reason.is_none());
        let avail_cached = cam.availability(&usb_policy);
        assert!(avail_cached.usb_available);
        assert_eq!(
            list_calls.load(Ordering::SeqCst),
            1,
            "2s 内应命中只读设备列表缓存"
        );

        // 3. 指向电脑内置镜头：强制 usb_available=false
        let builtin_policy = VoiceCamerasPolicy {
            usb_enabled: true,
            usb_device_id: "builtin-facetime".into(),
            ..VoiceCamerasPolicy::default()
        };
        let avail_builtin = cam.availability(&builtin_policy);
        assert!(!avail_builtin.usb_available);
        assert!(
            avail_builtin
                .usb_reason
                .as_deref()
                .is_some_and(|r| r.contains("内置"))
        );

        // 4. usb_device_id 未连接：绝不回退默认镜头
        let missing_policy = VoiceCamerasPolicy {
            usb_enabled: true,
            usb_device_id: "usb-unplugged".into(),
            ..VoiceCamerasPolicy::default()
        };
        let avail_missing = cam.availability(&missing_policy);
        assert!(!avail_missing.usb_available);

        // 5. 已打开但还没绑定：插着外置的也不可用，只说还没确认；没授权时说权限，不说“等插上”
        let unbound = VoiceCamerasPolicy {
            usb_enabled: true,
            ..VoiceCamerasPolicy::default()
        };
        let reason_of = |policy: &VoiceCamerasPolicy| {
            let avail = cam.availability(policy);
            assert!(!avail.usb_available);
            avail.usb_reason.unwrap()
        };
        assert!(reason_of(&unbound).contains("还没确认"));
        *perm_state.lock().unwrap() = CameraPermission::Denied;
        assert!(reason_of(&unbound).contains("权限被拒绝"));
        *perm_state.lock().unwrap() = CameraPermission::Unsupported;
        assert!(reason_of(&unbound).contains("不支持"));
        // 没插任何外置：说还没插上
        *perm_state.lock().unwrap() = CameraPermission::Authorized;
        *cam.runtime.device_cache.lock().unwrap() = Some(CachedDeviceList {
            captured_at: Instant::now(),
            devices: Vec::new(),
        });
        assert!(reason_of(&unbound).contains("还没插上"));
    }

    #[test]
    fn desktop_camera_host_usb_capture_enforces_try_lock_permission_builtin_block_and_cancel() {
        let (_temp, host, builtin) = test_host_and_builtin();
        let entered_capture = Arc::new(AtomicBool::new(false));
        let capture_saw_cancel = Arc::new(AtomicBool::new(false));
        let release_capture = Arc::new(AtomicBool::new(false));

        let entered_bg = entered_capture.clone();
        let saw_cancel_bg = capture_saw_cancel.clone();
        let release_bg = release_capture.clone();
        let cam = Arc::new(DesktopCameraHost::with_usb_backend(
            host,
            builtin.camera_runtime.clone(),
            Arc::new(|| VoiceCamerasPolicy {
                usb_enabled: true,
                usb_device_id: "usb-ext-1".into(),
                ..VoiceCamerasPolicy::default()
            }),
            builtin.diagnostics.clone(),
            UsbCameraBackend {
                permission_status: Arc::new(|| CameraPermission::Authorized),
                list_devices: Arc::new(|| {
                    Ok(vec![
                        LocalCameraDevice {
                            id: "builtin-cam".into(),
                            name: "FaceTime HD".into(),
                            kind: CameraDeviceKind::BuiltinOrVirtual,
                            transport_detail: None,
                        },
                        LocalCameraDevice {
                            id: "usb-ext-1".into(),
                            name: "Logitech C920".into(),
                            kind: CameraDeviceKind::ExternalUsb,
                            transport_detail: Some("usb".into()),
                        },
                    ])
                }),
                capture_jpeg: Arc::new(move |id, _edge, _budget, cancel| {
                    assert_eq!(id, "usb-ext-1");
                    entered_bg.store(true, Ordering::Release);
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while !release_bg.load(Ordering::Acquire) && Instant::now() < deadline {
                        if cancel.load(Ordering::Acquire) {
                            saw_cancel_bg.store(true, Ordering::Release);
                            return Err(CameraError::Cancelled);
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Ok(CapturedFrame {
                        jpeg_bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
                        width: 640,
                        height: 480,
                    })
                }),
            },
        ));

        // 1. 尝试抓拍内置镜头：直接 BuiltInForbidden
        let err_builtin = crate::block_on(cam.capture(
            HostCameraKind::Usb,
            &VoiceCamerasPolicy {
                usb_enabled: true,
                usb_device_id: "builtin-cam".into(),
                ..VoiceCamerasPolicy::default()
            },
            Duration::from_secs(2),
            Arc::new(AtomicBool::new(false)),
        ))
        .unwrap_err();
        assert_eq!(err_builtin, HostCameraError::BuiltInForbidden);

        // 2. 并发 try_lock 忙立即返回 Busy，不排队等待；同时验证取消信号 <=20ms 传递
        let cam_first = cam.clone();
        let cancel_first = Arc::new(AtomicBool::new(false));
        let cancel_first_bg = cancel_first.clone();
        let first_handle = std::thread::spawn(move || {
            crate::block_on(cam_first.capture(
                HostCameraKind::Usb,
                &VoiceCamerasPolicy {
                    usb_enabled: true,
                    usb_device_id: "usb-ext-1".into(),
                    ..VoiceCamerasPolicy::default()
                },
                Duration::from_secs(2),
                cancel_first_bg,
            ))
        });
        let wait_enter = Instant::now() + Duration::from_secs(1);
        while !entered_capture.load(Ordering::Acquire) {
            assert!(Instant::now() < wait_enter, "等待进入第一次 USB 抓拍超时");
            std::thread::sleep(Duration::from_millis(5));
        }

        let err_busy = crate::block_on(cam.capture(
            HostCameraKind::Usb,
            &VoiceCamerasPolicy {
                usb_enabled: true,
                usb_device_id: "usb-ext-1".into(),
                ..VoiceCamerasPolicy::default()
            },
            Duration::from_secs(2),
            Arc::new(AtomicBool::new(false)),
        ))
        .unwrap_err();
        assert_eq!(
            err_busy,
            HostCameraError::Busy,
            "并发 USB 抓拍必须立即返回 Busy"
        );

        // 置位外层取消信号，确认桥接器迅速唤醒底层采集并退出
        let cancel_at = Instant::now();
        cancel_first.store(true, Ordering::Release);
        let first_res = first_handle.join().unwrap();
        assert!(first_res.is_err());
        assert!(capture_saw_cancel.load(Ordering::Acquire));
        assert!(
            cancel_at.elapsed() < Duration::from_millis(300),
            "取消信号应迅速送达阻塞采集"
        );

        // 3. 正常成功抓拍写入脱敏诊断事件与最近抓拍摘要
        release_capture.store(true, Ordering::Release);
        let frame = crate::block_on(cam.capture(
            HostCameraKind::Usb,
            &VoiceCamerasPolicy {
                usb_enabled: true,
                usb_device_id: "usb-ext-1".into(),
                ..VoiceCamerasPolicy::default()
            },
            Duration::from_secs(2),
            Arc::new(AtomicBool::new(false)),
        ))
        .unwrap();
        assert_eq!(frame.width, 640);
        assert_eq!(frame.height, 480);
        let summary = builtin.camera_runtime.last_capture_json();
        assert_eq!(summary["source_tag"], "voice_usb");
        assert_eq!(summary["device_name"], "Logitech C920");
        assert_eq!(builtin.camera_runtime.capture_count(), 1);

        // 4. 停服取消标志置位后，即使外层 cancel=false 也立刻拒绝采集
        builtin.camera_runtime.signal_cancel();
        let err_shutdown = crate::block_on(cam.capture(
            HostCameraKind::Usb,
            &VoiceCamerasPolicy {
                usb_enabled: true,
                usb_device_id: "usb-ext-1".into(),
                ..VoiceCamerasPolicy::default()
            },
            Duration::from_secs(2),
            Arc::new(AtomicBool::new(false)),
        ))
        .unwrap_err();
        assert_eq!(
            err_shutdown,
            HostCameraError::Unavailable("抓拍已取消".into())
        );
    }

    /// 摄像头页只提交改动的那几项：留图、来源和其他摄像头设置都不动；
    /// 看图模型不可用时也能开关摄像头，用户问到时由语音说明原因。
    #[test]
    fn camera_only_save_touches_nothing_else_and_can_always_revoke() {
        let (_temp, _host, builtin) = test_host_and_builtin();
        moss_voice::settings::update_voice(&builtin.settings_file(), |s| {
            let vision = &mut s.builtin_vision;
            vision.source = Some(moss_voice::settings::VisionSource::Dedicated);
            vision.keep_in_history = true;
            vision.voice_cameras.lan_enabled = true;
            vision.voice_cameras.allowed_devices = vec!["dev-a".into()];
            Ok(())
        })
        .unwrap();

        // 专用云端视觉没绑定供应商，看图模型不可用；关掉摄像头仍然要成功
        builtin
            .vision_save(&json!({"voice_cameras": {"lan_enabled": false}}))
            .expect("模型不可用也要能关掉摄像头");
        let after = builtin.settings().builtin_vision;
        assert!(!after.voice_cameras.lan_enabled);
        assert!(after.keep_in_history);
        assert_eq!(
            after.source,
            Some(moss_voice::settings::VisionSource::Dedicated)
        );
        assert_eq!(after.voice_cameras.allowed_devices, vec!["dev-a"]);

        // 夹带别的字段一律不写
        let before = std::fs::read(builtin.settings_file()).unwrap();
        for bad in [
            json!({"voice_cameras": {}, "keep_in_history": true}),
            json!({"voice_cameras": {"url": "x"}}),
            json!({"voice_cameras": null}),
        ] {
            let err = builtin.vision_save(&bad).unwrap_err();
            assert_eq!(err.code, "vision_invalid", "{bad}");
        }
        assert_eq!(std::fs::read(builtin.settings_file()).unwrap(), before);

        // 还没插 USB 摄像头也能先打开，一直算不可用，别的摄像头设置不动
        builtin
            .vision_save(&json!({"voice_cameras": {"usb_enabled": true}}))
            .expect("没选设备也能先打开");
        let waiting = builtin.settings().builtin_vision.voice_cameras;
        assert!(waiting.usb_enabled && waiting.usb_device_id.is_empty());
        assert_eq!(waiting.allowed_devices, vec!["dev-a"]);
    }

    #[test]
    fn voice_cameras_save_validation_and_tool_disabled_linkage() {
        let (_temp, host, builtin) = test_host_and_builtin();

        // 1. usb_enabled=true 但未选设备 -> 能保存（等插上后确认），不留没有编号的名字
        let waiting = validate_and_normalize_voice_cameras(
            BuiltinVoiceCameras {
                usb_enabled: true,
                usb_device_id: "   ".into(),
                usb_device_name: "旧名字".into(),
                ..BuiltinVoiceCameras::default()
            },
            || Ok(Vec::new()),
        )
        .unwrap();
        assert!(waiting.usb_enabled && waiting.usb_device_id.is_empty());
        assert_eq!(waiting.usb_device_name, "");

        // 2. usb_enabled=true 且指向内置镜头 -> 拒绝
        let err_builtin = validate_and_normalize_voice_cameras(
            BuiltinVoiceCameras {
                usb_enabled: true,
                usb_device_id: "builtin-0".into(),
                ..BuiltinVoiceCameras::default()
            },
            || {
                Ok(vec![LocalCameraDevice {
                    id: "builtin-0".into(),
                    name: "FaceTime HD".into(),
                    kind: CameraDeviceKind::BuiltinOrVirtual,
                    transport_detail: None,
                }])
            },
        )
        .unwrap_err();
        assert_eq!(err_builtin.code, "vision_invalid");

        // 3. priority_order 去重、allowed_devices 去重去空、超 32 拒绝
        let ok = validate_and_normalize_voice_cameras(
            BuiltinVoiceCameras {
                lan_enabled: true,
                usb_enabled: true,
                usb_device_id: "usb-1".into(),
                usb_device_name: "".into(),
                default_source: VoiceCameraDefault::Usb,
                auto_fallback_unavailable: true,
                priority_order: vec![
                    VoiceCameraSource::Usb,
                    VoiceCameraSource::Lan,
                    VoiceCameraSource::Usb,
                ],
                allowed_devices: vec![" dev-a ".into(), "".into(), "dev-a".into(), "dev-b".into()],
            },
            || {
                Ok(vec![LocalCameraDevice {
                    id: "usb-1".into(),
                    name: "Logitech C920".into(),
                    kind: CameraDeviceKind::ExternalUsb,
                    transport_detail: Some("usb".into()),
                }])
            },
        )
        .unwrap();
        assert_eq!(ok.usb_device_name, "Logitech C920");
        assert_eq!(
            ok.priority_order,
            vec![VoiceCameraSource::Usb, VoiceCameraSource::Lan]
        );
        assert_eq!(ok.allowed_devices, vec!["dev-a", "dev-b"]);

        let too_many: Vec<String> = (0..33).map(|i| format!("dev-{i}")).collect();
        let err_many = validate_and_normalize_voice_cameras(
            BuiltinVoiceCameras {
                allowed_devices: too_many,
                ..BuiltinVoiceCameras::default()
            },
            || Ok(Vec::new()),
        )
        .unwrap_err();
        assert_eq!(err_many.code, "vision_invalid");

        // 4. CameraTools 接入 base_tool_executor：没有主机摄像头也一直给大模型；用户关掉工具后隐藏
        let exec = builtin.base_tool_executor().unwrap();
        assert!(
            exec.tools().iter().any(|t| t.name == CAMERA_LOOK_TOOL_NAME),
            "没允许任何主机摄像头时也要给看图工具，由它说明原因"
        );
        host.api_service
            .set_disabled_tools([CAMERA_LOOK_TOOL_NAME.to_owned()]);
        assert!(
            !exec.tools().iter().any(|t| t.name == CAMERA_LOOK_TOOL_NAME),
            "在 mcp_disabled_tools 关闭 camera_look_tool 后必须立即隐藏"
        );
    }

    #[test]
    fn in_flight_capture_is_invalidated_when_config_epoch_or_policy_changes_mid_capture() {
        let (_temp, host, builtin) = test_host_and_builtin();
        let entered = Arc::new(AtomicBool::new(false));
        let proceed = Arc::new(AtomicBool::new(false));
        let policy_on = Arc::new(AtomicBool::new(true));

        let entered_bg = entered.clone();
        let proceed_bg = proceed.clone();
        let policy_on_bg = policy_on.clone();
        let cam = Arc::new(DesktopCameraHost::with_usb_backend(
            host,
            builtin.camera_runtime.clone(),
            Arc::new(move || VoiceCamerasPolicy {
                usb_enabled: policy_on_bg.load(Ordering::Acquire),
                usb_device_id: "usb-slow".into(),
                ..VoiceCamerasPolicy::default()
            }),
            builtin.diagnostics.clone(),
            UsbCameraBackend {
                permission_status: Arc::new(|| CameraPermission::Authorized),
                list_devices: Arc::new(|| {
                    Ok(vec![LocalCameraDevice {
                        id: "usb-slow".into(),
                        name: "Slow External Cam".into(),
                        kind: CameraDeviceKind::ExternalUsb,
                        transport_detail: Some("usb".into()),
                    }])
                }),
                capture_jpeg: Arc::new(move |_, _, _, _| {
                    entered_bg.store(true, Ordering::Release);
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while !proceed_bg.load(Ordering::Acquire) && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Ok(CapturedFrame {
                        jpeg_bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
                        width: 640,
                        height: 480,
                    })
                }),
            },
        ));

        let cam_bg = cam.clone();
        let handle = std::thread::spawn(move || {
            crate::block_on(cam_bg.capture(
                HostCameraKind::Usb,
                &VoiceCamerasPolicy {
                    usb_enabled: true,
                    usb_device_id: "usb-slow".into(),
                    ..VoiceCamerasPolicy::default()
                },
                Duration::from_secs(2),
                Arc::new(AtomicBool::new(false)),
            ))
        });

        let wait_enter = Instant::now() + Duration::from_secs(1);
        while !entered.load(Ordering::Acquire) {
            assert!(Instant::now() < wait_enter, "等待进入慢抓拍超时");
            std::thread::sleep(Duration::from_millis(5));
        }

        // 抓拍途中变更配置代次并关闭开关，放行底层硬件返回后必须立即作废该帧
        builtin.camera_runtime.bump_config_epoch();
        policy_on.store(false, Ordering::Release);
        proceed.store(true, Ordering::Release);

        let err = handle.join().unwrap().unwrap_err();
        assert_eq!(
            err,
            HostCameraError::Unavailable("摄像头设置已更改，本次抓拍已作废".into())
        );
        assert_eq!(
            builtin.camera_runtime.capture_count(),
            0,
            "作废帧绝不得递增 capture_count 误触发通知"
        );
        assert_eq!(
            builtin.camera_runtime.last_capture_json(),
            Value::Null,
            "作废帧绝不得写入 last_capture 摘要"
        );
    }

    #[test]
    fn vision_save_omitting_voice_cameras_preserves_existing_and_toggle_clears_last_capture() {
        let (_temp, _host, builtin) = test_host_and_builtin();

        // 1. 先保存一套 voice_cameras 配置
        builtin
            .vision_save(&json!({
                "settings": {
                    "source": "auto",
                    "url": "",
                    "model": "",
                    "use_dialog_llm": false,
                    "keep_in_history": false,
                    "local_model": "",
                    "voice_cameras": {
                        "lan_enabled": true,
                        "usb_enabled": false,
                        "usb_device_id": "usb-saved-1",
                        "usb_device_name": "保存的外置镜头",
                        "default_source": "lan",
                        "auto_fallback_unavailable": true,
                        "priority_order": ["lan", "usb"],
                        "allowed_devices": ["dev-alpha"]
                    }
                },
                "key": { "action": "keep" }
            }))
            .unwrap();

        // 2. 再次调用 vision_save 但完全省略 voice_cameras：必须原样保留已存配置
        let preserved = builtin
            .vision_save(&json!({
                "settings": {
                    "source": "auto",
                    "url": "",
                    "model": "",
                    "use_dialog_llm": false,
                    "keep_in_history": false,
                    "local_model": ""
                },
                "key": { "action": "keep" }
            }))
            .unwrap();
        assert_eq!(preserved["voice_cameras"]["lan_enabled"], true);
        assert_eq!(preserved["voice_cameras"]["usb_device_id"], "usb-saved-1");
        assert_eq!(preserved["voice_cameras"]["default_source"], "lan");
        assert_eq!(
            preserved["voice_cameras"]["allowed_devices"],
            json!(["dev-alpha"])
        );

        // 3. 写入一条最近抓拍摘要，随后关闭 lan_enabled 或修改 allowed_devices：摘要必须被清空，且 status 透出 host_capture_count
        builtin.camera_runtime.record_capture(
            HostCameraKind::Lan,
            &HostCameraFrame {
                kind: HostCameraKind::Lan,
                mime: "image/jpeg".into(),
                bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
                width: 320,
                height: 240,
                capture_ms: 15,
            },
            "局域网摄像头".into(),
        );
        assert_eq!(builtin.camera_runtime.capture_count(), 1);
        assert_eq!(
            builtin.status_with_options(true)["host_capture_count"],
            1,
            "lite=true 状态应透出纯内存 host_capture_count"
        );
        assert!(builtin.vision_status()["last_host_frame"].is_object());

        let after_disable = builtin
            .vision_save(&json!({
                "settings": {
                    "source": "auto",
                    "url": "",
                    "model": "",
                    "use_dialog_llm": false,
                    "keep_in_history": false,
                    "local_model": "",
                    "voice_cameras": {
                        "lan_enabled": false,
                        "usb_enabled": false,
                        "usb_device_id": "usb-saved-1",
                        "default_source": "ask",
                        "auto_fallback_unavailable": false,
                        "priority_order": [],
                        "allowed_devices": []
                    }
                },
                "key": { "action": "keep" }
            }))
            .unwrap();
        assert_eq!(
            after_disable["last_host_frame"],
            Value::Null,
            "关闭摄像头授权后 last_host_frame 必须清空"
        );
    }

    #[test]
    fn vision_save_persists_voice_cameras_and_bumps_auth_generation() {
        let (_temp, _host, builtin) = test_host_and_builtin();
        let initial_status = builtin.vision_status();
        assert_eq!(initial_status["voice_cameras"]["lan_enabled"], false);
        assert_eq!(initial_status["voice_cameras"]["usb_enabled"], false);
        assert!(initial_status["lan_status"].is_object());
        assert!(initial_status["usb_permission"].is_string());

        let gen_before = builtin.vision_auth_tracker.current_generation_for(
            super::super::vision::VisionAuthFingerprint {
                keep_in_history: false,
                source_mode: "auto",
                active_kind: "inactive",
                vision_target: String::new(),
                dialog_target: String::new(),
                voice_cameras: voice_cameras_fingerprint_text(
                    &BuiltinVoiceCameras::default(),
                    false,
                ),
            },
        );

        let saved = builtin
            .vision_save(&json!({
                "settings": {
                    "source": "auto",
                    "url": "",
                    "model": "",
                    "use_dialog_llm": false,
                    "keep_in_history": false,
                    "local_model": "",
                    "voice_cameras": {
                        "lan_enabled": true,
                        "usb_enabled": false,
                        "default_source": "lan",
                        "auto_fallback_unavailable": false,
                        "priority_order": ["lan", "xiaozhi", "lan"],
                        "allowed_devices": [" dev-1 ", "", "dev-1"]
                    }
                },
                "key": { "action": "keep" }
            }))
            .unwrap();
        assert_eq!(saved["voice_cameras"]["lan_enabled"], true);
        assert_eq!(saved["voice_cameras"]["default_source"], "lan");
        assert_eq!(
            saved["voice_cameras"]["priority_order"],
            json!(["lan", "xiaozhi"])
        );
        assert_eq!(saved["voice_cameras"]["allowed_devices"], json!(["dev-1"]));
        assert_eq!(saved["settings"]["voice_cameras"]["lan_enabled"], true);

        let gen_after = builtin.vision_auth_tracker.current_generation_for(
            super::super::vision::VisionAuthFingerprint {
                keep_in_history: false,
                source_mode: "auto",
                active_kind: "inactive",
                vision_target: String::new(),
                dialog_target: String::new(),
                voice_cameras: voice_cameras_fingerprint_text(
                    &builtin.settings().builtin_vision.voice_cameras,
                    false,
                ),
            },
        );
        assert!(
            gen_after > gen_before,
            "voice_cameras 变更必须严格推进 VisionAuthTracker 代次"
        );
    }
}
