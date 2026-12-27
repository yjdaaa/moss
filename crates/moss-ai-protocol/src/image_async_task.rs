//! 阿里云百炼明确版本异步生图/改图协议（docs/developer/safety/ai-providers.md §4.14，断言 A09 核心）。
//!
//! 关键约束：
//! - 严格按「确切模型版本 × 操作」建表分流，绝不对未知 `wan*` / `flux*` 盲猜端点；
//! - 文生图模型（`wan2.6-t2i` / `wan2.5-t2i-preview` / `wanx2.1-t2i-*`）禁止用于改图；
//! - `task_id` 严格白名单校验（`1..=128` 位 `[A-Za-z0-9_-]`），每次轮询复核回包 `output.task_id == submitted_task_id`；
//! - 退避节奏 `1.0s → 1.5s → 2.0s`；终态异常矩阵穷举 `FAILED` / `CANCELED` / `UNKNOWN` / 过期 / 地域不匹配 / `SUCCEEDED` 无图。

use std::time::Duration;

use serde_json::{Value, json};

use crate::dialect::has_embedded_upstream_error;
use crate::image_chat::{ExtractedChatImage, decode_image_data_url_bounded};
use crate::registry::validate_task_id;
use crate::url::dashscope_api_base_url;

/// 百炼生图/改图按确切模型版本分流后的执行路线。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DashScopeImageRoute {
    /// 既有同步通道：`qwen-image*` / `qwen-image-edit*` → `multimodal-generation/generation`
    SyncMultimodal,
    /// Z-Image 同步文生图，只接受 size 和 prompt_extend。
    SyncZImage,
    /// 万相 2.7 文生图和单图编辑共用异步 messages 接口。
    AsyncWan27,
    /// 万相 2.6 异步文生图（仅文生图）：`wan2.6-t2i*` → `image-generation/generation`（`input.messages`）
    AsyncWan26T2i,
    /// 万相 2.5 / 2.1 V2 异步文生图（仅文生图）：`wan2.5-t2i-preview` / `wanx2.1-t2i-*` → `text2image/image-synthesis`（`input.prompt`）
    AsyncWanV2T2i,
    /// 万相异步图像编辑（仅改图）：`wanx2.1-imageedit*` → `image2image/image-synthesis`
    AsyncWanImageEdit,
}

pub(crate) fn is_z_image(base: &str) -> bool {
    base == "z-image" || base.starts_with("z-image-")
}

pub(crate) fn is_wan27_image(base: &str) -> bool {
    let Some(suffix) = base.strip_prefix("wan2.7-image") else {
        return false;
    };
    let suffix = suffix.strip_prefix("-pro").unwrap_or(suffix);
    if suffix.is_empty() {
        return true;
    }
    // 只接受日期快照，不能把同前缀的未知型号误当付费生图模型。
    let Some(date) = suffix.strip_prefix('-') else {
        return false;
    };
    match date.len() {
        4 | 6 | 8 => date.bytes().all(|b| b.is_ascii_digit()),
        10 => date.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        }),
        _ => false,
    }
}

