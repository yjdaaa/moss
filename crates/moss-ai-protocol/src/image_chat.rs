//! Chat 多模态出图协议（`POST <base_url>/chat/completions` + `modalities: ["image", "text"]`）。
//!
//! 安全红线（docs/developer/safety/ai-providers.md §4.14）：
//! - 保留 OpenRouter 仅收内联图片禁令（绝不下载 OpenRouter 返回的外部 HTTP/HTTPS 链接）；
//! - Markdown 外链提取默认关闭（消除模型提示注入触发的外链追踪与数据外发风险）；
//! - 仅做有界 Base64 解码（≤ 20 MiB）与允许 MIME / 文件魔数校验，返回原始受限字节 `Vec<u8>`，不做图像解码。

use base64::Engine as _;
use serde_json::{Value, json};

use crate::dialect::has_embedded_upstream_error;

/// 单张返回图片允许的最大字节数（20 MiB）。
pub const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

/// Chat 多模态提取结果：要么已内存解码并过魔数校验的受限字节，要么经策略允许的结构化外链 URL。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractedChatImage {
    InlineBytes(Vec<u8>),
    ExternalUrl(String),
}

/// Chat 多模态图片提取策略。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChatImageExtractOptions {
    /// 是否允许提取结构化图片字段中的 `http(s)://` 链接（OpenRouter 一律设为 `false`）。
    pub allow_external_structured_url: bool,
    /// 是否允许从 Markdown 文本提取 `https://` 外链（docs/developer/safety/ai-providers.md §4.14 强制默认 `false`）。
    pub allow_markdown_external_url: bool,
}

/// 校验原始字节是否匹配允许的位图格式（PNG / JPEG / WebP）及可选 MIME 声明。
pub fn validate_image_magic(
    bytes: &[u8],
    expected_mime: Option<&str>,
) -> Result<&'static str, String> {
    let detected = if bytes.len() >= 8
        && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
    {
        "image/png"
    } else if bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        return Err("模型返回的图片不是受支持的 PNG / JPEG / WebP 格式".into());
    };

    if let Some(raw_mime) = expected_mime {
        let norm = raw_mime.trim().to_ascii_lowercase();
        let canonical = match norm.as_str() {
            "image/png" => "image/png",
            "image/jpeg" | "image/jpg" => "image/jpeg",
            "image/webp" => "image/webp",
            _ => return Err("模型返回了不受支持的图片类型（仅支持 PNG / JPEG / WebP）".into()),
        };
        if canonical != detected {
            return Err("模型返回的图片内容与声明的 MIME 类型不一致".into());
        }
    }
    Ok(detected)
}

/// 有界解码 Base64 图片并校验 ≤ 20 MiB 与文件魔数（边过滤空白边按上限短路，绝不先全量分配超限字符串）。
pub fn decode_bounded_base64_image(
    raw: &str,
    expected_mime: Option<&str>,
) -> Result<Vec<u8>, String> {
    let max_b64_len = MAX_IMAGE_BYTES.div_ceil(3) * 4;
    let mut cleaned = Vec::with_capacity(raw.len().min(max_b64_len));
    for byte in raw.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if cleaned.len() >= max_b64_len {
            return Err("模型返回的图片超过 20 MiB 上限".into());
        }
        cleaned.push(byte);
    }
    if cleaned.is_empty() {
        return Err("模型返回的图片数据为空".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&cleaned)
        .map_err(|_| "模型返回的图片数据不是合法的 Base64".to_owned())?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("模型返回的图片超过 20 MiB 上限".into());
    }
    validate_image_magic(&bytes, expected_mime)?;
    Ok(bytes)
}

/// 解析并校验 `data:image/(png|jpeg|jpg|webp);base64,<payload>`。
pub fn decode_image_data_url_bounded(data_url: &str) -> Result<Vec<u8>, String> {
    let trimmed = data_url.trim();
    let rest = trimmed
        .strip_prefix("data:")
        .ok_or_else(|| "模型返回的图片数据不是有效的 data URL".to_owned())?;
    let (meta, payload) = rest
        .split_once(";base64,")
        .ok_or_else(|| "模型返回的图片数据缺少 base64 编码段".to_owned())?;
    let mime = meta.trim().to_ascii_lowercase();
    if !matches!(
        mime.as_str(),
        "image/png" | "image/jpeg" | "image/jpg" | "image/webp"
    ) {
        return Err("模型返回了不受支持的图片 MIME 类型（仅支持 PNG / JPEG / WebP）".into());
    }
    decode_bounded_base64_image(payload, Some(&mime))
}

/// 构造 Chat 多模态生图 / 单参考图改图请求体。
pub fn build_chat_image_request(
    model: &str,
    prompt: &str,
    reference_png_data_url: Option<&str>,
) -> Value {
    let content = match reference_png_data_url {
        Some(data_url) => json!([
            { "type": "image_url", "image_url": { "url": data_url } },
            { "type": "text", "text": prompt }
        ]),
        None => json!(prompt),
    };
    json!({
        "model": model,
        "modalities": ["image", "text"],
        "messages": [
            { "role": "user", "content": content }
        ]
    })
}

