//! macOS 原生摄像头实现（AVFoundation + CoreMedia + CoreVideo）。
//!
//! - 严格遵循零弹窗红线：`permission_status` / `list_devices` / `capture_jpeg` 绝不调用
//!   `requestAccessForMediaType:completionHandler:`；仅 [`request_permission`] 供主窗口显式按钮触发。
//! - 严格遵循零内置摄像头红线：枚举读取 `deviceType`、`transportType`（FourCC）与 `modelID`，
//!   抓拍打开流前再次对实时 `AVCaptureDevice` 句柄复核 `is_external_usb()`。

use std::collections::HashSet;
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceDiscoverySession,
    AVCaptureDeviceInput, AVCaptureDevicePosition, AVCaptureDeviceType, AVCaptureOutput,
    AVCaptureSession, AVCaptureSessionPresetHigh, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeVideo,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBaseAddressOfPlane,
    CVPixelBufferGetBytesPerRow, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferIsPlanar, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA,
    kCVPixelFormatType_32RGBA, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVPixelFormatType_422YpCbCr8,
    kCVPixelFormatType_422YpCbCr8_yuvs, kCVPixelFormatType_422YpCbCr8FullRange, kCVReturnSuccess,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSProcessInfo, NSString,
};

use crate::encode::{self, RawFrame, RawPixelFormat};
use crate::{
    CameraDeviceAttributes, CameraDeviceKind, CameraError, CameraPermission, CapturedFrame,
    DEFAULT_JPEG_QUALITY, LocalCameraDevice, WARMUP_DURATION, classify_device_kind, macos_fourcc,
};

const PIX_FMT_BGRA: u32 = kCVPixelFormatType_32BGRA;
const PIX_FMT_RGBA: u32 = kCVPixelFormatType_32RGBA;
const PIX_FMT_NV12_VIDEO: u32 = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
const PIX_FMT_NV12_FULL: u32 = kCVPixelFormatType_420YpCbCr8BiPlanarFullRange;
const PIX_FMT_YUYV_VIDEO: u32 = kCVPixelFormatType_422YpCbCr8_yuvs;
const PIX_FMT_YUYV_FULL: u32 = kCVPixelFormatType_422YpCbCr8FullRange;
const PIX_FMT_UYVY: u32 = kCVPixelFormatType_422YpCbCr8;

fn video_media_type() -> Result<&'static NSString, CameraError> {
    // SAFETY: AVMediaTypeVideo 是 AVFoundation 导出的全局常量字符串。
    unsafe { AVMediaTypeVideo }.ok_or_else(|| {
        CameraError::CaptureFailed("AVFoundation 未导出 AVMediaTypeVideo 常量".into())
    })
}

pub fn permission_status() -> CameraPermission {
    let Ok(media_type) = video_media_type() else {
        return CameraPermission::Unsupported;
    };
    // SAFETY: 只读授权查询，无副作用，绝不触发系统弹窗。
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(media_type) };
    match status {
        AVAuthorizationStatus::Authorized => CameraPermission::Authorized,
        AVAuthorizationStatus::NotDetermined => CameraPermission::NotDetermined,
        AVAuthorizationStatus::Denied => CameraPermission::Denied,
        AVAuthorizationStatus::Restricted => CameraPermission::Restricted,
        _ => CameraPermission::Denied,
    }
}

