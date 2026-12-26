//! 本机 AI 调试入口三大感知与记忆真实测试接口（位于第 4 层语音宿主 `moss-voice-host`）：
//! - `POST /debug/v1/camera/capture`：真实外置 USB / 局域网摄像头拍照、像素质量评估与可选识图；
//! - `POST /debug/v1/speaker/check`：声纹只读核验（内存重算或如实返回上次标定结果，绝不写库、绝不授权）；
//! - `POST /debug/v1/memory/check`：临时目录新库真实迁移/写入/检索/隔离/删除与可选真实提取，正式库纯只读。
//!
//! 全部经由 `ai_test.rs` 的 `VerifiedDebugBytes` 与 `DebugTestSession` 公共入口统一完成令牌代次核对、
//! 单飞锁、激光/对话互斥、取消登记与配额预扣。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use laser_runtime::provider_registry::{SlotBindingInspection, verify_provider_outbound_target};
use moss_ai_protocol::catalog::resolve_slot_effective_url;
use moss_ai_protocol::registry::ModelSlotKind;
use moss_local_camera::CameraPermission;
use moss_voice::settings::{VoiceCameraDefault, VoiceCameraSource};
use moss_voice_providers::ChatMessage;
use moss_voice_providers::openai::OpenAiLlm;
use moss_voice_providers::vision::{OpenAiVision, VisionFailure, VisionProvider};
use moss_voice_server::context::retrieve::{ContextRetriever, fast_query};
use moss_voice_server::context::service::ContextService;
use moss_voice_server::context::{
    AccessContext, Category, MemoryDraft, ScopeKey, ScopeKind, Source, SourceKind, TrustedScope,
    Verification,
};
use moss_voice_server::debug_api::DebugAuthGrant;
use moss_voice_server::person_context::{
    CALIBRATION_MIN_CLIPS, CALIBRATION_MIN_PEOPLE, CalibrationSample, PersonScope, SpeakerTemplate,
    calibrate, classify_template_scores, normalize_embedding_192,
    score_embedding_against_templates,
};
use moss_voice_server::{HostCameraKind, LAN_CAPTURE_TIMEOUT, ToolContext, USB_CAPTURE_TIMEOUT};
use serde::Deserialize;
use serde_json::{Value, json};

use super::ai_test::{
    CancelOnDrop, DebugApiReject, DebugTestSession, HostAiTestState, VerifiedDebugBytes,
    scrub_and_truncate_debug_text, slot_may_bill_and_reserve, token_fingerprint_hex,
    url_is_loopback,
};
use super::*;

/// 桌面主窗口「允许 AI 看下一张照片」一次性许可有效期（5 分钟）。
pub(super) const CAMERA_VIEW_GRANT_TTL_SECS: u64 = 300;
const MAX_CAMERA_QUESTION_CHARS: usize = 200;
const DEFAULT_CAMERA_DESCRIBE_QUESTION: &str = "请简洁描述画面里的主要物体、文字和光线情况。";
const TEMP_CLEANUP_RETRY_BUDGET: Duration = Duration::from_millis(1000);
const TEMP_CLEANUP_RETRY_STEP: Duration = Duration::from_millis(20);

// ---------- 画面质量阈值常量与依据 ----------
//
// 1. `MIN_VALID_EDGE = 16`：至少 16×16 像素，过滤异常截断或占位小图。
// 2. `MIN_MEAN_LUMA = 12.0`、`DARK_PIXEL_LEVEL = 16`（ITU-R BT.601 黑电平 16/255）、
//    `DARK_MAX_LUMA_STDDEV = 12.0` 与 `DARK_WATERMARK_MIN_DARK_RATIO = 0.98`：
//    平均亮度低时，满足“标准差 < 12”（纯黑/低对比暗场）或“暗像素占比 >= 98%”（镜头被遮挡但
//    画面角落带有约 0.5%～1% 时间/台标白字水印，其标准差可达 ~18）任一条即判全黑；
//    暗背景加约 4% 亮物体（暗像素占比 < 98% 且标准差 >> 12）则正常通过。
// 3. `MIN_LUMA_STDDEV = 3.0` 与 `MIN_LAPLACIAN_FOR_LOW_STDDEV = 1.5`：
//    纯色/白屏/过曝或紧贴遮挡的标准差通常 < 2.0、4-邻域拉普拉斯方差（Pech-Pacheco et al., 2000）接近 0。
// 4. `LOW_SHARPNESS_WARNING_LAPLACIAN = 15.0`：有对比但边缘梯度偏低时仅给非阻断对焦提示。
const MIN_VALID_EDGE: u32 = 16;
const MIN_MEAN_LUMA: f64 = 12.0;
const LOW_LUMA_WITH_DARK_RATIO: f64 = 18.0;
const DARK_PIXEL_LEVEL: u8 = 16;
const MAX_DARK_RATIO_WITH_LOW_LUMA: f64 = 0.95;
const DARK_MAX_LUMA_STDDEV: f64 = 12.0;
const DARK_WATERMARK_MIN_DARK_RATIO: f64 = 0.98;
const MIN_LUMA_STDDEV: f64 = 3.0;
const LOW_STDDEV_WITH_FLAT_LAPLACIAN: f64 = 5.0;
const MIN_LAPLACIAN_FOR_LOW_STDDEV: f64 = 1.5;
const OVEREXPOSED_MEAN_LUMA: f64 = 243.0;
const LOW_SHARPNESS_WARNING_LAPLACIAN: f64 = 15.0;

/// 长期记忆 `extract: true` 使用的固定测试输入（明确标注为测试输入，不触碰任何真实用户对话）。
pub(super) const MEMORY_EXTRACT_TEST_USER_UTTERANCE: &str = "【测试输入】请记住我的两个长期习惯：我平时雕刻最常用三毫米椴木胶合板，而且以后回答尽量简短先说结论。";
const MEMORY_EXTRACT_TEST_ASSISTANT_REPLY: &str = "好的，我已记下这段测试输入里的两条长期习惯。";

/// 跨平台独占临时目录守卫（零新增生产依赖：`getrandom` 随机后缀 + `create_dir` 原子创建 + Unix `0700`）。
/// 只有确认彻底删净（`!path.exists()`）后才标记 `cleaned = true` 解除 `Drop`；删失败时不解除 `Drop`，析构时再补删。
struct IsolatedTempDir {
    path: PathBuf,
    cleaned: bool,
    #[cfg(test)]
    remove_override: Option<Arc<dyn Fn(&Path) -> std::io::Result<()> + Send + Sync>>,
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
                    return Ok(Self {
                        path: candidate,
                        cleaned: false,
                        #[cfg(test)]
                        remove_override: None,
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(format!("创建临时目录失败：{err}")),
            }
        }
        Err("多次尝试仍无法创建唯一临时目录".into())
    }

    #[cfg(test)]
    fn with_remove_override(
        mut self,
        ov: Option<Arc<dyn Fn(&Path) -> std::io::Result<()> + Send + Sync>>,
    ) -> Self {
        self.remove_override = ov;
        self
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn try_remove_once(&self) -> std::io::Result<()> {
        #[cfg(test)]
        if let Some(ref ov) = self.remove_override {
            return ov(&self.path);
        }
        if self.path.exists() {
            std::fs::remove_dir_all(&self.path)
        } else {
            Ok(())
        }
    }

    /// 先等待超时后的后台临时库任务释放句柄，再限时重试删除目录（应对 Windows 句柄释放延迟）；
    /// 仅在确认无残留句柄且目录不再存在时才解除 `Drop`，删除失败时保留 `Drop` 以便析构补删。
    fn cleanup_with_retry(
        &mut self,
        budget: Duration,
        db_holder: Option<&std::sync::Weak<Mutex<laser_runtime::RuntimeDb>>>,
    ) -> bool {
        if self.cleaned {
            return true;
        }
        let deadline = Instant::now() + budget;
        if let Some(weak) = db_holder {
            while weak.strong_count() > 0 && Instant::now() < deadline {
                std::thread::sleep(TEMP_CLEANUP_RETRY_STEP);
            }
        }
        loop {
            let released = db_holder.is_none_or(|w| w.strong_count() == 0);
            if released && self.try_remove_once().is_ok() && !self.path.exists() {
                self.cleaned = true;
                return true;
            }
            if Instant::now() >= deadline {
                if !released {
                    let _ = self.try_remove_once();
                }
                return false;
            }
            std::thread::sleep(TEMP_CLEANUP_RETRY_STEP);
        }
    }
}

