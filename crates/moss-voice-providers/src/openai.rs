//! OpenAI 兼容提供方：`/audio/transcriptions`（识别）、`/chat/completions`（流式 + 工具调用）、`/audio/speech`（合成）。
//!
//! 地址约定与语音中心 P4 的模型向导一致（`moss-voice::models`）：大模型填基础地址（如 `https://<host>/v1`），
//! 识别与合成填完整地址（填基础地址时自动补全）。所有请求不跟随重定向，连接超时 10 秒。

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::Instant;

use crate::history::{ChatMessage, ToolCall, ToolSpec};
use crate::wav::{decode_wav, encode_wav};
use crate::{Asr, BoxFuture, Llm, LlmReply, LlmUsage, Pcm, ProviderError, Tts};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 识别与合成单次请求的总超时
pub(crate) const AUDIO_TIMEOUT: Duration = Duration::from_secs(30);
/// 对话中等待大模型首个输出（含 `<think>`、`reasoning_content` / `reasoning` 思考内容、正文或工具调用增量）的上限；
/// 一旦出现首个增量，后续流式间隔仍按 [`LLM_IDLE_TIMEOUT`]
pub const LLM_FIRST_TOKEN_TIMEOUT: Duration = Duration::from_secs(8);
/// 本机、局域网或组网（CGNAT）地址上的自建大模型首字上限：冷启动加载权重常超过 8 秒（n162 细化，2026-12-04）
pub const LOCAL_LLM_FIRST_TOKEN_TIMEOUT: Duration = Duration::from_secs(30);

/// 按大模型地址选首字上限：本机 / 私网 / 链路本地 / CGNAT / `.local` 用 [`LOCAL_LLM_FIRST_TOKEN_TIMEOUT`]，其余公网云端用 [`LLM_FIRST_TOKEN_TIMEOUT`]。
pub fn llm_first_token_timeout_for(url: &str) -> Duration {
    let cleaned = clean_scheme_and_whitespace(url);
    let Ok(parsed) = reqwest::Url::parse(&cleaned) else {
        return LLM_FIRST_TOKEN_TIMEOUT;
    };
    let host = parsed.host_str().unwrap_or_default();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let local = match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => {
            let [a, b, ..] = ip.octets();
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || (a == 100 && (64..128).contains(&b))
        }
        Ok(std::net::IpAddr::V6(ip)) => {
            let first = ip.segments()[0];
            ip.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
        Err(_) => {
            let name = host.trim_end_matches('.').to_ascii_lowercase();
            name == "localhost" || name.ends_with(".localhost") || name.ends_with(".local")
        }
    };
    if local {
        LOCAL_LLM_FIRST_TOKEN_TIMEOUT
    } else {
        LLM_FIRST_TOKEN_TIMEOUT
    }
}
/// 大模型：常规请求等响应头、以及流中两段数据之间的最长间隔
const LLM_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// 大模型一次回复的总时长上限
const LLM_TOTAL_TIMEOUT: Duration = Duration::from_secs(120);
pub(crate) const MAX_AUDIO_BYTES: usize = 20 * 1024 * 1024;
pub(crate) const MAX_ERROR_BYTES: usize = 64 * 1024;

/// 对话中大模型首字超时错误（诊断事件明确写出“大模型 8 秒没回应”）。
pub fn llm_first_token_timeout_error(timeout: Duration) -> ProviderError {
    let secs = timeout.as_secs();
    let message = if secs > 0 && timeout.subsec_millis() == 0 {
        format!("大模型 {secs} 秒没回应")
    } else {
        format!("大模型 {} ms 没回应", timeout.as_millis())
    };
    ProviderError::with_category(crate::DiagCategory::Network, message.clone())
        .mark_first_token_timeout()
        .hint("网络慢或模型服务卡住了；再试一次，一直这样就换一个更快的模型或服务地址")
        .with_upstream_error(moss_ai_protocol::error::UpstreamError::first_token_timeout(
            message,
        ))
}

fn is_alibaba_compat_host(host: &str) -> bool {
    moss_ai_protocol::url::is_alibaba_compat_host(host)
}

/// 已知支持流式 `"stream_options": {"include_usage": true}` 的服务端主机后缀白名单（n175）：
/// 覆盖 DeepSeek、阿里百炼 DashScope 兼容模式、火山方舟、OpenAI、OpenRouter、硅基流动与月之暗面；
/// 名单外主机不附加该参数，避免不兼容服务返回 HTTP 400。
pub const STREAM_USAGE_HOSTS: &[&str] = &[
    "deepseek.com",
    "dashscope.aliyuncs.com",
    "dashscope-intl.aliyuncs.com",
    "qianwenaiapi.com",
    "qwencloudapi.com",
    "maas.aliyuncs.com",
    "volces.com",
    "openai.com",
    "openrouter.ai",
    "siliconflow.cn",
    "siliconflow.com",
    "moonshot.cn",
    "moonshot.ai",
];

/// 按 `base_url` 主机判断是否属于支持 `stream_options.include_usage` 的已知服务。
pub fn supports_stream_usage(base_url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(base_url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    STREAM_USAGE_HOSTS.iter().any(|allowed| {
        lower == *allowed
            || (lower.len() > allowed.len()
                && lower.ends_with(allowed)
                && lower.as_bytes()[lower.len() - allowed.len() - 1] == b'.')
    })
}

pub(crate) fn clean_scheme_and_whitespace(input: &str) -> String {
    moss_ai_protocol::url::clean_scheme_and_whitespace(input)
}

fn normalize_service_url(input: &str) -> String {
    moss_ai_protocol::url::clean_url_input(input)
}

/// 大模型基础地址；清理粘贴换行空格与大写协议头、去掉误填的 `/chat/completions`，再补齐千问/百炼裸域名 `/compatible-mode/v1`。
pub fn llm_base_url(input: &str) -> String {
    moss_ai_protocol::url::llm_base_url(input)
}

pub fn asr_full_url(input: &str) -> String {
    moss_ai_protocol::url::asr_full_url(input)
}

pub fn tts_full_url(input: &str) -> String {
    moss_ai_protocol::url::tts_full_url(input)
}

fn build_async_client(no_proxy: bool, disable_retries: bool) -> Result<reqwest::Client, String> {
    moss_ai_protocol::http_client::async_client_builder(
        moss_ai_protocol::http_client::HttpClientOptions {
            connect_timeout: CONNECT_TIMEOUT,
            no_proxy,
            disable_retries,
        },
    )
    .tcp_nodelay(true)
    .pool_max_idle_per_host(8)
    .build()
    .map_err(|_| "无法创建网络客户端".to_owned())
}

pub(crate) fn client() -> Result<reqwest::Client, ProviderError> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| build_async_client(false, false))
        .clone()
        .map_err(ProviderError::new)
}

pub(crate) fn is_loopback_url(url: &str) -> bool {
    reqwest::Url::parse(url.trim())
        .ok()
        .and_then(|u| u.host_str().map(moss_ai_protocol::ssrf::is_loopback_host))
        .unwrap_or(false)
}

pub(crate) fn client_for_url(url: &str) -> Result<reqwest::Client, ProviderError> {
    if !is_loopback_url(url) {
        return client();
    }
    static LOOPBACK_CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    LOOPBACK_CLIENT
        .get_or_init(|| build_async_client(true, false))
        .clone()
        .map_err(ProviderError::new)
}

pub(crate) fn no_retry_client_for_url(url: &str) -> Result<reqwest::Client, ProviderError> {
    if is_loopback_url(url) {
        static LOOPBACK_NO_RETRY: std::sync::OnceLock<Result<reqwest::Client, String>> =
            std::sync::OnceLock::new();
        LOOPBACK_NO_RETRY
            .get_or_init(|| build_async_client(true, true))
            .clone()
            .map_err(ProviderError::new)
    } else {
        static NO_RETRY: std::sync::OnceLock<Result<reqwest::Client, String>> =
            std::sync::OnceLock::new();
        NO_RETRY
            .get_or_init(|| build_async_client(false, true))
            .clone()
            .map_err(ProviderError::new)
    }
}

/// 不使用 reqwest 的原始描述（它会带上完整地址）；只取底层原因链（DNS / 拒绝连接 / 证书……）判断具体原因，
/// 原因链脱敏后放进 `detail`。
pub(crate) fn describe_send_error(label: &str, error: &reqwest::Error) -> ProviderError {
    let mut chain = Vec::new();
    let mut source = std::error::Error::source(error);
    while let Some(inner) = source {
        chain.push(inner.to_string());
        source = inner.source();
    }
    classify_transport_error(
        label,
        error.is_timeout(),
        error.is_connect(),
        &chain.join(": "),
    )
}

