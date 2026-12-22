//! 模型能力标签、实际可调用端点与三级发现纯函数。
//!
//! 明确分离「概念能力（`ModelCapability`）」「实际可调用端点（`ModelEndpointKind`）」与「判定来源（`CapabilityProvenance`）」，
//! 杜绝将对话模型的音频模态误当 `/audio/transcriptions` 或 `/audio/speech`，也杜绝将未知模型默认打上 `tool_use`。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// 8 项正交模型能力标签（逐项显式序列化名）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModelCapability {
    #[serde(rename = "chat")]
    Chat,
    #[serde(rename = "tool_use")]
    ToolUse,
    #[serde(rename = "vision")]
    Vision,
    #[serde(rename = "image_gen")]
    ImageGen,
    #[serde(rename = "image_edit")]
    ImageEdit,
    #[serde(rename = "reasoning")]
    Reasoning,
    #[serde(rename = "tts")]
    Tts,
    #[serde(rename = "asr")]
    Asr,
}

/// 实际可调用的协议端点集合（与概念能力分离）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModelEndpointKind {
    #[serde(rename = "chat_completions")]
    ChatCompletions,
    #[serde(rename = "images_generations")]
    ImagesGenerations,
    #[serde(rename = "images_edits")]
    ImagesEdits,
    #[serde(rename = "audio_transcriptions")]
    AudioTranscriptions,
    #[serde(rename = "audio_speech")]
    AudioSpeech,
    #[serde(rename = "dashscope_multimodal")]
    DashscopeMultimodal,
    #[serde(rename = "dashscope_image_gen_async")]
    DashscopeImageGenAsync,
    #[serde(rename = "dashscope_text2image_async")]
    DashscopeText2ImageAsync,
    #[serde(rename = "dashscope_speech_sse")]
    DashscopeSpeechSse,
    #[serde(rename = "gemini_generate_content")]
    GeminiGenerateContent,
}

/// 能力判定来源（区分元数据、规则、未知与手工覆写）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CapabilityProvenance {
    #[serde(rename = "upstream_metadata")]
    UpstreamMetadata,
    #[serde(rename = "heuristic_rule")]
    HeuristicRule,
    #[serde(rename = "unknown")]
    Unknown,
    #[serde(rename = "user_override")]
    UserOverride,
}

/// 模型条目来源（上游拉取 vs 用户手工新增）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProviderModelSource {
    #[default]
    #[serde(rename = "upstream")]
    Upstream,
    #[serde(rename = "manual")]
    Manual,
}

/// 供应商账本中的单条模型元数据记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderModelEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default)]
    pub source: ProviderModelSource,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detected_capabilities: Vec<ModelCapability>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supported_endpoints: Vec<ModelEndpointKind>,
    pub provenance: CapabilityProvenance,
    /// 用户界面手工覆写的能力标签（仅影响推荐与筛选，绝不突破协议、鉴权或安全探针门禁）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_overrides: Option<Vec<ModelCapability>>,
}

impl ProviderModelEntry {
    /// 按「③ 用户手工覆盖 > ①/② 自动检测」返回生效能力标签。
    pub fn effective_capabilities(&self) -> &[ModelCapability] {
        self.capability_overrides
            .as_deref()
            .unwrap_or(&self.detected_capabilities)
    }

    pub fn effective_provenance(&self) -> CapabilityProvenance {
        if self.capability_overrides.is_some() {
            CapabilityProvenance::UserOverride
        } else {
            self.provenance
        }
    }
}

/// 纯函数模型 ID 规则推导结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferredModelProfile {
    pub capabilities: Vec<ModelCapability>,
    pub endpoints: Vec<ModelEndpointKind>,
    pub provenance: CapabilityProvenance,
}

fn push_unique<T: PartialEq>(list: &mut Vec<T>, item: T) {
    if !list.contains(&item) {
        list.push(item);
    }
}

fn is_realtime_omni(base: &str) -> bool {
    base.contains("omni") && base.contains("-realtime")
}

fn supports_transcriptions(base: &str) -> bool {
    !base.starts_with("fun-asr")
        && !base.starts_with("paraformer")
        && crate::url::validate_http_audio_model(base).is_ok()
}

pub(crate) fn strip_tag_suffix(lower: &str) -> &str {
    for tag in [":free", ":online", ":latest", ":beta", ":extended"] {
        if let Some(stripped) = lower.strip_suffix(tag) {
            return stripped;
        }
    }
    lower
}

fn has_keyword_segment(base: &str, kw: &str) -> bool {
    base.split(['-', '_', '.', '/']).any(|seg| seg == kw)
}

const NON_CHAT_SPECIALTY_SEGMENTS: &[&str] = &[
    "image",
    "video",
    "t2v",
    "i2v",
    "kf2v",
    "t2i",
    "i2i",
    "r2v",
    "v2v",
    "s2v",
    "reel",
    "canvas",
    "hailuo",
    "seedance",
    "seedream",
    "seededit",
    "edit",
    "audio",
    "tts",
    "asr",
    "speech",
    "transcribe",
    "music",
    "voice",
    "embed",
    "embedding",
    "embeddings",
    "rerank",
    "reranker",
    "moderation",
    "guard",
    "safeguard",
];

