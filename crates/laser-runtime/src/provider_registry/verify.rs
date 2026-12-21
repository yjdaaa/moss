//! 发网前基于最终有效 URL 实时重算 `CredentialBindingScope` 与动态自环端口核验（断言 A01 / A02 / A03 核心）。

use std::fmt;

use moss_ai_protocol::catalog::{requires_no_token_plan_for, validate_slot_admission};
use moss_ai_protocol::registry::{
    AuthHeaderScheme, CredentialBindingScope, FallbackSlotRef, KeyOwnership, KeyRequirement,
    LocalGatewayPreset, ModelProviderRecord, ModelSlotKind, ProviderProtocolFamily,
    RegistryLifecycleState, SlotBinding, SlotExtras, validate_provider_id,
};
use moss_ai_protocol::ssrf::is_loopback_host;
use moss_ai_protocol::url::{compute_effective_request_scope, is_typesafe_https_url};

use crate::db::RuntimeDb;

use super::ProviderRegistryError;
use super::storage::{
    evaluate_registry_lifecycle, load_slot_and_provider_for_verify, read_provider_record,
    read_provider_secret_and_scope,
};

/// 判断规范源站 `<scheme>://<host>:<port>` 是否属于本机回环（支持 `127.0.0.1`、`localhost`、`[::1]`）。
pub fn is_loopback_canonical_origin(origin: &str) -> bool {
    let Some((_, rest)) = origin.split_once("://") else {
        return false;
    };
    let host = if let Some(after_bracket) = rest.strip_prefix('[') {
        match after_bracket.split_once(']') {
            Some((inner, _)) => format!("[{inner}]"),
            None => return false,
        }
    } else {
        rest.rsplit_once(':')
            .map(|(h, _)| h)
            .unwrap_or(rest)
            .to_owned()
    };
    is_loopback_host(&host)
}

pub(crate) fn extract_origin_port(origin: &str) -> Option<u16> {
    let (_, rest) = origin.split_once("://")?;
    let port_str = if let Some(after_v6) = rest.strip_prefix('[') {
        after_v6.split_once("]:")?.1
    } else {
        rest.rsplit_once(':')?.1
    };
    port_str.parse::<u16>().ok()
}

fn check_not_self_loopback_port(
    scope: &CredentialBindingScope,
    forbid_self_ports: &[u16],
) -> Result<(), ProviderRegistryError> {
    if is_loopback_canonical_origin(&scope.canonical_origin)
        && let Some(port) = extract_origin_port(&scope.canonical_origin)
        && forbid_self_ports.contains(&port)
    {
        return Err(ProviderRegistryError::SelfLoopbackPortForbidden(port));
    }
    Ok(())
}

/// 发送前最后一道门：`effective_request_url`（即将交给 HTTP 客户端的真实最终 URL，含异步任务轮询 URL）
/// 重算出的范围必须与已核验目标的 `CredentialBindingScope` 完全一致，且不得指向 MOSS 自身监听端口。
pub fn verify_request_url_in_scope(
    protocol: ProviderProtocolFamily,
    verified_scope: &CredentialBindingScope,
    effective_request_url: &str,
    forbid_self_ports: &[u16],
) -> Result<(), ProviderRegistryError> {
    let actual = compute_effective_request_scope(protocol, effective_request_url)
        .map_err(|_| ProviderRegistryError::EffectiveUrlScopeMismatch)?;
    check_not_self_loopback_port(&actual, forbid_self_ports)?;
    if actual != *verified_scope {
        return Err(ProviderRegistryError::EffectiveUrlScopeMismatch);
    }
    Ok(())
}

/// 经发网前实时核验的出站目标（手写 `Debug` 隐藏密钥明文）。
#[derive(Clone, PartialEq, Eq)]
pub struct VerifiedOutboundTarget {
    pub provider_id: String,
    pub provider_name: String,
    pub protocol: ProviderProtocolFamily,
    pub gateway_preset: Option<LocalGatewayPreset>,
    pub base_url: String,
    pub effective_url: String,
    pub binding_scope: CredentialBindingScope,
    pub auth_header_scheme: AuthHeaderScheme,
    api_key: Option<String>,
    pub key_revision: u64,
    pub key_ownership: KeyOwnership,
}