/// 按底层原因区分网络错误（纯函数，测试用假输入覆盖）。每种原因各自一句大白话和下一步。
pub(crate) fn classify_transport_error(
    label: &str,
    timeout: bool,
    connect: bool,
    chain: &str,
) -> ProviderError {
    use crate::DiagCategory::Network;
    let lower = chain.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| lower.contains(needle));
    // 建连超时同时满足 is_connect 与 is_timeout，必须先于「请求已发出后的读超时」，
    // 并标成建连失败，无状态切备才能把它当成连不上而不是空等。
    let error = if connect && timeout {
        ProviderError::with_category(Network, format!("{label}建连超时：无法连接到该地址"))
            .hint("检查地址、端口和电脑网络；服务没开或端口填错时也会一直连不上")
            .with_upstream_error(moss_ai_protocol::error::UpstreamError::connect_failed(
                format!("{label}建连超时"),
            ))
    } else if has(&[
        "dns",
        "failed to lookup",
        "nodename nor servname",
        "name or service not known",
        "no such host",
        "name resolution",
    ]) {
        ProviderError::with_category(Network, format!("{label}找不到服务器：域名解析失败"))
            .hint("检查地址里的域名有没有拼错，电脑能不能正常上网；用了代理或公司网络时确认它没有拦截这个域名")
    } else if has(&["certificate", "tls", "ssl", "handshake"]) {
        ProviderError::with_category(
            Network,
            format!("{label}安全连接失败：TLS 握手或证书校验没通过"),
        )
        .hint("确认地址是 https:// 且证书有效；电脑时间不对、代理软件替换了证书时也会这样")
    } else if has(&["refused"]) {
        ProviderError::with_category(
            Network,
            format!("{label}无法连接：对方拒绝了连接（服务没开或端口填错）"),
        )
        .hint("确认服务已经启动、地址和端口填对；本机服务（如 127.0.0.1）要先在电脑上运行起来")
        .with_upstream_error(moss_ai_protocol::error::UpstreamError::connect_failed(
            format!("{label}连接被拒绝"),
        ))
    } else if has(&["unreachable", "no route"]) {
        ProviderError::with_category(
            Network,
            format!("{label}无法连接：网络不通，到不了这个地址"),
        )
        .hint("检查电脑是否联网、Wi-Fi 或网线是否正常；内网地址要和电脑在同一个网络里")
        .with_upstream_error(moss_ai_protocol::error::UpstreamError::connect_failed(
            format!("{label}网络不可达"),
        ))
    } else if connect {
        ProviderError::with_category(Network, format!("{label}无法连接到该地址"))
            .hint("检查地址、端口和电脑网络；具体原因见技术细节")
            .with_upstream_error(moss_ai_protocol::error::UpstreamError::connect_failed(
                format!("{label}建连失败"),
            ))
    } else if timeout {
        ProviderError::with_category(Network, format!("{label}请求超时：对方服务器太久没有回应"))
            .hint("检查电脑网络是否通畅；服务方繁忙时稍后再试，一直超时就换一个更近或更稳定的服务地址")
            .mark_transport_timeout()
    } else if has(&["reset", "broken pipe", "closed", "eof", "incomplete"]) {
        ProviderError::with_category(
            Network,
            format!("{label}连接中途断开：数据还没收完对方就断了"),
        )
        .hint("多半是网络不稳或服务方主动断开；稍后再试，一直这样就换个网络或服务地址")
    } else {
        ProviderError::with_category(Network, format!("{label}请求失败：网络传输出错"))
            .hint("检查电脑网络后再试；具体原因见技术细节")
    };
    error.detail(chain)
}

/// HTTP 错误状态 → 分类与大白话（纯函数）。`upstream` 是服务方原话（已截断、不含地址），放进技术细节。
pub(crate) fn classify_http_status(
    label: &str,
    status: u16,
    upstream: Option<String>,
) -> ProviderError {
    use crate::DiagCategory::{Auth, Config, Model, Quota};
    let (category, reason, hint) = match status {
        401 => (
            Auth,
            "，密钥无效或没有权限",
            "密钥填错、过期或被停用了：到服务方控制台复制新密钥重新填写",
        ),
        403 => (
            Auth,
            "，密钥无效或没有权限",
            "这个密钥没有调用该模型的权限，或账号被限制：到服务方控制台检查权限",
        ),
        402 => (
            Quota,
            "，账户余额不足",
            "到服务方控制台充值或换一个有余额的账号",
        ),
        429 => (
            Quota,
            "，请求太频繁或额度不足",
            "调用太快或今天的额度用完了：等一会儿再试，或到控制台提高限额",
        ),
        404 => (
            Config,
            "，地址或模型名不对",
            "检查服务地址和模型名称是否和服务方文档一致",
        ),
        400 | 422 => (
            Config,
            "，请求参数不被接受",
            "通常是模型名、音色或参数不被这个服务支持：对照服务方文档检查设置",
        ),
        300..=399 => (
            Config,
            "，服务要求跳转（MOSS 不跟随重定向，请填写最终地址）",
            "把地址换成跳转后的最终地址",
        ),
        500..=599 => (
            Model,
            "，服务方服务器出错",
            "这是服务方那边的问题，不是你的设置：稍后再试或换一个模型服务",
        ),
        _ => (Model, "", "具体原因见技术细节"),
    };
    let msg = format!("{label}返回 HTTP {status}{reason}");
    let error = ProviderError::with_category(category, msg.clone())
        .hint(hint)
        .with_upstream_error(moss_ai_protocol::error::UpstreamError::http_status(
            status,
            moss_ai_protocol::error::FailureStage::ResponseHeaders,
            msg,
        ));
    match upstream {
        Some(text) => error.detail(format!("服务方原话：{text}")),
        None => error,
    }
}

/// 从错误响应里取服务方原话（只取 `error.message` 一类字段并截断；不回显整个响应，含地址或疑似密钥时不保留）。
pub(crate) fn error_upstream(bytes: &[u8]) -> Option<String> {
    let text = serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .or_else(|| value.pointer("/data/error/message"))
                .or_else(|| value.get("message"))
                .or_else(|| value.pointer("/data/message"))
                .or_else(|| value.get("err_msg"))
                .or_else(|| value.get("error"))
                // ElevenLabs：一般错误是 `detail.message`，参数校验错误（422）是 `detail[0].msg`
                .or_else(|| value.pointer("/detail/message"))
                .or_else(|| value.pointer("/detail/0/msg"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    crate::upstream_text(&text)
}

pub(crate) async fn read_body(
    label: &str,
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, ProviderError> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| describe_send_error(label, &error))?
    {
        body.extend_from_slice(&chunk);
        if body.len() > limit {
            return Err(ProviderError::new(format!("{label}返回的数据过大")));
        }
    }
    Ok(body)
}

const ERROR_BODY_IDLE_TIMEOUT: Duration = Duration::from_secs(5);

async fn read_body_until(
    label: &str,
    mut response: reqwest::Response,
    limit: usize,
    first_deadline: Option<(Duration, Instant)>,
    total_deadline: Instant,
) -> Result<Vec<u8>, ProviderError> {
    let mut body = Vec::new();
    loop {
        let now = Instant::now();
        let total_rem = total_deadline.saturating_duration_since(now);
        if total_rem.is_zero() {
            return Err(
                ProviderError::new("大模型生成超时（超过 120 秒）").mark_transport_timeout()
            );
        }
        let (wait, hit_first_limit) = if let Some((first_limit, first_dl)) = first_deadline {
            let first_rem = first_dl.saturating_duration_since(now);
            if first_rem.is_zero() {
                return Err(llm_first_token_timeout_error(first_limit));
            }
            let capped = total_rem.min(ERROR_BODY_IDLE_TIMEOUT);
            if first_rem <= capped {
                (first_rem, Some(first_limit))
            } else {
                (capped, None)
            }
        } else {
            (total_rem.min(ERROR_BODY_IDLE_TIMEOUT), None)
        };
        let next = tokio::time::timeout(wait, response.chunk())
            .await
            .map_err(|_| match hit_first_limit {
                Some(first_limit) => llm_first_token_timeout_error(first_limit),
                None if total_rem <= ERROR_BODY_IDLE_TIMEOUT => {
                    ProviderError::new("大模型生成超时（超过 120 秒）").mark_transport_timeout()
                }
                None => ProviderError::new("大模型错误响应读取超时").mark_transport_timeout(),
            })?
            .map_err(|error| describe_send_error(label, &error))?;
        let Some(chunk) = next else {
            break;
        };
        body.extend_from_slice(&chunk);
        if body.len() > limit {
            return Err(ProviderError::new(format!("{label}返回的数据过大")));
        }
    }
    Ok(body)
}

async fn check_status_until(
    label: &str,
    response: reqwest::Response,
    first_deadline: Option<(Duration, Instant)>,
    total_deadline: Instant,
) -> Result<reqwest::Response, ProviderError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let code = status.as_u16();
    let (body, read_failed) = match read_body_until(
        label,
        response,
        MAX_ERROR_BYTES,
        first_deadline,
        total_deadline,
    )
    .await
    {
        Ok(bytes) => (bytes, false),
        Err(_) => (Vec::new(), true),
    };
    let mut err = classify_http_status(label, code, error_upstream(&body));
    // 断言 A07：已收到 HTTP 状态码后即便错误体读取超时，也必须保持结构化 HttpStatus 与 FailureStage::ErrorBodyRead，
    // 绝不把确定性 4xx 降级成可切备的 first_token_timeout。
    if read_failed {
        let msg = err.message.clone();
        err = err.with_upstream_error(moss_ai_protocol::error::UpstreamError::http_status(
            code,
            moss_ai_protocol::error::FailureStage::ErrorBodyRead,
            msg,
        ));
    }
    Err(err)
}

