//! SQLite 单一事务真源读写、三态 Fail-Closed 校验、写入时绑定范围围栏与模型目录原子合并。

use std::collections::{BTreeMap, HashSet};

use moss_ai_protocol::capability::{ProviderModelEntry, merge_model_catalog};
use moss_ai_protocol::catalog::{
    infer_vendor_and_region, requires_no_token_plan_for, validate_slot_admission,
    validate_vendor_region_for_provider,
};
use moss_ai_protocol::model_catalog::{PublicModelCatalog, enrich_provider_model_for_view};
use moss_ai_protocol::registry::{
    CredentialBindingScope, KeyRequirement, LocalGatewayPreset, MAX_MODELS_PER_PROVIDER,
    MAX_PROVIDERS, ModelProviderRecord, ModelSlotKind, ProviderProtocolFamily,
    RegistryLifecycleState, SlotBinding, validate_model_id, validate_provider_id,
    validate_provider_name,
};
use moss_ai_protocol::url::compute_binding_scope;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use crate::db::RuntimeDb;

use super::verify::validate_protocol_origin_policy;
use super::{
    AI_REGISTRY_SCHEMA_VERSION, ALL_SLOT_KINDS, CreateProviderInput, KeyAction,
    PROVIDER_SECRET_PREFIX, ProviderRegistryError, RegistryMetaState, RegistryMutationResult,
    RegistryProviderView, RegistrySnapshot, UpdateProviderInput, UpsertProviderModelInput,
    active_public_model_catalog, compute_key_hint, generate_random_hex,
    normalize_manual_model_entry, parse_auth_header_scheme, parse_gateway_preset,
    parse_key_requirement, parse_protocol, parse_slot_kind, provider_api_key_secret_name,
    provider_binding_scope_secret_name, serialize_enum_str, validate_and_normalize_slot_extras,
    validate_api_key,
};

pub(crate) fn begin_immediate(db: &RuntimeDb) -> Result<Transaction<'_>, ProviderRegistryError> {
    Ok(Transaction::new_unchecked(
        &db.connection,
        TransactionBehavior::Immediate,
    )?)
}

fn secret_now(now_ms: u64) -> f64 {
    now_ms as f64 / 1000.0
}

fn read_meta_row(conn: &rusqlite::Connection) -> Result<(i64, bool, u64), ProviderRegistryError> {
    let row: Option<(i64, i64, i64)> = conn
        .query_row(
            "SELECT schema_version, initialized, registry_revision FROM ai_registry_meta WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| {
            ProviderRegistryError::CorruptedOrInconsistent(format!("账本元信息表不可读: {e}"))
        })?;
    let Some((schema_version, initialized, revision)) = row else {
        return Err(ProviderRegistryError::CorruptedOrInconsistent(
            "账本元信息记录缺失".into(),
        ));
    };
    if schema_version != AI_REGISTRY_SCHEMA_VERSION {
        return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
            "账本 schema 版本不受支持（当前程序支持 v{AI_REGISTRY_SCHEMA_VERSION}，库中为 v{schema_version}）"
        )));
    }
    if !(initialized == 0 || initialized == 1) || revision < 0 {
        return Err(ProviderRegistryError::CorruptedOrInconsistent(
            "账本元信息字段越界".into(),
        ));
    }
    Ok((schema_version, initialized == 1, revision as u64))
}

fn load_all_providers_conn(
    conn: &rusqlite::Connection,
) -> Result<Vec<ModelProviderRecord>, ProviderRegistryError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, name, protocol, vendor_id, region_id, gateway_preset, enabled, base_url,
                    binding_scope_json, key_requirement, auth_header_scheme, key_revision,
                    models_json, created_at_ms, updated_at_ms
             FROM ai_providers
             ORDER BY created_at_ms ASC, id ASC",
        )
        .map_err(|e| {
            ProviderRegistryError::CorruptedOrInconsistent(format!("供应商表不可读: {e}"))
        })?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, String>(9)?,
                row.get::<_, String>(10)?,
                row.get::<_, i64>(11)?,
                row.get::<_, String>(12)?,
                row.get::<_, i64>(13)?,
                row.get::<_, i64>(14)?,
            ))
        })
        .map_err(|e| {
            ProviderRegistryError::CorruptedOrInconsistent(format!("读取供应商列表失败: {e}"))
        })?;

    let mut out = Vec::new();
    for item in rows {
        let (
            id,
            name,
            protocol_raw,
            vendor_id,
            region_id,
            preset_raw,
            enabled_i,
            base_url,
            scope_json,
            key_req_raw,
            auth_raw,
            key_rev,
            models_json,
            created_at,
            updated_at,
        ) = item.map_err(|e| {
            ProviderRegistryError::CorruptedOrInconsistent(format!("供应商行读取损坏: {e}"))
        })?;
        validate_provider_id(&id).map_err(|e| {
            ProviderRegistryError::CorruptedOrInconsistent(format!("供应商 ID 损坏: {e}"))
        })?;
        let protocol = parse_protocol(&protocol_raw)?;
        let gateway_preset = parse_gateway_preset(preset_raw.as_deref())?;
        let key_requirement = parse_key_requirement(&key_req_raw)?;
        let auth_header_scheme = parse_auth_header_scheme(&auth_raw)?;
        if !(enabled_i == 0 || enabled_i == 1) || key_rev < 0 || created_at < 0 || updated_at < 0 {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                "供应商 {id} 状态或修订号损坏"
            )));
        }
        let binding_scope: CredentialBindingScope =
            serde_json::from_str(&scope_json).map_err(|_| {
                ProviderRegistryError::CorruptedOrInconsistent(format!(
                    "供应商 {id} 绑定范围 JSON 损坏"
                ))
            })?;
        let models: Vec<ProviderModelEntry> = serde_json::from_str(&models_json).map_err(|_| {
            ProviderRegistryError::CorruptedOrInconsistent(format!(
                "供应商 {id} 模型目录 JSON 损坏"
            ))
        })?;
        out.push(ModelProviderRecord {
            id,
            name,
            protocol,
            vendor_id,
            region_id,
            gateway_preset,
            enabled: enabled_i == 1,
            base_url,
            binding_scope,
            key_requirement,
            auth_header_scheme,
            key_revision: key_rev as u64,
            models,
            created_at_ms: created_at as u64,
            updated_at_ms: updated_at as u64,
        });
    }
    Ok(out)
}

