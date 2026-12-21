//! PR-07 / PR-08 Rank 0 纯协议测试：Chat 多模态、Google Gemini 原生与百炼明确版本异步协议。

use base64::Engine as _;
use moss_ai_protocol::image_async_task::{
    AsyncTaskPollStep, DashScopeImageRoute, async_poll_interval, build_dashscope_async_submit_body,
    dashscope_async_submit_url, dashscope_task_poll_url, nearest_wan26_size,
    parse_dashscope_async_submit_response, parse_dashscope_poll_response,
    resolve_dashscope_image_route,
};
use moss_ai_protocol::image_chat::{
    ChatImageExtractOptions, ExtractedChatImage, build_chat_image_request,
    decode_bounded_base64_image, extract_chat_multimodal_image, validate_image_magic,
};
use moss_ai_protocol::image_gemini::{
    GEMINI_ASPECT_RATIOS, build_gemini_image_request, build_gemini_text_request,
    extract_gemini_image_bytes, extract_gemini_text, gemini_generate_content_url,
    nearest_gemini_aspect_ratio,
};
use serde_json::json;
use std::time::Duration;

fn sample_png_bytes() -> Vec<u8> {
    // 最小有效 PNG 魔数头（Rank 0 只做魔数/体积校验，不做图像解码）
    vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13]
}

fn sample_png_b64() -> String {
    base64::engine::general_purpose::STANDARD.encode(sample_png_bytes())
}

fn sample_png_data_url() -> String {
    format!("data:image/png;base64,{}", sample_png_b64())
}

#[test]
fn chat_multimodal_preserves_openrouter_inline_only_and_blocks_markdown_external_urls() {
    let png = sample_png_bytes();
    let data_url = sample_png_data_url();

    // 1) OpenRouter 内联 images[] 正常提取
    let resp_inline = json!({
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "完成",
                "images": [{ "type": "image_url", "image_url": { "url": data_url } }]
            }
        }]
    });
    let out =
        extract_chat_multimodal_image(&resp_inline, ChatImageExtractOptions::default()).unwrap();
    assert_eq!(out, ExtractedChatImage::InlineBytes(png.clone()));

    // 2) OpenRouter 返回结构化外链必须拒绝（allow_external_structured_url=false）
    let resp_ext = json!({
        "choices": [{
            "message": {
                "images": [{ "type": "image_url", "image_url": { "url": "https://cdn.example.com/out.png" } }]
            }
        }]
    });
    assert!(
        extract_chat_multimodal_image(
            &resp_ext,
            ChatImageExtractOptions {
                allow_external_structured_url: false,
                allow_markdown_external_url: false,
            }
        )
        .is_err()
    );
    // 兼容中转显式开启结构化外链时才放行给 SSRF 下载器
    assert_eq!(
        extract_chat_multimodal_image(
            &resp_ext,
            ChatImageExtractOptions {
                allow_external_structured_url: true,
                allow_markdown_external_url: false,
            }
        )
        .unwrap(),
        ExtractedChatImage::ExternalUrl("https://cdn.example.com/out.png".into())
    );

    // 3) Markdown 外部链接默认必须拦截（即使允许结构化外链，Markdown 外链默认仍关闭防提示注入）
    let resp_md_ext = json!({
        "choices": [{
            "message": {
                "content": "这是你的图：![result](https://evil.example.com/track.png)"
            }
        }]
    });
    assert!(
        extract_chat_multimodal_image(
            &resp_md_ext,
            ChatImageExtractOptions {
                allow_external_structured_url: true,
                allow_markdown_external_url: false,
            }
        )
        .is_err()
    );

    // 4) Markdown 中的内联 data:image/png;base64,... 允许提取并过魔数校验
    let resp_md_inline = json!({
        "choices": [{
            "message": {
                "content": format!("![ok]({})", sample_png_data_url())
            }
        }]
    });
    assert_eq!(
        extract_chat_multimodal_image(&resp_md_inline, ChatImageExtractOptions::default()).unwrap(),
        ExtractedChatImage::InlineBytes(png)
    );

    // 5) 非图片魔数（例如 SVG/HTML 伪装成 image/png）必须拒绝
    assert!(validate_image_magic(b"<svg></svg>", Some("image/png")).is_err());
    let fake_b64 = base64::engine::general_purpose::STANDARD.encode(b"not-a-png");
    assert!(decode_bounded_base64_image(&fake_b64, Some("image/png")).is_err());

    // 6) 请求体构造含 modalities: ["image", "text"] 与单参考图
    let req = build_chat_image_request(
        "gemini-2.5-flash-image",
        "画一只猫",
        Some(&sample_png_data_url()),
    );
    assert_eq!(req["modalities"], json!(["image", "text"]));
    assert_eq!(req["messages"][0]["content"][0]["type"], "image_url");
}

