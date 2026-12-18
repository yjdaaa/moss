//! NV12 opt-in device vision HTTP endpoint. No camera access or image persistence.
use std::collections::HashSet;
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{DefaultBodyLimit, Multipart, State};
use axum::http::{
    Request, StatusCode,
    header::{CACHE_CONTROL, RETRY_AFTER},
};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Extension, Json, Router, middleware};
use image::{ImageFormat, ImageReader, Limits};
use moss_voice_providers::vision::{
    MalformedDetail, MalformedKind, VisionContentType, VisionFailure, VisionFinishReason,
    VisionProvider,
};
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{DeviceRegistry, Shared, unix_now};

pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_BODY_BYTES: usize = MAX_IMAGE_BYTES + 64 * 1024;
const MAX_QUESTION_CHARS: usize = 2000;
const MODEL_TIMEOUT: Duration = Duration::from_secs(30);
/// 桌面端「摄像头」页发起抓拍时写入 `question` 的内部前缀；命中有效一次性票据时不调用外部视觉模型。
pub const CAMERA_PREVIEW_PREFIX: &str = "__moss_camera_preview__:";
const CAMERA_TICKET_TTL_SECS: u64 = 15;
const MAX_CAMERA_DEVICES: usize = 8;
const VISION_FAILURE_TTL_SECS: u64 = 60;

/// 服务端在 `/mcp/vision/explain` 收到设备拍照后记录的最近一次失败类别（不含上游原文，仅封闭枚举）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VisionFailKind {
    Busy,
    Disabled,
    Configuration,
    InvalidImage,
    Timeout,
    UnsupportedImage,
    Auth,
    Upstream,
    Malformed(MalformedDetail),
}

impl VisionFailKind {
    pub(crate) fn to_llm_message(self) -> &'static str {
        match self {
            Self::Busy => {
                "照片已传到 MOSS，摄像头正常；当前已有另一张照片正在处理，请稍后再试，不要让用户重启小智。"
            }
            Self::Disabled => {
                "照片已传到 MOSS，摄像头正常；但电脑端 MOSS 视觉看图未开启，或当前对话模型已被判定不支持看图，请引导用户在电脑 MOSS 语音中心检查视觉模型配置，不要让用户重启小智。"
            }
            Self::Configuration => {
                "照片已传到 MOSS，摄像头正常；但视觉模型配置无效，请引导用户在电脑 MOSS 语音中心检查视觉模型地址、模型名与密钥，不要让用户重启小智。"
            }
            Self::InvalidImage => {
                "照片已传到 MOSS，但上传内容不符合格式或大小要求，请重拍一次，不要让用户重启小智。"
            }
            Self::Timeout => {
                "照片已传到 MOSS，摄像头正常；但视觉模型响应超时，请稍后再试或更换更快的视觉模型，不要让用户重启小智。"
            }
            Self::UnsupportedImage => {
                "照片已传到 MOSS，摄像头正常；但当前使用的模型不支持看图，请引导用户在电脑 MOSS 语音中心配置多模态视觉模型，不要让用户重启小智。"
            }
            Self::Auth => {
                "照片已传到 MOSS，摄像头正常；但视觉模型鉴权失败，请引导用户在电脑 MOSS 语音中心核对视觉模型密钥，不要让用户重启小智。"
            }
            Self::Upstream => {
                "照片已传到 MOSS，摄像头正常；但视觉模型服务返回异常，请稍后再试或检查电脑 MOSS 视觉模型配置，不要让用户重启小智。"
            }
            Self::Malformed(detail)
                if detail.finish_reason == VisionFinishReason::ContentFilter =>
            {
                "照片已传到 MOSS，摄像头正常；但视觉模型因内容审核未返回描述，请换个角度或说明想看的具体物体，不要让用户重启小智。"
            }
            Self::Malformed(_) => {
                "照片已传到 MOSS，摄像头正常；但视觉模型未返回可用描述，请稍后再试或在电脑 MOSS 语音中心检查视觉模型配置，不要让用户重启小智。"
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct VisionLastFailure {
    kind: VisionFailKind,
    started_at: Instant,
}

#[derive(Debug, Default)]
pub(crate) struct VisionFailureStore(Mutex<std::collections::HashMap<String, VisionLastFailure>>);

impl VisionFailureStore {
    pub(crate) fn record(&self, device: &str, kind: VisionFailKind, started_at: Instant) {
        let Ok(mut map) = self.0.lock() else { return };
        if map
            .get(device)
            .is_some_and(|current| started_at < current.started_at)
        {
            return;
        }
        if !map.contains_key(device) && map.len() >= MAX_CAMERA_DEVICES {
            let oldest = map
                .iter()
                .min_by_key(|(_, entry)| entry.started_at)
                .map(|(k, _)| k.clone());
            if let Some(key) = oldest {
                map.remove(&key);
            }
        }
        map.insert(device.to_owned(), VisionLastFailure { kind, started_at });
    }

    pub(crate) fn clear(&self, device: &str) {
        if let Ok(mut map) = self.0.lock() {
            map.remove(device);
        }
    }

    /// 消费一次失败记录；要求该次看图请求的起始时间不早于本轮 `take_photo` 下发时刻且未超过兜底 TTL，
    /// 避免上一轮迟到的 30 秒看图超时覆盖下一轮真实上传失败。
    pub(crate) fn take(
        &self,
        device: &str,
        dispatched_at: Instant,
        now: Instant,
    ) -> Option<VisionFailKind> {
        let mut map = self.0.lock().ok()?;
        let entry = map.remove(device)?;
        if entry.started_at < dispatched_at {
            return None;
        }
        (now.saturating_duration_since(entry.started_at)
            <= Duration::from_secs(VISION_FAILURE_TTL_SECS))
        .then_some(entry.kind)
    }
}

/// 403 `vision_disabled` 时补写一条不含照片附件的时间线记录，避免视觉看图静默失败难以排障。
fn record_vision_disabled_trace(shared: &Shared, device_id: &str) {
    let Some(trace) = shared
        .config
        .conversation
        .as_ref()
        .and_then(|conversation| conversation.process_trace.clone())
        .filter(laser_runtime::ProcessTrace::enabled)
    else {
        return;
    };
    let trace = trace.scoped();
    let turn = shared
        .device_requests
        .lock()
        .ok()
        .and_then(|map| map.get(device_id).map(|handle| handle.turn))
        .unwrap_or(0);
    let flow = if turn > 0 {
        crate::session::turn_flow(device_id, turn)
    } else {
        crate::session::device_flow(device_id)
    };
    let mut data = json!({
        "device_id": device_id,
        "turn": turn,
        "error": "vision_disabled",
    });
    crate::session::scrub_trace_value(&mut data);
    trace.record(
        "voice",
        &flow,
        "vision",
        "设备拍照请 MOSS 看图失败：vision_disabled（视觉看图未开启或当前模型已被判定不支持看图）",
        data,
    );
}

/// The host rechecks settings/credentials on every call; never holds a globally
/// privileged vision model or shares its key with the text LLM.
pub struct VisionSession {
    pub provider: Arc<dyn VisionProvider>,
    pub generation: u64,
}
pub trait VisionFactory: Send + Sync {
    fn ready(&self) -> bool;
    fn open(&self) -> Option<VisionSession>;
    fn still_current(&self, generation: u64) -> bool;
    /// 是否把这张照片留进该设备的对话上下文（2026-10-16，默认否）。
    fn keep_in_history(&self) -> bool {
        false
    }
    /// 当用户勾选了「把照片留进对话上下文」、且当前对话模型的多模态支持度尚未探测时，
    /// 返回用于异步执行一次 8×8 合成图探测的 `VisionProvider`（已有缓存结果或无需探测时返回 `None`）。
    fn dialog_history_probe(&self) -> Option<Arc<dyn VisionProvider>> {
        None
    }
}

fn synthetic_probe_png() -> Option<Vec<u8>> {
    let mut output = Cursor::new(Vec::new());
    // 32×32 满足主流多模态模型最小宽高限制（如部分平台要求 ≥ 10×10 / ≥ 28×28 patch）
    image::DynamicImage::new_rgb8(32, 32)
        .write_to(&mut output, ImageFormat::Png)
        .ok()?;
    Some(output.into_inner())
}

#[derive(Default)]
struct ActiveDevices(Mutex<HashSet<String>>);
pub struct VisionQuotas {
    total: Arc<Semaphore>,
    devices: Arc<ActiveDevices>,
}
impl Default for VisionQuotas {
    fn default() -> Self {
        Self {
            total: Arc::new(Semaphore::new(2)),
            devices: Arc::new(ActiveDevices::default()),
        }
    }
}
pub struct QuotaGuard {
    _total: OwnedSemaphorePermit,
    device: String,
    devices: Arc<ActiveDevices>,
}
impl Drop for QuotaGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = self.devices.0.lock() {
            active.remove(&self.device);
        }
    }
}
impl VisionQuotas {
    fn take(&self, device: &str) -> Option<QuotaGuard> {
        let total = self.total.clone().try_acquire_owned().ok()?;
        let mut active = self.devices.0.lock().ok()?;
        if !active.insert(device.to_owned()) {
            return None;
        }
        drop(active);
        Some(QuotaGuard {
            _total: total,
            device: device.to_owned(),
            devices: self.devices.clone(),
        })
    }
}

#[derive(Debug, Default)]
struct VisionPhotosInner {
    min_generation: u64,
    photos: std::collections::HashMap<String, Photo>,
}

/// 2026-10-16：视觉卡片打开“把照片留在对话上下文里”时，这一张照片暂存在这里，
/// 由同一台设备的会话在下一轮开始时取走，作为一条多模态用户消息接进对话历史。
/// Phase 4 / A11：附带单调 `min_generation` 地板；任何 `vision_auth_generation < min_generation` 的迟到旧照片在写入前即被原子丢弃。
/// 只在内存、按设备只留最新一张、总量与单张大小都有上限；不落盘、不进日志与事件。
#[derive(Debug, Default)]
pub struct VisionPhotos(Mutex<VisionPhotosInner>);

#[derive(Debug, Clone)]
pub struct Photo {
    pub question: String,
    pub text: String,
    pub data_url: String,
    /// Phase 4 / A11：该张照片采集当刻的 `vision_auth_generation`（0 表示兼容旧调用方未分代次）。
    pub vision_auth_generation: u64,
}

/// 单张照片 data URL 的上限；超过就不留进上下文，避免内存与每轮费用失控。
const MAX_PHOTO_DATA_URL: usize = 4 * 1024 * 1024;
const MAX_PHOTO_DEVICES: usize = 8;

impl Photo {
    /// 转成一条多模态用户消息：只复述问题与当时的解释，不伪造新内容；若携带非零代次则绑定到消息供发网前复核。
    pub fn into_message(self) -> moss_voice_providers::ChatMessage {
        let question = self.question.chars().take(200).collect::<String>();
        let text = self.text.chars().take(400).collect::<String>();
        let content = format!("（用户刚用摄像头拍了照片，问的是：{question}。当时的解释：{text}）");
        if self.vision_auth_generation > 0 {
            moss_voice_providers::ChatMessage::photo_with_generation(
                content,
                self.data_url,
                self.vision_auth_generation,
            )
        } else {
            moss_voice_providers::ChatMessage::photo(content, self.data_url)
        }
    }
}

impl VisionPhotos {
    /// 推进单调最小允许代次并原子清空所有旧代次暂存照片（防止 A → B → A 与并发回写复活旧图，断言 A11）。
    pub fn invalidate_generation(&self, new_min_generation: u64) {
        if let Ok(mut inner) = self.0.lock() {
            if new_min_generation > inner.min_generation {
                inner.min_generation = new_min_generation;
            }
            inner.photos.clear();
        }
    }