fn load_all_slots_conn(
    conn: &rusqlite::Connection,
) -> Result<BTreeMap<ModelSlotKind, SlotBinding>, ProviderRegistryError> {
    let mut stmt = conn
        .prepare("SELECT slot_kind, binding_json FROM ai_slots")
        .map_err(|e| {
            ProviderRegistryError::CorruptedOrInconsistent(format!("槽位表不可读: {e}"))
        })?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| {
            ProviderRegistryError::CorruptedOrInconsistent(format!("读取槽位表失败: {e}"))
        })?;
    let mut map = BTreeMap::new();
    for item in rows {
        let (kind_raw, binding_json) = item.map_err(|e| {
            ProviderRegistryError::CorruptedOrInconsistent(format!("槽位行读取损坏: {e}"))
        })?;
        let Some(kind) = parse_slot_kind(&kind_raw) else {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                "槽位表包含未知槽位名: {kind_raw}"
            )));
        };
        let binding: SlotBinding = serde_json::from_str(&binding_json).map_err(|_| {
            ProviderRegistryError::CorruptedOrInconsistent(format!(
                "槽位 {kind_raw} 绑定 JSON 损坏"
            ))
        })?;
        map.insert(kind, binding);
    }
    Ok(map)
}

fn list_registry_secret_names_conn(
    conn: &rusqlite::Connection,
) -> Result<Vec<String>, ProviderRegistryError> {
    let pattern = format!("{PROVIDER_SECRET_PREFIX}%");
    let mut stmt = conn
        .prepare("SELECT name FROM app_secrets WHERE name LIKE ?1")
        .map_err(|e| {
            ProviderRegistryError::CorruptedOrInconsistent(format!("密钥表不可读: {e}"))
        })?;
    let rows = stmt
        .query_map([pattern], |r| r.get::<_, String>(0))
        .map_err(|e| {
            ProviderRegistryError::CorruptedOrInconsistent(format!("读取账本密钥索引失败: {e}"))
        })?;
    let mut names = Vec::new();
    for row in rows {
        names.push(row.map_err(|e| {
            ProviderRegistryError::CorruptedOrInconsistent(format!("读取账本密钥名失败: {e}"))
        })?);
    }
    Ok(names)
}

fn get_secret_conn(
    conn: &rusqlite::Connection,
    name: &str,
) -> Result<Option<String>, ProviderRegistryError> {
    Ok(conn
        .query_row(
            "SELECT value FROM app_secrets WHERE name = ?1",
            [name],
            |r| r.get(0),
        )
        .optional()?)
}

fn upsert_secret_tx(
    tx: &Transaction<'_>,
    name: &str,
    value: &str,
    now_secs: f64,
) -> Result<(), ProviderRegistryError> {
    tx.execute(
        "INSERT INTO app_secrets(name, value, updated_at) VALUES(?1, ?2, ?3)
         ON CONFLICT(name) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![name, value, now_secs],
    )?;
    Ok(())
}

fn delete_secret_tx(tx: &Transaction<'_>, name: &str) -> Result<(), ProviderRegistryError> {
    tx.execute("DELETE FROM app_secrets WHERE name = ?1", [name])?;
    Ok(())
}

/// 严格三态 Fail-Closed 校验（A03 核心）：
/// 1. 未初始化时若存在孤儿 `ai.provider.*` 密钥、供应商行或槽位行 → `CorruptedOrInconsistent`；
/// 2. 已初始化时若缺少任一槽位行、JSON 损坏、悬空 `provider_id`、`ai.provider.*` 孤儿密钥或缺少对应绑定范围指纹 → `CorruptedOrInconsistent`；
/// 3. 已初始化且校验全部通过 → 一律返回 `RegistryActive`。
pub fn evaluate_registry_lifecycle(
    db: &RuntimeDb,
) -> Result<RegistryMetaState, ProviderRegistryError> {
    evaluate_registry_lifecycle_conn(&db.connection)
}

