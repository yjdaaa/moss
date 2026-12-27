//! 统一模型供应商账本（Provider Registry）核心存储、防误带门禁、一次性启动自动迁移与旧模型密钥清理。
//!
//! - SQLite 单一事务真源（`ai_registry_meta` / `ai_providers` / `ai_slots` + `app_secrets`）；
//! - 全仓统一三级锁序：① `registry_write_lock` → ② `RuntimeDb` → ③ `settings_store`（`draw_ai_config_lock` 已退役）；
//! - 严格三态 Fail-Closed（`Uninitialized` / `RegistryActive` / `CorruptedOrInconsistent`）；
//! - 发网前基于最终有效 URL 实时重算 `CredentialBindingScope` 并校验 `app_secrets` 范围指纹（断言 A01 / A02 / A03 / A05）。

mod auto_migrate;
mod legacy_import;
mod model_catalog_cache;
mod storage;
mod verify;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use moss_ai_protocol::capability::{CapabilityProvenance, ModelCapability, ProviderModelEntry};
use moss_ai_protocol::model_catalog::{
    ProviderModelView, PublicModelCatalog, PublicModelCatalogMeta, builtin_public_model_catalog,
};
use moss_ai_protocol::registry::{
    AuthHeaderScheme, KeyRequirement, LocalGatewayPreset, ModelProviderRecord, ModelSlotKind,
    ProviderProtocolFamily, RegistryLifecycleState, SlotBinding, SlotExtras,
};
use serde::{Deserialize, Serialize};

use crate::db::SchemaError;

pub use auto_migrate::{
    AutoMigrateOutcome, LEGACY_SETTINGS_BACKUP_FILE_NAME, auto_migrate_legacy_to_registry,
};
pub use legacy_import::{LegacyCleanupResult, LegacyVoiceProjection, cleanup_legacy_model_secrets};
pub use model_catalog_cache::{
    CachedModelCatalogEnvelope, MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS,
    MODEL_CATALOG_MAX_DOWNLOAD_BYTES, MODEL_CATALOG_MIN_VALID_ENTRIES, MODEL_CATALOG_SYNC_URL,
    ModelCatalogSyncStatus, load_cached_model_catalog_on_startup, model_catalog_cache_path,
    read_cached_model_catalog, read_model_catalog_auto_sync, read_model_catalog_sync_status,
    save_cached_model_catalog, should_run_model_catalog_auto_sync,
    touch_model_catalog_last_checked, write_model_catalog_auto_sync,
};
pub use storage::{
    create_provider, delete_provider, delete_provider_model, evaluate_registry_lifecycle,
    merge_provider_models, read_provider_record, read_registry_snapshot, reveal_provider_api_key,
    set_slot_binding, update_provider, upsert_provider_model,
};
pub use verify::{
    ResolvedSlotTarget, SlotBindingInspection, SlotResolution, VerifiedOutboundTarget,
    inspect_slot_binding, is_loopback_canonical_origin, resolve_fallback_for_outbound,
    resolve_slot_for_outbound, verify_draft_outbound_url, verify_effective_url_and_load_secret,
    verify_provider_outbound_target, verify_request_url_in_scope,
};

/// 账本变更后同步到内置语音运行态的结构化结果（docs/developer/api-contracts/ai-providers.md §3.2c，版本化热同步与撤销即阻断）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistrySyncOutcome {
    pub saved_registry_revision: u64,
    pub applied_voice_registry_revision: u64,
    /// `"not_running"` / `"pending"` / `"unchanged"` / `"hot_swapped"` / `"hot_swapped_with_revoked"` / `"restarted"` / `"echo_mode"` / `"error"`
    pub applied_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync_error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revoked_slots: Vec<String>,
}

impl RegistrySyncOutcome {
    pub fn not_running(saved_revision: u64) -> Self {
        Self {
            saved_registry_revision: saved_revision,
            applied_voice_registry_revision: saved_revision,
            applied_mode: "not_running".into(),
            last_sync_error: None,
            revoked_slots: Vec::new(),
        }
    }

    pub fn pending(saved_revision: u64, applied_revision: u64) -> Self {
        Self {
            saved_registry_revision: saved_revision,
            applied_voice_registry_revision: applied_revision,
            applied_mode: "pending".into(),
            last_sync_error: None,
            revoked_slots: Vec::new(),
        }
    }