fn has_non_chat_specialty_segment(base: &str) -> bool {
    base.split(['-', '_', '.', '/'])
        .any(|seg| NON_CHAT_SPECIALTY_SEGMENTS.contains(&seg))
        || base.contains("imageedit")
        || base.contains("embed")
        || base.contains("rerank")
        || base.contains("moderation")
        || base.contains("transcribe")
}

/// 判断裸模型 ID 是否属于视频或音乐生成模型（前置排除，防误判为对话/生图）。
pub(crate) fn is_video_or_music_model(base: &str) -> bool {
    let is_video = base == "sora"
        || base.starts_with("sora-")
        || base.starts_with("sora2")
        || base == "veo"
        || base.starts_with("veo-")
        || base.starts_with("veo2")
        || base.starts_with("veo3")
        || base == "kling"
        || base.starts_with("kling-")
        || base.starts_with("kling_")
        || has_keyword_segment(base, "t2v")
        || has_keyword_segment(base, "i2v")
        || has_keyword_segment(base, "kf2v")
        || has_keyword_segment(base, "r2v")
        || has_keyword_segment(base, "v2v")
        || has_keyword_segment(base, "s2v")
        || has_keyword_segment(base, "seedance")
        || has_keyword_segment(base, "hailuo")
        || has_keyword_segment(base, "reel")
        || has_keyword_segment(base, "video")
        || ((base.starts_with("wan") || base.starts_with("wanx")) && base.contains("video"))
        || base.starts_with("grok-imagine-video")
        || base.starts_with("doubao-seedance")
        || base.starts_with("minimax-hailuo")
        || base.starts_with("nova-reel")
        || base.starts_with("seedance")
        || base.starts_with("hailuo")
        || base == "vidu"
        || base.starts_with("vidu-")
        || base.starts_with("runway-")
        || base.starts_with("pika-")
        || base.starts_with("luma-")
        || base.starts_with("cogvideo")
        || base.starts_with("hunyuan-video");
    if is_video {
        return true;
    }

    base == "suno"
        || base.starts_with("suno-")
        || base.starts_with("suno_")
        || base == "udio"
        || base.starts_with("udio-")
        || base.starts_with("musicgen")
        || base.starts_with("lyria")
        || base.starts_with("minimax-music")
        || base.starts_with("music-0")
        || base.starts_with("music-1")
        || base.starts_with("music-2")
        || has_keyword_segment(base, "music")
}

/// 判断完整归一化 ID（`full`）或裸 ID（`base`）是否命中非生成/专用排除规则。
pub(crate) fn is_excluded_non_generative_model_id(full: &str, base: &str) -> bool {
    full.starts_with("typesafe/jev-")
        || full == "typesafe/jev"
        || base.starts_with("jev-")
        || base == "jev"
        || is_realtime_omni(base)
        || base.contains("embed")
        || base.starts_with("bge-")
        || base.contains("rerank")
        || base.contains("moderation")
        || base.contains("safeguard")
        || base.contains("prompt-guard")
        || base.starts_with("llama-guard")
        || base.starts_with("shieldgemma")
        || is_video_or_music_model(base)
}

fn starts_with_prefix_digit(base: &str, prefix: &str) -> bool {
    base.strip_prefix(prefix)
        .and_then(|rest| rest.as_bytes().first())
        .is_some_and(u8::is_ascii_digit)
}

fn matches_token_prefix(base: &str, token: &str) -> bool {
    match base.strip_prefix(token) {
        Some("") => true,
        Some(rest) => rest.starts_with('-') || rest.starts_with('.') || rest.starts_with('_'),
        None => false,
    }
}

/// 版本无关的泛化已知对话家族兜底：仅对未知新版本补 `Chat`，绝不臆断 `ToolUse`/`Vision`/`Reasoning`。
fn matches_generalized_chat_family(base: &str) -> bool {
    if has_non_chat_specialty_segment(base) {
        return false;
    }
    starts_with_prefix_digit(base, "gpt-")
        || base.starts_with("claude-")
        || starts_with_prefix_digit(base, "gemini-")
        || starts_with_prefix_digit(base, "qwen")
        || matches_token_prefix(base, "qwen-flash")
        || matches_token_prefix(base, "qwen-long")
        || matches_token_prefix(base, "qwen-coder")
        || matches_token_prefix(base, "qwen-math")
        || matches_token_prefix(base, "qwen-plus")
        || matches_token_prefix(base, "qwen-turbo")
        || matches_token_prefix(base, "qwen-max")
        || base.starts_with("deepseek-")
        || starts_with_prefix_digit(base, "glm-")
        || base.starts_with("kimi-")
        || base.starts_with("moonshot-")
        || base.starts_with("minimax-")
        || base.starts_with("abab")
        || base.starts_with("doubao-")
        || base.starts_with("grok-")
        || base.starts_with("step-")
        || base.starts_with("mimo-")
        || base.starts_with("hunyuan-")
        || base.starts_with("ernie-")
        || starts_with_prefix_digit(base, "llama-")
        || matches_token_prefix(base, "mistral")
        || matches_token_prefix(base, "mixtral")
        || matches_token_prefix(base, "codestral")
        || matches_token_prefix(base, "pixtral")
        || base.starts_with("yi-")
        || base.starts_with("baichuan")
        || base.starts_with("internlm")
        || base.starts_with("gemma-")
        || base.starts_with("phi-")
        || base.starts_with("nova-")
        || base.starts_with("command-")
        || matches_token_prefix(base, "sonar")
}

