//! AI 协议层黄金基线快照测试（基线提交 `548535a2`）。
//!
//! 锁定终局协议架构重构前的精确不变量：
//! - 全部 9 个 `ProviderProtocolFamily` 元数据、单鉴权头不变量与线缆名；
//! - 全部 4 个 `LocalGatewayPreset` 与全部 8 个 `ModelSlotKind` 规则；
//! - 代表性 URL（含 `wss://`、仅回环 `ws://`、`gpt_sovits` 私网/回环 `http://` 与 `/tts` 剥尾）在 `compute_binding_scope`、
//!   `compute_effective_request_scope`、`chat_only_gateway_name`、`is_openrouter_https_url`、`is_typesafe_https_url`、
//!   `is_edge_tts_official_wss_url`、`is_alibaba_compat_host` 下的精确输出表；
//! - `n240` 百炼万相 2.7 / Z-Image / Omni / TTS / ASR 协议分流与音频门禁基线。

use moss_ai_protocol::capability::{
    CapabilityProvenance, ModelCapability, ModelEndpointKind, infer_from_model_id,
};
use moss_ai_protocol::image_async_task::{DashScopeImageRoute, resolve_dashscope_image_route};
use moss_ai_protocol::registry::{
    AuthHeaderScheme, CredentialBindingScope, KeyRequirement, LocalGatewayPreset, ModelSlotKind,
    ProviderProtocolFamily,
};
use moss_ai_protocol::url::{
    UrlValidationError, chat_only_gateway_name, compute_binding_scope,
    compute_effective_request_scope, dashscope_api_base_url, dashscope_tts_url_for_model,
    gpt_sovits_tts_url, is_alibaba_compat_host, is_edge_tts_official_wss_url,
    is_openrouter_https_url, is_token_plan_host, is_typesafe_https_url, validate_http_audio_model,
    validate_whisper_endpoint,
};

struct ProtocolFamilySnapshot {
    family: ProviderProtocolFamily,
    as_str: &'static str,
    auth_header_scheme: AuthHeaderScheme,
    auth_header_json: &'static str,
    allows_optional_key: bool,
    default_base_url: &'static str,
    serde_json: &'static str,
}

#[test]
fn protocol_family_golden_snapshot_covers_all_thirteen_variants() {
    use AuthHeaderScheme::{
        AuthorizationBearer, AuthorizationRaw, AuthorizationToken, DoubaoApiKeyOrPair,
        None as NoAuthHeader, XGoogApiKey, XiApiKey,
    };
    use ProviderProtocolFamily::{
        AssemblyAi, DashScope, Deepgram, DoubaoWs, EdgeTts, ElevenLabs, FishAudio, GeminiNative,
        GptSovits, LocalGateway, OpenAiCompat, OpenRouter, TypeSafe,
    };

    const TABLE: [ProtocolFamilySnapshot; 13] = [
        ProtocolFamilySnapshot {
            family: OpenRouter,
            as_str: "openrouter",
            auth_header_scheme: AuthorizationBearer,
            auth_header_json: "\"authorization_bearer\"",
            allows_optional_key: false,
            default_base_url: "https://openrouter.ai/api/v1",
            serde_json: "\"openrouter\"",
        },
        ProtocolFamilySnapshot {
            family: TypeSafe,
            as_str: "typesafe",
            auth_header_scheme: AuthorizationBearer,
            auth_header_json: "\"authorization_bearer\"",
            allows_optional_key: false,
            default_base_url: "https://api.typesafe.ai/v1",
            serde_json: "\"typesafe\"",
        },
        ProtocolFamilySnapshot {
            family: OpenAiCompat,
            as_str: "openai_compat",
            auth_header_scheme: AuthorizationBearer,
            auth_header_json: "\"authorization_bearer\"",
            allows_optional_key: false,
            default_base_url: "https://api.openai.com/v1",
            serde_json: "\"openai_compat\"",
        },
        ProtocolFamilySnapshot {
            family: DashScope,
            as_str: "dashscope",
            auth_header_scheme: AuthorizationBearer,
            auth_header_json: "\"authorization_bearer\"",
            allows_optional_key: false,
            default_base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
            serde_json: "\"dashscope\"",
        },
        ProtocolFamilySnapshot {
            family: GeminiNative,
            as_str: "gemini_native",
            auth_header_scheme: XGoogApiKey,
            auth_header_json: "\"x_goog_api_key\"",
            allows_optional_key: false,
            default_base_url: "https://generativelanguage.googleapis.com",
            serde_json: "\"gemini_native\"",
        },
        ProtocolFamilySnapshot {
            family: LocalGateway,
            as_str: "local_gateway",
            auth_header_scheme: AuthorizationBearer,
            auth_header_json: "\"authorization_bearer\"",
            allows_optional_key: true,
            default_base_url: "http://127.0.0.1:3425/v1",
            serde_json: "\"local_gateway\"",
        },
        ProtocolFamilySnapshot {
            family: DoubaoWs,
            as_str: "doubao_ws",
            auth_header_scheme: DoubaoApiKeyOrPair,
            auth_header_json: "\"doubao_api_key_or_pair\"",
            allows_optional_key: false,
            default_base_url: "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
            serde_json: "\"doubao_ws\"",
        },
        ProtocolFamilySnapshot {
            family: EdgeTts,
            as_str: "edge_tts",
            auth_header_scheme: NoAuthHeader,
            auth_header_json: "\"none\"",
            allows_optional_key: true,
            default_base_url: "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
            serde_json: "\"edge_tts\"",
        },
        ProtocolFamilySnapshot {
            family: GptSovits,
            as_str: "gpt_sovits",
            auth_header_scheme: AuthorizationBearer,
            auth_header_json: "\"authorization_bearer\"",
            allows_optional_key: true,
            default_base_url: "http://127.0.0.1:9880",
            serde_json: "\"gpt_sovits\"",
        },
        ProtocolFamilySnapshot {
            family: Deepgram,
            as_str: "deepgram",
            auth_header_scheme: AuthorizationToken,
            auth_header_json: "\"authorization_token\"",
            allows_optional_key: false,
            default_base_url: "wss://api.deepgram.com/v1/listen",
            serde_json: "\"deepgram\"",
        },
        ProtocolFamilySnapshot {
            family: FishAudio,
            as_str: "fish_audio",
            auth_header_scheme: AuthorizationBearer,
            auth_header_json: "\"authorization_bearer\"",
            allows_optional_key: false,
            default_base_url: "https://api.fish.audio",
            serde_json: "\"fish_audio\"",
        },
        ProtocolFamilySnapshot {
            family: ElevenLabs,
            as_str: "elevenlabs",
            auth_header_scheme: XiApiKey,
            auth_header_json: "\"xi_api_key\"",
            allows_optional_key: false,
            default_base_url: "https://api.elevenlabs.io",
            serde_json: "\"elevenlabs\"",
        },
        ProtocolFamilySnapshot {
            family: AssemblyAi,
            as_str: "assemblyai",
            auth_header_scheme: AuthorizationRaw,
            auth_header_json: "\"authorization_raw\"",
            allows_optional_key: false,
            default_base_url: "wss://streaming.assemblyai.com/v3/ws",
            serde_json: "\"assemblyai\"",
        },
    ];

    let mut seen_mask: u16 = 0;
    let mut seen_auth_mask: u8 = 0;
    for row in &TABLE {
        let bit: u16 = match row.family {
            OpenRouter => 1 << 0,
            TypeSafe => 1 << 1,
            OpenAiCompat => 1 << 2,
            DashScope => 1 << 3,
            GeminiNative => 1 << 4,
            LocalGateway => 1 << 5,
            DoubaoWs => 1 << 6,
            EdgeTts => 1 << 7,
            GptSovits => 1 << 8,
            Deepgram => 1 << 9,
            FishAudio => 1 << 10,
            ElevenLabs => 1 << 11,
            AssemblyAi => 1 << 12,
        };
        assert_eq!(seen_mask & bit, 0, "重复快照协议族: {:?}", row.family);
        seen_mask |= bit;

        let auth_bit: u8 = match row.family.auth_header_scheme() {
            AuthorizationBearer => 1 << 0,
            XGoogApiKey => 1 << 1,
            DoubaoApiKeyOrPair => 1 << 2,
            NoAuthHeader => 1 << 3,
            AuthorizationToken => 1 << 4,
            AuthorizationRaw => 1 << 5,
            XiApiKey => 1 << 6,
        };
        seen_auth_mask |= auth_bit;

        assert_eq!(row.family.as_str(), row.as_str);
        assert_eq!(row.family.auth_header_scheme(), row.auth_header_scheme);
        assert_eq!(
            serde_json::to_string(&row.family.auth_header_scheme()).unwrap(),
            row.auth_header_json
        );
        let decoded_auth: AuthHeaderScheme = serde_json::from_str(row.auth_header_json).unwrap();
        assert_eq!(decoded_auth, row.auth_header_scheme);

        assert_eq!(row.family.allows_optional_key(), row.allows_optional_key);
        assert_eq!(row.family.default_base_url(), row.default_base_url);
        assert_eq!(serde_json::to_string(&row.family).unwrap(), row.serde_json);
        let decoded: ProviderProtocolFamily = serde_json::from_str(row.serde_json).unwrap();
        assert_eq!(decoded, row.family);
    }
    assert_eq!(seen_mask, 0b1_1111_1111_1111, "必须穷举全部 13 个协议族");
    assert_eq!(
        seen_auth_mask, 0b111_1111,
        "必须覆盖全部 7 种单一鉴权头方案"
    );
}