pub fn request_permission() -> CameraPermission {
    let current = permission_status();
    if current != CameraPermission::NotDetermined {
        return current;
    }
    let Ok(media_type) = video_media_type() else {
        return CameraPermission::Unsupported;
    };

    let state = Arc::new((Mutex::new(None::<bool>), Condvar::new()));
    let state_cb = Arc::clone(&state);
    let block = RcBlock::new(move |granted: Bool| {
        let (lock, cvar) = &*state_cb;
        if let Ok(mut guard) = lock.lock() {
            *guard = Some(granted.as_bool());
            cvar.notify_all();
        }
    });

    // SAFETY: 仅供主窗口「测试拍一张」显式调用；回调块通过 RcBlock 持有堆内存，线程安全。
    unsafe {
        AVCaptureDevice::requestAccessForMediaType_completionHandler(media_type, &block);
    }

    let (lock, cvar) = &*state;
    let deadline = Instant::now() + Duration::from_secs(60);
    if let Ok(mut guard) = lock.lock() {
        while guard.is_none() {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if remaining.is_zero() {
                break;
            }
            match cvar.wait_timeout(guard, remaining) {
                Ok((g, result)) => {
                    guard = g;
                    if result.timed_out() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }
    permission_status()
}

/// 按当前 macOS 主版本组装安全的 `AVCaptureDeviceType` 列表，避免在旧版系统（11–13）
/// 上强链接 macOS 14 新增符号或向 DiscoverySession 传入未注册类型字符串。
fn discovery_device_types() -> Retained<NSArray<AVCaptureDeviceType>> {
    let major = NSProcessInfo::processInfo()
        .operatingSystemVersion()
        .majorVersion;
    let names: &[&str] = if major >= 14 {
        &[
            "AVCaptureDeviceTypeExternal",
            "AVCaptureDeviceTypeBuiltInWideAngleCamera",
            "AVCaptureDeviceTypeContinuityCamera",
            "AVCaptureDeviceTypeDeskViewCamera",
        ]
    } else if major >= 13 {
        &[
            "AVCaptureDeviceTypeExternalUnknown",
            "AVCaptureDeviceTypeBuiltInWideAngleCamera",
            "AVCaptureDeviceTypeDeskViewCamera",
        ]
    } else {
        &[
            "AVCaptureDeviceTypeExternalUnknown",
            "AVCaptureDeviceTypeBuiltInWideAngleCamera",
        ]
    };
    let strings: Vec<Retained<NSString>> = names.iter().map(|s| NSString::from_str(s)).collect();
    NSArray::from_retained_slice(&strings)
}

fn inspect_device(device: &AVCaptureDevice) -> (LocalCameraDevice, CameraDeviceKind) {
    // SAFETY: 以下均为 AVCaptureDevice 只读元数据属性，不会打开视频流或点亮指示灯。
    let (id, name, device_type, transport_raw, model_id) = unsafe {
        (
            device.uniqueID().to_string(),
            device.localizedName().to_string(),
            device.deviceType().to_string(),
            device.transportType() as u32,
            device.modelID().to_string(),
        )
    };
    let kind = classify_device_kind(&CameraDeviceAttributes {
        name: &name,
        macos_device_type: Some(&device_type),
        macos_transport_type: Some(transport_raw),
        macos_model_id: Some(&model_id),
        ..Default::default()
    });
    let transport_detail = format!(
        "transport={}; deviceType={device_type}",
        macos_fourcc::format(transport_raw)
    );
    let info = LocalCameraDevice {
        id,
        name,
        kind,
        transport_detail: Some(transport_detail),
    };
    (info, kind)
}

pub fn list_devices() -> Result<Vec<LocalCameraDevice>, CameraError> {
    let media_type = video_media_type()?;
    let device_types = discovery_device_types();
    // SAFETY: 只读枚举系统摄像头元数据，不触发授权弹窗、不打开流、不亮灯。
    let session = unsafe {
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &device_types,
            Some(media_type),
            AVCaptureDevicePosition::Unspecified,
        )
    };
    let devices = unsafe { session.devices() };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let count = devices.count();
    for i in 0..count {
        let device = devices.objectAtIndex(i);
        let connected = unsafe { device.isConnected() };
        if !connected {
            continue;
        }
        let (info, _) = inspect_device(&device);
        if info.id.is_empty() || !seen.insert(info.id.clone()) {
            continue;
        }
        out.push(info);
    }
    Ok(out)
}

/// 已有候选帧时距离 `deadline` 的早退余量，避免为了凑齐第 3 帧而无谓超时。
const BURST_EARLY_FINISH_MARGIN: Duration = Duration::from_millis(150);

struct CaptureSlot {
    first_frame_at: Option<Instant>,
    last_kept_at: Option<Instant>,
    frames: Vec<RawFrame>,
    error: Option<CameraError>,
    done: bool,
}

struct CaptureShared {
    slot: Mutex<CaptureSlot>,
    cvar: Condvar,
    warmup: Duration,
    deadline: Instant,
    cancel: Arc<AtomicBool>,
}

struct PixelBufferLockGuard<'a> {
    buf: &'a CVPixelBuffer,
}

impl Drop for PixelBufferLockGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: 与成功调用的 CVPixelBufferLockBaseAddress 成对使用同一 ReadOnly 标志。
        unsafe {
            CVPixelBufferUnlockBaseAddress(self.buf, CVPixelBufferLockFlags::ReadOnly);
        }
    }
}

