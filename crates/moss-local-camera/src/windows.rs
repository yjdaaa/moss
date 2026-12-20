//! Windows 原生摄像头实现（Media Foundation + CfgMgr32 PnP 属性）。
//!
//! - 严格遵循零弹窗与只读枚举红线：`list_devices` 仅调用 `MFEnumDeviceSources` 与
//!   CfgMgr32 PnP 属性查询，**绝不调用 `IMFActivate::ActivateObject`**，不打开流、不亮灯。
//! - 严格遵循零内置摄像头红线：结合设备符号链接（`\\?\usb#vid_...&pid_...`）、
//!   `DEVPKEY_Device_EnumeratorName`、`DEVPKEY_Device_BusReportedDeviceDesc`、
//!   `DEVPKEY_Device_PhysicalDeviceLocation`（ACPI `_PLD`）、
//!   `DEVPKEY_Device_InLocalMachineContainer` 与 `CM_DEVCAP_REMOVABLE`（含复合 USB 父节点）
//!   精确区分外置 USB 镜头与笔记本内置/ACPI/虚拟摄像头，并在激活采集前二次复核。

use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVCAP_REMOVABLE, CM_Get_DevNode_PropertyW, CM_Get_Device_Interface_PropertyW,
    CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_BusReportedDeviceDesc, DEVPKEY_Device_Capabilities,
    DEVPKEY_Device_EnumeratorName, DEVPKEY_Device_InLocalMachineContainer,
    DEVPKEY_Device_InstanceId, DEVPKEY_Device_PhysicalDeviceLocation, DEVPROP_TYPE_BINARY,
    DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_STRING, DEVPROP_TYPE_UINT32, DEVPROPTYPE,
};
use windows::Win32::Foundation::{
    DEVPROPKEY, E_ACCESSDENIED, ERROR_SUCCESS, RPC_E_CHANGED_MODE, S_FALSE, S_OK,
};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMF2DBuffer2, IMFActivate, IMFAttributes, IMFMediaBuffer, IMFMediaEvent,
    IMFMediaSource, IMFMediaType, IMFSample, IMFSourceReader, IMFSourceReaderCallback,
    IMFSourceReaderCallback_Impl, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_E_HW_MFT_FAILED_START_STREAMING,
    MF_E_SHUTDOWN, MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED, MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_SOURCE_READER_ASYNC_CALLBACK, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_SOURCE_READERF_STREAMTICK,
    MF_VERSION, MF2DBuffer_LockFlags_Read, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromMediaSource, MFEnumDeviceSources, MFMediaType_Video, MFSTARTUP_LITE,
    MFShutdown, MFStartup, MFVideoFormat_MJPG, MFVideoFormat_NV12, MFVideoFormat_RGB24,
    MFVideoFormat_RGB32, MFVideoFormat_YUY2,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::core::{GUID, HRESULT, Interface, PCWSTR, PWSTR, Ref, implement};

use crate::encode::{self, RawFrame, RawPixelFormat};
use crate::{
    AcpiPldLocation, CameraDeviceAttributes, CameraDeviceKind, CameraError, CameraPermission,
    CapturedFrame, DEFAULT_JPEG_QUALITY, LocalCameraDevice, WARMUP_DURATION, classify_device_kind,
    parse_acpi_pld,
};

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_bytes_to_string(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 2 {
        return None;
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&ch| ch != 0)
        .collect();
    if units.is_empty() {
        None
    } else {
        Some(String::from_utf16_lossy(&units))
    }
}

fn read_reg_sz(root: HKEY, subkey: &str, value_name: &str) -> Option<String> {
    let subkey_w = to_wide_null(subkey);
    let value_w = to_wide_null(value_name);
    let mut size: u32 = 0;
    // SAFETY: 只读查询 Windows 隐私设置注册表值长度，无写入或弹窗副作用。
    let rc = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(value_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS || size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let rc = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(value_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    buf.truncate(size as usize);
    wide_bytes_to_string(&buf)
}

pub fn permission_status() -> CameraPermission {
    // 检查 Windows 10/11 系统摄像头隐私开关（只读，不弹窗）：
    // 任一层显式设为 "Deny" 时直接返回 Denied，其余返回 Authorized。
    const CONSENT_KEY: &str =
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam";
    const NON_PACKAGED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam\NonPackaged";

    for (root, key) in [
        (HKEY_LOCAL_MACHINE, CONSENT_KEY),
        (HKEY_CURRENT_USER, CONSENT_KEY),
        (HKEY_CURRENT_USER, NON_PACKAGED_KEY),
    ] {
        if let Some(val) = read_reg_sz(root, key, "Value")
            && val.trim().eq_ignore_ascii_case("Deny")
        {
            return CameraPermission::Denied;
        }
    }
    CameraPermission::Authorized
}

pub fn request_permission() -> CameraPermission {
    // Win32 桌面程序无系统模态摄像头授权弹窗，由 Windows 隐私设置控制。
    permission_status()
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init() -> Result<Self, CameraError> {
        // SAFETY: 在当前线程初始化 MTA COM；若宿主线程（如 Tauri STA）已初始化则复用不重复反初始化。
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(CameraError::CaptureFailed(format!(
                "初始化 Windows COM 失败：0x{:08x}",
                hr.0 as u32
            )))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: 与本次成功调用的 CoInitializeEx 成对反初始化。
            unsafe { CoUninitialize() };
        }
    }
}

struct MfGuard;

impl MfGuard {
    fn startup() -> Result<Self, CameraError> {
        // SAFETY: 与 Drop 中的 MFShutdown 成对调用。
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.map_err(|err| {
            CameraError::CaptureFailed(format!("启动 Windows Media Foundation 失败：{err}"))
        })?;
        Ok(Self)
    }
}

impl Drop for MfGuard {
    fn drop(&mut self) {
        // SAFETY: 释放 Media Foundation 引用计数。
        let _ = unsafe { MFShutdown() };
    }
}

struct MediaSourceGuard {
    source: IMFMediaSource,
}

impl Drop for MediaSourceGuard {
    fn drop(&mut self) {
        // SAFETY: 显式关闭 IMFMediaSource 确保摄像头驱动立即释放句柄并熄灭指示灯。
        let _ = unsafe { self.source.Shutdown() };
    }
}

struct BufferLock2D2Guard<'a> {
    buf: &'a IMF2DBuffer2,
}

