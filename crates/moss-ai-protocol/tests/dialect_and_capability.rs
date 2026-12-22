use moss_ai_protocol::capability::{
    CapabilityProvenance, ModelCapability, ModelEndpointKind, ProviderModelEntry,
    ProviderModelSource, infer_from_model_id, merge_model_catalog, parse_compat_model_entry,
    parse_ollama_show_capabilities, parse_openrouter_models,
};
use moss_ai_protocol::dialect::{
    CacheRequestMode, CacheResponseSignal, DialectCacheKey, DialectCapabilityCache,
    EmbeddedErrorDecision, choice_has_reasoning, classify_embedded_upstream_error,
    error_rejects_max_tokens, error_rejects_thinking_param, has_embedded_upstream_error,
    looks_like_unsupported_image_error, prefers_max_completion_tokens_pure, strip_think_tags,
    thinking_off_params_pure,
};
use moss_ai_protocol::registry::ProviderProtocolFamily;
use serde_json::json;
use std::collections::HashSet;

#[test]
fn thinking_off_params_covers_all_six_platform_families() {
    assert_eq!(
        thinking_off_params_pure(
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "qwen3-max"
        )
        .unwrap()
        .get("enable_thinking"),
        Some(&json!(false))
    );
    assert_eq!(
        thinking_off_params_pure("https://api.siliconflow.cn/v1", "Qwen/Qwen3-32B")
            .unwrap()
            .get("enable_thinking"),
        Some(&json!(false))
    );
    assert_eq!(
        thinking_off_params_pure("https://ark.cn-beijing.volces.com/api/v3", "doubao-seed")
            .unwrap()
            .get("thinking"),
        Some(&json!({"type": "disabled"}))
    );
    assert_eq!(
        thinking_off_params_pure("https://open.bigmodel.cn/api/paas/v4", "glm-4.5")
            .unwrap()
            .get("thinking"),
        Some(&json!({"type": "disabled"}))
    );
    assert_eq!(
        thinking_off_params_pure("https://api.z.ai/api/paas/v4", "glm-4.5")
            .unwrap()
            .get("thinking"),
        Some(&json!({"type": "disabled"}))
    );
    assert_eq!(
        thinking_off_params_pure("https://openrouter.ai/api/v1", "google/gemini-3-pro")
            .unwrap()
            .get("reasoning"),
        Some(&json!({"enabled": false}))
    );
    assert_eq!(
        thinking_off_params_pure(
            "https://generativelanguage.googleapis.com/v1beta/openai",
            "gemini-2.5-flash"
        )
        .unwrap()
        .get("reasoning_effort"),
        Some(&json!("none"))
    );
    assert_eq!(
        thinking_off_params_pure(
            "https://generativelanguage.googleapis.com/v1beta/openai",
            "gemini-3-flash"
        )
        .unwrap()
        .get("reasoning_effort"),
        Some(&json!("minimal"))
    );
    assert_eq!(
        thinking_off_params_pure(
            "https://generativelanguage.googleapis.com/v1beta/openai",
            "gemini-4-pro"
        )
        .unwrap()
        .get("reasoning_effort"),
        Some(&json!("low"))
    );
    assert_eq!(
        thinking_off_params_pure("https://api.openai.com/v1", "gpt-5")
            .unwrap()
            .get("reasoning_effort"),
        Some(&json!("minimal"))
    );
    assert_eq!(
        thinking_off_params_pure("https://api.openai.com/v1", "gpt-5.2")
            .unwrap()
            .get("reasoning_effort"),
        Some(&json!("none"))
    );
    assert!(prefers_max_completion_tokens_pure(
        "https://api.openai.com/v1",
        "o4-mini"
    ));
    assert!(!prefers_max_completion_tokens_pure(
        "https://api.openai.com/v1",
        "gpt-4o"
    ));
}

