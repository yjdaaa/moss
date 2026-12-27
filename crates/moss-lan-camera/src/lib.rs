//! 局域网 MJPEG 地址校验、取流与内存抓拍。
mod endpoint;
mod multipart;
mod stream;

pub use endpoint::{
    CameraError, CameraNetworkPolicy, CameraScheme, ValidatedCameraEndpoint,
    validate_camera_endpoint,
};
pub use stream::{
    BasicCredentials, CameraMjpegHub, ClaimedDesktopStart, DESKTOP_MIN_FRAME_INTERVAL,
    FrameWaitOutcome, LAN_MIN_FRAME_INTERVAL, LanStreamGuard, SLOW_CLIENT_WRITE_TIMEOUT,
};

#[cfg(any(test, feature = "test-fixtures"))]
pub mod test_fixtures;

#[cfg(test)]
mod tests;

/// 复用工作区 `ring`（支持 Apple Silicon ARMv8 / x86 SHA-NI 硬件汇编加速）计算标准 SHA-256 原始 32 字节摘要。
#[inline]
fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = [0_u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

/// 复用工作区 `ring`（支持 Apple Silicon ARMv8 / x86 SHA-NI 硬件汇编加速）计算标准 SHA-256 十六进制摘要。
#[inline]
fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(sha256_bytes(bytes))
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

    pub fn from_camera_error(err: &CameraError) -> Self {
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