fn classify_structured_image_ref(
    raw: &str,
    allow_external: bool,
) -> Result<ExtractedChatImage, String> {
    let trimmed = raw.trim();
    if trimmed.starts_with("data:image/") {
        return decode_image_data_url_bounded(trimmed).map(ExtractedChatImage::InlineBytes);
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        if allow_external {
            return Ok(ExtractedChatImage::ExternalUrl(trimmed.to_owned()));
        }
        return Err("模型只返回了外部图片链接，按安全策略拒绝下载（仅接受内联图片数据）".into());
    }
    Err("模型返回了无法识别的图片引用格式".into())
}

fn extract_inline_data_url_from_text(text: &str) -> Option<&str> {
    let start = text.find("data:image/")?;
    let tail = &text[start..];
    let end = tail
        .find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | '>' | ']'))
        .unwrap_or(tail.len());
    Some(&tail[..end])
}

fn extract_markdown_external_url(text: &str) -> Option<&str> {
    let mut rest = text;
    while let Some(idx) = rest.find("![") {
        let after = &rest[idx + 2..];
        let Some(mid) = after.find("](") else {
            break;
        };
        let url_part = &after[mid + 2..];
        let Some(end) = url_part.find(')') else {
            break;
        };
        let candidate = url_part[..end].trim();
        if candidate.starts_with("https://") || candidate.starts_with("http://") {
            return Some(candidate);
        }
        rest = &url_part[end + 1..];
    }
    None
}

/// 从 Chat Completions 多模态响应提取单张图片（严格遵守内联优先与默认禁止 Markdown 外链）。
pub fn extract_chat_multimodal_image(
    response: &Value,
    opts: ChatImageExtractOptions,
) -> Result<ExtractedChatImage, String> {
    if has_embedded_upstream_error(response) {
        return Err("上游模型返回错误".into());
    }
    let Some(message) = response
        .pointer("/choices/0/message")
        .or_else(|| response.pointer("/data/choices/0/message"))
    else {
        return Err("模型没有返回有效消息内容".into());
    };

    // 1. 优先检查 structured `message.images[]`（OpenRouter / Gemini-via-Chat 标准字段）
    if let Some(images) = message.get("images").and_then(Value::as_array) {
        for item in images {
            if let Some(b64) = item.get("b64_json").and_then(Value::as_str)
                && !b64.trim().is_empty()
            {
                return decode_bounded_base64_image(b64, None).map(ExtractedChatImage::InlineBytes);
            }
            if let Some(url_str) = item
                .pointer("/image_url/url")
                .or_else(|| item.get("url"))
                .and_then(Value::as_str)
                .or_else(|| item.as_str())
                && !url_str.trim().is_empty()
            {
                return classify_structured_image_ref(url_str, opts.allow_external_structured_url);
            }
        }
    }

    // 2. 检查 `message.content`（数组或字符串）
    let mut collected_text = String::new();
    match message.get("content") {
        Some(Value::Array(parts)) => {
            for part in parts {
                if let Some(obj) = part.as_object() {
                    let kind = obj
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if matches!(kind.as_str(), "image_url" | "image" | "output_image") {
                        if let Some(b64) = obj
                            .get("b64_json")
                            .or_else(|| obj.get("image_base64"))
                            .and_then(Value::as_str)
                            && !b64.trim().is_empty()
                        {
                            return decode_bounded_base64_image(b64, None)
                                .map(ExtractedChatImage::InlineBytes);
                        }
                        if let Some(url_str) = part
                            .pointer("/image_url/url")
                            .or_else(|| obj.get("url"))
                            .and_then(Value::as_str)
                            && !url_str.trim().is_empty()
                        {
                            return classify_structured_image_ref(
                                url_str,
                                opts.allow_external_structured_url,
                            );
                        }
                    } else if matches!(kind.as_str(), "" | "text" | "output_text")
                        && let Some(t) = obj.get("text").and_then(Value::as_str)
                    {
                        collected_text.push_str(t);
                        collected_text.push('\n');
                    }
                } else if let Some(s) = part.as_str() {
                    collected_text.push_str(s);
                    collected_text.push('\n');
                }
            }
        }
        Some(Value::String(s)) => collected_text.push_str(s),
        _ => {}
    }

    // 3. 文本/Markdown 中的内联 data:image/...;base64,... 允许提取；外部 Markdown 链接默认强制拒绝
    if let Some(inline) = extract_inline_data_url_from_text(&collected_text) {
        return decode_image_data_url_bounded(inline).map(ExtractedChatImage::InlineBytes);
    }
    if let Some(md_url) = extract_markdown_external_url(&collected_text) {
        if opts.allow_markdown_external_url {
            return Ok(ExtractedChatImage::ExternalUrl(md_url.to_owned()));
        }
        return Err("模型返回了 Markdown 外部图片链接，按安全策略默认禁止跟随外链".into());
    }

    Err("模型没有返回图片（可能被内容策略拦下），换个描述再试".into())
}