pub(crate) fn evaluate_registry_lifecycle_conn(
    conn: &rusqlite::Connection,
) -> Result<RegistryMetaState, ProviderRegistryError> {
    let (schema_version, initialized, registry_revision) = read_meta_row(conn)?;
    let providers = load_all_providers_conn(conn)?;
    let slots = load_all_slots_conn(conn)?;
    let secret_names = list_registry_secret_names_conn(conn)?;

    if !initialized {
        if registry_revision != 0 {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(
                "账本未初始化但修订号不为零".into(),
            ));
        }
        if !providers.is_empty() || !slots.is_empty() || !secret_names.is_empty() {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(
                "检测到未初始化账本却残留供应商记录或 ai.provider.* 密钥".into(),
            ));
        }
        return Ok(RegistryMetaState {
            schema_version,
            initialized: false,
            registry_revision,
            lifecycle: RegistryLifecycleState::Uninitialized,
        });
    }

    // 已初始化：必须具备全部 8 个显式槽位，杜绝静默缺省回退旧独立配置
    for kind in ALL_SLOT_KINDS {
        if !slots.contains_key(&kind) {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                "已初始化账本缺少槽位记录: {}",
                kind.as_str()
            )));
        }
    }

    let provider_ids: HashSet<&str> = providers.iter().map(|p| p.id.as_str()).collect();
    // 校验所有供应商基础地址派生出的 binding_scope 与落盘字段一致，并复核源站策略（防篡改单列）
    for p in &providers {
        let recomputed = compute_binding_scope(p.protocol, &p.base_url).map_err(|_| {
            ProviderRegistryError::CorruptedOrInconsistent(format!(
                "供应商 {} 的 base_url 无法通过规范化校验",
                p.id
            ))
        })?;
        validate_protocol_origin_policy(p.protocol, &recomputed, &p.base_url).map_err(
            |reason| {
                ProviderRegistryError::CorruptedOrInconsistent(format!(
                    "供应商 {}（{}）源站策略校验失败：{reason}",
                    p.id,
                    p.protocol.as_str()
                ))
            },
        )?;
        if recomputed != p.binding_scope {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                "供应商 {} 的 base_url 与落盘 binding_scope 不一致",
                p.id
            )));
        }
    }

    // 校验所有槽位引用不悬空
    for (slot_kind, binding) in &slots {
        if let SlotBinding::RegistryRef {
            provider_id,
            fallback,
            ..
        } = binding
        {
            if !provider_ids.contains(provider_id.as_str()) {
                return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                    "槽位 {} 引用了不存在的供应商 {provider_id}",
                    slot_kind.as_str()
                )));
            }
            if let Some(fb) = fallback
                && !provider_ids.contains(fb.provider_id.as_str())
            {
                return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                    "槽位 {} 备用引用了不存在的供应商 {}",
                    slot_kind.as_str(),
                    fb.provider_id
                )));
            }
        }
    }

    // 校验 app_secrets 中全部 ai.provider.* 键均归属有效供应商，且 .api_key 与 .binding_scope 成对一致
    let mut key_owners = std::collections::HashSet::new();
    let mut scope_owners = std::collections::HashSet::new();
    for secret_name in &secret_names {
        let rest = secret_name
            .strip_prefix(PROVIDER_SECRET_PREFIX)
            .unwrap_or("");
        if let Some(pid) = rest.strip_suffix(".api_key") {
            if !provider_ids.contains(pid) {
                return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                    "存在孤儿账本密钥键名（供应商 {pid} 已不存在）"
                )));
            }
            key_owners.insert(pid.to_owned());
        } else if let Some(pid) = rest.strip_suffix(".binding_scope") {
            if !provider_ids.contains(pid) {
                return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                    "存在孤儿账本范围指纹键名（供应商 {pid} 已不存在）"
                )));
            }
            scope_owners.insert(pid.to_owned());
        } else {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                "存在格式异常的账本密钥键名: {secret_name}"
            )));
        }
    }
    for pid in &key_owners {
        if providers
            .iter()
            .find(|p| p.id == *pid)
            .is_some_and(|p| p.protocol == ProviderProtocolFamily::EdgeTts)
        {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                "免密协议供应商 {pid}（edge_tts）不应存在存储密钥"
            )));
        }
        if !scope_owners.contains(pid) {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                "供应商 {pid} 存在密钥但缺少绑定范围指纹"
            )));
        }
        let raw_key =
            get_secret_conn(conn, &provider_api_key_secret_name(pid))?.ok_or_else(|| {
                ProviderRegistryError::CorruptedOrInconsistent(format!("供应商 {pid} 密钥记录缺失"))
            })?;
        validate_api_key(&raw_key).map_err(|_| {
            ProviderRegistryError::CorruptedOrInconsistent(format!(
                "供应商 {pid} 密钥内容已损坏（为空或含非法字符）"
            ))
        })?;
    }
    for pid in &scope_owners {
        if !key_owners.contains(pid) {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                "供应商 {pid} 存在孤儿绑定范围指纹但缺少对应密钥"
            )));
        }
        let raw_scope = get_secret_conn(conn, &provider_binding_scope_secret_name(pid))?
            .ok_or_else(|| {
                ProviderRegistryError::CorruptedOrInconsistent(format!(
                    "供应商 {pid} 绑定范围指纹缺失"
                ))
            })?;
        let stored_scope: CredentialBindingScope =
            serde_json::from_str(&raw_scope).map_err(|_| {
                ProviderRegistryError::CorruptedOrInconsistent(format!(
                    "供应商 {pid} 绑定范围指纹 JSON 已损坏"
                ))
            })?;
        let expected_scope = providers
            .iter()
            .find(|p| p.id == *pid)
            .map(|p| &p.binding_scope);
        if expected_scope != Some(&stored_scope) {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                "供应商 {pid} 密钥绑定范围指纹与账本记录不一致"
            )));
        }
    }

    Ok(RegistryMetaState {
        schema_version,
        initialized: true,
        registry_revision,
        lifecycle: RegistryLifecycleState::RegistryActive,
    })
}

pub(crate) fn ensure_initialized_slots_tx(
    tx: &Transaction<'_>,
    now_ms: u64,
) -> Result<(), ProviderRegistryError> {
    let unbound_json = serde_json::to_string(&SlotBinding::Unbound {})
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("序列化默认槽位失败".into()))?;
    for kind in ALL_SLOT_KINDS {
        tx.execute(
            "INSERT OR IGNORE INTO ai_slots(slot_kind, binding_json, updated_at_ms) VALUES(?1, ?2, ?3)",
            params![kind.as_str(), unbound_json, now_ms as i64],
        )?;
    }
    Ok(())
}

pub(crate) fn bump_revision_tx(
    tx: &Transaction<'_>,
    expected_revision: u64,
    now_ms: u64,
) -> Result<u64, ProviderRegistryError> {
    let (_, _, current) = read_meta_row(tx)?;
    if current != expected_revision {
        return Err(ProviderRegistryError::RevisionConflict {
            current_revision: current,
        });
    }
    let next = current
        .checked_add(1)
        .ok_or_else(|| ProviderRegistryError::CorruptedOrInconsistent("账本修订号溢出".into()))?;
    tx.execute(
        "UPDATE ai_registry_meta SET initialized = 1, registry_revision = ?1, updated_at_ms = ?2 WHERE id = 1",
        params![next as i64, now_ms as i64],
    )?;
    ensure_initialized_slots_tx(tx, now_ms)?;
    Ok(next)
}

fn validate_provider_fields(
    name: &str,
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
    key_requirement: KeyRequirement,
) -> Result<
    (
        String,
        Option<LocalGatewayPreset>,
        String,
        CredentialBindingScope,
    ),
    ProviderRegistryError,
> {
    validate_provider_name(name).map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    let trimmed_name = name.trim().to_owned();
    let trimmed_url = base_url.trim().trim_end_matches('/').to_owned();
    let scope = compute_binding_scope(protocol, &trimmed_url)
        .map_err(|e| ProviderRegistryError::InvalidInput(e.to_string()))?;
    validate_protocol_origin_policy(protocol, &scope, &trimmed_url)
        .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;

    let effective_preset = match protocol {
        ProviderProtocolFamily::LocalGateway => {
            Some(gateway_preset.unwrap_or(LocalGatewayPreset::CustomLoopback))
        }
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::TypeSafe
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::GeminiNative
        | ProviderProtocolFamily::DoubaoWs
        | ProviderProtocolFamily::EdgeTts
        | ProviderProtocolFamily::GptSovits
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::FishAudio
        | ProviderProtocolFamily::ElevenLabs
        | ProviderProtocolFamily::AssemblyAi => {
            if gateway_preset.is_some() {
                return Err(ProviderRegistryError::InvalidInput(
                    "仅 local_gateway 协议族允许设置 gateway_preset".into(),
                ));
            }
            None
        }
    };

    if key_requirement == KeyRequirement::Optional && !protocol.allows_optional_key() {
        return Err(ProviderRegistryError::InvalidInput(
            "当前协议族要求填写 API Key，仅本机网关（local_gateway）、微软 Edge（edge_tts）与自建声音克隆（gpt_sovits）允许免密模式（optional）"
                .into(),
        ));
    }
    if protocol == ProviderProtocolFamily::EdgeTts && key_requirement != KeyRequirement::Optional {
        return Err(ProviderRegistryError::InvalidInput(
            "微软 Edge 在线朗读为免密协议，key_requirement 必须为 optional".into(),
        ));
    }

    Ok((trimmed_name, effective_preset, trimmed_url, scope))
}

