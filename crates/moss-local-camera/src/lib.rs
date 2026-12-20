//! 第 0 层原生本地外置 USB 摄像头枚举与按需单帧抓拍。
//!
//! # 硬红线
//! 1. **绝不调用电脑内置摄像头或虚拟摄像头**（MacBook FaceTime HD、Continuity Camera、
//!    Desk View、Windows 笔记本内置/ACPI/MIPI 摄像头、OBS/Camo/ManyCam 等虚拟镜头一律拒绝）。
//! 2. **绝不自动回退“第一台默认摄像头”**：[`capture_jpeg`] 只接受在实时枚举列表中存在且
//!    [`CameraDeviceKind::is_external_usb`] 为真的具体 `device_id`；其余一律返回
//!    [`CameraError::BuiltinCameraForbidden`] 或 [`CameraError::DeviceNotFound`]。
//! 3. **绝不在采集路径触发首次系统权限弹窗**：[`capture_jpeg`] 发现未授权时直接返回
//!    [`CameraError::PermissionNotDetermined`] / [`CameraError::PermissionDenied`]；只有
//!    [`request_permission`] 可由桌面主窗口显式按钮触发系统授权框。
//! 4. **枚举不亮灯、抓拍即停灭灯**：[`list_devices`] 只读系统元数据不打开视频流；
//!    [`capture_jpeg`] 丢弃约 450 ms 预热帧等待自动曝光稳定，取 1 帧后立即停止会话释放句柄。

pub mod encode;

#[cfg(all(feature = "native-capture", target_os = "macos"))]
mod macos;
#[cfg(all(
    feature = "native-capture",
    not(any(target_os = "macos", target_os = "windows"))
))]
mod unsupported;
#[cfg(all(feature = "native-capture", target_os = "windows"))]
mod windows;

#[cfg(all(feature = "native-capture", target_os = "macos"))]
use macos as platform;
#[cfg(all(
    feature = "native-capture",
    not(any(target_os = "macos", target_os = "windows"))
))]
use unsupported as platform;
#[cfg(all(feature = "native-capture", target_os = "windows"))]
use windows as platform;

use std::error::Error;
use std::fmt;
#[cfg(feature = "native-capture")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// 默认缩放长边上限（像素）。
pub const DEFAULT_MAX_EDGE: u32 = 1280;
/// 允许的最小缩放长边（像素）。
pub const MIN_MAX_EDGE: u32 = 160;
/// 允许的最大缩放长边（像素）。
pub const MAX_MAX_EDGE: u32 = 4096;
/// JPEG 编码质量（1–100）。
pub const DEFAULT_JPEG_QUALITY: u8 = 85;
/// 收到首帧后丢弃预热帧的时长，等待外置 USB 镜头自动曝光与白平衡稳定。
pub const WARMUP_DURATION: Duration = Duration::from_millis(450);

/// macOS `AVCaptureDevice.transportType`（IOKit / CoreAudio FourCC）常用常量。
pub mod macos_fourcc {
    pub const UNKNOWN: u32 = 0;
    pub const UNKNOWN_TAG: u32 = u32::from_be_bytes(*b"unkn");
    pub const OTHER: u32 = u32::from_be_bytes(*b"othr");
    pub const USB: u32 = u32::from_be_bytes(*b"usb ");
    pub const BUILTIN: u32 = u32::from_be_bytes(*b"bltn");
    pub const VIRTUAL: u32 = u32::from_be_bytes(*b"virt");
    pub const PCI: u32 = u32::from_be_bytes(*b"pci ");
    pub const PCIE: u32 = u32::from_be_bytes(*b"pcie");
    pub const AGGREGATE: u32 = u32::from_be_bytes(*b"grup");
    pub const BLUETOOTH: u32 = u32::from_be_bytes(*b"blue");
    pub const BLUETOOTH_LE: u32 = u32::from_be_bytes(*b"blea");
    pub const AIRPLAY: u32 = u32::from_be_bytes(*b"airp");
    pub const AVB: u32 = u32::from_be_bytes(*b"eavb");
    pub const NETWORK: u32 = u32::from_be_bytes(*b"ntwk");
    pub const WIRELESS: u32 = u32::from_be_bytes(*b"wrls");
    pub const CONTINUITY_WIRED: u32 = u32::from_be_bytes(*b"ccwd");
    pub const CONTINUITY_WIRELESS: u32 = u32::from_be_bytes(*b"ccwl");
    pub const REMOTE_SCREEN: u32 = u32::from_be_bytes(*b"rscr");
    pub const REMOTE_STREAMING: u32 = u32::from_be_bytes(*b"rstr");
    pub const FIREWIRE: u32 = u32::from_be_bytes(*b"1394");
    pub const HDMI: u32 = u32::from_be_bytes(*b"hdmi");
    pub const DISPLAY_PORT: u32 = u32::from_be_bytes(*b"dprt");
    pub const THUNDERBOLT: u32 = u32::from_be_bytes(*b"thun");

    /// 将 FourCC 格式化为可读 ASCII（不可打印时回退十六进制）。
    pub fn format(code: u32) -> String {
        if code == 0 {
            return "unknown".to_owned();
        }
        let bytes = code.to_be_bytes();
        if bytes.iter().all(|b| (0x20..=0x7E).contains(b)) {
            let s = std::str::from_utf8(&bytes).unwrap_or("????").trim();
            if s.is_empty() {
                format!("0x{code:08x}")
            } else {
                s.to_owned()
            }
        } else {
            format!("0x{code:08x}")
        }
    }
}

