//! 画板文本模型调用辅助（服务于 `/api/draw/ai-parse-instruction` 与 `SimpleSvg`）。
//! 遵循域隔离约束，不依赖 `moss-voice-providers`；统一处理已知平台关思考参数、
//! `max_completion_tokens` 切换、数组形式 `content`、`<think>` 剥离、隐藏推理统计与共享截止时间。

use super::{
    DrawAiError, DrawAiErrorCode, UPSTREAM_MAX_RESPONSE_BYTES, Upstream, UpstreamReadError,
    upstream_status_message,
};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const THINK_OPEN: &str = "<think>";
const THINK_CLOSE: &str = "</think>";
const LENGTH_RETRY_TOKENS: u32 = 2048;
const LENGTH_RETRY_MIN_REMAINING: Duration = Duration::from_secs(4);

fn is_alibaba_compat_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "dashscope.aliyuncs.com"
        || lower == "dashscope-intl.aliyuncs.com"
        || lower == "qianwenaiapi.com"
        || lower.ends_with(".qianwenaiapi.com")
        || lower == "qwencloudapi.com"
        || lower.ends_with(".qwencloudapi.com")
        || lower == "maas.aliyuncs.com"
        || lower.ends_with(".maas.aliyuncs.com")
}

fn cache_key(url: &str, model: &str) -> String {
    format!("{}|{}", url.trim().trim_end_matches('/'), model.trim())
}

fn thinking_unsupported() -> &'static Mutex<HashSet<String>> {
    static SET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(Default::default)
}

fn max_completion_required() -> &'static Mutex<HashSet<String>> {
    static SET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(Default::default)
}

fn mark_cached(cache: &Mutex<HashSet<String>>, key: String) {
    if let Ok(mut set) = cache.lock() {
        if set.len() >= 256 && !set.contains(&key) {
            set.clear();
        }
        set.insert(key);
    }
}

pub(super) fn thinking_off_params(
    url: &str,
    model: &str,
) -> Option<serde_json::Map<String, Value>> {
    let key = cache_key(url, model);
    if thinking_unsupported()
        .lock()
        .is_ok_and(|set| set.contains(&key))
    {
        return None;
    }
    let host = reqwest::Url::parse(url.trim())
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

pub(super) fn prefers_max_completion_tokens(url: &str, model: &str) -> bool {
    let key = cache_key(url, model);
    if max_completion_required()
        .lock()
        .is_ok_and(|set| set.contains(&key))
    {
        return true;
    }
    let Some(host) = reqwest::Url::parse(url.trim())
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

pub(super) fn error_rejects_max_tokens(body: &str) -> bool {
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

pub(super) fn error_rejects_thinking_param(body: &str) -> bool {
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

/// 在字符串中按 ASCII 大小写不敏感查找纯 ASCII 标签，返回字节偏移（必落在 UTF-8 字符边界）。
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

/// 剥离 `<think>...</think>`（ASCII 大小写不敏感，含未闭合 `<think>` 截断段）；返回 `(剥离后文本, 是否出现过 think 标签)`。
pub(super) fn strip_think_tags(raw: &str) -> (String, bool) {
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

fn choice_has_reasoning(choice: Option<&Value>, root: &Value) -> bool {
    if let Some(message) = choice.and_then(|c| c.get("message")) {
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
    let mut extra = thinking_off_params(&target_url, opts.model);
    let mut use_max_completion =
        opts.max_tokens.is_some() && prefers_max_completion_tokens(&target_url, opts.model);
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
            let key = cache_key(&target_url, opts.model);
            if mark_thinking_on_valid {
                mark_cached(thinking_unsupported(), key.clone());
            }
            if mark_max_completion_on_valid {
                mark_cached(max_completion_required(), key);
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
