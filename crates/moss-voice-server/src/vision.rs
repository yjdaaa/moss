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
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use moss_voice_providers::vision::{
    MalformedDetail, MalformedKind, VisionContentType, VisionFailure, VisionFinishReason,
    VisionProvider, VisionReply, VisionUsage,
};
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{DeviceRegistry, Shared, unix_now};

pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_BODY_BYTES: usize = MAX_IMAGE_BYTES + 64 * 1024;
const MAX_DECODE_ALLOC_BYTES: u64 = 96 * 1024 * 1024;
/// 送视觉模型前的长边上限与统一重压 JPEG 质量（剥离 EXIF/GPS、白底合成透明通道）。
const MODEL_IMAGE_MAX_EDGE: u32 = 1568;
const MODEL_IMAGE_JPEG_QUALITY: u8 = 85;
/// 留进多轮对话历史上下文的图片长边上限与 JPEG 质量（送模型仍用 1568/85；按需延迟生成，默认关闭零额外开销）。
const HISTORY_IMAGE_MAX_EDGE: u32 = 768;
const HISTORY_IMAGE_JPEG_QUALITY: u8 = 80;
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
                "照片已传到 MOSS，摄像头正常；但电脑端 MOSS 还没有可用的看图模型，或当前对话模型不支持看图，请引导用户在电脑 MOSS 语音中心的视觉理解里选一个看图模型，不要让用户重启小智。"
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
        "设备拍照请 MOSS 看图失败：vision_disabled（没有可用的看图模型、当前模型不支持看图，或看图工具已关闭）",
        data,
    );
}

