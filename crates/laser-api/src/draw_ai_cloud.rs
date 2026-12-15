//! 创作画板 AI 生图：配置、密钥、测试连接、指令解析与云端生成（设计文档
//! `docs/integration/draw-ai-design.md` §2.1 / §2.2 / §2.3 / §2.4 / §2.5，DA-07 / DA-08a / DA-11）。
//! 支持 OpenRouter、OpenAI 兼容中转与阿里云百炼 DashScope 同步多模态协议。
//!
//! - 配置存 `settings.json` 的 `draw_ai` 段（默认关闭），密钥只存 SQLite `app_secrets` 的
//!   `draw_ai_api_key`，接口只回 `has_key`，不读取其他功能的密钥（§2.7 ④）。
//! - 改配置、测试连接只允许经来源校验的桌面主窗口（与 `/api/settings` 同一门禁）；生成、解析与改图只处理画布素材，
//!   局域网与配对手机都能调用（r113 ⑤）。
//! - 上游请求禁止跟随重定向、90 秒超时（指令解析 15 秒）、同一时刻只允许一个；错误只回简短中文，不含密钥、完整地址或上游原文。

mod download;
mod images;
mod text;

use base64::Engine as _;
use image::GrayImage;
use laser_contracts::draw_ai::{
    CraftPostStats, CraftStylePreset, DRAW_AI_DEFAULT_RASTER_PX_PER_MM, DRAW_AI_MAX_IMAGE_BYTES,
    DRAW_AI_UPSTREAM_TIMEOUT_SECS, DrawAiBitmap, DrawAiChannel, DrawAiEditRequest, DrawAiError,
    DrawAiErrorCode, DrawAiGenerateRequest, DrawAiGenerateResult, DrawAiOutput,
    DrawAiParseInstructionRequest, DrawAiParseInstructionResult, DrawAiProviderKind,
    DrawAiSettings, DrawAiSettingsStatus, DrawAiSizeMm, DrawLayerTarget,
    draw_ai_target_long_side_mm,
};
use laser_core::craft_post::{self, CleanOptions};

use crate::http::{failure, http_json, success, take_or_parse_json_object};
use crate::{ApiService, read_runtime_settings};

/// `app_secrets` 里的密钥名（不与语音、Jev 等其他功能共用，§2.7 ④）。
pub(crate) const DRAW_AI_API_KEY_SECRET: &str = "draw_ai_api_key";
/// `settings.json` 里的段名。
const SETTINGS_KEY: &str = "draw_ai";
/// 生成请求体上限：只有提示词等小字段。
const GENERATE_BODY_LIMIT: usize = 64 * 1024;
/// 上游 JSON 响应上限：20 MiB 图片的 base64 约 27 MiB，再留余量。
const UPSTREAM_MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
/// 小接口（测试连接、模型列表）的响应上限与超时。
const SMALL_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const SMALL_TIMEOUT_SECS: u64 = 15;
/// `simple_svg` 返回的 SVG 上限。
const SVG_MAX_BYTES: usize = 512 * 1024;
/// 保存给本地重调的原图长边（黑白预设才保存，存成灰度 PNG 控制体积，§2.6）。
const ORIGINAL_KEEP_LONG_PX: u32 = 1024;
/// 剪影 / 印章描成矢量时的简化容差（mm）。
const TRACE_SIMPLIFY_MM: f64 = 0.05;
/// 模型列表最多返回的条数。
const MAX_MODEL_LIST: usize = 300;
/// 改图请求体上限（带一张图片，与 `/api/draw/local-op` 同档）。
pub(crate) const EDIT_BODY_LIMIT: usize = 20 * 1024 * 1024;
/// 改图时上传给模型的参考图长边（灰度 PNG，控制外发体积）。
const EDIT_UPLOAD_LONG_PX: u32 = 2048;
/// OpenRouter Images `aspect_ratio` 中可用的比例（官方 API 参考的枚举子集），改图时选最接近原图的一个。
const ASPECT_RATIOS: &[(&str, f64)] = &[
    ("1:1", 1.0),
    ("2:3", 2.0 / 3.0),
    ("3:2", 1.5),
    ("3:4", 0.75),
    ("4:3", 4.0 / 3.0),
    ("4:5", 0.8),
    ("5:4", 1.25),
    ("9:16", 9.0 / 16.0),
    ("16:9", 16.0 / 9.0),
    ("1:2", 0.5),
    ("2:1", 2.0),
    ("9:21", 9.0 / 21.0),
    ("21:9", 21.0 / 9.0),
];

/// 最接近 `width / height` 的出图比例（按对数距离比）。
fn nearest_aspect_ratio(width: f64, height: f64) -> &'static str {
    let ratio = (width / height).ln();
    if !ratio.is_finite() {
        return "1:1";
    }
    ASPECT_RATIOS
        .iter()
        .min_by(|a, b| {
            (a.1.ln() - ratio)
                .abs()
                .total_cmp(&(b.1.ln() - ratio).abs())
        })
        .map_or("1:1", |(name, _)| name)
}

/// 改图提示词（B 路，§2.3）：按用户一句话改，其余保持不变，并守住预设的工艺约束。
fn edit_prompt(preset: CraftStylePreset, instruction: &str) -> String {
    let keep = match preset {
        CraftStylePreset::LineArt => {
            "Keep it pure black line art on a white background with no gray tones."
        }
        CraftStylePreset::Woodcut => "Keep the black and white woodcut print style.",
        _ => "Keep it a grayscale image suitable for laser engraving.",
    };
    format!(
        "Edit the reference image: {}. Keep the same subject, composition and framing and change only what is asked. {keep}",
        instruction.trim()
    )
}

/// 发给图片模型的提示词：用户描述 + 预设约束（§2.2）。
fn image_prompt(preset: CraftStylePreset, user: &str) -> String {
    let user = user.trim();
    match preset {
        CraftStylePreset::LineArt => format!(
            "Black and white line art of: {user}. Pure white background, bold uniform-width black outlines, closed shapes, no shading, no gray tones, no gradients, no text, single centered subject, suitable for laser engraving."
        ),
        CraftStylePreset::CutSilhouette => format!(
            "Solid black silhouette of: {user}. One single connected solid black shape on a pure white background, no interior details, no thin floating parts, no shadows, no text, centered, suitable for laser cutting."
        ),
        CraftStylePreset::StampSeal => format!(
            "Stamp or emblem design of: {user}. Black ink on a pure white background, bold strokes, closed outlines, simple border, high contrast, no gray tones, no gradients, suitable for laser engraving."
        ),
        CraftStylePreset::Woodcut => format!(
            "Woodcut print illustration of: {user}. Black carved lines and hatching on white paper, high contrast, no color, centered, suitable for laser engraving."
        ),
        CraftStylePreset::PhotoEngrave => format!(
            "Realistic grayscale photograph of: {user}. Plain light background, good contrast, sharp details, no text, centered subject, suitable for laser photo engraving."
        ),
        CraftStylePreset::SimpleSvg => user.to_owned(),
    }
}

const SVG_SYSTEM_PROMPT: &str = "You output exactly one standalone SVG document and nothing else. Use only svg, g, path, rect, circle, ellipse, line, polyline and polygon elements with a viewBox. Black strokes or fills on a transparent background. No text elements, no images, no scripts, no style elements, no gradients, no external references. Keep the design simple enough for laser engraving.";

const PARSE_INSTRUCTION_SYSTEM_PROMPT: &str = r#"You translate a laser canvas tweak instruction into strict JSON and output ONLY the JSON object with no explanation.
Return either:
{"route":"local","actions":[...]} (1 to 3 deterministic actions in execution order)
or:
{"route":"semantic_edit"} (when the instruction asks to change visual content, redraw, add/remove objects, or cannot be expressed with the allowed actions).

Allowed action objects (no extra keys):
- {"action":"thicken"}
- {"action":"thin"}
- {"action":"denoise"}
- {"action":"cut_frame","offset_mm":2,"hang_hole":false} (offset_mm optional 0.5..20, hang_hole optional bool)
- {"action":"scale_to_mm","width_mm":80} or {"action":"scale_to_mm","height_mm":50} or both (each 1..2000)
- {"action":"move_to_layer","layer":"image"|"engrave"|"cut"}

Rules:
- Never invent new actions or keys.
- Prefer "local" whenever the user only asks for sizing, moving layers, thickening/thinning, denoising, or adding a cut frame.
- If the user asks to modify image content (e.g. add a hat, remove background, simplify fur), return {"route":"semantic_edit"}."#;