impl Drop for BufferLock2D2Guard<'_> {
    fn drop(&mut self) {
        // SAFETY: 与成功调用的 Lock2DSize 成对解锁。
        let _ = unsafe { self.buf.Unlock2D() };
    }
}

struct BufferLock2DGuard<'a> {
    buf: &'a IMF2DBuffer,
}

impl Drop for BufferLock2DGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: 与成功调用的 Lock2D 成对解锁。
        let _ = unsafe { self.buf.Unlock2D() };
    }
}

struct BufferLock1DGuard<'a> {
    buf: &'a IMFMediaBuffer,
}

impl Drop for BufferLock1DGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: 与成功调用的 Lock 成对解锁。
        let _ = unsafe { self.buf.Unlock() };
    }
}

fn mf_get_string(attrs: &IMFAttributes, key: &GUID) -> Option<String> {
    let mut ptr = PWSTR::null();
    let mut len: u32 = 0;
    // SAFETY: GetAllocatedString 使用 CoTaskMemAlloc 分配空终止 UTF-16 缓冲区，须由 CoTaskMemFree 释放。
    let ok = unsafe { attrs.GetAllocatedString(key, &mut ptr, &mut len) }.is_ok();
    if !ok || ptr.is_null() {
        return None;
    }
    let slice_w = unsafe { slice::from_raw_parts(ptr.0, len as usize) };
    let text = String::from_utf16_lossy(slice_w);
    unsafe { CoTaskMemFree(Some(ptr.0.cast())) };
    Some(text)
}

fn enum_video_activates() -> Result<Vec<IMFActivate>, CameraError> {
    let mut attrs: Option<IMFAttributes> = None;
    // SAFETY: 创建 1 槽位属性包用于筛选视频采集源。
    unsafe { MFCreateAttributes(&mut attrs, 1) }.map_err(|err| {
        CameraError::CaptureFailed(format!("创建 Media Foundation 属性失败：{err}"))
    })?;
    let attrs = attrs
        .ok_or_else(|| CameraError::CaptureFailed("Media Foundation 返回空属性对象".into()))?;
    unsafe {
        attrs.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )
    }
    .map_err(|err| CameraError::CaptureFailed(format!("设置视频源枚举属性失败：{err}")))?;

    let mut raw_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count: u32 = 0;
    // SAFETY: 仅枚举视频采集设备元数据，不激活设备、不打开流、不亮灯。
    unsafe { MFEnumDeviceSources(&attrs, &mut raw_ptr, &mut count) }
        .map_err(|err| CameraError::CaptureFailed(format!("枚举 Windows 视频设备失败：{err}")))?;

    let mut activates = Vec::with_capacity(count as usize);
    if !raw_ptr.is_null() {
        for i in 0..count as usize {
            // SAFETY: MFEnumDeviceSources 分配了 count 个 COM 指针（各自已 AddRef），
            // 用 ptr::read 接管所有权后立即 CoTaskMemFree 释放外层数组，确保零泄漏。
            if let Some(act) = unsafe { std::ptr::read(raw_ptr.add(i)) } {
                activates.push(act);
            }
        }
        unsafe { CoTaskMemFree(Some(raw_ptr.cast())) };
    }
    Ok(activates)
}

fn cm_get_interface_property(symlink: &str, key: &DEVPROPKEY) -> Option<(DEVPROPTYPE, Vec<u8>)> {
    let symlink_w = to_wide_null(symlink);
    let mut prop_type = DEVPROPTYPE(0);
    let mut size: u32 = 0;
    // SAFETY: 两次调用模式（先查大小再读缓冲），纯只读 PnP 查询。
    let cr = unsafe {
        CM_Get_Device_Interface_PropertyW(
            PCWSTR(symlink_w.as_ptr()),
            key,
            &mut prop_type,
            None,
            &mut size,
            0,
        )
    };
    if (cr != CR_BUFFER_SMALL && cr != CR_SUCCESS) || size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let cr = unsafe {
        CM_Get_Device_Interface_PropertyW(
            PCWSTR(symlink_w.as_ptr()),
            key,
            &mut prop_type,
            Some(buf.as_mut_ptr()),
            &mut size,
            0,
        )
    };
    if cr != CR_SUCCESS {
        return None;
    }
    buf.truncate(size as usize);
    Some((prop_type, buf))
}

fn cm_get_devnode_property(devinst: u32, key: &DEVPROPKEY) -> Option<(DEVPROPTYPE, Vec<u8>)> {
    let mut prop_type = DEVPROPTYPE(0);
    let mut size: u32 = 0;
    // SAFETY: 纯只读 PnP devnode 属性查询。
    let cr = unsafe { CM_Get_DevNode_PropertyW(devinst, key, &mut prop_type, None, &mut size, 0) };
    if (cr != CR_BUFFER_SMALL && cr != CR_SUCCESS) || size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let cr = unsafe {
        CM_Get_DevNode_PropertyW(
            devinst,
            key,
            &mut prop_type,
            Some(buf.as_mut_ptr()),
            &mut size,
            0,
        )
    };
    if cr != CR_SUCCESS {
        return None;
    }
    buf.truncate(size as usize);
    Some((prop_type, buf))
}

fn cm_get_devnode_string(devinst: u32, key: &DEVPROPKEY) -> Option<String> {
    let (pt, bytes) = cm_get_devnode_property(devinst, key)?;
    if pt != DEVPROP_TYPE_STRING {
        return None;
    }
    wide_bytes_to_string(&bytes)
}

