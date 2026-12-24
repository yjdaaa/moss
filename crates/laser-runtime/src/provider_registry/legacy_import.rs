//! 旧配置只读投影、扫描聚类助手（供一次性启动自动迁移 `auto_migrate.rs` 复用）与旧模型密钥白名单清理。
//!
//! 关键约束：
//! 1. `LegacyVoiceProjection` 只读投影 `settings.json` 中的 `draw_ai`、`voice.builtin_models`、
//!    `voice.builtin_vision`、`voice.builtin_jev` 与 `jev_api_key`，**绝不导入临时接管的 `voice.builtin_colab`**；
//! 2. 严格遵守 `moss-voice-host/src/builtin/settings.rs:55-101`：仅当前激活 profile 允许回退读取 `.main` 密钥，
//!    非激活 profile 绝不借用 `.main`；
//! 3. 按 `(protocol, binding_scope, key_owner_class, sha256(trimmed_api_key))` 聚类去重，
//!    空密钥或无法确认归属的条目绝不自动合并；
//! 4. `cleanup_legacy_model_secrets` 由后端按严格白名单在同一事务内清理旧模型密钥，绝不触碰账本密钥、Colab、插件、家居、声纹或设备令牌。

use std::collections::{BTreeMap, HashSet};

use moss_ai_protocol::capability::{CapabilityProvenance, ProviderModelEntry, ProviderModelSource};
use moss_ai_protocol::registry::{
    CredentialBindingScope, KeyRequirement, LocalGatewayPreset, ProviderProtocolFamily,
    validate_model_id,
};
use moss_ai_protocol::url::{
    compute_binding_scope, is_alibaba_compat_host, is_openrouter_https_url, is_typesafe_https_url,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::db::RuntimeDb;
use crate::jev_feedback::{
    expect_opt_array, expect_opt_object, expect_opt_str, expect_profile_obj_and_id,
    expect_strict_str,
};

use super::storage::{bump_revision_tx, evaluate_registry_lifecycle_conn};
use super::verify::{is_loopback_canonical_origin, validate_protocol_origin_policy};
use super::{
    PROVIDER_SECRET_PREFIX, ProviderRegistryError, generate_random_hex,
    provider_api_key_secret_name, provider_binding_scope_secret_name, serialize_enum_str,
    validate_api_key,
};

/// Rank 1 对 `settings.json` 语音旧配置段的只读投影（附跨 crate 与真实 `moss-voice` 结构的一致性单测）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LegacyVoiceProjection {
    pub llm_profiles: Vec<LegacyProfileEntry>,
    pub llm_active: Option<String>,
    pub asr_profiles: Vec<LegacyProfileEntry>,
    pub asr_active: Option<String>,
    pub tts_profiles: Vec<LegacyProfileEntry>,
    pub tts_active: Option<String>,
    pub vision_profiles: Vec<LegacyVisionProfileEntry>,
    pub vision_active: Option<String>,
    pub jev_profiles: Vec<LegacyJevProfileEntry>,
    pub jev_active: Option<String>,
    pub draw_ai: Option<LegacyDrawAiEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LegacyProfileEntry {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub url: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LegacyVisionProfileEntry {
    pub id: String,
    pub name: String,
    pub url: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LegacyJevProfileEntry {
    pub id: String,
    pub name: String,
    pub url: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LegacyDrawAiEntry {
    pub enabled: bool,
    pub provider: String,
    pub base_url: String,
    pub image_model: String,
    pub edit_model: String,
    pub svg_model: String,
}

const LEGACY_STRICT_STR_REASON: &str = "已损坏，已终止导入以防错误绑定默认源站";

fn legacy_corrupt_err(detail: String) -> ProviderRegistryError {
    ProviderRegistryError::CorruptedOrInconsistent(format!("旧配置 {detail}"))
}

fn expect_opt_bool(
    obj: &Map<String, Value>,
    key: &str,
    ctx: &str,
) -> Result<Option<bool>, ProviderRegistryError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(legacy_corrupt_err(format!(
            "{ctx}.{key} 字段类型损坏（期望布尔值）"
        ))),
    }
}

fn expect_opt_f32(
    obj: &Map<String, Value>,
    key: &str,
    ctx: &str,
) -> Result<Option<f32>, ProviderRegistryError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(v) if v.is_finite() => Ok(Some(v as f32)),
            _ => Err(legacy_corrupt_err(format!("{ctx}.{key} 数值越界"))),
        },
        Some(_) => Err(legacy_corrupt_err(format!(
            "{ctx}.{key} 字段类型损坏（期望数字）"
        ))),
    }
}