/// 读配置（仅供只读状态展示；缺省或格式不对时用默认值，即关闭）。
pub(crate) fn read_draw_ai_settings(
    map: &serde_json::Map<String, serde_json::Value>,
) -> DrawAiSettings {
    map.get(SETTINGS_KEY)
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

enum StrictDrawAiSection {
    Valid(DrawAiSettings),
    Corrupt {
        raw: serde_json::Value,
        error: DrawAiError,
    },
}

/// 严格读取 `settings.json` 与 `draw_ai` 段：文件损坏直接返 `Err`；仅 `draw_ai` 段损坏时保留原 JSON 供保存路径安全校验与回滚。
fn read_draw_ai_section_strict(
    runtime: Option<&std::path::Path>,
) -> Result<StrictDrawAiSection, DrawAiError> {
    let Some(runtime) = runtime else {
        return Ok(StrictDrawAiSection::Valid(DrawAiSettings::default()));
    };
    let path = laser_runtime::settings_store::settings_path(runtime);
    let map = laser_runtime::settings_store::read_checked(&path).map_err(|_| {
        DrawAiError::new(
            DrawAiErrorCode::InvalidSettings,
            "settings.json 格式损坏或无法读取，为防止错发密钥已中止请求，请检查配置文件",
        )
    })?;
    match map.get(SETTINGS_KEY) {
        None => Ok(StrictDrawAiSection::Valid(DrawAiSettings::default())),
        Some(value) => match serde_json::from_value::<DrawAiSettings>(value.clone()) {
            Ok(settings) => Ok(StrictDrawAiSection::Valid(settings)),
            Err(_) => Ok(StrictDrawAiSection::Corrupt {
                raw: value.clone(),
                error: DrawAiError::new(
                    DrawAiErrorCode::InvalidSettings,
                    "AI 生图配置已损坏，为防止错发密钥已中止请求，请重新保存配置",
                ),
            }),
        },
    }
}

/// 严格读取落盘配置（所有带密钥外发请求必须调用）：`settings.json` 损坏或 `draw_ai` 字段无法反序列化时
/// 直接拒绝，绝不静默回退默认 OpenRouter 把旧服务密钥错发出去。
fn read_draw_ai_settings_strict(
    runtime: Option<&std::path::Path>,
) -> Result<DrawAiSettings, DrawAiError> {
    match read_draw_ai_section_strict(runtime)? {
        StrictDrawAiSection::Valid(settings) => Ok(settings),
        StrictDrawAiSection::Corrupt { error, .. } => Err(error),
    }
}

fn error_response(error: &DrawAiError) -> Vec<u8> {
    http_json(
        error.code.http_status(),
        failure(
            error.message.clone(),
            Some(serde_json::json!({"error_code": error.code.as_str()})),
        ),
    )
}

fn invalid(message: impl Into<String>) -> DrawAiError {
    DrawAiError::new(DrawAiErrorCode::InvalidRequest, message)
}

/// 同一时刻只允许一个 AI 请求；离开作用域自动释放。
struct BusyGuard<'a>(&'a std::sync::atomic::AtomicBool);

impl<'a> BusyGuard<'a> {
    fn acquire(flag: &'a std::sync::atomic::AtomicBool) -> Option<Self> {
        flag.compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .ok()
        .map(|_| Self(flag))
    }
}

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// 上游协议客户端：禁止重定向；错误按状态码给简短中文，不回显上游正文。
struct Upstream<'a> {
    provider: DrawAiProviderKind,
    base_url: String,
    api_key: &'a str,
    /// 请求超时（秒），生图/改图正式为 [`DRAW_AI_UPSTREAM_TIMEOUT_SECS`]，指令解析上限 15 秒，测试可调短。
    timeout_secs: u64,
}

impl<'a> Upstream<'a> {
    fn new(
        provider: DrawAiProviderKind,
        raw_base_url: &str,
        api_key: &'a str,
        timeout_secs: u64,
    ) -> Self {
        let base_url = normalized_upstream_base(provider, raw_base_url);
        Self {
            provider,
            base_url,
            api_key,
            timeout_secs,
        }
    }

    fn url(&self, path: &str) -> String {
        format!(
            "{}/{}",
            self.base_url.trim().trim_end_matches('/'),
            path.trim_start_matches('/')
        )
    }

    fn text_chat_path(&self) -> &'static str {
        match self.provider {
            DrawAiProviderKind::DashScope => "compatible-mode/v1/chat/completions",
            DrawAiProviderKind::OpenRouter | DrawAiProviderKind::OpenAiCompat => "chat/completions",
        }
    }

    fn test_path(&self) -> &'static str {
        match self.provider {
            DrawAiProviderKind::OpenRouter => "key",
            DrawAiProviderKind::OpenAiCompat => "models",
            DrawAiProviderKind::DashScope => "compatible-mode/v1/models",
        }
    }

    fn models_path(&self) -> &'static str {
        match self.provider {
            DrawAiProviderKind::OpenRouter => "images/models",
            DrawAiProviderKind::OpenAiCompat => "models",
            DrawAiProviderKind::DashScope => "compatible-mode/v1/models",
        }
    }

    fn client(timeout: std::time::Duration) -> Result<reqwest::blocking::Client, DrawAiError> {
        reqwest::blocking::Client::builder()
            .user_agent(concat!("moss/", env!("CARGO_PKG_VERSION")))
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| {
                DrawAiError::new(DrawAiErrorCode::DrawAiUpstreamFailed, "无法创建网络客户端")
            })
    }

    fn get_json(&self, path: &str) -> Result<serde_json::Value, DrawAiError> {
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(SMALL_TIMEOUT_SECS);
        let remaining = remaining_timeout(deadline, SMALL_TIMEOUT_SECS)?;
        let request = Self::client(remaining)?
            .get(self.url(path))
            .bearer_auth(self.api_key);
        read_json_detailed(request, SMALL_RESPONSE_BYTES, deadline, SMALL_TIMEOUT_SECS)
            .map_err(UpstreamReadError::into_draw_error)
    }

    pub(super) fn post_json_detailed(
        &self,
        path: &str,
        body: &serde_json::Value,
        limit: usize,
        deadline: std::time::Instant,
    ) -> Result<serde_json::Value, UpstreamReadError> {
        let remaining =
            remaining_timeout(deadline, self.timeout_secs).map_err(UpstreamReadError::Fatal)?;
        let request = Self::client(remaining)
            .map_err(UpstreamReadError::Fatal)?
            .post(self.url(path))
            .bearer_auth(self.api_key)
            .json(body);
        read_json_detailed(request, limit, deadline, self.timeout_secs)
    }
}

pub(super) enum UpstreamReadError {
    /// 上游返回非 2xx；`body` 仅限量截取前 8 KiB 供内部参数拒绝识别，绝不回显给用户或日志。
    HttpStatus {
        status: u16,
        body: String,
    },
    Fatal(DrawAiError),
}

impl UpstreamReadError {
    pub(super) fn into_draw_error(self) -> DrawAiError {
        match self {
            Self::HttpStatus { status, .. } => DrawAiError::new(
                DrawAiErrorCode::DrawAiUpstreamFailed,
                upstream_status_message(status),
            ),
            Self::Fatal(err) => err,
        }
    }
}

pub(super) fn remaining_timeout(
    deadline: std::time::Instant,
    budget_secs: u64,
) -> Result<std::time::Duration, DrawAiError> {
    deadline
        .checked_duration_since(std::time::Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| {
            DrawAiError::new(
                DrawAiErrorCode::DrawAiUpstreamTimeout,
                format!("模型服务 {budget_secs} 秒内没有返回，请稍后再试"),
            )
        })
}

