//! 加工反馈用 Jev 配置统一解析器。
//!
//! 供 `laser-api`（`/api/feedback`、`/api/jev/status`、`/api/jev/test`）与 `moss-voice-host`（语音中心状态）
//! 共用，确保端点、密钥来源、实际模型名与就绪态在全站保持同一口径：
//! 1. 本地 Jev 模型（OneJev 1.6 / Laya）优先走本机网关 `http://127.0.0.1:18090/v1/systemone`；
//! 2. 云端加工反馈支持官方 TypeSafe SystemOne（`https://api.typesafe.ai/v1/systemone`，默认 `jev-latest`）
//!    与官方 OpenRouter Decisions（`https://openrouter.ai/api/alpha/decisions`，默认 `typesafe/jev-1.14`），
//!    严守源站级密钥隔离：绝不把 OpenRouter / 大模型 / 自定义中转密钥发往 `api.typesafe.ai`，
//!    也绝不把 TypeSafe / 自定义中转密钥发往 `openrouter.ai`；
//! 3. 激活官方 TypeSafe 配置时仅读取同源 TypeSafe 自有密钥；激活官方 OpenRouter 配置时优先读取自有密钥，
//!    其次按原逻辑回退同为官方 OpenRouter 的 LLM 供应商可用密钥；激活自定义中转时仅回退其他官方源站已存密钥。

use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::db::{RuntimeDb, SchemaError};

pub use laser_contracts::{
    DEFAULT_JEV_MODEL, DEFAULT_TYPESAFE_JEV_MODEL, LOCAL_JEV_ENDPOINT, LOCAL_LAYA_JEV_MODEL,
    LOCAL_ONEJEV_0_8B_MODEL, LOCAL_ONEJEV_4B_MODEL, LOCAL_ONEJEV_9B_MODEL,
    OPENROUTER_DECISIONS_URL, TYPESAFE_SYSTEMONE_URL, canonical_local_jev_model,
};
pub use moss_ai_protocol::url::{is_openrouter_https_url, is_typesafe_https_url};

pub const JEV_API_KEY_SECRET: &str = "jev_api_key";
pub const DEFAULT_JEV_ENDPOINT: &str = laser_contracts::OPENROUTER_DECISIONS_URL;

const MAX_PROFILES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedJevCloudProfile {
    pub id: String,
    pub url: String,
    pub model: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedLlmProfile {
    id: String,
    kind_is_openai: bool,
    url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JevFeedbackSource {
    LocalJev,
    RegistryOpenRouter,
    RegistryTypeSafe,
    RegistryLocalGateway,
    OpenRouterActive,
    OpenRouterSavedFallback,
    OpenRouterLlmReuse,
    TypeSafeActive,
    TypeSafeSavedFallback,
    Unconfigured,
}

impl JevFeedbackSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LocalJev => "local_jev",
            Self::RegistryOpenRouter => "registry_openrouter",
            Self::RegistryTypeSafe => "registry_typesafe",
            Self::RegistryLocalGateway => "registry_local_gateway",
            Self::OpenRouterActive => "openrouter",
            Self::OpenRouterSavedFallback => "openrouter_fallback",
            Self::OpenRouterLlmReuse => "openrouter_llm_reuse",
            Self::TypeSafeActive => "typesafe",
            Self::TypeSafeSavedFallback => "typesafe_fallback",
            Self::Unconfigured => "unconfigured",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JevKeyOwner {
    /// 来自统一供应商账本（`ai.provider.<id>.api_key`，只进不出，严禁旧接口回读/掩码/删除）
    Registry,
    /// 来自 `jev_api_key`
    Jev,
    /// 来自语音中心 OpenRouter Jev 条目（`voice.jev.profile.<id>`）
    VoiceProfile,
    /// 复用对话大模型配置中的官方 OpenRouter 密钥（`voice.llm.*`）
    LlmReuse,
    /// 无密钥（本地 Jev 或未配置）
    None,
}

impl JevKeyOwner {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Registry => "registry",
            Self::Jev => "jev",
            Self::VoiceProfile => "voice_profile",
            Self::LlmReuse => "llm_reuse",
            Self::None => "none",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JevFeedbackUnavailableReason {
    CustomRelayUnsupported,
    MissingOpenRouterKey,
    MissingTypeSafeKey,
    LocalModelNotInstalled,
    RegistryProviderUnavailable,
}

impl JevFeedbackUnavailableReason {
    pub const fn message(self) -> &'static str {
        match self {
            Self::CustomRelayUnsupported => {
                "加工反馈只支持官方 TypeSafe / OpenRouter / 本地 Jev，当前自定义中转不用于加工反馈"
            }
            Self::MissingOpenRouterKey => "未配置官方 OpenRouter API Key",
            Self::MissingTypeSafeKey => "未配置官方 TypeSafe API Key",
            Self::LocalModelNotInstalled => "本地 Jev 模型尚未下载",
            Self::RegistryProviderUnavailable => {
                "统一供应商账本中的加工反馈槽位已停用、范围失配或缺少密钥，请前往供应商账本检查"
            }
        }
    }
}

/// 统一解析后的加工反馈 Jev 配置。
/// 手写 `Debug` 隐藏密钥字段，防止诊断或错误日志意外输出明文。
#[derive(Clone, PartialEq, Eq)]
pub struct JevFeedbackConfig {
    pub enabled: bool,
    pub source: JevFeedbackSource,
    pub endpoint: String,
    pub provider: &'static str,
    pub model: String,
    pub upstream_model: String,
    api_key: Option<String>,
    pub key_owner: JevKeyOwner,
    key_secret_name: Option<String>,
    pub configured: bool,
    pub unavailable_reason: Option<JevFeedbackUnavailableReason>,
    pub active_cloud_is_custom_relay: bool,
    pub reusable_openrouter_llm_key_available: bool,
}

impl fmt::Debug for JevFeedbackConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JevFeedbackConfig")
            .field("enabled", &self.enabled)
            .field("source", &self.source)
            .field("endpoint", &self.endpoint)
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("upstream_model", &self.upstream_model)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("key_owner", &self.key_owner)
            .field("configured", &self.configured)
            .field("unavailable_reason", &self.unavailable_reason)
            .field(
                "active_cloud_is_custom_relay",
                &self.active_cloud_is_custom_relay,
            )
            .field(
                "reusable_openrouter_llm_key_available",
                &self.reusable_openrouter_llm_key_available,
            )
            .finish()
    }
}

impl JevFeedbackConfig {
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    /// 返回 Jev 自有密钥对应的 `app_secrets` 键名（仅当 `key_owner` 为 `Jev` 或 `VoiceProfile` 时有值）。
    pub fn key_secret_name(&self) -> Option<&str> {
        self.key_secret_name.as_deref()
    }

    pub const fn is_local(&self) -> bool {
        matches!(
            self.source,
            JevFeedbackSource::LocalJev | JevFeedbackSource::RegistryLocalGateway
        )
    }

    pub const fn unavailable_message(&self) -> Option<&'static str> {
        match self.unavailable_reason {
            Some(reason) => Some(reason.message()),
            None => None,
        }
    }
}

pub fn is_official_cloud_jev_url(raw: &str) -> bool {
    is_openrouter_https_url(raw) || is_typesafe_https_url(raw)
}