fn parse_voice_section_profiles_checked(
    models_obj: &Map<String, Value>,
    profiles_key: &str,
    active_key: &str,
    single_key: &str,
) -> Result<(Vec<LegacyProfileEntry>, Option<String>), ProviderRegistryError> {
    let mut profiles = Vec::new();
    let mut seen = HashSet::new();
    let section_ctx = "settings.voice.builtin_models";
    if let Some(items) =
        expect_opt_array(models_obj, profiles_key, section_ctx, legacy_corrupt_err)?
    {
        for (idx, item) in items.iter().enumerate() {
            let ctx = format!("{section_ctx}.{profiles_key}[{idx}]");
            let (obj, id) = expect_profile_obj_and_id(item, &ctx, legacy_corrupt_err)?;
            if !seen.insert(id.to_owned()) || profiles.len() >= 16 {
                continue;
            }
            let name = expect_opt_str(obj, "name", &ctx, legacy_corrupt_err)?
                .unwrap_or("")
                .to_owned();
            let provider_obj = match obj.get("provider") {
                None | Some(Value::Null) => obj,
                Some(Value::Object(p)) => p,
                Some(_) => {
                    return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                        "旧配置 {ctx}.provider 字段类型损坏"
                    )));
                }
            };
            let kind = expect_strict_str(
                provider_obj,
                "kind",
                &ctx,
                LEGACY_STRICT_STR_REASON,
                legacy_corrupt_err,
            )?
            .filter(|s| !s.is_empty())
            .unwrap_or("openai")
            .to_owned();
            let url = expect_strict_str(
                provider_obj,
                "url",
                &ctx,
                LEGACY_STRICT_STR_REASON,
                legacy_corrupt_err,
            )?
            .unwrap_or("")
            .to_owned();
            let model = expect_opt_str(provider_obj, "model", &ctx, legacy_corrupt_err)?
                .unwrap_or("")
                .to_owned();
            let voice = expect_opt_str(provider_obj, "voice", &ctx, legacy_corrupt_err)?
                .unwrap_or("")
                .to_owned();
            let prompt_text =
                expect_opt_str(provider_obj, "prompt_text", &ctx, legacy_corrupt_err)?
                    .unwrap_or("")
                    .to_owned();
            let speed = expect_opt_f32(provider_obj, "speed", &ctx)?;
            profiles.push(LegacyProfileEntry {
                id: id.to_owned(),
                name,
                kind,
                url,
                model,
                voice,
                prompt_text,
                speed,
            });
        }
    }
    let active_raw = expect_opt_str(models_obj, active_key, section_ctx, legacy_corrupt_err)?;
    if profiles.is_empty()
        && let Some(single) =
            expect_opt_object(models_obj, single_key, section_ctx, legacy_corrupt_err)?
    {
        let ctx = format!("{section_ctx}.{single_key}");
        let kind = expect_strict_str(
            single,
            "kind",
            &ctx,
            LEGACY_STRICT_STR_REASON,
            legacy_corrupt_err,
        )?
        .filter(|s| !s.is_empty())
        .unwrap_or("openai")
        .to_owned();
        let url = expect_strict_str(
            single,
            "url",
            &ctx,
            LEGACY_STRICT_STR_REASON,
            legacy_corrupt_err,
        )?
        .unwrap_or("")
        .to_owned();
        let model = expect_opt_str(single, "model", &ctx, legacy_corrupt_err)?
            .unwrap_or("")
            .to_owned();
        let voice = expect_opt_str(single, "voice", &ctx, legacy_corrupt_err)?
            .unwrap_or("")
            .to_owned();
        let prompt_text = expect_opt_str(single, "prompt_text", &ctx, legacy_corrupt_err)?
            .unwrap_or("")
            .to_owned();
        let speed = expect_opt_f32(single, "speed", &ctx)?;
        profiles.push(LegacyProfileEntry {
            id: "default".to_owned(),
            name: String::new(),
            kind,
            url,
            model,
            voice,
            prompt_text,
            speed,
        });
        return Ok((profiles, Some("default".to_owned())));
    }
    let active = if let Some(aid) = active_raw.filter(|s| !s.is_empty()) {
        if !profiles.iter().any(|p| p.id == aid) {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                "旧配置 {section_ctx}.{active_key} 指向不存在的条目（{aid}）"
            )));
        }
        Some(aid.to_owned())
    } else {
        profiles.first().map(|p| p.id.clone())
    };
    Ok((profiles, active))
}