/// The host rechecks settings/credentials on every call; never holds a globally
/// privileged vision model or shares its key with the text LLM.
pub struct VisionSession {
    pub provider: Arc<dyn VisionProvider>,
    pub generation: u64,
}
/// 看不了图、又说不出更具体原因时的说法。
const VISION_UNAVAILABLE_ZH: &str = "现在看不了图：还没有可用的看图模型，请在电脑 MOSS 语音中心的视觉理解里选一个，或者把对话模型换成支持看图的。";
pub trait VisionFactory: Send + Sync {
    fn ready(&self) -> bool;
    /// 现在看不了图时要对用户说的话（原因和去哪里处理）；能看时返回 `None`。
    fn unavailable_reason(&self) -> Option<String> {
        (!self.ready()).then(|| VISION_UNAVAILABLE_ZH.to_owned())
    }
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

#[derive(Debug, Clone)]
struct VisionPhotoSlot {
    photo: Photo,
    session_id: Option<String>,
}

#[derive(Debug, Default)]
struct VisionPhotosInner {
    min_generation: u64,
    photos: std::collections::HashMap<String, VisionPhotoSlot>,
}

/// 2026-10-16：视觉卡片打开“把照片留在对话上下文里”时，这一张照片暂存在这里，
/// 由同一台设备的会话在下一轮开始时取走，作为一条多模态用户消息接进对话历史。
/// Phase 4 / A11：附带单调 `min_generation` 地板；任何 `vision_auth_generation < min_generation` 的迟到旧照片在写入前即被原子丢弃。
/// n235：绑定可选 `session_id`，重连后的新会话调用 `take_for_session` / `peek_message_for_session` 时自动拒绝上一会话迟到照片。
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
        self.put_for_session(device, None, photo);
    }

    /// 绑定可选 `session_id` 暂存该设备最新一张照片（n235 防重连后上一会话迟到照片串入新会话）。
    pub fn put_for_session(&self, device: &str, session_id: Option<&str>, photo: Photo) {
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
        inner.photos.insert(
            device.to_owned(),
            VisionPhotoSlot {
                photo,
                session_id: session_id
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            },
        );
    }

    pub fn put_if_absent(&self, device: &str, photo: Photo) {
        self.put_if_absent_for_session(device, None, photo);
    }

    pub fn put_if_absent_for_session(&self, device: &str, session_id: Option<&str>, photo: Photo) {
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
        inner.photos.insert(
            device.to_owned(),
            VisionPhotoSlot {
                photo,
                session_id: session_id
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            },
        );
    }

    /// 取走这台设备待接进上下文的照片（只交付一次；检查点 2：若已落后当前最小代次直接丢弃）。
    pub fn take(&self, device: &str) -> Option<Photo> {
        let mut inner = self.0.lock().ok()?;
        let slot = inner.photos.remove(device)?;
        if inner.min_generation > 0 && slot.photo.vision_auth_generation < inner.min_generation {
            return None;
        }
        Some(slot.photo)
    }

    /// 按会话编号取走该设备待接进上下文的照片：若暂存照片绑定了其他会话编号则丢弃并返回 `None`（n235）。
    pub fn take_for_session(&self, device: &str, session_id: &str) -> Option<Photo> {
        let mut inner = self.0.lock().ok()?;
        let slot = inner.photos.remove(device)?;
        if let Some(bound) = slot.session_id.as_deref()
            && bound != session_id
        {
            return None;
        }
        if inner.min_generation > 0 && slot.photo.vision_auth_generation < inner.min_generation {
            return None;
        }
        Some(slot.photo)
    }

    /// 仅当该设备暂存照片属于指定 `session_id` 时将其清空（断连收尾不误删重连新会话刚拍的照片）。
    pub fn clear_session(&self, device: &str, session_id: &str) {
        if let Ok(mut inner) = self.0.lock()
            && inner
                .photos
                .get(device)
                .is_some_and(|slot| slot.session_id.as_deref() == Some(session_id))
        {
            inner.photos.remove(device);
        }
    }

    pub fn clear_all(&self) {
        if let Ok(mut inner) = self.0.lock() {
            inner.photos.clear();
        }
    }

    /// 预览待接进下一轮上下文的照片文本摘要（不消费照片、不克隆大图字节），供 Jev 预热对齐正式轮历史。
    pub fn peek_message(&self, device: &str) -> Option<moss_voice_providers::ChatMessage> {
        let inner = self.0.lock().ok()?;
        let slot = inner.photos.get(device)?;
        if inner.min_generation > 0 && slot.photo.vision_auth_generation < inner.min_generation {
            return None;
        }
        Some(
            Photo {
                question: slot.photo.question.clone(),
                text: slot.photo.text.clone(),
                data_url: String::new(),
                vision_auth_generation: slot.photo.vision_auth_generation,
            }
            .into_message(),
        )
    }

    /// 按会话编号预览待接进下一轮上下文的照片文本摘要：跨会话照片返回 `None`。
    pub fn peek_message_for_session(
        &self,
        device: &str,
        session_id: &str,
    ) -> Option<moss_voice_providers::ChatMessage> {
        let inner = self.0.lock().ok()?;
        let slot = inner.photos.get(device)?;
        if let Some(bound) = slot.session_id.as_deref()
            && bound != session_id
        {
            return None;
        }
        if inner.min_generation > 0 && slot.photo.vision_auth_generation < inner.min_generation {
            return None;
        }
        Some(
            Photo {
                question: slot.photo.question.clone(),
                text: slot.photo.text.clone(),
                data_url: String::new(),
                vision_auth_generation: slot.photo.vision_auth_generation,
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
    /// n235 主机摄像头（局域网 / 外置 USB）纯内存展示槽，附带触发设备编号便于撤权清理。
    host_frames: std::collections::HashMap<
        crate::host_camera::HostCameraKind,
        (Option<String>, CameraFrame),
    >,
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

// 小智固件把 question 原样带回。仅在设备链路加票，模型与过程记录始终使用原问题。
const SIMULATED_CAMERA_PREFIX: &str = "__moss_camera_simulated__:";

fn camera_ticket() -> Result<String, String> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|_| "无法生成摄像头抓拍票据".to_owned())?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

/// 唯一强引用由等待设备回答的工具持有。打断、超时或返回即销毁票据和问题。
pub(crate) struct SimulatedCameraRequest {
    ticket: String,
    question: String,
}

impl SimulatedCameraRequest {
    pub(crate) fn new(arguments: &Value) -> Result<Arc<Self>, String> {
        let question = arguments
            .get("question")
            .and_then(Value::as_str)
            .unwrap_or("");
        if question.trim().is_empty() || question.chars().count() > MAX_QUESTION_CHARS {
            return Err("拍照问题为空或过长".into());
        }
        Ok(Arc::new(Self {
            ticket: camera_ticket()?,
            question: question.to_owned(),
        }))
    }

    // 固件报错可能回显请求。仅移除这次下发的票据，保留用户自己提到的相似文字。
    pub(crate) fn clean_reply(&self, text: &str) -> String {
        text.replace(&format!("{SIMULATED_CAMERA_PREFIX}{}:", self.ticket), "")
            .replace(&self.ticket, "")
    }
}

#[derive(Default)]
pub(crate) struct SimulatedCameraExplainTickets(
    Mutex<std::collections::HashMap<String, SimulatedPhoto>>,
);

#[derive(Clone)]
struct SimulatedPhoto {
    session: String,
    turn: u64,
    grant: crate::debug_api::DebugAuthGrant,
    expires: Instant,
    waiting: std::sync::Weak<SimulatedCameraRequest>,
}

impl SimulatedCameraExplainTickets {
    pub(crate) fn issue(
        &self,
        device: &str,
        session: &str,
        turn: u64,
        grant: crate::debug_api::DebugAuthGrant,
        waiting: std::sync::Weak<SimulatedCameraRequest>,
        consume: &crate::SimulatedCameraConsentConsumer,
    ) -> Option<String> {
        let request = waiting.upgrade()?;
        let tagged = format!(
            "{SIMULATED_CAMERA_PREFIX}{}:{}",
            request.ticket, request.question
        );
        drop(request);
        if waiting.strong_count() == 0 || !consume() {
            return None;
        }
        let mut pending = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        pending.retain(|_, item| item.expires > now && item.waiting.strong_count() != 0);
        pending.insert(
            device.to_owned(),
            SimulatedPhoto {
                session: session.to_owned(),
                turn,
                grant,
                expires: now + Duration::from_secs(CAMERA_TICKET_TTL_SECS),
                waiting,
            },
        );
        Some(tagged)
    }

    fn redeem(
        &self,
        device: &str,
        session: &str,
        tagged: &str,
        generation: u64,
    ) -> Option<(String, SimulatedPhoto)> {
        let (ticket, question) = tagged.split_once(':')?;
        let mut pending = self.0.lock().ok()?;
        let item = pending.get(device)?;
        let request = item.waiting.upgrade()?;
        if !constant_time_ticket_eq(&request.ticket, ticket)
            || item.session != session
            || item.grant.generation != generation
            || item.expires <= Instant::now()
            || request.question != question
        {
            return None;
        }
        Some((question.to_owned(), pending.remove(device)?))
    }
}

// 真实问题以保留前缀开头时仅转义一次，包括用户自己输入的转义符。
pub(crate) fn camera_question_needs_escape(question: &str) -> bool {
    question
        .trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\\')
        .starts_with(SIMULATED_CAMERA_PREFIX)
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
        let ticket = camera_ticket()?;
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

    /// 写入主机摄像头（局域网 / 外置 USB）最新纯内存展示帧，绝不落盘。
    pub fn put_host_frame(
        &self,
        kind: crate::host_camera::HostCameraKind,
        triggered_by_device: Option<&str>,
        input: CameraFrameInput,
        now: u64,
    ) -> Option<u64> {
        if input.data_url.is_empty() || input.data_url.len() > MAX_PHOTO_DATA_URL {
            return None;
        }
        let Ok(mut inner) = self.0.lock() else {
            return None;
        };
        inner.next_seq = inner.next_seq.saturating_add(1);
        let seq = inner.next_seq;
        inner.host_frames.insert(
            kind,
            (
                triggered_by_device
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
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
            ),
        );
        Some(seq)
    }

    pub fn host_snapshot(
        &self,
        kind: crate::host_camera::HostCameraKind,
        after_seq: Option<u64>,
    ) -> CameraFrameSnapshot {
        let Ok(inner) = self.0.lock() else {
            return CameraFrameSnapshot {
                unchanged: false,
                pending: false,
                last_error: None,
                error_seq: None,
                frame_seq: None,
                frame: None,
            };
        };
        match inner.host_frames.get(&kind) {
            Some((_, frame)) if after_seq == Some(frame.seq) => CameraFrameSnapshot {
                unchanged: true,
                pending: false,
                last_error: None,
                error_seq: None,
                frame_seq: Some(frame.seq),
                frame: None,
            },
            Some((_, frame)) => CameraFrameSnapshot {
                unchanged: false,
                pending: false,
                last_error: None,
                error_seq: None,
                frame_seq: Some(frame.seq),
                frame: Some(frame.clone()),
            },
            None => CameraFrameSnapshot {
                unchanged: false,
                pending: false,
                last_error: None,
                error_seq: None,
                frame_seq: None,
                frame: None,
            },
        }
    }

    pub fn clear_host_frame(&self, kind: crate::host_camera::HostCameraKind) {
        if let Ok(mut inner) = self.0.lock() {
            inner.host_frames.remove(&kind);
        }
    }

    pub fn clear_device(&self, device: &str) {
        if let Ok(mut inner) = self.0.lock() {
            inner.frames.remove(device);
            inner
                .host_frames
                .retain(|_, (owner, _)| owner.as_deref() != Some(device));
            inner.tickets.remove(device);
            inner.recent_ticket_expiry.remove(device);
            inner.errors.remove(device);
        }
    }

    pub fn clear_all(&self) {
        if let Ok(mut inner) = self.0.lock() {
            inner.frames.clear();
            inner.host_frames.clear();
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

struct PreparedModelImage {
    mime: &'static str,
    bytes: Vec<u8>,
    width: u32,
    height: u32,
}

struct ValidatedVisionImage {
    orig_width: u32,
    orig_height: u32,
    model: PreparedModelImage,
}

fn decode_validated_image(
    bytes: &[u8],
    mime: &str,
) -> Result<(u32, u32, DynamicImage, Orientation), StatusCode> {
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
    let mut reader = ImageReader::with_format(Cursor::new(bytes), expect);
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    reader.limits(limits.clone());
    let mut decoder = reader
        .into_decoder()
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || w > 4096 || h > 4096 || (w as u64 * h as u64) > 16_000_000 {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    limits
        .reserve(decoder.total_bytes())
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let decoded =
        DynamicImage::from_decoder(decoder).map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    Ok((w, h, decoded, orientation))
}

fn composite_rgba_on_white(rgba: image::RgbaImage) -> image::RgbImage {
    let (w, h) = rgba.dimensions();
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in rgba.pixels() {
        let [r, g, b, a] = px.0;
        let alpha = u16::from(a);
        let inv = 255 - alpha;
        let blend = |ch: u8| -> u8 { ((u16::from(ch) * alpha + 255 * inv + 127) / 255) as u8 };
        rgb.push(blend(r));
        rgb.push(blend(g));
        rgb.push(blend(b));
    }
    image::RgbImage::from_raw(w, h, rgb).expect("rgb buffer length matches rgba dimensions")
}

fn scaled_dimensions(w: u32, h: u32, max_edge: u32) -> (u32, u32) {
    if w.max(h) <= max_edge {
        return (w, h);
    }
    if w >= h {
        let target_h = (((u64::from(h) * u64::from(max_edge)) + u64::from(w) / 2) / u64::from(w))
            .clamp(1, u64::from(max_edge)) as u32;
        (max_edge, target_h)
    } else {
        let target_w = (((u64::from(w) * u64::from(max_edge)) + u64::from(h) / 2) / u64::from(h))
            .clamp(1, u64::from(max_edge)) as u32;
        (target_w, max_edge)
    }
}

fn validate_image(bytes: &[u8], mime: &str) -> Result<(u32, u32), StatusCode> {
    let (w, h, _, _) = decode_validated_image(bytes, mime)?;
    Ok((w, h))
}

/// 单次解码完成原图校验与送模型前预处理：
/// EXIF 方向纠偏 → RGBA 白底合成 → 长边超 1568 等比缩图（不放大）→ 统一重压干净 JPEG 85（剥离 EXIF/GPS）。
fn prepare_model_image(bytes: &[u8], mime: &str) -> Result<ValidatedVisionImage, StatusCode> {
    let (orig_width, orig_height, mut decoded, orientation) = decode_validated_image(bytes, mime)?;
    if orientation != Orientation::NoTransforms {
        decoded.apply_orientation(orientation);
    }
    let rgb = if decoded.color().has_alpha() {
        composite_rgba_on_white(decoded.into_rgba8())
    } else {
        decoded.into_rgb8()
    };
    let (cur_w, cur_h) = rgb.dimensions();
    let (target_w, target_h) = scaled_dimensions(cur_w, cur_h, MODEL_IMAGE_MAX_EDGE);
    let final_rgb = if target_w != cur_w || target_h != cur_h {
        image::imageops::resize(&rgb, target_w, target_h, FilterType::Triangle)
    } else {
        rgb
    };
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, MODEL_IMAGE_JPEG_QUALITY);
    encoder
        .encode_image(&final_rgb)
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    Ok(ValidatedVisionImage {
        orig_width,
        orig_height,
        model: PreparedModelImage {
            mime: "image/jpeg",
            bytes: out,
            width: final_rgb.width(),
            height: final_rgb.height(),
        },
    })
}

/// 把送视觉模型后的干净 RGB JPEG（长边 ≤ 1568、已剥离 EXIF/GPS 与透明通道）按需缩成对话历史小图：
/// - 长边超 768 等比缩图（不放大），以 JPEG 80 编码；
/// - 原图长边已 ≤ 768 时若重编码字节不更小，直接沿用原 `model_bytes` 避免负优化膨胀；
/// - 解码加 `Limits` 兜底（受 `MODEL_IMAGE_MAX_EDGE` 保护），失败返回 `None` 跳过留图，绝不退回存大图。
fn build_history_photo_data_url(model_bytes: &[u8]) -> Option<String> {
    if model_bytes.is_empty() || model_bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    if image::guess_format(model_bytes).ok() != Some(ImageFormat::Jpeg) {
        return None;
    }
    let mut reader = ImageReader::with_format(Cursor::new(model_bytes), ImageFormat::Jpeg);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MODEL_IMAGE_MAX_EDGE);
    limits.max_image_height = Some(MODEL_IMAGE_MAX_EDGE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    reader.limits(limits.clone());
    let decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || w > MODEL_IMAGE_MAX_EDGE || h > MODEL_IMAGE_MAX_EDGE {
        return None;
    }
    limits.reserve(decoder.total_bytes()).ok()?;
    let rgb = DynamicImage::from_decoder(decoder).ok()?.into_rgb8();
    let (cur_w, cur_h) = rgb.dimensions();
    let (target_w, target_h) = scaled_dimensions(cur_w, cur_h, HISTORY_IMAGE_MAX_EDGE);
    let resized = target_w != cur_w || target_h != cur_h;
    let final_rgb = if resized {
        image::imageops::resize(&rgb, target_w, target_h, FilterType::Triangle)
    } else {
        rgb
    };
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, HISTORY_IMAGE_JPEG_QUALITY);
    encoder.encode_image(&final_rgb).ok()?;
    let chosen_bytes = if !resized && out.len() >= model_bytes.len() {
        model_bytes
    } else {
        &out
    };
    let url = moss_voice_providers::vision::data_url("image/jpeg", chosen_bytes);
    (!url.is_empty() && url.len() <= MAX_PHOTO_DATA_URL).then_some(url)
}

fn format_usage_suffix(usage: Option<VisionUsage>) -> String {
    let Some(u) = usage else {
        return String::new();
    };
    match (u.prompt_tokens, u.completion_tokens, u.total_tokens) {
        (Some(p), Some(c), _) => format!("，token {p}→{c}"),
        (_, _, Some(t)) => format!("，token {t}"),
        (Some(p), None, None) => format!("，token {p}→?"),
        (None, Some(c), None) => format!("，token ?→{c}"),
        (None, None, None) => String::new(),
    }
}
fn image_error(status: StatusCode) -> Response {
    let code = match status {
        StatusCode::PAYLOAD_TOO_LARGE => "vision_image_too_large",
        StatusCode::UNSUPPORTED_MEDIA_TYPE => "vision_image_format",
        _ => "vision_image_invalid",
    };
    fail(status, code)
}
#[derive(Clone)]
enum VisionAuthGuard {
    Http(HttpDevicePermit),
    SimulatedUpload {
        permit: HttpDevicePermit,
        shared: Arc<Shared>,
        grant: crate::debug_api::DebugAuthGrant,
        ticket: Option<SimulatedPhoto>,
    },
    Session(Arc<std::sync::atomic::AtomicBool>),
    AlwaysAllowed,
}

impl VisionAuthGuard {
    async fn is_current(&self) -> bool {
        match self {
            Self::Http(permit) => permit.current().await,
            Self::SimulatedUpload {
                permit,
                shared,
                grant,
                ticket,
            } => {
                permit.current().await
                    && shared.debug_gate.verify_grant(*grant).is_ok()
                    && ticket.as_ref().is_none_or(|t| {
                        t.waiting.strong_count() != 0
                            && shared.device_requests.lock().is_ok_and(|map| {
                                map.get(&permit.device)
                                    .is_some_and(|h| h.session_id == t.session && h.turn == t.turn)
                            })
                    })
            }
            Self::Session(flag) => flag.load(std::sync::atomic::Ordering::Acquire),
            Self::AlwaysAllowed => true,
        }
    }
}

#[derive(Debug)]
enum GuardedVisionError {
    Timeout,
    Revoked,
    Disabled,
}

async fn validate_image_async(mime: &str, bytes: &[u8]) -> Result<(u32, u32), StatusCode> {
    let owned = bytes.to_vec();
    let mime = mime.to_owned();
    match tokio::task::spawn_blocking(move || validate_image(&owned, &mime)).await {
        Ok(res) => res,
        Err(_) => Err(StatusCode::UNPROCESSABLE_ENTITY),
    }
}

async fn prepare_model_image_async(
    mime: &str,
    bytes: &[u8],
) -> Result<ValidatedVisionImage, StatusCode> {
    let owned = bytes.to_vec();
    let mime = mime.to_owned();
    match tokio::task::spawn_blocking(move || prepare_model_image(&owned, &mime)).await {
        Ok(res) => res,
        Err(_) => Err(StatusCode::UNPROCESSABLE_ENTITY),
    }
}

async fn open_vision_session(factory: &Arc<dyn VisionFactory>) -> Option<VisionSession> {
    let f = factory.clone();
    tokio::task::spawn_blocking(move || f.open())
        .await
        .ok()
        .flatten()
}

async fn still_current_async(factory: &Arc<dyn VisionFactory>, generation: u64) -> bool {
    let f = factory.clone();
    matches!(
        tokio::task::spawn_blocking(move || f.still_current(generation)).await,
        Ok(true)
    )
}

// Dropping this future also drops the provider request. Authorization/config
// revocation must not leave a model request running with old access.
async fn guarded_explain_with(
    snapshot: &VisionSession,
    auth: &VisionAuthGuard,
    factory: Arc<dyn VisionFactory>,
    question: &str,
    mime: &str,
    bytes: &[u8],
    timeout: Duration,
) -> Result<Result<VisionReply, VisionFailure>, GuardedVisionError> {
    let task = snapshot.provider.explain_with_meta(question, mime, bytes);
    tokio::pin!(task);
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let mut checks = tokio::time::interval(Duration::from_millis(100));
    checks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            result = &mut task => return Ok(result),
            _ = &mut deadline => return Err(GuardedVisionError::Timeout),
            _ = checks.tick() => {
                if !auth.is_current().await {
                    return Err(GuardedVisionError::Revoked);
                }
                if !still_current_async(&factory, snapshot.generation).await {
                    return Err(GuardedVisionError::Disabled);
                }
            }
        }
    }
}

#[cfg(test)]
async fn guarded_explain(
    snapshot: &VisionSession,
    permit: &HttpDevicePermit,
    factory: Arc<dyn VisionFactory>,
    question: &str,
    mime: &str,
    bytes: &[u8],
    timeout: Duration,
) -> Result<Result<VisionReply, VisionFailure>, GuardedVisionError> {
    guarded_explain_with(
        snapshot,
        &VisionAuthGuard::Http(permit.clone()),
        factory,
        question,
        mime,
        bytes,
        timeout,
    )
    .await
}

struct VisionInferenceSuccess {
    trusted_for_capability_probe: bool,
    clean_text: String,
    generation: u64,
    vision_ms: u64,
    usage: Option<VisionUsage>,
    sent_bytes: usize,
    model_width: u32,
    model_height: u32,
}

enum VisionInferenceError {
    Revoked,
    Disabled {
        vision_ms: u64,
    },
    Timeout {
        vision_ms: u64,
    },
    UnsupportedImage {
        vision_ms: u64,
    },
    Failed {
        code: &'static str,
        detail: String,
        kind: VisionFailKind,
        vision_ms: u64,
    },
}

/// 小智 HTTP 看图与主机摄像头（LAN / 外置 USB）共用的零重复核心推理管线：
/// 代次/授权护栏推理 → 结束复核授权与代次 → 封闭失败枚举归一。
async fn run_guarded_vision_inference(
    snapshot: &VisionSession,
    auth: &VisionAuthGuard,
    factory: &Arc<dyn VisionFactory>,
    question: &str,
    model: &PreparedModelImage,
    timeout: Duration,
) -> Result<VisionInferenceSuccess, VisionInferenceError> {
    let began = Instant::now();
    let result = guarded_explain_with(
        snapshot,
        auth,
        factory.clone(),
        question,
        model.mime,
        &model.bytes,
        timeout,
    )
    .await;
    let vision_ms = began.elapsed().as_millis() as u64;
    if !auth.is_current().await {
        return Err(VisionInferenceError::Revoked);
    }
    let generation = snapshot.generation;
    if !still_current_async(factory, generation).await {
        return Err(VisionInferenceError::Disabled { vision_ms });
    }
    match result {
        Ok(Ok(reply)) if !reply.text.trim().is_empty() => {
            let clean_text: String = reply.text.chars().take(2000).collect();
            Ok(VisionInferenceSuccess {
                trusted_for_capability_probe: reply.trusted_for_capability_probe,
                clean_text,
                generation,
                vision_ms,
                usage: reply.usage,
                sent_bytes: model.bytes.len(),
                model_width: model.width,
                model_height: model.height,
            })
        }
        Err(GuardedVisionError::Revoked) => Err(VisionInferenceError::Revoked),
        Err(GuardedVisionError::Disabled) => Err(VisionInferenceError::Disabled { vision_ms }),
        Err(GuardedVisionError::Timeout) | Ok(Err(VisionFailure::Timeout)) => {
            Err(VisionInferenceError::Timeout { vision_ms })
        }
        Ok(Err(VisionFailure::UnsupportedImage)) => {
            Err(VisionInferenceError::UnsupportedImage { vision_ms })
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
                        VisionFailure::Connect => VisionFailKind::Upstream,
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
            Err(VisionInferenceError::Failed {
                code,
                detail,
                kind,
                vision_ms,
            })
        }
    }
}

struct HistoryPhotoDraft {
    question: String,
    text: String,
    model_bytes: Vec<u8>,
    vision_auth_generation: u64,
}

enum HistoryWritePlan {
    Skip,
    Immediate(Option<String>),
    Probe(Arc<dyn VisionProvider>, Vec<u8>),
}

/// 统一的 `keep_in_history` 写入与 32×32 后台异步多模态探测调度（绑定 `session_id` 与单调代次）。
/// 历史小图（≤ 768 / JPEG 80）仅在确认留图时于 `spawn_blocking` 按需延迟生成，默认关闭零额外编码开销。
async fn commit_history_photo_or_probe(
    photos: Arc<VisionPhotos>,
    factory: Arc<dyn VisionFactory>,
    auth: VisionAuthGuard,
    device_id: String,
    session_id: Option<String>,
    draft: HistoryPhotoDraft,
    allow_write: bool,
) {
    if !allow_write {
        return;
    }
    let HistoryPhotoDraft {
        question,
        text,
        model_bytes,
        vision_auth_generation: generation,
    } = draft;
    let factory_check = factory.clone();
    let plan = tokio::task::spawn_blocking(move || {
        if !factory_check.still_current(generation) {
            return HistoryWritePlan::Skip;
        }
        if factory_check.keep_in_history() {
            return HistoryWritePlan::Immediate(build_history_photo_data_url(&model_bytes));
        }
        match factory_check.dialog_history_probe() {
            Some(probe_provider) => HistoryWritePlan::Probe(probe_provider, model_bytes),
            None => HistoryWritePlan::Skip,
        }
    })
    .await
    .unwrap_or(HistoryWritePlan::Skip);
    match plan {
        HistoryWritePlan::Skip | HistoryWritePlan::Immediate(None) => {}
        HistoryWritePlan::Immediate(Some(data_url)) => {
            photos.put_for_session(
                &device_id,
                session_id.as_deref(),
                Photo {
                    question,
                    text,
                    data_url,
                    vision_auth_generation: generation,
                },
            );
        }
        HistoryWritePlan::Probe(probe_provider, model_bytes) => {
            tokio::spawn(async move {
                let Some(png) = synthetic_probe_png() else {
                    return;
                };
                let probe_ok = matches!(
                    tokio::time::timeout(
                        Duration::from_secs(6),
                        probe_provider.explain_with_meta("请仅用一句话描述此测试图像。", "image/png", &png),
                    )
                    .await,
                    Ok(Ok(reply)) if reply.trusted_for_capability_probe
                );
                if !probe_ok || !auth.is_current().await {
                    return;
                }
                let f_keep = factory.clone();
                let maybe_data_url = tokio::task::spawn_blocking(move || {
                    (f_keep.still_current(generation) && f_keep.keep_in_history())
                        .then(|| build_history_photo_data_url(&model_bytes))
                        .flatten()
                })
                .await
                .ok()
                .flatten();
                if let Some(data_url) = maybe_data_url
                    && auth.is_current().await
                    && still_current_async(&factory, generation).await
                {
                    photos.put_if_absent_for_session(
                        &device_id,
                        session_id.as_deref(),
                        Photo {
                            question,
                            text,
                            data_url,
                            vision_auth_generation: generation,
                        },
                    );
                }
            });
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
    let captured_session_id = shared
        .device_requests
        .lock()
        .ok()
        .and_then(|map| map.get(&permit.device).map(|h| h.session_id.clone()));
    // 收正文可能跨越关窗或令牌换代。
    let debug_generation = shared.debug_gate.snapshot().generation;
    let was_simulated = shared.is_bench_window_active(&permit.device)
        || shared.is_device_in_simulated_turn(&permit.device);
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
                // 包装长度不挤占原问题的 2000 字限额，拆票后另验正文。
                if text.trim().is_empty()
                    || text.chars().count()
                        > MAX_QUESTION_CHARS + SIMULATED_CAMERA_PREFIX.len() + 33
                {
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
    if let Some(raw_ticket) = question.trim().strip_prefix(CAMERA_PREVIEW_PREFIX) {
        let (w, h) = match validate_image_async(&mime, &bytes).await {
            Ok(dim) => dim,
            Err(status) => {
                record_bad_image(Some(&question));
                return image_error(status);
            }
        };
        if !permit.current().await {
            return fail(StatusCode::FORBIDDEN, "vision_revoked");
        }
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
    let (question, ticket) =
        if let Some(tagged) = question.trim_start().strip_prefix(SIMULATED_CAMERA_PREFIX) {
            // 保留前缀只进入验票分支，绝不降级成真实上传或另外消费桌面许可。
            let photo = captured_session_id.as_deref().and_then(|session| {
                shared.simulated_camera_explain_tickets.redeem(
                    &permit.device,
                    session,
                    tagged,
                    debug_generation,
                )
            });
            let Some((original, photo)) = photo else {
                return fail(StatusCode::FORBIDDEN, "vision_simulated_consent_required");
            };
            (original, Some(photo))
        } else {
            let literal = question
                .strip_prefix('\\')
                .filter(|q| camera_question_needs_escape(q))
                .unwrap_or(&question);
            if literal.chars().count() > MAX_QUESTION_CHARS {
                return fail(StatusCode::UNPROCESSABLE_ENTITY, "vision_question_invalid");
            }
            (literal.to_owned(), None)
        };
    let prepared = match prepare_model_image_async(&mime, &bytes).await {
        Ok(prepared) => prepared,
        Err(status) => {
            record_bad_image(Some(&question));
            return image_error(status);
        }
    };
    let (w, h) = (prepared.orig_width, prepared.orig_height);
    let model = prepared.model;
    if !permit.current().await {
        return fail(StatusCode::FORBIDDEN, "vision_revoked");
    }
    let in_simulated_or_bench = shared.is_bench_window_active(&permit.device)
        || shared.is_device_in_simulated_turn(&permit.device);
    let simulated_upload = ticket.is_some() || was_simulated || in_simulated_or_bench;
    let auth = if simulated_upload {
        let grant = crate::debug_api::DebugAuthGrant {
            generation: debug_generation,
        };
        if shared.debug_gate.verify_grant(grant).is_err() {
            return fail(StatusCode::FORBIDDEN, "vision_simulated_consent_required");
        }
        if ticket.is_none()
            && (!in_simulated_or_bench
                || !shared
                    .config
                    .simulated_camera_consent
                    .as_ref()
                    .is_some_and(|consume| consume()))
        {
            return fail(StatusCode::FORBIDDEN, "vision_simulated_consent_required");
        }
        VisionAuthGuard::SimulatedUpload {
            permit: permit.clone(),
            shared: shared.clone(),
            grant,
            ticket,
        }
    } else {
        VisionAuthGuard::Http(permit.clone())
    };
    let Some(factory) = shared.config.vision.clone() else {
        shared
            .vision_failures
            .record(&permit.device, VisionFailKind::Disabled, permit.started_at);
        record_vision_disabled_trace(&shared, &permit.device);
        return fail(StatusCode::FORBIDDEN, "vision_disabled");
    };
    let Some(snapshot) = open_vision_session(&factory).await else {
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
                "orig_bytes": bytes.len(),
                "model_bytes": model.bytes.len(),
                "model_width": model.width,
                "model_height": model.height,
            });
            crate::session::scrub_trace_value(&mut data);
            let step = format!(
                "设备拍了照片（{w}×{h}，{} B），开始请视觉模型看图",
                bytes.len()
            );
            trace.record("voice", &flow, "vision_start", &step, data);
            (trace, turn, flow)
        });
    // 打开视觉模型可能阻塞，此时工具可能已超时或被打断。
    if simulated_upload && !auth.is_current().await {
        return fail(StatusCode::FORBIDDEN, "vision_simulated_consent_required");
    }
    let inference =
        run_guarded_vision_inference(&snapshot, &auth, &factory, &question, &model, MODEL_TIMEOUT)
            .await;
    // 只有设备仍被允许且看图开关未关闭时才允许写入过程记录与照片附件，先脱敏再拼可读 step；
    // 同一次看图的开始、照片与结束固定在同一目录，避免中途切换保存位置把它们拆散。
    // n235 用户明确选定选项 B：保留小智自带摄像头成功看图时的 `trace.save_file("voice", "camera-photo", ...)`。
    let record_vision_trace = |answer: Option<String>,
                               error: Option<String>,
                               vision_ms: u64,
                               sent_bytes: usize,
                               model_width: u32,
                               model_height: u32,
                               usage: Option<VisionUsage>| {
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
        // 看图失败时不落盘照片附件、不记录问题原文（只记尺寸、字节数、耗时与封闭失败枚举），守住失败诊断隐私边界。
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
                "orig_bytes": bytes.len(),
                "model_bytes": sent_bytes,
                "model_width": model_width,
                "model_height": model_height,
                "vision_ms": vision_ms,
                "prompt_tokens": usage.and_then(|u| u.prompt_tokens),
                "completion_tokens": usage.and_then(|u| u.completion_tokens),
                "total_tokens": usage.and_then(|u| u.total_tokens),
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
            let usage_suffix = format_usage_suffix(usage);
            let step = format!(
                "设备拍照请 MOSS 看图（{w}×{h}，耗时 {vision_ms}ms{usage_suffix}），问题「{safe_q}」→ 回答「{}」，照片：{file_label}",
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
                "orig_bytes": bytes.len(),
                "model_bytes": sent_bytes,
                "model_width": model_width,
                "model_height": model_height,
                "vision_ms": vision_ms,
                "error": error,
            });
            crate::session::scrub_trace_value(&mut data);
            let step = format!(
                "设备拍照请 MOSS 看图失败（耗时 {vision_ms}ms）：{}",
                data["error"].as_str().unwrap_or("未知原因")
            );
            trace.record("voice", &flow, "vision", &step, data);
        }
    };
    match inference {
        Ok(ok) => {
            let clean_text = ok.clean_text;
            let generation = ok.generation;
            let history_draft = HistoryPhotoDraft {
                question: question.chars().take(200).collect(),
                text: clean_text.chars().take(400).collect(),
                model_bytes: model.bytes,
                vision_auth_generation: generation,
            };
            // n235：若设备在推理期间已重连到新会话，禁止把旧会话迟到照片写入新会话上下文。
            let session_still_matches = match captured_session_id.as_deref() {
                Some(captured) => shared.device_requests.lock().ok().is_none_or(|map| {
                    map.get(&permit.device)
                        .is_none_or(|h| h.session_id == captured)
                }),
                None => true,
            };
            // 桌面预览保留原图字节与原始尺寸，不降质。
            let preview_data_url = moss_voice_providers::vision::data_url(&mime, &bytes);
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
                    data_url: preview_data_url,
                },
                unix_now(),
            );
            commit_history_photo_or_probe(
                shared.vision_photos.clone(),
                factory.clone(),
                auth.clone(),
                permit.device.clone(),
                captured_session_id.clone(),
                history_draft,
                !simulated_upload && session_still_matches && ok.trusted_for_capability_probe,
            )
            .await;
            if !permit.current().await {
                shared.camera_preview.clear_device(&permit.device);
                let _ = shared.vision_photos.take(&permit.device);
                return fail(StatusCode::FORBIDDEN, "vision_revoked");
            }
            record_vision_trace(
                Some(clean_text.clone()),
                None,
                ok.vision_ms,
                ok.sent_bytes,
                ok.model_width,
                ok.model_height,
                ok.usage,
            );
            shared.vision_failures.clear(&permit.device);
            response(StatusCode::OK, json!({"success":true,"text":clean_text}))
        }
        Err(VisionInferenceError::Revoked) => fail(StatusCode::FORBIDDEN, "vision_revoked"),
        Err(VisionInferenceError::Disabled { .. }) => {
            shared.vision_failures.record(
                &permit.device,
                VisionFailKind::Disabled,
                permit.started_at,
            );
            record_vision_disabled_trace(&shared, &permit.device);
            fail(StatusCode::FORBIDDEN, "vision_disabled")
        }
        Err(VisionInferenceError::Timeout { vision_ms }) => {
            shared.vision_failures.record(
                &permit.device,
                VisionFailKind::Timeout,
                permit.started_at,
            );
            record_vision_trace(
                None,
                Some("timeout".into()),
                vision_ms,
                model.bytes.len(),
                model.width,
                model.height,
                None,
            );
            fail(StatusCode::GATEWAY_TIMEOUT, "vision_model_timeout")
        }
        Err(VisionInferenceError::UnsupportedImage { vision_ms }) => {
            shared.vision_failures.record(
                &permit.device,
                VisionFailKind::UnsupportedImage,
                permit.started_at,
            );
            record_vision_trace(
                None,
                Some("unsupported_image".into()),
                vision_ms,
                model.bytes.len(),
                model.width,
                model.height,
                None,
            );
            fail(StatusCode::BAD_REQUEST, "vision_model_unsupported_image")
        }
        Err(VisionInferenceError::Failed {
            code,
            detail,
            kind,
            vision_ms,
        }) => {
            shared
                .vision_failures
                .record(&permit.device, kind, permit.started_at);
            record_vision_trace(
                None,
                Some(detail),
                vision_ms,
                model.bytes.len(),
                model.width,
                model.height,
                None,
            );
            fail(StatusCode::BAD_GATEWAY, code)
        }
    }
}

