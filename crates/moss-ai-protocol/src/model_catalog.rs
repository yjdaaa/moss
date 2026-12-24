//! 公开模型能力目录（基于 `anomalyco/models.dev` MIT 精简快照，Rank 0、零网络依赖）。
//!
//! 职责与安全红线：
//! - 仅存储概念能力（`ModelCapability`）、显示名、家族、发布日期与上下文窗口，**绝不包含 `ModelEndpointKind`**；
//! - `enrich_provider_model_for_view` 只在读取视图层做动态叠加，绝不修改 `supported_endpoints` 或 `capability_overrides`，
//!   绝不覆盖 `DoubaoWs` / `EdgeTts` / `GptSovits` / `Deepgram` / `FishAudio` / `ElevenLabs` / `AssemblyAi` / `TypeSafe` 专用协议的能力；
//! - `context_window` 仅在当前 `vendor_id` 精确命中或所有来源一致时返回 `Some(ctx)`，冲突时返回 `None` 绝不臆断；
//! - `parse_models_dev_api_json` 与 `scripts/sync-model-catalog-snapshot.mjs` 保持严格同口径，供后续在线同步直接复用。

use crate::capability::{
    CapabilityProvenance, ModelCapability, ModelEndpointKind, ProviderModelEntry,
    ProviderModelSource, infer_from_model_id, is_excluded_non_generative_model_id,
    is_video_or_music_model,
};
use crate::registry::{LocalGatewayPreset, ProviderProtocolFamily};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::OnceLock;

/// 内置精简快照 JSON（由 `scripts/sync-model-catalog-snapshot.mjs` 生成）。
const BUILTIN_SNAPSHOT_JSON: &str = include_str!("../data/model_catalog_snapshot.json");

/// `parse_models_dev_api_json` 接受的最大原始 JSON 字节数（32 MiB，防超大畸形响应 OOM）。
pub const MAX_MODELS_DEV_API_BYTES: usize = 32 * 1024 * 1024;

/// 公开目录允许收录的最大模型条目数上限。
pub const MAX_CATALOG_MODELS: usize = 10_000;

/// 公开目录默认来源标识。
pub const PUBLIC_CATALOG_SOURCE: &str = "models.dev";

const MAX_CONTEXT_WINDOW: u64 = 100_000_000;

const TAG_SUFFIXES: &[&str] = &[
    ":free",
    ":online",
    ":latest",
    ":beta",
    ":extended",
    ":thinking",
    ":tee",
    ":exacto",
    ":nitro",
    ":floor",
];

const INGEST_TAG_SUFFIXES: &[&str] = &[
    ":free",
    ":online",
    ":latest",
    ":beta",
    ":extended",
    ":thinking",
];

const SKIPPED_INGEST_TAG_TOKENS: &[&str] = &[":tee", ":exacto", ":nitro", ":floor"];

/// 单厂商与顶层模型记录存在差异时的覆盖字段（绝不含端点）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogProviderOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c: Option<Vec<ModelCapability>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r: Option<String>,
}

/// 快照中单条模型的精简记录（绝不含端点）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogModelRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub f: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub c: Vec<ModelCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx: Option<u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub p: BTreeMap<String, CatalogProviderOverride>,
}

/// 精简公开模型目录快照（按模型 key 确定性排序）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicModelCatalogSnapshot {
    pub source: String,
    pub generated_at: String,
    pub models: BTreeMap<String, CatalogModelRecord>,
}

/// 公开模型目录元信息（透出给前端展示当前目录日期与规模）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicModelCatalogMeta {
    pub source: String,
    pub generated_at: String,
    pub model_count: usize,
    pub is_synced: bool,
}

/// 目录查找命中后的只读解析结果（绝不含端点）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCatalogModel {
    pub canonical_key: String,
    pub display_name: Option<String>,
    pub family: Option<String>,
    pub release_date: Option<String>,
    pub capabilities: Vec<ModelCapability>,
    pub context_window: Option<u32>,
}

/// 运行期只读公开模型能力目录（支持内置快照与后续在线同步快照替换）。
#[derive(Debug, Clone)]
pub struct PublicModelCatalog {
    snapshot: PublicModelCatalogSnapshot,
    is_synced: bool,
}

impl PublicModelCatalog {
    /// 由精简快照构造只读目录实例。
    pub fn from_snapshot(snapshot: PublicModelCatalogSnapshot, is_synced: bool) -> Self {
        Self {
            snapshot,
            is_synced,
        }
    }

    pub fn meta(&self) -> PublicModelCatalogMeta {
        PublicModelCatalogMeta {
            source: self.snapshot.source.clone(),
            generated_at: self.snapshot.generated_at.clone(),
            model_count: self.snapshot.models.len(),
            is_synced: self.is_synced,
        }
    }

    pub fn snapshot(&self) -> &PublicModelCatalogSnapshot {
        &self.snapshot
    }

    pub fn source(&self) -> &str {
        &self.snapshot.source
    }

    pub fn generated_at(&self) -> &str {
        &self.snapshot.generated_at
    }

    pub fn model_count(&self) -> usize {
        self.snapshot.models.len()
    }

    pub fn is_synced(&self) -> bool {
        self.is_synced
    }

    /// 按「`vendor_id + id` → 精确 `id` → 去 tag → 裸 `id` → 版本分隔符归一化 → 剥日期/`-latest` 后缀」查找模型。
    ///
    /// 当仅通过剥离日期/`-latest` 后缀回退命中基础款时：
    /// - 仅继承能力、`family` 与可选显示名；
    /// - `context_window` 严格返回 `None`；
    /// - `release_date` 仅取模型 ID 自带日期（解析不出返回 `None`，绝不借用基础款日期）。
    pub fn lookup(&self, model_id: &str, vendor_id: Option<&str>) -> Option<ResolvedCatalogModel> {
        let lower = model_id.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return None;
        }
        let canon_vendor = vendor_id.and_then(normalize_vendor_id);
        let candidates = build_lookup_candidates(&lower, canon_vendor);

        for candidate in candidates {
            if let Some(rec) = self.snapshot.models.get(&candidate.key) {
                return Some(resolve_record(
                    &candidate.key,
                    rec,
                    canon_vendor,
                    candidate.date_stripped_fallback,
                ));
            }
        }
        None
    }
}