/// 识别 HTTP 200 响应里的内嵌错误（OpenAI `error`、DashScope/中转 `code`+`message` 或 `success: false` 且缺少正常数据）。
fn has_embedded_upstream_error(value: &serde_json::Value) -> bool {
    let has_openai_error = |err: &serde_json::Value| match err {
        serde_json::Value::Null | serde_json::Value::Bool(false) => false,
        serde_json::Value::String(s) => !s.trim().is_empty(),
        serde_json::Value::Number(n) => {
            n.as_i64() != Some(0) && n.as_u64() != Some(0) && n.as_f64() != Some(0.0)
        }
        serde_json::Value::Array(items) => !items.is_empty(),
        serde_json::Value::Object(map) => !map.is_empty(),
        serde_json::Value::Bool(true) => true,
    };
    let is_error_code = |code: &serde_json::Value| match code {
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case("0")
                && !trimmed.eq_ignore_ascii_case("200")
                && !trimmed.eq_ignore_ascii_case("ok")
                && !trimmed.eq_ignore_ascii_case("success")
        }
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i != 0 && i != 200
            } else if let Some(u) = n.as_u64() {
                u != 0 && u != 200
            } else if let Some(f) = n.as_f64() {
                f != 0.0 && f != 200.0
            } else {
                false
            }
        }
        _ => false,
    };
    let has_choices_or_data = value.pointer("/choices/0").is_some()
        || value.pointer("/data/choices/0").is_some()
        || value.pointer("/data/0").is_some()
        || value.pointer("/output/choices/0").is_some();
    let has_non_empty_output = value
        .get("output")
        .is_some_and(|v| !v.is_null() && v.as_object().is_none_or(|m| !m.is_empty()));
    if !has_choices_or_data
        && let Some(err) = value.get("error").or_else(|| value.pointer("/data/error"))
        && has_openai_error(err)
    {
        return true;
    }
    if !has_non_empty_output
        && !has_choices_or_data
        && value.get("code").is_some_and(is_error_code)
        && value
            .get("message")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|m| !m.trim().is_empty())
    {
        return true;
    }
    if !has_non_empty_output
        && !has_choices_or_data
        && value.get("success") == Some(&serde_json::Value::Bool(false))
    {
        return true;
    }
    false
}

/// DashScope 统一按源站拼接原生多模态与兼容文本路径；其余协议保留中转自定义路径前缀。
fn normalized_upstream_base(provider: DrawAiProviderKind, raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if provider == DrawAiProviderKind::DashScope
        && let Ok(parsed) = reqwest::Url::parse(trimmed)
    {
        return parsed.origin().ascii_serialization();
    }
    trimmed.to_owned()
}

fn normalized_base_url_for_compare(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_owned()
}

fn service_origin_changed(saved: &DrawAiSettings, next: &DrawAiSettings) -> bool {
    if saved.provider != next.provider {
        return true;
    }
    if normalized_base_url_for_compare(&saved.base_url)
        == normalized_base_url_for_compare(&next.base_url)
    {
        return false;
    }
    match (
        reqwest::Url::parse(saved.base_url.trim()),
        reqwest::Url::parse(next.base_url.trim()),
    ) {
        (Ok(a), Ok(b)) => a.origin() != b.origin(),
        _ => true,
    }
}

const ERROR_SNIPPET_LIMIT: usize = 8 * 1024;

pub(super) fn read_json_detailed(
    request: reqwest::blocking::RequestBuilder,
    limit: usize,
    deadline: std::time::Instant,
    budget_secs: u64,
) -> Result<serde_json::Value, UpstreamReadError> {
    use std::io::Read as _;
    let upstream_failed = |message: String| {
        UpstreamReadError::Fatal(DrawAiError::new(
            DrawAiErrorCode::DrawAiUpstreamFailed,
            message,
        ))
    };
    let response = request.send().map_err(|error| {
        if error.is_timeout() || std::time::Instant::now() >= deadline {
            UpstreamReadError::Fatal(DrawAiError::new(
                DrawAiErrorCode::DrawAiUpstreamTimeout,
                format!("模型服务 {budget_secs} 秒内没有返回，请稍后再试"),
            ))
        } else {
            upstream_failed("无法连接模型服务，请检查网络或接口地址".to_owned())
        }
    })?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let mut snippet = Vec::new();
        let _ = response
            .take(ERROR_SNIPPET_LIMIT as u64)
            .read_to_end(&mut snippet);
        return Err(UpstreamReadError::HttpStatus {
            status,
            body: String::from_utf8_lossy(&snippet).into_owned(),
        });
    }
    let mut bytes = Vec::new();
    let mut limited = response.take(limit as u64 + 1);
    let mut chunk = [0u8; 8192];
    loop {
        if std::time::Instant::now() >= deadline {
            return Err(UpstreamReadError::Fatal(DrawAiError::new(
                DrawAiErrorCode::DrawAiUpstreamTimeout,
                format!("模型服务 {budget_secs} 秒内没有返回完整结果"),
            )));
        }
        match limited.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                bytes.extend_from_slice(&chunk[..n]);
                if bytes.len() > limit {
                    return Err(UpstreamReadError::Fatal(DrawAiError::new(
                        DrawAiErrorCode::DrawAiInvalidOutput,
                        "模型服务返回的内容太大",
                    )));
                }
            }
            Err(error) => {
                if error.kind() == std::io::ErrorKind::TimedOut
                    || std::time::Instant::now() >= deadline
                {
                    return Err(UpstreamReadError::Fatal(DrawAiError::new(
                        DrawAiErrorCode::DrawAiUpstreamTimeout,
                        format!("模型服务 {budget_secs} 秒内没有返回完整结果"),
                    )));
                }
                return Err(upstream_failed("读取模型服务的返回失败".to_owned()));
            }
        }
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| {
        UpstreamReadError::Fatal(DrawAiError::new(
            DrawAiErrorCode::DrawAiInvalidOutput,
            "模型服务返回的不是有效 JSON",
        ))
    })?;
    if has_embedded_upstream_error(&value) {
        return Err(upstream_failed(
            "模型服务返回了错误信息（请检查密钥、模型名或描述）".to_owned(),
        ));
    }
    Ok(value)
}

fn upstream_status_message(status: u16) -> String {
    match status {
        300..=399 => "模型服务要求跳转，已拒绝跟随（请检查接口地址）".to_owned(),
        400 => "模型服务拒绝了这次请求（可能是模型不支持或描述不合规）".to_owned(),
        401 | 403 => "密钥无效或没有权限".to_owned(),
        402 => "账户额度不足".to_owned(),
        404 => "接口地址或模型不存在".to_owned(),
        408 | 504 => "模型服务超时，请稍后再试".to_owned(),
        429 => "请求太频繁，请稍后再试".to_owned(),
        _ => format!("模型服务出错（HTTP {status}）"),
    }
}

impl ApiService {
    fn draw_ai_timeout_secs(&self) -> u64 {
        #[cfg(test)]
        if let Some(secs) = self.draw_ai_timeout_override {
            return secs;
        }
        DRAW_AI_UPSTREAM_TIMEOUT_SECS
    }

    fn can_edit_draw_ai(&self, ctx: &laser_contracts::CallerContext) -> bool {
        self.require_operator_settings_access(ctx).is_none()
    }

    fn draw_ai_api_key(&self) -> Result<Option<String>, DrawAiError> {
        let Some(db) = self.runtime_db.as_ref() else {
            return Ok(None);
        };
        let db = db.lock().map_err(|_| invalid("运行时数据库锁失败"))?;
        Ok(db
            .get_secret(DRAW_AI_API_KEY_SECRET)
            .map_err(|_| invalid("读取密钥失败"))?
            .filter(|key| !key.trim().is_empty()))
    }

    /// 原子读取匹配的画板配置与密钥快照（先拿短锁、严格解析配置，取完立即释放），
    /// 杜绝配置与密钥并发切换时把新密钥错发到旧服务，也杜绝损坏配置回退默认地址误发密钥。
    fn snapshot_draw_ai_config_strict(
        &self,
    ) -> Result<(DrawAiSettings, Option<String>), DrawAiError> {
        let _guard = self
            .draw_ai_config_lock
            .lock()
            .map_err(|_| invalid("AI 生图配置锁失败"))?;
        let settings = read_draw_ai_settings_strict(self.runtime_path.as_deref())?;
        let key = self.draw_ai_api_key()?;
        Ok((settings, key))
    }

    fn draw_ai_status(
        &self,
        ctx: &laser_contracts::CallerContext,
    ) -> Result<DrawAiSettingsStatus, DrawAiError> {
        let _guard = self
            .draw_ai_config_lock
            .lock()
            .map_err(|_| invalid("AI 生图配置锁失败"))?;
        let settings = read_draw_ai_settings(&read_runtime_settings(self.runtime_path.as_deref()));
        Ok(DrawAiSettingsStatus {
            settings,
            has_key: self.draw_ai_api_key()?.is_some(),
            can_edit: self.can_edit_draw_ai(ctx),
        })
    }

    /// `GET /api/draw/ai-settings`：任何已鉴权调用方都能看是否已配置；`can_edit` 只对桌面主窗口为真。
    pub(crate) fn handle_draw_ai_settings_get(
        &self,
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        match self.draw_ai_status(ctx) {
            Ok(status) => http_json(
                200,
                success(serde_json::to_value(status).unwrap_or_default()),
            ),
            Err(error) => error_response(&error),
        }
    }

