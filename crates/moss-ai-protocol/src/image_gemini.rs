//! Google Gemini 原生 `:generateContent` 协议（生图、单图参考改图与文本生成）。
//!
//! 安全与契约红线（docs/developer/safety/ai-providers.md §4.14）：
//! - API Key 一律由 `x-goog-api-key` 请求头传递，URL 永不包含任何凭据；
//! - `model_id` 经 `validate_gemini_model_id` 严格白名单校验（剥离前导 `models/`，禁 `..` / `/` / `:`）；
//! - 独立维护 Gemini 官方支持宽高比表（不含 OpenRouter 的 `1:2` / `9:21`）；
//! - 先校验 `promptFeedback.blockReason` 与 `candidates[0].finishReason`，并严格跳过 `part.thought == true` 中间思考图；
//! - 仅校验 MIME（PNG/JPEG/WebP）、文件魔数与 ≤ 20 MiB 上限，返回原始受限字节 `Vec<u8>`。

use serde_json::{Value, json};

use crate::dialect::has_embedded_upstream_error;
use crate::image_chat::decode_bounded_base64_image;
use crate::registry::validate_gemini_model_id;

/// Gemini 原生生图官方支持的比例枚举表（绝不复用 OpenRouter 的 `1:2` / `9:21`）。
pub const GEMINI_ASPECT_RATIOS: &[(&str, f64)] = &[
    ("1:1", 1.0),
    ("2:3", 2.0 / 3.0),
    ("3:2", 3.0 / 2.0),
    ("3:4", 3.0 / 4.0),
    ("4:3", 4.0 / 3.0),
    ("4:5", 4.0 / 5.0),
    ("5:4", 5.0 / 4.0),
    ("9:16", 9.0 / 16.0),
    ("16:9", 16.0 / 9.0),
    ("21:9", 21.0 / 9.0),
];

/// 按目标宽高匹配最接近的 Gemini 官方支持比例（非法/非正宽高默认 `"1:1"`）。
pub fn nearest_gemini_aspect_ratio(width: f64, height: f64) -> &'static str {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return "1:1";
    }
    let ratio = width / height;
    GEMINI_ASPECT_RATIOS
        .iter()
        .min_by(|a, b| {
            (a.1.ln() - ratio.ln())
                .abs()
                .total_cmp(&(b.1.ln() - ratio.ln()).abs())
        })
        .map(|(label, _)| *label)
        .unwrap_or("1:1")
}

/// 构造 Gemini `:generateContent` 最终请求 URL（URL 绝不包含 API Key）。
pub fn gemini_generate_content_url(base_url: &str, raw_model_id: &str) -> Result<String, String> {
    let model_id = validate_gemini_model_id(raw_model_id)?;
    let trimmed = base_url.trim().trim_end_matches('/');
    let prefix = trimmed
        .strip_suffix("/v1beta/models")
        .or_else(|| trimmed.strip_suffix("/v1beta"))
        .unwrap_or(trimmed)
        .trim_end_matches('/');
    if prefix.is_empty() {
        return Err("Gemini 接口地址不能为空".into());
    }
    Ok(format!("{prefix}/v1beta/models/{model_id}:generateContent"))
}

/// 构造 Gemini 原生生图或单张参考图改图请求体。
pub fn build_gemini_image_request(
    prompt: &str,
    reference_png_base64: Option<&str>,
    aspect_ratio: Option<&str>,
) -> Value {
    let parts = match reference_png_base64 {
        Some(b64) => json!([
            {
                "inlineData": {
                    "mimeType": "image/png",
                    "data": b64
                }
            },
            { "text": prompt }
        ]),
        None => json!([{ "text": prompt }]),
    };
    let ratio = aspect_ratio
        .filter(|r| GEMINI_ASPECT_RATIOS.iter().any(|(k, _)| k == r))
        .unwrap_or("1:1");
    json!({
        "contents": [{ "role": "user", "parts": parts }],
        "generationConfig": {
            "responseModalities": ["IMAGE", "TEXT"],
            "imageConfig": {
                "aspectRatio": ratio
            }
        }
    })
}

