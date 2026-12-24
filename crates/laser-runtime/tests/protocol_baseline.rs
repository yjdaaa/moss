//! 运行时协议准入与 Jev 解析黄金基线快照测试（已接入 `moss_ai_protocol::catalog` 唯一真源，收口 C4 / C5）。
//!
//! 锁定终局协议架构下的精确不变量：
//! - 完整 **13 协议 × 8 槽位 = 104 格** `set_slot_binding` 准入矩阵（`voice_jev` 仅允许 `OpenRouter` / `TypeSafe` / `LocalGateway`，`voice_tts` / `voice_asr` 按协议族拒 `OpenRouter`，新增 `DoubaoWs` 仅 `VoiceAsr`/`VoiceTts`、`Deepgram` 同为 `VoiceAsr`/`VoiceTts`、`EdgeTts` / `GptSovits` / `FishAudio` / `ElevenLabs` 仅 `VoiceTts`、`AssemblyAi` 仅 `VoiceAsr`）；
//! - 协议/URL/密钥/模型/`prompt_text` 细粒度门禁（纯对话网关拒 TTS/ASR、百炼禁 ASR、Token Plan 与 `sk-sp-` 禁图/音频、
//!   TypeSafe 与 OpenRouter 官方源站与模型前缀、单层备用槽门禁、`prompt_text` 仅允许 `VoiceTts + GptSovits`）；
//! - `resolve_jev_feedback_config_with_ports` 覆盖全部 5 种 `JevFeedbackSource` 变体、
//!   `forbid_self_ports` 自环端口拦截与 **旧密钥存在 + 槽位 `Unbound` 永不嗅探旧密钥** 的隔离断言。

use laser_runtime::db::RuntimeDb;
use laser_runtime::jev_feedback::{
    DEFAULT_JEV_ENDPOINT, DEFAULT_JEV_MODEL, DEFAULT_TYPESAFE_JEV_MODEL, JevFeedbackSource,
    JevFeedbackUnavailableReason, LOCAL_JEV_ENDPOINT, LOCAL_LAYA_JEV_MODEL, LOCAL_ONEJEV_4B_MODEL,
    OPENROUTER_DECISIONS_URL, TYPESAFE_SYSTEMONE_URL, resolve_jev_feedback_config_with_ports,
};
use laser_runtime::provider_registry::{
    ALL_SLOT_KINDS, CreateProviderInput, KeyAction, ProviderRegistryError, UpdateProviderInput,
    create_provider, read_registry_snapshot, set_slot_binding, update_provider,
};
use moss_ai_protocol::registry::{
    FallbackSlotRef, KeyRequirement, LocalGatewayPreset, ModelSlotKind, ProviderProtocolFamily,
    SlotBinding, SlotExtras,
};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy)]
enum SlotAdmission {
    Allow,
    Reject {
        error_code: &'static str,
        msg_contains: &'static str,
    },
}

struct MatrixCell {
    protocol: ProviderProtocolFamily,
    slot: ModelSlotKind,
    model_id: &'static str,
    expected: SlotAdmission,
}

fn default_provider_input(
    protocol: ProviderProtocolFamily,
    expected_rev: u64,
) -> CreateProviderInput {
    match protocol {
        ProviderProtocolFamily::LocalGateway => CreateProviderInput {
            name: "本机网关".into(),
            protocol,
            vendor_id: None,
            region_id: None,
            gateway_preset: Some(LocalGatewayPreset::Magpie),
            enabled: true,
            base_url: protocol.default_base_url().into(),
            key_requirement: KeyRequirement::Optional,
            api_key: None,
            expected_registry_revision: expected_rev,
        },
        ProviderProtocolFamily::EdgeTts | ProviderProtocolFamily::GptSovits => {
            CreateProviderInput {
                name: format!("基线-{}", protocol.as_str()),
                protocol,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: protocol.default_base_url().into(),
                key_requirement: KeyRequirement::Optional,
                api_key: None,
                expected_registry_revision: expected_rev,
            }
        }
        ProviderProtocolFamily::DoubaoWs => CreateProviderInput {
            name: "基线-doubao_ws".into(),
            protocol,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: protocol.default_base_url().into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("12345678:doubao-base-token".into()),
            expected_registry_revision: expected_rev,
        },
        _ => CreateProviderInput {
            name: format!("基线-{}", protocol.as_str()),
            protocol,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: protocol.default_base_url().into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some(format!("sk-base-{}", protocol.as_str())),
            expected_registry_revision: expected_rev,
        },
    }
}

