//! 创作画板 Phase 3 真正可中断的异步上游执行层（Chat 多模态 / Gemini 原生 / 百炼版本分流异步轮询 / 异步无鉴权防 SSRF 下载）。
//!
//! 关键安全与架构约束（docs/developer/safety/ai-providers.md §4.14，断言 A09 / A10 / A12）：
//! 1. 付费生图 / 改图 / 异步提交客户端全部 `disable_retries: true`，**绝不在失败后跨协议重发**；
//! 2. 异步任务 `POST` 提交严格 **≤ 1 次**，轮询阶段遇网络抖动或 5xx 仅继续查同一 `task_id`，绝不重新提交（A09）；
//! 3. 所有 `reqwest` 请求、DNS 解析与轮询睡眠均运行在 `tokio::select!` 之下，取消、TCP 断连或关停信号可在 ≤ 200 ms 内丢弃在途 I/O；
//! 4. 协议层返回的受限原始字节 `Vec<u8>`（≤ 20 MiB）全部经 `laser_core::craft_post::decode_limited` 校验最大长边（≤ 4096）并灰度清洗。

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use image::GrayImage;
use laser_contracts::draw_ai::{
    DRAW_AI_MAX_IMAGE_BYTES, DrawAiError, DrawAiErrorCode, DrawAiSizeMm,
};
use moss_ai_protocol::http_client::{HttpClientOptions, async_client_builder};
use moss_ai_protocol::image_async_task::{
    AsyncTaskPollStep, DashScopeImageRoute, async_poll_interval, build_dashscope_async_submit_body,
    dashscope_async_submit_url, dashscope_task_poll_url, parse_dashscope_async_submit_response,
    parse_dashscope_poll_response, resolve_dashscope_image_route,
};
use moss_ai_protocol::image_chat::{
    ChatImageExtractOptions, ExtractedChatImage, build_chat_image_request,
    decode_bounded_base64_image, decode_image_data_url_bounded, extract_chat_multimodal_image,
};
use moss_ai_protocol::image_gemini::{
    build_gemini_image_request, build_gemini_text_request, extract_gemini_image_bytes,
    extract_gemini_text, gemini_generate_content_url, nearest_gemini_aspect_ratio,
};
use moss_ai_protocol::registry::{ImageApiDialect, ProviderProtocolFamily};
use moss_ai_protocol::ssrf::{
    allowed_resolved_addresses, is_loopback_host, validate_media_download_url,
};
use reqwest::Url;
use serde_json::{Value, json};

use super::{
    UPSTREAM_MAX_RESPONSE_BYTES, encode_png, nearest_aspect_ratio, png_bytes,
    upstream_status_message,
};

#[derive(Debug, Clone)]
pub(crate) struct AsyncDrawTarget {
    pub protocol: ProviderProtocolFamily,
    pub base_url: String,
    pub api_key: Option<String>,
    pub strict_local_gateway: bool,
    pub model: String,
    pub image_dialect: ImageApiDialect,
    /// 模型目录明确声明仅支持 Chat 多模态生图（不含 ImagesEndpoint）时为 `true`。
    pub model_prefers_chat_image: bool,
    pub credential_fingerprint: u64,
    /// 账本来源已核验的绑定范围；每个真实发送 URL 都必须重算并与之一致（`None` 仅旧独立配置）。
    pub verified_scope: Option<moss_ai_protocol::registry::CredentialBindingScope>,
    pub forbid_ports: Vec<u16>,
    pub timeout_secs: u64,
    #[cfg(test)]
    pub poll_interval_override_ms: Option<u64>,
}

impl AsyncDrawTarget {
    /// 发送前最后一道门：账本来源下，即将交给 HTTP 客户端的最终 URL（含异步任务轮询）必须落在已核验范围内，
    /// 否则拒发（外发 0 次），杜绝“校验用的 URL”与“实发 URL”分叉。
    pub(super) fn guard_url(&self, url: &str) -> Result<(), DrawAiError> {
        let Some(scope) = self.verified_scope.as_ref() else {
            return Ok(());
        };
        laser_runtime::provider_registry::verify_request_url_in_scope(
            self.protocol,
            scope,
            url,
            &self.forbid_ports,
        )
        .map_err(|err| DrawAiError::new(DrawAiErrorCode::InvalidSettings, err.user_message()))
    }

    /// 账本来源凡指向本机回环地址（无论 `local_gateway` 还是其他协议族）均强制同源静态路径白名单。
    fn enforce_strict_loopback_media_path(&self) -> bool {
        self.strict_local_gateway
            || (self.verified_scope.is_some()
                && Url::parse(self.base_url.trim())
                    .ok()
                    .and_then(|u| u.host_str().map(is_loopback_host))
                    .unwrap_or(false))
    }
}

/// 经范围核验后再建立锁定地址的异步客户端（所有账本来源的真实发送点统一走这里）。
pub(crate) async fn build_target_client(
    target: &AsyncDrawTarget,
    url: &str,
    deadline: Instant,
) -> Result<reqwest::Client, DrawAiError> {
    target.guard_url(url)?;
    build_async_pinned_client(url, deadline, target.timeout_secs, true).await
}

#[derive(Debug)]
pub(crate) enum AsyncReadError {
    HttpStatus {
        status: u16,
        body: String,
    },
    /// 建连失败或首包前传输超时：无状态文本槽（`draw_text`）在共享 2 次预算与同一截止时间内允许单层切备。
    TransportFailover(DrawAiError),
    Fatal(DrawAiError),
}

impl AsyncReadError {
    pub(crate) fn into_draw_error(self) -> DrawAiError {
        match self {
            Self::Fatal(err) | Self::TransportFailover(err) => err,
            Self::HttpStatus { status, .. } => DrawAiError::new(
                DrawAiErrorCode::DrawAiUpstreamFailed,
                upstream_status_message(status),
            ),
        }
    }

    pub(super) fn allows_draw_text_failover(&self) -> bool {
        match self {
            Self::TransportFailover(_) => true,
            Self::HttpStatus { status, .. } => {
                moss_ai_protocol::error::UpstreamError::is_transient_status(*status)
            }
            Self::Fatal(_) => false,
        }
    }
}

pub(super) fn text_chat_url(protocol: ProviderProtocolFamily, base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    match protocol {
        ProviderProtocolFamily::DashScope => {
            let api = moss_ai_protocol::url::dashscope_api_base_url(trimmed);
            let prefix = api.strip_suffix("/api/v1").unwrap_or(trimmed);
            format!("{prefix}/compatible-mode/v1/chat/completions")
        }
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::LocalGateway
        | ProviderProtocolFamily::GeminiNative
        | ProviderProtocolFamily::TypeSafe
        | ProviderProtocolFamily::DoubaoWs
        | ProviderProtocolFamily::EdgeTts
        | ProviderProtocolFamily::GptSovits
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::FishAudio
        | ProviderProtocolFamily::ElevenLabs
        | ProviderProtocolFamily::AssemblyAi => joined_url(trimmed, "chat/completions"),
    }
}

fn timeout_error(timeout_secs: u64) -> DrawAiError {
    DrawAiError::new(
        DrawAiErrorCode::DrawAiUpstreamTimeout,
        format!("AI 服务超过 {timeout_secs} 秒没有返回结果，请重试"),
    )
}

/// 建连上限。总预算不超过 10 秒时比外层 `tokio::time::timeout` 短 2 秒（至少 1 秒），
/// 让连接黑洞先命中 reqwest 的 `connect_timeout`；20 秒 / 30 秒探针仍以 10 秒为建连上限。
pub(crate) fn probe_connect_timeout(remaining: Duration) -> Duration {
    if remaining <= Duration::from_secs(10) {
        remaining
            .saturating_sub(Duration::from_secs(2))
            .max(Duration::from_secs(1))
    } else {
        Duration::from_secs(10)
    }
}

/// 探针与反馈的传输错误文案。先看建连，再看总时限，避免建连超时被当成「请求已发出」。
pub(crate) fn describe_probe_io(is_connect: bool, is_timeout: bool, timeout_secs: u64) -> String {
    let connect_secs = probe_connect_timeout(Duration::from_secs(timeout_secs)).as_secs();
    if is_connect && is_timeout {
        format!("{connect_secs} 秒内连不上服务器（请检查网络、代理或端口）")
    } else if is_connect {
        "无法连接到目标地址（请检查服务是否启动、端口和网络）".to_owned()
    } else if is_timeout {
        format!("已发出请求，{timeout_secs} 秒内没有结果")
    } else {
        "请求失败（网络或 TLS 校验错误）".to_owned()
    }
}