/// 构造 Gemini 原生纯文本请求体（`responseModalities: ["TEXT"]`，服务于 `simple_svg` 与 `ai-parse-instruction`）。
pub fn build_gemini_text_request(
    system_prompt: Option<&str>,
    user_prompt: &str,
    max_output_tokens: Option<u32>,
) -> Value {
    let mut gen_cfg = serde_json::Map::new();
    gen_cfg.insert("responseModalities".into(), json!(["TEXT"]));
    if let Some(limit) = max_output_tokens {
        gen_cfg.insert("maxOutputTokens".into(), json!(limit));
    }
    let mut body = serde_json::Map::new();
    if let Some(sys) = system_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        body.insert(
            "systemInstruction".into(),
            json!({ "parts": [{ "text": sys }] }),
        );
    }
    body.insert(
        "contents".into(),
        json!([{ "role": "user", "parts": [{ "text": user_prompt }] }]),
    );
    body.insert("generationConfig".into(), Value::Object(gen_cfg));
    Value::Object(body)
}

fn describe_block_reason(reason: &str) -> String {
    match reason.trim().to_ascii_uppercase().as_str() {
        "SAFETY" | "IMAGE_SAFETY" => "请求被 Gemini 安全策略拦截，请调整描述后重试".into(),
        "PROHIBITED_CONTENT" | "IMAGE_PROHIBITED_CONTENT" | "BLOCKLIST" => {
            "请求包含 Gemini 禁止生成的内容，已被拒绝".into()
        }
        "RECITATION" | "IMAGE_RECITATION" => "生成结果触发版权/引用限制，请换个描述重试".into(),
        "NO_IMAGE" => "Gemini 未生成图片（NO_IMAGE），请换个更具体的画面描述重试".into(),
        "IMAGE_OTHER" => "Gemini 图片生成未完成（IMAGE_OTHER），请稍后重试".into(),
        "MAX_TOKENS" => "Gemini 回复达到输出上限而被截断".into(),
        _ => "Gemini 未正常完成生成，请调整描述或稍后重试".into(),
    }
}

fn check_gemini_termination(response: &Value) -> Result<&Value, String> {
    if has_embedded_upstream_error(response) {
        return Err("Gemini 返回错误".into());
    }
    if let Some(block) = response
        .pointer("/promptFeedback/blockReason")
        .or_else(|| response.pointer("/prompt_feedback/block_reason"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("BLOCK_REASON_UNSPECIFIED"))
    {
        return Err(describe_block_reason(block));
    }
    let Some(candidate) = response.pointer("/candidates/0") else {
        return Err("Gemini 没有返回有效候选结果".into());
    };
    if let Some(finish) = candidate
        .get("finishReason")
        .or_else(|| candidate.get("finish_reason"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !matches!(
            finish.to_ascii_uppercase().as_str(),
            "STOP" | "FINISH_REASON_UNSPECIFIED"
        )
    {
        return Err(describe_block_reason(finish));
    }
    Ok(candidate)
}

/// 从 Gemini `:generateContent` 响应提取最终输出图片字节（跳过 `part.thought == true`，校验 MIME/魔数/≤20MiB）。
pub fn extract_gemini_image_bytes(response: &Value) -> Result<Vec<u8>, String> {
    let candidate = check_gemini_termination(response)?;
    let Some(parts) = candidate
        .pointer("/content/parts")
        .and_then(Value::as_array)
    else {
        return Err("Gemini 响应缺少内容片段".into());
    };
    for part in parts {
        if part.get("thought").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let inline = part.get("inlineData").or_else(|| part.get("inline_data"));
        if let Some(obj) = inline.and_then(Value::as_object) {
            let mime = obj
                .get("mimeType")
                .or_else(|| obj.get("mime_type"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let data = obj.get("data").and_then(Value::as_str).unwrap_or("");
            if !data.trim().is_empty() {
                return decode_bounded_base64_image(
                    data,
                    (!mime.trim().is_empty()).then_some(mime),
                );
            }
        }
    }
    Err("Gemini 没有返回正式图片（可能仅输出了思考过程或文本）".into())
}

/// 从 Gemini `:generateContent` 响应提取最终可见文本（跳过 `part.thought == true`）。
pub fn extract_gemini_text(response: &Value) -> Result<String, String> {
    let candidate = check_gemini_termination(response)?;
    let Some(parts) = candidate
        .pointer("/content/parts")
        .and_then(Value::as_array)
    else {
        return Err("Gemini 响应缺少文本内容".into());
    };
    let mut out = String::new();
    for part in parts {
        if part.get("thought").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if let Some(t) = part.get("text").and_then(Value::as_str)
            && !t.trim().is_empty()
        {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(t);
        }
    }
    if out.trim().is_empty() {
        return Err("Gemini 返回了空文本".into());
    }
    Ok(out)
}