#[test]
fn set_slot_binding_13x8_104_cell_admission_matrix_golden_snapshot() {
    use ModelSlotKind::{
        DrawImage, DrawText, LaserFeedback, VoiceAsr, VoiceJev, VoiceLlm, VoiceTts, VoiceVision,
    };
    use ProviderProtocolFamily::{
        AssemblyAi, DashScope, Deepgram, DoubaoWs, EdgeTts, ElevenLabs, FishAudio, GeminiNative,
        GptSovits, LocalGateway, OpenAiCompat, OpenRouter, TypeSafe,
    };
    use SlotAdmission::{Allow, Reject};

    const ALL_PROTOCOLS: [ProviderProtocolFamily; 13] = [
        OpenRouter,
        TypeSafe,
        OpenAiCompat,
        DashScope,
        GeminiNative,
        LocalGateway,
        DoubaoWs,
        EdgeTts,
        GptSovits,
        Deepgram,
        FishAudio,
        ElevenLabs,
        AssemblyAi,
    ];

    const MATRIX: [MatrixCell; 104] = [
        // 1) OpenRouter（https://openrouter.ai/api/v1）
        MatrixCell {
            protocol: OpenRouter,
            slot: DrawImage,
            model_id: "openai/gpt-image-1",
            expected: Allow,
        },
        MatrixCell {
            protocol: OpenRouter,
            slot: DrawText,
            model_id: "openai/gpt-4o-mini",
            expected: Allow,
        },
        MatrixCell {
            protocol: OpenRouter,
            slot: LaserFeedback,
            model_id: "typesafe/jev-1.14",
            expected: Allow,
        },
        MatrixCell {
            protocol: OpenRouter,
            slot: VoiceLlm,
            model_id: "openai/gpt-4o-mini",
            expected: Allow,
        },
        MatrixCell {
            protocol: OpenRouter,
            slot: VoiceVision,
            model_id: "openai/gpt-4o",
            expected: Allow,
        },
        MatrixCell {
            protocol: OpenRouter,
            slot: VoiceTts,
            model_id: "tts-1",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "纯对话网关 OpenRouter",
            },
        },
        MatrixCell {
            protocol: OpenRouter,
            slot: VoiceAsr,
            model_id: "whisper-1",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "纯对话网关 OpenRouter",
            },
        },
        MatrixCell {
            protocol: OpenRouter,
            slot: VoiceJev,
            model_id: "typesafe/jev-1.14",
            expected: Allow,
        },
        // 2) TypeSafe（https://api.typesafe.ai/v1）—— 仅允许 laser_feedback / voice_jev
        MatrixCell {
            protocol: TypeSafe,
            slot: DrawImage,
            model_id: "jev-latest",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "TypeSafe 直连协议仅支持 Jev 决策槽位",
            },
        },
        MatrixCell {
            protocol: TypeSafe,
            slot: DrawText,
            model_id: "jev-latest",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "TypeSafe 直连协议仅支持 Jev 决策槽位",
            },
        },
        MatrixCell {
            protocol: TypeSafe,
            slot: LaserFeedback,
            model_id: "jev-latest",
            expected: Allow,
        },
        MatrixCell {
            protocol: TypeSafe,
            slot: VoiceLlm,
            model_id: "jev-latest",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "TypeSafe 直连协议仅支持 Jev 决策槽位",
            },
        },
        MatrixCell {
            protocol: TypeSafe,
            slot: VoiceVision,
            model_id: "jev-latest",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "TypeSafe 直连协议仅支持 Jev 决策槽位",
            },
        },
        MatrixCell {
            protocol: TypeSafe,
            slot: VoiceTts,
            model_id: "jev-latest",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "TypeSafe 直连协议仅支持 Jev 决策槽位",
            },
        },
        MatrixCell {
            protocol: TypeSafe,
            slot: VoiceAsr,
            model_id: "jev-latest",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "TypeSafe 直连协议仅支持 Jev 决策槽位",
            },
        },
        MatrixCell {
            protocol: TypeSafe,
            slot: VoiceJev,
            model_id: "jev-latest",
            expected: Allow,
        },
        // 3) OpenAiCompat（https://api.openai.com/v1）
        MatrixCell {
            protocol: OpenAiCompat,
            slot: DrawImage,
            model_id: "gpt-image-1",
            expected: Allow,
        },
        MatrixCell {
            protocol: OpenAiCompat,
            slot: DrawText,
            model_id: "gpt-4o-mini",
            expected: Allow,
        },
        MatrixCell {
            protocol: OpenAiCompat,
            slot: LaserFeedback,
            model_id: "typesafe/jev-1.14",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "仅允许官方 TypeSafe、OpenRouter 或本机回环网关",
            },
        },
        MatrixCell {
            protocol: OpenAiCompat,
            slot: VoiceLlm,
            model_id: "gpt-4o-mini",
            expected: Allow,
        },
        MatrixCell {
            protocol: OpenAiCompat,
            slot: VoiceVision,
            model_id: "gpt-4o",
            expected: Allow,
        },
        MatrixCell {
            protocol: OpenAiCompat,
            slot: VoiceTts,
            model_id: "tts-1",
            expected: Allow,
        },
        MatrixCell {
            protocol: OpenAiCompat,
            slot: VoiceAsr,
            model_id: "whisper-1",
            expected: Allow,
        },
        MatrixCell {
            protocol: OpenAiCompat,
            slot: VoiceJev,
            model_id: "typesafe/jev-1.14",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "仅允许官方 TypeSafe、OpenRouter 或本机回环网关",
            },
        },
        // 4) DashScope（https://dashscope.aliyuncs.com/compatible-mode/v1）
        MatrixCell {
            protocol: DashScope,
            slot: DrawImage,
            model_id: "wan2.7-image",
            expected: Allow,
        },
        MatrixCell {
            protocol: DashScope,
            slot: DrawText,
            model_id: "qwen-plus",
            expected: Allow,
        },
        MatrixCell {
            protocol: DashScope,
            slot: LaserFeedback,
            model_id: "qwen-plus",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "仅允许官方 TypeSafe、OpenRouter 或本机回环网关",
            },
        },
        MatrixCell {
            protocol: DashScope,
            slot: VoiceLlm,
            model_id: "qwen-plus",
            expected: Allow,
        },
        MatrixCell {
            protocol: DashScope,
            slot: VoiceVision,
            model_id: "qwen3-omni-flash",
            expected: Allow,
        },
        MatrixCell {
            protocol: DashScope,
            slot: VoiceTts,
            model_id: "qwen3-tts-flash",
            expected: Allow,
        },
        MatrixCell {
            protocol: DashScope,
            slot: VoiceAsr,
            model_id: "qwen3-asr-flash",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "/audio/transcriptions",
            },
        },
        MatrixCell {
            protocol: DashScope,
            slot: VoiceJev,
            model_id: "qwen-plus",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "仅允许官方 TypeSafe、OpenRouter 或本机回环网关",
            },
        },
        // 5) GeminiNative（https://generativelanguage.googleapis.com）—— 禁全部语音槽位与加工反馈
        MatrixCell {
            protocol: GeminiNative,
            slot: DrawImage,
            model_id: "gemini-2.5-flash-image",
            expected: Allow,
        },
        MatrixCell {
            protocol: GeminiNative,
            slot: DrawText,
            model_id: "gemini-2.5-flash",
            expected: Allow,
        },
        MatrixCell {
            protocol: GeminiNative,
            slot: LaserFeedback,
            model_id: "gemini-2.5-flash",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "仅允许官方 TypeSafe、OpenRouter 或本机回环网关",
            },
        },
        MatrixCell {
            protocol: GeminiNative,
            slot: VoiceLlm,
            model_id: "gemini-2.5-flash",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "暂不支持 Google Gemini 原生协议",
            },
        },
        MatrixCell {
            protocol: GeminiNative,
            slot: VoiceVision,
            model_id: "gemini-2.5-flash",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "暂不支持 Google Gemini 原生协议",
            },
        },
        MatrixCell {
            protocol: GeminiNative,
            slot: VoiceTts,
            model_id: "gemini-2.5-flash",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "暂不支持 Google Gemini 原生协议",
            },
        },
        MatrixCell {
            protocol: GeminiNative,
            slot: VoiceAsr,
            model_id: "gemini-2.5-flash",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "暂不支持 Google Gemini 原生协议",
            },
        },
        MatrixCell {
            protocol: GeminiNative,
            slot: VoiceJev,
            model_id: "gemini-2.5-flash",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "暂不支持 Google Gemini 原生协议",
            },
        },
        // 6) LocalGateway（http://127.0.0.1:3425/v1）—— 全 8 槽位允许
        MatrixCell {
            protocol: LocalGateway,
            slot: DrawImage,
            model_id: "flux-dev",
            expected: Allow,
        },
        MatrixCell {
            protocol: LocalGateway,
            slot: DrawText,
            model_id: "qwen2.5:7b",
            expected: Allow,
        },
        MatrixCell {
            protocol: LocalGateway,
            slot: LaserFeedback,
            model_id: LOCAL_ONEJEV_4B_MODEL,
            expected: Allow,
        },
        MatrixCell {
            protocol: LocalGateway,
            slot: VoiceLlm,
            model_id: "qwen2.5:7b",
            expected: Allow,
        },
        MatrixCell {
            protocol: LocalGateway,
            slot: VoiceVision,
            model_id: "qwen2.5-vl:7b",
            expected: Allow,
        },
        MatrixCell {
            protocol: LocalGateway,
            slot: VoiceTts,
            model_id: "kokoro-v1",
            expected: Allow,
        },
        MatrixCell {
            protocol: LocalGateway,
            slot: VoiceAsr,
            model_id: "whisper-large-v3",
            expected: Allow,
        },
        MatrixCell {
            protocol: LocalGateway,
            slot: VoiceJev,
            model_id: LOCAL_ONEJEV_4B_MODEL,
            expected: Allow,
        },
        // 7) DoubaoWs（wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async）—— 仅允许 voice_asr / voice_tts
        MatrixCell {
            protocol: DoubaoWs,
            slot: DrawImage,
            model_id: "seed-tts-2.0",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "豆包流式语音协议（doubao_ws）仅支持语音识别与合成槽位",
            },
        },
        MatrixCell {
            protocol: DoubaoWs,
            slot: DrawText,
            model_id: "seed-tts-2.0",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "豆包流式语音协议（doubao_ws）仅支持语音识别与合成槽位",
            },
        },
        MatrixCell {
            protocol: DoubaoWs,
            slot: LaserFeedback,
            model_id: "seed-tts-2.0",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "豆包流式语音协议（doubao_ws）仅支持语音识别与合成槽位",
            },
        },
        MatrixCell {
            protocol: DoubaoWs,
            slot: VoiceLlm,
            model_id: "seed-tts-2.0",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "豆包流式语音协议（doubao_ws）仅支持语音识别与合成槽位",
            },
        },
        MatrixCell {
            protocol: DoubaoWs,
            slot: VoiceVision,
            model_id: "seed-tts-2.0",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "豆包流式语音协议（doubao_ws）仅支持语音识别与合成槽位",
            },
        },
        MatrixCell {
            protocol: DoubaoWs,
            slot: VoiceTts,
            model_id: "seed-tts-2.0",
            expected: Allow,
        },
        MatrixCell {
            protocol: DoubaoWs,
            slot: VoiceAsr,
            model_id: "volc.bigasr.sauc.duration",
            expected: Allow,
        },
        MatrixCell {
            protocol: DoubaoWs,
            slot: VoiceJev,
            model_id: "seed-tts-2.0",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "豆包流式语音协议（doubao_ws）仅支持语音识别与合成槽位",
            },
        },
        // 8) EdgeTts（wss://speech.platform.bing.com/...）—— 仅允许 voice_tts
        MatrixCell {
            protocol: EdgeTts,
            slot: DrawImage,
            model_id: "edge-tts",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "微软 Edge 在线朗读协议（edge_tts）仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: EdgeTts,
            slot: DrawText,
            model_id: "edge-tts",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "微软 Edge 在线朗读协议（edge_tts）仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: EdgeTts,
            slot: LaserFeedback,
            model_id: "edge-tts",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "微软 Edge 在线朗读协议（edge_tts）仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: EdgeTts,
            slot: VoiceLlm,
            model_id: "edge-tts",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "微软 Edge 在线朗读协议（edge_tts）仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: EdgeTts,
            slot: VoiceVision,
            model_id: "edge-tts",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "微软 Edge 在线朗读协议（edge_tts）仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: EdgeTts,
            slot: VoiceTts,
            model_id: "edge-tts",
            expected: Allow,
        },
        MatrixCell {
            protocol: EdgeTts,
            slot: VoiceAsr,
            model_id: "edge-tts",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "微软 Edge 在线朗读协议（edge_tts）仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: EdgeTts,
            slot: VoiceJev,
            model_id: "edge-tts",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "微软 Edge 在线朗读协议（edge_tts）仅支持语音合成槽位",
            },
        },
        // 9) GptSovits（http://127.0.0.1:9880）—— 仅允许 voice_tts
        MatrixCell {
            protocol: GptSovits,
            slot: DrawImage,
            model_id: "gpt-sovits",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "自建声音克隆协议（gpt_sovits）仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: GptSovits,
            slot: DrawText,
            model_id: "gpt-sovits",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "自建声音克隆协议（gpt_sovits）仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: GptSovits,
            slot: LaserFeedback,
            model_id: "gpt-sovits",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "自建声音克隆协议（gpt_sovits）仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: GptSovits,
            slot: VoiceLlm,
            model_id: "gpt-sovits",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "自建声音克隆协议（gpt_sovits）仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: GptSovits,
            slot: VoiceVision,
            model_id: "gpt-sovits",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "自建声音克隆协议（gpt_sovits）仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: GptSovits,
            slot: VoiceTts,
            model_id: "gpt-sovits",
            expected: Allow,
        },
        MatrixCell {
            protocol: GptSovits,
            slot: VoiceAsr,
            model_id: "gpt-sovits",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "自建声音克隆协议（gpt_sovits）仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: GptSovits,
            slot: VoiceJev,
            model_id: "gpt-sovits",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "自建声音克隆协议（gpt_sovits）仅支持语音合成槽位",
            },
        },
        // 10) Deepgram —— 仅允许 voice_asr / voice_tts
        MatrixCell {
            protocol: Deepgram,
            slot: DrawImage,
            model_id: "nova-2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Deepgram 仅支持语音识别与合成槽位",
            },
        },
        MatrixCell {
            protocol: Deepgram,
            slot: DrawText,
            model_id: "nova-2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Deepgram 仅支持语音识别与合成槽位",
            },
        },
        MatrixCell {
            protocol: Deepgram,
            slot: LaserFeedback,
            model_id: "nova-2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Deepgram 仅支持语音识别与合成槽位",
            },
        },
        MatrixCell {
            protocol: Deepgram,
            slot: VoiceLlm,
            model_id: "nova-2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Deepgram 仅支持语音识别与合成槽位",
            },
        },
        MatrixCell {
            protocol: Deepgram,
            slot: VoiceVision,
            model_id: "nova-2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Deepgram 仅支持语音识别与合成槽位",
            },
        },
        MatrixCell {
            protocol: Deepgram,
            slot: VoiceTts,
            model_id: "aura-2-thalia-en",
            expected: Allow,
        },
        MatrixCell {
            protocol: Deepgram,
            slot: VoiceAsr,
            model_id: "nova-2",
            expected: Allow,
        },
        MatrixCell {
            protocol: Deepgram,
            slot: VoiceJev,
            model_id: "nova-2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Deepgram 仅支持语音识别与合成槽位",
            },
        },
        // 11) FishAudio —— 仅允许 voice_tts
        MatrixCell {
            protocol: FishAudio,
            slot: DrawImage,
            model_id: "s3-pro-free",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Fish Audio 仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: FishAudio,
            slot: DrawText,
            model_id: "s3-pro-free",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Fish Audio 仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: FishAudio,
            slot: LaserFeedback,
            model_id: "s3-pro-free",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Fish Audio 仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: FishAudio,
            slot: VoiceLlm,
            model_id: "s3-pro-free",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Fish Audio 仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: FishAudio,
            slot: VoiceVision,
            model_id: "s3-pro-free",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Fish Audio 仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: FishAudio,
            slot: VoiceTts,
            model_id: "s3-pro-free",
            expected: Allow,
        },
        MatrixCell {
            protocol: FishAudio,
            slot: VoiceAsr,
            model_id: "s3-pro-free",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Fish Audio 仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: FishAudio,
            slot: VoiceJev,
            model_id: "s3-pro-free",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "Fish Audio 仅支持语音合成槽位",
            },
        },
        // 12) ElevenLabs —— 仅允许 voice_tts
        MatrixCell {
            protocol: ElevenLabs,
            slot: DrawImage,
            model_id: "eleven_multilingual_v2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "ElevenLabs 仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: ElevenLabs,
            slot: DrawText,
            model_id: "eleven_multilingual_v2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "ElevenLabs 仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: ElevenLabs,
            slot: LaserFeedback,
            model_id: "eleven_multilingual_v2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "ElevenLabs 仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: ElevenLabs,
            slot: VoiceLlm,
            model_id: "eleven_multilingual_v2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "ElevenLabs 仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: ElevenLabs,
            slot: VoiceVision,
            model_id: "eleven_multilingual_v2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "ElevenLabs 仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: ElevenLabs,
            slot: VoiceTts,
            model_id: "eleven_multilingual_v2",
            expected: Allow,
        },
        MatrixCell {
            protocol: ElevenLabs,
            slot: VoiceAsr,
            model_id: "eleven_multilingual_v2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "ElevenLabs 仅支持语音合成槽位",
            },
        },
        MatrixCell {
            protocol: ElevenLabs,
            slot: VoiceJev,
            model_id: "eleven_multilingual_v2",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "ElevenLabs 仅支持语音合成槽位",
            },
        },
        // 13) AssemblyAi —— 仅允许 voice_asr
        MatrixCell {
            protocol: AssemblyAi,
            slot: DrawImage,
            model_id: "assemblyai-stt-3-7-realtime-agent",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "AssemblyAI 仅支持语音识别槽位",
            },
        },
        MatrixCell {
            protocol: AssemblyAi,
            slot: DrawText,
            model_id: "assemblyai-stt-3-7-realtime-agent",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "AssemblyAI 仅支持语音识别槽位",
            },
        },
        MatrixCell {
            protocol: AssemblyAi,
            slot: LaserFeedback,
            model_id: "assemblyai-stt-3-7-realtime-agent",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "AssemblyAI 仅支持语音识别槽位",
            },
        },
        MatrixCell {
            protocol: AssemblyAi,
            slot: VoiceLlm,
            model_id: "assemblyai-stt-3-7-realtime-agent",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "AssemblyAI 仅支持语音识别槽位",
            },
        },
        MatrixCell {
            protocol: AssemblyAi,
            slot: VoiceVision,
            model_id: "assemblyai-stt-3-7-realtime-agent",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "AssemblyAI 仅支持语音识别槽位",
            },
        },
        MatrixCell {
            protocol: AssemblyAi,
            slot: VoiceTts,
            model_id: "assemblyai-stt-3-7-realtime-agent",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "AssemblyAI 仅支持语音识别槽位",
            },
        },
        MatrixCell {
            protocol: AssemblyAi,
            slot: VoiceAsr,
            model_id: "assemblyai-stt-3-7-realtime-agent",
            expected: Allow,
        },
        MatrixCell {
            protocol: AssemblyAi,
            slot: VoiceJev,
            model_id: "assemblyai-stt-3-7-realtime-agent",
            expected: Reject {
                error_code: "invalid_input",
                msg_contains: "AssemblyAI 仅支持语音识别槽位",
            },
        },
    ];

    // 验证矩阵严格覆盖全部 13 × 8 = 104 格且无遗漏、无重复
    for protocol in ALL_PROTOCOLS {
        for slot in ALL_SLOT_KINDS {
            let matches = MATRIX
                .iter()
                .filter(|cell| cell.protocol == protocol && cell.slot == slot)
                .count();
            assert_eq!(
                matches, 1,
                "104 格矩阵中 ({protocol:?}, {slot:?}) 必须出现且仅出现 1 次"
            );
        }
    }

    let mut allowed_count = 0usize;
    let mut rejected_count = 0usize;

    for cell in &MATRIX {
        let db = RuntimeDb::open_memory().unwrap();
        let created =
            create_provider(&db, default_provider_input(cell.protocol, 0), 1_000).unwrap();
        let provider = created.data.record;
        let binding = SlotBinding::RegistryRef {
            provider_id: provider.id.clone(),
            model_id: cell.model_id.to_owned(),
            expected_binding_scope: provider.binding_scope.clone(),
            extras: SlotExtras::default(),
            fallback: None,
        };
        let result = set_slot_binding(&db, cell.slot, binding, created.registry_revision, 2_000);
        match cell.expected {
            Allow => {
                allowed_count += 1;
                let ok = result.unwrap_or_else(|e| {
                    panic!(
                        "基线应允许 ({:?} × {:?}, model={})，实际被拒: {e:?}",
                        cell.protocol, cell.slot, cell.model_id
                    )
                });
                assert_eq!(ok.registry_revision, 2);
                let snap = read_registry_snapshot(&db).unwrap();
                assert_eq!(
                    snap.slots.get(cell.slot.as_str()),
                    Some(&ok.data),
                    "允许绑定后账本快照应精确落盘"
                );
            }
            Reject {
                error_code,
                msg_contains,
            } => {
                rejected_count += 1;
                let err = result.unwrap_err();
                assert_eq!(
                    err.error_code(),
                    error_code,
                    "基线拒绝码偏离 ({:?} × {:?}): {err:?}",
                    cell.protocol,
                    cell.slot
                );
                let msg = err.user_message();
                assert!(
                    msg.contains(msg_contains),
                    "基线拒绝文案偏离 ({:?} × {:?})：期望包含 `{msg_contains}`，实际 `{msg}`",
                    cell.protocol,
                    cell.slot
                );
                assert_eq!(
                    read_registry_snapshot(&db).unwrap().registry_revision,
                    1,
                    "拒绝绑定不得推进 registry_revision"
                );
            }
        }
    }

    assert_eq!(allowed_count, 38);
    assert_eq!(rejected_count, 66);
    assert_eq!(allowed_count + rejected_count, 104);
}