#[test]
fn gemini_native_url_aspect_ratio_thought_filtering_and_safety_reasons() {
    // 1) URL 剥离 models/ 且绝不含 API Key，拒绝路径穿越与 :action 注入
    let url = gemini_generate_content_url(
        "https://generativelanguage.googleapis.com/v1beta",
        "models/gemini-2.5-flash-image",
    )
    .unwrap();
    assert_eq!(
        url,
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash-image:generateContent"
    );
    assert!(!url.contains("key="));
    assert!(
        gemini_generate_content_url(
            "https://generativelanguage.googleapis.com",
            "../admin:delete"
        )
        .is_err()
    );
    assert!(
        gemini_generate_content_url(
            "https://generativelanguage.googleapis.com",
            "gemini:streamGenerateContent"
        )
        .is_err()
    );

    // 2) Gemini 独立比例表不含 OpenRouter 的 1:2 / 9:21
    assert!(
        GEMINI_ASPECT_RATIOS
            .iter()
            .all(|(r, _)| *r != "1:2" && *r != "9:21")
    );
    assert_eq!(nearest_gemini_aspect_ratio(160.0, 90.0), "16:9");
    assert_eq!(nearest_gemini_aspect_ratio(50.0, 50.0), "1:1");

    // 3) 跳过 part.thought == true 的中间思考图，仅提取最终正式输出图
    let thought_png = base64::engine::general_purpose::STANDARD
        .encode([0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 9, 9, 9, 9]);
    let final_png = sample_png_bytes();
    let final_b64 = sample_png_b64();
    let resp = json!({
        "candidates": [{
            "finishReason": "STOP",
            "content": {
                "parts": [
                    { "thought": true, "inlineData": { "mimeType": "image/png", "data": thought_png } },
                    { "thought": true, "text": "thinking..." },
                    { "inlineData": { "mimeType": "image/png", "data": final_b64 } }
                ]
            }
        }]
    });
    assert_eq!(extract_gemini_image_bytes(&resp).unwrap(), final_png);

    // 4) 安全/策略终止原因全部明确报错
    for reason in [
        "SAFETY",
        "IMAGE_SAFETY",
        "PROHIBITED_CONTENT",
        "IMAGE_PROHIBITED_CONTENT",
        "RECITATION",
        "NO_IMAGE",
        "IMAGE_OTHER",
    ] {
        let blocked = json!({
            "candidates": [{ "finishReason": reason, "content": { "parts": [] } }]
        });
        assert!(
            extract_gemini_image_bytes(&blocked).is_err(),
            "finishReason={reason} 必须报错"
        );
    }
    let prompt_blocked = json!({ "promptFeedback": { "blockReason": "SAFETY" } });
    assert!(extract_gemini_image_bytes(&prompt_blocked).is_err());

    // 5) 纯文本模式（simple_svg / ai-parse-instruction）设 responseModalities: ["TEXT"] 且跳过思考文本
    let text_req = build_gemini_text_request(Some("system rule"), "hello", Some(512));
    assert_eq!(
        text_req["generationConfig"]["responseModalities"],
        json!(["TEXT"])
    );
    assert_eq!(text_req["generationConfig"]["maxOutputTokens"], 512);
    let text_resp = json!({
        "candidates": [{
            "finishReason": "STOP",
            "content": {
                "parts": [
                    { "thought": true, "text": "secret reasoning" },
                    { "text": "{\"route\":\"local\",\"actions\":[{\"action\":\"thicken\"}]}" }
                ]
            }
        }]
    });
    assert_eq!(
        extract_gemini_text(&text_resp).unwrap(),
        "{\"route\":\"local\",\"actions\":[{\"action\":\"thicken\"}]}"
    );

    let img_req = build_gemini_image_request("轮廓清晰", Some(&final_b64), Some("4:3"));
    assert_eq!(
        img_req["generationConfig"]["imageConfig"]["aspectRatio"],
        "4:3"
    );
}

