use std::sync::atomic::AtomicBool;
use std::time::Instant;

use laser_runtime::provider_registry::SlotProbeErrorCategory;
use moss_ai_protocol::registry::{LocalGatewayPreset, ProviderProtocolFamily};
use serde_json::Value;

use super::slot_probe::{LoadedSlotProbe, SlotProbeFailure};
use super::slot_probe_trusted::{is_probe_cancelled, slot_upstream_error};
use super::{
    IMAGE_CATALOG_404, MAX_MODEL_PAGES, MAX_REFRESH_RESPONSE_BYTES, probe_transport_url,
    provider_models_base,
};
use crate::ApiService;

enum CatalogHop {
    Body(u16, Value),
    Missing,
    Failed {
        http_status: Option<u16>,
        category: SlotProbeErrorCategory,
        err: laser_contracts::draw_ai::DrawAiError,
    },
}

impl CatalogHop {
    fn failed_err(
        http_status: Option<u16>,
        category: SlotProbeErrorCategory,
        err: laser_contracts::draw_ai::DrawAiError,
    ) -> SlotProbeFailure {
        SlotProbeFailure::Upstream {
            http_status,
            category,
            message: err.message,
        }
    }
}

pub(super) struct ImageCatalogProbe {
    pub(super) status: u16,
    pub(super) in_catalog: bool,
    pub(super) in_builtin_preset: bool,
    pub(super) list_incomplete: bool,
}

impl ApiService {
    async fn catalog_hop(
        &self,
        provider_id: &str,
        official_url: &str,
        transport_override: Option<&str>,
        deadline: Instant,
        timeout_secs: u64,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
        missing_on_404: bool,
    ) -> Result<CatalogHop, SlotProbeFailure> {
        let send_url = probe_transport_url(official_url, transport_override);
        let client = crate::draw_ai_cloud::async_upstream::run_cancellable(
            cancel_rx.clone(),
            disconnect_rx.clone(),
            std::sync::Arc::clone(&shutdown),
            crate::draw_ai_cloud::async_upstream::build_async_pinned_client(
                &send_url,
                deadline,
                timeout_secs,
                true,
            ),
        )
        .await?;
        // 每次发网前按最终 URL 再核验启用态、绑定范围、密钥代次与自环端口（单鉴权头、禁重定向由客户端保证）。
        let fresh = self
            .refresh_slot_probe_secret(provider_id, official_url, None)
            .map_err(SlotProbeFailure::Http)?;
        let fetched = crate::draw_ai_cloud::async_upstream::run_cancellable(
            cancel_rx,
            disconnect_rx,
            shutdown,
            async move {
                Ok(
                    crate::draw_ai_cloud::async_upstream::async_probe_get_structured(
                        &client,
                        &send_url,
                        fresh.auth_scheme,
                        fresh.api_key.as_deref(),
                        deadline,
                        timeout_secs,
                        MAX_REFRESH_RESPONSE_BYTES,
                    )
                    .await,
                )
            },
        )
        .await?;
        Ok(match fetched {
            Ok((status, value)) => CatalogHop::Body(status, value),
            Err(probe_err) if missing_on_404 && probe_err.http_status() == Some(404) => {
                CatalogHop::Missing
            }
            Err(probe_err) => {
                let (status, category, detail) = probe_err.into_parts();
                CatalogHop::Failed {
                    http_status: status,
                    category,
                    err: slot_upstream_error(status, detail),
                }
            }
        })
    }