fn copy_pixel_buffer(pixel_buffer: &CVPixelBuffer) -> Result<RawFrame, CameraError> {
    // SAFETY: 只读锁定像素缓冲区，RAII 守卫确保任意退出路径均成对解锁。
    let lock_rc =
        unsafe { CVPixelBufferLockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::ReadOnly) };
    if lock_rc != kCVReturnSuccess {
        return Err(CameraError::CaptureFailed(format!(
            "锁定视频帧缓冲区失败（CVReturn={lock_rc}）"
        )));
    }
    let _unlock = PixelBufferLockGuard { buf: pixel_buffer };

    let width = CVPixelBufferGetWidth(pixel_buffer);
    let height = CVPixelBufferGetHeight(pixel_buffer);
    let width_u32 =
        u32::try_from(width).map_err(|_| CameraError::CaptureFailed("视频帧宽度溢出".into()))?;
    let height_u32 =
        u32::try_from(height).map_err(|_| CameraError::CaptureFailed("视频帧高度溢出".into()))?;
    if width == 0 || height == 0 {
        return Err(CameraError::CaptureFailed("视频帧尺寸为空".into()));
    }

    let pix_fmt = CVPixelBufferGetPixelFormatType(pixel_buffer);
    let is_planar = CVPixelBufferIsPlanar(pixel_buffer);

    if is_planar && matches!(pix_fmt, PIX_FMT_NV12_VIDEO | PIX_FMT_NV12_FULL) {
        let y_ptr = CVPixelBufferGetBaseAddressOfPlane(pixel_buffer, 0) as *const u8;
        let uv_ptr = CVPixelBufferGetBaseAddressOfPlane(pixel_buffer, 1) as *const u8;
        if y_ptr.is_null() || uv_ptr.is_null() {
            return Err(CameraError::CaptureFailed("NV12 平面指针为空".into()));
        }
        let y_stride = CVPixelBufferGetBytesPerRowOfPlane(pixel_buffer, 0);
        let y_h = CVPixelBufferGetHeightOfPlane(pixel_buffer, 0);
        let uv_stride = CVPixelBufferGetBytesPerRowOfPlane(pixel_buffer, 1);
        let uv_h = CVPixelBufferGetHeightOfPlane(pixel_buffer, 1);
        let y_len = y_stride
            .checked_mul(y_h)
            .ok_or_else(|| CameraError::CaptureFailed("NV12 Y 平面大小溢出".into()))?;
        let uv_len = uv_stride
            .checked_mul(uv_h)
            .ok_or_else(|| CameraError::CaptureFailed("NV12 UV 平面大小溢出".into()))?;
        // SAFETY: pixel_buffer 已 ReadOnly 锁定，基址在 y_len / uv_len 范围内可读。
        let y_plane = unsafe { slice::from_raw_parts(y_ptr, y_len) }.to_vec();
        let uv_plane = unsafe { slice::from_raw_parts(uv_ptr, uv_len) }.to_vec();
        return Ok(RawFrame {
            width: width_u32,
            height: height_u32,
            format: RawPixelFormat::Nv12 {
                y_plane,
                y_stride,
                uv_plane,
                uv_stride,
                full_range: pix_fmt == PIX_FMT_NV12_FULL,
            },
        });
    }

    let base_ptr = CVPixelBufferGetBaseAddress(pixel_buffer) as *const u8;
    if base_ptr.is_null() {
        return Err(CameraError::CaptureFailed("视频帧像素基址为空".into()));
    }
    let stride = CVPixelBufferGetBytesPerRow(pixel_buffer);
    let total_len = stride
        .checked_mul(height)
        .ok_or_else(|| CameraError::CaptureFailed("视频帧缓冲区大小溢出".into()))?;
    // SAFETY: pixel_buffer 已 ReadOnly 锁定，base_ptr 在 total_len 字节范围内可读。
    let data = unsafe { slice::from_raw_parts(base_ptr, total_len) }.to_vec();

    let format = match pix_fmt {
        PIX_FMT_BGRA => RawPixelFormat::Bgra {
            data,
            stride,
            top_down: true,
        },
        PIX_FMT_RGBA => RawPixelFormat::Rgba { data, stride },
        PIX_FMT_YUYV_VIDEO => RawPixelFormat::Yuyv {
            data,
            stride,
            full_range: false,
        },
        PIX_FMT_YUYV_FULL => RawPixelFormat::Yuyv {
            data,
            stride,
            full_range: true,
        },
        PIX_FMT_UYVY => RawPixelFormat::Uyvy {
            data,
            stride,
            full_range: false,
        },
        other => {
            return Err(CameraError::CaptureFailed(format!(
                "不支持的 macOS 像素格式：{}",
                macos_fourcc::format(other)
            )));
        }
    };
    Ok(RawFrame {
        width: width_u32,
        height: height_u32,
        format,
    })
}