fn build_provider_view_conn(
    conn: &rusqlite::Connection,
    mut record: ModelProviderRecord,
    catalog: &PublicModelCatalog,
) -> Result<RegistryProviderView, ProviderRegistryError> {
    let key_hint = match get_secret_conn(conn, &provider_api_key_secret_name(&record.id))? {
        Some(secret) => compute_key_hint(record.protocol, &secret),
        None => None,
    };
    let has_key = key_hint.is_some();
    let raw_models = std::mem::take(&mut record.models);
    let models = raw_models
        .iter()
        .map(|entry| {
            enrich_provider_model_for_view(
                entry,
                record.protocol,
                record.gateway_preset,
                record.vendor_id.as_deref(),
                catalog,
            )
        })
        .collect();
    Ok(RegistryProviderView {
        record,
        models,
        has_key,
        key_hint,
    })
}

/// 读取单条供应商记录（仅内部或只读校验使用）。
pub fn read_provider_record(
    db: &RuntimeDb,
    provider_id: &str,
) -> Result<Option<ModelProviderRecord>, ProviderRegistryError> {
    validate_provider_id(provider_id).map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    let all = load_all_providers_conn(&db.connection)?;
    Ok(all.into_iter().find(|p| p.id == provider_id))
}

/// 读取某家供应商已存的完整密钥，只供桌面主窗口在用户点击“显示密钥”时调用；快照与其他只读出口仍不含明文。
pub fn reveal_provider_api_key(
    db: &RuntimeDb,
    provider_id: &str,
) -> Result<String, ProviderRegistryError> {
    if read_provider_record(db, provider_id)?.is_none() {
        return Err(ProviderRegistryError::ProviderNotFound(
            provider_id.to_owned(),
        ));
    }
    let (api_key, _) = read_provider_secret_and_scope(db, provider_id)?;
    api_key.ok_or(ProviderRegistryError::MissingApiKey)
}

/// 读取面向桌面主窗口的完整账本快照（零密钥明文，仅在已存密钥时附带只读头尾提示 `key_hint`，并在视图层动态叠加公开模型能力目录）。
pub fn read_registry_snapshot(db: &RuntimeDb) -> Result<RegistrySnapshot, ProviderRegistryError> {
    let meta = evaluate_registry_lifecycle(db)?;
    let catalog = active_public_model_catalog();
    let providers_raw = load_all_providers_conn(&db.connection)?;
    let mut providers = Vec::with_capacity(providers_raw.len());
    for record in providers_raw {
        providers.push(build_provider_view_conn(&db.connection, record, &catalog)?);
    }
    let slots_raw = load_all_slots_conn(&db.connection)?;
    let mut slots = BTreeMap::new();
    for kind in ALL_SLOT_KINDS {
        let binding = slots_raw
            .get(&kind)
            .cloned()
            .unwrap_or(SlotBinding::Unbound {});
        slots.insert(kind.as_str().to_owned(), binding);
    }
    Ok(RegistrySnapshot {
        schema_version: meta.schema_version,
        initialized: meta.initialized,
        registry_revision: meta.registry_revision,
        lifecycle: meta.lifecycle,
        model_catalog_meta: catalog.meta(),
        providers,
        slots,
    })
}

fn resolve_vendor_and_region_for_create(
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
    vendor_id: Option<String>,
    region_id: Option<String>,
) -> Result<(Option<String>, Option<String>), ProviderRegistryError> {
    match (vendor_id, region_id) {
        (Some(vid), rid) => {
            validate_vendor_region_for_provider(&vid, rid.as_deref(), protocol, base_url)
                .map_err(ProviderRegistryError::InvalidInput)?;
            Ok((Some(vid), rid))
        }
        (None, Some(_)) => Err(ProviderRegistryError::InvalidInput(
            "指定 region_id 时必须同时指定 vendor_id".into(),
        )),
        (None, None) => {
            let (vid, rid) = infer_vendor_and_region(protocol, gateway_preset, base_url);
            Ok((vid.map(str::to_owned), rid.map(str::to_owned)))
        }
    }
}

fn resolve_vendor_and_region_for_update(
    prev: &ModelProviderRecord,
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
    vendor_id: Option<String>,
    region_id: Option<String>,
) -> Result<(Option<String>, Option<String>), ProviderRegistryError> {
    match (vendor_id, region_id) {
        (Some(vid), rid) => {
            validate_vendor_region_for_provider(&vid, rid.as_deref(), protocol, base_url)
                .map_err(ProviderRegistryError::InvalidInput)?;
            Ok((Some(vid), rid))
        }
        (None, Some(_)) => Err(ProviderRegistryError::InvalidInput(
            "指定 region_id 时必须同时指定 vendor_id".into(),
        )),
        (None, None) => {
            let endpoint_changed = base_url != prev.base_url
                || protocol != prev.protocol
                || gateway_preset != prev.gateway_preset;
            if endpoint_changed || prev.vendor_id.is_none() {
                let (vid, rid) = infer_vendor_and_region(protocol, gateway_preset, base_url);
                Ok((vid.map(str::to_owned), rid.map(str::to_owned)))
            } else {
                Ok((prev.vendor_id.clone(), prev.region_id.clone()))
            }
        }
    }
}