    pub fn min_generation(&self) -> u64 {
        self.0.lock().map(|i| i.min_generation).unwrap_or(0)
    }

    pub fn put(&self, device: &str, photo: Photo) {
        if photo.data_url.len() > MAX_PHOTO_DATA_URL {
            return;
        }
        let Ok(mut inner) = self.0.lock() else {
            return;
        };
        // 检查点 1（写入前）：单调代次落后则直接丢弃，阻断迟到旧请求回写
        if inner.min_generation > 0 && photo.vision_auth_generation < inner.min_generation {
            return;
        }
        if inner.photos.len() >= MAX_PHOTO_DEVICES && !inner.photos.contains_key(device) {
            return;
        }
        inner.photos.insert(device.to_owned(), photo);
    }

    pub fn put_if_absent(&self, device: &str, photo: Photo) {
        if photo.data_url.len() > MAX_PHOTO_DATA_URL {
            return;
        }
        let Ok(mut inner) = self.0.lock() else {
            return;
        };
        if inner.min_generation > 0 && photo.vision_auth_generation < inner.min_generation {
            return;
        }
        if inner.photos.contains_key(device) || inner.photos.len() >= MAX_PHOTO_DEVICES {
            return;
        }
        inner.photos.insert(device.to_owned(), photo);
    }
    /// 取走这台设备待接进上下文的照片（只交付一次；检查点 2：若已落后当前最小代次直接丢弃）。
    pub fn take(&self, device: &str) -> Option<Photo> {
        let mut inner = self.0.lock().ok()?;
        let photo = inner.photos.remove(device)?;
        if inner.min_generation > 0 && photo.vision_auth_generation < inner.min_generation {
            return None;
        }
        Some(photo)
    }

    pub fn clear_all(&self) {
        if let Ok(mut inner) = self.0.lock() {
            inner.photos.clear();
        }
    }