/// 系统摄像头访问权限状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraPermission {
    Authorized,
    NotDetermined,
    Denied,
    Restricted,
    Unsupported,
}

/// 摄像头物理归属分类：严格区分外置 USB、电脑内置/虚拟以及无法确认。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraDeviceKind {
    /// 经系统硬件/传输属性确认为外置 USB 摄像头（唯一允许抓拍的类别）。
    ExternalUsb,
    /// 电脑内置摄像头、Continuity/DeskView 或软件虚拟摄像头（硬禁止抓拍）。
    BuiltinOrVirtual,
    /// 非明确内置/虚拟，但系统未能证实为外置 USB 传输（保留分类供界面识别，抓拍时硬拒绝）。
    Unknown,
}

impl CameraDeviceKind {
    /// 仅当明确判定为外置 USB 摄像头时返回 `true`。
    pub fn is_external_usb(&self) -> bool {
        matches!(self, Self::ExternalUsb)
    }
}

/// 枚举到的本地摄像头元数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalCameraDevice {
    pub id: String,
    pub name: String,
    pub kind: CameraDeviceKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport_detail: Option<String>,
}

/// 摄像头枚举与抓拍错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraError {
    UnsupportedPlatform,
    PermissionNotDetermined,
    PermissionDenied,
    BuiltinCameraForbidden,
    DeviceNotFound,
    DeviceBusy,
    Disconnected,
    Timeout,
    Cancelled,
    CaptureFailed(String),
}

impl fmt::Display for CameraError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedPlatform => write!(f, "当前系统不支持原生外置 USB 摄像头采集"),
            Self::PermissionNotDetermined => {
                write!(
                    f,
                    "尚未授予系统摄像头权限，请先在桌面设置中点击测试抓拍完成授权"
                )
            }
            Self::PermissionDenied => {
                write!(f, "系统摄像头权限被拒绝或受限，请在系统隐私设置中允许访问")
            }
            Self::BuiltinCameraForbidden => {
                write!(
                    f,
                    "禁止调用电脑内置摄像头、虚拟摄像头或未确认为外置 USB 的镜头"
                )
            }
            Self::DeviceNotFound => write!(f, "未找到指定的外置 USB 摄像头"),
            Self::DeviceBusy => write!(f, "该外置 USB 摄像头正被其他程序占用"),
            Self::Disconnected => write!(f, "外置 USB 摄像头已断开连接"),
            Self::Timeout => write!(f, "等待外置 USB 摄像头出图超时"),
            Self::Cancelled => write!(f, "外置 USB 摄像头抓拍已取消"),
            Self::CaptureFailed(msg) => write!(f, "外置 USB 摄像头抓拍失败：{msg}"),
        }
    }
}

impl Error for CameraError {}

/// 成功抓取并编码的单帧 JPEG 图像。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedFrame {
    pub jpeg_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Windows ACPI `_PLD`（`DEVPKEY_Device_PhysicalDeviceLocation`）关键字段解析结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcpiPldLocation {
    /// Bit 64：设备是否面向用户外部可见（内置摄像头/内部接口通常为 `false` 或位于 Lid）。
    pub user_visible: bool,
    /// Bit 65：是否位于扩展坞上。
    pub dock: bool,
    /// Bit 66：是否安装于笔记本顶盖（屏幕边框内置摄像头）。
    pub lid: bool,
    /// Bits 67..=69：机箱面板（0=Top, 1=Bottom, 2=Left, 3=Right, 4=Front, 5=Back, 6=Unknown）。
    pub panel: u8,
}

/// 解析 Windows `DEVPKEY_Device_PhysicalDeviceLocation` 的 ACPI `_PLD` 原始二进制结构（v1=16B / v2=20B+）。
pub fn parse_acpi_pld(bytes: &[u8]) -> Option<AcpiPldLocation> {
    if bytes.len() < 16 {
        return None;
    }
    // ACPI_PLD_BUFFER: DWORD0(0..4)=Revision/Color, DWORD1(4..8)=Width/Height,
    // DWORD2(8..12) 低位依次为 UserVisible(0), Dock(1), Lid(2), Panel(3..=5)。
    let dword2 = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    Some(AcpiPldLocation {
        user_visible: (dword2 & 0x1) != 0,
        dock: ((dword2 >> 1) & 0x1) != 0,
        lid: ((dword2 >> 2) & 0x1) != 0,
        panel: ((dword2 >> 3) & 0x7) as u8,
    })
}