    /// `POST /api/draw/ai-settings`：`{ settings?, api_key?, delete_api_key? }`，只允许桌面主窗口。
    pub(crate) fn handle_draw_ai_settings_post(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        if !self.can_edit_draw_ai(ctx) {
            return error_response(&DrawAiError::new(
                DrawAiErrorCode::SettingsReadOnly,
                "AI 生图的模型设置只能在电脑端的创作画板里修改",
            ));
        }
        match self.save_draw_ai_settings(body, ctx) {
            Ok(status) => http_json(
                200,
                success(serde_json::to_value(status).unwrap_or_default()),
            ),
            Err(error) => error_response(&error),
        }
    }

    fn save_draw_ai_settings(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Result<DrawAiSettingsStatus, DrawAiError> {
        let mut object =
            crate::http::parse_json_object(body, GENERATE_BODY_LIMIT).map_err(invalid)?;
        let settings = match object.remove("settings") {
            None => None,
            Some(value) => {
                let parsed: DrawAiSettings = serde_json::from_value(value).map_err(|error| {
                    DrawAiError::new(
                        DrawAiErrorCode::InvalidSettings,
                        format!("设置字段不合法：{error}"),
                    )
                })?;
                parsed.validate()?;
                Some(parsed)
            }
        };
        let api_key = match object.remove("api_key") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(key)) => {
                let key = key.trim().to_owned();
                if key.is_empty() || key.len() > 300 || !key.chars().all(|c| c.is_ascii_graphic()) {
                    return Err(DrawAiError::new(
                        DrawAiErrorCode::InvalidSettings,
                        "密钥为空、过长或含空白、中文等非常规字符",
                    ));
                }
                Some(key)
            }
            Some(_) => {
                return Err(DrawAiError::new(
                    DrawAiErrorCode::InvalidSettings,
                    "api_key 必须是字符串",
                ));
            }
        };
        let delete_key = match object.remove("delete_api_key") {
            None => false,
            Some(serde_json::Value::Bool(flag)) => flag,
            Some(_) => {
                return Err(DrawAiError::new(
                    DrawAiErrorCode::InvalidSettings,
                    "delete_api_key 必须是布尔值",
                ));
            }
        };
        if let Some(unknown) = object.keys().next() {
            return Err(DrawAiError::new(
                DrawAiErrorCode::InvalidSettings,
                format!("不认识的字段：{unknown}"),
            ));
        }
        if api_key.is_some() && delete_key {
            return Err(DrawAiError::new(
                DrawAiErrorCode::InvalidSettings,
                "不能同时保存和删除密钥",
            ));
        }
        let Some(runtime) = self.runtime_path.as_deref() else {
            return Err(invalid("没有运行目录，无法保存"));
        };
        let _config_guard = self
            .draw_ai_config_lock
            .lock()
            .map_err(|_| invalid("AI 生图配置锁失败"))?;
        let previous_key = self.draw_ai_api_key()?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64())
            .unwrap_or(0.0);
        let write_secret = |next_key: Option<&str>| -> Result<(), DrawAiError> {
            let Some(db) = self.runtime_db.as_ref() else {
                return Err(invalid("运行时数据库未启用，无法保存密钥"));
            };
            let db = db.lock().map_err(|_| invalid("运行时数据库锁失败"))?;
            let result = match next_key {
                Some(key) => db.set_secret(DRAW_AI_API_KEY_SECRET, key, now),
                None => db.delete_secret(DRAW_AI_API_KEY_SECRET).map(|_| ()),
            };
            result.map_err(|_| invalid("保存密钥失败"))
        };
        // 纯删密钥不读改 settings.json，即使配置已损坏也允许先安全清掉密钥。
        if delete_key && settings.is_none() && api_key.is_none() {
            write_secret(None)?;
            drop(_config_guard);
            return self.draw_ai_status(ctx);
        }
        let previous_section = read_draw_ai_section_strict(Some(runtime))?;
        let (service_changed, previous_raw_value) = match previous_section {
            StrictDrawAiSection::Valid(prev) => {
                let changed = settings
                    .as_ref()
                    .is_some_and(|next| service_origin_changed(&prev, next));
                let raw = serde_json::to_value(&prev).ok();
                (changed, raw)
            }
            StrictDrawAiSection::Corrupt { raw, error } => {
                // 原 draw_ai 段损坏时无法确认旧密钥归属哪个协议/地址：不传新 settings 直接拒绝；
                // 传新 settings 时视同切换服务，已有密钥必须同批更换或显式删除。
                if settings.is_none() {
                    return Err(error);
                }
                (true, Some(raw))
            }
        };
        if service_changed && previous_key.is_some() && api_key.is_none() && !delete_key {
            return Err(DrawAiError::new(
                DrawAiErrorCode::InvalidSettings,
                "已有密钥时切换协议、服务地址或修复损坏配置，请同时填写新密钥或删除旧密钥",
            ));
        }
        let write_settings_value = |value: serde_json::Value| -> Result<(), DrawAiError> {
            laser_runtime::settings_store::update(
                &laser_runtime::settings_store::settings_path(runtime),
                |map| {
                    map.insert(SETTINGS_KEY.to_owned(), value);
                    Ok(())
                },
            )
            .map_err(|_| invalid("写入 settings.json 失败"))
        };
        let write_settings = |target: &DrawAiSettings| -> Result<(), DrawAiError> {
            let value = serde_json::to_value(target).map_err(|_| invalid("设置无法保存"))?;
            write_settings_value(value)
        };
        let restore_previous_settings = || -> bool {
            previous_raw_value
                .clone()
                .is_some_and(|raw| write_settings_value(raw).is_ok())
        };
        // 切换服务并更换密钥时先清旧密钥、再写设置、最后写新密钥；任一步失败尽量回滚，杜绝把新旧密钥错发到另一端。
        if service_changed && api_key.is_some() {
            if previous_key.is_some() {
                write_secret(None)?;
            }
            if let Some(next) = settings.as_ref()
                && let Err(err) = write_settings(next)
            {
                if let Some(old) = previous_key.as_deref() {
                    let _ = write_secret(Some(old));
                }
                return Err(err);
            }
            if let Err(err) = write_secret(api_key.as_deref()) {
                let settings_restored = settings.is_none() || restore_previous_settings();
                if settings_restored && let Some(old) = previous_key.as_deref() {
                    let _ = write_secret(Some(old));
                }
                return Err(err);
            }
        } else if delete_key {
            write_secret(None)?;
            if let Some(next) = settings.as_ref() {
                write_settings(next)?;
            }
        } else {
            if let Some(next) = settings.as_ref() {
                write_settings(next)?;
            }
            if let Some(key) = api_key.as_deref()
                && let Err(err) = write_secret(Some(key))
            {
                if settings.is_some() {
                    let _ = restore_previous_settings();
                }
                return Err(err);
            }
        }
        drop(_config_guard);
        self.draw_ai_status(ctx)
    }

    /// `POST /api/draw/ai-test`：`{ action: "test" | "models" }`，只允许桌面主窗口。
    /// `test` 查询当前密钥信息（不产生费用），`models` 读 OpenRouter 的图片模型列表供下拉选择。
    pub(crate) fn handle_draw_ai_test(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        if !self.can_edit_draw_ai(ctx) {
            return error_response(&DrawAiError::new(
                DrawAiErrorCode::SettingsReadOnly,
                "测试连接只能在电脑端的创作画板里进行",
            ));
        }
        match self.draw_ai_test(body) {
            Ok(value) => http_json(200, success(value)),
            Err(error) => error_response(&error),
        }
    }

    fn draw_ai_test(&self, body: &[u8]) -> Result<serde_json::Value, DrawAiError> {
        let object = crate::http::parse_json_object(body, GENERATE_BODY_LIMIT).map_err(invalid)?;
        let action = object
            .get("action")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("test");
        let (settings, api_key) = self.snapshot_draw_ai_config_strict()?;
        settings.validate()?;
        let Some(api_key) = api_key else {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiNotConfigured,
                "请先填写并保存 AI 生图密钥",
            ));
        };
        let upstream = Upstream::new(
            settings.provider,
            &settings.base_url,
            &api_key,
            self.draw_ai_timeout_secs(),
        );
        match action {
            "test" => {
                let value = upstream.get_json(upstream.test_path())?;
                let shape_ok = match settings.provider {
                    DrawAiProviderKind::OpenRouter => {
                        value.get("data").is_some_and(serde_json::Value::is_object)
                    }
                    DrawAiProviderKind::OpenAiCompat | DrawAiProviderKind::DashScope => {
                        value.get("data").is_some_and(serde_json::Value::is_array)
                    }
                };
                if !shape_ok {
                    return Err(DrawAiError::new(
                        DrawAiErrorCode::DrawAiUpstreamFailed,
                        "模型服务返回了异常响应，请检查接口地址与密钥",
                    ));
                }
                Ok(serde_json::json!({"message": "连接正常，密钥可用"}))
            }
            "models" => {
                let value = upstream.get_json(upstream.models_path())?;
                let is_openrouter = settings.provider == DrawAiProviderKind::OpenRouter;
                let models: Vec<serde_json::Value> = value
                    .get("data")
                    .and_then(serde_json::Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| {
                                let id = item.get("id")?.as_str()?.trim();
                                if id.is_empty() || id.len() > 120 {
                                    return None;
                                }
                                let name = item
                                    .get("name")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or(id);
                                let supports_edit = is_openrouter
                                    && item
                                        .pointer("/supported_parameters/input_references/max")
                                        .and_then(serde_json::Value::as_u64)
                                        .is_some_and(|max| max > 0);
                                Some(serde_json::json!({
                                    "id": id,
                                    "name": name.chars().take(80).collect::<String>(),
                                    "supports_edit": supports_edit,
                                }))
                            })
                            .take(MAX_MODEL_LIST)
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(serde_json::json!({"models": models}))
            }
            _ => Err(invalid("action 只能是 test 或 models")),
        }
    }

    /// `POST /api/draw/ai-parse-instruction`：用已配 `svg_model` 解析一句话微调为 1～3 步确定性动作。
    pub(crate) fn handle_draw_ai_parse_instruction(
        &self,
        body: &[u8],
        pre_parsed: Option<serde_json::Value>,
    ) -> Vec<u8> {
        let object = match take_or_parse_json_object(body, GENERATE_BODY_LIMIT, pre_parsed) {
            Ok(object) => object,
            Err(error) => return error_response(&invalid(error)),
        };
        let request: DrawAiParseInstructionRequest =
            match serde_json::from_value(serde_json::Value::Object(object)) {
                Ok(request) => request,
                Err(error) => {
                    return error_response(&invalid(format!("请求字段不合法：{error}")));
                }
            };
        match self.draw_ai_parse_instruction(&request) {
            Ok(result) => http_json(
                200,
                success(serde_json::to_value(result).unwrap_or_default()),
            ),
            Err(error) => error_response(&error),
        }
    }

    fn draw_ai_parse_instruction(
        &self,
        request: &DrawAiParseInstructionRequest,
    ) -> Result<DrawAiParseInstructionResult, DrawAiError> {
        request.validate()?;
        let (settings, api_key) = self.snapshot_draw_ai_config_strict()?;
        if !settings.enabled {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiDisabled,
                "AI 生图还没开启，请在「AI 生图」弹窗的「模型设置」里打开",
            ));
        }
        settings.validate()?;
        let (Some(api_key), true) = (api_key, settings.has_model_for(DrawAiChannel::TextModel))
        else {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiNotConfigured,
                "还没填密钥或没选 SVG 文本模型",
            ));
        };
        let Some(_busy) = BusyGuard::acquire(&self.draw_ai_busy) else {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiBusy,
                "上一个 AI 请求还在处理，请等它完成",
            ));
        };
        let model = settings.svg_model.trim().to_owned();
        let timeout = self.draw_ai_timeout_secs().min(SMALL_TIMEOUT_SECS);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout);
        let upstream = Upstream::new(settings.provider, &settings.base_url, &api_key, timeout);
        let user_summary = serde_json::json!({
            "instruction": request.instruction.trim(),
            "is_bitmap": request.is_bitmap,
            "current_width_mm": request.current_width_mm,
            "current_height_mm": request.current_height_mm,
            "surface_only_material": request.surface_only_material,
        });
        let content = text::chat_text(
            &upstream,
            text::ChatTextOptions {
                model: &model,
                messages: serde_json::json!([
                    {"role": "system", "content": PARSE_INSTRUCTION_SYSTEM_PROMPT},
                    {"role": "user", "content": user_summary.to_string()},
                ]),
                max_tokens: Some(512),
                allow_length_retry: true,
                empty_message: "模型未返回有效操作，未发起重绘，请换个说法重试",
                truncated_message: "模型推理耗尽输出额度，未发起重绘，请换用更轻量的文本模型",
                deadline,
            },
        )?;
        DrawAiParseInstructionResult::from_model(strip_json_code_fence(&content))
    }

    /// `POST /api/draw/ai-edit`（DA-11，B 路）：选中位图 + 一句话指令，按所选协议图生图，结果按预设清理后原位替换。只改位图；失败不返回半成品。
    pub(crate) fn handle_draw_ai_edit(
        &self,
        body: &[u8],
        pre_parsed: Option<serde_json::Value>,
    ) -> Vec<u8> {
        if body.len() > EDIT_BODY_LIMIT {
            return error_response(&DrawAiError::new(
                DrawAiErrorCode::ImageTooLarge,
                "请求体超过 20 MiB",
            ));
        }
        let object = match take_or_parse_json_object(body, EDIT_BODY_LIMIT, pre_parsed) {
            Ok(object) => object,
            Err(error) => return error_response(&invalid(error)),
        };
        let request: DrawAiEditRequest =
            match serde_json::from_value(serde_json::Value::Object(object)) {
                Ok(request) => request,
                Err(error) => {
                    return error_response(&invalid(format!("请求字段不合法：{error}")));
                }
            };
        match self.draw_ai_edit(&request) {
            Ok(result) => http_json(
                200,
                success(serde_json::to_value(result).unwrap_or_default()),
            ),
            Err(error) => error_response(&error),
        }
    }

    fn draw_ai_edit(
        &self,
        request: &DrawAiEditRequest,
    ) -> Result<DrawAiGenerateResult, DrawAiError> {
        request.validate()?;
        let preset = request.preset.unwrap_or(CraftStylePreset::PhotoEngrave);
        if preset.default_layer() != DrawLayerTarget::Image {
            return Err(invalid(
                "只能改图片（位图）；剪影、印章、几何标牌请重新生成",
            ));
        }
        let (settings, api_key) = self.snapshot_draw_ai_config_strict()?;
        if !settings.enabled {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiDisabled,
                "AI 生图还没开启，请在「AI 生图」弹窗的「模型设置」里打开",
            ));
        }
        settings.validate()?;
        if request
            .expected_provider
            .is_some_and(|expected| expected != settings.provider)
            || request
                .expected_base_url
                .as_deref()
                .is_some_and(|expected| {
                    normalized_base_url_for_compare(expected)
                        != normalized_base_url_for_compare(&settings.base_url)
                })
        {
            return Err(invalid("AI 服务配置已变化，请重新确认后再发送图片"));
        }
        let model = settings.effective_edit_model().to_owned();
        let (Some(api_key), false) = (api_key, model.is_empty()) else {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiNotConfigured,
                "还没填密钥或没选生图模型",
            ));
        };
        let source = crate::draw_ai::decode_image_data_url(&request.image_data_url)?;
        let Some(_busy) = BusyGuard::acquire(&self.draw_ai_busy) else {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiBusy,
                "上一张还在处理，请等它完成",
            ));
        };
        let (w, h) = source.dimensions();
        let long = w.max(h);
        let upload = if long > EDIT_UPLOAD_LONG_PX {
            let scale = f64::from(EDIT_UPLOAD_LONG_PX) / f64::from(long);
            laser_core::image::resize_area(
                &source,
                ((f64::from(w) * scale).round() as u32).max(1),
                ((f64::from(h) * scale).round() as u32).max(1),
            )
        } else {
            source
        };
        let upstream = Upstream::new(
            settings.provider,
            &settings.base_url,
            &api_key,
            self.draw_ai_timeout_secs(),
        );
        let gray = upstream.image(
            &model,
            &edit_prompt(preset, &request.instruction),
            Some((&upload, request.size)),
        )?;
        let mut result = post_process(
            preset,
            &gray,
            request.size.width_mm.max(request.size.height_mm),
            DRAW_AI_DEFAULT_RASTER_PX_PER_MM,
            false,
        )?;
        result.model = model;
        Ok(result)
    }

    /// `POST /api/draw/ai-generate`（DA-08a）。
    pub(crate) fn handle_draw_ai_generate(
        &self,
        body: &[u8],
        pre_parsed: Option<serde_json::Value>,
    ) -> Vec<u8> {
        let object = match take_or_parse_json_object(body, GENERATE_BODY_LIMIT, pre_parsed) {
            Ok(object) => object,
            Err(error) => return error_response(&invalid(error)),
        };
        let request: DrawAiGenerateRequest =
            match serde_json::from_value(serde_json::Value::Object(object)) {
                Ok(request) => request,
                Err(error) => {
                    return error_response(&invalid(format!("请求字段不合法：{error}")));
                }
            };
        match self.draw_ai_generate(&request) {
            Ok(result) => http_json(
                200,
                success(serde_json::to_value(result).unwrap_or_default()),
            ),
            Err(error) => error_response(&error),
        }
    }

    fn draw_ai_generate(
        &self,
        request: &DrawAiGenerateRequest,
    ) -> Result<DrawAiGenerateResult, DrawAiError> {
        request.validate()?;
        let (settings, api_key) = self.snapshot_draw_ai_config_strict()?;
        if !settings.enabled {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiDisabled,
                "AI 生图还没开启，请在「AI 生图」弹窗的「模型设置」里打开",
            ));
        }
        settings.validate()?;
        let channel = request.preset.channel();
        let (Some(api_key), true) = (api_key, settings.has_model_for(channel)) else {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiNotConfigured,
                match channel {
                    DrawAiChannel::ImageModel => "还没填密钥或没选生图模型",
                    DrawAiChannel::TextModel => "还没填密钥或没选 SVG 文本模型",
                },
            ));
        };
        let Some(_busy) = BusyGuard::acquire(&self.draw_ai_busy) else {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiBusy,
                "上一张还在生成，请等它完成",
            ));
        };
        let upstream = Upstream::new(
            settings.provider,
            &settings.base_url,
            &api_key,
            self.draw_ai_timeout_secs(),
        );
        let target_long_side_mm =
            draw_ai_target_long_side_mm(request.target_long_side_mm, request.work_area);
        let px_per_mm = request
            .raster_px_per_mm
            .unwrap_or(DRAW_AI_DEFAULT_RASTER_PX_PER_MM);
        match channel {
            DrawAiChannel::ImageModel => {
                let model = settings.image_model.trim().to_owned();
                let gray =
                    upstream.image(&model, &image_prompt(request.preset, &request.prompt), None)?;
                let mut result = post_process(
                    request.preset,
                    &gray,
                    target_long_side_mm,
                    px_per_mm,
                    request.centerline,
                )?;
                result.model = model;
                Ok(result)
            }
            DrawAiChannel::TextModel => {
                let model = settings.svg_model.trim().to_owned();
                let deadline = std::time::Instant::now()
                    + std::time::Duration::from_secs(self.draw_ai_timeout_secs());
                let content = text::chat_text(
                    &upstream,
                    text::ChatTextOptions {
                        model: &model,
                        messages: serde_json::json!([
                            {"role": "system", "content": SVG_SYSTEM_PROMPT},
                            {"role": "user", "content": format!(
                                "Design a simple geometric sign or badge for laser engraving: {}",
                                request.prompt.trim()
                            )},
                        ]),
                        max_tokens: None,
                        allow_length_retry: false,
                        empty_message: "模型未完成 SVG 生成，请换用文本模型或简化描述后重试",
                        truncated_message: "模型推理耗尽输出额度，未完成 SVG 生成，请换用文本模型后重试",
                        deadline,
                    },
                )?;
                let svg = extract_svg(&content)?;
                let size = svg_size(&svg, target_long_side_mm);
                Ok(DrawAiGenerateResult {
                    preset: request.preset,
                    layer: request.preset.default_layer(),
                    size,
                    output: DrawAiOutput::Svg { svg },
                    stats: CraftPostStats::default(),
                    model,
                    warnings: Vec::new(),
                })
            }
        }
    }
}