/// 视图层模型能力判定来源（兼容 `CapabilityProvenance`，新增 `PublicCatalog`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelViewProvenance {
    UpstreamMetadata,
    PublicCatalog,
    HeuristicRule,
    Unknown,
    UserOverride,
}

impl From<CapabilityProvenance> for ModelViewProvenance {
    fn from(value: CapabilityProvenance) -> Self {
        match value {
            CapabilityProvenance::UpstreamMetadata => Self::UpstreamMetadata,
            CapabilityProvenance::HeuristicRule => Self::HeuristicRule,
            CapabilityProvenance::Unknown => Self::Unknown,
            CapabilityProvenance::UserOverride => Self::UserOverride,
        }
    }
}

/// 面向前端与接口返回的只读模型视图（兼容 `ProviderModelEntry` 全部字段，附加展示元数据）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderModelView {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default)]
    pub source: ProviderModelSource,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detected_capabilities: Vec<ModelCapability>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supported_endpoints: Vec<ModelEndpointKind>,
    pub provenance: ModelViewProvenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_overrides: Option<Vec<ModelCapability>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
}

impl ProviderModelView {
    /// 按「用户手工覆写 > 自动/公开目录检测」返回生效能力标签。
    pub fn effective_capabilities(&self) -> &[ModelCapability] {
        self.capability_overrides
            .as_deref()
            .unwrap_or(&self.detected_capabilities)
    }

    pub fn effective_provenance(&self) -> ModelViewProvenance {
        if self.capability_overrides.is_some() {
            ModelViewProvenance::UserOverride
        } else {
            self.provenance
        }
    }
}

/// 返回随二进制内置的只读公开模型目录（`OnceLock` 惰性解析一次）。
pub fn builtin_public_model_catalog() -> &'static PublicModelCatalog {
    static BUILTIN: OnceLock<PublicModelCatalog> = OnceLock::new();
    BUILTIN.get_or_init(|| {
        let snapshot: PublicModelCatalogSnapshot = serde_json::from_str(BUILTIN_SNAPSHOT_JSON)
            .expect("内置 model_catalog_snapshot.json 必须为合法快照 JSON");
        PublicModelCatalog::from_snapshot(snapshot, false)
    })
}

/// 将 MOSS `vendor_id` 或 `models.dev` 供应商键归一化为公开目录规范厂商键。
pub fn normalize_vendor_id(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "dashscope"
        | "alibaba"
        | "alibaba-cn"
        | "alibaba-token-plan"
        | "alibaba-token-plan-cn"
        | "alibaba-coding-plan"
        | "alibaba-coding-plan-cn"
        | "bailian" => Some("dashscope"),
        "deepseek" => Some("deepseek"),
        "zhipu" | "zhipuai" | "zhipuai-coding-plan" => Some("zhipu"),
        "moonshot"
        | "moonshotai"
        | "moonshotai-cn"
        | "kimi"
        | "kimi-code-plan-cn"
        | "kimi-code-plan-global" => Some("moonshot"),
        "minimax" | "minimax-cn" | "minimax-coding-plan" | "minimax-cn-coding-plan" => {
            Some("minimax")
        }
        "volcengine" | "volcengine-coding-plan" | "ark" => Some("volcengine"),
        "siliconflow" | "siliconflow-cn" => Some("siliconflow"),
        "openrouter" => Some("openrouter"),
        "openai" => Some("openai"),
        "anthropic" => Some("anthropic"),
        "google" | "gemini" => Some("google"),
        "xai" => Some("xai"),
        "groq" => Some("groq"),
        "stepfun" | "stepfun-ai" => Some("stepfun"),
        "mistral" => Some("mistral"),
        "meta" => Some("meta"),
        _ => None,
    }
}

fn map_models_dev_provider_with_rank(raw_key: &str) -> Option<(&'static str, u8)> {
    match raw_key.trim().to_ascii_lowercase().as_str() {
        "alibaba-cn" | "dashscope" => Some(("dashscope", 1)),
        "alibaba" => Some(("dashscope", 2)),
        "alibaba-token-plan-cn" => Some(("dashscope", 3)),
        "alibaba-token-plan" => Some(("dashscope", 4)),
        "alibaba-coding-plan-cn" => Some(("dashscope", 5)),
        "alibaba-coding-plan" => Some(("dashscope", 6)),
        "deepseek" => Some(("deepseek", 1)),
        "zhipuai" | "zhipu" => Some(("zhipu", 1)),
        "zhipuai-coding-plan" => Some(("zhipu", 3)),
        "moonshotai-cn" | "moonshot" => Some(("moonshot", 1)),
        "moonshotai" => Some(("moonshot", 2)),
        "kimi-code-plan-cn" => Some(("moonshot", 3)),
        "kimi-code-plan-global" => Some(("moonshot", 4)),
        "minimax-cn" => Some(("minimax", 1)),
        "minimax" => Some(("minimax", 2)),
        "minimax-cn-coding-plan" => Some(("minimax", 3)),
        "minimax-coding-plan" => Some(("minimax", 4)),
        "volcengine" | "ark" => Some(("volcengine", 1)),
        "volcengine-coding-plan" => Some(("volcengine", 3)),
        "openai" => Some(("openai", 1)),
        "anthropic" => Some(("anthropic", 1)),
        "google" | "gemini" => Some(("google", 1)),
        "xai" => Some(("xai", 1)),
        "groq" => Some(("groq", 1)),
        "stepfun" => Some(("stepfun", 1)),
        "stepfun-ai" => Some(("stepfun", 2)),
        "mistral" => Some(("mistral", 1)),
        "meta" => Some(("meta", 1)),
        "siliconflow-cn" => Some(("siliconflow", 7)),
        "siliconflow" => Some(("siliconflow", 8)),
        "openrouter" => Some(("openrouter", 9)),
        _ => None,
    }
}