/// 供 [`classify_device_kind`] 使用的跨平台设备真实属性。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CameraDeviceAttributes<'a> {
    /// 展示名（macOS `localizedName` / Windows `MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME`）。
    pub name: &'a str,
    /// macOS `AVCaptureDevice.deviceType` 原始值（如 `AVCaptureDeviceTypeExternal`）。
    pub macos_device_type: Option<&'a str>,
    /// macOS `AVCaptureDevice.transportType` FourCC（如 `'usb '` = `0x75736220`）。
    pub macos_transport_type: Option<u32>,
    /// macOS `AVCaptureDevice.modelID`（UVC 相机常见 `UVC Camera VendorID_xxxx ProductID_yyyy`）。
    pub macos_model_id: Option<&'a str>,
    /// Windows Media Foundation 符号链接（`MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK`）。
    pub windows_symbolic_link: Option<&'a str>,
    /// Windows PnP 枚举器名称（`DEVPKEY_Device_EnumeratorName`，如 `USB` / `ACPI` / `PCI` / `SWD`）。
    pub windows_enumerator: Option<&'a str>,
    /// Windows 总线上报设备描述（`DEVPKEY_Device_BusReportedDeviceDesc`）。
    pub windows_bus_reported_desc: Option<&'a str>,
    /// Windows ACPI `_PLD` 解析结果（`DEVPKEY_Device_PhysicalDeviceLocation`）。
    pub windows_pld: Option<AcpiPldLocation>,
    /// Windows `DEVPKEY_Device_InLocalMachineContainer`（集成于机身内部容器为 `true`）。
    pub windows_in_local_container: Option<bool>,
    /// Windows `CM_DEVCAP_REMOVABLE`（用户可热插拔外置设备为 `true`，含复合 USB 父设备）。
    pub windows_removable: Option<bool>,
}

/// 检查 ASCII 词边界匹配（前后不得紧贴 ASCII 字母或数字，防止 `obs` 误伤 `OBSBOT`、`camo` 误伤 `Camcorder`）。
fn contains_ascii_word(haystack_lower: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return false;
    }
    let bytes = haystack_lower.as_bytes();
    let nlen = needle_lower.len();
    let mut start = 0usize;
    while let Some(rel) = haystack_lower[start..].find(needle_lower) {
        let idx = start + rel;
        let before_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let after_idx = idx + nlen;
        let after_ok = after_idx >= bytes.len() || !bytes[after_idx].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

/// 识别明确的电脑内置摄像头或常见虚拟摄像头名称（大小写不敏感；短词按词边界匹配以避免误伤真实 USB 品牌）。
pub fn is_builtin_or_virtual_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();

    // 明确的内置/自带/手机连续互通/虚拟摄像头子串
    const SUBSTRING_PATTERNS: &[&str] = &[
        // Apple 内置 / Continuity / Desk View
        "facetime",
        "isight",
        "continuity",
        "desk view",
        "deskview",
        "桌上视角",
        "iphone",
        "ipad",
        // PC / 笔记本内置与前/后置镜头
        "integrated",
        "built-in",
        "builtin",
        "built in",
        "internal",
        "laptop camera",
        "notebook camera",
        "front camera",
        "rear camera",
        "back camera",
        "user facing",
        "world facing",
        "front-facing",
        "rear-facing",
        "hp truevision",
        "hp wide vision",
        "surface camera",
        "windows hello",
        "内置",
        "自带",
        "笔记本摄像头",
        "前置摄像头",
        "后置摄像头",
        // 常见虚拟摄像头
        "virtual",
        "虚拟",
        "manycam",
        "snap camera",
        "snapcamera",
        "iriun",
        "droidcam",
        "epoccam",
        "ivcam",
        "mmhmm",
        "xsplit",
        "vcam",
        "splitcam",
        "youcam",
        "webcamoid",
        "akvirtualcamera",
        "e2esoft",
        "camtwist",
        "ecamm",
        "nvidia broadcast",
        "logi capture",
        "streamlabs",
        "prism live",
        "vdo.ninja",
        "phone link",
        "手机连接",
    ];
    if SUBSTRING_PATTERNS.iter().any(|p| lower.contains(p)) {
        return true;
    }

    // 短英文缩写/品牌词使用 ASCII 词边界匹配：
    // 例如 "OBS Virtual Camera" / "OBS-Camera" 命中，而 "OBSBOT Tiny 2" 不误伤；
    // "Camo Studio" 命中，而 "Camcorder" 不误伤；"IR Camera" 命中，而 "Air Camera" 不误伤。
    const WORD_PATTERNS: &[&str] = &["obs", "camo", "ndi", "loom", "ir camera", "ir webcam"];
    WORD_PATTERNS.iter().any(|p| contains_ascii_word(&lower, p))
}

fn is_macos_builtin_or_virtual_device_type(device_type: &str) -> bool {
    let lower = device_type.to_ascii_lowercase();
    lower.contains("builtin") || lower.contains("continuity") || lower.contains("deskview")
}

fn is_macos_external_device_type(device_type: &str) -> bool {
    matches!(
        device_type,
        "AVCaptureDeviceTypeExternal" | "AVCaptureDeviceTypeExternalUnknown"
    )
}

fn is_macos_builtin_or_virtual_transport(code: u32) -> bool {
    matches!(
        code,
        macos_fourcc::BUILTIN
            | macos_fourcc::VIRTUAL
            | macos_fourcc::PCI
            | macos_fourcc::PCIE
            | macos_fourcc::AGGREGATE
            | macos_fourcc::BLUETOOTH
            | macos_fourcc::BLUETOOTH_LE
            | macos_fourcc::AIRPLAY
            | macos_fourcc::AVB
            | macos_fourcc::NETWORK
            | macos_fourcc::WIRELESS
            | macos_fourcc::CONTINUITY_WIRED
            | macos_fourcc::CONTINUITY_WIRELESS
            | macos_fourcc::REMOTE_SCREEN
            | macos_fourcc::REMOTE_STREAMING
    )
}