    pub fn initial() -> Self {
        Self::not_running(0)
    }
}

/// 账本热同步抽象接口（Rank 1 定义，由 `laser-api` 锁外调用、`moss-voice-host` 在启动时注入实现，保持零反向依赖）。
pub trait RegistrySyncNotifier: Send + Sync {
    fn notify_registry_changed(&self, saved_revision: u64) -> RegistrySyncOutcome;
}

/// 语音四槽真测请求。字段已由 `laser-api` 校验完，实现方不得改绑定、不得走备用模型。
///
/// `api_key` 只在这一次请求里使用。`Debug` 不打印它。
#[derive(Clone)]
pub struct VoiceSlotProbeRequest {
    pub slot: ModelSlotKind,
    pub protocol: ProviderProtocolFamily,
    pub gateway_preset: Option<LocalGatewayPreset>,
    pub effective_url: String,
    pub api_key: Option<String>,
    pub model_id: String,
    pub extras: SlotExtras,
    pub timeout: std::time::Duration,
    pub connect_timeout: std::time::Duration,
    pub is_loopback: bool,
    pub cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl fmt::Debug for VoiceSlotProbeRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VoiceSlotProbeRequest")
            .field("slot", &self.slot)
            .field("protocol", &self.protocol)
            .field("gateway_preset", &self.gateway_preset)
            .field("effective_url", &self.effective_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "***"))
            .field("model_id", &self.model_id)
            .field("extras", &self.extras)
            .field("timeout", &self.timeout)
            .field("connect_timeout", &self.connect_timeout)
            .field("is_loopback", &self.is_loopback)
            .finish()
    }
}

/// 大模型槽位探针的结构化分段计时（毫秒，自请求发出起算）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotProbeStages {
    pub headers_ms: Option<u64>,
    pub first_reasoning_ms: Option<u64>,
    pub tool_call_ms: Option<u64>,
}

/// 调试模型测试与整链测试的结构化故障分类（闭集 12 项，完全由状态码或错误类型得出，不靠匹配中文文案）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotProbeErrorCategory {
    #[default]
    Unknown,
    Authentication,
    Authorization,
    InvalidRequest,
    RateLimit,
    Quota,
    Connectivity,
    Timeout,
    Server,
    Application,
    ContentFiltered,
    Setting,
}

impl SlotProbeErrorCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Authentication => "authentication",
            Self::Authorization => "authorization",
            Self::InvalidRequest => "invalid_request",
            Self::RateLimit => "rate_limit",
            Self::Quota => "quota",
            Self::Connectivity => "connectivity",
            Self::Timeout => "timeout",
            Self::Server => "server",
            Self::Application => "application",
            Self::ContentFiltered => "content_filtered",
            Self::Setting => "setting",
        }
    }

    pub const fn from_http_status(status: u16) -> Self {
        match status {
            401 => Self::Authentication,
            403 => Self::Authorization,
            402 => Self::Quota,
            429 => Self::RateLimit,
            408 | 504 => Self::Timeout,
            400 | 404 | 405 | 409 | 413 | 415 | 422 => Self::InvalidRequest,
            300..=399 => Self::Setting,
            500..=599 => Self::Server,
            _ => Self::Unknown,
        }
    }
}

/// 语音四槽真测成功结果。`audio_data_url` 仅 `voice_tts` 可能有值，且不得含密钥。
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceSlotProbeResult {
    pub http_status: Option<u16>,
    pub elapsed_ms: u64,
    pub message: String,
    pub warning: Option<String>,
    pub audio_data_url: Option<String>,
    pub stages: Option<SlotProbeStages>,
}

/// 语音四槽真测失败。`cancelled` 为真时调用方按用户取消处理，不把文案当成上游故障。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceSlotProbeError {
    pub http_status: Option<u16>,
    pub category: SlotProbeErrorCategory,
    pub message: String,
    pub cancelled: bool,
}

impl VoiceSlotProbeError {
    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            http_status: None,
            category: SlotProbeErrorCategory::Unknown,
            message: message.into(),
            cancelled: false,
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.http_status = Some(status);
        if self.category == SlotProbeErrorCategory::Unknown {
            self.category = SlotProbeErrorCategory::from_http_status(status);
        }
        self
    }

    pub fn with_category(mut self, category: SlotProbeErrorCategory) -> Self {
        self.category = category;
        self
    }
}