fn cm_get_devnode_bool(devinst: u32, key: &DEVPROPKEY) -> Option<bool> {
    let (pt, bytes) = cm_get_devnode_property(devinst, key)?;
    if pt != DEVPROP_TYPE_BOOLEAN || bytes.is_empty() {
        return None;
    }
    // Windows DEVPROP_BOOLEAN: 0 = FALSE, 0xFF (非 0) = TRUE
    Some(bytes[0] != 0)
}

fn cm_get_devnode_u32(devinst: u32, key: &DEVPROPKEY) -> Option<u32> {
    let (pt, bytes) = cm_get_devnode_property(devinst, key)?;
    if pt != DEVPROP_TYPE_UINT32 || bytes.len() < 4 {
        return None;
    }
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn cm_get_devnode_pld(devinst: u32) -> Option<AcpiPldLocation> {
    let (pt, bytes) = cm_get_devnode_property(devinst, &DEVPKEY_Device_PhysicalDeviceLocation)?;
    if pt != DEVPROP_TYPE_BINARY {
        return None;
    }
    parse_acpi_pld(&bytes)
}

#[derive(Default)]
struct WindowsPnpInfo {
    enumerator: Option<String>,
    bus_reported_desc: Option<String>,
    pld: Option<AcpiPldLocation>,
    in_local_container: Option<bool>,
    removable: Option<bool>,
}

fn query_pnp_info(symbolic_link: &str) -> WindowsPnpInfo {
    let Some((pt, inst_bytes)) =
        cm_get_interface_property(symbolic_link, &DEVPKEY_Device_InstanceId)
    else {
        return WindowsPnpInfo::default();
    };
    if pt != DEVPROP_TYPE_STRING {
        return WindowsPnpInfo::default();
    }
    let Some(instance_id) = wide_bytes_to_string(&inst_bytes) else {
        return WindowsPnpInfo::default();
    };

    let inst_w = to_wide_null(&instance_id);
    let mut devinst: u32 = 0;
    // SAFETY: 定位当前设备接口对应的 PnP 设备节点。
    let cr = unsafe {
        CM_Locate_DevNodeW(
            &mut devinst,
            PCWSTR(inst_w.as_ptr()),
            CM_LOCATE_DEVNODE_NORMAL,
        )
    };
    if cr != CR_SUCCESS {
        return WindowsPnpInfo::default();
    }

    let mut info = WindowsPnpInfo {
        enumerator: cm_get_devnode_string(devinst, &DEVPKEY_Device_EnumeratorName),
        bus_reported_desc: cm_get_devnode_string(devinst, &DEVPKEY_Device_BusReportedDeviceDesc),
        pld: cm_get_devnode_pld(devinst),
        in_local_container: cm_get_devnode_bool(devinst, &DEVPKEY_Device_InLocalMachineContainer),
        removable: cm_get_devnode_u32(devinst, &DEVPKEY_Device_Capabilities)
            .map(|caps| (caps & CM_DEVCAP_REMOVABLE.0) != 0),
    };

    // 复合 USB 摄像头（instance_id 含 &MI_xx，如 USB\VID_046D&PID_082D&MI_00\...）的
    // CM_DEVCAP_REMOVABLE、ACPI _PLD 与总线上报描述往往挂在直接父节点（USB\VID_...&PID_...）上。
    // 仅当自身为复合 USB 子接口且父节点仍属于同一 USB 枚举器时向上读取一层，绝不越界读 USB Hub。
    if instance_id.to_ascii_lowercase().contains("&mi_") {
        let mut parent: u32 = 0;
        if unsafe { CM_Get_Parent(&mut parent, devinst, 0) } == CR_SUCCESS {
            let parent_enum = cm_get_devnode_string(parent, &DEVPKEY_Device_EnumeratorName);
            if parent_enum
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case("USB"))
            {
                if info.bus_reported_desc.is_none() {
                    info.bus_reported_desc =
                        cm_get_devnode_string(parent, &DEVPKEY_Device_BusReportedDeviceDesc);
                }
                if info.pld.is_none() {
                    info.pld = cm_get_devnode_pld(parent);
                }
                if let Some(parent_local) =
                    cm_get_devnode_bool(parent, &DEVPKEY_Device_InLocalMachineContainer)
                {
                    info.in_local_container =
                        Some(info.in_local_container.unwrap_or(false) || parent_local);
                }
                if let Some(parent_rem) = cm_get_devnode_u32(parent, &DEVPKEY_Device_Capabilities)
                    .map(|caps| (caps & CM_DEVCAP_REMOVABLE.0) != 0)
                {
                    info.removable = Some(info.removable.unwrap_or(false) || parent_rem);
                }
            }
        }
    }

    info
}

fn inspect_activate(activate: &IMFActivate) -> Option<(LocalCameraDevice, CameraDeviceKind)> {
    let attrs: IMFAttributes = activate.cast().ok()?;
    let symbolic_link = mf_get_string(
        &attrs,
        &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
    )?;
    if symbolic_link.trim().is_empty() {
        return None;
    }
    let name = mf_get_string(&attrs, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)
        .unwrap_or_else(|| "Unknown Camera".to_owned());
    let pnp = query_pnp_info(&symbolic_link);

    let kind = classify_device_kind(&CameraDeviceAttributes {
        name: &name,
        windows_symbolic_link: Some(&symbolic_link),
        windows_enumerator: pnp.enumerator.as_deref(),
        windows_bus_reported_desc: pnp.bus_reported_desc.as_deref(),
        windows_pld: pnp.pld,
        windows_in_local_container: pnp.in_local_container,
        windows_removable: pnp.removable,
        ..Default::default()
    });

    let mut detail_parts = Vec::new();
    if let Some(en) = &pnp.enumerator {
        detail_parts.push(format!("enum={en}"));
    }
    if let Some(rem) = pnp.removable {
        detail_parts.push(format!("removable={rem}"));
    }
    if let Some(local) = pnp.in_local_container {
        detail_parts.push(format!("local={local}"));
    }
    if let Some(pld) = pnp.pld {
        detail_parts.push(format!(
            "pld(lid={},vis={},panel={})",
            pld.lid, pld.user_visible, pld.panel
        ));
    }
    let transport_detail = if detail_parts.is_empty() {
        None
    } else {
        Some(detail_parts.join("; "))
    };

    Some((
        LocalCameraDevice {
            id: symbolic_link,
            name,
            kind,
            transport_detail,
        },
        kind,
    ))
}

