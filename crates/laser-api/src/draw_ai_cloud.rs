//! 创作画板 AI 生图：配置、密钥、测试连接、指令解析与云端生成（设计文档
//! `docs/integration/draw-ai-design.md` §2.1 / §2.2 / §2.3 / §2.4 / §2.5，DA-07 / DA-08a / DA-11）。
//! 支持 OpenRouter、OpenAI 兼容中转与阿里云百炼 DashScope 同步多模态协议。
//!
//! - 配置存 `settings.json` 的 `draw_ai` 段（默认关闭），密钥只存 SQLite `app_secrets` 的
//!   `draw_ai_api_key`，接口只回 `has_key`，不读取其他功能的密钥（§2.7 ④）。
//! - 改配置、测试连接只允许经来源校验的桌面主窗口（与 `/api/settings` 同一门禁）；生成、解析与改图只处理画布素材，
//!   局域网与配对手机都能调用（r113 ⑤）。
//! - 上游请求禁止跟随重定向、90 秒超时（指令解析 15 秒）、同一时刻只允许一个；错误只回简短中文，不含密钥、完整地址或上游原文。

pub(crate) mod async_upstream;
mod text;

use base64::Engine as _;
use image::GrayImage;
use laser_contracts::draw_ai::{
    CraftPostStats, CraftStylePreset, DRAW_AI_DEFAULT_RASTER_PX_PER_MM,
    DRAW_AI_UPSTREAM_TIMEOUT_SECS, DrawAiBitmap, DrawAiCancelRequest, DrawAiChannel,
    DrawAiChannelReadiness, DrawAiChannelStatus, DrawAiEditRequest, DrawAiError, DrawAiErrorCode,
    DrawAiExpectedTarget, DrawAiGenerateRequest, DrawAiGenerateResult, DrawAiOutput,
    DrawAiParseInstructionRequest, DrawAiParseInstructionResult, DrawAiProviderKind,
    DrawAiSettings, DrawAiSettingsStatus, DrawAiSizeMm, DrawAiTargetScope, DrawLayerTarget,
    draw_ai_target_long_side_mm,
};
use laser_core::craft_post::{self, CleanOptions};
use moss_ai_protocol::capability::ModelEndpointKind;
use moss_ai_protocol::registry::{ImageApiDialect, ModelProviderRecord, ProviderProtocolFamily};

use crate::ai_tasks::{
    CancelTaskOutcome, RegisterTaskError, RegisteredAiTask, SlowPermit, caller_identity_key,
    generate_request_id,
};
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

fn is_loopback_base_url(base_url: &str) -> bool {
    reqwest::Url::parse(base_url.trim())
        .ok()
        .and_then(|u| u.host_str().map(moss_ai_protocol::ssrf::is_loopback_host))
        .unwrap_or(false)
}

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

struct ResolvedDrawOutbound {
    protocol: ProviderProtocolFamily,
    base_url: String,
    api_key: Option<String>,
    strict_local_gateway: bool,
    model: String,
    image_dialect: ImageApiDialect,
    model_prefers_chat_image: bool,
    /// 统一采用 `moss_ai_protocol::dialect::credential_fingerprint(api_key)` 单向指纹隔离五维方言缓存（防账本 `key_revision=1` 撞号）。
    credential_fingerprint: u64,
    /// 账本来源已核验的绑定范围；发送前每个真实最终 URL（含异步轮询）都必须重算并与之一致（`None` 仅旧独立配置）。
    verified_scope: Option<moss_ai_protocol::registry::CredentialBindingScope>,
    /// 自环端口黑名单快照（仅与 `verified_scope` 配套使用）。
    forbid_ports: Vec<u16>,
    /// Phase 4 / PR-11：仅 `draw_text` 槽位允许的单层已核验备用目标（`draw_image` 恒为 `None`）。
    fallback: Option<Box<ResolvedDrawOutbound>>,
}

impl ResolvedDrawOutbound {
    fn to_async_target(
        &self,
        timeout_secs: u64,
        #[cfg(test)] poll_override_ms: Option<u64>,
    ) -> async_upstream::AsyncDrawTarget {
        async_upstream::AsyncDrawTarget {
            protocol: self.protocol,
            base_url: self.base_url.clone(),
            api_key: self.api_key.clone(),
            strict_local_gateway: self.strict_local_gateway,
            model: self.model.clone(),
            image_dialect: self.image_dialect,
            model_prefers_chat_image: self.model_prefers_chat_image,
            credential_fingerprint: self.credential_fingerprint,
            verified_scope: self.verified_scope.clone(),
            forbid_ports: self.forbid_ports.clone(),
            timeout_secs,
            #[cfg(test)]
            poll_interval_override_ms: poll_override_ms,
        }
    }
}

pub(crate) struct PreparedDrawAiGenerate {
    request: DrawAiGenerateRequest,
    channel: DrawAiChannel,
    target: ResolvedDrawOutbound,
    permit: SlowPermit,
    task: RegisteredAiTask,
}

pub(crate) struct PreparedDrawAiEdit {
    request: DrawAiEditRequest,
    preset: CraftStylePreset,
    target: ResolvedDrawOutbound,
    permit: SlowPermit,
    task: RegisteredAiTask,
}

pub(crate) struct PreparedDrawAiParseInstruction {
    request: DrawAiParseInstructionRequest,
    target: ResolvedDrawOutbound,
    permit: SlowPermit,
    task: RegisteredAiTask,
}

pub(crate) struct PreparedDrawAiTest {
    action: String,
    provider: DrawAiProviderKind,
    url: String,
    api_key: String,
    permit: SlowPermit,
}

fn model_prefers_chat_image_endpoint(provider: &ModelProviderRecord, model_id: &str) -> bool {
    let Some(entry) = provider.models.iter().find(|item| item.id == model_id) else {
        return false;
    };
    let has_chat = entry
        .supported_endpoints
        .contains(&ModelEndpointKind::ChatCompletions);
    let has_images = entry
        .supported_endpoints
        .contains(&ModelEndpointKind::ImagesGenerations)
        || entry
            .supported_endpoints
            .contains(&ModelEndpointKind::ImagesEdits);
    has_chat && !has_images
}

fn validate_image_dialect_for_protocol(
    protocol: ProviderProtocolFamily,
    dialect: ImageApiDialect,
) -> Result<(), String> {
    match (protocol, dialect) {
        (_, ImageApiDialect::Auto) => Ok(()),
        (
            ProviderProtocolFamily::OpenRouter
            | ProviderProtocolFamily::OpenAiCompat
            | ProviderProtocolFamily::LocalGateway,
            ImageApiDialect::ImagesEndpoint | ImageApiDialect::ChatMultimodal,
        ) => Ok(()),
        (ProviderProtocolFamily::DashScope, _) => {
            Err("阿里云百炼按确切模型版本自动分流，请将生图方言保持为「自动」".into())
        }
        (ProviderProtocolFamily::GeminiNative, _) => Err(
            "Google Gemini 原生协议固定使用 :generateContent，请将生图方言保持为「自动」".into(),
        ),
        (_, ImageApiDialect::AsyncTask) => {
            Err("当前协议族不支持异步任务生图方言，请设为「自动」、标准生图或 Chat 多模态".into())
        }
    }
}