struct LocalGatewayPresetSnapshot {
    preset: LocalGatewayPreset,
    serde_json: &'static str,
    default_base_url: &'static str,
    default_key_requirement: KeyRequirement,
    key_req_json: &'static str,
    expected_origin: &'static str,
}

#[test]
fn local_gateway_presets_and_slot_kinds_golden_snapshot() {
    use KeyRequirement::{Optional, Required};
    use LocalGatewayPreset::{CustomLoopback, Magpie, Ollama, OneApi};

    const PRESETS: [LocalGatewayPresetSnapshot; 4] = [
        LocalGatewayPresetSnapshot {
            preset: Magpie,
            serde_json: "\"magpie\"",
            default_base_url: "http://127.0.0.1:3425/v1",
            default_key_requirement: Optional,
            key_req_json: "\"optional\"",
            expected_origin: "http://127.0.0.1:3425",
        },
        LocalGatewayPresetSnapshot {
            preset: Ollama,
            serde_json: "\"ollama\"",
            default_base_url: "http://127.0.0.1:11434/v1",
            default_key_requirement: Optional,
            key_req_json: "\"optional\"",
            expected_origin: "http://127.0.0.1:11434",
        },
        LocalGatewayPresetSnapshot {
            preset: OneApi,
            serde_json: "\"one_api\"",
            default_base_url: "http://127.0.0.1:3000/v1",
            default_key_requirement: Required,
            key_req_json: "\"required\"",
            expected_origin: "http://127.0.0.1:3000",
        },
        LocalGatewayPresetSnapshot {
            preset: CustomLoopback,
            serde_json: "\"custom_loopback\"",
            default_base_url: "http://127.0.0.1:8080/v1",
            default_key_requirement: Optional,
            key_req_json: "\"optional\"",
            expected_origin: "http://127.0.0.1:8080",
        },
    ];

    let mut seen_preset_mask: u8 = 0;
    for row in &PRESETS {
        let bit = match row.preset {
            Magpie => 1 << 0,
            Ollama => 1 << 1,
            OneApi => 1 << 2,
            CustomLoopback => 1 << 3,
        };
        assert_eq!(seen_preset_mask & bit, 0, "重复快照预设: {:?}", row.preset);
        seen_preset_mask |= bit;

        assert_eq!(row.preset.default_base_url(), row.default_base_url);
        assert_eq!(
            row.preset.default_key_requirement(),
            row.default_key_requirement
        );
        assert_eq!(serde_json::to_string(&row.preset).unwrap(), row.serde_json);
        let decoded: LocalGatewayPreset = serde_json::from_str(row.serde_json).unwrap();
        assert_eq!(decoded, row.preset);

        assert_eq!(
            serde_json::to_string(&row.default_key_requirement).unwrap(),
            row.key_req_json
        );
        let scope =
            compute_binding_scope(ProviderProtocolFamily::LocalGateway, row.default_base_url)
                .unwrap();
        assert_eq!(scope.canonical_origin, row.expected_origin);
        assert_eq!(scope.approved_service_path_prefix, "");
    }
    assert_eq!(seen_preset_mask, 0b1111, "必须穷举全部 4 个本机网关预设");

    use ModelSlotKind::{
        DrawImage, DrawText, LaserFeedback, VoiceAsr, VoiceJev, VoiceLlm, VoiceTts, VoiceVision,
    };
    const SLOTS: [(ModelSlotKind, &str, &str, bool); 8] = [
        (DrawImage, "draw_image", "\"draw_image\"", false),
        (DrawText, "draw_text", "\"draw_text\"", true),
        (LaserFeedback, "laser_feedback", "\"laser_feedback\"", false),
        (VoiceLlm, "voice_llm", "\"voice_llm\"", true),
        (VoiceVision, "voice_vision", "\"voice_vision\"", false),
        (VoiceTts, "voice_tts", "\"voice_tts\"", false),
        (VoiceAsr, "voice_asr", "\"voice_asr\"", false),
        (VoiceJev, "voice_jev", "\"voice_jev\"", false),
    ];
    let mut seen_slot_mask: u8 = 0;
    for (slot, as_str, wire_json, allows_fallback) in SLOTS {
        let bit = match slot {
            DrawImage => 1 << 0,
            DrawText => 1 << 1,
            LaserFeedback => 1 << 2,
            VoiceLlm => 1 << 3,
            VoiceVision => 1 << 4,
            VoiceTts => 1 << 5,
            VoiceAsr => 1 << 6,
            VoiceJev => 1 << 7,
        };
        assert_eq!(seen_slot_mask & bit, 0, "重复快照槽位: {slot:?}");
        seen_slot_mask |= bit;

        assert_eq!(slot.as_str(), as_str);
        assert_eq!(slot.allows_fallback(), allows_fallback);
        assert_eq!(serde_json::to_string(&slot).unwrap(), wire_json);
        let decoded: ModelSlotKind = serde_json::from_str(wire_json).unwrap();
        assert_eq!(decoded, slot);
    }
    assert_eq!(seen_slot_mask, 0xFF, "必须穷举全部 8 个业务槽位");
}