    /// 预览待接进下一轮上下文的照片文本摘要（不消费照片、不克隆大图字节），供 Jev 预热对齐正式轮历史。
    pub fn peek_message(&self, device: &str) -> Option<moss_voice_providers::ChatMessage> {
        let inner = self.0.lock().ok()?;
        let photo = inner.photos.get(device)?;
        if inner.min_generation > 0 && photo.vision_auth_generation < inner.min_generation {
            return None;
        }
        Some(
            Photo {
                question: photo.question.clone(),
                text: photo.text.clone(),
                data_url: String::new(),
                vision_auth_generation: photo.vision_auth_generation,
            }
            .into_message(),
        )
    }
}

/// 桌面端「摄像头」标签页的内存帧：每台设备只留最新一张、总台数与单张字节受限，
/// 不落盘、不写 SQLite、不进事件日志；撤销设备或停止内置语音服务时立即销毁。
#[derive(Debug, Clone, serde::Serialize)]
pub struct CameraFrame {
    pub seq: u64,
    pub captured_at: u64,
    pub source: String,
    pub question: String,
    pub summary: String,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub size_bytes: usize,
    pub data_url: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CameraFrameSnapshot {
    pub unchanged: bool,
    pub pending: bool,
    pub last_error: Option<String>,
    pub error_seq: Option<u64>,
    pub frame_seq: Option<u64>,
    pub frame: Option<CameraFrame>,
}

pub struct CameraFrameInput {
    pub source: &'static str,
    pub question: String,
    pub summary: String,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub size_bytes: usize,
    pub data_url: String,
}

struct PendingCapture {
    ticket: String,
    expires_at: u64,
}

#[derive(Default)]
struct CameraPreviewInner {
    next_seq: u64,
    frames: std::collections::HashMap<String, CameraFrame>,
    tickets: std::collections::HashMap<String, PendingCapture>,
    recent_ticket_expiry: std::collections::HashMap<String, u64>,
    errors: std::collections::HashMap<String, (u64, String)>,
}

fn remember_expired_ticket(
    map: &mut std::collections::HashMap<String, u64>,
    device: String,
    expires_at: u64,
) {
    if !map.contains_key(&device)
        && map.len() >= MAX_CAMERA_DEVICES
        && let Some(oldest) = map
            .iter()
            .min_by_key(|(_, ts)| **ts)
            .map(|(k, _)| k.clone())
    {
        map.remove(&oldest);
    }
    map.insert(device, expires_at);
}

#[derive(Default)]
pub struct CameraPreviewStore(Mutex<CameraPreviewInner>);

fn constant_time_ticket_eq(a: &str, b: &str) -> bool {
    if a.len() != 32 || b.len() != 32 {
        return false;
    }
    a.as_bytes()
        .iter()
        .zip(b.as_bytes())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

impl CameraPreviewStore {
    pub fn issue_ticket(&self, device: &str, now: u64) -> Result<(String, u64), String> {
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw).map_err(|_| "无法生成摄像头抓拍票据".to_owned())?;
        let ticket: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let mut inner = self
            .0
            .lock()
            .map_err(|_| "摄像头预览状态锁失败".to_owned())?;
        let expired: Vec<(String, u64)> = inner
            .tickets
            .iter()
            .filter(|(_, item)| now > item.expires_at)
            .map(|(k, item)| (k.clone(), item.expires_at))
            .collect();
        for (dev, exp) in expired {
            inner.tickets.remove(&dev);
            remember_expired_ticket(&mut inner.recent_ticket_expiry, dev, exp);
        }
        if inner.tickets.len() >= MAX_CAMERA_DEVICES
            && !inner.tickets.contains_key(device)
            && let Some(oldest) = inner
                .tickets
                .iter()
                .min_by_key(|(_, item)| item.expires_at)
                .map(|(k, _)| k.clone())
        {
            inner.tickets.remove(&oldest);
        }
        inner.next_seq = inner.next_seq.saturating_add(1);
        let seq = inner.next_seq;
        inner.errors.remove(device);
        inner.tickets.insert(
            device.to_owned(),
            PendingCapture {
                ticket: ticket.clone(),
                expires_at: now.saturating_add(CAMERA_TICKET_TTL_SECS),
            },
        );
        Ok((ticket, seq))
    }

    pub fn has_active_ticket(&self, device: &str, now: u64) -> bool {
        let Ok(inner) = self.0.lock() else {
            return false;
        };
        inner
            .tickets
            .get(device)
            .is_some_and(|item| now <= item.expires_at)
    }

    /// 判断设备当前是否存在刚过期的桌面预览抓拍票据（15 秒宽限窗，跨 `snapshot()` 清理保持有效），
    /// 仅用于在 `http_guard` 跳过 403 `vision_disabled` 失败表与时间线记录，绝不放行鉴权。
    pub(crate) fn has_recent_expired_ticket(&self, device: &str, now: u64) -> bool {
        let Ok(inner) = self.0.lock() else {
            return false;
        };
        let in_window = |expires_at: u64| {
            now > expires_at && now <= expires_at.saturating_add(CAMERA_TICKET_TTL_SECS)
        };
        inner
            .tickets
            .get(device)
            .is_some_and(|item| in_window(item.expires_at))
            || inner
                .recent_ticket_expiry
                .get(device)
                .is_some_and(|expires_at| in_window(*expires_at))
    }

    pub fn has_matching_ticket(&self, device: &str, candidate: &str, now: u64) -> bool {
        let Ok(inner) = self.0.lock() else {
            return false;
        };
        inner.tickets.get(device).is_some_and(|item| {
            now <= item.expires_at && constant_time_ticket_eq(&item.ticket, candidate)
        })
    }

    pub fn consume_ticket(&self, device: &str, candidate: &str, now: u64) -> bool {
        let Ok(mut inner) = self.0.lock() else {
            return false;
        };
        let Some(existing) = inner.tickets.get(device) else {
            return false;
        };
        if now > existing.expires_at {
            let exp = existing.expires_at;
            inner.tickets.remove(device);
            remember_expired_ticket(&mut inner.recent_ticket_expiry, device.to_owned(), exp);
            return false;
        }
        if !constant_time_ticket_eq(&existing.ticket, candidate) {
            return false;
        }
        inner.tickets.remove(device);
        true
    }

    pub fn put_frame(&self, device: &str, input: CameraFrameInput, now: u64) -> Option<u64> {
        if input.data_url.is_empty() || input.data_url.len() > MAX_PHOTO_DATA_URL {
            return None;
        }
        let Ok(mut inner) = self.0.lock() else {
            return None;
        };
        if inner.frames.len() >= MAX_CAMERA_DEVICES
            && !inner.frames.contains_key(device)
            && let Some(oldest) = inner
                .frames
                .iter()
                .min_by_key(|(_, item)| item.seq)
                .map(|(k, _)| k.clone())
        {
            inner.frames.remove(&oldest);
        }
        inner.next_seq = inner.next_seq.saturating_add(1);
        let seq = inner.next_seq;
        inner.errors.remove(device);
        inner.frames.insert(
            device.to_owned(),
            CameraFrame {
                seq,
                captured_at: now,
                source: input.source.to_owned(),
                question: input.question,
                summary: input.summary,
                mime: input.mime,
                width: input.width,
                height: input.height,
                size_bytes: input.size_bytes,
                data_url: input.data_url,
            },
        );
        Some(seq)
    }

    pub fn revoke_ticket(&self, device: &str, matching_ticket: &str) {
        let Ok(mut inner) = self.0.lock() else {
            return;
        };
        if inner
            .tickets
            .get(device)
            .is_some_and(|item| constant_time_ticket_eq(&item.ticket, matching_ticket))
        {
            inner.tickets.remove(device);
        }
    }

    pub fn fail_if_pending(&self, device: &str, message: String) {
        let Ok(mut inner) = self.0.lock() else {
            return;
        };
        if inner.tickets.remove(device).is_none() {
            return;
        }
        if inner.errors.len() >= MAX_CAMERA_DEVICES && !inner.errors.contains_key(device) {
            inner.errors.clear();
        }
        let clean: String = message.chars().take(300).collect();
        if !clean.trim().is_empty() {
            inner.next_seq = inner.next_seq.saturating_add(1);
            let seq = inner.next_seq;
            inner.errors.insert(device.to_owned(), (seq, clean));
        }
    }

    pub fn record_error(&self, device: &str, matching_ticket: Option<&str>, message: String) {
        let Ok(mut inner) = self.0.lock() else {
            return;
        };
        match matching_ticket {
            Some(expected) => {
                let matches = inner
                    .tickets
                    .get(device)
                    .is_some_and(|item| constant_time_ticket_eq(&item.ticket, expected));
                if !matches {
                    return;
                }
                inner.tickets.remove(device);
            }
            None => {
                inner.tickets.remove(device);
            }
        }
        if inner.errors.len() >= MAX_CAMERA_DEVICES && !inner.errors.contains_key(device) {
            inner.errors.clear();
        }
        let clean: String = message.chars().take(300).collect();
        if !clean.trim().is_empty() {
            inner.next_seq = inner.next_seq.saturating_add(1);
            let seq = inner.next_seq;
            inner.errors.insert(device.to_owned(), (seq, clean));
        }
    }

    pub fn clear_device(&self, device: &str) {
        if let Ok(mut inner) = self.0.lock() {
            inner.frames.remove(device);
            inner.tickets.remove(device);
            inner.recent_ticket_expiry.remove(device);
            inner.errors.remove(device);
        }
    }

    pub fn clear_all(&self) {
        if let Ok(mut inner) = self.0.lock() {
            inner.frames.clear();
            inner.tickets.clear();
            inner.recent_ticket_expiry.clear();
            inner.errors.clear();
        }
    }

    pub fn snapshot(&self, device: &str, after_seq: Option<u64>, now: u64) -> CameraFrameSnapshot {
        let Ok(mut inner) = self.0.lock() else {
            return CameraFrameSnapshot {
                unchanged: false,
                pending: false,
                last_error: None,
                error_seq: None,
                frame_seq: None,
                frame: None,
            };
        };
        if let Some(exp) = inner
            .tickets
            .get(device)
            .filter(|item| now > item.expires_at)
            .map(|item| item.expires_at)
        {
            inner.tickets.remove(device);
            remember_expired_ticket(&mut inner.recent_ticket_expiry, device.to_owned(), exp);
            inner.next_seq = inner.next_seq.saturating_add(1);
            let seq = inner.next_seq;
            inner.errors.insert(
                device.to_owned(),
                (
                    seq,
                    "等待设备回传画面超时，请确认摄像头排线正常且电脑防火墙未拦截语音服务端口"
                        .into(),
                ),
            );
        }
        let pending = inner.tickets.contains_key(device);
        let (error_seq, last_error) = match inner.errors.get(device) {
            Some((seq, msg)) => (Some(*seq), Some(msg.clone())),
            None => (None, None),
        };
        match inner.frames.get(device) {
            Some(frame) if after_seq == Some(frame.seq) => CameraFrameSnapshot {
                unchanged: true,
                pending,
                last_error,
                error_seq,
                frame_seq: Some(frame.seq),
                frame: None,
            },
            Some(frame) => CameraFrameSnapshot {
                unchanged: false,
                pending,
                last_error,
                error_seq,
                frame_seq: Some(frame.seq),
                frame: Some(frame.clone()),
            },
            None => CameraFrameSnapshot {
                unchanged: false,
                pending,
                last_error,
                error_seq,
                frame_seq: None,
                frame: None,
            },
        }
    }
}

#[derive(Clone)]
pub struct HttpDevicePermit {
    pub device: String,
    client: String,
    generation: u64,
    started_at: Instant,
    preview_window: bool,
    registry: Arc<dyn DeviceRegistry>,
}
impl HttpDevicePermit {
    async fn current(&self) -> bool {
        let registry = self.registry.clone();
        let device = self.device.clone();
        let client = self.client.clone();
        matches!(tokio::task::spawn_blocking(move||registry.authorize_http(&device,&client)).await,Ok(Ok(Some(revision))) if revision==self.generation)
    }
}
fn response(code: StatusCode, body: Value) -> Response {
    let mut response = (code, Json(body)).into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, "no-store".parse().expect("static header"));
    response
}
fn fail(status: StatusCode, code: &str) -> Response {
    response(
        status,
        json!({"success":false,"error":{"code":code,"message":"视觉请求未完成，请检查授权、配置和图片格式"}}),
    )
}
fn retry() -> Response {
    let mut response = fail(StatusCode::TOO_MANY_REQUESTS, "vision_busy");
    response
        .headers_mut()
        .insert(RETRY_AFTER, "1".parse().expect("static retry-after"));
    response
}

/// Runs BEFORE multipart extraction so invalid credentials never consume body.
async fn http_guard(
    State(shared): State<Arc<Shared>>,
    mut request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let (device, client, token) = {
        let header = |name: &str| {
            request
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .trim()
                .to_owned()
        };
        (
            header("device-id"),
            header("client-id"),
            header("authorization"),
        )
    };
    let now = unix_now();
    if device.is_empty()
        || client.is_empty()
        || token.is_empty()
        || device.len() > 128
        || client.len() > 128
        || token.len() > 512
        || !shared.signer.verify(&token, &client, &device, now)
    {
        return fail(StatusCode::UNAUTHORIZED, "vision_unauthorized");
    }
    let registry = shared.registry.clone();
    let check_device = device.clone();
    let check_client = client.clone();
    let Ok(Ok(Some(generation))) =
        tokio::task::spawn_blocking(move || registry.authorize_http(&check_device, &check_client))
            .await
    else {
        return fail(StatusCode::FORBIDDEN, "vision_forbidden");
    };
    let has_preview_ticket = shared.camera_preview.has_active_ticket(&device, now);
    let permit = HttpDevicePermit {
        device,
        client,
        generation,
        started_at: Instant::now(),
        preview_window: has_preview_ticket,
        registry: shared.registry.clone(),
    };
    // Settings/SQLite access belongs on a blocking worker, not an audio thread.
    if !has_preview_ticket {
        let factory = shared.config.vision.clone();
        if !matches!(
            tokio::task::spawn_blocking(move || factory.is_some_and(|factory| factory.ready()))
                .await,
            Ok(true)
        ) {
            if !shared
                .camera_preview
                .has_recent_expired_ticket(&permit.device, now)
            {
                shared.vision_failures.record(
                    &permit.device,
                    VisionFailKind::Disabled,
                    permit.started_at,
                );
                record_vision_disabled_trace(&shared, &permit.device);
            }
            return fail(StatusCode::FORBIDDEN, "vision_disabled");
        }
    }
    request.extensions_mut().insert(permit);
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(CACHE_CONTROL, "no-store".parse().expect("static header"));
    response
}

pub(crate) fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route(
            "/mcp/vision/explain",
            post(explain).layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
        )
        .route_layer(middleware::from_fn_with_state(shared.clone(), http_guard))
        .with_state(shared)
}

