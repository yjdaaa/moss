//! 创作画板 AI 生图、指令解析与局部改图（设计文档
//! `docs/integration/draw-ai-design.md` §2.1 / §2.2 / §2.3 / §2.4 / §2.5，DA-07 / DA-08a / DA-11）。
//! 统一通过模型供应商账本（`draw_image` / `draw_text` 槽位）驱动 OpenRouter、OpenAI 兼容中转、
//! 阿里云百炼 DashScope、Google Gemini 原生与本机网关；未绑定槽位直接返回 `409 draw_ai_not_configured`。
//!
//! - 全仓统一三级锁序：① `registry_write_lock` → ② `RuntimeDb` → ③ `settings_store`；
//!   所有发网请求在释放数据库锁之后执行；
//! - `GET /api/draw/ai-settings` 返回只读通道就绪态与 `can_edit`；生成、解析与改图只处理画布素材，
//!   局域网与配对手机都能调用（r113 ⑤）；
//! - 上游请求禁止跟随重定向、90 秒超时（指令解析 15 秒）、同一时刻只允许一个；错误只回简短中文，不含密钥、完整地址或上游原文。

pub(crate) mod async_upstream;
mod svg;
pub(crate) mod text;

use laser_contracts::draw_ai::{
    CraftPostStats, CraftStylePreset, DRAW_AI_DEFAULT_RASTER_PX_PER_MM,
    DRAW_AI_UPSTREAM_TIMEOUT_SECS, DrawAiCancelRequest, DrawAiChannel, DrawAiChannelReadiness,
    DrawAiChannelStatus, DrawAiEditRequest, DrawAiError, DrawAiErrorCode, DrawAiExpectedTarget,
    DrawAiGenerateRequest, DrawAiGenerateResult, DrawAiOutput, DrawAiParseInstructionRequest,
    DrawAiParseInstructionResult, DrawAiSettingsStatus, DrawAiTargetScope, DrawLayerTarget,
    draw_ai_target_long_side_mm,
};
use moss_ai_protocol::capability::ModelEndpointKind;
use moss_ai_protocol::registry::{ImageApiDialect, ModelProviderRecord, ProviderProtocolFamily};

pub(crate) use self::svg::post_process;
use self::svg::{encode_png, extract_svg, png_bytes, strip_json_code_fence, svg_size};

use crate::ApiService;
use crate::ai_tasks::{
    CancelTaskOutcome, RegisterTaskError, RegisteredAiTask, SlowPermit, caller_identity_key,
    generate_request_id,
};
use crate::http::{failure, http_json, success, take_or_parse_json_object};

/// 生成请求体上限：只有提示词等小字段。
const GENERATE_BODY_LIMIT: usize = 64 * 1024;
/// 上游 JSON 响应上限：20 MiB 图片的 base64 约 27 MiB，再留余量。
const UPSTREAM_MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
/// 指令解析等短请求的超时上限。
const SMALL_TIMEOUT_SECS: u64 = 15;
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
    /// 账本来源已核验的绑定范围；发送前每个真实最终 URL（含异步轮询）都必须重算并与之一致（`None` 仅用于单测直调）。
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
        (ProviderProtocolFamily::TypeSafe, _) => {
            Err("TypeSafe 官方直连仅用于 Jev 决策槽位，不支持画板生图或改图".into())
        }
        (
            ProviderProtocolFamily::DoubaoWs
            | ProviderProtocolFamily::EdgeTts
            | ProviderProtocolFamily::GptSovits
            | ProviderProtocolFamily::Deepgram
            | ProviderProtocolFamily::FishAudio
            | ProviderProtocolFamily::ElevenLabs
            | ProviderProtocolFamily::AssemblyAi,
            _,
        ) => Err("专用语音协议仅用于内置语音识别或合成槽位，不支持画板生图或改图".into()),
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

