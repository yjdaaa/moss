use std::time::{Duration, Instant};

use laser_runtime::jev_feedback::OfficialCloudJevOrigin;
use laser_runtime::provider_registry::{
    ProviderRegistryError, merge_provider_models, now_ms, read_provider_record,
    read_registry_snapshot, registry_write_lock, verify_provider_outbound_target,
};
use moss_ai_protocol::capability::{ProviderModelEntry, parse_compat_model_entry};
use moss_ai_protocol::registry::{LocalGatewayPreset, ProviderProtocolFamily};
use serde_json::{Value, json};

use super::models_fetch::fetch_provider_models_async;
use super::{MAX_PROVIDER_BODY_BYTES, provider_models_base, registry_error_json};
use crate::ApiService;
use crate::http::{failure, http_json, success};

const MODELS_REFRESH_TOTAL_TIMEOUT: Duration = Duration::from_secs(20);

pub(crate) struct PreparedAiModelsRefresh {
    provider_id: String,
    permit: crate::ai_tasks::SlowPermit,
}

pub(super) enum RefreshFetchError {
    Cancelled,
    Registry(ProviderRegistryError),
    Upstream(String),
}

impl ApiService {
    /// 模型刷新前置鉴权、请求体上限校验与非阻塞慢探测许可抢占（`provider_admin_probe = 2`，满额立即 429）。
    pub(crate) fn prepare_ai_provider_models_refresh(
        &self,
        provider_id: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Result<PreparedAiModelsRefresh, Vec<u8>> {
        if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
            return Err(denied);
        }
        if body.len() > MAX_PROVIDER_BODY_BYTES {
            return Err(http_json(400, failure("请求体过大", None)));
        }
        let Some(permit) = self.ai_probe_permits.try_acquire() else {
            return Err(http_json(
                429,
                failure(
                    "当前已有过多测试连接或模型刷新在进行，请稍后再试",
                    Some(json!({"error_code": "ai_probe_busy"})),
                ),
            ));
        };
        Ok(PreparedAiModelsRefresh {
            provider_id: provider_id.to_owned(),
            permit,
        })
    }

