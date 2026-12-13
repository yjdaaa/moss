//! 创作画板 AI 生图：配置、密钥、测试连接与云端生成（设计文档 `docs/integration/draw-ai-design.md`
//! §2.1 / §2.2 / §2.4 / §2.5，DA-07 / DA-08a）。第一版只接 OpenRouter（r113 ⑧）。
//!
//! - 配置存 `settings.json` 的 `draw_ai` 段（默认关闭），密钥只存 SQLite `app_secrets` 的
//!   `draw_ai_api_key`，接口只回 `has_key`，不读取其他功能的密钥（§2.7 ④）。
//! - 改配置、测试连接只允许经来源校验的桌面主窗口（与 `/api/settings` 同一门禁）；生成只产生画布素材，
//!   局域网与配对手机都能调用（r113 ⑤）。
//! - 上游请求禁止跟随重定向、90 秒超时、同一时刻只允许一个；错误只回简短中文，不含密钥、完整地址或上游原文。

use base64::Engine as _;
use image::GrayImage;
use laser_contracts::draw_ai::{
    CraftPostStats, CraftStylePreset, DRAW_AI_DEFAULT_RASTER_PX_PER_MM, DRAW_AI_MAX_IMAGE_BYTES,
    DRAW_AI_UPSTREAM_TIMEOUT_SECS, DrawAiBitmap, DrawAiChannel, DrawAiEditRequest, DrawAiError,
    DrawAiErrorCode, DrawAiGenerateRequest, DrawAiGenerateResult, DrawAiOutput, DrawAiSettings,
    DrawAiSettingsStatus, DrawAiSizeMm, DrawLayerTarget, draw_ai_target_long_side_mm,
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

/// 读配置（缺省或格式不对时用默认值，即关闭）。
pub(crate) fn read_draw_ai_settings(
    map: &serde_json::Map<String, serde_json::Value>,
) -> DrawAiSettings {
    map.get(SETTINGS_KEY)
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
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

/// OpenRouter 客户端：禁止重定向；错误按状态码给简短中文，不回显上游正文。
struct Upstream<'a> {
    base_url: &'a str,
    api_key: &'a str,
    /// 生成请求的超时（秒），正式为 [`DRAW_AI_UPSTREAM_TIMEOUT_SECS`]，测试可调短。
    timeout_secs: u64,
}

impl Upstream<'_> {
    fn url(&self, path: &str) -> String {
        format!("{}/{}", self.base_url.trim().trim_end_matches('/'), path)
    }

    fn client(timeout_secs: u64) -> Result<reqwest::blocking::Client, DrawAiError> {
        reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(timeout_secs))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| {
                DrawAiError::new(DrawAiErrorCode::DrawAiUpstreamFailed, "无法创建网络客户端")
            })
    }

    fn get_json(&self, path: &str) -> Result<serde_json::Value, DrawAiError> {
        let request = Self::client(SMALL_TIMEOUT_SECS)?
            .get(self.url(path))
            .bearer_auth(self.api_key);
        read_json(request, SMALL_RESPONSE_BYTES, SMALL_TIMEOUT_SECS)
    }

    fn post_json(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, DrawAiError> {
        let request = Self::client(self.timeout_secs)?
            .post(self.url(path))
            .bearer_auth(self.api_key)
            .json(body);
        read_json(request, UPSTREAM_MAX_RESPONSE_BYTES, self.timeout_secs)
    }
}