    async fn openrouter_image_catalog(
        &self,
        provider_id: &str,
        loaded: &LoadedSlotProbe,
        deadline: Instant,
        timeout_secs: u64,
        transport_override: Option<&str>,
        cancel_rx: &tokio::sync::watch::Receiver<bool>,
        disconnect_rx: &Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: &std::sync::Arc<AtomicBool>,
    ) -> Result<(u16, Vec<String>), SlotProbeFailure> {
        let base = provider_models_base(ProviderProtocolFamily::OpenRouter, &loaded.base_url);
        let key_url = format!("{base}/key");
        match self
            .catalog_hop(
                provider_id,
                &key_url,
                transport_override,
                deadline,
                timeout_secs,
                cancel_rx.clone(),
                disconnect_rx.clone(),
                std::sync::Arc::clone(shutdown),
                false,
            )
            .await?
        {
            CatalogHop::Body(_, _) => {}
            CatalogHop::Missing => {
                return Err(SlotProbeFailure::Upstream {
                    http_status: Some(404),
                    category: SlotProbeErrorCategory::InvalidRequest,
                    message: slot_upstream_error(Some(404), "上游返回 HTTP 404".into()).message,
                });
            }
            CatalogHop::Failed {
                http_status,
                category,
                err,
            } => return Err(CatalogHop::failed_err(http_status, category, err)),
        }
        let images_url = format!("{base}/images/models");
        match self
            .catalog_hop(
                provider_id,
                &images_url,
                transport_override,
                deadline,
                timeout_secs,
                cancel_rx.clone(),
                disconnect_rx.clone(),
                std::sync::Arc::clone(shutdown),
                true,
            )
            .await?
        {
            CatalogHop::Body(status, value) => Ok((status, collect_remote_model_ids(&value))),
            // `/images/models` 失败或 404 才回退 `/models`。列表 200 但没有目标模型时不再看 `/models`。
            CatalogHop::Missing | CatalogHop::Failed { .. } => {
                let models_url = format!("{base}/models");
                match self
                    .catalog_hop(
                        provider_id,
                        &models_url,
                        transport_override,
                        deadline,
                        timeout_secs,
                        cancel_rx.clone(),
                        disconnect_rx.clone(),
                        std::sync::Arc::clone(shutdown),
                        true,
                    )
                    .await?
                {
                    CatalogHop::Body(status, value) => {
                        Ok((status, collect_remote_model_ids(&value)))
                    }
                    CatalogHop::Missing => Err(SlotProbeFailure::Upstream {
                        http_status: Some(404),
                        category: SlotProbeErrorCategory::InvalidRequest,
                        message: IMAGE_CATALOG_404.to_owned(),
                    }),
                    CatalogHop::Failed {
                        http_status,
                        category,
                        err,
                    } => Err(CatalogHop::failed_err(http_status, category, err)),
                }
            }
        }
    }