#[test]
fn embedded_errors_and_think_strip_and_dialect_cache_edge_cases() {
    // 3 类伪 200 错误 + HTTP 200 混合 error & choices 脏响应（B2）
    assert!(has_embedded_upstream_error(
        &json!({"error": {"message": "bad key"}})
    ));
    assert!(has_embedded_upstream_error(
        &json!({"code": "InvalidApiKey", "message": "API Key invalid"})
    ));
    assert!(has_embedded_upstream_error(&json!({"success": false})));
    assert_eq!(
        classify_embedded_upstream_error(&json!({
            "error": {"message": "partial fault"},
            "choices": [{"message": {"content": "hello"}}]
        })),
        EmbeddedErrorDecision::AmbiguousErrorWithPayload
    );
    assert_eq!(
        classify_embedded_upstream_error(&json!({
            "choices": [{"message": {"content": "ok"}}]
        })),
        EmbeddedErrorDecision::Ok
    );

    assert!(error_rejects_max_tokens(
        "Unsupported parameter: 'max_tokens' is not supported with this model. Use 'max_completion_tokens'"
    ));
    assert!(error_rejects_thinking_param(
        "unknown parameter: enable_thinking"
    ));
    assert!(looks_like_unsupported_image_error(
        "This model does not support image input"
    ));
    assert!(!looks_like_unsupported_image_error(
        "invalid image: base64 decode failed"
    ));

    let (clean, had) = strip_think_tags("<THINK>hidden</think>答案<think>truncated");
    assert!(had);
    assert_eq!(clean, "答案");

    let reasoned = json!({
        "choices": [{"message": {"content": "", "reasoning_content": "step1"}}],
        "usage": {"completion_tokens_details": {"reasoning_tokens": 120}}
    });
    assert!(choice_has_reasoning(
        reasoned.pointer("/choices/0"),
        &reasoned
    ));

    // DialectCapabilityCache：五维键隔离 + 4 类边缘响应禁投毒
    let cache = DialectCapabilityCache::with_capacity(4);
    let key_chat = DialectCacheKey::new(
        ProviderProtocolFamily::OpenAiCompat,
        "https://api.openai.com/v1",
        "gpt-5",
        CacheRequestMode::StreamChat,
        1,
    );
    let key_draw = DialectCacheKey::new(
        ProviderProtocolFamily::OpenAiCompat,
        "https://api.openai.com/v1",
        "gpt-5",
        CacheRequestMode::DrawText,
        1,
    );
    let key_rev2 = DialectCacheKey::new(
        ProviderProtocolFamily::OpenAiCompat,
        "https://api.openai.com/v1",
        "gpt-5",
        CacheRequestMode::StreamChat,
        2,
    );

    // 4 类异常信号均不得污染缓存
    for bad in [
        CacheResponseSignal::EmptyWithoutToolCalls,
        CacheResponseSignal::MixedErrorAndChoices,
        CacheResponseSignal::SseMidStreamFailure,
        CacheResponseSignal::UpstreamError,
    ] {
        assert!(!cache.record_thinking_unsupported(key_chat.clone(), bad));
    }
    assert_eq!(cache.thinking_unsupported_len(), 0);

    // 合法纯工具调用允许写入，且只命中同五维键，不污染 DrawText 或 key_revision=2
    assert!(
        cache
            .record_thinking_unsupported(key_chat.clone(), CacheResponseSignal::ValidPureToolCalls)
    );
    assert!(
        cache
            .thinking_off_params(&key_chat, "https://api.openai.com/v1", "gpt-5")
            .is_none()
    );
    assert!(
        cache
            .thinking_off_params(&key_draw, "https://api.openai.com/v1", "gpt-5")
            .is_some()
    );
    assert!(
        cache
            .thinking_off_params(&key_rev2, "https://api.openai.com/v1", "gpt-5")
            .is_some()
    );
}