/// 在单次 SQLite `BEGIN IMMEDIATE` 事务内新建供应商并同步写入密钥与绑定范围指纹。
pub fn create_provider(
    db: &RuntimeDb,
    input: CreateProviderInput,
    now_ms: u64,
) -> Result<RegistryMutationResult<RegistryProviderView>, ProviderRegistryError> {
    let (name, gateway_preset, base_url, scope) = validate_provider_fields(
        &input.name,
        input.protocol,
        input.gateway_preset,
        &input.base_url,
        input.key_requirement,
    )?;
    let (vendor_id, region_id) = resolve_vendor_and_region_for_create(
        input.protocol,
        gateway_preset,
        &base_url,
        input.vendor_id,
        input.region_id,
    )?;
    let cleaned_key = match input.api_key.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(validate_api_key(raw)?),
        _ => None,
    };
    if input.protocol == ProviderProtocolFamily::EdgeTts && cleaned_key.is_some() {
        return Err(ProviderRegistryError::InvalidInput(
            "微软 Edge 在线朗读为免密协议，不支持保存 API Key".into(),
        ));
    }

    let tx = begin_immediate(db)?;
    let _ = evaluate_registry_lifecycle_conn(&tx)?;
    let count: i64 = tx.query_row("SELECT COUNT(*) FROM ai_providers", [], |r| r.get(0))?;
    if count as usize >= MAX_PROVIDERS {
        return Err(ProviderRegistryError::ProviderLimitReached);
    }

    let id = format!("prov_{}", generate_random_hex(8)?);
    let auth_header_scheme = input.protocol.auth_header_scheme();
    let key_revision = u64::from(cleaned_key.is_some());
    let scope_json = serde_json::to_string(&scope)
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("绑定范围序列化失败".into()))?;
    let protocol_str = serialize_enum_str(&input.protocol)?;
    let preset_str = gateway_preset
        .as_ref()
        .map(serialize_enum_str)
        .transpose()?;
    let key_req_str = serialize_enum_str(&input.key_requirement)?;
    let auth_str = serialize_enum_str(&auth_header_scheme)?;

    let next_revision = bump_revision_tx(&tx, input.expected_registry_revision, now_ms)?;
    tx.execute(
        "INSERT INTO ai_providers(
             id, name, protocol, vendor_id, region_id, gateway_preset, enabled, base_url,
             binding_scope_json, key_requirement, auth_header_scheme, key_revision, models_json,
             created_at_ms, updated_at_ms
         ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, '[]', ?13, ?13)",
        params![
            id,
            name,
            protocol_str,
            vendor_id,
            region_id,
            preset_str,
            i64::from(input.enabled),
            base_url,
            scope_json,
            key_req_str,
            auth_str,
            key_revision as i64,
            now_ms as i64,
        ],
    )?;

    if let Some(ref key) = cleaned_key {
        let now_secs = secret_now(now_ms);
        upsert_secret_tx(&tx, &provider_api_key_secret_name(&id), key, now_secs)?;
        upsert_secret_tx(
            &tx,
            &provider_binding_scope_secret_name(&id),
            &scope_json,
            now_secs,
        )?;
    }

    let record = ModelProviderRecord {
        id,
        name,
        protocol: input.protocol,
        vendor_id,
        region_id,
        gateway_preset,
        enabled: input.enabled,
        base_url,
        binding_scope: scope,
        key_requirement: input.key_requirement,
        auth_header_scheme,
        key_revision,
        models: Vec::new(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    };
    let catalog = active_public_model_catalog();
    let view = build_provider_view_conn(&tx, record, &catalog)?;
    tx.commit()?;
    Ok(RegistryMutationResult {
        registry_revision: next_revision,
        data: view,
    })
}

/// 在单次 SQLite `BEGIN IMMEDIATE` 事务内更新供应商：
/// 若 `binding_scope` 变更且当前存有密钥，强制要求显式 `KeyAction::Set` 或 `KeyAction::Clear`（防旧密钥误带新目标）。
pub fn update_provider(
    db: &RuntimeDb,
    provider_id: &str,
    input: UpdateProviderInput,
    now_ms: u64,
) -> Result<RegistryMutationResult<RegistryProviderView>, ProviderRegistryError> {
    validate_provider_id(provider_id).map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    let (name, gateway_preset, base_url, next_scope) = validate_provider_fields(
        &input.name,
        input.protocol,
        input.gateway_preset,
        &input.base_url,
        input.key_requirement,
    )?;

    let tx = begin_immediate(db)?;
    let _ = evaluate_registry_lifecycle_conn(&tx)?;
    let prev = load_all_providers_conn(&tx)?
        .into_iter()
        .find(|p| p.id == provider_id)
        .ok_or_else(|| ProviderRegistryError::ProviderNotFound(provider_id.to_owned()))?;
    let (vendor_id, region_id) = resolve_vendor_and_region_for_update(
        &prev,
        input.protocol,
        gateway_preset,
        &base_url,
        input.vendor_id,
        input.region_id,
    )?;

    let key_secret_name = provider_api_key_secret_name(provider_id);
    let scope_secret_name = provider_binding_scope_secret_name(provider_id);
    let prev_has_key =
        get_secret_conn(&tx, &key_secret_name)?.is_some_and(|v| !v.trim().is_empty());

    // 写入时绑定范围围栏（docs/developer/safety/ai-providers.md §4.14）：协议、源站或租户路径任一变更且当前存有密钥时，绝不允许 Keep
    if next_scope != prev.binding_scope
        && prev_has_key
        && matches!(input.key_action, KeyAction::Keep {})
    {
        return Err(ProviderRegistryError::BindingScopeChangedRequiresKeyReset);
    }

    if input.protocol == ProviderProtocolFamily::EdgeTts
        && matches!(input.key_action, KeyAction::Set { .. })
    {
        return Err(ProviderRegistryError::InvalidInput(
            "微软 Edge 在线朗读为免密协议，不支持保存 API Key".into(),
        ));
    }
    let next_scope_json = serde_json::to_string(&next_scope)
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("绑定范围序列化失败".into()))?;
    let auth_header_scheme = input.protocol.auth_header_scheme();
    let now_secs = secret_now(now_ms);

    let next_key_revision = match &input.key_action {
        KeyAction::Keep {} => prev.key_revision,
        KeyAction::Set { value } => {
            let clean = validate_api_key(value)?;
            upsert_secret_tx(&tx, &key_secret_name, &clean, now_secs)?;
            upsert_secret_tx(&tx, &scope_secret_name, &next_scope_json, now_secs)?;
            prev.key_revision.saturating_add(1)
        }
        KeyAction::Clear {} => {
            delete_secret_tx(&tx, &key_secret_name)?;
            delete_secret_tx(&tx, &scope_secret_name)?;
            prev.key_revision.saturating_add(1)
        }
    };

    let next_revision = bump_revision_tx(&tx, input.expected_registry_revision, now_ms)?;
    let protocol_str = serialize_enum_str(&input.protocol)?;
    let preset_str = gateway_preset
        .as_ref()
        .map(serialize_enum_str)
        .transpose()?;
    let key_req_str = serialize_enum_str(&input.key_requirement)?;
    let auth_str = serialize_enum_str(&auth_header_scheme)?;

    tx.execute(
        "UPDATE ai_providers
         SET name = ?2, protocol = ?3, vendor_id = ?4, region_id = ?5, gateway_preset = ?6,
             enabled = ?7, base_url = ?8, binding_scope_json = ?9, key_requirement = ?10,
             auth_header_scheme = ?11, key_revision = ?12, updated_at_ms = ?13
         WHERE id = ?1",
        params![
            provider_id,
            name,
            protocol_str,
            vendor_id,
            region_id,
            preset_str,
            i64::from(input.enabled),
            base_url,
            next_scope_json,
            key_req_str,
            auth_str,
            next_key_revision as i64,
            now_ms as i64,
        ],
    )?;

    let record = ModelProviderRecord {
        id: provider_id.to_owned(),
        name,
        protocol: input.protocol,
        vendor_id,
        region_id,
        gateway_preset,
        enabled: input.enabled,
        base_url,
        binding_scope: next_scope,
        key_requirement: input.key_requirement,
        auth_header_scheme,
        key_revision: next_key_revision,
        models: prev.models,
        created_at_ms: prev.created_at_ms,
        updated_at_ms: now_ms,
    };
    let catalog = active_public_model_catalog();
    let view = build_provider_view_conn(&tx, record, &catalog)?;
    tx.commit()?;
    Ok(RegistryMutationResult {
        registry_revision: next_revision,
        data: view,
    })
}

