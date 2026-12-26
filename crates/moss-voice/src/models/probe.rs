use super::http::{ReadStreamError, io_error_is_timeout, read_limited_bytes_structured};
use super::*;

pub(super) fn chat_completions_payload(value: &serde_json::Value) -> &serde_json::Value {
    if value.get("choices").is_some() {
        value
    } else if let Some(inner) = value
        .get("data")
        .filter(|inner| inner.get("choices").is_some())
    {
        inner
    } else {
        value
    }
}

fn probe_prefers_max_completion_tokens(url: &str, model: &str) -> bool {
    moss_ai_protocol::dialect::prefers_max_completion_tokens_pure(url, model)
}

fn probe_error_rejects_max_tokens(body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(body);
    moss_ai_protocol::dialect::error_rejects_max_tokens(&text)
}

/// 用一个最小测试工具定义流式请求大模型，收到首个 `tool_calls` 分片即判定成功并断开（对齐 magpie 探针）。
pub fn llm_request_body(model: &str) -> serde_json::Value {
    llm_request_body_with_tokens(model, false)
}

fn llm_request_body_with_tokens(model: &str, use_max_completion_tokens: bool) -> serde_json::Value {
    llm_probe_body(model, use_max_completion_tokens, None)
}

pub(super) fn llm_probe_body(
    model: &str,
    use_max_completion_tokens: bool,
    extra: Option<&serde_json::Map<String, serde_json::Value>>,
) -> serde_json::Value {
    let mut body = serde_json::json!({
        "model": model,
        "messages": [
            {"role": "system", "content": "你是连接测试助手。收到消息后立即调用 get_time 工具，禁止思考或直接回答。"},
            {"role": "user", "content": "现在几点？请调用工具查询。"}
        ],
        "tools": [{
            "type": "function",
            "function": {
                "name": "get_time",
                "description": "查询当前时间",
                "parameters": {"type": "object", "properties": {}, "required": []}
            }
        }],
        "tool_choice": "auto",
        "stream": true
    });
    if let Some(obj) = body.as_object_mut() {
        let key = if use_max_completion_tokens {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        obj.insert(key.into(), serde_json::json!(512));
        if let Some(extra) = extra {
            for (key, value) in extra {
                obj.insert(key.clone(), value.clone());
            }
        }
    }
    body
}

fn note_choice_text(stats: &mut ProbeStats, value: &serde_json::Value, now: u64) {
    let (reasoning, content) = chunk_texts(value);
    let (visible, saw_think) = moss_ai_protocol::dialect::strip_think_tags(&content);
    if reasoning || saw_think {
        stats.first_reasoning_ms.get_or_insert(now);
        stats.last_reasoning_ms = Some(now);
    }
    stats.answer_chars = visible.chars().filter(|ch| !ch.is_whitespace()).count();
}

/// 大模型探针的分段计时（毫秒，自发出请求起算；2026-11-08 n73）：分清慢在网络 / 排队还是模型思考。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct ProbeStats {
    /// 收到响应头
    headers_ms: Option<u64>,
    /// 第一段推理内容（`reasoning_content` / `reasoning` / `<think>`）
    first_reasoning_ms: Option<u64>,
    /// 最后一段推理内容
    last_reasoning_ms: Option<u64>,
    /// 收到工具调用
    tool_call_ms: Option<u64>,
    /// 剥离思考段后的非空白正文字符数（用于区分空 delta 与有效文字回复，防投毒能力缓存）
    answer_chars: usize,
}

/// 模型只回文字、不调工具时，正文累计到这么多字就判定，不等整段回答结束。
pub(super) const TEXT_WITHOUT_TOOL_LIMIT: usize = 60;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum LlmProbeOutcome {
    ToolCall,
    MessageWithoutToolCall,
    InvalidFormat,
    NotJson,
    StreamError(String),
}