struct DelegateIvars {
    shared: Arc<CaptureShared>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "MossLocalCameraSampleDelegate"]
    #[ivars = DelegateIvars]
    struct FrameCaptureDelegate;

    unsafe impl NSObjectProtocol for FrameCaptureDelegate {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for FrameCaptureDelegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        unsafe fn capture_output_did_output_sample_buffer(
            &self,
            _output: &AVCaptureOutput,
            sample_buffer: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            let shared = &self.ivars().shared;
            if shared.cancel.load(Ordering::Acquire) {
                return;
            }

            let now = Instant::now();
            {
                let Ok(mut guard) = shared.slot.lock() else {
                    return;
                };
                if guard.done
                    || guard.error.is_some()
                    || guard.frames.len() >= encode::BURST_FRAME_COUNT
                {
                    return;
                }
                let first = *guard.first_frame_at.get_or_insert(now);
                // 首帧到达后丢弃预热期内的帧，等待外置 USB 摄像头自动曝光与白平衡稳定；
                // 若临近超时（剩余 < 200 ms）且已不是首帧，则及时接纳避免无谓超时。
                let remaining = shared.deadline.saturating_duration_since(now);
                if guard.frames.is_empty()
                    && now.duration_since(first) < shared.warmup
                    && (now == first || remaining > Duration::from_millis(200))
                {
                    return;
                }
                if !guard.frames.is_empty() && remaining < BURST_EARLY_FINISH_MARGIN {
                    guard.done = true;
                    shared.cvar.notify_all();
                    return;
                }
                // 第 2/3 帧保持至少 BURST_MIN_INTERVAL（120 ms）间隔，3 帧覆盖 ~250 ms 便于区分手抖与 AE 收敛；
                // 临近超时（剩余 <= 200 ms）时及时接纳，避免为等间隔而误超时。
                if let Some(last_kept) = guard.last_kept_at
                    && now.duration_since(last_kept) < encode::BURST_MIN_INTERVAL
                    && remaining > Duration::from_millis(200)
                {
                    return;
                }
            }

            // 锁外拷贝像素缓冲区，避免阻塞主线程取消/超时检查
            // SAFETY: sample_buffer 由 AVFoundation 回调保证在本次调用期间有效。
            let extracted = match unsafe { sample_buffer.image_buffer() } {
                Some(image_buf) => copy_pixel_buffer(&image_buf),
                None => Err(CameraError::CaptureFailed(
                    "回调样本中不含图像缓冲区".into(),
                )),
            };

            if let Ok(mut guard) = shared.slot.lock() {
                if guard.done
                    || guard.error.is_some()
                    || guard.frames.len() >= encode::BURST_FRAME_COUNT
                {
                    return;
                }
                match extracted {
                    Ok(frame) => {
                        guard.frames.push(frame);
                        guard.last_kept_at = Some(now);
                        let reached_target = guard.frames.len() >= encode::BURST_FRAME_COUNT;
                        let near_deadline =
                            shared.deadline.saturating_duration_since(Instant::now())
                                < BURST_EARLY_FINISH_MARGIN;
                        if reached_target || near_deadline {
                            guard.done = true;
                            shared.cvar.notify_all();
                        }
                    }
                    Err(err) => {
                        // 第 1 帧失败仍照常报错；若已持有 ≥1 张好帧而第 2/3 帧拷贝失败，保留好帧即刻收尾
                        if guard.frames.is_empty() {
                            guard.error = Some(err);
                        }
                        guard.done = true;
                        shared.cvar.notify_all();
                    }
                }
            }
        }
    }
);