#[test]
fn model_id_heuristics_cover_40_plus_models_and_never_guess_unknown_tool_use() {
    // 1) 完整 ID 含命名空间的专用排除项先于剥离前缀命中（I6）
    let jev = infer_from_model_id("typesafe/jev-2.5:free");
    assert!(jev.capabilities.is_empty());
    assert_eq!(jev.provenance, CapabilityProvenance::HeuristicRule);

    // 2) 未知模型必须保持 Unknown 空能力，绝不默认给 tool_use（I6）
    for unknown in [
        "acme/my-custom-ft-v1",
        "local-unnamed-gguf:latest",
        "mystery-model-2026",
    ] {
        let profile = infer_from_model_id(unknown);
        assert!(
            profile.capabilities.is_empty(),
            "未知模型不应默认赋予能力: {unknown}"
        );
        assert_eq!(profile.provenance, CapabilityProvenance::Unknown);
    }

    // 3) 40+ 真实模型家族覆盖
    let checks: &[(&str, &[ModelCapability], &[ModelEndpointKind])] = &[
        ("text-embedding-3-large", &[], &[]),
        ("BAAI/bge-m3", &[], &[]),
        ("BAAI/bge-reranker-v2-m3", &[], &[]),
        ("omni-moderation-latest", &[], &[]),
        (
            "whisper-1",
            &[ModelCapability::Asr],
            &[ModelEndpointKind::AudioTranscriptions],
        ),
        (
            "FunAudioLLM/SenseVoiceSmall",
            &[ModelCapability::Asr],
            &[ModelEndpointKind::AudioTranscriptions],
        ),
        ("fun-asr-realtime", &[ModelCapability::Asr], &[]),
        ("paraformer-v2", &[ModelCapability::Asr], &[]),
        (
            "qwen3-asr-flash",
            &[ModelCapability::Asr],
            &[ModelEndpointKind::AudioTranscriptions],
        ),
        (
            "gpt-4o-transcribe",
            &[ModelCapability::Asr],
            &[ModelEndpointKind::AudioTranscriptions],
        ),
        (
            "tts-1-hd",
            &[ModelCapability::Tts],
            &[ModelEndpointKind::AudioSpeech],
        ),
        (
            "cosyvoice-v2",
            &[ModelCapability::Tts],
            &[ModelEndpointKind::AudioSpeech],
        ),
        (
            "fish-speech-1.5",
            &[ModelCapability::Tts],
            &[ModelEndpointKind::AudioSpeech],
        ),
        (
            "kokoro-82m",
            &[ModelCapability::Tts],
            &[ModelEndpointKind::AudioSpeech],
        ),
        (
            "seed-tts-2.0",
            &[ModelCapability::Tts],
            &[ModelEndpointKind::AudioSpeech],
        ),
        (
            "qwen3-tts-flash",
            &[ModelCapability::Tts],
            &[ModelEndpointKind::DashscopeSpeechSse],
        ),
        (
            "gpt-image-1",
            &[ModelCapability::ImageGen, ModelCapability::ImageEdit],
            &[
                ModelEndpointKind::ImagesGenerations,
                ModelEndpointKind::ImagesEdits,
            ],
        ),
        (
            "google/gemini-2.5-flash-image",
            &[
                ModelCapability::Chat,
                ModelCapability::Vision,
                ModelCapability::ImageGen,
                ModelCapability::ImageEdit,
            ],
            &[
                ModelEndpointKind::GeminiGenerateContent,
                ModelEndpointKind::ChatCompletions,
            ],
        ),
        (
            "nano-banana-pro",
            &[
                ModelCapability::Chat,
                ModelCapability::Vision,
                ModelCapability::ImageGen,
                ModelCapability::ImageEdit,
            ],
            &[
                ModelEndpointKind::GeminiGenerateContent,
                ModelEndpointKind::ChatCompletions,
            ],
        ),
        (
            "qwen-image-2.0-pro",
            &[ModelCapability::ImageGen, ModelCapability::ImageEdit],
            &[ModelEndpointKind::DashscopeMultimodal],
        ),
        (
            "qwen-image-edit",
            &[ModelCapability::ImageEdit],
            &[ModelEndpointKind::DashscopeMultimodal],
        ),
        (
            "wan2.6-t2i",
            &[ModelCapability::ImageGen],
            &[ModelEndpointKind::DashscopeImageGenAsync],
        ),
        (
            "wan2.5-t2i-preview",
            &[ModelCapability::ImageGen],
            &[ModelEndpointKind::DashscopeText2ImageAsync],
        ),
        (
            "wanx2.1-t2i-turbo",
            &[ModelCapability::ImageGen],
            &[ModelEndpointKind::DashscopeText2ImageAsync],
        ),
        ("wanx2.1-imageedit", &[ModelCapability::ImageEdit], &[]),
        (
            "flux-kontext-pro",
            &[ModelCapability::ImageGen, ModelCapability::ImageEdit],
            &[],
        ),
        (
            "dall-e-3",
            &[ModelCapability::ImageGen],
            &[ModelEndpointKind::ImagesGenerations],
        ),
        ("seedream-3.0", &[ModelCapability::ImageGen], &[]),
        (
            "deepseek-r1-distill-qwen-32b",
            &[ModelCapability::Chat, ModelCapability::Reasoning],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "qwq-32b",
            &[ModelCapability::Chat, ModelCapability::Reasoning],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "o1-mini",
            &[ModelCapability::Chat, ModelCapability::Reasoning],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "deepseek-reasoner",
            &[
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Reasoning,
            ],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "openai/gpt-5.2",
            &[
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Reasoning,
                ModelCapability::Vision,
            ],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "o3-mini",
            &[
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Reasoning,
            ],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "o4-mini",
            &[
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Reasoning,
            ],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "anthropic/claude-sonnet-4.5",
            &[
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Reasoning,
                ModelCapability::Vision,
            ],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "google/gemini-2.5-pro",
            &[
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Reasoning,
                ModelCapability::Vision,
            ],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "qwen3-max",
            &[
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Reasoning,
            ],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "qwen2.5-vl-72b",
            &[
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Vision,
            ],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "gpt-4o",
            &[
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Vision,
            ],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "glm-4.5v",
            &[
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Reasoning,
                ModelCapability::Vision,
            ],
            &[ModelEndpointKind::ChatCompletions],
        ),
        (
            "kimi-k2.5",
            &[
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Vision,
            ],
            &[ModelEndpointKind::ChatCompletions],
        ),
    ];
    for &(id, expected_caps, expected_eps) in checks {
        let p = infer_from_model_id(id);
        assert_eq!(
            p.provenance,
            CapabilityProvenance::HeuristicRule,
            "model={id}"
        );
        for cap in expected_caps {
            assert!(
                p.capabilities.contains(cap),
                "model={id} 应包含能力 {cap:?}, 实际 {:?}",
                p.capabilities
            );
        }
        assert_eq!(
            p.capabilities.len(),
            expected_caps.len(),
            "model={id} 能力集合不匹配: {:?}",
            p.capabilities
        );
        assert_eq!(
            p.endpoints.len(),
            expected_eps.len(),
            "model={id} 端点集合不匹配"
        );
        for ep in expected_eps {
            assert!(
                p.endpoints.contains(ep),
                "model={id} 应包含端点 {ep:?}, 实际 {:?}",
                p.endpoints
            );
        }
    }
}