impl LegacyVoiceProjection {
    /// 严格从 `settings.json` 顶层对象提取旧配置投影（显式跳过 `voice.builtin_colab`）；
    /// 任何地址、协议或激活项字段类型损坏时立即 fail-closed，绝不静默回退到官方默认源站（B3）。
    pub fn from_settings_root_checked(
        root: &Map<String, Value>,
    ) -> Result<Self, ProviderRegistryError> {
        let mut proj = Self::default();

        if let Some(voice) = expect_opt_object(root, "voice", "settings", legacy_corrupt_err)? {
            if let Some(models) = expect_opt_object(
                voice,
                "builtin_models",
                "settings.voice",
                legacy_corrupt_err,
            )? {
                let (lp, la) = parse_voice_section_profiles_checked(
                    models,
                    "llm_profiles",
                    "llm_active",
                    "llm",
                )?;
                proj.llm_profiles = lp;
                proj.llm_active = la;
                let (ap, aa) = parse_voice_section_profiles_checked(
                    models,
                    "asr_profiles",
                    "asr_active",
                    "asr",
                )?;
                proj.asr_profiles = ap;
                proj.asr_active = aa;
                let (tp, ta) = parse_voice_section_profiles_checked(
                    models,
                    "tts_profiles",
                    "tts_active",
                    "tts",
                )?;
                proj.tts_profiles = tp;
                proj.tts_active = ta;
            }

            if let Some(vision) = expect_opt_object(
                voice,
                "builtin_vision",
                "settings.voice",
                legacy_corrupt_err,
            )? {
                let vctx = "settings.voice.builtin_vision";
                let mut seen = HashSet::new();
                if let Some(items) = expect_opt_array(vision, "profiles", vctx, legacy_corrupt_err)?
                {
                    for (idx, item) in items.iter().enumerate() {
                        let ctx = format!("{vctx}.profiles[{idx}]");
                        let (obj, id) = expect_profile_obj_and_id(item, &ctx, legacy_corrupt_err)?;
                        if !seen.insert(id.to_owned()) || proj.vision_profiles.len() >= 16 {
                            continue;
                        }
                        proj.vision_profiles.push(LegacyVisionProfileEntry {
                            id: id.to_owned(),
                            name: expect_opt_str(obj, "name", &ctx, legacy_corrupt_err)?
                                .unwrap_or("")
                                .to_owned(),
                            url: expect_strict_str(
                                obj,
                                "url",
                                &ctx,
                                LEGACY_STRICT_STR_REASON,
                                legacy_corrupt_err,
                            )?
                            .unwrap_or("")
                            .to_owned(),
                            model: expect_opt_str(obj, "model", &ctx, legacy_corrupt_err)?
                                .unwrap_or("")
                                .to_owned(),
                        });
                    }
                }
                let active_raw =
                    expect_opt_str(vision, "active_profile", vctx, legacy_corrupt_err)?;
                if proj.vision_profiles.is_empty() {
                    let url = expect_strict_str(
                        vision,
                        "url",
                        vctx,
                        LEGACY_STRICT_STR_REASON,
                        legacy_corrupt_err,
                    )?
                    .unwrap_or("");
                    let model =
                        expect_opt_str(vision, "model", vctx, legacy_corrupt_err)?.unwrap_or("");
                    if !url.is_empty() || !model.is_empty() {
                        proj.vision_profiles.push(LegacyVisionProfileEntry {
                            id: "default".to_owned(),
                            name: String::new(),
                            url: url.to_owned(),
                            model: model.to_owned(),
                        });
                        proj.vision_active = Some("default".to_owned());
                    }
                } else {
                    proj.vision_active = if let Some(aid) = active_raw.filter(|s| !s.is_empty()) {
                        if !proj.vision_profiles.iter().any(|p| p.id == aid) {
                            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                                "旧配置 {vctx}.active_profile 指向不存在的条目（{aid}）"
                            )));
                        }
                        Some(aid.to_owned())
                    } else {
                        proj.vision_profiles.first().map(|p| p.id.clone())
                    };
                }
            }

            if let Some(jev) =
                expect_opt_object(voice, "builtin_jev", "settings.voice", legacy_corrupt_err)?
            {
                let jctx = "settings.voice.builtin_jev";
                let mut seen = HashSet::new();
                if let Some(items) = expect_opt_array(jev, "profiles", jctx, legacy_corrupt_err)? {
                    for (idx, item) in items.iter().enumerate() {
                        let ctx = format!("{jctx}.profiles[{idx}]");
                        let (obj, id) = expect_profile_obj_and_id(item, &ctx, legacy_corrupt_err)?;
                        if !seen.insert(id.to_owned()) || proj.jev_profiles.len() >= 16 {
                            continue;
                        }
                        let raw_url = expect_strict_str(
                            obj,
                            "url",
                            &ctx,
                            LEGACY_STRICT_STR_REASON,
                            legacy_corrupt_err,
                        )?
                        .unwrap_or("");
                        let url = if raw_url.is_empty() {
                            crate::jev_feedback::DEFAULT_JEV_ENDPOINT.to_owned()
                        } else {
                            raw_url.to_owned()
                        };
                        proj.jev_profiles.push(LegacyJevProfileEntry {
                            id: id.to_owned(),
                            name: expect_opt_str(obj, "name", &ctx, legacy_corrupt_err)?
                                .unwrap_or("")
                                .to_owned(),
                            url,
                            model: expect_opt_str(obj, "model", &ctx, legacy_corrupt_err)?
                                .unwrap_or("")
                                .to_owned(),
                        });
                    }
                }
                let active_raw = expect_opt_str(jev, "active_profile", jctx, legacy_corrupt_err)?;
                proj.jev_active = if let Some(aid) = active_raw.filter(|s| !s.is_empty()) {
                    if !proj.jev_profiles.iter().any(|p| p.id == aid) {
                        return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                            "旧配置 {jctx}.active_profile 指向不存在的条目（{aid}）"
                        )));
                    }
                    Some(aid.to_owned())
                } else {
                    proj.jev_profiles.first().map(|p| p.id.clone())
                };
            }
        }

        if let Some(draw_ai) = expect_opt_object(root, "draw_ai", "settings", legacy_corrupt_err)? {
            let dctx = "settings.draw_ai";
            let enabled = expect_opt_bool(draw_ai, "enabled", dctx)?.unwrap_or(false);
            let provider = match expect_strict_str(
                draw_ai,
                "provider",
                dctx,
                LEGACY_STRICT_STR_REASON,
                legacy_corrupt_err,
            )? {
                None | Some("") => "openrouter".to_owned(),
                Some(p @ ("openrouter" | "openai_compat" | "dashscope")) => p.to_owned(),
                Some(other) => {
                    return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                        "旧配置 {dctx}.provider 值非法（{other}），已拒绝导入"
                    )));
                }
            };
            let default_url = match provider.as_str() {
                "openai_compat" => "https://api.openai.com/v1",
                "dashscope" => "https://dashscope.aliyuncs.com",
                _ => "https://openrouter.ai/api/v1",
            };
            let base_url = expect_strict_str(
                draw_ai,
                "base_url",
                dctx,
                LEGACY_STRICT_STR_REASON,
                legacy_corrupt_err,
            )?
            .filter(|s| !s.is_empty())
            .unwrap_or(default_url)
            .to_owned();
            proj.draw_ai = Some(LegacyDrawAiEntry {
                enabled,
                provider,
                base_url,
                image_model: expect_opt_str(draw_ai, "image_model", dctx, legacy_corrupt_err)?
                    .unwrap_or("")
                    .to_owned(),
                edit_model: expect_opt_str(draw_ai, "edit_model", dctx, legacy_corrupt_err)?
                    .unwrap_or("")
                    .to_owned(),
                svg_model: expect_opt_str(draw_ai, "svg_model", dctx, legacy_corrupt_err)?
                    .unwrap_or("")
                    .to_owned(),
            });
        }

        Ok(proj)
    }

    /// 从 `settings.json` 顶层对象提取只读旧配置投影（显式跳过 `voice.builtin_colab`）。
    pub fn from_settings_root(root: &Map<String, Value>) -> Self {
        Self::from_settings_root_checked(root).unwrap_or_default()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ScannedLegacyItem {
    pub(crate) source_tag: String,
    pub(crate) suggested_name: String,
    pub(crate) protocol: ProviderProtocolFamily,
    pub(crate) gateway_preset: Option<LocalGatewayPreset>,
    pub(crate) base_url: String,
    pub(crate) binding_scope: CredentialBindingScope,
    pub(crate) key_requirement: KeyRequirement,
    pub(crate) key_owner_class: &'static str,
    pub(crate) api_key: Option<String>,
    pub(crate) api_key_sha256: Option<String>,
    pub(crate) models: Vec<String>,
}

fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

fn infer_protocol_for_voice_entry(
    section: &str,
    kind: &str,
    url: &str,
) -> Option<(ProviderProtocolFamily, Option<LocalGatewayPreset>)> {
    if kind.starts_with("local_") || kind == "local" || kind == "colab" {
        return None;
    }
    match kind {
        "doubao" => {
            return matches!(section, "asr" | "tts")
                .then_some((ProviderProtocolFamily::DoubaoWs, None));
        }
        "edge" => {
            return (section == "tts").then_some((ProviderProtocolFamily::EdgeTts, None));
        }
        "gpt_sovits" => {
            return (section == "tts").then_some((ProviderProtocolFamily::GptSovits, None));
        }
        "dashscope" => {
            if url.trim().is_empty() {
                return None;
            }
            return Some((ProviderProtocolFamily::DashScope, None));
        }
        _ => {}
    }
    if url.trim().is_empty() {
        return None;
    }
    let cleaned = moss_ai_protocol::url::base_service_url(url);
    if is_openrouter_https_url(&cleaned) {
        return Some((ProviderProtocolFamily::OpenRouter, None));
    }
    if is_typesafe_https_url(&cleaned) {
        return Some((ProviderProtocolFamily::TypeSafe, None));
    }
    if let Ok(scope) = compute_binding_scope(ProviderProtocolFamily::LocalGateway, &cleaned)
        && is_loopback_canonical_origin(&scope.canonical_origin)
    {
        let preset = if scope.canonical_origin.ends_with(":11434") {
            LocalGatewayPreset::Ollama
        } else if scope.canonical_origin.ends_with(":3425") {
            LocalGatewayPreset::Magpie
        } else if scope.canonical_origin.ends_with(":3000") {
            LocalGatewayPreset::OneApi
        } else {
            LocalGatewayPreset::CustomLoopback
        };
        return Some((ProviderProtocolFamily::LocalGateway, Some(preset)));
    }
    // 阿里百炼兼容域名归类为 DashScope（单供应商同时复用文本、生图、语音）
    if let Ok(scope) = compute_binding_scope(ProviderProtocolFamily::DashScope, &cleaned)
        && let Some((_, host_port)) = scope.canonical_origin.split_once("://")
        && let Some(host) = host_port.rsplit_once(':').map(|(h, _)| h)
        && is_alibaba_compat_host(host)
    {
        return Some((ProviderProtocolFamily::DashScope, None));
    }
    Some((ProviderProtocolFamily::OpenAiCompat, None))
}

fn normalize_voice_entry_base_url(
    section: &str,
    protocol: ProviderProtocolFamily,
    raw_url: &str,
) -> String {
    match protocol {
        ProviderProtocolFamily::DoubaoWs => {
            let cleaned = moss_ai_protocol::url::clean_scheme_and_whitespace(raw_url);
            if cleaned.is_empty() {
                if section == "tts" {
                    "wss://openspeech.bytedance.com/api/v3/tts/bidirection".to_owned()
                } else {
                    ProviderProtocolFamily::DoubaoWs
                        .default_base_url()
                        .to_owned()
                }
            } else {
                cleaned
            }
        }
        ProviderProtocolFamily::EdgeTts => {
            let cleaned = moss_ai_protocol::url::clean_scheme_and_whitespace(raw_url);
            if cleaned.is_empty() {
                ProviderProtocolFamily::EdgeTts
                    .default_base_url()
                    .to_owned()
            } else {
                cleaned
            }
        }
        ProviderProtocolFamily::GptSovits => {
            let cleaned = moss_ai_protocol::url::clean_scheme_and_whitespace(raw_url);
            if cleaned.is_empty() {
                ProviderProtocolFamily::GptSovits
                    .default_base_url()
                    .to_owned()
            } else {
                cleaned
                    .strip_suffix("/tts")
                    .unwrap_or(&cleaned)
                    .trim_end_matches('/')
                    .to_owned()
            }
        }
        _ => moss_ai_protocol::url::base_service_url(raw_url),
    }
}

pub(crate) fn effective_voice_entry_model<'a>(
    section: &str,
    protocol: ProviderProtocolFamily,
    raw_model: &'a str,
) -> &'a str {
    let trimmed = raw_model.trim();
    if !trimmed.is_empty() {
        return trimmed;
    }
    match (section, protocol) {
        ("asr", ProviderProtocolFamily::DoubaoWs) => "volc.bigasr.sauc.duration",
        ("tts", ProviderProtocolFamily::DoubaoWs) => "seed-tts-2.0",
        ("tts", ProviderProtocolFamily::EdgeTts) => "edge-tts",
        ("tts", ProviderProtocolFamily::GptSovits) => "gpt-sovits",
        _ => "",
    }
}

