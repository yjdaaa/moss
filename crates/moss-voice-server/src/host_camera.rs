//! 主机摄像头（局域网 MJPEG + 仅外置 USB 摄像头）接口、策略与 `camera_look_tool` 工具包装（n235）。
//!
//! 严格遵循分层门禁：`moss-voice-server` 不依赖 `laser-api`、`moss-local-camera` 或 Tauri；
//! 宿主在 Phase 2 实现 [`HostCameraSource`] 并挂载到 [`crate::ServerConfig::camera_capture`] 与 [`CameraTools`]。
//!
//! 安全与隐私不变量：
//! - 绝不调用电脑内置摄像头或虚拟摄像头，仅允许用户显式选定的外置 USB 摄像头；
//! - 主机摄像头图像全程纯内存，绝不落盘、绝不进 `ProcessTrace` 附件；
//! - `camera_look_tool` 的 `trusted_read_only` 恒为 `false`，绝不转后台；
//! - 当 `lan_enabled == false && usb_enabled == false` 时不暴露 `camera_look_tool`，保持零回归现状。

use std::sync::Arc;
use std::time::Duration;

use moss_voice_providers::{BoxFuture, ToolSpec};
use serde_json::{Value, json};

use crate::conversation::{
    CameraDefaultSource, CameraRoutePolicy, CameraSource, ToolContext, ToolExecutor, ToolOutcome,
};
use crate::tools::ToolHostResult;

/// 统一语音看图工具名（开启局域网或外置 USB 摄像头后暴露给模型，替代 `device__self_camera_take_photo`）。
pub const CAMERA_LOOK_TOOL_NAME: &str = "camera_look_tool";

/// 外置 USB 摄像头抓拍超时预算（5 秒，n235）。
pub const USB_CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);
/// 局域网 MJPEG 摄像头抓拍超时预算（6 秒，n235）。
pub const LAN_CAPTURE_TIMEOUT: Duration = Duration::from_secs(6);
/// 主机摄像头视觉模型推理超时预算（26 秒，对齐 `OpenAiVision` 总超时，n235）。
pub const HOST_VISION_TIMEOUT: Duration = Duration::from_secs(26);
/// 摄像头工具独立总超时预算（采集 6s + 视觉 26s + 余量 1s = 33s，不改其他工具通用 30s 超时，n235）。
pub const CAMERA_TOOL_TIMEOUT: Duration = Duration::from_secs(33);

/// 主机侧摄像头种类（仅局域网与外置 USB，绝不含电脑内置摄像头）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostCameraKind {
    Lan,
    Usb,
}

impl HostCameraKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lan => "lan",
            Self::Usb => "usb",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Lan => "局域网摄像头",
            Self::Usb => "外置 USB 摄像头",
        }
    }

    pub fn capture_timeout(self) -> Duration {
        match self {
            Self::Lan => LAN_CAPTURE_TIMEOUT,
            Self::Usb => USB_CAPTURE_TIMEOUT,
        }
    }

    pub fn into_camera_source(self) -> CameraSource {
        match self {
            Self::Lan => CameraSource::Lan,
            Self::Usb => CameraSource::Usb,
        }
    }

    pub fn from_camera_source(source: CameraSource) -> Option<Self> {
        match source {
            CameraSource::Xiaozhi => None,
            CameraSource::Lan => Some(Self::Lan),
            CameraSource::Usb => Some(Self::Usb),
        }
    }

    pub fn preview_source_tag(self) -> &'static str {
        match self {
            Self::Lan => "voice_lan",
            Self::Usb => "voice_usb",
        }
    }
}

/// 主机摄像头按需抓拍的一帧纯内存图像（绝不落盘）。
#[derive(Debug, Clone)]
pub struct HostCameraFrame {
    pub kind: HostCameraKind,
    pub mime: String,
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// 采集耗时（毫秒）。
    pub capture_ms: u64,
}

