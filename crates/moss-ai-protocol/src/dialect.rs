//! 双域共享的协议方言纯函数与防投毒能力缓存。
//!
//! 本模块统一提供关思考参数、`max_completion_tokens` 判定、400/422 拒参识别、`<think>` 剥离、
//! 隐藏思考检测、HTTP 200 内嵌错误识别、纯文本拒图识别与有界 `DialectCapabilityCache`。
//! 各业务调用方的重试次数预算（如画板硬 2 次、语音联网搜索最多 3 次）由调用方自行控制，本层绝不暗改。

use crate::registry::ProviderProtocolFamily;
use crate::url::is_alibaba_compat_host;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::sync::Mutex;
use url::Url;

const THINK_OPEN: &str = "<think>";
const THINK_CLOSE: &str = "</think>";
const DEFAULT_CACHE_CAPACITY: usize = 256;

/// 基于 API 密钥生成不可逆的稳定 64 位指纹，统一用作双域五维方言能力缓存及对话看图探针缓存的凭据隔离键。
/// 跨进程/跨供应商统一键空间（账本不同供应商各自 `key_revision` 均从 1 开始会撞号，改用实际密钥指纹则不会串用；
/// 同一把密钥重新保存缓存自然保留；匿名本机网关返回 0，哈希恰为 0 时映射为 1 防止与匿名混同）。
pub fn credential_fingerprint(api_key: &str) -> u64 {
    use sha2::{Digest as _, Sha256};
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let mut hasher = Sha256::new();
    hasher.update(b"moss-ai-dialect-key-v1:");
    hasher.update(trimmed.as_bytes());
    let digest = hasher.finalize();
    let raw = u64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ]);
    if raw == 0 { 1 } else { raw }
}

/// 跨平台关思考参数（纯查找，不读写任何全局缓存）。
pub fn thinking_off_params_pure(url: &str, model: &str) -> Option<Map<String, Value>> {
    let host = Url::parse(url.trim())
        .ok()?
        .host_str()?
        .to_ascii_lowercase();
    let lower = model.trim().to_ascii_lowercase();
    let base_model = lower.rsplit('/').next().unwrap_or(lower.as_str());
    let on = |suffix: &str| host == suffix || host.ends_with(&format!(".{suffix}"));
    let value = if is_alibaba_compat_host(&host) || on("siliconflow.cn") || on("siliconflow.com") {
        json!({"enable_thinking": false})
    } else if on("volces.com") || on("bigmodel.cn") || on("z.ai") {
        json!({"thinking": {"type": "disabled"}})
    } else if on("openrouter.ai") {
        json!({"reasoning": {"enabled": false}})
    } else if on("generativelanguage.googleapis.com") {
        if base_model.starts_with("gemini-2.5-flash") {
            json!({"reasoning_effort": "none"})
        } else if base_model.starts_with("gemini-3") || base_model.starts_with("gemini-4") {
            if base_model.contains("flash") {
                json!({"reasoning_effort": "minimal"})
            } else {
                json!({"reasoning_effort": "low"})
            }
        } else {
            return None;
        }
    } else if on("api.openai.com") && base_model.starts_with("gpt-5") {
        if base_model
            .strip_prefix("gpt-5.")
            .and_then(|rest| rest.chars().next())
            .is_some_and(|c| c.is_ascii_digit() && c != '0')
        {
            json!({"reasoning_effort": "none"})
        } else {
            json!({"reasoning_effort": "minimal"})
        }
    } else {
        return None;
    };
    value.as_object().cloned()
}

/// 判断是否应首包直发 `max_completion_tokens`（纯查找，不读写缓存）。
pub fn prefers_max_completion_tokens_pure(url: &str, model: &str) -> bool {
    let Some(host) = Url::parse(url.trim())
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
    else {
        return false;
    };
    if host != "api.openai.com" && !host.ends_with(".api.openai.com") {
        return false;
    }
    let lower = model.trim().to_ascii_lowercase();
    let base_model = lower.rsplit('/').next().unwrap_or(lower.as_str());
    base_model.starts_with("gpt-5")
        || base_model.starts_with("o1")
        || base_model.starts_with("o3")
        || base_model.starts_with("o4")
}

/// 识别上游 400/422 拒绝 `max_tokens` 并要求改用 `max_completion_tokens` 的响应体片段。
pub fn error_rejects_max_tokens(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("max_tokens")
        && (lower.contains("max_completion_tokens")
            || lower.contains("unsupported parameter")
            || lower.contains("not supported")
            || lower.contains("does not support")
            || lower.contains("unknown parameter")
            || lower.contains("unrecognized")
            || lower.contains("extra_forbidden")
            || body.contains("不支持"))
}