#[test]
fn openrouter_ollama_magpie_metadata_and_catalog_merge_retention() {
    // OpenRouter：读 architecture.{input,output}_modalities，不把对话 audio 模态误标为 /audio/{transcriptions,speech}
    let models = json!({
        "data": [
            {
                "id": "openai/gpt-4o-audio-preview",
                "architecture": {
                    "input_modalities": ["text", "audio"],
                    "output_modalities": ["text", "audio"]
                },
                "supported_parameters": ["tools"]
            },
            {
                "id": "google/gemini-2.5-flash-image",
                "architecture": {
                    "input_modalities": ["text", "image"],
                    "output_modalities": ["text", "image"]
                },
                "supported_parameters": []
            }
        ]
    });
    let images = json!({
        "data": [
            {
                "id": "google/gemini-2.5-flash-image",
                "supported_parameters": { "input_references": { "max": 4 } }
            }
        ]
    });
    let parsed = parse_openrouter_models(Some(&models), Some(&images));
    let audio_chat = parsed
        .iter()
        .find(|m| m.id == "openai/gpt-4o-audio-preview")
        .unwrap();
    assert!(
        audio_chat
            .detected_capabilities
            .contains(&ModelCapability::Chat)
    );
    assert!(
        audio_chat
            .detected_capabilities
            .contains(&ModelCapability::ToolUse)
    );
    assert!(
        !audio_chat
            .supported_endpoints
            .contains(&ModelEndpointKind::AudioTranscriptions)
    );
    assert!(
        !audio_chat
            .supported_endpoints
            .contains(&ModelEndpointKind::AudioSpeech)
    );

    let img_model = parsed
        .iter()
        .find(|m| m.id == "google/gemini-2.5-flash-image")
        .unwrap();
    assert!(
        img_model
            .detected_capabilities
            .contains(&ModelCapability::ImageGen)
    );
    assert!(
        img_model
            .detected_capabilities
            .contains(&ModelCapability::ImageEdit)
    );
    assert!(
        img_model
            .supported_endpoints
            .contains(&ModelEndpointKind::ImagesGenerations)
    );
    assert!(
        img_model
            .supported_endpoints
            .contains(&ModelEndpointKind::ImagesEdits)
    );

    // Ollama /api/show 原生 capabilities
    let ollama = parse_ollama_show_capabilities(
        "my-local-quant:q4",
        &json!({"capabilities": ["completion", "tools", "vision", "thinking"]}),
    );
    assert_eq!(ollama.provenance, CapabilityProvenance::UpstreamMetadata);
    assert_eq!(ollama.effective_capabilities().len(), 4);

    // Magpie kind=image 路由到 ImagesGenerations，不走 Chat
    let magpie_img = parse_compat_model_entry(&json!({"id": "custom-flux"}), true).unwrap();
    assert_eq!(
        magpie_img.supported_endpoints,
        vec![ModelEndpointKind::ImagesGenerations]
    );
    assert!(
        !magpie_img
            .detected_capabilities
            .contains(&ModelCapability::Chat)
    );

    // 目录合并：手工条目 & 覆写不丢、分页失败不删旧模型、上限按 4 档优先级保留（M2）
    let existing = vec![
        ProviderModelEntry {
            id: "bound-model".to_owned(),
            display_name: None,
            source: ProviderModelSource::Upstream,
            detected_capabilities: vec![ModelCapability::Chat],
            supported_endpoints: vec![ModelEndpointKind::ChatCompletions],
            provenance: CapabilityProvenance::UpstreamMetadata,
            capability_overrides: None,
        },
        ProviderModelEntry {
            id: "manual-model".to_owned(),
            display_name: None,
            source: ProviderModelSource::Manual,
            detected_capabilities: vec![ModelCapability::ImageGen],
            supported_endpoints: vec![ModelEndpointKind::DashscopeMultimodal],
            provenance: CapabilityProvenance::HeuristicRule,
            capability_overrides: None,
        },
        ProviderModelEntry {
            id: "overridden-model".to_owned(),
            display_name: None,
            source: ProviderModelSource::Upstream,
            detected_capabilities: vec![],
            supported_endpoints: vec![],
            provenance: CapabilityProvenance::Unknown,
            capability_overrides: Some(vec![ModelCapability::Chat, ModelCapability::ToolUse]),
        },
        ProviderModelEntry {
            id: "page2-old-model".to_owned(),
            display_name: None,
            source: ProviderModelSource::Upstream,
            detected_capabilities: vec![ModelCapability::Chat],
            supported_endpoints: vec![],
            provenance: CapabilityProvenance::UpstreamMetadata,
            capability_overrides: None,
        },
    ];
    let discovered = vec![
        ProviderModelEntry {
            id: "overridden-model".to_owned(),
            display_name: Some("Fresh Name".to_owned()),
            source: ProviderModelSource::Upstream,
            detected_capabilities: vec![ModelCapability::Chat],
            supported_endpoints: vec![ModelEndpointKind::ChatCompletions],
            provenance: CapabilityProvenance::UpstreamMetadata,
            capability_overrides: None,
        },
        ProviderModelEntry {
            id: "upstream-new-1".to_owned(),
            display_name: None,
            source: ProviderModelSource::Upstream,
            detected_capabilities: vec![ModelCapability::Chat],
            supported_endpoints: vec![],
            provenance: CapabilityProvenance::UpstreamMetadata,
            capability_overrides: None,
        },
    ];
    let bound: HashSet<String> = ["bound-model".to_owned()].into_iter().collect();

    // partial_refresh = true 时，page2-old-model 必须保留
    let partial = merge_model_catalog(&existing, &discovered, &bound, true, 10);
    assert!(partial.iter().any(|m| m.id == "page2-old-model"));
    let ov = partial.iter().find(|m| m.id == "overridden-model").unwrap();
    assert_eq!(
        ov.effective_capabilities(),
        &[ModelCapability::Chat, ModelCapability::ToolUse]
    );
    assert_eq!(
        ov.effective_provenance(),
        CapabilityProvenance::UserOverride
    );

    // 截断到 max_models = 3：必须按 bound > manual > overridden > upstream 留下前 3 档
    let capped = merge_model_catalog(&existing, &discovered, &bound, true, 3);
    let ids: HashSet<&str> = capped.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        ids,
        ["bound-model", "manual-model", "overridden-model"]
            .into_iter()
            .collect()
    );
}