pub(crate) fn probe_io_error_message(err: &reqwest::Error, timeout_secs: u64) -> String {
    describe_probe_io(err.is_connect(), err.is_timeout(), timeout_secs)
}

fn cancelled_error() -> DrawAiError {
    DrawAiError::new(
        DrawAiErrorCode::DrawAiCancelled,
        "已取消等待（云端已受理的异步生图可能仍计费）",
    )
}

fn invalid_output(message: impl Into<String>) -> DrawAiError {
    DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, message)
}

fn remaining_until(deadline: Instant, timeout_secs: u64) -> Result<Duration, DrawAiError> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| timeout_error(timeout_secs))
}

/// 异步构造并固定 `localhost` 回环 IP 的 `reqwest::Client`（全程可被 `tokio::select!` 中断）。
pub(crate) async fn build_async_pinned_client(
    raw_url: &str,
    deadline: Instant,
    timeout_secs: u64,
    disable_retries: bool,
) -> Result<reqwest::Client, DrawAiError> {
    let parsed = Url::parse(raw_url.trim())
        .map_err(|_| DrawAiError::new(DrawAiErrorCode::InvalidSettings, "请求地址格式无效"))?;
    let host = parsed.host_str().unwrap_or_default();
    let loopback = is_loopback_host(host);

    let pinned_addrs = if host.eq_ignore_ascii_case("localhost") {
        let port = parsed.port_or_known_default().ok_or_else(|| {
            DrawAiError::new(DrawAiErrorCode::InvalidSettings, "地址缺少有效端口")
        })?;
        let rem = remaining_until(deadline, timeout_secs)?;
        let iter = tokio::time::timeout(rem, tokio::net::lookup_host(("localhost", port)))
            .await
            .map_err(|_| timeout_error(timeout_secs))?
            .map_err(|_| {
                DrawAiError::new(
                    DrawAiErrorCode::DrawAiUpstreamFailed,
                    "无法解析 localhost 地址",
                )
            })?;
        let addrs: Vec<SocketAddr> = iter.collect();
        if addrs.is_empty() || addrs.iter().any(|a| !a.ip().is_loopback()) {
            return Err(DrawAiError::new(
                DrawAiErrorCode::InvalidSettings,
                "localhost 解析到非回环 IP，已拦截（防 hosts 劫持）",
            ));
        }
        Some(addrs)
    } else {
        None
    };

    let rem = remaining_until(deadline, timeout_secs)?;
    // 建连上限严格短于本次剩余总时限（10 秒探针为 8 秒），外层 timeout 只负责「连上之后没结果」。
    let mut builder = async_client_builder(HttpClientOptions {
        connect_timeout: probe_connect_timeout(rem),
        no_proxy: loopback,
        disable_retries,
    })
    .timeout(rem);

    if let Some(addrs) = pinned_addrs {
        builder = builder.resolve_to_addrs("localhost", &addrs);
    }

    builder
        .build()
        .map_err(|_| DrawAiError::new(DrawAiErrorCode::DrawAiUpstreamFailed, "无法创建网络客户端"))
}

/// 按协议族唯一确定的 `AuthHeaderScheme` 注入单个 HTTP 鉴权头（严禁任何分支同时附带两个鉴权头）。
pub(crate) fn apply_auth_header_scheme(
    builder: reqwest::RequestBuilder,
    auth_scheme: moss_ai_protocol::registry::AuthHeaderScheme,
    api_key: Option<&str>,
) -> Result<reqwest::RequestBuilder, &'static str> {
    use moss_ai_protocol::registry::AuthHeaderScheme;
    let key = api_key.map(str::trim).filter(|k| !k.is_empty());
    match auth_scheme {
        AuthHeaderScheme::AuthorizationBearer => Ok(match key {
            Some(k) => builder.bearer_auth(k),
            None => builder,
        }),
        AuthHeaderScheme::AuthorizationToken
        | AuthHeaderScheme::AuthorizationRaw
        | AuthHeaderScheme::XiApiKey => Err("专用语音协议在语音客户端里鉴权，不走通用 HTTP 上游"),
        AuthHeaderScheme::XGoogApiKey => Ok(match key {
            Some(k) => builder.header("x-goog-api-key", k),
            None => builder,
        }),
        AuthHeaderScheme::None => Ok(builder),
        AuthHeaderScheme::DoubaoApiKeyOrPair => Err("豆包语音 WebSocket 协议不走 HTTP 上游鉴权"),
    }
}

/// 直接复用 `protocol.auth_header_scheme()` 注入单一 HTTP 鉴权头，杜绝双头并喷或跨协议误用。
pub(crate) fn apply_protocol_auth(
    builder: reqwest::RequestBuilder,
    protocol: ProviderProtocolFamily,
    api_key: Option<&str>,
) -> Result<reqwest::RequestBuilder, DrawAiError> {
    apply_auth_header_scheme(builder, protocol.auth_header_scheme(), api_key)
        .map_err(|msg| DrawAiError::new(DrawAiErrorCode::InvalidSettings, msg))
}

async fn send_and_read_json(
    req: reqwest::RequestBuilder,
    max_bytes: usize,
    deadline: Instant,
    timeout_secs: u64,
    check_embedded_error: bool,
    probe_copy: bool,
) -> Result<Value, AsyncReadError> {
    send_and_read_json_with_status(
        req,
        max_bytes,
        deadline,
        timeout_secs,
        check_embedded_error,
        probe_copy,
    )
    .await
    .map(|(_, value)| value)
}

async fn send_and_read_json_with_status(
    req: reqwest::RequestBuilder,
    max_bytes: usize,
    deadline: Instant,
    timeout_secs: u64,
    check_embedded_error: bool,
    probe_copy: bool,
) -> Result<(u16, Value), AsyncReadError> {
    let budget_error = |secs| {
        if probe_copy {
            DrawAiError::new(
                DrawAiErrorCode::DrawAiUpstreamTimeout,
                describe_probe_io(false, true, secs),
            )
        } else {
            timeout_error(secs)
        }
    };
    let rem = deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| AsyncReadError::Fatal(budget_error(timeout_secs)))?;
    let mut resp = tokio::time::timeout(rem, req.send())
        .await
        .map_err(|_| {
            // 建连黑洞已由更短的 connect_timeout 返回；这里是连上之后的总时限。
            AsyncReadError::TransportFailover(budget_error(timeout_secs))
        })?
        .map_err(|err| classify_send_error(&err, timeout_secs, probe_copy))?;

    let status = resp.status();
    if status.is_redirection() {
        return Err(AsyncReadError::Fatal(DrawAiError::new(
            DrawAiErrorCode::DrawAiUpstreamFailed,
            upstream_status_message(status.as_u16()),
        )));
    }
    let code = status.as_u16();
    if !status.is_success() {
        // 确定性 4xx 即使读正文超时，也保持确定性拒绝分类，不误判为超时（A07 口径一致）
        let mut snippet = Vec::new();
        let err_deadline = Instant::now() + Duration::from_secs(2);
        let read_limit = deadline.min(err_deadline);
        while let Some(rem_err) = read_limit.checked_duration_since(Instant::now()) {
            if snippet.len() >= 8 * 1024 {
                break;
            }
            match tokio::time::timeout(rem_err, resp.chunk()).await {
                Ok(Ok(Some(chunk))) => {
                    let take = chunk.len().min(8 * 1024 - snippet.len());
                    snippet.extend_from_slice(&chunk[..take]);
                }
                _ => break,
            }
        }
        return Err(AsyncReadError::HttpStatus {
            status: code,
            body: String::from_utf8_lossy(&snippet).into_owned(),
        });
    }

    let mut body = Vec::new();
    loop {
        let rem_chunk = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| AsyncReadError::Fatal(budget_error(timeout_secs)))?;
        let next = tokio::time::timeout(rem_chunk, resp.chunk())
            .await
            .map_err(|_| AsyncReadError::Fatal(budget_error(timeout_secs)))?
            .map_err(|_| {
                AsyncReadError::Fatal(DrawAiError::new(
                    DrawAiErrorCode::DrawAiInvalidOutput,
                    "读取 AI 服务响应失败",
                ))
            })?;
        let Some(chunk) = next else {
            break;
        };
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return Err(AsyncReadError::Fatal(invalid_output(
                "AI 服务返回的数据太大",
            )));
        }
        body.extend_from_slice(&chunk);
    }

    let value: Value = serde_json::from_slice(&body)
        .map_err(|_| AsyncReadError::Fatal(invalid_output("AI 服务返回的不是合法 JSON")))?;
    if check_embedded_error && moss_ai_protocol::dialect::has_embedded_upstream_error(&value) {
        return Err(AsyncReadError::Fatal(DrawAiError::new(
            DrawAiErrorCode::DrawAiUpstreamFailed,
            "模型服务返回了错误信息（请检查密钥、模型名或描述）",
        )));
    }
    Ok((code, value))
}