fn native_vendor_for_bare_id(bare: &str) -> Option<&'static str> {
    if bare.starts_with("deepseek") {
        Some("deepseek")
    } else if bare.starts_with("qwen")
        || bare.starts_with("qwq")
        || bare.starts_with("qvq")
        || bare.starts_with("wan")
    {
        Some("dashscope")
    } else if bare.starts_with("glm") {
        Some("zhipu")
    } else if bare.starts_with("kimi") || bare.starts_with("moonshot") {
        Some("moonshot")
    } else if bare.starts_with("minimax") || bare.starts_with("abab") {
        Some("minimax")
    } else if bare.starts_with("doubao") || bare.starts_with("seed-") {
        Some("volcengine")
    } else if (bare.starts_with("gpt-") && !bare.starts_with("gpt-sovits"))
        || bare == "o1"
        || bare.starts_with("o1-")
        || bare == "o3"
        || bare.starts_with("o3-")
        || bare == "o4"
        || bare.starts_with("o4-")
    {
        Some("openai")
    } else if bare.starts_with("claude") {
        Some("anthropic")
    } else if bare.starts_with("gemini") || bare.starts_with("gemma") {
        Some("google")
    } else if bare.starts_with("grok") {
        Some("xai")
    } else if bare.starts_with("step-") || bare.starts_with("stepaudio") {
        Some("stepfun")
    } else if bare.starts_with("mistral")
        || bare.starts_with("mixtral")
        || bare.starts_with("codestral")
        || bare.starts_with("pixtral")
        || bare.starts_with("voxtral")
    {
        Some("mistral")
    } else if bare.starts_with("llama") || bare.starts_with("codellama") {
        Some("meta")
    } else {
        None
    }
}

fn has_control_chars(s: &str) -> bool {
    s.chars().any(char::is_control)
}

fn sanitize_text(raw: Option<&str>, max_chars: usize) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars || has_control_chars(trimmed) {
        return None;
    }
    Some(trimmed.to_owned())
}

fn parse_two_digits(bytes: &[u8]) -> Option<u8> {
    if bytes.len() != 2 || !bytes[0].is_ascii_digit() || !bytes[1].is_ascii_digit() {
        return None;
    }
    Some((bytes[0] - b'0') * 10 + (bytes[1] - b'0'))
}

fn normalize_release_date(raw: Option<&str>) -> Option<String> {
    let s = sanitize_text(raw, 32)?;
    let b = s.as_bytes();
    if b.len() == 10
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[7] == b'-'
        && let Some(m) = parse_two_digits(&b[5..7])
        && let Some(d) = parse_two_digits(&b[8..10])
        && (1..=12).contains(&m)
        && (1..=31).contains(&d)
    {
        return Some(s);
    }
    if b.len() == 7
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && let Some(m) = parse_two_digits(&b[5..7])
        && (1..=12).contains(&m)
    {
        return Some(format!("{s}-01"));
    }
    None
}

fn strip_ingest_tag(lower: &str) -> (&str, bool) {
    for tag in INGEST_TAG_SUFFIXES {
        if let Some(stripped) = lower.strip_suffix(tag) {
            return (stripped, true);
        }
    }
    (lower, false)
}

fn strip_any_tag(lower: &str) -> &str {
    for tag in TAG_SUFFIXES {
        if let Some(stripped) = lower.strip_suffix(tag) {
            return stripped;
        }
    }
    lower
}