/// 主机摄像头（LAN / 外置 USB）视觉推理成功返回（纯内存，不落盘）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostExplainSuccess {
    pub text: String,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    pub capture_ms: u64,
    pub vision_ms: u64,
}

/// 主机摄像头（LAN / 外置 USB）视觉推理失败原因（封闭枚举，不含 URL/IP/凭据/USB 硬件 ID）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostExplainError {
    Busy,
    Revoked,
    Disabled,
    InvalidImage,
    Timeout,
    UnsupportedImage,
    Auth,
    Configuration,
    Upstream,
    Malformed(MalformedDetail),
}

impl HostExplainError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Busy => "vision_busy",
            Self::Revoked => "vision_revoked",
            Self::Disabled => "vision_disabled",
            Self::InvalidImage => "vision_image_invalid",
            Self::Timeout => "vision_model_timeout",
            Self::UnsupportedImage => "vision_model_unsupported_image",
            Self::Auth => "vision_model_auth",
            Self::Configuration => "vision_model_configuration",
            Self::Upstream => "vision_model_upstream",
            Self::Malformed(_) => "vision_model_invalid_response",
        }
    }

    pub fn to_spoken_zh(self, kind: crate::host_camera::HostCameraKind) -> String {
        let label = kind.label_zh();
        match self {
            Self::Busy => format!("{label}画面已拿到，但当前已有另一张照片正在识别，请稍后再试。"),
            Self::Revoked => "当前设备授权已撤销，无法完成看图。".to_owned(),
            Self::Disabled => VISION_UNAVAILABLE_ZH.to_owned(),
            Self::InvalidImage => format!("{label}传回的图像格式或尺寸不符合要求，请稍后再试。"),
            Self::Timeout => format!("{label}画面已拍到，但视觉模型响应超时，请稍后再试。"),
            Self::UnsupportedImage => format!(
                "{label}画面已拍到，但当前使用的模型不支持看图，请在电脑 MOSS 语音中心配置多模态视觉模型。"
            ),
            Self::Auth => format!(
                "{label}画面已拍到，但视觉模型鉴权失败，请在电脑 MOSS 语音中心核对视觉模型密钥。"
            ),
            Self::Configuration => format!(
                "{label}画面已拍到，但视觉模型配置无效，请在电脑 MOSS 语音中心检查视觉模型地址与名称。"
            ),
            Self::Upstream => format!("{label}画面已拍到，但视觉模型服务返回异常，请稍后再试。"),
            Self::Malformed(detail)
                if detail.finish_reason == VisionFinishReason::ContentFilter =>
            {
                format!(
                    "{label}画面已拍到，但视觉模型因内容审核未返回描述，请换个角度或说明想看的具体物体。"
                )
            }
            Self::Malformed(_) => {
                format!("{label}画面已拍到，但视觉模型未返回可用描述，请稍后再试。")
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct HostVisionTraceMetrics {
    orig_width: u32,
    orig_height: u32,
    orig_bytes: usize,
    model_bytes: Option<usize>,
    model_width: Option<u32>,
    model_height: Option<u32>,
    capture_ms: u64,
    vision_ms: u64,
    usage: Option<VisionUsage>,
}

/// 统一多源语音看图执行器（n235）：
/// - 统筹小智自带、局域网 MJPEG 与仅外置 USB 摄像头（绝不调用电脑内置摄像头）；
/// - 与小智 HTTP `/mcp/vision/explain` 共用同一份 `VisionQuotas`、`VisionPhotos`（带 `session_id`）、
///   `CameraPreviewStore` 展示槽与 `run_guarded_vision_inference` 推理护栏；
/// - 主机摄像头（LAN / USB）照片全程纯内存，绝不落盘、绝不调 `trace.save_file`。
pub struct HostLook {
    capture: crate::host_camera::CameraCapture,
    vision: Option<Arc<dyn VisionFactory>>,
    quotas: Arc<VisionQuotas>,
    photos: Arc<VisionPhotos>,
    camera_preview: Arc<CameraPreviewStore>,
    process_trace: Option<laser_runtime::ProcessTrace>,
}

impl HostLook {
    pub fn new(
        capture: crate::host_camera::CameraCapture,
        vision: Option<Arc<dyn VisionFactory>>,
        quotas: Arc<VisionQuotas>,
        photos: Arc<VisionPhotos>,
        camera_preview: Arc<CameraPreviewStore>,
        process_trace: Option<laser_runtime::ProcessTrace>,
    ) -> Self {
        Self {
            capture,
            vision,
            quotas,
            photos,
            camera_preview,
            process_trace,
        }
    }

    pub fn policy(&self) -> crate::host_camera::VoiceCamerasPolicy {
        (self.capture.policy)()
    }

    /// 现在看不了图时要对用户说的原因；能看时返回 `None`。
    async fn vision_unavailable_reason(&self) -> Option<String> {
        let Some(factory) = self.vision.clone() else {
            return Some(VISION_UNAVAILABLE_ZH.to_owned());
        };
        tokio::task::spawn_blocking(move || factory.unavailable_reason())
            .await
            .unwrap_or_else(|_| Some(VISION_UNAVAILABLE_ZH.to_owned()))
    }

    fn compute_availability_sync(
        source: &dyn crate::host_camera::HostCameraSource,
        device_id: &str,
        has_xiaozhi_camera: bool,
        policy: &crate::host_camera::VoiceCamerasPolicy,
    ) -> crate::conversation::CameraAvailability {
        let xiaozhi_reason =
            (!has_xiaozhi_camera).then(|| "当前这台小智设备未上报摄像头功能".to_owned());
        if !policy.allows_device(device_id) {
            return crate::conversation::CameraAvailability {
                xiaozhi: has_xiaozhi_camera,
                lan: false,
                usb: false,
                xiaozhi_reason,
                lan_reason: Some(if policy.lan_enabled {
                    "当前这台小智设备未被允许调用局域网摄像头，请在电脑 MOSS 的摄像头页面“更多选项”里勾选它"
                        .to_owned()
                } else {
                    "局域网摄像头未开启".to_owned()
                }),
                usb_reason: Some(if policy.usb_enabled {
                    "当前这台小智设备未被允许调用外置 USB 摄像头，请在电脑 MOSS 的摄像头页面“更多选项”里勾选它"
                        .to_owned()
                } else {
                    "外置 USB 摄像头未开启".to_owned()
                }),
            };
        }
        let host = source.availability(policy);
        let lan_available = policy.lan_enabled && host.lan_available;
        let lan_reason = if lan_available {
            None
        } else if !policy.lan_enabled {
            Some("局域网摄像头未开启".to_owned())
        } else {
            host.lan_reason
                .or_else(|| Some("局域网摄像头当前不可用，请检查配置与网络连接".to_owned()))
        };
        let has_selected_usb = !policy.usb_device_id.trim().is_empty();
        let usb_available = policy.usb_enabled && has_selected_usb && host.usb_available;
        let usb_reason = if usb_available {
            None
        } else if !policy.usb_enabled {
            Some("外置 USB 摄像头未开启".to_owned())
        } else if !has_selected_usb {
            host.usb_reason.or_else(|| {
                Some("还没插上或还没确认，请插好后到电脑 MOSS 的摄像头页面确认（不会调用电脑内置摄像头）".to_owned())
            })
        } else {
            host.usb_reason.or_else(|| {
                Some("选定的外置 USB 摄像头当前不可用（不会调用电脑内置摄像头）".to_owned())
            })
        };
        crate::conversation::CameraAvailability {
            xiaozhi: has_xiaozhi_camera,
            lan: lan_available,
            usb: usb_available,
            xiaozhi_reason,
            lan_reason,
            usb_reason,
        }
    }

    fn emit_host_vision_trace(
        &self,
        context: &crate::conversation::ToolContext,
        turn_trace: Option<&crate::conversation::TurnTrace>,
        kind: crate::host_camera::HostCameraKind,
        metrics: HostVisionTraceMetrics,
        answer: Option<&str>,
        error: Option<&str>,
    ) {
        // 严守隐私边界：主机摄像头照片全程纯内存，绝不调 trace.save_file，绝不写入字节/URL/IP/凭据/USB 硬件 ID。
        let (trace, turn, flow) = if let Some(tt) = turn_trace
            && let Some(t) = tt.trace.as_ref().filter(|t| t.enabled())
        {
            (t.clone(), tt.turn, tt.flow.clone())
        } else if let Some(t) = self.process_trace.as_ref().filter(|t| t.enabled()) {
            (
                t.scoped(),
                0,
                crate::session::device_flow(&context.device_id),
            )
        } else {
            return;
        };
        let HostVisionTraceMetrics {
            orig_width: width,
            orig_height: height,
            orig_bytes: bytes_len,
            model_bytes,
            model_width,
            model_height,
            capture_ms,
            vision_ms,
            usage,
        } = metrics;
        let mut data = if let Some(answer_text) = answer {
            json!({
                "device_id": context.device_id,
                "session_id": context.session_id,
                "turn": turn,
                "source": kind.as_str(),
                "width": width,
                "height": height,
                "bytes": bytes_len,
                "orig_bytes": bytes_len,
                "model_bytes": model_bytes,
                "model_width": model_width,
                "model_height": model_height,
                "capture_ms": capture_ms,
                "vision_ms": vision_ms,
                "prompt_tokens": usage.and_then(|u| u.prompt_tokens),
                "completion_tokens": usage.and_then(|u| u.completion_tokens),
                "total_tokens": usage.and_then(|u| u.total_tokens),
                "answer": answer_text,
                "error": Value::Null,
            })
        } else {
            json!({
                "device_id": context.device_id,
                "session_id": context.session_id,
                "turn": turn,
                "source": kind.as_str(),
                "width": width,
                "height": height,
                "bytes": bytes_len,
                "orig_bytes": bytes_len,
                "model_bytes": model_bytes,
                "model_width": model_width,
                "model_height": model_height,
                "capture_ms": capture_ms,
                "vision_ms": vision_ms,
                "error": error.unwrap_or("unknown"),
            })
        };
        crate::session::scrub_trace_value(&mut data);
        let step = if answer.is_some() {
            let usage_suffix = format_usage_suffix(usage);
            format!(
                "{}纯内存看图完成（{width}×{height}，{bytes_len} B，采集 {capture_ms} ms / 识别 {vision_ms} ms{usage_suffix}）→ 回答「{}」",
                kind.label_zh(),
                data["answer"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(80)
                    .collect::<String>()
            )
        } else {
            format!(
                "{}看图失败（采集 {capture_ms} ms / 识别 {vision_ms} ms）：{}",
                kind.label_zh(),
                data["error"].as_str().unwrap_or("unknown")
            )
        };
        trace.record("voice", &flow, "vision", &step, data);
    }

    /// 对主机摄像头（LAN / 外置 USB）已采集的纯内存帧执行统一校验、配额、代次护栏与视觉推理。
    /// 绝不落盘、绝不调 `trace.save_file`。
    pub async fn explain_host_frame(
        &self,
        context: &crate::conversation::ToolContext,
        kind: crate::host_camera::HostCameraKind,
        question: &str,
        frame: crate::host_camera::HostCameraFrame,
        permission: Option<Arc<std::sync::atomic::AtomicBool>>,
    ) -> Result<HostExplainSuccess, HostExplainError> {
        self.explain_host_frame_with_trace(context, kind, question, frame, permission, None)
            .await
    }

    pub(crate) async fn explain_host_frame_with_trace(
        &self,
        context: &crate::conversation::ToolContext,
        kind: crate::host_camera::HostCameraKind,
        question: &str,
        frame: crate::host_camera::HostCameraFrame,
        permission: Option<Arc<std::sync::atomic::AtomicBool>>,
        turn_trace: Option<crate::conversation::TurnTrace>,
    ) -> Result<HostExplainSuccess, HostExplainError> {
        self.explain_host_frame_inner(context, kind, question, frame, permission, turn_trace, true)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn explain_host_frame_inner(
        &self,
        context: &crate::conversation::ToolContext,
        kind: crate::host_camera::HostCameraKind,
        question: &str,
        frame: crate::host_camera::HostCameraFrame,
        permission: Option<Arc<std::sync::atomic::AtomicBool>>,
        turn_trace: Option<crate::conversation::TurnTrace>,
        allow_history_write: bool,
    ) -> Result<HostExplainSuccess, HostExplainError> {
        let auth = match permission {
            Some(flag) => VisionAuthGuard::Session(flag),
            None => VisionAuthGuard::AlwaysAllowed,
        };
        if !auth.is_current().await {
            return Err(HostExplainError::Revoked);
        }
        let Some(_quota) = self.quotas.take(&context.device_id) else {
            self.emit_host_vision_trace(
                context,
                turn_trace.as_ref(),
                kind,
                HostVisionTraceMetrics {
                    orig_width: frame.width,
                    orig_height: frame.height,
                    orig_bytes: frame.bytes.len(),
                    capture_ms: frame.capture_ms,
                    ..HostVisionTraceMetrics::default()
                },
                None,
                Some("vision_busy"),
            );
            return Err(HostExplainError::Busy);
        };
        let bytes_len = frame.bytes.len();
        let prepared = match prepare_model_image_async(&frame.mime, &frame.bytes).await {
            Ok(prepared) => prepared,
            Err(_) => {
                self.emit_host_vision_trace(
                    context,
                    turn_trace.as_ref(),
                    kind,
                    HostVisionTraceMetrics {
                        orig_bytes: bytes_len,
                        capture_ms: frame.capture_ms,
                        ..HostVisionTraceMetrics::default()
                    },
                    None,
                    Some("vision_image_invalid"),
                );
                return Err(HostExplainError::InvalidImage);
            }
        };
        let (w, h) = (prepared.orig_width, prepared.orig_height);
        let model = prepared.model;
        let base_metrics = HostVisionTraceMetrics {
            orig_width: w,
            orig_height: h,
            orig_bytes: bytes_len,
            model_bytes: Some(model.bytes.len()),
            model_width: Some(model.width),
            model_height: Some(model.height),
            capture_ms: frame.capture_ms,
            vision_ms: 0,
            usage: None,
        };
        if !auth.is_current().await {
            return Err(HostExplainError::Revoked);
        }
        let Some(factory) = self.vision.clone() else {
            self.emit_host_vision_trace(
                context,
                turn_trace.as_ref(),
                kind,
                base_metrics,
                None,
                Some("vision_disabled"),
            );
            return Err(HostExplainError::Disabled);
        };
        let Some(snapshot) = open_vision_session(&factory).await else {
            self.emit_host_vision_trace(
                context,
                turn_trace.as_ref(),
                kind,
                base_metrics,
                None,
                Some("vision_disabled"),
            );
            return Err(HostExplainError::Disabled);
        };
        let inference = run_guarded_vision_inference(
            &snapshot,
            &auth,
            &factory,
            question,
            &model,
            crate::host_camera::HOST_VISION_TIMEOUT,
        )
        .await;
        match inference {
            Ok(ok) => {
                let history_draft = HistoryPhotoDraft {
                    question: question.chars().take(200).collect(),
                    text: ok.clean_text.chars().take(400).collect(),
                    model_bytes: model.bytes,
                    vision_auth_generation: ok.generation,
                };
                // 桌面预览保留原图字节与原始尺寸，不降质。
                let preview_data_url =
                    moss_voice_providers::vision::data_url(&frame.mime, &frame.bytes);
                self.camera_preview.put_host_frame(
                    kind,
                    Some(&context.device_id),
                    CameraFrameInput {
                        source: kind.preview_source_tag(),
                        question: question.chars().take(200).collect(),
                        summary: ok.clean_text.chars().take(600).collect(),
                        mime: frame.mime.clone(),
                        width: w,
                        height: h,
                        size_bytes: bytes_len,
                        data_url: preview_data_url,
                    },
                    unix_now(),
                );
                commit_history_photo_or_probe(
                    self.photos.clone(),
                    factory.clone(),
                    auth.clone(),
                    context.device_id.clone(),
                    Some(context.session_id.clone()),
                    history_draft,
                    allow_history_write && ok.trusted_for_capability_probe,
                )
                .await;
                if !auth.is_current().await {
                    self.camera_preview.clear_device(&context.device_id);
                    self.photos
                        .clear_session(&context.device_id, &context.session_id);
                    return Err(HostExplainError::Revoked);
                }
                self.emit_host_vision_trace(
                    context,
                    turn_trace.as_ref(),
                    kind,
                    HostVisionTraceMetrics {
                        model_bytes: Some(ok.sent_bytes),
                        model_width: Some(ok.model_width),
                        model_height: Some(ok.model_height),
                        vision_ms: ok.vision_ms,
                        usage: ok.usage,
                        ..base_metrics
                    },
                    Some(&ok.clean_text),
                    None,
                );
                Ok(HostExplainSuccess {
                    text: ok.clean_text,
                    width: w,
                    height: h,
                    bytes: bytes_len,
                    capture_ms: frame.capture_ms,
                    vision_ms: ok.vision_ms,
                })
            }
            Err(VisionInferenceError::Revoked) => Err(HostExplainError::Revoked),
            Err(VisionInferenceError::Disabled { vision_ms }) => {
                self.emit_host_vision_trace(
                    context,
                    turn_trace.as_ref(),
                    kind,
                    HostVisionTraceMetrics {
                        vision_ms,
                        ..base_metrics
                    },
                    None,
                    Some("vision_disabled"),
                );
                Err(HostExplainError::Disabled)
            }
            Err(VisionInferenceError::Timeout { vision_ms }) => {
                self.emit_host_vision_trace(
                    context,
                    turn_trace.as_ref(),
                    kind,
                    HostVisionTraceMetrics {
                        vision_ms,
                        ..base_metrics
                    },
                    None,
                    Some("vision_model_timeout"),
                );
                Err(HostExplainError::Timeout)
            }
            Err(VisionInferenceError::UnsupportedImage { vision_ms }) => {
                self.emit_host_vision_trace(
                    context,
                    turn_trace.as_ref(),
                    kind,
                    HostVisionTraceMetrics {
                        vision_ms,
                        ..base_metrics
                    },
                    None,
                    Some("vision_model_unsupported_image"),
                );
                Err(HostExplainError::UnsupportedImage)
            }
            Err(VisionInferenceError::Failed {
                kind: fail_kind,
                vision_ms,
                ..
            }) => {
                let err = match fail_kind {
                    VisionFailKind::Busy => HostExplainError::Busy,
                    VisionFailKind::Disabled => HostExplainError::Disabled,
                    VisionFailKind::Configuration => HostExplainError::Configuration,
                    VisionFailKind::InvalidImage => HostExplainError::InvalidImage,
                    VisionFailKind::Timeout => HostExplainError::Timeout,
                    VisionFailKind::UnsupportedImage => HostExplainError::UnsupportedImage,
                    VisionFailKind::Auth => HostExplainError::Auth,
                    VisionFailKind::Upstream => HostExplainError::Upstream,
                    VisionFailKind::Malformed(detail) => HostExplainError::Malformed(detail),
                };
                self.emit_host_vision_trace(
                    context,
                    turn_trace.as_ref(),
                    kind,
                    HostVisionTraceMetrics {
                        vision_ms,
                        ..base_metrics
                    },
                    None,
                    Some(err.code()),
                );
                Err(err)
            }
        }
    }

    /// 统一执行一次 `camera_look_tool`（及开启主机摄像头后转导过来的 `device__self_camera_take_photo`）：
    /// 1) 检查单轮原子闩锁 [`crate::conversation::CameraTurnLatch`]（同轮拦截返回 `Reply`，避免吞掉并行首路的识别结果）；
    /// 2) 没有能看图的模型时直接说明原因，不进入选源；
    /// 3) 当刻重算可用源集合 `A` 并运行纯函数 [`crate::conversation::resolve_camera_source`]，再检查 `allowed_devices`；
    /// 4) 原子消费 `CameraTurnLatch`（失败不恢复），执行所选源采集与识图（主机采集带 RAII `cancel` 取消守卫）；
    /// 5) 仅用户显式点名且 `allow_record_sticky == true` 成功时写会话 `sticky`；不可用/询问/失败一律返回 `ToolOutcome::Speak`，绝不换源重试。
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_camera_look(
        &self,
        context: &crate::conversation::ToolContext,
        arguments: &str,
        forced_source: Option<crate::conversation::CameraSource>,
        allow_record_sticky: bool,
        device: Option<&crate::conversation::DeviceTools>,
        latch: &crate::conversation::CameraTurnLatch,
        sticky: &crate::conversation::SessionCameraSticky,
        permission: Option<Arc<std::sync::atomic::AtomicBool>>,
    ) -> crate::conversation::ToolOutcome {
        self.execute_camera_look_with_trace(
            context,
            arguments,
            forced_source,
            allow_record_sticky,
            device,
            latch,
            sticky,
            permission,
            None,
            false,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn execute_camera_look_with_trace(
        &self,
        context: &crate::conversation::ToolContext,
        arguments: &str,
        forced_source: Option<crate::conversation::CameraSource>,
        allow_record_sticky: bool,
        device: Option<&crate::conversation::DeviceTools>,
        latch: &crate::conversation::CameraTurnLatch,
        sticky: &crate::conversation::SessionCameraSticky,
        permission: Option<Arc<std::sync::atomic::AtomicBool>>,
        turn_trace: Option<crate::conversation::TurnTrace>,
        simulated: bool,
        consent: Option<&crate::SimulatedCameraConsentConsumer>,
    ) -> crate::conversation::ToolOutcome {
        use crate::conversation::{
            CameraRouteDecision, CameraSource, CameraSourceRequest, ToolOutcome,
            camera_source_switch_blocked_message, resolve_camera_source,
        };
        use crate::host_camera::{HostCameraError, HostCameraKind};

        // 同轮已被 CameraTurnLatch 占满时返回 Reply 而非 Speak：
        // 避免同批并行两路看图时，被拦下的第 2 路 Speak 直接 break 吞掉第 1 路成功的识别结果。
        if latch.is_claimed() {
            return ToolOutcome::Reply(camera_source_switch_blocked_message(
                latch.claimed_source(),
            ));
        }

        let parsed_args: Value = if arguments.trim().is_empty() {
            json!({})
        } else {
            match serde_json::from_str(arguments) {
                Ok(v) => v,
                Err(_) => {
                    return ToolOutcome::Speak(
                        "看图参数格式有误，请再说一次想看什么内容。".to_owned(),
                    );
                }
            }
        };
        let request = match forced_source {
            Some(src) => CameraSourceRequest::Explicit(src),
            None => {
                match CameraSourceRequest::parse(parsed_args.get("source").and_then(Value::as_str))
                {
                    Ok(req) => req,
                    Err(msg) => return ToolOutcome::Speak(msg),
                }
            }
        };
        let raw_question = parsed_args
            .get("question")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let question: String = if raw_question.is_empty() {
            "看看画面里有什么".to_owned()
        } else {
            raw_question.chars().take(MAX_QUESTION_CHARS).collect()
        };

        // 先看有没有能看图的模型：没有就直接说原因，不问用哪个摄像头，也绝不开镜头。
        if let Some(reason) = self.vision_unavailable_reason().await {
            return ToolOutcome::Speak(reason);
        }

        let xiaozhi_tool_original = device
            .and_then(|dev| dev.original("device__self_camera_take_photo"))
            .map(str::to_owned);
        let has_xiaozhi_camera = xiaozhi_tool_original.is_some();
        let policy_provider = self.capture.policy.clone();
        let source_provider = self.capture.source.clone();
        let device_id_owned = context.device_id.clone();
        let Ok((policy, availability)) = tokio::task::spawn_blocking(move || {
            let policy = (policy_provider)();
            let availability = Self::compute_availability_sync(
                source_provider.as_ref(),
                &device_id_owned,
                has_xiaozhi_camera,
                &policy,
            );
            (policy, availability)
        })
        .await
        else {
            return ToolOutcome::Speak("检查摄像头状态失败，请稍后再试。".to_owned());
        };

        let decision =
            resolve_camera_source(request, &availability, sticky.get(), &policy.route_policy());
        let (source, record_sticky, fallback_notice) = match decision {
            CameraRouteDecision::Speak { message, .. } => return ToolOutcome::Speak(message),
            CameraRouteDecision::Capture {
                source,
                record_sticky,
                fallback_notice,
            } => (
                source,
                record_sticky && allow_record_sticky,
                fallback_notice,
            ),
        };

        if let Some(kind) = HostCameraKind::from_camera_source(source)
            && !policy.allows_device(&context.device_id)
        {
            return ToolOutcome::Speak(format!(
                "当前这台小智设备没有调用{}的权限，请在电脑 MOSS 的摄像头页面“更多选项”里勾选这台设备。",
                kind.label_zh()
            ));
        }

        if permission
            .as_ref()
            .is_some_and(|flag| !flag.load(std::sync::atomic::Ordering::Acquire))
        {
            return ToolOutcome::Speak("当前设备授权已撤销，无法拍照看图。".to_owned());
        }

        // 原子一次性认领本轮拍照额度：失败绝不恢复，阻断同轮并发多拍或失败换源重试。
        // 竞争落败的一路返回 Reply，避免覆盖同轮并发胜出一路的成功结果。
        if let Err(prev) = latch.try_claim(source) {
            return ToolOutcome::Reply(camera_source_switch_blocked_message(prev));
        }

        match source {
            CameraSource::Xiaozhi => {
                let (Some(dev), Some(original_name)) = (device, xiaozhi_tool_original.as_deref())
                else {
                    return ToolOutcome::Speak(
                        "小智自带摄像头当前不可用：当前会话未启用设备端拍照工具。".to_owned(),
                    );
                };
                if simulated && original_name != "self.camera.take_photo" {
                    return ToolOutcome::Reply(
                        crate::sim_guard::SIMULATED_CAMERA_DENIED_REASON.to_owned(),
                    );
                }
                let args_str = json!({ "question": question }).to_string();
                let outcome = dev.call(original_name, &args_str, simulated).await;
                let raw = match outcome {
                    ToolOutcome::Reply(s) | ToolOutcome::Speak(s) => s,
                    ToolOutcome::PlayMusic { .. } => {
                        return ToolOutcome::Speak("小智自带摄像头返回了异常结果。".to_owned());
                    }
                };
                if simulated && raw == crate::sim_guard::SIMULATED_CAMERA_DENIED_REASON {
                    return ToolOutcome::Reply(raw);
                }
                match classify_xiaozhi_camera_result(&raw) {
                    Ok(answer) => {
                        if record_sticky {
                            sticky.set(CameraSource::Xiaozhi);
                        }
                        if let Some(notice) = fallback_notice {
                            ToolOutcome::Reply(format!("{notice}。{answer}"))
                        } else {
                            ToolOutcome::Reply(answer)
                        }
                    }
                    Err(reason) => ToolOutcome::Speak(format_xiaozhi_failure_speech(&reason)),
                }
            }
            CameraSource::Lan | CameraSource::Usb => {
                let kind = HostCameraKind::from_camera_source(source)
                    .expect("Lan/Usb always map to HostCameraKind");
                if kind == HostCameraKind::Usb && policy.usb_device_id.trim().is_empty() {
                    return ToolOutcome::Speak(HostCameraError::NotConfigured.to_spoken_zh(kind));
                }
                if simulated && !consent.is_some_and(|consume| consume()) {
                    return ToolOutcome::Reply(
                        crate::sim_guard::SIMULATED_CAMERA_DENIED_REASON.to_owned(),
                    );
                }
                let capture_timeout = kind.capture_timeout();
                let capture_began = Instant::now();
                struct CancelOnDrop {
                    flag: Arc<std::sync::atomic::AtomicBool>,
                    armed: bool,
                }
                impl Drop for CancelOnDrop {
                    fn drop(&mut self) {
                        if self.armed {
                            self.flag.store(true, std::sync::atomic::Ordering::Release);
                        }
                    }
                }
                let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let mut cancel_guard = CancelOnDrop {
                    flag: cancel.clone(),
                    armed: true,
                };
                let capture_res = match tokio::time::timeout(
                    capture_timeout,
                    self.capture
                        .source
                        .capture(kind, &policy, capture_timeout, cancel.clone()),
                )
                .await
                {
                    Ok(res) => {
                        cancel_guard.armed = false;
                        res
                    }
                    Err(_) => {
                        cancel.store(true, std::sync::atomic::Ordering::Release);
                        cancel_guard.armed = false;
                        Err(HostCameraError::Timeout)
                    }
                };
                let mut frame = match capture_res {
                    Ok(frame) => frame,
                    Err(err) => {
                        self.emit_host_vision_trace(
                            context,
                            turn_trace.as_ref(),
                            kind,
                            HostVisionTraceMetrics {
                                capture_ms: capture_began.elapsed().as_millis() as u64,
                                ..HostVisionTraceMetrics::default()
                            },
                            None,
                            Some(err.code()),
                        );
                        return ToolOutcome::Speak(err.to_spoken_zh(kind));
                    }
                };
                if frame.capture_ms == 0 {
                    frame.capture_ms = capture_began.elapsed().as_millis() as u64;
                }
                match self
                    .explain_host_frame_inner(
                        context, kind, &question, frame, permission, turn_trace, !simulated,
                    )
                    .await
                {
                    Ok(explained) => {
                        if record_sticky {
                            sticky.set(source);
                        }
                        if let Some(notice) = fallback_notice {
                            ToolOutcome::Reply(format!(
                                "{notice}。{}看到的画面：{}",
                                kind.label_zh(),
                                explained.text
                            ))
                        } else {
                            ToolOutcome::Reply(explained.text)
                        }
                    }
                    Err(err) => ToolOutcome::Speak(err.to_spoken_zh(kind)),
                }
            }
        }
    }
}

fn classify_xiaozhi_camera_result(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("小智自带摄像头没有返回识别结果".to_owned());
    }
    if trimmed == "设备已断开"
        || trimmed == "设备没有返回结果"
        || trimmed.starts_with("设备工具出错：")
        || trimmed.starts_with("设备工具执行失败：")
        || trimmed.starts_with("照片已传到 MOSS，")
    {
        return Err(trimmed.to_owned());
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed)
        && val.get("success").and_then(Value::as_bool) == Some(false)
    {
        let reason = val
            .pointer("/error/message")
            .or_else(|| val.get("message"))
            .or_else(|| val.get("result"))
            .and_then(Value::as_str)
            .unwrap_or("拍照或识图失败");
        return Err(reason.to_owned());
    }
    Ok(trimmed.to_owned())
}

fn format_xiaozhi_failure_speech(reason: &str) -> String {
    let clean = reason.trim();
    if clean.starts_with("照片已传到 MOSS，") {
        format!("小智自带摄像头：{clean}")
    } else if clean.contains("小智自带摄像头") {
        clean.to_owned()
    } else {
        format!("小智自带摄像头拍照失败：{clean}")
    }
}

#[cfg(test)]
fn decode_jpeg_data_url(url: &str) -> Vec<u8> {
    let encoded = url
        .strip_prefix("data:image/jpeg;base64,")
        .expect("历史小图 data_url 必须以 data:image/jpeg;base64, 开头");
    assert_eq!(encoded.len() % 4, 0, "base64 长度必须为 4 的倍数");
    let val = |b: u8| -> u8 {
        match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            other => panic!("非法 base64 字节：{other}"),
        }
    };
    let mut out = Vec::with_capacity((encoded.len() / 4) * 3);
    let (chunks, remainder) = encoded.as_bytes().as_chunks::<4>();
    assert!(remainder.is_empty(), "base64 长度必须为 4 的倍数");
    for chunk in chunks {
        let a = val(chunk[0]);
        let b = val(chunk[1]);
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2]);
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3]);
                out.push((c << 6) | d);
            }
        } else {
            assert_eq!(chunk[3], b'=');
        }
    }
    out
}