pub(crate) async fn check_status(
    label: &str,
    response: reqwest::Response,
) -> Result<reqwest::Response, ProviderError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = read_body(label, response, MAX_ERROR_BYTES)
        .await
        .unwrap_or_default();
    Err(classify_http_status(
        label,
        status.as_u16(),
        error_upstream(&body),
    ))
}

fn with_auth(builder: reqwest::RequestBuilder, api_key: &str) -> reqwest::RequestBuilder {
    if api_key.is_empty() {
        builder
    } else {
        builder.bearer_auth(api_key)
    }
}

/// “快速回答”：让思考型模型跳过推理直接回答的请求参数（复用 Rank 0 `moss-ai-protocol::dialect`）。
pub fn thinking_off_params(base_url: &str, model: &str) -> Option<serde_json::Map<String, Value>> {
    let normalized = llm_base_url(base_url);
    moss_ai_protocol::dialect::thinking_off_params_pure(&normalized, model)
}

fn dialect_cache() -> &'static moss_ai_protocol::dialect::DialectCapabilityCache {
    static CACHE: std::sync::OnceLock<moss_ai_protocol::dialect::DialectCapabilityCache> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(moss_ai_protocol::dialect::DialectCapabilityCache::default)
}

/// 复用 Rank 0 `moss_ai_protocol::dialect::credential_fingerprint` 作为双域统一的密钥单向指纹。
pub use moss_ai_protocol::dialect::credential_fingerprint;

fn voice_dialect_key(
    base_url: &str,
    model: &str,
    mode: moss_ai_protocol::dialect::CacheRequestMode,
    credential_revision: u64,
) -> moss_ai_protocol::dialect::DialectCacheKey {
    let normalized = llm_base_url(base_url);
    let protocol = if moss_ai_protocol::url::is_openrouter_https_url(&normalized) {
        moss_ai_protocol::registry::ProviderProtocolFamily::OpenRouter
    } else if reqwest::Url::parse(&normalized)
        .ok()
        .and_then(|u| u.host_str().map(is_alibaba_compat_host))
        .unwrap_or(false)
    {
        moss_ai_protocol::registry::ProviderProtocolFamily::DashScope
    } else {
        moss_ai_protocol::registry::ProviderProtocolFamily::OpenAiCompat
    };
    moss_ai_protocol::dialect::DialectCacheKey::new(
        protocol,
        &normalized,
        model,
        mode,
        credential_revision,
    )
}

fn thinking_key(base_url: &str, model: &str) -> String {
    format!("{}|{}", llm_base_url(base_url), model.trim())
}

pub(crate) fn mark_thinking_off_unsupported_for(
    base_url: &str,
    model: &str,
    mode: moss_ai_protocol::dialect::CacheRequestMode,
    credential_revision: u64,
) {
    let key = voice_dialect_key(base_url, model, mode, credential_revision);
    dialect_cache().record_thinking_unsupported(
        key,
        moss_ai_protocol::dialect::CacheResponseSignal::ValidTextContent,
    );
}

/// 按指定凭据代次记录该地址与模型不认“关闭思考”参数（写入五维 `DialectCapabilityCache`）。
pub fn mark_thinking_off_unsupported_with_revision(
    base_url: &str,
    model: &str,
    credential_revision: u64,
) {
    mark_thinking_off_unsupported_for(
        base_url,
        model,
        moss_ai_protocol::dialect::CacheRequestMode::StreamChat,
        credential_revision,
    );
}

/// 这个地址与模型已证实不认“关闭思考”参数（本次运行内有效，写入统一 `DialectCapabilityCache`）。
pub fn mark_thinking_off_unsupported(base_url: &str, model: &str) {
    mark_thinking_off_unsupported_with_revision(base_url, model, 0);
}

pub(crate) fn mark_max_completion_tokens_required_for(
    base_url: &str,
    model: &str,
    mode: moss_ai_protocol::dialect::CacheRequestMode,
    credential_revision: u64,
) {
    let key = voice_dialect_key(base_url, model, mode, credential_revision);
    dialect_cache().record_max_completion_required(
        key,
        moss_ai_protocol::dialect::CacheResponseSignal::ValidTextContent,
    );
}

/// 这个地址与模型已证实要求用 `max_completion_tokens` 替代已废弃的 `max_tokens`（写入统一 `DialectCapabilityCache`）。
pub fn mark_max_completion_tokens_required(base_url: &str, model: &str) {
    mark_max_completion_tokens_required_for(
        base_url,
        model,
        moss_ai_protocol::dialect::CacheRequestMode::StreamChat,
        0,
    );
}

pub(crate) fn prefers_max_completion_tokens_for(
    base_url: &str,
    model: &str,
    mode: moss_ai_protocol::dialect::CacheRequestMode,
    credential_revision: u64,
) -> bool {
    let normalized = llm_base_url(base_url);
    let key = voice_dialect_key(base_url, model, mode, credential_revision);
    dialect_cache().prefers_max_completion_tokens(&key, &normalized, model)
}

/// 判断是否应直接发送 `max_completion_tokens`（官方 OpenAI gpt-5/o1/o3/o4 或本次运行已观察到拒收 `max_tokens`）。
pub fn prefers_max_completion_tokens(base_url: &str, model: &str) -> bool {
    prefers_max_completion_tokens_for(
        base_url,
        model,
        moss_ai_protocol::dialect::CacheRequestMode::StreamChat,
        0,
    )
}

/// 判断 HTTP 400/422 响应体是否明确拒绝旧参数 `max_tokens`（要求换 `max_completion_tokens`）。
pub fn error_rejects_max_tokens(body: &str) -> bool {
    moss_ai_protocol::dialect::error_rejects_max_tokens(body)
}

/// 判断 HTTP 400/422 响应体是否明确拒绝关思考附加参数（避免无关 400 误写全局缓存）。
pub fn error_rejects_thinking_param(body: &str) -> bool {
    moss_ai_protocol::dialect::error_rejects_thinking_param(body)
}

pub(crate) fn fast_reply_params_for(
    base_url: &str,
    model: &str,
    mode: moss_ai_protocol::dialect::CacheRequestMode,
    credential_revision: u64,
) -> Option<serde_json::Map<String, Value>> {
    let normalized = llm_base_url(base_url);
    let key = voice_dialect_key(base_url, model, mode, credential_revision);
    dialect_cache().thinking_off_params(&key, &normalized, model)
}

/// 按指定凭据代次读取开启“快速回答”时应附带的关闭思考参数。
pub fn fast_reply_params_with_revision(
    base_url: &str,
    model: &str,
    credential_revision: u64,
) -> Option<serde_json::Map<String, Value>> {
    fast_reply_params_for(
        base_url,
        model,
        moss_ai_protocol::dialect::CacheRequestMode::StreamChat,
        credential_revision,
    )
}

/// 开启“快速回答”时本次请求要附带的参数：服务商不在表里或已证实不支持时为 `None`。
pub fn fast_reply_params(base_url: &str, model: &str) -> Option<serde_json::Map<String, Value>> {
    fast_reply_params_with_revision(base_url, model, 0)
}

/// 大模型服务端自带联网搜索（2026-12-02，n203）：仅覆盖单次 `/chat/completions` 请求即可由服务端完成检索的已知平台，
/// 不猜未知兼容接口，不伪造需要多轮回显的私有伪工具流。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum WebSearchPatch {
    /// 顶层请求体附加字段（如阿里云百炼 `"enable_search": true`、OpenRouter `"plugins": [{"id": "web"}]`）
    BodyFields(serde_json::Map<String, Value>),
    /// OpenRouter 模型名已自带 `:online` 后缀（开启时原样保留模型名，关闭时剥离后缀并显式禁用 `web` 插件）
    OpenRouterOnlineSuffix,
    /// 智谱 GLM `tools` 数组追加 `{"type": "web_search", "web_search": {"enable": true}}`
    ZhipuTool,
}

fn is_openrouter_base_url(base_url: &str) -> bool {
    let normalized = llm_base_url(base_url);
    reqwest::Url::parse(&normalized)
        .ok()
        .and_then(|url| {
            url.host_str().map(|h| {
                let host = h.to_ascii_lowercase();
                host == "openrouter.ai" || host.ends_with(".openrouter.ai")
            })
        })
        .unwrap_or(false)
}

fn strip_openrouter_online_suffix(model: &str) -> Option<&str> {
    let trimmed = model.trim();
    const SUFFIX: &[u8] = b":online";
    let bytes = trimmed.as_bytes();
    if bytes.len() > SUFFIX.len()
        && bytes[bytes.len() - SUFFIX.len()..].eq_ignore_ascii_case(SUFFIX)
    {
        let base = trimmed.get(..bytes.len() - SUFFIX.len())?.trim();
        (!base.is_empty()).then_some(base)
    } else {
        None
    }
}

