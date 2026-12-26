//! 局域网 MJPEG 摄像头代理模块：配置、凭据隔离、一次性会话、单活流与路由门禁（Phase 2 / r118）。
//!
//! 权限红线：
//! - 配置读取/保存/遗忘、会话创建、桌面开流与停流全部强制要求 `CallerContext::Desktop`（显式桌面主窗口，拒绝普通回环、局域网、语音、MCP、网关与审批）；
//! - 手机观看（`GET /api/camera/mjpeg/stream`）仅允许已配对 `CallerContext::Lan` 在桌面端显式开启本次分享且正在拉流时订阅（最多 1 台手机），绝不暴露地址与凭据，绝不自行启动上游；
//! - 所有 `/api/camera/mjpeg/*` 路由拒绝查询参数并列入 `UNTRACED_ROUTES`，避免地址或凭据进入过程记录。

pub(crate) mod endpoint;
pub(crate) mod multipart;
pub(crate) mod stream;

use std::io::Write;
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use self::endpoint::{
    CameraError, CameraNetworkPolicy, CameraScheme, ValidatedCameraEndpoint,
    validate_camera_endpoint,
};
use self::stream::{
    BasicCredentials, CameraMjpegHub, ClaimedDesktopStart, DESKTOP_MIN_FRAME_INTERVAL,
    FrameWaitOutcome, LAN_MIN_FRAME_INTERVAL, LanStreamGuard, SLOW_CLIENT_WRITE_TIMEOUT,
};
use crate::http::{
    RawHttpResponse, failure, header_value, http_json, parse_content_length, request_head, success,
};
use crate::server::{is_tcp_peer_closed, missing_host_rejection, write_http_response_vectored};
use crate::{ApiService, caller_context_for, is_allowed_loopback_host, is_allowed_origin};

pub(crate) const CAMERA_MJPEG_SETTINGS_KEY: &str = "camera_mjpeg";
pub(crate) const CAMERA_MJPEG_SECRET_KEY: &str = "camera.mjpeg.basic.v1";
pub(crate) const CAMERA_CONTROL_BODY_LIMIT: usize = 4 * 1024;
const MAX_USERNAME_LEN: usize = 128;
const MAX_PASSWORD_LEN: usize = 256;

/// 供 `moss-voice-host` 在本地选源阶段只读检查局域网摄像头是否已配置且可安全连接（零网络外发、零地址/凭据泄露）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceCameraMjpegStatus {
    /// 就绪时的配置修订号，供宿主作废换机前的在途照片，不暴露地址。
    pub revision: Option<u64>,
    /// 是否已在设置中保存过局域网摄像头配置（未配置或已清除为 `false`）。
    pub configured: bool,
    /// 本地配置、凭据完整性与当前直连局域网子网白名单校验是否全部通过。
    pub ready: bool,
    /// 当 `ready == false` 时的固定安全中文原因（绝不含 URL、IP、正文或凭据；`ready == true` 时为 `None`）。
    pub reason: Option<String>,
}

/// 局域网 MJPEG 摄像头单帧语音抓拍结果（纯内存完整校验 JPEG，零落盘）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceCameraFrame {
    pub jpeg_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// 局域网 MJPEG 摄像头语音抓拍封闭错误枚举（零动态字符串负载，绝不携带上游 URL、IP、响应正文或凭据）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceCameraError {
    /// 尚未配置局域网摄像头地址。
    NotConfigured,
    /// 本地摄像头配置或已保存凭据损坏、缺失或版本不匹配（拒绝降级匿名连接）。
    InvalidConfig,
    /// 目标地址未通过局域网直连子网、端口或路径白名单校验。
    AddressBlocked,
    /// 摄像头 HTTPS 证书不受本机系统信任（拒绝自签或 IP 不匹配证书）。
    TlsUntrusted,
    /// 摄像头拒绝访问或身份验证失败（HTTP 401 / 403）。
    AuthFailed,
    /// 连接摄像头或等待下一张新视频帧超时。
    Timeout,
    /// 调用方取消或宿主正在停机。
    Cancelled,
    /// 摄像头正忙（正在切换连接、另一路抓拍进行中，或桌面正在播放不同配置的视频流）。
    Busy,
    /// 空闲语音抓拍期间被桌面主动发起的视频预览抢占。
    Preempted,
    /// 上游返回的不是合法的 MJPEG 流或 JPEG 帧内容损坏。
    InvalidStream,
    /// 摄像头单帧体积超过 2 MiB 安全上限。
    FrameTooLarge,
    /// 无法连接摄像头或网络传输异常。
    Unreachable,
}

impl VoiceCameraError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::NotConfigured => "camera_not_configured",
            Self::InvalidConfig => "camera_invalid_config",
            Self::AddressBlocked => "camera_address_blocked",
            Self::TlsUntrusted => "camera_tls_untrusted",
            Self::AuthFailed => "camera_auth_failed",
            Self::Timeout => "camera_timeout",
            Self::Cancelled => "camera_cancelled",
            Self::Busy => "camera_busy",
            Self::Preempted => "camera_preempted",
            Self::InvalidStream => "camera_invalid_stream",
            Self::FrameTooLarge => "camera_frame_too_large",
            Self::Unreachable => "camera_unreachable",
        }
    }

    pub const fn message_zh(self) -> &'static str {
        match self {
            Self::NotConfigured => "尚未配置局域网摄像头地址，请先在桌面端保存设置",
            Self::InvalidConfig => "局域网摄像头配置或登录凭据已损坏或不匹配，请在桌面端重新保存",
            Self::AddressBlocked => {
                "局域网摄像头地址不在当前直连局域网允许范围内，已按安全策略拦截"
            }
            Self::TlsUntrusted => "局域网摄像头 HTTPS 证书不受本机信任，已拒绝连接",
            Self::AuthFailed => "局域网摄像头拒绝访问或登录凭据错误",
            Self::Timeout => "等待局域网摄像头新画面超时，请确认设备在线且未被其他浏览器占用",
            Self::Cancelled => "局域网摄像头抓拍已取消",
            Self::Busy => "局域网摄像头正忙或正在切换连接，请稍后再试",
            Self::Preempted => "局域网摄像头已被桌面实时预览接管，本次语音抓拍已中止",
            Self::InvalidStream => "局域网摄像头返回的画面流格式无效或图片已损坏",
            Self::FrameTooLarge => "局域网摄像头单帧超过 2 MiB 安全上限，已拒绝接收",
            Self::Unreachable => "无法连接到局域网摄像头，请确认设备已开机且在同一局域网内",
        }
    }

    pub(crate) fn from_camera_error(err: &CameraError) -> Self {
        match err.code {
            "camera_not_configured" => Self::NotConfigured,
            "invalid_settings" | "camera_credentials_require_https" | "camera_config_changed" => {
                Self::InvalidConfig
            }
            "camera_address_blocked" => Self::AddressBlocked,
            "camera_tls_untrusted" => Self::TlsUntrusted,
            "camera_auth_failed" => Self::AuthFailed,
            "camera_timeout" => Self::Timeout,
            "camera_busy" => Self::Busy,
            "camera_frame_too_large" => Self::FrameTooLarge,
            "camera_invalid_stream" => Self::InvalidStream,
            "host_shutting_down" => Self::Cancelled,
            _ => Self::Unreachable,
        }
    }
}