#[cfg(test)]
fn make_textured_rgb_image(w: u32, h: u32) -> image::RgbImage {
    let mut img = image::RgbImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let bx = x / 4;
        let by = y / 4;
        let r = (((x * 255) / w.max(1)).wrapping_add((bx ^ by).wrapping_mul(19)) % 256) as u8;
        let g = (((y * 255) / h.max(1)).wrapping_add((bx.wrapping_mul(13)) % 97) % 256) as u8;
        let b = ((((x + y) * 127) / (w + h).max(1)).wrapping_add(((x % 8) * 23) ^ ((y % 8) * 17))
            % 256) as u8;
        *px = image::Rgb([r, g, b]);
    }
    img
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
        post_timeout(port, token, body, Duration::from_secs(5))
    }
    fn post_timeout(
        port: u16,
        token: Option<&str>,
        body: Vec<u8>,
        timeout: Duration,
    ) -> reqwest::blocking::Response {
        let client = reqwest::blocking::Client::builder()
            .timeout(timeout)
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
        // 模型调用要在撤销时仍在途：模型耗时留足 1 秒。满载并行时请求可能排几秒才进模型，
        // 等待最多 15 秒；客户端超时 20 秒，避免还在排队就被 5 秒超时掐掉。
        let (server, registry, factory) = start_server(1000);
        let port = server.http_port();
        let t = token();
        let body = multipart(&png(), "image/png", false);
        let worker = std::thread::spawn(move || {
            post_timeout(port, Some(&t), body, Duration::from_secs(20))
                .status()
                .as_u16()
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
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
    fn simulated_camera_ticket_binds_session_generation_question_and_waiter() {
        let tickets = SimulatedCameraExplainTickets::default();
        let grant = crate::debug_api::DebugAuthGrant { generation: 7 };
        let consent: crate::SimulatedCameraConsentConsumer = Arc::new(|| true);
        let issue = || {
            let request = SimulatedCameraRequest::new(&json!({"question":"看:这里"})).unwrap();
            let wire = tickets
                .issue("a", "s", 1, grant, Arc::downgrade(&request), &consent)
                .unwrap();
            (
                request,
                wire.strip_prefix(SIMULATED_CAMERA_PREFIX)
                    .unwrap()
                    .to_owned(),
            )
        };
        let (_first, tag) = issue();
        assert!(tickets.redeem("b", "s", &tag, 7).is_none());
        assert!(tickets.redeem("a", "other", &tag, 7).is_none());
        assert!(tickets.redeem("a", "s", &tag, 8).is_none());
        assert!(tickets.redeem("a", "s", &format!("{tag}！"), 7).is_none());
        assert_eq!(tickets.redeem("a", "s", &tag, 7).unwrap().0, "看:这里");
        assert!(tickets.redeem("a", "s", &tag, 7).is_none());

        let (cancelled, second) = issue();
        assert_ne!(tag, second);
        drop(cancelled);
        assert!(tickets.redeem("a", "s", &second, 7).is_none());
        let (_live, third) = issue();
        tickets.0.lock().unwrap().get_mut("a").unwrap().expires = Instant::now();
        assert!(tickets.redeem("a", "s", &third, 7).is_none());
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
            expected_mime: &'static str,
            trusted: bool,
        }
        impl VisionProvider for ProbingFlagProvider {
            fn explain<'a>(
                &'a self,
                _question: &'a str,
                mime: &'a str,
                data: &'a [u8],
            ) -> BoxFuture<'a, Result<String, VisionFailure>> {
                Box::pin(async move {
                    assert_eq!(mime, self.expected_mime);
                    assert!(!data.is_empty());
                    self.calls.fetch_add(1, Ordering::SeqCst);
                    self.flag.store(true, Ordering::Release);
                    Ok(self.reply.into())
                })
            }
            fn explain_with_meta<'a>(
                &'a self,
                question: &'a str,
                mime: &'a str,
                data: &'a [u8],
            ) -> BoxFuture<'a, Result<VisionReply, VisionFailure>> {
                Box::pin(async move {
                    Ok(VisionReply {
                        text: self.explain(question, mime, data).await?,
                        usage: None,
                        trusted_for_capability_probe: self.trusted,
                    })
                })
            }
        }
        struct LazyKeepFactory {
            vision_provider: Arc<dyn VisionProvider>,
            probe_provider: Option<Arc<dyn VisionProvider>>,
            keep_allowed: Arc<AtomicBool>,
            probe_checks: AtomicUsize,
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
                self.probe_checks.fetch_add(1, Ordering::SeqCst);
                if self.keep_allowed.load(Ordering::Acquire) {
                    None
                } else {
                    self.probe_provider.clone()
                }
            }
        }

        // Case A：冷启动对话模型首次看图——explain 成功后才把探针标志置 true，首张照片必须立刻留进上下文；
        // 送模型前已统一预处理为干净 JPEG
        let flag_a = Arc::new(AtomicBool::new(false));
        let calls_a = Arc::new(AtomicUsize::new(0));
        let registry_a = Arc::new(TestRegistry::new());
        let good_a = token();
        let factory_a = Arc::new(LazyKeepFactory {
            vision_provider: Arc::new(ProbingFlagProvider {
                flag: flag_a.clone(),
                calls: calls_a.clone(),
                reply: "冷启动首图描述",
                trusted: true,
                expected_mime: "image/jpeg",
            }),
            probe_provider: None,
            probe_checks: AtomicUsize::new(0),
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
                trusted: true,
                expected_mime: "image/png",
            })),
            probe_checks: AtomicUsize::new(0),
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

        // 混合错误仍可返回可见回答，但绝不调度后台探针或借用已缓存的 Supports 留图。
        for already_supported in [false, true] {
            let factory = Arc::new(LazyKeepFactory {
                vision_provider: Arc::new(ProbingFlagProvider {
                    trusted: false,
                    flag: Arc::new(AtomicBool::new(false)),
                    calls: Arc::new(AtomicUsize::new(0)),
                    reply: "混合响应的正文",
                    expected_mime: "image/jpeg",
                }),
                probe_provider: None,
                keep_allowed: Arc::new(AtomicBool::new(already_supported)),
                probe_checks: AtomicUsize::new(0),
            });
            let server = VoiceServer::start(
                ServerConfig {
                    bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                    ws_port: 0,
                    http_port: 0,
                    vision: Some(factory.clone()),
                    ..ServerConfig::default()
                },
                Arc::new(TestRegistry::new()),
            )
            .unwrap();
            let res = post(
                server.http_port(),
                Some(&token()),
                multipart(&png(), "image/png", false),
            );
            assert_eq!(res.status().as_u16(), 200);
            assert_eq!(factory.probe_checks.load(Ordering::SeqCst), 0);
            assert!(server.shared.vision_photos.take(DEVICE).is_none());
            server.stop();
        }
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

    struct StaticHostCamera {
        captures: AtomicUsize,
        avail: crate::host_camera::HostCameraAvailability,
        frame_bytes: Vec<u8>,
        fail_with: Option<crate::host_camera::HostCameraError>,
    }

    impl crate::host_camera::HostCameraSource for StaticHostCamera {
        fn availability(
            &self,
            _: &crate::host_camera::VoiceCamerasPolicy,
        ) -> crate::host_camera::HostCameraAvailability {
            self.avail.clone()
        }

        fn capture<'a>(
            &'a self,
            kind: crate::host_camera::HostCameraKind,
            _: &'a crate::host_camera::VoiceCamerasPolicy,
            _: Duration,
            _: Arc<AtomicBool>,
        ) -> BoxFuture<
            'a,
            Result<crate::host_camera::HostCameraFrame, crate::host_camera::HostCameraError>,
        > {
            self.captures.fetch_add(1, Ordering::SeqCst);
            let bytes = self.frame_bytes.clone();
            let fail = self.fail_with.clone();
            Box::pin(async move {
                if let Some(err) = fail {
                    return Err(err);
                }
                Ok(crate::host_camera::HostCameraFrame {
                    kind,
                    mime: "image/jpeg".into(),
                    bytes,
                    width: 8,
                    height: 8,
                    capture_ms: 12,
                })
            })
        }
    }

    struct KeepHistoryFactory {
        ready: AtomicBool,
        keep: AtomicBool,
        provider: Arc<FakeProvider>,
    }

    impl VisionFactory for KeepHistoryFactory {
        fn ready(&self) -> bool {
            self.ready.load(Ordering::Acquire)
        }
        fn open(&self) -> Option<VisionSession> {
            self.ready().then(|| VisionSession {
                provider: self.provider.clone(),
                generation: 7,
            })
        }
        fn still_current(&self, generation: u64) -> bool {
            self.ready() && generation == 7
        }
        fn keep_in_history(&self) -> bool {
            self.ready() && self.keep.load(Ordering::Acquire)
        }
    }

    fn count_saved_trace_files(root: &std::path::Path) -> usize {
        let mut count = 0;
        let Ok(days) = std::fs::read_dir(root) else {
            return 0;
        };
        for day in days.flatten() {
            let files_dir = day.path().join("voice-files");
            if let Ok(entries) = std::fs::read_dir(files_dir) {
                count += entries.flatten().count();
            }
        }
        count
    }

    fn enable_process_trace(runtime: &std::path::Path) {
        laser_runtime::settings_store::update(
            &laser_runtime::settings_store::settings_path(runtime),
            |map| {
                map.insert(
                    laser_runtime::process_trace::SETTING_KEY.into(),
                    Value::Bool(true),
                );
                Ok(())
            },
        )
        .unwrap();
    }

    fn read_timeline_text(trace_root: &std::path::Path) -> String {
        let mut out = String::new();
        let Ok(days) = std::fs::read_dir(trace_root) else {
            return out;
        };
        for day in days.flatten() {
            let p = day
                .path()
                .join(laser_runtime::process_trace::TIMELINE_JSONL);
            if let Ok(text) = std::fs::read_to_string(p) {
                out.push_str(&text);
            }
        }
        out
    }

    #[test]
    fn host_look_pure_memory_zero_disk_and_preview_slot_while_xiaozhi_keeps_save_file() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let temp_host = tempfile::tempdir().unwrap();
        enable_process_trace(temp_host.path());
        let host_trace = laser_runtime::ProcessTrace::new(temp_host.path());

        let provider = Arc::new(FakeProvider {
            calls: AtomicUsize::new(0),
            wait: Duration::ZERO,
        });
        let factory = Arc::new(KeepHistoryFactory {
            ready: AtomicBool::new(true),
            keep: AtomicBool::new(true),
            provider: provider.clone(),
        });
        let cam = Arc::new(StaticHostCamera {
            captures: AtomicUsize::new(0),
            avail: crate::host_camera::HostCameraAvailability {
                lan_available: true,
                lan_reason: None,
                usb_available: true,
                usb_reason: None,
            },
            frame_bytes: jpeg(),
            fail_with: None,
        });
        let policy = crate::host_camera::VoiceCamerasPolicy {
            tool_disabled: false,
            lan_enabled: true,
            usb_enabled: true,
            usb_device_id: "usb-secret-hw-id-999".into(),
            usb_device_name: "工坊外置 USB 摄像头".into(),
            default_source: crate::conversation::CameraDefaultSource::Usb,
            auto_fallback_unavailable: false,
            priority_order: Vec::new(),
            allowed_devices: vec![DEVICE.into()],
        };
        let quotas = Arc::new(VisionQuotas::default());
        let photos = Arc::new(VisionPhotos::default());
        let preview = Arc::new(CameraPreviewStore::default());
        let host_look = HostLook::new(
            crate::host_camera::CameraCapture::new(cam.clone(), Arc::new(move || policy.clone())),
            Some(factory.clone()),
            quotas,
            photos.clone(),
            preview.clone(),
            Some(host_trace.clone()),
        );

        let ctx = crate::conversation::ToolContext {
            device_id: DEVICE.into(),
            session_id: "sess-host-1".into(),
            requested_at: std::time::Instant::now(),
        };
        let latch = crate::conversation::CameraTurnLatch::new();
        let sticky = crate::conversation::SessionCameraSticky::new();
        let outcome = runtime.block_on(host_look.execute_camera_look(
            &ctx,
            r#"{"source":"usb","question":"这是什么？"}"#,
            None,
            true,
            None,
            &latch,
            &sticky,
            Some(Arc::new(AtomicBool::new(true))),
        ));
        assert_eq!(
            outcome,
            crate::conversation::ToolOutcome::Reply("这是一张测试图片。".into())
        );
        assert_eq!(sticky.get(), Some(crate::conversation::CameraSource::Usb));
        assert_eq!(cam.captures.load(Ordering::SeqCst), 1);

        // 1) 主机摄像头严禁落盘任何照片文件，且 ProcessTrace 含脱敏元数据但绝不含 USB 硬件 ID
        let host_dir = host_trace.dir();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut timeline_all = read_timeline_text(&host_dir);
        while !timeline_all.contains("\"source\":\"usb\"") && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            timeline_all = read_timeline_text(&host_dir);
        }
        assert!(
            timeline_all.contains("\"source\":\"usb\""),
            "{timeline_all}"
        );
        assert!(timeline_all.contains("\"bytes\":"), "{timeline_all}");
        assert!(timeline_all.contains("\"capture_ms\":"), "{timeline_all}");
        assert!(
            !timeline_all.contains("usb-secret-hw-id-999"),
            "ProcessTrace 严禁记录 USB 硬件 ID：{timeline_all}"
        );
        assert_eq!(
            count_saved_trace_files(&host_dir),
            0,
            "主机摄像头照片必须全程纯内存，绝不得调 trace.save_file 落盘"
        );

        // 2) VisionPhotos 绑定 session_id：同会话可见，跨会话隔离
        assert!(
            photos
                .peek_message_for_session(DEVICE, "sess-host-2")
                .is_none()
        );
        let saved_photo = photos
            .take_for_session(DEVICE, "sess-host-1")
            .expect("同会话应取到 keep_in_history 照片");
        assert_eq!(saved_photo.vision_auth_generation, 7);

        // 3) camera_preview 展示槽更新且撤权/清空即销毁
        let snap = preview.host_snapshot(crate::host_camera::HostCameraKind::Usb, None);
        let frame = snap.frame.expect("应有主机 USB 展示帧");
        assert_eq!(frame.source, "voice_usb");
        assert!(
            preview
                .host_snapshot(crate::host_camera::HostCameraKind::Usb, Some(frame.seq))
                .unchanged
        );
        preview.clear_device(DEVICE);
        assert!(
            preview
                .host_snapshot(crate::host_camera::HostCameraKind::Usb, None)
                .frame
                .is_none(),
            "撤销触发设备应一并清空关联主机预览帧"
        );

        // 4) 核实选项 B：小智 /mcp/vision/explain 成功时仍保留 trace.save_file("voice", "camera-photo", ...)
        let temp_xz = tempfile::tempdir().unwrap();
        enable_process_trace(temp_xz.path());
        let xz_trace = laser_runtime::ProcessTrace::new(temp_xz.path());
        let registry = Arc::new(TestRegistry::new());
        let mut conv = crate::Conversation::new(
            Arc::new(crate::RevokedAsr::new("unused")),
            Arc::new(crate::RevokedLlm::new("unused")),
            Arc::new(crate::RevokedTts::new("unused")),
            Arc::new(crate::NoTools),
            crate::ConversationSettings::default(),
        );
        conv.process_trace = Some(xz_trace.clone());
        let xz_server = VoiceServer::start(
            ServerConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                ws_port: 0,
                http_port: 0,
                mode: crate::ServerMode::Chat,
                conversation: Some(Arc::new(conv)),
                vision: Some(factory),
                ..ServerConfig::default()
            },
            registry,
        )
        .unwrap();
        let resp = post(
            xz_server.http_port(),
            Some(&token()),
            firmware_multipart(&jpeg()),
        );
        assert_eq!(resp.status().as_u16(), 200);
        let xz_dir = xz_trace.dir();
        let deadline = Instant::now() + Duration::from_secs(2);
        while count_saved_trace_files(&xz_dir) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            count_saved_trace_files(&xz_dir),
            1,
            "选项 B：必须保留小智 /mcp/vision/explain 成功时的 trace.save_file 落盘习惯"
        );
        xz_server.stop();
    }

    #[test]
    fn host_look_enforces_vision_ready_allowed_devices_and_selected_usb_id_before_opening_lens() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let cam = Arc::new(StaticHostCamera {
            captures: AtomicUsize::new(0),
            avail: crate::host_camera::HostCameraAvailability {
                lan_available: true,
                lan_reason: None,
                usb_available: true,
                usb_reason: None,
            },
            frame_bytes: jpeg(),
            fail_with: None,
        });
        let factory = Arc::new(KeepHistoryFactory {
            ready: AtomicBool::new(false),
            keep: AtomicBool::new(false),
            provider: Arc::new(FakeProvider {
                calls: AtomicUsize::new(0),
                wait: Duration::ZERO,
            }),
        });
        let policy_slot = Arc::new(Mutex::new(crate::host_camera::VoiceCamerasPolicy {
            lan_enabled: true,
            usb_enabled: true,
            usb_device_id: "usb-ext-1".into(),
            default_source: crate::conversation::CameraDefaultSource::Ask,
            allowed_devices: vec!["dev-allowed".into()],
            ..crate::host_camera::VoiceCamerasPolicy::default()
        }));
        let policy_read = policy_slot.clone();
        let host_look = HostLook::new(
            crate::host_camera::CameraCapture::new(
                cam.clone(),
                Arc::new(move || policy_read.lock().unwrap().clone()),
            ),
            Some(factory.clone()),
            Arc::new(VisionQuotas::default()),
            Arc::new(VisionPhotos::default()),
            Arc::new(CameraPreviewStore::default()),
            None,
        );

        // 1) 没有能看图的模型（ready == false）：说明原因，绝不开镜头
        let ctx_ok = crate::conversation::ToolContext {
            device_id: "dev-allowed".into(),
            session_id: "s1".into(),
            requested_at: std::time::Instant::now(),
        };
        let latch = crate::conversation::CameraTurnLatch::new();
        let sticky = crate::conversation::SessionCameraSticky::new();
        let out = runtime.block_on(host_look.execute_camera_look(
            &ctx_ok,
            r#"{"source":"usb","question":"看看"}"#,
            None,
            true,
            None,
            &latch,
            &sticky,
            None,
        ));
        assert!(
            matches!(out, crate::conversation::ToolOutcome::Speak(ref s) if s.contains("还没有可用的看图模型")),
            "要说出看不了的原因：{out:?}"
        );
        assert_eq!(
            cam.captures.load(Ordering::SeqCst),
            0,
            "视觉未就绪绝不得触发采集"
        );

        // 2) 有模型但设备不在 allowed_devices 白名单：直接 Speak 拒绝，0 采集
        factory.ready.store(true, Ordering::Release);
        let ctx_denied = crate::conversation::ToolContext {
            device_id: "dev-stranger".into(),
            session_id: "s2".into(),
            requested_at: std::time::Instant::now(),
        };
        let out = runtime.block_on(host_look.execute_camera_look(
            &ctx_denied,
            r#"{"source":"usb","question":"看看"}"#,
            None,
            true,
            None,
            &crate::conversation::CameraTurnLatch::new(),
            &sticky,
            None,
        ));
        assert!(
            matches!(out, crate::conversation::ToolOutcome::Speak(ref s) if s.contains("未被允许"))
        );
        assert_eq!(cam.captures.load(Ordering::SeqCst), 0);

        // 3) usb_device_id 为空（未显式选定外置 USB 摄像头）：即使驱动报可用也硬拒绝，绝不回退内置摄像头
        policy_slot.lock().unwrap().usb_device_id.clear();
        let out = runtime.block_on(host_look.execute_camera_look(
            &ctx_ok,
            r#"{"source":"usb","question":"看看"}"#,
            None,
            true,
            None,
            &crate::conversation::CameraTurnLatch::new(),
            &sticky,
            None,
        ));
        assert!(
            matches!(out, crate::conversation::ToolOutcome::Speak(ref s) if s.contains("外置 USB 摄像头") && s.contains("不会调用电脑内置摄像头"))
        );
        assert_eq!(cam.captures.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn host_look_capture_cancel_flag_flips_on_future_drop() {
        struct HangingHostCamera {
            last_cancel: Mutex<Option<Arc<AtomicBool>>>,
            started: Arc<tokio::sync::Notify>,
        }
        impl crate::host_camera::HostCameraSource for HangingHostCamera {
            fn availability(
                &self,
                _: &crate::host_camera::VoiceCamerasPolicy,
            ) -> crate::host_camera::HostCameraAvailability {
                crate::host_camera::HostCameraAvailability {
                    lan_available: true,
                    lan_reason: None,
                    usb_available: true,
                    usb_reason: None,
                }
            }
            fn capture<'a>(
                &'a self,
                _: crate::host_camera::HostCameraKind,
                _: &'a crate::host_camera::VoiceCamerasPolicy,
                _: Duration,
                cancel: Arc<AtomicBool>,
            ) -> BoxFuture<
                'a,
                Result<crate::host_camera::HostCameraFrame, crate::host_camera::HostCameraError>,
            > {
                *self.last_cancel.lock().unwrap() = Some(cancel);
                self.started.notify_one();
                Box::pin(std::future::pending())
            }
        }

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let started = Arc::new(tokio::sync::Notify::new());
        let hanging = Arc::new(HangingHostCamera {
            last_cancel: Mutex::new(None),
            started: started.clone(),
        });
        let factory = Arc::new(KeepHistoryFactory {
            ready: AtomicBool::new(true),
            keep: AtomicBool::new(false),
            provider: Arc::new(FakeProvider {
                calls: AtomicUsize::new(0),
                wait: Duration::ZERO,
            }),
        });
        let policy = crate::host_camera::VoiceCamerasPolicy {
            usb_enabled: true,
            usb_device_id: "usb-ext-hang".into(),
            ..crate::host_camera::VoiceCamerasPolicy::default()
        };
        let host_look = Arc::new(HostLook::new(
            crate::host_camera::CameraCapture::new(
                hanging.clone(),
                Arc::new(move || policy.clone()),
            ),
            Some(factory),
            Arc::new(VisionQuotas::default()),
            Arc::new(VisionPhotos::default()),
            Arc::new(CameraPreviewStore::default()),
            None,
        ));

        runtime.block_on(async {
            let hl = host_look.clone();
            let task = tokio::spawn(async move {
                let ctx = crate::conversation::ToolContext {
                    device_id: DEVICE.into(),
                    session_id: "s-cancel".into(),
                    requested_at: std::time::Instant::now(),
                };
                let latch = crate::conversation::CameraTurnLatch::new();
                let sticky = crate::conversation::SessionCameraSticky::new();
                hl.execute_camera_look(
                    &ctx,
                    r#"{"source":"usb","question":"看看"}"#,
                    None,
                    true,
                    None,
                    &latch,
                    &sticky,
                    None,
                )
                .await
            });
            started.notified().await;
            let cancel_flag = hanging.last_cancel.lock().unwrap().clone().unwrap();
            assert!(!cancel_flag.load(Ordering::Acquire));
            task.abort();
            let _ = task.await;
            assert!(
                cancel_flag.load(Ordering::Acquire),
                "采集 future 被中止/丢弃时必须经 RAII 守卫立即置位 cancel"
            );
        });
    }

    #[test]
    fn vision_trace_records_usage_bytes_model_dims_and_vision_ms_for_xiaozhi_and_host_look() {
        struct UsageRecordingProvider {
            recorded: Mutex<Vec<(String, Vec<u8>)>>,
            usage: Option<VisionUsage>,
            fail: Option<VisionFailure>,
        }
        impl VisionProvider for UsageRecordingProvider {
            fn explain<'a>(
                &'a self,
                _: &'a str,
                _: &'a str,
                _: &'a [u8],
            ) -> BoxFuture<'a, Result<String, VisionFailure>> {
                Box::pin(async {
                    unreachable!("run_guarded_vision_inference must call explain_with_meta")
                })
            }
            fn explain_with_meta<'a>(
                &'a self,
                _: &'a str,
                mime: &'a str,
                image: &'a [u8],
            ) -> BoxFuture<'a, Result<VisionReply, VisionFailure>> {
                self.recorded
                    .lock()
                    .unwrap()
                    .push((mime.to_owned(), image.to_vec()));
                let usage = self.usage;
                let fail = self.fail;
                Box::pin(async move {
                    if let Some(err) = fail {
                        return Err(err);
                    }
                    Ok(VisionReply {
                        trusted_for_capability_probe: true,
                        text: "台面有一块椴木板。".into(),
                        usage,
                    })
                })
            }
        }
        struct DynamicFactory {
            provider: Arc<dyn VisionProvider>,
        }
        impl VisionFactory for DynamicFactory {
            fn ready(&self) -> bool {
                true
            }
            fn open(&self) -> Option<VisionSession> {
                Some(VisionSession {
                    provider: self.provider.clone(),
                    generation: 3,
                })
            }
            fn still_current(&self, generation: u64) -> bool {
                generation == 3
            }
        }

        fn make_2000x1000_rgba_png() -> Vec<u8> {
            let mut img = image::RgbaImage::new(2000, 1000);
            for (x, _, px) in img.enumerate_pixels_mut() {
                *px = if x < 1000 {
                    image::Rgba([0, 0, 0, 0])
                } else {
                    image::Rgba([24, 144, 255, 255])
                };
            }
            let mut out = Cursor::new(Vec::new());
            DynamicImage::ImageRgba8(img)
                .write_to(&mut out, ImageFormat::Png)
                .unwrap();
            out.into_inner()
        }

        fn read_first_saved_trace_file(root: &std::path::Path) -> (String, Vec<u8>) {
            for day in std::fs::read_dir(root).unwrap().flatten() {
                let files_dir = day.path().join("voice-files");
                if let Ok(entries) = std::fs::read_dir(files_dir)
                    && let Some(entry) = entries.flatten().next()
                {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let bytes = std::fs::read(entry.path()).unwrap();
                    return (name, bytes);
                }
            }
            panic!("expected a saved trace file under {}", root.display());
        }

        fn wait_for_vision_event(trace_dir: &std::path::Path) -> Value {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                let text = read_timeline_text(trace_dir);
                for line in text.lines() {
                    if let Ok(val) = serde_json::from_str::<Value>(line)
                        && val["kind"] == "vision"
                    {
                        return val;
                    }
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            panic!(
                "timed out waiting for vision event in {}",
                trace_dir.display()
            );
        }

        let orig_png = make_2000x1000_rgba_png();
        let expected_usage = VisionUsage {
            prompt_tokens: Some(312),
            completion_tokens: Some(48),
            total_tokens: Some(360),
        };

        // 1) 小智 /mcp/vision/explain：送模型为 1568×784 JPEG，过程记录含全量字节/尺寸/耗时/token，
        // save_file 与桌面 preview 均原样保留原始 PNG 字节
        let xz_provider = Arc::new(UsageRecordingProvider {
            recorded: Mutex::new(Vec::new()),
            usage: Some(expected_usage),
            fail: None,
        });
        let temp_xz = tempfile::tempdir().unwrap();
        enable_process_trace(temp_xz.path());
        let xz_trace = laser_runtime::ProcessTrace::new(temp_xz.path());
        let mut conv = crate::Conversation::new(
            Arc::new(crate::RevokedAsr::new("unused")),
            Arc::new(crate::RevokedLlm::new("unused")),
            Arc::new(crate::RevokedTts::new("unused")),
            Arc::new(crate::NoTools),
            crate::ConversationSettings::default(),
        );
        conv.process_trace = Some(xz_trace.clone());
        let xz_server = VoiceServer::start(
            ServerConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                ws_port: 0,
                http_port: 0,
                mode: crate::ServerMode::Chat,
                conversation: Some(Arc::new(conv)),
                vision: Some(Arc::new(DynamicFactory {
                    provider: xz_provider.clone(),
                })),
                ..ServerConfig::default()
            },
            Arc::new(TestRegistry::new()),
        )
        .unwrap();
        let resp = post(
            xz_server.http_port(),
            Some(&token()),
            multipart(&orig_png, "image/png", false),
        );
        assert_eq!(resp.status().as_u16(), 200);
        let xz_event = wait_for_vision_event(&xz_trace.dir());
        let xz_recorded = xz_provider.recorded.lock().unwrap();
        assert_eq!(xz_recorded.len(), 1);
        assert_eq!(xz_recorded[0].0, "image/jpeg");
        let sent_xz_img =
            image::load_from_memory_with_format(&xz_recorded[0].1, ImageFormat::Jpeg).unwrap();
        assert_eq!(sent_xz_img.width(), 1568);
        assert_eq!(sent_xz_img.height(), 784);
        assert!(xz_event["vision_ms"].is_u64(), "{xz_event}");
        assert_eq!(xz_event["orig_bytes"], orig_png.len());
        assert_eq!(xz_event["model_bytes"], xz_recorded[0].1.len());
        assert_eq!(xz_event["model_width"], 1568);
        assert_eq!(xz_event["model_height"], 784);
        assert_eq!(xz_event["prompt_tokens"], 312);
        assert_eq!(xz_event["completion_tokens"], 48);
        assert_eq!(xz_event["total_tokens"], 360);
        let xz_step = xz_event["step"].as_str().unwrap_or("");
        assert!(xz_step.contains("token 312→48"), "{xz_step}");
        assert!(xz_step.contains("ms"), "{xz_step}");
        assert_eq!(count_saved_trace_files(&xz_trace.dir()), 1);
        let (saved_name, saved_bytes) = read_first_saved_trace_file(&xz_trace.dir());
        assert!(saved_name.ends_with(".png"), "{saved_name}");
        assert_eq!(
            saved_bytes, orig_png,
            "小智成功路径 save_file 必须逐字节保留原图"
        );
        let preview_view = xz_server.camera_frame_view(DEVICE, None);
        assert_eq!(preview_view["frame"]["mime"], "image/png");
        assert_eq!(preview_view["frame"]["width"], 2000);
        assert_eq!(preview_view["frame"]["height"], 1000);
        assert_eq!(preview_view["frame"]["size_bytes"], orig_png.len());
        assert!(
            preview_view["frame"]["data_url"]
                .as_str()
                .unwrap_or("")
                .starts_with("data:image/png;base64,")
        );
        drop(xz_recorded);
        xz_server.stop();

        // 2) 主机摄像头 HostLook::explain_host_frame_with_trace：同样补齐字节/尺寸/token，且零 save_file
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let host_provider = Arc::new(UsageRecordingProvider {
            recorded: Mutex::new(Vec::new()),
            usage: Some(expected_usage),
            fail: None,
        });
        let temp_host = tempfile::tempdir().unwrap();
        enable_process_trace(temp_host.path());
        let host_trace = laser_runtime::ProcessTrace::new(temp_host.path());
        let preview = Arc::new(CameraPreviewStore::default());
        let cam = Arc::new(StaticHostCamera {
            captures: AtomicUsize::new(0),
            avail: crate::host_camera::HostCameraAvailability {
                lan_available: true,
                lan_reason: None,
                usb_available: true,
                usb_reason: None,
            },
            frame_bytes: orig_png.clone(),
            fail_with: None,
        });
        let host_look = HostLook::new(
            crate::host_camera::CameraCapture::new(
                cam,
                Arc::new(crate::host_camera::VoiceCamerasPolicy::default),
            ),
            Some(Arc::new(DynamicFactory {
                provider: host_provider.clone(),
            })),
            Arc::new(VisionQuotas::default()),
            Arc::new(VisionPhotos::default()),
            preview.clone(),
            Some(host_trace.clone()),
        );
        let ctx = crate::conversation::ToolContext {
            device_id: DEVICE.into(),
            session_id: "sess-host-usage".into(),
            requested_at: std::time::Instant::now(),
        };
        let frame = crate::host_camera::HostCameraFrame {
            kind: crate::host_camera::HostCameraKind::Usb,
            mime: "image/png".into(),
            bytes: orig_png.clone(),
            width: 2000,
            height: 1000,
            capture_ms: 18,
        };
        let explained = runtime
            .block_on(host_look.explain_host_frame_with_trace(
                &ctx,
                crate::host_camera::HostCameraKind::Usb,
                "这是什么？",
                frame,
                Some(Arc::new(AtomicBool::new(true))),
                None,
            ))
            .unwrap();
        assert_eq!(explained.width, 2000);
        assert_eq!(explained.height, 1000);
        assert_eq!(explained.bytes, orig_png.len());
        let host_event = wait_for_vision_event(&host_trace.dir());
        let host_recorded = host_provider.recorded.lock().unwrap();
        assert_eq!(host_recorded.len(), 1);
        assert_eq!(host_recorded[0].0, "image/jpeg");
        assert!(host_event["vision_ms"].is_u64(), "{host_event}");
        assert_eq!(host_event["orig_bytes"], orig_png.len());
        assert_eq!(host_event["model_bytes"], host_recorded[0].1.len());
        assert_eq!(host_event["model_width"], 1568);
        assert_eq!(host_event["model_height"], 784);
        assert_eq!(host_event["prompt_tokens"], 312);
        assert_eq!(host_event["completion_tokens"], 48);
        assert_eq!(host_event["total_tokens"], 360);
        let host_step = host_event["step"].as_str().unwrap_or("");
        assert!(host_step.contains("token 312→48"), "{host_step}");
        assert_eq!(
            count_saved_trace_files(&host_trace.dir()),
            0,
            "主机摄像头严禁调用 save_file 落盘"
        );
        let host_preview = preview
            .host_snapshot(crate::host_camera::HostCameraKind::Usb, None)
            .frame
            .expect("主机预览帧应存在");
        assert_eq!(host_preview.mime, "image/png");
        assert_eq!(host_preview.width, 2000);
        assert_eq!(host_preview.height, 1000);
        assert_eq!(host_preview.size_bytes, orig_png.len());
        assert!(host_preview.data_url.starts_with("data:image/png;base64,"));

        // 3) 小智失败路径：记录 vision_ms / orig_bytes / model_bytes，仍零落盘且不记问题原文
        let fail_provider = Arc::new(UsageRecordingProvider {
            recorded: Mutex::new(Vec::new()),
            usage: None,
            fail: Some(VisionFailure::Upstream),
        });
        let temp_fail = tempfile::tempdir().unwrap();
        enable_process_trace(temp_fail.path());
        let fail_trace = laser_runtime::ProcessTrace::new(temp_fail.path());
        let mut fail_conv = crate::Conversation::new(
            Arc::new(crate::RevokedAsr::new("unused")),
            Arc::new(crate::RevokedLlm::new("unused")),
            Arc::new(crate::RevokedTts::new("unused")),
            Arc::new(crate::NoTools),
            crate::ConversationSettings::default(),
        );
        fail_conv.process_trace = Some(fail_trace.clone());
        let fail_server = VoiceServer::start(
            ServerConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                ws_port: 0,
                http_port: 0,
                mode: crate::ServerMode::Chat,
                conversation: Some(Arc::new(fail_conv)),
                vision: Some(Arc::new(DynamicFactory {
                    provider: fail_provider.clone(),
                })),
                ..ServerConfig::default()
            },
            Arc::new(TestRegistry::new()),
        )
        .unwrap();
        let mut fail_body = Vec::new();
        part(
            &mut fail_body,
            "question",
            None,
            "私密失败问题绝不落盘".as_bytes(),
        );
        part(&mut fail_body, "image", Some("image/png"), &orig_png);
        fail_body.extend_from_slice(b"--boundary--\r\n");
        let fail_resp = post(fail_server.http_port(), Some(&token()), fail_body);
        assert_eq!(fail_resp.status().as_u16(), 502);
        let fail_event = wait_for_vision_event(&fail_trace.dir());
        assert!(fail_event["vision_ms"].is_u64(), "{fail_event}");
        assert_eq!(fail_event["orig_bytes"], orig_png.len());
        assert!(fail_event["model_bytes"].is_u64(), "{fail_event}");
        assert_eq!(fail_event["model_width"], 1568);
        assert_eq!(fail_event["model_height"], 784);
        assert!(fail_event.get("question").is_none());
        let fail_timeline = read_timeline_text(&fail_trace.dir());
        assert!(!fail_timeline.contains("私密失败问题绝不落盘"));
        assert_eq!(count_saved_trace_files(&fail_trace.dir()), 0);
        fail_server.stop();
    }

    #[test]
    fn keep_in_history_stores_768_thumbnail_while_model_gets_1568_and_preview_save_keep_original() {
        struct RecordingProvider {
            recorded: Mutex<Vec<(String, Vec<u8>)>>,
        }
        impl VisionProvider for RecordingProvider {
            fn explain<'a>(
                &'a self,
                _: &'a str,
                mime: &'a str,
                image: &'a [u8],
            ) -> BoxFuture<'a, Result<String, VisionFailure>> {
                self.recorded
                    .lock()
                    .unwrap()
                    .push((mime.to_owned(), image.to_vec()));
                Box::pin(async { Ok("工作台上有激光雕刻木牌。".into()) })
            }
        }
        struct ToggleKeepFactory {
            keep: Arc<AtomicBool>,
            provider: Arc<dyn VisionProvider>,
            probe_provider: Option<Arc<dyn VisionProvider>>,
        }
        impl VisionFactory for ToggleKeepFactory {
            fn ready(&self) -> bool {
                true
            }
            fn open(&self) -> Option<VisionSession> {
                Some(VisionSession {
                    provider: self.provider.clone(),
                    generation: 7,
                })
            }
            fn still_current(&self, generation: u64) -> bool {
                generation == 7
            }
            fn keep_in_history(&self) -> bool {
                self.keep.load(Ordering::Acquire)
            }
            fn dialog_history_probe(&self) -> Option<Arc<dyn VisionProvider>> {
                if self.keep.load(Ordering::Acquire) {
                    None
                } else {
                    self.probe_provider.clone()
                }
            }
        }
        struct ProbePassProvider {
            flag: Arc<AtomicBool>,
        }
        impl VisionProvider for ProbePassProvider {
            fn explain<'a>(
                &'a self,
                _: &'a str,
                mime: &'a str,
                data: &'a [u8],
            ) -> BoxFuture<'a, Result<String, VisionFailure>> {
                assert_eq!(mime, "image/png");
                assert!(!data.is_empty());
                self.flag.store(true, Ordering::Release);
                Box::pin(async { Ok("ok".into()) })
            }
        }

        fn read_first_saved_trace_file(root: &std::path::Path) -> (String, Vec<u8>) {
            for day in std::fs::read_dir(root).unwrap().flatten() {
                let files_dir = day.path().join("voice-files");
                if let Ok(entries) = std::fs::read_dir(files_dir)
                    && let Some(entry) = entries.flatten().next()
                {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let bytes = std::fs::read(entry.path()).unwrap();
                    return (name, bytes);
                }
            }
            panic!("expected a saved trace file under {}", root.display());
        }

        let mut orig_img = image::RgbImage::new(2000, 1000);
        for (x, y, px) in orig_img.enumerate_pixels_mut() {
            let tx = x / 16;
            let ty = y / 16;
            let border = x % 16 == 0 || y % 16 == 0;
            *px = if border {
                image::Rgb([240, 240, 240])
            } else {
                image::Rgb([
                    ((tx.wrapping_mul(37) ^ ty.wrapping_mul(17)) % 256) as u8,
                    ((tx.wrapping_mul(13).wrapping_add(ty.wrapping_mul(29))) % 256) as u8,
                    ((tx.wrapping_mul(53).wrapping_add(ty.wrapping_mul(7))) % 256) as u8,
                ])
            };
        }
        let mut png_buf = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(orig_img)
            .write_to(&mut png_buf, ImageFormat::Png)
            .unwrap();
        let orig_png = png_buf.into_inner();
        assert!(
            moss_voice_providers::vision::data_url("image/png", &orig_png).len()
                <= MAX_PHOTO_DATA_URL,
            "测试原图 PNG 应满足桌面预览 data_url 上限"
        );

        // 1) 小智 /mcp/vision/explain 开启 keep_in_history：
        // 送模型为 1568×784 JPEG，写入 VisionPhotos 为 768×384 JPEG 缩略图，
        // 桌面预览与 trace.save_file 仍完整保留 2000×1000 原 PNG 字节。
        let xz_provider = Arc::new(RecordingProvider {
            recorded: Mutex::new(Vec::new()),
        });
        let xz_keep = Arc::new(AtomicBool::new(true));
        let temp_xz = tempfile::tempdir().unwrap();
        enable_process_trace(temp_xz.path());
        let xz_trace = laser_runtime::ProcessTrace::new(temp_xz.path());
        let mut conv = crate::Conversation::new(
            Arc::new(crate::RevokedAsr::new("unused")),
            Arc::new(crate::RevokedLlm::new("unused")),
            Arc::new(crate::RevokedTts::new("unused")),
            Arc::new(crate::NoTools),
            crate::ConversationSettings::default(),
        );
        conv.process_trace = Some(xz_trace.clone());
        let xz_server = VoiceServer::start(
            ServerConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                ws_port: 0,
                http_port: 0,
                mode: crate::ServerMode::Chat,
                conversation: Some(Arc::new(conv)),
                vision: Some(Arc::new(ToggleKeepFactory {
                    keep: xz_keep.clone(),
                    provider: xz_provider.clone(),
                    probe_provider: None,
                })),
                ..ServerConfig::default()
            },
            Arc::new(TestRegistry::new()),
        )
        .unwrap();

        let resp = post(
            xz_server.http_port(),
            Some(&token()),
            multipart(&orig_png, "image/png", false),
        );
        assert_eq!(resp.status().as_u16(), 200);

        let sent_xz_bytes = {
            let recorded = xz_provider.recorded.lock().unwrap();
            assert_eq!(recorded.len(), 1);
            assert_eq!(recorded[0].0, "image/jpeg");
            recorded[0].1.clone()
        };
        let sent_xz_img =
            image::load_from_memory_with_format(&sent_xz_bytes, ImageFormat::Jpeg).unwrap();
        assert_eq!(
            (sent_xz_img.width(), sent_xz_img.height()),
            (1568, 784),
            "送视觉模型推理的图片长边必须保持 1568"
        );

        let kept_xz = xz_server
            .shared
            .vision_photos
            .take(DEVICE)
            .expect("keep_in_history 开启时应写入 VisionPhotos");
        assert_eq!(kept_xz.vision_auth_generation, 7);
        let kept_xz_bytes = decode_jpeg_data_url(&kept_xz.data_url);
        let kept_xz_img =
            image::load_from_memory_with_format(&kept_xz_bytes, ImageFormat::Jpeg).unwrap();
        assert_eq!(
            (kept_xz_img.width(), kept_xz_img.height()),
            (768, 384),
            "写入 VisionPhotos 的多轮历史图片长边必须缩至 768"
        );
        assert!(
            kept_xz_bytes.len() < sent_xz_bytes.len(),
            "历史小图体积（{} B）应明显小于送模型大图（{} B）",
            kept_xz_bytes.len(),
            sent_xz_bytes.len()
        );

        let preview_view = xz_server.camera_frame_view(DEVICE, None);
        assert_eq!(preview_view["frame"]["mime"], "image/png");
        assert_eq!(preview_view["frame"]["width"], 2000);
        assert_eq!(preview_view["frame"]["height"], 1000);
        assert_eq!(preview_view["frame"]["size_bytes"], orig_png.len());

        let deadline = Instant::now() + Duration::from_secs(2);
        while count_saved_trace_files(&xz_trace.dir()) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(count_saved_trace_files(&xz_trace.dir()), 1);
        let (saved_name, saved_bytes) = read_first_saved_trace_file(&xz_trace.dir());
        assert!(saved_name.ends_with(".png"), "{saved_name}");
        assert_eq!(
            saved_bytes, orig_png,
            "小智成功路径 save_file 必须继续逐字节保留原图"
        );

        // 2) 关闭 keep_in_history：不再把照片写入 VisionPhotos
        xz_keep.store(false, Ordering::Release);
        let resp_off = post(
            xz_server.http_port(),
            Some(&token()),
            multipart(&orig_png, "image/png", false),
        );
        assert_eq!(resp_off.status().as_u16(), 200);
        assert!(
            xz_server.shared.vision_photos.take(DEVICE).is_none(),
            "关闭 keep_in_history 时不得向 VisionPhotos 写入照片"
        );
        xz_server.stop();

        // 3) 后台 32×32 探针通过后补写入 VisionPhotos 的路径同样生成 768×384 历史小图
        let probe_flag = Arc::new(AtomicBool::new(false));
        let probe_vision_provider = Arc::new(RecordingProvider {
            recorded: Mutex::new(Vec::new()),
        });
        let probe_server = VoiceServer::start(
            ServerConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                ws_port: 0,
                http_port: 0,
                vision: Some(Arc::new(ToggleKeepFactory {
                    keep: probe_flag.clone(),
                    provider: probe_vision_provider,
                    probe_provider: Some(Arc::new(ProbePassProvider { flag: probe_flag })),
                })),
                ..ServerConfig::default()
            },
            Arc::new(TestRegistry::new()),
        )
        .unwrap();
        let resp_probe = post(
            probe_server.http_port(),
            Some(&token()),
            multipart(&orig_png, "image/png", false),
        );
        assert_eq!(resp_probe.status().as_u16(), 200);
        let deadline = Instant::now() + Duration::from_secs(2);
        let kept_probe = loop {
            if let Some(photo) = probe_server.shared.vision_photos.take(DEVICE) {
                break photo;
            }
            assert!(
                Instant::now() < deadline,
                "后台 32×32 探针通过后应异步写入 768 历史小图"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        let kept_probe_img = image::load_from_memory_with_format(
            &decode_jpeg_data_url(&kept_probe.data_url),
            ImageFormat::Jpeg,
        )
        .unwrap();
        assert_eq!(
            (kept_probe_img.width(), kept_probe_img.height()),
            (768, 384)
        );
        probe_server.stop();

        // 4) HostLook 主机摄像头开启 / 关闭 keep_in_history：
        // 开启时送模型 1568×784、VisionPhotos 存 768×384、主机预览留 2000×1000 原图且全程零落盘；
        // 关闭时不写入 VisionPhotos。
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let host_provider = Arc::new(RecordingProvider {
            recorded: Mutex::new(Vec::new()),
        });
        let host_keep = Arc::new(AtomicBool::new(true));
        let temp_host = tempfile::tempdir().unwrap();
        enable_process_trace(temp_host.path());
        let host_trace = laser_runtime::ProcessTrace::new(temp_host.path());
        let host_photos = Arc::new(VisionPhotos::default());
        let host_preview = Arc::new(CameraPreviewStore::default());
        let cam = Arc::new(StaticHostCamera {
            captures: AtomicUsize::new(0),
            avail: crate::host_camera::HostCameraAvailability {
                lan_available: true,
                lan_reason: None,
                usb_available: true,
                usb_reason: None,
            },
            frame_bytes: orig_png.clone(),
            fail_with: None,
        });
        let host_look = HostLook::new(
            crate::host_camera::CameraCapture::new(
                cam,
                Arc::new(crate::host_camera::VoiceCamerasPolicy::default),
            ),
            Some(Arc::new(ToggleKeepFactory {
                keep: host_keep.clone(),
                provider: host_provider.clone(),
                probe_provider: None,
            })),
            Arc::new(VisionQuotas::default()),
            host_photos.clone(),
            host_preview.clone(),
            Some(host_trace.clone()),
        );
        let ctx_on = crate::conversation::ToolContext {
            device_id: DEVICE.into(),
            session_id: "sess-thumb-host-on".into(),
            requested_at: std::time::Instant::now(),
        };
        let frame_on = crate::host_camera::HostCameraFrame {
            kind: crate::host_camera::HostCameraKind::Usb,
            mime: "image/png".into(),
            bytes: orig_png.clone(),
            width: 2000,
            height: 1000,
            capture_ms: 15,
        };
        runtime
            .block_on(host_look.explain_host_frame_with_trace(
                &ctx_on,
                crate::host_camera::HostCameraKind::Usb,
                "这是什么？",
                frame_on,
                Some(Arc::new(AtomicBool::new(true))),
                None,
            ))
            .unwrap();

        let sent_host_bytes = host_provider.recorded.lock().unwrap()[0].1.clone();
        let sent_host_img =
            image::load_from_memory_with_format(&sent_host_bytes, ImageFormat::Jpeg).unwrap();
        assert_eq!((sent_host_img.width(), sent_host_img.height()), (1568, 784));

        let kept_host = host_photos
            .take_for_session(DEVICE, "sess-thumb-host-on")
            .expect("HostLook 开启 keep_in_history 应写入同会话 VisionPhotos");
        assert_eq!(kept_host.vision_auth_generation, 7);
        let kept_host_bytes = decode_jpeg_data_url(&kept_host.data_url);
        let kept_host_img =
            image::load_from_memory_with_format(&kept_host_bytes, ImageFormat::Jpeg).unwrap();
        assert_eq!((kept_host_img.width(), kept_host_img.height()), (768, 384));
        assert!(kept_host_bytes.len() < sent_host_bytes.len());

        let preview_frame = host_preview
            .host_snapshot(crate::host_camera::HostCameraKind::Usb, None)
            .frame
            .expect("主机预览帧应保留 2000×1000 原图");
        assert_eq!(preview_frame.mime, "image/png");
        assert_eq!(preview_frame.width, 2000);
        assert_eq!(preview_frame.height, 1000);
        assert_eq!(preview_frame.size_bytes, orig_png.len());
        assert_eq!(
            count_saved_trace_files(&host_trace.dir()),
            0,
            "主机摄像头仍须全程纯内存零落盘"
        );

        host_keep.store(false, Ordering::Release);
        let ctx_off = crate::conversation::ToolContext {
            device_id: DEVICE.into(),
            session_id: "sess-thumb-host-off".into(),
            requested_at: std::time::Instant::now(),
        };
        let frame_off = crate::host_camera::HostCameraFrame {
            kind: crate::host_camera::HostCameraKind::Usb,
            mime: "image/png".into(),
            bytes: orig_png,
            width: 2000,
            height: 1000,
            capture_ms: 15,
        };
        runtime
            .block_on(host_look.explain_host_frame_with_trace(
                &ctx_off,
                crate::host_camera::HostCameraKind::Usb,
                "这是什么？",
                frame_off,
                Some(Arc::new(AtomicBool::new(true))),
                None,
            ))
            .unwrap();
        assert!(
            host_photos
                .take_for_session(DEVICE, "sess-thumb-host-off")
                .is_none(),
            "HostLook 关闭 keep_in_history 时不得写入 VisionPhotos"
        );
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

    #[test]
    fn prepare_model_image_downscales_4096x2048_rgba_png_onto_white_jpeg() {
        let mut img = image::RgbaImage::new(4096, 2048);
        for (x, _, px) in img.enumerate_pixels_mut() {
            *px = if x < 2048 {
                // 全透明黑色：若不做白底合成直接转 RGB 会变纯黑 [0, 0, 0]
                image::Rgba([0, 0, 0, 0])
            } else {
                image::Rgba([255, 0, 0, 255])
            };
        }
        let mut png_buf = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(img)
            .write_to(&mut png_buf, ImageFormat::Png)
            .unwrap();
        let png_bytes = png_buf.into_inner();

        let prepared = prepare_model_image(&png_bytes, "image/png").unwrap();
        assert_eq!(prepared.orig_width, 4096);
        assert_eq!(prepared.orig_height, 2048);
        assert_eq!(prepared.model.mime, "image/jpeg");
        assert_eq!(prepared.model.width, 1568);
        assert_eq!(prepared.model.height, 784);
        assert_eq!(
            image::guess_format(&prepared.model.bytes).unwrap(),
            ImageFormat::Jpeg
        );

        let decoded = image::load_from_memory_with_format(&prepared.model.bytes, ImageFormat::Jpeg)
            .unwrap()
            .into_rgb8();
        assert_eq!(decoded.dimensions(), (1568, 784));
        let transparent_region = decoded.get_pixel(200, 392).0;
        assert!(
            transparent_region[0] >= 250
                && transparent_region[1] >= 250
                && transparent_region[2] >= 250,
            "透明像素必须按白底合成，不能变黑：{transparent_region:?}"
        );
        let red_region = decoded.get_pixel(1368, 392).0;
        assert!(
            red_region[0] >= 230 && red_region[1] <= 30 && red_region[2] <= 30,
            "不透明红区应保持红色：{red_region:?}"
        );
    }

    #[test]
    fn prepare_model_image_keeps_640x480_jpeg_size_strips_exif_gps_and_applies_orientation() {
        fn inject_app1(raw_jpeg: &[u8], payload: &[u8]) -> Vec<u8> {
            assert!(raw_jpeg.starts_with(&[0xFF, 0xD8]));
            let seg_len = u16::try_from(payload.len() + 2).unwrap();
            let mut out = Vec::with_capacity(raw_jpeg.len() + payload.len() + 4);
            out.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xE1]);
            out.extend_from_slice(&seg_len.to_be_bytes());
            out.extend_from_slice(payload);
            out.extend_from_slice(&raw_jpeg[2..]);
            out
        }

        fn jpeg_has_app1_marker(bytes: &[u8]) -> bool {
            let mut i = 2;
            while i + 1 < bytes.len() {
                if bytes[i] != 0xFF {
                    break;
                }
                while i < bytes.len() && bytes[i] == 0xFF {
                    i += 1;
                }
                if i >= bytes.len() {
                    break;
                }
                let marker = bytes[i];
                i += 1;
                // SOS 或 EOI 之后进入熵编码区，不再有元数据头段
                if marker == 0xDA || marker == 0xD9 {
                    break;
                }
                if marker == 0xE1 {
                    return true;
                }
                if (0xD0..=0xD8).contains(&marker) || marker == 0x01 {
                    continue;
                }
                if i + 2 > bytes.len() {
                    break;
                }
                let len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
                if len < 2 || i + len > bytes.len() {
                    break;
                }
                i += len;
            }
            false
        }

        // Case 1: 640×480 小图 JPEG 含 APP1 EXIF/GPS 假字节 → 尺寸保持 640×480 不放大，且剥离 APP1/GPS
        let mut raw_small = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(640, 480)
            .write_to(&mut raw_small, ImageFormat::Jpeg)
            .unwrap();
        let gps_marker = b"GPS_SECRET_COORD_39N_116E";
        let mut fake_app1 = b"Exif\0\0".to_vec();
        fake_app1.extend_from_slice(gps_marker);
        let jpeg_with_gps = inject_app1(&raw_small.into_inner(), &fake_app1);
        assert!(jpeg_has_app1_marker(&jpeg_with_gps));
        assert!(
            jpeg_with_gps
                .windows(gps_marker.len())
                .any(|w| w == gps_marker)
        );

        let prepared = prepare_model_image(&jpeg_with_gps, "image/jpeg").unwrap();
        assert_eq!(prepared.orig_width, 640);
        assert_eq!(prepared.orig_height, 480);
        assert_eq!(prepared.model.mime, "image/jpeg");
        assert_eq!(prepared.model.width, 640);
        assert_eq!(prepared.model.height, 480);
        assert!(
            !jpeg_has_app1_marker(&prepared.model.bytes),
            "重编码后不得保留 APP1 EXIF 段"
        );
        assert!(
            !prepared
                .model
                .bytes
                .windows(gps_marker.len())
                .any(|w| w == gps_marker),
            "重编码后不得保留 GPS 敏感字节"
        );

        // Case 2: 含 EXIF Orientation=6 (Rotate90) 的 16×8 JPEG → 自动纠偏为 8×16 且剥离 APP1
        let mut raw_rect = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(16, 8)
            .write_to(&mut raw_rect, ImageFormat::Jpeg)
            .unwrap();
        let mut exif_rot90 = Vec::new();
        exif_rot90.extend_from_slice(b"Exif\0\0");
        exif_rot90.extend_from_slice(&[
            b'I', b'I', 42, 0, // Little-endian TIFF header
            8, 0, 0, 0, // IFD0 offset = 8
            1, 0, // 1 entry
            0x12, 0x01, // Tag 0x0112 (Orientation)
            3, 0, // Type SHORT
            1, 0, 0, 0, // Count 1
            6, 0, 0, 0, // Value 6 = Rotate90
            0, 0, 0, 0, // Next IFD = 0
        ]);
        let jpeg_rot90 = inject_app1(&raw_rect.into_inner(), &exif_rot90);
        let oriented = prepare_model_image(&jpeg_rot90, "image/jpeg").unwrap();
        assert_eq!(oriented.orig_width, 16);
        assert_eq!(oriented.orig_height, 8);
        assert_eq!(oriented.model.width, 8);
        assert_eq!(oriented.model.height, 16);
        assert!(!jpeg_has_app1_marker(&oriented.model.bytes));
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

    #[test]
    fn vision_photos_binds_session_id_and_blocks_cross_session_leak() {
        let photos = VisionPhotos::default();
        let make = |q: &str| Photo {
            question: q.into(),
            text: "木板".into(),
            data_url: "data:image/jpeg;base64,QQ==".into(),
            vision_auth_generation: 1,
        };
        photos.put_for_session("dev-1", Some("sess-old"), make("旧会话照片"));
        assert!(
            photos
                .peek_message_for_session("dev-1", "sess-old")
                .is_some()
        );
        assert!(
            photos
                .peek_message_for_session("dev-1", "sess-new")
                .is_none(),
            "新会话预热不得看到上一会话迟到照片"
        );
        assert!(
            photos.take_for_session("dev-1", "sess-new").is_none(),
            "新会话取照片必须拒绝并丢弃旧会话照片"
        );
        // 已被丢弃，不再残留
        assert!(photos.take("dev-1").is_none());

        // 同会话正常消费一次
        photos.put_for_session("dev-1", Some("sess-new"), make("新会话照片"));
        assert_eq!(
            photos
                .take_for_session("dev-1", "sess-new")
                .map(|p| p.question),
            Some("新会话照片".into())
        );

        // 旧会话断连 clear_session 不误删新会话刚写入的照片
        photos.put_for_session("dev-1", Some("sess-new"), make("保留照片"));
        photos.clear_session("dev-1", "sess-old");
        assert!(
            photos
                .peek_message_for_session("dev-1", "sess-new")
                .is_some()
        );
        photos.clear_session("dev-1", "sess-new");
        assert!(photos.take("dev-1").is_none());
    }

    #[test]
    fn build_history_photo_data_url_downscales_1568_model_and_preserves_small_without_bloat() {
        let encode_jpeg = |img: &image::RgbImage, quality: u8| -> Vec<u8> {
            let mut out = Vec::new();
            let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
            encoder.encode_image(img).unwrap();
            out
        };

        // 1) 1568×784 大图 model（JPEG 85）→ 缩至 768×384 JPEG 80，体积明显小于原 model
        let large_rgb = make_textured_rgb_image(1568, 784);
        let large_model_bytes = encode_jpeg(&large_rgb, MODEL_IMAGE_JPEG_QUALITY);
        let large_url = build_history_photo_data_url(&large_model_bytes)
            .expect("1568×784 model JPEG 必须产出历史小图 data_url");
        let large_thumb_bytes = decode_jpeg_data_url(&large_url);
        let large_thumb_img =
            image::load_from_memory_with_format(&large_thumb_bytes, ImageFormat::Jpeg).unwrap();
        assert_eq!(
            (large_thumb_img.width(), large_thumb_img.height()),
            (768, 384)
        );
        assert!(
            large_thumb_bytes.len() < large_model_bytes.len() / 2,
            "768×384 历史小图（{} B）应明显小于 1568×784 原 model（{} B）",
            large_thumb_bytes.len(),
            large_model_bytes.len()
        );

        // 2) 竖图 784×1568 model → 等比缩至 384×768
        let portrait_model_bytes = encode_jpeg(
            &make_textured_rgb_image(784, 1568),
            MODEL_IMAGE_JPEG_QUALITY,
        );
        let portrait_url = build_history_photo_data_url(&portrait_model_bytes)
            .expect("784×1568 竖图必须产出历史小图 data_url");
        let portrait_img = image::load_from_memory_with_format(
            &decode_jpeg_data_url(&portrait_url),
            ImageFormat::Jpeg,
        )
        .unwrap();
        assert_eq!((portrait_img.width(), portrait_img.height()), (384, 768));

        // 3) 640×480 小图（JPEG 85）→ 不放大保持 640×480，且 JPEG 80 重压更紧凑
        let small_rgb = make_textured_rgb_image(640, 480);
        let small_q85 = encode_jpeg(&small_rgb, MODEL_IMAGE_JPEG_QUALITY);
        let small_q85_url = build_history_photo_data_url(&small_q85)
            .expect("640×480 小图必须产出历史小图 data_url");
        let small_q85_thumb = decode_jpeg_data_url(&small_q85_url);
        let small_q85_img =
            image::load_from_memory_with_format(&small_q85_thumb, ImageFormat::Jpeg).unwrap();
        assert_eq!(
            (small_q85_img.width(), small_q85_img.height()),
            (640, 480),
            "长边已 ≤ 768 的小图绝不得放大"
        );
        assert!(
            small_q85_thumb.len() < small_q85.len(),
            "640×480 JPEG 85 经质量 80 重编码后应更小（{} vs {}）",
            small_q85_thumb.len(),
            small_q85.len()
        );

        // 4) 640×480 极低质量紧凑输入（JPEG 30）→ 重编码质量 80 反而更大时直接沿用原字节，零负优化膨胀
        let small_q30 = encode_jpeg(&small_rgb, 30);
        let small_q30_url = build_history_photo_data_url(&small_q30)
            .expect("640×480 紧凑小图必须产出历史小图 data_url");
        let small_q30_thumb = decode_jpeg_data_url(&small_q30_url);
        let small_q30_img =
            image::load_from_memory_with_format(&small_q30_thumb, ImageFormat::Jpeg).unwrap();
        assert_eq!((small_q30_img.width(), small_q30_img.height()), (640, 480));
        assert_eq!(
            small_q30_thumb, small_q30,
            "未缩放且重编码体积不更小时必须直接沿用原 model 字节，避免负优化膨胀"
        );

        // 5) 非法 / 空 / 非 JPEG / 超出 MODEL_IMAGE_MAX_EDGE 字节返回 None（跳过留图，不退回存大图）
        assert!(build_history_photo_data_url(&[]).is_none());
        assert!(build_history_photo_data_url(b"not-a-jpeg").is_none());
        let mut png_bytes = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(16, 16)
            .write_to(&mut png_bytes, ImageFormat::Png)
            .unwrap();
        assert!(build_history_photo_data_url(&png_bytes.into_inner()).is_none());
        let oversized_jpeg = encode_jpeg(&image::RgbImage::new(MODEL_IMAGE_MAX_EDGE + 1, 16), 80);
        assert!(build_history_photo_data_url(&oversized_jpeg).is_none());
    }
}
