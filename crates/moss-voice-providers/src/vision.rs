//! NV12: isolated vision model. Images never enter the text-only LLM/history API.
use crate::BoxFuture;
use crate::openai::{SseDecoder, supports_stream_usage};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use moss_ai_protocol::dialect::{
    EmbeddedErrorDecision, choice_has_reasoning, classify_embedded_upstream_error,
};
use reqwest::header::CONTENT_TYPE;
use reqwest::{Client, Url};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub const MAX_RESULT_CHARS: usize = 2000;
pub const MAX_REPLY_BYTES: usize = 1024 * 1024;
/// 固定看图回答要求：独立放在 `system` 消息，既保持用户原始 `question` 纯净不污染日志，又便于上游前缀缓存命中。
pub const VISION_SYSTEM_PROMPT: &str = "用简体中文直接回答用户的问题，不要寒暄或复述问题。看到文字、数字、标签或参数就按原样照抄；涉及物体时简述材质、颜色、数量以及明显特征（如焦痕、裂纹、节疤、位置）；看不清或不确定就直说，不要猜测或编造。回答简短口语化，不超过 150 字。";
/// 视觉客户端单次 `explain()` 共享总截止预算（留出服务端 30s `MODEL_TIMEOUT` 内上传与回包余量）。
const VISION_TOTAL_TIMEOUT: Duration = Duration::from_secs(26);
const VISION_DEFAULT_TOKENS: u32 = 512;
const VISION_LENGTH_RETRY_TOKENS: u32 = 2048;
/// 仅在剩余预算充足时才允许因思考耗尽 512 token 而放宽至 2048 重试一次。
const VISION_LENGTH_RETRY_MIN_REMAINING: Duration = Duration::from_secs(6);

/// 视觉模型返回 HTTP 2xx 但无法提取正文时的结构化脱敏原因（不含上游原文，防止日志泄漏密钥或地址）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MalformedKind {
    Oversize,
    InvalidJson,
    MissingContent,
    NonStringContent,
    EmptyContent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisionFinishReason {
    Unknown,
    Stop,
    Length,
    ContentFilter,
    ToolCalls,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisionContentType {
    Unknown,
    Json,
    Html,
    EventStream,
    Text,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MalformedDetail {
    pub kind: MalformedKind,
    pub finish_reason: VisionFinishReason,
    pub has_reasoning: bool,
    pub content_type: VisionContentType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisionFailure {
    Configuration,
    Auth,
    Timeout,
    /// 建连阶段失败（含建连超时）。不得当成「请求已发出后的读超时」。
    Connect,
    /// 模型返回 400/422（或 HTTP 200 内嵌明确拒图错误）拒绝图片/多模态输入（例如纯文本大模型不支持 `image_url`）
    UnsupportedImage,
    Upstream,
    Malformed(MalformedDetail),
}
impl VisionFailure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Configuration => "vision_not_configured",
            Self::Auth => "vision_model_auth_failed",
            Self::Timeout => "vision_model_timeout",
            Self::Connect => "vision_model_connect_failed",
            Self::UnsupportedImage => "vision_model_unsupported_image",
            Self::Upstream => "vision_model_error",
            Self::Malformed(_) => "vision_model_invalid_response",
        }
    }
}

/// 仅凭上游 HTTP 400/422 响应体识别纯文本模型拒收图片（统一复用 Rank 0 `moss-ai-protocol::dialect`）。
pub fn looks_like_unsupported_image_error(body: &str) -> bool {
    moss_ai_protocol::dialect::looks_like_unsupported_image_error(body)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VisionUsage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisionReply {
    pub text: String,
    pub usage: Option<VisionUsage>,
    /// 混合 error 与正文的回包只用于本次回答，不能作为模型能力或留图依据。
    pub trusted_for_capability_probe: bool,
}

pub trait VisionProvider: Send + Sync {
    fn explain<'a>(
        &'a self,
        question: &'a str,
        mime: &'a str,
        image: &'a [u8],
    ) -> BoxFuture<'a, Result<String, VisionFailure>>;

    /// 执行看图并返回回答正文与可选上游 `usage` 用量；默认委托 [`Self::explain`] 且 `usage` 置 `None`。
    /// 若触发思考耗尽 512→2048 重试，返回最终成功请求的 `usage`。
    fn explain_with_meta<'a>(
        &'a self,
        question: &'a str,
        mime: &'a str,
        image: &'a [u8],
    ) -> BoxFuture<'a, Result<VisionReply, VisionFailure>> {
        Box::pin(async move {
            let text = self.explain(question, mime, image).await?;
            Ok(VisionReply {
                text,
                usage: None,
                trusted_for_capability_probe: true,
            })
        })
    }
}
#[derive(Clone)]
pub struct OpenAiVision {
    client: Client,
    base_url: String,
    url: Url,
    model: String,
    key: String,
    credential_revision: u64,
    allow_length_retry: bool,
    /// 为 true 时禁用一切自动重发（含 400/422 切流/去思考/换 token 字段重试），保证最多发出 1 次上游请求（AI 调试测试专用，默认 false 不影响日常看图）。
    disable_any_retry: bool,
    stream_by_default: bool,
    text_only_when_streaming: bool,
    /// 槽位真测的总预算。日常看图为 `None`，仍走 26 秒。
    probe_budget: Option<Duration>,
}
pub fn endpoint(base: &str) -> Result<Url, VisionFailure> {
    let raw = base.trim();
    let parsed_raw = Url::parse(raw).map_err(|_| VisionFailure::Configuration)?;
    if !parsed_raw.username().is_empty()
        || parsed_raw.password().is_some()
        || parsed_raw.fragment().is_some()
        || parsed_raw.query().is_some()
    {
        return Err(VisionFailure::Configuration);
    }
    let normalized = crate::openai::llm_base_url(raw);
    let mut url = Url::parse(&normalized).map_err(|_| VisionFailure::Configuration)?;
    match url.scheme() {
        "https" => {}
        "http" => {
            let host = url.host_str().ok_or(VisionFailure::Configuration)?;
            let private = moss_ai_protocol::ssrf::is_loopback_host(host)
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|addr| match addr {
                        std::net::IpAddr::V4(v4) => v4.is_private() || v4.is_loopback(),
                        std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local(),
                    });
            if !private {
                return Err(VisionFailure::Configuration);
            }
        }
        _ => return Err(VisionFailure::Configuration),
    }
    let path = url.path().trim_end_matches('/');
    let path = if path.ends_with("/chat/completions") {
        path.to_string()
    } else {
        format!("{path}/chat/completions")
    };
    url.set_path(&path);
    Ok(url)
}
/// 把图片字节编码成 OpenAI 兼容的 `data:` URL（多模态消息与视觉请求共用）。
pub fn data_url(mime: &str, image: &[u8]) -> String {
    format!("data:{mime};base64,{}", STANDARD.encode(image))
}

fn classify_content_type(header: Option<&reqwest::header::HeaderValue>) -> VisionContentType {
    let Some(raw) = header.and_then(|h| h.to_str().ok()) else {
        return VisionContentType::Unknown;
    };
    let mime = raw
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match mime.as_str() {
        "" => VisionContentType::Unknown,
        "application/json" | "text/json" => VisionContentType::Json,
        "text/html" | "application/xhtml+xml" => VisionContentType::Html,
        "text/event-stream" => VisionContentType::EventStream,
        "text/plain" => VisionContentType::Text,
        other if other.ends_with("+json") => VisionContentType::Json,
        _ => VisionContentType::Other,
    }
}

fn classify_finish_reason(raw: Option<&str>) -> VisionFinishReason {
    let Some(reason) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return VisionFinishReason::Unknown;
    };
    match reason.to_ascii_lowercase().as_str() {
        "stop" | "end_turn" => VisionFinishReason::Stop,
        "length" | "max_tokens" => VisionFinishReason::Length,
        "content_filter" | "safety" => VisionFinishReason::ContentFilter,
        "tool_calls" | "function_call" => VisionFinishReason::ToolCalls,
        _ => VisionFinishReason::Other,
    }
}

fn extract_embedded_error_text(value: &Value) -> Option<String> {
    let err = value
        .get("error")
        .or_else(|| value.pointer("/data/error"))
        .filter(|v| !v.is_null() && v.as_bool() != Some(false))?;
    match err {
        Value::String(s) => {
            if s.trim().is_empty() {
                None
            } else {
                Some(s.chars().take(1024).collect())
            }
        }
        Value::Number(n) => {
            if n.as_i64() == Some(0) || n.as_u64() == Some(0) || n.as_f64() == Some(0.0) {
                None
            } else {
                Some(n.to_string())
            }
        }
        Value::Array(items) if items.is_empty() => None,
        Value::Object(map) => {
            if let Some(msg) = map.get("message").and_then(Value::as_str)
                && !msg.trim().is_empty()
            {
                return Some(msg.chars().take(1024).collect());
            }
            if !map.is_empty() {
                return Some(err.to_string().chars().take(1024).collect());
            }
            None
        }
        other => Some(other.to_string().chars().take(1024).collect()),
    }
}

struct VisionResponse {
    content_type: VisionContentType,
    raw: String,
    usage: Option<VisionUsage>,
    finish_reason: VisionFinishReason,
    has_reasoning: bool,
    trusted: bool,
    empty_kind: MalformedKind,
}

impl VisionResponse {
    fn new(content_type: VisionContentType) -> Self {
        Self {
            content_type,
            raw: String::new(),
            usage: None,
            finish_reason: VisionFinishReason::Unknown,
            has_reasoning: false,
            trusted: true,
            empty_kind: MalformedKind::MissingContent,
        }
    }

    fn malformed(&self, kind: MalformedKind) -> VisionFailure {
        VisionFailure::Malformed(MalformedDetail {
            kind,
            finish_reason: self.finish_reason,
            has_reasoning: self.has_reasoning,
            content_type: self.content_type,
        })
    }