/// 返回该大模型地址对应的服务端原生联网平台名称（用于界面实时展示是否支持免额外密钥联网）；不支持时返回 `None`。
pub fn web_search_vendor_label(base_url: &str, _model: &str) -> Option<&'static str> {
    let normalized = llm_base_url(base_url);
    let host = reqwest::Url::parse(&normalized)
        .ok()?
        .host_str()?
        .to_ascii_lowercase();
    let on = |suffix: &str| host == suffix || host.ends_with(&format!(".{suffix}"));
    if is_alibaba_compat_host(&host) {
        Some("阿里云百炼 / 千问")
    } else if on("openrouter.ai") {
        Some("OpenRouter")
    } else if on("bigmodel.cn") || on("z.ai") {
        Some("智谱 GLM")
    } else {
        None
    }
}

pub(crate) fn web_search_patch(base_url: &str, model: &str) -> Option<WebSearchPatch> {
    let normalized = llm_base_url(base_url);
    let host = reqwest::Url::parse(&normalized)
        .ok()?
        .host_str()?
        .to_ascii_lowercase();
    let on = |suffix: &str| host == suffix || host.ends_with(&format!(".{suffix}"));
    if is_alibaba_compat_host(&host) {
        json!({"enable_search": true})
            .as_object()
            .cloned()
            .map(WebSearchPatch::BodyFields)
    } else if on("openrouter.ai") {
        if strip_openrouter_online_suffix(model).is_some() {
            Some(WebSearchPatch::OpenRouterOnlineSuffix)
        } else {
            json!({"plugins": [{"id": "web"}]})
                .as_object()
                .cloned()
                .map(WebSearchPatch::BodyFields)
        }
    } else if on("bigmodel.cn") || on("z.ai") {
        Some(WebSearchPatch::ZhipuTool)
    } else {
        None
    }
}

/// 判断 400 / 422 响应体是否明确因“不支持/不认识联网搜索参数”而拒绝请求。
/// 单次搜索结果触发内容风控（如百炼 `DataInspectionFailed`、智谱 `1301`）或上下文超长等单轮错误返回 `false`，
/// 避免去掉搜索重试成功后把正常支持联网的模型误标为永久不支持。
pub(crate) fn error_explicitly_rejects_web_search(bytes: &[u8]) -> bool {
    let raw = String::from_utf8_lossy(bytes);
    if raw.trim().is_empty() {
        return false;
    }
    let parsed = serde_json::from_slice::<Value>(bytes).ok();
    let code = parsed
        .as_ref()
        .and_then(|v| {
            v.pointer("/error/code")
                .or_else(|| v.get("code"))
                .and_then(|c| {
                    c.as_str()
                        .map(str::to_owned)
                        .or_else(|| c.as_i64().map(|n| n.to_string()))
                })
        })
        .unwrap_or_default()
        .to_ascii_lowercase();
    let param = parsed
        .as_ref()
        .and_then(|v| {
            v.pointer("/error/param")
                .or_else(|| v.get("param"))
                .and_then(Value::as_str)
        })
        .unwrap_or_default()
        .to_ascii_lowercase();
    let msg = parsed
        .as_ref()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.pointer("/data/error/message"))
                .or_else(|| v.get("message"))
                .or_else(|| v.get("detail"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| raw.into_owned());
    let lower = msg.to_ascii_lowercase();

    const MODERATION_OR_QUERY_CODES: &[&str] = &[
        "datainspectionfailed",
        "content_filter",
        "contentfilter",
        "1301",
        "context_length_exceeded",
        "rate_limit_exceeded",
        "insufficient_quota",
    ];
    if MODERATION_OR_QUERY_CODES.iter().any(|c| code.contains(c))
        || [
            "datainspectionfailed",
            "inappropriate content",
            "content_filter",
            "content management policy",
            "maximum context length",
            "敏感",
            "安全审核",
            "违规",
        ]
        .iter()
        .any(|kw| lower.contains(kw))
    {
        return false;
    }

    const SEARCH_PARAM_NAMES: &[&str] = &["enable_search", "web_search", "plugins"];
    if SEARCH_PARAM_NAMES
        .iter()
        .any(|p| param == *p || param.starts_with(&format!("{p}.")))
    {
        return true;
    }

    let mentions_search_field = [
        "enable_search",
        "web_search",
        "plugins",
        ":online",
        "online search",
        "联网搜索",
        "搜索功能",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    if !mentions_search_field {
        return false;
    }

    let param_error_code = [
        "invalidparameter",
        "invalid_request_error",
        "unsupported",
        "unknown_parameter",
        "unrecognized",
        "1210",
        "1214",
    ]
    .iter()
    .any(|c| code.contains(c));
    param_error_code
        || [
            "not support",
            "unsupported",
            "does not support",
            "unknown",
            "unrecognized",
            "unexpected",
            "extra inputs",
            "extra_forbidden",
            "not allowed",
            "not permitted",
            "invalid",
            "disallow",
            "不支持",
            "不认识",
            "未知",
            "无效",
            "未开通",
        ]
        .iter()
        .any(|kw| lower.contains(kw))
}

fn web_search_unsupported() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static SET: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    SET.get_or_init(Default::default)
}

/// 这个地址与模型在本次运行中已证实拒绝原生联网参数（返回 400 / 422 且去掉后重试成功）。
pub fn mark_web_search_unsupported(base_url: &str, model: &str) {
    if let Ok(mut set) = web_search_unsupported().lock() {
        set.insert(thinking_key(base_url, model));
    }
}

/// 查询该地址与模型在本次运行中是否已证实不支持原生联网参数。
pub fn is_web_search_marked_unsupported(base_url: &str, model: &str) -> bool {
    web_search_unsupported()
        .lock()
        .map(|set| set.contains(&thinking_key(base_url, model)))
        .unwrap_or(false)
}

pub fn is_cline_api_url(url: &str) -> bool {
    let normalized = normalize_service_url(url);
    reqwest::Url::parse(&normalized)
        .ok()
        .and_then(|parsed| {
            parsed.host_str().map(|host| {
                let lower = host.to_ascii_lowercase();
                lower == "cline.bot" || lower.ends_with(".cline.bot")
            })
        })
        .unwrap_or(false)
}

fn with_llm_compat(
    builder: reqwest::RequestBuilder,
    url: &str,
    api_key: &str,
) -> reqwest::RequestBuilder {
    let builder = with_auth(builder, api_key);
    if is_cline_api_url(url) {
        builder
            .header("X-Response-Format", "openai")
            .header("HTTP-Referer", "https://cline.bot")
            .header("X-Title", "Cline")
            .header("X-IS-MULTIROOT", "false")
            .header("X-CLIENT-TYPE", "cline-desktop")
    } else {
        builder
    }
}

// ---------------------------------------------------------------- 识别

pub struct OpenAiAsr {
    prompt: Option<String>,
    client: reqwest::Client,
    url: String,
    api_key: String,
    model: String,
    language: Option<String>,
    request_timeout: Duration,
}

impl OpenAiAsr {
    pub fn new(
        url: &str,
        api_key: &str,
        model: &str,
        language: Option<&str>,
    ) -> Result<Self, ProviderError> {
        let full = asr_full_url(url);
        moss_ai_protocol::url::validate_whisper_endpoint(
            moss_ai_protocol::registry::ProviderProtocolFamily::OpenAiCompat,
            &full,
        )
        .and_then(|()| moss_ai_protocol::url::validate_http_audio_model(model))
        .map_err(|reason| ProviderError::with_category(crate::DiagCategory::Config, reason))?;
        Ok(Self {
            prompt: None,
            client: client_for_url(&full)?,
            url: full,
            api_key: api_key.trim().to_owned(),
            model: model.trim().to_owned(),
            language: language
                .map(str::to_owned)
                .filter(|language| !language.is_empty()),
            request_timeout: AUDIO_TIMEOUT,
        })
    }

    /// 槽位真测：关闭 reqwest 自动重试，总超时用调用方传入的预算。
    pub fn for_slot_probe(
        url: &str,
        api_key: &str,
        model: &str,
        timeout: Duration,
    ) -> Result<Self, ProviderError> {
        let mut asr = Self::new(url, api_key, model, None)?;
        asr.client = no_retry_client_for_url(&asr.url)?;
        asr.request_timeout = timeout;
        Ok(asr)
    }

    /// 关闭 reqwest 0.13 底层自动重试（供 AI 整链测试使用，保证实际外发次数不超过预扣配额）。
    pub fn without_http_retries(mut self) -> Result<Self, ProviderError> {
        self.client = no_retry_client_for_url(&self.url)?;
        Ok(self)
    }

