//! 公开模型能力目录、models.dev 解析、泛化家族规则与视图动态叠加测试。

use moss_ai_protocol::capability::{
    CapabilityProvenance, ModelCapability, ModelEndpointKind, ProviderModelEntry,
    ProviderModelSource, infer_from_model_id, parse_compat_model_entry,
};
use moss_ai_protocol::model_catalog::{
    CatalogModelRecord, CatalogProviderOverride, MAX_MODELS_DEV_API_BYTES, ModelViewProvenance,
    PublicModelCatalog, PublicModelCatalogMeta, PublicModelCatalogSnapshot,
    builtin_public_model_catalog, enrich_provider_model_for_view, infer_model_maker,
    normalize_vendor_id, parse_models_dev_api_json,
};
use moss_ai_protocol::registry::{LocalGatewayPreset, ProviderProtocolFamily};
use serde_json::json;
use std::collections::BTreeMap;

fn empty_unknown_entry(id: &str) -> ProviderModelEntry {
    ProviderModelEntry {
        id: id.to_owned(),
        display_name: None,
        source: ProviderModelSource::Upstream,
        detected_capabilities: Vec::new(),
        supported_endpoints: Vec::new(),
        provenance: CapabilityProvenance::Unknown,
        capability_overrides: None,
    }
}