/// 语音四槽真测（Rank 1 定义，`laser-api` 调用，`moss-voice-host` 实现并注入）。
///
/// 与 [`RegistrySyncNotifier`] 正交：未注入时语音槽测试不得发网。
pub trait VoiceSlotProbeRunner: Send + Sync {
    fn run(
        &self,
        request: VoiceSlotProbeRequest,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<VoiceSlotProbeResult, VoiceSlotProbeError>>
                + Send,
        >,
    >;
}

/// 当前账本元信息 schema 版本；若库中版本高于本值，强制 fail-closed（防降级误读新结构）。
pub const AI_REGISTRY_SCHEMA_VERSION: i64 = 1;

/// `app_secrets` 中账本密钥键名前缀（绝不与旧独立配置共享或混淆）。
pub const PROVIDER_SECRET_PREFIX: &str = "ai.provider.";

/// 全部 8 个正交用途槽位（按固定顺序初始化与核验）。
pub const ALL_SLOT_KINDS: [ModelSlotKind; 8] = [
    ModelSlotKind::DrawImage,
    ModelSlotKind::DrawText,
    ModelSlotKind::LaserFeedback,
    ModelSlotKind::VoiceLlm,
    ModelSlotKind::VoiceVision,
    ModelSlotKind::VoiceTts,
    ModelSlotKind::VoiceAsr,
    ModelSlotKind::VoiceJev,
];

/// 全仓统一三级锁序第 1 级（① `registry_write_lock` → ② `RuntimeDb` → ③ `settings_store`）。
pub fn registry_write_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

pub fn provider_api_key_secret_name(provider_id: &str) -> String {
    format!("{PROVIDER_SECRET_PREFIX}{provider_id}.api_key")
}

pub fn provider_binding_scope_secret_name(provider_id: &str) -> String {
    format!("{PROVIDER_SECRET_PREFIX}{provider_id}.binding_scope")
}

pub fn is_registry_secret_name(name: &str) -> bool {
    name.starts_with(PROVIDER_SECRET_PREFIX)
}

pub fn parse_slot_kind(raw: &str) -> Option<ModelSlotKind> {
    match raw.trim() {
        "draw_image" => Some(ModelSlotKind::DrawImage),
        "draw_text" => Some(ModelSlotKind::DrawText),
        "laser_feedback" => Some(ModelSlotKind::LaserFeedback),
        "voice_llm" => Some(ModelSlotKind::VoiceLlm),
        "voice_vision" => Some(ModelSlotKind::VoiceVision),
        "voice_tts" => Some(ModelSlotKind::VoiceTts),
        "voice_asr" => Some(ModelSlotKind::VoiceAsr),
        "voice_jev" => Some(ModelSlotKind::VoiceJev),
        _ => None,
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn generate_random_hex(byte_len: usize) -> Result<String, ProviderRegistryError> {
    let mut bytes = vec![0u8; byte_len];
    getrandom::fill(&mut bytes).map_err(|_| {
        ProviderRegistryError::CorruptedOrInconsistent("系统随机数生成器不可用".into())
    })?;
    Ok(hex::encode(bytes))
}

pub(crate) fn validate_api_key(raw: &str) -> Result<String, ProviderRegistryError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ProviderRegistryError::InvalidInput(
            "API Key 不能为空".into(),
        ));
    }
    if trimmed.len() > 8192 {
        return Err(ProviderRegistryError::InvalidInput(
            "API Key 长度不能超过 8192 字节".into(),
        ));
    }
    if trimmed
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(ProviderRegistryError::InvalidInput(
            "API Key 不能包含空白或控制字符".into(),
        ));
    }
    Ok(trimmed.to_owned())
}

/// 供应商账本操作与校验错误（错误文案绝不包含任何密钥明文或完整带参 URL）。
#[derive(Debug)]
pub enum ProviderRegistryError {
    RevisionConflict { current_revision: u64 },
    BindingScopeChangedRequiresKeyReset,
    ProviderInUse { slots: Vec<ModelSlotKind> },
    ProviderNotFound(String),
    ProviderLimitReached,
    InvalidInput(String),
    FallbackNotAllowed(String),
    CorruptedOrInconsistent(String),
    ProviderDisabled(String),
    SlotScopeMismatch,
    EffectiveUrlScopeMismatch,
    SecretScopeMismatch,
    SelfLoopbackPortForbidden(u16),
    MissingApiKey,
    MigrationBackupFailed(String),
    Db(SchemaError),
}