    pub fn with_hotwords(mut self, words: &[String]) -> Self {
        let prompt = words
            .iter()
            .take(64)
            .map(|w| {
                w.chars()
                    .filter(|c| !c.is_control())
                    .take(32)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("、");
        self.prompt = (!prompt.is_empty()).then_some(prompt);
        self
    }

    fn multipart(&self, wav: &[u8], boundary: &str) -> Vec<u8> {
        let mut body = Vec::with_capacity(wav.len() + 512);
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(wav);
        let mut field = |name: &str, value: &str| {
            body.extend_from_slice(
                format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}").as_bytes(),
            );
        };
        field("model", &self.model);
        field("response_format", "json");
        if let Some(prompt) = &self.prompt {
            field("prompt", prompt);
        }
        if let Some(language) = &self.language {
            field("language", language);
        }
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        body
    }
}

fn asr_content_type_is_html(content_type: &str) -> bool {
    let lower = content_type.to_ascii_lowercase();
    lower.contains("text/html") || lower.contains("application/xhtml+xml")
}

fn asr_body_is_html(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let head: String = text.trim_start().chars().take(24).collect();
    let lower = head.to_ascii_lowercase();
    lower.starts_with("<!doctype html") || lower.starts_with("<html")
}

fn asr_html_error() -> ProviderError {
    ProviderError::with_category(
        crate::DiagCategory::Config,
        "语音识别返回了网页而不是识别结果",
    )
}

impl OpenAiAsr {
    /// 执行一次语音识别并同时返回上游真实 HTTP 状态码（供槽位真测使用，不改变 `Asr::transcribe` 行为）。
    pub async fn transcribe_with_status(
        &self,
        pcm: &[i16],
        sample_rate: u32,
    ) -> Result<(u16, String), ProviderError> {
        const LABEL: &str = "语音识别";
        let boundary = "moss-voice-7d1a5c0e9b";
        let body = self.multipart(&encode_wav(pcm, sample_rate), boundary);
        let request = self
            .client
            .post(&self.url)
            .timeout(self.request_timeout)
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body);
        let response = with_auth(request, &self.api_key)
            .send()
            .await
            .map_err(|error| describe_send_error(LABEL, &error))?;
        let response = check_status(LABEL, response).await?;
        let http_status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let bytes = read_body(LABEL, response, MAX_ERROR_BYTES).await?;
        // 先认带 text 字段的 JSON。Flask 一类服务会给合法 JSON 标上 text/html，不能先按头拦截。
        let text = match serde_json::from_slice::<Value>(&bytes) {
            Ok(value) => value
                .get("text")
                .and_then(Value::as_str)
                .map(|text| text.trim().to_owned())
                .ok_or_else(|| ProviderError::new("语音识别返回的结果缺少 text 字段"))?,
            Err(_) if asr_content_type_is_html(&content_type) || asr_body_is_html(&bytes) => {
                return Err(asr_html_error());
            }
            // response_format=text 的服务直接返回文字
            Err(_) => String::from_utf8_lossy(&bytes).trim().to_owned(),
        };
        Ok((http_status, text))
    }
}

impl Asr for OpenAiAsr {
    fn transcribe<'a>(
        &'a self,
        pcm: &'a [i16],
        sample_rate: u32,
    ) -> BoxFuture<'a, Result<String, ProviderError>> {
        Box::pin(async move {
            self.transcribe_with_status(pcm, sample_rate)
                .await
                .map(|(_, text)| text)
        })
    }
}

// ---------------------------------------------------------------- 合成

pub struct OpenAiTts {
    client: reqwest::Client,
    url: String,
    api_key: String,
    model: String,
    voice: String,
    speed: f32,
    request_timeout: Duration,
}

impl OpenAiTts {
    pub fn new(
        url: &str,
        api_key: &str,
        model: &str,
        voice: &str,
        speed: f32,
    ) -> Result<Self, ProviderError> {
        let full = tts_full_url(url);
        moss_ai_protocol::url::validate_http_audio_model(model)
            .map_err(|reason| ProviderError::with_category(crate::DiagCategory::Config, reason))?;
        Ok(Self {
            client: client_for_url(&full)?,
            url: full,
            api_key: api_key.trim().to_owned(),
            model: model.trim().to_owned(),
            voice: voice.trim().to_owned(),
            speed,
            request_timeout: AUDIO_TIMEOUT,
        })
    }

    /// 槽位真测：关闭 reqwest 自动重试，总超时用调用方传入的预算。
    pub fn for_slot_probe(
        url: &str,
        api_key: &str,
        model: &str,
        voice: &str,
        speed: f32,
        timeout: Duration,
    ) -> Result<Self, ProviderError> {
        let mut tts = Self::new(url, api_key, model, voice, speed)?;
        tts.client = no_retry_client_for_url(&tts.url)?;
        tts.request_timeout = timeout;
        Ok(tts)
    }

    /// 关闭 reqwest 0.13 底层自动重试（供 AI 整链测试使用，保证实际外发次数不超过预扣配额）。
    pub fn without_http_retries(mut self) -> Result<Self, ProviderError> {
        self.client = no_retry_client_for_url(&self.url)?;
        Ok(self)
    }
    /// 执行一次语音合成并同时返回上游真实 HTTP 状态码（供槽位真测使用，不改变 `Tts::synthesize` 行为）。
    pub async fn synthesize_with_status(&self, text: &str) -> Result<(u16, Pcm), ProviderError> {
        const LABEL: &str = "语音合成";
        let body = json!({
            "model": self.model,
            "input": text,
            "voice": self.voice,
            "speed": self.speed,
            "response_format": "wav",
        });
        let request = self
            .client
            .post(&self.url)
            .timeout(self.request_timeout)
            .json(&body);
        let response = with_auth(request, &self.api_key)
            .send()
            .await
            .map_err(|error| describe_send_error(LABEL, &error))?;
        let response = check_status(LABEL, response).await?;
        let http_status = response.status().as_u16();
        let pcm = decode_wav(&read_body(LABEL, response, MAX_AUDIO_BYTES).await?)?;
        Ok((http_status, pcm))
    }
}

impl Tts for OpenAiTts {
    fn voice_identity(&self) -> Option<String> {
        crate::cloud_voice_identity(&self.url, &self.model, &self.voice, self.speed)
    }

    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        Box::pin(async move { self.synthesize_with_status(text).await.map(|(_, pcm)| pcm) })
    }
}

// ---------------------------------------------------------------- 大模型

const MAX_SSE_LINE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SSE_EVENT_DATA_LINES: usize = 4096;
const MAX_STREAM_TEXT_BYTES: usize = 512 * 1024;
const MAX_TOOL_CALLS_PER_TURN: usize = 64;
const MAX_TOOL_ARG_BYTES: usize = 256 * 1024;

/// 服务器推送事件（SSE）解码：按行切分，收集 `data:` 字段，空行结束一个事件。
#[derive(Default)]
pub struct SseDecoder {
    pending: Vec<u8>,
    data: Vec<String>,
    discard_current_line: bool,
}

impl SseDecoder {
    /// 送入一段字节，返回完整事件的 data（多行 data 以换行连接）。半个 UTF-8 字符留到下一段。
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut events = Vec::new();
        let mut slice = bytes;
        while !slice.is_empty() {
            if self.discard_current_line {
                if let Some(nl) = slice.iter().position(|b| *b == b'\n') {
                    self.discard_current_line = false;
                    slice = &slice[nl + 1..];
                } else {
                    break;
                }
                continue;
            }
            if let Some(nl) = slice.iter().position(|b| *b == b'\n') {
                self.pending.extend_from_slice(&slice[..=nl]);
                slice = &slice[nl + 1..];
                let line_bytes = std::mem::take(&mut self.pending);
                let line = String::from_utf8_lossy(&line_bytes);
                let line = line.trim_end_matches(['\n', '\r']);
                if line.is_empty() {
                    if !self.data.is_empty() {
                        events.push(self.data.join("\n"));
                        self.data.clear();
                    }
                } else if let Some(value) = line.strip_prefix("data:")
                    && self.data.len() < MAX_SSE_EVENT_DATA_LINES
                {
                    self.data
                        .push(value.strip_prefix(' ').unwrap_or(value).to_owned());
                }
            } else {
                let remain = MAX_SSE_LINE_BYTES.saturating_sub(self.pending.len());
                if slice.len() <= remain {
                    self.pending.extend_from_slice(slice);
                } else {
                    self.pending.clear();
                    self.discard_current_line = true;
                }
                break;
            }
        }
        events
    }

    /// 流结束：送出最后一个没有空行结尾的事件。
    pub fn finish(&mut self) -> Option<String> {
        if !self.pending.is_empty() {
            let rest = std::mem::take(&mut self.pending);
            let line = String::from_utf8_lossy(&rest);
            if let Some(value) = line.trim_end().strip_prefix("data:") {
                self.data.push(value.trim_start().to_owned());
            }
        }
        (!self.data.is_empty()).then(|| std::mem::take(&mut self.data).join("\n"))
    }
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

fn value_has_non_empty_content(val: &Value) -> bool {
    match val {
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => items.iter().any(|item| match item {
            Value::String(s) => !s.is_empty(),
            Value::Object(map) => [
                "text",
                "thinking",
                "reasoning",
                "reasoning_content",
                "content",
            ]
            .iter()
            .any(|k| map.get(*k).is_some_and(value_has_non_empty_content)),
            _ => false,
        }),
        Value::Object(map) => [
            "text",
            "thinking",
            "reasoning",
            "reasoning_content",
            "content",
        ]
        .iter()
        .any(|k| map.get(*k).is_some_and(value_has_non_empty_content)),
        _ => false,
    }
}