pub fn is_valid_openrouter_jev_model(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some(suffix) = trimmed.strip_prefix("typesafe/jev-") else {
        return false;
    };
    !suffix.is_empty()
        && trimmed.len() <= 64
        && !suffix.contains("..")
        && suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

pub fn is_valid_typesafe_jev_model(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some(suffix) = trimmed.strip_prefix("jev-") else {
        return false;
    };
    !suffix.is_empty()
        && trimmed.len() <= 64
        && !suffix.contains("..")
        && suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

pub fn is_valid_cloud_jev_model_for_url(url: &str, model: &str) -> bool {
    if is_typesafe_https_url(url) {
        is_valid_typesafe_jev_model(model)
    } else if is_openrouter_https_url(url) {
        is_valid_openrouter_jev_model(model)
    } else {
        false
    }
}

pub fn local_jev_upstream_model(raw: &str) -> Option<&'static str> {
    match canonical_local_jev_model(raw)? {
        LOCAL_LAYA_JEV_MODEL => Some("multilingual"),
        LOCAL_ONEJEV_0_8B_MODEL | LOCAL_ONEJEV_4B_MODEL | LOCAL_ONEJEV_9B_MODEL => {
            Some("jev-latest")
        }
        _ => None,
    }
}

pub(crate) fn is_valid_profile_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(crate) fn expect_opt_object<'a, E>(
    obj: &'a Map<String, Value>,
    key: &str,
    ctx: &str,
    err_fn: impl FnOnce(String) -> E,
) -> Result<Option<&'a Map<String, Value>>, E> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(_) => Err(err_fn(format!("{ctx}.{key} 字段类型损坏（期望对象）"))),
    }
}

pub(crate) fn expect_opt_array<'a, E>(
    obj: &'a Map<String, Value>,
    key: &str,
    ctx: &str,
    err_fn: impl FnOnce(String) -> E,
) -> Result<Option<&'a Vec<Value>>, E> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(arr)) => Ok(Some(arr)),
        Some(_) => Err(err_fn(format!("{ctx}.{key} 字段类型损坏（期望数组）"))),
    }
}

pub(crate) fn expect_opt_str<'a, E>(
    obj: &'a Map<String, Value>,
    key: &str,
    ctx: &str,
    err_fn: impl FnOnce(String) -> E,
) -> Result<Option<&'a str>, E> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim())),
        Some(_) => Err(err_fn(format!("{ctx}.{key} 字段类型损坏（期望字符串）"))),
    }
}

/// 严格校验地址/协议类字段：仅允许字段缺省或字符串，禁止把数字/布尔/null 等损坏值静默回退为默认源站。
pub(crate) fn expect_strict_str<'a, E>(
    obj: &'a Map<String, Value>,
    key: &str,
    ctx: &str,
    reason: &str,
    err_fn: impl FnOnce(String) -> E,
) -> Result<Option<&'a str>, E> {
    match obj.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim())),
        Some(_) => Err(err_fn(format!("{ctx}.{key} {reason}"))),
    }
}

pub(crate) fn expect_profile_obj_and_id<'a, E>(
    item: &'a Value,
    ctx: &str,
    err_fn: impl FnOnce(String) -> E,
) -> Result<(&'a Map<String, Value>, &'a str), E> {
    let Some(obj) = item.as_object() else {
        return Err(err_fn(format!("{ctx} 条目类型损坏（期望对象）")));
    };
    let Some(id) = obj.get("id").and_then(Value::as_str).map(str::trim) else {
        return Err(err_fn(format!("{ctx}.id 缺失或类型损坏")));
    };
    if !is_valid_profile_id(id) {
        return Err(err_fn(format!("{ctx}.id 包含非法字符或为空")));
    }
    Ok((obj, id))
}

const STRICT_URL_REASON: &str = "地址字段已损坏，已拒绝回退默认源站";

/// 严格解析 `settings.json` 中 `voice.builtin_jev` 的云端供应商列表与激活项；
/// 任何已存在字段类型损坏或非法 `id` 均立即返回 `Err`（fail-closed，禁止替换成默认官方源站）。
pub fn parsed_voice_jev_profiles_checked(
    settings: &Map<String, Value>,
) -> Result<(Vec<ParsedJevCloudProfile>, Option<String>), SchemaError> {
    let Some(voice_obj) =
        expect_opt_object(settings, "voice", "settings", SchemaError::InvalidRecord)?
    else {
        return Ok((Vec::new(), None));
    };
    let Some(jev_obj) = expect_opt_object(
        voice_obj,
        "builtin_jev",
        "settings.voice",
        SchemaError::InvalidRecord,
    )?
    else {
        return Ok((Vec::new(), None));
    };
    let mut profiles: Vec<ParsedJevCloudProfile> = Vec::new();
    if let Some(items) = expect_opt_array(
        jev_obj,
        "profiles",
        "settings.voice.builtin_jev",
        SchemaError::InvalidRecord,
    )? {
        for (idx, item) in items.iter().enumerate() {
            let ctx = format!("settings.voice.builtin_jev.profiles[{idx}]");
            let (obj, id) = expect_profile_obj_and_id(item, &ctx, SchemaError::InvalidRecord)?;
            if profiles.iter().any(|seen| seen.id == id) || profiles.len() >= MAX_PROFILES {
                continue;
            }
            let _ = expect_opt_str(obj, "name", &ctx, SchemaError::InvalidRecord)?;
            let raw_url = expect_strict_str(
                obj,
                "url",
                &ctx,
                STRICT_URL_REASON,
                SchemaError::InvalidRecord,
            )?
            .unwrap_or("");
            let url = if raw_url.is_empty() {
                DEFAULT_JEV_ENDPOINT.to_owned()
            } else {
                raw_url.to_owned()
            };
            let model = expect_opt_str(obj, "model", &ctx, SchemaError::InvalidRecord)?
                .unwrap_or("")
                .to_owned();
            profiles.push(ParsedJevCloudProfile {
                id: id.to_owned(),
                url,
                model,
            });
        }
    }
    let active_raw = expect_opt_str(
        jev_obj,
        "active_profile",
        "settings.voice.builtin_jev",
        SchemaError::InvalidRecord,
    )?;
    let active_id = if let Some(aid) = active_raw.filter(|s| !s.is_empty()) {
        if !profiles.iter().any(|p| p.id == aid) {
            return Err(SchemaError::InvalidRecord(format!(
                "settings.voice.builtin_jev.active_profile 指向不存在的条目（{aid}）"
            )));
        }
        Some(aid.to_owned())
    } else {
        profiles.first().map(|p| p.id.clone())
    };
    Ok((profiles, active_id))
}

/// 解析 `settings.json` 中 `voice.builtin_jev` 的有效云端供应商列表与当前激活项 `active_id`
/// （规则与 `moss_voice::settings::BuiltinJevCloud::sync_profiles` 保持一致）。
pub fn parsed_voice_jev_profiles(
    settings: &Map<String, Value>,
) -> (Vec<ParsedJevCloudProfile>, Option<String>) {
    parsed_voice_jev_profiles_checked(settings).unwrap_or_default()
}

fn kind_is_openai_checked(value: Option<&Value>, ctx: &str) -> Result<bool, SchemaError> {
    match value {
        None | Some(Value::Null) => Ok(true),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            Ok(trimmed.is_empty() || trimmed.eq_ignore_ascii_case("openai"))
        }
        Some(_) => Err(SchemaError::InvalidRecord(format!(
            "{ctx}.kind 字段类型损坏（期望字符串）"
        ))),
    }
}