    fn append_content(&mut self, content: &Value) {
        match content {
            Value::String(text) => {
                self.empty_kind = MalformedKind::EmptyContent;
                self.raw.push_str(text);
            }
            Value::Array(items) => {
                self.empty_kind = if items.is_empty() {
                    MalformedKind::EmptyContent
                } else {
                    MalformedKind::NonStringContent
                };
                for item in items {
                    let kind = item
                        .get("type")
                        .and_then(Value::as_str)
                        .map(str::to_ascii_lowercase);
                    let text = match kind.as_deref() {
                        Some("thinking" | "reasoning" | "reasoning_content") => {
                            self.has_reasoning = true;
                            self.empty_kind = MalformedKind::EmptyContent;
                            continue;
                        }
                        None | Some("text" | "output_text") => {
                            item.as_str().or_else(|| item.get("text")?.as_str())
                        }
                        _ => None,
                    };
                    if let Some(text) = text {
                        self.empty_kind = MalformedKind::EmptyContent;
                        if self.content_type != VisionContentType::EventStream
                            && !self.raw.is_empty()
                            && !text.is_empty()
                        {
                            self.raw.push('\n');
                        }
                        self.raw.push_str(text);
                    }
                }
            }
            Value::Null => self.empty_kind = MalformedKind::EmptyContent,
            _ => self.empty_kind = MalformedKind::NonStringContent,
        }
    }

    fn parse_frame(&mut self, bytes: &[u8]) -> Result<(), VisionFailure> {
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|_| self.malformed(MalformedKind::InvalidJson))?;
        match classify_embedded_upstream_error(&value) {
            EmbeddedErrorDecision::EmbeddedError => {
                let err_text = extract_embedded_error_text(&value)
                    .or_else(|| {
                        value
                            .get("message")
                            .and_then(Value::as_str)
                            .map(|s| s.chars().take(1024).collect())
                    })
                    .unwrap_or_default();
                return Err(
                    if self.raw.is_empty() && looks_like_unsupported_image_error(&err_text) {
                        VisionFailure::UnsupportedImage
                    } else {
                        VisionFailure::Upstream
                    },
                );
            }
            EmbeddedErrorDecision::AmbiguousErrorWithPayload => {
                if !self.raw.is_empty() {
                    return Err(VisionFailure::Upstream);
                }
                self.trusted = false;
            }
            EmbeddedErrorDecision::Ok => {}
        }
        self.usage = extract_vision_usage(&value).or(self.usage);
        let choice = value
            .pointer("/choices/0")
            .or_else(|| value.pointer("/data/choices/0"));
        self.has_reasoning |= choice_has_reasoning(choice, &value);
        let Some(choice) = choice else {
            // 流的 usage 尾帧没有 choice，不能覆盖上一帧的 finish_reason。
            return Ok(());
        };
        if extract_embedded_error_text(choice).is_some() {
            return Err(VisionFailure::Upstream);
        }
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            if reason.eq_ignore_ascii_case("error") {
                return Err(VisionFailure::Upstream);
            }
            self.finish_reason = classify_finish_reason(Some(reason));
        }
        let message = if self.content_type == VisionContentType::EventStream {
            choice.get("delta").or_else(|| choice.get("message"))
        } else {
            choice.get("message")
        };
        if let Some(message) = message {
            if extract_embedded_error_text(message).is_some() {
                return Err(VisionFailure::Upstream);
            }
            if let Some(content) = message.get("content") {
                self.append_content(content);
            } else if self.has_reasoning || self.finish_reason == VisionFinishReason::Length {
                self.empty_kind = MalformedKind::EmptyContent;
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Result<VisionReply, VisionFailure> {
        // 先拼完整个回答再处理标签，避免分帧的 <think> 泄露正文或吞掉可见字数预算。
        self.has_reasoning |= crate::text::contains_think_open(&self.raw);
        let clean = crate::text::strip_think(&self.raw);
        let text = clean.trim();
        if text.is_empty() {
            if !self.trusted {
                return Err(VisionFailure::Upstream);
            }
            return Err(self.malformed(self.empty_kind));
        }
        Ok(VisionReply {
            text: text.chars().take(MAX_RESULT_CHARS).collect(),
            usage: self.usage,
            trusted_for_capability_probe: self.trusted,
        })
    }
}

fn requires_streaming(error: &str) -> bool {
    let value = serde_json::from_str::<Value>(error).ok();
    let message = value.as_ref().and_then(|v| {
        v.pointer("/error/message")
            .or_else(|| v.get("message"))
            .or_else(|| v.get("detail"))
            .or_else(|| v.get("error"))
            .unwrap_or(v)
            .as_str()
    });
    // 回显被拒绝的 stream=true 参数不构成上传同一张照片的许可。
    let normalized = message
        .unwrap_or(error)
        .trim()
        .to_ascii_lowercase()
        .replace(['\'', '"', '`'], "")
        .replace("stream = true", "stream=true");
    normalized.trim_end_matches(['.', '。']) == "stream=true"
        || [
            "only support stream",
            "only supports stream",
            "stream must be true",
            "set stream=true",
            "use stream=true",
            "requires stream=true",
            "stream=true is required",
            "stream must be set to true",
            "仅支持流式",
            "只支持流式",
        ]
        .iter()
        .any(|phrase| normalized.contains(phrase))
}

async fn read_bounded_error_text(
    mut response: reqwest::Response,
    deadline: Instant,
) -> Result<String, VisionFailure> {
    let mut err_bytes = Vec::new();
    while err_bytes.len() < 8192 {
        let Some(chunk) = read_vision_chunk(&mut response, deadline).await? else {
            break;
        };
        let chunk = chunk.as_ref();
        let space = 8192 - err_bytes.len();
        err_bytes.extend_from_slice(&chunk[..chunk.len().min(space)]);
    }
    Ok(String::from_utf8_lossy(&err_bytes).into_owned())
}

async fn read_vision_chunk(
    response: &mut reqwest::Response,
    deadline: Instant,
) -> Result<Option<impl AsRef<[u8]>>, VisionFailure> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or(VisionFailure::Timeout)?;
    tokio::time::timeout(remaining, response.chunk())
        .await
        .map_err(|_| VisionFailure::Timeout)?
        .map_err(vision_send_failure)
}

/// 建连失败（含 `is_connect() && is_timeout()`）优先于读超时，避免把「连不上」说成请求超时。
fn vision_send_failure(error: reqwest::Error) -> VisionFailure {
    if error.is_connect() {
        VisionFailure::Connect
    } else if error.is_timeout() {
        VisionFailure::Timeout
    } else {
        VisionFailure::Upstream
    }
}

impl OpenAiVision {
    pub fn new(base: &str, model: &str, key: &str) -> Result<Self, VisionFailure> {
        if key.trim().is_empty() {
            return Err(VisionFailure::Configuration);
        }
        Self::new_optional_loopback_key(base, model, Some(key))
    }

    /// 供本机聚合网关（如免密 Ollama）按需不带 `Authorization` 头调用；
    /// 非回环目标或超长参数一律拒绝，保持默认 fail-closed。
    pub fn new_optional_loopback_key(
        base: &str,
        model: &str,
        key: Option<&str>,
    ) -> Result<Self, VisionFailure> {
        let key_trimmed = key.map(str::trim).unwrap_or("");
        if model.trim().is_empty() || model.len() > 200 || key_trimmed.len() > 8192 {
            return Err(VisionFailure::Configuration);
        }
        let url = endpoint(base)?;
        let is_loopback = url
            .host_str()
            .is_some_and(moss_ai_protocol::ssrf::is_loopback_host);
        if key_trimmed.is_empty() && !is_loopback {
            return Err(VisionFailure::Configuration);
        }
        let client = moss_ai_protocol::http_client::async_client_builder(
            moss_ai_protocol::http_client::HttpClientOptions {
                connect_timeout: Duration::from_secs(3),
                no_proxy: is_loopback,
                disable_retries: true,
            },
        )
        .timeout(VISION_TOTAL_TIMEOUT)
        .build()
        .map_err(|_| VisionFailure::Configuration)?;
        let credential_revision = crate::openai::credential_fingerprint(key_trimmed);
        let lower = model.trim().to_ascii_lowercase();
        let model_name = lower.rsplit('/').next().unwrap_or_default();
        let stream_by_default = ["qwen3.5-omni", "qwen3-omni", "qwen2.5-omni", "qwen-omni"]
            .iter()
            .any(|prefix| model_name.starts_with(prefix));
        Ok(Self {
            client,
            base_url: crate::openai::llm_base_url(base),
            url,
            model: model.into(),
            key: key_trimmed.into(),
            credential_revision,
            allow_length_retry: true,
            disable_any_retry: false,
            stream_by_default,
            text_only_when_streaming: stream_by_default || model_name.starts_with("qwen3.8-omni"),
            probe_budget: None,
        })
    }

    /// 槽位真测：建连与总超时按调用方预算，关闭 512→2048 放宽。
    /// 保留构造时的流式与模态设置（Omni 首发即流式）。
    pub fn for_slot_probe(
        base: &str,
        model: &str,
        key: Option<&str>,
        timeout: Duration,
        connect_timeout: Duration,
    ) -> Result<Self, VisionFailure> {
        let mut vision = Self::new_optional_loopback_key(base, model, key)?;
        let is_loopback = vision
            .url
            .host_str()
            .is_some_and(moss_ai_protocol::ssrf::is_loopback_host);
        let client = moss_ai_protocol::http_client::async_client_builder(
            moss_ai_protocol::http_client::HttpClientOptions {
                connect_timeout,
                no_proxy: is_loopback,
                disable_retries: true,
            },
        )
        .timeout(timeout)
        .build()
        .map_err(|_| VisionFailure::Configuration)?;
        vision.client = client;
        vision.allow_length_retry = false;
        vision.probe_budget = Some(timeout);
        Ok(vision)
    }

    /// 供短预算后台探针（如 6 秒多模态探针）禁用思考截断后的 2048 放宽重试。
    pub fn without_length_retry(mut self) -> Self {
        self.allow_length_retry = false;
        self
    }

    /// 供本机 AI 调试入口使用：关闭一切自动重发（含 400/422 改参重试与思考截断重试），确保最多发出 1 次上游请求不超过预扣配额；默认不生效，不影响日常看图。
    pub fn without_any_retry(mut self) -> Self {
        self.allow_length_retry = false;
        self.disable_any_retry = true;
        self
    }