pub(super) fn inspect_llm_chunk(
    value: &serde_json::Value,
    secret: Option<&str>,
) -> (bool, bool, Option<String>) {
    let payload = chat_completions_payload(value);
    if value.get("type").and_then(serde_json::Value::as_str) == Some("error")
        || value
            .get("error")
            .is_some_and(|err| !err.is_null() && err.as_bool() != Some(false))
        || payload
            .get("error")
            .is_some_and(|err| !err.is_null() && err.as_bool() != Some(false))
        || moss_ai_protocol::dialect::has_embedded_upstream_error(value)
    {
        let raw = serde_json::to_vec(value).unwrap_or_default();
        let hint = error_hint(&raw, secret);
        return (
            false,
            false,
            Some(if hint.is_empty() {
                "流式响应返回错误".into()
            } else {
                hint
            }),
        );
    }
    let Some(choice) = payload.get("choices").and_then(|choices| choices.get(0)) else {
        return (false, false, None);
    };
    let Some(node) = choice.get("delta").or_else(|| choice.get("message")) else {
        return (false, false, None);
    };
    let has_tool_call = node
        .get("tool_calls")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|calls| !calls.is_empty());
    (has_tool_call, true, None)
}

/// 一个流式分片里的推理文字与正文文字（`<think>` 包裹的正文按推理算）。
pub(super) fn chunk_texts(value: &serde_json::Value) -> (bool, String) {
    let payload = chat_completions_payload(value);
    let Some(node) = payload
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("delta").or_else(|| choice.get("message")))
    else {
        return (false, String::new());
    };
    let text = |key: &str| {
        node.get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let reasoning = !text("reasoning_content").is_empty()
        || !text("reasoning").is_empty()
        || node
            .get("reasoning_details")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|items| !items.is_empty());
    (reasoning, text("content"))
}

fn parse_sse_lines_structured<R: BufRead>(
    mut reader: R,
    secret: Option<&str>,
    started: Instant,
    stats: &mut ProbeStats,
    deadline: Option<Instant>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<LlmProbeOutcome, ReadStreamError> {
    let mut total_bytes: u64 = 0;
    let mut line = String::new();
    let mut saw_sse = false;
    let mut saw_message = false;
    let mut raw_fallback = String::new();
    let mut answer_chars = 0usize;
    let mut in_think_tag = false;
    loop {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire)) {
            return Err(ReadStreamError::Io("测试已取消".to_owned()));
        }
        if deadline.is_some_and(|dl| Instant::now() >= dl) {
            return Err(ReadStreamError::Timeout);
        }
        line.clear();
        let count = reader.read_line(&mut line).map_err(|err| {
            if io_error_is_timeout(&err) || deadline.is_some_and(|dl| Instant::now() >= dl) {
                ReadStreamError::Timeout
            } else {
                ReadStreamError::Io("响应读取失败".to_owned())
            }
        })?;
        if count == 0 {
            break;
        }
        total_bytes += count as u64;
        if total_bytes > MAX_RESPONSE_BYTES {
            return Err(ReadStreamError::Oversize);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') || trimmed.starts_with("event:") {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("data:") {
            saw_sse = true;
            let data = rest.trim();
            if data.is_empty() {
                continue;
            }
            if data == "[DONE]" {
                break;
            }
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(data) {
                let (has_tool_call, saw_choice, err) = inspect_llm_chunk(&value, secret);
                if let Some(err) = err {
                    return Ok(LlmProbeOutcome::StreamError(err));
                }
                let now = started.elapsed().as_millis() as u64;
                if has_tool_call {
                    // 首包见到 tool_calls 立即返回，不再等待后续分片与流结束
                    stats.tool_call_ms = Some(now);
                    return Ok(LlmProbeOutcome::ToolCall);
                }
                let (reasoning, content) = chunk_texts(&value);
                if content.contains("<think>") {
                    in_think_tag = true;
                }
                if reasoning || in_think_tag {
                    stats.first_reasoning_ms.get_or_insert(now);
                    stats.last_reasoning_ms = Some(now);
                } else {
                    let (visible, _) = moss_ai_protocol::dialect::strip_think_tags(&content);
                    answer_chars += visible.chars().filter(|c| !c.is_whitespace()).count();
                }
                if content.contains("</think>") {
                    in_think_tag = false;
                }
                if saw_choice {
                    saw_message = true;
                }
                // 已经在正文里作答却迟迟不调工具：读够几十个字就判定，不等整段回答
                if answer_chars >= TEXT_WITHOUT_TOOL_LIMIT {
                    stats.answer_chars = answer_chars;
                    return Ok(LlmProbeOutcome::MessageWithoutToolCall);
                }
            }
        } else if !saw_sse {
            raw_fallback.push_str(&line);
        }
    }
    if saw_sse {
        stats.answer_chars = answer_chars;
        return Ok(if saw_message {
            LlmProbeOutcome::MessageWithoutToolCall
        } else {
            LlmProbeOutcome::InvalidFormat
        });
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw_fallback.trim()) else {
        return Ok(LlmProbeOutcome::NotJson);
    };
    let (has_tool_call, saw_choice, err) = inspect_llm_chunk(&value, secret);
    if let Some(err) = err {
        Ok(LlmProbeOutcome::StreamError(err))
    } else if has_tool_call {
        Ok(LlmProbeOutcome::ToolCall)
    } else if saw_choice {
        note_choice_text(stats, &value, started.elapsed().as_millis() as u64);
        Ok(LlmProbeOutcome::MessageWithoutToolCall)
    } else {
        Ok(LlmProbeOutcome::InvalidFormat)
    }
}