impl From<SchemaError> for ProviderRegistryError {
    fn from(err: SchemaError) -> Self {
        Self::Db(err)
    }
}

impl From<rusqlite::Error> for ProviderRegistryError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Db(SchemaError::Sql(err))
    }
}

impl ProviderRegistryError {
    pub fn status_code(&self) -> u16 {
        match self {
            Self::RevisionConflict { .. }
            | Self::ProviderInUse { .. }
            | Self::SlotScopeMismatch => 409,
            Self::ProviderNotFound(_) => 404,
            Self::EffectiveUrlScopeMismatch | Self::SecretScopeMismatch => 403,
            Self::BindingScopeChangedRequiresKeyReset
            | Self::ProviderLimitReached
            | Self::InvalidInput(_)
            | Self::FallbackNotAllowed(_)
            | Self::ProviderDisabled(_)
            | Self::SelfLoopbackPortForbidden(_)
            | Self::MissingApiKey => 400,
            Self::CorruptedOrInconsistent(_) | Self::MigrationBackupFailed(_) | Self::Db(_) => 500,
        }
    }

    pub fn error_code(&self) -> &'static str {
        match self {
            Self::RevisionConflict { .. } => "registry_revision_conflict",
            Self::BindingScopeChangedRequiresKeyReset => "binding_scope_changed_requires_key_reset",
            Self::ProviderInUse { .. } => "provider_in_use",
            Self::ProviderNotFound(_) => "provider_not_found",
            Self::ProviderLimitReached => "provider_limit_reached",
            Self::InvalidInput(_) => "invalid_input",
            Self::FallbackNotAllowed(_) => "fallback_not_allowed",
            Self::CorruptedOrInconsistent(_) => "registry_corrupted_or_inconsistent",
            Self::ProviderDisabled(_) => "provider_disabled",
            Self::SlotScopeMismatch => "slot_binding_scope_mismatch",
            Self::EffectiveUrlScopeMismatch => "effective_url_scope_mismatch",
            Self::SecretScopeMismatch => "secret_binding_scope_mismatch",
            Self::SelfLoopbackPortForbidden(_) => "self_loopback_port_forbidden",
            Self::MissingApiKey => "missing_api_key",
            Self::MigrationBackupFailed(_) => "migration_backup_failed",
            Self::Db(_) => "registry_db_error",
        }
    }

    pub fn user_message(&self) -> String {
        match self {
            Self::RevisionConflict { current_revision } => {
                format!("供应商账本已被其他窗口更新（当前版本 {current_revision}），请刷新后再提交")
            }
            Self::BindingScopeChangedRequiresKeyReset => {
                "服务协议、源站或租户路径已变化：为防旧密钥误发往新目标，请显式重填或清空 API Key"
                    .into()
            }
            Self::ProviderInUse { slots } => {
                let names: Vec<&str> = slots.iter().map(|s| s.as_str()).collect();
                format!(
                    "该供应商仍被以下业务槽位引用（{}），请先切换槽位后再删除",
                    names.join("、")
                )
            }
            Self::ProviderNotFound(id) => format!("未找到供应商：{id}"),
            Self::ProviderLimitReached => "供应商数量已达 32 条上限，请先删除不用的条目".into(),
            Self::InvalidInput(msg) => msg.clone(),
            Self::FallbackNotAllowed(msg) => msg.clone(),
            Self::CorruptedOrInconsistent(detail) => {
                format!("供应商账本状态异常，已拒绝外发请求（{detail}）")
            }
            Self::ProviderDisabled(name) => format!("供应商「{name}」已停用，已拒绝外发请求"),
            Self::SlotScopeMismatch => {
                "槽位锁定的凭据范围与供应商当前地址或路径不一致，请在设置中重新确认绑定".into()
            }
            Self::EffectiveUrlScopeMismatch => {
                "实际请求地址与供应商绑定范围不一致，已拦截外发请求".into()
            }
            Self::SecretScopeMismatch => {
                "密钥存储绑定范围与当前目标地址不一致，已拦截携带密钥外发".into()
            }
            Self::SelfLoopbackPortForbidden(port) => {
                format!("禁止将模型服务地址指向 MOSS 自身监听端口（{port}）")
            }
            Self::MissingApiKey => "该供应商缺少可用 API Key，请先在供应商账本填写密钥".into(),
            Self::MigrationBackupFailed(detail) => {
                format!("创建 settings.json 迁移前备份失败，已中止自动迁移以保留旧配置（{detail}）")
            }
            Self::Db(_) => "本机供应商账本数据库读写失败，请重启 MOSS 后重试".into(),
        }
    }
}