/// 异步 POST JSON 通用发送（供画板文本与指令解析复用，可随时被 `tokio::select!` 取消）。
pub(crate) async fn post_json_async(
    target: &AsyncDrawTarget,
    url: &str,
    payload: &Value,
    max_bytes: usize,
    deadline: Instant,
) -> Result<Value, AsyncReadError> {
    post_json_inner(target, url, payload, max_bytes, deadline, false).await
}

/// 把 reqwest 发送错误分成建连、超时和其它。
/// `is_timeout()`（含建连超时）一律是 `DrawAiUpstreamTimeout`。
/// 探针文案只在 `probe_copy` 时使用；日常生图 / 文字仍是「AI 服务超过 N 秒没有返回结果，请重试」。
fn classify_send_error(
    err: &reqwest::Error,
    timeout_secs: u64,
    probe_copy: bool,
) -> AsyncReadError {
    if err.is_timeout() {
        let draw = if probe_copy {
            DrawAiError::new(
                DrawAiErrorCode::DrawAiUpstreamTimeout,
                probe_io_error_message(err, timeout_secs),
            )
        } else {
            timeout_error(timeout_secs)
        };
        AsyncReadError::TransportFailover(draw)
    } else if err.is_connect() {
        let message = if probe_copy {
            probe_io_error_message(err, timeout_secs)
        } else {
            "无法连接到目标地址（请检查服务是否启动、端口和网络）".to_owned()
        };
        AsyncReadError::TransportFailover(DrawAiError::new(
            DrawAiErrorCode::DrawAiUpstreamFailed,
            message,
        ))
    } else {
        let message = if probe_copy {
            probe_io_error_message(err, timeout_secs)
        } else {
            "请求失败（网络或 TLS 校验错误）".to_owned()
        };
        AsyncReadError::Fatal(DrawAiError::new(
            DrawAiErrorCode::DrawAiUpstreamFailed,
            message,
        ))
    }
}

/// 槽位文本探针专用发送（保留真实 HTTP 状态码，供上层如实回传而非写死 200）。
/// 建连超时文案是「N 秒内连不上服务器」，总时限文案是「已发出请求，N 秒内没有结果」。
/// 错误码与日常路径相同：`is_timeout()` 为 `DrawAiUpstreamTimeout`。
/// 日常 `post_json_async` 不走这里，超时句保持「AI 服务超过 N 秒没有返回结果，请重试」。
pub(crate) async fn post_json_probe_with_status(
    target: &AsyncDrawTarget,
    url: &str,
    payload: &Value,
    max_bytes: usize,
    deadline: Instant,
) -> Result<(u16, Value), AsyncReadError> {
    post_json_inner_with_status(target, url, payload, max_bytes, deadline, true).await
}

async fn post_json_inner(
    target: &AsyncDrawTarget,
    url: &str,
    payload: &Value,
    max_bytes: usize,
    deadline: Instant,
    probe_copy: bool,
) -> Result<Value, AsyncReadError> {
    post_json_inner_with_status(target, url, payload, max_bytes, deadline, probe_copy)
        .await
        .map(|(_, value)| value)
}

async fn post_json_inner_with_status(
    target: &AsyncDrawTarget,
    url: &str,
    payload: &Value,
    max_bytes: usize,
    deadline: Instant,
    probe_copy: bool,
) -> Result<(u16, Value), AsyncReadError> {
    match target.protocol {
        ProviderProtocolFamily::TypeSafe => {
            return Err(AsyncReadError::Fatal(DrawAiError::new(
                DrawAiErrorCode::InvalidSettings,
                "TypeSafe 官方直连仅用于 Jev 决策槽位，不支持画板文本或指令解析",
            )));
        }
        ProviderProtocolFamily::DoubaoWs
        | ProviderProtocolFamily::EdgeTts
        | ProviderProtocolFamily::GptSovits
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::FishAudio
        | ProviderProtocolFamily::ElevenLabs
        | ProviderProtocolFamily::AssemblyAi => {
            return Err(AsyncReadError::Fatal(DrawAiError::new(
                DrawAiErrorCode::InvalidSettings,
                "专用语音协议仅用于内置语音识别或合成槽位，不支持画板文本或指令解析",
            )));
        }
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::GeminiNative
        | ProviderProtocolFamily::LocalGateway => {}
    }
    let client = build_target_client(target, url, deadline)
        .await
        .map_err(AsyncReadError::Fatal)?;
    let req = apply_protocol_auth(
        client.post(url).json(payload),
        target.protocol,
        target.api_key.as_deref(),
    )
    .map_err(AsyncReadError::Fatal)?;
    send_and_read_json_with_status(
        req,
        max_bytes,
        deadline,
        target.timeout_secs,
        true,
        probe_copy,
    )
    .await
}

/// 异步探测结构化错误，供调用方按错误类型（超时 / 连接失败 / 状态码 / 应用层 / 配置）归类而无需匹配中文文案。
#[derive(Debug, Clone)]
pub(crate) enum AsyncProbeError {
    HttpStatus(u16, String),
    Timeout(String),
    Connectivity(String),
    Application(u16, String),
    Setting(Option<u16>, String),
}

impl AsyncProbeError {
    pub(crate) fn http_status(&self) -> Option<u16> {
        match self {
            Self::HttpStatus(code, _) | Self::Application(code, _) => Some(*code),
            Self::Setting(code, _) => *code,
            Self::Timeout(_) | Self::Connectivity(_) => None,
        }
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        Option<u16>,
        laser_runtime::provider_registry::SlotProbeErrorCategory,
        String,
    ) {
        use laser_runtime::provider_registry::SlotProbeErrorCategory;
        match self {
            Self::HttpStatus(code, msg) => (
                Some(code),
                SlotProbeErrorCategory::from_http_status(code),
                msg,
            ),
            Self::Timeout(msg) => (None, SlotProbeErrorCategory::Timeout, msg),
            Self::Connectivity(msg) => (None, SlotProbeErrorCategory::Connectivity, msg),
            Self::Application(code, msg) => (Some(code), SlotProbeErrorCategory::Application, msg),
            Self::Setting(code, msg) => (code, SlotProbeErrorCategory::Setting, msg),
        }
    }

    pub(crate) fn into_legacy_tuple(self) -> (Option<u16>, String) {
        let (status, _, msg) = self.into_parts();
        (status, msg)
    }
}