pub fn list_devices() -> Result<Vec<LocalCameraDevice>, CameraError> {
    let _com = ComGuard::init()?;
    let _mf = MfGuard::startup()?;
    let activates = enum_video_activates()?;
    let mut devices = Vec::with_capacity(activates.len());
    for act in &activates {
        if let Some((dev, _)) = inspect_activate(act) {
            devices.push(dev);
        }
    }
    Ok(devices)
}

fn map_mf_hresult(hr: HRESULT, context: &str, detail: &str) -> CameraError {
    if hr == E_ACCESSDENIED {
        CameraError::PermissionDenied
    } else if hr == MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED || hr == MF_E_SHUTDOWN {
        CameraError::Disconnected
    } else if hr == MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED
        || hr == MF_E_HW_MFT_FAILED_START_STREAMING
    {
        CameraError::DeviceBusy
    } else {
        CameraError::CaptureFailed(format!("{context}：{detail}"))
    }
}

fn map_mf_error(err: &windows::core::Error, context: &str) -> CameraError {
    map_mf_hresult(err.code(), context, &err.to_string())
}

#[derive(Clone, Copy)]
struct VideoFormatInfo {
    subtype: GUID,
    width: u32,
    height: u32,
    default_stride: i32,
}

fn read_format_info(media_type: &IMFMediaType) -> Result<VideoFormatInfo, CameraError> {
    let attrs: IMFAttributes = media_type
        .cast()
        .map_err(|err| CameraError::CaptureFailed(format!("转换媒体类型属性失败：{err}")))?;
    // SAFETY: 读取当前协商后的视频子类型、分辨率与默认步长。
    let subtype = unsafe { attrs.GetGUID(&MF_MT_SUBTYPE) }
        .map_err(|err| CameraError::CaptureFailed(format!("读取视频像素格式失败：{err}")))?;
    let packed_size = unsafe { attrs.GetUINT64(&MF_MT_FRAME_SIZE) }
        .map_err(|err| CameraError::CaptureFailed(format!("读取视频分辨率失败：{err}")))?;
    let width = (packed_size >> 32) as u32;
    let height = (packed_size & 0xFFFF_FFFF) as u32;
    let default_stride = unsafe { attrs.GetUINT32(&MF_MT_DEFAULT_STRIDE) }
        .map(|v| v as i32)
        .unwrap_or_else(|_| default_stride_for_subtype(subtype, width));
    Ok(VideoFormatInfo {
        subtype,
        width,
        height,
        default_stride,
    })
}

fn default_stride_for_subtype(subtype: GUID, width: u32) -> i32 {
    if subtype == MFVideoFormat_RGB32 {
        (width * 4) as i32
    } else if subtype == MFVideoFormat_RGB24 {
        (width * 3) as i32
    } else if subtype == MFVideoFormat_YUY2 {
        (width * 2) as i32
    } else {
        width as i32
    }
}

fn configure_reader_output(reader: &IMFSourceReader) -> Result<VideoFormatInfo, CameraError> {
    let stream_idx = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    // 优先请求 RGB32（由 MF 视频处理器自动完成 MJPG/YUV 转换），退化依次尝试 NV12、YUY2
    let preferred = [MFVideoFormat_RGB32, MFVideoFormat_NV12, MFVideoFormat_YUY2];
    for subtype in preferred {
        if let Ok(mt) = unsafe { MFCreateMediaType() } {
            let set_ok = unsafe {
                mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).is_ok()
                    && mt.SetGUID(&MF_MT_SUBTYPE, &subtype).is_ok()
                    && reader.SetCurrentMediaType(stream_idx, None, &mt).is_ok()
            };
            if set_ok {
                break;
            }
        }
    }
    let current = unsafe { reader.GetCurrentMediaType(stream_idx) }
        .map_err(|err| map_mf_error(&err, "读取协商后的视频格式失败"))?;
    read_format_info(&current)
}