fn is_macos_unknown_transport(code: Option<u32>) -> bool {
    matches!(
        code,
        None | Some(macos_fourcc::UNKNOWN)
            | Some(macos_fourcc::UNKNOWN_TAG)
            | Some(macos_fourcc::OTHER)
    )
}

fn macos_model_id_has_usb_uvc_evidence(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    (lower.contains("vendorid_") && lower.contains("productid_")) || lower.starts_with("uvc camera")
}

fn is_windows_internal_or_virtual_enumerator(enumerator: &str) -> bool {
    let upper = enumerator.trim().to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "ACPI"
            | "PCI"
            | "PCIEXPRESS"
            | "SWD"
            | "ROOT"
            | "DISPLAY"
            | "INTELCAMERA"
            | "CAMERACONTROL"
            | "UEFI"
            | "HID"
            | "HTREE"
            | "VIRTUAL"
    )
}

fn is_windows_internal_or_virtual_symlink(link: &str) -> bool {
    let lower = link.trim().to_ascii_lowercase();
    const PREFIXES: &[&str] = &[
        "\\\\?\\acpi#",
        "\\??\\acpi#",
        "acpi#",
        "\\\\?\\pci#",
        "\\??\\pci#",
        "pci#",
        "\\\\?\\root#",
        "\\??\\root#",
        "root#",
        "\\\\?\\swd#",
        "\\??\\swd#",
        "swd#",
        "\\\\?\\display#",
        "\\??\\display#",
        "display#",
        "\\\\?\\avshws#",
        "\\\\?\\virtual",
    ];
    PREFIXES.iter().any(|p| lower.starts_with(p))
}

fn is_windows_usb_symlink(link: &str) -> bool {
    let lower = link.trim().to_ascii_lowercase();
    let usb_prefix = lower.starts_with("\\\\?\\usb#")
        || lower.starts_with("\\??\\usb#")
        || lower.starts_with("usb#")
        || lower.starts_with("\\\\?\\usbvideo#");
    usb_prefix && lower.contains("vid_") && lower.contains("pid_")
}

fn classify_macos(attrs: &CameraDeviceAttributes<'_>) -> CameraDeviceKind {
    // 1. 优先依据系统真实 deviceType 排除内置 / Continuity / DeskView
    if let Some(dt) = attrs.macos_device_type
        && is_macos_builtin_or_virtual_device_type(dt)
    {
        return CameraDeviceKind::BuiltinOrVirtual;
    }

    // 2. 依据系统真实 transportType FourCC 排除内置 / 虚拟 / PCI / 无线 / Continuity / 远程流
    if let Some(code) = attrs.macos_transport_type
        && is_macos_builtin_or_virtual_transport(code)
    {
        return CameraDeviceKind::BuiltinOrVirtual;
    }

    // 3. 名称与 modelID 命中内置/虚拟规则即硬排除（防止 CMIO 虚拟相机伪装 External + transport=0）
    if is_builtin_or_virtual_name(attrs.name)
        || attrs.macos_model_id.is_some_and(is_builtin_or_virtual_name)
    {
        return CameraDeviceKind::BuiltinOrVirtual;
    }

    // 4. 系统明确上报 USB FourCC，或外部设备带真实 UVC VendorID/ProductID 硬件标识
    if attrs.macos_transport_type == Some(macos_fourcc::USB) {
        return CameraDeviceKind::ExternalUsb;
    }
    if attrs
        .macos_model_id
        .is_some_and(macos_model_id_has_usb_uvc_evidence)
        && is_macos_unknown_transport(attrs.macos_transport_type)
    {
        return CameraDeviceKind::ExternalUsb;
    }

    // 5. macOS External / ExternalUnknown 且非明确内置/虚拟名称，但缺乏 USB 传输确认：
    //    保留为可识别的 Unknown 分类（不被误归为 BuiltinOrVirtual，但抓拍入口仍 fail-closed 拒绝）。
    if attrs
        .macos_device_type
        .is_some_and(is_macos_external_device_type)
    {
        return CameraDeviceKind::Unknown;
    }

    CameraDeviceKind::Unknown
}