fn get_secret_non_empty_conn(
    conn: &rusqlite::Connection,
    name: &str,
) -> Result<Option<String>, ProviderRegistryError> {
    Ok(conn
        .query_row(
            "SELECT value FROM app_secrets WHERE name = ?1",
            [name],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty()))
}

/// 严格按 `moss-voice-host/src/builtin/settings.rs:55-101` 读取旧密钥：
/// 仅当 `active_id == Some(profile_id)` 时才允许回退读取 `.main` 密钥。
fn read_voice_profile_secret(
    conn: &rusqlite::Connection,
    section: &str,
    profile_id: &str,
    active_id: Option<&str>,
) -> Result<(Option<String>, &'static str), ProviderRegistryError> {
    let profile_key = format!("voice.{section}.profile.{profile_id}");
    if let Some(val) = get_secret_non_empty_conn(conn, &profile_key)? {
        return Ok((Some(val), "legacy_voice_profile"));
    }
    if active_id == Some(profile_id)
        && let Some(val) = get_secret_non_empty_conn(conn, &format!("voice.{section}.main"))?
    {
        return Ok((Some(val), "legacy_voice_main"));
    }
    Ok((None, "none"))
}

fn read_vision_profile_secret(
    conn: &rusqlite::Connection,
    profile_id: &str,
    active_id: Option<&str>,
) -> Result<(Option<String>, &'static str), ProviderRegistryError> {
    let profile_key = format!("voice.vision.profile.{profile_id}");
    if let Some(val) = get_secret_non_empty_conn(conn, &profile_key)? {
        return Ok((Some(val), "legacy_vision"));
    }
    if active_id == Some(profile_id)
        && let Some(val) = get_secret_non_empty_conn(conn, "voice.vision.main")?
    {
        return Ok((Some(val), "legacy_vision"));
    }
    Ok((None, "none"))
}