fn read_json(
    request: reqwest::blocking::RequestBuilder,
    limit: usize,
    timeout_secs: u64,
) -> Result<serde_json::Value, DrawAiError> {
    use std::io::Read as _;
    let upstream_failed =
        |message: String| DrawAiError::new(DrawAiErrorCode::DrawAiUpstreamFailed, message);
    let response = request.send().map_err(|error| {
        if error.is_timeout() {
            DrawAiError::new(
                DrawAiErrorCode::DrawAiUpstreamTimeout,
                format!("模型服务 {timeout_secs} 秒内没有返回，请稍后再试"),
            )
        } else {
            upstream_failed("无法连接模型服务，请检查网络或接口地址".to_owned())
        }
    })?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(upstream_failed(upstream_status_message(status)));
    }
    let mut bytes = Vec::new();
    response
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::TimedOut {
                DrawAiError::new(
                    DrawAiErrorCode::DrawAiUpstreamTimeout,
                    format!("模型服务 {timeout_secs} 秒内没有返回完整结果"),
                )
            } else {
                upstream_failed("读取模型服务的返回失败".to_owned())
            }
        })?;
    if bytes.len() > limit {
        return Err(DrawAiError::new(
            DrawAiErrorCode::DrawAiInvalidOutput,
            "模型服务返回的内容太大",
        ));
    }
    serde_json::from_slice(&bytes).map_err(|_| {
        DrawAiError::new(
            DrawAiErrorCode::DrawAiInvalidOutput,
            "模型服务返回的不是有效 JSON",
        )
    })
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

    fn draw_ai_status(
        &self,
        ctx: &laser_contracts::CallerContext,
    ) -> Result<DrawAiSettingsStatus, DrawAiError> {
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
        if api_key.is_some() || delete_key {
            let Some(db) = self.runtime_db.as_ref() else {
                return Err(invalid("运行时数据库未启用，无法保存密钥"));
            };
            let db = db.lock().map_err(|_| invalid("运行时数据库锁失败"))?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_secs_f64())
                .unwrap_or(0.0);
            let result = match api_key.as_deref() {
                Some(key) => db.set_secret(DRAW_AI_API_KEY_SECRET, key, now),
                None => db.delete_secret(DRAW_AI_API_KEY_SECRET).map(|_| ()),
            };
            result.map_err(|_| invalid("保存密钥失败"))?;
        }
        if let Some(settings) = settings {
            let value = serde_json::to_value(&settings).map_err(|_| invalid("设置无法保存"))?;
            laser_runtime::settings_store::update(
                &laser_runtime::settings_store::settings_path(runtime),
                |map| {
                    map.insert(SETTINGS_KEY.to_owned(), value);
                    Ok(())
                },
            )
            .map_err(|_| invalid("写入 settings.json 失败"))?;
        }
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
        let settings = read_draw_ai_settings(&read_runtime_settings(self.runtime_path.as_deref()));
        settings.validate()?;
        let Some(api_key) = self.draw_ai_api_key()? else {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiNotConfigured,
                "请先填写并保存 OpenRouter 密钥",
            ));
        };
        let upstream = Upstream {
            base_url: &settings.base_url,
            api_key: &api_key,
            timeout_secs: self.draw_ai_timeout_secs(),
        };
        match action {
            "test" => {
                upstream.get_json("key")?;
                Ok(serde_json::json!({"message": "连接正常，密钥可用"}))
            }
            "models" => {
                let value = upstream.get_json("images/models")?;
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
                                let supports_edit = item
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

    /// `POST /api/draw/ai-edit`（DA-11，B 路）：选中位图 + 一句话指令，经 OpenRouter Images 的
    /// `input_references` 图生图，结果按预设清理后原位替换。只改位图；失败不返回半成品。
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
        let settings = read_draw_ai_settings(&read_runtime_settings(self.runtime_path.as_deref()));
        if !settings.enabled {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiDisabled,
                "AI 生图还没开启，请在「AI 生图」弹窗的「模型设置」里打开",
            ));
        }
        settings.validate()?;
        let model = settings.effective_edit_model().to_owned();
        let (Some(api_key), false) = (self.draw_ai_api_key()?, model.is_empty()) else {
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
        let payload = serde_json::json!({
            "model": model,
            "prompt": edit_prompt(preset, &request.instruction),
            "n": 1,
            "response_format": "b64_json",
            "aspect_ratio": nearest_aspect_ratio(request.size.width_mm, request.size.height_mm),
            "input_references": [{"type": "image_url", "image_url": {"url": encode_png(&upload)?}}],
        });
        let upstream = Upstream {
            base_url: &settings.base_url,
            api_key: &api_key,
            timeout_secs: self.draw_ai_timeout_secs(),
        };
        let value = upstream.post_json("images", &payload)?;
        let gray = image_from_response(&value)?;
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
        let settings = read_draw_ai_settings(&read_runtime_settings(self.runtime_path.as_deref()));
        if !settings.enabled {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiDisabled,
                "AI 生图还没开启，请在「AI 生图」弹窗的「模型设置」里打开",
            ));
        }
        settings.validate()?;
        let channel = request.preset.channel();
        let api_key = self.draw_ai_api_key()?;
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
        let upstream = Upstream {
            base_url: &settings.base_url,
            api_key: &api_key,
            timeout_secs: self.draw_ai_timeout_secs(),
        };
        let target_long_side_mm =
            draw_ai_target_long_side_mm(request.target_long_side_mm, request.work_area);
        let px_per_mm = request
            .raster_px_per_mm
            .unwrap_or(DRAW_AI_DEFAULT_RASTER_PX_PER_MM);
        match channel {
            DrawAiChannel::ImageModel => {
                let model = settings.image_model.trim().to_owned();
                let payload = serde_json::json!({
                    "model": model,
                    "prompt": image_prompt(request.preset, &request.prompt),
                    "n": 1,
                    "response_format": "b64_json",
                    "aspect_ratio": "1:1",
                });
                let value = upstream.post_json("images", &payload)?;
                let gray = image_from_response(&value)?;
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
                let payload = serde_json::json!({
                    "model": model,
                    "messages": [
                        {"role": "system", "content": SVG_SYSTEM_PROMPT},
                        {"role": "user", "content": format!(
                            "Design a simple geometric sign or badge for laser engraving: {}",
                            request.prompt.trim()
                        )},
                    ],
                });
                let value = upstream.post_json("chat/completions", &payload)?;
                let content = value
                    .pointer("/choices/0/message/content")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                let svg = extract_svg(content)?;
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

/// 取 `data[0].b64_json`，限体积后限尺寸解码。只给了 URL 时不去下载（§2.5：第一版固定 b64_json）。
fn image_from_response(value: &serde_json::Value) -> Result<GrayImage, DrawAiError> {
    let invalid_output =
        |message: &str| DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, message);
    let first = value
        .pointer("/data/0")
        .ok_or_else(|| invalid_output("模型没有返回图片（可能被内容策略拦下），换个描述再试"))?;
    let Some(encoded) = first.get("b64_json").and_then(serde_json::Value::as_str) else {
        return Err(invalid_output("模型只返回了下载链接，没有返回图片数据"));
    };
    if encoded.len() / 4 * 3 > DRAW_AI_MAX_IMAGE_BYTES {
        return Err(invalid_output("模型返回的图片超过 20 MiB"));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|_| invalid_output("模型返回的图片数据不是合法的 base64"))?;
    craft_post::decode_limited(&bytes)
        .map_err(|error| DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, error.to_string()))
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

fn encode_png(image: &GrayImage) -> Result<String, DrawAiError> {
    let mut png = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|_| invalid("生成 PNG 失败"))?;
    Ok(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png.into_inner())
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
fn trace_to_svg(binary: &GrayImage, size: DrawAiSizeMm) -> Result<String, DrawAiError> {
    let px_per_mm = f64::from(binary.width()) / size.width_mm;
    let bitmap: Vec<Vec<u8>> = binary
        .rows()
        .map(|row| row.map(|p| 255 - p.0[0]).collect())
        .collect();
    let tolerance = (TRACE_SIMPLIFY_MM * px_per_mm).max(0.5);
    let contours = laser_core::trace::trace_binary(&bitmap, tolerance)
        .map_err(|_| DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, "图片描成矢量失败"))?;
    let mut d = String::new();
    for contour in contours.iter().filter(|c| c.points.len() >= 4) {
        for (i, (x, y)) in contour.points.iter().enumerate() {
            let (mx, my) = ((x + 0.5) / px_per_mm, (y + 0.5) / px_per_mm);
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

/// 从模型回复里取出唯一一段 `<svg …</svg>`；前端仍会走「导入 SVG」同一套清洗（§2.5）。
fn extract_svg(content: &str) -> Result<String, DrawAiError> {
    let invalid_output =
        |message: &str| DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, message);
    let lower = content.to_ascii_lowercase();
    let start = lower
        .find("<svg")
        .ok_or_else(|| invalid_output("模型没有返回 SVG，换个描述再试"))?;
    let end = lower[start..]
        .find("</svg>")
        .map(|offset| start + offset)
        .ok_or_else(|| invalid_output("模型返回的 SVG 不完整"))?
        + "</svg>".len();
    let svg = content[start..end].trim().to_owned();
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
    fn upstream_statuses_are_short_and_never_echo_bodies() {
        assert_eq!(upstream_status_message(401), "密钥无效或没有权限");
        assert_eq!(upstream_status_message(402), "账户额度不足");
        assert!(upstream_status_message(302).contains("拒绝跟随"));
        assert_eq!(upstream_status_message(500), "模型服务出错（HTTP 500）");
    }
}