#[test]
fn dashscope_async_version_dispatch_task_id_validation_and_anomaly_matrix() {
    // 1) 确切模型版本 × 操作映射
    assert_eq!(
        resolve_dashscope_image_route("qwen-image-2.0-pro", false).unwrap(),
        DashScopeImageRoute::SyncMultimodal
    );
    assert_eq!(
        resolve_dashscope_image_route("wan2.6-t2i", false).unwrap(),
        DashScopeImageRoute::AsyncWan26T2i
    );
    assert!(
        resolve_dashscope_image_route("wan2.6-t2i", true).is_err(),
        "wan2.6-t2i 禁止用于改图"
    );
    assert_eq!(
        resolve_dashscope_image_route("wan2.5-t2i-preview", false).unwrap(),
        DashScopeImageRoute::AsyncWanV2T2i
    );
    assert!(resolve_dashscope_image_route("wan2.5-t2i-preview", true).is_err());
    assert_eq!(
        resolve_dashscope_image_route("wanx2.1-t2i-turbo", false).unwrap(),
        DashScopeImageRoute::AsyncWanV2T2i
    );
    assert_eq!(
        resolve_dashscope_image_route("wanx2.1-imageedit", true).unwrap(),
        DashScopeImageRoute::AsyncWanImageEdit
    );
    assert!(resolve_dashscope_image_route("wanx2.1-imageedit", false).is_err());
    assert!(
        resolve_dashscope_image_route("wan2.5-i2i-preview", true).is_err(),
        "未单独适配请求体的 wan2.5-i2i-preview 必须拒绝，严禁复用 wanx2.1-imageedit 端点盲猜"
    );
    assert!(
        resolve_dashscope_image_route("wan2.5-i2i-preview", false).is_err(),
        "未单独适配请求体的 wan2.5-i2i-preview 文生图同样必须拒绝"
    );
    assert!(
        resolve_dashscope_image_route("wan9.9-unknown", false).is_err(),
        "未知 wan* 禁止盲猜端点"
    );
    assert!(
        resolve_dashscope_image_route("flux-schnell-dash", false).is_err(),
        "未知 flux* 禁止盲猜端点"
    );

    // 2) 中转前缀保留与万相 2.6 尺寸表（不硬编码 1024*1024）
    assert_eq!(
        dashscope_async_submit_url(
            "https://relay.example/tenant-a/compatible-mode/v1",
            DashScopeImageRoute::AsyncWan26T2i
        ),
        "https://relay.example/tenant-a/api/v1/services/aigc/image-generation/generation"
    );
    assert_eq!(
        dashscope_async_submit_url(
            "https://relay.example/tenant-a/compatible-mode/v1",
            DashScopeImageRoute::AsyncWanV2T2i
        ),
        "https://relay.example/tenant-a/api/v1/services/aigc/text2image/image-synthesis"
    );
    assert_eq!(nearest_wan26_size(50.0, 50.0), "1280*1280");
    assert_eq!(nearest_wan26_size(40.0, 30.0), "1472*1104");
    assert_eq!(nearest_wan26_size(30.0, 40.0), "1104*1472");
    assert_eq!(nearest_wan26_size(160.0, 90.0), "1696*960");
    assert_eq!(nearest_wan26_size(90.0, 160.0), "960*1696");
    assert_eq!(
        moss_ai_protocol::image_async_task::nearest_wan_v2_size(50.0, 50.0),
        "1024*1024"
    );
    assert_eq!(
        moss_ai_protocol::image_async_task::nearest_wan_v2_size(160.0, 90.0),
        "1280*720"
    );
    let wan26_body = build_dashscope_async_submit_body(
        DashScopeImageRoute::AsyncWan26T2i,
        "wan2.6-t2i",
        "一只猫",
        None,
        None,
    )
    .unwrap();
    assert_eq!(wan26_body["parameters"]["size"], "1280*1280");
    assert!(wan26_body["input"]["messages"].is_array());

    // 3) task_id 白名单与污染拦截
    assert_eq!(
        parse_dashscope_async_submit_response(&json!({"output": {"task_id": "task_abc-123"}}))
            .unwrap(),
        "task_abc-123"
    );
    assert!(
        parse_dashscope_async_submit_response(&json!({"output": {"task_id": "../evil"}})).is_err()
    );
    assert_eq!(
        dashscope_task_poll_url(
            "https://relay.example/t1/compatible-mode/v1",
            "task_abc-123"
        )
        .unwrap(),
        "https://relay.example/t1/api/v1/tasks/task_abc-123"
    );

    // 4) 轮询退避步长与全量异常矩阵（含 task_id 漂移、SUCCEEDED 无图、CANCELED/UNKNOWN/FAILED/地域不匹配）
    assert_eq!(async_poll_interval(0), Duration::from_millis(1000));
    assert_eq!(async_poll_interval(1), Duration::from_millis(1500));
    assert_eq!(async_poll_interval(2), Duration::from_millis(2000));
    assert_eq!(async_poll_interval(9), Duration::from_millis(2000));

    assert!(
        parse_dashscope_poll_response(
            "t_1",
            DashScopeImageRoute::AsyncWan26T2i,
            &json!({"output": {"task_id": "t_other", "task_status": "RUNNING"}})
        )
        .is_err(),
        "回包 task_id 不一致必须立即中止"
    );
    assert_eq!(
        parse_dashscope_poll_response(
            "t_1",
            DashScopeImageRoute::AsyncWan26T2i,
            &json!({"output": {"task_id": "t_1", "task_status": "PENDING"}})
        )
        .unwrap(),
        AsyncTaskPollStep::Pending
    );
    assert_eq!(
        parse_dashscope_poll_response(
            "t_1",
            DashScopeImageRoute::AsyncWan26T2i,
            &json!({"output": {"task_id": "t_1", "task_status": "RUNNING"}})
        )
        .unwrap(),
        AsyncTaskPollStep::Running
    );
    assert_eq!(
        parse_dashscope_poll_response(
            "t_1",
            DashScopeImageRoute::AsyncWan26T2i,
            &json!({
                "output": {
                    "task_id": "t_1",
                    "task_status": "SUCCEEDED",
                    "choices": [{"message": {"content": [{"image": "https://oss.example.com/a.png"}]}}]
                }
            })
        )
        .unwrap(),
        AsyncTaskPollStep::Succeeded(ExtractedChatImage::ExternalUrl(
            "https://oss.example.com/a.png".into()
        ))
    );
    assert!(
        parse_dashscope_poll_response(
            "t_1",
            DashScopeImageRoute::AsyncWanV2T2i,
            &json!({"output": {"task_id": "t_1", "task_status": "SUCCEEDED", "results": []}})
        )
        .is_err(),
        "SUCCEEDED 缺少图片链接必须报错"
    );
    for status in ["FAILED", "CANCELED", "UNKNOWN"] {
        let step = parse_dashscope_poll_response(
            "t_1",
            DashScopeImageRoute::AsyncWanV2T2i,
            &json!({"output": {"task_id": "t_1", "task_status": status, "message": "region mismatch"}}),
        )
        .unwrap();
        assert!(
            matches!(step, AsyncTaskPollStep::Failed(_)),
            "status={status}"
        );
    }
}