#[test]
fn coarse_chat_metadata_enriches_known_families_and_o1_o4_claude4_are_recognized() {
    // 硅基流动等粗粒度 sub_type="chat" 不得遮蔽已知模型的 tool_use / vision / reasoning
    let qwen_vl = parse_compat_model_entry(
        &json!({"id": "Qwen/Qwen2.5-VL-72B-Instruct", "sub_type": "chat"}),
        false,
    )
    .unwrap();
    assert!(
        qwen_vl
            .detected_capabilities
            .contains(&ModelCapability::Chat)
    );
    assert!(
        qwen_vl
            .detected_capabilities
            .contains(&ModelCapability::ToolUse)
    );
    assert!(
        qwen_vl
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );

    let qwen3 =
        parse_compat_model_entry(&json!({"id": "Qwen/Qwen3-32B", "sub_type": "chat"}), false)
            .unwrap();
    assert!(
        qwen3
            .detected_capabilities
            .contains(&ModelCapability::ToolUse)
    );
    assert!(
        qwen3
            .detected_capabilities
            .contains(&ModelCapability::Reasoning)
    );

    // 粗粒度 chat 下的未知模型仍只保留 Chat，不臆断 ToolUse
    let unknown_chat = parse_compat_model_entry(
        &json!({"id": "acme/private-chat-v1", "sub_type": "chat"}),
        false,
    )
    .unwrap();
    assert_eq!(
        unknown_chat.detected_capabilities,
        vec![ModelCapability::Chat]
    );

    // 显式非生成类型（embedding）绝不被合并回 chat 能力
    let embed = parse_compat_model_entry(
        &json!({"id": "Qwen/Qwen3-Embedding", "sub_type": "embedding"}),
        false,
    )
    .unwrap();
    assert!(embed.detected_capabilities.is_empty());

    // 补齐 o1 / o1-pro / o4 / claude-4-* 家族
    for id in ["o1", "openai/o1-2024-12-17", "o1-pro", "o4", "o4-high"] {
        let p = infer_from_model_id(id);
        assert_eq!(
            p.provenance,
            CapabilityProvenance::HeuristicRule,
            "model={id}"
        );
        assert!(p.capabilities.contains(&ModelCapability::Chat));
        assert!(p.capabilities.contains(&ModelCapability::ToolUse));
        assert!(p.capabilities.contains(&ModelCapability::Reasoning));
    }
    let claude4 = infer_from_model_id("anthropic/claude-4-sonnet");
    assert_eq!(claude4.provenance, CapabilityProvenance::HeuristicRule);
    assert!(claude4.capabilities.contains(&ModelCapability::ToolUse));
    assert!(claude4.capabilities.contains(&ModelCapability::Vision));
    assert!(claude4.capabilities.contains(&ModelCapability::Reasoning));
}

#[test]
fn dashscope_audio_vision_and_image_catalog_respects_protocol_limits() {
    use ModelCapability::*;
    for id in [
        "qwen-image-2.0",
        "qwen-image-2.1-pro",
        "qwen-image-3.0",
        "qwen-image-plus",
        "wan2.7-image",
        "wan2.7-image-pro",
    ] {
        assert_eq!(infer_from_model_id(id).capabilities, [ImageGen, ImageEdit]);
        let entry = parse_compat_model_entry(&json!({"id": id, "type":"image"}), false).unwrap();
        assert_eq!(entry.detected_capabilities, [ImageGen, ImageEdit]);
    }
    assert_eq!(
        infer_from_model_id("z-image-turbo").capabilities,
        [ImageGen]
    );
    assert!(
        infer_from_model_id("qwen3.8-omni-flash")
            .capabilities
            .contains(&Vision)
    );
    for (id, kind) in [
        ("fun-asr-flash-1", "asr"),
        ("paraformer-v2", "asr"),
        ("qwen3-asr-flash-realtime", "asr"),
        ("qwen3-tts-flash-realtime", "tts"),
        ("tts-1-filetrans", "tts"),
        ("whisper-filetrans-v2", "asr"),
    ] {
        let profile = infer_from_model_id(id);
        assert!(profile.endpoints.is_empty(), "{id}");
        assert!(!profile.capabilities.contains(&Vision));
        let entry = parse_compat_model_entry(&json!({"id": id,"type":kind}), false).unwrap();
        assert!(entry.supported_endpoints.is_empty(), "{id}");
    }
}