/// 主机摄像头采集失败原因（封闭枚举，不含 URL、IP、凭据或 USB 硬件 ID）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostCameraError {
    /// 对应主机摄像头开关未开启。
    Disabled,
    /// 局域网未填地址，或未在桌面端选定具体外置 USB 摄像头。
    NotConfigured,
    /// 已选定的外置 USB 摄像头当前未连接或已拔出（绝不回退电脑内置摄像头）。
    DeviceNotFound,
    /// 检测到目标为电脑内置或虚拟摄像头，按硬规则拒绝。
    BuiltInForbidden,
    /// 系统未授权摄像头权限（语音路径绝不弹系统授权框，需在主窗口测试抓拍触发）。
    PermissionDenied,
    /// 摄像头正忙或已被其他程序独占。
    Busy,
    /// 采集超过预算（USB 5s / LAN 6s）。
    Timeout,
    /// 无法连接或读取画面（仅限脱敏短原因，不含 URL/IP/凭据/硬件 ID）。
    Unavailable(String),
    /// 抓回数据不是合法 JPEG / PNG 图像。
    InvalidFrame,
}

impl HostCameraError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Disabled => "camera_disabled",
            Self::NotConfigured => "camera_not_configured",
            Self::DeviceNotFound => "camera_device_not_found",
            Self::BuiltInForbidden => "camera_builtin_forbidden",
            Self::PermissionDenied => "camera_permission_denied",
            Self::Busy => "camera_busy",
            Self::Timeout => "camera_capture_timeout",
            Self::Unavailable(_) => "camera_unavailable",
            Self::InvalidFrame => "camera_invalid_frame",
        }
    }

    pub fn to_spoken_zh(&self, kind: HostCameraKind) -> String {
        let label = kind.label_zh();
        match self {
            Self::Disabled => {
                format!("{label}当前未开启，请在电脑 MOSS 语音中心的视觉理解设置里打开后再试。")
            }
            Self::NotConfigured => match kind {
                HostCameraKind::Lan => {
                    "局域网摄像头还没有配置地址，请先在电脑 MOSS 的摄像头页面配置并连通后再试。"
                        .to_owned()
                }
                HostCameraKind::Usb => {
                    "还没有在电脑 MOSS 语音中心选定外置 USB 摄像头，请先选定一台外置 USB 摄像头后再试（不会调用电脑内置摄像头）。"
                        .to_owned()
                }
            },
            Self::DeviceNotFound => match kind {
                HostCameraKind::Lan => {
                    "局域网摄像头当前连不上，请检查供电和局域网连接后再试。".to_owned()
                }
                HostCameraKind::Usb => {
                    "选定的外置 USB 摄像头当前未连接，请检查 USB 接口后再试（不会改用电脑内置摄像头）。"
                        .to_owned()
                }
            },
            Self::BuiltInForbidden => {
                "禁止调用电脑内置或虚拟摄像头，请在电脑 MOSS 语音中心重新选择一台外置 USB 摄像头。"
                    .to_owned()
            }
            Self::PermissionDenied => {
                "系统还没有给 MOSS 授权外置 USB 摄像头权限，请先在电脑 MOSS 语音中心点击测试拍一张完成授权。"
                    .to_owned()
            }
            Self::Busy => format!("{label}当前正忙，请稍后再试。"),
            Self::Timeout => format!("{label}抓拍超时，没有在规定时间内拿到画面，请检查设备后再试。"),
            Self::Unavailable(reason) => {
                let clean = reason.trim();
                if clean.is_empty() {
                    format!("{label}当前无法获取画面，请检查设备状态后再试。")
                } else {
                    format!("{label}获取画面失败：{clean}。")
                }
            }
            Self::InvalidFrame => format!("{label}传回的画面数据无效，请稍后再试。"),
        }
    }
}