    /// 三级模型发现刷新（docs/developer/api-contracts/ai-providers.md §3.2c）：每次发网前按最终有效 URL 实时复核启用态、绑定范围、密钥代次与动态自环端口，
    /// 锁外经 Tokio 异步客户端在共享总截止时间（20 秒）内拉取，并由 `tokio::select!` 实时响应客户端 TCP 断连与停机取消，
    /// 事务内再次核对目标一致性后合并并保留手工条目与能力覆写。
    pub(crate) fn execute_ai_provider_models_refresh(
        &self,
        prepared: PreparedAiModelsRefresh,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Vec<u8> {
        let PreparedAiModelsRefresh {
            provider_id,
            permit,
        } = prepared;
        let _permit = permit;
        let provider_id = provider_id.as_str();
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let forbid_ports = self.self_forbid_loopback_ports();

        // 1. 持短锁做首次校验并固定本次刷新的目标指纹（binding_scope + key_revision），随即释放全部锁
        let initial_target = {
            let db = match db_mutex.lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            let record = match read_provider_record(&db, provider_id) {
                Ok(Some(r)) => r,
                Ok(None) => {
                    return registry_error_json(&ProviderRegistryError::ProviderNotFound(
                        provider_id.to_owned(),
                    ));
                }
                Err(err) => return registry_error_json(&err),
            };
            let probe_url = match record.protocol {
                ProviderProtocolFamily::DoubaoWs
                | ProviderProtocolFamily::EdgeTts
                | ProviderProtocolFamily::GptSovits
                | ProviderProtocolFamily::Deepgram
                | ProviderProtocolFamily::FishAudio
                | ProviderProtocolFamily::ElevenLabs
                | ProviderProtocolFamily::AssemblyAi => record.base_url.clone(),
                ProviderProtocolFamily::GeminiNative => format!(
                    "{}/v1beta/models",
                    provider_models_base(record.protocol, &record.base_url)
                ),
                ProviderProtocolFamily::LocalGateway
                    if record.gateway_preset == Some(LocalGatewayPreset::Ollama) =>
                {
                    let models_base = provider_models_base(record.protocol, &record.base_url);
                    let root = models_base
                        .strip_suffix("/v1")
                        .unwrap_or(&models_base)
                        .trim_end_matches('/');
                    format!("{root}/api/tags")
                }
                ProviderProtocolFamily::TypeSafe
                | ProviderProtocolFamily::OpenRouter
                | ProviderProtocolFamily::DashScope
                | ProviderProtocolFamily::OpenAiCompat
                | ProviderProtocolFamily::LocalGateway => format!(
                    "{}/models",
                    provider_models_base(record.protocol, &record.base_url)
                ),
            };
            match verify_provider_outbound_target(&db, provider_id, &probe_url, &forbid_ports, true)
            {
                Ok(t) => t,
                Err(err) => return registry_error_json(&err),
            }
        };

        let initial_scope = initial_target.binding_scope.clone();
        let initial_key_rev = initial_target.key_revision;
        let disconnect_for_hop = disconnect_rx.clone();
        let disconnect_for_after = disconnect_rx.clone();

        // 每次真正发网前重新持短锁核验：启用态、最终有效 URL 绑定范围、密钥代次、实时自环端口及客户端是否断连
        let verify_hop = |effective_url: &str| -> Result<
            laser_runtime::provider_registry::VerifiedOutboundTarget,
            RefreshFetchError,
        > {
            if self.is_shutdown_requested()
                || disconnect_for_hop.as_ref().is_some_and(|rx| *rx.borrow())
            {
                return Err(RefreshFetchError::Cancelled);
            }
            let live_ports = self.self_forbid_loopback_ports();
            let db = db_mutex.lock().map_err(|_| {
                RefreshFetchError::Registry(ProviderRegistryError::CorruptedOrInconsistent(
                    "运行时数据库锁失败".into(),
                ))
            })?;
            let hop =
                verify_provider_outbound_target(&db, provider_id, effective_url, &live_ports, true)
                    .map_err(RefreshFetchError::Registry)?;
            if hop.binding_scope != initial_scope || hop.key_revision != initial_key_rev {
                let current_rev = read_registry_snapshot(&db)
                    .map(|s| s.registry_revision)
                    .unwrap_or(0);
                return Err(RefreshFetchError::Registry(
                    ProviderRegistryError::RevisionConflict {
                        current_revision: current_rev,
                    },
                ));
            }
            Ok(hop)
        };

        // 2. 锁外执行协议族专属三级异步发现（每一跳 HTTP 前均经过 verify_hop 门禁，全程受 tokio::select! 断连/关停中断）
        let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let shutdown = std::sync::Arc::clone(&self.shutdown_requested);
        let total_deadline = Instant::now() + MODELS_REFRESH_TOTAL_TIMEOUT;
        let rt = match self.ai_runtime() {
            Ok(rt) => rt,
            Err(msg) => return http_json(500, failure(msg, None)),
        };
        let fetch_outcome = rt.block_on(async {
            crate::draw_ai_cloud::async_upstream::run_cancellable(
                cancel_rx,
                disconnect_rx,
                shutdown,
                async {
                    Ok(fetch_provider_models_async(
                        initial_target.protocol,
                        initial_target.gateway_preset,
                        &initial_target.base_url,
                        total_deadline,
                        &verify_hop,
                        #[cfg(test)]
                        self.jev_endpoint_override.as_deref(),
                    )
                    .await)
                },
            )
            .await
        });

        let (discovered, partial_refresh) = match fetch_outcome {
            Ok(Ok(pair)) => pair,
            Ok(Err(RefreshFetchError::Cancelled)) | Err(_) => {
                return http_json(
                    409,
                    failure(
                        "模型刷新已取消",
                        Some(json!({"error_code": "draw_ai_cancelled"})),
                    ),
                );
            }
            Ok(Err(RefreshFetchError::Registry(err))) => return registry_error_json(&err),
            Ok(Err(RefreshFetchError::Upstream(detail))) => {
                return http_json(
                    502,
                    failure(
                        format!("刷新模型列表失败：{detail}"),
                        Some(json!({"error_code": "provider_refresh_failed"})),
                    ),
                );
            }
        };

        if self.is_shutdown_requested()
            || disconnect_for_after.as_ref().is_some_and(|rx| *rx.borrow())
        {
            return http_json(
                409,
                failure(
                    "模型刷新已取消",
                    Some(json!({"error_code": "draw_ai_cancelled"})),
                ),
            );
        }

        // 3. 在统一锁下以最新库记录核对目标一致后合并写回（不冲掉并发编辑的手填模型与 capability_overrides）
        let _reg_guard = match registry_write_lock().lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
        };
        let db = match db_mutex.lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match merge_provider_models(
            &db,
            provider_id,
            &initial_scope,
            initial_key_rev,
            &discovered,
            partial_refresh,
            now_ms(),
        ) {
            Ok(res) => http_json(
                200,
                success(json!({
                    "registry_revision": res.registry_revision,
                    "partial_refresh": partial_refresh,
                    "discovered_count": discovered.len(),
                    "provider": res.data,
                })),
            ),
            Err(err) => registry_error_json(&err),
        }
    }
}