#[test]
fn z_image_catalog_and_request_route_share_model_boundaries() {
    use moss_ai_protocol::image_async_task::{DashScopeImageRoute, resolve_dashscope_image_route};

    for id in ["z-image", "z-image-turbo", "vendor/Z-IMAGE"] {
        assert_eq!(
            infer_from_model_id(id).capabilities,
            [ModelCapability::ImageGen]
        );
        let entry =
            parse_compat_model_entry(&json!({"id":id,"type":"image-to-image"}), false).unwrap();
        assert_eq!(entry.detected_capabilities, [ModelCapability::ImageGen]);
        assert!(
            !entry
                .supported_endpoints
                .contains(&ModelEndpointKind::ImagesEdits)
        );
        assert_eq!(
            resolve_dashscope_image_route(id, false).unwrap(),
            DashScopeImageRoute::SyncZImage
        );
        assert!(
            resolve_dashscope_image_route(id, true)
                .unwrap_err()
                .contains("不支持参考改图")
        );
    }
    let id = "z-imagery";
    assert!(infer_from_model_id(id).capabilities.is_empty());
    let entry = parse_compat_model_entry(&json!({"id":id,"type":"image-to-image"}), false).unwrap();
    assert_eq!(entry.detected_capabilities, [ModelCapability::ImageEdit]);
    assert_eq!(
        resolve_dashscope_image_route(id, true).unwrap(),
        DashScopeImageRoute::SyncMultimodal
    );
}

#[test]
fn realtime_omni_is_not_an_http_chat_or_vision_model() {
    for id in [
        "qwen3-omni-flash-realtime",
        "vendor/Qwen2.5-Omni-Realtime-2026",
        "qwen-omni-realtime",
    ] {
        let profile = infer_from_model_id(id);
        assert!(profile.capabilities.is_empty(), "{id}: {profile:?}");
        assert!(profile.endpoints.is_empty());
        let entry = parse_compat_model_entry(&json!({"id": id, "type":"chat"}), false).unwrap();
        assert!(entry.detected_capabilities.is_empty(), "{id}");
        assert!(entry.supported_endpoints.is_empty());
    }
    let normal = infer_from_model_id("qwen3-omni-flash");
    assert!(normal.capabilities.contains(&ModelCapability::Chat));
    assert!(normal.capabilities.contains(&ModelCapability::Vision));
}