/// 主机摄像头实时可用性快照（每次选源调用当刻重算，不做跨轮陈旧缓存）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostCameraAvailability {
    pub lan_available: bool,
    pub lan_reason: Option<String>,
    pub usb_available: bool,
    pub usb_reason: Option<String>,
}

/// 语音多源摄像头运行策略（由宿主从 `moss_voice::settings::BuiltinVoiceCameras` 实时投影）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoiceCamerasPolicy {
    pub lan_enabled: bool,
    pub usb_enabled: bool,
    /// 用户显式选定的外置 USB 摄像头标识（留空表示未选定）。
    pub usb_device_id: String,
    /// 外置 USB 摄像头展示名称（可选，不含敏感硬件序列）。
    pub usb_device_name: String,
    pub default_source: CameraDefaultSource,
    pub auto_fallback_unavailable: bool,
    pub priority_order: Vec<CameraSource>,
    /// 允许调用主机摄像头的小智设备白名单；空表示允许所有已允许的小智设备。
    pub allowed_devices: Vec<String>,
}

impl VoiceCamerasPolicy {
    pub fn any_host_camera_enabled(&self) -> bool {
        self.lan_enabled || self.usb_enabled
    }

    pub fn allows_device(&self, device_id: &str) -> bool {
        let mut has_non_empty = false;
        let target = device_id.trim();
        for entry in &self.allowed_devices {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                continue;
            }
            has_non_empty = true;
            if trimmed == target {
                return true;
            }
        }
        !has_non_empty
    }

    pub fn route_policy(&self) -> CameraRoutePolicy {
        let mut dedup_priority = Vec::with_capacity(self.priority_order.len());
        for &src in &self.priority_order {
            if !dedup_priority.contains(&src) {
                dedup_priority.push(src);
            }
        }
        CameraRoutePolicy {
            default_source: self.default_source,
            auto_fallback_unavailable: self.auto_fallback_unavailable,
            priority_order: dedup_priority,
        }
    }
}

/// 实时读取最新 [`VoiceCamerasPolicy`] 的回调（支持桌面改设置后下一轮立即生效，无需重启服务）。
pub type VoiceCamerasPolicyProvider = Arc<dyn Fn() -> VoiceCamerasPolicy + Send + Sync>;

/// 宿主注入的主机摄像头采集接口（局域网 MJPEG + 仅外置 USB 摄像头）。
pub trait HostCameraSource: Send + Sync {
    /// 调用当刻重算局域网与外置 USB 摄像头是否真正可用。
    ///
    /// 实现须遵守：
    /// - `usb_available` 仅当 `policy.usb_enabled` 且 `policy.usb_device_id` 非空、且对应设备为已连接的外置 USB 摄像头（非内置/虚拟）时为 `true`；
    /// - 语音路径绝不调用系统权限弹窗（如 macOS `requestAccess`）。
    fn availability(&self, policy: &VoiceCamerasPolicy) -> HostCameraAvailability;

    /// 从指定主机摄像头按需抓拍 1 帧纯内存图像，受 `timeout` 预算约束（USB 5s / LAN 6s）；
    /// 当外层超时或对话轮次被打断丢弃 future 时，`cancel` 会经 RAII 守卫立即置 `true`，
    /// 实现须轮询或监听 `cancel` 尽快中断底层阻塞采集并释放摄像头/流占用。
    fn capture<'a>(
        &'a self,
        kind: HostCameraKind,
        policy: &'a VoiceCamerasPolicy,
        timeout: Duration,
        cancel: Arc<std::sync::atomic::AtomicBool>,
    ) -> BoxFuture<'a, Result<HostCameraFrame, HostCameraError>>;
}

/// 挂载到 [`crate::ServerConfig::camera_capture`] 的主机摄像头配置包。
#[derive(Clone)]
pub struct CameraCapture {
    pub source: Arc<dyn HostCameraSource>,
    pub policy: VoiceCamerasPolicyProvider,
}