/// 严格解析 `settings.json` 中 `voice.builtin_models` 的全部 LLM 供应商列表与激活项（兼容多供应商与旧单槽）。
fn parsed_voice_llm_profiles_checked(
    settings: &Map<String, Value>,
) -> Result<(Vec<ParsedLlmProfile>, Option<String>, bool), SchemaError> {
    let Some(voice_obj) =
        expect_opt_object(settings, "voice", "settings", SchemaError::InvalidRecord)?
    else {
        return Ok((Vec::new(), None, false));
    };
    let Some(models_obj) = expect_opt_object(
        voice_obj,
        "builtin_models",
        "settings.voice",
        SchemaError::InvalidRecord,
    )?
    else {
        return Ok((Vec::new(), None, false));
    };
    let mut profiles: Vec<ParsedLlmProfile> = Vec::new();
    if let Some(items) = expect_opt_array(
        models_obj,
        "llm_profiles",
        "settings.voice.builtin_models",
        SchemaError::InvalidRecord,
    )? {
        for (idx, item) in items.iter().enumerate() {
            let ctx = format!("settings.voice.builtin_models.llm_profiles[{idx}]");
            let (obj, id) = expect_profile_obj_and_id(item, &ctx, SchemaError::InvalidRecord)?;
            if profiles.iter().any(|seen| seen.id == id) || profiles.len() >= MAX_PROFILES {
                continue;
            }
            let provider = match obj.get("provider") {
                None | Some(Value::Null) => obj,
                Some(Value::Object(p)) => p,
                Some(_) => {
                    return Err(SchemaError::InvalidRecord(format!(
                        "{ctx}.provider 字段类型损坏"
                    )));
                }
            };
            let url = expect_strict_str(
                provider,
                "url",
                &ctx,
                STRICT_URL_REASON,
                SchemaError::InvalidRecord,
            )?
            .unwrap_or("")
            .to_owned();
            profiles.push(ParsedLlmProfile {
                id: id.to_owned(),
                kind_is_openai: kind_is_openai_checked(provider.get("kind"), &ctx)?,
                url,
            });
        }
    }
    let active_raw = expect_opt_str(
        models_obj,
        "llm_active",
        "settings.voice.builtin_models",
        SchemaError::InvalidRecord,
    )?;
    if !profiles.is_empty() {
        let active_id = if let Some(aid) = active_raw.filter(|s| !s.is_empty()) {
            if !profiles.iter().any(|p| p.id == aid) {
                return Err(SchemaError::InvalidRecord(format!(
                    "settings.voice.builtin_models.llm_active 指向不存在的条目（{aid}）"
                )));
            }
            Some(aid.to_owned())
        } else {
            profiles.first().map(|p| p.id.clone())
        };
        return Ok((profiles, active_id, true));
    }
    let Some(llm) = expect_opt_object(
        models_obj,
        "llm",
        "settings.voice.builtin_models",
        SchemaError::InvalidRecord,
    )?
    else {
        return Ok((Vec::new(), None, false));
    };
    let ctx = "settings.voice.builtin_models.llm";
    let url = expect_strict_str(
        llm,
        "url",
        ctx,
        STRICT_URL_REASON,
        SchemaError::InvalidRecord,
    )?
    .unwrap_or("")
    .to_owned();
    Ok((
        vec![ParsedLlmProfile {
            id: "default".to_owned(),
            kind_is_openai: kind_is_openai_checked(llm.get("kind"), ctx)?,
            url,
        }],
        Some("default".to_owned()),
        false,
    ))
}

/// 判断配置中是否包含可复用密钥的官方 OpenRouter LLM 供应商（不查数据库）。
pub fn has_reusable_openrouter_llm_profile(settings: &Map<String, Value>) -> bool {
    let Ok((profiles, _, _)) = parsed_voice_llm_profiles_checked(settings) else {
        return false;
    };
    profiles
        .iter()
        .any(|p| p.kind_is_openai && is_openrouter_https_url(&p.url))
}

fn read_nonempty_secret(db: &RuntimeDb, name: &str) -> Result<Option<String>, SchemaError> {
    Ok(db
        .get_secret(name)?
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty()))
}

fn find_reusable_openrouter_llm_key(
    settings: &Map<String, Value>,
    db: Option<&RuntimeDb>,
) -> Result<Option<String>, SchemaError> {
    let Some(db) = db else {
        return Ok(None);
    };
    let (profiles, active_id, from_multi) = parsed_voice_llm_profiles_checked(settings)?;
    if profiles.is_empty() {
        return Ok(None);
    }
    let read_for = |prof: &ParsedLlmProfile| -> Result<Option<String>, SchemaError> {
        if !prof.kind_is_openai || !is_openrouter_https_url(&prof.url) {
            return Ok(None);
        }
        let per_profile = format!("voice.llm.profile.{}", prof.id);
        if from_multi {
            if let Some(val) = read_nonempty_secret(db, &per_profile)? {
                return Ok(Some(val));
            }
            if active_id.as_deref() == Some(prof.id.as_str()) {
                return read_nonempty_secret(db, "voice.llm.main");
            }
            Ok(None)
        } else {
            if let Some(val) = read_nonempty_secret(db, "voice.llm.main")? {
                return Ok(Some(val));
            }
            read_nonempty_secret(db, &per_profile)
        }
    };
    if let Some(aid) = active_id.as_deref()
        && let Some(active_prof) = profiles.iter().find(|p| p.id == aid)
        && let Some(key) = read_for(active_prof)?
    {
        return Ok(Some(key));
    }
    for prof in &profiles {
        if active_id.as_deref() == Some(prof.id.as_str()) {
            continue;
        }
        if let Some(key) = read_for(prof)? {
            return Ok(Some(key));
        }
    }
    Ok(None)
}

struct LocalJevFileSpec {
    rel_path: &'static str,
    size: u64,
    allow_json_config: bool,
}

fn local_jev_required_files(model_id: &str) -> Option<&'static [LocalJevFileSpec]> {
    const ONEJEV_0_8B: [LocalJevFileSpec; 2] = [
        LocalJevFileSpec {
            rel_path: "OneJev1.6-0.8B.Q8_0.gguf",
            size: 811_844_096,
            allow_json_config: false,
        },
        LocalJevFileSpec {
            rel_path: "OneJev1.6-0.8B.mmproj-Q8_0.gguf",
            size: 115_923_712,
            allow_json_config: false,
        },
    ];
    const ONEJEV_4B: [LocalJevFileSpec; 2] = [
        LocalJevFileSpec {
            rel_path: "OneJev1.6-4B.Q4_K_M.gguf",
            size: 2_708_805_024,
            allow_json_config: false,
        },
        LocalJevFileSpec {
            rel_path: "OneJev1.6-4B.mmproj-Q8_0.gguf",
            size: 366_894_656,
            allow_json_config: false,
        },
    ];
    const ONEJEV_9B: [LocalJevFileSpec; 2] = [
        LocalJevFileSpec {
            rel_path: "OneJev1.6-9B.Q4_K_M.gguf",
            size: 5_629_109_696,
            allow_json_config: false,
        },
        LocalJevFileSpec {
            rel_path: "OneJev1.6-9B.mmproj-Q8_0.gguf",
            size: 624_229_728,
            allow_json_config: false,
        },
    ];
    const LAYA_MULTILINGUAL: [LocalJevFileSpec; 6] = [
        LocalJevFileSpec {
            rel_path: "model.safetensors",
            size: 643_835_514,
            allow_json_config: false,
        },
        LocalJevFileSpec {
            rel_path: "config.json",
            size: 160,
            allow_json_config: true,
        },
        LocalJevFileSpec {
            rel_path: "rl_agent_config.json",
            size: 472,
            allow_json_config: true,
        },
        LocalJevFileSpec {
            rel_path: "encoder/config.json",
            size: 1_938,
            allow_json_config: true,
        },
        LocalJevFileSpec {
            rel_path: "tokenizer/tokenizer_config.json",
            size: 502,
            allow_json_config: true,
        },
        LocalJevFileSpec {
            rel_path: "tokenizer/tokenizer.json",
            size: 34_363_188,
            allow_json_config: false,
        },
    ];
    match canonical_local_jev_model(model_id)? {
        LOCAL_ONEJEV_0_8B_MODEL => Some(&ONEJEV_0_8B),
        LOCAL_ONEJEV_4B_MODEL => Some(&ONEJEV_4B),
        LOCAL_ONEJEV_9B_MODEL => Some(&ONEJEV_9B),
        LOCAL_LAYA_JEV_MODEL => Some(&LAYA_MULTILINGUAL),
        _ => None,
    }
}

/// 检查指定本地 Jev 模型是否已在某个模型根目录（`models/`）中完整下载。
/// 校验口径与 `moss_voice::local_models::installed` 保持一致。
pub fn is_local_jev_model_installed_in_root(models_root: &Path, model_id: &str) -> bool {
    let Some(canonical) = canonical_local_jev_model(model_id) else {
        return false;
    };
    let Some(files) = local_jev_required_files(canonical) else {
        return false;
    };
    let dir = models_root.join(canonical);
    if !dir.is_dir() {
        return false;
    }
    files.iter().all(|spec| {
        let file_path = dir.join(spec.rel_path);
        let Ok(meta) = file_path.metadata() else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        if meta.len() == spec.size {
            return true;
        }
        if spec.allow_json_config && (2..=65_536).contains(&meta.len()) {
            return std::fs::read(&file_path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Map<String, Value>>(&bytes).ok())
                .is_some_and(|obj| !obj.is_empty());
        }
        false
    })
}

