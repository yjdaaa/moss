use moss_ai_protocol::error::{FailureStage, UpstreamError, UpstreamErrorKind};
use moss_ai_protocol::registry::{
    AuthHeaderScheme, CredentialBindingScope, ImageApiDialect, KeyOwnership, KeyRequirement,
    LocalGatewayPreset, ModelSlotKind, ProviderProtocolFamily, SlotBinding, SlotExtras,
    validate_gemini_model_id, validate_model_id, validate_provider_id, validate_provider_name,
    validate_task_id,
};

#[test]
fn protocol_family_uses_explicit_wire_names_not_auto_snake_case() {
    let cases = [
        (ProviderProtocolFamily::OpenRouter, "\"openrouter\""),
        (ProviderProtocolFamily::TypeSafe, "\"typesafe\""),
        (ProviderProtocolFamily::OpenAiCompat, "\"openai_compat\""),
        (ProviderProtocolFamily::DashScope, "\"dashscope\""),
        (ProviderProtocolFamily::GeminiNative, "\"gemini_native\""),
        (ProviderProtocolFamily::LocalGateway, "\"local_gateway\""),
    ];
    for (variant, expected_json) in cases {
        let json = serde_json::to_string(&variant).unwrap();
        assert_eq!(json, expected_json);
        let back: ProviderProtocolFamily = serde_json::from_str(&json).unwrap();
        assert_eq!(back, variant);
    }
    assert_eq!(ProviderProtocolFamily::TypeSafe.as_str(), "typesafe");
    assert_eq!(
        ProviderProtocolFamily::TypeSafe.default_base_url(),
        "https://api.typesafe.ai/v1"
    );
}

#[test]
fn auth_header_scheme_decoupled_from_key_requirement() {
    assert_eq!(
        ProviderProtocolFamily::GeminiNative.auth_header_scheme(),
        AuthHeaderScheme::XGoogApiKey
    );
    assert!(!ProviderProtocolFamily::GeminiNative.allows_optional_key());
    assert_eq!(
        ProviderProtocolFamily::TypeSafe.auth_header_scheme(),
        AuthHeaderScheme::AuthorizationBearer
    );
    assert!(!ProviderProtocolFamily::TypeSafe.allows_optional_key());
    assert_eq!(
        ProviderProtocolFamily::LocalGateway.auth_header_scheme(),
        AuthHeaderScheme::AuthorizationBearer
    );
    assert!(ProviderProtocolFamily::LocalGateway.allows_optional_key());
    assert_eq!(
        LocalGatewayPreset::Ollama.default_key_requirement(),
        KeyRequirement::Optional
    );
    assert_eq!(
        LocalGatewayPreset::OneApi.default_key_requirement(),
        KeyRequirement::Required
    );
}

#[test]
fn slot_binding_supports_float_speed_and_rejects_unknown_fields() {
    let binding = SlotBinding::RegistryRef {
        provider_id: "prov_a1b2c3d4".to_owned(),
        model_id: "qwen3-tts-flash".to_owned(),
        expected_binding_scope: CredentialBindingScope {
            protocol: ProviderProtocolFamily::DashScope,
            canonical_origin: "https://dashscope.aliyuncs.com:443".to_owned(),
            approved_service_path_prefix: String::new(),
        },
        extras: SlotExtras {
            voice: Some("Cherry".to_owned()),
            speed: Some(1.15),
            edit_model_id: None,
            image_dialect: Some(ImageApiDialect::AsyncTask),
        },
        fallback: None,
    };
    let encoded = serde_json::to_string(&binding).unwrap();
    let decoded: SlotBinding = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, binding);

    // 未知字段必须被 #[serde(deny_unknown_fields)] 拦截（涵盖 legacy_standalone 与 registry_ref）
    assert_eq!(
        serde_json::to_string(&SlotBinding::LegacyStandalone {}).unwrap(),
        r#"{"mode":"legacy_standalone"}"#
    );
    let bad_legacy = r#"{"mode":"legacy_standalone","extra":true}"#;
    assert!(serde_json::from_str::<SlotBinding>(bad_legacy).is_err());

    let bad_ref = r#"{"mode":"registry_ref","provider_id":"prov_1","model_id":"m","expected_binding_scope":{"protocol":"openrouter","canonical_origin":"https://openrouter.ai:443","approved_service_path_prefix":""},"rogue":1}"#;
    assert!(serde_json::from_str::<SlotBinding>(bad_ref).is_err());

    let bad_scope = r#"{"protocol":"openrouter","canonical_origin":"https://openrouter.ai:443","approved_service_path_prefix":"","rogue":1}"#;
    assert!(serde_json::from_str::<CredentialBindingScope>(bad_scope).is_err());
}

#[test]
fn registry_key_ownership_blocks_legacy_jev_reveal_and_slot_fallback_scope() {
    assert!(!KeyOwnership::Registry.allows_legacy_jev_reveal());
    assert!(!KeyOwnership::LegacyDrawAi.allows_legacy_jev_reveal());
    assert!(KeyOwnership::LegacyJev.allows_legacy_jev_reveal());
    assert!(KeyOwnership::LegacyVoiceProfile.allows_legacy_jev_reveal());

    // 首版仅允许无状态文本槽配置单层备用槽
    assert!(ModelSlotKind::VoiceLlm.allows_fallback());
    assert!(ModelSlotKind::DrawText.allows_fallback());
    assert!(!ModelSlotKind::DrawImage.allows_fallback());
    assert!(!ModelSlotKind::VoiceVision.allows_fallback());
    assert!(!ModelSlotKind::VoiceTts.allows_fallback());
    assert!(!ModelSlotKind::VoiceAsr.allows_fallback());
    assert!(!ModelSlotKind::VoiceJev.allows_fallback());
    assert!(!ModelSlotKind::LaserFeedback.allows_fallback());
}