#[test]
fn round1_review_regressions_base64_cap_sanitized_errors_and_binding_scope_alignment() {
    use moss_ai_protocol::registry::ProviderProtocolFamily;
    use moss_ai_protocol::url::{compute_binding_scope, compute_effective_request_scope};

    // 1) Base64 流式上限拦截（不预先按 input.len() 整块分配，>20 MiB 原始字节数直接拒绝）
    let over_cap = "A".repeat(28 * 1024 * 1024);
    let err = decode_bounded_base64_image(&over_cap, Some("image/png")).unwrap_err();
    assert!(err.contains("20 MiB"), "err={err}");

    // 2) 不支持 MIME 与未知 Gemini finishReason 均返回固定中文，不回显上游原始枚举/MIME 字符串
    let mime_err =
        validate_image_magic(&sample_png_bytes(), Some("image/svg+xml;secret=leak")).unwrap_err();
    assert!(
        !mime_err.contains("svg") && !mime_err.contains("leak"),
        "{mime_err}"
    );

    let unknown_finish = json!({
        "candidates": [{ "finishReason": "INTERNAL_SECRET_REASON_XYZ", "content": { "parts": [] } }]
    });
    let gemini_err = extract_gemini_image_bytes(&unknown_finish).unwrap_err();
    assert!(
        !gemini_err.contains("INTERNAL_SECRET_REASON_XYZ"),
        "gemini_err={gemini_err}"
    );

    // 3) GeminiNative 保存时带 /v1beta/models 与实际外发 URL 计算的绑定范围严格一致
    let gem_saved = compute_binding_scope(
        ProviderProtocolFamily::GeminiNative,
        "https://generativelanguage.googleapis.com/v1beta/models",
    )
    .unwrap();
    let gem_eff_gen = compute_effective_request_scope(
        ProviderProtocolFamily::GeminiNative,
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash-image:generateContent",
    )
    .unwrap();
    let gem_eff_list = compute_effective_request_scope(
        ProviderProtocolFamily::GeminiNative,
        "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1",
    )
    .unwrap();
    assert_eq!(gem_saved, gem_eff_gen);
    assert_eq!(gem_saved, gem_eff_list);

    // 4) DashScope 保存时带 /compatible-mode/v1/models 与实际外发一致，且租户路径里的 /models 不被误剥
    let ds_saved = compute_binding_scope(
        ProviderProtocolFamily::DashScope,
        "https://dashscope.aliyuncs.com/compatible-mode/v1/models",
    )
    .unwrap();
    let ds_eff = compute_effective_request_scope(
        ProviderProtocolFamily::DashScope,
        "https://dashscope.aliyuncs.com/api/v1/services/aigc/multimodal-generation/generation",
    )
    .unwrap();
    assert_eq!(ds_saved, ds_eff);

    let ds_tenant_saved = compute_binding_scope(
        ProviderProtocolFamily::DashScope,
        "https://relay.example/tenant-a/models/compatible-mode/v1",
    )
    .unwrap();
    assert_eq!(
        ds_tenant_saved.approved_service_path_prefix,
        "/tenant-a/models"
    );
}