/// 判断流式块中是否包含任意模型输出增量（正文、`<think>`、`reasoning_content` / `reasoning` 等思考字段或工具调用增量）。
/// 仅用于解除对话 8 秒首个输出超时上限；思考字段不进入 [`StreamAccumulator`]，不会被合成播报。
fn chunk_has_any_model_delta(chunk: &Value) -> bool {
    let payload = if chunk.get("choices").is_some() || chunk.get("error").is_some() {
        chunk
    } else {
        chunk.get("data").unwrap_or(chunk)
    };
    let Some(choice) = payload.get("choices").and_then(|choices| choices.get(0)) else {
        return false;
    };
    let Some(delta) = choice.get("delta").or_else(|| choice.get("message")) else {
        return false;
    };
    if delta
        .get("tool_calls")
        .and_then(Value::as_array)
        .is_some_and(|calls| !calls.is_empty())
    {
        return true;
    }
    [
        "content",
        "reasoning_content",
        "reasoning",
        "reasoning_details",
        "thinking",
    ]
    .iter()
    .any(|field| delta.get(*field).is_some_and(value_has_non_empty_content))
}

fn parse_usage(usage: &Value) -> Option<LlmUsage> {
    let obj = usage.as_object()?;
    let prompt_tokens = obj.get("prompt_tokens")?.as_u64()?;
    let cached_prompt_tokens = usage
        .pointer("/prompt_tokens_details/cached_tokens")
        .and_then(Value::as_u64)
        .or_else(|| obj.get("prompt_cache_hit_tokens").and_then(Value::as_u64));
    Some(LlmUsage {
        prompt_tokens,
        cached_prompt_tokens,
    })
}

/// 把流式的 `choices[0].delta` 累积成完整回复，并记录最后一个带 `usage` 分片的输入与缓存命中统计。
#[derive(Default)]
pub struct StreamAccumulator {
    text: String,
    calls: Vec<PartialCall>,
    usage: Option<LlmUsage>,
}

impl StreamAccumulator {
    /// 处理一个数据块，返回其中的文字增量。
    pub fn apply(&mut self, chunk: &Value) -> Result<Option<String>, ProviderError> {
        let payload = if chunk.get("choices").is_some()
            || chunk.get("error").is_some()
            || chunk.get("usage").is_some()
        {
            chunk
        } else {
            chunk.get("data").unwrap_or(chunk)
        };
        if let Some(error) = payload
            .get("error")
            .filter(|v| !v.is_null() && v.as_bool() != Some(false))
        {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| error.as_str())
                .unwrap_or("未知错误");
            let scrubbed = crate::scrub_diagnostic_text(message);
            let short: String = scrubbed.chars().take(120).collect();
            let msg = format!("大模型返回错误：{short}");
            return Err(ProviderError::new(msg.clone()).with_upstream_error(
                moss_ai_protocol::error::UpstreamError::embedded_error(
                    moss_ai_protocol::error::FailureStage::StreamFirstToken,
                    msg,
                ),
            ));
        }
        if moss_ai_protocol::dialect::has_embedded_upstream_error(chunk) {
            let message = chunk
                .get("message")
                .or_else(|| payload.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("上游返回内嵌错误");
            let scrubbed = crate::scrub_diagnostic_text(message);
            let short: String = scrubbed.chars().take(120).collect();
            let msg = format!("大模型返回错误：{short}");
            return Err(ProviderError::new(msg.clone()).with_upstream_error(
                moss_ai_protocol::error::UpstreamError::embedded_error(
                    moss_ai_protocol::error::FailureStage::StreamFirstToken,
                    msg,
                ),
            ));
        }
        if let Some(usage) = payload.get("usage").and_then(parse_usage) {
            self.usage = Some(usage);
        }
        let Some(choice) = payload.get("choices").and_then(|choices| choices.get(0)) else {
            return Ok(None);
        };
        // 流式为 delta；不支持流式的服务返回完整 message
        let delta = choice.get("delta").or_else(|| choice.get("message"));
        let Some(delta) = delta else { return Ok(None) };
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for (position, call) in calls.iter().enumerate() {
                let index = match call.get("index").and_then(Value::as_u64) {
                    Some(raw) => usize::try_from(raw).unwrap_or(usize::MAX),
                    None => position,
                };
                if index >= MAX_TOOL_CALLS_PER_TURN {
                    return Err(ProviderError::new(format!(
                        "大模型单轮返回的工具调用下标越界（index={index}，上限 {MAX_TOOL_CALLS_PER_TURN}）"
                    )));
                }
                while self.calls.len() <= index {
                    self.calls.push(PartialCall::default());
                }
                let slot = &mut self.calls[index];
                if let Some(id) = call.get("id").and_then(Value::as_str)
                    && slot.id.len() + id.len() <= 256
                {
                    slot.id = id.to_owned();
                }
                if let Some(function) = call.get("function") {
                    if let Some(name) = function.get("name").and_then(Value::as_str)
                        && slot.name.len() + name.len() <= 256
                    {
                        slot.name.push_str(name);
                    }
                    if let Some(arguments) = function.get("arguments").and_then(Value::as_str) {
                        if slot.arguments.len() + arguments.len() > MAX_TOOL_ARG_BYTES {
                            return Err(ProviderError::new("大模型返回的工具参数体积超出安全上限"));
                        }
                        slot.arguments.push_str(arguments);
                    }
                }
            }
        }
        let content_delta = match delta.get("content") {
            Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
            Some(Value::Array(items)) => {
                let mut combined = String::new();
                for item in items {
                    match item {
                        Value::String(s) => combined.push_str(s),
                        Value::Object(map) => {
                            let kind = map
                                .get("type")
                                .and_then(Value::as_str)
                                .map(|s| s.to_ascii_lowercase());
                            if matches!(kind.as_deref(), Some("thinking" | "reasoning")) {
                                continue;
                            }
                            if matches!(kind.as_deref(), None | Some("text" | "output_text"))
                                && let Some(s) = map.get("text").and_then(Value::as_str)
                            {
                                combined.push_str(s);
                            }
                        }
                        _ => {}
                    }
                }
                (!combined.is_empty()).then_some(combined)
            }
            _ => None,
        };
        match content_delta {
            Some(text) => {
                if self.text.len() + text.len() > MAX_STREAM_TEXT_BYTES {
                    return Err(ProviderError::new("大模型单轮返回的正文长度超出安全上限"));
                }
                self.text.push_str(&text);
                Ok(Some(text))
            }
            None => Ok(None),
        }
    }

    pub fn finish(self) -> LlmReply {
        let tool_calls = self
            .calls
            .into_iter()
            .enumerate()
            .filter(|(_, call)| !call.name.is_empty())
            .map(|(index, call)| {
                let id = if call.id.is_empty() {
                    format!("call_{index}")
                } else {
                    call.id
                };
                let arguments = if call.arguments.trim().is_empty() {
                    "{}".to_owned()
                } else {
                    call.arguments
                };
                ToolCall::new(id, call.name, arguments)
            })
            .collect();
        LlmReply {
            text: self.text,
            tool_calls,
            usage: self.usage,
        }
    }
}

pub struct OpenAiLlm {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
    /// 五维方言缓存凭据隔离键：统一由 [`credential_fingerprint`] 从实际 API 密钥单向派生。
    credential_revision: u64,
    /// 快速回答开启且服务商在表里时要附带的关闭思考参数（见 [`thinking_off_params`]）
    thinking_off: Option<serde_json::Map<String, Value>>,
    /// 原生联网搜索参数与实时开关（默认关闭；仅用户在桌面主窗口“联网查询插件”开启后生效）
    web_search: Option<WebSearchPatch>,
    web_search_gate: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// 可选首字超时上限（后台摘要等非实时对话调用保持 `None`，沿用 30 秒 [`LLM_IDLE_TIMEOUT`]）
    first_token_timeout: Option<Duration>,
    /// 为 true 时同时关闭 400/422 改参重发，严格最多发出 1 次请求（AI 调试测试专用，默认 false 不影响日常对话）。
    disable_compat_retries: bool,
}

impl OpenAiLlm {
    pub fn new(base_url: &str, api_key: &str, model: &str) -> Result<Self, ProviderError> {
        let normalized = llm_base_url(base_url);
        let trimmed_key = api_key.trim().to_owned();
        let credential_revision = credential_fingerprint(&trimmed_key);
        Ok(Self {
            client: client_for_url(&normalized)?,
            base_url: normalized,
            api_key: trimmed_key,
            model: model.trim().to_owned(),
            credential_revision,
            thinking_off: None,
            web_search: None,
            web_search_gate: None,
            first_token_timeout: None,
            disable_compat_retries: false,
        })
    }

    /// 开启后对认识的服务商附带“关闭思考”参数（语音对话固定开启）。
    pub fn with_fast_reply(mut self, enabled: bool) -> Self {
        self.thinking_off = if enabled {
            thinking_off_params(&self.base_url, &self.model)
        } else {
            None
        };
        self
    }

    /// 按固定布尔值配置大模型服务端自带联网搜索（默认关，试跑等一次性请求使用）。
    pub fn with_web_search(mut self, enabled: bool) -> Self {
        self.web_search = if enabled {
            web_search_patch(&self.base_url, &self.model)
        } else {
            None
        };
        self.web_search_gate = None;
        self
    }