/// 删除供应商（单次事务内同时删除 `ai_providers` 与 `app_secrets` 密钥/指纹）。
/// 仍有槽位引用时默认返回 409 `provider_in_use`；用户确认后传 `unbind_in_use`，同一事务里把用它当主模型的槽位
/// 改为未绑定、用它当备用的只清掉备用，绝不静默切回旧独立配置复活旧密钥。
pub fn delete_provider(
    db: &RuntimeDb,
    provider_id: &str,
    unbind_in_use: bool,
    expected_registry_revision: u64,
    now_ms: u64,
) -> Result<RegistryMutationResult<String>, ProviderRegistryError> {
    validate_provider_id(provider_id).map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    let tx = begin_immediate(db)?;
    let _ = evaluate_registry_lifecycle_conn(&tx)?;

    let exists = load_all_providers_conn(&tx)?
        .iter()
        .any(|p| p.id == provider_id);
    if !exists {
        return Err(ProviderRegistryError::ProviderNotFound(
            provider_id.to_owned(),
        ));
    }

    let mut released = Vec::new();
    for (slot_kind, mut binding) in load_all_slots_conn(&tx)? {
        let SlotBinding::RegistryRef {
            provider_id: main_id,
            fallback,
            ..
        } = &mut binding
        else {
            continue;
        };
        if main_id == provider_id {
            released.push((slot_kind, SlotBinding::Unbound {}));
        } else if fallback
            .as_ref()
            .is_some_and(|fb| fb.provider_id == provider_id)
        {
            *fallback = None;
            released.push((slot_kind, binding));
        }
    }
    if !released.is_empty() && !unbind_in_use {
        return Err(ProviderRegistryError::ProviderInUse {
            slots: released.into_iter().map(|(slot, _)| slot).collect(),
        });
    }

    let next_revision = bump_revision_tx(&tx, expected_registry_revision, now_ms)?;
    for (slot_kind, binding) in &released {
        write_slot_binding_tx(&tx, *slot_kind, binding, now_ms)?;
    }
    tx.execute("DELETE FROM ai_providers WHERE id = ?1", [provider_id])?;
    delete_secret_tx(&tx, &provider_api_key_secret_name(provider_id))?;
    delete_secret_tx(&tx, &provider_binding_scope_secret_name(provider_id))?;
    tx.commit()?;
    Ok(RegistryMutationResult {
        registry_revision: next_revision,
        data: provider_id.to_owned(),
    })
}

fn write_slot_binding_tx(
    tx: &Transaction<'_>,
    slot_kind: ModelSlotKind,
    binding: &SlotBinding,
    now_ms: u64,
) -> Result<(), ProviderRegistryError> {
    let binding_json = serde_json::to_string(binding)
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("槽位绑定序列化失败".into()))?;
    tx.execute(
        "INSERT INTO ai_slots(slot_kind, binding_json, updated_at_ms) VALUES(?1, ?2, ?3)
         ON CONFLICT(slot_kind) DO UPDATE SET binding_json = excluded.binding_json, updated_at_ms = excluded.updated_at_ms",
        params![slot_kind.as_str(), binding_json, now_ms as i64],
    )?;
    Ok(())
}

fn bound_model_ids_for_provider(
    slots: &BTreeMap<ModelSlotKind, SlotBinding>,
    provider_id: &str,
) -> HashSet<String> {
    let mut out = HashSet::new();
    for binding in slots.values() {
        if let SlotBinding::RegistryRef {
            provider_id: pid,
            model_id,
            extras,
            fallback,
            ..
        } = binding
        {
            if pid == provider_id {
                out.insert(model_id.clone());
                if let Some(edit_id) = extras.edit_model_id.as_ref() {
                    out.insert(edit_id.clone());
                }
            }
            if let Some(fb) = fallback
                && fb.provider_id == provider_id
            {
                out.insert(fb.model_id.clone());
            }
        }
    }
    out
}

