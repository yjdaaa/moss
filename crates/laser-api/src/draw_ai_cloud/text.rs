//! 画板文本模型调用辅助（服务于 `/api/draw/ai-parse-instruction` 与 `SimpleSvg`）。
//! 复用 Rank 0 `moss-ai-protocol::dialect` 统一处理已知平台关思考参数、
//! `max_completion_tokens` 切换、五维防投毒能力缓存、`<think>` 剥离与隐藏推理统计；
//! 画板侧仍独立坚守硬上限 2 次发送与共享截止时间。

use super::async_upstream::{
    AsyncDrawTarget, AsyncReadError, post_json_async, post_json_probe_with_status, text_chat_url,
};
use super::{DrawAiError, DrawAiErrorCode, UPSTREAM_MAX_RESPONSE_BYTES, upstream_status_message};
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

fn draw_cache_key(
    protocol: ProviderProtocolFamily,
    target_url: &str,
    model: &str,
    credential_fingerprint: u64,
) -> DialectCacheKey {
    DialectCacheKey::new(
        protocol,
        target_url,
        model,
        CacheRequestMode::DrawText,
        credential_fingerprint,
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
    pub max_attempts: u8,
    pub empty_message: &'a str,
    pub truncated_message: &'a str,
    pub deadline: Instant,
}

struct ChatTextAttemptOutcome {
    result: Result<String, DrawAiError>,
    attempts_used: u8,
    failover_eligible: bool,
}

/// 异步发送一次画板文本模型请求：共享总截止时间、总发送上限 `opts.max_attempts`（至多 2 次），可被 `tokio::select!` 立即中断；
/// 仅在明确参数被拒且重试拿到有效正文后更新能力缓存，绝不把无关 400 或 HTTP 200 内嵌错写进缓存。
async fn chat_text_attempt_async(
    target: &AsyncDrawTarget,
    opts: ChatTextOptions<'_>,
) -> ChatTextAttemptOutcome {
    let target_url = text_chat_url(target.protocol, &target.base_url);
    let key = draw_cache_key(
        target.protocol,
        &target_url,
        opts.model,
        target.credential_fingerprint,
    );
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
    let value = match post_json_async(
        target,
        &target_url,
        &payload,
        UPSTREAM_MAX_RESPONSE_BYTES,
        opts.deadline,
    )
    .await
    {
        Ok(value) => value,
        Err(err @ AsyncReadError::Fatal(_)) => {
            return ChatTextAttemptOutcome {
                result: Err(err.into_draw_error()),
                attempts_used: attempts,
                failover_eligible: false,
            };
        }
        Err(err @ AsyncReadError::TransportFailover(_)) => {
            return ChatTextAttemptOutcome {
                result: Err(err.into_draw_error()),
                attempts_used: attempts,
                failover_eligible: true,
            };
        }
        Err(AsyncReadError::HttpStatus { status, body }) => {
            if (status == 400 || status == 422) && opts.max_attempts >= 2 {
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
                    match post_json_async(
                        target,
                        &target_url,
                        &retry_payload,
                        UPSTREAM_MAX_RESPONSE_BYTES,
                        opts.deadline,
                    )
                    .await
                    {
                        Ok(v) => v,
                        Err(err) => {
                            return ChatTextAttemptOutcome {
                                result: Err(err.into_draw_error()),
                                attempts_used: attempts,
                                failover_eligible: false,
                            };
                        }
                    }
                } else {
                    return ChatTextAttemptOutcome {
                        result: Err(DrawAiError::new(
                            DrawAiErrorCode::DrawAiUpstreamFailed,
                            upstream_status_message(status),
                        )),
                        attempts_used: attempts,
                        failover_eligible: false,
                    };
                }
            } else {
                let eligible = moss_ai_protocol::error::UpstreamError::is_transient_status(status);
                return ChatTextAttemptOutcome {
                    result: Err(DrawAiError::new(
                        DrawAiErrorCode::DrawAiUpstreamFailed,
                        upstream_status_message(status),
                    )),
                    attempts_used: attempts,
                    failover_eligible: eligible,
                };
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
            ChatTextAttemptOutcome {
                result: Ok(text),
                attempts_used: attempts,
                failover_eligible: false,
            }
        }
        ExtractedText::Empty {
            length_truncated,
            has_reasoning,
        } => {
            if opts.allow_length_retry
                && opts.max_attempts >= 2
                && attempts == 1
                && length_truncated
                && has_reasoning
                && opts
                    .deadline
                    .checked_duration_since(Instant::now())
                    .is_some_and(|rem| rem >= LENGTH_RETRY_MIN_REMAINING)
            {
                attempts = 2;
                let retry_payload = build_chat_payload(
                    opts.model,
                    &opts.messages,
                    extra.as_ref(),
                    Some(LENGTH_RETRY_TOKENS),
                    use_max_completion,
                );
                let retry_val = match post_json_async(
                    target,
                    &target_url,
                    &retry_payload,
                    UPSTREAM_MAX_RESPONSE_BYTES,
                    opts.deadline,
                )
                .await
                {
                    Ok(v) => v,
                    Err(err) => {
                        return ChatTextAttemptOutcome {
                            result: Err(err.into_draw_error()),
                            attempts_used: attempts,
                            failover_eligible: false,
                        };
                    }
                };
                match extract_chat_text(&retry_val) {
                    ExtractedText::Ok(text) => {
                        return ChatTextAttemptOutcome {
                            result: Ok(text),
                            attempts_used: attempts,
                            failover_eligible: false,
                        };
                    }
                    ExtractedText::Empty {
                        length_truncated: true,
                        has_reasoning: true,
                    } => {
                        return ChatTextAttemptOutcome {
                            result: Err(DrawAiError::new(
                                DrawAiErrorCode::DrawAiInvalidOutput,
                                opts.truncated_message,
                            )),
                            attempts_used: attempts,
                            failover_eligible: false,
                        };
                    }
                    ExtractedText::Empty { .. } => {
                        return ChatTextAttemptOutcome {
                            result: Err(DrawAiError::new(
                                DrawAiErrorCode::DrawAiInvalidOutput,
                                opts.empty_message,
                            )),
                            attempts_used: attempts,
                            failover_eligible: false,
                        };
                    }
                }
            }
            let message = if length_truncated && has_reasoning {
                opts.truncated_message
            } else {
                opts.empty_message
            };
            ChatTextAttemptOutcome {
                result: Err(DrawAiError::new(
                    DrawAiErrorCode::DrawAiInvalidOutput,
                    message,
                )),
                attempts_used: attempts,
                failover_eligible: false,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_single_draw_text_target(
    target: &AsyncDrawTarget,
    system_prompt: &str,
    user_prompt: &str,
    max_tokens: Option<u32>,
    allow_length_retry: bool,
    max_attempts: u8,
    empty_message: &str,
    truncated_message: &str,
    deadline: Instant,
) -> ChatTextAttemptOutcome {
    match target.protocol {
        ProviderProtocolFamily::GeminiNative => {
            let (result, failover_eligible) = super::async_upstream::execute_gemini_text_outcome(
                target,
                Some(system_prompt),
                user_prompt,
                max_tokens,
                deadline,
            )
            .await;
            ChatTextAttemptOutcome {
                result,
                attempts_used: 1,
                failover_eligible,
            }
        }
        ProviderProtocolFamily::TypeSafe => ChatTextAttemptOutcome {
            result: Err(DrawAiError::new(
                DrawAiErrorCode::InvalidSettings,
                "TypeSafe 官方直连仅用于 Jev 决策槽位，不支持画板文本或指令解析",
            )),
            attempts_used: 0,
            failover_eligible: false,
        },
        ProviderProtocolFamily::DoubaoWs
        | ProviderProtocolFamily::EdgeTts
        | ProviderProtocolFamily::GptSovits
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::FishAudio
        | ProviderProtocolFamily::ElevenLabs
        | ProviderProtocolFamily::AssemblyAi => ChatTextAttemptOutcome {
            result: Err(DrawAiError::new(
                DrawAiErrorCode::InvalidSettings,
                "专用语音协议仅用于内置语音识别或合成槽位，不支持画板文本或指令解析",
            )),
            attempts_used: 0,
            failover_eligible: false,
        },
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::LocalGateway => {
            chat_text_attempt_async(
                target,
                ChatTextOptions {
                    model: &target.model,
                    messages: json!([
                        {"role": "system", "content": system_prompt},
                        {"role": "user", "content": user_prompt},
                    ]),
                    max_tokens,
                    allow_length_retry,
                    max_attempts,
                    empty_message,
                    truncated_message,
                    deadline,
                },
            )
            .await
        }
    }
}

/// Phase 4 / PR-11：`draw_text` 单层主备执行入口（`simple_svg` 与 `ai-parse-instruction` 共用）。
/// 返回 `(content, actual_model)`；硬约束：
/// - 主槽与备用槽**严格共享 2 次总发送上限与同一 `deadline`**（若主槽已因切参或推理重试耗尽 2 次，备用请求严格 0 次）；
/// - 仅在建连失败 / 429 / 5xx / 尚有剩余时间预算的瞬态超时时切备 1 次；确定性 4xx（400/401/402/403/404/422）与 HTTP 200 内嵌错绝不切备。
#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_draw_text_with_fallback_async(
    primary: &AsyncDrawTarget,
    fallback: Option<&AsyncDrawTarget>,
    system_prompt: &str,
    user_prompt: &str,
    max_tokens: Option<u32>,
    allow_length_retry: bool,
    empty_message: &str,
    truncated_message: &str,
    deadline: Instant,
) -> Result<(String, String), DrawAiError> {
    let primary_out = run_single_draw_text_target(
        primary,
        system_prompt,
        user_prompt,
        max_tokens,
        allow_length_retry,
        2,
        empty_message,
        truncated_message,
        deadline,
    )
    .await;
    if let Ok(text) = primary_out.result {
        return Ok((text, primary.model.clone()));
    }
    let Some(fb) = fallback else {
        return primary_out.result.map(|text| (text, primary.model.clone()));
    };
    let has_remaining_budget = deadline
        .checked_duration_since(Instant::now())
        .is_some_and(|d| !d.is_zero());
    if !primary_out.failover_eligible || primary_out.attempts_used >= 2 || !has_remaining_budget {
        return primary_out.result.map(|text| (text, primary.model.clone()));
    }
    // 剩余预算最多只允许 1 次备用尝试（总计 1 主 + 1 备 = 2 次，绝不出现第 3 次外发）
    run_single_draw_text_target(
        fb,
        system_prompt,
        user_prompt,
        max_tokens,
        allow_length_retry,
        1,
        empty_message,
        truncated_message,
        deadline,
    )
    .await
    .result
    .map(|text| (text, fb.model.clone()))
}

/// 槽位「测试这个模型」的文本探针结果。思考占满输出仍算接通，由调用方加预警。
#[derive(Debug)]
pub(crate) enum TextProbeClass {
    Content,
    ReasoningOnly,
}

const TEXT_PROBE_PROMPT: &str = "请只回复 OK";
const TEXT_PROBE_MAX_TOKENS: u32 = 512;

pub(crate) fn draw_text_probe_request_url(
    protocol: ProviderProtocolFamily,
    base_url: &str,
    model: &str,
) -> Result<String, String> {
    match protocol {
        ProviderProtocolFamily::GeminiNative => {
            moss_ai_protocol::image_gemini::gemini_generate_content_url(base_url, model)
        }
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::LocalGateway => Ok(text_chat_url(protocol, base_url)),
        ProviderProtocolFamily::TypeSafe
        | ProviderProtocolFamily::DoubaoWs
        | ProviderProtocolFamily::EdgeTts
        | ProviderProtocolFamily::GptSovits
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::FishAudio
        | ProviderProtocolFamily::ElevenLabs
        | ProviderProtocolFamily::AssemblyAi => Err("当前协议不支持画板文本测模型".into()),
    }
}

fn classify_extracted(extracted: ExtractedText) -> Result<TextProbeClass, DrawAiError> {
    match extracted {
        ExtractedText::Ok(_) => Ok(TextProbeClass::Content),
        ExtractedText::Empty {
            has_reasoning: true,
            ..
        } => Ok(TextProbeClass::ReasoningOnly),
        ExtractedText::Empty { .. } => Err(DrawAiError::new(
            DrawAiErrorCode::DrawAiInvalidOutput,
            "模型没有返回可用内容",
        )),
    }
}

fn gemini_probe_finish_reason(value: &Value) -> Option<&str> {
    value
        .pointer("/candidates/0/finishReason")
        .or_else(|| value.pointer("/candidates/0/finish_reason"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
}

fn gemini_visible_text(value: &Value) -> String {
    let Some(parts) = value
        .pointer("/candidates/0/content/parts")
        .and_then(Value::as_array)
    else {
        return String::new();
    };
    let mut visible = String::new();
    for part in parts {
        if part.get("thought").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let chunk = part.get("text").and_then(Value::as_str).unwrap_or("");
        if chunk.trim().is_empty() {
            continue;
        }
        if !visible.is_empty() {
            visible.push('\n');
        }
        visible.push_str(chunk);
    }
    visible
}

fn gemini_finish_blocks_probe(reason: &str) -> bool {
    let upper = reason.trim().to_ascii_uppercase();
    !matches!(
        upper.as_str(),
        "STOP" | "FINISH_REASON_UNSPECIFIED" | "MAX_TOKENS"
    )
}

/// 安全/引用/禁止等内容拦截沿用生图与文本提取的终止原因文案，不能改写成「思考占满」。
fn gemini_probe_termination_error(value: &Value) -> DrawAiError {
    let message = match moss_ai_protocol::image_gemini::extract_gemini_text(value) {
        Err(message) => message,
        Ok(_) => "Gemini 未正常完成生成，请调整描述或稍后重试".to_owned(),
    };
    DrawAiError::new(DrawAiErrorCode::DrawAiUpstreamFailed, message)
}

fn classify_gemini_probe(value: &Value) -> Result<TextProbeClass, DrawAiError> {
    if moss_ai_protocol::dialect::has_embedded_upstream_error(value) {
        return Err(DrawAiError::new(
            DrawAiErrorCode::DrawAiUpstreamFailed,
            "模型服务返回了错误信息（请检查密钥、模型名或描述）",
        ));
    }
    if let Some(block) = value
        .pointer("/promptFeedback/blockReason")
        .or_else(|| value.pointer("/prompt_feedback/block_reason"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("BLOCK_REASON_UNSPECIFIED"))
    {
        return Err(DrawAiError::new(
            DrawAiErrorCode::DrawAiUpstreamFailed,
            format!("Gemini 未正常完成生成（{block}）"),
        ));
    }
    let thoughts = value
        .pointer("/usageMetadata/thoughtsTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let finish = gemini_probe_finish_reason(value);
    let visible = gemini_visible_text(value);
    let max_tokens = finish.is_some_and(|reason| reason.eq_ignore_ascii_case("MAX_TOKENS"));
    // 只有输出被思考占满（MAX_TOKENS、无可见正文、thoughtsTokenCount > 0）才算接通。
    if max_tokens && visible.trim().is_empty() && thoughts > 0 {
        return Ok(TextProbeClass::ReasoningOnly);
    }
    if (max_tokens && visible.trim().is_empty()) || finish.is_some_and(gemini_finish_blocks_probe) {
        return Err(gemini_probe_termination_error(value));
    }
    if !visible.trim().is_empty() {
        return Ok(TextProbeClass::Content);
    }
    Err(DrawAiError::new(
        DrawAiErrorCode::DrawAiInvalidOutput,
        "模型没有返回可用内容",
    ))
}

async fn post_probe_payload(
    target: &AsyncDrawTarget,
    url: &str,
    payload: &Value,
    deadline: Instant,
) -> Result<(u16, Value), AsyncReadError> {
    post_json_probe_with_status(target, url, payload, UPSTREAM_MAX_RESPONSE_BYTES, deadline).await
}

/// 画板文本真测：极简提示词、`max_tokens`/`max_completion_tokens = 512`，返回真实 `(http_status, TextProbeClass)`。
/// 只有 400/422 明确拒绝参数时才改参重发 1 次；超时、断连、429 与 5xx 不重发。
pub(crate) async fn probe_draw_text_model(
    target: &AsyncDrawTarget,
    deadline: Instant,
) -> Result<(u16, TextProbeClass), DrawAiError> {
    match target.protocol {
        ProviderProtocolFamily::GeminiNative => {
            let url = draw_text_probe_request_url(target.protocol, &target.base_url, &target.model)
                .map_err(|msg| DrawAiError::new(DrawAiErrorCode::InvalidSettings, msg))?;
            let payload = moss_ai_protocol::image_gemini::build_gemini_text_request(
                None,
                TEXT_PROBE_PROMPT,
                Some(TEXT_PROBE_MAX_TOKENS),
            );
            match post_probe_payload(target, &url, &payload, deadline).await {
                Ok((status, value)) => Ok((status, classify_gemini_probe(&value)?)),
                Err(err) => Err(err.into_draw_error()),
            }
        }
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::LocalGateway => probe_chat_text(target, deadline).await,
        ProviderProtocolFamily::TypeSafe
        | ProviderProtocolFamily::DoubaoWs
        | ProviderProtocolFamily::EdgeTts
        | ProviderProtocolFamily::GptSovits
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::FishAudio
        | ProviderProtocolFamily::ElevenLabs
        | ProviderProtocolFamily::AssemblyAi => Err(DrawAiError::new(
            DrawAiErrorCode::InvalidSettings,
            "当前协议不支持画板文本测模型",
        )),
    }
}

async fn probe_chat_text(
    target: &AsyncDrawTarget,
    deadline: Instant,
) -> Result<(u16, TextProbeClass), DrawAiError> {
    let target_url = text_chat_url(target.protocol, &target.base_url);
    let key = draw_cache_key(
        target.protocol,
        &target_url,
        &target.model,
        target.credential_fingerprint,
    );
    let mut extra = dialect_cache().thinking_off_params(&key, &target_url, &target.model);
    let mut use_max_completion =
        dialect_cache().prefers_max_completion_tokens(&key, &target_url, &target.model);
    let messages = json!([{ "role": "user", "content": TEXT_PROBE_PROMPT }]);
    let payload = build_chat_payload(
        &target.model,
        &messages,
        extra.as_ref(),
        Some(TEXT_PROBE_MAX_TOKENS),
        use_max_completion,
    );
    let (http_status, value) =
        match post_probe_payload(target, &target_url, &payload, deadline).await {
            Ok(pair) => pair,
            Err(AsyncReadError::HttpStatus { status, body })
                if (status == 400 || status == 422)
                    && (error_rejects_max_tokens(&body) || error_rejects_thinking_param(&body)) =>
            {
                let switch_max = !use_max_completion && error_rejects_max_tokens(&body);
                let drop_thinking = extra.is_some() && error_rejects_thinking_param(&body);
                if !switch_max && !drop_thinking {
                    return Err(DrawAiError::new(
                        DrawAiErrorCode::DrawAiUpstreamFailed,
                        upstream_status_message(status),
                    ));
                }
                if switch_max {
                    use_max_completion = true;
                }
                if drop_thinking {
                    extra = None;
                }
                let retry_payload = build_chat_payload(
                    &target.model,
                    &messages,
                    extra.as_ref(),
                    Some(TEXT_PROBE_MAX_TOKENS),
                    use_max_completion,
                );
                match post_probe_payload(target, &target_url, &retry_payload, deadline).await {
                    Ok(pair) => pair,
                    Err(err) => return Err(err.into_draw_error()),
                }
            }
            Err(err) => return Err(err.into_draw_error()),
        };
    Ok((http_status, classify_extracted(extract_chat_text(&value))?))
}