#[test]
fn set_slot_binding_gateway_origin_plan_and_voice_gate_subrules_snapshot() {
    use ModelSlotKind::{
        DrawImage, DrawText, LaserFeedback, VoiceAsr, VoiceJev, VoiceLlm, VoiceTts, VoiceVision,
    };
    use ProviderProtocolFamily::{DashScope, OpenAiCompat, OpenRouter, TypeSafe};

    struct SubRuleCase {
        protocol: ProviderProtocolFamily,
        base_url: &'static str,
        api_key: &'static str,
        slot: ModelSlotKind,
        model_id: &'static str,
        expected: SlotAdmission,
    }

    const CASES: &[SubRuleCase] = &[
        // OpenRouter laser_feedback / voice_jev 官方源站与模型前缀门禁（C4）
        SubRuleCase {
            protocol: OpenRouter,
            base_url: "https://relay.example.com/api/v1",
            api_key: "sk-or-relay",
            slot: LaserFeedback,
            model_id: "typesafe/jev-1.14",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "仅允许官方 https://openrouter.ai 源站",
            },
        },
        SubRuleCase {
            protocol: OpenRouter,
            base_url: "https://openrouter.ai/api/v1",
            api_key: "sk-or-key",
            slot: LaserFeedback,
            model_id: "jev-latest",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "OpenRouter 官方模型须以 typesafe/jev- 开头",
            },
        },
        SubRuleCase {
            protocol: OpenRouter,
            base_url: "https://relay.example.com/api/v1",
            api_key: "sk-or-relay",
            slot: VoiceJev,
            model_id: "typesafe/jev-1.14",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "仅允许官方 https://openrouter.ai 源站",
            },
        },
        SubRuleCase {
            protocol: OpenRouter,
            base_url: "https://openrouter.ai/api/v1",
            api_key: "sk-or-key",
            slot: VoiceJev,
            model_id: "jev-latest",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "OpenRouter 官方模型须以 typesafe/jev- 开头",
            },
        },
        SubRuleCase {
            protocol: OpenRouter,
            base_url: "https://openrouter.ai/api/v1",
            api_key: "sk-or-key",
            slot: VoiceJev,
            model_id: "google/gemini-2.5-flash",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "OpenRouter 官方模型须以 typesafe/jev- 开头",
            },
        },
        // OpenRouter 按协议族拒 voice_tts / voice_asr（即便自定义中转域名也绝不绕过，C5）
        SubRuleCase {
            protocol: OpenRouter,
            base_url: "https://relay.example.com/api/v1",
            api_key: "sk-or-relay",
            slot: VoiceTts,
            model_id: "tts-1",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "纯对话网关 OpenRouter",
            },
        },
        SubRuleCase {
            protocol: OpenRouter,
            base_url: "https://relay.example.com/api/v1",
            api_key: "sk-or-relay",
            slot: VoiceAsr,
            model_id: "whisper-1",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "纯对话网关 OpenRouter",
            },
        },
        // TypeSafe laser_feedback / voice_jev 官方源站与模型前缀门禁
        SubRuleCase {
            protocol: TypeSafe,
            base_url: "https://relay.example.com/v1",
            api_key: "ts-relay-key",
            slot: LaserFeedback,
            model_id: "jev-latest",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "仅允许官方 https://api.typesafe.ai 源站",
            },
        },
        SubRuleCase {
            protocol: TypeSafe,
            base_url: "https://api.typesafe.ai/v1",
            api_key: "ts-key",
            slot: LaserFeedback,
            model_id: "typesafe/jev-1.14",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "TypeSafe 官方直连模型须以 jev- 开头",
            },
        },
        SubRuleCase {
            protocol: TypeSafe,
            base_url: "https://relay.example.com/v1",
            api_key: "ts-relay-key",
            slot: VoiceJev,
            model_id: "jev-latest",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "仅允许官方 https://api.typesafe.ai 源站",
            },
        },
        SubRuleCase {
            protocol: TypeSafe,
            base_url: "https://api.typesafe.ai/v1",
            api_key: "ts-key",
            slot: VoiceJev,
            model_id: "typesafe/jev-1.14",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "TypeSafe 官方直连模型须以 jev- 开头",
            },
        },
        // 纯对话网关拒绝 voice_tts / voice_asr，但允许 voice_llm
        SubRuleCase {
            protocol: OpenAiCompat,
            base_url: "https://api.deepseek.com/v1",
            api_key: "sk-ds-key",
            slot: VoiceTts,
            model_id: "tts-1",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "纯对话网关 DeepSeek 官方 API",
            },
        },
        SubRuleCase {
            protocol: OpenAiCompat,
            base_url: "https://api.deepseek.com/v1",
            api_key: "sk-ds-key",
            slot: VoiceAsr,
            model_id: "whisper-1",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "纯对话网关 DeepSeek 官方 API",
            },
        },
        SubRuleCase {
            protocol: OpenAiCompat,
            base_url: "https://api.deepseek.com/v1",
            api_key: "sk-ds-key",
            slot: VoiceLlm,
            model_id: "deepseek-chat",
            expected: SlotAdmission::Allow,
        },
        SubRuleCase {
            protocol: OpenAiCompat,
            base_url: "https://ark.cn-beijing.volces.com/api/coding/v3",
            api_key: "sk-ark-plan",
            slot: VoiceTts,
            model_id: "tts-1",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "纯对话网关 该 Coding / Token Plan 专属端点",
            },
        },
        SubRuleCase {
            protocol: OpenAiCompat,
            base_url: "https://api.cline.bot/api/v1",
            api_key: "sk-cline-key",
            slot: VoiceAsr,
            model_id: "whisper-1",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "纯对话网关 Cline (api.cline.bot)",
            },
        },
        // OpenAiCompat 填百炼域名同样禁止 voice_asr
        SubRuleCase {
            protocol: OpenAiCompat,
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
            api_key: "sk-ds-compat",
            slot: VoiceAsr,
            model_id: "whisper-1",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "/audio/transcriptions",
            },
        },
        // Token Plan 主机与 sk-sp- 套餐密钥：禁 draw_image（百炼）/ voice_tts / voice_asr，放行文本对话
        SubRuleCase {
            protocol: DashScope,
            base_url: "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
            api_key: "sk-payg",
            slot: DrawImage,
            model_id: "wan2.7-image",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "Token Plan",
            },
        },
        SubRuleCase {
            protocol: DashScope,
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
            api_key: "sk-sp-plan-key",
            slot: DrawImage,
            model_id: "z-image-turbo",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "sk-sp-",
            },
        },
        SubRuleCase {
            protocol: DashScope,
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
            api_key: "sk-sp-plan-key",
            slot: VoiceTts,
            model_id: "qwen3-tts-flash",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "sk-sp-",
            },
        },
        SubRuleCase {
            protocol: DashScope,
            base_url: "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
            api_key: "sk-sp-plan-key",
            slot: VoiceLlm,
            model_id: "qwen-plus",
            expected: SlotAdmission::Allow,
        },
        SubRuleCase {
            protocol: DashScope,
            base_url: "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
            api_key: "sk-sp-plan-key",
            slot: DrawText,
            model_id: "qwen-plus",
            expected: SlotAdmission::Allow,
        },
        // -realtime / -filetrans 专用协议模型禁用于 HTTP TTS / ASR 槽位
        SubRuleCase {
            protocol: DashScope,
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
            api_key: "sk-payg",
            slot: VoiceTts,
            model_id: "qwen3-tts-flash-realtime",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "-realtime",
            },
        },
        SubRuleCase {
            protocol: OpenAiCompat,
            base_url: "https://api.openai.com/v1",
            api_key: "sk-oai",
            slot: VoiceAsr,
            model_id: "paraformer-filetrans-v2",
            expected: SlotAdmission::Reject {
                error_code: "invalid_input",
                msg_contains: "-filetrans",
            },
        },
    ];

    for case in CASES {
        let db = RuntimeDb::open_memory().unwrap();
        let created = match create_provider(
            &db,
            CreateProviderInput {
                name: "细粒度规则供应商".into(),
                protocol: case.protocol,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: case.base_url.into(),
                key_requirement: KeyRequirement::Required,
                api_key: Some(case.api_key.into()),
                expected_registry_revision: 0,
            },
            1_000,
        ) {
            Ok(ok) => ok,
            Err(err) => {
                match case.expected {
                    SlotAdmission::Allow => {
                        panic!("期望允许，create_provider 却拒绝：{err}")
                    }
                    SlotAdmission::Reject {
                        error_code,
                        msg_contains,
                    } => {
                        assert_eq!(err.error_code(), error_code);
                        assert!(
                            err.to_string().contains(msg_contains),
                            "期望包含 `{msg_contains}`，实际 `{err}`"
                        );
                    }
                }
                continue;
            }
        };
        let provider = created.data.record;
        let binding = SlotBinding::RegistryRef {
            provider_id: provider.id,
            model_id: case.model_id.into(),
            expected_binding_scope: provider.binding_scope,
            extras: SlotExtras::default(),
            fallback: None,
        };
        let res = set_slot_binding(&db, case.slot, binding, created.registry_revision, 2_000);
        match case.expected {
            SlotAdmission::Allow => {
                assert!(
                    res.is_ok(),
                    "应放行 {:?} {} on {:?}: {:?}",
                    case.protocol,
                    case.base_url,
                    case.slot,
                    res.err()
                );
            }
            SlotAdmission::Reject {
                error_code,
                msg_contains,
            } => {
                let err = res.unwrap_err();
                assert_eq!(err.error_code(), error_code);
                assert!(
                    err.user_message().contains(msg_contains),
                    "期望包含 `{msg_contains}`，实际 `{}`",
                    err.user_message()
                );
            }
        }
    }

    // 单层备用槽门禁：无状态文本槽（voice_llm / draw_text）直接放行，非文本槽拒绝 fallback_not_allowed
    let db = RuntimeDb::open_memory().unwrap();
    let created = create_provider(&db, default_provider_input(OpenAiCompat, 0), 1_000).unwrap();
    let provider = created.data.record;
    let fallback_ref = FallbackSlotRef {
        provider_id: provider.id.clone(),
        model_id: "gpt-4o".into(),
        expected_binding_scope: provider.binding_scope.clone(),
        cloud_egress_confirmed: true,
    };
    let mut rev = created.registry_revision;
    for text_slot in [VoiceLlm, DrawText] {
        rev = set_slot_binding(
            &db,
            text_slot,
            SlotBinding::RegistryRef {
                provider_id: provider.id.clone(),
                model_id: "gpt-4o-mini".into(),
                expected_binding_scope: provider.binding_scope.clone(),
                extras: SlotExtras::default(),
                fallback: Some(fallback_ref.clone()),
            },
            rev,
            2_000,
        )
        .unwrap()
        .registry_revision;
    }
    for non_text_slot in [DrawImage, VoiceVision, VoiceTts, VoiceAsr] {
        let err = set_slot_binding(
            &db,
            non_text_slot,
            SlotBinding::RegistryRef {
                provider_id: provider.id.clone(),
                model_id: "gpt-4o-mini".into(),
                expected_binding_scope: provider.binding_scope.clone(),
                extras: SlotExtras::default(),
                fallback: Some(fallback_ref.clone()),
            },
            rev,
            2_100,
        )
        .unwrap_err();
        assert!(matches!(err, ProviderRegistryError::FallbackNotAllowed(_)));
        assert_eq!(err.error_code(), "fallback_not_allowed");
    }
}