/// 检查本地 Jev 模型是否在运行目录及标准模型回退目录中完整安装。
pub fn is_local_jev_model_installed_in_runtime_dir(runtime_dir: &Path, model_id: &str) -> bool {
    let mut roots: Vec<PathBuf> = vec![runtime_dir.join("models")];
    if !cfg!(test) {
        if let Some(env_root) = std::env::var_os("MOSS_LAYA_ROOT")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            roots.push(env_root.join("models"));
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(exe_dir) = exe.parent()
        {
            roots.push(exe_dir.join("models"));
        }
        if let Some(local_appdata) = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            roots.push(local_appdata.join("MOSS").join("models"));
        }
    }
    roots
        .iter()
        .any(|root| is_local_jev_model_installed_in_root(root, model_id))
}

/// 统一解析当前用于加工反馈的 Jev 配置（端点、密钥、实际模型名、来源与不可用原因）。
/// 未提供本地模型安装状态时默认按未安装处理；调用方应优先使用
/// [`resolve_jev_feedback_config_with`] 或 [`resolve_jev_feedback_config_in_runtime_dir`]。
pub fn resolve_jev_feedback_config(
    settings: &Map<String, Value>,
    db: Option<&RuntimeDb>,
) -> Result<JevFeedbackConfig, SchemaError> {
    resolve_jev_feedback_config_with(settings, db, |_| false)
}

/// 基于运行目录（`<runtime_dir>/models/...`）检查本地 Jev 安装状态并解析加工反馈配置。
pub fn resolve_jev_feedback_config_in_runtime_dir(
    settings: &Map<String, Value>,
    db: Option<&RuntimeDb>,
    runtime_dir: Option<&Path>,
) -> Result<JevFeedbackConfig, SchemaError> {
    resolve_jev_feedback_config_in_runtime_dir_with_ports(settings, db, runtime_dir, &[])
}

/// 同 [`resolve_jev_feedback_config_in_runtime_dir`]，并透传当前 MOSS 自身实时监听端口集合以供本机网关自环端口拦截。
pub fn resolve_jev_feedback_config_in_runtime_dir_with_ports(
    settings: &Map<String, Value>,
    db: Option<&RuntimeDb>,
    runtime_dir: Option<&Path>,
    forbid_self_ports: &[u16],
) -> Result<JevFeedbackConfig, SchemaError> {
    resolve_jev_feedback_config_with_ports(settings, db, forbid_self_ports, |model_id| {
        runtime_dir.is_some_and(|dir| is_local_jev_model_installed_in_runtime_dir(dir, model_id))
    })
}

/// 统一解析当前用于加工反馈的 Jev 配置，并通过 `is_local_model_installed` 检查本地模型是否已下载。
pub fn resolve_jev_feedback_config_with<F>(
    settings: &Map<String, Value>,
    db: Option<&RuntimeDb>,
    is_local_model_installed: F,
) -> Result<JevFeedbackConfig, SchemaError>
where
    F: FnOnce(&str) -> bool,
{
    resolve_jev_feedback_config_with_ports(settings, db, &[], is_local_model_installed)
}