struct ScopeSnapshotRow {
    protocol: ProviderProtocolFamily,
    url: &'static str,
    expected_origin: &'static str,
    binding_prefix: &'static str,
    effective_prefix: &'static str,
}

#[test]
fn url_binding_scope_and_effective_request_scope_golden_snapshot_table() {
    use ProviderProtocolFamily::{
        DashScope, DoubaoWs, EdgeTts, GeminiNative, GptSovits, LocalGateway, OpenAiCompat,
        OpenRouter, TypeSafe,
    };

    const CASES: &[ScopeSnapshotRow] = &[
        // OpenRouter（裸域、基础路径、各操作尾缀与多租户中转）
        ScopeSnapshotRow {
            protocol: OpenRouter,
            url: "https://openrouter.ai",
            expected_origin: "https://openrouter.ai:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: OpenRouter,
            url: "https://openrouter.ai/api/v1",
            expected_origin: "https://openrouter.ai:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: OpenRouter,
            url: "https://openrouter.ai/api/v1/chat/completions",
            expected_origin: "https://openrouter.ai:443",
            binding_prefix: "/api/v1/chat/completions",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: OpenRouter,
            url: "https://openrouter.ai/api/v1/images/generations",
            expected_origin: "https://openrouter.ai:443",
            binding_prefix: "/api/v1/images/generations",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: OpenRouter,
            url: "https://openrouter.ai/api/v1/images/edits",
            expected_origin: "https://openrouter.ai:443",
            binding_prefix: "/api/v1/images/edits",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: OpenRouter,
            url: "https://openrouter.ai/api/v1/images/models",
            expected_origin: "https://openrouter.ai:443",
            binding_prefix: "/api/v1/images/models",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: OpenRouter,
            url: "https://openrouter.ai/api/v1/key",
            expected_origin: "https://openrouter.ai:443",
            binding_prefix: "/api/v1/key",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: OpenRouter,
            url: "https://openrouter.ai/api/alpha/decisions",
            expected_origin: "https://openrouter.ai:443",
            binding_prefix: "/api/alpha/decisions",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: OpenRouter,
            url: "https://relay.example/tenant-a/api/v1",
            expected_origin: "https://relay.example:443",
            binding_prefix: "/tenant-a",
            effective_prefix: "/tenant-a",
        },
        ScopeSnapshotRow {
            protocol: OpenRouter,
            url: "https://relay.example/tenant/images/api/v1",
            expected_origin: "https://relay.example:443",
            binding_prefix: "/tenant/images",
            effective_prefix: "/tenant/images",
        },
        // TypeSafe（官方直连、/v1/systemone 双向归一、操作尾缀与租户隔离）
        ScopeSnapshotRow {
            protocol: TypeSafe,
            url: "https://api.typesafe.ai",
            expected_origin: "https://api.typesafe.ai:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: TypeSafe,
            url: "https://api.typesafe.ai/v1",
            expected_origin: "https://api.typesafe.ai:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: TypeSafe,
            url: "https://api.typesafe.ai/v1/systemone",
            expected_origin: "https://api.typesafe.ai:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: TypeSafe,
            url: "https://api.typesafe.ai/systemone",
            expected_origin: "https://api.typesafe.ai:443",
            binding_prefix: "/systemone",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: TypeSafe,
            url: "https://api.typesafe.ai/v1/models",
            expected_origin: "https://api.typesafe.ai:443",
            binding_prefix: "/v1/models",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: TypeSafe,
            url: "https://relay.example/tenant-a/v1",
            expected_origin: "https://relay.example:443",
            binding_prefix: "/tenant-a",
            effective_prefix: "/tenant-a",
        },
        ScopeSnapshotRow {
            protocol: TypeSafe,
            url: "https://relay.example/tenant/systemone/v1/systemone",
            expected_origin: "https://relay.example:443",
            binding_prefix: "/tenant/systemone",
            effective_prefix: "/tenant/systemone",
        },
        // DashScope（国内 + 国际 + 千问 MaaS + Token Plan + 操作尾缀 + 租户前缀保留）
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://dashscope.aliyuncs.com",
            expected_origin: "https://dashscope.aliyuncs.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
            expected_origin: "https://dashscope.aliyuncs.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://dashscope.aliyuncs.com/api/v1",
            expected_origin: "https://dashscope.aliyuncs.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
            expected_origin: "https://dashscope-intl.aliyuncs.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://maas.qianwenaiapi.com/compatible-mode/v1",
            expected_origin: "https://maas.qianwenaiapi.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
            expected_origin: "https://token-plan.maas.qianwenaiapi.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
            expected_origin: "https://dashscope.aliyuncs.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://dashscope.aliyuncs.com/api/v1/services/aigc/multimodal-generation/generation",
            expected_origin: "https://dashscope.aliyuncs.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://dashscope.aliyuncs.com/api/v1/services/aigc/image-generation/generation",
            expected_origin: "https://dashscope.aliyuncs.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://dashscope.aliyuncs.com/api/v1/services/aigc/text2image/image-synthesis",
            expected_origin: "https://dashscope.aliyuncs.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://dashscope.aliyuncs.com/api/v1/services/audio/tts/SpeechSynthesizer",
            expected_origin: "https://dashscope.aliyuncs.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://dashscope.aliyuncs.com/api/v1/tasks/task_abc_01",
            expected_origin: "https://dashscope.aliyuncs.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://relay.example/tenant-a/compatible-mode/v1",
            expected_origin: "https://relay.example:443",
            binding_prefix: "/tenant-a",
            effective_prefix: "/tenant-a",
        },
        ScopeSnapshotRow {
            protocol: DashScope,
            url: "https://relay.example/tenant/models/compatible-mode/v1",
            expected_origin: "https://relay.example:443",
            binding_prefix: "/tenant/models",
            effective_prefix: "/tenant/models",
        },
        // OpenAiCompat（OpenAI、火山方舟按量/Coding、自定义中转与操作尾缀）
        ScopeSnapshotRow {
            protocol: OpenAiCompat,
            url: "https://api.openai.com/v1",
            expected_origin: "https://api.openai.com:443",
            binding_prefix: "/v1",
            effective_prefix: "/v1",
        },
        ScopeSnapshotRow {
            protocol: OpenAiCompat,
            url: "https://api.openai.com/v1/chat/completions",
            expected_origin: "https://api.openai.com:443",
            binding_prefix: "/v1/chat/completions",
            effective_prefix: "/v1",
        },
        ScopeSnapshotRow {
            protocol: OpenAiCompat,
            url: "https://api.openai.com/v1/audio/transcriptions",
            expected_origin: "https://api.openai.com:443",
            binding_prefix: "/v1/audio/transcriptions",
            effective_prefix: "/v1",
        },
        ScopeSnapshotRow {
            protocol: OpenAiCompat,
            url: "https://api.openai.com/v1/audio/speech",
            expected_origin: "https://api.openai.com:443",
            binding_prefix: "/v1/audio/speech",
            effective_prefix: "/v1",
        },
        ScopeSnapshotRow {
            protocol: OpenAiCompat,
            url: "https://api.openai.com/v1/responses",
            expected_origin: "https://api.openai.com:443",
            binding_prefix: "/v1/responses",
            effective_prefix: "/v1",
        },
        ScopeSnapshotRow {
            protocol: OpenAiCompat,
            url: "https://ark.cn-beijing.volces.com/api/v3",
            expected_origin: "https://ark.cn-beijing.volces.com:443",
            binding_prefix: "/api/v3",
            effective_prefix: "/api/v3",
        },
        ScopeSnapshotRow {
            protocol: OpenAiCompat,
            url: "https://ark.cn-beijing.volces.com/api/coding/v3",
            expected_origin: "https://ark.cn-beijing.volces.com:443",
            binding_prefix: "/api/coding/v3",
            effective_prefix: "/api/coding/v3",
        },
        ScopeSnapshotRow {
            protocol: OpenAiCompat,
            url: "https://ark.cn-beijing.volces.com/api/coding/v3/chat/completions",
            expected_origin: "https://ark.cn-beijing.volces.com:443",
            binding_prefix: "/api/coding/v3/chat/completions",
            effective_prefix: "/api/coding/v3",
        },
        ScopeSnapshotRow {
            protocol: OpenAiCompat,
            url: "https://relay.example/tenant-a/v1",
            expected_origin: "https://relay.example:443",
            binding_prefix: "/tenant-a/v1",
            effective_prefix: "/tenant-a/v1",
        },
        ScopeSnapshotRow {
            protocol: OpenAiCompat,
            url: "https://relay.example/tenant-a/v1/decisions",
            expected_origin: "https://relay.example:443",
            binding_prefix: "/tenant-a/v1/decisions",
            effective_prefix: "/tenant-a/v1",
        },
        ScopeSnapshotRow {
            protocol: OpenAiCompat,
            url: "https://relay.example/tenant-a/v1/systemone",
            expected_origin: "https://relay.example:443",
            binding_prefix: "/tenant-a/v1/systemone",
            effective_prefix: "/tenant-a/v1",
        },
        // GeminiNative（裸域、/v1beta、/v1beta/models、:generateContent / :streamGenerateContent、代理前缀）
        ScopeSnapshotRow {
            protocol: GeminiNative,
            url: "https://generativelanguage.googleapis.com",
            expected_origin: "https://generativelanguage.googleapis.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: GeminiNative,
            url: "https://generativelanguage.googleapis.com/v1beta",
            expected_origin: "https://generativelanguage.googleapis.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: GeminiNative,
            url: "https://generativelanguage.googleapis.com/v1beta/models",
            expected_origin: "https://generativelanguage.googleapis.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: GeminiNative,
            url: "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash-image:generateContent",
            expected_origin: "https://generativelanguage.googleapis.com:443",
            binding_prefix: "/v1beta/models/gemini-2.5-flash-image:generateContent",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: GeminiNative,
            url: "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:streamGenerateContent",
            expected_origin: "https://generativelanguage.googleapis.com:443",
            binding_prefix: "/v1beta/models/gemini-2.5-flash:streamGenerateContent",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: GeminiNative,
            url: "https://relay.example/gemini-proxy/v1beta",
            expected_origin: "https://relay.example:443",
            binding_prefix: "/gemini-proxy",
            effective_prefix: "/gemini-proxy",
        },
        // LocalGateway（Magpie / Ollama IPv4 + IPv6 + localhost / One-API 租户前缀 / 操作尾缀）
        ScopeSnapshotRow {
            protocol: LocalGateway,
            url: "http://127.0.0.1:3425/v1",
            expected_origin: "http://127.0.0.1:3425",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: LocalGateway,
            url: "http://127.0.0.1:3425/v1/chat/completions",
            expected_origin: "http://127.0.0.1:3425",
            binding_prefix: "/v1/chat/completions",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: LocalGateway,
            url: "http://127.0.0.1:3425/v1/images/generations",
            expected_origin: "http://127.0.0.1:3425",
            binding_prefix: "/v1/images/generations",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: LocalGateway,
            url: "http://127.0.0.1:3425/v1/systemone",
            expected_origin: "http://127.0.0.1:3425",
            binding_prefix: "/v1/systemone",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: LocalGateway,
            url: "http://127.0.0.1:11434/v1",
            expected_origin: "http://127.0.0.1:11434",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: LocalGateway,
            url: "http://[::1]:11434/v1",
            expected_origin: "http://[::1]:11434",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: LocalGateway,
            url: "http://[::1]:11434/api/show",
            expected_origin: "http://[::1]:11434",
            binding_prefix: "/api/show",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: LocalGateway,
            url: "http://localhost:11434/api/tags",
            expected_origin: "http://localhost:11434",
            binding_prefix: "/api/tags",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: LocalGateway,
            url: "http://127.0.0.1:3000/tenant/v1",
            expected_origin: "http://127.0.0.1:3000",
            binding_prefix: "/tenant",
            effective_prefix: "/tenant",
        },
        // DoubaoWs（官方 ASR/TTS/裸域、多租户中转、本机回环 ws:// 与自定义路径）
        ScopeSnapshotRow {
            protocol: DoubaoWs,
            url: "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
            expected_origin: "wss://openspeech.bytedance.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DoubaoWs,
            url: "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
            expected_origin: "wss://openspeech.bytedance.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DoubaoWs,
            url: "wss://openspeech.bytedance.com",
            expected_origin: "wss://openspeech.bytedance.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DoubaoWs,
            url: "wss://relay.example/tenant-a/api/v3/sauc/bigmodel_async",
            expected_origin: "wss://relay.example:443",
            binding_prefix: "/tenant-a",
            effective_prefix: "/tenant-a",
        },
        ScopeSnapshotRow {
            protocol: DoubaoWs,
            url: "wss://relay.example/tenant-a/api/v3/tts/bidirection",
            expected_origin: "wss://relay.example:443",
            binding_prefix: "/tenant-a",
            effective_prefix: "/tenant-a",
        },
        ScopeSnapshotRow {
            protocol: DoubaoWs,
            url: "ws://127.0.0.1:9100/api/v3/sauc/bigmodel_async",
            expected_origin: "ws://127.0.0.1:9100",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: DoubaoWs,
            url: "ws://[::1]:9100/mock-asr",
            expected_origin: "ws://[::1]:9100",
            binding_prefix: "/mock-asr",
            effective_prefix: "/mock-asr",
        },
        // EdgeTts（官方 wss://、裸域与回环 ws://）
        ScopeSnapshotRow {
            protocol: EdgeTts,
            url: "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
            expected_origin: "wss://speech.platform.bing.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: EdgeTts,
            url: "wss://speech.platform.bing.com",
            expected_origin: "wss://speech.platform.bing.com:443",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: EdgeTts,
            url: "ws://127.0.0.1:9200/edge-mock",
            expected_origin: "ws://127.0.0.1:9200",
            binding_prefix: "/edge-mock",
            effective_prefix: "/edge-mock",
        },
        // GptSovits（本机回环、/tts 单遍剥尾、局域网/组网私网 http://、公网 https:// 与多租户隔离）
        ScopeSnapshotRow {
            protocol: GptSovits,
            url: "http://127.0.0.1:9880",
            expected_origin: "http://127.0.0.1:9880",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: GptSovits,
            url: "http://127.0.0.1:9880/tts",
            expected_origin: "http://127.0.0.1:9880",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: GptSovits,
            url: "http://192.168.1.50:9880/tts",
            expected_origin: "http://192.168.1.50:9880",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: GptSovits,
            url: "http://10.0.0.8:9881/proxy/tts",
            expected_origin: "http://10.0.0.8:9881",
            binding_prefix: "/proxy",
            effective_prefix: "/proxy",
        },
        ScopeSnapshotRow {
            protocol: GptSovits,
            url: "http://100.64.0.10:9880",
            expected_origin: "http://100.64.0.10:9880",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: GptSovits,
            url: "http://[fd00::1]:9880/tts",
            expected_origin: "http://[fd00::1]:9880",
            binding_prefix: "",
            effective_prefix: "",
        },
        ScopeSnapshotRow {
            protocol: GptSovits,
            url: "https://clone.example.com/tenant-a/tts",
            expected_origin: "https://clone.example.com:443",
            binding_prefix: "/tenant-a",
            effective_prefix: "/tenant-a",
        },
        ScopeSnapshotRow {
            protocol: GptSovits,
            url: "https://clone.example.com/tenant/tts/tts",
            expected_origin: "https://clone.example.com:443",
            binding_prefix: "/tenant/tts",
            effective_prefix: "/tenant/tts",
        },
    ];

    for row in CASES {
        let binding = compute_binding_scope(row.protocol, row.url).unwrap_or_else(|e| {
            panic!(
                "binding scope failed for {:?} {}: {e}",
                row.protocol, row.url
            )
        });
        assert_eq!(
            binding,
            CredentialBindingScope {
                protocol: row.protocol,
                canonical_origin: row.expected_origin.to_owned(),
                approved_service_path_prefix: row.binding_prefix.to_owned(),
            },
            "compute_binding_scope 偏离基线: {:?} {}",
            row.protocol,
            row.url
        );

        let effective =
            compute_effective_request_scope(row.protocol, row.url).unwrap_or_else(|e| {
                panic!(
                    "effective request scope failed for {:?} {}: {e}",
                    row.protocol, row.url
                )
            });
        assert_eq!(
            effective,
            CredentialBindingScope {
                protocol: row.protocol,
                canonical_origin: row.expected_origin.to_owned(),
                approved_service_path_prefix: row.effective_prefix.to_owned(),
            },
            "compute_effective_request_scope 偏离基线: {:?} {}",
            row.protocol,
            row.url
        );
    }

    // 查询参数与非法 URL 边界：基础地址禁查询串，发网有效地址允许非敏感查询串但严禁凭据参数
    assert_eq!(
        compute_binding_scope(LocalGateway, "http://127.0.0.1:3425/v1/models?kind=image"),
        Err(UrlValidationError::ContainsQueryOrFragment)
    );
    assert_eq!(
        compute_effective_request_scope(LocalGateway, "http://127.0.0.1:3425/v1/models?kind=image"),
        Ok(CredentialBindingScope {
            protocol: LocalGateway,
            canonical_origin: "http://127.0.0.1:3425".to_owned(),
            approved_service_path_prefix: String::new(),
        })
    );
    assert_eq!(
        compute_effective_request_scope(
            GeminiNative,
            "https://generativelanguage.googleapis.com/v1beta/models?pageToken=tok_2",
        ),
        Ok(CredentialBindingScope {
            protocol: GeminiNative,
            canonical_origin: "https://generativelanguage.googleapis.com:443".to_owned(),
            approved_service_path_prefix: String::new(),
        })
    );
    // Edge TTS 发网时附带非敏感 DRM 参数放行，但禁止在查询串里放凭据键名
    assert_eq!(
        compute_effective_request_scope(
            EdgeTts,
            "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?TrustedClientToken=pub&ConnectionId=abc",
        ),
        Ok(CredentialBindingScope {
            protocol: EdgeTts,
            canonical_origin: "wss://speech.platform.bing.com:443".to_owned(),
            approved_service_path_prefix: String::new(),
        })
    );
    assert_eq!(
        gpt_sovits_tts_url("http://192.168.1.50:9880/"),
        "http://192.168.1.50:9880/tts"
    );
    assert_eq!(
        gpt_sovits_tts_url("http://192.168.1.50:9880/tts/"),
        "http://192.168.1.50:9880/tts"
    );
    assert!(is_edge_tts_official_wss_url(
        "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1"
    ));
    assert!(is_edge_tts_official_wss_url(
        "wss://SPEECH.PLATFORM.BING.COM:443"
    ));
    assert!(!is_edge_tts_official_wss_url(
        "ws://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1"
    ));
    assert!(!is_edge_tts_official_wss_url(
        "wss://speech.platform.bing.com/other"
    ));
    assert!(!is_edge_tts_official_wss_url(
        "wss://speech.platform.bing.com.evil.example/consumer/speech/synthesize/readaloud/edge/v1"
    ));
    for (protocol, url, binding_err, effective_err) in [
        (
            GeminiNative,
            "https://generativelanguage.googleapis.com/v1beta/models?key=leaked",
            UrlValidationError::ContainsQueryOrFragment,
            UrlValidationError::ContainsSecretQueryParam,
        ),
        (
            OpenAiCompat,
            "https://api.openai.com/v1/models?api_key=leaked",
            UrlValidationError::ContainsQueryOrFragment,
            UrlValidationError::ContainsSecretQueryParam,
        ),
        (
            OpenAiCompat,
            "https://api.openai.com/v1/models?api-key=leaked",
            UrlValidationError::ContainsQueryOrFragment,
            UrlValidationError::ContainsSecretQueryParam,
        ),
        (
            OpenAiCompat,
            "https://api.openai.com/v1/models?API-KEY=leaked",
            UrlValidationError::ContainsQueryOrFragment,
            UrlValidationError::ContainsSecretQueryParam,
        ),
        (
            OpenAiCompat,
            "http://relay.example.com/v1",
            UrlValidationError::NonLoopbackHttpNotAllowed,
            UrlValidationError::NonLoopbackHttpNotAllowed,
        ),
        (
            OpenAiCompat,
            "http://192.168.1.50:8000/v1",
            UrlValidationError::NonLoopbackHttpNotAllowed,
            UrlValidationError::NonLoopbackHttpNotAllowed,
        ),
        (
            OpenAiCompat,
            "wss://api.openai.com/v1",
            UrlValidationError::InvalidScheme,
            UrlValidationError::InvalidScheme,
        ),
        (
            OpenAiCompat,
            "https://relay.example.com/a/../b/v1",
            UrlValidationError::ContainsDotSegment,
            UrlValidationError::ContainsDotSegment,
        ),
        (
            OpenRouter,
            "https://user:pass@openrouter.ai/api/v1",
            UrlValidationError::ContainsUserinfo,
            UrlValidationError::ContainsUserinfo,
        ),
        (
            DoubaoWs,
            "ws://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
            UrlValidationError::NonLoopbackWsNotAllowed,
            UrlValidationError::NonLoopbackWsNotAllowed,
        ),
        (
            DoubaoWs,
            "https://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
            UrlValidationError::InvalidScheme,
            UrlValidationError::InvalidScheme,
        ),
        (
            DoubaoWs,
            "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async?token=leaked",
            UrlValidationError::ContainsQueryOrFragment,
            UrlValidationError::ContainsSecretQueryParam,
        ),
        (
            EdgeTts,
            "ws://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
            UrlValidationError::NonLoopbackWsNotAllowed,
            UrlValidationError::NonLoopbackWsNotAllowed,
        ),
        (
            EdgeTts,
            "https://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
            UrlValidationError::InvalidScheme,
            UrlValidationError::InvalidScheme,
        ),
        (
            EdgeTts,
            "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?api_key=leaked",
            UrlValidationError::ContainsQueryOrFragment,
            UrlValidationError::ContainsSecretQueryParam,
        ),
        (
            GptSovits,
            "http://clone.example.com/tts",
            UrlValidationError::NonPrivateHttpNotAllowed,
            UrlValidationError::NonPrivateHttpNotAllowed,
        ),
        (
            GptSovits,
            "http://8.8.8.8:9880/tts",
            UrlValidationError::NonPrivateHttpNotAllowed,
            UrlValidationError::NonPrivateHttpNotAllowed,
        ),
        (
            GptSovits,
            "wss://127.0.0.1:9880/tts",
            UrlValidationError::InvalidScheme,
            UrlValidationError::InvalidScheme,
        ),
        (
            GptSovits,
            "http://192.168.1.50:9880/tts?api_key=leaked",
            UrlValidationError::ContainsQueryOrFragment,
            UrlValidationError::ContainsSecretQueryParam,
        ),
    ] {
        assert_eq!(
            compute_binding_scope(protocol, url),
            Err(binding_err),
            "{url}"
        );
        assert_eq!(
            compute_effective_request_scope(protocol, url),
            Err(effective_err),
            "{url}"
        );
    }
}