impl CameraCapture {
    pub fn new(source: Arc<dyn HostCameraSource>, policy: VoiceCamerasPolicyProvider) -> Self {
        Self { source, policy }
    }
}

/// 统一语音看图工具定义（固定枚举 `auto|xiaozhi|lan|usb`，保护云端 Prefix Cache）。
pub fn camera_look_tool_spec() -> ToolSpec {
    ToolSpec {
        name: CAMERA_LOOK_TOOL_NAME.into(),
        description: "通过摄像头拍一张照片并识别画面内容。支持小智自带摄像头（xiaozhi）、局域网摄像头（lan）和外置 USB 摄像头（usb，不支持电脑内置摄像头）。用户未指定摄像头时传 auto，由系统按设置决定或口头询问；失败或不可用时不会在同一轮自动切换其他摄像头。"
            .into(),
        parameters: json!({
            "type": "object",
            "required": ["source", "question"],
            "properties": {
                "source": {
                    "type": "string",
                    "enum": ["auto", "xiaozhi", "lan", "usb"],
                    "description": "摄像头来源：auto（用户未点名时由系统决定）、xiaozhi（小智自带摄像头）、lan（局域网摄像头）、usb（外置 USB 摄像头，绝非电脑内置摄像头）"
                },
                "question": {
                    "type": "string",
                    "description": "想看画面里什么内容（用户没提具体问题就把原话或“看看画面里有什么”填进去）"
                }
            },
            "additionalProperties": false
        }),
    }
}

/// 在原有 [`ToolExecutor`] 之外按开关条件暴露 [`CAMERA_LOOK_TOOL_NAME`]。
///
/// - 当 `lan_enabled == false && usb_enabled == false` 时不暴露 `camera_look_tool`（零回归）；
/// - `trusted_read_only("camera_look_tool")` 恒为 `false`，绝不转后台查询；
/// - 执行必须经 `conversation/gate.rs` 结合当前设备 MCP、`CameraTurnLatch`、`SessionCameraSticky` 与会话撤权标记统一完成，
///   禁止经 `CameraTools::call` / `call_raw` 绕过门禁直接触发采集。
pub struct CameraTools {
    pub original: Arc<dyn ToolExecutor>,
    pub policy: VoiceCamerasPolicyProvider,
}

impl CameraTools {
    pub fn new(original: Arc<dyn ToolExecutor>, policy: VoiceCamerasPolicyProvider) -> Self {
        Self { original, policy }
    }
}

impl ToolExecutor for CameraTools {
    fn tools(&self) -> Vec<ToolSpec> {
        let mut list: Vec<ToolSpec> = self
            .original
            .tools()
            .into_iter()
            .filter(|tool| tool.name != CAMERA_LOOK_TOOL_NAME)
            .collect();
        if (self.policy)().any_host_camera_enabled() {
            list.push(camera_look_tool_spec());
        }
        list
    }

    fn trusted_read_only(&self, name: &str) -> bool {
        if name == CAMERA_LOOK_TOOL_NAME {
            false
        } else {
            self.original.trusted_read_only(name)
        }
    }

