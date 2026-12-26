//! 本机 AI 调试入口三大感知与记忆真实测试接口（位于第 4 层语音宿主 `moss-voice-host`）：
//! - `POST /debug/v1/camera/capture`：真实外置 USB / 局域网摄像头拍照、像素质量评估与可选识图；
//! - `POST /debug/v1/speaker/check`：声纹只读核验（内存重算或如实返回上次标定结果，绝不写库、绝不授权）；
//! - `POST /debug/v1/memory/check`：临时目录新库真实迁移/写入/检索/隔离/删除与可选真实提取，正式库纯只读。
//!
//! 全部复用 `ai_test.rs` 的 `DebugApiGate`、单飞互斥锁、激光/对话互斥、24 小时 100 次预扣配额、取消通道与脱敏工具。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use laser_runtime::provider_registry::{
    SlotBindingInspection, read_registry_snapshot, verify_provider_outbound_target,
};
use moss_ai_protocol::catalog::resolve_slot_effective_url;
use moss_ai_protocol::registry::ModelSlotKind;
use moss_local_camera::CameraPermission;
use moss_voice::settings::{VoiceCameraDefault, VoiceCameraSource};
use moss_voice_providers::ChatMessage;
use moss_voice_providers::openai::OpenAiLlm;
use moss_voice_providers::vision::{OpenAiVision, VisionFailure, VisionProvider};
use moss_voice_server::context::retrieve::fast_query;
use moss_voice_server::context::{
    AccessContext, Category, MemoryDraft, ScopeKey, ScopeKind, Source, SourceKind, TrustedScope,
    Verification,
};
use moss_voice_server::debug_api::DebugAuthGrant;
use moss_voice_server::person_context::{
    CALIBRATION_MIN_CLIPS, CALIBRATION_MIN_PEOPLE, CalibrationSample, PersonScope, SpeakerTemplate,
    calibrate,
};
use moss_voice_server::{LAN_CAPTURE_TIMEOUT, ToolContext, USB_CAPTURE_TIMEOUT};
use serde::Deserialize;
use serde_json::{Value, json};

use super::ai_test::{
    CancelOnDrop, DebugApiReject, HostAiTestState, VerifiedDebugBytes,
    scrub_and_truncate_debug_text, slot_may_bill_and_reserve, token_fingerprint_hex,
    url_is_loopback,
};
use super::*;

/// 桌面主窗口「允许 AI 看下一张照片」一次性许可有效期（5 分钟）。
pub(super) const CAMERA_VIEW_GRANT_TTL_SECS: u64 = 300;
const MAX_CAMERA_QUESTION_CHARS: usize = 200;
const DEFAULT_CAMERA_DESCRIBE_QUESTION: &str = "请简洁描述画面里的主要物体、文字和光线情况。";

// ---------- 画面质量阈值常量与依据 ----------
//
// 1. `MIN_VALID_EDGE = 16`：至少 16×16 像素，过滤异常截断或占位小图。
// 2. `MIN_MEAN_LUMA = 12.0` 与 `DARK_PIXEL_LEVEL = 16`（BT.601 标称黑电平 16/255，约 6.3% 亮度）：
//    镜头盖遮挡、传感器暗电流或全黑无光环境的 8-bit 灰度均值通常 < 10；正常暗室内可见画面均值一般在 20 以上。
//    当平均亮度 < 12.0，或平均亮度 < 18.0 且 >= 95% 像素处于黑电平 <= 16 时，判为近乎全黑（`too_dark`）。
// 3. `MIN_LUMA_STDDEV = 3.0` 与 `MIN_LAPLACIAN_FOR_LOW_STDDEV = 1.5`：
//    真实场景即使对准浅色墙面也存在光照梯度与传感噪声，灰度标准差通常 >= 8；纯色帧、全白过曝（均值 > 243 且方差极低）
//    或紧贴遮挡的标准差通常 < 2.0 且 4-邻域拉普拉斯方差（Pech-Pacheco et al., 2000）接近 0。
//    当标准差 < 3.0，或标准差 < 5.0 且拉普拉斯方差 < 1.5 时，判为近乎纯色/无纹理（`uniform_or_blank`）。
// 4. `LOW_SHARPNESS_WARNING_LAPLACIAN = 15.0`：有明暗对比但边缘梯度偏低时给出非阻断对焦提示，不误杀正常柔焦画面。
const MIN_VALID_EDGE: u32 = 16;
const MIN_MEAN_LUMA: f64 = 12.0;
const LOW_LUMA_WITH_DARK_RATIO: f64 = 18.0;
const DARK_PIXEL_LEVEL: u8 = 16;
const MAX_DARK_RATIO_WITH_LOW_LUMA: f64 = 0.95;
const MIN_LUMA_STDDEV: f64 = 3.0;
const LOW_STDDEV_WITH_FLAT_LAPLACIAN: f64 = 5.0;
const MIN_LAPLACIAN_FOR_LOW_STDDEV: f64 = 1.5;
const OVEREXPOSED_MEAN_LUMA: f64 = 243.0;
const LOW_SHARPNESS_WARNING_LAPLACIAN: f64 = 15.0;

/// 长期记忆 `extract: true` 使用的固定测试输入（明确标注为测试输入，不触碰任何真实用户对话）。
pub(super) const MEMORY_EXTRACT_TEST_USER_UTTERANCE: &str = "【测试输入】请记住我的两个长期习惯：我平时雕刻最常用三毫米椴木胶合板，而且以后回答尽量简短先说结论。";
const MEMORY_EXTRACT_TEST_ASSISTANT_REPLY: &str = "好的，我已记下这段测试输入里的两条长期习惯。";

/// 跨平台独占临时目录守卫（零新增生产依赖：`getrandom` 随机后缀 + `create_dir` 原子创建 + Unix `0700` + `Drop` 必清理）。
struct IsolatedTempDir {
    path: PathBuf,
}

impl IsolatedTempDir {
    fn create(prefix: &str) -> Result<Self, String> {
        let base = std::env::temp_dir();
        for _ in 0..16 {
            let mut rnd = [0u8; 8];
            getrandom::fill(&mut rnd).map_err(|e| format!("生成临时目录随机名失败：{e}"))?;
            let suffix = u64::from_le_bytes(rnd);
            let candidate = base.join(format!("{prefix}{}-{suffix:016x}", std::process::id()));
            match std::fs::create_dir(&candidate) {
                Ok(()) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = std::fs::set_permissions(
                            &candidate,
                            std::fs::Permissions::from_mode(0o700),
                        );
                    }
                    return Ok(Self { path: candidate });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(format!("创建临时目录失败：{err}")),
            }
        }
        Err("多次尝试仍无法创建唯一临时目录".into())
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }

    fn close(self) -> std::io::Result<()> {
        let path = self.path.clone();
        std::mem::forget(self);
        if path.exists() {
            std::fs::remove_dir_all(&path)
        } else {
            Ok(())
        }
    }
}

