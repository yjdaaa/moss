//! 运行时协议准入与 Jev 解析黄金基线快照测试（已接入 `moss_ai_protocol::catalog` 唯一真源，收口 C4 / C5）。
//!
//! 锁定终局协议架构下的精确不变量：
//! - 完整 **9 协议 × 8 槽位 = 72 格** `set_slot_binding` 准入矩阵（`voice_jev` 仅允许 `OpenRouter` / `TypeSafe` / `LocalGateway`，`voice_tts` / `voice_asr` 按协议族拒 `OpenRouter`，新增 `DoubaoWs` 仅 `VoiceAsr`/`VoiceTts`、`EdgeTts` 与 `GptSovits` 仅 `VoiceTts`）；
//! - 协议/URL/密钥/模型/`prompt_text` 细粒度门禁（纯对话网关拒 TTS/ASR、百炼禁 ASR、Token Plan 与 `sk-sp-` 禁图/音频、
//!   TypeSafe 与 OpenRouter 官方源站与模型前缀、语音槽位总开关、`prompt_text` 仅允许 `VoiceTts + GptSovits`）；
//! - `resolve_jev_feedback_config_with_ports` 覆盖全部 10 种 `JevFeedbackSource` 变体、
//!   `forbid_self_ports` 自环端口拦截与 **`jev_api_key` 仅属 OpenRouter** 的隔离断言。