/// 并发安全的模型刷新写回（docs/developer/api-contracts/ai-providers.md §3.2c）：
/// 在 `BEGIN IMMEDIATE` 事务内以最新库记录为基线核对供应商仍启用且目标/密钥代次未漂移，
/// 再重新合并 `manual` 与 `capability_overrides`，
/// 遵循 1000 条保留优先级（① 槽位引用 > ② 手填 > ③ 带能力覆写 > ④ 上游发现），并递进 `registry_revision`。
pub fn merge_provider_models(
    db: &RuntimeDb,
    provider_id: &str,
    expected_binding_scope: &CredentialBindingScope,
    expected_key_revision: u64,
    discovered: &[ProviderModelEntry],
    partial_refresh: bool,
    now_ms: u64,
) -> Result<RegistryMutationResult<RegistryProviderView>, ProviderRegistryError> {
    validate_provider_id(provider_id).map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    let tx = begin_immediate(db)?;
    let meta = evaluate_registry_lifecycle_conn(&tx)?;
    let mut record = load_all_providers_conn(&tx)?
        .into_iter()
        .find(|p| p.id == provider_id)
        .ok_or_else(|| ProviderRegistryError::ProviderNotFound(provider_id.to_owned()))?;
    if !record.enabled {
        return Err(ProviderRegistryError::ProviderDisabled(record.name));
    }
    if record.binding_scope != *expected_binding_scope
        || record.key_revision != expected_key_revision
    {
        return Err(ProviderRegistryError::RevisionConflict {
            current_revision: meta.registry_revision,
        });
    }
    let slots = load_all_slots_conn(&tx)?;
    let bound_ids = bound_model_ids_for_provider(&slots, provider_id);

    let merged = merge_model_catalog(
        &record.models,
        discovered,
        &bound_ids,
        partial_refresh,
        MAX_MODELS_PER_PROVIDER,
    );
    let models_json = serde_json::to_string(&merged)
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("模型目录序列化失败".into()))?;
    let next_revision = bump_revision_tx(&tx, meta.registry_revision, now_ms)?;
    tx.execute(
        "UPDATE ai_providers SET models_json = ?2, updated_at_ms = ?3 WHERE id = ?1",
        params![provider_id, models_json, now_ms as i64],
    )?;
    record.models = merged;
    record.updated_at_ms = now_ms;
    let catalog = active_public_model_catalog();
    let view = build_provider_view_conn(&tx, record, &catalog)?;
    tx.commit()?;
    Ok(RegistryMutationResult {
        registry_revision: next_revision,
        data: view,
    })
}

/// 单项手工添加模型或更新某模型的显示名 / `capability_overrides`（单条写入，体量远低于 64 KiB）。
pub fn upsert_provider_model(
    db: &RuntimeDb,
    provider_id: &str,
    raw_model_id: &str,
    input: UpsertProviderModelInput,
    now_ms: u64,
) -> Result<RegistryMutationResult<ProviderModelEntry>, ProviderRegistryError> {
    validate_provider_id(provider_id).map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    let tx = begin_immediate(db)?;
    let _ = evaluate_registry_lifecycle_conn(&tx)?;
    let mut record = load_all_providers_conn(&tx)?
        .into_iter()
        .find(|p| p.id == provider_id)
        .ok_or_else(|| ProviderRegistryError::ProviderNotFound(provider_id.to_owned()))?;
    let existing = record
        .models
        .iter()
        .find(|m| m.id == raw_model_id.trim())
        .cloned();
    let entry =
        normalize_manual_model_entry(record.protocol, raw_model_id, existing.as_ref(), &input)?;

    if existing.is_none() && record.models.len() >= MAX_MODELS_PER_PROVIDER {
        return Err(ProviderRegistryError::InvalidInput(format!(
            "单供应商模型目录已达 {MAX_MODELS_PER_PROVIDER} 条上限，请先删除不用的模型"
        )));
    }
    if let Some(slot) = record.models.iter_mut().find(|m| m.id == entry.id) {
        *slot = entry.clone();
    } else {
        record.models.push(entry.clone());
    }
    let models_json = serde_json::to_string(&record.models)
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("模型目录序列化失败".into()))?;
    let next_revision = bump_revision_tx(&tx, input.expected_registry_revision, now_ms)?;
    tx.execute(
        "UPDATE ai_providers SET models_json = ?2, updated_at_ms = ?3 WHERE id = ?1",
        params![provider_id, models_json, now_ms as i64],
    )?;
    tx.commit()?;
    Ok(RegistryMutationResult {
        registry_revision: next_revision,
        data: entry,
    })
}

/// 删除单条手工模型或重置上游模型的手工能力覆写（槽位正引用的模型禁止删除）。
pub fn delete_provider_model(
    db: &RuntimeDb,
    provider_id: &str,
    raw_model_id: &str,
    expected_registry_revision: u64,
    now_ms: u64,
) -> Result<RegistryMutationResult<String>, ProviderRegistryError> {
    validate_provider_id(provider_id).map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    let model_id = validate_model_id(raw_model_id)
        .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    let tx = begin_immediate(db)?;
    let _ = evaluate_registry_lifecycle_conn(&tx)?;
    let mut record = load_all_providers_conn(&tx)?
        .into_iter()
        .find(|p| p.id == provider_id)
        .ok_or_else(|| ProviderRegistryError::ProviderNotFound(provider_id.to_owned()))?;
    let slots = load_all_slots_conn(&tx)?;
    let bound_ids = bound_model_ids_for_provider(&slots, provider_id);
    if bound_ids.contains(model_id) {
        return Err(ProviderRegistryError::InvalidInput(
            "该模型正被业务槽位引用，请先切换槽位后再删除".into(),
        ));
    }
    let prev_len = record.models.len();
    record.models.retain(|m| m.id != model_id);
    if record.models.len() == prev_len {
        return Err(ProviderRegistryError::ProviderNotFound(format!(
            "供应商 {provider_id} 下未找到模型 {model_id}"
        )));
    }
    let models_json = serde_json::to_string(&record.models)
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("模型目录序列化失败".into()))?;
    let next_revision = bump_revision_tx(&tx, expected_registry_revision, now_ms)?;
    tx.execute(
        "UPDATE ai_providers SET models_json = ?2, updated_at_ms = ?3 WHERE id = ?1",
        params![provider_id, models_json, now_ms as i64],
    )?;
    tx.commit()?;
    Ok(RegistryMutationResult {
        registry_revision: next_revision,
        data: model_id.to_owned(),
    })
}