    /// 绑定实时开关配置大模型服务端自带联网搜索（长驻对话服务使用，保存插件开关后下一轮立即生效、不断开小智连接）。
    pub fn with_web_search_gate(
        mut self,
        gate: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        self.web_search = web_search_patch(&self.base_url, &self.model);
        self.web_search_gate = Some(gate);
        self
    }

    /// 为首个输出（含思考内容、正文或工具调用增量）单独设置超时上限，后续流式间隔仍按 30 秒。
    pub fn with_first_token_timeout(mut self, timeout: Duration) -> Self {
        self.first_token_timeout = Some(timeout);
        self
    }

    /// 关闭 reqwest 0.13 底层自动重试（供 AI 整链测试使用，保证实际外发次数不超过预扣配额）。
    pub fn without_http_retries(mut self) -> Result<Self, ProviderError> {
        self.client = no_retry_client_for_url(&self.base_url)?;
        Ok(self)
    }

    /// 同时关闭 reqwest 底层重试与 400/422 改参重发，严格最多发出 1 次上游请求（供 AI 调试入口长期记忆提取校验使用；默认不生效）。
    pub fn without_any_retries(mut self) -> Result<Self, ProviderError> {
        self.client = no_retry_client_for_url(&self.base_url)?;
        self.disable_compat_retries = true;
        Ok(self)
    }

    /// 供短预算或已显式构造的测试验证。
    #[cfg(test)]
    fn with_thinking_off(mut self, params: serde_json::Map<String, Value>) -> Self {
        self.thinking_off = Some(params);
        self
    }

    /// 测试用：直接指定联网搜索补丁（本机回环假服务的地址不在服务商表里）。
    #[cfg(test)]
    fn with_web_search_patch(mut self, patch: WebSearchPatch) -> Self {
        self.web_search = Some(patch);
        self
    }

    pub fn request_body(&self, messages: &[ChatMessage], tools: &[ToolSpec]) -> Value {
        let extra = self.extra_params();
        let search = self.active_web_search();
        self.request_body_with(messages, tools, extra.as_ref(), search.as_ref())
    }

    fn extra_params(&self) -> Option<serde_json::Map<String, Value>> {
        let key = voice_dialect_key(
            &self.base_url,
            &self.model,
            moss_ai_protocol::dialect::CacheRequestMode::StreamChat,
            self.credential_revision,
        );
        if dialect_cache().is_thinking_unsupported(&key) {
            None
        } else {
            self.thinking_off.clone()
        }
    }

    fn active_web_search(&self) -> Option<WebSearchPatch> {
        let gate_on = self
            .web_search_gate
            .as_ref()
            .map(|gate| gate.load(std::sync::atomic::Ordering::Acquire))
            .unwrap_or(true);
        if !gate_on || is_web_search_marked_unsupported(&self.base_url, &self.model) {
            None
        } else {
            self.web_search.clone()
        }
    }

    fn request_body_with(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        extra: Option<&serde_json::Map<String, Value>>,
        search: Option<&WebSearchPatch>,
    ) -> Value {
        let openrouter = is_openrouter_base_url(&self.base_url);
        let model = if search.is_none() && openrouter {
            strip_openrouter_online_suffix(&self.model).unwrap_or(self.model.as_str())
        } else {
            self.model.as_str()
        };
        let mut body = json!({"model": model, "messages": messages, "stream": true});
        if supports_stream_usage(&self.base_url) {
            body["stream_options"] = json!({"include_usage": true});
        }
        let mut tool_items: Vec<Value> = tools.iter().map(ToolSpec::to_openai).collect();
        let has_function_tools = !tool_items.is_empty();
        if matches!(search, Some(WebSearchPatch::ZhipuTool))
            && !tools.iter().any(|tool| tool.name == "web_search")
        {
            tool_items.push(json!({
                "type": "web_search",
                "web_search": {"enable": true}
            }));
        }
        if !tool_items.is_empty() {
            body["tools"] = Value::Array(tool_items);
            if has_function_tools {
                body["tool_choice"] = json!("auto");
            }
        }
        if let (Some(extra), Some(map)) = (extra, body.as_object_mut()) {
            for (key, value) in extra {
                map.insert(key.clone(), value.clone());
            }
        }
        match (search, body.as_object_mut()) {
            (Some(WebSearchPatch::BodyFields(fields)), Some(map)) => {
                for (key, value) in fields {
                    map.insert(key.clone(), value.clone());
                }
            }
            // OpenRouter 关停状态、后台摘要及搜索 400 回退时始终显式携带 enabled:false，
            // 绝不在回退重试中剥掉它以免恢复账号默认/预置联网搜索。
            (None, Some(map)) if openrouter => {
                map.insert("plugins".into(), json!([{"id": "web", "enabled": false}]));
            }
            _ => {}
        }
        body
    }

    async fn send_once(
        &self,
        endpoint: &str,
        body: &Value,
        first_deadline: Option<(Duration, Instant)>,
    ) -> Result<reqwest::Response, ProviderError> {
        let send = with_llm_compat(
            self.client.post(endpoint).json(body),
            endpoint,
            &self.api_key,
        )
        .send();
        if let Some((limit, dl)) = first_deadline {
            let remain = dl.saturating_duration_since(Instant::now());
            if remain.is_zero() {
                return Err(llm_first_token_timeout_error(limit));
            }
            let wait = remain.min(LLM_IDLE_TIMEOUT);
            tokio::time::timeout(wait, send)
                .await
                .map_err(|_| {
                    if wait < LLM_IDLE_TIMEOUT {
                        llm_first_token_timeout_error(limit)
                    } else {
                        ProviderError::new("大模型请求超时（30 秒无响应）")
                    }
                })?
                .map_err(|error| describe_send_error("大模型", &error))
        } else {
            tokio::time::timeout(LLM_IDLE_TIMEOUT, send)
                .await
                .map_err(|_| ProviderError::new("大模型请求超时（30 秒无响应）"))?
                .map_err(|error| describe_send_error("大模型", &error))
        }
    }