impl fmt::Display for ProviderRegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message())
    }
}

impl std::error::Error for ProviderRegistryError {}

/// 编辑供应商时的密钥显式动作（绝不靠空字符串隐式判断清空还是保留）。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", deny_unknown_fields)]
pub enum KeyAction {
    #[serde(rename = "keep")]
    Keep {},
    #[serde(rename = "set")]
    Set { value: String },
    #[serde(rename = "clear")]
    Clear {},
}

impl fmt::Debug for KeyAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keep {} => f.write_str("KeyAction::Keep"),
            Self::Set { .. } => f.write_str("KeyAction::Set([REDACTED])"),
            Self::Clear {} => f.write_str("KeyAction::Clear"),
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateProviderInput {
    pub name: String,
    pub protocol: ProviderProtocolFamily,
    #[serde(default)]
    pub vendor_id: Option<String>,
    #[serde(default)]
    pub region_id: Option<String>,
    #[serde(default)]
    pub gateway_preset: Option<LocalGatewayPreset>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub base_url: String,
    pub key_requirement: KeyRequirement,
    #[serde(default)]
    pub api_key: Option<String>,
    pub expected_registry_revision: u64,
}

impl fmt::Debug for CreateProviderInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateProviderInput")
            .field("name", &self.name)
            .field("protocol", &self.protocol)
            .field("vendor_id", &self.vendor_id)
            .field("region_id", &self.region_id)
            .field("gateway_preset", &self.gateway_preset)
            .field("enabled", &self.enabled)
            .field("base_url", &self.base_url)
            .field("key_requirement", &self.key_requirement)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field(
                "expected_registry_revision",
                &self.expected_registry_revision,
            )
            .finish()
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateProviderInput {
    pub name: String,
    pub protocol: ProviderProtocolFamily,
    #[serde(default)]
    pub vendor_id: Option<String>,
    #[serde(default)]
    pub region_id: Option<String>,
    #[serde(default)]
    pub gateway_preset: Option<LocalGatewayPreset>,
    pub enabled: bool,
    pub base_url: String,
    pub key_requirement: KeyRequirement,
    pub key_action: KeyAction,
    pub expected_registry_revision: u64,
}

impl fmt::Debug for UpdateProviderInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpdateProviderInput")
            .field("name", &self.name)
            .field("protocol", &self.protocol)
            .field("vendor_id", &self.vendor_id)
            .field("region_id", &self.region_id)
            .field("gateway_preset", &self.gateway_preset)
            .field("enabled", &self.enabled)
            .field("base_url", &self.base_url)
            .field("key_requirement", &self.key_requirement)
            .field("key_action", &self.key_action)
            .field(
                "expected_registry_revision",
                &self.expected_registry_revision,
            )
            .finish()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpsertProviderModelInput {
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub capability_overrides: Option<Vec<ModelCapability>>,
    pub expected_registry_revision: u64,
}

fn default_true() -> bool {
    true
}

/// 面向前端的单条供应商视图（严格不含任何明文密钥，仅含 `has_key`、`key_revision`、只读头尾提示 `key_hint` 与叠加公开能力目录后的 `models`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryProviderView {
    #[serde(flatten)]
    pub record: ModelProviderRecord,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ProviderModelView>,
    pub has_key: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_hint: Option<String>,
}

const KNOWN_KEY_HINT_PREFIXES: &[&str] = &[
    "sk-or-", "sk-proj-", "sk-sp-", "gsk_", "xai-", "AIza", "ts-", "sk-",
];

fn take_head_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