fn validate_image(bytes: &[u8], mime: &str) -> Result<(u32, u32), StatusCode> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let expect = match mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        _ => return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE),
    };
    if image::guess_format(bytes).ok() != Some(expect) {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let image = ImageReader::with_format(Cursor::new(bytes), expect);
    let (w, h) = image
        .into_dimensions()
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    if w == 0 || h == 0 || w > 4096 || h > 4096 || (w as u64 * h as u64) > 16_000_000 {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let mut image = ImageReader::with_format(Cursor::new(bytes), expect);
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 * 1024 * 1024);
    image.limits(limits);
    image
        .decode()
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    Ok((w, h))
}
fn image_error(status: StatusCode) -> Response {
    let code = match status {
        StatusCode::PAYLOAD_TOO_LARGE => "vision_image_too_large",
        StatusCode::UNSUPPORTED_MEDIA_TYPE => "vision_image_format",
        _ => "vision_image_invalid",
    };
    fail(status, code)
}
#[derive(Debug)]
enum GuardedVisionError {
    Timeout,
    Revoked,
    Disabled,
}
// Dropping this future also drops the provider request. Authorization/config
// revocation must not leave a 30-second model request running with old access.
async fn guarded_explain(
    snapshot: &VisionSession,
    permit: &HttpDevicePermit,
    factory: Arc<dyn VisionFactory>,
    question: &str,
    mime: &str,
    bytes: &[u8],
    timeout: Duration,
) -> Result<Result<String, VisionFailure>, GuardedVisionError> {
    let task = snapshot.provider.explain(question, mime, bytes);
    tokio::pin!(task);
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let mut checks = tokio::time::interval(Duration::from_millis(100));
    checks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            result=&mut task=>return Ok(result),
            _=&mut deadline=>return Err(GuardedVisionError::Timeout),
            _=checks.tick()=>{
                if !permit.current().await{return Err(GuardedVisionError::Revoked);}
                let factory=factory.clone();let generation=snapshot.generation;
                if !matches!(tokio::task::spawn_blocking(move||factory.still_current(generation)).await,Ok(true)) {
                    return Err(GuardedVisionError::Disabled);
                }
            }
        }
    }
}
async fn explain(
    State(shared): State<Arc<Shared>>,
    Extension(permit): Extension<HttpDevicePermit>,
    mut multipart: Multipart,
) -> Response {
    let Some(guard) = shared.vision_quotas.take(&permit.device) else {
        if !permit.preview_window {
            shared
                .vision_failures
                .record(&permit.device, VisionFailKind::Busy, permit.started_at);
        }
        return retry();
    };
    let _guard = guard;
    let mut question: Option<String> = None;
    let mut image: Option<(String, Vec<u8>)> = None;
    let mut count = 0;
    let record_bad_image = |q: Option<&str>| {
        let is_preview = match q {
            Some(text) => text.trim().starts_with(CAMERA_PREVIEW_PREFIX),
            None => permit.preview_window,
        };
        if !is_preview {
            shared.vision_failures.record(
                &permit.device,
                VisionFailKind::InvalidImage,
                permit.started_at,
            );
        }
    };
    loop {
        let field = match multipart.next_field().await {
            Ok(field) => field,
            Err(_) => {
                record_bad_image(question.as_deref());
                return fail(StatusCode::UNPROCESSABLE_ENTITY, "vision_multipart_invalid");
            }
        };
        let Some(field) = field else { break };
        count += 1;
        if count > 2 {
            record_bad_image(question.as_deref());
            return fail(StatusCode::UNPROCESSABLE_ENTITY, "vision_multipart_fields");
        }
        match field.name() {
            Some("question") if question.is_none() => {
                let text = match field.text().await {
                    Ok(text) => text,
                    Err(_) => {
                        record_bad_image(None);
                        return fail(StatusCode::UNPROCESSABLE_ENTITY, "vision_question_invalid");
                    }
                };
                if text.trim().is_empty() || text.chars().count() > MAX_QUESTION_CHARS {
                    record_bad_image(Some(&text));
                    return fail(StatusCode::UNPROCESSABLE_ENTITY, "vision_question_invalid");
                }
                question = Some(text);
            }
            // 上游 xiaozhi-esp32 固件的 `Esp32Camera::Explain` 用 `name="file"; filename="camera.jpg"`；
            // 本服务早期只按 `name="image"` 实现，两种都接受，否则真机 upload 会被 422 拒绝（2026-10-16 对照固件源码修复）。
            Some("image") | Some("file") if image.is_none() => {
                let mime = field.content_type().unwrap_or("").to_owned();
                if !matches!(mime.as_str(), "image/png" | "image/jpeg") {
                    record_bad_image(question.as_deref());
                    return fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "vision_image_format");
                }
                let bytes = match field.bytes().await {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        record_bad_image(question.as_deref());
                        return image_error(StatusCode::PAYLOAD_TOO_LARGE);
                    }
                };
                if bytes.len() > MAX_IMAGE_BYTES {
                    record_bad_image(question.as_deref());
                    return image_error(StatusCode::PAYLOAD_TOO_LARGE);
                }
                image = Some((mime, bytes.to_vec()));
            }
            _ => {
                record_bad_image(question.as_deref());
                return fail(StatusCode::UNPROCESSABLE_ENTITY, "vision_multipart_fields");
            }
        }
    }
    let Some(question) = question else {
        record_bad_image(None);
        return fail(StatusCode::UNPROCESSABLE_ENTITY, "vision_multipart_missing");
    };
    let Some((mime, bytes)) = image else {
        record_bad_image(Some(&question));
        return fail(StatusCode::UNPROCESSABLE_ENTITY, "vision_multipart_missing");
    };
    // CPU/image decoding is also isolated from the audio event loop.
    let validated = tokio::task::spawn_blocking({
        let owned = bytes.clone();
        let mime = mime.clone();
        move || validate_image(&owned, &mime)
    })
    .await;
    let (w, h) = match validated {
        Ok(Ok(dim)) => dim,
        Ok(Err(status)) => {
            record_bad_image(Some(&question));
            return image_error(status);
        }
        Err(_) => {
            record_bad_image(Some(&question));
            return fail(StatusCode::UNPROCESSABLE_ENTITY, "vision_image_invalid");
        }
    };
    if !permit.current().await {
        return fail(StatusCode::FORBIDDEN, "vision_revoked");
    }
    if let Some(raw_ticket) = question.trim().strip_prefix(CAMERA_PREVIEW_PREFIX) {
        let candidate = raw_ticket.trim();
        let now = unix_now();
        if !shared
            .camera_preview
            .has_matching_ticket(&permit.device, candidate, now)
        {
            return fail(StatusCode::FORBIDDEN, "vision_disabled");
        }
        let url = moss_voice_providers::vision::data_url(&mime, &bytes);
        if url.is_empty() || url.len() > MAX_PHOTO_DATA_URL {
            return image_error(StatusCode::PAYLOAD_TOO_LARGE);
        }
        if !shared
            .camera_preview
            .consume_ticket(&permit.device, candidate, now)
        {
            return fail(StatusCode::FORBIDDEN, "vision_disabled");
        }
        if shared
            .camera_preview
            .put_frame(
                &permit.device,
                CameraFrameInput {
                    source: "preview",
                    question: String::new(),
                    summary: String::new(),
                    mime,
                    width: w,
                    height: h,
                    size_bytes: bytes.len(),
                    data_url: url,
                },
                now,
            )
            .is_none()
        {
            return image_error(StatusCode::PAYLOAD_TOO_LARGE);
        }
        if !permit.current().await {
            shared.camera_preview.clear_device(&permit.device);
            return fail(StatusCode::FORBIDDEN, "vision_revoked");
        }
        return response(
            StatusCode::OK,
            json!({"success":true,"text":"画面已同步到 MOSS 桌面端"}),
        );
    }
    let Some(factory) = shared.config.vision.clone() else {
        shared
            .vision_failures
            .record(&permit.device, VisionFailKind::Disabled, permit.started_at);
        record_vision_disabled_trace(&shared, &permit.device);
        return fail(StatusCode::FORBIDDEN, "vision_disabled");
    };
    let factory_for_open = factory.clone();
    let Ok(Some(snapshot)) = tokio::task::spawn_blocking(move || factory_for_open.open()).await
    else {
        shared
            .vision_failures
            .record(&permit.device, VisionFailKind::Disabled, permit.started_at);
        record_vision_disabled_trace(&shared, &permit.device);
        return fail(StatusCode::FORBIDDEN, "vision_disabled");
    };
    // 看图要等视觉模型好几秒：先记“开始看图”，时间线上能看出它与对话的真实先后（属于设备正在进行的那一轮，没有就归设备）
    let trace_turn = shared
        .config
        .conversation
        .as_ref()
        .and_then(|conversation| conversation.process_trace.clone())
        .filter(laser_runtime::ProcessTrace::enabled)
        .map(|trace| {
            let trace = trace.scoped();
            let turn = shared
                .device_requests
                .lock()
                .ok()
                .and_then(|map| map.get(&permit.device).map(|handle| handle.turn))
                .unwrap_or(0);
            let flow = if turn > 0 {
                crate::session::turn_flow(&permit.device, turn)
            } else {
                crate::session::device_flow(&permit.device)
            };
            let mut data = json!({
                "device_id": permit.device,
                "turn": turn,
                "mime": mime,
                "width": w,
                "height": h,
                "bytes": bytes.len(),
            });
            crate::session::scrub_trace_value(&mut data);
            let step = format!(
                "设备拍了照片（{w}×{h}，{} B），开始请视觉模型看图",
                bytes.len()
            );
            trace.record("voice", &flow, "vision_start", &step, data);
            (trace, turn, flow)
        });
    let result = guarded_explain(
        &snapshot,
        &permit,
        factory.clone(),
        &question,
        &mime,
        &bytes,
        MODEL_TIMEOUT,
    )
    .await;
    if !permit.current().await {
        return fail(StatusCode::FORBIDDEN, "vision_revoked");
    }
    let generation = snapshot.generation;
    let factory_for_current = factory.clone();
    if !matches!(
        tokio::task::spawn_blocking(move || factory_for_current.still_current(generation)).await,
        Ok(true)
    ) {
        shared
            .vision_failures
            .record(&permit.device, VisionFailKind::Disabled, permit.started_at);
        record_vision_disabled_trace(&shared, &permit.device);
        return fail(StatusCode::FORBIDDEN, "vision_disabled");
    }
    // 只有设备仍被允许且看图开关未关闭时才允许写入过程记录与照片附件，先脱敏再拼可读 step；
    // 同一次看图的开始、照片与结束固定在同一目录，避免中途切换保存位置把它们拆散。
    let record_vision_trace = |answer: Option<String>, error: Option<String>| {
        let (trace, turn, flow) = match trace_turn.clone() {
            Some(begun) => begun,
            None => {
                let Some(trace) = shared
                    .config
                    .conversation
                    .as_ref()
                    .and_then(|conversation| conversation.process_trace.clone())
                    .filter(laser_runtime::ProcessTrace::enabled)
                else {
                    return;
                };
                (
                    trace.scoped(),
                    0,
                    crate::session::device_flow(&permit.device),
                )
            }
        };
        if !trace.enabled() {
            return;
        }
        // 看图失败时不落盘照片附件、不记录问题原文（只记尺寸、字节数与封闭失败枚举），守住失败诊断隐私边界。
        if let Some(answer_text) = answer {
            let ext = if mime == "image/png" { "png" } else { "jpg" };
            let file = trace.save_file("voice", "camera-photo", ext, &bytes);
            let mut data = json!({
                "device_id": permit.device,
                "turn": turn,
                "question": question,
                "mime": mime,
                "width": w,
                "height": h,
                "file": file,
                "answer": answer_text,
                "error": Value::Null,
            });
            crate::session::scrub_trace_value(&mut data);
            let safe_q: String = data["question"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(40)
                .collect();
            let file_label = data["file"].as_str().unwrap_or("未保存");
            let step = format!(
                "设备拍照请 MOSS 看图（{w}×{h}），问题「{safe_q}」→ 回答「{}」，照片：{file_label}",
                data["answer"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(80)
                    .collect::<String>()
            );
            trace.record("voice", &flow, "vision", &step, data);
        } else {
            let mut data = json!({
                "device_id": permit.device,
                "turn": turn,
                "mime": mime,
                "width": w,
                "height": h,
                "bytes": bytes.len(),
                "error": error,
            });
            crate::session::scrub_trace_value(&mut data);
            let step = format!(
                "设备拍照请 MOSS 看图失败：{}",
                data["error"].as_str().unwrap_or("未知原因")
            );
            trace.record("voice", &flow, "vision", &step, data);
        }
    };
    match result {
        Ok(Ok(text)) if !text.trim().is_empty() => {
            let clean_text: String = text.chars().take(2000).collect();
            let url = moss_voice_providers::vision::data_url(&mime, &bytes);
            let photo_entry = Photo {
                question: question.chars().take(200).collect(),
                text: clean_text.chars().take(400).collect(),
                data_url: url.clone(),
                vision_auth_generation: generation,
            };
            // 2026-10-16 / n229 P1 / Phase 4 A11：看图成功后再评估 keep_in_history 与单调代次（检查点 1：写入前复核）
            let factory_check = factory.clone();
            let already_allowed = tokio::task::spawn_blocking(move || {
                factory_check.still_current(generation) && factory_check.keep_in_history()
            })
            .await
            .ok()
            .unwrap_or(false);
            let mut deferred_probe = None;
            if already_allowed {
                // 2026-10-16：只有用户明确打开“把照片留在对话上下文里”才交给会话；
                // 只留内存、按设备只留最新一张，不落盘、不进日志与事件。
                shared.vision_photos.put(&permit.device, photo_entry);
            } else {
                deferred_probe = Some(photo_entry);
            }
            shared.camera_preview.put_frame(
                &permit.device,
                CameraFrameInput {
                    source: "voice",
                    question: question.chars().take(200).collect(),
                    summary: clean_text.chars().take(600).collect(),
                    mime: mime.clone(),
                    width: w,
                    height: h,
                    size_bytes: bytes.len(),
                    data_url: url,
                },
                unix_now(),
            );
            if !permit.current().await {
                shared.camera_preview.clear_device(&permit.device);
                let _ = shared.vision_photos.take(&permit.device);
                return fail(StatusCode::FORBIDDEN, "vision_revoked");
            }
            record_vision_trace(Some(clean_text.clone()), None);
            shared.vision_failures.clear(&permit.device);
            if let Some(photo_entry) = deferred_probe {
                let factory_probe = factory.clone();
                let probe =
                    tokio::task::spawn_blocking(move || factory_probe.dialog_history_probe())
                        .await
                        .ok()
                        .flatten();
                if let Some(probe_provider) = probe {
                    let bg_shared = shared.clone();
                    let bg_factory = factory.clone();
                    let bg_permit = permit;
                    tokio::spawn(async move {
                        let Some(png) = synthetic_probe_png() else {
                            return;
                        };
                        let probe_ok = matches!(
                            tokio::time::timeout(
                                Duration::from_secs(6),
                                probe_provider.explain(
                                    "请仅用一句话描述此测试图像。",
                                    "image/png",
                                    &png,
                                ),
                            )
                            .await,
                            Ok(Ok(_))
                        );
                        if !probe_ok || !bg_permit.current().await {
                            return;
                        }
                        let f_cur = bg_factory.clone();
                        let still_ok = matches!(
                            tokio::task::spawn_blocking(move || f_cur.still_current(generation))
                                .await,
                            Ok(true)
                        );
                        if !still_ok {
                            return;
                        }
                        let keep_now =
                            tokio::task::spawn_blocking(move || bg_factory.keep_in_history())
                                .await
                                .ok()
                                .unwrap_or(false);
                        if keep_now && bg_permit.current().await {
                            bg_shared
                                .vision_photos
                                .put_if_absent(&bg_permit.device, photo_entry);
                        }
                    });
                }
            }
            response(StatusCode::OK, json!({"success":true,"text":clean_text}))
        }
        Err(GuardedVisionError::Revoked) => fail(StatusCode::FORBIDDEN, "vision_revoked"),
        Err(GuardedVisionError::Disabled) => {
            shared.vision_failures.record(
                &permit.device,
                VisionFailKind::Disabled,
                permit.started_at,
            );
            record_vision_disabled_trace(&shared, &permit.device);
            fail(StatusCode::FORBIDDEN, "vision_disabled")
        }
        Err(GuardedVisionError::Timeout) | Ok(Err(VisionFailure::Timeout)) => {
            shared.vision_failures.record(
                &permit.device,
                VisionFailKind::Timeout,
                permit.started_at,
            );
            record_vision_trace(None, Some("timeout".into()));
            fail(StatusCode::GATEWAY_TIMEOUT, "vision_model_timeout")
        }
        Ok(Err(VisionFailure::UnsupportedImage)) => {
            shared.vision_failures.record(
                &permit.device,
                VisionFailKind::UnsupportedImage,
                permit.started_at,
            );
            record_vision_trace(None, Some("unsupported_image".into()));
            fail(StatusCode::BAD_REQUEST, "vision_model_unsupported_image")
        }
        other => {
            let (detail, code, kind) = match other {
                Ok(Ok(_)) => {
                    let detail = MalformedDetail {
                        kind: MalformedKind::EmptyContent,
                        finish_reason: VisionFinishReason::Unknown,
                        has_reasoning: false,
                        content_type: VisionContentType::Unknown,
                    };
                    (
                        "empty_answer".to_owned(),
                        "vision_model_invalid_response",
                        VisionFailKind::Malformed(detail),
                    )
                }
                Ok(Err(failure)) => {
                    let kind = match failure {
                        VisionFailure::Configuration => VisionFailKind::Configuration,
                        VisionFailure::Auth => VisionFailKind::Auth,
                        VisionFailure::Timeout => VisionFailKind::Timeout,
                        VisionFailure::UnsupportedImage => VisionFailKind::UnsupportedImage,
                        VisionFailure::Upstream => VisionFailKind::Upstream,
                        VisionFailure::Malformed(d) => VisionFailKind::Malformed(d),
                    };
                    (format!("{failure:?}"), failure.code(), kind)
                }
                Err(guard) => (
                    format!("{guard:?}"),
                    "vision_model_error",
                    VisionFailKind::Upstream,
                ),
            };
            shared
                .vision_failures
                .record(&permit.device, kind, permit.started_at);
            record_vision_trace(None, Some(detail));
            fail(StatusCode::BAD_GATEWAY, code)
        }
    }
}

#[cfg(test)]
mod http_tests {
    use super::*;
    use crate::{DeviceRegistry, DeviceStatus, DeviceVisit, ServerConfig, VoiceServer};
    use moss_voice_providers::BoxFuture;
    use moss_xiaozhi_proto::TokenSigner;
    use std::io::Cursor;
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    const DEVICE: &str = "vision-test-device";
    const CLIENT: &str = "vision-test-client";
    const SECRET: &[u8] = b"test-vision-device-signing-key-0001";

    struct TestRegistry {
        allowed: AtomicBool,
        generation: AtomicU64,
        seen: AtomicUsize,
    }
    impl TestRegistry {
        fn new() -> Self {
            Self {
                allowed: AtomicBool::new(true),
                generation: AtomicU64::new(1),
                seen: AtomicUsize::new(0),
            }
        }
        fn update(&self, allowed: bool) {
            self.allowed.store(allowed, Ordering::Release);
            self.generation.fetch_add(1, Ordering::AcqRel);
        }
    }
    impl DeviceRegistry for TestRegistry {
        fn seen(&self, _: &DeviceVisit) -> Result<DeviceStatus, String> {
            self.seen.fetch_add(1, Ordering::SeqCst);
            Ok(if self.allowed.load(Ordering::Acquire) {
                DeviceStatus::Allowed
            } else {
                DeviceStatus::Revoked
            })
        }
        fn token_secret(&self) -> Result<Vec<u8>, String> {
            Ok(SECRET.to_vec())
        }
        fn open_session(&self, _: &str, _: &str, _: &str) -> Result<Arc<AtomicBool>, String> {
            Ok(Arc::new(AtomicBool::new(true)))
        }
        fn close_session(&self, _: &str) {}
        fn authorize_http(&self, device: &str, client: &str) -> Result<Option<u64>, String> {
            Ok(
                (device == DEVICE && client == CLIENT && self.allowed.load(Ordering::Acquire))
                    .then(|| self.generation.load(Ordering::Acquire)),
            )
        }
    }

    struct FakeProvider {
        calls: AtomicUsize,
        wait: Duration,
    }
    impl VisionProvider for FakeProvider {
        fn explain<'a>(
            &'a self,
            question: &'a str,
            mime: &'a str,
            data: &'a [u8],
        ) -> BoxFuture<'a, Result<String, VisionFailure>> {
            Box::pin(async move {
                assert_eq!(question, "这是什么？");
                assert!(
                    matches!(mime, "image/png" | "image/jpeg"),
                    "只允许两种图片格式：{mime}"
                );
                assert!(!data.is_empty());
                self.calls.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(self.wait).await;
                Ok("这是一张测试图片。".into())
            })
        }
    }
    struct TestFactory {
        active: AtomicBool,
        revision: AtomicU64,
        provider: Arc<FakeProvider>,
    }
    impl VisionFactory for TestFactory {
        fn ready(&self) -> bool {
            self.active.load(Ordering::Acquire)
        }
        fn open(&self) -> Option<VisionSession> {
            self.ready().then(|| VisionSession {
                provider: self.provider.clone(),
                generation: self.revision.load(Ordering::Acquire),
            })
        }
        fn still_current(&self, revision: u64) -> bool {
            self.ready() && self.revision.load(Ordering::Acquire) == revision
        }
    }
    fn start_server(delay_ms: u64) -> (VoiceServer, Arc<TestRegistry>, Arc<TestFactory>) {
        let registry = Arc::new(TestRegistry::new());
        let factory = Arc::new(TestFactory {
            active: AtomicBool::new(true),
            revision: AtomicU64::new(1),
            provider: Arc::new(FakeProvider {
                calls: AtomicUsize::new(0),
                wait: Duration::from_millis(delay_ms),
            }),
        });
        let server = VoiceServer::start(
            ServerConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                ws_port: 0,
                http_port: 0,
                vision: Some(factory.clone()),
                ..ServerConfig::default()
            },
            registry.clone(),
        )
        .unwrap();
        (server, registry, factory)
    }
    fn token() -> String {
        TokenSigner::new(SECRET.to_vec()).issue(CLIENT, DEVICE, crate::unix_now())
    }
    fn png() -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(8, 8)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }
    fn jpeg() -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(8, 8)
            .write_to(&mut bytes, ImageFormat::Jpeg)
            .unwrap();
        bytes.into_inner()
    }
    /// 上游固件 `Esp32Camera::Explain` 的真实报文形状：question 段 + `name="file"; filename="camera.jpg"` 段。
    fn firmware_multipart(image: &[u8]) -> Vec<u8> {
        let mut body = Vec::new();
        part(&mut body, "question", None, "这是什么？".as_bytes());
        body.extend_from_slice(b"--boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"camera.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n");
        body.extend_from_slice(image);
        body.extend_from_slice(b"\r\n--boundary--\r\n");
        body
    }
    fn part(body: &mut Vec<u8>, name: &str, mime: Option<&str>, value: &[u8]) {
        let mime = mime
            .map(|s| format!("; filename=\"test.png\"\r\nContent-Type: {s}"))
            .unwrap_or_default();
        body.extend_from_slice(
            format!("--boundary\r\nContent-Disposition: form-data; name=\"{name}\"{mime}\r\n\r\n")
                .as_bytes(),
        );
        body.extend_from_slice(value);
        body.extend_from_slice(b"\r\n");
    }
    fn multipart(image: &[u8], mime: &str, duplicate: bool) -> Vec<u8> {
        let mut body = Vec::new();
        part(&mut body, "question", None, "这是什么？".as_bytes());
        part(&mut body, "image", Some(mime), image);
        if duplicate {
            part(&mut body, "image", Some(mime), image);
        }
        body.extend_from_slice(b"--boundary--\r\n");
        body
    }
    fn post(port: u16, token: Option<&str>, body: Vec<u8>) -> reqwest::blocking::Response {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let mut request = client
            .post(format!("http://127.0.0.1:{port}/mcp/vision/explain"))
            .header("Device-Id", DEVICE)
            .header("Client-Id", CLIENT)
            .header("Content-Type", "multipart/form-data; boundary=boundary")
            .body(body);
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        request.send().unwrap()
    }

    #[test]
    fn authorized_synthetic_image_and_denied_requests() {
        let (server, registry, factory) = start_server(0);
        let body = multipart(&png(), "image/png", false);
        assert_eq!(
            post(server.http_port(), None, body.clone())
                .status()
                .as_u16(),
            401
        );
        assert_eq!(
            post(server.http_port(), Some("invalid"), body.clone())
                .status()
                .as_u16(),
            401
        );
        let good = token();
        let response = post(server.http_port(), Some(&good), body.clone());
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
        assert_eq!(
            response.json::<Value>().unwrap()["text"],
            "这是一张测试图片。"
        );
        assert_eq!(
            registry.seen.load(Ordering::SeqCst),
            0,
            "HTTP must not touch OTA device registration"
        );
        registry.update(false);
        assert_eq!(
            post(server.http_port(), Some(&good), body.clone())
                .status()
                .as_u16(),
            403
        );
        registry.update(true);
        factory.active.store(false, Ordering::Release);
        assert_eq!(
            post(server.http_port(), Some(&good), body)
                .status()
                .as_u16(),
            403
        );
        assert_eq!(factory.provider.calls.load(Ordering::SeqCst), 1);
    }
    /// 上游固件用 `name="file"` 上传，只认 `image` 会让每一台真机都被 422 拒绝。
    #[test]
    fn upstream_firmware_file_field_is_accepted() {
        let (server, _, factory) = start_server(0);
        let token = token();
        let response = post(
            server.http_port(),
            Some(&token),
            firmware_multipart(&jpeg()),
        );
        assert_eq!(
            response.status().as_u16(),
            200,
            "固件报文（name=\"file\"）必须被接受"
        );
        assert_eq!(
            response.json::<Value>().unwrap()["text"],
            "这是一张测试图片。"
        );
        assert_eq!(factory.provider.calls.load(Ordering::SeqCst), 1);
        // 未知字段名仍然拒绝
        let mut body = Vec::new();
        part(&mut body, "question", None, "这是什么？".as_bytes());
        part(&mut body, "photo", Some("image/jpeg"), &jpeg());
        body.extend_from_slice(b"--boundary--\r\n");
        assert_eq!(
            post(server.http_port(), Some(&token), body)
                .status()
                .as_u16(),
            422
        );
    }

    #[test]
    fn reject_duplicate_missing_bad_mime_and_image_size() {
        let (server, _, factory) = start_server(0);
        let token = token();
        let bytes = png();
        assert_eq!(
            post(
                server.http_port(),
                Some(&token),
                multipart(&bytes, "image/png", true)
            )
            .status()
            .as_u16(),
            422
        );
        assert_eq!(
            post(
                server.http_port(),
                Some(&token),
                multipart(&bytes, "image/jpeg", false)
            )
            .status()
            .as_u16(),
            415
        );
        let huge = vec![42u8; MAX_IMAGE_BYTES + 1];
        assert_eq!(
            post(
                server.http_port(),
                Some(&token),
                multipart(&huge, "image/png", false)
            )
            .status()
            .as_u16(),
            413
        );
        for (question, image, extra) in [
            (Some(""), true, None),
            (Some("这是什么？"), false, None),
            (None, true, None),
            (Some("这是什么？"), true, Some("question")),
            (Some("这是什么？"), true, Some("other")),
        ] {
            let mut body = Vec::new();
            if let Some(question) = question {
                part(&mut body, "question", None, question.as_bytes());
            }
            if image {
                part(&mut body, "image", Some("image/png"), &bytes);
            }
            if let Some(extra) = extra {
                part(&mut body, extra, None, b"extra");
            }
            body.extend_from_slice(b"--boundary--\r\n");
            assert_eq!(
                post(server.http_port(), Some(&token), body)
                    .status()
                    .as_u16(),
                422
            );
        }
        let mut body = Vec::new();
        part(
            &mut body,
            "question",
            None,
            "问".repeat(MAX_QUESTION_CHARS + 1).as_bytes(),
        );
        part(&mut body, "image", Some("image/png"), &bytes);
        body.extend_from_slice(b"--boundary--\r\n");
        assert_eq!(
            post(server.http_port(), Some(&token), body)
                .status()
                .as_u16(),
            422
        );
        assert_eq!(
            post(
                server.http_port(),
                Some(&token),
                multipart(&bytes[..bytes.len() - 12], "image/png", false)
            )
            .status()
            .as_u16(),
            422
        );
        let mut wide = Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(4097, 1)
            .write_to(&mut wide, ImageFormat::Png)
            .unwrap();
        assert_eq!(
            post(
                server.http_port(),
                Some(&token),
                multipart(&wide.into_inner(), "image/png", false)
            )
            .status()
            .as_u16(),
            422
        );
        assert_eq!(
            factory.provider.calls.load(Ordering::SeqCst),
            0,
            "invalid multipart/images must not call model"
        );
    }

    #[test]
    fn model_deadline_and_cancel_release_quota() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let registry = Arc::new(TestRegistry::new());
        let factory = Arc::new(TestFactory {
            active: AtomicBool::new(true),
            revision: AtomicU64::new(1),
            provider: Arc::new(FakeProvider {
                calls: AtomicUsize::new(0),
                wait: Duration::from_secs(5),
            }),
        });
        let permit = HttpDevicePermit {
            device: DEVICE.into(),
            client: CLIENT.into(),
            generation: 1,
            started_at: Instant::now(),
            preview_window: false,
            registry,
        };
        let quotas = Arc::new(VisionQuotas::default());
        runtime.block_on(async {
            let guard = quotas.take(DEVICE).unwrap();
            let snapshot = factory.open().unwrap();
            let bytes = png();
            assert!(matches!(
                guarded_explain(
                    &snapshot,
                    &permit,
                    factory.clone(),
                    "这是什么？",
                    "image/png",
                    &bytes,
                    Duration::from_millis(30)
                )
                .await,
                Err(GuardedVisionError::Timeout)
            ));
            drop(guard);
            assert!(quotas.take(DEVICE).is_some());
            let caps = quotas.clone();
            let factory = factory.clone();
            let (acquired, ready) = tokio::sync::oneshot::channel();
            let task = tokio::spawn(async move {
                let _guard = caps.take(DEVICE).unwrap();
                acquired.send(()).unwrap();
                let snapshot = factory.open().unwrap();
                guarded_explain(
                    &snapshot,
                    &permit,
                    factory,
                    "这是什么？",
                    "image/png",
                    &png(),
                    MODEL_TIMEOUT,
                )
                .await
            });
            tokio::time::timeout(Duration::from_secs(2), ready)
                .await
                .unwrap()
                .unwrap();
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            assert!(
                quotas.take(DEVICE).is_some(),
                "cancelled handler must release per-device and global quota"
            );
        });
    }

    #[test]
    fn revocation_then_reallow_cannot_resurrect_inflight_response() {
        // 模型调用要在撤销时仍在途：模型耗时留足 1 秒、等待调用开始最多 5 秒，满载并行跑测试时调度延迟
        // 不会让请求还没进模型（或已经返回）就去撤销（2026-12-11 全量 nextest 下曾按 300 ms / 500 ms 失败）
        let (server, registry, factory) = start_server(1000);
        let port = server.http_port();
        let t = token();
        let body = multipart(&png(), "image/png", false);
        let worker = std::thread::spawn(move || post(port, Some(&t), body).status().as_u16());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while factory.provider.calls.load(Ordering::SeqCst) == 0
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(factory.provider.calls.load(Ordering::SeqCst), 1);
        registry.update(false);
        registry.update(true);
        assert_eq!(worker.join().unwrap(), 403);
    }

    #[test]
    fn camera_preview_ticket_works_without_vision_provider_and_is_single_use() {
        let registry = Arc::new(TestRegistry::new());
        let server = VoiceServer::start(
            ServerConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                ws_port: 0,
                http_port: 0,
                vision: None,
                ..ServerConfig::default()
            },
            registry,
        )
        .unwrap();
        let good = token();
        let jpg = jpeg();
        // 未发起抓拍前，vision: None 时一律 403
        assert_eq!(
            post(server.http_port(), Some(&good), firmware_multipart(&jpg))
                .status()
                .as_u16(),
            403
        );
        let (ticket, _) = server
            .shared
            .camera_preview
            .issue_ticket(DEVICE, crate::unix_now())
            .unwrap();
        // 有票据窗口期间，普通问答请求（无前缀）或伪造票据仍然 403，且不能抵消真票据
        assert_eq!(
            post(server.http_port(), Some(&good), firmware_multipart(&jpg))
                .status()
                .as_u16(),
            403
        );
        let mut forged = Vec::new();
        part(
            &mut forged,
            "question",
            None,
            format!("{CAMERA_PREVIEW_PREFIX}{}", "0".repeat(32)).as_bytes(),
        );
        part(&mut forged, "file", Some("image/jpeg"), &jpg);
        forged.extend_from_slice(b"--boundary--\r\n");
        assert_eq!(
            post(server.http_port(), Some(&good), forged)
                .status()
                .as_u16(),
            403
        );
        // 真票据上传成功，存入内存并返回 no-store，不调任何外部视觉模型
        let mut real_body = Vec::new();
        part(
            &mut real_body,
            "question",
            None,
            format!("{CAMERA_PREVIEW_PREFIX}{ticket}").as_bytes(),
        );
        real_body.extend_from_slice(b"--boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"camera.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n");
        real_body.extend_from_slice(&jpg);
        real_body.extend_from_slice(b"\r\n--boundary--\r\n");
        let resp = post(server.http_port(), Some(&good), real_body.clone());
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(resp.headers().get("cache-control").unwrap(), "no-store");
        let view = server.camera_frame_view(DEVICE, None);
        assert_eq!(view["pending"], false);
        assert_eq!(view["unchanged"], false);
        assert_eq!(view["frame"]["source"], "preview");
        assert_eq!(view["frame"]["width"], 8);
        assert_eq!(view["frame"]["height"], 8);
        let seq = view["frame"]["seq"].as_u64().unwrap();
        // 携带相同 after_seq 轮询时返回 unchanged: true，不重复克隆 data_url
        let unchanged = server.camera_frame_view(DEVICE, Some(seq));
        assert_eq!(unchanged["unchanged"], true);
        assert!(unchanged["frame"].is_null());
        // 同一张票据重放立即 403
        assert_eq!(
            post(server.http_port(), Some(&good), real_body)
                .status()
                .as_u16(),
            403
        );
        // 清空后内存帧立即消失，且旧票据延迟回传的报错不得污染已清空状态
        server.clear_camera_frame(DEVICE);
        server
            .shared
            .camera_preview
            .record_error(DEVICE, Some(&ticket), "迟到的旧票据报错".into());
        let after_clear = server.camera_frame_view(DEVICE, None);
        assert!(after_clear["frame"].is_null());
        assert!(after_clear["last_error"].is_null());
    }

    #[test]
    fn voice_explain_also_updates_camera_preview_frame() {
        let (server, _, _) = start_server(0);
        let good = token();
        let resp = post(server.http_port(), Some(&good), firmware_multipart(&jpeg()));
        assert_eq!(resp.status().as_u16(), 200);
        let view = server.camera_frame_view(DEVICE, None);
        assert_eq!(view["frame"]["source"], "voice");
        assert_eq!(view["frame"]["question"], "这是什么？");
        assert_eq!(view["frame"]["summary"], "这是一张测试图片。");
    }

    #[test]
    fn n229_p1_keep_in_history_evaluates_after_explain_and_supports_lazy_dialog_probe() {
        struct ProbingFlagProvider {
            flag: Arc<AtomicBool>,
            calls: Arc<AtomicUsize>,
            reply: &'static str,
        }
        impl VisionProvider for ProbingFlagProvider {
            fn explain<'a>(
                &'a self,
                _question: &'a str,
                mime: &'a str,
                data: &'a [u8],
            ) -> BoxFuture<'a, Result<String, VisionFailure>> {
                Box::pin(async move {
                    assert_eq!(mime, "image/png");
                    assert!(!data.is_empty());
                    self.calls.fetch_add(1, Ordering::SeqCst);
                    self.flag.store(true, Ordering::Release);
                    Ok(self.reply.into())
                })
            }
        }
        struct LazyKeepFactory {
            vision_provider: Arc<dyn VisionProvider>,
            probe_provider: Option<Arc<dyn VisionProvider>>,
            keep_allowed: Arc<AtomicBool>,
        }
        impl VisionFactory for LazyKeepFactory {
            fn ready(&self) -> bool {
                true
            }
            fn open(&self) -> Option<VisionSession> {
                Some(VisionSession {
                    provider: self.vision_provider.clone(),
                    generation: 1,
                })
            }
            fn still_current(&self, revision: u64) -> bool {
                revision == 1
            }
            fn keep_in_history(&self) -> bool {
                self.keep_allowed.load(Ordering::Acquire)
            }
            fn dialog_history_probe(&self) -> Option<Arc<dyn VisionProvider>> {
                if self.keep_allowed.load(Ordering::Acquire) {
                    None
                } else {
                    self.probe_provider.clone()
                }
            }
        }

        // Case A：冷启动对话模型首次看图——explain 成功后才把探针标志置 true，首张照片必须立刻留进上下文
        let flag_a = Arc::new(AtomicBool::new(false));
        let calls_a = Arc::new(AtomicUsize::new(0));
        let registry_a = Arc::new(TestRegistry::new());
        let good_a = token();
        let factory_a = Arc::new(LazyKeepFactory {
            vision_provider: Arc::new(ProbingFlagProvider {
                flag: flag_a.clone(),
                calls: calls_a.clone(),
                reply: "冷启动首图描述",
            }),
            probe_provider: None,
            keep_allowed: flag_a.clone(),
        });
        let server_a = VoiceServer::start(
            ServerConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                ws_port: 0,
                http_port: 0,
                vision: Some(factory_a),
                ..ServerConfig::default()
            },
            registry_a,
        )
        .unwrap();
        let res_a = post(
            server_a.http_port(),
            Some(&good_a),
            multipart(&png(), "image/png", false),
        );
        assert_eq!(res_a.status().as_u16(), 200);
        assert_eq!(calls_a.load(Ordering::SeqCst), 1);
        let kept_a = server_a
            .shared
            .vision_photos
            .take(DEVICE)
            .expect("冷启动首次对话模型看图成功后应立即保留照片进上下文");
        assert_eq!(kept_a.text, "冷启动首图描述");
        server_a.stop();

        // Case B：专用视觉模型 + 勾选留图入上下文——explain 立即回 200 不等探针，后台异步跑 1 次 32x32 探针后补留入上下文
        let flag_b = Arc::new(AtomicBool::new(false));
        let probe_calls = Arc::new(AtomicUsize::new(0));
        let registry_b = Arc::new(TestRegistry::new());
        let good_b = token();
        let factory_b = Arc::new(LazyKeepFactory {
            vision_provider: Arc::new(FakeProvider {
                calls: AtomicUsize::new(0),
                wait: Duration::ZERO,
            }),
            probe_provider: Some(Arc::new(ProbingFlagProvider {
                flag: flag_b.clone(),
                calls: probe_calls.clone(),
                reply: "探针通过",
            })),
            keep_allowed: flag_b.clone(),
        });
        let server_b = VoiceServer::start(
            ServerConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                ws_port: 0,
                http_port: 0,
                vision: Some(factory_b),
                ..ServerConfig::default()
            },
            registry_b,
        )
        .unwrap();
        let res_b = post(
            server_b.http_port(),
            Some(&good_b),
            multipart(&png(), "image/png", false),
        );
        assert_eq!(res_b.status().as_u16(), 200);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let kept_b = loop {
            if let Some(photo) = server_b.shared.vision_photos.take(DEVICE) {
                break photo;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "后台 32x32 异步探针通过后首张专用视觉照片应补入上下文"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(
            probe_calls.load(Ordering::SeqCst),
            1,
            "专用视觉首次留图时应后台执行 1 次 32x32 对话模型探针"
        );
        assert_eq!(kept_b.text, "这是一张测试图片。");
        server_b.stop();
    }

    #[test]
    fn malformed_returns_502_with_structured_code_and_records_failure() {
        use moss_voice_providers::vision::{MalformedKind, VisionContentType};
        struct FailingProvider(VisionFailure);
        impl VisionProvider for FailingProvider {
            fn explain<'a>(
                &'a self,
                _: &'a str,
                _: &'a str,
                _: &'a [u8],
            ) -> BoxFuture<'a, Result<String, VisionFailure>> {
                let err = self.0;
                Box::pin(async move { Err(err) })
            }
        }
        struct StaticFailFactory(VisionFailure);
        impl VisionFactory for StaticFailFactory {
            fn ready(&self) -> bool {
                true
            }
            fn open(&self) -> Option<VisionSession> {
                Some(VisionSession {
                    provider: Arc::new(FailingProvider(self.0)),
                    generation: 1,
                })
            }
            fn still_current(&self, revision: u64) -> bool {
                revision == 1
            }
        }

        let detail = MalformedDetail {
            kind: MalformedKind::EmptyContent,
            finish_reason: VisionFinishReason::Length,
            has_reasoning: true,
            content_type: VisionContentType::Json,
        };
        let registry = Arc::new(TestRegistry::new());
        let server = VoiceServer::start(
            ServerConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                ws_port: 0,
                http_port: 0,
                vision: Some(Arc::new(StaticFailFactory(VisionFailure::Malformed(
                    detail,
                )))),
                ..ServerConfig::default()
            },
            registry,
        )
        .unwrap();
        let good = token();
        let before = Instant::now();
        let resp = post(server.http_port(), Some(&good), firmware_multipart(&jpeg()));
        assert_eq!(resp.status().as_u16(), 502);
        let body: Value = resp.json().unwrap();
        assert_eq!(body["error"]["code"], "vision_model_invalid_response");
        assert_eq!(
            server
                .shared
                .vision_failures
                .take(DEVICE, before, Instant::now()),
            Some(VisionFailKind::Malformed(detail))
        );
        server.stop();

        // 200 成功后清空已有失败记录
        let (ok_server, _, _) = start_server(0);
        let t0 = Instant::now();
        ok_server
            .shared
            .vision_failures
            .record(DEVICE, VisionFailKind::Timeout, t0);
        let ok_resp = post(
            ok_server.http_port(),
            Some(&good),
            firmware_multipart(&jpeg()),
        );
        assert_eq!(ok_resp.status().as_u16(), 200);
        assert_eq!(
            ok_server
                .shared
                .vision_failures
                .take(DEVICE, t0, Instant::now()),
            None,
            "看图 200 成功后必须清除残留失败记录"
        );
        ok_server.stop();

        // 桌面预览票据刚过期且已被 snapshot() 清理后，仍在 15 秒宽限窗内：403 仍拒权但不污染失败表
        let disabled_reg = Arc::new(TestRegistry::new());
        let disabled_server = VoiceServer::start(
            ServerConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                ws_port: 0,
                http_port: 0,
                vision: None,
                ..ServerConfig::default()
            },
            disabled_reg,
        )
        .unwrap();
        let now_unix = crate::unix_now();
        let _ = disabled_server
            .shared
            .camera_preview
            .issue_ticket(DEVICE, now_unix.saturating_sub(CAMERA_TICKET_TTL_SECS + 1))
            .unwrap();
        // 模拟前端摄像头页轮询 snapshot() 清掉过期票据
        let snap = disabled_server
            .shared
            .camera_preview
            .snapshot(DEVICE, None, now_unix);
        assert!(!snap.pending);
        assert!(
            disabled_server
                .shared
                .camera_preview
                .has_recent_expired_ticket(DEVICE, now_unix),
            "过期票据被 snapshot 清理后 15 秒宽限窗仍应有效"
        );
        let before_403 = Instant::now();
        let resp_403 = post(
            disabled_server.http_port(),
            Some(&good),
            firmware_multipart(&jpeg()),
        );
        assert_eq!(resp_403.status().as_u16(), 403);
        assert_eq!(
            disabled_server
                .shared
                .vision_failures
                .take(DEVICE, before_403, Instant::now()),
            None,
            "刚过期的桌面预览 403 不应污染语音拍照失败表"
        );
        disabled_server.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quotas_deny_same_device_and_global_limit_and_release() {
        let caps = VisionQuotas::default();
        let a = caps.take("a").unwrap();
        assert!(caps.take("a").is_none());
        let b = caps.take("b").unwrap();
        assert!(caps.take("c").is_none());
        drop(a);
        assert!(caps.take("a").is_some());
        drop(b);
    }
    #[test]
    fn reject_bad_mime_and_overlimit_before_decode() {
        assert_eq!(
            validate_image(&vec![0; MAX_IMAGE_BYTES + 1], "image/png"),
            Err(StatusCode::PAYLOAD_TOO_LARGE)
        );
        assert_eq!(
            validate_image(b"not png", "image/png"),
            Err(StatusCode::UNSUPPORTED_MEDIA_TYPE)
        );
        assert_eq!(
            validate_image(b"jpeg bytes", "image/svg+xml"),
            Err(StatusCode::UNSUPPORTED_MEDIA_TYPE)
        );
    }
    /// 2026-10-16：照片只在内存、按设备只留最新一张、取走即删；转成的一条多模态用户消息
    /// 只复述问题与当时解释，不伪造内容。
    #[test]
    fn photo_store_keeps_latest_per_device_and_is_taken_once() {
        let photos = VisionPhotos::default();
        photos.put(
            "d1",
            Photo {
                question: "这是什么".into(),
                text: "一张桌子".into(),
                data_url: "data:image/jpeg;base64,QQ==".into(),
                vision_auth_generation: 0,
            },
        );
        photos.put(
            "d1",
            Photo {
                question: "换个角度".into(),
                text: "还是桌子".into(),
                data_url: "data:image/jpeg;base64,Qg==".into(),
                vision_auth_generation: 0,
            },
        );
        let photo = photos.take("d1").expect("应能取到最新一张");
        assert_eq!(photo.question, "换个角度", "同一设备只保留最新一张");
        assert!(photos.take("d1").is_none(), "只交付一次");
        assert!(photos.take("other").is_none(), "不串设备");
        let message = Photo {
            question: "这是什么".into(),
            text: "一张桌子".into(),
            data_url: "data:image/jpeg;base64,QQ==".into(),
            vision_auth_generation: 0,
        }
        .into_message();
        assert_eq!(message.role, moss_voice_providers::Role::User);
        assert_eq!(message.images.len(), 1);
        assert!(
            message
                .content
                .as_deref()
                .unwrap_or("")
                .contains("一张桌子")
        );
        // 超过上限（约 4 MiB 的 data URL）就不留，避免内存与每轮费用失控
        photos.put(
            "big",
            Photo {
                question: "q".into(),
                text: "t".into(),
                data_url: "x".repeat(MAX_PHOTO_DATA_URL + 1),
                vision_auth_generation: 0,
            },
        );
        assert!(photos.take("big").is_none());
    }

    #[test]
    fn vision_failure_store_records_consumes_once_expires_and_evicts_oldest() {
        let store = VisionFailureStore::default();
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_secs(5);
        store.record("d1", VisionFailKind::Timeout, t1);
        assert_eq!(
            store.take("d1", t0, t1 + Duration::from_secs(10)),
            Some(VisionFailKind::Timeout)
        );
        assert_eq!(
            store.take("d1", t0, t1 + Duration::from_secs(10)),
            None,
            "失败记录只消费一次"
        );

        // 迟到的旧请求失败（started_at < dispatched_at）不得污染新的一轮 take_photo
        let prev_started = t0;
        let next_dispatched = t0 + Duration::from_secs(10);
        store.record("d1", VisionFailKind::Upstream, prev_started);
        assert_eq!(
            store.take(
                "d1",
                next_dispatched,
                next_dispatched + Duration::from_secs(2)
            ),
            None,
            "早于本轮下发时刻开始的旧看图失败不得被消费"
        );

        // 更早开始的迟到失败不得覆盖较晚开始的记录
        let newer = t0 + Duration::from_secs(12);
        let older = t0 + Duration::from_secs(4);
        store.record("d1", VisionFailKind::Timeout, newer);
        store.record("d1", VisionFailKind::Upstream, older);
        assert_eq!(
            store.take("d1", t0, newer + Duration::from_secs(1)),
            Some(VisionFailKind::Timeout),
            "更早开始的迟到记录不得覆盖更新的失败记录"
        );

        store.record("d1", VisionFailKind::Auth, t0);
        assert_eq!(
            store.take(
                "d1",
                t0,
                t0 + Duration::from_secs(VISION_FAILURE_TTL_SECS + 1)
            ),
            None,
            "超时过期记录不可误用到后续轮次"
        );

        store.record("d1", VisionFailKind::Upstream, t0);
        store.clear("d1");
        assert_eq!(store.take("d1", t0, t0 + Duration::from_secs(1)), None);

        for i in 0..=MAX_CAMERA_DEVICES {
            store.record(
                &format!("dev-{i}"),
                VisionFailKind::Busy,
                t0 + Duration::from_secs(i as u64),
            );
        }
        assert_eq!(
            store.take("dev-0", t0, t0 + Duration::from_secs(20)),
            None,
            "超出容量上限应淘汰最早一条设备记录"
        );
        assert_eq!(
            store.take(
                &format!("dev-{MAX_CAMERA_DEVICES}"),
                t0,
                t0 + Duration::from_secs(20)
            ),
            Some(VisionFailKind::Busy)
        );

        let filter_msg = VisionFailKind::Malformed(MalformedDetail {
            kind: MalformedKind::EmptyContent,
            finish_reason: VisionFinishReason::ContentFilter,
            has_reasoning: false,
            content_type: VisionContentType::Json,
        })
        .to_llm_message();
        assert!(filter_msg.contains("内容审核") && filter_msg.contains("不要让用户重启小智"));

        let generic_msg = VisionFailKind::Malformed(MalformedDetail {
            kind: MalformedKind::EmptyContent,
            finish_reason: VisionFinishReason::Length,
            has_reasoning: true,
            content_type: VisionContentType::Json,
        })
        .to_llm_message();
        assert!(
            generic_msg.contains("未返回可用描述") && generic_msg.contains("不要让用户重启小智")
        );
        assert!(
            VisionFailKind::Configuration
                .to_llm_message()
                .contains("配置无效")
        );
        assert!(
            !VisionFailKind::InvalidImage
                .to_llm_message()
                .contains("光线")
        );
    }
}
