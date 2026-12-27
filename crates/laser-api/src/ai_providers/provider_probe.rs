use std::time::Instant;

use laser_runtime::provider_registry::{
    ProviderRegistryError, evaluate_registry_lifecycle, read_provider_record,
    verify_draft_outbound_url, verify_provider_outbound_target,
};
use moss_ai_protocol::registry::{KeyRequirement, LocalGatewayPreset, ProviderProtocolFamily};
use serde::Deserialize;
use serde_json::{Value, json};

#[cfg(test)]
use super::MAX_SMALL_PROBE_BYTES;
use super::{
    MAX_PROVIDER_BODY_BYTES, MAX_REFRESH_RESPONSE_BYTES, PROBE_TIMEOUT, probe_transport_url,
    provider_models_base, registry_error_json,
};
use crate::ApiService;
use crate::http::{failure, http_json, parse_json_object, success};

pub(super) fn provider_probe_budget(
    _protocol: ProviderProtocolFamily,
    started: Instant,
) -> (Instant, u64) {
    (started + PROBE_TIMEOUT, PROBE_TIMEOUT.as_secs())
}

#[derive(Debug)]
pub(super) enum ProviderTestEndpointError {
    Unsupported(&'static str),
    InvalidInput(&'static str),
}

enum AccountProbe {
    Passed { status_code: u16 },
    NoModelList,
}

fn provider_test_reject(err: ProviderTestEndpointError) -> Vec<u8> {
    match err {
        ProviderTestEndpointError::Unsupported(msg) => http_json(
            400,
            failure(
                msg,
                Some(json!({"error_code": "provider_test_unsupported_protocol"})),
            ),
        ),
        ProviderTestEndpointError::InvalidInput(msg) => http_json(
            400,
            failure(msg, Some(json!({"error_code": "invalid_input"}))),
        ),
    }
}

pub(super) fn provider_test_endpoint(
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
) -> Result<String, ProviderTestEndpointError> {
    let trimmed = base_url.trim().trim_end_matches('/');
    match protocol {
        ProviderProtocolFamily::OpenRouter => Ok(format!("{trimmed}/key")),
        ProviderProtocolFamily::TypeSafe => {
            let url = format!("{}/models", provider_models_base(protocol, trimmed));
            // 免费账号检查只允许官方模型列表，拒绝自定义路径与付费决策端点。
            if !moss_ai_protocol::url::validate_provider_base_url(protocol, &url)
                .is_ok_and(|parsed| parsed.path() == "/v1/models")
            {
                return Err(ProviderTestEndpointError::InvalidInput(
                    "TypeSafe 账号检查仅允许官方 /v1/models 端点",
                ));
            }
            Ok(url)
        }
        ProviderProtocolFamily::DashScope => {
            let api_base = moss_ai_protocol::url::dashscope_api_base_url(trimmed);
            let prefix = api_base.strip_suffix("/api/v1").unwrap_or(trimmed);
            Ok(format!("{prefix}/compatible-mode/v1/models"))
        }
        ProviderProtocolFamily::GeminiNative => {
            let root = trimmed
                .strip_suffix("/v1beta/models")
                .or_else(|| trimmed.strip_suffix("/v1beta"))
                .unwrap_or(trimmed)
                .trim_end_matches('/');
            Ok(format!("{root}/v1beta/models?pageSize=1"))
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
        ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => {
            Ok(format!("{trimmed}/models"))
        }
        ProviderProtocolFamily::DoubaoWs => Err(ProviderTestEndpointError::Unsupported(
            "豆包语音（WebSocket 流式）不支持通用 HTTP 测试连接，请在语音设置中试听或识别验证",
        )),
        ProviderProtocolFamily::EdgeTts => Err(ProviderTestEndpointError::Unsupported(
            "微软 Edge 在线朗读（WebSocket 免密）不支持通用 HTTP 测试连接，请在语音设置中试听验证",
        )),
        ProviderProtocolFamily::GptSovits => Err(ProviderTestEndpointError::Unsupported(
            "自建克隆（GPT-SoVITS / IndexTTS）无免付费健康检查端点，不支持通用 HTTP 测试连接，请在语音设置中试听验证",
        )),
        ProviderProtocolFamily::Deepgram => Err(ProviderTestEndpointError::Unsupported(
            "Deepgram 请在「语音识别」或「语音合成」里点「测试模型」验证：会发 1 秒测试音频或合成一个单词，费用极少",
        )),
        ProviderProtocolFamily::FishAudio => Err(ProviderTestEndpointError::Unsupported(
            "Fish Audio 请在「语音合成」里点「测试模型」试听验证：会合成“你好”两个字",
        )),
        ProviderProtocolFamily::ElevenLabs => Err(ProviderTestEndpointError::Unsupported(
            "ElevenLabs 请在「语音合成」里点「测试模型」试听验证：会合成“你好”两个字",
        )),
        ProviderProtocolFamily::AssemblyAi => Err(ProviderTestEndpointError::Unsupported(
            "AssemblyAI 请在「语音识别」里点「测试模型」验证：会发 1 秒测试音频，费用极少",
        )),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderTestDraft {
    protocol: ProviderProtocolFamily,
    #[serde(default)]
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: String,
    key_requirement: KeyRequirement,
    #[serde(default)]
    api_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderTestRequest {
    #[serde(default)]
    provider_id: Option<String>,
    #[serde(default)]
    draft: Option<ProviderTestDraft>,
}

pub(crate) struct PreparedAiProvidersTest {
    req: ProviderTestRequest,
    permit: crate::ai_tasks::SlowPermit,
}

impl ApiService {
    /// 测连前置鉴权、字段校验与非阻塞慢探测许可抢占（`provider_admin_probe = 2`，满额立即 429）。
    pub(crate) fn prepare_ai_providers_test(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Result<PreparedAiProvidersTest, Vec<u8>> {
        if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
            return Err(denied);
        }
        let obj = parse_json_object(body, MAX_PROVIDER_BODY_BYTES)
            .map_err(|err| http_json(400, failure(err, None)))?;
        let req: ProviderTestRequest = serde_json::from_value(Value::Object(obj))
            .map_err(|err| http_json(400, failure(format!("请求字段不合法：{err}"), None)))?;
        let Some(permit) = self.ai_probe_permits.try_acquire() else {
            return Err(http_json(
                429,
                failure(
                    "当前已有过多测试连接或模型刷新在进行，请稍后再试",
                    Some(json!({"error_code": "ai_probe_busy"})),
                ),
            ));
        };
        Ok(PreparedAiProvidersTest { req, permit })
    }

    /// 测连执行体（已归还 HTTP `ConnPermit`，支持客户端 TCP 断连 / 停机在 ≤ 200ms 内中断异步 I/O）。
    pub(crate) fn execute_ai_providers_test(
        &self,
        prepared: PreparedAiProvidersTest,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Vec<u8> {
        let rt = match self.ai_runtime() {
            Ok(rt) => rt,
            Err(msg) => return http_json(500, failure(msg, None)),
        };
        let PreparedAiProvidersTest { req, permit } = prepared;
        let forbid_ports = self.self_forbid_loopback_ports();
        let started = Instant::now();
        let shutdown = std::sync::Arc::clone(&self.shutdown_requested);
        let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        #[cfg(test)]
        let transport_override = self.jev_endpoint_override.clone();
        #[cfg(not(test))]
        let transport_override: Option<String> = None;

        let result: Result<Vec<u8>, Vec<u8>> = rt.block_on(async move {
            let _permit = permit;
            let (deadline, timeout_secs);
            let (protocol, effective_url, client, auth_scheme, api_key) =
                match (req.provider_id, req.draft) {
                    (Some(pid), None) => {
                        let Some(db_mutex) = self.runtime_db.as_ref() else {
                            return Err(http_json(503, failure("运行时数据库未启用", None)));
                        };
                        // 先持短锁读取目标 URL 并做预检，随即释放锁再做限时异步 DNS 解析与固定客户端（I7）
                        let (url, protocol) = {
                            let db = db_mutex
                                .lock()
                                .map_err(|_| http_json(500, failure("运行时数据库锁失败", None)))?;
                            let record = match read_provider_record(&db, &pid) {
                                Ok(Some(r)) => r,
                                Ok(None) => {
                                    return Err(registry_error_json(
                                        &ProviderRegistryError::ProviderNotFound(pid),
                                    ));
                                }
                                Err(err) => return Err(registry_error_json(&err)),
                            };
                            let url = match provider_test_endpoint(
                                record.protocol,
                                record.gateway_preset,
                                &record.base_url,
                            ) {
                                Ok(url) => url,
                                Err(err) => {
                                    // 仍先核验账本完整性与绑定范围，确保 A01/A03 篡改或损坏优先 fail-closed（0 次发网）
                                    if let Err(registry_err) = verify_provider_outbound_target(
                                        &db,
                                        &pid,
                                        &record.base_url,
                                        &forbid_ports,
                                        true,
                                    ) {
                                        return Err(registry_error_json(&registry_err));
                                    }
                                    return Err(provider_test_reject(err));
                                }
                            };
                            if let Err(err) = verify_provider_outbound_target(
                                &db,
                                &pid,
                                &url,
                                &forbid_ports,
                                true,
                            ) {
                                return Err(registry_error_json(&err));
                            }
                            (url, record.protocol)
                        };
                        (deadline, timeout_secs) = provider_probe_budget(protocol, started);
                        let send_url = probe_transport_url(&url, transport_override.as_deref());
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
                        .await
                        .map_err(|err| {
                            http_json(
                                err.code.http_status(),
                                failure(
                                    err.message,
                                    Some(json!({"error_code": err.code.as_str()})),
                                ),
                            )
                        })?;
                        // 紧邻实际发送前再次核验启用态、密钥代次与实时自环端口（锁外发网）
                        let live_ports = self.self_forbid_loopback_ports();
                        let target = {
                            let db = db_mutex
                                .lock()
                                .map_err(|_| http_json(500, failure("运行时数据库锁失败", None)))?;
                            verify_provider_outbound_target(&db, &pid, &url, &live_ports, true)
                                .map_err(|err| registry_error_json(&err))?
                        };
                        (
                            target.protocol,
                            send_url,
                            client,
                            target.auth_header_scheme,
                            target.api_key().map(str::to_owned),
                        )
                    }
                    (None, Some(draft)) => {
                        // I6：草稿测连同样受全局账本损坏门禁保护，账本异常时立即阻断（0 次外发请求）
                        if let Some(db_mutex) = self.runtime_db.as_ref() {
                            let db = db_mutex
                                .lock()
                                .map_err(|_| http_json(500, failure("运行时数据库锁失败", None)))?;
                            if let Err(err) = evaluate_registry_lifecycle(&db) {
                                return Err(registry_error_json(&err));
                            }
                        }
                        (deadline, timeout_secs) = provider_probe_budget(draft.protocol, started);
                        let url = match provider_test_endpoint(
                            draft.protocol,
                            draft.gateway_preset,
                            &draft.base_url,
                        ) {
                            Ok(url) => url,
                            Err(err) => return Err(provider_test_reject(err)),
                        };
                        if draft.key_requirement == KeyRequirement::Optional
                            && !draft.protocol.allows_optional_key()
                        {
                            return Err(http_json(400, failure("当前协议不支持免密测试", None)));
                        }
                        if let Err(err) =
                            verify_draft_outbound_url(draft.protocol, &url, &forbid_ports)
                        {
                            return Err(registry_error_json(&err));
                        }
                        let cleaned_key = draft
                            .api_key
                            .as_deref()
                            .map(str::trim)
                            .filter(|k| !k.is_empty())
                            .map(str::to_owned);
                        if draft.key_requirement == KeyRequirement::Required
                            && cleaned_key.is_none()
                        {
                            return Err(http_json(
                                400,
                                failure("请先填写 API Key 再测试连接", None),
                            ));
                        }
                        let send_url = probe_transport_url(&url, transport_override.as_deref());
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
                        .await
                        .map_err(|err| {
                            http_json(
                                err.code.http_status(),
                                failure(
                                    err.message,
                                    Some(json!({"error_code": err.code.as_str()})),
                                ),
                            )
                        })?;
                        // 紧邻实际发送前再核验实时自环端口与账本状态
                        let live_ports = self.self_forbid_loopback_ports();
                        if let Err(err) =
                            verify_draft_outbound_url(draft.protocol, &url, &live_ports)
                        {
                            return Err(registry_error_json(&err));
                        }
                        if let Some(db_mutex) = self.runtime_db.as_ref() {
                            let db = db_mutex
                                .lock()
                                .map_err(|_| http_json(500, failure("运行时数据库锁失败", None)))?;
                            if let Err(err) = evaluate_registry_lifecycle(&db) {
                                return Err(registry_error_json(&err));
                            }
                        }
                        (
                            draft.protocol,
                            send_url,
                            client,
                            draft.protocol.auth_header_scheme(),
                            cleaned_key,
                        )
                    }
                    _ => {
                        return Err(http_json(
                            400,
                            failure("请仅提供 provider_id 或 draft 其中一项", None),
                        ));
                    }
                };

            let probe_res = crate::draw_ai_cloud::async_upstream::run_cancellable(
                cancel_rx,
                disconnect_rx,
                shutdown,
                async move {
                    let res = match protocol {
                        ProviderProtocolFamily::DoubaoWs
                        | ProviderProtocolFamily::EdgeTts
                        | ProviderProtocolFamily::GptSovits
                        | ProviderProtocolFamily::Deepgram
                        | ProviderProtocolFamily::FishAudio
                        | ProviderProtocolFamily::ElevenLabs
                        | ProviderProtocolFamily::AssemblyAi => {
                            Err((None, "当前协议不支持通用 HTTP 测试连接".to_owned()))
                        }
                        ProviderProtocolFamily::OpenRouter
                        | ProviderProtocolFamily::TypeSafe
                        | ProviderProtocolFamily::OpenAiCompat
                        | ProviderProtocolFamily::DashScope
                        | ProviderProtocolFamily::GeminiNative
                        | ProviderProtocolFamily::LocalGateway => {
                            crate::draw_ai_cloud::async_upstream::async_probe_get_with_client(
                                &client,
                                &effective_url,
                                auth_scheme,
                                api_key.as_deref(),
                                deadline,
                                timeout_secs,
                                MAX_REFRESH_RESPONSE_BYTES,
                            )
                            .await
                        }
                    };
                    match res {
                        Ok((status_code, _)) => Ok(AccountProbe::Passed { status_code }),
                        Err((Some(404), _)) => Ok(AccountProbe::NoModelList),
                        Err((_, detail)) => Err(laser_contracts::draw_ai::DrawAiError::new(
                            laser_contracts::draw_ai::DrawAiErrorCode::DrawAiUpstreamFailed,
                            detail,
                        )),
                    }
                },
            )
            .await;

            match probe_res {
                Ok(AccountProbe::Passed { status_code }) => Ok(http_json(
                    200,
                    success(json!({
                        "ok": true,
                        "mode": "account_only",
                        "protocol": protocol.as_str(),
                        "http_status": status_code,
                        "elapsed_ms": started.elapsed().as_millis() as u64,
                        "message": "账号检查通过，未测试具体模型",
                    })),
                )),
                Ok(AccountProbe::NoModelList) => Ok(http_json(
                    502,
                    failure(
                        "这家不提供模型列表，请到具体功能里测试模型",
                        Some(json!({"error_code": "provider_test_failed", "http_status": 404})),
                    ),
                )),
                Err(err)
                    if err.code == laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled =>
                {
                    Ok(http_json(
                        409,
                        failure(
                            "测试连接已取消",
                            Some(json!({"error_code": "draw_ai_cancelled"})),
                        ),
                    ))
                }
                Err(err) => Ok(http_json(
                    502,
                    failure(
                        format!("测试连接失败：{}", err.message),
                        Some(json!({"error_code": "provider_test_failed"})),
                    ),
                )),
            }
        });
        match result {
            Ok(resp) | Err(resp) => resp,
        }
    }
}

/// 直接单测用的 7 分类探针。`/api/jev/test` 与激光反馈槽位各自发同一份题，不经过这里。
#[cfg(test)]
pub(crate) async fn probe_typesafe_systemone_async(
    client: &reqwest::Client,
    effective_url: &str,
    auth_scheme: moss_ai_protocol::registry::AuthHeaderScheme,
    api_key: Option<&str>,
    model: &str,
    deadline: Instant,
    timeout_secs: u64,
) -> Result<(u16, Value), (Option<u16>, String)> {
    let payload = crate::feedback::jev_test_probe_payload(model);
    let (status, val) = crate::draw_ai_cloud::async_upstream::async_probe_post_json_with_client(
        client,
        effective_url,
        auth_scheme,
        api_key,
        &payload,
        deadline,
        timeout_secs,
        MAX_SMALL_PROBE_BYTES,
    )
    .await?;
    crate::feedback::validate_jev_test_probe_response(&val).map_err(|_| {
        (
            Some(status),
            "TypeSafe System One 响应缺少有效的决策答案结构".to_owned(),
        )
    })?;
    Ok((status, val))
}