fn classify_windows(attrs: &CameraDeviceAttributes<'_>) -> CameraDeviceKind {
    // 1. ACPI _PLD 物理位置：位于笔记本顶盖（Lid）或内部不可见面板即硬判内置
    if let Some(pld) = attrs.windows_pld {
        if pld.lid || !pld.user_visible {
            return CameraDeviceKind::BuiltinOrVirtual;
        }
        // Front(4) / Back(5) 机身面板且非扩展坞、非明确可热插拔设备：判定为内置摄像头
        if !pld.dock && matches!(pld.panel, 4 | 5) && attrs.windows_removable != Some(true) {
            return CameraDeviceKind::BuiltinOrVirtual;
        }
    }

    // 2. 位于本机固定机箱容器且非可热插拔外设 -> 判定为内置摄像头
    if attrs.windows_in_local_container == Some(true) && attrs.windows_removable != Some(true) {
        return CameraDeviceKind::BuiltinOrVirtual;
    }

    // 3. 枚举器或符号链接明确属于 ACPI / PCI / SWD / ROOT / DISPLAY -> 内置或虚拟
    if attrs
        .windows_enumerator
        .is_some_and(is_windows_internal_or_virtual_enumerator)
        || attrs
            .windows_symbolic_link
            .is_some_and(is_windows_internal_or_virtual_symlink)
    {
        return CameraDeviceKind::BuiltinOrVirtual;
    }

    // 4. 展示名或总线上报设备描述命中内置/虚拟规则 -> 硬排除
    if is_builtin_or_virtual_name(attrs.name)
        || attrs
            .windows_bus_reported_desc
            .is_some_and(is_builtin_or_virtual_name)
    {
        return CameraDeviceKind::BuiltinOrVirtual;
    }

    // 5. PnP 明确标记不可热插拔（如笔记本内部直连 USB 总线的摄像头）-> 硬排除
    if attrs.windows_removable == Some(false) {
        return CameraDeviceKind::BuiltinOrVirtual;
    }

    // 6. 明确的外置 USB 设备：不仅要求 USB 符号链接 / USB 枚举器，还必须经 PnP 真实属性
    //    证实为可热插拔（CM_DEVCAP_REMOVABLE == true）或位于本机机身容器外（InLocalMachineContainer == false）；
    //    若 PnP 查询失败两者均未知，一律返回 Unknown（宁可漏认也绝不冒险放行笔记本内置 USB 摄像头）。
    let usb_link = attrs
        .windows_symbolic_link
        .is_some_and(is_windows_usb_symlink);
    let usb_enum = attrs
        .windows_enumerator
        .is_some_and(|e| e.trim().eq_ignore_ascii_case("USB"));
    let pnp_confirmed_external =
        attrs.windows_removable == Some(true) || attrs.windows_in_local_container == Some(false);
    if (usb_link || (usb_enum && attrs.windows_symbolic_link.is_some())) && pnp_confirmed_external {
        return CameraDeviceKind::ExternalUsb;
    }

    CameraDeviceKind::Unknown
}

/// 综合系统真实硬件属性与名称规则，将摄像头分类为 `ExternalUsb` / `BuiltinOrVirtual` / `Unknown`。
pub fn classify_device_kind(attrs: &CameraDeviceAttributes<'_>) -> CameraDeviceKind {
    let has_macos = attrs.macos_device_type.is_some()
        || attrs.macos_transport_type.is_some()
        || attrs.macos_model_id.is_some();
    if has_macos {
        return classify_macos(attrs);
    }

    let has_windows = attrs.windows_symbolic_link.is_some()
        || attrs.windows_enumerator.is_some()
        || attrs.windows_bus_reported_desc.is_some()
        || attrs.windows_pld.is_some()
        || attrs.windows_in_local_container.is_some()
        || attrs.windows_removable.is_some();
    if has_windows {
        return classify_windows(attrs);
    }

    if is_builtin_or_virtual_name(attrs.name) {
        CameraDeviceKind::BuiltinOrVirtual
    } else {
        CameraDeviceKind::Unknown
    }
}

fn find_device_by_id<'a>(
    devices: &'a [LocalCameraDevice],
    target_id: &str,
) -> Option<&'a LocalCameraDevice> {
    if let Some(exact) = devices.iter().find(|d| d.id == target_id) {
        return Some(exact);
    }
    // Windows 符号链接大小写可能因注册表来源略有差异，仅做同串忽略大小写兜底，绝不匹配其他设备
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

/// 抓拍前的纯函数目标核验：只允许实时枚举列表中存在且 `is_external_usb()` 的具体 `device_id`，
/// 绝不自动回退第一台默认摄像头。
pub fn validate_capture_target<'a>(
    device_id: &str,
    devices: &'a [LocalCameraDevice],
) -> Result<&'a LocalCameraDevice, CameraError> {
    let target_id = device_id.trim();
    if target_id.is_empty() {
        return Err(CameraError::DeviceNotFound);
    }
    let device = find_device_by_id(devices, target_id).ok_or(CameraError::DeviceNotFound)?;
    if !device.kind.is_external_usb() {
        return Err(CameraError::BuiltinCameraForbidden);
    }
    Ok(device)
}

/// 查询当前系统摄像头权限状态（纯只读，绝不触发系统弹窗）。
#[cfg(feature = "native-capture")]
pub fn permission_status() -> CameraPermission {
    platform::permission_status()
}

/// 阻塞请求系统摄像头权限（**仅供桌面主窗口「测试拍一张」显式调用，语音路径严禁调用**）。
#[cfg(feature = "native-capture")]
pub fn request_permission() -> CameraPermission {
    platform::request_permission()
}

/// 枚举当前连接的本地摄像头并分类（只读系统元数据，**不打开视频流、不亮指示灯**）。
#[cfg(feature = "native-capture")]
pub fn list_devices() -> Result<Vec<LocalCameraDevice>, CameraError> {
    platform::list_devices()
}