fn json_obj(val: Value) -> Map<String, Value> {
    val.as_object().unwrap().clone()
}

#[test]
fn jev_feedback_enum_wire_names_and_messages_golden_snapshot() {
    use JevFeedbackSource::{
        LocalJev, RegistryLocalGateway, RegistryOpenRouter, RegistryTypeSafe, Unconfigured,
    };

    const SOURCES: [(JevFeedbackSource, &str); 5] = [
        (LocalJev, "local_jev"),
        (RegistryOpenRouter, "registry_openrouter"),
        (RegistryTypeSafe, "registry_typesafe"),
        (RegistryLocalGateway, "registry_local_gateway"),
        (Unconfigured, "unconfigured"),
    ];
    for (source, expected) in SOURCES {
        assert_eq!(source.as_str(), expected);
    }

    use JevFeedbackUnavailableReason::{
        LocalModelNotInstalled, RegistryProviderUnavailable, SlotUnbound,
    };
    const REASONS: [(JevFeedbackUnavailableReason, &str); 3] = [
        (LocalModelNotInstalled, "本地 Jev 模型尚未下载"),
        (
            RegistryProviderUnavailable,
            "统一供应商账本中的加工反馈槽位已停用、范围失配或缺少密钥，请前往供应商账本检查",
        ),
        (
            SlotUnbound,
            "加工反馈尚未在统一模型供应商账本绑定「加工反馈」槽位",
        ),
    ];
    for (reason, expected_msg) in REASONS {
        assert_eq!(reason.message(), expected_msg);
    }
}