    async fn gemini_image_catalog(
        &self,
        provider_id: &str,
        loaded: &LoadedSlotProbe,
        model_id: &str,
        deadline: Instant,
        timeout_secs: u64,
        transport_override: Option<&str>,
        cancel_rx: &tokio::sync::watch::Receiver<bool>,
        disconnect_rx: &Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: &std::sync::Arc<AtomicBool>,
    ) -> Result<(u16, Vec<String>, bool), SlotProbeFailure> {
        let root = provider_models_base(ProviderProtocolFamily::GeminiNative, &loaded.base_url);
        let mut page_token: Option<String> = None;
        let mut status = 200u16;
        let mut ids = Vec::new();
        let mut list_incomplete = false;
        for page in 0..MAX_MODEL_PAGES {
            let official = match page_token.as_deref() {
                Some(tok) => format!("{root}/v1beta/models?pageToken={tok}"),
                None => format!("{root}/v1beta/models"),
            };
            let hop = match self
                .catalog_hop(
                    provider_id,
                    &official,
                    transport_override,
                    deadline,
                    timeout_secs,
                    cancel_rx.clone(),
                    disconnect_rx.clone(),
                    std::sync::Arc::clone(shutdown),
                    true,
                )
                .await
            {
                Ok(hop) => hop,
                Err(err) if page > 0 && !is_probe_cancelled(&err) => {
                    list_incomplete = true;
                    break;
                }
                Err(err) => return Err(err),
            };
            match hop {
                CatalogHop::Body(code, value) => {
                    status = code;
                    ids.extend(collect_remote_model_ids(&value));
                    if model_is_listed(model_id, ids.iter().map(String::as_str)) {
                        break;
                    }
                    // 与模型刷新同一过滤：空 token 或带查询分隔符的 token 不再翻页。
                    let next = value
                        .get("nextPageToken")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|token| !token.is_empty() && !token.contains(['&', '?', '#', ' ']))
                        .map(str::to_owned);
                    if next.is_none() {
                        break;
                    }
                    if page + 1 == MAX_MODEL_PAGES {
                        list_incomplete = true;
                        break;
                    }
                    page_token = next;
                }
                CatalogHop::Missing if page == 0 => {
                    return Err(SlotProbeFailure::Upstream {
                        http_status: Some(404),
                        category: SlotProbeErrorCategory::InvalidRequest,
                        message: IMAGE_CATALOG_404.to_owned(),
                    });
                }
                CatalogHop::Failed {
                    http_status,
                    category,
                    err,
                } if page == 0 => return Err(CatalogHop::failed_err(http_status, category, err)),
                CatalogHop::Missing | CatalogHop::Failed { .. } => {
                    list_incomplete = true;
                    break;
                }
            }
        }
        Ok((status, ids, list_incomplete))
    }

    async fn require_catalog_page(
        &self,
        provider_id: &str,
        official_url: &str,
        transport_override: Option<&str>,
        deadline: Instant,
        timeout_secs: u64,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
    ) -> Result<(u16, Value), SlotProbeFailure> {
        match self
            .catalog_hop(
                provider_id,
                official_url,
                transport_override,
                deadline,
                timeout_secs,
                cancel_rx,
                disconnect_rx,
                shutdown,
                true,
            )
            .await?
        {
            CatalogHop::Body(status, value) => Ok((status, value)),
            CatalogHop::Missing => Err(SlotProbeFailure::Upstream {
                http_status: Some(404),
                category: SlotProbeErrorCategory::InvalidRequest,
                message: IMAGE_CATALOG_404.to_owned(),
            }),
            CatalogHop::Failed {
                http_status,
                category,
                err,
            } => Err(SlotProbeFailure::Upstream {
                http_status,
                category,
                message: err.message,
            }),
        }
    }

    /// 后续页或 Magpie 生图列表失败时返回 `None`：列表没查全，不能说模型不存在。
    /// 发网前核验失败和用户取消仍原样上抛。
    async fn followup_catalog_page(
        &self,
        provider_id: &str,
        official_url: &str,
        transport_override: Option<&str>,
        deadline: Instant,
        timeout_secs: u64,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
    ) -> Result<Option<(u16, Value)>, SlotProbeFailure> {
        match self
            .catalog_hop(
                provider_id,
                official_url,
                transport_override,
                deadline,
                timeout_secs,
                cancel_rx,
                disconnect_rx,
                shutdown,
                true,
            )
            .await
        {
            Ok(CatalogHop::Body(status, value)) => Ok(Some((status, value))),
            Ok(CatalogHop::Missing) | Ok(CatalogHop::Failed { .. }) => Ok(None),
            Err(SlotProbeFailure::Probe(err))
                if err.code == laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled =>
            {
                Err(SlotProbeFailure::Probe(err))
            }
            Err(SlotProbeFailure::Probe(_)) => Ok(None),
            Err(err) => Err(err),
        }
    }

    async fn magpie_image_catalog(
        &self,
        provider_id: &str,
        loaded: &LoadedSlotProbe,
        model_id: &str,
        deadline: Instant,
        timeout_secs: u64,
        transport_override: Option<&str>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
    ) -> Result<(u16, Vec<String>, bool), SlotProbeFailure> {
        let (status, mut ids) = self
            .require_catalog_page(
                provider_id,
                &loaded.official_url,
                transport_override,
                deadline,
                timeout_secs,
                cancel_rx.clone(),
                disconnect_rx.clone(),
                std::sync::Arc::clone(&shutdown),
            )
            .await
            .map(|(status, value)| (status, collect_remote_model_ids(&value)))?;
        if model_is_listed(model_id, ids.iter().map(String::as_str)) {
            return Ok((status, ids, false));
        }
        let image_url = format!("{}?kind=image", loaded.official_url);
        match self
            .followup_catalog_page(
                provider_id,
                &image_url,
                transport_override,
                deadline,
                timeout_secs,
                cancel_rx,
                disconnect_rx,
                shutdown,
            )
            .await?
        {
            Some((_, value)) => {
                ids.extend(collect_remote_model_ids(&value));
                Ok((status, ids, false))
            }
            None => Ok((status, ids, true)),
        }
    }

    async fn paged_compat_image_catalog(
        &self,
        provider_id: &str,
        loaded: &LoadedSlotProbe,
        model_id: &str,
        deadline: Instant,
        timeout_secs: u64,
        transport_override: Option<&str>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
    ) -> Result<(u16, Vec<String>, bool), SlotProbeFailure> {
        let mut after: Option<String> = None;
        let mut status = 200u16;
        let mut ids = Vec::new();
        let mut list_incomplete = false;
        for page in 0..MAX_MODEL_PAGES {
            let url = match after.as_deref() {
                Some(last) => format!("{}?after={last}", loaded.official_url),
                None => loaded.official_url.clone(),
            };
            let page_body = if page == 0 {
                Some(
                    self.require_catalog_page(
                        provider_id,
                        &url,
                        transport_override,
                        deadline,
                        timeout_secs,
                        cancel_rx.clone(),
                        disconnect_rx.clone(),
                        std::sync::Arc::clone(&shutdown),
                    )
                    .await?,
                )
            } else {
                self.followup_catalog_page(
                    provider_id,
                    &url,
                    transport_override,
                    deadline,
                    timeout_secs,
                    cancel_rx.clone(),
                    disconnect_rx.clone(),
                    std::sync::Arc::clone(&shutdown),
                )
                .await?
            };
            let Some((code, value)) = page_body else {
                list_incomplete = true;
                break;
            };
            status = code;
            ids.extend(collect_remote_model_ids(&value));
            if model_is_listed(model_id, ids.iter().map(String::as_str)) {
                break;
            }
            // 与模型刷新同一翻页：`has_more` + `last_id`，共享本次 10 秒预算，最多 5 页。
            let has_more = value
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let last_id = value
                .get("last_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|token| !token.is_empty() && !token.contains(['&', '?', '#', ' ']))
                .map(str::to_owned);
            if !has_more || last_id.is_none() {
                break;
            }
            after = last_id;
            if page + 1 == MAX_MODEL_PAGES {
                list_incomplete = true;
            }
        }
        Ok((status, ids, list_incomplete))
    }

    pub(super) async fn get_image_catalog(
        &self,
        provider_id: &str,
        loaded: &LoadedSlotProbe,
        model_id: &str,
        deadline: Instant,
        timeout_secs: u64,
        transport_override: Option<&str>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
    ) -> Result<ImageCatalogProbe, SlotProbeFailure> {
        let (status, remote, fetched_incomplete) =
            if loaded.protocol == ProviderProtocolFamily::OpenRouter {
                let (status, remote) = self
                    .openrouter_image_catalog(
                        provider_id,
                        loaded,
                        deadline,
                        timeout_secs,
                        transport_override,
                        &cancel_rx,
                        &disconnect_rx,
                        &shutdown,
                    )
                    .await?;
                (status, remote, false)
            } else if loaded.protocol == ProviderProtocolFamily::GeminiNative {
                self.gemini_image_catalog(
                    provider_id,
                    loaded,
                    model_id,
                    deadline,
                    timeout_secs,
                    transport_override,
                    &cancel_rx,
                    &disconnect_rx,
                    &shutdown,
                )
                .await?
            } else if loaded.protocol == ProviderProtocolFamily::LocalGateway
                && loaded.gateway_preset == Some(LocalGatewayPreset::Magpie)
            {
                self.magpie_image_catalog(
                    provider_id,
                    loaded,
                    model_id,
                    deadline,
                    timeout_secs,
                    transport_override,
                    cancel_rx,
                    disconnect_rx,
                    shutdown,
                )
                .await?
            } else if matches!(
                loaded.protocol,
                ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::DashScope
            ) {
                self.paged_compat_image_catalog(
                    provider_id,
                    loaded,
                    model_id,
                    deadline,
                    timeout_secs,
                    transport_override,
                    cancel_rx,
                    disconnect_rx,
                    shutdown,
                )
                .await?
            } else {
                match self
                    .catalog_hop(
                        provider_id,
                        &loaded.official_url,
                        transport_override,
                        deadline,
                        timeout_secs,
                        cancel_rx,
                        disconnect_rx,
                        shutdown,
                        true,
                    )
                    .await?
                {
                    CatalogHop::Body(status, value) => {
                        (status, collect_remote_model_ids(&value), false)
                    }
                    CatalogHop::Missing => {
                        return Err(SlotProbeFailure::Upstream {
                            http_status: Some(404),
                            category: SlotProbeErrorCategory::InvalidRequest,
                            message: IMAGE_CATALOG_404.to_owned(),
                        });
                    }
                    CatalogHop::Failed {
                        http_status,
                        category,
                        err,
                    } => {
                        return Err(SlotProbeFailure::Upstream {
                            http_status,
                            category,
                            message: err.message,
                        });
                    }
                }
            };
        // `in_catalog` 只看本次远端列表。已保存模型和内置预设都不算命中。
        // 列表没查全时也不能把内置预设当成「确认不在列表里」。
        let in_catalog = model_is_listed(model_id, remote.iter().map(String::as_str));
        let list_incomplete = fetched_incomplete && !in_catalog;
        let in_builtin_preset = !in_catalog
            && !list_incomplete
            && model_is_listed(model_id, preset_model_ids(loaded.vendor_id.as_deref()));
        Ok(ImageCatalogProbe {
            status,
            in_catalog,
            in_builtin_preset,
            list_incomplete,
        })
    }
}

