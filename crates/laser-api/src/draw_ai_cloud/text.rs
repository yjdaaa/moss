//! 画板文本模型调用辅助（服务于 `/api/draw/ai-parse-instruction` 与 `SimpleSvg`）。
//! 复用 Rank 0 `moss-ai-protocol::dialect` 统一处理已知平台关思考参数、
//! `max_completion_tokens` 切换、五维防投毒能力缓存、`<think>` 剥离与隐藏推理统计；
//! 画板侧仍独立坚守硬上限 2 次发送与共享截止时间。

use super::{
    DrawAiError, DrawAiErrorCode, UPSTREAM_MAX_RESPONSE_BYTES, Upstream, UpstreamReadError,
    upstream_status_message,
};
use laser_contracts::draw_ai::DrawAiProviderKind;
use moss_ai_protocol::dialect::{
    CacheRequestMode, CacheResponseSignal, DialectCacheKey, DialectCapabilityCache,
    EmbeddedErrorDecision, choice_has_reasoning, classify_embedded_upstream_error,
    error_rejects_max_tokens, error_rejects_thinking_param, strip_think_tags,
};
use moss_ai_protocol::registry::ProviderProtocolFamily;
use serde_json::{Value, json};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const LENGTH_RETRY_TOKENS: u32 = 2048;
const LENGTH_RETRY_MIN_REMAINING: Duration = Duration::from_secs(4);

fn dialect_cache() -> &'static DialectCapabilityCache {
    static CACHE: OnceLock<DialectCapabilityCache> = OnceLock::new();
    CACHE.get_or_init(DialectCapabilityCache::default)
}

fn protocol_family(provider: DrawAiProviderKind) -> ProviderProtocolFamily {
    match provider {
        DrawAiProviderKind::OpenRouter => ProviderProtocolFamily::OpenRouter,
        DrawAiProviderKind::OpenAiCompat => ProviderProtocolFamily::OpenAiCompat,
        DrawAiProviderKind::DashScope => ProviderProtocolFamily::DashScope,
    }
}

fn draw_cache_key(provider: DrawAiProviderKind, target_url: &str, model: &str) -> DialectCacheKey {
    DialectCacheKey::new(
        protocol_family(provider),
        target_url,
        model,
        CacheRequestMode::DrawText,
        0,
    )
}

enum ExtractedText {
    Ok(String),
    Empty {
        length_truncated: bool,
        has_reasoning: bool,
    },
}