use laser_runtime::db::RuntimeDb;
use laser_runtime::jev_feedback::{
    DEFAULT_JEV_ENDPOINT, DEFAULT_JEV_MODEL, DEFAULT_TYPESAFE_JEV_MODEL, JEV_API_KEY_SECRET,
    JevFeedbackSource, JevFeedbackUnavailableReason, JevKeyOwner, LOCAL_JEV_ENDPOINT,
    LOCAL_LAYA_JEV_MODEL, LOCAL_ONEJEV_4B_MODEL, OPENROUTER_DECISIONS_URL, TYPESAFE_SYSTEMONE_URL,
    resolve_jev_feedback_config_with_ports,
};
use laser_runtime::provider_registry::{
    ALL_SLOT_KINDS, CreateProviderInput, KeyAction, ProviderRegistryError, UpdateProviderInput,
    create_provider, read_registry_snapshot, set_slot_binding, update_provider,
};
use moss_ai_protocol::registry::{
    KeyRequirement, LocalGatewayPreset, ModelSlotKind, ProviderProtocolFamily, SlotBinding,
    SlotExtras,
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
fn set_slot_binding_9x8_72_cell_admission_matrix_golden_snapshot() {
    use ModelSlotKind::{
        DrawImage, DrawText, LaserFeedback, VoiceAsr, VoiceJev, VoiceLlm, VoiceTts, VoiceVision,
    };
    use ProviderProtocolFamily::{
        DashScope, DoubaoWs, EdgeTts, GeminiNative, GptSovits, LocalGateway, OpenAiCompat,
        OpenRouter, TypeSafe,
    };
    use SlotAdmission::{Allow, Reject};

    const ALL_PROTOCOLS: [ProviderProtocolFamily; 9] = [
        OpenRouter,
        TypeSafe,
        OpenAiCompat,
        DashScope,
        GeminiNative,
        LocalGateway,
        DoubaoWs,
        EdgeTts,
        GptSovits,
    ];

    const MATRIX: [MatrixCell; 72] = [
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
    ];

    // 验证矩阵严格覆盖全部 9 × 8 = 72 格且无遗漏、无重复
    for protocol in ALL_PROTOCOLS {
        for slot in ALL_SLOT_KINDS {
            let matches = MATRIX
                .iter()
                .filter(|cell| cell.protocol == protocol && cell.slot == slot)
                .count();
            assert_eq!(
                matches, 1,
                "72 格矩阵中 ({protocol:?}, {slot:?}) 必须出现且仅出现 1 次"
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
        let result = set_slot_binding(
            &db,
            cell.slot,
            binding,
            created.registry_revision,
            true,
            false,
            2_000,
        );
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

    assert_eq!(allowed_count, 33);
    assert_eq!(rejected_count, 39);
    assert_eq!(allowed_count + rejected_count, 72);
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
        let res = set_slot_binding(
            &db,
            case.slot,
            binding,
            created.registry_revision,
            true,
            false,
            2_000,
        );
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

    // allow_voice_slots = false 时，全部 5 个语音槽位必须返回 voice_slots_not_enabled_yet
    let db = RuntimeDb::open_memory().unwrap();
    let created = create_provider(&db, default_provider_input(OpenAiCompat, 0), 1_000).unwrap();
    let provider = created.data.record;
    for voice_slot in [VoiceLlm, VoiceVision, VoiceTts, VoiceAsr, VoiceJev] {
        let err = set_slot_binding(
            &db,
            voice_slot,
            SlotBinding::RegistryRef {
                provider_id: provider.id.clone(),
                model_id: "gpt-4o-mini".into(),
                expected_binding_scope: provider.binding_scope.clone(),
                extras: SlotExtras::default(),
                fallback: None,
            },
            created.registry_revision,
            false,
            false,
            2_000,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            ProviderRegistryError::VoiceSlotsNotEnabledYet
        ));
        assert_eq!(err.error_code(), "voice_slots_not_enabled_yet");
    }
}

fn json_obj(val: Value) -> Map<String, Value> {
    val.as_object().unwrap().clone()
}

#[test]
fn jev_feedback_enum_wire_names_and_messages_golden_snapshot() {
    use JevFeedbackSource::{
        LocalJev, OpenRouterActive, OpenRouterLlmReuse, OpenRouterSavedFallback,
        RegistryLocalGateway, RegistryOpenRouter, RegistryTypeSafe, TypeSafeActive,
        TypeSafeSavedFallback, Unconfigured,
    };

    const SOURCES: [(JevFeedbackSource, &str); 10] = [
        (LocalJev, "local_jev"),
        (RegistryOpenRouter, "registry_openrouter"),
        (RegistryTypeSafe, "registry_typesafe"),
        (RegistryLocalGateway, "registry_local_gateway"),
        (OpenRouterActive, "openrouter"),
        (OpenRouterSavedFallback, "openrouter_fallback"),
        (OpenRouterLlmReuse, "openrouter_llm_reuse"),
        (TypeSafeActive, "typesafe"),
        (TypeSafeSavedFallback, "typesafe_fallback"),
        (Unconfigured, "unconfigured"),
    ];
    for (source, expected) in SOURCES {
        assert_eq!(source.as_str(), expected);
    }

    const OWNERS: [(JevKeyOwner, &str); 5] = [
        (JevKeyOwner::Registry, "registry"),
        (JevKeyOwner::Jev, "jev"),
        (JevKeyOwner::VoiceProfile, "voice_profile"),
        (JevKeyOwner::LlmReuse, "llm_reuse"),
        (JevKeyOwner::None, "none"),
    ];
    for (owner, expected) in OWNERS {
        assert_eq!(owner.as_str(), expected);
    }

    use JevFeedbackUnavailableReason::{
        CustomRelayUnsupported, LocalModelNotInstalled, MissingOpenRouterKey, MissingTypeSafeKey,
        RegistryProviderUnavailable,
    };
    const REASONS: [(JevFeedbackUnavailableReason, &str); 5] = [
        (
            CustomRelayUnsupported,
            "加工反馈只支持官方 TypeSafe / OpenRouter / 本地 Jev，当前自定义中转不用于加工反馈",
        ),
        (MissingOpenRouterKey, "未配置官方 OpenRouter API Key"),
        (MissingTypeSafeKey, "未配置官方 TypeSafe API Key"),
        (LocalModelNotInstalled, "本地 Jev 模型尚未下载"),
        (
            RegistryProviderUnavailable,
            "统一供应商账本中的加工反馈槽位已停用、范围失配或缺少密钥，请前往供应商账本检查",
        ),
    ];
    for (reason, expected_msg) in REASONS {
        assert_eq!(reason.message(), expected_msg);
    }
}

#[test]
fn resolve_jev_feedback_config_with_ports_covers_all_ten_sources_and_key_isolation() {
    use ModelSlotKind::LaserFeedback;
    use ProviderProtocolFamily::{LocalGateway, OpenRouter, TypeSafe};

    // 1) LocalJev（已安装 + 未安装 + 优先级高于账本与云端）
    {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret(JEV_API_KEY_SECRET, "sk-or-ignored", 1.0)
            .unwrap();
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
        assert_eq!(installed.key_owner, JevKeyOwner::None);
        assert_eq!(installed.key_secret_name(), None);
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

    // 2) RegistryOpenRouter（账本优先于旧配置，返回 Registry 归属且不暴露 secret_name）
    {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret(JEV_API_KEY_SECRET, "sk-legacy-or", 1.0)
            .unwrap();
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
            false,
            false,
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
        assert_eq!(cfg.key_owner, JevKeyOwner::Registry);
        assert_eq!(cfg.key_secret_name(), None);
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
            false,
            false,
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
        assert_eq!(cfg.key_owner, JevKeyOwner::Registry);
        assert_eq!(cfg.key_secret_name(), None);
        assert_eq!(cfg.unavailable_reason, None);
    }

    // 4) RegistryLocalGateway（放行 + 自环端口拦截 fail-closed + 停用供应商 fail-closed 不嗅探旧密钥）
    {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret(JEV_API_KEY_SECRET, "sk-legacy-never-sniff", 1.0)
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
            false,
            false,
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
        assert_eq!(ok.key_owner, JevKeyOwner::Registry);
        assert_eq!(ok.unavailable_reason, None);

        // 命中 MOSS 自身监听端口时 fail-closed，绝不回退旧 jev_api_key
        let self_port_blocked =
            resolve_jev_feedback_config_with_ports(&settings, Some(&db), &[3425], |_| false)
                .unwrap();
        assert!(!self_port_blocked.configured);
        assert_eq!(self_port_blocked.source, JevFeedbackSource::Unconfigured);
        assert_eq!(self_port_blocked.api_key(), None);
        assert_eq!(self_port_blocked.key_owner, JevKeyOwner::Registry);
        assert_eq!(
            self_port_blocked.unavailable_reason,
            Some(JevFeedbackUnavailableReason::RegistryProviderUnavailable)
        );

        // 停用供应商同样 fail-closed，绝不回退旧 jev_api_key
        update_provider(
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
    }

    // 5) OpenRouterActive（旧顶层 jev_api_key + 激活 OpenRouter profile 自有密钥优先）
    {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret(JEV_API_KEY_SECRET, "sk-or-top", 1.0).unwrap();
        let standalone_settings = json_obj(json!({"jev_enabled": true}));
        let cfg_top =
            resolve_jev_feedback_config_with_ports(&standalone_settings, Some(&db), &[], |_| false)
                .unwrap();
        assert!(cfg_top.configured);
        assert_eq!(cfg_top.source, JevFeedbackSource::OpenRouterActive);
        assert_eq!(cfg_top.endpoint, DEFAULT_JEV_ENDPOINT);
        assert_eq!(cfg_top.provider, "OpenRouter");
        assert_eq!(cfg_top.model, DEFAULT_JEV_MODEL);
        assert_eq!(cfg_top.api_key(), Some("sk-or-top"));
        assert_eq!(cfg_top.key_owner, JevKeyOwner::Jev);
        assert_eq!(cfg_top.key_secret_name(), Some(JEV_API_KEY_SECRET));

        db.set_secret("voice.jev.profile.or_p", "sk-or-prof", 2.0)
            .unwrap();
        let prof_settings = json_obj(json!({
            "jev_enabled": true,
            "voice": {
                "builtin_jev": {
                    "active_profile": "or_p",
                    "profiles": [
                        { "id": "or_p", "url": OPENROUTER_DECISIONS_URL, "model": "typesafe/jev-2.5" }
                    ]
                }
            }
        }));
        let cfg_prof =
            resolve_jev_feedback_config_with_ports(&prof_settings, Some(&db), &[], |_| false)
                .unwrap();
        assert_eq!(cfg_prof.source, JevFeedbackSource::OpenRouterActive);
        assert_eq!(cfg_prof.model, "typesafe/jev-2.5");
        assert_eq!(cfg_prof.api_key(), Some("sk-or-prof"));
        assert_eq!(cfg_prof.key_owner, JevKeyOwner::VoiceProfile);
        assert_eq!(cfg_prof.key_secret_name(), Some("voice.jev.profile.or_p"));
    }

    // 6) TypeSafeActive
    {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret("voice.jev.profile.ts_p", "ts-own-key", 1.0)
            .unwrap();
        let settings = json_obj(json!({
            "jev_enabled": true,
            "voice": {
                "builtin_jev": {
                    "active_profile": "ts_p",
                    "profiles": [
                        { "id": "ts_p", "url": TYPESAFE_SYSTEMONE_URL, "model": "jev-1.14" }
                    ]
                }
            }
        }));
        let cfg =
            resolve_jev_feedback_config_with_ports(&settings, Some(&db), &[], |_| false).unwrap();
        assert!(cfg.configured);
        assert_eq!(cfg.source, JevFeedbackSource::TypeSafeActive);
        assert_eq!(cfg.endpoint, TYPESAFE_SYSTEMONE_URL);
        assert_eq!(cfg.provider, "TypeSafe");
        assert_eq!(cfg.model, "jev-1.14");
        assert_eq!(cfg.upstream_model, "jev-1.14");
        assert_eq!(cfg.api_key(), Some("ts-own-key"));
        assert_eq!(cfg.key_owner, JevKeyOwner::VoiceProfile);
        assert_eq!(cfg.key_secret_name(), Some("voice.jev.profile.ts_p"));
        assert_eq!(cfg.unavailable_reason, None);
    }

    // 7) TypeSafeSavedFallback（激活自定义中转、无 jev_api_key、仅存官方 TypeSafe profile 密钥）
    {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret("voice.jev.profile.relay", "sk-relay-only", 1.0)
            .unwrap();
        db.set_secret("voice.jev.profile.ts_fb", "ts-fb-key", 1.0)
            .unwrap();
        let settings = json_obj(json!({
            "jev_enabled": true,
            "voice": {
                "builtin_jev": {
                    "active_profile": "relay",
                    "profiles": [
                        { "id": "relay", "url": "https://relay.example.test/v1/decisions", "model": "custom/m" },
                        { "id": "ts_fb", "url": TYPESAFE_SYSTEMONE_URL, "model": "jev-latest" }
                    ]
                }
            }
        }));
        let cfg =
            resolve_jev_feedback_config_with_ports(&settings, Some(&db), &[], |_| false).unwrap();
        assert!(cfg.configured);
        assert!(cfg.active_cloud_is_custom_relay);
        assert_eq!(cfg.source, JevFeedbackSource::TypeSafeSavedFallback);
        assert_eq!(cfg.endpoint, TYPESAFE_SYSTEMONE_URL);
        assert_eq!(cfg.provider, "TypeSafe");
        assert_eq!(cfg.model, "jev-latest");
        assert_eq!(cfg.api_key(), Some("ts-fb-key"));
        assert_eq!(cfg.key_owner, JevKeyOwner::VoiceProfile);
        assert_eq!(cfg.key_secret_name(), Some("voice.jev.profile.ts_fb"));
        assert_eq!(cfg.unavailable_reason, None);
    }

    // 8) OpenRouterSavedFallback（激活自定义中转，分别验证 jev_api_key 回退与 OpenRouter profile 回退）
    {
        let db_top = RuntimeDb::open_memory().unwrap();
        db_top
            .set_secret("voice.jev.profile.relay", "sk-relay-only", 1.0)
            .unwrap();
        db_top
            .set_secret(JEV_API_KEY_SECRET, "sk-or-saved-top", 1.0)
            .unwrap();
        db_top
            .set_secret("voice.jev.profile.ts_other", "ts-other-key", 1.0)
            .unwrap();
        let settings = json_obj(json!({
            "jev_enabled": true,
            "voice": {
                "builtin_jev": {
                    "active_profile": "relay",
                    "profiles": [
                        { "id": "relay", "url": "https://relay.example.test/v1/decisions", "model": "custom/m" },
                        { "id": "ts_other", "url": TYPESAFE_SYSTEMONE_URL, "model": "jev-latest" }
                    ]
                }
            }
        }));
        let cfg_top =
            resolve_jev_feedback_config_with_ports(&settings, Some(&db_top), &[], |_| false)
                .unwrap();
        assert!(cfg_top.configured);
        assert!(cfg_top.active_cloud_is_custom_relay);
        assert_eq!(cfg_top.source, JevFeedbackSource::OpenRouterSavedFallback);
        assert_eq!(cfg_top.endpoint, OPENROUTER_DECISIONS_URL);
        assert_eq!(cfg_top.provider, "OpenRouter");
        assert_eq!(cfg_top.api_key(), Some("sk-or-saved-top"));
        assert_eq!(cfg_top.key_owner, JevKeyOwner::Jev);
        assert_eq!(cfg_top.key_secret_name(), Some(JEV_API_KEY_SECRET));

        let db_prof = RuntimeDb::open_memory().unwrap();
        db_prof
            .set_secret("voice.jev.profile.relay", "sk-relay-only", 1.0)
            .unwrap();
        db_prof
            .set_secret("voice.jev.profile.or_fb", "sk-or-fb-prof", 1.0)
            .unwrap();
        let settings_or_fb = json_obj(json!({
            "jev_enabled": true,
            "voice": {
                "builtin_jev": {
                    "active_profile": "relay",
                    "profiles": [
                        { "id": "relay", "url": "https://relay.example.test/v1/decisions", "model": "custom/m" },
                        { "id": "or_fb", "url": OPENROUTER_DECISIONS_URL, "model": "typesafe/jev-2.0" }
                    ]
                }
            }
        }));
        let cfg_prof =
            resolve_jev_feedback_config_with_ports(&settings_or_fb, Some(&db_prof), &[], |_| false)
                .unwrap();
        assert_eq!(cfg_prof.source, JevFeedbackSource::OpenRouterSavedFallback);
        assert_eq!(cfg_prof.endpoint, OPENROUTER_DECISIONS_URL);
        assert_eq!(cfg_prof.model, "typesafe/jev-2.0");
        assert_eq!(cfg_prof.api_key(), Some("sk-or-fb-prof"));
        assert_eq!(cfg_prof.key_owner, JevKeyOwner::VoiceProfile);
        assert_eq!(cfg_prof.key_secret_name(), Some("voice.jev.profile.or_fb"));
    }

    // 9) OpenRouterLlmReuse
    {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret("voice.llm.profile.or_llm", "sk-or-llm", 1.0)
            .unwrap();
        let settings = json_obj(json!({
            "jev_enabled": true,
            "voice": {
                "builtin_models": {
                    "llm_active": "or_llm",
                    "llm_profiles": [
                        { "id": "or_llm", "kind": "openai", "url": "https://openrouter.ai/api/v1" }
                    ]
                }
            }
        }));
        let cfg =
            resolve_jev_feedback_config_with_ports(&settings, Some(&db), &[], |_| false).unwrap();
        assert!(cfg.configured);
        assert_eq!(cfg.source, JevFeedbackSource::OpenRouterLlmReuse);
        assert_eq!(cfg.endpoint, OPENROUTER_DECISIONS_URL);
        assert_eq!(cfg.provider, "OpenRouter");
        assert_eq!(cfg.model, DEFAULT_JEV_MODEL);
        assert_eq!(cfg.api_key(), Some("sk-or-llm"));
        assert_eq!(cfg.key_owner, JevKeyOwner::LlmReuse);
        assert_eq!(cfg.key_secret_name(), None);
        assert!(cfg.reusable_openrouter_llm_key_available);
        assert_eq!(cfg.unavailable_reason, None);
    }

    // 10) Unconfigured（空白配置 + 仅自定义中转）
    {
        let db = RuntimeDb::open_memory().unwrap();
        let empty = json_obj(json!({"jev_enabled": false}));
        let cfg_empty =
            resolve_jev_feedback_config_with_ports(&empty, Some(&db), &[], |_| false).unwrap();
        assert!(!cfg_empty.enabled);
        assert!(!cfg_empty.configured);
        assert_eq!(cfg_empty.source, JevFeedbackSource::Unconfigured);
        assert_eq!(cfg_empty.endpoint, DEFAULT_JEV_ENDPOINT);
        assert_eq!(cfg_empty.provider, "OpenRouter");
        assert_eq!(cfg_empty.api_key(), None);
        assert_eq!(cfg_empty.key_owner, JevKeyOwner::None);
        assert_eq!(
            cfg_empty.unavailable_reason,
            Some(JevFeedbackUnavailableReason::MissingOpenRouterKey)
        );

        db.set_secret("voice.jev.profile.relay", "sk-relay-only", 1.0)
            .unwrap();
        let relay_only = json_obj(json!({
            "jev_enabled": true,
            "voice": {
                "builtin_jev": {
                    "active_profile": "relay",
                    "profiles": [
                        { "id": "relay", "url": "https://relay.example.test/v1/decisions", "model": "custom/m" }
                    ]
                }
            }
        }));
        let cfg_relay =
            resolve_jev_feedback_config_with_ports(&relay_only, Some(&db), &[], |_| false).unwrap();
        assert!(!cfg_relay.configured);
        assert!(cfg_relay.active_cloud_is_custom_relay);
        assert_eq!(cfg_relay.source, JevFeedbackSource::Unconfigured);
        assert_eq!(cfg_relay.api_key(), None);
        assert_eq!(
            cfg_relay.unavailable_reason,
            Some(JevFeedbackUnavailableReason::CustomRelayUnsupported)
        );
    }

    // 11) 单一不变量断言：`jev_api_key` 永远只属于 OpenRouter，绝不发往 TypeSafe；TypeSafe 密钥绝不发往 OpenRouter
    {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret(JEV_API_KEY_SECRET, "sk-or-only-global", 1.0)
            .unwrap();
        db.set_secret("voice.llm.profile.or_llm", "sk-or-llm-key", 1.0)
            .unwrap();
        db.set_secret("voice.jev.profile.or_p", "sk-or-profile-key", 1.0)
            .unwrap();

        // 11a) 顶层 jev_endpoint 指向 TypeSafe 时绝不携带 jev_api_key 或 OpenRouter LLM 密钥
        let top_ts = json_obj(json!({
            "jev_enabled": true,
            "jev_endpoint": TYPESAFE_SYSTEMONE_URL,
            "voice": {
                "builtin_models": {
                    "llm_active": "or_llm",
                    "llm_profiles": [
                        { "id": "or_llm", "kind": "openai", "url": "https://openrouter.ai/api/v1" }
                    ]
                }
            }
        }));
        let cfg_top_ts =
            resolve_jev_feedback_config_with_ports(&top_ts, Some(&db), &[], |_| false).unwrap();
        assert!(!cfg_top_ts.configured);
        assert_eq!(cfg_top_ts.source, JevFeedbackSource::Unconfigured);
        assert_eq!(cfg_top_ts.endpoint, TYPESAFE_SYSTEMONE_URL);
        assert_eq!(cfg_top_ts.provider, "TypeSafe");
        assert_eq!(cfg_top_ts.model, DEFAULT_TYPESAFE_JEV_MODEL);
        assert_eq!(cfg_top_ts.api_key(), None);
        assert_eq!(cfg_top_ts.key_owner, JevKeyOwner::None);
        assert_eq!(
            cfg_top_ts.unavailable_reason,
            Some(JevFeedbackUnavailableReason::MissingTypeSafeKey)
        );

        // 11b) 激活无自有密钥的 TypeSafe profile 时，同样绝不回退读取 jev_api_key / OpenRouter profile / LLM 密钥
        let active_ts_empty = json_obj(json!({
            "jev_enabled": true,
            "voice": {
                "builtin_models": {
                    "llm_active": "or_llm",
                    "llm_profiles": [
                        { "id": "or_llm", "kind": "openai", "url": "https://openrouter.ai/api/v1" }
                    ]
                },
                "builtin_jev": {
                    "active_profile": "ts_empty",
                    "profiles": [
                        { "id": "ts_empty", "url": TYPESAFE_SYSTEMONE_URL, "model": "jev-latest" },
                        { "id": "or_p", "url": OPENROUTER_DECISIONS_URL, "model": "typesafe/jev-1.14" }
                    ]
                }
            }
        }));
        let cfg_ts_empty =
            resolve_jev_feedback_config_with_ports(&active_ts_empty, Some(&db), &[], |_| false)
                .unwrap();
        assert!(!cfg_ts_empty.configured);
        assert_eq!(cfg_ts_empty.source, JevFeedbackSource::Unconfigured);
        assert_eq!(cfg_ts_empty.endpoint, TYPESAFE_SYSTEMONE_URL);
        assert_eq!(cfg_ts_empty.api_key(), None);
        assert_eq!(
            cfg_ts_empty.unavailable_reason,
            Some(JevFeedbackUnavailableReason::MissingTypeSafeKey)
        );

        // 11c) 反向隔离：激活无密钥的 OpenRouter profile（且无 jev_api_key / OpenRouter LLM 密钥）绝不读取 TypeSafe profile 密钥
        let db_rev = RuntimeDb::open_memory().unwrap();
        db_rev
            .set_secret("voice.jev.profile.ts_only", "ts-private-key", 1.0)
            .unwrap();
        let active_or_empty = json_obj(json!({
            "jev_enabled": true,
            "voice": {
                "builtin_jev": {
                    "active_profile": "or_empty",
                    "profiles": [
                        { "id": "or_empty", "url": OPENROUTER_DECISIONS_URL, "model": "typesafe/jev-1.14" },
                        { "id": "ts_only", "url": TYPESAFE_SYSTEMONE_URL, "model": "jev-latest" }
                    ]
                }
            }
        }));
        let cfg_or_empty =
            resolve_jev_feedback_config_with_ports(&active_or_empty, Some(&db_rev), &[], |_| false)
                .unwrap();
        assert!(!cfg_or_empty.configured);
        assert_eq!(cfg_or_empty.source, JevFeedbackSource::Unconfigured);
        assert_eq!(cfg_or_empty.endpoint, OPENROUTER_DECISIONS_URL);
        assert_eq!(cfg_or_empty.api_key(), None);
        assert_eq!(
            cfg_or_empty.unavailable_reason,
            Some(JevFeedbackUnavailableReason::MissingOpenRouterKey)
        );
    }
}