async fn async_probe_json_structured(
    req: reqwest::RequestBuilder,
    deadline: Instant,
    timeout_secs: u64,
    max_bytes: usize,
) -> Result<(u16, Value), AsyncProbeError> {
    let rem = deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| AsyncProbeError::Timeout(describe_probe_io(false, true, timeout_secs)))?;
    let mut resp = tokio::time::timeout(rem, req.send())
        .await
        .map_err(|_| {
            // 连接黑洞由更短的 connect_timeout 先返回；外层到期表示请求已经发出。
            AsyncProbeError::Timeout(describe_probe_io(false, true, timeout_secs))
        })?
        .map_err(|err| {
            let msg = probe_io_error_message(&err, timeout_secs);
            if err.is_connect() {
                AsyncProbeError::Connectivity(msg)
            } else if err.is_timeout() {
                AsyncProbeError::Timeout(msg)
            } else {
                AsyncProbeError::Connectivity(msg)
            }
        })?;
    let status = resp.status();
    if status.is_redirection() {
        return Err(AsyncProbeError::Setting(
            Some(status.as_u16()),
            "目标返回重定向，按安全规则不跟随".into(),
        ));
    }
    let code = status.as_u16();
    if !status.is_success() {
        return Err(AsyncProbeError::HttpStatus(
            code,
            format!("上游返回 HTTP {code}"),
        ));
    }
    let mut body = Vec::new();
    loop {
        let rem_chunk = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| {
                AsyncProbeError::Timeout(describe_probe_io(false, true, timeout_secs))
            })?;
        let next = tokio::time::timeout(rem_chunk, resp.chunk())
            .await
            .map_err(|_| AsyncProbeError::Timeout(describe_probe_io(false, true, timeout_secs)))?
            .map_err(|err| {
                if err.is_timeout() {
                    AsyncProbeError::Timeout("读取响应体超时".to_owned())
                } else {
                    AsyncProbeError::Connectivity("读取响应体失败".to_owned())
                }
            })?;
        let Some(chunk) = next else {
            break;
        };
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return Err(AsyncProbeError::Application(
                code,
                "响应体超过允许上限".into(),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    let val: Value = serde_json::from_slice(&body)
        .map_err(|_| AsyncProbeError::Application(code, "响应不是有效 JSON".to_owned()))?;
    if moss_ai_protocol::dialect::has_embedded_upstream_error(&val) {
        return Err(AsyncProbeError::Application(
            code,
            "上游在 HTTP 200 响应中返回了错误对象".into(),
        ));
    }
    Ok((code, val))
}

pub(crate) async fn async_probe_get_structured(
    client: &reqwest::Client,
    url: &str,
    auth_scheme: moss_ai_protocol::registry::AuthHeaderScheme,
    api_key: Option<&str>,
    deadline: Instant,
    timeout_secs: u64,
    max_bytes: usize,
) -> Result<(u16, Value), AsyncProbeError> {
    let req = apply_auth_header_scheme(
        client.get(url).header("Accept", "application/json"),
        auth_scheme,
        api_key,
    )
    .map_err(|msg| AsyncProbeError::Setting(None, msg.to_owned()))?;
    async_probe_json_structured(req, deadline, timeout_secs, max_bytes).await
}

pub(crate) async fn async_probe_post_json_structured(
    client: &reqwest::Client,
    url: &str,
    auth_scheme: moss_ai_protocol::registry::AuthHeaderScheme,
    api_key: Option<&str>,
    payload: &Value,
    deadline: Instant,
    timeout_secs: u64,
    max_bytes: usize,
) -> Result<(u16, Value), AsyncProbeError> {
    let req = apply_auth_header_scheme(
        client
            .post(url)
            .header("Accept", "application/json")
            .json(payload),
        auth_scheme,
        api_key,
    )
    .map_err(|msg| AsyncProbeError::Setting(None, msg.to_owned()))?;
    async_probe_json_structured(req, deadline, timeout_secs, max_bytes).await
}

/// 使用已锁定地址的异步客户端发起 GET JSON 探测（供 `/api/ai/providers/test` 在锁外发网并支持实时断连取消）。
pub(crate) async fn async_probe_get_with_client(
    client: &reqwest::Client,
    url: &str,
    auth_scheme: moss_ai_protocol::registry::AuthHeaderScheme,
    api_key: Option<&str>,
    deadline: Instant,
    timeout_secs: u64,
    max_bytes: usize,
) -> Result<(u16, Value), (Option<u16>, String)> {
    async_probe_get_structured(
        client,
        url,
        auth_scheme,
        api_key,
        deadline,
        timeout_secs,
        max_bytes,
    )
    .await
    .map_err(AsyncProbeError::into_legacy_tuple)
}

/// 使用已锁定地址的异步客户端发起 POST JSON 探测（供 Ollama `/api/show` 在共享总截止时间内运行并支持断连取消）。
pub(crate) async fn async_probe_post_json_with_client(
    client: &reqwest::Client,
    url: &str,
    auth_scheme: moss_ai_protocol::registry::AuthHeaderScheme,
    api_key: Option<&str>,
    payload: &Value,
    deadline: Instant,
    timeout_secs: u64,
    max_bytes: usize,
) -> Result<(u16, Value), (Option<u16>, String)> {
    async_probe_post_json_structured(
        client,
        url,
        auth_scheme,
        api_key,
        payload,
        deadline,
        timeout_secs,
        max_bytes,
    )
    .await
    .map_err(AsyncProbeError::into_legacy_tuple)
}

/// 异步无鉴权防 SSRF 图片下载（剥离全部鉴权头、`.no_proxy()`、禁重定向、DNS 公网 IP 白名单锁定、≤ 20 MiB、共享 deadline）。
async fn async_download_image_bytes(
    base_url: &str,
    raw_url: &str,
    deadline: Instant,
    timeout_secs: u64,
    strict_local_gateway_path: bool,
) -> Result<Vec<u8>, DrawAiError> {
    let invalid_link = || invalid_output("模型返回的图片下载链接无效或不被允许");
    if strict_local_gateway_path {
        validate_media_download_url(base_url, raw_url, true).map_err(|_| invalid_link())?;
    }
    let url = Url::parse(raw_url.trim()).map_err(|_| invalid_link())?;
    let local_stub = url.scheme() == "http"
        && url.host_str().is_some_and(is_loopback_host)
        && Url::parse(base_url.trim()).is_ok_and(|base| base.origin() == url.origin());
    if !url.username().is_empty()
        || url.password().is_some()
        || (url.scheme() != "https" && !local_stub)
    {
        return Err(invalid_link());
    }

    let port = url.port_or_known_default().ok_or_else(invalid_link)?;
    let addresses: Vec<SocketAddr> = if let Some(domain) = url.domain() {
        let rem = remaining_until(deadline, timeout_secs)?;
        tokio::time::timeout(rem, tokio::net::lookup_host((domain, port)))
            .await
            .map_err(|_| timeout_error(timeout_secs))?
            .map_err(|_| {
                DrawAiError::new(
                    DrawAiErrorCode::DrawAiUpstreamFailed,
                    "下载模型生成的图片失败，请重试",
                )
            })?
            .collect()
    } else if let Some(host) = url.host_str() {
        let ip_str = host.trim_start_matches('[').trim_end_matches(']');
        let ip: std::net::IpAddr = ip_str.parse().map_err(|_| invalid_link())?;
        vec![SocketAddr::new(ip, port)]
    } else {
        return Err(invalid_link());
    };

    if !allowed_resolved_addresses(&addresses, local_stub) {
        return Err(invalid_link());
    }

    let rem = remaining_until(deadline, timeout_secs)?;
    let mut builder = async_client_builder(HttpClientOptions {
        connect_timeout: rem.min(Duration::from_secs(10)),
        no_proxy: true,
        disable_retries: true,
    })
    .timeout(rem);
    if let Some(domain) = url.domain() {
        builder = builder.resolve_to_addrs(domain, &addresses);
    }
    let client = builder.build().map_err(|_| {
        DrawAiError::new(
            DrawAiErrorCode::DrawAiUpstreamFailed,
            "下载模型生成的图片失败，请重试",
        )
    })?;

    let mut resp = tokio::time::timeout(rem, client.get(url.as_str()).send())
        .await
        .map_err(|_| timeout_error(timeout_secs))?
        .map_err(|err| {
            if err.is_timeout() {
                timeout_error(timeout_secs)
            } else {
                DrawAiError::new(
                    DrawAiErrorCode::DrawAiUpstreamFailed,
                    "下载模型生成的图片失败，请重试",
                )
            }
        })?;
    if resp.status().is_redirection() {
        return Err(DrawAiError::new(
            DrawAiErrorCode::DrawAiUpstreamFailed,
            "模型返回的图片链接要求跳转，已拒绝跟随",
        ));
    }
    if !resp.status().is_success() {
        return Err(DrawAiError::new(
            DrawAiErrorCode::DrawAiUpstreamFailed,
            "下载模型生成的图片失败，请重试",
        ));
    }
    if resp
        .content_length()
        .is_some_and(|len| len > DRAW_AI_MAX_IMAGE_BYTES as u64)
    {
        return Err(invalid_output("模型返回的图片超过 20 MiB"));
    }

    let mut bytes = Vec::new();
    loop {
        let rem_chunk = remaining_until(deadline, timeout_secs)?;
        let next = tokio::time::timeout(rem_chunk, resp.chunk())
            .await
            .map_err(|_| timeout_error(timeout_secs))?
            .map_err(|_| {
                DrawAiError::new(
                    DrawAiErrorCode::DrawAiUpstreamFailed,
                    "下载模型生成的图片失败，请重试",
                )
            })?;
        let Some(chunk) = next else {
            break;
        };
        if bytes.len().saturating_add(chunk.len()) > DRAW_AI_MAX_IMAGE_BYTES {
            return Err(invalid_output("模型返回的图片超过 20 MiB"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn is_gpt_image_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(lower.as_str());
    base.starts_with("gpt-image-")
}

fn error_rejects_response_format(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("response_format")
        && (lower.contains("unknown parameter")
            || lower.contains("unsupported parameter")
            || lower.contains("not supported")
            || lower.contains("does not support")
            || lower.contains("unrecognized")
            || lower.contains("extra_forbidden")
            || lower.contains("invalid")
            || body.contains("不支持"))
}

fn joined_url(base_url: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base_url.trim().trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// 在取消信号、TCP 断连信号与停机信号监视下执行异步任务：任一信号触发立即丢弃内层 Future（终止在途 DNS / TCP / HTTP / 睡眠）。
pub(crate) async fn run_cancellable<T, F>(
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    mut extra_cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
    shutdown: Arc<AtomicBool>,
    fut: F,
) -> Result<T, DrawAiError>
where
    F: std::future::Future<Output = Result<T, DrawAiError>>,
{
    if *cancel_rx.borrow()
        || extra_cancel_rx.as_ref().is_some_and(|rx| *rx.borrow())
        || shutdown.load(Ordering::Acquire)
    {
        return Err(cancelled_error());
    }
    let wait_cancel = async {
        loop {
            if *cancel_rx.borrow() {
                break;
            }
            if cancel_rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    };
    let wait_extra_cancel = async {
        match extra_cancel_rx.as_mut() {
            Some(rx) => loop {
                if *rx.borrow() {
                    break;
                }
                if rx.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            },
            None => std::future::pending::<()>().await,
        }
    };
    let wait_shutdown = async {
        loop {
            if shutdown.load(Ordering::Acquire) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    };

    tokio::select! {
        biased;
        _ = wait_cancel => Err(cancelled_error()),
        _ = wait_extra_cancel => Err(cancelled_error()),
        _ = wait_shutdown => Err(cancelled_error()),
        res = fut => res,
    }
}

/// 统一异步生图 / 单参考图改图入口（支持 OpenRouter Images & ChatMultimodal、OpenAI Compat / LocalGateway Images & ChatMultimodal、
/// Google Gemini Native `:generateContent`、阿里云百炼同步多模态与明确版本异步轮询）。
pub(crate) async fn execute_async_image(
    target: &AsyncDrawTarget,
    prompt: &str,
    reference: Option<(&GrayImage, DrawAiSizeMm)>,
    size_hint: Option<(f64, f64)>,
) -> Result<GrayImage, DrawAiError> {
    let deadline = Instant::now() + Duration::from_secs(target.timeout_secs);
    let bytes = match target.protocol {
        ProviderProtocolFamily::TypeSafe => {
            return Err(DrawAiError::new(
                DrawAiErrorCode::InvalidSettings,
                "TypeSafe 官方直连仅用于 Jev 决策槽位，不支持画板生图或改图",
            ));
        }
        ProviderProtocolFamily::DoubaoWs
        | ProviderProtocolFamily::EdgeTts
        | ProviderProtocolFamily::GptSovits
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::FishAudio
        | ProviderProtocolFamily::ElevenLabs
        | ProviderProtocolFamily::AssemblyAi => {
            return Err(DrawAiError::new(
                DrawAiErrorCode::InvalidSettings,
                "专用语音协议仅用于内置语音识别或合成槽位，不支持画板生图或改图",
            ));
        }
        ProviderProtocolFamily::GeminiNative => {
            execute_gemini_image(target, prompt, reference, size_hint, deadline).await?
        }
        ProviderProtocolFamily::DashScope => {
            execute_dashscope_image(target, prompt, reference, size_hint, deadline).await?
        }
        ProviderProtocolFamily::OpenRouter => {
            let use_chat = matches!(target.image_dialect, ImageApiDialect::ChatMultimodal)
                || (matches!(target.image_dialect, ImageApiDialect::Auto)
                    && target.model_prefers_chat_image);
            if use_chat {
                execute_chat_multimodal_image(target, prompt, reference, false, deadline).await?
            } else {
                execute_openrouter_images_endpoint(target, prompt, reference, deadline).await?
            }
        }
        ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => {
            let use_chat = matches!(target.image_dialect, ImageApiDialect::ChatMultimodal)
                || (matches!(target.image_dialect, ImageApiDialect::Auto)
                    && target.model_prefers_chat_image);
            if use_chat {
                execute_chat_multimodal_image(target, prompt, reference, true, deadline).await?
            } else {
                execute_compat_images_endpoint(target, prompt, reference, deadline).await?
            }
        }
    };

    laser_core::craft_post::decode_limited(&bytes).map_err(|err| invalid_output(err.to_string()))
}

async fn execute_openrouter_images_endpoint(
    target: &AsyncDrawTarget,
    prompt: &str,
    reference: Option<(&GrayImage, DrawAiSizeMm)>,
    deadline: Instant,
) -> Result<Vec<u8>, DrawAiError> {
    let url = joined_url(&target.base_url, "images");
    let mut body = json!({
        "model": target.model,
        "prompt": prompt,
        "n": 1,
        "response_format": "b64_json",
        "aspect_ratio": "1:1",
    });
    if let Some((image, size)) = reference {
        body["aspect_ratio"] = json!(nearest_aspect_ratio(size.width_mm, size.height_mm));
        body["input_references"] = json!([{
            "type": "image_url",
            "image_url": { "url": encode_png(image)? }
        }]);
    }
    let client = build_target_client(target, &url, deadline).await?;
    let req = apply_protocol_auth(
        client.post(&url).json(&body),
        target.protocol,
        target.api_key.as_deref(),
    )?;
    let val = send_and_read_json(
        req,
        UPSTREAM_MAX_RESPONSE_BYTES,
        deadline,
        target.timeout_secs,
        true,
        false,
    )
    .await
    .map_err(AsyncReadError::into_draw_error)?;
    let first = val
        .pointer("/data/0")
        .ok_or_else(|| invalid_output("模型没有返回图片（可能被内容策略拦下），换个描述再试"))?;
    if let Some(b64) = first.get("b64_json").and_then(Value::as_str)
        && !b64.trim().is_empty()
    {
        return decode_bounded_base64_image(b64, None).map_err(invalid_output);
    }
    Err(invalid_output("模型只返回了下载链接，没有返回图片数据"))
}

async fn execute_chat_multimodal_image(
    target: &AsyncDrawTarget,
    prompt: &str,
    reference: Option<(&GrayImage, DrawAiSizeMm)>,
    allow_external_structured_url: bool,
    deadline: Instant,
) -> Result<Vec<u8>, DrawAiError> {
    let url = joined_url(&target.base_url, "chat/completions");
    let ref_data_url = match reference {
        Some((image, _)) => Some(encode_png(image)?),
        None => None,
    };
    let body = build_chat_image_request(&target.model, prompt, ref_data_url.as_deref());
    let client = build_target_client(target, &url, deadline).await?;
    let req = apply_protocol_auth(
        client.post(&url).json(&body),
        target.protocol,
        target.api_key.as_deref(),
    )?;
    let val = send_and_read_json(
        req,
        UPSTREAM_MAX_RESPONSE_BYTES,
        deadline,
        target.timeout_secs,
        true,
        false,
    )
    .await
    .map_err(AsyncReadError::into_draw_error)?;
    let extracted = extract_chat_multimodal_image(
        &val,
        ChatImageExtractOptions {
            allow_external_structured_url,
            allow_markdown_external_url: false,
        },
    )
    .map_err(invalid_output)?;
    match extracted {
        ExtractedChatImage::InlineBytes(bytes) => Ok(bytes),
        ExtractedChatImage::ExternalUrl(link) => {
            async_download_image_bytes(
                &target.base_url,
                &link,
                deadline,
                target.timeout_secs,
                target.enforce_strict_loopback_media_path(),
            )
            .await
        }
    }
}

async fn execute_compat_images_endpoint(
    target: &AsyncDrawTarget,
    prompt: &str,
    reference: Option<(&GrayImage, DrawAiSizeMm)>,
    deadline: Instant,
) -> Result<Vec<u8>, DrawAiError> {
    let omit_response_format = is_gpt_image_model(&target.model);
    let val = match reference {
        Some((image, _)) => {
            let send_multipart = |include_rf: bool| async move {
                let url = joined_url(&target.base_url, "images/edits");
                let mut nonce = [0u8; 24];
                getrandom::fill(&mut nonce).map_err(|_| {
                    AsyncReadError::Fatal(DrawAiError::new(
                        DrawAiErrorCode::DrawAiUpstreamFailed,
                        "准备改图请求失败",
                    ))
                })?;
                let boundary = format!("moss-{}", hex::encode(nonce));
                let mut body = Vec::new();
                let mut fields: Vec<(&str, &str)> =
                    vec![("model", &target.model), ("prompt", prompt), ("n", "1")];
                if include_rf {
                    fields.push(("response_format", "b64_json"));
                }
                for (name, value) in fields {
                    body.extend_from_slice(
                        format!(
                            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                        )
                        .as_bytes(),
                    );
                }
                body.extend_from_slice(
                    format!(
                        "--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"image.png\"\r\nContent-Type: image/png\r\n\r\n"
                    )
                    .as_bytes(),
                );
                body.extend(png_bytes(image).map_err(AsyncReadError::Fatal)?);
                body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
                let client = build_target_client(target, &url, deadline)
                    .await
                    .map_err(AsyncReadError::Fatal)?;
                let req = apply_protocol_auth(
                    client
                        .post(&url)
                        .header(
                            reqwest::header::CONTENT_TYPE,
                            format!("multipart/form-data; boundary={boundary}"),
                        )
                        .body(body),
                    target.protocol,
                    target.api_key.as_deref(),
                )
                .map_err(AsyncReadError::Fatal)?;
                send_and_read_json(
                    req,
                    UPSTREAM_MAX_RESPONSE_BYTES,
                    deadline,
                    target.timeout_secs,
                    true,
                    false,
                )
                .await
            };

            match send_multipart(!omit_response_format).await {
                Ok(v) => v,
                Err(AsyncReadError::HttpStatus { status, body })
                    if !omit_response_format
                        && matches!(status, 400 | 422)
                        && error_rejects_response_format(&body) =>
                {
                    send_multipart(false)
                        .await
                        .map_err(AsyncReadError::into_draw_error)?
                }
                Err(err) => return Err(err.into_draw_error()),
            }
        }
        None => {
            let url = joined_url(&target.base_url, "images/generations");
            let build_body = |with_rf: bool| {
                let mut b = json!({
                    "model": target.model,
                    "prompt": prompt,
                    "n": 1,
                    "size": "1024x1024",
                });
                if with_rf && let Some(obj) = b.as_object_mut() {
                    obj.insert("response_format".into(), json!("b64_json"));
                }
                b
            };
            let send_gen = |with_rf: bool| {
                let url = url.clone();
                let payload = build_body(with_rf);
                async move {
                    let client = build_target_client(target, &url, deadline)
                        .await
                        .map_err(AsyncReadError::Fatal)?;
                    let req = apply_protocol_auth(
                        client.post(&url).json(&payload),
                        target.protocol,
                        target.api_key.as_deref(),
                    )
                    .map_err(AsyncReadError::Fatal)?;
                    send_and_read_json(
                        req,
                        UPSTREAM_MAX_RESPONSE_BYTES,
                        deadline,
                        target.timeout_secs,
                        true,
                        false,
                    )
                    .await
                }
            };
            match send_gen(!omit_response_format).await {
                Ok(v) => v,
                Err(AsyncReadError::HttpStatus { status, body })
                    if !omit_response_format
                        && matches!(status, 400 | 422)
                        && error_rejects_response_format(&body) =>
                {
                    send_gen(false)
                        .await
                        .map_err(AsyncReadError::into_draw_error)?
                }
                Err(err) => return Err(err.into_draw_error()),
            }
        }
    };

    let first = val
        .pointer("/data/0")
        .ok_or_else(|| invalid_output("模型没有返回图片（可能被内容策略拦下），换个描述再试"))?;
    if let Some(b64) = first.get("b64_json").and_then(Value::as_str)
        && !b64.trim().is_empty()
    {
        return decode_bounded_base64_image(b64, None).map_err(invalid_output);
    }
    let link = first
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_output("模型没有返回图片（可能被内容策略拦下），换个描述再试"))?;
    async_download_image_bytes(
        &target.base_url,
        link,
        deadline,
        target.timeout_secs,
        target.enforce_strict_loopback_media_path(),
    )
    .await
}

async fn execute_gemini_image(
    target: &AsyncDrawTarget,
    prompt: &str,
    reference: Option<(&GrayImage, DrawAiSizeMm)>,
    size_hint: Option<(f64, f64)>,
    deadline: Instant,
) -> Result<Vec<u8>, DrawAiError> {
    let url = gemini_generate_content_url(&target.base_url, &target.model)
        .map_err(|msg| DrawAiError::new(DrawAiErrorCode::InvalidSettings, msg))?;
    let (ref_b64, ratio) = match reference {
        Some((image, size)) => {
            let raw = png_bytes(image)?;
            let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, raw);
            (
                Some(b64),
                nearest_gemini_aspect_ratio(size.width_mm, size.height_mm),
            )
        }
        None => {
            let (w, h) = size_hint.unwrap_or((1.0, 1.0));
            (None, nearest_gemini_aspect_ratio(w, h))
        }
    };
    let body = build_gemini_image_request(prompt, ref_b64.as_deref(), Some(ratio));
    let client = build_target_client(target, &url, deadline).await?;
    let req = apply_protocol_auth(
        client.post(&url).json(&body),
        ProviderProtocolFamily::GeminiNative,
        target.api_key.as_deref(),
    )?;
    let val = send_and_read_json(
        req,
        UPSTREAM_MAX_RESPONSE_BYTES,
        deadline,
        target.timeout_secs,
        true,
        false,
    )
    .await
    .map_err(AsyncReadError::into_draw_error)?;
    extract_gemini_image_bytes(&val).map_err(invalid_output)
}

async fn execute_dashscope_image(
    target: &AsyncDrawTarget,
    prompt: &str,
    reference: Option<(&GrayImage, DrawAiSizeMm)>,
    size_hint: Option<(f64, f64)>,
    deadline: Instant,
) -> Result<Vec<u8>, DrawAiError> {
    // 绑定后仍可能更换密钥，旧配置也必须在付费请求前拦截套餐凭据。
    if moss_ai_protocol::url::is_token_plan_host(&target.base_url)
        || target
            .api_key
            .as_deref()
            .is_some_and(|key| key.trim().starts_with("sk-sp-"))
    {
        return Err(DrawAiError::new(
            DrawAiErrorCode::InvalidSettings,
            "百炼生图与改图不支持 Token Plan 套餐地址或 sk-sp- 密钥，请换用按量付费地址与密钥",
        ));
    }
    let route = resolve_dashscope_image_route(&target.model, reference.is_some())
        .map_err(|msg| DrawAiError::new(DrawAiErrorCode::InvalidSettings, msg))?;

    if matches!(
        route,
        DashScopeImageRoute::SyncMultimodal | DashScopeImageRoute::SyncZImage
    ) {
        let url = dashscope_async_submit_url(&target.base_url, route);
        let (content, parameters) = match reference {
            Some((image, _)) => (
                json!([{"image": encode_png(image)?}, {"text": prompt}]),
                json!({"n": 1, "watermark": false}),
            ),
            None if route == DashScopeImageRoute::SyncZImage => (
                json!([{"text": prompt}]),
                json!({"size": "1024*1024", "prompt_extend": false}),
            ),
            None => (
                json!([{"text": prompt}]),
                json!({"n": 1, "size": "1024*1024", "prompt_extend": false, "watermark": false}),
            ),
        };
        let body = json!({
            "model": target.model,
            "input": {"messages": [{"role": "user", "content": content}]},
            "parameters": parameters,
        });
        let client = build_target_client(target, &url, deadline).await?;
        let req = apply_protocol_auth(
            client.post(&url).json(&body),
            target.protocol,
            target.api_key.as_deref(),
        )?;
        let val = send_and_read_json(
            req,
            UPSTREAM_MAX_RESPONSE_BYTES,
            deadline,
            target.timeout_secs,
            true,
            false,
        )
        .await
        .map_err(AsyncReadError::into_draw_error)?;
        let image = val
            .pointer("/output/choices/0/message/content")
            .and_then(Value::as_array)
            .and_then(|items| items.iter().find_map(|item| item.get("image")?.as_str()))
            .ok_or_else(|| {
                invalid_output("模型没有返回图片（可能被内容策略拦下），换个描述再试")
            })?;
        if image.trim().starts_with("data:") {
            return decode_image_data_url_bounded(image).map_err(invalid_output);
        }
        return async_download_image_bytes(
            &target.base_url,
            image,
            deadline,
            target.timeout_secs,
            target.enforce_strict_loopback_media_path(),
        )
        .await;
    }

    // 异步路径：严格只发 1 次付费 POST 提交（断言 A09），随后仅在共享总截止时间内 GET 轮询同一 task_id
    let submit_url = dashscope_async_submit_url(&target.base_url, route);
    let ref_data_url = match reference {
        Some((image, _)) => {
            if route == DashScopeImageRoute::AsyncWan27 {
                // encode_png 原尺寸写入，不能用画布毫米数代替上传像素。
                let (w, h) = image.dimensions();
                if !(240..=8000).contains(&w)
                    || !(240..=8000).contains(&h)
                    || w > h * 8
                    || h > w * 8
                {
                    return Err(DrawAiError::new(
                        DrawAiErrorCode::InvalidRequest,
                        format!(
                            "万相 2.7 参考图宽高须在 240–8000 像素之间，宽高比须在 1:8 至 8:1 之间，当前为 {w}×{h} 像素"
                        ),
                    ));
                }
            }
            Some(encode_png(image)?)
        }
        None => None,
    };
    let effective_size = match reference {
        Some((_, sz)) => Some((sz.width_mm, sz.height_mm)),
        None => size_hint,
    };
    let submit_body = build_dashscope_async_submit_body(
        route,
        &target.model,
        prompt,
        ref_data_url.as_deref(),
        effective_size,
    )
    .map_err(|msg| DrawAiError::new(DrawAiErrorCode::InvalidSettings, msg))?;

    // 付费提交前先确认本目标派生的轮询 URL 同样落在已核验范围内：否则拒绝提交，杜绝“已付费却取不回结果”
    target.guard_url(
        &dashscope_task_poll_url(&target.base_url, "moss-scope-probe").map_err(invalid_output)?,
    )?;
    let submit_client = build_target_client(target, &submit_url, deadline).await?;
    let submit_req = apply_protocol_auth(
        submit_client
            .post(&submit_url)
            .header("X-DashScope-Async", "enable")
            .json(&submit_body),
        target.protocol,
        target.api_key.as_deref(),
    )?;
    let submit_val = send_and_read_json(
        submit_req,
        2 * 1024 * 1024,
        deadline,
        target.timeout_secs,
        true,
        false,
    )
    .await
    .map_err(AsyncReadError::into_draw_error)?;
    let task_id = parse_dashscope_async_submit_response(&submit_val).map_err(invalid_output)?;
    let poll_url = dashscope_task_poll_url(&target.base_url, &task_id).map_err(invalid_output)?;

    // 有界异步轮询循环（1.0s → 1.5s → 2.0s，绝不重发 POST）
    let mut poll_index = 0usize;
    loop {
        let rem = remaining_until(deadline, target.timeout_secs)?;
        #[cfg(test)]
        let step_wait = target
            .poll_interval_override_ms
            .map(Duration::from_millis)
            .unwrap_or_else(|| async_poll_interval(poll_index));
        #[cfg(not(test))]
        let step_wait = async_poll_interval(poll_index);

        let sleep_dur = step_wait.min(rem);
        tokio::time::sleep(sleep_dur).await;
        let _ = remaining_until(deadline, target.timeout_secs)?;
        poll_index = poll_index.saturating_add(1);

        // 范围门禁属确定性拒绝，立即返回；`continue` 仅留给 DNS / 建连类临时错误
        target.guard_url(&poll_url)?;
        let poll_client = match build_target_client(target, &poll_url, deadline).await {
            Ok(c) => c,
            Err(err) if err.code == DrawAiErrorCode::DrawAiUpstreamTimeout => return Err(err),
            Err(_) => continue,
        };
        let poll_req = apply_protocol_auth(
            poll_client.get(&poll_url),
            target.protocol,
            target.api_key.as_deref(),
        )?;
        match send_and_read_json(
            poll_req,
            4 * 1024 * 1024,
            deadline,
            target.timeout_secs,
            false,
            false,
        )
        .await
        {
            Ok(poll_val) => match parse_dashscope_poll_response(&task_id, route, &poll_val) {
                Ok(AsyncTaskPollStep::Pending | AsyncTaskPollStep::Running) => continue,
                Ok(AsyncTaskPollStep::Succeeded(ExtractedChatImage::InlineBytes(bytes))) => {
                    return Ok(bytes);
                }
                Ok(AsyncTaskPollStep::Succeeded(ExtractedChatImage::ExternalUrl(link))) => {
                    // 图片下载失败直接报错中止，绝不重新 POST 提交（A09）
                    return async_download_image_bytes(
                        &target.base_url,
                        &link,
                        deadline,
                        target.timeout_secs,
                        target.enforce_strict_loopback_media_path(),
                    )
                    .await;
                }
                Ok(AsyncTaskPollStep::Failed(reason)) => {
                    return Err(DrawAiError::new(
                        DrawAiErrorCode::DrawAiUpstreamFailed,
                        reason,
                    ));
                }
                Err(reason) => return Err(invalid_output(reason)),
            },
            Err(AsyncReadError::HttpStatus { status, .. })
                if matches!(status, 400 | 401 | 402 | 403 | 404 | 422) =>
            {
                return Err(DrawAiError::new(
                    DrawAiErrorCode::DrawAiUpstreamFailed,
                    upstream_status_message(status),
                ));
            }
            Err(AsyncReadError::Fatal(err))
                if err.code == DrawAiErrorCode::DrawAiUpstreamTimeout =>
            {
                return Err(err);
            }
            // 轮询遇到瞬时网络错误或 5xx/429 时，在共享总截止时间内仅继续轮询同一 task_id，绝不重发 POST
            Err(_) => continue,
        }
    }
}

/// 异步调用 Gemini 原生纯文本生成（`responseModalities: ["TEXT"]`，服务于 `simple_svg` 与 `ai-parse-instruction`）。
pub(crate) async fn execute_gemini_text_outcome(
    target: &AsyncDrawTarget,
    system_prompt: Option<&str>,
    user_prompt: &str,
    max_output_tokens: Option<u32>,
    deadline: Instant,
) -> (Result<String, DrawAiError>, bool) {
    let url = match gemini_generate_content_url(&target.base_url, &target.model) {
        Ok(u) => u,
        Err(msg) => {
            return (
                Err(DrawAiError::new(DrawAiErrorCode::InvalidSettings, msg)),
                false,
            );
        }
    };
    let body = build_gemini_text_request(system_prompt, user_prompt, max_output_tokens);
    let client = match build_target_client(target, &url, deadline).await {
        Ok(c) => c,
        Err(err) => return (Err(err), false),
    };
    let req = match apply_protocol_auth(
        client.post(&url).json(&body),
        ProviderProtocolFamily::GeminiNative,
        target.api_key.as_deref(),
    ) {
        Ok(r) => r,
        Err(err) => return (Err(err), false),
    };
    let val = match send_and_read_json(
        req,
        UPSTREAM_MAX_RESPONSE_BYTES,
        deadline,
        target.timeout_secs,
        true,
        false,
    )
    .await
    {
        Ok(v) => v,
        Err(err) => {
            let eligible = err.allows_draw_text_failover();
            return (Err(err.into_draw_error()), eligible);
        }
    };
    (extract_gemini_text(&val).map_err(invalid_output), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    fn run_async<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio rt")
            .block_on(f)
    }

    fn scoped_target(
        protocol: ProviderProtocolFamily,
        base_url: &str,
        forbid_ports: Vec<u16>,
    ) -> AsyncDrawTarget {
        let scope =
            moss_ai_protocol::url::compute_effective_request_scope(protocol, base_url).unwrap();
        AsyncDrawTarget {
            protocol,
            base_url: base_url.into(),
            api_key: Some("sk-test".into()),
            strict_local_gateway: false,
            model: "m".into(),
            image_dialect: ImageApiDialect::Auto,
            model_prefers_chat_image: false,
            credential_fingerprint: moss_ai_protocol::dialect::credential_fingerprint("sk-test"),
            verified_scope: Some(scope),
            forbid_ports,
            timeout_secs: 5,
            #[cfg(test)]
            poll_interval_override_ms: None,
        }
    }

    /// P1-A 第 1 轮 #1：实发 URL（含百炼异步轮询）必须落在已核验范围内，否则拒发；自环端口同样拒发。
    #[test]
    fn guard_url_rejects_any_real_send_url_outside_verified_scope() {
        let dash = scoped_target(
            ProviderProtocolFamily::DashScope,
            "https://relay.example.test/tenant-a",
            Vec::new(),
        );
        let route =
            moss_ai_protocol::image_async_task::resolve_dashscope_image_route("wan2.6-t2i", false)
                .unwrap();
        dash.guard_url(&dashscope_async_submit_url(&dash.base_url, route))
            .expect("同租户提交 URL 放行");
        dash.guard_url(&dashscope_task_poll_url(&dash.base_url, "task-abc123").unwrap())
            .expect("同租户轮询 URL 放行");
        dash.guard_url(&text_chat_url(dash.protocol, &dash.base_url))
            .expect("同租户文本 URL 放行");
        for foreign_base in [
            "https://relay.example.test/tenant-b",
            "https://other.example.test/tenant-a",
            "http://relay.example.test/tenant-a",
        ] {
            let poll = dashscope_task_poll_url(foreign_base, "task-abc123").unwrap();
            assert!(
                dash.guard_url(&poll).is_err(),
                "跨租户/跨源轮询 URL 必须拒发：{poll}"
            );
            let submit = dashscope_async_submit_url(foreign_base, route);
            assert!(
                dash.guard_url(&submit).is_err(),
                "跨租户/跨源提交 URL 必须拒发：{submit}"
            );
        }

        let local = scoped_target(
            ProviderProtocolFamily::LocalGateway,
            "http://127.0.0.1:11434/v1",
            vec![8766],
        );
        local
            .guard_url(&joined_url(&local.base_url, "images/generations"))
            .expect("本机网关同端口放行");
        assert!(
            local
                .guard_url(&joined_url(
                    "http://127.0.0.1:8766/v1",
                    "images/generations"
                ))
                .is_err(),
            "指向 MOSS 自身监听端口必须拒发"
        );
        assert!(
            local
                .guard_url(&joined_url("http://127.0.0.1:11435/v1", "chat/completions"))
                .is_err(),
            "同机不同端口属于不同范围，必须拒发"
        );

        let mut legacy = scoped_target(
            ProviderProtocolFamily::OpenAiCompat,
            "https://api.example.test/v1",
            Vec::new(),
        );
        legacy.verified_scope = None;
        legacy
            .guard_url("https://anywhere.example.test/v1/chat/completions")
            .expect("旧独立配置路径不受账本范围门禁影响");
    }

    /// P1-A 第 2 轮 #1：范围不符时百炼异步在付费提交前即确定性拒绝（桩命中 0 次、立即返回 `invalid_settings`，不重试到超时）。
    #[test]
    fn dashscope_async_scope_mismatch_rejects_before_paid_submit_without_retry() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let mut target = scoped_target(
            ProviderProtocolFamily::DashScope,
            &format!("http://127.0.0.1:{port}/tenant-a"),
            Vec::new(),
        );
        target.model = "wan2.6-t2i".into();
        target.verified_scope = Some(
            moss_ai_protocol::url::compute_effective_request_scope(
                ProviderProtocolFamily::DashScope,
                &format!("http://127.0.0.1:{port}/tenant-b"),
            )
            .unwrap(),
        );
        let started = Instant::now();
        let err = run_async(execute_dashscope_image(
            &target,
            "一只猫",
            None,
            None,
            Instant::now() + Duration::from_secs(30),
        ))
        .unwrap_err();
        assert_eq!(err.code, DrawAiErrorCode::InvalidSettings, "{err:?}");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "确定性拒绝必须立即返回，不得重试到超时：{:?}",
            started.elapsed()
        );
        assert!(
            listener.accept().is_err(),
            "范围失配时付费提交与轮询都不得命中上游桩"
        );
    }

    #[test]
    fn rejects_special_ips_even_when_dns_also_returns_a_public_address() {
        let public = "1.1.1.1:443".parse().unwrap();
        let public_v6 = "[2606:4700:4700::1111]:443".parse().unwrap();
        assert!(allowed_resolved_addresses(&[public, public_v6], false));
        assert!(!allowed_resolved_addresses(&[public], true));
        assert!(!allowed_resolved_addresses(&[], false));
        for ip in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.100.100.200",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.168.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "198.19.0.1",
            "198.51.100.1",
            "203.0.113.7",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fd00::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::10.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "2001::1",
            "2001:2::1",
            "2001:db8::1",
            "2002:7f00:1::1",
            "3fff:abc::1",
        ] {
            let blocked = SocketAddr::new(ip.parse().unwrap(), 443);
            assert!(
                !allowed_resolved_addresses(&[public, blocked], false),
                "{ip}"
            );
        }
    }

    #[test]
    fn rejects_private_literals_credentials_and_non_stub_http_without_echoing_urls() {
        let stub = "http://127.0.0.1:1234/api/v1";
        for (base, url) in [
            (stub, "http://127.0.0.1:1235/"),
            (stub, "http://localhost:1234/"),
            (stub, "https://127.0.0.1:1234/"),
            (stub, "http://user:pass@127.0.0.1:1234/"),
            (stub, "file:///image"),
            ("https://example.org", "http://127.0.0.1:1234/"),
            ("https://example.org", "http://example.org/"),
            ("https://example.org", "https://2130706433/"),
            ("https://example.org", "https://[::ffff:10.0.0.1]/"),
            ("https://example.org", "https://169.254.169.254/"),
        ] {
            let err = run_async(async_download_image_bytes(
                base,
                &format!("{url}?sig=private"),
                Instant::now() + Duration::from_secs(5),
                5,
                false,
            ))
            .unwrap_err();
            assert_eq!(err.code, DrawAiErrorCode::DrawAiInvalidOutput, "{url}");
            assert!(!err.message.contains(url) && !err.message.contains("private"));
        }
    }

    fn stub_response(headers: String, body_size: u64) -> Result<Vec<u8>, DrawAiError> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://localhost:{}", listener.local_addr().unwrap().port());
        let (done, finished) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = BufReader::new(&stream).lines().map_while(Result::ok);
            assert_eq!(request.next().unwrap(), "GET /image?sig=private HTTP/1.1");
            for header in request.take_while(|s| !s.is_empty()) {
                assert!(!header.to_ascii_lowercase().contains("authorization:"));
                assert!(!header.to_ascii_lowercase().contains("x-goog-api-key:"));
            }
            write!(stream, "HTTP/1.1 {headers}\r\nConnection: close\r\n\r\n").unwrap();
            let _ = std::io::copy(&mut std::io::repeat(1).take(body_size), &mut stream);
            let _ = done.send(());
        });
        let result = run_async(async_download_image_bytes(
            &base,
            &format!("{base}/image?sig=private"),
            Instant::now() + Duration::from_secs(10),
            10,
            false,
        ));
        finished.recv_timeout(Duration::from_secs(5)).unwrap();
        result
    }

    #[test]
    fn localhost_stub_download_has_no_auth_and_does_not_follow_redirects() {
        assert_eq!(stub_response("200 OK".into(), 3).unwrap(), [1; 3]);
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let location = format!("http://{}/elsewhere", probe.local_addr().unwrap());
        let err = stub_response(format!("302 Found\r\nLocation: {location}"), 0).unwrap_err();
        assert_eq!(err.code, DrawAiErrorCode::DrawAiUpstreamFailed);
        assert!(!err.message.contains("private"));
        probe.set_nonblocking(true).unwrap();
        assert_eq!(
            probe.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn enforces_byte_limit_with_and_without_content_length() {
        let size = DRAW_AI_MAX_IMAGE_BYTES as u64 + 1;
        let declared = stub_response(format!("200 OK\r\nContent-Length: {size}"), 0).unwrap_err();
        let streamed = stub_response("200 OK".into(), size).unwrap_err();
        assert_eq!(declared.code, DrawAiErrorCode::DrawAiInvalidOutput);
        assert_eq!(declared, streamed);
    }

    #[test]
    fn download_uses_only_the_remaining_upstream_budget() {
        let stalled = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/image", stalled.local_addr().unwrap());
        let budget = Duration::from_millis(150);
        let start = Instant::now();
        let err = run_async(async_download_image_bytes(
            &url,
            &url,
            start + budget,
            5,
            false,
        ))
        .unwrap_err();
        assert_eq!(err.code, DrawAiErrorCode::DrawAiUpstreamTimeout);
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn strict_local_gateway_path_enforces_static_prefix_allowlist() {
        let base = "http://127.0.0.1:18999/v1";
        for bad in [
            "http://127.0.0.1:18999/admin/secret.png",
            "http://127.0.0.1:18999/files/../secret.png",
            "http://127.0.0.1:18998/files/out.png",
        ] {
            let err = run_async(async_download_image_bytes(
                base,
                bad,
                Instant::now() + Duration::from_secs(5),
                5,
                true,
            ))
            .unwrap_err();
            assert_eq!(err.code, DrawAiErrorCode::DrawAiInvalidOutput, "{bad}");
        }
    }
}