pub(super) fn probe_llm_response(
    response: reqwest::blocking::Response,
    content_type: &str,
    secret: Option<&str>,
    started: Instant,
    stats: &mut ProbeStats,
) -> Result<LlmProbeOutcome, String> {
    probe_llm_response_structured(response, content_type, secret, started, stats, None, None)
        .map_err(ReadStreamError::into_message)
}

fn probe_llm_response_structured(
    response: reqwest::blocking::Response,
    content_type: &str,
    secret: Option<&str>,
    started: Instant,
    stats: &mut ProbeStats,
    deadline: Option<Instant>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<LlmProbeOutcome, ReadStreamError> {
    if content_type.contains("text/event-stream") {
        return parse_sse_lines_structured(
            BufReader::new(response.take(MAX_RESPONSE_BYTES + 1)),
            secret,
            started,
            stats,
            deadline,
            cancel,
        );
    }
    let bytes = read_limited_bytes_structured(response, MAX_RESPONSE_BYTES, deadline)?;
    let trimmed_ascii = bytes
        .iter()
        .copied()
        .skip_while(|b| b.is_ascii_whitespace())
        .take(5)
        .collect::<Vec<_>>();
    if trimmed_ascii.eq_ignore_ascii_case(b"data:") || trimmed_ascii.starts_with(b"event") {
        return parse_sse_lines_structured(
            BufReader::new(std::io::Cursor::new(bytes)),
            secret,
            started,
            stats,
            deadline,
            cancel,
        );
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Ok(LlmProbeOutcome::NotJson);
    };
    let (has_tool_call, saw_choice, err) = inspect_llm_chunk(&value, secret);
    if let Some(err) = err {
        Ok(LlmProbeOutcome::StreamError(err))
    } else if has_tool_call {
        Ok(LlmProbeOutcome::ToolCall)
    } else if saw_choice {
        note_choice_text(stats, &value, started.elapsed().as_millis() as u64);
        Ok(LlmProbeOutcome::MessageWithoutToolCall)
    } else {
        Ok(LlmProbeOutcome::InvalidFormat)
    }
}

/// 内置的一段短音频（1 秒、16 kHz、16 位单声道的低音量 440 Hz 正弦波 WAV）。
pub fn test_wav() -> Vec<u8> {
    let rate: u32 = 16_000;
    let samples = rate as usize;
    let data_len = (samples * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // 单声道
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for index in 0..samples {
        let t = index as f64 / rate as f64;
        let value = ((t * 440.0 * std::f64::consts::TAU).sin() * 1200.0) as i16;
        wav.extend_from_slice(&value.to_le_bytes());
    }
    wav
}

pub(super) fn with_auth(
    builder: reqwest::blocking::RequestBuilder,
    api_key: &str,
) -> reqwest::blocking::RequestBuilder {
    if api_key.is_empty() {
        builder
    } else {
        builder.bearer_auth(api_key)
    }
}

pub(super) fn with_openai_compat(
    builder: reqwest::blocking::RequestBuilder,
    url: &str,
    api_key: &str,
) -> reqwest::blocking::RequestBuilder {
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

pub(super) fn seconds(ms: u64) -> String {
    format!("{:.1} 秒", ms as f64 / 1000.0)
}

/// 分段计时与思考提示，附在大模型测试结论后面（空串表示没有可说的）。
pub(super) fn llm_timing_text(stats: &ProbeStats, thinking_note: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(ms) = stats.headers_ms {
        parts.push(format!("首次响应 {}", seconds(ms)));
    }
    let thought_ms = match (
        stats.first_reasoning_ms,
        stats.last_reasoning_ms.or(stats.tool_call_ms),
    ) {
        (Some(first), Some(last)) => Some(last.saturating_sub(first)),
        _ => None,
    };
    if let Some(ms) = thought_ms {
        parts.push(format!("先思考约 {}", seconds(ms.max(100))));
    }
    if let Some(ms) = stats.tool_call_ms {
        parts.push(format!("工具调用 {}", seconds(ms)));
    }
    let mut text = if parts.is_empty() {
        String::new()
    } else {
        format!("；{}", parts.join("，"))
    };
    if thought_ms.is_some() {
        text.push_str(match thinking_note {
            Some("applied") => "。已请求关闭思考，但这个模型仍会先思考（推理专用模型关不掉），每轮对话都要多等这么久，建议换非思考模型",
            _ => "。这是思考型模型，每轮对话都要多等这么久；“对话体验”里的快速回答会对常见服务商自动关闭思考，这家不支持时建议换非思考模型",
        });
    } else if thinking_note == Some("unsupported") {
        text.push_str("。这个服务不认关闭思考参数，已按默认方式测试");
    }
    text
}

/// 执行一次测试连接。密钥只在本函数内使用，返回值不含密钥。
pub fn test_section(resolved: &ResolvedSection) -> TestResult {
    test_section_with(resolved, None)
}

/// 同 [`test_section`]；大模型分区可附带 `thinking_off`（“快速回答”的关闭思考参数，由调用方按服务商给出）。
/// 服务返回 400 / 422 时去掉参数重测一次，结果 `thinking_off = "unsupported"`。
pub fn test_section_with(
    resolved: &ResolvedSection,
    thinking_off: Option<&serde_json::Map<String, serde_json::Value>>,
) -> TestResult {
    let started = Instant::now();
    let section = resolved.section;
    let request_url = match section {
        Section::Llm => format!("{}/chat/completions", resolved.url),
        _ => resolved.url.clone(),
    };
    let finish = |ok: bool, http_status: Option<u16>, detail: String| {
        let detail = if resolved.api_key.is_empty() {
            detail
        } else {
            detail.replace(&resolved.api_key, "***")
        };
        TestResult {
            section,
            ok,
            elapsed_ms: started.elapsed().as_millis() as u64,
            http_status,
            final_url: resolved.url.clone(),
            detail,
            audio_data_url: None,
            thinking_off: None,
        }
    };
    let client = match client_for_url(&request_url) {
        Ok(client) => client,
        Err(detail) => return finish(false, None, detail),
    };
    let use_max_completion = section == Section::Llm
        && probe_prefers_max_completion_tokens(&request_url, &resolved.model);
    let llm_body = |extra: Option<&serde_json::Map<String, serde_json::Value>>,
                    max_completion: bool| {
        let mut body = llm_request_body_with_tokens(&resolved.model, max_completion);
        if let (Some(extra), Some(map)) = (extra, body.as_object_mut()) {
            for (key, value) in extra {
                map.insert(key.clone(), value.clone());
            }
        }
        body
    };
    let thinking_off = if section == Section::Llm {
        thinking_off
    } else {
        None
    };
    let mut thinking_note = thinking_off.map(|_| "applied");
    let request = match section {
        Section::Llm => {
            with_openai_compat(client.post(&request_url), &request_url, &resolved.api_key)
                .json(&llm_body(thinking_off, use_max_completion))
        }
        Section::Asr => {
            return finish(
                false,
                None,
                "语音识别测试已改走正式识别链路，这里不再发请求".into(),
            );
        }
        Section::Tts => {
            with_auth(client.post(&request_url), &resolved.api_key).json(&serde_json::json!({
                "model": resolved.model,
                "input": "你好，我是 MOSS。",
                "voice": resolved.voice,
                "speed": resolved.speed,
                "response_format": "mp3"
            }))
        }
    };
    let deadline = started + TEST_TIMEOUT;
    let remaining_budget = || deadline.checked_duration_since(Instant::now());
    let Some(first_timeout) = remaining_budget() else {
        return finish(
            false,
            None,
            format!("连接超时（{} 秒内没有返回）", TEST_TIMEOUT.as_secs()),
        );
    };
    let mut response = match request.timeout(first_timeout).send() {
        Ok(response) => response,
        Err(error) => return finish(false, None, describe_send_error(&error)),
    };
    if section == Section::Llm && matches!(response.status().as_u16(), 400 | 422) {
        let first_code = response.status().as_u16();
        let err_bytes = match read_limited(response) {
            Ok(bytes) => bytes,
            Err(detail) => return finish(false, Some(first_code), detail),
        };
        let err_text = String::from_utf8_lossy(&err_bytes);
        let switch_max_completion =
            !use_max_completion && probe_error_rejects_max_tokens(&err_bytes);
        // 保留既有去参重试语义（PR-02）：带上关思考参数遇 400/422 均去参重测一次，
        // 但仅当错误体明确拒绝关思考参数且重试收到有效回复时才标记 thinking_off=unsupported。
        let explicit_thinking_reject = thinking_off.is_some()
            && moss_ai_protocol::dialect::error_rejects_thinking_param(&err_text);
        let retry_without_thinking = thinking_off.is_some();
        if switch_max_completion || retry_without_thinking {
            let next_max_completion = use_max_completion || switch_max_completion;
            let next_extra = if retry_without_thinking {
                None
            } else {
                thinking_off
            };
            let Some(retry_timeout) = remaining_budget() else {
                return finish(
                    false,
                    None,
                    format!("连接超时（{} 秒内没有返回）", TEST_TIMEOUT.as_secs()),
                );
            };
            let retry =
                with_openai_compat(client.post(&request_url), &request_url, &resolved.api_key)
                    .timeout(retry_timeout)
                    .json(&llm_body(next_extra, next_max_completion))
                    .send();
            response = match retry {
                Ok(response) => response,
                Err(error) => return finish(false, None, describe_send_error(&error)),
            };
            if next_extra.is_none() && explicit_thinking_reject {
                if response.status().is_success() {
                    thinking_note = Some("unsupported");
                } else {
                    thinking_note = None;
                }
            } else {
                thinking_note = None;
            }
        } else {
            let mut detail = http_error_detail_for_url(
                first_code,
                &err_bytes,
                Some(&resolved.api_key),
                Some(&request_url),
            );
            if resolved
                .model
                .eq_ignore_ascii_case("decision-model-preview")
            {
                detail.push_str("（decision-model-preview 为千问 System One 路由模型，不能作为对话大模型，请改选 qwen3.8-flash、qwen3.7-plus 等对话模型）");
            }
            return finish(false, Some(first_code), detail);
        }
    }
    let headers_ms = started.elapsed().as_millis() as u64;
    let status = response.status();
    let code = status.as_u16();
    if status.is_redirection() {
        return finish(
            false,
            Some(code),
            format!("服务器返回重定向（HTTP {code}），按规则不跟随，请填写最终地址"),
        );
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !status.is_success() {
        let bytes = match read_limited(response) {
            Ok(bytes) => bytes,
            Err(detail) => return finish(false, Some(code), detail),
        };
        let mut detail =
            http_error_detail_for_url(code, &bytes, Some(&resolved.api_key), Some(&request_url));
        if section == Section::Llm
            && resolved
                .model
                .eq_ignore_ascii_case("decision-model-preview")
        {
            detail.push_str("（decision-model-preview 为千问 System One 路由模型，不能作为对话大模型，请改选 qwen3.8-flash、qwen3.7-plus 等对话模型）");
        }
        return finish(false, Some(code), detail);
    }
    if section == Section::Llm {
        let mut stats = ProbeStats {
            headers_ms: Some(headers_ms),
            ..ProbeStats::default()
        };
        let outcome = probe_llm_response(
            response,
            &content_type,
            Some(&resolved.api_key),
            started,
            &mut stats,
        );
        let valid_reply = matches!(outcome, Ok(LlmProbeOutcome::ToolCall))
            || (matches!(outcome, Ok(LlmProbeOutcome::MessageWithoutToolCall))
                && stats.answer_chars > 0);
        // 仅在重试收到有效工具调用或非空可见正文时才标记 thinking_off=unsupported，防止空 delta / HTTP 200 报错污染全局缓存
        let effective_thinking_note = if valid_reply { thinking_note } else { None };
        let timing = llm_timing_text(&stats, effective_thinking_note);
        let mut result = match outcome {
            Ok(LlmProbeOutcome::ToolCall) => finish(
                true,
                Some(code),
                format!("连接成功，模型返回了工具调用（tool_calls）{timing}"),
            ),
            Ok(LlmProbeOutcome::MessageWithoutToolCall) => finish(
                false,
                Some(code),
                format!(
                    "连接成功，但模型没有返回工具调用；MOSS 的工具需要支持函数调用的模型{timing}"
                ),
            ),
            Ok(LlmProbeOutcome::StreamError(err)) => {
                finish(false, Some(code), format!("模型流式响应报错：{err}"))
            }
            Ok(LlmProbeOutcome::InvalidFormat) => {
                finish(false, Some(code), "返回格式不是 chat/completions".into())
            }
            Ok(LlmProbeOutcome::NotJson) => finish(
                false,
                Some(code),
                "返回的不是 JSON（地址可能不是 OpenAI 兼容接口）".into(),
            ),
            Err(detail) => finish(false, Some(code), detail),
        };
        result.thinking_off = effective_thinking_note.map(str::to_owned);
        return result;
    }
    let bytes = match read_limited(response) {
        Ok(bytes) => bytes,
        Err(detail) => return finish(false, Some(code), detail),
    };
    match section {
        Section::Llm => unreachable!(),
        Section::Asr => finish(
            false,
            Some(code),
            "语音识别测试已改走正式识别链路，这里不再发请求".into(),
        ),
        Section::Tts => {
            let looks_json = content_type.contains("json") || bytes.first() == Some(&b'{');
            if bytes.is_empty() || looks_json {
                finish(
                    false,
                    Some(code),
                    "没有返回音频数据（地址可能不是 /audio/speech）".into(),
                )
            } else {
                let mut res = finish(
                    true,
                    Some(code),
                    format!("连接成功，合成了 {} 字节音频", bytes.len()),
                );
                res.audio_data_url = Some(audio_data_url(&bytes, &content_type));
                res
            }
        }
    }
}

/// 槽位真测的大模型结果。只回正文也算通过，并在 `warning` 里说明没调到工具。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmSlotProbeOutcome {
    pub http_status: Option<u16>,
    pub elapsed_ms: u64,
    pub headers_ms: Option<u64>,
    pub first_reasoning_ms: Option<u64>,
    pub tool_call_ms: Option<u64>,
    pub message: String,
    pub warning: Option<String>,
}

/// 大模型槽位探针的结构化错误类型（避免调用方靠匹配中文文案归类）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmSlotProbeErrorKind {
    HttpStatus,
    Timeout,
    Connectivity,
    Application,
    Setting,
    Cancelled,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmSlotProbeFailure {
    pub http_status: Option<u16>,
    pub kind: LlmSlotProbeErrorKind,
    pub message: String,
}

const LLM_SLOT_NO_TOOL_WARNING: &str = "能聊天，但未触发工具调用，可能不支持或不稳定使用工具";
const LLM_SLOT_REASONING_WARNING: &str = "通了，但思考占满输出（日常建议换轻量非思考模型）";

/// 语音对话槽真测：流式对话加一个查时间工具，输出上限 512，并带上日常「关闭思考」参数。
/// 超时、429 和 5xx 不重发。只有 400/422 明确拒绝 `max_tokens` 或关思考参数时，改参再发一次。
pub fn probe_llm_slot(
    url: &str,
    api_key: &str,
    model: &str,
    timeout: Duration,
    connect_timeout: Duration,
) -> Result<LlmSlotProbeOutcome, (Option<u16>, String)> {
    probe_llm_slot_structured(url, api_key, model, timeout, connect_timeout)
        .map_err(|err| (err.http_status, err.message))
}

/// 同 [`probe_llm_slot`]，但失败时返回结构化错误类别，供调试接口按状态码与传输类型归类。
pub fn probe_llm_slot_structured(
    url: &str,
    api_key: &str,
    model: &str,
    timeout: Duration,
    connect_timeout: Duration,
) -> Result<LlmSlotProbeOutcome, LlmSlotProbeFailure> {
    probe_llm_slot_structured_cancellable(url, api_key, model, timeout, connect_timeout, None)
}

/// 支持取消检查的对话槽真测：在发起请求前、400/422 改参重试前及 SSE 读流期间检查 `cancel`，已取消立即停止不再发第二次请求。
pub fn probe_llm_slot_structured_cancellable(
    url: &str,
    api_key: &str,
    model: &str,
    timeout: Duration,
    connect_timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<LlmSlotProbeOutcome, LlmSlotProbeFailure> {
    let is_cancelled = || cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire));
    let started = Instant::now();
    let scrub = |text: String| {
        if api_key.is_empty() {
            text
        } else {
            text.replace(api_key, "***")
        }
    };
    let fail =
        |http_status: Option<u16>, kind: LlmSlotProbeErrorKind, msg: String| LlmSlotProbeFailure {
            http_status,
            kind,
            message: scrub(msg),
        };
    if is_cancelled() {
        return Err(fail(
            None,
            LlmSlotProbeErrorKind::Cancelled,
            "测试已取消".into(),
        ));
    }
    let no_proxy = reqwest::Url::parse(url.trim())
        .ok()
        .and_then(|parsed| {
            parsed
                .host_str()
                .map(moss_ai_protocol::ssrf::is_loopback_host)
        })
        .unwrap_or(false);
    let client = blocking_client_with_timeout(no_proxy, connect_timeout, timeout)
        .map_err(|detail| fail(None, LlmSlotProbeErrorKind::Setting, detail))?;
    let deadline = started + timeout;
    let send =
        |body: &serde_json::Value| -> Result<reqwest::blocking::Response, LlmSlotProbeFailure> {
            let Some(budget) = deadline.checked_duration_since(Instant::now()) else {
                return Err(fail(
                    None,
                    LlmSlotProbeErrorKind::Timeout,
                    format!("连接超时（{} 秒内没有返回）", timeout.as_secs()),
                ));
            };
            with_openai_compat(client.post(url), url, api_key)
                .timeout(budget)
                .json(body)
                .send()
                .map_err(|error| {
                    let kind = if error.is_connect() {
                        LlmSlotProbeErrorKind::Connectivity
                    } else if error.is_timeout() {
                        LlmSlotProbeErrorKind::Timeout
                    } else {
                        LlmSlotProbeErrorKind::Connectivity
                    };
                    fail(None, kind, describe_send_error(&error))
                })
        };
    let mut use_max_completion = probe_prefers_max_completion_tokens(url, model);
    let mut thinking = moss_ai_protocol::dialect::thinking_off_params_pure(url, model);
    let mut response = send(&llm_probe_body(
        model,
        use_max_completion,
        thinking.as_ref(),
    ))?;
    if matches!(response.status().as_u16(), 400 | 422) {
        let code = response.status().as_u16();
        let err_bytes = read_limited(response)
            .map_err(|detail| fail(Some(code), LlmSlotProbeErrorKind::HttpStatus, detail))?;
        let err_text = String::from_utf8_lossy(&err_bytes);
        let switch_max = !use_max_completion && probe_error_rejects_max_tokens(&err_bytes);
        let drop_thinking = thinking.is_some()
            && moss_ai_protocol::dialect::error_rejects_thinking_param(&err_text);
        if switch_max || drop_thinking {
            if is_cancelled() {
                return Err(fail(
                    None,
                    LlmSlotProbeErrorKind::Cancelled,
                    "测试已取消".into(),
                ));
            }
            use_max_completion |= switch_max;
            if drop_thinking {
                thinking = None;
            }
            response = send(&llm_probe_body(
                model,
                use_max_completion,
                thinking.as_ref(),
            ))?;
            if matches!(response.status().as_u16(), 400 | 422) {
                let code = response.status().as_u16();
                let err_bytes = read_limited(response).map_err(|detail| {
                    fail(Some(code), LlmSlotProbeErrorKind::HttpStatus, detail)
                })?;
                return Err(fail(
                    Some(code),
                    LlmSlotProbeErrorKind::HttpStatus,
                    http_error_detail_for_url(code, &err_bytes, Some(api_key), Some(url)),
                ));
            }
        } else {
            return Err(fail(
                Some(code),
                LlmSlotProbeErrorKind::HttpStatus,
                http_error_detail_for_url(code, &err_bytes, Some(api_key), Some(url)),
            ));
        }
    }
    let headers_ms = started.elapsed().as_millis() as u64;
    let status = response.status();
    let code = status.as_u16();
    if status.is_redirection() {
        return Err(fail(
            Some(code),
            LlmSlotProbeErrorKind::Setting,
            format!("服务器返回重定向（HTTP {code}），按规则不跟随，请填写最终地址"),
        ));
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !status.is_success() {
        let bytes = read_limited(response)
            .map_err(|detail| fail(Some(code), LlmSlotProbeErrorKind::HttpStatus, detail))?;
        return Err(fail(
            Some(code),
            LlmSlotProbeErrorKind::HttpStatus,
            http_error_detail_for_url(code, &bytes, Some(api_key), Some(url)),
        ));
    }
    let mut stats = ProbeStats {
        headers_ms: Some(headers_ms),
        ..ProbeStats::default()
    };
    let outcome = probe_llm_response_structured(
        response,
        &content_type,
        Some(api_key).filter(|key| !key.is_empty()),
        started,
        &mut stats,
        Some(deadline),
        cancel,
    )
    .map_err(|err| {
        if is_cancelled() {
            return fail(None, LlmSlotProbeErrorKind::Cancelled, "测试已取消".into());
        }
        match err {
            ReadStreamError::Timeout => fail(
                Some(code),
                LlmSlotProbeErrorKind::Timeout,
                err.into_message(),
            ),
            ReadStreamError::Oversize => fail(
                Some(code),
                LlmSlotProbeErrorKind::Application,
                err.into_message(),
            ),
            ReadStreamError::Io(msg) => fail(Some(code), LlmSlotProbeErrorKind::Connectivity, msg),
        }
    })?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    match outcome {
        LlmProbeOutcome::ToolCall => Ok(LlmSlotProbeOutcome {
            http_status: Some(code),
            elapsed_ms,
            headers_ms: stats.headers_ms,
            first_reasoning_ms: stats.first_reasoning_ms,
            tool_call_ms: stats.tool_call_ms,
            message: "模型可用".into(),
            warning: None,
        }),
        LlmProbeOutcome::MessageWithoutToolCall if stats.answer_chars > 0 => {
            Ok(LlmSlotProbeOutcome {
                http_status: Some(code),
                elapsed_ms,
                headers_ms: stats.headers_ms,
                first_reasoning_ms: stats.first_reasoning_ms,
                tool_call_ms: stats.tool_call_ms,
                message: "模型可用".into(),
                warning: Some(LLM_SLOT_NO_TOOL_WARNING.into()),
            })
        }
        LlmProbeOutcome::MessageWithoutToolCall if stats.first_reasoning_ms.is_some() => {
            Ok(LlmSlotProbeOutcome {
                http_status: Some(code),
                elapsed_ms,
                headers_ms: stats.headers_ms,
                first_reasoning_ms: stats.first_reasoning_ms,
                tool_call_ms: stats.tool_call_ms,
                message: "模型可用".into(),
                warning: Some(LLM_SLOT_REASONING_WARNING.into()),
            })
        }
        LlmProbeOutcome::MessageWithoutToolCall => Err(fail(
            Some(code),
            LlmSlotProbeErrorKind::Application,
            "连接成功，但模型没有返回正文或工具调用".into(),
        )),
        LlmProbeOutcome::StreamError(err) => Err(fail(
            Some(code),
            LlmSlotProbeErrorKind::Application,
            format!("模型流式响应报错：{err}"),
        )),
        LlmProbeOutcome::InvalidFormat => Err(fail(
            Some(code),
            LlmSlotProbeErrorKind::Application,
            "返回格式不是 chat/completions".into(),
        )),
        LlmProbeOutcome::NotJson => Err(fail(
            Some(code),
            LlmSlotProbeErrorKind::Application,
            "返回的不是 JSON（地址可能不是 OpenAI 兼容接口）".into(),
        )),
    }
}