/// DashScope 规范化基础地址：统一剥离尾部 `/compatible-mode/v1`、`/api/v1`、`/v1` 等协议后缀并保留中转租户路径前缀；
/// 官方裸域仍收敛为 `https://dashscope.aliyuncs.com`，其余协议保留原始路径前缀。
fn normalized_upstream_base(provider: DrawAiProviderKind, raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if provider == DrawAiProviderKind::DashScope {
        let api_base = moss_ai_protocol::url::dashscope_api_base_url(trimmed);
        if let Some(prefix) = api_base.strip_suffix("/api/v1") {
            return prefix.to_owned();
        }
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

fn legacy_protocol_family(provider: DrawAiProviderKind) -> ProviderProtocolFamily {
    match provider {
        DrawAiProviderKind::OpenRouter => ProviderProtocolFamily::OpenRouter,
        DrawAiProviderKind::OpenAiCompat => ProviderProtocolFamily::OpenAiCompat,
        DrawAiProviderKind::DashScope => ProviderProtocolFamily::DashScope,
    }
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
        // 四态 fail-closed（断言 A03）：账本若曾初始化且已损坏，旧 /api/draw/ai-test 亦必须拒绝外发
        if let Some(db_mutex) = self.runtime_db.as_ref() {
            let db = db_mutex.lock().map_err(|_| invalid("运行时数据库锁失败"))?;
            laser_runtime::provider_registry::evaluate_registry_lifecycle(&db).map_err(|err| {
                DrawAiError::new(DrawAiErrorCode::InvalidSettings, err.user_message())
            })?;
        }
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
        let has_key = self.draw_ai_api_key()?.is_some();
        let (draw_image, draw_edit, draw_text, registry_revision) =
            self.compute_draw_channel_statuses(&settings, has_key);
        Ok(DrawAiSettingsStatus {
            settings,
            has_key,
            can_edit: self.can_edit_draw_ai(ctx),
            draw_image: Some(draw_image),
            draw_edit: Some(draw_edit),
            draw_text: Some(draw_text),
            registry_revision,
        })
    }

    fn compute_draw_channel_statuses(
        &self,
        settings: &DrawAiSettings,
        legacy_has_key: bool,
    ) -> (
        DrawAiChannelStatus,
        DrawAiChannelStatus,
        DrawAiChannelStatus,
        Option<u64>,
    ) {
        use laser_runtime::provider_registry::ProviderRegistryError;
        use moss_ai_protocol::registry::{KeyRequirement, ModelSlotKind, SlotBinding};

        let legacy_channel = |model: &str, check_image_edit: Option<bool>| -> DrawAiChannelStatus {
            let trimmed = model.trim();
            let (readiness, reason) = if !legacy_has_key || trimmed.is_empty() {
                (DrawAiChannelReadiness::Unconfigured, None)
            } else if settings.provider == DrawAiProviderKind::DashScope
                && let Some(is_edit) = check_image_edit
                && let Err(err_reason) =
                    moss_ai_protocol::image_async_task::resolve_dashscope_image_route(
                        trimmed, is_edit,
                    )
            {
                (DrawAiChannelReadiness::Invalid, Some(err_reason))
            } else {
                (DrawAiChannelReadiness::Ready, None)
            };
            DrawAiChannelStatus {
                readiness,
                binding_mode: "legacy_standalone".into(),
                provider_id: None,
                provider_name: None,
                protocol: Some(settings.provider.as_str().into()),
                model: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
                binding_scope: None,
                reason,
            }
        };

        let invalid_all = |reason: String| {
            let make = || DrawAiChannelStatus {
                readiness: DrawAiChannelReadiness::Invalid,
                binding_mode: "registry_ref".into(),
                provider_id: None,
                provider_name: None,
                protocol: None,
                model: None,
                binding_scope: None,
                reason: Some(reason.clone()),
            };
            (make(), make(), make(), None)
        };

        let snap = match crate::ai_providers::read_registry_snapshot_for_draw(self) {
            Ok(Some(snap)) => snap,
            Ok(None) => {
                return (
                    legacy_channel(&settings.image_model, Some(false)),
                    legacy_channel(settings.effective_edit_model(), Some(true)),
                    legacy_channel(&settings.svg_model, None),
                    Some(0),
                );
            }
            Err(ProviderRegistryError::CorruptedOrInconsistent(detail)) => {
                return invalid_all(format!("统一供应商账本状态异常：{detail}"));
            }
            Err(err) => {
                return invalid_all(err.user_message());
            }
        };

        let eval_slot = |slot_kind: ModelSlotKind,
                         legacy_model: &str,
                         use_edit_model: bool|
         -> DrawAiChannelStatus {
            match snap.slots.get(slot_kind.as_str()) {
                Some(SlotBinding::LegacyStandalone {}) => legacy_channel(
                    legacy_model,
                    (slot_kind == ModelSlotKind::DrawImage).then_some(use_edit_model),
                ),
                Some(SlotBinding::RegistryRef {
                    provider_id,
                    model_id,
                    expected_binding_scope,
                    extras,
                    ..
                }) => {
                    let chosen_model = if use_edit_model {
                        extras
                            .edit_model_id
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(model_id.as_str())
                    } else {
                        model_id.as_str()
                    };
                    let Some(prov) = snap.providers.iter().find(|p| p.record.id == *provider_id)
                    else {
                        return DrawAiChannelStatus {
                            readiness: DrawAiChannelReadiness::Invalid,
                            binding_mode: "registry_ref".into(),
                            provider_id: Some(provider_id.clone()),
                            provider_name: None,
                            protocol: None,
                            model: Some(chosen_model.to_owned()),
                            binding_scope: None,
                            reason: Some("引用的供应商已不存在，请重新绑定".into()),
                        };
                    };
                    let scope = DrawAiTargetScope {
                        protocol: prov.record.binding_scope.protocol.as_str().into(),
                        canonical_origin: prov.record.binding_scope.canonical_origin.clone(),
                        approved_service_path_prefix: prov
                            .record
                            .binding_scope
                            .approved_service_path_prefix
                            .clone(),
                    };
                    let (readiness, reason) = if !prov.record.enabled {
                        (
                            DrawAiChannelReadiness::Disabled,
                            Some(format!("供应商「{}」已停用", prov.record.name)),
                        )
                    } else if prov.record.binding_scope != *expected_binding_scope {
                        (
                            DrawAiChannelReadiness::Invalid,
                            Some("供应商地址或租户路径已变化，请重新确认绑定".into()),
                        )
                    } else if prov.record.key_requirement == KeyRequirement::Required
                        && !prov.has_key
                    {
                        (
                            DrawAiChannelReadiness::Invalid,
                            Some(format!("供应商「{}」缺少 API Key", prov.record.name)),
                        )
                    } else if chosen_model.trim().is_empty() {
                        (
                            DrawAiChannelReadiness::Unconfigured,
                            Some("尚未选择模型".into()),
                        )
                    } else if slot_kind == ModelSlotKind::DrawImage
                        && let Err(reason) = validate_image_dialect_for_protocol(
                            prov.record.protocol,
                            extras.image_dialect.unwrap_or(ImageApiDialect::Auto),
                        )
                    {
                        (DrawAiChannelReadiness::Invalid, Some(reason))
                    } else if prov.record.protocol == ProviderProtocolFamily::DashScope
                        && slot_kind == ModelSlotKind::DrawImage
                        && let Err(reason) =
                            moss_ai_protocol::image_async_task::resolve_dashscope_image_route(
                                chosen_model,
                                use_edit_model,
                            )
                    {
                        (DrawAiChannelReadiness::Invalid, Some(reason))
                    } else {
                        (DrawAiChannelReadiness::Ready, None)
                    };
                    DrawAiChannelStatus {
                        readiness,
                        binding_mode: "registry_ref".into(),
                        provider_id: Some(prov.record.id.clone()),
                        provider_name: Some(prov.record.name.clone()),
                        protocol: Some(prov.record.protocol.as_str().into()),
                        model: Some(chosen_model.to_owned()),
                        binding_scope: Some(scope),
                        reason,
                    }
                }
                None => DrawAiChannelStatus {
                    readiness: DrawAiChannelReadiness::Invalid,
                    binding_mode: "registry_ref".into(),
                    provider_id: None,
                    provider_name: None,
                    protocol: None,
                    model: None,
                    binding_scope: None,
                    reason: Some("账本缺少该用途槽位记录".into()),
                },
            }
        };

        (
            eval_slot(ModelSlotKind::DrawImage, &settings.image_model, false),
            eval_slot(
                ModelSlotKind::DrawImage,
                settings.effective_edit_model(),
                true,
            ),
            eval_slot(ModelSlotKind::DrawText, &settings.svg_model, false),
            Some(snap.registry_revision),
        )
    }

    #[cfg(test)]
    pub(crate) fn resolve_draw_outbound_target_for_test(
        &self,
        channel: DrawAiChannel,
        is_edit: bool,
    ) -> Result<async_upstream::AsyncDrawTarget, DrawAiError> {
        self.resolve_draw_outbound_target(channel, is_edit, None, (None, None))
            .map(|r| r.to_async_target(15, None))
    }

    /// 统一解析画板生图 / 改图 / 文本解析的有效出站目标（严格遵循锁序 (1) draw_ai_config_lock -> (3) runtime_db，
    /// 解析完立即释放全部锁再执行网络 I/O；`RegistryRef` 改图强制校验完整 `expected_target`，断言 A06）。
    fn resolve_draw_outbound_target(
        &self,
        channel: DrawAiChannel,
        is_edit: bool,
        expected_target: Option<&DrawAiExpectedTarget>,
        expected_legacy: (Option<DrawAiProviderKind>, Option<&str>),
    ) -> Result<ResolvedDrawOutbound, DrawAiError> {
        use laser_runtime::provider_registry::{
            SlotResolution, evaluate_registry_lifecycle, resolve_slot_for_outbound,
        };
        use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily};

        let slot_kind = match channel {
            DrawAiChannel::ImageModel => ModelSlotKind::DrawImage,
            DrawAiChannel::TextModel => ModelSlotKind::DrawText,
        };
        let forbid_ports = self.self_forbid_loopback_ports();

        let _guard = self
            .draw_ai_config_lock
            .lock()
            .map_err(|_| invalid("AI 生图配置锁失败"))?;
        let settings = read_draw_ai_settings_strict(self.runtime_path.as_deref())?;
        if !settings.enabled {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiDisabled,
                "AI 生图还没开启，请在「AI 生图」弹窗的「模型设置」里打开",
            ));
        }

        if let Some(db_mutex) = self.runtime_db.as_ref() {
            let db = db_mutex.lock().map_err(|_| invalid("运行时数据库锁失败"))?;
            let meta = evaluate_registry_lifecycle(&db).map_err(|err| {
                DrawAiError::new(DrawAiErrorCode::InvalidSettings, err.user_message())
            })?;

            // I10 & I11：在解析出站凭据之前优先校验改图目标版本/模式漂移（409 draw_ai_target_changed）
            // 与 draw_text 槽位失效阻断，确保改址未重绑时也返回 409 且 0 次上传，且停用/失效文本槽不能绕过改图。
            if is_edit && meta.initialized {
                let snap = laser_runtime::provider_registry::read_registry_snapshot(&db).map_err(
                    |err| DrawAiError::new(DrawAiErrorCode::InvalidSettings, err.user_message()),
                )?;
                match snap.slots.get(ModelSlotKind::DrawImage.as_str()) {
                    Some(moss_ai_protocol::registry::SlotBinding::RegistryRef {
                        provider_id,
                        ..
                    }) => {
                        if let Some(prov) =
                            snap.providers.iter().find(|p| p.record.id == *provider_id)
                        {
                            let prov_scope = DrawAiTargetScope {
                                protocol: prov.record.binding_scope.protocol.as_str().into(),
                                canonical_origin: prov
                                    .record
                                    .binding_scope
                                    .canonical_origin
                                    .clone(),
                                approved_service_path_prefix: prov
                                    .record
                                    .binding_scope
                                    .approved_service_path_prefix
                                    .clone(),
                            };
                            let matched = expected_target.is_some_and(|exp| {
                                exp.provider_id == *provider_id
                                    && exp.protocol == prov.record.protocol.as_str()
                                    && exp.binding_scope == prov_scope
                                    && exp.registry_revision == meta.registry_revision
                            });
                            if !matched {
                                return Err(DrawAiError::new(
                                    DrawAiErrorCode::DrawAiTargetChanged,
                                    "AI 改图目标服务（协议、源站、租户路径或账本版本）已变化，请重新确认后再上传图片",
                                ));
                            }
                        }
                    }
                    Some(moss_ai_protocol::registry::SlotBinding::LegacyStandalone {})
                        if expected_target.is_some() =>
                    {
                        return Err(DrawAiError::new(
                            DrawAiErrorCode::DrawAiTargetChanged,
                            "AI 改图目标服务已从统一账本切换为旧独立配置，请重新确认后再上传图片",
                        ));
                    }
                    _ => {}
                }

                // I11：draw_text 处于 disabled 或 invalid 状态时直接中止改图（兑现 api-contracts.md §3.2c）
                if let Some(moss_ai_protocol::registry::SlotBinding::RegistryRef {
                    provider_id: text_pid,
                    expected_binding_scope: text_slot_scope,
                    ..
                }) = snap.slots.get(ModelSlotKind::DrawText.as_str())
                {
                    let Some(text_prov) = snap.providers.iter().find(|p| p.record.id == *text_pid)
                    else {
                        return Err(DrawAiError::new(
                            DrawAiErrorCode::InvalidSettings,
                            "画板文字/SVG 槽位引用的供应商已不存在，已中止改图",
                        ));
                    };
                    if !text_prov.record.enabled {
                        return Err(DrawAiError::new(
                            DrawAiErrorCode::DrawAiDisabled,
                            format!(
                                "画板文字/SVG 槽位供应商「{}」已停用，已中止改图，请先恢复或切换后再试",
                                text_prov.record.name
                            ),
                        ));
                    }
                    if text_prov.record.binding_scope != *text_slot_scope {
                        return Err(DrawAiError::new(
                            DrawAiErrorCode::InvalidSettings,
                            "画板文字/SVG 槽位地址或租户路径已变化，已中止改图，请先重新确认绑定",
                        ));
                    }
                    if text_prov.record.key_requirement
                        == moss_ai_protocol::registry::KeyRequirement::Required
                        && !text_prov.has_key
                    {
                        return Err(DrawAiError::new(
                            DrawAiErrorCode::InvalidSettings,
                            format!(
                                "画板文字/SVG 槽位供应商「{}」缺少 API Key，已中止改图",
                                text_prov.record.name
                            ),
                        ));
                    }
                }
            }

            let mut captured_prefers_chat_image = false;
            let res = resolve_slot_for_outbound(&db, slot_kind, &forbid_ports, |p, m, e| {
                let base = p.base_url.trim().trim_end_matches('/');
                let chosen_model = if is_edit {
                    e.edit_model_id
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(m)
                } else {
                    m
                };
                if chosen_model.trim().is_empty() {
                    return Err(
                        laser_runtime::provider_registry::ProviderRegistryError::InvalidInput(
                            "当前账本槽位尚未选择模型".into(),
                        ),
                    );
                }
                let dialect = e.image_dialect.unwrap_or(ImageApiDialect::Auto);
                let prefers_chat = model_prefers_chat_image_endpoint(p, chosen_model);
                captured_prefers_chat_image = prefers_chat;
                if channel == DrawAiChannel::ImageModel {
                    validate_image_dialect_for_protocol(p.protocol, dialect).map_err(
                        laser_runtime::provider_registry::ProviderRegistryError::InvalidInput,
                    )?;
                }
                match (p.protocol, channel) {
                    (ProviderProtocolFamily::DashScope, DrawAiChannel::ImageModel) => {
                        let route =
                            moss_ai_protocol::image_async_task::resolve_dashscope_image_route(
                                chosen_model,
                                is_edit,
                            )
                            .map_err(
                                laser_runtime::provider_registry::ProviderRegistryError::InvalidInput,
                            )?;
                        Ok(moss_ai_protocol::image_async_task::dashscope_async_submit_url(
                            base, route,
                        ))
                    }
                    (ProviderProtocolFamily::DashScope, DrawAiChannel::TextModel) => {
                        Ok(async_upstream::text_chat_url(p.protocol, base))
                    }
                    (ProviderProtocolFamily::GeminiNative, _) => {
                        moss_ai_protocol::image_gemini::gemini_generate_content_url(
                            base,
                            chosen_model,
                        )
                        .map_err(
                            laser_runtime::provider_registry::ProviderRegistryError::InvalidInput,
                        )
                    }
                    (ProviderProtocolFamily::OpenRouter, DrawAiChannel::ImageModel) => {
                        let use_chat = matches!(dialect, ImageApiDialect::ChatMultimodal)
                            || (matches!(dialect, ImageApiDialect::Auto) && prefers_chat);
                        if use_chat {
                            Ok(format!("{base}/chat/completions"))
                        } else {
                            Ok(format!("{base}/images"))
                        }
                    }
                    (_, DrawAiChannel::ImageModel) => {
                        let use_chat = matches!(dialect, ImageApiDialect::ChatMultimodal)
                            || (matches!(dialect, ImageApiDialect::Auto) && prefers_chat);
                        if use_chat {
                            Ok(format!("{base}/chat/completions"))
                        } else {
                            let suffix = if is_edit {
                                "images/edits"
                            } else {
                                "images/generations"
                            };
                            Ok(format!("{base}/{suffix}"))
                        }
                    }
                    (_, DrawAiChannel::TextModel) => Ok(format!("{base}/chat/completions")),
                }
            })
            .map_err(|err| {
                let code = match err {
                    laser_runtime::provider_registry::ProviderRegistryError::ProviderDisabled(
                        _,
                    ) => DrawAiErrorCode::DrawAiDisabled,
                    laser_runtime::provider_registry::ProviderRegistryError::InvalidInput(_) => {
                        DrawAiErrorCode::InvalidSettings
                    }
                    _ => DrawAiErrorCode::DrawAiNotConfigured,
                };
                DrawAiError::new(code, err.user_message())
            })?;

            if let SlotResolution::UseRegistry(target) = res {
                // 断言 A06：RegistryRef 改图必须携带完整 expected_target 且字段与账本版本逐项一致，否则 409 且 0 次上传
                if is_edit {
                    let current_scope = DrawAiTargetScope {
                        protocol: target.outbound.binding_scope.protocol.as_str().into(),
                        canonical_origin: target.outbound.binding_scope.canonical_origin.clone(),
                        approved_service_path_prefix: target
                            .outbound
                            .binding_scope
                            .approved_service_path_prefix
                            .clone(),
                    };
                    let matched = expected_target.is_some_and(|exp| {
                        exp.provider_id == target.outbound.provider_id
                            && exp.protocol == target.outbound.protocol.as_str()
                            && exp.binding_scope == current_scope
                            && exp.registry_revision == meta.registry_revision
                    });
                    if !matched {
                        return Err(DrawAiError::new(
                            DrawAiErrorCode::DrawAiTargetChanged,
                            "AI 改图目标服务（协议、源站、租户路径或账本版本）已变化，请重新确认后再上传图片",
                        ));
                    }
                }
                let strict_local_gateway = target.outbound.protocol
                    == ProviderProtocolFamily::LocalGateway
                    || is_loopback_base_url(&target.outbound.base_url);
                let image_dialect = target.extras.image_dialect.unwrap_or(ImageApiDialect::Auto);
                let model = if is_edit {
                    target
                        .extras
                        .edit_model_id
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(target.model_id.as_str())
                        .to_owned()
                } else {
                    target.model_id
                };
                if model.trim().is_empty() {
                    return Err(DrawAiError::new(
                        DrawAiErrorCode::DrawAiNotConfigured,
                        "当前账本槽位尚未选择模型",
                    ));
                }
                let api_key = target.outbound.api_key().map(str::to_owned);
                // Phase 4 / PR-11：仅 draw_text 解析并实时核验单层备用槽（主槽健康时若备用停用/失效则忽略备用，绝不阻断主槽也绝不向失效备用发网）
                let resolved_fallback = if slot_kind == ModelSlotKind::DrawText
                    && let Some(ref fb) = target.fallback
                {
                    laser_runtime::provider_registry::resolve_fallback_for_outbound(
                        &db,
                        fb,
                        &forbid_ports,
                        |fb_prov, fb_model| {
                            let base = fb_prov.base_url.trim().trim_end_matches('/');
                            match fb_prov.protocol {
                                ProviderProtocolFamily::DashScope => {
                                    let api = moss_ai_protocol::url::dashscope_api_base_url(base);
                                    let prefix = api.strip_suffix("/api/v1").unwrap_or(base);
                                    Ok(format!("{prefix}/compatible-mode/v1/chat/completions"))
                                }
                                ProviderProtocolFamily::GeminiNative => {
                                    moss_ai_protocol::image_gemini::gemini_generate_content_url(
                                        base, fb_model,
                                    )
                                    .map_err(
                                        laser_runtime::provider_registry::ProviderRegistryError::InvalidInput,
                                    )
                                }
                                _ => Ok(format!("{base}/chat/completions")),
                            }
                        },
                    )
                    .ok()
                    .map(|fb_out| {
                        let fb_key = fb_out.api_key().map(str::to_owned);
                        let fb_cred_fp = moss_ai_protocol::dialect::credential_fingerprint(
                            fb_key.as_deref().unwrap_or(""),
                        );
                        let fb_strict_local_gateway =
                            fb_out.protocol == ProviderProtocolFamily::LocalGateway
                                || is_loopback_base_url(&fb_out.base_url);
                        Box::new(ResolvedDrawOutbound {
                            protocol: fb_out.protocol,
                            base_url: fb_out.base_url,
                            api_key: fb_key,
                            strict_local_gateway: fb_strict_local_gateway,
                            model: fb.model_id.clone(),
                            image_dialect: ImageApiDialect::Auto,
                            model_prefers_chat_image: false,
                            credential_fingerprint: fb_cred_fp,
                            verified_scope: Some(fb_out.binding_scope.clone()),
                            forbid_ports: forbid_ports.clone(),
                            fallback: None,
                        })
                    })
                } else {
                    None
                };
                let cred_fp = moss_ai_protocol::dialect::credential_fingerprint(
                    api_key.as_deref().unwrap_or(""),
                );
                return Ok(ResolvedDrawOutbound {
                    protocol: target.outbound.protocol,
                    base_url: target.outbound.base_url,
                    api_key,
                    strict_local_gateway,
                    model,
                    image_dialect,
                    model_prefers_chat_image: captured_prefers_chat_image,
                    credential_fingerprint: cred_fp,
                    verified_scope: Some(target.outbound.binding_scope.clone()),
                    forbid_ports: forbid_ports.clone(),
                    fallback: resolved_fallback,
                });
            }
        }

        // LegacyStandalone / Uninitialized 路径（保持既有契约 100% 兼容）
        let legacy_key = self.draw_ai_api_key()?;
        settings.validate()?;
        if is_edit {
            // 断言 A06 双向跨模式防护：确认时是 RegistryRef，发送前若被切回 LegacyStandalone 必须 409 拒发（0 次上传）
            if expected_target.is_some() {
                return Err(DrawAiError::new(
                    DrawAiErrorCode::DrawAiTargetChanged,
                    "AI 改图目标服务已从统一账本切换为旧独立配置，请重新确认后再上传图片",
                ));
            }
            let (exp_provider, exp_base_url) = expected_legacy;
            if exp_provider.is_some_and(|expected| expected != settings.provider)
                || exp_base_url.is_some_and(|expected| {
                    normalized_base_url_for_compare(expected)
                        != normalized_base_url_for_compare(&settings.base_url)
                })
            {
                return Err(invalid("AI 服务配置已变化，请重新确认后再发送图片"));
            }
        }
        let model = match (channel, is_edit) {
            (DrawAiChannel::ImageModel, true) => settings.effective_edit_model().to_owned(),
            (DrawAiChannel::ImageModel, false) => settings.image_model.trim().to_owned(),
            (DrawAiChannel::TextModel, _) => settings.svg_model.trim().to_owned(),
        };
        let (Some(api_key), false) = (legacy_key, model.is_empty()) else {
            return Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiNotConfigured,
                match channel {
                    DrawAiChannel::ImageModel => "还没填密钥或没选生图模型",
                    DrawAiChannel::TextModel => "还没填密钥或没选 SVG 文本模型",
                },
            ));
        };
        let legacy_cred_fp = moss_ai_protocol::dialect::credential_fingerprint(&api_key);
        Ok(ResolvedDrawOutbound {
            protocol: legacy_protocol_family(settings.provider),
            base_url: normalized_upstream_base(settings.provider, &settings.base_url),
            api_key: Some(api_key),
            strict_local_gateway: false,
            model,
            image_dialect: ImageApiDialect::Auto,
            model_prefers_chat_image: false,
            credential_fingerprint: legacy_cred_fp,
            verified_scope: None,
            forbid_ports: Vec::new(),
            fallback: None,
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

    /// `POST /api/draw/ai-cancel`：取消当前调用方发起的在途画板 AI 任务（断言 A10）。
    /// 绝不进入慢许可池，≤ 50 ms 内响应「取消已受理」；底层异步 I/O 丢弃并在退出 Drop 后释放忙锁。
    pub(crate) fn handle_draw_ai_cancel(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        let object = match crate::http::parse_json_object(body, 4 * 1024) {
            Ok(object) => object,
            Err(error) => return error_response(&invalid(error)),
        };
        let req: DrawAiCancelRequest =
            match serde_json::from_value(serde_json::Value::Object(object)) {
                Ok(v) => v,
                Err(error) => {
                    return error_response(&invalid(format!("请求字段不合法：{error}")));
                }
            };
        if let Err(err) = req.validate() {
            return error_response(&err);
        }
        let caller_key = caller_identity_key(ctx);
        match self
            .ai_tasks
            .cancel(&caller_key, req.request_id.trim(), req.task_generation)
        {
            CancelTaskOutcome::Forbidden => http_json(
                403,
                failure(
                    "无权取消其他调用方发起的 AI 任务",
                    Some(serde_json::json!({"error_code": "ai_cancel_forbidden"})),
                ),
            ),
            CancelTaskOutcome::Accepted { task_generation } => http_json(
                200,
                success(serde_json::json!({
                    "cancelled": true,
                    "status": "accepted",
                    "request_id": req.request_id.trim(),
                    "task_generation": task_generation,
                    "message": "已受理取消，正在终止等待（云端已受理的异步生图可能仍计费）",
                })),
            ),
            CancelTaskOutcome::AcceptedPending => http_json(
                200,
                success(serde_json::json!({
                    "cancelled": true,
                    "status": "accepted_pending",
                    "request_id": req.request_id.trim(),
                    "message": "已受理取消请求",
                })),
            ),
            CancelTaskOutcome::AlreadyCancelled => http_json(
                200,
                success(serde_json::json!({
                    "cancelled": true,
                    "status": "already_cancelled",
                    "request_id": req.request_id.trim(),
                    "message": "任务已处于取消中",
                })),
            ),
            CancelTaskOutcome::AlreadyFinished => http_json(
                200,
                success(serde_json::json!({
                    "cancelled": true,
                    "status": "already_finished",
                    "request_id": req.request_id.trim(),
                    "message": "任务已结束",
                })),
            ),
            CancelTaskOutcome::StaleGeneration => http_json(
                200,
                success(serde_json::json!({
                    "cancelled": false,
                    "status": "stale_generation",
                    "request_id": req.request_id.trim(),
                    "message": "取消请求对应旧任务代次，已忽略且不影响当前任务",
                })),
            ),
        }
    }

    pub(crate) fn prepare_draw_ai_test(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Result<PreparedDrawAiTest, Vec<u8>> {
        if !self.can_edit_draw_ai(ctx) {
            return Err(error_response(&DrawAiError::new(
                DrawAiErrorCode::SettingsReadOnly,
                "测试连接只能在电脑端的创作画板里进行",
            )));
        }
        let object = crate::http::parse_json_object(body, GENERATE_BODY_LIMIT)
            .map_err(|e| error_response(&invalid(e)))?;
        let action = object
            .get("action")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("test")
            .to_owned();
        if action != "test" && action != "models" {
            return Err(error_response(&invalid("action 只能是 test 或 models")));
        }
        let (settings, api_key) = self
            .snapshot_draw_ai_config_strict()
            .map_err(|e| error_response(&e))?;
        settings.validate().map_err(|e| error_response(&e))?;
        let Some(api_key) = api_key else {
            return Err(error_response(&DrawAiError::new(
                DrawAiErrorCode::DrawAiNotConfigured,
                "请先填写并保存 AI 生图密钥",
            )));
        };
        let Some(permit) = self.ai_probe_permits.try_acquire() else {
            return Err(http_json(
                429,
                failure(
                    "当前已有过多测试连接或模型刷新在进行，请稍后再试",
                    Some(serde_json::json!({"error_code": "ai_probe_busy"})),
                ),
            ));
        };
        let base = normalized_upstream_base(settings.provider, &settings.base_url);
        let path = match (action.as_str(), settings.provider) {
            ("test", DrawAiProviderKind::OpenRouter) => "key",
            ("test", DrawAiProviderKind::OpenAiCompat) => "models",
            ("test", DrawAiProviderKind::DashScope) => "compatible-mode/v1/models",
            ("models", DrawAiProviderKind::OpenRouter) => "images/models",
            ("models", DrawAiProviderKind::OpenAiCompat) => "models",
            ("models", DrawAiProviderKind::DashScope) => "compatible-mode/v1/models",
            _ => unreachable!(),
        };
        let url = format!("{}/{}", base.trim_end_matches('/'), path);
        Ok(PreparedDrawAiTest {
            action,
            provider: settings.provider,
            url,
            api_key,
            permit,
        })
    }

    pub(crate) fn execute_draw_ai_test(
        &self,
        prepared: PreparedDrawAiTest,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Vec<u8> {
        let rt = match self.ai_runtime() {
            Ok(rt) => rt,
            Err(msg) => {
                return error_response(&DrawAiError::new(
                    DrawAiErrorCode::DrawAiUpstreamFailed,
                    msg,
                ));
            }
        };
        let shutdown = std::sync::Arc::clone(&self.shutdown_requested);
        let (_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let PreparedDrawAiTest {
            action,
            provider,
            url,
            api_key,
            permit,
        } = prepared;
        let proto = legacy_protocol_family(provider);
        let result = rt.block_on(async move {
            let _permit = permit;
            let deadline =
                std::time::Instant::now() + std::time::Duration::from_secs(SMALL_TIMEOUT_SECS);
            async_upstream::run_cancellable(cancel_rx, disconnect_rx, shutdown, async move {
                let value = async_upstream::get_json_async(
                    &url,
                    proto,
                    Some(&api_key),
                    SMALL_RESPONSE_BYTES,
                    deadline,
                    SMALL_TIMEOUT_SECS,
                )
                .await?;
                match action.as_str() {
                    "test" => {
                        let shape_ok = match provider {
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
                        let is_openrouter = provider == DrawAiProviderKind::OpenRouter;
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
                                                .pointer(
                                                    "/supported_parameters/input_references/max",
                                                )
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
            })
            .await
        });
        match result {
            Ok(value) => http_json(200, success(value)),
            Err(error) => error_response(&error),
        }
    }

    /// `POST /api/draw/ai-test`：`{ action: "test" | "models" }`，只允许桌面主窗口。
    pub(crate) fn handle_draw_ai_test(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        match self.prepare_draw_ai_test(body, ctx) {
            Ok(prepared) => self.execute_draw_ai_test(prepared, None),
            Err(reject) => reject,
        }
    }

    pub(crate) fn prepare_draw_ai_parse_instruction(
        &self,
        body: &[u8],
        pre_parsed: Option<serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Result<PreparedDrawAiParseInstruction, Vec<u8>> {
        let object = take_or_parse_json_object(body, GENERATE_BODY_LIMIT, pre_parsed)
            .map_err(|e| error_response(&invalid(e)))?;
        let request: DrawAiParseInstructionRequest =
            serde_json::from_value(serde_json::Value::Object(object))
                .map_err(|e| error_response(&invalid(format!("请求字段不合法：{e}"))))?;
        request.validate().map_err(|e| error_response(&e))?;
        let target = self
            .resolve_draw_outbound_target(DrawAiChannel::TextModel, false, None, (None, None))
            .map_err(|e| error_response(&e))?;
        let Some(permit) = self.ai_text_permits.try_acquire() else {
            return Err(error_response(&DrawAiError::new(
                DrawAiErrorCode::DrawAiBusy,
                "当前文本解析请求过多，请稍候再试",
            )));
        };
        let req_id = request
            .request_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(generate_request_id);
        let task = match self.ai_tasks.register(caller_identity_key(ctx), req_id) {
            Ok(t) => t,
            Err(RegisterTaskError::PreCancelled) => {
                return Err(error_response(&DrawAiError::new(
                    DrawAiErrorCode::DrawAiCancelled,
                    "请求在发起前已被取消",
                )));
            }
            Err(RegisterTaskError::DuplicateActiveRequestId) => {
                return Err(error_response(&DrawAiError::new(
                    DrawAiErrorCode::DrawAiBusy,
                    "相同 request_id 的请求仍在处理中",
                )));
            }
        };
        Ok(PreparedDrawAiParseInstruction {
            request,
            target,
            permit,
            task,
        })
    }

    pub(crate) fn execute_draw_ai_parse_instruction(
        &self,
        prepared: PreparedDrawAiParseInstruction,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Vec<u8> {
        let rt = match self.ai_runtime() {
            Ok(rt) => rt,
            Err(msg) => {
                return error_response(&DrawAiError::new(
                    DrawAiErrorCode::DrawAiUpstreamFailed,
                    msg,
                ));
            }
        };
        let timeout = self.draw_ai_timeout_secs().min(SMALL_TIMEOUT_SECS);
        let async_target = prepared.target.to_async_target(
            timeout,
            #[cfg(test)]
            self.draw_ai_poll_interval_override_ms,
        );
        let fallback_target = prepared.target.fallback.as_deref().map(|fb| {
            fb.to_async_target(
                timeout,
                #[cfg(test)]
                self.draw_ai_poll_interval_override_ms,
            )
        });
        let shutdown = std::sync::Arc::clone(&self.shutdown_requested);
        let PreparedDrawAiParseInstruction {
            request,
            permit,
            task,
            ..
        } = prepared;
        let cancel_rx = task.cancel_rx.clone();
        let result = rt.block_on(async move {
            let _permit = permit;
            let _task = task;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout);
            let user_summary = serde_json::json!({
                "instruction": request.instruction.trim(),
                "is_bitmap": request.is_bitmap,
                "current_width_mm": request.current_width_mm,
                "current_height_mm": request.current_height_mm,
                "surface_only_material": request.surface_only_material,
            });
            let (content, _used_model) =
                async_upstream::run_cancellable(cancel_rx, disconnect_rx, shutdown, async move {
                    let user_str = user_summary.to_string();
                    text::execute_draw_text_with_fallback_async(
                        &async_target,
                        fallback_target.as_ref(),
                        PARSE_INSTRUCTION_SYSTEM_PROMPT,
                        &user_str,
                        Some(512),
                        true,
                        "模型未返回有效操作，未发起重绘，请换个说法重试",
                        "模型推理耗尽输出额度，未发起重绘，请换用更轻量的文本模型",
                        deadline,
                    )
                    .await
                })
                .await?;
            DrawAiParseInstructionResult::from_model(strip_json_code_fence(&content))
        });
        match result {
            Ok(res) => http_json(200, success(serde_json::to_value(res).unwrap_or_default())),
            Err(error) => error_response(&error),
        }
    }

    /// `POST /api/draw/ai-parse-instruction`：用已配 `svg_model` 解析一句话微调为 1～3 步确定性动作。
    pub(crate) fn handle_draw_ai_parse_instruction(
        &self,
        body: &[u8],
        pre_parsed: Option<serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        match self.prepare_draw_ai_parse_instruction(body, pre_parsed, ctx) {
            Ok(prepared) => self.execute_draw_ai_parse_instruction(prepared, None),
            Err(reject) => reject,
        }
    }

    pub(crate) fn prepare_draw_ai_edit(
        &self,
        body: &[u8],
        pre_parsed: Option<serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Result<PreparedDrawAiEdit, Vec<u8>> {
        if body.len() > EDIT_BODY_LIMIT {
            return Err(error_response(&DrawAiError::new(
                DrawAiErrorCode::ImageTooLarge,
                "请求体超过 20 MiB",
            )));
        }
        let object = take_or_parse_json_object(body, EDIT_BODY_LIMIT, pre_parsed)
            .map_err(|e| error_response(&invalid(e)))?;
        let request: DrawAiEditRequest = serde_json::from_value(serde_json::Value::Object(object))
            .map_err(|e| error_response(&invalid(format!("请求字段不合法：{e}"))))?;
        request.validate().map_err(|e| error_response(&e))?;
        let preset = request.preset.unwrap_or(CraftStylePreset::PhotoEngrave);
        if preset.default_layer() != DrawLayerTarget::Image {
            return Err(error_response(&invalid(
                "只能改图片（位图）；剪影、印章、几何标牌请重新生成",
            )));
        }
        let target = self
            .resolve_draw_outbound_target(
                DrawAiChannel::ImageModel,
                true,
                request.expected_target.as_ref(),
                (
                    request.expected_provider,
                    request.expected_base_url.as_deref(),
                ),
            )
            .map_err(|e| error_response(&e))?;
        let Some(permit) = self.ai_image_permits.try_acquire() else {
            return Err(error_response(&DrawAiError::new(
                DrawAiErrorCode::DrawAiBusy,
                "上一张还在处理，请等它完成",
            )));
        };
        let req_id = request
            .request_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(generate_request_id);
        let task = match self.ai_tasks.register(caller_identity_key(ctx), req_id) {
            Ok(t) => t,
            Err(RegisterTaskError::PreCancelled) => {
                return Err(error_response(&DrawAiError::new(
                    DrawAiErrorCode::DrawAiCancelled,
                    "请求在发起前已被取消",
                )));
            }
            Err(RegisterTaskError::DuplicateActiveRequestId) => {
                return Err(error_response(&DrawAiError::new(
                    DrawAiErrorCode::DrawAiBusy,
                    "相同 request_id 的请求仍在处理中",
                )));
            }
        };
        Ok(PreparedDrawAiEdit {
            request,
            preset,
            target,
            permit,
            task,
        })
    }

    pub(crate) fn execute_draw_ai_edit(
        &self,
        prepared: PreparedDrawAiEdit,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Vec<u8> {
        let rt = match self.ai_runtime() {
            Ok(rt) => rt,
            Err(msg) => {
                return error_response(&DrawAiError::new(
                    DrawAiErrorCode::DrawAiUpstreamFailed,
                    msg,
                ));
            }
        };
        let timeout = self.draw_ai_timeout_secs();
        let async_target = prepared.target.to_async_target(
            timeout,
            #[cfg(test)]
            self.draw_ai_poll_interval_override_ms,
        );
        let model_name = prepared.target.model.clone();
        let shutdown = std::sync::Arc::clone(&self.shutdown_requested);
        let PreparedDrawAiEdit {
            request,
            preset,
            permit,
            task,
            ..
        } = prepared;
        let cancel_rx = task.cancel_rx.clone();
        let result = rt.block_on(async move {
            let _permit = permit;
            let _task = task;
            let source = crate::draw_ai::decode_image_data_url(&request.image_data_url)?;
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
            let prompt = edit_prompt(preset, &request.instruction);
            let size = request.size;
            let gray =
                async_upstream::run_cancellable(cancel_rx, disconnect_rx, shutdown, async move {
                    async_upstream::execute_async_image(
                        &async_target,
                        &prompt,
                        Some((&upload, size)),
                        None,
                    )
                    .await
                })
                .await?;
            let mut result = post_process(
                preset,
                &gray,
                request.size.width_mm.max(request.size.height_mm),
                DRAW_AI_DEFAULT_RASTER_PX_PER_MM,
                false,
            )?;
            result.model = model_name;
            Ok(result)
        });
        match result {
            Ok(res) => http_json(200, success(serde_json::to_value(res).unwrap_or_default())),
            Err(error) => error_response(&error),
        }
    }

    /// `POST /api/draw/ai-edit`（DA-11，B 路）：选中位图 + 一句话指令，按所选协议图生图，结果按预设清理后原位替换。只改位图；失败不返回半成品。
    pub(crate) fn handle_draw_ai_edit(
        &self,
        body: &[u8],
        pre_parsed: Option<serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        match self.prepare_draw_ai_edit(body, pre_parsed, ctx) {
            Ok(prepared) => self.execute_draw_ai_edit(prepared, None),
            Err(reject) => reject,
        }
    }

    pub(crate) fn prepare_draw_ai_generate(
        &self,
        body: &[u8],
        pre_parsed: Option<serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Result<PreparedDrawAiGenerate, Vec<u8>> {
        let object = take_or_parse_json_object(body, GENERATE_BODY_LIMIT, pre_parsed)
            .map_err(|e| error_response(&invalid(e)))?;
        let request: DrawAiGenerateRequest =
            serde_json::from_value(serde_json::Value::Object(object))
                .map_err(|e| error_response(&invalid(format!("请求字段不合法：{e}"))))?;
        request.validate().map_err(|e| error_response(&e))?;
        let channel = request.preset.channel();
        let target = self
            .resolve_draw_outbound_target(channel, false, None, (None, None))
            .map_err(|e| error_response(&e))?;
        let permit = match channel {
            DrawAiChannel::ImageModel => self.ai_image_permits.try_acquire(),
            DrawAiChannel::TextModel => self.ai_text_permits.try_acquire(),
        };
        let Some(permit) = permit else {
            return Err(error_response(&DrawAiError::new(
                DrawAiErrorCode::DrawAiBusy,
                "上一张还在生成，请等它完成",
            )));
        };
        let req_id = request
            .request_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(generate_request_id);
        let task = match self.ai_tasks.register(caller_identity_key(ctx), req_id) {
            Ok(t) => t,
            Err(RegisterTaskError::PreCancelled) => {
                return Err(error_response(&DrawAiError::new(
                    DrawAiErrorCode::DrawAiCancelled,
                    "请求在发起前已被取消",
                )));
            }
            Err(RegisterTaskError::DuplicateActiveRequestId) => {
                return Err(error_response(&DrawAiError::new(
                    DrawAiErrorCode::DrawAiBusy,
                    "相同 request_id 的请求仍在处理中",
                )));
            }
        };
        Ok(PreparedDrawAiGenerate {
            request,
            channel,
            target,
            permit,
            task,
        })
    }

    pub(crate) fn execute_draw_ai_generate(
        &self,
        prepared: PreparedDrawAiGenerate,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Vec<u8> {
        let rt = match self.ai_runtime() {
            Ok(rt) => rt,
            Err(msg) => {
                return error_response(&DrawAiError::new(
                    DrawAiErrorCode::DrawAiUpstreamFailed,
                    msg,
                ));
            }
        };
        let timeout = self.draw_ai_timeout_secs();
        let async_target = prepared.target.to_async_target(
            timeout,
            #[cfg(test)]
            self.draw_ai_poll_interval_override_ms,
        );
        let fallback_target = prepared.target.fallback.as_deref().map(|fb| {
            fb.to_async_target(
                timeout,
                #[cfg(test)]
                self.draw_ai_poll_interval_override_ms,
            )
        });
        let model_name = prepared.target.model.clone();
        let shutdown = std::sync::Arc::clone(&self.shutdown_requested);
        let PreparedDrawAiGenerate {
            request,
            channel,
            permit,
            task,
            ..
        } = prepared;
        let cancel_rx = task.cancel_rx.clone();
        let target_long_side_mm =
            draw_ai_target_long_side_mm(request.target_long_side_mm, request.work_area);
        let px_per_mm = request
            .raster_px_per_mm
            .unwrap_or(DRAW_AI_DEFAULT_RASTER_PX_PER_MM);
        let size_hint = request
            .work_area
            .map(|area| (area.width_mm, area.height_mm));
        let result = rt.block_on(async move {
            let _permit = permit;
            let _task = task;
            match channel {
                DrawAiChannel::ImageModel => {
                    let prompt = image_prompt(request.preset, &request.prompt);
                    let gray = async_upstream::run_cancellable(
                        cancel_rx,
                        disconnect_rx,
                        shutdown,
                        async move {
                            async_upstream::execute_async_image(
                                &async_target,
                                &prompt,
                                None,
                                size_hint,
                            )
                            .await
                        },
                    )
                    .await?;
                    let mut result = post_process(
                        request.preset,
                        &gray,
                        target_long_side_mm,
                        px_per_mm,
                        request.centerline,
                    )?;
                    result.model = model_name;
                    Ok(result)
                }
                DrawAiChannel::TextModel => {
                    let deadline =
                        std::time::Instant::now() + std::time::Duration::from_secs(timeout);
                    let user_prompt = format!(
                        "Design a simple geometric sign or badge for laser engraving: {}",
                        request.prompt.trim()
                    );
                    let (content, used_model) = async_upstream::run_cancellable(
                        cancel_rx,
                        disconnect_rx,
                        shutdown,
                        async move {
                            text::execute_draw_text_with_fallback_async(
                                &async_target,
                                fallback_target.as_ref(),
                                SVG_SYSTEM_PROMPT,
                                &user_prompt,
                                None,
                                false,
                                "模型未完成 SVG 生成，请换用文本模型或简化描述后重试",
                                "模型推理耗尽输出额度，未完成 SVG 生成，请换用文本模型后重试",
                                deadline,
                            )
                            .await
                        },
                    )
                    .await?;
                    let svg = extract_svg(&content)?;
                    let size = svg_size(&svg, target_long_side_mm);
                    Ok(DrawAiGenerateResult {
                        preset: request.preset,
                        layer: request.preset.default_layer(),
                        size,
                        output: DrawAiOutput::Svg { svg },
                        stats: CraftPostStats::default(),
                        model: used_model,
                        warnings: Vec::new(),
                    })
                }
            }
        });
        match result {
            Ok(res) => http_json(200, success(serde_json::to_value(res).unwrap_or_default())),
            Err(error) => error_response(&error),
        }
    }

    /// `POST /api/draw/ai-generate`（DA-08a）。
    pub(crate) fn handle_draw_ai_generate(
        &self,
        body: &[u8],
        pre_parsed: Option<serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        match self.prepare_draw_ai_generate(body, pre_parsed, ctx) {
            Ok(prepared) => self.execute_draw_ai_generate(prepared, None),
            Err(reject) => reject,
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

    #[test]
    fn dashscope_upstream_base_preserves_relay_prefix_and_keeps_official_origin() {
        assert_eq!(
            normalized_upstream_base(
                DrawAiProviderKind::DashScope,
                "https://dashscope.aliyuncs.com/compatible-mode/v1"
            ),
            "https://dashscope.aliyuncs.com"
        );
        assert_eq!(
            normalized_upstream_base(
                DrawAiProviderKind::DashScope,
                "https://relay.example/tenant-a/compatible-mode/v1"
            ),
            "https://relay.example/tenant-a"
        );
    }
}