fn read_jev_profile_secret(
    conn: &rusqlite::Connection,
    profile_id: &str,
    url: &str,
    active_id: Option<&str>,
) -> Result<(Option<String>, &'static str), ProviderRegistryError> {
    let profile_key = format!("voice.jev.profile.{profile_id}");
    if let Some(val) = get_secret_non_empty_conn(conn, &profile_key)? {
        return Ok((Some(val), "legacy_voice_profile"));
    }
    if active_id == Some(profile_id)
        && is_openrouter_https_url(url)
        && let Some(val) = get_secret_non_empty_conn(conn, "jev_api_key")?
    {
        return Ok((Some(val), "legacy_jev"));
    }
    Ok((None, "none"))
}

fn display_name_for_candidate(
    preferred_name: &str,
    protocol: ProviderProtocolFamily,
    scope: &CredentialBindingScope,
    fallback_tag: &str,
) -> String {
    let trimmed = preferred_name.trim();
    if !trimmed.is_empty()
        && trimmed.chars().count() <= 40
        && !trimmed.chars().any(char::is_control)
    {
        return trimmed.to_owned();
    }
    let label = match protocol {
        ProviderProtocolFamily::OpenRouter => "OpenRouter",
        ProviderProtocolFamily::TypeSafe => "TypeSafe",
        ProviderProtocolFamily::DashScope => "阿里云百炼",
        ProviderProtocolFamily::GeminiNative => "Google Gemini",
        ProviderProtocolFamily::LocalGateway => "本机网关",
        ProviderProtocolFamily::OpenAiCompat => "OpenAI 兼容",
        ProviderProtocolFamily::DoubaoWs => "豆包流式",
        ProviderProtocolFamily::EdgeTts => "微软 Edge 朗读",
        ProviderProtocolFamily::GptSovits => "自建声音克隆",
        ProviderProtocolFamily::Deepgram => "Deepgram",
        ProviderProtocolFamily::FishAudio => "Fish Audio",
        ProviderProtocolFamily::ElevenLabs => "ElevenLabs",
        ProviderProtocolFamily::AssemblyAi => "AssemblyAI",
    };
    let host = scope
        .canonical_origin
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(fallback_tag);
    let combined = format!("{label} ({host})");
    combined
        .chars()
        .take(40)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// 将旧 Jev 配置中保存的完整决策操作端点（`/api/alpha/decisions`、`/v1/systemone`、`/decisions`、`/systemone`）
/// 转换为对应协议族的真实基础地址，避免单遍归一化下保存期与运行时绑定范围不一致（B1）。
fn normalize_legacy_jev_base_url(protocol: ProviderProtocolFamily, raw_url: &str) -> String {
    let base = moss_ai_protocol::url::base_service_url(raw_url);
    let trimmed = base.trim().trim_end_matches('/');
    match protocol {
        ProviderProtocolFamily::OpenRouter => {
            if let Some(prefix) = trimmed.strip_suffix("/api/alpha/decisions") {
                format!("{}/api/v1", prefix.trim_end_matches('/'))
            } else if let Some(prefix) = trimmed.strip_suffix("/decisions") {
                let p = prefix.trim_end_matches('/');
                if p.ends_with("/api/v1") {
                    p.to_owned()
                } else {
                    format!("{p}/api/v1")
                }
            } else {
                trimmed.to_owned()
            }
        }
        ProviderProtocolFamily::TypeSafe => {
            if let Some(prefix) = trimmed.strip_suffix("/v1/systemone") {
                format!("{}/v1", prefix.trim_end_matches('/'))
            } else if let Some(prefix) = trimmed.strip_suffix("/systemone") {
                let p = prefix.trim_end_matches('/');
                if p.ends_with("/v1") {
                    p.to_owned()
                } else {
                    format!("{p}/v1")
                }
            } else if trimmed.ends_with("/v1") {
                trimmed.to_owned()
            } else {
                format!("{trimmed}/v1")
            }
        }
        ProviderProtocolFamily::LocalGateway | ProviderProtocolFamily::OpenAiCompat => {
            if let Some(prefix) = trimmed
                .strip_suffix("/systemone")
                .or_else(|| trimmed.strip_suffix("/decisions"))
            {
                prefix.trim_end_matches('/').to_owned()
            } else {
                trimmed.to_owned()
            }
        }
        _ => trimmed.to_owned(),
    }
}

pub(crate) fn scan_legacy_items(
    conn: &rusqlite::Connection,
    root: &Map<String, Value>,
) -> Result<(LegacyVoiceProjection, Vec<ScannedLegacyItem>), ProviderRegistryError> {
    let proj = LegacyVoiceProjection::from_settings_root_checked(root)?;
    let mut items = Vec::new();

    // 1. draw_ai
    if let Some(ref draw) = proj.draw_ai {
        let key = get_secret_non_empty_conn(conn, "draw_ai_api_key")?;
        let protocol = match draw.provider.as_str() {
            "openrouter" => ProviderProtocolFamily::OpenRouter,
            "dashscope" => ProviderProtocolFamily::DashScope,
            _ => {
                if let Ok(scope) =
                    compute_binding_scope(ProviderProtocolFamily::LocalGateway, &draw.base_url)
                    && is_loopback_canonical_origin(&scope.canonical_origin)
                {
                    ProviderProtocolFamily::LocalGateway
                } else {
                    ProviderProtocolFamily::OpenAiCompat
                }
            }
        };
        let scope = compute_binding_scope(protocol, &draw.base_url).map_err(|e| {
            ProviderRegistryError::CorruptedOrInconsistent(format!(
                "旧配置 draw_ai.base_url 无效，已终止导入：{e}"
            ))
        })?;
        let mut models = Vec::new();
        for m in [
            draw.image_model.clone(),
            draw.edit_model.clone(),
            draw.svg_model.clone(),
        ] {
            if !m.is_empty() && validate_model_id(&m).is_ok() && !models.contains(&m) {
                models.push(m);
            }
        }
        if key.is_some() || !models.is_empty() {
            let is_local = protocol == ProviderProtocolFamily::LocalGateway;
            let key_hash = key.as_deref().map(sha256_hex);
            items.push(ScannedLegacyItem {
                source_tag: "draw_ai".into(),
                suggested_name: display_name_for_candidate("", protocol, &scope, "draw_ai"),
                protocol,
                gateway_preset: is_local.then_some(LocalGatewayPreset::CustomLoopback),
                base_url: draw.base_url.trim().trim_end_matches('/').to_owned(),
                binding_scope: scope,
                key_requirement: if is_local {
                    KeyRequirement::Optional
                } else {
                    KeyRequirement::Required
                },
                key_owner_class: if key.is_some() {
                    "legacy_draw_ai"
                } else {
                    "none"
                },
                api_key: key,
                api_key_sha256: key_hash,
                models,
            });
        }
    }

    // 2. voice.builtin_models (llm / asr / tts，含 doubao / edge / gpt_sovits)
    for (section, profiles, active) in [
        ("llm", &proj.llm_profiles, proj.llm_active.as_deref()),
        ("asr", &proj.asr_profiles, proj.asr_active.as_deref()),
        ("tts", &proj.tts_profiles, proj.tts_active.as_deref()),
    ] {
        for p in profiles {
            let Some((protocol, gateway_preset)) =
                infer_protocol_for_voice_entry(section, &p.kind, &p.url)
            else {
                continue;
            };
            let normalized_base = normalize_voice_entry_base_url(section, protocol, &p.url);
            if normalized_base.is_empty() {
                continue;
            }
            let Ok(scope) = compute_binding_scope(protocol, &normalized_base) else {
                continue;
            };
            if validate_protocol_origin_policy(protocol, &scope, &normalized_base).is_err() {
                continue;
            }
            // Edge TTS 为免密协议，绝不借用可能残留于 voice.tts.main 的其他服务商旧密钥
            let (key, owner_class) = if protocol == ProviderProtocolFamily::EdgeTts {
                (None, "none")
            } else {
                read_voice_profile_secret(conn, section, &p.id, active)?
            };
            let effective_model = effective_voice_entry_model(section, protocol, &p.model);
            let mut models = Vec::new();
            if !effective_model.is_empty() && validate_model_id(effective_model).is_ok() {
                models.push(effective_model.to_owned());
            }
            let key_requirement = if protocol.allows_optional_key() {
                KeyRequirement::Optional
            } else {
                KeyRequirement::Required
            };
            let key_hash = key.as_deref().map(sha256_hex);
            items.push(ScannedLegacyItem {
                source_tag: format!("voice.{section}.{}", p.id),
                suggested_name: display_name_for_candidate(&p.name, protocol, &scope, section),
                protocol,
                gateway_preset,
                base_url: normalized_base,
                binding_scope: scope,
                key_requirement,
                key_owner_class: owner_class,
                api_key: key,
                api_key_sha256: key_hash,
                models,
            });
        }
    }

    // 3. voice.builtin_vision
    for p in &proj.vision_profiles {
        if p.url.trim().is_empty() {
            continue;
        }
        let Some((protocol, gateway_preset)) =
            infer_protocol_for_voice_entry("vision", "openai", &p.url)
        else {
            continue;
        };
        let normalized_base = normalize_legacy_jev_base_url(protocol, &p.url);
        let Ok(scope) = compute_binding_scope(protocol, &normalized_base) else {
            continue;
        };
        if validate_protocol_origin_policy(protocol, &scope, &normalized_base).is_err() {
            continue;
        }
        let (key, owner_class) =
            read_vision_profile_secret(conn, &p.id, proj.vision_active.as_deref())?;
        let mut models = Vec::new();
        if !p.model.is_empty() && validate_model_id(&p.model).is_ok() {
            models.push(p.model.clone());
        }
        let key_hash = key.as_deref().map(sha256_hex);
        items.push(ScannedLegacyItem {
            source_tag: format!("voice.vision.{}", p.id),
            suggested_name: display_name_for_candidate(&p.name, protocol, &scope, "vision"),
            protocol,
            gateway_preset,
            base_url: normalized_base,
            binding_scope: scope,
            key_requirement: if protocol == ProviderProtocolFamily::LocalGateway {
                KeyRequirement::Optional
            } else {
                KeyRequirement::Required
            },
            key_owner_class: owner_class,
            api_key: key,
            api_key_sha256: key_hash,
            models,
        });
    }

    // 4. voice.builtin_jev + 独立 jev_api_key（单一不变量：旧全局 jev_api_key 永远只归属 OpenRouter，
    //    TypeSafe 条目只读各自的 voice.jev.profile.<id>）
    let mut saw_openrouter_jev_with_legacy_key = false;
    for p in &proj.jev_profiles {
        if p.url.trim().is_empty() {
            continue;
        }
        let Some((protocol, gateway_preset)) =
            infer_protocol_for_voice_entry("jev", "openai", &p.url)
        else {
            continue;
        };
        let normalized_base = normalize_legacy_jev_base_url(protocol, &p.url);
        let Ok(scope) = compute_binding_scope(protocol, &normalized_base) else {
            continue;
        };
        if validate_protocol_origin_policy(protocol, &scope, &normalized_base).is_err() {
            continue;
        }
        let (key, owner_class) =
            read_jev_profile_secret(conn, &p.id, &p.url, proj.jev_active.as_deref())?;
        if owner_class == "legacy_jev" {
            saw_openrouter_jev_with_legacy_key = true;
        }
        let mut models = Vec::new();
        if !p.model.is_empty() && validate_model_id(&p.model).is_ok() {
            models.push(p.model.clone());
        }
        let key_hash = key.as_deref().map(sha256_hex);
        items.push(ScannedLegacyItem {
            source_tag: format!("voice.jev.{}", p.id),
            suggested_name: display_name_for_candidate(&p.name, protocol, &scope, "jev"),
            protocol,
            gateway_preset,
            base_url: normalized_base,
            binding_scope: scope,
            key_requirement: if protocol == ProviderProtocolFamily::LocalGateway {
                KeyRequirement::Optional
            } else {
                KeyRequirement::Required
            },
            key_owner_class: owner_class,
            api_key: key,
            api_key_sha256: key_hash,
            models,
        });
    }

    if !saw_openrouter_jev_with_legacy_key
        && let Some(jev_key) = get_secret_non_empty_conn(conn, "jev_api_key")?
        && let Ok(scope) = compute_binding_scope(
            ProviderProtocolFamily::OpenRouter,
            "https://openrouter.ai/api/v1",
        )
    {
        let key_hash = Some(sha256_hex(&jev_key));
        items.push(ScannedLegacyItem {
            source_tag: "jev_api_key".into(),
            suggested_name: "OpenRouter (加工反馈)".into(),
            protocol: ProviderProtocolFamily::OpenRouter,
            gateway_preset: None,
            base_url: "https://openrouter.ai/api/v1".into(),
            binding_scope: scope,
            key_requirement: KeyRequirement::Required,
            key_owner_class: "legacy_jev",
            api_key: Some(jev_key),
            api_key_sha256: key_hash,
            models: vec![crate::jev_feedback::DEFAULT_JEV_MODEL.to_owned()],
        });
    }

    Ok((proj, items))
}

#[derive(Debug, Clone)]
pub(crate) struct CandidateBlueprint {
    pub(crate) suggested_name: String,
    pub(crate) protocol: ProviderProtocolFamily,
    pub(crate) gateway_preset: Option<LocalGatewayPreset>,
    pub(crate) base_url: String,
    pub(crate) binding_scope: CredentialBindingScope,
    pub(crate) key_requirement: KeyRequirement,
    pub(crate) api_key: Option<String>,
    pub(crate) sources: Vec<String>,
    pub(crate) models: Vec<String>,
}

pub(crate) fn cluster_and_fingerprint(
    proj: &LegacyVoiceProjection,
    items: Vec<ScannedLegacyItem>,
) -> (String, Vec<CandidateBlueprint>) {
    // 1. 快照指纹完整覆盖旧配置投影（含各段激活项与原始顺序）以及有序扫描项的候选配置与密钥摘要。
    let ordered_items: Vec<Value> = items
        .iter()
        .map(|it| {
            serde_json::json!({
                "source_tag": &it.source_tag,
                "suggested_name": &it.suggested_name,
                "protocol": it.protocol,
                "gateway_preset": it.gateway_preset,
                "base_url": &it.base_url,
                "binding_scope": &it.binding_scope,
                "key_requirement": it.key_requirement,
                "key_owner_class": it.key_owner_class,
                "api_key_sha256": it.api_key_sha256.as_deref(),
                "models": &it.models,
            })
        })
        .collect();
    let canonical_snapshot = serde_json::json!({
        "projection": proj,
        "scanned_items": ordered_items,
    })
    .to_string();
    let snapshot_fingerprint = sha256_hex(&canonical_snapshot);

    // 2. 按 (protocol, binding_scope, key_owner_class, sha256(trimmed_api_key)) 聚类；
    //    空密钥或未知归属条目绝不自动合并，各自独立保留。
    let mut grouped: BTreeMap<String, CandidateBlueprint> = BTreeMap::new();
    let mut unmerged_seq = 0usize;
    for item in items {
        let cluster_key = match (&item.api_key_sha256, item.key_owner_class) {
            (Some(hash), owner) if owner != "none" => format!(
                "{}|{}|{}|{}|{hash}",
                item.protocol.as_str(),
                item.binding_scope.canonical_origin,
                item.binding_scope.approved_service_path_prefix,
                owner
            ),
            _ => {
                unmerged_seq += 1;
                format!("unmerged|{unmerged_seq}|{}", item.source_tag)
            }
        };
        let entry = grouped
            .entry(cluster_key)
            .or_insert_with(|| CandidateBlueprint {
                suggested_name: item.suggested_name.clone(),
                protocol: item.protocol,
                gateway_preset: item.gateway_preset,
                base_url: item.base_url.clone(),
                binding_scope: item.binding_scope.clone(),
                key_requirement: item.key_requirement,
                api_key: item.api_key.clone(),
                sources: Vec::new(),
                models: Vec::new(),
            });
        if !entry.sources.contains(&item.source_tag) {
            entry.sources.push(item.source_tag);
        }
        for m in item.models {
            if !entry.models.contains(&m) {
                entry.models.push(m);
            }
        }
    }

    let candidates: Vec<CandidateBlueprint> = grouped.into_values().collect();
    (snapshot_fingerprint, candidates)
}

/// 在既有 SQLite 写事务内从单个聚类候选插入供应商记录及其绑定范围密钥指纹（供启动自动迁移使用）。
pub(crate) fn insert_candidate_provider_tx(
    tx: &Transaction<'_>,
    cand: &CandidateBlueprint,
    now_ms: u64,
) -> Result<String, ProviderRegistryError> {
    let id = format!("prov_{}", generate_random_hex(8)?);
    let auth_scheme = cand.protocol.auth_header_scheme();
    let cleaned_key = if cand.protocol == ProviderProtocolFamily::EdgeTts {
        None
    } else {
        match cand.api_key.as_deref() {
            Some(k) if !k.trim().is_empty() => Some(validate_api_key(k)?),
            _ => None,
        }
    };
    let key_revision = u64::from(cleaned_key.is_some());
    let scope_json = serde_json::to_string(&cand.binding_scope)
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("绑定范围序列化失败".into()))?;
    let models: Vec<ProviderModelEntry> = cand
        .models
        .iter()
        .map(|mid| {
            let inferred = moss_ai_protocol::capability::infer_from_model_id(mid);
            ProviderModelEntry {
                id: mid.clone(),
                display_name: None,
                source: ProviderModelSource::Manual,
                detected_capabilities: inferred.capabilities,
                supported_endpoints: inferred.endpoints,
                provenance: if inferred.provenance == CapabilityProvenance::Unknown {
                    CapabilityProvenance::Unknown
                } else {
                    inferred.provenance
                },
                capability_overrides: None,
            }
        })
        .collect();
    let models_json = serde_json::to_string(&models)
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("模型目录序列化失败".into()))?;

    let (vendor_id, region_id) = moss_ai_protocol::catalog::infer_vendor_and_region(
        cand.protocol,
        cand.gateway_preset,
        &cand.base_url,
    );

    tx.execute(
        "INSERT INTO ai_providers(
             id, name, protocol, vendor_id, region_id, gateway_preset, enabled, base_url,
             binding_scope_json, key_requirement, auth_header_scheme, key_revision,
             models_json, created_at_ms, updated_at_ms
         ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
        params![
            id,
            cand.suggested_name,
            serialize_enum_str(&cand.protocol)?,
            vendor_id,
            region_id,
            cand.gateway_preset
                .as_ref()
                .map(serialize_enum_str)
                .transpose()?,
            cand.base_url,
            scope_json,
            serialize_enum_str(&cand.key_requirement)?,
            serialize_enum_str(&auth_scheme)?,
            key_revision as i64,
            models_json,
            now_ms as i64,
        ],
    )?;

    if let Some(ref key) = cleaned_key {
        let now_secs = now_ms as f64 / 1000.0;
        tx.execute(
            "INSERT INTO app_secrets(name, value, updated_at) VALUES(?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![provider_api_key_secret_name(&id), key, now_secs],
        )?;
        tx.execute(
            "INSERT INTO app_secrets(name, value, updated_at) VALUES(?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![provider_binding_scope_secret_name(&id), scope_json, now_secs],
        )?;
    }
    Ok(id)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyCleanupResult {
    pub registry_revision: u64,
    pub deleted_secret_names: Vec<String>,
}