impl fmt::Debug for VerifiedOutboundTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerifiedOutboundTarget")
            .field("provider_id", &self.provider_id)
            .field("provider_name", &self.provider_name)
            .field("protocol", &self.protocol)
            .field("gateway_preset", &self.gateway_preset)
            .field("base_url", &self.base_url)
            .field("effective_url", &self.effective_url)
            .field("binding_scope", &self.binding_scope)
            .field("auth_header_scheme", &self.auth_header_scheme)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("key_revision", &self.key_revision)
            .field("key_ownership", &self.key_ownership)
            .finish()
    }
}

impl VerifiedOutboundTarget {
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    pub fn is_loopback(&self) -> bool {
        is_loopback_canonical_origin(&self.binding_scope.canonical_origin)
    }
}

/// 槽位解析成功后的注册表目标详情。
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSlotTarget {
    pub slot_kind: ModelSlotKind,
    pub model_id: String,
    pub extras: SlotExtras,
    pub fallback: Option<FallbackSlotRef>,
    pub outbound: VerifiedOutboundTarget,
}

/// 业务入口解析槽位的唯一受控结果：仅状态 1 / 状态 2 可走旧独立配置；状态 4 直接返回 `Err` fail-closed。
#[derive(Debug, Clone, PartialEq)]
pub enum SlotResolution {
    UseLegacyStandalone,
    UseRegistry(ResolvedSlotTarget),
}

/// 发网前基于**实际即将发出的最终有效 URL** 实时重算 `CredentialBindingScope` 并核验：
/// 1. `provider.enabled == true`（除非调用方明确允许已停用供应商用于只读测连，这里一律要求已启用）；
/// 2. `actual_scope == provider.binding_scope`（断言 A01：篡改 `base_url` 或拼接出跨源/跨租户 URL 立即拦死）；
/// 3. 若提供了 `expected_slot_scope`，须 `actual_scope == *expected_slot_scope`；
/// 4. 禁止访问 MOSS 自身实时监听端口（`forbid_self_ports`）；
/// 5. **只要本次请求实际将携带非空密钥（含 `KeyRequirement::Optional` 本机网关填写了本地 Token）**，
///    必须核对 SQLite `ai.provider.<id>.binding_scope == actual_scope`（断言 A02）；
/// 6. 免密放行仅限 `protocol == LocalGateway` + `key_requirement == Optional` + 本机回环源站。
pub fn verify_effective_url_and_load_secret(
    db: &RuntimeDb,
    provider: &ModelProviderRecord,
    expected_slot_scope: Option<&CredentialBindingScope>,
    effective_request_url: &str,
    forbid_self_ports: &[u16],
    require_enabled: bool,
) -> Result<VerifiedOutboundTarget, ProviderRegistryError> {
    if require_enabled && !provider.enabled {
        return Err(ProviderRegistryError::ProviderDisabled(
            provider.name.clone(),
        ));
    }
    let actual_scope = compute_effective_request_scope(provider.protocol, effective_request_url)
        .map_err(|_| ProviderRegistryError::EffectiveUrlScopeMismatch)?;

    if provider.protocol == ProviderProtocolFamily::TypeSafe
        && !is_typesafe_https_url(effective_request_url)
    {
        return Err(ProviderRegistryError::EffectiveUrlScopeMismatch);
    }

    check_not_self_loopback_port(&actual_scope, forbid_self_ports)?;

    if actual_scope != provider.binding_scope {
        return Err(ProviderRegistryError::EffectiveUrlScopeMismatch);
    }
    if let Some(slot_scope) = expected_slot_scope
        && actual_scope != *slot_scope
    {
        return Err(ProviderRegistryError::SlotScopeMismatch);
    }

    let (api_key, secret_scope) = read_provider_secret_and_scope(db, &provider.id)?;
    if let Some(ref _non_empty_key) = api_key {
        // 断言 A02：即便 key_requirement == Optional，只要实际存在密钥，必须核验 app_secrets 绑定范围指纹完全一致
        let Some(stored_scope) = secret_scope else {
            return Err(ProviderRegistryError::SecretScopeMismatch);
        };
        if stored_scope != actual_scope {
            return Err(ProviderRegistryError::SecretScopeMismatch);
        }
    } else {
        // 仅当密钥与范围指纹记录同时不存在时，才允许进入本机回环免密分支（I5：孤儿范围指纹拒绝匿名放行）
        if secret_scope.is_some() {
            return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                "供应商 {} 存在孤儿绑定范围指纹但缺少对应密钥",
                provider.id
            )));
        }
        let anonymous_allowed = provider.protocol == ProviderProtocolFamily::LocalGateway
            && provider.key_requirement == KeyRequirement::Optional
            && is_loopback_canonical_origin(&actual_scope.canonical_origin);
        if !anonymous_allowed {
            return Err(ProviderRegistryError::MissingApiKey);
        }
    }

    Ok(VerifiedOutboundTarget {
        provider_id: provider.id.clone(),
        provider_name: provider.name.clone(),
        protocol: provider.protocol,
        gateway_preset: provider.gateway_preset,
        base_url: provider.base_url.clone(),
        effective_url: effective_request_url.to_owned(),
        binding_scope: actual_scope,
        auth_header_scheme: provider.protocol.auth_header_scheme(),
        api_key,
        key_revision: provider.key_revision,
        key_ownership: KeyOwnership::Registry,
    })
}