fn extract_sample_frame(
    sample: &IMFSample,
    fmt: &VideoFormatInfo,
) -> Result<RawFrame, CameraError> {
    if fmt.width == 0 || fmt.height == 0 {
        return Err(CameraError::CaptureFailed("视频帧宽高为 0".into()));
    }
    // SAFETY: 将样本合并为连续缓冲区，再按 2D 缓冲优先 / 1D 缓冲兜底读取。
    let media_buf: IMFMediaBuffer = unsafe { sample.ConvertToContiguousBuffer() }
        .map_err(|err| CameraError::CaptureFailed(format!("获取样本缓冲区失败：{err}")))?;

    if fmt.subtype == MFVideoFormat_MJPG {
        let mut ptr = std::ptr::null_mut();
        let mut cur_len: u32 = 0;
        unsafe { media_buf.Lock(&mut ptr, None, Some(&mut cur_len)) }
            .map_err(|err| CameraError::CaptureFailed(format!("锁定 MJPEG 缓冲区失败：{err}")))?;
        let _unlock = BufferLock1DGuard { buf: &media_buf };
        if ptr.is_null() || cur_len == 0 {
            return Err(CameraError::CaptureFailed("MJPEG 缓冲区为空".into()));
        }
        let data = unsafe { slice::from_raw_parts(ptr, cur_len as usize) }.to_vec();
        return Ok(RawFrame {
            width: fmt.width,
            height: fmt.height,
            format: RawPixelFormat::Jpeg { data },
        });
    }

    // 优先使用 IMF2DBuffer2::Lock2DSize，可同时获得真实行步长与缓冲区总长（用于正确计算
    // NV12 硬件表面 16/32 像素垂直对齐填充，如 1080 → 1088）；不支持时退回 IMF2DBuffer::Lock2D。
    if let Ok(buf2d2) = media_buf.cast::<IMF2DBuffer2>() {
        let mut scanline0 = std::ptr::null_mut();
        let mut pitch: i32 = 0;
        let mut buf_start = std::ptr::null_mut();
        let mut buf_len: u32 = 0;
        if unsafe {
            buf2d2.Lock2DSize(
                MF2DBuffer_LockFlags_Read,
                &mut scanline0,
                &mut pitch,
                &mut buf_start,
                &mut buf_len,
            )
        }
        .is_ok()
        {
            let _unlock = BufferLock2D2Guard { buf: &buf2d2 };
            if !scanline0.is_null() && pitch != 0 {
                let total_from_scanline = if !buf_start.is_null() && buf_len > 0 {
                    let start_addr = buf_start as usize;
                    let end_addr = start_addr.saturating_add(buf_len as usize);
                    let scan_addr = scanline0 as usize;
                    if scan_addr >= start_addr && scan_addr < end_addr {
                        Some(end_addr - scan_addr)
                    } else {
                        None
                    }
                } else {
                    None
                };
                return copy_from_2d_scanline(scanline0, pitch, total_from_scanline, fmt);
            }
        }
    }

    // 回退 IMF2DBuffer::Lock2D（老驱动未实现 IMF2DBuffer2 时；此时未知总长度，NV12 按可见高度定位 UV）
    if let Ok(buf2d) = media_buf.cast::<IMF2DBuffer>() {
        let mut scanline0 = std::ptr::null_mut();
        let mut pitch: i32 = 0;
        if unsafe { buf2d.Lock2D(&mut scanline0, &mut pitch) }.is_ok() {
            let _unlock = BufferLock2DGuard { buf: &buf2d };
            if !scanline0.is_null() && pitch != 0 {
                return copy_from_2d_scanline(scanline0, pitch, None, fmt);
            }
        }
    }

    let mut ptr = std::ptr::null_mut();
    let mut cur_len: u32 = 0;
    unsafe { media_buf.Lock(&mut ptr, None, Some(&mut cur_len)) }
        .map_err(|err| CameraError::CaptureFailed(format!("锁定视频缓冲区失败：{err}")))?;
    let _unlock = BufferLock1DGuard { buf: &media_buf };
    if ptr.is_null() || cur_len == 0 {
        return Err(CameraError::CaptureFailed("视频缓冲区为空".into()));
    }
    let bytes = unsafe { slice::from_raw_parts(ptr, cur_len as usize) };
    copy_from_1d_slice(bytes, fmt)
}