pub(crate) fn upstream_status_message(status: u16) -> String {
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

    fn draw_ai_status(
        &self,
        ctx: &laser_contracts::CallerContext,
    ) -> Result<DrawAiSettingsStatus, DrawAiError> {
        let (draw_image, draw_edit, draw_text, registry_revision) =
            self.compute_draw_channel_statuses();
        Ok(DrawAiSettingsStatus {
            can_edit: self.can_edit_draw_ai(ctx),
            draw_image,
            draw_edit,
            draw_text,
            registry_revision,
        })
    }

    fn compute_draw_channel_statuses(
        &self,
    ) -> (
        DrawAiChannelStatus,
        DrawAiChannelStatus,
        DrawAiChannelStatus,
        u64,
    ) {
        use laser_runtime::provider_registry::{ProviderRegistryError, SlotBindingInspection};
        use moss_ai_protocol::registry::{KeyRequirement, ModelSlotKind, SlotBinding};

        let unbound_channel = || DrawAiChannelStatus {
            readiness: DrawAiChannelReadiness::Unconfigured,
            binding_mode: "unbound".into(),
            provider_id: None,
            provider_name: None,
            protocol: None,
            model: None,
            binding_scope: None,
            reason: None,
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
            (make(), make(), make(), 0)
        };

        let (snap, draw_image_inspection, draw_text_inspection) =
            match crate::ai_providers::read_registry_snapshot_for_draw(self) {
                Ok(Some(view)) => (
                    view.snapshot,
                    view.draw_image_inspection,
                    view.draw_text_inspection,
                ),
                Ok(None) => {
                    return (unbound_channel(), unbound_channel(), unbound_channel(), 0);
                }
                Err(ProviderRegistryError::CorruptedOrInconsistent(detail)) => {
                    return invalid_all(format!("统一供应商账本状态异常：{detail}"));
                }
                Err(err) => {
                    return invalid_all(err.user_message());
                }
            };

        let slot_inspection = |slot_kind: ModelSlotKind| match slot_kind {
            ModelSlotKind::DrawImage => &draw_image_inspection,
            ModelSlotKind::DrawText => &draw_text_inspection,
            _ => unreachable!("compute_draw_channel_statuses only evaluates DrawImage / DrawText"),
        };

        let eval_slot = |slot_kind: ModelSlotKind, use_edit_model: bool| -> DrawAiChannelStatus {
            match snap.slots.get(slot_kind.as_str()) {
                Some(SlotBinding::Unbound {}) => unbound_channel(),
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
                    } else if let Err(reason) = moss_ai_protocol::catalog::validate_slot_protocol(
                        slot_kind,
                        prov.record.protocol,
                        &prov.record.base_url,
                    ) {
                        (DrawAiChannelReadiness::Invalid, Some(reason))
                    } else if chosen_model.trim().is_empty() {
                        (
                            DrawAiChannelReadiness::Unconfigured,
                            Some("尚未选择模型".into()),
                        )
                    } else if let Err(reason) = moss_ai_protocol::catalog::validate_slot_admission(
                        slot_kind,
                        prov.record.protocol,
                        &prov.record.base_url,
                        chosen_model,
                    ) {
                        (DrawAiChannelReadiness::Invalid, Some(reason))
                    } else if let Err(err) = slot_inspection(slot_kind) {
                        (DrawAiChannelReadiness::Invalid, Some(err.user_message()))
                    } else if let Ok(SlotBindingInspection::RegistryRef {
                        valid: false,
                        reason,
                        ..
                    }) = slot_inspection(slot_kind)
                    {
                        (
                            DrawAiChannelReadiness::Invalid,
                            reason
                                .clone()
                                .or_else(|| Some("槽位凭据或配置校验未通过".into())),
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
            eval_slot(ModelSlotKind::DrawImage, false),
            eval_slot(ModelSlotKind::DrawImage, true),
            eval_slot(ModelSlotKind::DrawText, false),
            snap.registry_revision,
        )
    }

    #[cfg(test)]
    pub(crate) fn resolve_draw_outbound_target_for_test(
        &self,
        channel: DrawAiChannel,
        is_edit: bool,
    ) -> Result<async_upstream::AsyncDrawTarget, DrawAiError> {
        self.resolve_draw_outbound_target(channel, is_edit, None)
            .map(|r| r.to_async_target(15, None))
    }

    /// 统一解析画板生图 / 改图 / 文本解析的有效出站目标（全仓三级锁序仅短持 ② `RuntimeDb`，
    /// 解析完立即释放锁再执行网络 I/O；改图强制校验完整 `expected_target`，断言 A06）。
    fn resolve_draw_outbound_target(
        &self,
        channel: DrawAiChannel,
        is_edit: bool,
        expected_target: Option<&DrawAiExpectedTarget>,
    ) -> Result<ResolvedDrawOutbound, DrawAiError> {
        use laser_runtime::provider_registry::{
            SlotResolution, evaluate_registry_lifecycle, resolve_slot_for_outbound,
        };
        use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily};

        let slot_kind = match channel {
            DrawAiChannel::ImageModel => ModelSlotKind::DrawImage,
            DrawAiChannel::TextModel => ModelSlotKind::DrawText,
        };
        let unbound_err = || {
            DrawAiError::new(
                DrawAiErrorCode::DrawAiNotConfigured,
                match channel {
                    DrawAiChannel::ImageModel => {
                        "画板生图尚未在统一模型供应商账本绑定「画板生图」槽位"
                    }
                    DrawAiChannel::TextModel => {
                        "画板文本尚未在统一模型供应商账本绑定「画板文本」槽位"
                    }
                },
            )
        };
        let forbid_ports = self.self_forbid_loopback_ports();

        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return Err(unbound_err());
        };
        let db = db_mutex.lock().map_err(|_| invalid("运行时数据库锁失败"))?;
        let meta = evaluate_registry_lifecycle(&db).map_err(|err| {
            DrawAiError::new(DrawAiErrorCode::InvalidSettings, err.user_message())
        })?;

        // I10 & I11：在解析出站凭据之前优先校验改图目标版本/范围漂移（409 draw_ai_target_changed）
        // 与 draw_text 槽位失效阻断；若 draw_image 未绑定则直接返 409 draw_ai_not_configured（0 次上传）。
        if is_edit && meta.initialized {
            let snap =
                laser_runtime::provider_registry::read_registry_snapshot(&db).map_err(|err| {
                    DrawAiError::new(DrawAiErrorCode::InvalidSettings, err.user_message())
                })?;
            match snap.slots.get(ModelSlotKind::DrawImage.as_str()) {
                Some(moss_ai_protocol::registry::SlotBinding::Unbound {}) => {
                    return Err(unbound_err());
                }
                Some(moss_ai_protocol::registry::SlotBinding::RegistryRef {
                    provider_id, ..
                }) => {
                    if let Some(prov) = snap.providers.iter().find(|p| p.record.id == *provider_id)
                    {
                        let prov_scope = DrawAiTargetScope {
                            protocol: prov.record.binding_scope.protocol.as_str().into(),
                            canonical_origin: prov.record.binding_scope.canonical_origin.clone(),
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
                None => {}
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
            moss_ai_protocol::catalog::validate_slot_admission(
                slot_kind,
                p.protocol,
                &p.base_url,
                chosen_model,
            )
            .map_err(laser_runtime::provider_registry::ProviderRegistryError::InvalidInput)?;
            let dialect = e.image_dialect.unwrap_or(ImageApiDialect::Auto);
            let prefers_chat = model_prefers_chat_image_endpoint(p, chosen_model);
            captured_prefers_chat_image = prefers_chat;
            if channel == DrawAiChannel::ImageModel {
                validate_image_dialect_for_protocol(p.protocol, dialect).map_err(
                    laser_runtime::provider_registry::ProviderRegistryError::InvalidInput,
                )?;
            }
            match (p.protocol, channel) {
                (ProviderProtocolFamily::TypeSafe, _) => Err(
                    laser_runtime::provider_registry::ProviderRegistryError::InvalidInput(
                        "TypeSafe 官方直连仅用于 Jev 决策槽位，不支持画板生图或文本解析".into(),
                    ),
                ),
                (
                    ProviderProtocolFamily::DoubaoWs
                    | ProviderProtocolFamily::EdgeTts
                    | ProviderProtocolFamily::GptSovits
                    | ProviderProtocolFamily::Deepgram
                    | ProviderProtocolFamily::FishAudio
                    | ProviderProtocolFamily::ElevenLabs
                    | ProviderProtocolFamily::AssemblyAi,
                    _,
                ) => Err(
                    laser_runtime::provider_registry::ProviderRegistryError::InvalidInput(
                        "专用语音协议仅用于内置语音识别或合成槽位，不支持画板生图或文本解析".into(),
                    ),
                ),
                (ProviderProtocolFamily::DashScope, DrawAiChannel::ImageModel) => {
                    let route = moss_ai_protocol::image_async_task::resolve_dashscope_image_route(
                        chosen_model,
                        is_edit,
                    )
                    .map_err(
                        laser_runtime::provider_registry::ProviderRegistryError::InvalidInput,
                    )?;
                    Ok(moss_ai_protocol::image_async_task::dashscope_async_submit_url(base, route))
                }
                (ProviderProtocolFamily::DashScope, DrawAiChannel::TextModel) => {
                    Ok(async_upstream::text_chat_url(p.protocol, base))
                }
                (ProviderProtocolFamily::GeminiNative, _) => {
                    moss_ai_protocol::image_gemini::gemini_generate_content_url(base, chosen_model)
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
                (
                    ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway,
                    DrawAiChannel::ImageModel,
                ) => {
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
                (
                    ProviderProtocolFamily::OpenRouter
                    | ProviderProtocolFamily::OpenAiCompat
                    | ProviderProtocolFamily::LocalGateway,
                    DrawAiChannel::TextModel,
                ) => Ok(format!("{base}/chat/completions")),
            }
        })
        .map_err(|err| {
            let code = match err {
                laser_runtime::provider_registry::ProviderRegistryError::ProviderDisabled(_) => {
                    DrawAiErrorCode::DrawAiDisabled
                }
                laser_runtime::provider_registry::ProviderRegistryError::InvalidInput(_) => {
                    DrawAiErrorCode::InvalidSettings
                }
                _ => DrawAiErrorCode::DrawAiNotConfigured,
            };
            DrawAiError::new(code, err.user_message())
        })?;

        let SlotResolution::UseRegistry(target) = res else {
            return Err(unbound_err());
        };

        // 断言 A06：改图必须携带完整 expected_target 且字段与账本版本逐项一致，否则 409 且 0 次上传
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
        let strict_local_gateway = target.outbound.protocol == ProviderProtocolFamily::LocalGateway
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
                    moss_ai_protocol::catalog::validate_slot_admission(
                        ModelSlotKind::DrawText,
                        fb_prov.protocol,
                        &fb_prov.base_url,
                        fb_model,
                    )
                    .map_err(
                        laser_runtime::provider_registry::ProviderRegistryError::InvalidInput,
                    )?;
                    let base = fb_prov.base_url.trim().trim_end_matches('/');
                    match fb_prov.protocol {
                        ProviderProtocolFamily::TypeSafe => Err(
                            laser_runtime::provider_registry::ProviderRegistryError::InvalidInput(
                                "TypeSafe 官方直连不支持画板文本备用槽位".into(),
                            ),
                        ),
                        ProviderProtocolFamily::DoubaoWs
                        | ProviderProtocolFamily::EdgeTts
                        | ProviderProtocolFamily::GptSovits
                        | ProviderProtocolFamily::Deepgram
                        | ProviderProtocolFamily::FishAudio | ProviderProtocolFamily::ElevenLabs | ProviderProtocolFamily::AssemblyAi => Err(
                            laser_runtime::provider_registry::ProviderRegistryError::InvalidInput(
                                "专用语音协议不支持画板文本备用槽位".into(),
                            ),
                        ),
                        ProviderProtocolFamily::DashScope => {
                            Ok(async_upstream::text_chat_url(fb_prov.protocol, base))
                        }
                        ProviderProtocolFamily::GeminiNative => {
                            moss_ai_protocol::image_gemini::gemini_generate_content_url(
                                base, fb_model,
                            )
                            .map_err(
                                laser_runtime::provider_registry::ProviderRegistryError::InvalidInput,
                            )
                        }
                        ProviderProtocolFamily::OpenRouter
                        | ProviderProtocolFamily::OpenAiCompat
                        | ProviderProtocolFamily::LocalGateway => {
                            Ok(format!("{base}/chat/completions"))
                        }
                    }
                },
            )
            .ok()
            .map(|fb_out| {
                let fb_key = fb_out.api_key().map(str::to_owned);
                let fb_cred_fp = moss_ai_protocol::dialect::credential_fingerprint(
                    fb_key.as_deref().unwrap_or(""),
                );
                let fb_strict_local_gateway = fb_out.protocol
                    == ProviderProtocolFamily::LocalGateway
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
        let cred_fp =
            moss_ai_protocol::dialect::credential_fingerprint(api_key.as_deref().unwrap_or(""));
        Ok(ResolvedDrawOutbound {
            protocol: target.outbound.protocol,
            base_url: target.outbound.base_url,
            api_key,
            strict_local_gateway,
            model,
            image_dialect,
            model_prefers_chat_image: captured_prefers_chat_image,
            credential_fingerprint: cred_fp,
            verified_scope: Some(target.outbound.binding_scope.clone()),
            forbid_ports,
            fallback: resolved_fallback,
        })
    }

    /// `GET /api/draw/ai-settings`：任何已鉴权调用方都能看三通道只读就绪态；`can_edit` 只对桌面主窗口为真。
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
            .resolve_draw_outbound_target(DrawAiChannel::TextModel, false, None)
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
                Some(&request.expected_target),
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
            .resolve_draw_outbound_target(channel, false, None)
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
    fn upstream_statuses_are_short_and_never_echo_bodies() {
        assert_eq!(upstream_status_message(401), "密钥无效或没有权限");
        assert_eq!(upstream_status_message(402), "账户额度不足");
        assert!(upstream_status_message(302).contains("拒绝跟随"));
        assert_eq!(upstream_status_message(500), "模型服务出错（HTTP 500）");
    }
}