pub(super) fn parse_compat_list(val: &Value, magpie_image_kind: bool) -> Vec<ProviderModelEntry> {
    let items = val
        .get("data")
        .or_else(|| val.get("models"))
        .and_then(Value::as_array);
    let Some(items) = items else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| parse_compat_model_entry(item, magpie_image_kind))
        .collect()
}

pub(super) fn parse_gemini_models_page(val: &Value) -> Vec<ProviderModelEntry> {
    let Some(items) = val.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(raw_name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Ok(clean_id) = moss_ai_protocol::registry::validate_gemini_model_id(raw_name) else {
            continue;
        };
        let inferred = moss_ai_protocol::capability::infer_from_model_id(clean_id);
        let mut endpoints = inferred.endpoints;
        if !endpoints
            .contains(&moss_ai_protocol::capability::ModelEndpointKind::GeminiGenerateContent)
        {
            endpoints.push(moss_ai_protocol::capability::ModelEndpointKind::GeminiGenerateContent);
        }
        let display_name = item
            .get("displayName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        out.push(ProviderModelEntry {
            id: clean_id.to_owned(),
            display_name,
            source: moss_ai_protocol::capability::ProviderModelSource::Upstream,
            detected_capabilities: inferred.capabilities,
            supported_endpoints: endpoints,
            provenance: inferred.provenance,
            capability_overrides: None,
        });
    }
    out
}

fn map_static_capability(cap: &str) -> Option<moss_ai_protocol::capability::ModelCapability> {
    use moss_ai_protocol::capability::ModelCapability;
    match cap {
        "chat" => Some(ModelCapability::Chat),
        "tool_use" => Some(ModelCapability::ToolUse),
        "vision" => Some(ModelCapability::Vision),
        "image_gen" => Some(ModelCapability::ImageGen),
        "image_edit" => Some(ModelCapability::ImageEdit),
        "reasoning" => Some(ModelCapability::Reasoning),
        "tts" => Some(ModelCapability::Tts),
        "asr" => Some(ModelCapability::Asr),
        _ => None,
    }
}

/// 从 Rank 0 静态目录读取离线预设，供专用语音协议和 TypeSafe 列表不可用时使用。
pub(super) fn catalog_static_model_entries(vendor_id: &str) -> Vec<ProviderModelEntry> {
    let Some(vendor) = moss_ai_protocol::catalog::find_vendor(vendor_id) else {
        return Vec::new();
    };
    vendor
        .static_models
        .iter()
        .map(|spec| ProviderModelEntry {
            id: spec.id.to_owned(),
            display_name: Some(spec.label.to_owned()),
            source: moss_ai_protocol::capability::ProviderModelSource::Upstream,
            detected_capabilities: spec
                .capabilities
                .iter()
                .filter_map(|cap| map_static_capability(cap))
                .collect(),
            supported_endpoints: Vec::new(),
            provenance: moss_ai_protocol::capability::CapabilityProvenance::HeuristicRule,
            capability_overrides: None,
        })
        .collect()
}

pub(super) fn typesafe_preset_model_entries() -> Vec<ProviderModelEntry> {
    catalog_static_model_entries("typesafe")
}

// Jev 只用于决策。即使上游声明了能力或端点，也不引入通用模型推断。
pub(super) fn parse_typesafe_models(value: &Value) -> Vec<ProviderModelEntry> {
    use moss_ai_protocol::capability::{CapabilityProvenance, ProviderModelSource};

    let Some(items) = value.get("data").unwrap_or(value).as_array() else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    items
        .iter()
        .filter_map(|item| {
            let raw = item.get("id")?.as_str()?;
            let id = OfficialCloudJevOrigin::TypeSafe
                .validate_model(raw)
                .ok()?
                .into_string();
            if !seen.insert(id.clone()) {
                return None;
            }
            let display_name = ["display_name", "name"]
                .into_iter()
                .filter_map(|key| item.get(key)?.as_str().map(str::trim))
                .find(|name| {
                    !name.is_empty()
                        && name.chars().count() <= 80
                        && !name.chars().any(char::is_control)
                })
                .map(str::to_owned);
            Some(ProviderModelEntry {
                id,
                display_name,
                source: ProviderModelSource::Upstream,
                detected_capabilities: Vec::new(),
                supported_endpoints: Vec::new(),
                provenance: CapabilityProvenance::UpstreamMetadata,
                capability_overrides: None,
            })
        })
        .collect()
}