/// 第 ② 级：纯函数模型 ID 特征规则。
///
/// 关键约束：
/// 1. **先匹配完整归一化 ID（含命名空间，如 `typesafe/jev-*`）**，再剥离命名空间前缀，避免漏匹配；
/// 2. 未命中任何已知家族的未知模型返回**空能力集 + `CapabilityProvenance::Unknown`**，绝不默认赋予 `tool_use`。
pub fn infer_from_model_id(raw_id: &str) -> InferredModelProfile {
    let lower = raw_id.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return InferredModelProfile {
            capabilities: Vec::new(),
            endpoints: Vec::new(),
            provenance: CapabilityProvenance::Unknown,
        };
    }
    let full = strip_tag_suffix(&lower);

    // 1) 先基于完整 ID（未剥命名空间）拦截专用决策/非生成模型
    if full.starts_with("typesafe/jev-") || full == "typesafe/jev" {
        return InferredModelProfile {
            capabilities: Vec::new(),
            endpoints: Vec::new(),
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }

    let base = full.rsplit('/').next().unwrap_or(full);

    // 2) 非生成 / 专用排除模型（向量、重排、审核/护栏、实时流、视频、音乐）
    if is_excluded_non_generative_model_id(full, base) {
        return InferredModelProfile {
            capabilities: Vec::new(),
            endpoints: Vec::new(),
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }

    let mut caps = Vec::new();
    let mut eps = Vec::new();

    // 3) 专用语音识别与合成模型
    if base.starts_with("whisper")
        || base.starts_with("distil-whisper-")
        || full.starts_with("distil-whisper/")
        || matches_token_prefix(base, "telespeechasr")
        || base.starts_with("sensevoice")
        || base.starts_with("fun-asr")
        || base.starts_with("paraformer")
        || base.starts_with("step-asr")
        || (base.starts_with("qwen") && base.contains("asr"))
        || base.ends_with("-asr")
        || base.contains("-asr-")
        || base.contains("transcribe")
    {
        push_unique(&mut caps, ModelCapability::Asr);
        if supports_transcriptions(base) {
            push_unique(&mut eps, ModelEndpointKind::AudioTranscriptions);
        }
        return InferredModelProfile {
            capabilities: caps,
            endpoints: eps,
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }
    if base.starts_with("tts-")
        || base.ends_with("-tts")
        || base.contains("-tts-")
        || matches_token_prefix(base, "indextts")
        || matches_token_prefix(base, "indextts2")
        || base == "moss-ttsd"
        || base.starts_with("moss-ttsd-")
        || base.starts_with("cosyvoice")
        || base.starts_with("fish-speech")
        || base.starts_with("kokoro")
        || base.starts_with("seed-tts")
    {
        push_unique(&mut caps, ModelCapability::Tts);
        if crate::url::validate_http_audio_model(base).is_ok() {
            if base.starts_with("qwen") && base.contains("tts") {
                push_unique(&mut eps, ModelEndpointKind::DashscopeSpeechSse);
            } else {
                push_unique(&mut eps, ModelEndpointKind::AudioSpeech);
            }
        }
        return InferredModelProfile {
            capabilities: caps,
            endpoints: eps,
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }

    // 4) 生图与参考改图模型
    if base.starts_with("gpt-image-") {
        caps.extend([ModelCapability::ImageGen, ModelCapability::ImageEdit]);
        eps.extend([
            ModelEndpointKind::ImagesGenerations,
            ModelEndpointKind::ImagesEdits,
        ]);
        return InferredModelProfile {
            capabilities: caps,
            endpoints: eps,
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }
    if (base.starts_with("gemini-") && base.contains("-image")) || base.starts_with("nano-banana") {
        caps.extend([
            ModelCapability::Chat,
            ModelCapability::Vision,
            ModelCapability::ImageGen,
            ModelCapability::ImageEdit,
        ]);
        eps.extend([
            ModelEndpointKind::GeminiGenerateContent,
            ModelEndpointKind::ChatCompletions,
        ]);
        return InferredModelProfile {
            capabilities: caps,
            endpoints: eps,
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }
    if base.starts_with("qwen-image-edit") {
        push_unique(&mut caps, ModelCapability::ImageEdit);
        push_unique(&mut eps, ModelEndpointKind::DashscopeMultimodal);
        return InferredModelProfile {
            capabilities: caps,
            endpoints: eps,
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }
    if base.starts_with("qwen-image") || crate::image_async_task::is_z_image(base) {
        push_unique(&mut caps, ModelCapability::ImageGen);
        if base.starts_with("qwen-image-2.")
            || base.starts_with("qwen-image-3.")
            || base.starts_with("qwen-image-plus")
        {
            push_unique(&mut caps, ModelCapability::ImageEdit);
        }
        push_unique(&mut eps, ModelEndpointKind::DashscopeMultimodal);
        return InferredModelProfile {
            capabilities: caps,
            endpoints: eps,
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }
    let wan27 = crate::image_async_task::is_wan27_image(base);
    if wan27 || base == "wan2.6-t2i" || base.starts_with("wan2.6-t2i-") {
        push_unique(&mut caps, ModelCapability::ImageGen);
        if wan27 {
            push_unique(&mut caps, ModelCapability::ImageEdit);
        }
        push_unique(&mut eps, ModelEndpointKind::DashscopeImageGenAsync);
        return InferredModelProfile {
            capabilities: caps,
            endpoints: eps,
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }
    if base == "wan2.5-t2i-preview" || base.starts_with("wanx2.1-t2i") {
        push_unique(&mut caps, ModelCapability::ImageGen);
        push_unique(&mut eps, ModelEndpointKind::DashscopeText2ImageAsync);
        return InferredModelProfile {
            capabilities: caps,
            endpoints: eps,
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }
    if (base.starts_with("wanx") && base.contains("imageedit"))
        || base.starts_with("seededit")
        || base.starts_with("doubao-seededit")
        || (base.starts_with("step-") && has_keyword_segment(base, "edit"))
    {
        push_unique(&mut caps, ModelCapability::ImageEdit);
        return InferredModelProfile {
            capabilities: caps,
            endpoints: eps,
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }
    if (base.starts_with("flux") && (base.contains("kontext") || base.contains("edit")))
        || base.starts_with("gpt-4o-image")
    {
        caps.extend([ModelCapability::ImageGen, ModelCapability::ImageEdit]);
        return InferredModelProfile {
            capabilities: caps,
            endpoints: eps,
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }
    if base.starts_with("dall-e-")
        || base.starts_with("flux")
        || base.starts_with("sdxl")
        || base.starts_with("stable-diffusion")
        || base.starts_with("kolors")
        || base.starts_with("ideogram")
        || base.starts_with("recraft")
        || base.starts_with("jimeng")
        || base.starts_with("seedream")
        || base.starts_with("doubao-seedream")
        || base.starts_with("hunyuan-image")
        || base.starts_with("nova-canvas")
        || (base.starts_with("grok-") && has_keyword_segment(base, "image"))
        || base.starts_with("wan2.")
        || base.starts_with("wanx")
    {
        push_unique(&mut caps, ModelCapability::ImageGen);
        if base.starts_with("dall-e-") {
            push_unique(&mut eps, ModelEndpointKind::ImagesGenerations);
        }
        return InferredModelProfile {
            capabilities: caps,
            endpoints: eps,
            provenance: CapabilityProvenance::HeuristicRule,
        };
    }

    // 5) 已知对话 / 推理 / 视觉模型家族
    let mut matched_known_chat = false;

    if base.starts_with("deepseek-r1")
        || base.starts_with("qwq")
        || base.starts_with("o1-preview")
        || base.starts_with("o1-mini")
    {
        matched_known_chat = true;
        push_unique(&mut caps, ModelCapability::Chat);
        push_unique(&mut caps, ModelCapability::Reasoning);
        push_unique(&mut eps, ModelEndpointKind::ChatCompletions);
    } else if base == "deepseek-reasoner"
        || base == "o1"
        || base.starts_with("o1-")
        || base == "o3"
        || base.starts_with("o3-")
        || base == "o4"
        || base.starts_with("o4-")
        || base.starts_with("gpt-5")
        || base.starts_with("claude-3-7")
        || base.starts_with("claude-3.7")
        || base.starts_with("claude-4")
        || base.starts_with("claude-sonnet-4")
        || base.starts_with("claude-opus-4")
        || base.starts_with("claude-haiku-4")
        || base.starts_with("gemini-2.5")
        || base.starts_with("gemini-3")
        || base.starts_with("gemini-4")
        || base.starts_with("qwen3")
        || base.starts_with("glm-4.5")
        || base.starts_with("glm-z1")
        || base == "doubao-seed"
        || base.starts_with("doubao-seed-")
    {
        matched_known_chat = true;
        caps.extend([
            ModelCapability::Chat,
            ModelCapability::ToolUse,
            ModelCapability::Reasoning,
        ]);
        push_unique(&mut eps, ModelEndpointKind::ChatCompletions);
    } else if base.starts_with("gpt-4")
        || base.starts_with("gpt-3.5")
        || base.starts_with("claude-3")
        || base.starts_with("gemini-")
        || base.starts_with("qwen2")
        || base.starts_with("qwen-plus")
        || base.starts_with("qwen-turbo")
        || base.starts_with("qwen-max")
        || base.starts_with("qwen-vl")
        || base.starts_with("deepseek-chat")
        || base.starts_with("deepseek-v3")
        || base.starts_with("glm-4")
        || base.starts_with("kimi-")
        || base.starts_with("moonshot-v1")
        || base.starts_with("pixtral")
        || base.starts_with("llama-3")
        || base.starts_with("mistral-")
    {
        matched_known_chat = true;
        caps.extend([ModelCapability::Chat, ModelCapability::ToolUse]);
        push_unique(&mut eps, ModelEndpointKind::ChatCompletions);
    }

    // 已知多模态视觉家族追加 `vision`
    let has_vision = base.contains("-vl")
        || base.contains("omni")
        || base.contains("vision")
        || base.starts_with("gpt-4o")
        || base.starts_with("gpt-4.1")
        || base.starts_with("gpt-5")
        || base.starts_with("claude-3")
        || base.starts_with("claude-4")
        || base.starts_with("claude-sonnet-4")
        || base.starts_with("claude-opus-4")
        || base.starts_with("claude-haiku-4")
        || base.starts_with("gemini-")
        || base.starts_with("pixtral")
        || base.starts_with("kimi-k2.5")
        || base.starts_with("glm-4v")
        || base.starts_with("glm-4.5v");
    if has_vision {
        matched_known_chat = true;
        push_unique(&mut caps, ModelCapability::Chat);
        push_unique(&mut caps, ModelCapability::Vision);
        push_unique(&mut eps, ModelEndpointKind::ChatCompletions);
    }

    // 6) 版本无关泛化已知对话家族兜底：仅补 `Chat`，绝不臆断 `ToolUse`/`Vision`/`Reasoning`
    if !matched_known_chat && matches_generalized_chat_family(base) {
        matched_known_chat = true;
        push_unique(&mut caps, ModelCapability::Chat);
        push_unique(&mut eps, ModelEndpointKind::ChatCompletions);
    }

    if matched_known_chat {
        InferredModelProfile {
            capabilities: caps,
            endpoints: eps,
            provenance: CapabilityProvenance::HeuristicRule,
        }
    } else {
        // 未知模型绝不臆断赋予 `tool_use`
        InferredModelProfile {
            capabilities: Vec::new(),
            endpoints: Vec::new(),
            provenance: CapabilityProvenance::Unknown,
        }
    }
}

fn string_array_lower(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// 第 ① 级：融合 OpenRouter `/api/v1/models` 与 `/api/v1/images/models` 原生元数据。
///
/// 关键修正（I6）：
/// - 严格从 `architecture.input_modalities` / `architecture.output_modalities` 读取模态；
/// - 对话模型的音频模态**不赋予** `/audio/transcriptions` 或 `/audio/speech` 端点；
/// - 区分 `/images/models`（`ImagesGenerations`/`ImagesEdits`）与仅 Chat 多模态出图（`ChatCompletions`）。
pub fn parse_openrouter_models(
    models_json: Option<&Value>,
    images_models_json: Option<&Value>,
) -> Vec<ProviderModelEntry> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, ProviderModelEntry> = HashMap::new();

    if let Some(items) = models_json
        .and_then(|v| v.get("data"))
        .and_then(Value::as_array)
    {
        for item in items {
            let Some(id) = item.get("id").and_then(Value::as_str).map(str::trim) else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            let display_name = item
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);

            let mut ins = string_array_lower(item.pointer("/architecture/input_modalities"));
            let mut outs = string_array_lower(item.pointer("/architecture/output_modalities"));
            if (ins.is_empty() || outs.is_empty())
                && let Some(modality) = item
                    .pointer("/architecture/modality")
                    .and_then(Value::as_str)
                && let Some((left, right)) = modality.split_once("->")
            {
                if ins.is_empty() {
                    ins = left
                        .split('+')
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
                if outs.is_empty() {
                    outs = right
                        .split('+')
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
            }
            let has_in_mods = !ins.is_empty();
            let has_out_mods = !outs.is_empty();
            let params = string_array_lower(item.get("supported_parameters"));

            let mut caps = Vec::new();
            let mut eps = Vec::new();
            let has_in = |k: &str| ins.iter().any(|m| m == k);
            let has_out = |k: &str| outs.iter().any(|m| m == k);

            // 注意：OpenRouter 对话模型的 audio 输入/输出模态仅记录概念能力或忽略端点，
            // 绝不误标为 `/audio/transcriptions` 或 `/audio/speech` 语音端点。
            let provenance = if has_out_mods {
                if has_in("text") && has_out("text") {
                    push_unique(&mut caps, ModelCapability::Chat);
                    push_unique(&mut eps, ModelEndpointKind::ChatCompletions);
                }
                if params.iter().any(|p| p == "tools") {
                    push_unique(&mut caps, ModelCapability::ToolUse);
                }
                if params
                    .iter()
                    .any(|p| p == "reasoning" || p == "include_reasoning")
                {
                    push_unique(&mut caps, ModelCapability::Reasoning);
                }
                // 视觉识图（Vision）必须同时满足输入含 image 且输出含 text；纯图进图出/文+图进图出仅标生图/改图。
                if has_in("image") && has_out("text") {
                    push_unique(&mut caps, ModelCapability::Vision);
                    push_unique(&mut eps, ModelEndpointKind::ChatCompletions);
                }
                if has_out("image") {
                    push_unique(&mut caps, ModelCapability::ImageGen);
                    push_unique(&mut eps, ModelEndpointKind::ChatCompletions);
                    if has_in("image") {
                        push_unique(&mut caps, ModelCapability::ImageEdit);
                    }
                }
                CapabilityProvenance::UpstreamMetadata
            } else {
                // 上游完全未提供 output_modalities（且无 modality `a->b`）时回退结合 ID 规则与已知输入模态/参数，
                // 避免输出模态缺失时把纯改图/未知模型盲标为 Vision，或把已知对话模型漏成空能力。
                let fallback = infer_from_model_id(id);
                let is_excluded = fallback.provenance == CapabilityProvenance::HeuristicRule
                    && fallback.capabilities.is_empty();
                caps = fallback.capabilities;
                eps = fallback.endpoints;
                if has_in_mods {
                    if !has_in("text") {
                        caps.retain(|c| *c != ModelCapability::Chat);
                    }
                    if !has_in("image") {
                        caps.retain(|c| {
                            !matches!(c, ModelCapability::Vision | ModelCapability::ImageEdit)
                        });
                    } else if caps.contains(&ModelCapability::Chat) {
                        push_unique(&mut caps, ModelCapability::Vision);
                    }
                }
                if !is_excluded {
                    if params.iter().any(|p| p == "tools") {
                        push_unique(&mut caps, ModelCapability::ToolUse);
                    }
                    if params
                        .iter()
                        .any(|p| p == "reasoning" || p == "include_reasoning")
                    {
                        push_unique(&mut caps, ModelCapability::Reasoning);
                    }
                }
                if (has_in_mods || !params.is_empty()) && !caps.is_empty() {
                    CapabilityProvenance::UpstreamMetadata
                } else {
                    fallback.provenance
                }
            };

            if !map.contains_key(id) {
                order.push(id.to_owned());
            }
            map.insert(
                id.to_owned(),
                ProviderModelEntry {
                    id: id.to_owned(),
                    display_name,
                    source: ProviderModelSource::Upstream,
                    detected_capabilities: caps,
                    supported_endpoints: eps,
                    provenance,
                    capability_overrides: None,
                },
            );
        }
    }

    if let Some(items) = images_models_json
        .and_then(|v| v.get("data"))
        .and_then(Value::as_array)
    {
        for item in items {
            let Some(id) = item.get("id").and_then(Value::as_str).map(str::trim) else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            let supports_edit = item
                .pointer("/supported_parameters/input_references/max")
                .and_then(Value::as_u64)
                .is_some_and(|max| max > 0);
            let display_name = item
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);

            let entry = map.entry(id.to_owned()).or_insert_with(|| {
                order.push(id.to_owned());
                ProviderModelEntry {
                    id: id.to_owned(),
                    display_name: display_name.clone(),
                    source: ProviderModelSource::Upstream,
                    detected_capabilities: Vec::new(),
                    supported_endpoints: Vec::new(),
                    provenance: CapabilityProvenance::UpstreamMetadata,
                    capability_overrides: None,
                }
            });
            if entry.display_name.is_none() {
                entry.display_name = display_name;
            }
            entry.provenance = CapabilityProvenance::UpstreamMetadata;
            push_unique(&mut entry.detected_capabilities, ModelCapability::ImageGen);
            push_unique(
                &mut entry.supported_endpoints,
                ModelEndpointKind::ImagesGenerations,
            );
            if supports_edit {
                push_unique(&mut entry.detected_capabilities, ModelCapability::ImageEdit);
                push_unique(
                    &mut entry.supported_endpoints,
                    ModelEndpointKind::ImagesEdits,
                );
            }
        }
    }

    order.into_iter().filter_map(|id| map.remove(&id)).collect()
}

/// 第 ① 级：解析本机 Ollama `POST /api/show` 返回的原生 `capabilities` 数组。
pub fn parse_ollama_show_capabilities(model_id: &str, show_json: &Value) -> ProviderModelEntry {
    let raw_caps = string_array_lower(show_json.get("capabilities"));
    let mut caps = Vec::new();
    let mut eps = Vec::new();
    for cap in &raw_caps {
        match cap.as_str() {
            "completion" => {
                push_unique(&mut caps, ModelCapability::Chat);
                push_unique(&mut eps, ModelEndpointKind::ChatCompletions);
            }
            "tools" => push_unique(&mut caps, ModelCapability::ToolUse),
            "vision" => push_unique(&mut caps, ModelCapability::Vision),
            "thinking" => push_unique(&mut caps, ModelCapability::Reasoning),
            _ => {}
        }
    }
    let provenance = if !raw_caps.is_empty() {
        CapabilityProvenance::UpstreamMetadata
    } else {
        let inferred = infer_from_model_id(model_id);
        caps = inferred.capabilities;
        eps = inferred.endpoints;
        inferred.provenance
    };
    ProviderModelEntry {
        id: model_id.trim().to_owned(),
        display_name: None,
        source: ProviderModelSource::Upstream,
        detected_capabilities: caps,
        supported_endpoints: eps,
        provenance,
        capability_overrides: None,
    }
}

/// 第 ①/② 级：解析通用 OpenAI 兼容网关 / SiliconFlow / One-API / Magpie `/v1/models` 单条对象。
///
/// 当 `magpie_image_kind == true`（来自 Magpie `GET /v1/models?kind=image`）时，显式归类为
/// `ImageGen` + `ImagesGenerations`，绝不按模型名误路由到 Chat 多模态。
pub fn parse_compat_model_entry(
    item: &Value,
    magpie_image_kind: bool,
) -> Option<ProviderModelEntry> {
    let obj = item.as_object()?;
    let id = obj.get("id").and_then(Value::as_str)?.trim();
    if id.is_empty() {
        return None;
    }
    let display_name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut caps = Vec::new();
    let mut eps = Vec::new();
    let mut has_upstream_metadata = false;

    if magpie_image_kind {
        has_upstream_metadata = true;
        push_unique(&mut caps, ModelCapability::ImageGen);
        push_unique(&mut eps, ModelEndpointKind::ImagesGenerations);
    }

    if let Some(endpoints) = obj.get("supported_endpoints").and_then(Value::as_array) {
        for ep in endpoints.iter().filter_map(Value::as_str) {
            has_upstream_metadata = true;
            let lower = ep.to_ascii_lowercase();
            if lower.contains("chat/completions")
                || lower.contains("/responses")
                || lower.contains("/messages")
            {
                push_unique(&mut caps, ModelCapability::Chat);
                push_unique(&mut eps, ModelEndpointKind::ChatCompletions);
            }
            if lower.contains("images/generations") {
                push_unique(&mut caps, ModelCapability::ImageGen);
                push_unique(&mut eps, ModelEndpointKind::ImagesGenerations);
            }
            if lower.contains("images/edits") {
                push_unique(&mut caps, ModelCapability::ImageEdit);
                push_unique(&mut eps, ModelEndpointKind::ImagesEdits);
            }
            if lower.contains("audio/transcriptions") {
                push_unique(&mut caps, ModelCapability::Asr);
                push_unique(&mut eps, ModelEndpointKind::AudioTranscriptions);
            }
            if lower.contains("audio/speech") {
                push_unique(&mut caps, ModelCapability::Tts);
                push_unique(&mut eps, ModelEndpointKind::AudioSpeech);
            }
        }
    }

    for key in ["sub_type", "type", "task", "pipeline_tag", "domain", "kind"] {
        if let Some(val) = obj.get(key).and_then(Value::as_str) {
            let lower = val.trim().to_ascii_lowercase();
            match lower.as_str() {
                "asr"
                | "stt"
                | "speech-to-text"
                | "automatic-speech-recognition"
                | "audio-transcriptions" => {
                    has_upstream_metadata = true;
                    push_unique(&mut caps, ModelCapability::Asr);
                    push_unique(&mut eps, ModelEndpointKind::AudioTranscriptions);
                }
                "tts" | "text-to-speech" | "audio-speech" => {
                    has_upstream_metadata = true;
                    push_unique(&mut caps, ModelCapability::Tts);
                    push_unique(&mut eps, ModelEndpointKind::AudioSpeech);
                }
                "chat" | "llm" | "text-generation" | "conversational" => {
                    has_upstream_metadata = true;
                    push_unique(&mut caps, ModelCapability::Chat);
                    push_unique(&mut eps, ModelEndpointKind::ChatCompletions);
                }
                "text-to-image" | "image" => {
                    has_upstream_metadata = true;
                    push_unique(&mut caps, ModelCapability::ImageGen);
                    push_unique(&mut eps, ModelEndpointKind::ImagesGenerations);
                }
                "image-to-image" => {
                    has_upstream_metadata = true;
                    push_unique(&mut caps, ModelCapability::ImageEdit);
                    push_unique(&mut eps, ModelEndpointKind::ImagesEdits);
                }
                "embedding" | "embeddings" | "rerank" | "reranker" | "text-to-video"
                | "moderation" | "video" | "decision" => {
                    has_upstream_metadata = true;
                }
                _ => {}
            }
        }
    }

    let provenance = if has_upstream_metadata {
        // 当兼容网关仅返回粗粒度 chat 分类（如 SiliconFlow `"sub_type": "chat"`）且无专用语音/图像标签时，
        // 补充合并已知家族的对话附加能力（tool_use / vision / reasoning），未知模型仍不臆断 tool_use。
        if !magpie_image_kind && caps == [ModelCapability::Chat] {
            let inferred = infer_from_model_id(id);
            if inferred.provenance == CapabilityProvenance::HeuristicRule {
                for extra in inferred.capabilities {
                    if matches!(
                        extra,
                        ModelCapability::ToolUse
                            | ModelCapability::Vision
                            | ModelCapability::Reasoning
                    ) {
                        push_unique(&mut caps, extra);
                    }
                }
            }
        }
        CapabilityProvenance::UpstreamMetadata
    } else {
        let inferred = infer_from_model_id(id);
        caps = inferred.capabilities;
        eps = inferred.endpoints;
        inferred.provenance
    };

    // 粗粒度 chat / image / asr / tts 元数据不能覆盖已知的协议限制。
    if has_upstream_metadata {
        let lower = id.to_ascii_lowercase();
        let full = strip_tag_suffix(&lower);
        let base = full.rsplit('/').next().unwrap_or(full);
        if is_realtime_omni(base) {
            caps.retain(|cap| {
                !matches!(
                    cap,
                    ModelCapability::Chat
                        | ModelCapability::Vision
                        | ModelCapability::Asr
                        | ModelCapability::Tts
                )
            });
            eps.retain(|ep| {
                !matches!(
                    ep,
                    ModelEndpointKind::ChatCompletions
                        | ModelEndpointKind::AudioTranscriptions
                        | ModelEndpointKind::AudioSpeech
                )
            });
        }
        if !supports_transcriptions(base) {
            eps.retain(|ep| *ep != ModelEndpointKind::AudioTranscriptions);
        }
        if crate::url::validate_http_audio_model(base).is_err() {
            eps.retain(|ep| *ep != ModelEndpointKind::AudioSpeech);
        }
        if crate::image_async_task::is_z_image(base) {
            caps.retain(|cap| *cap != ModelCapability::ImageEdit);
            eps.retain(|ep| *ep != ModelEndpointKind::ImagesEdits);
            push_unique(&mut caps, ModelCapability::ImageGen);
        } else if base.starts_with("qwen-image") || crate::image_async_task::is_wan27_image(base) {
            for cap in infer_from_model_id(id).capabilities {
                push_unique(&mut caps, cap);
            }
        }
    }
    Some(ProviderModelEntry {
        id: id.to_owned(),
        display_name,
        source: ProviderModelSource::Upstream,
        detected_capabilities: caps,
        supported_endpoints: eps,
        provenance,
        capability_overrides: None,
    })
}

/// 归并上游刷新结果与现有模型目录（1000 条上限与分页失败保护，M2 闭环）：
/// - 100% 保留既有 `capability_overrides` 与 `source == Manual` 条目；
/// - `partial_refresh == true` 时保留未被本次拉取覆盖的既有上游条目，绝不因分页中断删模型；
/// - 超出 `max_models` 时严格按「① 已绑定槽位模型 > ② 手填条目 > ③ 有用户覆写的条目 > ④ 上游普通条目」截断。
pub fn merge_model_catalog(
    existing: &[ProviderModelEntry],
    discovered: &[ProviderModelEntry],
    bound_model_ids: &HashSet<String>,
    partial_refresh: bool,
    max_models: usize,
) -> Vec<ProviderModelEntry> {
    let mut existing_by_id: HashMap<&str, &ProviderModelEntry> = HashMap::new();
    for entry in existing {
        existing_by_id.insert(entry.id.as_str(), entry);
    }

    let mut merged: Vec<ProviderModelEntry> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // 1) 先合入本次发现的上游条目，继承已有的手工能力覆写
    for fresh in discovered {
        if !seen.insert(fresh.id.clone()) {
            continue;
        }
        let mut next = fresh.clone();
        if let Some(prev) = existing_by_id.get(fresh.id.as_str()) {
            next.capability_overrides = prev.capability_overrides.clone();
            if prev.source == ProviderModelSource::Manual {
                next.source = ProviderModelSource::Manual;
            }
            if next.display_name.is_none() {
                next.display_name = prev.display_name.clone();
            }
        }
        merged.push(next);
    }

    // 2) 补回未被本次覆盖的保留条目（手工条目、已绑定条目、或部分分页失败时的既有上游条目）
    for prev in existing {
        if seen.contains(&prev.id) {
            continue;
        }
        let must_keep = prev.source == ProviderModelSource::Manual
            || bound_model_ids.contains(&prev.id)
            || partial_refresh;
        if must_keep {
            seen.insert(prev.id.clone());
            merged.push(prev.clone());
        }
    }

    if merged.len() <= max_models {
        return merged;
    }

    // 3) 按优先级保留前 max_models 条，并维持相对稳定顺序
    let mut indexed: Vec<(usize, u8)> = merged
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            let tier = if bound_model_ids.contains(&entry.id) {
                0
            } else if entry.source == ProviderModelSource::Manual {
                1
            } else if entry.capability_overrides.is_some() {
                2
            } else {
                3
            };
            (idx, tier)
        })
        .collect();
    indexed.sort_by_key(|&(idx, tier)| (tier, idx));
    let mut keep_indices: Vec<usize> = indexed
        .into_iter()
        .take(max_models)
        .map(|(i, _)| i)
        .collect();
    keep_indices.sort_unstable();
    keep_indices
        .into_iter()
        .map(|idx| merged[idx].clone())
        .collect()
}