/// 识别上游 400/422 拒绝关思考参数的响应体片段。
pub fn error_rejects_thinking_param(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    let mentions_param = lower.contains("enable_thinking")
        || lower.contains("reasoning_effort")
        || lower.contains("thinking")
        || lower.contains("reasoning");
    let mentions_rejection = lower.contains("unsupported")
        || lower.contains("unknown")
        || lower.contains("unrecognized")
        || lower.contains("unexpected")
        || lower.contains("not supported")
        || lower.contains("does not support")
        || lower.contains("not allowed")
        || lower.contains("invalid")
        || lower.contains("extra_forbidden")
        || lower.contains("additional properties")
        || body.contains("不支持")
        || body.contains("未知参数")
        || body.contains("无效参数");
    mentions_param && mentions_rejection
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let n = needle.as_bytes();
    if n.is_empty() || haystack.len() < n.len() {
        return None;
    }
    haystack
        .as_bytes()
        .windows(n.len())
        .position(|w| w.eq_ignore_ascii_case(n))
}

/// 剥离 `<think>...</think>`（ASCII 大小写不敏感，含未闭合截断段）；返回 `(剥离后文本, 是否出现过 think 标签)`。
pub fn strip_think_tags(raw: &str) -> (String, bool) {
    if find_ascii_ci(raw, THINK_OPEN).is_none() {
        return (raw.to_owned(), false);
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    loop {
        match find_ascii_ci(rest, THINK_OPEN) {
            Some(start) => {
                out.push_str(&rest[..start]);
                let after_open = &rest[start + THINK_OPEN.len()..];
                match find_ascii_ci(after_open, THINK_CLOSE) {
                    Some(end) => {
                        rest = &after_open[end + THINK_CLOSE.len()..];
                    }
                    None => break,
                }
            }
            None => {
                out.push_str(rest);
                break;
            }
        }
    }
    (out.trim().to_owned(), true)
}

/// 检测响应是否包含隐藏思考字段或非零 `reasoning_tokens`。
pub fn choice_has_reasoning(choice: Option<&Value>, root: &Value) -> bool {
    if let Some(message) = choice.and_then(|c| c.get("message").or_else(|| c.get("delta"))) {
        for key in [
            "reasoning_content",
            "reasoning",
            "reasoning_details",
            "thinking",
        ] {
            match message.get(key) {
                Some(Value::String(text)) if !text.trim().is_empty() => return true,
                Some(Value::Array(items)) if !items.is_empty() => return true,
                _ => {}
            }
        }
        if let Some(Value::Array(parts)) = message.get("content") {
            for part in parts {
                let kind = part
                    .get("type")
                    .and_then(Value::as_str)
                    .map(|s| s.to_ascii_lowercase());
                if matches!(kind.as_deref(), Some("thinking" | "reasoning")) {
                    return true;
                }
            }
        }
    }
    for ptr in [
        "/usage/completion_tokens_details/reasoning_tokens",
        "/data/usage/completion_tokens_details/reasoning_tokens",
    ] {
        if root
            .pointer(ptr)
            .and_then(Value::as_u64)
            .is_some_and(|n| n > 0)
        {
            return true;
        }
    }
    false
}

/// 识别纯文本模型拒收图片/多模态输入的上游错误文本（排除单张图片 MIME/解码/尺寸类格式错误）。
pub fn looks_like_unsupported_image_error(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    let is_payload_or_format_error = lower.contains("mime")
        || lower.contains("base64")
        || lower.contains("corrupt")
        || lower.contains("decode")
        || lower.contains("too large")
        || lower.contains("file size")
        || lower.contains("image size")
        || lower.contains("image format")
        || lower.contains("unsupported format")
        || lower.contains("invalid image")
        || lower.contains("resolution")
        || lower.contains("dimensions")
        || lower.contains("aspect ratio");
    if is_payload_or_format_error {
        return false;
    }
    let mentions_image_field = lower.contains("image_url")
        && (lower.contains("unknown variant")
            || lower.contains("not supported")
            || lower.contains("does not support")
            || lower.contains("doesn't support")
            || lower.contains("only supports text")
            || lower.contains("not allowed")
            || lower.contains("unsupported content type")
            || lower.contains("unsupported type"));
    mentions_image_field
        || lower.contains("does not support image")
        || lower.contains("doesn't support image")
        || lower.contains("do not support image")
        || lower.contains("not support image")
        || lower.contains("images are not supported")
        || lower.contains("image input is not supported")
        || lower.contains("image_url is not supported")
        || lower.contains("not a multimodal")
        || lower.contains("not support multimodal")
        || lower.contains("does not support multimodal")
        || lower.contains("multimodal is not supported")
        || lower.contains("does not support vision")
        || lower.contains("doesn't support vision")
        || lower.contains("vision is not supported")
        || lower.contains("not a vision model")
        || lower.contains("text-only model")
        || body.contains("不支持图片")
        || body.contains("不支持图像")
        || body.contains("不支持视觉")
        || body.contains("不支持多模态")
}

/// HTTP 200 响应内嵌错误判定结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbeddedErrorDecision {
    /// 未检测到内嵌错误。
    Ok,
    /// 缺少有效业务载荷且命中错误字段（伪 200 错误）。
    EmbeddedError,
    /// 同时包含非空 `error` 与看似正常的业务载荷（脏响应：禁止写入能力缓存）。
    AmbiguousErrorWithPayload,
}