/// 槽位统一出站解析入口（严格四态 Fail-Closed + 实时有效 URL 校验）：
/// - 状态 1（`Uninitialized`）与状态 2（`ExplicitLegacy`）：返回 `Ok(SlotResolution::UseLegacyStandalone)`；
/// - 状态 3（`RegistryActive`）：按 `effective_url_builder` 拼出真实出站 URL 并经 `verify_effective_url_and_load_secret` 校验后返回；
/// - 状态 4（`CorruptedOrInconsistent`）或任一校验失败：直接返回 `Err`（外发请求 0 次，绝不回退旧配置）。
pub fn resolve_slot_for_outbound<F>(
    db: &RuntimeDb,
    slot_kind: ModelSlotKind,
    forbid_self_ports: &[u16],
    effective_url_builder: F,
) -> Result<SlotResolution, ProviderRegistryError>
where
    F: FnOnce(&ModelProviderRecord, &str, &SlotExtras) -> Result<String, ProviderRegistryError>,
{
    let (lifecycle, slot_opt, providers) = load_slot_and_provider_for_verify(db, slot_kind)?;
    if lifecycle == RegistryLifecycleState::Uninitialized {
        return Ok(SlotResolution::UseLegacyStandalone);
    }
    let Some(slot) = slot_opt else {
        return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
            "槽位 {} 缺失",
            slot_kind.as_str()
        )));
    };
    match slot {
        SlotBinding::LegacyStandalone {} => Ok(SlotResolution::UseLegacyStandalone),
        SlotBinding::RegistryRef {
            provider_id,
            model_id,
            expected_binding_scope,
            extras,
            fallback,
        } => {
            let provider = providers
                .into_iter()
                .find(|p| p.id == provider_id)
                .ok_or_else(|| {
                    ProviderRegistryError::CorruptedOrInconsistent(format!(
                        "槽位 {} 指向不存在的供应商 {provider_id}",
                        slot_kind.as_str()
                    ))
                })?;
            validate_slot_admission(slot_kind, provider.protocol, &provider.base_url, &model_id)
                .map_err(ProviderRegistryError::InvalidInput)?;
            let effective_url = effective_url_builder(&provider, &model_id, &extras)?;
            let outbound = verify_effective_url_and_load_secret(
                db,
                &provider,
                Some(&expected_binding_scope),
                &effective_url,
                forbid_self_ports,
                true,
            )?;
            if requires_no_token_plan_for(slot_kind, provider.protocol)
                && outbound
                    .api_key()
                    .is_some_and(|key| key.trim().starts_with("sk-sp-"))
            {
                return Err(ProviderRegistryError::InvalidInput(format!(
                    "槽位 {} 不支持 sk-sp- 套餐密钥（仅大模型对话可用），请换用按量付费 sk- 密钥",
                    slot_kind.as_str()
                )));
            }
            Ok(SlotResolution::UseRegistry(ResolvedSlotTarget {
                slot_kind,
                model_id,
                extras,
                fallback,
                outbound,
            }))
        }
    }
}