fn take_tail_chars(s: &str, count: usize) -> &str {
    if count == 0 {
        return "";
    }
    match s.char_indices().rev().nth(count - 1) {
        Some((idx, _)) => &s[idx..],
        None => s,
    }
}

/// 计算不可逆的只读密钥头尾提示（绝不返回明文、绝不暴露中间字符、豆包旧格式隐藏数字 APPID）。
pub fn compute_key_hint(protocol: ProviderProtocolFamily, raw_key: &str) -> Option<String> {
    let trimmed = raw_key.trim();
    if trimmed.is_empty() {
        return None;
    }

    if protocol == ProviderProtocolFamily::DoubaoWs
        && let Some((app_id, token)) = trimmed.split_once(':')
        && !app_id.is_empty()
        && app_id.bytes().all(|b| b.is_ascii_digit())
    {
        let token_trimmed = token.trim();
        if token_trimmed.chars().count() >= 8 {
            return Some(format!("••••{}", take_tail_chars(token_trimmed, 4)));
        }
        return Some("••••".to_owned());
    }

    let len = trimmed.chars().count();
    if len < 12 {
        return Some("••••".to_owned());
    }

    let head = match KNOWN_KEY_HINT_PREFIXES
        .iter()
        .copied()
        .filter(|prefix| trimmed.starts_with(prefix))
        .max_by_key(|prefix| prefix.len())
    {
        Some(matched) => take_head_chars(matched, 6),
        None => take_head_chars(trimmed, 4),
    };
    let head_len = head.chars().count();
    let tail4 = take_tail_chars(trimmed, 4);

    if head_len + 4 <= len / 2 {
        Some(format!("{head}••••{tail4}"))
    } else if 4 <= len / 2 {
        Some(format!("••••{tail4}"))
    } else {
        Some("••••".to_owned())
    }
}

/// 面向桌面主窗口的完整账本快照（无任何明文密钥）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistrySnapshot {
    pub schema_version: i64,
    pub initialized: bool,
    pub registry_revision: u64,
    pub lifecycle: RegistryLifecycleState,
    pub model_catalog_meta: PublicModelCatalogMeta,
    pub providers: Vec<RegistryProviderView>,
    pub slots: BTreeMap<String, SlotBinding>,
}

fn builtin_public_model_catalog_arc() -> &'static Arc<PublicModelCatalog> {
    static BUILTIN_ARC: OnceLock<Arc<PublicModelCatalog>> = OnceLock::new();
    BUILTIN_ARC.get_or_init(|| Arc::new(builtin_public_model_catalog().clone()))
}

fn synced_public_model_catalog_slot() -> &'static RwLock<Option<Arc<PublicModelCatalog>>> {
    static SYNCED_SLOT: OnceLock<RwLock<Option<Arc<PublicModelCatalog>>>> = OnceLock::new();
    SYNCED_SLOT.get_or_init(|| RwLock::new(None))
}

fn has_valid_iso_date_prefix(raw: &str) -> bool {
    let b = raw.as_bytes();
    if b.len() < 10
        || !b[0..4].iter().all(u8::is_ascii_digit)
        || b[4] != b'-'
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || b[7] != b'-'
        || !b[8..10].iter().all(u8::is_ascii_digit)
        || raw.chars().any(char::is_control)
    {
        return false;
    }
    let month = (b[5] - b'0') * 10 + (b[6] - b'0');
    let day = (b[8] - b'0') * 10 + (b[9] - b'0');
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return false;
    }
    if b.len() > 10 && !matches!(b[10], b'T' | b' ') {
        return false;
    }
    true
}

fn is_generated_at_newer(candidate: &str, baseline: &str) -> bool {
    let cand = candidate.trim();
    let base = baseline.trim();
    if !has_valid_iso_date_prefix(cand) || !has_valid_iso_date_prefix(base) {
        return false;
    }
    cand > base
}

/// 返回当前全局活跃的公开模型能力目录（默认返回随二进制内置的 `builtin_public_model_catalog()` 快照）。
pub fn active_public_model_catalog() -> Arc<PublicModelCatalog> {
    let guard = synced_public_model_catalog_slot()
        .read()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(synced) = guard.as_ref() {
        return Arc::clone(synced);
    }
    Arc::clone(builtin_public_model_catalog_arc())
}