#[test]
fn wan27_snapshots_and_polling_do_not_accept_other_models_or_tasks() {
    use DashScopeImageRoute::*;
    for model in [
        "wan2.7-image",
        "wan2.7-image-pro",
        "wan2.7-image-2026-11-18",
        "wan2.7-image-pro-20261118",
    ] {
        for reference in [None, Some("data:image/png;base64,AA==")] {
            let route = resolve_dashscope_image_route(model, reference.is_some()).unwrap();
            assert_eq!(route, AsyncWan27);
            let body =
                build_dashscope_async_submit_body(route, model, "荷花", reference, None).unwrap();
            let (content, size) = match reference {
                Some(image) => (json!([{"image":image},{"text":"荷花"}]), "1K"),
                None => (json!([{"text":"荷花"}]), "1024*1024"),
            };
            assert_eq!(
                body,
                json!({"model":model,"input":{"messages":[{"role":"user","content":content}]},"parameters":{"n":1,"size":size,"watermark":false}})
            );
        }
    }
    for model in [
        "wan2.7-image-unknown",
        "wan2.7-imagery",
        "wan2.7-image-pro-max",
        "wan2.7-t2i",
        "flux-2",
    ] {
        assert!(
            resolve_dashscope_image_route(model, false)
                .unwrap_err()
                .contains("wan2.7-image*")
        );
    }
    assert_eq!(
        dashscope_async_submit_url("https://relay.example/tenant/v1", AsyncWan27),
        "https://relay.example/tenant/api/v1/services/aigc/image-generation/generation"
    );
    assert_eq!(
        resolve_dashscope_image_route("z-image-turbo", false).unwrap(),
        SyncZImage
    );
    assert!(
        resolve_dashscope_image_route("z-image-turbo", true)
            .unwrap_err()
            .contains("不支持参考改图")
    );
    for status in [
        "PENDING",
        "RUNNING",
        "SUCCEEDED",
        "FAILED",
        "CANCELED",
        "UNKNOWN",
    ] {
        let poll = json!({"output":{"task_id":"task-1", "task_status":status}});
        assert!(parse_dashscope_poll_response("task-2", AsyncWan27, &poll).is_err());
        let result = parse_dashscope_poll_response("task-1", AsyncWan27, &poll);
        match status {
            "PENDING" => assert_eq!(result.unwrap(), AsyncTaskPollStep::Pending),
            "RUNNING" => assert_eq!(result.unwrap(), AsyncTaskPollStep::Running),
            "SUCCEEDED" => assert!(result.is_err(), "无图不得成功"),
            _ => assert!(matches!(result.unwrap(), AsyncTaskPollStep::Failed(_))),
        }
    }
}