/// 生图测模型的主列表地址。Gemini 不带 `pageSize=1`（检查时另按 `nextPageToken` 翻页）。
/// OpenRouter 主列表是 `/images/models`；密钥是否有效由检查流程先打 `/key`，不靠这份列表。
pub(super) fn image_catalog_url(
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
) -> Result<String, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    match protocol {
        ProviderProtocolFamily::GeminiNative => {
            let root = provider_models_base(protocol, trimmed);
            Ok(format!("{root}/v1beta/models"))
        }
        ProviderProtocolFamily::LocalGateway
            if gateway_preset == Some(LocalGatewayPreset::Ollama) =>
        {
            let root = trimmed
                .strip_suffix("/v1")
                .unwrap_or(trimmed)
                .trim_end_matches('/');
            Ok(format!("{root}/api/tags"))
        }
        ProviderProtocolFamily::OpenRouter => Ok(format!(
            "{}/images/models",
            provider_models_base(protocol, trimmed)
        )),
        ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::LocalGateway => Ok(format!(
            "{}/models",
            provider_models_base(protocol, trimmed)
        )),
        ProviderProtocolFamily::TypeSafe
        | ProviderProtocolFamily::DoubaoWs
        | ProviderProtocolFamily::EdgeTts
        | ProviderProtocolFamily::GptSovits
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::FishAudio
        | ProviderProtocolFamily::ElevenLabs
        | ProviderProtocolFamily::AssemblyAi => Err("当前协议不支持生图模型列表检查".into()),
    }
}

fn collect_remote_model_ids(value: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_item = |item: &Value| {
        if let Some(text) = item.as_str() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_owned());
            }
            return;
        }
        for key in ["id", "name", "model"] {
            if let Some(text) = item.get(key).and_then(Value::as_str) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_owned());
                }
            }
        }
    };
    if let Some(items) = value.as_array() {
        for item in items {
            push_item(item);
        }
    }
    for key in ["data", "models"] {
        if let Some(items) = value.get(key).and_then(Value::as_array) {
            for item in items {
                push_item(item);
            }
        }
    }
    out
}

fn model_is_listed<'a>(model: &str, ids: impl IntoIterator<Item = &'a str>) -> bool {
    let model = model.trim();
    ids.into_iter().any(|candidate| {
        let candidate = candidate.trim();
        candidate == model || candidate.strip_prefix("models/") == Some(model)
    })
}

fn preset_model_ids(vendor_id: Option<&str>) -> Vec<&str> {
    vendor_id
        .and_then(moss_ai_protocol::catalog::find_vendor)
        .map(|vendor| vendor.static_models.iter().map(|spec| spec.id).collect())
        .unwrap_or_default()
}