impl std::fmt::Display for VoiceCameraError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message_zh())
    }
}

impl std::error::Error for VoiceCameraError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CameraAuthMode {
    None,
    Basic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredCameraMjpegSettings {
    version: u32,
    revision: u64,
    url: String,
    auth: CameraAuthMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredCameraBasicSecret {
    endpoint_sha256: String,
    revision: u64,
    username: String,
    password: String,
}

#[derive(Debug, Clone, Serialize)]
struct CameraSettingsView {
    configured: bool,
    url: Option<String>,
    auth: CameraAuthMode,
    has_credentials: bool,
    revision: u64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    corrupted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
}

impl CameraSettingsView {
    fn unconfigured(revision: u64) -> Self {
        Self {
            configured: false,
            url: None,
            auth: CameraAuthMode::None,
            has_credentials: false,
            revision,
            corrupted: false,
            warning: None,
        }
    }
}

enum SettingsRecoveryRead {
    Clean(Option<StoredCameraMjpegSettings>, u64),
    CorruptSubfield { revision: u64, warning: String },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum CredentialsAction {
    Keep,
    Clear,
    Set { username: String, password: String },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum SaveSettingsRequest {
    Save {
        expected_revision: u64,
        url: String,
        #[serde(default = "default_credentials_keep")]
        credentials: CredentialsAction,
    },
    Forget {
        expected_revision: u64,
    },
}

fn default_credentials_keep() -> CredentialsAction {
    CredentialsAction::Keep
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateSessionRequest {
    expected_revision: u64,
    #[serde(default)]
    share_lan: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionIdRequest {
    session_id: String,
}

pub(crate) enum CameraStreamPlan {
    Desktop {
        claimed: ClaimedDesktopStart,
        allowed_origin: Option<String>,
    },
    Lan {
        guard: LanStreamGuard,
        pairing_id: String,
        allowed_origin: Option<String>,
    },
}

fn camera_error_json(err: &CameraError) -> Vec<u8> {
    http_json(
        err.status,
        failure(
            err.message.clone(),
            Some(serde_json::json!({ "error_code": err.code })),
        ),
    )
}

fn with_optional_cors(resp: RawHttpResponse, allowed_origin: Option<&str>) -> RawHttpResponse {
    match allowed_origin {
        Some(origin) => resp.with_cors_headers(origin),
        None => resp,
    }
}

/// 严格 JSON 解析：拒绝超 4 KiB、重复键、未知字段与非 JSON 对象（避免重复字段绕过反序列化）。
fn parse_strict_json<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, CameraError> {
    if body.len() > CAMERA_CONTROL_BODY_LIMIT {
        return Err(CameraError::new(
            400,
            "invalid_settings",
            "摄像头请求体超过 4 KiB 限制",
        ));
    }
    if body.is_empty() {
        return Err(CameraError::new(400, "invalid_settings", "请求体不能为空"));
    }
    // 复用拒绝重复键的严格对象扫描
    check_no_duplicate_json_keys(body)?;
    serde_json::from_slice::<T>(body)
        .map_err(|_| CameraError::new(400, "invalid_settings", "请求字段不合法或包含未允许的字段"))
}

/// 递归检测 JSON 对象内是否存在重复字段键。
fn check_no_duplicate_json_keys(input: &[u8]) -> Result<(), CameraError> {
    struct NoDupVisitor;
    impl<'de> serde::de::Visitor<'de> for NoDupVisitor {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("valid JSON without duplicate object keys")
        }
        fn visit_bool<E>(self, _: bool) -> Result<(), E> {
            Ok(())
        }
        fn visit_i64<E>(self, _: i64) -> Result<(), E> {
            Ok(())
        }
        fn visit_u64<E>(self, _: u64) -> Result<(), E> {
            Ok(())
        }
        fn visit_f64<E>(self, _: f64) -> Result<(), E> {
            Ok(())
        }
        fn visit_str<E>(self, _: &str) -> Result<(), E> {
            Ok(())
        }
        fn visit_none<E>(self) -> Result<(), E> {
            Ok(())
        }
        fn visit_unit<E>(self) -> Result<(), E> {
            Ok(())
        }
        fn visit_seq<A>(self, mut seq: A) -> Result<(), A::Error>
        where
            A: serde::de::SeqAccess<'de>,
        {
            while seq.next_element_seed(NoDupSeed)?.is_some() {}
            Ok(())
        }
        fn visit_map<A>(self, mut map: A) -> Result<(), A::Error>
        where
            A: serde::de::MapAccess<'de>,
        {
            let mut seen = std::collections::HashSet::new();
            while let Some(key) = map.next_key::<String>()? {
                if !seen.insert(key) {
                    return Err(serde::de::Error::custom("duplicate key"));
                }
                map.next_value_seed(NoDupSeed)?;
            }
            Ok(())
        }
    }
    struct NoDupSeed;
    impl<'de> serde::de::DeserializeSeed<'de> for NoDupSeed {
        type Value = ();
        fn deserialize<D>(self, deserializer: D) -> Result<(), D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            deserializer.deserialize_any(NoDupVisitor)
        }
    }
    let mut de = serde_json::Deserializer::from_slice(input);
    serde::de::DeserializeSeed::deserialize(NoDupSeed, &mut de)
        .map_err(|_| CameraError::new(400, "invalid_settings", "JSON 格式不合法或包含重复字段"))?;
    de.end()
        .map_err(|_| CameraError::new(400, "invalid_settings", "JSON 末尾包含非法多余内容"))
}

fn validate_credentials_input(
    username: &str,
    password: &str,
) -> Result<BasicCredentials, CameraError> {
    if username.is_empty()
        || username.len() > MAX_USERNAME_LEN
        || username.contains(':')
        || username.bytes().any(|b| b < 0x20 || b == 0x7F)
    {
        return Err(CameraError::new(
            400,
            "invalid_settings",
            "用户名不能为空、不能包含冒号或控制字符，且不超过 128 字节",
        ));
    }
    if password.is_empty()
        || password.len() > MAX_PASSWORD_LEN
        || password.bytes().any(|b| b < 0x20 || b == 0x7F)
    {
        return Err(CameraError::new(
            400,
            "invalid_settings",
            "密码不能为空、不能包含控制字符，且不超过 256 字节",
        ));
    }
    Ok(BasicCredentials {
        username: username.to_owned(),
        password: password.to_owned(),
    })
}

impl ApiService {
    /// 公开入口：供桌面宿主在窗口藏进托盘与退出时立刻停止全部 MJPEG 上游及旁观订阅（非阻塞）。
    pub fn stop_camera_mjpeg_streams(&self) {
        self.camera_mjpeg.stop_all();
    }

    /// 供内置语音宿主做纯本地只读状态核查（绝不外发网络请求、绝不暴露摄像头 URL/IP/凭据）。
    pub fn voice_camera_mjpeg_status(&self) -> VoiceCameraMjpegStatus {
        let _guard = self
            .camera_config_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let cfg = match self.read_camera_settings_strict() {
            Ok((Some(cfg), _)) => cfg,
            Ok((None, _)) => {
                return VoiceCameraMjpegStatus {
                    revision: None,
                    configured: false,
                    ready: false,
                    reason: Some(VoiceCameraError::NotConfigured.message_zh().to_owned()),
                };
            }
            Err(_) => {
                return VoiceCameraMjpegStatus {
                    revision: None,
                    configured: true,
                    ready: false,
                    reason: Some(VoiceCameraError::InvalidConfig.message_zh().to_owned()),
                };
            }
        };
        let validated = match validate_camera_endpoint(&cfg.url, &self.camera_network_policy) {
            Ok(v) => v,
            Err(_) => {
                return VoiceCameraMjpegStatus {
                    revision: None,
                    configured: true,
                    ready: false,
                    reason: Some(VoiceCameraError::AddressBlocked.message_zh().to_owned()),
                };
            }
        };
        if cfg.auth == CameraAuthMode::Basic {
            if validated.scheme != CameraScheme::Https {
                return VoiceCameraMjpegStatus {
                    revision: None,
                    configured: true,
                    ready: false,
                    reason: Some(VoiceCameraError::InvalidConfig.message_zh().to_owned()),
                };
            }
            let secret_ok = self.read_camera_secret().ok().flatten().is_some_and(|s| {
                s.endpoint_sha256 == validated.endpoint_sha256 && s.revision == cfg.revision
            });
            if !secret_ok {
                return VoiceCameraMjpegStatus {
                    revision: None,
                    configured: true,
                    ready: false,
                    reason: Some(VoiceCameraError::InvalidConfig.message_zh().to_owned()),
                };
            }
        }
        VoiceCameraMjpegStatus {
            revision: Some(cfg.revision),
            configured: true,
            ready: true,
            reason: None,
        }
    }

    /// 进程内局域网 MJPEG 摄像头单帧语音抓拍（零新增 HTTP 路由、零落盘、零 `ProcessTrace` 写入、零 `share_lan` 授权）：
    /// - 每次调用实时复核 RFC1918 直连子网白名单与凭据完整性（网络切换立即生效，绝不降级匿名）；
    /// - 桌面正在播放同一配置时复用现有单活流等待请求之后的新帧（绝不返回旧缓存，退出绝不关闭桌面/手机流）；
    /// - 空闲时占用单活位抓取首张完整校验 JPEG 后立即关闭上游并释放单活位，期间支持即时取消与桌面开流抢占。
    pub fn voice_camera_mjpeg_snapshot(
        &self,
        budget: std::time::Duration,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<VoiceCameraFrame, VoiceCameraError> {
        if cancel.load(std::sync::atomic::Ordering::Acquire) || self.is_shutdown_requested() {
            return Err(VoiceCameraError::Cancelled);
        }
        let (revision, endpoint, creds) = self
            .snapshot_camera_connect_target()
            .map_err(|err| VoiceCameraError::from_camera_error(&err))?;
        if budget.is_zero() {
            return Err(VoiceCameraError::Timeout);
        }
        if cancel.load(std::sync::atomic::Ordering::Acquire) || self.is_shutdown_requested() {
            return Err(VoiceCameraError::Cancelled);
        }
        self.camera_mjpeg.voice_snapshot(
            revision,
            endpoint,
            creds,
            budget,
            cancel,
            &self.shutdown_requested,
        )
    }

    /// 严格要求 `CallerContext::Desktop`：不放行普通回环、局域网、语音、MCP、网关或审批身份。
    fn require_camera_desktop_only(&self, ctx: &laser_contracts::CallerContext) -> Option<Vec<u8>> {
        if matches!(ctx, laser_contracts::CallerContext::Desktop) {
            return None;
        }
        if matches!(ctx, laser_contracts::CallerContext::Lan { .. }) {
            return Some(camera_error_json(&CameraError::new(
                403,
                "lan_read_only",
                "手机 / 局域网连接不能查看或修改摄像头配置，请在电脑桌面端操作",
            )));
        }
        Some(camera_error_json(&CameraError::new(
            403,
            "desktop_session_required",
            "局域网摄像头配置与连接控制仅允许在 MOSS 桌面主窗口操作",
        )))
    }

    /// 严格读取 `settings.json` 中的 `camera_mjpeg` 字段：缺省返回 `Ok(None)`，损坏返回 `400 invalid_settings`（fail-closed）。
    fn read_camera_settings_strict(
        &self,
    ) -> Result<(Option<StoredCameraMjpegSettings>, u64), CameraError> {
        let Some(runtime_path) = self.runtime_path.as_deref() else {
            return Ok((None, 0));
        };
        let settings_file = laser_runtime::settings_store::settings_path(runtime_path);
        let root = laser_runtime::settings_store::read_checked(&settings_file).map_err(|_| {
            CameraError::new(
                400,
                "invalid_settings",
                "运行设置文件已损坏，已拒绝读取摄像头配置",
            )
        })?;
        let Some(raw) = root.get(CAMERA_MJPEG_SETTINGS_KEY) else {
            return Ok((None, 0));
        };
        if raw.is_null() {
            return Ok((None, 0));
        }
        // 已清除占位对象（保留单调递增的 revision 供并发版本冲突检测，url 为空）
        if let Some(obj) = raw.as_object()
            && obj.get("url").is_none()
            && obj.get("version").and_then(|v| v.as_u64()) == Some(1)
            && let Some(rev) = obj.get("revision").and_then(|v| v.as_u64())
            && obj.len() == 2
        {
            return Ok((None, rev));
        }
        let parsed: StoredCameraMjpegSettings =
            serde_json::from_value(raw.clone()).map_err(|_| {
                CameraError::new(
                    400,
                    "invalid_settings",
                    "局域网摄像头配置字段损坏，请重新保存或清除",
                )
            })?;
        if parsed.version != 1 {
            return Err(CameraError::new(
                400,
                "invalid_settings",
                "局域网摄像头配置版本不受支持",
            ));
        }
        Ok((Some(parsed.clone()), parsed.revision))
    }

    /// 供 `GET /settings` 与 `POST /settings` 恢复场景使用：根 `settings.json` 损坏仍严格 400 fail-closed，
    /// 仅 `camera_mjpeg` 子字段损坏时提取原 `revision`（默认 0）并标 `CorruptSubfield`，便于桌面重新保存或清除，
    /// 而不影响 `POST /session` 与 `POST /stream` 的严格 fail-closed 拦截。
    fn read_camera_settings_for_recovery(&self) -> Result<SettingsRecoveryRead, CameraError> {
        let Some(runtime_path) = self.runtime_path.as_deref() else {
            return Ok(SettingsRecoveryRead::Clean(None, 0));
        };
        let settings_file = laser_runtime::settings_store::settings_path(runtime_path);
        let root = laser_runtime::settings_store::read_checked(&settings_file).map_err(|_| {
            CameraError::new(
                400,
                "invalid_settings",
                "运行设置文件已损坏，已拒绝读取摄像头配置",
            )
        })?;
        let Some(raw) = root.get(CAMERA_MJPEG_SETTINGS_KEY) else {
            return Ok(SettingsRecoveryRead::Clean(None, 0));
        };
        if raw.is_null() {
            return Ok(SettingsRecoveryRead::Clean(None, 0));
        }
        if let Some(obj) = raw.as_object()
            && obj.get("url").is_none()
            && obj.get("version").and_then(|v| v.as_u64()) == Some(1)
            && let Some(rev) = obj.get("revision").and_then(|v| v.as_u64())
            && obj.len() == 2
        {
            return Ok(SettingsRecoveryRead::Clean(None, rev));
        }
        let fallback_rev = raw
            .as_object()
            .and_then(|obj| obj.get("revision"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        match serde_json::from_value::<StoredCameraMjpegSettings>(raw.clone()) {
            Ok(parsed) if parsed.version == 1 => Ok(SettingsRecoveryRead::Clean(
                Some(parsed.clone()),
                parsed.revision,
            )),
            _ => Ok(SettingsRecoveryRead::CorruptSubfield {
                revision: fallback_rev,
                warning: "已保存的局域网摄像头配置损坏，请重新填写保存或点击「清除配置」"
                    .to_owned(),
            }),
        }
    }

    fn read_camera_secret(&self) -> Result<Option<StoredCameraBasicSecret>, CameraError> {
        let Some(db) = self.runtime_db.as_ref() else {
            return Ok(None);
        };
        let db = db
            .lock()
            .map_err(|_| CameraError::new(500, "invalid_settings", "运行时数据库锁失败"))?;
        let raw = db
            .get_secret(CAMERA_MJPEG_SECRET_KEY)
            .map_err(|_| CameraError::new(500, "invalid_settings", "读取摄像头凭据失败"))?;
        let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
            return Ok(None);
        };
        let parsed = serde_json::from_str::<StoredCameraBasicSecret>(&text).map_err(|_| {
            CameraError::new(
                400,
                "invalid_settings",
                "已保存的摄像头凭据已损坏，请重新填写或删除",
            )
        })?;
        // 读取时复用完整字段校验，拦截空用户名/空密码/非法控制字符的坏凭据（修复 I6）
        validate_credentials_input(&parsed.username, &parsed.password).map_err(|_| {
            CameraError::new(
                400,
                "invalid_settings",
                "已保存的摄像头凭据内容不合法，请重新填写或删除",
            )
        })?;
        Ok(Some(parsed))
    }

    fn write_camera_secret(
        &self,
        secret: Option<&StoredCameraBasicSecret>,
    ) -> Result<(), CameraError> {
        let Some(db) = self.runtime_db.as_ref() else {
            if secret.is_some() {
                return Err(CameraError::new(
                    500,
                    "invalid_settings",
                    "运行时密钥库不可用，无法保存摄像头凭据",
                ));
            }
            return Ok(());
        };
        let db = db
            .lock()
            .map_err(|_| CameraError::new(500, "invalid_settings", "运行时数据库锁失败"))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        match secret {
            Some(item) => {
                let encoded = serde_json::to_string(item).map_err(|_| {
                    CameraError::new(500, "invalid_settings", "序列化摄像头凭据失败")
                })?;
                db.set_secret(CAMERA_MJPEG_SECRET_KEY, &encoded, now)
                    .map_err(|_| CameraError::new(500, "invalid_settings", "保存摄像头凭据失败"))
            }
            None => db
                .delete_secret(CAMERA_MJPEG_SECRET_KEY)
                .map(|_| ())
                .map_err(|_| CameraError::new(500, "invalid_settings", "清除摄像头凭据失败")),
        }
    }

    fn write_camera_settings_value(&self, value: serde_json::Value) -> Result<(), CameraError> {
        crate::update_runtime_settings(self.runtime_path.as_deref(), |root| {
            root.insert(CAMERA_MJPEG_SETTINGS_KEY.to_owned(), value);
        })
        .map_err(|_| CameraError::new(500, "invalid_settings", "写入摄像头配置失败"))
    }

    fn camera_settings_view_locked(&self) -> Result<CameraSettingsView, CameraError> {
        let (stored, rev) = match self.read_camera_settings_for_recovery()? {
            SettingsRecoveryRead::Clean(stored, rev) => (stored, rev),
            SettingsRecoveryRead::CorruptSubfield { revision, warning } => {
                return Ok(CameraSettingsView {
                    configured: false,
                    url: None,
                    auth: CameraAuthMode::None,
                    has_credentials: false,
                    revision,
                    corrupted: true,
                    warning: Some(warning),
                });
            }
        };
        let Some(cfg) = stored else {
            return Ok(CameraSettingsView::unconfigured(rev));
        };
        let endpoint_sha = crate::sha256_hex(cfg.url.as_bytes());
        let (has_credentials, corrupted, warning) = match cfg.auth {
            CameraAuthMode::None => (false, false, None),
            CameraAuthMode::Basic => match self.read_camera_secret() {
                Ok(Some(s)) if s.endpoint_sha256 == endpoint_sha && s.revision == cfg.revision => {
                    (true, false, None)
                }
                Ok(_) => (
                    false,
                    true,
                    Some(
                        "已保存的摄像头登录凭据缺失或版本不匹配，请重新填写保存或清除配置"
                            .to_owned(),
                    ),
                ),
                Err(_) => (
                    false,
                    true,
                    Some(
                        "已保存的摄像头登录凭据已损坏，请重新填写保存或点击「清除配置」".to_owned(),
                    ),
                ),
            },
        };
        Ok(CameraSettingsView {
            configured: true,
            url: Some(cfg.url),
            auth: cfg.auth,
            has_credentials,
            revision: cfg.revision,
            corrupted,
            warning,
        })
    }

    /// 供控制路由分发 `/api/camera/mjpeg/{settings,session,stop}`（`/stream` 走 `server.rs` 长连接专用入口）。
    pub(crate) fn route_camera_control(
        &self,
        method: &str,
        path: &str,
        route: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Option<Vec<u8>> {
        if !route.starts_with("/api/camera/mjpeg/") {
            return None;
        }
        // 所有摄像头接口一律禁止查询参数（防 URL 携带地址、会话或凭据）
        if path.contains('?') {
            return Some(camera_error_json(&CameraError::new(
                400,
                "invalid_settings",
                "摄像头接口不允许携带查询参数",
            )));
        }
        match (method, route) {
            ("GET", "/api/camera/mjpeg/settings") => {
                if let Some(reject) = self.require_camera_desktop_only(ctx) {
                    return Some(reject);
                }
                let _guard = self
                    .camera_config_lock
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                Some(match self.camera_settings_view_locked() {
                    Ok(view) => {
                        http_json(200, success(serde_json::to_value(view).unwrap_or_default()))
                    }
                    Err(err) => camera_error_json(&err),
                })
            }
            ("POST", "/api/camera/mjpeg/settings") => {
                if let Some(reject) = self.require_camera_desktop_only(ctx) {
                    return Some(reject);
                }
                Some(match self.handle_camera_settings_save(body) {
                    Ok(view) => {
                        http_json(200, success(serde_json::to_value(view).unwrap_or_default()))
                    }
                    Err(err) => camera_error_json(&err),
                })
            }
            ("POST", "/api/camera/mjpeg/session") => {
                if let Some(reject) = self.require_camera_desktop_only(ctx) {
                    return Some(reject);
                }
                Some(match self.handle_camera_session_create(body) {
                    Ok(val) => http_json(200, success(val)),
                    Err(err) => camera_error_json(&err),
                })
            }
            ("POST", "/api/camera/mjpeg/stop") => {
                if let Some(reject) = self.require_camera_desktop_only(ctx) {
                    return Some(reject);
                }
                Some(match self.handle_camera_stop(body) {
                    Ok((stopped, last_error)) => {
                        let mut payload = serde_json::json!({ "stopped": stopped });
                        if let Some(err) = last_error {
                            payload["last_error"] = serde_json::json!({
                                "code": err.code,
                                "message": err.message,
                            });
                        }
                        http_json(200, success(payload))
                    }
                    Err(err) => camera_error_json(&err),
                })
            }
            ("GET" | "POST", "/api/camera/mjpeg/stream") => {
                // 流式路由仅走 server.rs 专用 TCP 通道，禁止从进程内 dispatch_json 绕过
                Some(camera_error_json(&CameraError::new(
                    400,
                    "invalid_settings",
                    "请通过标准 HTTP 流式通道访问 /api/camera/mjpeg/stream",
                )))
            }
            _ => None,
        }
    }

    fn handle_camera_settings_save(&self, body: &[u8]) -> Result<CameraSettingsView, CameraError> {
        let req: SaveSettingsRequest = parse_strict_json(body)?;
        let _guard = self
            .camera_config_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (prev_cfg, current_rev, was_corrupt_subfield) =
            match self.read_camera_settings_for_recovery()? {
                SettingsRecoveryRead::Clean(cfg, rev) => (cfg, rev, false),
                SettingsRecoveryRead::CorruptSubfield { revision, .. } => (None, revision, true),
            };
        let prev_secret = self.read_camera_secret().ok().flatten();

        match req {
            SaveSettingsRequest::Forget { expected_revision } => {
                if expected_revision != current_rev {
                    return Err(CameraError::new(
                        409,
                        "camera_config_changed",
                        "摄像头配置已被更新，请刷新后再清除",
                    ));
                }
                let next_rev = current_rev.saturating_add(1);
                // 先停流，再清凭据、写配置占位，失败回滚
                self.camera_mjpeg.stop_all();
                self.write_camera_secret(None)?;
                let placeholder = serde_json::json!({
                    "version": 1,
                    "revision": next_rev,
                });
                if let Err(err) = self.write_camera_settings_value(placeholder) {
                    let _ = self.write_camera_secret(prev_secret.as_ref());
                    return Err(err);
                }
                Ok(CameraSettingsView::unconfigured(next_rev))
            }
            SaveSettingsRequest::Save {
                expected_revision,
                url,
                credentials,
            } => {
                if expected_revision != current_rev {
                    return Err(CameraError::new(
                        409,
                        "camera_config_changed",
                        "摄像头配置版本已变化，请刷新后再保存",
                    ));
                }
                let validated = validate_camera_endpoint(&url, &self.camera_network_policy)?;
                let same_endpoint = prev_cfg
                    .as_ref()
                    .is_some_and(|prev| prev.url == validated.canonical_url);

                let (next_auth, next_secret_creds): (CameraAuthMode, Option<BasicCredentials>) =
                    match credentials {
                        CredentialsAction::Clear => (CameraAuthMode::None, None),
                        CredentialsAction::Set { username, password } => {
                            if validated.scheme != CameraScheme::Https {
                                return Err(CameraError::new(
                                    400,
                                    "camera_credentials_require_https",
                                    "明文 HTTP 视频流不允许保存账号密码，请改用 HTTPS 或选择匿名访问",
                                ));
                            }
                            let checked = validate_credentials_input(&username, &password)?;
                            (CameraAuthMode::Basic, Some(checked))
                        }
                        CredentialsAction::Keep => {
                            if was_corrupt_subfield {
                                return Err(CameraError::new(
                                    400,
                                    "invalid_settings",
                                    "原摄像头配置已损坏，请显式选择清除凭据或重新填写账号密码后再保存",
                                ));
                            }
                            if !same_endpoint {
                                // 端点任一字段变化，严禁沿用旧凭据；若原配置带凭据必须显式替换或清除
                                if prev_cfg
                                    .as_ref()
                                    .is_some_and(|p| p.auth == CameraAuthMode::Basic)
                                    || prev_secret.is_some()
                                {
                                    return Err(CameraError::new(
                                        400,
                                        "invalid_settings",
                                        "修改视频地址后不能沿用旧凭据，请重新填写账号密码或清除凭据",
                                    ));
                                }
                                (CameraAuthMode::None, None)
                            } else if prev_cfg
                                .as_ref()
                                .is_some_and(|p| p.auth == CameraAuthMode::Basic)
                            {
                                if validated.scheme != CameraScheme::Https {
                                    return Err(CameraError::new(
                                        400,
                                        "camera_credentials_require_https",
                                        "明文 HTTP 视频流不允许保留账号密码",
                                    ));
                                }
                                let existing = prev_secret
                                    .as_ref()
                                    .filter(|s| {
                                        s.endpoint_sha256 == validated.endpoint_sha256
                                            && s.revision == current_rev
                                    })
                                    .ok_or_else(|| {
                                        CameraError::new(
                                            400,
                                            "invalid_settings",
                                            "原保存的凭据缺失或不匹配，请重新填写账号密码或选择清除",
                                        )
                                    })?;
                                (
                                    CameraAuthMode::Basic,
                                    Some(BasicCredentials {
                                        username: existing.username.clone(),
                                        password: existing.password.clone(),
                                    }),
                                )
                            } else {
                                (CameraAuthMode::None, None)
                            }
                        }
                    };

                let next_rev = current_rev.saturating_add(1);
                let next_cfg = StoredCameraMjpegSettings {
                    version: 1,
                    revision: next_rev,
                    url: validated.canonical_url.clone(),
                    auth: next_auth,
                };
                let next_secret = next_secret_creds.map(|creds| StoredCameraBasicSecret {
                    endpoint_sha256: validated.endpoint_sha256.clone(),
                    revision: next_rev,
                    username: creds.username,
                    password: creds.password,
                });

                // 原子顺序：先停旧流 → 清旧凭据 → 写 settings.json → 写新凭据（失败回滚）
                self.camera_mjpeg.stop_all();
                self.write_camera_secret(None)?;
                let cfg_val = serde_json::to_value(&next_cfg)
                    .map_err(|_| CameraError::new(500, "invalid_settings", "序列化配置失败"))?;
                if let Err(err) = self.write_camera_settings_value(cfg_val) {
                    let _ = self.write_camera_secret(prev_secret.as_ref());
                    return Err(err);
                }
                if let Some(ref secret) = next_secret
                    && let Err(err) = self.write_camera_secret(Some(secret))
                {
                    // 回滚 settings.json 与旧凭据
                    let rollback_val = match &prev_cfg {
                        Some(p) => serde_json::to_value(p).unwrap_or(serde_json::Value::Null),
                        None => serde_json::json!({ "version": 1, "revision": current_rev }),
                    };
                    let _ = self.write_camera_settings_value(rollback_val);
                    let _ = self.write_camera_secret(prev_secret.as_ref());
                    return Err(err);
                }

                Ok(CameraSettingsView {
                    configured: true,
                    url: Some(next_cfg.url),
                    auth: next_cfg.auth,
                    has_credentials: next_secret.is_some(),
                    revision: next_rev,
                    corrupted: false,
                    warning: None,
                })
            }
        }
    }

    fn handle_camera_session_create(&self, body: &[u8]) -> Result<serde_json::Value, CameraError> {
        let req: CreateSessionRequest = parse_strict_json(body)?;
        let (cfg, current_rev) = {
            let _guard = self
                .camera_config_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.read_camera_settings_strict()?
        };
        let Some(cfg) = cfg else {
            return Err(CameraError::new(
                409,
                "camera_not_configured",
                "尚未保存局域网摄像头地址，请先填写并保存设置",
            ));
        };
        if req.expected_revision != current_rev {
            return Err(CameraError::new(
                409,
                "camera_config_changed",
                "摄像头配置已变更，请刷新后再连接",
            ));
        }
        // 在发会话票据前再次核验端点合法性与凭据完整性（仍不连接设备）
        let validated = validate_camera_endpoint(&cfg.url, &self.camera_network_policy)?;
        if cfg.auth == CameraAuthMode::Basic {
            if validated.scheme != CameraScheme::Https {
                return Err(CameraError::new(
                    400,
                    "camera_credentials_require_https",
                    "明文 HTTP 视频流不允许携带登录凭据",
                ));
            }
            let _guard = self
                .camera_config_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let secret = self.read_camera_secret()?;
            let ok = secret.is_some_and(|s| {
                s.endpoint_sha256 == validated.endpoint_sha256 && s.revision == cfg.revision
            });
            if !ok {
                return Err(CameraError::new(
                    400,
                    "invalid_settings",
                    "已保存的摄像头凭据缺失或不匹配，请重新保存后再连接",
                ));
            }
        }
        let (session_id, expires_in_ms) = self
            .camera_mjpeg
            .create_session(cfg.revision, req.share_lan)?;
        Ok(serde_json::json!({
            "session_id": session_id,
            "expires_in_ms": expires_in_ms,
        }))
    }

    fn handle_camera_stop(&self, body: &[u8]) -> Result<(bool, Option<CameraError>), CameraError> {
        let req: SessionIdRequest = parse_strict_json(body)?;
        let id = req.session_id.trim();
        if id.is_empty() || id.len() > 128 {
            return Err(CameraError::new(
                400,
                "invalid_settings",
                "session_id 不合法",
            ));
        }
        Ok(self.camera_mjpeg.stop_session(id))
    }

    /// 原子读取并二次校验用于实际建连的规范端点与凭据快照（不匹配或缺失一律 fail-closed，绝不降级匿名）。
    fn snapshot_camera_connect_target(
        &self,
    ) -> Result<(u64, ValidatedCameraEndpoint, Option<BasicCredentials>), CameraError> {
        let _guard = self
            .camera_config_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (cfg, _) = self.read_camera_settings_strict()?;
        let Some(cfg) = cfg else {
            return Err(CameraError::new(
                409,
                "camera_not_configured",
                "尚未保存局域网摄像头地址",
            ));
        };
        let validated = validate_camera_endpoint(&cfg.url, &self.camera_network_policy)?;
        let creds = match cfg.auth {
            CameraAuthMode::None => None,
            CameraAuthMode::Basic => {
                if validated.scheme != CameraScheme::Https {
                    return Err(CameraError::new(
                        400,
                        "camera_credentials_require_https",
                        "明文 HTTP 视频流不允许携带登录凭据",
                    ));
                }
                let secret = self.read_camera_secret()?.filter(|s| {
                    s.endpoint_sha256 == validated.endpoint_sha256 && s.revision == cfg.revision
                });
                let Some(secret) = secret else {
                    return Err(CameraError::new(
                        400,
                        "invalid_settings",
                        "已保存的摄像头凭据缺失或版本不匹配，已拒绝降级匿名连接",
                    ));
                };
                Some(BasicCredentials {
                    username: secret.username,
                    password: secret.password,
                })
            }
        };
        Ok((cfg.revision, validated, creds))
    }

    /// `server.rs` 长连接专用入口：检测并鉴权 `POST /api/camera/mjpeg/stream`（桌面）或 `GET /api/camera/mjpeg/stream`（已配对手机）。
    /// 非摄像头流请求返回 `None` 交常规 HTTP 分发；通过后立即归还普通 HTTP 连接名额。
    pub(crate) fn try_prepare_camera_stream(
        &self,
        request: &[u8],
        loopback: bool,
    ) -> Option<Result<CameraStreamPlan, RawHttpResponse>> {
        let head = request_head(request);
        let first_line = head.lines().next()?;
        let mut parts = first_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("");
        let route = path.split('?').next().unwrap_or(path);
        if route != "/api/camera/mjpeg/stream" || (method != "POST" && method != "GET") {
            return None;
        }

        // 1) Host 校验（含防 DNS 重绑定）
        if let Some(reject) = missing_host_rejection(request, loopback) {
            return Some(Err(RawHttpResponse::from_combined(reject)));
        }
        let host = header_value(&head, "host");
        if loopback
            && host
                .as_deref()
                .is_some_and(|h| !is_allowed_loopback_host(h, &self.extra_allowed_origins))
        {
            return Some(Err(RawHttpResponse::from_combined(http_json(
                403,
                failure(
                    "请求的主机名不在允许范围内，请用 127.0.0.1 或 localhost 访问",
                    Some(serde_json::json!({"error_code": "host_not_allowed"})),
                ),
            ))));
        }

        // 2) Origin 白名单校验（即使是 GET，非法 Origin 也立刻 403 拒绝）
        let allowed_origin = if let Some(origin) = header_value(&head, "origin") {
            if !is_allowed_origin(
                &origin,
                host.as_deref(),
                loopback,
                &self.extra_allowed_origins,
            ) {
                return Some(Err(RawHttpResponse::from_combined(http_json(
                    403,
                    failure(
                        "请求来源不在允许范围内",
                        Some(serde_json::json!({"error_code": "origin_not_allowed"})),
                    ),
                ))));
            }
            Some(origin)
        } else {
            None
        };

        // 3) 拒绝查询参数
        if path.contains('?') {
            return Some(Err(with_optional_cors(
                RawHttpResponse::from_combined(camera_error_json(&CameraError::new(
                    400,
                    "invalid_settings",
                    "视频流接口不允许携带查询参数",
                ))),
                allowed_origin.as_deref(),
            )));
        }

        // 4) 传输层 Bearer + 桌面会话鉴权
        let authorization = header_value(&head, "authorization")
            .and_then(|v| v.strip_prefix("Bearer ").map(str::to_owned));
        let mut pairing_id = None;
        if !loopback {
            if let Some(auth) = self.auth.as_ref()
                && let Some(token) = authorization.as_deref()
                && let Ok(id) = auth.authorize(token)
            {
                pairing_id = Some(id);
            } else {
                let msg = if self.auth.is_none() || authorization.is_none() {
                    "需要 Bearer 鉴权"
                } else {
                    "Bearer 鉴权失败"
                };
                return Some(Err(with_optional_cors(
                    RawHttpResponse::from_combined(http_json(401, failure(msg, None))),
                    allowed_origin.as_deref(),
                )));
            }
        }
        let desktop = match self.check_desktop_session(&head, loopback) {
            Ok(v) => v,
            Err(resp) => {
                return Some(Err(with_optional_cors(
                    RawHttpResponse::from_combined(resp),
                    allowed_origin.as_deref(),
                )));
            }
        };
        let ctx = if desktop {
            laser_contracts::CallerContext::Desktop
        } else {
            caller_context_for(None, loopback, pairing_id)
        };

        if self.is_shutdown_requested() {
            return Some(Err(with_optional_cors(
                RawHttpResponse::from_combined(camera_error_json(&CameraError::new(
                    503,
                    "host_shutting_down",
                    "MOSS 正在退出，已拒绝新的视频流连接",
                ))),
                allowed_origin.as_deref(),
            )));
        }

        // 5) GET 与 POST 共用请求分帧校验（先于业务鉴权分发，GET 明确限制为空请求体，修复 M3）
        let Some(sep) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
            return Some(Err(with_optional_cors(
                RawHttpResponse::from_combined(camera_error_json(&CameraError::new(
                    400,
                    "invalid_settings",
                    "请求格式错误",
                ))),
                allowed_origin.as_deref(),
            )));
        };
        let content_len = match parse_content_length(&head) {
            Ok(n) => n,
            Err(crate::http::BodyFramingError::TransferEncodingUnsupported) => {
                return Some(Err(with_optional_cors(
                    RawHttpResponse::from_combined(camera_error_json(&CameraError::new(
                        501,
                        "transfer_encoding_unsupported",
                        "不支持 Transfer-Encoding 分块传输，请使用 Content-Length",
                    ))),
                    allowed_origin.as_deref(),
                )));
            }
            Err(crate::http::BodyFramingError::InvalidContentLength) => {
                return Some(Err(with_optional_cors(
                    RawHttpResponse::from_combined(camera_error_json(&CameraError::new(
                        400,
                        "invalid_settings",
                        "Content-Length 不合法",
                    ))),
                    allowed_origin.as_deref(),
                )));
            }
        };
        let body = &request[sep + 4..];

        match method {
            "POST" => {
                // 桌面端消费一次性会话并登记独立启动槽，毫秒级返回让 server.rs 立刻归还 HTTP 并发槽（修复 B1）
                if let Some(reject) = self.require_camera_desktop_only(&ctx) {
                    return Some(Err(with_optional_cors(
                        RawHttpResponse::from_combined(reject),
                        allowed_origin.as_deref(),
                    )));
                }
                if body.len() < content_len {
                    return Some(Err(with_optional_cors(
                        RawHttpResponse::from_combined(camera_error_json(&CameraError::new(
                            400,
                            "invalid_settings",
                            "请求体不完整",
                        ))),
                        allowed_origin.as_deref(),
                    )));
                }
                let req: SessionIdRequest = match parse_strict_json(&body[..content_len]) {
                    Ok(v) => v,
                    Err(err) => {
                        return Some(Err(with_optional_cors(
                            RawHttpResponse::from_combined(camera_error_json(&err)),
                            allowed_origin.as_deref(),
                        )));
                    }
                };
                let (revision, endpoint, creds) = match self.snapshot_camera_connect_target() {
                    Ok(v) => v,
                    Err(err) => {
                        return Some(Err(with_optional_cors(
                            RawHttpResponse::from_combined(camera_error_json(&err)),
                            allowed_origin.as_deref(),
                        )));
                    }
                };
                match self.camera_mjpeg.claim_desktop_start(
                    req.session_id.trim(),
                    revision,
                    endpoint,
                    creds,
                ) {
                    Ok(claimed) => Some(Ok(CameraStreamPlan::Desktop {
                        claimed,
                        allowed_origin,
                    })),
                    Err(err) => Some(Err(with_optional_cors(
                        RawHttpResponse::from_combined(camera_error_json(&err)),
                        allowed_origin.as_deref(),
                    ))),
                }
            }
            "GET" => {
                if content_len != 0 || !body.is_empty() {
                    return Some(Err(with_optional_cors(
                        RawHttpResponse::from_combined(camera_error_json(&CameraError::new(
                            400,
                            "invalid_settings",
                            "GET 视频订阅接口不允许携带请求体",
                        ))),
                        allowed_origin.as_deref(),
                    )));
                }
                // 已配对手机订阅：仅允许有效配对 LAN 调用方（拒绝未配对、桌面、普通回环等）
                let laser_contracts::CallerContext::Lan { pairing_id } = ctx else {
                    return Some(Err(with_optional_cors(
                        RawHttpResponse::from_combined(camera_error_json(&CameraError::new(
                            403,
                            "camera_sharing_disabled",
                            "该观看入口仅面向已配对的局域网手机，电脑端请使用桌面主窗口预览",
                        ))),
                        allowed_origin.as_deref(),
                    )));
                };
                if pairing_id.is_empty() {
                    return Some(Err(with_optional_cors(
                        RawHttpResponse::from_combined(http_json(
                            401,
                            failure("需要有效的配对令牌才能观看", None),
                        )),
                        allowed_origin.as_deref(),
                    )));
                }
                match self.camera_mjpeg.claim_lan_viewer() {
                    Ok(guard) => Some(Ok(CameraStreamPlan::Lan {
                        guard,
                        pairing_id,
                        allowed_origin,
                    })),
                    Err(err) => Some(Err(with_optional_cors(
                        RawHttpResponse::from_combined(camera_error_json(&err)),
                        allowed_origin.as_deref(),
                    ))),
                }
            }
            _ => None,
        }
    }

    /// 持续向浏览器/手机写入 `[4 字节大端长度][完整已校验 JPEG]` 二进制流（退出时守卫自动停流/释槽）。
    /// 注意：调用此函数前 `server.rs` 已释放普通 HTTP 连接槽，等待首帧绝不挤占本机急停名额（B1）。
    pub(crate) fn run_camera_stream(
        &self,
        stream: &mut std::net::TcpStream,
        plan: CameraStreamPlan,
    ) {
        let _ = stream.set_write_timeout(Some(SLOW_CLIENT_WRITE_TIMEOUT));
        let (
            allowed_origin,
            first_frame,
            generation,
            is_lan,
            pairing_id,
            _desktop_guard,
            _lan_guard,
        ) = match plan {
            CameraStreamPlan::Desktop {
                claimed,
                allowed_origin,
            } => {
                let (guard, first_frame) = match self.camera_mjpeg.complete_desktop_start(claimed) {
                    Ok(pair) => pair,
                    Err(err) => {
                        let resp = with_optional_cors(
                            RawHttpResponse::from_combined(camera_error_json(&err)),
                            allowed_origin.as_deref(),
                        );
                        let _ = write_http_response_vectored(stream, &resp, false);
                        return;
                    }
                };
                let stream_gen = guard.generation();
                if let Ok(cloned) = stream.try_clone()
                    && !self
                        .camera_mjpeg
                        .attach_desktop_socket(stream_gen, Arc::new(cloned))
                {
                    return;
                }
                (
                    allowed_origin,
                    first_frame,
                    stream_gen,
                    false,
                    None,
                    Some(guard),
                    None,
                )
            }
            CameraStreamPlan::Lan {
                guard,
                pairing_id,
                allowed_origin,
            } => {
                let stream_gen = guard.generation();
                if let Ok(cloned) = stream.try_clone()
                    && !self
                        .camera_mjpeg
                        .attach_lan_viewer_socket(stream_gen, Arc::new(cloned))
                {
                    let resp = with_optional_cors(
                        RawHttpResponse::from_combined(camera_error_json(&CameraError::new(
                            403,
                            "camera_sharing_disabled",
                            "电脑端分享已关闭或视频流已停止",
                        ))),
                        allowed_origin.as_deref(),
                    );
                    let _ = write_http_response_vectored(stream, &resp, false);
                    return;
                }
                // 首帧发送前统一复核退出态、配对令牌、连接代次与分享开关（修复 I1 首帧竞态）
                if self.is_shutdown_requested()
                    || !self
                        .auth
                        .as_ref()
                        .is_some_and(|auth| auth.is_pairing_active(&pairing_id))
                {
                    let resp = with_optional_cors(
                        RawHttpResponse::from_combined(http_json(
                            401,
                            failure("配对令牌已失效，请重新配对", None),
                        )),
                        allowed_origin.as_deref(),
                    );
                    let _ = write_http_response_vectored(stream, &resp, false);
                    return;
                }
                let Some(first_frame) = self
                    .camera_mjpeg
                    .snapshot_frame_if_allowed(stream_gen, true)
                else {
                    let resp = with_optional_cors(
                        RawHttpResponse::from_combined(camera_error_json(&CameraError::new(
                            403,
                            "camera_sharing_disabled",
                            "电脑端分享已关闭或视频流已停止",
                        ))),
                        allowed_origin.as_deref(),
                    );
                    let _ = write_http_response_vectored(stream, &resp, false);
                    return;
                };
                (
                    allowed_origin,
                    first_frame,
                    stream_gen,
                    true,
                    Some(pairing_id),
                    None,
                    Some(guard),
                )
            }
        };

        let still_allowed = || -> bool {
            if self.is_shutdown_requested() {
                return false;
            }
            if !self.camera_mjpeg.is_stream_allowed(generation, is_lan) {
                return false;
            }
            if let Some(ref pid) = pairing_id
                && !self
                    .auth
                    .as_ref()
                    .is_some_and(|auth| auth.is_pairing_active(pid))
            {
                return false;
            }
            true
        };

        if !still_allowed() {
            return;
        }

        let mut head = String::from("HTTP/1.1 200 OK\r\n");
        if let Some(ref origin) = allowed_origin {
            head.push_str(&format!(
                "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nAccess-Control-Allow-Methods: GET, POST, PUT, DELETE, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Authorization, Accept, X-Moss-Desktop-Session, X-Upload-Filename\r\n"
            ));
        }
        head.push_str(
            "Content-Type: application/octet-stream\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        );
        let head_deadline = Instant::now() + SLOW_CLIENT_WRITE_TIMEOUT;
        if write_all_with_deadline(stream, head.as_bytes(), head_deadline, &still_allowed).is_err()
        {
            return;
        }
        if !still_allowed() {
            return;
        }
        let first_deadline = Instant::now() + SLOW_CLIENT_WRITE_TIMEOUT;
        if write_binary_jpeg_frame_deadline(
            stream,
            &first_frame.bytes,
            first_deadline,
            &still_allowed,
        )
        .is_err()
        {
            return;
        }

        let min_interval = if is_lan {
            LAN_MIN_FRAME_INTERVAL
        } else {
            DESKTOP_MIN_FRAME_INTERVAL
        };
        let mut last_seq = first_frame.seq;
        let mut last_sent = Instant::now();

        while still_allowed() {
            if is_tcp_peer_closed(stream) {
                break;
            }
            match self.camera_mjpeg.wait_next_frame(
                generation,
                last_seq,
                is_lan,
                std::time::Duration::from_millis(250),
            ) {
                FrameWaitOutcome::Closed => break,
                FrameWaitOutcome::Tick => continue,
                FrameWaitOutcome::Frame(frame) => {
                    let elapsed = last_sent.elapsed();
                    if elapsed < min_interval {
                        let sleep_for = min_interval - elapsed;
                        std::thread::sleep(sleep_for.min(std::time::Duration::from_millis(100)));
                        if !still_allowed() || is_tcp_peer_closed(stream) {
                            break;
                        }
                    }
                    // 节流后再取一次最新帧，慢客户端直接跳旧帧
                    let to_send = match self.camera_mjpeg.wait_next_frame(
                        generation,
                        frame.seq,
                        is_lan,
                        std::time::Duration::ZERO,
                    ) {
                        FrameWaitOutcome::Closed => break,
                        FrameWaitOutcome::Frame(newer) => newer,
                        FrameWaitOutcome::Tick => frame,
                    };
                    // 发送前无条件复核退出态、代次、分享开关与配对令牌（含 64 令牌淘汰场景，修复 I1）
                    if !still_allowed() || is_tcp_peer_closed(stream) {
                        break;
                    }
                    let frame_deadline = Instant::now() + SLOW_CLIENT_WRITE_TIMEOUT;
                    if write_binary_jpeg_frame_deadline(
                        stream,
                        &to_send.bytes,
                        frame_deadline,
                        &still_allowed,
                    )
                    .is_err()
                    {
                        break;
                    }
                    last_seq = to_send.seq;
                    last_sent = Instant::now();
                }
            }
        }
    }
}

fn write_all_with_deadline<F>(
    stream: &mut std::net::TcpStream,
    mut buf: &[u8],
    deadline: Instant,
    still_allowed: &F,
) -> std::io::Result<()>
where
    F: Fn() -> bool,
{
    while !buf.is_empty() {
        if !still_allowed() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "camera stream cancelled or revoked",
            ));
        }
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "camera frame write deadline exceeded",
            ));
        };
        if rem.is_zero() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "camera frame write deadline exceeded",
            ));
        }
        let slice_timeout = rem.min(std::time::Duration::from_millis(200));
        let _ = stream.set_write_timeout(Some(slice_timeout));
        match stream.write(buf) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "camera downstream closed",
                ));
            }
            Ok(n) => buf = &buf[n..],
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut
                    || err.kind() == std::io::ErrorKind::Interrupted =>
            {
                continue;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// 长度头与 JPEG 共用单一整帧绝对截止时间（2 秒），期间持续复核取消/撤销态（修复 I3）。
fn write_binary_jpeg_frame_deadline<F>(
    stream: &mut std::net::TcpStream,
    bytes: &[u8],
    deadline: Instant,
    still_allowed: &F,
) -> std::io::Result<()>
where
    F: Fn() -> bool,
{
    let len = u32::try_from(bytes.len()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "frame length overflow")
    })?;
    write_all_with_deadline(stream, &len.to_be_bytes(), deadline, still_allowed)?;
    write_all_with_deadline(stream, bytes, deadline, still_allowed)?;
    stream.flush()
}

pub(crate) fn new_camera_mjpeg_hub() -> Arc<CameraMjpegHub> {
    Arc::new(CameraMjpegHub::new())
}

pub(crate) fn default_camera_network_policy() -> CameraNetworkPolicy {
    CameraNetworkPolicy::default()
}