struct UrlClassifierRow {
    url: &'static str,
    chat_only_gateway: Option<&'static str>,
    is_openrouter_https: bool,
    is_typesafe_https: bool,
}

#[test]
fn url_classifiers_and_alibaba_compat_hosts_golden_snapshot() {
    const URL_CASES: &[UrlClassifierRow] = &[
        // OpenRouter 官方与非官方边界
        UrlClassifierRow {
            url: "https://openrouter.ai/api/v1",
            chat_only_gateway: Some("OpenRouter"),
            is_openrouter_https: true,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://openrouter.ai/api/alpha/decisions",
            chat_only_gateway: Some("OpenRouter"),
            is_openrouter_https: true,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://OPENROUTER.AI:443/api/v1",
            chat_only_gateway: Some("OpenRouter"),
            is_openrouter_https: true,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "http://openrouter.ai/api/v1",
            chat_only_gateway: Some("OpenRouter"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://openrouter.ai:8443/api/v1",
            chat_only_gateway: Some("OpenRouter"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://sub.openrouter.ai/api/v1",
            chat_only_gateway: Some("OpenRouter"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://openrouter.ai.evil.example/api/v1",
            chat_only_gateway: None,
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://user@openrouter.ai/api/v1",
            chat_only_gateway: Some("OpenRouter"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        // TypeSafe 官方与非官方边界
        UrlClassifierRow {
            url: "https://api.typesafe.ai",
            chat_only_gateway: Some("TypeSafe"),
            is_openrouter_https: false,
            is_typesafe_https: true,
        },
        UrlClassifierRow {
            url: "https://api.typesafe.ai/v1",
            chat_only_gateway: Some("TypeSafe"),
            is_openrouter_https: false,
            is_typesafe_https: true,
        },
        UrlClassifierRow {
            url: "https://api.typesafe.ai/v1/systemone",
            chat_only_gateway: Some("TypeSafe"),
            is_openrouter_https: false,
            is_typesafe_https: true,
        },
        UrlClassifierRow {
            url: "https://API.TYPESAFE.AI:443/v1/systemone",
            chat_only_gateway: Some("TypeSafe"),
            is_openrouter_https: false,
            is_typesafe_https: true,
        },
        UrlClassifierRow {
            url: "http://api.typesafe.ai/v1/systemone",
            chat_only_gateway: Some("TypeSafe"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://typesafe.ai/v1",
            chat_only_gateway: Some("TypeSafe"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://sub.api.typesafe.ai/v1",
            chat_only_gateway: Some("TypeSafe"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://api.typesafe.ai:8443/v1",
            chat_only_gateway: Some("TypeSafe"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://api.typesafe.ai.evil.example/v1",
            chat_only_gateway: None,
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        // 百炼国内、国际、千问 MaaS 与 Token Plan
        UrlClassifierRow {
            url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
            chat_only_gateway: None,
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
            chat_only_gateway: None,
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://maas.qianwenaiapi.com/compatible-mode/v1",
            chat_only_gateway: None,
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
            chat_only_gateway: Some("该 Coding / Token Plan 专属端点"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        // 火山方舟按量 vs Coding / Plan 套餐
        UrlClassifierRow {
            url: "https://ark.cn-beijing.volces.com/api/v3",
            chat_only_gateway: None,
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://ark.cn-beijing.volces.com/api/coding/v3",
            chat_only_gateway: Some("该 Coding / Token Plan 专属端点"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://ark.cn-beijing.volces.com/api/plan/v3",
            chat_only_gateway: Some("该 Coding / Token Plan 专属端点"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        // 其余纯对话网关
        UrlClassifierRow {
            url: "https://api.deepseek.com/v1",
            chat_only_gateway: Some("DeepSeek 官方 API"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://api.cline.bot/api/v1",
            chat_only_gateway: Some("Cline (api.cline.bot)"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://api.anthropic.com/v1",
            chat_only_gateway: Some("Anthropic"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://opencode.ai/zen/v1",
            chat_only_gateway: Some("OpenCode Zen/Go"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://api.kilo.ai/api/gateway",
            chat_only_gateway: Some("Kilo Gateway"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://api.moonshot.cn/v1",
            chat_only_gateway: Some("Kimi / Moonshot"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://api.kimi.com/v1",
            chat_only_gateway: Some("Kimi / Moonshot"),
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        // 本机网关与通用兼容中转
        UrlClassifierRow {
            url: "http://127.0.0.1:3425/v1",
            chat_only_gateway: None,
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "http://127.0.0.1:11434/v1",
            chat_only_gateway: None,
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://api.openai.com/v1",
            chat_only_gateway: None,
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
        UrlClassifierRow {
            url: "https://relay.example.com/tenant-a/v1",
            chat_only_gateway: None,
            is_openrouter_https: false,
            is_typesafe_https: false,
        },
    ];

    for row in URL_CASES {
        assert_eq!(
            chat_only_gateway_name(row.url),
            row.chat_only_gateway,
            "chat_only_gateway_name 偏离基线: {}",
            row.url
        );
        assert_eq!(
            is_openrouter_https_url(row.url),
            row.is_openrouter_https,
            "is_openrouter_https_url 偏离基线: {}",
            row.url
        );
        assert_eq!(
            is_typesafe_https_url(row.url),
            row.is_typesafe_https,
            "is_typesafe_https_url 偏离基线: {}",
            row.url
        );
    }

    const ALIBABA_HOSTS: &[(&str, bool)] = &[
        ("dashscope.aliyuncs.com", true),
        ("DASHSCOPE.ALIYUNCS.COM", true),
        ("dashscope-intl.aliyuncs.com", true),
        ("qianwenaiapi.com", true),
        ("maas.qianwenaiapi.com", true),
        ("token-plan.maas.qianwenaiapi.com", true),
        ("qwencloudapi.com", true),
        ("cn-beijing.qwencloudapi.com", true),
        ("maas.aliyuncs.com", true),
        ("token-plan.cn-beijing.maas.aliyuncs.com", true),
        ("dashscope.aliyuncs.com.evil.example", false),
        ("fake-dashscope.aliyuncs.com", false),
        ("openrouter.ai", false),
        ("api.typesafe.ai", false),
        ("ark.cn-beijing.volces.com", false),
        ("127.0.0.1", false),
    ];

    for &(host, expected) in ALIBABA_HOSTS {
        assert_eq!(
            is_alibaba_compat_host(host),
            expected,
            "is_alibaba_compat_host 偏离基线: {host}"
        );
    }
}

#[test]
fn n240_dashscope_image_tts_asr_and_omni_baseline_snapshot() {
    use DashScopeImageRoute::{
        AsyncWan26T2i, AsyncWan27, AsyncWanImageEdit, AsyncWanV2T2i, SyncMultimodal, SyncZImage,
    };
    use ProviderProtocolFamily::{DashScope, OpenAiCompat};

    // 万相 2.7 / Z-Image / 万相 2.6 / 2.5 / Qwen-Image 生成与改图精确分流
    for (model, is_edit, expected) in [
        ("wan2.7-image", false, Ok(AsyncWan27)),
        ("wan2.7-image", true, Ok(AsyncWan27)),
        ("wan2.7-image-pro", true, Ok(AsyncWan27)),
        ("wan2.7-image-2026-03-01", false, Ok(AsyncWan27)),
        ("z-image-turbo", false, Ok(SyncZImage)),
        ("qwen-image-2.0-pro", false, Ok(SyncMultimodal)),
        ("qwen-image-edit", true, Ok(SyncMultimodal)),
        ("wan2.6-t2i", false, Ok(AsyncWan26T2i)),
        ("wan2.5-t2i-preview", false, Ok(AsyncWanV2T2i)),
        ("wanx2.1-imageedit", true, Ok(AsyncWanImageEdit)),
    ] {
        assert_eq!(
            resolve_dashscope_image_route(model, is_edit),
            expected,
            "route mismatch: {model} is_edit={is_edit}"
        );
    }
    assert!(resolve_dashscope_image_route("z-image-turbo", true).is_err());
    assert!(resolve_dashscope_image_route("wan2.6-t2i", true).is_err());
    assert!(resolve_dashscope_image_route("wan2.7-image-unknown", false).is_err());

    // 百炼 TTS 端点分流、Whisper 端点拒绝、HTTP 音频模型过滤与 Token Plan 检测
    assert_eq!(
        dashscope_api_base_url("https://relay.example/tenant-a/compatible-mode/v1"),
        "https://relay.example/tenant-a/api/v1"
    );
    assert_eq!(
        dashscope_tts_url_for_model(
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "qwen3-tts-flash"
        ),
        "https://dashscope.aliyuncs.com/api/v1/services/aigc/multimodal-generation/generation"
    );
    assert_eq!(
        dashscope_tts_url_for_model(
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "cosyvoice-v2"
        ),
        "https://dashscope.aliyuncs.com/api/v1/services/audio/tts/SpeechSynthesizer"
    );
    assert!(validate_whisper_endpoint(DashScope, "https://relay.example/v1").is_err());
    assert!(
        validate_whisper_endpoint(
            OpenAiCompat,
            "https://dashscope-intl.aliyuncs.com/compatible-mode/v1"
        )
        .is_err()
    );
    assert!(validate_whisper_endpoint(OpenAiCompat, "https://api.openai.com/v1").is_ok());

    assert!(validate_http_audio_model("qwen3-tts-flash").is_ok());
    assert!(validate_http_audio_model("qwen3-tts-flash-realtime").is_err());
    assert!(validate_http_audio_model("qwen3-asr-flash-realtime").is_err());
    assert!(validate_http_audio_model("paraformer-filetrans-v2").is_err());

    assert!(is_token_plan_host(
        "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"
    ));
    assert!(!is_token_plan_host(
        "https://dashscope.aliyuncs.com/compatible-mode/v1"
    ));

    // n240 模型能力基线（Omni 实时排除、万相 2.7 双能力、Z-Image 仅生图）
    let wan27 = infer_from_model_id("wan2.7-image");
    assert_eq!(
        wan27.capabilities,
        vec![ModelCapability::ImageGen, ModelCapability::ImageEdit]
    );
    assert_eq!(
        wan27.endpoints,
        vec![ModelEndpointKind::DashscopeImageGenAsync]
    );
    assert_eq!(wan27.provenance, CapabilityProvenance::HeuristicRule);

    let z_image = infer_from_model_id("z-image-turbo");
    assert_eq!(z_image.capabilities, vec![ModelCapability::ImageGen]);
    assert_eq!(
        z_image.endpoints,
        vec![ModelEndpointKind::DashscopeMultimodal]
    );

    let omni_realtime = infer_from_model_id("qwen3-omni-flash-realtime");
    assert!(omni_realtime.capabilities.is_empty());
    assert!(omni_realtime.endpoints.is_empty());
    assert_eq!(
        omni_realtime.provenance,
        CapabilityProvenance::HeuristicRule
    );

    // 视频 / 音乐模型前置排除与泛化对话家族仅补 Chat 基线
    for excluded in ["sora-2", "veo-3", "kling-v2", "suno-v4", "wan2.6-t2v"] {
        let p = infer_from_model_id(excluded);
        assert!(p.capabilities.is_empty(), "{excluded}");
        assert!(p.endpoints.is_empty(), "{excluded}");
        assert_eq!(p.provenance, CapabilityProvenance::HeuristicRule);
    }
    for gen_chat in ["deepseek-v4", "glm-5", "minimax-m4", "qwen4-max"] {
        let p = infer_from_model_id(gen_chat);
        assert_eq!(p.capabilities, vec![ModelCapability::Chat], "{gen_chat}");
        assert_eq!(
            p.endpoints,
            vec![ModelEndpointKind::ChatCompletions],
            "{gen_chat}"
        );
        assert_eq!(p.provenance, CapabilityProvenance::HeuristicRule);
    }
}