    fn body_with_options(
        &self,
        question: &str,
        mime: &str,
        image: &[u8],
        extra: Option<&serde_json::Map<String, Value>>,
        use_max_completion_tokens: bool,
        max_tokens: u32,
        stream: bool,
    ) -> Value {
        let data = data_url(mime, image);
        let mut body = json!({
            "model": self.model,
            "stream": stream,
            "messages": [
                { "role": "system", "content": VISION_SYSTEM_PROMPT },
                {
                    "role": "user",
                    "content": [
                        { "type": "image_url", "image_url": { "url": data } },
                        { "type": "text", "text": question }
                    ]
                }
            ]
        });
        if let Some(obj) = body.as_object_mut() {
            if stream {
                if self.text_only_when_streaming {
                    obj.insert("modalities".into(), json!(["text"]));
                }
                if supports_stream_usage(&self.base_url) {
                    obj.insert("stream_options".into(), json!({"include_usage": true}));
                }
            }
            let token_field = if use_max_completion_tokens {
                "max_completion_tokens"
            } else {
                "max_tokens"
            };
            obj.insert(token_field.into(), json!(max_tokens));
            if let Some(map) = extra {
                for (k, v) in map {
                    obj.insert(k.clone(), v.clone());
                }
            }
        }
        body
    }
    #[cfg(test)]
    fn body(&self, question: &str, mime: &str, image: &[u8]) -> Value {
        self.body_with_options(
            question,
            mime,
            image,
            None,
            false,
            VISION_DEFAULT_TOKENS,
            self.stream_by_default,
        )
    }
    async fn send_once(
        &self,
        question: &str,
        mime: &str,
        image: &[u8],
        extra: Option<&serde_json::Map<String, Value>>,
        use_max_completion_tokens: bool,
        max_tokens: u32,
        stream: bool,
        deadline: Instant,
    ) -> Result<reqwest::Response, VisionFailure> {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(VisionFailure::Timeout);
        };
        let mut request = self.client.post(self.url.clone()).timeout(remaining);
        if !self.key.is_empty() {
            request = request.bearer_auth(&self.key);
        }
        if self.url.host_str().is_some_and(|h| {
            let lower = h.to_ascii_lowercase();
            lower == "cline.bot" || lower.ends_with(".cline.bot")
        }) {
            request = request
                .header("X-Response-Format", "openai")
                .header("HTTP-Referer", "https://cline.bot")
                .header("X-Title", "Cline")
                .header("X-IS-MULTIROOT", "false")
                .header("X-CLIENT-TYPE", "cline-desktop");
        }
        request
            .json(&self.body_with_options(
                question,
                mime,
                image,
                extra,
                use_max_completion_tokens,
                max_tokens,
                stream,
            ))
            .send()
            .await
            .map_err(vision_send_failure)
    }

    async fn parse_success_response(
        &self,
        mut response: reqwest::Response,
        deadline: Instant,
    ) -> Result<VisionReply, VisionFailure> {
        let content_type = classify_content_type(response.headers().get(CONTENT_TYPE));
        let mut answer = VisionResponse::new(content_type);
        if response
            .content_length()
            .is_some_and(|v| v > MAX_REPLY_BYTES as u64)
        {
            return Err(answer.malformed(MalformedKind::Oversize));
        }
        let mut bytes = Vec::new();
        let mut decoder = SseDecoder::default();
        let mut total = 0;
        loop {
            let Some(chunk) = read_vision_chunk(&mut response, deadline).await? else {
                break;
            };
            let chunk = chunk.as_ref();
            total += chunk.len();
            if total > MAX_REPLY_BYTES {
                return Err(answer.malformed(MalformedKind::Oversize));
            }
            if content_type == VisionContentType::EventStream {
                for event in decoder.push(chunk) {
                    if event.trim() == "[DONE]" {
                        return answer.finish();
                    }
                    answer.parse_frame(event.as_bytes())?;
                }
            } else {
                bytes.extend_from_slice(chunk);
            }
        }
        if content_type == VisionContentType::EventStream {
            if let Some(event) = decoder.finish() {
                if event.trim() == "[DONE]" {
                    return answer.finish();
                }
                answer.parse_frame(event.as_bytes())?;
            }
            if answer.finish_reason == VisionFinishReason::Unknown {
                return Err(VisionFailure::Upstream);
            }
        } else {
            answer.parse_frame(&bytes)?;
        }
        answer.finish()
    }

    /// 槽位真测。超时、断连、429 和 5xx 不重发，也不把 512 放宽到 2048。
    /// 首发沿用构造时的流式与模态，token 字段走 `prefers_max_completion_tokens_for`，并带上日常关思考参数。
    /// 只有 400/422 明确要求流式、拒绝关思考参数或拒绝 `max_tokens` 时，才改参重发 1 次。
    pub async fn probe_once(
        &self,
        question: &str,
        mime: &str,
        image: &[u8],
    ) -> Result<VisionSlotProbe, VisionProbeFailure> {
        let budget = self.probe_budget.unwrap_or(VISION_TOTAL_TIMEOUT);
        let deadline = Instant::now() + budget;
        let cache_mode = moss_ai_protocol::dialect::CacheRequestMode::Vision;
        let mut extra = crate::openai::fast_reply_params_for(
            &self.base_url,
            &self.model,
            cache_mode,
            self.credential_revision,
        );
        let mut use_max_completion = crate::openai::prefers_max_completion_tokens_for(
            &self.base_url,
            &self.model,
            cache_mode,
            self.credential_revision,
        );
        let mut stream = self.stream_by_default;
        let mut mark_thinking_on_valid = false;
        let mut mark_max_completion_on_valid = false;
        for attempt in 0..2 {
            let response = self
                .send_once(
                    question,
                    mime,
                    image,
                    extra.as_ref(),
                    use_max_completion,
                    VISION_DEFAULT_TOKENS,
                    stream,
                    deadline,
                )
                .await
                .map_err(|failure| VisionProbeFailure {
                    http_status: None,
                    failure,
                })?;
            let status = response.status().as_u16();
            if !(200..300).contains(&status) {
                if matches!(status, 400 | 422) {
                    let err_text = match read_bounded_error_text(response, deadline).await {
                        Ok(text) => text,
                        Err(failure) => {
                            return Err(VisionProbeFailure {
                                http_status: Some(status),
                                failure,
                            });
                        }
                    };
                    if looks_like_unsupported_image_error(&err_text) {
                        return Err(VisionProbeFailure {
                            http_status: Some(status),
                            failure: VisionFailure::UnsupportedImage,
                        });
                    }
                    let switch_stream = !stream && requires_streaming(&err_text);
                    let drop_thinking =
                        extra.is_some() && crate::openai::error_rejects_thinking_param(&err_text);
                    let switch_max =
                        !use_max_completion && crate::openai::error_rejects_max_tokens(&err_text);
                    if attempt == 0 && (switch_stream || drop_thinking || switch_max) {
                        stream |= switch_stream;
                        if drop_thinking {
                            extra = None;
                            mark_thinking_on_valid = true;
                        }
                        if switch_max {
                            use_max_completion = true;
                            mark_max_completion_on_valid = true;
                        }
                        continue;
                    }
                }
                return Err(VisionProbeFailure {
                    http_status: Some(status),
                    failure: match status {
                        401 | 403 => VisionFailure::Auth,
                        _ => VisionFailure::Upstream,
                    },
                });
            }
            if classify_content_type(response.headers().get(CONTENT_TYPE))
                == VisionContentType::Html
            {
                return Err(VisionProbeFailure {
                    http_status: Some(status),
                    failure: VisionFailure::Malformed(MalformedDetail {
                        kind: MalformedKind::InvalidJson,
                        finish_reason: VisionFinishReason::Unknown,
                        has_reasoning: false,
                        content_type: VisionContentType::Html,
                    }),
                });
            }
            let outcome = self.parse_success_response(response, deadline).await;
            let remember = |trusted: bool| {
                if !trusted {
                    return;
                }
                if mark_thinking_on_valid {
                    crate::openai::mark_thinking_off_unsupported_for(
                        &self.base_url,
                        &self.model,
                        cache_mode,
                        self.credential_revision,
                    );
                }
                if mark_max_completion_on_valid {
                    crate::openai::mark_max_completion_tokens_required_for(
                        &self.base_url,
                        &self.model,
                        cache_mode,
                        self.credential_revision,
                    );
                }
            };
            return match outcome {
                Ok(reply) if !reply.text.trim().is_empty() => {
                    remember(reply.trusted_for_capability_probe);
                    Ok(VisionSlotProbe {
                        text: reply.text,
                        reasoning_only: false,
                        http_status: status,
                    })
                }
                Ok(_) => Err(VisionProbeFailure {
                    http_status: Some(status),
                    failure: VisionFailure::Malformed(MalformedDetail {
                        kind: MalformedKind::EmptyContent,
                        finish_reason: VisionFinishReason::Unknown,
                        has_reasoning: false,
                        content_type: VisionContentType::Json,
                    }),
                }),
                Err(VisionFailure::Malformed(detail))
                    if detail.kind == MalformedKind::EmptyContent && detail.has_reasoning =>
                {
                    remember(true);
                    Ok(VisionSlotProbe {
                        text: String::new(),
                        reasoning_only: true,
                        http_status: status,
                    })
                }
                Err(failure) => Err(VisionProbeFailure {
                    http_status: Some(status),
                    failure,
                }),
            };
        }
        Err(VisionProbeFailure {
            http_status: None,
            failure: VisionFailure::Upstream,
        })
    }
}

fn parse_usage_object(obj: &serde_json::Map<String, Value>) -> Option<VisionUsage> {
    let prompt_tokens = obj.get("prompt_tokens").and_then(Value::as_u64);
    let completion_tokens = obj.get("completion_tokens").and_then(Value::as_u64);
    let total_tokens = obj.get("total_tokens").and_then(Value::as_u64);
    if prompt_tokens.is_none() && completion_tokens.is_none() && total_tokens.is_none() {
        None
    } else {
        Some(VisionUsage {
            prompt_tokens,
            completion_tokens,
            total_tokens,
        })
    }
}

fn extract_vision_usage(value: &Value) -> Option<VisionUsage> {
    value
        .get("usage")
        .and_then(Value::as_object)
        .and_then(parse_usage_object)
        .or_else(|| {
            value
                .pointer("/data/usage")
                .and_then(Value::as_object)
                .and_then(parse_usage_object)
        })
}

