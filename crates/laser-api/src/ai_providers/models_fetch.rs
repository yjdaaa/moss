use std::time::{Duration, Instant};

use moss_ai_protocol::capability::{
    ProviderModelEntry, parse_ollama_show_capabilities, parse_openrouter_models,
};
use moss_ai_protocol::registry::{LocalGatewayPreset, ProviderProtocolFamily};
use serde_json::{Value, json};

use super::models_refresh::{
    RefreshFetchError, catalog_static_model_entries, parse_compat_list, parse_gemini_models_page,
    parse_typesafe_models, typesafe_preset_model_entries,
};
use super::{
    MAX_MODEL_PAGES, MAX_REFRESH_RESPONSE_BYTES, MAX_SMALL_PROBE_BYTES, PROBE_TIMEOUT,
    provider_models_base,
};

const OPENROUTER_REFRESH_BUDGET: Duration = Duration::from_secs(8);
const OLLAMA_SHOW_BUDGET: Duration = Duration::from_secs(3);
const MAX_OLLAMA_SHOW_MODELS: usize = 24;

pub(super) async fn fetch_provider_models_async<F>(
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
    total_deadline: Instant,
    verify_hop: &F,
    #[cfg(test)] typesafe_test_origin: Option<&str>,
) -> Result<(Vec<ProviderModelEntry>, bool), RefreshFetchError>
where
    F: Fn(
        &str,
    )
        -> Result<laser_runtime::provider_registry::VerifiedOutboundTarget, RefreshFetchError>,
{
    use crate::draw_ai_cloud::async_upstream::{
        async_probe_get_with_client, async_probe_post_json_with_client, build_async_pinned_client,
    };

    let models_base = provider_models_base(protocol, base_url);
    let hop_deadline = |cap: Duration| -> Option<Instant> {
        let now = Instant::now();
        if now >= total_deadline {
            None
        } else {
            Some((now + cap).min(total_deadline))
        }
    };

    match protocol {
        ProviderProtocolFamily::TypeSafe => {
            let models_url = format!("{models_base}/models");
            let fallback = || Ok((typesafe_preset_model_entries(), true));
            let Some(deadline) = hop_deadline(PROBE_TIMEOUT) else {
                return fallback();
            };
            // 测试只替换传输源站，账本两次核验始终使用真实官方 URL。
            #[cfg(test)]
            let transport_url = {
                let origin = typesafe_test_origin.expect("TypeSafe 刷新测试必须提供回环服务");
                let mut url = reqwest::Url::parse(origin).unwrap();
                assert_eq!(url.host_str(), Some("127.0.0.1"));
                url.set_path(reqwest::Url::parse(&models_url).unwrap().path());
                url
            };
            #[cfg(not(test))]
            let transport_url = &models_url;
            let Ok(client) = build_async_pinned_client(
                transport_url.as_str(),
                deadline,
                PROBE_TIMEOUT.as_secs(),
                true,
            )
            .await
            else {
                return fallback();
            };
            let hop = verify_hop(&models_url)?;
            match async_probe_get_with_client(
                &client,
                transport_url.as_str(),
                hop.auth_header_scheme,
                hop.api_key(),
                deadline,
                PROBE_TIMEOUT.as_secs(),
                MAX_REFRESH_RESPONSE_BYTES,
            )
            .await
            {
                Ok((_, value)) => {
                    let models = parse_typesafe_models(&value);
                    if models.is_empty() {
                        fallback()
                    } else {
                        Ok((models, false))
                    }
                }
                Err((Some(401 | 403), detail)) => Err(RefreshFetchError::Upstream(format!(
                    "{detail}，请检查 TypeSafe API Key 和访问权限"
                ))),
                Err((Some(300..=499), detail)) => Err(RefreshFetchError::Upstream(detail)),
                Err(_) => fallback(),
            }
        }
        ProviderProtocolFamily::DoubaoWs => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("doubao"), false))
        }
        ProviderProtocolFamily::EdgeTts => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("edge_tts"), false))
        }
        ProviderProtocolFamily::GptSovits => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("gpt_sovits"), false))
        }
        ProviderProtocolFamily::Deepgram => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("deepgram"), false))
        }
        ProviderProtocolFamily::FishAudio => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("fish_audio"), false))
        }
        ProviderProtocolFamily::ElevenLabs => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("elevenlabs"), false))
        }
        ProviderProtocolFamily::AssemblyAi => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("assemblyai"), false))
        }
        ProviderProtocolFamily::OpenRouter => {
            let or_deadline = (Instant::now() + OPENROUTER_REFRESH_BUDGET).min(total_deadline);
            let main_url = format!("{models_base}/models");
            let client = build_async_pinned_client(&main_url, or_deadline, 8, true)
                .await
                .map_err(|e| RefreshFetchError::Upstream(e.message))?;
            // I7：完成 DNS 解析固定客户端后，紧邻发送再核验启用态、密钥代次与实时端口
            let hop1 = verify_hop(&main_url)?;
            let (_, val1) = async_probe_get_with_client(
                &client,
                &main_url,
                hop1.auth_header_scheme,
                hop1.api_key(),
                or_deadline,
                8,
                MAX_REFRESH_RESPONSE_BYTES,
            )
            .await
            .map_err(|(_, detail)| RefreshFetchError::Upstream(detail))?;

            // 共享 8 秒预算内再拉取 /images/models 融合生图/改图端点（固定客户端后紧邻发送复核）
            let mut partial = false;
            let val2 = if or_deadline
                .checked_duration_since(Instant::now())
                .is_some_and(|d| !d.is_zero())
            {
                let img_url = format!("{models_base}/images/models");
                if let Ok(c2) = build_async_pinned_client(&img_url, or_deadline, 8, true).await {
                    let hop2 = verify_hop(&img_url)?;
                    match async_probe_get_with_client(
                        &c2,
                        &img_url,
                        hop2.auth_header_scheme,
                        hop2.api_key(),
                        or_deadline,
                        8,
                        MAX_REFRESH_RESPONSE_BYTES,
                    )
                    .await
                    {
                        Ok((_, v2)) => Some(v2),
                        Err(_) => {
                            partial = true;
                            None
                        }
                    }
                } else {
                    partial = true;
                    None
                }
            } else {
                partial = true;
                None
            };
            let entries = parse_openrouter_models(Some(&val1), val2.as_ref());
            Ok((entries, partial))
        }
        ProviderProtocolFamily::LocalGateway
            if gateway_preset == Some(LocalGatewayPreset::Magpie) =>
        {
            let main_url = format!("{models_base}/models");
            let d1 = hop_deadline(PROBE_TIMEOUT).ok_or_else(|| {
                RefreshFetchError::Upstream("拉取 Magpie /models 列表超时".into())
            })?;
            let client = build_async_pinned_client(&main_url, d1, PROBE_TIMEOUT.as_secs(), true)
                .await
                .map_err(|e| RefreshFetchError::Upstream(e.message))?;
            let hop1 = verify_hop(&main_url)?;
            let (_, chat_val) = async_probe_get_with_client(
                &client,
                &main_url,
                hop1.auth_header_scheme,
                hop1.api_key(),
                d1,
                PROBE_TIMEOUT.as_secs(),
                MAX_REFRESH_RESPONSE_BYTES,
            )
            .await
            .map_err(|(_, detail)| RefreshFetchError::Upstream(detail))?;
            let mut entries = parse_compat_list(&chat_val, false);

            // 按 yetone/magpie 接入规范显式拉取 /models?kind=image，固定客户端后紧邻发送复核
            let img_url = format!("{models_base}/models?kind=image");
            if let Some(d2) = hop_deadline(PROBE_TIMEOUT)
                && let Ok(c2) =
                    build_async_pinned_client(&img_url, d2, PROBE_TIMEOUT.as_secs(), true).await
            {
                let hop2 = verify_hop(&img_url)?;
                if let Ok((_, img_val)) = async_probe_get_with_client(
                    &c2,
                    &img_url,
                    hop2.auth_header_scheme,
                    hop2.api_key(),
                    d2,
                    PROBE_TIMEOUT.as_secs(),
                    MAX_REFRESH_RESPONSE_BYTES,
                )
                .await
                {
                    for img_entry in parse_compat_list(&img_val, true) {
                        if let Some(existing) = entries.iter_mut().find(|e| e.id == img_entry.id) {
                            for cap in img_entry.detected_capabilities {
                                if !existing.detected_capabilities.contains(&cap) {
                                    existing.detected_capabilities.push(cap);
                                }
                            }
                            for ep in img_entry.supported_endpoints {
                                if !existing.supported_endpoints.contains(&ep) {
                                    existing.supported_endpoints.push(ep);
                                }
                            }
                            existing.provenance =
                                moss_ai_protocol::capability::CapabilityProvenance::UpstreamMetadata;
                        } else {
                            entries.push(img_entry);
                        }
                    }
                }
            }
            Ok((entries, false))
        }
        ProviderProtocolFamily::LocalGateway
            if gateway_preset == Some(LocalGatewayPreset::Ollama) =>
        {
            // 先查同源 /api/tags，失败回退 /v1/models（每次完成固定客户端后紧邻发送复核）
            let root = models_base
                .strip_suffix("/v1")
                .unwrap_or(&models_base)
                .trim_end_matches('/');
            let tags_url = format!("{root}/api/tags");
            let d_tags = hop_deadline(PROBE_TIMEOUT)
                .ok_or_else(|| RefreshFetchError::Upstream("拉取 Ollama 模型列表超时".into()))?;
            let client =
                build_async_pinned_client(&tags_url, d_tags, PROBE_TIMEOUT.as_secs(), true)
                    .await
                    .map_err(|e| RefreshFetchError::Upstream(e.message))?;
            let hop_tags = verify_hop(&tags_url)?;
            let mut entries = match async_probe_get_with_client(
                &client,
                &tags_url,
                hop_tags.auth_header_scheme,
                hop_tags.api_key(),
                d_tags,
                PROBE_TIMEOUT.as_secs(),
                MAX_REFRESH_RESPONSE_BYTES,
            )
            .await
            {
                Ok((_, val)) => {
                    let mut list = Vec::new();
                    if let Some(models) = val.get("models").and_then(Value::as_array) {
                        for item in models {
                            if let Some(name) = item
                                .get("name")
                                .or_else(|| item.get("model"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                let inferred =
                                    moss_ai_protocol::capability::infer_from_model_id(name);
                                list.push(ProviderModelEntry {
                                    id: name.to_owned(),
                                    display_name: None,
                                    source:
                                        moss_ai_protocol::capability::ProviderModelSource::Upstream,
                                    detected_capabilities: inferred.capabilities,
                                    supported_endpoints: inferred.endpoints,
                                    provenance: inferred.provenance,
                                    capability_overrides: None,
                                });
                            }
                        }
                    }
                    list
                }
                Err(_) => {
                    let v1_url = format!("{models_base}/models");
                    let d_v1 = hop_deadline(PROBE_TIMEOUT).ok_or_else(|| {
                        RefreshFetchError::Upstream("拉取 Ollama 模型列表超时".into())
                    })?;
                    let c_v1 =
                        build_async_pinned_client(&v1_url, d_v1, PROBE_TIMEOUT.as_secs(), true)
                            .await
                            .map_err(|e| RefreshFetchError::Upstream(e.message))?;
                    let hop_v1 = verify_hop(&v1_url)?;
                    let (_, val) = async_probe_get_with_client(
                        &c_v1,
                        &v1_url,
                        hop_v1.auth_header_scheme,
                        hop_v1.api_key(),
                        d_v1,
                        PROBE_TIMEOUT.as_secs(),
                        MAX_REFRESH_RESPONSE_BYTES,
                    )
                    .await
                    .map_err(|(_, detail)| RefreshFetchError::Upstream(detail))?;
                    parse_compat_list(&val, false)
                }
            };

            // 3 秒预算（且受总截止时间约束）内有界调用同源 POST /api/show 读取原生 capabilities
            let show_deadline = (Instant::now() + OLLAMA_SHOW_BUDGET).min(total_deadline);
            let show_url = format!("{root}/api/show");
            for entry in entries.iter_mut().take(MAX_OLLAMA_SHOW_MODELS) {
                let Some(rem) = show_deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                if rem.is_zero() {
                    break;
                }
                if let Ok(c_show) = build_async_pinned_client(
                    &show_url,
                    show_deadline,
                    OLLAMA_SHOW_BUDGET.as_secs(),
                    true,
                )
                .await
                {
                    let hop_show = verify_hop(&show_url)?;
                    if let Ok((_, show_val)) = async_probe_post_json_with_client(
                        &c_show,
                        &show_url,
                        hop_show.auth_header_scheme,
                        hop_show.api_key(),
                        &json!({"model": entry.id}),
                        show_deadline,
                        OLLAMA_SHOW_BUDGET.as_secs(),
                        MAX_SMALL_PROBE_BYTES,
                    )
                    .await
                    {
                        *entry = parse_ollama_show_capabilities(&entry.id, &show_val);
                    }
                }
            }
            Ok((entries, false))
        }
        ProviderProtocolFamily::GeminiNative => {
            let mut all = Vec::new();
            let mut page_token: Option<String> = None;
            let mut partial = false;
            for page in 0..MAX_MODEL_PAGES {
                let Some(d) = hop_deadline(PROBE_TIMEOUT) else {
                    if page == 0 {
                        return Err(RefreshFetchError::Upstream(
                            "拉取 Gemini 模型列表超时".into(),
                        ));
                    }
                    partial = true;
                    break;
                };
                let url = match page_token.as_deref() {
                    Some(tok) => format!("{models_base}/v1beta/models?pageToken={tok}"),
                    None => format!("{models_base}/v1beta/models"),
                };
                let client =
                    match build_async_pinned_client(&url, d, PROBE_TIMEOUT.as_secs(), true).await {
                        Ok(c) => c,
                        Err(e) if page == 0 => return Err(RefreshFetchError::Upstream(e.message)),
                        Err(_) => {
                            partial = true;
                            break;
                        }
                    };
                let hop = verify_hop(&url)?;
                match async_probe_get_with_client(
                    &client,
                    &url,
                    hop.auth_header_scheme,
                    hop.api_key(),
                    d,
                    PROBE_TIMEOUT.as_secs(),
                    MAX_REFRESH_RESPONSE_BYTES,
                )
                .await
                {
                    Ok((_, val)) => {
                        all.extend(parse_gemini_models_page(&val));
                        let next_tok = val
                            .get("nextPageToken")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty() && !s.contains(['&', '?', '#', ' ']))
                            .map(str::to_owned);
                        if next_tok.is_none() {
                            break;
                        }
                        page_token = next_tok;
                        if page + 1 == MAX_MODEL_PAGES {
                            partial = true;
                        }
                    }
                    Err((_, e)) if page == 0 => return Err(RefreshFetchError::Upstream(e)),
                    Err(_) => {
                        partial = true;
                        break;
                    }
                }
            }
            Ok((all, partial))
        }
        ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::LocalGateway => {
            let mut all = Vec::new();
            let mut after: Option<String> = None;
            let mut partial = false;
            for page in 0..MAX_MODEL_PAGES {
                let Some(d) = hop_deadline(PROBE_TIMEOUT) else {
                    if page == 0 {
                        return Err(RefreshFetchError::Upstream("拉取模型列表超时".into()));
                    }
                    partial = true;
                    break;
                };
                let url = match after.as_deref() {
                    Some(last) => format!("{models_base}/models?after={last}"),
                    None => format!("{models_base}/models"),
                };
                let client =
                    match build_async_pinned_client(&url, d, PROBE_TIMEOUT.as_secs(), true).await {
                        Ok(c) => c,
                        Err(e) if page == 0 => return Err(RefreshFetchError::Upstream(e.message)),
                        Err(_) => {
                            partial = true;
                            break;
                        }
                    };
                let hop = verify_hop(&url)?;
                match async_probe_get_with_client(
                    &client,
                    &url,
                    hop.auth_header_scheme,
                    hop.api_key(),
                    d,
                    PROBE_TIMEOUT.as_secs(),
                    MAX_REFRESH_RESPONSE_BYTES,
                )
                .await
                {
                    Ok((_, val)) => {
                        let page_items = parse_compat_list(&val, false);
                        all.extend(page_items);
                        let has_more = val
                            .get("has_more")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let last_id = val
                            .get("last_id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty() && !s.contains(['&', '?', '#', ' ']))
                            .map(str::to_owned);
                        if !has_more || last_id.is_none() {
                            break;
                        }
                        after = last_id;
                        if page + 1 == MAX_MODEL_PAGES {
                            partial = true;
                        }
                    }
                    Err((_, e)) if page == 0 => return Err(RefreshFetchError::Upstream(e)),
                    Err(_) => {
                        partial = true;
                        break;
                    }
                }
            }
            Ok((all, partial))
        }
    }
}
