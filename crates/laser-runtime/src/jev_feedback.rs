//! 加工反馈用 Jev 配置统一解析器。
//!
//! 供 `laser-api`（`/api/feedback`、`/api/jev/status`、`/api/jev/test`）与 `moss-voice-host`（语音中心状态）
//! 共用，确保端点、密钥来源、实际模型名与就绪态在全站保持同一口径：
//! 1. 本地 Jev 模型（OneJev 1.6 / Laya）优先走本机网关 `http://127.0.0.1:18090/v1/systemone`；
//! 2. 云端/本机网关加工反馈唯一走统一模型供应商账本 `laser_feedback` 槽位（官方 TypeSafe SystemOne、
//!    官方 OpenRouter Decisions 或本机回环网关）；
//! 3. 未绑定 `laser_feedback` 槽位时一律返回 `Unconfigured` / `SlotUnbound`（零外发，永不回读旧密钥或旧配置）。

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

pub const DEFAULT_JEV_ENDPOINT: &str = laser_contracts::OPENROUTER_DECISIONS_URL;

/// 官方云端 Jev 源站枚举（单一真源：端点、模型规则与源站级密钥隔离策略）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficialCloudJevOrigin {
    OpenRouter,
    TypeSafe,
}

/// 经校验的非空官方云端 Jev 模型名（`typesafe/jev-*` 或 `jev-*`）。
/// `id` 字段私有，只能通过 [`OfficialCloudJevOrigin::validate_model`] 或 `default_model` 构造。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedOfficialJevModel {
    origin: OfficialCloudJevOrigin,
    id: String,
}

impl ValidatedOfficialJevModel {
    pub fn as_str(&self) -> &str {
        &self.id
    }

    pub fn into_string(self) -> String {
        self.id
    }

    pub const fn origin(&self) -> OfficialCloudJevOrigin {
        self.origin
    }
}

impl OfficialCloudJevOrigin {
    pub fn from_url(url: &str) -> Option<Self> {
        if is_typesafe_https_url(url) {
            Some(Self::TypeSafe)
        } else if is_openrouter_https_url(url) {
            Some(Self::OpenRouter)
        } else {
            None
        }
    }