fn extract_chat_text(value: &Value) -> ExtractedText {
    let choice = value
        .pointer("/choices/0")
        .or_else(|| value.pointer("/data/choices/0"));
    let finish_reason = choice
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let length_truncated = matches!(finish_reason.as_str(), "length" | "max_tokens");
    let mut has_reasoning = choice_has_reasoning(choice, value);
    let Some(content) = choice.and_then(|c| c.pointer("/message/content")) else {
        return ExtractedText::Empty {
            length_truncated,
            has_reasoning,
        };
    };
    let mut raw = String::new();
    match content {
        Value::String(s) => raw.push_str(s),
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::String(s) => {
                        if !s.trim().is_empty() {
                            if !raw.is_empty() {
                                raw.push('\n');
                            }
                            raw.push_str(s);
                        }
                    }
                    Value::Object(map) => {
                        let kind = map
                            .get("type")
                            .and_then(Value::as_str)
                            .map(|s| s.to_ascii_lowercase());
                        if matches!(kind.as_deref(), Some("thinking" | "reasoning")) {
                            has_reasoning = true;
                            continue;
                        }
                        if matches!(kind.as_deref(), None | Some("text" | "output_text"))
                            && let Some(text) = map.get("text").and_then(Value::as_str)
                            && !text.trim().is_empty()
                        {
                            if !raw.is_empty() {
                                raw.push('\n');
                            }
                            raw.push_str(text);
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    let (cleaned, saw_think) = strip_think_tags(&raw);
    has_reasoning |= saw_think;
    if cleaned.trim().is_empty() {
        ExtractedText::Empty {
            length_truncated,
            has_reasoning,
        }
    } else {
        ExtractedText::Ok(cleaned)
    }
}

fn build_chat_payload(
    model: &str,
    messages: &Value,
    extra: Option<&serde_json::Map<String, Value>>,
    max_tokens: Option<u32>,
    use_max_completion: bool,
) -> Value {
    let mut body = json!({
        "model": model,
        "messages": messages,
    });
    if let Some(obj) = body.as_object_mut() {
        if let Some(limit) = max_tokens {
            let key = if use_max_completion {
                "max_completion_tokens"
            } else {
                "max_tokens"
            };
            obj.insert(key.into(), json!(limit));
        }
        if let Some(map) = extra {
            for (k, v) in map {
                obj.insert(k.clone(), v.clone());
            }
        }
    }
    body
}

pub(super) struct ChatTextOptions<'a> {
    pub model: &'a str,
    pub messages: Value,
    pub max_tokens: Option<u32>,
    pub allow_length_retry: bool,
    pub empty_message: &'a str,
    pub truncated_message: &'a str,
    pub deadline: Instant,
}

/// 发送一次画板文本模型请求：共享总截止时间、总发送上限 2 次；
/// 仅在明确参数被拒且重试拿到有效正文后更新能力缓存，绝不把无关 400 或 HTTP 200 内嵌错写进缓存。
pub(super) fn chat_text(
    upstream: &Upstream<'_>,
    opts: ChatTextOptions<'_>,
) -> Result<String, DrawAiError> {
    let path = upstream.text_chat_path();
    let target_url = upstream.url(path);
    let key = draw_cache_key(upstream.provider(), &target_url, opts.model);
    let mut extra = dialect_cache().thinking_off_params(&key, &target_url, opts.model);
    let mut use_max_completion = opts.max_tokens.is_some()
        && dialect_cache().prefers_max_completion_tokens(&key, &target_url, opts.model);
    let mut attempts: u8 = 1;
    let mut mark_thinking_on_valid = false;
    let mut mark_max_completion_on_valid = false;

    let payload = build_chat_payload(
        opts.model,
        &opts.messages,
        extra.as_ref(),
        opts.max_tokens,
        use_max_completion,
    );
    let value = match upstream.post_json_detailed(
        path,
        &payload,
        UPSTREAM_MAX_RESPONSE_BYTES,
        opts.deadline,
    ) {
        Ok(value) => value,
        Err(UpstreamReadError::Fatal(err)) => return Err(err),
        Err(UpstreamReadError::HttpStatus { status, body }) => {
            if status == 400 || status == 422 {
                let switch_max = opts.max_tokens.is_some()
                    && !use_max_completion
                    && error_rejects_max_tokens(&body);
                let drop_thinking = extra.is_some() && error_rejects_thinking_param(&body);
                if switch_max || drop_thinking {
                    if switch_max {
                        use_max_completion = true;
                        mark_max_completion_on_valid = true;
                    }
                    if drop_thinking {
                        extra = None;
                        mark_thinking_on_valid = true;
                    }
                    attempts = 2;
                    let retry_payload = build_chat_payload(
                        opts.model,
                        &opts.messages,
                        extra.as_ref(),
                        opts.max_tokens,
                        use_max_completion,
                    );
                    upstream
                        .post_json_detailed(
                            path,
                            &retry_payload,
                            UPSTREAM_MAX_RESPONSE_BYTES,
                            opts.deadline,
                        )
                        .map_err(UpstreamReadError::into_draw_error)?
                } else {
                    return Err(DrawAiError::new(
                        DrawAiErrorCode::DrawAiUpstreamFailed,
                        upstream_status_message(status),
                    ));
                }
            } else {
                return Err(DrawAiError::new(
                    DrawAiErrorCode::DrawAiUpstreamFailed,
                    upstream_status_message(status),
                ));
            }
        }
    };

    match extract_chat_text(&value) {
        ExtractedText::Ok(text) => {
            // HTTP 200 同时混有 error 与 choices 视为脏响应，禁止写入能力缓存（B2）。
            let signal = match classify_embedded_upstream_error(&value) {
                EmbeddedErrorDecision::Ok => CacheResponseSignal::ValidTextContent,
                EmbeddedErrorDecision::AmbiguousErrorWithPayload => {
                    CacheResponseSignal::MixedErrorAndChoices
                }
                EmbeddedErrorDecision::EmbeddedError => CacheResponseSignal::UpstreamError,
            };
            if mark_thinking_on_valid {
                dialect_cache().record_thinking_unsupported(key.clone(), signal);
            }
            if mark_max_completion_on_valid {
                dialect_cache().record_max_completion_required(key, signal);
            }
            Ok(text)
        }
        ExtractedText::Empty {
            length_truncated,
            has_reasoning,
        } => {
            if opts.allow_length_retry
                && attempts == 1
                && length_truncated
                && has_reasoning
                && opts
                    .deadline
                    .checked_duration_since(Instant::now())
                    .is_some_and(|rem| rem >= LENGTH_RETRY_MIN_REMAINING)
            {
                let retry_payload = build_chat_payload(
                    opts.model,
                    &opts.messages,
                    extra.as_ref(),
                    Some(LENGTH_RETRY_TOKENS),
                    use_max_completion,
                );
                let retry_val = upstream
                    .post_json_detailed(
                        path,
                        &retry_payload,
                        UPSTREAM_MAX_RESPONSE_BYTES,
                        opts.deadline,
                    )
                    .map_err(UpstreamReadError::into_draw_error)?;
                match extract_chat_text(&retry_val) {
                    ExtractedText::Ok(text) => return Ok(text),
                    ExtractedText::Empty {
                        length_truncated: true,
                        has_reasoning: true,
                    } => {
                        return Err(DrawAiError::new(
                            DrawAiErrorCode::DrawAiInvalidOutput,
                            opts.truncated_message,
                        ));
                    }
                    ExtractedText::Empty { .. } => {
                        return Err(DrawAiError::new(
                            DrawAiErrorCode::DrawAiInvalidOutput,
                            opts.empty_message,
                        ));
                    }
                }
            }
            let message = if length_truncated && has_reasoning {
                opts.truncated_message
            } else {
                opts.empty_message
            };
            Err(DrawAiError::new(
                DrawAiErrorCode::DrawAiInvalidOutput,
                message,
            ))
        }
    }
}