/// 剥掉模型偶尔包裹在 JSON 外的单个 Markdown 代码块围栏。
fn strip_json_code_fence(raw: &str) -> &str {
    let trimmed = raw.trim();
    let Some(after_open) = trimmed.strip_prefix("```") else {
        return trimmed;
    };
    let Some(newline) = after_open.find('\n') else {
        return trimmed;
    };
    let rest = &after_open[newline + 1..];
    match rest.trim_end().strip_suffix("```") {
        Some(inner) => inner.trim(),
        None => trimmed,
    }
}

/// 按预设后处理（§2.2），供生图与改图共用。`centerline` 只对线稿生效：提取单线中心线落矢量雕刻层（DA-13）。
pub(crate) fn post_process(
    preset: CraftStylePreset,
    gray: &GrayImage,
    target_long_side_mm: f64,
    px_per_mm: f64,
    centerline: bool,
) -> Result<DrawAiGenerateResult, DrawAiError> {
    let binary = preset.is_binary();
    let cleaned = craft_post::clean(
        gray,
        CleanOptions {
            binary,
            threshold: None,
            min_area_px: None,
            target_long_side_mm,
            px_per_mm,
        },
    )
    .map_err(|error| DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, error.to_string()))?;
    let (w, h) = cleaned.image.dimensions();
    let long = f64::from(w.max(h));
    let size = DrawAiSizeMm {
        width_mm: target_long_side_mm * f64::from(w) / long,
        height_mm: target_long_side_mm * f64::from(h) / long,
    };
    let mut warnings = Vec::new();
    if cleaned.low_resolution {
        warnings.push("模型给的图分辨率不够，按这个尺寸雕刻会有点糊".to_owned());
    }
    if cleaned.stats.removed_island_count > 0 {
        warnings.push(format!(
            "已去掉 {} 处杂点",
            cleaned.stats.removed_island_count
        ));
    }
    let centerline = centerline && preset == CraftStylePreset::LineArt;
    let layer = if centerline {
        DrawLayerTarget::Engrave
    } else {
        preset.default_layer()
    };
    if preset == CraftStylePreset::CutSilhouette && cleaned.stats.dropout_count > 0 {
        warnings.push(format!(
            "沿剪影切割时会掉出 {} 块内部（如字母 O 的中间），需要保留的话请改用雕刻",
            cleaned.stats.dropout_count
        ));
    }
    if preset == CraftStylePreset::CutSilhouette && cleaned.stats.island_count > 1 {
        warnings.push(format!(
            "剪影分成了 {} 块，切下来是分开的几件",
            cleaned.stats.island_count
        ));
    }
    let output = match layer {
        _ if centerline => DrawAiOutput::Svg {
            svg: centerline_svg(&cleaned.image, size)?,
        },
        DrawLayerTarget::Image => DrawAiOutput::Bitmap {
            bitmap: png_bitmap(&cleaned.image)?,
            original_data_url: if binary {
                Some(original_png(gray)?)
            } else {
                None
            },
        },
        DrawLayerTarget::Engrave | DrawLayerTarget::Cut => DrawAiOutput::Svg {
            svg: trace_to_svg(&cleaned.image, size)?,
        },
    };
    Ok(DrawAiGenerateResult {
        preset,
        layer,
        size,
        output,
        stats: cleaned.stats,
        model: String::new(),
        warnings,
    })
}