/// 绑定或切换单个用途槽位（全 8 槽位直接受控于统一模型供应商账本，无状态文本槽 `voice_llm` / `draw_text` 支持单层备用槽）。
pub fn set_slot_binding(
    db: &RuntimeDb,
    slot_kind: ModelSlotKind,
    binding: SlotBinding,
    expected_registry_revision: u64,
    now_ms: u64,
) -> Result<RegistryMutationResult<SlotBinding>, ProviderRegistryError> {
    let tx = begin_immediate(db)?;
    let _ = evaluate_registry_lifecycle_conn(&tx)?;
    let providers = load_all_providers_conn(&tx)?;

    let normalized_binding = match binding {
        SlotBinding::Unbound {} => SlotBinding::Unbound {},
        SlotBinding::RegistryRef {
            provider_id,
            model_id,
            expected_binding_scope,
            extras,
            fallback,
        } => {
            validate_provider_id(&provider_id)
                .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
            let valid_model = validate_model_id(&model_id)
                .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?
                .to_owned();
            let provider = providers
                .iter()
                .find(|p| p.id == provider_id)
                .ok_or_else(|| ProviderRegistryError::ProviderNotFound(provider_id.clone()))?;
            if expected_binding_scope != provider.binding_scope {
                return Err(ProviderRegistryError::SlotScopeMismatch);
            }
            let normalized_extras =
                validate_and_normalize_slot_extras(slot_kind, provider.protocol, extras)?;

            // 槽位协议/源站/纯对话网关/Token Plan 地址准入统一归口 catalog 唯一真源
            validate_slot_admission(
                slot_kind,
                provider.protocol,
                &provider.base_url,
                &valid_model,
            )
            .map_err(ProviderRegistryError::InvalidInput)?;

            if requires_no_token_plan_for(slot_kind, provider.protocol) {
                let secret_key_name = provider_api_key_secret_name(&provider.id);
                if let Some(stored_key) = get_secret_conn(&tx, &secret_key_name)?
                    && stored_key.trim().starts_with("sk-sp-")
                {
                    return Err(ProviderRegistryError::InvalidInput(format!(
                        "槽位 {} 不支持 sk-sp- 套餐密钥（仅大模型对话可用），请换用按量付费 sk- 密钥",
                        slot_kind.as_str()
                    )));
                }
            }

            // 单层备用槽门禁（仅无状态文本槽 voice_llm / draw_text 开放）
            if let Some(ref fb) = fallback {
                if !slot_kind.allows_fallback() {
                    return Err(ProviderRegistryError::FallbackNotAllowed(format!(
                        "槽位 {} 不允许配置自动切备 fallback（仅无状态文本槽 voice_llm / draw_text 支持）",
                        slot_kind.as_str()
                    )));
                }
                validate_provider_id(&fb.provider_id)
                    .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
                let fb_model = validate_model_id(&fb.model_id)
                    .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
                if fb.provider_id == provider_id && fb_model == valid_model {
                    return Err(ProviderRegistryError::InvalidInput(
                        "备用模型不能与主模型完全相同".into(),
                    ));
                }
                let fb_provider = providers
                    .iter()
                    .find(|p| p.id == fb.provider_id)
                    .ok_or_else(|| {
                        ProviderRegistryError::ProviderNotFound(fb.provider_id.clone())
                    })?;
                validate_slot_admission(
                    slot_kind,
                    fb_provider.protocol,
                    &fb_provider.base_url,
                    fb_model,
                )
                .map_err(ProviderRegistryError::InvalidInput)?;
                if fb.expected_binding_scope != fb_provider.binding_scope {
                    return Err(ProviderRegistryError::SlotScopeMismatch);
                }
                if provider.protocol == ProviderProtocolFamily::LocalGateway
                    && fb_provider.protocol != ProviderProtocolFamily::LocalGateway
                    && !fb.cloud_egress_confirmed
                {
                    return Err(ProviderRegistryError::InvalidInput(
                        "本机模型配置云端备用前须先明确确认外发范围（cloud_egress_confirmed）"
                            .into(),
                    ));
                }
            }

            SlotBinding::RegistryRef {
                provider_id,
                model_id: valid_model,
                expected_binding_scope,
                extras: normalized_extras,
                fallback,
            }
        }
    };

    let next_revision = bump_revision_tx(&tx, expected_registry_revision, now_ms)?;
    write_slot_binding_tx(&tx, slot_kind, &normalized_binding, now_ms)?;
    tx.commit()?;
    Ok(RegistryMutationResult {
        registry_revision: next_revision,
        data: normalized_binding,
    })
}

pub(crate) fn load_slot_and_provider_for_verify(
    db: &RuntimeDb,
    slot_kind: ModelSlotKind,
) -> Result<
    (
        RegistryLifecycleState,
        Option<SlotBinding>,
        Vec<ModelProviderRecord>,
    ),
    ProviderRegistryError,
> {
    let meta = evaluate_registry_lifecycle(db)?;
    if meta.lifecycle == RegistryLifecycleState::Uninitialized {
        return Ok((meta.lifecycle, None, Vec::new()));
    }
    let slots = load_all_slots_conn(&db.connection)?;
    let slot = slots.get(&slot_kind).cloned().ok_or_else(|| {
        ProviderRegistryError::CorruptedOrInconsistent(format!(
            "已初始化账本缺少槽位: {}",
            slot_kind.as_str()
        ))
    })?;
    let providers = load_all_providers_conn(&db.connection)?;
    Ok((meta.lifecycle, Some(slot), providers))
}

pub(crate) fn read_provider_secret_and_scope(
    db: &RuntimeDb,
    provider_id: &str,
) -> Result<(Option<String>, Option<CredentialBindingScope>), ProviderRegistryError> {
    let raw_key = get_secret_conn(&db.connection, &provider_api_key_secret_name(provider_id))?;
    let api_key = match raw_key {
        Some(raw) => Some(validate_api_key(&raw).map_err(|_| {
            ProviderRegistryError::CorruptedOrInconsistent(format!(
                "供应商 {provider_id} 密钥内容已损坏（为空或含非法字符）"
            ))
        })?),
        None => None,
    };
    let scope_raw = get_secret_conn(
        &db.connection,
        &provider_binding_scope_secret_name(provider_id),
    )?;
    let scope = match scope_raw {
        Some(raw) => Some(
            serde_json::from_str::<CredentialBindingScope>(&raw).map_err(|_| {
                ProviderRegistryError::CorruptedOrInconsistent(format!(
                    "供应商 {provider_id} 密钥绑定范围指纹损坏"
                ))
            })?,
        ),
        None => None,
    };
    Ok((api_key, scope))
}