fn collect_modality_set(value: Option<&Value>) -> HashSet<String> {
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

fn is_excluded_models_dev_entry(
    full_without_tag: &str,
    bare: &str,
    out_mods: &HashSet<String>,
) -> bool {
    if is_excluded_non_generative_model_id(full_without_tag, bare) {
        return true;
    }
    if bare.contains("-realtime") || bare.contains("-live-") || bare.ends_with("-live") {
        return true;
    }
    if out_mods.contains("video") && !out_mods.contains("text") && !out_mods.contains("image") {
        return true;
    }
    is_video_or_music_model(bare)
}

fn extract_models_dev_capabilities(
    bare: &str,
    model_obj: &serde_json::Map<String, Value>,
    in_mods: &HashSet<String>,
    out_mods: &HashSet<String>,
) -> Vec<ModelCapability> {
    let mut caps = Vec::new();
    let in_text = in_mods.contains("text");
    let in_image = in_mods.contains("image");
    let in_audio = in_mods.contains("audio");
    let out_text = out_mods.contains("text");
    let out_image = out_mods.contains("image");
    let out_audio = out_mods.contains("audio");

    if in_text && out_text {
        caps.push(ModelCapability::Chat);
    }
    if model_obj.get("tool_call").and_then(Value::as_bool) == Some(true) && out_text {
        caps.push(ModelCapability::ToolUse);
    }
    // 只有能输出文本的多模态模型才具备视觉理解（Vision）；纯 text+image -> image 为生图/改图模型。
    if in_image && out_text {
        caps.push(ModelCapability::Vision);
    }
    if model_obj.get("reasoning").and_then(Value::as_bool) == Some(true) && out_text {
        caps.push(ModelCapability::Reasoning);
    }
    if out_image {
        caps.push(ModelCapability::ImageGen);
        if in_image && !crate::image_async_task::is_z_image(bare) {
            caps.push(ModelCapability::ImageEdit);
        }
    }
    if in_text && !in_audio && !in_image && out_audio && !out_text && !out_image {
        caps.push(ModelCapability::Tts);
    }
    if in_audio && !in_text && out_text && !out_audio && !out_image {
        caps.push(ModelCapability::Asr);
    }
    caps
}

struct Observation {
    is_tag_variant: u8,
    native_bonus: u8,
    rank: u8,
    src_provider_key: String,
    vendor: &'static str,
    raw_id: String,
    name: Option<String>,
    family: Option<String>,
    r: Option<String>,
    ctx: Option<u32>,
    c: Vec<ModelCapability>,
}

/// 按与 `scripts/sync-model-catalog-snapshot.mjs` 完全一致的口径解析官方 `models.dev/api.json`。
///
/// - 校验字节上限、顶层对象结构与 `generated_at`；
/// - 仅提取概念能力（`ModelCapability`）、显示名、家族、发布日期与上下文窗口，绝不生成端点；
/// - `ctx` 仅在全部来源一致时写入顶层，存在冲突时省略顶层并仅在单厂商无内部冲突时写入 `p[vendor].ctx`。
pub fn parse_models_dev_api_json(
    raw: &str,
    generated_at: &str,
) -> Result<PublicModelCatalogSnapshot, String> {
    if raw.trim().is_empty() {
        return Err("models.dev 原始输入为空".to_owned());
    }
    if raw.len() > MAX_MODELS_DEV_API_BYTES {
        return Err(format!(
            "models.dev 输入超过 {MAX_MODELS_DEV_API_BYTES} 字节上限"
        ));
    }
    if has_control_chars(generated_at) {
        return Err("generated_at 不能为空且不能包含控制字符".to_owned());
    }
    let clean_date = sanitize_text(Some(generated_at), 64)
        .ok_or_else(|| "generated_at 不能为空且不能包含控制字符".to_owned())?;

    let parsed: Value =
        serde_json::from_str(raw).map_err(|e| format!("models.dev JSON 解析失败：{e}"))?;
    let Some(root_obj) = parsed.as_object() else {
        return Err("models.dev 顶层必须为 JSON 对象".to_owned());
    };

    let mut provider_keys: Vec<&String> = root_obj.keys().collect();
    provider_keys.sort();

    let mut by_bare: BTreeMap<String, Vec<Observation>> = BTreeMap::new();

    for src_provider_key in provider_keys {
        let Some((vendor, rank)) = map_models_dev_provider_with_rank(src_provider_key) else {
            continue;
        };
        let Some(models_obj) = root_obj
            .get(src_provider_key)
            .and_then(Value::as_object)
            .and_then(|p| p.get("models"))
            .and_then(Value::as_object)
        else {
            continue;
        };

        let mut model_keys: Vec<&String> = models_obj.keys().collect();
        model_keys.sort();

        for raw_key in model_keys {
            let Some(model_obj) = models_obj.get(raw_key).and_then(Value::as_object) else {
                continue;
            };
            let low = raw_key.trim().to_ascii_lowercase();
            if low.is_empty()
                || low.len() > 160
                || has_control_chars(&low)
                || low.chars().any(char::is_whitespace)
            {
                continue;
            }
            if low.starts_with('~') || low.starts_with("openrouter/") {
                continue;
            }
            if SKIPPED_INGEST_TAG_TOKENS
                .iter()
                .any(|tok| low.contains(tok))
            {
                continue;
            }

            let (without_tag, had_tag) = strip_ingest_tag(&low);
            let bare = without_tag.rsplit('/').next().unwrap_or("");
            if bare.is_empty() || bare.len() > 160 {
                continue;
            }

            let in_mods = collect_modality_set(
                model_obj
                    .get("modalities")
                    .and_then(Value::as_object)
                    .and_then(|m| m.get("input")),
            );
            let out_mods = collect_modality_set(
                model_obj
                    .get("modalities")
                    .and_then(Value::as_object)
                    .and_then(|m| m.get("output")),
            );
            if is_excluded_models_dev_entry(without_tag, bare, &out_mods) {
                continue;
            }
            let caps = extract_models_dev_capabilities(bare, model_obj, &in_mods, &out_mods);
            if caps.is_empty() {
                continue;
            }

            let name = sanitize_text(model_obj.get("name").and_then(Value::as_str), 120);
            let family =
                sanitize_text(model_obj.get("family").and_then(Value::as_str), 80).map(|f| {
                    let fl = f.to_ascii_lowercase();
                    if let Some(stripped) = fl.strip_suffix("-free")
                        && !stripped.is_empty()
                    {
                        stripped.to_owned()
                    } else {
                        fl
                    }
                });
            let release_date =
                normalize_release_date(model_obj.get("release_date").and_then(Value::as_str));
            let ctx = parse_context_window(
                model_obj
                    .get("limit")
                    .and_then(Value::as_object)
                    .and_then(|l| l.get("context")),
            );

            let native_bonus = if native_vendor_for_bare_id(bare) == Some(vendor) {
                0
            } else {
                1
            };

            if !by_bare.contains_key(bare) && by_bare.len() >= MAX_CATALOG_MODELS {
                return Err(format!("解析模型数超过上限 {MAX_CATALOG_MODELS}"));
            }
            by_bare
                .entry(bare.to_owned())
                .or_default()
                .push(Observation {
                    is_tag_variant: u8::from(had_tag),
                    native_bonus,
                    rank,
                    src_provider_key: src_provider_key.trim().to_ascii_lowercase(),
                    vendor,
                    raw_id: low,
                    name,
                    family,
                    r: release_date,
                    ctx,
                    c: caps,
                });
        }
    }

    if by_bare.is_empty() {
        return Err("models.dev 数据中未解析到任何有效模型".to_owned());
    }

    let mut models = BTreeMap::new();
    for (bare, mut obs) in by_bare {
        obs.sort_by(|a, b| {
            (
                a.is_tag_variant,
                a.native_bonus,
                a.rank,
                a.src_provider_key.as_str(),
                a.raw_id.as_str(),
            )
                .cmp(&(
                    b.is_tag_variant,
                    b.native_bonus,
                    b.rank,
                    b.src_provider_key.as_str(),
                    b.raw_id.as_str(),
                ))
        });

        let top_name = obs
            .iter()
            .find_map(|o| o.name.as_ref().filter(|n| !n.contains('/')).cloned())
            .or_else(|| obs.iter().find_map(|o| o.name.clone()));
        let top_family = obs.iter().find_map(|o| o.family.clone());
        let top_release = obs.iter().find_map(|o| o.r.clone());
        let top_caps = obs[0].c.clone();

        let all_ctxs: BTreeSet<u32> = obs.iter().filter_map(|o| o.ctx).collect();
        let top_ctx = if all_ctxs.len() == 1 {
            all_ctxs.into_iter().next()
        } else {
            None
        };

        let mut by_vendor: BTreeMap<&'static str, Vec<&Observation>> = BTreeMap::new();
        for o in &obs {
            by_vendor.entry(o.vendor).or_default().push(o);
        }

        let mut p = BTreeMap::new();
        for (vendor, v_obs) in by_vendor {
            let v_caps = if v_obs[0].c != top_caps {
                Some(v_obs[0].c.clone())
            } else {
                None
            };
            let v_ctxs: BTreeSet<u32> = v_obs.iter().filter_map(|o| o.ctx).collect();
            let v_ctx = if v_ctxs.len() == 1 {
                let only_ctx = v_ctxs.into_iter().next();
                if only_ctx != top_ctx { only_ctx } else { None }
            } else {
                None
            };
            let v_release = v_obs
                .iter()
                .find_map(|o| o.r.as_ref())
                .filter(|r| Some((*r).as_str()) != top_release.as_deref())
                .cloned();

            if v_caps.is_some() || v_ctx.is_some() || v_release.is_some() {
                p.insert(
                    vendor.to_owned(),
                    CatalogProviderOverride {
                        c: v_caps,
                        ctx: v_ctx,
                        r: v_release,
                    },
                );
            }
        }

        models.insert(
            bare,
            CatalogModelRecord {
                n: top_name,
                f: top_family,
                r: top_release,
                c: top_caps,
                ctx: top_ctx,
                p,
            },
        );
    }

    Ok(PublicModelCatalogSnapshot {
        source: PUBLIC_CATALOG_SOURCE.to_owned(),
        generated_at: clean_date,
        models,
    })
}

/// 解析 `limit.context`，与 JS `Number.isInteger` 对齐：同时接受 `1000000` 与 `1000000.0`，拒绝小数与越界值。
fn parse_context_window(value: Option<&Value>) -> Option<u32> {
    let v = value?;
    if let Some(n) = v.as_u64() {
        return (1..=MAX_CONTEXT_WINDOW)
            .contains(&n)
            .then(|| u32::try_from(n).ok())
            .flatten();
    }
    if let Some(f) = v.as_f64()
        && f.is_finite()
        && f.fract() == 0.0
        && f >= 1.0
        && f <= MAX_CONTEXT_WINDOW as f64
    {
        return Some(f as u32);
    }
    None
}

struct LookupCandidate {
    key: String,
    /// `None` 表示精确/命名空间/tag/版本分隔符命中；
    /// `Some(id_date)` 表示经剥离日期/`-latest` 后缀回退命中基础款，其中 `id_date` 为从当前模型 ID 自身解析出的 `YYYY-MM-DD`。
    date_stripped_fallback: Option<Option<String>>,
}

fn push_unique_candidate(
    list: &mut Vec<LookupCandidate>,
    key: String,
    date_stripped_fallback: Option<Option<String>>,
) {
    if !key.is_empty() && !list.iter().any(|c| c.key == key) {
        list.push(LookupCandidate {
            key,
            date_stripped_fallback,
        });
    }
}

/// 剥离模型 ID 尾部日期或 `-latest` 后缀，返回 `(基础前缀, 从 ID 自身解析出的 YYYY-MM-DD)`。
/// 仅含月日（无年份）或 `-latest` 时解析出的日期返回 `None`，绝不猜测年份或借用基础款日期。
fn strip_date_or_latest_suffix(s: &str) -> Option<(&str, Option<String>)> {
    if let Some(prefix) = s.strip_suffix("-latest")
        && prefix.len() >= 3
    {
        return Some((prefix, None));
    }
    let b = s.as_bytes();
    // -YYYY-MM-DD (11 bytes)
    if b.len() >= 14 {
        let start = b.len() - 11;
        let tail = &b[start..];
        if tail[0] == b'-'
            && tail[1] == b'2'
            && tail[2] == b'0'
            && tail[3].is_ascii_digit()
            && tail[4].is_ascii_digit()
            && tail[5] == b'-'
            && tail[8] == b'-'
            && let Some(m) = parse_two_digits(&tail[6..8])
            && let Some(d) = parse_two_digits(&tail[9..11])
            && (1..=12).contains(&m)
            && (1..=31).contains(&d)
        {
            return Some((&s[..start], Some(s[start + 1..].to_owned())));
        }
    }
    // -YYYYMMDD (9 bytes)
    if b.len() >= 12 {
        let start = b.len() - 9;
        let tail = &b[start..];
        if tail[0] == b'-'
            && tail[1] == b'2'
            && tail[2] == b'0'
            && tail[3].is_ascii_digit()
            && tail[4].is_ascii_digit()
            && let Some(m) = parse_two_digits(&tail[5..7])
            && let Some(d) = parse_two_digits(&tail[7..9])
            && (1..=12).contains(&m)
            && (1..=31).contains(&d)
        {
            let year = &s[start + 1..start + 5];
            return Some((&s[..start], Some(format!("{year}-{m:02}-{d:02}"))));
        }
    }
    // -MM-YYYY (8 bytes, e.g. command-r-08-2024)
    if b.len() >= 11 {
        let start = b.len() - 8;
        let tail = &b[start..];
        if tail[0] == b'-'
            && let Some(m) = parse_two_digits(&tail[1..3])
            && (1..=12).contains(&m)
            && tail[3] == b'-'
            && tail[4] == b'2'
            && tail[5] == b'0'
            && tail[6].is_ascii_digit()
            && tail[7].is_ascii_digit()
        {
            let year = &s[start + 4..start + 8];
            return Some((&s[..start], Some(format!("{year}-{m:02}-01"))));
        }
    }
    // -YYMMDD (7 bytes, e.g. Volcengine -261123)
    if b.len() >= 10 {
        let start = b.len() - 7;
        let tail = &b[start..];
        if tail[0] == b'-'
            && let Some(yy) = parse_two_digits(&tail[1..3])
            && (23..=39).contains(&yy)
            && let Some(m) = parse_two_digits(&tail[3..5])
            && let Some(d) = parse_two_digits(&tail[5..7])
            && (1..=12).contains(&m)
            && (1..=31).contains(&d)
        {
            return Some((&s[..start], Some(format!("20{yy:02}-{m:02}-{d:02}"))));
        }
    }
    // -MM-DD (6 bytes, e.g. OpenRouter -02-15，缺年份不猜日期)
    if b.len() >= 9 {
        let start = b.len() - 6;
        let tail = &b[start..];
        if tail[0] == b'-'
            && parse_two_digits(&tail[1..3]).is_some_and(|m| (1..=12).contains(&m))
            && tail[3] == b'-'
            && parse_two_digits(&tail[4..6]).is_some_and(|d| (1..=31).contains(&d))
        {
            return Some((&s[..start], None));
        }
    }
    // -MMDD (5 bytes, e.g. DeepSeek -0528，缺年份不猜日期)
    if b.len() >= 8 {
        let start = b.len() - 5;
        let tail = &b[start..];
        if tail[0] == b'-'
            && parse_two_digits(&tail[1..3]).is_some_and(|m| (1..=12).contains(&m))
            && parse_two_digits(&tail[3..5]).is_some_and(|d| (1..=31).contains(&d))
        {
            return Some((&s[..start], None));
        }
    }
    None
}

/// 将单位数字之间的版本号分隔符（如 `glm-5-4` ↔ `glm-5.4`、`claude-sonnet-4.6` ↔ `claude-sonnet-4-6`）做互换。
fn swap_version_separator(s: &str, from: u8, to: u8) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = bytes.to_vec();
    let mut changed = false;
    for i in 1..bytes.len().saturating_sub(1) {
        if bytes[i] == from && bytes[i - 1].is_ascii_digit() && bytes[i + 1].is_ascii_digit() {
            let after_next = bytes.get(i + 2).copied();
            if matches!(after_next, None | Some(b'-' | b'.')) {
                out[i] = to;
                changed = true;
            }
        }
    }
    if changed {
        String::from_utf8(out).ok()
    } else {
        None
    }
}