/// 按确切模型版本与操作类型（生成 vs 改图）决定百炼生图路线；未知 `wan*`/`flux*` 或操作错配立即拒绝。
pub fn resolve_dashscope_image_route(
    raw_model: &str,
    is_edit: bool,
) -> Result<DashScopeImageRoute, String> {
    let lower = raw_model.trim().to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(lower.as_str());

    if base.starts_with("qwen-image") {
        return Ok(DashScopeImageRoute::SyncMultimodal);
    }
    if is_wan27_image(base) {
        return Ok(DashScopeImageRoute::AsyncWan27);
    }
    if is_z_image(base) {
        if is_edit {
            return Err(format!(
                "模型 {raw_model} 仅支持文生图，不支持参考改图；请改选 qwen-image*、wan2.7-image* 或 wanx2.1-imageedit"
            ));
        }
        return Ok(DashScopeImageRoute::SyncZImage);
    }
    if base == "wan2.6-t2i" || base.starts_with("wan2.6-t2i-") {
        if is_edit {
            return Err("模型 wan2.6-t2i 仅支持文生图，不支持参考改图；请改用 qwen-image-edit*、wan2.7-image* 或 wanx2.1-imageedit".into());
        }
        return Ok(DashScopeImageRoute::AsyncWan26T2i);
    }
    if base == "wan2.5-t2i-preview"
        || base.starts_with("wan2.5-t2i-")
        || base.starts_with("wanx2.1-t2i-")
    {
        if is_edit {
            return Err(format!(
                "模型 {raw_model} 仅支持文生图，不支持参考改图；请改用 qwen-image-edit*、wan2.7-image* 或 wanx2.1-imageedit"
            ));
        }
        return Ok(DashScopeImageRoute::AsyncWanV2T2i);
    }
    if base == "wanx2.1-imageedit" || base.starts_with("wanx2.1-imageedit-") {
        if !is_edit {
            return Err(format!(
                "模型 {raw_model} 为专用图像编辑模型，请用于改图，或改选 qwen-image* / wan2.6-t2i 文生图模型"
            ));
        }
        return Ok(DashScopeImageRoute::AsyncWanImageEdit);
    }
    if base.starts_with("wan") || base.starts_with("flux") {
        return Err(format!(
            "尚未适配异步生图模型「{raw_model}」的协议端点，请选用已支持的 qwen-image*、wan2.7-image*、z-image-turbo、wan2.6-t2i、wan2.5-t2i-preview、wanx2.1-t2i-* 或 wanx2.1-imageedit"
        ));
    }
    // 其余未命名的自定义模型默认沿用既有同步通道（保持旧兼容，不猜测异步端点）
    Ok(DashScopeImageRoute::SyncMultimodal)
}

/// 万相 2.6（`wan2.6-t2i`）官方推荐常见比例像素表（阿里云百炼 Model Studio 规范：
/// 默认 `1280*1280`，比例范围 `[1:4, 4:1]`，不硬编码 `1024*1024`）。
pub fn nearest_wan26_size(width: f64, height: f64) -> &'static str {
    const SIZES: &[(&str, f64)] = &[
        ("1280*1280", 1.0),
        ("1472*1104", 4.0 / 3.0),
        ("1104*1472", 3.0 / 4.0),
        ("1696*960", 16.0 / 9.0),
        ("960*1696", 9.0 / 16.0),
    ];
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return "1280*1280";
    }
    let ratio = width / height;
    SIZES
        .iter()
        .min_by(|a, b| {
            (a.1.ln() - ratio.ln())
                .abs()
                .total_cmp(&(b.1.ln() - ratio.ln()).abs())
        })
        .map(|(s, _)| *s)
        .unwrap_or("1280*1280")
}

/// 万相 V2（`wan2.5-t2i-preview` 与 `wanx2.1-t2i-*` 共同合法交集：
/// `wan2.5-t2i-preview` 总像素 `[768*768, 1440*1440]`、比例 `[1:4, 4:1]`；
/// `wanx2.1-t2i-*` 单边 `[512, 1440]` 且总像素 `≤ 1440*1440`）。
pub fn nearest_wan_v2_size(width: f64, height: f64) -> &'static str {
    const SIZES: &[(&str, f64)] = &[
        ("1024*1024", 1.0),
        ("1280*960", 4.0 / 3.0),
        ("960*1280", 3.0 / 4.0),
        ("1280*720", 16.0 / 9.0),
        ("720*1280", 9.0 / 16.0),
    ];
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return "1024*1024";
    }
    let ratio = width / height;
    SIZES
        .iter()
        .min_by(|a, b| {
            (a.1.ln() - ratio.ln())
                .abs()
                .total_cmp(&(b.1.ln() - ratio.ln()).abs())
        })
        .map(|(s, _)| *s)
        .unwrap_or("1024*1024")
}

