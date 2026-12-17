//! 图片协议只负责把提示词和可选的参考图换成灰度图。后处理与落图层共用原有逻辑。

use super::{
    DRAW_AI_MAX_IMAGE_BYTES, DrawAiError, DrawAiErrorCode, DrawAiProviderKind, DrawAiSizeMm,
    GrayImage, UPSTREAM_MAX_RESPONSE_BYTES, Upstream, UpstreamReadError, download, encode_png,
    nearest_aspect_ratio, png_bytes, read_json_detailed, remaining_timeout,
};
use base64::Engine as _;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn invalid_output(message: &str) -> DrawAiError {
    DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, message)
}

/// GPT Image 系列（`gpt-image-*`）原生返回 base64 且不支持 `response_format`，首请求直接省略。
fn is_gpt_image_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(lower.as_str());
    base.starts_with("gpt-image-")
}

/// 判断 HTTP 400/422 响应体是否明确拒绝 `response_format` 参数（仅在此时才允许去参重试一次，防重复计费）。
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

impl Upstream<'_> {
    pub(super) fn image(
        &self,
        model: &str,
        prompt: &str,
        reference: Option<(&GrayImage, DrawAiSizeMm)>,
    ) -> Result<GrayImage, DrawAiError> {
        let deadline = Instant::now() + Duration::from_secs(self.timeout_secs);
        let value = match self.provider {
            DrawAiProviderKind::OpenRouter => {
                let mut body = json!({
                    "model": model, "prompt": prompt, "n": 1,
                    "response_format": "b64_json", "aspect_ratio": "1:1",
                });
                if let Some((image, size)) = reference {
                    body["aspect_ratio"] =
                        json!(nearest_aspect_ratio(size.width_mm, size.height_mm));
                    body["input_references"] = json!([{
                        "type": "image_url", "image_url": {"url": encode_png(image)?}
                    }]);
                }
                self.post_json_detailed("images", &body, UPSTREAM_MAX_RESPONSE_BYTES, deadline)
                    .map_err(UpstreamReadError::into_draw_error)?
            }
            DrawAiProviderKind::OpenAiCompat => {
                let omit_response_format = is_gpt_image_model(model);
                match reference {
                    Some((image, _)) => {
                        match self.edit_multipart(
                            model,
                            prompt,
                            image,
                            !omit_response_format,
                            deadline,
                        ) {
                            Ok(val) => val,
                            Err(UpstreamReadError::HttpStatus { status, body })
                                if !omit_response_format
                                    && matches!(status, 400 | 422)
                                    && error_rejects_response_format(&body) =>
                            {
                                self.edit_multipart(model, prompt, image, false, deadline)
                                    .map_err(UpstreamReadError::into_draw_error)?
                            }
                            Err(err) => return Err(err.into_draw_error()),
                        }
                    }
                    None => {
                        let build_body = |with_response_format: bool| {
                            let mut body = json!({
                                "model": model, "prompt": prompt, "n": 1, "size": "1024x1024",
                            });
                            if with_response_format && let Some(obj) = body.as_object_mut() {
                                obj.insert("response_format".into(), json!("b64_json"));
                            }
                            body
                        };
                        match self.post_json_detailed(
                            "images/generations",
                            &build_body(!omit_response_format),
                            UPSTREAM_MAX_RESPONSE_BYTES,
                            deadline,
                        ) {
                            Ok(val) => val,
                            Err(UpstreamReadError::HttpStatus { status, body })
                                if !omit_response_format
                                    && matches!(status, 400 | 422)
                                    && error_rejects_response_format(&body) =>
                            {
                                self.post_json_detailed(
                                    "images/generations",
                                    &build_body(false),
                                    UPSTREAM_MAX_RESPONSE_BYTES,
                                    deadline,
                                )
                                .map_err(UpstreamReadError::into_draw_error)?
                            }
                            Err(err) => return Err(err.into_draw_error()),
                        }
                    }
                }
            }
            DrawAiProviderKind::DashScope => {
                let (content, parameters) = match reference {
                    Some((image, _)) => (
                        json!([{"image": encode_png(image)?}, {"text": prompt}]),
                        json!({"n": 1, "watermark": false}),
                    ),
                    None => (
                        json!([{"text": prompt}]),
                        json!({"n": 1, "size": "1024*1024", "prompt_extend": false, "watermark": false}),
                    ),
                };
                self.post_json_detailed(
                    "api/v1/services/aigc/multimodal-generation/generation",
                    &json!({
                        "model": model,
                        "input": {"messages": [{"role": "user", "content": content}]},
                        "parameters": parameters,
                    }),
                    UPSTREAM_MAX_RESPONSE_BYTES,
                    deadline,
                )
                .map_err(UpstreamReadError::into_draw_error)?
            }
        };
        let bytes = self.image_bytes(&value, deadline)?;
        laser_core::craft_post::decode_limited(&bytes)
            .map_err(|err| invalid_output(&err.to_string()))
    }

    // reqwest 未启用 multipart。字段名和文件名固定，随机边界避免提示词内的换行伪造表单段。
    fn edit_multipart(
        &self,
        model: &str,
        prompt: &str,
        image: &GrayImage,
        include_response_format: bool,
        deadline: Instant,
    ) -> Result<Value, UpstreamReadError> {
        let remaining =
            remaining_timeout(deadline, self.timeout_secs).map_err(UpstreamReadError::Fatal)?;
        let mut nonce = [0; 24];
        getrandom::fill(&mut nonce).map_err(|_| {
            UpstreamReadError::Fatal(DrawAiError::new(
                DrawAiErrorCode::DrawAiUpstreamFailed,
                "准备改图请求失败",
            ))
        })?;
        let boundary = format!("moss-{}", hex::encode(nonce));
        let mut body = Vec::new();
        let mut fields: Vec<(&str, &str)> = vec![("model", model), ("prompt", prompt), ("n", "1")];
        if include_response_format {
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
        body.extend(png_bytes(image).map_err(UpstreamReadError::Fatal)?);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let mut req = self
            .client(remaining)
            .map_err(UpstreamReadError::Fatal)?
            .post(self.url("images/edits"))
            .header(
                reqwest::header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body);
        if let Some(key) = self.api_key.filter(|k| !k.trim().is_empty()) {
            req = req.bearer_auth(key);
        }
        let request = req;
        read_json_detailed(
            request,
            UPSTREAM_MAX_RESPONSE_BYTES,
            deadline,
            self.timeout_secs,
        )
    }

    fn image_bytes(&self, value: &Value, deadline: Instant) -> Result<Vec<u8>, DrawAiError> {
        let missing = || invalid_output("模型没有返回图片（可能被内容策略拦下），换个描述再试");
        let link = if self.provider == DrawAiProviderKind::DashScope {
            let image = value
                .pointer("/output/choices/0/message/content")
                .and_then(Value::as_array)
                .and_then(|items| items.iter().find_map(|item| item.get("image")?.as_str()))
                .ok_or_else(missing)?;
            if let Some(data) = image.strip_prefix("data:image/") {
                let (_, payload) = data
                    .split_once(";base64,")
                    .ok_or_else(|| invalid_output("模型返回的图片数据格式不正确"))?;
                return decode_base64(payload);
            }
            image
        } else {
            let first = value.pointer("/data/0").ok_or_else(missing)?;
            if let Some(encoded) = first.get("b64_json").and_then(Value::as_str)
                && !encoded.trim().is_empty()
            {
                return decode_base64(encoded);
            }
            if self.provider == DrawAiProviderKind::OpenRouter {
                return Err(invalid_output("模型只返回了下载链接，没有返回图片数据"));
            }
            first
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(missing)?
        };
        download::image_bytes_with_policy(&self.base_url, link, deadline, self.strict_local_gateway)
    }
}

fn decode_base64(encoded: &str) -> Result<Vec<u8>, DrawAiError> {
    let encoded = encoded.trim();
    let too_large = || invalid_output("模型返回的图片超过 20 MiB");
    if encoded.len() > DRAW_AI_MAX_IMAGE_BYTES.div_ceil(3) * 4 {
        return Err(too_large());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| invalid_output("模型返回的图片数据不是合法的 base64"))?;
    if bytes.len() > DRAW_AI_MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}