/// 面向单层备用槽（`FallbackSlotRef`）的实时出站核验入口：
/// 与主槽完全一致地校验启用态、绑定范围、密钥范围指纹与动态自环端口。
pub fn resolve_fallback_for_outbound<F>(
    db: &RuntimeDb,
    fallback: &FallbackSlotRef,
    forbid_self_ports: &[u16],
    effective_url_builder: F,
) -> Result<VerifiedOutboundTarget, ProviderRegistryError>
where
    F: FnOnce(&ModelProviderRecord, &str) -> Result<String, ProviderRegistryError>,
{
    validate_provider_id(&fallback.provider_id)
        .map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    let _ = evaluate_registry_lifecycle(db)?;
    let provider = read_provider_record(db, &fallback.provider_id)?
        .ok_or_else(|| ProviderRegistryError::ProviderNotFound(fallback.provider_id.clone()))?;
    let effective_url = effective_url_builder(&provider, &fallback.model_id)?;
    verify_effective_url_and_load_secret(
        db,
        &provider,
        Some(&fallback.expected_binding_scope),
        &effective_url,
        forbid_self_ports,
        true,
    )
}

/// 面向语音与界面只读态的槽位绑定检查视图（绝不含明文密钥）。
#[derive(Debug, Clone, PartialEq)]
pub enum SlotBindingInspection {
    Uninitialized,
    LegacyStandalone {
        registry_revision: u64,
    },
    RegistryRef {
        registry_revision: u64,
        provider_id: String,
        provider_name: String,
        protocol: ProviderProtocolFamily,
        base_url: String,
        model_id: String,
        enabled: bool,
        has_key: bool,
        key_revision: u64,
        binding_scope: CredentialBindingScope,
        extras: SlotExtras,
        fallback: Option<FallbackSlotRef>,
        valid: bool,
        reason: Option<String>,
    },
}