fn png_bytes(image: &GrayImage) -> Result<Vec<u8>, DrawAiError> {
    let mut png = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|_| invalid("生成 PNG 失败"))?;
    Ok(png.into_inner())
}

fn encode_png(image: &GrayImage) -> Result<String, DrawAiError> {
    Ok(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png_bytes(image)?)
    ))
}

fn png_bitmap(image: &GrayImage) -> Result<DrawAiBitmap, DrawAiError> {
    Ok(DrawAiBitmap {
        image_data_url: encode_png(image)?,
        width_px: image.width(),
        height_px: image.height(),
    })
}

/// 原图存成灰度 PNG，长边不超过 [`ORIGINAL_KEEP_LONG_PX`]（本地重调用，§2.2 / §2.6）。
fn original_png(gray: &GrayImage) -> Result<String, DrawAiError> {
    let (w, h) = gray.dimensions();
    let long = w.max(h);
    if long <= ORIGINAL_KEEP_LONG_PX {
        return encode_png(gray);
    }
    let scale = f64::from(ORIGINAL_KEEP_LONG_PX) / f64::from(long);
    let resized = laser_core::image::resize_area(
        gray,
        ((f64::from(w) * scale).round() as u32).max(1),
        ((f64::from(h) * scale).round() as u32).max(1),
    );
    encode_png(&resized)
}