fn has_non_empty_openai_error(err: &Value) -> bool {
    match err {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.trim().is_empty(),
        Value::Number(n) => {
            n.as_i64() != Some(0) && n.as_u64() != Some(0) && n.as_f64() != Some(0.0)
        }
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
        Value::Bool(true) => true,
    }
}

fn is_non_ok_code(code: &Value) -> bool {
    match code {
        Value::String(s) => {
            let trimmed = s.trim();
            !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case("0")
                && !trimmed.eq_ignore_ascii_case("200")
                && !trimmed.eq_ignore_ascii_case("ok")
                && !trimmed.eq_ignore_ascii_case("success")
        }
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i != 0 && i != 200
            } else if let Some(u) = n.as_u64() {
                u != 0 && u != 200
            } else if let Some(f) = n.as_f64() {
                f != 0.0 && f != 200.0
            } else {
                false
            }
        }
        _ => false,
    }
}

/// 统一识别 HTTP 200 响应里的三类伪 200 错误与“同时混有 `error` 与 `choices`”脏响应。
pub fn classify_embedded_upstream_error(value: &Value) -> EmbeddedErrorDecision {
    let has_primary_payload = value.pointer("/choices/0").is_some()
        || value.pointer("/data/choices/0").is_some()
        || value.pointer("/data/0").is_some()
        || value.pointer("/candidates/0").is_some()
        || value.pointer("/output/choices/0").is_some();
    let has_non_empty_output = value
        .get("output")
        .is_some_and(|v| !v.is_null() && v.as_object().is_none_or(|m| !m.is_empty()));

    let has_error_field = value
        .get("error")
        .or_else(|| value.pointer("/data/error"))
        .is_some_and(has_non_empty_openai_error);
    if has_error_field {
        return if has_primary_payload {
            EmbeddedErrorDecision::AmbiguousErrorWithPayload
        } else {
            EmbeddedErrorDecision::EmbeddedError
        };
    }

    if !has_non_empty_output
        && !has_primary_payload
        && value.get("code").is_some_and(is_non_ok_code)
        && value
            .get("message")
            .and_then(Value::as_str)
            .is_some_and(|m| !m.trim().is_empty())
    {
        return EmbeddedErrorDecision::EmbeddedError;
    }

    if !has_non_empty_output
        && !has_primary_payload
        && value.get("success") == Some(&Value::Bool(false))
    {
        return EmbeddedErrorDecision::EmbeddedError;
    }

    EmbeddedErrorDecision::Ok
}

pub fn has_embedded_upstream_error(value: &Value) -> bool {
    matches!(
        classify_embedded_upstream_error(value),
        EmbeddedErrorDecision::EmbeddedError
    )
}

/// 区分共享能力缓存的调用模式，防止不同模式（流式语音、同步画板、看图、向导探测）互相污染。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CacheRequestMode {
    #[serde(rename = "chat")]
    Chat,
    #[serde(rename = "stream_chat")]
    StreamChat,
    #[serde(rename = "vision")]
    Vision,
    #[serde(rename = "probe")]
    Probe,
    #[serde(rename = "draw_text")]
    DrawText,
}

/// 共享方言能力缓存的五维隔离键（docs/developer/safety/ai-providers.md §4.11）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DialectCacheKey {
    pub protocol: ProviderProtocolFamily,
    pub canonical_effective_url: String,
    pub model: String,
    pub request_mode: CacheRequestMode,
    pub credential_revision: u64,
}