/// 检查指定槽位的当前绑定模式与健康状态（账本已初始化但表结构损坏/槽位缺失时返回 `Err(CorruptedOrInconsistent)`）。
pub fn inspect_slot_binding(
    db: &RuntimeDb,
    slot_kind: ModelSlotKind,
) -> Result<SlotBindingInspection, ProviderRegistryError> {
    let meta = evaluate_registry_lifecycle(db)?;
    if meta.lifecycle == RegistryLifecycleState::Uninitialized {
        return Ok(SlotBindingInspection::Uninitialized);
    }
    let (_, slot_opt, providers) = load_slot_and_provider_for_verify(db, slot_kind)?;
    let Some(slot) = slot_opt else {
        return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
            "槽位 {} 缺失",
            slot_kind.as_str()
        )));
    };
    match slot {
        SlotBinding::LegacyStandalone {} => Ok(SlotBindingInspection::LegacyStandalone {
            registry_revision: meta.registry_revision,
        }),
        SlotBinding::RegistryRef {
            provider_id,
            model_id,
            expected_binding_scope,
            extras,
            fallback,
        } => {
            let Some(provider) = providers.into_iter().find(|p| p.id == provider_id) else {
                return Err(ProviderRegistryError::CorruptedOrInconsistent(format!(
                    "槽位 {} 指向不存在的供应商 {provider_id}",
                    slot_kind.as_str()
                )));
            };
            let (api_key, secret_scope) = read_provider_secret_and_scope(db, &provider.id)?;
            let has_key = api_key.is_some();
            let mut valid = true;
            let mut reason = None;
            if !provider.enabled {
                valid = false;
                reason = Some(format!("供应商「{}」已停用", provider.name));
            } else if provider.binding_scope != expected_binding_scope {
                valid = false;
                reason = Some("供应商地址或协议已变更，请重新保存槽位绑定".into());
            } else if let Err(admission_err) =
                validate_slot_admission(slot_kind, provider.protocol, &provider.base_url, &model_id)
            {
                valid = false;
                reason = Some(admission_err);
            } else if let Some(ref key) = api_key {
                if secret_scope.as_ref() != Some(&provider.binding_scope) {
                    valid = false;
                    reason = Some("密钥绑定范围不一致，请重新填写密钥".into());
                } else if requires_no_token_plan_for(slot_kind, provider.protocol)
                    && key.trim().starts_with("sk-sp-")
                {
                    valid = false;
                    reason = Some(format!(
                        "槽位 {} 不支持 sk-sp- 套餐密钥（仅大模型对话可用），请换用按量付费 sk- 密钥",
                        slot_kind.as_str()
                    ));
                }
            } else if secret_scope.is_some() {
                valid = false;
                reason = Some("密钥存储状态不一致，请重新填写密钥".into());
            } else if !(provider.protocol == ProviderProtocolFamily::LocalGateway
                && provider.key_requirement == KeyRequirement::Optional
                && is_loopback_canonical_origin(&provider.binding_scope.canonical_origin))
            {
                valid = false;
                reason = Some("缺少 API Key".into());
            }
            Ok(SlotBindingInspection::RegistryRef {
                registry_revision: meta.registry_revision,
                provider_id: provider.id,
                provider_name: provider.name,
                protocol: provider.protocol,
                base_url: provider.base_url,
                model_id,
                enabled: provider.enabled,
                has_key,
                key_revision: provider.key_revision,
                binding_scope: provider.binding_scope,
                extras,
                fallback,
                valid,
                reason,
            })
        }
    }
}

/// 面向管理路由（测连、刷新模型、Ollama `/api/show`）或备用槽的按 ID 实时核验入口。
pub fn verify_provider_outbound_target(
    db: &RuntimeDb,
    provider_id: &str,
    effective_request_url: &str,
    forbid_self_ports: &[u16],
    require_enabled: bool,
) -> Result<VerifiedOutboundTarget, ProviderRegistryError> {
    validate_provider_id(provider_id).map_err(|e| ProviderRegistryError::InvalidInput(e.into()))?;
    let _ = evaluate_registry_lifecycle(db)?;
    let provider = read_provider_record(db, provider_id)?
        .ok_or_else(|| ProviderRegistryError::ProviderNotFound(provider_id.to_owned()))?;
    verify_effective_url_and_load_secret(
        db,
        &provider,
        None,
        effective_request_url,
        forbid_self_ports,
        require_enabled,
    )
}

/// 面向“未保存草稿测连”的 URL 与动态自环端口安全校验（绝不读取任何已落盘密钥）。
pub fn verify_draft_outbound_url(
    protocol: ProviderProtocolFamily,
    effective_request_url: &str,
    forbid_self_ports: &[u16],
) -> Result<CredentialBindingScope, ProviderRegistryError> {
    let scope = compute_effective_request_scope(protocol, effective_request_url)
        .map_err(|e| ProviderRegistryError::InvalidInput(e.to_string()))?;
    if protocol == ProviderProtocolFamily::LocalGateway
        && !is_loopback_canonical_origin(&scope.canonical_origin)
    {
        return Err(ProviderRegistryError::InvalidInput(
            "本机聚合网关（local_gateway）仅允许本机回环地址".into(),
        ));
    }
    if protocol == ProviderProtocolFamily::TypeSafe && !is_typesafe_https_url(effective_request_url)
    {
        return Err(ProviderRegistryError::InvalidInput(
            "TypeSafe 官方直连仅允许官方 https://api.typesafe.ai 源站".into(),
        ));
    }
    check_not_self_loopback_port(&scope, forbid_self_ports)?;
    Ok(scope)
}