fn build_lookup_candidates(lower: &str, canon_vendor: Option<&str>) -> Vec<LookupCandidate> {
    let mut out = Vec::with_capacity(10);
    let trimmed_tilde = lower.strip_prefix('~').unwrap_or(lower);
    let without_tag = strip_any_tag(trimmed_tilde);
    let bare = without_tag.rsplit('/').next().unwrap_or(without_tag);

    if let Some(vendor) = canon_vendor {
        if !trimmed_tilde.contains('/') {
            push_unique_candidate(&mut out, format!("{vendor}/{trimmed_tilde}"), None);
        }
        if !without_tag.contains('/') {
            push_unique_candidate(&mut out, format!("{vendor}/{without_tag}"), None);
        }
    }
    push_unique_candidate(&mut out, trimmed_tilde.to_owned(), None);
    push_unique_candidate(&mut out, without_tag.to_owned(), None);
    push_unique_candidate(&mut out, bare.to_owned(), None);
    if let Some(v) = swap_version_separator(bare, b'-', b'.') {
        push_unique_candidate(&mut out, v, None);
    }
    if let Some(v) = swap_version_separator(bare, b'.', b'-') {
        push_unique_candidate(&mut out, v, None);
    }

    if let Some((stripped, id_date)) = strip_date_or_latest_suffix(bare) {
        push_unique_candidate(&mut out, stripped.to_owned(), Some(id_date.clone()));
        if let Some(v) = swap_version_separator(stripped, b'-', b'.') {
            push_unique_candidate(&mut out, v, Some(id_date.clone()));
        }
        if let Some(v) = swap_version_separator(stripped, b'.', b'-') {
            push_unique_candidate(&mut out, v, Some(id_date));
        }
    }
    out
}