#[test]
fn narrow_asr_tts_rules_openrouter_vision_output_gate_and_audio_redlines() {
    use moss_ai_protocol::catalog::validate_slot_admission;
    use moss_ai_protocol::model_catalog::{
        builtin_public_model_catalog, enrich_provider_model_for_view,
    };
    use moss_ai_protocol::registry::ModelSlotKind;

    // 1) 正例：ASR 窄规则（distil-whisper-* 与 TeleSpeechASR 大小写不敏感）
    for asr_id in [
        "distil-whisper-large-v3",
        "distil-whisper-large-v3-en",
        "distil-whisper/distil-large-v3",
        "TeleSpeechASR",
        "telespeechasr",
        "TeleAI/TeleSpeechASR",
    ] {
        let profile = infer_from_model_id(asr_id);
        assert_eq!(
            profile.provenance,
            CapabilityProvenance::HeuristicRule,
            "model={asr_id}"
        );
        assert_eq!(
            profile.capabilities,
            vec![ModelCapability::Asr],
            "model={asr_id}"
        );
        assert_eq!(
            profile.endpoints,
            vec![ModelEndpointKind::AudioTranscriptions],
            "model={asr_id}"
        );
    }

    // 2) 正例：TTS 窄规则（indextts / indextts2 / indextts-* 与 moss-ttsd-*）
    for tts_id in [
        "indextts",
        "indextts2",
        "IndexTTS2",
        "indextts-2",
        "IndexTeam/IndexTTS-2",
        "moss-ttsd-v0.5",
        "fnlp/MOSS-TTSD-v0.5",
    ] {
        let profile = infer_from_model_id(tts_id);
        assert_eq!(
            profile.provenance,
            CapabilityProvenance::HeuristicRule,
            "model={tts_id}"
        );
        assert_eq!(
            profile.capabilities,
            vec![ModelCapability::Tts],
            "model={tts_id}"
        );
        assert_eq!(
            profile.endpoints,
            vec![ModelEndpointKind::AudioSpeech],
            "model={tts_id}"
        );
    }

    // 3) 反例安全红线：多模态对话音频模型、实时 Omni、Voxtral、MiniMax speech-02-hd 绝不标 Asr/Tts
    let catalog = builtin_public_model_catalog();
    for non_http_audio_id in [
        "gpt-audio",
        "openai/gpt-audio",
        "gpt-4o-audio-preview",
        "openai/gpt-4o-audio-preview",
        "qwen2.5-omni-realtime",
        "Qwen/Qwen2.5-Omni-Realtime",
        "voxtral-small",
        "mistralai/voxtral-small-24b-2507",
        "speech-02-hd",
        "MiniMax/speech-02-hd",
        "minimax-speech-02-hd",
    ] {
        let profile = infer_from_model_id(non_http_audio_id);
        assert!(
            !profile.capabilities.contains(&ModelCapability::Asr),
            "{non_http_audio_id} 绝不能标 Asr: {:?}",
            profile.capabilities
        );
        assert!(
            !profile.capabilities.contains(&ModelCapability::Tts),
            "{non_http_audio_id} 绝不能标 Tts: {:?}",
            profile.capabilities
        );
        assert!(
            !profile
                .endpoints
                .contains(&ModelEndpointKind::AudioTranscriptions),
            "{non_http_audio_id} 绝不能获得 AudioTranscriptions"
        );
        assert!(
            !profile.endpoints.contains(&ModelEndpointKind::AudioSpeech),
            "{non_http_audio_id} 绝不能获得 AudioSpeech"
        );

        let compat_entry =
            parse_compat_model_entry(&json!({"id": non_http_audio_id}), false).unwrap();
        let view = enrich_provider_model_for_view(
            &compat_entry,
            ProviderProtocolFamily::OpenAiCompat,
            None,
            None,
            catalog,
        );
        assert!(
            !view.detected_capabilities.contains(&ModelCapability::Asr),
            "{non_http_audio_id} 视图层绝不能标 Asr: {:?}",
            view.detected_capabilities
        );
        assert!(
            !view.detected_capabilities.contains(&ModelCapability::Tts),
            "{non_http_audio_id} 视图层绝不能标 Tts: {:?}",
            view.detected_capabilities
        );
    }

    // 4) -realtime / -filetrans 专用协议模型：保留概念能力标签供界面说明，绝不赋予普通 HTTP 音频端点且准入门禁严格拦截
    for (dedicated_id, expected_cap, slot) in [
        (
            "qwen-asr-realtime",
            ModelCapability::Asr,
            ModelSlotKind::VoiceAsr,
        ),
        (
            "paraformer-filetrans",
            ModelCapability::Asr,
            ModelSlotKind::VoiceAsr,
        ),
        (
            "distil-whisper-large-v3-realtime",
            ModelCapability::Asr,
            ModelSlotKind::VoiceAsr,
        ),
        (
            "indextts-2-realtime",
            ModelCapability::Tts,
            ModelSlotKind::VoiceTts,
        ),
        (
            "moss-ttsd-v0.5-filetrans",
            ModelCapability::Tts,
            ModelSlotKind::VoiceTts,
        ),
    ] {
        let profile = infer_from_model_id(dedicated_id);
        assert_eq!(
            profile.capabilities,
            vec![expected_cap],
            "{dedicated_id} 应保留概念能力标签"
        );
        assert!(
            profile.endpoints.is_empty(),
            "{dedicated_id} 绝不能赋予普通 HTTP 音频端点: {:?}",
            profile.endpoints
        );

        let rogue_compat = parse_compat_model_entry(
            &json!({
                "id": dedicated_id,
                "supported_endpoints": ["/v1/audio/transcriptions", "/v1/audio/speech"]
            }),
            false,
        )
        .unwrap();
        assert!(
            rogue_compat.supported_endpoints.is_empty(),
            "{dedicated_id} 即使网关声明音频端点也必须剥离: {:?}",
            rogue_compat.supported_endpoints
        );
        assert!(
            validate_slot_admission(
                slot,
                ProviderProtocolFamily::OpenAiCompat,
                "https://api.openai.com/v1",
                dedicated_id,
            )
            .is_err(),
            "{dedicated_id} 必须被槽位准入门禁拒绝"
        );
    }

    // 5) OpenRouter 上游元数据看图判定：必须同时满足输入含 image 且输出含 text；纯图进图出绝不标 Vision
    let or_models = json!({
        "data": [
            {
                "id": "qwen/qwen2.5-vl-72b-instruct",
                "architecture": {
                    "input_modalities": ["text", "image"],
                    "output_modalities": ["text"]
                },
                "supported_parameters": ["tools"]
            },
            {
                "id": "acme/ocr-image-to-text",
                "architecture": {
                    "input_modalities": ["image"],
                    "output_modalities": ["text"]
                }
            },
            {
                "id": "legacy/vision-via-modality-str",
                "architecture": {
                    "modality": "text+image->text"
                }
            },
            {
                "id": "empty-out-array/chat-via-modality-str",
                "architecture": {
                    "input_modalities": ["text"],
                    "output_modalities": [],
                    "modality": "text->text"
                }
            },
            {
                "id": "empty-both-arrays/vision-via-modality-str",
                "architecture": {
                    "input_modalities": [],
                    "output_modalities": [],
                    "modality": "text+image->text"
                }
            },
            {
                "id": "empty-both-arrays/img2img-via-modality-str",
                "architecture": {
                    "input_modalities": [],
                    "output_modalities": [],
                    "modality": "text+image->image"
                }
            },
            {
                "id": "black-forest-labs/flux-kontext-pro",
                "architecture": {
                    "input_modalities": ["text", "image"],
                    "output_modalities": ["image"]
                }
            },
            {
                "id": "acme/pure-img2img",
                "architecture": {
                    "input_modalities": ["image"],
                    "output_modalities": ["image"]
                }
            },
            {
                "id": "legacy/img2img-via-modality-str",
                "architecture": {
                    "modality": "image->image"
                }
            },
            {
                "id": "openai/gpt-4o",
                "architecture": {
                    "input_modalities": ["text", "image"]
                }
            },
            {
                "id": "black-forest-labs/flux-kontext-max",
                "architecture": {
                    "input_modalities": ["text", "image"]
                }
            },
            {
                "id": "acme/unknown-missing-out",
                "architecture": {
                    "input_modalities": ["image"]
                }
            }
        ]
    });
    let parsed_or = parse_openrouter_models(Some(&or_models), None);
    let find_or = |id: &str| parsed_or.iter().find(|m| m.id == id).unwrap();

    // 正例：图进文出（含数组模态与旧版 modality 字符串）均标 Vision
    let vlm = find_or("qwen/qwen2.5-vl-72b-instruct");
    assert!(vlm.detected_capabilities.contains(&ModelCapability::Chat));
    assert!(vlm.detected_capabilities.contains(&ModelCapability::Vision));
    assert!(
        vlm.detected_capabilities
            .contains(&ModelCapability::ToolUse)
    );
    assert_eq!(
        vlm.supported_endpoints,
        vec![ModelEndpointKind::ChatCompletions]
    );

    let ocr = find_or("acme/ocr-image-to-text");
    assert_eq!(ocr.detected_capabilities, vec![ModelCapability::Vision]);
    assert_eq!(
        ocr.supported_endpoints,
        vec![ModelEndpointKind::ChatCompletions]
    );

    let legacy_vlm = find_or("legacy/vision-via-modality-str");
    assert!(
        legacy_vlm
            .detected_capabilities
            .contains(&ModelCapability::Chat)
    );
    assert!(
        legacy_vlm
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );

    // 空模态数组不阻断 modality 字符串回退
    let empty_out_chat = find_or("empty-out-array/chat-via-modality-str");
    assert_eq!(
        empty_out_chat.detected_capabilities,
        vec![ModelCapability::Chat]
    );
    assert_eq!(
        empty_out_chat.supported_endpoints,
        vec![ModelEndpointKind::ChatCompletions]
    );
    assert_eq!(
        empty_out_chat.provenance,
        CapabilityProvenance::UpstreamMetadata
    );

    let empty_both_vlm = find_or("empty-both-arrays/vision-via-modality-str");
    assert!(
        empty_both_vlm
            .detected_capabilities
            .contains(&ModelCapability::Chat)
    );
    assert!(
        empty_both_vlm
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );

    // 反例：纯图进图出 / 文+图进图出绝不误标为 Vision（含空数组回退 modality 字符串）
    for pure_img_id in [
        "black-forest-labs/flux-kontext-pro",
        "acme/pure-img2img",
        "legacy/img2img-via-modality-str",
        "empty-both-arrays/img2img-via-modality-str",
    ] {
        let m = find_or(pure_img_id);
        assert!(
            !m.detected_capabilities.contains(&ModelCapability::Vision),
            "{pure_img_id} 纯图出模型绝不能误标 Vision: {:?}",
            m.detected_capabilities
        );
        assert!(
            !m.detected_capabilities.contains(&ModelCapability::Chat),
            "{pure_img_id} 纯图出模型绝不能误标 Chat: {:?}",
            m.detected_capabilities
        );
        assert_eq!(
            m.detected_capabilities,
            vec![ModelCapability::ImageGen, ModelCapability::ImageEdit],
            "{pure_img_id}"
        );
    }

    // 降级语义：上游完全未提供 output_modalities 时，已知对话识图模型保留 Vision，纯改图与未知单图入模型绝不盲标 Vision
    let fallback_gpt4o = find_or("openai/gpt-4o");
    assert!(
        fallback_gpt4o
            .detected_capabilities
            .contains(&ModelCapability::Chat)
    );
    assert!(
        fallback_gpt4o
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );

    let fallback_flux = find_or("black-forest-labs/flux-kontext-max");
    assert!(
        !fallback_flux
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert_eq!(
        fallback_flux.detected_capabilities,
        vec![ModelCapability::ImageGen, ModelCapability::ImageEdit]
    );

    let fallback_unknown = find_or("acme/unknown-missing-out");
    assert!(
        !fallback_unknown
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert_eq!(fallback_unknown.provenance, CapabilityProvenance::Unknown);
}