/// 严格白名单：仅匹配旧独立模型配置密钥键名；
/// 绝不触碰 `ai.provider.*`、`voice.colab.main`、`voice.plugin.*`、`voice.homeassistant.*`、`voice.speaker.*`、`voice.builtin.device_token`。
fn is_legacy_model_secret_name(name: &str) -> bool {
    if name.starts_with(PROVIDER_SECRET_PREFIX) {
        return false;
    }
    matches!(
        name,
        "draw_ai_api_key"
            | "jev_api_key"
            | "voice.llm.main"
            | "voice.asr.main"
            | "voice.tts.main"
            | "voice.vision.main"
            | "voice.tts.key_origin"
    ) || name.starts_with("voice.llm.profile.")
        || name.starts_with("voice.asr.profile.")
        || name.starts_with("voice.tts.profile.")
        || name.starts_with("voice.vision.profile.")
        || name.starts_with("voice.jev.profile.")
        || name.starts_with("voice.tts.key_origin.")
}

/// 在单一 SQLite `BEGIN IMMEDIATE` 事务内枚举并删除 `app_secrets` 中命中旧模型密钥白名单的全部键。
/// 账本未初始化时拒绝（400 `invalid_input`）；版本号不匹配返回 409 `registry_revision_conflict`。
pub fn cleanup_legacy_model_secrets(
    db: &RuntimeDb,
    expected_registry_revision: u64,
    now_ms: u64,
) -> Result<LegacyCleanupResult, ProviderRegistryError> {
    let tx = Transaction::new_unchecked(&db.connection, TransactionBehavior::Immediate)?;
    let meta = evaluate_registry_lifecycle_conn(&tx)?;
    if !meta.initialized {
        return Err(ProviderRegistryError::InvalidInput(
            "账本尚未初始化，不能清理旧独立密钥".into(),
        ));
    }
    if meta.registry_revision != expected_registry_revision {
        return Err(ProviderRegistryError::RevisionConflict {
            current_revision: meta.registry_revision,
        });
    }

    let all_names: Vec<String> = {
        let mut stmt = tx.prepare("SELECT name FROM app_secrets ORDER BY name ASC")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };

    let mut deleted = Vec::new();
    for name in all_names {
        if !is_legacy_model_secret_name(&name) {
            continue;
        }
        let rows = tx.execute("DELETE FROM app_secrets WHERE name = ?1", [&name])?;
        if rows > 0 {
            deleted.push(name);
        }
    }

    let final_revision = if !deleted.is_empty() {
        bump_revision_tx(&tx, expected_registry_revision, now_ms)?
    } else {
        meta.registry_revision
    };
    tx.commit()?;
    Ok(LegacyCleanupResult {
        registry_revision: final_revision,
        deleted_secret_names: deleted,
    })
}