fn resolve_record(
    canonical_key: &str,
    rec: &CatalogModelRecord,
    canon_vendor: Option<&str>,
    date_stripped_fallback: Option<Option<String>>,
) -> ResolvedCatalogModel {
    let vendor_ov = canon_vendor.and_then(|v| rec.p.get(v));
    let capabilities = vendor_ov
        .and_then(|o| o.c.as_ref())
        .unwrap_or(&rec.c)
        .clone();
    let (release_date, context_window) = match date_stripped_fallback {
        Some(id_date) => {
            // 剥日期回退命中基础款时，绝不借用基础款的 context_window 或 release_date。
            (id_date, None)
        }
        None => {
            let r = vendor_ov
                .and_then(|o| o.r.as_ref())
                .or(rec.r.as_ref())
                .cloned();
            // context_window 仅在当前 vendor_id 精确命中或所有来源一致（rec.ctx = Some）时返回，冲突时返回 None。
            let ctx = vendor_ov.and_then(|o| o.ctx).or(rec.ctx);
            (r, ctx)
        }
    };

    ResolvedCatalogModel {
        canonical_key: canonical_key.to_owned(),
        display_name: rec.n.clone(),
        family: rec.f.clone(),
        release_date,
        capabilities,
        context_window,
    }
}

fn infer_maker_from_base(base: &str) -> Option<&'static str> {
    if base.starts_with("deepseek") {
        Some("DeepSeek")
    } else if base.starts_with("qwen")
        || base.starts_with("qwq")
        || base.starts_with("qvq")
        || base.starts_with("wan")
        || base.starts_with("tongyi")
        || crate::image_async_task::is_z_image(base)
        || base.starts_with("cosyvoice")
        || base.starts_with("paraformer")
        || base.starts_with("sensevoice")
        || base.starts_with("fun-asr")
    {
        Some("Qwen")
    } else if base.starts_with("glm")
        || base.starts_with("chatglm")
        || base.starts_with("cogview")
        || base.starts_with("cogvideo")
        || base.starts_with("codegeex")
    {
        Some("智谱")
    } else if base.starts_with("minimax") || base.starts_with("abab") {
        Some("MiniMax")
    } else if base.starts_with("step-")
        || base.starts_with("stepaudio")
        || base.starts_with("step1")
        || base.starts_with("step2")
        || base.starts_with("step3")
    {
        Some("阶跃星辰")
    } else if base.starts_with("kimi") || base.starts_with("moonshot") {
        Some("Kimi")
    } else if base.starts_with("doubao")
        || base.starts_with("seed-")
        || base.starts_with("seedream")
        || base.starts_with("seededit")
        || base.starts_with("seedance")
        || base.starts_with("jimeng")
        || base.starts_with("volc.")
        || base.starts_with("coze-")
    {
        Some("豆包")
    } else if (base.starts_with("gpt-") && !base.starts_with("gpt-sovits"))
        || base == "o1"
        || base.starts_with("o1-")
        || base == "o3"
        || base.starts_with("o3-")
        || base == "o4"
        || base.starts_with("o4-")
        || base.starts_with("chatgpt-")
        || base.starts_with("dall-e")
        || base.starts_with("whisper")
        || base.starts_with("tts-1")
        || base.starts_with("sora")
        || base.starts_with("text-embedding-")
        || base.starts_with("omni-moderation")
    {
        Some("OpenAI")
    } else if base.starts_with("claude") {
        Some("Claude")
    } else if base.starts_with("gemini")
        || base.starts_with("gemma")
        || base.starts_with("nano-banana")
        || base.starts_with("imagen")
        || base.starts_with("veo")
    {
        Some("Gemini")
    } else if base.starts_with("grok") {
        Some("xAI")
    } else if base.starts_with("llama")
        || base.starts_with("meta-llama")
        || base.starts_with("codellama")
    {
        Some("Llama")
    } else if base.starts_with("mistral")
        || base.starts_with("mixtral")
        || base.starts_with("codestral")
        || base.starts_with("pixtral")
        || base.starts_with("voxtral")
        || base.starts_with("ministral")
        || base.starts_with("devstral")
        || base.starts_with("magistral")
    {
        Some("Mistral")
    } else {
        None
    }
}