impl VisionProvider for OpenAiVision {
    fn explain<'a>(
        &'a self,
        question: &'a str,
        mime: &'a str,
        image: &'a [u8],
    ) -> BoxFuture<'a, Result<String, VisionFailure>> {
        Box::pin(async move {
            self.explain_with_meta(question, mime, image)
                .await
                .map(|reply| reply.text)
        })
    }

    /// 执行 OpenAI 兼容多模态看图并提取上游 `usage`（若触发 512→2048 思考截断重试，返回最终成功请求的 `usage`）。
    fn explain_with_meta<'a>(
        &'a self,
        question: &'a str,
        mime: &'a str,
        image: &'a [u8],
    ) -> BoxFuture<'a, Result<VisionReply, VisionFailure>> {
        Box::pin(async move {
            let deadline = Instant::now() + VISION_TOTAL_TIMEOUT;
            let cache_mode = moss_ai_protocol::dialect::CacheRequestMode::Vision;
            let mut extra = crate::openai::fast_reply_params_for(
                &self.base_url,
                &self.model,
                cache_mode,
                self.credential_revision,
            );
            let mut use_max_completion = crate::openai::prefers_max_completion_tokens_for(
                &self.base_url,
                &self.model,
                cache_mode,
                self.credential_revision,
            );
            let mut stream = self.stream_by_default;
            let mut max_tokens = VISION_DEFAULT_TOKENS;
            let mut mark_thinking_on_valid = false;
            let mut mark_max_completion_on_valid = false;
            // 切流、方言兼容与放宽思考预算共享唯一一次重发机会。
            for attempt in 0..2 {
                let response = self
                    .send_once(
                        question,
                        mime,
                        image,
                        extra.as_ref(),
                        use_max_completion,
                        max_tokens,
                        stream,
                        deadline,
                    )
                    .await?;
                match response.status().as_u16() {
                    401 | 403 => return Err(VisionFailure::Auth),
                    400 | 422 => {
                        let err_text = read_bounded_error_text(response, deadline).await?;
                        if looks_like_unsupported_image_error(&err_text) {
                            return Err(VisionFailure::UnsupportedImage);
                        }
                        if attempt != 0 || self.disable_any_retry {
                            return Err(VisionFailure::Upstream);
                        }
                        let switch_stream = !stream && requires_streaming(&err_text);
                        mark_max_completion_on_valid = !use_max_completion
                            && crate::openai::error_rejects_max_tokens(&err_text);
                        mark_thinking_on_valid = extra.is_some()
                            && crate::openai::error_rejects_thinking_param(&err_text);
                        if !switch_stream && !mark_max_completion_on_valid && extra.is_none() {
                            return Err(VisionFailure::Upstream);
                        }
                        stream |= switch_stream;
                        use_max_completion |= mark_max_completion_on_valid;
                        if !switch_stream || mark_thinking_on_valid {
                            extra = None;
                        }
                        continue;
                    }
                    200..=299 => {}
                    _ => return Err(VisionFailure::Upstream),
                }
                let reply = match self.parse_success_response(response, deadline).await {
                    Err(VisionFailure::Malformed(MalformedDetail {
                        kind: MalformedKind::EmptyContent,
                        finish_reason: VisionFinishReason::Length,
                        has_reasoning: true,
                        ..
                    })) if attempt == 0
                        && self.allow_length_retry
                        && deadline.saturating_duration_since(Instant::now())
                            >= VISION_LENGTH_RETRY_MIN_REMAINING =>
                    {
                        max_tokens = VISION_LENGTH_RETRY_TOKENS;
                        continue;
                    }
                    other => other?,
                };
                if reply.trusted_for_capability_probe {
                    if mark_thinking_on_valid {
                        crate::openai::mark_thinking_off_unsupported_for(
                            &self.base_url,
                            &self.model,
                            cache_mode,
                            self.credential_revision,
                        );
                    }
                    if mark_max_completion_on_valid {
                        crate::openai::mark_max_completion_tokens_required_for(
                            &self.base_url,
                            &self.model,
                            cache_mode,
                            self.credential_revision,
                        );
                    }
                }
                return Ok(reply);
            }
            Err(VisionFailure::Upstream)
        })
    }
}
/// 槽位识图真测的成功结果。只有思考、没有正文时 `reasoning_only` 为真。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisionSlotProbe {
    pub text: String,
    pub reasoning_only: bool,
    pub http_status: u16,
}

/// 槽位识图真测失败。带上上游状态码，方便欠费和鉴权失败原样上抛。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisionProbeFailure {
    pub http_status: Option<u16>,
    pub failure: VisionFailure,
}

/// 32×32 真彩 PNG。不用 1×1 或 8×8，避免上游把过小图片当成空图。
pub fn slot_probe_png() -> Vec<u8> {
    const WIDTH: u32 = 32;
    const HEIGHT: u32 = 32;
    let mut raw = Vec::with_capacity((1 + WIDTH as usize * 3) * HEIGHT as usize);
    for y in 0..HEIGHT {
        raw.push(0);
        for x in 0..WIDTH {
            let on = (x / 8 + y / 8) % 2 == 0;
            raw.extend_from_slice(if on { &[210, 48, 36] } else { &[36, 96, 210] });
        }
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut encoder, &raw).expect("压缩测试图");
    let compressed = encoder.finish().expect("压缩测试图");
    let mut png = Vec::with_capacity(compressed.len() + 64);
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&WIDTH.to_be_bytes());
    ihdr.extend_from_slice(&HEIGHT.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &compressed);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn push_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut signed = Vec::with_capacity(4 + data.len());
    signed.extend_from_slice(kind);
    signed.extend_from_slice(data);
    out.extend_from_slice(&png_crc32(&signed).to_be_bytes());
}