/// 构造百炼异步提交 URL（严格保留中转租户前缀）。
pub fn dashscope_async_submit_url(base_url: &str, route: DashScopeImageRoute) -> String {
    let api_base = dashscope_api_base_url(base_url);
    let trimmed = api_base.trim_end_matches('/');
    match route {
        DashScopeImageRoute::SyncMultimodal | DashScopeImageRoute::SyncZImage => {
            format!("{trimmed}/services/aigc/multimodal-generation/generation")
        }
        DashScopeImageRoute::AsyncWan26T2i | DashScopeImageRoute::AsyncWan27 => {
            format!("{trimmed}/services/aigc/image-generation/generation")
        }
        DashScopeImageRoute::AsyncWanV2T2i => {
            format!("{trimmed}/services/aigc/text2image/image-synthesis")
        }
        DashScopeImageRoute::AsyncWanImageEdit => {
            format!("{trimmed}/services/aigc/image2image/image-synthesis")
        }
    }
}

/// 构造百炼异步任务查询 URL（先经 `validate_task_id` 白名单校验，保留中转前缀）。
pub fn dashscope_task_poll_url(base_url: &str, task_id: &str) -> Result<String, String> {
    let valid_id = validate_task_id(task_id)?;
    let api_base = dashscope_api_base_url(base_url);
    Ok(format!(
        "{}/tasks/{valid_id}",
        api_base.trim_end_matches('/')
    ))
}

/// 按确切模型路线构造百炼异步提交 JSON 请求体。
pub fn build_dashscope_async_submit_body(
    route: DashScopeImageRoute,
    model: &str,
    prompt: &str,
    reference_png_data_url: Option<&str>,
    size_hint: Option<(f64, f64)>,
) -> Result<Value, String> {
    let (w, h) = size_hint.unwrap_or((1.0, 1.0));
    match route {
        DashScopeImageRoute::AsyncWan27 => {
            let (content, size) = match reference_png_data_url {
                Some(image) => (json!([{"image": image}, {"text": prompt}]), "1K"),
                None => (json!([{"text": prompt}]), "1024*1024"),
            };
            Ok(json!({
                "model": model,
                "input": {"messages": [{"role": "user", "content": content}]},
                "parameters": {"n": 1, "size": size, "watermark": false}
            }))
        }
        DashScopeImageRoute::AsyncWan26T2i => Ok(json!({
            "model": model,
            "input": {
                "messages": [{
                    "role": "user",
                    "content": [{ "text": prompt }]
                }]
            },
            "parameters": {
                "n": 1,
                "size": nearest_wan26_size(w, h),
                "prompt_extend": false,
                "watermark": false
            }
        })),
        DashScopeImageRoute::AsyncWanV2T2i => Ok(json!({
            "model": model,
            "input": {
                "prompt": prompt
            },
            "parameters": {
                "n": 1,
                "size": nearest_wan_v2_size(w, h),
                "prompt_extend": false,
                "watermark": false
            }
        })),
        DashScopeImageRoute::AsyncWanImageEdit => {
            let ref_url =
                reference_png_data_url.ok_or_else(|| "图像编辑模型缺少参考图输入".to_owned())?;
            Ok(json!({
                "model": model,
                "input": {
                    "function": "description_edit",
                    "prompt": prompt,
                    "base_image_url": ref_url
                },
                "parameters": {
                    "n": 1,
                    "watermark": false
                }
            }))
        }
        DashScopeImageRoute::SyncMultimodal | DashScopeImageRoute::SyncZImage => {
            Err("同步多模态模型不走异步提交构造器".into())
        }
    }
}

/// 解析百炼异步提交响应，提取并白名单校验 `output.task_id`。
pub fn parse_dashscope_async_submit_response(val: &Value) -> Result<String, String> {
    if has_embedded_upstream_error(val) {
        return Err("百炼异步生图提交被拒绝".into());
    }
    let raw_id = val
        .pointer("/output/task_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "百炼异步提交响应缺少 output.task_id".to_owned())?;
    let valid = validate_task_id(raw_id)?;
    Ok(valid.to_owned())
}

/// 异步轮询单次响应判定结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsyncTaskPollStep {
    Pending,
    Running,
    Succeeded(ExtractedChatImage),
    Failed(String),
}

/// 轮询退避步长：`1.0s → 1.5s → 2.0s`（对齐docs/developer/safety/ai-providers.md §4.14）。
pub const fn async_poll_interval(poll_index: usize) -> Duration {
    match poll_index {
        0 => Duration::from_millis(1000),
        1 => Duration::from_millis(1500),
        _ => Duration::from_millis(2000),
    }
}

