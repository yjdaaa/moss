//! 非 macOS / Windows 平台（如 Linux、Android）占位实现：显式返回不支持，绝不静默降级。

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::{CameraError, CameraPermission, CapturedFrame, LocalCameraDevice};

pub fn permission_status() -> CameraPermission {
    CameraPermission::Unsupported
}

pub fn request_permission() -> CameraPermission {
    CameraPermission::Unsupported
}

pub fn list_devices() -> Result<Vec<LocalCameraDevice>, CameraError> {
    Err(CameraError::UnsupportedPlatform)
}

pub fn capture_jpeg_verified(
    _device_id: &str,
    _max_edge: u32,
    _budget: Duration,
    _cancel: &AtomicBool,
) -> Result<CapturedFrame, CameraError> {
    Err(CameraError::UnsupportedPlatform)
}