    pub const fn provider_label(self) -> &'static str {
        match self {
            Self::OpenRouter => "OpenRouter",
            Self::TypeSafe => "TypeSafe",
        }
    }

    pub const fn protocol_label(self) -> &'static str {
        match self {
            Self::OpenRouter => "Decisions",
            Self::TypeSafe => "SystemOne",
        }
    }

    pub const fn decisions_url(self) -> &'static str {
        match self {
            Self::OpenRouter => OPENROUTER_DECISIONS_URL,
            Self::TypeSafe => TYPESAFE_SYSTEMONE_URL,
        }
    }

    pub const fn models_url(self) -> &'static str {
        match self {
            Self::OpenRouter => "https://openrouter.ai/api/v1/models",
            Self::TypeSafe => "https://api.typesafe.ai/v1/models",
        }
    }

    pub fn default_model(self) -> ValidatedOfficialJevModel {
        let id = match self {
            Self::OpenRouter => DEFAULT_JEV_MODEL,
            Self::TypeSafe => DEFAULT_TYPESAFE_JEV_MODEL,
        };
        ValidatedOfficialJevModel {
            origin: self,
            id: id.to_owned(),
        }
    }

    pub fn validate_model(self, raw: &str) -> Result<ValidatedOfficialJevModel, &'static str> {
        let normalized = match self {
            Self::OpenRouter => {
                moss_ai_protocol::catalog::validate_official_openrouter_jev_model(raw)?
            }
            Self::TypeSafe => moss_ai_protocol::catalog::validate_official_typesafe_jev_model(raw)?,
        };
        Ok(ValidatedOfficialJevModel {
            origin: self,
            id: normalized.to_owned(),
        })
    }

    pub fn resolve_model_or_default(
        self,
        primary: Option<&str>,
        secondary: Option<&str>,
    ) -> ValidatedOfficialJevModel {
        primary
            .and_then(|raw| self.validate_model(raw).ok())
            .or_else(|| secondary.and_then(|raw| self.validate_model(raw).ok()))
            .unwrap_or_else(|| self.default_model())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JevFeedbackSource {
    LocalJev,
    RegistryOpenRouter,
    RegistryTypeSafe,
    RegistryLocalGateway,
    Unconfigured,
}

impl JevFeedbackSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LocalJev => "local_jev",
            Self::RegistryOpenRouter => "registry_openrouter",
            Self::RegistryTypeSafe => "registry_typesafe",
            Self::RegistryLocalGateway => "registry_local_gateway",
            Self::Unconfigured => "unconfigured",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JevFeedbackUnavailableReason {
    LocalModelNotInstalled,
    RegistryProviderUnavailable,
    SlotUnbound,
}

impl JevFeedbackUnavailableReason {
    pub const fn message(self) -> &'static str {
        match self {
            Self::LocalModelNotInstalled => "本地 Jev 模型尚未下载",
            Self::RegistryProviderUnavailable => {
                "统一供应商账本中的加工反馈槽位已停用、范围失配或缺少密钥，请前往供应商账本检查"
            }
            Self::SlotUnbound => "加工反馈尚未在统一模型供应商账本绑定「加工反馈」槽位",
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
    pub configured: bool,
    pub unavailable_reason: Option<JevFeedbackUnavailableReason>,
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
            .field("configured", &self.configured)
            .field("unavailable_reason", &self.unavailable_reason)
            .finish()
    }
}

impl JevFeedbackConfig {
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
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

    // 0. 先做统一账本完整性校验（状态 3 损坏态与底层数据库错误均严格 fail-closed，绝不静默回退旧配置）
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

    // 1. 本地 Jev 模型（OneJev 1.6 / Laya）优先
    if let Some(raw) = raw_jev_model
        && let Some(local_id) = canonical_local_jev_model(raw)
        && let Some(upstream) = local_jev_upstream_model(local_id)
    {
        let installed = is_local_model_installed(local_id);
        return Ok(JevFeedbackConfig {
            enabled,
            source: JevFeedbackSource::LocalJev,
            endpoint: LOCAL_JEV_ENDPOINT.to_owned(),
            provider: "Local Jev",
            model: local_id.to_owned(),
            upstream_model: upstream.to_owned(),
            api_key: None,
            configured: installed,
            unavailable_reason: (!installed)
                .then_some(JevFeedbackUnavailableReason::LocalModelNotInstalled),
        });
    }

    // 2. 统一供应商账本 `laser_feedback` 槽位（绑定态失效时严格 fail-closed，绝不嗅探旧密钥）
    if let Some(db) = db {
        use crate::provider_registry::{
            ProviderRegistryError, SlotResolution, resolve_slot_for_outbound,
        };
        use moss_ai_protocol::catalog::resolve_slot_effective_url;
        use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily};

        let slot_res = resolve_slot_for_outbound(
            db,
            ModelSlotKind::LaserFeedback,
            forbid_self_ports,
            |p, model_id, _| {
                resolve_slot_effective_url(
                    ModelSlotKind::LaserFeedback,
                    p.protocol,
                    &p.base_url,
                    model_id,
                )
                .map_err(ProviderRegistryError::InvalidInput)
            },
        );
        match slot_res {
            Ok(SlotResolution::Unbound) => {}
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
                            configured: true,
                            unavailable_reason: None,
                        })
                    }
                    ProviderProtocolFamily::OpenRouter | ProviderProtocolFamily::TypeSafe => {
                        let origin = if target.outbound.protocol == ProviderProtocolFamily::TypeSafe
                        {
                            OfficialCloudJevOrigin::TypeSafe
                        } else {
                            OfficialCloudJevOrigin::OpenRouter
                        };
                        let source = match origin {
                            OfficialCloudJevOrigin::TypeSafe => JevFeedbackSource::RegistryTypeSafe,
                            OfficialCloudJevOrigin::OpenRouter => {
                                JevFeedbackSource::RegistryOpenRouter
                            }
                        };
                        let key = target.outbound.api_key().map(str::to_owned);
                        let valid_target =
                            origin.validate_model(&target.model_id).is_ok() && key.is_some();
                        Ok(JevFeedbackConfig {
                            enabled,
                            source,
                            endpoint: target.outbound.effective_url.clone(),
                            provider: origin.provider_label(),
                            model: target.model_id.clone(),
                            upstream_model: target.model_id,
                            api_key: if valid_target { key } else { None },
                            configured: valid_target,
                            unavailable_reason: (!valid_target).then_some(
                                JevFeedbackUnavailableReason::RegistryProviderUnavailable,
                            ),
                        })
                    }
                    ProviderProtocolFamily::OpenAiCompat
                    | ProviderProtocolFamily::DashScope
                    | ProviderProtocolFamily::GeminiNative
                    | ProviderProtocolFamily::DoubaoWs
                    | ProviderProtocolFamily::EdgeTts
                    | ProviderProtocolFamily::GptSovits
                    | ProviderProtocolFamily::Deepgram
                    | ProviderProtocolFamily::FishAudio
                    | ProviderProtocolFamily::ElevenLabs
                    | ProviderProtocolFamily::AssemblyAi => Ok(JevFeedbackConfig {
                        enabled,
                        source: JevFeedbackSource::Unconfigured,
                        endpoint: DEFAULT_JEV_ENDPOINT.to_owned(),
                        provider: "OpenRouter",
                        model: DEFAULT_JEV_MODEL.to_owned(),
                        upstream_model: DEFAULT_JEV_MODEL.to_owned(),
                        api_key: None,
                        configured: false,
                        unavailable_reason: Some(
                            JevFeedbackUnavailableReason::RegistryProviderUnavailable,
                        ),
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
                    configured: false,
                    unavailable_reason: Some(
                        JevFeedbackUnavailableReason::RegistryProviderUnavailable,
                    ),
                });
            }
        }
    }

    // 3. 槽位未绑定（或无数据库）：一律返回 Unconfigured / SlotUnbound，零外发，永不回读旧密钥或旧配置
    Ok(JevFeedbackConfig {
        enabled,
        source: JevFeedbackSource::Unconfigured,
        endpoint: DEFAULT_JEV_ENDPOINT.to_owned(),
        provider: "OpenRouter",
        model: DEFAULT_JEV_MODEL.to_owned(),
        upstream_model: DEFAULT_JEV_MODEL.to_owned(),
        api_key: None,
        configured: false,
        unavailable_reason: Some(JevFeedbackUnavailableReason::SlotUnbound),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_registry::{CreateProviderInput, create_provider, set_slot_binding};
    use moss_ai_protocol::registry::{
        KeyRequirement, ModelSlotKind, ProviderProtocolFamily, SlotBinding, SlotExtras,
    };
    use serde_json::json;

    #[test]
    fn debug_output_redacts_api_key() {
        let db = RuntimeDb::open_memory().unwrap();
        let created = create_provider(
            &db,
            CreateProviderInput {
                name: "OpenRouter 账本".into(),
                protocol: ProviderProtocolFamily::OpenRouter,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: "https://openrouter.ai/api/v1".into(),
                key_requirement: KeyRequirement::Required,
                api_key: Some("sk-or-super-secret-value".into()),
                expected_registry_revision: 0,
            },
            1_000,
        )
        .unwrap();
        let prov = created.data.record;
        set_slot_binding(
            &db,
            ModelSlotKind::LaserFeedback,
            SlotBinding::RegistryRef {
                provider_id: prov.id,
                model_id: DEFAULT_JEV_MODEL.into(),
                expected_binding_scope: prov.binding_scope,
                extras: SlotExtras::default(),
                fallback: None,
            },
            created.registry_revision,
            2_000,
        )
        .unwrap();
        let settings = json!({"jev_enabled": true}).as_object().unwrap().clone();
        let cfg = resolve_jev_feedback_config(&settings, Some(&db)).unwrap();
        assert_eq!(cfg.source, JevFeedbackSource::RegistryOpenRouter);
        assert_eq!(cfg.api_key(), Some("sk-or-super-secret-value"));
        let debug_text = format!("{cfg:?}");
        assert!(!debug_text.contains("sk-or-super-secret-value"));
        assert!(debug_text.contains("[REDACTED]"));
    }

    #[test]
    fn unbound_slot_never_sniffs_legacy_jev_or_llm_secrets() {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret("jev_api_key", "sk-or-legacy-top", 1.0)
            .unwrap();
        db.set_secret("voice.jev.profile.or_p", "sk-or-legacy-prof", 1.0)
            .unwrap();
        db.set_secret("voice.jev.profile.ts_p", "ts-legacy-prof", 1.0)
            .unwrap();
        db.set_secret("voice.llm.main", "sk-or-llm-main", 1.0)
            .unwrap();
        db.set_secret("voice.llm.profile.or", "sk-or-llm-prof", 1.0)
            .unwrap();

        let settings = json!({
            "jev_enabled": true,
            "jev_endpoint": TYPESAFE_SYSTEMONE_URL,
            "voice": {
                "builtin_models": {
                    "llm_active": "or",
                    "llm_profiles": [
                        { "id": "or", "kind": "openai", "url": "https://openrouter.ai/api/v1" }
                    ]
                },
                "builtin_jev": {
                    "active_profile": "or_p",
                    "profiles": [
                        { "id": "or_p", "url": OPENROUTER_DECISIONS_URL, "model": "typesafe/jev-1.14" },
                        { "id": "ts_p", "url": TYPESAFE_SYSTEMONE_URL, "model": "jev-latest" }
                    ]
                }
            }
        })
        .as_object()
        .unwrap()
        .clone();

        // 1) 未初始化库 + 旧密钥齐全 → Unconfigured / SlotUnbound，零密钥读取
        let cfg = resolve_jev_feedback_config(&settings, Some(&db)).unwrap();
        assert!(!cfg.configured);
        assert_eq!(cfg.source, JevFeedbackSource::Unconfigured);
        assert_eq!(cfg.api_key(), None);
        assert_eq!(
            cfg.unavailable_reason,
            Some(JevFeedbackUnavailableReason::SlotUnbound)
        );
        assert_eq!(
            cfg.unavailable_message(),
            Some("加工反馈尚未在统一模型供应商账本绑定「加工反馈」槽位")
        );

        // 2) 账本已初始化但 laser_feedback 为 Unbound → 同样 Unconfigured / SlotUnbound
        create_provider(
            &db,
            CreateProviderInput {
                name: "OpenRouter 账本".into(),
                protocol: ProviderProtocolFamily::OpenRouter,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: "https://openrouter.ai/api/v1".into(),
                key_requirement: KeyRequirement::Required,
                api_key: Some("sk-or-reg".into()),
                expected_registry_revision: 0,
            },
            1_000,
        )
        .unwrap();
        let cfg_init = resolve_jev_feedback_config(&settings, Some(&db)).unwrap();
        assert!(!cfg_init.configured);
        assert_eq!(cfg_init.source, JevFeedbackSource::Unconfigured);
        assert_eq!(cfg_init.api_key(), None);
        assert_eq!(
            cfg_init.unavailable_reason,
            Some(JevFeedbackUnavailableReason::SlotUnbound)
        );
    }

    #[test]
    fn f9_local_jev_installation_check_resolution() {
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
        assert_eq!(uninstalled.source, JevFeedbackSource::LocalJev);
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
        assert_eq!(
            OfficialCloudJevOrigin::from_url(TYPESAFE_SYSTEMONE_URL),
            Some(OfficialCloudJevOrigin::TypeSafe)
        );
        assert_eq!(
            OfficialCloudJevOrigin::from_url(OPENROUTER_DECISIONS_URL),
            Some(OfficialCloudJevOrigin::OpenRouter)
        );
        assert_eq!(
            OfficialCloudJevOrigin::from_url("https://relay.example.test/v1/systemone"),
            None
        );

        assert!(
            OfficialCloudJevOrigin::TypeSafe
                .validate_model(DEFAULT_TYPESAFE_JEV_MODEL)
                .is_ok()
        );
        assert_eq!(
            OfficialCloudJevOrigin::TypeSafe
                .validate_model(" jev-1.14_rc1 ")
                .unwrap()
                .as_str(),
            "jev-1.14_rc1"
        );
        assert!(
            OfficialCloudJevOrigin::TypeSafe
                .validate_model(&format!("jev-{}", "a".repeat(60)))
                .is_ok()
        );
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
            assert!(
                OfficialCloudJevOrigin::TypeSafe
                    .validate_model(bad)
                    .is_err(),
                "应拒绝: {bad}"
            );
        }

        assert!(
            OfficialCloudJevOrigin::TypeSafe
                .validate_model("jev-latest")
                .is_ok()
        );
        assert!(
            OfficialCloudJevOrigin::TypeSafe
                .validate_model("typesafe/jev-1.14")
                .is_err()
        );
        assert!(
            OfficialCloudJevOrigin::OpenRouter
                .validate_model("typesafe/jev-1.14")
                .is_ok()
        );
        assert!(
            OfficialCloudJevOrigin::OpenRouter
                .validate_model("jev-latest")
                .is_err()
        );
        assert_eq!(
            OfficialCloudJevOrigin::TypeSafe
                .resolve_model_or_default(Some("typesafe/jev-1.14"), Some("jev-1.15"))
                .as_str(),
            "jev-1.15"
        );
        assert_eq!(
            OfficialCloudJevOrigin::OpenRouter
                .resolve_model_or_default(Some("jev-latest"), Some("bad"))
                .as_str(),
            DEFAULT_JEV_MODEL
        );
    }
}