fn infer_maker_from_family(family: &str) -> Option<&'static str> {
    let f = family.trim().to_ascii_lowercase();
    if f.is_empty() {
        return None;
    }
    if let Some(m) = infer_maker_from_base(&f) {
        return Some(m);
    }
    if f == "gpt" || f == "openai" || f.starts_with("openai-") {
        Some("OpenAI")
    } else if f == "step" || f.starts_with("stepfun") {
        Some("阶跃星辰")
    } else if f == "seed" || f.starts_with("seed-") {
        Some("豆包")
    } else {
        None
    }
}

fn infer_maker_from_namespace(ns: &str) -> Option<&'static str> {
    match ns {
        "deepseek" | "deepseek-ai" => Some("DeepSeek"),
        "qwen" | "alibaba" | "dashscope" => Some("Qwen"),
        "z-ai" | "zhipu" | "zhipuai" | "zai-org" => Some("智谱"),
        "minimax" | "minimaxai" => Some("MiniMax"),
        "stepfun" | "stepfun-ai" => Some("阶跃星辰"),
        "moonshotai" | "moonshot" | "kimi" => Some("Kimi"),
        "bytedance" | "volcengine" | "doubao" => Some("豆包"),
        "openai" => Some("OpenAI"),
        "anthropic" => Some("Claude"),
        "google" => Some("Gemini"),
        "x-ai" | "xai" => Some("xAI"),
        "meta-llama" | "meta" => Some("Llama"),
        "mistralai" | "mistral" => Some("Mistral"),
        _ => None,
    }
}

/// 推导模型的规范出品方品牌名称（与前端 `MAKER_ORDER` 严格对齐）。
pub fn infer_model_maker(model_id: &str, catalog_family: Option<&str>) -> &'static str {
    let lower = model_id.trim().to_ascii_lowercase();
    let trimmed_tilde = lower.strip_prefix('~').unwrap_or(&lower);
    let without_tag = strip_any_tag(trimmed_tilde);
    let (ns, base) = match without_tag.rsplit_once('/') {
        Some((prefix, tail)) => (Some(prefix.rsplit('/').next().unwrap_or(prefix)), tail),
        None => (None, without_tag),
    };

    if let Some(maker) = infer_maker_from_base(base) {
        return maker;
    }
    if let Some(fam) = catalog_family
        && let Some(maker) = infer_maker_from_family(fam)
    {
        return maker;
    }
    if let Some(prefix) = ns
        && let Some(maker) = infer_maker_from_namespace(prefix)
    {
        return maker;
    }
    "其他"
}

fn push_unique_cap(list: &mut Vec<ModelCapability>, cap: ModelCapability) {
    if !list.contains(&cap) {
        list.push(cap);
    }
}

fn is_dedicated_non_chat_cap(cap: ModelCapability) -> bool {
    matches!(
        cap,
        ModelCapability::ImageGen
            | ModelCapability::ImageEdit
            | ModelCapability::Tts
            | ModelCapability::Asr
    )
}

fn is_authoritative_upstream(
    entry: &ProviderModelEntry,
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
) -> bool {
    if entry.provenance != CapabilityProvenance::UpstreamMetadata {
        return false;
    }
    if protocol == ProviderProtocolFamily::OpenRouter {
        return true;
    }
    // 上游明确标注的非生成模型（如 embedding / rerank / video / moderation）必须尊重空能力
    if entry.detected_capabilities.is_empty() {
        return true;
    }
    // 专用生图/语音能力或非 chat_completions 端点属权威上游判定
    if entry
        .detected_capabilities
        .iter()
        .copied()
        .any(is_dedicated_non_chat_cap)
    {
        return true;
    }
    if entry
        .supported_endpoints
        .iter()
        .any(|ep| *ep != ModelEndpointKind::ChatCompletions)
    {
        return true;
    }
    // 本机网关仅 Ollama（`/api/show` 返回真实本地模型能力）视为权威上游；
    // Magpie / One-API / CustomLoopback 的粗粒度 `chat` 仍由公开目录补齐 `vision`/`tool_use`/`reasoning`。
    if protocol == ProviderProtocolFamily::LocalGateway
        && gateway_preset == Some(LocalGatewayPreset::Ollama)
    {
        return true;
    }
    false
}

fn effective_vendor_for_lookup(
    protocol: ProviderProtocolFamily,
    vendor_id: Option<&str>,
) -> Option<&str> {
    if let Some(v) = vendor_id.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(v);
    }
    match protocol {
        ProviderProtocolFamily::DashScope => Some("dashscope"),
        ProviderProtocolFamily::OpenRouter => Some("openrouter"),
        ProviderProtocolFamily::GeminiNative => Some("google"),
        _ => None,
    }
}