    fn call<'a>(
        &'a self,
        context: &'a ToolContext,
        name: &'a str,
        arguments: &'a str,
    ) -> BoxFuture<'a, ToolOutcome> {
        if name != CAMERA_LOOK_TOOL_NAME {
            return self.original.call(context, name, arguments);
        }
        // 与 call_raw 对齐：绝不新建空闩锁或绕过会话撤权直拍
        Box::pin(async {
            ToolOutcome::Reply("camera_look_tool 必须通过对话工具门禁执行".to_owned())
        })
    }

    fn call_raw<'a>(
        &'a self,
        context: &'a ToolContext,
        name: &'a str,
        arguments: &'a str,
    ) -> BoxFuture<'a, ToolHostResult> {
        if name == CAMERA_LOOK_TOOL_NAME {
            return Box::pin(async {
                ToolHostResult {
                    success: false,
                    result: "camera_look_tool 必须通过对话工具门禁执行".into(),
                    detail: None,
                }
            });
        }
        self.original.call_raw(context, name, arguments)
    }

    fn recent_workflows<'a>(&'a self, context: &'a ToolContext) -> BoxFuture<'a, Option<Value>> {
        self.original.recent_workflows(context)
    }

    fn has_active_laser_job<'a>(&'a self, context: &'a ToolContext) -> BoxFuture<'a, Option<bool>> {
        self.original.has_active_laser_job(context)
    }

    fn workflow_preview<'a>(
        &'a self,
        context: &'a ToolContext,
        workflow_id: &'a str,
    ) -> BoxFuture<'a, Option<Vec<u8>>> {
        self.original.workflow_preview(context, workflow_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::NoTools;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn camera_tools_zero_regression_when_host_cameras_disabled_and_never_trusted_read_only() {
        let lan_on = Arc::new(AtomicBool::new(false));
        let lan_flag = lan_on.clone();
        let policy: VoiceCamerasPolicyProvider = Arc::new(move || VoiceCamerasPolicy {
            lan_enabled: lan_flag.load(Ordering::Acquire),
            ..VoiceCamerasPolicy::default()
        });
        let tools = CameraTools::new(Arc::new(NoTools), policy);

        assert!(
            tools.tools().is_empty(),
            "默认开关全关时不暴露 camera_look_tool"
        );
        assert!(!tools.trusted_read_only(CAMERA_LOOK_TOOL_NAME));

        lan_on.store(true, Ordering::Release);
        let list = tools.tools();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, CAMERA_LOOK_TOOL_NAME);
        assert_eq!(
            list[0].parameters["properties"]["source"]["enum"],
            json!(["auto", "xiaozhi", "lan", "usb"])
        );
        assert!(list[0].description.contains("外置 USB 摄像头"));
        assert!(list[0].description.contains("不支持电脑内置摄像头"));
        assert!(!tools.trusted_read_only(CAMERA_LOOK_TOOL_NAME));

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let ctx = ToolContext {
            device_id: "dev-1".into(),
            session_id: "sess-1".into(),
        };
        let direct = rt.block_on(tools.call(&ctx, CAMERA_LOOK_TOOL_NAME, r#"{"source":"usb"}"#));
        assert_eq!(
            direct,
            ToolOutcome::Reply("camera_look_tool 必须通过对话工具门禁执行".to_owned()),
            "禁止绕过对话工具门禁直接经 CameraTools::call 采集"
        );
    }

    #[test]
    fn policy_allowed_devices_empty_allows_all_and_non_empty_enforces_whitelist() {
        let open = VoiceCamerasPolicy::default();
        assert!(open.allows_device("dev-a"));
        assert!(open.allows_device("dev-b"));

        let restricted = VoiceCamerasPolicy {
            allowed_devices: vec![" dev-a ".into(), "".into()],
            ..VoiceCamerasPolicy::default()
        };
        assert!(restricted.allows_device("dev-a"));
        assert!(!restricted.allows_device("dev-b"));
    }

    #[test]
    fn host_camera_error_spoken_messages_explicitly_reference_external_usb_and_never_suggest_builtin()
     {
        for err in [
            HostCameraError::Disabled,
            HostCameraError::NotConfigured,
            HostCameraError::DeviceNotFound,
            HostCameraError::BuiltInForbidden,
            HostCameraError::PermissionDenied,
            HostCameraError::Busy,
            HostCameraError::Timeout,
            HostCameraError::Unavailable("读帧中断".into()),
            HostCameraError::InvalidFrame,
        ] {
            let usb_msg = err.to_spoken_zh(HostCameraKind::Usb);
            assert!(
                usb_msg.contains("外置 USB 摄像头"),
                "USB 报错必须写明外置 USB 摄像头：{usb_msg}"
            );
            assert!(!err.code().is_empty());
        }
    }
}