/// 黑白图描成 SVG（mm 单位，`evenodd` 保留内孔），给剪影切割与印章用。
/// 像素总数超过 `laser_core::trace::TRACE_MAX_PIXELS`（如 2048×2048）时按比例缩小到上限内再描，
/// 并用实际描摹尺寸换算回毫米坐标，不放宽 `trace_binary` 全局上限。
fn trace_to_svg(binary: &GrayImage, size: DrawAiSizeMm) -> Result<String, DrawAiError> {
    let (w, h) = binary.dimensions();
    if w == 0
        || h == 0
        || !size.width_mm.is_finite()
        || !size.height_mm.is_finite()
        || size.width_mm <= 0.0
        || size.height_mm <= 0.0
    {
        return Err(DrawAiError::new(
            DrawAiErrorCode::DrawAiInvalidOutput,
            "图片里没有能描成矢量的内容",
        ));
    }
    let resized_holder: Option<GrayImage> =
        if (w as usize).saturating_mul(h as usize) > laser_core::trace::TRACE_MAX_PIXELS {
            let scale =
                (laser_core::trace::TRACE_MAX_PIXELS as f64 / (f64::from(w) * f64::from(h))).sqrt();
            let mut tw = ((f64::from(w) * scale).floor() as u32).max(1);
            let mut th = ((f64::from(h) * scale).floor() as u32).max(1);
            while (tw as usize).saturating_mul(th as usize) > laser_core::trace::TRACE_MAX_PIXELS {
                if tw >= th && tw > 1 {
                    tw -= 1;
                } else if th > 1 {
                    th -= 1;
                } else {
                    break;
                }
            }
            Some(laser_core::image::resize_area(binary, tw, th))
        } else {
            None
        };
    let (traced, was_resized) = match resized_holder.as_ref() {
        Some(img) => (img, true),
        None => (binary, false),
    };
    let px_per_mm_x = f64::from(traced.width()) / size.width_mm;
    let px_per_mm_y = f64::from(traced.height()) / size.height_mm;
    let bitmap: Vec<Vec<u8>> = traced
        .rows()
        .map(|row| {
            row.map(|p| {
                if was_resized {
                    if p.0[0] < 128 { 255 } else { 0 }
                } else {
                    255 - p.0[0]
                }
            })
            .collect()
        })
        .collect();
    let tolerance = (TRACE_SIMPLIFY_MM * px_per_mm_x.min(px_per_mm_y)).max(0.5);
    let contours = laser_core::trace::trace_binary(&bitmap, tolerance)
        .map_err(|_| DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, "图片描成矢量失败"))?;
    let mut d = String::new();
    for contour in contours.iter().filter(|c| c.points.len() >= 4) {
        for (i, (x, y)) in contour.points.iter().enumerate() {
            let (mx, my) = ((x + 0.5) / px_per_mm_x, (y + 0.5) / px_per_mm_y);
            d.push_str(&format!(
                "{}{:.3} {:.3} ",
                if i == 0 { "M" } else { "L" },
                mx,
                my
            ));
        }
        d.push_str("Z ");
    }
    if d.is_empty() {
        return Err(DrawAiError::new(
            DrawAiErrorCode::DrawAiInvalidOutput,
            "图片里没有能描成矢量的内容",
        ));
    }
    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.3}mm" height="{h:.3}mm" viewBox="0 0 {w:.3} {h:.3}"><path fill="#000000" fill-rule="evenodd" d="{d}"/></svg>"##,
        w = size.width_mm,
        h = size.height_mm,
        d = d.trim_end()
    ))
}

/// 线稿提取单线中心线，写成开放折线 SVG（mm 单位、只描边），落矢量雕刻层刻一遍（DA-13）。
fn centerline_svg(binary: &GrayImage, size: DrawAiSizeMm) -> Result<String, DrawAiError> {
    let px_per_mm = f64::from(binary.width()) / size.width_mm;
    let paths = craft_post::centerline(binary, px_per_mm).map_err(|error| {
        DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, error.to_string())
    })?;
    let mut d = String::new();
    for path in &paths {
        for (i, (x, y)) in path.iter().enumerate() {
            let (mx, my) = ((x + 0.5) / px_per_mm, (y + 0.5) / px_per_mm);
            d.push_str(&format!(
                "{}{:.3} {:.3} ",
                if i == 0 { "M" } else { "L" },
                mx,
                my
            ));
        }
    }
    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.3}mm" height="{h:.3}mm" viewBox="0 0 {w:.3} {h:.3}"><path fill="none" stroke="#000000" stroke-width="0.2" stroke-linecap="round" stroke-linejoin="round" d="{d}"/></svg>"##,
        w = size.width_mm,
        h = size.height_mm,
        d = d.trim_end()
    ))
}

fn is_svg_open_at(bytes: &[u8], pos: usize) -> bool {
    let Some(head) = bytes.get(pos..pos + 4) else {
        return false;
    };
    if !head.eq_ignore_ascii_case(b"<svg") {
        return false;
    }
    matches!(
        bytes.get(pos + 4),
        Some(b' ' | b'\t' | b'\r' | b'\n' | b'>')
    )
}

/// 从 `open_pos`（指向 `<`）扫描到对应标签闭合 `>`，跳过单双引号内的字符；返回 `(gt_pos, self_closing)`。
fn scan_tag_end(bytes: &[u8], open_pos: usize) -> Option<(usize, bool)> {
    let mut i = open_pos + 1;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            let mut prev = i;
            while prev > open_pos + 1 && bytes[prev - 1].is_ascii_whitespace() {
                prev -= 1;
            }
            let self_closing = prev > open_pos + 1 && bytes[prev - 1] == b'/';
            return Some((i, self_closing));
        }
        i += 1;
    }
    None
}

/// 若 `pos` 处是 `</svg>`（允许闭合前有空白），返回闭合 `>` 的字节索引。
fn match_svg_close_at(bytes: &[u8], pos: usize) -> Option<usize> {
    let head = bytes.get(pos..pos + 5)?;
    if !head.eq_ignore_ascii_case(b"</svg") {
        return None;
    }
    let mut i = pos + 5;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    (bytes.get(i) == Some(&b'>')).then_some(i)
}

/// 按 `<svg` / `</svg>` 嵌套深度从文本中提取第一段配对完整的外层 SVG。
/// 返回 `(found_any_open, Option<matched_svg>)`。
fn extract_balanced_svg(text: &str) -> (bool, Option<&str>) {
    let bytes = text.as_bytes();
    let mut found_open = false;
    let mut scan = 0;
    while scan < bytes.len() {
        let Some(rel) = bytes[scan..].iter().position(|&b| b == b'<') else {
            break;
        };
        let start = scan + rel;
        if !is_svg_open_at(bytes, start) {
            scan = start + 1;
            continue;
        }
        found_open = true;
        let Some((open_gt, self_closing)) = scan_tag_end(bytes, start) else {
            scan = start + 4;
            continue;
        };
        if self_closing {
            return (true, Some(text[start..=open_gt].trim()));
        }
        let mut depth: usize = 1;
        let mut cursor = open_gt + 1;
        while cursor < bytes.len() && depth > 0 {
            let Some(next_rel) = bytes[cursor..].iter().position(|&b| b == b'<') else {
                break;
            };
            let pos = cursor + next_rel;
            if is_svg_open_at(bytes, pos) {
                let Some((gt, sc)) = scan_tag_end(bytes, pos) else {
                    break;
                };
                if !sc {
                    depth += 1;
                }
                cursor = gt + 1;
            } else if let Some(close_gt) = match_svg_close_at(bytes, pos) {
                depth -= 1;
                cursor = close_gt + 1;
                if depth == 0 {
                    return (true, Some(text[start..cursor].trim()));
                }
            } else {
                cursor = pos + 1;
            }
        }
        // 前言顺口提到未闭合 `<svg>` 时，跳过它继续尝试后续真正的 `<svg` 起点
        scan = open_gt + 1;
    }
    (found_open, None)
}

/// 提取 Markdown fenced code block（```` ```svg ```` / ```` ```xml ```` / ```` ``` ````）正文列表。
fn extract_svg_fenced_blocks(content: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut offset = 0usize;
    let mut in_block: Option<(bool, usize)> = None;
    for raw_line in content.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let trimmed = raw_line.trim();
        if let Some((eligible, body_start)) = in_block {
            if trimmed.starts_with("```") {
                if eligible && line_start >= body_start {
                    blocks.push(&content[body_start..line_start]);
                }
                in_block = None;
            }
        } else if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let eligible = matches!(lang.as_str(), "" | "svg" | "xml");
            in_block = Some((eligible, offset));
        }
    }
    blocks
}