/// 统一解析当前用于加工反馈的 Jev 配置，透传 `forbid_self_ports` 实时阻断指向 MOSS 自身端口的回环网关。
pub fn resolve_jev_feedback_config_with_ports<F>(
    settings: &Map<String, Value>,
    db: Option<&RuntimeDb>,
    forbid_self_ports: &[u16],
    is_local_model_installed: F,
) -> Result<JevFeedbackConfig, SchemaError>
where
    F: FnOnce(&str) -> bool,
{
    let enabled = match settings.get("jev_enabled") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return Err(SchemaError::InvalidRecord(
                "settings.jev_enabled 字段类型损坏（期望布尔值）".into(),
            ));
        }
    };

    // 0. 先做统一账本完整性校验（状态 4 与底层数据库错误均严格 fail-closed，绝不静默回退旧配置）
    if let Some(db) = db {
        match crate::provider_registry::evaluate_registry_lifecycle(db) {
            Ok(_) => {}
            Err(crate::provider_registry::ProviderRegistryError::CorruptedOrInconsistent(
                detail,
            )) => {
                return Err(SchemaError::InvalidRecord(format!(
                    "统一供应商账本异常，已拒绝加工反馈外发：{detail}"
                )));
            }
            Err(crate::provider_registry::ProviderRegistryError::Db(err)) => {
                return Err(err);
            }
            Err(other) => {
                return Err(SchemaError::InvalidRecord(other.user_message()));
            }
        }
    }

    let raw_jev_model = if let Some(voice_obj) =
        expect_opt_object(settings, "voice", "settings", SchemaError::InvalidRecord)?
    {
        if let Some(local_obj) = expect_opt_object(
            voice_obj,
            "builtin_local",
            "settings.voice",
            SchemaError::InvalidRecord,
        )? {
            expect_opt_str(
                local_obj,
                "jev_model",
                "settings.voice.builtin_local",
                SchemaError::InvalidRecord,
            )?
            .filter(|s| !s.is_empty())
        } else {
            None
        }
    } else {
        None
    };

    // 1. 本地 Jev 模型（OneJev 1.6 / Laya）优先（对齐 §2.3 优先级 1）
    if let Some(raw) = raw_jev_model
        && let Some(local_id) = canonical_local_jev_model(raw)
        && let Some(upstream) = local_jev_upstream_model(local_id)
    {
        let installed = is_local_model_installed(local_id);
        let reusable_openrouter_llm_key_available =
            find_reusable_openrouter_llm_key(settings, db)?.is_some();
        return Ok(JevFeedbackConfig {
            enabled,
            source: JevFeedbackSource::LocalJev,
            endpoint: LOCAL_JEV_ENDPOINT.to_owned(),
            provider: "Local Jev",
            model: local_id.to_owned(),
            upstream_model: upstream.to_owned(),
            api_key: None,
            key_owner: JevKeyOwner::None,
            key_secret_name: None,
            configured: installed,
            unavailable_reason: (!installed)
                .then_some(JevFeedbackUnavailableReason::LocalModelNotInstalled),
            active_cloud_is_custom_relay: false,
            reusable_openrouter_llm_key_available,
        });
    }

    // 2. 统一供应商账本 `laser_feedback` 槽位（优先级 2；绑定态失效时严格 fail-closed，绝不嗅探旧密钥）
    if let Some(db) = db {
        use crate::provider_registry::{
            ProviderRegistryError, SlotResolution, resolve_slot_for_outbound,
        };
        use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily};

        let slot_res = resolve_slot_for_outbound(
            db,
            ModelSlotKind::LaserFeedback,
            forbid_self_ports,
            |p, _, _| match p.protocol {
                ProviderProtocolFamily::OpenRouter => Ok(DEFAULT_JEV_ENDPOINT.to_owned()),
                ProviderProtocolFamily::TypeSafe => Ok(TYPESAFE_SYSTEMONE_URL.to_owned()),
                ProviderProtocolFamily::LocalGateway => {
                    let base = p.base_url.trim().trim_end_matches('/');
                    if base.ends_with("/systemone") || base.ends_with("/decisions") {
                        Ok(base.to_owned())
                    } else {
                        Ok(format!("{base}/systemone"))
                    }
                }
                _ => Err(ProviderRegistryError::InvalidInput(
                    "加工反馈仅支持官方 TypeSafe、OpenRouter 或本机回环网关".into(),
                )),
            },
        );
        match slot_res {
            Ok(SlotResolution::UseLegacyStandalone) => {}
            Ok(SlotResolution::UseRegistry(target)) => {
                return match target.outbound.protocol {
                    ProviderProtocolFamily::LocalGateway => {
                        let upstream = local_jev_upstream_model(&target.model_id)
                            .unwrap_or(target.model_id.as_str())
                            .to_owned();
                        Ok(JevFeedbackConfig {
                            enabled,
                            source: JevFeedbackSource::RegistryLocalGateway,
                            endpoint: target.outbound.effective_url.clone(),
                            provider: "Local Gateway",
                            model: target.model_id,
                            upstream_model: upstream,
                            api_key: target.outbound.api_key().map(str::to_owned),
                            key_owner: JevKeyOwner::Registry,
                            key_secret_name: None,
                            configured: true,
                            unavailable_reason: None,
                            active_cloud_is_custom_relay: false,
                            reusable_openrouter_llm_key_available: false,
                        })
                    }
                    ProviderProtocolFamily::OpenRouter => {
                        let key = target.outbound.api_key().map(str::to_owned);
                        let valid_target = is_openrouter_https_url(&target.outbound.effective_url)
                            && is_valid_openrouter_jev_model(&target.model_id)
                            && key.is_some();
                        Ok(JevFeedbackConfig {
                            enabled,
                            source: JevFeedbackSource::RegistryOpenRouter,
                            endpoint: target.outbound.effective_url.clone(),
                            provider: "OpenRouter",
                            model: target.model_id.clone(),
                            upstream_model: target.model_id,
                            api_key: if valid_target { key } else { None },
                            key_owner: JevKeyOwner::Registry,
                            key_secret_name: None,
                            configured: valid_target,
                            unavailable_reason: (!valid_target).then_some(
                                JevFeedbackUnavailableReason::RegistryProviderUnavailable,
                            ),
                            active_cloud_is_custom_relay: false,
                            reusable_openrouter_llm_key_available: false,
                        })
                    }
                    ProviderProtocolFamily::TypeSafe => {
                        let key = target.outbound.api_key().map(str::to_owned);
                        let valid_target = is_typesafe_https_url(&target.outbound.effective_url)
                            && is_valid_typesafe_jev_model(&target.model_id)
                            && key.is_some();
                        Ok(JevFeedbackConfig {
                            enabled,
                            source: JevFeedbackSource::RegistryTypeSafe,
                            endpoint: target.outbound.effective_url.clone(),
                            provider: "TypeSafe",
                            model: target.model_id.clone(),
                            upstream_model: target.model_id,
                            api_key: if valid_target { key } else { None },
                            key_owner: JevKeyOwner::Registry,
                            key_secret_name: None,
                            configured: valid_target,
                            unavailable_reason: (!valid_target).then_some(
                                JevFeedbackUnavailableReason::RegistryProviderUnavailable,
                            ),
                            active_cloud_is_custom_relay: false,
                            reusable_openrouter_llm_key_available: false,
                        })
                    }
                    _ => Ok(JevFeedbackConfig {
                        enabled,
                        source: JevFeedbackSource::Unconfigured,
                        endpoint: DEFAULT_JEV_ENDPOINT.to_owned(),
                        provider: "OpenRouter",
                        model: DEFAULT_JEV_MODEL.to_owned(),
                        upstream_model: DEFAULT_JEV_MODEL.to_owned(),
                        api_key: None,
                        key_owner: JevKeyOwner::Registry,
                        key_secret_name: None,
                        configured: false,
                        unavailable_reason: Some(
                            JevFeedbackUnavailableReason::RegistryProviderUnavailable,
                        ),
                        active_cloud_is_custom_relay: false,
                        reusable_openrouter_llm_key_available: false,
                    }),
                };
            }
            Err(ProviderRegistryError::CorruptedOrInconsistent(detail)) => {
                return Err(SchemaError::InvalidRecord(format!(
                    "统一供应商账本异常，已拒绝加工反馈外发：{detail}"
                )));
            }
            Err(ProviderRegistryError::Db(err)) => {
                return Err(err);
            }
            Err(_) => {
                return Ok(JevFeedbackConfig {
                    enabled,
                    source: JevFeedbackSource::Unconfigured,
                    endpoint: DEFAULT_JEV_ENDPOINT.to_owned(),
                    provider: "OpenRouter",
                    model: DEFAULT_JEV_MODEL.to_owned(),
                    upstream_model: DEFAULT_JEV_MODEL.to_owned(),
                    api_key: None,
                    key_owner: JevKeyOwner::Registry,
                    key_secret_name: None,
                    configured: false,
                    unavailable_reason: Some(
                        JevFeedbackUnavailableReason::RegistryProviderUnavailable,
                    ),
                    active_cloud_is_custom_relay: false,
                    reusable_openrouter_llm_key_available: false,
                });
            }
        }
    }

    let reusable_openrouter_llm_key = find_reusable_openrouter_llm_key(settings, db)?;
    let reusable_openrouter_llm_key_available = reusable_openrouter_llm_key.is_some();

    // 3. 云端官方 TypeSafe / OpenRouter 解析（单一不变量：旧全局 jev_api_key 永远只属于 OpenRouter；
    //    TypeSafe 密钥只存于 voice.jev.profile.<id> 或统一供应商账本，绝不回退读取 jev_api_key 或 LLM 密钥）
    let top_jev_endpoint = expect_strict_str(
        settings,
        "jev_endpoint",
        "settings",
        STRICT_URL_REASON,
        SchemaError::InvalidRecord,
    )?;
    let top_endpoint_nonempty = top_jev_endpoint.filter(|s| !s.is_empty());

    let (jev_profiles, active_jev_id) = parsed_voice_jev_profiles_checked(settings)?;
    let active_cloud = active_jev_id
        .as_deref()
        .and_then(|aid| jev_profiles.iter().find(|p| p.id == aid));
    let active_cloud_is_custom_relay = match active_cloud {
        Some(prof) => !is_official_cloud_jev_url(&prof.url),
        None => top_endpoint_nonempty.is_some_and(|url| !is_official_cloud_jev_url(url)),
    };

    let (
        endpoint,
        provider,
        chosen_model,
        source,
        api_key,
        key_owner,
        key_secret_name,
        missing_reason,
    ) = match active_cloud {
        Some(prof) if is_typesafe_https_url(&prof.url) => {
            // 激活 TypeSafe 官方配置：走 api.typesafe.ai，只读 voice.jev.profile.<id> 自有密钥，
            // 绝不回退读取 OpenRouter 专属的 jev_api_key 或对话大模型密钥
            let model = if let Some(m) = raw_jev_model.filter(|m| is_valid_typesafe_jev_model(m)) {
                m.to_owned()
            } else if is_valid_typesafe_jev_model(&prof.model) {
                prof.model.trim().to_owned()
            } else {
                DEFAULT_TYPESAFE_JEV_MODEL.to_owned()
            };
            let direct = if let Some(db) = db {
                let profile_secret = format!("voice.jev.profile.{}", prof.id);
                read_nonempty_secret(db, &profile_secret)?
                    .map(|val| (val, JevKeyOwner::VoiceProfile, profile_secret))
            } else {
                None
            };
            match direct {
                Some((k, owner, secret_name)) => (
                    TYPESAFE_SYSTEMONE_URL.to_owned(),
                    "TypeSafe",
                    model,
                    JevFeedbackSource::TypeSafeActive,
                    Some(k),
                    owner,
                    Some(secret_name),
                    JevFeedbackUnavailableReason::MissingTypeSafeKey,
                ),
                None => (
                    TYPESAFE_SYSTEMONE_URL.to_owned(),
                    "TypeSafe",
                    model,
                    JevFeedbackSource::Unconfigured,
                    None,
                    JevKeyOwner::None,
                    None,
                    JevFeedbackUnavailableReason::MissingTypeSafeKey,
                ),
            }
        }
        Some(prof) if is_openrouter_https_url(&prof.url) => {
            // 激活官方 OpenRouter Jev 配置：先读独立条目密钥，其次回退 OpenRouter 专属的 jev_api_key，
            // 再回退同为官方 OpenRouter 的 LLM 密钥；绝不读取 TypeSafe 条目密钥
            let model = if let Some(m) = raw_jev_model.filter(|m| is_valid_openrouter_jev_model(m))
            {
                m.to_owned()
            } else if is_valid_openrouter_jev_model(&prof.model) {
                prof.model.trim().to_owned()
            } else {
                DEFAULT_JEV_MODEL.to_owned()
            };
            let direct = if let Some(db) = db {
                let profile_secret = format!("voice.jev.profile.{}", prof.id);
                if let Some(val) = read_nonempty_secret(db, &profile_secret)? {
                    Some((val, JevKeyOwner::VoiceProfile, profile_secret))
                } else {
                    read_nonempty_secret(db, JEV_API_KEY_SECRET)?
                        .map(|val| (val, JevKeyOwner::Jev, JEV_API_KEY_SECRET.to_owned()))
                }
            } else {
                None
            };
            match direct {
                Some((k, owner, secret_name)) => (
                    DEFAULT_JEV_ENDPOINT.to_owned(),
                    "OpenRouter",
                    model,
                    JevFeedbackSource::OpenRouterActive,
                    Some(k),
                    owner,
                    Some(secret_name),
                    JevFeedbackUnavailableReason::MissingOpenRouterKey,
                ),
                None => match reusable_openrouter_llm_key {
                    Some(k) => (
                        DEFAULT_JEV_ENDPOINT.to_owned(),
                        "OpenRouter",
                        model,
                        JevFeedbackSource::OpenRouterLlmReuse,
                        Some(k),
                        JevKeyOwner::LlmReuse,
                        None,
                        JevFeedbackUnavailableReason::MissingOpenRouterKey,
                    ),
                    None => (
                        DEFAULT_JEV_ENDPOINT.to_owned(),
                        "OpenRouter",
                        model,
                        JevFeedbackSource::Unconfigured,
                        None,
                        JevKeyOwner::None,
                        None,
                        JevFeedbackUnavailableReason::MissingOpenRouterKey,
                    ),
                },
            }
        }
        None if top_endpoint_nonempty.is_some_and(is_typesafe_https_url) => {
            // 顶层 jev_endpoint 若指向 TypeSafe：旧全局 jev_api_key 永远只属于 OpenRouter，
            // 绝不能把 jev_api_key 或 OpenRouter LLM 密钥发往 TypeSafe，直接返回缺 TypeSafe 密钥
            let model = raw_jev_model
                .filter(|m| is_valid_typesafe_jev_model(m))
                .unwrap_or(DEFAULT_TYPESAFE_JEV_MODEL)
                .to_owned();
            (
                TYPESAFE_SYSTEMONE_URL.to_owned(),
                "TypeSafe",
                model,
                JevFeedbackSource::Unconfigured,
                None,
                JevKeyOwner::None,
                None,
                JevFeedbackUnavailableReason::MissingTypeSafeKey,
            )
        }
        None if top_endpoint_nonempty.is_none_or(is_openrouter_https_url) => {
            // 未建云端供应商列表（旧配置 / 官方链路 / 独立宿主）：优先读 OpenRouter 专属 jev_api_key，再回退 OpenRouter LLM 密钥
            let model = raw_jev_model
                .filter(|m| is_valid_openrouter_jev_model(m))
                .unwrap_or(DEFAULT_JEV_MODEL)
                .to_owned();
            let direct = match db {
                Some(db) => read_nonempty_secret(db, JEV_API_KEY_SECRET)?,
                None => None,
            };
            match direct {
                Some(k) => (
                    DEFAULT_JEV_ENDPOINT.to_owned(),
                    "OpenRouter",
                    model,
                    JevFeedbackSource::OpenRouterActive,
                    Some(k),
                    JevKeyOwner::Jev,
                    Some(JEV_API_KEY_SECRET.to_owned()),
                    JevFeedbackUnavailableReason::MissingOpenRouterKey,
                ),
                None => match reusable_openrouter_llm_key {
                    Some(k) => (
                        DEFAULT_JEV_ENDPOINT.to_owned(),
                        "OpenRouter",
                        model,
                        JevFeedbackSource::OpenRouterLlmReuse,
                        Some(k),
                        JevKeyOwner::LlmReuse,
                        None,
                        JevFeedbackUnavailableReason::MissingOpenRouterKey,
                    ),
                    None => (
                        DEFAULT_JEV_ENDPOINT.to_owned(),
                        "OpenRouter",
                        model,
                        JevFeedbackSource::Unconfigured,
                        None,
                        JevKeyOwner::None,
                        None,
                        JevFeedbackUnavailableReason::MissingOpenRouterKey,
                    ),
                },
            }
        }
        _ => {
            // 当前激活自定义中转（或顶层 jev_endpoint 为不支持的自定义地址）：绝不读取该中转的密钥；
            // 仅回退已保存的官方源站密钥，且 jev_api_key 永远只绑定 OpenRouter
            let fallback_official = if let Some(db) = db {
                if let Some(val) = read_nonempty_secret(db, JEV_API_KEY_SECRET)? {
                    Some((
                        DEFAULT_JEV_ENDPOINT.to_owned(),
                        "OpenRouter",
                        DEFAULT_JEV_MODEL.to_owned(),
                        JevFeedbackSource::OpenRouterSavedFallback,
                        val,
                        JevKeyOwner::Jev,
                        JEV_API_KEY_SECRET.to_owned(),
                    ))
                } else {
                    let mut found = None;
                    for prof in &jev_profiles {
                        let profile_secret = format!("voice.jev.profile.{}", prof.id);
                        if is_typesafe_https_url(&prof.url)
                            && let Some(val) = read_nonempty_secret(db, &profile_secret)?
                        {
                            let model = if is_valid_typesafe_jev_model(&prof.model) {
                                prof.model.trim().to_owned()
                            } else {
                                DEFAULT_TYPESAFE_JEV_MODEL.to_owned()
                            };
                            found = Some((
                                TYPESAFE_SYSTEMONE_URL.to_owned(),
                                "TypeSafe",
                                model,
                                JevFeedbackSource::TypeSafeSavedFallback,
                                val,
                                JevKeyOwner::VoiceProfile,
                                profile_secret,
                            ));
                            break;
                        }
                        if is_openrouter_https_url(&prof.url)
                            && let Some(val) = read_nonempty_secret(db, &profile_secret)?
                        {
                            let model = if is_valid_openrouter_jev_model(&prof.model) {
                                prof.model.trim().to_owned()
                            } else {
                                DEFAULT_JEV_MODEL.to_owned()
                            };
                            found = Some((
                                DEFAULT_JEV_ENDPOINT.to_owned(),
                                "OpenRouter",
                                model,
                                JevFeedbackSource::OpenRouterSavedFallback,
                                val,
                                JevKeyOwner::VoiceProfile,
                                profile_secret,
                            ));
                            break;
                        }
                    }
                    found
                }
            } else {
                None
            };
            match fallback_official {
                Some((ep, prov, model, src, k, owner, secret_name)) => (
                    ep,
                    prov,
                    model,
                    src,
                    Some(k),
                    owner,
                    Some(secret_name),
                    JevFeedbackUnavailableReason::CustomRelayUnsupported,
                ),
                None => match reusable_openrouter_llm_key {
                    Some(k) => (
                        DEFAULT_JEV_ENDPOINT.to_owned(),
                        "OpenRouter",
                        DEFAULT_JEV_MODEL.to_owned(),
                        JevFeedbackSource::OpenRouterLlmReuse,
                        Some(k),
                        JevKeyOwner::LlmReuse,
                        None,
                        JevFeedbackUnavailableReason::CustomRelayUnsupported,
                    ),
                    None => (
                        DEFAULT_JEV_ENDPOINT.to_owned(),
                        "OpenRouter",
                        DEFAULT_JEV_MODEL.to_owned(),
                        JevFeedbackSource::Unconfigured,
                        None,
                        JevKeyOwner::None,
                        None,
                        JevFeedbackUnavailableReason::CustomRelayUnsupported,
                    ),
                },
            }
        }
    };

    let configured = api_key.is_some();
    let unavailable_reason = if configured {
        None
    } else if active_cloud_is_custom_relay {
        Some(JevFeedbackUnavailableReason::CustomRelayUnsupported)
    } else {
        Some(missing_reason)
    };

    Ok(JevFeedbackConfig {
        enabled,
        source,
        endpoint,
        provider,
        model: chosen_model.clone(),
        upstream_model: chosen_model,
        api_key,
        key_owner,
        key_secret_name,
        configured,
        unavailable_reason,
        active_cloud_is_custom_relay,
        reusable_openrouter_llm_key_available,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn debug_output_redacts_api_key() {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret(JEV_API_KEY_SECRET, "sk-or-super-secret-value", 1.0)
            .unwrap();
        let settings = json!({"jev_enabled": true}).as_object().unwrap().clone();
        let cfg = resolve_jev_feedback_config(&settings, Some(&db)).unwrap();
        assert_eq!(cfg.api_key(), Some("sk-or-super-secret-value"));
        let debug_text = format!("{cfg:?}");
        assert!(!debug_text.contains("sk-or-super-secret-value"));
        assert!(debug_text.contains("[REDACTED]"));
    }

    #[test]
    fn reuses_non_active_openrouter_llm_profile_without_leaking_deepseek_key() {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret("voice.llm.main", "sk-deepseek-only", 1.0)
            .unwrap();
        db.set_secret("voice.llm.profile.ds", "sk-deepseek-only", 1.0)
            .unwrap();
        db.set_secret("voice.llm.profile.or", "sk-or-backup-key", 1.0)
            .unwrap();
        let settings = json!({
            "jev_enabled": true,
            "voice": {
                "builtin_models": {
                    "llm": { "kind": "openai", "url": "https://api.deepseek.com/v1" },
                    "llm_active": "ds",
                    "llm_profiles": [
                        { "id": "ds", "kind": "openai", "url": "https://api.deepseek.com/v1" },
                        { "id": "or", "kind": "openai", "url": "https://openrouter.ai/api/v1" }
                    ]
                }
            }
        })
        .as_object()
        .unwrap()
        .clone();
        let cfg = resolve_jev_feedback_config(&settings, Some(&db)).unwrap();
        assert_eq!(cfg.source, JevFeedbackSource::OpenRouterLlmReuse);
        assert_eq!(cfg.api_key(), Some("sk-or-backup-key"));
        assert_eq!(cfg.model, DEFAULT_JEV_MODEL);
        assert!(cfg.reusable_openrouter_llm_key_available);

        // 若 OpenRouter 条目本身没有独立密钥，绝不偷读激活的 DeepSeek 的 voice.llm.main
        db.delete_secret("voice.llm.profile.or").unwrap();
        let cfg_missing = resolve_jev_feedback_config(&settings, Some(&db)).unwrap();
        assert_eq!(cfg_missing.source, JevFeedbackSource::Unconfigured);
        assert_eq!(cfg_missing.api_key(), None);
        assert!(!cfg_missing.reusable_openrouter_llm_key_available);
    }

    #[test]
    fn custom_relay_only_reports_custom_relay_unsupported_and_never_uses_relay_key() {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret("voice.jev.profile.relay", "sk-relay-private", 1.0)
            .unwrap();
        let settings = json!({
            "jev_enabled": true,
            "voice": {
                "builtin_local": { "jev_model": "typesafe/jev-1.14" },
                "builtin_jev": {
                    "active_profile": "relay",
                    "profiles": [
                        { "id": "relay", "url": "https://jev-relay.example.test/v1/decisions", "model": "typesafe/jev-1.14" }
                    ]
                }
            }
        })
        .as_object()
        .unwrap()
        .clone();
        let cfg = resolve_jev_feedback_config(&settings, Some(&db)).unwrap();
        assert_eq!(cfg.source, JevFeedbackSource::Unconfigured);
        assert_eq!(cfg.api_key(), None);
        assert!(!cfg.configured);
        assert!(cfg.active_cloud_is_custom_relay);
        assert_eq!(
            cfg.unavailable_reason,
            Some(JevFeedbackUnavailableReason::CustomRelayUnsupported)
        );
    }

    #[test]
    fn f9_local_jev_installation_check_and_key_owner_resolution() {
        let settings_local = json!({
            "jev_enabled": true,
            "voice": {
                "builtin_local": { "jev_model": "onejev_1_6_4b" }
            }
        })
        .as_object()
        .unwrap()
        .clone();
        let uninstalled =
            resolve_jev_feedback_config_with(&settings_local, None, |_| false).unwrap();
        assert!(!uninstalled.configured);
        assert_eq!(uninstalled.key_owner, JevKeyOwner::None);
        assert_eq!(
            uninstalled.unavailable_reason,
            Some(JevFeedbackUnavailableReason::LocalModelNotInstalled)
        );
        assert_eq!(
            uninstalled.unavailable_message(),
            Some("本地 Jev 模型尚未下载")
        );

        let installed =
            resolve_jev_feedback_config_with(&settings_local, None, |id| id == "onejev_1_6_4b")
                .unwrap();
        assert!(installed.configured);
        assert_eq!(installed.unavailable_reason, None);
    }

    #[test]
    fn typesafe_model_and_url_validators_enforce_origin_and_prefix_isolation() {
        assert!(is_typesafe_https_url(TYPESAFE_SYSTEMONE_URL));
        assert!(is_official_cloud_jev_url(TYPESAFE_SYSTEMONE_URL));
        assert!(is_official_cloud_jev_url(OPENROUTER_DECISIONS_URL));
        assert!(!is_official_cloud_jev_url(
            "https://relay.example.test/v1/systemone"
        ));

        assert!(is_valid_typesafe_jev_model(DEFAULT_TYPESAFE_JEV_MODEL));
        assert!(is_valid_typesafe_jev_model(" jev-1.14_rc1 "));
        assert!(is_valid_typesafe_jev_model(&format!(
            "jev-{}",
            "a".repeat(60)
        )));
        for bad in [
            "",
            "jev-",
            "typesafe/jev-1.14",
            "JEV-latest",
            "jev-../escape",
            "jev-a/b",
            "jev-a..b",
            "onejev_1_6_0_8b",
            &format!("jev-{}", "a".repeat(61)),
        ] {
            assert!(!is_valid_typesafe_jev_model(bad), "应拒绝: {bad}");
        }

        assert!(is_valid_cloud_jev_model_for_url(
            TYPESAFE_SYSTEMONE_URL,
            "jev-latest"
        ));
        assert!(!is_valid_cloud_jev_model_for_url(
            TYPESAFE_SYSTEMONE_URL,
            "typesafe/jev-1.14"
        ));
        assert!(is_valid_cloud_jev_model_for_url(
            OPENROUTER_DECISIONS_URL,
            "typesafe/jev-1.14"
        ));
        assert!(!is_valid_cloud_jev_model_for_url(
            OPENROUTER_DECISIONS_URL,
            "jev-latest"
        ));
        assert!(!is_valid_cloud_jev_model_for_url(
            "https://relay.example.test/v1/systemone",
            "jev-latest"
        ));
    }

    #[test]
    fn typesafe_active_and_fallback_strictly_isolate_secrets_from_openrouter_and_llm() {
        let db = RuntimeDb::open_memory().unwrap();
        // 同时存在 OpenRouter 顶层 jev_api_key 与 OpenRouter LLM 密钥
        db.set_secret(JEV_API_KEY_SECRET, "sk-or-top-secret", 1.0)
            .unwrap();
        db.set_secret("voice.llm.profile.or", "sk-or-llm-secret", 1.0)
            .unwrap();
        db.set_secret("voice.jev.profile.or_p", "sk-or-profile-secret", 1.0)
            .unwrap();

        // 1) 激活 TypeSafe 但尚未填写 TypeSafe 自有密钥：绝不复用 OpenRouter jev_api_key / profile / LLM 密钥
        let settings_ts_missing = json!({
            "jev_enabled": true,
            "voice": {
                "builtin_local": { "jev_model": "typesafe/jev-1.14" },
                "builtin_models": {
                    "llm_active": "or",
                    "llm_profiles": [
                        { "id": "or", "kind": "openai", "url": "https://openrouter.ai/api/v1" }
                    ]
                },
                "builtin_jev": {
                    "active_profile": "ts_p",
                    "profiles": [
                        { "id": "ts_p", "url": "https://api.typesafe.ai/v1/systemone", "model": "jev-1.14" },
                        { "id": "or_p", "url": "https://openrouter.ai/api/alpha/decisions", "model": "typesafe/jev-1.14" }
                    ]
                }
            }
        })
        .as_object()
        .unwrap()
        .clone();
        let cfg_missing = resolve_jev_feedback_config(&settings_ts_missing, Some(&db)).unwrap();
        assert!(!cfg_missing.configured);
        assert_eq!(cfg_missing.source, JevFeedbackSource::Unconfigured);
        assert_eq!(cfg_missing.endpoint, TYPESAFE_SYSTEMONE_URL);
        assert_eq!(cfg_missing.provider, "TypeSafe");
        assert_eq!(
            cfg_missing.model, "jev-1.14",
            "不应沿用残留的 OpenRouter typesafe/jev-1.14"
        );
        assert_eq!(cfg_missing.api_key(), None);
        assert_eq!(
            cfg_missing.unavailable_reason,
            Some(JevFeedbackUnavailableReason::MissingTypeSafeKey)
        );

        // 2) 填入 TypeSafe 独立密钥后：命中 TypeSafeActive，只带 TypeSafe 密钥
        db.set_secret("voice.jev.profile.ts_p", "ts-own-key", 2.0)
            .unwrap();
        let cfg_ts = resolve_jev_feedback_config(&settings_ts_missing, Some(&db)).unwrap();
        assert!(cfg_ts.configured);
        assert_eq!(cfg_ts.source, JevFeedbackSource::TypeSafeActive);
        assert_eq!(cfg_ts.endpoint, TYPESAFE_SYSTEMONE_URL);
        assert_eq!(cfg_ts.provider, "TypeSafe");
        assert_eq!(cfg_ts.model, "jev-1.14");
        assert_eq!(cfg_ts.api_key(), Some("ts-own-key"));
        assert_eq!(cfg_ts.key_owner, JevKeyOwner::VoiceProfile);
        assert_eq!(cfg_ts.key_secret_name(), Some("voice.jev.profile.ts_p"));

        // 3) 顶层 jev_endpoint 指向 TypeSafe 且存在 jev_api_key / OpenRouter LLM 密钥：
        //    单一不变量——旧全局 jev_api_key 永远只属于 OpenRouter，绝不用于 TypeSafe 请求（返回缺钥/不可用）
        let db_standalone = RuntimeDb::open_memory().unwrap();
        db_standalone
            .set_secret("voice.llm.profile.or", "sk-or-llm-only", 1.0)
            .unwrap();
        db_standalone
            .set_secret(JEV_API_KEY_SECRET, "sk-or-global-key", 2.0)
            .unwrap();
        let settings_standalone_ts = json!({
            "jev_enabled": true,
            "jev_endpoint": TYPESAFE_SYSTEMONE_URL,
            "voice": {
                "builtin_models": {
                    "llm_active": "or",
                    "llm_profiles": [
                        { "id": "or", "kind": "openai", "url": "https://openrouter.ai/api/v1" }
                    ]
                }
            }
        })
        .as_object()
        .unwrap()
        .clone();
        let standalone_blocked =
            resolve_jev_feedback_config(&settings_standalone_ts, Some(&db_standalone)).unwrap();
        assert!(!standalone_blocked.configured);
        assert_eq!(standalone_blocked.source, JevFeedbackSource::Unconfigured);
        assert_eq!(standalone_blocked.endpoint, TYPESAFE_SYSTEMONE_URL);
        assert_eq!(standalone_blocked.provider, "TypeSafe");
        assert_eq!(standalone_blocked.api_key(), None);
        assert_eq!(standalone_blocked.key_owner, JevKeyOwner::None);
        assert_eq!(
            standalone_blocked.unavailable_reason,
            Some(JevFeedbackUnavailableReason::MissingTypeSafeKey)
        );

        // 4) 即便顶层 jev_endpoint 残留 TypeSafe，激活无自有密钥的 TypeSafe profile 同样绝不读取 jev_api_key；
        //    而激活 OpenRouter profile 仍将 jev_api_key 视为 OpenRouter 密钥且绝不读 TypeSafe profile 密钥
        db_standalone
            .set_secret("voice.jev.profile.ts_with_key", "ts-profile-only", 3.0)
            .unwrap();
        let settings_ts_active_with_ts_top = json!({
            "jev_enabled": true,
            "jev_endpoint": TYPESAFE_SYSTEMONE_URL,
            "voice": {
                "builtin_jev": {
                    "active_profile": "ts_empty",
                    "profiles": [
                        { "id": "ts_empty", "url": "https://api.typesafe.ai/v1/systemone", "model": "jev-latest" }
                    ]
                }
            }
        })
        .as_object()
        .unwrap()
        .clone();
        let ts_active_no_key =
            resolve_jev_feedback_config(&settings_ts_active_with_ts_top, Some(&db_standalone))
                .unwrap();
        assert!(!ts_active_no_key.configured);
        assert_eq!(ts_active_no_key.api_key(), None);
        assert_eq!(
            ts_active_no_key.unavailable_reason,
            Some(JevFeedbackUnavailableReason::MissingTypeSafeKey)
        );

        let settings_or_never_reads_ts = json!({
            "jev_enabled": true,
            "voice": {
                "builtin_jev": {
                    "active_profile": "or_empty",
                    "profiles": [
                        { "id": "or_empty", "url": "https://openrouter.ai/api/alpha/decisions", "model": "typesafe/jev-1.14" },
                        { "id": "ts_with_key", "url": "https://api.typesafe.ai/v1/systemone", "model": "jev-latest" }
                    ]
                }
            }
        })
        .as_object()
        .unwrap()
        .clone();
        db_standalone.delete_secret(JEV_API_KEY_SECRET).unwrap();
        let cfg_or_isolated =
            resolve_jev_feedback_config(&settings_or_never_reads_ts, Some(&db_standalone)).unwrap();
        assert!(!cfg_or_isolated.configured);
        assert_eq!(cfg_or_isolated.endpoint, DEFAULT_JEV_ENDPOINT);
        assert_eq!(cfg_or_isolated.api_key(), None);
        assert_eq!(
            cfg_or_isolated.unavailable_reason,
            Some(JevFeedbackUnavailableReason::MissingOpenRouterKey)
        );

        // 5) 激活自定义中转且仅存有官方 TypeSafe profile 密钥：安全回退 TypeSafeSavedFallback，不泄露中转密钥
        let db_relay_fb = RuntimeDb::open_memory().unwrap();
        db_relay_fb
            .set_secret("voice.jev.profile.relay", "sk-relay-private", 1.0)
            .unwrap();
        db_relay_fb
            .set_secret("voice.jev.profile.ts_saved", "ts-saved-key", 1.0)
            .unwrap();
        let settings_relay_with_ts = json!({
            "jev_enabled": true,
            "voice": {
                "builtin_jev": {
                    "active_profile": "relay",
                    "profiles": [
                        { "id": "relay", "url": "https://relay.example.test/v1/decisions", "model": "custom/model" },
                        { "id": "ts_saved", "url": "https://api.typesafe.ai/v1/systemone", "model": "jev-latest" }
                    ]
                }
            }
        })
        .as_object()
        .unwrap()
        .clone();
        let cfg_fb =
            resolve_jev_feedback_config(&settings_relay_with_ts, Some(&db_relay_fb)).unwrap();
        assert!(cfg_fb.configured);
        assert!(cfg_fb.active_cloud_is_custom_relay);
        assert_eq!(cfg_fb.source, JevFeedbackSource::TypeSafeSavedFallback);
        assert_eq!(cfg_fb.endpoint, TYPESAFE_SYSTEMONE_URL);
        assert_eq!(cfg_fb.provider, "TypeSafe");
        assert_eq!(cfg_fb.model, "jev-latest");
        assert_eq!(cfg_fb.api_key(), Some("ts-saved-key"));
        assert_eq!(cfg_fb.key_owner, JevKeyOwner::VoiceProfile);
    }
}