/// 在视图层动态叠加公开模型能力目录，产出 `ProviderModelView`（零落库、零改端点）。
///
/// 严格优先级与安全红线：
/// 1. `DoubaoWs` / `EdgeTts` / `GptSovits` / `Deepgram` / `FishAudio` / `ElevenLabs` / `AssemblyAi` / `TypeSafe` 专用协议绝不改写能力（仍填 `maker`）；
/// 2. `supported_endpoints` 与 `capability_overrides` 原样透传，绝不篡改；
/// 3. `user_override > 权威上游 > public_catalog > 泛化家族规则 > unknown`；
/// 4. 粗粒度上游（如仅标 `chat`）由公开目录补齐 `vision`/`tool_use`/`reasoning`，
///    专用语音/生图规则已识别的 `tts`/`asr`/`image_gen`/`image_edit` 绝不被目录抹掉。
pub fn enrich_provider_model_for_view(
    entry: &ProviderModelEntry,
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    vendor_id: Option<&str>,
    catalog: &PublicModelCatalog,
) -> ProviderModelView {
    // 专用语音 / 决策协议绝不覆盖能力，仅补充只读出品方标签
    if matches!(
        protocol,
        ProviderProtocolFamily::DoubaoWs
            | ProviderProtocolFamily::EdgeTts
            | ProviderProtocolFamily::GptSovits
            | ProviderProtocolFamily::Deepgram
            | ProviderProtocolFamily::ElevenLabs
            | ProviderProtocolFamily::AssemblyAi
            | ProviderProtocolFamily::FishAudio
            | ProviderProtocolFamily::TypeSafe
    ) {
        let provenance = if entry.capability_overrides.is_some() {
            ModelViewProvenance::UserOverride
        } else {
            ModelViewProvenance::from(entry.provenance)
        };
        return ProviderModelView {
            id: entry.id.clone(),
            display_name: entry.display_name.clone(),
            source: entry.source,
            detected_capabilities: entry.detected_capabilities.clone(),
            supported_endpoints: entry.supported_endpoints.clone(),
            provenance,
            capability_overrides: entry.capability_overrides.clone(),
            maker: Some(infer_model_maker(&entry.id, None).to_owned()),
            family: None,
            release_date: None,
            context_window: None,
        };
    }

    let lookup_vendor = effective_vendor_for_lookup(protocol, vendor_id);
    let catalog_hit = catalog.lookup(&entry.id, lookup_vendor);
    let catalog_family = catalog_hit.as_ref().and_then(|h| h.family.as_deref());

    let display_name = entry
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| catalog_hit.as_ref().and_then(|h| h.display_name.clone()));
    let maker = Some(infer_model_maker(&entry.id, catalog_family).to_owned());
    let family = catalog_hit.as_ref().and_then(|h| h.family.clone());
    let release_date = catalog_hit.as_ref().and_then(|h| h.release_date.clone());
    let context_window = catalog_hit.as_ref().and_then(|h| h.context_window);

    let lower = entry.id.trim().to_ascii_lowercase();
    let without_tag = strip_any_tag(&lower);
    let bare = without_tag.rsplit('/').next().unwrap_or(without_tag);

    // 1) 用户手工覆写严格最高优先级（原样保留 capability_overrides 与 detected_capabilities）
    let (detected_capabilities, provenance) = if entry.capability_overrides.is_some() {
        (
            entry.detected_capabilities.clone(),
            ModelViewProvenance::UserOverride,
        )
    } else if is_authoritative_upstream(entry, protocol, gateway_preset) {
        // 2) 权威上游元数据（OpenRouter、非生成显式排除、专用语音/生图或本机完整能力）
        (
            entry.detected_capabilities.clone(),
            ModelViewProvenance::UpstreamMetadata,
        )
    } else if entry.provenance == CapabilityProvenance::UpstreamMetadata {
        // 2b) 粗粒度上游（例如仅标 `sub_type: "chat"` 的兼容网关/硅基流动）：由公开目录补齐 vision/tool_use/reasoning
        let mut caps = entry.detected_capabilities.clone();
        let before_len = caps.len();
        if let Some(hit) = &catalog_hit {
            for &cap in &hit.capabilities {
                if matches!(
                    cap,
                    ModelCapability::Chat
                        | ModelCapability::ToolUse
                        | ModelCapability::Vision
                        | ModelCapability::Reasoning
                ) {
                    push_unique_cap(&mut caps, cap);
                }
            }
        }
        let prov = if caps.len() > before_len {
            ModelViewProvenance::PublicCatalog
        } else {
            ModelViewProvenance::UpstreamMetadata
        };
        (caps, prov)
    } else if is_excluded_non_generative_model_id(without_tag, bare) {
        // 显式排除的非生成模型（embedding / rerank / moderation / video / music / realtime omni / jev）
        (Vec::new(), ModelViewProvenance::HeuristicRule)
    } else if let Some(hit) = &catalog_hit
        && !hit.capabilities.is_empty()
    {
        // 3) 公开模型目录命中：保留专用语音/生图规则已识别的 tts/asr/image_gen/image_edit，绝不抹掉
        let mut caps = hit.capabilities.clone();
        let inferred = infer_from_model_id(&entry.id);
        for &cap in entry
            .detected_capabilities
            .iter()
            .chain(inferred.capabilities.iter())
        {
            if is_dedicated_non_chat_cap(cap) {
                push_unique_cap(&mut caps, cap);
            }
        }
        if crate::image_async_task::is_z_image(bare) {
            caps.retain(|cap| *cap != ModelCapability::ImageEdit);
        }
        (caps, ModelViewProvenance::PublicCatalog)
    } else {
        // 4) 泛化家族规则兜底（离线或新模型尚未进入快照） → 5) unknown
        let inferred = infer_from_model_id(&entry.id);
        if inferred.provenance == CapabilityProvenance::HeuristicRule {
            let mut caps = if entry.provenance == CapabilityProvenance::HeuristicRule
                && !entry.detected_capabilities.is_empty()
            {
                let mut merged = entry.detected_capabilities.clone();
                for cap in inferred.capabilities {
                    push_unique_cap(&mut merged, cap);
                }
                merged
            } else {
                inferred.capabilities
            };
            if crate::image_async_task::is_z_image(bare) {
                caps.retain(|cap| *cap != ModelCapability::ImageEdit);
            }
            (caps, ModelViewProvenance::HeuristicRule)
        } else if !entry.detected_capabilities.is_empty() {
            (
                entry.detected_capabilities.clone(),
                ModelViewProvenance::from(entry.provenance),
            )
        } else {
            (Vec::new(), ModelViewProvenance::Unknown)
        }
    };

    ProviderModelView {
        id: entry.id.clone(),
        display_name,
        source: entry.source,
        detected_capabilities,
        supported_endpoints: entry.supported_endpoints.clone(),
        provenance,
        capability_overrides: entry.capability_overrides.clone(),
        maker,
        family,
        release_date,
        context_window,
    }
}