    async fn run(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        deltas: UnboundedSender<String>,
        first_token_timeout: Option<Duration>,
        allow_web_search: bool,
    ) -> Result<LlmReply, ProviderError> {
        const LABEL: &str = "大模型";
        let now = Instant::now();
        let deadline = now + LLM_TOTAL_TIMEOUT;
        let first_deadline = first_token_timeout.map(|limit| (limit, now + limit));
        let endpoint = format!("{}/chat/completions", self.base_url);
        let extra = self.extra_params();
        let search = allow_web_search.then(|| self.active_web_search()).flatten();
        let mut response = self
            .send_once(
                &endpoint,
                &self.request_body_with(messages, tools, extra.as_ref(), search.as_ref()),
                first_deadline,
            )
            .await?;
        let mut mark_web_search_on_valid = false;
        let mut mark_thinking_on_valid = false;
        if !self.disable_compat_retries && matches!(response.status().as_u16(), 400 | 422) {
            let deterministic_body_err = |code: u16| {
                let err = classify_http_status(LABEL, code, None);
                err.clone().with_upstream_error(
                    moss_ai_protocol::error::UpstreamError::http_status(
                        code,
                        moss_ai_protocol::error::FailureStage::ErrorBodyRead,
                        err.message,
                    ),
                )
            };
            if search.is_some() {
                let first_status = response.status().as_u16();
                let first_err_body = match read_body_until(
                    LABEL,
                    response,
                    MAX_ERROR_BYTES,
                    first_deadline,
                    deadline,
                )
                .await
                {
                    Ok(bytes) => bytes,
                    Err(_) => return Err(deterministic_body_err(first_status)),
                };
                let rejected_search_param = error_explicitly_rejects_web_search(&first_err_body);
                // 先单独去掉原生联网参数重试（OpenRouter 转为显式 enabled:false）：
                // 仅当服务商明确拒绝联网参数且重试拿到有效正文/工具调用时，才把联网记为不支持；
                // 单次搜索结果命中内容风控（如百炼 DataInspectionFailed）退回无搜索答复，不误关后续轮次的联网能力。
                let retry_no_search = self
                    .send_once(
                        &endpoint,
                        &self.request_body_with(messages, tools, extra.as_ref(), None),
                        first_deadline,
                    )
                    .await?;
                if retry_no_search.status().is_success() {
                    if rejected_search_param {
                        mark_web_search_on_valid = true;
                    }
                    response = retry_no_search;
                } else if extra.is_some() && matches!(retry_no_search.status().as_u16(), 400 | 422)
                {
                    // 保留既有去参重试语义（PR-02）：带上关思考参数遇 400/422 均去参重试一次，
                    // 但仅当错误体明确拒绝关思考参数且重试拿到有效正文/工具调用时才写入能力缓存。
                    let second_status = retry_no_search.status().as_u16();
                    let second_err_body = match read_body_until(
                        LABEL,
                        retry_no_search,
                        MAX_ERROR_BYTES,
                        first_deadline,
                        deadline,
                    )
                    .await
                    {
                        Ok(bytes) => bytes,
                        Err(_) => return Err(deterministic_body_err(second_status)),
                    };
                    let explicitly_rejected_thinking =
                        error_rejects_thinking_param(&String::from_utf8_lossy(&second_err_body));
                    let retry_plain = self
                        .send_once(
                            &endpoint,
                            &self.request_body_with(messages, tools, None, None),
                            first_deadline,
                        )
                        .await?;
                    if retry_plain.status().is_success() {
                        if explicitly_rejected_thinking {
                            mark_thinking_on_valid = true;
                        }
                        if rejected_search_param {
                            mark_web_search_on_valid = true;
                        }
                    }
                    response = retry_plain;
                } else {
                    response = retry_no_search;
                }
            } else if extra.is_some() {
                // 保留既有去参重试语义（PR-02）：带上关思考参数遇 400/422 均去参重试一次，
                // 但仅当错误体明确拒绝关思考参数且重试拿到有效正文/工具调用时才写入能力缓存，防止无关 400 污染。
                let first_status = response.status().as_u16();
                let first_err_body = match read_body_until(
                    LABEL,
                    response,
                    MAX_ERROR_BYTES,
                    first_deadline,
                    deadline,
                )
                .await
                {
                    Ok(bytes) => bytes,
                    Err(_) => return Err(deterministic_body_err(first_status)),
                };
                let explicitly_rejected_thinking =
                    error_rejects_thinking_param(&String::from_utf8_lossy(&first_err_body));
                let retry = self
                    .send_once(
                        &endpoint,
                        &self.request_body_with(messages, tools, None, None),
                        first_deadline,
                    )
                    .await?;
                if retry.status().is_success() && explicitly_rejected_thinking {
                    mark_thinking_on_valid = true;
                }
                response = retry;
            }
        }
        let mut response = check_status_until(LABEL, response, first_deadline, deadline).await?;
        let mut decoder = SseDecoder::default();
        let mut accumulator = StreamAccumulator::default();
        let mut got_first_output = false;
        let mut raw = Vec::new();
        let mut saw_event = false;
        let mut sse_finished_cleanly = false;
        let mut saw_ambiguous_error = false;
        let handle = |payload: &str,
                      accumulator: &mut StreamAccumulator,
                      got_first_output: &mut bool,
                      sse_finished_cleanly: &mut bool,
                      saw_ambiguous_error: &mut bool|
         -> Result<bool, ProviderError> {
            if payload.trim() == "[DONE]" {
                *sse_finished_cleanly = true;
                return Ok(true);
            }
            let Ok(value) = serde_json::from_str::<Value>(payload) else {
                return Ok(false);
            };
            if moss_ai_protocol::dialect::classify_embedded_upstream_error(&value)
                == moss_ai_protocol::dialect::EmbeddedErrorDecision::AmbiguousErrorWithPayload
            {
                *saw_ambiguous_error = true;
            }
            let choice = value
                .pointer("/choices/0")
                .or_else(|| value.pointer("/data/choices/0"));
            if choice
                .and_then(|c| c.get("finish_reason"))
                .and_then(Value::as_str)
                .is_some_and(|r| !r.trim().is_empty())
            {
                *sse_finished_cleanly = true;
            }
            if chunk_has_any_model_delta(&value) {
                *got_first_output = true;
            }
            if let Some(text) = accumulator.apply(&value)? {
                *got_first_output = true;
                let _ = deltas.send(text);
            }
            if !accumulator.calls.is_empty() {
                *got_first_output = true;
            }
            Ok(false)
        };
        'stream: loop {
            let chunk = if !got_first_output && let Some((limit, dl)) = first_deadline {
                let remain = dl.saturating_duration_since(Instant::now());
                if remain.is_zero() {
                    return Err(llm_first_token_timeout_error(limit));
                }
                let wait = remain
                    .min(LLM_IDLE_TIMEOUT)
                    .min(deadline.saturating_duration_since(Instant::now()));
                tokio::time::timeout(wait, response.chunk())
                    .await
                    .map_err(|_| {
                        if remain <= LLM_IDLE_TIMEOUT {
                            llm_first_token_timeout_error(limit)
                        } else {
                            ProviderError::new("大模型输出中断（超时）")
                        }
                    })?
                    .map_err(|error| describe_send_error(LABEL, &error))?
            } else {
                let wait = LLM_IDLE_TIMEOUT.min(deadline.saturating_duration_since(Instant::now()));
                tokio::time::timeout(wait, response.chunk())
                    .await
                    .map_err(|_| ProviderError::new("大模型输出中断（超时）"))?
                    .map_err(|error| describe_send_error(LABEL, &error))?
            };
            let Some(chunk) = chunk else { break };
            if !saw_event && raw.len() < MAX_ERROR_BYTES {
                raw.extend_from_slice(&chunk);
            }
            for payload in decoder.push(&chunk) {
                saw_event = true;
                if handle(
                    &payload,
                    &mut accumulator,
                    &mut got_first_output,
                    &mut sse_finished_cleanly,
                    &mut saw_ambiguous_error,
                )? {
                    break 'stream;
                }
            }
        }
        if let Some(payload) = decoder.finish() {
            saw_event = true;
            handle(
                &payload,
                &mut accumulator,
                &mut got_first_output,
                &mut sse_finished_cleanly,
                &mut saw_ambiguous_error,
            )?;
        }
        if !saw_event {
            // 服务忽略了 stream=true，直接返回完整 JSON
            let value: Value = serde_json::from_slice(&raw)
                .map_err(|_| ProviderError::new("大模型返回的数据无法解析"))?;
            match moss_ai_protocol::dialect::classify_embedded_upstream_error(&value) {
                moss_ai_protocol::dialect::EmbeddedErrorDecision::AmbiguousErrorWithPayload => {
                    saw_ambiguous_error = true;
                }
                moss_ai_protocol::dialect::EmbeddedErrorDecision::EmbeddedError => {
                    let message = value
                        .pointer("/error/message")
                        .or_else(|| value.pointer("/data/error/message"))
                        .or_else(|| value.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("上游返回内嵌错误");
                    let scrubbed = crate::scrub_diagnostic_text(message);
                    let short: String = scrubbed.chars().take(120).collect();
                    return Err(ProviderError::new(format!("大模型返回错误：{short}")));
                }
                moss_ai_protocol::dialect::EmbeddedErrorDecision::Ok => {}
            }
            if let Some(text) = accumulator.apply(&value)? {
                let _ = deltas.send(text);
            }
        }
        let reply = accumulator.finish();
        // 仅在流式正常完结/整包拿到剥离 <think> 后的有效可见正文或纯工具调用、且未出现混合脏错误时才写入能力缓存（B2）。
        let (visible_text, _) = moss_ai_protocol::dialect::strip_think_tags(&reply.text);
        let signal = if saw_ambiguous_error {
            moss_ai_protocol::dialect::CacheResponseSignal::MixedErrorAndChoices
        } else if saw_event && !sse_finished_cleanly {
            moss_ai_protocol::dialect::CacheResponseSignal::SseMidStreamFailure
        } else if !visible_text.trim().is_empty() {
            moss_ai_protocol::dialect::CacheResponseSignal::ValidTextContent
        } else if !reply.tool_calls.is_empty() {
            moss_ai_protocol::dialect::CacheResponseSignal::ValidPureToolCalls
        } else {
            moss_ai_protocol::dialect::CacheResponseSignal::EmptyWithoutToolCalls
        };
        if signal.allows_cache_write() {
            if mark_web_search_on_valid {
                mark_web_search_unsupported(&self.base_url, &self.model);
            }
            if mark_thinking_on_valid {
                let key = voice_dialect_key(
                    &self.base_url,
                    &self.model,
                    moss_ai_protocol::dialect::CacheRequestMode::StreamChat,
                    self.credential_revision,
                );
                dialect_cache().record_thinking_unsupported(key, signal);
            }
        }
        Ok(reply)
    }
}

impl Llm for OpenAiLlm {
    fn chat<'a>(
        &'a self,
        messages: &'a [ChatMessage],
        tools: &'a [ToolSpec],
        deltas: UnboundedSender<String>,
    ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
        Box::pin(self.run(messages, tools, deltas, self.first_token_timeout, true))
    }

    fn chat_dialog<'a>(
        &'a self,
        messages: &'a [ChatMessage],
        tools: &'a [ToolSpec],
        deltas: UnboundedSender<String>,
        first_token_timeout: Duration,
    ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
        self.chat_dialog_gated(messages, tools, deltas, first_token_timeout, true)
    }

    fn chat_dialog_gated<'a>(
        &'a self,
        messages: &'a [ChatMessage],
        tools: &'a [ToolSpec],
        deltas: UnboundedSender<String>,
        first_token_timeout: Duration,
        allow_web_search: bool,
    ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
        let effective = match self.first_token_timeout {
            Some(configured) => configured.min(first_token_timeout),
            None => first_token_timeout,
        };
        Box::pin(self.run(messages, tools, deltas, Some(effective), allow_web_search))
    }

    fn model_name(&self) -> Option<String> {
        (!self.model.trim().is_empty()).then(|| self.model.clone())
    }

    fn uses_native_web_search(&self) -> bool {
        self.active_web_search().is_some()
    }
}

#[cfg(test)]
mod tests;