#[test]
fn validators_enforce_id_gemini_path_and_task_id_allowlists() {
    assert!(validate_provider_id("prov_0123abcd").is_ok());
    assert!(validate_provider_id("").is_err());
    assert!(validate_provider_id("PROV_UPPER").is_err());
    assert!(validate_provider_id("../escape").is_err());

    assert!(validate_provider_name("主力百炼").is_ok());
    assert!(validate_provider_name("   ").is_err());
    assert!(validate_provider_name("bad\nname").is_err());

    assert_eq!(
        validate_model_id("google/gemini-2.5-flash-image:free").unwrap(),
        "google/gemini-2.5-flash-image:free"
    );
    assert!(validate_model_id("bad model").is_err());

    // Gemini 单段路径防穿越与 :action 注入校验（M3）
    assert_eq!(
        validate_gemini_model_id("models/gemini-2.5-flash-image").unwrap(),
        "gemini-2.5-flash-image"
    );
    assert_eq!(
        validate_gemini_model_id("gemini-3-pro-image-preview").unwrap(),
        "gemini-3-pro-image-preview"
    );
    assert!(validate_gemini_model_id("../other").is_err());
    assert!(validate_gemini_model_id("foo/bar").is_err());
    assert!(validate_gemini_model_id("gemini-2.5-flash:embedContent").is_err());
    assert!(validate_gemini_model_id("models/a..b").is_err());

    // 异步 task_id 白名单校验
    assert_eq!(validate_task_id("task_123-ABC").unwrap(), "task_123-ABC");
    assert!(validate_task_id("").is_err());
    assert!(validate_task_id("../tasks/other").is_err());
    assert!(validate_task_id("task?foo=1").is_err());
    assert!(validate_task_id(&"a".repeat(129)).is_err());
}

#[test]
fn assertion_a07_http_400_with_error_body_read_timeout_never_allows_failover() {
    // 断言 A07：收到 HTTP 400 响应头后即便错误体读取卡死超时，仍必须保持确定性拒绝、备用请求 0 次
    for status in [400, 401, 402, 403, 404, 422] {
        let err = UpstreamError::http_status(status, FailureStage::ErrorBodyRead, "读取错误体超时");
        assert_eq!(err.kind, UpstreamErrorKind::HttpStatus);
        assert_eq!(err.raw_status, Some(status));
        assert!(err.is_deterministic_rejection());
        assert!(
            !err.allows_stateless_failover(),
            "HTTP {status} 在 ErrorBodyRead 阶段绝不能允许切备"
        );
    }

    // HTTP 200 内嵌错误同样禁止切备
    let embedded = UpstreamError::embedded_error(FailureStage::ResponseHeaders, "余额不足");
    assert!(embedded.is_deterministic_rejection());
    assert!(!embedded.allows_stateless_failover());

    // 瞬态 429 / 5xx / 建连失败 / 纯首字超时在无副作用时允许无状态切备
    assert!(
        UpstreamError::http_status(429, FailureStage::ResponseHeaders, "限流")
            .allows_stateless_failover()
    );
    assert!(
        UpstreamError::http_status(503, FailureStage::ResponseHeaders, "服务不可用")
            .allows_stateless_failover()
    );
    assert!(UpstreamError::connect_failed("连接被拒绝").allows_stateless_failover());
    assert!(UpstreamError::first_token_timeout("首字超时").allows_stateless_failover());

    // 一旦已吐出输出或已产生外部副作用或已取消，立即禁止切备
    let mut after_output = UpstreamError::http_status(502, FailureStage::StreamBody, "中途断流");
    after_output.emitted_output = true;
    assert!(!after_output.allows_stateless_failover());

    let mut after_tool = UpstreamError::first_token_timeout("二轮超时");
    after_tool.external_side_effect = true;
    assert!(!after_tool.allows_stateless_failover());

    assert!(!UpstreamError::cancelled(FailureStage::PollTask, true).allows_stateless_failover());
}

#[test]
fn model_id_rejects_dot_segments_and_http_status_failover_guards_stateful_stages() {
    // Minor #1: 拒绝单点、双点与首尾斜杠空段
    for bad in [
        "../../admin",
        "a/../b",
        ".",
        "models/.",
        "/leading",
        "trailing/",
        "a//b",
    ] {
        assert!(
            validate_model_id(bad).is_err(),
            "validate_model_id 应拦截: {bad}"
        );
    }
    for bad_gemini in [".", "models/.", ".hidden", "-leading-dash"] {
        assert!(
            validate_gemini_model_id(bad_gemini).is_err(),
            "validate_gemini_model_id 应拦截: {bad_gemini}"
        );
    }

    // Minor #2: 异步轮询、媒体下载与中途断流阶段的 5xx 绝不允许无状态切备，但 429/503 在 ErrorBodyRead 阶段仍允许切备
    assert!(
        UpstreamError::http_status(503, FailureStage::ErrorBodyRead, "读取 503 错误体超时")
            .allows_stateless_failover()
    );
    assert!(
        UpstreamError::http_status(429, FailureStage::ErrorBodyRead, "读取 429 错误体完成")
            .allows_stateless_failover()
    );
    for stage in [
        FailureStage::PollTask,
        FailureStage::MediaDownload,
        FailureStage::StreamBody,
    ] {
        let err = UpstreamError::http_status(503, stage, "有状态阶段服务不可用");
        assert!(
            !err.allows_stateless_failover(),
            "{stage:?} 阶段的 HTTP 503 绝不应允许无状态切备"
        );
    }
}