impl Drop for IsolatedTempDir {
    fn drop(&mut self) {
        if self.path.exists() {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// 桌面主窗口「允许 AI 看下一张照片」签发的内存态一次性许可。
/// 绑定当前调试令牌代次与指纹：关开关、24 小时到期、重开开关、重启或满 5 分钟均自动作废；使用一次立即消耗且失败不退。
#[derive(Debug, Clone)]
pub(super) struct CameraViewGrant {
    pub(super) generation: u64,
    pub(super) token_sha256: String,
    pub(super) granted_at: u64,
    pub(super) expires_at: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DebugCameraCaptureRequest {
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    include_image: bool,
    #[serde(default)]
    describe: bool,
    #[serde(default)]
    question: Option<String>,
    #[serde(default)]
    accept_cost: bool,
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct DebugSpeakerCheckRequest {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DebugMemoryCheckRequest {
    #[serde(default)]
    extract: bool,
    #[serde(default)]
    accept_cost: bool,
}

#[derive(Debug, Clone)]
struct FrameQualityReport {
    ok: bool,
    status: &'static str,
    mean_luma: f64,
    luma_stddev: f64,
    dark_pixel_ratio: f64,
    sharpness_laplacian_var: f64,
    reason: Option<String>,
    warning: Option<String>,
}

impl FrameQualityReport {
    fn to_json(&self) -> Value {
        json!({
            "ok": self.ok,
            "status": self.status,
            "mean_luma": round2(self.mean_luma),
            "luma_stddev": round2(self.luma_stddev),
            "dark_pixel_ratio": round4(self.dark_pixel_ratio),
            "sharpness_laplacian_var": round2(self.sharpness_laplacian_var),
            "reason": self.reason,
            "warning": self.warning,
            "thresholds": {
                "min_mean_luma": MIN_MEAN_LUMA,
                "low_luma_with_dark_ratio": LOW_LUMA_WITH_DARK_RATIO,
                "dark_pixel_level": DARK_PIXEL_LEVEL,
                "max_dark_ratio_with_low_luma": MAX_DARK_RATIO_WITH_LOW_LUMA,
                "min_luma_stddev": MIN_LUMA_STDDEV,
                "low_stddev_with_flat_laplacian": LOW_STDDEV_WITH_FLAT_LAPLACIAN,
                "min_laplacian_for_low_stddev": MIN_LAPLACIAN_FOR_LOW_STDDEV,
                "low_sharpness_warning_laplacian": LOW_SHARPNESS_WARNING_LAPLACIAN,
            },
        })
    }
}

fn round2(v: f64) -> f64 {
    if v.is_finite() {
        (v * 100.0).round() / 100.0
    } else {
        0.0
    }
}

fn round4(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10_000.0).round() / 10_000.0
    } else {
        0.0
    }
}

/// 从真实 JPEG 字节解码像素并计算平均亮度、亮度标准差、暗像素占比与 4-邻域拉普拉斯方差清晰度。
fn analyze_captured_jpeg(jpeg_bytes: &[u8]) -> FrameQualityReport {
    let img = match image::load_from_memory_with_format(jpeg_bytes, image::ImageFormat::Jpeg) {
        Ok(decoded) => decoded,
        Err(_) => {
            return FrameQualityReport {
                ok: false,
                status: "invalid_jpeg",
                mean_luma: 0.0,
                luma_stddev: 0.0,
                dark_pixel_ratio: 1.0,
                sharpness_laplacian_var: 0.0,
                reason: Some("摄像头返回的数据无法解码为有效 JPEG 画面".into()),
                warning: None,
            };
        }
    };
    let gray = img.to_luma8();
    let (w, h) = gray.dimensions();
    if w < MIN_VALID_EDGE || h < MIN_VALID_EDGE {
        return FrameQualityReport {
            ok: false,
            status: "image_too_small",
            mean_luma: 0.0,
            luma_stddev: 0.0,
            dark_pixel_ratio: 0.0,
            sharpness_laplacian_var: 0.0,
            reason: Some(format!(
                "摄像头返回分辨率过小（{w}×{h}），低于最小有效尺寸 {MIN_VALID_EDGE}×{MIN_VALID_EDGE}"
            )),
            warning: None,
        };
    }

    let raw = gray.as_raw();
    let total_pixels = raw.len() as f64;
    let mut sum_y = 0.0_f64;
    let mut sum_y2 = 0.0_f64;
    let mut dark_count = 0u64;
    for &p in raw {
        let y = f64::from(p);
        sum_y += y;
        sum_y2 += y * y;
        if p <= DARK_PIXEL_LEVEL {
            dark_count += 1;
        }
    }
    let mean_luma = sum_y / total_pixels;
    let variance_y = (sum_y2 / total_pixels - mean_luma * mean_luma).max(0.0);
    let luma_stddev = variance_y.sqrt();
    let dark_pixel_ratio = (dark_count as f64) / total_pixels;

    // 4-邻域离散拉普拉斯算子方差（边缘清晰度指标，纯色画面恒为 0）
    let width = w as usize;
    let height = h as usize;
    let mut lap_sum = 0.0_f64;
    let mut lap_sum2 = 0.0_f64;
    let mut lap_n = 0u64;
    for y in 1..(height - 1) {
        let row = y * width;
        let up = (y - 1) * width;
        let down = (y + 1) * width;
        for x in 1..(width - 1) {
            let center = i32::from(raw[row + x]);
            let lap = i32::from(raw[up + x])
                + i32::from(raw[down + x])
                + i32::from(raw[row + x - 1])
                + i32::from(raw[row + x + 1])
                - 4 * center;
            let lf = f64::from(lap);
            lap_sum += lf;
            lap_sum2 += lf * lf;
            lap_n += 1;
        }
    }
    let sharpness_laplacian_var = if lap_n > 0 {
        let n = lap_n as f64;
        let mean_lap = lap_sum / n;
        (lap_sum2 / n - mean_lap * mean_lap).max(0.0)
    } else {
        0.0
    };

    if mean_luma < MIN_MEAN_LUMA
        || (mean_luma < LOW_LUMA_WITH_DARK_RATIO
            && dark_pixel_ratio >= MAX_DARK_RATIO_WITH_LOW_LUMA)
    {
        return FrameQualityReport {
            ok: false,
            status: "too_dark",
            mean_luma,
            luma_stddev,
            dark_pixel_ratio,
            sharpness_laplacian_var,
            reason: Some(format!(
                "画面近乎全黑（平均亮度 {:.1}/255，暗像素占比 {:.1}%），可能镜头被遮挡、镜头盖未打开或环境无光",
                mean_luma,
                dark_pixel_ratio * 100.0
            )),
            warning: None,
        };
    }

    if luma_stddev < MIN_LUMA_STDDEV
        || (luma_stddev < LOW_STDDEV_WITH_FLAT_LAPLACIAN
            && sharpness_laplacian_var < MIN_LAPLACIAN_FOR_LOW_STDDEV)
    {
        let reason = if mean_luma >= OVEREXPOSED_MEAN_LUMA {
            format!(
                "画面近乎纯白过曝或无内容（平均亮度 {:.1}/255，亮度标准差 {:.2}，清晰度 {:.2}），可能曝光异常或被强光/白纸遮挡",
                mean_luma, luma_stddev, sharpness_laplacian_var
            )
        } else {
            format!(
                "画面近乎纯色或无纹理（平均亮度 {:.1}/255，亮度标准差 {:.2}，清晰度 {:.2}），可能镜头被遮挡或视频流异常",
                mean_luma, luma_stddev, sharpness_laplacian_var
            )
        };
        return FrameQualityReport {
            ok: false,
            status: "uniform_or_blank",
            mean_luma,
            luma_stddev,
            dark_pixel_ratio,
            sharpness_laplacian_var,
            reason: Some(reason),
            warning: None,
        };
    }

    let warning = (sharpness_laplacian_var < LOW_SHARPNESS_WARNING_LAPLACIAN).then(|| {
        format!(
            "画面边缘清晰度偏低（拉普拉斯方差 {:.1} < {:.1}），可能未对焦或镜头有轻微污渍",
            sharpness_laplacian_var, LOW_SHARPNESS_WARNING_LAPLACIAN
        )
    });

    FrameQualityReport {
        ok: true,
        status: "ok",
        mean_luma,
        luma_stddev,
        dark_pixel_ratio,
        sharpness_laplacian_var,
        reason: None,
        warning,
    }
}

/// 将 `tokio::sync::watch::Receiver<bool>` 同步到阻塞硬件抓拍使用的 `AtomicBool`。
struct WatchToAtomicCancelGuard {
    done: Arc<AtomicBool>,
    flag: Arc<AtomicBool>,
}

impl WatchToAtomicCancelGuard {
    fn spawn(cancel_rx: tokio::sync::watch::Receiver<bool>) -> Self {
        let already = *cancel_rx.borrow();
        let flag = Arc::new(AtomicBool::new(already));
        let done = Arc::new(AtomicBool::new(already));
        if !already {
            let flag_bg = flag.clone();
            let done_bg = done.clone();
            let _ = std::thread::Builder::new()
                .name("moss-debug-cam-cancel".into())
                .spawn(move || {
                    while !done_bg.load(Ordering::Acquire) {
                        if *cancel_rx.borrow() || cancel_rx.has_changed().is_err() {
                            flag_bg.store(true, Ordering::Release);
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                });
        }
        Self { done, flag }
    }

    fn flag(&self) -> Arc<AtomicBool> {
        self.flag.clone()
    }
}

impl Drop for WatchToAtomicCancelGuard {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
    }
}

#[derive(Debug, Clone)]
struct UsbCameraProbeState {
    enabled: bool,
    bound: bool,
    device_id: String,
    permission: CameraPermission,
    connected_external: bool,
    builtin_blocked: bool,
    ready: bool,
    code: Option<&'static str>,
    http_status: u16,
    reason: Option<String>,
    next_step: Option<String>,
}

#[derive(Debug, Clone)]
struct LanCameraProbeState {
    enabled: bool,
    configured: bool,
    ready: bool,
    code: Option<&'static str>,
    http_status: u16,
    reason: Option<String>,
    next_step: Option<String>,
}

#[derive(Debug, Clone)]
enum ResolvedVisionPlan {
    Local {
        model: String,
    },
    Remote {
        source_kind: &'static str,
        url: String,
        model: String,
        key: Option<String>,
        may_bill: &'static str,
        reserve: u32,
    },
}

// ---------- Axum 路由入口 ----------

pub(super) async fn post_camera_capture(
    State(state): State<HostAiTestState>,
    verified: VerifiedDebugBytes,
) -> Response {
    let builtin = match state.upgrade() {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let auth = verified.auth;
    let body = verified.bytes;
    let req: DebugCameraCaptureRequest = if body.is_empty() {
        DebugCameraCaptureRequest {
            source: None,
            include_image: false,
            describe: false,
            question: None,
            accept_cost: false,
        }
    } else {
        match serde_json::from_slice(&body) {
            Ok(parsed) => parsed,
            Err(err) => {
                return DebugApiReject::new(
                    400,
                    "invalid_request",
                    format!("请求体 JSON 不合法或包含未知字段：{err}"),
                    "请仅传入 {source?, include_image?, describe?, question?, accept_cost?}。",
                    false,
                )
                .into_response();
            }
        }
    };

    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let _cancel_on_drop = CancelOnDrop(cancel_tx.clone());

    match tokio::task::spawn_blocking(move || {
        builtin.execute_debug_camera_capture(auth, req, cancel_tx, cancel_rx)
    })
    .await
    {
        Ok(Ok(value)) => (StatusCode::OK, Json(value)).into_response(),
        Ok(Err(reject)) => reject.into_response(),
        Err(_) => DebugApiReject::new(
            500,
            "camera_capture_aborted",
            "摄像头测试任务异常中断",
            "请重试。",
            true,
        )
        .into_response(),
    }
}

pub(super) async fn post_speaker_check(
    State(state): State<HostAiTestState>,
    verified: VerifiedDebugBytes,
) -> Response {
    let builtin = match state.upgrade() {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let auth = verified.auth;
    let body = verified.bytes;
    if !body.is_empty()
        && let Err(err) = serde_json::from_slice::<DebugSpeakerCheckRequest>(&body)
    {
        return DebugApiReject::new(
            400,
            "invalid_request",
            format!("声纹只读检查不接受额外参数：{err}"),
            "请传入空对象 {}；声纹登记、录测试音、标定与删除只能在桌面主窗口操作。",
            false,
        )
        .into_response();
    }

    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let _cancel_on_drop = CancelOnDrop(cancel_tx.clone());

    match tokio::task::spawn_blocking(move || {
        builtin.execute_debug_speaker_check(auth, cancel_tx, cancel_rx)
    })
    .await
    {
        Ok(Ok(value)) => (StatusCode::OK, Json(value)).into_response(),
        Ok(Err(reject)) => reject.into_response(),
        Err(_) => DebugApiReject::new(
            500,
            "speaker_check_aborted",
            "声纹只读检查任务异常中断",
            "请重试。",
            true,
        )
        .into_response(),
    }
}

pub(super) async fn post_memory_check(
    State(state): State<HostAiTestState>,
    verified: VerifiedDebugBytes,
) -> Response {
    let builtin = match state.upgrade() {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let auth = verified.auth;
    let body = verified.bytes;
    let req: DebugMemoryCheckRequest = if body.is_empty() {
        DebugMemoryCheckRequest {
            extract: false,
            accept_cost: false,
        }
    } else {
        match serde_json::from_slice(&body) {
            Ok(parsed) => parsed,
            Err(err) => {
                return DebugApiReject::new(
                    400,
                    "invalid_request",
                    format!("请求体 JSON 不合法或包含未知字段：{err}"),
                    "请仅传入 {extract?, accept_cost?}。",
                    false,
                )
                .into_response();
            }
        }
    };

    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let _cancel_on_drop = CancelOnDrop(cancel_tx.clone());

    match tokio::task::spawn_blocking(move || {
        builtin.execute_debug_memory_check(auth, req, cancel_tx, cancel_rx)
    })
    .await
    {
        Ok(Ok(value)) => (StatusCode::OK, Json(value)).into_response(),
        Ok(Err(reject)) => reject.into_response(),
        Err(_) => DebugApiReject::new(
            500,
            "memory_check_aborted",
            "长期记忆测试任务异常中断",
            "请重试。",
            true,
        )
        .into_response(),
    }
}

// ---------- 一次性看图许可（仅桌面主窗口签发，绑定当前调试令牌代次） ----------

impl BuiltinVoice {
    fn active_debug_token_identity(&self) -> Option<(u64, String, u64)> {
        if self.debug_gate.check_expiry() {
            return None;
        }
        let snap = self.debug_gate.snapshot();
        if !snap.enabled || snap.generation == 0 {
            return None;
        }
        let token = snap.token.as_deref().filter(|t| !t.is_empty())?;
        let now = unix_now_secs();
        if snap.expires_at <= now {
            return None;
        }
        Some((
            snap.generation,
            token_fingerprint_hex(token),
            snap.expires_at,
        ))
    }

    /// 清除内存中的「允许 AI 看下一张照片」一次性许可（关开关、24h 到期或重开开关时调用）。
    pub(super) fn clear_debug_camera_view_grant(&self) {
        if let Ok(mut slot) = self.debug_camera_view_grant.lock() {
            *slot = None;
        }
    }

    /// 仅供桌面主窗口 Tauri 命令 `voice_debug_camera_view_grant` 调用：
    /// 签发一次性 5 分钟有效内存许可，绑定当前调试令牌代次，允许下一次本机 AI 摄像头请求返回图片或送识图模型。
    pub fn grant_debug_camera_view(&self) -> Result<Value, CenterError> {
        let Some(active) = self.sync_debug_inject_expiry() else {
            return Err(CenterError::new(
                "debug_inject_disabled",
                403,
                "请先开启「允许本机 AI 调试注入」开关，再授权 AI 查看下一张照片",
            ));
        };
        let Some((generation, fp, gate_expires_at)) = self.active_debug_token_identity() else {
            return Err(CenterError::new(
                "debug_inject_disabled",
                403,
                "本机 AI 调试开关未就绪，无法签发照片查看许可",
            ));
        };
        let now = unix_now_secs();
        let expires_at = now
            .saturating_add(CAMERA_VIEW_GRANT_TTL_SECS)
            .min(active.expires_at)
            .min(gate_expires_at);
        if expires_at <= now {
            return Err(CenterError::new(
                "debug_inject_disabled",
                403,
                "本机 AI 调试令牌即将到期，请先重新开启调试开关",
            ));
        }
        let grant = CameraViewGrant {
            generation,
            token_sha256: fp,
            granted_at: now,
            expires_at,
        };
        if let Ok(mut slot) = self.debug_camera_view_grant.lock() {
            *slot = Some(grant);
        }
        Ok(self.status())
    }

    /// 检查内存中的看图许可是否仍有效且匹配当前活跃令牌（以及可选的请求令牌代次）；失效则顺手清空。
    fn peek_valid_debug_camera_view_grant(
        &self,
        expected_auth: Option<DebugAuthGrant>,
    ) -> Option<CameraViewGrant> {
        let Some((active_gen, fp, _)) = self.active_debug_token_identity() else {
            self.clear_debug_camera_view_grant();
            return None;
        };
        if expected_auth.is_some_and(|a| a.generation != active_gen) {
            return None;
        }
        let now = unix_now_secs();
        let mut slot = self.debug_camera_view_grant.lock().ok()?;
        if let Some(grant) = slot.as_ref() {
            if grant.generation == active_gen && grant.token_sha256 == fp && grant.expires_at > now
            {
                return Some(grant.clone());
            }
            *slot = None;
        }
        None
    }

    /// 只读查看当前一次性看图许可状态（过期或令牌变更时顺手清理）。
    pub(super) fn debug_camera_view_grant_status(&self) -> Value {
        match self.peek_valid_debug_camera_view_grant(None) {
            Some(grant) => json!({
                "granted": true,
                "granted_at": grant.granted_at,
                "expires_at": grant.expires_at,
                "ttl_secs": CAMERA_VIEW_GRANT_TTL_SECS,
            }),
            None => json!({
                "granted": false,
                "granted_at": Value::Null,
                "expires_at": Value::Null,
                "ttl_secs": CAMERA_VIEW_GRANT_TTL_SECS,
            }),
        }
    }

    /// 原子消费一次性看图许可：仅在存在未过期且匹配 `auth` 代次与当前调试令牌的许可时放行并立即清空；失败不退还。
    fn consume_debug_camera_view_grant(&self, auth: DebugAuthGrant) -> Result<(), DebugApiReject> {
        self.verify_debug_auth_grant(auth)?;
        let Some((active_gen, fp, _)) = self.active_debug_token_identity() else {
            self.clear_debug_camera_view_grant();
            return Err(DebugApiReject::new(
                403,
                "debug_disabled",
                "本机 AI 调试开关已关闭或令牌已过期，照片查看许可已作废",
                "请在 MOSS 桌面端「AI 中心 › AI 测试与验收」重新开启调试开关并点击「允许 AI 看下一张照片」。",
                false,
            ));
        };
        if active_gen != auth.generation {
            return Err(DebugApiReject::new(
                401,
                "unauthorized",
                "当前请求使用的旧调试令牌已失效，照片查看许可已作废",
                "请使用最新调试令牌并在桌面重新授权后再试。",
                false,
            ));
        }
        let now = unix_now_secs();
        let taken = self
            .debug_camera_view_grant
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        match taken {
            Some(grant)
                if grant.generation == auth.generation
                    && grant.token_sha256 == fp
                    && grant.expires_at > now =>
            {
                Ok(())
            }
            _ => Err(DebugApiReject::new(
                403,
                "camera_view_consent_required",
                "尚未获得查看照片许可，或 5 分钟许可已过期 / 已被前一次请求消耗，已拒绝拍照与识图",
                "请用户在 MOSS 桌面端「AI 中心 › AI 测试与验收」点击「允许 AI 看下一张照片」（5 分钟有效、仅限单次）后再重试。",
                false,
            )),
        }
    }

    // ---------- A. 摄像头只读探测与执行 ----------

    fn probe_debug_usb_camera(
        &self,
        vc: &moss_voice::settings::BuiltinVoiceCameras,
    ) -> UsbCameraProbeState {
        let perm = self.usb_camera_permission_status();
        let device_id = vc.usb_device_id.trim().to_owned();
        if !vc.usb_enabled {
            return UsbCameraProbeState {
                enabled: false,
                bound: !device_id.is_empty(),
                device_id,
                permission: perm,
                connected_external: false,
                builtin_blocked: false,
                ready: false,
                code: Some("camera_usb_disabled"),
                http_status: 409,
                reason: Some("外置 USB 摄像头未开启授权".into()),
                next_step: Some("请在 MOSS 桌面端「摄像头 › 本机摄像头」选定外置 USB 摄像头并开启允许使用（绝不使用电脑内置或虚拟摄像头）。".into()),
            };
        }
        if device_id.is_empty() {
            return UsbCameraProbeState {
                enabled: true,
                bound: false,
                device_id,
                permission: perm,
                connected_external: false,
                builtin_blocked: false,
                ready: false,
                code: Some("camera_not_configured"),
                http_status: 409,
                reason: Some("已开启外置 USB 摄像头，但尚未选定具体外置 USB 设备".into()),
                next_step: Some("请插好外置 USB 摄像头并在 MOSS 桌面端「摄像头 › 本机摄像头」确认选定它（AI 不会代选或调用电脑内置摄像头）。".into()),
            };
        }
        match perm {
            CameraPermission::Unsupported => {
                return UsbCameraProbeState {
                    enabled: true,
                    bound: true,
                    device_id,
                    permission: perm,
                    connected_external: false,
                    builtin_blocked: false,
                    ready: false,
                    code: Some("camera_unsupported_platform"),
                    http_status: 409,
                    reason: Some("当前系统不支持原生外置 USB 摄像头采集".into()),
                    next_step: Some(
                        "可在桌面端「摄像头 › 局域网视频」配置局域网 MJPEG 摄像头。".into(),
                    ),
                };
            }
            CameraPermission::NotDetermined => {
                return UsbCameraProbeState {
                    enabled: true,
                    bound: true,
                    device_id,
                    permission: perm,
                    connected_external: false,
                    builtin_blocked: false,
                    ready: false,
                    code: Some("camera_permission_not_determined"),
                    http_status: 403,
                    reason: Some(
                        "系统尚未授予 MOSS 摄像头权限（AI 调试入口绝不弹出系统权限框）".into(),
                    ),
                    next_step: Some(
                        "请用户在 MOSS 桌面主窗口「摄像头」页触发并完成系统摄像头授权后再测。"
                            .into(),
                    ),
                };
            }
            CameraPermission::Denied | CameraPermission::Restricted => {
                return UsbCameraProbeState {
                    enabled: true,
                    bound: true,
                    device_id,
                    permission: perm,
                    connected_external: false,
                    builtin_blocked: false,
                    ready: false,
                    code: Some("camera_permission_denied"),
                    http_status: 403,
                    reason: Some("系统摄像头权限被拒绝或受限".into()),
                    next_step: Some(
                        "请在操作系统隐私与安全设置中允许 MOSS 访问摄像头后重试。".into(),
                    ),
                };
            }
            CameraPermission::Authorized => {}
        }

        match self.usb_camera_list_devices() {
            Ok(devices) => match find_device_by_id(&devices, &device_id) {
                Some(dev) if dev.kind.is_external_usb() => UsbCameraProbeState {
                    enabled: true,
                    bound: true,
                    device_id,
                    permission: perm,
                    connected_external: true,
                    builtin_blocked: false,
                    ready: true,
                    code: None,
                    http_status: 200,
                    reason: None,
                    next_step: None,
                },
                Some(_) => UsbCameraProbeState {
                    enabled: true,
                    bound: true,
                    device_id,
                    permission: perm,
                    connected_external: false,
                    builtin_blocked: true,
                    ready: false,
                    code: Some("camera_builtin_forbidden"),
                    http_status: 403,
                    reason: Some("已配置的 USB 设备属于电脑内置、虚拟或未确认为外置 USB 的摄像头，已按安全红线拒绝使用".into()),
                    next_step: Some("请在 MOSS 桌面端「摄像头 › 本机摄像头」改选真实的外置 USB 摄像头。".into()),
                },
                None => UsbCameraProbeState {
                    enabled: true,
                    bound: true,
                    device_id,
                    permission: perm,
                    connected_external: false,
                    builtin_blocked: false,
                    ready: false,
                    code: Some("camera_device_not_found"),
                    http_status: 404,
                    reason: Some("用户已选定的外置 USB 摄像头当前未连接（绝不回退电脑内置或虚拟摄像头）".into()),
                    next_step: Some("请确认已选定的外置 USB 摄像头已插好接口后再试。".into()),
                },
            },
            Err(err) => {
                let mapped = map_local_camera_error(err);
                UsbCameraProbeState {
                    enabled: true,
                    bound: true,
                    device_id,
                    permission: perm,
                    connected_external: false,
                    builtin_blocked: false,
                    ready: false,
                    code: Some("camera_list_failed"),
                    http_status: 500,
                    reason: Some(scrub_and_truncate_debug_text(
                        &mapped.to_spoken_zh(moss_voice_server::HostCameraKind::Usb),
                        200,
                    )),
                    next_step: Some("请检查本机外置 USB 摄像头连接状态后重试。".into()),
                }
            }
        }
    }

    fn probe_debug_lan_camera(
        &self,
        vc: &moss_voice::settings::BuiltinVoiceCameras,
    ) -> LanCameraProbeState {
        let st = self.lan_camera_mjpeg_status();
        if !vc.lan_enabled {
            return LanCameraProbeState {
                enabled: false,
                configured: st.configured,
                ready: false,
                code: Some("camera_lan_disabled"),
                http_status: 409,
                reason: Some("局域网摄像头未开启授权".into()),
                next_step: Some(
                    "请在 MOSS 桌面端「摄像头 › 局域网视频」配置地址并开启允许使用。".into(),
                ),
            };
        }
        if !st.configured || !st.ready {
            return LanCameraProbeState {
                enabled: true,
                configured: st.configured,
                ready: false,
                code: Some("camera_lan_not_ready"),
                http_status: 409,
                reason: Some(scrub_and_truncate_debug_text(
                    st.reason
                        .as_deref()
                        .unwrap_or("局域网摄像头尚未配置或未就绪"),
                    200,
                )),
                next_step: Some(
                    "请在 MOSS 桌面端「摄像头 › 局域网视频」检查局域网摄像头地址与网络连通状态。"
                        .into(),
                ),
            };
        }
        LanCameraProbeState {
            enabled: true,
            configured: true,
            ready: true,
            code: None,
            http_status: 200,
            reason: None,
            next_step: None,
        }
    }

    fn resolve_debug_camera_source(
        &self,
        requested: &str,
        vc: &moss_voice::settings::BuiltinVoiceCameras,
    ) -> Result<(&'static str, Option<String>), DebugApiReject> {
        let usb = self.probe_debug_usb_camera(vc);
        let lan = self.probe_debug_lan_camera(vc);
        match requested {
            "usb" => {
                if usb.ready {
                    Ok(("usb", Some(usb.device_id)))
                } else {
                    Err(DebugApiReject::new(
                        usb.http_status,
                        usb.code.unwrap_or("camera_unavailable"),
                        usb.reason
                            .unwrap_or_else(|| "外置 USB 摄像头当前不可用".into()),
                        usb.next_step.unwrap_or_else(|| {
                            "请在 MOSS 桌面端「摄像头」页检查外置 USB 摄像头设置与授权。".into()
                        }),
                        false,
                    ))
                }
            }
            "lan" => {
                if lan.ready {
                    Ok(("lan", None))
                } else {
                    Err(DebugApiReject::new(
                        lan.http_status,
                        lan.code.unwrap_or("camera_unavailable"),
                        lan.reason
                            .unwrap_or_else(|| "局域网摄像头当前不可用".into()),
                        lan.next_step.unwrap_or_else(|| {
                            "请在 MOSS 桌面端「摄像头 › 局域网视频」检查配置。".into()
                        }),
                        false,
                    ))
                }
            }
            "auto" => {
                // 如果已配置的外置 USB 绑定指向电脑内置/虚拟摄像头，绝不悄悄绕过，直接按安全红线拒拍
                if usb.builtin_blocked {
                    return Err(DebugApiReject::new(
                        403,
                        "camera_builtin_forbidden",
                        usb.reason
                            .unwrap_or_else(|| "禁止调用电脑内置或虚拟摄像头".into()),
                        usb.next_step.unwrap_or_else(|| {
                            "请在 MOSS 桌面端「摄像头 › 本机摄像头」改选真实外置 USB 摄像头。"
                                .into()
                        }),
                        false,
                    ));
                }
                let prefer_lan = match vc.default_source {
                    VoiceCameraDefault::Lan => true,
                    VoiceCameraDefault::Usb => false,
                    _ => {
                        vc.effective_priority_order()
                            .into_iter()
                            .find(|s| matches!(s, VoiceCameraSource::Usb | VoiceCameraSource::Lan))
                            == Some(VoiceCameraSource::Lan)
                    }
                };
                if prefer_lan {
                    if lan.ready {
                        return Ok(("lan", None));
                    }
                    if usb.ready {
                        return Ok(("usb", Some(usb.device_id)));
                    }
                } else {
                    if usb.ready {
                        return Ok(("usb", Some(usb.device_id)));
                    }
                    if lan.ready {
                        return Ok(("lan", None));
                    }
                }
                // 两路都未就绪：如实返回具体缺什么
                if usb.enabled
                    && matches!(
                        usb.permission,
                        CameraPermission::NotDetermined
                            | CameraPermission::Denied
                            | CameraPermission::Restricted
                    )
                {
                    return Err(DebugApiReject::new(
                        403,
                        usb.code.unwrap_or("camera_permission_denied"),
                        usb.reason
                            .unwrap_or_else(|| "系统尚未授予 MOSS 摄像头权限".into()),
                        usb.next_step.unwrap_or_else(|| {
                            "请在桌面主窗口「摄像头」页完成系统摄像头授权后再测。".into()
                        }),
                        false,
                    ));
                }
                let mut parts = Vec::new();
                if let Some(r) = usb.reason {
                    parts.push(format!("USB：{r}"));
                }
                if let Some(r) = lan.reason {
                    parts.push(format!("局域网：{r}"));
                }
                let msg = if parts.is_empty() {
                    "尚未连接或配置可用的外置 USB / 局域网摄像头".to_owned()
                } else {
                    format!("无可用的外置 USB 或局域网摄像头（{}）", parts.join("；"))
                };
                Err(DebugApiReject::new(
                    409,
                    "camera_unavailable",
                    scrub_and_truncate_debug_text(&msg, 240),
                    "请在 MOSS 桌面端「摄像头」页连接并开启外置 USB 摄像头或局域网摄像头（绝不使用电脑内置或虚拟摄像头）。",
                    false,
                ))
            }
            _ => Err(DebugApiReject::new(
                400,
                "invalid_request",
                format!("不支持的摄像头来源：{requested}"),
                "source 仅支持 auto、usb 或 lan。",
                false,
            )),
        }
    }

    fn resolve_debug_vision_plan(
        &self,
        settings: &moss_voice::settings::VoiceSettings,
    ) -> Result<ResolvedVisionPlan, DebugApiReject> {
        let factory = self.vision_factory();
        let target = factory.resolve_target(settings);
        match target {
            EffectiveVisionTarget::Disabled => Err(DebugApiReject::new(
                409,
                "vision_disabled",
                vision_unavailable_text(&EffectiveVisionTarget::Disabled),
                "请在 MOSS 桌面端「语音中心 › MOSS 内置工具」重新勾选「多源语音看图」。",
                false,
            )),
            EffectiveVisionTarget::DialogTextOnly { model } => Err(DebugApiReject::new(
                409,
                "vision_unsupported",
                vision_unavailable_text(&EffectiveVisionTarget::DialogTextOnly { model }),
                "请在 MOSS 桌面端「语音中心 › 视觉理解」配置专用看图模型，或更换支持看图的对话模型。",
                false,
            )),
            EffectiveVisionTarget::Unconfigured { reason } => Err(DebugApiReject::new(
                409,
                "vision_unconfigured",
                vision_unavailable_text(&EffectiveVisionTarget::Unconfigured { reason }),
                "请在 MOSS 桌面端「语音中心 › 视觉理解」或「AI 中心」配置可用的识图模型。",
                false,
            )),
            EffectiveVisionTarget::Local { model } => Ok(ResolvedVisionPlan::Local { model }),
            EffectiveVisionTarget::Colab { url, model, key } => Ok(ResolvedVisionPlan::Remote {
                source_kind: "colab",
                url,
                model,
                key: Some(key),
                may_bill: "yes",
                reserve: 1,
            }),
            EffectiveVisionTarget::Cloud { url, model, key } => {
                let may_bill = if url_is_loopback(&url) {
                    "unknown"
                } else {
                    "yes"
                };
                Ok(ResolvedVisionPlan::Remote {
                    source_kind: "cloud",
                    url,
                    model,
                    key: (!key.trim().is_empty()).then_some(key),
                    may_bill,
                    reserve: 1,
                })
            }
            EffectiveVisionTarget::DialogLlm {
                url, model, key, ..
            } => {
                let may_bill = if url_is_loopback(&url) {
                    "unknown"
                } else {
                    "yes"
                };
                Ok(ResolvedVisionPlan::Remote {
                    source_kind: "dialog_llm",
                    url,
                    model,
                    key,
                    may_bill,
                    reserve: 1,
                })
            }
        }
    }

    fn execute_debug_camera_capture(
        self: &Arc<Self>,
        auth: DebugAuthGrant,
        req: DebugCameraCaptureRequest,
        cancel_tx: tokio::sync::watch::Sender<bool>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Value, DebugApiReject> {
        let requested_source = req
            .source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("auto");
        if !matches!(requested_source, "auto" | "usb" | "lan") {
            return Err(DebugApiReject::new(
                400,
                "invalid_request",
                format!("source 取值无效：{requested_source}"),
                "source 仅支持 auto、usb 或 lan。",
                false,
            ));
        }
        let question = match req.question.as_deref().map(str::trim) {
            Some(q) if !q.is_empty() => {
                if q.chars().count() > MAX_CAMERA_QUESTION_CHARS || q.chars().any(char::is_control)
                {
                    return Err(DebugApiReject::new(
                        400,
                        "invalid_request",
                        format!("question 最长 {MAX_CAMERA_QUESTION_CHARS} 字且不能包含控制字符"),
                        "请缩短或清理 question 参数后重试。",
                        false,
                    ));
                }
                q.to_owned()
            }
            _ => DEFAULT_CAMERA_DESCRIBE_QUESTION.to_owned(),
        };

        let session = self.begin_debug_test_session_with_cancel(auth, cancel_tx, cancel_rx)?;
        let mut cancel_rx = session.cancel_rx();

        let needs_view_grant = req.include_image || req.describe;
        // 无许可时先拒绝且绝不拍照、绝不预扣
        if needs_view_grant
            && self
                .peek_valid_debug_camera_view_grant(Some(session.auth()))
                .is_none()
        {
            return Err(DebugApiReject::new(
                403,
                "camera_view_consent_required",
                "请求要求回传照片或送识图模型，但尚未获得桌面主窗口一次性看图许可（已拒绝拍照）",
                "请用户在 MOSS 桌面端「AI 中心 › AI 测试与验收」点击「允许 AI 看下一张照片」（5 分钟有效、仅限单次）后再重试。",
                false,
            ));
        }

        let settings = self.settings();
        let (chosen_source, usb_device_id) = self.resolve_debug_camera_source(
            requested_source,
            &settings.builtin_vision.voice_cameras,
        )?;

        let vision_plan = if req.describe {
            let plan = self.resolve_debug_vision_plan(&settings)?;
            if let ResolvedVisionPlan::Remote {
                may_bill, reserve, ..
            } = &plan
                && *may_bill != "no"
                && !req.accept_cost
            {
                return Err(DebugApiReject::new(
                    403,
                    "cost_not_accepted",
                    format!(
                        "摄像头识图（may_bill={may_bill}，最坏预扣 {reserve} 次请求）可能产生上游费用，未传 accept_cost: true，已拒绝拍照与外发"
                    ),
                    "征得用户同意后传入 accept_cost: true 重新运行。",
                    false,
                ));
            }
            Some(plan)
        } else {
            None
        };

        if *cancel_rx.borrow() {
            return Err(DebugApiReject::new(
                409,
                "test_cancelled",
                "摄像头测试在开始前已被取消",
                "如需测试请重新发起。",
                false,
            ));
        }

        // 先只读预检剩余配额（满额 429 时不拍照、不消费许可、不预扣），
        // 再原子消费一次性许可，最后原子预扣配额并落盘：一旦进入实际拍摄与外发阶段，失败、全黑或取消均不退许可、不退配额。
        let reserve_count = match vision_plan.as_ref() {
            Some(ResolvedVisionPlan::Remote { reserve, .. }) => *reserve,
            _ => 0,
        };
        if reserve_count > 0 {
            let pre_quota = session.reserve_quota(0)?;
            if pre_quota.remaining < reserve_count {
                return Err(DebugApiReject::new(
                    429,
                    "quota_exhausted",
                    format!(
                        "24 小时调试配额不足（剩余 {}/{}，本次需预扣 {}）",
                        pre_quota.remaining, pre_quota.limit, reserve_count
                    ),
                    super::ai_test::QUOTA_REOPEN_NEXT_STEP,
                    false,
                ));
            }
        }
        let consent_consumed = if needs_view_grant {
            self.consume_debug_camera_view_grant(session.auth())?;
            true
        } else {
            false
        };
        let quota_after = session.reserve_quota(reserve_count)?;

        // 执行纯内存抓拍（复用共用抓拍函数，绝不调 request_permission，绝不落盘）
        let cancel_bridge = WatchToAtomicCancelGuard::spawn(cancel_rx.clone());
        let cancel_flag = cancel_bridge.flag();
        let captured = match chosen_source {
            "usb" => {
                let id = usb_device_id.as_deref().unwrap_or("");
                self.capture_usb_camera_frame_authorized_only(id, USB_CAPTURE_TIMEOUT, &cancel_flag)
            }
            "lan" => self.capture_lan_camera_frame(LAN_CAPTURE_TIMEOUT, &cancel_flag),
            _ => unreachable!(),
        };
        drop(cancel_bridge);

        if *cancel_rx.borrow() {
            return Err(DebugApiReject::new(
                409,
                "test_cancelled",
                "摄像头抓拍已取消",
                "如需测试请重新发起。",
                false,
            ));
        }

        let frame = captured.map_err(|err| {
            let code: &'static str = match err.code.as_str() {
                "camera_busy" => "camera_busy",
                "camera_builtin_forbidden" => "camera_builtin_forbidden",
                "camera_permission_not_determined" => "camera_permission_not_determined",
                "camera_permission_denied" => "camera_permission_denied",
                "camera_device_not_found" => "camera_device_not_found",
                "camera_cancelled" => "test_cancelled",
                _ => "camera_capture_failed",
            };
            DebugApiReject::new(
                err.status,
                code,
                scrub_and_truncate_debug_text(&err.message, 200),
                "请检查摄像头连接与授权状态后重试；若已消耗一次性看图许可需重新在桌面授权。",
                err.status == 409 && code == "camera_busy",
            )
        })?;

        let quality = analyze_captured_jpeg(&frame.jpeg_bytes);
        let mut overall_ok = quality.ok;

        let vision_json = if let Some(plan) = vision_plan {
            if !quality.ok {
                json!({
                    "attempted": false,
                    "ok": false,
                    "source_kind": match &plan {
                        ResolvedVisionPlan::Local { .. } => "local",
                        ResolvedVisionPlan::Remote { source_kind, .. } => source_kind,
                    },
                    "model_id": match &plan {
                        ResolvedVisionPlan::Local { model } => model.clone(),
                        ResolvedVisionPlan::Remote { model, .. } => model.clone(),
                    },
                    "elapsed_ms": Value::Null,
                    "description": Value::Null,
                    "error": {
                        "code": "image_quality_failed",
                        "message": quality.reason.clone().unwrap_or_else(|| "画面质量未通过，未送识图模型".into()),
                    },
                })
            } else {
                let (source_kind, model_id, provider_res) = match plan {
                    ResolvedVisionPlan::Local { model } => {
                        self.sync_local_vision(false);
                        let res = self
                            .local_vision
                            .ensure()
                            .map_err(|e| {
                                (
                                    "vision_local_failed",
                                    scrub_and_truncate_debug_text(&e, 200),
                                )
                            })
                            .and_then(|url| {
                                OpenAiVision::new(
                                    &url,
                                    moss_voice::local_vision::LOCAL_VISION_MODEL_NAME,
                                    "local",
                                )
                                .map(OpenAiVision::without_any_retry)
                                .map_err(|f| (f.code(), "本地视觉客户端构造失败".to_owned()))
                            });
                        ("local", model, res)
                    }
                    ResolvedVisionPlan::Remote {
                        source_kind,
                        url,
                        model,
                        key,
                        ..
                    } => {
                        let res =
                            OpenAiVision::new_optional_loopback_key(&url, &model, key.as_deref())
                                .map(OpenAiVision::without_any_retry)
                                .map_err(|f| (f.code(), "识图客户端配置无效".to_owned()));
                        (source_kind, model, res)
                    }
                };
                match provider_res {
                    Err((code, msg)) => {
                        overall_ok = false;
                        json!({
                            "attempted": true,
                            "ok": false,
                            "source_kind": source_kind,
                            "model_id": model_id,
                            "elapsed_ms": 0,
                            "description": Value::Null,
                            "error": { "code": code, "message": msg },
                        })
                    }
                    Ok(provider) => {
                        let vision_started = Instant::now();
                        let jpeg_bytes = &frame.jpeg_bytes;
                        let q_text = &question;
                        let outcome = crate::block_on(async {
                            tokio::select! {
                                biased;
                                _ = cancel_rx.wait_for(|c| *c) => Err(None),
                                res = provider.explain_with_meta(q_text, "image/jpeg", jpeg_bytes) => {
                                    res.map_err(Some)
                                }
                            }
                        });
                        let vision_ms = vision_started.elapsed().as_millis() as u64;
                        match outcome {
                            Err(None) => {
                                return Err(DebugApiReject::new(
                                    409,
                                    "test_cancelled",
                                    "摄像头识图请求已取消",
                                    "如需测试请重新发起（一次性看图许可已消耗）。",
                                    false,
                                ));
                            }
                            Ok(reply) => {
                                let desc = scrub_and_truncate_debug_text(&reply.text, 600);
                                let desc_ok = !desc.is_empty();
                                if !desc_ok {
                                    overall_ok = false;
                                }
                                json!({
                                    "attempted": true,
                                    "ok": desc_ok,
                                    "source_kind": source_kind,
                                    "model_id": model_id,
                                    "elapsed_ms": vision_ms,
                                    "description": if desc_ok { Value::String(desc) } else { Value::Null },
                                    "error": if desc_ok {
                                        Value::Null
                                    } else {
                                        json!({ "code": "vision_empty_reply", "message": "识图模型返回空描述" })
                                    },
                                })
                            }
                            Err(Some(failure)) => {
                                overall_ok = false;
                                let msg = match failure {
                                    VisionFailure::Auth => "识图模型鉴权失败或无权限",
                                    VisionFailure::Timeout => "识图模型请求超时",
                                    VisionFailure::Connect => "无法连接到识图模型地址",
                                    VisionFailure::UnsupportedImage => "当前模型不支持图片输入",
                                    VisionFailure::Configuration => "识图模型配置无效",
                                    VisionFailure::Upstream => "识图模型上游返回错误",
                                    VisionFailure::Malformed(_) => "识图模型返回格式异常",
                                };
                                json!({
                                    "attempted": true,
                                    "ok": false,
                                    "source_kind": source_kind,
                                    "model_id": model_id,
                                    "elapsed_ms": vision_ms,
                                    "description": Value::Null,
                                    "error": { "code": failure.code(), "message": msg },
                                })
                            }
                        }
                    }
                }
            }
        } else {
            Value::Null
        };

        let image_json = if req.include_image && consent_consumed {
            json!({
                "mime": "image/jpeg",
                "base64": base64::engine::general_purpose::STANDARD.encode(&frame.jpeg_bytes),
            })
        } else {
            Value::Null
        };

        Ok(json!({
            "ok": overall_ok,
            "source": frame.source,
            "device_name": sanitize_camera_display_label(&frame.device_name),
            "width": frame.width,
            "height": frame.height,
            "bytes": frame.jpeg_bytes.len(),
            "capture_ms": frame.capture_ms,
            "quality": quality.to_json(),
            "image": image_json,
            "vision": vision_json,
            "consent_consumed": consent_consumed,
            "quota": quota_after,
        }))
    }

    // ---------- B. 声纹只读校验 ----------

    fn execute_debug_speaker_check(
        self: &Arc<Self>,
        auth: DebugAuthGrant,
        cancel_tx: tokio::sync::watch::Sender<bool>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Value, DebugApiReject> {
        let session = self.begin_debug_test_session_with_cancel(auth, cancel_tx, cancel_rx)?;
        let cancel_rx = session.cancel_rx();
        let quota_after = session.reserve_quota(0)?;
        if *cancel_rx.borrow() {
            return Err(DebugApiReject::new(
                409,
                "test_cancelled",
                "声纹检查已取消",
                "请重试。",
                false,
            ));
        }

        let started = Instant::now();
        if self.models.path_if_installed(SPEAKER_MODEL).is_none() {
            return Err(DebugApiReject::new(
                409,
                "speaker_model_missing",
                format!("声纹模型（{SPEAKER_MODEL}）尚未下载安装"),
                "请在 MOSS 桌面端「语音中心 › 本地模型」下载并安装声纹识别模型后再测。",
                false,
            ));
        }

        let templates: Vec<SpeakerTemplate> = {
            let db = self.host.db.lock().map_err(|_| {
                DebugApiReject::new(
                    500,
                    "db_lock_failed",
                    "运行时数据库锁失败",
                    "请重试。",
                    true,
                )
            })?;
            db.native_voice_speaker_templates()
                .map_err(|_| {
                    DebugApiReject::new(
                        500,
                        "speaker_read_failed",
                        "只读读取声纹模板失败",
                        "请检查本机数据库状态后重试。",
                        false,
                    )
                })?
                .into_iter()
                .map(|t| SpeakerTemplate {
                    id: t.id,
                    revision: t.revision,
                    embedding: t.embedding,
                })
                .collect()
        };

        if templates.len() < CALIBRATION_MIN_PEOPLE {
            let need = CALIBRATION_MIN_PEOPLE.saturating_sub(templates.len());
            return Err(DebugApiReject::new(
                409,
                "speaker_insufficient_people",
                format!(
                    "已登记声纹人数不足：当前 {} 人，至少需要 {} 人（还差 {} 人）",
                    templates.len(),
                    CALIBRATION_MIN_PEOPLE,
                    need
                ),
                "请在 MOSS 桌面端「语音中心 › 隐私与家居 › 声纹识别」登记至少 2 人的声纹（AI 入口只读，不提供登记）。",
                false,
            ));
        }

        // 只读快照内存中的测试音向量（绝不修改、绝不清空、绝不写库）
        let clips_snapshot: HashMap<String, Vec<Vec<f32>>> = self
            .speaker_backend
            .tests
            .lock()
            .map(|tests| {
                templates
                    .iter()
                    .map(|t| (t.id.clone(), tests.get(&t.id).cloned().unwrap_or_default()))
                    .collect()
            })
            .unwrap_or_default();

        let all_clips_ready = templates.iter().all(|t| {
            clips_snapshot
                .get(&t.id)
                .is_some_and(|clips| clips.len() >= CALIBRATION_MIN_CLIPS)
        });

        if all_clips_ready {
            // 内存里具备全员测试音：纯内存实时重算阈值与自检，绝不写库或修改运行态标定！
            let samples: Vec<CalibrationSample> =
                templates
                    .iter()
                    .flat_map(|t| {
                        clips_snapshot.get(&t.id).into_iter().flatten().map(|clip| {
                            CalibrationSample {
                                speaker_id: t.id.clone(),
                                embedding: clip.clone(),
                            }
                        })
                    })
                    .collect();
            let cal_res = calibrate(&templates, &samples);
            let elapsed_ms = started.elapsed().as_millis() as u64;
            match cal_res {
                Ok(report) => {
                    let people = compute_anonymous_per_person_stats(
                        &templates,
                        &clips_snapshot,
                        report.threshold,
                        report.margin,
                    );
                    Ok(json!({
                        "ok": true,
                        "is_live_measurement": true,
                        "measurement_mode": "live_recomputed",
                        "test_clips_persisted": false,
                        "authorizes_actions": false,
                        "people_count": templates.len(),
                        "people": people,
                        "report": report,
                        "reason": Value::Null,
                        "note": "基于当前已登记模板与内存测试音实时重算（只读，未写入数据库，不授权任何动作）。",
                        "elapsed_ms": elapsed_ms,
                        "quota": quota_after,
                    }))
                }
                Err(reason) => {
                    let people: Vec<Value> = templates
                        .iter()
                        .enumerate()
                        .map(|(idx, t)| {
                            json!({
                                "label": format!("第 {} 人", idx + 1),
                                "test_clips": clips_snapshot.get(&t.id).map_or(0, Vec::len),
                                "required_test_clips": CALIBRATION_MIN_CLIPS,
                            })
                        })
                        .collect();
                    Ok(json!({
                        "ok": false,
                        "is_live_measurement": true,
                        "measurement_mode": "live_recomputed",
                        "test_clips_persisted": false,
                        "authorizes_actions": false,
                        "people_count": templates.len(),
                        "people": people,
                        "report": Value::Null,
                        "reason": reason,
                        "note": "已用内存测试音实时重算，但声纹自检未通过（只读，未写入数据库，不授权任何动作）。",
                        "elapsed_ms": elapsed_ms,
                        "quota": quota_after,
                    }))
                }
            }
        } else {
            // MOSS 不持久化测试音向量（标定后即清空内存）：若存在与当前名单一致的已保存标定，如实返回并明确标明“不是这次实测”
            let valid_cal = self.identity.valid_calibration();
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let people: Vec<Value> = templates
                .iter()
                .enumerate()
                .map(|(idx, t)| {
                    let count = clips_snapshot.get(&t.id).map_or(0, Vec::len);
                    json!({
                        "label": format!("第 {} 人", idx + 1),
                        "in_memory_test_clips": count,
                        "required_test_clips": CALIBRATION_MIN_CLIPS,
                        "missing_test_clips": CALIBRATION_MIN_CLIPS.saturating_sub(count),
                    })
                })
                .collect();

            if let Some(cal) = valid_cal {
                return Ok(json!({
                    "ok": false,
                    "is_live_measurement": false,
                    "measurement_mode": "saved_calibration_only",
                    "saved_calibration_valid": true,
                    "test_clips_persisted": false,
                    "authorizes_actions": false,
                    "calibration_state": "valid",
                    "calibrated_at": cal.calibrated_at,
                    "people_count": templates.len(),
                    "people": people,
                    "saved_report": cal.report,
                    "note": "这是上次标定保存的结果，不是这次实测（MOSS 不持久化测试音向量，标定完成后内存测试音已清空）；统一命令不得将此结果算作本次实测通过。",
                    "next_step": "如需执行本次实测，请在 MOSS 桌面端「语音中心 › 隐私与家居 › 声纹识别」为每位已登记说话人各录满 3 段测试音后再调用。",
                    "elapsed_ms": elapsed_ms,
                    "quota": quota_after,
                }));
            }

            let missing_desc: Vec<String> = templates
                .iter()
                .enumerate()
                .filter_map(|(idx, t)| {
                    let count = clips_snapshot.get(&t.id).map_or(0, Vec::len);
                    (count < CALIBRATION_MIN_CLIPS).then(|| {
                        format!(
                            "第 {} 人已有 {} 段、还差 {} 段",
                            idx + 1,
                            count,
                            CALIBRATION_MIN_CLIPS - count
                        )
                    })
                })
                .collect();
            let has_stale = self
                .identity
                .calibration
                .lock()
                .ok()
                .and_then(|c| c.clone())
                .is_some();
            if has_stale {
                Err(DebugApiReject::new(
                    409,
                    "speaker_calibration_stale",
                    format!(
                        "登记名单已变化导致上次标定失效，且当前内存测试音不足（{}）",
                        missing_desc.join("；")
                    ),
                    "请在 MOSS 桌面端「语音中心 › 隐私与家居 › 声纹识别」为每位已登记说话人补录满 3 段测试音后再测或标定。",
                    false,
                ))
            } else {
                Err(DebugApiReject::new(
                    409,
                    "speaker_insufficient_test_clips",
                    format!(
                        "尚未完成声纹标定且当前内存测试音不足（{}）",
                        missing_desc.join("；")
                    ),
                    "请在 MOSS 桌面端「语音中心 › 隐私与家居 › 声纹识别」为每位已登记说话人各录满 3 段测试音后再测或标定。",
                    false,
                ))
            }
        }
    }

    // ---------- C. 长期记忆隔离临时库验证 + 正式库纯只读探针 ----------

    fn probe_formal_memory_readonly(&self) -> Result<Value, DebugApiReject> {
        let settings = self.settings();
        let retrieval_enabled = settings.builtin_context.retrieval;
        let extraction_enabled = settings.builtin_context.extraction;

        let db_path = self
            .host
            .db
            .lock()
            .map_err(|_| {
                DebugApiReject::new(
                    500,
                    "db_lock_failed",
                    "运行时数据库锁失败",
                    "请重试。",
                    true,
                )
            })?
            .path()
            .map(PathBuf::from);

        let probe = match db_path {
            Some(path) => {
                if !path.is_file() {
                    return Ok(json!({
                        "checked": true,
                        "readonly": true,
                        "db_exists": false,
                        "retrieval_enabled": retrieval_enabled,
                        "extraction_enabled": extraction_enabled,
                        "active_memories_count": 0,
                        "total_rows_count": 0,
                        "query_ms": 0,
                    }));
                }
                let ro_db = self
                    .host
                    .db
                    .lock()
                    .map_err(|_| {
                        DebugApiReject::new(
                            500,
                            "db_lock_failed",
                            "运行时数据库锁失败",
                            "请重试。",
                            true,
                        )
                    })?
                    .open_readonly()
                    .map_err(|_| {
                        DebugApiReject::new(
                            500,
                            "formal_db_readonly_failed",
                            "无法以只读模式打开正式长期记忆库",
                            "请检查运行目录数据库文件权限。",
                            false,
                        )
                    })?;
                let Some(ro) = ro_db else {
                    return Err(DebugApiReject::new(
                        500,
                        "formal_db_readonly_failed",
                        "无法获取正式库只读连接",
                        "请重试。",
                        false,
                    ));
                };
                ro.context_memory_readonly_probe().map_err(|_| {
                    DebugApiReject::new(
                        500,
                        "formal_db_query_failed",
                        "正式长期记忆库只读查询失败",
                        "请检查数据库完整性。",
                        false,
                    )
                })?
            }
            None => {
                let db = self.host.db.lock().map_err(|_| {
                    DebugApiReject::new(
                        500,
                        "db_lock_failed",
                        "运行时数据库锁失败",
                        "请重试。",
                        true,
                    )
                })?;
                db.context_memory_readonly_probe().map_err(|_| {
                    DebugApiReject::new(
                        500,
                        "formal_db_query_failed",
                        "正式长期记忆库只读查询失败",
                        "请检查数据库完整性。",
                        false,
                    )
                })?
            }
        };

        Ok(json!({
            "checked": true,
            "readonly": true,
            "db_exists": true,
            "retrieval_enabled": retrieval_enabled,
            "extraction_enabled": extraction_enabled,
            "active_memories_count": probe.active_memories_count,
            "total_rows_count": probe.total_rows_count,
            "query_ms": probe.query_ms,
        }))
    }

    fn resolve_debug_memory_extract_llm(
        &self,
        settings: &moss_voice::settings::VoiceSettings,
    ) -> Result<(String, String, String, Option<String>, &'static str, u32), DebugApiReject> {
        let colab = self.active_colab(settings).ok().flatten();
        if let Some((c, key)) = colab {
            return Ok((c.url, key, c.llm_model, Some("Colab".to_owned()), "yes", 1));
        }
        let forbid_ports = self.host.api_service.forbid_loopback_ports();
        let (may_bill, reserve) = {
            let db = self.host.db.lock().map_err(|_| {
                DebugApiReject::new(
                    500,
                    "db_lock_failed",
                    "运行时数据库锁失败",
                    "请重试。",
                    true,
                )
            })?;
            match laser_runtime::provider_registry::inspect_slot_binding(
                &db,
                ModelSlotKind::VoiceLlm,
            ) {
                Ok(SlotBindingInspection::Unbound { .. }) => {
                    return Err(DebugApiReject::new(
                        409,
                        "slot_unbound",
                        "语音对话大模型槽位（voice_llm）尚未绑定，无法执行真实记忆提取测试",
                        "请在 MOSS 桌面端「AI 中心」为语音对话大模型绑定模型后再测。",
                        false,
                    ));
                }
                Ok(SlotBindingInspection::RegistryRef {
                    valid: false,
                    reason,
                    ..
                }) => {
                    return Err(DebugApiReject::new(
                        409,
                        "slot_unavailable",
                        scrub_and_truncate_debug_text(
                            reason.as_deref().unwrap_or("语音对话大模型槽当前不可用"),
                            200,
                        ),
                        "请在 MOSS 桌面端「AI 中心」检查语音对话大模型配置与密钥。",
                        false,
                    ));
                }
                Ok(SlotBindingInspection::RegistryRef {
                    valid: true,
                    provider_id,
                    protocol,
                    base_url,
                    model_id,
                    ..
                }) => {
                    let eff_url = resolve_slot_effective_url(
                        ModelSlotKind::VoiceLlm,
                        protocol,
                        &base_url,
                        &model_id,
                    )
                    .map_err(|msg| {
                        DebugApiReject::new(
                            409,
                            "slot_unavailable",
                            scrub_and_truncate_debug_text(&msg, 200),
                            "请检查语音对话大模型地址配置。",
                            false,
                        )
                    })?;
                    verify_provider_outbound_target(
                        &db,
                        &provider_id,
                        &eff_url,
                        &forbid_ports,
                        true,
                    )
                    .map_err(|err| {
                        DebugApiReject::new(
                            409,
                            "slot_unavailable",
                            scrub_and_truncate_debug_text(&err.user_message(), 200),
                            "请检查供应商地址、密钥或自环端口保护配置。",
                            false,
                        )
                    })?;
                    let (bill, _) =
                        slot_may_bill_and_reserve(ModelSlotKind::VoiceLlm, protocol, &base_url);
                    let resv = if bill == "no" { 0 } else { 1 };
                    (bill, resv)
                }
                Err(err) => {
                    return Err(DebugApiReject::new(
                        503,
                        "registry_corrupted",
                        scrub_and_truncate_debug_text(&err.user_message(), 200),
                        "请在 MOSS 桌面端「AI 中心」修复供应商账本。",
                        false,
                    ));
                }
            }
        };
        let resolved = self
            .resolve_voice_llm(None)
            .map_err(|err| {
                DebugApiReject::new(
                    err.status,
                    "slot_unavailable",
                    scrub_and_truncate_debug_text(&err.message, 200),
                    "请在 MOSS 桌面端「AI 中心」检查语音对话大模型配置。",
                    false,
                )
            })?
            .ok_or_else(|| {
                DebugApiReject::new(
                    409,
                    "slot_unbound",
                    "语音对话大模型尚未配置，无法执行真实记忆提取测试",
                    "请在 MOSS 桌面端「AI 中心」绑定语音对话大模型后再试。",
                    false,
                )
            })?;
        Ok((
            resolved.url,
            resolved.api_key,
            resolved.model,
            resolved.provider_name,
            may_bill,
            reserve,
        ))
    }

    fn execute_debug_memory_check(
        self: &Arc<Self>,
        auth: DebugAuthGrant,
        req: DebugMemoryCheckRequest,
        cancel_tx: tokio::sync::watch::Sender<bool>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Value, DebugApiReject> {
        let session = self.begin_debug_test_session_with_cancel(auth, cancel_tx, cancel_rx)?;
        let cancel_rx = session.cancel_rx();

        let settings = self.settings();
        let extract_llm_plan = if req.extract {
            let plan = self.resolve_debug_memory_extract_llm(&settings)?;
            if plan.4 != "no" && !req.accept_cost {
                return Err(DebugApiReject::new(
                    403,
                    "cost_not_accepted",
                    format!(
                        "长期记忆提取验证（may_bill={}，最坏预扣 {} 次请求）将调用当前配置的大模型，未传 accept_cost: true，已拒绝发网",
                        plan.4, plan.5
                    ),
                    "征得用户同意后传入 accept_cost: true 重新运行。",
                    false,
                ));
            }
            Some(plan)
        } else {
            None
        };

        // 核验令牌代次与账本快照并在外发前原子预扣（extract=false 时预扣 0，仍校验代次/开关/令牌有效）
        let reserve_count = extract_llm_plan.as_ref().map_or(0, |p| p.5);
        let expected_rev = self.host.db.lock().ok().and_then(|db| {
            read_registry_snapshot(&db)
                .ok()
                .map(|s| s.registry_revision)
        });
        let quota_after = session.reserve_quota(reserve_count)?;

        if *cancel_rx.borrow() {
            return Err(DebugApiReject::new(
                409,
                "test_cancelled",
                "长期记忆检查已取消",
                "请重试。",
                false,
            ));
        }

        // 1. 正式库纯只读探针（绝不创建、迁移、修改正式库，绝不输出任何记忆内容）
        let formal_store = self.probe_formal_memory_readonly()?;

        // 2. 在系统临时目录新建全新隔离数据库与设置文件，跑完整真实迁移、存储与检索
        let total_started = Instant::now();
        let temp_dir = IsolatedTempDir::create("moss-ai-test-mem-").map_err(|_| {
            DebugApiReject::new(
                500,
                "temp_dir_create_failed",
                "无法创建长期记忆隔离临时目录",
                "请检查系统临时目录空间与写入权限。",
                false,
            )
        })?;
        let temp_root = temp_dir.path().to_path_buf();
        #[cfg(test)]
        if let Ok(mut slot) = self.last_memory_temp_dir_for_test.lock() {
            *slot = Some(temp_root.clone());
        }
        let temp_db_path = temp_root.join("temp_moss.db");
        let temp_settings_path = temp_root.join("settings.json");

        let mut steps: Vec<Value> = Vec::new();
        let mut all_ok = true;
        let mut extract_summary: Value = Value::Null;
        let mut cancelled_midway = false;

        {
            let check_cancel = || -> bool { *cancel_rx.borrow() };

            // Step 1: 真实迁移与初始化
            let s1_start = Instant::now();
            let temp_db_res = laser_runtime::RuntimeDb::open(&temp_db_path);
            let temp_db = match temp_db_res {
                Ok(db) => Arc::new(Mutex::new(db)),
                Err(err) => {
                    drop(temp_dir);
                    return Err(DebugApiReject::new(
                        500,
                        "temp_db_migrate_failed",
                        format!("临时库真实迁移失败：{err:?}"),
                        "检查本机 SQLite 运行环境。",
                        false,
                    ));
                }
            };
            let migrated_version = temp_db
                .lock()
                .ok()
                .and_then(|db| db.schema_version().ok())
                .unwrap_or(0);
            let at = now();
            let init_seed_ok = (|| -> Result<(), String> {
                let db = temp_db.lock().map_err(|_| "锁失败".to_owned())?;
                for dev in ["test-dev-a", "test-dev-b"] {
                    db.bind_usb_voice_device(
                        dev,
                        &format!("cli-{dev}"),
                        "test-model",
                        None,
                        false,
                        at,
                    )
                    .map_err(|e| format!("{e:?}"))?;
                }
                Ok(())
            })()
            .is_ok();
            let settings_ok = moss_voice::settings::update_voice(&temp_settings_path, |s| {
                s.builtin_context.retrieval = true;
                s.builtin_context.extraction = true;
                s.builtin_person_memory_enabled = true;
                Ok(())
            })
            .is_ok();
            let speakers_fn: crate::context::CalibratedSpeakersFn = Arc::new(|| {
                vec![
                    ("test-person-1".to_owned(), "测试说话人1".to_owned(), 1),
                    ("test-person-2".to_owned(), "测试说话人2".to_owned(), 1),
                ]
            });
            let temp_ctx = crate::context::ContextHost::with_speakers(
                temp_db.clone(),
                temp_settings_path.clone(),
                speakers_fn,
            );
            let (retrieval_hook, _extraction_hook) = temp_ctx.hooks();
            let s1_ok =
                migrated_version == laser_runtime::SCHEMA_VERSION && init_seed_ok && settings_ok;
            all_ok &= s1_ok;
            steps.push(json!({
                "key": "migrate_and_init",
                "ok": s1_ok,
                "elapsed_ms": s1_start.elapsed().as_millis() as u64,
                "schema_version": migrated_version,
                "expected_schema_version": laser_runtime::SCHEMA_VERSION,
            }));

            let make_voice_access =
                |dev_id: &str, person_id: Option<&str>| -> Option<AccessContext> {
                    let grant = at.to_bits().max(1);
                    let dev_scope = TrustedScope::device_grant(dev_id, grant).ok()?;
                    let person_scope = person_id.and_then(|pid| {
                        let cand = PersonScope::candidate(pid, 1, 1)?;
                        TrustedScope::calibrated_person(&cand).ok()
                    });
                    AccessContext::voice(dev_scope, person_scope, None)
                        .ok()
                        .map(|a| a.with_personal_mode(true))
                };
            let make_owner_access = || -> Option<AccessContext> {
                let grant = at.to_bits().max(1);
                let scopes = vec![
                    TrustedScope::device_grant("test-dev-a", grant).ok()?,
                    TrustedScope::device_grant("test-dev-b", grant).ok()?,
                    TrustedScope::calibrated_person(&PersonScope::candidate(
                        "test-person-1",
                        1,
                        1,
                    )?)
                    .ok()?,
                    TrustedScope::calibrated_person(&PersonScope::candidate(
                        "test-person-2",
                        1,
                        1,
                    )?)
                    .ok()?,
                ];
                Some(AccessContext::desktop_private(scopes))
            };

            let dev_a_content = "测试隔离偏好：平时雕刻优先使用三毫米椴木胶合板";
            let person_1_content = "测试人物偏好：每次讲解工艺参数时先说核心结论";
            let dev_a_query = "平时雕刻常用什么三毫米椴木胶合板";
            let person_1_query = "讲解工艺参数怎么说核心结论";

            let mut dev_a_row: Option<(String, i64)> = None;
            let mut person_1_row: Option<(String, i64)> = None;

            if check_cancel() {
                cancelled_midway = true;
            } else if let Some(owner) = make_owner_access() {
                // Step 2: 写入（设备 A + 说话人 1）
                let s2_start = Instant::now();
                let dev_draft = MemoryDraft {
                    scope: ScopeKey::new(ScopeKind::Device, "test-dev-a").unwrap(),
                    category: Category::Preference,
                    content: dev_a_content.into(),
                    verification: Verification::Confirmed,
                    source: Source::new(SourceKind::UserEdit, None).unwrap(),
                    applicability: None,
                    expires_at: None,
                };
                let person_draft = MemoryDraft {
                    scope: ScopeKey::new(ScopeKind::Person, "test-person-1").unwrap(),
                    category: Category::Preference,
                    content: person_1_content.into(),
                    verification: Verification::Confirmed,
                    source: Source::new(SourceKind::UserEdit, None).unwrap(),
                    applicability: None,
                    expires_at: None,
                };
                let w1 = temp_ctx.service.create(&owner, dev_draft, at);
                let w2 = temp_ctx.service.create(&owner, person_draft, at);
                if let Ok(r) = &w1 {
                    dev_a_row = Some((r.id.clone(), r.revision));
                }
                if let Ok(r) = &w2 {
                    person_1_row = Some((r.id.clone(), r.revision));
                }
                let s2_ok = w1.is_ok() && w2.is_ok();
                all_ok &= s2_ok;
                steps.push(json!({
                    "key": "write",
                    "ok": s2_ok,
                    "elapsed_ms": s2_start.elapsed().as_millis() as u64,
                    "device_written": w1.is_ok(),
                    "person_written": w2.is_ok(),
                }));

                // Step 3: 能想起（设备 A 召回设备记忆 + 说话人 1 召回个人记忆）
                if check_cancel() {
                    cancelled_midway = true;
                } else {
                    let s3_start = Instant::now();
                    let dev_a_tool = ToolContext {
                        device_id: "test-dev-a".into(),
                        session_id: "sess-a".into(),
                        requested_at: Instant::now(),
                    };
                    let person_1_cand = PersonScope::candidate("test-person-1", 1, 1).unwrap();
                    let (dev_recalled, person_recalled) = crate::block_on(async {
                        // 在非个人模式下测设备记忆召回，并经 ContextRetriever 真实检索
                        let dev_access_non_personal =
                            TrustedScope::device_grant("test-dev-a", at.to_bits().max(1))
                                .ok()
                                .and_then(|s| AccessContext::voice(s, None, None).ok());
                        let d_hit = match dev_access_non_personal {
                            Some(acc) => temp_ctx
                                .retriever
                                .retrieve_candidates(acc, dev_a_query, None)
                                .await
                                .is_some_and(|c| {
                                    c.memory_hits
                                        .iter()
                                        .any(|(m, _)| m.content.contains("三毫米椴木胶合板"))
                                        || c.always_preferences
                                            .iter()
                                            .any(|m| m.content.contains("三毫米椴木胶合板"))
                                }),
                            None => false,
                        };
                        let p_hit = match retrieval_hook
                            .access
                            .access(&dev_a_tool, Some(&person_1_cand))
                        {
                            Some((acc, app)) => retrieval_hook
                                .retriever
                                .retrieve_candidates(acc, person_1_query, app)
                                .await
                                .is_some_and(|c| {
                                    c.memory_hits
                                        .iter()
                                        .any(|(m, _)| m.content.contains("先说核心结论"))
                                        || c.always_preferences
                                            .iter()
                                            .any(|m| m.content.contains("先说核心结论"))
                                }),
                            None => false,
                        };
                        (d_hit, p_hit)
                    });
                    let s3_ok = dev_recalled && person_recalled;
                    all_ok &= s3_ok;
                    steps.push(json!({
                        "key": "recall",
                        "ok": s3_ok,
                        "elapsed_ms": s3_start.elapsed().as_millis() as u64,
                        "device_recalled": dev_recalled,
                        "person_recalled": person_recalled,
                    }));
                }

                // Step 4: 隔离（换一个设备 / 换一个人想不起）
                if !cancelled_midway && !check_cancel() {
                    let s4_start = Instant::now();
                    let dev_a_tool = ToolContext {
                        device_id: "test-dev-a".into(),
                        session_id: "sess-a".into(),
                        requested_at: Instant::now(),
                    };
                    let person_2_cand = PersonScope::candidate("test-person-2", 1, 1).unwrap();
                    let (other_device_isolated, other_person_isolated) = crate::block_on(async {
                        // 设备 B 检索设备 A 的记忆 -> 必须 0 命中
                        let dev_b_access =
                            TrustedScope::device_grant("test-dev-b", at.to_bits().max(1))
                                .ok()
                                .and_then(|s| AccessContext::voice(s, None, None).ok());
                        let dev_b_sees_a = match dev_b_access {
                            Some(acc) => temp_ctx
                                .retriever
                                .retrieve_candidates(acc, dev_a_query, None)
                                .await
                                .is_some_and(|c| {
                                    c.memory_hits
                                        .iter()
                                        .any(|(m, _)| m.content.contains("三毫米椴木胶合板"))
                                        || c.always_preferences
                                            .iter()
                                            .any(|m| m.content.contains("三毫米椴木胶合板"))
                                }),
                            None => true,
                        };
                        // 同一台设备 A 上换说话人 2 检索说话人 1 的人物记忆 -> 必须 0 命中
                        let person_2_sees_1 = match retrieval_hook
                            .access
                            .access(&dev_a_tool, Some(&person_2_cand))
                        {
                            Some((acc, app)) => retrieval_hook
                                .retriever
                                .retrieve_candidates(acc, person_1_query, app)
                                .await
                                .is_some_and(|c| {
                                    c.memory_hits
                                        .iter()
                                        .any(|(m, _)| m.content.contains("先说核心结论"))
                                        || c.always_preferences
                                            .iter()
                                            .any(|m| m.content.contains("先说核心结论"))
                                }),
                            None => true,
                        };
                        (!dev_b_sees_a, !person_2_sees_1)
                    });
                    let s4_ok = other_device_isolated && other_person_isolated;
                    all_ok &= s4_ok;
                    steps.push(json!({
                        "key": "isolation",
                        "ok": s4_ok,
                        "elapsed_ms": s4_start.elapsed().as_millis() as u64,
                        "other_device_isolated": other_device_isolated,
                        "other_person_isolated": other_person_isolated,
                    }));
                } else {
                    cancelled_midway = true;
                }

                // Step 5: 删除后再也想不起
                if !cancelled_midway && !check_cancel() {
                    let s5_start = Instant::now();
                    let del_dev_ok = dev_a_row.as_ref().is_some_and(|(id, rev)| {
                        temp_ctx.service.delete(&owner, id, *rev, at + 1.0).is_ok()
                    });
                    let del_person_ok = person_1_row.as_ref().is_some_and(|(id, rev)| {
                        temp_ctx.service.delete(&owner, id, *rev, at + 1.0).is_ok()
                    });
                    let dev_a_tool = ToolContext {
                        device_id: "test-dev-a".into(),
                        session_id: "sess-a".into(),
                        requested_at: Instant::now(),
                    };
                    let person_1_cand = PersonScope::candidate("test-person-1", 1, 1).unwrap();
                    let (dev_forgotten, person_forgotten) = crate::block_on(async {
                        let dev_access_non_personal =
                            TrustedScope::device_grant("test-dev-a", at.to_bits().max(1))
                                .ok()
                                .and_then(|s| AccessContext::voice(s, None, None).ok());
                        let d_still = match dev_access_non_personal {
                            Some(acc) => temp_ctx
                                .retriever
                                .retrieve_candidates(acc, dev_a_query, None)
                                .await
                                .is_some_and(|c| {
                                    c.memory_hits
                                        .iter()
                                        .any(|(m, _)| m.content.contains("三毫米椴木胶合板"))
                                        || c.always_preferences
                                            .iter()
                                            .any(|m| m.content.contains("三毫米椴木胶合板"))
                                }),
                            None => true,
                        };
                        let p_still = match retrieval_hook
                            .access
                            .access(&dev_a_tool, Some(&person_1_cand))
                        {
                            Some((acc, app)) => retrieval_hook
                                .retriever
                                .retrieve_candidates(acc, person_1_query, app)
                                .await
                                .is_some_and(|c| {
                                    c.memory_hits
                                        .iter()
                                        .any(|(m, _)| m.content.contains("先说核心结论"))
                                        || c.always_preferences
                                            .iter()
                                            .any(|m| m.content.contains("先说核心结论"))
                                }),
                            None => true,
                        };
                        (!d_still, !p_still)
                    });
                    let s5_ok = del_dev_ok && del_person_ok && dev_forgotten && person_forgotten;
                    all_ok &= s5_ok;
                    steps.push(json!({
                        "key": "delete_and_forget",
                        "ok": s5_ok,
                        "elapsed_ms": s5_start.elapsed().as_millis() as u64,
                        "device_deleted_and_forgotten": del_dev_ok && dev_forgotten,
                        "person_deleted_and_forgotten": del_person_ok && person_forgotten,
                    }));
                } else {
                    cancelled_midway = true;
                }

                // Step 6 (可选): extract=true，用当前配置大模型从固定测试对话真实提取并写进临时库验证
                if !cancelled_midway
                    && let Some((url, api_key, model, provider_name, _, _)) = extract_llm_plan
                {
                    if check_cancel() {
                        cancelled_midway = true;
                    } else {
                        // 复核账本未发生并发变更
                        let current_rev = self.host.db.lock().ok().and_then(|db| {
                            read_registry_snapshot(&db)
                                .ok()
                                .map(|s| s.registry_revision)
                        });
                        if current_rev != expected_rev {
                            drop(temp_ctx);
                            drop(temp_db);
                            let _ = temp_dir.close();
                            return Err(DebugApiReject::new(
                                409,
                                "config_changed",
                                "执行提取前供应商账本发生变更，已中止本次记忆提取测试",
                                "请重新发起测试。",
                                true,
                            ));
                        }
                        let s6_start = Instant::now();
                        let llm_res = OpenAiLlm::new(&url, &api_key, &model)
                            .and_then(OpenAiLlm::without_any_retries);
                        match llm_res {
                            Err(err) => {
                                all_ok = false;
                                let msg = scrub_and_truncate_debug_text(&err.to_string(), 200);
                                steps.push(json!({
                                    "key": "extract",
                                    "ok": false,
                                    "elapsed_ms": s6_start.elapsed().as_millis() as u64,
                                    "test_input_marked": true,
                                    "extracted_count": 0,
                                    "recalled": false,
                                    "isolated": false,
                                    "error": msg,
                                }));
                                extract_summary = json!({
                                    "attempted": true,
                                    "ok": false,
                                    "test_input_marked": true,
                                    "provider_name": provider_name,
                                    "model_id": model,
                                    "extracted_count": 0,
                                    "error": msg,
                                });
                            }
                            Ok(llm) => {
                                let llm_arc: Arc<dyn moss_voice_providers::Llm> = Arc::new(llm);
                                let history = vec![
                                    ChatMessage::user(MEMORY_EXTRACT_TEST_USER_UTTERANCE),
                                    ChatMessage::assistant(MEMORY_EXTRACT_TEST_ASSISTANT_REPLY),
                                ];
                                let extract_access =
                                    make_voice_access("test-dev-a", Some("test-person-1")).unwrap();
                                let outcome =
                                    crate::block_on(temp_ctx.extractor.extract_once_for_test(
                                        extract_access,
                                        None,
                                        &history,
                                        llm_arc,
                                        cancel_rx.clone(),
                                    ));
                                if outcome.cancelled {
                                    cancelled_midway = true;
                                } else {
                                    let extracted_count = outcome.added_ids.len();
                                    let mut extracted_recalled = false;
                                    let mut extracted_isolated = false;
                                    if extracted_count > 0 {
                                        let rows = temp_ctx
                                            .service
                                            .list(
                                                &owner,
                                                &ScopeKey::new(ScopeKind::Person, "test-person-1")
                                                    .unwrap(),
                                                now(),
                                            )
                                            .unwrap_or_default();
                                        let extracted_rows: Vec<_> = rows
                                            .into_iter()
                                            .filter(|r| outcome.added_ids.contains(&r.id))
                                            .collect();
                                        if let Some(first) = extracted_rows.first() {
                                            let q = fast_query(&first.content);
                                            if let Some(ref sq) = q {
                                                let p1_acc = make_voice_access(
                                                    "test-dev-a",
                                                    Some("test-person-1"),
                                                )
                                                .unwrap();
                                                let p2_acc = make_voice_access(
                                                    "test-dev-a",
                                                    Some("test-person-2"),
                                                )
                                                .unwrap();
                                                extracted_recalled = temp_ctx
                                                    .service
                                                    .search(&p1_acc, sq, None, now())
                                                    .is_ok_and(|hits| {
                                                        hits.iter().any(|(m, _)| m.id == first.id)
                                                    });
                                                extracted_isolated = temp_ctx
                                                    .service
                                                    .search(&p2_acc, sq, None, now())
                                                    .is_ok_and(|hits| {
                                                        !hits.iter().any(|(m, _)| m.id == first.id)
                                                    });
                                            }
                                        }
                                    }
                                    let s6_ok = outcome.error.is_none()
                                        && extracted_count > 0
                                        && extracted_recalled
                                        && extracted_isolated;
                                    all_ok &= s6_ok;
                                    let err_msg = outcome
                                        .error
                                        .as_deref()
                                        .map(|e| scrub_and_truncate_debug_text(e, 200))
                                        .or_else(|| {
                                            (extracted_count == 0).then(|| {
                                                "大模型未从固定测试对话中提取出有效记忆候选"
                                                    .to_owned()
                                            })
                                        });
                                    let skipped_reasons: Vec<String> = outcome
                                        .skipped
                                        .iter()
                                        .map(|s| format!("{}:{}", s.op, s.reason))
                                        .collect();
                                    steps.push(json!({
                                        "key": "extract",
                                        "ok": s6_ok,
                                        "elapsed_ms": s6_start.elapsed().as_millis() as u64,
                                        "llm_ms": outcome.llm_ms,
                                        "test_input_marked": true,
                                        "extracted_count": extracted_count,
                                        "recalled": extracted_recalled,
                                        "isolated": extracted_isolated,
                                        "skipped": skipped_reasons,
                                        "error": err_msg,
                                    }));
                                    extract_summary = json!({
                                        "attempted": true,
                                        "ok": s6_ok,
                                        "test_input_marked": true,
                                        "provider_name": provider_name,
                                        "model_id": model,
                                        "llm_ms": outcome.llm_ms,
                                        "extracted_count": extracted_count,
                                        "recalled": extracted_recalled,
                                        "isolated": extracted_isolated,
                                        "error": err_msg,
                                    });
                                }
                            }
                        }
                    }
                }
            } else {
                all_ok = false;
            }

            // 显式释放数据库句柄，确保 Windows 上可以干净删除临时库文件
            drop(retrieval_hook);
            drop(temp_ctx);
            drop(temp_db);
        }

        // 显式关闭并彻底删除临时目录（出错、取消亦必须清理）
        let close_ok = temp_dir.close().is_ok();
        if !close_ok && temp_root.exists() {
            let _ = std::fs::remove_dir_all(&temp_root);
        }
        let temp_db_cleaned = !temp_root.exists();
        if !temp_db_cleaned {
            all_ok = false;
        }

        if cancelled_midway {
            return Err(DebugApiReject::new(
                409,
                "test_cancelled",
                "长期记忆测试已取消（临时测试库已清理）",
                "如需测试请重新发起。",
                false,
            ));
        }

        Ok(json!({
            "ok": all_ok,
            "total_ms": total_started.elapsed().as_millis() as u64,
            "temp_db_cleaned": temp_db_cleaned,
            "formal_store": formal_store,
            "steps": steps,
            "extract": extract_summary,
            "quota": quota_after,
        }))
    }

    // ---------- Manifest 汇总（供 /debug/v1/manifest 与 doctor 精准报告缺什么） ----------

    pub(super) fn build_senses_manifest(&self) -> (Vec<Value>, Value) {
        let settings = self.settings();

        // 1. 摄像头只读状态（绝不弹系统权限框）
        let vc = &settings.builtin_vision.voice_cameras;
        let usb = self.probe_debug_usb_camera(vc);
        let lan = self.probe_debug_lan_camera(vc);
        let cam_ready = !usb.builtin_blocked && (usb.ready || lan.ready);
        let (cam_unavail, cam_next) = if cam_ready {
            (None, None)
        } else {
            match self.resolve_debug_camera_source("auto", vc) {
                Ok(_) => (None, None),
                Err(reject) => (Some(reject.message), Some(reject.next_step)),
            }
        };
        let vision_summary = match self.resolve_debug_vision_plan(&settings) {
            Ok(ResolvedVisionPlan::Local { model }) => json!({
                "ready": true,
                "source_kind": "local",
                "model_id": model,
                "may_bill": "no",
                "reserve": 0,
                "reason": Value::Null,
            }),
            Ok(ResolvedVisionPlan::Remote {
                source_kind,
                model,
                may_bill,
                reserve,
                ..
            }) => json!({
                "ready": true,
                "source_kind": source_kind,
                "model_id": model,
                "may_bill": may_bill,
                "reserve": reserve,
                "reason": Value::Null,
            }),
            Err(reject) => json!({
                "ready": false,
                "source_kind": "unconfigured",
                "model_id": Value::Null,
                "may_bill": "no",
                "reserve": 0,
                "reason": reject.message,
            }),
        };
        let view_grant = self.debug_camera_view_grant_status();

        // 2. 声纹只读状态（绝不泄姓名/标识/向量）
        let speaker_model_installed = self.models.path_if_installed(SPEAKER_MODEL).is_some();
        let templates = self
            .host
            .db
            .lock()
            .ok()
            .and_then(|db| db.native_voice_speaker_templates().ok())
            .unwrap_or_default();
        let people_count = templates.len();
        let in_memory_clips_ready = people_count >= CALIBRATION_MIN_PEOPLE
            && self.speaker_backend.tests.lock().ok().is_some_and(|tests| {
                templates.iter().all(|t| {
                    tests
                        .get(&t.id)
                        .is_some_and(|c| c.len() >= CALIBRATION_MIN_CLIPS)
                })
            });
        let valid_cal = self.identity.valid_calibration();
        let has_any_cal = self
            .identity
            .calibration
            .lock()
            .ok()
            .and_then(|c| c.clone())
            .is_some();
        let calibration_state = if valid_cal.is_some() {
            "valid"
        } else if has_any_cal {
            "stale"
        } else {
            "none"
        };
        let speaker_live_ready = speaker_model_installed && in_memory_clips_ready;
        let (speaker_unavail, speaker_next): (Option<String>, Option<String>) =
            if !speaker_model_installed {
                (
                    Some(format!("声纹模型（{SPEAKER_MODEL}）尚未下载安装")),
                    Some("请在 MOSS 桌面端「语音中心 › 本地模型」下载并安装声纹模型。".into()),
                )
            } else if people_count < CALIBRATION_MIN_PEOPLE {
                (
                    Some(format!(
                        "已登记声纹人数不足：当前 {} 人，至少需要 {} 人（还差 {} 人）",
                        people_count,
                        CALIBRATION_MIN_PEOPLE,
                        CALIBRATION_MIN_PEOPLE - people_count
                    )),
                    Some(
                        "请在 MOSS 桌面端「语音中心 › 隐私与家居 › 声纹识别」登记至少 2 人的声纹。"
                            .into(),
                    ),
                )
            } else if in_memory_clips_ready {
                (None, None)
            } else if calibration_state == "valid" {
                (
                Some("已有上次标定结果，但 MOSS 不持久化测试音向量；当前无内存测试音，调用只会返回上次标定保存结果，不算本次实测通过".into()),
                Some("如需本次实测，请在 MOSS 桌面端「语音中心 › 隐私与家居 › 声纹识别」为每人各录满 3 段测试音后再运行。".into()),
            )
            } else {
                let missing_clips_hint = self
                    .speaker_backend
                    .tests
                    .lock()
                    .ok()
                    .map(|tests| {
                        templates
                            .iter()
                            .enumerate()
                            .filter_map(|(idx, t)| {
                                let c = tests.get(&t.id).map_or(0, Vec::len);
                                (c < CALIBRATION_MIN_CLIPS).then(|| {
                                    format!(
                                        "第 {} 人还差 {} 段",
                                        idx + 1,
                                        CALIBRATION_MIN_CLIPS - c
                                    )
                                })
                            })
                            .collect::<Vec<_>>()
                            .join("、")
                    })
                    .unwrap_or_default();
                (
                Some(if calibration_state == "stale" {
                    format!("登记名单已变导致上次标定失效，且测试音不足（{missing_clips_hint}）")
                } else {
                    format!("尚未完成声纹标定，且每人测试音不足（{missing_clips_hint}）")
                }),
                Some("请在 MOSS 桌面端「语音中心 › 隐私与家居 › 声纹识别」为每位已登记说话人各录满 3 段测试音。".into()),
            )
            };

        // 3. 长期记忆只读状态
        let extract_llm_summary = match self.resolve_debug_memory_extract_llm(&settings) {
            Ok((_, _, model, _, may_bill, reserve)) => json!({
                "ready": true,
                "model_id": model,
                "may_bill": may_bill,
                "reserve": reserve,
                "reason": Value::Null,
            }),
            Err(reject) => json!({
                "ready": false,
                "model_id": Value::Null,
                "may_bill": "no",
                "reserve": 0,
                "reason": reject.message,
            }),
        };

        let entries = vec![
            json!({
                "id": "camera.capture",
                "domain": "camera",
                "method": "POST",
                "path": "/debug/v1/camera/capture",
                "risk": "real_device",
                "may_bill": "no",
                "reserve": 0,
                "available": cam_ready,
                "unavailable_reason": cam_unavail,
                "next_step": cam_next,
            }),
            json!({
                "id": "voice.speaker",
                "domain": "voice",
                "method": "POST",
                "path": "/debug/v1/speaker/check",
                "risk": "safe",
                "may_bill": "no",
                "reserve": 0,
                "available": speaker_live_ready,
                "unavailable_reason": speaker_unavail,
                "next_step": speaker_next,
            }),
            json!({
                "id": "voice.memory",
                "domain": "voice",
                "method": "POST",
                "path": "/debug/v1/memory/check",
                "risk": "safe",
                "may_bill": "no",
                "reserve": 0,
                "available": true,
                "unavailable_reason": Value::Null,
                "next_step": Value::Null,
            }),
        ];

        let snapshot = json!({
            "camera": {
                "ready": cam_ready,
                "usb": {
                    "enabled": usb.enabled,
                    "bound": usb.bound,
                    "permission": permission_str(usb.permission),
                    "connected_external": usb.connected_external,
                    "builtin_blocked": usb.builtin_blocked,
                    "ready": usb.ready,
                    "reason": usb.reason,
                },
                "lan": {
                    "enabled": lan.enabled,
                    "configured": lan.configured,
                    "ready": lan.ready,
                    "reason": lan.reason,
                },
                "view_grant": view_grant,
                "vision": vision_summary,
                "unavailable_reason": cam_unavail,
                "next_step": cam_next,
            },
            "speaker": {
                "ready": speaker_live_ready,
                "model_installed": speaker_model_installed,
                "people_count": people_count,
                "min_people": CALIBRATION_MIN_PEOPLE,
                "min_clips": CALIBRATION_MIN_CLIPS,
                "in_memory_clips_ready": in_memory_clips_ready,
                "calibration_state": calibration_state,
                "test_clips_persisted": false,
                "unavailable_reason": speaker_unavail,
                "next_step": speaker_next,
            },
            "memory": {
                "ready": true,
                "formal_retrieval_enabled": settings.builtin_context.retrieval,
                "formal_extraction_enabled": settings.builtin_context.extraction,
                "extract_llm": extract_llm_summary,
            },
        });

        (entries, snapshot)
    }
}

/// 纯内存逐人计算匿名统计（只用「第 k 人」序号，绝不暴露姓名、数据库 id 或向量）。
fn compute_anonymous_per_person_stats(
    templates: &[SpeakerTemplate],
    clips_by_id: &HashMap<String, Vec<Vec<f32>>>,
    threshold: f32,
    margin: f32,
) -> Vec<Value> {
    let unit = |v: &[f32]| -> Option<Vec<f32>> {
        if v.len() != 192 || v.iter().any(|x| !x.is_finite()) {
            return None;
        }
        let norm = v.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>().sqrt();
        (norm.is_finite() && norm > 1e-8)
            .then(|| v.iter().map(|x| (f64::from(*x) / norm) as f32).collect())
    };
    let norm_templates: Vec<(&str, Vec<f32>)> = templates
        .iter()
        .filter_map(|t| unit(&t.embedding).map(|u| (t.id.as_str(), u)))
        .collect();

    templates
        .iter()
        .enumerate()
        .map(|(idx, t)| {
            let clips = clips_by_id.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
            let mut genuine_accepted = 0usize;
            let mut false_accepts = 0usize;
            for clip in clips {
                let Some(vec_u) = unit(clip) else {
                    continue;
                };
                let mut scores: Vec<(&str, f32)> = norm_templates
                    .iter()
                    .map(|(id, emb)| {
                        let s = vec_u
                            .iter()
                            .zip(emb)
                            .map(|(a, b)| a * b)
                            .sum::<f32>()
                            .clamp(-1.0, 1.0);
                        (*id, s)
                    })
                    .collect();
                scores.sort_by(|a, b| b.1.total_cmp(&a.1));
                if let Some((top_id, top)) = scores.first().copied() {
                    let second = scores.get(1).map_or(-1.0, |s| s.1);
                    if top >= threshold && top - second >= margin {
                        if top_id == t.id.as_str() {
                            genuine_accepted += 1;
                        } else {
                            false_accepts += 1;
                        }
                    }
                }
            }
            json!({
                "label": format!("第 {} 人", idx + 1),
                "test_clips": clips.len(),
                "genuine_trials": clips.len(),
                "genuine_accepted": genuine_accepted,
                "false_accepts": false_accepts,
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "ai_test_senses_tests.rs"]
mod senses_tests;
