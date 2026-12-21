//! SQLite 单一事务真源读写、四态 Fail-Closed 校验、写入时绑定范围围栏与模型目录原子合并。

use std::collections::{BTreeMap, HashSet};

use moss_ai_protocol::capability::{ProviderModelEntry, merge_model_catalog};
use moss_ai_protocol::registry::{
    CredentialBindingScope, KeyOwnership, KeyRequirement, LocalGatewayPreset,
    MAX_MODELS_PER_PROVIDER, MAX_PROVIDERS, ModelProviderRecord, ModelSlotKind,
    ProviderProtocolFamily, RegistryLifecycleState, SlotBinding, validate_gemini_model_id,
    validate_model_id, validate_provider_id, validate_provider_name,
};
use moss_ai_protocol::url::{
    compute_binding_scope, is_openrouter_https_url, is_typesafe_https_url,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use crate::db::RuntimeDb;

use super::verify::is_loopback_canonical_origin;
use super::{
    AI_REGISTRY_SCHEMA_VERSION, ALL_SLOT_KINDS, CreateProviderInput, KeyAction,
    PROVIDER_SECRET_PREFIX, ProviderRegistryError, RegistryMetaState, RegistryMutationResult,
    RegistryProviderView, RegistrySnapshot, UpdateProviderInput, UpsertProviderModelInput,
    generate_random_hex, is_voice_slot, normalize_manual_model_entry, parse_auth_header_scheme,
    parse_gateway_preset, parse_key_requirement, parse_protocol, parse_slot_kind,
    provider_api_key_secret_name, provider_binding_scope_secret_name, serialize_enum_str,
    validate_api_key, validate_slot_extras,
};

fn begin_immediate(db: &RuntimeDb) -> Result<Transaction<'_>, ProviderRegistryError> {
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
            "SELECT id, name, protocol, gateway_preset, enabled, base_url, binding_scope_json,
                    key_requirement, auth_header_scheme, key_revision, models_json,
                    created_at_ms, updated_at_ms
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
                row.get::<_, i64>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, String>(10)?,
                row.get::<_, i64>(11)?,
                row.get::<_, i64>(12)?,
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

/// 严格四态 Fail-Closed 校验（A03 核心）：
/// 1. 未初始化时若存在孤儿 `ai.provider.*` 密钥、供应商行或槽位行 → `CorruptedOrInconsistent`；
/// 2. 已初始化时若缺少任一槽位行、JSON 损坏、悬空 `provider_id`、`ai.provider.*` 孤儿密钥或缺少对应绑定范围指纹 → `CorruptedOrInconsistent`。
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
    // 校验所有供应商基础地址派生出的 binding_scope 与落盘字段一致（防篡改单列）
    for p in &providers {
        let recomputed = compute_binding_scope(p.protocol, &p.base_url).map_err(|_| {
            ProviderRegistryError::CorruptedOrInconsistent(format!(
                "供应商 {} 的 base_url 无法通过规范化校验",
                p.id
            ))
        })?;
        if recomputed != p.binding_scope {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                "供应商 {} 的 base_url 与落盘 binding_scope 不一致",
                p.id
            )));
        }
    }

    // 校验所有槽位引用不悬空
    let mut any_registry_ref = false;
    for (slot_kind, binding) in &slots {
        if let SlotBinding::RegistryRef {
            provider_id,
            fallback,
            ..
        } = binding
        {
            any_registry_ref = true;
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

    let lifecycle = if any_registry_ref {
        RegistryLifecycleState::RegistryActive
    } else {
        RegistryLifecycleState::ExplicitLegacy
    };

    Ok(RegistryMetaState {
        schema_version,
        initialized: true,
        registry_revision,
        lifecycle,
    })
}

pub(crate) fn ensure_initialized_slots_tx(
    tx: &Transaction<'_>,
    now_ms: u64,
) -> Result<(), ProviderRegistryError> {
    let legacy_json = serde_json::to_string(&SlotBinding::LegacyStandalone {})
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("序列化默认槽位失败".into()))?;
    for kind in ALL_SLOT_KINDS {
        tx.execute(
            "INSERT OR IGNORE INTO ai_slots(slot_kind, binding_json, updated_at_ms) VALUES(?1, ?2, ?3)",
            params![kind.as_str(), legacy_json, now_ms as i64],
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

    let effective_preset = match protocol {
        ProviderProtocolFamily::LocalGateway => {
            if !is_loopback_canonical_origin(&scope.canonical_origin) {
                return Err(ProviderRegistryError::InvalidInput(
                    "本机聚合网关（local_gateway）仅允许本机回环地址（127.0.0.1 / localhost / [::1]）"
                        .into(),
                ));
            }
            Some(gateway_preset.unwrap_or(LocalGatewayPreset::CustomLoopback))
        }
        _ => {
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
            "仅本机回环聚合网关（local_gateway）允许免密模式（optional）".into(),
        ));
    }

    Ok((trimmed_name, effective_preset, trimmed_url, scope))
}

fn build_provider_view_conn(
    conn: &rusqlite::Connection,
    record: ModelProviderRecord,
) -> Result<RegistryProviderView, ProviderRegistryError> {
    let has_key = get_secret_conn(conn, &provider_api_key_secret_name(&record.id))?
        .is_some_and(|v| !v.trim().is_empty());
    Ok(RegistryProviderView {
        record,
        has_key,
        key_ownership: KeyOwnership::Registry,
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

/// 读取面向桌面主窗口的完整账本快照（零密钥明文或掩码）。
pub fn read_registry_snapshot(db: &RuntimeDb) -> Result<RegistrySnapshot, ProviderRegistryError> {
    let meta = evaluate_registry_lifecycle(db)?;
    let providers_raw = load_all_providers_conn(&db.connection)?;
    let mut providers = Vec::with_capacity(providers_raw.len());
    for record in providers_raw {
        providers.push(build_provider_view_conn(&db.connection, record)?);
    }
    let slots_raw = load_all_slots_conn(&db.connection)?;
    let mut slots = BTreeMap::new();
    for kind in ALL_SLOT_KINDS {
        let binding = slots_raw
            .get(&kind)
            .cloned()
            .unwrap_or(SlotBinding::LegacyStandalone {});
        slots.insert(kind.as_str().to_owned(), binding);
    }
    Ok(RegistrySnapshot {
        schema_version: meta.schema_version,
        initialized: meta.initialized,
        registry_revision: meta.registry_revision,
        lifecycle: meta.lifecycle,
        providers,
        slots,
    })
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
    let cleaned_key = match input.api_key.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(validate_api_key(raw)?),
        _ => None,
    };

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
             id, name, protocol, gateway_preset, enabled, base_url, binding_scope_json,
             key_requirement, auth_header_scheme, key_revision, models_json,
             created_at_ms, updated_at_ms
         ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, '[]', ?11, ?11)",
        params![
            id,
            name,
            protocol_str,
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
    let view = RegistryProviderView {
        record,
        has_key: cleaned_key.is_some(),
        key_ownership: KeyOwnership::Registry,
    };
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

    let key_secret_name = provider_api_key_secret_name(provider_id);
    let scope_secret_name = provider_binding_scope_secret_name(provider_id);
    let prev_has_key =
        get_secret_conn(&tx, &key_secret_name)?.is_some_and(|v| !v.trim().is_empty());

    // 写入时绑定范围围栏（§2.2 #1）：协议、源站或租户路径任一变更且当前存有密钥时，绝不允许 Keep
    if next_scope != prev.binding_scope
        && prev_has_key
        && matches!(input.key_action, KeyAction::Keep {})
    {
        return Err(ProviderRegistryError::BindingScopeChangedRequiresKeyReset);
    }

    let next_scope_json = serde_json::to_string(&next_scope)
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("绑定范围序列化失败".into()))?;
    let auth_header_scheme = input.protocol.auth_header_scheme();
    let now_secs = secret_now(now_ms);

    let (next_key_revision, next_has_key) = match &input.key_action {
        KeyAction::Keep {} => (prev.key_revision, prev_has_key),
        KeyAction::Set { value } => {
            let clean = validate_api_key(value)?;
            upsert_secret_tx(&tx, &key_secret_name, &clean, now_secs)?;
            upsert_secret_tx(&tx, &scope_secret_name, &next_scope_json, now_secs)?;
            (prev.key_revision.saturating_add(1), true)
        }
        KeyAction::Clear {} => {
            delete_secret_tx(&tx, &key_secret_name)?;
            delete_secret_tx(&tx, &scope_secret_name)?;
            (prev.key_revision.saturating_add(1), false)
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
         SET name = ?2, protocol = ?3, gateway_preset = ?4, enabled = ?5,
             base_url = ?6, binding_scope_json = ?7, key_requirement = ?8,
             auth_header_scheme = ?9, key_revision = ?10, updated_at_ms = ?11
         WHERE id = ?1",
        params![
            provider_id,
            name,
            protocol_str,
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
    let view = RegistryProviderView {
        record,
        has_key: next_has_key,
        key_ownership: KeyOwnership::Registry,
    };
    tx.commit()?;
    Ok(RegistryMutationResult {
        registry_revision: next_revision,
        data: view,
    })
}

/// 删除供应商（单次事务内同时删除 `ai_providers` 与 `app_secrets` 密钥/指纹）；
/// 若仍有槽位引用该供应商，直接返回 409 `provider_in_use`，绝不静默切回旧独立配置复活旧密钥。
pub fn delete_provider(
    db: &RuntimeDb,
    provider_id: &str,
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

    let slots = load_all_slots_conn(&tx)?;
    let mut referencing = Vec::new();
    for (slot_kind, binding) in &slots {
        if let SlotBinding::RegistryRef {
            provider_id: pid,
            fallback,
            ..
        } = binding
            && (pid == provider_id
                || fallback
                    .as_ref()
                    .is_some_and(|fb| fb.provider_id == provider_id))
        {
            referencing.push(*slot_kind);
        }
    }
    if !referencing.is_empty() {
        return Err(ProviderRegistryError::ProviderInUse { slots: referencing });
    }

    let next_revision = bump_revision_tx(&tx, expected_registry_revision, now_ms)?;
    tx.execute("DELETE FROM ai_providers WHERE id = ?1", [provider_id])?;
    delete_secret_tx(&tx, &provider_api_key_secret_name(provider_id))?;
    delete_secret_tx(&tx, &provider_binding_scope_secret_name(provider_id))?;
    tx.commit()?;
    Ok(RegistryMutationResult {
        registry_revision: next_revision,
        data: provider_id.to_owned(),
    })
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

/// 并发安全的模型刷新写回（§3.1 第 ③ 级）：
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
    let view = build_provider_view_conn(&tx, record)?;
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

/// 绑定或切换单个用途槽位（Phase 2 保持 `allow_voice_slots = false` 与 `allow_fallback = false`）。
pub fn set_slot_binding(
    db: &RuntimeDb,
    slot_kind: ModelSlotKind,
    binding: SlotBinding,
    expected_registry_revision: u64,
    allow_voice_slots: bool,
    allow_fallback: bool,
    now_ms: u64,
) -> Result<RegistryMutationResult<SlotBinding>, ProviderRegistryError> {
    if !allow_voice_slots
        && is_voice_slot(slot_kind)
        && matches!(binding, SlotBinding::RegistryRef { .. })
    {
        return Err(ProviderRegistryError::VoiceSlotsNotEnabledYet);
    }

    let tx = begin_immediate(db)?;
    let _ = evaluate_registry_lifecycle_conn(&tx)?;
    let providers = load_all_providers_conn(&tx)?;

    let normalized_binding = match binding {
        SlotBinding::LegacyStandalone {} => SlotBinding::LegacyStandalone {},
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
            if provider.protocol == ProviderProtocolFamily::GeminiNative {
                validate_gemini_model_id(&valid_model)
                    .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
            }
            if expected_binding_scope != provider.binding_scope {
                return Err(ProviderRegistryError::SlotScopeMismatch);
            }
            validate_slot_extras(slot_kind, provider.protocol, &extras)?;

            // 槽位专属协议/源站门禁（§2.3）
            if provider.protocol == ProviderProtocolFamily::TypeSafe
                && !matches!(
                    slot_kind,
                    ModelSlotKind::LaserFeedback | ModelSlotKind::VoiceJev
                )
            {
                return Err(ProviderRegistryError::InvalidInput(format!(
                    "TypeSafe 直连协议仅支持 Jev 决策槽位（laser_feedback / voice_jev），不能绑定到 {}",
                    slot_kind.as_str()
                )));
            }

            if slot_kind == ModelSlotKind::LaserFeedback {
                match provider.protocol {
                    ProviderProtocolFamily::LocalGateway => {}
                    ProviderProtocolFamily::OpenRouter => {
                        if !is_openrouter_https_url(&provider.base_url) {
                            return Err(ProviderRegistryError::InvalidInput(
                                "加工反馈槽位（laser_feedback）云端模式仅允许官方 https://openrouter.ai 源站"
                                    .into(),
                            ));
                        }
                        if !crate::jev_feedback::is_valid_openrouter_jev_model(&valid_model) {
                            return Err(ProviderRegistryError::InvalidInput(
                                "加工反馈云端模型必须为官方 typesafe/jev-* 版本".into(),
                            ));
                        }
                    }
                    ProviderProtocolFamily::TypeSafe => {
                        if !is_typesafe_https_url(&provider.base_url) {
                            return Err(ProviderRegistryError::InvalidInput(
                                "加工反馈槽位（laser_feedback）TypeSafe 直连仅允许官方 https://api.typesafe.ai 源站"
                                    .into(),
                            ));
                        }
                        if !crate::jev_feedback::is_valid_typesafe_jev_model(&valid_model) {
                            return Err(ProviderRegistryError::InvalidInput(
                                "加工反馈 TypeSafe 直连模型必须为官方 jev-* 版本（如 jev-latest）"
                                    .into(),
                            ));
                        }
                    }
                    _ => {
                        return Err(ProviderRegistryError::InvalidInput(
                            "加工反馈槽位（laser_feedback）仅允许官方 TypeSafe、OpenRouter 或本机回环网关"
                                .into(),
                        ));
                    }
                }
            } else if is_voice_slot(slot_kind) {
                if provider.protocol == ProviderProtocolFamily::GeminiNative {
                    return Err(ProviderRegistryError::InvalidInput(
                        "当前语音槽位使用 OpenAI 兼容或百炼原生接口，暂不支持 Google Gemini 原生协议"
                            .into(),
                    ));
                }
                if slot_kind == ModelSlotKind::VoiceJev
                    && provider.protocol == ProviderProtocolFamily::TypeSafe
                {
                    if !is_typesafe_https_url(&provider.base_url) {
                        return Err(ProviderRegistryError::InvalidInput(
                            "语音 Jev 槽位（voice_jev）TypeSafe 直连仅允许官方 https://api.typesafe.ai 源站"
                                .into(),
                        ));
                    }
                    if !crate::jev_feedback::is_valid_typesafe_jev_model(&valid_model) {
                        return Err(ProviderRegistryError::InvalidInput(
                            "语音 Jev TypeSafe 直连模型必须为官方 jev-* 版本（如 jev-latest）"
                                .into(),
                        ));
                    }
                }
                if matches!(slot_kind, ModelSlotKind::VoiceTts | ModelSlotKind::VoiceAsr) {
                    if slot_kind == ModelSlotKind::VoiceAsr {
                        moss_ai_protocol::url::validate_whisper_endpoint(
                            provider.protocol,
                            &provider.base_url,
                        )
                        .map_err(|reason| ProviderRegistryError::InvalidInput(reason.into()))?;
                    }
                    moss_ai_protocol::url::validate_http_audio_model(&valid_model)
                        .map_err(|reason| ProviderRegistryError::InvalidInput(reason.into()))?;
                    if let Some(gateway) =
                        moss_ai_protocol::url::chat_only_gateway_name(&provider.base_url)
                    {
                        return Err(ProviderRegistryError::InvalidInput(format!(
                            "槽位 {} 不支持纯对话网关 {gateway}，请选用支持语音接口的供应商",
                            slot_kind.as_str()
                        )));
                    }
                }
            }

            if matches!(slot_kind, ModelSlotKind::VoiceTts | ModelSlotKind::VoiceAsr)
                || (slot_kind == ModelSlotKind::DrawImage
                    && provider.protocol == ProviderProtocolFamily::DashScope)
            {
                if moss_ai_protocol::url::is_token_plan_host(&provider.base_url) {
                    return Err(ProviderRegistryError::InvalidInput(format!(
                        "槽位 {} 不支持阿里云 Token Plan 套餐地址（仅大模型对话可用），请换用按量付费地址与 sk- 密钥",
                        slot_kind.as_str()
                    )));
                }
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

            // 单层备用槽门禁（仅 Phase 4 后且仅 voice_llm / draw_text 开放）
            if let Some(ref fb) = fallback {
                if !allow_fallback {
                    return Err(ProviderRegistryError::FallbackNotAllowed(
                        "当前阶段尚未开放单层备用槽配置".into(),
                    ));
                }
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
                if fb_provider.protocol == ProviderProtocolFamily::TypeSafe {
                    return Err(ProviderRegistryError::InvalidInput(
                        "TypeSafe 直连协议仅支持 Jev 决策槽位，不能作为对话或绘图备用槽位".into(),
                    ));
                }
                if slot_kind == ModelSlotKind::VoiceLlm
                    && fb_provider.protocol == ProviderProtocolFamily::GeminiNative
                {
                    return Err(ProviderRegistryError::InvalidInput(
                        "语音对话备用槽位暂不支持 Google Gemini 原生协议".into(),
                    ));
                }
                if fb_provider.protocol == ProviderProtocolFamily::GeminiNative {
                    validate_gemini_model_id(fb_model)
                        .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
                }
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
                extras,
                fallback,
            }
        }
    };

    let binding_json = serde_json::to_string(&normalized_binding)
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("槽位绑定序列化失败".into()))?;
    let next_revision = bump_revision_tx(&tx, expected_registry_revision, now_ms)?;
    tx.execute(
        "INSERT INTO ai_slots(slot_kind, binding_json, updated_at_ms) VALUES(?1, ?2, ?3)
         ON CONFLICT(slot_kind) DO UPDATE SET binding_json = excluded.binding_json, updated_at_ms = excluded.updated_at_ms",
        params![slot_kind.as_str(), binding_json, now_ms as i64],
    )?;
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

pub(crate) fn load_all_slots_conn_pub(
    conn: &rusqlite::Connection,
) -> Result<BTreeMap<ModelSlotKind, SlotBinding>, ProviderRegistryError> {
    load_all_slots_conn(conn)
}