#[test]
fn resolve_jev_feedback_config_with_ports_covers_all_five_sources_and_never_sniffs_legacy_secrets()
{
    use ModelSlotKind::LaserFeedback;
    use ProviderProtocolFamily::{LocalGateway, OpenRouter, TypeSafe};

    // 1) LocalJev（已安装 + 未安装 + 优先级高于账本）
    {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret("jev_api_key", "sk-or-ignored", 1.0).unwrap();
        let settings = json_obj(json!({
            "jev_enabled": true,
            "voice": {
                "builtin_local": { "jev_model": LOCAL_ONEJEV_4B_MODEL }
            }
        }));
        let installed = resolve_jev_feedback_config_with_ports(&settings, Some(&db), &[], |id| {
            id == LOCAL_ONEJEV_4B_MODEL
        })
        .unwrap();
        assert!(installed.enabled);
        assert!(installed.configured);
        assert!(installed.is_local());
        assert_eq!(installed.source, JevFeedbackSource::LocalJev);
        assert_eq!(installed.endpoint, LOCAL_JEV_ENDPOINT);
        assert_eq!(installed.provider, "Local Jev");
        assert_eq!(installed.model, LOCAL_ONEJEV_4B_MODEL);
        assert_eq!(installed.upstream_model, "jev-latest");
        assert_eq!(installed.api_key(), None);
        assert_eq!(installed.unavailable_reason, None);

        let settings_laya = json_obj(json!({
            "jev_enabled": true,
            "voice": {
                "builtin_local": { "jev_model": LOCAL_LAYA_JEV_MODEL }
            }
        }));
        let missing =
            resolve_jev_feedback_config_with_ports(&settings_laya, Some(&db), &[], |_| false)
                .unwrap();
        assert!(!missing.configured);
        assert_eq!(missing.source, JevFeedbackSource::LocalJev);
        assert_eq!(missing.model, LOCAL_LAYA_JEV_MODEL);
        assert_eq!(missing.upstream_model, "multilingual");
        assert_eq!(
            missing.unavailable_reason,
            Some(JevFeedbackUnavailableReason::LocalModelNotInstalled)
        );
    }

    // 2) RegistryOpenRouter（仅使用账本密钥，绝不读旧 jev_api_key）
    {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret("jev_api_key", "sk-legacy-or", 1.0).unwrap();
        let created = create_provider(
            &db,
            CreateProviderInput {
                name: "OpenRouter 账本".into(),
                protocol: OpenRouter,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: "https://openrouter.ai/api/v1".into(),
                key_requirement: KeyRequirement::Required,
                api_key: Some("sk-reg-or".into()),
                expected_registry_revision: 0,
            },
            1_000,
        )
        .unwrap();
        let prov = created.data.record;
        set_slot_binding(
            &db,
            LaserFeedback,
            SlotBinding::RegistryRef {
                provider_id: prov.id,
                model_id: "typesafe/jev-1.14".into(),
                expected_binding_scope: prov.binding_scope,
                extras: SlotExtras::default(),
                fallback: None,
            },
            created.registry_revision,
            2_000,
        )
        .unwrap();

        let settings = json_obj(json!({"jev_enabled": true}));
        let cfg =
            resolve_jev_feedback_config_with_ports(&settings, Some(&db), &[], |_| false).unwrap();
        assert!(cfg.configured);
        assert!(!cfg.is_local());
        assert_eq!(cfg.source, JevFeedbackSource::RegistryOpenRouter);
        assert_eq!(cfg.endpoint, OPENROUTER_DECISIONS_URL);
        assert_eq!(cfg.provider, "OpenRouter");
        assert_eq!(cfg.model, "typesafe/jev-1.14");
        assert_eq!(cfg.upstream_model, "typesafe/jev-1.14");
        assert_eq!(cfg.api_key(), Some("sk-reg-or"));
        assert_eq!(cfg.unavailable_reason, None);
    }

    // 3) RegistryTypeSafe
    {
        let db = RuntimeDb::open_memory().unwrap();
        let created = create_provider(
            &db,
            CreateProviderInput {
                name: "TypeSafe 账本".into(),
                protocol: TypeSafe,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: "https://api.typesafe.ai/v1".into(),
                key_requirement: KeyRequirement::Required,
                api_key: Some("ts-reg-key".into()),
                expected_registry_revision: 0,
            },
            1_000,
        )
        .unwrap();
        let prov = created.data.record;
        set_slot_binding(
            &db,
            LaserFeedback,
            SlotBinding::RegistryRef {
                provider_id: prov.id,
                model_id: DEFAULT_TYPESAFE_JEV_MODEL.into(),
                expected_binding_scope: prov.binding_scope,
                extras: SlotExtras::default(),
                fallback: None,
            },
            created.registry_revision,
            2_000,
        )
        .unwrap();

        let settings = json_obj(json!({"jev_enabled": true}));
        let cfg =
            resolve_jev_feedback_config_with_ports(&settings, Some(&db), &[], |_| false).unwrap();
        assert!(cfg.configured);
        assert!(!cfg.is_local());
        assert_eq!(cfg.source, JevFeedbackSource::RegistryTypeSafe);
        assert_eq!(cfg.endpoint, TYPESAFE_SYSTEMONE_URL);
        assert_eq!(cfg.provider, "TypeSafe");
        assert_eq!(cfg.model, DEFAULT_TYPESAFE_JEV_MODEL);
        assert_eq!(cfg.upstream_model, DEFAULT_TYPESAFE_JEV_MODEL);
        assert_eq!(cfg.api_key(), Some("ts-reg-key"));
        assert_eq!(cfg.unavailable_reason, None);
    }

    // 4) RegistryLocalGateway（放行 + 自环端口拦截 fail-closed + 停用供应商 fail-closed + 解绑槽位回退 Unbound，均绝不嗅探旧 jev_api_key）
    {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret("jev_api_key", "sk-legacy-never-sniff", 1.0)
            .unwrap();
        let created = create_provider(
            &db,
            CreateProviderInput {
                name: "本机 Magpie".into(),
                protocol: LocalGateway,
                vendor_id: None,
                region_id: None,
                gateway_preset: Some(LocalGatewayPreset::Magpie),
                enabled: true,
                base_url: "http://127.0.0.1:3425/v1".into(),
                key_requirement: KeyRequirement::Optional,
                api_key: None,
                expected_registry_revision: 0,
            },
            1_000,
        )
        .unwrap();
        let prov = created.data.record;
        let bind = set_slot_binding(
            &db,
            LaserFeedback,
            SlotBinding::RegistryRef {
                provider_id: prov.id.clone(),
                model_id: LOCAL_ONEJEV_4B_MODEL.into(),
                expected_binding_scope: prov.binding_scope.clone(),
                extras: SlotExtras::default(),
                fallback: None,
            },
            created.registry_revision,
            2_000,
        )
        .unwrap();

        let settings = json_obj(json!({"jev_enabled": true}));
        let ok = resolve_jev_feedback_config_with_ports(&settings, Some(&db), &[18765], |_| false)
            .unwrap();
        assert!(ok.configured);
        assert!(ok.is_local());
        assert_eq!(ok.source, JevFeedbackSource::RegistryLocalGateway);
        assert_eq!(ok.endpoint, "http://127.0.0.1:3425/v1/systemone");
        assert_eq!(ok.provider, "Local Gateway");
        assert_eq!(ok.model, LOCAL_ONEJEV_4B_MODEL);
        assert_eq!(ok.upstream_model, "jev-latest");
        assert_eq!(ok.api_key(), None);
        assert_eq!(ok.unavailable_reason, None);

        // 命中 MOSS 自身监听端口时 fail-closed，绝不回退旧 jev_api_key
        let self_port_blocked =
            resolve_jev_feedback_config_with_ports(&settings, Some(&db), &[3425], |_| false)
                .unwrap();
        assert!(!self_port_blocked.configured);
        assert_eq!(self_port_blocked.source, JevFeedbackSource::Unconfigured);
        assert_eq!(self_port_blocked.api_key(), None);
        assert_eq!(
            self_port_blocked.unavailable_reason,
            Some(JevFeedbackUnavailableReason::RegistryProviderUnavailable)
        );

        // 停用供应商同样 fail-closed，绝不回退旧 jev_api_key
        let updated = update_provider(
            &db,
            &prov.id,
            UpdateProviderInput {
                name: "本机 Magpie".into(),
                protocol: LocalGateway,
                vendor_id: None,
                region_id: None,
                gateway_preset: Some(LocalGatewayPreset::Magpie),
                enabled: false,
                base_url: "http://127.0.0.1:3425/v1".into(),
                key_requirement: KeyRequirement::Optional,
                key_action: KeyAction::Keep {},
                expected_registry_revision: bind.registry_revision,
            },
            3_000,
        )
        .unwrap();
        let disabled =
            resolve_jev_feedback_config_with_ports(&settings, Some(&db), &[], |_| false).unwrap();
        assert!(!disabled.configured);
        assert_eq!(disabled.source, JevFeedbackSource::Unconfigured);
        assert_eq!(disabled.api_key(), None);
        assert_eq!(
            disabled.unavailable_reason,
            Some(JevFeedbackUnavailableReason::RegistryProviderUnavailable)
        );

        // 将 laser_feedback 显式解绑为 Unbound 后：旧 jev_api_key 依然存在，但必须返回 Unconfigured / SlotUnbound
        set_slot_binding(
            &db,
            LaserFeedback,
            SlotBinding::Unbound {},
            updated.registry_revision,
            4_000,
        )
        .unwrap();
        let unbound_after_clear =
            resolve_jev_feedback_config_with_ports(&settings, Some(&db), &[], |_| false).unwrap();
        assert!(!unbound_after_clear.configured);
        assert_eq!(unbound_after_clear.source, JevFeedbackSource::Unconfigured);
        assert_eq!(unbound_after_clear.api_key(), None);
        assert_eq!(
            unbound_after_clear.unavailable_reason,
            Some(JevFeedbackUnavailableReason::SlotUnbound)
        );
    }

    // 5) Unconfigured / SlotUnbound：旧密钥全部存在 + 槽位 Unbound（未初始化与已初始化未绑双态）→ 绝不嗅探任何旧密钥
    {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret("jev_api_key", "sk-or-top-must-not-sniff", 1.0)
            .unwrap();
        db.set_secret("voice.jev.profile.or_p", "sk-or-prof-must-not-sniff", 1.0)
            .unwrap();
        db.set_secret("voice.jev.profile.ts_p", "ts-prof-must-not-sniff", 1.0)
            .unwrap();
        db.set_secret("voice.jev.profile.relay", "sk-relay-must-not-sniff", 1.0)
            .unwrap();
        db.set_secret("voice.llm.main", "demo-or-llm-main-must-not-sniff", 1.0)
            .unwrap();
        db.set_secret("voice.llm.profile.or_llm", "sk-or-llm-must-not-sniff", 1.0)
            .unwrap();

        let legacy_settings_cases = [
            json_obj(json!({"jev_enabled": false})),
            json_obj(json!({"jev_enabled": true})),
            json_obj(json!({
                "jev_enabled": true,
                "jev_endpoint": TYPESAFE_SYSTEMONE_URL,
                "voice": {
                    "builtin_jev": {
                        "active_profile": "or_p",
                        "profiles": [
                            { "id": "or_p", "url": OPENROUTER_DECISIONS_URL, "model": "typesafe/jev-2.5" },
                            { "id": "ts_p", "url": TYPESAFE_SYSTEMONE_URL, "model": "jev-1.14" }
                        ]
                    }
                }
            })),
            json_obj(json!({
                "jev_enabled": true,
                "voice": {
                    "builtin_jev": {
                        "active_profile": "ts_p",
                        "profiles": [
                            { "id": "ts_p", "url": TYPESAFE_SYSTEMONE_URL, "model": "jev-1.14" }
                        ]
                    }
                }
            })),
            json_obj(json!({
                "jev_enabled": true,
                "voice": {
                    "builtin_jev": {
                        "active_profile": "relay",
                        "profiles": [
                            { "id": "relay", "url": "https://relay.example.test/v1/decisions", "model": "custom/m" },
                            { "id": "ts_p", "url": TYPESAFE_SYSTEMONE_URL, "model": "jev-latest" }
                        ]
                    },
                    "builtin_models": {
                        "llm_active": "or_llm",
                        "llm_profiles": [
                            { "id": "or_llm", "kind": "openai", "url": "https://openrouter.ai/api/v1" }
                        ]
                    }
                }
            })),
        ];

        // 5a) 未初始化账本（Uninitialized）
        for settings in &legacy_settings_cases {
            let cfg = resolve_jev_feedback_config_with_ports(settings, Some(&db), &[], |_| false)
                .unwrap();
            assert!(!cfg.configured);
            assert_eq!(cfg.source, JevFeedbackSource::Unconfigured);
            assert_eq!(cfg.endpoint, DEFAULT_JEV_ENDPOINT);
            assert_eq!(cfg.provider, "OpenRouter");
            assert_eq!(cfg.model, DEFAULT_JEV_MODEL);
            assert_eq!(cfg.api_key(), None);
            assert_eq!(
                cfg.unavailable_reason,
                Some(JevFeedbackUnavailableReason::SlotUnbound)
            );
        }

        // 5b) 已初始化账本（RegistryActive）但 laser_feedback 为 Unbound
        create_provider(
            &db,
            CreateProviderInput {
                name: "OpenRouter 未绑定".into(),
                protocol: OpenRouter,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: "https://openrouter.ai/api/v1".into(),
                key_requirement: KeyRequirement::Required,
                api_key: Some("sk-or-reg-unbound".into()),
                expected_registry_revision: 0,
            },
            1_000,
        )
        .unwrap();
        for settings in &legacy_settings_cases {
            let cfg = resolve_jev_feedback_config_with_ports(settings, Some(&db), &[], |_| false)
                .unwrap();
            assert!(!cfg.configured);
            assert_eq!(cfg.source, JevFeedbackSource::Unconfigured);
            assert_eq!(cfg.api_key(), None);
            assert_eq!(
                cfg.unavailable_reason,
                Some(JevFeedbackUnavailableReason::SlotUnbound)
            );
        }

        // 5c) 无数据库连接且无本地 Jev → 同样返回 Unconfigured / SlotUnbound
        let no_db =
            resolve_jev_feedback_config_with_ports(&legacy_settings_cases[1], None, &[], |_| false)
                .unwrap();
        assert!(!no_db.configured);
        assert_eq!(no_db.source, JevFeedbackSource::Unconfigured);
        assert_eq!(no_db.api_key(), None);
        assert_eq!(
            no_db.unavailable_reason,
            Some(JevFeedbackUnavailableReason::SlotUnbound)
        );

        // 5d) 损坏账本库（孤儿 ai.provider.* 密钥）+ 旧 jev_api_key 存在 → 严格 Err fail-closed，绝不降级
        let db_corrupt = RuntimeDb::open_memory().unwrap();
        db_corrupt
            .set_secret("jev_api_key", "demo-or-must-not-rescue-corrupt-db", 1.0)
            .unwrap();
        db_corrupt
            .set_secret("ai.provider.prov_orphan.api_key", "sk-orphan", 1.0)
            .unwrap();
        assert!(
            resolve_jev_feedback_config_with_ports(
                &legacy_settings_cases[1],
                Some(&db_corrupt),
                &[],
                |_| false,
            )
            .is_err()
        );
    }
}