fn copy_from_2d_scanline(
    scanline0: *mut u8,
    pitch: i32,
    total_from_scanline: Option<usize>,
    fmt: &VideoFormatInfo,
) -> Result<RawFrame, CameraError> {
    let w = fmt.width as usize;
    let h = fmt.height as usize;
    let abs_pitch = usize::try_from(pitch.unsigned_abs())
        .map_err(|_| CameraError::CaptureFailed("视频行步长溢出".into()))?;

    if fmt.subtype == MFVideoFormat_RGB32 {
        let row_bytes = w
            .checked_mul(4)
            .ok_or_else(|| CameraError::CaptureFailed("RGB32 行宽溢出".into()))?;
        if abs_pitch < row_bytes {
            return Err(CameraError::CaptureFailed(
                "RGB32 2D 步长小于像素行宽".into(),
            ));
        }
        let mut data = vec![0u8; row_bytes * h];
        for y in 0..h {
            // SAFETY: scanline0 指向视觉第 0 行；pitch 为负时向下移动即向低地址偏移 y * pitch，
            // 始终位于已锁定的 2D 帧内存内部。
            let src_row_ptr = unsafe { scanline0.offset(pitch as isize * y as isize) };
            let src_row = unsafe { slice::from_raw_parts(src_row_ptr, row_bytes) };
            data[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(src_row);
        }
        return Ok(RawFrame {
            width: fmt.width,
            height: fmt.height,
            format: RawPixelFormat::Bgra {
                data,
                stride: row_bytes,
                top_down: true,
            },
        });
    }

    if fmt.subtype == MFVideoFormat_RGB24 {
        let row_bytes = w
            .checked_mul(3)
            .ok_or_else(|| CameraError::CaptureFailed("RGB24 行宽溢出".into()))?;
        if abs_pitch < row_bytes {
            return Err(CameraError::CaptureFailed(
                "RGB24 2D 步长小于像素行宽".into(),
            ));
        }
        let mut data = vec![0u8; row_bytes * h];
        for y in 0..h {
            let src_row_ptr = unsafe { scanline0.offset(pitch as isize * y as isize) };
            let src_row = unsafe { slice::from_raw_parts(src_row_ptr, row_bytes) };
            data[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(src_row);
        }
        return Ok(RawFrame {
            width: fmt.width,
            height: fmt.height,
            format: RawPixelFormat::Bgr24 {
                data,
                stride: row_bytes,
                top_down: true,
            },
        });
    }

    if fmt.subtype == MFVideoFormat_YUY2 {
        let row_bytes = w
            .div_ceil(2)
            .checked_mul(4)
            .ok_or_else(|| CameraError::CaptureFailed("YUY2 行宽溢出".into()))?;
        if abs_pitch < row_bytes {
            return Err(CameraError::CaptureFailed(
                "YUY2 2D 步长小于像素行宽".into(),
            ));
        }
        let mut data = vec![0u8; row_bytes * h];
        for y in 0..h {
            let src_row_ptr = unsafe { scanline0.offset(pitch as isize * y as isize) };
            let src_row = unsafe { slice::from_raw_parts(src_row_ptr, row_bytes) };
            data[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(src_row);
        }
        return Ok(RawFrame {
            width: fmt.width,
            height: fmt.height,
            format: RawPixelFormat::Yuyv {
                data,
                stride: row_bytes,
                full_range: false,
            },
        });
    }

    if fmt.subtype == MFVideoFormat_NV12 {
        if pitch < 0 || abs_pitch < w {
            return Err(CameraError::CaptureFailed("NV12 2D 步长无效".into()));
        }
        // 通过 IMF2DBuffer2::Lock2DSize 返回的缓冲区总长推导硬件垂直对齐后的 Y 平面行跨度
        //（如 1080 → 1088）；若老驱动仅支持 IMF2DBuffer::Lock2D（total_from_scanline 为 None），
        // 无法获知垂直填充行数，仅能按可见高度 h 定位 UV 平面（优先协商的 RGB32 路径不受此影响）。
        let y_plane_rows = encode::compute_nv12_y_plane_rows(h, abs_pitch, total_from_scanline);
        let uv_rows = h.div_ceil(2);
        let y_visible_len = abs_pitch
            .checked_mul(h)
            .ok_or_else(|| CameraError::CaptureFailed("NV12 Y 平面大小溢出".into()))?;
        let uv_offset = abs_pitch
            .checked_mul(y_plane_rows)
            .ok_or_else(|| CameraError::CaptureFailed("NV12 UV 偏移溢出".into()))?;
        let uv_len = abs_pitch
            .checked_mul(uv_rows)
            .ok_or_else(|| CameraError::CaptureFailed("NV12 UV 平面大小溢出".into()))?;
        let total_needed = uv_offset
            .checked_add(uv_len)
            .ok_or_else(|| CameraError::CaptureFailed("NV12 缓冲区总长溢出".into()))?;
        if let Some(avail) = total_from_scanline
            && total_needed > avail
        {
            return Err(CameraError::CaptureFailed(format!(
                "NV12 2D 缓冲区截断：{avail} < {total_needed}"
            )));
        }
        let y_plane = unsafe { slice::from_raw_parts(scanline0, y_visible_len) }.to_vec();
        let uv_ptr = unsafe { scanline0.add(uv_offset) };
        let uv_plane = unsafe { slice::from_raw_parts(uv_ptr, uv_len) }.to_vec();
        return Ok(RawFrame {
            width: fmt.width,
            height: fmt.height,
            format: RawPixelFormat::Nv12 {
                y_plane,
                y_stride: abs_pitch,
                uv_plane,
                uv_stride: abs_pitch,
                full_range: false,
            },
        });
    }

    Err(CameraError::CaptureFailed(format!(
        "不支持的 Windows Media Foundation 视频格式：{:?}",
        fmt.subtype
    )))
}

fn copy_from_1d_slice(bytes: &[u8], fmt: &VideoFormatInfo) -> Result<RawFrame, CameraError> {
    let top_down = fmt.default_stride >= 0;
    let stride = usize::try_from(fmt.default_stride.unsigned_abs())
        .map_err(|_| CameraError::CaptureFailed("视频步长溢出".into()))?;

    if fmt.subtype == MFVideoFormat_RGB32 {
        return Ok(RawFrame {
            width: fmt.width,
            height: fmt.height,
            format: RawPixelFormat::Bgra {
                data: bytes.to_vec(),
                stride,
                top_down,
            },
        });
    }
    if fmt.subtype == MFVideoFormat_RGB24 {
        return Ok(RawFrame {
            width: fmt.width,
            height: fmt.height,
            format: RawPixelFormat::Bgr24 {
                data: bytes.to_vec(),
                stride,
                top_down,
            },
        });
    }
    if fmt.subtype == MFVideoFormat_YUY2 {
        return Ok(RawFrame {
            width: fmt.width,
            height: fmt.height,
            format: RawPixelFormat::Yuyv {
                data: bytes.to_vec(),
                stride,
                full_range: false,
            },
        });
    }
    if fmt.subtype == MFVideoFormat_NV12 {
        let h = fmt.height as usize;
        let y_plane_rows = encode::compute_nv12_y_plane_rows(h, stride, Some(bytes.len()));
        let y_visible_len = stride
            .checked_mul(h)
            .ok_or_else(|| CameraError::CaptureFailed("NV12 Y 平面大小溢出".into()))?;
        let uv_offset = stride
            .checked_mul(y_plane_rows)
            .ok_or_else(|| CameraError::CaptureFailed("NV12 UV 偏移溢出".into()))?;
        if bytes.len() < uv_offset {
            return Err(CameraError::CaptureFailed("NV12 缓冲区截断".into()));
        }
        return Ok(RawFrame {
            width: fmt.width,
            height: fmt.height,
            format: RawPixelFormat::Nv12 {
                y_plane: bytes[..y_visible_len].to_vec(),
                y_stride: stride,
                uv_plane: bytes[uv_offset..].to_vec(),
                uv_stride: stride,
                full_range: false,
            },
        });
    }

    Err(CameraError::CaptureFailed(format!(
        "不支持的 Windows Media Foundation 视频格式：{:?}",
        fmt.subtype
    )))
}

/// 已有候选帧时距离 `deadline` 的早退余量，避免为了凑齐第 3 帧而无谓超时。
const BURST_EARLY_FINISH_MARGIN: Duration = Duration::from_millis(150);

enum AsyncSampleEvent {
    Error(HRESULT),
    StreamError,
    EndOfStream,
    MediaTypeChanged,
    StreamTick,
    Empty,
    WarmupDiscarded,
    IntervalSkipped,
    Frame(Result<RawFrame, CameraError>),
}

struct AsyncCaptureState {
    fmt: VideoFormatInfo,
    first_frame_at: Option<Instant>,
    last_kept_at: Option<Instant>,
    warmup_done: bool,
    event: Option<AsyncSampleEvent>,
    stopped: bool,
}

struct AsyncCaptureShared {
    state: Mutex<AsyncCaptureState>,
    cvar: Condvar,
    warmup: Duration,
    deadline: Instant,
}

struct AsyncStopGuard {
    shared: Arc<AsyncCaptureShared>,
}

impl Drop for AsyncStopGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.shared.state.lock() {
            guard.stopped = true;
        }
        self.shared.cvar.notify_all();
    }
}

#[implement(IMFSourceReaderCallback)]
struct AsyncReaderCallback {
    shared: Arc<AsyncCaptureShared>,
}

impl IMFSourceReaderCallback_Impl for AsyncReaderCallback_Impl {
    fn OnReadSample(
        &self,
        hrstatus: HRESULT,
        _dwstreamindex: u32,
        dwstreamflags: u32,
        _lltimestamp: i64,
        psample: Ref<'_, IMFSample>,
    ) -> windows::core::Result<()> {
        let (fmt, now) = {
            let Ok(mut guard) = self.shared.state.lock() else {
                return Ok(());
            };
            if guard.stopped {
                return Ok(());
            }
            if hrstatus.is_err() {
                guard.event = Some(AsyncSampleEvent::Error(hrstatus));
                self.shared.cvar.notify_all();
                return Ok(());
            }
            if (dwstreamflags & (MF_SOURCE_READERF_ERROR.0 as u32)) != 0 {
                guard.event = Some(AsyncSampleEvent::StreamError);
                self.shared.cvar.notify_all();
                return Ok(());
            }
            if (dwstreamflags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32)) != 0 {
                guard.event = Some(AsyncSampleEvent::EndOfStream);
                self.shared.cvar.notify_all();
                return Ok(());
            }
            if (dwstreamflags & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32)) != 0 {
                guard.event = Some(AsyncSampleEvent::MediaTypeChanged);
                self.shared.cvar.notify_all();
                return Ok(());
            }
            if (dwstreamflags & (MF_SOURCE_READERF_STREAMTICK.0 as u32)) != 0 {
                guard.event = Some(AsyncSampleEvent::StreamTick);
                self.shared.cvar.notify_all();
                return Ok(());
            }
            if psample.is_none() {
                guard.event = Some(AsyncSampleEvent::Empty);
                self.shared.cvar.notify_all();
                return Ok(());
            }

            let now = Instant::now();
            let first = *guard.first_frame_at.get_or_insert(now);
            let remaining = self.shared.deadline.saturating_duration_since(now);
            if !guard.warmup_done
                && now.duration_since(first) < self.shared.warmup
                && (now == first || remaining > Duration::from_millis(200))
            {
                guard.event = Some(AsyncSampleEvent::WarmupDiscarded);
                self.shared.cvar.notify_all();
                return Ok(());
            }
            // 第 2/3 帧保持至少 BURST_MIN_INTERVAL（120 ms）间隔，3 帧覆盖 ~250 ms 便于区分手抖与 AE 收敛；
            // 临近超时（剩余 <= 200 ms）时及时接纳，避免为等间隔而误超时。
            if let Some(last_kept) = guard.last_kept_at
                && now.duration_since(last_kept) < encode::BURST_MIN_INTERVAL
                && remaining > Duration::from_millis(200)
            {
                guard.event = Some(AsyncSampleEvent::IntervalSkipped);
                self.shared.cvar.notify_all();
                return Ok(());
            }
            guard.warmup_done = true;
            (guard.fmt, now)
        };

        // 释放锁后再拷贝像素缓冲区，避免回调持锁阻塞取消/超时路径
        let extracted = match psample.as_ref() {
            Some(sample) => extract_sample_frame(sample, &fmt),
            None => Err(CameraError::CaptureFailed("回调样本为空".into())),
        };
        if let Ok(mut guard) = self.shared.state.lock()
            && !guard.stopped
        {
            if extracted.is_ok() {
                guard.last_kept_at = Some(now);
            }
            guard.event = Some(AsyncSampleEvent::Frame(extracted));
            self.shared.cvar.notify_all();
        }
        Ok(())
    }

    fn OnFlush(&self, _dwstreamindex: u32) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnEvent(
        &self,
        _dwstreamindex: u32,
        _pevent: Ref<'_, IMFMediaEvent>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

pub fn capture_jpeg_verified(
    device_id: &str,
    max_edge: u32,
    budget: Duration,
    cancel: &AtomicBool,
) -> Result<CapturedFrame, CameraError> {
    if cancel.load(Ordering::Acquire) {
        return Err(CameraError::Cancelled);
    }
    if budget.is_zero() {
        return Err(CameraError::Timeout);
    }

    let _com = ComGuard::init()?;
    let _mf = MfGuard::startup()?;

    let activates = enum_video_activates()?;
    let mut matched_activate: Option<(IMFActivate, CameraDeviceKind)> = None;
    for act in activates {
        if let Some((dev, kind)) = inspect_activate(&act)
            && (dev.id == device_id || dev.id.eq_ignore_ascii_case(device_id))
        {
            matched_activate = Some((act, kind));
            break;
        }
    }
    let (activate, live_kind) = matched_activate.ok_or(CameraError::DeviceNotFound)?;
    // 激活流前的二次硬核验：严禁打开内置、虚拟或未知类型摄像头
    if !live_kind.is_external_usb() {
        return Err(CameraError::BuiltinCameraForbidden);
    }

    let start = Instant::now();
    let deadline = start + budget;
    let warmup = WARMUP_DURATION.min(budget / 3);

    // 使用异步 IMFSourceReaderCallback：ReadSample 非阻塞立即返回，主线程在 Condvar 上以 50ms 切片
    // 等待，彻底杜绝驱动挂起/不出帧导致同步 ReadSample 永久卡死与指示灯常亮的问题。
    let shared = Arc::new(AsyncCaptureShared {
        state: Mutex::new(AsyncCaptureState {
            fmt: VideoFormatInfo {
                subtype: MFVideoFormat_RGB32,
                width: 0,
                height: 0,
                default_stride: 0,
            },
            first_frame_at: None,
            last_kept_at: None,
            warmup_done: false,
            event: None,
            stopped: false,
        }),
        cvar: Condvar::new(),
        warmup,
        deadline,
    });
    let callback: IMFSourceReaderCallback = AsyncReaderCallback {
        shared: Arc::clone(&shared),
    }
    .into();

    // SAFETY: 激活选定的外置 USB 视频源并立即挂入 MediaSourceGuard，确保任意退出路径均 Shutdown 灭灯。
    let source: IMFMediaSource = unsafe { activate.ActivateObject() }
        .map_err(|err| map_mf_error(&err, "激活外置 USB 摄像头失败"))?;
    let source_guard = MediaSourceGuard { source };
    let stop_guard = AsyncStopGuard {
        shared: Arc::clone(&shared),
    };

    let mut reader_attrs: Option<IMFAttributes> = None;
    unsafe { MFCreateAttributes(&mut reader_attrs, 2) }
        .map_err(|err| CameraError::CaptureFailed(format!("创建 SourceReader 属性失败：{err}")))?;
    let reader_attrs = reader_attrs
        .ok_or_else(|| CameraError::CaptureFailed("SourceReader 属性对象为空".into()))?;
    // 开启视频处理器，允许 Media Foundation 将 MJPG/YUY2/NV12 自动转换为 RGB32
    unsafe { reader_attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1) }
        .map_err(|err| CameraError::CaptureFailed(format!("启用视频处理器属性失败：{err}")))?;
    // 注册异步回调：将 IMFSourceReader 切换为异步非阻塞模式
    unsafe { reader_attrs.SetUnknown(&MF_SOURCE_READER_ASYNC_CALLBACK, &callback) }.map_err(
        |err| CameraError::CaptureFailed(format!("绑定异步 SourceReader 回调失败：{err}")),
    )?;

    let reader: IMFSourceReader =
        unsafe { MFCreateSourceReaderFromMediaSource(&source_guard.source, &reader_attrs) }
            .map_err(|err| map_mf_error(&err, "创建 Media Foundation SourceReader 失败"))?;

    let initial_fmt = configure_reader_output(&reader)?;
    if let Ok(mut guard) = shared.state.lock() {
        guard.fmt = initial_fmt;
    }
    let stream_idx = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

    let mut frames = Vec::with_capacity(encode::BURST_FRAME_COUNT);
    let collected_frames = loop {
        if cancel.load(Ordering::Acquire) {
            break Err(CameraError::Cancelled);
        }
        let now = Instant::now();
        let remaining = deadline.saturating_duration_since(now);
        if remaining < BURST_EARLY_FINISH_MARGIN && !frames.is_empty() {
            break Ok(frames);
        }
        if remaining.is_zero() {
            break Err(CameraError::Timeout);
        }

        if let Ok(mut guard) = shared.state.lock() {
            guard.event = None;
        }
        // 异步模式下后四个输出参数必须全部传 None（微软 MF 规范要求），本调用立即返回不阻塞。
        if let Err(err) = unsafe { reader.ReadSample(stream_idx, 0, None, None, None, None) } {
            break Err(map_mf_error(&err, "发起异步读取视频帧失败"));
        }

        let event = loop {
            if cancel.load(Ordering::Acquire) {
                break None;
            }
            let now = Instant::now();
            let remaining = deadline.saturating_duration_since(now);
            if remaining < BURST_EARLY_FINISH_MARGIN && !frames.is_empty() {
                break None;
            }
            if remaining.is_zero() {
                break None;
            }
            let wait_slice = if frames.is_empty() {
                remaining.min(Duration::from_millis(50))
            } else {
                remaining
                    .saturating_sub(BURST_EARLY_FINISH_MARGIN)
                    .min(Duration::from_millis(50))
                    .max(Duration::from_millis(1))
            };
            let mut guard = match shared.state.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            if let Some(ev) = guard.event.take() {
                break Some(ev);
            }
            let (mut guard_after, _) = match shared.cvar.wait_timeout(guard, wait_slice) {
                Ok(pair) => pair,
                Err(poisoned) => poisoned.into_inner(),
            };
            if let Some(ev) = guard_after.event.take() {
                break Some(ev);
            }
        };

        let Some(event) = event else {
            if cancel.load(Ordering::Acquire) {
                break Err(CameraError::Cancelled);
            }
            if !frames.is_empty() {
                break Ok(frames);
            }
            break Err(CameraError::Timeout);
        };

        if cancel.load(Ordering::Acquire) {
            break Err(CameraError::Cancelled);
        }

        match event {
            AsyncSampleEvent::Error(hr) => {
                let err = windows::core::Error::from(hr);
                break Err(map_mf_hresult(
                    hr,
                    "读取外置 USB 摄像头视频帧失败",
                    &err.to_string(),
                ));
            }
            AsyncSampleEvent::StreamError => {
                break Err(CameraError::CaptureFailed(
                    "Media Foundation 视频流上报错误".into(),
                ));
            }
            AsyncSampleEvent::EndOfStream => break Err(CameraError::Disconnected),
            AsyncSampleEvent::MediaTypeChanged => {
                let updated = match unsafe { reader.GetCurrentMediaType(stream_idx) } {
                    Ok(mt) => mt,
                    Err(err) => break Err(map_mf_error(&err, "刷新视频媒体类型失败")),
                };
                let new_fmt = match read_format_info(&updated) {
                    Ok(f) => f,
                    Err(err) => break Err(err),
                };
                if let Ok(mut guard) = shared.state.lock() {
                    guard.fmt = new_fmt;
                }
            }
            AsyncSampleEvent::StreamTick
            | AsyncSampleEvent::Empty
            | AsyncSampleEvent::WarmupDiscarded
            | AsyncSampleEvent::IntervalSkipped => {}
            AsyncSampleEvent::Frame(res) => match res {
                Ok(frame) => {
                    frames.push(frame);
                    if frames.len() >= encode::BURST_FRAME_COUNT {
                        break Ok(frames);
                    }
                }
                Err(err) => {
                    // 第 1 帧失败仍照常报错；若已持有 ≥1 张好帧而第 2/3 帧拷贝失败，保留好帧即刻收尾
                    if !frames.is_empty() {
                        break Ok(frames);
                    }
                    break Err(err);
                }
            },
        }
    };

    // 先标记停止并销毁 SourceReader、关闭 MediaSource 释放摄像头句柄并灭灯，最后再挑帧并编码 JPEG
    drop(stop_guard);
    drop(reader);
    drop(source_guard);
    drop(callback);

    let frames = collected_frames?;
    let sharpest = encode::pick_sharpest_frame(frames)?;
    encode::encode_raw_frame(&sharpest, max_edge, DEFAULT_JPEG_QUALITY)
}