impl DialectCacheKey {
    pub fn new(
        protocol: ProviderProtocolFamily,
        effective_url: &str,
        model: &str,
        request_mode: CacheRequestMode,
        credential_revision: u64,
    ) -> Self {
        Self {
            protocol,
            canonical_effective_url: effective_url.trim().trim_end_matches('/').to_owned(),
            model: model.trim().to_owned(),
            request_mode,
            credential_revision,
        }
    }
}

/// 决定一次重试响应是否允许写入 `DialectCapabilityCache` 的明确信号（四类边缘响应硬规则）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheResponseSignal {
    /// 拿到合法非空正文且无内嵌错误：允许写缓存。
    ValidTextContent,
    /// 合法纯工具调用（空文本 + 非空有效 `tool_calls`）：允许写缓存。
    ValidPureToolCalls,
    /// 纯空正文且无工具调用：禁止写缓存。
    EmptyWithoutToolCalls,
    /// HTTP 200 同时混有 `error` 与 `choices`：禁止写缓存。
    MixedErrorAndChoices,
    /// SSE 半途失败或未正常结束：禁止写缓存。
    SseMidStreamFailure,
    /// 上游返回错误：禁止写缓存。
    UpstreamError,
}

impl CacheResponseSignal {
    pub const fn allows_cache_write(self) -> bool {
        matches!(self, Self::ValidTextContent | Self::ValidPureToolCalls)
    }
}

/// 有界线程安全方言能力缓存（默认容量 256，防止异常或脏响应投毒）。
#[derive(Debug)]
pub struct DialectCapabilityCache {
    capacity: usize,
    thinking_unsupported: Mutex<HashSet<DialectCacheKey>>,
    max_completion_required: Mutex<HashSet<DialectCacheKey>>,
}

impl Default for DialectCapabilityCache {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_CACHE_CAPACITY)
    }
}

impl DialectCapabilityCache {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            thinking_unsupported: Mutex::new(HashSet::new()),
            max_completion_required: Mutex::new(HashSet::new()),
        }
    }

    fn insert_bounded(
        cache: &Mutex<HashSet<DialectCacheKey>>,
        capacity: usize,
        key: DialectCacheKey,
    ) {
        if let Ok(mut set) = cache.lock() {
            if set.len() >= capacity && !set.contains(&key) {
                set.clear();
            }
            set.insert(key);
        }
    }

    pub fn is_thinking_unsupported(&self, key: &DialectCacheKey) -> bool {
        self.thinking_unsupported
            .lock()
            .is_ok_and(|set| set.contains(key))
    }

    /// 结合缓存查询关思考参数：若当前五维键已确认不支持关思考则返回 `None`。
    pub fn thinking_off_params(
        &self,
        key: &DialectCacheKey,
        url: &str,
        model: &str,
    ) -> Option<Map<String, Value>> {
        if self.is_thinking_unsupported(key) {
            return None;
        }
        thinking_off_params_pure(url, model)
    }

    /// 结合缓存判断是否应直发 `max_completion_tokens`。
    pub fn prefers_max_completion_tokens(
        &self,
        key: &DialectCacheKey,
        url: &str,
        model: &str,
    ) -> bool {
        if self
            .max_completion_required
            .lock()
            .is_ok_and(|set| set.contains(key))
        {
            return true;
        }
        prefers_max_completion_tokens_pure(url, model)
    }

    /// 仅当 `signal.allows_cache_write()` 为真时才记录“不支持关思考”，返回是否实际写入。
    pub fn record_thinking_unsupported(
        &self,
        key: DialectCacheKey,
        signal: CacheResponseSignal,
    ) -> bool {
        if !signal.allows_cache_write() {
            return false;
        }
        Self::insert_bounded(&self.thinking_unsupported, self.capacity, key);
        true
    }

    /// 仅当 `signal.allows_cache_write()` 为真时才记录“需要 `max_completion_tokens`”，返回是否实际写入。
    pub fn record_max_completion_required(
        &self,
        key: DialectCacheKey,
        signal: CacheResponseSignal,
    ) -> bool {
        if !signal.allows_cache_write() {
            return false;
        }
        Self::insert_bounded(&self.max_completion_required, self.capacity, key);
        true
    }

    pub fn thinking_unsupported_len(&self) -> usize {
        self.thinking_unsupported
            .lock()
            .map(|set| set.len())
            .unwrap_or(0)
    }

    pub fn max_completion_required_len(&self) -> usize {
        self.max_completion_required
            .lock()
            .map(|set| set.len())
            .unwrap_or(0)
    }
}