fn png_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if crc & 1 == 1 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn fake_server(
        status: &'static str,
        response: &'static str,
    ) -> (
        String,
        tokio::sync::oneshot::Receiver<(String, serde_json::Value)>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let (send, receive) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let mut tmp = [0u8; 4096];
            let end = loop {
                let n = socket.read(&mut tmp).await.unwrap();
                if n == 0 {
                    return;
                }
                bytes.extend_from_slice(&tmp[..n]);
                if let Some(pos) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            let head = String::from_utf8_lossy(&bytes[..end]).to_string();
            let len = head
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|s| s.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            while bytes.len() < end + len {
                let n = socket.read(&mut tmp).await.unwrap();
                if n == 0 {
                    return;
                }
                bytes.extend_from_slice(&tmp[..n]);
            }
            let body = serde_json::from_slice(&bytes[end..end + len]).unwrap();
            let _ = send.send((head, body));
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
        });
        (base, receive)
    }

    #[tokio::test]
    async fn real_http_fixture_has_correct_multimodal_payload_and_bearer() {
        let (url, captured) = fake_server(
            "200 OK",
            r#"{"choices":[{"message":{"content":"这是一张小图片"}}]}"#,
        )
        .await;
        let client =
            OpenAiVision::new(&url, "vision-test", "test-secret-please-never-log").unwrap();
        assert_eq!(
            client
                .explain("这是什么", "image/png", b"png")
                .await
                .unwrap(),
            "这是一张小图片"
        );
        let (head, request) = captured.await.unwrap();
        assert!(head.starts_with("POST /v1/chat/completions HTTP/1.1"));
        assert!(
            head.to_lowercase()
                .contains("authorization: bearer test-secret-please-never-log")
        );
        assert_eq!(request["max_tokens"], 512);
        assert_eq!(request["messages"].as_array().unwrap().len(), 2);
        assert_eq!(request["messages"][0]["role"], "system");
        assert_eq!(request["messages"][0]["content"], VISION_SYSTEM_PROMPT);
        assert_eq!(request["messages"][1]["role"], "user");
        assert_eq!(request["messages"][1]["content"][0]["type"], "image_url");
        assert_eq!(
            request["messages"][1]["content"][0]["image_url"]["url"],
            "data:image/png;base64,cG5n"
        );
        assert_eq!(request["messages"][1]["content"][1]["type"], "text");
        assert_eq!(request["messages"][1]["content"][1]["text"], "这是什么");
        assert!(request.get("tools").is_none());

        let (url, _) = fake_server(
            "200 OK",
            r#"{"success":true,"data":{"choices":[{"message":{"content":"套壳图片描述"}}]}}"#,
        )
        .await;
        let client = OpenAiVision::new(&url, "cline-pass/qwen3.8-max", "test-secret").unwrap();
        assert_eq!(
            client
                .explain("这是什么", "image/png", b"png")
                .await
                .unwrap(),
            "套壳图片描述"
        );
    }

    #[tokio::test]
    async fn fake_model_auth_failure_and_malformed_reply_are_not_accepted() {
        let (url, _) = fake_server("401 Unauthorized", r#"{"error":"bad key"}"#).await;
        let client = OpenAiVision::new(&url, "vision-test", "secret").unwrap();
        assert_eq!(
            client.explain("what", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Auth
        );
        let (url, _) = fake_server("200 OK", r#"{"choices":[{"message":{"content":null}}]}"#).await;
        let client = OpenAiVision::new(&url, "vision-test", "secret").unwrap();
        assert_eq!(
            client.explain("what", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Malformed(MalformedDetail {
                kind: MalformedKind::EmptyContent,
                finish_reason: VisionFinishReason::Unknown,
                has_reasoning: false,
                content_type: VisionContentType::Json,
            })
        );
        for (status, reply, expected) in [
            ("403 Forbidden", "{}", VisionFailure::Auth),
            ("302 Found", "{}", VisionFailure::Upstream),
            ("429 Too Many Requests", "{}", VisionFailure::Upstream),
            ("500 Internal Server Error", "{}", VisionFailure::Upstream),
            (
                "200 OK",
                "not json",
                VisionFailure::Malformed(MalformedDetail {
                    kind: MalformedKind::InvalidJson,
                    finish_reason: VisionFinishReason::Unknown,
                    has_reasoning: false,
                    content_type: VisionContentType::Json,
                }),
            ),
            (
                "200 OK",
                r#"{"choices":[{"message":{"content":"  "}}]}"#,
                VisionFailure::Malformed(MalformedDetail {
                    kind: MalformedKind::EmptyContent,
                    finish_reason: VisionFinishReason::Unknown,
                    has_reasoning: false,
                    content_type: VisionContentType::Json,
                }),
            ),
        ] {
            let (url, _) = fake_server(status, reply).await;
            assert_eq!(
                OpenAiVision::new(&url, "fixture", "secret")
                    .unwrap()
                    .explain("what", "image/png", b"x")
                    .await
                    .unwrap_err(),
                expected
            );
        }
    }
    #[test]
    fn url_must_be_explicitly_trusted() {
        assert_eq!(
            endpoint("https://api.example.test/v1").unwrap().path(),
            "/v1/chat/completions"
        );
        assert!(endpoint("https://user:secret@example.com/v1").is_err());
        assert!(endpoint("http://google.com/v1").is_err());
        assert!(endpoint("file:///etc/passwd").is_err());
        assert!(endpoint("http://127.0.0.1:1234/v1").is_ok());
    }
    #[test]
    fn request_contains_image_and_no_tools() {
        let v = OpenAiVision::new("http://127.0.0.1:1234/v1", "vision-v1", "fake").unwrap();
        for request in [
            v.body("what?", "image/png", b"abc"),
            v.clone()
                .without_length_retry()
                .body("what?", "image/png", b"abc"),
        ] {
            assert_eq!(request["messages"].as_array().unwrap().len(), 2);
            assert_eq!(request["messages"][0]["role"], "system");
            assert_eq!(request["messages"][0]["content"], VISION_SYSTEM_PROMPT);
            assert_eq!(request["messages"][1]["role"], "user");
            assert_eq!(request["messages"][1]["content"][0]["type"], "image_url");
            assert_eq!(
                request["messages"][1]["content"][0]["image_url"]["url"],
                "data:image/png;base64,YWJj"
            );
            assert_eq!(request["messages"][1]["content"][1]["type"], "text");
            assert_eq!(request["messages"][1]["content"][1]["text"], "what?");
            assert!(request.get("tools").is_none());
            assert_eq!(request["stream"], false);
        }
    }

    #[tokio::test]
    async fn unsupported_image_400_is_classified_without_model_name_list() {
        for (status, body, expected) in [
            (
                "400 Bad Request",
                r#"{"error":{"message":"Failed to deserialize the JSON body into the target type: messages[0].content: unknown variant `image_url`, expected `text`"}}"#,
                VisionFailure::UnsupportedImage,
            ),
            (
                "400 Bad Request",
                r#"{"error":{"message":"Model does not support image input"}}"#,
                VisionFailure::UnsupportedImage,
            ),
            (
                "422 Unprocessable Entity",
                r#"{"error":{"message":"当前模型不支持图片输入"}}"#,
                VisionFailure::UnsupportedImage,
            ),
            (
                "400 Bad Request",
                r#"{"error":{"message":"Invalid 'messages[0].content[1].image_url.url'. Expected a base64-encoded data URL with an image MIME type; unsupported MIME type."}}"#,
                VisionFailure::Upstream,
            ),
            (
                "400 Bad Request",
                r#"{"error":{"message":"invalid image_url: failed to decode corrupted image"}}"#,
                VisionFailure::Upstream,
            ),
            (
                "400 Bad Request",
                r#"{"error":{"message":"invalid temperature value"}}"#,
                VisionFailure::Upstream,
            ),
        ] {
            let (url, _) = fake_server(status, body).await;
            let err = OpenAiVision::new(&url, "any-model", "secret")
                .unwrap()
                .explain("what", "image/png", b"x")
                .await
                .unwrap_err();
            assert_eq!(err, expected, "body={body}");
        }
    }

    async fn fake_server_seq(
        replies: Vec<(&'static str, &'static str, &'static str)>,
    ) -> (
        String,
        std::sync::Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_bg = seen.clone();
        tokio::spawn(async move {
            for (status, content_type, body_text) in replies {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut bytes = Vec::new();
                let mut tmp = [0u8; 4096];
                let end = loop {
                    let n = socket.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    bytes.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let head = String::from_utf8_lossy(&bytes[..end]).to_string();
                let len = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|s| s.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                while bytes.len() < end + len {
                    let n = socket.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    bytes.extend_from_slice(&tmp[..n]);
                }
                let body = serde_json::from_slice(&bytes[end..end + len]).unwrap();
                seen_bg.lock().unwrap().push((head, body));
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_text}",
                    body_text.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        (base, seen)
    }

    #[tokio::test]
    async fn malformed_reply_carries_structured_detail_for_reasoning_length_and_content_filter() {
        let (url, _) = fake_server_seq(vec![
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"finish_reason":"length","message":{"content":"","reasoning_content":"先仔细思考图里是什么"}}]}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"finish_reason":"content_filter","message":{"content":null}}]}"#,
            ),
            (
                "200 OK",
                "text/html; charset=utf-8",
                "<html><body>gateway error</body></html>",
            ),
        ])
        .await;
        let client = OpenAiVision::new(&url, "vision-detail-test", "secret")
            .unwrap()
            .without_length_retry();
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Malformed(MalformedDetail {
                kind: MalformedKind::EmptyContent,
                finish_reason: VisionFinishReason::Length,
                has_reasoning: true,
                content_type: VisionContentType::Json,
            })
        );
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Malformed(MalformedDetail {
                kind: MalformedKind::EmptyContent,
                finish_reason: VisionFinishReason::ContentFilter,
                has_reasoning: false,
                content_type: VisionContentType::Json,
            })
        );
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Malformed(MalformedDetail {
                kind: MalformedKind::InvalidJson,
                finish_reason: VisionFinishReason::Unknown,
                has_reasoning: false,
                content_type: VisionContentType::Html,
            })
        );
    }

    #[tokio::test]
    async fn array_content_extracts_text_and_skips_thinking_blocks() {
        let (url, _) = fake_server_seq(vec![
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"finish_reason":"stop","message":{"content":[{"type":"thinking","text":"内部思考不应输出"},{"type":"text","text":"桌上有一块木板"},{"type":"output_text","text":"旁边放着游标卡尺"}]}}]}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"finish_reason":"stop","message":{"content":[{"type":"thinking","text":"只思考不输出正文"}]}}]}"#,
            ),
        ])
        .await;
        let client = OpenAiVision::new(&url, "vision-array-test", "secret").unwrap();
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap(),
            "桌上有一块木板\n旁边放着游标卡尺"
        );
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Malformed(MalformedDetail {
                kind: MalformedKind::EmptyContent,
                finish_reason: VisionFinishReason::Stop,
                has_reasoning: true,
                content_type: VisionContentType::Json,
            })
        );
    }

    #[tokio::test]
    async fn http_200_embedded_error_is_classified_as_upstream_or_unsupported_image() {
        let (url, _) = fake_server_seq(vec![
            (
                "200 OK",
                "application/json",
                r#"{"error":{"message":"rate limit exceeded"}}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"data":{"error":{"message":"Model does not support image input"}}}"#,
            ),
            ("200 OK", "application/json", r#"{"error":""}"#),
            ("200 OK", "application/json", r#"{"error":0}"#),
        ])
        .await;
        let client = OpenAiVision::new(&url, "vision-200-err-test", "secret").unwrap();
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Upstream
        );
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::UnsupportedImage
        );
        for _ in 0..2 {
            assert_eq!(
                client.explain("看图", "image/png", b"x").await.unwrap_err(),
                VisionFailure::Malformed(MalformedDetail {
                    kind: MalformedKind::MissingContent,
                    finish_reason: VisionFinishReason::Unknown,
                    has_reasoning: false,
                    content_type: VisionContentType::Json,
                })
            );
        }
    }

    #[tokio::test]
    async fn thinking_off_422_retry_handles_auth_unsupported_and_oversize() {
        let (url, seen) = fake_server_seq(vec![
            (
                "422 Unprocessable Entity",
                "application/json",
                r#"{"error":{"message":"unsupported field enable_thinking"}}"#,
            ),
            ("401 Unauthorized", "application/json", r#"{"error":"bad"}"#),
            (
                "422 Unprocessable Entity",
                "application/json",
                r#"{"error":{"message":"unsupported field enable_thinking"}}"#,
            ),
            (
                "400 Bad Request",
                "application/json",
                r#"{"error":{"message":"Model does not support image input"}}"#,
            ),
        ])
        .await;
        let mut client =
            OpenAiVision::new(&url, "vision-422-retry-outcomes-unique-3", "secret").unwrap();
        client.base_url = "https://maas.qianwenaiapi.com/compatible-mode/v1".into();
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Auth
        );
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::UnsupportedImage
        );
        assert_eq!(seen.lock().unwrap().len(), 4);

        // Oversize 响应体直接判 Malformed(Oversize)
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let over_url = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = socket.read(&mut buf).await;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                MAX_REPLY_BYTES + 1
            );
            let _ = socket.write_all(header.as_bytes()).await;
        });
        let over_client = OpenAiVision::new(&over_url, "vision-oversize-test", "secret").unwrap();
        assert_eq!(
            over_client
                .explain("看图", "image/png", b"x")
                .await
                .unwrap_err(),
            VisionFailure::Malformed(MalformedDetail {
                kind: MalformedKind::Oversize,
                finish_reason: VisionFinishReason::Unknown,
                has_reasoning: false,
                content_type: VisionContentType::Json,
            })
        );
    }

    #[tokio::test]
    async fn thinking_off_400_retries_once_and_caches_unsupported_per_model() {
        let (url, seen) = fake_server_seq(vec![
            (
                "400 Bad Request",
                "application/json",
                r#"{"error":{"message":"unknown parameter enable_thinking"}}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"第一张图"}}]}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"第二张图"}}]}"#,
            ),
        ])
        .await;
        let mut client =
            OpenAiVision::new(&url, "vision-thinking-retry-unique-1", "secret").unwrap();
        client.base_url = "https://maas.qianwenaiapi.com/compatible-mode/v1".into();
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap(),
            "第一张图"
        );
        assert_eq!(
            client.explain("再看", "image/png", b"y").await.unwrap(),
            "第二张图"
        );
        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 3, "首轮 400 重试 1 次，第二轮直接无参发送");
        assert!(
            calls[0]
                .0
                .to_ascii_lowercase()
                .contains(&format!("user-agent: moss/{}", env!("CARGO_PKG_VERSION"))),
            "应携带显式 User-Agent 避免云网关拦无 UA 请求"
        );
        assert_eq!(calls[0].1["enable_thinking"], false);
        assert_eq!(calls[0].1["max_tokens"], 512);
        assert!(calls[1].1.get("enable_thinking").is_none());
        assert!(calls[2].1.get("enable_thinking").is_none());
    }

    #[tokio::test]
    async fn unsupported_image_400_short_circuits_without_thinking_off_retry() {
        let (url, seen) = fake_server_seq(vec![(
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"Model does not support image input"}}"#,
        )])
        .await;
        let mut client =
            OpenAiVision::new(&url, "vision-img-shortcircuit-unique-2", "secret").unwrap();
        client.base_url = "https://maas.qianwenaiapi.com/compatible-mode/v1".into();
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::UnsupportedImage
        );
        assert_eq!(
            seen.lock().unwrap().len(),
            1,
            "命中纯文本拒图后须直接返回 UnsupportedImage，不得再去掉关思考参数重试"
        );
    }

    #[test]
    fn endpoint_normalizes_bare_alibaba_host() {
        assert_eq!(
            endpoint("https://dashscope.aliyuncs.com").unwrap().path(),
            "/compatible-mode/v1/chat/completions"
        );
        assert_eq!(
            endpoint("https://maas.qianwenaiapi.com").unwrap().path(),
            "/compatible-mode/v1/chat/completions"
        );
    }

    #[tokio::test]
    async fn inline_think_is_stripped_before_truncation_and_unclosed_think_is_empty() {
        let long_think = format!("<think>{}</think>桌上有一块松木板", "思".repeat(2500));
        let body1 = serde_json::json!({"choices":[{"finish_reason":"stop","message":{"content":long_think}}]}).to_string();
        let body1_static: &'static str = Box::leak(body1.into_boxed_str());
        let (url, seen) = fake_server_seq(vec![
            ("200 OK", "application/json", body1_static),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"finish_reason":"length","message":{"content":"<think>还没想完就截断了"}}]}"#,
            ),
        ])
        .await;
        let client = OpenAiVision::new(&url, "vision-think-strip-test", "secret")
            .unwrap()
            .without_length_retry();
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap(),
            "桌上有一块松木板",
            "长 <think> 必须在截断 2000 字前剥离，不得挤掉可见正文"
        );
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Malformed(MalformedDetail {
                kind: MalformedKind::EmptyContent,
                finish_reason: VisionFinishReason::Length,
                has_reasoning: true,
                content_type: VisionContentType::Json,
            })
        );
        assert_eq!(
            seen.lock().unwrap().len(),
            2,
            "without_length_retry() 禁用 2048 放宽重试"
        );
    }

    #[tokio::test]
    async fn hidden_reasoning_length_exhaustion_retries_once_with_2048_tokens() {
        let (url, seen) = fake_server_seq(vec![
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"finish_reason":"length","message":{"content":""}}],"usage":{"completion_tokens_details":{"reasoning_tokens":512}}}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"finish_reason":"stop","message":{"content":"扩预算后看到一把卡尺"}}]}"#,
            ),
        ])
        .await;
        let client = OpenAiVision::new(&url, "vision-length-retry-2048", "secret").unwrap();
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap(),
            "扩预算后看到一把卡尺"
        );
        let calls = seen.lock().unwrap();
        assert_eq!(
            calls.len(),
            2,
            "思考耗尽 512 预算时应自动放宽至 2048 重试 1 次"
        );
        assert_eq!(calls[0].1["max_tokens"], 512);
        assert_eq!(calls[1].1["max_tokens"], 2048);
    }

    #[tokio::test]
    async fn max_tokens_400_switches_to_max_completion_tokens_and_caches_independently() {
        let (url, seen) = fake_server_seq(vec![
            (
                "400 Bad Request",
                "application/json",
                r#"{"error":{"message":"Unsupported parameter: 'max_tokens' is not supported with this model. Use 'max_completion_tokens' instead."}}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"第一次换字段成功"}}]}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"第二次直接用新字段"}}]}"#,
            ),
        ])
        .await;
        let client = OpenAiVision::new(&url, "vision-max-comp-unique-1", "secret").unwrap();
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap(),
            "第一次换字段成功"
        );
        assert_eq!(
            client.explain("再看", "image/png", b"y").await.unwrap(),
            "第二次直接用新字段"
        );
        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].1["max_tokens"], 512);
        assert!(calls[0].1.get("max_completion_tokens").is_none());
        assert!(calls[1].1.get("max_tokens").is_none());
        assert_eq!(calls[1].1["max_completion_tokens"], 512);
        assert!(calls[2].1.get("max_tokens").is_none());
        assert_eq!(calls[2].1["max_completion_tokens"], 512);
    }

    #[tokio::test]
    async fn unrelated_400_and_http_200_error_do_not_poison_thinking_cache() {
        let (url, seen) = fake_server_seq(vec![
            (
                "400 Bad Request",
                "application/json",
                r#"{"error":{"message":"content policy violation"}}"#,
            ),
            (
                "400 Bad Request",
                "application/json",
                r#"{"error":{"message":"content policy violation"}}"#,
            ),
            (
                "400 Bad Request",
                "application/json",
                r#"{"error":{"message":"unknown parameter enable_thinking"}}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"error":{"message":"rate limit exceeded"}}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"正常结果"}}]}"#,
            ),
        ])
        .await;
        let mut client =
            OpenAiVision::new(&url, "vision-no-cache-poison-unique-4", "secret").unwrap();
        client.base_url = "https://maas.qianwenaiapi.com/compatible-mode/v1".into();
        // 1) 保留既有 PR-02 重试语义：无关 400 仍去参重试 1 次（总计 2 次），但不写入不支持缓存
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Upstream
        );
        {
            let calls = seen.lock().unwrap();
            assert_eq!(calls.len(), 2, "无关 400 应去参重试 1 次");
            assert_eq!(calls[0].1["enable_thinking"], false);
            assert!(calls[1].1.get("enable_thinking").is_none());
        }
        // 2) 下一轮仍带 enable_thinking；明确拒关思考后重试拿到 HTTP 200 内嵌 error → 返回 Upstream 且不得污染缓存
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Upstream
        );
        {
            let calls = seen.lock().unwrap();
            assert_eq!(calls.len(), 4);
            assert_eq!(calls[2].1["enable_thinking"], false);
            assert!(calls[3].1.get("enable_thinking").is_none());
        }
        // 3) 下一轮仍正常发送 enable_thinking: false
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap(),
            "正常结果"
        );
        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 5);
        assert_eq!(calls[4].1["enable_thinking"], false);
    }

    #[tokio::test]
    async fn vision_dialect_cache_isolates_same_url_different_keys_automatically() {
        let (url, seen) = fake_server_seq(vec![
            (
                "400 Bad Request",
                "application/json",
                r#"{"error":{"message":"unknown parameter enable_thinking"}}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"账号A成功"}}]}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"账号A复用缓存"}}]}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"账号B首包仍带关思考"}}]}"#,
            ),
        ])
        .await;
        let qwen_base = "https://maas.qianwenaiapi.com/compatible-mode/v1";
        let model = "vision-cred-fp-iso-unique-p3";
        let mut acct_a = OpenAiVision::new(&url, model, "key-account-a").unwrap();
        acct_a.base_url = qwen_base.into();
        let mut acct_b = OpenAiVision::new(&url, model, "key-account-b").unwrap();
        acct_b.base_url = qwen_base.into();

        assert_eq!(
            acct_a.explain("看图", "image/png", b"x").await.unwrap(),
            "账号A成功"
        );
        assert_eq!(
            acct_a.explain("看图", "image/png", b"x").await.unwrap(),
            "账号A复用缓存"
        );
        assert_eq!(
            acct_b.explain("看图", "image/png", b"x").await.unwrap(),
            "账号B首包仍带关思考"
        );
        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0].1["enable_thinking"], false);
        assert!(calls[1].1.get("enable_thinking").is_none());
        assert!(
            calls[2].1.get("enable_thinking").is_none(),
            "同账号密钥应命中指纹缓存跳过 enable_thinking"
        );
        assert_eq!(
            calls[3].1["enable_thinking"], false,
            "同地址同模型换绑不同密钥（模拟两家账本供应商 key_revision 同为 1）绝不得串用缓存"
        );
    }

    #[tokio::test]
    async fn cross_chunk_uppercase_think_is_stripped_and_omitted_content_retries_2048() {
        let (url, seen) = fake_server_seq(vec![
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"finish_reason":"stop","message":{"content":[{"type":"text","text":"<THINK>跨分片思考前半段"},{"type":"text","text":"后半段</THINK>桌上是一块松木板"}]}}]}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"finish_reason":"length","message":{"reasoning_content":"全花在隐藏思考里了"}}],"usage":{"completion_tokens_details":{"reasoning_tokens":512}}}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"finish_reason":"stop","message":{"content":"重试后看到激光头"}}]}"#,
            ),
        ])
        .await;
        let client = OpenAiVision::new(&url, "vision-cross-chunk-test", "secret").unwrap();
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap(),
            "桌上是一块松木板"
        );
        assert_eq!(
            client.explain("再看图", "image/png", b"x").await.unwrap(),
            "重试后看到激光头"
        );
        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[1].1["max_tokens"], 512);
        assert_eq!(calls[2].1["max_tokens"], 2048);
    }

    #[test]
    fn endpoint_accepts_ipv6_loopback_ula_and_case_insensitive_localhost() {
        for ok in [
            "http://[::1]:11434/v1",
            "http://LOCALHOST:11434/v1",
            "http://[fd00::1]:11434/v1",
            "http://192.168.1.20:11434/v1",
        ] {
            let parsed = endpoint(ok).unwrap_or_else(|e| panic!("{ok} should succeed: {e:?}"));
            assert!(parsed.path().ends_with("/chat/completions"), "{parsed}");
            assert!(
                OpenAiVision::new(ok, "qwen-vl", "k").is_ok(),
                "{ok} should construct OpenAiVision"
            );
        }
        for bad in [
            "http://example.com/v1",
            "http://[2606:4700:4700::1111]/v1",
            "ftp://[::1]/v1",
        ] {
            assert_eq!(endpoint(bad), Err(VisionFailure::Configuration), "{bad}");
        }
    }

    #[tokio::test]
    async fn vision_cache_isolated_from_stream_chat_and_blocks_ambiguous_200_poisoning() {
        let (url, seen) = fake_server_seq(vec![
            // 第 1 轮：400 拒关思考 -> 重试返 HTTP 200 同时带 error + choices（脏响应）→ 返回正文但禁写缓存
            (
                "400 Bad Request",
                "application/json",
                r#"{"error":{"message":"unknown parameter enable_thinking"}}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"error":{"message":"partial warning"},"choices":[{"message":{"content":"脏响应正文"}}]}"#,
            ),
            // 第 2 轮：必须仍带 enable_thinking（证明第 1 轮未写缓存）→ 400 → 重试干净 200 → 仅写 Vision 缓存
            (
                "400 Bad Request",
                "application/json",
                r#"{"error":{"message":"unknown parameter enable_thinking"}}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"干净正文"}}]}"#,
            ),
            // 第 3 轮：Vision 模式命中缓存不再带 enable_thinking
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"第三轮"}}]}"#,
            ),
            // 伪 200 code+message 与 success:false 必须判 Upstream
            (
                "200 OK",
                "application/json",
                r#"{"code":"InvalidParameter","message":"bad image"}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"success":false,"message":"denied"}"#,
            ),
        ])
        .await;
        let model = "vision-isolated-cache-unique-99";
        let qwen_base = "https://maas.qianwenaiapi.com/compatible-mode/v1";
        let mut client = OpenAiVision::new(&url, model, "secret").unwrap();
        client.base_url = qwen_base.into();

        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap(),
            "脏响应正文"
        );
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap(),
            "干净正文"
        );
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap(),
            "第三轮"
        );
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Upstream
        );
        assert_eq!(
            client.explain("看图", "image/png", b"x").await.unwrap_err(),
            VisionFailure::Upstream
        );

        let calls = seen.lock().unwrap();
        assert_eq!(calls[0].1["enable_thinking"], false);
        assert!(calls[1].1.get("enable_thinking").is_none());
        assert_eq!(
            calls[2].1["enable_thinking"], false,
            "混合 error+choices 脏响应不得污染 Vision 缓存"
        );
        assert!(calls[3].1.get("enable_thinking").is_none());
        assert!(
            calls[4].1.get("enable_thinking").is_none(),
            "干净 200 后 Vision 模式应命中缓存跳过 enable_thinking"
        );
        // Vision 缓存不得跨模式污染 StreamChat！
        assert!(
            crate::openai::fast_reply_params(qwen_base, model).is_some(),
            "Vision 写缓存不得影响 StreamChat 的快速回答参数"
        );
    }

    #[tokio::test]
    async fn explain_with_meta_parses_usage_variants_and_final_retry_usage() {
        let (url, seen) = fake_server_seq(vec![
            // 1) 完整 usage 字段
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"松木板厚三毫米"}}],"usage":{"prompt_tokens":312,"completion_tokens":48,"total_tokens":360}}"#,
            ),
            // 2) 部分合法字段 + 非法负数/字符串过滤为 None
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"半张标签"}}],"usage":{"prompt_tokens":128,"completion_tokens":-1,"total_tokens":"176"}}"#,
            ),
            // 3) 全非法字段回退 usage: None
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"看不清小字"}}],"usage":{"prompt_tokens":null,"completion_tokens":1.5,"total_tokens":"bad"}}"#,
            ),
            // 4) 缺失 usage 字段回退 usage: None
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"无统计返回"}}]}"#,
            ),
            // 5) data 包裹响应提取 /data/usage
            (
                "200 OK",
                "application/json",
                r#"{"success":true,"data":{"choices":[{"message":{"content":"套壳用量"}}],"usage":{"prompt_tokens":90,"completion_tokens":10,"total_tokens":100}}}"#,
            ),
            // 6) 512 思考耗尽 -> 2048 重试：返回最终成功请求的 usage
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"finish_reason":"length","message":{"content":""}}],"usage":{"prompt_tokens":300,"completion_tokens":512,"total_tokens":812,"completion_tokens_details":{"reasoning_tokens":512}}}"#,
            ),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"finish_reason":"stop","message":{"content":"扩预算后读出铭牌参数"}}],"usage":{"prompt_tokens":300,"completion_tokens":640,"total_tokens":940}}"#,
            ),
        ])
        .await;
        let client = OpenAiVision::new(&url, "vision-usage-test", "secret").unwrap();

        assert_eq!(
            client
                .explain_with_meta("板材多厚", "image/jpeg", b"jpg")
                .await
                .unwrap(),
            VisionReply {
                trusted_for_capability_probe: true,
                text: "松木板厚三毫米".into(),
                usage: Some(VisionUsage {
                    prompt_tokens: Some(312),
                    completion_tokens: Some(48),
                    total_tokens: Some(360),
                }),
            }
        );
        assert_eq!(
            client
                .explain_with_meta("上面写什么", "image/jpeg", b"jpg")
                .await
                .unwrap(),
            VisionReply {
                trusted_for_capability_probe: true,
                text: "半张标签".into(),
                usage: Some(VisionUsage {
                    prompt_tokens: Some(128),
                    completion_tokens: None,
                    total_tokens: None,
                }),
            }
        );
        assert_eq!(
            client
                .explain_with_meta("看小字", "image/jpeg", b"jpg")
                .await
                .unwrap(),
            VisionReply {
                trusted_for_capability_probe: true,
                text: "看不清小字".into(),
                usage: None,
            }
        );
        assert_eq!(
            client
                .explain_with_meta("看图", "image/jpeg", b"jpg")
                .await
                .unwrap(),
            VisionReply {
                trusted_for_capability_probe: true,
                text: "无统计返回".into(),
                usage: None,
            }
        );
        assert_eq!(
            client
                .explain_with_meta("看图", "image/jpeg", b"jpg")
                .await
                .unwrap(),
            VisionReply {
                trusted_for_capability_probe: true,
                text: "套壳用量".into(),
                usage: Some(VisionUsage {
                    prompt_tokens: Some(90),
                    completion_tokens: Some(10),
                    total_tokens: Some(100),
                }),
            }
        );
        assert_eq!(
            client
                .explain_with_meta("读铭牌", "image/jpeg", b"jpg")
                .await
                .unwrap(),
            VisionReply {
                trusted_for_capability_probe: true,
                text: "扩预算后读出铭牌参数".into(),
                usage: Some(VisionUsage {
                    prompt_tokens: Some(300),
                    completion_tokens: Some(640),
                    total_tokens: Some(940),
                }),
            }
        );
        assert_eq!(seen.lock().unwrap().len(), 7);

        struct LegacyStub;
        impl VisionProvider for LegacyStub {
            fn explain<'a>(
                &'a self,
                question: &'a str,
                _mime: &'a str,
                _image: &'a [u8],
            ) -> BoxFuture<'a, Result<String, VisionFailure>> {
                Box::pin(async move { Ok(format!("stub:{question}")) })
            }
        }
        let dyn_stub: std::sync::Arc<dyn VisionProvider> = std::sync::Arc::new(LegacyStub);
        assert_eq!(
            dyn_stub
                .explain_with_meta("默认实现", "image/png", b"x")
                .await
                .unwrap(),
            VisionReply {
                trusted_for_capability_probe: true,
                text: "stub:默认实现".into(),
                usage: None,
            }
        );
    }

    #[tokio::test]
    async fn omni_stream_combines_visible_deltas_and_reads_trailing_usage() {
        const SSE: &str = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"思考\",\"content\":\"<thi\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":[{\"type\":\"text\",\"text\":\"nk>不要泄漏</thi\"},{\"type\":\"audio\",\"text\":\"音频\"}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"nk>桌上\",\"tool_calls\":[{}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":[{\"type\":\"reasoning\",\"text\":\"隐藏\"},{\"type\":\"output_text\",\"text\":\"有木板。\"}]},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":5,\"total_tokens\":12}}\n\n",
            "data: [DONE]\n\n"
        );
        let mut decoder = SseDecoder::default();
        let mut answer = VisionResponse::new(VisionContentType::EventStream);
        for byte in SSE.as_bytes().chunks(1) {
            for event in decoder.push(byte) {
                if event != "[DONE]" {
                    answer.parse_frame(event.as_bytes()).unwrap();
                }
            }
        }
        assert_eq!(answer.finish_reason, VisionFinishReason::Stop);
        assert!(answer.has_reasoning);
        let expected = answer.finish().unwrap();
        assert_eq!(expected.text, "桌上有木板。");
        assert_eq!(expected.usage.unwrap().total_tokens, Some(12));
        assert!(expected.trusted_for_capability_probe);
        for model in [
            "qwen3.5-omni-flash",
            "qwen3-omni-plus",
            "qwen2.5-omni-7b",
            "qwen-omni",
        ] {
            let (url, seen) =
                fake_server_seq(vec![("200 OK", "text/event-stream; charset=utf-8", SSE)]).await;
            let mut client = OpenAiVision::new(&url, model, "secret").unwrap();
            client.base_url = "https://dashscope.aliyuncs.com/compatible-mode/v1".into();
            assert_eq!(
                client
                    .explain_with_meta("看图", "image/png", b"x")
                    .await
                    .unwrap(),
                expected
            );
            let calls = seen.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].1["stream"], true);
            assert_eq!(calls[0].1["modalities"], json!(["text"]));
            assert_eq!(calls[0].1["stream_options"], json!({"include_usage":true}));
        }
    }

    #[tokio::test]
    async fn vision_switches_to_stream_once_on_explicit_requirement_only() {
        for error in [
            "stream=true is not supported",
            "unsupported parameter: stream=true",
            "stream must be false",
        ] {
            let (url, seen) = fake_server_seq(vec![
                ("400 Bad Request", "text/plain", error),
                ("200 OK", "text/event-stream", "data: [DONE]"),
            ])
            .await;
            let client = OpenAiVision::new(&url, "vision-local", "secret").unwrap();
            assert_eq!(
                client.explain("看图", "image/png", b"x").await,
                Err(VisionFailure::Upstream)
            );
            assert_eq!(seen.lock().unwrap().len(), 1);
        }
        for (model, status, error) in [
            (
                "qwen3.8-omni-flash",
                "400 Bad Request",
                "only support stream",
            ),
            (
                "vision-local",
                "422 Unprocessable Entity",
                "stream must be true",
            ),
            ("qwen3-vl-plus", "400 Bad Request", "stream=true"),
            (
                "vision-local",
                "400 Bad Request",
                r#"{"error":{"message":"Please set stream = true."}}"#,
            ),
        ] {
            let (url, seen) = fake_server_seq(vec![
                (status, "text/plain", error),
                (
                    "200 OK",
                    "text/event-stream",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"看到了\"}}]}\n\ndata: [DONE]\n\n",
                ),
            ])
            .await;
            let client = OpenAiVision::new(&url, model, "secret").unwrap();
            assert_eq!(
                client.explain("看图", "image/png", b"x").await.unwrap(),
                "看到了"
            );
            let calls = seen.lock().unwrap();
            assert_eq!(calls.len(), 2);
            assert_eq!(calls[0].1["stream"], false);
            assert_eq!(calls[1].1["stream"], true);
            assert!(calls[1].1.get("stream_options").is_none());
            assert_eq!(
                calls[1].1.get("modalities").is_some(),
                model.contains("omni")
            );
            assert_eq!(calls[0].1["messages"], calls[1].1["messages"]);
        }
    }

    #[tokio::test]
    async fn stream_does_not_reupload_after_partial_response_or_third_attempt() {
        const LENGTH: &str = "data: {\"choices\":[{\"delta\":{\"reasoning\":\"思考\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n";
        for body in [
            "data: {\"choices\":[{\"delta\":{\"content\":\"一半\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"一半\"}}]}\n\ndata: {\"error\":{\"message\":\"失败\"}}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"一半\"}}]}\n\ndata: bad-json\n\ndata: [DONE]\n\n",
            "data: {\"choices\":[{\"delta\":{\"audio\":{\"data\":\"x\"},\"tool_calls\":[{}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
        ] {
            let (url, seen) = fake_server_seq(vec![
                ("200 OK", "text/event-stream", body),
                ("200 OK", "text/event-stream", LENGTH),
            ])
            .await;
            let client = OpenAiVision::new(&url, "qwen3-omni", "secret").unwrap();
            assert!(client.explain("看图", "image/png", b"x").await.is_err());
            assert_eq!(seen.lock().unwrap().len(), 1);
        }
        let (url, seen) = fake_server_seq(vec![
            ("400 Bad Request", "text/plain", "stream=true"),
            ("200 OK", "text/event-stream", LENGTH),
            ("200 OK", "text/event-stream", LENGTH),
        ])
        .await;
        let client = OpenAiVision::new(&url, "qwen3.8-omni-flash", "secret").unwrap();
        assert!(client.explain("看图", "image/png", b"x").await.is_err());
        assert_eq!(seen.lock().unwrap().len(), 2);
        let mixed = "data: {\"error\":\"warning\",\"choices\":[{\"delta\":{\"content\":\"正文\"},\"finish_reason\":\"stop\"}]}\n\n";
        let (url, seen) = fake_server_seq(vec![
            ("200 OK", "text/event-stream", LENGTH),
            ("200 OK", "text/event-stream", mixed),
        ])
        .await;
        let client = OpenAiVision::new(&url, "qwen3-omni", "secret").unwrap();
        let reply = client
            .explain_with_meta("看图", "image/png", b"x")
            .await
            .unwrap();
        assert_eq!(reply.text, "正文");
        assert!(!reply.trusted_for_capability_probe);
        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1["max_tokens"], 512);
        assert_eq!(calls[1].1["max_tokens"], 2048);
        assert_eq!(calls[1].1["stream"], true);
    }

    #[test]
    fn slot_probe_png_is_32_by_32() {
        let png = slot_probe_png();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[16..20], &32u32.to_be_bytes());
        assert_eq!(&png[20..24], &32u32.to_be_bytes());
        assert_eq!(png[24], 8);
        assert_eq!(png[25], 2);
    }

    #[tokio::test]
    async fn slot_probe_sends_one_request_on_500_and_on_timeout() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        async fn listen(reply: Option<&'static [u8]>) -> (String, Arc<AtomicUsize>) {
            let hits = Arc::new(AtomicUsize::new(0));
            let hits_task = Arc::clone(&hits);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/v1", listener.local_addr().unwrap());
            tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    hits_task.fetch_add(1, Ordering::SeqCst);
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let n = socket.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break 0;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    if header_end > 0 {
                        let head = String::from_utf8_lossy(&buf[..header_end]);
                        let len = head
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        while buf.len() < header_end + len {
                            let n = socket.read(&mut tmp).await.unwrap_or(0);
                            if n == 0 {
                                break;
                            }
                            buf.extend_from_slice(&tmp[..n]);
                        }
                    }
                    let Some(body) = reply else {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        continue;
                    };
                    let header = format!(
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                }
            });
            (url, hits)
        }

        let png = slot_probe_png();
        let (url, hits) = listen(Some(br#"{"error":"nope"}"#)).await;
        let vision = OpenAiVision::for_slot_probe(
            &url,
            "vision-probe",
            Some("sk-vision"),
            Duration::from_secs(2),
            Duration::from_secs(1),
        )
        .unwrap();
        let err = vision
            .probe_once("什么颜色？", "image/png", &png)
            .await
            .unwrap_err();
        assert_eq!(err.http_status, Some(500));
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let (url, hits) = listen(None).await;
        let vision = OpenAiVision::for_slot_probe(
            &url,
            "vision-probe",
            Some("sk-vision"),
            Duration::from_millis(300),
            Duration::from_millis(200),
        )
        .unwrap();
        let err = vision
            .probe_once("什么颜色？", "image/png", &png)
            .await
            .unwrap_err();
        assert!(matches!(err.failure, VisionFailure::Timeout));
        assert!(err.http_status.is_none());
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn slot_probe_accepts_text_and_reasoning_only() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        async fn serve(body: &'static str) -> String {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/v1", listener.local_addr().unwrap());
            tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 8192];
                let _ = socket.read(&mut buf).await;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(body.as_bytes()).await;
            });
            url
        }

        let url = serve(
            r#"{"choices":[{"message":{"role":"assistant","content":"红色"},"finish_reason":"stop"}]}"#,
        )
        .await;
        let vision = OpenAiVision::for_slot_probe(
            &url,
            "vision-probe",
            Some("sk-vision"),
            Duration::from_secs(2),
            Duration::from_secs(1),
        )
        .unwrap();
        let hit = vision
            .probe_once("什么颜色？", "image/png", &slot_probe_png())
            .await
            .unwrap();
        assert_eq!(hit.text, "红色");
        assert!(!hit.reasoning_only);

        let url = serve(
            r#"{"choices":[{"message":{"role":"assistant","reasoning_content":"想了想"},"finish_reason":"length"}]}"#,
        )
        .await;
        let vision = OpenAiVision::for_slot_probe(
            &url,
            "vision-probe",
            Some("sk-vision"),
            Duration::from_secs(2),
            Duration::from_secs(1),
        )
        .unwrap();
        let hit = vision
            .probe_once("什么颜色？", "image/png", &slot_probe_png())
            .await
            .unwrap();
        assert!(hit.reasoning_only);
        assert!(hit.text.is_empty());
    }

    #[test]
    fn omni_and_gpt5_slot_probe_bodies_match_the_daily_dialect() {
        for model in [
            "qwen3.5-omni",
            "qwen3-omni-flash",
            "qwen2.5-omni",
            "qwen-omni",
        ] {
            let vision = OpenAiVision::new(
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                model,
                "sk-test",
            )
            .unwrap();
            assert!(vision.stream_by_default, "{model}");
            assert!(vision.text_only_when_streaming, "{model}");
            let body = vision.body("什么颜色？", "image/png", b"x");
            assert_eq!(body["stream"], true, "{model}");
            assert_eq!(body["modalities"], json!(["text"]), "{model}");
        }
        let later = OpenAiVision::new(
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "qwen3.8-omni",
            "sk-test",
        )
        .unwrap();
        assert!(!later.stream_by_default);
        assert!(later.text_only_when_streaming);
        let plain = later.body("什么颜色？", "image/png", b"x");
        assert_eq!(plain["stream"], false);
        assert!(plain.get("modalities").is_none());

        let gpt5 = OpenAiVision::for_slot_probe(
            "https://api.openai.com/v1",
            "gpt-5",
            Some("sk-test"),
            Duration::from_secs(2),
            Duration::from_secs(1),
        )
        .unwrap();
        let cache_mode = moss_ai_protocol::dialect::CacheRequestMode::Vision;
        let extra = crate::openai::fast_reply_params_for(
            &gpt5.base_url,
            &gpt5.model,
            cache_mode,
            gpt5.credential_revision,
        );
        let use_max = crate::openai::prefers_max_completion_tokens_for(
            &gpt5.base_url,
            &gpt5.model,
            cache_mode,
            gpt5.credential_revision,
        );
        assert!(use_max);
        let body = gpt5.body_with_options(
            "什么颜色？",
            "image/png",
            b"x",
            extra.as_ref(),
            use_max,
            VISION_DEFAULT_TOKENS,
            gpt5.stream_by_default,
        );
        assert!(body.get("max_tokens").is_none(), "{body}");
        assert_eq!(body["max_completion_tokens"], VISION_DEFAULT_TOKENS);
        assert_eq!(body["reasoning_effort"], "minimal");
        assert_eq!(body["stream"], false);
    }

    #[tokio::test]
    async fn slot_probe_streams_omni_first_and_retries_only_when_stream_is_required() {
        let ok = r#"{"choices":[{"message":{"role":"assistant","content":"红色"},"finish_reason":"stop"}]}"#;
        let (url, seen) = fake_server_seq(vec![("200 OK", "application/json", ok)]).await;
        let vision = OpenAiVision::for_slot_probe(
            &url,
            "qwen3-omni-flash",
            Some("sk-vision"),
            Duration::from_secs(2),
            Duration::from_secs(1),
        )
        .unwrap();
        let hit = vision
            .probe_once("什么颜色？", "image/png", &slot_probe_png())
            .await
            .unwrap();
        assert_eq!(hit.text, "红色");
        {
            let calls = seen.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].1["stream"], true);
            assert_eq!(calls[0].1["modalities"], json!(["text"]));
        }

        let (url, seen) = fake_server_seq(vec![
            (
                "400 Bad Request",
                "application/json",
                r#"{"error":{"message":"only support stream"}}"#,
            ),
            ("200 OK", "application/json", ok),
        ])
        .await;
        let vision = OpenAiVision::for_slot_probe(
            &url,
            "qwen3.8-omni",
            Some("sk-vision"),
            Duration::from_secs(2),
            Duration::from_secs(1),
        )
        .unwrap();
        let hit = vision
            .probe_once("什么颜色？", "image/png", &slot_probe_png())
            .await
            .unwrap();
        assert_eq!(hit.text, "红色");
        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1["stream"], false);
        assert!(calls[0].1.get("modalities").is_none());
        assert_eq!(calls[1].1["stream"], true);
        assert_eq!(calls[1].1["modalities"], json!(["text"]));
    }

    #[tokio::test]
    async fn slot_probe_reports_plain_text_unsupported_image_without_retry() {
        let (url, seen) = fake_server_seq(vec![(
            "400 Bad Request",
            "text/plain",
            "this model does not support image input",
        )])
        .await;
        let vision = OpenAiVision::for_slot_probe(
            &url,
            "text-only",
            Some("sk-vision"),
            Duration::from_secs(2),
            Duration::from_secs(1),
        )
        .unwrap();
        let err = vision
            .probe_once("什么颜色？", "image/png", &slot_probe_png())
            .await
            .unwrap_err();
        assert_eq!(err.http_status, Some(400));
        assert!(matches!(err.failure, VisionFailure::UnsupportedImage));
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(seen.lock().unwrap().len(), 1);
    }
}