/// 从模型回复里取出唯一一段 `<svg …</svg>`；优先从 fenced code block（svg / xml / 无语言）提取，
/// 并按 `<svg` / `</svg>` 嵌套深度配对外层闭合；前端仍会走「导入 SVG」同一套清洗（§2.5）。
fn extract_svg(content: &str) -> Result<String, DrawAiError> {
    let invalid_output =
        |message: &str| DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, message);
    let mut saw_open = false;
    for block in extract_svg_fenced_blocks(content) {
        let (opened, matched) = extract_balanced_svg(block);
        saw_open |= opened;
        if let Some(svg) = matched {
            if svg.len() > SVG_MAX_BYTES {
                return Err(invalid_output("模型返回的 SVG 太大"));
            }
            return Ok(svg.to_owned());
        }
    }
    let (opened, matched) = extract_balanced_svg(content);
    saw_open |= opened;
    let svg = match matched {
        Some(value) => value.to_owned(),
        None if saw_open => return Err(invalid_output("模型返回的 SVG 不完整")),
        None => return Err(invalid_output("模型没有返回 SVG，换个描述再试")),
    };
    if svg.len() > SVG_MAX_BYTES {
        return Err(invalid_output("模型返回的 SVG 太大"));
    }
    Ok(svg)
}

/// 按 SVG 的 `viewBox` 宽高比定落画布尺寸；读不到按正方形。
fn svg_size(svg: &str, long_side_mm: f64) -> DrawAiSizeMm {
    let ratio = svg
        .to_ascii_lowercase()
        .find("viewbox=")
        .and_then(|at| {
            let rest = svg.get(at + "viewbox=".len()..)?;
            let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let inner = rest[quote.len_utf8()..].split(quote).next()?;
            let nums: Vec<f64> = inner
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
                .filter_map(|s| s.parse().ok())
                .collect();
            (nums.len() == 4 && nums[2] > 0.0 && nums[3] > 0.0).then(|| nums[2] / nums[3])
        })
        .filter(|r: &f64| r.is_finite() && *r > 0.0)
        .unwrap_or(1.0);
    if ratio >= 1.0 {
        DrawAiSizeMm {
            width_mm: long_side_mm,
            height_mm: long_side_mm / ratio,
        }
    } else {
        DrawAiSizeMm {
            width_mm: long_side_mm * ratio,
            height_mm: long_side_mm,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_carry_preset_constraints() {
        assert!(
            image_prompt(CraftStylePreset::CutSilhouette, " 猫 ").contains("silhouette of: 猫.")
        );
        assert!(image_prompt(CraftStylePreset::LineArt, "猫").contains("no gray tones"));
        assert_eq!(image_prompt(CraftStylePreset::SimpleSvg, " x "), "x");
        let edit = edit_prompt(CraftStylePreset::LineArt, " 戴上帽子 ");
        assert!(edit.contains("戴上帽子.") && edit.contains("no gray tones"));
    }

    #[test]
    fn aspect_ratio_picks_the_nearest_supported_value() {
        assert_eq!(nearest_aspect_ratio(40.0, 40.0), "1:1");
        assert_eq!(nearest_aspect_ratio(60.0, 40.0), "3:2");
        assert_eq!(nearest_aspect_ratio(20.0, 36.0), "9:16");
        assert_eq!(nearest_aspect_ratio(100.0, 10.0), "21:9");
        assert_eq!(nearest_aspect_ratio(1.0, 0.0), "1:1");
    }

    #[test]
    fn svg_extraction_and_size() {
        let svg = extract_svg(
            "Here:\n```svg\n<svg viewBox=\"0 0 200 100\"><path d=\"M0 0\"/></svg>\n```",
        )
        .unwrap();
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
        let size = svg_size(&svg, 50.0);
        assert_eq!((size.width_mm, size.height_mm), (50.0, 25.0));
        let tall = svg_size("<svg viewBox='0,0,10,40'></svg>", 40.0);
        assert_eq!((tall.width_mm, tall.height_mm), (10.0, 40.0));
        // 审查发现：模型回弯引号时按字节切片会崩；现在按正方形兜底
        let curly = svg_size("<svg viewBox=\u{201c}0 0 200 100\u{201d}></svg>", 30.0);
        assert_eq!((curly.width_mm, curly.height_mm), (30.0, 30.0));
        let two = extract_svg("A: <svg><path/></svg> B: <svg><rect/></svg>").unwrap();
        assert_eq!(two, "<svg><path/></svg>", "只取第一段");
        assert_eq!(svg_size("<svg></svg>", 30.0).width_mm, 30.0);
        assert!(extract_svg("no svg here").is_err());
        assert!(extract_svg("<svg>never closed").is_err());
    }

    #[test]
    fn g1_2048_square_silhouette_traces_to_svg_with_accurate_mm_size() {
        // 2048x2048 = 4_194_304 > trace::MAX_PIXELS (4_000_000)
        let mut img = GrayImage::from_pixel(2048, 2048, image::Luma([255]));
        for y in 256..1792 {
            for x in 256..1792 {
                img.put_pixel(x, y, image::Luma([0]));
            }
        }
        let size = DrawAiSizeMm {
            width_mm: 50.0,
            height_mm: 50.0,
        };
        let svg = trace_to_svg(&img, size).expect("2048x2048 剪影应按比例缩小后成功描成 SVG");
        assert!(svg.contains(r#"width="50.000mm""#), "{svg}");
        assert!(svg.contains(r#"height="50.000mm""#), "{svg}");
        assert!(svg.contains(r#"viewBox="0 0 50.000 50.000""#), "{svg}");

        // 验证描出的外框坐标近似落在 [6.25, 43.75] mm 区间（256/2048*50 ~ 1792/2048*50）
        let d_start = svg.find(r#"d=""#).unwrap() + 3;
        let d_end = svg[d_start..].find('"').unwrap() + d_start;
        let nums: Vec<f64> = svg[d_start..d_end]
            .split(|c: char| !matches!(c, '0'..='9' | '.' | '-'))
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f64>().ok())
            .collect();
        assert!(nums.len() >= 8, "至少应有 4 个顶点：{nums:?}");
        let xs: Vec<f64> = nums.iter().step_by(2).copied().collect();
        let ys: Vec<f64> = nums.iter().skip(1).step_by(2).copied().collect();
        let min_x = xs.iter().copied().fold(f64::INFINITY, f64::min);
        let max_x = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let min_y = ys.iter().copied().fold(f64::INFINITY, f64::min);
        let max_y = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!(
            (min_x - 6.25).abs() < 0.3 && (max_x - 43.75).abs() < 0.3,
            "X 范围应贴近 [6.25, 43.75] mm，实际 [{min_x:.3}, {max_x:.3}]"
        );
        assert!(
            (min_y - 6.25).abs() < 0.3 && (max_y - 43.75).abs() < 0.3,
            "Y 范围应贴近 [6.25, 43.75] mm，实际 [{min_y:.3}, {max_y:.3}]"
        );
    }

    #[test]
    fn g7_extract_svg_handles_preamble_mention_fenced_blocks_and_nested_svg() {
        // 1. 正常输出
        let normal =
            extract_svg(r#"<svg viewBox="0 0 40 40"><circle cx="20" cy="20" r="10"/></svg>"#)
                .unwrap();
        assert_eq!(
            normal,
            r#"<svg viewBox="0 0 40 40"><circle cx="20" cy="20" r="10"/></svg>"#
        );

        // 2. 前言提到 <svg> 或 <svg></svg>，正文在 fenced code block（svg / xml / 无语言）里
        let preamble_fenced = "好的，我为你生成了 <svg></svg> 标牌，标签 <svg-demo> 不要误认：\n```xml\n<svg viewBox=\"0 0 50 50\"><rect width=\"50\" height=\"50\"/></svg>\n```";
        assert_eq!(
            extract_svg(preamble_fenced).unwrap(),
            r#"<svg viewBox="0 0 50 50"><rect width="50" height="50"/></svg>"#
        );

        // 3. 无 fenced block，但前言里顺口提到了未闭合的 `<svg>` 与 `<svgx>`
        let preamble_plain = "下面是用 `<svg>` 和 <svgx> 写的图形：\n<svg viewBox=\"0 0 20 20\"><path d=\"M0 0 L20 20\"/></svg>";
        assert_eq!(
            extract_svg(preamble_plain).unwrap(),
            r#"<svg viewBox="0 0 20 20"><path d="M0 0 L20 20"/></svg>"#
        );

        // 4. 嵌套 <svg> 必须匹配到最外层 </svg>
        let nested = r#"<svg viewBox="0 0 60 60"><svg x="10" y="10" width="20" height="20"><rect width="20" height="20"/></svg><path d="M0 0 L60 60"/></svg>"#;
        assert_eq!(extract_svg(nested).unwrap(), nested);
    }

    #[test]
    fn upstream_statuses_are_short_and_never_echo_bodies() {
        assert_eq!(upstream_status_message(401), "密钥无效或没有权限");
        assert_eq!(upstream_status_message(402), "账户额度不足");
        assert!(upstream_status_message(302).contains("拒绝跟随"));
        assert_eq!(upstream_status_message(500), "模型服务出错（HTTP 500）");
    }
}