impl Drop for IsolatedTempDir {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = self.try_remove_once();
            if !self.path.exists() {
                self.cleaned = true;
            }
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

#[derive(PartialEq)]
enum DebugCameraSource {
    Usb(String),
    Lan(u64),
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
                "dark_max_luma_stddev": DARK_MAX_LUMA_STDDEV,
                "dark_watermark_min_dark_ratio": DARK_WATERMARK_MIN_DARK_RATIO,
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
    let luma_stddev = (sum_y2 / total_pixels - mean_luma * mean_luma)
        .max(0.0)
        .sqrt();
    let dark_pixel_ratio = (dark_count as f64) / total_pixels;

    let (width, height) = (w as usize, h as usize);
    let mut lap_sum = 0.0_f64;
    let mut lap_sum2 = 0.0_f64;
    let mut lap_n = 0u64;
    for y in 1..(height - 1) {
        let (row, up, down) = (y * width, (y - 1) * width, (y + 1) * width);
        for x in 1..(width - 1) {
            let lap = i32::from(raw[up + x])
                + i32::from(raw[down + x])
                + i32::from(raw[row + x - 1])
                + i32::from(raw[row + x + 1])
                - 4 * i32::from(raw[row + x]);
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

    // 平均亮度低时，满足“明暗差低于 12”或“暗像素占比 >= 98%（防时间/台标白字水印绕过）”任一条即判全黑；
    // 暗背景加亮物体（如约 4% 亮斑、明暗差高且暗像素 < 98%）正常通过。
    let is_low_luma = mean_luma < MIN_MEAN_LUMA
        || (mean_luma < LOW_LUMA_WITH_DARK_RATIO
            && dark_pixel_ratio >= MAX_DARK_RATIO_WITH_LOW_LUMA);
    let is_near_black = is_low_luma
        && (luma_stddev < DARK_MAX_LUMA_STDDEV
            || dark_pixel_ratio >= DARK_WATERMARK_MIN_DARK_RATIO);
    if is_near_black {
        return FrameQualityReport {
            ok: false,
            status: "too_dark",
            mean_luma,
            luma_stddev,
            dark_pixel_ratio,
            sharpness_laplacian_var,
            reason: Some(format!(
                "画面近乎全黑（平均亮度 {:.1}/255，明暗差 {:.2}，暗像素占比 {:.1}%），可能镜头被遮挡、镜头盖未打开或环境无光",
                mean_luma,
                luma_stddev,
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
            let (flag_bg, done_bg) = (flag.clone(), done.clone());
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

#[derive(Debug, Clone, PartialEq, Eq)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedMemoryExtractPlan {
    source_kind: &'static str,
    url: String,
    api_key: String,
    model: String,
    provider_name: Option<String>,
    may_bill: &'static str,
    reserve: u32,
}

enum MemoryTempOutcome {
    Completed {
        all_ok: bool,
        steps: Vec<Value>,
        extract_summary: Value,
    },
    Cancelled,
    ConfigChanged,
    Rejected(DebugApiReject),
    MigrateFailed(String),
}

// ---------- Axum 路由入口（统一经 VerifiedDebugBytes 核对令牌代次） ----------

pub(super) async fn post_camera_capture(
    State(state): State<HostAiTestState>,
    verified: VerifiedDebugBytes,
) -> Response {
    let builtin = match state.upgrade() {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let req: DebugCameraCaptureRequest = if verified.bytes.is_empty() {
        DebugCameraCaptureRequest {
            source: None,
            include_image: false,
            describe: false,
            question: None,
            accept_cost: false,
        }
    } else {
        match serde_json::from_slice(&verified.bytes) {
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
        builtin.execute_debug_camera_capture(verified.auth, req, cancel_tx, cancel_rx)
    })
    .await
    {
        Ok(Ok(response)) => response,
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
    if !verified.bytes.is_empty()
        && let Err(err) = serde_json::from_slice::<DebugSpeakerCheckRequest>(&verified.bytes)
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
        builtin.execute_debug_speaker_check(verified.auth, cancel_tx, cancel_rx)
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
    let req: DebugMemoryCheckRequest = if verified.bytes.is_empty() {
        DebugMemoryCheckRequest {
            extract: false,
            accept_cost: false,
        }
    } else {
        match serde_json::from_slice(&verified.bytes) {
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
        builtin.execute_debug_memory_check(verified.auth, req, cancel_tx, cancel_rx)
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
        if snap.expires_at <= unix_now_secs() {
            return None;
        }
        Some((
            snap.generation,
            token_fingerprint_hex(token),
            snap.expires_at,
        ))
    }

    pub(super) fn clear_debug_camera_view_grant(&self) {
        if let Ok(mut slot) = self.debug_camera_view_grant.lock() {
            *slot = None;
        }
    }

    /// 仅供桌面主窗口 Tauri 命令 `voice_debug_camera_view_grant` 调用：签发 5 分钟一次性内存许可。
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
        if let Ok(mut slot) = self.debug_camera_view_grant.lock() {
            *slot = Some(CameraViewGrant {
                generation,
                token_sha256: fp,
                granted_at: now,
                expires_at,
            });
        }
        Ok(self.status())
    }

    /// 检查并按需消费内存中的一次性看图许可（统一校验当前令牌代次、指纹与 5 分钟有效期）。
    fn access_debug_camera_view_grant(
        &self,
        expected_auth: Option<DebugAuthGrant>,
        consume: bool,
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
        let valid = slot.as_ref().is_some_and(|g| {
            g.generation == active_gen && g.token_sha256 == fp && g.expires_at > now
        });
        if valid {
            if consume { slot.take() } else { slot.clone() }
        } else {
            *slot = None;
            None
        }
    }

    /// 模拟轮次与测试时间窗内尝试消费桌面主窗口「允许 AI 看下一张照片」一次性许可（成功返回 `true` 且当场消费）。
    pub(super) fn consume_debug_camera_view_grant_for_simulated_turn(&self) -> bool {
        self.access_debug_camera_view_grant(None, true).is_some()
    }

    pub(super) fn debug_camera_view_grant_status(&self) -> Value {
        match self.access_debug_camera_view_grant(None, false) {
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

    fn consume_debug_camera_view_grant(&self, auth: DebugAuthGrant) -> Result<(), DebugApiReject> {
        self.verify_debug_auth_grant(auth)?;
        if self
            .access_debug_camera_view_grant(Some(auth), true)
            .is_some()
        {
            return Ok(());
        }
        Err(DebugApiReject::new(
            403,
            "camera_view_consent_required",
            "尚未获得查看照片许可，或 5 分钟许可已过期 / 已被前一次请求消耗，已拒绝拍照与识图",
            "请用户在 MOSS 桌面端「AI 中心 › AI 测试与验收」点击「允许 AI 看下一张照片」（5 分钟有效、仅限单次）后再重试。",
            false,
        ))
    }

    // ---------- A. 摄像头只读探测与执行 ----------

    fn check_debug_usb_camera(
        &self,
        vc: &moss_voice::settings::BuiltinVoiceCameras,
    ) -> Result<String, DebugApiReject> {
        let device_id = vc.usb_device_id.trim();
        if !vc.usb_enabled {
            return Err(DebugApiReject::new(
                409,
                "camera_usb_disabled",
                "外置 USB 摄像头未开启授权",
                "请在 MOSS 桌面端「摄像头 › 本机摄像头」选定外置 USB 摄像头并开启允许使用（绝不使用电脑内置或虚拟摄像头）。",
                false,
            ));
        }
        if device_id.is_empty() {
            return Err(DebugApiReject::new(
                409,
                "camera_not_configured",
                "已开启外置 USB 摄像头，但尚未选定具体外置 USB 设备",
                "请插好外置 USB 摄像头并在 MOSS 桌面端「摄像头 › 本机摄像头」确认选定它（AI 不会代选或调用电脑内置摄像头）。",
                false,
            ));
        }
        match self.usb_camera_permission_status() {
            CameraPermission::Authorized => {}
            CameraPermission::Unsupported => {
                return Err(DebugApiReject::new(
                    409,
                    "camera_unsupported_platform",
                    "当前系统不支持原生外置 USB 摄像头采集",
                    "可在桌面端「摄像头 › 局域网视频」配置局域网 MJPEG 摄像头。",
                    false,
                ));
            }
            CameraPermission::NotDetermined => {
                return Err(DebugApiReject::new(
                    403,
                    "camera_permission_not_determined",
                    "系统尚未授予 MOSS 摄像头权限（AI 调试入口绝不弹出系统权限框）",
                    "请用户在 MOSS 桌面主窗口「摄像头」页触发并完成系统摄像头授权后再测。",
                    false,
                ));
            }
            CameraPermission::Denied | CameraPermission::Restricted => {
                return Err(DebugApiReject::new(
                    403,
                    "camera_permission_denied",
                    "系统摄像头权限被拒绝或受限",
                    "请在操作系统隐私与安全设置中允许 MOSS 访问摄像头后重试。",
                    false,
                ));
            }
        }
        let devices = self.usb_camera_list_devices().map_err(|err| {
            let mapped = map_local_camera_error(err);
            DebugApiReject::new(
                500,
                "camera_list_failed",
                scrub_and_truncate_debug_text(
                    &mapped.to_spoken_zh(moss_voice_server::HostCameraKind::Usb),
                    200,
                ),
                "请检查本机外置 USB 摄像头连接状态后重试。",
                false,
            )
        })?;
        match find_device_by_id(&devices, device_id) {
            Some(dev) if dev.kind.is_external_usb() => Ok(device_id.to_owned()),
            Some(_) => Err(DebugApiReject::new(
                403,
                "camera_builtin_forbidden",
                "已配置的 USB 设备属于电脑内置、虚拟或未确认为外置 USB 的摄像头，已按安全红线拒绝使用",
                "请在 MOSS 桌面端「摄像头 › 本机摄像头」改选真实的外置 USB 摄像头。",
                false,
            )),
            None => Err(DebugApiReject::new(
                404,
                "camera_device_not_found",
                "用户已选定的外置 USB 摄像头当前未连接（绝不回退电脑内置或虚拟摄像头）",
                "请确认已选定的外置 USB 摄像头已插好接口后再试。",
                false,
            )),
        }
    }

    fn check_debug_lan_camera(
        &self,
        vc: &moss_voice::settings::BuiltinVoiceCameras,
    ) -> Result<u64, DebugApiReject> {
        let st = self.lan_camera_mjpeg_status();
        if !vc.lan_enabled {
            return Err(DebugApiReject::new(
                409,
                "camera_lan_disabled",
                "局域网摄像头未开启授权",
                "请在 MOSS 桌面端「摄像头 › 局域网视频」配置地址并开启允许使用。",
                false,
            ));
        }
        let Some(revision) = st.revision.filter(|_| st.configured && st.ready) else {
            return Err(DebugApiReject::new(
                409,
                "camera_lan_not_ready",
                scrub_and_truncate_debug_text(
                    st.reason
                        .as_deref()
                        .unwrap_or("局域网摄像头尚未配置或未就绪"),
                    200,
                ),
                "请在 MOSS 桌面端「摄像头 › 局域网视频」检查局域网摄像头地址与网络连通状态。",
                false,
            ));
        };
        Ok(revision)
    }

    fn resolve_debug_camera_source(
        &self,
        requested: &str,
        vc: &moss_voice::settings::BuiltinVoiceCameras,
    ) -> Result<DebugCameraSource, DebugApiReject> {
        match requested {
            "usb" => self.check_debug_usb_camera(vc).map(DebugCameraSource::Usb),
            "lan" => self.check_debug_lan_camera(vc).map(DebugCameraSource::Lan),
            "auto" => {
                let usb = self.check_debug_usb_camera(vc);
                let lan = self.check_debug_lan_camera(vc);
                // 内置/虚拟摄像头绑定违规绝不静默跳过
                if let Err(ref rej) = usb
                    && rej.code == "camera_builtin_forbidden"
                {
                    return Err(rej.clone());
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
                    if let Ok(revision) = lan {
                        return Ok(DebugCameraSource::Lan(revision));
                    }
                    if let Ok(id) = usb {
                        return Ok(DebugCameraSource::Usb(id));
                    }
                } else {
                    if let Ok(id) = usb {
                        return Ok(DebugCameraSource::Usb(id));
                    }
                    if let Ok(revision) = lan {
                        return Ok(DebugCameraSource::Lan(revision));
                    }
                }
                if let Err(ref rej) = usb
                    && matches!(
                        rej.code,
                        "camera_permission_not_determined" | "camera_permission_denied"
                    )
                {
                    return Err(rej.clone());
                }
                let usb_msg = usb.err().map(|e| format!("USB：{}", e.message));
                let lan_msg = lan.err().map(|e| format!("局域网：{}", e.message));
                let parts: Vec<String> = [usb_msg, lan_msg].into_iter().flatten().collect();
                let msg = format!("无可用的外置 USB 或局域网摄像头（{}）", parts.join("；"));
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
        let target = self.vision_factory().resolve_target(settings);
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
            EffectiveVisionTarget::Cloud { url, model, key } => Ok(ResolvedVisionPlan::Remote {
                source_kind: "cloud",
                may_bill: if url_is_loopback(&url) {
                    "unknown"
                } else {
                    "yes"
                },
                url,
                model,
                key: (!key.trim().is_empty()).then_some(key),
                reserve: 1,
            }),
            EffectiveVisionTarget::DialogLlm {
                url, model, key, ..
            } => Ok(ResolvedVisionPlan::Remote {
                source_kind: "dialog_llm",
                may_bill: if url_is_loopback(&url) {
                    "unknown"
                } else {
                    "yes"
                },
                url,
                model,
                key,
                reserve: 1,
            }),
        }
    }

    fn execute_debug_camera_capture(
        self: &Arc<Self>,
        auth: DebugAuthGrant,
        req: DebugCameraCaptureRequest,
        cancel_tx: tokio::sync::watch::Sender<bool>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Response, DebugApiReject> {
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
        if needs_view_grant
            && self
                .access_debug_camera_view_grant(Some(session.auth()), false)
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

        let start_epoch = self.camera_runtime.config_epoch();
        let settings = self.settings();
        let chosen_source = self.resolve_debug_camera_source(
            requested_source,
            &settings.builtin_vision.voice_cameras,
        )?;

        let policy_provider = self.voice_cameras_policy_provider();
        let verify_camera = |expected_plan: Option<&ResolvedVisionPlan>| {
            let (kind, usb_id) = match &chosen_source {
                DebugCameraSource::Usb(id) => (HostCameraKind::Usb, Some(id.as_str())),
                DebugCameraSource::Lan(_) => (HostCameraKind::Lan, None),
            };
            // 重新选源覆盖系统权限、自动选源及独立于语音设置的 MJPEG 修订号。
            // 枚举设备可能阻塞，最后再读授权与代次，防止切走又切回。
            let latest = self
                .camera_runtime
                .cached_vision_camera_settings(&self.settings_file());
            let source = self.resolve_debug_camera_source(requested_source, &latest);
            if let Some(plan) = expected_plan {
                let latest_settings = self.settings();
                let latest_plan = self.resolve_debug_vision_plan(&latest_settings).ok();
                if latest_plan.as_ref() != Some(plan) {
                    return Err(DebugApiReject::new(
                        409,
                        "config_changed",
                        "拍照或启动模型期间识图配置已变更或停用，已中止本次识图外发（一次性看图许可与配额预扣不退）",
                        "请确认最新识图配置并在桌面重新点击「允许 AI 看下一张照片」后再试。",
                        true,
                    ));
                }
            }
            if source.ok().as_ref() != Some(&chosen_source)
                || self
                    .camera_runtime
                    .verify_post_capture_policy(&policy_provider, kind, start_epoch, usb_id)
                    .is_err()
                || self.camera_runtime.config_epoch() != start_epoch
            {
                return Err(DebugApiReject::new(
                    409,
                    "config_changed",
                    "摄像头来源、设备或授权已变更，本次抓拍已作废",
                    "请确认摄像头设置后重试。已消费的看图许可和预扣配额不退。",
                    false,
                ));
            }
            session.verify_active()
        };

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

        let cancel_bridge = WatchToAtomicCancelGuard::spawn(cancel_rx.clone());
        let cancel_flag = cancel_bridge.flag();
        verify_camera(None)?;
        let captured = match &chosen_source {
            DebugCameraSource::Usb(id) => {
                self.capture_usb_camera_frame_authorized_only(id, USB_CAPTURE_TIMEOUT, &cancel_flag)
            }
            DebugCameraSource::Lan(_) => {
                self.capture_lan_camera_frame(LAN_CAPTURE_TIMEOUT, &cancel_flag)
            }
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

        verify_camera(None)?;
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
                // 先启动本地模型 / 建好客户端，再紧贴外发前复核取消、令牌代次与完整识图目标（来源、地址、模型、密钥），
                // 避免在 local_vision.ensure() 启动或抓拍期间用户修改/停用看图配置后仍把照片发给旧目标；许可与预扣不退。
                let (source_kind, model_id, provider_res) = match &plan {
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
                        ("local", model.clone(), res)
                    }
                    ResolvedVisionPlan::Remote {
                        source_kind,
                        url,
                        model,
                        key,
                        ..
                    } => {
                        let res =
                            OpenAiVision::new_optional_loopback_key(url, model, key.as_deref())
                                .map(OpenAiVision::without_any_retry)
                                .map_err(|f| (f.code(), "识图客户端配置无效".to_owned()));
                        (*source_kind, model.clone(), res)
                    }
                };
                if *cancel_rx.borrow() {
                    return Err(DebugApiReject::new(
                        409,
                        "test_cancelled",
                        "摄像头识图请求在发送前已取消",
                        "如需测试请重新发起（一次性看图许可已消耗）。",
                        false,
                    ));
                }
                verify_camera(Some(&plan))?;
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

        let response = Json(json!({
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
        .into_response();
        verify_camera(None)?;
        Ok(response)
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
            return match cal_res {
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
            };
        }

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

    // ---------- C. 长期记忆隔离临时库验证 + 正式库纯只读探针 ----------

    fn probe_formal_memory_readonly(&self) -> Result<Value, DebugApiReject> {
        let settings = self.settings();
        let ro = self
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
            })?
            .ok_or_else(|| {
                DebugApiReject::new(
                    500,
                    "formal_db_readonly_failed",
                    "无法获取正式库只读连接",
                    "请重试。",
                    false,
                )
            })?;
        let probe = ro.context_memory_readonly_probe().map_err(|_| {
            DebugApiReject::new(
                500,
                "formal_db_query_failed",
                "正式长期记忆库只读查询失败",
                "请检查数据库完整性。",
                false,
            )
        })?;
        Ok(json!({
            "checked": true,
            "readonly": true,
            "db_exists": true,
            "retrieval_enabled": settings.builtin_context.retrieval,
            "extraction_enabled": settings.builtin_context.extraction,
            "active_memories_count": probe.active_memories_count,
            "total_rows_count": probe.total_rows_count,
            "query_ms": probe.query_ms,
        }))
    }

    fn resolve_debug_memory_extract_llm(
        &self,
        settings: &moss_voice::settings::VoiceSettings,
    ) -> Result<ResolvedMemoryExtractPlan, DebugApiReject> {
        // Colab 密钥读取失败直接报错，绝不悄悄回退到账本里的其他模型（与 chain_test.rs 一致）
        let colab = self.active_colab(settings).map_err(|err| {
            DebugApiReject::new(
                err.status,
                "colab_unavailable",
                scrub_and_truncate_debug_text(&err.message, 200),
                "请检查 Colab 配置与密钥状态，或关闭 Colab 后重试。",
                false,
            )
        })?;
        if let Some((c, key)) = colab {
            return Ok(ResolvedMemoryExtractPlan {
                source_kind: "colab",
                url: c.url,
                api_key: key,
                model: c.llm_model,
                provider_name: Some("Colab".to_owned()),
                may_bill: "yes",
                reserve: 1,
            });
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
                    (bill, u32::from(bill != "no"))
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
        let safe_provider_name = resolved.provider_name.as_deref().map(|raw| {
            super::ai_test::sanitize_debug_provider_name(
                raw,
                resolved.provider_id.as_deref().unwrap_or("registry"),
            )
        });
        Ok(ResolvedMemoryExtractPlan {
            source_kind: "registry",
            url: resolved.url,
            api_key: resolved.api_key,
            model: resolved.model,
            provider_name: safe_provider_name,
            may_bill,
            reserve,
        })
    }

    /// 独立内层作用域执行临时库全部读写/检索/隔离/删除/提取步骤：
    /// 离开本函数后，所有持有临时库连接与 `ContextHost` / hook 的对象必已全部释放，再交由外层唯一收尾删库。
    fn run_memory_temp_steps(
        &self,
        session: &DebugTestSession,
        temp_root: &Path,
        extract_llm_plan: Option<ResolvedMemoryExtractPlan>,
        cancel_rx: &tokio::sync::watch::Receiver<bool>,
        db_weak_out: &mut Option<std::sync::Weak<Mutex<laser_runtime::RuntimeDb>>>,
    ) -> MemoryTempOutcome {
        let temp_db_path = temp_root.join("temp_moss.db");
        let temp_settings_path = temp_root.join("settings.json");
        let mut steps: Vec<Value> = Vec::new();
        let mut all_ok = true;
        let mut extract_summary: Value = Value::Null;

        // Step 1: 真实迁移与初始化
        let s1_start = Instant::now();
        let temp_db = match laser_runtime::RuntimeDb::open(&temp_db_path) {
            Ok(db) => Arc::new(Mutex::new(db)),
            Err(err) => return MemoryTempOutcome::MigrateFailed(format!("{err:?}")),
        };
        *db_weak_out = Some(Arc::downgrade(&temp_db));
        let migrated_version = temp_db
            .lock()
            .ok()
            .and_then(|db| db.schema_version().ok())
            .unwrap_or(0);
        let at = now();
        let init_seed_ok = (|| -> Result<(), String> {
            let db = temp_db.lock().map_err(|_| "锁失败".to_owned())?;
            for dev in ["test-dev-a", "test-dev-b"] {
                db.bind_usb_voice_device(dev, &format!("cli-{dev}"), "test-model", None, false, at)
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
            temp_settings_path,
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

        if *cancel_rx.borrow() {
            return MemoryTempOutcome::Cancelled;
        }

        let grant = at.to_bits().max(1);
        let make_voice_access = |dev_id: &str, person_id: Option<&str>, personal_mode: bool| {
            let dev_scope = TrustedScope::device_grant(dev_id, grant).ok()?;
            let person_scope = person_id.and_then(|pid| {
                TrustedScope::calibrated_person(&PersonScope::candidate(pid, 1, 1)?).ok()
            });
            AccessContext::voice(dev_scope, person_scope, None)
                .ok()
                .map(|a| a.with_personal_mode(personal_mode))
        };
        let Some(owner) = (|| -> Option<AccessContext> {
            let scopes = vec![
                TrustedScope::device_grant("test-dev-a", grant).ok()?,
                TrustedScope::device_grant("test-dev-b", grant).ok()?,
                TrustedScope::calibrated_person(&PersonScope::candidate("test-person-1", 1, 1)?)
                    .ok()?,
                TrustedScope::calibrated_person(&PersonScope::candidate("test-person-2", 1, 1)?)
                    .ok()?,
            ];
            Some(AccessContext::desktop_private(scopes))
        })() else {
            return MemoryTempOutcome::Completed {
                all_ok: false,
                steps,
                extract_summary,
            };
        };

        // 为设备 A/B 与说话人 1/2 各自写入专属记忆（设备走 pinned_facts、说话人走 style_preferences），
        // 同时为设备 A 与说话人 1 各写一条删后保留的正向对照偏好，确保自动附带记忆检查永远先见自己再判隔离/遗忘。
        let dev_a_text = "测试隔离偏好：平时雕刻优先使用三毫米椴木胶合板";
        let dev_a_keep_text = "测试设备保留：工作台日常刻度默认使用毫米单位";
        let dev_b_text = "测试隔离偏好：平时切割常用五毫米透明亚克力板";
        let person_1_text = "测试人物偏好：每次讲解工艺参数时先说核心结论";
        let person_1_keep_text = "测试人物保留：以后叫我测试甲工";
        let person_2_text = "测试人物偏好：每次回答时按列表分条说明";
        let (dev_a_q, dev_b_q) = (
            "平时雕刻常用三毫米椴木胶合板",
            "平时切割常用五毫米透明亚克力板",
        );
        let (person_1_q, person_2_q) = ("讲解工艺参数先说核心结论", "回答时按列表分条说明");
        let (dev_a_needle, dev_a_keep_needle, dev_b_needle) =
            ("三毫米椴木胶合板", "默认使用毫米单位", "五毫米透明亚克力板");
        let (person_1_needle, person_1_keep_needle, person_2_needle) =
            ("先说核心结论", "测试甲工", "按列表分条说明");

        let make_draft = |kind: ScopeKind, id: &str, text: &str| MemoryDraft {
            scope: ScopeKey::new(kind, id).unwrap(),
            category: Category::Preference,
            content: text.into(),
            verification: Verification::Confirmed,
            source: Source::new(SourceKind::UserEdit, None).unwrap(),
            applicability: None,
            expires_at: None,
        };

        // Step 2: 写入（含双边隔离样本与删后自动附带正向对照样本）
        let s2_start = Instant::now();
        let w_da = temp_ctx.service.create(
            &owner,
            make_draft(ScopeKind::Device, "test-dev-a", dev_a_text),
            at,
        );
        let w_da_keep = temp_ctx.service.create(
            &owner,
            make_draft(ScopeKind::Device, "test-dev-a", dev_a_keep_text),
            at,
        );
        let w_db = temp_ctx.service.create(
            &owner,
            make_draft(ScopeKind::Device, "test-dev-b", dev_b_text),
            at,
        );
        let w_p1 = temp_ctx.service.create(
            &owner,
            make_draft(ScopeKind::Person, "test-person-1", person_1_text),
            at,
        );
        let w_p1_keep = temp_ctx.service.create(
            &owner,
            make_draft(ScopeKind::Person, "test-person-1", person_1_keep_text),
            at,
        );
        let w_p2 = temp_ctx.service.create(
            &owner,
            make_draft(ScopeKind::Person, "test-person-2", person_2_text),
            at,
        );
        let s2_ok = w_da.is_ok()
            && w_da_keep.is_ok()
            && w_db.is_ok()
            && w_p1.is_ok()
            && w_p1_keep.is_ok()
            && w_p2.is_ok();
        all_ok &= s2_ok;
        steps.push(json!({
            "key": "write",
            "ok": s2_ok,
            "elapsed_ms": s2_start.elapsed().as_millis() as u64,
            "device_written": w_da.is_ok() && w_da_keep.is_ok() && w_db.is_ok(),
            "person_written": w_p1.is_ok() && w_p1_keep.is_ok() && w_p2.is_ok(),
        }));

        if *cancel_rx.borrow() {
            return MemoryTempOutcome::Cancelled;
        }

        // Step 3: 能想起（走真实 ContextRetriever，仅认 memory_hits 搜索命中，绝不靠自动附带偏好偷渡通过；
        // retrieve_candidates 内部以 300ms FAST_TIMEOUT 为上限，返回空即报“未命中或检索超时”）
        let s3_start = Instant::now();
        let dev_a_tool = ToolContext {
            device_id: "test-dev-a".into(),
            session_id: "sess-a".into(),
            requested_at: Instant::now(),
        };
        let person_1_cand = PersonScope::candidate("test-person-1", 1, 1).unwrap();
        let dev_a_acc = make_voice_access("test-dev-a", None, false);
        let person_1_acc = retrieval_hook
            .access
            .access(&dev_a_tool, Some(&person_1_cand))
            .map(|(acc, _)| acc);

        #[cfg(test)]
        if let Some(hook) = self
            .memory_check_after_write_hook
            .lock()
            .ok()
            .and_then(|g| g.clone())
        {
            hook(&temp_db, &self.host);
        }
        let (dev_recall_res, person_recall_res) = crate::block_on(async {
            let d = match dev_a_acc {
                Some(acc) => {
                    retriever_search_hits_contain(&temp_ctx.retriever, acc, dev_a_q, dev_a_needle)
                        .await
                }
                None => Err("构造设备 A 访问上下文失败".to_owned()),
            };
            let p = match person_1_acc {
                Some(acc) => {
                    retriever_search_hits_contain(
                        &retrieval_hook.retriever,
                        acc,
                        person_1_q,
                        person_1_needle,
                    )
                    .await
                }
                None => Err("构造说话人 1 访问上下文失败".to_owned()),
            };
            (d, p)
        });
        let mut s3_err: Vec<String> = Vec::new();
        let dev_recalled = match dev_recall_res {
            Ok(true) => true,
            Ok(false) => {
                s3_err.push("设备 A 搜索未命中（自动附带偏好不能替代搜索结果）".into());
                false
            }
            Err(e) => {
                s3_err.push(format!("设备 A 召回{e}"));
                false
            }
        };
        let person_recalled = match person_recall_res {
            Ok(true) => true,
            Ok(false) => {
                s3_err.push("说话人 1 搜索未命中（自动附带偏好不能替代搜索结果）".into());
                false
            }
            Err(e) => {
                s3_err.push(format!("说话人 1 召回{e}"));
                false
            }
        };
        let s3_ok = dev_recalled && person_recalled && s3_err.is_empty();
        all_ok &= s3_ok;
        steps.push(json!({
            "key": "recall",
            "ok": s3_ok,
            "elapsed_ms": s3_start.elapsed().as_millis() as u64,
            "device_recalled": dev_recalled,
            "person_recalled": person_recalled,
            "error": if s3_err.is_empty() { Value::Null } else { Value::String(s3_err.join("；")) },
        }));

        if *cancel_rx.borrow() {
            return MemoryTempOutcome::Cancelled;
        }

        // Step 4: 隔离（保留会返回错误的 service.search 检查，并用 retrieve_candidates 复查日常自动附带路径
        // style_preferences / pinned_facts：只有先看到自己的记忆，才认可看不到别人的）
        let s4_start = Instant::now();
        let dev_b_acc = make_voice_access("test-dev-b", None, false);
        let person_2_acc = make_voice_access("test-dev-a", Some("test-person-2"), true);
        let mut s4_errors: Vec<String> = Vec::new();
        let (dev_b_self_ok, dev_b_isolated) = match dev_b_acc.as_ref() {
            Some(acc) => {
                let own =
                    service_search_contains(&temp_ctx.service, acc, dev_b_q, dev_b_needle, at);
                let other =
                    service_search_contains(&temp_ctx.service, acc, dev_a_q, dev_a_needle, at);
                if let Err(e) = &own {
                    s4_errors.push(format!("设备 B 自查失败：{e}"));
                }
                if let Err(e) = &other {
                    s4_errors.push(format!("设备 B 隔离查询失败：{e}"));
                }
                (matches!(own, Ok(true)), matches!(other, Ok(false)))
            }
            None => {
                s4_errors.push("构造设备 B 访问上下文失败".into());
                (false, false)
            }
        };
        let (person_2_self_ok, person_2_isolated) = match person_2_acc.as_ref() {
            Some(acc) => {
                let own = service_search_contains(
                    &temp_ctx.service,
                    acc,
                    person_2_q,
                    person_2_needle,
                    at,
                );
                let other = service_search_contains(
                    &temp_ctx.service,
                    acc,
                    person_1_q,
                    person_1_needle,
                    at,
                );
                if let Err(e) = &own {
                    s4_errors.push(format!("说话人 2 自查失败：{e}"));
                }
                if let Err(e) = &other {
                    s4_errors.push(format!("说话人 2 隔离查询失败：{e}"));
                }
                (matches!(own, Ok(true)), matches!(other, Ok(false)))
            }
            None => {
                s4_errors.push("构造说话人 2 访问上下文失败".into());
                (false, false)
            }
        };
        let (dev_b_auto_res, person_2_auto_res) = crate::block_on(async {
            let d = match dev_b_acc.clone() {
                Some(acc) => {
                    retriever_always_preferences_check(
                        &temp_ctx.retriever,
                        acc,
                        dev_b_needle,
                        dev_a_needle,
                    )
                    .await
                }
                None => Err("构造设备 B 访问上下文失败"),
            };
            let p = match person_2_acc.clone() {
                Some(acc) => {
                    retriever_always_preferences_check(
                        &retrieval_hook.retriever,
                        acc,
                        person_2_needle,
                        person_1_needle,
                    )
                    .await
                }
                None => Err("构造说话人 2 访问上下文失败"),
            };
            (d, p)
        });
        let dev_b_auto_isolated = match dev_b_auto_res {
            Ok((true, true)) => true,
            Ok((false, _)) => {
                s4_errors.push("设备 B 自动附带记忆未看到自己的记录，无法认可隔离".into());
                false
            }
            Ok((true, false)) => {
                s4_errors.push("设备 B 自动附带记忆泄露了设备 A 的记录".into());
                false
            }
            Err(e) => {
                s4_errors.push(format!("设备 B 自动附带记忆检查{e}"));
                false
            }
        };
        let person_2_auto_isolated = match person_2_auto_res {
            Ok((true, true)) => true,
            Ok((false, _)) => {
                s4_errors.push("说话人 2 自动附带记忆未看到自己的记录，无法认可隔离".into());
                false
            }
            Ok((true, false)) => {
                s4_errors.push("说话人 2 自动附带记忆泄露了说话人 1 的记录".into());
                false
            }
            Err(e) => {
                s4_errors.push(format!("说话人 2 自动附带记忆检查{e}"));
                false
            }
        };
        let s4_ok = dev_b_self_ok
            && dev_b_isolated
            && dev_b_auto_isolated
            && person_2_self_ok
            && person_2_isolated
            && person_2_auto_isolated
            && s4_errors.is_empty();
        all_ok &= s4_ok;
        steps.push(json!({
            "key": "isolation",
            "ok": s4_ok,
            "elapsed_ms": s4_start.elapsed().as_millis() as u64,
            "other_device_self_recalled": dev_b_self_ok,
            "other_device_isolated": dev_b_isolated,
            "other_device_auto_isolated": dev_b_auto_isolated,
            "other_person_self_recalled": person_2_self_ok,
            "other_person_isolated": person_2_isolated,
            "other_person_auto_isolated": person_2_auto_isolated,
            "error": if s4_errors.is_empty() { Value::Null } else { Value::String(s4_errors.join("；")) },
        }));

        if *cancel_rx.borrow() {
            return MemoryTempOutcome::Cancelled;
        }

        // Step 5: 删除后再也想不起（保留 service.search 检查 + 用 retrieve_candidates 复查自动附带路径
        // 并先见各自保留记录再认已删记录消失；同时实际查询确认设备 B 自己的记忆不受删除影响）
        let s5_start = Instant::now();
        let del_at = at + 1.0;
        let del_dev_ok = w_da.as_ref().ok().is_some_and(|r| {
            temp_ctx
                .service
                .delete(&owner, &r.id, r.revision, del_at)
                .is_ok()
        });
        let del_person_ok = w_p1.as_ref().ok().is_some_and(|r| {
            temp_ctx
                .service
                .delete(&owner, &r.id, r.revision, del_at)
                .is_ok()
        });
        let mut s5_errors: Vec<String> = Vec::new();
        let dev_a_acc_del = make_voice_access("test-dev-a", None, false);
        let person_1_acc_del = make_voice_access("test-dev-a", Some("test-person-1"), true);
        let dev_b_acc_del = make_voice_access("test-dev-b", None, false);
        let dev_forgotten = match dev_a_acc_del.as_ref() {
            Some(acc) => {
                match service_search_contains(&temp_ctx.service, acc, dev_a_q, dev_a_needle, del_at)
                {
                    Ok(found) => !found,
                    Err(e) => {
                        s5_errors.push(format!("设备 A 删后复查失败：{e}"));
                        false
                    }
                }
            }
            None => {
                s5_errors.push("构造设备 A 删后访问上下文失败".into());
                false
            }
        };
        let person_forgotten = match person_1_acc_del.as_ref() {
            Some(acc) => match service_search_contains(
                &temp_ctx.service,
                acc,
                person_1_q,
                person_1_needle,
                del_at,
            ) {
                Ok(found) => !found,
                Err(e) => {
                    s5_errors.push(format!("说话人 1 删后复查失败：{e}"));
                    false
                }
            },
            None => {
                s5_errors.push("构造说话人 1 删后访问上下文失败".into());
                false
            }
        };
        let dev_b_search_intact = match dev_b_acc_del.as_ref() {
            Some(acc) => {
                match service_search_contains(&temp_ctx.service, acc, dev_b_q, dev_b_needle, del_at)
                {
                    Ok(true) => true,
                    Ok(false) => {
                        s5_errors.push("删后复查发现设备 B 自己的记忆丢失".into());
                        false
                    }
                    Err(e) => {
                        s5_errors.push(format!("设备 B 删后完整性复查失败：{e}"));
                        false
                    }
                }
            }
            None => {
                s5_errors.push("构造设备 B 删后访问上下文失败".into());
                false
            }
        };
        let (dev_a_auto_del, person_1_auto_del, dev_b_auto_intact) = crate::block_on(async {
            let da = match dev_a_acc_del.clone() {
                Some(acc) => {
                    retriever_always_preferences_check(
                        &temp_ctx.retriever,
                        acc,
                        dev_a_keep_needle,
                        dev_a_needle,
                    )
                    .await
                }
                None => Err("构造设备 A 删后访问上下文失败"),
            };
            let p1 = match person_1_acc_del.clone() {
                Some(acc) => {
                    retriever_always_preferences_check(
                        &retrieval_hook.retriever,
                        acc,
                        person_1_keep_needle,
                        person_1_needle,
                    )
                    .await
                }
                None => Err("构造说话人 1 删后访问上下文失败"),
            };
            let db = match dev_b_acc_del.clone() {
                Some(acc) => {
                    retriever_always_preferences_check(
                        &temp_ctx.retriever,
                        acc,
                        dev_b_needle,
                        dev_a_needle,
                    )
                    .await
                }
                None => Err("构造设备 B 删后访问上下文失败"),
            };
            (da, p1, db)
        });
        let dev_auto_forgotten = match dev_a_auto_del {
            Ok((true, true)) => true,
            Ok((false, _)) => {
                s5_errors.push("设备 A 删后自动附带记忆未看到保留记录，无法认可已遗忘".into());
                false
            }
            Ok((true, false)) => {
                s5_errors.push("设备 A 自动附带记忆仍残留已删除记录".into());
                false
            }
            Err(e) => {
                s5_errors.push(format!("设备 A 删后自动附带记忆检查{e}"));
                false
            }
        };
        let person_auto_forgotten = match person_1_auto_del {
            Ok((true, true)) => true,
            Ok((false, _)) => {
                s5_errors.push("说话人 1 删后自动附带记忆未看到保留记录，无法认可已遗忘".into());
                false
            }
            Ok((true, false)) => {
                s5_errors.push("说话人 1 自动附带记忆仍残留已删除记录".into());
                false
            }
            Err(e) => {
                s5_errors.push(format!("说话人 1 删后自动附带记忆检查{e}"));
                false
            }
        };
        let other_device_intact = dev_b_search_intact
            && match dev_b_auto_intact {
                Ok((true, true)) => true,
                Ok(_) => {
                    s5_errors.push("设备 B 删后自动附带记忆异常".into());
                    false
                }
                Err(e) => {
                    s5_errors.push(format!("设备 B 删后自动附带记忆检查{e}"));
                    false
                }
            };
        let s5_ok = del_dev_ok
            && del_person_ok
            && dev_forgotten
            && dev_auto_forgotten
            && person_forgotten
            && person_auto_forgotten
            && other_device_intact
            && s5_errors.is_empty();
        all_ok &= s5_ok;
        steps.push(json!({
            "key": "delete_and_forget",
            "ok": s5_ok,
            "elapsed_ms": s5_start.elapsed().as_millis() as u64,
            "device_deleted_and_forgotten": del_dev_ok && dev_forgotten && dev_auto_forgotten,
            "device_auto_forgotten": dev_auto_forgotten,
            "person_deleted_and_forgotten": del_person_ok && person_forgotten && person_auto_forgotten,
            "person_auto_forgotten": person_auto_forgotten,
            "other_device_intact": other_device_intact,
            "error": if s5_errors.is_empty() { Value::Null } else { Value::String(s5_errors.join("；")) },
        }));

        // Step 6 (可选): extract=true，先建客户端再紧贴外发前复核令牌与完整目标（来源/地址/模型/密钥），
        // 覆盖中途改动供应商账本或开关 Colab 等一切配置漂移
        if let Some(plan) = extract_llm_plan {
            let s6_start = Instant::now();
            match OpenAiLlm::new(&plan.url, &plan.api_key, &plan.model)
                .and_then(OpenAiLlm::without_any_retries)
            {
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
                        "provider_name": plan.provider_name,
                        "model_id": plan.model,
                        "extracted_count": 0,
                        "error": msg,
                    });
                }
                Ok(llm) => {
                    if *cancel_rx.borrow() {
                        return MemoryTempOutcome::Cancelled;
                    }
                    if let Err(rej) = session.verify_active() {
                        return MemoryTempOutcome::Rejected(rej);
                    }
                    let latest_settings = self.settings();
                    let latest_plan = self.resolve_debug_memory_extract_llm(&latest_settings).ok();
                    if latest_plan.as_ref() != Some(&plan) {
                        return MemoryTempOutcome::ConfigChanged;
                    }
                    let llm_arc: Arc<dyn moss_voice_providers::Llm> = Arc::new(llm);
                    let history = vec![
                        ChatMessage::user(MEMORY_EXTRACT_TEST_USER_UTTERANCE),
                        ChatMessage::assistant(MEMORY_EXTRACT_TEST_ASSISTANT_REPLY),
                    ];
                    let extract_access =
                        make_voice_access("test-dev-a", Some("test-person-1"), true).unwrap();
                    let outcome = crate::block_on(temp_ctx.extractor.extract_once_for_test(
                        extract_access,
                        None,
                        &history,
                        llm_arc,
                        cancel_rx.clone(),
                    ));
                    if outcome.cancelled {
                        return MemoryTempOutcome::Cancelled;
                    }
                    let extracted_count = outcome.added_ids.len();
                    let mut extracted_recalled = false;
                    let mut extracted_isolated = false;
                    let mut check_err: Option<String> = None;
                    if extracted_count > 0 {
                        let rows = temp_ctx
                            .service
                            .list(
                                &owner,
                                &ScopeKey::new(ScopeKind::Person, "test-person-1").unwrap(),
                                now(),
                            )
                            .unwrap_or_default();
                        if let Some(first) = rows.iter().find(|r| outcome.added_ids.contains(&r.id))
                        {
                            let p1_acc =
                                make_voice_access("test-dev-a", Some("test-person-1"), true)
                                    .unwrap();
                            let p2_acc =
                                make_voice_access("test-dev-a", Some("test-person-2"), true)
                                    .unwrap();
                            match service_search_contains(
                                &temp_ctx.service,
                                &p1_acc,
                                &first.content,
                                &first.content,
                                now(),
                            ) {
                                Ok(hit) => extracted_recalled = hit,
                                Err(e) => check_err = Some(format!("提取后召回查询失败：{e}")),
                            }
                            match service_search_contains(
                                &temp_ctx.service,
                                &p2_acc,
                                &first.content,
                                &first.content,
                                now(),
                            ) {
                                Ok(hit) => extracted_isolated = !hit,
                                Err(e) => {
                                    check_err = Some(format!("提取后隔离查询失败：{e}"));
                                }
                            }
                        }
                    }
                    let s6_ok = outcome.error.is_none()
                        && check_err.is_none()
                        && extracted_count > 0
                        && extracted_recalled
                        && extracted_isolated;
                    all_ok &= s6_ok;
                    let err_msg = outcome
                        .error
                        .as_deref()
                        .map(|e| scrub_and_truncate_debug_text(e, 200))
                        .or(check_err)
                        .or_else(|| {
                            (extracted_count == 0)
                                .then(|| "大模型未从固定测试对话中提取出有效记忆候选".to_owned())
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
                        "provider_name": plan.provider_name,
                        "model_id": plan.model,
                        "llm_ms": outcome.llm_ms,
                        "extracted_count": extracted_count,
                        "recalled": extracted_recalled,
                        "isolated": extracted_isolated,
                        "error": err_msg,
                    });
                }
            }
        }

        MemoryTempOutcome::Completed {
            all_ok,
            steps,
            extract_summary,
        }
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
            if plan.may_bill != "no" && !req.accept_cost {
                return Err(DebugApiReject::new(
                    403,
                    "cost_not_accepted",
                    format!(
                        "长期记忆提取验证（may_bill={}，最坏预扣 {} 次请求）将调用当前配置的大模型，未传 accept_cost: true，已拒绝发网",
                        plan.may_bill, plan.reserve
                    ),
                    "征得用户同意后传入 accept_cost: true 重新运行。",
                    false,
                ));
            }
            Some(plan)
        } else {
            None
        };

        let reserve_count = extract_llm_plan.as_ref().map_or(0, |p| p.reserve);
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

        // 2. 在系统临时目录新建独占隔离数据库，全部出口共用唯一收尾释放句柄并限时重试删库
        let total_started = Instant::now();
        let mut temp_dir = IsolatedTempDir::create("moss-ai-test-mem-").map_err(|_| {
            DebugApiReject::new(
                500,
                "temp_dir_create_failed",
                "无法创建长期记忆隔离临时目录",
                "请检查系统临时目录空间与写入权限。",
                false,
            )
        })?;
        #[cfg(test)]
        {
            if let Ok(mut slot) = self.last_memory_temp_dir_for_test.lock() {
                *slot = Some(temp_dir.path().to_path_buf());
            }
            let ov = self
                .memory_temp_dir_remove_override
                .lock()
                .ok()
                .and_then(|g| g.clone());
            temp_dir = temp_dir.with_remove_override(ov);
        }

        // 全部持库对象严格封闭在 run_memory_temp_steps 内，返回前已全部释放；
        // 同时保留 Weak<RuntimeDb> 以便收尾等待超时后的后台检索任务释放连接后再删库。
        let mut db_weak = None;
        let outcome = self.run_memory_temp_steps(
            &session,
            temp_dir.path(),
            extract_llm_plan,
            &cancel_rx,
            &mut db_weak,
        );

        // 唯一收尾点：先等后台连接释放并限时重试删库，仅成功删净后解除 Drop，并按实际清理结果如实回报
        let temp_db_cleaned =
            temp_dir.cleanup_with_retry(TEMP_CLEANUP_RETRY_BUDGET, db_weak.as_ref());
        let cleanup_note = if temp_db_cleaned {
            "临时测试库已清理"
        } else {
            "临时测试库清理失败，系统临时目录可能仍有残留文件"
        };

        match outcome {
            MemoryTempOutcome::MigrateFailed(err) => Err(DebugApiReject::new(
                500,
                "temp_db_migrate_failed",
                format!("临时库真实迁移失败：{err}（{cleanup_note}）"),
                "检查本机 SQLite 运行环境。",
                false,
            )),
            MemoryTempOutcome::Cancelled => Err(DebugApiReject::new(
                409,
                "test_cancelled",
                format!("长期记忆测试已取消（{cleanup_note}）"),
                "如需测试请重新发起。",
                false,
            )),
            MemoryTempOutcome::ConfigChanged => Err(DebugApiReject::new(
                409,
                "config_changed",
                format!(
                    "执行提取前对话大模型配置（Colab 或供应商账本）已变更或停用，已中止本次记忆提取测试（{cleanup_note}）"
                ),
                "请重新发起测试。",
                true,
            )),
            MemoryTempOutcome::Rejected(mut rej) => {
                rej.message = format!("{}（{cleanup_note}）", rej.message);
                Err(rej)
            }
            MemoryTempOutcome::Completed {
                mut all_ok,
                steps,
                extract_summary,
            } => {
                if !temp_db_cleaned {
                    all_ok = false;
                }
                Ok(json!({
                    "ok": all_ok,
                    "total_ms": total_started.elapsed().as_millis() as u64,
                    "temp_db_cleaned": temp_db_cleaned,
                    "cleanup_note": cleanup_note,
                    "formal_store": formal_store,
                    "steps": steps,
                    "extract": extract_summary,
                    "quota": quota_after,
                }))
            }
        }
    }

    // ---------- Manifest 汇总（供 /debug/v1/manifest 与 doctor 精准报告缺什么） ----------

    pub(super) fn build_senses_manifest(&self) -> (Vec<Value>, Value) {
        let settings = self.settings();

        // 1. 摄像头只读状态（绝不弹系统权限框）
        let vc = &settings.builtin_vision.voice_cameras;
        let usb_res = self.check_debug_usb_camera(vc);
        let lan_res = self.check_debug_lan_camera(vc);
        let lan_raw = self.lan_camera_mjpeg_status();
        let auto_res = self.resolve_debug_camera_source("auto", vc);
        let cam_ready = auto_res.is_ok();
        let (cam_unavail, cam_next) = match auto_res {
            Ok(_) => (None, None),
            Err(reject) => (Some(reject.message), Some(reject.next_step)),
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
                    Some(
                        "已有上次标定结果，但 MOSS 不持久化测试音向量；当前无内存测试音，调用只会返回上次标定保存结果，不算本次实测通过"
                            .into(),
                    ),
                    Some(
                        "如需本次实测，请在 MOSS 桌面端「语音中心 › 隐私与家居 › 声纹识别」为每人各录满 3 段测试音后再运行。"
                            .into(),
                    ),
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
                    Some(
                        "请在 MOSS 桌面端「语音中心 › 隐私与家居 › 声纹识别」为每位已登记说话人各录满 3 段测试音。"
                            .into(),
                    ),
                )
            };

        // 3. 长期记忆只读状态
        let extract_llm_summary = match self.resolve_debug_memory_extract_llm(&settings) {
            Ok(plan) => json!({
                "ready": true,
                "model_id": plan.model,
                "may_bill": plan.may_bill,
                "reserve": plan.reserve,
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
                    "enabled": vc.usb_enabled,
                    "bound": !vc.usb_device_id.trim().is_empty(),
                    "permission": permission_str(self.usb_camera_permission_status()),
                    "connected_external": usb_res.is_ok(),
                    "builtin_blocked": usb_res.as_ref().is_err_and(|e| e.code == "camera_builtin_forbidden"),
                    "ready": usb_res.is_ok(),
                    "reason": usb_res.err().map(|e| e.message),
                },
                "lan": {
                    "enabled": vc.lan_enabled,
                    "configured": lan_raw.configured,
                    "ready": lan_res.is_ok(),
                    "reason": lan_res.err().map(|e| e.message),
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

/// 真实 `ContextRetriever` 搜索路径召回辅助：
/// 仅认 `memory_hits` 命中，绝不把 `always_preferences`（自动附带偏好）当成搜索生效；
/// `retrieve_candidates` 内部以 300ms `FAST_TIMEOUT` 为上限，返回 `None` 时如实报“未命中或检索超时”。
async fn retriever_search_hits_contain(
    retriever: &Arc<ContextRetriever>,
    access: AccessContext,
    query: &str,
    needle: &str,
) -> Result<bool, String> {
    let Some(c) = retriever.retrieve_candidates(access, query, None).await else {
        return Err("未命中或检索超时".to_owned());
    };
    Ok(c.memory_hits
        .iter()
        .any(|(m, _)| m.content.contains(needle)))
}

/// 真实 `ContextRetriever` 自动附带记忆（`style_preferences` / `pinned_facts`）检查辅助：
/// 返回 `Ok((own_seen, own_seen && forbidden_absent))`，只有先看到自己的记录才认可看不到禁止记录；
/// `retrieve_candidates` 返回 `None` 时如实报“未命中或检索超时”，绝不误判为已隔离或已遗忘。
async fn retriever_always_preferences_check(
    retriever: &Arc<ContextRetriever>,
    access: AccessContext,
    own_needle: &str,
    forbidden_needle: &str,
) -> Result<(bool, bool), &'static str> {
    let Some(c) = retriever
        .retrieve_candidates(access, "今天设备状态怎么样", None)
        .await
    else {
        return Err("未命中或检索超时");
    };
    let own_seen = c
        .always_preferences
        .iter()
        .any(|m| m.content.contains(own_needle));
    let forbidden_absent = !c
        .always_preferences
        .iter()
        .any(|m| m.content.contains(forbidden_needle));
    Ok((own_seen, own_seen && forbidden_absent))
}

/// 会返回错误的 `ContextService::search` 检索辅助（隔离与删后校验专用，绝不把查询失败当成“查不到”）。
fn service_search_contains(
    service: &ContextService,
    access: &AccessContext,
    query_text: &str,
    needle: &str,
    at: f64,
) -> Result<bool, String> {
    let sq = fast_query(query_text).ok_or_else(|| "检索词无法拆分为有效查询".to_owned())?;
    let hits = service
        .search(access, &sq, None, at)
        .map_err(|err| format!("记忆查询失败：{err:?}"))?;
    Ok(hits.iter().any(|(m, _)| m.content.contains(needle)))
}

/// 纯内存逐人计算匿名统计：复用 `person_context` 公共归一化与打分函数，绝不暴露姓名、数据库 id 或向量。
fn compute_anonymous_per_person_stats(
    templates: &[SpeakerTemplate],
    clips_by_id: &HashMap<String, Vec<Vec<f32>>>,
    threshold: f32,
    margin: f32,
) -> Vec<Value> {
    let norm_templates: Vec<(&str, Vec<f32>)> = templates
        .iter()
        .filter_map(|t| normalize_embedding_192(&t.embedding).map(|u| (t.id.as_str(), u)))
        .collect();

    templates
        .iter()
        .enumerate()
        .map(|(idx, t)| {
            let clips = clips_by_id.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
            let (mut genuine_accepted, mut false_accepts) = (0usize, 0usize);
            for clip in clips {
                let Some(vec_u) = normalize_embedding_192(clip) else {
                    continue;
                };
                let scores = score_embedding_against_templates(&vec_u, &norm_templates);
                if let Some(top_id) = classify_template_scores(&scores, threshold, margin) {
                    if top_id == t.id.as_str() {
                        genuine_accepted += 1;
                    } else {
                        false_accepts += 1;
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