impl FrameCaptureDelegate {
    fn new(shared: Arc<CaptureShared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(DelegateIvars { shared });
        // SAFETY: NSObject::init 对已分配并设置 ivars 的子类实例是安全的。
        unsafe { msg_send![super(this), init] }
    }
}

struct CaptureSessionGuard {
    session: Retained<AVCaptureSession>,
    output: Retained<AVCaptureVideoDataOutput>,
    input: Retained<AVCaptureDeviceInput>,
    running: bool,
}

impl Drop for CaptureSessionGuard {
    fn drop(&mut self) {
        // SAFETY: 无论正常出图、取消还是超时，立刻停止会话并解绑回调与输入，确保摄像头指示灯熄灭。
        unsafe {
            if self.running {
                self.session.stopRunning();
            }
            self.output.setSampleBufferDelegate_queue(None, None);
            self.session.beginConfiguration();
            self.session.removeOutput(&self.output);
            self.session.removeInput(&self.input);
            self.session.commitConfiguration();
        }
    }
}

fn bgra_video_settings() -> Retained<NSDictionary<NSString, AnyObject>> {
    // SAFETY: kCVPixelBufferPixelFormatTypeKey 是 CoreVideo 全局 CFStringRef，
    // CoreFoundation 与 Foundation 的 CFString / NSString 具备 ABI 级免费桥接保证。
    let key: &NSString = unsafe {
        let cf_ptr: *const _ = kCVPixelBufferPixelFormatTypeKey;
        &*cf_ptr.cast::<NSString>()
    };
    let val = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
    let val_obj: &AnyObject = &val;
    NSDictionary::from_slices(&[key], &[val_obj])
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

    let id_ns = NSString::from_str(device_id);
    // SAFETY: 按唯一 ID 查找设备，不打开流、不触发权限弹窗。
    let device = unsafe { AVCaptureDevice::deviceWithUniqueID(&id_ns) }
        .ok_or(CameraError::DeviceNotFound)?;

    if !unsafe { device.isConnected() } {
        return Err(CameraError::Disconnected);
    }
    if unsafe { device.isInUseByAnotherApplication() } {
        return Err(CameraError::DeviceBusy);
    }

    // 打开输入流前的二次硬核验（防枚举到打开之间 TOCTOU 漂移），绝不允许内置/虚拟镜头
    let (_, live_kind) = inspect_device(&device);
    if !live_kind.is_external_usb() {
        return Err(CameraError::BuiltinCameraForbidden);
    }

    if budget.is_zero() {
        return Err(CameraError::Timeout);
    }

    let start = Instant::now();
    let deadline = start + budget;
    let warmup = WARMUP_DURATION.min(budget / 3);

    // SAFETY: 配置 AVCaptureSession + 设备输入 + BGRA 视频输出
    let session = unsafe { AVCaptureSession::new() };
    let input =
        unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }.map_err(|err| {
            if unsafe { device.isInUseByAnotherApplication() } {
                CameraError::DeviceBusy
            } else {
                CameraError::CaptureFailed(format!(
                    "无法打开外置 USB 摄像头输入：{}",
                    err.localizedDescription()
                ))
            }
        })?;
    let output = unsafe { AVCaptureVideoDataOutput::new() };

    unsafe {
        session.beginConfiguration();
        if session.canSetSessionPreset(AVCaptureSessionPresetHigh) {
            session.setSessionPreset(AVCaptureSessionPresetHigh);
        }
        if !session.canAddInput(&input) {
            session.commitConfiguration();
            return Err(CameraError::CaptureFailed(
                "AVCaptureSession 拒绝挂载该外置 USB 摄像头输入".into(),
            ));
        }
        session.addInput(&input);

        output.setAlwaysDiscardsLateVideoFrames(true);
        let settings = bgra_video_settings();
        output.setVideoSettings(Some(&settings));
        if !session.canAddOutput(&output) {
            session.removeInput(&input);
            session.commitConfiguration();
            return Err(CameraError::CaptureFailed(
                "AVCaptureSession 拒绝挂载视频帧输出".into(),
            ));
        }
        session.addOutput(&output);
        session.commitConfiguration();
    }

    let cancel_mirror = Arc::new(AtomicBool::new(cancel.load(Ordering::Acquire)));
    let shared = Arc::new(CaptureShared {
        slot: Mutex::new(CaptureSlot {
            first_frame_at: None,
            last_kept_at: None,
            frames: Vec::with_capacity(encode::BURST_FRAME_COUNT),
            error: None,
            done: false,
        }),
        cvar: Condvar::new(),
        warmup,
        deadline,
        cancel: Arc::clone(&cancel_mirror),
    });

    let delegate = FrameCaptureDelegate::new(Arc::clone(&shared));
    let queue = DispatchQueue::new("com.moss.local-camera.capture", DispatchQueueAttr::SERIAL);

    let mut session_guard = CaptureSessionGuard {
        session,
        output,
        input,
        running: false,
    };

    unsafe {
        session_guard.output.setSampleBufferDelegate_queue(
            Some(ProtocolObject::from_ref(&*delegate)),
            Some(&queue),
        );
        session_guard.session.startRunning();
    }
    session_guard.running = true;

    let collected_frames = loop {
        if cancel.load(Ordering::Acquire) {
            cancel_mirror.store(true, Ordering::Release);
            if let Ok(mut guard) = shared.slot.lock() {
                guard.done = true;
            }
            break Err(CameraError::Cancelled);
        }
        if !unsafe { device.isConnected() } {
            cancel_mirror.store(true, Ordering::Release);
            if let Ok(mut guard) = shared.slot.lock() {
                guard.done = true;
            }
            break Err(CameraError::Disconnected);
        }

        let now = Instant::now();
        let remaining = deadline.saturating_duration_since(now);
        let mut guard = match shared.slot.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(err) = guard.error.take() {
            guard.done = true;
            cancel_mirror.store(true, Ordering::Release);
            break Err(err);
        }
        if guard.frames.len() >= encode::BURST_FRAME_COUNT
            || (guard.done && !guard.frames.is_empty())
        {
            guard.done = true;
            cancel_mirror.store(true, Ordering::Release);
            break Ok(std::mem::take(&mut guard.frames));
        }
        if remaining < BURST_EARLY_FINISH_MARGIN && !guard.frames.is_empty() {
            guard.done = true;
            cancel_mirror.store(true, Ordering::Release);
            break Ok(std::mem::take(&mut guard.frames));
        }
        if remaining.is_zero() {
            guard.done = true;
            cancel_mirror.store(true, Ordering::Release);
            break Err(CameraError::Timeout);
        }

        let wait_slice = if guard.frames.is_empty() {
            remaining.min(Duration::from_millis(50))
        } else {
            remaining
                .saturating_sub(BURST_EARLY_FINISH_MARGIN)
                .min(Duration::from_millis(50))
                .max(Duration::from_millis(1))
        };
        let (mut guard_after, _) = match shared.cvar.wait_timeout(guard, wait_slice) {
            Ok(pair) => pair,
            Err(poisoned) => poisoned.into_inner(),
        };
        if cancel.load(Ordering::Acquire) {
            guard_after.done = true;
            cancel_mirror.store(true, Ordering::Release);
            break Err(CameraError::Cancelled);
        }
        if let Some(err) = guard_after.error.take() {
            guard_after.done = true;
            cancel_mirror.store(true, Ordering::Release);
            break Err(err);
        }
        if guard_after.frames.len() >= encode::BURST_FRAME_COUNT
            || (guard_after.done && !guard_after.frames.is_empty())
        {
            guard_after.done = true;
            cancel_mirror.store(true, Ordering::Release);
            break Ok(std::mem::take(&mut guard_after.frames));
        }
        if deadline.saturating_duration_since(Instant::now()) < BURST_EARLY_FINISH_MARGIN
            && !guard_after.frames.is_empty()
        {
            guard_after.done = true;
            cancel_mirror.store(true, Ordering::Release);
            break Ok(std::mem::take(&mut guard_after.frames));
        }
    };

    // 在挑帧、缩放与 JPEG 编码之前先停止会话并排空串行回调队列，确保摄像头句柄彻底释放并立即灭灯
    drop(session_guard);
    queue.exec_sync(|| {});
    drop(delegate);
    drop(queue);

    let frames = collected_frames?;
    let sharpest = encode::pick_sharpest_frame(frames)?;
    encode::encode_raw_frame(&sharpest, max_edge, DEFAULT_JPEG_QUALITY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_format_key_bridges_to_expected_name() {
        let dict = bgra_video_settings();
        let expected_key = NSString::from_str("PixelFormatType");
        assert!(
            dict.objectForKey(&expected_key).is_some(),
            "kCVPixelBufferPixelFormatTypeKey should bridge cleanly to PixelFormatType"
        );
    }

    #[test]
    fn list_devices_and_permission_status_run_without_opening_streams() {
        // 纯只读检查：不触发授权弹窗、不点亮指示灯
        let perm = permission_status();
        assert_ne!(perm, CameraPermission::Unsupported);
        let devices = list_devices().expect("AVFoundation 枚举不应报错");
        for dev in &devices {
            assert!(!dev.id.is_empty());
            assert!(dev.transport_detail.is_some());
            // 若机器上存在 FaceTime / BuiltIn 镜头，必须被硬判为 BuiltinOrVirtual 且 capture_jpeg 硬拒
            if dev
                .transport_detail
                .as_deref()
                .is_some_and(|d| d.contains("BuiltIn") || d.contains("Continuity"))
            {
                assert_eq!(dev.kind, CameraDeviceKind::BuiltinOrVirtual);
                assert!(!dev.kind.is_external_usb());
                let cancel = AtomicBool::new(false);
                let res = crate::capture_jpeg(&dev.id, 640, Duration::from_millis(500), &cancel);
                assert!(
                    matches!(
                        res,
                        Err(CameraError::BuiltinCameraForbidden
                            | CameraError::PermissionNotDetermined
                            | CameraError::PermissionDenied)
                    ),
                    "内置/Continuity 镜头绝不可被采集：{res:?}"
                );
            }
        }
    }
}