fn sanitize_task_failure(val: &Value, default_msg: &str) -> String {
    let code = val
        .pointer("/output/code")
        .or_else(|| val.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let msg = val
        .pointer("/output/message")
        .or_else(|| val.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let lower = format!("{code} {msg}").to_ascii_lowercase();
    if lower.contains("region") || lower.contains("endpoint") || msg.contains("地域") {
        return "百炼异步任务查询失败（可能存在接口地域不匹配）".into();
    }
    if lower.contains("expired") || lower.contains("not found") || msg.contains("过期") {
        return "百炼异步生图任务已过期或不存在".into();
    }
    if lower.contains("safety")
        || lower.contains("inappropriate")
        || lower.contains("data_inspection")
    {
        return "百炼异步生图未通过内容安全审核，请调整描述后重试".into();
    }
    if !code.is_empty() && code.len() <= 64 && code.bytes().all(|b| b.is_ascii_graphic()) {
        return format!("{default_msg}（{code}）");
    }
    default_msg.to_owned()
}

/// 解析百炼异步任务轮询响应，强校验 `output.task_id == expected_task_id` 并处理全部终态与异常。
pub fn parse_dashscope_poll_response(
    expected_task_id: &str,
    route: DashScopeImageRoute,
    val: &Value,
) -> Result<AsyncTaskPollStep, String> {
    if has_embedded_upstream_error(val) {
        return Ok(AsyncTaskPollStep::Failed(sanitize_task_failure(
            val,
            "百炼异步任务返回错误",
        )));
    }
    let returned_id = val
        .pointer("/output/task_id")
        .and_then(Value::as_str)
        .map(str::trim);
    if returned_id != Some(expected_task_id) {
        return Err("百炼异步任务回包 task_id 与已提交任务不一致，已中止".into());
    }
    let status = val
        .pointer("/output/task_status")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_uppercase();
    match status.as_str() {
        "PENDING" => Ok(AsyncTaskPollStep::Pending),
        "RUNNING" => Ok(AsyncTaskPollStep::Running),
        "SUCCEEDED" => {
            let link = match route {
                DashScopeImageRoute::AsyncWan26T2i | DashScopeImageRoute::AsyncWan27 => val
                    .pointer("/output/choices/0/message/content")
                    .and_then(Value::as_array)
                    .and_then(|items| items.iter().find_map(|item| item.get("image")?.as_str())),
                DashScopeImageRoute::AsyncWanV2T2i | DashScopeImageRoute::AsyncWanImageEdit => {
                    val.pointer("/output/results/0/url").and_then(Value::as_str)
                }
                DashScopeImageRoute::SyncMultimodal | DashScopeImageRoute::SyncZImage => None,
            };
            let Some(raw) = link.map(str::trim).filter(|s| !s.is_empty()) else {
                return Err("百炼异步任务已完成但未返回图片链接".into());
            };
            if raw.starts_with("data:image/") {
                let bytes = decode_image_data_url_bounded(raw)?;
                Ok(AsyncTaskPollStep::Succeeded(
                    ExtractedChatImage::InlineBytes(bytes),
                ))
            } else if raw.starts_with("https://") || raw.starts_with("http://") {
                Ok(AsyncTaskPollStep::Succeeded(
                    ExtractedChatImage::ExternalUrl(raw.to_owned()),
                ))
            } else {
                Err("百炼异步任务返回了无效的图片地址".into())
            }
        }
        "FAILED" => Ok(AsyncTaskPollStep::Failed(sanitize_task_failure(
            val,
            "百炼异步生图任务执行失败",
        ))),
        "CANCELED" => Ok(AsyncTaskPollStep::Failed("百炼异步生图任务已被取消".into())),
        "UNKNOWN" => Ok(AsyncTaskPollStep::Failed(
            "百炼异步生图任务状态未知或已过期（请确认接口地域一致）".into(),
        )),
        _ => Err("百炼异步任务返回了无法识别的状态字段".into()),
    }
}