#[test]
fn builtin_snapshot_loads_cleanly_and_fixes_dashscope_and_kimi_vision_regressions() {
    let catalog = builtin_public_model_catalog();
    let meta: PublicModelCatalogMeta = catalog.meta();
    assert_eq!(meta.source, "models.dev");
    assert!(!meta.is_synced);
    assert!(
        meta.model_count >= 200,
        "内置快照模型数过少: {}",
        meta.model_count
    );
    assert_eq!(meta.model_count, catalog.model_count());
    assert_eq!(meta.generated_at, catalog.generated_at());

    // 1) 百炼 Qwen3.5+ / Qwen3-VL 识图回归：即使旧数据库存的是缺 vision 的 HeuristicRule 或 Unknown，视图必须补齐 Vision
    for id in ["qwen3.5-plus", "qwen3.5-flash", "qwen3-vl-plus"] {
        let mut stale_entry = empty_unknown_entry(id);
        stale_entry.detected_capabilities = vec![
            ModelCapability::Chat,
            ModelCapability::ToolUse,
            ModelCapability::Reasoning,
        ];
        stale_entry.supported_endpoints = vec![ModelEndpointKind::ChatCompletions];
        stale_entry.provenance = CapabilityProvenance::HeuristicRule;

        let view = enrich_provider_model_for_view(
            &stale_entry,
            ProviderProtocolFamily::DashScope,
            None,
            Some("dashscope"),
            catalog,
        );
        assert_eq!(view.provenance, ModelViewProvenance::PublicCatalog, "{id}");
        assert!(
            view.detected_capabilities
                .contains(&ModelCapability::Vision),
            "{id} 应识别为支持识图: {:?}",
            view.detected_capabilities
        );
        assert!(
            view.detected_capabilities
                .contains(&ModelCapability::ToolUse),
            "{id} 应识别为支持工具调用"
        );
        assert_eq!(view.maker.as_deref(), Some("Qwen"), "{id}");
        assert!(view.family.is_some(), "{id} 应含 family");
        assert!(view.release_date.is_some(), "{id} 应含 release_date");
        assert_eq!(
            view.supported_endpoints, stale_entry.supported_endpoints,
            "{id} 绝不能修改 supported_endpoints"
        );
    }

    // 百炼 qwen-vl-max（不在精简最新列表时通过启发式规则兜底，同样含 Vision）
    let qwen_vl_max = enrich_provider_model_for_view(
        &empty_unknown_entry("qwen-vl-max"),
        ProviderProtocolFamily::DashScope,
        None,
        Some("dashscope"),
        catalog,
    );
    assert!(
        qwen_vl_max
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert_eq!(qwen_vl_max.maker.as_deref(), Some("Qwen"));
    assert!(qwen_vl_max.supported_endpoints.is_empty());

    // 2) Kimi K2.5 / K2.6 / K3 / K3.1 Pro 识图回归（含剥日期后缀）
    for id in [
        "kimi-k2.5",
        "kimi-k2.6",
        "kimi-k3",
        "kimi-k3.1-pro",
        "moonshotai/Kimi-K2.5",
        "kimi-k3-2026-07-16",
    ] {
        let view = enrich_provider_model_for_view(
            &empty_unknown_entry(id),
            ProviderProtocolFamily::OpenAiCompat,
            None,
            Some("moonshot"),
            catalog,
        );
        assert_eq!(view.provenance, ModelViewProvenance::PublicCatalog, "{id}");
        assert!(
            view.detected_capabilities
                .contains(&ModelCapability::Vision),
            "{id} 应支持识图: {:?}",
            view.detected_capabilities
        );
        assert_eq!(view.maker.as_deref(), Some("Kimi"), "{id}");
    }

    // 3) 主力国产模型（GLM-5 / GLM-5.4 / MiniMax-M4 / DeepSeek-V4-Pro）从 Unknown 动态补齐
    for (id, vendor, expected_maker, need_vision) in [
        ("glm-5", "zhipu", "智谱", false),
        ("glm-5.4", "zhipu", "智谱", true),
        ("MiniMax-M4", "minimax", "MiniMax", true),
        ("deepseek-v4-pro", "deepseek", "DeepSeek", false),
    ] {
        let view = enrich_provider_model_for_view(
            &empty_unknown_entry(id),
            ProviderProtocolFamily::OpenAiCompat,
            None,
            Some(vendor),
            catalog,
        );
        assert_eq!(view.provenance, ModelViewProvenance::PublicCatalog, "{id}");
        assert!(view.detected_capabilities.contains(&ModelCapability::Chat));
        assert!(
            view.detected_capabilities
                .contains(&ModelCapability::ToolUse)
        );
        assert_eq!(
            view.detected_capabilities
                .contains(&ModelCapability::Vision),
            need_vision,
            "{id}"
        );
        assert_eq!(view.maker.as_deref(), Some(expected_maker), "{id}");
        assert!(view.context_window.is_some(), "{id} 原厂精确命中应有 ctx");
    }

    // 4) 跨厂商 ctx 冲突模型（deepseek-v4-pro / minimax-m4 / glm-5.4）在未知中转上返回 context_window = None，绝不瞎编
    for conflict_id in ["deepseek-v4-pro", "MiniMax-M4", "glm-5.4"] {
        let custom_view = enrich_provider_model_for_view(
            &empty_unknown_entry(conflict_id),
            ProviderProtocolFamily::OpenAiCompat,
            None,
            Some("custom_openai_compat"),
            catalog,
        );
        assert_eq!(
            custom_view.context_window, None,
            "{conflict_id} 在未知中转上存在跨源 ctx 冲突时必须返回 None"
        );
    }

    // 5) 版本分隔符精确命中（保留 ctx/release_date） vs 剥日期回退命中（Important #2：绝不借用基础款 ctx 与 release_date）
    let claude_dot = enrich_provider_model_for_view(
        &empty_unknown_entry("anthropic/claude-sonnet-4.6:free"),
        ProviderProtocolFamily::OpenAiCompat,
        None,
        Some("anthropic"),
        catalog,
    );
    assert_eq!(claude_dot.provenance, ModelViewProvenance::PublicCatalog);
    assert!(
        claude_dot
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert_eq!(claude_dot.maker.as_deref(), Some("Claude"));
    assert!(claude_dot.release_date.is_some());
    assert!(claude_dot.context_window.is_some());

    // 剥 -YYMMDD（261231 -> 2026-12-31）：继承能力与 family，context_window = None，release_date 取 ID 自带日期而非基础款日期
    let glm_dated = enrich_provider_model_for_view(
        &empty_unknown_entry("glm-5-4-261231"),
        ProviderProtocolFamily::OpenAiCompat,
        None,
        Some("volcengine"),
        catalog,
    );
    assert_eq!(glm_dated.provenance, ModelViewProvenance::PublicCatalog);
    assert!(
        glm_dated
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert_eq!(glm_dated.maker.as_deref(), Some("智谱"));
    assert_eq!(glm_dated.family.as_deref(), Some("glm"));
    assert_eq!(glm_dated.release_date.as_deref(), Some("2026-12-31"));
    assert_eq!(glm_dated.context_window, None);

    // 剥 -YYYY-MM-DD（2026-12-10）：release_date 取 2026-12-10 而非 kimi-k3 基础款日期，context_window = None
    let kimi_dated = enrich_provider_model_for_view(
        &empty_unknown_entry("kimi-k3-2026-12-10"),
        ProviderProtocolFamily::OpenAiCompat,
        None,
        Some("moonshot"),
        catalog,
    );
    assert_eq!(kimi_dated.provenance, ModelViewProvenance::PublicCatalog);
    assert!(
        kimi_dated
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert_eq!(kimi_dated.release_date.as_deref(), Some("2026-12-10"));
    assert_eq!(kimi_dated.context_window, None);

    // 剥 -latest 或无年份 -MM-DD：解析不出完整年份时 release_date 与 context_window 均为 None，绝不借用基础款
    for suffix_id in ["qwen3.5-plus-latest", "qwen3.5-plus-05-15"] {
        let stripped_view = enrich_provider_model_for_view(
            &empty_unknown_entry(suffix_id),
            ProviderProtocolFamily::DashScope,
            None,
            Some("dashscope"),
            catalog,
        );
        assert_eq!(
            stripped_view.provenance,
            ModelViewProvenance::PublicCatalog,
            "{suffix_id}"
        );
        assert!(
            stripped_view
                .detected_capabilities
                .contains(&ModelCapability::Vision),
            "{suffix_id}"
        );
        assert_eq!(stripped_view.release_date, None, "{suffix_id}");
        assert_eq!(stripped_view.context_window, None, "{suffix_id}");
    }

    // 6) 硅基流动粗粒度 chat 元数据（已由旧启发式补出 ToolUse/Reasoning 但仍漏 Vision）由目录补齐 Vision
    let sf_qwen35 = parse_compat_model_entry(
        &json!({"id": "Qwen/Qwen3.5-Plus", "sub_type": "chat"}),
        false,
    )
    .expect("解析成功");
    assert!(
        !sf_qwen35
            .detected_capabilities
            .contains(&ModelCapability::Vision),
        "纯启发式阶段尚未识别 qwen3.5-plus 视觉能力"
    );
    let sf_qwen35_view = enrich_provider_model_for_view(
        &sf_qwen35,
        ProviderProtocolFamily::OpenAiCompat,
        None,
        Some("siliconflow"),
        catalog,
    );
    assert_eq!(
        sf_qwen35_view.provenance,
        ModelViewProvenance::PublicCatalog
    );
    assert!(
        sf_qwen35_view
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert_eq!(
        sf_qwen35_view.supported_endpoints,
        sf_qwen35.supported_endpoints
    );

    // 7) Important #3：LocalGateway 仅 Ollama 视作权威上游；Magpie / One-API / CustomLoopback 粗粒度 chat 仍由目录补齐 Vision
    let local_coarse_entry = ProviderModelEntry {
        id: "qwen3.5-plus".to_owned(),
        display_name: None,
        source: ProviderModelSource::Upstream,
        detected_capabilities: vec![ModelCapability::Chat, ModelCapability::ToolUse],
        supported_endpoints: vec![ModelEndpointKind::ChatCompletions],
        provenance: CapabilityProvenance::UpstreamMetadata,
        capability_overrides: None,
    };
    let ollama_view = enrich_provider_model_for_view(
        &local_coarse_entry,
        ProviderProtocolFamily::LocalGateway,
        Some(LocalGatewayPreset::Ollama),
        Some("ollama"),
        catalog,
    );
    assert_eq!(
        ollama_view.provenance,
        ModelViewProvenance::UpstreamMetadata
    );
    assert_eq!(
        ollama_view.detected_capabilities,
        vec![ModelCapability::Chat, ModelCapability::ToolUse]
    );

    for (preset, vendor) in [
        (Some(LocalGatewayPreset::Magpie), Some("magpie")),
        (Some(LocalGatewayPreset::OneApi), Some("one_api")),
        (
            Some(LocalGatewayPreset::CustomLoopback),
            Some("custom_loopback"),
        ),
        (None, None),
    ] {
        let local_view = enrich_provider_model_for_view(
            &local_coarse_entry,
            ProviderProtocolFamily::LocalGateway,
            preset,
            vendor,
            catalog,
        );
        assert_eq!(
            local_view.provenance,
            ModelViewProvenance::PublicCatalog,
            "preset={preset:?}"
        );
        assert!(
            local_view
                .detected_capabilities
                .contains(&ModelCapability::Vision),
            "preset={preset:?} 应由目录补齐 Vision: {:?}",
            local_view.detected_capabilities
        );
        assert!(
            local_view
                .detected_capabilities
                .contains(&ModelCapability::Reasoning),
            "preset={preset:?} 应由目录补齐 Reasoning"
        );
    }
}

#[test]
fn parse_models_dev_api_json_matches_contract_and_rejects_malformed_input() {
    let raw = json!({
        "alibaba-cn": {
            "models": {
                "qwen3.5-plus": {
                    "name": "Qwen3.5 Plus",
                    "family": "qwen-plus",
                    "tool_call": true,
                    "reasoning": true,
                    "release_date": "2026-02-16",
                    "modalities": { "input": ["text", "image", "video"], "output": ["text"] },
                    "limit": { "context": 1_000_000.0 }
                },
                "deepseek-v4-pro": {
                    "name": "DeepSeek V4 Pro",
                    "family": "deepseek-pro",
                    "tool_call": true,
                    "reasoning": true,
                    "release_date": "2026-04-24",
                    "modalities": { "input": ["text"], "output": ["text"] },
                    "limit": { "context": 1_000_000 }
                },
                "qwen-vl-ocr": {
                    "name": "Qwen-VL OCR",
                    "family": "qwen-vl",
                    "release_date": "2024-10",
                    "modalities": { "input": ["text", "image"], "output": ["text"] },
                    "limit": { "context": 34096 }
                },
                "qwen3-asr-flash": {
                    "name": "Qwen3-ASR Flash",
                    "family": "qwen-asr-flash",
                    "modalities": { "input": ["audio"], "output": ["text"] },
                    "limit": { "context": 53248 }
                }
            }
        },
        "alibaba": {
            "models": {
                "qwen-vl-ocr": {
                    "name": "Qwen-VL OCR",
                    "family": "qwen-vl",
                    "release_date": "2024-10-28",
                    "modalities": { "input": ["text", "image"], "output": ["text"] },
                    "limit": { "context": 38192 }
                }
            }
        },
        "alibaba-token-plan-cn": {
            "models": {
                "wan2.7-image": {
                    "name": "Wan2.7 Image",
                    "release_date": "2026-05-29",
                    "modalities": { "input": ["text", "image"], "output": ["image"] },
                    "limit": { "context": 8192 }
                },
                "z-image-turbo": {
                    "name": "Z-Image Turbo",
                    "modalities": { "input": ["text", "image"], "output": ["image"] },
                    "limit": { "context": 8192 }
                },
                "happyhorse-1.1-t2v": {
                    "name": "HappyHorse T2V",
                    "modalities": { "input": ["text"], "output": ["video"] }
                }
            }
        },
        "deepseek": {
            "models": {
                "deepseek-v4-pro": {
                    "name": "DeepSeek V4 Pro",
                    "family": "deepseek-pro",
                    "tool_call": true,
                    "reasoning": true,
                    "release_date": "2026-08-13",
                    "modalities": { "input": ["text"], "output": ["text"] },
                    "limit": { "context": 1_048_576 }
                }
            }
        },
        "openai": {
            "models": {
                "gpt-4o": {
                    "name": "GPT-4o",
                    "family": "gpt",
                    "tool_call": true,
                    "reasoning": false,
                    "release_date": "2024-05-13",
                    "modalities": { "input": ["text", "image"], "output": ["text"] },
                    "limit": { "context": 128000 }
                },
                "gpt-4o-audio-preview": {
                    "name": "GPT-4o Audio",
                    "family": "gpt",
                    "tool_call": true,
                    "modalities": { "input": ["text", "audio"], "output": ["text", "audio"] },
                    "limit": { "context": 128000 }
                },
                "text-embedding-3-large": {
                    "name": "Embedding Large",
                    "modalities": { "input": ["text"], "output": ["text"] }
                }
            }
        },
        "openrouter": {
            "models": {
                "openai/gpt-4o": {
                    "name": "GPT-4o",
                    "family": "gpt",
                    "tool_call": true,
                    "reasoning": false,
                    "release_date": "2024-05-13",
                    "modalities": { "input": ["text", "image"], "output": ["text"] },
                    "limit": { "context": 128000 }
                },
                "openrouter/auto": {
                    "name": "Auto",
                    "modalities": { "input": ["text", "image"], "output": ["text", "image"] }
                },
                "meta-llama/llama-guard-4-12b": {
                    "name": "Llama Guard",
                    "modalities": { "input": ["text", "image"], "output": ["text"] }
                },
                "thinkingmachines/inkling": {
                    "name": "Inkling",
                    "family": "inkling",
                    "tool_call": true,
                    "modalities": { "input": ["text", "image"], "output": ["text"] },
                    "limit": { "context": 131072 }
                }
            }
        },
        "google": {
            "models": {
                "gemini-2.5-flash-preview-tts": {
                    "name": "Gemini TTS",
                    "modalities": { "input": ["text"], "output": ["audio"] },
                    "limit": { "context": 8192 }
                }
            }
        },
        "xai": {
            "models": {
                "grok-imagine-video": {
                    "name": "Grok Video",
                    "modalities": { "input": ["text", "image"], "output": ["video"] }
                }
            }
        }
    })
    .to_string();

    let snap = parse_models_dev_api_json(&raw, "2026-12-22").expect("解析成功");
    assert_eq!(snap.source, "models.dev");
    assert_eq!(snap.generated_at, "2026-12-22");

    // 1) 一致来源写顶层 ctx（含 1000000.0 整数字面量与 JS Number.isInteger 同口径），不写多余 p
    assert_eq!(snap.models["qwen3.5-plus"].ctx, Some(1_000_000));
    let gpt4o = &snap.models["gpt-4o"];
    assert_eq!(gpt4o.ctx, Some(128_000));
    assert!(gpt4o.p.is_empty());
    assert_eq!(
        gpt4o.c,
        vec![
            ModelCapability::Chat,
            ModelCapability::ToolUse,
            ModelCapability::Vision
        ]
    );

    // 2) 冲突来源省略顶层 ctx，各厂商写入精确 p[vendor]
    let dsv4 = &snap.models["deepseek-v4-pro"];
    assert_eq!(dsv4.ctx, None);
    assert_eq!(dsv4.r.as_deref(), Some("2026-08-13"));
    assert_eq!(dsv4.p["deepseek"].ctx, Some(1_048_576));
    assert_eq!(dsv4.p["dashscope"].ctx, Some(1_000_000));
    assert_eq!(dsv4.p["dashscope"].r.as_deref(), Some("2026-04-24"));

    // 3) 同厂商内部 ctx 冲突（alibaba vs alibaba-cn）不填顶层也不填 p[dashscope].ctx
    let ocr = &snap.models["qwen-vl-ocr"];
    assert_eq!(ocr.ctx, None);
    assert!(ocr.p.is_empty());
    assert_eq!(ocr.r.as_deref(), Some("2024-10-01"));

    // 4) 纯生图不误标 Vision；z-image 不标 ImageEdit；音频对话不标 Tts/Asr；纯 ASR/TTS 准确提取
    assert_eq!(
        snap.models["wan2.7-image"].c,
        vec![ModelCapability::ImageGen, ModelCapability::ImageEdit]
    );
    assert_eq!(
        snap.models["z-image-turbo"].c,
        vec![ModelCapability::ImageGen]
    );
    assert_eq!(
        snap.models["gpt-4o-audio-preview"].c,
        vec![ModelCapability::Chat, ModelCapability::ToolUse]
    );
    assert_eq!(snap.models["qwen3-asr-flash"].c, vec![ModelCapability::Asr]);
    assert_eq!(
        snap.models["gemini-2.5-flash-preview-tts"].c,
        vec![ModelCapability::Tts]
    );

    // 5) 非生成模型排除；inkling 不被 kling 误杀
    assert!(!snap.models.contains_key("text-embedding-3-large"));
    assert!(!snap.models.contains_key("happyhorse-1.1-t2v"));
    assert!(!snap.models.contains_key("grok-imagine-video"));
    assert!(!snap.models.contains_key("llama-guard-4-12b"));
    assert!(!snap.models.contains_key("auto"));
    assert!(snap.models.contains_key("inkling"));

    // 6) 严格拒绝空、畸形、非对象、空结果、非法日期与超限输入
    assert!(parse_models_dev_api_json("", "2026-12-22").is_err());
    assert!(parse_models_dev_api_json("[]", "2026-12-22").is_err());
    assert!(parse_models_dev_api_json("{}", "2026-12-22").is_err());
    assert!(parse_models_dev_api_json("{bad", "2026-12-22").is_err());
    assert!(parse_models_dev_api_json(&raw, "").is_err());
    assert!(parse_models_dev_api_json(&raw, "2026-12-22\n").is_err());
    assert!(parse_models_dev_api_json(&raw, "2026-12-22\u{0085}").is_err());

    let oversized = " ".repeat(MAX_MODELS_DEV_API_BYTES + 1);
    assert!(parse_models_dev_api_json(&oversized, "2026-12-22").is_err());

    // 7) 快照反序列化拒绝未知字段（如企图塞入 supported_endpoints）
    let rogue_snapshot = json!({
        "source": "models.dev",
        "generated_at": "2026-12-22",
        "models": {
            "gpt-4o": {
                "c": ["chat"],
                "supported_endpoints": ["chat_completions"]
            }
        }
    });
    assert!(serde_json::from_value::<PublicModelCatalogSnapshot>(rogue_snapshot).is_err());
}

#[test]
fn enrich_enforces_priority_and_safety_redlines() {
    let mut models = BTreeMap::new();
    let mut conflict_p = BTreeMap::new();
    conflict_p.insert(
        "dashscope".to_owned(),
        CatalogProviderOverride {
            c: None,
            ctx: Some(1_000_000),
            r: Some("2026-04-24".to_owned()),
        },
    );
    conflict_p.insert(
        "deepseek".to_owned(),
        CatalogProviderOverride {
            c: Some(vec![
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Vision,
                ModelCapability::Reasoning,
            ]),
            ctx: Some(1_048_576),
            r: None,
        },
    );
    models.insert(
        "deepseek-v4-flash".to_owned(),
        CatalogModelRecord {
            n: Some("DeepSeek V4 Flash".to_owned()),
            f: Some("deepseek-flash".to_owned()),
            r: Some("2026-12-14".to_owned()),
            c: vec![
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Reasoning,
            ],
            ctx: None,
            p: conflict_p,
        },
    );
    models.insert(
        "gpt-4o".to_owned(),
        CatalogModelRecord {
            n: Some("GPT-4o".to_owned()),
            f: Some("gpt".to_owned()),
            r: Some("2024-05-13".to_owned()),
            c: vec![
                ModelCapability::Chat,
                ModelCapability::ToolUse,
                ModelCapability::Vision,
            ],
            ctx: Some(128_000),
            p: BTreeMap::new(),
        },
    );
    models.insert(
        "qwen-image-2.0-pro".to_owned(),
        CatalogModelRecord {
            n: Some("Qwen Image 2.0 Pro".to_owned()),
            f: Some("qwen-image-pro".to_owned()),
            r: Some("2026-03-03".to_owned()),
            c: vec![ModelCapability::ImageGen],
            ctx: Some(8192),
            p: BTreeMap::new(),
        },
    );
    let catalog = PublicModelCatalog::from_snapshot(
        PublicModelCatalogSnapshot {
            source: "models.dev".to_owned(),
            generated_at: "2026-12-22".to_owned(),
            models,
        },
        false,
    );

    // 1) 最高优先级：user_override 保留 capability_overrides 与 supported_endpoints 原样，仍填展示元数据
    let mut overridden = empty_unknown_entry("gpt-4o");
    overridden.supported_endpoints = vec![ModelEndpointKind::ChatCompletions];
    overridden.capability_overrides = Some(vec![ModelCapability::Chat]);
    let view_ov = enrich_provider_model_for_view(
        &overridden,
        ProviderProtocolFamily::OpenAiCompat,
        None,
        Some("openai"),
        &catalog,
    );
    assert_eq!(view_ov.provenance, ModelViewProvenance::UserOverride);
    assert_eq!(view_ov.effective_capabilities(), &[ModelCapability::Chat]);
    assert_eq!(
        view_ov.capability_overrides,
        Some(vec![ModelCapability::Chat])
    );
    assert_eq!(
        view_ov.supported_endpoints,
        vec![ModelEndpointKind::ChatCompletions]
    );
    assert_eq!(view_ov.maker.as_deref(), Some("OpenAI"));
    assert_eq!(view_ov.context_window, Some(128_000));

    // 2) 权威上游（OpenRouter）绝不被目录覆盖能力
    let openrouter_entry = ProviderModelEntry {
        id: "openai/gpt-4o".to_owned(),
        display_name: Some("OpenRouter GPT-4o".to_owned()),
        source: ProviderModelSource::Upstream,
        detected_capabilities: vec![ModelCapability::Chat],
        supported_endpoints: vec![ModelEndpointKind::ChatCompletions],
        provenance: CapabilityProvenance::UpstreamMetadata,
        capability_overrides: None,
    };
    let view_or = enrich_provider_model_for_view(
        &openrouter_entry,
        ProviderProtocolFamily::OpenRouter,
        None,
        Some("openrouter"),
        &catalog,
    );
    assert_eq!(view_or.provenance, ModelViewProvenance::UpstreamMetadata);
    assert_eq!(view_or.detected_capabilities, vec![ModelCapability::Chat]);
    assert_eq!(view_or.display_name.as_deref(), Some("OpenRouter GPT-4o"));
    assert_eq!(view_or.maker.as_deref(), Some("OpenAI"));
    assert_eq!(view_or.context_window, Some(128_000));

    // 3) 粗粒度上游（如 SiliconFlow sub_type="chat"）由公开目录补齐 vision/tool_use/reasoning
    let sf_entry = parse_compat_model_entry(
        &json!({"id": "deepseek-ai/deepseek-v4-flash", "sub_type": "chat"}),
        false,
    )
    .expect("解析成功");
    assert_eq!(sf_entry.detected_capabilities, vec![ModelCapability::Chat]);
    let view_sf = enrich_provider_model_for_view(
        &sf_entry,
        ProviderProtocolFamily::OpenAiCompat,
        None,
        Some("siliconflow"),
        &catalog,
    );
    assert_eq!(view_sf.provenance, ModelViewProvenance::PublicCatalog);
    assert!(
        view_sf
            .detected_capabilities
            .contains(&ModelCapability::ToolUse)
    );
    assert!(
        view_sf
            .detected_capabilities
            .contains(&ModelCapability::Reasoning)
    );
    assert_eq!(view_sf.context_window, None);
    assert_eq!(view_sf.supported_endpoints, sf_entry.supported_endpoints);

    // 4) vendor_id 精确覆盖（deepseek vs dashscope）
    let view_ds = enrich_provider_model_for_view(
        &empty_unknown_entry("deepseek-v4-flash"),
        ProviderProtocolFamily::OpenAiCompat,
        None,
        Some("deepseek"),
        &catalog,
    );
    assert!(
        view_ds
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert_eq!(view_ds.context_window, Some(1_048_576));
    let view_ali = enrich_provider_model_for_view(
        &empty_unknown_entry("deepseek-v4-flash"),
        ProviderProtocolFamily::DashScope,
        None,
        Some("dashscope"),
        &catalog,
    );
    assert!(
        !view_ali
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert_eq!(view_ali.context_window, Some(1_000_000));
    assert_eq!(view_ali.release_date.as_deref(), Some("2026-04-24"));

    // 5) 专用生图规则识别的 ImageEdit 绝不被目录（仅含 ImageGen）抹掉，且 supported_endpoints 原样保留
    let img_entry = ProviderModelEntry {
        id: "qwen-image-2.0-pro".to_owned(),
        display_name: None,
        source: ProviderModelSource::Upstream,
        detected_capabilities: vec![ModelCapability::ImageGen, ModelCapability::ImageEdit],
        supported_endpoints: vec![ModelEndpointKind::DashscopeMultimodal],
        provenance: CapabilityProvenance::HeuristicRule,
        capability_overrides: None,
    };
    let view_img = enrich_provider_model_for_view(
        &img_entry,
        ProviderProtocolFamily::DashScope,
        None,
        Some("dashscope"),
        &catalog,
    );
    assert!(
        view_img
            .detected_capabilities
            .contains(&ModelCapability::ImageGen)
    );
    assert!(
        view_img
            .detected_capabilities
            .contains(&ModelCapability::ImageEdit)
    );
    assert_eq!(
        view_img.supported_endpoints,
        vec![ModelEndpointKind::DashscopeMultimodal]
    );

    // 6) 专用协议 DoubaoWs / EdgeTts / GptSovits / TypeSafe 绝不覆盖能力，仍填 maker
    for (protocol, id, caps, expected_maker) in [
        (
            ProviderProtocolFamily::DoubaoWs,
            "volc.bigasr.sauc.duration",
            vec![ModelCapability::Asr],
            "豆包",
        ),
        (
            ProviderProtocolFamily::EdgeTts,
            "edge-tts",
            vec![ModelCapability::Tts],
            "其他",
        ),
        (
            ProviderProtocolFamily::GptSovits,
            "gpt-4o", // 刻意用目录里存在的 ID 验证绝不覆盖
            vec![ModelCapability::Tts],
            "OpenAI",
        ),
        (ProviderProtocolFamily::TypeSafe, "gpt-4o", vec![], "OpenAI"),
    ] {
        let entry = ProviderModelEntry {
            id: id.to_owned(),
            display_name: None,
            source: ProviderModelSource::Upstream,
            detected_capabilities: caps.clone(),
            supported_endpoints: Vec::new(),
            provenance: CapabilityProvenance::HeuristicRule,
            capability_overrides: None,
        };
        let view = enrich_provider_model_for_view(&entry, protocol, None, None, &catalog);
        assert_eq!(view.detected_capabilities, caps, "{protocol:?}");
        assert_eq!(view.provenance, ModelViewProvenance::HeuristicRule);
        assert_eq!(view.maker.as_deref(), Some(expected_maker));
        assert_eq!(view.context_window, None);
    }

    // 7) 视图 JSON 序列化兼容旧字段并按 skip_serializing_if 省略空字段
    let unknown_view = enrich_provider_model_for_view(
        &empty_unknown_entry("acme/totally-unknown-999"),
        ProviderProtocolFamily::OpenAiCompat,
        None,
        None,
        &catalog,
    );
    assert_eq!(unknown_view.provenance, ModelViewProvenance::Unknown);
    assert!(unknown_view.detected_capabilities.is_empty());
    let serialized = serde_json::to_value(&unknown_view).expect("序列化成功");
    let obj = serialized.as_object().expect("JSON 对象");
    assert_eq!(obj["provenance"], "unknown");
    assert_eq!(obj["maker"], "其他");
    assert!(!obj.contains_key("display_name"));
    assert!(!obj.contains_key("family"));
    assert!(!obj.contains_key("release_date"));
    assert!(!obj.contains_key("context_window"));
    assert!(!obj.contains_key("detected_capabilities"));
    assert!(!obj.contains_key("supported_endpoints"));
    assert!(!obj.contains_key("capability_overrides"));
}

#[test]
fn generalized_chat_families_only_grant_chat_and_video_music_are_excluded() {
    // 1) 视频 / 音乐 / 护栏模型必须前置排除（空能力 + HeuristicRule）
    for excluded in [
        "sora",
        "sora-2",
        "veo-3.0-generate-preview",
        "kling-v2-master",
        "suno-v4",
        "udio-v1.5",
        "minimax-music-01",
        "wan2.6-t2v-plus",
        "wan2.1-i2v-turbo",
        "wan2.2-kf2v-flash",
        "wanx2.1-t2v-turbo",
        "happyhorse-1.1-r2v",
        "grok-imagine-video",
        "doubao-seedance-1-0-pro",
        "minimax-hailuo-02",
        "nova-reel-v1",
        "hunyuan-video-fast",
        "meta-llama/llama-guard-4-12b",
        "openai/gpt-oss-safeguard-20b",
    ] {
        let p = infer_from_model_id(excluded);
        assert!(
            p.capabilities.is_empty(),
            "非对话模型不应被标能力: {excluded} -> {:?}",
            p.capabilities
        );
        assert_eq!(
            p.provenance,
            CapabilityProvenance::HeuristicRule,
            "{excluded}"
        );
    }

    // 2) 泛化已知对话家族（未知新版本）只补 Chat，绝不瞎猜 ToolUse / Vision / Reasoning
    for chat_only in [
        "gpt-6-luna",
        "claude-fable-5-2",
        "qwen4-max",
        "qwen-flash",
        "qwen-long",
        "qwen-coder-plus",
        "qwen-math-72b",
        "deepseek-v4",
        "glm-5",
        "glm-6-turbo",
        "moonshot-v2-32k",
        "minimax-m4",
        "abab6.5s-chat",
        "doubao-1-5-pro-32k",
        "grok-4.6",
        "step-5",
        "mimo-v2.6-pro",
        "hunyuan-a13b-instruct",
        "ernie-5.5-flash",
        "llama-4-maverick",
        "mixtral-8x22b",
        "codestral-2501",
        "yi-lightning",
        "baichuan4-air",
        "internlm3-8b",
        "gemma-4-31b-it",
        "phi-4",
        "nova-pro-v1",
        "command-a",
        "sonar-pro",
    ] {
        let p = infer_from_model_id(chat_only);
        assert_eq!(
            p.capabilities,
            vec![ModelCapability::Chat],
            "未知新版本 {chat_only} 应仅补 Chat，绝不臆断其他能力: {:?}",
            p.capabilities
        );
        assert_eq!(p.endpoints, vec![ModelEndpointKind::ChatCompletions]);
        assert_eq!(p.provenance, CapabilityProvenance::HeuristicRule);
    }

    // Important #4：品牌前缀生图/改图/语音不误标为对话，且泛化对话规则跳过含非对话词段的 ID
    for image_gen_id in [
        "grok-imagine-image",
        "grok-2-image-1212",
        "doubao-seedream-3-0-t2i",
        "hunyuan-image-2.1",
        "nova-canvas-v1",
    ] {
        let p = infer_from_model_id(image_gen_id);
        assert_eq!(
            p.capabilities,
            vec![ModelCapability::ImageGen],
            "{image_gen_id} 应归为 ImageGen 而非对话"
        );
    }
    for image_edit_id in ["doubao-seededit-3-0-i2i", "step-1x-edit"] {
        let p = infer_from_model_id(image_edit_id);
        assert_eq!(
            p.capabilities,
            vec![ModelCapability::ImageEdit],
            "{image_edit_id} 应归为 ImageEdit 而非对话"
        );
    }
    for asr_id in ["step-asr-2", "stepaudio-2.5-asr"] {
        let p = infer_from_model_id(asr_id);
        assert_eq!(
            p.capabilities,
            vec![ModelCapability::Asr],
            "{asr_id} 应归为 Asr 而非对话"
        );
    }
    for non_chat_specialty in [
        "minimax-speech-02",
        "glm-5-voice",
        "doubao-audio-v2",
        "qwen4-t2i-preview",
        "deepseek-edit-v1",
        "nova-image-pro",
    ] {
        let p = infer_from_model_id(non_chat_specialty);
        assert!(
            !p.capabilities.contains(&ModelCapability::Chat),
            "{non_chat_specialty} 含非对话词段，泛化规则绝不可误标 Chat: {:?}",
            p.capabilities
        );
    }
}

#[test]
fn infer_model_maker_and_vendor_normalization_cover_all_brands() {
    let cases = [
        ("deepseek-v4-pro", None, "DeepSeek"),
        ("siliconflow/deepseek-r1-0528", None, "DeepSeek"),
        ("qwen3.5-plus", None, "Qwen"),
        ("qvq-72b-preview", None, "Qwen"),
        ("wan2.7-image", None, "Qwen"),
        ("cosyvoice-v3.5-flash", None, "Qwen"),
        ("ZHIPU/GLM-5.4", None, "智谱"),
        ("MiniMax/MiniMax-M4", None, "MiniMax"),
        ("abab6.5s-chat", None, "MiniMax"),
        ("stepfun/step-5", None, "阶跃星辰"),
        ("stepaudio-2.5-chat", None, "阶跃星辰"),
        ("alibaba/kimi-k2.5", None, "Kimi"),
        ("moonshot-v1-128k", None, "Kimi"),
        ("doubao-seed-2-0-pro-260215", None, "豆包"),
        ("volc.bigasr.sauc.duration", None, "豆包"),
        ("openai/gpt-4o", None, "OpenAI"),
        ("gpt-sovits", None, "其他"),
        ("o4-mini", None, "OpenAI"),
        ("anthropic/claude-sonnet-4-6", None, "Claude"),
        ("google/gemini-3.1-flash-image", None, "Gemini"),
        ("nano-banana-pro", None, "Gemini"),
        ("x-ai/grok-4.6", None, "xAI"),
        ("meta-llama/llama-3.3-70b-instruct", None, "Llama"),
        ("codellama-34b-instruct", None, "Llama"),
        ("mistralai/mistral-large-2512", None, "Mistral"),
        ("voxtral-small-2507", None, "Mistral"),
        ("custom-alias", Some("kimi"), "Kimi"),
        ("xiaomi/mimo-v2.6-pro", None, "其他"),
        ("acme/unknown-model", None, "其他"),
    ];
    for (id, fam, expected) in cases {
        assert_eq!(infer_model_maker(id, fam), expected, "id={id}");
    }

    assert_eq!(normalize_vendor_id("alibaba-cn"), Some("dashscope"));
    assert_eq!(normalize_vendor_id("dashscope"), Some("dashscope"));
    assert_eq!(normalize_vendor_id("zhipuai"), Some("zhipu"));
    assert_eq!(normalize_vendor_id("moonshotai"), Some("moonshot"));
    assert_eq!(normalize_vendor_id("ark"), Some("volcengine"));
    assert_eq!(normalize_vendor_id("gemini"), Some("google"));
    assert_eq!(normalize_vendor_id("siliconflow-cn"), Some("siliconflow"));
    assert_eq!(normalize_vendor_id("custom_openai_compat"), None);
}