/// 按需从指定外置 USB 摄像头抓取 1 帧并编码为 JPEG。
///
/// - **绝不触发系统首次权限弹窗**（未授权直接返回 `PermissionNotDetermined` / `PermissionDenied`）。
/// - **双重校验**：先经实时 [`list_devices`] 核验 `device_id` 存在且为 [`CameraDeviceKind::ExternalUsb`]，
///   平台实现打开流前再对实时系统设备句柄二次复核；绝不回退默认摄像头。
/// - 收到首帧后丢弃约 450 ms 预热帧等待自动曝光稳定，缩放长边至 `max_edge`（0 默认 1280，
///   夹紧到 `160..=4096`），编码 JPEG 质量 85，立即停止会话并释放句柄灭灯。
#[cfg(feature = "native-capture")]
pub fn capture_jpeg(
    device_id: &str,
    max_edge: u32,
    budget: Duration,
    cancel: &AtomicBool,
) -> Result<CapturedFrame, CameraError> {
    let perm = permission_status();
    if perm == CameraPermission::Unsupported {
        return Err(CameraError::UnsupportedPlatform);
    }
    if cancel.load(Ordering::Acquire) {
        return Err(CameraError::Cancelled);
    }
    if device_id.trim().is_empty() {
        return Err(CameraError::DeviceNotFound);
    }
    match perm {
        CameraPermission::Authorized => {}
        CameraPermission::NotDetermined => return Err(CameraError::PermissionNotDetermined),
        CameraPermission::Denied | CameraPermission::Restricted => {
            return Err(CameraError::PermissionDenied);
        }
        CameraPermission::Unsupported => return Err(CameraError::UnsupportedPlatform),
    }

    let devices = list_devices()?;
    let target = validate_capture_target(device_id, &devices)?;
    if cancel.load(Ordering::Acquire) {
        return Err(CameraError::Cancelled);
    }

    let effective_max_edge = encode::clamp_max_edge(max_edge);
    platform::capture_jpeg_verified(&target.id, effective_max_edge, budget, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_and_virtual_names_are_detected_without_false_positives() {
        let forbidden = [
            "FaceTime HD Camera",
            "FaceTime 高清摄像头（内建）",
            "MacBook Pro 摄像头（内置）",
            "iSight Camera",
            "Zhang's iPhone Camera",
            "Continuity Camera",
            "Desk View Camera",
            "桌上视角摄像头",
            "Integrated Camera",
            "Integrated IR Camera",
            "HD User Facing",
            "Surface Camera Front",
            "Surface Camera Rear",
            "HP TrueVision HD Camera",
            "HP Wide Vision HD Camera",
            "Windows Hello IR Camera",
            "前置摄像头",
            "后置摄像头",
            "OBS Virtual Camera",
            "OBS-Camera",
            "ManyCam Virtual Webcam",
            "Snap Camera",
            "Camo",
            "Reincubate Camo Studio",
            "Iriun Webcam",
            "DroidCam Source 3",
            "EpocCam",
            "mmhmm Camera",
            "Loom Virtual Camera",
            "NVIDIA Broadcast",
            "虚拟摄像头",
        ];
        for name in forbidden {
            assert!(
                is_builtin_or_virtual_name(name),
                "expected builtin/virtual name to be blocked: {name:?}"
            );
        }

        let allowed_real_usb = [
            "HD Pro Webcam C920",
            "Logitech BRIO",
            "Logitech C270 HD WebCam",
            "OBSBOT Tiny 2",
            "OBSBOT Meet 4K",
            "Elgato Facecam",
            "Insta360 Link",
            "Razer Kiyo Pro",
            "Anker PowerConf C200",
            "USB2.0 PC CAMERA",
            "USB Video Device",
            "UVC Camera",
            "Sony Camcorder USB",
            "海康威视 USB 摄像头",
            "Air Camera USB 1080P",
        ];
        for name in allowed_real_usb {
            assert!(
                !is_builtin_or_virtual_name(name),
                "real external USB camera name must NOT be falsely blocked: {name:?}"
            );
        }
    }

    #[test]
    fn classify_macos_distinguishes_usb_builtin_virtual_and_unknown() {
        // 1. 真实外置 USB（macOS 14+ External + 'usb '）
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "HD Pro Webcam C920",
                macos_device_type: Some("AVCaptureDeviceTypeExternal"),
                macos_transport_type: Some(macos_fourcc::USB),
                macos_model_id: Some("UVC Camera VendorID_1133 ProductID_2093"),
                ..Default::default()
            }),
            CameraDeviceKind::ExternalUsb
        );

        // 2. 真实外置 USB（macOS 13 ExternalUnknown + 'usb '）
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "USB2.0 PC CAMERA",
                macos_device_type: Some("AVCaptureDeviceTypeExternalUnknown"),
                macos_transport_type: Some(macos_fourcc::USB),
                ..Default::default()
            }),
            CameraDeviceKind::ExternalUsb
        );

        // 3. 真实外置 USB（transport=0 但 modelID 含 UVC VendorID/ProductID）
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "OBSBOT Tiny 2",
                macos_device_type: Some("AVCaptureDeviceTypeExternal"),
                macos_transport_type: Some(0),
                macos_model_id: Some("UVC Camera VendorID_13712 ProductID_4"),
                ..Default::default()
            }),
            CameraDeviceKind::ExternalUsb
        );

        // 4. MacBook 内置 FaceTime HD（即使老 Intel Mac 走内部 USB 总线，BuiltIn deviceType 仍一票否决）
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "FaceTime HD Camera",
                macos_device_type: Some("AVCaptureDeviceTypeBuiltInWideAngleCamera"),
                macos_transport_type: Some(macos_fourcc::USB),
                ..Default::default()
            }),
            CameraDeviceKind::BuiltinOrVirtual
        );

        // 5. Continuity Camera（有线/无线 iPhone 互通镜头均硬拒绝）
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "Desk Camera",
                macos_device_type: Some("AVCaptureDeviceTypeContinuityCamera"),
                macos_transport_type: Some(macos_fourcc::CONTINUITY_WIRED),
                ..Default::default()
            }),
            CameraDeviceKind::BuiltinOrVirtual
        );

        // 6. Desk View Camera 硬拒绝
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "Studio Camera",
                macos_device_type: Some("AVCaptureDeviceTypeDeskViewCamera"),
                macos_transport_type: Some(0),
                ..Default::default()
            }),
            CameraDeviceKind::BuiltinOrVirtual
        );

        // 7. OBS 虚拟摄像头（即使 deviceType 上报 External、transport=0）
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "OBS Virtual Camera",
                macos_device_type: Some("AVCaptureDeviceTypeExternal"),
                macos_transport_type: Some(0),
                ..Default::default()
            }),
            CameraDeviceKind::BuiltinOrVirtual
        );

        // 8. 虚拟传输 FourCC 'virt'（即便名字未命中关键字）
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "Custom Studio Feed",
                macos_device_type: Some("AVCaptureDeviceTypeExternal"),
                macos_transport_type: Some(macos_fourcc::VIRTUAL),
                ..Default::default()
            }),
            CameraDeviceKind::BuiltinOrVirtual
        );

        // 9. macOS ExternalUnknown 且非内置/虚拟名称、无 USB 传输确认 -> 保留 Unknown 分类
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "Capture Box HDMI",
                macos_device_type: Some("AVCaptureDeviceTypeExternalUnknown"),
                macos_transport_type: Some(0),
                ..Default::default()
            }),
            CameraDeviceKind::Unknown
        );
    }

    #[test]
    fn classify_windows_distinguishes_usb_builtin_virtual_and_unknown() {
        // 1. 典型外置 USB 摄像头（removable=true, 非本地容器, 无内置 PLD）
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "HD Pro Webcam C920",
                windows_symbolic_link: Some(
                    r"\\?\usb#vid_046d&pid_082d&mi_00#6&1234abcd&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global"
                ),
                windows_enumerator: Some("USB"),
                windows_bus_reported_desc: Some("HD Pro Webcam C920"),
                windows_in_local_container: Some(false),
                windows_removable: Some(true),
                ..Default::default()
            }),
            CameraDeviceKind::ExternalUsb
        );

        // 2. 笔记本内置 USB 摄像头（即便叫通用名 "USB2.0 HD UVC WebCam"，经 Lid PLD 拦截）
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "USB2.0 HD UVC WebCam",
                windows_symbolic_link: Some(
                    r"\\?\usb#vid_13d3&pid_56a2&mi_00#6&abcd&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global"
                ),
                windows_enumerator: Some("USB"),
                windows_pld: Some(AcpiPldLocation {
                    user_visible: true,
                    dock: false,
                    lid: true,
                    panel: 4,
                }),
                windows_in_local_container: Some(true),
                windows_removable: Some(false),
                ..Default::default()
            }),
            CameraDeviceKind::BuiltinOrVirtual
        );

        // 3. 笔记本内置 USB 摄像头（无 PLD 但 InLocalMachineContainer=true 且 removable=false）
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "HD Webcam",
                windows_symbolic_link: Some(r"\\?\usb#vid_04f2&pid_b6d9&mi_00#6&1111"),
                windows_enumerator: Some("USB"),
                windows_in_local_container: Some(true),
                windows_removable: Some(false),
                ..Default::default()
            }),
            CameraDeviceKind::BuiltinOrVirtual
        );

        // 4. ACPI / MIPI 内置摄像头
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "Intel AVStream Camera",
                windows_symbolic_link: Some(
                    r"\\?\acpi#int3470#0#{e5323777-f976-4f5b-9b55-b94699c46e44}\global"
                ),
                windows_enumerator: Some("ACPI"),
                ..Default::default()
            }),
            CameraDeviceKind::BuiltinOrVirtual
        );

        // 5. SWD / ROOT 虚拟摄像头
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "Custom Virtual Feed",
                windows_symbolic_link: Some(
                    r"\\?\root#image#0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global"
                ),
                windows_enumerator: Some("ROOT"),
                ..Default::default()
            }),
            CameraDeviceKind::BuiltinOrVirtual
        );

        // 6. 台式机前面板 USB 口外接可热插拔摄像头（即使 BIOS 透传 Front 面板，removable=true + user_visible=true + lid=false 不误杀）
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "Logitech BRIO",
                windows_symbolic_link: Some(r"\\?\usb#vid_046d&pid_085e&mi_00#7&2222"),
                windows_enumerator: Some("USB"),
                windows_pld: Some(AcpiPldLocation {
                    user_visible: true,
                    dock: false,
                    lid: false,
                    panel: 4,
                }),
                windows_in_local_container: Some(false),
                windows_removable: Some(true),
                ..Default::default()
            }),
            CameraDeviceKind::ExternalUsb
        );

        // 7. 未知自定义总线驱动且无 USB VID/PID -> Unknown
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "Custom Capture Link",
                windows_symbolic_link: Some(r"\\?\custombus#dev0#0001"),
                windows_enumerator: Some("CUSTOMBUS"),
                ..Default::default()
            }),
            CameraDeviceKind::Unknown
        );

        // 8. PnP 查询失败（removable 与 in_local_container 均为 None）：
        //    即使符号链接形如 \\?\usb#vid_...&pid_... 且枚举器为 USB，也必须 fail-closed 返回 Unknown，
        //    防止笔记本内部 USB 摄像头在 PnP 失败时被误放行，且 validate_capture_target 必须拒绝。
        let pnp_missing_kind = classify_device_kind(&CameraDeviceAttributes {
            name: "USB2.0 HD UVC WebCam",
            windows_symbolic_link: Some(
                r"\\?\usb#vid_13d3&pid_56a2&mi_00#6&abcd&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global",
            ),
            windows_enumerator: Some("USB"),
            windows_in_local_container: None,
            windows_removable: None,
            ..Default::default()
        });
        assert_eq!(pnp_missing_kind, CameraDeviceKind::Unknown);
        let pnp_missing_list = [LocalCameraDevice {
            id: r"\\?\usb#vid_13d3&pid_56a2&mi_00#6&abcd".into(),
            name: "USB2.0 HD UVC WebCam".into(),
            kind: pnp_missing_kind,
            transport_detail: None,
        }];
        assert_eq!(
            validate_capture_target(&pnp_missing_list[0].id, &pnp_missing_list),
            Err(CameraError::BuiltinCameraForbidden)
        );

        // 9. PnP 仅返回 removable=true 或仅返回 in_local_container=false 二者之一即可确认外置 USB
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "USB Video Device",
                windows_symbolic_link: Some(r"\\?\usb#vid_046d&pid_082d&mi_00#6&1111"),
                windows_removable: Some(true),
                windows_in_local_container: None,
                ..Default::default()
            }),
            CameraDeviceKind::ExternalUsb
        );
        assert_eq!(
            classify_device_kind(&CameraDeviceAttributes {
                name: "USB Video Device",
                windows_symbolic_link: Some(r"\\?\usb#vid_046d&pid_082d&mi_00#6&2222"),
                windows_removable: None,
                windows_in_local_container: Some(false),
                ..Default::default()
            }),
            CameraDeviceKind::ExternalUsb
        );
    }

    #[test]
    fn parse_acpi_pld_decodes_lid_panel_and_visibility() {
        assert_eq!(parse_acpi_pld(&[0u8; 15]), None);

        // DWORD2 = user_visible(1) | dock(0<<1) | lid(1<<2) | panel(4<<3) = 1 | 4 | 32 = 37
        let mut buf = [0u8; 20];
        let dword2: u32 = 1 | (1 << 2) | (4 << 3);
        buf[8..12].copy_from_slice(&dword2.to_le_bytes());
        let pld = parse_acpi_pld(&buf).unwrap();
        assert_eq!(
            pld,
            AcpiPldLocation {
                user_visible: true,
                dock: false,
                lid: true,
                panel: 4,
            }
        );
    }

    #[test]
    fn validate_capture_target_enforces_external_usb_and_never_falls_back() {
        let devices = vec![
            LocalCameraDevice {
                id: "builtin-facetime".into(),
                name: "FaceTime HD Camera".into(),
                kind: CameraDeviceKind::BuiltinOrVirtual,
                transport_detail: Some("bltn".into()),
            },
            LocalCameraDevice {
                id: "unknown-capture".into(),
                name: "Mystery Box".into(),
                kind: CameraDeviceKind::Unknown,
                transport_detail: None,
            },
            LocalCameraDevice {
                id: "usb-c920".into(),
                name: "HD Pro Webcam C920".into(),
                kind: CameraDeviceKind::ExternalUsb,
                transport_detail: Some("usb".into()),
            },
        ];

        // 空 ID 绝不回退任何摄像头
        assert_eq!(
            validate_capture_target("", &devices),
            Err(CameraError::DeviceNotFound)
        );
        assert_eq!(
            validate_capture_target("   ", &devices),
            Err(CameraError::DeviceNotFound)
        );
        // 不存在的 ID 绝不回退
        assert_eq!(
            validate_capture_target("missing-id", &devices),
            Err(CameraError::DeviceNotFound)
        );
        // 内置摄像头硬拒绝
        assert_eq!(
            validate_capture_target("builtin-facetime", &devices),
            Err(CameraError::BuiltinCameraForbidden)
        );
        // Unknown 无法确认外置 USB 也硬拒绝
        assert_eq!(
            validate_capture_target("unknown-capture", &devices),
            Err(CameraError::BuiltinCameraForbidden)
        );
        // 明确的外置 USB 才放行
        let ok = validate_capture_target("usb-c920", &devices).unwrap();
        assert_eq!(ok.id, "usb-c920");
        assert!(ok.kind.is_external_usb());
    }

    #[cfg(feature = "native-capture")]
    #[test]
    fn capture_jpeg_honors_cancel_and_empty_device_id_without_opening_hardware() {
        let cancelled = AtomicBool::new(true);
        let res = capture_jpeg("any-id", 1280, Duration::from_secs(1), &cancelled);
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        assert_eq!(res, Err(CameraError::Cancelled));
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        assert_eq!(res, Err(CameraError::UnsupportedPlatform));

        let active = AtomicBool::new(false);
        let empty = capture_jpeg("", 1280, Duration::from_secs(1), &active);
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        assert_eq!(empty, Err(CameraError::DeviceNotFound));
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        assert_eq!(empty, Err(CameraError::UnsupportedPlatform));
    }
}