/// 更新或清除在线同步的公开模型能力目录（供第 2 批在线同步直接复用）：
/// 仅当同步版本 `generated_at` 新于内置快照时优先使用，否则继续用较新的内置快照。
pub fn set_synced_public_model_catalog(catalog: Option<PublicModelCatalog>) {
    let builtin_date = builtin_public_model_catalog().generated_at();
    let next = catalog.and_then(|cat| {
        if is_generated_at_newer(cat.generated_at(), builtin_date) {
            Some(Arc::new(cat))
        } else {
            None
        }
    });
    let mut guard = synced_public_model_catalog_slot()
        .write()
        .unwrap_or_else(|e| e.into_inner());
    *guard = next;
}

/// 内部元信息状态（由 `evaluate_registry_lifecycle` 返回）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryMetaState {
    pub schema_version: i64,
    pub initialized: bool,
    pub registry_revision: u64,
    pub lifecycle: RegistryLifecycleState,
}

/// 单项写入后的轻量响应载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryMutationResult<T> {
    pub registry_revision: u64,
    pub data: T,
}

pub(crate) fn validate_provider_model_display_name(
    raw: Option<&str>,
) -> Result<Option<String>, ProviderRegistryError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > 80 || trimmed.chars().any(char::is_control) {
        return Err(ProviderRegistryError::InvalidInput(
            "模型显示名不能超过 80 个字符且不能包含控制字符".into(),
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

pub(crate) fn dedupe_capabilities(items: Vec<ModelCapability>) -> Vec<ModelCapability> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

pub(crate) fn normalize_manual_model_entry(
    protocol: ProviderProtocolFamily,
    raw_model_id: &str,
    existing: Option<&ProviderModelEntry>,
    input: &UpsertProviderModelInput,
) -> Result<ProviderModelEntry, ProviderRegistryError> {
    let model_id = moss_ai_protocol::registry::validate_model_id(raw_model_id)
        .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    if protocol == ProviderProtocolFamily::GeminiNative {
        moss_ai_protocol::registry::validate_gemini_model_id(model_id)
            .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    }
    if protocol == ProviderProtocolFamily::TypeSafe {
        crate::jev_feedback::OfficialCloudJevOrigin::TypeSafe
            .validate_model(model_id)
            .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    }
    let display_name = validate_provider_model_display_name(input.display_name.as_deref())?;
    let overrides = input.capability_overrides.clone().map(dedupe_capabilities);
    if let Some(prev) = existing {
        let mut updated = prev.clone();
        if input.display_name.is_some() {
            updated.display_name = display_name;
        }
        updated.capability_overrides = overrides;
        return Ok(updated);
    }
    let inferred = moss_ai_protocol::capability::infer_from_model_id(model_id);
    Ok(ProviderModelEntry {
        id: model_id.to_owned(),
        display_name,
        source: moss_ai_protocol::capability::ProviderModelSource::Manual,
        detected_capabilities: inferred.capabilities,
        supported_endpoints: inferred.endpoints,
        provenance: if inferred.provenance == CapabilityProvenance::Unknown {
            CapabilityProvenance::Unknown
        } else {
            inferred.provenance
        },
        capability_overrides: overrides,
    })
}

pub(crate) fn validate_and_normalize_slot_extras(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    mut extras: SlotExtras,
) -> Result<SlotExtras, ProviderRegistryError> {
    if let Some(speed) = extras.speed
        && (!speed.is_finite() || !(0.25..=4.0).contains(&speed))
    {
        return Err(ProviderRegistryError::InvalidInput(
            "语速必须在 0.25 到 4.0 之间".into(),
        ));
    }
    let max_voice_chars = if protocol == ProviderProtocolFamily::GptSovits {
        512
    } else {
        120
    };
    if let Some(voice) = extras.voice.as_deref()
        && (voice.trim().is_empty()
            || voice.chars().count() > max_voice_chars
            || voice.chars().any(char::is_control))
    {
        return Err(ProviderRegistryError::InvalidInput(
            "音色名称无效或过长".into(),
        ));
    }
    let normalized_prompt = moss_ai_protocol::registry::validate_slot_prompt_text(
        slot,
        protocol,
        extras.prompt_text.as_deref(),
    )
    .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?
    .map(str::to_owned);
    extras.prompt_text = normalized_prompt;
    if let Some(edit_id) = extras.edit_model_id.as_deref() {
        if slot != ModelSlotKind::DrawImage {
            return Err(ProviderRegistryError::InvalidInput(
                "仅 draw_image 槽位允许设置 edit_model_id".into(),
            ));
        }
        let valid = moss_ai_protocol::registry::validate_model_id(edit_id)
            .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
        if protocol == ProviderProtocolFamily::GeminiNative {
            moss_ai_protocol::registry::validate_gemini_model_id(valid)
                .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
        }
    }
    if let Some(dialect) = extras.image_dialect {
        if slot != ModelSlotKind::DrawImage {
            return Err(ProviderRegistryError::InvalidInput(
                "仅 draw_image 槽位允许设置 image_dialect".into(),
            ));
        }
        use moss_ai_protocol::registry::ImageApiDialect;
        match (protocol, dialect) {
            (_, ImageApiDialect::Auto) => {}
            (
                ProviderProtocolFamily::OpenRouter
                | ProviderProtocolFamily::OpenAiCompat
                | ProviderProtocolFamily::LocalGateway,
                ImageApiDialect::ImagesEndpoint | ImageApiDialect::ChatMultimodal,
            ) => {}
            (ProviderProtocolFamily::DashScope, _) => {
                return Err(ProviderRegistryError::InvalidInput(
                    "阿里云百炼按确切模型版本自动分流，请将生图方言保持为「自动」".into(),
                ));
            }
            (ProviderProtocolFamily::GeminiNative, _) => {
                return Err(ProviderRegistryError::InvalidInput(
                    "Google Gemini 原生协议固定使用 :generateContent，请将生图方言保持为「自动」"
                        .into(),
                ));
            }
            (ProviderProtocolFamily::TypeSafe, _) => {
                return Err(ProviderRegistryError::InvalidInput(
                    "TypeSafe 直连协议仅支持 Jev 决策接口，不支持生图槽位".into(),
                ));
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
            ) => {
                return Err(ProviderRegistryError::InvalidInput(
                    "语音专用协议仅支持语音槽位，不支持生图槽位".into(),
                ));
            }
            (_, ImageApiDialect::AsyncTask) => {
                return Err(ProviderRegistryError::InvalidInput(
                    "当前协议族不支持异步任务生图方言，请设为「自动」、标准生图或 Chat 多模态"
                        .into(),
                ));
            }
        }
    }
    Ok(extras)
}

pub(crate) fn validate_slot_extras(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    extras: &SlotExtras,
) -> Result<(), ProviderRegistryError> {
    validate_and_normalize_slot_extras(slot, protocol, extras.clone()).map(|_| ())
}

pub(crate) fn parse_protocol(raw: &str) -> Result<ProviderProtocolFamily, ProviderRegistryError> {
    serde_json::from_value(serde_json::Value::String(raw.to_owned()))
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent(format!("未知协议族值: {raw}")))
}

pub(crate) fn parse_gateway_preset(
    raw: Option<&str>,
) -> Result<Option<LocalGatewayPreset>, ProviderRegistryError> {
    raw.map(|s| {
        serde_json::from_value(serde_json::Value::String(s.to_owned())).map_err(|_| {
            ProviderRegistryError::CorruptedOrInconsistent(format!("未知本机网关预设: {s}"))
        })
    })
    .transpose()
}

pub(crate) fn parse_key_requirement(raw: &str) -> Result<KeyRequirement, ProviderRegistryError> {
    serde_json::from_value(serde_json::Value::String(raw.to_owned())).map_err(|_| {
        ProviderRegistryError::CorruptedOrInconsistent(format!("未知密钥要求值: {raw}"))
    })
}

pub(crate) fn parse_auth_header_scheme(
    raw: &str,
) -> Result<AuthHeaderScheme, ProviderRegistryError> {
    serde_json::from_value(serde_json::Value::String(raw.to_owned())).map_err(|_| {
        ProviderRegistryError::CorruptedOrInconsistent(format!("未知鉴权头方案值: {raw}"))
    })
}

pub(crate) fn serialize_enum_str<T: Serialize>(val: &T) -> Result<String, ProviderRegistryError> {
    serde_json::to_value(val)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .ok_or_else(|| ProviderRegistryError::CorruptedOrInconsistent("枚举序列化失败".into()))
}
